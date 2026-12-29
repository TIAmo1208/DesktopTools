//! 原生桌面层级的可选时序轨迹（默认关闭）。
//!
//! 只有设置 `DESKTOP_NATIVE_LAYER_TRACE=<jsonl 路径>` 时才打开日志文件；所有事件共用同一单调起点与墙钟基准，
//! 整行在锁内一次写出，写失败只禁用轨迹，不改变窗口激活、置顶或重锚行为。事件只记录句柄、类名、进程号、
//! 可见性、置顶与相对 Z 序，不记录窗口标题或内容。

use std::collections::{HashMap, HashSet};
use std::ffi::{OsString, c_void};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};
use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::WindowsAndMessaging::{GA_ROOT, GW_HWNDNEXT, GWL_EXSTYLE, GetAncestor, GetClassNameW, GetForegroundWindow, GetTopWindow, GetWindow, GetWindowLongPtrW, GetWindowRect, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible, WS_EX_TOPMOST};

/// 环境变量名：值为空或未设置时完全不创建文件。
const TRACE_ENV: &str = "DESKTOP_NATIVE_LAYER_TRACE";
/// 单个进程的轨迹会话；环境变量不存在时保持未初始化，避免默认路径产生任何 I/O。
static TRACE: OnceLock<Option<TraceSession>> = OnceLock::new();
/// 写失败已经告警过，避免每个事件重复刷日志。
static WRITE_FAILURE_LOGGED: AtomicBool = AtomicBool::new(false);

/// 一次轨迹写入的文件句柄与序号；整体放进互斥锁，保证并发回调写同一文件时整行不交错。
struct TraceState
{
    seq: u64,
    writer: Box<dyn Write + Send>,
}

/// 一个进程内共享的轨迹会话：单调起点和墙钟基准在创建时固定，后续事件只做增量。
pub(crate) struct TraceSession
{
    origin: Instant,
    wall_origin_ms: u64,
    state: Mutex<Option<TraceState>>,
}

impl TraceSession
{
    /// 打开追加写入的文件；目录不存在或不可写时返回错误，由调用方降级为禁用轨迹。
    fn open(path: &Path) -> std::io::Result<Self>
    {
        let file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
        Ok(Self::with_writer(Box::new(BufWriter::new(file))))
    }

    /// 用任意 Writer 构造会话，便于单测注入内存或失败写入器。
    fn with_writer(writer: Box<dyn Write + Send>) -> Self
    {
        let origin = Instant::now();
        Self { origin, wall_origin_ms: wall_epoch_ms(), state: Mutex::new(Some(TraceState { seq: 0, writer })) }
    }

    /// 写出一条完整 JSONL；先序列化再整行写入并刷新，失败后永久禁用本会话但不 panic。
    fn record_value(&self, kind: &str, fields: Value) -> std::io::Result<()>
    {
        let mut guard = self.state.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if guard.is_none()
        {
            return Ok(());
        }
        let now = Instant::now();
        let t_ms = now.saturating_duration_since(self.origin).as_millis() as u64;
        let next_seq = guard.as_ref().map_or(0, |state| state.seq.saturating_add(1));
        let mut object = Map::new();
        let payload = match fields
        {
            Value::Object(payload) => payload,
            other =>
            {
                let mut wrapped = Map::new();
                wrapped.insert("value".to_string(), other);
                wrapped
            }
        };
        for (key, value) in payload
        {
            if !matches!(key.as_str(), "v" | "seq" | "t_ms" | "wall_ms" | "kind")
            {
                object.insert(key, value);
            }
        }
        // 元数据最后写入，防止调用方字段意外覆盖时钟与序号。
        object.insert("v".to_string(), json!(1));
        object.insert("seq".to_string(), json!(next_seq));
        object.insert("t_ms".to_string(), json!(t_ms));
        object.insert("wall_ms".to_string(), json!(self.wall_origin_ms.saturating_add(t_ms)));
        object.insert("kind".to_string(), json!(kind));
        let line = serde_json::to_vec(&Value::Object(object)).map_err(std::io::Error::other);
        let result = line.and_then(|mut bytes| {
            bytes.push(b'\n');
            let state = guard.as_mut().expect("已检查轨迹状态存在");
            state.writer.write_all(&bytes).and_then(|_| state.writer.flush())
        });
        match result
        {
            Ok(()) =>
            {
                if let Some(state) = guard.as_mut()
                {
                    state.seq = next_seq;
                }
                Ok(())
            }
            Err(error) =>
            {
                *guard = None;
                Err(error)
            }
        }
    }
}

/// 当前墙钟 Unix 毫秒；系统时间早于纪元时退化为 0，不让轨迹影响启动。
fn wall_epoch_ms() -> u64 { SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis() as u64) }

/// 环境变量值是否启用轨迹：只有非空路径才启用；纯函数便于单测 disabled 行为。
fn resolve_trace_path(value: Option<OsString>) -> Option<PathBuf> { value.filter(|raw| !raw.is_empty()).map(PathBuf::from) }

/// 当前进程是否启用了原生层级轨迹；未设置环境变量时只初始化一次空值，不创建文件。
pub(crate) fn enabled() -> bool { TRACE.get_or_init(init_trace).is_some() }

/// 从环境变量初始化轨迹文件；打开失败时记录一次告警并保持关闭。
fn init_trace() -> Option<TraceSession>
{
    let path = resolve_trace_path(std::env::var_os(TRACE_ENV))?;
    match TraceSession::open(&path)
    {
        Ok(session) => Some(session),
        Err(error) =>
        {
            crate::log_warn!("原生层级轨迹：无法打开文件（{}）：{error}", path.display());
            None
        }
    }
}

/// 写出一条轨迹事件；任何失败都不向产品路径传播，写失败后静默停用。
pub(crate) fn record(kind: &str, fields: Value)
{
    let Some(session) = TRACE.get_or_init(init_trace).as_ref()
    else
    {
        return;
    };
    if let Err(error) = session.record_value(kind, fields)
        && !WRITE_FAILURE_LOGGED.swap(true, Ordering::Relaxed)
    {
        crate::log_warn!("原生层级轨迹：写入失败，后续轨迹已停用：{error}");
    }
}

/// 把整数原始句柄还原为 HWND。
fn raw_hwnd(raw: isize) -> HWND { HWND(raw as *mut c_void) }

/// 统一十六进制句柄文本；无效句柄仍保留可读标识。
fn hex_hwnd(hwnd: HWND) -> String { format!("0x{:X}", hwnd.0 as usize) }

/// 顶层根窗口；空句柄保持为空。
fn root_of(hwnd: HWND) -> HWND
{
    if hwnd.0.is_null()
    {
        return hwnd;
    }
    let root = unsafe { GetAncestor(hwnd, GA_ROOT) };
    if root.0.is_null() { hwnd } else { root }
}

/// 安全的单窗口快照：先校验句柄有效，失效句柄只记录 invalid 而不继续调用窗口 API。
pub(crate) fn window_info(hwnd: HWND) -> Value
{
    let raw = hwnd.0 as isize;
    if raw == 0 || !unsafe { IsWindow(Some(hwnd)) }.as_bool()
    {
        return json!({ "hwnd": hex_hwnd(hwnd), "valid": false });
    }
    let mut class_buffer = [0u16; 256];
    let class_length = unsafe { GetClassNameW(hwnd, &mut class_buffer) }.max(0) as usize;
    let class = String::from_utf16_lossy(&class_buffer[..class_length.min(class_buffer.len())]);
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    let visible = unsafe { IsWindowVisible(hwnd) }.as_bool();
    let iconic = unsafe { IsIconic(hwnd) }.as_bool();
    let topmost = (unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32) & WS_EX_TOPMOST.0 != 0;
    let root = root_of(hwnd);
    let mut rect = RECT::default();
    let rect_ok = unsafe { GetWindowRect(hwnd, &mut rect) }.is_ok();
    json!({
        "hwnd": hex_hwnd(hwnd),
        "valid": true,
        "class": class,
        "pid": pid,
        "self_process": pid == std::process::id(),
        "visible": visible,
        "iconic": iconic,
        "topmost": topmost,
        "root": hex_hwnd(root),
        "rect": rect_ok.then_some([rect.left, rect.top, rect.right, rect.bottom]),
    })
}

/// 整组层级形态分类；与显示桌面状态机保持同一规则：严格 raised/normal/mixed 三态。
pub(crate) fn classify_layer(screen_count: usize, topmost_hosts: usize, helper_topmost: bool) -> &'static str
{
    if screen_count > 0 && helper_topmost && topmost_hosts == screen_count
    {
        "raised"
    }
    else if !helper_topmost && topmost_hosts == 0
    {
        "normal"
    }
    else
    {
        "mixed"
    }
}

/// 快照上下文：显示桌面层级管理器已知的壳、全部宿主与隐藏标记窗口。
#[derive(Clone, Copy)]
pub(crate) struct SnapshotContext<'a>
{
    pub shell_host: isize,
    pub screens: &'a [HWND],
    pub sentinel: Option<HWND>,
    pub helper: Option<HWND>,
}

/// 只读采集当前桌面层级事实：前台、桌面根、哨兵/辅助、各屏宿主、邻接可见窗口与顶层 Z 序位置。
pub(crate) fn snapshot(context: SnapshotContext<'_>) -> Value
{
    let shell_root = if context.shell_host == 0 { HWND::default() } else { root_of(raw_hwnd(context.shell_host)) };
    let foreground = unsafe { GetForegroundWindow() };
    let sentinel = context.sentinel.unwrap_or_default();
    let helper = context.helper.unwrap_or_default();
    // 一次扫描顶层链，后续用原始句柄查 Z 序号与相邻可见窗口，避免每个角色重复枚举。
    let mut chain: Vec<(isize, bool)> = Vec::new();
    let mut cursor = unsafe { GetTopWindow(None) }.unwrap_or_default();
    for _ in 0..4096
    {
        if cursor.0.is_null()
        {
            break;
        }
        let raw = cursor.0 as isize;
        if chain.iter().any(|(existing, _)| *existing == raw)
        {
            break;
        }
        chain.push((raw, unsafe { IsWindowVisible(cursor) }.as_bool()));
        cursor = unsafe { GetWindow(cursor, GW_HWNDNEXT) }.unwrap_or_default();
    }
    let mut z_index: HashMap<isize, usize> = HashMap::new();
    let mut visible_index: HashMap<isize, usize> = HashMap::new();
    let mut visible_count = 0usize;
    for (index, (raw, visible)) in chain.iter().enumerate()
    {
        z_index.insert(*raw, index);
        if *visible
        {
            visible_index.insert(*raw, visible_count);
            visible_count += 1;
        }
    }
    let mut managed: HashSet<isize> = HashSet::new();
    managed.insert(root_of(shell_root).0 as isize);
    if !sentinel.0.is_null()
    {
        managed.insert(root_of(sentinel).0 as isize);
    }
    if !helper.0.is_null()
    {
        managed.insert(root_of(helper).0 as isize);
    }
    for screen in context.screens
    {
        managed.insert(root_of(*screen).0 as isize);
    }
    let node = |hwnd: HWND| -> Value {
        let root = root_of(hwnd);
        let raw = root.0 as isize;
        let mut info = window_info(hwnd);
        if let Some(object) = info.as_object_mut()
        {
            let z = z_index.get(&raw).copied();
            let visible_z = visible_index.get(&raw).copied();
            object.insert("z".to_string(), json!(z));
            object.insert("visible_z".to_string(), json!(visible_z));
        }
        info
    };
    // 沿顶层链找指定方向第一个可见且不属于本组宿主/标记/桌面根的普通边界窗口。
    let neighbor = |start: usize, forward: bool| -> Value {
        let mut cursor = start;
        loop
        {
            if forward
            {
                cursor += 1;
                if cursor >= chain.len()
                {
                    break;
                }
            }
            else
            {
                if cursor == 0
                {
                    break;
                }
                cursor -= 1;
            }
            let (raw, visible) = chain[cursor];
            if visible && !managed.contains(&raw)
            {
                return window_info(raw_hwnd(raw));
            }
        }
        Value::Null
    };
    let mut screen_infos = Vec::new();
    let mut topmost_hosts = 0usize;
    let mut all_ready = true;
    for screen in context.screens
    {
        let mut info = node(*screen);
        if let Some(object) = info.as_object_mut()
        {
            let root_raw = root_of(*screen).0 as isize;
            if let Some(index) = z_index.get(&root_raw).copied()
            {
                let above = neighbor(index, false);
                let below = neighbor(index, true);
                let below_is_desktop_root = below.get("hwnd").and_then(Value::as_str) == Some(hex_hwnd(root_of(shell_root)).as_str());
                object.insert("above".to_string(), above);
                object.insert("below".to_string(), below);
                object.insert("below_is_desktop_root".to_string(), json!(below_is_desktop_root));
            }
            if object.get("valid").and_then(Value::as_bool) == Some(true) && object.get("visible").and_then(Value::as_bool) == Some(true) && object.get("iconic").and_then(Value::as_bool) == Some(false)
            {
                if object.get("topmost").and_then(Value::as_bool) == Some(true)
                {
                    topmost_hosts += 1;
                }
            }
            else
            {
                all_ready = false;
            }
        }
        screen_infos.push(info);
    }
    let helper_usable = !helper.0.is_null() && unsafe { IsWindow(Some(helper)) }.as_bool();
    let helper_topmost = helper_usable && (unsafe { GetWindowLongPtrW(helper, GWL_EXSTYLE) } as u32) & WS_EX_TOPMOST.0 != 0;
    let group_state = if all_ready
    {
        classify_layer(context.screens.len(), topmost_hosts, helper_topmost)
    }
    else
    {
        "mixed"
    };
    // 把关键角色按 Z 序排成紧凑列表，便于直接看出哨兵、桌面根、宿主与辅助窗的先后。
    let mut key_order: Vec<(usize, Value)> = Vec::new();
    let mut push_key = |role: &str, hwnd: HWND| {
        if hwnd.0.is_null()
        {
            return;
        }
        let raw = root_of(hwnd).0 as isize;
        let z = z_index.get(&raw).copied();
        let visible_z = visible_index.get(&raw).copied();
        key_order.push((z.unwrap_or(usize::MAX), json!({ "role": role, "hwnd": hex_hwnd(hwnd), "z": z, "visible_z": visible_z })));
    };
    push_key("desktop_root", shell_root);
    push_key("foreground", foreground);
    push_key("sentinel", sentinel);
    push_key("helper", helper);
    for (index, screen) in context.screens.iter().enumerate()
    {
        push_key(&format!("screen_{index}"), *screen);
    }
    key_order.sort_by_key(|(z, _)| *z);
    let key_order: Vec<Value> = key_order.into_iter().map(|(_, value)| value).collect();
    json!({
        "foreground": node(foreground),
        "desktop_root": node(shell_root),
        "sentinel": node(sentinel),
        "helper": node(helper),
        "screens": screen_infos,
        "group_state": group_state,
        "desktop_is_raised": {
            "sentinel_below_desktop_root": match (z_index.get(&(root_of(sentinel).0 as isize)), z_index.get(&(root_of(shell_root).0 as isize))) {
                (Some(sentinel_z), Some(shell_z)) => json!(sentinel_z > shell_z),
                _ => Value::Null,
            }
        },
        "z_order": key_order,
    })
}

/// 写出一条带层级快照的事件：先检查是否启用，关闭时连快照都不采集。
pub(crate) fn record_snapshot(kind: &str, context: SnapshotContext<'_>, extra: Value)
{
    if !enabled()
    {
        return;
    }
    let mut object = match extra
    {
        Value::Object(object) => object,
        other =>
        {
            let mut wrapped = Map::new();
            wrapped.insert("extra".to_string(), other);
            wrapped
        }
    };
    object.insert("snapshot".to_string(), snapshot(context));
    record(kind, Value::Object(object));
}

/// 独立只读诊断入口：设置轨迹环境变量后输出一次当前桌面层级快照，不建窗、不发送输入、不改窗口层级。
pub(crate) fn run_snapshot_diagnostic() -> Result<(), String>
{
    let path = resolve_trace_path(std::env::var_os(TRACE_ENV)).ok_or_else(|| format!("未设置 {TRACE_ENV}=<jsonl 路径>，诊断快照不会写出"))?;
    if !enabled()
    {
        return Err(format!("无法打开原生层级轨迹文件：{}", path.display()));
    }
    let shell = crate::backend::platform::windows::discover_shell_desktop();
    let shell_host = shell.as_ref().map_or(0, |state| state.explorer_host);
    record_snapshot(
        "manual_snapshot",
        SnapshotContext { shell_host, screens: &[], sentinel: None, helper: None },
        json!({
            "source": "--native-layer-trace-snapshot",
            "shell_found": shell.is_ok(),
            "shell_error": shell.as_ref().err(),
        }),
    );
    println!("{}", json!({ "trace": path.display().to_string(), "shell_host": format!("0x{:X}", shell_host as usize), "shell_found": shell.is_ok() }));
    Ok(std::io::stdout().flush().map_err(|error| format!("输出诊断结果失败：{error}"))?)
}

#[cfg(test)]
mod tests
{
    use super::*;
    use std::sync::Arc;

    /// 内存写入器：捕获 JSONL 文本，便于验证内容而不依赖磁盘。
    struct SharedWriter(Arc<Mutex<Vec<u8>>>);
    impl Write for SharedWriter
    {
        fn write(&mut self, buffer: &[u8]) -> std::io::Result<usize>
        {
            self.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).extend_from_slice(buffer);
            Ok(buffer.len())
        }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }

    /// 始终失败的写入器：模拟磁盘满/句柄失效，验证写失败不 panic 且后续静默停用。
    struct FailingWriter
    {
        attempts: Arc<Mutex<usize>>,
    }
    impl Write for FailingWriter
    {
        fn write(&mut self, _buffer: &[u8]) -> std::io::Result<usize>
        {
            *self.attempts.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) += 1;
            Err(std::io::Error::new(std::io::ErrorKind::BrokenPipe, "模拟写入失败"))
        }
        fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
    }

    /// 空值/未设置不启用轨迹路径，因此不会创建文件。
    #[test]
    fn disabled_trace_path_creates_no_file()
    {
        assert_eq!(resolve_trace_path(None), None);
        assert_eq!(resolve_trace_path(Some(OsString::from(""))), None);
        let path = resolve_trace_path(Some(OsString::from("build/tmp/demo.jsonl")));
        assert_eq!(path, Some(PathBuf::from("build/tmp/demo.jsonl")));
    }

    /// 启用后写出的每一行都是带序号、同一时钟基准与事件名的有效 JSON；时钟单调不回退。
    #[test]
    fn enabled_trace_writes_valid_monotonic_jsonl()
    {
        let buffer = Arc::new(Mutex::new(Vec::new()));
        let session = TraceSession::with_writer(Box::new(SharedWriter(buffer.clone())));
        session.record_value("first", json!({ "state": "normal" })).expect("首条事件可写");
        session.record_value("second", json!({ "state": "raised", "kind": "不能覆盖元数据", "seq": 999 })).expect("第二条事件可写");
        let text = String::from_utf8(buffer.lock().expect("缓冲区可读").clone()).expect("JSONL 为 UTF-8");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2, "两条事件应各占一行");
        let first: Value = serde_json::from_str(lines[0]).expect("首行有效 JSON");
        let second: Value = serde_json::from_str(lines[1]).expect("次行有效 JSON");
        assert_eq!(first["kind"], "first");
        assert_eq!(second["kind"], "second");
        assert_eq!(second["seq"], 2);
        assert_eq!(second["state"], "raised");
        assert!(second["t_ms"].as_u64().expect("t_ms 为整数") >= first["t_ms"].as_u64().expect("t_ms 为整数"), "单调时钟不得回退");
        assert!(second["wall_ms"].as_u64().expect("wall_ms 为整数") >= first["wall_ms"].as_u64().expect("wall_ms 为整数"), "墙钟应随单调时间递增");
        assert!(second["v"] == 1);
    }

    /// 写入器失败时返回错误、不 panic，并停用后续写入（只尝试一次）。
    #[test]
    fn write_failure_disables_trace_without_panicking()
    {
        let attempts = Arc::new(Mutex::new(0usize));
        let session = TraceSession::with_writer(Box::new(FailingWriter { attempts: attempts.clone() }));
        assert!(session.record_value("broken", json!({ "x": 1 })).is_err(), "首次写失败应返回错误而不 panic");
        assert!(session.record_value("again", json!({ "x": 2 })).is_ok(), "失败后后续事件静默跳过");
        assert_eq!(*attempts.lock().expect("计数可读"), 1, "写失败后不应重复尝试或反复刷日志");
        assert!(session.state.lock().expect("状态可读").is_none(), "失败会话应被禁用");
    }

    /// 状态分类必须区分完整置顶、完整普通与任何部分/残留置顶。
    #[test]
    fn layer_state_classification_distinguishes_normal_raised_and_mixed()
    {
        assert_eq!(classify_layer(2, 0, false), "normal");
        assert_eq!(classify_layer(2, 2, true), "raised");
        assert_eq!(classify_layer(2, 1, true), "mixed");
        assert_eq!(classify_layer(2, 0, true), "mixed");
        assert_eq!(classify_layer(2, 1, false), "mixed");
        assert_eq!(classify_layer(2, 2, false), "mixed");
        assert_eq!(classify_layer(0, 0, false), "normal");
    }

    /// 失效/空句柄只返回 invalid，不读取窗口属性也不 panic。
    #[test]
    fn invalid_window_info_is_safe()
    {
        let null = window_info(HWND::default());
        assert_eq!(null["valid"], false);
        let stale = window_info(raw_hwnd(0x1234));
        assert_eq!(stale["valid"], false);
    }
}

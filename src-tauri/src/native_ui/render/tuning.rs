//! 开发期调参（`--tuning`）：本地覆盖、热重载、浮层编辑与补丁导出。
//!
//! 只编译进 debug 构建（release 由 `render/mod.rs` 的空实现顶替）。覆盖文件是
//! `build/ui-overrides.json`，格式与主题 `ui` 段一致（扁平键 → 数值）。浮层按场景参数快照的
//! 读取记录列出当前悬停组件的可调键，数字键选择、修饰键滚轮调值；未启用时不读盘、不画浮层。

use super::{
    draw::{Color, DrawCommand, DrawList, Rect, TextAlign},
    geometry::HostGeometry,
    theme,
    ui_params::{is_font_offset_key, UiParams},
};
use crate::contracts::settings::ApplicationPreferences;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, SystemTime},
};

/// 调参命令行开关。
const TUNING_FLAG: &str = "--tuning";
/// 覆盖文件名：与主题 `ui` 段同格式，固定放在仓库 `build/` 下。
const OVERRIDE_FILE: &str = "ui-overrides.json";
/// 文件轮询间隔：300ms 足够跟手，又不会频繁读盘。
const RELOAD_INTERVAL: Duration = Duration::from_millis(300);
/// 浮层一次最多列出的键数。
const VISIBLE_KEYS: usize = 6;
/// 浮层面板高度（DIP）：标题 + 悬停信息 + 键列表 + 状态行。
const PANEL_HEIGHT: f32 = 286.;

/// 覆盖文件：与主题 `ui` 段同一结构。
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct OverridesFile
{
    #[serde(default)]
    ui: BTreeMap<String, f32>,
}

/// 解析覆盖文件；未知顶层字段与错误类型直接报错，保留上一份覆盖。
fn parse_overrides(text: &str) -> Result<BTreeMap<String, f32>, String>
{
    // 先确认顶层是对象：serde 的结构体也接受数组形式，容易把写错的文件当成空覆盖。
    let value: serde_json::Value = serde_json::from_str(text).map_err(|error| error.to_string())?;
    if !value.is_object()
    {
        return Err("覆盖文件顶层必须是对象".to_string());
    }
    let file: OverridesFile = serde_json::from_value(value).map_err(|error| error.to_string())?;
    Ok(file.ui.into_iter().filter(|(_, value)| value.is_finite()).collect())
}

/// 调参状态：内存覆盖、磁盘基线、选中键、文件路径与解析/复制状态（浮层读取）。
struct State
{
    path: PathBuf,
    /// 当前生效的内存覆盖（滚轮临时调整只改这里，不写盘）。
    overrides: BTreeMap<String, f32>,
    /// 最近一次成功加载的磁盘覆盖：与 `overrides` 不同即存在未落盘的临时修改。
    file_overrides: BTreeMap<String, f32>,
    selected: Option<String>,
    parse_error: Option<String>,
    file_seen: bool,
    copy_status: Option<String>,
}

static ENABLED: AtomicBool = AtomicBool::new(false);
static REVISION: AtomicU64 = AtomicU64::new(0);
static STATE: Mutex<Option<State>> = Mutex::new(None);
static HOVER: Mutex<Option<HoverInfo>> = Mutex::new(None);
static STARTED: AtomicBool = AtomicBool::new(false);

/// 最近一次悬停到的格子（指针离开后保留，浮层据此显示「最近悬停」）。
#[derive(Clone)]
struct HoverInfo
{
    id: String,
    component_id: Option<String>,
    rect: Rect,
    monitor: String,
}

/// 是否已激活；未激活时覆盖查询一律返回空表。
pub(in crate::native_ui::render) fn enabled() -> bool { ENABLED.load(Ordering::Relaxed) }

/// 覆盖版本：临时调整或文件重载后自增，宿主据此清场景缓存。
pub(in crate::native_ui::render) fn revision() -> u64 { REVISION.load(Ordering::Relaxed) }

/// 当前覆盖表快照；未启用时为空，调用方无需再判断开关。
pub(crate) fn overrides() -> BTreeMap<String, f32>
{
    if !enabled()
    {
        return BTreeMap::new();
    }
    let slot = STATE.lock().unwrap_or_else(|error| error.into_inner());
    slot.as_ref().map(|state| state.overrides.clone()).unwrap_or_default()
}

/// 命令行入口：先看参数，再看构建类型；同进程只初始化一次。
pub(in crate::native_ui::render) fn initialize_from_args()
{
    if STARTED.swap(true, Ordering::SeqCst) || !std::env::args_os().skip(1).any(|arg| arg == TUNING_FLAG)
    {
        return;
    }
    if !cfg!(debug_assertions)
    {
        crate::log_info!("调参：release 构建忽略 --tuning");
        return;
    }
    let Some(path) = overrides_path()
    else
    {
        crate::log_warn!("调参：无法由 exe 路径定位 build/{OVERRIDE_FILE}，忽略 --tuning");
        return;
    };
    let state = load_state(&path);
    *STATE.lock().unwrap_or_else(|error| error.into_inner()) = Some(state);
    ENABLED.store(true, Ordering::Release);
    REVISION.fetch_add(1, Ordering::SeqCst);
    spawn_watch(path.clone());
    crate::log_info!("调参：已启用，覆盖文件 {}", path.display());
}

/// 开发版 exe 在 `build/target/debug/`：上三级是仓库根，文件固定在 `build/ui-overrides.json`。
/// 不使用当前工作目录，避免从别处启动时读错文件。
fn overrides_path() -> Option<PathBuf>
{
    let exe = std::env::current_exe().ok()?;
    let debug_dir = exe.parent()?;
    let root = debug_dir.parent()?.parent()?.parent()?;
    Some(root.join("build").join(OVERRIDE_FILE))
}

/// 读并解析一次；解析失败只记错误，覆盖表的保留由调用方决定。
fn load_state(path: &Path) -> State
{
    let mut next = State { path: path.to_path_buf(), overrides: BTreeMap::new(), file_overrides: BTreeMap::new(), selected: None, parse_error: None, file_seen: false, copy_status: None };
    match std::fs::read_to_string(path)
    {
        Ok(text) =>
        {
            match parse_overrides(&text)
            {
                Ok(overrides) =>
                {
                    next.file_overrides = overrides.clone();
                    next.overrides = overrides;
                    next.file_seen = true;
                }
                Err(error) => next.parse_error = Some(error),
            }
        }
        // 还没创建文件不算错误：浮层显示「文件不存在，保存后自动生效」。
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => next.parse_error = Some(format!("读取失败：{error}")),
    }
    next
}

/// 后台轮询 mtime + 长度；变化才重载，解析失败保留旧覆盖并只标重绘。
fn spawn_watch(path: PathBuf)
{
    std::thread::spawn(move || {
        let mut last = stamp(&path);
        loop
        {
            std::thread::sleep(RELOAD_INTERVAL);
            let current = stamp(&path);
            if current == last
            {
                continue;
            }
            last = current;
            let next = load_state(&path);
            let failed = next.parse_error.is_some();
            let count = next.overrides.len();
            if let Ok(mut slot) = STATE.lock()
            {
                if failed && let Some(state) = slot.as_mut()
                {
                    // 解析失败：保留旧覆盖与文件状态，只刷新错误行。
                    state.parse_error = next.parse_error;
                }
                else
                {
                    // 解析成功：选中键与复制状态保留，覆盖与状态一起替换。
                    let (selected, copy_status) = slot.as_ref().map_or((None, None), |state| (state.selected.clone(), state.copy_status.clone()));
                    *slot = Some(next);
                    if let Some(state) = slot.as_mut()
                    {
                        state.selected = selected;
                        state.copy_status = copy_status;
                    }
                }
            }
            if failed
            {
                crate::log_warn!("调参：{} 解析失败，保留上一份覆盖", path.display());
            }
            else
            {
                REVISION.fetch_add(1, Ordering::SeqCst);
                crate::log_info!("调参：已重载，覆盖键数={}，文件={}", count, path.display());
            }
            super::resident::request_repaint();
        }
    });
}

/// 文件指纹：修改时间 + 长度，避免粗粒度 mtime 漏掉同时间保存。
fn stamp(path: &Path) -> Option<(SystemTime, u64)>
{
    let metadata = std::fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

/// 记下当前悬停格子；`component_id` 为空表示围栏/门户这类没有内容参数的格子。
pub(in crate::native_ui::render) fn hover(id: &str, component_id: Option<&str>, rect: Rect, monitor: &str)
{
    if !enabled()
    {
        return;
    }
    *HOVER.lock().unwrap_or_else(|error| error.into_inner()) =
        Some(HoverInfo { id: id.to_string(), component_id: component_id.map(str::to_string), rect, monitor: monitor.to_string() });
}

/// 写系统文本剪贴板（CF_UNICODETEXT）：UTF-16 + 结尾 NUL；任何失败都关闭剪贴板，
/// `SetClipboardData` 成功后所有权归系统，不能再 `GlobalFree`。
fn write_clipboard(text: &str) -> bool
{
    use windows::Win32::{
        Foundation::{HANDLE, HGLOBAL},
        System::{
            DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData},
            Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock},
            Ole::CF_UNICODETEXT,
        },
    };
    let utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let bytes = utf16.len() * std::mem::size_of::<u16>();
    // 剪贴板可能被其它程序短暂占用：小步重试三次，仍失败就回退到日志。
    let mut opened = false;
    for _ in 0..3
    {
        if unsafe { OpenClipboard(None) }.is_ok()
        {
            opened = true;
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    if !opened
    {
        return false;
    }
    let written = (|| -> windows::core::Result<()> {
        unsafe {
            EmptyClipboard()?;
            let hglobal: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, bytes)?;
            let pointer = GlobalLock(hglobal);
            if pointer.is_null()
            {
                let _ = windows::Win32::Foundation::GlobalFree(Some(hglobal));
                return Err(windows::core::Error::from_win32());
            }
            std::ptr::copy_nonoverlapping(utf16.as_ptr(), pointer as *mut u16, utf16.len());
            let _ = GlobalUnlock(hglobal);
            match SetClipboardData(u32::from(CF_UNICODETEXT.0), Some(HANDLE(hglobal.0)))
            {
                Ok(_) => Ok(()),
                Err(error) =>
                {
                    let _ = windows::Win32::Foundation::GlobalFree(Some(hglobal));
                    Err(error)
                }
            }
        }
    })();
    // 必须关闭：打开剪贴板后所有路径都要释放。
    let _ = unsafe { CloseClipboard() };
    written.is_ok()
}

/// 浮层可见窗口：最多 [`VISIBLE_KEYS`] 个键，尽量让选中项居中。
fn window(len: usize, selected: usize) -> (usize, usize)
{
    if len <= VISIBLE_KEYS
    {
        return (0, len);
    }
    let start = selected.saturating_sub(VISIBLE_KEYS / 2).min(len - VISIBLE_KEYS);
    (start, VISIBLE_KEYS)
}

/// 当前选中键：状态里的键还属于该组件就保留，否则取第一个。
fn selected_key(state: &State, keys: &[(String, f32, f32, f32, f32)]) -> Option<String>
{
    state.selected.clone().filter(|key| keys.iter().any(|(candidate, ..)| candidate == key)).or_else(|| keys.first().map(|(key, ..)| key.clone()))
}

/// 数字键选择浮层里的可见行；返回是否真的切换。
pub(in crate::native_ui::render) fn select_index(params: &UiParams, component: &str, slot: usize) -> bool
{
    let keys = params.reads_for(component);
    let mut slot_state = STATE.lock().unwrap_or_else(|error| error.into_inner());
    let Some(state) = slot_state.as_mut()
    else
    {
        return false;
    };
    let current = selected_key(state, &keys);
    let selected = current.as_ref().and_then(|key| keys.iter().position(|(candidate, ..)| candidate == key)).unwrap_or(0);
    let (start, _) = window(keys.len(), selected);
    let index = start + slot;
    if index >= keys.len()
    {
        return false;
    }
    state.selected = Some(keys[index].0.clone());
    true
}

/// Tab 循环切换选中键；返回是否真的切换。
pub(in crate::native_ui::render) fn cycle_selected(params: &UiParams, component: &str, forward: bool) -> bool
{
    let keys = params.reads_for(component);
    if keys.is_empty()
    {
        return false;
    }
    let mut slot_state = STATE.lock().unwrap_or_else(|error| error.into_inner());
    let Some(state) = slot_state.as_mut()
    else
    {
        return false;
    };
    let current = selected_key(state, &keys);
    let index = current.as_ref().and_then(|key| keys.iter().position(|(candidate, ..)| candidate == key)).unwrap_or(0);
    let next = if forward { (index + 1) % keys.len() } else { (index + keys.len() - 1) % keys.len() };
    state.selected = Some(keys[next].0.clone());
    true
}

/// 滚轮格数：精度触摸板的小 delta 也按一格算，方向取符号。
fn notches(delta: i16) -> f32
{
    let steps = (f32::from(delta) / 120.).round();
    if steps == 0. { f32::from(delta.signum()) } else { steps }
}

/// 步进并夹紧；回到默认值时返回 `None`，让该键重新跟随主题/内置值。
fn stepped(current: f32, delta: i16, step: f32, min: f32, max: f32, base: f32) -> Option<f32>
{
    let next = (current + step * notches(delta)).clamp(min, max);
    ((next - base).abs() > f32::EPSILON).then_some(next)
}

/// 写入或删除一个覆盖键；返回覆盖表是否真的变化。
fn set_field(map: &mut BTreeMap<String, f32>, key: &str, value: Option<f32>) -> bool
{
    let before = map.get(key).copied();
    match value
    {
        Some(value) => _ = map.insert(key.to_string(), value),
        None => _ = map.remove(key),
    }
    map.get(key).copied() != before
}

/// 滚轮调参：Ctrl 改字号（步进 0.5）或其它键（步进 1），Shift 一律步进 1；作用于当前选中键。
/// 返回 `None` 表示该事件不归调参（未激活/未按修饰键/没有可调键）。
pub(in crate::native_ui::render) fn wheel(component: &str, _p: &ApplicationPreferences, params: &UiParams, delta: i16, ctrl: bool, shift: bool) -> Option<bool>
{
    if !enabled() || (!ctrl && !shift)
    {
        return None;
    }
    let keys = params.reads_for(component);
    if keys.is_empty()
    {
        return None;
    }
    let mut slot = STATE.lock().unwrap_or_else(|error| error.into_inner());
    let state = slot.as_mut()?;
    let key = selected_key(state, &keys)?;
    let (_, value, base, min, max) = *keys.iter().find(|(candidate, ..)| *candidate == key)?;
    let step = if ctrl && !shift && (key.ends_with("fontSize") || is_font_offset_key(&key)) { 0.5 } else { 1. };
    let next = stepped(value, delta, step, min, max, base);
    let changed = set_field(&mut state.overrides, &key, next);
    if changed
    {
        state.copy_status = None;
        REVISION.fetch_add(1, Ordering::SeqCst);
    }
    Some(changed)
}

/// 复制补丁：把本帧读到的覆盖偏离写成 `{"ui":{...}}`，先写系统剪贴板（失败回退日志），浮层显示结果。
pub(in crate::native_ui::render) fn copy_patch(params: &UiParams) -> String
{
    let file = OverridesFile { ui: params.patch() };
    let text = serde_json::to_string(&file).unwrap_or_else(|_| "{\"ui\":{}}".to_string());
    let copied = write_clipboard(&text);
    if let Some(state) = STATE.lock().unwrap_or_else(|error| error.into_inner()).as_mut()
    {
        state.copy_status = Some(copy_status(file.ui.is_empty(), copied));
    }
    text
}

/// 复制结果文案：空补丁单独说明；剪贴板失败时明确回退到日志。
fn copy_status(empty: bool, copied: bool) -> String
{
    if empty
    {
        "没有偏离默认值的覆盖（补丁为空）".into()
    }
    else if copied
    {
        "已复制补丁".into()
    }
    else
    {
        "剪贴板不可用，已写入日志".into()
    }
}

/// 浮层里的来源标签：按四层优先级确认当前生效的配置层（覆盖 > 主题 > 设置 > 内置）。
fn source_label(key: &str, overrides: &BTreeMap<String, f32>, theme_ui: &BTreeMap<String, f32>, settings: &BTreeMap<String, f32>) -> &'static str
{
    if overrides.contains_key(key)
    {
        "覆盖"
    }
    else if theme_ui.contains_key(key)
    {
        "主题"
    }
    else if settings.contains_key(key)
    {
        "设置"
    }
    else
    {
        "内置"
    }
}

/// 浮层状态行：文件加载/解析状态，加上内存覆盖是否偏离最近一次成功加载的磁盘内容。
/// 返回（状态文案、是否解析错误、是否有未落盘临时覆盖）；颜色由调用处按错误优先决定。
fn status_line(state: &State) -> (String, bool, bool)
{
    let dirty = state.overrides != state.file_overrides;
    let (mut text, error) = match &state.parse_error
    {
        Some(error) => (format!("解析失败，保留上一份：{error}"), true),
        None if state.file_seen => (format!("已加载（{} 个覆盖键）", state.file_overrides.len()), false),
        None => ("文件不存在，保存后自动生效".into(), false),
    };
    if dirty
    {
        text.push_str("；有未落盘临时覆盖（Ctrl+Shift+C 复制补丁）");
    }
    (text, error, dirty)
}

/// 浮层：屏幕左下角一块半透明面板，列出当前悬停组件的可调键；只画指令、不参与命中。
pub(in crate::native_ui::render) fn append_overlay(list: &mut DrawList, g: HostGeometry, p: &ApplicationPreferences, monitor: &str, params: &UiParams)
{
    if !enabled()
    {
        return;
    }
    let hover = HOVER.lock().unwrap_or_else(|error| error.into_inner()).clone();
    let (width, height) = g.dip_size();
    let primary = g.work_area.left == 0 && g.work_area.top == 0;
    let visible = hover.as_ref().is_some_and(|hover| hover.monitor == monitor) || (hover.is_none() && primary);
    if !visible
    {
        return;
    }
    let panel_width = 460f32.min((width - 24.).max(220.));
    let panel = Rect::new(12., (height - PANEL_HEIGHT - 12.).max(8.), panel_width, PANEL_HEIGHT);
    list.push(DrawCommand::FillRoundRect { rect: panel, radius: 8., color: Color::rgba(0x14, 0x1a, 0x1c, 0xf2) });
    list.push(DrawCommand::StrokeRoundRect { rect: Rect::new(panel.x + 0.5, panel.y + 0.5, panel.width - 1., panel.height - 1.), radius: 8., width: 1., color: Color::rgba(0x8a, 0x9a, 0x9e, 0x88) });
    let text = Color::rgba(0xe8, 0xef, 0xf0, 0xff);
    let muted = Color::rgba(0x9a, 0xa7, 0xaa, 0xff);
    let ok = Color::rgba(0x7f, 0xd1, 0xa0, 0xff);
    let bad = Color::rgba(0xdf, 0x39, 0x39, 0xff);
    let select = Color::rgba(0xf0, 0xc8, 0x6a, 0xff);
    let theme = theme::resolve(p);
    // 覆盖表、选中键与状态一次取出，浮层内部不再反复加锁。
    let (overrides, selected, path, status, status_color, copy) = {
        let slot = STATE.lock().unwrap_or_else(|error| error.into_inner());
        match slot.as_ref()
        {
            Some(state) =>
            {
                let (status, error, dirty) = status_line(state);
                let status_color = if error { bad } else if dirty { select } else { ok };
                (state.overrides.clone(), state.selected.clone(), state.path.display().to_string(), status, status_color, state.copy_status.clone().unwrap_or_default())
            }
            None => (BTreeMap::new(), None, String::new(), "未启用".into(), muted, String::new()),
        }
    };
    let line = |list: &mut DrawList, row: usize, text_value: String, color: Color| {
        list.push(DrawCommand::Caption { rect: Rect::new(panel.x + 10., panel.y + 8. + row as f32 * 18., panel.width - 20., 16.), text: text_value, size: 11., weight: 400, color, align: TextAlign::Start });
    };
    line(list, 0, "调参 --tuning（Debug 临时覆盖）".into(), ok);
    let mut row = 4;
    match &hover
    {
        Some(hover) =>
        {
            line(list, 1, match hover.component_id.as_deref() { Some(component) => format!("格子 {component}（实例 {}）", hover.id), None => format!("格子 {}（围栏/门户，无内容参数）", hover.id) }, text);
            line(list, 2, format!("bounds x={:.1} y={:.1} w={:.1} h={:.1} DIP", hover.rect.x, hover.rect.y, hover.rect.width, hover.rect.height), muted);
            match hover.component_id.as_deref()
            {
                Some(component) =>
                {
                    let keys = params.reads_for(component);
                    let current = selected.filter(|key| keys.iter().any(|(candidate, ..)| candidate == key)).or_else(|| keys.first().map(|(key, ..)| key.clone()));
                    let index = current.as_ref().and_then(|key| keys.iter().position(|(candidate, ..)| candidate == key)).unwrap_or(0);
                    if keys.is_empty()
                    {
                        line(list, 3, "该格子没有读到可调键（先悬停一次再试）".into(), muted);
                    }
                    else
                    {
                        line(list, 3, format!("可调键 {}/{}（Tab 切换，数字键选择）", index + 1, keys.len()), muted);
                        let (start, count) = window(keys.len(), index);
                        for (offset, (key, value, _base, min, max)) in keys.iter().skip(start).take(count).enumerate()
                        {
                            let slot = offset + 1;
                            let source = source_label(key, &overrides, &theme.ui, &p.ui_params);
                            let selected_row = current.as_deref() == Some(key.as_str());
                            let prefix = if selected_row { "▶" } else { " " };
                            let text_value = if is_font_offset_key(key)
                            {
                                let final_size = crate::native_ui::render::typography::Typography::final_size_from_bounds(p.font_size as f32, *value, *min, *max);
                                format!("{prefix}{slot} {key} = Δ{value:+.1} DIP → 最终字号 {final_size:.1} DIP [{source}]")
                            }
                            else
                            {
                                format!("{prefix}{slot} {key} = {value:.1} [{source}]")
                            };
                            line(list, row, text_value, if selected_row { select } else { text });
                            row += 1;
                        }
                        // 配置里存在、但本场景没被任何面板读到的键：直接列出来，主题写错时不用翻日志。
                        let prefix = format!("{component}.");
                        let unread: Vec<&String> = overrides
                            .keys()
                            .chain(theme.ui.keys())
                            .filter(|key| key.starts_with(&prefix) && !keys.iter().any(|(read, ..)| read == *key))
                            .collect();
                        if !unread.is_empty()
                        {
                            line(list, 10, format!("未读键：{}", unread.iter().map(|key| key.as_str()).collect::<Vec<_>>().join("、")), bad);
                        }
                    }
                }
                None => line(list, 3, "该格子未接入可调参数".into(), muted),
            }
        }
        None => line(list, 1, "悬停任意格子查看可调键".into(), muted),
    }
    line(list, 11, "Tab 切换键  数字键选择  Ctrl/Shift+滚轮 调值  Ctrl+Shift+C 复制补丁".into(), muted);
    line(list, 12, path, muted);
    line(list, 13, status, status_color);
    line(list, 14, if copy.is_empty() { "".into() } else { copy }, text);
}

#[cfg(test)]
mod tests
{
    use super::*;

    /// 覆盖文件接受扁平 `ui` 键；空对象合法。
    #[test]
    fn parse_accepts_flat_ui_map()
    {
        let map = parse_overrides(r#"{"ui":{"official.weather.card.radius":10.5,"official.weather.card.shadow.offsetY":-2}}"#).expect("合法 JSON 应解析");
        assert_eq!(map["official.weather.card.radius"], 10.5);
        assert_eq!(map["official.weather.card.shadow.offsetY"], -2.);
        assert!(parse_overrides("{}").expect("空对象合法").is_empty());
        assert!(parse_overrides(r#"{"ui":{}}"#).expect("空 ui 合法").is_empty());
    }

    /// 未知顶层字段、非数值与顶层数组都报错，整份文件不作废上一份。
    #[test]
    fn parse_rejects_unknown_top_level_and_wrong_types()
    {
        assert!(parse_overrides(r#"{"radius":10}"#).is_err(), "顶层只认 ui");
        assert!(parse_overrides(r#"{"ui":{"official.weather.card.radius":"10"}}"#).is_err(), "值必须是数值");
        assert!(parse_overrides("[]").is_err(), "顶层必须是对象");
    }

    /// 补丁序列化稳定：空补丁固定为 `{"ui":{}}`。
    #[test]
    fn patch_text_stays_stable()
    {
        assert_eq!(serde_json::to_string(&OverridesFile::default()).expect("空补丁可序列化"), r#"{"ui":{}}"#);
        let file = OverridesFile { ui: BTreeMap::from([("official.weather.card.radius".to_string(), 10.5)]) };
        assert_eq!(serde_json::to_string(&file).expect("补丁可序列化"), r#"{"ui":{"official.weather.card.radius":10.5}}"#);
        assert_eq!(copy_status(true, true), "没有偏离默认值的覆盖（补丁为空）");
        assert_eq!(copy_status(false, true), "已复制补丁");
        assert_eq!(copy_status(false, false), "剪贴板不可用，已写入日志");
    }

    /// 步进夹紧，回落默认值时清掉覆盖。
    #[test]
    fn step_clamps_and_clears_default()
    {
        assert_eq!(stepped(8., 120, 1., 0., 32., 8.), Some(9.));
        assert_eq!(stepped(31.5, 120, 1., 0., 32., 8.), Some(32.));
        assert_eq!(stepped(9., -120, 1., 0., 32., 8.), None, "回到内置值应删除覆盖");
        assert_eq!(stepped(12., 120, 0.5, 8., 24., 12.), Some(12.5));
    }

    /// 可见窗口最多 6 项，并以选中项为中心。
    #[test]
    fn key_window_follows_selection()
    {
        assert_eq!(window(4, 0), (0, 4));
        assert_eq!(window(13, 0), (0, 6));
        assert_eq!(window(13, 6), (3, 6));
        assert_eq!(window(13, 12), (7, 6));
    }

    /// 覆盖键写入/删除的返回值与表内容一致。
    #[test]
    fn set_field_reports_actual_change()
    {
        let mut map = BTreeMap::new();
        assert!(set_field(&mut map, "a", Some(1.)));
        assert!(!set_field(&mut map, "a", Some(1.)));
        assert!(set_field(&mut map, "a", Some(2.)));
        assert!(set_field(&mut map, "a", None));
        assert!(map.is_empty());
    }

    /// 构造状态行测试用的调参状态。
    fn tuning_state(overrides: BTreeMap<String, f32>, file_overrides: BTreeMap<String, f32>, file_seen: bool, parse_error: Option<&str>) -> State
    {
        State { path: PathBuf::from("build/ui-overrides.json"), overrides, file_overrides, selected: None, parse_error: parse_error.map(str::to_string), file_seen, copy_status: None }
    }

    /// 来源标签按四层优先级显示：覆盖 > 主题 > 设置 > 内置。
    #[test]
    fn source_label_covers_all_four_layers()
    {
        let overrides = BTreeMap::from([("k".to_string(), 1.)]);
        let theme_ui = BTreeMap::from([("k".to_string(), 2.), ("t".to_string(), 2.)]);
        let settings = BTreeMap::from([("k".to_string(), 3.), ("t".to_string(), 3.), ("s".to_string(), 3.)]);
        assert_eq!(source_label("k", &overrides, &theme_ui, &settings), "覆盖");
        assert_eq!(source_label("t", &overrides, &theme_ui, &settings), "主题");
        assert_eq!(source_label("s", &overrides, &theme_ui, &settings), "设置");
        assert_eq!(source_label("official.card.radius", &overrides, &theme_ui, &settings), "内置");
    }

    /// 滚轮临时覆盖与磁盘不一致时状态行必须提示未落盘；文件写回一致、解析失败与文件未创建时分别给出正确状态。
    #[test]
    fn status_line_reports_unwritten_wheel_overrides()
    {
        let key = "official.weather.card.radius";
        let on_disk = BTreeMap::from([(key.to_string(), 15.)]);
        let in_memory = BTreeMap::from([(key.to_string(), 16.)]);
        let (text, error, dirty) = status_line(&tuning_state(in_memory.clone(), on_disk.clone(), true, None));
        assert!(!error && dirty, "内存 16 与磁盘 15 不一致应提示未落盘：{text}");
        assert!(text.contains("已加载（1 个覆盖键）") && text.contains("未落盘"), "{text}");
        let (text, error, dirty) = status_line(&tuning_state(on_disk.clone(), on_disk.clone(), true, None));
        assert!(!error && !dirty, "写回同样内容后不再提示未落盘：{text}");
        assert!(!text.contains("未落盘"), "{text}");
        let (text, error, dirty) = status_line(&tuning_state(BTreeMap::new(), on_disk.clone(), true, None));
        assert!(!error && dirty, "内存删空覆盖但磁盘仍有一个键时应提示未落盘：{text}");
        assert!(text.contains("已加载（1 个覆盖键）") && text.contains("未落盘"), "计数应取最近一次加载的文件：{text}");
        let (text, error, dirty) = status_line(&tuning_state(in_memory.clone(), on_disk, true, Some("EOF")));
        assert!(error && dirty, "解析失败但仍有内存临时修改时两个状态都要保留：{text}");
        assert!(text.contains("解析失败") && text.contains("未落盘"), "{text}");
        let (text, error, dirty) = status_line(&tuning_state(BTreeMap::new(), BTreeMap::new(), false, None));
        assert!(!error && !dirty);
        assert_eq!(text, "文件不存在，保存后自动生效");
    }

    /// 未启用时覆盖表为空，调参不读盘、不影响正式路径。
    #[test]
    fn overrides_are_empty_when_disabled()
    {
        assert!(!enabled());
        assert!(overrides().is_empty());
        assert_eq!(revision(), 0);
    }
}

//! 显示桌面期间的独立应用层层级维护。
//!
//! `Win+D` / 显示桌面按钮会把 Explorer 的桌面壳抬到普通窗口上方，单独贴着桌面壳的应用层会被桌面壳盖住。
//! 这里参考 Rainmeter 的 On Desktop 层做法，但不注入 Explorer、不挂父级、不监听壁纸：
//! - 隐藏哨兵始终压到普通 Z 序最底部；桌面壳被抬高后哨兵会落到它后面，据此识别“正在显示桌面”；
//! - 进入显示桌面：隐藏辅助窗口临时放到最靠后的 Topmost 位置，独立应用层紧跟其下（仍在既有置顶窗口之下）；
//! - 退出显示桌面：辅助窗口放回底部，独立应用层重新锚回桌面壳上方、普通窗口下方。
//!
//! 常驻主循环在每次醒来（前台 WinEvent 会立即唤醒）以及空闲上限 100ms 内检查状态，不新开轮询线程。

use std::ffi::c_void;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW, GA_ROOT, GWLP_USERDATA, GWL_EXSTYLE, GW_HWNDNEXT,
    GetAncestor, GetTopWindow, GetWindow, GetWindowLongPtrW, HWND_BOTTOM, HWND_TOPMOST, IsIconic, IsWindow, IsWindowVisible, RegisterClassExW,
    SendMessageW, SetWindowLongPtrW, SET_WINDOW_POS_FLAGS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSENDCHANGING, SWP_NOSIZE,
    SW_SHOWNOACTIVATE, SetWindowPos, ShowWindow, WNDCLASSEXW, WM_KEYDOWN, WM_KILLFOCUS, WM_SYSKEYDOWN, WM_USER, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};
use serde_json::json;

use crate::backend::platform::windows::{ShellDesktopState, anchor_layer_above_shell};
use crate::native_ui::render::layer_trace;

/// 哨兵、辅助窗口的隐藏顶层窗口类。
const MARKER_CLASS: PCWSTR = w!("DesktopToolsDesktopZOrderMarker");
/// 显式焦点代理的隐藏顶层窗口类；与层级标记分开，使代理可以承接键盘消息并转发真实宿主。
const FOCUS_PROXY_CLASS: PCWSTR = w!("DesktopToolsKeyboardFocusProxy");
/// 始终处于普通 Z 序最底部的哨兵标题；用于判断桌面壳是否被抬到它上方。
const SENTINEL_TITLE: PCWSTR = w!("DesktopTools 显示桌面哨兵");
/// 显示桌面期间作为最靠后 Topmost 参照物的辅助窗口标题。
const HELPER_TITLE: PCWSTR = w!("DesktopTools 显示桌面辅助");
/// 显式指针或菜单交接时承载系统前台身份的隐藏代理标题；它不绘制，也不参与显示桌面置顶参照。
const FOCUS_PROXY_TITLE: PCWSTR = w!("DesktopTools 键盘焦点前台代理");
/// 层间调整标志：不改几何、不激活、不抢 owner 顺序、不向窗口回送 WINDOWPOS 变更。
const Z_FLAGS: SET_WINDOW_POS_FLAGS = SET_WINDOW_POS_FLAGS(SWP_NOMOVE.0 | SWP_NOSIZE.0 | SWP_NOACTIVATE.0 | SWP_NOOWNERZORDER.0 | SWP_NOSENDCHANGING.0);
/// 前台 WinEvent 之外的兜底检查间隔；不阻塞主循环，也不会空闲时高频空转（主循环空闲节拍 ≥120ms）。
const PROBE_INTERVAL: Duration = Duration::from_millis(100);
/// 仅在整组已置顶时允许前台信号提前预告退出；真实哨兵确认或期限到达即撤回。
const ANTICIPATE_TIMEOUT: Duration = Duration::from_millis(500);

/// 将保存的整数还原为 HWND。
fn raw_hwnd(raw: isize) -> HWND { HWND(raw as *mut c_void) }

/// 隐藏标记窗口过程：只承载窗口存在性与层级探测，不接收或转发输入。
unsafe extern "system" fn marker_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT
{
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// 隐藏焦点代理窗口过程：自己持有系统前台与键盘焦点，只把键盘输入和失焦同步转给 GWLP_USERDATA 指向的真实宿主。
unsafe extern "system" fn focus_proxy_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT
{
    match message
    {
        WM_KEYDOWN | WM_SYSKEYDOWN | WM_KILLFOCUS =>
        {
            let target = raw_hwnd(unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) });
            if !target.0.is_null() && unsafe { IsWindow(Some(target)) }.as_bool()
            {
                return unsafe { SendMessageW(target, message, Some(wparam), Some(lparam)) };
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// 注册隐藏标记窗口类；进程内已存在同名类时视为成功。
fn register_marker_class(instance: HINSTANCE) -> Result<(), String>
{
    let class = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        lpfnWndProc: Some(marker_proc),
        hInstance: instance,
        lpszClassName: MARKER_CLASS,
        ..Default::default()
    };
    if unsafe { RegisterClassExW(&class) } == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS
    {
        return Err(format!("注册显示桌面层级标记窗口类失败：{:?}", unsafe { GetLastError() }));
    }
    let proxy_class = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(focus_proxy_proc), hInstance: instance, lpszClassName: FOCUS_PROXY_CLASS, ..Default::default() };
    if unsafe { RegisterClassExW(&proxy_class) } == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS
    {
        return Err(format!("注册键盘焦点代理窗口类失败：{:?}", unsafe { GetLastError() }));
    }
    Ok(())
}

/// 常驻运行期间持有的显示桌面层级管理器；Drop 销毁隐藏标记窗口。
pub(super) struct ShowDesktopLayer
{
    /// 始终压到普通 Z 序底部、用于状态探测的隐藏哨兵。
    sentinel: HWND,
    /// 显示桌面时临时作为最后一层 Topmost 参照的隐藏辅助窗口。
    helper: HWND,
    /// 只承载本线程的前台与键盘焦点：显式交接由它成为前台，键盘输入与失焦同步转给真实宿主，避免宿主被系统抬到普通窗口上方。
    focus_proxy: HWND,
    /// 当前是否处于显示桌面模式。
    active: bool,
    /// 上次探测时间；前台事件可立即唤醒主循环，空闲兜底按 PROBE_INTERVAL。
    last_probe: Instant,
    /// 当前故障是否已告警，避免主循环每轮重复刷日志。
    warned: bool,
    /// 仅在整组已进入临时 Topmost 后，外部普通应用回到前台时短暂预告退出的截止时刻；永不预告进入。
    exit_anticipated_until: Option<Instant>,
    /// 最近一次普通带成功锚定的 Explorer 宿主；Win+D 提前退出后实际宿主再迁移时，即使整组已普通也重锚到新壳。
    normal_anchor_host: Option<isize>,
    /// 普通带宿主位置未被当前锚定确认：提前退出按旧壳临时锚定，或显式焦点激活后暂未重锚/邻居校验失败。
    /// 只要还不是可验证的普通带位置，就由下一轮协调重新锚定，不能仅凭 WS_EX_TOPMOST 为 0 当作健康。
    reanchor_pending: bool,
}

/// 一组的实际层级形态：必须全组处于目标形态；任何混合状态都不可视为健康或“等下次状态翻转再修”。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LayerPresence
{
    /// 辅助窗口与全部宿主均为普通（非置顶）。
    Normal,
    /// 辅助窗口与全部宿主均在临时 Topmost 带。
    Raised,
    /// 部分置顶、辅助窗残留或宿主窗口失效：必须立即整组协调。
    Mixed,
}

/// 按实际置顶数量分类整组层级；即使 desired 与上次 active 相同，混合状态也必须触发修复。
fn classify_layer_presence(screen_count: usize, topmost_hosts: usize, helper_topmost: bool) -> LayerPresence
{
    if screen_count > 0 && helper_topmost && topmost_hosts == screen_count
    {
        LayerPresence::Raised
    }
    else if !helper_topmost && topmost_hosts == 0
    {
        LayerPresence::Normal
    }
    else
    {
        LayerPresence::Mixed
    }
}

/// 轨迹里的整组形态名称，与 `LayerPresence` 三态一一对应。
fn layer_presence_label(presence: LayerPresence) -> &'static str
{
    match presence
    {
        LayerPresence::Normal => "normal",
        LayerPresence::Raised => "raised",
        LayerPresence::Mixed => "mixed",
    }
}

/// 普通带是否已经健康且无需移动。未置顶不等于层级正确：显式焦点激活或退出预判可能留有未确认位置。
/// 待重锚时，只有仍真实显示桌面且已按当前壳临时锚定才暂缓重复移动；真实哨兵退出后必须再锚一次。
fn normal_layer_settled(presence: LayerPresence, active: bool, reanchor_pending: bool, actual_raised: bool, normal_anchor_host: Option<isize>, current_host: isize) -> bool
{
    if presence != LayerPresence::Normal || active
    {
        return false;
    }
    if !reanchor_pending
    {
        return true;
    }
    actual_raised && normal_anchor_host == Some(current_host)
}

/// 合并真实桌面哨兵状态与短暂的退出预判；期限只在整组已置顶时开始计时。
///
/// 进入只能由真实哨兵确认，普通点击 WorkerW 或前台切换不能把整组提前置顶。只有已确认处于置顶显示桌面态时，
/// 外部普通应用回到前台才允许在哨兵真正退出前短暂提前降层；真实状态确认或期限到达即解除。
fn resolve_desired_layer(actual: bool, exit_anticipated_until: Option<Instant>, now: Instant) -> (bool, Option<Instant>)
{
    if !actual
    {
        return (false, None);
    }
    match exit_anticipated_until
    {
        Some(deadline) if now < deadline => (false, Some(deadline)),
        _ => (true, None),
    }
}

impl ShowDesktopLayer
{
    /// 在当前已知哨兵/辅助窗与壳上下文下写一条带 Z 序快照的轨迹；关闭轨迹时不采集任何窗口事实。
    pub(super) fn trace_snapshot(&self, kind: &str, screens: &[HWND], shell: ShellDesktopState, extra: serde_json::Value)
    {
        if !layer_trace::enabled()
        {
            return;
        }
        layer_trace::record_snapshot(kind, layer_trace::SnapshotContext { shell_host: shell.explorer_host, screens, sentinel: Some(self.sentinel), helper: Some(self.helper) }, extra);
    }

    /// 显式焦点激活可能把普通带宿主抬到活动窗口位置；交给下一轮整组协调重新验证并锚定。
    pub(super) fn request_normal_reanchor(&mut self)
    {
        self.reanchor_pending = true;
    }

    /// 创建隐藏哨兵与辅助窗口，初始都放在普通 Z 序底部；此阶段没有窗口可见。
    pub(super) fn new() -> Result<Self, String>
    {
        let instance = HINSTANCE(unsafe { GetModuleHandleW(None) }.map_err(|error| format!("读取模块实例失败：{error}"))?.0);
        register_marker_class(instance)?;
        let ex_style = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        let sentinel = unsafe { CreateWindowExW(ex_style, MARKER_CLASS, SENTINEL_TITLE, WS_POPUP, 0, 0, 1, 1, None, None, Some(instance), None) }
            .map_err(|error| format!("创建显示桌面哨兵失败：{error}"))?;
        let helper = match unsafe { CreateWindowExW(ex_style, MARKER_CLASS, HELPER_TITLE, WS_POPUP, 0, 0, 1, 1, None, None, Some(instance), None) }
        {
            Ok(helper) => helper,
            Err(error) =>
            {
                unsafe { let _ = DestroyWindow(sentinel); }
                return Err(format!("创建显示桌面辅助窗口失败：{error}"));
            }
        };
        let focus_proxy = match unsafe { CreateWindowExW(WS_EX_TOOLWINDOW, FOCUS_PROXY_CLASS, FOCUS_PROXY_TITLE, WS_POPUP, 0, 0, 1, 1, None, None, Some(instance), None) }
        {
            Ok(proxy) => proxy,
            Err(error) =>
            {
                unsafe {
                    let _ = DestroyWindow(helper);
                    let _ = DestroyWindow(sentinel);
                }
                return Err(format!("创建键盘焦点前台代理失败：{error}"));
            }
        };
        for marker in [sentinel, helper, focus_proxy]
        {
            unsafe { SetWindowPos(marker, Some(HWND_BOTTOM), 0, 0, 0, 0, Z_FLAGS) }.map_err(|error| format!("初始化显示桌面标记层级失败：{error}"))?;
        }
        Ok(Self { sentinel, helper, focus_proxy, active: false, last_probe: Instant::now(), warned: false, exit_anticipated_until: None, normal_anchor_host: None, reanchor_pending: false })
    }

    /// 隐藏前台与键盘代理句柄；周期清理据此识别本应用激活状态。
    pub(super) fn focus_proxy(&self) -> HWND
    {
        self.focus_proxy
    }

    /// 为一次显式交接绑定真实宿主并返回仍有效的代理；代理或宿主失效时返回空句柄，由调用方回退宿主焦点。
    pub(super) fn prepare_focus_proxy(&self, target: HWND) -> HWND
    {
        if target.0.is_null() || self.focus_proxy.0.is_null() || !unsafe { IsWindow(Some(self.focus_proxy)) }.as_bool() || !unsafe { IsWindow(Some(target)) }.as_bool()
        {
            return HWND::default();
        }
        unsafe {
            SetWindowLongPtrW(self.focus_proxy, GWLP_USERDATA, target.0 as isize);
        }
        self.focus_proxy
    }

    /// 哨兵是否已经落到给定桌面根窗口之后（Z 序下方）；是则说明桌面壳已被抬高。
    fn desktop_is_raised(&self, shell_root: HWND) -> bool
    {
        let found = unsafe { FindWindowExW(None, Some(shell_root), MARKER_CLASS, SENTINEL_TITLE) }.unwrap_or_default();
        found == self.sentinel
    }

    /// Win+D 会先最小化普通应用窗口；独立宿主不激活且不进任务栏，仍可能在进入瞬间已成最小化状态。
    /// 最小化窗口留在 Topmost 之外时，相对辅助窗的 SetWindowPos 可能返回成功却不改 WS_EX_TOPMOST。
    /// 因此整组进入或退出前先以不激活方式恢复本程序自己的宿主，并验证它确实可见、未最小化。
    fn ensure_host_ready(hwnd: HWND) -> Result<(), String>
    {
        if !unsafe { IsWindow(Some(hwnd)) }.as_bool()
        {
            return Err(format!("独立应用层 0x{:X} 已失效", hwnd.0 as usize));
        }
        if unsafe { IsIconic(hwnd) }.as_bool() || !unsafe { IsWindowVisible(hwnd) }.as_bool()
        {
            let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        }
        if unsafe { IsIconic(hwnd) }.as_bool() || !unsafe { IsWindowVisible(hwnd) }.as_bool()
        {
            return Err(format!("独立应用层 0x{:X} 未能以不激活方式恢复为可见非最小化窗口", hwnd.0 as usize));
        }
        Ok(())
    }

    /// 进入显示桌面：辅助窗口成为最靠后的现有 Topmost 窗口，全部应用层紧跟其后（也在既有置顶应用之下）。
    fn raise_for_desktop(&self, screens: &[HWND], shell: ShellDesktopState) -> Result<(), String>
    {
        let shell_root = unsafe { GetAncestor(raw_hwnd(shell.explorer_host), GA_ROOT) };
        if shell_root.0.is_null() || !unsafe { IsWindow(Some(shell_root)) }.as_bool()
        {
            return Err("桌面根窗口失效，无法为显示桌面分层".to_string());
        }
        self.trace_snapshot("raise_before", screens, shell, json!({ "active": self.active, "reanchor_pending": self.reanchor_pending, "anticipated_exit": self.exit_anticipated_until.is_some() }));
        // 先进入 Topmost 带顶部，再按 Z 序找到既有置顶带中最低的一层，把辅助窗口插到它后面（成为最靠后的 Topmost）。
        if let Err(error) = unsafe { SetWindowPos(self.helper, Some(HWND_TOPMOST), 0, 0, 0, 0, Z_FLAGS) }
        {
            let message = format!("显示桌面：辅助窗口置顶失败：{error}");
            self.trace_snapshot("raise_failed", screens, shell, json!({ "stage": "helper_topmost", "error": &message }));
            return Err(message);
        }
        // 从真正的顶层链顶向下枚举到桌面根之前；不能从 shell_root 直接 GetWindow(GW_HWNDPREV)，
        // 那会折进 Progman/WorkerW 的子窗，拿子句柄做顶层相对插入会被系统拒绝。
        let mut topmost_candidates = Vec::new();
        let mut cursor = unsafe { GetTopWindow(None) }.unwrap_or_default();
        for _ in 0..4096
        {
            if cursor.0.is_null() || cursor == shell_root
            {
                break;
            }
            if cursor != self.helper && unsafe { IsWindowVisible(cursor) }.as_bool() && unsafe { GetAncestor(cursor, GA_ROOT) } == cursor
            {
                let ex_style = unsafe { GetWindowLongPtrW(cursor, GWL_EXSTYLE) } as u32;
                if ex_style & WS_EX_TOPMOST.0 != 0
                {
                    topmost_candidates.push(cursor);
                }
            }
            cursor = unsafe { GetWindow(cursor, GW_HWNDNEXT) }.unwrap_or_default();
        }
        let mut placed_after_existing_topmost = false;
        let mut denied_candidate = None;
        let mut selected_boundary = HWND::default();
        let candidate_count = topmost_candidates.len();
        // 逆序从既有置顶带最底层向上试：正常把辅助窗插到最靠后的置顶窗口之后；
        // 个别系统/跨进程置顶窗口可能拒绝作为相对插入边界，则继续尝试下一个候选（Rainmeter 同策略）。
        for candidate in topmost_candidates.into_iter().rev()
        {
            match unsafe { SetWindowPos(self.helper, Some(candidate), 0, 0, 0, 0, Z_FLAGS) }
            {
                Ok(()) =>
                {
                    placed_after_existing_topmost = true;
                    selected_boundary = candidate;
                    break;
                }
                Err(error) =>
                {
                    if denied_candidate.is_none()
                    {
                        denied_candidate = Some(format!("0x{:X}（{error}）", candidate.0 as usize));
                    }
                }
            }
        }
        if placed_after_existing_topmost
        {
            let helper_ex = unsafe { GetWindowLongPtrW(self.helper, GWL_EXSTYLE) } as u32;
            crate::log_info!("显示桌面：辅助窗口已定位到既有可见置顶边界 0x{:X} 之后（helper=0x{:X} ex=0x{helper_ex:X}，候选={candidate_count} 个）", selected_boundary.0 as usize, self.helper.0 as usize);
        }
        else if let Some(candidate) = denied_candidate
        {
            crate::log_warn!("显示桌面：辅助窗口未找到可插入的既有置顶边界，保持在 Topmost 带顶部；首个被拒候选={candidate}");
        }
        let helper_ex = unsafe { GetWindowLongPtrW(self.helper, GWL_EXSTYLE) } as u32;
        if helper_ex & WS_EX_TOPMOST.0 == 0
        {
            let message = format!("显示桌面：辅助窗口 0x{:X} 放入 Topmost 后真实样式仍非置顶（ex=0x{helper_ex:X}）", self.helper.0 as usize);
            self.trace_snapshot("raise_failed", screens, shell, json!({ "stage": "helper_topmost_verify", "error": &message, "helper_ex": format!("0x{helper_ex:X}") }));
            return Err(message);
        }
        for hwnd in screens
        {
            if let Err(error) = Self::ensure_host_ready(*hwnd)
            {
                self.trace_snapshot("raise_failed", screens, shell, json!({ "stage": "host_ready", "target": format!("0x{:X}", hwnd.0 as usize), "error": &error }));
                return Err(error);
            }
            if let Err(error) = unsafe { SetWindowPos(*hwnd, Some(self.helper), 0, 0, 0, 0, Z_FLAGS) }
            {
                let message = format!("显示桌面：应用层 0x{:X} 抬到桌面壳上方失败：{error}", hwnd.0 as usize);
                self.trace_snapshot("raise_failed", screens, shell, json!({ "stage": "host_after_helper", "target": format!("0x{:X}", hwnd.0 as usize), "error": &message }));
                return Err(message);
            }
            let mut ex_style = unsafe { GetWindowLongPtrW(*hwnd, GWL_EXSTYLE) } as u32;
            if ex_style & WS_EX_TOPMOST.0 == 0
            {
                // 个别 Win+D 最小化/迁移瞬间相对插入会返回成功但保持普通层。先显式置顶确认状态边界，再重新插到辅助窗之后，
                // 仍保持“既有用户置顶窗之下、辅助窗之后”的最终顺序；两次都核对真实样式，失败则交整组回滚并下次重试。
                if let Err(error) = unsafe { SetWindowPos(*hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, Z_FLAGS) }
                {
                    let message = format!("显示桌面：应用层 0x{:X} 显式置顶兜底失败：{error}", hwnd.0 as usize);
                    self.trace_snapshot("raise_failed", screens, shell, json!({ "stage": "host_explicit_topmost", "target": format!("0x{:X}", hwnd.0 as usize), "error": &message }));
                    return Err(message);
                }
                ex_style = unsafe { GetWindowLongPtrW(*hwnd, GWL_EXSTYLE) } as u32;
                if ex_style & WS_EX_TOPMOST.0 != 0
                {
                    if let Err(error) = unsafe { SetWindowPos(*hwnd, Some(self.helper), 0, 0, 0, 0, Z_FLAGS) }
                    {
                        let message = format!("显示桌面：应用层 0x{:X} 显式置顶后回插辅助窗之后失败：{error}", hwnd.0 as usize);
                        self.trace_snapshot("raise_failed", screens, shell, json!({ "stage": "host_reinsert_after_helper", "target": format!("0x{:X}", hwnd.0 as usize), "error": &message }));
                        return Err(message);
                    }
                    ex_style = unsafe { GetWindowLongPtrW(*hwnd, GWL_EXSTYLE) } as u32;
                }
            }
            if ex_style & WS_EX_TOPMOST.0 == 0
            {
                let message = format!("显示桌面：应用层 0x{:X} 未进入辅助窗口所在的置顶层（ex=0x{ex_style:X}，helper=0x{:X} ex=0x{helper_ex:X}）", hwnd.0 as usize, self.helper.0 as usize);
                self.trace_snapshot("raise_failed", screens, shell, json!({ "stage": "host_topmost_verify", "target": format!("0x{:X}", hwnd.0 as usize), "error": &message }));
                return Err(message);
            }
        }
        self.trace_snapshot("raise_after", screens, shell, json!({ "ok": true, "boundary": format!("0x{:X}", selected_boundary.0 as usize), "candidates": candidate_count, "placed_after_existing_topmost": placed_after_existing_topmost }));
        Ok(())
    }

    /// 退出显示桌面：先把辅助窗口与全部宿主一起清除 Topmost 并放到底部，再逐个锚回桌面壳上方、普通窗口下方。
    ///
    /// 两阶段整组处理保证任何锚定失败都不会把部分屏继续留在可见 Topmost 带：失败时最坏是部分宿主暂时位于桌面壳下方，
    /// 下一轮按实际状态重试；不会像先改一屏再校验下一屏那样留下“一屏置顶、一屏普通”的半完成状态。
    /// 不隐藏、不重建、不重合成画面。
    fn lower_for_windows(&self, screens: &[HWND], shell: ShellDesktopState) -> Result<(), String>
    {
        self.trace_snapshot("lower_before", screens, shell, json!({ "active": self.active, "reanchor_pending": self.reanchor_pending, "anticipated_exit": self.exit_anticipated_until.is_some() }));
        if let Err(error) = unsafe { SetWindowPos(self.helper, Some(HWND_BOTTOM), 0, 0, 0, 0, Z_FLAGS) }
        {
            let message = format!("退出显示桌面：辅助窗口放回底部失败：{error}");
            self.trace_snapshot("lower_failed", screens, shell, json!({ "stage": "helper_bottom", "error": &message }));
            return Err(message);
        }
        let mut clear_error = None;
        // 第一阶段：全部宿主先退出 Topmost。HWND_BOTTOM 会清除 WS_EX_TOPMOST（真机隔离实验与 Win32 文档一致）。
        for hwnd in screens
        {
            if let Err(error) = Self::ensure_host_ready(*hwnd)
            {
                self.trace_snapshot("lower_host_failed", screens, shell, json!({ "stage": "host_ready", "target": format!("0x{:X}", hwnd.0 as usize), "error": &error }));
                if clear_error.is_none()
                {
                    clear_error = Some(format!("退出显示桌面：{error}"));
                }
                continue;
            }
            if let Err(error) = unsafe { SetWindowPos(*hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, Z_FLAGS) }
            {
                let message = format!("退出显示桌面：应用层 0x{:X} 退出 Topmost 失败：{error}", hwnd.0 as usize);
                self.trace_snapshot("lower_host_failed", screens, shell, json!({ "stage": "clear_topmost", "target": format!("0x{:X}", hwnd.0 as usize), "error": &message }));
                if clear_error.is_none()
                {
                    clear_error = Some(message);
                }
            }
        }
        if let Some(error) = clear_error
        {
            self.trace_snapshot("lower_failed", screens, shell, json!({ "stage": "clear_topmost", "error": &error }));
            return Err(error);
        }
        // 第二阶段：全部宿主重新插回当前可见桌面壳与普通窗口之间；逐个记录但尝试恢复整组，避免漏掉另一屏。
        let mut anchor_error = None;
        for hwnd in screens
        {
            let target = format!("0x{:X}", hwnd.0 as usize);
            self.trace_snapshot("reanchor_before", screens, shell, json!({ "source": "lower_for_windows", "target": target }));
            match anchor_layer_above_shell(*hwnd, shell)
            {
                Ok(()) => self.trace_snapshot("reanchor_after", screens, shell, json!({ "source": "lower_for_windows", "target": target, "ok": true })),
                Err(error) =>
                {
                    let message = format!("独立应用层 0x{:X}：{error}", hwnd.0 as usize);
                    self.trace_snapshot("reanchor_failed", screens, shell, json!({ "source": "lower_for_windows", "target": target, "error": &message }));
                    if anchor_error.is_none()
                    {
                        anchor_error = Some(message);
                    }
                }
            }
        }
        match anchor_error
        {
            Some(error) => {
                self.trace_snapshot("lower_failed", screens, shell, json!({ "stage": "anchor", "error": &error }));
                Err(error)
            }
            None => {
                self.trace_snapshot("lower_after", screens, shell, json!({ "ok": true }));
                Ok(())
            }
        }
    }

    /// 读取两块宿主与辅助窗的真实 WS_EX_TOPMOST，不能只相信内存中的 active 状态。
    fn layer_presence(&self, screens: &[HWND]) -> LayerPresence
    {
        let mut topmost_hosts = 0usize;
        let mut all_ready = true;
        for hwnd in screens
        {
            if !unsafe { IsWindow(Some(*hwnd)) }.as_bool() || !unsafe { IsWindowVisible(*hwnd) }.as_bool() || unsafe { IsIconic(*hwnd) }.as_bool()
            {
                all_ready = false;
                continue;
            }
            if unsafe { GetWindowLongPtrW(*hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0 != 0
            {
                topmost_hosts += 1;
            }
        }
        if !all_ready
        {
            return LayerPresence::Mixed;
        }
        let helper_topmost = unsafe { GetWindowLongPtrW(self.helper, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0 != 0;
        classify_layer_presence(screens.len(), topmost_hosts, helper_topmost)
    }

    /// 按当前可见桌面壳与真实整组状态协调一次：目标是全部宿主与辅助窗一起进入或退出 Topmost。
    ///
    /// - 状态健康且与上次模式一致时不移动任何窗口；
    /// - active 与 desired 相同但实际出现部分置顶时仍立即修复，不再等下一次状态翻转；
    /// - 进入失败回滚整组到普通层级；退出失败保留“未完成退出”的 active，让下一次探测继续整组收敛。
    fn reconcile(&mut self, screens: &[HWND], shell: ShellDesktopState) -> Result<(), String>
    {
        let shell_root = unsafe { GetAncestor(raw_hwnd(shell.explorer_host), GA_ROOT) };
        if shell_root.0.is_null() || !unsafe { IsWindow(Some(shell_root)) }.as_bool() || !unsafe { IsWindowVisible(shell_root) }.as_bool()
        {
            self.trace_snapshot("reconcile_failed", screens, shell, json!({ "stage": "shell_invalid", "active": self.active, "reanchor_pending": self.reanchor_pending }));
            return Err("桌面根窗口当前失效或不可见，等待 Explorer 拓扑确认后重新定位".to_string());
        }
        let actual = self.desktop_is_raised(shell_root);
        // 进入只能由真实哨兵确认；已进入后普通应用恢复前台可短暂预告退出，确认退出或超时仍按真实哨兵为准。
        let (desired, next_exit_anticipated_until) = resolve_desired_layer(actual, self.exit_anticipated_until, Instant::now());
        self.exit_anticipated_until = next_exit_anticipated_until;
        let presence = self.layer_presence(screens);
        if desired
        {
            if presence == LayerPresence::Raised
            {
                // 真实状态已是完整置顶组（例如刚由拓扑路径恢复），只同步状态，不重复移动窗口。
                if !self.active
                {
                    self.active = true;
                    crate::log_info!("显示桌面层：真实整组状态已在临时 Topmost 带，已确认显示桌面模式（{} 屏）", screens.len());
                    self.trace_snapshot("state_confirmed", screens, shell, json!({ "reason": "already_raised", "presence": layer_presence_label(presence) }));
                }
                self.reanchor_pending = false;
                self.warned = false;
                return Ok(());
            }
            match self.raise_for_desktop(screens, shell)
            {
                Ok(()) =>
                {
                    if self.layer_presence(screens) != LayerPresence::Raised
                    {
                        let _ = self.lower_for_windows(screens, shell);
                        self.active = false;
                        let message = "显示桌面：整组置顶后复核仍非完整 Topmost 状态".to_string();
                        self.trace_snapshot("reconcile_failed", screens, shell, json!({ "stage": "raise_verify", "active": self.active, "error": &message }));
                        return Err(message);
                    }
                    self.active = true;
                    self.reanchor_pending = false;
                    self.warned = false;
                    crate::log_info!("显示桌面层：桌面壳已抬高，独立应用层临时位于桌面壳上方、既有置顶窗口下方（{} 屏）", screens.len());
                    Ok(())
                }
                Err(error) =>
                {
                    // 进入失败或部分宿主已置顶时回滚整组到普通层级；下一次探测按真实状态重试。
                    let rollback = self.lower_for_windows(screens, shell);
                    self.active = false;
                    if let Err(rollback_error) = rollback
                    {
                        let message = format!("{error}；整组回滚亦失败：{rollback_error}");
                        self.trace_snapshot("reconcile_failed", screens, shell, json!({ "stage": "raise_rollback_failed", "active": self.active, "error": &message }));
                        return Err(message);
                    }
                    self.trace_snapshot("reconcile_failed", screens, shell, json!({ "stage": "raise_rolled_back", "active": self.active, "error": &error }));
                    Err(error)
                }
            }
        }
        else
        {
            if normal_layer_settled(presence, self.active, self.reanchor_pending, actual, self.normal_anchor_host, shell.explorer_host)
            {
                self.warned = false;
                return Ok(());
            }
            match self.lower_for_windows(screens, shell)
            {
                Ok(()) =>
                {
                    if self.layer_presence(screens) != LayerPresence::Normal
                    {
                        self.active = true;
                        let message = "退出显示桌面：整组清除后复核仍残留 Topmost".to_string();
                        self.trace_snapshot("reconcile_failed", screens, shell, json!({ "stage": "lower_verify", "active": self.active, "error": &message }));
                        return Err(message);
                    }
                    self.active = false;
                    self.normal_anchor_host = Some(shell.explorer_host);
                    // 提前按旧 WorkerW 退出时真实哨兵尚未迁移，记录待重锚；新 Progman 采纳后的下一次退出协调会绑定新宿主。
                    self.reanchor_pending = actual && self.exit_anticipated_until.is_some();
                    self.warned = false;
                    crate::log_info!("显示桌面层：已退出显示桌面，独立应用层恢复锚定在普通窗口下方、桌面壳上方");
                    self.trace_snapshot("state_confirmed", screens, shell, json!({ "reason": "lowered", "presence": layer_presence_label(presence), "reanchor_pending": self.reanchor_pending, "normal_anchor_host": format!("0x{:X}", shell.explorer_host as usize) }));
                    Ok(())
                }
                Err(error) =>
                {
                    self.active = true;
                    self.trace_snapshot("reconcile_failed", screens, shell, json!({ "stage": "lower_failed", "active": self.active, "error": &error }));
                    Err(error)
                }
            }
        }
    }

    /// 拓扑确认/迁移时立即按真实显示桌面状态与真实整组层级重新定位全部应用层；不等空闲探测节拍。
    pub(super) fn place_current(&mut self, screens: &[HWND], shell: ShellDesktopState) -> Result<(), String>
    {
        self.last_probe = Instant::now();
        self.reconcile(screens, shell)
    }

    /// 根据前台 WinEvent 只预告已置顶整组的退出：外部普通应用成为前台预示恢复窗口。
    /// 桌面壳成为前台既可能是普通点击也可能是 Win+D，不能当作进入证明。仅改变退出预判与本次强制探测，不直接移动窗口。
    /// 返回是否需要在未满普通探测节拍时立即协调。
    fn observe_foreground_hint(&mut self, hint: HWND, shell: ShellDesktopState, screens: &[HWND]) -> bool
    {
        let traced = layer_trace::enabled();
        let shell_root = unsafe { GetAncestor(raw_hwnd(shell.explorer_host), GA_ROOT) };
        let hint_root = unsafe { GetAncestor(hint, GA_ROOT) };
        if shell_root.0.is_null() || hint_root.0.is_null()
        {
            if traced
            {
                self.trace_snapshot("foreground_hint", screens, shell, json!({ "decision": "ignored_invalid_handle", "hint": layer_trace::window_info(hint), "active": self.active }));
            }
            return false;
        }
        let now = Instant::now();
        if hint_root == shell_root
        {
            // 旧系统 WorkerW 也会在普通点击桌面时成为前台；进入必须等真实哨兵确认，绝不在此前移窗。
            if traced
            {
                self.trace_snapshot("foreground_hint", screens, shell, json!({ "decision": "shell_root_ignored", "hint": layer_trace::window_info(hint_root), "active": self.active }));
            }
            return false;
        }
        // 显示桌面模式下普通应用开始恢复时，Explorer 会先把应用窗口激活为前台，DefView 迁回 Progman 的拓扑事件稍后才到。
        // 此时提前整组退出，避免自己的临时 Topmost 层在恢复动画开头盖住重新出现的工作窗口。
        if self.active && self.exit_anticipated_until.is_none() && Self::is_ordinary_foreground_window(hint_root)
        {
            self.exit_anticipated_until = Some(now + ANTICIPATE_TIMEOUT);
            if traced
            {
                self.trace_snapshot("foreground_hint", screens, shell, json!({ "decision": "anticipate_exit", "hint": layer_trace::window_info(hint_root), "active": self.active, "anticipated_ms": ANTICIPATE_TIMEOUT.as_millis() as u64 }));
            }
            crate::log_info!("显示桌面层：普通应用重新成为前台，提前退出整组 Topmost 过渡");
            return true;
        }
        if traced
        {
            self.trace_snapshot("foreground_hint", screens, shell, json!({ "decision": "unhandled", "hint": layer_trace::window_info(hint_root), "active": self.active, "already_anticipated": self.exit_anticipated_until.is_some(), "ordinary": Self::is_ordinary_foreground_window(hint_root) }));
        }
        false
    }

    /// 恢复提示只接受可见、非置顶的外部普通顶层窗口；置顶窗本来就在临时显示桌面层上方，不代表普通工作窗口已恢复。
    fn is_ordinary_foreground_window(root: HWND) -> bool
    {
        let mut pid = 0u32;
        unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(root, Some(&mut pid)); }
        if !unsafe { IsWindowVisible(root) }.as_bool() || pid == 0 || pid == std::process::id()
        {
            return false;
        }
        let ex = unsafe { GetWindowLongPtrW(root, GWL_EXSTYLE) } as u32;
        ex & WS_EX_TOPMOST.0 == 0
    }

    /// 每轮泵在前台事件后立即预判一次，其余按空闲节拍检查：壳暂不可见时留给拓扑事件采纳新宿主；
    /// 失败只告警一次并继续按真实状态整组重试。
    pub(super) fn refresh(&mut self, screens: &[HWND], shell: ShellDesktopState, foreground_hint: Option<HWND>)
    {
        let forced = foreground_hint.is_some_and(|hint| self.observe_foreground_hint(hint, shell, screens));
        if !forced && self.last_probe.elapsed() < PROBE_INTERVAL
        {
            return;
        }
        self.last_probe = Instant::now();
        let shell_root = unsafe { GetAncestor(raw_hwnd(shell.explorer_host), GA_ROOT) };
        if shell_root.0.is_null() || !unsafe { IsWindow(Some(shell_root)) }.as_bool() || !unsafe { IsWindowVisible(shell_root) }.as_bool()
        {
            return;
        }
        if let Err(error) = self.reconcile(screens, shell)
        {
            if !self.warned
            {
                self.warned = true;
                self.trace_snapshot("reconcile_failed", screens, shell, json!({ "stage": "refresh", "error": &error }));
                crate::log_warn!("显示桌面层：整组层级协调失败，将按真实状态继续重试：{error}");
            }
        }
    }
}

impl Drop for ShowDesktopLayer
{
    fn drop(&mut self)
    {
        unsafe {
            let _ = SetWindowLongPtrW(self.focus_proxy, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.focus_proxy);
            let _ = DestroyWindow(self.helper);
            let _ = DestroyWindow(self.sentinel);
        }
    }
}

#[cfg(test)]
mod tests
{
    use super::*;
    use windows::Win32::UI::WindowsAndMessaging::{IsWindowVisible, SWP_NOZORDER};

    /// 隐藏哨兵、辅助窗与焦点代理可创建且不可见，前两者自身层级调整标志不包含 SWP_NOZORDER；代理能绑定真实宿主且 Drop 后三个 HWND 都失效。
    #[test]
    fn hidden_zorder_markers_create_and_release_cleanly()
    {
        assert_eq!(Z_FLAGS.0 & SWP_NOZORDER.0, 0, "层级调整必须允许改 Z 序");
        let mut layer = ShowDesktopLayer::new().expect("创建隐藏显示桌面标记窗口");
        assert!(unsafe { IsWindow(Some(layer.sentinel)) }.as_bool());
        assert!(unsafe { IsWindow(Some(layer.helper)) }.as_bool());
        assert!(unsafe { IsWindow(Some(layer.focus_proxy)) }.as_bool());
        assert!(!unsafe { IsWindowVisible(layer.sentinel) }.as_bool());
        assert!(!unsafe { IsWindowVisible(layer.helper) }.as_bool());
        assert!(!unsafe { IsWindowVisible(layer.focus_proxy) }.as_bool());
        let proxy_style = unsafe { GetWindowLongPtrW(layer.focus_proxy, GWL_EXSTYLE) } as u32;
        assert_eq!(proxy_style & WS_EX_NOACTIVATE.0, 0, "焦点代理必须能被显式设为前台，不能带 WS_EX_NOACTIVATE");
        assert_eq!(proxy_style & WS_EX_TOOLWINDOW.0, WS_EX_TOOLWINDOW.0, "焦点代理不进入任务栏或普通 Alt+Tab 列表");
        let host = layer.helper;
        assert_eq!(layer.prepare_focus_proxy(host), layer.focus_proxy, "有效代理绑定真实宿主并返回自身作为前台与键盘焦点目标");
        assert_eq!(unsafe { GetWindowLongPtrW(layer.focus_proxy, GWLP_USERDATA) }, host.0 as isize, "代理转发目标来自自身用户数据，不串到哨兵或辅助窗");
        assert_eq!(layer.prepare_focus_proxy(HWND::default()), HWND::default(), "空宿主不得绑定到代理，调用方必须走宿主回退");
        assert!(!layer.active, "初始不假定正在显示桌面");
        assert!(!layer.reanchor_pending, "初始普通带按已锚定处理");
        layer.request_normal_reanchor();
        assert!(layer.reanchor_pending, "显式焦点可能抬起宿主，必须登记待重锚而非假定仍健康");
        let (sentinel, helper, proxy) = (layer.sentinel, layer.helper, layer.focus_proxy);
        drop(layer);
        assert!(!unsafe { IsWindow(Some(sentinel)) }.as_bool(), "哨兵必须随运行器销毁");
        assert!(!unsafe { IsWindow(Some(helper)) }.as_bool(), "辅助窗口必须随运行器销毁");
        assert!(!unsafe { IsWindow(Some(proxy)) }.as_bool(), "焦点代理必须随运行器销毁");
    }

    /// 焦点代理的真实窗口过程必须把普通键、系统键与失焦同步转给绑定宿主，并原样返回宿主处理结果；无关消息不转。
    #[test]
    fn focus_proxy_forwards_keyboard_and_focus_messages_to_bound_host_window()
    {
        unsafe extern "system" fn echo_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT
        {
            match message
            {
                WM_KEYDOWN => LRESULT(0x1234),
                WM_SYSKEYDOWN => LRESULT(wparam.0 as isize),
                WM_KILLFOCUS => LRESULT(0x5678),
                WM_USER => LRESULT(0x2211),
                _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
            }
        }

        let instance = HINSTANCE(unsafe { GetModuleHandleW(None) }.expect("读取测试模块实例").0);
        let test_class = w!("DesktopToolsFocusProxyForwardingTestWindow");
        let wc = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(echo_proc), hInstance: instance, lpszClassName: test_class, ..Default::default() };
        if unsafe { RegisterClassExW(&wc) } == 0
        {
            assert_eq!(unsafe { GetLastError() }, ERROR_CLASS_ALREADY_EXISTS, "测试转发窗口类必须可注册");
        }
        let target = unsafe { CreateWindowExW(WS_EX_TOOLWINDOW, test_class, w!("DesktopToolsFocusProxyForwardingTestTarget"), WS_POPUP, 0, 0, 1, 1, None, None, Some(instance), None) }.expect("创建真实转发目标窗口");
        let layer = ShowDesktopLayer::new().expect("创建焦点代理");
        assert_eq!(layer.prepare_focus_proxy(target), layer.focus_proxy, "有效目标绑定到代理");
        unsafe {
            assert_eq!(SendMessageW(layer.focus_proxy, WM_KEYDOWN, Some(WPARAM(0x41)), Some(LPARAM(0x123))).0, 0x1234, "普通按键必须同步交给宿主并返回其结果");
            assert_eq!(SendMessageW(layer.focus_proxy, WM_SYSKEYDOWN, Some(WPARAM(0x42)), Some(LPARAM(0x456))).0, 0x42, "系统键必须原样携带参数交给宿主");
            assert_eq!(SendMessageW(layer.focus_proxy, WM_KILLFOCUS, Some(WPARAM(0)), Some(LPARAM(0))).0, 0x5678, "代理失焦必须转给宿主以清理输入态");
            assert_eq!(SendMessageW(layer.focus_proxy, WM_USER, Some(WPARAM(0)), Some(LPARAM(0))).0, 0, "非键盘与失焦消息不转发，避免代理变成通用消息路由");
            let _ = DestroyWindow(target);
        }
    }

    /// 只有全组状态一致才算健康：两屏只有一屏置顶、辅助窗单独置顶或两屏置顶而辅助窗普通都必须判为混合并触发整组修复。
    #[test]
    fn layer_presence_requires_complete_group_not_partial_topmost()
    {
        assert_eq!(classify_layer_presence(2, 0, false), LayerPresence::Normal, "无宿主置顶且辅助窗普通为正常");
        assert_eq!(classify_layer_presence(2, 2, true), LayerPresence::Raised, "全部宿主与辅助窗一起置顶才算显示桌面健康");
        assert_eq!(classify_layer_presence(2, 1, true), LayerPresence::Mixed, "两屏只有一屏置顶的半完成状态必须修复");
        assert_eq!(classify_layer_presence(2, 0, true), LayerPresence::Mixed, "只有辅助窗残留 Topmost 必须清理");
        assert_eq!(classify_layer_presence(2, 1, false), LayerPresence::Mixed, "宿主置顶而辅助窗已落底必须整组恢复");
        assert_eq!(classify_layer_presence(2, 2, false), LayerPresence::Mixed, "全部宿主 Topmost 而辅助窗正常不能视为健康");
        assert_eq!(classify_layer_presence(0, 0, false), LayerPresence::Normal, "空宿主集合不做置顶移动");
    }

    /// 未置顶不等于位置正确：显式焦点抬起或提前退出留下的普通带必须重锚；真实显示桌面期间按同壳临时锚定可暂缓。
    #[test]
    fn pending_normal_reanchor_is_not_settled_until_real_desktop_exits()
    {
        assert!(normal_layer_settled(LayerPresence::Normal, false, false, false, Some(0x10), 0x10), "无待重锚的完整普通带保持不动");
        assert!(!normal_layer_settled(LayerPresence::Normal, true, false, true, Some(0x10), 0x10), "整组仍在显示桌面态不得误判普通带已健康");
        assert!(!normal_layer_settled(LayerPresence::Raised, false, false, true, Some(0x10), 0x10), "置顶形态不进入普通带快速返回");
        assert!(normal_layer_settled(LayerPresence::Normal, false, true, true, Some(0x10), 0x10), "提前退出仍处真实显示桌面且已按同壳临时锚定时，不重复移动");
        assert!(!normal_layer_settled(LayerPresence::Normal, false, true, false, Some(0x10), 0x10), "真实显示桌面退出后，即使壳句柄未变、宿主非 Topmost，也必须重锚回普通窗口下");
        assert!(!normal_layer_settled(LayerPresence::Normal, false, true, true, Some(0x10), 0x20), "待重锚遇到新壳句柄必须按新壳重新定位");
    }

    /// 进入永远服从真实哨兵；只有已置顶时的退出可由普通应用前台信号短暂预告，确认或超时均服从真实哨兵。
    #[test]
    fn foreground_hint_only_anticipates_exit_and_never_raises_unconfirmed_layer()
    {
        let now = Instant::now();
        let past = now.checked_sub(Duration::from_millis(1)).expect("测试时钟可回退一毫秒");
        let deadline = now + Duration::from_millis(500);
        assert_eq!(resolve_desired_layer(false, None, now), (false, None), "无预判时普通层保持普通");
        assert_eq!(resolve_desired_layer(true, None, now), (true, None), "无预判时真实抬高进入置顶");
        assert_eq!(resolve_desired_layer(false, Some(deadline), now), (false, None), "即使遗留退出预判，哨兵未抬高时也不得持有任何置顶假设");
        assert_eq!(resolve_desired_layer(true, Some(deadline), now), (false, Some(deadline)), "只有已由真实哨兵确认置顶后，普通应用恢复前台才可短暂提前退出");
        assert_eq!(resolve_desired_layer(true, Some(past), now), (true, None), "退出预判超时仍为显示桌面则恢复置顶");
    }
}

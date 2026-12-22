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
    CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW, GA_ROOT, GWL_EXSTYLE, GW_HWNDNEXT, GetClassNameW,
    GetAncestor, GetTopWindow, GetWindow, GetWindowLongPtrW, HWND_BOTTOM, HWND_TOPMOST, IsIconic, IsWindow, IsWindowVisible, RegisterClassExW,
    SET_WINDOW_POS_FLAGS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSENDCHANGING, SWP_NOSIZE,
    SW_SHOWNOACTIVATE, SetWindowPos, ShowWindow, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};
use windows::core::{PCWSTR, w};

use crate::backend::platform::windows::{ShellDesktopState, anchor_layer_above_shell};

/// 哨兵、辅助窗口的隐藏顶层窗口类。
const MARKER_CLASS: PCWSTR = w!("DesktopToolsDesktopZOrderMarker");
/// 始终处于普通 Z 序最底部的哨兵标题；用于判断桌面壳是否被抬到它上方。
const SENTINEL_TITLE: PCWSTR = w!("DesktopTools 显示桌面哨兵");
/// 显示桌面期间作为最靠后 Topmost 参照物的辅助窗口标题。
const HELPER_TITLE: PCWSTR = w!("DesktopTools 显示桌面辅助");
/// 层间调整标志：不改几何、不激活、不抢 owner 顺序、不向窗口回送 WINDOWPOS 变更。
const Z_FLAGS: SET_WINDOW_POS_FLAGS = SET_WINDOW_POS_FLAGS(SWP_NOMOVE.0 | SWP_NOSIZE.0 | SWP_NOACTIVATE.0 | SWP_NOOWNERZORDER.0 | SWP_NOSENDCHANGING.0);
/// 前台 WinEvent 之外的兜底检查间隔；不阻塞主循环，也不会空闲时高频空转（主循环空闲节拍 ≥120ms）。
const PROBE_INTERVAL: Duration = Duration::from_millis(100);
/// 前台信号只是显示桌面过渡方向的预判；真实哨兵状态在期限内确认，过期仍未发生则回退普通协调。
const ANTICIPATE_TIMEOUT: Duration = Duration::from_millis(500);

/// 将保存的整数还原为 HWND。
fn raw_hwnd(raw: isize) -> HWND { HWND(raw as *mut c_void) }

/// 隐藏标记窗口过程：只承载窗口存在性，不接收或转发输入。
unsafe extern "system" fn marker_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT
{
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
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
    Ok(())
}

/// 常驻运行期间持有的显示桌面层级管理器；Drop 销毁隐藏标记窗口。
pub(super) struct ShowDesktopLayer
{
    /// 始终压到普通 Z 序底部、用于状态探测的隐藏哨兵。
    sentinel: HWND,
    /// 显示桌面时临时作为最后一层 Topmost 参照的隐藏辅助窗口。
    helper: HWND,
    /// 当前是否处于显示桌面模式。
    active: bool,
    /// 上次探测时间；前台事件可立即唤醒主循环，空闲兜底按 PROBE_INTERVAL。
    last_probe: Instant,
    /// 当前故障是否已告警，避免主循环每轮重复刷日志。
    warned: bool,
    /// 预判的过渡目标与期限：前台桌面宿主提示进入，普通应用回到前台提示退出；真实状态确认或超时即解除。
    anticipated: Option<(bool, Instant)>,
    /// 最近一次普通带成功锚定的 Explorer 宿主；Win+D 提前退出后实际宿主再迁移时，即使整组已普通也重锚到新壳。
    normal_anchor_host: Option<isize>,
    /// 普通应用提前恢复前台后，退出层级先按旧桌面壳临时锚定；宿主真正迁移时必须再按新壳重锚一次。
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

/// 合并真实桌面哨兵状态与短暂的前台预判。
///
/// 预判只在一个方向领先于系统迁移：真实状态已到目标时立即确认并解除预判；期限到了仍未发生则撤回预判，
/// 回到真实状态协调（可撤销误预判的层移动）。没有预判时永远服从真实状态，不持续假定显示桌面。
fn resolve_desired_layer(actual: bool, anticipated: Option<(bool, Instant)>, now: Instant) -> (bool, Option<(bool, Instant)>)
{
    match anticipated
    {
        Some((target, deadline)) if now < deadline && actual != target => (target, Some((target, deadline))),
        Some(_) => (actual, None),
        None => (actual, None),
    }
}

impl ShowDesktopLayer
{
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
        for marker in [sentinel, helper]
        {
            unsafe { SetWindowPos(marker, Some(HWND_BOTTOM), 0, 0, 0, 0, Z_FLAGS) }.map_err(|error| format!("初始化显示桌面标记层级失败：{error}"))?;
        }
        Ok(Self { sentinel, helper, active: false, last_probe: Instant::now(), warned: false, anticipated: None, normal_anchor_host: None, reanchor_pending: false })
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
        // 先进入 Topmost 带顶部，再按 Z 序找到既有置顶带中最低的一层，把辅助窗口插到它后面（成为最靠后的 Topmost）。
        unsafe { SetWindowPos(self.helper, Some(HWND_TOPMOST), 0, 0, 0, 0, Z_FLAGS) }.map_err(|error| format!("显示桌面：辅助窗口置顶失败：{error}"))?;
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
            return Err(format!("显示桌面：辅助窗口 0x{:X} 放入 Topmost 后真实样式仍非置顶（ex=0x{helper_ex:X}）", self.helper.0 as usize));
        }
        for hwnd in screens
        {
            Self::ensure_host_ready(*hwnd)?;
            unsafe { SetWindowPos(*hwnd, Some(self.helper), 0, 0, 0, 0, Z_FLAGS) }.map_err(|error| format!("显示桌面：应用层 0x{:X} 抬到桌面壳上方失败：{error}", hwnd.0 as usize))?;
            let mut ex_style = unsafe { GetWindowLongPtrW(*hwnd, GWL_EXSTYLE) } as u32;
            if ex_style & WS_EX_TOPMOST.0 == 0
            {
                // 个别 Win+D 最小化/迁移瞬间相对插入会返回成功但保持普通层。先显式置顶确认状态边界，再重新插到辅助窗之后，
                // 仍保持“既有用户置顶窗之下、辅助窗之后”的最终顺序；两次都核对真实样式，失败则交整组回滚并下次重试。
                unsafe { SetWindowPos(*hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, Z_FLAGS) }.map_err(|error| format!("显示桌面：应用层 0x{:X} 显式置顶兜底失败：{error}", hwnd.0 as usize))?;
                ex_style = unsafe { GetWindowLongPtrW(*hwnd, GWL_EXSTYLE) } as u32;
                if ex_style & WS_EX_TOPMOST.0 != 0
                {
                    if let Err(error) = unsafe { SetWindowPos(*hwnd, Some(self.helper), 0, 0, 0, 0, Z_FLAGS) }
                    {
                        return Err(format!("显示桌面：应用层 0x{:X} 显式置顶后回插辅助窗之后失败：{error}", hwnd.0 as usize));
                    }
                    ex_style = unsafe { GetWindowLongPtrW(*hwnd, GWL_EXSTYLE) } as u32;
                }
            }
            if ex_style & WS_EX_TOPMOST.0 == 0
            {
                return Err(format!("显示桌面：应用层 0x{:X} 未进入辅助窗口所在的置顶层（ex=0x{ex_style:X}，helper=0x{:X} ex=0x{helper_ex:X}）", hwnd.0 as usize, self.helper.0 as usize));
            }
        }
        Ok(())
    }

    /// 退出显示桌面：先把辅助窗口与全部宿主一起清除 Topmost 并放到底部，再逐个锚回桌面壳上方、普通窗口下方。
    ///
    /// 两阶段整组处理保证任何锚定失败都不会把部分屏继续留在可见 Topmost 带：失败时最坏是部分宿主暂时位于桌面壳下方，
    /// 下一轮按实际状态重试；不会像先改一屏再校验下一屏那样留下“一屏置顶、一屏普通”的半完成状态。
    /// 不隐藏、不重建、不重合成画面。
    fn lower_for_windows(&self, screens: &[HWND], shell: ShellDesktopState) -> Result<(), String>
    {
        unsafe { SetWindowPos(self.helper, Some(HWND_BOTTOM), 0, 0, 0, 0, Z_FLAGS) }.map_err(|error| format!("退出显示桌面：辅助窗口放回底部失败：{error}"))?;
        let mut clear_error = None;
        // 第一阶段：全部宿主先退出 Topmost。HWND_BOTTOM 会清除 WS_EX_TOPMOST（真机隔离实验与 Win32 文档一致）。
        for hwnd in screens
        {
            if let Err(error) = Self::ensure_host_ready(*hwnd)
            {
                if clear_error.is_none()
                {
                    clear_error = Some(format!("退出显示桌面：{error}"));
                }
                continue;
            }
            if let Err(error) = unsafe { SetWindowPos(*hwnd, Some(HWND_BOTTOM), 0, 0, 0, 0, Z_FLAGS) }
            {
                if clear_error.is_none()
                {
                    clear_error = Some(format!("退出显示桌面：应用层 0x{:X} 退出 Topmost 失败：{error}", hwnd.0 as usize));
                }
            }
        }
        if let Some(error) = clear_error
        {
            return Err(error);
        }
        // 第二阶段：全部宿主重新插回当前可见桌面壳与普通窗口之间；逐个记录但尝试恢复整组，避免漏掉另一屏。
        let mut anchor_error = None;
        for hwnd in screens
        {
            if let Err(error) = anchor_layer_above_shell(*hwnd, shell)
            {
                if anchor_error.is_none()
                {
                    anchor_error = Some(format!("独立应用层 0x{:X}：{error}", hwnd.0 as usize));
                }
            }
        }
        anchor_error.map_or(Ok(()), Err)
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
            return Err("桌面根窗口当前失效或不可见，等待 Explorer 拓扑确认后重新定位".to_string());
        }
        let actual = self.desktop_is_raised(shell_root);
        // 前台信号只短暂领先于实际迁移：桌面宿主接管前台时先整组进入，普通应用恢复前台时先整组退出；
        // 目标状态一旦由哨兵证实就解除预判，超时仍未发生则回到真实状态协调（包括撤回误预判的层移动）。
        let (desired, next_anticipated) = resolve_desired_layer(actual, self.anticipated, Instant::now());
        self.anticipated = next_anticipated;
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
                }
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
                        return Err("显示桌面：整组置顶后复核仍非完整 Topmost 状态".to_string());
                    }
                    self.active = true;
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
                        return Err(format!("{error}；整组回滚亦失败：{rollback_error}"));
                    }
                    Err(error)
                }
            }
        }
        else
        {
            if presence == LayerPresence::Normal && !self.active && (!self.reanchor_pending || self.normal_anchor_host == Some(shell.explorer_host))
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
                        return Err("退出显示桌面：整组清除后复核仍残留 Topmost".to_string());
                    }
                    self.active = false;
                    self.normal_anchor_host = Some(shell.explorer_host);
                    // 提前按旧 WorkerW 退出时真实哨兵尚未迁移，记录待重锚；新 Progman 采纳后的下一次退出协调会绑定新宿主。
                    self.reanchor_pending = actual && matches!(self.anticipated, Some((false, _)));
                    self.warned = false;
                    crate::log_info!("显示桌面层：已退出显示桌面，独立应用层恢复锚定在普通窗口下方、桌面壳上方");
                    Ok(())
                }
                Err(error) =>
                {
                    self.active = true;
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

    /// 读取桌面壳根窗口的类名；只对已确认的旧系统 WorkerW 宿主做进入预判，不把普通点击误当作显示桌面。
    fn shell_is_workerw(hwnd: HWND) -> bool
    {
        let mut class = [0u16; 32];
        let length = unsafe { GetClassNameW(hwnd, &mut class) }.max(0) as usize;
        String::from_utf16_lossy(&class[..length]) == "WorkerW"
    }

    /// 根据前台 WinEvent 给出下一段过渡的方向：新 WorkerW 桌面宿主成为前台预示进入显示桌面，
    /// 其它外部普通应用成为前台预示恢复窗口。仅改变预判与本次强制探测，不在此线程外直接移动窗口。
    /// 返回是否需要在未满普通探测节拍时立即协调。
    fn observe_foreground_hint(&mut self, hint: HWND, shell: ShellDesktopState) -> bool
    {
        let shell_root = unsafe { GetAncestor(raw_hwnd(shell.explorer_host), GA_ROOT) };
        let hint_root = unsafe { GetAncestor(hint, GA_ROOT) };
        if shell_root.0.is_null() || hint_root.0.is_null()
        {
            return false;
        }
        let now = Instant::now();
        if hint_root == shell_root
        {
            // Windows 10 的 Win+D 进入前先把承载 DefView 的 WorkerW 激活为前台，随后才把它抬高；
            // 只为已采纳的 WorkerW 宿主预判进入，普通态点击桌面或现代 Progman 分支不触发提前置顶。
            if Self::shell_is_workerw(shell_root) && !self.active && !matches!(self.anticipated, Some((true, _)) | Some((false, _)))
            {
                self.anticipated = Some((true, now + ANTICIPATE_TIMEOUT));
                crate::log_info!("显示桌面层：前台已切换到 WorkerW 桌面宿主，提前进入整组临时 Topmost 过渡");
                return true;
            }
            return false;
        }
        // 显示桌面模式下普通应用开始恢复时，Explorer 会先把应用窗口激活为前台，DefView 迁回 Progman 的拓扑事件稍后才到。
        // 此时提前整组退出，避免自己的临时 Topmost 层在恢复动画开头盖住重新出现的工作窗口。
        if (self.active || matches!(self.anticipated, Some((true, _)))) && !matches!(self.anticipated, Some((false, _))) && Self::is_ordinary_foreground_window(hint_root)
        {
            self.anticipated = Some((false, now + ANTICIPATE_TIMEOUT));
            crate::log_info!("显示桌面层：普通应用重新成为前台，提前退出整组 Topmost 过渡");
            return true;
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
        let forced = foreground_hint.is_some_and(|hint| self.observe_foreground_hint(hint, shell));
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

    /// 隐藏哨兵与辅助窗可创建、不可见，且自身层级调整标志不包含 SWP_NOZORDER；Drop 后两个 HWND 都失效。
    #[test]
    fn hidden_zorder_markers_create_and_release_cleanly()
    {
        assert_eq!(Z_FLAGS.0 & SWP_NOZORDER.0, 0, "层级调整必须允许改 Z 序");
        let layer = ShowDesktopLayer::new().expect("创建隐藏显示桌面标记窗口");
        assert!(unsafe { IsWindow(Some(layer.sentinel)) }.as_bool());
        assert!(unsafe { IsWindow(Some(layer.helper)) }.as_bool());
        assert!(!unsafe { IsWindowVisible(layer.sentinel) }.as_bool());
        assert!(!unsafe { IsWindowVisible(layer.helper) }.as_bool());
        assert!(!layer.active, "初始不假定正在显示桌面");
        let (sentinel, helper) = (layer.sentinel, layer.helper);
        drop(layer);
        assert!(!unsafe { IsWindow(Some(sentinel)) }.as_bool(), "哨兵必须随运行器销毁");
        assert!(!unsafe { IsWindow(Some(helper)) }.as_bool(), "辅助窗口必须随运行器销毁");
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

    /// 前台预判只能在真实状态到达前短暂领先：确认即解除，超时即回退真实状态，不形成永久显示桌面假设。
    #[test]
    fn foreground_anticipation_is_confirmed_or_expires_to_real_state()
    {
        let now = Instant::now();
        let future = now + Duration::from_millis(500);
        let past = now.checked_sub(Duration::from_millis(1)).expect("测试时钟可回退一毫秒");
        assert_eq!(resolve_desired_layer(false, None, now), (false, None), "无预判时普通层保持普通");
        assert_eq!(resolve_desired_layer(true, None, now), (true, None), "无预判时真实抬高进入置顶");
        assert_eq!(resolve_desired_layer(false, Some((true, future)), now), (true, Some((true, future))), "WorkerW 成为前台而桌面壳尚未抬高时提前进入");
        assert_eq!(resolve_desired_layer(true, Some((true, future)), now), (true, None), "桌面壳真实抬高后确认进入并解除预判");
        assert_eq!(resolve_desired_layer(false, Some((true, past)), now), (false, None), "进入预判超时未发生则撤回并退出");
        assert_eq!(resolve_desired_layer(true, Some((false, future)), now), (false, Some((false, future))), "普通应用恢复前台而哨兵仍显示桌面时提前退出");
        assert_eq!(resolve_desired_layer(false, Some((false, future)), now), (false, None), "哨兵真实退出后确认并解除预判");
        assert_eq!(resolve_desired_layer(true, Some((false, past)), now), (true, None), "退出预判超时仍为显示桌面则恢复置顶");
    }
}

//! 常驻桌面运行期的 Explorer 桌面层拓扑监听。
//!
//! 独立应用层不挂进 Explorer 窗口树；这里只用 WinEvent 监听 Shell 桌面窗口的创建、销毁与迁移，
//! 为常驻泵推进一个拓扑代际，触发重新发现桌面壳、重新锚定独立应用层或整组重建。
//! 不监听壁纸内容，不碰注册表、系统设置广播、壁纸刷新或重合成；不轮询，也不自绘或替代壁纸。

use std::ffi::c_void;
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::mpsc;
use std::thread::{self, JoinHandle};

use windows::Win32::Foundation::{CloseHandle, ERROR_CLASS_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LRESULT, WAIT_OBJECT_0, WPARAM, LPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::{CreateEventW, INFINITE, SetEvent};
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_HIDE, EVENT_OBJECT_PARENTCHANGE, EVENT_OBJECT_REORDER, EVENT_OBJECT_SHOW, EVENT_SYSTEM_FOREGROUND, GetClassNameW, GetForegroundWindow, MSG, MsgWaitForMultipleObjects, OBJID_WINDOW, PM_REMOVE, PeekMessageW, QS_ALLINPUT, RegisterClassExW, TranslateMessage, WINEVENT_OUTOFCONTEXT, WM_QUIT, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_POPUP};
use windows::core::{PCWSTR, w};
use serde_json::json;

use crate::native_ui::render::layer_trace;

/// 隐藏拓扑监听窗口类名。
const WATCHER_CLASS: PCWSTR = w!("DesktopToolsDesktopTopologyWatch");
/// Explorer 桌面层拓扑事件代际：每次 WinEvent 递增，发现失败后等下一次事件再试，不轮询。
static TOPOLOGY_GENERATION: AtomicU64 = AtomicU64::new(0);
/// 最近一次前台切换的窗口原始句柄；常驻泵取走后自动清零，用于对显示桌面进入/恢复做前置响应。
static FOREGROUND_HINT: AtomicIsize = AtomicIsize::new(0);

/// 记录一次 Explorer 桌面拓扑事件：推进代际并唤醒常驻线程（事件驱动重发现可重试）。
fn signal_topology_changed()
{
    TOPOLOGY_GENERATION.fetch_add(1, Ordering::AcqRel);
    super::wake_pump();
}

/// 当前 Explorer 桌面拓扑事件代际；常驻循环比较自己已处理的代际决定是否重新发现。
pub(super) fn topology_generation() -> u64 { TOPOLOGY_GENERATION.load(Ordering::Acquire) }

/// 只有 Explorer 桌面层窗口的创建、销毁或迁移属于拓扑变化，用于过滤 WinEvent 回调。
fn is_shell_topology_class(class: &str) -> bool
{
    matches!(class, "Progman" | "WorkerW" | "SHELLDLL_DefView" | "SysListView32")
}

/// 桌面壳的显隐与 Z 序重排同样改变实际承载层：Win+D 可通过隐藏旧 WorkerW、显示 Progman 直属视图完成迁移，
/// 不一定会销毁/改父级，因此必须把这些 WinEvent 纳入拓扑代际；其它事件不触发重新发现。
fn is_shell_topology_event(event: u32) -> bool
{
    matches!(event, EVENT_OBJECT_CREATE | EVENT_OBJECT_DESTROY | EVENT_OBJECT_SHOW | EVENT_OBJECT_HIDE | EVENT_OBJECT_REORDER | EVENT_OBJECT_PARENTCHANGE)
}

/// Explorer 桌面相关窗口创建、销毁或迁移时视为桌面层可能变化。
unsafe extern "system" fn handle_shell_window_event(_: HWINEVENTHOOK, event: u32, window: HWND, object: i32, _: i32, _: u32, _: u32)
{
    // 前台切换只记录过渡方向提示并唤醒常驻泵；它不推进 Explorer 拓扑代际，不触发桌面发现或重建。
    if event == EVENT_SYSTEM_FOREGROUND
    {
        // 前台切换是显示桌面迁移的早期信号：记下窗口并唤醒泵，由常驻线程按已采纳的桌面宿主做短暂预判。
        if layer_trace::enabled()
        {
            layer_trace::record("foreground_winevent", json!({ "hint": layer_trace::window_info(window), "foreground": layer_trace::window_info(unsafe { GetForegroundWindow() }), "source": "winevent" }));
        }
        FOREGROUND_HINT.store(window.0 as isize, Ordering::Release);
        super::wake_pump();
        return;
    }
    if object != OBJID_WINDOW.0 || !is_shell_topology_event(event)
    {
        return;
    }
    let mut class = [0u16; 64];
    let length = unsafe { GetClassNameW(window, &mut class) };
    if length <= 0
    {
        return;
    }
    let class = String::from_utf16_lossy(&class[..length as usize]);
    if is_shell_topology_class(&class)
    {
        signal_topology_changed();
    }
}

/// 取走最近一次前台切换提示；常驻泵只把它当作过渡方向的早期信号，仍由真实哨兵状态确认或超时回退。
pub(super) fn take_foreground_hint() -> Option<HWND>
{
    let raw = FOREGROUND_HINT.swap(0, Ordering::AcqRel);
    (raw != 0).then_some(HWND(raw as *mut c_void))
}

/// 隐藏监听窗口过程：只负责承载 WinEvent 消息泵，不处理系统设置内容。
unsafe extern "system" fn watcher_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT
{
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// 监听线程独占的 Win32 资源：Drop 时按序释放，线程退出或启动失败都不泄漏。
struct WatcherResources
{
    hwnd: Option<HWND>,
    shell_hook: Option<HWINEVENTHOOK>,
    foreground_hook: Option<HWINEVENTHOOK>,
}

impl Drop for WatcherResources
{
    fn drop(&mut self)
    {
        if let Some(hook) = self.shell_hook.take()
        {
            unsafe { let _ = UnhookWinEvent(hook); }
        }
        if let Some(hook) = self.foreground_hook.take()
        {
            unsafe { let _ = UnhookWinEvent(hook); }
        }
        if let Some(hwnd) = self.hwnd.take()
        {
            unsafe { let _ = DestroyWindow(hwnd); }
        }
    }
}

/// 监听线程主体：建隐藏顶层窗口、挂 WinEvent，无限等待真实拓扑事件直到停止。
fn watcher_main(stop_raw: isize, ready: mpsc::SyncSender<Result<isize, String>>)
{
    let stop = HANDLE(stop_raw as *mut c_void);
    let mut resources = WatcherResources { hwnd: None, shell_hook: None, foreground_hook: None };
    let started = (|| -> Result<HWND, String> {
        let instance = HINSTANCE(unsafe { GetModuleHandleW(None) }.map_err(|error| format!("读取模块实例失败：{error}"))?.0);
        let wc = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(watcher_proc), hInstance: instance, lpszClassName: WATCHER_CLASS, ..Default::default() };
        if unsafe { RegisterClassExW(&wc) } == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS
        {
            return Err(format!("注册桌面拓扑监听窗口类失败：{:?}", unsafe { GetLastError() }));
        }
        let hwnd = unsafe { CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, WATCHER_CLASS, w!("Desktop Tools 桌面拓扑监听"), WS_POPUP, 0, 0, 1, 1, None, None, Some(instance), None) }.map_err(|error| format!("创建桌面拓扑监听窗口失败：{error}"))?;
        resources.hwnd = Some(hwnd);
        let hook = unsafe { SetWinEventHook(EVENT_OBJECT_CREATE, EVENT_OBJECT_PARENTCHANGE, None, Some(handle_shell_window_event), 0, 0, WINEVENT_OUTOFCONTEXT) };
        if !hook.0.is_null()
        {
            resources.shell_hook = Some(hook);
        }
        else
        {
            crate::log_warn!("桌面拓扑监听：Explorer 桌面窗口事件注册失败，拓扑变化将依靠显示器变更重建");
        }
        // 前台事件只负责即时唤醒主循环做显示桌面层级探测；WinEvent 回调线程不直接移动任何窗口。
        let foreground = unsafe { SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(handle_shell_window_event), 0, 0, WINEVENT_OUTOFCONTEXT) };
        if !foreground.0.is_null()
        {
            resources.foreground_hook = Some(foreground);
        }
        else
        {
            crate::log_warn!("桌面拓扑监听：前台事件注册失败，显示桌面层级仅依靠主循环空闲探测");
        }
        Ok(hwnd)
    })();
    let hwnd = match started
    {
        Ok(value) => value,
        Err(message) =>
        {
            let _ = ready.send(Err(message));
            return;
        }
    };
    if ready.send(Ok(hwnd.0 as isize)).is_err()
    {
        return;
    }
    loop
    {
        // 固定等待顺序：停止事件、本线程 WinEvent 消息。
        let handles = [stop];
        let result = unsafe { MsgWaitForMultipleObjects(Some(&handles), false, INFINITE, QS_ALLINPUT) };
        if result == WAIT_OBJECT_0
        {
            break;
        }
        let offset = result.0.wrapping_sub(WAIT_OBJECT_0.0);
        if offset == 1
        {
            let mut message = MSG::default();
            while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool()
            {
                if message.message == WM_QUIT
                {
                    break;
                }
                unsafe {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            continue;
        }
        crate::log_warn!("桌面拓扑监听：等待 Explorer 桌面窗口事件失败（状态 {}），停止监听", result.0);
        break;
    }
}

/// 常驻桌面持有的桌面拓扑监听句柄；Drop 通知监听线程退出并等待其释放窗口与 hook。
pub(super) struct TopologyWatch
{
    stop: HANDLE,
    thread: Option<JoinHandle<()>>,
}

impl TopologyWatch
{
    /// 启动独立监听线程；就绪前失败会清理事件并回收线程。
    pub(super) fn start() -> Result<Self, String>
    {
        // 不继承上一代常驻运行残留的拓扑代际。
        TOPOLOGY_GENERATION.store(0, Ordering::Release);
        let stop = unsafe { CreateEventW(None, true, false, None) }.map_err(|error| format!("创建桌面拓扑监听停止事件失败：{error}"))?;
        let stop_raw = stop.0 as isize;
        let (ready_tx, ready_rx) = mpsc::sync_channel::<Result<isize, String>>(1);
        let thread = match thread::Builder::new().name("desktop-tools-topology-watch".to_string()).spawn(move || watcher_main(stop_raw, ready_tx))
        {
            Ok(thread) => thread,
            Err(error) =>
            {
                unsafe { let _ = CloseHandle(stop); }
                return Err(format!("启动桌面拓扑监听线程失败：{error}"));
            }
        };
        match ready_rx.recv()
        {
            Ok(Ok(_raw)) => Ok(Self { stop, thread: Some(thread) }),
            Ok(Err(message)) =>
            {
                unsafe { let _ = SetEvent(stop); }
                let _ = thread.join();
                unsafe { let _ = CloseHandle(stop); }
                Err(message)
            }
            Err(_) =>
            {
                unsafe { let _ = SetEvent(stop); }
                let _ = thread.join();
                unsafe { let _ = CloseHandle(stop); }
                Err("桌面拓扑监听线程在就绪前退出".to_string())
            }
        }
    }
}

impl Drop for TopologyWatch
{
    fn drop(&mut self)
    {
        unsafe { let _ = SetEvent(self.stop); }
        if let Some(thread) = self.thread.take()
        {
            let _ = thread.join();
        }
        unsafe { let _ = CloseHandle(self.stop); }
    }
}

#[cfg(test)]
#[path = "topology_watch.test.rs"]
mod tests;

use std::borrow::Cow;
use std::collections::HashMap;
use std::ffi::c_void;
use std::mem::size_of;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::thread;
use std::time::Duration;

use serde_json::json;
use tauri::{AppHandle, Manager};
use windows::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
use windows::Win32::Graphics::Gdi::{ClientToScreen, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO, MONITORINFOEXW, RDW_ALLCHILDREN, RDW_ERASE, RDW_FRAME, RDW_INVALIDATE, RDW_UPDATENOW, RedrawWindow, ScreenToClient};
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx, CoTaskMemFree, IServiceProvider};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::{IFolderView, IShellBrowser, IShellFolder, IShellItem, IShellWindows, SHCreateItemWithParent, SHELLFLAGSTATE, SHGetSettings, SID_STopLevelBrowser, SIGDN_DESKTOPABSOLUTEPARSING, SSF_HIDEICONS, SVGIO_ALLVIEW, SWC_DESKTOP, SWFO_NEEDDISPATCH, ShellWindows};
use windows::Win32::UI::WindowsAndMessaging::{DefWindowProcW, EnumWindows, FindWindowExW, FindWindowW, GWL_STYLE, GetParent, GetWindowLongPtrW, GetWindowThreadProcessId, IsWindow, IsWindowVisible, MONITORINFOF_PRIMARY, SW_HIDE, SW_SHOW, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOOWNERZORDER, SetParent, SetWindowLongPtrW, SetWindowPos, ShowWindow, WS_CHILD, WS_POPUP};
use windows::core::{BOOL, Interface, PCWSTR, w};
use wry::http::{Request, Response, StatusCode};

use crate::contracts::{DesktopHostMonitor, DesktopItem};

/// 独立页面向正式应用共享状态发送命令的桥接接口。
pub(crate) use crate::backend::command_bridge::NativeCommandHandler; // 页面命令处理器由中立模块定义，平台只接收注入。

/// 接管前发现的 Explorer 桌面层状态。
#[derive(Clone, Copy, Debug)]
pub struct ShellDesktopState
{
    /// 当前 SHELLDLL_DefView 句柄。
    pub def_view: isize,
    /// 当前承载 SHELLDLL_DefView 的 Explorer 窗口。
    pub explorer_host: isize,
    /// 当前 Explorer 桌面 SysListView32 句柄。
    pub list_view: isize,
    /// 接管前 Explorer 桌面项目可见状态。
    pub original_items_visible: bool,
}

/// 枚举 Explorer DefView 时使用的搜索状态。
struct DefViewSearch
{
    /// Progman 句柄。
    progman: HWND,
    /// 搜索得到的 DefView。
    def_view: HWND,
    /// 承载 DefView 的窗口。
    explorer_host: HWND,
}

/// `SHELLFLAGSTATE` 中 `fHideIcons` 对应的位。
const SHELL_HIDE_ICONS_BIT: i32 = 1 << 12;

/// 将保存的原始整数恢复为 HWND。
fn raw_hwnd(raw: isize) -> HWND { HWND(raw as *mut c_void) }

/// 判断两个 HWND 是否属于同一个 Explorer 进程。
unsafe fn same_process(left: HWND, right: HWND) -> bool
{
    // 左侧窗口所属进程标识。
    let mut left_process_id = 0;
    // 右侧窗口所属进程标识。
    let mut right_process_id = 0;
    unsafe {
        GetWindowThreadProcessId(left, Some(&mut left_process_id));
        GetWindowThreadProcessId(right, Some(&mut right_process_id));
    }
    left_process_id != 0 && left_process_id == right_process_id
}

/// 枚举顶层窗口并定位 Explorer 的 SHELLDLL_DefView。
unsafe extern "system" fn find_def_view(window: HWND, parameter: LPARAM) -> BOOL
{
    // 调用方传入的搜索状态。
    let search = unsafe { &mut *(parameter.0 as *mut DefViewSearch) };
    // 当前顶层窗口中的 DefView。
    let def_view = unsafe { FindWindowExW(Some(window), None, w!("SHELLDLL_DefView"), PCWSTR::null()).unwrap_or_default() };
    if !def_view.is_invalid() && unsafe { same_process(search.progman, window) }
    {
        search.def_view = def_view;
        search.explorer_host = window;
        return BOOL(0);
    }
    BOOL(1)
}

/// 发现当前 Explorer 桌面项目视图与宿主。
pub fn discover_shell_desktop() -> Result<ShellDesktopState, String>
{
    // Windows 桌面 Progman 窗口。
    let progman = unsafe { FindWindowW(w!("Progman"), PCWSTR::null()).unwrap_or_default() };
    if progman.is_invalid()
    {
        return Err("未发现 Explorer Progman".to_string());
    }

    // Progman 直属的 DefView。
    let mut def_view = unsafe { FindWindowExW(Some(progman), None, w!("SHELLDLL_DefView"), PCWSTR::null()).unwrap_or_default() };
    // 当前 DefView 所属 Explorer 窗口。
    let mut explorer_host = if def_view.is_invalid() { HWND::default() } else { progman };
    if def_view.is_invalid()
    {
        // 顶层 WorkerW 搜索状态。
        let mut search = DefViewSearch { progman, def_view: HWND::default(), explorer_host: HWND::default() };
        unsafe {
            let _ = EnumWindows(Some(find_def_view), LPARAM((&mut search as *mut DefViewSearch) as isize));
        }
        def_view = search.def_view;
        explorer_host = search.explorer_host;
    }
    if def_view.is_invalid() || explorer_host.is_invalid()
    {
        return Err("未发现完整 Explorer 桌面层级".to_string());
    }

    let list_view = unsafe { FindWindowExW(Some(def_view), None, w!("SysListView32"), PCWSTR::null()).unwrap_or_default() }; // Explorer 桌面项目原始坐标所属的列表视图。
    if list_view.is_invalid()
    {
        return Err("未发现 Explorer 桌面项目列表".to_string());
    }

    Ok(ShellDesktopState { def_view: def_view.0 as isize, explorer_host: explorer_host.0 as isize, list_view: list_view.0 as isize, original_items_visible: desktop_items_setting_visible() })
}

/// 读取 Explorer“显示桌面图标”用户设置，不受 Desktop Tools 临时隐藏窗口影响。
pub fn desktop_items_setting_visible() -> bool
{
    let mut state = SHELLFLAGSTATE::default(); // Shell 返回的桌面图标设置位。
    unsafe {
        SHGetSettings(&mut state, SSF_HIDEICONS.0);
    }
    shell_flag_state_icons_visible(state._bitfield)
}

/// 将 Shell `fHideIcons` 位转换为用户可见性语义。
fn shell_flag_state_icons_visible(bitfield: i32) -> bool { bitfield & SHELL_HIDE_ICONS_BIT == 0 }

/// 设置 Explorer 桌面项目可见性并等待状态稳定。
///
/// 只隐藏 `SysListView32` 时，列表窗口状态确实是隐藏的，但部分 Windows 11 组合上桌面图标仍由
/// `SHELLDLL_DefView` 自身呈现（真机实测：列表窗口 `IsWindowVisible=false` 且无任何状态翻转，
/// 图标依然可见）。因此这里连 DefView 一起收起；两者都到达目标状态才算成功。
pub fn set_desktop_items_visible(def_view_raw: isize, visible: bool) -> bool
{
    // Explorer 桌面项目列表窗口。
    let list_view = unsafe { FindWindowExW(Some(raw_hwnd(def_view_raw)), None, w!("SysListView32"), PCWSTR::null()).unwrap_or_default() };
    if list_view.is_invalid()
    {
        return false;
    }
    let def_view = raw_hwnd(def_view_raw);

    // 同步 ShowWindow：跨进程 ShowWindowAsync 只是投递请求，Explorer 会把它重新显示回来
    // （真机复现：读数是隐藏、屏幕上图标仍在）；同步调用才会真正改掉桌面层的可见性。
    // 图标由 `SHELLDLL_DefView` 这一层绘制，隐藏列表窗口看不到任何变化。
    for _ in 0..3
    {
        unsafe {
            let _ = ShowWindow(list_view, if visible { SW_SHOW } else { SW_HIDE });
            let _ = ShowWindow(def_view, if visible { SW_SHOW } else { SW_HIDE });
        }
        thread::sleep(Duration::from_millis(80));
    }
    for _ in 0..20
    {
        let layer_ok = unsafe { IsWindowVisible(def_view) }.as_bool() == visible;
        let list_ok = unsafe { IsWindowVisible(list_view) }.as_bool() == visible;
        if layer_ok && list_ok
        {
            return true;
        }
        // 被 Explorer 改回来时再压一次，最多坚持 1 秒。
        unsafe {
            let _ = ShowWindow(def_view, if visible { SW_SHOW } else { SW_HIDE });
        }
        thread::sleep(Duration::from_millis(50));
    }
    false
}

/// 返回 Explorer 桌面项目列表当前可见性。
pub fn desktop_items_visible(def_view_raw: isize) -> bool
{
    // Explorer 桌面项目列表窗口。
    let list_view = unsafe { FindWindowExW(Some(raw_hwnd(def_view_raw)), None, w!("SysListView32"), PCWSTR::null()).unwrap_or_default() };
    !list_view.is_invalid() && unsafe { IsWindowVisible(list_view).as_bool() }
}

/// 请求 Explorer 重绘壁纸与桌面项目层。
pub fn redraw_shell_desktop(shell: ShellDesktopState)
{
    for raw in [shell.explorer_host, shell.def_view]
    {
        if unsafe { IsWindow(Some(raw_hwnd(raw))).as_bool() }
        {
            unsafe {
                let _ = RedrawWindow(Some(raw_hwnd(raw)), None, None, RDW_INVALIDATE | RDW_ERASE | RDW_FRAME | RDW_UPDATENOW | RDW_ALLCHILDREN);
            }
        }
    }
}

/// 枚举一台显示器并保存物理边界、工作区与有效 DPI。
unsafe extern "system" fn collect_monitor(monitor: HMONITOR, _device_context: HDC, _monitor_rect: *mut RECT, parameter: LPARAM) -> BOOL
{
    // Windows 显示器信息。
    let mut info = MONITORINFOEXW::default();
    info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    if !unsafe { GetMonitorInfoW(monitor, (&mut info as *mut MONITORINFOEXW).cast::<MONITORINFO>()).as_bool() }
    {
        return BOOL(1);
    }

    // 主显示器有效 DPI。
    let mut dpi_x = 96;
    // 主显示器垂直 DPI。
    let mut dpi_y = 96;
    unsafe {
        let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y);
    }
    let name_length = info.szDevice.iter().position(|character| *character == 0).unwrap_or(info.szDevice.len()); // Windows 显示设备名称的 UTF-16 有效长度。
    let name = String::from_utf16_lossy(&info.szDevice[..name_length]); // 显示器稳定设备名称。
    // 调用方持有的显示器结果集合。
    let result = unsafe { &mut *(parameter.0 as *mut Vec<DesktopHostMonitor>) };
    result.push(DesktopHostMonitor { id: name.clone(), name, primary: info.monitorInfo.dwFlags & MONITORINFOF_PRIMARY != 0, x: info.monitorInfo.rcMonitor.left, y: info.monitorInfo.rcMonitor.top, width: (info.monitorInfo.rcMonitor.right - info.monitorInfo.rcMonitor.left).max(0) as u32, height: (info.monitorInfo.rcMonitor.bottom - info.monitorInfo.rcMonitor.top).max(0) as u32, work_x: info.monitorInfo.rcWork.left, work_y: info.monitorInfo.rcWork.top, work_width: (info.monitorInfo.rcWork.right - info.monitorInfo.rcWork.left).max(0) as u32, work_height: (info.monitorInfo.rcWork.bottom - info.monitorInfo.rcWork.top).max(0) as u32, scale_factor: dpi_x as f64 / 96.0, dpi: dpi_x });
    BOOL(1)
}

/// 返回当前全部显示器身份、物理边界、工作区与有效 DPI。
pub fn enumerate_desktop_monitors() -> Result<Vec<DesktopHostMonitor>, String>
{
    let mut monitors: Vec<DesktopHostMonitor> = Vec::new(); // Windows 显示器枚举结果。
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(collect_monitor), LPARAM((&mut monitors as *mut Vec<DesktopHostMonitor>) as isize));
    }
    if monitors.is_empty()
    {
        return Err("Windows 未返回显示器".to_string());
    }
    monitors.sort_by_key(|monitor| (!monitor.primary, monitor.x, monitor.y));
    Ok(monitors)
}

/// 显示器稳定身份：优先设备接口路径，其次 EDID 厂商/型号 + 连接器序号。
///
/// 序号（`\\.\DISPLAY1`）会随拔插、缩放、换口变化；本函数读当前活动显示路径（`QueryDisplayConfig`）
/// 给出的身份：同一块屏接同一个口时保持不变。**已知上限**：换到另一个口会变（连接器序号进身份），
/// 需要跨口认领时再补 EDID 序列号。
pub fn monitor_stable_id(display: &str) -> String { monitor_stable_ids().get(display).cloned().unwrap_or_default() }

/// 当前全部活动显示路径的稳定身份表：GDI 设备名（`\\.\DISPLAYn`）→ 稳定身份。
pub fn monitor_stable_ids() -> HashMap<String, String>
{
    use windows::Win32::Devices::Display::{
        DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, DISPLAYCONFIG_DEVICE_INFO_HEADER, DISPLAYCONFIG_SOURCE_DEVICE_NAME,
        DISPLAYCONFIG_TARGET_DEVICE_NAME, DisplayConfigGetDeviceInfo, GetDisplayConfigBufferSizes, QDC_ONLY_ACTIVE_PATHS, QueryDisplayConfig,
    };
    let mut ids = HashMap::new(); // 只读查询结果。
    let mut path_count = 0u32; // 活动路径数量。
    let mut mode_count = 0u32; // 模式数组数量（本函数不使用）。
    if unsafe { GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut path_count, &mut mode_count) }.0 != 0 || path_count == 0
    {
        return ids;
    }
    let mut paths = vec![unsafe { std::mem::zeroed::<windows::Win32::Devices::Display::DISPLAYCONFIG_PATH_INFO>() }; path_count as usize]; // 活动路径。
    let mut modes = vec![unsafe { std::mem::zeroed::<windows::Win32::Devices::Display::DISPLAYCONFIG_MODE_INFO>() }; mode_count.max(1) as usize]; // 模式数组占位。
    if unsafe { QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut path_count, paths.as_mut_ptr(), &mut mode_count, modes.as_mut_ptr(), None) }.0 != 0
    {
        return ids;
    }
    for path in paths.iter().take(path_count as usize)
    {
        let mut source = DISPLAYCONFIG_SOURCE_DEVICE_NAME::default(); // 路径的 GDI 设备名。
        source.header = DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME, size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32, adapterId: path.sourceInfo.adapterId, id: path.sourceInfo.id };
        if unsafe { DisplayConfigGetDeviceInfo(&mut source.header) } != 0
        {
            continue;
        }
        let mut target = DISPLAYCONFIG_TARGET_DEVICE_NAME::default(); // 路径的显示器身份（EDID 与设备路径）。
        target.header = DISPLAYCONFIG_DEVICE_INFO_HEADER { r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME, size: std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32, adapterId: path.targetInfo.adapterId, id: path.targetInfo.id };
        if unsafe { DisplayConfigGetDeviceInfo(&mut target.header) } != 0
        {
            continue;
        }
        let device_path = utf16_string(&target.monitorDevicePath); // 有 EDID 的显示器才会给出设备接口路径。
        let Some(stable) = stable_monitor_id(&device_path, target.edidManufactureId, target.edidProductCodeId, target.connectorInstance)
        else
        {
            continue; // 既没有设备路径也没有 EDID：不编造身份，保持失败关闭。
        };
        ids.insert(utf16_string(&source.viewGdiDeviceName), stable);
    }
    ids
}

/// 校验并规范化设备接口路径：必须是 `\\?\` 前缀、含 `#` 分段、以 `{GUID}` 结尾。
///
/// 序号形式（`\\.\DISPLAY1`）、空串与截断值一律拒绝，避免把不稳定的序号当稳定身份。
pub fn normalize_device_interface(raw: &str) -> Option<String>
{
    let value = raw.trim();
    if !value.starts_with(r"\\?\") || !value.ends_with('}') || value.matches('#').count() < 3
    {
        return None;
    }
    // 末段必须是 `{...}` 形式的接口类 GUID。
    let class = value.rsplit('#').next().unwrap_or_default();
    if !class.starts_with('{') || class.len() < 8
    {
        return None;
    }
    Some(value.to_string())
}

/// 稳定身份的优先级：设备接口路径（含实例路径）> EDID 厂商/型号 + 连接器序号。
///
/// 同型号两台屏靠连接器序号区分；两者都拿不到时返回 `None`，调用方按「认不出」处理。
pub fn stable_monitor_id(device_path: &str, manufacturer: u16, product: u16, connector: u32) -> Option<String>
{
    if let Some(path) = normalize_device_interface(device_path)
    {
        return Some(format!("dev:{path}"));
    }
    if manufacturer != 0 || product != 0
    {
        return Some(format!("edid:{manufacturer:04x}:{product:04x}:{connector}"));
    }
    None
}

/// 定长 UTF-16 缓冲区转字符串（截到第一个 0）。
fn utf16_string(buffer: &[u16]) -> String
{
    let length = buffer.iter().position(|value| *value == 0).unwrap_or(buffer.len());
    String::from_utf16_lossy(&buffer[..length])
}

/// 返回包含指定虚拟桌面物理坐标的显示器稳定身份。
fn monitor_id_at_point(monitors: &[DesktopHostMonitor], point: POINT) -> Option<&str>
{
    monitors
        .iter()
        .find(|monitor| {
            let right = i64::from(monitor.x) + i64::from(monitor.width);
            let bottom = i64::from(monitor.y) + i64::from(monitor.height);
            i64::from(point.x) >= i64::from(monitor.x) && i64::from(point.x) < right && i64::from(point.y) >= i64::from(monitor.y) && i64::from(point.y) < bottom
        })
        .map(|monitor| monitor.id.as_str())
}

/// 返回 Explorer 已附着的桌面视图，调用线程必须已初始化 COM。
pub(super) fn explorer_desktop_view() -> Result<windows::Win32::UI::Shell::IShellView, String>
{
    let shell_windows: IShellWindows = unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER).map_err(|error| format!("创建 IShellWindows 失败: {error}"))? }; // Explorer Shell 窗口集合。
    let location = VARIANT::default(); // FindWindowSW 使用的空位置参数。
    let mut desktop_hwnd = 0; // Explorer 桌面自动化窗口句柄。
    let desktop_dispatch = unsafe { shell_windows.FindWindowSW(&location, &location, SWC_DESKTOP, &mut desktop_hwnd, SWFO_NEEDDISPATCH).map_err(|error| format!("查找 Explorer 桌面窗口失败: {error}"))? }; // Explorer 桌面窗口自动化接口。
    let service_provider = desktop_dispatch.cast::<IServiceProvider>().map_err(|error| format!("获取 IServiceProvider 失败: {error}"))?; // 桌面窗口服务查询接口。
    let shell_browser: IShellBrowser = unsafe { service_provider.QueryService(&SID_STopLevelBrowser).map_err(|error| format!("获取 IShellBrowser 失败: {error}"))? }; // 桌面顶层浏览器接口。
    unsafe { shell_browser.QueryActiveShellView() }.map_err(|error| format!("获取 Explorer 桌面视图失败: {error}"))
}

/// 通过 Shell 路径读取 Explorer 桌面项目解析名称和物理屏幕坐标。
fn explorer_desktop_item_positions(list_view_raw: isize) -> Result<HashMap<String, POINT>, String>
{
    if list_view_raw == 0
    {
        return Err("Explorer SysListView32 句柄为空".to_string());
    }
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let folder_view = explorer_desktop_view()?.cast::<IFolderView>().map_err(|error| format!("获取 IFolderView 失败: {error}"))?; // 当前 Explorer 桌面文件夹视图。
    let folder: IShellFolder = unsafe { folder_view.GetFolder().map_err(|error| format!("获取 IShellFolder 失败: {error}"))? }; // 当前桌面文件夹接口。
    let item_count = unsafe { folder_view.ItemCount(SVGIO_ALLVIEW).map_err(|error| format!("读取 Explorer 桌面项目数量失败: {error}"))? }; // Explorer 当前显示的桌面项目数量。
    let mut positions = HashMap::new(); // 解析名称到物理坐标的映射。
    for item_index in 0..item_count
    {
        let pidl = unsafe { folder_view.Item(item_index).map_err(|error| format!("读取 Explorer 桌面项目 PIDL 失败: {error}"))? }; // Explorer 分配的桌面子项目 PIDL。
        let item_result = unsafe {
            (|| -> windows::core::Result<(String, POINT)> {
                let shell_item: IShellItem = SHCreateItemWithParent(None, &folder, pidl)?; // 当前子项目的 ShellItem。
                let name_pointer = shell_item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING)?; // Shell 分配的绝对解析名称。
                let parsing_name = name_pointer.to_string(); // UTF-16 解析名称转换结果。
                CoTaskMemFree(Some(name_pointer.0.cast()));
                let mut point = folder_view.GetItemPosition(pidl)?; // Explorer 视图中的项目坐标。
                if !ClientToScreen(raw_hwnd(list_view_raw), &mut point).as_bool()
                {
                    return Err(windows::core::Error::from_win32());
                }
                Ok((parsing_name?, point))
            })()
        };
        unsafe { CoTaskMemFree(Some(pidl.cast())) };
        if let Ok((parsing_name, point)) = item_result
        {
            positions.insert(parsing_name.to_lowercase(), point);
        }
    }
    Ok(positions)
}

/// 按准确项目身份读取 Explorer 显示器归属及工作区 DIP 坐标，仅用于首次导入与新增项目。
pub fn desktop_item_monitor_assignments(items: &[DesktopItem], monitors: &[DesktopHostMonitor], shell: ShellDesktopState) -> Vec<(String, String, crate::contracts::WorkspacePoint)>
{
    let positions = match explorer_desktop_item_positions(shell.list_view)
    {
        Ok(positions) => positions,
        Err(error) =>
        {
            crate::log_warn!("工作区：读取 Explorer 项目显示器归属失败，项目={}，显示器={}，错误={error}", items.len(), monitors.len());
            return Vec::new();
        }
    }; // Explorer 当前项目物理坐标。
    let assignments = match_desktop_item_monitor_assignments(items, monitors, &positions); // Explorer 坐标与当前显示器边界的匹配结果。
    assignments
}

/// 将 Explorer 解析名称坐标映射为 Workspace 使用的稳定显示器归属。
fn match_desktop_item_monitor_assignments(items: &[DesktopItem], monitors: &[DesktopHostMonitor], positions: &HashMap<String, POINT>) -> Vec<(String, String, crate::contracts::WorkspacePoint)>
{
    items
        .iter()
        .filter_map(|item| {
            let point = positions.get(&item.stable_reference.to_lowercase())?; // 当前项目的 Explorer 物理坐标。
            let monitor_id = monitor_id_at_point(monitors, *point)?; // 当前物理坐标所属显示器。
            let monitor = monitors.iter().find(|monitor| monitor.id == monitor_id)?; // 物理坐标转换到目标屏工作区 DIP。
            Some((item.stable_reference.clone(), monitor_id.to_string(), crate::contracts::WorkspacePoint { left: (f64::from(point.x) - f64::from(monitor.work_x)) / monitor.scale_factor, top: (f64::from(point.y) - f64::from(monitor.work_y)) / monitor.scale_factor }))
        })
        .collect()
}

/// 正式宿主窗口过程。
unsafe extern "system" fn host_window_proc(hwnd: HWND, message: u32, wparam: windows::Win32::Foundation::WPARAM, lparam: windows::Win32::Foundation::LPARAM) -> windows::Win32::Foundation::LRESULT
{
    if matches!(message, windows::Win32::UI::WindowsAndMessaging::WM_DISPLAYCHANGE | windows::Win32::UI::WindowsAndMessaging::WM_DPICHANGED)
    {
        super::environment_watch::signal_environment();
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// 将正式宿主附着到 Explorer 图标宿主并定位到工作区。
fn attach_host(hwnd: isize, shell: ShellDesktopState, monitor: &DesktopHostMonitor) -> Result<(), String>
{
    // 工作区左上角在 Explorer 宿主中的客户区坐标。
    let mut top_left = POINT { x: monitor.work_x, y: monitor.work_y };
    unsafe {
        let _ = ScreenToClient(raw_hwnd(shell.explorer_host), &mut top_left);
    }
    // 正式宿主当前窗口样式。
    let style = unsafe { GetWindowLongPtrW(raw_hwnd(hwnd), GWL_STYLE) } as u32;
    // Explorer 子窗口样式。
    let child_style = (style & !WS_POPUP.0) | WS_CHILD.0;
    unsafe {
        SetWindowLongPtrW(raw_hwnd(hwnd), GWL_STYLE, child_style as isize);
        let _ = SetParent(raw_hwnd(hwnd), Some(raw_hwnd(shell.explorer_host)));
        SetWindowPos(raw_hwnd(hwnd), Some(raw_hwnd(shell.def_view)), top_left.x, top_left.y, monitor.work_width as i32, monitor.work_height as i32, SWP_NOOWNERZORDER | SWP_NOACTIVATE | SWP_FRAMECHANGED).map_err(|error| format!("定位正式宿主失败: {error}"))?;
    }
    if unsafe { GetParent(raw_hwnd(hwnd)).unwrap_or_default() } != raw_hwnd(shell.explorer_host)
    {
        return Err("正式宿主父级校验失败".to_string());
    }
    Ok(())
}

impl ShellDesktopState
{
    /// 未就绪的原生子窗只能在隐藏状态下使用与正式宿主相同的附着定位路径。
    pub(crate) fn attach_hidden(self, hwnd: HWND, monitor: &DesktopHostMonitor) -> Result<(), String>
    {
        if self.explorer_host == 0 || self.def_view == 0 || unsafe { GetParent(raw_hwnd(self.def_view)) }.ok() != Some(raw_hwnd(self.explorer_host))
        {
            return Err("Explorer 桌面层已失效，拒绝附着".into());
        }
        if unsafe { IsWindowVisible(hwnd) }.as_bool()
        {
            return Err("未就绪宿主必须隐藏后再附着".into());
        }
        attach_host(hwnd.0 as isize, self, monitor)
    }
}
/// 生成本地页面资产或命令响应。
fn protocol_response(status: StatusCode, content_type: &str, csp: Option<&str>, body: Cow<'static, [u8]>) -> Response<Cow<'static, [u8]>>
{
    // 当前响应构建器。
    let mut builder = Response::builder().status(status).header("Content-Type", content_type);
    if let Some(csp) = csp
    {
        builder = builder.header("Content-Security-Policy", csp);
    }
    builder.body(body).expect("FATAL 正式宿主协议响应构造失败")
}

/// 按路径段做百分号解码。段内的 `%2F`、`%5C` 不会变成分隔符。
fn decode_plugin_relative(relative: &str) -> Option<String>
{
    if relative.is_empty() || relative.contains(['\\', '\0'])
    {
        return None;
    }
    let mut decoded = String::new(); // 解码后的相对路径，仍用 `/` 分段。
    for (index, segment) in relative.split('/').enumerate()
    {
        if index > 0
        {
            decoded.push('/');
        }
        let segment = percent_decode_segment(segment)?; // 非法 %xx 或非 UTF-8 直接拒绝。
        if segment.is_empty() || segment == "." || segment == ".." || segment.contains(['/', '\\', ':', '\0'])
        {
            return None;
        }
        decoded.push_str(&segment);
    }
    Some(decoded)
}

/// 把单个路径段从百分号编码还原成 UTF-8。`+` 保持原样。
fn percent_decode_segment(segment: &str) -> Option<String>
{
    let bytes = segment.as_bytes(); // 百分号序列按字节解释。
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len()
    {
        if bytes[index] == b'%'
        {
            if index + 2 >= bytes.len()
            {
                return None;
            }
            let high = hex_value(bytes[index + 1])?;
            let low = hex_value(bytes[index + 2])?;
            decoded.push((high << 4) | low);
            index += 3;
        }
        else
        {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

/// 十六进制数字，大小写均可。
fn hex_value(byte: u8) -> Option<u8>
{
    match byte
    {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// 只读取插件根目录内的 JS/CSS，任何链接、重解析点或非普通路径均拒绝。
fn read_plugin_asset(directory: &std::path::Path, relative: &str) -> Option<(&'static str, Vec<u8>)>
{
    use std::{
        fs,
        os::windows::fs::MetadataExt,
        path::{Component, Path},
    };
    let relative = decode_plugin_relative(relative)?; // 先按段解码，再做穿越校验。
    let relative_path = Path::new(&relative);
    if relative_path.components().any(|part| !matches!(part, Component::Normal(_)))
    {
        return None;
    }
    let content_type = match relative_path.extension()?.to_str()?
    {
        "js" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "svg" => "image/svg+xml", // 插件图标：只认小写扩展名，和 js/css 一致；仍走同一套路径与重解析点校验。
        _ => return None,
    }; // 其他格式不能通过插件协议读取。
    let candidate = directory.join(relative_path); // 尚未跟随链接的请求目标。
    for ancestor in candidate.ancestors().take_while(|ancestor| ancestor.starts_with(directory))
    {
        let metadata = fs::symlink_metadata(ancestor).ok()?; // 仅检查插件根及其内部，不约束用户目录重定向。
        if metadata.file_type().is_symlink() || metadata.file_attributes() & 0x400 != 0
        {
            return None;
        }
    }
    let root = fs::canonicalize(directory).ok()?; // 实际插件根。
    let path = fs::canonicalize(candidate).ok()?; // 实际资产路径必须仍在插件根内。
    if !path.starts_with(&root) || !fs::metadata(&path).ok()?.is_file()
    {
        return None;
    }
    Some((content_type, fs::read(path).ok()?))
}

/// 路由插件资产、Tauri 内嵌资产和正式宿主命令。
fn handle_protocol_request(request: Request<Vec<u8>>, app: &AppHandle, command_handler: &NativeCommandHandler) -> Response<Cow<'static, [u8]>>
{
    // 当前本地协议请求路径。
    let path = request.uri().path();
    if path.starts_with("/plugins/")
    {
        if let Some(runtime) = app.try_state::<crate::backend::features::component_runtime::ComponentRuntimeState>()
            && let Some((content_type, bytes)) = plugin_asset_bytes(path, runtime.plugin_directory())
        {
            return plugin_asset_response(content_type, bytes);
        }
        crate::log_warn!("协议：插件资产未找到，路径={path}，插件目录={}", app.try_state::<crate::backend::features::component_runtime::ComponentRuntimeState>().map(|runtime| runtime.plugin_directory().display().to_string()).unwrap_or_else(|| "<未装配>".into())); // 主题样式表与插件资源共用这条路由，缺失时留证据。
        crate::log_warn!("插件：资产不存在或路径不受支持，相对路径={}", path.trim_start_matches("/plugins/"));
        return protocol_response(StatusCode::NOT_FOUND, "text/plain; charset=utf-8", None, Cow::Borrowed(b"not found"));
    }
    if let Some(command) = path.strip_prefix("/__desktop_tools_invoke/")
    {
        // 前端提交的命令参数。
        let arguments = serde_json::from_slice(request.body()).unwrap_or_else(|_| json!({}));
        // 正式宿主命令处理结果。
        let payload = match command_handler(command, arguments)
        {
            Ok(result) => json!({ "ok": true, "result": result }),
            Err(error) =>
            {
                crate::log_error!("宿主：本地命令执行失败，命令={command}，错误={error}");
                json!({ "ok": false, "error": error })
            }
        };
        return protocol_response(StatusCode::OK, "application/json; charset=utf-8", None, Cow::Owned(serde_json::to_vec(&payload).expect("FATAL 正式宿主命令响应序列化失败")));
    }

    frontend_asset_response(path, app)
}

/// 编辑窗与设置窗共用只读资产路由；两个窗口都要挂主题样式表和字体。
fn plugin_asset_bytes(path: &str, directory: &std::path::Path) -> Option<(&'static str, Vec<u8>)> { read_plugin_asset(directory, path.strip_prefix("/plugins/")?) }

/// 插件资产禁止 WebView 缓存：重装会覆盖同名文件。
fn plugin_asset_response(content_type: &'static str, bytes: Vec<u8>) -> Response<Cow<'static, [u8]>>
{
    let mut response = protocol_response(StatusCode::OK, content_type, None, Cow::Owned(bytes));
    response.headers_mut().insert("Cache-Control", wry::http::header::HeaderValue::from_static("no-store"));
    response
}

/// 编辑窗只注册静态前端资产和只读插件资产；设置窗的原生命令不在此暴露。
pub(crate) fn frontend_asset_response(path: &str, app: &AppHandle) -> Response<Cow<'static, [u8]>>
{
    let runtime = app.try_state::<crate::backend::features::component_runtime::ComponentRuntimeState>();
    if let Some(runtime) = runtime.as_ref()
    {
        if let Some((content_type, bytes)) = plugin_asset_bytes(path, runtime.plugin_directory())
        {
            return plugin_asset_response(content_type, bytes);
        }
        if path.starts_with("/plugins/")
        {
            crate::log_warn!("编辑窗：插件资产未找到，路径={path}，插件目录={}", runtime.plugin_directory().display());
        }
    }
    let Some(asset_path) = decode_plugin_relative(if path == "/" { "index.html" } else { path.trim_start_matches('/') }) else {
        return protocol_response(StatusCode::NOT_FOUND, "text/plain; charset=utf-8", None, Cow::Borrowed(b"not found"));
    };
    if let Some(asset) = app.asset_resolver().get(asset_path)
    {
        // 资产元数据在移动字节缓冲区前转为独立值。
        let content_type = asset.mime_type().to_string();
        // 当前资产附加的内容安全策略。
        let csp = asset.csp_header().map(str::to_string);
        return protocol_response(StatusCode::OK, &content_type, csp.as_deref(), Cow::Owned(asset.bytes));
    }

    protocol_response(StatusCode::NOT_FOUND, "text/plain; charset=utf-8", None, Cow::Borrowed(b"not found"))
}

/// 设置窗口自定义协议名。Windows 上页面来源为 `http://desktop-tools-settings.localhost`。
pub(crate) const SETTINGS_PROTOCOL: &str = "desktop-tools-settings";

/// 调参覆盖投影为 WebView CSS 变量：debug 开关未启用时为空，release 恒为空。
pub(crate) fn ui_overrides_css() -> Option<String> { ui_css_from(&crate::native_ui::render::tuning::overrides()) }

/// 覆盖键 → 页面 CSS 变量；只投影 WebView 已消费的数值令牌（圆角/字号），颜色不在此列。
fn ui_css_from(overrides: &std::collections::BTreeMap<String, f32>) -> Option<String>
{
    let mut declarations = Vec::new();
    for (key, value) in overrides
    {
        let name = match key.as_str()
        {
            "settings.radius.surface" => "--surface-radius",
            "settings.radius.island" => "--island-radius",
            "settings.font.size" => "--interface-font-size",
            _ => continue,
        };
        // !important 压过页面按主题写入的行内变量：覆盖层始终最高优先级。
        declarations.push(format!("{name}:{value}px !important;"));
    }
    (!declarations.is_empty()).then(|| format!(":root{{{}}}", declarations.join("")))
}

/// 页面地址序号：每次创建页面窗口都换一个，让入口页重新读取而不依赖缓存头。
static PAGE_SEQUENCE: LazyLock<AtomicU64> = LazyLock::new(|| AtomicU64::new(0));

/// 设置窗口页面地址，与协议名对应，供同源 `import("/plugins/...")`。
///
/// 带 `boot` 序号：入口页文件名固定，重新构建后必须换 URL 才能拿到新页面。
pub(crate) fn settings_page_url() -> tauri::Url
{
    let sequence = PAGE_SEQUENCE.fetch_add(1, Ordering::AcqRel);
    let mut url = tauri::Url::parse(&format!("http://{SETTINGS_PROTOCOL}.localhost/?boot={}-{sequence}", std::process::id())).expect("设置窗口协议地址无效");
    if let Some(css) = ui_overrides_css()
    {
        url.query_pairs_mut().append_pair("ui-css", &css); // debug 开关下的本地覆盖，release 不产生该字段。
    }
    url
}

/// 设置窗口协议入口。页面、插件资产和原生命令都交给现有处理函数。
pub(crate) fn handle_settings_protocol_request(request: Request<Vec<u8>>, app: &AppHandle, handler: &NativeCommandHandler) -> Response<Cow<'static, [u8]>> { handle_protocol_request(request, app, handler) }

/// 静态前端资产 + 只读插件资产在协议线程直接返回；原生命令改到阻塞池，避免占用 WebView UI 线程。
pub(crate) fn dispatch_settings_protocol<F>(request: Request<Vec<u8>>, app: AppHandle, handler: NativeCommandHandler, respond: F)
where
    F: FnOnce(Response<Cow<'static, [u8]>>) + Send + 'static,
{
    let invoke = request.uri().path().starts_with("/__desktop_tools_invoke/"); // 只有命令可能等待 Shell STA。
    let run = move || respond(handle_settings_protocol_request(request, &app, &handler));
    if invoke
    {
        tauri::async_runtime::spawn_blocking(run);
    }
    else
    {
        run();
    }
}

/// 当前生效主题的样式表地址；没有选中主题、已停用或清单缺失时为空。
pub(crate) fn active_theme_stylesheet(app: &AppHandle, read_preferences: &crate::preferences::PreferencesReader) -> Option<String>
{
    let preferences = read_preferences().ok()?;
    let manifests = app.state::<crate::backend::features::component_runtime::ComponentRuntimeState>().snapshot(&[]).ok()?.manifests; // 只读清单，不碰实例。
    let manifest = crate::backend::features::component_runtime::active_theme_manifest(&preferences, &manifests)?;
    if manifest.role != crate::contracts::ComponentRole::Theme || manifest.stylesheet.is_empty()
    {
        return None;
    }
    let version = if !manifest.stylesheet_cache_key.is_empty()
    {
        &manifest.stylesheet_cache_key
    }
    else if !manifest.version.is_empty()
    {
        &manifest.version
    }
    else
    {
        "0"
    };
    Some(format!("/plugins/{}?v={version}", manifest.stylesheet)) // 与前端 themeStylesheetHref 使用同一缓存失效值。
}

#[cfg(test)]
mod desktop_dev_tests
{
    /// 编辑窗与设置窗共用 `/plugins/` 资产路由：主题样式表和字体必须能从编辑窗读到。
    #[test]
    fn plugin_asset_route_serves_theme_stylesheet_and_fonts()
    {
        let root = std::env::temp_dir().join(format!("desktop-tools-plugin-route-{}", std::process::id()));
        let folder = root.join("plugin/主题-宋律");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("theme.css"), ":root {}").unwrap();
        std::fs::write(folder.join("songti.woff2"), b"wOF2").unwrap();
        let encoded = "/plugins/%E4%B8%BB%E9%A2%98-%E5%AE%8B%E5%BE%8B/theme.css";
        assert_eq!(super::plugin_asset_bytes(encoded, &root.join("plugin")).unwrap(), ("text/css; charset=utf-8", b":root {}".to_vec()));
        assert_eq!(super::plugin_asset_bytes(encoded, &root.join("plugin")).map(|asset| asset.0), Some("text/css; charset=utf-8"), "编辑窗此前 404 的正是这条地址");
        assert_eq!(super::plugin_asset_bytes("/plugins/主题-宋律/songti.woff2", &root.join("plugin")).unwrap().0, "font/woff2");
        for path in ["/", "/index.html", "/plugins/", "/plugins/../x.css", "plugins/a.css"]
        {
            assert!(super::plugin_asset_bytes(path, &root.join("plugin")).is_none(), "不该经资产路由: {path}");
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// 插件资产仅允许根内 JS/CSS，拒绝穿越、设备流和目录联接。
    #[test]
    fn plugin_assets_reject_unsafe_paths_and_reparse_points()
    {
        let root = std::env::temp_dir().join(format!("desktop-tools-plugin-assets-{}", std::process::id())); // 独占资产目录。
        let directory = root.join("plugin"); // 插件来源根。
        std::fs::create_dir_all(&directory).unwrap();
        std::fs::write(directory.join("plugin.test.js"), "window.test = true;").unwrap();
        std::fs::write(directory.join("plugin.test.css"), "body {}").unwrap();
        std::fs::write(directory.join("private.json"), "{}").unwrap();
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"/>"#;
        std::fs::write(directory.join("icon.svg"), svg).unwrap();
        std::fs::write(directory.join("icon.SVG"), svg).unwrap(); // 大小写变体必须被拒绝。
        std::fs::write(root.join("outside.svg"), svg).unwrap(); // 插件根之外的图标，用于穿越用例。
        assert_eq!(super::read_plugin_asset(&directory, "plugin.test.js").unwrap().0, "text/javascript; charset=utf-8");
        assert_eq!(super::read_plugin_asset(&directory, "plugin.test.css").unwrap().1, b"body {}");
        assert_eq!(super::read_plugin_asset(&directory, "icon.svg").unwrap(), ("image/svg+xml", svg.as_bytes().to_vec()), "插件图标可读且 content-type 正确");
        assert!(super::read_plugin_asset(&directory, "icon.SVG").is_none(), "扩展名大小写只认小写");
        for path in ["", "../outside.js", "../outside.svg", "/plugin.test.js", "private.json", "missing.js", "plugin.test.js:stream", "%2e%2e/outside.js", "%2e%2e%2foutside.svg", r"..\outside.js"]
        {
            assert!(super::read_plugin_asset(&directory, path).is_none(), "不安全路径应拒绝: {path}");
        }
        std::fs::create_dir(directory.join("nested")).unwrap();
        std::fs::write(directory.join("nested/plugin.test.js"), "redirected").unwrap();
        let junction = directory.join("linked"); // 目录联接不需要创建符号链接权限。
        assert!(std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&junction).arg(&directory).output().unwrap().status.success());
        assert!(super::read_plugin_asset(&directory, "linked/plugin.test.js").is_none());
        assert_eq!(super::read_plugin_asset(&junction.join("nested"), "plugin.test.js").unwrap().1, b"redirected"); // 插件根以上的目录联接允许使用。
        std::fs::remove_dir(&junction).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// 中文目录名按百分号解码后能读到脚本；穿越和非法编码仍是 404。
    #[test]
    fn percent_encoded_plugin_paths_decode_and_stay_inside()
    {
        let root = std::env::temp_dir().join(format!("desktop-tools-plugin-encoded-{}", std::process::id())); // 独占资产目录。
        let directory = root.join("plugin"); // 插件来源根。
        let folder = directory.join("演示插件-正常"); // 与实机请求同一文件夹名。
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("main.js"), "encoded").unwrap();
        let encoded = "%E6%BC%94%E7%A4%BA%E6%8F%92%E4%BB%B6-%E6%AD%A3%E5%B8%B8/main.js"; // 浏览器对非 ASCII 段的编码。
        assert_eq!(super::read_plugin_asset(&directory, encoded).unwrap().1, b"encoded");
        assert_eq!(super::read_plugin_asset(&directory, "演示插件-正常/main.js").unwrap().1, b"encoded");
        for path in ["%2e%2e/main.js", "ok/%2e%2e/main.js", "%2e%2e%2fmain.js", "%2E/main.js", "%5cmain.js", "%00main.js"]
        {
            assert!(super::read_plugin_asset(&directory, path).is_none(), "解码后仍应拒绝: {path}");
        }
        for path in ["%ZZ/main.js", "%E6/main.js", "%FF/main.js", "main%2Ejs%"]
        {
            assert!(super::read_plugin_asset(&directory, path).is_none(), "非法编码应 404: {path}");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 设置窗口来源必须等于协议名加 `.localhost`，否则 Tauri 不把它当本地 IPC 来源。
    #[test]
    fn settings_page_url_matches_protocol_name()
    {
        let url = super::settings_page_url(); // 设置窗口实际导航地址。
        assert_eq!(url.scheme(), "http");
        assert_eq!(url.path(), "/");
        assert_eq!(url.host_str().and_then(|host| host.strip_suffix(".localhost")), Some(super::SETTINGS_PROTOCOL));
        // 每次创建窗口都换 `boot` 序号，入口页重新读取，不依赖缓存头。
        let first = url.query_pairs().find(|(name, _)| name == "boot").map(|(_, value)| value.into_owned());
        let second = super::settings_page_url().query_pairs().find(|(name, _)| name == "boot").map(|(_, value)| value.into_owned());
        assert!(first.is_some(), "设置页地址必须带 boot 序号");
        assert_ne!(first, second, "连续两次建窗的 boot 序号必须不同");
    }
}

#[cfg(test)]
#[path = "desktop_host.test.rs"]
mod tests;

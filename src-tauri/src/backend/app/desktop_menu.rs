//! 注册 Explorer 桌面菜单，并将静态动词转交给应用主线程。
use tauri::AppHandle;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCreateKeyExW, RegDeleteTreeW, RegSetValueExW};
use windows::Win32::UI::Shell::{SHCNE_ASSOCCHANGED, SHCNF_IDLIST, SHChangeNotify};
use windows::Win32::UI::WindowsAndMessaging::{CREATESTRUCTW, CreateWindowExW, DefWindowProcW, DestroyWindow, FindWindowExW, GWLP_USERDATA, GetWindowLongPtrW, HWND_MESSAGE, RegisterClassW, SMTO_ABORTIFHUNG, SendMessageTimeoutW, SetWindowLongPtrW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_NCCREATE, WNDCLASSW};
use windows::core::{HSTRING, Owned, PCWSTR, w};

pub const REGISTRY_PATH: &str = r"Software\Classes\DesktopBackground\shell\DesktopTools"; // 只写当前用户的产品专属键。
const RECEIVER: PCWSTR = w!("DesktopToolsDesktopMenu"); // 当前会话的命令接收窗口。
const MESSAGE: u32 = WM_APP + 0x64; // 仅传递固定数字动词，不接收路径或脚本。
const DISPATCH_MESSAGE: u32 = MESSAGE + 1; // 脱离跨进程 SendMessage 的同步调用栈后再访问 COM。
/// 同一次菜单点击会被 Shell 拆成多个辅助进程依次转发；这个窗口内的同名词只执行首次。
const DISPATCH_MERGE_WINDOW: std::time::Duration = std::time::Duration::from_millis(1500);
/// 各注册动词最近一次被接受执行的时刻，用于合并重复转发。
static LAST_ACCEPTED: std::sync::Mutex<Vec<(u32, std::time::Instant)>> = std::sync::Mutex::new(Vec::new());
static OWN_RECEIVER: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0); // 退出时只销毁本进程创建的窗口。
const ACTIONS: [(&str, &str, u32); 6] = [("create-fence", "新建围栏", 0x7804), ("create-folder-portal", "新建文件夹映射", 0x7808), ("create-collect-box", "添加收集箱", 0x780A), ("create-weather-tile", "添加天气", 0x780C), ("settings", "打开软件设置", 0x7807), ("exit", "退出整理", 0x7809)]; // 运行态注册表、启动参数与消息校验共用的动作清单。

/// 区分已经处理的命令与需要启动应用的初始动作。
pub enum Startup
{
    Exit,
    Native(Owned<windows::Win32::Foundation::HANDLE>),
    Run(Option<u32>, Owned<windows::Win32::Foundation::HANDLE>),
}

/// 注册一个 UTF-16 字符串值，句柄在写入结束时自动关闭。
fn write_value(path: &str, name: &str, value: &str) -> Result<(), String>
{
    let mut key = HKEY::default(); // 新建或打开当前产品子键。
    unsafe { RegCreateKeyExW(HKEY_CURRENT_USER, &HSTRING::from(path), None, PCWSTR::null(), REG_OPTION_NON_VOLATILE, KEY_WRITE, None, &mut key, None) }.ok().map_err(|error| error.to_string())?;
    let key = unsafe { Owned::new(key) }; // 所有失败分支均关闭句柄。
    let bytes: Vec<u8> = value.encode_utf16().chain(Some(0)).flat_map(u16::to_le_bytes).collect(); // 包含字符串终止符。
    unsafe { RegSetValueExW(*key, &HSTRING::from(name), None, REG_SZ, Some(&bytes)) }.ok().map_err(|error| error.to_string())
}

/// 生成固定动作的带引号启动命令，支持安装路径含空格与中文。
fn command_line(executable: &std::path::Path, action: &str) -> Result<String, String>
{
    let executable = executable.to_str().ok_or("程序路径不是有效 Unicode")?; // 注册表命令路径。
    if executable.contains('"') || !ACTIONS.iter().any(|entry| entry.0 == action)
    {
        return Err("桌面菜单启动参数无效".into());
    }
    Ok(format!("\"{executable}\" --desktop-menu {action}"))
}

/// 通知 Explorer 重新读取当前用户的桌面菜单注册表。
fn refresh_shell_menu() { unsafe { SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST, None, None) }; }

/// 将产品菜单登记到 Explorer 的桌面背景，不获取或修改任何 HMENU。
pub fn register() -> Result<(), String>
{
    let executable = std::env::current_exe().map_err(|error| error.to_string())?; // 当前安装或开发程序。
    prepare_menu_icons(&crate::backend::infrastructure::tools::log::default_directory()?.join("menu-icons"))?;
    register_actions(REGISTRY_PATH, &executable, true)?;
    refresh_shell_menu();
    crate::log_info!("桌面菜单：已注册当前用户菜单，路径=HKCU\\{REGISTRY_PATH}");
    Ok(())
}

/// 用当前动作全集替换产品菜单子树，供正式注册和隔离注册表验证共用。
fn register_actions(registry_path: &str, executable: &std::path::Path, running: bool) -> Result<(), String>
{
    let result = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(registry_path)) }; // 仅重建产品键，清除另一状态的命令和级联标记。
    if result.0 != 2
    {
        result.ok().map_err(|error| error.to_string())?;
    }
    write_value(registry_path, "MUIVerb", if running { "Desktop Tools" } else { "打开程序" })?;
    write_value(registry_path, "Icon", &format!("\"{}\",0", executable.display()))?;
    write_value(registry_path, "SeparatorBefore", "")?;
    write_value(registry_path, "SeparatorAfter", "")?;
    if !running
    {
        return write_value(&format!(r"{registry_path}\command"), "", &format!("\"{}\"", executable.display()));
    }
    write_value(registry_path, "SubCommands", "")?;
    let icons = crate::backend::infrastructure::tools::log::default_directory()?.join("menu-icons"); // 独立于配置目录迁移，退出后仍可由 Explorer 读取。
    for (index, (action, label, _)) in ACTIONS.iter().enumerate()
    {
        let key = format!(r"{registry_path}\shell\{index:02}-{action}"); // 序号保证菜单顺序稳定。
        write_value(&key, "MUIVerb", label)?;
        write_value(&key, "Icon", &format!("\"{}\",0", icons.join(format!("{action}.ico")).display()))?;
        write_value(&format!(r"{key}\command"), "", &command_line(executable, action)?)?;
    }
    Ok(())
}

/// 从嵌入的 Lucide SVG 生成多尺寸 ICO，仅在内容变化时写入。
fn prepare_menu_icons(directory: &std::path::Path) -> Result<(), String>
{
    let sources = [include_str!("../../../../resources/menu-fence.svg"), include_str!("../../../../resources/menu-folder.svg"), include_str!("../../../../resources/menu-collect.svg"), include_str!("../../../../resources/menu-weather.svg"), include_str!("../../../../resources/menu-settings.svg"), include_str!("../../../../resources/menu-exit.svg")]; // 顺序与动作表一致。
    std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    for ((action, _, _), source) in ACTIONS.iter().zip(sources)
    {
        let svg = source.replace("currentColor", "#687481"); // 中性图标兼顾 Explorer 的浅深菜单背景。
        let tree = resvg::usvg::Tree::from_data(svg.as_bytes(), &resvg::usvg::Options::default()).map_err(|error| error.to_string())?; // 官方 SVG 几何。
        let mut images = Vec::new(); // Windows 按 DPI 选择的 PNG 图像。
        for size in [16u32, 24, 32, 48]
        {
            let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size).ok_or("菜单图标分配失败")?; // 一次性栅格缓冲。
            resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(size as f32 / tree.size().width(), size as f32 / tree.size().height()), &mut pixmap.as_mut());
            images.push((size, pixmap.encode_png().map_err(|error| error.to_string())?));
        }
        let mut ico = vec![0, 0, 1, 0, images.len() as u8, 0]; // ICONDIR，后接目录项和 PNG 数据。
        let mut offset = 6 + images.len() as u32 * 16; // 首个图像偏移。
        for (size, png) in &images
        {
            ico.extend_from_slice(&[*size as u8, *size as u8, 0, 0, 1, 0, 32, 0]);
            ico.extend_from_slice(&(png.len() as u32).to_le_bytes());
            ico.extend_from_slice(&offset.to_le_bytes());
            offset += png.len() as u32;
        }
        for (_, png) in images
        {
            ico.extend_from_slice(&png);
        }
        let path = directory.join(format!("{action}.ico")); // 每个动作独立资源。
        if std::fs::read(&path).ok().as_deref() != Some(ico.as_slice())
        {
            std::fs::write(path, ico).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

/// 在启动 Shell 与 guardian 之前处理安装、移除和已有实例命令。
pub fn prepare_startup() -> Result<Startup, String>
{
    // `--tuning` 只给原生桌面调参层用，不参与启动模式判定；启动时由渲染层单独读取。
    let arguments: Vec<String> = std::env::args().skip(1).filter(|argument| argument != "--tuning").collect(); // 固定命令入口。
    let action = match arguments.as_slice()
    {
        [] => None,
        [flag] if flag == "--native-desktop" => None,
        [flag] if flag == "--register-desktop-menu" =>
        {
            let executable = std::env::current_exe().map_err(|error| error.to_string())?;
            register_actions(REGISTRY_PATH, &executable, false)?;
            refresh_shell_menu();
            return Ok(Startup::Exit);
        }
        [flag] if flag == "--unregister-desktop-menu" =>
        {
            let result = unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, &HSTRING::from(REGISTRY_PATH)) }; // 只移除产品专属键。
            if result.0 != 2
            {
                result.ok().map_err(|error| error.to_string())?;
            }
            refresh_shell_menu();
            return Ok(Startup::Exit);
        }
        [flag, action] if flag == "--desktop-menu" => Some(ACTIONS.iter().find(|entry| entry.0 == action).ok_or("未知桌面菜单动作")?.2),
        _ => return Err("未知启动参数".into()),
    }; // 没有运行实例时保留的初始动作。
    let mutex = unsafe { windows::Win32::System::Threading::CreateMutexW(None, false, w!("Local\\DesktopTools.DesktopMenu.Instance")) }.map_err(|error| error.to_string())?; // 防止启动过程中连续点击产生两个宿主。
    let exists = unsafe { windows::Win32::Foundation::GetLastError() } == windows::Win32::Foundation::ERROR_ALREADY_EXISTS; // 紧接创建读取结果。
    let mutex = unsafe { Owned::new(mutex) }; // 主实例持有到退出，辅助进程返回时释放。
    if arguments.as_slice() == ["--native-desktop"]
    {
        return if exists
        {
            Err("已有主实例，未切换其桌面宿主".into())
        }
        else
        {
            Ok(Startup::Native(mutex))
        };
    }
    if !exists
    {
        return Ok(Startup::Run(action, mutex));
    }
    let started = std::time::Instant::now(); // 等待主实例完成启动的上限。
    let receiver = loop
    {
        let hwnd = unsafe { FindWindowExW(Some(HWND_MESSAGE), None, RECEIVER, PCWSTR::null()) }.unwrap_or_default(); // 当前会话的接收窗口。
        if !hwnd.is_invalid()
        {
            break hwnd;
        }
        if started.elapsed().as_secs() >= 10
        {
            return Err("主程序正在启动，但桌面菜单接收窗口尚未就绪".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    };
    crate::log_debug!("桌面菜单：辅助进程准备转发，进程={}，动作={action:?}", std::process::id());
    let mut acknowledged = 0; // 主实例确认接收后辅助进程才成功退出。
    let sent = unsafe { SendMessageTimeoutW(receiver, MESSAGE, WPARAM(action.unwrap_or(0x7807) as usize), LPARAM(0), SMTO_ABORTIFHUNG, 2000, Some(&mut acknowledged)) };
    crate::log_debug!("桌面菜单：辅助进程已返回，进程={}，动作={action:?}，结果={sent:?}，确认={acknowledged}", std::process::id());
    if sent.0 == 0 || acknowledged != 1
    {
        return Err("运行中的程序未接收桌面菜单命令".into());
    }
    let _ = crate::backend::infrastructure::tools::log::shutdown(); // 辅助进程即将退出，先排空转发日志供取证。
    Ok(Startup::Exit)
}

/// 裁决一次注册动词：同一动词距上次接受不足合并窗口时视为同一次点击的重复转发。
fn accept_dispatch(action: u32, now: std::time::Instant) -> bool
{
    let mut accepted = LAST_ACCEPTED.lock().unwrap_or_else(std::sync::PoisonError::into_inner); // 接收窗口只跑在主线程，锁仅防测试并发。
    if let Some((_, at)) = accepted.iter_mut().find(|(verb, _)| *verb == action)
    {
        if now.saturating_duration_since(*at) < DISPATCH_MERGE_WINDOW
        {
            return false;
        }
        *at = now;
        return true;
    }
    accepted.push((action, now));
    true
}

/// 将经过校验的数字动词排入主线程，不在窗口过程内执行文件操作。
unsafe extern "system" fn receiver_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT
{
    if message == WM_NCCREATE
    {
        let create = unsafe { &*(lparam.0 as *const CREATESTRUCTW) }; // 创建方持有的应用句柄。
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize) };
    }
    let pointer = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut AppHandle; // 生命周期与接收窗口一致。
    if (message == MESSAGE || message == DISPATCH_MESSAGE) && !pointer.is_null() && ACTIONS.iter().any(|entry| entry.2 as usize == wparam.0)
    {
        if message == MESSAGE
        {
            let posted = unsafe { windows::Win32::UI::WindowsAndMessaging::PostMessageW(Some(hwnd), DISPATCH_MESSAGE, wparam, LPARAM(0)) }.is_ok();
            crate::log_debug!("桌面菜单：接收窗口收到跨进程消息，命令={:#x}，主进程={}，已排入={posted}", wparam.0, std::process::id());
            return LRESULT(isize::from(posted));
        }
        if !accept_dispatch(wparam.0 as u32, std::time::Instant::now())
        {
            crate::log_debug!("桌面菜单：合并重复转发，命令={:#x}，主进程={}", wparam.0, std::process::id());
            return LRESULT(0);
        }
        crate::log_debug!("桌面菜单：接收窗口开始执行，命令={:#x}，主进程={}", wparam.0, std::process::id());
        let app = unsafe { &*pointer }; // 当前已回到主线程消息队列，不处于跨进程同步回调。
        if let Err(error) = crate::backend::commands::execute_registered_desktop_menu(app, wparam.0 as u32)
        {
            crate::log_error!("桌面菜单：命令执行失败，错误：{error}");
        }
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// 共享既有消息窗口身份与固定动词协议；保护态不注册 Explorer 菜单、不执行产品命令。
fn create_receiver(proc: windows::Win32::UI::WindowsAndMessaging::WNDPROC, data: *const std::ffi::c_void) -> Result<HWND, String>
{
    let module = unsafe { GetModuleHandleW(None) }.map_err(|e| e.to_string())?;
    let class = WNDCLASSW { lpfnWndProc: proc, hInstance: HINSTANCE(module.0), lpszClassName: RECEIVER, ..Default::default() };
    if unsafe { RegisterClassW(&class) } == 0
    {
        return Err("注册桌面菜单接收窗口失败".into());
    }
    unsafe { CreateWindowExW(WINDOW_EX_STYLE::default(), RECEIVER, w!(""), WINDOW_STYLE::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(HINSTANCE(module.0)), Some(data)) }.map_err(|e| e.to_string())
}

/// 只允许正常退出；显式原生保护态没有设置/菜单 WebView。
pub(crate) struct ExitReceiver(HWND);
impl ExitReceiver
{
    pub fn install() -> Result<Self, String> { create_receiver(Some(exit_only_proc), std::ptr::null()).map(Self) }
}
impl Drop for ExitReceiver
{
    fn drop(&mut self) { let _ = unsafe { DestroyWindow(self.0) }; }
}
unsafe extern "system" fn exit_only_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT
{
    if message == MESSAGE && wparam.0 == 0x7809
    {
        unsafe { windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(0) };
        return LRESULT(1);
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}
/// 在主线程创建消息接收窗口，随后更新注册表中的程序路径。
pub fn install(app: &AppHandle, initial: Option<u32>) -> Result<(), String>
{
    let pointer = Box::into_raw(Box::new(app.clone()));
    let hwnd = match create_receiver(Some(receiver_proc), pointer.cast())
    {
        Ok(hwnd) => hwnd,
        Err(error) =>
        {
            drop(unsafe { Box::from_raw(pointer) });
            return Err(error);
        }
    };
    OWN_RECEIVER.store(hwnd.0 as isize, std::sync::atomic::Ordering::Relaxed);
    if let Err(error) = register()
    {
        shutdown();
        return Err(error);
    }
    if let Some(action) = initial
    {
        unsafe { windows::Win32::UI::WindowsAndMessaging::PostMessageW(Some(hwnd), MESSAGE, WPARAM(action as usize), LPARAM(0)) }.map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// 主线程退出时回退菜单、销毁接收窗口并释放应用引用。
pub fn shutdown()
{
    if let Ok(executable) = std::env::current_exe()
    {
        if let Err(error) = register_actions(REGISTRY_PATH, &executable, false)
        {
            crate::log_error!("桌面菜单：退出时回退为打开程序失败，错误：{error}");
        }
        else
        {
            refresh_shell_menu();
        }
    }
    let hwnd = HWND(OWN_RECEIVER.swap(0, std::sync::atomic::Ordering::Relaxed) as *mut std::ffi::c_void); // 当前实例的接收窗口。
    if !hwnd.is_invalid()
    {
        let pointer = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut AppHandle; // 创建时分配的引用。
        if unsafe { DestroyWindow(hwnd) }.is_ok() && !pointer.is_null()
        {
            drop(unsafe { Box::from_raw(pointer) });
        }
    }
}

#[cfg(test)]
#[path = "desktop_menu.test.rs"]
mod tests;

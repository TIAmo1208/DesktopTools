use super::*;

/// 菜单的隔离 owner：菜单归它所有；它收到「菜单矩形外的指针点击」或自身失焦时请求关闭菜单。
///
/// 非激活弹层收不到窗口外的点击（点击落在别的窗口上），所以「外部点击关闭」只能由 owner 判定；
/// 这里用隐藏 owner + 定向消息演示这条路径，日志里明确标为合成消息，不冒充物理输入。
struct OwnerRuntime
{
    menu: HWND,
    close_requested: bool,
    events: Vec<String>,
}

const OWNER_CLASS: PCWSTR = w!("DesktopToolsMenuOwner");

unsafe extern "system" fn owner_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT
{
    let runtime = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut OwnerRuntime;
    if runtime.is_null()
    {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let runtime = unsafe { &mut *runtime };
    match message
    {
        WM_LBUTTONDOWN | WM_RBUTTONDOWN =>
        {
            // 协议：owner 消息里的坐标是**客户区**坐标，必须先用 ClientToScreen 换成屏幕坐标，
            // 再与菜单的屏幕矩形（GetWindowRect）比较；两者绝不可直接比。
            let client = POINT { x: (lparam.0 & 0xFFFF) as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as i16 as i32 };
            let mut screen = client;
            let mut owner_rect = RECT::default();
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut screen);
                let _ = GetWindowRect(hwnd, &mut owner_rect);
            }
            let mut rect = RECT::default();
            let inside = unsafe { GetWindowRect(runtime.menu, &mut rect) }.is_ok() && menu_contains_screen_point(rect, screen.x, screen.y);
            runtime.events.push(format!("[owner] 合成点击 client=({},{}) screen=({},{}) owner_origin=({},{}) -> 菜单矩形内={inside}", client.x, client.y, screen.x, screen.y, owner_rect.left, owner_rect.top));
            if !inside
            {
                runtime.close_requested = true;
                runtime.events.push("[owner] 点击落在菜单矩形外 -> 请求关闭菜单".to_string());
            }
        }
        WM_KILLFOCUS =>
        {
            runtime.close_requested = true;
            runtime.events.push("[owner] 自身失焦 -> 请求关闭菜单".to_string());
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// 注册 owner 窗口类（进程内一次）。
fn register_owner_class(instance: HINSTANCE) -> Result<()>
{
    static REGISTERED: OnceLock<std::result::Result<(), String>> = OnceLock::new();
    let outcome = REGISTERED.get_or_init(|| {
        let class = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(owner_proc), hInstance: instance, lpszClassName: OWNER_CLASS, ..Default::default() };
        match unsafe { RegisterClassExW(&class) } == 0
        {
            true => Err("RegisterClassExW(owner) 失败".to_string()),
            false => Ok(()),
        }
    });
    match outcome
    {
        Ok(()) => Ok(()),
        Err(message) => Err(Error::new(E_FAIL, message.clone())),
    }
}

/// 建窗/附着/显示失败时的回收器（RAII）：**同时**托管两个 HWND 与两处运行时 Box。
///
/// drop 顺序写死为「清 USERDATA → 释放 Box → 销毁窗口」，原因：`DestroyWindow` 会重入本进程的 WndProc，
/// 若先销毁窗口或先释放 Box，WndProc 可能通过 `GWLP_USERDATA` 读到已释放的运行时；先把 USERDATA 清空，
/// 重入时拿到的是空指针，会走安全分支。
struct WindowGuard
{
    owner: HWND,
    menu: HWND,
    owner_runtime: *mut OwnerRuntime,
    menu_runtime: *mut MenuRuntime,
    armed: bool,
}

impl WindowGuard
{
    fn new(owner: HWND, owner_runtime: *mut OwnerRuntime) -> Self
    {
        Self { owner, menu: HWND::default(), owner_runtime, menu_runtime: std::ptr::null_mut(), armed: true }
    }
}

impl Drop for WindowGuard
{
    fn drop(&mut self)
    {
        if !self.armed
        {
            return;
        }
        unsafe {
            if !self.menu.is_invalid()
            {
                SetWindowLongPtrW(self.menu, GWLP_USERDATA, 0);
            }
            if !self.owner.is_invalid()
            {
                SetWindowLongPtrW(self.owner, GWLP_USERDATA, 0);
            }
            if !self.menu_runtime.is_null()
            {
                drop(Box::from_raw(self.menu_runtime));
                self.menu_runtime = std::ptr::null_mut();
            }
            if !self.owner_runtime.is_null()
            {
                drop(Box::from_raw(self.owner_runtime));
                self.owner_runtime = std::ptr::null_mut();
            }
            if !self.menu.is_invalid() && IsWindow(Some(self.menu)).as_bool()
            {
                let _ = DestroyWindow(self.menu);
            }
            if !self.owner.is_invalid() && IsWindow(Some(self.owner)).as_bool()
            {
                let _ = DestroyWindow(self.owner);
            }
            self.menu = HWND::default();
            self.owner = HWND::default();
        }
    }
}

/// 运行时存活计数：只用于证明失败路径把 Box 真的释放了（建一个 +1、Drop 一次 -1）。
static LIVE_RUNTIMES: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// 当前仍存活的菜单/owner 运行时数量（测试与诊断读）。
pub fn live_runtimes() -> isize
{
    LIVE_RUNTIMES.load(std::sync::atomic::Ordering::SeqCst)
}

impl Drop for MenuRuntime
{
    fn drop(&mut self)
    {
        LIVE_RUNTIMES.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

impl Drop for OwnerRuntime
{
    fn drop(&mut self)
    {
        LIVE_RUNTIMES.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// 打开过程中的故障注入点（只用于诊断/测试，证明失败路径会回收资源）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OpenFault
{
    /// 正常运行。
    None,
    /// 建窗成功后让附着之后的一步失败：模拟 `SetWindowPos` 返回错误。
    Show,
}

/// 菜单窗口运行时：WndProc 通过 `GWLP_USERDATA` 拿到它，用它重绘并记录事件。
pub struct MenuRuntime
{
    pub state: MenuState,
    /// 关闭请求（由 WndProc 置位，真正销毁交给消息泵之后的 `MenuWindow::pump`）。
    pub close_requested: bool,
    pub close_reason: Option<String>,
    pub style: MenuStyle,
    pub colors: crate::native_ui::render::theme::MenuColors,
    pub host: SurfaceHost,
    pub painter: *mut Painter,
    pub devices: *mut Devices,
    pub geometry: HostGeometry,
    pub events: Vec<String>,
    pub closed: bool,
}

const MENU_CLASS: PCWSTR = w!("DesktopToolsNativeMenu");

/// 菜单弹层窗口：创建、显示、按状态重绘、销毁。
pub struct MenuWindow
{
    pub hwnd: HWND,
    runtime: *mut MenuRuntime,
    /// 隔离 owner 窗口及其运行时（外部点击/失焦的关闭入口）。
    pub owner: HWND,
    owner_runtime: *mut OwnerRuntime,
}

impl MenuWindow
{
    /// 在给定屏幕矩形上创建置顶非激活弹层，并把第一帧画出来。
    ///
    /// 资源边界：owner/菜单的 HWND 与两处运行时 Box 从创建那一刻就交给 `WindowGuard`；
    /// 之后 `SurfaceHost::attach`、`SetWindowPos(SWP_SHOWWINDOW)`、可见性后验任一步失败，
    /// guard 都会把 Box 与窗口一起回收，不留半建 HWND，也不漏 Box。
    pub fn open(initial: MenuState, style: MenuStyle, colors: crate::native_ui::render::theme::MenuColors, painter: &mut Painter, devices: &mut Devices, work_area: PixelRect, dpi: DpiScale) -> Result<Self>
    {
        Self::open_with_fault(initial, style, colors, painter, devices, work_area, dpi, OpenFault::None)
    }

    /// 带故障注入的打开（诊断/测试用）：`OpenFault::Show` 会在窗口建好之后让显示这一步失败。
    #[allow(clippy::too_many_arguments)]
    pub fn open_with_fault(initial: MenuState, style: MenuStyle, colors: crate::native_ui::render::theme::MenuColors, painter: &mut Painter, devices: &mut Devices, work_area: PixelRect, dpi: DpiScale, fault: OpenFault) -> Result<Self>
    {
        let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }.map(|value| HINSTANCE(value.0))?;
        register_menu_class(instance)?;
        register_owner_class(instance)?;
        // owner 先建：菜单必须归它所有（外部点击/失焦由 owner 判定）。
        let owner = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), OWNER_CLASS, &HSTRING::from("菜单 owner"), WS_POPUP, 0, 0, 0, 0, None, None, Some(instance), None) }?;
        let owner_runtime = Box::into_raw(Box::new(OwnerRuntime { menu: HWND::default(), close_requested: false, events: Vec::new() }));
        LIVE_RUNTIMES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        unsafe {
            SetWindowLongPtrW(owner, GWLP_USERDATA, owner_runtime as isize);
        }
        // guard 在**任何可失败调用之前**接管：owner 一定被回收。
        let mut guard = WindowGuard::new(owner, owner_runtime);
        // 菜单几何按 DIP → 物理像素换算，窗口矩形取菜单自身大小。
        let x = work_area.left + (initial.layout.rect.x * dpi.scale()).round() as i32;
        let y = work_area.top + (initial.layout.rect.y * dpi.scale()).round() as i32;
        let width = (initial.layout.rect.width * dpi.scale()).round().max(1.0) as i32;
        let height = (initial.layout.rect.height * dpi.scale()).round().max(1.0) as i32;
        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP,
                MENU_CLASS,
                &HSTRING::from("原生菜单"),
                WS_POPUP,
                x,
                y,
                width,
                height,
                Some(owner),
                None,
                Some(instance),
                None,
            )
        }?;
        guard.menu = hwnd;
        let geometry = HostGeometry::for_work_area(PixelRect::new(x, y, x + width, y + height), dpi);
        let host = SurfaceHost::attach(hwnd, geometry, &devices.composition)?; // 失败 → guard 回收窗口与 owner
        let runtime = Box::into_raw(Box::new(MenuRuntime { state: initial, close_requested: false, close_reason: None, style, colors, host, painter: painter as *mut Painter, devices: devices as *mut Devices, geometry, events: Vec::new(), closed: false }));
        LIVE_RUNTIMES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        guard.menu_runtime = runtime;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, runtime as isize);
            (*owner_runtime).menu = hwnd;
        }
        if fault == OpenFault::Show
        {
            return Err(Error::new(E_FAIL, "注入故障：显示阶段失败（用于验证资源回收）"));
        }
        // 显示用 SetWindowPos(SWP_SHOWWINDOW)：它的返回值带 GetLastError，能真正判失败；
        // 不用 ShowWindow 的返回值判断——那个值表示「此前是否可见」，新建隐藏窗首次显示正常也返回 0。
        unsafe {
            SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW).map_err(|error| Error::new(E_FAIL, format!("SetWindowPos(TOPMOST|SHOWWINDOW) 失败：{error}")))?;
        }
        if !unsafe { IsWindowVisible(hwnd).as_bool() }
        {
            return Err(Error::new(E_FAIL, "窗口显示后仍不可见（IsWindowVisible=false）"));
        }
        guard.armed = false; // 成功交接：后续由 MenuWindow 负责回收
        let window = Self { hwnd, runtime, owner, owner_runtime };
        window.repaint()?;
        Ok(window)
    }

    /// 重绘当前状态（状态变化后调用）。
    pub fn repaint(&self) -> Result<()>
    {
        let runtime = unsafe { &mut *self.runtime };
        let list = runtime.state.draw(&runtime.style, &runtime.colors);
        let painter = unsafe { &mut *runtime.painter };
        let devices = unsafe { &mut *runtime.devices };
        runtime.host.submit(runtime.geometry, painter, devices, &list, None)?;
        Ok(())
    }

    /// 事件日志（WndProc 里记录）。
    pub fn events(&self) -> Vec<String>
    {
        unsafe { (*self.runtime).events.clone() }
    }

    /// 只泵消息：把投递进来的按键/鼠标交给 WndProc（不销毁窗口）。
    pub fn pump(&self)
    {
        let mut message = MSG::default();
        for _ in 0..64
        {
            let mut dispatched = false;
            unsafe {
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool()
                {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                    dispatched = true;
                }
            }
            if !dispatched
            {
                break;
            }
        }
    }

    /// WndProc 请求的关闭原因（`None` 表示菜单还开着）。
    pub fn close_reason(&self) -> Option<String>
    {
        unsafe { (*self.runtime).close_reason.clone() }
    }

    /// owner 记录的事件（外部点击/失焦）。
    pub fn owner_events(&self) -> Vec<String>
    {
        if self.owner_runtime.is_null()
        {
            return Vec::new();
        }
        unsafe { (*self.owner_runtime).events.clone() }
    }

    /// owner 是否请求关闭菜单。
    pub fn owner_close_requested(&self) -> bool
    {
        !self.owner_runtime.is_null() && unsafe { (*self.owner_runtime).close_requested }
    }

    /// 取出并清空至今记录的事件（便于按时间顺序写日志，不必等窗口关闭）。
    pub fn take_events(&self) -> Vec<String>
    {
        unsafe { std::mem::take(&mut (*self.runtime).events) }
    }

    /// 当前菜单状态（供诊断读取高亮与布局）。
    pub fn state(&self) -> &MenuState
    {
        unsafe { &(*self.runtime).state }
    }

    /// 关闭并销毁窗口，释放运行时。
    pub fn close(mut self) -> Vec<String>
    {
        let mut events = self.events();
        events.extend(unsafe { (*self.owner_runtime).events.clone() });
        // 先让所有 &mut 借用结束，再销毁窗口（DestroyWindow 会重入 WndProc）。
        let runtime = self.runtime;
        let owner = self.owner;
        let owner_runtime = self.owner_runtime;
        self.runtime = std::ptr::null_mut();
        self.owner_runtime = std::ptr::null_mut();
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            drop(Box::from_raw(runtime));
            let _ = DestroyWindow(owner);
            drop(Box::from_raw(owner_runtime));
        }
        events
    }
}

impl Drop for MenuWindow
{
    fn drop(&mut self)
    {
        if !self.runtime.is_null()
        {
            let runtime = self.runtime;
            let owner = self.owner;
            let owner_runtime = self.owner_runtime;
            self.runtime = std::ptr::null_mut();
            self.owner_runtime = std::ptr::null_mut();
            unsafe {
                let _ = DestroyWindow(self.hwnd);
                drop(Box::from_raw(runtime));
                if !owner.is_invalid()
                {
                    let _ = DestroyWindow(owner);
                }
                if !owner_runtime.is_null()
                {
                    drop(Box::from_raw(owner_runtime));
                }
            }
        }
    }
}

/// 菜单窗口过程：方向键/回车/Esc、鼠标悬停与点击、失活即关闭。
unsafe extern "system" fn menu_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT
{
    let runtime = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut MenuRuntime;
    if runtime.is_null()
    {
        return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let runtime = unsafe { &mut *runtime };
    match message
    {
        WM_KEYDOWN =>
        {
            let key = wparam.0 as u16;
            match runtime.state.key(key)
            {
                Some(MenuEvent::Activated(id)) =>
                {
                    runtime.events.push(format!("key {key:#06x} -> activated {id}"));
                    request_close(runtime, "Enter 触发");
                }
                Some(MenuEvent::Closed(reason)) =>
                {
                    runtime.events.push(format!("key {key:#06x} -> closed {reason}"));
                    request_close(runtime, reason);
                }
                // 诊断菜单窗口只呈现单层菜单，不实现悬停级联：右方向键不产生动作。
                Some(MenuEvent::OpenChild(index)) => runtime.events.push(format!("key {key:#06x} -> open-child {index}")),
                Some(MenuEvent::Highlight(_, next)) =>
                {
                    runtime.events.push(format!("key {key:#06x} -> highlight {}", runtime.state.highlighted_id().unwrap_or("-")));
                    let _ = next;
                    repaint_runtime(runtime);
                }
                None => {}
            }
            return LRESULT(0);
        }
        WM_MOUSEMOVE =>
        {
            let (x, y) = cursor_in_menu(hwnd, lparam);
            if let Some(MenuEvent::Highlight(_, _)) = runtime.state.hover(x, y)
            {
                runtime.events.push(format!("hover ({x:.1},{y:.1}) -> highlight {}", runtime.state.highlighted_id().unwrap_or("-")));
                repaint_runtime(runtime);
            }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN =>
        {
            let (x, y) = cursor_in_menu(hwnd, lparam);
            match runtime.state.click(x, y)
            {
                Some(MenuEvent::Activated(id)) =>
                {
                    runtime.events.push(format!("click ({x:.1},{y:.1}) -> activated {id}"));
                    request_close(runtime, "菜单项点击");
                }
                _ =>
                {
                    runtime.events.push(format!("click ({x:.1},{y:.1}) -> no item"));
                    request_close(runtime, "菜单内非条目区点击");
                }
            }
            return LRESULT(0);
        }
        WM_ACTIVATE =>
        {
            // 只有 WA_INACTIVE（低 16 位 == 0）才代表本窗口失去激活，才允许关闭。
            let code = (wparam.0 & 0xFFFF) as u32;
            if activation_should_close(code)
            {
                runtime.events.push(format!("[menu] WM_ACTIVATE WA_INACTIVE(0x{code:04X}) -> close"));
                request_close(runtime, "失活(WA_INACTIVE)");
            }
            else
            {
                runtime.events.push(format!("[menu] WM_ACTIVATE 0x{code:04X} -> 不关闭"));
            }
            return LRESULT(0);
        }
        WM_KILLFOCUS | WM_CAPTURECHANGED =>
        {
            runtime.events.push(format!("[menu] message {message:#06x} -> close 焦点移出"));
            request_close(runtime, "焦点移出");
            return LRESULT(0);
        }
        WM_PAINT =>
        {
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_DESTROY =>
        {
            runtime.closed = true;
            runtime.events.push("[menu] WM_DESTROY".to_string());
            return LRESULT(0);
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// 客户端坐标（物理像素）→ 菜单局部 DIP。
fn cursor_in_menu(hwnd: HWND, lparam: LPARAM) -> (f32, f32)
{
    // WM_MOUSEMOVE / WM_LBUTTONDOWN 的 lparam 已经是客户端坐标（物理像素），只需按 DPI 换成 DIP。
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    let dpi = unsafe { GetDpiForWindow(hwnd) }.max(96) as f32 / 96.0;
    (x as f32 / dpi, y as f32 / dpi)
}

/// 重绘（忽略错误：状态变化不该把进程带崩）。
fn repaint_runtime(runtime: &mut MenuRuntime)
{
    let list = runtime.state.draw(&runtime.style, &runtime.colors);
    let painter = unsafe { &mut *runtime.painter };
    let devices = unsafe { &mut *runtime.devices };
    if let Ok(_) = runtime.host.submit(runtime.geometry, painter, devices, &list, None)
    {
    }
}

/// 请求关闭：只在运行时上置位，真正 `DestroyWindow` 由 `MenuWindow::pump` 在借用结束后执行
/// （`DestroyWindow` 会重入本 WndProc，不能在还持有 `&mut MenuRuntime` 时调用）。
fn request_close(runtime: &mut MenuRuntime, reason: &str)
{
    if !runtime.close_requested
    {
        runtime.close_requested = true;
        runtime.close_reason = Some(reason.to_string());
        runtime.events.push(format!("[menu] close requested: {reason}"));
    }
}

/// 激活消息是否应关闭菜单：只有 `WA_INACTIVE`(0) 是失活；`WA_ACTIVE`(1)/`WA_CLICKACTIVE`(2) 都不关。
pub fn activation_should_close(code: u32) -> bool
{
    code == WA_INACTIVE
}

/// 注册菜单窗口类（进程内一次）。
fn register_menu_class(instance: HINSTANCE) -> Result<()>
{
    static REGISTERED: OnceLock<std::result::Result<(), String>> = OnceLock::new();
    let outcome = REGISTERED.get_or_init(|| {
        let class = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, style: CS_HREDRAW | CS_VREDRAW, lpfnWndProc: Some(menu_proc), hInstance: instance, hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(), lpszClassName: MENU_CLASS, ..Default::default() };
        match unsafe { RegisterClassExW(&class) } == 0
        {
            true => Err("RegisterClassExW 失败".to_string()),
            false => Ok(()),
        }
    });
    match outcome
    {
        Ok(()) => Ok(()),
        Err(message) => Err(Error::new(E_FAIL, message.clone())),
    }
}

/// 读菜单窗口的 EXSTYLE 与 STYLE 实际位（取证用）。
pub fn window_styles(hwnd: HWND) -> (i64, i64)
{
    unsafe { (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as i64, GetWindowLongPtrW(hwnd, GWL_STYLE) as i64) }
}

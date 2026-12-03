//! 桌面层自绘菜单的置顶弹层窗口。
//!
//! 为什么不能画在桌面宿主窗口里：桌面宿主经 `SetParent` 挂到 Explorer 的 `SHELLDLL_DefView` 之下，
//! 整棵窗口树位于桌面 z 带，任何前台窗口都能盖住它（[ADR-0040](../../../../docs/adr/0040-桌面层浮层由置顶弹层承载.md)）。
//! 所以菜单改成独立置顶窗口：`WS_POPUP` + `WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`，
//! 窗口矩形就是菜单矩形，内容仍由桌面层的绘制器画出来（同一份 DrawList，局部坐标）。
//!
//! 输入不在这里解释：窗口过程只把鼠标消息连同客户区坐标交回常驻循环，与桌面宿主窗口走同一条队列，
//! 菜单状态机（高亮、点击、关闭）仍只有一份，位于常驻循环里。

use windows::{
    Win32::{
        Foundation::{GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, WPARAM},
        Graphics::Gdi::ValidateRect,
        System::LibraryLoader::GetModuleHandleW,
        UI::WindowsAndMessaging::*,
    },
    core::{PCWSTR, Result, w},
};

use super::{
    draw::{DrawList, Rect},
    geometry::{DpiScale, HostGeometry, PixelRect},
    host::{Devices, SurfaceHost},
    painter::Painter,
};

/// 菜单弹层窗口类名（进程内注册一次）。
const MENU_POPUP_CLASS: PCWSTR = w!("DesktopToolsMenuPopup");

/// 注册菜单弹层窗口类；重复注册失败（已注册）直接忽略。
fn register_class(instance: HINSTANCE) -> Result<()>
{
    let class = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(popup_proc), hInstance: instance, lpszClassName: MENU_POPUP_CLASS, ..Default::default() };
    let _ = unsafe { RegisterClassExW(&class) };
    Ok(())
}

/// 窗口过程：只转发菜单需要的输入，其余交给系统默认处理。
///
/// 不在这里改菜单状态：状态机在常驻循环里，弹层只管把「哪个窗口、什么消息、客户区坐标」送回去。
unsafe extern "system" fn popup_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT
{
    match message
    {
        // Windows 在投递首击前询问是否激活；激活会让桌面宿主先失焦并关掉整个菜单组。
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONUP =>
        {
            super::resident::enqueue_input(hwnd, message, wparam.0, lparam.0);
            LRESULT(0)
        }
        // 合成表面自己画，不要系统擦背景；WM_PAINT 只销掉无效区。
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT =>
        {
            let _ = unsafe { ValidateRect(Some(hwnd), None) };
            LRESULT(0)
        }
        _ =>
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// 菜单矩形（工作区 DIP）→ 屏幕物理像素矩形（含工作区原点，支持副屏负坐标）。
pub(super) fn popup_pixel_rect(rect: Rect, dpi: DpiScale, offset_px: (i32, i32)) -> PixelRect { PixelRect::from_xywh(offset_px.0 + dpi.dip_to_px(rect.x), offset_px.1 + dpi.dip_to_px(rect.y), dpi.dip_to_px(rect.width).max(1), dpi.dip_to_px(rect.height).max(1)) }

/// 一张置顶菜单弹层：窗口 + 合成表面。
pub(super) struct MenuPopup
{
    pub(super) hwnd: HWND,
    /// 该窗口的 DPI：把鼠标客户区像素换回 DIP 时用（多屏不同缩放时不能用主屏的值）。
    pub(super) dpi: DpiScale,
    host: SurfaceHost,
    frames: super::presentation::SurfaceFrames,
    geometry: HostGeometry,
}

impl MenuPopup
{
    /// 在菜单矩形上创建置顶非激活弹层并画出第一帧。
    pub(super) fn show(rect: Rect, dpi: DpiScale, offset_px: (i32, i32), devices: &Devices, painter: &mut Painter, list: DrawList) -> Result<Self>
    {
        let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }.map(|value| HINSTANCE(value.0))?;
        register_class(instance)?;
        let pixels = popup_pixel_rect(rect, dpi, offset_px);
        let style = WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP;
        let hwnd = unsafe { CreateWindowExW(style, MENU_POPUP_CLASS, w!("菜单"), WS_POPUP, pixels.left, pixels.top, pixels.width(), pixels.height(), None, None, Some(instance), None) }.map_err(|error| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, format!("创建菜单弹层窗口失败：{error}")))?;
        let geometry = HostGeometry::for_work_area(pixels, dpi);
        // 附着失败也要销毁刚建的窗口：半建 HWND 会留一张盖着桌面的空窗。
        let host = match SurfaceHost::attach(hwnd, geometry, &devices.composition)
        {
            Ok(host) => host,
            Err(error) =>
            {
                let _ = unsafe { DestroyWindow(hwnd) };
                return Err(error);
            }
        };
        let mut popup = Self { hwnd, dpi, host, geometry, frames: Default::default() };
        let painted = popup.submit(painter, devices, list);
        if let Err(error) = painted
        {
            popup.close();
            return Err(error);
        }
        // 不激活显示：桌面宿主仍是接收键盘的窗口，菜单只盖在上面。
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            if !IsWindowVisible(hwnd).as_bool()
            {
                popup.close();
                return Err(windows::core::Error::new(windows::Win32::Foundation::E_FAIL, format!("菜单弹层显示后仍不可见（GetLastError={:?}）", unsafe { GetLastError() })));
            }
        }
        Ok(popup)
    }

    /// 重画当前菜单内容（悬停、键盘高亮变化后调用）。
    pub(super) fn submit(&mut self, painter: &mut Painter, devices: &Devices, list: DrawList) -> Result<()>
    {
        let (w, h) = self.geometry.dip_size();
        self.frames.flush_regions(self.geometry, list, Rect::new(0., 0., w, h), |list, region| self.host.submit_regions(self.geometry, painter, devices, list, region)).map(|_| ()).map_err(|failure| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, format!("菜单弹层提交失败：{failure:?}")))
    }

    /// 客户区物理像素 → 菜单局部 DIP（窗口尺寸已经等于菜单尺寸，原点即菜单左上角）。
    pub(super) fn local_dip(&self, lparam: isize) -> (f32, f32) { client_px_dip(lparam, self.dpi) }

    /// 关闭并销毁窗口。
    pub(super) fn close(self)
    {
        // 销毁动作放在 Drop：所有退出路径（点选、点外、失焦、拓扑变化、常驻循环结束）都不会漏窗口。
        drop(self);
    }
}

impl Drop for MenuPopup
{
    fn drop(&mut self) { let _ = unsafe { DestroyWindow(self.hwnd) }; }
}

/// 消息里的客户区像素坐标（低/高 16 位按有符号解析）→ DIP。
pub(super) fn client_px_dip(lparam: isize, dpi: DpiScale) -> (f32, f32)
{
    let x = (lparam & 0xFFFF) as i16 as i32;
    let y = ((lparam >> 16) & 0xFFFF) as i16 as i32;
    (dpi.px_to_dip(x), dpi.px_to_dip(y))
}

#[cfg(test)]
mod tests
{
    use super::*;

    /// 定位：菜单矩形按工作区原点与 DPI 换算成屏幕像素；副屏在主屏左侧时坐标是负数。
    #[test]
    fn popup_rect_uses_work_origin_and_scale()
    {
        let dpi = DpiScale::new(120); // 125%
        let primary = popup_pixel_rect(Rect::new(100.0, 50.0, 232.0, 120.0), dpi, (0, 0));
        assert_eq!((primary.left, primary.top), (125, 63), "1.25 倍换算");
        assert_eq!((primary.width(), primary.height()), (290, 150));
        let left_of_primary = popup_pixel_rect(Rect::new(100.0, 50.0, 232.0, 120.0), DpiScale::new(96), (-1920, -200));
        assert_eq!((left_of_primary.left, left_of_primary.top), (-1820, -150), "负坐标不丢符号");
        assert_eq!((left_of_primary.right, left_of_primary.bottom), (-1588, -30));
    }

    /// 客户区像素 → 菜单局部 DIP：按窗口 DPI 换算，负数坐标（指针已移出窗口）保留符号。
    #[test]
    fn client_px_dip_divides_by_scale_and_keeps_sign()
    {
        let dpi = DpiScale::new(144); // 150%
        assert_eq!(client_px_dip((150) | (42 << 16), dpi), (100.0, 28.0));
        let packed = ((-30i16 as isize) & 0xFFFF) | (((16i16 as isize) & 0xFFFF) << 16);
        assert_eq!(client_px_dip(packed, dpi), (-20.0, 16.0 / 1.5), "负数低位按 i16 解析");
    }

    /// 置顶窗口实测：EXSTYLE 带 TOPMOST、屏幕矩形等于菜单矩形、销毁后句柄失效。
    #[test]
    fn popup_window_is_topmost_at_the_anchor_and_dies_on_close()
    {
        use windows::Win32::UI::WindowsAndMessaging::{GWL_EXSTYLE, GetWindowLongPtrW, GetWindowRect, IsWindow};
        let _apartment = super::super::host::ComApartment::enter().expect("需要 COM 线程");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let style = super::super::menu::MenuStyle::default();
        let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let state = super::super::menu::MenuState::open(vec![super::super::menu::MenuEntry::item("open", "打开")], (400.0, 300.0), &style, work).expect("应能打开");
        let colors = super::super::theme::MenuColors::builtin(true, super::super::input::focus_border_color("#2563EB"));
        let list = state.draw(&style, &colors);
        let rect = state.rect();
        let popup = MenuPopup::show(rect, DpiScale::new(96), (0, 0), &devices, &mut painter, list).expect("弹层应能显示");
        let ex_style = unsafe { GetWindowLongPtrW(popup.hwnd, GWL_EXSTYLE) } as u32;
        assert_eq!(ex_style & WS_EX_TOPMOST.0, WS_EX_TOPMOST.0, "菜单窗口必须置顶（前台窗口不得盖住它）");
        assert_eq!(ex_style & WS_EX_NOACTIVATE.0, WS_EX_NOACTIVATE.0, "不抢焦点");
        assert_eq!(ex_style & WS_EX_TOOLWINDOW.0, WS_EX_TOOLWINDOW.0, "不进任务栏");
        assert!(unsafe { IsWindowVisible(popup.hwnd) }.as_bool(), "显示后必须可见");
        let mut screen = windows::Win32::Foundation::RECT::default();
        unsafe { GetWindowRect(popup.hwnd, &mut screen) }.expect("读窗口矩形");
        assert_eq!((screen.left, screen.top), (400, 300), "窗口左上角就是右键的那一点");
        assert_eq!((screen.right - screen.left, screen.bottom - screen.top), (232, 36), "窗口尺寸等于菜单尺寸（1 行 28 + 内距 4×2）");
        assert!(popup.local_dip((10) | (20 << 16)) == (10.0, 20.0), "客户区像素按窗口 DPI 换 DIP");
        // 鼠标按下前 Windows 先问是否激活：若返回 MA_ACTIVATE，宿主失焦会先销毁菜单。
        let activation = unsafe { SendMessageW(popup.hwnd, WM_MOUSEACTIVATE, Some(WPARAM(popup.hwnd.0 as usize)), Some(LPARAM(((WM_LBUTTONDOWN << 16) | HTCLIENT) as isize))) };
        assert_eq!(activation.0, MA_NOACTIVATE as isize, "必须保留宿主焦点且不吞首击");
        let hwnd = popup.hwnd;
        popup.close();
        assert!(!unsafe { IsWindow(Some(hwnd)) }.as_bool(), "关闭后窗口必须销毁，不能留残影");
    }
}

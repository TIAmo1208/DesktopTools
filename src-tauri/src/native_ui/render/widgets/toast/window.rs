//! 原生消息表面：分层窗口、Direct2D 绘制与指针输入。消息队列与权威状态在 backend。

use super::surface::Surface;
use crate::backend::features::notifications::{Frame, ToastManager};
use std::{cell::RefCell, time::Instant};
use windows::{
    Win32::{
        Foundation::{HWND, LPARAM, LRESULT, POINT, SIZE, WPARAM},
        Graphics::{
            Direct2D::Common::D2D_RECT_F,
            Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTOPRIMARY, MONITORINFO, MonitorFromPoint, ValidateRect},
        },
        UI::{
            HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI},
            WindowsAndMessaging::*,
        },
    },
};

/// 设置变化的异步窗口通知。
pub(crate) const SETTINGS_CHANGED: u32 = WM_APP + 41;

thread_local! {
    // COM 资源只在窗口线程创建和释放。
    static SURFACE: RefCell<Option<Surface>> = const { RefCell::new(None) };
}

/// 当前窗口线程的绘制表面读数，供资源测量与验收读取。
#[cfg(test)]
pub(crate) fn surface_snapshot() -> Option<(i32, i32, f32)>
{
    SURFACE.with(|surface| surface.borrow().as_ref().map(|surface| (surface.size.cx, surface.size.cy, surface.scale)))
}

/// 空队列或隐藏状态下绘图资源必须已释放。
#[cfg(test)]
pub(crate) fn surface_is_empty() -> bool
{
    SURFACE.with(|surface| surface.borrow().is_none())
}

/// 采样逐条动画，提交窗口前释放状态锁。
pub(crate) fn paint(manager: &ToastManager) -> Result<(), String>
{
    let hwnd = manager.hwnd(); // 当前 UI 线程拥有。
    if hwnd.is_invalid()
    {
        return Ok(());
    }
    if crate::backend::platform::windows::refresh_policy::notifications_suppressed()
    {
        if let Ok(mut runtime) = manager.runtime.lock()
        {
            let now = Instant::now(); // 隐藏不延长消息寿命。
            runtime.queue.hover(false, now, false);
            runtime.queue.tick(now, false);
            runtime.frames.clear();
            runtime.hover_id = None;
            runtime.suppressed = true;
        }
        unsafe {
            let _ = KillTimer(Some(hwnd), 1);
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        SURFACE.with(|surface| surface.borrow_mut().take());
        return Ok(());
    }
    if let Ok(mut runtime) = manager.runtime.lock()
    {
        let now = Instant::now(); // 绘制前移除隐藏期间已过期项，避免补弹。
        if runtime.suppressed
        {
            runtime.queue.items.retain(|item| !item.closing && item.expires_at > now);
            runtime.queue.reflow(now, false);
            runtime.suppressed = false;
        }
    }
    if manager.runtime.lock().map_err(|_| "Toast 状态不可用")?.queue.items.is_empty()
    {
        unsafe {
            let _ = KillTimer(Some(hwnd), 1);
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        SURFACE.with(|surface| surface.borrow_mut().take());
        return Ok(());
    } // 空闲主题变化不分配绘图设备或像素存储。
    let monitor = unsafe { MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY) }; // 固定主屏。
    let mut info = MONITORINFO { cbSize: std::mem::size_of::<MONITORINFO>() as u32, ..Default::default() }; // 工作区边界。
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool()
    {
        return Err("读取主显示器工作区失败".into());
    }
    let mut dpi_x = 96; // 横向 DPI。
    let mut dpi_y = 96; // 纵向 DPI。
    unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.map_err(|error| error.to_string())?;
    let scale = dpi_x as f32 / 96.0; // DIP 转物理像素。
    let size = SIZE { cx: (300.0 * scale).ceil() as i32, cy: info.rcWork.bottom - info.rcWork.top }; // 未绘制区 Alpha 为零且鼠标穿透。
    let now = Instant::now(); // 帧时钟。
    let (frames, same_frames, appearance, hover_id, expanded, delay) = {
        let mut runtime = manager.runtime.lock().map_err(|_| "Toast 状态不可用")?; // 不嵌套加锁。
        let appearance = runtime.appearance.clone(); // 绘图快照。
        let animated = appearance.animated; // 本帧是否插值。
        runtime.scale = scale;
        let mut changed = false; // 文字高度变化才重算目标。
        SURFACE.with(|surface| -> Result<(), String> {
            let mut surface = surface.borrow_mut(); // 窗口线程 COM 资源。
            if surface.as_ref().is_none_or(|surface| surface.size != size || surface.scale != scale)
            {
                *surface = Some(Surface::new(size, scale, &appearance).map_err(|error| error.to_string())?);
            }
            let surface = surface.as_mut().expect("表面已创建"); // 缓存绘图设备。
            surface.configure(&appearance).map_err(|error| error.to_string())?;
            for item in &mut runtime.queue.items
            {
                let height = surface.measure(item.id, &item.request.content).map_err(|error| error.to_string())?; // 按消息身份缓存测量。
                if height != item.height
                {
                    item.height = height;
                    changed = true;
                }
            }
            Ok(())
        })?;
        if changed
        {
            runtime.queue.reflow(now, animated);
        }
        let delay = runtime.queue.tick(now, animated); // 自动关闭与有限动画。
        let frames = runtime
            .queue
            .items
            .iter()
            .map(|item| {
                let visual = item.motion.sample(now, item.closing, animated); // 独立透明度。
                let width = 296.0 * visual.scale; // 居中缩小后层。
                let top = size.cy as f32 / scale - 16.0 + visual.top; // 底部预留退出空间。
                Frame {
                    loading_phase: if animated && item.request.loading == Some(true) && visual.alpha * visual.content > 0.0
                    {
                        now.saturating_duration_since(item.created_at).as_secs_f32() * std::f32::consts::TAU
                    }
                    else
                    {
                        0.0
                    },
                    id: item.id,
                    kind: item.request.r#type.clone(),
                    loading: item.request.loading.unwrap_or(false),
                    progress: item.request.progress,
                    rect: D2D_RECT_F { left: (300.0 - width) / 2.0, right: (300.0 + width) / 2.0, top, bottom: top + visual.height * visual.scale },
                    visual,
                    closable: !item.closing && visual.content >= 0.999 && visual.alpha >= 0.999,
                }
            })
            .collect::<Vec<_>>(); // 旧层先绘制。
        let same_frames = runtime.frames == frames;
        if frames.is_empty()
        {
            runtime.frames.clear();
        }
        (frames, same_frames, appearance, runtime.hover_id, runtime.queue.hovered_since.is_some(), delay)
    };
    if frames.is_empty()
    {
        unsafe {
            let _ = KillTimer(Some(hwnd), 1);
            let _ = ShowWindow(hwnd, SW_HIDE);
        }
        SURFACE.with(|surface| surface.borrow_mut().take()); // 空队列无常驻绘图资源。
        return Ok(());
    }
    unsafe { SetWindowPos(hwnd, Some(HWND_TOPMOST), info.rcWork.right - size.cx - (14.0 * scale).round() as i32, info.rcWork.top, size.cx, size.cy, SWP_NOACTIVATE | SWP_NOOWNERZORDER) }.map_err(|error| error.to_string())?;
    // 文字字号/透明度取当前偏好的 UI 参数快照；锁只取一份克隆，绘制期间不再加锁。
    let params = {
        let runtime = manager.runtime.lock().unwrap_or_else(|error| error.into_inner());
        crate::native_ui::render::ui_params::UiParams::load(&runtime.preferences)
    };
    SURFACE.with(|surface| -> Result<(), String> {
        let mut surface = surface.borrow_mut(); // 绘制时不持消息锁。
        let result = surface.as_mut().expect("非空队列表面已准备").flush_with(&frames, same_frames, appearance, hover_id, expanded, |surface| surface.present(hwnd), &params);
        if result.is_err()
        {
            surface.take(); // 下次刷新重建绘图目标，不沿用失败的设备与提交记录。
        }
        result.map_err(|error| error.to_string())
    })?;
    if !same_frames
    {
        manager.runtime.lock().map_err(|_| "Toast 状态不可用")?.frames = frames; // 只对已呈现的几何开放命中。
    }
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
        if let Some(delay) = delay
        {
            SetTimer(Some(hwnd), 1, delay, None);
        }
        else
        {
            let _ = KillTimer(Some(hwnd), 1);
        }
    }
    Ok(())
}

/// 依据最后实际呈现的几何处理关闭和悬停。
pub(crate) fn pointer(manager: &ToastManager, point: Option<POINT>, close: bool)
{
    let mut changed = close; // 点击后刷新离场帧。
    if let Ok(mut runtime) = manager.runtime.lock()
    {
        let hit = point.and_then(|point| runtime.frames.iter().rev().find(|frame| frame.hit_close(point.x as f32 / runtime.scale, point.y as f32 / runtime.scale)).map(|frame| frame.id)); // 当前可见按钮。
        let animated = runtime.appearance.animated; // 动画开关。
        let now = Instant::now(); // 输入时钟。
        if close
        {
            if let Some(id) = hit
            {
                runtime.queue.close(id, now, animated);
            }
        }
        else
        {
            changed = runtime.hover_id != hit || runtime.queue.hovered_since.is_some() != point.is_some();
            runtime.hover_id = hit;
            runtime.queue.hover(point.is_some(), now, animated);
        }
    }
    if changed
    {
        manager.refresh();
    }
}

/// 顶层窗口只处理有限计时、输入与系统广播。
pub(crate) unsafe extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT
{
    unsafe {
        if message == WM_NCCREATE
        {
            let create = &*(lparam.0 as *const CREATESTRUCTW); // 稳定 Arc 地址。
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize);
        }
        let state = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const ToastManager; // HWND 不独立拥有 Arc。
        if state.is_null()
        {
            return DefWindowProcW(hwnd, message, wparam, lparam);
        }
        let manager = &*state; // manager 活到窗口销毁之后。
        match message
        {
            WM_WTSSESSION_CHANGE =>
            {
                crate::backend::platform::windows::refresh_policy::session_changed(wparam.0);
                LRESULT(0)
            }
            WM_PAINT =>
            {
                let _ = ValidateRect(Some(hwnd), None);
                LRESULT(0)
            }
            WM_TIMER =>
            {
                manager.refresh();
                LRESULT(0)
            }
            WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
            WM_SETCURSOR =>
            {
                // 鼠标从桌面格子边缘移入消息时重置光标，不沿用上一个窗口的调节手柄图标。
                let _ = SetCursor(Some(LoadCursorW(None, IDC_ARROW).unwrap_or_default()));
                LRESULT(1)
            }
            WM_MOUSEMOVE =>
            {
                use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
                let mut tracking = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 }; // 仅订阅离开。
                let _ = TrackMouseEvent(&mut tracking);
                pointer(manager, Some(POINT { x: (lparam.0 as u16 as i16) as i32, y: ((lparam.0 >> 16) as u16 as i16) as i32 }), false);
                LRESULT(0)
            }
            windows::Win32::UI::Controls::WM_MOUSELEAVE =>
            {
                pointer(manager, None, false);
                LRESULT(0)
            }
            WM_LBUTTONUP =>
            {
                pointer(manager, Some(POINT { x: (lparam.0 as u16 as i16) as i32, y: ((lparam.0 >> 16) as u16 as i16) as i32 }), true);
                LRESULT(0)
            }
            SETTINGS_CHANGED =>
            {
                manager.refresh();
                LRESULT(0)
            }
            WM_DISPLAYCHANGE | WM_DPICHANGED =>
            {
                crate::backend::platform::windows::refresh_policy::request_sample();
                manager.refresh();
                LRESULT(0)
            }
            WM_NCDESTROY =>
            {
                manager.clear_hwnd();
                SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                let _ = KillTimer(Some(hwnd), 1);
                SURFACE.with(|surface| surface.borrow_mut().take());
                DefWindowProcW(hwnd, message, wparam, lparam)
            }
            _ => DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }
}

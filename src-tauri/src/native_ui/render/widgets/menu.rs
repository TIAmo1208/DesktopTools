//! 桌面层右键菜单的原生弹层（诊断期实现，不接真实桌面）。
//!
//! 结构：一个 `WS_POPUP` 弹层窗口（`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP`），
//! 置顶显示、不抢焦点；表面用 DirectComposition + Direct2D 自绘（圆角 6 DIP、1 DIP 描边、
//! 容器内距 4 DIP、行高 28 DIP、左侧 16 DIP 图标列），配色取偏好里的强调色与前景色。
//!
//! 与 ADR-0040 的关系：ADR-0040 的正式弹层**需要键盘**，因此不设 `WS_EX_NOACTIVATE`；
//! 本诊断按任务要求用非激活窗口，键盘靠定向消息投递到菜单窗口（与 t44/t45 验证过的消息链路同源）。
//! 这条差异写在 `20-原生桌面菜单.md` 里，不当作正式方案。

use std::sync::OnceLock;

use windows::{
    Win32::{
        Foundation::{E_FAIL, ERROR_SUCCESS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::ValidateRect,
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::*,
            WindowsAndMessaging::*,
            Input::KeyboardAndMouse::*,
        },
    },
    core::{w, Error, HSTRING, Result, PCWSTR},
};

use super::{
    draw::{Color, DrawCommand, DrawList, Rect, TextAlign},
    geometry::{DpiScale, HostGeometry, PixelRect},
    host::{ComApartment, Devices, SurfaceHost},
    painter::Painter,
};

#[path = "menu/model.rs"]
mod model;
#[path = "menu/window.rs"]
mod window;
#[path = "../diag/menu_scene.rs"]
mod scenario;
pub use model::{MenuStyle, MenuEntry, MenuRow, MenuLayout, layout, child_layout, MenuEvent, MenuState, menu_contains_screen_point, client_to_screen_point};
pub use window::{live_runtimes, OpenFault, MenuRuntime, MenuWindow, activation_should_close, window_styles};
#[cfg(test)]
use scenario::{menu_entries, count_menu_windows};
pub use scenario::{MenuReport, run_menu};

#[cfg(test)]
#[path = "menu/tests.rs"]
mod tests;

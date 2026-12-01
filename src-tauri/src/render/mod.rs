//! 原生渲染核心：绘制指令、几何换算、Direct2D 绘制与 DirectComposition 宿主。
//!
//! 模块边界：
//! - [`draw`]：所有绘制方共用的最小绘制指令集（不含主题与业务语义）。
//! - [`geometry`]：DIP 与物理像素换算、矩形命中、工作区钳制等纯逻辑（不依赖 Win32 句柄）。
//! - [`painter`]：把指令集落成 Direct2D / DirectWrite 绘制。
//! - [`host`]：每显示器一块透明宿主窗口 + DirectComposition 视觉树 + D2D 表面。
//! - [`input`]：命中测试与焦点的纯逻辑，以及命中/焦点诊断入口。
//!
//! 诊断入口（都不进默认启动路径、跑完自行退出）：
//! `--native-surface-demo`、`--native-surface-workspace`、`--native-surface-content`、
//! `--native-content-overflow-example`、`--native-surface-input`（命中与焦点）、
//! `--native-surface-resident`（常驻原生桌面骨架，默认不自动退出）。

mod content;
pub mod draw;
pub mod geometry;
pub mod host;
pub mod input;
mod live;
pub use live::run_live;
mod resident;
pub use resident::{run_resident, spawn_native_desktop};
pub use preview_window::run_preview;
pub mod island;
mod island_sources;
mod island_messages;
pub(crate) mod island_runtime;
pub(crate) mod island_motion;
pub use island_runtime::{NativeIslandRuntime, spawn_native_island};
pub mod island_content;
pub mod music_tile;
pub mod portal_tile;
mod portal_session;
mod text_metrics;
pub mod thumbs;
pub mod menu;
pub mod painter;
pub use content::run_content;
pub use input::{InputReport, run_input};
/// 菜单动作自检：无窗口、无桌面改动，只在进程内走菜单计划与动作解释。
pub fn run_menu_selftest() -> serde_json::Value { crate::commands::workspace_menu::selftest_report() }

pub use island::run_island;
pub use music_tile::run_music;
pub use portal_session::run_portal;
pub use menu::run_menu;
/// 诊断入口在装配前把偏好里的界面字体交给绘制器：主题只改数据，字体经偏好生效（ADR-0053 阶段 4）。
pub fn preload_ui_font()
{
    if let Ok((_, preferences)) = workspace_scene::read_scene()
    {
        painter::set_preferred_family(&preferences.font_family);
    }
}

mod preview;
mod preview_hover;
mod preview_window;
mod preview_markdown;

mod theme;
mod workspace_scene;
pub use workspace_scene::{run_actions, run_workspace};

pub use draw::{Color, DrawCommand, DrawList, TextAlign};
pub use geometry::{DpiScale, PixelRect, dip_rect_to_pixels};
pub use host::{HostReport, run_demo};

#[cfg(test)]
#[path = "geometry.test.rs"]
mod geometry_tests;

#[cfg(test)]
#[path = "draw.test.rs"]
mod draw_tests;

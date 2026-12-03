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
//! `--native-surface-resident`（常驻原生桌面骨架，默认不自动退出）、
//! `--native-geometry-dump`（原生几何导出，见 [`geometry_dump`]）、
//! `--native-spec-diff`（规格表与几何导出对账，见 [`spec_diff`]）。

mod presentation;

#[path = "scene/draw.rs"]
pub mod draw;
#[path = "scene/geometry.rs"]
pub mod geometry;
#[path = "scene/workspace_scene.rs"]
mod workspace_scene;

#[path = "platform/painter.rs"]
pub mod painter;
#[path = "platform/host.rs"]
pub mod host;
#[path = "platform/input.rs"]
pub mod input;
#[path = "platform/live.rs"]
mod live;
#[path = "platform/resident.rs"]
mod resident;
#[path = "platform/menu_popup.rs"]
mod menu_popup;
#[path = "platform/rename_edit.rs"]
mod rename_edit;
#[path = "platform/island_runtime.rs"]
pub(crate) mod island_runtime;
#[path = "platform/preview_window.rs"]
mod preview_window;

#[path = "tiles/content/mod.rs"]
mod content;
#[path = "tiles/music/mod.rs"]
pub mod music_tile;
#[path = "tiles/portal/mod.rs"]
pub mod portal_tile;
#[path = "tiles/portal/session.rs"]
mod portal_session;

#[path = "diag/geometry_dump.rs"]
pub(crate) mod geometry_dump;
#[path = "layout.rs"]
pub mod layout;
#[path = "motion.rs"]
pub mod motion;
#[path = "spec.rs"]
pub mod spec;
#[path = "diag/spec_diff.rs"]
mod spec_diff;

#[path = "widgets/common/mod.rs"]
pub mod common;
#[path = "widgets/island/mod.rs"]
pub mod island;
#[path = "widgets/island_content.rs"]
pub mod island_content;
#[path = "widgets/island_sources.rs"]
mod island_sources;
#[path = "widgets/island_messages.rs"]
mod island_messages;
#[path = "widgets/island_motion.rs"]
pub(crate) mod island_motion;
#[path = "widgets/menu.rs"]
pub mod menu;
#[path = "widgets/preview.rs"]
mod preview;
#[path = "widgets/preview_hover.rs"]
mod preview_hover;

#[path = "widgets/toast/mod.rs"]
pub(crate) mod toast;
#[path = "widgets/preview_markdown.rs"]
mod preview_markdown;
#[path = "widgets/text_metrics.rs"]
mod text_metrics;
#[path = "widgets/theme.rs"]
mod theme;
#[path = "widgets/thumbs.rs"]
pub mod thumbs;

pub use geometry_dump::{run_geometry_dump, run_ui_fixture};
#[cfg(feature = "ui-workbench")]
pub use geometry_dump::workbench_frame;
pub use spec_diff::run_spec_diff;
pub use live::run_live;
pub use resident::{run_resident, spawn_native_desktop};
pub(crate) use resident::{collect_saved, weather_forecast};
pub use preview_window::run_preview;
pub use island_runtime::{NativeIslandRuntime, spawn_native_island};
pub use content::run_content;
pub use input::{InputReport, run_input};
/// 菜单动作自检：无窗口、无桌面改动，只在进程内走菜单计划与动作解释。
pub fn run_menu_selftest() -> serde_json::Value { crate::backend::commands::workspace_menu::selftest_report() }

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

pub use workspace_scene::{run_actions, run_workspace};

pub use draw::{Color, DrawCommand, DrawList, TextAlign};
pub use geometry::{DpiScale, PixelRect, dip_rect_to_pixels};
pub use host::{HostReport, run_demo};

#[cfg(test)]
#[path = "scene/geometry.test.rs"]
mod geometry_tests;

#[cfg(test)]
#[path = "scene/draw.test.rs"]
mod draw_tests;

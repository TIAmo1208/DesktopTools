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
//! `--native-spec-diff`（规格表与几何导出对账，见 [`spec_diff`]）、
//! `--native-layer-trace-snapshot`（显式轨迹环境变量下的只读层级快照，见 [`layer_trace`]）。

mod focus_bar;
mod presentation;

#[path = "scene/draw.rs"]
pub mod draw;
#[path = "scene/geometry.rs"]
pub mod geometry;
#[path = "typography.rs"]
pub(crate) mod typography;
#[path = "scene/workspace_scene.rs"]
mod workspace_scene;

#[path = "platform/host.rs"]
pub mod host;
#[path = "platform/input.rs"]
pub mod input;
#[path = "platform/island_runtime.rs"]
pub(crate) mod island_runtime;
#[path = "platform/layer_trace.rs"]
mod layer_trace;
#[path = "platform/live.rs"]
mod live;
#[path = "platform/menu_popup.rs"]
mod menu_popup;
#[path = "platform/painter.rs"]
pub mod painter;
#[path = "platform/preview_window.rs"]
mod preview_window;
#[path = "platform/rename_edit.rs"]
mod rename_edit;
#[path = "platform/resident.rs"]
mod resident;

#[path = "tiles/content/mod.rs"]
mod content;
#[path = "headers.rs"]
pub(crate) mod headers;
#[path = "tiles/music/mod.rs"]
pub mod music_tile;
#[path = "tiles/portal/session.rs"]
mod portal_session;
#[path = "tiles/portal/mod.rs"]
pub mod portal_tile;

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
#[path = "widgets/island_messages.rs"]
mod island_messages;
#[path = "widgets/island_motion.rs"]
pub(crate) mod island_motion;
#[path = "widgets/island_sources.rs"]
mod island_sources;
#[path = "widgets/menu.rs"]
pub mod menu;
#[path = "widgets/preview.rs"]
mod preview;
#[path = "widgets/preview_animation.rs"]
mod preview_animation;
#[path = "widgets/preview_hover.rs"]
mod preview_hover;

#[path = "widgets/preview_markdown.rs"]
mod preview_markdown;
#[path = "widgets/text_metrics.rs"]
mod text_metrics;
#[path = "widgets/theme.rs"]
mod theme;
#[path = "widgets/toast/mod.rs"]
pub(crate) mod toast;
/// 开发期调参（`--tuning`）：覆盖、热重载、浮层与补丁导出；release 构建不编译这些代码。
#[cfg(debug_assertions)]
#[path = "tuning.rs"]
pub(crate) mod tuning;
/// UI 参数取值快照：主题 `ui` 段 + 本地覆盖，内置默认由调用处传入。
pub(crate) mod ui_params;
/// release 的空实现：调用点保持无条件，调参 UI 与覆盖层不进入 release 构建。
#[cfg(not(debug_assertions))]
pub(crate) mod tuning
{
    use crate::contracts::settings::ApplicationPreferences;
    use crate::native_ui::render::{draw::DrawList, geometry::HostGeometry};
    use std::collections::BTreeMap;

    /// release 没有调参入口：收到开关只记一条日志并忽略。
    pub(in crate::native_ui::render) fn initialize_from_args()
    {
        if std::env::args_os().skip(1).any(|arg| arg == "--tuning")
        {
            crate::log_info!("调参：release 构建忽略 --tuning");
        }
    }
    /// release 永远未激活。
    pub(in crate::native_ui::render) fn enabled() -> bool { false }
    /// 版本恒为 0，宿主不会因此清缓存。
    pub(in crate::native_ui::render) fn revision() -> u64 { 0 }
    /// 没有本地覆盖层。
    pub(crate) fn overrides() -> BTreeMap<String, f32> { BTreeMap::new() }
    /// 没有浮层。
    pub(in crate::native_ui::render) fn hover(_id: &str, _component_id: Option<&str>, _rect: crate::native_ui::render::draw::Rect, _monitor: &str) {}
    /// 没有浮层。
    pub(in crate::native_ui::render) fn append_overlay(_list: &mut DrawList, _g: HostGeometry, _p: &ApplicationPreferences, _monitor: &str, _params: &crate::native_ui::render::ui_params::UiParams) {}
    /// 没有滚轮调参。
    pub(in crate::native_ui::render) fn wheel(_component: &str, _p: &ApplicationPreferences, _params: &crate::native_ui::render::ui_params::UiParams, _delta: i16, _ctrl: bool, _shift: bool) -> Option<bool> { None }
    /// release 没有键选择。
    pub(in crate::native_ui::render) fn select_index(_params: &crate::native_ui::render::ui_params::UiParams, _component: &str, _slot: usize) -> bool { false }
    /// release 没有键切换。
    pub(in crate::native_ui::render) fn cycle_selected(_params: &crate::native_ui::render::ui_params::UiParams, _component: &str, _forward: bool) -> bool { false }
    /// 没有补丁可复制。
    pub(in crate::native_ui::render) fn copy_patch(_params: &crate::native_ui::render::ui_params::UiParams) -> String { "{\"ui\":{}}".to_string() }
}
#[path = "widgets/thumbs.rs"]
pub mod thumbs;

pub use content::run_content;
#[cfg(feature = "ui-workbench")]
pub use geometry_dump::workbench_frame;
pub use geometry_dump::{run_geometry_dump, run_ui_fixture};
pub use input::{InputReport, run_input};
pub use island_runtime::{NativeIslandRuntime, spawn_native_island};
pub use live::run_live;
pub use preview_window::run_preview;
pub(crate) use resident::request_desktop_item_rename;
pub(crate) use resident::{collect_saved, weather_forecast};
pub use resident::{run_resident, spawn_native_desktop};
pub use spec_diff::run_spec_diff;
/// 菜单动作自检：无窗口、无桌面改动，只在进程内走菜单计划与动作解释。
pub fn run_menu_selftest() -> serde_json::Value { crate::backend::commands::workspace_menu::selftest_report() }

/// 刷新暂停探针：按真实前台反复采样并打印判定，不建窗口、不接管桌面。
///
/// 参数：`--times=` 采样次数（默认 12）、`--interval-ms=` 间隔（默认 500）、
/// `--pause-on-fullscreen=0|1`、`--pause-on-focus=0|1`（默认都按设置默认值 1）。
pub fn run_refresh_policy_probe(args: Vec<String>) -> Result<(), String>
{
    let number = |name: &str, fallback: usize| args.iter().find_map(|arg| arg.strip_prefix(&format!("--{name}=")).and_then(|value| value.parse::<usize>().ok())).unwrap_or(fallback);
    let switch = |name: &str| args.iter().find_map(|arg| arg.strip_prefix(&format!("--{name}=")).map(|value| value != "0")).unwrap_or(true);
    let times = number("times", 12).max(1);
    let interval = std::time::Duration::from_millis(number("interval-ms", 500) as u64);
    let (fullscreen, focus) = (switch("pause-on-fullscreen"), switch("pause-on-focus"));
    for step in 0..times
    {
        let report = crate::backend::platform::windows::refresh_policy::probe_foreground(fullscreen, focus); // 每次都是新的真实采样。
        println!("{}", serde_json::json!({ "step": step, "atMs": crate::backend::infrastructure::tools::time::next_timeline_timestamp(), "report": report }));
        use std::io::Write;
        let _ = std::io::stdout().flush(); // 后台运行时逐行可见。
        if step + 1 < times
        {
            std::thread::sleep(interval);
        }
    }
    Ok(())
}

/// 原生层级只读快照诊断：要求显式设置 `DESKTOP_NATIVE_LAYER_TRACE=<jsonl路径>`，只记录当前前台、桌面根与顶层 Z 序，
/// 不建窗、不发送输入、不改变窗口层级，跑完即退出；用于在真机上安全验证轨迹格式与当前状态。
pub fn run_layer_trace_snapshot() -> Result<(), String> { layer_trace::run_snapshot_diagnostic() }

pub use island::run_island;
pub use menu::run_menu;
pub use music_tile::run_music;
pub use portal_session::run_portal;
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

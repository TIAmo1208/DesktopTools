//! 原生几何导出：`--native-geometry-dump` 把原生绘制路径的每屏每元素几何导成 JSON。
//!
//! 边界：
//! - **不开窗、不接管桌面、不读用户数据**：屏幕、尺寸、状态取自共享清单
//!   `scripts/几何元素清单.json`，内容数据全部由本模块与 [`super::content`] 的自包含夹具造出；
//! - 几何只从**绘制处**读取：绘制代码用 [`DrawList::push_tagged`] / [`DrawList::note_box`] /
//!   [`DrawList::begin_group`] 就地打上清单键，导出侧汇总，不在导出侧复制布局公式；
//! - `rect` 一律是 DIP、原点为格子外框左上角；DPI 只改光栅：同一 `尺寸/主题/状态` 只算一次几何，
//!   `dpi=1` 与 `dpi=1.25` 的 capture 共享同一份元素数组。

use std::path::PathBuf;

use serde_json::Value;

use super::draw::{Color, DrawCommand, DrawList, Rect};
use super::geometry::{DpiScale, HostGeometry, PixelRect};
#[path = "geometry_capture.rs"]
mod geometry_capture;
#[path = "fixture_hits.rs"]
mod fixture_hits;
#[path = "ui_fixture.rs"]
pub(crate) mod ui_fixture;
pub use ui_fixture::run_ui_fixture;
#[cfg(feature = "ui-workbench")]
#[path = "workbench_frame.rs"]
mod workbench;
#[cfg(feature = "ui-workbench")]
pub use workbench::workbench_frame;
use super::music_tile::MusicView;
use crate::contracts::settings::{ApplicationPreferences, ApplicationTheme, DesktopAppearance};
use crate::contracts::{
    ComponentInstanceSnapshot, FenceLayoutMode, FenceSnapshot, FenceSortMode, FolderPortalInstance, TileAppearance, WorkspaceGrid, WorkspaceInteractionSnapshot, WorkspaceRect, WorkspaceSnapshot,
};

/// 共享几何元素清单（与旧 WebView 基准夹具同一份键集合与矩阵）。
const CONTRACT: &str = include_str!("../../../../../scripts/几何元素清单.json");

/// 输出格式标识。
const SCHEMA: &str = "desktop-tools/geometry@1";
/// 几何来源。
const SOURCE: &str = "native";
/// 夹具里唯一的显示器稳定身份（自包含，不对应真实设备）。
const MONITOR: &str = "geometry-dump";
/// 围栏夹具的成员数量：远多于可视高度，用来覆盖「展开态溢出」。
const FENCE_MEMBERS: usize = 30;

/// 清单键的常量集合：绘制代码与导出侧共用同一组字符串，避免两边各写一份字面量。
pub(super) mod keys
{
    /// 格子外框。
    pub const FRAME: &str = "frame";
    /// 标题轨道。
    pub const FRAME_HEADER: &str = "frame.header";
    /// 标题文本。
    pub const FRAME_HEADER_TITLE: &str = "frame.header.title";
    /// 内容视口。
    pub const FRAME_VIEWPORT: &str = "frame.viewport";
    /// 标题工具列（悬停显形的命令组）。
    pub const FRAME_HEADER_COMMANDS: &str = "frame.header.commands";
    /// 标题折叠按钮。
    pub const FRAME_HEADER_COLLAPSE: &str = "frame.header.collapse";
    /// 围栏标题排序按钮（旧 UI 契约未单列，仅用于命中与绘制标注）。
    pub const FRAME_HEADER_SORT: &str = "frame.header.sort";
    /// 围栏标题平铺/列表切换按钮（旧 UI 契约未单列，仅用于命中与绘制标注）。
    pub const FRAME_HEADER_LAYOUT: &str = "frame.header.layout";
    /// 收集箱标题「新建收集项」按钮（旧 UI 契约未单列，仅用于命中与绘制标注）。
    pub const FRAME_HEADER_NEW: &str = "frame.header.new";

    /// 音乐内容盒。
    pub const MUSIC_CONTENT: &str = "music.content";
    /// 封面。
    pub const MUSIC_ARTWORK: &str = "music.artwork";
    /// 信息列。
    pub const MUSIC_METADATA: &str = "music.metadata";
    /// 歌曲名称。
    pub const MUSIC_TITLE: &str = "music.title";
    /// 艺人。
    pub const MUSIC_ARTIST: &str = "music.artist";
    /// 频谱条带。
    pub const MUSIC_SPECTRUM: &str = "music.spectrum";

    /// 门户内容盒。
    pub const PORTAL_CONTENT: &str = "portal.content";
    /// 面包屑导航。
    pub const PORTAL_BREADCRUMB: &str = "portal.breadcrumb";
    /// 项目列表（网格区）。
    pub const PORTAL_ITEMS: &str = "portal.items";
    /// 项目单元。
    pub const PORTAL_ITEM: &str = "portal.item";
    /// 项目图标。
    pub const PORTAL_ITEM_ICON: &str = "portal.item.icon";
    /// 项目名称。
    pub const PORTAL_ITEM_NAME: &str = "portal.item.name";
    /// 空或加载状态。
    pub const PORTAL_STATE: &str = "portal.state";

    /// 天气内容盒。
    pub const WEATHER_SUMMARY: &str = "weather.summary";
    /// 当前天气块。
    pub const WEATHER_CURRENT: &str = "weather.current";
    /// 当前天气图标。
    pub const WEATHER_CURRENT_GLYPH: &str = "weather.current.glyph";
    /// 温度。
    pub const WEATHER_CURRENT_TEMPERATURE: &str = "weather.current.temperature";
    /// 天气描述。
    pub const WEATHER_CURRENT_CONDITION: &str = "weather.current.condition";
    /// 今日温度范围。
    pub const WEATHER_CURRENT_RANGE: &str = "weather.current.range";
    /// 小时预报块。
    pub const WEATHER_HOURLY: &str = "weather.hourly";
    /// 小时预报标题。
    pub const WEATHER_HOURLY_TITLE: &str = "weather.hourly.title";
    /// 小时条的水平滚动轨道和滑块。
    pub const WEATHER_HOURLY_TRACK: &str = "weather.hourly.track";
    pub const WEATHER_HOURLY_THUMB: &str = "weather.hourly.thumb";
    /// 小时格（时间 + 图标 + 温度的并集）。
    pub const WEATHER_HOUR: &str = "weather.hour";
    /// 日预报块。
    pub const WEATHER_DAILY: &str = "weather.daily";
    /// 日预报标题。
    pub const WEATHER_DAILY_TITLE: &str = "weather.daily.title";
    /// 日预报行。
    pub const WEATHER_DAY: &str = "weather.day";

    /// 收集箱内容盒。
    pub const COLLECT_CONTENT: &str = "collect.content";
    /// 收集项列表区。
    pub const COLLECT_LIST: &str = "collect.list";
    /// 收集项。
    pub const COLLECT_ITEM: &str = "collect.item";
    /// 条目标题。
    pub const COLLECT_ITEM_TITLE: &str = "collect.item.title";
    /// 条目摘要。
    pub const COLLECT_ITEM_SUMMARY: &str = "collect.item.summary";
    /// 图片槽。
    pub const COLLECT_ITEM_IMAGE: &str = "collect.item.image";
    /// 投放带。
    pub const COLLECT_DROP_BAND: &str = "collect.drop-band";
    /// 状态栏。
    pub const COLLECT_STATUS: &str = "collect.status";
    /// 空或读取状态。
    pub const COLLECT_EMPTY: &str = "collect.empty";

    /// 围栏成员网格。
    pub const FENCE_ITEMS: &str = "fence.items";
    /// 围栏成员。
    pub const FENCE_ITEM: &str = "fence.item";
    /// 成员的选中描边（仅诊断，不改变几何导出清单）。
    pub const FENCE_ITEM_SELECTION: &str = "fence.item.selection";
    /// 成员图标。
    pub const FENCE_ITEM_IMAGE: &str = "fence.item.image";
    /// 成员名称。
    pub const FENCE_ITEM_NAME: &str = "fence.item.name";
}

/// `--native-geometry-dump` 的参数。
#[derive(Clone, Debug, Default)]
pub struct GeometryDumpOptions
{
    /// 落盘路径（`--out=`）。
    pub out: Option<PathBuf>,
    /// 只导出该屏（`--screen=`）。
    pub screen: Option<String>,
    /// 只导出该状态（`--state=`）。
    pub state: Option<String>,
}

impl GeometryDumpOptions
{
    /// 从命令行参数（不含程序名）解析；认不出的参数忽略，不给诊断入口增加严格性。
    pub fn parse<I: IntoIterator<Item = String>>(args: I) -> Self
    {
        let mut options = Self::default();
        for arg in args
        {
            if let Some(value) = arg.strip_prefix("--out=")
            {
                options.out = Some(PathBuf::from(value));
            }
            else if let Some(value) = arg.strip_prefix("--screen=")
            {
                options.screen = Some(value.to_string());
            }
            else if let Some(value) = arg.strip_prefix("--state=")
            {
                options.state = Some(value.to_string());
            }
        }
        options
    }
}

/// 导出的一次 capture：一屏 × 一尺寸 × 一状态 × 一主题 × 一 DPI。
#[derive(Clone, Debug, serde::Serialize)]
pub struct GeometryCapture
{
    /// 屏幕标识（清单 `矩阵.屏幕` 的键）。
    pub screen: String,
    /// 变化维度。
    pub variant: GeometryVariant,
    /// 该屏格子外框尺寸（折叠态会缩短高度，这里报告实际绘制的格子）。
    pub tile: GeometrySize,
    /// 按清单顺序排列的元素条目。
    pub elements: Vec<GeometryElement>,
}

/// 一次 capture 的变化维度。
#[derive(Clone, Debug, serde::Serialize)]
pub struct GeometryVariant
{
    /// 尺寸标识（清单里的 `标识`）。
    pub size: String,
    /// 格子宽（DIP）。
    pub width: f64,
    /// 格子高（DIP）。
    pub height: f64,
    /// 主题：`dark` / `light`。
    pub theme: String,
    /// DPI 缩放（只改光栅）。
    pub dpi: f64,
    /// 状态标识。
    pub state: String,
}

/// 格子外框尺寸。
#[derive(Clone, Copy, Debug, serde::Serialize)]
pub struct GeometrySize
{
    /// 宽（DIP）。
    pub width: f64,
    /// 高（DIP）。
    pub height: f64,
}

/// 元素矩形（DIP，原点为格子外框左上角）。
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize)]
pub struct GeometryRect
{
    /// 左。
    pub x: f64,
    /// 上。
    pub y: f64,
    /// 宽。
    pub width: f64,
    /// 高。
    pub height: f64,
}

/// 一个元素的导出条目；字段与顺序是共享契约的一部分。
#[derive(Clone, Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GeometryElement
{
    /// 清单键。
    pub key: String,
    /// 同名多项的下标（0 起）；单元素为 0。
    pub index: u32,
    /// 原生当前是否绘制该元素。
    pub present: bool,
    /// 元素矩形；不绘制时为 `null`。
    pub rect: Option<GeometryRect>,
    /// 字号（PX）；只有清单标记为文字的元素才有值。
    pub font_size: Option<f64>,
    /// 字重；只有文字元素才有值。
    pub font_weight: Option<u16>,
    /// 文字色 `#RRGGBBAA`；只有文字元素才有值。
    pub color: Option<String>,
    /// 底色 `#RRGGBBAA`。
    pub background_color: Option<String>,
    /// 圆角（DIP）。
    pub border_radius: Option<f64>,
    /// 不透明度 0–1（原生用半透明颜色承载页面的 `opacity` 语义）；不绘制时为 `null`。
    pub opacity: Option<f64>,
}

impl GeometryElement
{
    /// 不绘制该元素：除键与下标以外全部为空（这是有效结论，不是缺数据）。
    fn absent(key: &str, index: u32) -> Self
    {
        Self { key: key.to_string(), index, present: false, rect: None, font_size: None, font_weight: None, color: None, background_color: None, border_radius: None, opacity: None }
    }

    /// 只有外框的布局盒（容器、单元格、视口）：布局盒本身没有透明度修饰。
    fn layout(key: &str, index: u32, rect: Rect) -> Self { Self { rect: Some(geometry_rect(rect)), present: true, opacity: Some(1.0), ..Self::absent(key, index) } }

    /// 由一条绘制指令推出条目。
    ///
    /// 口径与页面同源：**文字**的可见差异在原生里靠颜色 alpha 表达（页面是 `opacity`），
    /// 所以文字色只报 RGB（`#RRGGBBFF`）、alpha 折进 `opacity`；**填充/描边**的 alpha 是颜色本身
    /// （页面 `background-color` 就带 alpha），留在 `#RRGGBBAA` 里，`opacity` 只记图层透明度。
    /// 只有清单标记了 `文字` 的键才输出字号/字重/文字色，其余（容器、按钮、图标、列表行）恒为 `null`。
    fn painted(key: &str, index: u32, text: bool, command: &DrawCommand, layer_opacity: f32) -> Self
    {
        let mut element = Self { present: true, ..Self::absent(key, index) };
        match command
        {
            DrawCommand::FillRoundRect { rect, radius, color } =>
            {
                element.rect = Some(geometry_rect(*rect));
                element.background_color = Some(hex(*color));
                element.border_radius = Some(round2(*radius));
                element.opacity = Some(round2(layer_opacity));
            }
            DrawCommand::FillLinearGradient { rect, radius, from, .. } =>
            {
                element.rect = Some(geometry_rect(*rect));
                element.background_color = Some(hex(*from));
                element.border_radius = Some(round2(*radius));
                element.opacity = Some(round2(layer_opacity));
            }
            DrawCommand::FillPolygon { points, color } =>
            {
                element.rect = points_rect(points).map(geometry_rect);
                element.background_color = Some(hex(*color));
                element.opacity = Some(round2(layer_opacity));
            }
            DrawCommand::FillPolygonGradient { points, from, .. } =>
            {
                element.rect = points_rect(points).map(geometry_rect);
                element.background_color = Some(hex(*from));
                element.opacity = Some(round2(layer_opacity));
            }
            DrawCommand::StrokePolygon { points, color, .. } =>
            {
                element.rect = points_rect(points).map(geometry_rect);
                element.opacity = Some(round2(layer_opacity));
                if text
                {
                    element.color = Some(hex(*color));
                }
            }
            DrawCommand::StrokeRoundRect { rect, radius, color, .. } =>
            {
                element.rect = Some(geometry_rect(*rect));
                element.border_radius = Some(round2(*radius));
                element.opacity = Some(round2(layer_opacity));
                if text
                {
                    element.color = Some(hex(*color));
                }
            }
            DrawCommand::Text { rect, size, weight, color, .. } | DrawCommand::Caption { rect, size, weight, color, .. } | DrawCommand::CenteredCaption { rect, size, weight, color, .. } | DrawCommand::TabularCaption { rect, size, weight, color, .. } =>
            {
                element.rect = Some(geometry_rect(*rect));
                if text
                {
                    element.font_size = Some(round2(*size));
                    element.font_weight = Some(*weight);
                    element.color = Some(hex_opaque(*color));
                    element.opacity = Some(round2(alpha(*color) * layer_opacity));
                }
                else
                {
                    element.opacity = Some(round2(layer_opacity));
                }
            }
            DrawCommand::Image { rect, .. } | DrawCommand::ImageSlice { rect, .. } =>
            {
                element.rect = Some(geometry_rect(*rect));
                element.opacity = Some(round2(layer_opacity));
            }
            DrawCommand::PushClip { rect } => { element.rect = Some(geometry_rect(*rect)); element.opacity = Some(round2(layer_opacity)); },
            DrawCommand::PopClip | DrawCommand::PushOpacity { .. } | DrawCommand::PopOpacity =>
            {}
        }
        element
    }
}

/// 一次导出的完整结果。
#[derive(Clone, Debug, serde::Serialize)]
pub struct GeometryDump
{
    /// 输出格式标识。
    pub schema: String,
    /// 几何来源。
    pub source: String,
    /// 全部 capture（屏幕 × 尺寸 × 状态 × 主题 × DPI）。
    pub captures: Vec<GeometryCapture>,
}

/// 跑一次导出：解析清单 → 生成全量 capture → 打印并按需落盘。
///
/// `args` 是命令行参数（含 `--native-geometry-dump` 本身，解析时被忽略）。
pub fn run_geometry_dump(args: Vec<String>) -> Result<(), String>
{
    let captures = args.iter().find_map(|arg| arg.strip_prefix("--screenshots=").map(PathBuf::from));
    let options = GeometryDumpOptions::parse(args);
    let dump = build_dump(&options)?;
    if let Some(dir) = captures { geometry_capture::save(&dir, &dump).map_err(|error| format!("原生画面导出失败：{error}"))?; }
    let json = serde_json::to_string_pretty(&dump).map_err(|error| format!("几何导出序列化失败：{error}"))?;
    if let Some(path) = &options.out
    {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent).map_err(|error| format!("几何导出目录创建失败（{}）：{error}", parent.display()))?;
        }
        std::fs::write(path, format!("{json}\n")).map_err(|error| format!("几何导出写入失败（{}）：{error}", path.display()))?;
    }
    println!("{json}");
    Ok(())
}

/// 按清单矩阵生成全部 capture。
fn build_dump(options: &GeometryDumpOptions) -> Result<GeometryDump, String>
{
    // 文本宽度测量走 DirectWrite；工厂在当前线程创建，先进入 COM 单元。
    let _apartment = super::host::ComApartment::enter().map_err(|error| format!("几何导出进入 COM 单元失败：{error}"))?;
    let contract: Value = serde_json::from_str(CONTRACT).map_err(|error| format!("共享几何元素清单解析失败：{error}"))?;
    let screens = contract.get("屏幕").and_then(Value::as_object).ok_or_else(|| "共享清单缺少「屏幕」".to_string())?;
    let matrix = contract.get("矩阵").and_then(Value::as_object).ok_or_else(|| "共享清单缺少「矩阵」".to_string())?;
    let matrix_screens = matrix.get("屏幕").and_then(Value::as_object).ok_or_else(|| "共享清单缺少「矩阵.屏幕」".to_string())?;
    // 屏幕顺序取矩阵的对象键顺序；元素键顺序取「元素」数组顺序（数组保序，是契约的权威顺序）。
    let mut captures = Vec::new();
    for (screen, screen_matrix) in matrix_screens
    {
        if options.screen.as_deref().is_some_and(|only| only != screen)
        {
            continue;
        }
        let specs = screen_specs(screens, screen)?;
        let sizes = screen_sizes(screen_matrix)?;
        let states = screen_states(screen_matrix)?;
        for (size_label, width, height) in &sizes
        {
            for state in &states
            {
                if options.state.as_deref().is_some_and(|only| only != state)
                {
                    continue;
                }
                for theme in ["dark", "light"]
                {
                    // 分别向正式布局传入宿主 DPI；不能复制 100% 的结果来证明 125% 正确。
                    for dpi in [1.0_f64, 1.25]
                    {
                        let elements = geometry_for(screen, state, *width, *height, theme, dpi, &specs)?;
                        captures.push(GeometryCapture {
                            screen: screen.clone(),
                            variant: GeometryVariant { size: size_label.clone(), width: f64::from(*width), height: f64::from(*height), theme: theme.to_string(), dpi, state: state.clone() },
                            // `tile` 报矩阵里的格子尺寸（折叠态只是画得矮，格子本身仍是这个尺寸）。
                            tile: GeometrySize { width: f64::from(*width), height: f64::from(*height) },
                            elements,
                        });
                    }
                }
            }
        }
    }
    Ok(GeometryDump { schema: SCHEMA.to_string(), source: SOURCE.to_string(), captures })
}

/// 清单里一个元素的规格：键、是否文字（决定字号/字重/文字色是否输出）、是否多项（决定 index 数量）。
#[derive(Clone, Debug)]
struct ElementSpec
{
    key: String,
    text: bool,
    multi: bool,
}

/// 一屏的元素规格序列（契约顺序）。
fn screen_specs(screens: &serde_json::Map<String, Value>, screen: &str) -> Result<Vec<ElementSpec>, String>
{
    let elements = screens.get(screen).and_then(|value| value.get("元素")).and_then(Value::as_array).ok_or_else(|| format!("共享清单缺少屏幕「{screen}」的元素列表"))?;
    elements
        .iter()
        .map(|element| {
            let key = element.get("键").and_then(Value::as_str).ok_or_else(|| format!("共享清单「{screen}」有元素缺少「键」"))?;
            let flag = |name: &str| element.get(name).and_then(Value::as_bool).unwrap_or(false);
            Ok(ElementSpec { key: key.to_string(), text: flag("文字"), multi: flag("多个") })
        })
        .collect()
}

/// 一屏的尺寸矩阵（标识、宽、高）。
fn screen_sizes(matrix: &Value) -> Result<Vec<(String, u32, u32)>, String>
{
    let sizes = matrix.get("尺寸").and_then(Value::as_array).ok_or_else(|| "共享清单矩阵缺少「尺寸」".to_string())?;
    sizes
        .iter()
        .map(|size| {
            let label = size.get("标识").and_then(Value::as_str).ok_or_else(|| "共享清单尺寸缺少「标识」".to_string())?;
            let width = size.get("宽").and_then(Value::as_u64).ok_or_else(|| "共享清单尺寸缺少「宽」".to_string())? as u32;
            let height = size.get("高").and_then(Value::as_u64).ok_or_else(|| "共享清单尺寸缺少「高」".to_string())? as u32;
            Ok((label.to_string(), width, height))
        })
        .collect()
}

/// 一屏的状态矩阵（标识）。
fn screen_states(matrix: &Value) -> Result<Vec<String>, String>
{
    let states = matrix.get("状态").and_then(Value::as_array).ok_or_else(|| "共享清单矩阵缺少「状态」".to_string())?;
    states.iter().map(|state| state.get("标识").and_then(Value::as_str).map(str::to_string).ok_or_else(|| "共享清单状态缺少「标识」".to_string())).collect()
}

/// 算一屏一状态一主题的几何：返回按清单顺序的元素。
fn geometry_for(screen: &str, state: &str, width: u32, height: u32, theme: &str, dpi: f64, specs: &[ElementSpec]) -> Result<Vec<GeometryElement>, String>
{
    let preferences = fixture_preferences(theme);
    // DIP 布局与 DPI 无关：工作区按同一份 DIP 尺寸换算成像素，钳制结果因此完全一致。
    let geometry = host_geometry(dpi);
    let (list, _tile) = draw_screen(screen, state, width, height, &preferences, geometry)?;
    Ok(elements_for(&list, specs))
}

/// 按屏幕走对应的原生绘制路径，返回（该屏完整绘制列表，格子矩形）。
fn draw_screen(screen: &str, state: &str, width: u32, height: u32, preferences: &ApplicationPreferences, geometry: HostGeometry) -> Result<(DrawList, Rect), String>
{
    let bounds = WorkspaceRect { left: 0.0, top: 0.0, width: f64::from(width), height: f64::from(height) };
    match screen
    {
        "music" => draw_scene(screen, state, bounds, preferences, geometry),
        "portal" => draw_scene(screen, state, bounds, preferences, geometry),
        // 天气、收集箱、围栏都走真实工作区场景：外壳、内容与成员网格由 scene_blocks 产出。
        "weather" | "collect-box" | "fence" => draw_scene(screen, state, bounds, preferences, geometry),
        other => Err(format!("共享清单里出现未知屏幕「{other}」")),
    }
}

/// 单帧夹具额外注入正式选择集合；几何导出的历史矩阵仍走原有 draw_screen。
fn draw_fixture_screen(screen: &str, state: &str, width: u32, height: u32, preferences: &ApplicationPreferences, geometry: HostGeometry) -> Result<(DrawList, Vec<fixture_hits::HitTarget>), String>
{
    let bounds = WorkspaceRect { left: 0., top: 0., width: width.into(), height: height.into() };
    let snapshot = fixture_snapshot(screen, state, bounds);
    let (content, titles) = fixture_content(screen, state)?;
    let block = super::workspace_scene::scene_blocks(&snapshot, preferences, MONITOR, geometry, content.as_ref(), titles.as_ref(), None, None, None, &crate::native_ui::render::ui_params::UiParams::load(preferences)).pop().ok_or("正式夹具没有产生绘制块")?;
    let hits = fixture_hits::targets(screen, &block, content.as_ref(), preferences, &snapshot, geometry);
    let list = if (screen, state) == ("fence", "选中") { draw_selected_fixture(&snapshot, preferences, geometry) } else { block.list };
    Ok((list, hits))
}

/// 快照有且仅有夹具围栏；正式选中路径同时服务 JSON 和可调预览。
fn draw_selected_fixture(snapshot: &WorkspaceSnapshot, preferences: &ApplicationPreferences, geometry: HostGeometry) -> DrawList
{
    let selected = &snapshot.fences[0].members[..2]; // 契约指定前两个成员。
    super::workspace_scene::draw_with_focus_content_thumbs_plugins_selected(snapshot, preferences, MONITOR, geometry, None, None, None, None, selected, None, &mut Default::default(), std::time::Instant::now())
}

/// 天气格 / 收集箱 / 围栏 / 门户：真实工作区场景（自包含快照 + 内容夹具）。
fn draw_scene(screen: &str, state: &str, bounds: WorkspaceRect, preferences: &ApplicationPreferences, geometry: HostGeometry) -> Result<(DrawList, Rect), String>
{
    let snapshot = fixture_snapshot(screen, state, bounds);
    let (content, titles) = fixture_content(screen, state)?;
    let blocks = super::workspace_scene::scene_blocks(&snapshot, preferences, MONITOR, geometry, content.as_ref(), titles.as_ref(), None, None, None, &crate::native_ui::render::ui_params::UiParams::load(preferences));
    let mut list = DrawList::new();
    let mut tile = Rect::new(0.0, 0.0, bounds.width as f32, bounds.height as f32);
    for block in &blocks
    {
        list.append(&block.list);
        tile = block.rect;
    }
    Ok((list, tile))
}

/// 单一合成内容来源；预览和几何导出不各造一套媒体会话。
fn fixture_content(screen: &str, state: &str) -> Result<(Option<super::content::Content>, Option<crate::native_ui::render::headers::HeaderCommands>), String>
{
    if screen == "fence"
    {
        // 悬停态的语义是「工具列可见」：把独立于内容的外壳 HeaderCommands 推进到稳定悬停，
        // 不伪造指针坐标，也不改变选中集合。
        let content = super::content::Content::default();
        let titles = if state == "悬停"
        {
            let titles = crate::native_ui::render::headers::HeaderCommands::default();
            titles.pin_hover(0, instance_id("fence"));
            Some(titles)
        }
        else
        {
            None
        };
        return Ok((Some(content), titles));
    }
    let mut content = super::content::geometry_content(screen, state, instance_id(screen))?;
    if screen == "music" { content.music = music_view(state); }
    Ok((Some(content), None))
}

/// 组件实例标识（夹具内部固定值）。
fn instance_id(screen: &str) -> &'static str
{
    match screen
    {
        "music" => "geometry-music",
        "weather" => "geometry-weather",
        "collect-box" => "geometry-collect",
        "portal" => "geometry-portal",
        _ => "geometry-fence",
    }
}

/// 工作区快照夹具：一屏只有它自己的那个块（围栏 / 组件 / 门户），不读任何用户数据。
fn fixture_snapshot(screen: &str, state: &str, bounds: WorkspaceRect) -> WorkspaceSnapshot
{
    let mut snapshot = WorkspaceSnapshot {
        tile_appearances: std::collections::BTreeMap::new(),
        schema_version: 1,
        revision: 1,
        grid: WorkspaceGrid::default(),
        monitor_grids: Vec::new(),
        monitor_identities: std::collections::BTreeMap::new(),
        fences: Vec::new(),
        unclassified_items: Vec::new(),
        components: Vec::new(),
        folder_portals: Vec::new(),
        interaction: WorkspaceInteractionSnapshot::default(),
    };
    match screen
    {
        "portal" =>
        {
            snapshot.folder_portals.push(FolderPortalInstance { id: instance_id("portal").to_string(), root_path: "C:\\资料".to_string(), monitor_id: MONITOR.to_string(), bounds, z_index: 0, appearance: TileAppearance::default() });
        }
        "fence" =>
        {
            snapshot.fences.push(FenceSnapshot {
                id: "geometry-fence".to_string(),
                title: "围栏".to_string(),
                monitor_id: MONITOR.to_string(),
                projection_monitor_id: None,
                projection_bounds: None,
                bounds,
                members: (1..=FENCE_MEMBERS).map(|index| format!("成员 {index:02}")).collect(),
                layout_mode: FenceLayoutMode::Tile,
                sort_mode: FenceSortMode::None,
                scroll_top: 0.0,
                collapsed: state == "折叠",
                auto_expand: false,
                last_expanded_height: f64::from(bounds.height),
                z_index: 0,
            });
        }
        _ =>
        {
            let component = match screen
            {
                "music" => "official.music-control",
                "weather" => "official.weather",
                _ => "official.collect-box",
            };
            snapshot.components.push(ComponentInstanceSnapshot { instance_id: instance_id(screen).to_string(), component_id: component.to_string(), monitor_id: MONITOR.to_string(), projection_monitor_id: None, projection_bounds: None, bounds, state_version: 1, state: Value::Null });
            if state == "折叠"
            {
                snapshot.tile_appearances.insert(format!("component:{}", instance_id(screen)), TileAppearance { collapsed: true, ..Default::default() });
            }
        }
    }
    snapshot
}

/// 夹具组件名 → 参数作用域：契约检查按同一份默认值核对标题字号。
pub(super) fn fixture_scope(component: &str) -> &str
{
    match component
    {
        "weather" => "official.weather",
        "collect-box" => "official.collect-box",
        "music" => "official.music-control",
        "portal" => "portal",
        _ => "fence",
    }
}

/// 夹具偏好：只改本任务需要的开关，其余取应用默认值；不指向任何主题插件目录（不读盘）。
fn fixture_preferences(theme: &str) -> ApplicationPreferences
{    let dark = theme == "dark";
    let mut preferences = ApplicationPreferences::default();
    preferences.desktop_appearance = DesktopAppearance { theme: if dark { ApplicationTheme::Dark } else { ApplicationTheme::Light }, accent_color: "#2563eb".to_string(), use_windows_accent_color: false };
    preferences.plugin_directory = String::new();
    preferences.theme_plugin_id = None;
    preferences.weather_enabled = true;
    preferences.music_enabled = true;
    preferences.collect_enabled = true;
    preferences.folder_portal_enabled = true;
    // 清单的音乐状态含「频谱有数据 / 基线」，夹具按频谱开启取几何。
    preferences.music_spectrum_enabled = true;
    preferences
}

/// 自包含的工作区几何：同一份 DIP 尺寸在不同 DPI 下钳制结果完全一致。
fn host_geometry(scale: f64) -> HostGeometry
{
    let dpi = DpiScale::from_scale(scale);
    let to_pixels = |dip: f32| dpi.dip_to_px(dip);
    HostGeometry::for_work_area(PixelRect::new(0, 0, to_pixels(1920.0), to_pixels(1080.0)), dpi)
}

/// 音乐夹具视图（清单的三个状态）。
fn music_view(state: &str) -> MusicView
{
    if state == "无会话" { return MusicView::default(); }
    // 与冻结的旧 UI 输入相同：有会话与能力位，但没有封面、时间轴、歌词或音频样本。
    MusicView { has_session: true, title: "晴天".into(), artist: "周杰伦".into(), source: "Fixture 播放器".into(), playback: if state == "暂停" { "paused" } else { "playing" }.into(), enabled: [true; 3], ..Default::default() }
}

/// 门户夹具视图占位已移除：门户走真实场景，四种状态的内容夹具在 `content::geometry_content`。
/// 同名多项的上限：与旧 UI 夹具同口径（每个多项键最多 8 条），避免两侧条目数不一致。
const MULTI_LIMIT: usize = 8;

/// 画面上命中的一条实例：要么是一条带标签的指令，要么是一个布局盒。
enum Instance
{
    /// 绘制指令（附所在透明度图层的累积不透明度）。
    Painted(Box<DrawCommand>, f32),
    /// 布局盒。
    Box(Rect, f32),
}

/// 按清单顺序把一屏的绘制列表折成元素条目。
fn elements_for(list: &DrawList, specs: &[ElementSpec]) -> Vec<GeometryElement>
{
    let mut elements = Vec::new();
    for spec in specs
    {
        let instances = instances_of(list, &spec.key);
        if instances.is_empty()
        {
            elements.push(GeometryElement::absent(&spec.key, 0));
            continue;
        }
        // 单元素只取第一条；多项按绘制顺序最多 8 条，下标从 0 起。
        let limit = if spec.multi { instances.len().min(MULTI_LIMIT) } else { 1 };
        for (index, instance) in instances.into_iter().take(limit).enumerate()
        {
            let index = index as u32;
            elements.push(match instance
            {
                Instance::Painted(command, layer) => {
                    let mut element = GeometryElement::painted(&spec.key, index, spec.text, command.as_ref(), layer);
                    if spec.text && matches!(command.as_ref(), DrawCommand::PushClip { .. }) && let Some((size, weight, color)) = list.text_style(&spec.key) {
                        element.font_size = Some(round2(size)); element.font_weight = Some(weight); element.color = Some(hex(color));
                    }
                    // 描边路径是边框中线；显式记录了控件布局盒时，由外框而非中线描述点击表面。
                    if matches!(command.as_ref(), DrawCommand::StrokeRoundRect { .. })
                        && let Some((_, outer, radius)) = list.boxes().iter().filter(|(key, _, _)| key == &spec.key).nth(index as usize)
                    {
                        element.rect = Some(geometry_rect(*outer));
                        element.border_radius = Some(round2(*radius));
                    }
                    element
                },
                Instance::Box(rect, radius) => GeometryElement { border_radius: Some(round2(radius)), ..GeometryElement::layout(&spec.key, index, rect) },
            });
        }
    }
    elements
}

/// 某个键在绘制列表里的全部实例（绘制顺序）：优先用带标签的指令，没有标签才用布局盒。
fn instances_of(list: &DrawList, key: &str) -> Vec<Instance>
{
    let mut layer = Vec::new();
    let mut painted = Vec::new();
    for (index, command) in list.commands().iter().enumerate()
    {
        match command
        {
            DrawCommand::PushOpacity { opacity } =>
            {
                // 子文字轨道的真实墨色仍由画笔合成；外层文字盒只报告自己的透明度。
                layer.push(if list.tag_at(index) == Some(DrawList::CHILD_OPACITY) { 1. } else { *opacity });
                continue;
            }
            DrawCommand::PopOpacity =>
            {
                layer.pop();
                continue;
            }
            _ =>
            {}
        }
        if list.tag_at(index) == Some(key)
        {
            painted.push(Instance::Painted(Box::new(command.clone()), layer.iter().product()));
        }
    }
    if !painted.is_empty()
    {
        return painted;
    }
    list.boxes().iter().filter(|(box_key, _, _)| box_key == key).map(|(_, rect, radius)| Instance::Box(*rect, *radius)).collect()
}

/// DIP 矩形 → 导出矩形（保留两位小数，避免浮点尾巴进 JSON）。
fn geometry_rect(rect: Rect) -> GeometryRect { GeometryRect { x: round2(rect.x), y: round2(rect.y), width: round2(rect.width), height: round2(rect.height) } }

/// 多边形包围盒。
fn points_rect(points: &[(f32, f32)]) -> Option<Rect>
{
    let mut iter = points.iter();
    let (mut left, mut top, mut right, mut bottom) = match iter.next()
    {
        Some((x, y)) => (*x, *y, *x, *y),
        None => return None,
    };
    for (x, y) in iter
    {
        left = left.min(*x);
        top = top.min(*y);
        right = right.max(*x);
        bottom = bottom.max(*y);
    }
    Some(Rect::new(left, top, right - left, bottom - top))
}

/// 颜色 → `#RRGGBBAA`。
fn hex(color: Color) -> String { format!("#{:08x}", color.0) }

/// 颜色 → `#RRGGBBFF`：只保留 RGB，alpha 由 `opacity` 承载（文字口径）。
fn hex_opaque(color: Color) -> String { format!("#{:08x}", (color.0 & 0xFFFF_FF00) | 0xFF) }

/// 颜色的 alpha 分量（0–1）。
fn alpha(color: Color) -> f32 { (color.0 & 0xFF) as f32 / 255.0 }

/// 保留两位小数。
fn round2(value: f32) -> f64 { (f64::from(value) * 100.0).round() / 100.0 }

#[cfg(test)]
#[path = "geometry_dump.test.rs"]
mod tests;

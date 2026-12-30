//! 诊断专用的只读布局投影。只恢复并复制现有快照，不执行布局事务、目录迁移或插件内容。
use super::{
    draw::{Color, DrawCommand, DrawList, ImageRef, Rect, TextAlign, fit_center},
    geometry::HostGeometry,
    host::{DemoReport, run_scene},
    thumbs::Thumbs,
};
use crate::native_ui::render::typography::{Role, Typography};
use crate::native_ui::render_tree::tile::PluginTiles;
use crate::{
    contracts::{
        FenceLayoutMode, FenceSortMode, TileAppearance, TileTitleMode, WorkspaceRect, WorkspaceSnapshot,
        settings::ApplicationPreferences,
    },
    backend::infrastructure::persistence::load_json,
    backend::features::workspace::WorkspaceState,
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use windows::{
    Win32::Foundation::E_FAIL,
    core::{Error, Result},
};

const HEADER: f32 = 28.;
/// 卡片圆角可调上限（DIP）：外壳绘制、焦点描边与投影共用一个范围。
const CARD_RADIUS_MAX: f32 = 32.;
/// 卡片投影垂直偏移可调范围（DIP）。
const SHADOW_OFFSET_LIMIT: f32 = 64.;

/// 卡片圆角默认值：天气格调参定为 3 DIP，其它格子沿用外观设置的圆角（全局键 `official.card.radius` 可统一覆盖）。
pub(in crate::native_ui::render) fn card_radius_base(scope: &str, p: &ApplicationPreferences) -> f32
{
    if scope == "official.weather" { 3. } else { p.corner_radius.min(8) as f32 }
}

/// 卡片标题字号默认值：按 Typography 角色默认差值解析（围栏/普通卡片 Δ0，天气/收集箱 Δ−3）。
/// 显式 `fontOffset` 由 [`title_size_typography`] 解析；这里只给未迁移的组件/天气/几何检查沿用旧调用处。
pub(in crate::native_ui::render) fn title_size_base(scope: &str, p: &ApplicationPreferences) -> f32
{
    let typography = Typography::from_preferences(p);
    if matches!(scope, "official.weather" | "official.collect-box") { typography.size(Role::ReducedCardTitle) } else if scope == "fence" { typography.size(Role::FenceTitle) } else { typography.size(Role::CardTitle) }
}

/// 卡片标题 Typography 接入入口：组件键 `title.fontOffset` 优先、缺失回退 `official.title.fontOffset`，
/// 返回角色最终字号；显式覆盖只取代默认 Δ，不叠加。
pub(in crate::native_ui::render) fn title_size_typography(scope: &str, role: crate::native_ui::render::typography::Role, p: &ApplicationPreferences, params: &crate::native_ui::render::ui_params::UiParams) -> f32
{
    let typography = Typography::from_preferences(p);
    typography.size_at_offset(role, params.font_offset_scoped(scope, "title.fontOffset", role))
}
/// 平铺图像外框（规范：「未归类桌面项目和围栏平铺使用 48×48px 图像外框」）。
const ITEM_TILE_ICON: f32 = 48.;
/// 围栏列表图像外框（规范：「围栏列表使用 36×36px」）。
const ITEM_LIST_ICON: f32 = 36.;
/// 名称最多行数（规范：最多两行）。
const ITEM_NAME_LINES: u16 = 2;
/// 图标与名称的间距（自定：规范未规定，取 4 DIP）。
const ITEM_NAME_GAP: f32 = 4.;
/// 平铺图像的顶部留白（自定：规范未规定，取 2 DIP）。
const ITEM_ICON_TOP: f32 = 9.; // 页面的 8px 上内边距 + 1px 边框：图像从格子顶算起的位置。
/// 列表模式下图标左侧留白（自定：规范未规定，取 4 DIP）。
const ITEM_LIST_PAD: f32 = 4.;
/// 列表模式下图标与名称间距（自定：规范未规定，取 8 DIP，与门户图标名称间距一致）。
const ITEM_LIST_GAP: f32 = 8.;
/// 占位圆角（自定：与门户缩略图一致的 4 DIP）。
const ITEM_RADIUS: f32 = 4.;

/// 名称行盒基线：12px 基线校准为 14.5 DIP，两整行恰好等于旧名称区 29 DIP（13 基线绘制盒/裁切逐像素不变）；
/// 字号变化按实测比例伸缩。
const ITEM_NAME_BASELINE_LINE: f32 = 14.5;

/// 围栏标题基线行盒与轨道：13px → 19 DIP 行盒、28 DIP 轨道；差值即基线内距 9 DIP。
pub(in crate::native_ui::render) const FENCE_TITLE_MIN_TRACK: f32 = 28.;
const FENCE_TITLE_BASELINE_LINE: f32 = 19.;
const FENCE_TITLE_TRACK_PAD: f32 = FENCE_TITLE_MIN_TRACK - FENCE_TITLE_BASELINE_LINE;

/// 单行真实行盒：用 TextMeasure 量角色字号下的行高，并按 13px 基线常量校准，保证 13 基线逐像素不变。
fn calibrated_line_height(size: f32, baseline_size: f32, baseline_height: f32) -> f32
{
    let sample = "字";
    let generation = crate::native_ui::render::text_metrics::current_generation();
    let measure = |at: f32| {
        crate::native_ui::render::text_metrics::measure_style_height(sample, &crate::native_ui::render::typography::TextStyle::caption(at, 400), 100., generation)
            .ok()
            .filter(|height| *height > 0.)
    };
    let height = match (measure(size), measure(baseline_size))
    {
        (Some(current), Some(baseline)) => current * (baseline_height / baseline),
        _ => baseline_height * size.max(0.) / baseline_size,
    };
    (height * 100.).round() / 100.
}

/// 名称角色排版快照：最终字号（成员名/未归类项默认标准−1）与实测校准行盒。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::native_ui::render) struct ItemNameFace
{
    pub size: f32,
    pub line: f32,
}

impl ItemNameFace
{
    /// 按角色最终字号解析；没有显式覆盖键，默认差值统一来自 `Typography` 角色表。
    pub(in crate::native_ui::render) fn resolve(p: &ApplicationPreferences, role: Role) -> Self
    {
        let size = Typography::from_preferences(p).size(role);
        Self { size, line: calibrated_line_height(size, role.baseline(), ITEM_NAME_BASELINE_LINE) }
    }
}

/// 围栏标题角色排版快照：最终字号（`fence.title.fontOffset` 回退 `official.title.fontOffset`）、
/// 单行行盒与标题轨道；轨道 = `max(28, 行盒 + 基线内距 9)`，13 基线仍 19/28。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::native_ui::render) struct FenceTitleFace
{
    pub size: f32,
    pub line: f32,
    pub track: f32,
}

impl FenceTitleFace
{
    pub(in crate::native_ui::render) fn resolve(p: &ApplicationPreferences, params: &crate::native_ui::render::ui_params::UiParams) -> Self
    {
        let size = title_size_typography("fence", Role::FenceTitle, p, params);
        let line = calibrated_line_height(size, Role::FenceTitle.baseline(), FENCE_TITLE_BASELINE_LINE);
        let track = (line + FENCE_TITLE_TRACK_PAD).max(FENCE_TITLE_MIN_TRACK);
        Self { size, line, track }
    }

    /// 围栏收起态高度：13 基线 32（轨道 28 + 外壳内距 4）。
    pub(in crate::native_ui::render) fn closed_height(&self) -> f32 { self.track + 4. }
}

/// 图标外框：与名称盒共用同一份布局输入（平铺在上、列表在左）。
fn item_icon_rect(cell: Rect, list_mode: bool) -> Rect
{
    if list_mode
    {
        Rect::new(cell.x + ITEM_LIST_PAD, cell.y + (cell.height - ITEM_LIST_ICON).max(0.) / 2., ITEM_LIST_ICON, ITEM_LIST_ICON.min(cell.height))
    }
    else
    {
        Rect::new(cell.x + (cell.width - ITEM_TILE_ICON).max(0.) / 2., cell.y + ITEM_ICON_TOP, ITEM_TILE_ICON.min(cell.width), ITEM_TILE_ICON)
    }
}

/// 名称盒与可用行数（绘制、内联编辑窗与测试共用）：只取格子在图标之后剩余的高度，
/// 不把格子撑大；最多两行，行数按行盒整行取整，剩余容不下的整行省略。
pub(in crate::native_ui::render) fn item_name_layout(cell: Rect, list_mode: bool, face: &ItemNameFace) -> (Rect, u16)
{
    let icon = item_icon_rect(cell, list_mode);
    let (rect, available) = if list_mode
    {
        let width = (cell.right() - icon.right() - ITEM_LIST_GAP).max(0.);
        (Rect::new(icon.right() + ITEM_LIST_GAP, cell.y, width, 0.), cell.height.max(0.))
    }
    else
    {
        let top = icon.bottom() + ITEM_NAME_GAP;
        (Rect::new(cell.x + 4., top, (cell.width - 8.).max(0.), 0.), (cell.bottom() - top).max(0.))
    };
    let fit = if face.line > 0. { ((available + 0.001) / face.line).floor() as u16 } else { 0 };
    let lines = fit.clamp(1, ITEM_NAME_LINES);
    let height = (face.line * f32::from(lines)).min(available);
    (Rect::new(rect.x, rect.y, rect.width, height), lines)
}

/// 桌面项目名称文本盒（工作区局部 DIP）：内联重命名编辑窗与绘制共用同一份几何。
pub(in crate::native_ui::render) fn item_name_rect(cell: Rect, list_mode: bool, face: &ItemNameFace) -> Rect
{
    item_name_layout(cell, list_mode, face).0
}

/// 围栏标题行盒：绘制与重命名共用同一份字号与实测行盒。
pub(in crate::native_ui::render) fn fence_title_line(face: &FenceTitleFace, track: f32) -> f32
{
    face.line.min(track.max(0.))
}

fn fail(e: impl std::fmt::Display) -> Error { Error::new(E_FAIL, e.to_string()) }
/// 名称文本：引用路径末段。
///
/// 自定回退：系统显示名要一次完整的 Shell 枚举，本阶段只读路径，取不到时用引用原文。
fn item_label(reference: &str) -> String
{
    Path::new(reference).file_name().and_then(|name| name.to_str()).map(str::to_string).unwrap_or_else(|| reference.trim_start_matches(r"\\?\").to_string())
}

/// 一个桌面项目的图标/缩略图 + 名称：平铺图在上、名称在下；列表图在左、名称在右。
///
/// 取图不阻塞：命中缓存画真实图像（等比完整显示，不拉伸），未就绪或没有缩略图时先画通用占位，
/// 结果落定后由宿主重绘。`shadow` 只给壁纸上的未归类项目用（规范要求文字阴影保证可读性）。
pub(super) fn draw_item(list: &mut DrawList, reference: &str, cell: Rect, list_mode: bool, text: Color, shadow: bool, thumbs: Option<&Thumbs>, face: &ItemNameFace)
{
    draw_item_keyed(list, reference, cell, list_mode, text, shadow, thumbs, None, face);
}

/// 同 [`draw_item`]，但把图标框与名称文字标上清单键（围栏成员用；键只进诊断注解，不影响绘制）。
pub(super) fn draw_item_keyed(list: &mut DrawList, reference: &str, cell: Rect, list_mode: bool, text: Color, shadow: bool, thumbs: Option<&Thumbs>, keys: Option<(&str, &str)>, face: &ItemNameFace)
{
    let icon = item_icon_rect(cell, list_mode);
    // 图标外框：有缩略图画拟合矩形，没有就画占位方块——两种情况都是同一个元素框。
    if let Some((image_key, _)) = keys
    {
        list.note_box(image_key, icon);
    }
    match thumbs.and_then(|thumbs| thumbs.image(reference))
    {
        Some(image) =>
        {
            let target = fit_center((image.width.max(0) as u32, image.height.max(0) as u32), icon);
            if target.width > 0.0 && target.height > 0.0
            {
                list.push(DrawCommand::Image { rect: target, image: ImageRef::new(image) });
            }
        }
        None =>
        {
            list.push(DrawCommand::FillRoundRect { rect: icon, radius: ITEM_RADIUS, color: text.with_alpha(0.10) });
            list.push(DrawCommand::StrokeRoundRect { rect: Rect::new(icon.x + 0.5, icon.y + 0.5, (icon.width - 1.).max(0.), (icon.height - 1.).max(0.)), radius: ITEM_RADIUS, width: 1., color: text.with_alpha(0.28) });
        }
    }
    let name = thumbs.and_then(|thumbs| thumbs.label(reference)).map(str::to_string).unwrap_or_else(|| item_label(reference));
    let (name_rect, name_lines) = item_name_layout(cell, list_mode, face);
    if name_rect.width <= 0.0 || name_rect.height <= 0.0
    {
        return;
    }
    let align = if list_mode { TextAlign::Start } else { TextAlign::Center };
    if shadow
    {
        list.push(DrawCommand::Text { rect: Rect::new(name_rect.x + 0.5, name_rect.y + 1., name_rect.width, name_rect.height), text: name.clone(), size: face.size, weight: 400, color: Color::rgba(0x00, 0x00, 0x00, 0x99), align, max_lines: name_lines });
    }
    // 名称文字：围栏成员带清单键，未归类桌面项不带。
    let name_command = DrawCommand::Text { rect: name_rect, text: name, size: face.size, weight: 400, color: text, align, max_lines: name_lines };
    match keys
    {
        Some((_, name_key)) => list.push_tagged(name_key, name_command),
        None => list.push(name_command),
    }
}
/// 与正式入口读取同一个已生效位置；不使用可能迁移目录的 prepare_config_directory。
pub(super) fn read_scene() -> Result<(WorkspaceSnapshot, ApplicationPreferences)>
{
    let dir = config_dir()?;
    read_scene_from(&dir)
}

pub(super) fn config_dir() -> Result<PathBuf>
{
    let bootstrap = PathBuf::from(std::env::var_os("APPDATA").ok_or_else(|| fail("APPDATA 不可用"))?).join("io.github.tiamo1208.desktop-tools");
    let dir: PathBuf = load_json(&bootstrap.join("config-location.json")).map_err(fail)?.unwrap_or(bootstrap);
    Ok(dir)
}
pub(super) fn read_scene_from(dir: &Path) -> Result<(WorkspaceSnapshot, ApplicationPreferences)>
{
    let path = dir.join("workspace-layout.json");
    if !path.is_file()
    {
        return Err(fail("未找到已保存的工作区，不绘制虚构样例"));
    }
    let scene = WorkspaceState::load_with_components(path, &[], &[]).and_then(|s| s.snapshot()).map_err(|e| fail(e.message))?;
    let settings: ApplicationPreferences = load_json(&dir.join("settings.json")).map_err(fail)?.unwrap_or_default();
    settings.validate().map_err(fail)?;
    Ok((scene, settings))
}

/// 一次装配的插件集合：会话、颜色表、本轮只读状态与逐实例内容盒。
///
/// 装配一次后绘制与命中读同一批帧；点击动作区时用同一实例、同一内容盒重渲染（`input.events`）。
/// 任何一步失败只记日志、跳过该插件：插件目录不存在、清单不合法、会话打开失败、单个实例渲染失败都各自降级。
pub(super) struct PluginStage
{
    sessions: Vec<crate::native_ui::render_tree::PluginSession>, // 已打开的插件会话。
    palette: crate::native_ui::render_tree::TokenPalette,        // 本次外观对应的颜色表。
    snapshots: std::collections::HashMap<String, serde_json::Value>, // 插件 id → 本轮 [state] 数据。
    frames: std::collections::HashMap<String, crate::native_ui::render_tree::PluginTiles>, // 屏 id → 该屏插件帧。
    slots: std::collections::HashMap<String, StageSlot>, // 实例 → 装配信息（动作回传用）。
}

/// 一个待渲染实例的装配信息。
struct StageSlot
{
    plugin_id: String,
    capabilities: Vec<crate::contracts::ComponentCapability>,
    monitor_id: String,
    bounds: crate::native_ui::render_tree::draw::Rect,
}

impl PluginStage
{
    /// 解析插件根、打开会话、拉一轮状态，并为本轮布局装配好各屏插件帧。
    pub(super) fn load(s: &WorkspaceSnapshot, p: &ApplicationPreferences, explicit: Option<&std::path::Path>) -> Self
    {
        use crate::native_ui::render_tree::{PluginManifest, PluginSession};
        let mut stage = Self { sessions: Vec::new(), palette: super::theme::resolve(p).palette, snapshots: std::collections::HashMap::new(), frames: std::collections::HashMap::new(), slots: std::collections::HashMap::new() };
        let Ok(dir) = config_dir()
        else
        {
            return stage;
        };
        // 诊断入口允许显式指定插件根（不改变正式偏好的语义）：命令行参数 > 环境变量 > 偏好。
        let override_root = explicit.filter(|path| path.is_dir()).map(std::path::Path::to_path_buf).or_else(|| std::env::var_os("DESKTOP_TOOLS_PLUGIN_DIR").map(std::path::PathBuf::from).filter(|path| path.is_dir()));
        let Ok(root) = override_root.map(Ok).unwrap_or_else(|| crate::preferences::resolve_plugin_directory(&p.plugin_directory, &dir))
        else
        {
            eprintln!("原生插件装配：插件目录不可用（偏好={:?}，配置目录={}）", p.plugin_directory, dir.display());
            return stage;
        };
        eprintln!("原生插件装配：插件根={}", root.display());
        eprintln!("原生插件装配：场景组件数={}", s.components.len());
        let mut state_sources: std::collections::HashMap<String, (String, crate::native_ui::render_tree::StateSource)> = std::collections::HashMap::new(); // 插件 id → (作者, [state] 声明)。
        for entry in std::fs::read_dir(&root).into_iter().flatten().flatten()
        {
            let folder = entry.path();
            if !folder.is_dir()
            {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(folder.join("manifest.ini"))
            else
            {
                continue; // 没有清单的目录不是插件。
            };
            // 主题是纯数据插件（可以没有 entry/[entries]）：不参与原生渲染树装配，也不按清单不合法记录。
            if crate::backend::features::component_runtime::parse_plugin_ini(&text).is_ok_and(|values| values.get("role").is_some_and(|role| role.trim() == "theme"))
            {
                continue;
            }
            let Ok(manifest) = PluginManifest::parse(&text)
            else
            {
                eprintln!("原生插件装配：清单不合法，目录={}", folder.display());
                continue;
            };
            let Some(plugin_id) = manifest.plugin_id.clone()
            else
            {
                eprintln!("原生插件装配：清单缺少 id，目录={}", folder.display());
                continue;
            };
            match PluginSession::open(&folder, "manifest.ini", &text)
            {
                Ok(session) =>
                {
                    // 声明了 [state] 的插件按作者 + 插件 id 定位自己的设置，供下面拉取只读状态。
                    if let (Some(state), Some(plugin_id)) = (manifest.state.clone(), manifest.plugin_id.clone())
                    {
                        state_sources.insert(plugin_id, (manifest.author.clone().unwrap_or_default(), state));
                    }
                    stage.sessions.push(session);
                }
                Err(error) => eprintln!("原生插件装配：会话打开失败，插件={plugin_id}，原因={error}"),
            }
        }
        if stage.sessions.is_empty()
        {
            return stage;
        }
        // 插件自有状态在装配期各拉一次：绘制只读，同一插件不按屏或按实例重复请求。
        stage.snapshots = pull_plugin_state(&state_sources, s, &dir);
        let Ok(monitors) = crate::backend::platform::windows::enumerate_desktop_monitors()
        else
        {
            return stage;
        };
        for monitor in &monitors
        {
            let geometry = monitor_geometry(monitor);
            let mut instances: Vec<crate::native_ui::render_tree::TileInstance<'_>> = Vec::new(); // 本屏待渲染实例。
            for component in &s.components
            {
                let Some(session) = stage.sessions.iter().find(|session| session.manifest().plugin_id.as_deref() == Some(component.component_id.as_str()))
                else
                {
                    eprintln!("原生插件装配：未找到会话，实例={}，组件={}", component.instance_id, component.component_id);
                    continue; // 内置组件或未安装的插件。
                };
                let Some(bounds) = component_content_box(s, p, &monitor.id, geometry, &component.instance_id)
                else
                {
                    eprintln!("原生插件装配：无内容盒，实例={}，屏={}", component.instance_id, monitor.id);
                    continue;
                };
                let bounds = crate::native_ui::render_tree::draw::Rect::new(bounds.x, bounds.y, bounds.width, bounds.height);
                // 动作回传按实例找会话与内容盒：同一实例只属于一块屏。
                stage.slots.insert(component.instance_id.clone(), StageSlot { plugin_id: component.component_id.clone(), capabilities: session.manifest().required_capabilities.clone(), monitor_id: monitor.id.clone(), bounds });
                instances.push(crate::native_ui::render_tree::TileInstance { instance_id: &component.instance_id, tile_type: "tile", session, capabilities: &session.manifest().required_capabilities, plugin_snapshot: stage.snapshots.get(&component.component_id), bounds });
            }
            if instances.is_empty()
            {
                continue;
            }
            let batch = crate::native_ui::render_tree::render_frames(&instances, &stage.palette);
            for (instance, reason) in &batch.failures
            {
                eprintln!("原生插件装配：实例渲染失败，实例={instance}，原因={reason}");
            }
            if !batch.tiles.is_empty()
            {
                stage.frames.insert(monitor.id.clone(), batch.tiles);
            }
        }
        stage
    }

    /// 空装配：没有插件根的宿主与测试用，绘制与命中的插件帧为空。
    pub(super) fn empty() -> Self
    {
        Self { sessions: Vec::new(), palette: crate::native_ui::render_tree::TokenPalette::dark(), snapshots: std::collections::HashMap::new(), frames: std::collections::HashMap::new(), slots: std::collections::HashMap::new() }
    }

    /// 常驻宿主用：点击一个动作区后重渲染并写回该屏帧；失败保持旧帧并返回 false。
    pub(super) fn dispatch_persist(&mut self, instance_id: &str, action: &str) -> bool
    {
        let Some(slot) = self.slots.get(instance_id)
        else
        {
            return false;
        };
        let monitor = slot.monitor_id.clone();
        let Some(frame) = self.dispatch(instance_id, action)
        else
        {
            return false;
        };
        match self.frames.get_mut(&monitor)
        {
            Some(tiles) =>
            {
                tiles.insert(instance_id.to_string(), frame);
                true
            }
            None => false,
        }
    }

    /// 全部显示器的插件帧（绘制与命中共用这一份）。
    pub(super) fn frames(&self) -> std::collections::HashMap<String, crate::native_ui::render_tree::PluginTiles> { self.frames.clone() }

    /// 只采样该屏已编译好的轨道，不重新执行插件入口或布局。
    pub(super) fn sample_animations(&mut self, monitor_id: &str, now: std::time::Instant, animate: bool) -> bool
    {
        self.frames.get_mut(monitor_id).is_some_and(|tiles| tiles.sample_animations(now, animate))
    }

    /// 某屏的插件帧。
    pub(super) fn frames_for(&self, monitor_id: &str) -> Option<&crate::native_ui::render_tree::PluginTiles> { self.frames.get(monitor_id) }

    /// 点击一个动作区：用 `input.events` 重渲染同一实例；失败只记 stderr 并返回 None。
    pub(super) fn dispatch(&self, instance_id: &str, action: &str) -> Option<crate::native_ui::render_tree::TileFrame>
    {
        self.render_with_events(instance_id, &[crate::native_ui::render_tree::host::TileEvent::new(action)])
    }

    /// 用给定事件重渲染一个实例；空事件就是本轮首帧。
    pub(super) fn render_with_events(&self, instance_id: &str, events: &[crate::native_ui::render_tree::host::TileEvent]) -> Option<crate::native_ui::render_tree::TileFrame>
    {
        let slot = self.slots.get(instance_id)?;
        let session = self.sessions.iter().find(|session| session.manifest().plugin_id.as_deref() == Some(slot.plugin_id.as_str()))?;
        match crate::native_ui::render_tree::render_tile_instance(session, &slot.capabilities, self.snapshots.get(&slot.plugin_id), instance_id, "tile", events, slot.bounds, &self.palette)
        {
            Ok(frame) => Some(frame),
            Err(error) =>
            {
                eprintln!("原生插件动作：重渲染失败，实例={instance_id}，动作数={}，原因={error}", events.len());
                None
            }
        }
    }
}

/// 为声明了 `[state]` 的插件各拉一次只读状态：整批共用一份，绘制期不再发请求。
///
/// 只拉本轮工作区真的用到的插件：没有实例的插件不读凭据、不发请求。
/// 未配置、身份不一致、不可达等失败只记 stderr 原因、不注入，插件自己显示等待态（不当成空数据）。
fn pull_plugin_state(sources: &std::collections::HashMap<String, (String, crate::native_ui::render_tree::StateSource)>, scene: &WorkspaceSnapshot, dir: &Path) -> std::collections::HashMap<String, serde_json::Value>
{
    let mut pulled = std::collections::HashMap::new(); // 插件 id → 本轮状态。
    for (plugin_id, (author, source)) in sources
    {
        if !scene.components.iter().any(|component| component.component_id == *plugin_id)
        {
            continue; // 本轮没有该插件的格子：不读设置、不读凭据。
        }
        let settings = match crate::preferences::read_plugin_settings(dir, author, plugin_id)
        {
            Ok(settings) => settings,
            Err(reason) =>
            {
                eprintln!("原生插件装配：插件设置读取失败，不注入状态，插件={plugin_id}，原因={reason}");
                continue;
            }
        };
        match crate::native_ui::render_tree::state::pull(source, plugin_id, settings.as_ref())
        {
            Ok(Some(value)) =>
            {
                pulled.insert(plugin_id.clone(), value);
            }
            Ok(None) => eprintln!("原生插件装配：插件没有设置对象，不注入状态，插件={plugin_id}"),
            Err(reason) => eprintln!("原生插件装配：状态拉取失败，插件={plugin_id}，原因={reason}"),
        }
    }
    pulled
}

/// 限时诊断与常驻原生宿主使用同一只读快照投影。
pub fn run_workspace(plugin_dir: Option<&std::path::Path>) -> Result<DemoReport>
{
    let (scene, settings) = read_scene()?;
    // 系统图标与显示名读既有 Shell 枚举结果（列表图标需要 STA）；失败只画占位，不虚构图标。
    let facts = {
        let _apartment = super::host::ComApartment::enter().map_err(fail)?;
        Thumbs::load_facts().map_err(fail)?
    };
    // 取图在既有 Shell 图像 STA 上完成：首帧先画占位，结果落定后由宿主等事件重绘（不轮询）。
    let thumbs = Thumbs::start(facts).map_err(fail)?;
    // 插件帧在进绘制前装配一次；绘制只读，不在帧里重复求值插件。
    let stage = PluginStage::load(&scene, &settings, plugin_dir);
    let frames = stage.frames();
    let plugin_instances: usize = frames.values().map(|tiles| tiles.len()).sum();
    let report = run_scene(
        Duration::from_secs(8),
        |geometry, monitor, _, _| draw_with_focus_content_thumbs_plugins_selected(&scene, &settings, &monitor.id, geometry, None, None, Some(&thumbs), frames.get(&monitor.id), &[], None, &mut Default::default(), std::time::Instant::now()),
        Some(&thumbs),
    );
    eprintln!("原生工作区插件帧：屏数={} 实例数={plugin_instances}", frames.len());
    let stats = thumbs.stats();
    eprintln!("原生工作区取图：命中={} 未命中={} 排队={} 落定={}", stats.hits, stats.misses, stats.requested, stats.settled);
    report
}

/// 动作区诊断：把插件声明的每个动作区当作一次点击，走真实命中 → `input.events` → 重渲染。
///
/// 只回放动作、不打开窗口、不模拟鼠标；用于证明「声明的动作区可被原生命中，点击能改成新的一帧」。
/// 失效即失败关闭：声明的动作区点不中、或重渲染失败都让退出码非零，而不是只写日志。
pub fn run_actions(plugin_dir: Option<&std::path::Path>) -> Result<serde_json::Value>
{
    let (scene, settings) = read_scene()?;
    let stage = PluginStage::load(&scene, &settings, plugin_dir);
    let monitors = crate::backend::platform::windows::enumerate_desktop_monitors().map_err(|error| fail(&error))?;
    let mut declared = 0usize; // 声明过的动作区总数。
    let mut hit = 0usize; // 原生命中判定为动作区的次数。
    let mut rerendered = 0usize; // 成功重渲染的次数。
    let mut changed = 0usize; // 重渲染后绘制指令变化的次数。
    let mut findings: Vec<String> = Vec::new(); // 失败关闭的读数。
    for monitor in &monitors
    {
        let geometry = monitor_geometry(monitor);
        let frames = stage.frames_for(&monitor.id);
        let hits = super::input::HitScene::new(scene_hits(&scene, &settings, &monitor.id, geometry, None, frames, &super::ui_params::UiParams::load(&settings)), None);
        let Some(tiles) = frames
        else
        {
            continue;
        };
        for entry in hits.entries()
        {
            // 动作区与绘制来自同一次布局：命中场景里的动作矩形就是可点的那些。
            for (action, rect) in entry.actions.clone()
            {
                declared += 1;
                let center = (rect.x + rect.width / 2., rect.y + rect.height / 2.);
                match hits.hit(center.0, center.1).map(|hit| (hit.region, hit.id))
                {
                    Some((super::input::HitRegion::Action(found), instance)) if found == action =>
                    {
                        hit += 1;
                        let Some(previous) = tiles.get(&instance) else
                        {
                            findings.push(format!("动作区命中的实例没有帧：屏={}，实例={instance}，动作={action}", monitor.id));
                            continue;
                        };
                        match stage.dispatch(&instance, &action)
                        {
                            Some(frame) =>
                            {
                                rerendered += 1;
                                if frame.draw.commands() != previous.draw.commands()
                                {
                                    changed += 1;
                                }
                            }
                            None => findings.push(format!("动作重渲染失败：屏={}，实例={instance}，动作={action}", monitor.id)),
                        }
                    }
                    other => findings.push(format!("动作区未被原生命中：屏={}，实例={}，动作={action}，实际={other:?}", monitor.id, entry.id)),
                }
            }
        }
    }
    let report = serde_json::json!({
        "monitors": monitors.len(),
        "declared_actions": declared,
        "hit_actions": hit,
        "rerendered": rerendered,
        "changed_frames": changed,
        "findings": findings,
    });
    println!("{report}");
    if declared == 0
    {
        return Err(fail("当前布局里的插件没有声明动作区，无法验证动作命中"));
    }
    if !report["findings"].as_array().is_some_and(Vec::is_empty)
    {
        return Err(fail("动作区诊断发现未命中的声明动作"));
    }
    Ok(report)
}

/// 显示器工作区几何（与 [`crate::native_ui::render::host::run_scene`] 同一套换算）。
fn monitor_geometry(monitor: &crate::contracts::DesktopHostMonitor) -> HostGeometry
{
    let work = super::geometry::PixelRect::new(monitor.work_x, monitor.work_y, monitor.work_x + monitor.work_width as i32, monitor.work_y + monitor.work_height as i32);
    HostGeometry::for_work_area(work, super::geometry::DpiScale::new(monitor.dpi))
}

/// 布局与偏好的指纹：只读文件字节做散列，用于证明诊断前后没有写盘。
pub(super) fn layout_fingerprint() -> Result<(String, String)>
{
    use std::hash::{Hash, Hasher};
    let dir = config_dir()?;
    let digest = |path: PathBuf| -> Result<String> {
        let bytes = std::fs::read(&path).map_err(|e| fail(format!("{}：{e}", path.display())))?;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut hasher);
        Ok(format!("{:016x}/{}B", hasher.finish(), bytes.len()))
    };
    Ok((digest(dir.join("workspace-layout.json"))?, digest(dir.join("settings.json"))?))
}

#[path = "workspace_scene/shell.rs"]
mod shell;
#[path = "workspace_scene/assembly.rs"]
mod assembly;
#[path = "workspace_scene/hit.rs"]
mod hit;
use shell::{local_rect, component_bounds, portal_style, collapse_button, header_buttons, component_view, shell_rects, shell_with_commands, draw_component_header, draw_fence_header, FenceHeaderStyle};
pub(super) use shell::{component_bounds_live, component_shell_rects, content_area, component_area, component_content_box, component_minimum, fence_minimum, weather_mode_size, portal_content_box, portal_header_command_at, HeaderCommand, fence_commands_rect, fence_header_buttons, fence_header_button_at, fence_title_rect, collect_header_layout, collect_sort_button, component_closed_height};
pub(super) use assembly::{Block, scene_blocks, draw_with_focus_content_thumbs_plugins_selected, draw_with_focus_content_thumbs_plugins_selected_cached, focus_border_hex, BlockKeys, SceneCache, fence_viewport, fence_scrollbar, tile_frame};
#[cfg(test)]
pub(super) use assembly::fence_grid;
pub(super) use hit::{control_at, component_control_at, component_hover_control_at, music_control_at, scene_hits, intersect};

#[cfg(test)]
#[path = "workspace_scene/tests.rs"]
mod tests;

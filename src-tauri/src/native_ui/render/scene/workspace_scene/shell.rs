use super::*;
use crate::native_ui::render::common::{LabelStyle, caption_width, label as draw_label};
use crate::native_ui::render::content::CollectFace;
use crate::native_ui::render::ui_params::UiParams;

/// 音乐/天气内容盒的内边距（DIP）：绘制与命中共用。
const COMPONENT_PADDING: f32 = 12.;

/// 源矩形是工作区局部 DIP，不加全局显示器偏移；超宽高先缩到工作区，再将边缘移回。
pub(super) fn local_rect(bounds: WorkspaceRect, geometry: HostGeometry, collapsed: Option<f32>) -> Rect
{
    let (w, h) = geometry.dip_size();
    let width = (bounds.width as f32).clamp(0., w);
    let height = collapsed.unwrap_or(bounds.height as f32).clamp(0., h);
    Rect::new((bounds.left as f32).clamp(0., w - width), (bounds.top as f32).clamp(0., h - height), width, height)
}

/// 同一位置上的多个格子按持久层级绘制。组件无持久层级，使用快照顺序。
/// 格子内容盒：外壳内边距 10、标题轨道下 6、底部 6（绘制与插件帧装配共用）。
pub(in crate::native_ui::render) fn content_area(r: Rect, header: f32) -> Rect { Rect::new(r.x + 10., r.y + header + 6., (r.width - 20.).max(0.), (r.height - header - 12.).max(0.)) }

/// 组件实例的**呈现级**下限（不含清单类型级下限与公共底线）：音乐按布局档取内容高度，天气按固定档取窗口尺寸。
/// 呈现层抬边界与手势夹缩放必须同源，所以只在这里算一次。
/// 没有内容下限的组件返回 `(0, 0)`，调用方再做 `max`，避免把公共底线偷偷塞进呈现规则。
pub(in crate::native_ui::render) fn component_minimum(c: &crate::contracts::ComponentInstanceSnapshot, a: Option<&TileAppearance>, p: &ApplicationPreferences) -> (f64, f64)
{
    let bounds = c.projection_monitor_id.as_ref().and(c.projection_bounds).unwrap_or(c.bounds);
    if c.component_id == "official.music-control"
    {
        let width = bounds.width.max(192.);
        let fixed = !a.is_some_and(|a| a.title_mode == TileTitleMode::Hover);
        let font = p.font_size as f32;
        let mode = crate::native_ui::render::music_tile::music_kind(width as f32 - 24., font, None);
        let minimum = crate::native_ui::render::music_tile::music_minimum_content_height(font, p.music_spectrum_enabled, mode == crate::native_ui::render::music_tile::MusicLayoutKind::Compact);
        return (192., f64::from(minimum + 24. + if fixed { HEADER } else { 0. }));
    }
    if c.component_id == "official.weather"
    {
        // 固定档不能缩到该档以下；自动档仍允许缩回当天摘要。
        let mode = (c.state["weatherModeFixed"].as_bool() == Some(true)).then(|| c.state["weatherMode"].as_str()).flatten();
        let (width, height) = weather_mode_size(mode);
        let scale = f64::from(p.font_size) / 13.;
        let header = if a.is_some_and(|a| a.title_mode == TileTitleMode::Hover) { 0. } else { f64::from(HEADER) };
        return ((width * scale + 24.).ceil(), (height * scale + 24. + header).ceil());
    }
    (0., 0.)
}

/// 天气各档的内容尺寸（DIP，`13px` 基准）：固定档的下限与「切档先长到该档」共用同一张表。
pub(in crate::native_ui::render) fn weather_mode_size(mode: Option<&str>) -> (f64, f64)
{
    match mode
    {
        Some("full") => (430., 320.),
        Some("daily") => (200., 300.),
        Some("hourly") => (380., 120.),
        _ => (168., 68.),
    }
}

/// 音乐组件像旧 MusicTile 一样在呈现层钳住最小尺寸，不覆盖持久布局。
pub(super) fn component_bounds(c: &crate::contracts::ComponentInstanceSnapshot, a: Option<&TileAppearance>, p: &ApplicationPreferences) -> WorkspaceRect { component_bounds_live(c, a, p, None) }

/// 同上，但允许手势期用**临时边界**排版：按住拖边时内容按新尺寸重排，而不是只移动描边。
/// 临时边界只影响这一帧的排版，不写回持久布局（持久化仍由释放时的提交负责）。
pub(in crate::native_ui::render) fn component_bounds_live(c: &crate::contracts::ComponentInstanceSnapshot, a: Option<&TileAppearance>, p: &ApplicationPreferences, live: Option<WorkspaceRect>) -> WorkspaceRect
{
    let mut bounds = live.unwrap_or_else(|| c.projection_monitor_id.as_ref().and(c.projection_bounds).unwrap_or(c.bounds));
    let (width, height) = component_minimum(c, a, p);
    bounds.width = bounds.width.max(width);
    bounds.height = bounds.height.max(height);
    bounds
}

/// 围栏手势下限：一格完整成员（用户固定格子尺寸）加内容内距、公共外壳与当前标题轨道；不按字号乘比例。
pub(in crate::native_ui::render) fn fence_minimum(a: Option<&TileAppearance>, p: &ApplicationPreferences, params: &UiParams) -> (f64, f64)
{
    let face = FenceTitleFace::resolve(p, params);
    let header = if a.is_some_and(|a| a.title_mode == TileTitleMode::Hover) { 0. } else { f64::from(face.track) };
    let shell = f64::from(2. * super::assembly::FENCE_VIEWPORT_INSET);
    // 列表单行伸缩，最窄仍保留平铺单格的完整预算；该格宽已受图标与两行名称的设置校验。
    let width = f64::from(p.fence_grid.width) + f64::from(2. * super::assembly::FENCE_GRID_PAD) + shell;
    (width, (110. + shell + header).ceil())
}

/// 组件实例的内容盒：与 [`scene_blocks`] 用同一套外壳几何，供装配插件帧用。
pub(in crate::native_ui::render) fn component_content_box(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, instance_id: &str) -> Option<Rect>
{
    let c = s.components.iter().find(|c| c.instance_id == instance_id && c.projection_monitor_id.as_deref().unwrap_or(&c.monitor_id) == id)?;
    let a = s.tile_appearances.get(&format!("component:{}", c.instance_id));
    let (r, header) = component_shell_rects(c, a, p, g);
    Some(component_area(&c.component_id, r, header))
}

/// 门户内容盒：与 [`scene_blocks`] 同一套外壳几何；折叠时没有内容。
pub(in crate::native_ui::render) fn portal_content_box(s: &WorkspaceSnapshot, _p: &ApplicationPreferences, id: &str, g: HostGeometry, portal_id: &str) -> Option<Rect>
{
    let portal = s.folder_portals.iter().find(|portal| portal.id == portal_id && portal.monitor_id == id)?;
    if portal.appearance.collapsed
    {
        return None;
    }
    let (r, header) = shell_rects(portal.bounds, g, Some(&portal.appearance), false, HEADER);
    Some(crate::native_ui::render::portal_tile::content_box(r, header))
}

/// 折叠键旁的可选命令；外壳决定槽位，业务层只提供图标状态。
#[derive(Clone, Copy)]
pub(super) enum Companion
{
    Detail(bool),
    View(crate::native_ui::render::portal_tile::PortalViewMode),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::native_ui::render) enum HeaderCommand
{
    Collapse,
    SwitchView,
}

/// 门户命中由共享命令槽计算；只有可见标题工具列接管输入。
pub(in crate::native_ui::render) fn portal_header_command_at(s: &WorkspaceSnapshot, g: HostGeometry, portal_id: &str, point: (f32, f32), opacity: f32) -> Option<HeaderCommand>
{
    let portal = s.folder_portals.iter().find(|portal| portal.id == portal_id)?;
    let a = &portal.appearance;
    let (r, header) = shell_rects(portal.bounds, g, Some(a), a.collapsed, HEADER);
    let floating = header <= 0. && a.title_mode == crate::contracts::TileTitleMode::Hover;
    if (header <= 0. && !floating) || header_commands_opacity(a, floating, opacity) <= 0.
    {
        return None;
    }
    let companion = (!a.collapsed).then_some(Companion::View(crate::native_ui::render::portal_tile::PortalViewMode::List));
    let (collapse, primary) = command_slots(r, companion);
    [(HeaderCommand::Collapse, Some(collapse)), (HeaderCommand::SwitchView, primary)].into_iter().find_map(|(command, rect)| rect.filter(|rect| rect.contains(point.0, point.1)).map(|_| command))
}

/// 固定按钮直接显示；悬浮标题和悬停工具组都使用已有动画采样。
pub(super) fn header_commands_opacity(appearance: &TileAppearance, floating: bool, opacity: f32) -> f32 { if !floating && appearance.button_mode != Default::default() { 1. } else { opacity } }

/// 门户绘制颜色：表面文字与强调色都取主题令牌，深浅由桌面主题决定。
pub(super) fn portal_style(p: &ApplicationPreferences) -> crate::native_ui::render::portal_tile::PortalStyle
{
    let theme = crate::native_ui::render::theme::resolve(p);
    crate::native_ui::render::portal_tile::PortalStyle { text: theme.palette.resolve_name("--fence-text").unwrap_or(Color(0xe8eff0ff)), accent: theme.palette.resolve_name("--fence-focus-border").unwrap_or(Color(0x2563ebff)), dark: theme.dark, row: crate::native_ui::render::theme::RowStyle::from_theme(&theme, p) }
}

/// 音乐与天气视口在边框与外壳内边距之内再内缩 10；绘制、模式与命中共用此盒。
pub(in crate::native_ui::render) fn component_area(component: &str, r: Rect, header: f32) -> Rect
{
    if matches!(component, "official.music-control" | "official.weather")
    {
        let pad = COMPONENT_PADDING;
        Rect::new(r.x + pad, r.y + header + pad, (r.width - 2. * pad).max(0.), (r.height - header - 2. * pad).max(0.))
    }
    else
    {
        content_area(r, header)
    }
}

/// 音乐标题行预留折叠按钮和间隔，与正文命中使用同一外框。
pub(super) fn collapse_button(r: Rect) -> Rect { Rect::new(r.right() - 30., r.y + 4., 24., 24.) }

/// 标题栏按钮按旧顺序排列：天气详情在最右，折叠在它左侧，相隔 2 DIP。
pub(super) fn header_buttons(r: Rect, has_details: bool) -> (Rect, Option<Rect>)
{
    let last = collapse_button(r);
    if has_details
    {
        (Rect::new(last.x - 26., last.y, last.width, last.height), Some(last))
    }
    else
    {
        (last, None)
    }
}

/// 按同一双槽几何排布；天气保留详情在右，门户保留折叠在右。
fn command_slots(r: Rect, companion: Option<Companion>) -> (Rect, Option<Rect>)
{
    let (first, last) = header_buttons(r, companion.is_some());
    match (companion, last)
    {
        (Some(Companion::View(_)), Some(last)) => (last, Some(first)),
        _ => (first, last),
    }
}

/// 门户标题工具列宽：展开态是视图按钮 + 折叠按钮，折叠态只剩折叠按钮。
///
/// 直接从 [`header_buttons`] 的按钮几何推导，避免门户另写一套 24 / 2 的数值；
/// 传给共享外壳的 `commands_width` 必须与这里相等，标题文本盒才按同一网格扣减。
pub(super) fn portal_commands_width(collapsed: bool) -> f32
{
    let (first, last) = header_buttons(Rect::new(0., 0., 100., 100.), !collapsed);
    last.map_or(first.width, |last| last.right() - first.x)
}

/// 围栏标题工具列绘制需要的布局与排序状态；`None` 表示音乐/天气的组件标题。
pub(super) struct FenceHeaderStyle
{
    pub collapsed: bool,
    pub sort: FenceSortMode,
    pub list_layout: bool,
}

/// 标题工具列盒：贴右内缩 4 DIP（边框内缩 2 + 标题内边距 4），纵向在标题轨道里居中。
/// 围栏、收集箱与音乐/天气共用这一条规则，差别只在按钮数（宽度）与是否常显。
fn header_commands_rect(r: Rect, track: f32, width: f32) -> Rect { Rect::new(r.right() - 6. - width, r.y + 2. + (track - 24.).max(0.) / 2., width, 24.) }

/// 围栏标题工具列盒：三枚 24 DIP 按钮 + 两个 2 DIP 间距（合计 76）。
/// `track` 取当前围栏标题轨道（[`FenceTitleFace::track`] 或命中条目带的轨道），按钮始终 24×24、纵向居中。
pub(in crate::native_ui::render) fn fence_commands_rect(r: Rect, track: f32) -> Rect { header_commands_rect(r, track, 76.) }

/// 组件收起时的高度：收集箱保留 56 DIP 的标题带（页面 `collapsedSize`），其余组件只留 28 DIP 标题轨道。
pub(in crate::native_ui::render) fn component_closed_height(component_id: &str) -> f32 { if component_id == "official.collect-box" { 56. } else { HEADER } }

/// 收集箱标题布局：两行文本块（标题 + 折叠摘要）与右侧 76 DIP 工具列。
/// 绘制、输入命中与夹具都从这里取盒子，不各算一套。
#[derive(Clone, Copy, Debug)]
pub(in crate::native_ui::render) struct CollectHeaderLayout
{
    /// 标题文本盒：单行 19 DIP 高（13px × 1.4615）。
    pub title: Rect,
    /// 折叠摘要盒（12px × 1.2），没有摘要时为 `None`。
    pub subtitle: Option<Rect>,
    /// 折叠按钮（工具列最后一枚）。
    pub collapse: Rect,
    /// 排序按钮（工具列第一枚）。
    pub sort: Rect,
    /// 新建收集项按钮（工具列第二枚）。
    pub create: Rect,
}

/// 收集箱标题工具列按钮：视觉顺序为排序、新建、折叠（旧界面命令组在前、公共折叠按钮在后），
/// 返回顺序按命令索引（折叠、排序、新建），与 [`fence_header_buttons`] 同一约定。
pub(in crate::native_ui::render) fn collect_header_buttons(commands: Rect) -> [Rect; 3] { [52., 0., 26.].map(|offset| Rect::new(commands.x + offset, commands.y, 24., 24.)) }

/// 围栏标题文本盒（重命名编辑窗定位用）：与 `draw_fence_header` 同一份外框、轨道、列宽与实测行盒。
pub(in crate::native_ui::render) fn fence_title_rect(s: &WorkspaceSnapshot, p: &ApplicationPreferences, g: HostGeometry, fence_id: &str, params: &UiParams) -> Option<Rect>
{
    let fence = s.fences.iter().find(|fence| fence.id == fence_id)?;
    let appearance = s.tile_appearances.get(&format!("fence:{fence_id}"));
    let collapsed = appearance.map_or(fence.collapsed, |appearance| appearance.collapsed);
    let bounds = fence.projection_monitor_id.as_ref().and(fence.projection_bounds).unwrap_or(fence.bounds);
    let face = FenceTitleFace::resolve(p, params);
    let (r, track) = shell_rects_sized(bounds, g, appearance, collapsed, face.closed_height(), face.track);
    // 悬浮标题模式没有布局轨道：覆盖式标题仍按同一角色轨道绘制。
    let track = if track == 0. { face.track } else { track };
    let commands = fence_commands_rect(r, track);
    let height = fence_title_line(&face, track);
    Some(Rect::new(r.x + 6., r.y + 2. + (track - height).max(0.) / 2., (commands.x - r.x - 8.).max(0.), height))
}

/// 收集箱标题工具列的排序按钮（菜单锚点用）：与绘制、命中同一份布局；实例不是收集箱时给 `None`。
pub(in crate::native_ui::render) fn collect_sort_button(s: &WorkspaceSnapshot, p: &ApplicationPreferences, g: HostGeometry, instance_id: &str) -> Option<Rect>
{
    let component = s.components.iter().find(|component| component.instance_id == instance_id && component.component_id == "official.collect-box")?;
    let appearance = s.tile_appearances.get(&format!("component:{instance_id}"));
    let (r, header) = component_shell_rects(component, appearance, p, g);
    let face = CollectFace::resolve(p, &UiParams::load(p));
    Some(collect_header_layout(r, header, &face, false).sort)
}

/// 收集箱标题：文本块整体在标题轨道里居中，有摘要时是「标题行盒 + 间距 6 + 摘要行盒」的两行块（行高取角色快照，13px 基线 15 + 6 + 14.4）；
/// 横向按页面网格留左内边距 4、与工具列间距 2、右内边距 4。
pub(in crate::native_ui::render) fn collect_header_layout(r: Rect, track: f32, face: &CollectFace, subtitle: bool) -> CollectHeaderLayout
{
    let line = face.header_line();
    let sub_line = face.subtitle_line(); // 13px 基线 12×1.2=14.4。
    let block = if subtitle { line + 6. + sub_line } else { line };
    let top = r.y + 2. + ((track - block) / 2.).max(0.);
    let commands = header_commands_rect(r, track, 76.);
    let x = r.x + 6.;
    let title = Rect::new(x, top, (commands.x - 2. - x).max(0.), line);
    let subtitle_rect = subtitle.then(|| Rect::new(x, top + line + 6., title.width, sub_line));
    let [collapse, sort, create] = collect_header_buttons(commands);
    CollectHeaderLayout { title, subtitle: subtitle_rect, collapse, sort, create }
}

/// 返回顺序按命令索引（折叠、排序、布局）；视觉顺序按旧界面（排序、布局、折叠）。
pub(in crate::native_ui::render) fn fence_header_buttons(r: Rect, track: f32) -> [Rect; 3]
{
    let commands = fence_commands_rect(r, track);
    [52., 0., 26.].map(|offset| Rect::new(commands.x + offset, commands.y, 24., 24.))
}

/// 围栏标题按钮命中：与绘制共用同一份按钮几何，返回索引（0 折叠、1 排序、2 平铺）。
pub(in crate::native_ui::render) fn fence_header_button_at(r: Rect, track: f32, point: (f32, f32)) -> Option<usize> { fence_header_buttons(r, track).iter().position(|button| button.contains(point.0, point.1)) }

/// 组件标题与可见性：绘制与命中共用一份规则，避免两处漂移。
pub(super) fn component_view(p: &ApplicationPreferences, component_id: &str) -> Option<(String, bool)>
{
    Some(match component_id
    {
        "official.local-clock" => ("本地时间".to_string(), p.clock_enabled),
        "official.music-control" => ("音乐控制".to_string(), p.music_enabled),
        "official.weather" => ("天气".to_string(), p.weather_enabled),
        "official.collect-box" => ("收集箱".to_string(), p.collect_enabled),
        "official.debug-test" => ("测试".to_string(), cfg!(debug_assertions) && p.debug_enabled),
        other => (other.to_string(), !p.disabled_plugins.iter().any(|v| v == other)),
    })
}

/// 外壳矩形与标题轨道高度：绘制与命中都用它，保证两边算的是同一个盒子。
pub(super) fn shell_rects(bounds: WorkspaceRect, g: HostGeometry, appearance: Option<&TileAppearance>, collapsed: bool, closed_h: f32) -> (Rect, f32) { shell_rects_sized(bounds, g, appearance, collapsed, closed_h, HEADER) }

/// 按角色轨道高计算外壳矩形；普通格子传 HEADER，收集箱传 Typography 派生的展开轨道高。
fn shell_rects_sized(bounds: WorkspaceRect, g: HostGeometry, appearance: Option<&TileAppearance>, collapsed: bool, closed_h: f32, expanded_h: f32) -> (Rect, f32)
{
    let r = local_rect(bounds, g, collapsed.then_some(closed_h));
    let header = if collapsed
    {
        // 页面：收起时标题轨道 = 收起高度 - 4（如收集箱 56 → 52），标题与折叠摘要都画在轨道里。
        (r.height - 4.).max(expanded_h.min(r.height))
    }
    else if !appearance.is_some_and(|a| a.title_mode == TileTitleMode::Hover)
    {
        expanded_h.min(r.height)
    }
    else
    {
        0.
    };
    (r, header)
}

/// 围栏外壳与标题轨道：固定/收起高度按 FenceTitle 角色派生，hover 展开态保持布局轨道 0（覆盖标题另取轨道）。
pub(in crate::native_ui::render) fn fence_shell_rects(bounds: WorkspaceRect, g: HostGeometry, appearance: Option<&TileAppearance>, collapsed: bool, p: &ApplicationPreferences, params: &UiParams) -> (Rect, f32)
{
    let face = FenceTitleFace::resolve(p, params);
    shell_rects_sized(bounds, g, appearance, collapsed, face.closed_height(), face.track)
}

/// 组件外壳与标题轨道：收集箱按角色快照派生收起高度/标题轨道，其余组件沿用常量 HEADER。
pub(in crate::native_ui::render) fn component_shell_rects(c: &crate::contracts::ComponentInstanceSnapshot, a: Option<&TileAppearance>, p: &ApplicationPreferences, g: HostGeometry) -> (Rect, f32)
{
    let bounds = component_bounds(c, a, p);
    let collapsed = a.is_some_and(|a| a.collapsed);
    if c.component_id == "official.collect-box"
    {
        let face = CollectFace::resolve(p, &UiParams::load(p));
        shell_rects_sized(bounds, g, a, collapsed, face.closed_height(), face.expanded_track())
    }
    else
    {
        shell_rects(bounds, g, a, collapsed, component_closed_height(&c.component_id))
    }
}

/// 只有已接入标题命令的格子预留按钮位（围栏 / 音乐 / 天气 / 收集箱）；默认透明与悬停显形共享同一绘制对象。
///
/// `commands_width` 是标题工具列占用的宽度（0 表示没有工具列），必须和实际画出的命令组等宽
/// （门户由 [`portal_commands_width`] 给出）：标题文本盒按页面同一网格扣掉「右内边距 4 + 间距 2 + 工具列宽」。
/// `fence_header` 为 `Some` 时画围栏的三枚按钮，否则画音乐/天气的一枚折叠（天气另有详情）；
/// `collect_header` 为真时改用收集箱的两行标题与 76 DIP 工具列（只画折叠按钮）。
pub(super) fn shell_with_commands(p: &ApplicationPreferences, g: HostGeometry, bounds: WorkspaceRect, title: &str, appearance: Option<&TileAppearance>, collapsed: bool, closed_h: f32, subtitle: Option<&str>, commands_opacity: Option<f32>, companion: Option<Companion>, commands_width: f32, fence_header: Option<FenceHeaderStyle>, collect_header: bool, focused: bool, title_key: &str, params: &UiParams) -> (DrawList, Rect, f32)
{
    // 原生主题：外壳三色与装饰都取自主题数据（令牌覆盖内置值）。
    let theme = crate::native_ui::render::theme::resolve(p);
    let fill = theme.palette.resolve_name("--fence-surface").unwrap_or(Color(0x20262894));
    let edge = theme.palette.resolve_name("--fence-border").unwrap_or(Color(0xd2e0e361));
    let text = theme.palette.resolve_name("--fence-text").unwrap_or(Color(0xe8eff0ff));
    // 卡片圆角：组件键 > 全局键 official.card.radius > 调用处默认（天气 3，其余取偏好圆角）。
    let radius = params.len_scoped(title_key, "card.radius", super::card_radius_base(title_key, p), 0., CARD_RADIUS_MAX);
    let decor = theme.decor.clone(); // 主题装饰：只影响绘制，不参与几何与命中。
    // 焦点格子的表面提高不透明度：内容在壁纸与图标上要可读；只作用于该块的底色，不改主题令牌、
    // 不改圆角/边框/命中。旧界面只换描边，实机反馈需要更实的底。
    // 纯色与渐变两端走同一个下限：半透明渐变不会因为只抬纯色而仍是半透。
    let lift = |color: Color| if focused { color.with_alpha((color.to_unit()[3] + 0.06).min(1.)) } else { color };
    let surface = lift(decor.fill.unwrap_or(fill));
    // 围栏标题是 Typography 角色（FenceTitle，默认 Δ0）：轨道高与收起高度跟角色字号派生；
    // 收集箱走 CollectFace（阶段 2）；其余未迁移组件仍用 HEADER。
    let fence_face = fence_header.as_ref().map(|_| FenceTitleFace::resolve(p, params));
    let collect_face = collect_header.then(|| CollectFace::resolve(p, params));
    let (r, header) = if let Some(face) = &collect_face
    {
        shell_rects_sized(bounds, g, appearance, collapsed, face.closed_height(), face.expanded_track())
    }
    else if let Some(face) = &fence_face
    {
        shell_rects_sized(bounds, g, appearance, collapsed, face.closed_height(), face.track)
    }
    else
    {
        shell_rects(bounds, g, appearance, collapsed, closed_h)
    };
    let mut l = DrawList::new();
    // 投影不在这里画：格子投影统一由场景收尾先铺一层，避免压到相邻格子的标题与内容（见 `shadow_commands`）。
    // 表面始终是圆角矩形（切角只给交互控件，格子外壳不参与）；渐变优先。
    // 这条指令就是清单里的 `frame`：矩形、底色与圆角都取它实际画的值。
    if let Some((from, to, angle)) = &decor.gradient
    {
        l.push_tagged(crate::native_ui::render::geometry_dump::keys::FRAME, DrawCommand::FillLinearGradient { rect: r, radius, from: lift(*from), to: lift(*to), angle: *angle });
    }
    else
    {
        l.push_tagged(crate::native_ui::render::geometry_dump::keys::FRAME, DrawCommand::FillRoundRect { rect: r, radius, color: surface });
    }
    // 扫描线纹理：按行距画 1 DIP 细线，最多 64 条（只装饰表面）；逐行裁进外壳形状，圆角/切角外不留直角底。
    if let Some((color, spacing)) = &decor.texture
    {
        let step = spacing.max(1.);
        let shape = rounded_outline(r, radius);
        let mut y = r.y + step;
        let mut count = 0;
        while y < r.bottom() && count < 64
        {
            let points = clip_polygon(&shape, Rect::new(r.x, y, r.width, 1.));
            if points.len() >= 3
            {
                l.push(DrawCommand::FillPolygon { points, color: *color });
            }
            y += step;
            count += 1;
        }
    }
    let inner = Rect::new(r.x + 0.5, r.y + 0.5, (r.width - 1.).max(0.), (r.height - 1.).max(0.));
    let border = decor.border.unwrap_or(edge);
    // 材质（decoration.material=plate）：顶部 1px 内高光 + 底部 1px 内暗边，沿外壳圆角裁切，不改几何。
    if decor.plate_material && r.width > 2. && r.height > 2.
    {
        let (top, bottom) = if theme.dark
        {
            (Color::rgba(0xff, 0xff, 0xff, 0x1a), Color::rgba(0, 0, 0, 0x59))
        }
        else
        {
            (Color::rgba(0xff, 0xff, 0xff, 0xf2), Color::rgba(0x1c, 0x1a, 0x16, 0x0d))
        };
        let body = Rect::new(r.x + 1., r.y + 1., (r.width - 2.).max(0.), (r.height - 2.).max(0.));
        let shape = rounded_outline(body, (radius - 1.).max(0.));
        for (strip, color) in [(Rect::new(body.x, r.y + 1., body.width, 1.), top), (Rect::new(body.x, r.bottom() - 2., body.width, 1.), bottom)]
        {
            let points = clip_polygon(&shape, strip);
            if points.len() >= 3
            {
                l.push(DrawCommand::FillPolygon { points, color });
            }
        }
    }
    l.push(DrawCommand::StrokeRoundRect { rect: inner, radius: (radius - 0.5).max(0.), width: 1., color: border });
    // 四角刻线（decoration.ticks=corners）：中性灰发丝，内缩 6、每角横竖各 18×1，只做装饰、不参与选中表达。
    if decor.corner_ticks && r.width > 14. && r.height > 14.
    {
        let left = r.x + 6.;
        let right = r.right() - 6.;
        let top = r.y + 6.;
        let bottom = r.bottom() - 6.;
        let long = 18f32.min(right - left).min(bottom - top);
        for rect in [Rect::new(left, top, long, 1.), Rect::new(left, top, 1., long), Rect::new(right - long, top, long, 1.), Rect::new(right - 1., top, 1., long), Rect::new(left, bottom - 1., long, 1.), Rect::new(left, bottom - long, 1., long), Rect::new(right - long, bottom - 1., long, 1.), Rect::new(right - 1., bottom - long, 1., long)]
        {
            l.push(DrawCommand::FillRoundRect { rect, radius: 0., color: edge });
        }
    }
    // 标题轨道与内容视口：页面 `.desktop-tile` 的网格轨道（在 border 1 + padding 1 之内，故内缩 2）。
    // 原生没有独立的轨道绘制指令，这里按轨道常量记成布局盒，导出侧直接用，不再算第二遍。
    let inset = Rect::new(r.x + 2., r.y + 2., (r.width - 4.).max(0.), (r.height - 4.).max(0.));
    let track = header.min(inset.height);
    l.note_box(crate::native_ui::render::geometry_dump::keys::FRAME_HEADER, Rect::new(inset.x, inset.y, inset.width, track));
    l.note_box(crate::native_ui::render::geometry_dump::keys::FRAME_VIEWPORT, Rect::new(inset.x, inset.y + track, inset.width, (inset.height - track).max(0.)));
    if header > 0.
    {
        // 收集箱/围栏标题取 Typography 角色最终字号；其余组件/天气/门户标题暂留旧绝对字号路径由阶段 4 迁移。
        let size = if let Some(face) = &collect_face
        {
            face.header_title
        }
        else if let Some(face) = &fence_face
        {
            face.size
        }
        else
        {
            params.len_scoped(title_key, "title.fontSize", super::title_size_base(title_key, p), 6., 32.)
        };
        let label: String = appearance.and_then(|a| a.title.as_deref()).unwrap_or(title).into();
        // 标题内边距 4 DIP、字重 650（页面 `.desktop-tile-header` padding: 2px 4px、h2 font-weight: 650）。
        if let Some(rule) = decor.title_rule
        {
            // 标题下细线：只装饰标题轨道底部，不改变轨道高度。
            l.push(DrawCommand::FillRoundRect { rect: Rect::new(r.x + 4., r.y + header - 1., (r.width - 8.).max(0.), 1.), radius: 0., color: rule });
        }
        let weight = params.len_scoped(title_key, "title.fontWeight", decor.title_weight.unwrap_or(650) as f32, 100., 900.) as u16;
        match subtitle
        {
            // 收集箱收起态：标题与折叠摘要是居中的两行块，工具列只有折叠按钮。
            _ if collect_header && collapsed =>
            {
                if let Some(face) = &collect_face
                {
                    draw_collect_header(&mut l, r, track, label, face, weight, text, commands_opacity.unwrap_or(0.), subtitle, g.dpi.scale());
                }
            }
            _ if commands_opacity.is_some() && !collect_header =>
            {
                // 围栏与组件共用同一条悬停轨道；按钮组本身的几何各归各的标题策略。
                // 固定标题路径的标题恒不透明（传 1.0），只有 hover 浮现覆盖层才传动画值。
                match fence_header
                {
                    Some(style) => draw_fence_header(&mut l, r, track, label, size, weight, text, commands_opacity.unwrap_or(0.), 1.0, style, g.dpi.scale()),
                    None => draw_component_header(&mut l, r, track, label, size, weight, text, commands_opacity.unwrap_or(0.), 1.0, collapsed, g.dpi.scale(), companion),
                }
            }
            _ =>
            {
                // 页面同一网格：标题文本盒 = 左内边距 4 起，右侧扣掉「内边距 4 + 间距 2 + 工具列」；
                // 垂直方向按标题行高在 28 轨道里居中（13px → 6.5 起、19 高）。
                let line = (size * 1.4615).round().min(track.max(0.0));
                // 标题行交给布局求解器：标题占剩余宽、工具列固定宽、间距与内边距取页面值。
                let title_rect = if commands_width > 0.
                {
                    let container = crate::native_ui::render::layout::RowInput { width: inset.width, height: track, padding: crate::native_ui::render::layout::Edges { top: 2., right: 4., bottom: 2., left: 4. }, gap: 2., align: crate::native_ui::render::layout::AlignItems::CENTER };
                    let children = [crate::native_ui::render::layout::RowChild { width: None, height: line }, crate::native_ui::render::layout::RowChild { width: Some(commands_width), height: 24. }];
                    match crate::native_ui::render::layout::flex_row(&container, &children)
                    {
                        Ok(rects) if !rects.is_empty() => Rect::new(inset.x + rects[0].x, inset.y + rects[0].y, rects[0].width, line),
                        _ => default_title_rect(inset, track, line, commands_width),
                    }
                }
                else
                {
                    default_title_rect(inset, track, line, 0.)
                };
                let style = LabelStyle { size, weight, color: text, line_height: line, max_lines: 1, ellipsis: false, align: TextAlign::Start };
                draw_label(title_rect, &label, &style, Some(crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_TITLE), &caption_width).emit(&mut l);
                // 收集箱展开态：只补工具列的折叠按钮，标题仍用上面的布局求解器盒（与已提交的像素基准一致）。
                if collect_header
                {
                    draw_collect_commands(&mut l, r, track, text, commands_opacity.unwrap_or(0.), collapsed, g.dpi.scale());
                }
            }
        }
    }
    (l, r, header)
}

/// 标题文本盒的兜底公式：左内边距 4 起、右侧扣「内边距 4 + 标题栏 gap 2 + 工具列」，垂直按行高居中。
///
/// gap 恒占位：页面标题栏是 `grid-template-columns: minmax(0, 1fr) auto; gap: 2px`，两列轨道与间距
/// 不因没有工具列而消失，标题文本的右界仍留出列间距。
fn default_title_rect(inset: Rect, track: f32, line: f32, commands_width: f32) -> Rect
{
    let x = inset.x + 4.;
    let right = inset.x + inset.width - 4. - 2. - commands_width;
    let y = inset.y + (track - line).max(0.) / 2.;
    Rect::new(x, y, (right - x).max(0.), line)
}

/// 固定与悬浮标题使用相同文本盒与命令槽。
///
/// 标题与命令组各走一条透明度轨道，不能共用一层：固定标题未悬停时命令组是 0，把标题塞进同一个层会让标题整条消失。
/// `title_opacity` 固定标题恒传 1（不建层，绘制结果与旧实现逐像素一致），悬浮浮现路径传命令组同一条 200ms 轨道的当前值。
pub(super) fn draw_component_header(l: &mut DrawList, r: Rect, track: f32, label: String, size: f32, weight: u16, text: Color, commands_opacity: f32, title_opacity: f32, collapsed: bool, scale: f32, companion: Option<Companion>)
{
    let (button, extra) = command_slots(r, companion);
    let left = extra.map_or(button.x, |extra| extra.x.min(button.x));
    let right = extra.map_or(button.right(), |extra| extra.right().max(button.right()));
    let height = (size * 1.45).round();
    let style = LabelStyle { size, weight, color: text, line_height: height, max_lines: 1, ellipsis: false, align: TextAlign::Start };
    // 只在淡入/淡出的中间帧给标题建层：终态 1 与不建层同像素，固定标题因此不会出现回归差异。
    let fade_title = title_opacity < 1.;
    if fade_title
    {
        l.push(DrawCommand::PushOpacity { opacity: title_opacity.clamp(0., 1.) });
    }
    draw_label(Rect::new(r.x + 6., r.y + 2. + (track - height) / 2., (left - r.x - 8.).max(0.), height), &label, &style, Some(crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_TITLE), &caption_width).emit(l);
    if fade_title
    {
        l.push(DrawCommand::PopOpacity);
    }
    l.push(DrawCommand::PushOpacity { opacity: commands_opacity });
    let commands = Rect::new(left, button.y, right - left, button.height);
    l.push_tagged(crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_COMMANDS, DrawCommand::PushClip { rect: commands });
    let icon = |slot: Rect| Rect::new(slot.x + (slot.width - 16.) / 2., slot.y + (slot.height - 16.) / 2., 16., 16.);
    match (companion, extra)
    {
        (Some(Companion::Detail(enabled)), Some(slot)) =>
        {
            let color = if enabled { text } else { text.with_alpha(0.5) };
            l.push(DrawCommand::Image { rect: icon(slot), image: crate::native_ui::render::music_tile::detail_icon(color, scale) });
        }
        (Some(Companion::View(view)), Some(slot)) =>
        {
            // 与围栏工具栏共用同一份 16 DIP SVG 图标：程序化画格会顶满按钮、显得比围栏大一圈。
            l.note_box("portal.layout-toggle", slot);
            let list_layout = view == crate::native_ui::render::portal_tile::PortalViewMode::Tile;
            l.push(DrawCommand::Image { rect: icon(slot), image: crate::native_ui::render::music_tile::fence_layout_icon(list_layout, text, scale) });
        }
        _ =>
        {}
    }
    l.note_rounded_box(crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_COLLAPSE, button, 3.);
    l.push(DrawCommand::Image { rect: icon(button), image: crate::native_ui::render::music_tile::collapse_icon(collapsed, text, scale) });
    l.push(DrawCommand::PopClip);
    l.push(DrawCommand::PopOpacity);
}

/// 收集箱标题：收起态的两行块（标题 + 折叠摘要），盒子全部取自 [`collect_header_layout`]。
///
/// 摘要为空时不画第二行，标题仍按两行块的居中规则落位（契约表折叠态标题 6,18.5·330×19 就是这一种）。
pub(super) fn draw_collect_header(l: &mut DrawList, r: Rect, track: f32, label: String, face: &CollectFace, weight: u16, text: Color, opacity: f32, subtitle: Option<&str>, scale: f32)
{
    let layout = collect_header_layout(r, track, face, subtitle.is_some());
    let style = LabelStyle { size: face.header_title, weight, color: text, line_height: layout.title.height, max_lines: 1, ellipsis: false, align: TextAlign::Start };
    draw_label(layout.title, &label, &style, Some(crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_TITLE), &caption_width).emit(l);
    if let (Some(rect), Some(subtitle)) = (layout.subtitle, subtitle)
    {
        let subtitle_style = LabelStyle { size: face.subtitle, weight: 400, color: text.with_alpha(0.78), line_height: rect.height, max_lines: 1, ellipsis: true, align: TextAlign::Start };
        draw_label(rect, subtitle, &subtitle_style, None, &caption_width).emit(l);
    }
    draw_collect_commands(l, r, track, text, opacity, true, scale);
}

/// 收集箱标题工具列：排序、新建、折叠三枚按钮，整体跟随标题悬停淡入（与音乐/天气同一条 200ms 轨道）。
/// 按钮盒是点击表面，图标只画在按钮内 16 DIP 的居中方框里；排序/新建的盒子与命中同源。
pub(super) fn draw_collect_commands(l: &mut DrawList, r: Rect, track: f32, text: Color, opacity: f32, collapsed: bool, scale: f32)
{
    let commands = header_commands_rect(r, track, 76.);
    let [collapse, sort, create] = collect_header_buttons(commands);
    l.push(DrawCommand::PushOpacity { opacity });
    l.push_tagged(crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_COMMANDS, DrawCommand::PushClip { rect: commands });
    let keys = [crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_SORT, crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_NEW, crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_COLLAPSE];
    for (button, image, key) in [(sort, crate::native_ui::render::music_tile::fence_sort_icon(text, scale), keys[0]), (create, crate::native_ui::render::music_tile::collect_new_icon(text, scale), keys[1]), (collapse, crate::native_ui::render::music_tile::collapse_icon(collapsed, text, scale), keys[2])]
    {
        l.note_rounded_box(key, button, 3.);
        l.push(DrawCommand::Image { rect: Rect::new(button.x + 4., button.y + 4., 16., 16.), image });
    }
    l.push(DrawCommand::PopClip);
    l.push(DrawCommand::PopOpacity);
}

/// 围栏标题：文本右界止于工具列左界，三枚 24 DIP 按钮（折叠 / 排序 / 平铺）整体受悬停透明度控制。
///
/// 布局盒与输入命中都取自 [`fence_header_buttons`]，图标只画在按钮内 16 DIP 的居中方框里。
/// 标题透明度与组件标题同口径（`title_opacity` 独立于命令组的 `commands_opacity`）：固定围栏恒传 1，悬浮浮现传动画值。
pub(super) fn draw_fence_header(l: &mut DrawList, r: Rect, track: f32, label: String, size: f32, weight: u16, text: Color, commands_opacity: f32, title_opacity: f32, style: FenceHeaderStyle, scale: f32)
{
    let commands = fence_commands_rect(r, track);
    // 行盒按当前字号实测校准（13 基线 19 DIP），轨道随行盒增高，文本在轨道内垂直居中且不裁切。
    let height = calibrated_line_height(size, crate::native_ui::render::typography::Role::FenceTitle.baseline(), FENCE_TITLE_BASELINE_LINE).min(track.max(0.));
    let label_style = LabelStyle { size, weight, color: text, line_height: height, max_lines: 1, ellipsis: false, align: TextAlign::Start };
    // 只在淡入/淡出的中间帧给标题建层：终态 1 与不建层同像素，固定围栏因此不会出现回归差异。
    let fade_title = title_opacity < 1.;
    if fade_title
    {
        l.push(DrawCommand::PushOpacity { opacity: title_opacity.clamp(0., 1.) });
    }
    // 标题文本右界与工具列相距 2 DIP（页面标题栏 gap 2），左界留 4（与组件标题同一内边距）。
    draw_label(Rect::new(r.x + 6., r.y + 2. + (track - height) / 2., (commands.x - r.x - 8.).max(0.), height), &label, &label_style, Some(crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_TITLE), &caption_width).emit(l);
    if fade_title
    {
        l.push(DrawCommand::PopOpacity);
    }
    l.push(DrawCommand::PushOpacity { opacity: commands_opacity });
    l.push_tagged(crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_COMMANDS, DrawCommand::PushClip { rect: commands });
    // 排序未启用时图标按页面 0.48 透明度显示；其余图标随主题文字色。
    let sort_ink = if style.sort == FenceSortMode::None { text.with_alpha(0.48) } else { text };
    let keys = [crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_COLLAPSE, crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_SORT, crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_LAYOUT];
    for (index, button) in fence_header_buttons(r, track).into_iter().enumerate()
    {
        // 按钮盒是点击表面：不把 16 DIP 图标墨迹当作热区。
        l.note_rounded_box(keys[index], button, 3.);
        let image = match index
        {
            0 => crate::native_ui::render::music_tile::collapse_icon(style.collapsed, text, scale),
            1 => crate::native_ui::render::music_tile::fence_sort_icon(sort_ink, scale),
            _ => crate::native_ui::render::music_tile::fence_layout_icon(style.list_layout, text, scale),
        };
        l.push(DrawCommand::Image { rect: Rect::new(button.x + 4., button.y + 4., 16., 16.), image });
    }
    l.push(DrawCommand::PopClip);
    l.push(DrawCommand::PopOpacity);
}

/// 把一段圆弧拆成折线点（每象限 12 段：半径 8 DIP 时弦高约 0.07 DIP，圆角外像素不被折线吃掉）。
fn push_arc(points: &mut Vec<(f32, f32)>, cx: f32, cy: f32, radius: f32, from: f32, to: f32)
{
    const STEPS: usize = 12;
    for step in 0..=STEPS
    {
        let angle = from + (to - from) * step as f32 / STEPS as f32;
        points.push((cx + radius * angle.cos(), cy + radius * angle.sin()));
    }
}

/// 圆角矩形轮廓（无切角时与 `FillRoundRect` 同形），供纹理/标题带按外壳形状裁剪。
fn rounded_outline(rect: Rect, radius: f32) -> Vec<(f32, f32)>
{
    use std::f32::consts::{FRAC_PI_2, PI};
    let (x0, y0, x1, y1) = (rect.x, rect.y, rect.right(), rect.bottom());
    let r = radius.min(rect.width / 2.).min(rect.height / 2.).max(0.);
    let mut points = Vec::with_capacity(32);
    push_arc(&mut points, x0 + r, y0 + r, r, PI, PI + FRAC_PI_2);
    push_arc(&mut points, x1 - r, y0 + r, r, PI + FRAC_PI_2, 2. * PI);
    push_arc(&mut points, x1 - r, y1 - r, r, 0., FRAC_PI_2);
    push_arc(&mut points, x0 + r, y1 - r, r, FRAC_PI_2, PI);
    points
}

/// 悬浮标题覆盖带：把外壳圆角轮廓裁进顶部标题带，圆角外不铺矩形底色。
pub(super) fn header_band(rect: Rect, header: f32, radius: f32, color: Color) -> DrawList
{
    let mut list = DrawList::new();
    let band = Rect::new(rect.x + 2., rect.y + 2., (rect.width - 4.).max(0.), header.max(0.));
    if band.width <= 0. || band.height <= 0.
    {
        return list;
    }
    let points = clip_polygon(&rounded_outline(rect, radius), band);
    if points.len() >= 3
    {
        list.push(DrawCommand::FillPolygon { points, color });
    }
    list
}

/// 把凸多边形裁到矩形内（Sutherland–Hodgman），让纹理线与标题带严格留在外壳形状里。
fn clip_polygon(points: &[(f32, f32)], rect: Rect) -> Vec<(f32, f32)>
{
    let mut output = points.to_vec();
    for edge in 0..4
    {
        if output.is_empty()
        {
            break;
        }
        let input = std::mem::take(&mut output);
        let inside = |point: (f32, f32)| match edge
        {
            0 => point.0 >= rect.x,
            1 => point.0 <= rect.right(),
            2 => point.1 >= rect.y,
            _ => point.1 <= rect.bottom(),
        };
        let crossing = |a: (f32, f32), b: (f32, f32)| -> (f32, f32) {
            match edge
            {
                0 => (rect.x, a.1 + (b.1 - a.1) * (rect.x - a.0) / (b.0 - a.0)),
                1 => (rect.right(), a.1 + (b.1 - a.1) * (rect.right() - a.0) / (b.0 - a.0)),
                2 => (a.0 + (b.0 - a.0) * (rect.y - a.1) / (b.1 - a.1), rect.y),
                _ => (a.0 + (b.0 - a.0) * (rect.bottom() - a.1) / (b.1 - a.1), rect.bottom()),
            }
        };
        for (index, current) in input.iter().copied().enumerate()
        {
            let previous = input[(index + input.len() - 1) % input.len()];
            match (inside(previous), inside(current))
            {
                (true, true) => output.push(current),
                (true, false) => output.push(crossing(previous, current)),
                (false, true) =>
                {
                    output.push(crossing(previous, current));
                    output.push(current);
                }
                (false, false) =>
                {}
            }
        }
    }
    output
}

/// 格子投影：预生成**真正做过高斯模糊的位图**，再用九宫格切片铺到格子四周。
///
/// 位图由（圆角、模糊半径、主题色）唯一确定，与格子尺寸无关：直边方向的模糊沿边恒定，
/// 所以「角块原样、边块单轴拉伸、中心块双轴拉伸」不会改变衰减，每帧只画 9 块（被环带裁成 12 块）。
/// 所有指令裁剪在格子边框盒外（上/下整条 + 左右两条），格子自身的半透明底不会透出一层投影底色；
/// `avoid` 是**所有**外壳格子的矩形，投影再被它扣掉：只留在壁纸区域，不进入任何格子的标题带或圆角缺口。
/// 调用方把所有格子的投影先铺完再画表面，相邻格子的标题与内容也保持在投影之上。
///
/// ponytail: 位图按 1 DIP = 1 像素生成，高 DPI 由 Direct2D 线性放大（模糊本来就软，放大不露台阶）；
/// 真机上若高缩放档显得过软，键里加 DPI 档重生成，或退化为按尺寸档预生成整张位图（尺寸档变化才重建）。
pub(super) fn shadow_commands(rect: Rect, radius: f32, color: Color, blur: f32, offset: f32, avoid: &[Rect]) -> DrawList
{
    let mut list = DrawList::new();
    let alpha = color.to_unit()[3].clamp(0., 1.);
    if alpha <= 0. || rect.width <= 0. || rect.height <= 0.
    {
        return list;
    }
    let spec = ShadowSpec::new(radius, blur); // 位图几何与切片线同源，绘制侧不另算一遍。
    let image = shadow_bitmap(spec, color);
    let shape = Rect::new(rect.x, rect.y + offset, rect.width, rect.height); // 投影形状按垂直偏移落位。
    let outer = Rect::new(shape.x - spec.pad, shape.y - spec.pad, shape.width + spec.pad * 2., shape.height + spec.pad * 2.); // 整张位图覆盖的范围。
    let reach = spec.pad + offset.abs(); // 四周裁剪带要盖住偏移后的模糊范围。
    // 上、下整条 + 左右两条拼成边框盒外的环；四条互不重叠，不会叠出更浓的边。
    let bands = [Rect::new(rect.x - reach, rect.y - reach, rect.width + reach * 2., reach), Rect::new(rect.x - reach, rect.bottom(), rect.width + reach * 2., reach), Rect::new(rect.x - reach, rect.y, reach, rect.height), Rect::new(rect.right(), rect.y, reach, rect.height)];
    // 位图比目标短时九宫格的角块会互相重叠，整张拉伸（只在小格子配大模糊时出现）。
    let slices = nine_slices(outer, spec.inset, spec.side as f32);
    for band in bands
    {
        if band.width <= 0. || band.height <= 0.
        {
            continue;
        }
        // 扣掉其它格子的矩形：半透明表面下的投影会透成标题带阴影，圆角缺口也会透出邻居投影。
        for piece in subtract_rects(band, avoid)
        {
            if piece.width <= 0. || piece.height <= 0.
            {
                continue;
            }
            list.push(DrawCommand::PushClip { rect: piece });
            if outer.width < spec.inset * 2. || outer.height < spec.inset * 2.
            {
                list.push(DrawCommand::Image { rect: outer, image: image.clone() });
            }
            else
            {
                for slice in slices
                {
                    if let Some((rect, source)) = slice_piece(slice, piece)
                    {
                        list.push(DrawCommand::ImageSlice { rect, image: image.clone(), source });
                    }
                }
            }
            list.push(DrawCommand::PopClip);
        }
    }
    list
}

/// 从 `rect` 里扣掉所有 `cuts`，返回互不重叠、正好覆盖「rect 减去 cuts」的矩形。
fn subtract_rects(rect: Rect, cuts: &[Rect]) -> Vec<Rect>
{
    let mut pieces = vec![rect];
    for cut in cuts
    {
        let mut next = Vec::with_capacity(pieces.len() + 3);
        for piece in pieces
        {
            let (left, top) = (piece.x.max(cut.x), piece.y.max(cut.y));
            let (right, bottom) = (piece.right().min(cut.right()), piece.bottom().min(cut.bottom()));
            if right <= left || bottom <= top
            {
                next.push(piece);
                continue;
            }
            if top > piece.y
            {
                next.push(Rect::new(piece.x, piece.y, piece.width, top - piece.y));
            }
            if bottom < piece.bottom()
            {
                next.push(Rect::new(piece.x, bottom, piece.width, piece.bottom() - bottom));
            }
            if left > piece.x
            {
                next.push(Rect::new(piece.x, top, left - piece.x, bottom - top));
            }
            if right < piece.right()
            {
                next.push(Rect::new(right, top, piece.right() - right, bottom - top));
            }
        }
        pieces = next;
    }
    pieces
}

/// 投影位图规格：只由（圆角、模糊半径）确定，与格子尺寸无关。
///
/// 位图 = 中心实心圆角矩形做一次可分离高斯模糊（`σ = 主题模糊半径 × 40% / 2`，与 CSS `box-shadow` 同口径，
/// 40% 是按用户反馈收窄后的比例），颜色与主题色 alpha 一起折进预乘像素，因此中心不透明度就是主题色 alpha。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ShadowSpec
{
    /// 位图边长（像素，同时覆盖同样多的 DIP）。
    pub side: u32,
    /// 形状（圆角矩形）到四个位图边的留白 = 2σ：位图边界不透明度约 1%，裁切处看不出直边。
    pub pad: f32,
    /// 九宫格切线与位图边的距离：离形状边 ≥ 3σ，拉伸方向上的横向变化已不足 1/255。
    pub inset: f32,
    /// 形状的圆角半径。
    pub radius: f32,
    /// 高斯标准差。
    pub sigma: f32,
}

impl ShadowSpec
{
    /// 由外壳圆角与主题模糊半径求位图几何。
    pub(super) fn new(radius: f32, blur: f32) -> Self
    {
        let sigma = (blur * SHADOW_RADIUS_SCALE * 0.5).clamp(0.5, 20.); // 上限 20 兜住位图尺寸与卷积成本，主题模糊半径正常远小于它。
        let pad = 2. * sigma; // 位图外扩 2σ：与主题「模糊半径」的视觉外扩一致，边界不透明度约 1%，看不出直边。
        let radius = radius.max(0.);
        let inset = pad + radius.max(3. * sigma); // 同时盖住圆角圆弧与 3σ 的横向衰减。
        Self { side: (inset * 2. + 4.).ceil() as u32, pad, inset, radius, sigma }
    }
}

/// 用户反馈投影半径与模糊偏大：σ 与位图外扩缩到主题值的 40%，叠满 alpha 与垂直偏移保持不变。
const SHADOW_RADIUS_SCALE: f32 = 0.4;

/// 九宫格中的一格：目标矩形（DIP）与对应的源矩形（位图像素）。
#[derive(Clone, Copy, Debug)]
pub(super) struct ShadowSlice
{
    pub dst: Rect,
    pub src: Rect,
}

/// 九宫格切片：四角 1:1、上下边横向拉伸、左右边纵向拉伸、中心双轴拉伸。
pub(super) fn nine_slices(outer: Rect, inset: f32, side: f32) -> [ShadowSlice; 9]
{
    let inset = inset.min(outer.width / 2.).min(outer.height / 2.);
    let columns = [outer.x, outer.x + inset, outer.right() - inset, outer.right()];
    let rows = [outer.y, outer.y + inset, outer.bottom() - inset, outer.bottom()];
    let source_columns = [0., inset, side - inset, side];
    let source_rows = [0., inset, side - inset, side];
    std::array::from_fn(|index| {
        let (row, column) = (index / 3, index % 3);
        ShadowSlice { dst: Rect::new(columns[column], rows[row], columns[column + 1] - columns[column], rows[row + 1] - rows[row]), src: Rect::new(source_columns[column], source_rows[row], source_columns[column + 1] - source_columns[column], source_rows[row + 1] - source_rows[row]) }
    })
}

/// 把一格与裁剪带求交，交集按比例映射回源矩形（不重叠、不重采样，同一像素只画一次）。
fn slice_piece(slice: ShadowSlice, band: Rect) -> Option<(Rect, Rect)>
{
    let left = slice.dst.x.max(band.x);
    let top = slice.dst.y.max(band.y);
    let right = slice.dst.right().min(band.right());
    let bottom = slice.dst.bottom().min(band.bottom());
    if right <= left || bottom <= top || slice.dst.width <= 0. || slice.dst.height <= 0.
    {
        return None;
    }
    let scale_x = slice.src.width / slice.dst.width;
    let scale_y = slice.src.height / slice.dst.height;
    let dst = Rect::new(left, top, right - left, bottom - top);
    let src = Rect::new(slice.src.x + (left - slice.dst.x) * scale_x, slice.src.y + (top - slice.dst.y) * scale_y, dst.width * scale_x, dst.height * scale_y);
    Some((dst, src))
}

/// 投影位图缓存：主题与尺寸档本来很少，超出整体清空（与 painter 位图缓存同一策略）。
static SHADOW_CACHE: std::sync::Mutex<Vec<((u32, u32, u32), ImageRef)>> = std::sync::Mutex::new(Vec::new());
const MAX_SHADOWS: usize = 8;

/// 取（或生成）投影位图：同一份（圆角、模糊半径、颜色）只生成一次，主题切换才换键。
pub(super) fn shadow_bitmap(spec: ShadowSpec, color: Color) -> ImageRef
{
    let key = (spec.inset.to_bits(), spec.side, color.0); // 规格 + 颜色即键：主题参数变了才重建。
    let mut cache = SHADOW_CACHE.lock().unwrap_or_else(|error| error.into_inner());
    if let Some((_, image)) = cache.iter().find(|(cached, _)| *cached == key)
    {
        return image.clone();
    }
    let image = ImageRef::new(std::sync::Arc::new(build_shadow(spec, color)));
    if cache.len() >= MAX_SHADOWS
    {
        cache.clear();
    }
    cache.push((key, image.clone()));
    image
}

/// 一次性生成投影位图：掩码 → 横/纵两遍高斯 → 预乘 BGRA。
fn build_shadow(spec: ShadowSpec, color: Color) -> crate::backend::platform::windows::shell_image::ShellImage
{
    let side = spec.side as usize;
    let shape = Rect::new(spec.pad, spec.pad, side as f32 - spec.pad * 2., side as f32 - spec.pad * 2.);
    let radius = spec.radius.min(shape.width.min(shape.height) / 2.);
    // 掩码：圆角矩形的有符号距离 ≤ 0 记为实心；模糊本来就会抹平一像素的台阶，不必超采样。
    let mut mask = vec![0f32; side * side];
    let (half_width, half_height) = (shape.width / 2. - radius, shape.height / 2. - radius);
    for y in 0..side
    {
        for x in 0..side
        {
            let dx = (x as f32 + 0.5 - shape.x - shape.width / 2.).abs() - half_width;
            let dy = (y as f32 + 0.5 - shape.y - shape.height / 2.).abs() - half_height;
            if dx.max(0.).hypot(dy.max(0.)) + dx.max(dy).min(0.) - radius <= 0.
            {
                mask[y * side + x] = 1.;
            }
        }
    }
    let kernel = gaussian_kernel(spec.sigma);
    let mut blurred = blur_axis(&mask, side, &kernel, true);
    blurred = blur_axis(&blurred, side, &kernel, false);
    let [red, green, blue, alpha] = color.to_unit();
    let mut bgra = vec![0u8; side * side * 4];
    for (pixel, coverage) in bgra.chunks_exact_mut(4).zip(blurred)
    {
        let level = coverage.clamp(0., 1.) * alpha; // 预乘后的 alpha = 主题色 alpha × 模糊覆盖。
        pixel[0] = (blue * level * 255.).round().min(255.) as u8;
        pixel[1] = (green * level * 255.).round().min(255.) as u8;
        pixel[2] = (red * level * 255.).round().min(255.) as u8;
        pixel[3] = (level * 255.).round().min(255.) as u8;
    }
    crate::backend::platform::windows::shell_image::ShellImage { width: side as i32, height: side as i32, bgra, data_url: String::new() }
}

/// 归一化一维高斯核，半径 3σ（更远的权重不足千分之一）。
fn gaussian_kernel(sigma: f32) -> Vec<f32>
{
    let radius = (3. * sigma).ceil() as usize;
    let mut kernel: Vec<f32> = (0..=radius * 2)
        .map(|index| {
            let offset = index as f32 - radius as f32;
            (-(offset * offset) / (2. * sigma * sigma)).exp()
        })
        .collect();
    let sum: f32 = kernel.iter().sum();
    kernel.iter_mut().for_each(|weight| *weight /= sum);
    kernel
}

/// 单轴卷积：越界按 0 取样——位图边界本来就在形状外 2σ，那里几乎没有覆盖。
fn blur_axis(source: &[f32], side: usize, kernel: &[f32], horizontal: bool) -> Vec<f32>
{
    let radius = kernel.len() / 2;
    let mut output = vec![0f32; source.len()];
    for y in 0..side
    {
        for x in 0..side
        {
            let mut sum = 0.;
            for (index, weight) in kernel.iter().enumerate()
            {
                let offset = index as isize - radius as isize;
                let sample = if horizontal { x as isize + offset } else { y as isize + offset };
                if sample < 0 || sample >= side as isize
                {
                    continue;
                }
                let source_index = if horizontal { y * side + sample as usize } else { sample as usize * side + x };
                sum += weight * source[source_index];
            }
            output[y * side + x] = sum;
        }
    }
    output
}

use crate::native_ui::render::focus_bar::{BarSlot, RowBar, ScreenMotion};
use std::time::Instant;
use super::shell::{Companion, header_commands_opacity};
use super::*;
use crate::native_ui::render::ui_params::UiParams;

/// 块的布局半：身份、矩形、成员、动作、优先级与裁剪框；命中与绘制顺序都只依赖这些字段。
#[derive(Clone)]
pub(in crate::native_ui::render) struct BlockLayout
{
    pub id: String,
    pub kind: crate::native_ui::render::input::TargetKind,
    pub rect: Rect,                   // 绘制矩形（未裁剪）。
    pub header: f32,                  // 标题轨道高度，0 表示没有标题轨道。
    pub members: Vec<(String, Rect)>, // 成员绘制矩形（未裁剪）。
    pub actions: Vec<(String, Rect)>, // 插件声明的动作区（已按内容盒平移并裁剪，未裁到视口）。
    pub content_clip: Option<Rect>,   // 围栏内容框；命中用它裁成员。
    pub priority: i32,                // 与前端 `data-hit-priority` 一致的优先级。
    pub z: i32,                       // 与前端计算的 z-index 一致的层级。
    /// 组件类型 id：`ui` 参数按键覆盖外壳圆角与投影；围栏/门户为 `None`。
    pub component_id: Option<String>,
}

/// 绘制与命中共用的块：`order` 只在 [`scene_blocks`] 里算一次，绘制顺序与命中优先级都来自它的布局半。
#[derive(Clone)]
pub(in crate::native_ui::render) struct Block
{
    /// 布局半：矩形、成员、动作、优先级与裁剪。
    pub layout: BlockLayout,
    /// 绘制半：该块的绘制指令。
    pub list: DrawList,
    /// 只缓存叠加位置和内容，透明度与宽度在取出副本后采样。
    row_bar: Option<RowBar>,
    header_overlay: Option<HeaderOverlay>,
}

#[derive(Clone)]
enum HeaderOverlay
{
    Commands,
    Floating { label: String, companion: Option<Companion>, pinned: bool, collapsed: bool },
}

impl std::ops::Deref for Block
{
    type Target = BlockLayout;
    fn deref(&self) -> &Self::Target { &self.layout }
}

impl std::ops::DerefMut for Block
{
    fn deref_mut(&mut self) -> &mut Self::Target { &mut self.layout }
}

/// 逐块复用的场景缓存：全局输入不变时，未变的内容块直接复用上一帧的绘制列表。
#[derive(Default)]
pub(in crate::native_ui::render) struct SceneCache
{
    /// 全局输入：场景修订、显示器几何、焦点与悬停临时展开；任一变化整屏重装。
    revision: u64,
    focus: Option<String>,
    geometry: Option<HostGeometry>,
    expanded: Option<String>,
    /// 块身份 → (内容指纹, 块)。
    blocks: std::collections::HashMap<String, (u64, Block)>,
    fence_rows: std::collections::HashMap<String, FenceRows>,
    /// 诊断计数：本帧真正重建/复用的内容块数。
    pub rebuilt: u64,
    pub reused: u64,
    /// 每屏 UI 参数快照：自带设置/主题/调参三指纹，变化时内部重建并让块缓存失效。
    params: crate::native_ui::render::ui_params::UiParamsCache,
}

impl SceneCache
{
    /// 开始一帧：全局输入直接比较（不做序列化）；不一致就整屏重装。返回缓存是否仍可用。
    fn begin(&mut self, s: &WorkspaceSnapshot, g: HostGeometry, focus: Option<&str>, expanded: Option<&str>, p: &ApplicationPreferences) -> bool
    {
        let params_changed = self.params.sync(p);
        let reusable = self.revision == s.revision && self.geometry == Some(g) && self.focus.as_deref() == focus && self.expanded.as_deref() == expanded && !params_changed;
        self.revision = s.revision;
        self.focus = focus.map(str::to_string);
        self.geometry = Some(g);
        self.expanded = expanded.map(str::to_string);
        if !reusable
        {
            self.blocks.clear();
            self.fence_rows.clear();
        }
        self.rebuilt = 0;
        self.reused = 0;
        reusable
    }

    /// 清空缓存：偏好/主题变化后由宿主调用，不靠每帧序列化比对。
    pub(in crate::native_ui::render) fn clear(&mut self)
    {
        self.revision = u64::MAX;
        self.blocks.clear();
        self.fence_rows.clear();
    }

    /// 同步参数快照：三指纹变化时重建参数并整屏失效，外部调用方只需传当前偏好并标脏。
    pub(in crate::native_ui::render) fn sync_params(&mut self, p: &ApplicationPreferences) -> bool
    {
        let changed = self.params.sync(p);
        if changed
        {
            self.clear();
        }
        changed
    }

    /// 本屏参数只读快照（克隆共享读取记录）：绘制、命中与调参浮层按需读取。
    pub(in crate::native_ui::render) fn params(&self) -> UiParams { self.params.snapshot() }
}

/// 内容块各自的脏来源指纹：只有它变化时才重建对应块。
#[derive(Clone, Default)]
pub(in crate::native_ui::render) struct BlockKeys
{
    pub music: u64,
    pub clock: u64,
    pub weather: std::collections::HashMap<String, u64>,
    pub collect: std::collections::HashMap<String, u64>,
    pub portal: std::collections::HashMap<String, u64>,
    pub fence_scroll_hover: Option<String>,
    pub fence_scroll_pressed: Option<String>,
    /// 标准字号/角色差值指纹（含设置层 fontOffset；主题/调参层由 SceneCache 参数指纹整屏失效）。
    pub typography: u64,
    /// 阶段 0 字体代次原始序值：字体源变化时块指纹必须不同。
    pub font_generation: u64,
}

impl BlockKeys
{
    /// 组件块的内容指纹：只给已知脏来源的块缓存键；插件与未识别组件一律 `None`（不缓存，保守重建）。
    fn component(&self, component_id: &str, instance: &str) -> Option<u64>
    {
        match component_id
        {
            "official.music-control" => Some(self.music),
            "official.local-clock" => Some(self.clock),
            "official.weather" => self.weather.get(instance).copied(),
            "official.collect-box" => self.collect.get(instance).copied(),
            _ => None,
        }
    }
}

/// 文字和图标仍在上层，hover 不改变命中几何。
const ITEM_SURFACE_RADIUS: f32 = 3.;

#[cfg(test)]
fn draw_item_hover(list: &mut DrawList, rect: Rect, color: Color, selected: bool)
{
    list.push(DrawCommand::FillRoundRect { rect, radius: ITEM_SURFACE_RADIUS, color: color.with_alpha(0.18) });
    // 选中描边会覆盖同一项目外缘；别先在相同曲面叠一条悬停描边。
    if !selected
    {
        list.push(item_outline(rect, 1., color.with_alpha(0.35)));
    }
}

/// 行底提亮：主题声明中性行底（selection.style=wash）时用正文色 8/12/16% 提亮，否则沿用强调色 18%。
fn item_wash(text: Color, accent: Color, wash: bool, selected: bool, hovered: bool) -> Color
{
    if wash
    {
        let alpha = match (selected, hovered)
        {
            (true, true) => 0.16,
            (true, false) => 0.12,
            (false, _) => 0.08,
        };
        text.with_alpha(alpha)
    }
    else
    {
        accent.with_alpha(0.18)
    }
}

/// 桌面项目与行条目的悬停/选中行底。中性行底模式配发丝边；默认模式沿用强调色 18% 底 + 35% 悬停描边，
/// 选中项的 2px 强调色描边仍由收尾统一追加（只画一次）。
fn draw_item_state(list: &mut DrawList, rect: Rect, text: Color, border: Color, accent: Color, selected: bool, hovered: bool, wash: bool)
{
    if !(hovered || selected)
    {
        return;
    }
    if wash
    {
        list.push(DrawCommand::FillRoundRect { rect, radius: ITEM_SURFACE_RADIUS, color: item_wash(text, accent, true, selected, hovered) });
        list.push(item_outline(rect, 1., border));
    }
    else if hovered
    {
        list.push(DrawCommand::FillRoundRect { rect, radius: ITEM_SURFACE_RADIUS, color: accent.with_alpha(0.18) });
        if !selected
        {
            list.push(item_outline(rect, 1., accent.with_alpha(0.35)));
        }
    }
}

fn item_outline(rect: Rect, width: f32, color: Color) -> DrawCommand { stroke_inside(rect, ITEM_SURFACE_RADIUS, width, color) }

/// 外缘取与底色相同的盒：Direct2D 描边以路径为中心，路径只退入半个线宽。
fn stroke_inside(rect: Rect, radius: f32, width: f32, color: Color) -> DrawCommand
{
    let inset = width / 2.;
    DrawCommand::StrokeRoundRect { rect: Rect::new(rect.x + inset, rect.y + inset, (rect.width - width).max(0.), (rect.height - width).max(0.)), radius: (radius - inset).max(0.), width, color }
}

/// 与 `.desktop-tile` 的 `FENCE_Z_INDEX_BASE` 一致的层级基数（围栏与门户都用它）。
const TILE_Z_BASE: i32 = 1000;
/// 各侧已存在的成员内距与围栏外框内缩，同时用于最小宽度。
pub(super) const FENCE_GRID_PAD: f32 = 8.;
pub(super) const FENCE_VIEWPORT_INSET: f32 = 2.;

/// 围栏成员网格的列数与尺寸：绘制与滚轮共用同一份换算，避免两处各算一套导致滚动上限对不上。
pub(in crate::native_ui::render) struct FenceGrid
{
    /// 每行列数（至少 1）。
    pub columns: usize,
    /// 单格宽高。
    pub width: f32,
    pub height: f32,
    /// 列/行间距。
    pub column_gap: f32,
    pub row_gap: f32,
    /// 内容总高（含上下各 8 DIP 内边距）；滚动上限 = 它减内容框高。
    pub content_height: f32,
}

/// 按布局方式与成员数算围栏网格；与旧页面 `.fence__items` 的 auto-fill 规则同口径。
pub(in crate::native_ui::render) fn fence_grid(p: &ApplicationPreferences, clip_width: f32, mode: FenceLayoutMode, count: usize) -> FenceGrid
{
    let grid = p.fence_grid;
    let padding = 2. * FENCE_GRID_PAD;
    let (width, height, column_gap, row_gap) = match mode
    {
        FenceLayoutMode::Tile => (grid.width as f32, grid.height as f32, grid.column_gap as f32, grid.row_gap as f32),
        FenceLayoutMode::List => ((clip_width - padding).max(0.), 46., 0., 4.),
    };
    let columns = (((clip_width - padding + column_gap) / (width + column_gap).max(1.)).floor() as usize).max(1);
    let rows = count.div_ceil(columns);
    let content_height = if rows == 0 { 0. } else { padding + rows as f32 * height + (rows - 1) as f32 * row_gap };
    FenceGrid { columns, width, height, column_gap, row_gap, content_height }
}

/// 围栏滚动/绘制共同使用的内容视口，坐标都以桌面宿主为原点。
pub(in crate::native_ui::render) fn fence_viewport(r: Rect, header: f32) -> Rect
{
    let inset = FENCE_VIEWPORT_INSET;
    Rect::new(r.x + inset, r.y + inset + header, (r.width - 2. * inset).max(0.), (r.height - header - 2. * inset).max(0.))
}

/// 有效滚动偏移：成员被移走后内容收缩，旧偏移可能超出上限；绘制与命中都用同一个钳过的值。
pub(in crate::native_ui::render) fn fence_scroll_top(p: &ApplicationPreferences, fence: &crate::contracts::FenceSnapshot, clip: Rect) -> f32
{
    let grid = fence_grid(p, clip.width, fence.layout_mode, fence.members.len());
    (fence.scroll_top as f32).clamp(0., (grid.content_height - clip.height).max(0.))
}

/// 成员网格决定溢出，滚轮和覆盖式滑块共享同一个上限。
pub(in crate::native_ui::render) fn fence_scrollbar(p: &ApplicationPreferences, fence: &crate::contracts::FenceSnapshot, clip: Rect) -> Option<crate::native_ui::render::input::VerticalScrollbar>
{
    let grid = fence_grid(p, clip.width, fence.layout_mode, fence.members.len());
    crate::native_ui::render::input::VerticalScrollbar::new(clip, grid.content_height - clip.height, fence_scroll_top(p, fence, clip))
}

/// 仅缓存可见行。成员顺序由 SceneCache 的场景修订负责，临时滚动和缩放分别比较偏移与视口。
#[derive(Default)]
struct FenceRows
{
    /// 视口、布局、滚动、字号行盒、字体代次与文字色：任一变化都重排/重画成员行。
    geometry: Option<(Rect, FenceLayoutMode, u64, f32, f32, u64, u32)>,
    images: Option<(usize, u64)>,
    rows: Vec<(usize, Rect, DrawList)>,
    #[cfg(test)]
    records: usize,
}

impl FenceRows
{
    fn prepare(&mut self, fence: &crate::contracts::FenceSnapshot, p: &ApplicationPreferences, clip: Rect, text: Color, thumbs: Option<&Thumbs>, face: &ItemNameFace)
    {
        let scroll = fence_scroll_top(p, fence, clip); // 内容收缩后旧偏移不沿用，否则会空出一行。
        let generation = crate::native_ui::render::text_metrics::current_generation().raw();
        let geometry = (clip, fence.layout_mode, u64::from(scroll.to_bits()), face.size, face.line, generation, text.0);
        let moved = self.geometry != Some(geometry);
        if moved
        {
            self.geometry = Some(geometry);
            self.rows.clear();
            let grid = fence_grid(p, clip.width, fence.layout_mode, fence.members.len());
            let first = ((scroll / (grid.height + grid.row_gap).max(1.)).floor() as usize).saturating_sub(1).saturating_mul(grid.columns);
            for index in first.min(fence.members.len())..fence.members.len()
            {
                let rect = Rect::new(clip.x + FENCE_GRID_PAD + (index % grid.columns) as f32 * (grid.width + grid.column_gap), clip.y + FENCE_GRID_PAD + (index / grid.columns) as f32 * (grid.height + grid.row_gap) - scroll, grid.width, grid.height);
                if rect.y >= clip.bottom()
                {
                    break;
                }
                if rect.bottom() > clip.y
                {
                    self.rows.push((index, rect, DrawList::new()));
                }
            }
        }
        let images = thumbs.map(|thumbs| (thumbs as *const Thumbs as usize, thumbs.settled()));
        if moved || images != self.images
        {
            self.images = images;
            for (index, rect, list) in &mut self.rows
            {
                *list = DrawList::new();
                draw_item_keyed(list, &fence.members[*index], *rect, fence.layout_mode == FenceLayoutMode::List, text, false, thumbs, Some((crate::native_ui::render::geometry_dump::keys::FENCE_ITEM_IMAGE, crate::native_ui::render::geometry_dump::keys::FENCE_ITEM_NAME)), face);
                #[cfg(test)]
                {
                    self.records += 1;
                }
            }
        }
    }
}

/// 生成该显示器上的全部块，并**按绘制顺序**返回（层级低 → 高）。
///
/// 唯一排序点：`(z, priority)` 稳定升序。绘制按这个 Vec 顺序拼指令，命中按它的**逆序**查找，
/// 所以「谁画在上面」与「谁先被点到」永远一致（同层门户在组件之后画 ⇒ 门户先命中）。
/// 焦点块整体移到末尾：内容与边框一起上移，命中也随之最先命中焦点块。
/// 静态场景装配唯一入口：可选标题态、动态内容、缩略图、插件帧、参数快照都由调用方按需传入；
/// 宿主绘制与命中使用同一份每屏参数快照，静态夹具与命中重建显式传入 `UiParams::load`。
pub(in crate::native_ui::render) fn scene_blocks(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, content: Option<&crate::native_ui::render::content::Content>, titles: Option<&crate::native_ui::render::headers::HeaderCommands>, thumbs: Option<&Thumbs>, plugins: Option<&PluginTiles>, focus: Option<&str>, params: &UiParams) -> Vec<Block> { scene_blocks_with_music(s, p, id, g, content, titles, thumbs, plugins, focus, &[], None, params, &mut Default::default(), std::time::Instant::now()) }

/// 只有正在呈现的常驻帧提供采样器；诊断与命中重建不能推进动效状态。
pub(in crate::native_ui::render) type MusicPainter<'a> = dyn FnMut(&str, &crate::native_ui::render::music_tile::MusicLayout, Color, Color) -> (DrawList, [Rect; 3]) + 'a;

/// 一帧场景组装所需的全部输入；只在本轮有效，按「这一帧画什么、带哪些运行态」成束传递。
struct SceneFrame<'a, 'm: 'a>
{
    motion: &'a mut ScreenMotion,
    now: Instant,
    scene: &'a WorkspaceSnapshot,
    prefs: &'a ApplicationPreferences,
    monitor: &'a str,
    geometry: HostGeometry,
    content: Option<&'a crate::native_ui::render::content::Content>,
    titles: Option<&'a crate::native_ui::render::headers::HeaderCommands>,
    thumbs: Option<&'a Thumbs>,
    plugins: Option<&'a PluginTiles>,
    focus: Option<&'a str>,
    sample: Option<&'a mut MusicPainter<'m>>,
    cache: Option<&'a mut SceneCache>,
    keys: Option<&'a BlockKeys>,
    live: Option<(&'a str, crate::contracts::WorkspaceRect)>,
    hover: Option<&'a str>,
    selected: &'a [String],
    params: &'a UiParams,
}

fn scene_blocks_with_music(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, content: Option<&crate::native_ui::render::content::Content>, titles: Option<&crate::native_ui::render::headers::HeaderCommands>, thumbs: Option<&Thumbs>, plugins: Option<&PluginTiles>, focus: Option<&str>, selected: &[String], sample: Option<&mut MusicPainter<'_>>, params: &UiParams, motion: &mut ScreenMotion, now: Instant) -> Vec<Block> { scene_blocks_impl(SceneFrame { motion, now, scene: s, prefs: p, monitor: id, geometry: g, content, titles, thumbs, plugins, focus, sample, cache: None, keys: None, live: None, hover: None, selected, params }) }

/// 逐块复用入口：全局输入不变时，内容块按各自脏来源指纹决定重建还是复用（仅测试直接使用）。
#[cfg(test)]
pub(in crate::native_ui::render) fn scene_blocks_cached(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, content: Option<&crate::native_ui::render::content::Content>, thumbs: Option<&Thumbs>, plugins: Option<&PluginTiles>, focus: Option<&str>, expanded: Option<&str>, sample: Option<&mut MusicPainter<'_>>, cache: &mut SceneCache, keys: &BlockKeys, live: Option<(&str, crate::contracts::WorkspaceRect)>, hover: Option<&str>) -> Vec<Block> { scene_blocks_cached_inner(s, p, id, g, content, None, thumbs, plugins, focus, expanded, sample, cache, keys, live, hover, &[], &mut Default::default(), std::time::Instant::now()) }

/// 逐块复用入口的共用实现：块缓存重建或调参版本变化时换一份参数快照，块与快照同生命周期。
#[allow(clippy::too_many_arguments)]
fn scene_blocks_cached_inner(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, content: Option<&crate::native_ui::render::content::Content>, titles: Option<&crate::native_ui::render::headers::HeaderCommands>, thumbs: Option<&Thumbs>, plugins: Option<&PluginTiles>, focus: Option<&str>, expanded: Option<&str>, sample: Option<&mut MusicPainter<'_>>, cache: &mut SceneCache, keys: &BlockKeys, live: Option<(&str, crate::contracts::WorkspaceRect)>, hover: Option<&str>, selected: &[String], motion: &mut ScreenMotion, now: Instant) -> Vec<Block>
{
    let _ = cache.begin(s, g, focus, expanded, p);
    let params = cache.params.snapshot();
    scene_blocks_impl(SceneFrame { motion, now, scene: s, prefs: p, monitor: id, geometry: g, content, titles, thumbs, plugins, focus, sample, cache: Some(cache), keys: Some(keys), live, hover, selected, params: &params })
}

fn scene_blocks_impl(frame: SceneFrame<'_, '_>) -> Vec<Block>
{
    let SceneFrame { motion, now, scene: s, prefs: p, monitor: id, geometry: g, content, titles, thumbs, plugins, focus, mut sample, mut cache, keys, live, hover, selected, params } = frame;
    if let Some(state) = cache.as_mut()
    {
        state.rebuilt = 0;
        state.reused = 0;
    }
    use crate::native_ui::render::input::TargetKind;
    // 原生主题：项目名称文字色与阴影取自主题数据（外壳三色、圆角与装饰由 `shell_with_commands` 自己解析）。
    let theme = crate::native_ui::render::theme::resolve(p);
    let text = theme.palette.resolve_name("--fence-text").unwrap_or(Color(0xe8eff0ff));
    let border = theme.palette.resolve_name("--fence-border").unwrap_or(text);
    let accent = theme.palette.resolve_name("--color-focus").unwrap_or(text);
    let item_shadow = theme.item_text_shadow;
    // 名称角色字号按当前偏好解析一次：未归类项用 DesktopItemName，围栏成员用 FenceMemberName（默认均为标准−1）。
    let item_name_face = ItemNameFace::resolve(p, crate::native_ui::render::typography::Role::DesktopItemName);
    let member_name_face = ItemNameFace::resolve(p, crate::native_ui::render::typography::Role::FenceMemberName);
    // 字体指纹与标题/名称共用同一全局混入：字号或字体代次变化时旧内容块不能沿用。
    let font_mix = keys.map_or(0, |keys| keys.typography ^ keys.font_generation);
    let mut blocks: Vec<Block> = Vec::new();
    // 外壳与绘制同源：几何、颜色与标题文字都取自 `shell_with_commands`。
    for item in &s.unclassified_items
    {
        if item.projection_monitor_id.as_deref().unwrap_or(&item.monitor_id) != id
        {
            continue;
        }
        let pt = item.projection_monitor_id.as_ref().and(item.projection_position).unwrap_or(item.position);
        let rect = local_rect(WorkspaceRect { left: pt.left, top: pt.top, width: p.desktop_grid.width.into(), height: p.desktop_grid.height.into() }, g, None);
        let mut l = DrawList::new();
        // 未归类项目直接落在壁纸上：图像 + 带阴影的名称（规范要求阴影保证可读性）。
        let hot = hover == Some(item.stable_reference.as_str());
        let picked = selected.iter().any(|id| id == &item.stable_reference);
        if hot || picked
        {
            draw_item_state(&mut l, rect, text, border, accent, picked, hot, theme.decor.selection_wash);
        }
        draw_item(&mut l, &item.stable_reference, rect, false, text, item_shadow, thumbs, &item_name_face);
        // 未归类桌面项始终铺在格子下层：层级键单独分一层，不让持久 zIndex 越过任何格子。
        blocks.push(Block { row_bar: None, header_overlay: None, layout: BlockLayout { id: item.stable_reference.clone(), kind: TargetKind::Item, rect, header: 0., members: Vec::new(), actions: Vec::new(), content_clip: None, priority: 70, z: item.z_index as i32, component_id: None }, list: l });
    }
    for f in &s.fences
    {
        if f.projection_monitor_id.as_deref().unwrap_or(&f.monitor_id) != id
        {
            continue;
        }
        let a = s.tile_appearances.get(&format!("fence:{}", f.id));
        let collapsed = a.map_or(f.collapsed, |a| a.collapsed);
        // 手势期的围栏用临时边界排版：拖边过程中成员网格按新尺寸实时重排，释放才写回持久布局。
        let live_bounds = live.filter(|(live_id, _)| *live_id == f.id).map(|(_, bounds)| bounds);
        // 围栏标题角色快照：固定外壳/收起高度/悬浮覆盖标题轨道与字号全部取它。
        let title_face = FenceTitleFace::resolve(p, params);
        // 固定按钮偏好时工具列常显；其余跟随标题悬停轨道，展开态保持透明。
        let commands_opacity = Some(
            if a.is_some_and(|a| a.button_mode != Default::default())
            {
                1.
            }
            else
            {
                titles.map_or(0., |titles| titles.opacity(&f.id))
            },
        );
        let (mut l, r, header) = shell_with_commands(p, g, live_bounds.unwrap_or_else(|| f.projection_monitor_id.as_ref().and(f.projection_bounds).unwrap_or(f.bounds)), &f.title, a, collapsed, title_face.closed_height(), None, commands_opacity, None, 76.0, Some(FenceHeaderStyle { collapsed, sort: f.sort_mode, list_layout: f.layout_mode == FenceLayoutMode::List }), false, focus == Some(f.id.as_str()), "fence", params);
        let mut members: Vec<(String, Rect)> = Vec::new();
        let mut actions = Vec::new();
        let mut content_clip = None;
        if !collapsed && r.height > header + 4.
        {
            let clip = fence_viewport(r, header);
            content_clip = Some(clip);
            // 围栏内容框就是清单里的「成员网格」。
            l.note_box(crate::native_ui::render::geometry_dump::keys::FENCE_ITEMS, clip);
            l.push(DrawCommand::PushClip { rect: clip });
            let cached = cache.is_some();
            let mut scratch = FenceRows::default();
            let rows = cache.as_deref_mut().map_or(&mut scratch, |cache| cache.fence_rows.entry(f.id.clone()).or_default());
            rows.prepare(f, p, clip, text, thumbs, &member_name_face);
            let wash = theme.decor.selection_wash;
            for (index, rect, commands) in &rows.rows
            {
                let member = &f.members[*index];
                let hot = hover == Some(member.as_str());
                let picked = selected.iter().any(|id| id == member);
                if cached
                {
                    // 悬停/选中只改两条固定槽的颜色，不插删指令，避免中间行失去差分对齐。
                    let (fill, stroke) = if wash
                    {
                        if hot || picked
                        {
                            (item_wash(text, accent, true, picked, hot), border)
                        }
                        else
                        {
                            (Color::TRANSPARENT, Color::TRANSPARENT)
                        }
                    }
                    else if hot
                    {
                        (accent.with_alpha(0.18), if picked { Color::TRANSPARENT } else { accent.with_alpha(0.35) })
                    }
                    else
                    {
                        (Color::TRANSPARENT, Color::TRANSPARENT)
                    };
                    l.push(DrawCommand::FillRoundRect { rect: *rect, radius: ITEM_SURFACE_RADIUS, color: fill });
                    l.push(item_outline(*rect, 1., stroke));
                }
                else
                {
                    draw_item_state(&mut l, *rect, text, border, accent, picked, hot, wash);
                }
                l.note_box(crate::native_ui::render::geometry_dump::keys::FENCE_ITEM, *rect);
                l.append(commands);
                members.push((member.clone(), *rect));
            }
            if let Some(bar) = fence_scrollbar(p, f, clip)
            {
                actions.push((crate::native_ui::render::input::FENCE_SCROLLBAR_ACTION.into(), bar.track));
                bar.draw(&mut l, text, keys.is_some_and(|keys| keys.fence_scroll_hover.as_deref() == Some(f.id.as_str())), keys.is_some_and(|keys| keys.fence_scroll_pressed.as_deref() == Some(f.id.as_str())));
            }
            l.push(DrawCommand::PopClip);
        }
        // 悬浮标题围栏没有布局标题轨道：工具列悬停时临时覆盖在内容顶部同一角色轨道（13 基线 28 DIP），内容不动。
        if header == 0. && titles.is_some_and(|titles| titles.presented(&f.id))
        {
            l.append(&super::shell::header_band(r, title_face.track, p.corner_radius.min(8) as f32, theme.palette.resolve_name("--fence-surface").unwrap_or(Color(0x20262894))));
            let label = a.and_then(|a| a.title.as_deref()).unwrap_or(&f.title).to_string();
            // 悬浮标题只取原始轨道：固定按钮偏好只让命令组常显 1，标题仍按 200ms 轨道淡入淡出。
            let title_opacity = titles.map_or(0., |titles| titles.opacity(&f.id));
            let title_weight = params.len_scoped("fence", "title.fontWeight", theme.decor.title_weight.unwrap_or(650) as f32, 100., 900.) as u16;
            draw_fence_header(&mut l, r, title_face.track, label, title_face.size, title_weight, text, commands_opacity.unwrap_or(0.), title_opacity, FenceHeaderStyle { collapsed, sort: f.sort_mode, list_layout: f.layout_mode == FenceLayoutMode::List }, g.dpi.scale());
        }
        // 围栏本体：`1000 + 持久 z`、优先级 50。
        blocks.push(Block { row_bar: None, header_overlay: None, layout: BlockLayout { id: f.id.clone(), kind: TargetKind::Fence, rect: r, header, members, actions, content_clip, priority: 50, z: TILE_Z_BASE + f.z_index as i32, component_id: None }, list: l });
    }
    for c in &s.components
    {
        if c.projection_monitor_id.as_deref().unwrap_or(&c.monitor_id) != id
        {
            continue;
        }
        let Some((label, enabled)) = component_view(p, &c.component_id)
        else
        {
            continue;
        };
        if !enabled
        {
            continue;
        }
        // 内容块逐块复用：块指纹没变就直接用上一帧的绘制列表，不重跑该功能区的构造。
        // 手势期的格子用临时边界排版：跳过缓存读写，否则会复用到旧尺寸的块。
        let live_bounds = live.filter(|(live_id, _)| *live_id == c.instance_id).map(|(_, bounds)| bounds);
        let block_key = keys
            .and_then(|keys| keys.component(&c.component_id, &c.instance_id))
            .map(|key| {
                let key = key.wrapping_add(font_mix);
                // 音乐块按实例代次区分：控件命中/bump 只影响该实例，全局键会误复用旧块。
                if c.component_id == "official.music-control"
                {
                    key.wrapping_add(content.map_or(0, |content| content.instance_epoch(&c.instance_id)))
                }
                else
                {
                    key
                }
            })
            .filter(|_| live_bounds.is_none());
        if let (Some(state), Some(key)) = (cache.as_deref_mut(), block_key)
        {
            if let Some((_cached_key, block)) = state.blocks.get(&c.instance_id).filter(|(cached, _)| *cached == key)
            {
                let block = block.clone();
                state.reused += 1;
                blocks.push(block);
                continue;
            }
        }
        let a = s.tile_appearances.get(&format!("component:{}", c.instance_id));
        // 收集箱收起时标题换成最新条目、下面补摘要首行（页面 collapsedTitle/subtitle 同源）。
        let collapsed = a.is_some_and(|a| a.collapsed);
        let peek = if collapsed && c.component_id == "official.collect-box"
        {
            content.and_then(|content| content.collect_peek())
        }
        else
        {
            None
        };
        let weather = c.component_id == "official.weather";
        let city_title = if weather { content.and_then(|data| data.weather_title(&c.instance_id)) } else { None };
        let title_text: &str = city_title.or_else(|| peek.map(|(title, _)| title)).unwrap_or(&label);
        let detail_enabled = weather.then(|| content.and_then(|data| data.weather_detail_url(&c.instance_id)).is_some());
        // 摘要为空时没有第二行（页面 `{subtitle && <p>}`）：标题仍按两行块的居中规则落位。
        let subtitle: Option<&str> = peek.map(|(_, summary)| summary).filter(|summary| !summary.is_empty());
        let music = c.component_id == "official.music-control";
        let collect = c.component_id == "official.collect-box";
        let pinned = a.is_some_and(|a| a.button_mode != Default::default());
        let commands_opacity = (music || weather || collect).then_some(if pinned { 1. } else { 0. });
        let mut row_bar = None;
        let (mut l, r, header) = shell_with_commands(
            p,
            g,
            component_bounds_live(c, a, p, live_bounds),
            title_text,
            a,
            collapsed,
            component_closed_height(&c.component_id),
            subtitle,
            commands_opacity,
            detail_enabled.map(Companion::Detail),
            if music
            {
                24.0
            }
            else if collect
            {
                76.0
            }
            else
            {
                50.0
            },
            None,
            collect,
            focus == Some(c.instance_id.as_str()),
            &c.component_id,
            params,
        );
        // 插件格子优先：已经渲染好的帧按内容盒平移进格子；没有帧才回落到内置内容。
        let mut actions: Vec<(String, Rect)> = Vec::new(); // 本次绘制的动作区，与帧同一次布局产出。
        let mut content_clip = None; // 有插件帧时把内容盒当可见区，命中按它裁剪。
        if music
        {
            if !collapsed && let Some(content) = content
            {
                let area = component_area(&c.component_id, r, header);
                let mut layout = content.music_layout(&c.instance_id, area, p, params);
                layout.pixel_scale = g.dpi.scale();
                l.push(DrawCommand::PushClip { rect: area });
                let border = theme.palette.resolve_name("--fence-border").unwrap_or(text);
                let (frame, buttons) = match sample.as_deref_mut()
                {
                    Some(sample) => sample(&c.instance_id, &layout, text, border),
                    None => (crate::native_ui::render::music_tile::draw_music(&content.music, &layout, text, border), layout.buttons),
                };
                l.append(&frame);
                content.draw_music_feedback(&mut l, &c.instance_id, buttons, text);
                if let Some((id, index)) = &content.music_focus
                    && id == &c.instance_id
                    && focus == Some(id.as_str())
                    && content.music.button_enabled(*index)
                {
                    let button = buttons[*index];
                    l.push(DrawCommand::StrokeRoundRect { rect: Rect::new(button.x - 2., button.y - 2., button.width + 4., button.height + 4.), radius: 5., width: 2., color: theme.palette.resolve_name("--color-focus").unwrap_or(text) });
                }
                l.push(DrawCommand::PopClip);
            }
        }
        else if let Some(frame) = plugins.and_then(|tiles| tiles.get(&c.instance_id))
        {
            let area = content_area(r, header);
            if area.width > 0. && area.height > 0.
            {
                l.push(DrawCommand::PushClip { rect: area });
                for command in frame.draw.translated(area.x, area.y).commands()
                {
                    l.push(command.clone());
                }
                l.push(DrawCommand::PopClip);
                content_clip = Some(area);
                // 动作区与绘制同一份几何：平移进内容盒后裁到内容盒，和 PushClip 的效果一致。
                actions = frame.actions.iter().filter_map(|hit| intersect(Rect::new(hit.rect.x + area.x, hit.rect.y + area.y, hit.rect.width, hit.rect.height), area).map(|rect| (hit.action.clone(), rect))).collect();
            }
        }
        else if let Some(content) = content.filter(|_| !a.is_some_and(|a| a.collapsed))
        {
            if c.component_id == "official.debug-test"
            {
                content.draw_debug_host(&mut l, component_area(&c.component_id, r, header), &c.instance_id, text, id, (g.dpi.scale() * 96.).round() as u32, p.debug_show_details);
            }
            else
            {
                content.draw_with_params(&mut l, &c.component_id, &c.instance_id, r, header, text, params, &crate::native_ui::render::theme::RowStyle::from_theme(&theme, p), &mut row_bar);
            }
        }
        let header_overlay = if (music || weather) && header == 0.
        {
            Some(HeaderOverlay::Floating {
                label: a.and_then(|a| a.title.as_deref()).unwrap_or(title_text).to_owned(),
                companion: detail_enabled.map(Companion::Detail),
                pinned,
                collapsed: false,
            })
        }
        else
        {
            (commands_opacity.is_some() && !pinned).then_some(HeaderOverlay::Commands)
        };
        // 组件本体是 `data-hit-kind="component"`、优先级 60；顶层组件没有自己的 z-index，按 0 计。
        let block = Block { row_bar, header_overlay, layout: BlockLayout { id: c.instance_id.clone(), kind: TargetKind::Component, rect: r, header, members: Vec::new(), actions, content_clip, priority: 60, z: 0, component_id: Some(c.component_id.clone()) }, list: l };
        if let (Some(state), Some(key)) = (cache.as_deref_mut(), block_key)
        {
            state.blocks.insert(block.id.clone(), (key, block.clone()));
            state.rebuilt += 1;
        }
        blocks.push(block);
    }
    for portal in &s.folder_portals
    {
        // 手势期的门户用临时边界排版：拖边过程中列表/面包屑按新尺寸实时重排；临时帧不进缓存。
        let live_bounds = live.filter(|(live_id, _)| *live_id == portal.id).map(|(_, bounds)| bounds);
        let portal_key = keys.and_then(|keys| keys.portal.get(&portal.id).copied()).map(|key| key.wrapping_add(font_mix)).filter(|_| live_bounds.is_none());
        if let (Some(state), Some(key)) = (cache.as_deref_mut(), portal_key)
            && let Some((_cached_key, block)) = state.blocks.get(&portal.id).filter(|(cached, _)| *cached == key)
        {
            let block = block.clone();
            state.reused += 1;
            blocks.push(block);
            continue;
        }
        if p.folder_portal_enabled && portal.monitor_id == id
        {
            let label = Path::new(&portal.root_path).file_name().and_then(|v| v.to_str()).unwrap_or("文件夹门户");
            let appearance = &portal.appearance;
            let mut row_bar = None;
            let view = content.and_then(|data| data.portal_view(&portal.id));
            let companion = (!appearance.collapsed).then(|| Companion::View(view.as_ref().map_or(crate::native_ui::render::portal_tile::PortalViewMode::List, |view| view.view)));
            // 和其它格子共用标题外壳与工具组，仅提供视图切换动作。
            let (mut l, r, header) = shell_with_commands(
                p,
                g,
                live_bounds.unwrap_or(portal.bounds),
                label,
                Some(&portal.appearance),
                portal.appearance.collapsed,
                HEADER,
                None,
                Some(header_commands_opacity(appearance, false, 0.)),
                companion,
                super::shell::portal_commands_width(appearance.collapsed), // 与门户实际画出的命令组等宽。
                None,
                false,
                focus == Some(portal.id.as_str()),
                "portal",
                params,
            );
            // 门户内容自己画导航、列表与三态；折叠时只保留外壳。
            let mut content_clip = None;
            if !portal.appearance.collapsed
            {
                let area = crate::native_ui::render::portal_tile::content_box(r, header);
                if area.width > 0. && area.height > 0.
                {
                    if let (Some(content), Some(view)) = (content, view.as_ref())
                    {
                        let layout = crate::native_ui::render::portal_tile::layout(view, area, content.portal_scroll(&portal.id), p.font_size as f32);
                        let folder_icon = thumbs.and_then(Thumbs::folder_icon);
                        crate::native_ui::render::portal_tile::draw_with_folder_icon(&mut l, view, &layout, &portal_style(p), folder_icon.as_ref(), &portal.id, &mut row_bar);
                    }
                    content_clip = Some(area);
                }
            }
            let header_overlay = if header <= 0. && appearance.title_mode == crate::contracts::TileTitleMode::Hover
            {
                Some(HeaderOverlay::Floating { label: appearance.title.as_deref().unwrap_or(label).to_owned(), companion, pinned: false, collapsed: appearance.collapsed })
            }
            else
            {
                (appearance.button_mode == Default::default()).then_some(HeaderOverlay::Commands)
            };
            // 门户同样是 `1000 + 持久 z`、优先级 60（与组件同优先级，靠插入顺序决定先后：门户在后）。
            let block = Block { row_bar, header_overlay, layout: BlockLayout { id: portal.id.clone(), kind: TargetKind::Portal, rect: r, header, members: Vec::new(), actions: Vec::new(), content_clip, priority: 60, z: TILE_Z_BASE + portal.z_index as i32, component_id: None }, list: l };
            if let (Some(state), Some(key)) = (cache.as_deref_mut(), portal_key)
            {
                state.blocks.insert(block.id.clone(), (key, block.clone()));
                state.rebuilt += 1;
            }
            blocks.push(block);
        }
    }

    // 每块按原来的指令位置叠加，随后整体参加排序，重叠的格子仍按原层序遮挡。
    motion.retain_rows(|slot| blocks.iter().any(|block| block.row_bar.as_ref().is_some_and(|bar| &bar.slot == slot)));
    for block in &mut blocks
    {
        if let Some(bar) = block.row_bar.take()
        {
            bar.paint(&mut block.list, motion, crate::native_ui::render::focus_bar::animations_enabled(p), now);
        }
        let Some(overlay) = block.header_overlay.take() else { continue; };
        let Some(titles) = titles else { continue; };
        let sampled = titles.opacity(&block.id);
        match overlay
        {
            HeaderOverlay::Commands => block.list.set_header_opacity(sampled),
            HeaderOverlay::Floating { label, companion, pinned, collapsed } =>
            {
                let portal = block.kind == TargetKind::Portal;
                if (portal && sampled <= 0.) || (!portal && !titles.presented(&block.id))
                {
                    continue;
                }
                let scope = block.layout.component_id.as_deref().unwrap_or("portal");
                let r = block.layout.rect;
                let radius = params.len_scoped(scope, "card.radius", super::card_radius_base(scope, p), 0., CARD_RADIUS_MAX);
                let band = super::shell::header_band(r, HEADER, radius, theme.palette.resolve_name("--fence-surface").unwrap_or(Color(0x20262894)));
                // 门户的背景跟随淡出，天气和音乐的标题带在呈现期间保持实色。
                if portal { block.list.push(DrawCommand::PushOpacity { opacity: sampled }); }
                block.list.append(&band);
                if portal { block.list.push(DrawCommand::PopOpacity); }
                let size = params.len_scoped(scope, "title.fontSize", super::title_size_base(scope, p), 6., 32.);
                let weight = params.len_scoped(scope, "title.fontWeight", theme.decor.title_weight.unwrap_or(650) as f32, 100., 900.) as u16;
                draw_component_header(&mut block.list, r, HEADER, label, size, weight, text, if pinned { 1. } else { sampled }, sampled, collapsed, g.dpi.scale(), companion);
            }
        }
    }

    // 唯一的排序点：未归类桌面项独占最底层，永远先画、后被命中；其余仍按 z、priority 与插入顺序。
    // 不能用 `1000 + z_index` 比较项和格子：项和格子的持久 z_index 来自同一个计数器，数值大小不代表层级。
    blocks.sort_by_key(|block| (block.layout.kind != TargetKind::Item, block.z, block.priority));
    if let Some(focus) = focus
    {
        // 只有格子整体临时置顶（内容与边框一起上移）；未归类桌面项即使获焦也不改变层级。
        if let Some(index) = blocks.iter().position(|block| block.id == focus && block.layout.kind != TargetKind::Item)
        {
            let focused = blocks.remove(index);
            blocks.push(focused);
        }
    }
    blocks
}

/// 命中身份 → 外壳矩形；调参浮层与命中共用同一份几何，不复制布局公式。
pub(in crate::native_ui::render) struct TileFrame
{
    pub id: String,
    pub component_id: Option<String>,
    pub rect: Rect,
}

/// 悬停身份对应的外壳矩形；组件、围栏、门户各取一次同一套外壳换算。
pub(in crate::native_ui::render) fn tile_frame(s: &WorkspaceSnapshot, p: &ApplicationPreferences, monitor: &str, g: HostGeometry, id: &str) -> Option<TileFrame>
{
    if let Some(c) = s.components.iter().find(|c| c.instance_id == id && c.projection_monitor_id.as_deref().unwrap_or(&c.monitor_id) == monitor)
    {
        let a = s.tile_appearances.get(&format!("component:{}", c.instance_id));
        let (rect, _) = component_shell_rects(c, a, p, g);
        return Some(TileFrame { id: c.instance_id.clone(), component_id: Some(c.component_id.clone()), rect });
    }
    if let Some(f) = s.fences.iter().find(|f| f.id == id && f.projection_monitor_id.as_deref().unwrap_or(&f.monitor_id) == monitor)
    {
        let a = s.tile_appearances.get(&format!("fence:{}", f.id));
        let collapsed = a.map_or(f.collapsed, |a| a.collapsed);
        let params = UiParams::load(p);
        let (rect, _) = super::shell::fence_shell_rects(f.projection_monitor_id.as_ref().and(f.projection_bounds).unwrap_or(f.bounds), g, a, collapsed, p, &params);
        return Some(TileFrame { id: f.id.clone(), component_id: None, rect });
    }
    let portal = s.folder_portals.iter().find(|p| p.id == id && p.monitor_id == monitor)?;
    let (rect, _) = shell_rects(portal.bounds, g, Some(&portal.appearance), portal.appearance.collapsed, HEADER);
    Some(TileFrame { id: portal.id.clone(), component_id: None, rect })
}

/// 全屏装饰叠层：画在全部内容之上、不铺底、不参与布局与命中。
fn append_overlay(list: &mut DrawList, p: &ApplicationPreferences, g: HostGeometry)
{
    let Some((color, scanlines)) = crate::native_ui::render::theme::resolve(p).decor.overlay
    else
    {
        return;
    };
    let (width, height) = g.dip_size();
    if scanlines
    {
        let mut y = 0.;
        let mut count = 0;
        while y < height && count < 400
        {
            list.push(DrawCommand::FillRoundRect { rect: Rect::new(0., y, width, 1.), radius: 0., color });
            y += 3.;
            count += 1;
        }
    }
    else
    {
        // 晕影没有径向渐变指令，用整面低不透明色近似。
        list.push(DrawCommand::FillRoundRect { rect: Rect::new(0., 0., width, height), radius: 0., color });
    }
}

/// 把块的指令按顺序拼起来。
///
/// 格子投影统一先铺一层，且只留在壁纸区域：表面是半透明的，若投影压进下方格子，
/// 调整绘制顺序也挡不住（标题带会透出上层投影）；所以先算出所有外壳矩形，逐块从投影里扣掉。
fn join(blocks: Vec<Block>, p: &ApplicationPreferences, params: &UiParams) -> DrawList
{
    let mut list = DrawList::new();
    let theme = crate::native_ui::render::theme::resolve(p);
    // 材质（decoration.material=plate）：深色用主题投影色 26 模糊偏移 10，浅色用暖墨 12% 模糊 22 偏移 8。
    let plate = theme.decor.plate_material;
    let theme_shadow = theme.decor.shadow.or_else(|| {
        plate.then(|| {
            if theme.dark
            {
                (Color::rgba(0, 0, 0, 0x66), 26.)
            }
            else
            {
                (Color::rgba(0x1c, 0x1a, 0x16, 0x1f), 22.)
            }
        })
    });
    if let Some((color, blur)) = theme_shadow
    {
        let shells: Vec<Rect> = blocks.iter().filter(|block| matches!(block.kind, crate::native_ui::render::input::TargetKind::Fence | crate::native_ui::render::input::TargetKind::Component | crate::native_ui::render::input::TargetKind::Portal)).map(|block| block.rect).collect();
        for block in blocks.iter().filter(|block| matches!(block.kind, crate::native_ui::render::input::TargetKind::Fence | crate::native_ui::render::input::TargetKind::Component | crate::native_ui::render::input::TargetKind::Portal))
        {
            // 卡片参数对全部桌面格子生效：组件键 > 全局键 official.card.* > 默认值。
            // 投影偏移默认 0（贴平）；主题要偏移时声明 ui 键 official.card.shadow.offsetY。
            let scope = block.component_id.clone().unwrap_or_else(|| match block.kind
            {
                crate::native_ui::render::input::TargetKind::Fence => "fence".to_string(),
                crate::native_ui::render::input::TargetKind::Portal => "portal".to_string(),
                _ => "official".to_string(),
            });
            let radius = params.len_scoped(&scope, "card.radius", super::card_radius_base(&scope, p), 0., CARD_RADIUS_MAX);
            let offset = if plate
            {
                if theme.dark { 10. } else { 8. }
            }
            else
            {
                params.len_scoped(&scope, "card.shadow.offsetY", 0., -SHADOW_OFFSET_LIMIT, SHADOW_OFFSET_LIMIT)
            };
            // ponytail: 每块投影与所有外壳矩形求差，格子很多时是 O(n²)；真到几百块再换成只取相交邻居。
            list.append(&super::shell::shadow_commands(block.rect, radius, color, blur, offset, &shells)); // 只要外壳类格子；桌面项目只带文字阴影。
        }
    }
    for block in blocks
    {
        // 指令顺序不变，保留块内的诊断键与布局盒供单场景检查。
        list.append(&block.list);
        list.finish_block(&block.id);
    }
    list
}

/// 静态绘制唯一入口：焦点、内容、真实图标、插件帧、选择集合与可选音乐动画采样器都走这里；
/// 常驻桌面只在此之外改用逐块复用入口 [`draw_with_focus_content_thumbs_plugins_selected_cached`]。
pub(in crate::native_ui::render) fn draw_with_focus_content_thumbs_plugins_selected(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, focus: Option<&str>, content: Option<&crate::native_ui::render::content::Content>, thumbs: Option<&Thumbs>, plugins: Option<&PluginTiles>, selected: &[String], sample: Option<&mut MusicPainter<'_>>, motion: &mut ScreenMotion, now: Instant) -> DrawList
{
    let params = UiParams::load(p);
    let blocks = scene_blocks_with_music(s, p, id, g, content, None, thumbs, plugins, focus, selected, sample, &params, motion, now);
    let list = finish_blocks(blocks, p, g, motion, now, focus, None, selected, &params);
    #[cfg(debug_assertions)]
    report_params(&params, s, p, id);
    list
}

/// 逐块复用入口：块由缓存决定，焦点/选择/叠加仍走同一个收尾，避免描边重复追加。
#[allow(clippy::too_many_arguments)]
pub(in crate::native_ui::render) fn draw_with_focus_content_thumbs_plugins_selected_cached(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, focus: Option<&str>, expanded: Option<&str>, content: Option<&crate::native_ui::render::content::Content>, titles: Option<&crate::native_ui::render::headers::HeaderCommands>, thumbs: Option<&Thumbs>, plugins: Option<&PluginTiles>, selected: &[String], sample: Option<&mut MusicPainter<'_>>, cache: &mut SceneCache, keys: &BlockKeys, live: Option<(&str, crate::contracts::WorkspaceRect)>, hover: Option<&str>, motion: &mut ScreenMotion, now: Instant) -> DrawList
{
    let blocks = scene_blocks_cached_inner(s, p, id, g, content, titles, thumbs, plugins, focus, expanded, sample, cache, keys, live, hover, selected, motion, now);
    let params = cache.params.snapshot();
    let rebuilt = cache.rebuilt;
    let list = finish_blocks(blocks, p, g, motion, now, focus, hover, selected, &params);
    // 只在真正重建的帧跑诊断：复用帧没有重新读取记录，避免把已读键误报成未读。
    #[cfg(debug_assertions)]
    if rebuilt > 0
    {
        report_params(&params, s, p, id);
    }
    list
}

/// 块列表的收尾：主题焦点反馈（行顶 2px 焦点条，或默认的强调色整框 + 冷光）、选择描边与页面级叠加。
fn finish_blocks(mut blocks: Vec<Block>, p: &ApplicationPreferences, g: HostGeometry, motion: &mut ScreenMotion, now: Instant, focus: Option<&str>, hover: Option<&str>, selected: &[String], params: &UiParams) -> DrawList
{
    use crate::native_ui::render::input::TargetKind;
    let theme = crate::native_ui::render::theme::resolve(p);
    let accent = theme.palette.resolve_name("--color-focus").unwrap_or_else(|| crate::native_ui::render::theme::desktop_accent(p));
    let focus_color = theme.palette.resolve_name("--fence-focus-border").unwrap_or(accent);
    let radius = p.corner_radius.min(8) as f32;
    // 主题声明 focus.style=top 后，焦点反馈统一改成行顶 2px 焦点条；未声明时保持旧的强调色整框 + 冷光。
    let focus_top = theme.decor.focus_top;
    let wash = theme.decor.selection_wash;
    let animate = crate::native_ui::render::focus_bar::animations_enabled(p);
    let duration = theme.decor.focus_duration_ms.unwrap_or(500.);
    let is_picked = |id: &str| selected.iter().any(|picked| picked == id);
    // 桌面项/围栏成员的单项身份：只有真实行目标进入行动画槽，围栏/门户等容器 id 不占槽。
    let is_row = |id: &str| blocks.iter().any(|block| (block.kind == TargetKind::Item && block.id == id) || block.members.iter().any(|(member, _)| member == id));
    // 槽位每帧只留一个目标：格子焦点一条、行悬停/焦点一条、选中集合一条；目标离开时清空，再出现时重新展开。
    let tile_focus = focus.filter(|id| blocks.iter().any(|block| block.id == *id && block.kind != TargetKind::Item));
    let hover_target = hover.filter(|id| is_row(id) && !is_picked(id));
    let row_focus = focus.filter(|id| blocks.iter().any(|block| block.id == *id && block.kind == TargetKind::Item) && !is_picked(id));
    let row_target = hover_target.or(row_focus);
    // 选中集合指纹：任一桌面项/围栏成员加入或退出选中都换键并重新展开，全部取消选中时清槽。
    let selection_progress = if focus_top
    {
        let picked_rows: Vec<&str> = blocks
            .iter()
            .flat_map(|block| if block.kind == TargetKind::Item { vec![block.id.as_str()] } else { block.members.iter().map(|(member, _)| member.as_str()).collect() })
            .filter(|id| is_picked(id))
            .collect();
        let key = (!picked_rows.is_empty()).then(|| picked_rows.join("\u{1f}"));
        motion.bar(BarSlot::ItemSelected, key.as_deref(), animate, duration, now)
    }
    else
    {
        motion.bar(BarSlot::ItemSelected, None, false, duration, now)
    };
    let tile_progress = motion.bar(BarSlot::TileFocus, tile_focus.filter(|_| focus_top), animate, duration, now);
    let hover_progress = motion.bar(BarSlot::ItemHover, row_target.filter(|_| focus_top), animate, duration, now);
    if let Some(target) = focus
    {
        if focus_top
        {
            // 格子焦点：橙条画在格子自己的指令末尾（随块上移）；桌面项焦点条在下面的条目循环里画。
            if let Some(block) = blocks.iter_mut().rev().find(|block| block.id == target && block.kind != TargetKind::Item)
                && let Some(command) = crate::native_ui::render::focus_bar::bar_command(block.rect, focus_color, tile_progress)
            {
                block.list.push(command);
            }
        }
        else if let Some(block) = blocks.iter_mut().rev().find(|block| block.id == target)
            && !(block.kind == TargetKind::Item && is_picked(&block.id))
        {
            // 焦点边框画在该块自己的指令末尾：和内容同层；格子获焦时随块上移，未归类项仍留在下层。
            let r = block.rect;
            let radius = if block.kind == TargetKind::Item
            {
                ITEM_SURFACE_RADIUS
            }
            else
            {
                block.component_id.as_deref().map_or(radius, |component| params.len(&format!("{component}.card.radius"), radius, 0., CARD_RADIUS_MAX))
            };
            // 主题冷光（decoration.light）：原生桌面上唯一稳定的「活动表面」是焦点块，冷光跟随焦点描边。
            if let Some((color, intensity)) = theme.decor.light
            {
                let alpha = (intensity / 100.).clamp(0., 1.);
                for spread in [2.0f32, 1.0f32]
                {
                    let halo = Rect::new(r.x - spread, r.y - spread, r.width + spread * 2., r.height + spread * 2.);
                    block.list.push(DrawCommand::StrokeRoundRect { rect: halo, radius: radius + spread, width: 1., color: color.with_alpha(alpha * if spread > 1. { 0.35 } else { 0.6 }) });
                }
            }
            block.list.push(stroke_inside(r, radius, 1., accent));
        }
    }
    // 选中和 hover 共用项目/行外缘；描边与焦点条都归所属块，并裁到相同的内容视口。
    for block in blocks.iter_mut()
    {
        let Block { layout: info, list, .. } = block;
        if info.kind == TargetKind::Item
        {
            let picked = is_picked(&info.id);
            let hot = hover == Some(info.id.as_str());
            let focused = focus == Some(info.id.as_str());
            if picked && !wash
            {
                list.push(item_outline(info.rect, 2., accent));
            }
            if focus_top && (picked || hot || focused)
            {
                // 选中按选中集合进度展开；悬停/焦点只有当前行目标才走行动画槽，其余获焦项直接整条。
                let progress = if picked
                {
                    selection_progress
                }
                else if row_target == Some(info.id.as_str())
                {
                    hover_progress
                }
                else
                {
                    (1., 1.)
                };
                if let Some(command) = crate::native_ui::render::focus_bar::bar_command(info.rect, focus_color, progress)
                {
                    list.push(command);
                }
            }
        }
        let mut clipping = false;
        for (member, rect) in &info.members
        {
            let picked = is_picked(member);
            let hot = hover == Some(member.as_str());
            if picked && !wash
            {
                if let Some(clip) = info.content_clip
                    && !clipping
                {
                    list.push(DrawCommand::PushClip { rect: clip });
                    clipping = true;
                }
                list.push_tagged(crate::native_ui::render::geometry_dump::keys::FENCE_ITEM_SELECTION, item_outline(*rect, 2., accent));
            }
            if focus_top && (picked || hot)
            {
                if let Some(clip) = info.content_clip
                    && !clipping
                {
                    list.push(DrawCommand::PushClip { rect: clip });
                    clipping = true;
                }
                let progress = if picked
                {
                    selection_progress
                }
                else
                {
                    hover_progress
                };
                if let Some(command) = crate::native_ui::render::focus_bar::bar_command(*rect, focus_color, progress)
                {
                    list.push(command);
                }
            }
        }
        if clipping
        {
            list.push(DrawCommand::PopClip);
        }
    }
    let mut list = join(blocks, p, params);
    append_overlay(&mut list, p, g);
    list
}

/// 参数诊断：只对当前显示器上启用中的组件报告；同一签名只写一次日志，避免每帧刷屏。
#[cfg(debug_assertions)]
fn report_params(params: &UiParams, s: &WorkspaceSnapshot, p: &ApplicationPreferences, monitor: &str)
{
    use std::{collections::BTreeSet, sync::Mutex};
    static WARNED: Mutex<Option<BTreeSet<String>>> = Mutex::new(None);
    let present: Vec<&str> = s.components.iter().filter(|component| component.projection_monitor_id.as_deref().unwrap_or(&component.monitor_id) == monitor).filter(|component| component_view(p, &component.component_id).is_some_and(|(_, enabled)| enabled)).map(|component| component.component_id.as_str()).collect();
    let mut warned = WARNED.lock().unwrap_or_else(|error| error.into_inner());
    let warned = warned.get_or_insert_with(BTreeSet::new);
    for message in params.report(&present)
    {
        if warned.insert(message.clone())
        {
            crate::log_debug!("{message}");
        }
    }
}

/// 实际用于焦点边框的颜色（报告与绘制共用同一个值）。
pub(in crate::native_ui::render) fn focus_border_hex(p: &ApplicationPreferences) -> String { crate::native_ui::render::theme::desktop_accent(p).to_hex_rgb() }

#[cfg(test)]
mod block_cache_tests
{
    use super::*;
    use crate::native_ui::render::geometry::{DpiScale, HostGeometry, PixelRect};

    #[test]
    fn selected_member_uses_hover_outer_box_and_content_clip()
    {
        let row = Rect::new(6., 10., 100., 22.);
        let clip = Rect::new(5., 15., 110., 75.);
        let mut list = DrawList::new();
        list.push(DrawCommand::PushClip { rect: clip });
        draw_item_hover(&mut list, row, Color(0xffffffff), true);
        list.push(DrawCommand::PopClip);
        let block = Block { row_bar: None, header_overlay: None, layout: BlockLayout { id: "f".into(), kind: crate::native_ui::render::input::TargetKind::Fence, rect: Rect::new(0., 0., 130., 100.), header: 15., members: vec![("item".into(), row)], actions: vec![], content_clip: Some(clip), priority: 50, z: 1, component_id: None }, list };
        let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 400, 300), DpiScale::new(96));
        let list = finish_blocks(vec![block], &ApplicationPreferences::default(), g, &mut ScreenMotion::default(), Instant::now(), None, None, &["item".into()], &UiParams::baseline());
        let i = (0..list.len()).find(|i| list.tag_at(*i) == Some(crate::native_ui::render::geometry_dump::keys::FENCE_ITEM_SELECTION)).unwrap();
        assert!(matches!(list.commands()[i - 1], DrawCommand::PushClip { rect } if rect == clip));
        let DrawCommand::StrokeRoundRect { rect, width, .. } = list.commands()[i]
        else
        {
            panic!("选中描边缺失")
        };
        assert_eq!(Rect::new(rect.x - width / 2., rect.y - width / 2., rect.width + width, rect.height + width), row);
        assert!(matches!(list.commands()[i + 1], DrawCommand::PopClip));
        let same_surface = |commands: &[DrawCommand]| {
            let shapes = commands.iter().filter(|command| matches!(command, DrawCommand::FillRoundRect { .. } | DrawCommand::StrokeRoundRect { .. })).collect::<Vec<_>>();
            matches!(shapes.as_slice(), [DrawCommand::FillRoundRect { rect: fill, radius: fill_radius, .. }, DrawCommand::StrokeRoundRect { rect: center, radius, width, .. }]
                if *width == 2. && *fill_radius == *radius + *width / 2. && *fill == Rect::new(center.x - width / 2., center.y - width / 2., center.width + width, center.height + width))
        };
        assert!(same_surface(list.commands()), "同一项目只有一条底色和一条等外缘选中边");
        let mut duplicate = list.commands().to_vec();
        duplicate.insert(i, item_outline(row, 1., Color(0xffffffff)));
        assert!(!same_surface(&duplicate), "叠回旧悬停细边时必须失败");
    }

    #[test]
    fn fence_hover_reuses_rows_and_changes_only_four_paint_commands()
    {
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 29, "components": [], "unclassifiedItems": [],
            "fences": [{"id":"f", "title":"围栏", "monitorId":"A", "bounds":{"left":0,"top":0,"width":320,"height":290}, "members":["a","b","c","d"], "layoutMode":"list", "scrollTop":0, "collapsed":false, "autoExpand":false,"lastExpandedHeight":290,"zIndex":1}]
        }))
        .unwrap();
        let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 400, 320), DpiScale::new(96));
        let prefs = ApplicationPreferences::default();
        let mut cache = SceneCache::default();
        let keys = BlockKeys::default();
        let draw = |hover, cache: &mut SceneCache| scene_blocks_cached(&scene, &prefs, "A", g, None, None, None, None, None, None, cache, &keys, None, Some(hover)).remove(0).list;
        let before = draw("a", &mut cache);
        assert_eq!(cache.fence_rows["f"].records, 4);
        let after = draw("d", &mut cache);
        assert_eq!(cache.fence_rows["f"].records, 4, "再画不生成成员图标或名称命令");
        assert_eq!(before.len(), after.len());
        assert_eq!(before.commands().iter().zip(after.commands()).filter(|(a, b)| a != b).count(), 4);
    }

    #[test]
    fn fence_overflow_draws_and_hits_the_same_draggable_scrollbar()
    {
        use crate::native_ui::render::input::{FENCE_SCROLLBAR_ACTION, HitRegion, HitScene};
        let mut scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion":1,"revision":5,"components":[],"unclassifiedItems":[],
            "fences":[{"id":"f","title":"围栏","monitorId":"A","bounds":{"left":0,"top":0,"width":280,"height":160},"members":["a","b","c","d","e"],"layoutMode":"list","scrollTop":0,"collapsed":false,"autoExpand":false,"lastExpandedHeight":160,"zIndex":1}]
        }))
        .unwrap();
        let prefs = ApplicationPreferences::default();
        let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 400, 300), DpiScale::new(96));
        let block = scene_blocks(&scene, &prefs, "A", g, None, None, None, None, None, &UiParams::load(&prefs)).remove(0);
        let bar = fence_scrollbar(&prefs, &scene.fences[0], block.content_clip.unwrap()).unwrap();
        assert_eq!(block.actions, [(FENCE_SCROLLBAR_ACTION.to_string(), bar.track)]);
        assert!(block.list.commands().iter().any(|cmd| matches!(cmd, DrawCommand::FillRoundRect { rect, .. } if *rect == bar.thumb)));
        let hit = HitScene::new(super::super::scene_hits(&scene, &prefs, "A", g, None, None, &UiParams::load(&prefs)), None);
        let y = bar.track.bottom() - 1.;
        assert_eq!(hit.hit(bar.track.x + 1., y).unwrap().region, HitRegion::Action(FENCE_SCROLLBAR_ACTION.into()));
        let grab = bar.thumb.height / 2.;
        assert_eq!(bar.offset(y, grab), bar.max, "点底端应跳到末行");
        assert_eq!(bar.offset(bar.thumb.y + grab, grab), 0., "按住滑块不跳位");
        assert_eq!(bar.offset(bar.track.bottom() + 40., grab), bar.max, "捕获后出轨仍钳制");
        scene.fences[0].members.truncate(1);
        assert!(scene_blocks(&scene, &prefs, "A", g, None, None, None, None, None, &UiParams::load(&prefs))[0].actions.is_empty(), "没有溢出不生成轨道命中");
    }

    /// 只改时钟指纹：只有时钟块重建，天气/收集/门户块直接复用上一帧的绘制列表；块顺序不变。
    #[test]
    fn only_the_changed_content_block_is_rebuilt()
    {
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 7,
            "fences": [], "unclassifiedItems": [],
            "components": [
                { "instanceId": "clock", "componentId": "official.local-clock", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 200, "height": 80 }, "stateVersion": 1, "state": {} },
                { "instanceId": "weather", "componentId": "official.weather", "monitorId": "A", "bounds": { "left": 220, "top": 0, "width": 360, "height": 280 }, "stateVersion": 1, "state": {} },
                { "instanceId": "collect", "componentId": "official.collect-box", "monitorId": "A", "bounds": { "left": 0, "top": 300, "width": 360, "height": 280 }, "stateVersion": 1, "state": {} }
            ],
            "folderPortals": [
                { "id": "p1", "rootPath": "C:\\资料", "monitorId": "A", "bounds": { "left": 400, "top": 300, "width": 260, "height": 300 }, "zIndex": 0, "appearance": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": false, "autoExpand": true } }
            ]
        }))
        .expect("缓存场景");
        // 默认偏好里天气格子是隐藏的；缓存测试要让四类内容块都参与。
        let p = crate::contracts::settings::ApplicationPreferences { weather_enabled: true, ..Default::default() };
        let g = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, 1920, 1080), DpiScale::new(96));
        let mut cache = SceneCache::default();
        let mut keys = BlockKeys { clock: 1, music: 1, ..Default::default() };
        keys.weather.insert("weather".into(), 10);
        keys.collect.insert("collect".into(), 20);
        keys.portal.insert("p1".into(), 30);
        let first = scene_blocks_cached(&scene, &p, "A", g, None, None, None, None, None, None, &mut cache, &keys, None, None);
        assert_eq!((cache.rebuilt, cache.reused), (4, 0), "首帧四块都建");
        keys.clock = 2; // 只有时钟显示变了
        let second = scene_blocks_cached(&scene, &p, "A", g, None, None, None, None, None, None, &mut cache, &keys, None, None);
        assert_eq!(cache.rebuilt, 1, "只有时钟块重建");
        assert_eq!(cache.reused, 3, "天气/收集/门户直接复用");
        let ids = |blocks: &Vec<Block>| blocks.iter().map(|block| block.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(&first), ids(&second), "块顺序不变");
    }

    /// 按住拖边：同一块用**临时边界**重排，且不改持久边界、不污染缓存。
    ///
    /// 这是 #13 的可区分断言：`rect` 跟着手势走（内容按新尺寸重排），
    /// 去掉临时边界后又回到快照里的持久边界（等价于取消还原），且缓存里存的仍是持久那一版。
    #[test]
    fn live_bounds_reflow_the_dragged_block_without_touching_persistence()
    {
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "monitorOrder": ["A"], "revision": 7, "fences": [], "unclassifiedItems": [],
            "components": [
                { "instanceId": "weather", "componentId": "official.weather", "monitorId": "A", "bounds": { "left": 220, "top": 100, "width": 360, "height": 280 }, "stateVersion": 1, "state": {} }
            ],
            "folderPortals": []
        }))
        .expect("临时边界场景");
        let p = crate::contracts::settings::ApplicationPreferences { weather_enabled: true, ..Default::default() };
        let g = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, 1920, 1080), DpiScale::new(96));
        let mut cache = SceneCache::default();
        let keys = BlockKeys { weather: std::iter::once(("weather".to_string(), 10)).collect(), ..Default::default() };
        let rect_of = |blocks: &Vec<Block>| blocks.iter().find(|block| block.id == "weather").map(|block| block.rect).expect("天气块应存在");

        let persisted = scene_blocks_cached(&scene, &p, "A", g, None, None, None, None, None, None, &mut cache, &keys, None, None);
        let base = rect_of(&persisted);
        assert_eq!((base.x, base.y, base.width), (220., 100., 360.), "无手势时按持久边界");

        // 按住拖右边到 520 宽（跨过布局断点）：同一块按临时边界重排。
        let live = crate::contracts::WorkspaceRect { left: 220., top: 100., width: 520., height: 280. };
        let dragging = scene_blocks_cached(&scene, &p, "A", g, None, None, None, None, None, None, &mut cache, &keys, Some(("weather", live)), None);
        assert_eq!(rect_of(&dragging).width, 520., "拖动期按临时边界排版（内容重排）");
        // 内容级证据：块内部的语义盒跟着宽度变，说明是真的按新宽度重排，而不是只把外框拉宽。
        let inner = |blocks: &Vec<Block>| -> Vec<(String, f32, f32)> { blocks.iter().find(|block| block.id == "weather").map(|block| block.list.boxes().iter().map(|(key, rect, _)| (key.clone(), rect.x, rect.width)).collect()).unwrap_or_default() };
        assert!(!inner(&persisted).is_empty(), "天气块应画出内部语义盒");
        assert_ne!(inner(&dragging), inner(&persisted), "内部内容按新宽度重排，而不是只有外框变宽");
        assert_eq!(scene.components[0].bounds.width, 360., "临时边界不写回持久布局");

        // 取消/Esc 后：去掉临时边界，回到持久边界，且不是从缓存里读到旧尺寸以外的怪东西。
        let restored = scene_blocks_cached(&scene, &p, "A", g, None, None, None, None, None, None, &mut cache, &keys, None, None);
        assert_eq!(rect_of(&restored), base, "取消还原到持久边界");
    }

    /// 拖边中的天气格按**临时宽度**重排：小时列数随宽度变化，松手前持久 bounds 不变；
    /// 临时帧不写缓存，去掉临时边界后小时列数回到持久布局。
    #[test]
    fn live_weather_hours_reflow_at_temporary_width_without_cache_pollution()
    {
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "monitorOrder": ["A"], "revision": 7, "fences": [], "unclassifiedItems": [], "folderPortals": [],
            "components": [{
                "instanceId": "weather", "componentId": "official.weather", "monitorId": "A",
                "bounds": { "left": 100, "top": 100, "width": 449, "height": 372 }, "stateVersion": 1,
                "state": { "weatherSource": "foreca", "weatherCityId": "A", "weatherModeFixed": true, "weatherMode": "full" }
            }]
        }))
        .expect("天气场景");
        let hours: Vec<_> = (0..24)
            .map(|hour| {
                serde_json::json!({
                    "forecastTime": format!("2026-12-05T{hour:02}:00:00+08:00"),
                    "temperature": { "value": 24.6 },
                    "condition": { "text": "晴", "code": "100" }
                })
            })
            .collect();
        let forecast = serde_json::json!({
            "source": "foreca",
            "city": { "id": "A", "name": "城市A", "adm1": "", "adm2": "", "country": "", "lat": "0", "lon": "0", "tz": "Asia/Shanghai", "fxLink": "" },
            "current": { "temperature": { "value": 23.4 }, "condition": { "text": "多云", "code": "100" } },
            "hourly": { "hours": hours }
        });
        let mut content = crate::native_ui::render::content::Content::default();
        assert!(content.apply_weather_event(&scene, 11, &forecast), "同一绑定应采纳预报");
        let p = ApplicationPreferences { weather_enabled: true, font_size: 11, ..Default::default() };
        let g = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, 1920, 1080), DpiScale::new(96));
        let mut cache = SceneCache::default();
        let keys = BlockKeys { weather: std::iter::once(("weather".to_string(), 10)).collect(), ..Default::default() };
        let mut draw = |live: Option<(&str, crate::contracts::WorkspaceRect)>| scene_blocks_cached(&scene, &p, "A", g, Some(&content), None, None, None, None, None, &mut cache, &keys, live, None);
        let width = |blocks: &Vec<Block>| blocks.iter().find(|block| block.id == "weather").map(|block| block.rect.width).unwrap_or(0.);
        // 可见小时列数 = 块里画出的 “HH:00” 条数（被裁剪的小时不发指令）。
        let hour_columns = |blocks: &Vec<Block>| -> usize { blocks.iter().find(|block| block.id == "weather").map(|block| block.list.commands().iter().filter(|command| matches!(command, crate::native_ui::render::draw::DrawCommand::Caption { text, .. } if text.len() == 5 && text.ends_with(":00"))).count()).unwrap_or(0) };
        let persisted = draw(None);
        let temp = draw(Some(("weather", crate::contracts::WorkspaceRect { left: 100., top: 100., width: 399., height: 372. })));
        let restored = draw(None);
        assert_eq!((width(&persisted), width(&temp), width(&restored)), (449., 399., 449.), "只有拖边帧取临时宽度，松手前持久边界不变");
        assert!(hour_columns(&persisted) > hour_columns(&temp), "变窄后可见小时列数减少：{} → {}", hour_columns(&persisted), hour_columns(&temp));
        assert!(hour_columns(&temp) >= 1, "临时宽度仍画得下小时列");
        assert_eq!(hour_columns(&restored), hour_columns(&persisted), "临时帧没有写进缓存，恢复后回到持久布局");
        assert_eq!(scene.components[0].bounds.width, 449., "临时边界不写回持久布局");
    }

    /// 按住拖边：围栏与门户同样按临时边界实时重排；成员网格/门户列表跟着新尺寸变化，
    /// 取消后回到持久边界，且临时帧不污染缓存。
    #[test]
    fn live_bounds_reflow_fences_and_portals()
    {
        let members: Vec<String> = (0..24).map(|index| format!("m{index}")).collect();
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "monitorOrder": ["A"], "revision": 7,
            "unclassifiedItems": [], "components": [],
            "fences": [{ "id": "f", "title": "资料", "monitorId": "A", "bounds": { "left": 20, "top": 20, "width": 320, "height": 240 }, "members": members, "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 240, "zIndex": 1 }],
            "folderPortals": [{ "id": "p", "rootPath": "C:\\\\资料", "monitorId": "A", "bounds": { "left": 400, "top": 20, "width": 300, "height": 280 }, "zIndex": 0, "appearance": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": false, "autoExpand": true } }]
        }))
        .expect("围栏与门户场景");
        let p = ApplicationPreferences::default();
        let g = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, 1920, 1080), DpiScale::new(96));
        let mut cache = SceneCache::default();
        let keys = BlockKeys { portal: std::iter::once(("p".to_string(), 10)).collect(), ..Default::default() };
        let rect_of = |blocks: &Vec<Block>, id: &str| blocks.iter().find(|block| block.id == id).map(|block| block.rect).expect("块应存在");
        let members_of = |blocks: &Vec<Block>| blocks.iter().find(|block| block.id == "f").map(|block| block.members.len()).unwrap_or(0);

        let persisted = scene_blocks_cached(&scene, &p, "A", g, None, None, None, None, None, None, &mut cache, &keys, None, None);
        let base_members = members_of(&persisted);
        assert_eq!((rect_of(&persisted, "f").width, rect_of(&persisted, "p").width), (320., 300.));

        // 拖边放大：同一帧两块都按临时边界排版，围栏露出更多成员（列数变多）。
        let live = crate::contracts::WorkspaceRect { left: 20., top: 20., width: 600., height: 240. };
        let widened = scene_blocks_cached(&scene, &p, "A", g, None, None, None, None, None, None, &mut cache, &keys, Some(("f", live)), None);
        assert_eq!(rect_of(&widened, "f").width, 600., "围栏按临时边界重排");
        assert!(members_of(&widened) > base_members, "围栏成员网格随宽度重排");
        let portal_live = crate::contracts::WorkspaceRect { left: 400., top: 20., width: 520., height: 400. };
        let widened = scene_blocks_cached(&scene, &p, "A", g, None, None, None, None, None, None, &mut cache, &keys, Some(("p", portal_live)), None);
        assert_eq!((rect_of(&widened, "p").width, rect_of(&widened, "p").height), (520., 400.), "门户按临时边界重排");
        assert_eq!(scene.folder_portals[0].bounds.width, 300., "临时边界不写回持久布局");

        // 取消：回到持久边界，临时帧没有污染缓存。
        let restored = scene_blocks_cached(&scene, &p, "A", g, None, None, None, None, None, None, &mut cache, &keys, None, None);
        assert_eq!((rect_of(&restored, "f").width, rect_of(&restored, "p").width), (320., 300.));
    }

    /// 字号/字体指纹实际进入内容块键：字体代次或 Typography 指纹变化时组件与门户块都重建，不能沿用旧列表；
    /// 键不变时仍照常复用（不破坏原按功能区分块重建的缓存语义）。
    #[test]
    fn font_generation_and_typography_keys_rebuild_content_blocks()
    {
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 7, "fences": [], "unclassifiedItems": [],
            "components": [
                { "instanceId": "clock", "componentId": "official.local-clock", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 200, "height": 80 }, "stateVersion": 1, "state": {} },
                { "instanceId": "weather", "componentId": "official.weather", "monitorId": "A", "bounds": { "left": 220, "top": 0, "width": 360, "height": 280 }, "stateVersion": 1, "state": {} },
                { "instanceId": "collect", "componentId": "official.collect-box", "monitorId": "A", "bounds": { "left": 0, "top": 300, "width": 360, "height": 280 }, "stateVersion": 1, "state": {} }
            ],
            "folderPortals": [
                { "id": "p1", "rootPath": "C:\\资料", "monitorId": "A", "bounds": { "left": 400, "top": 300, "width": 260, "height": 300 }, "zIndex": 0, "appearance": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": false, "autoExpand": true } }
            ]
        }))
        .expect("缓存场景");
        let p = ApplicationPreferences { weather_enabled: true, ..Default::default() };
        let g = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, 1920, 1080), DpiScale::new(96));
        let mut cache = SceneCache::default();
        let mut keys = BlockKeys { clock: 1, music: 1, ..Default::default() };
        keys.weather.insert("weather".into(), 10);
        keys.collect.insert("collect".into(), 20);
        keys.portal.insert("p1".into(), 30);
        let draw = |cache: &mut SceneCache, keys: &BlockKeys| scene_blocks_cached(&scene, &p, "A", g, None, None, None, None, None, None, cache, keys, None, None);
        draw(&mut cache, &keys);
        assert_eq!((cache.rebuilt, cache.reused), (4, 0), "首帧四块都建");
        // 字体代次变化：即使其它功能键全不变，所有依赖文本排版的内容块都必须重建。
        keys.font_generation = 1;
        draw(&mut cache, &keys);
        assert_eq!((cache.rebuilt, cache.reused), (4, 0), "字体代次变化使四块全部重建");
        // 同键再次绘制：仍复用旧块，防缓存被测试写成“每帧重建”。
        draw(&mut cache, &keys);
        assert_eq!((cache.rebuilt, cache.reused), (0, 4), "键未变时四块复用");
        // Typography 指纹（标准字号/角色差值指纹）变化同样使旧内容块失效。
        keys.typography = 2;
        draw(&mut cache, &keys);
        assert_eq!((cache.rebuilt, cache.reused), (4, 0), "Typography 指纹变化使四块全部重建");
    }

    /// 标准字号变化：围栏标题轨道/成员视口/成员名一起重排，旧行缓存不得继续显示 12px 名称。
    /// 用户平铺格子仍固定 68×90，列表行高仍 46；不按字号放大格子。
    #[test]
    fn fence_rows_and_header_follow_standard_font_size_with_fixed_cells()
    {
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 29, "components": [], "unclassifiedItems": [],
            "fences": [{"id":"f", "title":"围栏", "monitorId":"A", "bounds":{"left":0,"top":0,"width":320,"height":320}, "members":["a","b","c","d"], "layoutMode":"list", "scrollTop":0, "collapsed":false, "autoExpand":false,"lastExpandedHeight":320,"zIndex":1}]
        }))
        .unwrap();
        let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 400, 360), DpiScale::new(96));
        let p13 = ApplicationPreferences::default();
        let p18 = ApplicationPreferences { font_size: 18, ..p13.clone() };
        let mut cache = SceneCache::default();
        let keys = BlockKeys::default();
        let draw = |prefs: &ApplicationPreferences, cache: &mut SceneCache| scene_blocks_cached(&scene, prefs, "A", g, None, None, None, None, None, None, cache, &keys, None, None).remove(0);
        let small = draw(&p13, &mut cache);
        assert_eq!(small.header, 28., "13 基线轨道 28");
        assert_eq!((small.members[0].1.height, small.members[0].1.width), (46., small.content_clip.unwrap().width - 16.), "列表行高固定 46");
        let small_name = small
            .list
            .commands()
            .iter()
            .find_map(|command| match command
            {
                DrawCommand::Text { text, size, max_lines, .. } if text == "a" => Some((*size, *max_lines)),
                _ => None,
            })
            .expect("13 基线成员名");
        assert_eq!(small_name, (12., 2), "13 基线成员名 12px、最多两行");
        assert_eq!(cache.fence_rows["f"].records, 4);
        let big = draw(&p18, &mut cache);
        assert!(big.header > 28., "18 标题轨道随实测行盒增高：{}", big.header);
        assert_eq!((big.members[0].1.height, big.members[0].1.width), (46., big.content_clip.unwrap().width - 16.), "标准 18 列表行高/宽仍固定");
        assert!((big.members[0].1.y - (big.content_clip.unwrap().y + 8.)).abs() < 0.01, "成员从新内容视口内距 8 起");
        assert!((big.members[0].1.y - small.members[0].1.y - (big.header - small.header)).abs() < 0.02, "视口起点随轨道差下移，格子尺寸不动");
        let big_name = big
            .list
            .commands()
            .iter()
            .find_map(|command| match command
            {
                DrawCommand::Text { text, size, max_lines, .. } if text == "a" => Some((*size, *max_lines)),
                _ => None,
            })
            .expect("18 成员名");
        assert_eq!(big_name, (17., 2), "字号变化后成员行缓存重建为 17px、两行");
        // 参数指纹使 SceneCache 整清 fences 时新条目从 4 起计；若条目保留，FenceRows 自己的几何键含
        // 字号/行盒/字体代次，也会重建并累加为 8。两条路径都不得沿用旧 12px 列表。
        assert!(matches!(cache.fence_rows["f"].records, 4 | 8), "字号变化后行缓存必须重建而不是沿用旧列表：{}", cache.fence_rows["f"].records);
        // 缩小：轨道仍不低于 28，行盒与成员名字号变小。
        let p12 = ApplicationPreferences { font_size: 12, ..p13.clone() };
        let tiny = draw(&p12, &mut cache);
        assert_eq!(tiny.header, 28., "标准 12 的标题轨道仍保底 28");
        let tiny_name = tiny
            .list
            .commands()
            .iter()
            .find_map(|command| match command
            {
                DrawCommand::Text { text, size, .. } if text == "a" => Some(*size),
                _ => None,
            })
            .expect("12 成员名");
        assert_eq!(tiny_name, 11., "标准 12 → 成员名 11px");
    }

    /// 桌面项/围栏成员的行顶 2px 焦点条：悬停与选中都按同款曲线从左展开；选中集合槽与悬停槽各自计时、
    /// 互不打架；切换选中重播、清空后再选重播；关闭界面动效直接整条。
    #[test]
    fn desktop_rows_animate_top_focus_bar_for_hover_and_selection()
    {
        use crate::native_ui::render::input::TargetKind;
        let root = std::env::temp_dir().join(format!("desktop-tools-row-bar-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default()));
        let folder = root.join("主题-行条");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("manifest.ini"), "[plugin]\nid = plugin.test-row-bar\nname = 主题-行条\nversion = 1.0.0\nrole = theme\n").unwrap();
        std::fs::write(folder.join("theme.json"), r##"{ "appearance": {}, "ui": { "decoration.focus.style": "top", "decoration.focus.durationMs": 200, "decoration.selection.style": "wash", "decoration.ticks.style": "corners" } }"##).unwrap();
        let animated = ApplicationPreferences { theme_plugin_id: Some("plugin.test-row-bar".into()), plugin_directory: root.to_string_lossy().to_string(), follow_system_reduced_motion: false, interface_animations: true, ..Default::default() };
        let reduced = ApplicationPreferences { interface_animations: false, ..animated.clone() };
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "components": [],
            "unclassifiedItems": [
                { "stableReference": "item:a", "monitorId": "A", "position": { "left": 40., "top": 40. }, "zIndex": 1 },
                { "stableReference": "item:b", "monitorId": "A", "position": { "left": 130., "top": 40. }, "zIndex": 1 }
            ],
            "fences": [{ "id": "f", "title": "围栏", "monitorId": "A", "bounds": { "left": 0, "top": 200, "width": 320, "height": 160 }, "members": ["m1", "m2"], "layoutMode": "list", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 160, "zIndex": 1 }]
        }))
        .unwrap();
        let g = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, 800, 600), DpiScale::new(96));
        let params = UiParams::load(&animated);
        let layout = scene_blocks(&scene, &animated, "A", g, None, None, None, None, None, &params);
        let item_a = layout.iter().find(|block| block.kind == TargetKind::Item && block.id == "item:a").expect("桌面项 a").rect;
        let item_b = layout.iter().find(|block| block.kind == TargetKind::Item && block.id == "item:b").expect("桌面项 b").rect;
        let fence = layout.iter().find(|block| block.id == "f").expect("围栏");
        let member = |id: &str| fence.members.iter().find(|(name, _)| name == id).map(|(_, rect)| *rect).unwrap_or_else(|| panic!("围栏成员 {id}"));
        let (m1, m2) = (member("m1"), member("m2"));
        let focus = crate::native_ui::render::theme::resolve(&animated).palette.resolve_name("--fence-focus-border").expect("主题焦点色");
        let now = std::cell::Cell::new(Instant::now());
        let mut motion = ScreenMotion::default();
        let mut draw = |prefs: &ApplicationPreferences, focus: Option<&str>, hover: Option<&str>, selected: &[String]| {
            let params = UiParams::load(prefs);
            let blocks = scene_blocks(&scene, prefs, "A", g, None, None, None, None, focus, &params);
            finish_blocks(blocks, prefs, g, &mut motion, now.get(), focus, hover, selected, &params)
        };
        // 某一行当前画出的行顶焦点条（高 2、RGB 与焦点色一致）：返回（宽度, 颜色）。
        let bar = |list: &DrawList, row: Rect| -> Option<(f32, Color)> {
            list.commands().iter().find_map(|command| match command
            {
                DrawCommand::FillRoundRect { rect, color, .. } if rect.height == 2.0 && rect.x == row.x && rect.y == row.y && (color.0 & 0xFFFF_FF00) == (focus.0 & 0xFFFF_FF00) => Some((rect.width, *color)),
                _ => None,
            })
        };
        let advance = |millis: u64| now.set(now.get() + std::time::Duration::from_millis(millis));
        let selected = |ids: &[&str]| ids.iter().map(|id| (*id).to_string()).collect::<Vec<_>>();

        // 基准：无悬停、无选中时所有行都没有焦点条；同时清掉全局槽位，避免受其他用例影响。
        let plain = draw(&animated, None, None, &[]);
        assert!(bar(&plain, item_a).is_none() && bar(&plain, m1).is_none(), "无悬停/选中不画行顶焦点条");
        // 悬停桌面项：起点从左侧展开，中途是窄条，约 200ms 后铺满整行并恢复原透明度。
        let first = draw(&animated, None, Some("item:a"), &[]);
        assert!(bar(&first, item_a).is_none_or(|(width, _)| width < item_a.width * 0.5), "悬停首帧不应直接整条：{:?}", bar(&first, item_a));
        advance(25);
        let mid = bar(&draw(&animated, None, Some("item:a"), &[]), item_a).expect("悬停中途应画行顶焦点条");
        assert!(mid.0 > 0. && mid.0 < item_a.width, "悬停中途应是左侧展开的窄条：{mid:?} vs {item_a:?}");
        assert!((mid.1.0 & 0xFF) < 0xFF, "悬停中途透明度渐显：{mid:?}");
        advance(210);
        let done = bar(&draw(&animated, None, Some("item:a"), &[]), item_a).expect("悬停到点应保留整条");
        assert_eq!(done, (item_a.width, focus), "悬停到点铺满整行并恢复原色");
        // 悬停围栏成员：同一套动画，条画在成员行矩形上。
        let _ = draw(&animated, None, Some("m1"), &[]);
        advance(25);
        let m1_bar = bar(&draw(&animated, None, Some("m1"), &[]), m1).expect("围栏成员悬停中途应有行顶焦点条");
        assert!(m1_bar.0 > 0. && m1_bar.0 < m1.width, "围栏成员悬停也是左侧展开的窄条：{m1_bar:?} vs {m1:?}");
        advance(210);
        let m1_done = draw(&animated, None, Some("m1"), &[]);
        assert_eq!(bar(&m1_done, m1).map(|(width, _)| width), Some(m1.width), "围栏成员悬停到点整条");
        assert!(bar(&m1_done, m2).is_none(), "未悬停成员不画条");
        // 选中桌面项：与悬停同一套展开；切换选中项时旧条消失、新条重新展开。
        let sel_a = selected(&["item:a"]);
        let sel_b = selected(&["item:b"]);
        let first = draw(&animated, None, None, &sel_a);
        assert!(bar(&first, item_a).is_none_or(|(width, _)| width < item_a.width * 0.5), "选中首帧不应直接整条：{:?}", bar(&first, item_a));
        advance(25);
        let picked = bar(&draw(&animated, None, None, &sel_a), item_a).expect("选中中途应画行顶焦点条");
        assert!(picked.0 > 0. && picked.0 < item_a.width, "选中中途应是左侧展开的窄条：{picked:?} vs {item_a:?}");
        advance(210);
        let picked_done = bar(&draw(&animated, None, None, &sel_a), item_a).expect("选中到点应保留整条");
        assert_eq!(picked_done, (item_a.width, focus), "选中到点铺满整行并恢复原色");
        let _ = draw(&animated, None, None, &sel_b);
        advance(25);
        let switched = draw(&animated, None, None, &sel_b);
        assert!(bar(&switched, item_a).is_none(), "取消选中的项不再画条");
        let b_mid = bar(&switched, item_b).expect("新选中项中途应重新展开");
        assert!(b_mid.0 > 0. && b_mid.0 < item_b.width, "新选中项从头展开：{b_mid:?} vs {item_b:?}");
        advance(210);
        assert_eq!(bar(&draw(&animated, None, None, &sel_b), item_b).map(|(width, _)| width), Some(item_b.width), "新选中项到点整条");
        // 选中桌面项与围栏成员共存，并叠加悬停另一项：选中集合槽与悬停槽各自计时互不打架。
        let sel_mix = selected(&["item:a", "m1"]);
        let _ = draw(&animated, None, None, &sel_mix);
        let _ = draw(&animated, None, Some("item:b"), &sel_mix);
        advance(25);
        let mix = draw(&animated, None, Some("item:b"), &sel_mix);
        let m1_mid = bar(&mix, m1).expect("选中的围栏成员中途应展开");
        assert!(m1_mid.0 > 0. && m1_mid.0 < m1.width, "选中成员从头展开：{m1_mid:?} vs {m1:?}");
        let b_hover = bar(&mix, item_b).expect("同时悬停的未选中项也应展开");
        assert!(b_hover.0 > 0. && b_hover.0 < item_b.width, "悬停项与选中项各自计时：{b_hover:?} vs {item_b:?}");
        advance(210);
        let ready = draw(&animated, None, Some("item:b"), &sel_mix);
        assert_eq!(bar(&ready, item_a).map(|(width, _)| width), Some(item_a.width), "选中项到点整条");
        assert_eq!(bar(&ready, m1).map(|(width, _)| width), Some(m1.width), "选中成员到点整条");
        assert_eq!(bar(&ready, item_b).map(|(width, _)| width), Some(item_b.width), "悬停项到点整条");
        // 清空选中后再选同一项：槽位已清，重新从窄条展开而不是沿用旧时刻直接整条。
        assert!(bar(&draw(&animated, None, None, &[]), item_a).is_none(), "清空选中后不画条");
        let _ = draw(&animated, None, None, &sel_a);
        advance(25);
        let again = bar(&draw(&animated, None, None, &sel_a), item_a).expect("再次选中同一项中途应重新展开");
        assert!(again.0 > 0. && again.0 < item_a.width, "再次选中同一项重新展开：{again:?} vs {item_a:?}");
        advance(210);
        assert_eq!(bar(&draw(&animated, None, None, &sel_a), item_a).map(|(width, _)| width), Some(item_a.width), "再次选中到点整条");
        // 关闭界面动效：悬停与选中都直接整条、原色，不播动画。
        let still_hover = draw(&reduced, None, Some("item:a"), &[]);
        assert_eq!(bar(&still_hover, item_a), Some((item_a.width, focus)), "关闭动效悬停立即整条");
        let still_pick = draw(&reduced, None, None, &sel_mix);
        assert_eq!(bar(&still_pick, item_a), Some((item_a.width, focus)), "关闭动效选中桌面项立即整条");
        assert_eq!(bar(&still_pick, m1), Some((m1.width, focus)), "关闭动效选中成员立即整条");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// 多屏轮流重绘：另一屏的收尾（本屏无悬停/无选中）不能清掉当前屏正在展开的行动画槽，
    /// 否则每帧重新计时，橙条停在起点（宽度≈0）看不到，还会叠生唤醒线程。
    #[test]
    fn other_screen_repaint_does_not_restart_row_focus_bar()
    {
        use crate::native_ui::render::input::TargetKind;
        // 显示器取独立名字：槽位按显示器隔离，避免与并行运行的单屏用例共用 "A" 槽互相清空。
        let (monitor_a, monitor_b) = ("TEST-MON-A", "TEST-MON-B");
        let root = std::env::temp_dir().join(format!("desktop-tools-row-bar-screens-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default()));
        let folder = root.join("主题-多屏行条");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("manifest.ini"), "[plugin]\nid = plugin.test-row-bar-screens\nname = 主题-多屏行条\nversion = 1.0.0\nrole = theme\n").unwrap();
        std::fs::write(folder.join("theme.json"), r##"{ "appearance": {}, "ui": { "decoration.focus.style": "top", "decoration.focus.durationMs": 200, "decoration.selection.style": "wash", "decoration.ticks.style": "corners" } }"##).unwrap();
        let animated = ApplicationPreferences { theme_plugin_id: Some("plugin.test-row-bar-screens".into()), plugin_directory: root.to_string_lossy().to_string(), follow_system_reduced_motion: false, interface_animations: true, ..Default::default() };
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "components": [],
            "unclassifiedItems": [
                { "stableReference": "item:a", "monitorId": monitor_a, "position": { "left": 40., "top": 40. }, "zIndex": 1 }
            ],
            "fences": [{ "id": "f", "title": "围栏", "monitorId": monitor_a, "bounds": { "left": 0, "top": 200, "width": 320, "height": 160 }, "members": ["m1", "m2"], "layoutMode": "list", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 160, "zIndex": 1 }]
        }))
        .unwrap();
        let g = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, 800, 600), DpiScale::new(96));
        let params = UiParams::load(&animated);
        let layout = scene_blocks(&scene, &animated, monitor_a, g, None, None, None, None, None, &params);
        let item_a = layout.iter().find(|block| block.kind == TargetKind::Item && block.id == "item:a").expect("桌面项 a").rect;
        let fence = layout.iter().find(|block| block.id == "f").expect("围栏");
        let m1 = fence.members.iter().find(|(name, _)| name == "m1").map(|(_, rect)| *rect).expect("围栏成员 m1");
        let focus = crate::native_ui::render::theme::resolve(&animated).palette.resolve_name("--fence-focus-border").expect("主题焦点色");
        let now = std::cell::Cell::new(Instant::now());
        let motions = [std::cell::RefCell::new(ScreenMotion::default()), std::cell::RefCell::new(ScreenMotion::default())];
        let paint = |monitor: &str, hover: Option<&str>, selected: &[String]| {
            let params = UiParams::load(&animated);
            let blocks = scene_blocks(&scene, &animated, monitor, g, None, None, None, None, None, &params);
            finish_blocks(blocks, &animated, g, &mut motions[usize::from(monitor == monitor_b)].borrow_mut(), now.get(), None, hover, selected, &params)
        };
        // 某一行当前画出的行顶焦点条（高 2、RGB 与焦点色一致）：返回（宽度, 颜色）。
        let bar = |list: &DrawList, row: Rect| -> Option<(f32, Color)> {
            list.commands().iter().find_map(|command| match command
            {
                DrawCommand::FillRoundRect { rect, color, .. } if rect.height == 2.0 && rect.x == row.x && rect.y == row.y && (color.0 & 0xFFFF_FF00) == (focus.0 & 0xFFFF_FF00) => Some((rect.width, *color)),
                _ => None,
            })
        };
        let advance = |millis: u64| now.set(now.get() + std::time::Duration::from_millis(millis));
        let none_selected: Vec<String> = Vec::new();
        // B 屏（空场景）：被唤醒重绘时没有悬停/选中目标，只能清理自己的槽位。
        let other_screen = || { let _ = paint(monitor_b, None, &none_selected); };

        // 悬停桌面项：A 屏起始后 B 屏连续重绘，A 屏的条仍按原起点继续展开而不是回到 0。
        let _ = paint(monitor_a, None, &none_selected);
        let first = paint(monitor_a, Some("item:a"), &none_selected);
        assert!(bar(&first, item_a).is_none_or(|(width, _)| width < item_a.width * 0.5), "悬停首帧应从起点展开");
        other_screen();
        advance(25);
        other_screen();
        let mid = bar(&paint(monitor_a, Some("item:a"), &none_selected), item_a).expect("另一屏重绘后本屏悬停条应继续展开并可见");
        assert!(mid.0 > item_a.width * 0.05 && mid.0 < item_a.width, "本屏悬停条应处于展开中途而非被重置：{mid:?} vs {item_a:?}");
        other_screen();
        advance(210);
        other_screen();
        assert_eq!(bar(&paint(monitor_a, Some("item:a"), &none_selected), item_a), Some((item_a.width, focus)), "另一屏重绘不影响本屏悬停条到点整条");

        // 围栏成员悬停同理。
        let _ = paint(monitor_a, None, &none_selected);
        other_screen();
        let _ = paint(monitor_a, Some("m1"), &none_selected);
        other_screen();
        advance(25);
        other_screen();
        let m1_bar = bar(&paint(monitor_a, Some("m1"), &none_selected), m1).expect("另一屏重绘后围栏成员悬停条应继续展开并可见");
        assert!(m1_bar.0 > m1.width * 0.05 && m1_bar.0 < m1.width, "围栏成员悬停条不应被另一屏重置：{m1_bar:?} vs {m1:?}");
        advance(210);
        other_screen();
        assert_eq!(bar(&paint(monitor_a, Some("m1"), &none_selected), m1).map(|(width, _)| width), Some(m1.width), "围栏成员悬停到点整条且不受另一屏重绘影响");

        // 选中槽同理：A 屏选中桌面项后 B 屏重绘不得清掉 A 屏的选中动画。
        let picked = vec!["item:a".to_string()];
        let _ = paint(monitor_a, None, &none_selected);
        other_screen();
        let first = paint(monitor_a, None, &picked);
        assert!(bar(&first, item_a).is_none_or(|(width, _)| width < item_a.width * 0.5), "选中首帧应从起点展开");
        other_screen();
        advance(25);
        other_screen();
        let mid = bar(&paint(monitor_a, None, &picked), item_a).expect("另一屏重绘后本屏选中条应继续展开并可见");
        assert!(mid.0 > item_a.width * 0.05 && mid.0 < item_a.width, "选中条不应被另一屏重置：{mid:?} vs {item_a:?}");
        other_screen();
        advance(210);
        other_screen();
        assert_eq!(bar(&paint(monitor_a, None, &picked), item_a), Some((item_a.width, focus)), "另一屏重绘不影响本屏选中条到点整条");
        other_screen();
        let _ = paint(monitor_a, None, &none_selected);
        let _ = std::fs::remove_dir_all(&root);
    }
}

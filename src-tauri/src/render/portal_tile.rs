//! 文件夹门户内容：导航（上一级 / 根目录 / 折叠面包屑）、目录列表与滚动、加载·空·错误状态。
//!
//! 基准是旧 WebView 的 `FolderPortalSurface.tsx` / `FolderPortal.tsx` / `FolderPortal.css`，
//! 以下数值对应旧页面布局（宽 480×360 内容盒 476×328）：
//! - 内容盒 = 格子内容视口（`.desktop-tile-viewport`：四周内缩 2、标题轨道下 2）；
//! - 门户内边距 1，导航轨道 28；上一级 / 根目录按钮 30×25、图标 16；
//! - 面包屑基准字号 12、节点间距 4、分隔符左右各 4；
//! - 滚动内容区内边距 8；列表行高 = 名称行高 + 上下内边距 4×2 + 边框 1×2（13px 时 29），
//!   图标槽 16、名称 13、图标与名称间距 8；
//! - 状态行字号 13、左右外边距 8、上下外边距 28；错误态附「重试」行内动作。
//!
//! 规范未规定、由本实现自定的值标「自定」。图标是旧 CSS 的 folder/file 图形（不是 Shell 图像）。

use super::{
    draw::{Color, DrawCommand, DrawList, Rect, TextAlign},
    text_metrics,
};

/// 导航轨道最低高（`文件夹门户.md`「导航轨道最低 28px」）。
pub const NAV_HEIGHT: f32 = 28.0;
/// 门户内边距（`.folder-portal { padding: 1px }`）。
pub const PORTAL_PADDING: f32 = 1.0;
/// 滚动内容区内边距（`.folder-portal__content { padding: 8px }`）。
pub const CONTENT_PADDING: f32 = 8.0;
/// 导航横向内边距（`.folder-portal__breadcrumb { padding: 2px 4px }`）。
pub const NAV_PADDING_X: f32 = 4.0;
/// 导航按钮尺寸：16 图标 + 左右内边距 6 + 边框 1×2，高 19 行高 + 上下内边距 4 + 边框 2。
pub const NAV_BUTTON_WIDTH: f32 = 30.0;
pub const NAV_BUTTON_HEIGHT: f32 = 25.0;
/// 导航按钮间距（`.folder-portal__breadcrumb { gap: 2px }`）。
pub const NAV_GAP: f32 = 2.0;
/// 面包屑字号（`.folder-portal__breadcrumb ol { font-size: 12px }`）。
pub const CRUMB_FONT: f32 = 12.0;
/// 面包屑行高（浏览器 `normal` 在 12px 下为 17）。
pub const CRUMB_LINE_HEIGHT: f32 = 17.0;
/// 面包屑节点间距（`.folder-portal__breadcrumb ol { padding-left: 4px }`、分隔符左右各 4）。
pub const CRUMB_GAP: f32 = 4.0;
/// 祖先节点按钮的横向内边距（`li button { padding: 0 2px }`）。
pub const CRUMB_BUTTON_PADDING: f32 = 2.0;
/// 列表项图标与名称间距（`.folder-portal__items li { gap: 8px }`）。
pub const ITEM_GAP: f32 = 8.0;
/// 图标槽尺寸（`.folder-portal__icon { width: 16px; height: 16px }`）。
pub const ITEM_ICON: f32 = 16.0;
/// 文件夹图形高（`.folder-portal__icon--folder { height: 12px; margin-top: 3px }`）。
pub const ITEM_FOLDER_HEIGHT: f32 = 12.0;
pub const ITEM_FOLDER_TOP: f32 = 3.0;
/// 列表行内边距（`.folder-portal__items li { padding: 4px 6px }`）。
pub const ITEM_PADDING_X: f32 = 6.0;
pub const ITEM_PADDING_Y: f32 = 4.0;
/// 列表行最小高（`文件夹门户.md`「最小行高 28」）。
pub const ITEM_MIN_HEIGHT: f32 = 28.0;
/// 列表行圆角（`li { border-radius: 3px }`）。
pub const ITEM_RADIUS: f32 = 3.0;
/// 状态行外边距（`.folder-portal__state { margin: 28px 8px }`）。
pub const STATE_MARGIN_Y: f32 = 28.0;
pub const STATE_MARGIN_X: f32 = 8.0;
/// 名称行高系数（浏览器 `normal` 在 13px 下为 19，即 1.4615）。
pub const LINE_HEIGHT_RATIO: f32 = 1.4615;
/// 旧 CSS 的文件夹 / 文件图形底色与描边（不是主题令牌，也不是 Shell 图像）。
const FOLDER_FILL: Color = Color::rgba(0xF5, 0xD6, 0x8A, 0xFF);
const FOLDER_STROKE: Color = Color::rgba(0xE8, 0xBD, 0x62, 0xFF);
const FILE_FILL: Color = Color::rgba(0xF5, 0xF8, 0xF9, 0xFF);
const FILE_STROKE: Color = Color::rgba(0xA7, 0xB5, 0xBB, 0xFF);
/// 接口主题的次要色与错误色（`src/styles/global.css` 的 `--color-muted` / `--color-error`）。
const MUTED_DARK: Color = Color::rgba(0xA9, 0xB2, 0xBB, 0xFF);
const MUTED_LIGHT: Color = Color::rgba(0x68, 0x74, 0x81, 0xFF);
const ERROR_DARK: Color = Color::rgba(0xFD, 0xA2, 0x9B, 0xFF);
const ERROR_LIGHT: Color = Color::rgba(0xB4, 0x23, 0x18, 0xFF);

/// 一次门户读取的状态；错误与空目录必须可区分（旧 UI 的空态与错误态是两条分支）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PortalState
{
    /// 首次读取未返回：只有状态行，没有列表。
    #[default]
    Loading,
    /// 读取完成但没有条目。
    Empty,
    /// 有内容。
    Ready,
    /// 目录不可访问：错误正文 + 重试。
    Error,
}

impl PortalState
{
    /// 单行状态文案；错误态正文单独从 [`PortalView::error`] 取。
    pub fn label(self) -> &'static str
    {
        match self
        {
            Self::Loading => "正在读取目录…",
            Self::Empty => "此文件夹为空",
            Self::Ready | Self::Error => "",
        }
    }
}

/// 一个目录条目（名称 + 是否目录）；排序由目录读取侧保证（目录优先、名称升序）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortalItem
{
    pub name: String,
    pub is_dir: bool,
}

/// 一个面包屑节点：显示名与可导航的绝对路径。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Breadcrumb
{
    pub label: String,
    pub path: String,
}

/// 只读的门户视图（会话状态在 [`super::portal_session`]，这里只给绘制与命中共用的一份快照）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PortalView
{
    /// 绑定根目录（绝对路径）。
    pub root: String,
    /// 当前浏览目录（绝对路径）。
    pub current: String,
    /// 根 → 当前的面包屑。
    pub breadcrumb: Vec<Breadcrumb>,
    /// 当前目录条目（目录读取侧已排序）。
    pub items: Vec<PortalItem>,
    pub state: PortalState,
    /// 错误正文（仅错误态）。
    pub error: Option<String>,
    /// 当前选中行；不持久化。
    pub selected: Option<usize>,
    /// 当前悬停行；不持久化。
    pub hover: Option<usize>,
}

/// 绘制颜色；调用方从主题与接口主题解析后传入。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PortalStyle
{
    pub text: Color,
    pub accent: Color,
    pub dark: bool,
}

impl PortalStyle
{
    /// 接口次要色（禁用的「上一级」与分隔符）。
    pub fn muted(&self) -> Color { if self.dark { MUTED_DARK } else { MUTED_LIGHT } }
    /// 错误正文色。
    pub fn error(&self) -> Color { if self.dark { ERROR_DARK } else { ERROR_LIGHT } }
}

/// 面包屑节点的绘制与命中信息。
#[derive(Clone, Debug, PartialEq)]
pub struct CrumbNode
{
    /// 显示文本（折叠节点是 `…`）。
    pub label: String,
    /// 在完整面包屑里的下标；折叠节点没有（不可导航）。
    pub index: Option<usize>,
    /// 文本绘制盒。
    pub text: Rect,
    /// 祖先节点的按钮盒（当前节点没有按钮）。
    pub button: Option<Rect>,
}

/// 一条可见列表行的几何。
#[derive(Clone, Debug, PartialEq)]
pub struct RowLayout
{
    /// 在 `view.items` 里的下标。
    pub index: usize,
    /// 行盒（不裁到视口；导出与命中都按布局盒）。
    pub rect: Rect,
    /// 图标槽。
    pub icon: Rect,
    /// 名称盒。
    pub name: Rect,
}

/// 一次布局的产物（内容盒局部 DIP）。
#[derive(Clone, Debug, PartialEq)]
pub struct PortalLayout
{
    /// 门户内容盒（= 格子内容视口）。
    pub content: Rect,
    /// 导航轨道。
    pub nav: Rect,
    /// 上一级按钮。
    pub back: Rect,
    /// 根目录按钮。
    pub root: Rect,
    /// 面包屑节点（绘制顺序）。
    pub crumbs: Vec<CrumbNode>,
    /// 独立滚动区域。
    pub scroll_area: Rect,
    /// 列表盒；加载中与错误态没有列表（`None`），空目录是 0 高。
    pub items: Option<Rect>,
    /// 与滚动区相交的行。
    pub rows: Vec<RowLayout>,
    /// 状态文本盒；就绪态没有。
    pub state: Option<Rect>,
    /// 错误态的「重试」按钮。
    pub retry: Option<Rect>,
    /// 覆盖式滚动条（轨道、滑块）。
    pub scrollbar: Option<(Rect, Rect)>,
    /// 实际采用的滚动偏移（已钳位）。
    pub scroll: f32,
    /// 可滚动范围。
    pub scroll_max: f32,
    /// 行高（随字号变化）。
    pub row_height: f32,
    /// 名称行高。
    pub line_height: f32,
    /// 名称与状态字号（界面字号偏好）。
    pub font_size: f32,
}

impl Default for PortalLayout
{
    /// 空布局：内容盒与各轨道都是零矩形；`layout_with` 会按真实内容重新填。
    fn default() -> Self
    {
        let zero = Rect::new(0.0, 0.0, 0.0, 0.0);
        Self { content: zero, nav: zero, back: zero, root: zero, crumbs: Vec::new(), scroll_area: zero, items: None, rows: Vec::new(), state: None, retry: None, scrollbar: None, scroll: 0.0, scroll_max: 0.0, row_height: 0.0, line_height: 0.0, font_size: 0.0 }
    }
}

/// 门户上的一次命中：导航、行内动作或列表行。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortalHit
{
    /// 上一级（根目录时禁用）。
    Back,
    /// 返回根目录。
    Root,
    /// 面包屑某一段（完整面包屑下标）。
    Crumb(usize),
    /// 列表行。
    Row(usize),
    /// 错误态「重试」。
    Retry,
}

/// 名称行高：浏览器 `normal` 按字号换算并取整（13 → 19）。
pub fn line_height(font_size: f32) -> f32 { (font_size.max(1.0) * LINE_HEIGHT_RATIO).round() }

/// 目录行高：名称行高 + 上下内边距 + 边框，且不低于规范的最小行高。
pub fn row_height(font_size: f32) -> f32 { (line_height(font_size).max(ITEM_ICON) + ITEM_PADDING_Y * 2.0 + 2.0).max(ITEM_MIN_HEIGHT) }

/// 门户内容盒：格子内容视口（四周内缩 2，标题轨道下 2）。折叠与悬浮标题由调用方传入的 header 决定。
pub fn content_box(tile: Rect, header: f32) -> Rect
{
    let top = (header + 2.0).min(tile.height.max(0.0));
    Rect::new(tile.x + 2.0, tile.y + top, (tile.width - 4.0).max(0.0), (tile.height - top - 2.0).max(0.0))
}

/// 默认测量：与旧页面同一套字体栈的真实宽度。
pub fn layout(view: &PortalView, content: Rect, scroll: f32, font_size: f32) -> PortalLayout { layout_with(view, content, scroll, font_size, |text, size, weight| text_metrics::caption_width(text, size, weight)) }

/// 可注入测量的布局：单测用固定测量，几何导出与常驻用真实测量。
pub fn layout_with(view: &PortalView, content: Rect, scroll: f32, font_size: f32, mut measure: impl FnMut(&str, f32, u16) -> f32) -> PortalLayout
{
    let mut layout = PortalLayout { content, row_height: row_height(font_size), line_height: line_height(font_size), font_size, scroll, ..Default::default() };
    if content.width <= 0.0 || content.height <= 0.0
    {
        return layout;
    }
    let inner = Rect::new(content.x + PORTAL_PADDING, content.y + PORTAL_PADDING, (content.width - PORTAL_PADDING * 2.0).max(0.0), (content.height - PORTAL_PADDING * 2.0).max(0.0));
    let nav_height = NAV_HEIGHT.min(inner.height);
    let nav = Rect::new(inner.x, inner.y, inner.width, nav_height);
    layout.nav = nav;
    // 导航按钮在轨道内垂直居中；图标按内容盒左上摆放（与旧按钮的内边距一致）。
    let button_y = nav.y + (nav_height - NAV_BUTTON_HEIGHT) / 2.0;
    let back = Rect::new(nav.x + NAV_PADDING_X, button_y, NAV_BUTTON_WIDTH, NAV_BUTTON_HEIGHT);
    let root = Rect::new(back.right() + NAV_GAP, button_y, NAV_BUTTON_WIDTH, NAV_BUTTON_HEIGHT);
    layout.back = back;
    layout.root = root;
    // 面包屑：超过三段折叠为「首 / … / 末两段」（旧实现按段数折叠，不按宽度）。
    let display: Vec<(usize, &Breadcrumb)> = if view.breadcrumb.len() > 3
    {
        let last = view.breadcrumb.len();
        vec![(0, &view.breadcrumb[0]), (usize::MAX, &view.breadcrumb[0]), (last - 2, &view.breadcrumb[last - 2]), (last - 1, &view.breadcrumb[last - 1])]
    }
    else
    {
        view.breadcrumb.iter().enumerate().collect()
    };
    let crumb_left = root.right() + NAV_GAP + NAV_PADDING_X;
    let crumb_right = (nav.right() - NAV_PADDING_X).max(crumb_left);
    let separator = measure("›", CRUMB_FONT, 400);
    let mut x = crumb_left;
    let mut nodes: Vec<CrumbNode> = Vec::new();
    for (position, (index, crumb)) in display.iter().enumerate()
    {
        let ellipsis = *index == usize::MAX;
        let current = !ellipsis && *index + 1 == view.breadcrumb.len();
        let label = if ellipsis { "…".to_string() } else { crumb.label.clone() };
        let text_width = measure(&label, CRUMB_FONT, 400);
        // 空间不足时按剩余宽度压缩节点（旧实现是整条面包屑 overflow hidden，不换行）。
        let available = (crumb_right - x).max(0.0);
        if available < 4.0
        {
            break;
        }
        let node_width = if ellipsis || current { text_width } else { text_width + CRUMB_BUTTON_PADDING * 2.0 }.min(available);
        let text_top = nav.y + (nav_height - CRUMB_LINE_HEIGHT) / 2.0;
        let button = (!ellipsis && !current).then(|| Rect::new(x, nav.y + (nav_height - CRUMB_LINE_HEIGHT - 3.0) / 2.0, node_width, CRUMB_LINE_HEIGHT + 3.0));
        let text_x = if button.is_some() { x + CRUMB_BUTTON_PADDING } else { x };
        let text = Rect::new(text_x, text_top, (node_width - (text_x - x)).max(0.0).min(text_width + 0.1), CRUMB_LINE_HEIGHT);
        nodes.push(CrumbNode { label, index: (!ellipsis).then_some(*index), text, button });
        x += node_width;
        if position + 1 < display.len()
        {
            x += CRUMB_GAP;
            if x + separator + CRUMB_GAP > crumb_right
            {
                break;
            }
            x += separator + CRUMB_GAP;
        }
    }
    layout.crumbs = nodes;
    // 滚动区：导航轨道之下，含内边距 8 的列表内容。
    let scroll_area = Rect::new(inner.x, nav.bottom(), inner.width, (inner.bottom() - nav.bottom()).max(0.0));
    layout.scroll_area = scroll_area;
    let list_x = scroll_area.x + CONTENT_PADDING;
    let list_y = scroll_area.y + CONTENT_PADDING;
    let list_width = (scroll_area.width - CONTENT_PADDING * 2.0).max(0.0);
    let list_height = (scroll_area.height - CONTENT_PADDING * 2.0).max(0.0);
    let total_height = view.items.len() as f32 * layout.row_height;
    let scroll_max = (total_height - list_height).max(0.0);
    layout.scroll_max = scroll_max;
    layout.scroll = scroll.clamp(0.0, scroll_max);
    // 状态行：状态盒宽 = 滚动区内部宽 - 左右外边距；空态与加载态一行，错误态按正文折行。
    let state_width = (scroll_area.width - CONTENT_PADDING * 2.0 - STATE_MARGIN_X * 2.0).max(0.0);
    match view.state
    {
        PortalState::Ready =>
        {
            layout.items = Some(Rect::new(list_x, list_y, list_width, total_height));
            for (index, item) in view.items.iter().enumerate()
            {
                let y = list_y + index as f32 * layout.row_height - layout.scroll;
                if y + layout.row_height <= scroll_area.y || y >= scroll_area.bottom()
                {
                    continue;
                }
                let row = Rect::new(list_x, y, list_width, layout.row_height);
                // 图标槽：行内边距 + 边框内，按名称行高居中；文件夹图形高 12，另加 3 的上外边距。
                let icon_height = if item.is_dir { ITEM_FOLDER_HEIGHT } else { ITEM_ICON };
                let offset = (layout.line_height - icon_height - if item.is_dir { ITEM_FOLDER_TOP } else { 0.0 }) / 2.0 + if item.is_dir { ITEM_FOLDER_TOP } else { 0.0 };
                let icon = Rect::new(row.x + 1.0 + ITEM_PADDING_X, row.y + 1.0 + ITEM_PADDING_Y + offset, ITEM_ICON, icon_height);
                let name_x = row.x + 1.0 + ITEM_PADDING_X + ITEM_ICON + ITEM_GAP;
                let name_width = (row.right() - 1.0 - ITEM_PADDING_X - name_x).max(0.0);
                let name = Rect::new(name_x, row.y + 1.0 + ITEM_PADDING_Y, name_width.min(measure(&item.name, font_size, 400)), layout.line_height);
                layout.rows.push(RowLayout { index, rect: row, icon, name });
            }
        }
        PortalState::Empty | PortalState::Loading =>
        {
            let state = Rect::new(list_x + STATE_MARGIN_X, list_y + STATE_MARGIN_Y, state_width, layout.line_height);
            layout.state = Some(state);
            if view.state == PortalState::Empty
            {
                layout.items = Some(Rect::new(list_x, state.bottom() + STATE_MARGIN_Y, list_width, 0.0));
            }
        }
        PortalState::Error =>
        {
            let message = view.error.as_deref().unwrap_or("无法访问绑定目录");
            let text_height = text_metrics::wrapped_height(message, font_size, 400, state_width).max(layout.line_height);
            let button_height = layout.line_height + 6.0;
            let state = Rect::new(list_x + STATE_MARGIN_X, list_y + STATE_MARGIN_Y, state_width, text_height + font_size + button_height);
            layout.state = Some(state);
            let button_width = measure("重试", font_size, 400) + 14.0;
            layout.retry = Some(Rect::new(state.x, state.y + text_height + font_size, button_width, button_height));
        }
    }
    // 覆盖式滚动条：列表超出可视区才画，4 DIP 宽。
    if scroll_max > 0.0 && scroll_area.height > 0.0
    {
        let thumb_height = (scroll_area.height * scroll_area.height / (total_height.max(1.0))).max(16.0).min(scroll_area.height);
        let travel = scroll_area.height - thumb_height;
        let progress = (layout.scroll / scroll_max).clamp(0.0, 1.0);
        let track = Rect::new(scroll_area.right() - 4.0, scroll_area.y, 4.0, scroll_area.height);
        layout.scrollbar = Some((track, Rect::new(track.x, scroll_area.y + travel * progress, 4.0, thumb_height)));
    }
    layout
}

/// 命中：导航按钮 → 行内动作 → 列表行；指针必须在内容盒内。
pub fn hit(layout: &PortalLayout, view: &PortalView, point: (f32, f32)) -> Option<PortalHit>
{
    let (x, y) = point;
    if !layout.content.contains(x, y)
    {
        return None;
    }
    if layout.back.contains(x, y)
    {
        return (view.breadcrumb.len() > 1).then_some(PortalHit::Back);
    }
    if layout.root.contains(x, y)
    {
        return Some(PortalHit::Root);
    }
    for node in &layout.crumbs
    {
        if let (Some(index), Some(button)) = (node.index, node.button)
            && button.contains(x, y)
            && index + 1 < view.breadcrumb.len()
        {
            return Some(PortalHit::Crumb(index));
        }
    }
    if let Some(retry) = layout.retry
        && retry.contains(x, y)
    {
        return Some(PortalHit::Retry);
    }
    if !layout.scroll_area.contains(x, y)
    {
        return None;
    }
    layout.rows.iter().find(|row| row.rect.contains(x, y)).map(|row| PortalHit::Row(row.index))
}

/// 绘制：导航、滚动列表或状态行；所有会进几何契约的元素就地打清单键。
pub fn draw(list: &mut DrawList, view: &PortalView, layout: &PortalLayout, style: &PortalStyle)
{
    if layout.content.width <= 0.0 || layout.content.height <= 0.0
    {
        return;
    }
    list.push(DrawCommand::PushClip { rect: layout.content });
    draw_nav(list, view, layout, style);
    list.push(DrawCommand::PushClip { rect: layout.scroll_area });
    match view.state
    {
        PortalState::Loading | PortalState::Empty | PortalState::Error => draw_state(list, view, layout, style),
        PortalState::Ready => draw_items(list, view, layout, style),
    }
    list.push(DrawCommand::PopClip);
    // 覆盖式滚动条只在已滚动时出现：旧实现是 WebView 的覆盖滚动条，静止时不占画面（自定）。
    if layout.scroll > 0.0
        && let Some((_, thumb)) = layout.scrollbar
    {
        list.push(DrawCommand::FillRoundRect { rect: thumb, radius: 2.0, color: style.text.with_alpha(0.45) });
    }
    list.push(DrawCommand::PopClip);
}

/// 导航：上一级、根目录、面包屑；禁用态用接口次要色，分隔符 70% 不透明。
fn draw_nav(list: &mut DrawList, view: &PortalView, layout: &PortalLayout, style: &PortalStyle)
{
    let can_back = view.breadcrumb.len() > 1;
    let muted = style.muted();
    let back_color = if can_back { style.text } else { muted };
    // 图标按按钮内容盒左上摆放：内边距 6 / 2、边框 1。
    draw_back_icon(list, Rect::new(layout.back.x + 7.0, layout.back.y + 3.0, ITEM_ICON, ITEM_ICON), back_color);
    draw_root_icon(list, Rect::new(layout.root.x + 7.0, layout.root.y + 3.0, ITEM_ICON, ITEM_ICON), style.text);
    for node in &layout.crumbs
    {
        list.push(DrawCommand::Caption { rect: node.text, text: node.label.clone(), size: CRUMB_FONT, weight: 400, color: style.text, align: TextAlign::Start });
    }
    // 分隔符：每个节点之后（末节点除外）；按节点盒右边界推位置，避免与折叠节点错位。
    let separator = text_metrics::caption_width("›", CRUMB_FONT, 400);
    for (position, node) in layout.crumbs.iter().enumerate()
    {
        if position + 1 == layout.crumbs.len()
        {
            break;
        }
        let x = if let Some(button) = node.button { button.right() } else { node.text.right() } + CRUMB_GAP;
        if x >= layout.nav.right() - NAV_PADDING_X
        {
            break;
        }
        list.push(DrawCommand::Caption { rect: Rect::new(x, node.text.y, separator.min(layout.nav.right() - NAV_PADDING_X - x), CRUMB_LINE_HEIGHT), text: "›".into(), size: CRUMB_FONT, weight: 400, color: style.text.with_alpha(0.7), align: TextAlign::Start });
    }
}

/// 列表：行底色（悬停 / 选中）、图标槽、名称；行盒与名称盒都按布局导出。
fn draw_items(list: &mut DrawList, view: &PortalView, layout: &PortalLayout, style: &PortalStyle)
{
    for row in &layout.rows
    {
        let selected = view.selected == Some(row.index);
        let hovered = view.hover == Some(row.index);
        if selected
        {
            let border = mix(style.accent, Color::rgba(0xFF, 0xFF, 0xFF, 0xFF), 0.7);
            list.push(DrawCommand::FillRoundRect { rect: row.rect, radius: ITEM_RADIUS, color: style.accent.with_alpha(0.32) });
            list.push(DrawCommand::StrokeRoundRect { rect: Rect::new(row.rect.x + 0.5, row.rect.y + 0.5, row.rect.width - 1.0, row.rect.height - 1.0), radius: ITEM_RADIUS, width: 1.0, color: border });
        }
        else if hovered
        {
            list.push(DrawCommand::FillRoundRect { rect: row.rect, radius: ITEM_RADIUS, color: style.accent.with_alpha(0.18) });
        }
        let item = &view.items[row.index];
        let (fill, stroke) = if item.is_dir { (FOLDER_FILL, FOLDER_STROKE) } else { (FILE_FILL, FILE_STROKE) };
        list.push(DrawCommand::FillRoundRect { rect: row.icon, radius: 0.0, color: fill });
        list.push(DrawCommand::StrokeRoundRect { rect: Rect::new(row.icon.x + 0.5, row.icon.y + 0.5, (row.icon.width - 1.0).max(0.0), (row.icon.height - 1.0).max(0.0)), radius: 0.0, width: 1.0, color: stroke });
        // 名称单行绘制使用整行剩余宽度。
        let paint = Rect::new(row.name.x, row.name.y, (row.rect.right() - 1.0 - ITEM_PADDING_X - row.name.x).max(0.0), row.name.height);
        list.push(DrawCommand::Caption { rect: paint, text: item.name.clone(), size: layout.font_size, weight: 400, color: style.text, align: TextAlign::Start });
    }
}

/// 状态：加载 / 空 / 错误。错误态整块打状态键（含正文与重试按钮的容器），并画行内「重试」。
fn draw_state(list: &mut DrawList, view: &PortalView, layout: &PortalLayout, style: &PortalStyle)
{
    let Some(state) = layout.state
    else
    {
        return;
    };
    let size = layout.font_size;
    match view.state
    {
        PortalState::Error =>
        {
            let message = view.error.as_deref().unwrap_or("无法访问绑定目录");
            list.push(DrawCommand::Text { rect: state, text: message.to_string(), size, weight: 400, color: style.error(), align: TextAlign::Start, max_lines: 0 });
            if let Some(retry) = layout.retry
            {
                list.push(DrawCommand::Text { rect: retry, text: "重试".into(), size, weight: 400, color: style.error(), align: TextAlign::Center, max_lines: 1 });
            }
        }
        _ =>
        {
            list.push(DrawCommand::Text { rect: state, text: view.state.label().to_string(), size, weight: 400, color: style.text, align: TextAlign::Start, max_lines: 1 });
        }
    }

}

/// 上一级图标（旧 SVG `m9 14-5-5 5-5` + `M4 9h10a6 6 0 0 1 6 6v1` 的 16 DIP 版本）。
fn draw_back_icon(list: &mut DrawList, area: Rect, color: Color)
{
    let unit = area.width / 24.0;
    let point = |x: f32, y: f32| (area.x + x * unit, area.y + y * unit);
    stroke_polyline(list, &[point(9.0, 14.0), point(4.0, 9.0), point(9.0, 4.0)], 2.0 * unit, color);
    stroke_polyline(list, &[point(4.0, 9.0), point(12.0, 9.0), point(15.0, 9.4), point(17.5, 10.8), point(19.2, 13.0), point(20.0, 15.6), point(20.0, 17.0)], 2.0 * unit, color);
}

/// 根目录图标（旧 SVG 屋顶 + 墙体 + 门三段折线）。
fn draw_root_icon(list: &mut DrawList, area: Rect, color: Color)
{
    let unit = area.width / 24.0;
    let point = |x: f32, y: f32| (area.x + x * unit, area.y + y * unit);
    stroke_polyline(list, &[point(3.0, 9.0), point(12.0, 2.0), point(21.0, 9.0)], 2.0 * unit, color);
    stroke_polyline(list, &[point(5.0, 8.0), point(5.0, 20.0), point(19.0, 20.0), point(19.0, 8.0)], 2.0 * unit, color);
    stroke_polyline(list, &[point(9.0, 20.0), point(9.0, 14.0), point(15.0, 14.0), point(15.0, 20.0)], 2.0 * unit, color);
}

/// 把折线画成 1.33 DIP 的描边：每段生成一个四边形，不引入新的绘制指令类型。
fn stroke_polyline(list: &mut DrawList, points: &[(f32, f32)], width: f32, color: Color)
{
    let half = (width / 2.0).max(0.3);
    for pair in points.windows(2)
    {
        let (x1, y1) = pair[0];
        let (x2, y2) = pair[1];
        let (dx, dy) = (x2 - x1, y2 - y1);
        let length = (dx * dx + dy * dy).sqrt();
        if length < f32::EPSILON
        {
            continue;
        }
        let (nx, ny) = (-dy / length * half, dx / length * half);
        list.push(DrawCommand::FillPolygon { points: vec![(x1 + nx, y1 + ny), (x2 + nx, y2 + ny), (x2 - nx, y2 - ny), (x1 - nx, y1 - ny)], color });
    }
}

/// 两个颜色按比例混合：`t = 0` 取 `a`，`t = 1` 取 `b`（只混 RGB，alpha 取 `a`）。
fn mix(a: Color, b: Color, t: f32) -> Color
{
    let channel = |shift: u32| {
        let av = ((a.0 >> shift) & 0xFF) as f32;
        let bv = ((b.0 >> shift) & 0xFF) as f32;
        (av + (bv - av) * t).round() as u32
    };
    Color((channel(24) << 24) | (channel(16) << 16) | (channel(8) << 8) | (a.0 & 0xFF))
}

#[cfg(test)]
mod tests
{
    use super::*;

    /// 固定测量：全角 1em、ASCII 0.55em，避免单测依赖系统字体。
    fn measure(text: &str, size: f32, _weight: u16) -> f32 { text.chars().map(|character| if (character as u32) > 0x2E80 { size } else { size * 0.55 }).sum() }

    fn view(state: PortalState, items: usize) -> PortalView { PortalView { root: "C:\\资料".into(), current: "C:\\资料".into(), breadcrumb: vec![Breadcrumb { label: "资料".into(), path: "C:\\资料".into() }], items: (0..items).map(|index| PortalItem { name: format!("素材文件 {index}.pdf"), is_dir: index % 4 == 0 }).collect(), state, error: None, selected: None, hover: None } }

    /// 内容盒与导航按旧视口几何：480×360 的格子 → 内容 476×328、导航 3,31·474×28。
    #[test]
    fn geometry_matches_reference_boxes()
    {
        let tile = Rect::new(0.0, 0.0, 480.0, 360.0);
        let content = content_box(tile, 28.0);
        assert_eq!(content, Rect::new(2.0, 30.0, 476.0, 328.0), "门户内容盒 = 内容视口");
        let layout = layout_with(&view(PortalState::Ready, 18), content, 0.0, 13.0, measure);
        assert_eq!(layout.nav, Rect::new(3.0, 31.0, 474.0, 28.0), "导航轨道");
        assert_eq!(layout.back, Rect::new(7.0, 32.5, 30.0, 25.0), "上一级按钮");
        assert_eq!(layout.root, Rect::new(39.0, 32.5, 30.0, 25.0), "根目录按钮");
        assert_eq!(layout.scroll_area, Rect::new(3.0, 59.0, 474.0, 298.0), "独立滚动区");
        assert_eq!(layout.row_height, 29.0, "13px 行高 19 + 内边距 8 + 边框 2");
        let items = layout.items.expect("有内容必须有列表盒");
        assert_eq!(items, Rect::new(11.0, 67.0, 458.0, 522.0), "列表盒（18 × 29）");
        let first = &layout.rows[0];
        assert_eq!(first.rect, Rect::new(11.0, 67.0, 458.0, 29.0), "首行");
        assert_eq!(first.icon, Rect::new(18.0, 77.0, 16.0, 12.0), "首条是目录：文件夹图形 16×12");
        assert_eq!(first.name.x, 42.0, "名称起点 = 行起点 + 1 + 6 + 16 + 8");
        assert_eq!(first.name.height, 19.0, "名称行高");
        assert_eq!(layout.rows[1].icon, Rect::new(18.0, 102.5, 16.0, 16.0), "文件图形 16×16 垂直居中");
    }

    /// 窄尺寸与旧契约一致：260×300 → 内容 256×268。
    #[test]
    fn narrow_content_box_matches_reference()
    {
        let content = content_box(Rect::new(0.0, 0.0, 260.0, 300.0), 28.0);
        assert_eq!(content, Rect::new(2.0, 30.0, 256.0, 268.0));
        let layout = layout_with(&view(PortalState::Ready, 18), content, 0.0, 13.0, measure);
        assert_eq!(layout.items.expect("列表盒"), Rect::new(11.0, 67.0, 238.0, 522.0));
    }

    /// 空目录：状态行一行高，列表节点仍在（0 高）且位于状态行下方。
    #[test]
    fn empty_state_keeps_zero_height_list()
    {
        let content = content_box(Rect::new(0.0, 0.0, 480.0, 360.0), 28.0);
        let layout = layout_with(&view(PortalState::Empty, 0), content, 0.0, 13.0, measure);
        let state = layout.state.expect("空目录有状态行");
        assert_eq!(state, Rect::new(19.0, 95.0, 442.0, 19.0));
        assert_eq!(layout.items.map(|items| (items.x, items.y, items.width, items.height)), Some((11.0, 142.0, 458.0, 0.0)));
        assert!(layout.rows.is_empty());
    }

    /// 加载中与错误：加载只有状态行且没有列表；错误有正文、重试按钮与整块状态盒。
    #[test]
    fn loading_and_error_are_distinguishable()
    {
        let content = content_box(Rect::new(0.0, 0.0, 480.0, 360.0), 28.0);
        let loading = layout_with(&view(PortalState::Loading, 0), content, 0.0, 13.0, measure);
        assert!(loading.items.is_none(), "加载中没有列表");
        assert_eq!(loading.retry, None);
        assert_eq!(loading.state.expect("加载状态行").height, 19.0);
        let mut error_view = view(PortalState::Error, 0);
        error_view.error = Some("拒绝访问".into());
        let error = layout_with(&error_view, content, 0.0, 13.0, measure);
        assert!(error.items.is_none(), "错误态没有列表");
        let state = error.state.expect("错误状态盒");
        assert_eq!((state.x, state.y, state.width, state.height), (19.0, 95.0, 442.0, 57.0), "错误盒高 = 正文 19 + 段距 13 + 按钮 25");
        let retry = error.retry.expect("错误态必须有重试");
        assert_eq!((retry.x, retry.y, retry.height), (19.0, 127.0, 25.0));
        assert!(retry.width >= 38.0, "重试按钮至少容纳两字：{}", retry.width);
    }

    /// 折叠面包屑：超过三段时显示 首 + … + 末两段；当前段不可导航，祖先段可导航。
    #[test]
    fn breadcrumb_folds_middle_segments()
    {
        let content = content_box(Rect::new(0.0, 0.0, 480.0, 360.0), 28.0);
        let mut deep = view(PortalState::Ready, 1);
        deep.breadcrumb = ["资料", "项目", "设计稿", "界面"].into_iter().map(|label| Breadcrumb { label: label.into(), path: format!("C:\\资料\\{label}") }).collect();
        let layout = layout_with(&deep, content, 0.0, 13.0, measure);
        let labels: Vec<&str> = layout.crumbs.iter().map(|node| node.label.as_str()).collect();
        assert_eq!(labels, ["资料", "…", "设计稿", "界面"]);
        assert_eq!(layout.crumbs[1].button, None, "省略号不导航");
        assert_eq!(layout.crumbs[2].button.is_some(), true, "祖先段可导航");
        assert_eq!(layout.crumbs[3].index, Some(3));
        let hit = hit(&layout, &deep, (layout.crumbs[2].button.expect("祖先按钮").x + 1.0, layout.crumbs[2].button.expect("祖先按钮").y + 1.0));
        assert_eq!(hit, Some(PortalHit::Crumb(2)));
    }

    /// 滚动：18 行、可视 282 DIP → 可滚动范围 240；偏移钳位到上界；行随偏移上移。
    #[test]
    fn scroll_range_and_rows_follow_offset()
    {
        let content = content_box(Rect::new(0.0, 0.0, 260.0, 300.0), 28.0);
        let layout = layout_with(&view(PortalState::Ready, 18), content, 0.0, 13.0, measure);
        assert_eq!(layout.scroll_max, 522.0 - 222.0, "18×29 − (268−2−28−16)");
        let scrolled = layout_with(&view(PortalState::Ready, 18), content, 87.0, 13.0, measure);
        assert_eq!(scrolled.scroll, 87.0);
        assert_eq!(scrolled.rows[0].index, 2, "滚动后第 0–1 行完全滚出可视区，第 2 行仍与视口相交");
        assert_eq!(scrolled.rows[0].rect.y, 67.0 + 2.0 * 29.0 - 87.0, "行随滚动上移");
        let clamped = layout_with(&view(PortalState::Ready, 18), content, 9999.0, 13.0, measure);
        assert_eq!(clamped.scroll, clamped.scroll_max, "超过上界钳位");
        assert!(clamped.scrollbar.is_some(), "超出可视区必须有滚动条");
    }

    /// 命中：导航按钮、重试与行；行必须在滚动区内。
    #[test]
    fn hit_targets_are_separated()
    {
        let content = content_box(Rect::new(0.0, 0.0, 480.0, 360.0), 28.0);
        let mut root = view(PortalState::Ready, 3);
        let layout = layout_with(&root, content, 0.0, 13.0, measure);
        assert_eq!(hit(&layout, &root, (layout.back.x + 1.0, layout.back.y + 1.0)), None, "根目录时上一级禁用");
        assert_eq!(hit(&layout, &root, (layout.root.x + 1.0, layout.root.y + 1.0)), Some(PortalHit::Root));
        assert_eq!(hit(&layout, &root, (layout.rows[0].rect.x + 4.0, layout.rows[0].rect.y + 4.0)), Some(PortalHit::Row(0)));
        root.breadcrumb.push(Breadcrumb { label: "子目录".into(), path: "C:\\资料\\子目录".into() });
        let layout = layout_with(&root, content, 0.0, 13.0, measure);
        assert_eq!(hit(&layout, &root, (layout.back.x + 1.0, layout.back.y + 1.0)), Some(PortalHit::Back));
        let mut error_view = view(PortalState::Error, 0);
        error_view.error = Some("拒绝访问".into());
        let error = layout_with(&error_view, content, 0.0, 13.0, measure);
        let retry = error.retry.expect("错误态有重试");
        assert_eq!(hit(&error, &error_view, (retry.x + 2.0, retry.y + 2.0)), Some(PortalHit::Retry));
    }

    /// 绘制：显示目录条目，不画旧实现不存在的溢出提示。
    #[test]
    fn draw_shows_entries_without_overflow_hint()
    {
        let content = content_box(Rect::new(0.0, 0.0, 480.0, 360.0), 28.0);
        let data = view(PortalState::Ready, 3);
        let layout = layout_with(&data, content, 0.0, 13.0, measure);
        let style = PortalStyle { text: Color::rgba(0xE8, 0xEF, 0xF0, 0xFF), accent: Color::rgba(0x25, 0x63, 0xEB, 0xFF), dark: true };
        let mut list = DrawList::new();
        draw(&mut list, &data, &layout, &style);
        let texts: Vec<String> = list
            .commands()
            .iter()
            .filter_map(|command| match command
            {
                DrawCommand::Text { text, .. } | DrawCommand::Caption { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect();
        assert!(texts.contains(&data.items[0].name));
        assert!(!texts.iter().any(|text| text.contains("还有")), "旧 UI 没有溢出提示：{texts:?}");
    }
}

//! 门户几何与命中共用一份布局。
use super::*;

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
    /// 祖先节点的按钮盒（当前节点没有按钮；折叠省略号也是按钮，按同一套导航按钮几何）。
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
    /// 折叠省略号的按钮盒；没有折叠时为 `None`（根目录与不超过三段的路径）。
    pub folded: Option<Rect>,
    /// 被省略号折叠掉的完整面包屑下标（由浅到深），与 [`Self::folded_targets`] 同序。
    pub hidden: Vec<usize>,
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
        Self { content: zero, nav: zero, back: zero, root: zero, crumbs: Vec::new(), folded: None, hidden: Vec::new(), scroll_area: zero, items: None, rows: Vec::new(), state: None, retry: None, scrollbar: None, scroll: 0.0, scroll_max: 0.0, row_height: 0.0, line_height: 0.0, font_size: 0.0 }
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
    /// 折叠省略号：列出被折叠的祖先层级。
    Folded,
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
    // 面包屑：超过三段折叠为「首 / … / 末两段」（旧实现按段数折叠，不按宽度）；省略号也是导航按钮。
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
        let node_width = if current { text_width } else { text_width + CRUMB_BUTTON_PADDING * 2.0 }.min(available);
        let text_top = nav.y + (nav_height - CRUMB_LINE_HEIGHT) / 2.0;
        // 祖先段与折叠省略号都是导航按钮：旧页面 `li button` 统一 20 高、左右内距 2、无边框。
        let button = (!current).then(|| Rect::new(x, nav.y + (nav_height - CRUMB_LINE_HEIGHT - 3.0) / 2.0, node_width, CRUMB_LINE_HEIGHT + 3.0));
        let text_x = if button.is_some() { x + CRUMB_BUTTON_PADDING } else { x };
        let text = Rect::new(text_x, text_top, (node_width - (text_x - x)).max(0.0).min(text_width + 0.1), CRUMB_LINE_HEIGHT);
        if ellipsis
        {
            // 省略号真的画出来了才给菜单目标：根目录与不超过三段的路径没有折叠，不产生「隐藏层级」动作。
            layout.folded = button;
            layout.hidden = (1..view.breadcrumb.len().saturating_sub(2)).collect();
        }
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
    // 平铺：旧页面 `.folder-portal--tile` 的 auto-fill `minmax(68px,1fr)`、gap `8px 6px`，
    // 每格 48px 图标 + 名称、最小高 90、内距 4；列表仍按行高逐行。
    let tile = view.view == PortalViewMode::Tile;
    const TILE_MIN_WIDTH: f32 = 68.0;
    const TILE_HEIGHT: f32 = 90.0;
    const TILE_ICON: f32 = 48.0;
    const TILE_GAP_X: f32 = 6.0;
    const TILE_GAP_Y: f32 = 8.0;
    let columns = if tile { (((list_width + TILE_GAP_X) / (TILE_MIN_WIDTH + TILE_GAP_X)).floor() as usize).max(1) } else { 1 };
    let cell_width = if tile { ((list_width - TILE_GAP_X * columns.saturating_sub(1) as f32) / columns as f32).max(0.0) } else { list_width };
    let total_height = if tile
    {
        let rows = view.items.len().div_ceil(columns);
        if rows == 0 { 0.0 } else { rows as f32 * TILE_HEIGHT + (rows - 1) as f32 * TILE_GAP_Y }
    }
    else
    {
        view.items.len() as f32 * layout.row_height
    };
    if tile
    {
        layout.row_height = TILE_HEIGHT;
    }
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
                let (row, icon, name) = if tile
                {
                    let (col, line) = (index % columns, index / columns);
                    let y = list_y + line as f32 * (TILE_HEIGHT + TILE_GAP_Y) - layout.scroll;
                    if y + TILE_HEIGHT <= scroll_area.y || y >= scroll_area.bottom()
                    {
                        continue;
                    }
                    let row = Rect::new(list_x + col as f32 * (cell_width + TILE_GAP_X), y, cell_width, TILE_HEIGHT);
                    let icon = Rect::new(row.x + (cell_width - TILE_ICON) / 2.0, row.y + 4.0, TILE_ICON, TILE_ICON);
                    let name = Rect::new(row.x + 4.0, icon.bottom() + 4.0, (cell_width - 8.0).max(0.0), layout.line_height * 2.0);
                    (row, icon, name)
                }
                else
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
                    (row, icon, name)
                };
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
    // 折叠省略号：与祖先段共用导航按钮几何，命中先于各段判断。
    if let Some(folded) = layout.folded
        && folded.contains(x, y)
    {
        return Some(PortalHit::Folded);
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

impl PortalLayout
{
    /// 折叠省略号要列出的祖先层级：显示名 + 绝对路径，由浅到深。
    ///
    /// 只有真的画出了省略号按钮（[`Self::folded`]）才给目标；根目录、不超过三段的路径、
    /// 或窄到省略号被挤掉时返回 `None`，短路径因此不会凭空多出「隐藏层级」动作。
    /// 菜单项顺序与旧界面 `crumb.slice(1, -2)` 一致，选择项用该门户实例自己的导航动作切换。
    pub fn folded_targets(&self, breadcrumb: &[Breadcrumb]) -> Option<Vec<(String, String)>>
    {
        if self.folded.is_none() || self.hidden.is_empty()
        {
            return None;
        }
        let targets: Vec<(String, String)> = self.hidden.iter().filter_map(|index| breadcrumb.get(*index)).map(|node| (node.label.clone(), node.path.clone())).collect();
        (!targets.is_empty()).then_some(targets)
    }
}

/// 仍完整出现在滚动视口内的目标行名称盒：重命名编辑窗只贴合当前看得见的名称，不跟随滚出或裁切的行。
pub fn visible_name_rect(layout: &PortalLayout, index: usize) -> Option<Rect>
{
    let name = layout.rows.iter().find(|row| row.index == index)?.name; // 布局只保留与滚动区相交的行。
    let area = layout.scroll_area;
    (name.width > 0.0 && name.height > 0.0 && name.x >= area.x && name.y >= area.y && name.right() <= area.right() && name.bottom() <= area.bottom()).then_some(name)
}

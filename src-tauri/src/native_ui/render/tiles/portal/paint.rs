//! 将门户布局绘制成带几何键的指令。
use super::*;
use crate::native_ui::render::{draw::fit_center, thumbs::PortalIconProvider};

/// 绘制：导航、滚动列表或状态行；所有会进几何契约的元素就地打清单键。
pub fn draw(list: &mut DrawList, view: &PortalView, layout: &PortalLayout, style: &PortalStyle) { draw_with_folder_icon(list, view, layout, style, None::<&crate::native_ui::render::draw::ImageRef>, ""); }

/// 生产入口：图标提供者在列表与平铺共用同一个缓存；独立诊断和失败路径仍画内置图形。
/// `instance` 是门户实例 id，只用来隔离各门户的行顶焦点条动画槽位；独立诊断传空串共用默认槽位。
pub(in crate::native_ui::render) fn draw_with_folder_icon<P: PortalIconProvider + ?Sized>(list: &mut DrawList, view: &PortalView, layout: &PortalLayout, style: &PortalStyle, folder_icon: Option<&P>, instance: &str)
{
    if layout.content.width <= 0.0 || layout.content.height <= 0.0
    {
        return;
    }
    list.push(DrawCommand::PushClip { rect: layout.content });
    list.note_box(crate::native_ui::render::geometry_dump::keys::PORTAL_CONTENT, layout.content);
    list.note_box(crate::native_ui::render::geometry_dump::keys::PORTAL_BREADCRUMB, layout.nav);
    draw_nav(list, view, layout, style);
    list.push(DrawCommand::PushClip { rect: layout.scroll_area });
    match view.state
    {
        PortalState::Loading | PortalState::Empty | PortalState::Error => draw_state(list, view, layout, style),
        PortalState::Ready => draw_items(list, view, layout, style, folder_icon, instance),
    }
    list.push(DrawCommand::PopClip);
    // 只要有可滚动内容就画：顶部不画会让人以为这里没有更多内容。
    if let Some((_, thumb)) = layout.scrollbar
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
fn draw_items<P: PortalIconProvider + ?Sized>(list: &mut DrawList, view: &PortalView, layout: &PortalLayout, style: &PortalStyle, icons: Option<&P>, instance: &str)
{
    let Some(items) = layout.items
    else
    {
        return;
    };
    list.note_box(crate::native_ui::render::geometry_dump::keys::PORTAL_ITEMS, items);
    let rows = &style.row;
    // 行顶焦点条槽位按门户实例隔离：多个门户同帧绘制时只清理各自的槽位，不互相重置动画。
    let slot = if instance.is_empty() { "portal-row".to_string() } else { format!("portal-row:{instance}") };
    // 选中的行常亮整条；只有悬停的非选中行才播一次展开动画。
    let animating = view.hover.filter(|index| Some(*index) != view.selected);
    if rows.focus_top
    {
        match animating.map(|index| index.to_string())
        {
            Some(key) => _ = crate::native_ui::render::focus_bar::row_bar_progress(&slot, Some(&key), rows.animate, rows.duration_ms),
            None => _ = crate::native_ui::render::focus_bar::row_bar_progress(&slot, None, rows.animate, rows.duration_ms),
        }
    }
    for row in &layout.rows
    {
        list.note_rounded_box(crate::native_ui::render::geometry_dump::keys::PORTAL_ITEM, row.rect, ITEM_RADIUS);
        let selected = view.selected == Some(row.index);
        let hovered = view.hover == Some(row.index);
        let hair = Rect::new(row.rect.x + 0.5, row.rect.y + 0.5, row.rect.width - 1.0, row.rect.height - 1.0);
        if rows.wash
        {
            // 中性选中/悬停：行底用文字墨色低透明度提亮 + 1px 发丝边；橙色只出现在行顶条。
            if selected || hovered
            {
                let alpha = if selected { if hovered { 0.14 } else { 0.10 } } else { 0.06 };
                list.push(DrawCommand::FillRoundRect { rect: row.rect, radius: ITEM_RADIUS, color: rows.ink.with_alpha(alpha) });
                list.push(DrawCommand::StrokeRoundRect { rect: hair, radius: ITEM_RADIUS, width: 1.0, color: rows.border });
            }
        }
        else if selected
        {
            let border = mix(style.accent, Color::rgba(0xFF, 0xFF, 0xFF, 0xFF), 0.7);
            list.push(DrawCommand::FillRoundRect { rect: row.rect, radius: ITEM_RADIUS, color: style.accent.with_alpha(0.32) });
            list.push(DrawCommand::StrokeRoundRect { rect: hair, radius: ITEM_RADIUS, width: 1.0, color: border });
        }
        else if hovered
        {
            list.push(DrawCommand::FillRoundRect { rect: row.rect, radius: ITEM_RADIUS, color: style.accent.with_alpha(0.18) });
        }
        if rows.focus_top && (selected || hovered)
        {
            let progress = if selected
            {
                (1., 1.)
            }
            else
            {
                let key = row.index.to_string();
                crate::native_ui::render::focus_bar::row_bar_progress(&slot, Some(&key), rows.animate, rows.duration_ms)
            };
            if let Some(bar) = crate::native_ui::render::focus_bar::bar_command(row.rect, rows.focus, progress)
            {
                list.push(bar);
            }
        }
        let item = &view.items[row.index];
        // 图标事实与条目同序：按图标槽边长取原生尺寸的系统图标（列表 16、平铺 48）。
        let pixels = row.icon.width.round() as i32;
        let icon = view.icon_facts.get(row.index).and_then(|fact| icons.and_then(|icons| icons.item_icon(&fact.path, item.is_dir, fact.modified_unix, pixels)));
        match icon
        {
            Some(image) if image.width() > 0 && image.height() > 0 =>
            {
                // 文件夹图形槽比文件矮（12 vs 16），统一按 16 DIP 方形居中，系统图标本身是方形。
                let cell = Rect::new(row.icon.x, row.icon.y + (row.icon.height - row.icon.width) / 2., row.icon.width, row.icon.width);
                let rect = fit_center((image.width(), image.height()), cell);
                if rect.width > 0.0
                {
                    list.push_tagged(crate::native_ui::render::geometry_dump::keys::PORTAL_ITEM_ICON, DrawCommand::Image { rect, image: image.clone() });
                }
                else
                {
                    draw_item_fallback(list, row.icon, item.is_dir);
                }
            }
            _ => draw_item_fallback(list, row.icon, item.is_dir),
        }
        // 名称单行：旧列表是 span 自适应宽度、不换行。绘制用整行可用宽（页面不会在空格处提前断行），
        // 布局盒另记一条空文本注释：宽度是页面 span 的固有宽度，供几何契约逐项对账。
        if view.view == PortalViewMode::Tile
        {
            // 平铺：名称在图标下居中，最多两行（旧 `text-align: center`）；可见盒与契约盒同一个。
            list.push_tagged(crate::native_ui::render::geometry_dump::keys::PORTAL_ITEM_NAME, DrawCommand::Text { rect: row.name, text: item.name.clone(), size: layout.font_size, weight: 400, color: style.text, align: TextAlign::Center, max_lines: 2 });
        }
        else
        {
            let paint = Rect::new(row.name.x, row.name.y, (row.rect.right() - 1.0 - ITEM_PADDING_X - row.name.x).max(0.0), row.name.height);
            list.push(DrawCommand::Caption { rect: paint, text: item.name.clone(), size: layout.font_size, weight: 400, color: style.text, align: TextAlign::Start });
            list.push_tagged(crate::native_ui::render::geometry_dump::keys::PORTAL_ITEM_NAME, DrawCommand::Text { rect: row.name, text: String::new(), size: layout.font_size, weight: 400, color: style.text, align: TextAlign::Start, max_lines: 1 });
        }
    }
}

/// 没有任何可用位图时的内置图形：目录仍是黄色文件夹轮廓，文件仍是浅色文件轮廓。
fn draw_item_fallback(list: &mut DrawList, icon: Rect, is_dir: bool)
{
    let (fill, stroke) = if is_dir { (FOLDER_FILL, FOLDER_STROKE) } else { (FILE_FILL, FILE_STROKE) };
    list.push_tagged(crate::native_ui::render::geometry_dump::keys::PORTAL_ITEM_ICON, DrawCommand::FillRoundRect { rect: icon, radius: 0.0, color: fill });
    list.push(DrawCommand::StrokeRoundRect { rect: Rect::new(icon.x + 0.5, icon.y + 0.5, (icon.width - 1.0).max(0.0), (icon.height - 1.0).max(0.0)), radius: 0.0, width: 1.0, color: stroke });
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
            list.push_tagged(crate::native_ui::render::geometry_dump::keys::PORTAL_STATE, DrawCommand::Text { rect: state, text: message.to_string(), size, weight: 400, color: style.error(), align: TextAlign::Start, max_lines: 0 });
            if let Some(retry) = layout.retry
            {
                list.push(DrawCommand::Text { rect: retry, text: "重试".into(), size, weight: 400, color: style.error(), align: TextAlign::Center, max_lines: 1 });
            }
        }
        _ =>
        {
            list.push_tagged(crate::native_ui::render::geometry_dump::keys::PORTAL_STATE, DrawCommand::Text { rect: state, text: view.state.label().to_string(), size, weight: 400, color: style.text, align: TextAlign::Start, max_lines: 1 });
        }
    }
    // 空目录仍有列表节点（0 高），加载与错误态不画列表。
    if let Some(items) = layout.items
    {
        list.note_box(crate::native_ui::render::geometry_dump::keys::PORTAL_ITEMS, items);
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

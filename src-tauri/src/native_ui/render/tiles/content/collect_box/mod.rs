//! 收集行、预览来源、列表滚动、命中与绘制。
use super::*;

#[cfg(test)]
mod tests;

/// 拖动/点击滚动条时的偏移换算：指针相对滑块顶部的抓取偏移 `grab`，结果钳在 `0..max`。
pub(in crate::native_ui::render) fn collect_scroll_from_pointer(area: Rect, scroll_max: f32, pointer_y: f32, grab: f32) -> f32
{
    let total = (area.height + scroll_max).max(1.); // 内容总高 = 内容盒高 + 可滚动范围。
    let thumb_h = (area.height * area.height / total).max(16.).min(area.height);
    let travel = (area.height - thumb_h).max(0.);
    if travel <= 0. || scroll_max <= 0.
    {
        return 0.;
    }
    let progress = ((pointer_y - area.y - grab) / travel).clamp(0., 1.);
    progress * scroll_max
}

/// 收集箱的一行：标题 + 压缩空行后的摘要（最多三行由绘制侧截断）。
#[derive(Debug)]
pub(in crate::native_ui::render) struct CollectRow
{
    pub(super) title: String,
    pub(super) summary: String,
    pub(super) source: CollectSource, // 悬停预览的内容来源（图片或 Markdown）。
    pub(super) image: Option<crate::native_ui::render::draw::ImageRef>, // 图片条目的列表缩略图：解码首帧后共享像素。
}

/// 收集项预览来源：图片项给文件路径，其余给 Markdown 正文。
#[derive(Debug)]
pub(in crate::native_ui::render) enum CollectSource
{
    Markdown(String),
    Image(std::path::PathBuf),
}

/// 图片条目的列表缩略图：复用预览的首帧解码（格式白名单、尺寸上限），失败就不画图、不占位。
fn decode_thumbnail(path: &Path) -> Option<crate::native_ui::render::draw::ImageRef>
{
    let frame = crate::native_ui::render::preview::decode_first_frame(path).ok()?;
    let image = crate::backend::platform::windows::shell_image::ShellImage { width: frame.width as i32, height: frame.height as i32, bgra: frame.bgra, data_url: String::new() };
    Some(crate::native_ui::render::draw::ImageRef::new(std::sync::Arc::new(image)))
}

/// 收集项 → 列表行：标题/摘要按类型与可用性取页面口径（文本取首个 Markdown 标题或文件名；图片显示「图片」；
/// 文件显示路径；失效条目标题带「（不可用）」、摘要写「源路径无法访问」，也不再解码缩略图）。
pub(super) fn collect_row(item: &crate::backend::features::collect::CollectItem) -> CollectRow
{
    let base_title = match item.kind
    {
        crate::backend::features::collect::CollectKind::Text => markdown_title(&item.content).unwrap_or_else(|| item.name.trim_end_matches(".md").to_string()),
        _ => item.display_name.clone(),
    };
    let title = if item.available { base_title } else { format!("{base_title}（不可用）") };
    let summary = if !item.available
    {
        "源路径无法访问".to_string()
    }
    else
    {
        match item.kind
        {
            crate::backend::features::collect::CollectKind::Text => compact_summary(&collect_excerpt(&item.content)),
            crate::backend::features::collect::CollectKind::Image => "图片".to_string(),
            crate::backend::features::collect::CollectKind::File => item.path.clone().unwrap_or_else(|| item.display_name.clone()),
        }
    };
    CollectRow
    {
        title,
        summary,
        source: match (item.kind, item.path.as_deref())
        {
            (crate::backend::features::collect::CollectKind::Image, Some(path)) => CollectSource::Image(std::path::PathBuf::from(path)),
            _ => CollectSource::Markdown(item.content.clone()),
        },
        image: match (item.kind, item.available, item.path.as_deref())
        {
            (crate::backend::features::collect::CollectKind::Image, true, Some(path)) => decode_thumbnail(std::path::Path::new(path)),
            _ => None,
        },
    }
}

/// 文本收集项的首个 Markdown 标题（`# 标题` 到 `###### 标题`），没有就给 None。
fn markdown_title(content: &str) -> Option<String>
{
    content.lines().find_map(|line|
    {
        let trimmed = line.trim_start();
        let hashes = trimmed.chars().take_while(|character| *character == '#').count();
        (1..=6).contains(&hashes).then(|| trimmed[hashes..].trim()).filter(|title| !title.is_empty()).map(str::to_string)
    })
}

/// 收集箱一行的实际高度：标题 18 + 摘要实际行数（最多三行）× 18；图片条目至少等于图像槽高（宽 × 2/3）。
fn collect_row_height(item: &CollectRow, image_width: f32) -> f32
{
    let lines = (item.summary.lines().count().min(3)) as f32;
    let mut height = 18. + lines * 12. * 1.5;
    if item.image.is_some()
    {
        height = height.max(image_width * 2. / 3.);
    }
    height
}

/// Markdown 摊平成纯文本摘要（页面 `collectExcerpt` 同口径）：行内强调/链接只取文字，图片转「[图片：说明]」，
/// 代码块、列表项与段落之间保留换行；不做渲染，不执行任何脚本。
fn collect_excerpt(markdown: &str) -> String
{
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let mut out = String::new();
    let mut image_alt = String::new();
    let mut in_image = false;
    for event in Parser::new(markdown)
    {
        match event
        {
            Event::Start(Tag::Image { .. }) => in_image = true,
            Event::End(TagEnd::Image) =>
            {
                in_image = false;
                out.push_str(&format!("[图片：{}]", image_alt.trim()));
                image_alt.clear();
            }
            Event::Text(text) | Event::Code(text) =>
            {
                if in_image
                {
                    image_alt.push_str(&text);
                }
                else
                {
                    out.push_str(&text);
                }
            }
            Event::SoftBreak | Event::HardBreak => out.push('\n'),
            Event::End(TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item | TagEnd::CodeBlock) => out.push('\n'),
            _ =>
            {}
        }
    }
    out
}

/// 收集项摘要：去掉无意义空行与行首缩进，最多保留三行（视觉规范的展开态上限）。
fn compact_summary(content: &str) -> String
{
    content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join("\n")
}

/// 收集箱底部固定两条带（视觉规范：投放带与状态栏各 24 DIP）；返回（列表区、投放带、状态栏）。
pub(in crate::native_ui::render) fn collect_bands(area: Rect) -> (Rect, Rect, Rect)
{
    // 矮于 72 的内容盒不切两条带：页面最小内容视口 164×110 才有这个空间，过矮时先保证列表可见。
    if area.height < 72.
    {
        let empty = Rect::new(area.x, area.bottom(), area.width, 0.);
        return (area, empty, empty);
    }
    let list_h = (area.height - 48.).max(0.);
    let status = Rect::new(area.x, area.bottom() - 24., area.width, 24.);
    let drop = Rect::new(area.x, status.y - 24., area.width, 24.);
    (Rect::new(area.x, area.y, area.width, list_h), drop, status)
}

impl Content
{
    /// 收集箱滚动条几何：轨道（右侧 4 DIP 整列）与滑块；不可滚动时返回 None。
    pub(in crate::native_ui::render) fn collect_scrollbar(&self, area: Rect, instance: &str) -> Option<(Rect, Rect)>
    {
        let scroll_max = self.collect_scroll_max(area);
        if scroll_max <= 0.
        {
            return None;
        }
        let total = self.collect_total_height(area).max(1.);
        let thumb_h = (area.height * area.height / total).max(16.).min(area.height);
        let travel = (area.height - thumb_h).max(0.);
        let progress = (self.collect_scroll(instance) / scroll_max).clamp(0., 1.);
        Some((Rect::new(area.right() - 4., area.y, 4., area.height), Rect::new(area.right() - 4., area.y + travel * progress, 4., thumb_h)))
    }

    /// 收集箱内容总高（含间距），用于滚动范围。
    pub(in crate::native_ui::render) fn collect_total_height(&self, area: Rect) -> f32
    {
        let mut height = 0f32;
        for item in &self.collect
        {
            height += collect_row_height(item, self.collect_image_width) + 6.;
        }
        height
    }

    /// 可滚动范围：内容高于内容盒时的最大偏移。
    pub(in crate::native_ui::render) fn collect_scroll_max(&self, area: Rect) -> f32 { (self.collect_total_height(area) - area.height).max(0.) }

    /// 读取/写入某实例的滚动偏移；到边界钳位。
    pub(in crate::native_ui::render) fn collect_scroll(&self, instance: &str) -> f32 { self.scrolls.borrow().get(instance).copied().unwrap_or(0.) }
    pub(in crate::native_ui::render) fn set_collect_scroll(&self, instance: &str, value: f32) { self.scrolls.borrow_mut().insert(instance.to_string(), value.max(0.)); }


    /// 收集箱行布局（含滚动）：每条 = 标题 18 + 摘要（≤3 行，12×1.5×3）+ 间距 6（视觉规范的条目间距）；只保留与内容盒相交的行。
    pub(in crate::native_ui::render) fn collect_layout_for(&self, area: Rect, instance: &str) -> Vec<(usize, Rect)>
    {
        let scroll = self.collect_scroll(instance);
        let mut layout = Vec::new();
        let mut y = 0f32;
        for (index, item) in self.collect.iter().enumerate()
        {
            let bottom = y + collect_row_height(item, self.collect_image_width);
            let top = area.y + y - scroll;
            let bottom = area.y + bottom - scroll;
            if bottom > area.y && top < area.bottom()
            {
                let clipped_top = top.max(area.y);
                let clipped_bottom = bottom.min(area.bottom());
                layout.push((index, Rect::new(area.x, clipped_top, area.width, clipped_bottom - clipped_top)));
            }
            y = bottom - area.y + scroll + 6.;
        }
        layout
    }

    /// 收集箱行布局（无滚动）：测试与不滚动的调用方用。
    pub(in crate::native_ui::render) fn collect_layout(&self, area: Rect) -> Vec<(usize, Rect)>
    {
        let mut layout = Vec::new();
        let mut y = 0f32;
        for (index, item) in self.collect.iter().enumerate()
        {
            if y >= area.height
            {
                break;
            }
            let title_h = (area.height - y).min(18.);
            let mut bottom = y + title_h;
            if !item.summary.is_empty() && bottom < area.height
            {
                let lines = (item.summary.lines().count().min(3)) as f32;
                bottom += (area.height - bottom).min(lines * 12. * 1.5);
            }
            layout.push((index, Rect::new(area.x, area.y + y, area.width, bottom - y)));
            y = bottom + 6.;
        }
        layout
    }

    /// 指针落在那一条收集项上；不在任何一行的可见范围内给 None。
    pub(in crate::native_ui::render) fn collect_row_at(&self, area: Rect, instance: &str, point: (f32, f32)) -> Option<usize>
    {
        self.collect_layout_for(area, instance).into_iter().find(|(_, rect)| rect.contains(point.0, point.1)).map(|(index, _)| index)
    }

    /// 最新一条收集项的（标题、摘要首行）：收起态标题轨道用（页面 collapsedTitle / subtitle）。
    pub(in crate::native_ui::render) fn collect_peek(&self) -> Option<(&str, &str)>
    {
        let row = self.collect.first()?;
        Some((row.title.as_str(), row.summary.lines().next().unwrap_or("")))
    }

    /// 第 index 条的预览内容。
    pub(in crate::native_ui::render) fn collect_preview(&self, index: usize) -> Option<&CollectSource> { self.collect.get(index).map(|row| &row.source) }

    /// 第 `index` 行的收集项文件名（与绘制行同序，双击打开编辑窗用）。
    pub(in crate::native_ui::render) fn collect_name(&self, index: usize) -> Option<&str> { self.collect_names.get(index).map(String::as_str) }

    pub(super) fn draw_collect(&self, list: &mut DrawList, area: Rect, id: &str, color: Color)
    {
        let mut row = |label: &str, y: f32, size: f32, weight: u16, align: TextAlign, key: &str| {
            let h = (area.height - y).min(size * 1.5);
            if h > 0.
            {
                list.push_tagged(key, DrawCommand::Caption { rect: Rect::new(area.x, area.y + y, area.width, h), text: label.into(), size, weight, color, align });
            }
        };
        if let Some(note) = &self.collect_note
        {
            row(note, 0., 13., 400, TextAlign::Start, crate::native_ui::render::geometry_dump::keys::COLLECT_EMPTY);
        }
        else if self.collect.is_empty()
        {
            row("暂无收集项", 0., 13., 400, TextAlign::Start, crate::native_ui::render::geometry_dump::keys::COLLECT_EMPTY);
        }
        else
        {
            // 展开态：行几何与命中共用 collect_layout，超出列表区的行不画。
            let (area, drop_band, status) = collect_bands(area);
            list.note_box(crate::native_ui::render::geometry_dump::keys::COLLECT_LIST, area);
            if drop_band.height > 0.
            {
                list.note_box(crate::native_ui::render::geometry_dump::keys::COLLECT_DROP_BAND, drop_band);
            }
            for (index, rect) in self.collect_layout_for(area, id)
            {
                let item = &self.collect[index];
                let title_h = 18f32.min(rect.height);
                // 收集项外框就是这一行的行框（列表区内的可见部分）。
                list.note_box(crate::native_ui::render::geometry_dump::keys::COLLECT_ITEM, rect);
                // 图片条目：左侧 78×52 图像槽（contain 居中），文字右移 86 DIP。
                let text_x = if let Some(image) = &item.image
                {
                    let slot_h = (self.collect_image_width * 2. / 3.).min(rect.height);
                    let slot = Rect::new(rect.x, rect.y, self.collect_image_width.min(rect.width), slot_h);
                    let target = crate::native_ui::render::draw::fit_center((image.width(), image.height()), slot);
                    if target.width > 0. && target.height > 0.
                    {
                        list.push_tagged(crate::native_ui::render::geometry_dump::keys::COLLECT_ITEM_IMAGE, DrawCommand::Image { rect: target, image: image.clone() });
                    }
                    rect.x + self.collect_image_width + 8.
                }
                else
                {
                    rect.x
                };
                let text_w = (rect.right() - text_x).max(0.);
                list.push_tagged(crate::native_ui::render::geometry_dump::keys::COLLECT_ITEM_TITLE, DrawCommand::Caption { rect: Rect::new(text_x, rect.y, text_w, title_h), text: item.title.clone(), size: 13., weight: 400, color, align: TextAlign::Start });
                if !item.summary.is_empty() && rect.height > title_h
                {
                    list.push_tagged(crate::native_ui::render::geometry_dump::keys::COLLECT_ITEM_SUMMARY, DrawCommand::Caption { rect: Rect::new(text_x, rect.y + title_h, text_w, rect.height - title_h), text: item.summary.clone(), size: 12., weight: 400, color, align: TextAlign::Start });
                }
            }
            // 滚动条：只画 4 DIP 覆盖式滑块（页面是系统滚动条，原生先给可滚动提示，不占行宽）。
            if let Some((_, thumb)) = self.collect_scrollbar(area, id)
            {
                let (hover, press) = self.hover_press(id);
                let alpha = if press.as_deref() == Some("scrollbar") { 0.75 } else if hover.as_deref() == Some("scrollbar") { 0.6 } else { 0.45 };
                list.push(DrawCommand::FillRoundRect { rect: thumb, radius: 2., color: color.with_alpha(alpha) });
            }
            // 状态栏：与页面同一口径（读取失败 / N 项），次要色 70%；矮内容盒没有状态轨道就不画。
            if status.height > 0.
            {
                let status_text = if self.collect_note.is_some() { "读取失败".to_string() } else { format!("{} 项", self.collect.len()) };
                list.push_tagged(crate::native_ui::render::geometry_dump::keys::COLLECT_STATUS, DrawCommand::Caption { rect: status, text: status_text, size: 12., weight: 400, color: color.with_alpha(0.7), align: TextAlign::Start });
            }
        }
    }
}

/// 收集箱夹具：与旧 UI 夹具同形（3 条文字、1 条图片、1 条文件映射），
/// 其中一条摘要足够长以覆盖三行截断；图片用自造纯色像素，不读磁盘。
pub(super) fn geometry_collect_rows() -> Vec<CollectRow>
{
    let preview = crate::native_ui::render::draw::ImageRef::new(std::sync::Arc::new(crate::backend::platform::windows::shell_image::ShellImage { width: 96, height: 64, bgra: vec![0x80; 96 * 64 * 4], data_url: String::new() }));
    let text = |title: &str, summary: &str| CollectRow { title: title.to_string(), summary: summary.to_string(), source: CollectSource::Markdown(String::new()), image: None };
    vec![
        text("会议纪要.md", "讨论了原生还原契约、四件套前置与矩阵覆盖范围\n结论是先把旧 UI 的硬指标固化\n再逐屏对齐"),
        CollectRow { title: "桌面截图.png".to_string(), summary: "图片条目".to_string(), source: CollectSource::Image(std::path::PathBuf::from("桌面截图.png")), image: Some(preview) },
        text("资料映射.lnk", ""),
        text("长文本.md", "一行很长的摘要文本，用来验证收集箱条目的三行省略与行高节奏是否和旧 UI 一致；再补充一些字符让摘要必然溢出。"),
        text("不可用条目.md", ""),
    ]
}

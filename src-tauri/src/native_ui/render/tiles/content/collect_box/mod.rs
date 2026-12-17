//! 收集行、预览来源、列表滚动、命中与绘制。
use super::*;
use crate::native_ui::render::input::VerticalScrollbar;

#[cfg(test)]
mod tests;

/// 拖动/点击滚动条时的偏移换算：指针相对滑块顶部的抓取偏移 `grab`，结果钳在 `0..max`。
pub(in crate::native_ui::render) fn collect_scroll_from_pointer(area: Rect, scroll_max: f32, pointer_y: f32, grab: f32) -> f32
{
    VerticalScrollbar::new(area, scroll_max, 0.).map_or(0., |bar| bar.offset(pointer_y, grab))
}

/// 收集箱的一行：标题 + 压缩空行后的摘要（最多三行由绘制侧截断）。
#[derive(Clone, Debug)]
pub(in crate::native_ui::render) struct CollectRow
{
    pub(in crate::native_ui::render) title: String,
    pub(in crate::native_ui::render) summary: String,
    pub(in crate::native_ui::render) source: Option<CollectSource>, // 悬停预览的内容来源（图片或 Markdown）。
    pub(in crate::native_ui::render) image: Option<crate::native_ui::render::draw::ImageRef>, // 图片条目的列表缩略图：共享 Shell 缓存像素。
}

/// 收集箱一行的身份事实：文件名、置顶与类型（排序、筛选与双击打开用）。
#[derive(Clone, Debug)]
pub(in crate::native_ui::render) struct CollectMeta
{
    pub name: String,
    /// 当前文件事实；失效行仍可展示，但不可打开或拖出。
    pub available: bool,
    /// 置顶优先：旧界面排序先按置顶分组。
    pub pinned: bool,
    pub kind: crate::backend::features::collect::CollectKind,
}

/// 会话内排序：旧界面 `useState("time")`，不持久化。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::native_ui::render) enum CollectSort
{
    Time,
    Name,
}

/// 一个收集箱实例的视图：排列与筛选来自组件 state（旧界面 `{layout, filters}`），排序只在本会话内。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::native_ui::render) struct CollectView
{
    pub sort: CollectSort,
    /// `separated` = 按类型分离（旧界面 layout）；否则混排。
    pub separated: bool,
    /// 文本 / 图片 / 媒体 / 其他文件是否显示。
    pub filters: [bool; 4],
}

impl Default for CollectView
{
    fn default() -> Self { Self { sort: CollectSort::Time, separated: false, filters: [true; 4] } }
}

impl CollectView
{
    /// 组件 state → 视图：缺字段或类型不对给默认值（旧界面 `readCollectBoxState` 同口径）。
    pub(in crate::native_ui::render) fn read(state: &serde_json::Value) -> Self
    {
        let filter = |name: &str| state.get("filters").and_then(|filters| filters.get(name)).and_then(serde_json::Value::as_bool).unwrap_or(true);
        Self { sort: CollectSort::Time, separated: state.get("layout").and_then(serde_json::Value::as_str) == Some("separated"), filters: [filter("text"), filter("image"), filter("media"), filter("file")] }
    }
}

// 文件名排序入口：Windows 平台自带的比较函数，语义与浏览器 `localeCompare()` 同源（系统默认语言 + 默认选项）。
// windows crate 未启用 `Win32_Globalization`（启用要改共享 manifest 并重编整棵依赖树），这里只声明这一个入口。
#[link(name = "kernel32")]
unsafe extern "system"
{
    /// `CompareStringEx(locale = LOCALE_NAME_USER_DEFAULT(空指针), flags = 0, a, len, b, len, …)`。
    fn CompareStringEx(lplocalename: *const u16, dwcmpflags: u32, lpstring1: *const u16, cchcount1: i32, lpstring2: *const u16, cchcount2: i32, lpversioninformation: *const std::ffi::c_void, lpreserved: *const std::ffi::c_void, lparam: isize) -> i32;
}

/// 文件名排序：旧界面 `a.name.localeCompare(b.name)`（不传 locale/options）的等价实现。
/// 浏览器用 ICU、Windows 用 NLS，都按「用户默认语言 + 默认选项」排序，中文因此按拼音而不是码点；
/// 调用失败时退回不区分大小写的字节序，排序不会因为平台调用失败而乱。
fn compare_collect_names(left: &str, right: &str) -> std::cmp::Ordering
{
    let first: Vec<u16> = left.encode_utf16().collect();
    let second: Vec<u16> = right.encode_utf16().collect();
    // cchCount 传实际长度（0 即空串），不是 null 结尾的 -1；空文件名不会越界读。
    let result = unsafe { CompareStringEx(std::ptr::null(), 0, first.as_ptr(), first.len() as i32, second.as_ptr(), second.len() as i32, std::ptr::null(), std::ptr::null(), 0) };
    match result
    {
        1 => std::cmp::Ordering::Less,
        2 => std::cmp::Ordering::Equal,
        3 => std::cmp::Ordering::Greater,
        _ => left.to_lowercase().cmp(&right.to_lowercase()).then_with(|| left.cmp(right)),
    }
}

/// 内容类型 → 筛选列下标（文本 0、图片 1、媒体 2、其他文件 3）；保存方式不参与分组。
fn collect_kind_index(kind: crate::backend::features::collect::CollectKind) -> usize
{
    match kind
    {
        crate::backend::features::collect::CollectKind::Text => 0,
        crate::backend::features::collect::CollectKind::Image => 1,
        crate::backend::features::collect::CollectKind::Media => 2,
        crate::backend::features::collect::CollectKind::File => 3,
    }
}

/// 收集项预览来源：图片项给文件路径，其余给 Markdown 正文。
#[derive(Clone, Debug)]
pub(in crate::native_ui::render) enum CollectSource
{
    Markdown(String),
    Image(std::path::PathBuf),
}

/// 收集箱列表缩略图统一请求 96 物理像素，与浮岛收集卡同尺寸，共享 Shell 图像 STA 与有界缓存。
pub(in crate::native_ui::render) const COLLECT_THUMB_PIXELS: u32 = 96;

/// 生产列表与浮岛共用的缩略图入口：命中缓存直接复用，否则向已有 STA 请求并等待到本次读取的总截止时间。
pub(in crate::native_ui::render) fn collect_thumbnail(images: &crate::backend::platform::shell::ImageRuntime, path: &str, deadline: std::time::Instant) -> Option<crate::native_ui::render::draw::ImageRef>
{
    let image = images.cached(path).or_else(||
    {
        let receiver = images.request(path.to_string(), COLLECT_THUMB_PIXELS).ok()?;
        receiver.recv_timeout(deadline.saturating_duration_since(std::time::Instant::now())).ok().flatten()
    })?;
    Some(crate::native_ui::render::draw::ImageRef::new(image))
}

/// 没有 Shell 图像 STA 的测试/诊断回退：沿用预览首帧解码（格式与尺寸受限），生产路径不经过这里。
fn decode_thumbnail_fallback(path: &Path) -> Option<crate::native_ui::render::draw::ImageRef>
{
    let frame = crate::native_ui::render::preview::decode_first_frame(path).ok()?;
    let image = crate::backend::platform::windows::shell_image::ShellImage { width: frame.width as i32, height: frame.height as i32, bgra: frame.bgra, data_url: String::new() };
    Some(crate::native_ui::render::draw::ImageRef::new(std::sync::Arc::new(image)))
}

/// 收集项标题：文本取首个 Markdown 标题（没有就给文件名词干），其他内容用显示名。
pub(in crate::native_ui::render) fn collect_title(item: &crate::backend::features::collect::CollectItem) -> String
{
    match item.kind
    {
        crate::backend::features::collect::CollectKind::Text => markdown_title(&item.content).unwrap_or_else(|| item.display_name.clone()),
        _ => item.display_name.clone(),
    }
}

/// 收集项摘要：只有映射目标缺失/不可访问时降级；可用项按内容类型给预览文字（图片「图片」、媒体「音频/视频」、其他文件给路径）。
pub(in crate::native_ui::render) fn collect_summary(item: &crate::backend::features::collect::CollectItem) -> String
{
    if !item.available
    {
        "源路径无法访问".to_string()
    }
    else
    {
        match item.kind
        {
            crate::backend::features::collect::CollectKind::Text => compact_summary(&collect_excerpt(&item.content)),
            crate::backend::features::collect::CollectKind::Image => "图片".to_string(),
            crate::backend::features::collect::CollectKind::Media =>
            {
                crate::backend::features::collect::media_label(Path::new(&item.display_name))
                    .or_else(|| item.path.as_deref().and_then(|path| crate::backend::features::collect::media_label(Path::new(path))))
                    .unwrap_or("媒体")
                    .to_string()
            }
            crate::backend::features::collect::CollectKind::File => item.path.clone().unwrap_or_else(|| item.display_name.clone()),
        }
    }
}

/// 内容与已取到的缩略图 → 列表行：预览来源只看真实内容类型与可用性，不区分是复制、移动还是映射。
pub(in crate::native_ui::render) fn collect_row_with_thumb(item: &crate::backend::features::collect::CollectItem, image: Option<crate::native_ui::render::draw::ImageRef>) -> CollectRow
{
    let base_title = collect_title(item);
    let title = if item.available { base_title } else { format!("{base_title}（不可用）") };
    let summary = collect_summary(item);
    CollectRow
    {
        title,
        summary,
        source: match (item.available, item.kind, item.path.as_deref())
        {
            (true, crate::backend::features::collect::CollectKind::Image, Some(path)) => Some(CollectSource::Image(path.into())),
            (true, crate::backend::features::collect::CollectKind::Text, _) => Some(CollectSource::Markdown(item.content.clone())),
            _ => None,
        },
        image: if item.kind == crate::backend::features::collect::CollectKind::Image && item.available { image } else { None },
    }
}

/// 只有可用的图片内容才向缩略图提供者取图；映射与根目录文件走同一分支，失效映射直接降级。
fn collect_row_with_provider(item: &crate::backend::features::collect::CollectItem, mut thumbnail: impl FnMut(&str) -> Option<crate::native_ui::render::draw::ImageRef>) -> CollectRow
{
    let image = if item.kind == crate::backend::features::collect::CollectKind::Image && item.available
    {
        item.path.as_deref().and_then(|path| thumbnail(path))
    }
    else
    {
        None
    };
    collect_row_with_thumb(item, image)
}

/// 列表行读取入口：有图像服务时所有图片（含映射）都走 Shell 缓存；没有服务时仅供测试/诊断回退纯解码。
pub(super) fn collect_row_with_images(item: &crate::backend::features::collect::CollectItem, images: Option<(&crate::backend::platform::shell::ImageRuntime, std::time::Instant)>) -> CollectRow
{
    match images
    {
        Some((images, deadline)) => collect_row_with_provider(item, |path| collect_thumbnail(images, path, deadline)),
        None => collect_row_with_provider(item, |path| decode_thumbnail_fallback(std::path::Path::new(path))),
    }
}

pub(super) fn collect_row(item: &crate::backend::features::collect::CollectItem) -> CollectRow { collect_row_with_images(item, None) }

/// 独立预览自有底板：圆角表面、边框和当前条目的主题文字色，不读取已发布场景、卡片或下层像素。
fn draw_collect_preview_backdrop(list: &mut DrawList, bounds: Rect, theme: &crate::native_ui::render::theme::NativeTheme, color: Color)
{
    let surface = theme.palette.resolve_name("--fence-surface").unwrap_or(Color::rgba(0x20, 0x26, 0x28, 0xf2)).with_alpha(0.96);
    let border = theme.palette.resolve_name("--fence-border").unwrap_or(color.with_alpha(0.35));
    list.push(DrawCommand::FillRoundRect { rect: bounds, radius: 6., color: surface });
    list.push(DrawCommand::StrokeRoundRect { rect: Rect::new(bounds.x + 0.5, bounds.y + 0.5, (bounds.width - 1.).max(0.), (bounds.height - 1.).max(0.)), radius: 5.5, width: 1., color: border });
}

/// 桌面收集箱的独立行预览：自有圆角底板 + 共享行布局，吃完整行边界而不是已发布帧的可见裁剪。
pub(in crate::native_ui::render) fn collect_preview_list(row: &CollectRow, bounds: Rect, image_width: f32, theme: &crate::native_ui::render::theme::NativeTheme, color: Color, title_size: f32, detail_size: f32) -> DrawList
{
    let mut list = DrawList::new();
    draw_collect_preview_backdrop(&mut list, bounds, theme, color);
    draw_collect_row(&mut list, row, bounds, bounds, image_width, color, title_size, detail_size);
    list
}

/// 浮岛收集卡的单元格独立预览：按卡片自身布局绘制，图片格在圆角底板内等比铺满（不让 3:2 图槽越界被裁），
/// 文本等整行格在底板内保留标题与摘要，不套用桌面行的左槽和横向内距。
pub(in crate::native_ui::render) fn collect_cell_preview_list(row: &CollectRow, bounds: Rect, theme: &crate::native_ui::render::theme::NativeTheme, color: Color, title_size: f32, detail_size: f32) -> DrawList
{
    let mut list = DrawList::new();
    draw_collect_preview_backdrop(&mut list, bounds, theme, color);
    // 圆角半径 6px 的内接方形扣掉 2px，图片方角完全落在圆角底板轮廓内，不越出预览位图。
    let inner = Rect::new(bounds.x + 2., bounds.y + 2., (bounds.width - 4.).max(0.), (bounds.height - 4.).max(0.));
    if matches!(row.source, Some(CollectSource::Image(_)))
    {
        if let Some(image) = row.image.as_ref().filter(|image| image.width() > 0 && image.height() > 0)
            && inner.width > 0. && inner.height > 0.
        {
            let (iw, ih) = (image.width() as f32, image.height() as f32);
            let ratio = (inner.width / iw).max(inner.height / ih);
            let target = Rect::new(inner.x + (inner.width - iw * ratio) / 2., inner.y + (inner.height - ih * ratio) / 2., iw * ratio, ih * ratio);
            list.push(DrawCommand::PushClip { rect: inner });
            list.push(DrawCommand::Image { rect: target, image: image.clone() });
            list.push(DrawCommand::PopClip);
        }
        else if inner.width > 0. && inner.height > 0.
        {
            list.push(DrawCommand::Caption { rect: inner, text: "暂无缩略图".into(), size: detail_size, weight: 400, color: color.with_alpha(0.78), align: TextAlign::Center });
        }
        return list;
    }
    if inner.width > 0.
    {
        list.push(DrawCommand::Caption { rect: Rect::new(inner.x, inner.y, inner.width, 18.), text: row.title.clone(), size: title_size, weight: 400, color, align: TextAlign::Start });
        if inner.height > 18.
        {
            list.push(DrawCommand::Caption { rect: Rect::new(inner.x, inner.y + 18., inner.width, 18.), text: row.summary.clone(), size: detail_size, weight: 400, color: color.with_alpha(0.78), align: TextAlign::Start });
        }
    }
    list
}

/// 把独立预览绘制到离屏位图：保持旧裁剪的物理像素边界、DPI 与抓取偏移换算，源只有预览自己的指令。
pub(in crate::native_ui::render) fn rasterize_collect_preview(
    painter: &mut crate::native_ui::render::painter::Painter,
    devices: &crate::native_ui::render::host::Devices,
    bounds: Rect,
    press: (f32, f32),
    dpi: crate::native_ui::render::DpiScale,
    preview: impl FnOnce(Rect) -> DrawList,
) -> Option<(crate::native_ui::render::draw::ImageRef, (i32, i32))>
{
    if !bounds.contains(press.0, press.1)
    {
        return None;
    }
    let scale = dpi.scale();
    let (x, y) = ((bounds.x * scale).floor(), (bounds.y * scale).floor());
    let (w, h) = (((bounds.right() * scale).ceil() - x) as u32, ((bounds.bottom() * scale).ceil() - y) as u32);
    if w == 0 || h == 0 || u64::from(w) * u64::from(h) > 1024 * 1024
    {
        return None;
    }
    let local = Rect::new(bounds.x - x / scale, bounds.y - y / scale, bounds.width, bounds.height);
    let list = preview(local);
    let bgra = painter.read_bgra(devices, &list, dpi, w, h).ok()?;
    let grab = (((press.0 * scale).round() - x).clamp(0., (w - 1) as f32) as i32, ((press.1 * scale).round() - y).clamp(0., (h - 1) as f32) as i32);
    let image = crate::backend::platform::windows::shell_image::ShellImage { width: w as i32, height: h as i32, bgra, data_url: String::new() };
    Some((crate::native_ui::render::draw::ImageRef::new(std::sync::Arc::new(image)), grab))
}

/// 收起态的标题与摘要（页面 `CollectBox` 同口径）：取创建时间最新的一条，与置顶无关；
/// 文本给首个 Markdown 标题（没有就用文件名）与正文摘要首行，图片给「图片」，媒体给「音频/视频」，其他文件给「文件」。
/// 摘要为空就是没有第二行，不拿列表行的占位文案（如「源路径无法访问」）冒充摘要。
pub(in crate::native_ui::render) fn latest_peek(items: &[crate::backend::features::collect::CollectItem]) -> Option<(String, String)>
{
    let latest = items.iter().max_by_key(|item| item.created_unix_ms)?;
    let title = match latest.kind
    {
        crate::backend::features::collect::CollectKind::Text => markdown_title(&latest.content).unwrap_or_else(|| latest.display_name.clone()),
        _ => latest.display_name.clone(),
    };
    let summary = match latest.kind
    {
        crate::backend::features::collect::CollectKind::Text => collect_excerpt(&latest.content).lines().next().unwrap_or("").trim().to_string(),
        crate::backend::features::collect::CollectKind::Image => "图片".to_string(),
        crate::backend::features::collect::CollectKind::Media => crate::backend::features::collect::media_label(Path::new(&latest.display_name)).or_else(|| latest.path.as_deref().and_then(|path| crate::backend::features::collect::media_label(Path::new(path)))).unwrap_or("媒体").to_string(),
        crate::backend::features::collect::CollectKind::File => "文件".to_string(),
    };
    Some((title, summary))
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

/// 收集箱一行的实际高度：旧界面 `.official-component__collect li` 的盒模型——
/// 边框 1 + 内距 6、标题最小高 20、摘要 13px×1.5 最多三行；有图片时至少容纳图像槽（宽 × 2/3）。
fn collect_summary_lines(item: &CollectRow) -> impl Iterator<Item = &str> { item.summary.lines().take(3) }
const COLLECT_SUMMARY_LINE_HEIGHT: f32 = 13. * 1.5;

/// 按条目来源保留图像槽，不依赖解码能否成功。
fn has_image_slot(item: &CollectRow) -> bool { matches!(item.source, Some(CollectSource::Image(_))) }

fn collect_row_height(item: &CollectRow, image_width: f32) -> f32
{
    let text = 20. + collect_summary_lines(item).count() as f32 * COLLECT_SUMMARY_LINE_HEIGHT;
    let image = if has_image_slot(item) { image_width * 2. / 3. } else { 0. };
    text.max(image) + 12. + 2.
}

/// 收集箱行内容盒：整行扣掉边框 1 与内距 6；返回（标题/摘要左界、内容宽度、标题高度）。
fn collect_row_content(rect: Rect, _image_width: f32) -> (f32, f32, f32)
{
    let left = rect.x + 1. + 6.;
    let width = (rect.width - 2. - 12.).max(0.);
    (left, width, 20.)
}

/// 一条收集行的内容绘制：列表与独立拖出预览共用同一份图像槽、标题与摘要规则。
fn draw_collect_row(list: &mut DrawList, item: &CollectRow, rect: Rect, visible_rect: Rect, image_width: f32, color: Color, title_size: f32, detail_size: f32)
{
    let (content_x, _, title_h) = collect_row_content(rect, image_width);
    // 图片条目：左侧图像槽（宽取偏好，高 = 宽 × 2/3，纵向居中），文字右移槽宽 + 间距 10（旧 `gap: 10px`）。
    let text_x = if has_image_slot(item)
    {
        let slot_w = image_width.min((rect.width - 2.).max(0.));
        let slot_h = (slot_w * 2. / 3.).min((rect.height - 2.).max(0.));
        let slot = Rect::new(content_x, rect.y + (rect.height - slot_h) / 2., slot_w, slot_h);
        if let Some(image) = &item.image
        {
            let target = crate::native_ui::render::draw::fit_center((image.width(), image.height()), slot);
            if target.width > 0. && target.height > 0.
            {
                list.push_tagged(crate::native_ui::render::geometry_dump::keys::COLLECT_ITEM_IMAGE, DrawCommand::Image { rect: target, image: image.clone() });
            }
        }
        else if slot.width > 0. && slot.height > 0.
        {
            list.push(DrawCommand::Caption { rect: slot, text: "图片不可用".into(), size: detail_size, weight: 400, color: color.with_alpha(0.78), align: TextAlign::Center });
        }
        content_x + slot_w + 10.
    }
    else
    {
        content_x
    };
    let text_w = (rect.right() - 7. - text_x).max(0.);
    let title_y = rect.y + 1. + 6.;
    if text_w > 0. && title_y < visible_rect.bottom() && title_y + title_h > visible_rect.y
    {
        list.push_tagged(crate::native_ui::render::geometry_dump::keys::COLLECT_ITEM_TITLE, DrawCommand::Caption { rect: Rect::new(text_x, title_y, text_w, title_h), text: item.title.clone(), size: title_size, weight: 400, color, align: TextAlign::Start });
    }
    let summary_top = title_y + title_h;
    if text_w > 0.
    {
        // 预留与绘制消费同一组摘要行；每行按当下列宽省略，不在已分配的行内再次换行。
        for (index, line) in collect_summary_lines(item).enumerate()
        {
            let line_box = Rect::new(text_x, summary_top + index as f32 * COLLECT_SUMMARY_LINE_HEIGHT, text_w, COLLECT_SUMMARY_LINE_HEIGHT);
            if line_box.y < visible_rect.bottom() && line_box.bottom() > visible_rect.y
            {
                list.push_tagged(crate::native_ui::render::geometry_dump::keys::COLLECT_ITEM_SUMMARY, DrawCommand::Caption { rect: line_box, text: line.into(), size: detail_size, weight: 400, color: color.with_alpha(0.78), align: TextAlign::Start });
            }
        }
    }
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
        self.collect_vertical_bar(area, instance).map(|bar| (bar.track, bar.thumb))
    }

    fn collect_vertical_bar(&self, area: Rect, instance: &str) -> Option<VerticalScrollbar> {
        VerticalScrollbar::new(area, self.collect_scroll_max(area, instance), self.collect_scroll(instance))
    }

    /// 某实例的可见行源下标：先按该实例的筛选，再按置顶/排序；分离布局再按类型分组（旧界面 `orderCollectViewItems`）。
    fn collect_order(&self, instance: &str) -> Vec<usize>
    {
        let view = self.collect_view(instance);
        let mut order: Vec<usize> = (0..self.collect.len()).filter(|index| self.collect_meta.get(*index).is_none_or(|meta| view.filters[collect_kind_index(meta.kind)])).collect();
        if view.sort == CollectSort::Name
        {
            // 名称排序：置顶优先，再按系统默认语言的排序（旧界面 `localeCompare`，中文按拼音）；
            // `sort_by` 稳定，排序相等时保留来源顺序（后端按时间倒序）。
            order.sort_by(|a, b| {
                let (left, right) = (&self.collect_meta[*a], &self.collect_meta[*b]);
                right.pinned.cmp(&left.pinned).then_with(|| compare_collect_names(&left.name, &right.name))
            });
        }
        if view.separated
        {
            // 分离：文本 → 图片 → 媒体 → 其他文件，各组内保持当前顺序。
            let mut grouped = Vec::with_capacity(order.len());
            for kind in 0..4
            {
                grouped.extend(order.iter().copied().filter(|index| self.collect_meta.get(*index).is_some_and(|meta| collect_kind_index(meta.kind) == kind)));
            }
            order = grouped;
        }
        order
    }

    /// 某实例的视图状态；未登记给默认值（混排、全部显示、按时间）。
    pub(in crate::native_ui::render) fn collect_view(&self, instance: &str) -> CollectView { self.collect_views.get(instance).copied().unwrap_or_default() }

    /// 记录某实例的视图状态（排序只在本会话内，筛选/排列由调用方另存到组件 state）。
    pub(in crate::native_ui::render) fn set_collect_view(&mut self, instance: &str, view: CollectView) { self.collect_views.insert(instance.to_string(), view); self.prune_collect_selections(); }

    pub(super) fn prune_collect_selections(&mut self) {
        self.collect_selections.retain(|id, selected| {
            let Some(view) = self.collect_views.get(id) else { return false };
            let visible: std::collections::HashSet<_> = self.collect_meta.iter().filter(|m| m.available && view.filters[collect_kind_index(m.kind)]).map(|m| m.name.as_str()).collect();
            selected.retain_ids(|name| visible.contains(name));
            !selected.is_empty()
        });
    }

    fn selectable_collect_names(&self, id: &str) -> Vec<String> { self.collect_order(id).into_iter().filter_map(|i| self.available_collect_name(i).map(str::to_owned)).collect() }

    /// 按下至启动之间若刷新、失效或筛选改变了组，不把不可见文件带出。
    pub(in crate::native_ui::render) fn collect_drag_matches(&self, id: &str, frozen: &[String]) -> bool {
        let Some(sel) = self.collect_selections.get(id) else { return false };
        let selected: std::collections::HashSet<_> = sel.ids().iter().collect();
        self.selectable_collect_names(id).into_iter().filter(|name| selected.contains(name)).eq(frozen.iter().cloned())
    }

    pub(in crate::native_ui::render) fn select_all_collect(&mut self, id: &str) -> bool {
        if !self.collect_views.contains_key(id) { return false; }
        let names = self.selectable_collect_names(id);
        self.collect_selections.entry(id.into()).or_default().select_all(names);
        self.bump_instance(id);
        true
    }

    /// 只从本格可见、可用的条目中选择，导出集合按当前呈现顺序而不是点击顺序排列。
    pub(in crate::native_ui::render) fn select_collect(&mut self, id: &str, row: usize, ctrl: bool, shift: bool, preserve_group: bool) -> Vec<String> {
        let Some(target) = self.available_collect_name(row).map(str::to_owned) else { return vec![] };
        let order = self.selectable_collect_names(id);
        let sel = self.collect_selections.entry(id.into()).or_default();
        if !(preserve_group && !ctrl && !shift && sel.contains(&target)) {
            sel.click_identity(target.clone(), ctrl, |anchor, name| {
                if !shift { return None; }
                let a = order.iter().position(|v| v == anchor)?;
                let b = order.iter().position(|v| v == name)?;
                Some(order[a.min(b)..=a.max(b)].to_vec())
            });
        }
        let names = if sel.contains(&target) { order.into_iter().filter(|n| sel.contains(n)).collect() } else { vec![] };
        self.bump_instance(id);
        names
    }

    /// 某实例当前悬停的行号（不持久化；只影响条目强调表面）。
    pub(in crate::native_ui::render) fn collect_hover(&self, instance: &str) -> Option<usize> { self.collect_hover_rows.borrow().get(instance).copied() }

    /// 原子保存成功后的快速采纳，只处理现有文本；过大或未知条目交给后台全量读取。
    pub(in crate::native_ui::render) fn apply_collect_saved(&mut self,name:&str,text:&str)->bool {
        // ponytail: 输入线程只即时投影小笔记，大正文继续走后台读取。
        if text.len()>64*1024{return false;}
        let Some(index)=self.collect_meta.iter().position(|meta|meta.name==name && meta.kind==crate::backend::features::collect::CollectKind::Text) else {return false};
        let Some(row)=self.collect.get_mut(index) else {return false};
        if matches!(&row.source,Some(CollectSource::Markdown(current)) if current==text){return true;}
        let excerpt=collect_excerpt(text);
        row.title=markdown_title(text).unwrap_or_else(||name.trim_end_matches(".md").into());
        row.summary=compact_summary(&excerpt);row.source=Some(CollectSource::Markdown(text.into()));
        if self.collect_peek_name.as_deref()==Some(name){self.collect_peek=Some((row.title.clone(),excerpt.lines().next().unwrap_or("").trim().into()));}
        self.bump_kind("collect");true
    }

    /// 记录某实例悬停的行号；`None` 清掉。
    pub(in crate::native_ui::render) fn set_collect_hover(&self, instance: &str, row: Option<usize>)
    {
        match row
        {
            Some(row) => self.collect_hover_rows.borrow_mut().insert(instance.to_string(), row),
            None => self.collect_hover_rows.borrow_mut().remove(instance),
        };
    }

    /// 某实例当前可见的行数（筛选后）。
    pub(in crate::native_ui::render) fn collect_visible(&self, instance: &str) -> usize { self.collect_order(instance).len() }

    /// 某实例可见内容总高（含间距），用于滚动范围。
    pub(in crate::native_ui::render) fn collect_total_height(&self, instance: &str) -> f32
    {
        let mut height = 0f32;
        for index in self.collect_order(instance)
        {
            height += collect_row_height(&self.collect[index], self.collect_image_width) + 6.;
        }
        height
    }

    /// 可滚动范围：内容高于内容盒时的最大偏移。
    pub(in crate::native_ui::render) fn collect_scroll_max(&self, area: Rect, instance: &str) -> f32 { (self.collect_total_height(instance) - area.height).max(0.) }

    /// 读取/写入某实例的滚动偏移；到边界钳位。
    pub(in crate::native_ui::render) fn collect_scroll(&self, instance: &str) -> f32 { self.scrolls.borrow().get(instance).copied().unwrap_or(0.) }
    pub(in crate::native_ui::render) fn set_collect_scroll(&self, instance: &str, value: f32)
    {
        self.scrolls.borrow_mut().insert(instance.to_string(), value.max(0.));
        self.bump_instance(instance); // 滚动后该块必须重建，不能复用旧行位置。
    }


    /// 收集箱行布局（含滚动）：列表 1px 内距、每条按旧 CSS 的 li 盒、行间距 6；只保留与内容盒相交的行。
    pub(in crate::native_ui::render) fn collect_layout_for(&self, area: Rect, instance: &str) -> Vec<(usize, Rect)> { self.collect_rows_in(area, instance).into_iter().map(|(i, _, visible)| (i, visible)).collect() }

    /// 文字和缩略图按完整行排版，只有指针命中及视口裁剪取可见片段。
    fn collect_rows_in(&self, area: Rect, instance: &str) -> Vec<(usize, Rect, Rect)>
    {
        let scroll = self.collect_scroll(instance);
        let mut layout = Vec::new();
        let mut y = 1f32;
        for index in self.collect_order(instance)
        {
            let height = collect_row_height(&self.collect[index], self.collect_image_width);
            let top = area.y + y - scroll;
            let bottom = top + height;
            if bottom > area.y && top < area.bottom()
            {
                let clipped_top = top.max(area.y);
                let clipped_bottom = bottom.min(area.bottom());
                let full = Rect::new(area.x + 1., top, (area.width - 2.).max(0.), height);
                layout.push((index, full, Rect::new(full.x, clipped_top, full.width, clipped_bottom - clipped_top)));
            }
            y += height + 6.;
        }
        layout
    }

    /// 指针落在那一条收集项上；不在任何一行的可见范围内给 None。
    pub(in crate::native_ui::render) fn collect_row_at(&self, area: Rect, instance: &str, point: (f32, f32)) -> Option<usize>
    {
        self.collect_layout_for(area, instance).into_iter().find(|(_, rect)| rect.contains(point.0, point.1)).map(|(index, _)| index)
    }

    /// 拖出预览取该条完整行框（含滚动到视口外的部分）；必须仍有可见片段才可拖出。
    pub(in crate::native_ui::render) fn collect_full_row_for(&self, area: Rect, instance: &str, name: &str) -> Option<Rect>
    {
        self.collect_rows_in(area, instance).into_iter().find_map(|(index, full, visible)|
        {
            (visible.width > 0. && visible.height > 0. && self.collect_name(index) == Some(name)).then_some(full)
        })
    }

    /// 最新一条收集项的（标题、摘要首行）：收起态标题轨道用（页面 collapsedTitle / subtitle）。
    /// 摘要为空表示页面不画第二行（`{subtitle && <p>}`），折叠标题仍按两行块居中。
    pub(in crate::native_ui::render) fn collect_peek(&self) -> Option<(&str, &str)> { self.collect_peek.as_ref().map(|(title, summary)| (title.as_str(), summary.as_str())) }

    /// 收集箱列表是否已成功读取过：新建按钮的可用条件（旧界面 `toolbar.ready`）。
    pub(in crate::native_ui::render) fn collect_ready(&self) -> bool { self.collect_ready }

    /// 第 index 条的预览内容。
    pub(in crate::native_ui::render) fn collect_preview(&self, index: usize) -> Option<&CollectSource> { self.collect.get(index)?.source.as_ref() }

    /// 按操作身份取当前列表行（拖出独立预览用）。
    pub(in crate::native_ui::render) fn collect_row_for(&self, name: &str) -> Option<&CollectRow>
    {
        let index = self.collect_meta.iter().position(|meta| meta.name == name)?;
        self.collect.get(index)
    }

    /// 列表图片槽宽度（偏好 collectImagePreviewWidth，DIP）。
    pub(in crate::native_ui::render) fn collect_image_width(&self) -> f32 { self.collect_image_width }

    /// 第 `index` 行的收集项文件名（与绘制行同序，双击打开编辑窗用）。
    pub(in crate::native_ui::render) fn collect_name(&self, index: usize) -> Option<&str> { self.collect_meta.get(index).map(|meta| meta.name.as_str()) }

    pub(in crate::native_ui::render) fn available_collect_name(&self, index: usize) -> Option<&str> { self.collect_meta.get(index).filter(|meta| meta.available).map(|meta| meta.name.as_str()) }

    pub(super) fn draw_collect(&self, list: &mut DrawList, area: Rect, id: &str, color: Color, params: &crate::native_ui::render::ui_params::UiParams)
    {
        // 行文字尺寸可按元素覆盖；默认值取自调参定稿（12 / 11），行框与命中几何仍按基础档。
        let title_size = params.len("official.collect-box.row.title.fontSize", 12., 6., 32.);
        let detail_size = params.len("official.collect-box.row.detail.fontSize", 11., 6., 32.);
        let mut row = |label: &str, y: f32, size: f32, weight: u16, align: TextAlign, key: &str| {
            let h = (area.height - y).min(size * 1.5);
            if h > 0.
            {
                list.push_tagged(key, DrawCommand::Caption { rect: Rect::new(area.x, area.y + y, area.width, h), text: label.into(), size, weight, color, align });
            }
        };
        let visible = self.collect_visible(id);
        if let Some(note) = &self.collect_note
        {
            row(note, 0., 13., 400, TextAlign::Start, crate::native_ui::render::geometry_dump::keys::COLLECT_EMPTY);
        }
        else if self.collect.is_empty()
        {
            row("暂无收集项", 0., 13., 400, TextAlign::Start, crate::native_ui::render::geometry_dump::keys::COLLECT_EMPTY);
        }
        else if visible == 0
        {
            // 旧界面：有条目但被筛选全部隐藏时给「无匹配收集项」，不伪装成空收集箱。
            row("无匹配收集项", 0., 13., 400, TextAlign::Start, crate::native_ui::render::geometry_dump::keys::COLLECT_EMPTY);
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
            // 分离排列的类型分隔线：旧界面 `li[data-group-start]::before` 的 1px 线，位于该组第一条上方 4 DIP。
            let separated = self.collect_view(id).separated;
            let mut previous_kind: Option<usize> = None;
            list.push(DrawCommand::PushClip { rect: area });
            for (index, rect, visible_rect) in self.collect_rows_in(area, id)
            {
                let kind = self.collect_meta.get(index).map(|meta| collect_kind_index(meta.kind));
                if separated
                    && previous_kind.is_some()
                    && kind != previous_kind
                    && rect.y - 4. > area.y
                {
                    list.push(DrawCommand::FillRoundRect { rect: Rect::new(area.x, rect.y - 4., area.width, 1.), radius: 0., color: color.with_alpha(0.38) });
                }
                previous_kind = kind.or(previous_kind);
                let item = &self.collect[index];
                // 收集项外框就是这一行的行框（列表区内的可见部分）。
                list.note_box(crate::native_ui::render::geometry_dump::keys::COLLECT_ITEM, visible_rect);
                // 悬停条目：旧界面 `li:hover` 换强调表面与焦点边框；原生先用同一文字色低透明度铺底，
                // 不引主题令牌、不改行几何。
                let selected = self.collect_name(index).is_some_and(|name| self.collect_selections.get(id).is_some_and(|s| s.contains(name)));
                if selected || self.collect_hover(id) == Some(index)
                {
                    list.push(DrawCommand::FillRoundRect { rect: Rect::new(rect.x + 0.5, rect.y + 0.5, (rect.width - 1.).max(0.), (rect.height - 1.).max(0.)), radius: 2., color: color.with_alpha(if selected { 0.22 } else { 0.10 }) });
                }
                draw_collect_row(list, item, rect, visible_rect, self.collect_image_width, color, title_size, detail_size);
            }
            list.push(DrawCommand::PopClip);
            // 滚动条：只画 4 DIP 覆盖式滑块（页面是系统滚动条，原生先给可滚动提示，不占行宽）。
            if let Some(bar) = self.collect_vertical_bar(area, id)
            {
                let (hover, press) = self.hover_press(id);
                bar.draw(list, color, hover.as_deref() == Some("scrollbar"), press.as_deref() == Some("scrollbar"));
            }
            // 状态栏：与页面同一口径（读取失败 / N 项），次要色 70%；矮内容盒没有状态轨道就不画。
            if status.height > 0.
            {
                // 状态栏同旧界面：有筛选时给「显示 可见 / 总数 项」，否则给「N 项」。
                let status_text = if self.collect_note.is_some()
                {
                    "读取失败".to_string()
                }
                else if visible < self.collect.len()
                {
                    format!("显示 {visible} / {} 项", self.collect.len())
                }
                else
                {
                    format!("{} 项", self.collect.len())
                };
                list.push_tagged(crate::native_ui::render::geometry_dump::keys::COLLECT_STATUS, DrawCommand::Caption { rect: status, text: status_text, size: 13., weight: 400, color: color.with_alpha(0.7), align: TextAlign::Start });
            }
        }
    }
}

/// 收集箱夹具：与旧 UI 夹具同形（3 条文字、1 条图片、1 条其他文件），
/// 其中一条摘要足够长以覆盖三行截断；图片用自造纯色像素，不读磁盘。
pub(super) fn geometry_collect_rows() -> Vec<CollectRow>
{
    let preview = crate::native_ui::render::draw::ImageRef::new(std::sync::Arc::new(crate::backend::platform::windows::shell_image::ShellImage { width: 96, height: 64, bgra: vec![0x80; 96 * 64 * 4], data_url: String::new() }));
    let text = |title: &str, summary: &str| CollectRow { title: title.to_string(), summary: summary.to_string(), source: Some(CollectSource::Markdown(String::new())), image: None };
    vec![
        text("会议纪要.md", "讨论了原生还原契约、四件套前置与矩阵覆盖范围\n结论是先把旧 UI 的硬指标固化\n再逐屏对齐"),
        CollectRow { title: "桌面截图.png".to_string(), summary: "图片条目".to_string(), source: Some(CollectSource::Image(std::path::PathBuf::from("桌面截图.png"))), image: Some(preview) },
        text("资料映射.lnk", ""),
        text("长文本.md", "一行很长的摘要文本，用来验证收集箱条目的三行省略与行高节奏是否和旧 UI 一致；再补充一些字符让摘要必然溢出。"),
        text("不可用条目.md", ""),
    ]
}

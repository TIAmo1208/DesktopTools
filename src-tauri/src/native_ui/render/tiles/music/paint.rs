//! 音乐绘制：不测量或反推命中区域。图标直接栅格化项目自带 SVG。
use super::*;
use crate::backend::platform::windows::shell_image::ShellImage;
use std::{cell::RefCell, sync::Arc};

const ICONS: [&str; 11] = [include_str!("../../../../../../resources/music-skip-back.svg"), include_str!("../../../../../../resources/music-play.svg"), include_str!("../../../../../../resources/music-skip-forward.svg"), include_str!("../../../../../../resources/music-pause.svg"), include_str!("../../../../../../resources/fence-toggle-collapse.svg"), include_str!("../../../../../../resources/fence-toggle-expand.svg"), include_str!("../../../../../../resources/editor-link.svg"), include_str!("../../../../../../resources/fence-sort.svg"), include_str!("../../../../../../resources/fence-layout-tile.svg"), include_str!("../../../../../../resources/fence-layout-list.svg"), include_str!("../../../../../../resources/collect-new.svg")];
/// 天气标题详情入口使用原版链接图标，与折叠按钮共用 DPI 缓存。
pub fn detail_icon(color: Color, scale: f32) -> ImageRef { icon(6, color, scale) }
/// 音乐标题栏折叠按钮复用同一份 16 DIP 的 SVG 像素缓存。
pub fn collapse_icon(collapsed: bool, color: Color, scale: f32) -> ImageRef { icon(if collapsed { 5 } else { 4 }, color, scale) }
/// 围栏标题工具列的排序按钮；只换图标，不新引字体或依赖。
pub fn fence_sort_icon(color: Color, scale: f32) -> ImageRef { icon(7, color, scale) }
/// 围栏标题工具列的布局按钮：当前布局为平铺时画平铺图标，列表时画列表图标。
pub fn fence_layout_icon(list_layout: bool, color: Color, scale: f32) -> ImageRef { icon(if list_layout { 9 } else { 8 }, color, scale) }
/// 收集箱标题工具列的「新建收集项」按钮：与围栏同一份 16 DIP 的 SVG 像素缓存。
pub fn collect_new_icon(color: Color, scale: f32) -> ImageRef { icon(10, color, scale) }
// 同一窗口线程通常只有一种主题和 DPI；缓存有上限，且共享相同的像素身份给 painter。
thread_local! { static ICON_CACHE: RefCell<Vec<((usize,Color,u32),ImageRef)>> = const { RefCell::new(Vec::new()) }; }
fn icon(index: usize, color: Color, scale: f32) -> ImageRef
{
    let size = (16.0 * scale).round().max(1.0) as u32;
    let key = (index, color, size);
    ICON_CACHE.with_borrow_mut(|cache| {
        if let Some((_, image)) = cache.iter().find(|(stored, _)| stored == &key)
        {
            return image.clone();
        }
        let svg = ICONS[index].replace("currentColor", &format!("#{:06x}", color.0 >> 8));
        let tree = resvg::usvg::Tree::from_data(svg.as_bytes(), &Default::default()).expect("内置音乐图标 SVG 必须有效");
        let mut pixels = resvg::tiny_skia::Pixmap::new(size, size).expect("分配音乐图标");
        resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(size as f32 / tree.size().width(), size as f32 / tree.size().height()), &mut pixels.as_mut());
        let mut bgra = pixels.take();
        for pixel in bgra.chunks_exact_mut(4)
        {
            pixel.swap(0, 2);
            // 图标沿用 currentColor 的 alpha；BGRA 已预乘，四个通道必须一并衰减。
            let alpha = (color.0 & 255) as u16;
            if alpha != 255
            {
                for channel in pixel
                {
                    *channel = ((u16::from(*channel) * alpha + 127) / 255) as u8;
                }
            }
        }
        let image = ImageRef::new(Arc::new(ShellImage { width: size as i32, height: size as i32, bgra, data_url: String::new() }));
        if cache.len() >= 32
        {
            cache.remove(0);
        }
        cache.push((key, image.clone()));
        image
    })
}

/// CSS object-fit:cover / object-position:center。与 contain 不同，溢出部分交给父层 clip。
fn cover(cell: Rect, image: &ImageRef) -> Rect
{
    let scale = (cell.width / image.width() as f32).max(cell.height / image.height() as f32);
    let width = image.width() as f32 * scale;
    let height = image.height() as f32 * scale;
    Rect::new(cell.x + (cell.width - width) / 2.0, cell.y + (cell.height - height) / 2.0, width, height)
}

pub(super) fn caption(rect: Rect, text: &str, size: f32, color: Color) -> DrawCommand { DrawCommand::Caption { rect, text: text.into(), size, weight: 400, color, align: TextAlign::Start } }

pub fn draw_music(view: &MusicView, layout: &MusicLayout, text: Color, border: Color) -> DrawList
{
    frame(
        view,
        layout,
        text,
        border,
        |list, key, cmd| list.push_tagged(key, cmd),
        |list, rect, ink| {
            list.push(DrawCommand::PushClip { rect });
            for row in rows(rect, rect.height, &view.lyrics, view.current_lyric, layout.kind == MusicLayoutKind::Compact && layout.placement == LyricsPlacement::Bottom)
            {
                list.push(caption(row.rect, row.text, row.size, ink.with_alpha(row.opacity)));
            }
            list.push(DrawCommand::PopClip);
        },
    )
}
pub(super) fn frame(view: &MusicView, layout: &MusicLayout, text: Color, border: Color, mut label: impl FnMut(&mut DrawList, &str, DrawCommand), mut lyrics: impl FnMut(&mut DrawList, Rect, Color)) -> DrawList
{
    let mut list = DrawList::new();
    let image = view.artwork.as_ref().filter(|img| view.has_session && img.width() > 0 && img.height() > 0);
    let overlay = layout.kind == MusicLayoutKind::Compact && image.is_some();
    let ink = if overlay { Color(0xffffffff) } else { text };
    let edge = if overlay { Color(0xffffffff).with_alpha(0.38) } else { border };
    let scale = layout.pixel_scale;
    list.note_box(keys::MUSIC_CONTENT, layout.content);
    list.push(DrawCommand::PushClip { rect: layout.content });
    list.note_box(keys::MUSIC_ARTWORK, layout.artwork);
    if let Some(image) = image
    {
        let rect = layout.artwork;
        list.push(DrawCommand::PushClip { rect });
        list.push(DrawCommand::Image { rect: cover(rect, image), image: image.clone() });
        if overlay
        {
            let split = rect.height * 0.4;
            for (y, h, from, to) in [(rect.y, split, 0.12, 0.35), (rect.y + split, rect.height - split, 0.35, 0.82)]
            {
                list.push(DrawCommand::FillLinearGradient { rect: Rect::new(rect.x, y, rect.width, h), radius: 0.0, from: Color(0).with_alpha(from), to: Color(0).with_alpha(to), angle: 90.0 });
            }
        }
        list.push(DrawCommand::PopClip);
    }
    let status = match view.playback.as_str()
    {
        "playing" => "正在播放",
        "paused" => "已暂停",
        _ => "",
    };
    let source = [if layout.show_source { view.source.as_str() } else { "" }, status].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
    list.note_box(keys::MUSIC_METADATA, layout.metadata);
    // 有会话时，三行的 ScrollingText 外壳和 track 各自命中 .music-control__metadata span。
    // 此衰减只作用于真实墨色，外层 strong/span/small 自己的 computed opacity 不变。
    if view.has_session
    {
        list.push_child_opacity(0.78 * 0.78);
    }
    for (key, rect, value, size, opacity) in [(keys::MUSIC_TITLE, layout.title, view.title.as_str(), layout.title_size, 1.0), (keys::MUSIC_ARTIST, layout.artist, view.artist.as_str(), layout.artist_size, 0.78), ("music.source", layout.source, source.as_str(), layout.font_size * 12.0 / 13.0, 0.78)]
    {
        label(&mut list, key, caption(rect, if view.has_session { value } else { "" }, size, ink.with_alpha(opacity)));
    }
    if view.has_session
    {
        list.push(DrawCommand::PopOpacity);
    }
    if let Some(strip) = layout.spectrum
    {
        list.note_box(keys::MUSIC_SPECTRUM, strip);
        spectrum(&mut list, strip, view, text, scale);
    }
    list.note_box("music.actions", layout.actions);
    for (i, (rect, key)) in layout.buttons.iter().zip(["music.prev", "music.play", "music.next"]).enumerate()
    {
        let disabled = !view.button_enabled(i);
        if disabled
        {
            list.push(DrawCommand::PushOpacity { opacity: 0.48 });
        }
        // 标注真实描边：D2D 沿中心线绘制，外沿正好是命中使用的按钮盒。
        list.note_rounded_box(key, *rect, 3.0);
        list.push_tagged(key, DrawCommand::StrokeRoundRect { rect: Rect::new(rect.x + 0.5, rect.y + 0.5, rect.width - 1.0, rect.height - 1.0), radius: 2.5, width: 1.0, color: edge });
        let index = if i == 1 && view.has_session && view.playback == "playing" { 3 } else { i };
        list.push(DrawCommand::Image { rect: Rect::new(rect.x + (rect.width - 16.0) / 2.0, rect.y + (rect.height - 16.0) / 2.0, 16.0, 16.0), image: icon(index, ink, scale) });
        if disabled
        {
            list.push(DrawCommand::PopOpacity);
        }
    }
    if let Some(rect) = layout.lyrics
    {
        lyrics(&mut list, rect, ink);
    }
    list.push(DrawCommand::PopClip);
    list
}

/// 算法与旧 canvas 一致：先将画布取整到物理像素，再对每段取峰值。取样时绝不凭空抬高零电平。
fn spectrum(list: &mut DrawList, rect: Rect, view: &MusicView, color: Color, scale: f32)
{
    if rect.width <= 0.0 || rect.height <= 0.0
    {
        return;
    }
    let count = view.bands.unwrap_or(SPECTRUM_BANDS).min((rect.width / 3.0).floor() as usize).max(1);
    let width = (rect.width * scale).round().max(1.0);
    let height = (rect.height * scale).round().max(1.0);
    let step = (width / count as f32).min(12.0 * scale);
    let offset = (width - step * count as f32) / 2.0;
    let mut bar = |x: f32, w: f32, h: f32, alpha: f32| {
        let h = h * rect.height / height;
        list.push(DrawCommand::FillRoundRect { rect: Rect::new(rect.x + x * rect.width / width, rect.bottom() - h, w * rect.width / width, h), radius: 0.0, color: color.with_alpha(alpha) });
    };
    if !view.has_session || view.playback != "playing" || view.muted || view.bins.iter().all(|v| *v == 0)
    {
        bar(offset, step * count as f32, scale.max(1.0), 0.3);
        return;
    }
    let w = (step * 0.72).max(1.0);
    for i in 0..count
    {
        let start = i * view.bins.len() / count;
        let end = ((i + 1) * view.bins.len() / count).max(start + 1);
        let peak = view.bins[start..end].iter().copied().max().unwrap_or(0);
        let h = peak as f32 / 255.0 * height;
        if h >= 0.5
        {
            bar(offset + i as f32 * step + (step - w) / 2.0, w, h, 0.75);
        }
    }
}

/// 当前句居中的可见窗口，译文优先留一行；首句前不高亮、文末贴边。
pub(super) struct Row<'a>
{
    pub index: usize,
    pub translation: bool,
    pub rect: Rect,
    pub text: &'a str,
    pub size: f32,
    pub opacity: f32,
}
pub(super) fn rows(rect: Rect, capacity: f32, lines: &[(String, Option<String>)], active: Option<usize>, bottom_align: bool) -> Vec<Row<'_>>
{
    if capacity < 17.0 || lines.is_empty()
    {
        return vec![];
    }
    let rows = ((capacity - 17.0) / 18.0).floor() as usize + 1;
    let active = active.map(|i| i.min(lines.len() - 1));
    let translation = active.and_then(|i| lines[i].1.as_deref()).filter(|s| !s.is_empty() && rows > 1);
    let count = (rows - usize::from(translation.is_some())).min(lines.len());
    let start = active.unwrap_or(0).saturating_sub(count / 2).min(lines.len() - count);
    let used = (count + usize::from(translation.is_some())) as f32 * 18.0 - 2.0 + if active.is_some() { 1.0 } else { 0.0 };
    let mut y = rect.y + (rect.height - used) * if bottom_align { 1.0 } else { 0.5 };
    let mut result = Vec::with_capacity(count + usize::from(translation.is_some()));
    for i in start..start + count
    {
        let current = active == Some(i);
        let h = if current { 17.0 } else { 16.0 };
        result.push(Row { index: i, translation: false, rect: Rect::new(rect.x, y, rect.width, h), text: &lines[i].0, size: if current { 14.0 } else { 13.0 }, opacity: if current { 1.0 } else { 0.62 } });
        y += h + 2.0;
        if current && let Some(line) = translation
        {
            result.push(Row { index: i, translation: true, rect: Rect::new(rect.x, y, rect.width, 16.0), text: line, size: 12.0, opacity: 0.52 });
            y += 18.0;
        }
    }
    result
}

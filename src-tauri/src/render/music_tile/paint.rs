//! 音乐绘制：不测量或反推命中区域。图标直接栅格化项目自带 SVG。
use super::*;
use crate::platform::windows::shell_image::ShellImage;
use std::{cell::RefCell, sync::Arc};

const ICONS: [&str; 6] = [include_str!("../../../../resources/music-skip-back.svg"), include_str!("../../../../resources/music-play.svg"), include_str!("../../../../resources/music-skip-forward.svg"), include_str!("../../../../resources/music-pause.svg"), include_str!("../../../../resources/fence-toggle-collapse.svg"), include_str!("../../../../resources/fence-toggle-expand.svg")];
/// 音乐标题栏折叠按钮复用同一份 16 DIP 的 SVG 像素缓存。
pub fn collapse_icon(collapsed: bool, color: Color, scale: f32) -> ImageRef { icon(if collapsed { 5 } else { 4 }, color, scale) }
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
pub(crate) fn cover(cell: Rect, image: &ImageRef) -> Rect
{
    let scale = (cell.width / image.width() as f32).max(cell.height / image.height() as f32);
    let width = image.width() as f32 * scale;
    let height = image.height() as f32 * scale;
    Rect::new(cell.x + (cell.width - width) / 2.0, cell.y + (cell.height - height) / 2.0, width, height)
}
/// 算法与旧 canvas 一致：先将画布取整到物理像素，再对每段取峰值。取样时绝不凭空抬高零电平。
pub(crate) fn spectrum(list: &mut DrawList, rect: Rect, view: &MusicView, color: Color, scale: f32)
{
    if rect.width <= 0.0 || rect.height <= 0.0
    {
        return;
    }
    let count = view.bands.unwrap_or(32).min((rect.width / 3.0).floor() as usize).max(1);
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

/// 把媒体传输动作映射到已有资源；播放中的主按钮显示暂停。
pub(crate) fn transport_icon(index: usize, playing: bool, color: Color, scale: f32) -> ImageRef { icon(if index == 1 && playing { 3 } else { index }, color, scale) }

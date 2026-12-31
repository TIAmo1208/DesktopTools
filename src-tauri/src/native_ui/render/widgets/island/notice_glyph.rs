//! 消息条目的三档图形：应用 Logo → 类型图形 → 铃铛。
//!
//! 胶囊锚点、hover 锚点与展开消息行都从这里取图形，避免三处各写一套判断。

use crate::native_ui::render::{draw::ImageRef, music_tile};

/// 加载中、成功、警告、错误与铃铛沿用已有的素材贴图；默认一律用素材，不用程序化图形。
pub(crate) const SUCCESS: &str = include_str!("../../../../../../resources/editor-check.svg");
pub(crate) const WARNING: &str = include_str!("../../../../../../resources/message-warning.svg");
pub(crate) const ERROR: &str = include_str!("../../../../../../resources/message-error.svg");
pub(crate) const BELL: &str = include_str!("../../../../../../resources/bell.svg");
pub(crate) const LOADING: &str = include_str!("../../../../../../resources/loading.svg");

/// 当前毫秒时钟：只给动画相位用，不做业务时间。
pub(crate) fn clock_millis() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|elapsed| elapsed.as_millis() as u64).unwrap_or(0) }

/// 消息图标位的边长（DIP）：胶囊锚点、hover 行与展开消息行三处同一尺寸。
pub(crate) const PIXELS_DIP: f32 = 26.0;

/// 图标位在设备像素下的边长：蒙版按这个像素数做，绘制端就是一对一贴图，不会再缩放一次。
pub(crate) fn pixels_at(scale: f32) -> usize { ((PIXELS_DIP * scale).round() as usize).clamp(8, 64) }

/// 底板底色的容差：字标与底色差在这个范围内就算同一块底板，用来裁掉字标周围的留白。
const PLATE_TOLERANCE: i32 = 10;

/// 加载图形的旋转角：1200ms 一圈、30° 一档，正好对上 12 张缓存。
pub(crate) fn loading_degrees() -> f32 { loading_step() as f32 * 10. }

/// 当前旋转档位（0..36）：每档 10°，1200ms 一圈。
pub(crate) fn loading_step() -> u32 { ((clock_millis() % 1_200) / (1_200 / 36)) as u32 }

/// 一条消息在图标位上可用的图形。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) enum NoticeGlyph
{
    /// 系统通知的应用 Logo；锚点与消息行都按原比例放入各自的图标位。
    Logo(ImageRef),
    /// 成功 / 警告 / 错误的固定图形。
    Type(&'static str),
    /// 普通信息、未知类型与 Logo 解码失败。
    #[default]
    Bell,
}

/// 这个图形是不是加载中：只有它需要旋转与逐帧重绘。
pub(crate) fn is_loading(glyph: &NoticeGlyph) -> bool { matches!(glyph, NoticeGlyph::Type(svg) if *svg == LOADING) }

/// 四档选择：条目带应用 Logo 用 Logo；加载中用加载图形；其余成功/警告/错误用类型图形；最后才用铃铛。
///
/// 与旧 WebView 的 `islandNotificationTone` 同序：loading 优先于消息类型，加载过程中图标不随完成跳变。
pub(crate) fn notice_glyph(message_type: &str, icon_url: Option<&str>, loading: bool) -> NoticeGlyph
{
    if let Some(image) = icon_url.filter(|url| !url.is_empty()).and_then(logo)
    {
        return NoticeGlyph::Logo(image);
    }
    if loading
    {
        return NoticeGlyph::Type(LOADING);
    }
    match message_type
    {
        "success" => NoticeGlyph::Type(SUCCESS),
        "warning" => NoticeGlyph::Type(WARNING),
        "error" => NoticeGlyph::Type(ERROR),
        _ => NoticeGlyph::Bell,
    }
}

/// 图标位里的应用 Logo：按图标位像素做的圆形徽标。
///
/// 图标来路差别很大，按「有没有底板」分两支：
/// - 底板上压着字标（例如一块整色底板上只有一个图形）：底色铺满圆，字标缩放到圆的内接正方形——
///   原来只占一半的就放大到两倍，四个角仍在圆内，圆遮罩切不到字标；
/// - 字标已占满整幅，或图案本身就是整幅（浏览器那种彩色圆盘、笔画顶到四角的标志）：按满幅圆裁。
///
/// 蒙版直接做在图标位的设备像素上，绘制端是一对一贴图；让绘制端缩放硬边图标会发虚。
///
/// 按「源位图 + 像素边长」缓存：同一条消息反复重绘不重复做徽标。
///
/// 缓存同时持有源位图，不能只存地址：源图释放后新图会落在同一地址，那时旧徽标会被当成新图标的。
pub(crate) fn circular_logo(image: &ImageRef, pixels: usize) -> ImageRef
{
    type ShellImage = crate::backend::platform::windows::shell_image::ShellImage;
    static CACHE: std::sync::Mutex<Vec<(std::sync::Arc<ShellImage>, usize, ImageRef)>> = std::sync::Mutex::new(Vec::new());
    let arc = image.arc();
    let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
    if let Some((_, _, badge)) = cache.iter().find(|(source, side, _)| *side == pixels && std::sync::Arc::ptr_eq(source, &arc))
    {
        return badge.clone();
    }
    let badge = ImageRef::new(std::sync::Arc::new(badge_source(image, pixels)));
    if cache.len() >= 8
    {
        cache.remove(0);
    }
    cache.push((arc, pixels, badge.clone()));
    badge
}

/// 徽标本体：见 `circular_logo` 的两支。
fn badge_source(image: &ImageRef, pixels: usize) -> crate::backend::platform::windows::shell_image::ShellImage
{
    use crate::backend::platform::windows::shell_image::ShellImage;
    let source = image.arc();
    let (sw, sh) = (source.width.max(1) as usize, source.height.max(1) as usize);
    let full = sw.min(sh);
    let Some(plate) = plate_colour(&source) else { return music_tile::circle_mask_at(image, pixels) };
    let frame = content_box(&source, plate);
    let (width, height) = (frame.2 - frame.0, frame.3 - frame.1);
    if width.max(height) * 10 >= full * 9
    {
        // 字标已经占满整幅：与满幅圆裁结果一样，不必重画。
        return music_tile::circle_mask_at(image, pixels);
    }
    // 小字标：底色铺满圆，字标缩放到圆的内接正方形（直径的 0.71 倍）。
    let mut bgra = vec![0u8; pixels * pixels * 4];
    plate_circle(&mut bgra, pixels, plate);
    let inscribed = ((pixels as f32 / std::f32::consts::SQRT_2).round() as usize).clamp(1, pixels);
    let (patch_width, patch_height) = contain(width, height, inscribed);
    let patch = music_tile::resample_rect(&source, frame, patch_width, patch_height);
    blit(&mut bgra, pixels, &patch, patch_width, patch_height);
    ShellImage { width: pixels as i32, height: pixels as i32, bgra, data_url: String::new() }
}

/// 字标（或整张图）的内容矩形：整行整列都是底色或透明的边会被裁掉，留下的就是字标本身。
fn content_box(source: &crate::backend::platform::windows::shell_image::ShellImage, plate: [u8; 4]) -> (usize, usize, usize, usize)
{
    let (sw, sh) = (source.width.max(1) as usize, source.height.max(1) as usize);
    let (mut left, mut top, mut right, mut bottom) = (sw, sh, 0, 0);
    for y in 0..sh
    {
        for x in 0..sw
        {
            if is_background(pixel_at(source, x, y), plate)
            {
                continue;
            }
            (left, top) = (left.min(x), top.min(y));
            (right, bottom) = (right.max(x + 1), bottom.max(y + 1));
        }
    }
    if right <= left || bottom <= top
    {
        return (0, 0, sw, sh); // 纯色图：没有字标可裁，按满幅。
    }
    (left, top, right, bottom)
}

/// 单个像素：BGRA。
fn pixel_at(source: &crate::backend::platform::windows::shell_image::ShellImage, x: usize, y: usize) -> [u8; 4]
{
    let base = (y * source.width.max(1) as usize + x) * 4;
    [source.bgra[base], source.bgra[base + 1], source.bgra[base + 2], source.bgra[base + 3]]
}

/// 这个像素算不算「底板」：与底板同色，或者本来就透明。
fn is_background(pixel: [u8; 4], plate: [u8; 4]) -> bool
{
    pixel[3] < 8 || (0..4).all(|channel| (i32::from(pixel[channel]) - i32::from(plate[channel])).abs() <= PLATE_TOLERANCE)
}

/// 底板色：取图标内侧一点的像素，这种颜色还要占到四成面积才算真底板。
///
/// 浏览器图标的内侧只是彩色圆环上的一点，其余颜色各占一两成，那种图标按满幅圆裁。
fn plate_colour(source: &crate::backend::platform::windows::shell_image::ShellImage) -> Option<[u8; 4]>
{
    let (sw, sh) = (source.width.max(1) as usize, source.height.max(1) as usize);
    let probe = pixel_at(source, sw / 2, (sh / 12).min(sh - 1)); // 内侧一点：避开圆角与描边。
    if probe[3] < 224
    {
        return None; // 内侧就是透明的图标没有底板。
    }
    let same = |pixel: [u8; 4]| pixel[3] >= 8 && (0..4).all(|channel| (i32::from(pixel[channel]) - i32::from(probe[channel])).abs() <= PLATE_TOLERANCE);
    let matching = (0..sh).flat_map(|y| (0..sw).map(move |x| (x, y))).filter(|&(x, y)| same(pixel_at(source, x, y))).count();
    (matching * 100 >= sw * sh * 40).then_some(probe)
}

/// 底板色的圆：与 `circle_mask_at` 同一套 1.5 px 羽化，边缘才不会硬。
fn plate_circle(bgra: &mut [u8], pixels: usize, plate: [u8; 4])
{
    let (centre, radius) = (pixels as f32 / 2.0, pixels as f32 / 2.0);
    for y in 0..pixels
    {
        for x in 0..pixels
        {
            let distance = ((x as f32 + 0.5 - centre).powi(2) + (y as f32 + 0.5 - centre).powi(2)).sqrt();
            let coverage = ((radius - distance) / 1.5 + 0.5).clamp(0.0, 1.0);
            let base = (y * pixels + x) * 4;
            for channel in 0..4
            {
                bgra[base + channel] = (f32::from(plate[channel]) * coverage).round() as u8;
            }
        }
    }
}

/// 等比装进方框：长边等于方框边长，短边按比例缩。
fn contain(width: usize, height: usize, box_side: usize) -> (usize, usize)
{
    if width >= height
    {
        (box_side, (height * box_side / width.max(1)).max(1))
    }
    else
    {
        ((width * box_side / height.max(1)).max(1), box_side)
    }
}

/// 把一块预乘 Alpha 的补丁居中叠到方框上：字标叠在底色上、透明底图形叠在空画布上共用这一条。
fn blit(bgra: &mut [u8], pixels: usize, patch: &[u8], patch_width: usize, patch_height: usize)
{
    let (left, top) = ((pixels.saturating_sub(patch_width)) / 2, (pixels.saturating_sub(patch_height)) / 2);
    for y in 0..patch_height
    {
        for x in 0..patch_width
        {
            let from = (y * patch_width + x) * 4;
            let to = ((top + y) * pixels + left + x) * 4;
            if to + 4 > bgra.len()
            {
                continue;
            }
            let alpha = u32::from(patch[from + 3]);
            let rest = 255 - alpha;
            for channel in 0..4
            {
                let over = (u32::from(patch[from + channel]) * 255 + u32::from(bgra[to + channel]) * rest + 127) / 255;
                bgra[to + channel] = over.min(255) as u8;
            }
        }
    }
}

/// 应用 Logo 解码缓存：同一数据 URL 只解码一次，消息刷新时不重复读图。
///
/// 只保留最近 8 个 URL，超出后整体丢弃重来；浮岛同时最多显示 5 条消息，够覆盖一轮列表。
/// 解码入口与桌面音乐格、浮岛音乐封面共用，不新开线程，也不在绘制帧里读盘。
fn logo(url: &str) -> Option<ImageRef>
{
    static CACHE: std::sync::Mutex<Vec<(String, Option<ImageRef>)>> = std::sync::Mutex::new(Vec::new());
    let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
    if let Some((_, image)) = cache.iter().find(|(cached, _)| cached == url)
    {
        return image.clone();
    }
    let image = music_tile::decode_artwork(url).filter(|image| image.width() > 0 && image.height() > 0);
    if cache.len() >= 8
    {
        cache.clear();
    }
    cache.push((url.to_string(), image.clone()));
    image
}

#[cfg(test)]
mod tests
{
    use super::*;
    use base64::Engine;

    /// 一像素真实 PNG 数据 URL：走与系统通知 Logo 相同的解码路径。
    fn logo_url() -> String
    {
        let mut encoded = std::io::Cursor::new(Vec::new());
        let rgba = image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]));
        image::DynamicImage::ImageRgba8(rgba).write_to(&mut encoded, image::ImageFormat::Png).unwrap();
        format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(encoded.into_inner()))
    }

    /// 行内 Logo 走圆形遮罩：四角被清掉、中心保留，并与源图同一份缓存。
    #[test]
    fn circular_logo_clears_corners_and_is_cached()
    {
        let source = music_tile::decode_artwork(&logo_url()).expect("一像素 Logo 应可解码");
        let masked = circular_logo(&source, 26);
        assert!(masked.width() > 0 && masked.height() > 0, "遮罩后仍应有像素");
        assert_eq!(masked.width(), masked.height(), "圆形遮罩输出正方形");
        let again = circular_logo(&source, 26);
        assert!(std::sync::Arc::ptr_eq(&masked.arc(), &again.arc()), "同一源图命中缓存");
    }

    /// 缓存必须自己持有源位图：只记地址时源图一释放，同尺寸的新图会落在同一地址，旧遮罩就串到别的应用。
    #[test]
    fn circular_logo_cache_keeps_the_source_alive()
    {
        let source = music_tile::decode_artwork(&logo_url()).expect("一像素 Logo 应可解码");
        let arc = source.arc();
        assert_eq!(std::sync::Arc::strong_count(&arc), 2, "解码结果只有调用方与本处持有");
        let _ = circular_logo(&source, 26);
        assert_eq!(std::sync::Arc::strong_count(&arc), 3, "遮罩缓存持有源图，地址不会被新图复用");
    }

    /// 造一张方图：整幅是底板色，中央放一块字标色方块。
    fn source_image(side: usize, plate: [u8; 4], glyph: Option<([u8; 4], usize)>) -> ImageRef
    {
        let (glyph_colour, glyph_side) = glyph.unwrap_or((plate, 0));
        let mut bgra = Vec::with_capacity(side * side * 4);
        for y in 0..side
        {
            for x in 0..side
            {
                let inside = x >= (side - glyph_side) / 2 && x < (side + glyph_side) / 2 && y >= (side - glyph_side) / 2 && y < (side + glyph_side) / 2;
                bgra.extend_from_slice(if inside { &glyph_colour } else { &plate });
            }
        }
        ImageRef::new(std::sync::Arc::new(crate::backend::platform::windows::shell_image::ShellImage { width: side as i32, height: side as i32, bgra, data_url: String::new() }))
    }

    /// 取单通道：只看一个通道，避开羽化边缘的舍入差异。
    fn sample(image: &crate::backend::platform::windows::shell_image::ShellImage, x: usize, y: usize, channel: usize) -> u8 { image.bgra[(y * image.width.max(1) as usize + x) * 4 + channel] }

    /// 字标压在大底板上：放大到圆的内接正方形，原来只占小半的字标现在顶到图标位边缘。
    #[test]
    fn badge_grows_a_small_glyph_to_the_inscribed_square()
    {
        let source = source_image(64, [32, 32, 32, 255], Some(([255, 255, 255, 255], 12)));
        let badge = circular_logo(&source, 64).arc();
        assert_eq!((badge.width, badge.height), (64, 64), "徽标按图标位像素边长输出");
        assert_eq!(sample(&badge, 32, 12, 0), 255, "字标占了圆心上方二十像素，远超原来的六像素");
        assert_eq!(sample(&badge, 0, 0, 3), 0, "圆外仍然透明，徽标是圆的");
    }

    /// 没有底板的图标（四角透明）走满幅圆裁：图案铺满整幅时不重画，圆外照样清掉。
    #[test]
    fn badge_masks_a_plate_less_glyph_at_full_bleed()
    {
        let source = source_image(64, [0, 0, 0, 0], Some(([60, 60, 60, 255], 40)));
        let badge = circular_logo(&source, 64).arc();
        assert_eq!((badge.width, badge.height), (64, 64), "仍按图标位像素输出");
        assert_eq!(sample(&badge, 0, 0, 3), 0, "圆外清掉，徽标是圆的");
        assert!(sample(&badge, 32, 32, 3) > 0, "图案本身保留");
    }

    /// 图标位像素随缩放变化，同一张源图按边长各缓存一份。
    #[test]
    fn badge_is_cached_per_size()
    {
        assert_eq!((pixels_at(1.0), pixels_at(1.5), pixels_at(2.0)), (26, 39, 52));
        let source = source_image(64, [32, 32, 32, 255], Some(([255, 255, 255, 255], 12)));
        let (small, large) = (circular_logo(&source, 26), circular_logo(&source, 52));
        assert_eq!((small.width(), large.width()), (26, 52), "按像素边长各缓存一份");
    }


    #[test]
    fn logo_beats_type_and_type_beats_bell()
    {
        let url = logo_url();
        assert!(matches!(notice_glyph("success", Some(&url), false), NoticeGlyph::Logo(_)), "有应用 Logo 时优先用 Logo");
        assert!(matches!(notice_glyph("info", Some(&url), true), NoticeGlyph::Logo(_)), "加载中不换档");
        assert_eq!(notice_glyph("success", None, false), NoticeGlyph::Type(SUCCESS));
        assert_eq!(notice_glyph("warning", None, false), NoticeGlyph::Type(WARNING));
        assert_eq!(notice_glyph("error", None, false), NoticeGlyph::Type(ERROR));
        assert_eq!(notice_glyph("info", None, false), NoticeGlyph::Bell);
        assert_eq!(notice_glyph("info", None, true), NoticeGlyph::Type(LOADING), "加载中优先用加载图形");
        assert_eq!(notice_glyph("error", None, true), NoticeGlyph::Type(LOADING), "加载中即使带错误类型也用加载图形");
        assert_eq!(notice_glyph("", None, false), NoticeGlyph::Bell, "未知类型回落铃铛");
    }

    #[test]
    fn missing_or_undecodable_logo_falls_back_to_next_tier()
    {
        assert_eq!(notice_glyph("success", Some(""), false), NoticeGlyph::Type(SUCCESS));
        assert_eq!(notice_glyph("warning", Some("data:image/png;base64,AAAA"), false), NoticeGlyph::Type(WARNING), "解码失败回落类型图形");
        assert_eq!(notice_glyph("info", Some("https://example.invalid/logo.png"), false), NoticeGlyph::Bell, "外链不读，回落铃铛");
    }
}

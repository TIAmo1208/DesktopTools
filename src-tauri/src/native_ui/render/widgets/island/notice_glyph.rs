//! 消息条目的三档图形：应用 Logo → 类型图形 → 铃铛。
//!
//! 胶囊锚点、hover 锚点与展开消息行都从这里取图形，避免三处各写一套判断。

use crate::native_ui::render::{draw::ImageRef, music_tile};

/// 成功、警告、错误与铃铛沿用展开消息行已有的资源。
pub(crate) const SUCCESS: &str = include_str!("../../../../../../resources/editor-check.svg");
pub(crate) const WARNING: &str = include_str!("../../../../../../resources/message-warning.svg");
pub(crate) const ERROR: &str = include_str!("../../../../../../resources/message-error.svg");
pub(crate) const BELL: &str = include_str!("../../../../../../resources/bell.svg");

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

/// 三档选择：条目带应用 Logo 用 Logo；否则成功/警告/错误用类型图形；都没有才用铃铛。
///
/// 加载中不改变档位，只由调用方沿用现有的 `60%` 不透明度，避免图形在加载与完成之间跳动。
pub(crate) fn notice_glyph(message_type: &str, icon_url: Option<&str>, _loading: bool) -> NoticeGlyph
{
    if let Some(image) = icon_url.filter(|url| !url.is_empty()).and_then(logo)
    {
        return NoticeGlyph::Logo(image);
    }
    match message_type
    {
        "success" => NoticeGlyph::Type(SUCCESS),
        "warning" => NoticeGlyph::Type(WARNING),
        "error" => NoticeGlyph::Type(ERROR),
        _ => NoticeGlyph::Bell,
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

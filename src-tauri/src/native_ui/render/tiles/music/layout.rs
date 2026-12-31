//! 音乐格子宽窄模式、歌词位置与按钮几何。
use super::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MusicLayoutKind
{
    Wide,
    Compact,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LyricsPlacement
{
    None,
    Bottom,
    Right,
}

/// 同一份纯几何供绘制、按钮命中、导出使用。所有矩形都在父表面 DIP 坐标系内。
#[derive(Clone, Debug, PartialEq)]
pub struct MusicLayout
{
    pub content: Rect,
    pub kind: MusicLayoutKind,
    pub placement: LyricsPlacement,
    pub artwork: Rect,
    pub metadata: Rect,
    pub title: Rect,
    pub artist: Rect,
    pub source: Rect,
    pub actions: Rect,
    pub buttons: [Rect; 3],
    pub spectrum: Option<Rect>,
    pub lyrics: Option<Rect>,
    pub pixel_scale: f32,
    pub(super) font_size: f32,
    pub(super) show_source: bool,
    /// 曲名/艺人绘制字号：布局节奏仍按 `font_size`，元素键只改墨迹尺寸（P2）。
    pub title_size: f32,
    pub artist_size: f32,
    /// 来源署名最终字号：标准字号 − 1 DIP 的加性角色（13 基线 12），不按倍率缩放。
    pub source_size: f32,
}

/// 与旧 ResizeObserver 的 offsetHeight 一致，先将信息区取整再叠加 padding 和条带。
pub fn music_minimum_content_height(font_size: f32, spectrum_enabled: bool, compact: bool) -> f32
{
    let (line, source_line) = line_heights(font_size);
    let info = (line * 2.0 + source_line + 4.0).round();
    let extras = match (compact, spectrum_enabled)
    {
        (true, true) => 30.0,
        (true, false) => 12.0,
        (false, true) => 30.0,
        (false, false) => 0.0,
    };
    (info + 30.0 + extras).ceil().max(if spectrum_enabled { 112.0 } else { 94.0 })
}
/// 标题/艺人行盒与来源行盒的加性规则：13 基线同为 16，字号增长时每行按固定 DIP 差值增长。
fn line_heights(font_size: f32) -> (f32, f32) { ((font_size + 3.0).max(16.0), ((font_size - 1.0) + 4.0).max(16.0)) }

/// 与外壳计算最小尺寸共用：字号决定门槛，clientWidth 与前一模式决定滞回。
pub fn music_kind(width: f32, font_size: f32, previous: Option<MusicLayoutKind>) -> MusicLayoutKind
{
    let width = width.round();
    // 宽窄门槛为 13 基线的 228 DIP 加减固定差值，滞回 16/8 DIP 不变。
    let lower = 228.0 + (font_size - 13.0) * 16.0;
    let compact = match previous
    {
        Some(MusicLayoutKind::Compact) => width < lower + 16.0,
        Some(MusicLayoutKind::Wide) => width <= lower,
        None => width < lower + 8.0,
    };
    if compact { MusicLayoutKind::Compact } else { MusicLayoutKind::Wide }
}
pub fn music_layout(content: Rect, view: &MusicView, font_size: f32, spectrum_enabled: bool, show_source: bool, previous: Option<(MusicLayoutKind, LyricsPlacement)>) -> MusicLayout
{
    let width = content.width.round();
    let height = content.height.round();
    let kind = music_kind(content.width, font_size, previous.map(|p| p.0));
    let last = previous.map(|p| p.1);
    let placement = if !view.has_session || view.lyrics.is_empty()
    {
        LyricsPlacement::None
    }
    else if height >= if last == Some(LyricsPlacement::Bottom) { 152.0 } else { 168.0 }
    {
        LyricsPlacement::Bottom
    }
    else if width >= if last == Some(LyricsPlacement::Right) { 404.0 } else { 420.0 }
    {
        LyricsPlacement::Right
    }
    else
    {
        LyricsPlacement::None
    };
    music_boxes(content, font_size, spectrum_enabled, show_source, kind, placement, None, None)
}
/// 稳定布局和歌词开合期间的 CSS 网格只在当前歌词高度、右内边距上不同。
pub(super) fn music_boxes(content: Rect, font_size: f32, spectrum_enabled: bool, show_source: bool, kind: MusicLayoutKind, placement: LyricsPlacement, panel_height: Option<f32>, right_padding: Option<f32>) -> MusicLayout
{
    let compact = kind == MusicLayoutKind::Compact;
    let height = content.height.round();
    let (line, source_line) = line_heights(font_size);
    let info_height = line * 2.0 + source_line + 4.0;
    let padding = if compact { 6.0 } else { 0.0 };
    let bottom_padding = if spectrum_enabled { 0.0 } else { padding };
    let band_space = if !spectrum_enabled
    {
        0.0
    }
    else if compact
    {
        24.0
    }
    else
    {
        30.0
    };
    let minimum = music_minimum_content_height(font_size, spectrum_enabled, compact);
    let lyrics_height = panel_height.unwrap_or((height - minimum - 6.0).max(0.0));
    let media_height = if placement == LyricsPlacement::Bottom
    {
        (content.height - lyrics_height - 6.0).max(0.0)
    }
    else
    {
        content.height
    };
    let cover_limit = if placement == LyricsPlacement::Bottom { minimum } else { content.height };
    let mut side = ((content.width - 24.0) * 0.4).min(cover_limit).max(0.0);
    if placement == LyricsPlacement::Right
    {
        side = side.min((content.width - 308.0).max(0.0));
    }
    let artwork = if compact
    {
        Rect::new(content.x, content.y, content.width, (content.height - if spectrum_enabled { 18.0 } else { 0.0 }).max(0.0))
    }
    else
    {
        Rect::new(content.x, content.y, side, side)
    };
    let x = content.x + if compact { padding } else { side + 12.0 };
    let body_w = (content.right() - x - padding - right_padding.unwrap_or(if placement == LyricsPlacement::Right { 168.0 } else { 0.0 })).max(0.0);
    let body_bottom = if compact { content.bottom() - bottom_padding - band_space } else { content.y + media_height };
    let info_y = if compact { body_bottom - 30.0 - info_height } else { content.y };
    let metadata = Rect::new(x, info_y, body_w, info_height);
    let title = Rect::new(x, info_y, body_w, line);
    let artist = Rect::new(x, title.bottom() + 2.0, body_w, line);
    let source = Rect::new(x, artist.bottom() + 2.0, body_w, source_line);
    let actions = Rect::new(x, body_bottom - 30.0, body_w, 30.0);
    let gap = if compact { 4.0 } else { 11.0 };
    // Blink 的 CSS Grid 用 1/64px 分摊余数，如 208px -> 69.328125、69.328125、69.34375。
    let tracks_width = if compact { 120.0 } else { (body_w - 6.0 - 2.0 * gap).clamp(0.0, 264.0) };
    let track_edge = |i: usize| (tracks_width * 64.0 * i as f32 / 3.0).floor() / 64.0;
    let buttons = std::array::from_fn(|i| Rect::new(x + 3.0 + i as f32 * gap + track_edge(i), actions.y + 3.0, (track_edge(i + 1) - track_edge(i)).max(24.0), 24.0));
    let spectrum = spectrum_enabled.then(|| {
        if compact
        {
            Rect::new(content.x, artwork.bottom(), content.width, 18.0)
        }
        else
        {
            Rect::new(x, metadata.bottom() + 6.0, body_w, 18.0)
        }
    });
    let lyrics = match placement
    {
        LyricsPlacement::None => None,
        LyricsPlacement::Right => Some(Rect::new(content.right() - 156.0, content.y, 156.0, panel_height.unwrap_or(height))),
        LyricsPlacement::Bottom if compact => Some(Rect::new(content.x + 12.0, metadata.y - 6.0 - lyrics_height, (content.width - 24.0).max(0.0), lyrics_height)), // 根 padding 加上歌词自身的 margin-inline。
        LyricsPlacement::Bottom => Some(Rect::new(content.x, content.bottom() - lyrics_height, content.width, lyrics_height)),
    };
    MusicLayout { content, kind, placement, artwork, metadata, title, artist, source, actions, buttons, spectrum, lyrics, font_size, show_source, pixel_scale: 1.0, title_size: font_size, artist_size: font_size, source_size: font_size - 1.0 }
}

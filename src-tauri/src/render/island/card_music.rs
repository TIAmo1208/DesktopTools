//! 从现有 MusicView 绘制岛音乐卡；不订阅 SMTC，不为诊断读取封面或启动频谱。
use super::*;
use crate::render::music_tile::{MusicView, cover, spectrum, transport_icon};
#[derive(Clone, Debug)]
pub(crate) struct Music
{
    pub view: MusicView,
    pub(super) session: String,
    pub(super) timeline_sample: Option<u64>,
    pub(super) range: Option<(u64, u64)>,
    pub position_ms: Option<u64>,
    pub duration_ms: Option<u64>,
}
fn fallback(v: &MusicView) -> String
{
    let parts: Vec<_> = [v.title.as_str(), v.artist.as_str()].into_iter().filter(|s| !s.is_empty()).collect();
    if !parts.is_empty() { parts.join(" · ") } else { status(v).into() }
}
fn status(v: &MusicView) -> &'static str
{
    if !v.has_session
    {
        return "未在播放";
    }
    match v.playback.as_str()
    {
        "playing" => "正在播放",
        "paused" => "已暂停",
        "stopped" => "已停止",
        _ => "播放状态未知",
    }
}
/// 首句前/无词、句中与末句都固定三个行盒；无当前句时中心显示媒体回落。
fn slots(v: &MusicView) -> [String; 3]
{
    let idx = v.current_lyric.filter(|i| *i < v.lyrics.len()).map(|n| n as isize).unwrap_or(-1);
    std::array::from_fn(|slot| {
        let i = idx + slot as isize - 1;
        let line = usize::try_from(i).ok().and_then(|i| v.lyrics.get(i)).map(|l| l.0.as_str()).unwrap_or("");
        if slot == 1 && line.is_empty() { fallback(v) } else { line.into() }
    })
}
impl Music
{
    pub fn height(&self, folded: bool) -> f32
    {
        if folded
        {
            88.
        }
        else
        {
            88. + 8. + 24. + 8. + if self.view.bins.is_empty() { 0. } else { 24. } + 3. * 18.
        }
    }
    pub fn buttons(body: Rect) -> [Rect; 3] { std::array::from_fn(|i| Rect::new(body.x + 100. + i as f32 * 32., body.y + 60., 28., 28.)) }
    pub fn draw(&self, list: &mut DrawList, r: Rect, folded: bool, text: Color, border: Color, dpi: DpiScale, draft: Option<u64>)
    {
        let v = &self.view;
        // 岛的 368 DIP 正文与 88 DIP 封面尺寸固定，不引入桌面格子的紧凑/宽版切换或歌词面板。
        let artwork = Rect::new(r.x, r.y, 88., 88.);
        let title = Rect::new(r.x + 100., r.y, r.width - 100., 16.);
        let has_image = v.artwork.as_ref().filter(|img| v.has_session && img.width() > 0 && img.height() > 0);
        if v.artwork.is_none()
        {
            list.push(DrawCommand::FillRoundRect { rect: artwork, radius: 12., color: border });
            list.push(DrawCommand::Image { rect: Rect::new(r.x + 32., r.y + 32., 24., 24.), image: capsule::icon(include_str!("../../../../resources/island-music-note.svg"), text, 1.2 * dpi.scale()) });
        }
        let show_spectrum = !folded && !v.bins.is_empty();
        list.push(DrawCommand::PushClip { rect: Rect::new(r.x, r.y, r.width, if show_spectrum { self.height(false) } else { 88. }) });
        if let Some(img) = has_image
        {
            list.push(DrawCommand::PushClip { rect: artwork });
            list.push(DrawCommand::Image { rect: cover(artwork, img), image: img.clone() });
            list.push(DrawCommand::PopClip);
        }
        let state = match v.playback.as_str() { "playing" => "正在播放", "paused" => "已暂停", _ => "" };
        let source = [v.source.as_str(), state].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join(" · ");
        if v.has_session { list.push(DrawCommand::PushOpacity { opacity: 0.78 * 0.78 }); }
        for (i, value, size, alpha) in [(0, v.title.as_str(), 13., 1.), (1, v.artist.as_str(), 13., 0.78), (2, source.as_str(), 12., 0.78)]
        {
            capsule::caption(list, Rect::new(title.x, title.y + i as f32 * 18., title.width, 16.), if v.has_session { value.into() } else { String::new() }, size, text.with_alpha(alpha), TextAlign::Start);
        }
        if v.has_session { list.push(DrawCommand::PopOpacity); }
        if show_spectrum { spectrum(list, Rect::new(r.x, r.y + 120., r.width, 18.), v, text, dpi.scale()); }
        for (i, b) in Self::buttons(r).into_iter().enumerate()
        {
            if !v.button_enabled(i) { list.push(DrawCommand::PushOpacity { opacity: 0.48 }); }
            list.push(DrawCommand::StrokeRoundRect { rect: Rect::new(b.x + 0.5, b.y + 0.5, b.width - 1., b.height - 1.), radius: 2.5, width: 1., color: border });
            list.push(DrawCommand::Image { rect: Rect::new(b.x + 6., b.y + 6., 16., 16.), image: transport_icon(i, v.has_session && v.playback == "playing", text, dpi.scale()) });
            if !v.button_enabled(i) { list.push(DrawCommand::PopOpacity); }
        }
        list.push(DrawCommand::PopClip);
        if !v.has_session || v.title.is_empty() { capsule::caption(list, title, status(v).into(), 13., text, TextAlign::Start); }
        if folded
        {
            return;
        }
        let track = Rect::new(r.x, r.y + 96., r.width, 4.);
        list.push(DrawCommand::FillRoundRect { rect: track, radius: 2., color: text.with_alpha(0.18) });
        let position = draft.or(self.position_ms);
        if let (Some(ms), Some((min, max))) = (position, self.range.or_else(|| self.duration_ms.filter(|n| *n > 0).map(|n| (0, n))))
        {
            let fraction = (ms.clamp(min, max) - min) as f64 / (max - min) as f64;
            let width = track.width * fraction as f32;
            list.push(DrawCommand::FillRoundRect { rect: Rect::new(track.x, track.y, width, 4.), radius: 2., color: text.with_alpha(0.8) });
            if self.range.is_some()
            {
                list.push(DrawCommand::FillRoundRect { rect: Rect::new((track.x + width - 5.).clamp(track.x, track.right() - 10.), track.y - 3., 10., 10.), radius: 5., color: text });
            }
        }
        let stamp = |v: Option<u64>| v.map(|ms| format!("{}:{:02}", ms / 60000, ms / 1000 % 60)).unwrap_or_else(|| "--:--".into());
        for (v, align) in [(position, TextAlign::Start), (self.duration_ms, TextAlign::End)]
        {
            capsule::caption(list, Rect::new(r.x, r.y + 101., r.width, 16.), stamp(v), 11., text.with_alpha(0.78), align);
        }
        let y = r.y + self.height(false) - 54.;
        for (i, line) in slots(v).into_iter().enumerate()
        {
            capsule::caption(list, Rect::new(r.x, y + i as f32 * 18., r.width, 18.), line, if i == 1 { 13. } else { 12. }, if i == 1 { text } else { text.with_alpha(0.62) }, TextAlign::Start);
        }
    }
}
#[cfg(test)]
mod tests
{
    use super::*;
    #[test]
    fn lyric_slots_before_during_after_and_without_session()
    {
        let mut v = MusicView { title: "歌名".into(), artist: "艺人".into(), has_session: true, lyrics: ["一", "二", "三"].map(|s| (s.into(), None)).to_vec(), ..Default::default() };
        assert_eq!(slots(&v), ["", "歌名 · 艺人", "一"]);
        v.current_lyric = Some(1);
        assert_eq!(slots(&v), ["一", "二", "三"]);
        v.current_lyric = Some(2);
        assert_eq!(slots(&v), ["二", "三", ""]);
        assert_eq!(slots(&MusicView::default()), ["", "未在播放", ""]);
    }
}

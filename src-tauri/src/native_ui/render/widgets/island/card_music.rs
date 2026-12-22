//! 从现有 MusicView 绘制岛音乐卡；不订阅 SMTC，不为诊断读取封面或启动频谱。
use super::*;
use crate::native_ui::render::music_tile::{MusicView, draw_music, music_layout};
/// 浮岛正文列固定宽（与 `cards::W` 一致）；音乐几何只按角色字号派生纵向盒高，不改列宽。
const MUSIC_COLUMN: f32 = 368.;
#[derive(Clone, Debug)]
pub(crate) struct Music
{
    pub view: MusicView,
    pub(crate) lyric_width: f32,
    pub(super) lyric_offset: f32,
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
    /// 卡头信息列按共享音乐布局实测行高：13 基线仍是 88，字号增大时标题/艺人/来源/按钮轨道一起下移。
    pub(super) fn header_height(&self, fonts: &IslandFonts) -> f32
    {
        let header = Rect::new(0., 0., MUSIC_COLUMN, 88.);
        let geom = music_layout(header, &self.view, fonts.music_title, false, true, None);
        (geom.metadata.height + 6. + 30.).max(88.).max(geom.artwork.height)
    }
    /// 三个歌词行盒步进与当前歌词角色字号同源（13 基线 18，放大后自然增长）。
    fn lyric_step(fonts: &IslandFonts) -> f32 { fonts.lyric_current + 5. }
    pub fn height(&self, folded: bool, fonts: &IslandFonts) -> f32
    {
        let header = self.header_height(fonts);
        if folded
        {
            header
        }
        else
        {
            // 13 基线：卡头 88 + 行盒 16 + 固定间距 24（含 8 进度/5 行间/3 下沿/8 歌词上沿）= 128 歌词区起点，再叠三条歌词行盒与可选频谱带。
            header + Self::time_box_height(fonts) + 24. + if self.view.bins.is_empty() { 0. } else { 24. } + 3. * Self::lyric_step(fonts)
        }
    }
    fn time_box_height(fonts: &IslandFonts) -> f32 { fonts.music_time + 5. }
    pub(super) fn buttons(body: Rect, header_h: f32) -> [Rect; 3] { std::array::from_fn(|i| Rect::new(body.x + 100. + i as f32 * 32., body.y + header_h - 28., 28., 28.)) }
    pub(super) fn seek_box(body: Rect, header_h: f32) -> Rect { Rect::new(body.x, body.y + header_h + 2., body.width, 16.) }
    pub fn draw(&self, list: &mut DrawList, r: Rect, folded: bool, text: Color, border: Color, dpi: DpiScale, draft: Option<u64>, fonts: &IslandFonts)
    {
        let v = &self.view;
        let header_h = self.header_height(fonts);
        let header = Rect::new(r.x, r.y, r.width, header_h);
        let mut geom = music_layout(header, v, fonts.music_title, false, true, None);
        geom.pixel_scale = dpi.scale();
        geom.buttons = Self::buttons(r, header_h);
        geom.actions = Rect::new(geom.buttons[0].x, geom.buttons[0].y, 92., 28.);
        geom.artwork = Rect::new(r.x, r.y, 88., 88.);
        geom.lyrics = None;
        if !folded && !v.bins.is_empty()
        {
            geom.content.height = self.height(false, fonts);
            geom.spectrum = Some(Rect::new(r.x, r.y + header_h + Self::time_box_height(fonts) + 16., r.width, 18.));
        }
        if v.artwork.is_none()
        {
            list.push(DrawCommand::FillRoundRect { rect: geom.artwork, radius: 12., color: border });
            list.push(DrawCommand::Image { rect: Rect::new(r.x + 32., r.y + 32., 24., 24.), image: capsule::icon(include_str!("../../../../../../resources/island-music-note.svg"), text, 1.2 * dpi.scale()) });
        }
        list.append(&draw_music(v, &geom, text, border));
        if !v.has_session || v.title.is_empty()
        {
            capsule::caption(list, geom.title, status(v).into(), fonts.music_title, text, TextAlign::Start);
        }
        if folded
        {
            return;
        }
        let track = Rect::new(r.x, r.y + header_h + 8., r.width, 4.);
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
        let time_h = Self::time_box_height(fonts);
        for (v, align) in [(position, TextAlign::Start), (self.duration_ms, TextAlign::End)]
        {
            capsule::caption(list, Rect::new(r.x, track.y + 5., r.width, time_h), stamp(v), fonts.music_time, text.with_alpha(0.78), align);
        }
        let step = Self::lyric_step(fonts);
        let y = r.y + self.height(false, fonts) - 3. * step;
        for (i, line) in slots(v).into_iter().enumerate()
        {
            let row = Rect::new(r.x, y + i as f32 * step, r.width, step);
            if i == 1 && self.lyric_width > row.width {
                list.push(DrawCommand::PushClip { rect: row });
                capsule::caption(list, Rect::new(row.x-self.lyric_offset,row.y,self.lyric_width,row.height),line,fonts.lyric_current,text,TextAlign::Start);
                list.push(DrawCommand::PopClip);
            } else { capsule::caption(list, row, line, if i == 1 { fonts.lyric_current } else { fonts.lyric_other }, if i == 1 { text } else { text.with_alpha(0.62) }, TextAlign::Start); }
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

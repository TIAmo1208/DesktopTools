//! 每实例的音乐呈现时间线。时钟和帧调度来自宿主；没有可见动效时不请求下一帧。
use super::*;

/// CSS ease-out 为 cubic-bezier(0,0,.58,1)，以横坐标求参数，不能把时间直接代作 t。
fn ease(now: u64, start: u64, delay: u64, duration: u64) -> f32
{
    let x = (now.saturating_sub(start.saturating_add(delay)) as f64 / duration as f64).min(1.0);
    if x == 0.0 || x == 1.0
    {
        return x as f32;
    }
    let (mut lo, mut hi) = (0.0, 1.0);
    for _ in 0..48
    {
        let t = (lo + hi) * 0.5;
        if 3.0 * (1.0 - t) * t * t * 0.58 + t * t * t < x
        {
            lo = t;
        }
        else
        {
            hi = t;
        }
    }
    let t = (lo + hi) * 0.5;
    (t * t * (3.0 - 2.0 * t)) as f32
}
fn mix(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }
fn shift(r: &mut Rect, x: f32, y: f32)
{
    r.x += x;
    r.y += y;
}

#[derive(Default)]
struct Scroll
{
    text: String,
    size: f32,
    box_width: f32,
    natural: f32,
    start: u64,
    valid: bool,
}
impl Scroll
{
    /// DOM 的 scrollWidth/clientWidth 均为整数；0.6 秒两端停顿，短距离用最短 4 秒周期补足停顿。
    fn draw(&mut self, list: &mut DrawList, key: Option<&str>, mut cmd: DrawCommand, now: u64, measure: &mut impl FnMut(&str, f32) -> Option<f32>) -> bool
    {
        let mut clip = None;
        if let DrawCommand::Caption { rect, text, size, .. } = &mut cmd
            && !text.is_empty()
            && rect.width > 0.0
        {
            if !self.valid || self.text != *text || self.size != *size || self.box_width != rect.width
            {
                let width = measure(text, *size).unwrap_or(0.0);
                let old_distance = self.natural.round() - self.box_width.round();
                if !self.valid || (width.round() - rect.width.round()) != old_distance
                {
                    self.start = now;
                }
                self.text.clone_from(text);
                self.natural = width;
                self.size = *size;
                self.box_width = rect.width;
                self.valid = true;
            }
            let distance = (self.natural.round() - rect.width.round()).max(0.0);
            if distance > 0.0
            {
                let travel = distance * 50.0;
                let cycle = (2.0 * travel + 1200.0).max(4000.0);
                let hold = ((cycle - 2.0 * travel) * 0.5).round();
                let elapsed = (now.saturating_sub(self.start) as f64 % f64::from(cycle)) as f32;
                let offset = if elapsed < hold + travel
                {
                    ((elapsed - hold) / travel).clamp(0.0, 1.0)
                }
                else
                {
                    (1.0 - (elapsed - 2.0 * hold - travel) / travel).clamp(0.0, 1.0)
                };
                clip = Some(*rect);
                rect.x -= distance * offset;
                rect.width = self.natural.ceil();
            }
        }
        else
        {
            self.valid = false;
        }
        if let Some(rect) = clip
        {
            list.push(DrawCommand::PushClip { rect });
        }
        if let Some(key) = key
        {
            list.push_tagged(key, cmd);
        }
        else
        {
            list.push(cmd);
        }
        if clip.is_some()
        {
            list.push(DrawCommand::PopClip);
        }
        clip.is_some()
    }
}

/// 仅保存上一帧必要的几何、歌词和文字测量；不持有媒体快照、封面或频谱历史。
#[derive(Default)]
pub struct MusicMotion
{
    target: Option<MusicLayout>,
    flip: Option<(u64, Rect, Rect)>,
    panel: Option<(u64, f32, f32, f32, LyricsPlacement)>,
    panel_opacity: f32,
    right_padding: f32,
    song: String,
    shown_song: String,
    shown: Vec<(String, Option<String>)>,
    fade: Option<(u64, bool, f32)>,
    song_opacity: f32,
    index: Option<usize>,
    line_change: Option<(u64, Option<usize>)>,
    scroll: [Scroll; 4],
}
impl MusicMotion
{
    fn geometry_at(&mut self, now: u64, layout: &MusicLayout) -> (MusicLayout, f32, bool)
    {
        let mut l = layout.clone();
        let mut active = false;
        let mut capacity = l.lyrics.map_or(0.0, |r| r.height);
        let goal_pad = if l.placement == LyricsPlacement::Right { 168.0 } else { 0.0 };
        if let Some((start, from_h, from_alpha, from_pad, rendered)) = self.panel
        {
            let t = ease(now, start, 0, 180);
            active |= t < 1.0;
            let opening = l.lyrics.is_some();
            let h = mix(from_h, capacity, t);
            self.right_padding = mix(from_pad, goal_pad, t);
            self.panel_opacity = mix(from_alpha, if opening { 1.0 } else { 0.0 }, t);
            if t < 1.0
            {
                let old = music_boxes(l.content, l.font_size, l.spectrum.is_some(), l.show_source, l.kind, rendered, None, None);
                capacity = old.lyrics.map_or(0.0, |r| r.height);
                l = music_boxes(l.content, l.font_size, l.spectrum.is_some(), l.show_source, l.kind, rendered, Some(h), Some(self.right_padding));
                l.pixel_scale = layout.pixel_scale;
            }
            else
            {
                self.panel = None;
            }
        }
        else
        {
            self.right_padding = goal_pad;
            self.panel_opacity = if l.lyrics.is_some() { 1.0 } else { 0.0 };
        }
        if let Some((start, art, body)) = self.flip
        {
            let t = ease(now, start, 0, 180);
            active |= t < 1.0;
            let a = l.artwork;
            l.artwork = Rect::new(mix(l.content.x + art.x, a.x, t), mix(l.content.y + art.y, a.y, t), mix(art.width, a.width, t), mix(art.height, a.height, t));
            let dx = (l.content.x + body.x - l.metadata.x) * (1.0 - t);
            let dy = (l.content.y + body.y - l.metadata.y) * (1.0 - t);
            for r in [&mut l.metadata, &mut l.title, &mut l.artist, &mut l.source, &mut l.actions]
            {
                shift(r, dx, dy);
            }
            for r in &mut l.buttons
            {
                shift(r, dx, dy);
            }
            if let Some(r) = l.spectrum.as_mut()
            {
                shift(r, dx, dy);
            }
            if t >= 1.0
            {
                self.flip = None;
            }
        }
        (l, capacity, active)
    }
    /// 当前几何和命中共享同一份采样。返回值末项指示是否还需唤醒；关闭动效时不测量、不续帧。
    pub fn draw(&mut self, now_ms: u64, animations: bool, song_key: &str, view: &MusicView, layout: &MusicLayout, text: Color, border: Color, mut measure: impl FnMut(&str, f32) -> Option<f32>) -> (DrawList, [Rect; 3], bool)
    {
        if !animations
        {
            *self = Self::default();
            return (draw_music(view, layout, text, border), layout.buttons, false);
        }
        let now = now_ms;
        let first = self.target.is_none();
        if first
        {
            self.song = song_key.to_owned();
            self.song_opacity = 1.0;
            self.index = view.current_lyric;
        }
        let last_place = self.target.as_ref().map_or(LyricsPlacement::None, |l| l.placement);
        // 在控件本地坐标保存起点，拖动整个格子时不得为宿主位置变化制造过渡。
        let old = self
            .target
            .as_ref()
            .and_then(|last| {
                if last.kind == layout.kind && last_place == layout.placement
                {
                    return None;
                }
                // ResizeObserver 在新的视口内，先按旧模式获取当前展示位置，再更换模式。
                let mut before = music_boxes(layout.content, layout.font_size, layout.spectrum.is_some(), layout.show_source, last.kind, last.placement, None, None);
                before.pixel_scale = layout.pixel_scale;
                Some(before)
            })
            .map(|before| self.geometry_at(now, &before).0);
        if let Some(last) = self.target.as_ref()
            && last.kind != layout.kind
            && let Some(from) = old.as_ref()
        {
            self.flip = Some((now, Rect::new(from.artwork.x - layout.content.x, from.artwork.y - layout.content.y, from.artwork.width, from.artwork.height), Rect::new(from.metadata.x - layout.content.x, from.metadata.y - layout.content.y, 0.0, 0.0)));
        }
        if last_place != layout.placement
        {
            let old_box = old.as_ref().and_then(|l| l.lyrics);
            let placement = if layout.placement != LyricsPlacement::None { layout.placement } else { last_place };
            self.panel = Some((now, old_box.map_or(0.0, |r| r.height), self.panel_opacity, self.right_padding, placement));
        }
        let (l, capacity, mut active) = self.geometry_at(now, layout);
        // 切歌先保留旧歌词 120ms 再替换，随后同速淡入。长时间没有新词时不保留旧内容。
        if self.song != song_key
        {
            self.song = song_key.into();
            if let Some((start, enter, from)) = self.fade
            {
                self.song_opacity = mix(from, if enter { 1.0 } else { 0.0 }, ease(now, start, 0, 120));
            }
            self.fade = (!self.shown.is_empty()).then_some((now, self.shown_song == song_key, self.song_opacity));
        }
        if let Some((start, false, _)) = self.fade
            && now.saturating_sub(start) >= 120
        {
            self.fade = Some((start + 120, true, 0.0));
            self.index = view.current_lyric;
            self.line_change = None;
            self.scroll[3] = Scroll::default();
        }
        let fading_out = matches!(self.fade, Some((_, false, _)));
        if !fading_out && self.shown_song != song_key
        {
            self.shown_song = song_key.into();
        }
        if !fading_out && self.shown != view.lyrics
        {
            self.shown.clone_from(&view.lyrics);
        }
        if !fading_out && self.index != view.current_lyric
        {
            self.line_change = Some((now, self.index));
            self.index = view.current_lyric;
            self.scroll[3] = Scroll::default();
        }
        if let Some((start, enter, from)) = self.fade
        {
            let t = ease(now, start, 0, 120);
            self.song_opacity = mix(from, if enter { 1.0 } else { 0.0 }, t);
            if t >= 1.0
            {
                self.fade = None;
            }
            else
            {
                active = true;
            }
        }
        if let Some((start, _)) = self.line_change
            && now.saturating_sub(start) >= 320
        {
            self.line_change = None;
        }
        let rows = l.lyrics.map(|r| paint::rows(r, capacity, &self.shown, self.index, l.kind == MusicLayoutKind::Compact && l.placement == LyricsPlacement::Bottom)).unwrap_or_default();
        let mut rtl = rows.iter().filter(|r| !r.translation);
        let step = match (rtl.next(), rtl.next())
        {
            (Some(a), Some(b)) => (b.rect.y.round() - a.rect.y.round()).abs(),
            _ => 18.0,
        };
        let mut lyric_paint = DrawList::new();
        if let Some(rect) = l.lyrics
        {
            let alpha = self.panel_opacity * self.song_opacity;
            lyric_paint.push(DrawCommand::PushClip { rect });
            lyric_paint.push(DrawCommand::PushOpacity { opacity: alpha });
            let ink = if l.kind == MusicLayoutKind::Compact && view.has_session && view.artwork.as_ref().is_some_and(|i| i.width() > 0 && i.height() > 0)
            {
                Color(0xffffffff)
            }
            else
            {
                text
            };
            for mut row in rows
            {
                let current = Some(row.index) == self.index && !row.translation;
                if let Some((start, previous)) = self.line_change
                    && !row.translation
                {
                    active = true;
                    let played = self.index.is_some_and(|i| row.index < i);
                    let t = ease(now, start, if played { 0 } else { 80 }, if played { 220 } else { 240 });
                    row.rect.y += if self.index > previous { step } else { -step } * (1.0 - t);
                    if current || Some(row.index) == previous
                    {
                        let t = ease(now, start, if current { 80 } else { 0 }, if current { 200 } else { 140 });
                        row.size = mix(if current { 13.0 } else { 14.0 }, row.size, t);
                        row.opacity = mix(if current { 0.62 } else { 1.0 }, row.opacity, t);
                    }
                }
                let cmd = paint::caption(row.rect, row.text, row.size, ink.with_alpha(row.opacity));
                if current
                {
                    active |= self.scroll[3].draw(&mut lyric_paint, None, cmd, now, &mut measure);
                }
                else
                {
                    lyric_paint.push(cmd);
                }
            }
            lyric_paint.push(DrawCommand::PopOpacity);
            lyric_paint.push(DrawCommand::PopClip);
        }
        let list = paint::frame(
            view,
            &l,
            text,
            border,
            |list, key, cmd| {
                let index = match key
                {
                    keys::MUSIC_TITLE => 0,
                    keys::MUSIC_ARTIST => 1,
                    _ => 2,
                };
                active |= self.scroll[index].draw(list, Some(key), cmd, now, &mut measure);
            },
            |list, _, _| list.append(&lyric_paint),
        );
        self.target = Some(layout.clone());
        (list, l.buttons, active)
    }
}

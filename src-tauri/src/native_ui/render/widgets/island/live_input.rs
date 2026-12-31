//! 正式输入仅提交经同一份权威快照校验的业务身份，不保存路径，也不乐观改媒体或消息。
use super::super::island_sources::{IslandAction, MusicProjection};
use super::*;
use card_music::Music;
use cards::Body;
use crate::native_ui::render::typography::TextStyle;
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Seek
{
    session: String,
    baseline: Option<u64>,
    sample: Option<u64>,
    title: String,
    artist: String,
    min: u64,
    max: u64,
    track: Rect,
    pub value: u64,
}
impl Seek
{
    fn of(m: &Music, track: Rect) -> Option<Self>
    {
        let (min, max) = m.range?;
        if !m.view.has_session || m.session.is_empty() || max <= min || track.width <= 0.
        {
            return None;
        }
        Some(Self { session: m.session.clone(), baseline: m.position_ms, sample: m.timeline_sample, title: m.view.title.clone(), artist: m.view.artist.clone(), min, max, track, value: m.position_ms.unwrap_or(min).clamp(min, max) })
    }
    fn matches(&self, m: &Music) -> bool { m.view.has_session && m.session == self.session && m.view.title == self.title && m.view.artist == self.artist && m.range == Some((self.min, self.max)) }
    pub fn update(&mut self, x: f32)
    {
        let f = ((x - self.track.x) / self.track.width).clamp(0., 1.) as f64;
        self.value = self.min.saturating_add((f * (self.max - self.min) as f64).round() as u64).clamp(self.min, self.max);
    }
    fn commit(self, m: &Music) -> Option<RuntimeAction> { self.matches(m).then_some(RuntimeAction::Source(IslandAction::SeekMusic { session_id: self.session, position_ms: self.value })) }
}
impl Music
{
    /// 歌词滚动宽用与绘制完全相同的当前歌词角色字号实测；量测失败交由调用方闭合，不退回旧估算。
    pub(crate) fn projected(p: &MusicProjection, measure: &mut dyn cards::Measure, fonts: &cards::IslandFonts) -> Result<Self>
    {
        let range = if p.can_seek && !p.session_id.is_empty() && p.view.has_session
        {
            p.seek_min_ms.zip(p.seek_max_ms).filter(|(a, b)| b > a).or_else(|| p.duration_ms.filter(|n| *n > 0).map(|n| (0, n)))
        }
        else
        {
            None
        };
        let lyric_width = match p.view.current_lyric.and_then(|i| p.view.lyrics.get(i))
        {
            Some(line) => measure.width(&line.0, &TextStyle::caption(fonts.lyric_current, 400))?.ceil(),
            None => 0.,
        };
        Ok(Self { lyric_width, lyric_offset: 0., view: p.view.clone(), position_ms: p.position_ms, duration_ms: p.duration_ms, session: p.session_id.clone(), timeline_sample: p.timeline_sample, range })
    }
    pub(super) fn transport(&self, i: usize) -> Option<RuntimeAction>
    {
        if self.session.is_empty() || !self.view.button_enabled(i)
        {
            return None;
        }
        let op = match i
        {
            0 => "previous",
            1 if self.view.playback == "playing" => "pause",
            1 => "play",
            2 => "next",
            _ => return None,
        };
        Some(RuntimeAction::Source(IslandAction::MusicTransport { action: op.into(), session_id: self.session.clone() }))
    }
}
#[derive(Clone, Debug)]
pub(super) enum Press
{
    Seek(Seek),
    Collect
    {
        name: String,
        x: f32,
        y: f32,
    },
    Transport
    {
        action: RuntimeAction,
        x: f32,
        y: f32,
    },
}
pub(super) fn hover_command(h: &Hover, hit: Hit) -> Option<RuntimeAction>
{
    match hit
    {
        Hit::Dismiss(i) => h.notice_ids.get(i).cloned().map(RuntimeAction::DismissNotice),
        // 链接条目打开 URI；普通系统通知单击等同于点这条消息本身：启动来源应用（成功后由激活流程移除该条）。
        Hit::OpenNotice(i) if h.notice_links.get(i) == Some(&true) => h.notice_ids.get(i).cloned().map(RuntimeAction::OpenNotice),
        Hit::OpenNotice(i) => h.notice_apps.get(i).copied().flatten().map(RuntimeAction::ActivateApp),
        Hit::TogglePlayback | Hit::Transport(_) =>
        {
            let i = if let Hit::Transport(i) = hit { i } else { 1 };
            if !h.media_controls.get(i).copied().unwrap_or(false) || h.media_session.is_empty()
            {
                return None;
            }
            Some(RuntimeAction::Source(IslandAction::MusicTransport {
                session_id: h.media_session.clone(),
                action: match i
                {
                    0 => "previous",
                    2 => "next",
                    _ if h.input.music.playing => "pause",
                    _ => "play",
                }
                .into(),
            }))
        }
        _ => None,
    }
}
fn hit(rt: &IslandRuntime, x: f32, y: f32) -> Option<Press>
{
    for (c, r) in rt.config.cards.iter().zip(&rt.geometry.cards)
    {
        if !r.contains(x, y)
        {
            continue;
        }
        let b = c.body_box(*r);
        match &c.body
        {
            Body::Collect { items, limit } =>
            {
                for ((item, _), cell) in items.iter().zip(cards::collect_rects(items, if c.folded { *limit } else { 50 }, &c.fonts))
                {
                    if item.available && cell.contains(x - b.x, y - b.y)
                    {
                        return Some(Press::Collect { name: item.name.clone(), x, y });
                    }
                }
            }
            Body::Music(m) =>
            {
                let track = c.music_seek_box(b);
                if !c.folded && track.contains(x, y)
                {
                    let mut s = Seek::of(m, track)?;
                    s.update(x);
                    return Some(Press::Seek(s));
                }
                for (i, button) in c.music_buttons(b).iter().enumerate()
                {
                    if button.contains(x, y)
                    {
                        return m.transport(i).map(|action| Press::Transport { action, x, y });
                    }
                }
            }
            _ =>
            {}
        }
    }
    None
}
fn music(rt: &IslandRuntime) -> Option<&Music>
{
    rt.config.cards.iter().find_map(|c| match &c.body
    {
        Body::Music(m) if !c.folded => Some(m),
        _ => None,
    })
}
fn available(rt: &IslandRuntime, name: &str) -> bool { rt.config.cards.iter().any(|c| matches!(&c.body,Body::Collect{items,..} if items.iter().any(|(it,_)|it.available&&it.name==name))) }
fn release(hwnd: HWND)
{
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture};
    unsafe {
        if GetCapture() == hwnd
        {
            let _ = ReleaseCapture();
        }
    }
}
pub(super) fn input(rt: &mut IslandRuntime, hwnd: HWND, msg: u32, lp: LPARAM) -> bool
{
    if !rt.authoritative || rt.drop_kind != 0
    {
        return false;
    }
    let x = rt.dpi.px_to_dip(lp.0 as i16 as i32);
    let y = rt.dpi.px_to_dip((lp.0 >> 16) as i16 as i32);
    match msg
    {
        WM_LBUTTONDOWN =>
        {
            let Some(start) = hit(rt, x, y)
            else
            {
                return false;
            };
            rt.live_press = Some(start);
            rt.expanded.dirty = true;
            rt.expanded.dwell = Default::default();
            unsafe {
                windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(hwnd);
            }
            true
        }
        WM_MOUSEMOVE | WM_LBUTTONUP =>
        {
            let Some(mut start) = rt.live_press.take()
            else
            {
                return false;
            };
            let up = msg == WM_LBUTTONUP;
            let keep = match &mut start
            {
                Press::Seek(s) =>
                {
                    s.update(x);
                    rt.expanded.dirty = true;
                    if up
                    {
                        commit(rt, s.clone());
                    }
                    !up
                }
                Press::Collect { name, x: sx, y: sy } =>
                {
                    let moved = (x - *sx).hypot(y - *sy) > gestures::SLOP;
                    if moved && !up
                    {
                        if available(rt,name) {
                            rt.actions.push(RuntimeAction::DragCollect(name.clone()));
                        } // 条目已不可用时只交付身份，由运行时重新校验并拒绝拖出。
                        false
                    }
                    else if up
                    {
                        if !moved && matches!(hit(rt,x,y),Some(Press::Collect{name:target,..})if target==*name)
                        {
                            rt.actions.push(RuntimeAction::Source(IslandAction::OpenCollect(name.clone())));
                        }
                        false
                    }
                    else
                    {
                        true
                    }
                }
                Press::Transport { action, x: sx, y: sy } =>
                {
                    let moved = (x - *sx).hypot(y - *sy) > gestures::SLOP;
                    if up && !moved && matches!(hit(rt,x,y),Some(Press::Transport{action:target,..})if target==*action)
                    {
                        rt.actions.push(action.clone());
                    }
                    !moved && !up
                }
            };
            if keep
            {
                rt.live_press = Some(start);
            }
            else
            {
                release(hwnd);
            }
            true
        }
        WM_CANCELMODE | WM_CAPTURECHANGED =>
        {
            if rt.live_press.take().is_some()
            {
                rt.expanded.dirty = true;
                if msg == WM_CANCELMODE
                {
                    release(hwnd);
                }
                true
            }
            else
            {
                false
            }
        }
        _ => false,
    }
}
pub(super) fn draft(rt: &IslandRuntime) -> Option<u64>
{
    rt.key_seek
        .as_ref()
        .or_else(|| match &rt.live_press
        {
            Some(Press::Seek(s)) => Some(s),
            _ => None,
        })
        .or_else(|| rt.pending_seek.as_ref().map(|(s, _)| s))
        .and_then(|s| music(rt).filter(|m| s.matches(m)).map(|_| s.value))
}
/// 新采样即允许交权；没有可变化的系统标记时，位置变化或有界超时也能解除草稿。
pub(super) fn reconcile(rt: &mut IslandRuntime)
{
    let clear = rt.pending_seek.as_ref().is_some_and(|(s, _)| !music(rt).is_some_and(|m| s.matches(m) && m.timeline_sample == s.sample && m.position_ms == s.baseline));
    if clear
    {
        rt.pending_seek = None;
    }
    if rt.key_seek.as_ref().is_some_and(|s| !music(rt).is_some_and(|m| s.matches(m)))
    {
        rt.key_seek = None;
    }
}
pub(super) fn seek_key(rt: &mut IslandRuntime, i: usize, track: Rect, key: u16) -> bool
{
    if !rt.authoritative || !matches!(key,0x25..=0x28|0x21..=0x24)
    {
        return false;
    }
    let Body::Music(m) = &rt.config.cards[i].body
    else
    {
        return false;
    };
    let Some(mut s) = rt.key_seek.take().filter(|s| s.matches(m)).or_else(|| Seek::of(m, track))
    else
    {
        return false;
    };
    s.value = match key
    {
        0x24 => s.min,
        0x23 => s.max,
        0x25 | 0x28 => s.value.saturating_sub(1000).max(s.min),
        0x22 => s.value.saturating_sub(10000).max(s.min),
        0x21 => s.value.saturating_add(10000).min(s.max),
        _ => s.value.saturating_add(1000).min(s.max),
    };
    rt.key_seek = Some(s);
    rt.expanded.dirty = true;
    true
}
fn commit(rt: &mut IslandRuntime, mut s: Seek)
{
    if let Some(m) = music(rt)
    {
        if let Some(a) = s.clone().commit(m)
        {
            s.baseline = m.position_ms;
            s.sample = m.timeline_sample;
            rt.pending_seek = Some((s, unsafe { windows::Win32::System::SystemInformation::GetTickCount64() } + 5000));
            rt.actions.push(a);
        }
    }
}
/// 窗口隐藏、丢焦与 ESC 取消草稿，不触发任何业务动作。
pub(super) fn cancel(rt: &mut IslandRuntime, hwnd: HWND)
{
    rt.key_seek = None;
    if rt.live_press.take().is_some()
    {
        release(hwnd);
    }
    rt.expanded.dirty = rt.geometry.state == IslandState::Expanded;
}
pub(super) fn finish_key(rt: &mut IslandRuntime, key: u16) -> bool
{
    if !matches!(key, 0x21..=0x28)
    {
        return false;
    }
    let Some(s) = rt.key_seek.take()
    else
    {
        return false;
    };
    commit(rt, s);
    rt.expanded.dirty = true;
    true
}
#[cfg(test)]
mod tests
{
    use super::*;
    /// hover 行单击：链接条目打开 URI，普通系统通知按 id 启动来源应用，没有可激活应用的条目保持无动作。
    #[test]
    fn hover_row_click_opens_link_or_activates_source_app()
    {
        let mut h = Hover::new(CapsuleInput::default(), vec![("来源".into(), "正文".into(), "10:00".into())], vec![NoticeGlyph::Bell], String::new(), String::new());
        h.notice_ids = vec!["native:7".into()];
        h.notice_links = vec![false];
        h.notice_apps = vec![Some(7)];
        assert!(matches!(hover_command(&h, Hit::OpenNotice(0)), Some(RuntimeAction::ActivateApp(7))), "系统通知整行可点");
        h.notice_links = vec![true];
        assert!(matches!(hover_command(&h, Hit::OpenNotice(0)), Some(RuntimeAction::OpenNotice(ref key)) if key == "native:7"), "链接条目仍走打开");
        h.notice_links = vec![false];
        h.notice_apps = vec![None];
        assert!(hover_command(&h, Hit::OpenNotice(0)).is_none(), "没有可激活来源时不产生动作");
    }
    #[test]
    fn seek_only_current_authorized_track_clamps_and_rejects_stale_release()
    {
        let mut p = MusicProjection::default();
        p.session_id = "a".into();
        p.view.has_session = true;
        p.duration_ms = Some(10000);
        let rect = Rect::new(10., 0., 200., 16.);
        let fonts = cards::IslandFonts::baseline();
        let mut measure = cards::DirectMeasure;
        assert!(Seek::of(&Music::projected(&p, &mut measure, &fonts).unwrap(), rect).is_none());
        p.can_seek = true;
        p.seek_min_ms = Some(2000);
        p.seek_max_ms = Some(8000);
        let m = Music::projected(&p, &mut measure, &fonts).unwrap();
        let mut s = Seek::of(&m, rect).unwrap();
        s.update(110.);
        assert_eq!(s.value, 5000);
        s.update(1000.);
        assert_eq!(s.value, 8000);
        p.session_id = "b".into();
        assert!(s.clone().commit(&Music::projected(&p, &mut measure, &fonts).unwrap()).is_none());
        assert!(matches!(s.commit(&m),Some(RuntimeAction::Source(IslandAction::SeekMusic{session_id,position_ms:8000}))if session_id=="a"));
    }
}

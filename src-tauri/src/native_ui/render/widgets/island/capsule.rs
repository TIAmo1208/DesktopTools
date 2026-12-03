//! 胶囊局部 DIP 布局与只读绘制。输入使用批一的内容模型，不从展开卡推导内容。
use super::*;
use crate::{
    backend::platform::windows::shell_image::ShellImage,
    native_ui::render::{
        draw::ImageRef,
        island_content::{AnchorKind, CapsuleContent, MainLineSource, WidthRule},
    },
};
use std::sync::Arc;

const PAD: f32 = 8.0;
const DOT: f32 = 28.0;
const GAP: f32 = 12.0;
const ICON: f32 = 20.0;
pub(super) const CLOCK: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><path fill="none" stroke="currentColor" stroke-width="1.75" d="M10 3a7 7 0 1 0 0 14 7 7 0 0 0 0-14Zm0 3.4V10l2.6 1.6"/></svg>"#;

/// 绘制和窗口共用一次测量；固定音乐档位为单个内容单元保留长度。
#[derive(Clone, Debug)]
pub struct Capsule
{
    content: CapsuleContent,
    owner: Option<usize>,
    label: String,
    count: Option<String>,
    size: f32,
    text_extent: f32,
    count_extent: f32,
    pub length: f32,
    /// 逐句交接不参与窗口测量；频谱重复投影时沿用已走过的帧。
    outgoing: Option<(String, u64)>,
    phase: f32,
    natural: f32,
    offset: f32,
    pub(crate) advancing: bool,
    pub(crate) sampled_at: u64,
    pub(crate) timeline: Option<(u64, Option<(u64, u64)>)>,

}
impl Capsule
{
    pub fn new(content: CapsuleContent, vertical: bool, mut measure: impl FnMut(&str, f32) -> Result<f32>) -> Result<Self>
    {
        let owner = match content.main.source
        {
            MainLineSource::Clock if content.anchors.is_empty() => Some(0),
            MainLineSource::Clock => None,
            MainLineSource::Music => content.anchors.iter().position(|a| a.kind == AnchorKind::Music),
            MainLineSource::Messages => content.anchors.iter().position(|a| a.kind == AnchorKind::Messages),
        };
        let label = if owner.is_some()
        {
            content.main.text.split_whitespace().collect::<Vec<_>>().join(" ")
        }
        else
        {
            String::new()
        };
        let count = owner.and_then(|i| content.anchors.get(i)).and_then(|a| a.count).filter(|_| !label.is_empty()).map(|n| if n > 99 { "99+".into() } else { n.to_string() });
        let size = if content.main.source == MainLineSource::Music { 11.0 } else { 13.0 };
        let count_extent = match &count
        {
            Some(s) if !vertical => measure(s, 12.0)?.ceil(),
            Some(_) => 16.0,
            None => 0.0,
        };
        let slots = (content.anchors.len().max(1) + usize::from(content.overflow > 0)) as f32;
        // 额外锚点先占固定档位中的空间；若档位连锚点都容不下，至少保留一字而不重叠。
        let text_extent = if label.is_empty()
        {
            0.0
        }
        else if let (MainLineSource::Music, WidthRule::Fixed(n)) = (&content.main.source, content.width)
        {
            (n - 52.0 - (slots - 1.0) * (DOT + GAP)).max(size)
        }
        else if vertical
        {
            (label.chars().count() as f32 * size).min(224.0)
        }
        else
        {
            measure(&label, size)?.ceil().min(260.0)
        };
        let length = (2.0 * PAD + slots * DOT + (slots - 1.0) * GAP + if text_extent > 0.0 { PAD + text_extent } else { 0.0 } + if count_extent > 0.0 { 4.0 + count_extent } else { 0.0 }).max(if vertical { 52.0 } else { 44.0 });
        let natural = if content.main.source != MainLineSource::Music { text_extent } else if vertical { label.chars().count() as f32 * size } else { measure(&label, size)?.ceil() };
        Ok(Self { content, owner, label, count, size, text_extent, count_extent, length, natural, offset: 0., sampled_at: 0, advancing: false, timeline: None, outgoing: None, phase: 1. })
    }
    pub(super) fn resume(&mut self, old: &Self, now: u64, enabled: bool)
    {
        if self.timeline == old.timeline && self.advancing == old.advancing { self.sampled_at = old.sampled_at; }
        if !enabled || self.content.main.source != MainLineSource::Music || old.content.main.source != MainLineSource::Music { return; }
        if self.label != old.label { self.outgoing = Some((old.label.clone(), now)); self.phase = 0.; }
        else { self.outgoing.clone_from(&old.outgoing); self.phase = old.phase; self.offset = old.offset; }
    }
    /// 同步词按时间轴样本定位；没有同步词时用媒体位置慢速往返，暂停不依赖墙钟。
    pub(super) fn sample(&mut self, now: u64, enabled: bool) -> bool
    {
        let previous = (self.phase, self.offset);
        self.phase = self.outgoing.as_ref().filter(|_| enabled).map_or(1., |(_, start)| (now.saturating_sub(*start) as f32 / 300.).min(1.));
        if self.phase == 1. { self.outgoing = None; }
        let excess = (self.natural - self.text_extent).max(0.);
        self.offset = match self.timeline.filter(|_| enabled && excess > 0.).map(|(pos, span)| (pos.saturating_add(if self.advancing { now.saturating_sub(self.sampled_at) } else { 0 }), span)) {
            Some((pos, Some((start, end)))) if end > start => excess * (pos.saturating_sub(start) as f32 / (end - start) as f32).min(1.),
            Some((_, Some(_))) => excess,
            Some((pos, None)) => { let t = (pos as f32 * 0.02) % (excess * 2.); t.min(2. * excess - t) },
            _ => 0.,
        };
        previous != (self.phase, self.offset)
    }
    /// 沿贴边轴布置锚点；正文紧接它自己的锚点，其余锚点不挤进正文盒。
    pub fn paint(&self, list: &mut DrawList, card: Rect, vertical: bool, text: Color, border: Color, scale: f32)
    {
        let cell = |start: f32, length: f32| {
            if vertical
            {
                Rect::new(card.x + PAD, card.y + start, DOT, length)
            }
            else
            {
                Rect::new(card.x + start, card.y + PAD, length, DOT)
            }
        };
        let mut start = PAD;
        for i in 0..self.content.anchors.len().max(1)
        {
            let r = cell(start, DOT);
            let svg = match self.content.anchors.get(i).map(|a| &a.kind)
            {
                Some(AnchorKind::Music) =>
                {
                    list.push(DrawCommand::FillRoundRect { rect: r, radius: DOT / 2.0, color: border });
                    include_str!("../../../../../../resources/island-music-note.svg")
                }
                Some(AnchorKind::Messages) => include_str!("../../../../../../resources/bell.svg"),
                Some(AnchorKind::Plugin(_)) => include_str!("../../../../../../resources/settings-plugin.svg"),
                None => CLOCK,
            };
            list.push(DrawCommand::Image { rect: Rect::new(r.x + 4.0, r.y + 4.0, ICON, ICON), image: icon(svg, text, scale) });
            start += DOT;
            if self.owner == Some(i) && self.text_extent > 0.0
            {
                start += PAD;
                let r = cell(start, self.text_extent);
                if self.content.main.source == MainLineSource::Music
                {
                    list.push(DrawCommand::PushClip { rect: r });
                    let mut line = |label: &str, dy: f32, opacity: f32, offset: f32| {
                        if opacity <= 0. { return; }
                        list.push(DrawCommand::PushOpacity { opacity });
                        if vertical {
                            for (i, ch) in label.chars().enumerate() {
                                let y = r.y + i as f32 * self.size - offset + dy;
                                if y + self.size > r.y && y < r.bottom() { caption(list, Rect::new(r.x, y, r.width, self.size.min(r.bottom() - y)), ch.to_string(), self.size, text, TextAlign::Center); }
                            }
                        } else {
                            let h = self.size * 1.5;
                            caption(list, Rect::new(r.x - offset, r.y + (r.height - h) / 2. + dy, r.width + offset, h), label.into(), self.size, text, TextAlign::Start);
                        }
                        list.push(DrawCommand::PopOpacity);
                    };
                    if let Some((old, _)) = &self.outgoing { line(old, -self.phase * self.size, 1. - self.phase, 0.); }
                    line(&self.label, (1. - self.phase) * self.size, self.phase, self.offset);
                    list.push(DrawCommand::PopClip);
                }
                else if vertical
                {
                    let limit = (r.height / self.size) as usize;
                    let clipped = self.label.chars().count() > limit;
                    for (j, ch) in self.label.chars().take(limit).enumerate() { caption(list, Rect::new(r.x, r.y + j as f32 * self.size, r.width, self.size), if clipped && j + 1 == limit { '…' } else { ch }.to_string(), self.size, text, TextAlign::Center); }
                }
                else { caption(list, r, self.label.clone(), self.size, text, TextAlign::Start); }
                start += self.text_extent;
                if let Some(s) = &self.count
                {
                    start += 4.0;
                    caption(list, cell(start, self.count_extent), s.clone(), 12.0, text, TextAlign::Center);
                    start += self.count_extent;
                }
            }
            start += GAP;
        }
        if self.content.overflow > 0
        {
            caption(list, cell(start, DOT), format!("+{}", self.content.overflow), 12.0, text, TextAlign::Center);
        }
    }
}
pub(super) fn caption(list: &mut DrawList, rect: Rect, text: String, size: f32, color: Color, align: TextAlign) { list.push(DrawCommand::Caption { rect, text, size, weight: 400, color, align }); }

/// 只解析编译期内置的 SVG；像素为 painter 所需的预乘 BGRA。
pub(super) fn icon(svg: &'static str, color: Color, scale: f32) -> ImageRef
{
    let size = (ICON * scale).round().clamp(1.0, 256.0) as u32;
    thread_local! {static CACHE:std::cell::RefCell<Vec<((&'static str,Color,u32),ImageRef)>>=const{std::cell::RefCell::new(Vec::new())};}
    CACHE.with_borrow_mut(|cache| {
        let key = (svg, color, size);
        if let Some((_, image)) = cache.iter().find(|(k, _)| *k == key)
        {
            return image.clone();
        }
        let xml = svg.replace("currentColor", &format!("#{:06x}", color.0 >> 8));
        let tree = resvg::usvg::Tree::from_data(xml.as_bytes(), &Default::default()).expect("内置浮岛 SVG");
        let mut pixels = resvg::tiny_skia::Pixmap::new(size, size).expect("有界图标尺寸");
        resvg::render(&tree, resvg::tiny_skia::Transform::from_scale(size as f32 / tree.size().width(), size as f32 / tree.size().height()), &mut pixels.as_mut());
        let mut bgra = pixels.take();
        for pixel in bgra.chunks_exact_mut(4)
        {
            pixel.swap(0, 2);
            for ch in pixel
            {
                *ch = ((u16::from(*ch) * (color.0 & 255) as u16 + 127) / 255) as u8;
            }
        }
        let image = ImageRef::new(Arc::new(ShellImage { width: size as i32, height: size as i32, bgra, data_url: String::new() }));
        if cache.len() >= 16
        {
            cache.remove(0);
        }
        cache.push((key, image.clone()));
        image
    })
}

#[cfg(test)]
mod tests
{
    use super::*;
    fn prepare(input: CapsuleInput, vertical: bool) -> Capsule { Capsule::new(island_content::capsule(&input, vertical), vertical, |s, size| Ok(s.chars().count() as f32 * size)).unwrap() }
    fn frame(c: &Capsule, vertical: bool) -> DrawList
    {
        let mut list = DrawList::new();
        c.paint(&mut list, if vertical { Rect::new(0., 0., 44., c.length) } else { Rect::new(0., 0., c.length, 44.) }, vertical, Color(0x123456ff), Color(0x334455ff), 1.5);
        list
    }
    #[test]
    fn notification_text_belongs_to_bell_before_music_plugin_and_fold()
    {
        let input = CapsuleInput { messages: MessageInput { count: 120, text: Some("最新\n消息".into()) }, music: MusicInput { session: true, ..Default::default() }, plugins: vec!["一".into(), "二".into()], ..Default::default() };
        let c = prepare(input, false);
        let list = frame(&c, false);
        let labels: Vec<_> = list.commands().iter().filter_map(|op| if let DrawCommand::Caption { text, rect, .. } = op { Some((text.as_str(), *rect)) } else { None }).collect();
        assert_eq!(labels.iter().map(|l| l.0).collect::<Vec<_>>(), ["最新 消息", "99+", "+1"]);
        let images: Vec<_> = list.commands().iter().filter_map(|op| if let DrawCommand::Image { image, rect } = op { Some((image, *rect)) } else { None }).collect();
        assert_eq!(images.len(), 3);
        assert_eq!(images[0].1, Rect::new(12., 12., 20., 20.));
        assert_eq!(labels[0].1.x, 44.);
        assert!(labels[1].1.right() < images[1].1.x);
        assert_eq!(labels[2].1.right(), c.length - 8.);
        for (img, _) in &images
        {
            assert_eq!(img.width(), 30);
            assert!(img.pixels().chunks_exact(4).any(|p| p[3] > 128));
        }
        assert_ne!(images[0].0.pixels(), images[1].0.pixels());
        assert_ne!(images[1].0.pixels(), images[2].0.pixels());
    }
    #[test]
    fn music_slots_do_not_resize_with_lyrics_and_vertical_clip_is_bounded()
    {
        for (vertical, playing, extent) in [(false, true, 240.), (false, false, 168.), (true, true, 176.), (true, false, 96.)]
        {
            for lyric in ["短".to_owned(), "很长歌词".repeat(30)]
            {
                let c = prepare(CapsuleInput { music: MusicInput { session: true, playing, lyric: Some(lyric), ..Default::default() }, ..Default::default() }, vertical);
                assert_eq!(c.length, extent);
                for op in frame(&c, vertical).commands()
                {
                    if let DrawCommand::Caption { rect, .. } = op
                    {
                        assert!(if vertical { rect.bottom() } else { rect.right() } <= extent - 8.);
                    }
                }
            }
        }
    }
    #[test]
    fn lyric_relay_survives_spectrum_refresh_and_reduced_motion()
    {
        let music = |line: &str| prepare(CapsuleInput { music: MusicInput { playing: true, session: true, lyric: Some(line.into()), ..Default::default() }, ..Default::default() }, false);
        let mut current = music("下一句");
        current.resume(&music("上一句"), 100, true);
        assert!(current.sample(250, true));
        assert_eq!(current.phase, 0.5);
        let mut refreshed = music("下一句");
        refreshed.resume(&current, 250, true);
        assert_eq!(refreshed.phase, 0.5);
        let list = frame(&refreshed, false);
        assert_eq!(list.commands().iter().filter(|cmd| matches!(cmd, DrawCommand::Caption { .. })).count(), 2);
        assert!(refreshed.sample(251, false));
        assert!(refreshed.outgoing.is_none());
    }
    #[test]
    fn long_lyric_moves_between_timeline_samples_and_freezes_on_pause() {
        let mut c = prepare(CapsuleInput { music: MusicInput {session:true,playing:true,lyric:Some("同一行长句".repeat(24)),..Default::default()}, ..Default::default()},false);
        c.timeline=Some((1000,Some((1000,3000)))); c.sampled_at=500; c.advancing=true;
        c.sample(500,true); let start=c.offset; c.sample(550,true); let mid=c.offset;
        c.sample(600,true); assert!(start < mid && mid < c.offset);
        c.advancing=false; c.timeline=Some((1100,Some((1000,3000)))); c.sample(700,true); let frozen=c.offset;
        assert!(!c.sample(1700,true)); assert_eq!(c.offset,frozen); c.sample(1800,false); assert_eq!(c.offset,0.);
    }
    #[test]
    fn empty_and_retained_anchor_have_distinct_clock_behavior()
    {
        let empty = prepare(CapsuleInput { clock: "10:52".into(), ..Default::default() }, false);
        assert_eq!(empty.label, "10:52");
        let retained = prepare(CapsuleInput { clock: "10:52".into(), messages: MessageInput { count: 1, text: None }, ..Default::default() }, false);
        assert_eq!(retained.length, 44.);
        assert!(!frame(&retained, false).commands().iter().any(|op| matches!(op, DrawCommand::Caption { .. })));
    }
}

//! hover 只读投影：锚点全集、当前详情和固定的命中轨道；窗口位置由 island 负责。
use super::{capsule, *};
use island_content::{AnchorKind, MainLineSource};
#[path = "hover_probe.rs"]
mod diagnostic;
pub(super) use diagnostic::probe;
#[cfg(test)]
#[path = "hover_tests.rs"]
mod tests;
const PAD: f32 = 12.;
const BUTTON: f32 = 28.;
const STEP: f32 = 32.;
const MAX: f32 = 392.;
const MUSIC: &str = include_str!("../../../../../../resources/island-music-note.svg");
const BELL: &str = include_str!("../../../../../../resources/bell.svg");
const PLUGIN: &str = include_str!("../../../../../../resources/settings-plugin.svg");

/// 仅诊断 fixture 的可执行动作；不调用真实播放器、不清理用户通知。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Hit
{
    Anchor(usize),
    TogglePlayback,
    Transport(usize),
    Dismiss(usize),
    OpenNotice(usize),
    Disabled,
    Body,
}
#[derive(Clone, Debug)]
pub struct Hover
{
    pub(super) input: CapsuleInput,
    /// 最新在前。每条保留来源、正文与显示时刻，关闭只修改本诊断快照。
    pub(super) notices: Vec<(String, String, String)>,
    artist: String,
    app: String,
    pub(super) anchors: Vec<AnchorKind>,
    /// 插件的组件身份，顺序与输入中的插件摘要一致；摘要本身可能变化或重名。
    pub(crate) plugin_ids: Vec<String>,
    pub(super) selected: Option<usize>,
    pub(super) width: f32,
    pub(crate) media_controls: [bool; 3],
    pub(crate) media_session: String,
    pub(crate) notice_ids: Vec<String>,
    pub(crate) notice_links: Vec<bool>,
    /// 正式态胶囊按自己的期限过滤；hover 使用完整阅读集合定宽。
    pub(crate) capsule_messages: Option<MessageInput>,
    /// hover 锚点行用的消息图形（阅读集合）。
    pub(crate) message_glyph: NoticeGlyph,
    /// 胶囊锚点用的消息图形（收敛集合）；两者集合不同，不能只存一份。
    pub(crate) capsule_glyph: NoticeGlyph,
    pub(crate) font_size: f32,
    pub(super) receiving: Option<bool>,
}
impl Hover
{
    pub(crate) fn new(input: CapsuleInput, notices: Vec<(String, String, String)>, artist: String, app: String) -> Self { Self { input, notices, artist, app, anchors: vec![], plugin_ids: vec![], selected: None, width: 0., media_controls: [false, true, false], media_session: String::new(), notice_ids: vec![], notice_links: vec![], capsule_messages: None, message_glyph: NoticeGlyph::Bell, capsule_glyph: NoticeGlyph::Bell, font_size: 13., receiving: None } }
    /// 删除最长项后重新实测，不保留历史峰值；只切选中项不测宽。
    pub(crate) fn refresh(&mut self, vertical: bool, mut measure: impl FnMut(&str, f32) -> Result<f32>) -> Result<Capsule>
    {
        let previous = self.selected.and_then(|i| self.anchors.get(i)).cloned();
        // 锚点行列出全部锚点（胶囊只截前 3 枚），与胶囊共用同一份插入序。
        let collapsed = self.capsule_messages.as_ref().map(|messages| CapsuleInput { messages: messages.clone(), ..self.input.clone() });
        let content = island_content::capsule(collapsed.as_ref().unwrap_or(&self.input), vertical);
        let present = island_content::present_kinds(&self.input);
        self.anchors = island_content::ordered_anchors(&present, &self.input.order);
        self.selected = previous.and_then(|a| self.anchors.iter().position(|e| *e == a)).or_else(|| (!self.anchors.is_empty()).then_some(0));
        let mut capsule = Capsule::with_font(content, vertical, self.font_size, &mut measure)?;
        let font = self.font_size;
        capsule.artwork = self.input.music.anchor_artwork.clone();
        capsule.notice_glyph = self.capsule_glyph.clone();
        let mut natural = ((self.anchors.len() + usize::from(self.receiving.is_some())).max(1) as f32 * STEP - 4.).min(MAX - 2. * PAD);
        for a in &self.anchors
        {
            let width = match a
            {
                AnchorKind::Music =>
                {
                    let mut w = 0f32;
                    for (s, n) in [(self.input.music.title.as_deref().unwrap_or("音乐"), font), (&self.artist, font - 1.), (&self.app, font - 2.)]
                    {
                        w = w.max(measure(s, n)?);
                    }
                    48. + 8. + w + 8. + 3. * BUTTON
                }
                AnchorKind::Messages =>
                {
                    let mut w = 0f32;
                    for (source, msg, time) in self.notices.iter().take(5)
                    {
                        w = w.max(measure(&format!("{source} · {msg} · {time}"), font)?);
                    }
                    w + 8. + BUTTON
                }
                AnchorKind::Plugin(s) => measure(s, font)?,
            };
            natural = natural.max(width);
        }
        if self.anchors.is_empty()
        {
            natural = natural.max(measure(&self.input.clock, font)?);
        }
        if let Some(accept) = self.receiving
        {
            natural = natural.max(measure(if accept { "松开加入收集箱" } else { "无法接收" }, font)?);
        }
        self.width = (natural.ceil() + 2. * PAD).max(if vertical { 44. } else { capsule.length }).clamp(76., MAX);
        Ok(capsule)
    }
    /// 重建投影时按锚点身份迁移选择，用户选中的项仍存在就不回退到第一枚。
    pub(super) fn preserve_selection(&mut self, previous: &Self)
    {
        if let Some(id) = previous.selected.and_then(|index| previous.anchor_id(index))
        {
            if let Some(index) = (0..self.anchors.len()).find(|&index| self.anchor_id(index) == Some(id))
            {
                self.selected = Some(index);
            }
        }
    }

    /// 内置锚点用固定身份；插件用组件 ID，只有诊断夹具才回退到摘要。
    fn anchor_id(&self, index: usize) -> Option<(&'static str, &str)>
    {
        Some(match self.anchors.get(index)?
        {
            AnchorKind::Music => ("music", ""),
            AnchorKind::Messages => ("messages", ""),
            AnchorKind::Plugin(text) =>
            {
                let first = self.anchors.iter().position(|anchor| matches!(anchor, AnchorKind::Plugin(_)))?;
                ("plugin", self.plugin_ids.get(index - first).map_or(text.as_str(), String::as_str))
            }
        })
    }

    pub(super) fn enter(&mut self)
    {
        let source = island_content::capsule(&self.input, false).main.source;
        if let Some(index) = self.anchors.iter().position(|a| matches!((&source, a), (MainLineSource::Music, AnchorKind::Music) | (MainLineSource::Messages, AnchorKind::Messages)))
        {
            self.selected = Some(index);
        }
    }
    fn columns(&self) -> usize { (((self.width - 2. * PAD + 4.) / STEP).floor() as usize).max(1) }
    fn rows(&self) -> usize { (self.anchors.len() + usize::from(self.receiving.is_some())).max(1).div_ceil(self.columns()) }
    fn detail_y(&self) -> f32 { PAD + self.rows() as f32 * STEP + 4. }
    pub(super) fn height(&self) -> f32
    {
        if self.receiving.is_some()
        {
            return self.detail_y() + 20. + PAD;
        }
        self.detail_y()
            + match self.selected.and_then(|i| self.anchors.get(i))
            {
                Some(AnchorKind::Music) => 48.,
                Some(AnchorKind::Messages) => (self.notices.len().clamp(1, 5) as f32) * BUTTON,
                _ => 20.,
            }
            + PAD
    }
    pub(super) fn anchor_rect(&self, r: Rect, i: usize) -> Rect { Rect::new(r.x + PAD + (i % self.columns()) as f32 * STEP, r.y + PAD + (i / self.columns()) as f32 * STEP, BUTTON, BUTTON) }
    fn control(&self, r: Rect, i: usize, music: bool) -> Rect
    {
        if music
        {
            Rect::new(r.right() - PAD - (3 - i) as f32 * BUTTON, r.y + self.detail_y() + 10., BUTTON, BUTTON)
        }
        else
        {
            Rect::new(r.right() - PAD - BUTTON, r.y + self.detail_y() + i as f32 * BUTTON, BUTTON, BUTTON)
        }
    }
    pub(super) fn hit(&self, r: Rect, x: f32, y: f32) -> Hit
    {
        for i in 0..self.anchors.len()
        {
            if self.anchor_rect(r, i).contains(x, y)
            {
                return Hit::Anchor(i);
            }
        }
        match self.selected.and_then(|i| self.anchors.get(i))
        {
            Some(AnchorKind::Music) =>
            {
                for i in 0..3
                {
                    if self.control(r, i, true).contains(x, y)
                    {
                        return if !self.media_controls[i]
                        {
                            Hit::Disabled
                        }
                        else if i == 1
                        {
                            Hit::TogglePlayback
                        }
                        else
                        {
                            Hit::Transport(i)
                        };
                    }
                }
            }
            Some(AnchorKind::Messages) =>
            {
                for i in 0..self.notices.len().min(5)
                {
                    let close = self.control(r, i, false);
                    if self.notice_links.get(i) == Some(&true) && Rect::new(r.x + PAD, close.y, (close.x - r.x - PAD - 8.).max(0.), BUTTON).contains(x, y)
                    {
                        return Hit::OpenNotice(i);
                    }
                    if close.contains(x, y)
                    {
                        return Hit::Dismiss(i);
                    }
                }
            }
            _ =>
            {}
        }
        Hit::Body
    }
    pub(super) fn act(&mut self, action: Hit) -> bool
    {
        match action
        {
            Hit::TogglePlayback if self.selected.and_then(|i| self.anchors.get(i)) == Some(&AnchorKind::Music) =>
            {
                self.input.music.playing = !self.input.music.playing;
                true
            }
            Hit::Dismiss(i) if self.selected.and_then(|i| self.anchors.get(i)) == Some(&AnchorKind::Messages) && i < self.notices.len().min(5) =>
            {
                self.notices.remove(i);
                self.input.messages.count = self.input.messages.count.saturating_sub(1);
                self.input.messages.text = self.notices.first().map(|n| n.1.clone());
                true
            }
            _ => false,
        }
    }
    pub(super) fn paint(&self, list: &mut DrawList, r: Rect, text: Color, border: Color, scale: f32)
    {
        let image = |l: &mut DrawList, rect: Rect, s: &'static str, color: Color| l.push(DrawCommand::Image { rect, image: capsule::icon(s, color, scale * rect.width / 20.) });
        let inset = |r: Rect, n: f32| Rect::new(r.x + n, r.y + n, r.width - 2. * n, r.height - 2. * n);
        for (i, a) in self.anchors.iter().enumerate()
        {
            let cell = self.anchor_rect(r, i + usize::from(self.receiving.is_some()));
            let selected = self.receiving.is_none() && self.selected == Some(i);
            if selected
            {
                list.push(DrawCommand::FillRoundRect { rect: cell, radius: 14., color: border });
                list.push(DrawCommand::StrokeRoundRect { rect: cell, radius: 14., width: 1., color: text });
            }
            let icon_cell = inset(cell, if selected { 6. } else { 4. });
            match a
            {
                AnchorKind::Music =>
                {
                    match self.input.music.anchor_artwork.as_ref()
                    {
                        // 有封面时锚点圆里放封面（内接正方形，四角落在圆内），没有才回落音符图标。
                        Some(cover) => list.push(DrawCommand::Image { rect: cell, image: cover.clone() }),
                        None => image(list, icon_cell, MUSIC, text),
                    }
                }
                AnchorKind::Messages => match &self.message_glyph
                {
                    NoticeGlyph::Logo(image) =>
                    {
                        let rect = crate::native_ui::render::draw::fit_center((image.width(), image.height()), icon_cell);
                        if rect.width > 0.0
                        {
                            list.push(DrawCommand::Image { rect, image: image.clone() });
                        }
                    }
                    NoticeGlyph::Type(svg) => image(list, icon_cell, *svg, text),
                    NoticeGlyph::Bell => image(list, icon_cell, BELL, text),
                },
                AnchorKind::Plugin(_) => image(list, icon_cell, PLUGIN, text),
            }
        }
        let d = Rect::new(r.x + PAD, r.y + self.detail_y(), r.width - 2. * PAD, self.height() - self.detail_y() - PAD);
        let font = self.font_size;
        let label = |l: &mut DrawList, r: Rect, s: &str, size| capsule::caption(l, r, s.into(), size, text, TextAlign::Start);
        if let Some(accept) = self.receiving
        {
            const RELEASE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><path fill="none" stroke="currentColor" stroke-width="1.75" d="M10 2v10m-4-4 4 4 4-4M3 12v5h14v-5"/></svg>"#;
            image(list, inset(self.anchor_rect(r, 0), 4.), RELEASE, text);
            label(list, d, if accept { "松开加入收集箱" } else { "无法接收" }, font);
            return;
        }
        match self.selected.and_then(|i| self.anchors.get(i))
        {
            Some(AnchorKind::Music) =>
            {
                let art = Rect::new(d.x, d.y, 48., 48.);
                match self.input.music.artwork.as_ref()
                {
                    Some(cover) =>
                    {
                        list.push(DrawCommand::PushClip { rect: art });
                        list.push(DrawCommand::Image { rect: art, image: cover.clone() });
                        list.push(DrawCommand::PopClip);
                    }
                    None =>
                    {
                        list.push(DrawCommand::FillRoundRect { rect: art, radius: 16., color: border });
                        image(list, inset(art, 14.), MUSIC, text);
                    }
                }
                let width = (d.width - 48. - 16. - 3. * BUTTON).max(0.);
                for (i, (s, size)) in [(self.input.music.title.as_deref().unwrap_or("音乐"), font), (&self.artist, font - 1.), (&self.app, font - 2.)].into_iter().enumerate()
                {
                    label(list, Rect::new(d.x + 56., d.y + i as f32 * 16., width, 16.), s, size);
                }
                for (i, s) in [
                    include_str!("../../../../../../resources/music-skip-back.svg"),
                    if self.input.music.playing
                    {
                        include_str!("../../../../../../resources/music-pause.svg")
                    }
                    else
                    {
                        include_str!("../../../../../../resources/music-play.svg")
                    },
                    include_str!("../../../../../../resources/music-skip-forward.svg"),
                ]
                .into_iter()
                .enumerate()
                {
                    image(list, inset(self.control(r, i, true), 6.), s, if self.media_controls[i] { text } else { text.with_alpha(0.48) });
                }
            }
            Some(AnchorKind::Messages) =>
            {
                for (i, (source, msg, time)) in self.notices.iter().take(5).enumerate()
                {
                    let close = self.control(r, i, false);
                    // Caption 自上沿绘制；用单行行高在正文轨内和关闭按钮垂直对齐。
                    let height = (font * (19. / 13.)).round().min(close.height);
                    label(list, Rect::new(d.x, close.y + (close.height - height) / 2., d.width - BUTTON - 8., height), &format!("{source} · {msg} · {time}"), font);
                    image(list, inset(close, 6.), include_str!("../../../../../../resources/editor-x.svg"), text);
                }
            }
            Some(AnchorKind::Plugin(s)) => label(list, d, s, font),
            None =>
            {
                image(list, inset(self.anchor_rect(r, 0), 4.), capsule::CLOCK, text);
                label(list, d, &self.input.clock, font);
            }
        }
    }
}

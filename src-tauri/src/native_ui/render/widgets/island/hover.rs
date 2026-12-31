//! hover 只读投影：锚点全集、当前详情和固定的命中轨道；窗口位置由 island 负责。
use super::{capsule, *};
use crate::native_ui::render::typography::{Role, Typography};
use island_content::{AnchorKind, MainLineSource};
#[path = "hover_probe.rs"]
mod diagnostic;
pub(super) use diagnostic::probe;
#[cfg(test)]
#[path = "hover_tests.rs"]
mod tests;
const PAD: f32 = 12.;
const BUTTON: f32 = 28.;
const ANCHOR_GAP: f32 = 12.;
const STEP: f32 = BUTTON + ANCHOR_GAP;
const ANCHOR_RAIL_MAX: f32 = 336.;
const MAX: f32 = 392.;
// 消息行实测与绘制共用的固定轨道（DIP）：图标墨迹与胶囊锚点、展开消息行同为 26 DIP。
const NOTICE_ICON: f32 = 26.;
const NOTICE_GAP: f32 = 8.;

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
    /// 每一行可激活的来源应用 id（与 notices 同序）：普通系统通知单击直接启动它。
    pub(crate) notice_apps: Vec<Option<u64>>,
    /// 最宽时间标签的实测宽度；跨天不截去日期。
    time_width: f32,
    /// 五条可见正文的实测宽度；指针移动不重新测字。
    notice_widths: [f32; 5],
    scrolling_row: Option<(usize, u64)>, // 当前溢出行及进入时刻。
    text_offset: f32,
    close_feedback: Option<(usize, bool)>, // 行号、是否按下。
    /// 正式态胶囊按自己的期限过滤；hover 使用完整阅读集合定宽。
    pub(crate) capsule_messages: Option<MessageInput>,
    /// 最近一次采样的行内加载档位；关闭动效时保持零。
    pub(super) loading_step: u32,
    /// 胶囊锚点用的消息图形（收敛集合）。
    pub(crate) capsule_glyph: NoticeGlyph,
    /// 每一行消息自己的图形（与 notices 同序）：行内图标列用它。
    pub(crate) notice_glyphs: Vec<NoticeGlyph>,
    pub(crate) font_size: f32,
    pub(super) receiving: Option<bool>,
    /// 空态信号环出现状态与当前帧（画环进度、呼吸不透明度）。
    ring: capsule::RingState,
    ring_frame: capsule::RingFrame,
}
impl Hover
{
    /// 只有可见消息中存在实际墨迹时才为全列预留图标轨。
    fn notice_icon_rail(&self) -> f32
    {
        if self.notice_glyphs.iter().take(self.notices.len().min(5)).any(|glyph| matches!(glyph, NoticeGlyph::Logo(_) | NoticeGlyph::Type(_)))
        {
            NOTICE_ICON + NOTICE_GAP
        }
        else
        {
            0.
        }
    }

    pub(crate) fn has_loading_row(&self) -> bool { self.notice_glyphs.iter().any(super::notice_glyph::is_loading) }

    pub(crate) fn new(input: CapsuleInput, notices: Vec<(String, String, String)>, glyphs: Vec<NoticeGlyph>, artist: String, app: String) -> Self { Self { input, notices, artist, app, anchors: vec![], plugin_ids: vec![], selected: None, width: 0., media_controls: [false, true, false], media_session: String::new(), notice_ids: vec![], notice_links: vec![], notice_apps: vec![], time_width: 0., notice_widths: [0.; 5], scrolling_row: None, text_offset: 0., close_feedback: None, notice_glyphs: glyphs, capsule_messages: None, loading_step: 0, capsule_glyph: NoticeGlyph::Bell, font_size: 13., receiving: None, ring: capsule::RingState::Idle, ring_frame: capsule::RingFrame::default() } }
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
        let font = self.title_size();
        let artist = self.artist_size();
        let meta = self.meta_size();
        capsule.artwork = self.input.music.anchor_artwork.clone();
        capsule.notice_glyph = self.capsule_glyph.clone();
        let mut natural = ((self.anchors.len() + usize::from(self.receiving.is_some())).max(1) as f32 * STEP - ANCHOR_GAP).min(ANCHOR_RAIL_MAX);
        for a in &self.anchors
        {
            let width = match a
            {
                AnchorKind::Music =>
                {
                    let mut w = 0f32;
                    for (s, n) in [(self.input.music.title.as_deref().unwrap_or("音乐"), font), (&self.artist, artist), (&self.app, meta)]
                    {
                        w = w.max(measure(s, n)?);
                    }
                    48. + 8. + w + 8. + 3. * BUTTON
                }
                AnchorKind::Messages =>
                {
                    let mut w = 0f32;
                    self.time_width = 0.;
                    for (i, (source, msg, time)) in self.notices.iter().take(5).enumerate()
                    {
                        self.notice_widths[i] = measure(&format!("{source} · {msg}"), font)?.ceil();
                        w = w.max(self.notice_widths[i]);
                        self.time_width = self.time_width.max(measure(time, meta)?.ceil());
                    }
                    self.notice_icon_rail() + w + self.time_width + 2. * NOTICE_GAP + BUTTON
                }
                AnchorKind::Plugin(s) => measure(s.as_str(), font)?,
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
        // 空态信号环：刷新投影时承接已在跑或已播完的环，不因内容刷新重播。
        if self.anchors.is_empty() && previous.anchors.is_empty() && self.receiving.is_none() && previous.receiving.is_none()
        {
            self.ring = previous.ring;
            self.ring_frame = previous.ring_frame;
        }
        if let Some((i, since)) = previous.scrolling_row
            && self.notice_ids.get(i).is_some()
            && self.notice_ids.get(i) == previous.notice_ids.get(i)
            && self.notices.get(i) == previous.notices.get(i)
        {
            self.scrolling_row = Some((i, since));
            self.text_offset = previous.text_offset;
        }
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
        self.scrolling_row = None;
        self.text_offset = 0.;
        self.close_feedback = None;
        let source = island_content::capsule(&self.input, false).main.source;
        if let Some(index) = self.anchors.iter().position(|a| matches!((&source, a), (MainLineSource::Music, AnchorKind::Music) | (MainLineSource::Messages, AnchorKind::Messages)))
        {
            self.selected = Some(index);
        }
    }
    fn columns(&self) -> usize { ((((self.width - 2. * PAD).min(ANCHOR_RAIL_MAX) + ANCHOR_GAP) / STEP).floor() as usize).max(1) }
    fn rows(&self) -> usize { (self.anchors.len() + usize::from(self.receiving.is_some())).max(1).div_ceil(self.columns()) }
    fn detail_y(&self) -> f32 { PAD + self.rows() as f32 * STEP - ANCHOR_GAP + 8. }
    /// 标准/标题、艺人、副行三个角色只由 `font_size` 经 Typography 派生（13 基线 13/12/11），不再按倍率缩放。
    fn title_size(&self) -> f32 { Typography::new(self.font_size).size(Role::IslandHoverTitle) }
    fn artist_size(&self) -> f32 { Typography::new(self.font_size).size(Role::IslandHoverArtist) }
    fn meta_size(&self) -> f32 { Typography::new(self.font_size).size(Role::IslandHoverMeta) }
    /// 消息正文行盒：13 基线 19、18 标准 24；不算字体的固定 28 DIP 关闭键轨。
    fn message_line(&self) -> f32 { self.title_size() + 6. }
    /// 单行插件/时钟/投放提示详情行盒：13 基线 20、18 标准 25。
    fn text_line(&self) -> f32 { self.title_size() + 7. }
    /// 音乐三行行盒（标题/艺人/来源）各自为角色字号 + 3（13 基线 16/15/14），总和至少保持封面 48。
    fn music_detail_height(&self) -> f32 { (self.title_size() + 3. + self.artist_size() + 3. + self.meta_size() + 3.).max(48.) }
    /// 指定选中锚点时的完整详情高度；不修改当前选中，供切卡前预留侧边 hover 的稳定顶边。
    fn height_for(&self, selected: Option<&AnchorKind>) -> f32
    {
        if self.receiving.is_some()
        {
            return self.detail_y() + self.text_line() + PAD;
        }
        self.detail_y()
            + match selected
            {
                Some(AnchorKind::Music) => self.music_detail_height(),
                Some(AnchorKind::Messages) => (self.notices.len().clamp(1, 5) as f32) * BUTTON,
                _ => self.text_line(),
            }
            + PAD
    }
    pub(super) fn height(&self) -> f32 { self.height_for(self.selected.and_then(|i| self.anchors.get(i))) }
    pub(super) fn hit(&self, r: Rect, x: f32, y: f32) -> Hit { self.hit_with(r, x, y, CompactAnchor::Top) }
    pub(super) fn anchor_rect(&self, r: Rect, i: usize) -> Rect { self.anchor_rect_with(r, i, CompactAnchor::Top) }
    /// 锚点按增长方向排布：Top 从顶向下追加行；Bottom 首行贴底、后续行向上追加，列与文字顺序不变。
    pub(super) fn anchor_rect_with(&self, r: Rect, i: usize, anchor: CompactAnchor) -> Rect
    {
        let column = (i % self.columns()) as f32;
        let row = (i / self.columns()) as f32;
        let y = match anchor
        {
            CompactAnchor::Top => r.y + PAD + row * STEP,
            CompactAnchor::Bottom => r.bottom() - PAD - BUTTON - row * STEP,
        };
        Rect::new(r.x + PAD + column * STEP, y, BUTTON, BUTTON)
    }
    /// 详情块的共同矩形：Top 在锚点行下方，Bottom 在锚点行上方；初始滚动与消息行均按该矩形定位。
    fn detail_rect(&self, r: Rect, anchor: CompactAnchor) -> Rect
    {
        let y = match anchor
        {
            CompactAnchor::Top => r.y + self.detail_y(),
            CompactAnchor::Bottom => r.y + PAD,
        };
        let height = self.height() - self.detail_y() - PAD;
        Rect::new(r.x + PAD, y, r.width - 2. * PAD, height)
    }
    pub(super) fn control_with(&self, r: Rect, i: usize, music: bool, anchor: CompactAnchor) -> Rect
    {
        let detail = self.detail_rect(r, anchor);
        if music
        {
            Rect::new(r.right() - PAD - (3 - i) as f32 * BUTTON, detail.y + 10., BUTTON, BUTTON)
        }
        else
        {
            Rect::new(r.right() - PAD - BUTTON, detail.y + i as f32 * BUTTON, BUTTON, BUTTON)
        }
    }
    fn control(&self, r: Rect, i: usize, music: bool) -> Rect { self.control_with(r, i, music, CompactAnchor::Top) }
    pub(super) fn hit_with(&self, r: Rect, x: f32, y: f32, anchor: CompactAnchor) -> Hit
    {
        for i in 0..self.anchors.len()
        {
            if self.anchor_rect_with(r, i + usize::from(self.receiving.is_some()), anchor).contains(x, y)
            {
                return Hit::Anchor(i);
            }
        }
        // 接收态只画投放提示，不把隐藏的详情控件暴露给鼠标。
        if self.receiving.is_some()
        {
            return Hit::Body;
        }
        match self.selected.and_then(|i| self.anchors.get(i))
        {
            Some(AnchorKind::Music) =>
            {
                for i in 0..3
                {
                    if self.control_with(r, i, true, anchor).contains(x, y)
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
                    let close = self.control_with(r, i, false, anchor);
                    // 链接条目打开 URI；普通系统通知整行可点，直接启动来源应用。
                    let clickable = self.notice_links.get(i) == Some(&true) || self.notice_apps.get(i).copied().flatten().is_some();
                    let detail = self.detail_rect(r, anchor);
                    if clickable && Rect::new(detail.x, close.y, (close.x - detail.x - 8.).max(0.), BUTTON).contains(x, y)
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
    /// 正文与关闭键共用同一行；只移动当前行文字，不改变时间列、窗口尺寸与命中。
    fn notice_body(&self, card: Rect, i: usize) -> Rect { self.notice_body_with(card, i, CompactAnchor::Top) }
    fn notice_body_with(&self, card: Rect, i: usize, anchor: CompactAnchor) -> Rect
    {
        let close = self.control_with(card, i, false, anchor);
        let x = card.x + PAD + self.notice_icon_rail();
        let h = self.message_line().min(close.height);
        Rect::new(x, close.y + (close.height - h) / 2., (close.x - 2. * NOTICE_GAP - self.time_width - x).max(0.), h)
    }

    pub(super) fn sample_pointer(&mut self, card: Rect, pointer: Option<(f32, f32)>, down: Option<Hit>, now: u64, motion: bool) -> bool { self.sample_pointer_with(card, pointer, down, now, motion, CompactAnchor::Top) }
    pub(super) fn sample_pointer_with(&mut self, card: Rect, pointer: Option<(f32, f32)>, down: Option<Hit>, now: u64, motion: bool, anchor: CompactAnchor) -> bool
    {
        let previous = (self.close_feedback, self.scrolling_row.map(|r| r.0), self.text_offset, self.ring_frame);
        // 空态（无锚点且不在接收态）出现时先画一次信号环再呼吸；关闭动效直接静止整环。
        let (ring_changed, ring_frame) = capsule::ring_tick(&mut self.ring, self.anchors.is_empty() && self.receiving.is_none(), motion, now);
        self.ring_frame = ring_frame;
        self.close_feedback = None;
        let row = pointer.and_then(|(x, y)| {
            if self.receiving.is_some() || self.selected.and_then(|i| self.anchors.get(i)) != Some(&AnchorKind::Messages)
            {
                return None;
            }
            for i in 0..self.notices.len().min(5)
            {
                if self.control_with(card, i, false, anchor).contains(x, y)
                {
                    self.close_feedback = Some((i, down == Some(Hit::Dismiss(i))));
                    return None;
                }
                let body = self.notice_body_with(card, i, anchor);
                if motion && body.contains(x, y) && self.notice_widths[i] > body.width
                {
                    return Some((i, self.notice_widths[i] - body.width));
                }
            }
            None
        });
        self.text_offset = if let Some((i, excess)) = row
        {
            let since = self.scrolling_row.filter(|(old, _)| *old == i).map_or(now, |(_, t)| t);
            self.scrolling_row = Some((i, since));
            let t = (now.saturating_sub(since) as f32 * 0.02) % (2. * excess);
            t.min(2. * excess - t).round().min(excess)
        }
        else
        {
            self.scrolling_row = None;
            0.
        };
        ring_changed || previous != (self.close_feedback, self.scrolling_row.map(|r| r.0), self.text_offset, self.ring_frame)
    }

    pub(super) fn paint(&self, list: &mut DrawList, r: Rect, text: Color, border: Color, accent: Color, scale: f32) { self.paint_with(list, r, text, border, accent, scale, CompactAnchor::Top); }
    pub(super) fn paint_with(&self, list: &mut DrawList, r: Rect, text: Color, border: Color, accent: Color, scale: f32, anchor: CompactAnchor)
    {
        let image = |l: &mut DrawList, rect: Rect, s: &'static str, color: Color| l.push(DrawCommand::Image { rect, image: capsule::icon(s, color, scale * rect.width / 20.) });
        let inset = |r: Rect, n: f32| Rect::new(r.x + n, r.y + n, r.width - 2. * n, r.height - 2. * n);
        for (i, a) in self.anchors.iter().enumerate()
        {
            let cell = self.anchor_rect_with(r, i + usize::from(self.receiving.is_some()), anchor);
            let selected = self.receiving.is_none() && self.selected == Some(i);
            if selected
            {
                list.push(DrawCommand::FillRoundRect { rect: cell, radius: 14., color: text.with_alpha(0.12) });
                list.push(DrawCommand::StrokeRoundRect { rect: inset(cell, -1.), radius: 15., width: 2., color: text });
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
                AnchorKind::Messages => image(list, icon_cell, BELL, text),
                AnchorKind::Plugin(_) => image(list, icon_cell, PLUGIN, text),
            }
        }
        let d = self.detail_rect(r, anchor);
        let font = self.title_size();
        let artist = self.artist_size();
        let meta = self.meta_size();
        let label = |l: &mut DrawList, r: Rect, s: &str, size| capsule::caption(l, r, s.into(), size, text, TextAlign::Start);
        if let Some(accept) = self.receiving
        {
            const RELEASE: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><path fill="none" stroke="currentColor" stroke-width="1.75" d="M10 2v10m-4-4 4 4 4-4M3 12v5h14v-5"/></svg>"#;
            image(list, inset(self.anchor_rect_with(r, 0, anchor), 4.), RELEASE, text);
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
                let mut row_y = d.y;
                for (s, size) in [(self.input.music.title.as_deref().unwrap_or("音乐"), font), (self.artist.as_str(), artist), (self.app.as_str(), meta)]
                {
                    let row_h = size + 3.;
                    label(list, Rect::new(d.x + 56., row_y, width, row_h), s, size);
                    row_y += row_h;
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
                    image(list, inset(self.control_with(r, i, true, anchor), 6.), s, if self.media_controls[i] { text } else { text.with_alpha(0.48) });
                }
            }
            Some(AnchorKind::Messages) =>
            {
                for (i, (source, msg, time)) in self.notices.iter().take(5).enumerate()
                {
                    let close = self.control_with(r, i, false, anchor);
                    // 相对同一行中心定位图标、正文与时间，不动媒体封面。
                    let body = self.notice_body_with(r, i, anchor);
                    let icon = Rect::new(d.x, close.y + (close.height - NOTICE_ICON) / 2., NOTICE_ICON, NOTICE_ICON);
                    match self.notice_glyphs.get(i)
                    {
                        Some(NoticeGlyph::Logo(image)) =>
                        {
                            // 与胶囊锚点、展开消息行同一套徽标；徽标按位图与像素边长缓存。
                            let masked = notice_glyph::circular_logo(image, notice_glyph::pixels_at(scale));
                            let rect = crate::native_ui::render::draw::fit_center((masked.width(), masked.height()), icon);
                            if rect.width > 0.0
                            {
                                list.push(DrawCommand::Image { rect, image: masked });
                            }
                        }
                        Some(NoticeGlyph::Type(svg)) if *svg == notice_glyph::LOADING => list.push(DrawCommand::Image { rect: icon, image: capsule::icon_rotated(svg, text, scale * icon.width / 20., self.loading_step as f32 * 10.) }),
                        Some(NoticeGlyph::Type(svg)) => image(list, icon, svg, text),
                        _ =>
                        {}
                    }
                    let time_x = close.x - NOTICE_GAP - self.time_width;
                    let line = format!("{source} · {msg}");
                    if self.scrolling_row.is_some_and(|(row, _)| row == i)
                    {
                        list.push(DrawCommand::PushClip { rect: body });
                        label(list, Rect::new(body.x - self.text_offset, body.y, self.notice_widths[i], body.height), &line, font);
                        list.push(DrawCommand::PopClip);
                    }
                    else
                    {
                        label(list, body, &line, font);
                    }
                    capsule::caption(list, Rect::new(time_x, body.y, self.time_width, body.height), time.clone(), meta, text.with_alpha(0.78), TextAlign::End);
                    if let Some((row, pressed)) = self.close_feedback
                        && row == i
                    {
                        list.push(DrawCommand::FillRoundRect { rect: close, radius: 4., color: text.with_alpha(if pressed { 0.18 } else { 0.12 }) });
                    }
                    image(list, inset(close, 6.), include_str!("../../../../../../resources/editor-x.svg"), text);
                }
            }
            Some(AnchorKind::Plugin(s)) => label(list, d, s.as_str(), font),
            None =>
            {
                // 空态信号环：换掉旧时钟图标，18 DIP 闭环画在 20×20 安全区并带 28×28 柔和光晕，颜色取界面焦点色。
                capsule::signal_ring(list, inset(self.anchor_rect_with(r, 0, anchor), 4.), scale, accent, self.ring_frame);
                label(list, d, &self.input.clock, font);
            }
        }
    }
}

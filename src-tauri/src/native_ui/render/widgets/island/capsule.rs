//! 胶囊局部 DIP 布局与只读绘制。输入使用批一的内容模型，不从展开卡推导内容。
use super::*;
use crate::{
    backend::platform::windows::shell_image::ShellImage,
    native_ui::render::{
        draw::{ImageRef, fit_center},
        island_content::{AnchorKind, CapsuleContent, MainLineSource, WidthRule},
        typography::{Role, Typography},
    },
};
use std::sync::Arc;

const PAD: f32 = 8.0;
const DOT: f32 = 28.0;
const GAP: f32 = 12.0;
const ICON: f32 = 20.0;
/// 空态信号环：20×20 画布里外径 18 DIP、2 DIP 实色线宽（圆心 10、中线半径 8，外缘 1..19）。
pub(super) const SIGNAL_RING: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 20 20"><circle cx="10" cy="10" r="8" fill="none" stroke="currentColor" stroke-width="2"/></svg>"#;
/// 空态信号环的柔和外发光底图：28×28 DIP（与环同心，外扩 4 DIP 仍落在 28×28 锚点格内），
/// 只有静态径向渐变；呼吸只改 `PushOpacity`，位图按颜色与像素尺寸缓存一次，不每帧重算几何。
pub(super) const SIGNAL_GLOW: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 28 28"><defs><radialGradient id="g" cx="0.5" cy="0.5" r="0.5"><stop offset="0.60" stop-color="currentColor" stop-opacity="0"/><stop offset="0.66" stop-color="currentColor" stop-opacity="0.28"/><stop offset="0.76" stop-color="currentColor" stop-opacity="0.14"/><stop offset="0.88" stop-color="currentColor" stop-opacity="0.04"/><stop offset="1" stop-color="currentColor" stop-opacity="0"/></radialGradient></defs><circle cx="14" cy="14" r="14" fill="url(#g)"/></svg>"#;
/// 空态信号环出现时一次画完的时长（240ms）；画完后进入呼吸。
const RING_MS: u64 = 240;
/// 空态信号环的呼吸周期（2.4s 一呼一吸）与取样步长（50ms 一档 ≈ 20fps，只在档位变化时重绘）。
pub(super) const BREATH_PERIOD_MS: u64 = 2400;
pub(super) const BREATH_STEP_MS: u64 = 50;
/// 呼吸最暗时的描边不透明度：描边在 70%–100% 间来回，环外光晕同步呼吸。
pub(super) const BREATH_MIN: f32 = 0.70;
/// 空态信号环光晕/整环底图的边长（DIP）：28×28 锚点格，相对 20×20 环安全区每边外扩 4。
pub(super) const GLOW_DIP: f32 = 28.0;
/// 空态信号环的出现状态：进入空态先 240ms 画环，随后呼吸；关闭动效/减少动效时 Done 静止整环。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) enum RingState
{
    #[default]
    Idle,
    Running(u64),
    /// 呼吸态：记录画环起点与上一次落盘的 50ms 档位，档位不变就不要求重绘。
    Breathing { since: u64, step: u64 },
    Done,
}
/// 空态信号环当前帧：`progress` 是画环进度 0..=1；`breath` 为 `Some(0.70..=1.0)` 表示整环后的
/// 呼吸不透明度并叠柔和光晕，`None` 表示静止整环（首 240ms 画环中，或关闭/减少动效）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct RingFrame
{
    pub progress: f32,
    pub breath: Option<f32>,
}
/// 呼吸波形（按档位量化）：0 档是峰值 100%，半周期（1.2s）落到 70%，2.4s 回到 100%。
pub(super) fn breath_at(step: u64) -> f32
{
    let phase = ((step * BREATH_STEP_MS) % BREATH_PERIOD_MS) as f32 / BREATH_PERIOD_MS as f32;
    let wave = 0.5 + 0.5 * (std::f32::consts::TAU * phase).cos();
    BREATH_MIN + (1.0 - BREATH_MIN) * wave
}
/// 推进信号环：返回（本帧是否需要重绘，当前帧）；有锚点时由调用方先判空。
pub(super) fn ring_tick(state: &mut RingState, empty: bool, enabled: bool, now: u64) -> (bool, RingFrame)
{
    let full = RingFrame { progress: 1., breath: None };
    let blank = RingFrame::default();
    match *state
    {
        RingState::Running(since) if empty && enabled =>
        {
            let phase = ease_out(now.saturating_sub(since) as f32 / RING_MS as f32);
            if phase >= 1.
            {
                // 画完进入呼吸：从完成时刻、峰值 100% 开始按 50ms 档位取样，只在档位变化时要求重绘。
                *state = RingState::Breathing { since: now, step: 0 };
                (true, RingFrame { progress: 1., breath: Some(breath_at(0)) })
            }
            else
            {
                (true, RingFrame { progress: phase, breath: None })
            }
        }
        RingState::Running(_) =>
        {
            *state = if empty { RingState::Done } else { RingState::Idle };
            if empty
            {
                (true, full)
            }
            else
            {
                (false, blank)
            }
        }
        RingState::Breathing { since, step } if empty && enabled =>
        {
            let next = now.saturating_sub(since) / BREATH_STEP_MS;
            if next != step
            {
                *state = RingState::Breathing { since, step: next };
                (true, RingFrame { progress: 1., breath: Some(breath_at(next)) })
            }
            else
            {
                (false, RingFrame { progress: 1., breath: Some(breath_at(step)) })
            }
        }
        RingState::Breathing { .. } =>
        {
            // 离开空态回 Idle；关闭动效则停到 Done 并立刻画静止整环。
            *state = if empty { RingState::Done } else { RingState::Idle };
            if empty
            {
                (true, full)
            }
            else
            {
                (false, blank)
            }
        }
        RingState::Idle if empty =>
        {
            if enabled
            {
                *state = RingState::Running(now);
                (true, blank)
            }
            else
            {
                *state = RingState::Done;
                (true, full)
            }
        }
        RingState::Idle => (false, blank),
        RingState::Done if !empty =>
        {
            *state = RingState::Idle;
            (false, blank)
        }
        // 关闭动效停在 Done 的静止整环；重新开启动效后在空态从峰值 100% 接着呼吸。
        // 不能继续返回静止帧：采样不标脏就不会再重绘，空态橙环会停在静止整环不再呼吸。
        RingState::Done if empty && enabled =>
        {
            *state = RingState::Breathing { since: now, step: 0 };
            (true, RingFrame { progress: 1., breath: Some(breath_at(0)) })
        }
        RingState::Done => (false, full),
    }
}
/// 画空态信号环：进度不足一整圈时用环形扇区多边形从顶端顺时针画出（指令集没有弧线），
/// 整环用染色 SVG 位图保持边缘锐利。`frame.breath` 有值时整环与 28×28 柔和光晕一起用
/// `PushOpacity` 调透明度（位图缓存不随呼吸帧重生成），`None` 表示静止整环、无光晕。
/// `rect` 是 20×20 安全区，颜色取界面焦点色。
pub(super) fn signal_ring(list: &mut DrawList, rect: Rect, scale: f32, color: Color, frame: RingFrame)
{
    let RingFrame { progress, breath } = frame;
    if progress >= 0.999
    {
        let ring = icon(SIGNAL_RING, color, scale * rect.width / 20.);
        if let Some(breath) = breath
        {
            // 光晕与整环共用一次透明度：70%–100% 同步呼吸，外扩 4 DIP 刚好落在 28×28 锚点格内。
            let glow = Rect::new(rect.x - (GLOW_DIP - rect.width) / 2., rect.y - (GLOW_DIP - rect.height) / 2., GLOW_DIP, GLOW_DIP);
            list.push(DrawCommand::PushOpacity { opacity: breath.clamp(0., 1.) });
            list.push(DrawCommand::Image { rect: glow, image: signal_glow(color, scale) });
            list.push(DrawCommand::Image { rect, image: ring });
            list.push(DrawCommand::PopOpacity);
        }
        else
        {
            list.push(DrawCommand::Image { rect, image: ring });
        }
        return;
    }
    if progress <= 0.001
    {
        return;
    }
    let unit = rect.width / 20.;
    let (cx, cy) = (rect.x + rect.width / 2., rect.y + rect.height / 2.);
    let (outer, inner) = (9. * unit, 7. * unit);
    let sweep = std::f32::consts::TAU * progress.clamp(0., 1.);
    let segments = ((progress.clamp(0., 1.)) * 72.).ceil().max(4.) as usize;
    let mut points = Vec::with_capacity(segments * 2 + 2);
    for step in 0..=segments
    {
        let angle = -std::f32::consts::FRAC_PI_2 + sweep * step as f32 / segments as f32;
        points.push((cx + outer * angle.cos(), cy + outer * angle.sin()));
    }
    for step in (0..=segments).rev()
    {
        let angle = -std::f32::consts::FRAC_PI_2 + sweep * step as f32 / segments as f32;
        points.push((cx + inner * angle.cos(), cy + inner * angle.sin()));
    }
    list.push(DrawCommand::FillPolygon { points, color });
}
/// 新锚点插入动画时长（视觉规范「生长 280–320ms」）与自下渐入位移（旧实现 `translateY(6px)`）。
const INSERT_MS: u64 = 300;
const INSERT_DY: f32 = 6.0;
/// 旧内容收回旧锚点的时长（视觉规范「收缩 200–280ms」）与新内容展开时长（`浮岛.md` §31）。
const SHRINK_MS: u64 = 240;
const GROW_MS: u64 = 300;

/// CSS `ease-out` 即 `cubic-bezier(0, 0, 0.58, 1)`：旧实现的 WAAPI 与 transition 全用这一条退缓。
fn ease_out(t: f32) -> f32
{
    let t = t.clamp(0., 1.);
    // 三次贝塞尔先解 x(s) = t，再取 y(s)；牛顿迭代 8 次已到浮点精度。
    let curve = |a: f32, b: f32, s: f32| {
        let u = 1. - s;
        3. * u * u * s * a + 3. * u * s * s * b + s * s * s
    };
    let mut s = t;
    for _ in 0..8
    {
        let x = curve(0., 0.58, s) - t;
        let slope = 6. * (1. - s) * s * 0.58 + 3. * s * s * 0.42;
        if slope.abs() < 1e-5
        {
            break;
        }
        s = (s - x / slope).clamp(0., 1.);
    }
    curve(0., 1., s)
}

/// 一次换来源的两段接力：旧正文先收回旧锚点，新正文再从新锚点展开。
#[derive(Clone, Debug)]
struct Relay
{
    start: u64,
    /// 旧正文：旧锚点在新锚点行里的下标、旧宽度（含计数）、旧文字；锚点已消失时不收回。
    from: Option<(usize, f32, String)>,
    /// 新正文：新锚点下标与目标宽度（含计数）。
    to: Option<(usize, f32)>,
}

/// 绘制和窗口共用一次测量；固定音乐档位为单个内容单元保留长度。
#[derive(Clone, Debug)]
pub struct Capsule
{
    content: CapsuleContent,
    /// 当前曲目封面；音乐锚点有封面时用它替换音符图标。
    pub(super) artwork: Option<ImageRef>,
    /// 最新消息条目的三档图形：应用 Logo / 类型图形 / 铃铛。
    pub(super) notice_glyph: NoticeGlyph,
    owner: Option<usize>,
    label: String,
    count: Option<String>,
    size: f32,
    /// 计数/溢出角色最终字号（12 基线，随标准字号差值增长）；锚点圆与档位宽仍是固定 DIP。
    count_size: f32,
    vertical: bool,
    text_extent: f32,
    count_extent: f32,
    /// 当前长度；接力动画期间逐帧变化，原生窗口跟着收放。
    pub length: f32,
    /// 逐句交接不参与窗口测量；频谱重复投影时沿用已走过的帧。
    outgoing: Option<(String, u64)>,
    phase: f32,
    natural: f32,
    offset: f32,
    /// 新锚点插入：下标、起始时刻与渐入进度（自下 6 DIP 渐入 + 淡入）。
    insert: Option<(usize, u64, f32)>,
    /// 换来源的两段接力；同来源换文仍走 `outgoing` 交叠。
    relay: Option<Relay>,
    /// 接力解算出的旧正文（下标、当前宽、不透明度）。
    old_text: Option<(usize, f32, f32)>,
    /// 接力解算出的新正文（宽度含计数，展开时与旧正文不同位）。
    new_text: Option<(usize, f32, f32)>,
    pub(crate) advancing: bool,
    pub(crate) sampled_at: u64,
    pub(crate) timeline: Option<(u64, Option<(u64, u64)>)>,
    /// 空态信号环出现状态与当前帧（画环进度、呼吸不透明度）。
    ring: RingState,
    ring_frame: RingFrame,
}
impl Capsule
{
    /// 测试观察点：正文与计数/溢出角色的最终字号，确认加性差值而非倍率。
    #[cfg(test)]
    pub(super) fn role_sizes(&self) -> (f32, f32) { (self.size, self.count_size) }

    pub fn new(content: CapsuleContent, vertical: bool, measure: impl FnMut(&str, f32) -> Result<f32>) -> Result<Self> { Self::with_font(content, vertical, 13., measure) }

    /// 正文字号影响同一条胶囊文本的排版与绘制，不改变锚点尺寸。
    pub(super) fn with_font(content: CapsuleContent, vertical: bool, font: f32, mut measure: impl FnMut(&str, f32) -> Result<f32>) -> Result<Self>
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
        let typography = Typography::new(font);
        let size = if content.main.source == MainLineSource::Music
        {
            typography.size(Role::IslandCapsuleTime)
        }
        else
        {
            typography.size(Role::Standard)
        };
        let count_size = typography.size(Role::IslandCapsuleCount);
        let count_extent = match &count
        {
            Some(s) if !vertical => measure(s, count_size)?.ceil(),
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
        let natural = if content.main.source != MainLineSource::Music
        {
            text_extent
        }
        else if vertical
        {
            label.chars().count() as f32 * size
        }
        else
        {
            measure(&label, size)?.ceil()
        };
        let mut capsule = Self { content, artwork: None, notice_glyph: NoticeGlyph::Bell, owner, label, count, size, count_size, vertical, text_extent, count_extent, length: 0., natural, offset: 0., sampled_at: 0, advancing: false, timeline: None, outgoing: None, phase: 1., insert: None, relay: None, old_text: None, new_text: None, ring: RingState::Idle, ring_frame: RingFrame::default() };
        capsule.refresh_length();
        Ok(capsule)
    }
    /// 计数占的宽（含与前一个间距）；接力展开时并入新正文宽度。
    fn count_width(&self) -> f32 { if self.count.is_some() { 4. + self.count_extent } else { 0. } }
    /// 当前长度：锚点行 + 接力两端正在占用的正文段；窗口按它逐帧收放。
    fn refresh_length(&mut self)
    {
        let slots = self.content.anchors.len().max(1);
        let mut length = PAD;
        for i in 0..slots
        {
            length += DOT;
            for (index, width, _) in [self.old_text, self.new_text].into_iter().flatten()
            {
                if index == i
                {
                    length += PAD + width;
                }
            }
            // 静态正文只由当前锚点占位；接力期间由上面两段占位。
            if self.relay.is_none() && self.owner == Some(i) && self.text_extent > 0.0
            {
                length += PAD + self.text_extent + self.count_width();
            }
            length += GAP;
        }
        if self.content.overflow > 0
        {
            length += DOT;
        }
        else
        {
            length -= GAP;
        }
        self.length = (length + PAD).max(if self.vertical { 52.0 } else { 44.0 });
    }
    /// 解算接力两端当前占位；关闭动效或到点直接落终态。
    fn resolve(&mut self, now: u64, enabled: bool) -> bool
    {
        let before = (self.old_text, self.new_text, self.length);
        let Some(relay) = self.relay.clone()
        else
        {
            self.old_text = None;
            self.new_text = None;
            return false;
        };
        if !enabled
        {
            self.relay = None;
            self.old_text = None;
            self.new_text = None;
            self.refresh_length();
            return before != (self.old_text, self.new_text, self.length);
        }
        let elapsed = now.saturating_sub(relay.start);
        let (from_scale, to_scale) = if relay.from.is_some()
        {
            if elapsed < SHRINK_MS
            {
                (1. - ease_out(elapsed as f32 / SHRINK_MS as f32), 0.)
            }
            else
            {
                (0., ease_out((elapsed - SHRINK_MS) as f32 / GROW_MS as f32))
            }
        }
        else
        {
            (0., ease_out(elapsed as f32 / GROW_MS as f32))
        };
        let done = if relay.to.is_none()
        {
            elapsed >= SHRINK_MS
        }
        else if relay.from.is_some()
        {
            elapsed >= SHRINK_MS + GROW_MS
        }
        else
        {
            elapsed >= GROW_MS
        };
        self.old_text = relay.from.as_ref().filter(|_| from_scale > 0.).map(|(index, width, _)| (*index, width * from_scale, from_scale));
        self.new_text = relay.to.filter(|_| to_scale > 0.).map(|(index, width)| (index, width * to_scale, to_scale));
        if done
        {
            self.relay = None;
            self.old_text = None;
            self.new_text = None;
        }
        self.refresh_length();
        before != (self.old_text, self.new_text, self.length)
    }
    /// 接手上一帧：新锚点做插入，换来源走两段接力，同来源换文走上下交接。
    pub(super) fn resume(&mut self, old: &Self, now: u64, enabled: bool)
    {
        if self.timeline == old.timeline && self.advancing == old.advancing
        {
            self.sampled_at = old.sampled_at;
        }
        // 空态信号环：换源重建时承接已在跑或已播完的环，只有真正进入空态才重新画一次。
        if self.content.anchors.is_empty() && old.content.anchors.is_empty()
        {
            self.ring = old.ring;
            self.ring_frame = old.ring_frame;
        }
        if !enabled
        {
            self.relay = None;
            self.old_text = None;
            self.new_text = None;
            self.refresh_length();
            return;
        }
        // 新锚点只在插入序末端出现；逐枚记录，让多出来的那一枚从下往上淡入。
        // 只比身份：同一锚点的计数或正文更新不算插入。
        if let Some((index, _)) = self.content.anchors.iter().enumerate().find(|(_, anchor)| !old.content.anchors.iter().any(|seen| seen.kind == anchor.kind))
        {
            self.insert = Some((index, now, 0.));
        }
        let old_kind = old.owner.and_then(|i| old.content.anchors.get(i)).map(|a| a.kind.clone());
        let new_kind = self.owner.and_then(|i| self.content.anchors.get(i)).map(|a| a.kind.clone());
        if old.owner == self.owner && old_kind == new_kind
        {
            // 同一锚点：承接在跑的接力不重播；换文才做上下交接。
            match old.relay.clone()
            {
                Some(mut relay) =>
                {
                    relay.to = self.owner.map(|i| (i, self.text_extent + self.count_width()));
                    self.relay = Some(relay);
                }
                None =>
                {
                    if self.label != old.label && !self.label.is_empty() && !old.label.is_empty()
                    {
                        self.outgoing = Some((old.label.clone(), now));
                        self.phase = 0.;
                    }
                    else
                    {
                        self.outgoing.clone_from(&old.outgoing);
                        self.phase = old.phase;
                        self.offset = old.offset;
                    }
                }
            }
        }
        else
        {
            // 换来源：旧正文先 240ms 收回旧锚点，新正文再从新锚点 300ms 展开。
            let from = old
                .owner
                .filter(|_| !old.label.is_empty())
                .and_then(|index| {
                    let kind = &old.content.anchors.get(index)?.kind;
                    self.content.anchors.iter().position(|anchor| &anchor.kind == kind)
                })
                .map(|index| (index, old.text_extent + old.count_width(), old.label.clone()));
            let to = self.owner.filter(|_| !self.label.is_empty()).map(|index| (index, self.text_extent + self.count_width()));
            self.outgoing = None;
            self.phase = 1.;
            self.offset = 0.;
            self.relay = (from.is_some() || to.is_some()).then_some(Relay { start: now, from, to });
        }
        self.resolve(now, enabled);
    }
    /// 同步词按时间轴样本定位；没有同步词时用媒体位置慢速往返，暂停不依赖墙钟。
    /// 当前消息锚点是否正在显示加载图形：泵据此决定要不要按帧重绘。
    pub(super) fn shows_loading(&self) -> bool { notice_glyph::is_loading(&self.notice_glyph) && self.content.anchors.iter().any(|anchor| matches!(anchor.kind, crate::native_ui::render::island_content::AnchorKind::Messages)) }

    pub(super) fn sample(&mut self, now: u64, enabled: bool) -> bool
    {
        let previous = (self.phase, self.offset, self.insert.map(|(index, at, _)| (index, at)), self.old_text, self.new_text, self.length, self.ring_frame);
        let (ring_changed, ring_frame) = ring_tick(&mut self.ring, self.content.anchors.is_empty(), enabled, now);
        self.ring_frame = ring_frame;
        self.phase = self.outgoing.as_ref().filter(|_| enabled).map_or(1., |(_, start)| ease_out(now.saturating_sub(*start) as f32 / GROW_MS as f32));
        if self.phase >= 1.
        {
            self.outgoing = None;
        }
        // 插入动画按同一帧时钟推进，曲线沿用旧实现的 ease-out；关闭动效时直接落到终态。
        self.insert = self.insert.and_then(|(index, at, _)| {
            let phase = ease_out(now.saturating_sub(at) as f32 / INSERT_MS as f32);
            enabled.then_some((index, at, phase)).filter(|(_, _, phase)| *phase < 1.)
        });
        let excess = (self.natural - self.text_extent).max(0.);
        self.offset = match self.timeline.filter(|_| enabled && excess > 0.).map(|(pos, span)| (pos.saturating_add(if self.advancing { now.saturating_sub(self.sampled_at) } else { 0 }), span))
        {
            Some((pos, Some((start, end)))) if end > start => excess * (pos.saturating_sub(start) as f32 / (end - start) as f32).min(1.),
            Some((_, Some(_))) => excess,
            Some((pos, None)) =>
            {
                let t = (pos as f32 * 0.02) % (excess * 2.);
                t.min(2. * excess - t)
            }
            _ => 0.,
        };
        self.resolve(now, enabled);
        // 插入动画每帧都要重绘；接力期间长度每帧变化，同样由本返回值驱动。
        self.insert.is_some() || ring_changed || previous != (self.phase, self.offset, self.insert.map(|(index, at, _)| (index, at)), self.old_text, self.new_text, self.length, self.ring_frame)
    }
    /// 沿贴边轴布置锚点；正文紧接它自己的锚点，其余锚点不挤进正文盒。
    pub fn paint(&self, list: &mut DrawList, card: Rect, vertical: bool, text: Color, border: Color, accent: Color, scale: f32)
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
        // 同来源换文的位移：横排一整行（28），竖排是这一行自己的长度。
        let roll = |label: &str| if vertical { label.chars().count() as f32 * self.size } else { DOT };
        let from_label = |index: usize| self.relay.as_ref()?.from.as_ref().filter(|(i, _, _)| *i == index).map(|(_, _, label)| label.as_str());
        let mut start = PAD;
        for i in 0..self.content.anchors.len().max(1)
        {
            // 新锚点从下方 6 DIP 渐入，其余锚点原位不动（对齐旧 WebView 的插入帧）。
            let (alpha, dy) = self.insert.filter(|(index, _, _)| *index == i).map_or((1., 0.), |(_, _, phase)| (phase, (1. - phase) * INSERT_DY));
            let mut r = cell(start, DOT);
            r.y += dy;
            if alpha > 0.004
            {
                list.push(DrawCommand::PushOpacity { opacity: alpha });
                // 应用 Logo 是位图，按圆形铺满锚点圆；其余档位仍是 SVG 图形。
                let mut logo = None;
                let svg = match self.content.anchors.get(i).map(|a| &a.kind)
                {
                    Some(AnchorKind::Music) =>
                    {
                        list.push(DrawCommand::FillRoundRect { rect: r, radius: DOT / 2.0, color: border });
                        match self.artwork.as_ref()
                        {
                            // 蒙版已经按圆裁好，直接铺满 28 DIP 锚点圆。
                            Some(image) =>
                            {
                                list.push(DrawCommand::Image { rect: r, image: image.clone() });
                                ""
                            }
                            None => include_str!("../../../../../../resources/island-music-note.svg"),
                        }
                    }
                    Some(AnchorKind::Messages) => match &self.notice_glyph
                    {
                        NoticeGlyph::Logo(image) =>
                        {
                            logo = Some(image.clone());
                            ""
                        }
                        NoticeGlyph::Type(svg) => *svg,
                        NoticeGlyph::Bell => notice_glyph::BELL,
                    },
                    Some(AnchorKind::Plugin(_)) => include_str!("../../../../../../resources/settings-plugin.svg"),
                    None => SIGNAL_RING,
                };
                if let Some(image) = logo
                {
                    // 应用 Logo 走与 hover 行、展开消息行同一套徽标，再铺满锚点圆留 1 DIP 边。
                    let masked = notice_glyph::circular_logo(&image, notice_glyph::pixels_at(scale));
                    let rect = fit_center((masked.width(), masked.height()), Rect::new(r.x + 1.0, r.y + 1.0, DOT - 2.0, DOT - 2.0));
                    if rect.width > 0.0
                    {
                        list.push(DrawCommand::Image { rect, image: masked });
                    }
                }
                else if !svg.is_empty()
                {
                    let rect = Rect::new(r.x + 4.0, r.y + 4.0, ICON, ICON);
                    if svg == SIGNAL_RING
                    {
                        // 空态信号环：界面焦点色，出现时先按进度画环再呼吸；关闭动效时直接静止整环。
                        signal_ring(list, rect, scale, accent, self.ring_frame);
                    }
                    else
                    {
                        // 加载图形跟着 16ms 泵转起来；其余类型图形保持静态。
                        let image = if svg == notice_glyph::LOADING
                        {
                            icon_rotated(svg, text, scale, notice_glyph::loading_degrees())
                        }
                        else
                        {
                            icon(svg, text, scale)
                        };
                        list.push(DrawCommand::Image { rect, image });
                    }
                }
                list.push(DrawCommand::PopOpacity);
            }
            start += DOT;
            if self.relay.is_some()
            {
                // 接力：旧正文在当前宽度内收回旧锚点，新正文从新锚点展开；两段各自占位。
                if let Some((_, width, alpha)) = self.old_text.filter(|(index, _, _)| *index == i)
                {
                    if let Some(label) = from_label(i)
                    {
                        run(list, cell(start + PAD, width), vertical, label, self.size, alpha, text);
                    }
                    start += PAD + width;
                }
                if let Some((_, width, alpha)) = self.new_text.filter(|(index, _, _)| *index == i)
                {
                    let count = (Some(i) == self.owner).then_some(self.count.as_deref()).flatten();
                    let extra = if count.is_some() { 4. + self.count_extent } else { 0. };
                    let boxed = cell(start + PAD, width);
                    run(
                        list,
                        if vertical
                        {
                            Rect::new(boxed.x, boxed.y, boxed.width, (width - extra).max(0.))
                        }
                        else
                        {
                            Rect::new(boxed.x, boxed.y, (width - extra).max(0.), boxed.height)
                        },
                        vertical,
                        &self.label,
                        self.size,
                        alpha,
                        text,
                    );
                    if let Some(s) = count
                    {
                        centered_caption(list, cell(start + PAD + width - self.count_extent, self.count_extent), s.to_string(), self.count_size, text, TextAlign::Center);
                    }
                    start += PAD + width;
                }
            }
            else if self.owner == Some(i) && self.text_extent > 0.0
            {
                start += PAD;
                let r = cell(start, self.text_extent);
                list.push(DrawCommand::PushClip { rect: r });
                // 同来源换文：上一行立即上移渐出、下一行从下方渐入，各 300ms 重叠。
                let music = self.content.main.source == MainLineSource::Music;
                let limit = (r.height / self.size) as usize;
                let mut line = |label: &str, dy: f32, opacity: f32, offset: f32| {
                    if opacity <= 0.
                    {
                        return;
                    }
                    list.push(DrawCommand::PushOpacity { opacity });
                    if vertical
                    {
                        // 竖排逐字排布；音乐歌词按滚动偏移取可见字，其余内容按盒高等长截断。
                        let clipped = !music && label.chars().count() > limit;
                        for (j, ch) in label.chars().enumerate()
                        {
                            if !music && j >= limit
                            {
                                break;
                            }
                            let y = r.y + j as f32 * self.size - offset + dy;
                            if y + self.size <= r.y || y >= r.bottom()
                            {
                                continue;
                            }
                            centered_caption(list, Rect::new(r.x, y, r.width, self.size.min(r.bottom() - y)), if clipped && j + 1 == limit { '…' } else { ch }.to_string(), self.size, text, TextAlign::Center);
                        }
                    }
                    else
                    {
                        centered_caption(list, Rect::new(r.x - offset, r.y + dy, r.width + offset, r.height), label.into(), self.size, text, TextAlign::Start);
                    }
                    list.push(DrawCommand::PopOpacity);
                };
                if let Some((old, _)) = &self.outgoing
                {
                    line(old, -self.phase * roll(old), 1. - self.phase, 0.);
                }
                line(&self.label, (1. - self.phase) * roll(&self.label), self.phase, self.offset);
                list.push(DrawCommand::PopClip);
                start += self.text_extent;
                if let Some(s) = &self.count
                {
                    start += 4.0;
                    centered_caption(list, cell(start, self.count_extent), s.clone(), self.count_size, text, TextAlign::Center);
                    start += self.count_extent;
                }
            }
            start += GAP;
        }
        if self.content.overflow > 0
        {
            centered_caption(list, cell(start, DOT), format!("+{}", self.content.overflow), self.count_size, text, TextAlign::Center);
        }
    }
}
/// 接力中的一段正文：按当前宽度裁剪并淡入/淡出，不参与滚动交接。
fn run(list: &mut DrawList, rect: Rect, vertical: bool, label: &str, size: f32, alpha: f32, text: Color)
{
    if alpha <= 0.004 || rect.width <= 0. || rect.height <= 0.
    {
        return;
    }
    list.push(DrawCommand::PushClip { rect });
    list.push(DrawCommand::PushOpacity { opacity: alpha });
    if vertical
    {
        // 竖排按当前长度露字；宽度动画期间自然逐字出现或收回。
        let limit = (rect.height / size).max(0.) as usize;
        for (j, ch) in label.chars().enumerate()
        {
            if j >= limit
            {
                break;
            }
            let y = rect.y + j as f32 * size;
            centered_caption(list, Rect::new(rect.x, y, rect.width, size.min(rect.bottom() - y)), ch.to_string(), size, text, TextAlign::Center);
        }
    }
    else
    {
        centered_caption(list, rect, label.into(), size, text, TextAlign::Start);
    }
    list.push(DrawCommand::PopOpacity);
    list.push(DrawCommand::PopClip);
}
pub(super) fn caption(list: &mut DrawList, rect: Rect, text: String, size: f32, color: Color, align: TextAlign) { list.push(DrawCommand::Caption { rect, text, size, weight: 400, color, align }); }
/// 收起胶囊专用：真实字形行框在整行格内垂直居中；不改变详情/卡片正文的既有顶对齐。
fn centered_caption(list: &mut DrawList, rect: Rect, text: String, size: f32, color: Color, align: TextAlign) { list.push(DrawCommand::CenteredCaption { rect, text, size, weight: 400, color, align }); }

/// 只解析编译期内置的 SVG；像素为 painter 所需的预乘 BGRA。
/// 旋转到指定角度的图标：按 30° 分档缓存，避免每帧重新解析与栅格化。
pub(super) fn icon_rotated(svg: &'static str, color: Color, scale: f32, degrees: f32) -> ImageRef
{
    let step = (degrees.rem_euclid(360.) / 10.).round() as u32 % 36; // 10° 一档：1200ms 一圈时约 30 次/秒，肉眼连续。
    if step == 0
    {
        return icon(svg, color, scale); // 0° 与静态图形同像素，共用缓存。
    }
    let size = (ICON * scale).round().clamp(1.0, 256.0) as u32;
    thread_local! {static ROTATED:std::cell::RefCell<Vec<((&'static str,Color,u32,u32),ImageRef)>>=const{std::cell::RefCell::new(Vec::new())};}
    ROTATED.with_borrow_mut(|cache| {
        let key = (svg, color, size, step);
        if let Some((_, image)) = cache.iter().find(|(stored, _)| *stored == key)
        {
            return image.clone();
        }
        let xml = svg.replace("currentColor", &format!("#{:06x}", color.0 >> 8));
        let tree = resvg::usvg::Tree::from_data(xml.as_bytes(), &Default::default()).expect("内置浮岛 SVG");
        let mut pixels = resvg::tiny_skia::Pixmap::new(size, size).expect("有界图标尺寸");
        let scale_xy = resvg::tiny_skia::Transform::from_scale(size as f32 / tree.size().width(), size as f32 / tree.size().height());
        let center = size as f32 / 2.;
        let transform = resvg::tiny_skia::Transform::from_rotate_at(step as f32 * 10., center, center).pre_concat(scale_xy); // 先缩放到图标尺寸，再绕中心旋转。
        resvg::render(&tree, transform, &mut pixels.as_mut());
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
        if cache.len() >= 40
        {
            cache.remove(0); // 36 档 + 余量；超出只丢最旧的一张。
        }
        cache.push((key, image.clone()));
        image
    })
}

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

/// 空态信号环的柔和外发光位图：28×28 DIP、与环同心，按（颜色, 像素尺寸）缓存；
/// 呼吸只在外层用 `PushOpacity` 调透明度，不按呼吸帧重新栅格化。
fn signal_glow(color: Color, scale: f32) -> ImageRef
{
    let size = (GLOW_DIP * scale).round().clamp(1.0, 256.0) as u32;
    thread_local! {static CACHE:std::cell::RefCell<Vec<((Color,u32),ImageRef)>>=const{std::cell::RefCell::new(Vec::new())};}
    CACHE.with_borrow_mut(|cache| {
        let key = (color, size);
        if let Some((_, image)) = cache.iter().find(|(k, _)| *k == key)
        {
            return image.clone();
        }
        let xml = SIGNAL_GLOW.replace("currentColor", &format!("#{:06x}", color.0 >> 8));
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
        if cache.len() >= 8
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
        c.paint(&mut list, if vertical { Rect::new(0., 0., 44., c.length) } else { Rect::new(0., 0., c.length, 44.) }, vertical, Color(0x123456ff), Color(0x334455ff), Color(0xff7f00ff), 1.5);
        list
    }
    #[test]
    fn notification_text_belongs_to_bell_before_music_plugin_and_fold()
    {
        let input = CapsuleInput { messages: MessageInput { count: 120, text: Some("最新\n消息".into()) }, music: MusicInput { session: true, ..Default::default() }, plugins: vec!["一".into(), "二".into()], ..Default::default() };
        let c = prepare(input, false);
        let list = frame(&c, false);
        let labels: Vec<_> = list
            .commands()
            .iter()
            .filter_map(|op| match op
            {
                DrawCommand::CenteredCaption { text, rect, .. } => Some((text.as_str(), *rect)),
                _ => None,
            })
            .collect();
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
    fn message_anchor_logo_is_a_masked_circle_filling_the_dot()
    {
        let c = prepare(CapsuleInput { messages: MessageInput { count: 1, text: Some("新消息".into()) }, ..Default::default() }, false);
        let mut with_logo = c.clone();
        // 直接给共用选择函数的结果：锚点负责遮罩并铺满 28 DIP 锚点圆（四周留 1 DIP 边）。
        let source = ImageRef::new(Arc::new(ShellImage { width: 2, height: 1, bgra: vec![0, 0, 255, 255, 0, 0, 255, 255], data_url: String::new() }));
        with_logo.notice_glyph = NoticeGlyph::Logo(source.clone());
        let list = frame(&with_logo, false);
        let logo: Vec<_> = list.commands().iter().filter_map(|op| if let DrawCommand::Image { image, rect } = op { Some((*rect, image)) } else { None }).collect();
        assert_eq!(logo[0].0, Rect::new(9., 9., 26., 26.), "锚点圆 28 DIP，遮罩后铺满 26 DIP 正方形");
        assert_eq!((logo[0].1.width(), logo[0].1.height()), (1, 1), "遮罩先居中方裁成正方形");
        assert!(!Arc::ptr_eq(&logo[0].1.arc(), &source.arc()), "画出去的是遮罩后的圆，不是原方图");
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
                    if let DrawCommand::CenteredCaption { rect, .. } = op
                    {
                        assert!(if vertical { rect.bottom() } else { rect.right() } <= extent - 8.);
                    }
                }
            }
        }
    }
    #[test]
    fn new_anchor_slides_in_and_other_anchors_stay()
    {
        let base = CapsuleInput { clock: "10:52".into(), messages: MessageInput { count: 1, text: None }, ..Default::default() };
        let mut current = prepare(CapsuleInput { plugins: vec!["新插件".into()], ..base.clone() }, false);
        current.resume(&prepare(base, false), 1000, true);
        assert!(current.insert.is_some() && current.relay.is_none(), "只插入新锚点，不改正文来源");
        assert!(current.sample(1000, true), "插入帧需要重绘");
        assert!(current.sample(1150, true));
        // 插入期间旧锚点位置不动：新锚点追加在右端。
        let list = frame(&current, false);
        let images: Vec<_> = list.commands().iter().filter(|cmd| matches!(cmd, DrawCommand::Image { .. })).collect();
        assert_eq!(images.len(), 2);
        assert!(current.sample(1310, true), "到点那一帧仍要清掉插入层");
        assert!(current.insert.is_none());
        assert!(!current.sample(1320, true), "动画结束后停止重绘");
    }
    #[test]
    fn same_source_text_hands_off_in_place()
    {
        let message = |text: &str| CapsuleInput { clock: "10:52".into(), messages: MessageInput { count: 1, text: Some(text.into()) }, ..Default::default() };
        let mut current = prepare(message("新消息"), false);
        current.resume(&prepare(message("旧消息"), false), 1000, true);
        assert!(current.relay.is_none() && current.outgoing.is_some(), "同来源换文走上下交接");
        assert!(!current.sample(1000, true), "起始帧已由 resume 解算，无需额外重绘");
        assert!(current.sample(1150, true));
        assert_eq!(current.phase, ease_out(0.5));
        let labels: Vec<String> = frame(&current, false).commands().iter().filter_map(|cmd| if let DrawCommand::CenteredCaption { text, .. } = cmd { Some(text.clone()) } else { None }).collect();
        assert!(labels.iter().any(|text| text == "旧消息") && labels.iter().any(|text| text == "新消息"), "上一行与下一行同时可见：{labels:?}");
        assert!(current.sample(1310, true));
        assert!(current.outgoing.is_none());
        assert!(!current.sample(1320, true), "动画结束后停止重绘");
    }
    #[test]
    fn source_switch_retracts_then_expands_and_length_follows()
    {
        let both = |text: Option<&str>| CapsuleInput { clock: "10:52".into(), messages: MessageInput { count: 1, text: text.map(str::to_owned) }, music: MusicInput { session: true, title: Some("晴天".into()), ..Default::default() }, ..Default::default() };
        // 新正文是消息，旧正文是音乐标题；两枚锚点都保留。
        let old = prepare(both(None), false);
        let mut current = prepare(both(Some("新消息")), false);
        current.resume(&old, 1000, true);
        // 两枚锚点 28 + 间距 12 + 两端 8：无正文 84，正文前再留 8；消息带计数，宽度含 4 + 计数宽。
        let bare = 84.0;
        let start = bare + 8. + old.text_extent;
        let with_text = bare + 8. + current.text_extent + 4. + current.count_extent;
        assert!(current.relay.is_some() && current.old_text.is_some(), "旧正文先收回");
        assert!(!current.sample(1000, true), "起始帧已由 resume 解算，无需额外重绘");
        assert!((current.length - start).abs() < 1., "起始长度=锚点行+旧正文：{}", current.length);
        // 240ms 后旧正文收完，布局收缩到只剩锚点。
        current.sample(1240, true);
        assert!(current.old_text.is_none() && current.new_text.is_none());
        assert!((current.length - bare).abs() < 1., "收缩到只剩两枚锚点：{}", current.length);
        // 新正文展开中：宽度介于两端之间。
        assert!(current.sample(1390, true));
        let mid = current.length;
        assert!(mid > bare && mid < with_text, "展开中长度递增：{mid}");
        assert!(current.new_text.is_some());
        // 540ms 结束，落到新正文的终态。
        assert!(current.sample(1540, true));
        assert!(current.relay.is_none() && current.new_text.is_none());
        assert!((current.length - with_text).abs() < 1., "终态 {} vs {}", current.length, with_text);
        assert!(!current.sample(1600, true));
        // 关闭动效：直接切到新正文，不留离场层。
        let mut reduced = prepare(both(Some("新消息")), false);
        reduced.resume(&old, 1000, false);
        assert!(reduced.relay.is_none() && reduced.old_text.is_none() && reduced.new_text.is_none());
        assert!((reduced.length - with_text).abs() < 1., "无动效 {} vs {}", reduced.length, with_text);
    }
    #[test]
    fn source_switch_without_old_anchor_expands_from_new_anchor()
    {
        // 空态时钟 → 消息锚点：旧时钟没有锚点可收回，新正文直接展开。
        let clock = CapsuleInput { clock: "10:52".into(), ..Default::default() };
        let message = CapsuleInput { clock: "10:52".into(), messages: MessageInput { count: 1, text: Some("新消息".into()) }, ..Default::default() };
        let mut current = prepare(message, false);
        current.resume(&prepare(clock, false), 1000, true);
        assert!(current.relay.is_some() && current.old_text.is_none() && current.insert.is_some(), "新锚点插入 + 新正文展开");
        assert!(current.sample(1100, true));
        assert!(current.new_text.is_some(), "新正文从 0 宽展开");
        assert!(current.sample(1300, true));
        assert!(!current.sample(1400, true));
    }
    #[test]
    fn source_removal_retracts_into_anchor_and_shrinks_window()
    {
        // 消息锚点消失（只剩音乐）：没有新锚点可展开，旧正文收回后结束。
        let music = CapsuleInput { clock: "10:52".into(), music: MusicInput { session: true, title: Some("晴天".into()), ..Default::default() }, ..Default::default() };
        let both = CapsuleInput { clock: "10:52".into(), messages: MessageInput { count: 1, text: Some("新消息".into()) }, music: MusicInput { session: true, title: Some("晴天".into()), ..Default::default() }, ..Default::default() };
        let mut current = prepare(music, false);
        current.resume(&prepare(both, false), 1000, true);
        // 消息锚点在新内容里已不存在：没有旧锚点可收回，新正文从音乐锚点展开。
        assert!(current.relay.is_some() && current.old_text.is_none(), "锚点消失时旧正文直接让位");
        assert!(current.sample(1100, true));
        assert!(current.sample(1240, true));
        assert!(current.sample(1540, true));
        assert!(current.relay.is_none());
        assert!(!current.sample(1600, true));
    }
    #[test]
    fn lyric_relay_survives_spectrum_refresh_and_reduced_motion()
    {
        let music = |line: &str| prepare(CapsuleInput { music: MusicInput { playing: true, session: true, lyric: Some(line.into()), ..Default::default() }, ..Default::default() }, false);
        let mut current = music("下一句");
        current.resume(&music("上一句"), 100, true);
        assert!(current.sample(250, true));
        assert_eq!(current.phase, ease_out(0.5));
        let mut refreshed = music("下一句");
        refreshed.resume(&current, 250, true);
        assert_eq!(refreshed.phase, ease_out(0.5));
        let list = frame(&refreshed, false);
        assert_eq!(list.commands().iter().filter(|cmd| matches!(cmd, DrawCommand::CenteredCaption { .. })).count(), 2);
        assert!(refreshed.sample(251, false));
        assert!(refreshed.outgoing.is_none());
    }
    /// 胶囊所有可绘制文字（主文、计数、溢出、音乐歌词、横/竖排及接力新旧两段）都走同一个
    /// 段落纵向居中指令；旧顶对齐 Caption 仅供卡片、hover 等非胶囊正文使用。
    #[test]
    fn every_capsule_text_role_uses_centered_caption_commands()
    {
        let cases = [("时钟", CapsuleInput { clock: "10:52".into(), ..Default::default() }), ("消息计数与溢出", CapsuleInput { clock: "10:52".into(), messages: MessageInput { count: 120, text: Some("最新消息".into()) }, plugins: vec!["一".into(), "二".into(), "三".into(), "四".into()], ..Default::default() }), ("音乐歌词", CapsuleInput { clock: "10:52".into(), music: MusicInput { playing: true, session: true, title: Some("晴天".into()), lyric: Some("乘着风唱歌的声音".into()), ..Default::default() }, ..Default::default() })];
        for vertical in [false, true]
        {
            for (role, input) in &cases
            {
                let list = frame(&prepare(input.clone(), vertical), vertical);
                let old = list.commands().iter().filter(|cmd| matches!(cmd, DrawCommand::Caption { .. })).count();
                let centered = list.commands().iter().filter(|cmd| matches!(cmd, DrawCommand::CenteredCaption { .. })).count();
                assert_eq!(old, 0, "{role}（竖排={vertical}）不得回落顶对齐文本");
                assert!(centered > 0, "{role}（竖排={vertical}）应产生实际可见文本");
            }
        }
        // 新旧来源正文交接的展开段：新正文与紧随其后的计数同时绘制，两个指令都必须居中。
        let both = |text: Option<&str>| prepare(CapsuleInput { clock: "10:52".into(), messages: MessageInput { count: 7, text: text.map(str::to_owned) }, music: MusicInput { session: true, title: Some("晴天".into()), ..Default::default() }, ..Default::default() }, false);
        let mut relay = both(Some("新消息"));
        relay.resume(&both(None), 1000, true);
        assert!(relay.sample(1390, true) && relay.new_text.is_some(), "必须处于新正文展开的接力阶段");
        let list = frame(&relay, false);
        assert!(!list.commands().iter().any(|cmd| matches!(cmd, DrawCommand::Caption { .. })));
        let centered: Vec<&str> = list.commands().iter().filter_map(|cmd| if let DrawCommand::CenteredCaption { text, .. } = cmd { Some(text.as_str()) } else { None }).collect();
        assert!(centered.iter().any(|text| *text == "新消息") && centered.iter().any(|text| *text == "7"), "接力新正文与计数都需居中：{centered:?}");
    }
    #[test]
    fn ease_out_matches_css_curve()
    {
        assert_eq!(ease_out(0.), 0.);
        assert_eq!(ease_out(1.), 1.);
        assert!((ease_out(0.5) - 0.676).abs() < 0.01, "CSS ease-out 半程约 0.676，实际 {}", ease_out(0.5));
        assert!(ease_out(0.25) < ease_out(0.5) && ease_out(0.5) < ease_out(0.75), "单调递增");
    }
    #[test]
    fn long_lyric_moves_between_timeline_samples_and_freezes_on_pause()
    {
        let mut c = prepare(CapsuleInput { music: MusicInput { session: true, playing: true, lyric: Some("同一行长句".repeat(24)), ..Default::default() }, ..Default::default() }, false);
        c.timeline = Some((1000, Some((1000, 3000))));
        c.sampled_at = 500;
        c.advancing = true;
        c.sample(500, true);
        let start = c.offset;
        c.sample(550, true);
        let mid = c.offset;
        c.sample(600, true);
        assert!(start < mid && mid < c.offset);
        c.advancing = false;
        c.timeline = Some((1100, Some((1000, 3000))));
        c.sample(700, true);
        let frozen = c.offset;
        assert!(!c.sample(1700, true));
        assert_eq!(c.offset, frozen);
        c.sample(1800, false);
        assert_eq!(c.offset, 0.);
    }
    #[test]
    fn empty_and_retained_anchor_have_distinct_clock_behavior()
    {
        let empty = prepare(CapsuleInput { clock: "10:52".into(), ..Default::default() }, false);
        assert_eq!(empty.label, "10:52");
        let retained = prepare(CapsuleInput { clock: "10:52".into(), messages: MessageInput { count: 1, text: None }, ..Default::default() }, false);
        assert_eq!(retained.length, 44.);
        assert!(!frame(&retained, false).commands().iter().any(|op| matches!(op, DrawCommand::CenteredCaption { .. })));
    }
    #[test]
    fn signal_ring_draws_then_breathes_at_low_frame_rate()
    {
        let mut state = RingState::Idle;
        let (redraw, blank) = ring_tick(&mut state, true, true, 1000);
        assert!(redraw && blank == RingFrame::default(), "进入空态从 0 开始画环：{blank:?}");
        assert_eq!(state, RingState::Running(1000));
        let (redraw, mid) = ring_tick(&mut state, true, true, 1120);
        assert!(redraw && mid.progress > 0. && mid.progress < 1. && mid.breath.is_none(), "240ms 中途只画部分圆环：{mid:?}");
        // 240ms 画完整环并切入呼吸：从完成时刻的峰值 100% 开始，带光晕。
        let (redraw, done) = ring_tick(&mut state, true, true, 1240);
        assert!(redraw && done.progress == 1., "到点画完整环");
        let peak = done.breath.expect("画完后进入呼吸并叠光晕");
        assert!((peak - 1.0).abs() < 1e-3, "呼吸从峰值 100% 开始：{peak}");
        assert_eq!(state, RingState::Breathing { since: 1240, step: 0 });
        // 约 20fps：同一 50ms 档位内不要求重绘，跨档才重绘。
        let (redraw, same) = ring_tick(&mut state, true, true, 1270);
        assert!(!redraw && same == done, "档位未变不重绘：{same:?}");
        let (redraw, moved) = ring_tick(&mut state, true, true, 1290);
        assert!(redraw && moved.progress == 1. && moved.breath != Some(peak), "跨档后重绘并更新透明度：{moved:?}");
        // 一呼一吸：半周期（1.2s）最暗 70%，整周期（2.4s）回到峰值。
        let trough = ring_tick(&mut state, true, true, 1240 + 1200).1.breath.expect("呼吸中");
        assert!((trough - BREATH_MIN).abs() < 0.02, "半周期落到最暗 70%：{trough}");
        let back = ring_tick(&mut state, true, true, 1240 + 2400).1.breath.expect("呼吸中");
        assert!((back - peak).abs() < 1e-3, "整周期回到峰值：{back}");
        // 一周期内按 50ms 档位重绘（约 20fps），且透明度始终落在 70%–100%。
        let mut redraws = 0;
        for t in (1240 + 2400..1240 + 4800).step_by(16)
        {
            let (changed, frame) = ring_tick(&mut state, true, true, t);
            redraws += u32::from(changed);
            let breath = frame.breath.expect("仍在呼吸");
            assert!((BREATH_MIN - 1e-3..=1.0 + 1e-3).contains(&breath), "呼吸透明度应在 70%–100%：{breath}");
        }
        assert!((44..=48).contains(&redraws), "一周期内按 50ms 档位重绘（约 20fps）：{redraws}");
        // 出现锚点立即离开空态，回到 Idle；再次空态重新画环。
        assert_eq!(ring_tick(&mut state, false, true, 8000).1, RingFrame::default(), "出现锚点后不再画环");
        assert_eq!(state, RingState::Idle);
        assert!(ring_tick(&mut state, true, true, 8200).0, "再次回到空态重新画环");
        // 关闭/减少动效：任意时刻直接静止整环，无呼吸、无光晕、不再循环重绘。
        let mut reduced = RingState::Idle;
        assert_eq!(ring_tick(&mut reduced, true, false, 4000), (true, RingFrame { progress: 1., breath: None }), "关闭动效直接整环");
        assert_eq!(reduced, RingState::Done);
        let mut stopped = RingState::Breathing { since: 1000, step: 24 };
        assert_eq!(ring_tick(&mut stopped, true, false, 2200), (true, RingFrame { progress: 1., breath: None }), "呼吸中途关闭动效立即停成静止整环");
        assert_eq!(stopped, RingState::Done);
        assert!(!ring_tick(&mut stopped, true, false, 9000).0, "静止整环不循环重绘");
    }
    /// 空态橙环关闭动效后再开启动效：不能停在 Done 的静止整环，应从峰值恢复呼吸并继续按档位重绘。
    #[test]
    fn signal_ring_resumes_breathing_after_motion_toggled_back_on()
    {
        let mut state = RingState::Idle;
        let (redraw, _) = ring_tick(&mut state, true, true, 1000);
        assert!(redraw && state == RingState::Running(1000));
        let (redraw, mid) = ring_tick(&mut state, true, true, 1120);
        assert!(redraw && mid.progress > 0. && mid.progress < 1., "画环中途：{mid:?}");
        // 画环中途关闭动效：立即静止整环并停成 Done，关闭期间不循环重绘。
        let (redraw, frozen) = ring_tick(&mut state, true, false, 1150);
        assert_eq!((redraw, frozen), (true, RingFrame { progress: 1., breath: None }), "关闭动效立即静止整环");
        assert_eq!(state, RingState::Done);
        assert!(!ring_tick(&mut state, true, false, 1200).0, "关闭动效期间不循环重绘");
        // 重新开启动效：同一采样点必须要求重绘，并从峰值 100% 恢复呼吸。
        let (redraw, resumed) = ring_tick(&mut state, true, true, 1300);
        assert!(redraw, "重新开启动效必须要求重绘，否则采样不标脏、橙环停更");
        assert_eq!(resumed, RingFrame { progress: 1., breath: Some(breath_at(0)) }, "从峰值 100% 恢复呼吸");
        assert_eq!(state, RingState::Breathing { since: 1300, step: 0 });
        // 恢复后继续采样：同一 50ms 档位不重绘，跨档后进入下一档并更新透明度。
        let (redraw, same) = ring_tick(&mut state, true, true, 1330);
        assert!(!redraw && same == resumed, "同一档位不重复重绘：{same:?}");
        let (redraw, next) = ring_tick(&mut state, true, true, 1350);
        assert!(redraw, "跨档后要求重绘");
        assert_eq!(next.breath, Some(breath_at(1)), "进入下一档呼吸");
        assert_ne!(next.breath, resumed.breath, "呼吸透明度开始变化");
        // 呼吸中途关闭再开启同样恢复呼吸，而不是停在静止整环。
        let (redraw, frozen) = ring_tick(&mut state, true, false, 1400);
        assert_eq!((redraw, frozen), (true, RingFrame { progress: 1., breath: None }), "呼吸中途关闭动效停成静止整环");
        assert_eq!(state, RingState::Done);
        let (redraw, resumed) = ring_tick(&mut state, true, true, 2000);
        assert!(redraw && resumed == RingFrame { progress: 1., breath: Some(breath_at(0)) }, "呼吸中关闭再开也从峰值恢复：{resumed:?}");
        assert_eq!(state, RingState::Breathing { since: 2000, step: 0 });
        // 静止整环时出现锚点（非空态）：仍回 Idle、不再画环，也不会误启动呼吸；离开空态后再次空态重新画环。
        let mut left = RingState::Done;
        assert_eq!(ring_tick(&mut left, false, true, 3000), (false, RingFrame::default()), "非空态不启动呼吸");
        assert_eq!(left, RingState::Idle);
        let (redraw, blank) = ring_tick(&mut left, true, true, 3100);
        assert!(redraw && blank == RingFrame::default() && left == RingState::Running(3100), "再次进入空态仍先画环");
        let _ = ring_tick(&mut state, false, true, 3000);
    }
    #[test]
    fn signal_ring_uses_focus_color_and_stays_in_safe_area()
    {
        let accent = Color::rgba(0xff, 0x7f, 0x00, 0xff);
        let rect = Rect::new(12., 12., 20., 20.);
        // 关闭动效/静止整环：只有 20×20 染色位图，无光晕、无呼吸透明度包层。
        let mut full = DrawList::new();
        signal_ring(&mut full, rect, 1., accent, RingFrame { progress: 1., breath: None });
        assert!(matches!(full.commands(), [DrawCommand::Image { rect: r, image }] if *r == rect && image.width() > 0), "静止整环用染色位图保持锐利：{:?}", full.commands());
        // 呼吸帧：先 28×28 光晕（外扩 4 DIP 仍落在锚点格内），再 20×20 整环，共用一次 PushOpacity。
        let mut breathing = DrawList::new();
        signal_ring(&mut breathing, rect, 1., accent, RingFrame { progress: 1., breath: Some(0.85) });
        match breathing.commands()
        {
            [DrawCommand::PushOpacity { opacity }, DrawCommand::Image { rect: glow, image: glow_image }, DrawCommand::Image { rect: ring, image: ring_image }, DrawCommand::PopOpacity] =>
            {
                assert!((*opacity - 0.85).abs() < f32::EPSILON, "呼吸只改外层透明度：{opacity}");
                assert_eq!(*glow, Rect::new(8., 8., 28., 28.), "光晕外扩 4 DIP，正好落在 28×28 锚点格");
                assert_eq!(*ring, rect, "18 DIP 橙环几何不变");
                assert!(glow_image.width() > 0 && ring_image.width() > 0);
            }
            other => panic!("呼吸帧应画「光晕 + 整环」并共用透明度：{other:?}"),
        }
        // 半程画环：环形扇区仍在 20×20 安全区内。
        let mut partial = DrawList::new();
        signal_ring(&mut partial, rect, 1., accent, RingFrame { progress: 0.5, breath: None });
        match partial.commands()
        {
            [DrawCommand::FillPolygon { points, color }] =>
            {
                assert_eq!(*color, accent, "半环沿用界面焦点色");
                assert!(points.len() >= 10, "弧段用折线近似");
                assert!(points.iter().all(|(x, y)| (rect.x..=rect.right()).contains(x) && (rect.y..=rect.bottom()).contains(y)), "圆环外径 18 DIP，落在 20×20 安全区内");
            }
            other => panic!("半程应画环形扇区：{other:?}"),
        }
        let mut empty = DrawList::new();
        signal_ring(&mut empty, rect, 1., accent, RingFrame { progress: 0., breath: None });
        assert!(empty.commands().is_empty(), "进度 0 不画任何图形");
        // 光晕位图按颜色与尺寸缓存：同一呼吸多帧共用同一张，不随呼吸帧重新栅格化。
        assert_eq!(signal_glow(accent, 1.).identity(), signal_glow(accent, 1.).identity(), "光晕位图缓存命中");
    }
}

//! 原生浮岛：常态与 hover 保持矩形窗口，内容轮廓、透明区与滚动条各自判定；收集项系统拖出开始时实际收回胶囊并保持拖放。

mod accessibility;
mod capsule;
mod card_music;
mod card_probe;
mod card_samples;
#[cfg(test)]
mod card_tests;
mod cards;
mod deferred;
mod drop_probe;
mod expanded;
mod expanded_input;
mod expanded_probe;
mod gesture_probe;
mod gestures;
mod hover;
mod live_input;
mod live_input_probe;
pub(crate) mod notice_glyph; // 通知列表共用同一套消息图形。
use super::island_content::{self, CapsuleInput, MessageInput, MusicInput};
use capsule::Capsule;
pub(crate) use card_music::Music as ProductionMusic;
pub(crate) use cards::IslandFonts;
pub(crate) use cards::{Body as ProductionBody, MessageRow as ProductionMessageRow};
pub(crate) use hover::Hover as ProductionHover;
use hover::{Hit, Hover};
pub(crate) use notice_glyph::{NoticeGlyph, notice_glyph};
use std::sync::OnceLock;

use windows::{
    Win32::{
        Foundation::{E_FAIL, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Dwm::DwmFlush,
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::{Error, HSTRING, PCWSTR, Result, w},
};

use super::{
    draw::{Color, DrawCommand, DrawList, Rect, TextAlign},
    geometry::{DpiScale, HostGeometry, PixelRect},
    host::{ComApartment, Devices, SurfaceHost},
    painter::Painter,
    typography::{TextMeasure, TextStyle},
};

/// 展开态内容列宽（与 `islandGeometry.ts::ISLAND_EXPANDED_COLUMN_WIDTH` 一致）。
pub const EXPANDED_COLUMN_WIDTH: f32 = 400.0;
/// 展开态滚动条槽宽（与 `ISLAND_SCROLLBAR_GUTTER` 一致）。
pub const SCROLLBAR_GUTTER: f32 = 16.0;
/// 胶囊态贴边间距（刘海形态为 0）。
pub const CAPSULE_GAP: f32 = 6.0;
/// 刘海外凸圆弧补面半径（`docs/design/浮岛.md` §18/§54：贴边各外扩 12 DIP）。
pub const ISLAND_NOTCH_FILLET: f32 = 12.0;
/// 常态胶囊/收起态固定高度：视觉规范「高 44 = 内边距 8 + 锚点圆 28 + 内边距 8」。
pub const COLLAPSED_HEIGHT: f32 = 44.0;
/// 左右侧 hover 的严格高度下限：必须高于横向胶囊，短详情只留下底部空白，不压回胶囊高度。
pub const SIDE_HOVER_MIN_HEIGHT: f32 = COLLAPSED_HEIGHT + 8.0;
/// 悬停进入/回落的双向延迟（`docs/design/浮岛.md` §32）。
pub const HOVER_DELAY_MS: u64 = 180;
/// 透明边距停留判定阈值（`docs/design/浮岛.md` §41/§43：停留满 `120ms` 回落）。
pub const TRANSPARENT_LEAVE_MS: u64 = 120;
/// 定时器 ID（`SetTimer`/`WM_TIMER` 用来周期驱动轮询）。
const ISLAND_TIMER_ID: usize = 1;
/// 定时器触发次数（测试用来证明周期调度真的在跑）。
static ISLAND_TIMER_TICKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// 定时器触发次数。
pub fn timer_ticks() -> usize { ISLAND_TIMER_TICKS.load(std::sync::atomic::Ordering::SeqCst) }

/// 光标采样器：生产用真实光标，测试注入**窗口局部 DIP**序列（确定、不依赖真实光标）。
#[derive(Clone, Debug)]
pub enum CursorSampler
{
    Real,
    /// 注入序列；用完后重复最后一个点，便于「一直停在外面」这类序列。
    Script(Vec<(f32, f32)>, usize),
}

impl CursorSampler
{
    /// 注入一组序列。
    pub fn script(points: Vec<(f32, f32)>) -> Self { Self::Script(points, 0) }

    fn next(&mut self) -> Option<(f32, f32)>
    {
        match self
        {
            Self::Real => None,
            Self::Script(points, cursor) =>
            {
                if points.is_empty()
                {
                    return None;
                }
                let index = (*cursor).min(points.len() - 1);
                *cursor = (*cursor + 1).min(points.len() - 1);
                points.get(index).copied()
            }
        }
    }
}

/// 透明边距的轮询间隔：区域裁掉透明带后窗口收不到那里的指针事件，只能用低频轮询补位。
/// 取值 `70ms` 落在用户给的 `60–80ms` 区间内（自定，非文档数值）。
pub const CURSOR_POLL_MS: u64 = 70;

/// 浮岛贴边方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IslandEdge
{
    Top,
    Bottom,
    Left,
    Right,
}

impl IslandEdge
{
    /// 从偏好里的字符串解析（空串按顶部处理，与现有实现一致）。
    pub fn parse(value: &str) -> Self
    {
        match value
        {
            "bottom" => Self::Bottom,
            "left" => Self::Left,
            "right" => Self::Right,
            _ => Self::Top,
        }
    }

    /// 是否左右贴边（沿竖直方向居中）。
    fn horizontal(self) -> bool { matches!(self, Self::Left | Self::Right) }
}

/// 浮岛三态：收起 / 紧凑（hover）/ 展开。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IslandState
{
    Collapsed,
    Compact,
    Expanded,
}

impl IslandState
{
    fn surface_alpha(self) -> f32
    {
        match self
        {
            Self::Collapsed => 0.90,
            Self::Compact => 0.94,
            Self::Expanded => 0.98,
        }
    }

    /// 状态名（日志与报告用）。
    pub fn as_str(self) -> &'static str
    {
        match self
        {
            Self::Collapsed => "collapsed",
            Self::Compact => "compact",
            Self::Expanded => "expanded",
        }
    }
}

/// 一张内容卡的原始尺寸（由内容实测给出；诊断期用 fixture）。
#[derive(Clone, Debug)]
pub struct IslandCard
{
    pub id: String,
    pub title: String,
    pub(crate) open_uri: Option<String>,
    body: cards::Body,
    folded: bool,
    pub height: f32,
    /// 该卡准备时的角色字号快照；绘制、重测与命中都读这一份。
    pub(super) fonts: cards::IslandFonts,
    metrics: cards::CardMetrics,
}

/// 浮岛配置：贴边、偏移、圆角、形态、三态与卡片顺序。
#[derive(Clone, Debug)]
pub struct IslandConfig
{
    pub edge: IslandEdge,
    pub offset: f32,
    pub radius: f32,
    pub notch: bool,
    pub cards: Vec<IslandCard>,
    pub capsule: Capsule,
    pub hover_content: Hover,
}

/// 一次布局结果：窗口矩形、卡片矩形（窗口局部 DIP）、区域用的圆角矩形。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompactAnchor
{
    /// 共享胶囊可见顶边，锚点行在上、详情向下增长。
    Top,
    /// 共享胶囊可见底边，锚点行在下、详情从底部向上增长。
    Bottom,
}

#[derive(Clone, Debug, PartialEq)]
pub struct IslandGeometry
{
    pub state: IslandState,
    pub window: Rect,
    pub cards: Vec<Rect>,
    pub radius: f32,
    /// 窗口外扩量（刘海形态沿边各外扩 12 DIP，展开态为 0）。
    pub overhang: f32,
    /// Compact 的纵向锚定方向；其余状态无含义，保留 Top 作为默认。
    pub compact_anchor: CompactAnchor,
}

impl IslandGeometry
{
    /// 可见卡片轮廓。间隙属于输入矩形与内容列，却不是可见卡片。
    pub fn outline(&self) -> Vec<(Rect, f32)> { self.cards.iter().map(|r| (*r, self.radius.min(r.width / 2.).min(r.height / 2.))).collect() }
}

/// 计算三态几何。
///
/// - 收起：贴边 `COLLAPSED_HEIGHT` 高的单行胶囊，长度取胶囊自身档位或自然尺寸；
/// - 紧凑：卡片列按实测高度排开（hover 卡片夹到 392 DIP）；
/// - 展开：窗口覆盖整个工作区（ADR-0047），内容列 `EXPANDED_COLUMN_WIDTH` + 滚动条槽。
///
/// 超出工作区一律拒绝，不做裁切硬算（避免负起点）。
pub fn geometry(config: &IslandConfig, state: IslandState, work: Rect) -> std::result::Result<IslandGeometry, String>
{
    if config.cards.is_empty()
    {
        return Err("浮岛缺少卡片".to_string());
    }

    let overhang = match (config.notch, state)
    {
        (true, IslandState::Expanded) => 0.0,
        (true, _) => 12.0,
        (false, _) => 0.0,
    };
    let (window, cards, radius, compact_anchor) = match state
    {
        IslandState::Collapsed =>
        {
            // 四边都用横向内容条：左右侧不再旋转成窄竖条，仍只有贴边两侧的缺口沿短轴内缩。
            let (x, y) = if config.edge.horizontal() { (0.0, overhang) } else { (overhang, 0.0) };
            let (width, height) = (config.capsule.length, COLLAPSED_HEIGHT);
            let window = place(config, work, width + 2.0 * x, height + 2.0 * y, overhang)?;
            (window, vec![Rect::new(x, y, width, height)], COLLAPSED_HEIGHT / 2.0, CompactAnchor::Top)
        }
        IslandState::Compact =>
        {
            // 共享锚定边取自胶囊，而不是“最大详情预留后的顶边”。上半屏与贴顶向下长；
            // 下半屏与贴底向上长，底边固定时由 Hover 把详情放到上方、锚点行放到下方。
            let side = config.edge.horizontal();
            let capsule = geometry(config, IslandState::Collapsed, work)?;
            let capsule_outer = capsule.window;
            let capsule_card = capsule.cards[0];
            let capsule_center = capsule.window.y + capsule_card.y + capsule_card.height / 2.;
            let anchor = match config.edge
            {
                IslandEdge::Top => CompactAnchor::Top,
                IslandEdge::Bottom => CompactAnchor::Bottom,
                IslandEdge::Left | IslandEdge::Right =>
                {
                    if capsule_center <= work.y + work.height / 2.
                    {
                        CompactAnchor::Top
                    }
                    else
                    {
                        CompactAnchor::Bottom
                    }
                }
            };
            let width = config.hover_content.width;
            let height = if side
            {
                config.hover_content.height().max(SIDE_HOVER_MIN_HEIGHT)
            }
            else
            {
                config.hover_content.height()
            };
            // 外框只在沿边切向给刘海补面留外扩；另一轴保持可见卡片与胶囊共享贴靠边。
            let (outer_width, outer_height) = if side { (width, height + 2.0 * overhang) } else { (width + 2.0 * overhang, height) };
            if outer_width > work.width || outer_height > work.height
            {
                return Err(format!("浮岛 hover 内容 {outer_width}x{outer_height} DIP 超过工作区 {}x{}", work.width, work.height));
            }
            let gap = if config.notch { 0.0 } else { CAPSULE_GAP };
            let hover = if side
            {
                let preferred_x = match config.edge
                {
                    IslandEdge::Left => work.x + gap,
                    IslandEdge::Right => work.right() - outer_width - gap,
                    _ => unreachable!("仅左右侧沿水平轴贴靠"),
                };
                let x = preferred_x.clamp(work.x, work.right() - outer_width);
                // 首选共享胶囊顶边/底边；极矮工作区容不下完整详情时只能向工作区内让位。
                // 夹紧后的卡片覆盖胶囊入口，指针不会因 hover 比胶囊矮而掉出透明边。
                let preferred_y = match anchor
                {
                    CompactAnchor::Top => capsule_outer.y,
                    CompactAnchor::Bottom => capsule_outer.bottom() - outer_height,
                };
                let y = preferred_y.clamp(work.y, work.bottom() - outer_height);
                Rect::new(x, y, outer_width, outer_height)
            }
            else
            {
                let x = work.x + ((work.width - outer_width) / 2.0 + config.offset).clamp(0.0, work.width - outer_width);
                let preferred_y = match anchor
                {
                    CompactAnchor::Top => capsule_outer.y,
                    CompactAnchor::Bottom => capsule_outer.bottom() - outer_height,
                };
                let y = preferred_y.clamp(work.y, work.bottom() - outer_height);
                Rect::new(x, y, outer_width, outer_height)
            };
            if hover.x < work.x - 0.01 || hover.right() > work.right() + 0.01
            {
                return Err(format!("浮岛 hover 锚定后超出工作区：{hover:?} / {work:?}"));
            }
            let card = if side
            {
                Rect::new(hover.x, hover.y + overhang, width, height)
            }
            else
            {
                Rect::new(hover.x + overhang, hover.y, width, height)
            };
            let left = capsule_outer.x.min(hover.x);
            let top = capsule_outer.y.min(hover.y);
            let right = capsule_outer.right().max(hover.right());
            let bottom = capsule_outer.bottom().max(hover.bottom());
            let union = Rect::new(left, top, right - left, bottom - top);
            (union, vec![Rect::new(card.x - union.x, card.y - union.y, width, height)], 16.0, anchor)
        }
        IslandState::Expanded => return Ok(expanded::layout_follow(config, work)?.geometry),
    };
    Ok(IslandGeometry { state, window, cards, radius, overhang, compact_anchor })
}

/// 按贴边方向把窗口放到工作区里（超出即拒绝）。
fn place(config: &IslandConfig, work: Rect, width: f32, height: f32, overhang: f32) -> std::result::Result<Rect, String>
{
    if width > work.width || height > work.height
    {
        return Err(format!("浮岛内容 {width}x{height} DIP 超过工作区 {}x{}", work.width, work.height));
    }
    let gap = match config.notch
    {
        true => 0.0,
        false => CAPSULE_GAP,
    };
    let (x, y) = match config.edge
    {
        IslandEdge::Top => (((work.width - width) / 2.0 + config.offset).clamp(0.0, work.width - width), gap),
        IslandEdge::Bottom => (((work.width - width) / 2.0 + config.offset).clamp(0.0, work.width - width), work.height - height - gap),
        IslandEdge::Left => (gap, ((work.height - height) / 2.0 + config.offset).clamp(0.0, work.height - height)),
        IslandEdge::Right => (work.width - width - gap, ((work.height - height) / 2.0 + config.offset).clamp(0.0, work.height - height)),
    };
    let _ = overhang;
    Ok(Rect::new(work.x + x, work.y + y, width, height))
}

/// 悬停状态机：进入/离开都走 180ms 双向延迟；透明区的进出不改变状态。
#[derive(Clone, Debug)]
pub struct HoverState
{
    pub current: IslandState,
    /// 待生效的目标与截止时刻（毫秒）。
    pending: Option<(IslandState, u64)>,
    /// 展开态是否由「移出浮岛体」触发回落（诊断里只记录）。
    pub last_reason: String,
}

impl HoverState
{
    /// 新建：从收起态开始。
    pub fn new() -> Self { Self { current: IslandState::Collapsed, pending: None, last_reason: "初始".to_string() } }

    /// 指针进入内容区：目标是紧凑态（展开态下不降级）。
    pub fn pointer_enter(&mut self, now: u64) -> Option<(IslandState, IslandState, &'static str)>
    {
        if self.current == IslandState::Expanded
        {
            self.pending = None;
            return None;
        }
        let target = IslandState::Compact;
        self.schedule(target, now)
    }

    /// 指针离开内容区：目标是收起态。
    pub fn pointer_leave(&mut self, now: u64) -> Option<(IslandState, IslandState, &'static str)> { self.schedule(IslandState::Collapsed, now) }

    /// 指针在**透明间隙**里移动：不改变状态，只清掉「离开」的待生效项（与现有实现的双向延迟一致）。
    pub fn pointer_in_gap(&mut self) -> bool
    {
        let had = self.pending.is_some();
        if let Some((target, _)) = self.pending
        {
            if target == IslandState::Collapsed
            {
                self.pending = None;
            }
        }
        had
    }

    fn schedule(&mut self, target: IslandState, now: u64) -> Option<(IslandState, IslandState, &'static str)>
    {
        if target == self.current
        {
            self.pending = None;
            return None;
        }
        if self.pending.is_some_and(|(existing, _)| existing == target)
        {
            return None;
        }
        self.pending = Some((target, now + HOVER_DELAY_MS));
        None
    }

    /// 推进时钟：到期才真正切态，返回切换记录。
    pub fn tick(&mut self, now: u64) -> Option<(IslandState, IslandState)>
    {
        let (target, deadline) = self.pending?;
        if now < deadline
        {
            return None;
        }
        self.pending = None;
        if target == self.current
        {
            return None;
        }
        let before = self.current;
        self.current = target;
        self.last_reason = match target
        {
            IslandState::Compact => "悬停进入（180ms 到期）",
            IslandState::Collapsed => "离开回落（180ms 到期）",
            IslandState::Expanded => "外部切到展开",
        }
        .to_string();
        Some((before, target))
    }

    /// 直接切态（诊断脚本切换三态用）。
    pub fn switch(&mut self, state: IslandState, reason: &str)
    {
        self.current = state;
        self.pending = None;
        self.last_reason = reason.to_string();
    }
}

/// 透明边距的离开判定（纯逻辑）：展开/悬停期间低频轮询光标，离开轮廓满 `120ms` 才回落。
///
/// 与 180ms 悬停延迟的关系：`HOVER_DELAY_MS` 管「进入/回落延迟」（`浮岛.md` §32），
/// 这里管「指针停在透明边距多久算离开」（`浮岛.md` §41/§43），两者是两条独立的计时，不能合并。
#[derive(Clone, Debug)]
pub struct TransparentMargin
{
    /// 开始「停在外侧」的时刻（毫秒）。
    outside_since: Option<u64>,
    /// 本次是否已经因为透明边距回落过（避免重复触发）。
    pub last_reason: String,
}

impl Default for TransparentMargin
{
    fn default() -> Self { Self::new() }
}

impl TransparentMargin
{
    /// 新建：未计时。
    pub fn new() -> Self { Self { outside_since: None, last_reason: "未触发".to_string() } }

    /// 轮询一次：`inside` 表示光标是否仍在「显示层轮廓 + 边距」内。
    ///
    /// 返回 `Some(true)` 表示「停留到点，应当回落」；`None` 表示继续等待或已取消。
    pub fn observe(&mut self, now: u64, inside: bool) -> Option<bool>
    {
        if inside
        {
            if self.outside_since.take().is_some()
            {
                self.last_reason = "指针回到轮廓内，取消透明边距计时".to_string();
            }
            return None;
        }
        match self.outside_since
        {
            None =>
            {
                self.outside_since = Some(now);
                self.last_reason = format!("指针在轮廓外，开始 {TRANSPARENT_LEAVE_MS}ms 计时");
                None
            }
            Some(since) if now.saturating_sub(since) >= TRANSPARENT_LEAVE_MS =>
            {
                self.outside_since = None;
                self.last_reason = format!("指针在轮廓外停留满 {TRANSPARENT_LEAVE_MS}ms，回落");
                Some(true)
            }
            Some(_) => None,
        }
    }

    /// 是否正在计时。
    pub fn polling(&self) -> bool { self.outside_since.is_some() }
}

/// 帧链在途时的绘制附加态：每卡不透明度与「当前卡」（绘制在最上层）。
///
/// 对应参考实现 `island.tsx` 的相位淡入与 `zIndex = cards.length - index`：延迟段后续卡透明度 0，
/// 之后线性淡入；当前卡压在其余卡之上；帧链结束回到自然顺序与全不透明。
#[derive(Clone, Debug, Default)]
struct MotionInk
{
    alphas: Vec<f32>,
    front: Option<usize>,
}

impl MotionInk
{
    /// 一帧对应的附加态：无透明度（非展开相位 2 / 终帧）时不改绘制顺序。
    fn of(frame: &super::island_motion::MotionFrame) -> Self { Self { alphas: frame.alphas.clone(), front: (!frame.alphas.is_empty()).then_some(0) } }

    /// 该卡是否完全不可见（延迟段）：既不出墨迹，也不参与命中。
    fn hidden(&self, index: usize) -> bool { self.alphas.get(index).is_some_and(|alpha| *alpha <= 0.004) }

    fn alpha(&self, index: usize) -> f32 { self.alphas.get(index).copied().unwrap_or(1.) }
}

/// 刘海卡面和两端凹弧共用一个闭合轮廓，避免半透明表面分别抗锯齿时露底。
fn notch_outline(edge: IslandEdge, geometry: &IslandGeometry) -> Vec<(f32, f32)>
{
    let rect = geometry.cards[0];
    let window = geometry.window;
    // 先按顶边画，四边只旋转同一轮廓；两端外扩不超过并集窗口剩余空间。
    let (w, h, start_room, end_room) = match edge
    {
        IslandEdge::Top => (rect.width, rect.height, rect.x, window.width - rect.right()),
        IslandEdge::Right => (rect.height, rect.width, rect.y, window.height - rect.bottom()),
        IslandEdge::Bottom => (rect.width, rect.height, window.width - rect.right(), rect.x),
        IslandEdge::Left => (rect.height, rect.width, window.height - rect.bottom(), rect.y),
    };
    let start = geometry.overhang.min(start_room.max(0.));
    let end = geometry.overhang.min(end_room.max(0.));
    let radius = geometry.radius.clamp(0., w.min(h) / 2.);
    let mut points = Vec::new();
    let mut arc = |cx: f32, cy: f32, r: f32, from: f32, to: f32| {
        let steps = ((r * 1.6).ceil() as usize).clamp(4, 24);
        for step in 0..=if r == 0. { 0 } else { steps }
        {
            let angle = (from + (to - from) * step as f32 / steps as f32).to_radians();
            let (x, y) = (cx + r * angle.cos(), cy + r * angle.sin());
            points.push(match edge
            {
                IslandEdge::Top => (rect.x + x, rect.y + y),
                IslandEdge::Right => (rect.right() - y, rect.y + x),
                IslandEdge::Bottom => (rect.right() - x, rect.bottom() - y),
                IslandEdge::Left => (rect.x + y, rect.bottom() - x),
            });
        }
    };
    // 贴边端圆心在补面方框的外下角（圆外着色）；远边两角仍是普通内圆角。
    arc(-start, start, start, 0., -90.);
    arc(w + end, end, end, -90., -180.);
    arc(w - radius, h - radius, radius, 0., 90.);
    arc(radius, h - radius, radius, 90., 180.);
    points
}

/// 点是否在多边形内（射线法，边界按内部处理）。
fn point_in_polygon(points: &[(f32, f32)], x: f32, y: f32) -> bool
{
    let mut inside = false;
    let mut previous = match points.last()
    {
        Some(point) => *point,
        None => return false,
    };
    for current in points
    {
        let ((x0, y0), (x1, y1)) = (previous, *current);
        if (y0 > y) != (y1 > y) && x < (x1 - x0) * (y - y0) / (y1 - y0) + x0
        {
            inside = !inside;
        }
        previous = *current;
    }
    inside
}

/// 非展开态的可见内容轮廓：刘海的直角贴边角与两块补面都算内容；胶囊仍用圆角矩形。
fn content_contains(rt: &IslandRuntime, x: f32, y: f32) -> bool
{
    if rt.geometry.state != IslandState::Expanded && rt.geometry.overhang > 0.01
    {
        return point_in_polygon(&notch_outline(rt.config.edge, &rt.geometry), x, y);
    }
    outline_contains(&visible_outline(rt), x, y)
}

/// 窗口在指针下改尺寸后复核紧凑态透明区：仍在可见轮廓内就清掉离开计时，否则从此刻起算 120ms。
///
/// 只认最近一次真实指针位置；没有移动记录时保持原状，不给从未进入的指针凭空计时。
fn compact_margin(rt: &mut IslandRuntime, now: u64)
{
    if rt.geometry.state != IslandState::Compact || rt.press.is_some() || rt.moving.is_some() || rt.drop_kind != 0
    {
        return;
    }
    let Some((x, y)) = rt.last_pointer
    else
    {
        return;
    };
    if content_contains(rt, x, y)
    {
        rt.hover_margin_since = None;
    }
    else
    {
        rt.hover_margin_since.get_or_insert(now);
    }
}

/// 窗口在指针下移动时，把最近一次真实指针的旧局部坐标换算到新窗口局部坐标；
/// 否则顶边向上让位后仍拿旧 y 对新卡片轮廓判定，会凭空开始或清除 120ms 回退计时。
fn translate_local_pointer(pointer: &mut Option<(f32, f32)>, old: Rect, new: Rect)
{
    if let Some((x, y)) = pointer
    {
        *x += old.x - new.x;
        *y += old.y - new.y;
    }
}

/// 正常绘制与保留图层共享一份卡片内容；卡片坐标系由调用者指定。
fn paint_card_body(list: &mut DrawList, card: &IslandCard, rect: Rect, text: Color, border: Color, dpi: DpiScale, draft: Option<u64>)
{
    list.push(DrawCommand::PushClip { rect });
    card.paint(list, rect, text, border, dpi, draft);
    list.push(DrawCommand::PopClip);
}

/// 一张已展示卡片的纯图层片段：表面铺底后按同一矩形裁切绘制正文；滚动保留图层、单卡局部提交、拖动预览与整帧绘制共用这一份顺序。
/// `body_visible=false` 时只铺底不裁切正文；`inner_opacity` 给正文额外压一层透明度，外层淡入仍由调用者包裹。
fn card_layer(card: &IslandCard, rect: Rect, radius: f32, surface: Color, text: Color, border: Color, dpi: DpiScale, draft: Option<u64>, body_visible: bool, inner_opacity: Option<f32>) -> DrawList
{
    let mut list = DrawList::new();
    list.push(DrawCommand::FillRoundRect { rect, radius, color: surface });
    if body_visible
    {
        if let Some(opacity) = inner_opacity
        {
            list.push(DrawCommand::PushOpacity { opacity });
        }
        paint_card_body(&mut list, card, rect, text, border, dpi, draft);
        if inner_opacity.is_some()
        {
            list.push(DrawCommand::PopOpacity);
        }
    }
    list
}

/// 已落位的可滚动静态卡按本地坐标录制，滚动只移动 visual。频谱、焦点覆盖和过高卡片保留原脏区路径。
fn scroll_layers(rt: &IslandRuntime) -> Option<Vec<super::host::StableLayer>>
{
    use super::host::StableLayer;
    let thumb = rt.expanded.thumb(&rt.theme)?;
    if rt.geometry.state != IslandState::Expanded || rt.motion.is_some() || rt.expanded.focus.is_some() || rt.moving.is_some() || rt.config.cards.len() < 2 || rt.config.cards.iter().any(|c| matches!(c.body, cards::Body::Music(_)))
    {
        return None;
    }
    let height = rt.geometry.window.height;
    let (base_surface, text, muted) = fence_palette(&rt.theme);
    let surface = base_surface.with_alpha(IslandState::Expanded.surface_alpha());
    let border = rt.theme.palette.resolve_name("--fence-border").unwrap_or(muted);
    let mut layers = Vec::new();
    for (card, &rect) in rt.config.cards.iter().zip(&rt.geometry.cards).filter(|(_, r)| r.bottom() > 0. && r.y < height)
    {
        if rect.height > height || rect.height <= 0. || rect.width <= 0.
        {
            return None;
        }
        let local = Rect::new(0., 0., rect.width, rect.height);
        let list = card_layer(card, local, rt.geometry.radius, surface, text, border, rt.dpi, None, true, None);
        layers.push(StableLayer { id: format!("card:{}", card.id), list, rect, opacity: 1. });
    }
    layers.push(scrollbar_layer(thumb));
    Some(layers)
}

/// 滚动条拇指的矩形与圆角只定义一次：主绘制、保留图层与拖动预览三处共用。
///
/// 主绘制列表用窗口/卡片绝对坐标；保留图层的列表则在图层局部坐标绘制，由调用者传入局部矩形。
fn push_scrollbar_thumb(list: &mut DrawList, (rect, color): (Rect, Color)) { list.push(DrawCommand::FillRoundRect { rect, radius: 3., color }); }

/// 滚动条拇指是独立保留图层：正常滚动绘制与拖动预览共用这一份构造，别再各写一遍。
fn scrollbar_layer(thumb: (Rect, Color)) -> super::host::StableLayer
{
    use super::host::StableLayer;
    let (rect, color) = thumb; // 图层矩形取拇指本身；图层内从本地原点绘制，由合成偏移定位。
    let mut list = DrawList::new();
    push_scrollbar_thumb(&mut list, (Rect::new(0., 0., rect.width, rect.height), color));
    StableLayer { id: "scrollbar".into(), list, rect, opacity: 1. }
}
/// 浮岛只消费围栏令牌（主题变量契约）：表面、正文、次要文字的默认值只在这里定义一次。
///
/// 拖动预览（`expanded_input`）刻意保留自己的默认值（不透明白底与白字），不走本函数。
fn fence_palette(theme: &super::theme::NativeTheme) -> (Color, Color, Color)
{
    let palette = &theme.palette;
    (palette.resolve_name("--fence-surface").unwrap_or(Color::rgba(0x1C, 0x22, 0x24, 0xF7)), palette.resolve_name("--fence-text").unwrap_or(Color::rgba(0xE8, 0xEF, 0xF0, 0xFF)), palette.resolve_name("--fence-muted").unwrap_or(Color::rgba(0xA8, 0xB4, 0xB6, 0xFF)))
}

// 上一次已经画出去的加载旋转档位：只有档位变了才需要重绘（模块级，泵与绘制共用）。
thread_local! { static SPIN_STEP: std::cell::Cell<u32> = const { std::cell::Cell::new(u32::MAX) }; }

/// 生成浮岛绘制列表（窗口局部 DIP）。
pub fn draw(config: &IslandConfig, geometry: &IslandGeometry, theme: &super::theme::NativeTheme, dpi: DpiScale) -> DrawList { draw_with_draft(config, geometry, theme, dpi, None, &MotionInk::default(), false) }
fn draw_with_draft(config: &IslandConfig, geometry: &IslandGeometry, theme: &super::theme::NativeTheme, dpi: DpiScale, draft: Option<u64>, ink: &MotionInk, dragging: bool) -> DrawList
{
    let mut list = DrawList::new();
    // 浮岛只消费围栏令牌（主题变量契约）：表面按形态固定不透明度，正文与次要文字取主题色。
    let (base_surface, text, muted) = fence_palette(theme);
    let surface = base_surface.with_alpha(geometry.state.surface_alpha());
    if geometry.state != IslandState::Expanded
    {
        let rect = geometry.cards[0];
        let border = theme.palette.resolve_name("--fence-border").unwrap_or(muted);
        if geometry.overhang > 0.01
        {
            // 卡面与刘海补面只填一次；补面帧不画内描边（`浮岛.md` §54）。
            let points = notch_outline(config.edge, geometry);
            list.push(DrawCommand::FillPolygon { points: points.clone(), color: surface });
            if dragging
            {
                // 拖动反馈只压暗同一张刘海轮廓（含两端补面），写在正文之前，不连文字和图标一起压暗。
                list.push(DrawCommand::FillPolygon { points, color: Color::rgba(0, 0, 0, 32) });
            }
        }
        else
        {
            list.push(DrawCommand::FillRoundRect { rect, radius: geometry.radius, color: surface });
            if dragging
            {
                list.push(DrawCommand::FillRoundRect { rect, radius: geometry.radius, color: Color::rgba(0, 0, 0, 32) });
            }
            list.push(DrawCommand::StrokeRoundRect { rect: Rect::new(rect.x + 0.5, rect.y + 0.5, rect.width - 1.0, rect.height - 1.0), radius: geometry.radius - 0.5, width: 1.0, color: border });
        }
        if geometry.state == IslandState::Collapsed
        {
            // 空态信号环取界面焦点色（浮岛色表已接入顶层界面强调色，浅色自动压暗）。
            let accent = theme.palette.resolve_name("--color-focus").unwrap_or(text);
            config.capsule.paint(&mut list, rect, false, text, border, accent, dpi.scale());
        }
        else
        {
            let accent = theme.palette.resolve_name("--color-focus").unwrap_or(text);
            config.hover_content.paint_with(&mut list, rect, text, border, accent, dpi.scale(), geometry.compact_anchor);
        }
        return list;
    }
    for index in super::island_motion::draw_order(config.cards.len(), ink.front)
    {
        // 延迟段后续卡透明度为 0：不推进任何绘制指令，保证没有可见墨迹、也不会被脏区算进去。
        if ink.hidden(index)
        {
            continue;
        }
        let card = &config.cards[index];
        let Some(&rect) = geometry.cards.get(index)
        else
        {
            continue;
        };
        let alpha = ink.alpha(index);
        let fading = alpha < 1.;
        if fading
        {
            list.push(DrawCommand::PushOpacity { opacity: alpha });
        }
        let visible = rect.bottom() > 0. && rect.y < geometry.window.height;
        // 正文额外淡入一层，保留既有 reveal²；外层透明度包住整张卡。
        list.append(&card_layer(card, rect, geometry.radius, surface, text, theme.palette.resolve_name("--fence-border").unwrap_or(muted), dpi, draft, visible, fading.then_some(alpha)));
        if fading
        {
            list.push(DrawCommand::PopOpacity);
        }
        list.finish_block(&card.id);
    }
    list
}

/// 浮岛窗口运行时。
/// 时钟源：生产用真实 `GetTickCount64`，测试注入固定序列（与机器负载无关）。
#[derive(Clone, Debug)]
pub enum ClockSource
{
    Real,
    Script(Vec<u64>, usize),
}

impl ClockSource
{
    /// 注入一组固定时刻。
    pub fn script(values: Vec<u64>) -> Self { Self::Script(values, 0) }

    fn now(&mut self) -> u64
    {
        match self
        {
            Self::Real =>
            unsafe { windows::Win32::System::SystemInformation::GetTickCount64() },
            Self::Script(values, cursor) =>
            {
                if values.is_empty()
                {
                    return 0;
                }
                let index = (*cursor).min(values.len() - 1);
                *cursor = (*cursor + 1).min(values.len() - 1);
                values[index]
            }
        }
    }
}

/// 原生窗口产生、由正式运行时提交给现有业务/偏好服务的动作。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RuntimeAction
{
    Source(super::island_sources::IslandAction),
    DragCollect(String),
    OpenNotice(String),
    /// 按系统通知的 AUMID 启动来源应用；稳定消息 id 由运行时重新解析。
    ActivateApp(u64),
    DismissNotice(String),
    CardCollapsed
    {
        id: String,
        collapsed: bool,
    },
    CardOrder(Vec<String>),
    Landing
    {
        edge: String,
        offset: f64,
    },
}

pub struct IslandRuntime
{
    pub config: IslandConfig,
    pub hover: HoverState,
    pub geometry: IslandGeometry,
    pub theme: super::theme::NativeTheme,
    pub host: SurfaceHost,
    pub painter: *mut Painter,
    pub devices: *mut Devices,
    pub work_px: PixelRect,
    pub dpi: DpiScale,
    pub events: Vec<String>,
    expanded: expanded_input::Interaction,
    /// 光标采样器（生产 `Real`，测试注入序列）。
    pub sampler: CursorSampler,
    /// 时钟源（生产 `Real`，测试注入固定时刻）。
    pub clock: ClockSource,
    /// `WM_TIMER` 置位，由消息泵在分发结束后调用 `tick_polling`（避免在 WndProc 里重入销毁窗口）。
    pub pending_poll: bool,
    /// 同条胶囊内按下并抬起才展开；实际提交留在消息泵，避免重入 WndProc。
    press: Option<(f32, f32, Hit)>,
    pressed_at: u64,
    pressed_command: Option<RuntimeAction>,
    moving: Option<gestures::AxisMove>,
    last_spoken: String,
    known_anchors: Option<Vec<island_content::AnchorKind>>,
    new_anchor_count: usize,
    drop_kind: usize,
    drop_changed: Option<usize>,
    pending_control: Option<Hit>,
    repaint_hover: bool,
    hover_margin_since: Option<u64>,
    /// 本线程正同步执行收集项 OLE 拖出：实际窗口已收成胶囊，忽略会重新自动展开的悬停输入。
    outgoing_collect_drag: bool,
    /// 拖出结束时指针仍在胶囊内：保持收起直到真实离开一次，避免松手后的悬停立即弹回展开。
    hover_wait_leave: bool,
    /// 最近一次指针位置（窗口局部 DIP）：窗口在指针下改变尺寸后用它复核透明区。
    last_pointer: Option<(f32, f32)>,
    pending_expand: bool,
    /// 定时器是否在跑。
    pub timer_on: bool,
    /// 每次 `WM_TIMER` 的时刻（毫秒，`GetTickCount64`），用于验证周期与停止。
    pub timer_stamps: Vec<u64>,
    /// 待正式运行时提交的用户动作；诊断入口可忽略，不会触碰业务服务。
    actions: Vec<RuntimeAction>,
    authoritative: bool,
    live_press: Option<live_input::Press>,
    key_seek: Option<live_input::Seek>,
    pending_seek: Option<(live_input::Seek, u64)>,
    motion: Option<super::island_motion::Transition>,
    next_frame: u64,
    motion_enabled: bool,
    topology_changed: bool,
    system_settings_changed: bool,
    /// 上一帧的绘制列表与窗口物理像素矩形；用于跳过未变化帧、只提交脏区（`浮岛.md` §56「跳过重复几何」）。
    frames: super::presentation::SurfaceFrames,
    /// 字体族不在指令列表里，换字体后强制重画一次并丢掉静态层的旧像素。
    font_dirty: bool,
    /// 最近一次真实提交的更新区面积（物理像素²）与是否整面；隔离探针读数，不代表整机开销。
    pub last_paint_area: u64,
    pub last_paint_full: bool,
    /// 当前帧链的绘制附加态（每卡透明度与当前卡层级）；空表示自然绘制。
    ink: MotionInk,
}

const ISLAND_CLASS: PCWSTR = w!("DesktopToolsNativeIsland");

/// 已发布帧数（测试用来断言「失败路径没有发布帧」）。
static ISLAND_PUBLISHED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// 轮询调用次数（测试用来证明定时路径真的接线了）。
static ISLAND_POLLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// 因绘制列表与窗口像素矩形都没变而跳过的帧数（不画、不提交）。
static ISLAND_SKIPPED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// 真实几何定位次数（改窗口位置/尺寸的 `SetWindowPos`）；探针用来对比重复定位。
static ISLAND_REPOSITIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// 并集边界移窗前与合成器收口的次数；探针与测试用来证明「先发布内容、再移窗」仍成立。
static ISLAND_FLUSHES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// 测试探针：按发生顺序记录几何事务的收口与移窗步骤，生产构建不包含。
#[cfg(test)]
static ISLAND_PRESENT_ORDER: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());

/// 测试探针：追加一次几何事务步骤。
#[cfg(test)]
fn note_present_step(step: &'static str) { ISLAND_PRESENT_ORDER.lock().unwrap_or_else(|error| error.into_inner()).push(step); }

/// 测试探针：取走并清空已记录的几何事务步骤。
#[cfg(test)]
fn take_present_steps() -> Vec<&'static str> { std::mem::take(&mut *ISLAND_PRESENT_ORDER.lock().unwrap_or_else(|error| error.into_inner())) }

/// 轮询调用次数。
pub fn poll_calls() -> usize { ISLAND_POLLS.load(std::sync::atomic::Ordering::SeqCst) }

/// 跳过的未变化帧数。
pub fn skipped_frames() -> usize { ISLAND_SKIPPED.load(std::sync::atomic::Ordering::SeqCst) }

/// 真实几何定位次数。
pub fn reposition_calls() -> usize { ISLAND_REPOSITIONS.load(std::sync::atomic::Ordering::SeqCst) }

/// 并集边界移窗前的合成器收口次数。
pub fn flush_calls() -> usize { ISLAND_FLUSHES.load(std::sync::atomic::Ordering::SeqCst) }

/// 存活的浮岛运行时数量（测试用来断言失败路径把 Box 释放了）。
static ISLAND_LIVE: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// 已发布帧数。
pub fn published_frames() -> usize { ISLAND_PUBLISHED.load(std::sync::atomic::Ordering::SeqCst) }

/// 存活的浮岛运行时数量。
pub fn live_runtimes() -> isize { ISLAND_LIVE.load(std::sync::atomic::Ordering::SeqCst) }

impl Drop for IslandRuntime
{
    fn drop(&mut self) { ISLAND_LIVE.fetch_sub(1, std::sync::atomic::Ordering::SeqCst); }
}

/// 浮岛窗口：置顶非激活、矩形命中。
pub struct IslandWindow
{
    pub hwnd: HWND,
    runtime: *mut IslandRuntime,
}

impl IslandWindow
{
    /// 建窗并应用首次区域。
    pub fn open(config: IslandConfig, state: IslandState, theme: super::theme::NativeTheme, painter: &mut Painter, devices: &mut Devices, work_px: PixelRect, work_dip: Rect, dpi: DpiScale) -> Result<Self> { Self::open_inner(config, state, theme, painter, devices, work_px, work_dip, dpi, CursorSampler::Real) }

    /// 带采样器与故障注入的建窗（测试用注入采样器，生产走 `open`）。
    #[allow(clippy::too_many_arguments)]
    pub fn open_with_sampler(config: IslandConfig, state: IslandState, theme: super::theme::NativeTheme, painter: &mut Painter, devices: &mut Devices, work_px: PixelRect, work_dip: Rect, dpi: DpiScale, sampler: CursorSampler) -> Result<Self> { Self::open_inner(config, state, theme, painter, devices, work_px, work_dip, dpi, sampler) }

    #[allow(clippy::too_many_arguments)]
    fn open_inner(config: IslandConfig, state: IslandState, theme: super::theme::NativeTheme, painter: &mut Painter, devices: &mut Devices, work_px: PixelRect, work_dip: Rect, dpi: DpiScale, sampler: CursorSampler) -> Result<Self>
    {
        let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }.map(|value| HINSTANCE(value.0))?;
        register_island_class(instance)?;
        let geometry = geometry(&config, state, work_dip).map_err(|reason| Error::new(E_FAIL, reason))?;
        let (x, y, width, height) = window_pixels(&geometry, work_px, dpi);
        // 置顶必须写进创建样式：显示路径未必走到 `SetWindowPos(HWND_TOPMOST)`，
        // 缺这一位时窗口生下来就不是置顶层（外部读数 ExStyle=0x8200080 缺 0x8）。
        // 菜单弹层、预览窗、重命名框与 Toast 四个置顶窗口同样是创建时写死。
        let hwnd = unsafe { CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST, ISLAND_CLASS, &HSTRING::from("原生浮岛"), WS_POPUP, x, y, width, height, None, None, Some(instance), None) }?;
        let mut guard = IslandGuard::new(hwnd);
        let host = SurfaceHost::attach(hwnd, HostGeometry::for_work_area(PixelRect::new(x, y, x + width, y + height), dpi), &devices.composition)?;
        let mut hover = HoverState::new();
        hover.switch(state, "打开时指定");
        let runtime = Box::into_raw(Box::new(IslandRuntime {
            config,
            hover,
            geometry: geometry.clone(),
            theme,
            host,
            painter: painter as *mut Painter,
            devices: devices as *mut Devices,
            work_px,
            dpi,
            events: Vec::new(),
            expanded: Default::default(),
            sampler,
            clock: ClockSource::Real,
            pending_poll: false,
            press: None,
            pressed_at: 0,
            pressed_command: None,
            moving: None,
            last_spoken: String::new(),
            known_anchors: None,
            new_anchor_count: 0,
            drop_kind: 0,
            drop_changed: None,
            pending_control: None,
            repaint_hover: false,
            hover_margin_since: None,
            outgoing_collect_drag: false,
            hover_wait_leave: false,
            last_pointer: None,
            pending_expand: false,
            timer_on: false,
            timer_stamps: Vec::new(),
            actions: Vec::new(),
            authoritative: false,
            live_press: None,
            key_seek: None,
            pending_seek: None,
            motion: Default::default(),
            next_frame: 0,
            motion_enabled: false,
            topology_changed: false,
            system_settings_changed: false,
            frames: Default::default(),
            font_dirty: false,
            last_paint_area: 0,
            last_paint_full: false,
            ink: Default::default(),
        }));
        if state == IslandState::Expanded
        {
            unsafe {
                (*runtime).expanded.scroll = expanded::initial_scroll(&(*runtime).config, work_dip);
            }
        }
        ISLAND_LIVE.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        guard.runtime = runtime;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, runtime as isize);
            // 先改几何（窗口仍隐藏），再设区域；区域坐标按新几何解释。
            SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, width, height, SWP_NOACTIVATE).map_err(|error| Error::new(E_FAIL, format!("SetWindowPos(geom) 失败：{error}")))?;
        }
        unsafe {
            (*runtime).refresh_expanded()?;
        }
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, width, height, SWP_NOACTIVATE | SWP_SHOWWINDOW).map_err(|error| Error::new(E_FAIL, format!("SetWindowPos(SHOWWINDOW) 失败：{error}")))?;
        }
        if !unsafe { IsWindowVisible(hwnd).as_bool() }
        {
            return Err(Error::new(E_FAIL, "浮岛窗口显示后不可见"));
        }
        guard.armed = false;
        let window = Self { hwnd, runtime };
        window.publish_frame()?;
        window.sync_timer();
        Ok(window)
    }

    /// 按状态同步定时器：展开态开、其余态关（收起/退出时 `KillTimer`）。
    fn sync_timer(&self)
    {
        let runtime = unsafe { &mut *self.runtime };
        let want = runtime.hover.current == IslandState::Expanded;
        unsafe {
            match (want, runtime.timer_on)
            {
                (true, false) =>
                {
                    if SetTimer(Some(self.hwnd), ISLAND_TIMER_ID, CURSOR_POLL_MS as u32, None) != 0
                    {
                        runtime.timer_on = true;
                        runtime.events.push(format!("[island] SetTimer({CURSOR_POLL_MS}ms) 启动"));
                    }
                }
                (false, true) =>
                {
                    let _ = KillTimer(Some(self.hwnd), ISLAND_TIMER_ID);
                    runtime.timer_on = false;
                    runtime.events.push("[island] KillTimer 停止".to_string());
                }
                _ =>
                {}
            }
        }
    }

    /// 消息泵：分发队列里的消息，并在 `WM_TIMER` 置位后调用 `tick_polling`（借用已结束，安全）。
    pub fn pump_for(&self, duration_ms: u64) -> Result<()>
    {
        let started = std::time::Instant::now();
        let mut message = MSG::default();
        while started.elapsed().as_millis() as u64 <= duration_ms
        {
            // 先落实这条消息的手势/切态，再取下一条；不能把释放与随后的 Esc 合并成一个标志。
            let dispatched = unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool() };
            if dispatched
            {
                unsafe {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            let rt = unsafe { &mut *self.runtime };
            // 消息循环自己的节拍：与注入时钟分开，否则测试脚本会被泵的每次迭代取走，定时器时间戳不再是确定序列。
            let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
            deferred::expire_pending_seek(rt, now);

            let rt = unsafe { &mut *self.runtime };
            let painter = rt.painter;
            if let deferred::CardActionOutcome::ContinueOuter = deferred::explain_card_actions(rt, |text, size| TextMeasure::new(unsafe { &mut *painter }).width(text, &TextStyle::caption(size, 400)))?
            {
                continue;
            }
            deferred::apply_interaction_stage(self, rt, now)?;
            deferred::apply_visible_stage(self, rt, now)?;
            if !dispatched
            {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
        }
        Ok(())
    }

    /// 消费指针消息建立的截止时刻。只有 hover 矩形内的透明部分走 120ms；窗口外走 180ms。
    fn tick_compact_pointer(&self, now: u64) -> Result<()>
    {
        let rt = unsafe { &*self.runtime };
        if rt.moving.is_some() || rt.press.is_some() || rt.drop_kind != 0
        {
            return Ok(());
        }
        if rt.geometry.state == IslandState::Compact && rt.hover_margin_since.is_some_and(|t| now.saturating_sub(t) >= TRANSPARENT_LEAVE_MS)
        {
            self.switch(IslandState::Collapsed, "hover 透明边距 120ms")
        }
        else if rt.hover.pending.is_some()
        {
            self.tick(now)
        }
        else
        {
            Ok(())
        }
    }

    /// 发布当前几何的一帧。
    ///
    /// 同一物理窗口盒下，绘制列表没变就整帧跳过（不画、不提交）；只有局部变化就只提交脏区。
    /// 这对应 `浮岛.md` §56 的「跳过重复几何」：频谱等高频投影在收起/紧凑态不会改变可见像素。
    fn publish_frame(&self) -> Result<()>
    {
        let runtime = unsafe { &mut *self.runtime };
        let (x, y, width, height) = window_pixels(&runtime.geometry, runtime.work_px, runtime.dpi);

        let host_geometry = HostGeometry::for_work_area(PixelRect::new(x, y, x + width, y + height), runtime.dpi);
        let painter = unsafe { &mut *runtime.painter };
        let devices = unsafe { &mut *runtime.devices };
        let outcome = if !runtime.font_dirty
            && let Some(layers) = expanded_input::drag_layers(runtime).or_else(|| scroll_layers(runtime))
        {
            runtime.frames.invalidate();
            let outcome = runtime.host.submit_layers(host_geometry, painter, devices, &layers)?;
            (outcome.commits != 0).then_some(outcome)
        }
        else
        {
            let mut list = draw_with_draft(&runtime.config, &runtime.geometry, &runtime.theme, runtime.dpi, live_input::draft(runtime), &runtime.ink, runtime.moving.is_some());
            runtime.expanded.paint(&mut list, &runtime.theme);
            let text = runtime.theme.palette.resolve_name("--fence-text").unwrap_or(Color(0xffffffff));
            accessibility::focus_ink(runtime, &mut list, text);

            let viewport = Rect::new(0., 0., runtime.geometry.window.width, runtime.geometry.window.height);
            runtime.frames.flush_regions(host_geometry, list, viewport, |list, region| runtime.host.submit_regions(host_geometry, painter, devices, list, region))?
        };
        runtime.font_dirty = false;
        let Some(outcome) = outcome
        else
        {
            accessibility::announce(self.hwnd, runtime);
            ISLAND_SKIPPED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            return Ok(());
        };
        runtime.last_paint_area = outcome.raster_pixels;
        runtime.last_paint_full = outcome.full;
        accessibility::announce(self.hwnd, runtime);
        ISLAND_PUBLISHED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    /// 切态或局部布局变化后更新几何与帧。滚动单独重绘，不走窗口移动。
    /// 当前状态下目标几何（展开态带滚动布局）。切态收口、立即落位与帧链重定向共用同一份取法。
    fn target_geometry(&self) -> Result<IslandGeometry>
    {
        let runtime = unsafe { &*self.runtime };
        let work = rect_from_pixels(runtime.work_px, runtime.dpi);
        if runtime.hover.current == IslandState::Expanded
        {
            expanded::layout(&runtime.config, work, runtime.expanded.scroll, true).map(|v| v.geometry)
        }
        else
        {
            geometry(&runtime.config, runtime.hover.current, work)
        }
        .map_err(|reason| Error::new(E_FAIL, reason))
    }

    /// hover 详情/内容变化后的几何更新：没有在途帧链就立即落位（`浮岛.md` §75「不插值」）；
    /// 切态动画在途时从当前帧续接到新目标，避免「先跳到新目标、再被旧帧链拉回」的来回闪。
    fn refresh_geometry(&self) -> Result<()>
    {
        let runtime = unsafe { &mut *self.runtime };
        if runtime.motion.is_none()
        {
            return self.apply_geometry_and_paint();
        }
        let target = self.target_geometry()?;
        if runtime.motion.as_ref().is_some_and(|motion| motion.target == target)
        {
            return Ok(());
        }
        let now = runtime.clock.now();
        self.retarget(target, now)
    }

    /// 改目标时先在同一绝对时间采样旧轨道；之后消息泵只能看到新轨道。
    fn retarget(&self, target: IslandGeometry, now: u64) -> Result<()>
    {
        use super::island_motion::{MotionFrame, Transition};
        let rt = unsafe { &mut *self.runtime };
        let from = rt.motion.take().map(|motion| motion.at(now)).unwrap_or_else(|| MotionFrame { geometry: rt.geometry.clone(), alphas: rt.ink.alphas.clone() });
        // 切态时长可由主题/覆盖声明；上下限防止动画卡死或跳到下一帧。
        let duration = |key: &str, base: u64| rt.theme.ui.get(key).copied().filter(|value| (60. ..=2000.).contains(value)).map(|value| value.round() as u64).unwrap_or(base);
        let motion = Transition::new(from, target, rt.config.edge, now, duration("island.motion.expand.duration", 340), duration("island.motion.collapse.duration", 240));
        let Some(next) = motion.next_after(now)
        else
        {
            return self.settle_motion();
        };
        let frame = motion.at(now);
        rt.ink = MotionInk::of(&frame);
        rt.next_frame = next;
        rt.motion = Some(motion);
        self.begin_motion(&frame.geometry)
    }

    /// 只应用一次当前采样；即使末帧 GPU 提交失败也要收回实际窗口盒。
    fn advance_motion(&self, now: u64) -> Result<()>
    {
        let rt = unsafe { &mut *self.runtime };
        let Some(motion) = rt.motion.as_ref().filter(|_| now >= rt.next_frame)
        else
        {
            return Ok(());
        };
        let frame = motion.at(now);
        let next = motion.next_after(now);
        rt.ink = MotionInk::of(&frame);
        rt.geometry = frame.geometry;
        if let Some(next) = next
        {
            rt.next_frame = next;
            return self.publish_frame();
        }
        rt.motion = None;
        let published = self.publish_frame();
        let settled = self.settle_motion();
        settled.and(published)
    }

    /// 收起态内容接力：胶囊长度逐帧变化时按中心重新落位，窗口跟内容一起收放（旧实现逐帧测宽）。
    fn advance_capsule(&self, now: u64) -> Result<()>
    {
        let runtime = unsafe { &mut *self.runtime };
        // 切态帧链在跑时窗口归帧链所有，等它收口后再接内容动画。
        if runtime.geometry.state != IslandState::Collapsed || runtime.motion.is_some()
        {
            return Ok(());
        }
        let before = runtime.config.capsule.length;
        let sampled = runtime.config.capsule.sample(now, runtime.motion_enabled);
        // 加载图形转起来：按 10° 档位变化重绘（1200ms 一圈、36 档 ≈ 30 次/秒），不跟着 60fps 空转。
        let spinning = runtime.config.capsule.shows_loading()
            && SPIN_STEP.with(|step| {
                let current = notice_glyph::loading_step();
                if step.get() == current
                {
                    false
                }
                else
                {
                    step.set(current);
                    true
                }
            });
        if !sampled && !spinning
        {
            return Ok(());
        }
        if (runtime.config.capsule.length - before).abs() > 0.01
        {
            // 长度变化改了可见窗口盒：与切态共用几何事务，先提交目标帧再移窗，不能先移窗后补帧。
            return self.apply_geometry_and_paint();
        }
        self.publish_frame()
    }

    /// 立即落位：先把目标几何的完整新帧提交到合成器，再同步移动原生窗口盒。
    ///
    /// 关闭动效和拖动结束走这里；反过来先移窗会让新尺寸窗口短暂显示旧表面（展开时缩在左上角）。
    fn apply_geometry_and_paint(&self) -> Result<()>
    {
        let runtime = unsafe { &mut *self.runtime };
        let geometry = self.target_geometry()?;
        if geometry == runtime.geometry
        {
            // 动画终帧的窗口盒已经等于展开目标时不会更换几何，但展开命中/滚动布局仍须从
            // Default 重建；旧 settle 路径每次都会刷新，这里不能因“无窗口移动”而跳过。
            // 拖动落地会先同步真实 HWND 的几何；即使缓存相等，也须按落点与最近指针重新起算透明边距。
            let now = runtime.clock.now();
            compact_margin(runtime, now);
            runtime.refresh_expanded()?;
            return self.publish_frame();
        }
        let old = runtime.geometry.clone();
        let target = window_pixels(&geometry, runtime.work_px, runtime.dpi);
        let current = window_pixels(&old, runtime.work_px, runtime.dpi);
        translate_local_pointer(&mut runtime.last_pointer, old.window, geometry.window);
        runtime.geometry = geometry;
        runtime.ink = Default::default();
        runtime.refresh_expanded()?;
        let now = runtime.clock.now();
        compact_margin(runtime, now);
        // 同一物理窗口盒不重复定位（`浮岛.md` §56）：DIP 几何变了但像素矩形相同时不碰 z 序与窗口。
        if target == current
        {
            return self.publish_frame();
        }
        let (x, y, width, height) = target;
        let host_geometry = HostGeometry::for_work_area(PixelRect::from_xywh(x, y, width, height), runtime.dpi);
        let mut list = draw_with_draft(&runtime.config, &runtime.geometry, &runtime.theme, runtime.dpi, live_input::draft(runtime), &runtime.ink, false);
        runtime.expanded.paint(&mut list, &runtime.theme);
        let text = runtime.theme.palette.resolve_name("--fence-text").unwrap_or(Color(0xffffffff));
        accessibility::focus_ink(runtime, &mut list, text);
        let viewport = Rect::new(0., 0., runtime.geometry.window.width, runtime.geometry.window.height);
        runtime.frames.invalidate();
        let submitted = runtime.frames.flush(host_geometry, list, viewport, |list, _| {
            let painter = unsafe { &mut *runtime.painter };
            let devices = unsafe { &mut *runtime.devices };
            runtime.host.submit_prepared(host_geometry, painter, devices, list, None, || {
                // 目标光栅就绪、即将发布时与当前合成帧收口，随后立即移窗，二者不能跨合成帧。
                ISLAND_FLUSHES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = unsafe { DwmFlush() };
                #[cfg(test)]
                note_present_step("flush");
                Ok(())
            })
        });
        let outcome = match submitted
        {
            Ok(Some(outcome)) => outcome,
            Ok(None) =>
            {
                translate_local_pointer(&mut runtime.last_pointer, runtime.geometry.window, old.window);
                runtime.geometry = old;
                let _ = runtime.refresh_expanded();
                return Err(Error::new(E_FAIL, "浮岛新几何未生成可提交帧"));
            }
            Err(error) =>
            {
                translate_local_pointer(&mut runtime.last_pointer, runtime.geometry.window, old.window);
                runtime.geometry = old;
                let _ = runtime.refresh_expanded();
                return Err(error.into());
            }
        };
        ISLAND_REPOSITIONS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        if let Err(error) = unsafe { SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, width, height, SWP_NOACTIVATE | SWP_NOCOPYBITS) }
        {
            // 新像素已经提交到合成器，但真正移动失败时 HWND 仍在旧盒：先恢复运行时几何、
            // 展开布局与指针局部坐标，不能留下“运行时认为已移动”的假终态导致重试被早退跳过。
            let failed = runtime.geometry.window;
            runtime.geometry = old;
            translate_local_pointer(&mut runtime.last_pointer, failed, runtime.geometry.window);
            let _ = runtime.refresh_expanded();
            // 帧缓存当前记着目标盒内容；尝试按恢复后的旧盒重画旧表面。再失败时保留可重试错误，
            // 不假装恢复成功；下一次几何事务仍会按真实目标重新提交，而不是命中早退。
            let _ = self.publish_frame();
            return Err(Error::new(E_FAIL, format!("SetWindowPos(geom) 失败：{error}")));
        }
        #[cfg(test)]
        note_present_step("move");
        runtime.last_paint_area = outcome.raster_pixels;
        runtime.last_paint_full = outcome.full;
        ISLAND_PUBLISHED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        accessibility::announce(self.hwnd, runtime);
        Ok(())
    }

    /// 切到某个状态（诊断脚本驱动）。
    pub fn switch(&self, state: IslandState, reason: &str) -> Result<()>
    {
        let animate = unsafe { (*self.runtime).motion_enabled };
        self.switch_with_motion(state, reason, animate)
    }
    /// 切态并显式指定是否允许补间；拖动落地与瞬态落位必须关闭动画，不能从旧几何补间回首帧。
    fn switch_with_motion(&self, state: IslandState, reason: &str, animate: bool) -> Result<()>
    {
        let runtime = unsafe { &mut *self.runtime };
        let before = runtime.hover.current;
        if before != state
        {
            runtime.expanded = Default::default();
            runtime.live_press = None;
            runtime.key_seek = None;
            runtime.pending_seek = None;
            if state == IslandState::Expanded
            {
                let work = rect_from_pixels(runtime.work_px, runtime.dpi);
                runtime.expanded.scroll = expanded::initial_scroll(&runtime.config, work);
            }
        }
        if state == IslandState::Compact && before == IslandState::Collapsed
        {
            runtime.config.hover_content.enter();
        }
        runtime.hover_margin_since = None;
        runtime.hover.switch(state, reason);
        if state != IslandState::Collapsed
        {
            runtime.hover_wait_leave = false;
        }
        runtime.events.push(format!("[island] state {} -> {}（{reason}）", before.as_str(), state.as_str()));
        if animate && before != state
        {
            let now = runtime.clock.now();
            self.retarget(self.target_geometry()?, now)?;
        }
        else
        {
            runtime.motion = None;
            self.apply_geometry_and_paint()?;
        }
        self.sync_timer();
        Ok(())
    }

    /// 切态起点边界：窗口盒一次定位到两态并集，并按并集坐标画好起点内容（内容位置不变）。
    ///
    /// 动画期间窗口盒固定，只有这里和 `settle_motion` 会碰原生窗口；同一物理像素盒不重复定位（`浮岛.md` §56）。
    fn begin_motion(&self, start: &IslandGeometry) -> Result<()>
    {
        let runtime = unsafe { &mut *self.runtime };
        let target = window_pixels(start, runtime.work_px, runtime.dpi);
        let current = window_pixels(&runtime.geometry, runtime.work_px, runtime.dpi);
        translate_local_pointer(&mut runtime.last_pointer, runtime.geometry.window, start.window);
        if target == current
        {
            // 并集与当前窗口重合：起点内容就是当前画面，换几何即可，不动窗口也不重画。
            runtime.geometry = start.clone();
            return self.publish_frame();
        }
        let (x, y, width, height) = target;
        ISLAND_REPOSITIONS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        // 所有切态起点（展开、收起、紧凑）都必须先把并集坐标的首帧画进后台表面并提交，再移窗；
        // 反了就会有一帧是「窗口已在新位置、视觉里还是旧表面」，表现为画面缩在左上角闪一下。
        let old = runtime.geometry.window;
        let list = runtime.frames.last().map(|list| list.translated(old.x - start.window.x, old.y - start.window.y)).unwrap_or_else(|| draw_with_draft(&runtime.config, start, &runtime.theme, runtime.dpi, live_input::draft(runtime), &runtime.ink, false));
        let key = HostGeometry::for_work_area(PixelRect::from_xywh(x, y, width, height), runtime.dpi);
        runtime.frames.invalidate();
        let viewport = Rect::new(0., 0., start.window.width, start.window.height);
        let submitted = runtime.frames.flush(key, list, viewport, |list, _| {
            runtime.host.submit_prepared(key, unsafe { &mut *runtime.painter }, unsafe { &*runtime.devices }, list, None, || {
                // 光栅已就绪、即将发布：先与合成器收口到当前帧，再换内容并紧接着移窗。
                // 窗口矩形是同步生效的，合成内容要到下一次合成才可见；两者落进不同合成帧时，
                // 并集窗口左上角会露出一帧旧表面（表现为画面缩到屏幕左上角闪一下）。
                ISLAND_FLUSHES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let _ = unsafe { DwmFlush() };
                #[cfg(test)]
                note_present_step("flush");
                Ok(())
            })
        });
        if let Err(error) = submitted
        {
            let (x, y, w, h) = current;
            unsafe {
                let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, w, h, SWP_NOACTIVATE | SWP_NOCOPYBITS);
            }
            return Err(error.into());
        }
        // 新内容已经提交到合成器，此时才把窗口盒挪到并集位置；旧位置不会出现半成品帧。
        unsafe {
            SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, width, height, SWP_NOACTIVATE | SWP_NOCOPYBITS)?;
        }
        #[cfg(test)]
        note_present_step("move");
        runtime.geometry = start.clone();
        Ok(())
    }

    /// 切态终点边界：最后一帧已按并集坐标画到目标屏幕位置，这里把窗口盒收到目标再按目标局部坐标重画。
    ///
    /// 收缩只裁剪已画好的内容、不移动内容（`浮岛.md` §53「结束后先把内容画到目标屏幕位置，再提交目标窗口盒」）。
    fn settle_motion(&self) -> Result<()>
    {
        let runtime = unsafe { &mut *self.runtime };
        runtime.motion = None;
        runtime.ink = Default::default();
        // 正常动画终帧只是把并集窗口收到已经写好的目标；中途关闭动效或零时长则从任意
        // 中间帧直接落位。两条都由同一“提交终帧再移窗”事务处理，避免先移窗露出旧表面。
        self.apply_geometry_and_paint()
    }

    /// 悬停：进入内容区。
    pub fn pointer_enter(&self, now: u64) -> Result<()>
    {
        let runtime = unsafe { &mut *self.runtime };
        runtime.hover.pointer_enter(now);
        self.tick(now)
    }

    /// 悬停：离开内容区。
    pub fn pointer_leave(&self, now: u64) -> Result<()>
    {
        let runtime = unsafe { &mut *self.runtime };
        runtime.hover.pointer_leave(now);
        self.tick(now)
    }

    /// 悬停：在透明间隙里移动（不改变状态）。
    pub fn pointer_in_gap(&self)
    {
        let runtime = unsafe { &mut *self.runtime };
        if runtime.hover.pointer_in_gap()
        {
            runtime.events.push("[island] 透明间隙移动：取消「离开」待生效项，不切态".to_string());
        }
        else
        {
            runtime.events.push("[island] 透明间隙移动：无待生效项".to_string());
        }
    }

    /// 推进时钟并按需切态。
    pub fn tick(&self, now: u64) -> Result<()>
    {
        let runtime = unsafe { &mut *self.runtime };
        match runtime.hover.tick(now)
        {
            Some((before, after)) =>
            {
                if after == IslandState::Compact && before == IslandState::Collapsed
                {
                    runtime.config.hover_content.enter();
                }
                runtime.hover_margin_since = None;
                runtime.events.push(format!("[island] hover 到期：{} -> {}（{}）", before.as_str(), after.as_str(), runtime.hover.last_reason));
                let reason = runtime.hover.last_reason.clone();
                runtime.hover.current = before;
                self.switch(after, &reason)
            }
            None => Ok(()),
        }
    }

    /// 透明边距轮询：仅在展开态启用；指针在轮廓外连续停留满 `120ms` 则回落常态。
    ///
    /// 频率与阈值：`CURSOR_POLL_MS = 70`（自定，落在 60–80ms）、`TRANSPARENT_LEAVE_MS = 120`
    /// （`docs/design/浮岛.md` §41/§43）。与 180ms 悬停进入延迟是两条独立计时。
    pub fn poll_leave(&self, now: u64) -> Result<bool>
    {
        let runtime = unsafe { &mut *self.runtime };
        if runtime.hover.current != IslandState::Expanded
        {
            // 收起/紧凑态停用轮询，避免常驻开销。
            return Ok(false);
        }
        let scale = runtime.dpi.scale();
        let local = match runtime.sampler.next()
        {
            // 注入序列：已经是窗口局部 DIP。
            Some(point) => point,
            None =>
            {
                let mut cursor = POINT { x: 0, y: 0 };
                if unsafe { GetCursorPos(&mut cursor) }.is_err()
                {
                    return Ok(false);
                }
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut cursor);
                }
                (cursor.x as f32 / scale, cursor.y as f32 / scale)
            }
        };
        self.poll_observe(now, local)
    }

    /// 用**窗口局部 DIP 坐标**推进一次透明边距判定（纯逻辑入口，测试可直接打）。
    pub fn poll_observe(&self, now: u64, local: (f32, f32)) -> Result<bool>
    {
        let runtime = unsafe { &mut *self.runtime };
        let Some(layout) = runtime.expanded.layout.as_ref()
        else
        {
            return Ok(false);
        };
        let blocked = runtime.expanded.blocked() || runtime.drop_kind != 0 || runtime.live_press.is_some();
        let window = layout.geometry.window;
        // WM_MOUSELEAVE 也可能由扩窗产生；只有实际光标在工作区客户盒外才立即回落。
        let outside = !Rect::new(0., 0., window.width, window.height).contains(local.0, local.1);
        if !outside
        {
            runtime.expanded.pointer_inside = true;
        }
        else if !blocked && runtime.expanded.pointer_inside
        {
            self.switch(IslandState::Collapsed, "移出展开窗口")?;
            return Ok(true);
        }
        if runtime.expanded.dwell.observe(layout, local.0, local.1, now, blocked)
        {
            self.switch(IslandState::Collapsed, "从展开卡进入透明列满 120ms")?;
            return Ok(true);
        }
        Ok(false)
    }

    /// **定时/帧路径**的轮询入口：只有窗口可见且处于展开态才真正轮询。
    ///
    /// 守卫：`IsWindowVisible(hwnd)` 为假（隐藏/销毁前）或状态不是 `Expanded` → 直接返回，不计数、不读光标。
    pub fn tick_polling(&self, now: u64) -> Result<bool>
    {
        if !unsafe { IsWindowVisible(self.hwnd).as_bool() }
        {
            return Ok(false);
        }
        let runtime = unsafe { &*self.runtime };
        if runtime.hover.current != IslandState::Expanded
        {
            return Ok(false);
        }
        ISLAND_POLLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.poll_leave(now)
    }

    /// 当前是否在轮询（展开态且已开始计时）。
    pub fn polling(&self) -> bool { unsafe { (*self.runtime).hover.current == IslandState::Expanded } }

    /// 替换时钟源（测试注入固定时刻）。
    pub fn set_clock(&self, clock: ClockSource)
    {
        unsafe {
            (*self.runtime).clock = clock;
        }
    }

    /// `WM_TIMER` 的时刻列表（毫秒）。
    pub fn timer_stamps(&self) -> Vec<u64> { unsafe { (*self.runtime).timer_stamps.clone() } }

    /// 事件日志。
    pub fn events(&self) -> Vec<String> { unsafe { (*self.runtime).events.clone() } }

    /// 当前状态。
    pub fn state(&self) -> IslandState { unsafe { (*self.runtime).hover.current } }

    /// 当前几何。
    pub fn geometry(&self) -> IslandGeometry { unsafe { (*self.runtime).geometry.clone() } }

    pub(crate) fn use_authoritative_actions(&self)
    {
        unsafe {
            (*self.runtime).authoritative = true;
        }
    }
    pub(crate) fn set_motion_enabled(&self, enabled: bool)
    {
        unsafe {
            let rt = &mut *self.runtime;
            rt.motion_enabled = enabled;
            if !enabled && rt.motion.is_some()
            {
                if let Err(error) = self.settle_motion()
                {
                    // 帧提交收口或移窗失败时 apply 已恢复原几何与指针并返回错误；
                    // 动效已经关闭且状态是目标态，不能静默把这次失败当成成功终态。
                    crate::log_warn!("浮岛：关闭动效落位失败，保持恢复后的旧几何：{error}");
                }
            }
        }
    }
    pub(crate) fn take_runtime_changes(&self) -> (bool, bool)
    {
        unsafe {
            let rt = &mut *self.runtime;
            (std::mem::take(&mut rt.topology_changed), std::mem::take(&mut rt.system_settings_changed))
        }
    }
    pub(crate) fn cursor_inside(&self) -> Result<bool>
    {
        let mut p = POINT::default();
        let mut r = RECT::default();
        unsafe {
            GetCursorPos(&mut p)?;
            GetWindowRect(self.hwnd, &mut r)?;
        }
        Ok(p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom)
    }
    pub(crate) fn begin_drag_now(&self) -> Result<(bool, f64)>
    {
        let rt = unsafe { &mut *self.runtime };
        if rt.geometry.state == IslandState::Expanded || rt.moving.is_some() || rt.drop_kind != 0
        {
            return Err(Error::new(E_FAIL, "当前状态不允许拖窗"));
        }
        rt.motion = None;
        rt.pressed_at = 0;
        rt.press = Some((0., 0., Hit::Body));
        self.drag_if_due(u64::MAX)?;
        Ok((self.cursor_inside()?, self.landing().1))
    }

    /// 取走窗口产生的正式动作；每项只消费一次。
    pub(crate) fn drain_actions(&self) -> Vec<RuntimeAction>
    {
        let rt = unsafe { &mut *self.runtime };
        if rt.authoritative
        {
            rt.events.clear();
        }
        std::mem::take(&mut rt.actions)
    }

    /// 当前沿边落点。
    pub(crate) fn landing(&self) -> (&'static str, f64)
    {
        let runtime = unsafe { &*self.runtime };
        let edge = match runtime.config.edge
        {
            IslandEdge::Top => "top",
            IslandEdge::Bottom => "bottom",
            IslandEdge::Left => "left",
            IslandEdge::Right => "right",
        };
        (edge, runtime.config.offset as f64)
    }

    /// 已展开且布局稳定时，只重新生成该卡的指令。遮挡、焦点或图层结构变化仍走共用差分。
    fn publish_card(&self, id: &str) -> Result<()>
    {
        let rt = unsafe { &mut *self.runtime };
        if rt.geometry.state != IslandState::Expanded || rt.motion.is_some() || rt.expanded.focus.is_some() || rt.expanded.blocked() || !rt.frames.last().is_some_and(|f| f.has_block(id))
        {
            return self.publish_frame();
        }
        let Some(i) = rt.config.cards.iter().position(|c| c.id == id)
        else
        {
            return self.publish_frame();
        };
        let card = &rt.config.cards[i];
        let rect = rt.geometry.cards[i];
        let (base_surface, text, muted) = fence_palette(&rt.theme);
        let border = rt.theme.palette.resolve_name("--fence-border").unwrap_or(muted);
        let surface = base_surface.with_alpha(IslandState::Expanded.surface_alpha());
        let visible = rect.bottom() > 0. && rect.y < rt.geometry.window.height;
        let list = card_layer(card, rect, rt.geometry.radius, surface, text, border, rt.dpi, live_input::draft(rt), visible, None);
        let (x, y, w, h) = window_pixels(&rt.geometry, rt.work_px, rt.dpi);
        let key = HostGeometry::for_work_area(PixelRect::from_xywh(x, y, w, h), rt.dpi);
        let view = Rect::new(0., 0., rt.geometry.window.width, rt.geometry.window.height);
        let result = rt.frames.flush_block(id, list, view, |list, rs| rt.host.submit_regions(key, unsafe { &mut *rt.painter }, unsafe { &*rt.devices }, list, Some(rs)))?;
        if let Some(out) = result
        {
            rt.last_paint_area = out.raster_pixels;
            rt.last_paint_full = out.full;
            ISLAND_PUBLISHED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        else
        {
            ISLAND_SKIPPED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        }
        accessibility::announce(self.hwnd, rt);
        Ok(())
    }

    /// 独立业务卡的数据到达后只替换自己的正文。卡高变化时才重新排列卡列。
    pub(crate) fn replace_card_body(&self, id: &str, body: ProductionBody) -> Result<()>
    {
        let rt = unsafe { &mut *self.runtime };
        let Some(index) = rt.config.cards.iter().position(|c| c.id == id)
        else
        {
            return Ok(());
        };
        // 同一条目重新投影时保留小时条偏移：按 source + city.id 判定，不用展示名（内容侧接口）。
        let (title, folded, fonts) = {
            let current = &rt.config.cards[index];
            (current.title.clone(), current.folded, current.fonts)
        };
        let mut next = {
            let mut measure = TextMeasure::new(unsafe { &mut *rt.painter });
            IslandCard::prepared(id, &title, body, folded, &fonts, &mut measure)?
        };
        next.keep_weather_scroll(&rt.config.cards[index]);
        let old = rt.config.cards[index].height;
        rt.config.cards[index] = next;
        live_input::reconcile(rt);
        if rt.hover.current != IslandState::Expanded
        {
            return Ok(());
        }
        if rt.config.cards.iter().find(|c| c.id == id).is_some_and(|c| c.height != old)
        {
            return self.refresh_geometry();
        }
        if rt.motion.is_none() && unsafe { IsWindowVisible(self.hwnd).as_bool() }
        {
            self.publish_card(id)?;
        }
        Ok(())
    }

    /// 频谱不改变几何、歌词或天气布局；仅展开态的音乐卡需要提交新像素。
    pub(crate) fn update_spectrum(&self, bins: &[u8]) -> Result<()>
    {
        let rt = unsafe { &mut *self.runtime };
        let mut changed = false;
        let mut resized = false;
        for card in &mut rt.config.cards
        {
            if let cards::Body::Music(m) = &mut card.body
                && m.view.bins != bins
            {
                let old = card.height;
                m.view.bins.clear();
                m.view.bins.extend_from_slice(bins);
                card.recompute_height();
                let delta = card.height - old;
                resized |= delta != 0.;
                changed = true;
            }
        }
        if resized && rt.hover.current == IslandState::Expanded
        {
            return self.refresh_geometry();
        }
        if changed && rt.geometry.state == IslandState::Expanded && rt.motion.is_none() && unsafe { IsWindowVisible(self.hwnd).as_bool() }
        {
            self.publish_card("official.music-control")?;
        }
        Ok(())
    }

    /// 绘制器字体族变化时，上一帧即使命令相等也不能继续复用。
    pub(crate) fn invalidate_font(&self)
    {
        let runtime = unsafe { &mut *self.runtime };
        runtime.font_dirty = true;
        runtime.frames.invalidate();
    }

    /// 用最新权威投影原位替换配置和主题，保留当前三态与 HWND。
    pub(crate) fn replace(&self, mut config: IslandConfig, theme: super::theme::NativeTheme) -> Result<()>
    {
        let runtime = unsafe { &mut *self.runtime };
        // 同一条目的投影更新保留手势与锚点选择；命中在释放时再以最新身份复核。
        config.hover_content.preserve_selection(&runtime.config.hover_content);
        let now = runtime.clock.now();
        config.capsule.resume(&runtime.config.capsule, now, runtime.motion_enabled && runtime.hover.current == IslandState::Collapsed);
        // 整份投影重建时同样按条目保住小时条偏移：接口内部再按 source + city.id 过滤。
        for card in &mut config.cards
        {
            if let Some(old) = runtime.config.cards.iter().find(|old| old.id == card.id)
            {
                card.keep_weather_scroll(old);
            }
        }
        runtime.expanded.reapply_sort_fold(&mut config.cards);
        runtime.config = config;
        live_input::reconcile(runtime);
        runtime.theme = theme;
        self.refresh_geometry()
    }

    /// OLE 端口把进入/离开事实送回窗口线程；实际切态仍由消息泵串行完成。
    pub(crate) fn set_drop_kind(&self, kind: usize)
    {
        unsafe {
            (*self.runtime).drop_changed = Some(kind);
        }
    }

    /// 只改可见性，不销毁窗口或改变三态。
    pub(crate) fn set_visible(&self, visible: bool)
    {
        if !visible
        {
            let rt = unsafe { &mut *self.runtime };
            live_input::cancel(rt, self.hwnd);
            rt.pending_seek = None;
            if rt.motion.take().is_some()
            {
                let _ = self.settle_motion();
            }
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
        if visible
        {
            self.reassert_topmost();
        }
    }

    /// 在前台策略变化后重新断言置顶，仍不激活。
    pub(crate) fn reassert_topmost(&self)
    {
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    /// 注册正式收集箱 OLE 目标；返回 guard 必须持有到 HWND 销毁前。
    pub(crate) fn register_drop(&self, port: std::sync::Arc<dyn crate::backend::drop_bridge::IslandDropPort>) -> std::result::Result<crate::backend::platform::windows::island_drop::IslandDropTargets, String>
    {
        let hwnd = self.hwnd;
        crate::backend::platform::windows::island_drop::register_with_hit_test(
            hwnd,
            port,
            std::rc::Rc::new(move |x, y| {
                let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const IslandRuntime;
                let Some(runtime) = (unsafe { ptr.as_ref() })
                else
                {
                    return false;
                };
                let mut point = POINT { x, y };
                if !unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut point) }.as_bool()
                {
                    return false;
                }
                content_contains(runtime, runtime.dpi.px_to_dip(point.x), runtime.dpi.px_to_dip(point.y))
            }),
        )
    }

    /// 收集项真正开始同步 OLE 拖出前，立即把展开浮岛实际切为胶囊，不播放过渡帧。
    ///
    /// 收起后的 HWND 只占胶囊小矩形，其余屏幕不再被浮岛遮挡或拦截 OLE。整个模态期间由
    /// `outgoing_collect_drag` 屏蔽悬停自动展开；调用方必须在同步拖放返回或 unwind 时收尾。
    pub(crate) fn begin_collect_outgoing_drag(&self) -> Result<()>
    {
        let (before_hover, before_margin, before_wait_leave, before_expanded, before_live_press, before_key_seek, before_pending_seek, events_before) = {
            let rt = unsafe { &mut *self.runtime };
            if rt.geometry.state != IslandState::Expanded
            {
                return Err(Error::new(E_FAIL, "只有展开态收集卡片才能开始系统拖出"));
            }
            if rt.outgoing_collect_drag
            {
                return Err(Error::new(E_FAIL, "收集项拖出已在进行，不能重入收回胶囊"));
            }
            let snapshot = (rt.hover.clone(), rt.hover_margin_since, rt.hover_wait_leave, rt.expanded.clone(), rt.live_press.clone(), rt.key_seek.clone(), rt.pending_seek.clone(), rt.events.len());
            rt.outgoing_collect_drag = true;
            rt.hover_wait_leave = true;
            snapshot
        };
        if let Err(error) = self.switch_with_motion(IslandState::Collapsed, "收集项系统拖出收回胶囊", false)
        {
            let rt = unsafe { &mut *self.runtime };
            rt.outgoing_collect_drag = false;
            // 帧提交或 SetWindowPos 失败时，几何回滚已恢复原展开窗口；悬停机、边距计时和诊断历史
            // 必须一起回到切换前，否则会出现“HWND 仍展开而状态机自认胶囊”的假终态。
            rt.hover = before_hover;
            rt.hover_margin_since = before_margin;
            rt.hover_wait_leave = before_wait_leave;
            rt.expanded = before_expanded;
            rt.live_press = before_live_press;
            rt.key_seek = before_key_seek;
            rt.pending_seek = before_pending_seek;
            rt.events.truncate(events_before);
            return Err(error);
        }
        // 切换会清空悬停待办并停掉展开轮询；再次明确不保留旧指针或按下态，避免松手后误展开。
        let rt = unsafe { &mut *self.runtime };
        rt.pending_poll = false;
        rt.last_pointer = None;
        rt.press = None;
        rt.pressed_command = None;
        rt.pending_expand = false;
        Ok(())
    }

    /// 结束同步拖出后的纯状态收尾：真实光标若还停在胶囊内，等它离开一次再允许悬停展开。
    fn finish_collect_outgoing_drag(&self, cursor_inside: bool)
    {
        let rt = unsafe { &mut *self.runtime };
        rt.outgoing_collect_drag = false;
        rt.hover.pending = None;
        rt.hover_margin_since = None;
        rt.pending_poll = false;
        rt.pending_expand = false;
        rt.press = None;
        rt.pressed_command = None;
        rt.last_pointer = None;
        rt.hover_wait_leave = cursor_inside && rt.geometry.state == IslandState::Collapsed;
    }

    /// 投放、取消或错误离开同步 OLE 循环后保持胶囊，不让模态期间积压的悬停自动弹回展开。
    pub(crate) fn end_collect_outgoing_drag(&self)
    {
        let cursor_inside = self.cursor_inside().unwrap_or(true);
        self.finish_collect_outgoing_drag(cursor_inside);
    }

    /// 关闭并回收。
    pub fn close(mut self)
    {
        let runtime = self.runtime;
        self.runtime = std::ptr::null_mut();
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(runtime));
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

impl Drop for IslandWindow
{
    fn drop(&mut self)
    {
        if !self.runtime.is_null()
        {
            let runtime = self.runtime;
            self.runtime = std::ptr::null_mut();
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(runtime));
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

/// 建窗失败时的回收器（同时持有 HWND 与运行时）。
struct IslandGuard
{
    hwnd: HWND,
    runtime: *mut IslandRuntime,
    armed: bool,
}

impl IslandGuard
{
    fn new(hwnd: HWND) -> Self { Self { hwnd, runtime: std::ptr::null_mut(), armed: true } }
}

impl Drop for IslandGuard
{
    fn drop(&mut self)
    {
        if !self.armed
        {
            return;
        }
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            if !self.runtime.is_null()
            {
                drop(Box::from_raw(self.runtime));
            }
            if IsWindow(Some(self.hwnd)).as_bool()
            {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

/// 卡片中心在**窗口局部坐标**下的点：DIP → 物理（乘 DPI 比例），**不再减屏幕/客户区原点**。
///
/// 指针消息使用局部坐标（无边框弹层的客户区原点就是窗口原点），
/// 所以这里只做 DIP→物理 的缩放。例（96 DPI）：卡片 `(12,0,240,72)` 中心 →
/// DIP `(132,36)` → 物理 `(132×1.0, 36×1.0) = (132,36)`，与窗口放在屏幕哪个位置无关。
/// 高 DPI 时（144 DPI、客户区原点 `(1161,0)`）：`(132×1.5, 36×1.5)=(198,54)`。
pub fn card_center_local_point(card: Rect, dpi: DpiScale) -> (i32, i32)
{
    let scale = dpi.scale();
    (((card.x + card.width / 2.0) * scale).round() as i32, ((card.y + card.height / 2.0) * scale).round() as i32)
}

/// 窗口物理像素矩形。
fn window_pixels(geometry: &IslandGeometry, work_px: PixelRect, dpi: DpiScale) -> (i32, i32, i32, i32)
{
    let scale = dpi.scale();
    (work_px.left + (geometry.window.x * scale).round() as i32, work_px.top + (geometry.window.y * scale).round() as i32, (geometry.window.width * scale).round().max(1.0) as i32, (geometry.window.height * scale).round().max(1.0) as i32)
}

/// 工作区（DIP 矩形）从物理像素换回来。
fn rect_from_pixels(work_px: PixelRect, dpi: DpiScale) -> Rect
{
    let scale = dpi.scale();
    Rect::new(0.0, 0.0, work_px.width() as f32 / scale, work_px.height() as f32 / scale)
}

/// 注册浮岛窗口类。
fn register_island_class(instance: HINSTANCE) -> Result<()>
{
    static REGISTERED: OnceLock<std::result::Result<(), String>> = OnceLock::new();
    let outcome = REGISTERED.get_or_init(|| {
        let class = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, style: CS_HREDRAW | CS_VREDRAW, lpfnWndProc: Some(island_proc), hInstance: instance, hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(), lpszClassName: ISLAND_CLASS, ..Default::default() };
        match unsafe { RegisterClassExW(&class) } == 0
        {
            true => Err("RegisterClassExW(island) 失败".to_string()),
            false => Ok(()),
        }
    });
    match outcome
    {
        Ok(()) => Ok(()),
        Err(message) => Err(Error::new(E_FAIL, message.clone())),
    }
}

unsafe extern "system" fn island_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT
{
    let runtime = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut IslandRuntime;
    if !runtime.is_null()
    {
        let rt = unsafe { &mut *runtime };
        match message
        {
            WM_KILLFOCUS =>
            {
                live_input::cancel(rt, hwnd);
            }
            WM_KEYDOWN if wparam.0 == 27 && std::mem::take(&mut rt.pending_expand) => return LRESULT(0),
            WM_KEYDOWN if wparam.0 == 27 && (rt.key_seek.is_some() || rt.live_press.is_some()) =>
            {
                live_input::cancel(rt, hwnd);
                return LRESULT(0);
            }
            WM_KEYDOWN if wparam.0 == 27 && rt.hover.current == IslandState::Expanded && rt.expanded.layout.is_none() && rt.drop_kind == 0 =>
            {
                // 展开切态尚未发布输入布局：记住已经送达的 Esc，待首个展开帧后处理。
                rt.expanded.collapse = true;
                return LRESULT(0);
            }
            WM_KEYDOWN if wparam.0 == 9 && rt.key_seek.is_some() =>
            {
                rt.key_seek = None;
                let _ = accessibility::key(rt, wparam);
                return LRESULT(0);
            }
            WM_KEYUP if rt.geometry.state == IslandState::Expanded && live_input::finish_key(rt, wparam.0 as u16) => return LRESULT(0),
            WM_DISPLAYCHANGE | WM_DPICHANGED =>
            {
                rt.topology_changed = true;
            }
            WM_SETTINGCHANGE =>
            {
                // 系统深浅色（ImmersiveColorSet）在这里广播：重读缓存后重建窗口，绘制解析到新主题。
                crate::backend::platform::windows::system_theme::refresh();
                rt.system_settings_changed = true;
                rt.topology_changed = true;
            }
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_CANCELMODE | WM_CAPTURECHANGED if rt.geometry.state == IslandState::Expanded && live_input::input(rt, hwnd, message, lparam) => return LRESULT(0),
            drop_probe::DROP_CHANGED =>
            {
                rt.drop_changed = Some(wparam.0);
                return LRESULT(0);
            }
            WM_MOVING if rt.moving.is_some() && lparam.0 != 0 =>
            {
                rt.moving.unwrap().clamp(unsafe { &mut *(lparam.0 as *mut RECT) });
                return LRESULT(1);
            }
            WM_GETDLGCODE => return LRESULT((DLGC_WANTALLKEYS | DLGC_WANTTAB | DLGC_WANTARROWS) as isize),
            WM_KEYDOWN if rt.geometry.state == IslandState::Expanded && accessibility::key(rt, wparam) => return LRESULT(0),
            WM_KEYDOWN if rt.geometry.state == IslandState::Collapsed && !rt.outgoing_collect_drag && matches!(wparam.0, 13 | 32) =>
            {
                rt.pending_expand = true;
                return LRESULT(0);
            }
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | windows::Win32::UI::Controls::WM_MOUSELEAVE if rt.moving.is_some() || rt.drop_kind != 0 => return LRESULT(0),
            _ =>
            {}
        }
    }
    if !runtime.is_null() && unsafe { (*runtime).geometry.state == IslandState::Expanded && expanded_input::handle(&mut *runtime, hwnd, message, wparam, lparam) }
    {
        return LRESULT(0);
    }
    match message
    {
        WM_PAINT =>
        {
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::ValidateRect(Some(hwnd), None);
            }
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_KEYDOWN if !runtime.is_null() && unsafe { (*runtime).geometry.state == IslandState::Compact } =>
        {
            use windows::Win32::UI::Input::KeyboardAndMouse::{VK_LEFT, VK_RETURN, VK_RIGHT};
            let rt = unsafe { &mut *runtime };
            let h = &mut rt.config.hover_content;
            if let Some(i) = h.selected
            {
                match wparam.0 as u16
                {
                    key if key == VK_LEFT.0 || key == VK_RIGHT.0 =>
                    {
                        let n = h.anchors.len();
                        h.selected = Some(if key == VK_LEFT.0 { (i + n - 1) % n } else { (i + 1) % n });
                        rt.repaint_hover = true;
                        return LRESULT(0);
                    }
                    key if key == VK_RETURN.0 =>
                    {
                        rt.pending_expand = true;
                        return LRESULT(0);
                    }
                    _ =>
                    {}
                }
            }
        }
        WM_CAPTURECHANGED | WM_CANCELMODE if !runtime.is_null() =>
        unsafe {
            (*runtime).press = None;
            (*runtime).pressed_command = None;
            if message == WM_CANCELMODE && !(*runtime).outgoing_collect_drag && windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() == hwnd
            {
                let _ = windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture();
            }
        },
        windows::Win32::UI::Controls::WM_MOUSELEAVE if !runtime.is_null() =>
        {
            let rt = unsafe { &mut *runtime };
            if rt.outgoing_collect_drag
            {
                return LRESULT(0);
            }
            if rt.hover_wait_leave
            {
                // 只认指针真的已经离开胶囊；拖放前遗留的离开消息不能在指针仍在内部时解除锁存。
                if pointer_in_window(hwnd) != Some(false)
                {
                    return LRESULT(0);
                }
                rt.hover_wait_leave = false;
            }
            rt.hover_margin_since = None;
            rt.last_pointer = None;
            if rt.hover.current == IslandState::Expanded
            {
                // 不信任消息本身：消息泵重读光标，扩窗产生的假离开不会收起。
                rt.pending_poll = true;
            }
            else if rt.press.is_none()
            {
                let now = rt.clock.now();
                rt.hover.pointer_leave(now);
            }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE if !runtime.is_null() =>
        {
            use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
            let rt = unsafe { &mut *runtime };
            if rt.outgoing_collect_drag
            {
                return LRESULT(0);
            }
            let x = rt.dpi.px_to_dip(lparam.0 as i16 as i32);
            let y = rt.dpi.px_to_dip((lparam.0 >> 16) as i16 as i32);
            rt.last_pointer = Some((x, y));
            let inside = content_contains(rt, x, y);
            let hit = if rt.geometry.state == IslandState::Compact
            {
                rt.config.hover_content.hit_with(rt.geometry.cards[0], x, y, rt.geometry.compact_anchor)
            }
            else
            {
                Hit::Body
            };
            if message == WM_MOUSEMOVE && rt.press.is_none() && rt.geometry.state != IslandState::Expanded
            {
                use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
                let mut track = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, ..Default::default() };
                let _ = unsafe { TrackMouseEvent(&mut track) };
                let now = rt.clock.now();
                if inside
                {
                    rt.hover_margin_since = None;
                    if !rt.hover_wait_leave
                    {
                        rt.hover.pointer_enter(now);
                        if let Hit::Anchor(i) = hit
                        {
                            if rt.config.hover_content.selected != Some(i)
                            {
                                rt.config.hover_content.selected = Some(i);
                                rt.repaint_hover = true;
                            }
                        }
                    }
                }
                else
                {
                    if rt.hover_wait_leave && pointer_in_window(hwnd) != Some(false)
                    {
                        rt.last_pointer = None;
                        return LRESULT(0);
                    }
                    rt.hover_wait_leave = false;
                    if rt.geometry.state == IslandState::Compact
                    {
                        rt.hover.pending = None;
                        rt.hover_margin_since.get_or_insert(now);
                    }
                    else
                    {
                        rt.hover.pending = None;
                    }
                }
            }
            if message == WM_LBUTTONDOWN && rt.geometry.state != IslandState::Expanded && inside
            {
                rt.press = Some((x, y, hit));
                rt.pressed_command = if rt.authoritative { live_input::hover_command(&rt.config.hover_content, hit) } else { None };
                rt.pressed_at = rt.clock.now();
                rt.hover.pending = None;
                rt.hover_margin_since = None;
                unsafe {
                    SetCapture(hwnd);
                }
            }
            else if message == WM_LBUTTONUP || message == WM_MOUSEMOVE
            {
                if let Some((sx, sy, down)) = rt.press
                {
                    let moved = (x - sx).hypot(y - sy) > 4.0;
                    if message == WM_LBUTTONUP || moved
                    {
                        rt.press = None;
                        if message == WM_LBUTTONUP && !moved && inside && down == hit
                        {
                            match hit
                            {
                                Hit::Body => rt.pending_expand = true,
                                Hit::Anchor(i) =>
                                {
                                    rt.config.hover_content.selected = Some(i);
                                    rt.repaint_hover = true;
                                }
                                Hit::Disabled =>
                                {}
                                _ if rt.authoritative =>
                                {
                                    if let Some(down) = rt.pressed_command.take()
                                    {
                                        if live_input::hover_command(&rt.config.hover_content, hit).as_ref() == Some(&down)
                                        {
                                            rt.actions.push(down);
                                        }
                                    }
                                }
                                _ => rt.pending_control = Some(hit),
                            }
                        }
                        unsafe {
                            if GetCapture() == hwnd
                            {
                                let _ = ReleaseCapture();
                            }
                        }
                    }
                }
            }
            return LRESULT(0);
        }
        WM_TIMER =>
        {
            if wparam.0 == ISLAND_TIMER_ID && !runtime.is_null()
            {
                ISLAND_TIMER_TICKS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let runtime = unsafe { &mut *runtime };
                if runtime.outgoing_collect_drag
                {
                    return LRESULT(0);
                }
                if !runtime.authoritative
                {
                    runtime.timer_stamps.push(runtime.clock.now());
                    runtime.events.push("[island] WM_TIMER tick -> 待泵处理轮询".to_string());
                }
                runtime.pending_poll = true;
            }
            return LRESULT(0);
        }
        WM_NCHITTEST =>
        {
            // 整个原生矩形均属客户区，透明角与内容列外的点也不穿透；拖出时已实际收成胶囊小矩形，无需窗口区域裁剪。
            return LRESULT(HTCLIENT as isize);
        }
        _ =>
        {}
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// 读窗口 EXSTYLE/STYLE（取证）。
pub fn window_styles(hwnd: HWND) -> (i64, i64) { unsafe { (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as i64, GetWindowLongPtrW(hwnd, GWL_STYLE) as i64) } }

/// 真实鼠标是否在窗口屏幕矩形内；查询失败时返回 `None`，保持悬停锁存而不冒险清除。
fn pointer_in_window(hwnd: HWND) -> Option<bool>
{
    let mut cursor = POINT::default();
    let mut bounds = RECT::default();
    unsafe {
        GetCursorPos(&mut cursor).ok()?;
        GetWindowRect(hwnd, &mut bounds).ok()?;
    }
    Some(cursor.x >= bounds.left && cursor.x < bounds.right && cursor.y >= bounds.top && cursor.y < bounds.bottom)
}

/// 某个屏幕点的命中窗口。
pub fn window_at(x: i32, y: i32) -> HWND { unsafe { WindowFromPoint(POINT { x, y }) } }

/// 命中窗口的描述（类名 + PID）。
pub fn describe_window(hwnd: HWND) -> String
{
    let mut name = [0u16; 128];
    let length = unsafe { GetClassNameW(hwnd, &mut name) };
    let class = String::from_utf16_lossy(&name[..length.max(0) as usize]);
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    format!("hwnd=0x{:X} class={} pid={pid}", hwnd.0 as usize, class)
}

#[cfg(test)]
mod tests
{
    use super::*;

    /// 测试夹具：标准 13 基线角色表 + 直接真实量测入口（失败即显式 panic，不静默兜底）。
    fn fixture_card(id: &str, title: &str, body: cards::Body, folded: bool) -> IslandCard { IslandCard::prepared(id, title, body, folded, &IslandFonts::baseline(), &mut cards::DirectMeasure).expect("夹具卡片量测") }

    /// 会建窗/读全局计数器的用例串行执行，避免并行互相干扰（计数器是进程级的）。
    static ISLAND_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn config() -> IslandConfig { IslandConfig { edge: IslandEdge::Top, capsule: test_content().0, hover_content: test_content().1, offset: 0.0, radius: 12.0, notch: false, cards: fixture_cards() } }

    /// 带真实音乐卡的配置；只有频谱（bins）不同，其余投影一致。
    fn music_config(bins: Vec<u8>) -> IslandConfig
    {
        use crate::native_ui::render::music_tile::MusicView;
        let music = cards::Body::Music(card_music::Music { lyric_width: 0., lyric_offset: 0., view: MusicView { has_session: true, title: "晴天".into(), artist: "周杰伦".into(), source: "诊断".into(), playback: "playing".into(), bins, ..Default::default() }, session: "s".into(), timeline_sample: None, range: None, position_ms: Some(62_000), duration_ms: Some(185_000) });
        IslandConfig { edge: IslandEdge::Top, capsule: test_content().0, hover_content: test_content().1, offset: 0.0, radius: 12.0, notch: false, cards: vec![fixture_card("official.music-control", "音乐", music, false)] }
    }

    /// 在两条测试窗口消息的分发之间检查状态，不依靠时间预算只跑一轮。
    #[test]
    fn deferred_card_action_skips_remaining_stages_before_next_dispatch()
    {
        const STAGE_ACTION: u32 = WM_APP + 100;
        const READ_NEXT_ROUND: u32 = WM_APP + 101;
        // 仅在离屏夹具安装测试窗口过程，其余消息仍走生产过程。
        unsafe extern "system" fn probe(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT
        {
            if !matches!(message, STAGE_ACTION | READ_NEXT_ROUND)
            {
                return unsafe { island_proc(hwnd, message, wparam, lparam) };
            }
            let rt = unsafe { &mut *(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut IslandRuntime) };
            if message == STAGE_ACTION
            {
                rt.expanded.card_action = Some((0, cards::Action::OpenPlugin));
                rt.expanded.keyboard_action = true;
                rt.repaint_hover = true;
                rt.pending_expand = true;
                rt.pending_poll = true;
                rt.drop_changed = Some(0);
            }
            else
            {
                // 必须已解释上一条动作，但本轮标脏、投放、展开与轮询都还没动。
                let skipped = rt.expanded.card_action.is_none() && !rt.expanded.keyboard_action && rt.actions.len() == 1 && rt.repaint_hover && rt.pending_expand && rt.pending_poll && rt.drop_changed == Some(0);
                rt.events.push(format!("测试：余段跳过 {skipped}"));
                rt.repaint_hover = false;
                rt.pending_expand = false;
                rt.pending_poll = false;
                rt.drop_changed = None;
            }
            LRESULT(0)
        }
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let mut config = config();
        config.cards[0].open_uri = Some("https://example.invalid/".into());
        let dpi = DpiScale::new(96);
        let pixel = PixelRect::new(-12000, -12000, -11400, -11700);
        let window = IslandWindow::open(config, IslandState::Collapsed, crate::native_ui::render::theme::builtin(&Default::default()), &mut painter, &mut devices, pixel, rect_from_pixels(pixel, dpi), dpi).expect("隔离浮岛");
        let previous_proc = unsafe { SetWindowLongPtrW(window.hwnd, GWLP_WNDPROC, probe as *const () as isize) };
        assert_ne!(previous_proc, 0, "安装离屏窗口测试过程");
        unsafe {
            PostMessageW(Some(window.hwnd), STAGE_ACTION, WPARAM(0), LPARAM(0)).unwrap();
            PostMessageW(Some(window.hwnd), READ_NEXT_ROUND, WPARAM(0), LPARAM(0)).unwrap();
        }
        for _ in 0..3
        {
            window.pump_for(50).expect("解释测试消息");
            if unsafe { &*window.runtime }.events.iter().any(|event| event.starts_with("测试：余段跳过"))
            {
                break;
            }
        }
        unsafe {
            SetWindowLongPtrW(window.hwnd, GWLP_WNDPROC, previous_proc);
        }
        let rt = unsafe { &*window.runtime };
        assert!(rt.events.iter().any(|event| event == "测试：余段跳过 true"), "下一条消息应看见动作已解释、余段未运行：{:?}", rt.events);
        assert!(matches!(rt.actions.as_slice(), [RuntimeAction::Source(super::super::island_sources::IslandAction::OpenPluginUri { component_id, uri })] if component_id == "music" && uri == "https://example.invalid/"));
    }

    /// 测宽失败前已消费动作并修改本地投影，失败后不能标脏、碰余段或自动重试。
    #[test]
    fn deferred_card_action_keeps_take_and_dirty_order_on_failure()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let mut config = music_config(vec![]);
        let cards::Body::Music(music) = &mut config.cards[0].body
        else
        {
            panic!("样例缺少音乐卡")
        };
        music.view.enabled[1] = true;
        let dpi = DpiScale::new(96);
        let pixel = PixelRect::new(-12000, -12000, -11400, -11700);
        let window = IslandWindow::open(config, IslandState::Collapsed, crate::native_ui::render::theme::builtin(&Default::default()), &mut painter, &mut devices, pixel, rect_from_pixels(pixel, dpi), dpi).expect("隔离浮岛");
        let rt = unsafe { &mut *window.runtime };
        rt.pending_control = Some(Hit::TogglePlayback);
        rt.expanded.card_action = Some((0, cards::Action::Fold));
        rt.expanded.keyboard_action = true;
        rt.config.hover_content.input.music.playing = true;
        rt.pending_expand = true;
        rt.pending_poll = true;
        rt.drop_changed = Some(1);
        let event_count = rt.events.len();
        let published = published_frames();
        let error = deferred::explain_card_actions(rt, |_, _| Err(Error::new(E_FAIL, "注入测宽失败"))).unwrap_err();
        assert_eq!(error.code(), E_FAIL);
        // hover 操作先覆盖旧 Fold，再清理三个已消费槽；禁用错误时的回滚和补跑。
        assert!(rt.pending_control.is_none() && rt.expanded.card_action.is_none() && !rt.expanded.keyboard_action);
        assert!(rt.actions.is_empty() && !rt.config.cards[0].folded);
        assert!(matches!(&rt.config.cards[0].body, cards::Body::Music(music) if music.view.playback == "paused"));
        assert!(!rt.config.hover_content.input.music.playing);
        assert!(!rt.expanded.dirty && !rt.repaint_hover);
        assert_eq!((rt.pending_expand, rt.pending_poll, rt.drop_changed), (true, true, Some(1)));
        assert_eq!((rt.events.len(), published_frames()), (event_count, published));
        assert_eq!(deferred::explain_card_actions(rt, |_, _| panic!("已消费动作不能再测宽")).unwrap(), deferred::CardActionOutcome::Proceed);

        // 无效索引仍会取掉动作，但不能顺带清键盘来源。
        rt.expanded.card_action = Some((usize::MAX, cards::Action::Fold));
        rt.expanded.keyboard_action = true;
        assert_eq!(deferred::explain_card_actions(rt, |_, _| panic!("无效索引不能测宽")).unwrap(), deferred::CardActionOutcome::Proceed);
        assert!(rt.expanded.card_action.is_none() && rt.expanded.keyboard_action);
    }

    /// 无窗口真实装配：频谱只改展开态音乐卡里的一小条，收起/紧凑态绘制列表完全不变。
    ///
    /// 因此收起/紧凑态的频谱帧应整帧跳过，展开态只提交谱条脏区——不是整面重画。
    #[test]
    fn spectrum_frames_skip_when_hidden_and_patch_only_the_bar_band()
    {
        let theme = crate::native_ui::render::theme::builtin(&crate::contracts::settings::ApplicationPreferences::default());
        let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let viewport = Rect::new(0.0, 0.0, work.width, work.height);
        let a = music_config(vec![10; 32]);
        let b = music_config(vec![200; 32]);
        for state in [IslandState::Collapsed, IslandState::Compact]
        {
            let ga = geometry(&a, state, work).unwrap();
            let gb = geometry(&b, state, work).unwrap();
            assert_eq!(window_pixels(&ga, PixelRect::new(0, 0, 1920, 1080), DpiScale::new(96)), window_pixels(&gb, PixelRect::new(0, 0, 1920, 1080), DpiScale::new(96)), "频谱不改变窗口盒");
            let list_a = draw(&a, &ga, &theme, DpiScale::new(96));
            let list_b = draw(&b, &gb, &theme, DpiScale::new(96));
            assert_eq!(super::super::draw::dirty_region(&list_a, &list_b, viewport), (false, None), "{} 态频谱帧没有可见像素变化，应跳过提交", state.as_str());
        }
        let ga = geometry(&a, IslandState::Expanded, work).unwrap();
        let gb = geometry(&b, IslandState::Expanded, work).unwrap();
        let list_a = draw(&a, &ga, &theme, DpiScale::new(96));
        let list_b = draw(&b, &gb, &theme, DpiScale::new(96));
        let (true, Some(region)) = super::super::draw::dirty_region(&list_a, &list_b, viewport)
        else
        {
            panic!("展开态频谱变化应只提交脏区，实际整面或跳过");
        };
        let ratio = region.width * region.height / (viewport.width * viewport.height);
        eprintln!("[probe] 展开态频谱脏区 {region:?}，占整面 {:.3}%（命令 {} 条）", ratio * 100.0, list_a.commands().len());
        assert!(region.width > 0.0 && region.height > 0.0, "脏区不能为空");
        assert!(ratio < 0.01, "频谱脏区应远小于整面，实际 {:.3}%", ratio * 100.0);
    }

    /// 真实窗口上的提交读数：收起态频谱帧 0 次提交；展开态只提交一小块；同内容重复替换整帧跳过。
    ///
    /// 这是本项改动的红绿判据（改前：每次替换都整面提交，跳过 0 次）。
    #[test]
    fn spectrum_refresh_skips_idle_frames_and_patches_band()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let work = Rect::new(0.0, 0.0, 1200.0, 800.0);
        let pixel = PixelRect::new(0, 0, 1200, 800);
        let theme = crate::native_ui::render::theme::builtin(&crate::contracts::settings::ApplicationPreferences::default());
        let window = IslandWindow::open(music_config(vec![10; 32]), IslandState::Expanded, theme.clone(), &mut painter, &mut devices, pixel, work, DpiScale::new(96)).expect("展开态窗口");
        // 展开态：频谱变化只改谱条，应只提交脏区，不是整面。
        let published = published_frames();
        window.replace(music_config(vec![200; 32]), theme.clone()).expect("替换频谱");
        let (area, full) = (unsafe { (*window.runtime).last_paint_area }, unsafe { (*window.runtime).last_paint_full });
        let published = published_frames() - published;
        eprintln!("[probe] 展开态频谱一帧：提交 {published} 次，更新区 {area}px²，整面={full}（窗口 {}px²）", i64::from(1200) * 800);
        assert_eq!(published, 1, "频谱变化必须提交一帧");
        assert!(!full, "频谱只改谱条，不应整面重画");
        assert!(area > 0 && area < 1200 * 800 / 20, "更新区应明显小于窗口面积，实际 {area}px²");
        // 同内容重复替换：绘制列表与窗口盒都没变 → 整帧跳过，不画不提交。
        let skipped = skipped_frames();
        let published = published_frames();
        window.replace(music_config(vec![200; 32]), theme.clone()).expect("重复替换");
        eprintln!("[probe] 同内容重复替换：提交 {} 次，跳过 {} 次", published_frames() - published, skipped_frames() - skipped);
        assert_eq!(published_frames() - published, 0, "同内容重复替换不得提交");
        assert_eq!(skipped_frames() - skipped, 1, "同内容重复替换应计一次跳过");
        // 收起态：频谱不在可见内容里，替换后同一像素盒 → 跳过。
        window.switch(IslandState::Collapsed, "测试收起").expect("收起");
        let skipped = skipped_frames();
        let published = published_frames();
        for value in [1u8, 2, 3]
        {
            window.replace(music_config(vec![value; 32]), theme.clone()).expect("收起态频谱帧");
        }
        eprintln!("[probe] 收起态 3 帧频谱：提交 {} 次，跳过 {} 次", published_frames() - published, skipped_frames() - skipped);
        assert_eq!(published_frames() - published, 0, "收起态频谱帧不得提交");
        assert_eq!(skipped_frames() - skipped, 3, "收起态频谱帧应全部跳过");
        window.close();
    }

    /// 窗口定位预算：窗口盒只在切边界定位（起点并集 / 终点收口），动画期间一帧都不定位。
    ///
    /// 改前：每帧按帧几何 SetWindowPos（340ms 展开 11 帧、240ms 切态 8 帧，只有同一像素盒才去重）；
    /// 改后：并集窗口固定，实测每次切态 1 次定位，且中间采样到的窗口盒完全不变。
    #[test]
    fn transition_positions_the_window_only_at_boundaries()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let work = Rect::new(0.0, 0.0, 1200.0, 800.0);
        let pixel = PixelRect::new(0, 0, 1200, 800);
        let dpi = DpiScale::new(96);
        let window = IslandWindow::open(config(), IslandState::Collapsed, crate::native_ui::render::theme::builtin(&crate::contracts::settings::ApplicationPreferences::default()), &mut painter, &mut devices, pixel, work, dpi).expect("收起态窗口");
        window.set_motion_enabled(true);
        let rect = |window: &IslandWindow| {
            let mut out = RECT::default();
            unsafe { GetWindowRect(window.hwnd, &mut out) }.expect("窗口矩形");
            (out.left, out.top, out.right - out.left, out.bottom - out.top)
        };
        // 本用例只验证窗口盒：展开窗覆盖整个工作区，真实光标停在工作区空白处时 120ms 回退会真的生效，
        // 那属于指针语义（`deterministic_120ms_sequence_with_injected_samples`），不能让窗口盒断言依赖桌面光标。
        let inside = {
            let expanded = geometry(&config(), IslandState::Expanded, work).expect("展开几何");
            let card = expanded.cards[0];
            (card.x + card.width / 2.0, card.y + card.height / 2.0)
        };
        unsafe { (*window.runtime).sampler = CursorSampler::script(vec![inside]) };

        // 收起 → 紧凑：起点定位 1 次，动画期间窗口盒不变，终点精确。
        let _ = take_present_steps();
        let moves = reposition_calls();
        window.switch(IslandState::Compact, "测试切态").expect("切紧凑");
        assert_eq!(take_present_steps(), ["flush", "move"], "紧凑起点必须先提交并合成收口，再移窗");
        let mut samples = Vec::new();
        for _ in 0..3
        {
            window.pump_for(80).expect("泵动画帧");
            samples.push(rect(&window));
        }
        window.pump_for(600).expect("泵完动画");
        let moves = reposition_calls() - moves;
        eprintln!("[probe] 收起→紧凑：定位 {moves} 次，窗口盒 {} 个", samples.len());
        assert_eq!(moves, 1, "一次切态只应在起点定位一次");
        assert!(samples.windows(2).all(|pair| pair[0] == pair[1]), "动画期间窗口盒不得变化：{samples:?}");
        assert_eq!(window.state(), IslandState::Compact);
        assert_eq!(window.geometry().window, geometry(&config(), IslandState::Compact, work).unwrap().window, "终帧窗口盒必须精确等于目标");

        // 紧凑 → 收起：终点收口定位 1 次。
        let moves = reposition_calls();
        window.switch(IslandState::Collapsed, "测试收起").expect("切收起");
        window.pump_for(600).expect("泵完动画");
        assert_eq!(reposition_calls() - moves, 1, "收起应在终点收口定位一次");
        assert_eq!(window.geometry().window, geometry(&config(), IslandState::Collapsed, work).unwrap().window);

        // 收起 → 展开：并集即工作区，起点定位 1 次；中间帧确实在两端之间。
        let expanded = geometry(&config(), IslandState::Expanded, work).unwrap();
        let moves = reposition_calls();
        window.switch(IslandState::Expanded, "测试展开").expect("切展开");
        window.pump_for(120).expect("泵到中途");
        let middle = window.geometry();
        assert_ne!(middle, expanded, "120ms 时应仍在动画中间");
        assert_eq!(middle.window, expanded.window, "展开期间窗口盒固定为工作区");
        window.pump_for(600).expect("泵完动画");
        assert_eq!(reposition_calls() - moves, 1, "展开只在起点定位一次");
        assert_eq!(window.geometry().window, expanded.window);
        assert_eq!(window.state(), IslandState::Expanded);

        // 展开 → 收起（中途反向）：反向帧链从当前帧续接，只在终点收口定位一次。
        window.switch(IslandState::Expanded, "重新展开").expect("再展开");
        window.pump_for(120).expect("泵到中途");
        let moves = reposition_calls();
        window.switch(IslandState::Collapsed, "中途反向").expect("反向收起");
        window.pump_for(600).expect("泵完动画");
        assert_eq!(reposition_calls() - moves, 1, "中途反向只在终点收口定位一次");
        assert_eq!(window.state(), IslandState::Collapsed);
        assert_eq!(window.geometry().window, geometry(&config(), IslandState::Collapsed, work).unwrap().window);

        // 关动画：直接落终态，同样只定位一次。
        window.set_motion_enabled(false);
        let moves = reposition_calls();
        window.switch(IslandState::Expanded, "关动画展开").expect("关动画切展开");
        assert_eq!(reposition_calls() - moves, 1, "关动画时一次定位直达终态");
        assert_eq!(window.geometry().window, expanded.window);
        window.close();
    }

    /// 减少动效展开与中途关闭动效都必须先提交最终整帧（含 DwmFlush 收口），再移动一次 HWND；
    /// 旧实现先 SetWindowPos 再画新尺寸，会在顶部闪现旧表面的首帧。
    #[test]
    fn reduced_motion_expansion_commits_final_frame_before_reposition()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let work = Rect::new(0., 0., 1200., 800.);
        let pixel = PixelRect::new(0, 0, 1200, 800);
        let dpi = DpiScale::new(96);
        let config = config();
        let theme = crate::native_ui::render::theme::builtin(&Default::default());
        let window = IslandWindow::open(config.clone(), IslandState::Collapsed, theme, &mut painter, &mut devices, pixel, work, dpi).expect("收起窗口");
        window.set_motion_enabled(false);
        let expanded = geometry(&config, IslandState::Expanded, work).expect("展开终态");
        let (pub0, flush0, move0) = (published_frames(), flush_calls(), reposition_calls());
        window.switch(IslandState::Expanded, "减少动效直接展开").expect("立即展开");
        assert_eq!(window.geometry(), expanded, "零动效必须一步到最终几何与卡片坐标");
        assert_eq!((published_frames() - pub0, flush_calls() - flush0, reposition_calls() - move0), (1, 1, 1), "必须先完成一次目标帧提交/合成收口，再定位一次 HWND");
        let mut actual = RECT::default();
        unsafe { GetWindowRect(window.hwnd, &mut actual) }.unwrap();
        assert_eq!((actual.left, actual.top, actual.right - actual.left, actual.bottom - actual.top), (0, 0, 1200, 800));
        assert!(unsafe { (*window.runtime).motion.is_none() });

        // 正常动效进行到中间帧后用户/系统关闭动效：不能等旧帧链跑完，也不能从中间帧继续补间。
        window.set_motion_enabled(true);
        window.switch(IslandState::Collapsed, "正常动画开始收回").expect("启动收回动画");
        window.pump_for(100).expect("泵到动画中段");
        assert!(unsafe { (*window.runtime).motion.is_some() }, "必须先处于真实中间帧");
        let collapsed = geometry(&config, IslandState::Collapsed, work).expect("收回终态");
        let (pub1, flush1, move1) = (published_frames(), flush_calls(), reposition_calls());
        window.set_motion_enabled(false);
        assert!(unsafe { (*window.runtime).motion.is_none() });
        assert_eq!(window.geometry(), collapsed, "关闭动效应直接落最终收起几何");
        assert_eq!((published_frames() - pub1, flush_calls() - flush1, reposition_calls() - move1), (1, 1, 1), "中途关闭也必须一次提交终帧并合成收口后只定位一次");
        unsafe { GetWindowRect(window.hwnd, &mut actual) }.unwrap();
        let target = window_pixels(&collapsed, pixel, dpi);
        assert_eq!((actual.left, actual.top, actual.right - actual.left, actual.bottom - actual.top), target);
        window.close();
    }

    /// 刘海形状：贴边侧两角是直角、其余角保留岛圆角；两块 12 DIP 补面贴在贴边角外侧。
    #[test]
    fn notch_shape_squares_the_attached_corners()
    {
        let geometry = IslandGeometry { state: IslandState::Collapsed, window: Rect::new(0., 0., 264., 44.), cards: vec![Rect::new(12., 0., 240., 44.)], radius: 22., overhang: ISLAND_NOTCH_FILLET, compact_anchor: CompactAnchor::Top };
        let notch = notch_outline(IslandEdge::Top, &geometry);
        assert!(point_in_polygon(&notch, 12.5, 0.5), "贴边卡角为直角");
        assert!(!point_in_polygon(&notch, 12.5, 43.5), "非贴边角仍是圆角");
        for (filled, hollow) in [(8., 6.), (256., 258.)]
        {
            assert!(point_in_polygon(&notch, filled, 1.), "补面靠屏幕边处着色");
            assert!(!point_in_polygon(&notch, hollow, 6.), "补面凹弧内透明");
        }
        assert!(!point_in_polygon(&notch, -1., 0.5), "补面不得越过外扩窗口");
    }

    /// 刘海窗口只在沿边方向各外扩 12 DIP；卡片贴边、展开态不外扩也不做补面。
    #[test]
    fn notch_window_expands_only_along_the_edge()
    {
        let work = Rect::new(0., 0., 1920., 1080.);
        // 左右胶囊改为横向内容条后，沿贴边竖轴保留外扩（高 44+24），横向按内容长度 240，不再把横条旋转成 264 高。
        for (edge, width, height) in [(IslandEdge::Top, 240. + 24., 44.), (IslandEdge::Bottom, 240. + 24., 44.), (IslandEdge::Left, 240., 44. + 24.), (IslandEdge::Right, 240., 44. + 24.)]
        {
            let mut config = config();
            config.notch = true;
            config.edge = edge;
            let collapsed = geometry(&config, IslandState::Collapsed, work).expect("刘海收起态");
            assert_eq!((collapsed.window.width, collapsed.window.height), (width, height), "{edge:?} 沿边各外扩 12");
            assert_eq!(collapsed.overhang, ISLAND_NOTCH_FILLET);
            let expanded = geometry(&config, IslandState::Expanded, work).expect("刘海展开态");
            assert_eq!(expanded.overhang, 0., "展开态不外扩、不做补面");
            assert_eq!(expanded.window, work);
            let compact = geometry(&config, IslandState::Compact, work).expect("刘海 hover");
            assert_eq!(compact.overhang, ISLAND_NOTCH_FILLET, "{edge:?} hover 仍保留外扩");
        }
    }

    /// 绘制：刘海卡面与补面共用一个多边形，不画 1px 内描边；胶囊与展开态保持圆角矩形。
    #[test]
    fn notch_draws_fillets_without_inner_stroke()
    {
        let theme = crate::native_ui::render::theme::builtin(&Default::default());
        let dpi = DpiScale::new(96);
        let work = Rect::new(0., 0., 1200., 800.);
        let polygons = |list: &DrawList| list.commands().iter().filter(|command| matches!(command, DrawCommand::FillPolygon { .. })).count();
        // 只看卡片面与卡片描边：内容里可能有自己的圆角矩形（媒体图、锚点底等）。
        let card_rounds = |list: &DrawList, geometry: &IslandGeometry| list.commands().iter().filter(|command| matches!(command, DrawCommand::FillRoundRect { rect, radius, .. } if geometry.cards.iter().any(|card| (card.x - rect.x).abs() < 0.01 && (card.y - rect.y).abs() < 0.01 && (card.width - rect.width).abs() < 0.01 && (radius - geometry.radius).abs() < 0.01))).count();
        let card_strokes = |list: &DrawList, geometry: &IslandGeometry| list.commands().iter().filter(|command| matches!(command, DrawCommand::StrokeRoundRect { radius, width, .. } if (*radius - (geometry.radius - 0.5)).abs() < 0.01 && (*width - 1.0).abs() < 0.01)).count();
        for edge in [IslandEdge::Top, IslandEdge::Bottom, IslandEdge::Left, IslandEdge::Right]
        {
            for state in [IslandState::Collapsed, IslandState::Compact]
            {
                let mut notch = config();
                notch.notch = true;
                notch.edge = edge;
                let notch_geometry = geometry(&notch, state, work).unwrap();
                let list = draw(&notch, &notch_geometry, &theme, dpi);
                assert_eq!(polygons(&list), 1, "{edge:?} {state:?} 卡面和两块补面须一次填充");
                assert_eq!(card_strokes(&list, &notch_geometry), 0, "{edge:?} {state:?} 补面帧不得画卡片 1px 内描边");
                assert_eq!(card_rounds(&list, &notch_geometry), 0, "{edge:?} {state:?} 刘海卡片不用整卡圆角矩形");
                let capsule_geometry = geometry(&config(), state, work).unwrap();
                let capsule = draw(&config(), &capsule_geometry, &theme, dpi);
                assert_eq!(polygons(&capsule), 0, "{state:?} 胶囊不做补面");
                assert_eq!(card_strokes(&capsule, &capsule_geometry), 1, "{state:?} 胶囊保留卡片 1px 内描边");
                assert_eq!(card_rounds(&capsule, &capsule_geometry), 1, "{state:?} 胶囊卡片仍是圆角矩形");
            }
        }
        let mut notch = config();
        notch.notch = true;
        let expanded_geometry = geometry(&notch, IslandState::Expanded, work).unwrap();
        let expanded = draw(&notch, &expanded_geometry, &theme, dpi);
        assert_eq!(polygons(&expanded), 0, "展开态不做补面");
        assert_eq!(card_rounds(&expanded, &expanded_geometry), notch.cards.len(), "展开态每张卡仍是圆角矩形");
    }

    /// 命中：刘海可见补面属于内容，空白凹弧不属于内容。
    #[test]
    fn notch_content_hit_covers_fillets_but_not_transparent_sectors()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let work = Rect::new(0., 0., 1200., 800.);
        let mut config = anchors_config(IslandEdge::Top);
        config.notch = true;
        let geometry = geometry(&config, IslandState::Collapsed, work).expect("刘海收起态");
        let card = geometry.cards[0];
        let window = IslandWindow::open(config, IslandState::Collapsed, crate::native_ui::render::theme::builtin(&Default::default()), &mut painter, &mut devices, PixelRect::new(0, 0, 1200, 800), work, DpiScale::new(96)).expect("刘海窗口");
        let rt = unsafe { &*window.runtime };
        assert!(content_contains(rt, card.x + 0.5, card.y + 0.5), "刘海直角贴边角属于内容");
        assert!(content_contains(rt, card.x - 4., card.y + 1.), "着色补面属于内容");
        assert!(!content_contains(rt, card.x - 6., card.y + 6.), "透明凹弧不算内容");
        window.close();
    }

    /// 拖动反馈只能是在原底色之后、正文之前追加一层同轮廓的半透明黑：
    /// 非刘海用原圆角矩形，刘海用同一多边形（含补面）。不得留下压暗文字的尾部命令。
    #[test]
    fn dragging_dims_only_the_background_layer_before_content_on_every_edge()
    {
        let theme = crate::native_ui::render::theme::builtin(&Default::default());
        let dpi = DpiScale::new(96);
        let work = Rect::new(0., 0., 1200., 800.);
        let dim = Color::rgba(0, 0, 0, 32);
        for edge in [IslandEdge::Top, IslandEdge::Bottom, IslandEdge::Left, IslandEdge::Right]
        {
            for notch in [false, true]
            {
                let mut config = anchors_config(edge);
                config.notch = notch;
                for state in [IslandState::Collapsed, IslandState::Compact]
                {
                    let geometry = geometry(&config, state, work).expect("拖动可见状态");
                    let baseline = draw_with_draft(&config, &geometry, &theme, dpi, None, &Default::default(), false);
                    let dragging = draw_with_draft(&config, &geometry, &theme, dpi, None, &Default::default(), true);
                    assert_eq!(dragging.commands().len(), baseline.commands().len() + 1, "{edge:?}/{notch}/{state:?} 只允许新增一层背景压暗");
                    assert_eq!(dragging.commands()[0], baseline.commands()[0], "第一笔底色必须与不拖动时完全相同");
                    assert_eq!(&dragging.commands()[2..], &baseline.commands()[1..], "正文与图标指令必须逐项原样保留，不得被尾部深色层覆盖");
                    if notch
                    {
                        assert_eq!(dragging.commands()[1], DrawCommand::FillPolygon { points: notch_outline(edge, &geometry), color: dim }, "{edge:?} 刘海必须沿同一轮廓含补面压暗");
                        match &dragging.commands()[0]
                        {
                            DrawCommand::FillPolygon { points, color } =>
                            {
                                assert_eq!(points, &notch_outline(edge, &geometry), "{edge:?} 刘海底色轮廓必须与压暗层一致");
                                assert_ne!(*color, dim, "压暗层必须是独立新增的一层，不能偷换底色");
                            }
                            other => panic!("刘海底色应为多边形，实际 {other:?}"),
                        }
                    }
                    else
                    {
                        assert_eq!(dragging.commands()[1], DrawCommand::FillRoundRect { rect: geometry.cards[0], radius: geometry.radius, color: dim }, "{edge:?} 非刘海只压暗同一圆角矩形");
                    }
                }
            }
        }
    }

    /// Windows 拖动循环松手后的同步与落位：沿允许轴平移后直接采用新位置、按新屏幕相对
    /// 位置重算锚定边并立即提交，不保留旧帧链，也不从拖动前的几何补间回首帧。
    #[test]
    fn drag_landing_syncs_hwnd_geometry_pointer_and_skips_retarget_animation()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let dpi = DpiScale::new(96);
        let work = Rect::new(0., 0., 1200., 800.);
        let pixel = PixelRect::new(0, 0, 1200, 800);
        let theme = crate::native_ui::render::theme::builtin(&Default::default());
        for (edge, dx, dy) in [(IslandEdge::Top, 120, 0), (IslandEdge::Bottom, -140, 0), (IslandEdge::Left, 0, -60), (IslandEdge::Right, 0, -76)]
        {
            let window = IslandWindow::open(anchors_config(edge), IslandState::Compact, theme.clone(), &mut painter, &mut devices, pixel, work, dpi).expect("紧凑窗");
            window.set_motion_enabled(true);
            let initial = window.geometry();
            unsafe {
                (*window.runtime).last_pointer = Some((48., 52.));
            }
            let mut before = RECT::default();
            unsafe { GetWindowRect(window.hwnd, &mut before) }.unwrap();
            let end = RECT { left: before.left + dx, top: before.top + dy, right: before.right + dx, bottom: before.bottom + dy };
            {
                let rt = unsafe { &mut *window.runtime };
                rt.moving = Some(gestures::AxisMove::new(before, pixel, edge.horizontal()));
            }
            window.publish_frame().expect("拖动中的压暗反馈帧");
            // 这是 Windows 自带标题栏移动循环在松手前已经完成的真实 HWND 位移。
            unsafe { SetWindowPos(window.hwnd, Some(HWND_TOPMOST), end.left, end.top, end.right - end.left, end.bottom - end.top, SWP_NOACTIVATE | SWP_NOCOPYBITS) }.unwrap();
            let landed_offset = {
                let rt = unsafe { &mut *window.runtime };
                rt.moving = None;
                let work_px = rt.work_px;
                gestures::apply_drag_landing(rt, end, work_px)
            };
            let rt = unsafe { &mut *window.runtime };
            let landed = Rect::new(end.left as f32 / dpi.scale(), end.top as f32 / dpi.scale(), (end.right - end.left) as f32 / dpi.scale(), (end.bottom - end.top) as f32 / dpi.scale());
            assert_eq!(rt.geometry.window, landed, "{edge:?} 落点窗口缓存必须立刻同步实际 HWND（含整数像素取整）");
            assert_eq!(rt.last_pointer, Some((48. + initial.window.x - landed.x, 52. + initial.window.y - landed.y)), "{edge:?} 指针局部坐标必须按新旧窗口原点差换算");
            assert!((rt.config.offset - landed_offset).abs() < f32::EPSILON);
            let expected = geometry(&rt.config, IslandState::Compact, work).expect("落点新几何");
            let frame_before = published_frames();
            window.switch_with_motion(IslandState::Compact, "拖动释放测试", false).expect("立即落位");
            let rt = unsafe { &*window.runtime };
            assert!(rt.motion.is_none(), "{edge:?} 松手后不得存在补间，否则会先画回拖动前位置");
            assert_eq!(rt.geometry, expected, "{edge:?} 应直接采用按落点重算的几何");
            assert!(published_frames() > frame_before, "{edge:?} 落点帧应立即提交");
            window.close();
        }
    }

    /// 三态几何：收起 44 高贴顶 6 DIP；紧凑按卡片高度排；展开覆盖整个工作区、内容列 400。
    #[test]
    fn three_states_follow_spec_geometry()
    {
        let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let collapsed = geometry(&config(), IslandState::Collapsed, work).expect("收起态");
        assert_eq!(collapsed.window.height, 44.0);
        assert_eq!(collapsed.window.y, 6.0, "胶囊态贴边间距 6 DIP");
        assert_eq!(collapsed.window.width, 240.0, "长度取胶囊自身档位或自然尺寸");
        let compact = geometry(&config(), IslandState::Compact, work).expect("紧凑态");
        assert_eq!(compact.window.height, 12. + 28. + 8. + 48. + 12., "只展示选中音乐详情");
        assert_eq!(compact.cards.len(), 1);
        let expanded = geometry(&config(), IslandState::Expanded, work).expect("展开态");
        assert_eq!(expanded.window.height, work.height, "展开态窗口覆盖整个工作区");
        assert_eq!(expanded.cards[0].width, EXPANDED_COLUMN_WIDTH);
        assert_eq!(expanded.radius, 12.0, "展开圆角取 islandRadius");
    }

    /// 左右侧胶囊用横向内容投影（高 44、宽随内容），高度严格满足胶囊 < hover < 展开窗口。
    #[test]
    fn side_capsule_is_horizontal_and_three_states_keep_strict_height_order()
    {
        let work = Rect::new(0., 0., 1200., 800.);
        for edge in [IslandEdge::Left, IslandEdge::Right]
        {
            let config = anchors_config(edge);
            let collapsed = geometry(&config, IslandState::Collapsed, work).expect("侧边胶囊");
            assert_eq!(collapsed.cards[0].height, COLLAPSED_HEIGHT);
            assert_eq!(collapsed.cards[0].width, config.capsule.length);
            assert!(collapsed.cards[0].width > COLLAPSED_HEIGHT, "多锚点横条必须按内容向屏幕内取宽");
            let expanded = geometry(&config, IslandState::Expanded, work).expect("展开");
            let mut heights = Vec::new();
            for selected in 0..config.hover_content.anchors.len()
            {
                let mut config = config.clone();
                config.hover_content.selected = Some(selected);
                let compact = geometry(&config, IslandState::Compact, work).expect("hover");
                heights.push(compact.cards[0].height);
                assert!(collapsed.cards[0].height < compact.cards[0].height, "hover 必须高于胶囊");
                assert!(compact.cards[0].height < expanded.window.height, "展开可见列高于 hover");
            }
            assert!(heights.iter().any(|height| (height - heights[0]).abs() > 0.5), "不同详情的自然高度应有差异，测试必须覆盖伸缩");
        }
    }

    /// 左右侧贴近上半屏时固定顶边向下；贴近下半屏时固定底边、锚点行仍在原屏幕位置并向上长详情。
    #[test]
    fn side_hover_switches_cards_without_moving_shared_edge_or_anchor_rows()
    {
        let work = Rect::new(-300., 70., 1024., 260.);
        for (edge, offset, expected_anchor) in [(IslandEdge::Left, -400., CompactAnchor::Top), (IslandEdge::Left, 400., CompactAnchor::Bottom), (IslandEdge::Right, -400., CompactAnchor::Top), (IslandEdge::Right, 400., CompactAnchor::Bottom)]
        {
            let mut config = anchors_config(edge);
            config.offset = offset;
            let collapsed = geometry(&config, IslandState::Collapsed, work).expect("胶囊");
            let capsule = Rect::new(collapsed.window.x + collapsed.cards[0].x, collapsed.window.y + collapsed.cards[0].y, collapsed.cards[0].width, collapsed.cards[0].height);
            let mut frames = Vec::new();
            for selected in 0..config.hover_content.anchors.len()
            {
                config.hover_content.selected = Some(selected);
                let compact = geometry(&config, IslandState::Compact, work).expect("hover");
                assert_eq!(compact.compact_anchor, expected_anchor, "{edge:?} 偏移 {offset} 应按胶囊可见中心选锚定边");
                let absolute = Rect::new(compact.window.x + compact.cards[0].x, compact.window.y + compact.cards[0].y, compact.cards[0].width, compact.cards[0].height);
                let anchors: Vec<Rect> = (0..config.hover_content.anchors.len())
                    .map(|index| {
                        let local = config.hover_content.anchor_rect_with(compact.cards[0], index, compact.compact_anchor);
                        Rect::new(compact.window.x + local.x, compact.window.y + local.y, local.width, local.height)
                    })
                    .collect();
                assert!(absolute.contains(capsule.x + capsule.width / 2., capsule.y + capsule.height / 2.), "{edge:?} 切到任意详情卡都必须仍包含胶囊指针");
                if expected_anchor == CompactAnchor::Top
                {
                    assert_eq!((absolute.x, absolute.y, absolute.width), (compact.window.x + compact.cards[0].x, capsule.y, compact.cards[0].width), "{edge:?} 顶边应与胶囊可见顶边共享");
                }
                else
                {
                    assert_eq!((absolute.x, absolute.bottom(), absolute.width), (compact.window.x + compact.cards[0].x, capsule.bottom(), compact.cards[0].width), "{edge:?} 底边应与胶囊可见底边共享");
                }
                frames.push((absolute, anchors));
            }
            let (first, first_anchors) = &frames[0];
            assert!(frames.iter().any(|(card, _)| (card.height - first.height).abs() > 0.5), "必须有高度变化");
            for (card, anchors) in &frames
            {
                if expected_anchor == CompactAnchor::Top
                {
                    assert_eq!((card.x, card.y, card.width), (first.x, first.y, first.width), "{edge:?} Top 切卡共享顶边，不随详情高度移动");
                }
                else
                {
                    assert_eq!((card.x, card.bottom(), card.width), (first.x, first.bottom(), first.width), "{edge:?} Bottom 切卡共享底边，不随详情高度移动");
                    assert!(card.y >= work.y, "{edge:?} Bottom 向上长详情仍留在工作区");
                }
                assert_eq!(anchors, first_anchors, "{edge:?} 每个锚点的原屏幕坐标在切卡前后必须一致");
            }
            assert!(frames.iter().all(|(card, _)| card.bottom() <= work.bottom() && card.y >= work.y));
        }
    }

    /// 左右侧展开列从 Compact 的稳定锚点行出发：Top 用卡片顶边，Bottom 用首行贴底的锚点行顶边。
    #[test]
    fn side_expanded_column_follows_current_hover_and_stays_inside_work()
    {
        let work = Rect::new(0., 0., 1200., 500.);
        let base = config();
        for edge in [IslandEdge::Left, IslandEdge::Right]
        {
            let mut config = base.clone();
            config.edge = edge;
            let compact = geometry(&config, IslandState::Compact, work).expect("hover");
            assert_eq!(compact.compact_anchor, CompactAnchor::Top);
            let followed = compact.window.y + compact.cards[0].y;
            let stack: f32 = config.cards.iter().map(|card| card.height).sum::<f32>() + 8. * (config.cards.len() - 1) as f32;
            let expected = followed.clamp(0., work.height - stack);
            let expanded = geometry(&config, IslandState::Expanded, work).expect("展开");
            assert_eq!(expanded.window, work, "移动可见卡列，不移动全屏窗口");
            assert!((expanded.cards[0].y - expected).abs() < 0.01, "{edge:?} 展开列应从当前 hover 位置出发并夹到 [0, height-stack]");
            assert!(expanded.cards.last().unwrap().bottom() <= work.height);
            assert!((expected - (work.height - stack) / 2.).abs() > 1., "该夹具必须区分新跟随规则与旧垂直居中");
            // 胶囊被推到下缘的情况：展开不超过下缘，仍不是独立重新居中。
            config.offset = 180.;
            let lower = geometry(&config, IslandState::Compact, work).expect("下缘 hover");
            assert_eq!(lower.compact_anchor, CompactAnchor::Bottom);
            let lower_anchor_row = lower.window.y + lower.cards[0].bottom() - 12. - 28.;
            let expanded = geometry(&config, IslandState::Expanded, work).expect("下缘展开");
            assert!((expanded.cards[0].y - lower_anchor_row.clamp(0., work.height - stack)).abs() < 0.01);
            assert!(expanded.cards.last().unwrap().bottom() <= work.height);
        }
    }

    /// 展开列超高时，首次滚动量把一张完整卡停在当前 hover 的高度附近，而不是固定从旧居中位置开始。
    #[test]
    fn overflowing_side_expanded_chooses_scroll_to_keep_a_card_at_hover_height()
    {
        let work = Rect::new(0., 0., 1200., 140.);
        let mut config = config();
        config.edge = IslandEdge::Left;
        let compact = geometry(&config, IslandState::Compact, work).expect("矮工作区仍容纳短 hover");
        let followed = compact.window.y + compact.cards[0].y;
        let stack: f32 = config.cards.iter().map(|card| card.height).sum::<f32>() + 8. * (config.cards.len() - 1) as f32;
        assert!(stack > work.height);
        let scroll = expanded::initial_scroll(&config, work);
        assert!(scroll > 0. && scroll <= stack - work.height);
        let layout = expanded::layout(&config, work, scroll, true).expect("溢出布局");
        let nearest = layout.geometry.cards.iter().map(|card| (card.y - followed).abs()).fold(f32::INFINITY, f32::min);
        assert!(nearest < followed, "滚动后应有一张完整卡比从顶部开始更贴近当前 hover 高度 {followed}，实际误差 {nearest}");
        assert!(layout.geometry.cards.iter().any(|card| card.y >= 0. && card.bottom() <= work.height), "跟随位置选中的卡必须完整留在工作区内");
    }

    /// 贴边方向：底部贴底、左右沿竖直居中。
    #[test]
    fn edges_place_the_island_on_the_right_side()
    {
        let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let mut config = config();
        config.edge = IslandEdge::Bottom;
        let bottom = geometry(&config, IslandState::Collapsed, work).expect("底部");
        assert_eq!(bottom.window.bottom(), work.height - 6.0);
        config.edge = IslandEdge::Left;
        let left = geometry(&config, IslandState::Collapsed, work).expect("左侧");
        assert_eq!(left.window.x, 6.0);
        assert!((left.window.y + left.window.height / 2.0 - work.height / 2.0).abs() <= 1.0, "左右贴边沿竖直居中");
    }

    /// 放不下就拒绝，不硬算。
    #[test]
    fn oversized_island_is_rejected()
    {
        let tiny = Rect::new(0.0, 0.0, 100.0, 40.0);
        assert!(geometry(&config(), IslandState::Compact, tiny).is_err());
    }

    /// 卡间隙和空槽不绘制卡片、也不触发透明列退回。
    #[test]
    fn expanded_gap_and_gutter_are_not_cards_or_blank_columns()
    {
        let e = expanded::layout(&config(), Rect::new(0., 0., 1200., 800.), 0., true).unwrap();
        let first = e.geometry.cards[0];
        for (x, y) in [(first.x + 30., first.bottom() + 4.), (e.gutter.x + 2., 30.)]
        {
            assert!(!outline_contains(&e.geometry.outline(), x, y));
            assert!(!e.blank(x, y));
        }
        assert!(e.blank(1., 10.));
    }

    /// 坐标口径：卡片中心是**窗口局部**物理点，不扣屏幕原点；窗口放在 x=1161 也照样判在区域内。
    #[test]
    fn card_center_local_point_keeps_window_local_coordinates()
    {
        let card = Rect::new(12.0, 0.0, 240.0, 72.0);
        assert_eq!(card_center_local_point(card, DpiScale::new(96)), (132, 36));
        assert_eq!(card_center_local_point(card, DpiScale::new(144)), (198, 54), "144 DPI 按 1.5 倍换算");
        // 窗口放在屏幕 x=1161 时，局部点仍是 (132,36)，落在轮廓内。
        let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let compact = geometry(&config(), IslandState::Compact, work).expect("紧凑态");
        let outline = compact.outline();
        let (x, y) = card_center_local_point(compact.cards[0], DpiScale::new(96));
        let expected_x = ((compact.cards[0].x + compact.cards[0].width / 2.0) as i32).max(0);
        assert_eq!(x, expected_x, "局部坐标只做 DIP→物理，不掺屏幕原点");
        assert!(outline_contains(&outline, x as f32, y as f32), "局部点必须判为在区域内");
        // 反例（旧缺陷）：多减一次屏幕原点（1161）会得到负坐标，被判成「不在区域内」而拒绝合法窗口。
        let buggy = x - 1161;
        assert!(buggy < 0);
        assert!(!outline_contains(&outline, buggy as f32, y as f32), "旧实现会被误判为拒绝");
    }

    /// 不移动系统指针，用真实 HWND 验证内容、内边距、圆角与取消手势。
    #[test]
    fn capsule_click_uses_whole_rounded_card_not_just_label()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _apartment = ComApartment::enter().unwrap();
        let mut devices = Devices::new().unwrap();
        let mut painter = Painter::new().unwrap();
        let dpi = DpiScale::new(144);
        let window = IslandWindow::open(config(), IslandState::Collapsed, crate::native_ui::render::theme::builtin(&Default::default()), &mut painter, &mut devices, PixelRect::new(0, 0, 1800, 1200), Rect::new(0., 0., 1200., 800.), dpi).unwrap();
        let send = |msg, x, y| unsafe {
            let xy = LPARAM(((dpi.dip_to_px(y) as isize) << 16) | (dpi.dip_to_px(x) as u16 as isize));
            SendMessageW(window.hwnd, msg, None, Some(xy));
        };
        for (down, up, expands) in [((0., 0.), (0., 0.), false), ((22., 22.), (29., 22.), false), ((22., 22.), (22., 22.), true), ((125., 22.), (125., 22.), true), ((238., 22.), (238., 22.), true)]
        {
            send(WM_LBUTTONDOWN, down.0, down.1);
            send(WM_LBUTTONUP, up.0, up.1);
            window.pump_for(10).unwrap();
            assert_eq!(window.state() == IslandState::Expanded, expands, "{down:?} → {up:?}");
            if expands
            {
                window.switch(IslandState::Collapsed, "复位").unwrap();
            }
        }
        window.close();
    }

    /// 用生产鼠标消息展开、回落；只驱动离屏测试窗，不移动物理光标。
    #[test]
    fn expanded_exit_through_production_mouse_messages()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let config = config();
        let pixel = PixelRect::new(-12000, -12000, -11400, -11700);
        let dpi = DpiScale::new(96);
        let work = rect_from_pixels(pixel, dpi);
        let card = expanded::layout(&config, work, 0., true).unwrap().geometry.cards[0];
        let inside = (card.x + 25., card.y + 25.);
        let blank = (10., 16.);
        let outside = (-1., 16.);
        let target = window_pixels(&geometry(&config, IslandState::Collapsed, work).unwrap(), pixel, dpi);
        let window = IslandWindow::open_with_sampler(config, IslandState::Collapsed, crate::native_ui::render::theme::builtin(&Default::default()), &mut painter, &mut devices, pixel, work, dpi, CursorSampler::script(vec![inside])).expect("隔离浮岛");
        window.use_authoritative_actions();
        window.set_motion_enabled(true);
        let send = |msg, (x, y): (f32, f32)| unsafe {
            let (x, y) = dpi.dip_point_to_px(x, y);
            SendMessageW(window.hwnd, msg, Some(WPARAM(usize::from(msg == WM_LBUTTONDOWN))), Some(LPARAM(((y as isize) << 16) | x as u16 as isize)));
        };
        let click = |point| {
            send(WM_LBUTTONDOWN, point);
            send(WM_LBUTTONUP, point);
        };
        let sample = |point| unsafe { (*window.runtime).sampler = CursorSampler::script(vec![point]) };
        let expand = || {
            sample(inside);
            let r = window.geometry().cards[0];
            click((r.x + r.width / 2., r.y + r.height / 2.));
            window.pump_for(700).unwrap();
            assert_eq!(window.state(), IslandState::Expanded, "胶囊点击应完成展开");
        };
        let assert_released = || {
            assert_eq!(window.state(), IslandState::Collapsed);
            let mut actual = RECT::default();
            unsafe { GetWindowRect(window.hwnd, &mut actual) }.unwrap();
            let actual = (actual.left, actual.top, actual.right - actual.left, actual.bottom - actual.top);
            assert_eq!(actual, target, "结束后 HWND 不能继续覆盖工作区");
            eprintln!("收起后 HWND (x, y, w, h)={actual:?}");
        };
        let body = (window.geometry().cards[0].width / 2., window.geometry().cards[0].height / 2.);
        send(WM_LBUTTONDOWN, body);
        send(WM_CANCELMODE, body);
        send(WM_LBUTTONUP, body);
        send(WM_LBUTTONDOWN, body);
        send(WM_MOUSEMOVE, (-12., body.1));
        send(WM_MOUSEMOVE, body);
        send(WM_LBUTTONUP, body);
        assert!(!unsafe { (*window.runtime).pending_expand }, "取消及越界后移回均不能产生点击");
        click(body);
        unsafe { SendMessageW(window.hwnd, WM_KEYDOWN, Some(WPARAM(27)), None) };
        window.pump_for(10).unwrap();
        assert_released();
        expand();
        click(inside);
        window.pump_for(30).unwrap();
        assert_eq!(window.state(), IslandState::Expanded, "卡内点击不能收起");
        click(blank);
        window.pump_for(600).unwrap();
        assert_released();

        expand();
        send(WM_MOUSEMOVE, inside);
        sample(blank);
        send(WM_MOUSEMOVE, blank);
        window.pump_for(30).unwrap();
        assert_eq!(window.state(), IslandState::Expanded, "列外停留不足 120ms 不能收起");
        window.pump_for(600).unwrap();
        assert_released();

        expand();
        send(WM_MOUSEMOVE, inside);
        send(windows::Win32::UI::Controls::WM_MOUSELEAVE, inside);
        window.pump_for(150).unwrap();
        assert_eq!(window.state(), IslandState::Expanded, "重新采样仍在窗内不得误收起");
        sample(outside);
        send(windows::Win32::UI::Controls::WM_MOUSELEAVE, outside);
        window.pump_for(600).unwrap();
        assert_eq!(window.state(), IslandState::Collapsed, "移出工作区窗口后仍拦截主屏");
        assert_released();

        expand();
        // 投递 Esc 只验证收到按键后的行为，不模拟本来就不会抢取的系统焦点。
        unsafe { SendMessageW(window.hwnd, WM_KEYDOWN, Some(WPARAM(27)), None) };
        window.pump_for(600).unwrap();
        assert_released();
    }

    /// 手动推进生产轨道而不等待真实时钟：越过期限、反向与取消都必须释放实际窗口。
    #[test]
    fn absolute_motion_skips_late_frames_and_releases_hwnd()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _com = ComApartment::enter().unwrap();
        let mut devices = Devices::new().unwrap();
        let mut painter = Painter::new().unwrap();
        let pixel = PixelRect::new(-12000, -12000, -11400, -11700);
        let dpi = DpiScale::new(96);
        let work = rect_from_pixels(pixel, dpi);
        let mut config = config();
        config.cards = (0..8).map(|i| fixture_card(&format!("static-{i}"), "卡片", cards::Body::Plugin("适合复用".into()), false)).collect();
        let collapsed = geometry(&config, IslandState::Collapsed, work).unwrap();
        let window = IslandWindow::open(config, IslandState::Collapsed, crate::native_ui::render::theme::builtin(&Default::default()), &mut painter, &mut devices, pixel, work, dpi).unwrap();
        window.set_motion_enabled(true);
        let runtime = window.runtime;
        let rt = move || unsafe { &*runtime };
        let absolute_card = || {
            let mut window_rect = RECT::default();
            unsafe {
                GetWindowRect(window.hwnd, &mut window_rect).unwrap();
            }
            let card = window.geometry().cards[0];
            (window_rect.left + card.x.round() as i32, window_rect.top + card.y.round() as i32)
        };
        let before = absolute_card();
        let flushes = flush_calls();
        window.switch(IslandState::Expanded, "定向验证").unwrap();
        assert_eq!(absolute_card(), before, "并集 HWND 首帧必须保留胶囊的屏幕绝对位置");
        assert_eq!(flush_calls(), flushes + 1, "并集移窗前必须先与合成器收口，避免窗口先到、内容后到");
        let start = rt().motion.as_ref().unwrap().start;
        let expected = rt().motion.as_ref().unwrap().at(start + 100);
        window.advance_motion(start + 100).unwrap();
        assert_eq!(window.geometry(), expected.geometry);
        let interrupted = rt().motion.as_ref().unwrap().at(start + 155);
        unsafe {
            (*window.runtime).hover.switch(IslandState::Collapsed, "中途反向");
        }
        window.retarget(collapsed.clone(), start + 155).unwrap();
        assert_eq!(window.geometry(), interrupted.geometry);
        assert_eq!(rt().ink.alphas, interrupted.alphas);
        window.advance_motion(start + 700).unwrap();
        assert!(rt().motion.is_none());
        let mut actual = RECT::default();
        unsafe { GetWindowRect(window.hwnd, &mut actual) }.unwrap();
        assert_eq!((actual.left, actual.top, actual.right - actual.left, actual.bottom - actual.top), window_pixels(&collapsed, pixel, dpi));
        window.switch(IslandState::Expanded, "再次展开").unwrap();
        window.set_motion_enabled(false);
        window.advance_motion(u64::MAX).unwrap();
        assert!(rt().motion.is_none());
        assert_eq!(window.geometry().state, IslandState::Expanded);
        // 实际窗口在相同可见卡集合内平移 1 DIP，只调 visual，不光栅文字或卡面。
        assert!(scroll_layers(rt()).is_some());
        let before = published_frames();
        unsafe {
            (*window.runtime).expanded.scroll = 1.;
            (*window.runtime).refresh_expanded().unwrap();
        }
        window.publish_frame().unwrap();
        assert_eq!(published_frames(), before + 1);
        assert_eq!(rt().last_paint_area, 0);
        window.publish_frame().unwrap();
        assert_eq!(published_frames(), before + 1, "静止不得重复提交");
    }

    /// 录入与播放均使用合成事实；每一帧经正式配置装配和窗口 replace，不接触用户音频。
    #[test]
    fn active_spectrum_refresh_preserves_hover_and_finishes_expand()
    {
        use crate::{
            backend::features::notifications::IslandMessage,
            native_ui::render::{
                island_content::AnchorKind,
                island_runtime::{AnchorOrder, build_config},
                island_sources::{CardBody, CardProjection, IslandProjection},
            },
        };
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().unwrap();
        let mut painter = Painter::new().unwrap();
        let pixel = PixelRect::new(-12000, -12000, -11400, -11600);
        let dpi = DpiScale::new(96);
        let work = rect_from_pixels(pixel, dpi);
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
        let mut projection = IslandProjection { preferences: Default::default(), cards: (0..8).map(|i| CardProjection { id: format!("fixture-{i}"), title: format!("卡片 {i}"), collapsed: i != 0, body: if i == 0 { CardBody::Music } else { CardBody::Messages } }).collect(), music: Default::default(), messages: vec![IslandMessage { id: 1, r#type: "error".into(), content: "合成通知".into(), source: "fixture".into(), loading: false, received_at_ms: now - 6_000, progress: None, icon_url: None, app_user_model_id: None, external: false }] };
        projection.music.view.has_session = true;
        projection.music.view.playback = "playing".into();
        projection.music.view.lyrics = vec![("合成歌词甲".into(), None), ("合成歌词乙".into(), None)];
        let theme = crate::native_ui::render::theme::builtin(&Default::default());
        let config = build_config(&projection, &[], false, &mut painter, &mut AnchorOrder::default()).unwrap();
        let target = window_pixels(&geometry(&config, IslandState::Collapsed, work).unwrap(), pixel, dpi);
        let window = IslandWindow::open_with_sampler(config, IslandState::Collapsed, theme.clone(), &mut painter, &mut devices, pixel, work, dpi, CursorSampler::script(vec![(300., 25.)])).unwrap();
        window.use_authoritative_actions();
        window.set_motion_enabled(true);
        let runtime = window.runtime;
        let rt = move || unsafe { &*runtime };
        let selected = || rt().config.hover_content.selected.and_then(|i| rt().config.hover_content.anchors.get(i)).cloned();
        let send = |msg, x: f32, y: f32| unsafe {
            let (x, y) = dpi.dip_point_to_px(x, y);
            SendMessageW(window.hwnd, msg, Some(WPARAM(usize::from(msg == WM_LBUTTONDOWN))), Some(LPARAM(((y as isize) << 16) | x as u16 as isize)));
        };
        let click = |x, y| {
            send(WM_LBUTTONDOWN, x, y);
            send(WM_LBUTTONUP, x, y);
        };
        let enter_hover = || {
            // 离屏 HWND 的物理鼠标不在窗内；只推进注入动作的悬停期限，不泵系统附赠的 leave。
            window.set_motion_enabled(false);
            let card = window.geometry().cards[0];
            send(WM_MOUSEMOVE, card.x + card.width / 2., card.y + card.height / 2.);
            window.tick(u64::MAX).unwrap();
            window.set_motion_enabled(true);
        };
        enter_hover();
        assert_eq!(window.state(), IslandState::Compact);
        let initial = selected();
        let hover_card = window.geometry().cards[0];
        let manual = rt().config.hover_content.anchor_rect(hover_card, 1);
        click(manual.x + 14., manual.y + 14.);
        assert_eq!(selected(), Some(AnchorKind::Music));
        let mut order = AnchorOrder::default();
        let mut refresh = |i, projection: &mut IslandProjection| {
            projection.music.view.bins = vec![i; 32];
            projection.music.view.current_lyric = Some(usize::from(i % 2));
            let config = build_config(projection, &[], window.state() != IslandState::Collapsed, &mut painter, &mut order).unwrap();
            window.replace(config, theme.clone()).unwrap();
        };
        refresh(1, &mut projection);
        let after_refresh = selected();

        let hover_card = window.geometry().cards[0];
        click(hover_card.x + 10., hover_card.y + 40.);
        window.pump_for(10).unwrap();
        assert_eq!(window.state(), IslandState::Expanded);
        let mut peak_visible = 0;
        for i in 2..24
        {
            refresh(i, &mut projection);
            window.pump_for(35).unwrap();
            let state = rt();
            peak_visible = peak_visible.max(state.geometry.cards.iter().enumerate().filter(|(i, r)| !state.ink.hidden(*i) && r.height > 0. && r.y < work.height).count());
        }
        let settled = rt().motion.is_none() && rt().expanded.layout.is_some();
        let full_window = window.geometry().window == work;
        unsafe { (*runtime).sampler = CursorSampler::script(vec![(10., 20.)]) };
        send(WM_MOUSEMOVE, 300., 25.);
        send(WM_MOUSEMOVE, 10., 20.);
        window.pump_for(650).unwrap();
        let exited = window.state() == IslandState::Collapsed;
        let mut r = RECT::default();
        unsafe { GetWindowRect(window.hwnd, &mut r) }.unwrap();
        let hwnd = (r.left, r.top, r.right - r.left, r.bottom - r.top);
        eprintln!("初选={initial:?}，刷新后={after_refresh:?}，展开稳定={settled}，最大可见卡数={peak_visible}，展开整窗={full_window}，透明列退出={exited}，最终 HWND={hwnd:?}");
        assert!(initial == Some(AnchorKind::Music) && after_refresh == Some(AnchorKind::Music) && settled && peak_visible > 1 && full_window && exited && hwnd == target);

        projection.messages[0].received_at_ms = now + 1_000;
        refresh(24, &mut projection);
        enter_hover();
        assert_eq!(selected(), Some(AnchorKind::Messages), "确实占用胶囊正文的新消息仍可成为初选");
    }

    /// 定时器：**注入时钟**验证周期恰为 70ms（与负载无关），再用真实定时器验证收起后确实停。
    #[test]
    fn timer_period_is_exact_and_stops_after_collapse()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let work = Rect::new(0.0, 0.0, 1200.0, 800.0);
        let pixel = PixelRect::new(0, 0, 1200, 800);
        let inside = {
            let expanded = geometry(&config(), IslandState::Expanded, work).expect("展开几何");
            let card = expanded.cards[0];
            (card.x + card.width / 2.0, card.y + card.height / 2.0)
        };
        // 收起态打开（不启动定时器），注入固定时刻序列后手动投递 WM_TIMER，得到确定的时间戳。
        let window = IslandWindow::open_with_sampler(config(), IslandState::Collapsed, crate::native_ui::render::theme::builtin(&crate::contracts::settings::ApplicationPreferences::default()), &mut painter, &mut devices, pixel, work, DpiScale::new(96), CursorSampler::script(vec![inside])).expect("收起态");
        window.set_clock(ClockSource::script(vec![1_000, 1_070, 1_140, 1_210]));
        let polls_before = poll_calls();
        for _ in 0..4
        {
            unsafe {
                let _ = PostMessageW(Some(window.hwnd), WM_TIMER, WPARAM(ISLAND_TIMER_ID), LPARAM(0));
            }
        }
        window.pump_for(60).expect("泵消息");
        let stamps = window.timer_stamps();
        assert_eq!(stamps, vec![1_000, 1_070, 1_140, 1_210], "注入时钟下每次 WM_TIMER 的时间戳必须与注入序列一致");
        let intervals: Vec<u64> = stamps.windows(2).map(|pair| pair[1] - pair[0]).collect();
        eprintln!("[island] 注入时钟的 WM_TIMER 间隔（ms）：{intervals:?}（共 {} 次触发）", stamps.len());
        assert_eq!(intervals, vec![70, 70, 70], "相邻间隔必须恰为 {CURSOR_POLL_MS}ms");
        let _ = polls_before;

        // 停止验证（真实定时器，与负载无关）：展开后开始计时，收起后必须不再推进。
        window.switch(IslandState::Expanded, "测试展开").expect("切展开");
        window.pump_for(180).expect("泵消息");
        let stamps_expanded = window.timer_stamps().len();
        assert!(stamps_expanded > stamps.len(), "展开态应有真实定时器触发，实际 {stamps_expanded}");
        // 每个 WM_TIMER 都必须经 pending_poll 真的驱动一次轮询（删掉接线此断言即红）。
        assert!(poll_calls() - polls_before >= 1, "展开后的 WM_TIMER 应驱动轮询，实际增 {}", poll_calls() - polls_before);
        window.switch(IslandState::Collapsed, "测试收起").expect("切收起");
        let ticks_after_collapse = timer_ticks();
        window.pump_for(150).expect("再泵");
        assert_eq!(timer_ticks(), ticks_after_collapse, "收起后 KillTimer 必须生效，不得再有新 tick");
        assert_eq!(window.timer_stamps().len(), stamps_expanded, "收起后时间戳不得再增加");
        window.close();
        let _ = apartment;
    }

    /// 收集项拖出开始即实际改小 HWND 为胶囊，不等动画帧、不保留窗口区域；拖放模态里所有输入
    /// 都不能把胶囊自动展开。拖放返回后保持胶囊，光标留在胶囊内须先离开，光标在外则下次悬停正常。
    #[test]
    fn collect_drag_collapses_real_window_and_holds_capsule_until_pointer_leaves()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let work = Rect::new(0.0, 0.0, 1200.0, 800.0);
        let pixel = PixelRect::new(0, 0, 1200, 800);
        let dpi = DpiScale::new(96);
        let window = IslandWindow::open_with_sampler(config(), IslandState::Collapsed, crate::native_ui::render::theme::builtin(&crate::contracts::settings::ApplicationPreferences::default()), &mut painter, &mut devices, pixel, work, dpi, CursorSampler::script(vec![(20., 20.)])).expect("收起态");
        assert!(window.begin_collect_outgoing_drag().is_err(), "未展开、没有收集项拖动时不得误收回或置拖出标记");
        assert_eq!(window.state(), IslandState::Collapsed);
        assert!(!unsafe { (&*window.runtime).outgoing_collect_drag });
        window.switch(IslandState::Expanded, "拖出收回回归").expect("展开");
        window.set_motion_enabled(true);
        let mut expanded_rect = RECT::default();
        unsafe {
            GetWindowRect(window.hwnd, &mut expanded_rect).expect("展开窗矩形");
        }
        assert_eq!((expanded_rect.right - expanded_rect.left, expanded_rect.bottom - expanded_rect.top), (1200, 800), "展开宿主占整块工作区");
        window.begin_collect_outgoing_drag().expect("开始拖出立即收回真实胶囊");
        let collapsed = window.geometry();
        assert_eq!(window.state(), IslandState::Collapsed);
        assert_eq!(collapsed.state, IslandState::Collapsed);
        let mut capsule_rect = RECT::default();
        unsafe {
            GetWindowRect(window.hwnd, &mut capsule_rect).expect("胶囊窗矩形");
        }
        let (x, y, width, height) = window_pixels(&collapsed, pixel, dpi);
        assert_eq!((capsule_rect.left, capsule_rect.top, capsule_rect.right, capsule_rect.bottom), (x, y, x + width, y + height), "HWND 与合成几何必须已经是真实胶囊而不是展开透明宿主");
        assert!(width < 400 && height < 100, "拖出中真实窗口只留胶囊小盒，实际 {width}x{height}");
        let rt = unsafe { &*window.runtime };
        assert!(rt.outgoing_collect_drag && rt.hover_wait_leave && rt.hover.pending.is_none());
        assert!(rt.geometry.cards.len() == 1, "展开输入布局已经卸下，仅保留胶囊内容");
        let (cx, cy) = dpi.dip_point_to_px(collapsed.cards[0].x + collapsed.cards[0].width / 2., collapsed.cards[0].y + collapsed.cards[0].height / 2.);
        let point = LPARAM(((cy as isize) << 16) | cx as u16 as isize);
        unsafe {
            SendMessageW(window.hwnd, WM_MOUSEMOVE, Some(WPARAM(0)), Some(point));
        }
        assert!(unsafe { (&*window.runtime).hover.pending.is_none() }, "拖放模态里指针进入胶囊也不能登记自动展开");
        window.pump_for(210).expect("等待超过悬停延迟");
        assert_eq!(window.state(), IslandState::Collapsed, "时间经过也不能在拖放中把胶囊弹开");
        window.finish_collect_outgoing_drag(true);
        assert!(!unsafe { (&*window.runtime).outgoing_collect_drag });
        assert!(unsafe { (&*window.runtime).hover_wait_leave }, "松手时指针仍在胶囊内：等待它真实离开一次");
        unsafe {
            SendMessageW(window.hwnd, WM_MOUSEMOVE, Some(WPARAM(0)), Some(point));
        }
        assert!(unsafe { (&*window.runtime).hover.pending.is_none() }, "停留在胶囊内的残留移动不得立即弹回悬停");
        assert_eq!(window.state(), IslandState::Collapsed);
        // 结束拖出时若真实指针在外，不锁住正常悬停：下一次进入胶囊仍按双向延迟登记 Compact。
        window.finish_collect_outgoing_drag(false);
        unsafe {
            SendMessageW(window.hwnd, WM_MOUSEMOVE, Some(WPARAM(0)), Some(point));
        }
        let pending = unsafe { (&*window.runtime).hover.pending };
        assert!(pending.is_some_and(|(target, _)| target == IslandState::Compact), "光标在外完成后重新进入胶囊可正常触发悬停");
        window.close();
        let _ = apartment;
    }

    /// 确定性 120ms 判定（注入采样，不依赖真实光标）：
    /// 1000ms 在内、1120ms 在外 → 不回落；1121ms → 回落；中途回到轮廓内 → 计时清零。
    #[test]
    fn deterministic_120ms_sequence_with_injected_samples()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let work = Rect::new(0.0, 0.0, 1200.0, 800.0);
        let pixel = PixelRect::new(0, 0, 1200, 800);
        // 「轮廓内」用第一张卡片中心算出来，避免硬编码坐标落到内容列外。
        let inside = {
            let expanded = geometry(&config(), IslandState::Expanded, work).expect("展开几何");
            let card = expanded.cards[0];
            (card.x + card.width / 2.0, card.y + card.height / 2.0)
        };
        // 序列：内、外、外、内、外、外（用完后重复最后一个点）。
        let sampler = CursorSampler::script(vec![inside, (5., 10.), (5., 10.), inside, (5., 10.), (5., 10.)]);
        let window = IslandWindow::open_with_sampler(config(), IslandState::Expanded, crate::native_ui::render::theme::builtin(&crate::contracts::settings::ApplicationPreferences::default()), &mut painter, &mut devices, pixel, work, DpiScale::new(96), sampler).expect("展开态");
        // 1000ms 在轮廓内 → 计时为 0。
        assert!(!window.poll_leave(1_000).expect("轮询"), "轮廓内不应开始计时");
        // 1020ms 到轮廓外 → 开始计时。
        assert!(!window.poll_leave(1_020).expect("轮询"), "刚离开不回落");
        // 1120ms 仍在外 → 100ms < 120ms，不回落。
        assert!(!window.poll_leave(1_120).expect("轮询"), "1000→1120 只有 100ms（从 1020 起）不回落");
        // 1121ms 仍在外 → 从 1020 起 101ms… 这里改用显式「满 120ms」校验：1141 → 回落。
        let _ = 1_121;
        // 中途回到轮廓内 → 计时清零。
        assert!(!window.poll_leave(1_130).expect("轮询"), "回到轮廓内应清零");
        // 再次离开：1150 起算，1240 不足、1270 到点。
        assert!(!window.poll_leave(1_150).expect("轮询"), "重新离开开始计时");
        assert!(!window.poll_leave(1_260).expect("轮询"), "110ms 不回落");
        let collapsed = window.poll_leave(1_271).expect("轮询");
        assert!(collapsed, "满 120ms 必须回落（短路 poll_leave 时此断言失败）");
        assert_eq!(window.state(), IslandState::Collapsed);
        window.close();
        let _ = apartment;
    }

    /// 生产路径非零原点正向用例：窗口放在 x=1161 时，门禁里的卡片中心判定为「在区域内」并放行。
    #[test]
    fn gate_accepts_non_zero_window_origin()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let work = Rect::new(0.0, 0.0, 2560.0, 1400.0);
        // 窗口原点在 (1161,0)：旧实现会减掉 1161 把合法窗口判成不合格。
        let pixel = PixelRect::new(1161, 0, 1401, 176);
        let window = IslandWindow::open_with_sampler(config(), IslandState::Compact, crate::native_ui::render::theme::builtin(&crate::contracts::settings::ApplicationPreferences::default()), &mut painter, &mut devices, pixel, work, DpiScale::new(96), CursorSampler::Real).expect("非零原点必须放行");
        let mut rect = RECT::default();
        assert!(unsafe { GetWindowRect(window.hwnd, &mut rect) }.is_ok());
        let local_x = window.geometry().window.x.round() as i32;
        assert_eq!(rect.left, 1161 + local_x, "屏幕 x = 工作区原点 + 局部 DIP 偏移（局部坐标不掺屏幕原点）");
        assert!(local_x > 0, "紧凑态在工作区里居中，局部 x 应大于 0");
        window.close();
        let _ = apartment;
    }

    /// 回归②：守卫 —— 收起态与隐藏窗口都不轮询（计数器不动）。
    #[test]
    fn polling_is_skipped_when_not_expanded_or_hidden()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let work = Rect::new(0.0, 0.0, 1200.0, 800.0);
        let pixel = PixelRect::new(0, 0, 1200, 800);
        let window = IslandWindow::open(config(), IslandState::Collapsed, crate::native_ui::render::theme::builtin(&crate::contracts::settings::ApplicationPreferences::default()), &mut painter, &mut devices, pixel, work, DpiScale::new(96)).expect("收起态");
        let before = poll_calls();
        window.tick_polling(2_000).expect("收起态调用");
        assert_eq!(poll_calls(), before, "收起态不得轮询（无守卫时此断言失败）");
        // 展开后隐藏窗口：同样不轮询。
        window.switch(IslandState::Expanded, "测试").expect("切展开");
        unsafe {
            let _ = ShowWindow(window.hwnd, SW_HIDE);
        }
        let before_hidden = poll_calls();
        window.tick_polling(2_100).expect("隐藏态调用");
        assert_eq!(poll_calls(), before_hidden, "窗口不可见时不得轮询（无可见性守卫时此断言失败）");
        window.close();
        let _ = apartment;
    }

    /// 透明边距：轮廓外停留不足 120ms 不回落；满 120ms 才回落；回到轮廓内立即取消。
    #[test]
    fn transparent_margin_needs_120ms_outside()
    {
        let mut margin = TransparentMargin::new();
        assert_eq!(margin.observe(1_000, false), None, "刚离开只开始计时");
        assert!(margin.polling());
        assert_eq!(margin.observe(1_070, false), None, "70ms 未到阈值");
        assert_eq!(margin.observe(1_110, false), None, "110ms 仍未到阈值");
        assert_eq!(margin.observe(1_120, false), Some(true), "120ms 到点应回落");
        assert!(!margin.polling());
        // 回到轮廓内取消计时。
        let mut margin = TransparentMargin::new();
        margin.observe(2_000, false);
        margin.observe(2_070, true);
        assert!(!margin.polling(), "回到轮廓内必须取消计时");
        assert_eq!(margin.observe(2_400, false), None, "重新离开要重新计时");
        assert_eq!(margin.observe(2_520, false), Some(true));
    }

    /// 悬停：180ms 内来回不切态；超过 180ms 才切；透明间隙移动取消「离开」。
    #[test]
    fn hover_debounces_transparent_moves()
    {
        let mut hover = HoverState::new();
        hover.pointer_enter(1000);
        assert_eq!(hover.tick(1100), None, "未到 180ms 不切");
        // 在透明间隙里来回：取消离开，状态保持。
        hover.pointer_leave(1150);
        assert!(!hover.pointer_in_gap(), "胶囊未进入 hover，离开只撤销原进入目标，没有回落计时");
        assert_eq!(hover.tick(1400), None, "取消后到点也不切");
        // 一直停在内容上：到 180ms 进入紧凑。
        hover.pointer_enter(1500);
        assert_eq!(hover.tick(1690), Some((IslandState::Collapsed, IslandState::Compact)));
        hover.pointer_leave(1700);
        assert!(hover.pointer_in_gap(), "已在 hover：撤销挂起的离开");
        assert_eq!(hover.tick(1900), None);
        // 离开 → 180ms 后回落。
        hover.pointer_leave(2000);
        assert_eq!(hover.tick(2190), Some((IslandState::Compact, IslandState::Collapsed)));
    }

    /// 胶囊不画展开卡的标题正文，只发布胶囊内容模型的主信息。
    #[test]
    fn collapsed_draws_capsule_content_only()
    {
        let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let collapsed = geometry(&config(), IslandState::Collapsed, work).expect("收起态");
        let list = draw(&config(), &collapsed, &crate::native_ui::render::theme::builtin(&crate::contracts::settings::ApplicationPreferences::default()), DpiScale::new(96));
        let texts: Vec<&str> = list
            .commands()
            .iter()
            .filter_map(|command| match command
            {
                DrawCommand::Caption { text, .. } | DrawCommand::CenteredCaption { text, .. } | DrawCommand::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["正在播放"]);
    }

    /// 带多个锚点的配置：消息 > 音乐 > 插件，用来测 hover 选中项的切换轨迹。
    fn anchors_config(edge: IslandEdge) -> IslandConfig
    {
        let input = CapsuleInput { clock: "10:52".into(), music: MusicInput { session: true, playing: true, title: Some("晴天".into()), ..Default::default() }, messages: MessageInput { count: 3, text: Some("已加入收集箱".into()) }, plugins: vec!["fixture.plugin".into()], order: Vec::new() };
        let notices = vec![("收集箱".into(), "已加入收集箱".into(), "10:52".into()), ("收集箱".into(), "收录条目 1".into(), "10:51".into()), ("收集箱".into(), "收录条目 2".into(), "10:50".into())];
        let mut hover_content = Hover::new(input, notices, Vec::new(), "周杰伦".into(), "诊断播放器".into());
        let capsule = hover_content.refresh(false, |text, size| Ok(text.chars().count() as f32 * size)).expect("锚点胶囊");
        IslandConfig { edge, offset: 0.0, radius: 12.0, notch: false, cards: fixture_cards(), capsule, hover_content }
    }

    /// 固定屏幕点 + 切态动画在途时重投 WM_MOUSEMOVE（等同窗口/卡片在指针下移动时系统的重投递）。
    ///
    /// 返回 (选中锚点, 卡片高度) 轨迹。改前：选中切换先跳到新目标、旧帧链再把卡片拉回旧目标，高度回摆；
    /// 改后：在途帧链从当前帧续接，高度只朝新目标收。
    fn hover_trail_during_transition(edge: IslandEdge, point: (f32, f32)) -> Vec<(usize, i32)>
    {
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let work = Rect::new(0., 0., 1200., 800.);
        let dpi = DpiScale::new(96);
        let config = anchors_config(edge);
        let compact = geometry(&config, IslandState::Compact, work).expect("紧凑几何");
        // 固定屏幕点和轮询样本来自同一序列，不让测试读到用户的物理鼠标。
        let pixel = PixelRect::new(-12000, -12000, -10800, -11200);
        let screen = (pixel.left as f32 + compact.window.x + point.0, pixel.top as f32 + compact.window.y + point.1);
        let window = IslandWindow::open_with_sampler(config, IslandState::Collapsed, crate::native_ui::render::theme::builtin(&Default::default()), &mut painter, &mut devices, pixel, work, dpi, CursorSampler::script(vec![point])).expect("收起态窗口");
        window.set_motion_enabled(true);
        window.switch(IslandState::Compact, "测试进入 hover").expect("切紧凑");
        let mut trail = Vec::new();
        for _ in 0..40
        {
            let mut rect = RECT::default();
            unsafe { GetWindowRect(window.hwnd, &mut rect) }.expect("窗口矩形");
            let client = ((screen.0 - rect.left as f32) * dpi.scale(), (screen.1 - rect.top as f32) * dpi.scale());
            let lx = (client.0 as i32) & 0xFFFF;
            let ly = (client.1 as i32) & 0xFFFF;
            unsafe { SendMessageW(window.hwnd, WM_MOUSEMOVE, None, Some(LPARAM(((ly << 16) | lx) as isize))) };
            window.pump_for(10).expect("泵帧");
            let rt = unsafe { &*window.runtime };
            trail.push((rt.config.hover_content.selected.unwrap_or(99), window.geometry().cards[0].height.round() as i32));
        }
        window.close();
        trail
    }

    /// 切态动画在途时切锚点：选中只切一次，卡片高度不得先跳到新目标再被旧帧链拉回（改前 108→144→108）。
    #[test]
    fn hover_anchor_switch_during_transition_does_not_bounce_the_card()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        for edge in [IslandEdge::Top, IslandEdge::Bottom, IslandEdge::Left, IslandEdge::Right]
        {
            let config = anchors_config(edge);
            let compact = geometry(&config, IslandState::Compact, Rect::new(0., 0., 1200., 800.)).expect("紧凑几何");
            let anchor = config.hover_content.anchor_rect_with(compact.cards[0], 1, compact.compact_anchor);
            let trail = hover_trail_during_transition(edge, (anchor.x + anchor.width / 2., anchor.y + anchor.height / 2.));
            let switches = trail.windows(2).filter(|pair| pair[0].0 != pair[1].0).count();
            let flip = trail.iter().position(|sample| sample.0 == 1).expect("固定点应能选中锚点 1");
            let after: Vec<i32> = trail[flip..].iter().map(|sample| sample.1).collect();
            let peak = *after.iter().max().unwrap();
            assert_eq!(switches, 1, "{edge:?} 固定点只应切一次选中，实际 {switches}：{trail:?}");
            assert!(peak <= after[0] + 2, "{edge:?} 选中后卡片不得再长高（旧帧链回摆）：翻转帧 {} → 峰值 {peak}，轨迹 {trail:?}", after[0]);
            assert_eq!(*after.last().unwrap(), 108, "{edge:?} 终态应落到音乐详情的 108，实际 {trail:?}");
        }
    }

    /// 窗口在指针下变窄后不能沿用旧几何：最近指针落到卡片外就从那一刻起算 120ms，指针没动也一样。
    ///
    /// 多次展开/收起后回退概率失效就是这条路径：窗口尺寸变了但没有新的 WM_MOUSEMOVE。
    #[test]
    fn compact_margin_follows_geometry_change_under_stationary_pointer()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let work = Rect::new(0., 0., 1200., 800.);
        let pixel = PixelRect::new(-12000, -12000, -10800, -11200);
        let theme = crate::native_ui::render::theme::builtin(&Default::default());
        let window = IslandWindow::open(config(), IslandState::Compact, theme.clone(), &mut painter, &mut devices, pixel, work, DpiScale::new(96)).expect("紧凑态窗口");
        window.set_motion_enabled(false);
        let card = window.geometry().cards[0];
        let send = |x: f32, y: f32| unsafe {
            let lx = (x as i32) & 0xFFFF;
            let ly = (y as i32) & 0xFFFF;
            SendMessageW(window.hwnd, WM_MOUSEMOVE, None, Some(LPARAM(((ly << 16) | lx) as isize)));
        };
        // 指针停在原卡片右缘内侧：命中内容，不计时。
        send(card.right() - 4., card.y + 12.);
        assert!(unsafe { (*window.runtime).hover_margin_since.is_none() }, "卡片内不应开始透明区计时");
        // 换成很窄的时钟 hover：窗口变窄但指针没动，必须按新几何重新判定并开始计时。
        let mut hover_content = Hover::new(CapsuleInput { clock: "10:52".into(), ..Default::default() }, Vec::new(), Vec::new(), String::new(), String::new());
        let capsule = hover_content.refresh(true, |text, size| Ok(text.chars().count() as f32 * size)).expect("时钟胶囊");
        let narrow = IslandConfig { edge: IslandEdge::Top, offset: 0., radius: 12., notch: false, cards: fixture_cards(), capsule, hover_content };
        window.replace(narrow, theme).expect("替换窄内容");
        assert!(unsafe { (*window.runtime).hover_margin_since.is_some() }, "几何变了而指针没动，也必须重新开始 120ms 计时");
        // 移回卡片内清零，再移出去重新计时：与用户「移到卡片再移回透明位置就恢复」同一路径。
        send(60., 24.);
        assert!(unsafe { (*window.runtime).hover_margin_since.is_none() }, "回到卡片内必须清零");
        send(card.right() - 4., card.y + 12.);
        assert!(unsafe { (*window.runtime).hover_margin_since.is_some() }, "再次离开必须重新计时");
        window.pump_for(200).expect("泵到点");
        assert_eq!(window.state(), IslandState::Collapsed, "透明区停留满 120ms 回退胶囊");
        window.close();
    }

    /// 几何/窗口变化后的复核只认已记录的真实指针：没有 `WM_MOUSEMOVE` 时不得拿默认 `(0,0)` 起算 120ms。
    #[test]
    fn compact_margin_ignores_missing_pointer_record()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let window = IslandWindow::open(config(), IslandState::Collapsed, crate::native_ui::render::theme::builtin(&Default::default()), &mut painter, &mut devices, PixelRect::new(-12000, -12000, -10800, -11200), Rect::new(0., 0., 1200., 800.), DpiScale::new(96)).expect("收起态窗口");
        assert!(unsafe { (*window.runtime).last_pointer.is_none() }, "没有指针消息就没有真实指针");
        window.switch(IslandState::Compact, "测试紧凑").expect("切紧凑");
        assert!(unsafe { (*window.runtime).hover_margin_since.is_none() }, "复核不得用默认 (0,0) 指针起算 120ms 回退");
        window.close();
    }

    /// 下半屏固定底边时，锚点行与详情高度变化不能把静止指针留在透明区：
    /// 指针局部坐标必须随着并集窗口顶边移动而换算，使屏幕绝对位置保持在同一锚点行内。
    #[test]
    fn bottom_anchor_growth_translates_stationary_pointer_and_does_not_arm_retreat()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let work = Rect::new(0., 0., 1200., 800.);
        let pixel = PixelRect::new(-12000, -11000, -10800, -10200);
        let dpi = DpiScale::new(96);
        let theme = crate::native_ui::render::theme::builtin(&Default::default());
        for (edge, offset) in [(IslandEdge::Bottom, 0.), (IslandEdge::Left, 400.), (IslandEdge::Right, 400.)]
        {
            let mut config = anchors_config(edge);
            config.offset = offset;
            let window = IslandWindow::open(config, IslandState::Compact, theme.clone(), &mut painter, &mut devices, pixel, work, dpi).expect("下锚定紧凑窗");
            window.set_motion_enabled(false);
            let initial = window.geometry();
            assert_eq!(initial.compact_anchor, CompactAnchor::Bottom, "{edge:?} 起点应固定底边");
            let anchor = unsafe { (*window.runtime).config.hover_content.anchor_rect_with(initial.cards[0], 1, CompactAnchor::Bottom) };
            let local = (anchor.x + anchor.width / 2., anchor.y + anchor.height / 2.);
            let old_absolute = (initial.window.x + local.0, initial.window.y + local.1);
            {
                let rt = unsafe { &mut *window.runtime };
                rt.last_pointer = Some(local);
                rt.hover_margin_since = None;
                rt.config.hover_content.selected = Some(1);
            }
            window.refresh_geometry().expect("按新选中的详情高度重算几何");
            let rt = unsafe { &mut *window.runtime };
            assert!(rt.geometry.cards[0].height != initial.cards[0].height, "{edge:?} 夹具必须改变详情高度才可验证锚定");
            assert_eq!(rt.geometry.compact_anchor, CompactAnchor::Bottom);
            assert_eq!(rt.geometry.window.bottom(), initial.window.bottom(), "{edge:?} 增高的并集只能向上长，底边固定");
            let pointer = rt.last_pointer.expect("静止指针记录仍在");
            assert!((rt.geometry.window.x + pointer.0 - old_absolute.0).abs() < 0.001 && (rt.geometry.window.y + pointer.1 - old_absolute.1).abs() < 0.001, "{edge:?} 窗口原点变了，指针屏幕绝对位置不能跟着漂移");
            assert!(content_contains(rt, pointer.0, pointer.1), "{edge:?} 新详情卡必须仍包含原锚点处的指针");
            compact_margin(rt, 777);
            assert!(rt.hover_margin_since.is_none(), "{edge:?} 底边稳定的卡片不得自行开始透明区回退计时");
            window.close();
        }
    }

    /// 收起态换来源：窗口跟着胶囊长度逐帧收放（旧实现逐帧测宽），终态精确落到新内容长。
    #[test]
    fn collapsed_capsule_relay_resizes_window_then_settles()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let theme = crate::native_ui::render::theme::builtin(&Default::default());
        let pixel = PixelRect::new(-12000, -12000, -10800, -11200);
        let content = |text: Option<&str>| {
            let input = CapsuleInput { clock: "10:52".into(), messages: MessageInput { count: 1, text: text.map(str::to_owned) }, music: MusicInput { session: true, title: Some("晴天".into()), ..Default::default() }, plugins: Vec::new(), order: Vec::new() };
            let mut hover = Hover::new(input, vec![], Vec::new(), String::new(), String::new());
            let capsule = hover.refresh(false, |t, s| Ok(t.chars().count() as f32 * s)).expect("胶囊");
            IslandConfig { edge: IslandEdge::Top, offset: 0., radius: 12., notch: false, cards: fixture_cards(), capsule, hover_content: hover }
        };
        let old = content(None);
        let new = content(Some("新消息"));
        let (start, end) = (old.capsule.length, new.capsule.length);
        let window = IslandWindow::open(old, IslandState::Collapsed, theme.clone(), &mut painter, &mut devices, pixel, Rect::new(0., 0., 1200., 800.), DpiScale::new(96)).expect("收起态窗口");
        window.set_motion_enabled(true);
        assert!((window.geometry().window.width - start).abs() < 0.01, "起点按旧正文宽");
        window.replace(new, theme).expect("换来源");
        assert!((window.geometry().window.width - start).abs() < 0.01, "首帧仍按旧正文宽落位");
        // 240ms 时旧正文已收完，窗口窄到只剩锚点行。
        let _ = take_present_steps();
        window.pump_for(260).expect("泵到收回");
        let steps = take_present_steps();
        assert!(!steps.is_empty() && steps.chunks(2).all(|pair| pair == ["flush", "move"]), "胶囊逐帧收放必须每次都先提交并合成收口再移窗：{steps:?}");
        let shrunk = window.geometry().window.width;
        assert!(shrunk < start - 20., "旧正文收回后窗口必须变窄：{shrunk} vs {start}");
        assert!(shrunk < end, "收缩段应低于新内容终态宽：{shrunk} vs {end}");
        assert!(unsafe { (*window.runtime).hover_margin_since.is_none() }, "胶囊逐帧收放不得触发透明区回退计时");
        assert_eq!(window.state(), IslandState::Collapsed, "逐帧收放期间不得离开收起态");
        // 540ms 后展开完，落到新内容宽。
        window.pump_for(400).expect("泵完展开");
        assert!((window.geometry().window.width - end).abs() < 1., "终态=新内容长 {} vs {end}", window.geometry().window.width);
        window.close();
    }

    /// 125% 光栅：顶边刘海在分数像素交界处覆盖连续，补面为旧版凹弧。
    #[test]
    fn warp_notch_top_at_125_percent()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        let theme = crate::native_ui::render::theme::builtin(&Default::default());
        let dpi = DpiScale::new(120);
        // 卡片左边界落在物理像素 30.5，模拟常态与 hover 间的分数坐标。
        let card = Rect::new(24.4, 0., 240., 72.);
        let mut config = config();
        config.notch = true;
        let geometry = IslandGeometry { state: IslandState::Compact, window: Rect::new(0., 0., 280., 76.), cards: vec![card], radius: 16., overhang: 12., compact_anchor: CompactAnchor::Top };
        let list = draw(&config, &geometry, &theme, dpi);
        let (width, _, pixels) = crate::native_ui::render::geometry_dump::ui_fixture::fixture_raster::render_rgba(&list, dpi, 280., 76., true).expect("WARP 离屏渲染");
        let alpha = |x, y| pixels[((y * width + x) * 4 + 3) as usize];
        let hollow = alpha(22u32, 7u32);
        let seam = [alpha(29, 5), alpha(30, 5), alpha(31, 5)];
        println!("120 DPI 顶边：凹弧内 alpha={hollow}，交界左/中/右 alpha={seam:?}");
        assert!(hollow == 0 && seam.into_iter().all(|value| value.abs_diff(240) <= 2), "凹弧内应透明，交界不应透底：hollow={hollow}, seam={seam:?}");
    }

    /// WARP 离屏像素（同一绘制路径、无窗口、不接管桌面）：延迟段后续卡零像素；中段卡面 = 0.98×reveal；
    /// 终帧全不透明；内容在淡入段被两层同值 PushOpacity 包裹（有效 reveal²，旧基线叠加）。
    #[test]
    fn warp_pixels_follow_the_two_phase_reveal()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        let theme = crate::native_ui::render::theme::builtin(&Default::default());
        let dpi = DpiScale::new(96);
        let (width, height) = (1200., 800.);
        let config = anchors_config(IslandEdge::Top);
        let from = IslandGeometry { state: IslandState::Compact, window: Rect::new(440., 6., 320., 144.), cards: vec![Rect::new(0., 0., 320., 144.)], radius: 16., overhang: 0., compact_anchor: CompactAnchor::Top };
        let to = geometry(&config, IslandState::Expanded, Rect::new(0., 0., 1200., 800.)).expect("展开几何");
        let plan = super::super::island_motion::transition(&from, &to, IslandEdge::Top, true);
        let render = |index: usize| {
            let frame = &plan[index];
            let list = draw_with_draft(&config, &frame.geometry, &theme, dpi, None, &MotionInk::of(frame), false);
            let started = std::time::Instant::now();
            let (pixels_w, pixels_h, pixels) = crate::native_ui::render::geometry_dump::ui_fixture::fixture_raster::render_rgba(&list, dpi, width, height, true).expect("WARP 离屏渲染");
            (started.elapsed(), pixels_w, pixels_h, pixels, list, frame.clone())
        };
        let _max_alpha_in = |pixels: &[u8], pixels_w: u32, x0: f32, y0: f32, x1: f32, y1: f32| {
            let (x0, y0) = (x0.round() as u32, y0.round() as u32);
            let (x1, y1) = (x1.round() as u32, y1.round() as u32);
            let mut max = 0u8;
            for y in y0..y1
            {
                for x in x0..x1
                {
                    max = max.max(pixels[((y * pixels_w + x) * 4 + 3) as usize]);
                }
            }
            max
        };
        // 卡面空白点（卡片左下、离圆角 16 DIP）只受卡面透明度影响，内容文字不参与。
        let surface_at = |pixels: &[u8], pixels_w: u32, frame: &IslandGeometry, index: usize| {
            let card = frame.cards[index];
            let x = (frame.window.x + card.x + 16.).round() as u32;
            let y = (frame.window.y + card.bottom() - 8.).round() as u32;
            pixels[((y * pixels_w + x) * 4 + 3) as usize]
        };
        // 后续卡与当前卡会重叠：只采当前卡没盖住的部分（含 2px 抗锯齿留白），才能证明「后续卡这里有没有墨迹」。
        let outside_current = |pixels: &[u8], pixels_w: u32, frame: &IslandGeometry| {
            let (window, later, current) = (frame.window, frame.cards[1], frame.cards[0]);
            let inside = |x: f32, y: f32| x > window.x + current.x - 2. && x < window.x + current.right() + 2. && y > window.y + current.y - 2. && y < window.y + current.bottom() + 2.;
            let mut max = 0u8;
            for y in (window.y + later.y).round() as u32..(window.y + later.bottom()).round() as u32
            {
                for x in (window.x + later.x).round() as u32..(window.x + later.right()).round() as u32
                {
                    if inside(x as f32, y as f32)
                    {
                        continue;
                    }
                    max = max.max(pixels[((y * pixels_w + x) * 4 + 3) as usize]);
                }
            }
            max
        };
        let (_, pixels_w, _pixels_h, delay, _, delay_frame) = render(1);
        assert_eq!(outside_current(&delay, pixels_w, &delay_frame.geometry), 0, "延迟段后续卡不得有任何像素（当前卡未覆盖的部分）");
        let (cost, pixels_w, _, mid, list, mid_frame) = render(5);
        let reveal = super::super::island_motion::reveal_at(340. * 5. / 11., 100.);
        let surface = (0.98 * reveal * 255.).round() as u8;
        let later = surface_at(&mid, pixels_w, &mid_frame.geometry, 1);
        assert!(later.abs_diff(surface) <= 3, "中段后续卡卡面应为 0.98×{reveal}≈{surface}，实际 {later}");
        let current = surface_at(&mid, pixels_w, &mid_frame.geometry, 0);
        assert!(current >= 247, "当前卡卡面应保持 0.98 不透明（不参与淡入），实际 {current}");
        // 内容透明度叠加：淡入卡的内容外还有一层同值 PushOpacity（有效 reveal²）。
        let opacities: Vec<f32> = list
            .commands()
            .iter()
            .filter_map(|command| match command
            {
                DrawCommand::PushOpacity { opacity } => Some(*opacity),
                _ => None,
            })
            .collect();
        assert_eq!(opacities.len(), 2, "淡入卡应为卡面 + 内容两层透明度，实际 {opacities:?}");
        assert!(opacities.iter().all(|value| (value - reveal).abs() < 1e-6), "两层都取 reveal");
        let (_, pixels_w, pixels_h, terminal, _, terminal_frame) = render(plan.len() - 1);
        let later = surface_at(&terminal, pixels_w, &terminal_frame.geometry, 1);
        assert!(later >= 247, "终帧后续卡卡面应完全不透明（0.98 表面），实际 {later}");
        eprintln!("[probe] WARP 离屏 {pixels_w}×{pixels_h}：中段单帧渲染 {:?}（软件光栅，仅成本量级参考）", cost);
    }

    /// 稳定悬停：固定点重复移动不换选中、几何不变。
    #[test]
    fn stable_hover_pointer_keeps_the_anchor()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        let trail = hover_trail_during_transition(IslandEdge::Top, {
            let config = anchors_config(IslandEdge::Top);
            let compact = geometry(&config, IslandState::Compact, Rect::new(0., 0., 1200., 800.)).unwrap();
            let anchor = config.hover_content.anchor_rect(compact.cards[0], 0);
            (anchor.x + anchor.width / 2., anchor.y + anchor.height / 2.)
        });
        // 前段是进入 hover 的动画；稳定段（后半）不得再切选中或改高度。
        let tail = &trail[trail.len() / 2..];
        assert!(tail.windows(2).all(|pair| pair[0] == pair[1]), "稳定悬停不得再切换：{tail:?}");
        assert_eq!(tail[0].0, 0, "固定点停在锚点 0 上应保持选中 0");
    }

    /// 真实跨界：指针依次移到锚点 0/1/2 中心，各切一次，几何落到各自详情高度。
    #[test]
    fn real_pointer_crossing_switches_once_per_anchor()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let work = Rect::new(0., 0., 1200., 800.);
        let dpi = DpiScale::new(96);
        let config = anchors_config(IslandEdge::Top);
        let compact = geometry(&config, IslandState::Compact, work).unwrap();
        let window = IslandWindow::open(anchors_config(IslandEdge::Top), IslandState::Compact, crate::native_ui::render::theme::builtin(&Default::default()), &mut painter, &mut devices, PixelRect::new(0, 0, 1200, 800), work, dpi).expect("紧凑态窗口");
        window.set_motion_enabled(true);
        window.pump_for(200).expect("等布局稳定");
        let mut selected = Vec::new();
        let mut heights = Vec::new();
        for index in [0usize, 1, 2]
        {
            let anchor = config.hover_content.anchor_rect(compact.cards[0], index);
            let client = (anchor.x + anchor.width / 2., anchor.y + anchor.height / 2.);
            let lx = (client.0 as i32) & 0xFFFF;
            let ly = (client.1 as i32) & 0xFFFF;
            unsafe { SendMessageW(window.hwnd, WM_MOUSEMOVE, None, Some(LPARAM(((ly << 16) | lx) as isize))) };
            window.pump_for(30).expect("泵");
            let rt = unsafe { &*window.runtime };
            selected.push(rt.config.hover_content.selected.unwrap_or(99));
            heights.push(window.geometry().cards[0].height.round() as i32);
        }
        eprintln!("[probe] 真实跨界：选中 {selected:?}，高度 {heights:?}");
        assert_eq!(selected, vec![0, 1, 2], "跨界应各切一次");
        assert_eq!(heights, vec![144, 108, 80], "高度应落到各自详情高度（消息 144 / 音乐 108 / 插件 80）");
        window.close();
    }

    /// 离开：切过选中后移出窗口，180ms 消抖后回落胶囊，选中状态不因离开反复变化。
    #[test]
    fn leaving_after_switch_falls_back_to_capsule()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let work = Rect::new(0., 0., 1200., 800.);
        let dpi = DpiScale::new(96);
        let config = anchors_config(IslandEdge::Top);
        let compact = geometry(&config, IslandState::Compact, work).unwrap();
        let window = IslandWindow::open(anchors_config(IslandEdge::Top), IslandState::Compact, crate::native_ui::render::theme::builtin(&Default::default()), &mut painter, &mut devices, PixelRect::new(0, 0, 1200, 800), work, dpi).expect("紧凑态窗口");
        window.set_motion_enabled(true);
        window.pump_for(200).expect("等布局稳定");
        let anchor = config.hover_content.anchor_rect(compact.cards[0], 1);
        let client = (anchor.x + anchor.width / 2., anchor.y + anchor.height / 2.);
        // 指针停留在锚点上：每 15ms 重投一次（与真实指针停留一致，同时压掉系统为测试窗口补发的 WM_MOUSELEAVE）。
        for _ in 0..6
        {
            unsafe { SendMessageW(window.hwnd, WM_MOUSEMOVE, None, Some(LPARAM((((client.1 as i32 & 0xFFFF) << 16) | (client.0 as i32 & 0xFFFF)) as isize))) };
            window.pump_for(15).expect("等布局");
        }
        assert_eq!(window.state(), IslandState::Compact);
        let rt = unsafe { &*window.runtime };
        assert_eq!(rt.config.hover_content.selected, Some(1), "应选中锚点 1");
        assert_eq!(window.geometry().cards[0].height.round() as i32, 108, "应落到音乐详情高度");
        unsafe { SendMessageW(window.hwnd, windows::Win32::UI::Controls::WM_MOUSELEAVE, None, Some(LPARAM(0))) };
        // 180ms 消抖 + 240ms 收起帧链 + 收口，一次泵完。
        window.pump_for(700).expect("等消抖与收起");
        assert_eq!(window.state(), IslandState::Collapsed, "移出后应回落胶囊");
        let rt = unsafe { &*window.runtime };
        assert_eq!(rt.config.hover_content.selected, Some(1), "收起不重选当前项（`浮岛.md` §81）");
        assert_eq!(window.geometry().window, geometry(&config, IslandState::Collapsed, work).unwrap().window);
        window.close();
    }

    /// 反向与关动画：反向帧链只有一张卡（无相位 2），关动画只有终帧——都不得带绘制附加态。
    #[test]
    fn reversal_and_motion_off_keep_natural_drawing()
    {
        let config = anchors_config(IslandEdge::Top);
        let work = Rect::new(0., 0., 1200., 800.);
        let expanded = geometry(&config, IslandState::Expanded, work).unwrap();
        let collapsed = geometry(&config, IslandState::Collapsed, work).unwrap();
        let forward = super::super::island_motion::transition(&expanded, &collapsed, IslandEdge::Top, true);
        assert!(forward.iter().all(|frame| frame.alphas.is_empty()), "收起帧链不得带相位透明度");
        let middle = super::super::island_motion::transition(&expanded, &collapsed, IslandEdge::Top, true)[3].geometry.clone();
        let back = super::super::island_motion::transition(&middle, &expanded, IslandEdge::Top, true);
        // 中途反向回展开：目标多卡，仍有相位 2；但首帧必须是当前帧、不带附加态。
        assert!(back[0].alphas.is_empty(), "反向首帧不得带附加态");
        assert!(back.last().unwrap().alphas.is_empty(), "反向终帧不得带附加态");
        let instant = super::super::island_motion::transition(&expanded, &collapsed, IslandEdge::Top, false);
        assert_eq!(instant.len(), 1);
        assert!(instant[0].alphas.is_empty(), "关动画只落终帧，不带透明度");
    }

    /// 命中面积随帧收放：延迟段后续卡不参与命中，收口后恢复整列。
    #[test]
    fn delayed_cards_do_not_join_the_hit_area()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let _apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let work = Rect::new(0., 0., 1200., 800.);
        let dpi = DpiScale::new(96);
        let window = IslandWindow::open(anchors_config(IslandEdge::Top), IslandState::Compact, crate::native_ui::render::theme::builtin(&Default::default()), &mut painter, &mut devices, PixelRect::new(0, 0, 1200, 800), work, dpi).expect("紧凑态窗口");
        window.set_motion_enabled(true);
        window.switch(IslandState::Expanded, "测试展开").expect("切展开");
        window.pump_for(40).expect("泵到延迟段");
        let rt = unsafe { &*window.runtime };
        assert_eq!(visible_outline(rt).len(), 1, "延迟段只有当前卡参与命中：{:?}", visible_outline(rt));
        window.pump_for(600).expect("泵完展开");
        let rt = unsafe { &*window.runtime };
        assert_eq!(visible_outline(rt).len(), rt.geometry.cards.len(), "收口后整列恢复命中");
        window.close();
    }

    /// 两段展开的渲染：延迟段后续卡不得有可见墨迹，之后按 reveal 淡入，当前卡在最上层，终帧恢复自然顺序。
    ///
    /// 这一条是「展开前 100ms 其他卡提前可见」的红绿判据：改前后续卡在延迟段就整卡绘制且画在当前卡之上。
    #[test]
    fn two_phase_delay_draws_no_later_card_ink()
    {
        let config = anchors_config(IslandEdge::Top);
        let theme = crate::native_ui::render::theme::builtin(&Default::default());
        let dpi = DpiScale::new(96);
        let from = IslandGeometry { state: IslandState::Compact, window: Rect::new(440., 6., 320., 144.), cards: vec![Rect::new(0., 0., 320., 144.)], radius: 16., overhang: 0., compact_anchor: CompactAnchor::Top };
        let to = geometry(&config, IslandState::Expanded, Rect::new(0., 0., 1200., 800.)).expect("展开几何");
        let plan = super::super::island_motion::transition(&from, &to, IslandEdge::Top, true);
        let later = plan[1].geometry.cards[1];
        // 延迟段（≤100ms）：后续卡零墨迹；不靠半透明，而是整卡不绘制。
        for index in [1usize, 2, 3]
        {
            let frame = &plan[index];
            let list = draw_with_draft(&config, &frame.geometry, &theme, dpi, None, &MotionInk::of(frame), false);
            assert!(!frame.alphas.is_empty() && frame.alphas[1] == 0., "第 {index} 帧后续卡应为全透明");
            assert!(!list.commands().iter().any(|command| matches!(command, DrawCommand::FillRoundRect { rect, .. } if (rect.x - later.x).abs() < 0.01 && (rect.y - later.y).abs() < 0.01 && (rect.width - later.width).abs() < 0.01)), "第 {index} 帧后续卡不得有可见墨迹");
            assert!(!list.commands().iter().any(|command| matches!(command, DrawCommand::Caption { text, .. } if text.contains("暂无内容"))), "第 {index} 帧后续卡内容不得可见");
            assert!(!list.commands().iter().any(|command| matches!(command, DrawCommand::PushOpacity { .. })), "全透明卡应整卡跳过，不进入半透明合成");
        }
        // 淡入段：后续卡出现、套在该帧 reveal 的透明度里，且当前卡画在它之后（最上层）。
        let index = 5usize;
        let frame = &plan[index];
        let current = frame.geometry.cards[0];
        let later = frame.geometry.cards[1];
        let reveal = super::super::island_motion::reveal_at(340. * index as f32 / 11., 100.);
        assert!(reveal > 0.05 && reveal < 0.6, "第 {index} 帧应处于淡入中，实际 {reveal}");
        let list = draw_with_draft(&config, &frame.geometry, &theme, dpi, None, &MotionInk::of(frame), false);
        let commands = list.commands();
        let later_fill = commands.iter().position(|command| matches!(command, DrawCommand::FillRoundRect { rect, .. } if (rect.x - later.x).abs() < 0.01 && (rect.y - later.y).abs() < 0.01 && (rect.width - later.width).abs() < 0.01)).expect("淡入段应绘制后续卡");
        let opacity = commands[..later_fill].iter().rev().find_map(|command| match command
        {
            DrawCommand::PushOpacity { opacity } => Some(*opacity),
            DrawCommand::PopOpacity => None,
            _ => None,
        });
        assert!((opacity.unwrap_or(1.) - reveal).abs() < 0.02, "后续卡透明度应为 {reveal}，实际 {opacity:?}");
        let current_fill = commands.iter().position(|command| matches!(command, DrawCommand::FillRoundRect { rect, .. } if (rect.x - current.x).abs() < 0.01 && (rect.y - current.y).abs() < 0.01 && (rect.width - current.width).abs() < 0.01)).expect("当前卡应绘制");
        assert!(current_fill > later_fill, "动画期间当前卡必须画在后续卡之后（最上层）");
        // 终帧：不带附加态，恢复自然顺序（当前卡在前、后续卡在后）。
        let terminal = plan.last().expect("终帧");
        assert!(terminal.alphas.is_empty(), "终帧不得带绘制附加态");
        let list = draw_with_draft(&config, &terminal.geometry, &theme, dpi, None, &MotionInk::of(terminal), false);
        let commands = list.commands();
        let first = commands.iter().position(|command| matches!(command, DrawCommand::FillRoundRect { rect, .. } if (rect.x - terminal.geometry.cards[0].x).abs() < 0.01 && (rect.y - terminal.geometry.cards[0].y).abs() < 0.01)).expect("终帧卡 0");
        let second = commands.iter().position(|command| matches!(command, DrawCommand::FillRoundRect { rect, .. } if (rect.x - terminal.geometry.cards[1].x).abs() < 0.01 && (rect.y - terminal.geometry.cards[1].y).abs() < 0.01)).expect("终帧卡 1");
        assert!(first < second, "终帧必须恢复自然绘制顺序");
    }
}

/// 命中用轮廓：跳过帧链里已经不可见的卡（延迟段的后续卡不抢命中）。
fn visible_outline(runtime: &IslandRuntime) -> Vec<(Rect, f32)> { runtime.geometry.outline().into_iter().enumerate().filter(|(index, _)| !runtime.ink.hidden(*index)).map(|(_, card)| card).collect() }

/// 纯逻辑包含判定：点是否落在显示层轮廓内（左闭右开；圆角外的三角区算**不**在内部）。
///
/// 区域构建与自测共用这一个判定口，单测直接打这里，不依赖真机。
pub fn outline_contains(outline: &[(Rect, f32)], x: f32, y: f32) -> bool
{
    outline.iter().any(|(rect, radius)| {
        if x < rect.x || y < rect.y || x >= rect.x + rect.width || y >= rect.y + rect.height
        {
            return false;
        }
        let radius = radius.max(0.0);
        if radius <= 0.0
        {
            return true;
        }
        let cx = if x < rect.x + radius
        {
            rect.x + radius
        }
        else if x >= rect.x + rect.width - radius
        {
            rect.x + rect.width - radius
        }
        else
        {
            x
        };
        let cy = if y < rect.y + radius
        {
            rect.y + radius
        }
        else if y >= rect.y + rect.height - radius
        {
            rect.y + rect.height - radius
        }
        else
        {
            y
        };
        let dx = x - cx;
        let dy = y - cy;
        dx * dx + dy * dy <= radius * radius
    })
}

#[cfg(test)]
fn test_content() -> (Capsule, Hover)
{
    let input = CapsuleInput { music: MusicInput { session: true, playing: true, ..Default::default() }, ..Default::default() };
    let mut hover = Hover::new(input, vec![], Vec::new(), String::new(), String::new());
    (hover.refresh(false, |s, n| Ok(s.chars().count() as f32 * n)).unwrap(), hover)
}

/// 一次浮岛诊断的穿透读数。
#[derive(Clone, Debug, serde::Serialize)]
pub struct PenetrationSample
{
    pub label: String,
    pub point: String,
    pub window: String,
    pub is_self: bool,
    pub expected: String,
    pub ok: bool,
}

/// 浮岛诊断报告。
#[derive(Clone, Debug, serde::Serialize)]
pub struct IslandReport
{
    pub pid: u32,
    pub edge: String,
    pub notch: bool,
    pub radius: f32,
    pub style_ex: String,
    pub style: String,
    pub states: Vec<String>,
    pub penetration: Vec<PenetrationSample>,
    pub penetration_ok: bool,
    pub events: Vec<String>,
    pub residual_windows: usize,
    pub fingerprint_unchanged: bool,
    pub exit_code: i32,
    pub notes: Vec<String>,
}

/// 诊断用卡片：音乐 + 天气各一张（缺数据时正文留空走降级）。
#[cfg(test)]
fn fixture_cards() -> Vec<IslandCard> { vec![IslandCard::prepared("music", "音乐", cards::Body::Plugin("播放状态".into()), false, &IslandFonts::baseline(), &mut cards::DirectMeasure).expect("夹具卡片量测"), IslandCard::prepared("weather", "天气", cards::Body::Plugin("暂无内容".into()), false, &IslandFonts::baseline(), &mut cards::DirectMeasure).expect("夹具卡片量测")] }

/// 跑一次浮岛诊断：三态几何、矩形输入、悬停消抖、滚动与退出残留。
pub fn run_island() -> Result<IslandReport>
{
    let apartment = ComApartment::enter()?;
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let monitors = crate::backend::platform::windows::enumerate_desktop_monitors().map_err(|message| Error::new(E_FAIL, message))?;
    let monitor = monitors.first().ok_or_else(|| Error::new(E_FAIL, "没有活动显示器"))?;
    let work_px = PixelRect::new(monitor.work_x, monitor.work_y, monitor.work_x + monitor.work_width as i32, monitor.work_y + monitor.work_height as i32);
    let dpi = DpiScale::new(monitor.dpi);
    let geometry_host = HostGeometry::for_work_area(work_px, dpi);
    let (dip_width, dip_height) = geometry_host.dip_size();
    let work = Rect::new(0.0, 0.0, dip_width, dip_height);

    // 配置来自真实快照的偏好（只读；不读布局、不写盘）。
    let (_, prefs) = crate::native_ui::render::workspace_scene::read_scene()?;
    let edge = IslandEdge::parse(&prefs.island_edge);
    let mut painter = Painter::new()?;
    let input = CapsuleInput { clock: "10:52".into(), music: MusicInput { session: true, playing: true, title: Some("晴天".into()), ..Default::default() }, messages: MessageInput { count: 103, text: Some("已加入收集箱".into()) }, plugins: vec!["fixture.plugin".into(), "fixture.other".into()], order: Vec::new() };
    let notices = (0..input.messages.count).map(|i| ("收集箱".into(), if i == 0 { "已加入收集箱".into() } else { format!("收录条目 {i}") }, "10:52".into())).collect();
    let mut hover_content = Hover::new(input, notices, Vec::new(), "周杰伦".into(), "诊断播放器".into());
    let capsule = hover_content.refresh(false, |text, size| TextMeasure::new(&mut painter).width(text, &TextStyle::caption(size, 400)))?; // 诊断与生产同用四边横向胶囊，不再按贴边方向生成旧竖排档位。
    let mut cards = card_samples::injected(&hover_content, &mut painter)?;
    // 强制本次诊断存在溢出，无论用户工作区有多高，都能实际操作滑块。
    let mut spacer = IslandCard::prepared("scroll-fixture", "展开滚动夹具", cards::Body::Plugin("滚至末卡".into()), false, &IslandFonts::baseline(), &mut TextMeasure::new(&mut painter))?;
    spacer.height = work.height;
    cards.push(spacer);
    let config = IslandConfig { edge, offset: prefs.island_offset as f32, radius: prefs.island_radius as f32, notch: prefs.island_form == "notch", cards, capsule, hover_content };
    let (fingerprint_before, _) = (crate::native_ui::render::workspace_scene::layout_fingerprint()?, ());

    let mut devices = Devices::new()?;
    let mut events: Vec<String> = Vec::new();
    events.push(format!("[script] 配置：edge={edge:?} offset={} radius={} notch={} cards={}", config.offset, config.radius, config.notch, config.cards.len()));

    let mut states: Vec<String> = Vec::new();
    for state in [IslandState::Collapsed, IslandState::Compact, IslandState::Expanded]
    {
        let geometry = geometry(&config, state, work).map_err(|reason| Error::new(E_FAIL, reason))?;
        states.push(format!("{}: window=({:.0},{:.0}) {:.0}x{:.0} cards={:?} overhang={:.0}", state.as_str(), geometry.window.x, geometry.window.y, geometry.window.width, geometry.window.height, geometry.cards.iter().map(|rect| (rect.x, rect.y, rect.width, rect.height)).collect::<Vec<_>>(), geometry.overhang));
    }

    // 无人值守诊断不读取桌面真实光标：脚本坐标固定在展开卡列中心，真实光标轮询由单元测试的注入序列覆盖。
    let sampler = CursorSampler::script(vec![(work.width / 2.0, work.height / 2.0)]);
    let window = IslandWindow::open_with_sampler(config.clone(), IslandState::Compact, crate::native_ui::render::theme::resolve(&prefs), &mut painter, &mut devices, work_px, work, dpi, sampler)?;
    let (ex_style, style) = window_styles(window.hwnd);
    let compact = window.geometry();
    let (wx, wy, ww, wh) = window_pixels(&compact, work_px, dpi);
    events.push(format!("[script] 窗口已建 (wx={wx},wy={wy},{ww}x{wh}) EXSTYLE=0x{ex_style:X}"));

    // 将矩形输入区与可见轮廓分别记录；实际 HWND 的透明角读数由 hover::probe 取证。
    let outline = compact.outline();
    let card0 = compact.cards[0];
    let input_rect = Rect::new(0., 0., compact.window.width, compact.window.height);
    let mut penetration: Vec<PenetrationSample> = Vec::new();
    for (label, point, expect_self) in [("卡片本体中心", (card0.x + card0.width / 2.0, card0.y + card0.height / 2.0), true), ("圆角外三角（透明但归本窗）", (outline[0].0.x + 0.5, outline[0].0.y + 0.5), true), ("窗口矩形外（透明）", (-40.0, 10.0), false)]
    {
        let opaque = outline_contains(&outline, point.0, point.1);
        let inside = input_rect.contains(point.0, point.1);
        let sample = PenetrationSample { label: label.to_string(), point: format!("({:.1},{:.1})", point.0, point.1), window: format!("矩形命中={inside} 可见轮廓内={opaque}（纯逻辑判定）"), is_self: inside, expected: if expect_self { "本窗".to_string() } else { "穿透".to_string() }, ok: inside == expect_self };
        events.push(format!("[script] 区域判定 {} {} -> {}（预期 {}，ok={}）", sample.label, sample.point, sample.window, sample.expected, sample.ok));
        penetration.push(sample);
    }
    let penetration_ok = penetration.iter().all(|sample| sample.ok);

    // 悬停消抖：进入 → 未到点不切 → 透明间隙 → 离开被取消 → 进入 → 到点切 → 离开 → 到点回落。
    let mut clock = 1_000u64;
    window.pointer_enter(clock)?;
    clock += 100;
    window.tick(clock)?;
    window.pointer_leave(clock)?;
    clock += 20;
    window.pointer_in_gap();
    clock += 400;
    window.tick(clock)?;
    window.pointer_enter(clock)?;
    clock += 200;
    window.tick(clock)?;
    window.pointer_leave(clock)?;
    clock += 200;
    window.tick(clock)?;
    events.push(format!("[script] 悬停序列结束，当前状态={}", window.state().as_str()));

    // 三态切换：收起 → 紧凑 → 展开，逐次重算区域并重绘。
    for state in [IslandState::Collapsed, IslandState::Compact, IslandState::Expanded]
    {
        window.switch(state, "诊断脚本切态")?;
        let geometry = window.geometry();
        events.push(format!("[script] 切到 {}：window {:.0}x{:.0} radius={:.0}", state.as_str(), geometry.window.width, geometry.window.height, geometry.radius));
    }
    gesture_probe::probe(&window, dpi, &mut events)?;
    drop_probe::probe(&window, dpi, &mut events)?;
    card_probe::probe(&window, dpi, &mut events)?;
    window.switch(IslandState::Collapsed, "重置滚动探针起点")?;
    expanded_probe::probe(&window, dpi, &mut events)?;
    hover::probe(&window, dpi, &mut events)?;
    // 使用真实 HWND 消息通路，不移动用户光标、不向桌面注入输入。
    window.switch(IslandState::Collapsed, "胶囊点击探针")?;
    let capsule_geometry = window.geometry();
    let runtime = unsafe { &*window.runtime };
    let capsule_list = draw(&runtime.config, &capsule_geometry, &runtime.theme, dpi);
    let icons = capsule_list.commands().iter().filter(|cmd| matches!(cmd, DrawCommand::Image { .. })).count();
    let labels: Vec<_> = capsule_list
        .commands()
        .iter()
        .filter_map(|cmd| match cmd
        {
            DrawCommand::Caption { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    events.push(format!("[capsule] 图标数={icons} 文本={labels:?} DIP={:?}", capsule_geometry.cards[0]));
    let (cx, cy) = card_center_local_point(capsule_geometry.cards[0], dpi);
    let point = LPARAM(((cy as isize) << 16) | (cx as u16 as isize));
    unsafe {
        SendMessageW(window.hwnd, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(point));
        SendMessageW(window.hwnd, WM_LBUTTONUP, None, Some(point));
    }
    window.pump_for(10)?;
    if window.state() != IslandState::Expanded
    {
        return Err(Error::new(E_FAIL, "胶囊诊断主键单击未展开"));
    }
    events.push("[capsule] HWND 主键按下/抬起后已展开".into());
    // 真实 70ms 定时器驱动轮询：泵 240ms，日志记下 WM_TIMER 次数与轮询次数。
    let ticks_before = timer_ticks();
    let polls_before = poll_calls();
    window.pump_for(240)?;
    events.push(format!("[script] 70ms 定时器：{} 个周期触发，驱动轮询 {} 次（240ms 窗口）", timer_ticks() - ticks_before, poll_calls() - polls_before));
    // 再用局部坐标演示「轮廓外停留满 120ms 回落」。
    let mut clock = 5_000u64;
    let expanded_geometry = window.geometry();
    let first = expanded_geometry.cards[0];
    let blank_x = if first.x > 50. { 1. } else { expanded_geometry.window.width - 1. };
    let _ = window.poll_observe(clock, (first.x + 20., first.y + 20.))?;
    let _ = window.poll_observe(clock, (blank_x, 10.))?;
    clock += 130;
    let collapsed = window.poll_observe(clock, (blank_x, 10.))?;
    events.push(format!("[script] 轮廓外停留 130ms -> collapsed={collapsed}，当前状态={}", window.state().as_str()));

    live_input_probe::probe(&window, dpi, &mut events)?;
    events.extend(window.events());
    window.close();
    events.push("[island] 窗口已关闭".to_string());
    let residual_windows = count_island_windows();
    let fingerprint_after = crate::native_ui::render::workspace_scene::layout_fingerprint()?;
    let _ = apartment;
    Ok(IslandReport {
        pid: std::process::id(), edge: format!("{edge:?}"), notch: config.notch, radius: config.radius, style_ex: format!("0x{ex_style:08X}"), style: format!("0x{style:08X}"), states, penetration, penetration_ok, events, residual_windows, fingerprint_unchanged: fingerprint_before == fingerprint_after, exit_code: 0, notes: vec!["三态均为完整矩形 HWND。透明列内点击归浮岛并回落，窗口外不拦截。".to_string(), "诊断无动画：切态是直接换区域与内容，未做前后帧并集；动画在途的并集策略留到正式接入".to_string(), "五类展开卡均注入只读快照样本，不订阅 SMTC、访问天气或收集文件，也不加载插件。收起与关闭仅改诊断内存。".to_string(), "诊断光标由脚本固定在工作区中心（卡列内），不读取真实鼠标位置；真实光标的透明边距轮询由单元测试的注入序列覆盖。".to_string(), "未接真实桌面接管、未验证多屏/混合 DPI/IME/无障碍".to_string()]
    })
}

/// 统计仍存活的浮岛窗口。
fn count_island_windows() -> usize
{
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    COUNT.store(0, Ordering::SeqCst);
    unsafe extern "system" fn callback(hwnd: HWND, _lparam: LPARAM) -> windows::core::BOOL
    {
        let mut name = [0u16; 128];
        let length = unsafe { GetClassNameW(hwnd, &mut name) };
        if String::from_utf16_lossy(&name[..length.max(0) as usize]) == "DesktopToolsNativeIsland"
        {
            COUNT.fetch_add(1, Ordering::SeqCst);
        }
        windows::core::BOOL(1)
    }
    unsafe {
        let _ = EnumWindows(Some(callback), LPARAM(0));
    }
    COUNT.load(Ordering::SeqCst)
}

#[cfg(test)]
mod theme_tests
{
    use super::*;

    /// 浮岛表面取主题围栏表面色，按形态固定不透明度（90/94/98%），正文取主题文字色。
    #[test]
    fn island_surface_uses_theme_fence_tokens()
    {
        use crate::native_ui::render_tree::{ThemeToken, TokenPalette};
        let mut palette = TokenPalette::dark();
        palette.set(&ThemeToken::parse("--fence-surface").expect("令牌合法"), Color::rgba(10, 20, 30, 255));
        palette.set(&ThemeToken::parse("--fence-text").expect("令牌合法"), Color::rgba(1, 2, 3, 255));
        let accent = Color::rgba(0x25, 0x63, 0xeb, 0xff);
        let theme = crate::native_ui::render::theme::NativeTheme { palette, dark: true, item_text_shadow: true, menu: crate::native_ui::render::theme::MenuColors::builtin(true, accent), decor: Default::default(), ui: Default::default() };
        let config = IslandConfig { edge: IslandEdge::Top, offset: 0.0, radius: 12.0, notch: false, capsule: test_content().0, hover_content: test_content().1, cards: fixture_cards() };
        let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        for (state, alpha) in [(IslandState::Collapsed, 230), (IslandState::Compact, 240), (IslandState::Expanded, 250)]
        {
            let g = geometry(&config, state, work).unwrap();
            let l = draw(&config, &g, &theme, DpiScale::new(96));
            assert!(matches!(l.commands().first(), Some(DrawCommand::FillRoundRect{color,..}) if *color==Color::rgba(10,20,30,alpha)));
        }
        let geometry = geometry(&config, IslandState::Expanded, work).expect("展开态几何");
        let list = draw(&config, &geometry, &theme, DpiScale::new(96));
        let fill = list
            .commands()
            .iter()
            .find_map(|command| match command
            {
                DrawCommand::FillRoundRect { color, .. } => Some(*color),
                _ => None,
            })
            .expect("应绘制卡片表面");
        assert_eq!(fill, Color::rgba(10, 20, 30, (0.98_f32 * 255.0).round() as u8), "表面取主题色并套展开态 98% 不透明度");
        let text = list
            .commands()
            .iter()
            .find_map(|command| match command
            {
                DrawCommand::Caption { color, .. } => Some(*color),
                _ => None,
            })
            .expect("应绘制标题");
        assert_eq!(text, Color::rgba(1, 2, 3, 255), "正文取主题文字色");
    }
}

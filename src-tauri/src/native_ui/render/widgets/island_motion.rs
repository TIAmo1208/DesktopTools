//! 浮岛切态形变计划。这里只计算帧，不持有 HWND、业务快照或计时器。
//!
//! 起点取法对齐旧 WebView 基线的参考实现
//! （`build/reference/对照前端/src/features/island/islandMotion.ts` 的 `islandStaggeredFrame`）：
//! 卡片按工作区绝对坐标插值，沿边轴由贴边锚点反推位置、宽度不继承回弹；窗口盒只做裁剪，
//! 尺寸夹在两端点内。逐坐标分别插值 `left` 与 `width` 会让边在终点前冲过头再回位，
//! 观感就是「展开整体先右移再回位」。
//! 并集窗口与两段相位见 `浮岛.md` §53/§51：动画期间窗口固定为两态并集，只在切边界定位。

use super::{
    draw::Rect,
    island::{CompactAnchor, IslandEdge, IslandGeometry, IslandState},
};

const FRAME_MS: u64 = 33; // 不超过 30fps。
const NORMAL_MS: u64 = 240;
#[cfg(test)]
const EXPAND_MS: u64 = 340;
/// 两段相位：其余卡相对当前卡延迟起步（`浮岛.md` §51）。
const STAGGER_MS: f32 = 100.;
/// 回弹上限：端点尺寸的 ±6%（`浮岛.md` §52「尺寸额外限制在端点范围的 ±6% 与工作区内」）。
const BOUNCE: f32 = 0.06;

/// 单次采样得到的形变；不排队，不用旧帧推算后续时间。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MotionFrame
{
    pub geometry: IslandGeometry,
    /// 每卡不透明度；空表示全部不透明（非展开相位 2 的帧）。
    pub alphas: Vec<f32>,
}

/// ease-out-back：终点前峰值约超出 5.3%，只用于外框与高度。
fn ease(t: f32) -> f32
{
    let x = t - 1.;
    (1. + 2.2 * x * x * x + 1.2 * x * x).clamp(0., 1. + BOUNCE)
}

fn lerp(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }

/// 不回弹的进度：宽度与沿边锚点越过终点再回来，就是「先向右撑开、再调整居中」的来源。
fn settle(progress: f32) -> f32 { progress.clamp(0., 1.) }

/// 尺寸回弹：只作用于尺寸，夹在端点尺寸的 ±6% 内。
fn sized(a: f32, b: f32, progress: f32) -> f32 { lerp(a, b, progress).clamp(a.min(b) * (1. - BOUNCE), a.max(b) * (1. + BOUNCE)) }

/// 展开相位 2 的卡片可见度：延迟段完全不可见，之后按 240ms 线性淡入（参考实现 `island.tsx`「相位淡入」）。
pub(crate) fn reveal_at(elapsed_ms: f32, stagger_ms: f32) -> f32
{
    if stagger_ms <= 0.
    {
        return 1.;
    }
    ((elapsed_ms - stagger_ms) / NORMAL_MS as f32).clamp(0., 1.)
}

/// 绘制顺序：当前卡压在其余卡之上（`浮岛.md` §51「动画期间当前卡 z-index 高于其他卡」），无当前卡时自然顺序。
pub(crate) fn draw_order(count: usize, front: Option<usize>) -> Vec<usize>
{
    match front.filter(|index| *index < count)
    {
        Some(front) => (0..count).filter(|index| *index != front).chain(std::iter::once(front)).collect(),
        None => (0..count).collect(),
    }
}

/// 按 240ms 归一化的形变进度；延迟相位与总时长用它（`浮岛.md` §51：两段各自 240ms、末尾重叠）。
fn progress_at(elapsed_ms: f32) -> f32
{
    if elapsed_ms <= 0.
    {
        return 0.;
    }
    if elapsed_ms >= NORMAL_MS as f32
    {
        return 1.;
    }
    ease(elapsed_ms / NORMAL_MS as f32)
}

/// 窗口局部卡片矩形 → 工作区绝对坐标：起点与终点同一坐标系，窗口原点移动不再叠加到内容位移上。
fn absolute(card: Rect, window: Rect) -> Rect { Rect::new(window.x + card.x, window.y + card.y, card.width, card.height) }

/// 两态窗口盒的并集：动画期间固定用它做裁剪，只在切边界定位一次（`浮岛.md` §53）。
pub(crate) fn union_box(a: Rect, b: Rect) -> Rect
{
    let left = a.x.min(b.x);
    let top = a.y.min(b.y);
    let right = a.right().max(b.right());
    let bottom = a.bottom().max(b.bottom());
    Rect::new(left, top, right - left, bottom - top)
}

/// 把几何换算到指定窗口盒的局部坐标：起点帧与终帧都按并集窗口表达，窗口原点不参与内容位移。
pub(crate) fn rebase(geometry: &IslandGeometry, window: Rect) -> IslandGeometry
{
    let cards = geometry.cards.iter().map(|card| Rect::new(geometry.window.x + card.x - window.x, geometry.window.y + card.y - window.y, card.width, card.height)).collect();
    IslandGeometry { state: geometry.state, window, cards, radius: geometry.radius, overhang: geometry.overhang, compact_anchor: geometry.compact_anchor }
}

/// 两套几何的内容是否一致（忽略窗口原点）：重定目标时用它判断要不要换帧链。
pub(crate) fn same_content(a: &IslandGeometry, b: &IslandGeometry) -> bool
{
    a.state == b.state
        && a.radius == b.radius
        && a.overhang == b.overhang
        && a.compact_anchor == b.compact_anchor
        && a.cards.len() == b.cards.len()
        && a.cards.iter().zip(b.cards.iter()).all(|(left, right)| {
            let (left_x, left_y) = (a.window.x + left.x, a.window.y + left.y);
            let (right_x, right_y) = (b.window.x + right.x, b.window.y + right.y);
            (left_x - right_x).abs() < 0.01 && (left_y - right_y).abs() < 0.01 && left.width == right.width && left.height == right.height
        })
}

/// 卡片夹进并集窗口：回弹只允许在窗口内过冲，不能把窗口盒撑大（否则每帧都要重新定位）。
fn clamp_into(rect: Rect, bounds: Rect) -> Rect
{
    let left = rect.x.max(bounds.x);
    let top = rect.y.max(bounds.y);
    let right = rect.right().min(bounds.right());
    let bottom = rect.bottom().min(bounds.bottom());
    Rect::new(left, top, (right - left).max(0.), (bottom - top).max(0.))
}

/// 一张卡的绝对矩形：沿边轴按贴边锚点定位（上下保持同一中心、左右固定贴边侧），宽度不回弹。
fn card_frame(edge: IslandEdge, start: Rect, target: Rect, progress: f32) -> Rect
{
    let width = lerp(start.width, target.width, settle(progress));
    let height = sized(start.height, target.height, progress);
    let (start_center, target_center) = (start.x + start.width / 2., target.x + target.width / 2.);
    let (x, y) = match edge
    {
        // 上下贴边：源与目标同中心时固定目标中心（不逐帧重新取中心）；极限偏移下中心连续过渡，避免首帧跳几十 DIP。
        IslandEdge::Top | IslandEdge::Bottom =>
        {
            let center = if (start_center - target_center).abs() <= 0.5
            {
                target_center
            }
            else
            {
                lerp(start_center, target_center, progress)
            };
            (center - width / 2., lerp(start.y, target.y, progress))
        }
        // 左右贴边：贴边那一侧固定，宽度朝工作区内长或收。
        IslandEdge::Left => (lerp(start.x, target.x, settle(progress)), lerp(start.y, target.y, progress)),
        IslandEdge::Right => (lerp(start.right(), target.right(), settle(progress)) - width, lerp(start.y, target.y, progress)),
    };
    Rect::new(x, y, width, height)
}

/// 一条在所属窗口线程采样的轨道。替换或丢弃它即可撤销，不留帧队列或定时回调。
pub(super) struct Transition
{
    from: MotionFrame,
    pub target: IslandGeometry,
    edge: IslandEdge,
    pub start: u64,
    duration: u64,
}

impl Transition
{
    pub fn new(from: MotionFrame, target: IslandGeometry, edge: IslandEdge, start: u64, expand_ms: u64, normal_ms: u64) -> Self
    {
        let duration = if same_content(&from.geometry, &target) && from.alphas.is_empty()
        {
            0
        }
        else if target.state == IslandState::Expanded
        {
            expand_ms
        }
        else
        {
            normal_ms
        };
        Self { from, target, edge, start, duration }
    }

    /// 截止以同一起点为准；错过的时隙不安排补播。
    pub fn next_after(&self, now: u64) -> Option<u64>
    {
        let elapsed = now.saturating_sub(self.start);
        (elapsed < self.duration).then(|| self.start.saturating_add(((elapsed / FRAME_MS + 1) * FRAME_MS).min(self.duration)))
    }

    pub fn at(&self, now: u64) -> MotionFrame { self.sample(now.saturating_sub(self.start) as f32) }

    fn sample(&self, elapsed: f32) -> MotionFrame
    {
        let (from, to, edge) = (&self.from.geometry, &self.target, self.edge);
        let union = union_box(from.window, to.window);
        if elapsed >= self.duration as f32
        {
            return MotionFrame { geometry: rebase(to, union), alphas: Vec::new() };
        }
        if elapsed <= 0.
        {
            return MotionFrame { geometry: rebase(from, union), alphas: self.from.alphas.clone() };
        }
        // 两段相位只用于多卡的展开：当前卡先走满 240ms，其余卡延迟 100ms 后从当前卡展开矩形弹到各自槽位。
        let stagger = if to.state == IslandState::Expanded && to.cards.len() > 1 { STAGGER_MS } else { 0. };
        // 新出现的卡从当前卡展开槽位起步，已存在的卡保留被打断时的屏幕坐标。
        let anchor = to.cards.first().map_or(from.window, |r| absolute(*r, to.window));
        let progress = progress_at(elapsed);
        let cards = to.cards.iter().enumerate().map(|(index, target)| {
            let start = from.cards.get(index).map_or(anchor, |r| absolute(*r, from.window));
            let card_progress = if index == 0 { progress } else { progress_at(elapsed - stagger) };
            let card = clamp_into(card_frame(edge, start, absolute(*target, to.window), card_progress), union);
            Rect::new(card.x - union.x, card.y - union.y, card.width, card.height)
        }).collect();
        let radius = lerp(from.radius, to.radius, settle(progress));
        let alphas = if stagger > 0.
        {
            (0..to.cards.len())
                .map(|index| {
                    if index == 0
                    {
                        1.
                    }
                    else
                    {
                        lerp(self.from.alphas.get(index).copied().unwrap_or(if index < from.cards.len() { 1. } else { 0. }), 1., reveal_at(elapsed, stagger))
                    }
                })
                .collect()
        }
        else
        {
            Vec::new()
        };
        MotionFrame { geometry: IslandGeometry { state: to.state, window: union, cards, radius, overhang: lerp(from.overhang, to.overhang, progress), compact_anchor: to.compact_anchor }, alphas }
    }
}

/// 几何快照测试等距取样；生产只计算当前时刻的一帧。
#[cfg(test)]
pub(crate) fn transition(from: &IslandGeometry, to: &IslandGeometry, edge: IslandEdge, animated: bool) -> Vec<MotionFrame>
{
    if !animated
    {
        return vec![MotionFrame { geometry: to.clone(), alphas: Vec::new() }];
    }
    let motion = Transition::new(MotionFrame { geometry: from.clone(), alphas: Vec::new() }, to.clone(), edge, 0, EXPAND_MS, NORMAL_MS);
    let steps = motion.duration.div_ceil(FRAME_MS).max(1);
    (0..=steps).map(|step| motion.sample(motion.duration as f32 * (step as f32 / steps as f32))).collect()
}

#[cfg(test)]
mod tests
{
    use super::*;
    fn g(state: IslandState, r: Rect) -> IslandGeometry { IslandGeometry { state, window: r, cards: vec![r], radius: 12., overhang: 0., compact_anchor: CompactAnchor::Top } }
    fn expanded(window: Rect, cards: Vec<Rect>) -> IslandGeometry { IslandGeometry { state: IslandState::Expanded, window, cards, radius: 12., overhang: 0., compact_anchor: CompactAnchor::Top } }

    /// 贴左展开：竖向胶囊 `44` 宽长到展开列 `400`，宽度只向右长，越过目标再回弹就是「整体先右移再回位」。
    #[test]
    fn left_edge_expand_grows_right_without_overshoot()
    {
        let from = IslandGeometry { state: IslandState::Collapsed, window: Rect::new(6., 400., 44., 240.), cards: vec![Rect::new(0., 0., 44., 240.)], radius: 22., overhang: 0., compact_anchor: CompactAnchor::Top };
        let to = expanded(Rect::new(0., 0., 1920., 1040.), vec![Rect::new(6., 387., 400., 70.), Rect::new(6., 465., 400., 90.)]);
        let frames = transition(&from, &to, IslandEdge::Left, true);
        let target_right = to.window.x + to.cards[0].right();
        for (index, frame) in frames.iter().enumerate()
        {
            let card = frame.geometry.cards[0];
            let left = frame.geometry.window.x + card.x;
            let right = frame.geometry.window.x + card.right();
            assert!(right <= target_right + 0.5, "第 {index} 帧右缘 {right:.2} 越过展开目标 {target_right:.2}（先右移再回位）");
            if index == 0
            {
                continue;
            }
            let previous = frames[index - 1].geometry.cards[0];
            assert!(card.width + 0.01 >= previous.width, "第 {index} 帧宽度 {:.2} 小于上一帧 {:.2}，宽度必须单调增长", card.width, previous.width);
            let previous_left = frames[index - 1].geometry.window.x + previous.x;
            assert!((left - previous_left).abs() <= 0.01, "第 {index} 帧左缘 {left:.2} 偏离上一帧 {previous_left:.2}，贴左时左缘必须固定");
        }
    }

    /// 并集窗口：所有动画帧共用同一个窗口盒，运行期才可能只在切边界定位一次。
    #[test]
    fn every_animation_frame_shares_the_union_window()
    {
        let from = IslandGeometry { state: IslandState::Compact, window: Rect::new(764., 6., 392., 120.), cards: vec![Rect::new(0., 0., 392., 120.)], radius: 16., overhang: 0., compact_anchor: CompactAnchor::Top };
        let to = expanded(Rect::new(0., 0., 1920., 1040.), vec![Rect::new(760., 0., 400., 70.), Rect::new(760., 78., 400., 90.)]);
        let frames = transition(&from, &to, IslandEdge::Top, true);
        assert_eq!(frames.len(), 12, "首帧 + 340ms/33ms 的 11 帧");
        assert_eq!(frames[0].geometry.state, IslandState::Compact, "首帧按起点态自己的内容绘制");
        let union = frames[0].geometry.window;
        assert_eq!(union, Rect::new(0., 0., 1920., 1040.), "并集覆盖两态窗口盒");
        assert!(frames.iter().all(|frame| frame.geometry.window == union), "动画期间窗口盒必须固定");
        let terminal = frames.last().unwrap().geometry.clone();
        assert!(same_content(&terminal, &to), "终帧内容必须精确等于目标内容");
    }

    /// 两段展开：当前卡先走满 240ms；其余卡延迟 100ms 起步，起点是当前卡展开矩形（同列同宽，不横向位移）。
    #[test]
    fn two_phase_expand_keeps_later_cards_off_the_horizontal_path()
    {
        let from = IslandGeometry { state: IslandState::Compact, window: Rect::new(764., 6., 392., 120.), cards: vec![Rect::new(0., 0., 392., 120.)], radius: 16., overhang: 0., compact_anchor: CompactAnchor::Top };
        let to = expanded(Rect::new(0., 0., 1920., 1040.), vec![Rect::new(760., 0., 400., 70.), Rect::new(760., 78., 400., 90.), Rect::new(760., 176., 400., 90.)]);
        let frames = transition(&from, &to, IslandEdge::Top, true);
        let anchor = Rect::new(760., 0., 400., 70.);
        for (index, frame) in frames.iter().enumerate().skip(1)
        {
            let elapsed = 340. * (index as f32 / 11.);
            for later in 1..frame.geometry.cards.len()
            {
                let card = frame.geometry.cards[later];
                let absolute = Rect::new(frame.geometry.window.x + card.x, frame.geometry.window.y + card.y, card.width, card.height);
                assert!((absolute.x - anchor.x).abs() <= 0.5 && (absolute.width - anchor.width).abs() <= 0.5, "第 {index} 帧第 {later} 张卡横向离开了展开列：{absolute:?}");
                if elapsed <= 100.
                {
                    assert!(absolute.y <= anchor.bottom() + 0.5, "延迟期间其余卡应停在当前卡展开矩形内，实际 {absolute:?}");
                }
            }
        }
        // 当前卡先到：展开 240ms 时它已到自己的槽位，其余卡仍在途中。
        let at_240 = &frames[8].geometry;
        let first = at_240.cards[0];
        assert!((first.y + at_240.window.y).abs() <= 0.5, "240ms 时当前卡应已到槽位，实际 {:?}", first);
    }

    /// 收起：宽度只向左收，不得先缩到目标以下再胀回（参考实现：back 曲线会「先向内收一下」）。
    #[test]
    fn collapse_shrinks_width_without_undershoot()
    {
        let from = expanded(Rect::new(0., 0., 1920., 1040.), vec![Rect::new(6., 387., 400., 70.), Rect::new(6., 465., 400., 90.)]);
        let to = IslandGeometry { state: IslandState::Collapsed, window: Rect::new(6., 400., 44., 240.), cards: vec![Rect::new(0., 0., 44., 240.)], radius: 22., overhang: 0., compact_anchor: CompactAnchor::Top };
        let frames = transition(&from, &to, IslandEdge::Left, true);
        let mut previous = from.cards[0].width;
        for (index, frame) in frames.iter().enumerate()
        {
            let width = frame.geometry.cards[0].width;
            assert!(width <= previous + 0.01, "第 {index} 帧宽度 {width:.2} 大于上一帧 {previous:.2}，收起必须单调收缩");
            assert!(width + 0.01 >= to.cards[0].width, "第 {index} 帧宽度 {width:.2} 低于收起目标 {:.2}", to.cards[0].width);
            previous = width;
        }
    }

    /// 上下贴边默认居中：源与目标同中心时，每一帧的卡片中心都不许移动（`浮岛.md` §52）。
    #[test]
    fn top_edge_keeps_the_same_center_on_every_frame()
    {
        let from = IslandGeometry { state: IslandState::Collapsed, window: Rect::new(840., 6., 240., 44.), cards: vec![Rect::new(0., 0., 240., 44.)], radius: 22., overhang: 0., compact_anchor: CompactAnchor::Top };
        let to = expanded(Rect::new(0., 0., 1920., 1040.), vec![Rect::new(760., 0., 400., 70.), Rect::new(760., 78., 400., 90.)]);
        for frame in transition(&from, &to, IslandEdge::Top, true)
        {
            let card = frame.geometry.cards[0];
            let center = frame.geometry.window.x + card.x + card.width / 2.;
            assert!((center - 960.).abs() <= 0.5, "默认顶部居中时中心必须固定，实际 {center:.2}");
        }
    }

    /// 展开窗口是裁剪区：并集不超过两态较大者（展开即工作区），卡片回弹被夹在窗口内。
    #[test]
    fn window_size_stays_within_the_larger_endpoint()
    {
        let from = IslandGeometry { state: IslandState::Compact, window: Rect::new(764., 6., 392., 120.), cards: vec![Rect::new(0., 0., 392., 120.)], radius: 16., overhang: 0., compact_anchor: CompactAnchor::Top };
        let to = expanded(Rect::new(0., 0., 1920., 1040.), vec![Rect::new(760., 0., 400., 70.), Rect::new(760., 78., 400., 90.)]);
        for frame in transition(&from, &to, IslandEdge::Top, true)
        {
            assert!(frame.geometry.window.width <= to.window.width, "窗口宽 {:.2} 越出工作区 {:.2}", frame.geometry.window.width, to.window.width);
            assert!(frame.geometry.window.height <= to.window.height, "窗口高 {:.2} 越出工作区 {:.2}", frame.geometry.window.height, to.window.height);
            assert!(frame.geometry.window.x >= to.window.x, "窗口左缘 {:.2} 越出工作区", frame.geometry.window.x);
        }
    }

    /// 窗口是裁剪区：每帧都必须包住所有卡片。贴边偏移把内容压到工作区一侧时，
    /// 只按目标中心反推窗口会偏到另一侧、把卡片整块裁掉。
    #[test]
    fn window_contains_every_card_on_every_frame()
    {
        let work = Rect::new(0., 0., 1920., 1040.);
        // 每项：贴边方向、收起窗口、展开卡片（窗口局部）。第一项即 offset=-900 把内容压到左侧的极限情况。
        let cases = [(IslandEdge::Top, Rect::new(0., 6., 240., 44.), vec![Rect::new(0., 0., 400., 70.), Rect::new(0., 78., 400., 90.)]), (IslandEdge::Bottom, Rect::new(0., 990., 240., 44.), vec![Rect::new(0., 866., 400., 70.), Rect::new(0., 944., 400., 90.)]), (IslandEdge::Left, Rect::new(6., 400., 44., 240.), vec![Rect::new(6., 387., 400., 70.), Rect::new(6., 465., 400., 90.)]), (IslandEdge::Right, Rect::new(1870., 400., 44., 240.), vec![Rect::new(1514., 387., 400., 70.), Rect::new(1514., 465., 400., 90.)])];
        for (edge, window, cards) in cases
        {
            let collapsed = IslandGeometry { state: IslandState::Collapsed, window, cards: vec![Rect::new(0., 0., window.width, window.height)], radius: 22., overhang: 0., compact_anchor: CompactAnchor::Top };
            let expanded = expanded(work, cards);
            for (from, to) in [(&collapsed, &expanded), (&expanded, &collapsed)]
            {
                for (index, frame) in transition(from, to, edge, true).iter().enumerate()
                {
                    let w = frame.geometry.window;
                    for card in &frame.geometry.cards
                    {
                        let (left, top) = (w.x + card.x, w.y + card.y);
                        assert!(left >= w.x - 0.01 && top >= w.y - 0.01 && left + card.width <= w.right() + 0.01 && top + card.height <= w.bottom() + 0.01, "{edge:?} 第 {index} 帧卡片越出窗口：窗口 {w:?} 卡片 {card:?}");
                    }
                }
            }
        }
    }

    /// 中途反向：新帧链必须从最近一帧衔接，锚点不跳变，终点内容精确。
    #[test]
    fn reversing_mid_flight_continues_from_the_latest_frame()
    {
        let top = IslandEdge::Top;
        let collapsed = IslandGeometry { state: IslandState::Collapsed, window: Rect::new(840., 6., 240., 44.), cards: vec![Rect::new(0., 0., 240., 44.)], radius: 22., overhang: 0., compact_anchor: CompactAnchor::Top };
        let expanded = expanded(Rect::new(0., 0., 1920., 1040.), vec![Rect::new(760., 0., 400., 70.), Rect::new(760., 78., 400., 90.)]);
        let forward = transition(&collapsed, &expanded, top, true);
        let middle = forward[4].geometry.clone();
        let back = transition(&middle, &collapsed, top, true);
        assert!(same_content(&back.last().unwrap().geometry, &collapsed), "反向必须精确落回收起态内容");
        assert_eq!(back[0].geometry, middle, "反向首帧必须等于当前所在帧，不跳变");
        let first = &back[0].geometry;
        let center = first.window.x + first.cards[0].x + first.cards[0].width / 2.;
        assert!((center - 960.).abs() <= 0.5, "反向首帧沿用同一中心，实际 {center:.2}");
    }

    /// 帧序列探针：贴左收起→展开的逐帧绝对坐标，供本机验收记录直接引用。
    #[test]
    fn probe_left_edge_expand_frame_sequence()
    {
        let from = IslandGeometry { state: IslandState::Collapsed, window: Rect::new(6., 400., 44., 240.), cards: vec![Rect::new(0., 0., 44., 240.)], radius: 22., overhang: 0., compact_anchor: CompactAnchor::Top };
        let to = expanded(Rect::new(0., 0., 1920., 1040.), vec![Rect::new(6., 387., 400., 70.), Rect::new(6., 465., 400., 90.)]);
        for (index, frame) in transition(&from, &to, IslandEdge::Left, true).iter().enumerate()
        {
            let card = frame.geometry.cards[0];
            let (window, card_left, right) = (frame.geometry.window, frame.geometry.window.x + card.x, frame.geometry.window.x + card.right());
            eprintln!("[probe] 帧{index:02} 窗口=({:.2},{:.2},{:.2},{:.2}) 卡左={card_left:.2} 宽={:.2} 卡右={right:.2}", window.x, window.y, window.width, window.height, card.width);
        }
    }

    /// 各卡轨迹探针：三卡顶部展开，逐帧打印每张卡的绝对矩形（验收记录直接引用）。
    #[test]
    fn probe_two_phase_card_trajectories()
    {
        let from = IslandGeometry { state: IslandState::Compact, window: Rect::new(764., 6., 392., 120.), cards: vec![Rect::new(0., 0., 392., 120.)], radius: 16., overhang: 0., compact_anchor: CompactAnchor::Top };
        let to = expanded(Rect::new(0., 0., 1920., 1040.), vec![Rect::new(760., 0., 400., 70.), Rect::new(760., 78., 400., 90.), Rect::new(760., 176., 400., 90.)]);
        for (index, frame) in transition(&from, &to, IslandEdge::Top, true).iter().enumerate()
        {
            let elapsed = if index == 0 { 0. } else { 340. * (index as f32 / 11.) };
            let cards: Vec<String> = frame.geometry.cards.iter().map(|card| format!("({:.1},{:.1},{:.1},{:.1})", frame.geometry.window.x + card.x, frame.geometry.window.y + card.y, card.width, card.height)).collect();
            eprintln!("[probe] 帧{index:02} t={elapsed:5.1}ms 窗口=({:.0},{:.0},{:.0},{:.0}) 卡=[{}]", frame.geometry.window.x, frame.geometry.window.y, frame.geometry.window.width, frame.geometry.window.height, cards.join(" "));
        }
    }

    /// 相位 2 可见度：延迟段 0，之后 240ms 线性到 1（参考实现同一公式）。
    #[test]
    fn reveal_is_zero_during_the_delay_then_linear()
    {
        assert_eq!(reveal_at(0., 100.), 0.);
        assert_eq!(reveal_at(100., 100.), 0.);
        assert!((reveal_at(220., 100.) - 0.5).abs() < 1e-6, "100→340ms 线性淡入");
        assert_eq!(reveal_at(340., 100.), 1.);
        assert_eq!(reveal_at(400., 100.), 1.);
        assert_eq!(reveal_at(0., 0.), 1., "非相位 2 恒为 1");
    }

    /// 绘制顺序：当前卡最后画（最上层），其余保持自然顺序。
    #[test]
    fn draw_order_puts_the_current_card_last()
    {
        assert_eq!(draw_order(3, None), vec![0, 1, 2]);
        assert_eq!(draw_order(3, Some(0)), vec![1, 2, 0]);
        assert_eq!(draw_order(3, Some(9)), vec![0, 1, 2], "越界当前卡退回自然顺序");
    }

    /// 两段展开的帧透明度：延迟段后续卡为 0，随后线性淡入；终帧不带附加态。
    #[test]
    fn later_cards_are_transparent_during_the_delay()
    {
        let from = IslandGeometry { state: IslandState::Compact, window: Rect::new(440., 6., 320., 144.), cards: vec![Rect::new(0., 0., 320., 144.)], radius: 16., overhang: 0., compact_anchor: CompactAnchor::Top };
        let to = expanded(Rect::new(0., 0., 1200., 800.), vec![Rect::new(400., 0., 400., 86.), Rect::new(400., 94., 400., 86.)]);
        let frames = transition(&from, &to, IslandEdge::Top, true);
        for (index, frame) in frames.iter().enumerate().skip(1)
        {
            let elapsed = 340. * (index as f32 / 11.);
            if index == frames.len() - 1
            {
                assert!(frame.alphas.is_empty(), "终帧不得带透明度，保持自然顺序与全不透明");
                continue;
            }
            assert_eq!(frame.alphas[0], 1., "当前卡始终不透明");
            let expected = reveal_at(elapsed, 100.);
            assert!((frame.alphas[1] - expected).abs() < 1e-6, "第 {index} 帧后续卡透明度应为 {expected}");
            if elapsed <= 100.
            {
                assert_eq!(frame.alphas[1], 0., "延迟段后续卡必须完全不可见（第 {index} 帧 {elapsed}ms）");
            }
        }
    }

    #[test]
    fn reduced_motion_commits_only_final_frame()
    {
        let b = g(IslandState::Collapsed, Rect::new(0., 0., 100., 44.));
        let e = g(IslandState::Expanded, Rect::new(0., 0., 800., 600.));
        let f = transition(&b, &e, IslandEdge::Top, false);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].geometry, e);
    }

    #[test]
    fn expanded_uses_bounded_thirty_fps_frames_and_exact_terminal_geometry()
    {
        let b = g(IslandState::Collapsed, Rect::new(100., 6., 100., 44.));
        let e = g(IslandState::Expanded, Rect::new(0., 0., 1920., 1040.));
        let f = transition(&b, &e, IslandEdge::Top, true);
        assert_eq!(f.last().unwrap().geometry, e);
        assert!(f.len() >= 11 && f.len() <= 13);
        let motion = Transition::new(MotionFrame { geometry: b, alphas: vec![] }, e.clone(), IslandEdge::Top, 1000, EXPAND_MS, NORMAL_MS);
        assert_eq!(motion.next_after(1100), Some(1132));
        assert_ne!(motion.at(1100), motion.at(1033), "晚醒 100ms 不补播第一个时隙");
        assert_eq!(motion.next_after(1400), None);
        assert_eq!(motion.at(1400).geometry, e);
    }

    /// 切态时长由调用方传入：覆盖声明不同毫秒数时终止时刻随之前后移动。
    #[test]
    fn transition_uses_supplied_durations()
    {
        let b = g(IslandState::Collapsed, Rect::new(100., 6., 100., 44.));
        let e = g(IslandState::Expanded, Rect::new(0., 0., 1920., 1040.));
        let fast = Transition::new(MotionFrame { geometry: b.clone(), alphas: vec![] }, e.clone(), IslandEdge::Top, 0, 500, 200);
        let normal = Transition::new(MotionFrame { geometry: b, alphas: vec![] }, e, IslandEdge::Top, 0, EXPAND_MS, NORMAL_MS);
        assert_eq!(fast.next_after(450), Some(462), "500ms 轨道在 450ms 时仍有下一帧");
        assert_eq!(normal.next_after(450), None, "340ms 轨道在 450ms 时已到终点");
    }

    #[test]
    fn ordinary_transition_uses_240ms_budget()    {
        let a = g(IslandState::Collapsed, Rect::new(0., 0., 100., 44.));
        let b = g(IslandState::Compact, Rect::new(0., 0., 320., 120.));
        let f = transition(&a, &b, IslandEdge::Top, true);
        assert_eq!(f.len(), 9, "首帧 + 240ms/33ms 的 8 帧");
        assert_eq!(f.last().unwrap().geometry, b);
    }
}

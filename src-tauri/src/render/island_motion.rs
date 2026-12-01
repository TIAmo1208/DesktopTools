//! 浮岛切态形变计划。这里只计算帧，不持有 HWND、业务快照或计时器。

use super::{
    draw::Rect,
    island::{IslandGeometry, IslandState},
};

const FRAME_MS: u64 = 33; // 不超过 30fps。
const NORMAL_MS: u64 = 240;
const EXPAND_MS: u64 = 340;

/// 一帧形变；`delay_ms` 是上一帧提交后到本帧的等待。
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct MotionFrame
{
    pub geometry: IslandGeometry,
    pub delay_ms: u64,
}

fn ease(t: f32) -> f32
{
    let x = t - 1.;
    (1. + 2.2 * x * x * x + 1.2 * x * x).clamp(0., 1.06)
}
fn lerp(a: f32, b: f32, t: f32) -> f32 { a + (b - a) * t }
fn rect(a: Rect, b: Rect, t: f32) -> Rect { Rect::new(lerp(a.x, b.x, t), lerp(a.y, b.y, t), lerp(a.width, b.width, t), lerp(a.height, b.height, t)) }

/// 按规范生成 240ms 普通切态或 340ms 展开切态；减少动效时只返回终帧。
pub(crate) fn transition(from: &IslandGeometry, to: &IslandGeometry, animated: bool) -> Vec<MotionFrame>
{
    if !animated || from == to
    {
        return vec![MotionFrame { geometry: to.clone(), delay_ms: 0 }];
    }
    let duration = if to.state == IslandState::Expanded { EXPAND_MS } else { NORMAL_MS };
    let steps = duration.div_ceil(FRAME_MS).max(1);
    let source = from.cards.first().copied().unwrap_or(from.window);
    (1..=steps)
        .map(|step| {
            let raw = step as f32 / steps as f32;
            let t = if step == steps { 1. } else { ease(raw) };
            let cards = to.cards.iter().enumerate().map(|(i, target)| rect(from.cards.get(i).copied().unwrap_or(source), *target, t)).collect();
            MotionFrame { geometry: IslandGeometry { state: to.state, window: rect(from.window, to.window, t), cards, radius: lerp(from.radius, to.radius, t), overhang: lerp(from.overhang, to.overhang, t) }, delay_ms: if step == 1 { 0 } else { FRAME_MS } }
        })
        .collect()
}

#[cfg(test)]
mod tests
{
    use super::*;
    fn g(state: IslandState, r: Rect) -> IslandGeometry { IslandGeometry { state, window: r, cards: vec![r], radius: 12., overhang: 0. } }
    #[test]
    fn reduced_motion_commits_only_final_frame()
    {
        let b = g(IslandState::Collapsed, Rect::new(0., 0., 100., 44.));
        let e = g(IslandState::Expanded, Rect::new(0., 0., 800., 600.));
        let f = transition(&b, &e, false);
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].geometry, e);
    }
    #[test]
    fn expanded_uses_bounded_thirty_fps_frames_and_exact_terminal_geometry()
    {
        let b = g(IslandState::Collapsed, Rect::new(100., 6., 100., 44.));
        let e = g(IslandState::Expanded, Rect::new(0., 0., 1920., 1040.));
        let f = transition(&b, &e, true);
        assert_eq!(f.last().unwrap().geometry, e);
        assert!(f.len() >= 10 && f.len() <= 12);
        assert!(f.iter().skip(1).all(|x| x.delay_ms == 33));
    }
    #[test]
    fn ordinary_transition_uses_240ms_budget()
    {
        let a = g(IslandState::Collapsed, Rect::new(0., 0., 100., 44.));
        let b = g(IslandState::Compact, Rect::new(0., 0., 320., 120.));
        let f = transition(&a, &b, true);
        assert_eq!(f.len(), 8);
        assert_eq!(f.last().unwrap().geometry, b);
    }
}

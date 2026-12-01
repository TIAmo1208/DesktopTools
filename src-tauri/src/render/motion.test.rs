//! `render::motion` 的单元测试：缓动曲线取值、端点与轨道结束态。

use super::*;

/// 关键字曲线在 0 与 1 处必须精确落在端点上。
#[test]
fn curves_hit_endpoints()
{
    for timing in [TimingFunction::Linear, TimingFunction::Ease, TimingFunction::EaseIn, TimingFunction::EaseOut, TimingFunction::EaseInOut, TimingFunction::CubicBezier([0.2, 0.0, 0.0, 1.0])]
    {
        assert!((sample(&timing, 0.0) - 0.0).abs() < 1e-4, "{timing:?} 起点应为 0");
        assert!((sample(&timing, 1.0) - 1.0).abs() < 1e-4, "{timing:?} 终点应为 1");
    }
    // 越界钳到端点。
    assert!((sample(&TimingFunction::EaseOut, -2.0) - 0.0).abs() < 1e-4);
    assert!((sample(&TimingFunction::EaseOut, 3.0) - 1.0).abs() < 1e-4);
}

/// `ease-in` 前段慢、`ease-out` 前段快，中点取值应在 0.5 的两侧。
#[test]
fn keyword_curves_bend_the_right_way()
{
    assert!(sample(&TimingFunction::EaseIn, 0.5) < 0.5);
    assert!(sample(&TimingFunction::EaseOut, 0.5) > 0.5);
    assert!((sample(&TimingFunction::Linear, 0.25) - 0.25).abs() < 1e-6);
}

/// `cubic-bezier(0.2, 0, 0, 1)` 单调递增，且中段明显早于线性（先快后慢）。
#[test]
fn cubic_bezier_is_monotonic()
{
    let timing = TimingFunction::CubicBezier([0.2, 0.0, 0.0, 1.0]);
    let mut previous = 0.0;
    for step in 0..=20
    {
        let value = sample(&timing, step as f32 / 20.0);
        assert!(value >= previous - 1e-4, "曲线应单调：{value} < {previous}");
        previous = value;
    }
    assert!(sample(&timing, 0.5) > 0.5, "先快后慢的中段应超过线性");
}

/// 阶梯函数：`step-start` 立刻跳变，`step-end` 到终点才跳。
#[test]
fn step_functions_jump()
{
    assert!((sample(&TimingFunction::StepStart, 0.01) - 1.0).abs() < 1e-6);
    assert!((sample(&TimingFunction::StepStart, 0.0) - 0.0).abs() < 1e-6);
    assert!((sample(&TimingFunction::StepEnd, 0.99) - 0.0).abs() < 1e-6);
    assert!((sample(&TimingFunction::StepEnd, 1.0) - 1.0).abs() < 1e-6);
    assert!((sample(&TimingFunction::Steps { count: 4, jump: "end".into() }, 0.5) - 0.5).abs() < 1e-6);
}

/// 轨道：延迟内保持起点、走完后精确落在终点、非正时长瞬间到位。
#[test]
fn track_respects_delay_and_end_state()
{
    let track = Track { from: 0.0, to: 1.0, delay_ms: 200.0, duration_ms: 200.0, timing: TimingFunction::Linear };
    assert_eq!(track.value_at(0.0), 0.0);
    assert_eq!(track.value_at(199.0), 0.0, "延迟内不应变化");
    assert!((track.value_at(300.0) - 0.5).abs() < 1e-6);
    assert_eq!(track.value_at(400.0), 1.0);
    assert_eq!(track.value_at(9000.0), 1.0, "结束后保持终点");
    assert!(!track.done_at(399.0));
    assert!(track.done_at(400.0));
    let instant = Track { duration_ms: 0.0, ..track };
    assert_eq!(instant.value_at(201.0), 1.0, "零时长应瞬间到位");
}

/// 规格表的动效段能直接变成轨道：时长与曲线取段落值，零时长回落到默认时长。
#[test]
fn track_from_spec_segment()
{
    let segment = MotionSegment { target: "opacity".into(), duration_ms: 180.0, delay_ms: 20.0, timing: TimingFunction::CubicBezier([0.2, 0.0, 0.0, 1.0]) };
    let track = Track::from_segment(&segment, 0.0, 1.0, 200.0);
    assert_eq!(track.duration_ms, 180.0);
    assert_eq!(track.delay_ms, 20.0);
    assert_eq!(track.value_at(20.0), 0.0);
    assert_eq!(track.value_at(200.0), 1.0);
    let zero = MotionSegment { duration_ms: 0.0, delay_ms: 0.0, ..segment };
    assert_eq!(Track::from_segment(&zero, 0.0, 1.0, 200.0).duration_ms, 200.0, "零时长应回落默认值");
}

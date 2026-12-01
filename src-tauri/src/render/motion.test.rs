//! `render::motion` 的单元测试：曲线取值、关键帧编排、延迟与结束态、中途改目标、矩形插值。

use super::*;

/// 曲线在 0 与 1 处必须精确落在端点上，越界先钳到端点。
#[test]
fn curves_hit_endpoints()
{
    let curves = [Curve::Linear, Curve::Ease, Curve::EaseIn, Curve::EaseOut, Curve::EaseInOut, Curve::CubicBezier([0.2, 0.0, 0.0, 1.0])];
    for curve in curves
    {
        assert!((curve.y(0.0) - 0.0).abs() < 1e-9, "{curve:?} 起点应为 0");
        assert!((curve.y(1.0) - 1.0).abs() < 1e-9, "{curve:?} 终点应为 1");
        assert!((curve.y(-2.0) - 0.0).abs() < 1e-9, "{curve:?} 越界下钳");
        assert!((curve.y(3.0) - 1.0).abs() < 1e-9, "{curve:?} 越界上钳");
    }
}

/// 规格表的时间函数能直接换成曲线；认不出的按线性兜底。
#[test]
fn curve_from_spec_timing()
{
    assert_eq!(Curve::from_timing(&TimingFunction::EaseOut), Curve::EaseOut);
    assert_eq!(Curve::from_timing(&TimingFunction::CubicBezier([0.2, 0.0, 0.0, 1.0])), Curve::CubicBezier([0.2, 0.0, 0.0, 1.0]));
    assert_eq!(Curve::from_timing(&TimingFunction::Steps { count: 4, jump: "end".into() }), Curve::Steps { count: 4 });
    assert_eq!(Curve::from_timing(&TimingFunction::Other("spring(1)".into())), Curve::Linear, "未知曲线按线性兜底");
}

/// `ease-in` 前段慢、`ease-out` 前段快。
#[test]
fn keyword_curves_bend_the_right_way()
{
    assert!(Curve::EaseIn.y(0.5) < 0.5);
    assert!(Curve::EaseOut.y(0.5) > 0.5);
    assert!((Curve::Linear.y(0.25) - 0.25).abs() < 1e-9);
}

/// `cubic-bezier(0.2, 0, 0, 1)` 单调递增，中段先快后慢。
#[test]
fn cubic_bezier_is_monotonic()
{
    let curve = Curve::CubicBezier([0.2, 0.0, 0.0, 1.0]);
    let mut previous = 0.0;
    for step in 0..=20
    {
        let value = curve.y(f64::from(step) / 20.0);
        assert!(value >= previous - 1e-6, "曲线应单调：{value} < {previous}");
        previous = value;
    }
    assert!(curve.y(0.5) > 0.5, "先快后慢的中段应超过线性");
}

/// 阶梯：`step-start` 立刻跳变，`step-end` 到终点才跳，`steps(4)` 按四段走。
#[test]
fn step_functions_jump()
{
    assert_eq!(Curve::StepStart.y(0.01), 1.0);
    assert_eq!(Curve::StepStart.y(0.0), 0.0);
    assert_eq!(Curve::StepEnd.y(0.99), 0.0);
    assert_eq!(Curve::StepEnd.y(1.0), 1.0);
    assert!((Curve::Steps { count: 4 }.y(0.5) - 0.5).abs() < 1e-9);
}

/// 两点补间：中点取半、终点精确、结束后保持终点。
#[test]
fn tween_reaches_end_state()
{
    let motion = Motion::tween(0.0f32, 1.0, 100.0, Curve::Linear);
    assert!((motion.value_at(50.0) - 0.5).abs() < 1e-6);
    assert_eq!(motion.value_at(100.0), 1.0);
    assert_eq!(motion.value_at(9000.0), 1.0, "结束后保持终点值");
    assert!(!motion.done_at(99.0));
    assert!(motion.done_at(100.0));
    assert_eq!(motion.duration_ms(), 100.0);
}

/// 延迟内停在起点，延迟结束后按曲线走完。
#[test]
fn delay_holds_start_then_moves()
{
    let motion = Motion::tween(0.0f32, 1.0, 100.0, Curve::Linear).delayed(200.0);
    assert_eq!(motion.value_at(0.0), 0.0);
    assert_eq!(motion.value_at(199.0), 0.0, "延迟内不应变化");
    assert!((motion.value_at(250.0) - 0.5).abs() < 1e-6);
    assert_eq!(motion.value_at(300.0), 1.0);
    assert!(motion.done_at(300.0));
    assert!(!motion.done_at(299.0));
}

/// 多关键帧：三段各自曲线，中段值可断言；进度非法时判参数错误。
#[test]
fn keyframes_support_three_points()
{
    let motion = Motion::keyframes(&[(0.0, 0.0f32, Curve::Linear), (0.4, 1.0, Curve::Linear), (1.0, 0.5, Curve::Linear)], 100.0).expect("三帧应可构造");
    assert!((motion.value_at(20.0) - 0.5).abs() < 1e-6, "0–0.4 段中点");
    assert!((motion.value_at(40.0) - 1.0).abs() < 1e-6);
    assert!((motion.value_at(70.0) - 0.75).abs() < 1e-6, "0.4–1 段中点");
    assert!((motion.value_at(100.0) - 0.5).abs() < 1e-6);
    assert!(Motion::keyframes(&[(0.0, 0.0f32, Curve::Linear)], 100.0).is_err(), "单帧应判错");
    assert!(Motion::keyframes(&[(0.0, 0.0f32, Curve::Linear), (0.0, 1.0, Curve::Linear)], 100.0).is_err(), "重复进度应判错");
}

/// 中途改目标：以当前值为新起点，不跳变。
#[test]
fn retarget_keeps_current_value()
{
    let motion = Motion::tween(0.0f32, 1.0, 100.0, Curve::Linear);
    let current = motion.value_at(50.0);
    let reversed = motion.retarget(50.0, 0.0, 100.0, Curve::Linear);
    assert!((reversed.value_at(0.0) - current).abs() < 1e-6, "改目标瞬间不应跳变");
    assert!((reversed.value_at(50.0) - 0.25).abs() < 1e-6, "反向走到一半");
    assert_eq!(reversed.value_at(100.0), 0.0);
}

/// 值类型不限标量：矩形（[f32; 4]）四边同时插值，供布局切换使用。
#[test]
fn rect_values_interpolate()
{
    let motion = Motion::tween([0.0f32, 0.0, 10.0, 10.0], [10.0f32, 20.0, 20.0, 30.0], 100.0, Curve::Linear);
    let middle = motion.value_at(50.0);
    for (actual, expected) in middle.iter().zip([5.0f32, 10.0, 15.0, 20.0])
    {
        assert!((actual - expected).abs() < 1e-6, "矩形插值应逐分量相等：{middle:?}");
    }
    assert_eq!(motion.value_at(100.0), [10.0, 20.0, 20.0, 30.0]);
}

/// 规格表动效段直接变成动效：时长与曲线取段落值，零时长回落默认值。
#[test]
fn motion_from_spec_segment()
{
    let segment = MotionSegment { target: "opacity".into(), duration_ms: 180.0, delay_ms: 20.0, timing: TimingFunction::CubicBezier([0.2, 0.0, 0.0, 1.0]) };
    let motion = Motion::from_segment(&segment, 0.0f32, 1.0, 200.0);
    assert_eq!(motion.duration_ms(), 180.0);
    assert!(motion.value_at(20.0).abs() < 1e-9, "延迟边界应停在起点");
    assert_eq!(motion.value_at(200.0), 1.0);
    let zero = MotionSegment { duration_ms: 0.0, delay_ms: 0.0, ..segment };
    assert_eq!(Motion::from_segment(&zero, 0.0f32, 1.0, 200.0).duration_ms(), 200.0);
}

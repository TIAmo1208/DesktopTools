//! 动效：曲线与编排交给 `keyframe`，时间由调用方（常驻循环）传入。
//!
//! 边界：
//! - 不建线程、不取时钟、不持有全局状态：`value_at` 是纯函数，同一时刻必得同一结果；
//! - 曲线优先取规格表 `transition` / `animation` 的 `cubic-bezier(...)` 与关键字，另支持 CSS `steps()`；
//! - 编排层用 `keyframe` 的 [`AnimationSequence`]：多关键帧、每段独立曲线、中途改目标（`retarget`）；
//! - 值类型不限标量：`f32`、`[f32; 4]`（矩形）等实现了 `CanTween + Default` 的类型都能用。

use keyframe::{AnimationSequence, EasingFunction, Keyframe};

use crate::native_ui::render::spec::{MotionSegment, TimingFunction};

/// 缓动曲线：把规格表的 [`TimingFunction`] 变成 `keyframe` 能直接使用的类型。
#[derive(Clone, Debug, PartialEq)]
pub enum Curve
{
    /// 线性。
    Linear,
    /// `ease`。
    Ease,
    /// `ease-in`。
    EaseIn,
    /// `ease-out`。
    EaseOut,
    /// `ease-in-out`。
    EaseInOut,
    /// `step-start`。
    StepStart,
    /// `step-end`。
    StepEnd,
    /// `cubic-bezier(x1, y1, x2, y2)`。
    CubicBezier([f64; 4]),
    /// `steps(n)`：按段跳变。
    Steps
    {
        /// 段数。
        count: u32,
    },
}

impl Curve
{
    /// 由规格表的动效时间函数换算；认不出的曲线按线性处理（不阻断绘制）。
    pub fn from_timing(timing: &TimingFunction) -> Self
    {
        match timing
        {
            TimingFunction::Linear => Self::Linear,
            TimingFunction::Ease => Self::Ease,
            TimingFunction::EaseIn => Self::EaseIn,
            TimingFunction::EaseOut => Self::EaseOut,
            TimingFunction::EaseInOut => Self::EaseInOut,
            TimingFunction::StepStart => Self::StepStart,
            TimingFunction::StepEnd => Self::StepEnd,
            TimingFunction::CubicBezier(points) => Self::CubicBezier(*points),
            TimingFunction::Steps { count, .. } => Self::Steps { count: (*count).max(1) },
            TimingFunction::Other(_) => Self::Linear,
        }
    }
}

impl EasingFunction for Curve
{
    /// 求曲线在进度 `x` 处的值；越界先钳到端点，保证起止值精确。
    fn y(&self, x: f64) -> f64
    {
        let x = x.clamp(0.0, 1.0);
        match self
        {
            Self::Linear => x,
            Self::StepStart =>
            {
                if x > 0.0
                {
                    1.0
                }
                else
                {
                    0.0
                }
            }
            Self::StepEnd =>
            {
                if x >= 1.0
                {
                    1.0
                }
                else
                {
                    0.0
                }
            }
            Self::Steps { count } => (x * f64::from(*count)).floor() / f64::from(*count),
            Self::Ease => bezier(x, 0.25, 0.1, 0.25, 1.0),
            Self::EaseIn => bezier(x, 0.42, 0.0, 1.0, 1.0),
            Self::EaseOut => bezier(x, 0.0, 0.0, 0.58, 1.0),
            Self::EaseInOut => bezier(x, 0.42, 0.0, 0.58, 1.0),
            Self::CubicBezier([x1, y1, x2, y2]) => bezier(x, *x1, *y1, *x2, *y2),
        }
    }
}

/// 三次贝塞尔求值：先由 x 反解参数 u（二分），再取 y。
fn bezier(target: f64, x1: f64, y1: f64, x2: f64, y2: f64) -> f64
{
    let (mut low, mut high) = (0.0f64, 1.0f64);
    for _ in 0..32
    {
        let mid = (low + high) / 2.0;
        if cubic(mid, x1, x2) < target
        {
            low = mid;
        }
        else
        {
            high = mid;
        }
    }
    cubic((low + high) / 2.0, y1, y2)
}

/// 一维三次贝塞尔：端点固定 0 与 1，`p1` / `p2` 是控制点。
fn cubic(u: f64, p1: f64, p2: f64) -> f64
{
    let inverse = 1.0 - u;
    3.0 * inverse * inverse * u * p1 + 3.0 * inverse * u * u * p2 + u * u * u
}

/// 一条可播放的动效：关键帧序列 + 延迟 + 总时长；`value_at` 不改内部状态。
#[derive(Clone)]
pub struct Motion<T>
{
    /// 归一化到 0–1 的关键帧序列（时长另存，便于按毫秒取进度）。
    sequence: AnimationSequence<T>,
    /// 总时长（毫秒）。
    duration_ms: f64,
    /// 延迟（毫秒）。
    delay_ms: f64,
}

impl<T> Motion<T>
where
    T: keyframe::CanTween + Clone + Default,
{
    /// 两点补间：`from` → `to`，`curve` 决定曲线形状。
    pub fn tween(from: T, to: T, duration_ms: f64, curve: Curve) -> Self
    {
        let mut sequence = AnimationSequence::new();
        sequence.insert(Keyframe::new(from, 0.0, curve.clone())).expect("首帧时间 0 必然可插入");
        sequence.insert(Keyframe::new(to, 1.0, curve)).expect("末帧时间 1 必然可插入");
        Self { sequence, duration_ms: duration_ms.max(0.0), delay_ms: 0.0 }
    }

    /// 多关键帧：`(进度 0–1, 值, 该段曲线)` 与总时长（毫秒）；进度必须递增，否则判参数错误。
    pub fn keyframes(points: &[(f64, T, Curve)], duration_ms: f64) -> Result<Self, String>
    {
        if points.len() < 2
        {
            return Err("关键帧至少两帧".to_string());
        }
        let mut sequence = AnimationSequence::new();
        for (offset, value, curve) in points
        {
            sequence.insert(Keyframe::new(value.clone(), *offset, curve.clone())).map_err(|error| format!("关键帧插入失败（进度 {offset}）：{error:?}"))?;
        }
        Ok(Self { sequence, duration_ms: duration_ms.max(0.0), delay_ms: 0.0 })
    }

    /// 加延迟（毫秒）。
    pub fn delayed(mut self, delay_ms: f64) -> Self
    {
        self.delay_ms = delay_ms.max(0.0);
        self
    }

    /// 总时长（毫秒，不含延迟）。
    pub fn duration_ms(&self) -> f64 { self.duration_ms }

    /// 取 `elapsed_ms` 时刻的值：延迟内停在首帧，结束后精确停在末帧。
    pub fn value_at(&self, elapsed_ms: f64) -> T
    {
        if elapsed_ms <= self.delay_ms
        {
            return self.sequence.now();
        }
        let progress = if self.duration_ms <= 0.0
        {
            1.0
        }
        else
        {
            ((elapsed_ms - self.delay_ms) / self.duration_ms).clamp(0.0, 1.0)
        };
        let mut sequence = self.sequence.clone();
        sequence.advance_to(progress);
        sequence.now()
    }

    /// 是否已经走完（常驻循环据此决定还要不要继续重绘）。
    pub fn done_at(&self, elapsed_ms: f64) -> bool { elapsed_ms >= self.delay_ms + self.duration_ms }

    /// 中途改目标：以 `elapsed_ms` 时刻的值为新起点重起一条；用于布局切换反转、悬停进出打断。
    pub fn retarget(&self, elapsed_ms: f64, to: T, duration_ms: f64, curve: Curve) -> Self { Self::tween(self.value_at(elapsed_ms), to, duration_ms, curve) }

    /// 由规格表的一段动效构造；零时长回落到调用方给的默认时长。
    pub fn from_segment(segment: &MotionSegment, from: T, to: T, fallback_ms: f64) -> Self
    {
        let duration_ms = if segment.duration_ms > 0.0 { segment.duration_ms } else { fallback_ms };
        Self::tween(from, to, duration_ms, Curve::from_timing(&segment.timing)).delayed(segment.delay_ms)
    }
}

#[cfg(test)]
#[path = "motion.test.rs"]
mod tests;

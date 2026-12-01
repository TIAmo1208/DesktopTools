//! 动效求值：把规格表的时长与缓动曲线变成纯函数，动画时间由调用方（常驻循环）传入。
//!
//! 边界：
//! - 不建线程、不取时钟、不持有全局状态；同一 `(曲线, 进度)` 必得同一结果；
//! - 曲线优先取规格表 `transition` / `animation` 的 `cubic-bezier(...)`，关键字按 CSS 定义换算；
//! - 只算标量（透明度、位移、高度等），怎么用由绘制决定，动画状态不散落在绘制函数里。

use crate::render::spec::{MotionSegment, TimingFunction};

/// 关键字缓动对应的三次贝塞尔控制点（CSS Easing Functions 定义）。
fn control_points(timing: &TimingFunction) -> Option<[f32; 4]>
{
    match timing
    {
        TimingFunction::Linear => None, // 线性单独处理，避免求根误差。
        TimingFunction::Ease => Some([0.25, 0.1, 0.25, 1.0]),
        TimingFunction::EaseIn => Some([0.42, 0.0, 1.0, 1.0]),
        TimingFunction::EaseOut => Some([0.0, 0.0, 0.58, 1.0]),
        TimingFunction::EaseInOut => Some([0.42, 0.0, 0.58, 1.0]),
        TimingFunction::CubicBezier(points) => Some([points[0] as f32, points[1] as f32, points[2] as f32, points[3] as f32]),
        _ => None,
    }
}

/// 求曲线在进度 `t`（0–1）处的值；越界先钳到端点，保证起止值精确。
pub fn sample(timing: &TimingFunction, t: f32) -> f32
{
    let t = t.clamp(0.0, 1.0);
    match timing
    {
        TimingFunction::Linear => t,
        TimingFunction::StepStart =>
        {
            if t > 0.0
            {
                1.0
            }
            else
            {
                0.0
            }
        }
        TimingFunction::StepEnd =>
        {
            if t >= 1.0
            {
                1.0
            }
            else
            {
                0.0
            }
        }
        TimingFunction::Steps { count, .. } => (t * *count as f32).floor() / (*count).max(1) as f32,
        _ => match control_points(timing)
        {
            Some([x1, y1, x2, y2]) => bezier_y(solve_u(t, x1, x2), y1, y2),
            None => t,
        },
    }
}

/// 三次贝塞尔的一维分量：`p1`/`p2` 是控制点，端点固定 0 与 1。
fn bezier(u: f32, p1: f32, p2: f32) -> f32
{
    let inverse = 1.0 - u;
    3.0 * inverse * inverse * u * p1 + 3.0 * inverse * u * u * p2 + u * u * u
}

/// 曲线的 y 分量。
fn bezier_y(u: f32, y1: f32, y2: f32) -> f32 { bezier(u, y1, y2) }

/// 由目标进度反解参数 `u`：二分 24 次，确定性、无需导数，误差远小于 1/255。
fn solve_u(target: f32, x1: f32, x2: f32) -> f32
{
    let (mut low, mut high) = (0.0f32, 1.0f32);
    for _ in 0..24
    {
        let mid = (low + high) / 2.0;
        if bezier(mid, x1, x2) < target
        {
            low = mid;
        }
        else
        {
            high = mid;
        }
    }
    (low + high) / 2.0
}

/// 一条动效轨道：起止值、延迟、时长与曲线。
#[derive(Clone, Debug)]
pub struct Track
{
    /// 起点值。
    pub from: f32,
    /// 终点值。
    pub to: f32,
    /// 延迟（毫秒）。
    pub delay_ms: f32,
    /// 时长（毫秒）；非正数表示瞬间到位。
    pub duration_ms: f32,
    /// 缓动曲线。
    pub timing: TimingFunction,
}

impl Track
{
    /// 由规格表的一段动效构造轨道；缺进度参数时用调用方给的默认时长。
    pub fn from_segment(segment: &MotionSegment, from: f32, to: f32, fallback_ms: f32) -> Self
    {
        let duration_ms = if segment.duration_ms > 0.0 { segment.duration_ms as f32 } else { fallback_ms };
        Self { from, to, delay_ms: segment.delay_ms as f32, duration_ms, timing: segment.timing.clone() }
    }

    /// 取 `elapsed_ms` 时刻的值：延迟内保持在起点，结束后精确落在终点。
    pub fn value_at(&self, elapsed_ms: f32) -> f32
    {
        if elapsed_ms <= self.delay_ms
        {
            return self.from;
        }
        if self.duration_ms <= 0.0
        {
            return self.to;
        }
        let progress = ((elapsed_ms - self.delay_ms) / self.duration_ms).clamp(0.0, 1.0);
        self.from + (self.to - self.from) * sample(&self.timing, progress)
    }

    /// 是否已经走完（常驻循环据此决定还要不要继续重绘）。
    pub fn done_at(&self, elapsed_ms: f32) -> bool { elapsed_ms >= self.delay_ms + self.duration_ms.max(0.0) }
}

#[cfg(test)]
#[path = "motion.test.rs"]
mod tests;

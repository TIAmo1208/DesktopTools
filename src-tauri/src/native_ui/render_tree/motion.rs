//! 格子根节点的可选透明度轨道：只在接收声明时编排，播放不执行插件代码。

use std::fmt;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::error::RenderTreeError;
use super::loader::PluginSession;
use crate::native_ui::render::draw::{DrawCommand, DrawList};
use crate::native_ui::render::motion::{Curve, Motion};

/// 根节点独享的动效声明；协议目前只有整格透明度一个通道。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TileMotion
{
    channel: Channel,
    duration_ms: f64,
    keyframes: Vec<Point>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Channel
{
    Opacity,
}

/// 出发帧决定到下一帧的曲线，末帧没有下一段。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Point
{
    offset: f64,
    value: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    curve: Option<String>,
}

fn invalid(detail: impl Into<String>) -> RenderTreeError { RenderTreeError::InvalidValue { path: "$".into(), field: "motion", detail: detail.into() } }

impl TileMotion
{
    /// 先判帧数再解码，禁止未知字段、非有限数、重复/倒序进度及越界的值。
    pub(super) fn parse(value: &Value) -> Result<Box<Self>, RenderTreeError>
    {
        let frames = value.get("keyframes").and_then(Value::as_array).ok_or_else(|| invalid("keyframes 必须是数组"))?;
        if !(2..=32).contains(&frames.len())
        {
            return Err(invalid("keyframes 只接受 2–32 帧"));
        }
        if value.get("channel").and_then(Value::as_str) != Some("opacity") || !frames.iter().all(Value::is_object)
        {
            return Err(invalid("channel 必须是字符串 opacity，keyframes 的每帧必须是对象"));
        }
        let spec = Self::deserialize(value).map_err(|error| invalid(error.to_string()))?;
        if !spec.duration_ms.is_finite() || spec.duration_ms <= 0. || spec.duration_ms > 60_000.
        {
            return Err(invalid("durationMs 必须是 (0, 60000] 内的有限毫秒数"));
        }
        for (i, p) in spec.keyframes.iter().enumerate()
        {
            let last = i + 1 == frames.len();
            if !(0.0..=1.0).contains(&p.offset) || (i == 0 && p.offset != 0.) || (i > 0 && p.offset <= spec.keyframes[i - 1].offset) || (last && p.offset != 1.)
            {
                return Err(invalid(format!("keyframes[{i}].offset 必须从 0 严格递增至 1")));
            }
            if !(0.0..=1.0).contains(&p.value)
            {
                return Err(invalid(format!("keyframes[{i}].value 必须在 0–1 内")));
            }
            if last && frames[i].get("curve").is_some()
            {
                return Err(invalid("末帧不接受 curve"));
            }
            if !last && !p.curve.as_ref().is_some_and(|name| !name.trim().is_empty() && name.len() <= 64 && !name.chars().any(char::is_control))
            {
                return Err(invalid(format!("keyframes[{i}].curve 必须是非空曲线名（最多 64 字节，无控制字符）")));
            }
        }
        Ok(Box::new(spec))
    }
}

/// 一条已编排的播放轨道；声明用于调试和语义比较，序列只在创建时编译。
#[derive(Clone)]
pub struct TileOpacity
{
    spec: Box<TileMotion>,
    motion: Motion<f64>,
    /// 新插件帧有独立起点，暂停恢复按墙钟跳到当前值。
    started: std::time::Instant,
    elapsed_ms: f64,
}

impl fmt::Debug for TileOpacity
{
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result { f.debug_struct("TileOpacity").field("spec", &self.spec).field("elapsed_ms", &self.elapsed_ms).finish() }
}
impl PartialEq for TileOpacity
{
    fn eq(&self, other: &Self) -> bool { self.spec == other.spec && self.elapsed_ms == other.elapsed_ms }
}

/// 只接受 Curve 真正能表达的段；不把 steps(n,start) 等语义不同的参数静默丢掉。
fn parse_curve(name: &str) -> Option<Curve>
{
    let name = name.trim();
    Some(match name
    {
        "linear" => Curve::Linear,
        "ease" => Curve::Ease,
        "ease-in" => Curve::EaseIn,
        "ease-out" => Curve::EaseOut,
        "ease-in-out" => Curve::EaseInOut,
        "step-start" => Curve::StepStart,
        "step-end" => Curve::StepEnd,
        _ if name.starts_with("cubic-bezier(") =>
        {
            let mut args = name.strip_prefix("cubic-bezier(")?.strip_suffix(')')?.split(',');
            let mut p = [0.0f64; 4];
            for v in &mut p
            {
                *v = args.next()?.trim().parse().ok()?;
            }
            if args.next().is_some() || !p.iter().all(|v| v.is_finite()) || !(0.0..=1.0).contains(&p[0]) || !(0.0..=1.0).contains(&p[2])
            {
                return None;
            }
            Curve::CubicBezier(p)
        }
        _ if name.starts_with("steps(") =>
        {
            let mut args = name.strip_prefix("steps(")?.strip_suffix(')')?.split(',').map(str::trim);
            let count = args.next()?.parse::<u32>().ok()?;
            if count == 0 || !matches!(args.next(), None | Some("end" | "jump-end")) || args.next().is_some()
            {
                return None;
            }
            Curve::Steps { count }
        }
        _ => return None,
    })
}

impl TileOpacity
{
    /// 首帧即生效。只在原始绘制列表外包一对透明层，内容和命中区保持原样。
    pub(super) fn start(spec: Box<TileMotion>, draw: &mut DrawList, session: &PluginSession, instance_id: &str) -> Result<Box<Self>, RenderTreeError>
    {
        let points: Vec<_> = spec
            .keyframes
            .iter()
            .map(|p| {
                let name = p.curve.as_deref().unwrap_or("linear");
                let curve = parse_curve(name).unwrap_or_else(|| {
                    session.warn_unknown_curve(instance_id, name);
                    Curve::Linear
                });
                (p.offset, p.value, curve)
            })
            .collect();
        let motion = Motion::keyframes(&points, spec.duration_ms).map_err(invalid)?;
        let content = std::mem::take(draw);
        draw.push(DrawCommand::PushOpacity { opacity: spec.keyframes[0].value as f32 });
        draw.append(&content);
        draw.push(DrawCommand::PopOpacity);
        Ok(Box::new(Self { spec, motion, started: std::time::Instant::now(), elapsed_ms: 0. }))
    }

    /// 同一帧即使处于透明度平台段也要保留下一个期限。
    pub(super) fn sample_at(&mut self, draw: &mut DrawList, now: std::time::Instant, animate: bool) -> bool
    {
        let elapsed = if animate { now.saturating_duration_since(self.started).as_secs_f64() * 1000. } else { self.motion.duration_ms() };
        self.advance(draw, (elapsed - self.elapsed_ms).max(0.));
        !self.motion.done_at(self.elapsed_ms)
    }

    /// 时钟由宿主提供；走完后只保留终帧，不再采样。
    pub(super) fn advance(&mut self, draw: &mut DrawList, delta_ms: f64) -> bool
    {
        if self.motion.done_at(self.elapsed_ms)
        {
            return false;
        }
        self.elapsed_ms = (self.elapsed_ms + delta_ms).min(self.motion.duration_ms());
        // CSS 贝塞尔的 y 可以越过端点，透明度提交给绘制前必须收在 0–1。
        draw.set_leading_opacity(self.motion.value_at(self.elapsed_ms).clamp(0., 1.) as f32)
    }
}

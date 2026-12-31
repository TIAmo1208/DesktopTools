//! 主题焦点反馈的一次性动效：行顶焦点条按旧 WebView 的 500ms 从左展开、300ms 渐显。
//!
//! 槽位随屏创建和释放。常驻泵用同一时刻采样这一帧，菜单自带起点，直接复用曲线。

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::contracts::settings::ApplicationPreferences;

use super::draw::{Color, DrawCommand, Rect};

/// 当前是否允许界面动效：跟随系统时读 SPI_GETCLIENTAREAANIMATION，否则取界面动画偏好。
pub(in crate::native_ui::render) fn animations_enabled(p: &ApplicationPreferences) -> bool { if p.follow_system_reduced_motion { system_animations_enabled() } else { p.interface_animations } }

fn system_animations_enabled() -> bool
{
    use windows::Win32::UI::WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW};
    use windows::core::BOOL;
    let mut enabled = BOOL(0);
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(std::ptr::addr_of_mut!(enabled).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).is_ok() && enabled.as_bool() }
}

/// 同屏互斥的反馈位置，两个列表按实例独立计时。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum BarSlot
{
    ItemHover,
    ItemSelected,
    TileFocus,
    PortalRow(String),
    CollectRow(String),
}

struct BarState
{
    key: String,
    at: Instant,
    duration_ms: f32,
}

impl BarState
{
    fn end(&self) -> Instant { self.at + Duration::from_secs_f64(f64::from(self.duration_ms.max(1.)) / 1000.) }
}

/// 每个桌面宿主只有一份动画状态。终态保留目标，避免下一次内容重画重播。
#[derive(Default)]
pub(super) struct ScreenMotion
{
    slots: HashMap<BarSlot, BarState>,
}

impl ScreenMotion
{
    pub(super) fn bar(&mut self, slot: BarSlot, key: Option<&str>, enabled: bool, duration_ms: f32, now: Instant) -> (f32, f32)
    {
        let Some(key) = key else {
            self.slots.remove(&slot);
            return (0., 1.);
        };
        if !enabled || duration_ms <= 0.
        {
            self.slots.remove(&slot);
            return (1., 1.);
        }
        let state = self.slots.entry(slot).or_insert_with(|| BarState { key: key.into(), at: now, duration_ms });
        if state.key != key
        {
            *state = BarState { key: key.into(), at: now, duration_ms };
        }
        if now >= state.end()
        {
            return (1., 1.);
        }
        bar_progress_at(state.at, now, true, state.duration_ms)
    }

    /// 折叠、换页、移屏或删除实例也会让悬停行消失。
    pub(super) fn retain_rows(&mut self, present: impl Fn(&BarSlot) -> bool)
    {
        self.slots.retain(|slot, _| !matches!(slot, BarSlot::CollectRow(_) | BarSlot::PortalRow(_)) || present(slot));
    }

    /// 从已经画出的时刻安排下一帧，最后一帧精确落在终点。
    pub(super) fn next_due(&self, now: Instant) -> Option<Instant>
    {
        self.slots.values().map(BarState::end).filter(|end| *end > now).min().map(|end| end.min(now + Duration::from_millis(16)))
    }
}

/// 缓存行底与文字之间的插入位置，采样后的指令只写入本帧副本。
#[derive(Clone)]
pub(super) struct RowBar
{
    pub slot: BarSlot,
    key: String,
    at: usize,
    rect: Rect,
    color: Color,
    duration_ms: f32,
}

impl RowBar
{
    pub(super) fn record(list: &mut super::draw::DrawList, pending: &mut Option<Self>, slot: BarSlot, index: usize, rect: Rect, selected: bool, style: &super::theme::RowStyle)
    {
        if !selected && style.animate && style.duration_ms > 0.
        {
            *pending = Some(Self { slot, key: index.to_string(), at: list.len(), rect, color: style.focus, duration_ms: style.duration_ms });
        }
        else if let Some(bar) = bar_command(rect, style.focus, (1., 1.))
        {
            list.push(bar);
        }
    }

    pub(super) fn paint(self, list: &mut super::draw::DrawList, motion: &mut ScreenMotion, enabled: bool, now: Instant)
    {
        let progress = motion.bar(self.slot, Some(&self.key), enabled, self.duration_ms, now);
        if let Some(bar) = bar_command(self.rect, self.color, progress)
        {
            list.insert_overlay(self.at, bar);
        }
    }
}

/// 指定起点与当前时刻的焦点条进度：返回（横向展开比例，不透明度）。
///
/// 与槽位版共用同一条曲线；调用方自带起点（如菜单模型）或单测注入时刻时使用，
/// 关闭动效或时长为 0 直接返回终态。
pub(in crate::native_ui::render) fn bar_progress_at(since: Instant, now: Instant, enabled: bool, duration_ms: f32) -> (f32, f32)
{
    if !enabled || duration_ms <= 0.
    {
        return (1., 1.);
    }
    let elapsed_ms = now.saturating_duration_since(since).as_secs_f32() * 1000.;
    let duration = duration_ms.max(1.);
    if elapsed_ms >= duration
    {
        return (1., 1.);
    }
    let x = (elapsed_ms / duration).clamp(0., 1.);
    // 旧 WebView 曲线 cubic-bezier(0.22, 0.88, 0.24, 1)；透明度按总时长的 60% 渐显（500ms → 300ms）。
    let fade = (elapsed_ms / (duration * 0.6).max(1.)).clamp(0., 1.);
    (cubic_bezier(x, 0.22, 0.88, 0.24, 1.0), fade)
}

/// 三次贝塞尔缓动：按 x 二分求参数 t 再算 y（20 次迭代精度足够 500ms 的焦点条）。
fn cubic_bezier(x: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32
{
    // 端点直接取精确值：二分只收敛到 2^-20，0 会得到极小非零数。
    if x <= 0.
    {
        return 0.;
    }
    if x >= 1.
    {
        return 1.;
    }
    let sample = |t: f32, a: f32, b: f32| {
        let u = 1. - t;
        3. * u * u * t * a + 3. * u * t * t * b + t * t * t
    };
    let (mut low, mut high) = (0f32, 1f32);
    for _ in 0..20
    {
        let mid = (low + high) / 2.;
        if sample(mid, x1, x2) < x
        {
            low = mid;
        }
        else
        {
            high = mid;
        }
    }
    sample((low + high) / 2., y1, y2).clamp(0., 1.)
}

/// 行顶 2px 焦点条：按进度从左侧展开并渐显，颜色透明度保留在传入颜色里。
pub(in crate::native_ui::render) fn bar_command(rect: Rect, color: Color, progress: (f32, f32)) -> Option<DrawCommand>
{
    let (scale, opacity) = progress;
    if scale <= 0.001 || opacity <= 0.001 || rect.width <= 0.
    {
        return None;
    }
    let alpha = color.to_unit()[3] * opacity.clamp(0., 1.);
    Some(DrawCommand::FillRoundRect { rect: Rect::new(rect.x, rect.y, rect.width * scale.clamp(0., 1.), 2.), radius: 0., color: color.with_alpha(alpha) })
}

#[cfg(test)]
mod tests
{
    use super::*;

    #[test]
    fn independent_screens_keep_one_deadline_through_retarget_and_clear()
    {
        let now = Instant::now();
        let mut a = ScreenMotion::default();
        let mut b = ScreenMotion::default();
        for i in 0..100
        {
            assert_eq!(a.bar(BarSlot::ItemHover, Some(&i.to_string()), true, 500., now), (0., 0.));
            assert_eq!(a.slots.len(), 1);
        }
        b.bar(BarSlot::ItemHover, Some("99"), true, 500., now);
        b.bar(BarSlot::ItemHover, None, true, 500., now);
        assert_eq!(b.next_due(now), None);
        assert_eq!(a.next_due(now), Some(now + Duration::from_millis(16)));
        let end = now + Duration::from_millis(500);
        assert_eq!(a.next_due(end - Duration::from_millis(4)), Some(end));
        assert_eq!(a.bar(BarSlot::ItemHover, Some("99"), true, 500., end), (1., 1.));
        assert_eq!(a.next_due(end), None);
        assert_eq!(b.bar(BarSlot::ItemHover, Some("99"), true, 500., end), (0., 0.));
        assert_eq!(b.bar(BarSlot::ItemHover, Some("99"), false, 500., end), (1., 1.));
        assert_eq!(b.bar(BarSlot::ItemHover, Some("99"), true, 0., end), (1., 1.));
        assert_eq!(b.next_due(end), None);
    }

    /// 注入起点与时刻：0 起步、中途为渐显窄条、500ms 到点后整条；关闭动效立即整条。
    #[test]
    fn progress_at_injected_time_reaches_full_at_duration()
    {
        let since = Instant::now();
        assert_eq!(bar_progress_at(since, since, true, 500.), (0., 0.), "起点不画条");
        let (scale, fade) = bar_progress_at(since, since + Duration::from_millis(100), true, 500.);
        assert!(scale > 0. && scale < 1., "中途应是展开中的窄条：{scale}");
        assert!(fade > 0. && fade < 1., "中途透明度应渐显：{fade}");
        assert_eq!(bar_progress_at(since, since + Duration::from_millis(500), true, 500.), (1., 1.), "到点整条");
        assert_eq!(bar_progress_at(since, since + Duration::from_millis(500), false, 500.), (1., 1.), "关闭动效立即整条");
        assert_eq!(bar_progress_at(since, since, true, 0.), (1., 1.), "时长 0 立即整条");
    }

    /// 贝塞尔缓动端点正确且单调。
    #[test]
    fn bezier_endpoints_and_monotonic()
    {
        assert_eq!(cubic_bezier(0., 0.22, 0.88, 0.24, 1.0), 0.);
        assert!((cubic_bezier(1., 0.22, 0.88, 0.24, 1.0) - 1.).abs() < 1e-4);
        let mut last = 0.;
        for step in 1..=20
        {
            let value = cubic_bezier(step as f32 / 20., 0.22, 0.88, 0.24, 1.0);
            assert!(value >= last, "缓动应单调：{last} → {value}");
            last = value;
        }
    }
}

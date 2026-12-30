//! 主题焦点反馈的一次性动效：行顶焦点条按旧 WebView 的 500ms 从左展开、300ms 渐显。
//!
//! 每个槽位（格子焦点、桌面项悬停/选中、门户与收集箱行）记住当前目标的激活时刻；目标变化或离开后
//! 重新出现会重新计时。展开期间由后台线程按 16ms 唤醒原生桌面重绘；关闭界面动效或系统
//! 要求减少动效时直接返回终态，不启动线程。自带起点的模型（菜单高亮行）用
//! [`bar_progress_at`] 注入时刻复用同一条曲线，由常驻泵自行逐帧重画弹层。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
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

/// 某个槽位当前激活的目标与起始时刻。
struct BarSlot
{
    key: String,
    at: Instant,
    duration_ms: f32,
}

fn slots() -> &'static Mutex<HashMap<String, Option<BarSlot>>>
{
    static SLOTS: OnceLock<Mutex<HashMap<String, Option<BarSlot>>>> = OnceLock::new();
    SLOTS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 列表行焦点条的推进计数：展开期间每帧递增，混进行块指纹让缓存的列表块逐帧重画。
static ROW_GENERATION: AtomicU64 = AtomicU64::new(0);

/// 列表行动画代数：门户/收集箱块键读取它，焦点条播完或没有行在播时保持不变（块照常缓存）。
pub(in crate::native_ui::render) fn row_animation_generation() -> u64 { ROW_GENERATION.load(Ordering::Relaxed) }

/// 焦点条进度：返回（横向展开比例，不透明度）。
///
/// `slot` 是同一时刻只显示一条焦点条的绘制槽位；`key` 为 `None` 表示该槽位当前没有激活目标，
/// 会清掉记录，使同一目标再次出现时重新播放展开。目标变化时重新计时并唤醒重绘。
pub(in crate::native_ui::render) fn bar_progress(slot: &str, key: Option<&str>, enabled: bool, duration_ms: f32) -> (f32, f32)
{
    let Some(key) = key
    else
    {
        if let Ok(mut map) = slots().lock()
        {
            map.insert(slot.to_string(), None);
        }
        return (0., 1.);
    };
    if !enabled || duration_ms <= 0.
    {
        return (1., 1.);
    }
    let now = Instant::now();
    let mut map = slots().lock().unwrap_or_else(|error| error.into_inner());
    let fresh = !matches!(map.get(slot), Some(Some(current)) if current.key == key);
    if fresh
    {
        map.insert(slot.to_string(), Some(BarSlot { key: key.to_string(), at: now, duration_ms }));
    }
    let current = match map.get(slot).and_then(Option::as_ref)
    {
        Some(current) => current,
        None => return (0., 1.),
    };
    let elapsed_ms = now.saturating_duration_since(current.at).as_secs_f32() * 1000.;
    let duration = current.duration_ms.max(1.);
    if elapsed_ms >= duration
    {
        return (1., 1.);
    }
    if fresh
    {
        // 展开期间按 16ms 唤醒常驻宿主重绘；线程只负责唤醒，不改槽位记录。
        let total = duration + 32.;
        std::thread::spawn(move || {
            let started = Instant::now();
            loop
            {
                std::thread::sleep(Duration::from_millis(16));
                super::resident::request_repaint();
                if started.elapsed().as_secs_f32() * 1000. >= total
                {
                    break;
                }
            }
        });
    }
    bar_progress_at(current.at, now, enabled, current.duration_ms)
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

/// 列表行（门户、收集箱）的焦点条进度：与 `bar_progress` 同一套动画，另外在展开期间推进行块指纹，
/// 让被缓存的行块在 500ms 内逐帧重建；到终态后不再递增，块恢复缓存复用。
pub(in crate::native_ui::render) fn row_bar_progress(slot: &str, key: Option<&str>, enabled: bool, duration_ms: f32) -> (f32, f32)
{
    let progress = bar_progress(slot, key, enabled, duration_ms);
    if enabled && key.is_some() && progress != (1., 1.)
    {
        ROW_GENERATION.fetch_add(1, Ordering::Relaxed);
    }
    progress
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

    /// 关闭动效时直接返回终态，不记录槽位。
    #[test]
    fn disabled_motion_is_immediate()
    {
        assert_eq!(bar_progress("test-slot", Some("a"), false, 500.), (1., 1.));
        assert_eq!(bar_progress("test-slot", Some("a"), true, 0.), (1., 1.));
    }

    /// 槽位清空后同一目标重新出现会重新从 0 开始；激活后进度按时间推进到 1。
    #[test]
    fn slot_restarts_after_clearing()
    {
        let slot = "test-slot-restart";
        let first = bar_progress(slot, Some("tile"), true, 500.);
        assert!(first.0 <= 0.05, "首次激活从左侧开始：{first:?}");
        assert_eq!(bar_progress(slot, None, true, 500.), (0., 1.));
        let again = bar_progress(slot, Some("tile"), true, 500.);
        assert!(again.0 <= 0.05, "清空后重新激活应重新计时：{again:?}");
        bar_progress(slot, None, true, 500.);
    }

    /// 槽位互相独立：清空一个槽位（另一屏没有目标）不得清掉其他槽位正在播的动画。
    #[test]
    fn clearing_one_slot_keeps_another_screen_running()
    {
        let a = "test-slot-screen-a";
        let b = "test-slot-screen-b";
        let _ = bar_progress(a, Some("row"), true, 500.);
        let _ = bar_progress(b, Some("row"), true, 500.);
        let started = {
            let map = slots().lock().unwrap();
            map.get(a).and_then(Option::as_ref).map(|current| current.at)
        };
        assert!(started.is_some(), "A 槽应记录激活起点");
        let _ = bar_progress(b, None, true, 500.);
        {
            let map = slots().lock().unwrap();
            let still = map.get(a).and_then(Option::as_ref).map(|current| current.at);
            assert_eq!(started, still, "清空 B 槽不得重置 A 槽的起点");
            assert!(matches!(map.get(b), Some(None)), "B 槽已被清空");
        }
        let _ = bar_progress(a, None, true, 500.);
        let _ = bar_progress(b, None, true, 500.);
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

use super::*;
use windows::Win32::Foundation::POINT;
use std::time::Duration;

/// 系统通知的 AUMID 随只读投影进入内存消息条目；原生 Toast 条目保持 None，不从正文猜。
#[test]
fn external_aumid_is_carried_into_the_island_message()
{
    let entry = ExternalEntry { key: "Microsoft.X!App#42".into(), source: "计算器".into(), content: "正文".into(), received_at_ms: 10, icon_url: None };
    let messages = project_island_messages(std::iter::empty(), &[ExternalItem { id: EXTERNAL_ID_BASE + 1, entry }]);
    assert_eq!(messages.len(), 1);
    assert_eq!(messages[0].app_user_model_id.as_deref(), Some("Microsoft.X!App"));
    assert!(messages[0].external, "系统通知条目保持只读身份");
    let mut queue = ToastState::default();
    queue.enqueue(message("正文"), 64.0, std::time::Instant::now(), true);
    assert_eq!(project_island_messages(queue.items.iter(), &[])[0].app_user_model_id, None, "原生消息没有 AUMID");
}

/// 构造正式协议消息，不绕过真实队列路径。
fn message(content: &str) -> ToastRequest { ToastRequest { r#type: "info".into(), content: content.into(), source: "test".into(), dedupe_key: None, loading: None, duration_ms: 4000, progress: None } }

/// 两个用例都建真实 Toast 窗口，安装会改写进程级前台快照；串行执行避免互相覆盖。
static TOAST_SNAPSHOT_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 新消息独立淡入，旧层从当前画面缩小上移，连发也不跳回起点。
#[test]
fn incoming_toast_does_not_fade_existing_items()
{
    let now = Instant::now(); // 可重复的测试时钟。
    let mut queue = ToastState::default(); // 与正式窗口相同的队列。
    queue.enqueue(message("A"), 64.0, now, true);
    let start = queue.items[0].motion.sample(now, false, true); // 透明的下方起点。
    assert_eq!((start.top, start.alpha), (-48.0, 0.0));
    let settled = now + Duration::from_millis(250); // 第一条已完成进场。
    queue.enqueue(message("B"), 64.0, settled, true);
    let old = queue.items[0].motion.sample(settled, false, true); // 新消息不影响旧消息透明度。
    assert_eq!((old.top, old.scale, old.alpha), (-64.0, 1.0, 1.0));
    let middle = settled + Duration::from_millis(100); // 尚未完成让位。
    let before = queue.items[0].motion.sample(middle, false, true);
    queue.enqueue(message("C"), 64.0, middle, true);
    assert_eq!(queue.items[0].motion.sample(middle, false, true), before);
    let end = queue.items[0].motion.sample(middle + Duration::from_millis(250), false, true);
    assert_eq!((end.top, end.scale, end.alpha, end.content), (-92.0, 0.88, 1.0, 0.0));
}

/// 手动和自动关闭均向下淡出，旧层同时补位，动画完成后才移除。
#[test]
fn exit_is_per_item_and_preserves_remaining_opacity()
{
    let now = Instant::now(); // 可控时钟。
    let mut queue = ToastState::default(); // 两条消息的堆叠。
    queue.enqueue(message("A"), 64.0, now, true);
    queue.enqueue(message("B"), 64.0, now + Duration::from_millis(250), true);
    let close_time = now + Duration::from_millis(500); // 两条已稳定。
    let closing_id = queue.items[1].id; // 新前景的独立身份。
    queue.close(closing_id, close_time, true);
    assert_eq!(queue.items.len(), 2);
    assert_eq!(queue.items[1].motion.to.top, -48.0);
    assert_eq!(queue.items[1].motion.to.alpha, 0.0);
    assert_eq!(queue.items[0].motion.to.scale, 1.0);
    assert_eq!(queue.items[0].motion.from.alpha, 1.0);
    queue.tick(close_time + Duration::from_millis(250), true);
    assert_eq!(queue.items.len(), 1);
    queue.tick(now + Duration::from_secs(5), true);
    assert!(queue.items[0].closing);
    assert_eq!(queue.tick(now + Duration::from_millis(5250), true), None);
    assert!(queue.items.is_empty());
}

/// 悬停无空闲计时器，关闭动画直接落位，去重及容量规则保持。
#[test]
fn hover_and_disabled_animation_have_no_idle_frames()
{
    let now = Instant::now(); // 单调测试起点。
    let mut queue = ToastState::default(); // 有界队列。
    for index in 0..6
    {
        queue.enqueue(message(&index.to_string()), 64.0, now, false);
    }
    assert_eq!(queue.items.len(), 5);
    let duplicate = ToastRequest { dedupe_key: Some("same".into()), ..message("去重") }; // 同来源去重。
    assert!(queue.enqueue(duplicate.clone(), 64.0, now, false));
    assert!(!queue.enqueue(duplicate, 64.0, now, false));
    queue.hover(true, now + Duration::from_secs(1), false);
    assert_eq!(queue.tick(now + Duration::from_secs(10), false), None);
    queue.hover(false, now + Duration::from_secs(10), false);
    assert_eq!(queue.tick(now + Duration::from_secs(10), false), Some(3000));
    assert_eq!(queue.items.back().unwrap().motion.sample(now, false, false).alpha, 1.0);
}

#[test]
fn determinate_progress_updates_one_message_until_finished() {
    let now = Instant::now();
    let mut queue = ToastState::default();
    let start = ToastRequest { dedupe_key: Some("批次1".into()), loading: Some(true), progress: Some(0.), ..message("开始") };
    assert!(queue.enqueue(start.clone(), 64., now, false));
    let id = queue.items[0].id;
    assert!(queue.enqueue(ToastRequest { progress: Some(0.5), content: "1/2".into(), ..start.clone() }, 64., now, false));
    let done = ToastRequest { loading: Some(false), progress: None, content: "已收入两项".into(), ..start };
    assert!(queue.enqueue(done.clone(), 64., now, false));
    assert!(!queue.enqueue(done.clone(), 64., now, false));
    assert_eq!((queue.items.len(), queue.items[0].id, &queue.items[0].request), (1, id, &done));
}

/// 长旧消息折叠后只露出顶部，展开后恢复自己的测量高度。
#[test]
fn mixed_heights_do_not_leak_below_the_front_toast()
{
    let now = Instant::now(); // 可控时钟。
    let mut queue = ToastState::default(); // 一长一短的消息。
    queue.enqueue(message("长消息"), 160.0, now, false);
    queue.enqueue(message("短消息"), 64.0, now, false);
    let old = queue.items[0].motion.to; // 稳定折叠几何。
    assert!(old.top + old.height * old.scale <= 0.0);
    assert_eq!(old.height, 64.0);
    queue.hover(true, now, false);
    assert_eq!(queue.items[0].motion.to.height, 160.0);
}

/// 界面主题独立于桌面主题，动画遵守系统跟随优先级。
#[test]
fn independent_durations_and_visible_loading_control_wakeups()
{
    let now = Instant::now(); // 使用固定时间检查不同显示期限。
    let mut queue = ToastState::default();
    queue.enqueue(ToastRequest { duration_ms: 8000, loading: Some(true), ..message("长加载") }, 64.0, now, true);
    assert_eq!(queue.tick(now + Duration::from_millis(250), true), Some(33), "可见 loading 持续旋转");
    queue.enqueue(ToastRequest { duration_ms: 1000, ..message("短前景") }, 64.0, now + Duration::from_millis(250), true);
    assert_eq!(queue.tick(now + Duration::from_millis(500), true), Some(750), "折叠后层 loading 不浪费帧");
    queue.tick(now + Duration::from_millis(1250), true);
    assert!(!queue.items[0].closing);
    assert!(queue.items[1].closing, "后进入的短消息先退出");
    queue.tick(now + Duration::from_millis(1500), true);
    assert_eq!(queue.items.len(), 1);
    assert_eq!(queue.tick(now + Duration::from_millis(1500), true), Some(33));
    queue.hover(true, now + Duration::from_secs(2), false);
    assert_eq!(queue.tick(now + Duration::from_secs(3), false), None, "减少动态效果时保留静态 loading");
}

/// 界面主题独立于桌面主题，动画遵守系统跟随优先级。
#[test]
fn appearance_uses_interface_preferences_only()
{
    let mut preferences = ApplicationPreferences { theme: ApplicationTheme::Light, interface_animations: true, ..Default::default() }; // 产品默认偏好。
    preferences.desktop_appearance.theme = ApplicationTheme::Dark;
    let appearance = Appearance::resolve(&preferences, true, false); // 系统深色并关闭动画。
    assert!(!appearance.dark);
    assert!(!appearance.animated);
    preferences.theme = ApplicationTheme::System;
    preferences.follow_system_reduced_motion = false;
    let appearance = Appearance::resolve(&preferences, true, false);
    assert!(appearance.dark && appearance.animated);
}

/// 非空队列保存新 palette 后，同一消息的身份与时限不变，下一帧颜色立刻切换。
#[test]
fn saved_palette_repaints_existing_toasts_without_resetting_queue()
{
    let preferences = ApplicationPreferences::default(); // 权威已保存偏好。
    let _snapshot = TOAST_SNAPSHOT_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner()); // 共用前台快照的用例串行。
    let manager = ToastManager::install(None, preferences.clone(), None).unwrap(); // 真实管理器，测试只访问非 COM 状态。
    let now = Instant::now(); // 确定性队列时钟。
    {
        let mut runtime = manager.runtime.lock().unwrap();
        runtime.queue.enqueue(message("旧消息"), 64.0, now, false);
        runtime.queue.enqueue(message("新消息"), 64.0, now, false);
    }
    let before = manager.runtime.lock().unwrap().queue.items.iter().map(|item| (item.id, item.expires_at)).collect::<Vec<_>>(); // 原顺序、身份和期限。
    assert_eq!(manager.runtime.lock().unwrap().appearance.palette_colors().0, 0xFFFFFF); // 内置浅色表面。
    let palette = ThemeNotification { surface: Some("#0d1322".into()), ..Default::default() }; // 新主题表面。
    manager.update_preferences(preferences.clone(), Some(palette));
    {
        let runtime = manager.runtime.lock().unwrap();
        assert_eq!(runtime.queue.items.iter().map(|item| (item.id, item.expires_at)).collect::<Vec<_>>(), before);
        assert_eq!(runtime.appearance.palette_colors().0, 0x0D1322); // 下一帧从同一 appearance 读取新色。
    }
    manager.sync_appearance(preferences.clone(), false, true);
    assert_eq!(manager.runtime.lock().unwrap().appearance.palette_colors().0, 0x0D1322); // 页面同步不覆盖 Rust 权威 palette。
    manager.update_preferences(preferences, None); // 主题停用时回落内置调色板。
    let runtime = manager.runtime.lock().unwrap();
    assert_eq!(runtime.queue.items.iter().map(|item| (item.id, item.expires_at)).collect::<Vec<_>>(), before);
    assert_eq!(runtime.appearance.palette_colors().0, 0xFFFFFF);
    drop(runtime);
    manager.cleanup();
}

/// 真 HWND 验证长正文测量、关闭命中、主题切换和重复销毁。
#[test]
fn native_surface_theme_and_close_follow_rendered_frames()
{
    let preferences = ApplicationPreferences { theme: ApplicationTheme::Light, follow_system_reduced_motion: false, interface_animations: false, ..Default::default() }; // 确定性原生测试。
    let _snapshot = TOAST_SNAPSHOT_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner()); // 共用前台快照的用例串行。
    let manager = ToastManager::install(None, preferences, None).unwrap(); // 真实分层窗口（测试无宿主句柄）。
    crate::backend::platform::windows::refresh_policy::assume_notifications_visible_for_test();
    {
        let mut runtime = manager.runtime.lock().unwrap(); // 原生主线程入队。
        runtime.queue.enqueue(message(&"长正文换行测试。".repeat(15)), 64.0, Instant::now(), false);
    }
    crate::native_ui::render::toast::paint(&manager).unwrap();
    let frame = manager.runtime.lock().unwrap().frames[0].clone(); // 实际绘制的区域。
    assert!(frame.rect.bottom - frame.rect.top > 64.0);
    assert!(!frame.hit_close(frame.rect.left + 40.0, frame.rect.top + 32.0));
    assert!(frame.hit_close(frame.rect.right - 28.0, frame.rect.top + 32.0));
    let started = manager.runtime.lock().unwrap().queue.items[0].motion.started; // 换色前进场时间。
    let mut preferences = manager.runtime.lock().unwrap().preferences.clone(); // 模拟程序保存主题后再由页面补系统值。
    preferences.theme = ApplicationTheme::Dark;
    manager.update_preferences(preferences.clone(), None);
    manager.sync_appearance(preferences, true, false);
    manager.sync_appearance(ApplicationPreferences::default(), false, true); // 迟到页面的旧偏好不能覆写当前主题。
    assert!(manager.runtime.lock().unwrap().appearance.dark);
    crate::native_ui::render::toast::paint(&manager).unwrap();
    assert_eq!(manager.runtime.lock().unwrap().queue.items[0].motion.started, started);
    let scale = manager.runtime.lock().unwrap().scale; // 转回实际输入坐标。
    crate::native_ui::render::toast::pointer(&manager, Some(POINT { x: ((frame.rect.right - 28.0) * scale) as i32, y: ((frame.rect.top + 32.0) * scale) as i32 }), true);
    assert!(manager.runtime.lock().unwrap().queue.items.is_empty());
    manager.cleanup();
    manager.cleanup();
    assert!(manager.hwnd().is_invalid());
}

/// 浮岛投影按到达顺序给出活动消息，同来源同键去重，离场与过期项不进入投影。
#[test]
fn island_projection_orders_dedupes_and_drops_closed_messages()
{
    let now = Instant::now(); // 可重复的测试时钟。
    let mut queue = ToastState::default(); // 与正式窗口相同的队列。
    queue.enqueue(message("第一条"), 64.0, now, true);
    queue.enqueue(ToastRequest { dedupe_key: Some("same".into()), ..message("重复") }, 64.0, now, true);
    assert!(!queue.enqueue(ToastRequest { dedupe_key: Some("same".into()), ..message("重复") }, 64.0, now, true)); // 同来源同键被拒绝。
    queue.enqueue(message("第三条"), 64.0, now, true);
    let projected = project_island_messages(queue.items.iter(), &[]);
    assert_eq!(projected.iter().map(|message| message.content.as_str()).collect::<Vec<_>>(), ["第一条", "重复", "第三条"]);
    assert!(projected.iter().all(|message| message.received_at_ms > 0), "投影必须带墙钟到达时刻");
    assert_eq!(projected.iter().map(|message| message.id).collect::<Vec<_>>(), queue.items.iter().map(|item| item.id).collect::<Vec<_>>());
    let closed = projected[0].id; // 关闭最早进入的一条。
    queue.close(closed, now, true);
    assert_eq!(project_island_messages(queue.items.iter(), &[]).iter().map(|message| message.content.as_str()).collect::<Vec<_>>(), ["重复", "第三条"]);
    queue.tick(now + Duration::from_secs(5), true); // 全部超过 4 秒期限。
    assert!(project_island_messages(queue.items.iter(), &[]).is_empty(), "过期消息必须从投影移除");
}

/// 无宿主句柄时同步仍推进投影缓存；同一集合不重复推进。
#[test]
fn island_sync_tracks_projection_and_keeps_cache_stable()
{
    let _snapshot = TOAST_SNAPSHOT_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner()); // 共用前台快照的用例串行。
    let manager = ToastManager::install(None, ApplicationPreferences::default(), None).unwrap(); // 真实窗口，测试无宿主句柄。
    crate::backend::platform::windows::refresh_policy::assume_notifications_visible_for_test();
    manager.refresh(); // 空队列同步一次。
    assert!(manager.runtime.lock().unwrap().island_messages.is_empty());
    {
        let mut runtime = manager.runtime.lock().unwrap();
        runtime.queue.enqueue(message("同步"), 64.0, Instant::now(), false);
    }
    manager.refresh();
    let first = manager.runtime.lock().unwrap().island_messages.clone(); // 成功路径推进缓存。
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].content, "同步");
    manager.refresh(); // 同一集合不得再次推进。
    assert_eq!(manager.runtime.lock().unwrap().island_messages, first);
    manager.cleanup();
}

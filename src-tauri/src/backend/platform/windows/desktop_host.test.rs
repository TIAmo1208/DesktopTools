use super::{DeliveryFacts, SHELL_HIDE_ICONS_BIT, component_host_event_needs_time_consumers, event_reaches_monitor, host_event_kind, is_pixel_probe_region, match_desktop_item_monitor_assignments, shell_flag_state_icons_visible};
use crate::contracts::{DesktopHostMonitor, DesktopItem, DesktopItemAvailability, HitRegion};
use std::collections::HashMap;
use windows::Win32::Foundation::POINT;

/// 验证透明桌面背景保留输入能力且不参与渲染像素门槛。
#[test]
fn pixel_probe_excludes_the_workspace_background()
{
    let region = HitRegion { id: "workspace-background".to_string(), kind: "workspace-background".to_string(), left: 0.0, top: 0.0, width: 1920.0, height: 1080.0, priority: 1, target_path: None };

    assert!(!is_pixel_probe_region(&region));
}

/// 验证 Shell `fHideIcons` 用户设置与恢复可见性语义相反。
#[test]
fn shell_hide_icons_setting_maps_to_restore_visibility()
{
    assert!(shell_flag_state_icons_visible(0));
    assert!(!shell_flag_state_icons_visible(SHELL_HIDE_ICONS_BIT));
}

/// 验证 Explorer 物理图标坐标按显示器边界匹配稳定项目引用。
#[test]
fn explorer_positions_assign_items_to_monitors()
{
    let monitors = [DesktopHostMonitor { id: "DISPLAY1".to_string(), name: "DISPLAY1".to_string(), primary: true, x: 0, y: 0, width: 1920, height: 1080, work_x: 0, work_y: 0, work_width: 1920, work_height: 1040, scale_factor: 1.0, dpi: 96 }, DesktopHostMonitor { id: "DISPLAY2".to_string(), name: "DISPLAY2".to_string(), primary: false, x: -1280, y: 0, width: 1280, height: 1024, work_x: -1280, work_y: 0, work_width: 1280, work_height: 984, scale_factor: 1.25, dpi: 120 }]; // 当前测试的负坐标混合 DPI 显示器集合。
    let items = [DesktopItem { stable_reference: r"C:\Users\User\Desktop\Project".to_string(), display_name: "Project".to_string(), system_image: None, availability: DesktopItemAvailability::Available }]; // 当前等待 Explorer 坐标匹配的项目。
    let positions = HashMap::from([(r"c:\users\user\desktop\project".to_string(), POINT { x: -400, y: 120 })]); // Explorer 返回的绝对解析名称和物理坐标。

    assert_eq!(match_desktop_item_monitor_assignments(&items, &monitors, &positions), [(items[0].stable_reference.clone(), "DISPLAY2".to_string(), crate::contracts::WorkspacePoint { left: 704.0, top: 96.0 })]);
}

/// 验证 loopback 数据通知不依赖时间消费者，时间滴答仍按时间消费者过滤。
#[test]
fn loopback_host_events_do_not_require_time_consumers()
{
    let loopback = r#"{"sequence":3,"kind":"loopback-data:astrbot-push","unixMillis":1700000000000}"#;
    let tick = r#"{"sequence":4,"kind":"time-tick","unixMillis":1700000000000}"#;
    assert_eq!(host_event_kind(loopback).as_deref(), Some("loopback-data:astrbot-push"));
    assert!(!component_host_event_needs_time_consumers(loopback));
    assert!(component_host_event_needs_time_consumers(tick));
    assert!(component_host_event_needs_time_consumers("{"));
}

/// 浮岛消息事件必须同时进入 Rust 转发白名单与注入桥的事件映射，否则订阅方收不到。
#[test]
fn island_message_event_is_forwarded_and_mapped_to_the_read_command()
{
    assert!(super::FORWARDED_EVENTS.contains(&"island-messages-changed"), "事件必须由宿主转发到原生 WebView");
    let script = super::native_bridge_script("http://desktop-tools-host-0.localhost");
    assert!(script.contains(r#""island-messages-changed": "get_island_messages""#), "注入桥必须把事件映射到只读投影命令");
}

/// 插件消息是一次性真事件：进转发白名单与真投递分支，不借原生消息快照恢复。
#[test]
fn plugin_message_event_uses_the_true_delivery_path()
{
    assert!(super::FORWARDED_EVENTS.contains(&crate::contracts::ISLAND_PLUGIN_MESSAGE_EVENT), "插件消息事件必须由宿主转发");
    let script = super::native_bridge_script("http://desktop-tools-host-0.localhost");
    assert!(script.contains(r#""island-plugin-message""#), "注入桥必须认识该事件");
    assert!(!script.contains(r#""island-plugin-message": "get_island_messages""#), "插件消息不得走快照恢复命令");
    assert!(script.contains(r#"eventName === "island-plugin-message""#), "必须进入一次性真事件分支");
    // 真事件分支按暂停策略投递：它不在 always 白名单里，暂停时由通用过滤丢弃。
    assert!(script.contains("if (!refreshPaused || always || payload?.error || payload?.deletedName) handler(payload)"), "真事件必须经过统一的暂停过滤");
    assert!(!script.contains(r#"always = eventName === "island-plugin-message""#), "插件消息不应绕过暂停策略");
    assert!(!script.contains("dsh_get_status"), "原生 DSH 事件已随领域删除");
}

/// 稳定身份的优先级：设备接口路径优先，其次 EDID 厂商/型号 + 连接器；两者都没有时不编造。
#[test]
fn stable_monitor_id_prefers_device_path_then_edid()
{
    let path = r"\\?\DISPLAY#DELA1B2#5&2b3c4d5e&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
    let from_path = super::stable_monitor_id(path, 0x674d, 0x2725, 4).expect("有设备路径时应有身份");
    assert_eq!(from_path, format!("dev:{path}"), "设备接口路径优先于 EDID");
    let from_edid = super::stable_monitor_id("", 0x674d, 0x2725, 4).expect("只有 EDID 时也应有身份");
    assert_eq!(from_edid, "edid:674d:2725:4", "EDID 身份带厂商、型号与连接器");
    assert!(super::stable_monitor_id("", 0, 0, 4).is_none(), "既无设备路径也无 EDID 时必须返回 None");
    // 同型号两台屏靠连接器区分。
    assert_ne!(super::stable_monitor_id("", 0x674d, 0x2725, 4), super::stable_monitor_id("", 0x674d, 0x2725, 9));
}

/// 设备接口路径必须是 `\\?\` 前缀 + 分段 + 接口类 GUID；序号与截断值一律拒绝。
#[test]
fn device_interface_path_is_validated()
{
    let stable = r"\\?\DISPLAY#DELA1B2#5&2b3c4d5e&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
    assert_eq!(super::normalize_device_interface(stable).as_deref(), Some(stable), "合法设备接口路径应原样保留");
    for value in [r"\\.\DISPLAY1", "", r"\\?\DISPLAY#DELA1B2#5&2b3c4d5e&0&UID4352", r"\\?\DISPLAY#DELA1B2#5&2b3c4d5e&0&UID4352#{e6f07b5f"]
    {
        assert!(super::normalize_device_interface(value).is_none(), "应拒绝：{value}");
    }
}

/// 真实活动路径：每台显示器要么有稳定身份，要么明确为空（认不出），且身份互不重复。
#[test]
fn enumerated_monitors_expose_unique_stable_ids()
{
    let monitors = super::enumerate_desktop_monitors().expect("本机应能枚举显示器");
    let mut seen = std::collections::HashSet::new();
    for monitor in &monitors
    {
        let stable = super::monitor_stable_id(&monitor.id);
        if stable.is_empty()
        {
            continue; // 没有 EDID 的虚拟屏可能认不出，不强行编造身份。
        }
        assert!(stable.starts_with("dev:") || stable.starts_with("edid:"), "身份格式不对：{stable}");
        assert!(seen.insert(stable.clone()), "两台显示器拿到同一个稳定身份：{stable}");
    }
}

/// 覆盖键只投影 WebView 已消费的数值令牌；未知键与空覆盖不注入。
#[test]
fn ui_overrides_projection_maps_known_tokens_only()
{
    let overrides = std::collections::BTreeMap::from([
        ("settings.radius.surface".to_string(), 10.),
        ("settings.font.size".to_string(), 15.),
        ("official.weather.card.radius".to_string(), 8.),
    ]);
    assert_eq!(super::ui_css_from(&overrides).as_deref(), Some(":root{--interface-font-size:15px !important;--surface-radius:10px !important;}"));
    assert_eq!(super::ui_css_from(&std::collections::BTreeMap::new()), None);
    assert_eq!(super::ui_css_from(&std::collections::BTreeMap::from([("unknown.key".to_string(), 1.)])), None);
}

/// 暂停只挡非豁免事件；门户监听故障仍需投递以免丢重连信号。
#[test]
fn paused_screens_skip_only_non_exempt_events()
{
    let paused = DeliveryFacts { paused: true, ..Default::default() };
    assert!(event_reaches_monitor("preferences-changed", &paused), "偏好变化不因暂停丢弃");
    assert!(event_reaches_monitor("desktop-refresh-policy-changed", &paused), "策略事件本身要能改变暂停状态");
    assert!(event_reaches_monitor("collect-items-changed", &paused));
    assert!(!event_reaches_monitor("music-session-changed", &paused), "普通事件在暂停时跳过");
    assert!(event_reaches_monitor("music-session-changed", &DeliveryFacts { watcher_failed: true, ..paused }), "门户监听故障仍要投递");
    assert!(event_reaches_monitor("music-session-changed", &DeliveryFacts { paused: false, ..Default::default() }), "未暂停时正常投递");
}

/// 频谱事件只投给「音乐控件与频谱都开启且该屏有音乐控件」的显示器。
#[test]
fn spectrum_events_follow_monitor_ownership()
{
    let off = DeliveryFacts { spectrum_event: true, spectrum_active: false, has_music_control: true, ..Default::default() };
    assert!(!event_reaches_monitor("audio-spectrum-changed", &off), "频谱未开启时没有订阅者");
    let elsewhere = DeliveryFacts { spectrum_event: true, spectrum_active: true, has_music_control: false, ..Default::default() };
    assert!(!event_reaches_monitor("audio-spectrum-changed", &elsewhere), "该屏没有音乐控件");
    let owned = DeliveryFacts { spectrum_event: true, spectrum_active: true, has_music_control: true, ..Default::default() };
    assert!(event_reaches_monitor("audio-spectrum-changed", &owned));
    assert!(event_reaches_monitor("preferences-changed", &DeliveryFacts { has_music_control: false, ..Default::default() }), "非频谱事件不受归属判定影响");
}

/// 组件宿主事件按时间消费者投递；loopback 数据通知不需要消费者。
#[test]
fn component_host_events_need_time_consumers_unless_loopback()
{
    let none = DeliveryFacts { has_time_consumers: false, loopback_event: false, ..Default::default() };
    assert!(!event_reaches_monitor(crate::contracts::COMPONENT_HOST_EVENT, &none), "没有时间消费者就不投递时间事件");
    assert!(event_reaches_monitor(crate::contracts::COMPONENT_HOST_EVENT, &DeliveryFacts { has_time_consumers: true, ..none }), "有时间消费者时投递");
    assert!(event_reaches_monitor(crate::contracts::COMPONENT_HOST_EVENT, &DeliveryFacts { loopback_event: true, ..none }), "通道数据通知按通道订阅投递");
    assert!(event_reaches_monitor("preferences-changed", &none), "其它事件与时间消费者无关");
}

/// 拖动预览的源框相对锚点计算；缺可见节点时按下标紧凑排列并给默认尺寸。
#[test]
fn drag_preview_visuals_place_items_relative_to_anchor()
{
    let region = |id: &str, left: f64, top: f64, width: f64, height: f64| HitRegion { id: id.to_string(), kind: "desktop-item".to_string(), left, top, width, height, priority: 1, target_path: None };
    let anchor = region("item.a", 100.0, 200.0, 80.0, 100.0);
    let other = region("item.b", 130.0, 190.0, 80.0, 100.0);
    let ids = vec!["item.a".to_string(), "item.b".to_string()];
    let offset = crate::contracts::WorkspacePoint { left: 5.0, top: 7.0 };
    let visuals = super::drag_preview_visuals(&ids, &[&anchor, &other], &offset);
    assert_eq!(visuals[0]["itemId"], "item.a");
    assert_eq!(visuals[0]["bounds"]["left"], -5.0, "锚点自身减去指针抓取偏移");
    assert_eq!(visuals[0]["bounds"]["top"], -7.0);
    assert_eq!(visuals[1]["bounds"]["left"], 25.0, "其余条目相对锚点");
    assert_eq!(visuals[1]["bounds"]["top"], -17.0);
    assert_eq!(visuals[1]["bounds"]["width"], 80.0);
    let missing = super::drag_preview_visuals(&ids, &[&anchor], &offset);
    assert_eq!(missing[1]["bounds"]["left"], 7.0, "缺可见节点时按 12 DIP 紧凑排列");
    assert_eq!(missing[1]["bounds"]["width"], 78.0, "缺尺寸时回落到默认宽");
    assert_eq!(missing[1]["bounds"]["height"], 98.0);
}

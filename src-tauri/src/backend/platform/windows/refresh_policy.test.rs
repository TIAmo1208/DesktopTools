use super::*;

/// 部分遮挡不能暂停，负坐标及跨屏覆盖分别判定。
#[test]
fn coverage_is_per_monitor()
{
    let left = RECT { left: -1920, top: 0, right: 0, bottom: 1080 }; // 左侧显示器覆盖窗口。
    assert!(covers(left, -1920, 0, 1920, 1040));
    assert!(!covers(left, 0, 0, 1920, 1040));
    assert!(!covers(RECT { right: -1, ..left }, -1920, 0, 1920, 1040));
    assert!(covers(RECT { right: 1920, ..left }, 0, 0, 1920, 1080));
}

#[test]
fn screenshot_tool_process_names_are_recognized()
{
    for name in ["screenclipper.exe", "snippingtool.exe", "screensketch.exe"]
    // 系统截图浮层的可执行文件名。
    {
        assert!(is_screenshot_process(name), "应识别截图工具：{name}");
    }
    for name in ["explorer.exe", "screenclip.exe", "snippingtools.exe", ""]
    // 相近名称不能误伤普通程序。
    {
        assert!(!is_screenshot_process(name), "不应把普通程序当截图工具：{name}");
    }
}

/// 会话锁定映射：0 是已锁定、1 是已解锁。方向与直觉相反，写反会让锁屏期间继续重绘。
#[test]
fn session_flags_map_zero_to_locked()
{
    assert_eq!(super::locked_from_session_flags(0), Some(true), "锁屏期间实测返回 0");
    assert_eq!(super::locked_from_session_flags(1), Some(false), "解锁操作时实测返回 1");
    assert_eq!(super::locked_from_session_flags(2), None, "未知值不推断锁定状态");
}

/// 暂停只按两个开关与前台事实判定：部分遮挡、未确认、覆盖查询失败都不误停。
#[test]
fn pause_policy_follows_switches_and_foreground_facts()
{
    let coverage = vec![Coverage { monitor_id: "covered".into(), work: true, screen: false }, Coverage { monitor_id: "partial".into(), work: false, screen: false }]; // 一屏被完全盖住，另一屏只有部分遮挡。
    let snapshot = |external_focus: Option<bool>, coverage: Option<Vec<Coverage>>| ForegroundSnapshot { external_focus, coverage, ..Default::default() };
    assert_eq!(paused_by_policy(&snapshot(Some(true), Some(coverage.clone())), PausePolicy::default()), (false, std::collections::HashSet::new()), "两项都关时不暂停");
    let focus = PausePolicy { on_focus: true, on_fullscreen: false };
    assert!(paused_by_policy(&snapshot(Some(true), Some(coverage.clone())), focus).0, "外部应用在前台时全部暂停");
    assert!(!paused_by_policy(&snapshot(Some(false), Some(coverage.clone())), focus).0, "本程序在前台时不暂停");
    let fullscreen = PausePolicy { on_focus: false, on_fullscreen: true };
    let (all, hosts) = paused_by_policy(&snapshot(Some(true), Some(coverage)), fullscreen);
    assert!(!all, "全屏开关不触发全局暂停");
    assert_eq!(hosts.into_iter().collect::<Vec<_>>(), ["covered"], "只停被完全覆盖的那屏");
    assert!(paused_by_policy(&snapshot(Some(true), None), fullscreen).1.is_empty(), "覆盖查询失败时不逐屏暂停");
}

/// 频谱是跨屏共享生产：仅副屏被覆盖时仍须发布；全屏焦点暂停、全部覆盖或锁屏才停发。
#[test]
fn shared_spectrum_keeps_publishing_while_another_monitor_is_unpaused()
{
    let both = [Coverage { monitor_id: "primary".into(), work: true, screen: false }, Coverage { monitor_id: "secondary".into(), work: true, screen: false }];
    let only_secondary = [Coverage { monitor_id: "secondary".into(), work: true, screen: false }];
    let one_host_paused = PausedState { all: false, hosts: ["secondary".to_string()].into_iter().collect() };
    assert!(spectrum_publishing_for(Some(false), Some(&both), &one_host_paused), "副屏暂停不能冻结主屏桌面和浮岛的共享频谱");
    assert!(!spectrum_publishing_for(Some(false), Some(&only_secondary), &one_host_paused), "所有屏都被覆盖暂停时共享频谱没有消费者，应停发");
    assert!(spectrum_publishing_for(Some(false), None, &one_host_paused), "覆盖查询未知时不能误判所有屏已暂停");
    assert!(spectrum_publishing_for(Some(false), Some(&both), &PausedState::default()), "两项关闭后应继续发布");
    assert!(!spectrum_publishing_for(Some(false), Some(&both), &PausedState { all: true, ..Default::default() }), "焦点暂停应停发");
    assert!(!spectrum_publishing_for(Some(true), Some(&both), &PausedState::default()), "锁屏仍需停发");
    assert!(spectrum_publishing_for(None, Some(&both), &PausedState::default()), "锁定状态未知不能误判为锁屏");
}

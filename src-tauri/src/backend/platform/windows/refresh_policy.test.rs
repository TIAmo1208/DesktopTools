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

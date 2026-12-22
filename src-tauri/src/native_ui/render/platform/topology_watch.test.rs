use super::*;

/// Explorer 拓扑只认 Progman/WorkerW/DefListView/列表窗口，其它 WinEvent 类不进重新发现路径。
#[test]
fn shell_window_classes_split_topology_from_other_windows()
{
    for class in ["Progman", "WorkerW", "SHELLDLL_DefView", "SysListView32"]
    {
        assert!(is_shell_topology_class(class), "桌面层窗口类应归入拓扑变化：{class}");
    }
    for class in ["", "Progman ", "SysHeader32", "Button", "CabinetWClass", "WorkerW2", "Shell_TrayWnd"]
    {
        assert!(!is_shell_topology_class(class), "非桌面层窗口类不得归入拓扑变化：{class}");
    }
}

/// Win+D 会以显示/隐藏、Z 序重排迁移桌面承载层而不销毁窗口；这些事件必须进入重新发现，其它对象事件不进入。
#[test]
fn shell_visibility_and_zorder_events_advance_topology_only()
{
    for event in [EVENT_OBJECT_CREATE, EVENT_OBJECT_DESTROY, EVENT_OBJECT_SHOW, EVENT_OBJECT_HIDE, EVENT_OBJECT_REORDER, EVENT_OBJECT_PARENTCHANGE]
    {
        assert!(is_shell_topology_event(event), "桌面窗口结构、显隐或 Z 序变化应触发拓扑确认：0x{event:X}");
    }
    for event in [0x8005u32, 0x8006, 0x8007, 0x800A, 0x800B, 0x800C, 0x800D, 0x800E, EVENT_SYSTEM_FOREGROUND]
    {
        assert!(!is_shell_topology_event(event), "无关或前台事件不得推进拓扑代际：0x{event:X}");
    }
}

/// 拓扑事件逐次推进独立代际；停止会回收监听线程与隐藏窗口，重建再次启动会复位旧代际。
#[test]
fn watcher_advances_topology_and_stops_cleanly()
{
    let watch = TopologyWatch::start().expect("启动桌面拓扑监听");
    let topology_before = topology_generation();
    signal_topology_changed();
    signal_topology_changed();
    assert_eq!(topology_generation(), topology_before + 2, "拓扑事件应逐次推进代际");
    // Drop 必须通知并等待监听线程退出；若无法停止会在 join 处卡住。
    drop(watch);
    // 拓扑重建会再次启动监听：同名窗口类已注册应按「已存在」复用，停止事件与线程资源不得残留，旧代际不继承。
    let second = TopologyWatch::start().expect("二次启动桌面拓扑监听（拓扑重建复用窗口类）");
    assert_eq!(topology_generation(), 0, "二次启动应复位旧拓扑代际");
    drop(second);
}

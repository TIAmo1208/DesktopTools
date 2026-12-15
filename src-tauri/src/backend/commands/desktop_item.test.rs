use std::time::Duration;

use super::{ChangeWait, SHELL_CHANGE_MERGE_BUDGET, SHELL_CHANGE_MERGE_WINDOW, merge_change_window};
use crate::backend::platform::windows::ShellChangeEvent;

/// 合并窗口收齐静默期内的普通失效与精确重命名，再由静默超时结束这一次协调。
#[test]
fn merge_window_collects_renames_until_quiet()
{
    // 合并窗口内依次到达的变化，最后一条表示静默超时。
    let mut waits = [ChangeWait::Received(ShellChangeEvent::Renamed { old_reference: "a".into(), new_reference: "b".into() }), ChangeWait::Received(ShellChangeEvent::Invalidated), ChangeWait::Received(ShellChangeEvent::Renamed { old_reference: "c".into(), new_reference: "d".into() }), ChangeWait::Quiet].into_iter();
    // 第一条来自 Shell 通知线程的重命名事实。
    let merged = merge_change_window(ShellChangeEvent::Renamed { old_reference: "0".into(), new_reference: "1".into() }, SHELL_CHANGE_MERGE_BUDGET, || waits.next().unwrap_or(ChangeWait::Quiet));
    assert!(!merged.closed, "静默超时不是来源关闭");
    assert_eq!(merged.renames, vec![("0".to_string(), "1".to_string()), ("a".to_string(), "b".to_string()), ("c".to_string(), "d".to_string())], "重命名事实按到达顺序全部保留，普通失效不产生重命名");
}

/// 来源关闭时合并立即结束并报告关闭，协调线程据此刻退出。
#[test]
fn merge_window_reports_closed_source()
{
    // 来源关闭后不再有后续变化的合并结果。
    let merged = merge_change_window(ShellChangeEvent::Invalidated, SHELL_CHANGE_MERGE_BUDGET, || ChangeWait::Closed);
    assert!(merged.closed, "来源关闭必须报告给协调线程");
    assert!(merged.renames.is_empty(), "只有失效事件时不产生重命名事实");
    assert_eq!(SHELL_CHANGE_MERGE_WINDOW, Duration::from_millis(250), "协调线程的合并窗口是 250 ms");
}

use std::time::Duration;

use super::{ChangeWait, SHELL_CHANGE_MERGE_BUDGET, SHELL_CHANGE_MERGE_WINDOW, desktop_menu_product_command, desktop_shell_rename_target, emit_workspace_fallback, merge_change_window};
use crate::backend::features::workspace::WorkspaceState;
use crate::backend::platform::windows::{NativeMenuOutcome, ShellChangeEvent};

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

/// 异常路径兜底只在工作区状态已安装且快照可读时发布一份当前快照；缺状态时一次 emit 都不调用。
#[test]
fn workspace_fallback_emits_current_snapshot_only_when_state_available()
{
    let root = std::env::temp_dir().join(format!("desktop-tools-fallback-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let workspace = WorkspaceState::load_with_components(root.join("workspace.json"), &[], &[]).unwrap();
    let current = workspace.snapshot().unwrap();
    let mut emitted = Vec::new();
    emit_workspace_fallback(Some(&workspace), |snapshot| emitted.push(snapshot.revision));
    assert_eq!(emitted, [current.revision], "缺口协调失败时应通知常驻按现有工作区修订重载");
    let mut missing_calls = 0;
    emit_workspace_fallback(None, |_| missing_calls += 1);
    assert_eq!(missing_calls, 0, "工作区状态未安装时没有可发布的快照");
    drop(workspace);
    let _ = std::fs::remove_dir_all(&root);
}

/// 系统 Shell 菜单的 rename 动词只把单选桌面项目转交编辑窗；产品命令编号与取消不误触发编辑。
#[test]
fn shell_menu_rename_targets_single_desktop_item_for_editor()
{
    let single = vec!["desktop-file".to_string()];
    let multiple = vec!["one".to_string(), "two".to_string()];
    assert_eq!(desktop_shell_rename_target(Some(NativeMenuOutcome::Rename), &single), Some("desktop-file".to_string()));
    assert_eq!(desktop_shell_rename_target(Some(NativeMenuOutcome::Rename), &multiple), None, "多选没有单一编辑目标");
    assert_eq!(desktop_shell_rename_target(Some(NativeMenuOutcome::Product(0x7000)), &single), None, "产品命令不能冒充 rename");
    assert_eq!(desktop_shell_rename_target(None, &single), None, "取消不打开编辑");
    assert_eq!(desktop_menu_product_command(Some(NativeMenuOutcome::Product(0x7000))), Some(0x7000));
    assert_eq!(desktop_menu_product_command(Some(NativeMenuOutcome::Rename)), None, "rename 动词不按产品编号解释");
    assert_eq!(desktop_menu_product_command(None), None);
}

use super::*;
use super::super::portal_tile::PortalViewMode;

/// 悬停只改变对应实例的键，其他屏的门户仍可复用。
#[test]
fn hover_transition_only_changes_its_own_portal()
{
    let mut sessions = PortalSessions::fixture("p", r"C:\资料", vec![], PortalState::Ready, None);
    let before = sessions.generation("p");
    assert!(sessions.hover("p", Some(0)));
    assert_eq!(sessions.hovered_row("p"), Some(0));
    assert_eq!(sessions.hovered_row("other"), None);
    assert!(!sessions.hover("p", Some(0)));
    assert!(sessions.hover("p", None));
    assert_eq!(sessions.hovered_row("p"), None);
    assert_eq!(sessions.generation("p"), before);
}

/// 两屏门户共用会话表，实例的本地输入不能导致其它门户重建。
#[test]
fn portal_interactions_only_invalidate_the_owning_instance()
{
    let mut sessions = PortalSessions::fixture("TEST-MON-A", r"C:\资料", vec![], PortalState::Ready, None);
    sessions.sessions.extend(PortalSessions::fixture("TEST-MON-B", r"D:\资料", vec![], PortalState::Ready, None).sessions);
    let initial = sessions.generation("TEST-MON-A");
    let before = sessions.generation("TEST-MON-B");
    sessions.set_scroll("TEST-MON-A", 20.);
    sessions.select("TEST-MON-A", Some(1));
    sessions.toggle_view("TEST-MON-A");
    assert_eq!(sessions.generation("TEST-MON-A"), initial + 3);
    assert_eq!(sessions.generation("TEST-MON-B"), before);
    assert_eq!(sessions.scroll("TEST-MON-B"), 0.);

    let mut fresh = PortalSessions::fixture("TEST-MON-A", r"C:\资料", vec![], PortalState::Empty, None);
    fresh.sessions.extend(PortalSessions::fixture("TEST-MON-B", r"D:\资料", vec![], PortalState::Ready, None).sessions);
    sessions.adopt_refreshed(fresh);
    assert_eq!(sessions.generation("TEST-MON-A"), initial + 4);
    assert_eq!(sessions.generation("TEST-MON-B"), before);
}

/// 面包屑：根目录只有根节点，子目录逐级追加；盘符根显示 `C:`。
#[test]
fn breadcrumb_walks_from_root()
{
    let nodes = breadcrumb("C:\\资料", "C:\\资料\\项目\\设计稿");
    let labels: Vec<&str> = nodes.iter().map(|node| node.label.as_str()).collect();
    assert_eq!(labels, ["资料", "项目", "设计稿"]);
    assert_eq!(nodes[2].path, "C:\\资料\\项目\\设计稿");
    assert_eq!(breadcrumb("C:\\", "C:\\").first().map(|node| node.label.as_str()), Some("C:"));
}

/// Shell 确认后本地门户行立即换名并重排，图标事实同步换位，选中与悬停跟随原行走；旧名不再留在界面。
#[test]
fn rename_item_projects_new_name_and_moves_selection_with_row()
{
    let items = vec![PortalItem { name: "A目录".into(), is_dir: true }, PortalItem { name: "b.txt".into(), is_dir: false }, PortalItem { name: "z.txt".into(), is_dir: false }];
    let mut sessions = PortalSessions::fixture("p", r"C:\资料", items, PortalState::Ready, None);
    sessions.select("p", Some(2));
    assert!(sessions.hover("p", Some(2)));
    let before = sessions.generation("p");
    assert!(sessions.rename_item("p", "z.txt", "0.txt"));
    let view = sessions.view("p").unwrap();
    assert_eq!(view.items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["A目录", "0.txt", "b.txt"], "目录仍优先，文件按新名称升序重排");
    assert!(!view.items.iter().any(|item| item.name == "z.txt"), "旧名称行立即消失");
    assert_eq!(view.icon_facts.iter().map(|fact| fact.path.as_str()).collect::<Vec<_>>(), [r"C:\资料\A目录", r"C:\资料\0.txt", r"C:\资料\b.txt"], "图标事实随条目同步换位与换路径");
    assert_eq!((view.selected, view.hover), (Some(1), Some(1)), "选中/悬停跟随被改名的行，不留在原索引");
    assert_eq!(sessions.generation("p"), before + 1, "会话代数推进以失效缓存");
    assert!(!sessions.rename_item("p", "z.txt", "别的.txt"), "旧名已不存在，不重复改名");
    assert!(!sessions.rename_item("missing", "b.txt", "c.txt"));

    let mut other = PortalSessions::fixture("p", r"C:\资料", vec![PortalItem { name: "A目录".into(), is_dir: true }, PortalItem { name: "b.txt".into(), is_dir: false }, PortalItem { name: "z.txt".into(), is_dir: false }], PortalState::Ready, None);
    other.select("p", Some(1));
    assert!(other.hover("p", Some(1)));
    assert!(other.rename_item("p", "z.txt", "0.txt"));
    let moved = other.view("p").unwrap();
    assert_eq!(moved.items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["A目录", "0.txt", "b.txt"]);
    assert_eq!((moved.selected, moved.hover), (Some(2), Some(2)), "选中/悬停不在被改名行时，重排后跟随原项目而不指向无关行");
    assert_eq!(moved.icon_facts[2].path, r"C:\资料\b.txt");
}

/// 真实 Shell 改名成功后的本地投影与目录重读：新名保留、旧名消失，滚动/选中/悬停/平铺视图不丢。
#[test]
fn confirmed_rename_and_disk_refresh_keep_new_name_and_view_state()
{
    let root = std::env::temp_dir().join(format!("desktop-tools-portal-session-rename-{}-{}", std::process::id(), crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    std::fs::create_dir_all(root.join("资料夹")).unwrap();
    for name in ["a.txt", "b.txt", "z.txt"]
    {
        std::fs::write(root.join(name), b"portal session").unwrap();
    }
    let portal: FolderPortalInstance = serde_json::from_value(serde_json::json!({
        "id": "p1", "rootPath": root.to_string_lossy(), "monitorId": "A",
        "bounds": {"left": 0, "top": 0, "width": 320, "height": 260}, "zIndex": 0,
        "appearance": {"title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": false, "autoExpand": false}
    }))
    .expect("门户场景可反序列化");
    let portals = vec![portal];
    let mut sessions = PortalSessions::read(&portals, true);
    let initial = sessions.view("p1").unwrap();
    assert_eq!(initial.state, PortalState::Ready);
    assert_eq!(initial.items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["资料夹", "a.txt", "b.txt", "z.txt"]);
    sessions.select("p1", Some(3));
    assert!(sessions.hover("p1", Some(3)));
    sessions.toggle_view("p1");
    sessions.set_scroll("p1", 12.0);
    drop(initial);
    let stale = PortalSessions::read_targets(&portals, true, &sessions.navigation_targets()); // 读于真实改名之前的在途旧快照。

    // 走与产品一致的真实 Shell STA 重命名，只改测试独占目录内的文件。
    let _serial = crate::backend::platform::windows::drag_test_lock();
    crate::backend::platform::windows::initialize_shell_apartment().unwrap();
    let owner = crate::backend::platform::windows::ShellMenuOwner::create().unwrap();
    let source = root.join("z.txt").to_string_lossy().into_owned();
    let renamed = crate::backend::platform::windows::rename_desktop_item(&owner, &source, "0.txt").unwrap();
    assert!(renamed.items.iter().any(|item| item.succeeded), "真实 Shell 改名应成功：{renamed:?}");
    assert!(root.join("0.txt").is_file() && !root.join("z.txt").exists());
    drop(owner);
    crate::backend::platform::windows::uninitialize_shell_apartment();
    drop(_serial);

    assert!(sessions.rename_item("p1", "z.txt", "0.txt"), "Shell 成功后立即换名");
    let watches = sessions.pending_rename_watches();
    assert_eq!(watches.len(), 1);
    let resolved = watches.iter().map(|(portal, directory, _, sequence)| (portal.clone(), directory.clone(), *sequence)).collect::<Vec<_>>();
    sessions.adopt_refreshed(stale);
    let after_stale = sessions.view("p1").unwrap();
    assert_eq!(after_stale.items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["资料夹", "0.txt", "a.txt", "b.txt"], "改名前的在途旧快照不能把旧名贴回界面");
    assert!(!after_stale.items.iter().any(|item| item.name == "z.txt"));
    assert_eq!((after_stale.selected, after_stale.hover, after_stale.view, sessions.scroll("p1")), (Some(1), Some(1), PortalViewMode::Tile, 12.0), "忽略旧快照的一轮仍保留新名、选中/悬停、平铺视图与滚动");
    assert!(!sessions.pending_renames.is_empty(), "目录重读尚未核对到新名前保留本地改名保护");
    let fresh = PortalSessions::read_targets(&portals, true, &sessions.navigation_targets());
    assert!(fresh.view("p1").unwrap().items.iter().any(|item| item.name == "0.txt"), "后台快照已读到最终名");
    // 后台刷新线程已看到最终名，泵线程消费裁决后清理该段历史，再采纳 fresh（保留滚动/选中/悬停/视图）。
    sessions.resolve_authoritative_renames(&resolved);
    sessions.adopt_refreshed(fresh);
    let view = sessions.view("p1").unwrap();
    assert_eq!(view.state, PortalState::Ready);
    assert_eq!(view.items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["资料夹", "0.txt", "a.txt", "b.txt"], "目录重读后新名仍存在，旧名不再出现");
    assert!(!view.icon_facts.iter().any(|fact| fact.path.ends_with("z.txt")), "图标事实不再指向旧路径");
    assert_eq!(view.icon_facts[1].path, std::path::Path::new(&view.current).join("0.txt").to_string_lossy(), "新名行的图标事实指向新路径");
    assert_eq!((view.selected, view.hover, view.view, sessions.scroll("p1")), (Some(1), Some(1), PortalViewMode::Tile, 12.0), "重排后的选中/悬停、平铺视图与滚动位置保留");
    assert!(sessions.pending_renames.is_empty(), "权威重读已看到新名后清除本地改名保护");
    std::fs::remove_dir_all(&root).unwrap();
}

/// 本地已确认改名但新名并未落盘（Shell 失败或外部回退）时，目录重读以磁盘事实为准并清除本地保护。
#[test]
fn local_rename_projection_yields_to_directory_truth_when_new_name_is_absent()
{
    let root = std::env::temp_dir().join(format!("desktop-tools-portal-missing-rename-{}-{}", std::process::id(), crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    let root_text = root.to_string_lossy().into_owned();
    let items = vec![PortalItem { name: "旧名.txt".into(), is_dir: false }];
    let mut local = PortalSessions::fixture("p", &root_text, items.clone(), PortalState::Ready, None);
    assert!(local.rename_item("p", "旧名.txt", "新名.txt"));
    assert!(!local.pending_renames.is_empty());
    let fresh = PortalSessions::fixture("p", &root_text, items, PortalState::Ready, None);
    let watches = local.pending_rename_watches();
    assert_eq!(watches.len(), 1);
    // 后台刷新线程确认磁盘真实不存在新名，泵线程只消费该裁决，随后采纳目录事实。
    let resolved = watches.iter().map(|(portal, directory, _, sequence)| (portal.clone(), directory.clone(), *sequence)).collect::<Vec<_>>();
    local.resolve_authoritative_renames(&resolved);
    local.adopt_refreshed(fresh);
    assert_eq!(local.view("p").unwrap().items[0].name, "旧名.txt", "新名在磁盘不存在时以目录读取结果为准");
    assert!(local.pending_renames.is_empty(), "权威快照没有新名时清除保护，避免界面长期保留未落盘名称");
}

/// 连续改名 a→b→c：任何迟到的旧快照（含只带 b 的中间快照）都不能回贴或清掉最新保护；读到 c 或后台裁决磁盘缺失后才采纳目录事实。
#[test]
fn chained_renames_keep_latest_name_against_late_old_snapshots_and_clear_on_authoritative_truth()
{
    let root_text = r"C:\资料";
    let base = vec![PortalItem { name: "a.txt".into(), is_dir: false }, PortalItem { name: "m.txt".into(), is_dir: false }];
    let mut local = PortalSessions::fixture("p", root_text, base.clone(), PortalState::Ready, None);
    // 读于首次改名之前的在途快照 a。
    let before_first = PortalSessions::fixture("p", root_text, base.clone(), PortalState::Ready, None);
    assert!(local.rename_item("p", "a.txt", "b.txt"));
    let watches_after_first = local.pending_rename_watches();
    assert_eq!(watches_after_first.iter().map(|(_, _, name, _)| name.as_str()).collect::<Vec<_>>(), ["b.txt"]);
    // 读于第二次改名之前的在途快照 b（两份独立实例，模拟不同时刻的后台读取）。
    let before_second = PortalSessions::fixture("p", root_text, vec![PortalItem { name: "b.txt".into(), is_dir: false }, PortalItem { name: "m.txt".into(), is_dir: false }], PortalState::Ready, None);
    assert!(local.rename_item("p", "b.txt", "c.txt"));
    let watches_after_second = local.pending_rename_watches();
    assert_eq!(watches_after_second[0].2, "c.txt");
    assert!(watches_after_second[0].3 > watches_after_first[0].3, "每次确认有递增值的序列");
    assert_eq!(local.pending_renames.get("p").unwrap().len(), 2, "按门户保留完整 a→b→c 历史");
    assert_eq!(local.pending_renames.get("p").unwrap().iter().map(|entry| (entry.old_name.as_str(), entry.new_name.as_str())).collect::<Vec<_>>(), [("a.txt", "b.txt"), ("b.txt", "c.txt")]);

    // 最早 a 快照最后才到：本地 c 与两份历史完整保留。
    local.adopt_refreshed(before_first);
    assert_eq!(local.view("p").unwrap().items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["c.txt", "m.txt"], "a 旧快照不能把 c 覆盖回 a");
    assert_eq!(local.pending_renames.get("p").unwrap().len(), 2, "旧快照不能清掉改名链保护");

    // 第一次确认那条慢刷新现在才回：它只观察到 b，后台裁决只能清 seq1；第二次确认的 b→c 保护必须留下，b 旧快照仍不能覆盖 c。
    let resolved_first = watches_after_first.iter().map(|(portal, directory, _, sequence)| (portal.clone(), directory.clone(), *sequence)).collect::<Vec<_>>();
    local.resolve_authoritative_renames(&resolved_first);
    assert_eq!(local.pending_renames.get("p").unwrap().len(), 1, "只清理快照实际观察到的旧确认，不误清之后的 b→c");
    local.adopt_refreshed(before_second);
    assert_eq!(local.view("p").unwrap().items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["c.txt", "m.txt"], "中间 b 快照不能覆盖更新的 c");
    assert_eq!(local.pending_renames.get("p").unwrap().len(), 1);

    // 新快照真正看到 c：后台裁决清理剩余历史，采纳目录事实。
    let fresh_c = PortalSessions::fixture("p", root_text, vec![PortalItem { name: "c.txt".into(), is_dir: false }, PortalItem { name: "m.txt".into(), is_dir: false }], PortalState::Ready, None);
    let resolved_second = watches_after_second.iter().map(|(portal, directory, _, sequence)| (portal.clone(), directory.clone(), *sequence)).collect::<Vec<_>>();
    local.resolve_authoritative_renames(&resolved_second);
    local.adopt_refreshed(fresh_c);
    assert_eq!(local.view("p").unwrap().items[0].name, "c.txt");
    assert!(local.pending_renames.is_empty(), "权威快照看到最终名后清空对应历史");

    // 再改名 c→d 后磁盘真实回退/缺失：后台裁决（d 不存在）清掉对应 pending，采纳目录事实 c。
    assert!(local.rename_item("p", "c.txt", "d.txt"));
    let watches_after_third = local.pending_rename_watches();
    let resolved_third = watches_after_third.iter().map(|(portal, directory, _, sequence)| (portal.clone(), directory.clone(), *sequence)).collect::<Vec<_>>();
    let reverted = PortalSessions::fixture("p", root_text, vec![PortalItem { name: "c.txt".into(), is_dir: false }, PortalItem { name: "m.txt".into(), is_dir: false }], PortalState::Ready, None);
    local.resolve_authoritative_renames(&resolved_third);
    local.adopt_refreshed(reverted);
    assert_eq!(local.view("p").unwrap().items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["c.txt", "m.txt"], "最终名不存在时以磁盘真实状态为准");
    assert!(local.pending_renames.is_empty(), "对应 pending 清理干净");
}

/// Error 是目录的权威状态：fresh Error 即使用户尚未消费后台裁决也不能被 pending 吞掉；显示错误与重试，下一次成功/回退快照正常恢复目录事实。
#[test]
fn error_refresh_is_adopted_over_pending_and_recovers_to_truth()
{
    let root_text = r"C:\资料";
    let mut local = PortalSessions::fixture("p", root_text, vec![PortalItem { name: "a.txt".into(), is_dir: false }], PortalState::Ready, None);
    assert!(local.rename_item("p", "a.txt", "b.txt"));
    let error = PortalSessions::fixture("p", root_text, Vec::new(), PortalState::Error, Some("读取目录失败".into()));
    // 本层不经过 resolver：仍有 pending 时 Error 也必须直接替换旧 Ready 行（清链由后台裁决负责）。
    local.adopt_refreshed(error);
    let view = local.view("p").unwrap();
    assert_eq!(view.state, PortalState::Error, "Error 快照不能被 pending 保护吞掉而长期显示旧 Ready");
    assert!(view.items.is_empty(), "Error 态不得保留旧 Ready 行");
    assert_eq!(view.error.as_deref(), Some("读取目录失败"), "错误正文与重试入口所需的 Error 状态保留");
    assert!(!local.pending_rename_watches().is_empty(), "未经过后台裁决的口径下不清链，但显示 Error 不依赖链被清理");

    // Error 后下一次成功快照看到真实最终名 b：清理链并恢复 Ready 正确行。
    local.adopt_refreshed(PortalSessions::fixture("p", root_text, vec![PortalItem { name: "b.txt".into(), is_dir: false }], PortalState::Ready, None));
    let view = local.view("p").unwrap();
    assert_eq!(view.state, PortalState::Ready);
    assert_eq!(view.items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["b.txt"]);
    assert_eq!(view.error, None);
    assert!(local.pending_rename_watches().is_empty());

    // 再次确认 b→c；fresh Error 经后台裁决清链后采纳 Error，随后成功快照回退到旧名 a 也能正常更新。
    assert!(local.rename_item("p", "b.txt", "c.txt"));
    let watches = local.pending_rename_watches();
    let resolved = watches.iter().map(|(portal, directory, _, sequence)| (portal.clone(), directory.clone(), *sequence)).collect::<Vec<_>>();
    local.resolve_authoritative_renames(&resolved);
    local.adopt_refreshed(PortalSessions::fixture("p", root_text, Vec::new(), PortalState::Error, Some("目录不可访问".into())));
    let view = local.view("p").unwrap();
    assert_eq!(view.state, PortalState::Error);
    assert!(view.items.is_empty());
    assert!(local.pending_rename_watches().is_empty(), "Error 的后台裁决清理对应 pending 链");

    local.adopt_refreshed(PortalSessions::fixture("p", root_text, vec![PortalItem { name: "a.txt".into(), is_dir: false }], PortalState::Ready, None));
    let view = local.view("p").unwrap();
    assert_eq!(view.state, PortalState::Ready, "Error 后下一次成功快照能正常回落/恢复到目录事实");
    assert_eq!(view.items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["a.txt"]);
    assert_eq!(view.error, None);
    assert!(local.pending_rename_watches().is_empty());
}

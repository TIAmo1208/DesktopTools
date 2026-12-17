use super::*;

/// 桌面背景菜单在“新建围栏”“新建文件夹门户”同组内新增“添加天气”，并返回该动作的产品命令编号。
#[test]
fn background_menu_offers_weather_creation_next_to_fence_and_folder_portal()
{
    let monitor = DesktopHostMonitor { id: "A".into(), name: "主屏".into(), primary: true, x: 0, y: 0, width: 1920, height: 1080, work_x: 0, work_y: 0, work_width: 1920, work_height: 1040, scale_factor: 1.0, dpi: 96 }; // 单屏菜单坐标来源。
    let snapshot = WorkspaceSnapshot::default(); // 空白桌面只需要菜单项本身。
    let choice = choose_workspace_menu(&snapshot, &monitor, WorkspaceContextMenuTarget::Background, 10.0, 20.0, |target, _, _, commands| {
        assert!(matches!(target, NativeMenuTarget::Background));
        let labels = commands.iter().map(|command| command.label.as_str()).collect::<Vec<_>>(); // 本次菜单展示的全部项目文案。
        assert_eq!(labels, vec!["新建围栏", "新建文件夹门户", "添加天气", "刷新桌面项目", "打开设置"], "添加天气必须与创建类动作同组且顺序稳定");
        let weather = commands.iter().find(|command| command.label == "添加天气").unwrap(); // 新增的创建入口项。
        assert!(weather.enabled);
        Ok(Some(weather.id))
    })
    .unwrap(); // 只解释选择结果，创建参数由统一入口补齐。
    assert!(matches!(choice, WorkspaceMenuAction::Weather), "添加天气必须由统一创建入口执行，不在这里构造布局命令");
}

/// 桌面背景菜单的「打开设置」必须可用并走设置窗入口，不能是恒灰的死项。
#[test]
fn background_menu_opens_settings_through_the_window_entry()
{
    let monitor = DesktopHostMonitor { id: "A".into(), name: "主屏".into(), primary: true, x: 0, y: 0, width: 1920, height: 1080, work_x: 0, work_y: 0, work_width: 1920, work_height: 1040, scale_factor: 1.0, dpi: 96 };
    let snapshot = WorkspaceSnapshot::default();
    let choice = choose_workspace_menu(&snapshot, &monitor, WorkspaceContextMenuTarget::Background, 10.0, 20.0, |_, _, _, commands| {
        let settings = commands.iter().find(|command| command.label == "打开设置").expect("背景菜单含打开设置");
        assert!(settings.enabled, "设置入口不能是恒灰死项");
        assert_eq!(settings.id, OPEN_SETTINGS, "设置项沿用注册表菜单同一编号");
        Ok(Some(settings.id))
    })
    .unwrap();
    assert!(matches!(choice, WorkspaceMenuAction::Settings), "必须走设置窗入口，不构造布局命令");
}

/// 桌面背景菜单的「新建文件夹门户」必须接到同一创建入口，不能解析成空动作。
#[test]
fn background_menu_wires_folder_portal_to_the_creation_entry()
{
    let monitor = DesktopHostMonitor { id: "A".into(), name: "主屏".into(), primary: true, x: 0, y: 0, width: 1920, height: 1080, work_x: 0, work_y: 0, work_width: 1920, work_height: 1040, scale_factor: 1.0, dpi: 96 };
    let snapshot = WorkspaceSnapshot::default();
    let choice = choose_workspace_menu(&snapshot, &monitor, WorkspaceContextMenuTarget::Background, 10.0, 20.0, |_, _, _, commands| {
        let portal = commands.iter().find(|command| command.label == "新建文件夹门户").expect("背景菜单含新建文件夹门户");
        assert!(portal.enabled, "门户入口保持可用");
        Ok(Some(portal.id))
    })
    .unwrap();
    assert!(matches!(choice, WorkspaceMenuAction::FolderPortal), "必须走选目录加同一布局事务的创建入口，不能解析成空动作");
}

/// 桌面背景菜单的「刷新桌面项目」返回独立动作，与布局命令区分：它要重读 Shell 事实再协调。
#[test]
fn background_menu_reports_refresh_as_its_own_action()
{
    let monitor = DesktopHostMonitor { id: "A".into(), name: "主屏".into(), primary: true, x: 0, y: 0, width: 1920, height: 1080, work_x: 0, work_y: 0, work_width: 1920, work_height: 1040, scale_factor: 1.0, dpi: 96 };
    let snapshot = WorkspaceSnapshot::default();
    let choice = choose_workspace_menu(&snapshot, &monitor, WorkspaceContextMenuTarget::Background, 10.0, 20.0, |_, _, _, commands| {
        let refresh = commands.iter().find(|command| command.label == "刷新桌面项目").expect("背景菜单含刷新项");
        assert!(refresh.enabled, "刷新项始终可用");
        Ok(Some(refresh.id))
    })
    .unwrap();
    assert!(matches!(choice, WorkspaceMenuAction::Refresh), "刷新不构造布局命令，交给 Shell 协调路径");
}

/// 验证菜单展示、DPI 坐标和选择解释通过同一入口执行。
#[test]
fn menu_selection_preserves_target_and_rejects_disabled_actions()
{
    let monitor = DesktopHostMonitor { id: "A".into(), name: "主屏".into(), primary: true, x: -1920, y: 0, width: 1920, height: 1080, work_x: -1920, work_y: 30, work_width: 1920, work_height: 1050, scale_factor: 1.5, dpi: 144 }; // 混合 DPI 的菜单坐标来源。
    let mut snapshot = WorkspaceSnapshot::default(); // 当前独立布局。
    let choice = choose_workspace_menu(&snapshot, &monitor, WorkspaceContextMenuTarget::Background, 10.0, 20.0, |target, x, y, commands| {
        assert!(matches!(target, NativeMenuTarget::Background));
        assert_eq!((x, y), (-1905, 60));
        assert!(!commands.iter().any(|command| command.label == "编辑布局"));
        Ok(commands.iter().find(|command| command.label == "新建围栏").map(|command| command.id))
    })
    .unwrap(); // 真实菜单选择入口产生的布局动作。
    assert!(matches!(choice, WorkspaceMenuAction::Layout(WorkspaceCommand::CreateFence { .. })));
    for ids in [vec!["one".to_string()], vec!["one".to_string(), "two".to_string()]]
    {
        let created = choose_workspace_menu(&snapshot, &monitor, WorkspaceContextMenuTarget::Items { item_ids: ids.clone() }, 2000.0, 2000.0, |target, _, _, commands| {
            assert!(matches!(target, NativeMenuTarget::Items(ref selected) if selected == &ids));
            assert!(!commands.iter().any(|command| command.label == "编辑布局"));
            let command = commands.last().unwrap(); // 无已有围栏时仍保留创建入口。
            assert_eq!(command.label, "新建围栏并移入");
            assert!(command.enabled);
            Ok(Some(command.id))
        })
        .unwrap(); // 新建与移入必须解释为一个组合命令。
        assert!(matches!(created, WorkspaceMenuAction::Layout(WorkspaceCommand::CreateFenceWithItems { item_ids, bounds, .. }) if item_ids == ids && bounds.left == 960.0 && bounds.top == 460.0));
    }
    assert!(matches!(choose_workspace_menu(&snapshot, &monitor, WorkspaceContextMenuTarget::Background, 0.0, 0.0, |_, _, _, _| Ok(None)).unwrap(), WorkspaceMenuAction::None));
    // 背景菜单不允许恒灰占位项：每个条目都必须可用。
    assert!(
        choose_workspace_menu(&snapshot, &monitor, WorkspaceContextMenuTarget::Background, 0.0, 0.0, |_, _, _, commands| {
            assert!(commands.iter().all(|command| command.enabled), "背景菜单不允许恒灰占位项");
            Ok(None)
        })
        .is_ok()
    );
    assert!(choose_workspace_menu(&snapshot, &monitor, WorkspaceContextMenuTarget::Background, f64::NAN, 0.0, |_, _, _, _| panic!("非法坐标不能打开菜单")).is_err());
    snapshot.fences.push(
        serde_json::from_value(serde_json::json!({
            "id": "f", "title": "工作", "monitorId": "A", "projectionMonitorId": null,
            "projectionBounds": null, "bounds": { "left": 0, "top": 0, "width": 320, "height": 240 },
            "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": false,
            "lastExpandedHeight": 240, "zIndex": 1
        }))
        .unwrap(),
    ); // 菜单打开时固定的目标围栏。
    // 围栏菜单内容与顺序按 `CONTEXT.md` 的旧基线：
    // 重命名 + 公共外观组（标题显示方式、功能选项显示）→ 折叠组（折叠时自动展开、折叠/展开）→ 排序组（排序方式）→ 解除围栏。
    let mut folded = snapshot.clone(); // 折叠态副本，保持其余布局不变。
    folded.fences[0].collapsed = true;
    assert!(
        choose_workspace_menu(&folded, &monitor, WorkspaceContextMenuTarget::Fence { fence_id: "f".into() }, 0.0, 0.0, |target, _, _, commands| {
            assert!(matches!(target, NativeMenuTarget::ProductOnly), "围栏菜单只有产品命令");
            let labels: Vec<&str> = commands.iter().map(|command| command.label.as_str()).collect();
            assert_eq!(labels, vec!["重命名", "标题显示方式", "功能选项显示", "折叠时自动展开", "展开", "排序方式", "解除围栏"], "围栏菜单按旧基线分组与顺序");
            // 分组线：折叠组、排序组、解除围栏三处各一条，前两项同组。
            let separators: Vec<bool> = commands.iter().map(|command| command.separator_before).collect();
            assert_eq!(separators, vec![false, false, false, true, false, true, true], "分组线与旧基线同源");
            assert_eq!(commands[3].checked, Some(false), "自动展开未开启");
            assert_eq!(commands[1].checked, None, "外观入口不是复选项");
            assert!(commands.iter().take(6).all(|command| !command.danger) && commands[6].danger, "只有解除围栏是危险命令");
            assert!(commands.iter().all(|command| command.enabled), "固定标题下三个入口都可用");
            Ok(None)
        })
        .is_ok()
    );
    // 三个选择菜单入口走同一条映射，且编号不与领域动作混用。
    assert_eq!(fence_menu_opener(OPEN_FENCE_TITLE_MODE), Some(FenceMenuOpener::TitleMode));
    assert_eq!(fence_menu_opener(OPEN_FENCE_BUTTON_MODE), Some(FenceMenuOpener::ButtonMode));
    assert_eq!(fence_menu_opener(OPEN_FENCE_SORT), Some(FenceMenuOpener::Sort));
    assert_eq!(fence_menu_opener(TOGGLE_FENCE), None, "领域动作不是菜单入口");
    // 悬浮标题下「功能选项显示」置灰（旧基线同一规则，领域层也会拒绝）。
    let mut hovered = snapshot.clone();
    hovered.tile_appearances.insert("fence:f".into(), serde_json::from_value(serde_json::json!({ "title": null, "titleMode": "hover", "buttonMode": "hover", "collapsed": false, "autoExpand": false })).expect("外观"));
    assert!(
        choose_workspace_menu(&hovered, &monitor, WorkspaceContextMenuTarget::Fence { fence_id: "f".into() }, 0.0, 0.0, |_, _, _, commands| {
            let button_mode = commands.iter().find(|command| command.label == "功能选项显示").expect("菜单含功能选项显示");
            assert!(!button_mode.enabled, "悬浮标题下功能选项显示必须置灰");
            assert!(commands.iter().filter(|command| command.label != "功能选项显示").all(|command| command.enabled), "其余项保持可用");
            Ok(None)
        })
        .is_ok()
    );
    // 禁用项仍必须被解释层拒绝：未归属任何围栏的项目不能「移出围栏」。
    assert!(
        choose_workspace_menu(&snapshot, &monitor, WorkspaceContextMenuTarget::Items { item_ids: vec!["item".into()] }, 0.0, 0.0, |_, _, _, commands| {
            assert!(commands.iter().any(|command| command.label == "移出围栏" && !command.enabled), "未归属项目时移出围栏必须禁用");
            Ok(commands.iter().find(|command| !command.enabled).map(|command| command.id))
        })
        .is_err()
    );
    let moved = choose_workspace_menu(&snapshot, &monitor, WorkspaceContextMenuTarget::Items { item_ids: vec!["item".into()] }, 0.0, 0.0, |target, _, _, commands| {
        assert!(matches!(target, NativeMenuTarget::Items(ref ids) if ids == &["item"]));
        Ok(commands.iter().find(|command| command.id == MOVE_TO_FENCE_FIRST && command.enabled).map(|command| command.id))
    })
    .unwrap(); // 动态编号必须解析回稳定围栏身份。
    assert!(matches!(moved, WorkspaceMenuAction::Layout(WorkspaceCommand::CommitItemDrag { target_fence_id: Some(ref id), .. }) if id == "f"));
    // 围栏菜单选择：按命令编号找回（第一项现在是复选项，不能按位置假定折叠命令）。
    let fence_commands = choose_workspace_menu(&snapshot, &monitor, WorkspaceContextMenuTarget::Fence { fence_id: "f".into() }, 0.0, 0.0, |_, _, _, commands| {
        Ok(commands.iter().find(|command| command.label == "折叠").map(|command| command.id))
    })
    .unwrap();
    assert!(matches!(fence_commands, WorkspaceMenuAction::Layout(WorkspaceCommand::SetFenceCollapsed { collapsed: true, .. })), "折叠命令解释成折叠事务");
}

/// 桌面项目菜单为单选提供「重命名」，多选时置灰且解释层拒绝；动作只传项目引用，不提前改本地名称。
#[test]
fn item_menu_rename_is_single_selection_only()
{
    let monitor = DesktopHostMonitor { id: "A".into(), name: "主屏".into(), primary: true, x: 0, y: 0, width: 1920, height: 1080, work_x: 0, work_y: 0, work_width: 1920, work_height: 1080, scale_factor: 1.0, dpi: 96 };
    let snapshot = WorkspaceSnapshot::default();
    let single = choose_workspace_menu(&snapshot, &monitor, WorkspaceContextMenuTarget::Items { item_ids: vec!["item".into()] }, 0.0, 0.0, |_, _, _, commands| {
        let rename = commands.iter().find(|command| command.label == "重命名").expect("菜单含重命名");
        assert_eq!(rename.id, RENAME_ITEM);
        assert!(rename.enabled);
        Ok(Some(rename.id))
    })
    .unwrap();
    assert!(matches!(single, WorkspaceMenuAction::RenameItem { item_id } if item_id == "item"));
    let multi = choose_workspace_menu(&snapshot, &monitor, WorkspaceContextMenuTarget::Items { item_ids: vec!["one".into(), "two".into()] }, 0.0, 0.0, |_, _, _, commands| {
        let rename = commands.iter().find(|command| command.label == "重命名").expect("菜单含重命名");
        assert!(!rename.enabled, "多选时内联重命名入口禁用");
        Ok(Some(rename.id))
    });
    assert!(multi.is_err(), "禁用项必须由解释层拒绝");
}

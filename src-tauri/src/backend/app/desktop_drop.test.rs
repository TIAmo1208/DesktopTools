use super::*;

/// 验证已转换的 DIP、遮挡和失效成员不会误命中围栏。
#[test]
fn drop_fence_uses_confirmed_geometry_and_current_membership()
{
    let mut snapshot: crate::contracts::WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 0, "unclassifiedItems": [],
        "fences": [{ "id": "fence", "title": "", "bounds": { "left": 0, "top": 0, "width": 200, "height": 200 }, "members": ["member"], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 200, "zIndex": 1 }]
    }))
    .unwrap(); // 当前共享归属的最小快照。
    let mut regions = vec![HitRegion { id: "fence".into(), kind: "fence".into(), left: 10.0, top: 20.0, width: 100.0, height: 100.0, priority: 1, target_path: None }]; // 宿主发布的 DIP 围栏区域。
    let point = WorkspacePoint { left: 20.0, top: 30.0 }; // 平台已转换的工作区 DIP。
    assert_eq!(super::drop_fence_at(&point, &regions, &snapshot).as_deref(), Some("fence"));
    assert_eq!(super::drop_fence_at(&WorkspacePoint { left: 110.0, top: 30.0 }, &regions, &snapshot), None);
    regions.push(HitRegion { id: "member".into(), kind: "desktop-item".into(), priority: 2, ..regions[0].clone() });
    // 插入槽由渲染端按网格几何发布：这里用围栏本体矩形代成员槽，指针落在槽心左侧。
    regions.push(HitRegion { id: "member".into(), kind: "fence-slot".into(), priority: -1, ..regions[0].clone() });
    assert_eq!(super::drop_before_item_at(&point, &regions, &snapshot.fences[0], &[]).flatten().as_deref(), Some("member"));
    assert_eq!(super::drop_before_item_at(&point, &regions, &snapshot.fences[0], &["member".into()]), Some(None), "唯一成员被排除时按末尾追加，等于原地不动");
    assert_eq!(super::drop_fence_at(&point, &regions, &snapshot).as_deref(), Some("fence"));
    snapshot.fences[0].members.clear();
    assert_eq!(super::drop_fence_at(&point, &regions, &snapshot), None);
    regions[1].kind = "component".into();
    assert_eq!(super::drop_fence_at(&point, &regions, &snapshot), None);
    regions.pop();
    snapshot.fences.clear();
    assert_eq!(super::drop_fence_at(&point, &regions, &snapshot), None);
}

/// 插入槽跟着网格走：同一行按槽心分左右，换行处的落点是下一行首格，槽外空白才追加到末尾。
#[test]
fn fence_insertion_follows_published_grid_slots()
{
    let snapshot: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({"schemaVersion":1,"revision":0,"unclassifiedItems":[],"fences":[{"id":"fence","title":"","bounds":{"left":0,"top":0,"width":200,"height":200},"members":["a","b","c"],"layoutMode":"tile","scrollTop":0,"collapsed":false,"lastExpandedHeight":200,"zIndex":1}]})).unwrap(); // 两列网格：a b / c。
    // 渲染端按格宽与间隙发布槽位：a 与 b 同行、c 在第二排首格。
    let slot = |id: &str, left: f64, top: f64| HitRegion { id: id.into(), kind: "fence-slot".into(), left, top, width: 100.0, height: 100.0, priority: -1, target_path: None };
    let body = HitRegion { id: "fence".into(), kind: "fence".into(), left: 0.0, top: 0.0, width: 200.0, height: 200.0, priority: 1, target_path: None }; // 围栏本体。
    let regions = vec![body, slot("a", 0., 0.), slot("b", 100., 0.), slot("c", 0., 100.)];
    let insert = |x: f64, y: f64, excluded: &[String]| crate::backend::drop_bridge::fence_insertion(&snapshot.fences[0], &regions, (x, y), excluded).unwrap(); // 预览与提交共用这一份判定。
    // 槽心左侧插到该成员之前，右侧插到它的下一项之前；b 的右半跨行落到 c 之前。
    assert_eq!(insert(30., 50., &[]).0.as_deref(), Some("a"));
    assert_eq!(insert(70., 50., &[]).0.as_deref(), Some("b"));
    assert_eq!(insert(170., 50., &[]).0.as_deref(), Some("c"), "换行处的边界跟着槽位走，不会再算到半空里");
    // 插入线贴目标槽位前沿，也就是两格之间的间隙中点；末尾追加贴最后一个槽的后沿。
    assert_eq!(insert(30., 50., &[]).1, Some(crate::contracts::WorkspaceRect { left: 0.0, top: 0.0, width: 3.0, height: 100.0 }));
    assert_eq!(insert(170., 150., &[]).0, None, "最后一排的空格是末尾追加");
    assert_eq!(insert(170., 150., &[]).1, Some(crate::contracts::WorkspaceRect { left: 97.0, top: 100.0, width: 3.0, height: 100.0 }));
    // 被拖动的成员跳过自己：拖 a 落在自己的左半，落点是 b。
    assert_eq!(insert(30., 50., &["a".into()]).0.as_deref(), Some("b"));
    // 列表布局按上下判前后，插入线横着画。
    let mut list = snapshot.fences[0].clone();
    list.layout_mode = crate::contracts::FenceLayoutMode::List;
    let rows = vec![HitRegion { id: "fence".into(), kind: "fence".into(), left: 0.0, top: 0.0, width: 200.0, height: 200.0, priority: 1, target_path: None }, slot("a", 0., 0.), slot("b", 0., 100.), slot("c", 0., 200.)];
    let insert_row = |y: f64| crate::backend::drop_bridge::fence_insertion(&list, &rows, (50., y), &[]).unwrap();
    assert_eq!(insert_row(30.).0.as_deref(), Some("a"));
    assert_eq!(insert_row(130.).0.as_deref(), Some("b"));
    assert_eq!(insert_row(130.).1, Some(crate::contracts::WorkspaceRect { left: 0.0, top: 100.0, width: 100.0, height: 3.0 }));
    // 指针离开围栏本体就没有插入意图。
    assert!(crate::backend::drop_bridge::fence_insertion(&snapshot.fences[0], &regions, (400., 400.), &[]).is_none());
    // 提交路径取同一份判定：指针在 b 左半 → 插到 b 之前；落在最后一排空格 → 追加。
    let input = |x: f64, y: f64| DropInput { monitor_id: "screen".into(), pointer: WorkspacePoint { left: x, top: y }, regions: regions.clone(), scrolls: Vec::new() };
    assert_eq!(target_at(input(130., 50.), &snapshot, &["external".into()]).unwrap().unwrap().before_item_id.as_deref(), Some("b"));
    assert!(target_at(input(170., 150.), &snapshot, &["external".into()]).unwrap().unwrap().before_item_id.is_none());
    // 只有围栏本体（成员全滚出视口，没有槽位）时仍追加到末尾：不从保存的折叠位猜几何。
    let header = DropInput { regions: vec![HitRegion { id: "fence".into(), kind: "fence".into(), left: 0.0, top: 0.0, width: 200.0, height: 200.0, priority: 1, target_path: None }], ..input(30., 50.) };
    assert!(target_at(header, &snapshot, &["external".into()]).unwrap().unwrap().before_item_id.is_none());
    // 保存的折叠位不影响命中：槽位已发布就照常前插。
    let mut folded = snapshot;
    folded.fences[0].collapsed = true;
    assert_eq!(target_at(input(30., 50.), &folded, &["external".into()]).unwrap().unwrap().before_item_id.as_deref(), Some("a"));
}

/// 门户命中使用已发布的当前目录，不能把普通组件当作目录目标。
#[test]
fn portal_target_requires_a_matching_instance_and_current_path()
{
    let mut snapshot = WorkspaceSnapshot::default();
    snapshot.folder_portals.push(crate::contracts::FolderPortalInstance { id: "portal".into(), root_path: "D:/Project".into(), monitor_id: "screen".into(), bounds: crate::contracts::WorkspaceRect { left: 10.0, top: 10.0, width: 100.0, height: 100.0 }, z_index: 1, appearance: Default::default() });
    let input = |id: &str, path: Option<&str>| DropInput { monitor_id: "screen".into(), pointer: WorkspacePoint { left: 20.0, top: 20.0 }, regions: vec![HitRegion { id: id.into(), kind: "component".into(), left: 10.0, top: 10.0, width: 100.0, height: 100.0, priority: 1, target_path: path.map(str::to_string) }], scrolls: Vec::new() };
    let target = super::target_at(input("portal", Some("D:/Project/child")), &snapshot, &[]).unwrap().unwrap();
    assert_eq!(target.portal_id.as_deref(), Some("portal"));
    assert_eq!(target.portal_path.as_deref(), Some("D:/Project/child"));
    assert!(super::target_at(input("music", None), &snapshot, &[]).unwrap().is_none());
}

/// 拖到门户列表的某一行上时，最高优先级的命中是成员行而不是门户本体；此时仍要落到门户的当前目录，
/// 而被上层格子盖住的门户不能让投放穿透过去。
#[test]
fn portal_row_hit_still_targets_the_portal_directory()
{
    let mut snapshot = WorkspaceSnapshot::default();
    snapshot.folder_portals.push(crate::contracts::FolderPortalInstance { id: "portal".into(), root_path: "D:/Project".into(), monitor_id: "screen".into(), bounds: crate::contracts::WorkspaceRect { left: 10.0, top: 10.0, width: 100.0, height: 100.0 }, z_index: 1, appearance: Default::default() });
    let region = |id: &str, kind: &str, priority: i32, path: Option<&str>| HitRegion { id: id.into(), kind: kind.into(), left: 10.0, top: 10.0, width: 100.0, height: 100.0, priority, target_path: path.map(str::to_string) };
    let body = region("portal", "component", 3, Some("D:/Project/child"));
    let row = region("a.md", "desktop-item", 3, None);
    let input = |regions: Vec<HitRegion>| DropInput { monitor_id: "screen".into(), pointer: WorkspacePoint { left: 20.0, top: 20.0 }, regions, scrolls: Vec::new() };
    assert_eq!(super::target_at(input(vec![body.clone(), row]), &snapshot, &[]).unwrap().unwrap().portal_path.as_deref(), Some("D:/Project/child"), "行命中仍归门户");
    // 上层格子（更高 priority 的成员行）盖住门户：不穿透到被盖住的门户。
    assert!(super::target_at(input(vec![body, region("card.md", "desktop-item", 5, None)]), &snapshot, &[]).unwrap().is_none());
}
/// 拖到程序图标上才进入「用该程序打开」：普通文件、非当前成员、被更高层挡住都不算。
#[test]
fn open_with_only_accepts_current_program_members()
{
    let mut snapshot: crate::contracts::WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 0, "unclassifiedItems": [],
        "fences": [{ "id": "fence", "title": "", "bounds": { "left": 0, "top": 0, "width": 200, "height": 200 }, "members": ["C:\\Tools\\Editor.exe"], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 200, "zIndex": 1 }]
    }))
    .unwrap();
    let point = WorkspacePoint { left: 55.0, top: 65.0 }; // 图标中央 50% 方框内。
    let mut region = HitRegion { id: "C:\\Tools\\Editor.exe".into(), kind: "desktop-item".into(), left: 10.0, top: 20.0, width: 100.0, height: 100.0, priority: 2, target_path: None };
    // 围栏成员里的程序：算打开目标。
    assert_eq!(super::open_with_at(&point, &[region.clone()], &snapshot).as_deref(), Some("C:\\Tools\\Editor.exe"));
    // 图标四周 25% 的边缘不抢插入热区：拖到那里仍然是左右/上下插入。
    assert_eq!(super::open_with_at(&WorkspacePoint { left: 20.0, top: 30.0 }, &[region.clone()], &snapshot), None);
    // 普通文件不是程序：仍按原插入语义。
    region.id = "C:\\Docs\\说明.txt".into();
    snapshot.fences[0].members = vec![region.id.clone()];
    assert_eq!(super::open_with_at(&point, &[region.clone()], &snapshot), None);
    // 不在当前快照里的旧命中区不能开程序。
    region.id = "C:\\Tools\\Editor.exe".into();
    assert_eq!(super::open_with_at(&point, &[region], &snapshot), None);
}
/// 行级命中区与门户同 id、同 priority、带子目录：投放落到子文件夹而不是门户当前目录。
#[test]
fn portal_row_region_shares_the_portal_rank_and_wins_by_order()
{
    let mut snapshot = WorkspaceSnapshot::default();
    snapshot.folder_portals.push(crate::contracts::FolderPortalInstance { id: "portal".into(), root_path: "D:/Project".into(), monitor_id: "screen".into(), bounds: crate::contracts::WorkspaceRect { left: 10.0, top: 10.0, width: 100.0, height: 100.0 }, z_index: 1, appearance: Default::default() });
    let region = |path: &str| HitRegion { id: "portal".into(), kind: "component".into(), left: 10.0, top: 10.0, width: 100.0, height: 30.0, priority: 3, target_path: Some(path.into()) };
    let input = |regions: Vec<HitRegion>| DropInput { monitor_id: "screen".into(), pointer: WorkspacePoint { left: 20.0, top: 20.0 }, regions, scrolls: Vec::new() };
    // 门户本体在前、行区在后：同 rank 时后追加者胜出。
    let body = region("D:/Project");
    let row = region("D:/Project/child");
    assert_eq!(super::target_at(input(vec![body, row]), &snapshot, &[]).unwrap().unwrap().portal_path.as_deref(), Some("D:/Project/child"), "行区盖过门户本体");
}

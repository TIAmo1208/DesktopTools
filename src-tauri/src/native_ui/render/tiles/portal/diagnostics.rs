//! 门户自检：用临时目录核对导航、命中和状态。
use super::*;

/// 门户诊断：用临时目录跑导航、滚动与三态断言，输出 JSON；不开窗口、不碰用户目录。
///
/// 入口：`desktop-tools.exe --native-surface-portal`。退出码 0 全通过，1 有失败项。
pub fn run_portal() -> windows::core::Result<PortalReport>
{
    use windows::core::Error;
    let fail = |reason: String| Error::new(windows::Win32::Foundation::E_FAIL, reason);
    let root = temp_root().map_err(|error| fail(format!("门户自检临时目录创建失败：{error}")))?;
    let report = selftest(&root);
    let _ = std::fs::remove_dir_all(&root);
    Ok(report)
}

/// 一次门户自检的结果。
#[derive(Clone, Debug, serde::Serialize)]
pub struct PortalReport
{
    pub pid: u32,
    pub cases: Vec<PortalCase>,
    pub exit_code: i32,
}

/// 单条断言。
#[derive(Clone, Debug, serde::Serialize)]
pub struct PortalCase
{
    pub name: String,
    pub passed: bool,
    pub detail: String,
}

/// 取会话视图；门户自检的夹具一定存在会话。
fn view_of(sessions: &PortalSessions, id: &str) -> PortalView { sessions.view(id).expect("门户自检会话必须存在") }

/// 造临时目录并逐条断言。
fn selftest(root: &Path) -> PortalReport
{
    let mut cases = Vec::new();
    let mut check = |name: &str, passed: bool, detail: String| cases.push(PortalCase { name: name.to_string(), passed, detail });
    // 目录结构：子目录、空目录、深层目录与足量文件（条目超过一屏）。
    let sub = root.join("子目录");
    let empty = root.join("空目录");
    let deep = root.join("深").join("一").join("二");
    let missing = root.join("稍后创建");
    let mut prepared = std::fs::create_dir_all(&sub).and_then(|_| std::fs::create_dir_all(&empty)).and_then(|_| std::fs::create_dir_all(&deep)).and_then(|_| std::fs::write(sub.join("子文件.txt"), "子目录内容")).and_then(|_| std::fs::write(deep.join("深层文件.txt"), "深层内容"));
    for index in 1..=20
    {
        prepared = prepared.and_then(|_| std::fs::write(root.join(format!("素材 {index:02}.txt")), "fixture"));
    }
    if let Err(error) = prepared
    {
        check("准备临时目录", false, format!("{error}"));
        return PortalReport { pid: std::process::id(), cases, exit_code: 1 };
    }
    // 同一路径的两个实例：动作必须只落到被点的那个实例（旧界面：相同路径仍是不同身份）。
    let instances = [instance("portal-root", root), instance("portal-twin", root), instance("portal-missing", &missing)];
    let mut sessions = PortalSessions::read(&instances, true);
    let content = content_box(crate::native_ui::render::draw::Rect::new(0.0, 0.0, 480.0, 360.0), 28.0);
    // 初始：根目录、可读、条目按目录优先排序且超过一屏。
    let initial = view_of(&sessions, "portal-root");
    check("初始读取就绪", initial.state == PortalState::Ready && initial.breadcrumb.len() == 1, format!("状态={:?}，面包屑={:?}", initial.state, initial.breadcrumb.iter().map(|node| &node.label).collect::<Vec<_>>()));
    check("目录优先排序", initial.items.first().is_some_and(|item| item.is_dir), format!("首条={:?}", initial.items.first().map(|item| &item.name)));
    let first_layout = layout(&initial, content, 0.0, 13.0);
    check("条目超过一屏", first_layout.scroll_max > 0.0, format!("可滚动范围={}", first_layout.scroll_max));
    // 根目录没有折叠：不画省略号，也不给「隐藏层级」目标（短路径不能凭空多出动作）。
    check("根目录没有隐藏层级", first_layout.folded.is_none() && first_layout.folded_targets(&initial.breadcrumb).is_none(), format!("折叠={:?}", first_layout.folded));
    // 滚动：向下 87、越界钳位、向上回零。
    sessions.set_scroll("portal-root", 87.0);
    let scrolled = layout(&view_of(&sessions, "portal-root"), content, sessions.scroll("portal-root"), 13.0);
    check("滚轮向下", scrolled.scroll == 87.0 && scrolled.rows[0].rect.y < first_layout.rows[0].rect.y, format!("偏移={}，首行 y={}", scrolled.scroll, scrolled.rows[0].rect.y));
    sessions.set_scroll("portal-root", 99_999.0);
    let clamped = layout(&view_of(&sessions, "portal-root"), content, sessions.scroll("portal-root"), 13.0);
    check("滚动上界钳位", clamped.scroll == clamped.scroll_max, format!("偏移={}，上界={}", clamped.scroll, clamped.scroll_max));
    sessions.set_scroll("portal-root", 0.0);
    // 导航：进入子目录 → 上一级 → 根目录。
    sessions.set_scroll("portal-root", 87.0);
    let sub_index = initial.items.iter().position(|item| item.name == "子目录").expect("子目录在条目里");
    sessions.enter("portal-root", sub_index);
    let inside = view_of(&sessions, "portal-root");
    check("双击进入子目录", inside.current.ends_with("子目录") && inside.breadcrumb.len() == 2, format!("当前={}，面包屑={}", inside.current, inside.breadcrumb.len()));
    check("导航重置滚动", sessions.scroll("portal-root") == 0.0, format!("偏移={}", sessions.scroll("portal-root")));
    let inside_layout = layout(&inside, content, 0.0, 13.0);
    check("两段路径没有隐藏层级", inside_layout.folded.is_none() && inside_layout.folded_targets(&inside.breadcrumb).is_none(), format!("折叠={:?}", inside_layout.folded));
    let back_hit = crate::native_ui::render::portal_tile::hit(&inside_layout, &inside, (inside_layout.back.x + 1.0, inside_layout.back.y + 1.0));
    check("上一级命中", back_hit == Some(crate::native_ui::render::portal_tile::PortalHit::Back), format!("命中={back_hit:?}"));
    sessions.to_parent("portal-root");
    check("上一级返回根目录", view_of(&sessions, "portal-root").current == view_of(&sessions, "portal-root").root, format!("当前={}", view_of(&sessions, "portal-root").current));
    sessions.enter("portal-root", sub_index);
    sessions.to_root("portal-root");
    check("根目录按钮", view_of(&sessions, "portal-root").breadcrumb.len() == 1, format!("面包屑={}", view_of(&sessions, "portal-root").breadcrumb.len()));
    // 折叠面包屑：根/深/一/二 四段 → 首 / … / 末两段；祖先段可导航。
    let deep_index = view_of(&sessions, "portal-root").items.iter().position(|item| item.name == "深").expect("深在条目里");
    sessions.enter("portal-root", deep_index);
    let one = view_of(&sessions, "portal-root").items.iter().position(|item| item.name == "一").expect("一在条目里");
    sessions.enter("portal-root", one);
    let two = view_of(&sessions, "portal-root").items.iter().position(|item| item.name == "二").expect("二在条目里");
    sessions.enter("portal-root", two);
    let folded = view_of(&sessions, "portal-root");
    let folded_layout = layout(&folded, content, 0.0, 13.0);
    let labels: Vec<&str> = folded_layout.crumbs.iter().map(|node| node.label.as_str()).collect();
    check("折叠面包屑", labels.len() == 4 && labels[1] == "…" && labels[0] == root_label(&folded.root) && labels[2] == "一" && labels[3] == "二", format!("节点={labels:?}"));
    let ancestor = folded_layout.crumbs.get(2).and_then(|node| node.button);
    check("面包屑祖先可点", ancestor.is_some(), "第二段应保留按钮".to_string());
    if let Some(button) = ancestor
    {
        let hit = crate::native_ui::render::portal_tile::hit(&folded_layout, &folded, (button.x + 1.0, button.y + 1.0));
        check("面包屑命中祖先", hit == Some(crate::native_ui::render::portal_tile::PortalHit::Crumb(2)), format!("命中={hit:?}"));
        sessions.to_path("portal-root", &folded.breadcrumb[2].path);
        check("面包屑跳转", view_of(&sessions, "portal-root").current.ends_with("一"), format!("当前={}", view_of(&sessions, "portal-root").current));
    }
    // 省略号：画出来的按钮可命中，菜单目标只列被折叠的祖先层级；选择按该实例自己的导航动作切换。
    let folded_node = folded_layout.crumbs.iter().find(|node| node.index.is_none()).and_then(|node| node.button);
    check("折叠省略号是按钮", folded_node.is_some(), format!("按钮={folded_node:?}"));
    let targets = folded_layout.folded_targets(&folded.breadcrumb).unwrap_or_default();
    let labels: Vec<&str> = targets.iter().map(|(label, _)| label.as_str()).collect();
    check("省略号只列隐藏层级", labels == ["深"], format!("目标={targets:?}"));
    if let Some(button) = folded_node
    {
        let hit = crate::native_ui::render::portal_tile::hit(&folded_layout, &folded, (button.x + 1.0, button.y + 1.0));
        check("省略号命中", hit == Some(crate::native_ui::render::portal_tile::PortalHit::Folded), format!("命中={hit:?}"));
    }
    // 另一实例（同一绑定路径）在导航前后保持原目录，动作不会广播到同路径的另一个实例。
    let twin_before = view_of(&sessions, "portal-twin").current.clone();
    if let Some((_, path)) = targets.first()
    {
        sessions.to_path("portal-root", path);
    }
    let chosen = view_of(&sessions, "portal-root");
    check("省略号选择按本实例导航", chosen.current.ends_with("深") && chosen.breadcrumb.len() == 2, format!("当前={}", chosen.current));
    let twin_after = view_of(&sessions, "portal-twin");
    check("另一实例不受影响", twin_after.current == twin_before && twin_after.breadcrumb.len() == 1, format!("另一实例当前={}", twin_after.current));
    let chosen_layout = layout(&chosen, content, 0.0, 13.0);
    check("跳转后短路径无隐藏层级", chosen_layout.folded.is_none() && chosen_layout.folded_targets(&chosen.breadcrumb).is_none(), format!("折叠={:?}", chosen_layout.folded));
    // 空目录：空态与加载 / 错误三态可区分。
    sessions.to_root("portal-root");
    let empty_index = view_of(&sessions, "portal-root").items.iter().position(|item| item.name == "空目录").expect("空目录在条目里");
    sessions.enter("portal-root", empty_index);
    let empty_view = view_of(&sessions, "portal-root");
    check("空目录态", empty_view.state == PortalState::Empty && empty_view.items.is_empty(), format!("状态={:?}", empty_view.state));
    let empty_layout = layout(&empty_view, content, 0.0, 13.0);
    check("空目录布局", empty_layout.state.is_some() && empty_layout.retry.is_none() && empty_layout.items.is_some_and(|items| items.height == 0.0), format!("状态={:?}，重试={:?}", empty_layout.state, empty_layout.retry));
    let loading = PortalView { state: PortalState::Loading, ..empty_view.clone() };
    let loading_layout = layout(&loading, content, 0.0, 13.0);
    check("加载态可区分", loading_layout.state.is_some() && loading_layout.items.is_none() && loading_layout.retry.is_none(), format!("状态={:?}", loading_layout.state));
    // 错误态：不可访问目录 → 错误正文与重试；创建目录后重试恢复为空目录。
    let missing_view = view_of(&sessions, "portal-missing");
    check("不可访问进入错误态", missing_view.state == PortalState::Error && missing_view.error.is_some(), format!("状态={:?}，错误={:?}", missing_view.state, missing_view.error));
    let error_layout = layout(&missing_view, content, 0.0, 13.0);
    check("错误态有重试", error_layout.retry.is_some(), format!("重试={:?}", error_layout.retry));
    let _ = std::fs::create_dir_all(&missing);
    sessions.retry("portal-missing");
    check("重试恢复", view_of(&sessions, "portal-missing").state == PortalState::Empty, format!("状态={:?}", view_of(&sessions, "portal-missing").state));
    // 状态文案互不相同。
    let labels = [PortalState::Loading.label(), PortalState::Empty.label()];
    check("状态文案可区分", labels[0] != labels[1] && !labels[0].is_empty() && !labels[1].is_empty(), format!("{labels:?}"));
    let exit_code = if cases.iter().all(|case| case.passed) { 0 } else { 1 };
    PortalReport { pid: std::process::id(), cases, exit_code }
}

/// 自检用的门户实例（几何只用于布局，不建窗）。
fn instance(id: &str, root: &Path) -> FolderPortalInstance { FolderPortalInstance { id: id.to_string(), root_path: root.to_string_lossy().into_owned(), monitor_id: "portal-selftest".to_string(), bounds: crate::contracts::WorkspaceRect { left: 0.0, top: 0.0, width: 260.0, height: 300.0 }, z_index: 0, appearance: crate::contracts::TileAppearance::default() } }

/// 临时根目录：进程与时间戳唯一，结束后整体删除。
fn temp_root() -> std::io::Result<PathBuf>
{
    let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |duration| duration.as_nanos());
    let root = std::env::temp_dir().join(format!("p{}{}", std::process::id(), nanos % 100_000));
    std::fs::create_dir_all(&root)?;
    Ok(root)
}

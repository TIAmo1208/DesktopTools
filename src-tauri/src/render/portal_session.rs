//! 文件夹门户的目录会话：每个门户实例的当前目录、条目快照、滚动与选中。
//!
//! 只做数据与状态迁移，不绘制；绘制读 [`PortalView`] 的只读快照（见 [`super::portal_tile`]）。
//! 目录读取复用命令层的 [`crate::commands::folder_portal::read_snapshot`]，保证
//! 「绑定根目录约束、目录优先排序、不可访问时报错」三件语义与页面路径一致。
//!
//! 状态迁移约定：
//! - 导航（上一级 / 根目录 / 面包屑 / 进入子目录）会重置滚动与选中，并同步重读目录；
//! - 「重试」只重读当前目录，不清空当前路径；
//! - 外部目录变化由内容刷新（60 秒）触发一次重读，不做定时轮询。

use std::{
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
};

use super::portal_tile::{Breadcrumb, PortalItem, PortalState, PortalView, content_box, layout};
use crate::contracts::FolderPortalInstance;

/// 门户会话集合：按门户实例标识保存当前目录与交互状态。
#[derive(Default)]
pub(super) struct PortalSessions
{
    sessions: BTreeMap<String, Session>,
}

/// 一个门户实例的会话。
struct Session
{
    root: String,
    current: String,
    items: Vec<PortalItem>,
    state: PortalState,
    error: Option<String>,
    scroll: f32,
    selected: Option<usize>,
    hover: Option<usize>,
}

impl Session
{
    /// 从绑定根目录起步读取一次；失败时保留绑定路径并进入错误态。
    fn read(root: &str) -> Self
    {
        let mut session = Self { root: root.to_string(), current: root.to_string(), items: Vec::new(), state: PortalState::Loading, error: None, scroll: 0.0, selected: None, hover: None };
        session.reload();
        session
    }

    /// 重读当前目录；成功时用规范化路径覆盖根与当前路径。
    ///
    /// 滚动、选中与悬停**不在这里清空**：外部刷新与布局重载要保留用户的浏览位置；
    /// 导航与重试会显式重置。条目变化后越界的行索引在这里收束。
    fn reload(&mut self)
    {
        let snapshot = crate::commands::folder_portal::read_snapshot(&self.root, &self.current);
        self.items.clear();
        if snapshot.accessible
        {
            self.root = snapshot.root_path;
            self.current = snapshot.current_path;
            self.items = snapshot.items.into_iter().map(|item| PortalItem { name: item.name, is_dir: item.is_directory }).collect();
            self.state = if self.items.is_empty() { PortalState::Empty } else { PortalState::Ready };
            self.error = None;
        }
        else
        {
            self.state = PortalState::Error;
            self.error = Some(snapshot.error.unwrap_or_else(|| "无法访问绑定目录".to_string()));
        }
        if self.items.is_empty()
        {
            self.scroll = 0.0;
            self.selected = None;
            self.hover = None;
        }
        let count = self.items.len();
        self.selected = self.selected.filter(|index| *index < count);
        self.hover = self.hover.filter(|index| *index < count);
    }

    /// 切换当前目录：路径必须仍在绑定根目录内（读取侧还会再校验一次）；导航重置浏览位置。
    fn navigate(&mut self, path: PathBuf)
    {
        let root = Path::new(&self.root);
        if !path.starts_with(root)
        {
            return;
        }
        self.current = path.to_string_lossy().into_owned();
        self.scroll = 0.0;
        self.selected = None;
        self.hover = None;
        self.reload();
    }

    /// 只读视图：面包屑 + 条目 + 状态与交互。
    fn view(&self) -> PortalView { PortalView { root: self.root.clone(), current: self.current.clone(), breadcrumb: breadcrumb(&self.root, &self.current), items: self.items.clone(), state: self.state, error: self.error.clone(), selected: self.selected, hover: self.hover } }
}

impl PortalSessions
{
    /// 首次读取：只为启用的门户建会话。
    pub(super) fn read(portals: &[FolderPortalInstance], enabled: bool) -> Self
    {
        let mut sessions = Self::default();
        if !enabled
        {
            return sessions;
        }
        for portal in portals
        {
            sessions.sessions.insert(portal.id.clone(), Session::read(&portal.root_path));
        }
        sessions
    }

    /// 从上一份内容继承会话：绑定路径不变的实例保留当前目录与交互状态，再重读目录；
    /// 绑定路径变化或新出现的实例从绑定根目录开始。
    pub(super) fn adopt(&mut self, old: &mut Self)
    {
        for (id, session) in self.sessions.iter_mut()
        {
            let Some(previous) = old.sessions.get(id)
            else
            {
                continue;
            };
            if previous.root != session.root
            {
                continue;
            }
            session.current = previous.current.clone();
            session.scroll = previous.scroll;
            session.selected = previous.selected;
            session.hover = previous.hover;
            session.reload();
        }
    }

    /// 某个实例的只读视图。
    pub(super) fn view(&self, id: &str) -> Option<PortalView> { self.sessions.get(id).map(Session::view) }

    /// 滚动偏移。
    pub(super) fn scroll(&self, id: &str) -> f32 { self.sessions.get(id).map_or(0.0, |session| session.scroll) }

    /// 写入滚动偏移（上界由布局钳位，不在状态里猜可视高度）。
    pub(super) fn set_scroll(&mut self, id: &str, value: f32)
    {
        if let Some(session) = self.sessions.get_mut(id)
        {
            session.scroll = value.max(0.0);
        }
    }

    /// 记录选中行（`None` 清空）。
    pub(super) fn select(&mut self, id: &str, index: Option<usize>)
    {
        if let Some(session) = self.sessions.get_mut(id)
        {
            session.selected = index;
        }
    }

    /// 记录悬停行（`None` 清空）；只在变化时由调用方标脏。
    pub(super) fn hover(&mut self, id: &str, index: Option<usize>) -> bool
    {
        let Some(session) = self.sessions.get_mut(id)
        else
        {
            return false;
        };
        if session.hover == index
        {
            return false;
        }
        session.hover = index;
        true
    }

    /// 返回绑定根目录。
    pub(super) fn to_root(&mut self, id: &str)
    {
        if let Some(session) = self.sessions.get_mut(id)
        {
            let root = PathBuf::from(&session.root);
            session.navigate(root);
        }
    }

    /// 上一级；已在根目录时不动作。
    pub(super) fn to_parent(&mut self, id: &str)
    {
        let Some(session) = self.sessions.get_mut(id)
        else
        {
            return;
        };
        let root = Path::new(&session.root);
        let current = Path::new(&session.current);
        let Some(parent) = current.parent()
        else
        {
            return;
        };
        if current == root || !parent.starts_with(root)
        {
            return;
        }
        let parent = parent.to_path_buf();
        session.navigate(parent);
    }

    /// 跳转到面包屑某一段。
    pub(super) fn to_path(&mut self, id: &str, path: &str)
    {
        if let Some(session) = self.sessions.get_mut(id)
        {
            session.navigate(PathBuf::from(path));
        }
    }

    /// 双击目录：进入子目录；文件与不存在项不动作。
    pub(super) fn enter(&mut self, id: &str, index: usize)
    {
        let Some(session) = self.sessions.get_mut(id)
        else
        {
            return;
        };
        let Some(item) = session.items.get(index)
        else
        {
            return;
        };
        if !item.is_dir
        {
            return;
        }
        let path = Path::new(&session.current).join(&item.name);
        session.navigate(path);
    }

    /// 错误态重试：重读当前目录并回到列表顶部。
    pub(super) fn retry(&mut self, id: &str)
    {
        if let Some(session) = self.sessions.get_mut(id)
        {
            session.scroll = 0.0;
            session.selected = None;
            session.hover = None;
            session.reload();
        }
    }

    /// 第 `index` 条目的绝对路径（双开文件用）。
    pub(super) fn item_path(&self, id: &str, index: usize) -> Option<PathBuf>
    {
        let session = self.sessions.get(id)?;
        let item = session.items.get(index)?;
        (!item.is_dir).then(|| Path::new(&session.current).join(&item.name))
    }

    /// 绑定根目录（打开文件时作为约束根传给命令层）。
    pub(super) fn root(&self, id: &str) -> Option<String> { self.sessions.get(id).map(|session| session.root.clone()) }
}

/// 根 → 当前的层级：根节点用绑定目录名，其余用相对层级。
fn breadcrumb(root: &str, current: &str) -> Vec<Breadcrumb>
{
    let root_path = Path::new(root);
    let mut nodes = vec![Breadcrumb { label: root_label(root), path: root.to_string() }];
    let Ok(relative) = Path::new(current).strip_prefix(root_path)
    else
    {
        return nodes;
    };
    let mut path = root_path.to_path_buf();
    for component in relative.components()
    {
        if let Component::Normal(name) = component
        {
            path.push(name);
            nodes.push(Breadcrumb { label: name.to_string_lossy().into_owned(), path: path.to_string_lossy().into_owned() });
        }
    }
    nodes
}

/// 绑定目录名：普通目录取末段，盘符根（`C:\`）去掉分隔符后显示 `C:`。
fn root_label(root: &str) -> String
{
    let path = Path::new(root);
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| {
        let trimmed = root.trim_end_matches(['\\', '/']);
        if trimmed.is_empty() { root.to_string() } else { trimmed.to_string() }
    })
}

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
    let instances = [instance("portal-root", root), instance("portal-missing", &missing)];
    let mut sessions = PortalSessions::read(&instances, true);
    let content = content_box(super::draw::Rect::new(0.0, 0.0, 480.0, 360.0), 28.0);
    // 初始：根目录、可读、条目按目录优先排序且超过一屏。
    let initial = view_of(&sessions, "portal-root");
    check("初始读取就绪", initial.state == PortalState::Ready && initial.breadcrumb.len() == 1, format!("状态={:?}，面包屑={:?}", initial.state, initial.breadcrumb.iter().map(|node| &node.label).collect::<Vec<_>>()));
    check("目录优先排序", initial.items.first().is_some_and(|item| item.is_dir), format!("首条={:?}", initial.items.first().map(|item| &item.name)));
    let first_layout = layout(&initial, content, 0.0, 13.0);
    check("条目超过一屏", first_layout.scroll_max > 0.0, format!("可滚动范围={}", first_layout.scroll_max));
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
    let back_hit = super::portal_tile::hit(&inside_layout, &inside, (inside_layout.back.x + 1.0, inside_layout.back.y + 1.0));
    check("上一级命中", back_hit == Some(super::portal_tile::PortalHit::Back), format!("命中={back_hit:?}"));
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
        let hit = super::portal_tile::hit(&folded_layout, &folded, (button.x + 1.0, button.y + 1.0));
        check("面包屑命中祖先", hit == Some(super::portal_tile::PortalHit::Crumb(2)), format!("命中={hit:?}"));
        sessions.to_path("portal-root", &folded.breadcrumb[2].path);
        check("面包屑跳转", view_of(&sessions, "portal-root").current.ends_with("一"), format!("当前={}", view_of(&sessions, "portal-root").current));
    }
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

#[cfg(test)]
mod tests
{
    use super::*;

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
}

//! 文件夹门户的目录会话：每个门户实例的当前目录、条目快照、滚动与选中。
//!
//! 只做数据与状态迁移，不绘制；绘制读 [`PortalView`] 的只读快照（见 [`super::portal_tile`]）。
//! 目录读取复用命令层的 [`crate::backend::commands::folder_portal::read_snapshot`]，保证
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

#[path = "diagnostics.rs"]
mod diagnostics;
pub use diagnostics::{run_portal, PortalCase, PortalReport};
#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;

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
        let snapshot = crate::backend::commands::folder_portal::read_snapshot(&self.root, &self.current);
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

    /// 几何导出用的自包含会话：不读盘，状态与条目都由调用方给出。
    pub(super) fn fixture(id: &str, root: &str, items: Vec<PortalItem>, state: PortalState, error: Option<String>) -> Self
    {
        let mut sessions = Self::default();
        sessions.sessions.insert(id.to_string(), Session { root: root.to_string(), current: root.to_string(), items, state, error, scroll: 0.0, selected: None, hover: None });
        sessions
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

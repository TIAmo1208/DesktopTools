//! 文件夹门户的目录会话：每个门户实例的当前目录、条目快照、滚动与选中。
//!
//! 只做数据与状态迁移，不绘制；绘制读 [`PortalView`] 的只读快照（见 [`super::portal_tile`]）。
//! 目录读取复用命令层的 [`crate::backend::commands::folder_portal::read_snapshot`]，保证
//! 「绑定根目录约束、目录优先排序、不可访问时报错」三件语义与页面路径一致。
//!
//! 状态迁移约定：
//! - 导航重置滚动与选中；常驻输入只置加载并通知后台，独立诊断可同步读取。
//! - 「重试」只重读当前目录，不清空当前路径；
//! - 外部目录变化由内容刷新（60 秒）触发一次重读，不做定时轮询。

use std::{
    collections::BTreeMap,
    path::{Component, Path, PathBuf},
};

use super::portal_tile::{Breadcrumb, PortalIconFact, PortalItem, PortalState, PortalView, content_box, layout};
use crate::contracts::FolderPortalInstance;

/// 纯文本规范化门户路径用于后台刷新与泵线程比较（不访问文件系统）；去掉 extended-length 前缀、统一分隔符与大小写。
fn normalized_portal_path_text(path: &str) -> String
{
    let value = if let Some(unc) = path.strip_prefix(r"\\?\UNC\") { format!(r"\\{unc}") } else if let Some(rest) = path.strip_prefix(r"\\?\") { rest.to_string() } else { path.to_string() };
    value.replace('/', "\\").trim_end_matches('\\').to_lowercase()
}

/// 两条门户路径文本是否指向同一位置（仅字符串比较；真正的绑定核对仍在读取/提交后台线程做）。
pub(super) fn same_portal_path_text(left: &str, right: &str) -> bool { normalized_portal_path_text(left) == normalized_portal_path_text(right) }

/// 纯文本判断 `path` 是否位于 `root` 之下（含根自身）。
pub(super) fn portal_path_within_text(root: &str, path: &str) -> bool
{
    let root = normalized_portal_path_text(root);
    let path = normalized_portal_path_text(path);
    path == root || path.strip_prefix(&root).is_some_and(|rest| rest.starts_with('\\'))
}

/// 后台读取时核对门户配置根与本地目标规范根仍属同一绑定：先比规范文本前缀，再按真实路径核对父目录（根已失联时也能对齐别名）。
fn binding_root_matches_target(configured: &str, target_root: &str) -> bool
{
    if same_portal_path_text(configured, target_root) || std::fs::canonicalize(configured).is_ok_and(|path| same_portal_path_text(&path.to_string_lossy(), target_root))
    {
        return true;
    }
    let path = std::path::Path::new(configured);
    match (path.parent(), path.file_name())
    {
        (Some(parent), Some(name)) => std::fs::canonicalize(parent).is_ok_and(|parent| same_portal_path_text(&parent.join(name).to_string_lossy(), target_root)),
        _ => false,
    }
}

#[path = "diagnostics.rs"]
mod diagnostics;
pub use diagnostics::run_portal;
#[cfg(test)]
#[path = "session_tests.rs"]
mod tests;

/// 门户会话集合：按门户实例标识保存当前目录与交互状态。
#[derive(Default)]
pub(super) struct PortalSessions
{
    sessions: BTreeMap<String, Session>,
    /// 已由 Shell 确认但尚未被权威目录重读核对的本地改名链：按门户保留多条历史，防止任意旧快照把旧名贴回界面。
    pending_renames: BTreeMap<String, Vec<PendingPortalRename>>,
    /// 本地确认改名的全局递增序号：后台刷新快照只能清理它读取前已存在的那段历史，不能清掉之后的新确认。
    pending_sequence: u64,
    on_read: Option<fn()>, // 常驻输入只排队，独立诊断同步读取。
}

/// 一条本地已确认、待目录事实核对的门户改名记录。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(super) struct PendingPortalRename
{
    directory: String,
    old_name: String,
    new_name: String,
    sequence: u64,
}

/// 一个门户实例的会话。
#[derive(Clone)]
struct Session
{
    /// 目录、选中、滚动与视图变动只失效本实例。
    generation: u64,
    root: String,
    current: String,
    items: Vec<PortalItem>,
    /// 与 `items` 同序的图标事实：绘制时按它取系统图标/预览，不另查盘。
    icon_facts: Vec<PortalIconFact>,
    state: PortalState,
    error: Option<String>,
    scroll: f32,
    selected: Option<usize>,
    hover: Option<usize>,
    view: super::portal_tile::PortalViewMode,
}

impl Session
{
    fn touch(&mut self) { self.generation = self.generation.wrapping_add(1); }

    /// 后台一次重读多个门户，只有目录事实变化的实例才换缓存键。
    fn preserve_interaction(&mut self, current: &Session)
    {
        self.scroll = current.scroll;
        self.selected = current.selected;
        self.hover = current.hover;
        self.view = current.view;
        self.generation = current.generation;
        if self.root != current.root || self.current != current.current || self.state != current.state
            || self.error != current.error || self.items != current.items || self.icon_facts != current.icon_facts
        {
            self.touch();
        }
    }

    /// 从绑定根目录起步读取一次；失败时保留绑定路径并进入错误态。
    fn read(root: &str) -> Self { Self::read_at(root, root) }

    /// 从指定根/当前目录起步读取一次（调用方已在后台核对仍属同一绑定）；失败时保留规范根与目标目录，供错误态重试当前目录。
    fn read_at(root: &str, current: &str) -> Self
    {
        let mut session = Self { generation: 1, root: root.to_string(), current: current.to_string(), items: Vec::new(), icon_facts: Vec::new(), state: PortalState::Loading, error: None, scroll: 0.0, selected: None, hover: None, view: Default::default() };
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
        self.icon_facts.clear();
        if snapshot.accessible
        {
            self.root = snapshot.root_path;
            self.current = snapshot.current_path;
            // 图标事实与条目同序：绝对路径 + 修改时间，供列表/平铺共用的图标缓存使用。
            self.icon_facts = snapshot.items.iter().map(|item| PortalIconFact { path: std::path::Path::new(&self.current).join(&item.name).to_string_lossy().into_owned(), modified_unix: item.modified_unix }).collect();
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
    fn navigate(&mut self, path: PathBuf, notify:Option<fn()>)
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
        self.request_read(notify);
    }

    fn request_read(&mut self,notify:Option<fn()>) {
        self.touch();
        if let Some(notify)=notify {self.state=PortalState::Loading;self.error=None;self.items.clear();notify();} else {self.reload();}
    }

    /// 只读视图：面包屑 + 条目 + 状态与交互。
    fn view(&self) -> PortalView { PortalView { root: self.root.clone(), current: self.current.clone(), breadcrumb: breadcrumb(&self.root, &self.current), items: self.items.clone(), icon_facts: self.icon_facts.clone(), state: self.state, error: self.error.clone(), selected: self.selected, hover: self.hover, view: self.view } }
}

impl PortalSessions
{
    pub(super) fn defer_reads(&mut self,notify:fn())->&mut Self {self.on_read=Some(notify);self}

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

    /// 几何导出用的自包含会话：不读盘，状态与条目都由调用方给出。
    pub(super) fn fixture(id: &str, root: &str, items: Vec<PortalItem>, state: PortalState, error: Option<String>) -> Self
    {
        let icon_facts = items.iter().map(|item| PortalIconFact { path: std::path::Path::new(root).join(&item.name).to_string_lossy().into_owned(), modified_unix: None }).collect();
        let mut sessions = Self::default();
        sessions.sessions.insert(id.to_string(), Session { generation: 1, root: root.to_string(), current: root.to_string(), items, icon_facts, state, error, scroll: 0.0, selected: None, hover: None, view: Default::default() });
        sessions
    }

    /// 某个实例的只读视图。
    pub(super) fn view(&self, id: &str) -> Option<PortalView> { self.sessions.get(id).map(Session::view) }

    /// 实例悬停只影响自己的内容缓存。
    pub(super) fn hovered_row(&self, id: &str) -> Option<usize> { self.sessions.get(id)?.hover }

    /// 滚动偏移。
    pub(super) fn scroll(&self, id: &str) -> f32 { self.sessions.get(id).map_or(0.0, |session| session.scroll) }

    /// 写入滚动偏移（上界由布局钳位，不在状态里猜可视高度）。
    pub(super) fn set_scroll(&mut self, id: &str, value: f32)
    {
        let next = value.max(0.0);
        if let Some(session) = self.sessions.get_mut(id)
            && session.scroll != next
        {
            session.scroll = next;
            session.touch();
        }
    }

    /// Shell 已确认重命名成功：立即把当前会话的旧名称行改成新名称并重排，选中/悬停跟随该行；目录事实随后由重读核对。
    pub(super) fn rename_item(&mut self, id: &str, old_name: &str, new_name: &str) -> bool
    {
        let directory = {
            let Some(session) = self.sessions.get_mut(id)
            else
            {
                return false;
            };
            let Some(index) = session.items.iter().position(|item| item.name == old_name)
            else
            {
                return false; // 已离开原目录或条目已变化：不改本地行，交给目录重读显示真实结果。
            };
            // 记录选中/悬停指向的项目名称（改名行用新名称），重排后按项目找回新索引，不误指向别的行。
            let followed = |slot: Option<usize>| slot.and_then(|slot| session.items.get(slot).map(|item| if slot == index { new_name.to_string() } else { item.name.clone() }));
            let selected_name = followed(session.selected);
            let hover_name = followed(session.hover);
            session.items[index].name = new_name.to_string();
            if let Some(fact) = session.icon_facts.get_mut(index)
            {
                fact.path = std::path::Path::new(&session.current).join(new_name).to_string_lossy().into_owned();
            }
            // 与目录读取侧保持同一排序：目录优先、名称不区分大小写升序；图标事实同步换位。
            let mut paired: Vec<(PortalItem, PortalIconFact)> = session.items.drain(..).zip(session.icon_facts.drain(..)).collect();
            paired.sort_by_cached_key(|(item, _)| (!item.is_dir, item.name.to_lowercase(), item.name.clone()));
            session.items = paired.iter().map(|(item, _)| item.clone()).collect();
            session.icon_facts = paired.into_iter().map(|(_, fact)| fact).collect();
            session.selected = selected_name.and_then(|name| session.items.iter().position(|item| item.name == name));
            session.hover = hover_name.and_then(|name| session.items.iter().position(|item| item.name == name));
            session.touch();
            session.current.clone()
        };
        // 追加而非覆盖：连续改名 a→b→c 时保留整条历史，迟到的 a 旧快照也不能越过更新的 c。
        self.pending_sequence = self.pending_sequence.wrapping_add(1);
        self.pending_renames.entry(id.to_string()).or_default().push(PendingPortalRename {
            directory,
            old_name: old_name.to_string(),
            new_name: new_name.to_string(),
            sequence: self.pending_sequence,
        });
        true
    }

    /// 后台刷新线程读取目录时带走的内存快照：每个门户+目录只取最后一条确认名及其序号（无文件系统访问）。
    pub(super) fn pending_rename_watches(&self) -> Vec<(String, String, String, u64)>
    {
        let mut groups: BTreeMap<(String, String), (String, u64)> = BTreeMap::new();
        for (portal_id, entries) in &self.pending_renames
        {
            for entry in entries
            {
                groups.insert((portal_id.clone(), entry.directory.clone()), (entry.new_name.clone(), entry.sequence));
            }
        }
        groups.into_iter().map(|((portal_id, directory), (new_name, sequence))| (portal_id, directory, new_name, sequence)).collect()
    }

    /// 泵线程只消费后台裁决：目录事实已追上确认链（看到最终名或磁盘已无最终名）时清理对应且已被该快照观察到的历史，保留更新的确认。
    pub(super) fn resolve_authoritative_renames(&mut self, resolved: &[(String, String, u64)])
    {
        for (portal_id, directory, through_sequence) in resolved
        {
            let Some(entries) = self.pending_renames.get_mut(portal_id)
            else
            {
                continue;
            };
            entries.retain(|entry| entry.directory != *directory || entry.sequence > *through_sequence);
            if entries.is_empty()
            {
                self.pending_renames.remove(portal_id);
            }
        }
    }

    /// 导航快照：后台读目录时按“目标门户当前目录”读取，而不是一律回根。
    pub(super) fn navigation_targets(&self) -> Vec<(String, String, String)> { self.sessions.iter().map(|(id, session)| (id.clone(), session.root.clone(), session.current.clone())).collect() }

    /// 按给定导航目标读取：根与当前目录都属于该实例时读当前目录，否则回到绑定根。
    pub(super) fn read_targets(portals: &[FolderPortalInstance], enabled: bool, targets: &[(String, String, String)]) -> Self
    {
        let mut sessions = Self::default();
        if !enabled
        {
            return sessions; // 关闭门户功能时不读取任何目录。
        }
        for portal in portals
        {
            let target = targets.iter().find(|(id, _, _)| *id == portal.id);
            // 绑定根核对在后台刷新线程进行：根仍可规范化时按真实路径比较；已失联时退化为纯文本/父目录核对（不阻塞泵线程）。
            let same_binding = target.is_some_and(|(_, root, _)| binding_root_matches_target(&portal.root_path, root));
            let session = match target
            {
                // 仍绑定同一根：直接以目标当前目录读取一次；即使失败也保留规范根/目标目录供 Error 态显示重试，不退回原始绑定根。
                Some((_, root, current)) if same_binding && portal_path_within_text(root, current) => Session::read_at(root, current),
                // 换绑了：用新根重新读，不沿用旧根下的深目录。
                _ => Session::read(&portal.root_path),
            };
            sessions.sessions.insert(portal.id.clone(), session);
        }
        sessions
    }

    /// 采纳后台重读结果：读取期间实例根或当前目录变了（换绑/用户导航），保留较新的本地会话；
    /// 否则用新读到的目录内容替换，并保留滚动、选中、悬停与列表/平铺视图。
    pub(super) fn adopt_refreshed(&mut self, mut fresh: Self)
    {
        let mut old = std::mem::take(&mut self.sessions);
        for (id, mut session) in std::mem::take(&mut fresh.sessions)
        {
            match old.remove(&id)
            {
                // 目录错误态是权威事实：同一绑定根（含读取失败回落到原始绑定根）的错误快照绝不能被 pending 或旧导航比较吞掉。
                Some(current) if session.state == PortalState::Error && same_portal_path_text(&current.root, &session.root) && (same_portal_path_text(&current.current, &session.current) || same_portal_path_text(&session.current, &session.root)) =>
                {
                    if !same_portal_path_text(&current.current, &session.current)
                    {
                        // 读取在原始绑定根失败、未对齐本地规范深目录：采纳错误态与空行，但保留本地导航路径，重试仍针对当前目录。
                        session.root = current.root.clone();
                        session.current = current.current.clone();
                    }
                    session.preserve_interaction(&current);
                    self.sessions.insert(id, session);
                }
                Some(current) if current.root != session.root || current.current != session.current =>
                {
                    // 本地导航/换绑更新：丢弃这次读到旧目录的结果。
                    self.sessions.insert(id, current);
                }
                Some(current) =>
                {
                    // 仅可访问的 Ready/Empty 快照参与 pending 保护（Error 已在上面权威采纳）；纯内存：链末确认名 c 未被此快照看到时保留本地投影。
                    let pending_final = self.pending_renames.get(&id).and_then(|entries| entries.iter().rev().find(|entry| entry.directory == current.current).map(|entry| entry.new_name.clone()));
                    let fresh_names: std::collections::BTreeSet<&str> = session.items.iter().map(|item| item.name.as_str()).collect();
                    let seen_final = pending_final.as_ref().is_some_and(|new_name| fresh_names.contains(new_name.as_str()));
                    if pending_final.is_some() && !seen_final
                    {
                        self.sessions.insert(id, current);
                        continue;
                    }
                    if seen_final && let Some(entries) = self.pending_renames.get_mut(&id)
                    {
                        // 新快照已经看到最终名：目录事实追上确认链，清除该目录历史后正常采纳 fresh。
                        entries.retain(|entry| entry.directory != current.current);
                        if entries.is_empty()
                        {
                            self.pending_renames.remove(&id);
                        }
                    }
                    session.preserve_interaction(&current);
                    self.sessions.insert(id, session);
                }
                None => { self.sessions.insert(id, session); }
            }
        }
        // 剩余旧会话对应已被移除的门户，不再回到界面。
        let active = self.sessions.keys().cloned().collect::<std::collections::BTreeSet<_>>();
        self.pending_renames.retain(|id, _| active.contains(id));
    }

    /// 实例交互与共享图标就绪分别参与内容指纹，避免两个来源同时推进时互相抵消。
    pub(super) fn generation(&self, id: &str) -> u64 { self.sessions.get(id).map_or(0, |session| session.generation) }

    /// 目录事件重读后保留会话内的呈现状态：滚动、选中、悬停与列表/平铺视图。
    #[cfg(test)]
    pub(super) fn take_session_state_from(&mut self, old: &Self)
    {
        for (id, session) in &mut self.sessions
        {
            if let Some(old) = old.sessions.get(id)
            {
                session.scroll = old.scroll;
                session.selected = old.selected;
                session.hover = old.hover;
                session.view = old.view;
                // 绑定根没变：保留当前深目录与它的行集合，工作区事件不会把门户打回根列表。
                if old.root == session.root
                {
                    session.current = old.current.clone();
                    session.items = old.items.clone();
                    session.state = old.state;
                    session.error = old.error.clone();
                }
            }
        }
    }

    /// 记录选中行（`None` 清空）。
    pub(super) fn select(&mut self, id: &str, index: Option<usize>)
    {
        if let Some(session) = self.sessions.get_mut(id)
            && session.selected != index
        {
            session.selected = index;
            session.touch();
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

    /// 列表 / 平铺互切：只改会话呈现，不动目录与选中；滚动回到顶部（两种布局行高不同）。
    pub(super) fn toggle_view(&mut self, id: &str)
    {
        if let Some(session) = self.sessions.get_mut(id)
        {
            session.touch();
            session.view = match session.view
            {
                super::portal_tile::PortalViewMode::List => super::portal_tile::PortalViewMode::Tile,
                super::portal_tile::PortalViewMode::Tile => super::portal_tile::PortalViewMode::List,
            };
            session.scroll = 0.0;
        }
    }

    /// 返回绑定根目录。
    pub(super) fn to_root(&mut self, id: &str)
    {
        if let Some(session) = self.sessions.get_mut(id)
        {
            let root = PathBuf::from(&session.root);
            session.navigate(root,self.on_read);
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
        session.navigate(parent,self.on_read);
    }

    /// 跳转到面包屑某一段。
    pub(super) fn to_path(&mut self, id: &str, path: &str)
    {
        if let Some(session) = self.sessions.get_mut(id)
        {
            session.navigate(PathBuf::from(path),self.on_read);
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
        session.navigate(path,self.on_read);
    }

    /// 错误态重试：重读当前目录并回到列表顶部。
    pub(super) fn retry(&mut self, id: &str)
    {
        if let Some(session) = self.sessions.get_mut(id)
        {
            session.scroll = 0.0;
            session.selected = None;
            session.hover = None;
            session.request_read(self.on_read);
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

    /// 当前目录：投放目标目录的唯一来源（快照只存绑定根目录，不存会话子目录）。
    pub(super) fn current(&self, id: &str) -> Option<String> { self.sessions.get(id).map(|session| session.current.clone()) }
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

/// 工作区事件重读门户时：绑定根不变就保留当前深目录与行集合；换绑根则用新根重读。
#[cfg(test)]
mod scoped_portal_tests
{
    use super::*;

    #[test]
fn scoped_portal_refresh_keeps_deep_directory_until_root_changes()
{
    let root = std::env::temp_dir().join(format!("desktop-portal-scoped-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    let deep = root.join("a").join("b");
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("inside.md"), "x").unwrap();
    let portals = [serde_json::from_value(serde_json::json!({ "id": "p1", "rootPath": root.to_string_lossy(), "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 260, "height": 300 }, "zIndex": 0, "appearance": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": false, "autoExpand": true } })).unwrap()];
    let mut old = PortalSessions::read(&portals, true);
    old.to_path("p1", &deep.canonicalize().unwrap().to_string_lossy());
    assert!(old.view("p1").unwrap().current.ends_with("b"));
    // 同一个根重读：保留深目录。
    let mut fresh = PortalSessions::read(&portals, true);
    fresh.take_session_state_from(&old);
    let view = fresh.view("p1").unwrap();
    assert!(view.current.ends_with("b"), "根没变时保留当前深目录：{}", view.current);
    assert!(view.items.iter().any(|item| item.name == "inside.md"), "深目录行集合不被根列表替代");
    // 换绑根：用新根重读，不沿用旧深目录。
    let other = std::env::temp_dir().join(format!("desktop-portal-scoped-other-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    std::fs::create_dir_all(&other).unwrap();
    let remapped = [serde_json::from_value(serde_json::json!({ "id": "p1", "rootPath": other.to_string_lossy(), "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 260, "height": 300 }, "zIndex": 0, "appearance": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": false, "autoExpand": true } })).unwrap()];
    let mut fresh = PortalSessions::read(&remapped, true);
    fresh.take_session_state_from(&old);
    assert_eq!(fresh.view("p1").unwrap().current, other.canonicalize().unwrap().to_string_lossy(), "换绑后回到新根");
    std::fs::remove_dir_all(root).ok();
    std::fs::remove_dir_all(other).ok();
}

    /// 目录内容事件：后台按目标门户“当前深目录”读取，合并后新文件出现在当前目录；
    /// 读取期间用户又导航过时保留较新的本地导航，不被旧结果覆盖。
    #[test]
    fn directory_event_refreshes_the_deep_directory_it_is_showing()
    {
        use crate::native_ui::render::content::{Content, RELOAD_PORTAL};
        let root = std::env::temp_dir().join(format!("desktop-portal-content-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        let deep = root.join("a").join("b");
        std::fs::create_dir_all(&deep).unwrap();
        std::fs::write(deep.join("inside.md"), "x").unwrap();
        let portal = serde_json::json!({ "id": "p1", "rootPath": root.to_string_lossy(), "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 260, "height": 300 }, "zIndex": 0, "appearance": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": false, "autoExpand": true } });
        let scene: crate::contracts::WorkspaceSnapshot = serde_json::from_value(serde_json::json!({ "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [], "components": [], "folderPortals": [portal] })).expect("门户场景");
        let preferences = crate::contracts::settings::ApplicationPreferences { folder_portal_enabled: true, ..Default::default() };
        let mut content = Content::read(&root, &scene, &preferences);
        // 正式输入不应等待文件系统，未采纳后台结果前只能看见 Loading。
        content.portals_mut().defer_reads(||{}).to_path("p1", &deep.canonicalize().unwrap().to_string_lossy());
        assert_eq!(content.portal_view("p1").unwrap().state,PortalState::Loading);
        // 真 Shell 复制与软件采纳分段计时；只操作本测试独占目录。
        use crate::backend::platform::windows as shell;
        let source=root.join("new.md");std::fs::write(&source,b"portal-fixture").unwrap();
        let started=std::time::Instant::now();
        shell::initialize_shell_apartment().unwrap();
        let owner=shell::ShellMenuOwner::create().unwrap();
        let transfer=shell::transfer_paths_to_directory(&owner,windows::Win32::System::Ole::DROPEFFECT_COPY,deep.to_str(),&[source.to_string_lossy().into_owned()]);
        drop(owner);shell::uninitialize_shell_apartment();
        let result=transfer.expect("Shell 复制入当前临时子目录");assert!(!result.aborted);assert_eq!(std::fs::read(deep.join("new.md")).unwrap(),b"portal-fixture");assert!(source.is_file());
        let shell_us=started.elapsed().as_micros();
        let targets = content.portal_navigation_targets();
        // 可控地让本次目录工作在途：同一输入线程必须能切视图，无需等磁盘或人工睡眠。
        let mut partial = std::thread::scope(|scope| {
            let (entered,waiting)=std::sync::mpsc::sync_channel(0);
            let (resume,released)=std::sync::mpsc::sync_channel(0);
            let (dir,workspace,prefs,paths)=(&root,&scene,&preferences,&targets);
            let worker=scope.spawn(move || { entered.send(()).unwrap();released.recv().unwrap(); Content::read_kinds_with_portals(dir,workspace,prefs,RELOAD_PORTAL,paths) });
            waiting.recv().unwrap();let old=content.portal_view("p1").unwrap().view;
            content.portals_mut().toggle_view("p1");assert_ne!(old,content.portal_view("p1").unwrap().view);
            assert!(content.portal_view("p1").unwrap().items.is_empty());
            resume.send(()).unwrap();worker.join().unwrap()
        });
        let listed_us=started.elapsed().as_micros();
        content.merge_kinds(&mut partial, RELOAD_PORTAL);
        let adopt_us=started.elapsed().as_micros();
        let view = content.portal_view("p1").expect("门户会话");
        let index=view.items.iter().position(|item|item.name=="new.md").unwrap();
        content.portals_mut().select("p1",Some(index));
        assert_eq!(content.portal_view("p1").unwrap().selected,Some(index));
        eprintln!("portal_fixture_us shell={shell_us} list={} adopt={} interactive_select={} (software selection, not DWM)",listed_us-shell_us,adopt_us-listed_us,started.elapsed().as_micros()-adopt_us);
        assert!(view.current.ends_with("b"), "仍停在深目录：{}", view.current);
        assert!(view.items.iter().any(|item| item.name == "new.md"), "深目录里的新文件要出现，而不是返回根列表：{:?}", view.items.iter().map(|item| item.name.clone()).collect::<Vec<_>>());
        assert!(!view.items.iter().any(|item| item.name == "a"), "不能被打回根列表");
        // 读取期间用户导航回根：采纳时保留较新的本地导航。
        let targets = content.portal_navigation_targets();
        let mut partial = Content::read_kinds_with_portals(&root, &scene, &preferences, RELOAD_PORTAL, &targets);
        content.portals_mut().to_root("p1");
        content.merge_kinds(&mut partial, RELOAD_PORTAL);
        let view = content.portal_view("p1").expect("门户会话");
        assert_eq!(std::path::Path::new(&view.current).canonicalize().unwrap(), root.canonicalize().unwrap(), "读取期间的新导航不被旧结果覆盖");
        std::fs::remove_dir_all(root).ok();
    }
}

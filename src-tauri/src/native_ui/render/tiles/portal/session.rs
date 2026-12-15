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
    on_read: Option<fn()>, // 常驻输入只排队，独立诊断同步读取。
    /// 会话内部代数：导航/滚动/选中/悬停/视图任何变化都自增，块缓存据此判断门户块是否重建。
    generation: u64,
}

/// 一个门户实例的会话。
#[derive(Clone)]
struct Session
{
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
    /// 从绑定根目录起步读取一次；失败时保留绑定路径并进入错误态。
    fn read(root: &str) -> Self
    {
        let mut session = Self { root: root.to_string(), current: root.to_string(), items: Vec::new(), icon_facts: Vec::new(), state: PortalState::Loading, error: None, scroll: 0.0, selected: None, hover: None, view: Default::default() };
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
        let icon_facts = items.iter().map(|item| PortalIconFact { path: std::path::Path::new(root).join(&item.name).to_string_lossy().into_owned(), modified_unix: None }).collect();
        let mut sessions = Self::default();
        sessions.sessions.insert(id.to_string(), Session { root: root.to_string(), current: root.to_string(), items, icon_facts, state, error, scroll: 0.0, selected: None, hover: None, view: Default::default() });
        sessions
    }

    /// 某个实例的只读视图。
    pub(super) fn view(&self, id: &str) -> Option<PortalView> { self.sessions.get(id).map(Session::view) }

    /// 滚动偏移。
    pub(super) fn scroll(&self, id: &str) -> f32 { self.sessions.get(id).map_or(0.0, |session| session.scroll) }

    /// 写入滚动偏移（上界由布局钳位，不在状态里猜可视高度）。
    pub(super) fn set_scroll(&mut self, id: &str, value: f32)
    {
        self.touch();
        if let Some(session) = self.sessions.get_mut(id)
        {
            session.scroll = value.max(0.0);
        }
    }

    /// 记录选中行（`None` 清空）。
    /// 门户块的内容指纹：目录、滚动、选中、悬停与视图变化才会重建该块。
    pub(super) fn fingerprint(&self, id: &str) -> u64
    {
        use std::hash::{Hash, Hasher};
        let Some(session) = self.sessions.get(id)
        else
        {
            return 0;
        };
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        session.root.hash(&mut hasher);
        session.current.hash(&mut hasher);
        for item in &session.items { (item.name.as_str(), item.is_dir).hash(&mut hasher); }
        for fact in &session.icon_facts { (fact.path.as_str(), fact.modified_unix).hash(&mut hasher); }
        session.scroll.to_bits().hash(&mut hasher);
        session.selected.hash(&mut hasher);
        session.hover.hash(&mut hasher);
        session.view.hash(&mut hasher);
        format!("{:?}", session.state).hash(&mut hasher);
        session.error.hash(&mut hasher);
        hasher.finish()
    }

    /// 导航快照：后台读目录时按“目标门户当前目录”读取，而不是一律回根。
    pub(super) fn navigation_targets(&self) -> Vec<(String, String, String)> { self.sessions.iter().map(|(id, session)| (id.clone(), session.root.clone(), session.current.clone())).collect() }

    /// 按给定导航目标读取：根与当前目录都属于该实例时读当前目录，否则回到绑定根。
    pub(super) fn read_targets(portals: &[FolderPortalInstance], enabled: bool, targets: &[(String, String, String)]) -> Self
    {
        let mut sessions = Self::read(portals, enabled);
        for (id, root, current) in targets
        {
            let Some(session) = sessions.sessions.get_mut(id)
            else
            {
                continue;
            };
            if session.root != *root
            {
                continue; // 换绑了：用新根重新读。
            }
            session.navigate(std::path::PathBuf::from(current),None);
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
                Some(current) if current.root != session.root || current.current != session.current =>
                {
                    // 本地导航/换绑更新：丢弃这次读到旧目录的结果。
                    self.sessions.insert(id, current);
                }
                Some(current) =>
                {
                    session.scroll = current.scroll;
                    session.selected = current.selected;
                    session.hover = current.hover;
                    session.view = current.view;
                    self.sessions.insert(id, session);
                }
                None => { self.sessions.insert(id, session); }
            }
        }
        // 剩余旧会话对应已被移除的门户，不再回到界面。
    }

    /// 会话内部代数（导航/滚动/选中/悬停/视图变化都会推进）。
    pub(super) fn generation(&self) -> u64 { self.generation ^ crate::native_ui::render::thumbs::icon_epoch() }

    /// 不含图标落定代次的会话代数：状态迁移单测用它核对精确增量，避免并行取图干扰。
    #[cfg(test)]
    pub(super) fn base_generation(&self) -> u64 { self.generation }

    /// 推进会话代数：内容块的缓存键据此变化。
    fn touch(&mut self) { self.generation = self.generation.wrapping_add(1); }

    /// 目录事件重读后保留会话内的呈现状态：滚动、选中、悬停与列表/平铺视图。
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

    pub(super) fn select(&mut self, id: &str, index: Option<usize>)
    {
        self.touch();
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
        self.touch();
        true
    }

    /// 列表 / 平铺互切：只改会话呈现，不动目录与选中；滚动回到顶部（两种布局行高不同）。
    pub(super) fn toggle_view(&mut self, id: &str)
    {
        self.touch();
        if let Some(session) = self.sessions.get_mut(id)
        {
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

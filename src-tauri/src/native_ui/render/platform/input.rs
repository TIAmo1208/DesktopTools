//! 命中测试与焦点：纯逻辑，不依赖任何 Win32 句柄。
//!
//! 与绘制共用同一套矩形语义（见 [`super::workspace_scene`]）：
//! - 命中范围是格子的**边框盒**（`.desktop-tile` 用 `box-sizing: border-box` + `padding: 1px`，
//!   1 DIP 边框画在盒子内侧），所以「盒子矩形本身」就是命中范围；
//! - 矩形包含判定左闭右开，与 DOM 命中一致：正好落在右边/下边的点属于相邻格子，不属于自己；
//! - 标题轨道高度与绘制同源：折叠或非 hover 标题取 `min(28, 高度)`，hover/none 标题且未折叠取 0；
//! - 未归类桌面项始终在所有格子下方；其余层级按持久 `z_index` 升序（后画的在上），同一 z 保持快照顺序；
//! - **焦点格子临时置顶**：`DesktopTileBase.css` 的 `[data-keyboard-focus="true"] { z-index: 17000 }`
//!   是临时层级、不写布局，命中与绘制都把它移到末尾；未归类桌面项获焦不参与置顶。
//!
//! 焦点只存在于内存：点击空白失焦、Tab/Shift+Tab 顺序移动、方向键按几何就近移动；
//! 本模块不写任何偏好或布局文件。

use windows::core::Result;

use super::{
    draw::{Color, DrawList, Rect},
    geometry::{DpiScale, PixelRect},
};

pub(in crate::native_ui::render) const FENCE_SCROLLBAR_ACTION: &str = "fence-scrollbar";

/// 覆盖式纵向滚动条：围栏与收集箱共用几何、抓取换算和滑块样式。
#[derive(Clone, Copy)]
pub(in crate::native_ui::render) struct VerticalScrollbar {
    pub track: Rect,
    pub thumb: Rect,
    pub max: f32,
}

impl VerticalScrollbar {
    pub const WIDTH: f32 = 4.;

    pub fn new(area: Rect, max: f32, scroll: f32) -> Option<Self> {
        if max <= 0. || area.height <= 0. || area.width <= 0. { return None; }
        let width = Self::WIDTH.min(area.width);
        let track = Rect::new(area.right() - width, area.y, width, area.height);
        let h = (area.height * area.height / (area.height + max).max(1.)).max(16.).min(area.height);
        let thumb = Rect::new(track.x, track.y + (track.height - h) * (scroll / max).clamp(0., 1.), width, h);
        Some(Self { track, thumb, max })
    }

    pub fn offset(self, y: f32, grab: f32) -> f32 {
        let travel = self.track.height - self.thumb.height;
        if travel <= 0. { 0. } else { ((y - self.track.y - grab) / travel).clamp(0., 1.) * self.max }
    }

    pub fn draw(self, list: &mut DrawList, color: Color, hovered: bool, pressed: bool) {
        let alpha = if pressed { 0.75 } else if hovered { 0.60 } else { 0.45 };
        list.push(super::draw::DrawCommand::FillRoundRect { rect: self.thumb, radius: 2., color: color.with_alpha(alpha) });
    }
}

/// 前端焦点态用的临时层级（`DesktopTileBase.css` 的 `z-index: 17000`）。
///
/// 原生不比较这个数值：`scene_blocks` 直接把焦点格子移到块列表末尾，绘制与命中同时生效，
/// 效果等价于临时置顶，且不改持久 `z_index`。
pub const FOCUS_Z: i32 = 17_000;

/// 标题轨道高度（DIP），与 `.desktop-tile` 的 `grid-template-rows` 默认值一致。
pub const HEADER: f32 = 28.0;

/// 命中目标的种类。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TargetKind
{
    Fence,
    Component,
    Portal,
    Item,
    /// 工作区背景：整块表面，最低优先级；点它等于点空白。
    Background,
}

impl TargetKind
{
    /// 日志用的短名。
    pub fn as_str(&self) -> &'static str
    {
        match self
        {
            Self::Fence => "fence",
            Self::Component => "component",
            Self::Portal => "component",
            Self::Item => "item",
            Self::Background => "workspace-background",
        }
    }
}

/// 格子（围栏/组件/门户/未归类项）内部被命中的区域。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum HitRegion
{
    /// 标题轨道（含折叠态标题）。
    Header,
    /// 内容区（标题轨道以下）。
    Content,
    /// 内容区里的一个成员（围栏成员或门户条目），带成员稳定身份。
    Member(String),
    /// 插件渲染树里声明的交互动作区（`action` 标识原样回传给插件）。
    Action(String),
    /// 工作区背景（点它等于点空白）。
    Background,
}

impl HitRegion
{
    /// 日志用的短名。
    pub fn as_str(&self) -> String
    {
        match self
        {
            Self::Header => "header".to_string(),
            Self::Content => "content".to_string(),
            Self::Member(id) => format!("member:{id}"),
            Self::Action(action) => format!("action:{action}"),
            Self::Background => "background".to_string(),
        }
    }
}

/// 一个可命中的格子。
#[derive(Clone, Debug)]
pub struct HitEntry
{
    pub id: String,
    pub kind: TargetKind,
    /// 边框盒矩形（工作区局部 DIP），与绘制使用同一个矩形。
    pub rect: Rect,
    /// 标题轨道高度；0 表示没有标题轨道（hover/none 标题且未折叠）。
    pub header: f32,
    /// 内容区里的成员矩形（工作区局部 DIP），按绘制顺序。
    pub members: Vec<(String, Rect)>,
    /// 只为部分可见成员保留原始绘制框；不能用于放大该成员的命中区。
    pub(super) clipped_member_frames: Vec<(String, Rect)>,
    /// 插件声明的动作区（动作标识, 工作区局部 DIP），与插件绘制来自同一次布局并按同一内容盒平移。
    pub actions: Vec<(String, Rect)>,
    pub z: i32,
    /// 同一层级内的命中优先级：与前端 `data-hit-priority` 一致
    /// （workspace-background 1 < fence 50 < portal = component 60 < desktop-item = 标题工具 70）。
    pub priority: i32,
    /// 可见区域：格子的命中范围要与它求交（前端把矩形夹到视口与围栏内容框）。
    pub clip: Rect,
}

impl HitEntry
{
    /// 直接给出全部命中所需字段；`clip` 是该格子可见区域（视口与内容框的交集）。
    pub fn new(id: impl Into<String>, kind: TargetKind, rect: Rect, header: f32, members: Vec<(String, Rect)>, priority: i32, z: i32, clip: Option<Rect>) -> Self
    {
        Self { id: id.into(), kind, rect, header, members, clipped_member_frames:Vec::new(), actions: Vec::new(), z, priority, clip: clip.unwrap_or(rect) }
    }

    /// 带上插件声明的动作区；矩形必须已经按内容盒平移并裁剪到可见部分。
    pub fn with_actions(mut self, actions: Vec<(String, Rect)>) -> Self
    {
        self.actions = actions;
        self
    }

    /// 命中范围 = 绘制矩形 ∩ 可见区域；完全不可见时返回 None（不会被点到）。
    pub fn visible(&self) -> Option<Rect>
    {
        let left = self.rect.x.max(self.clip.x);
        let top = self.rect.y.max(self.clip.y);
        let right = self.rect.right().min(self.clip.right());
        let bottom = self.rect.bottom().min(self.clip.bottom());
        if right > left && bottom > top { Some(Rect::new(left, top, right - left, bottom - top)) } else { None }
    }

    /// 焦点候选：背景不是格子，不能被聚焦。
    pub fn focusable(&self) -> bool
    {
        self.kind != TargetKind::Background
    }
}

/// 命中结果。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit
{
    pub id: String,
    pub kind: TargetKind,
    pub region: HitRegion,
    /// 在 [`HitScene::entries`] 里的位置（稳定排序后）。
    pub entry: usize,
}

/// 围栏插入槽：每个成员格向四周扩出半个列/行间隙，把图标之间与图标左右的死区一起并进来。
///
/// 槽位只由成员格几何推：格子本身已含滚动偏移与内边距，间隙取同一行（列）相邻两格的最小正间距。
/// 不读图标位图、也不依赖图标命中区，所以「指针在图标之间」同样有落点。
fn insertion_slots(members: &[(String, Rect)]) -> Vec<(String, Rect)>
{
    let gap_x = smallest_gap(members, true);
    let gap_y = smallest_gap(members, false);
    members.iter().map(|(id, rect)| (id.clone(), Rect::new(rect.x - gap_x / 2., rect.y - gap_y / 2., rect.width + gap_x, rect.height + gap_y))).collect()
}

/// 同一行（`horizontal`）或同一列相邻两格的最小正间距；没有可比的相邻格时为 0。
///
/// 取最小值而不是最大值：被内容框裁掉半截的行只会算出偏大的间距，最小值不会被裁切带偏。
fn smallest_gap(members: &[(String, Rect)], horizontal: bool) -> f32
{
    let mut gap = f32::INFINITY;
    for (index, (_, a)) in members.iter().enumerate()
    {
        for (_, b) in &members[index + 1..]
        {
            if horizontal
            {
                if (a.y - b.y).abs() >= 0.5 { continue; } // 不同行不比间距。
                let (left, right) = if a.x <= b.x { (a, b) } else { (b, a) };
                let spacing = right.x - left.right();
                if spacing > 0.01 { gap = gap.min(spacing); }
            }
            else
            {
                if (a.x - b.x).abs() >= 0.5 { continue; } // 不同列不比间距。
                let (top, bottom) = if a.y <= b.y { (a, b) } else { (b, a) };
                let spacing = bottom.y - top.bottom();
                if spacing > 0.01 { gap = gap.min(spacing); }
            }
        }
    }
    if gap.is_finite() { gap } else { 0. }
}

/// 一屏的命中场景。
pub struct HitScene
{
    entries: Vec<HitEntry>,
    order: Vec<usize>,
    focused: Option<usize>,
}

impl HitScene
{
    /// 按**调用方给的顺序**建立场景：这个顺序必须就是绘制顺序（低 → 高）。
    ///
    /// 本类型不再排序，避免出现「绘制按 z、命中按 (z, priority)」两套规则；
    /// 生产路径的顺序来自 `workspace_scene::scene_blocks`，焦点格子在那里已经移到末尾。
    pub fn new(entries: Vec<HitEntry>, focused: Option<&str>) -> Self
    {
        let mut scene = Self { entries, order: Vec::new(), focused: None };
        scene.order = (0..scene.entries.len()).collect();
        if let Some(id) = focused
        {
            scene.focused = scene.order.iter().copied().find(|index| scene.entries[*index].id == id);
        }
        scene
    }

    /// 稳定排序后的条目（`entries()` 的顺序就是绘制顺序）。
    pub fn entries(&self) -> Vec<&HitEntry>
    {
        self.order.iter().map(|index| &self.entries[*index]).collect()
    }

    /// 焦点格子 id。
    pub fn focused_id(&self) -> Option<&str>
    {
        self.focused.map(|index| self.entries[index].id.as_str())
    }

    /// 焦点候选：排除背景，按 (top, left, id) 的阅读顺序。
    pub fn focus_candidates(&self) -> Vec<&HitEntry>
    {
        let mut candidates: Vec<&HitEntry> = self.entries.iter().filter(|entry| entry.focusable()).collect();
        candidates.sort_by(|a, b| a.rect.y.total_cmp(&b.rect.y).then(a.rect.x.total_cmp(&b.rect.x)).then(a.id.cmp(&b.id)));
        candidates
    }

    /// Tab 顺序：只在焦点候选之间，按 (top, left) 的阅读顺序。
    pub fn reading_order(&self) -> Vec<String>
    {
        let mut indexes: Vec<usize> = (0..self.entries.len()).filter(|index| self.entries[*index].focusable()).collect();
        indexes.sort_by(|a, b| {
            let (a, b) = (&self.entries[*a], &self.entries[*b]);
            a.rect.y.total_cmp(&b.rect.y).then(a.rect.x.total_cmp(&b.rect.x)).then(a.id.cmp(&b.id))
        });
        indexes.into_iter().map(|index| self.entries[index].id.clone()).collect()
    }

    /// 命中：从最上层往下找第一个包含该点的条目（DIP 坐标）。
    /// 转成原生投放与协调层使用的语义区域：几何取自同一份命中图（单一几何来源），
    /// 类型名与页面契约一致（`fence` / `component` / `desktop-item` / `workspace-background`），
    /// 另外给围栏追加 `fence-slot`（插入槽，`priority = -1`）：它不参与命中挑选，只供插入落点判定，
    /// 页面不读这种区域。
    pub fn regions(&self) -> Vec<crate::contracts::HitRegion>
    {
        let mut regions = Vec::new();
        for (rank, entry) in self.order.iter().map(|i| &self.entries[*i]).enumerate()
        {
            let Some(clip) = entry.visible() else { continue };
            // 投放端取最大 priority；用真实绘制层序，不让后面的高类型优先级项目穿透。
            let priority = rank as i32;
            let kind = match entry.kind
            {
                TargetKind::Fence => "fence",
                TargetKind::Component | TargetKind::Portal => "component",
                TargetKind::Item => "desktop-item",
                TargetKind::Background => "workspace-background",
            };
            regions.push(crate::contracts::HitRegion { id: entry.id.clone(), kind: kind.to_string(), left: clip.x.into(), top: clip.y.into(), width: clip.width.into(), height: clip.height.into(), priority, target_path: None });
            // 成员按项目身份单独发布，投放落点判定需要成员级区域。
            let top = clip.y.max(entry.rect.y + entry.header);
            let content = Rect::new(clip.x, top, clip.width, (clip.bottom() - top).max(0.));
            for (member, rect) in entry.members.iter().rev()
            {
                let Some(rect) = super::workspace_scene::intersect(*rect, content) else { continue };
                regions.push(crate::contracts::HitRegion { id: member.clone(), kind: "desktop-item".to_string(), left: rect.x.into(), top: rect.y.into(), width: rect.width.into(), height: rect.height.into(), priority, target_path: None });
            }
            // 围栏插入槽：投放端（`drop_bridge`）只认这一种区域，槽位之间不留死区。
            // priority 固定 -1：它不参与「取最大 priority」的命中挑选，只在插入判定里被点名。
            if entry.kind == TargetKind::Fence
            {
                let visible: Vec<(String, Rect)> = entry.members.iter().filter_map(|(member, rect)| super::workspace_scene::intersect(*rect, content).map(|rect| (member.clone(), rect))).collect();
                for (member, slot) in insertion_slots(&visible)
                {
                    let Some(slot) = super::workspace_scene::intersect(slot, content) else { continue };
                    regions.push(crate::contracts::HitRegion { id: member, kind: "fence-slot".to_string(), left: slot.x.into(), top: slot.y.into(), width: slot.width.into(), height: slot.height.into(), priority: -1, target_path: None });
                }
            }
        }
        regions
    }

    pub fn hit(&self, x: f32, y: f32) -> Option<Hit>
    {
        for index in self.order.iter().rev()
        {
            let entry = &self.entries[*index];
            // 命中范围必须裁到可见区域：被内容框或视口裁掉的片段不能中。
            let Some(visible) = entry.visible() else { continue };
            if visible.contains(x, y)
            {
                let region = region_at(entry, x, y);
                return Some(Hit { id: entry.id.clone(), kind: entry.kind, region, entry: *index });
            }
        }
        None
    }

    /// 物理像素坐标 → DIP 后命中；`origin` 是该显示器工作区左上角的物理像素。
    pub fn hit_physical(&self, physical_x: i32, physical_y: i32, origin: PixelRect, dpi: DpiScale) -> Option<Hit>
    {
        let (x, y) = dpi.px_point_to_dip(physical_x - origin.left, physical_y - origin.top);
        self.hit(x, y)
    }

    /// 取某个条目的矩形（焦点边框重画用）。
    pub fn rect_of(&self, id: &str) -> Option<Rect>
    {
        self.entries.iter().find(|entry| entry.id == id).map(|entry| entry.rect)
    }
}

/// 在条目内部继续判定区域：先标题轨道，再成员矩形，最后内容区。
fn region_at(entry: &HitEntry, x: f32, y: f32) -> HitRegion
{
    if entry.kind == TargetKind::Background
    {
        return HitRegion::Background;
    }
    if entry.kind == TargetKind::Fence && entry.actions.iter().any(|(key, rect)| key == FENCE_SCROLLBAR_ACTION && rect.contains(x, y)) {
        return HitRegion::Action(FENCE_SCROLLBAR_ACTION.into());
    }
    if entry.header > 0.0 && y < entry.rect.y + entry.header
    {
        return HitRegion::Header;
    }
    // 成员只按「实际绘制矩形 ∩ 内容框 ∩ 视口」判定：上缘半露可命中，被裁掉的部分不能命中。
    let content_top = entry.rect.y + entry.header;
    if y >= content_top
    {
        for (id, rect) in &entry.members
        {
            if rect.contains(x, y)
            {
                return HitRegion::Member(id.clone());
            }
        }
        // 插件动作区在内容里再往里一层：命中它就是「点了这个插件声明的交互」。
        for (action, rect) in &entry.actions
        {
            if rect.contains(x, y)
            {
                return HitRegion::Action(action.clone());
            }
        }
    }
    HitRegion::Content
}

/// 一次焦点输入。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusAction
{
    /// 鼠标点击：命中格子则聚焦，命中空白则失焦。
    Click,
    Next,
    Previous,
    Left,
    Right,
    Up,
    Down,
}

impl FocusAction
{
    /// 日志用的短名。
    pub fn as_str(&self) -> &'static str
    {
        match self
        {
            Self::Click => "click",
            Self::Next => "tab",
            Self::Previous => "shift+tab",
            Self::Left => "left",
            Self::Right => "right",
            Self::Up => "up",
            Self::Down => "down",
        }
    }
}

/// 焦点状态：只在这里保存，不落盘。
#[derive(Clone, Debug, Default)]
pub struct FocusState
{
    focused: Option<String>,
}

impl FocusState
{
    /// 当前焦点格子。
    pub fn focused_id(&self) -> Option<&str>
    {
        self.focused.as_deref()
    }

    /// 应用一次输入，返回焦点变化（`None` 表示没有变化）。
    pub fn apply(&mut self, action: FocusAction, scene: &HitScene, hit: Option<&Hit>) -> Option<(Option<String>, Option<String>)>
    {
        let before = self.focused.clone();
        match action
        {
            // 命中工作区背景等于点空白：只失焦，不把背景当成可聚焦对象。
            FocusAction::Click => self.focused = hit.filter(|hit| hit.kind != TargetKind::Background).map(|hit| hit.id.clone()),
            FocusAction::Next | FocusAction::Previous =>
            {
                // 只在焦点候选（非背景的格子）之间移动；没有候选时保持无焦点。
                let order = scene.reading_order();
                if !order.is_empty()
                {
                    let step = if action == FocusAction::Next { 1i32 } else { -1 };
                    let current = self.focused.as_ref().and_then(|id| order.iter().position(|value| value == id));
                    let next = match current
                    {
                        Some(index) => (index as i32 + step).rem_euclid(order.len() as i32) as usize,
                        None => if step > 0 { 0 } else { order.len() - 1 },
                    };
                    self.focused = Some(order[next].clone());
                }
            }
            FocusAction::Left | FocusAction::Right | FocusAction::Up | FocusAction::Down =>
            {
                if let Some(next) = nearest(scene, self.focused.as_deref(), action)
                {
                    self.focused = Some(next);
                }
            }
        }
        if before == self.focused { None } else { Some((before, self.focused.clone())) }
    }

    /// 直接设置焦点（诊断脚本还原初始状态；折叠、展开与悬停自动展开后把焦点交给该格子）。
    pub fn set(&mut self, id: Option<String>)
    {
        self.focused = id;
    }
}

/// 选择集合：项目与围栏成员共用一份，锚点用于范围选择。
///
/// 与焦点分离：焦点是「键盘要操作谁」，选择是「哪些对象被选中」。
/// 点容器标题、组件本体或背景清空选择；点项目/成员单选；Ctrl 切换；Shift 在**同一容器内**按顺序扩选。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Selection
{
    /// 选中的稳定身份（项目引用或围栏成员引用），按加入顺序。
    items: Vec<String>,
    /// 范围选择的锚点：上一次单选或加选的对象。
    anchor: Option<String>,
}

impl Selection
{
    /// 当前选中数量。
    pub fn len(&self) -> usize { self.items.len() }

    /// 是否为空。
    pub fn is_empty(&self) -> bool { self.items.is_empty() }

    /// 判定某个身份是否被选中。
    pub fn contains(&self, id: &str) -> bool { self.items.iter().any(|value| value == id) }

    /// 选中身份的只读列表（绘制选择框用）。
    pub fn ids(&self) -> &[String] { &self.items }

    /// 清空选择与锚点；返回是否发生了变化。
    pub fn clear(&mut self) -> bool
    {
        if self.items.is_empty() && self.anchor.is_none()
        {
            return false;
        }
        self.items.clear();
        self.anchor = None;
        true
    }

    /// 用一次点击更新选择。
    ///
    /// - 点在项目本体或围栏成员上：不按修饰键则单选；`additive`（Ctrl）切换该对象；
    ///   `range`（Shift）从锚点在同一容器内按顺序扩选到目标。
    /// - 点在容器标题、组件本体、动作区或背景上：清空选择。
    pub fn click(&mut self, scene: &HitScene, hit: Option<&Hit>, additive: bool, range: bool) -> bool
    {
        let Some(hit) = hit else { return self.clear() };
        // 只有项目本体与围栏成员参与选择；其余目标（标题、组件、背景、动作区）清空。
        let target = match (&hit.kind, &hit.region)
        {
            (TargetKind::Item, HitRegion::Content) => hit.id.clone(),
            (_, HitRegion::Member(member)) => member.clone(),
            _ => return self.clear(),
        };
        self.click_identity(target, additive, |anchor, target| range.then(|| Self::range_within(scene, anchor, &hit.id, target)).flatten())
    }

/// 容器提供自己的可见顺序，共用单选、切换和范围锚点规则。
    pub(super) fn click_identity(&mut self, target: String, additive: bool, span: impl FnOnce(&str, &str) -> Option<Vec<String>>) -> bool {
        if let Some(anchor) = self.anchor.as_deref()
            && let Some(range) = span(anchor, &target)
        {
            self.items = range;
            return true;
        }
        if additive
        {
            if let Some(index) = self.items.iter().position(|value| value == &target)
            {
                self.items.remove(index);
                if self.anchor.as_deref() == Some(target.as_str())
                {
                    self.anchor = self.items.last().cloned();
                }
            }
            else
            {
                self.items.push(target.clone());
                self.anchor = Some(target);
            }
            return true;
        }
        let changed = self.items.len() != 1 || self.items[0] != target || self.anchor.as_deref() != Some(target.as_str());
        self.items = vec![target.clone()];
        self.anchor = Some(target);
        changed
    }

    /// 全选给定范围：只在当前可操作的可见顺序内取值，锚点落到第一项；返回是否真的变了。
    pub(super) fn select_all(&mut self, ids: Vec<String>) -> bool
    {
        let changed = self.items != ids;
        self.anchor = ids.first().cloned();
        self.items = ids;
        changed
    }

    /// 方向键移动焦点后的选择收束：无修饰单选目标，Ctrl 保持已有选择，Shift 从锚点扩选连续项目。
    /// 焦点移动到围栏标题、组件或背景（不是桌面项目）时普通方向键清空选择，Ctrl+方向键仍保留。
    pub(super) fn keyboard_focus(&mut self, scene: &HitScene, focused: Option<&str>, ctrl: bool, shift: bool) -> bool
    {
        if ctrl
        {
            return false;
        }
        let target = focused.and_then(|id| scene.entries().into_iter().find(|entry| entry.id == id && entry.kind == TargetKind::Item)).map(|entry| entry.id.clone());
        if shift
        {
            let Some(target) = target else { return false; };
            let Some(range) = self.anchor.as_deref().and_then(|anchor| Self::keyboard_range(scene, anchor, &target)) else { return false; };
            let changed = self.items != range;
            self.items = range;
            return changed;
        }
        let Some(target) = target else { return self.clear(); };
        self.click_identity(target, false, |_, _| None)
    }

    /// 未归类桌面项目在同一桌面容器内；围栏成员暂不是顶层键盘焦点，保持其现有容器规则。
    fn keyboard_range(scene: &HitScene, anchor: &str, target: &str) -> Option<Vec<String>>
    {
        let items: Vec<String> = scene.focus_candidates().into_iter().filter(|entry| entry.kind == TargetKind::Item).map(|entry| entry.id.clone()).collect();
        let from = items.iter().position(|id| id == anchor)?;
        let to = items.iter().position(|id| id == target)?;
        let (low, high) = if from <= to { (from, to) } else { (to, from) };
        Some(items[low..=high].to_vec())
    }

    /// 刷新或筛选后不复活已隐藏的身份。
    pub(super) fn retain_ids(&mut self, keep: impl Fn(&str) -> bool) {
        self.items.retain(|id| keep(id));
        if self.anchor.as_ref().is_some_and(|id| !keep(id)) { self.anchor = self.items.last().cloned(); }
    }

    /// 框选：按起点容器限定。`container` 给出围栏 id 时只选该围栏的成员；
    /// 传 `None` 表示从桌面空白起框，只选未归类项目。返回是否发生变化。
    pub fn select_in_rect(&mut self, scene: &HitScene, rect: Rect, container: Option<&str>) -> bool
    {
        let mut picked: Vec<String> = Vec::new();
        for entry in scene.entries()
        {
            match container
            {
                Some(fence_id) if entry.kind == TargetKind::Fence && entry.id == fence_id =>
                {
                    for (member, member_rect) in entry.members.iter()
                    {
                        if intersects(*member_rect, rect)
                        {
                            picked.push(member.clone());
                        }
                    }
                }
                Some(_) => {}
                None if entry.kind == TargetKind::Item =>
                {
                    if intersects(entry.rect, rect)
                    {
                        picked.push(entry.id.clone());
                    }
                }
                None => {}
            }
        }
        let changed = picked != self.items;
        self.anchor = picked.first().cloned();
        self.items = picked;
        changed
    }

    /// 范围选择：锚点与目标必须同属一个容器（同一围栏的成员），按容器内顺序取区间。
    fn range_within(scene: &HitScene, anchor: &str, _target_id: &str, target: &str) -> Option<Vec<String>>
    {
        for entry in scene.entries()
        {
            let position = |id: &str| entry.members.iter().position(|(member, _)| member == id);
            let (Some(from), Some(to)) = (position(anchor), position(target))
            else
            {
                continue;
            };
            let (low, high) = if from <= to { (from, to) } else { (to, from) };
            return Some(entry.members[low..=high].iter().map(|(member, _)| member.clone()).collect());
        }
        None
    }
}

/// 两个矩形是否相交（含边界接触不算，避免框选擦边选中）。
fn intersects(a: Rect, b: Rect) -> bool
{
    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}

/// 方向键：只在焦点候选里找，且必须整体在给定方向上。
///
/// 规则（与正式工作区的「当前容器优先」同构，这里是壳级近似）：
/// 1. 候选必须在这一方向上（严格大于 0.5 DIP）；
/// 2. 先选**正交投影有重叠**的候选（同一行/同一列），按方向上的间隙取最近；
/// 3. 没有投影重叠时才按「间隙 + 0.5 × 横移」取最近；
/// 4. 候选为空或无焦点时取阅读顺序的第一个（不选背景）。
fn nearest(scene: &HitScene, focused: Option<&str>, action: FocusAction) -> Option<String>
{
    let candidates = scene.focus_candidates();
    let Some(current) = candidates.iter().find(|entry| Some(entry.id.as_str()) == focused) else {
        return candidates.first().map(|entry| entry.id.clone());
    };
    let (cx, cy) = (current.rect.x + current.rect.width / 2.0, current.rect.y + current.rect.height / 2.0);
    let mut overlapping: Option<(f32, &str)> = None;
    let mut fallback: Option<(f32, &str)> = None;
    for entry in candidates.iter()
    {
        let (ex, ey) = (entry.rect.x + entry.rect.width / 2.0, entry.rect.y + entry.rect.height / 2.0);
        // 方向上的间隙与正交方向的横移（用矩形区间判断是否投影重叠）。
        let (gap, cross, projected) = match action
        {
            FocusAction::Left => (current.rect.x - entry.rect.right(), (cy - ey).abs(), entry.rect.y < current.rect.bottom() && entry.rect.bottom() > current.rect.y),
            FocusAction::Right => (entry.rect.x - current.rect.right(), (cy - ey).abs(), entry.rect.y < current.rect.bottom() && entry.rect.bottom() > current.rect.y),
            FocusAction::Up => (current.rect.y - entry.rect.bottom(), (cx - ex).abs(), entry.rect.x < current.rect.right() && entry.rect.right() > current.rect.x),
            _ => (entry.rect.y - current.rect.bottom(), (cx - ex).abs(), entry.rect.x < current.rect.right() && entry.rect.right() > current.rect.x),
        };
        if gap <= 0.5
        {
            continue;
        }
        if projected && overlapping.map(|(value, _)| gap < value).unwrap_or(true)
        {
            overlapping = Some((gap, &entry.id));
        }
        let score = gap + cross * 0.5;
        if fallback.map(|(value, _)| score < value).unwrap_or(true)
        {
            fallback = Some((score, &entry.id));
        }
    }
    overlapping.or(fallback).map(|(_, id)| id.to_string())
}

/// 焦点边框颜色：等价于 `--fence-focus-border`（浅深两套主题都取强调色）。
pub fn focus_border_color(accent: &str) -> Color
{
    parse_hex_color(accent, Color::rgba(0x25, 0x63, 0xEB, 0xFF))
}

impl Color
{
    /// 取 `#RRGGBB` 文本（忽略 alpha），报告里复述的就是实际绘制用的值。
    pub fn to_hex_rgb(&self) -> String
    {
        let [red, green, blue, _] = self.to_unit();
        format!("#{:02X}{:02X}{:02X}", (red * 255.0).round() as u8, (green * 255.0).round() as u8, (blue * 255.0).round() as u8)
    }
}

/// 解析 `#rrggbb` / `rrggbb`；非法输入返回兜底色。
pub fn parse_hex_color(value: &str, fallback: Color) -> Color
{
    let text = value.trim().trim_start_matches('#');
    if text.len() != 6 || !text.chars().all(|c| c.is_ascii_hexdigit())
    {
        return fallback;
    }
    let channel = |range: std::ops::Range<usize>| u8::from_str_radix(&text[range], 16).unwrap_or(0);
    Color::rgba(channel(0..2), channel(2..4), channel(4..6), 0xFF)
}

/// 悬停身份：命中条目本身是**容器**身份（围栏 / 组件 / 门户），单项身份在 `hit.region` 里。
///
/// 围栏成员取 `Member(id)`；顶层未归类桌面项没有 member，取容器自身的 `id`。
/// 容器的悬停（`autoExpand`、标题热区）与单项悬停是两件事，不能合并。
pub fn hover_identity(hit: &Hit) -> Option<String>
{
    match &hit.region
    {
        HitRegion::Member(id) => Some(id.clone()),
        _ if hit.kind == TargetKind::Item => Some(hit.id.clone()),
        _ => None,
    }
}

/// 预览覆盖区归预览：命中恰好是预览的宿主格子时保留，其余位置一律抑制。
///
/// 预览是独立窗口，主窗口收不到它覆盖区域的移动消息；不抑制会让被盖住的格子
/// 与桌面项目继续收到悬停和标题拖拽。
pub fn preview_suppresses(covered: bool, hit_id: Option<&str>, preview_owner: Option<&str>) -> bool { covered && hit_id != preview_owner }

/// 指针下最上层拥有显示矩形的条目下标（`entries` 按绘制顺序低 → 高）。
///
/// 更低层条目被上层显示区盖住后不能再接管手势；同层按绘制顺序取最后一条。
pub fn display_owner(entries: &[&HitEntry], point: (f32, f32)) -> Option<usize> { entries.iter().rposition(|entry| entry.visible().is_some_and(|rect| rect.contains(point.0, point.1))) }

/// 旧页面缩放手柄几何（`DesktopTileBase.css`）：角 12×12、向矩形外探 5 DIP。
const TILE_RESIZE_HANDLE: f32 = 12.0;
/// 角手柄向矩形外探出的距离（外侧 5、内侧 7）。
const TILE_RESIZE_HANDLE_OUTSIDE: f32 = 5.0;
/// 边手柄厚度：8 厚、以边界为中心（外 4 / 内 4）。
const TILE_RESIZE_BAND: f32 = 8.0;
/// 边手柄向矩形外探出的距离。
const TILE_RESIZE_BAND_OUTSIDE: f32 = 4.0;
/// 边手柄两端内缩，把角的位置留给角手柄（角优先）。
const TILE_RESIZE_BAND_INSET: f32 = 8.0;

/// 格子拖拽/缩放的方向：移动，或按边缘组合缩放（旧页面八向手柄）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileGestureKind
{
    Move,
    Resize { north: bool, east: bool, south: bool, west: bool },
}

/// 指针落在格子的哪种手势区：先看八块缩放手柄，再看标题带（移动）。
/// 控件优先规则由调用方保证（有按下的控件时不登记手势）。
///
/// 几何照旧页面 `DesktopTileBase.css` 的八块手柄逐块复刻——包括**向矩形外探出的部分**：
/// 边带 8 厚（外 4 / 内 4，两端各内缩 8 让角独占），角 12×12（外 5 / 内 7），角优先。
/// 所以调用方不能用「点必须在矩形内」当前提，外侧带是真实的抓边手感。
pub fn tile_gesture_zone(rect: Rect, header: f32, collapsed: bool, point: (f32, f32)) -> Option<TileGestureKind>
{
    if rect.width <= 0.
    {
        return None;
    }
    let (left, top, right, bottom) = (rect.x, rect.y, rect.right(), rect.bottom());
    let inside = |x: f32, y: f32, width: f32, height: f32| point.0 >= x && point.0 < x + width && point.1 >= y && point.1 < y + height;
    // 折叠态整块就是标题带：不能缩放，但可以移动（旧页面只挡 `direction && collapsed`）。
    if collapsed
    {
        return inside(left, top, rect.width, rect.height).then_some(TileGestureKind::Move);
    }
    let (nw, ne) = (inside(left - TILE_RESIZE_HANDLE_OUTSIDE, top - TILE_RESIZE_HANDLE_OUTSIDE, TILE_RESIZE_HANDLE, TILE_RESIZE_HANDLE), inside(right + TILE_RESIZE_HANDLE_OUTSIDE - TILE_RESIZE_HANDLE, top - TILE_RESIZE_HANDLE_OUTSIDE, TILE_RESIZE_HANDLE, TILE_RESIZE_HANDLE));
    let (sw, se) = (inside(left - TILE_RESIZE_HANDLE_OUTSIDE, bottom + TILE_RESIZE_HANDLE_OUTSIDE - TILE_RESIZE_HANDLE, TILE_RESIZE_HANDLE, TILE_RESIZE_HANDLE), inside(right + TILE_RESIZE_HANDLE_OUTSIDE - TILE_RESIZE_HANDLE, bottom + TILE_RESIZE_HANDLE_OUTSIDE - TILE_RESIZE_HANDLE, TILE_RESIZE_HANDLE, TILE_RESIZE_HANDLE));
    let span = (right - left - TILE_RESIZE_BAND_INSET * 2.).max(0.);
    let (north_band, south_band) = (inside(left + TILE_RESIZE_BAND_INSET, top - TILE_RESIZE_BAND_OUTSIDE, span, TILE_RESIZE_BAND), inside(left + TILE_RESIZE_BAND_INSET, bottom + TILE_RESIZE_BAND_OUTSIDE - TILE_RESIZE_BAND, span, TILE_RESIZE_BAND));
    let side_span = (bottom - top - TILE_RESIZE_BAND_INSET * 2.).max(0.);
    let (west_band, east_band) = (inside(left - TILE_RESIZE_BAND_OUTSIDE, top + TILE_RESIZE_BAND_INSET, TILE_RESIZE_BAND, side_span), inside(right + TILE_RESIZE_BAND_OUTSIDE - TILE_RESIZE_BAND, top + TILE_RESIZE_BAND_INSET, TILE_RESIZE_BAND, side_span));
    if nw || ne || sw || se || north_band || south_band || west_band || east_band
    {
        return Some(TileGestureKind::Resize { north: nw || ne || north_band, east: ne || se || east_band, south: sw || se || south_band, west: nw || sw || west_band });
    }
    // 标题带：旧页面 `onHeaderPointerDown` 的移动入口；悬浮标题不画标题条，但仍可按住顶部移动。
    (point.0 >= left && point.0 < right && point.1 >= top && point.1 < top + header.max(28.0)).then_some(TileGestureKind::Move)
}

/// 围栏标题工具列（三枚按钮所在的条带）不属于移动/缩放手势区。
/// `track` 取命中条目携带的当前标题轨道（与绘制同源）；按钮仍为 24 DIP，纵向位置随轨道居中。
pub fn fence_commands_contain(kind: TargetKind, rect: Rect, track: f32, point: (f32, f32)) -> bool { kind == TargetKind::Fence && super::workspace_scene::fence_commands_rect(rect, track).contains(point.0, point.1) }

/// 候选条目被更高层的显示区盖住时，移动和缩放都不参与命中。
pub fn blocked_by_higher_display(owner: Option<usize>, index: usize) -> bool { owner.is_some_and(|owner| owner > index) }

/// 命中图里的手势候选（纯函数，按下、hover、光标与单测共用同一判定）：
/// 控件优先且调用方已排除；按绘制顺序从高到低取八块手柄或标题带。
pub fn gesture_at(entries: &[&HitEntry], point: (f32, f32), collapsed: impl Fn(&str) -> Option<bool>) -> Option<(usize, TileGestureKind)>
{
    // 使用绘制顺序中的显示区所有者截断更低层；露在所有上层显示区之外的外探手柄仍可用。
    let owner = display_owner(entries, point);
    for (index, entry) in entries.iter().enumerate().rev()
    {
        if blocked_by_higher_display(owner, index) { break; }
        if !matches!(entry.kind, TargetKind::Component | TargetKind::Portal | TargetKind::Fence)
        {
            continue;
        }
        let Some(rect) = entry.visible() else { continue };
        // 围栏标题右侧工具列是按钮区：悬停还原箭头，按下不登记移动/缩放命中。
        // 条带几何与绘制、按钮命中共用 `fence_commands_rect`，不另算一套近似。
        if fence_commands_contain(entry.kind, rect, entry.header, point)
        {
            return None;
        }
        // 折叠态取自模型与外壳事实，不用高度猜：收集箱折叠 56 DIP 会被高度阈值漏判。
        let folded = collapsed(&entry.id).unwrap_or(false);
        // 标题带随当前标题轨道（围栏角色字号可使其高于 28）；折叠态整块可移动。
        let header = if folded { rect.height } else { entry.header.max(28.0) };
        let Some(kind) = tile_gesture_zone(rect, header, folded, point) else { continue };
        return Some((index, kind));
    }
    None
}

/// 打开目标：桌面项目本体或围栏成员（成员 id 就是稳定引用）；其它命中不开。
pub fn open_reference(hit: &Hit) -> Option<&str>
{
    match (&hit.kind, &hit.region)
    {
        (TargetKind::Item, _) => Some(hit.id.as_str()),
        (_, HitRegion::Member(member)) => Some(member.as_str()),
        _ => None,
    }
}

/// 按下时冻结；源顺序和源屏工作区 DIP 原点同行，此后不再从重排/滚动后的场景补取。
pub struct ItemPress
{
    pub origin: (f32, f32),
    pub items: Vec<String>,
    pub grab: crate::contracts::WorkspacePoint,
    pub positions: Option<Vec<crate::contracts::WorkspacePoint>>,
    pub collapse_on_release: bool,
}

/// 全选的范围：焦点在围栏内时只收该围栏成员，否则收本屏全部项目本体与围栏成员。
///
/// 组件、门户与背景不参与选择，所以它们的焦点等于「整个桌面」。
pub fn select_all_scope(scene: &HitScene, focused: Option<&str>) -> Vec<String>
{
    let entries = scene.entries();
    if let Some(fence) = focused.and_then(|id| entries.iter().find(|entry| entry.id == id && entry.kind == TargetKind::Fence))
    {
        return fence.members.iter().map(|(member, _)| member.clone()).collect();
    }
    entries.iter().flat_map(|entry| match entry.kind
    {
        TargetKind::Item => vec![entry.id.clone()],
        TargetKind::Fence => entry.members.iter().map(|(member, _)| member.clone()).collect(),
        _ => Vec::new(),
    }).collect()
}

/// 选择与按下：返回选择是否变化，以及需要拖动的冻结快照。
pub fn select_and_press(hits: &HitScene, selection: &mut Selection, hit: Option<&Hit>, origin: (f32, f32), additive: bool, range: bool) -> (bool, Option<ItemPress>)
{
    use crate::contracts::WorkspacePoint;
    let anchor = hit.and_then(open_reference);
    // 按在已选组内时，等确认是点击才缩为单选，否则普通无修饰键组拖永远只剩锚点。
    let collapse_on_release = !additive && !range && selection.len() > 1 && anchor.is_some_and(|id| selection.contains(id));
    let changed = !collapse_on_release && selection.click(hits, hit, additive, range);
    let Some(anchor) = anchor else { return (changed, None) };
    let mut items = vec![anchor.to_string()];
    if selection.contains(anchor) { items.extend(selection.ids().iter().filter(|id| id.as_str() != anchor).cloned()); }
    let mut frames = std::collections::HashMap::new();
    for entry in hits.entries() {
        if entry.kind == TargetKind::Item { frames.insert(entry.id.as_str(), entry.rect); }
        // 部分可见的成员以完整显示框覆盖裁剪框；不可见/其它屏的成员没有可猜的原点。
        for (id, rect) in entry.members.iter().chain(&entry.clipped_member_frames) { frames.insert(id.as_str(), *rect); }
    }
    let Some(rect) = frames.get(anchor) else { return (changed, None) };
    let grab = WorkspacePoint { left: f64::from(origin.0 - rect.x), top: f64::from(origin.1 - rect.y) };
    let positions = items.iter().map(|id| frames.get(id.as_str()).map(|r| WorkspacePoint { left: f64::from(r.x), top: f64::from(r.y) })).collect();
    (changed, Some(ItemPress { origin, items, grab, positions, collapse_on_release }))
}

/// 桌面指针形状；与 `IDC_*` 一一对应，避免在状态里存原始资源句柄。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DesktopCursor
{
    /// 普通箭头。
    Arrow,
    /// 可移动（旧页面标题带 `cursor: move`）。
    SizeAll,
    /// 上下缩放。
    SizeNs,
    /// 左右缩放。
    SizeEw,
    /// 西北—东南缩放。
    SizeNwse,
    /// 东北—西南缩放。
    SizeNesw,
}

/// 手势区 → 指针形状：八向按旧页面 CSS 分派，没有手势时回普通箭头（离开/取消自动恢复）。
pub fn cursor_for(zone: Option<TileGestureKind>) -> DesktopCursor
{
    match zone
    {
        Some(TileGestureKind::Move) => DesktopCursor::SizeAll,
        Some(TileGestureKind::Resize { north, east, south, west }) => match (north || south, east || west)
        {
            (true, false) => DesktopCursor::SizeNs,
            (false, true) => DesktopCursor::SizeEw,
            // 旧页面 nw/se 用 nwse-resize，ne/sw 用 nesw-resize。
            (true, true) => if (north && west) || (south && east) { DesktopCursor::SizeNwse } else { DesktopCursor::SizeNesw },
            (false, false) => DesktopCursor::Arrow,
        },
        None => DesktopCursor::Arrow,
    }
}

/// 吸附距离，与旧 `snapTileEdges` 的 `threshold = 8` 一致。
const TILE_SNAP_DISTANCE: f64 = 8.0;

/// 单轴缩放钳制：`start_low`/`start_high` 是起点区间，`low_moves`/`high_moves` 指示拖动哪条边。
/// 结果始终留在 `[0, extent]`、长度不低于 `min(minimum, extent)`；只在否则会越界时平移对侧边。
fn resize_axis_bounds(start_low: f64, start_high: f64, delta: f64, low_moves: bool, high_moves: bool, extent: f64, minimum: f64) -> (f64, f64)
{
    let extent = if extent.is_finite() && extent > 0.0 { extent } else { return (0.0, 0.0); };
    let minimum = if minimum.is_finite() { minimum.clamp(0.0, extent) } else { 0.0 }; // 下限不能大于工作区，否则无法同时满足。
    let raw_low = if start_low.is_finite() { start_low } else { 0.0 };
    let raw_high = if start_high.is_finite() { start_high } else { raw_low };
    let delta = if delta.is_finite() { delta } else { 0.0 };
    let width = (raw_high - raw_low).clamp(0.0, extent);
    // 起点越界（旧布局/折叠）时先收进工作区，后续钳制才有合法基准。
    let start_low = raw_low.clamp(0.0, (extent - width).max(0.0));
    let start_high = start_low + width;
    match (low_moves, high_moves)
    {
        (true, false) =>
        {
            // 西/北边拖动：对侧边尽量固定，起点不足最小值时允许对侧边向工作区内侧补足。
            let wanted_low = (start_low + delta).clamp(0.0, start_high);
            let width = (start_high - wanted_low).max(minimum);
            let low = (start_high - width).max(0.0);
            (low, low + width)
        }
        (false, true) =>
        {
            // 东/南边拖动：对侧边尽量固定，固定边靠近工作区末端时整体向内侧让出最小宽度。
            let wanted_high = (start_high + delta).clamp(start_low, extent);
            let width = (wanted_high - start_low).max(minimum);
            let low = start_low.min(extent - width).max(0.0);
            (low, low + width)
        }
        _ =>
        {
            // 无动边（以及未出现的双动边）：保持原跨度，宽度不足时同样补到下限且不越出工作区。
            let width = width.max(minimum).min(extent);
            let wanted_low = if low_moves { (start_low + delta).clamp(0.0, extent) } else { start_low };
            let low = wanted_low.clamp(0.0, (extent - width).max(0.0));
            (low, low + width)
        }
    }
}

/// 缩放吸附后沿用的有效下限：与缩放钳制同口径，最小尺寸不能超过工作区本身。
fn resize_axis_min(minimum: f64, extent: f64) -> f64
{
    if minimum.is_finite() && extent.is_finite() && extent > 0.0 { minimum.clamp(0.0, extent) } else { 0.0 }
}


/// 把手势位移换成实际边界：移动钳进工作区并按 8 DIP 吸附工作区与其他格子边缘；
/// 缩放对侧边尽量固定、不小于 `min(minimum, 工作区尺寸)`、边缘不越出工作区。
///
/// `minimum` 由调用方按种类给（围栏取视口下限，组件取公共底线/清单类型级/呈现级三者的最大），
/// 这里不再自己拼公共常量，避免两套下限又被合成一个。
pub fn tile_gesture_bounds(start: crate::contracts::WorkspaceRect, origin: (f32, f32), point: (f32, f32), kind: TileGestureKind, targets: &[crate::contracts::WorkspaceRect], work: (f32, f32), snap: bool, minimum: (f64, f64)) -> crate::contracts::WorkspaceRect
{
    let (dx, dy) = (f64::from(point.0 - origin.0), f64::from(point.1 - origin.1));
    let (work_width, work_height) = (f64::from(work.0), f64::from(work.1));
    match kind
    {
        TileGestureKind::Move =>
        {
            let mut rect = crate::contracts::WorkspaceRect { left: start.left + dx, top: start.top + dy, ..start };
            let mut xs = vec![0.0, work_width];
            let mut ys = vec![0.0, work_height];
            for target in targets
            {
                xs.push(target.left);
                xs.push(target.left + target.width);
                ys.push(target.top);
                ys.push(target.top + target.height);
            }
            // 吸附偏好关闭时完全不吸附（旧页面 `options.snap` 直接跳过 `snapTileEdges`）；
            // 工作区钳制照旧，它属于边界合法性而不是吸附。
            if snap
            {
                let nearest = |value: f64, candidates: &[f64]| candidates.iter().copied().filter(|candidate| (candidate - value).abs() <= TILE_SNAP_DISTANCE).min_by(|a, b| (a - value).abs().total_cmp(&(b - value).abs()));
                match (nearest(rect.left, &xs), nearest(rect.left + rect.width, &xs))
                {
                    (Some(left), Some(right)) => rect.left = if (left - rect.left).abs() <= (right - rect.left - rect.width).abs() { left } else { right - rect.width },
                    (Some(left), None) => rect.left = left,
                    (None, Some(right)) => rect.left = right - rect.width,
                    (None, None) => {}
                }
                match (nearest(rect.top, &ys), nearest(rect.top + rect.height, &ys))
                {
                    (Some(top), Some(bottom)) => rect.top = if (top - rect.top).abs() <= (bottom - rect.top - rect.height).abs() { top } else { bottom - rect.height },
                    (Some(top), None) => rect.top = top,
                    (None, Some(bottom)) => rect.top = bottom - rect.height,
                    (None, None) => {}
                }
            }
            rect.left = rect.left.clamp(0.0, (work_width - rect.width).max(0.0));
            rect.top = rect.top.clamp(0.0, (work_height - rect.height).max(0.0));
            rect
        }
        TileGestureKind::Resize { north, east, south, west } =>
        {
            let (mut left, mut right) = resize_axis_bounds(start.left, start.left + start.width, dx, west, east, work_width, minimum.0);
            let (mut top, mut bottom) = resize_axis_bounds(start.top, start.top + start.height, dy, north, south, work_height, minimum.1);
            // 缩放吸附（旧页面 `snapTileEdges` 的 `edges` 分支）：只吸正在动的那条边，对侧边永不移动。
            if snap
            {
                let mut xs = vec![0.0, work_width];
                let mut ys = vec![0.0, work_height];
                for target in targets
                {
                    xs.push(target.left);
                    xs.push(target.left + target.width);
                    ys.push(target.top);
                    ys.push(target.top + target.height);
                }
                let nearest = |value: f64, candidates: &[f64]| candidates.iter().copied().filter(|candidate| (candidate - value).abs() <= TILE_SNAP_DISTANCE).min_by(|a, b| (a - value).abs().total_cmp(&(b - value).abs()));
                if west && let Some(snapped) = nearest(left, &xs)
                {
                    left = snapped.clamp(0.0, (right - resize_axis_min(minimum.0, work_width)).max(0.0));
                }
                if east && let Some(snapped) = nearest(right, &xs)
                {
                    right = snapped.clamp((left + resize_axis_min(minimum.0, work_width)).min(work_width), work_width);
                }
                if north && let Some(snapped) = nearest(top, &ys)
                {
                    top = snapped.clamp(0.0, (bottom - resize_axis_min(minimum.1, work_height)).max(0.0));
                }
                if south && let Some(snapped) = nearest(bottom, &ys)
                {
                    bottom = snapped.clamp((top + resize_axis_min(minimum.1, work_height)).min(work_height), work_height);
                }
            }
            crate::contracts::WorkspaceRect { left, top, width: (right - left).max(0.0), height: (bottom - top).max(0.0) }
        }
    }
}


#[cfg(test)]
mod tests
{
    use super::*;
    use crate::contracts::settings::ApplicationPreferences;
    use crate::native_ui::render::geometry::{DpiScale, HostGeometry, PixelRect};

    /// 造一条围栏条目（`clip` 默认等于自身矩形）。
    fn entry(id: &str, x: f32, y: f32, w: f32, h: f32, header: f32, z: i32, members: &[(&str, Rect)]) -> HitEntry
    {
        HitEntry {
            id: id.to_string(),
            kind: TargetKind::Fence,
            rect: Rect::new(x, y, w, h),
            header,
            members: members.iter().map(|(id, rect)| (id.to_string(), *rect)).collect(),
            clipped_member_frames:Vec::new(),
            actions: Vec::new(),
            z,
            priority: 50,
            clip: Rect::new(x, y, w, h),
        }
    }

    /// 造一条带可见区域裁剪的条目（成员矩形也按裁剪后的可见范围给出）。
    fn clipped(id: &str, rect: Rect, clip: Rect, kind: TargetKind, priority: i32, z: i32, members: &[(&str, Rect)]) -> HitEntry
    {
        HitEntry::new(id, kind, rect, 0., members.iter().map(|(id, rect)| (id.to_string(), *rect)).collect(), priority, z, Some(clip))
    }

    /// Ctrl+A 的范围：焦点在围栏内只收该围栏成员，否则收项目本体与全部围栏成员。
    #[test]
    fn select_all_scope_follows_the_focused_container()
    {
        let fence = entry("f", 0., 0., 200., 200., 28., 1000, &[("m1", Rect::new(10., 30., 40., 40.)), ("m2", Rect::new(60., 30., 40., 40.))]);
        let other = entry("g", 300., 0., 200., 200., 28., 1000, &[("m3", Rect::new(310., 30., 40., 40.))]);
        let item = clipped("item", Rect::new(600., 0., 60., 60.), Rect::new(600., 0., 60., 60.), TargetKind::Item, 70, 1, &[]);
        let scene = HitScene::new(vec![fence, other, item], None);
        assert_eq!(select_all_scope(&scene, Some("f")), ["m1".to_string(), "m2".to_string()], "焦点围栏只选自身成员");
        let desktop = select_all_scope(&scene, None); // 没有焦点容器时选整屏。
        assert_eq!(desktop.len(), 4, "项目本体与全部围栏成员都进范围：{desktop:?}");
        for id in ["m1", "m2", "m3", "item"]
        {
            assert!(desktop.contains(&id.to_string()), "{id} 应在全选范围里");
        }
        assert_eq!(select_all_scope(&scene, Some("item")), desktop, "焦点在项目上不缩小范围");
        let mut selection = Selection::default();
        assert!(selection.select_all(desktop.clone()), "从空选择开始算一次变化");
        assert_eq!(selection.ids().len(), 4);
        assert!(!selection.select_all(desktop), "同一范围再选一次不算变化");
        assert!(selection.select_all(vec!["item".to_string()]), "缩短范围算变化");
        assert_eq!(selection.ids(), ["item".to_string()], "旧选择被整批替换");
    }

    /// 单选：点项目只选它；点围栏成员选成员本身而不是容器；点标题或背景清空。
    #[test]
    fn selection_single_and_clear_paths()
    {
        let member = Rect::new(10., 30., 40., 40.);
        let fence = entry("f", 0., 0., 200., 200., 28., 1000, &[("m1", member), ("m2", Rect::new(60., 30., 40., 40.))]);
        let item = clipped("item", Rect::new(300., 0., 60., 60.), Rect::new(300., 0., 60., 60.), TargetKind::Item, 70, 1, &[]);
        let scene = HitScene::new(vec![fence, item], None);
        let mut selection = Selection::default();
        let hit_member = scene.hit(20., 40.).expect("命中成员");
        assert_eq!(hit_member.region, HitRegion::Member("m1".into()));
        assert!(selection.click(&scene, Some(&hit_member), false, false));
        assert!(selection.contains("m1"), "选中成员本身");
        assert!(!selection.contains("f"), "不把容器当选择对象");
        // 再点同一成员：单选不变，返回未变化。
        assert!(!selection.click(&scene, Some(&hit_member), false, false));
        // 点容器标题：清空。
        selection.click(&scene, scene.hit(5., 5.).as_ref(), false, false);
        assert!(selection.is_empty(), "标题轨道清空选择");
        // 点项目本体：选中项目。
        selection.click(&scene, scene.hit(320., 20.).as_ref(), false, false);
        assert!(selection.contains("item"));
        // 点背景：清空。
        selection.click(&scene, scene.hit(220., 300.).as_ref(), false, false);
        assert!(selection.is_empty());
    }

    /// 方向键移动焦点后的选择与 Windows 基线一致：普通箭头单选跟随，Ctrl+箭头保留，
    /// Shift+箭头从锚点扩选；聚焦非桌面项目或容器时普通箭头清空而不猜一个仍被选中的项目。
    #[test]
    fn keyboard_focus_moves_selection_without_touching_ctrl_or_losing_anchor_on_shift()
    {
        let item = |id: &str, x: f32| clipped(id, Rect::new(x, 0., 60., 60.), Rect::new(x, 0., 60., 60.), TargetKind::Item, 70, 1, &[]);
        let fence = entry("f", 500., 0., 200., 200., 28., 1000, &[("m1", Rect::new(510., 30., 40., 40.))]);
        let component = clipped("plugin", Rect::new(0., 120., 100., 40.), Rect::new(0., 120., 100., 40.), TargetKind::Component, 60, 2, &[]);
        let scene = HitScene::new(vec![item("a", 0.), item("b", 100.), item("c", 200.), item("d", 300.), fence, component], None);
        assert_eq!(scene.focus_candidates().iter().filter(|entry| entry.kind == TargetKind::Item).map(|entry| entry.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c", "d"], "未归类项目按阅读顺序扩选");
        let mut selection = Selection::default();
        assert!(selection.keyboard_focus(&scene, Some("b"), false, false));
        assert_eq!(selection.ids(), ["b"]);
        assert!(!selection.keyboard_focus(&scene, Some("b"), false, false), "已选且焦点仍在同一项不算变化");
        assert!(!selection.keyboard_focus(&scene, Some("c"), true, false), "Ctrl+方向只移动焦点");
        assert_eq!(selection.ids(), ["b"], "Ctrl+方向必须保留原选择");
        assert!(selection.keyboard_focus(&scene, Some("c"), false, true));
        assert_eq!(selection.ids(), ["b", "c"], "Shift+方向从锚点扩到目标");
        assert!(selection.keyboard_focus(&scene, Some("a"), false, true));
        assert_eq!(selection.ids(), ["a", "b"], "反向扩选取同一区间，不由加入顺序决定");
        assert!(selection.keyboard_focus(&scene, Some("d"), false, false));
        assert_eq!(selection.ids(), ["d"], "普通方向键把多选收束成新焦点项");
        assert!(!selection.keyboard_focus(&scene, Some("d"), true, true), "Ctrl+Shift 也不改变已有选择");
        assert_eq!(selection.ids(), ["d"]);
        assert!(selection.keyboard_focus(&scene, Some("f"), false, false));
        assert!(selection.is_empty(), "焦点到围栏标题时普通方向键清空旧选择，避免高亮与焦点错位");
        assert!(!selection.keyboard_focus(&scene, Some("plugin"), false, false), "已空选择再聚焦组件无需重复清空");
        assert!(selection.is_empty());
        selection.click_identity("a".into(), false, |_, _| None);
        assert!(!selection.keyboard_focus(&scene, Some("f"), true, false));
        assert_eq!(selection.ids(), ["a"], "Ctrl+方向到容器仍保留原选择");
        assert!(!selection.keyboard_focus(&scene, Some("f"), false, true));
        assert_eq!(selection.ids(), ["a"], "Shift+方向到非项目不清空原选择");
        // 锚点不是顶层桌面项目（例如此前保留选择的 Ctrl+方向落在容器上）时，Shift 扩选无区间可算，也不能降成单选清空。
        selection.anchor = Some("f".into());
        assert!(!selection.keyboard_focus(&scene, Some("b"), false, true));
        assert_eq!(selection.ids(), ["a"], "锚点不在可扩选项目集合时保持原选择，焦点交给调用方移动");
        assert!(!selection.keyboard_focus(&scene, None, true, false));
        assert_eq!(selection.ids(), ["a"], "无候选时 Ctrl 仍不清空");
        // Ctrl+Space：切换焦点项目的加入/移除，移除当前锚点后锚点回退到仍在选择中的最后一项。
        assert!(selection.click_identity("c".into(), true, |_, _| None));
        assert_eq!(selection.ids(), ["a", "c"]);
        assert!(selection.click_identity("c".into(), true, |_, _| None));
        assert_eq!(selection.ids(), ["a"]);
        assert_eq!(selection.anchor.as_deref(), Some("a"));
    }

    /// 语义区域桥接：类型名与页面契约一致，围栏成员按项目身份单独发布。
    #[test]
    fn regions_mirror_hit_scene_with_contract_kinds()
    {
        let member = Rect::new(10., 30., 40., 40.);
        let fence = entry("f", 0., 0., 200., 200., 28., 1000, &[("m1", member)]);
        let scene = HitScene::new(vec![fence], None);
        let regions = scene.regions();
        assert_eq!(regions[0].kind, "fence");
        assert_eq!((regions[0].left, regions[0].top, regions[0].width, regions[0].height), (0., 0., 200., 200.));
        let member_region = regions.iter().find(|region| region.id == "m1").expect("成员区域");
        assert_eq!(member_region.kind, "desktop-item");
        assert_eq!((member_region.left, member_region.top, member_region.width, member_region.height), (10., 30., 40., 40.));
    }

    /// OLE 不能隔着前景围栏选中后面的桌面文件，也不能把标题轨里的像素当作成员。
    #[test]
    fn drop_regions_match_focused_fence_and_clipped_rows() {
        let bounds = Rect::new(0., 0., 120., 100.);
        let file = clipped("behind", bounds, bounds, TargetKind::Item, 70, 0, &[]);
        let mut fence = entry("front", 0., 0., 120., 100., 28., 1000, &[("row", Rect::new(10., 10., 80., 40.))]);
        fence.clip = Rect::new(0.,0.,100.,80.);
        let scene = HitScene::new(vec![file, fence], Some("front"));
        let regions = scene.regions();
        let target = |x,y| crate::backend::platform::windows::native_drop::region_at(&regions,x,y).map(|r|r.id.as_str());
        assert_eq!(target(20.,20.), Some("front"));
        assert_eq!(target(20.,30.), Some("row"));
        assert_eq!(target(110.,75.), Some("behind"));
        let row = regions.iter().find(|r| r.id == "row").unwrap();
        assert_eq!((row.top,row.height), (28.,22.));
    }

    /// 框选按起点容器限定：围栏内只选该围栏成员，桌面只选未归类项目。
    #[test]
    fn marquee_selection_is_scoped_to_start_container()
    {
        let m1 = Rect::new(10., 30., 40., 40.);
        let m2 = Rect::new(60., 30., 40., 40.);
        let m3 = Rect::new(110., 30., 40., 40.);
        let fence = entry("f", 0., 0., 200., 200., 28., 1000, &[("m1", m1), ("m2", m2), ("m3", m3)]);
        let item = clipped("item", Rect::new(300., 0., 60., 60.), Rect::new(300., 0., 60., 60.), TargetKind::Item, 70, 1, &[]);
        let scene = HitScene::new(vec![fence, item], None);
        let mut selection = Selection::default();
        // 围栏内框住 m1/m2。
        assert!(selection.select_in_rect(&scene, Rect::new(0., 20., 100., 60.), Some("f")));
        assert_eq!(selection.ids(), ["m1", "m2"]);
        assert_eq!(selection.anchor.as_deref(), Some("m1"), "锚点取第一个选中项");
        // 桌面框住项目。
        assert!(selection.select_in_rect(&scene, Rect::new(280., -10., 120., 100.), None));
        assert_eq!(selection.ids(), ["item"]);
        // 空框：清空选择。
        assert!(selection.select_in_rect(&scene, Rect::new(900., 900., 10., 10.), None));
        assert!(selection.is_empty());
        // 结果相同：报告未变化。
        selection.select_in_rect(&scene, Rect::new(280., -10., 120., 100.), None);
        assert!(!selection.select_in_rect(&scene, Rect::new(280., -10., 120., 100.), None));
    }

    /// Ctrl 切换加选；Shift 在同一围栏内从锚点扩选。
    #[test]
    fn selection_additive_and_range()
    {
        let m1 = Rect::new(10., 30., 40., 40.);
        let m2 = Rect::new(60., 30., 40., 40.);
        let m3 = Rect::new(110., 30., 40., 40.);
        let fence = entry("f", 0., 0., 200., 200., 28., 1000, &[("m1", m1), ("m2", m2), ("m3", m3)]);
        let scene = HitScene::new(vec![fence], None);
        let mut selection = Selection::default();
        let at = |x: f32| scene.hit(x, 40.).expect("命中成员");
        selection.click(&scene, Some(&at(20.)), false, false);
        assert_eq!(selection.ids(), ["m1"]);
        // Ctrl 加选 m2。
        selection.click(&scene, Some(&at(70.)), true, false);
        assert_eq!(selection.ids(), ["m1", "m2"]);
        // Ctrl 再点 m1：取消。
        selection.click(&scene, Some(&at(20.)), true, false);
        assert_eq!(selection.ids(), ["m2"]);
        // Shift 从锚点 m2 扩到 m3。
        selection.click(&scene, Some(&at(120.)), false, true);
        assert_eq!(selection.ids(), ["m2", "m3"], "同容器内按顺序扩选");
    }


    /// F1：条目顺序就是绘制顺序，命中按逆序查找——画在上面的先被点到。
    #[test]
    fn paint_order_is_hit_order()
    {
        let low = entry("low", 0.0, 0.0, 200.0, 200.0, HEADER, 1000, &[]);
        let high = entry("high", 50.0, 50.0, 200.0, 200.0, HEADER, 2000, &[]);
        // 调用方给的就是绘制顺序：low 先画，high 后画。
        let scene = HitScene::new(vec![low, high], None);
        assert_eq!(scene.hit(100.0, 100.0).unwrap().id, "high", "后画的先命中");
        assert_eq!(scene.hit(10.0, 10.0).unwrap().id, "low");
    }

    /// F1：同层时后画者胜（门户在组件之后 ⇒ 门户先命中），不再出现「画组件、命中门户」分叉。
    #[test]
    fn same_layer_later_block_wins_both_orders()
    {
        let component = clipped("component", Rect::new(0.0, 0.0, 120.0, 120.0), Rect::new(0.0, 0.0, 400.0, 400.0), TargetKind::Component, 60, 1000, &[]);
        let portal = clipped("portal", Rect::new(20.0, 20.0, 120.0, 120.0), Rect::new(0.0, 0.0, 400.0, 400.0), TargetKind::Portal, 60, 1000, &[]);
        let scene = HitScene::new(vec![component.clone(), portal.clone()], None);
        assert_eq!(scene.hit(60.0, 60.0).unwrap().id, "portal");
        // 焦点块（组件）被移到末尾后，命中与绘制一起变成组件在上。
        let raised = HitScene::new(vec![portal, component], Some("component"));
        assert_eq!(raised.hit(60.0, 60.0).unwrap().id, "component");
        assert_eq!(raised.focused_id(), Some("component"));
    }

    /// 越界与右/下边界：矩形外、右边界、下边界都不命中（左闭右开）。
    #[test]
    fn outside_and_right_edges_miss()
    {
        let scene = HitScene::new(vec![entry("a", 100.0, 100.0, 200.0, 150.0, HEADER, 0, &[])], None);
        assert!(scene.hit(50.0, 50.0).is_none());
        assert!(scene.hit(100.0, 100.0).is_some());
        assert!(scene.hit(299.9, 249.9).is_some());
        assert!(scene.hit(300.0, 200.0).is_none(), "右边界属于相邻格子");
        assert!(scene.hit(200.0, 250.0).is_none(), "下边界同理");
    }

    /// 描边边界：1 DIP 边框在边框盒内侧；盒内 0.5 DIP 命中，盒外 0.5 DIP 不命中。
    #[test]
    fn border_belongs_to_the_box()
    {
        let scene = HitScene::new(vec![entry("a", 100.0, 100.0, 200.0, 150.0, HEADER, 0, &[])], None);
        assert_eq!(scene.hit(100.5, 130.0).unwrap().id, "a");
        assert!(scene.hit(99.5, 130.0).is_none());
        assert_eq!(scene.hit(200.0, 100.0).unwrap().region, HitRegion::Header);
        assert_eq!(scene.hit(200.0, 127.9).unwrap().region, HitRegion::Header);
        assert_eq!(scene.hit(200.0, 128.0).unwrap().region, HitRegion::Content);
    }

    /// F2：成员按「绘制矩形 ∩ 内容框 ∩ 视口」判定——上缘半露可命中，下缘/左右被裁不可命中。
    #[test]
    fn member_clipping_covers_four_edges()
    {
        // 视口 0..400，围栏内容框 0..200（成员在 y=150..250，下缘被内容框裁到 200）。
        let viewport = Rect::new(0.0, 0.0, 400.0, 400.0);
        let content = Rect::new(0.0, 0.0, 400.0, 200.0);
        let clip = crate::native_ui::render::workspace_scene::intersect(content, viewport).unwrap();
        // 成员在内容框上方 20 DIP 处露出一半（模拟向上滚动）：可见部分是 y=0..30。
        let half_hidden = Rect::new(50.0, -20.0, 100.0, 50.0);
        let visible = crate::native_ui::render::workspace_scene::intersect(half_hidden, clip).unwrap();
        assert_eq!((visible.x, visible.y, visible.width, visible.height), (50.0, 0.0, 100.0, 30.0));
        let scene = HitScene::new(vec![clipped("fence", Rect::new(0.0, 0.0, 400.0, 200.0), viewport, TargetKind::Fence, 50, 1000, &[("t", visible)])], None);
        assert_eq!(scene.hit(60.0, 10.0).unwrap().region, HitRegion::Member("t".into()), "上缘半露仍可命中");
        assert_eq!(scene.hit(60.0, 45.0).unwrap().region, HitRegion::Content, "被裁掉的部分不算命中成员");

        // 下缘与左右被裁：可见区域之外不命中该成员。
        let bottom_cut = crate::native_ui::render::workspace_scene::intersect(Rect::new(50.0, 180.0, 100.0, 100.0), clip).unwrap();
        assert_eq!(bottom_cut.height, 20.0);
        let side_cut = crate::native_ui::render::workspace_scene::intersect(Rect::new(-40.0, 10.0, 100.0, 40.0), clip).unwrap();
        assert_eq!((side_cut.x, side_cut.width), (0.0, 60.0));
        let scene = HitScene::new(vec![clipped("fence", Rect::new(0.0, 0.0, 400.0, 200.0), viewport, TargetKind::Fence, 50, 1000, &[("bottom", bottom_cut), ("side", side_cut)])], None);
        assert_eq!(scene.hit(60.0, 195.0).unwrap().region, HitRegion::Member("bottom".into()));
        assert_eq!(scene.hit(10.0, 20.0).unwrap().region, HitRegion::Member("side".into()));
        assert!(scene.hit(60.0, 210.0).is_none(), "内容框之外的成员片段不命中");
    }

    /// F2：整块格子也要裁到视口——视口外的部分不命中。
    #[test]
    fn entry_clipped_to_viewport_never_hits_outside()
    {
        let viewport = Rect::new(0.0, 0.0, 200.0, 200.0);
        let scene = HitScene::new(vec![clipped("big", Rect::new(-50.0, 100.0, 400.0, 50.0), viewport, TargetKind::Component, 60, 0, &[])], None);
        assert!(scene.hit(10.0, 120.0).is_some(), "视口内的部分是可见的");
        assert!(scene.hit(-20.0, 120.0).is_none(), "视口左侧之外不可命中");
        assert!(scene.hit(250.0, 120.0).is_none(), "视口右侧之外不可命中");
    }

    /// DPI 缩放：物理像素先减工作区原点、再按比例换成 DIP（144 DPI、负原点工作区）。
    #[test]
    fn physical_points_scale_with_dpi()
    {
        let origin = PixelRect::new(-1920, 40, 0, 1120);
        let dpi = DpiScale::new(144);
        let scene = HitScene::new(vec![entry("a", 100.0, 100.0, 200.0, 150.0, HEADER, 0, &[])], None);
        assert_eq!(scene.hit_physical(-1770, 190, origin, dpi).unwrap().id, "a");
        assert_eq!(scene.hit_physical(-1769, 191, origin, dpi).unwrap().id, "a");
        assert!(scene.hit_physical(-1771, 190, origin, dpi).is_none());
    }

    /// 插件动作区在内容里最优先：命中它才算「点了插件声明的交互」，标题与内容其余部分不变。
    #[test]
    fn action_regions_win_inside_content()
    {
        let mut box_entry = entry("c", 0.0, 0.0, 200.0, 120.0, HEADER, 0, &[]);
        box_entry.actions = vec![("refresh".to_string(), Rect::new(20.0, 40.0, 30.0, 20.0))]; // 内容盒局部 DIP 平移后的位置。
        let scene = HitScene::new(vec![box_entry], None);
        assert_eq!(scene.hit(35.0, 50.0).unwrap().region.as_str(), "action:refresh");
        assert_eq!(scene.hit(5.0, 10.0).unwrap().region.as_str(), "header", "标题轨道仍是标题");
        assert_eq!(scene.hit(60.0, 50.0).unwrap().region.as_str(), "content", "动作区外仍是内容区");
        assert_eq!(scene.hit(35.0, 20.0).unwrap().region.as_str(), "header", "动作区不越出内容区");
    }

    /// F3：只有背景时，点击/Tab/方向键都不能把背景变成焦点。
    #[test]
    fn background_only_scene_never_focuses()
    {
        let background = clipped("workspace-background", Rect::new(0.0, 0.0, 800.0, 600.0), Rect::new(0.0, 0.0, 800.0, 600.0), TargetKind::Background, 1, i32::MIN, &[]);
        let scene = HitScene::new(vec![background], None);
        let hit = scene.hit(400.0, 300.0).expect("背景覆盖整块表面");
        assert_eq!(hit.kind, TargetKind::Background);
        assert!(scene.focus_candidates().is_empty());
        let mut focus = FocusState::default();
        focus.apply(FocusAction::Click, &scene, Some(&hit));
        assert_eq!(focus.focused_id(), None, "点背景只失焦");
        focus.apply(FocusAction::Next, &scene, None);
        assert_eq!(focus.focused_id(), None, "Tab 不选背景");
        for action in [FocusAction::Left, FocusAction::Right, FocusAction::Up, FocusAction::Down]
        {
            focus.apply(action, &scene, None);
            assert_eq!(focus.focused_id(), None, "方向键不选背景（{action:?}）");
        }
    }

    /// F3：重叠布局下 Tab 只在候选之间按阅读顺序环移，背景永远不入选。
    #[test]
    fn tab_skips_background_and_follows_reading_order()
    {
        let background = clipped("workspace-background", Rect::new(0.0, 0.0, 500.0, 500.0), Rect::new(0.0, 0.0, 500.0, 500.0), TargetKind::Background, 1, i32::MIN, &[]);
        let a = clipped("a", Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(0.0, 0.0, 500.0, 500.0), TargetKind::Fence, 50, 1000, &[]);
        let b = clipped("b", Rect::new(120.0, 0.0, 100.0, 100.0), Rect::new(0.0, 0.0, 500.0, 500.0), TargetKind::Component, 60, 0, &[]);
        let scene = HitScene::new(vec![background, a, b], None);
        assert_eq!(scene.reading_order(), vec!["a".to_string(), "b".to_string()]);
        let mut focus = FocusState::default();
        focus.apply(FocusAction::Next, &scene, None);
        assert_eq!(focus.focused_id(), Some("a"));
        focus.apply(FocusAction::Next, &scene, None);
        assert_eq!(focus.focused_id(), Some("b"));
        focus.apply(FocusAction::Next, &scene, None);
        assert_eq!(focus.focused_id(), Some("a"), "环移回到第一个");
        focus.apply(FocusAction::Previous, &scene, None);
        assert_eq!(focus.focused_id(), Some("b"));
    }

    /// F3：方向键按「方向投影重叠优先」选候选；稀疏布局里该方向没有格子就不动。
    #[test]
    fn arrows_prefer_projection_overlap_and_respect_sparse_layout()
    {
        let background = clipped("workspace-background", Rect::new(0.0, 0.0, 800.0, 600.0), Rect::new(0.0, 0.0, 800.0, 600.0), TargetKind::Background, 1, i32::MIN, &[]);
        // a 在左，右侧同一行有 b（投影重叠）、右下方有 c（更近但不同行）。
        let a = clipped("a", Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(0.0, 0.0, 800.0, 600.0), TargetKind::Fence, 50, 1000, &[]);
        let b = clipped("b", Rect::new(200.0, 10.0, 100.0, 100.0), Rect::new(0.0, 0.0, 800.0, 600.0), TargetKind::Fence, 50, 1000, &[]);
        let c = clipped("c", Rect::new(120.0, 300.0, 100.0, 100.0), Rect::new(0.0, 0.0, 800.0, 600.0), TargetKind::Component, 60, 0, &[]);
        let scene = HitScene::new(vec![background, a, b, c], None);
        let mut focus = FocusState::default();
        focus.set(Some("a".to_string()));
        focus.apply(FocusAction::Right, &scene, None);
        assert_eq!(focus.focused_id(), Some("b"), "同行候选优先于更近但错行的候选");
        focus.apply(FocusAction::Right, &scene, None);
        assert_eq!(focus.focused_id(), Some("b"), "右侧没有候选时保持不动");
        focus.apply(FocusAction::Left, &scene, None);
        assert_eq!(focus.focused_id(), Some("a"));
        // 无焦点时方向键取阅读顺序的第一个候选（不是背景）。
        let mut empty = FocusState::default();
        empty.apply(FocusAction::Down, &scene, None);
        assert_eq!(empty.focused_id(), Some("a"));
    }

    /// 焦点边框色解析：合法十六进制直接用，非法回落到强调色；报告文本与实际颜色同源。
    #[test]
    fn focus_color_parses_hex_and_reports_actual_value()
    {
        assert_eq!(focus_border_color("#ffb03a"), Color::rgba(0xFF, 0xB0, 0x3A, 0xFF));
        assert_eq!(focus_border_color("#FFB03A").to_hex_rgb(), "#FFB03A");
        assert_eq!(focus_border_color("not-a-color"), Color::rgba(0x25, 0x63, 0xEB, 0xFF));
        assert_eq!(focus_border_color("").to_hex_rgb(), "#2563EB");
    }

    /// 造一个只含围栏的快照；`projection` 给出 (源屏, 投影矩形) 用于生效矩形用例。
    fn snapshot_with(fences: &[(&str, f64, f64, Option<(&str, f64, f64)>)]) -> crate::contracts::WorkspaceSnapshot
    {
        let fences: Vec<serde_json::Value> = fences
            .iter()
            .enumerate()
            .map(|(index, (monitor, x, y, projection))| {
                let mut value = serde_json::json!({
                    "id": format!("f-{index}"), "title": "围栏", "monitorId": monitor,
                    "bounds": {"left": x, "top": y, "width": 200.0, "height": 160.0},
                    "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": false,
                    "lastExpandedHeight": 160.0, "zIndex": 1
                });
                if let Some((target, px, py)) = projection
                {
                    value["projectionMonitorId"] = serde_json::json!(target);
                    value["projectionBounds"] = serde_json::json!({"left": px, "top": py, "width": 200.0, "height": 160.0});
                }
                value
            })
            .collect();
        serde_json::from_value(serde_json::json!({"schemaVersion": 1, "revision": 1, "fences": fences, "unclassifiedItems": []})).unwrap()
    }

    fn geometry_1080() -> HostGeometry
    {
        HostGeometry::for_work_area(PixelRect::new(0, 0, 1920, 1080), DpiScale::new(96))
    }

    fn plan(scene: &crate::contracts::WorkspaceSnapshot, runtime: &[&str]) -> Vec<ScreenPlan>
    {
        plan_with_primary(scene, runtime, runtime[0])
    }

    fn plan_with_primary(scene: &crate::contracts::WorkspaceSnapshot, runtime: &[&str], primary: &str) -> Vec<ScreenPlan>
    {
        let ids: Vec<String> = runtime.iter().map(|id| id.to_string()).collect();
        plan_topology(scene, &ids, primary, |_| geometry_1080())
    }

    /// 单屏 + 身份匹配：直接用，无需别名。
    #[test]
    fn topology_single_screen_matched()
    {
        let scene = snapshot_with(&[("\\\\.\\DISPLAY1", 10.0, 10.0, None)]);
        let plans = plan(&scene, &["\\\\.\\DISPLAY1"]);
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].source_id.as_deref(), Some("\\\\.\\DISPLAY1"));
        assert!(plans[0].verifiable);
        assert!(plans[0].note.is_none());
    }

    /// 单屏 + 唯一来源 + 生效矩形放得下：允许别名并写明映射。

    /// 单屏 + 多个来源屏：歧义，拒绝（不得按对象数量挑一屏）。

    /// 合法空屏（快照里没有任何持久对象）：拒绝，不用样例冒充真实布局。

    /// 单屏 + 唯一来源，但**生效矩形**（投影矩形）超出表面：拒绝。

    /// 两块运行屏都查不到自己的源、只有旧源 A：两屏都不可验，且不得把同一布局投两次。
    #[test]
    fn topology_two_unknown_screens_never_share_one_source()
    {
        let scene = snapshot_with(&[("\\\\.\\DISPLAY1", 0.0, 0.0, None)]);
        let plans = plan(&scene, &["\\\\.\\DISPLAY6", "\\\\.\\DISPLAY7"]);
        assert_eq!(plans.len(), 2);
        for screen in &plans
        {
            assert!(!screen.verifiable, "多屏活动拓扑下不做别名");
            assert!(screen.source_id.is_none(), "不匹配的屏不得拿到别的屏布局");
        }
        // 同一个来源屏不得出现两次。
        let mut used: Vec<&str> = plans.iter().filter_map(|screen| screen.source_id.as_deref()).collect();
        used.sort_unstable();
        let before = used.len();
        used.dedup();
        assert_eq!(before, used.len(), "来源屏不得重复映射");
    }

    /// A 仍活动、B 是合法空屏：B 不得取 A 的布局。
    #[test]
    fn topology_matched_screen_does_not_leak_to_empty_screen()
    {
        let scene = snapshot_with(&[("\\\\.\\DISPLAY1", 0.0, 0.0, None)]);
        let plans = plan(&scene, &["\\\\.\\DISPLAY1", "\\\\.\\DISPLAY2"]);
        assert_eq!(plans[0].source_id.as_deref(), Some("\\\\.\\DISPLAY1"));
        assert!(plans[0].verifiable);
        assert!(plans[1].source_id.is_none(), "合法空屏不得借用 A");
        assert!(!plans[1].verifiable);
    }

    /// F3（t35）：本机单屏直配 DISPLAY1 → DISPLAY1 用测试锁定，避免以后改动弄坏直配分支。
    #[test]
    fn topology_direct_match_is_locked()
    {
        let scene = snapshot_with(&[("\\\\.\\DISPLAY1", 0.0, 0.0, None)]);
        let plans = plan_with_primary(&scene, &["\\\\.\\DISPLAY1"], "\\\\.\\DISPLAY1");
        assert_eq!(plans.len(), 1);
        assert_eq!(plans[0].source_id.as_deref(), Some("\\\\.\\DISPLAY1"), "身份相同必须直接配");
        assert!(plans[0].verifiable);
        assert_eq!(plans[0].effective_targets, 1, "过滤后目标仍在自己的屏上");
        assert!(plans[0].note.is_none());
    }

    /// F2（t35）：持久 A、投射 C、运行 C —— 前端投射过滤只会投到主屏，C 不能宣称可验。

    /// F1（t35）：枚举一致才进入判定；不一致时描述不同（判定在调用侧默认拒绝）。
    #[test]
    fn topology_enumeration_consistency()
    {
        let a = vec!["\\\\.\\DISPLAY1 @ 0,0,2560x1400 dpi96".to_string()];
        assert!(topology_consistent(&a, &a.clone()), "完全相同的两次枚举应一致");
        let changed_work = vec!["\\\\.\\DISPLAY1 @ 0,0,1920x1080 dpi96".to_string()];
        assert!(!topology_consistent(&a, &changed_work), "工作区变化必须判不一致");
        let changed_id = vec!["\\\\.\\DISPLAY6 @ 0,0,2560x1400 dpi96".to_string()];
        assert!(!topology_consistent(&a, &changed_id), "身份变化必须判不一致");
        let extra = vec!["\\\\.\\DISPLAY1 @ 0,0,2560x1400 dpi96".to_string(), "\\\\.\\DISPLAY2 @ 2560,0,2560x1400 dpi96".to_string()];
        assert!(!topology_consistent(&a, &extra), "屏数量变化必须判不一致");
        assert!(!topology_consistent(&a, &[]), "空拓扑必须判不一致");
    }

    /// F4-a：空拓扑不算一致成功；拓扑不一致或各屏目标为 0 一律不可验（正向导出，默认 false）。
    #[test]
    fn verifiable_is_derived_positively()
    {
        let ok_plan = vec![ScreenPlan { runtime_id: "C".into(), source_id: Some("C".into()), verifiable: true, effective_targets: 1, note: None }];
        let unmatched = vec![ScreenPlan { runtime_id: "D".into(), source_id: None, verifiable: false, effective_targets: 0, note: Some("多屏不别名".into()) }];
        assert!(!derive_verifiable(true, true, &[], &[]), "空拓扑 [] == [] 不算一致成功");
        assert!(!derive_verifiable(false, false, &ok_plan, &[1]), "拓扑不一致必须不可验");
        assert!(!derive_verifiable(true, false, &[], &[]), "无计划必须不可验");
        assert!(!derive_verifiable(true, false, &ok_plan, &[0]), "目标为 0（只剩背景）必须不可验");
        assert!(!derive_verifiable(true, false, &unmatched, &[0]), "有屏无可验来源必须不可验");
        assert!(derive_verifiable(true, false, &ok_plan, &[1]), "四条件齐备才可验");
    }

    /// F4-a 接线：宿主实际建窗是 C+D，而计划只认得 C —— 绘制前就应拒绝整轮，不是等遇到 D 再清。
    #[test]
    fn dual_host_topology_with_single_known_source_is_rejected_upfront()
    {
        let scene = snapshot_with(&[("\\\\.\\DISPLAY1", 0.0, 0.0, None)]);
        let plans = plan_with_primary(&scene, &["\\\\.\\DISPLAY1", "\\\\.\\DISPLAY6"], "\\\\.\\DISPLAY1");
        assert_eq!(plans.len(), 2);
        assert!(plans[0].verifiable, "已知屏本身有来源");
        assert!(!plans[1].verifiable, "未知屏在多屏拓扑下不别名");
        assert!(plans[1].source_id.is_none());
        // 聚合结论必须在绘制前由这两块屏共同导出：任一屏不可验 → 整轮不可验。
        assert!(!derive_verifiable(true, false, &plans, &[1, 0]));
    }

    /// 身份精确匹配是唯一绘制路径：匹配屏 source_id == runtime_id，且真有非背景目标。
    #[test]
    fn identity_match_is_the_only_draw_path()
    {
        let scene = snapshot_with(&[("\\\\.\\DISPLAY1", 20.0, 30.0, None)]);
        let identity = identity_scene(&scene);
        let active = ["\\\\.\\DISPLAY1".to_string()];
        let plans = plan_topology(&identity, &active, "\\\\.\\DISPLAY1", |_| geometry_1080());
        assert_eq!(plans[0].source_id.as_deref(), Some("\\\\.\\DISPLAY1"));
        assert!(plans[0].verifiable);
        assert_eq!(plans[0].effective_targets, 1);
        assert_eq!(screen_target_count(&identity, &ApplicationPreferences::default(), "\\\\.\\DISPLAY1", geometry_1080()), 1);
        assert!(derive_verifiable(true, false, &plans, &[1]));
    }

    /// 身份不匹配即拒绝：没有别名、没有投射，原因写明「别名未启用」。
    #[test]
    fn identity_mismatch_is_rejected_without_alias()
    {
        // 快照里对象在 A，运行屏是 C（A 已断开，也没有任何投射可用）。
        let scene = snapshot_with(&[("\\\\.\\DISPLAY1", 20.0, 30.0, None)]);
        let identity = identity_scene(&scene);
        let active = ["\\\\.\\DISPLAY6".to_string()];
        let plans = plan_topology(&identity, &active, "\\\\.\\DISPLAY6", |_| geometry_1080());
        assert!(plans[0].source_id.is_none(), "身份不匹配不得绘制");
        assert!(!plans[0].verifiable);
        assert_eq!(plans[0].effective_targets, 0);
        let note = plans[0].note.clone().unwrap_or_default();
        assert!(note.contains("别名未启用"), "原因要写明诊断期不提供别名：{note}");
        assert_eq!(screen_target_count(&identity, &ApplicationPreferences::default(), "\\\\.\\DISPLAY6", geometry_1080()), 0);
        assert!(!derive_verifiable(true, false, &plans, &[0]));
    }

    /// 身份场景会清空历史投射：别的屏的对象不会串到本屏，也不影响本屏计数。
    #[test]
    fn identity_scene_clears_projection_and_never_leaks()
    {
        let scene = snapshot_with(&[("\\\\.\\DISPLAY1", 10.0, 10.0, Some(("\\\\.\\DISPLAY6", 10.0, 10.0)))]);
        let identity = identity_scene(&scene);
        assert!(identity.fences[0].projection_monitor_id.is_none(), "投射字段必须清空");
        let prefs = ApplicationPreferences::default();
        assert_eq!(screen_target_count(&identity, &prefs, "\\\\.\\DISPLAY1", geometry_1080()), 1);
        assert_eq!(screen_target_count(&identity, &prefs, "\\\\.\\DISPLAY6", geometry_1080()), 0, "另一块屏不能拿到它");
    }

    /// F2：成员跨内容右缘但仍在格子外框内——跨出部分不可命中，未跨部分可命中。
    #[test]
    fn member_crossing_content_right_edge_hits_only_inside_content()
    {
        // 围栏外框 0..400，内容框只到 x=300；成员 250..350 跨过内容右缘。
        let fence_rect = Rect::new(0.0, 0.0, 400.0, 200.0);
        let viewport = Rect::new(0.0, 0.0, 800.0, 600.0);
        let content = Rect::new(0.0, 0.0, 300.0, 200.0);
        let clip = crate::native_ui::render::workspace_scene::intersect(content, viewport).unwrap();
        let member = Rect::new(250.0, 40.0, 100.0, 40.0);
        let visible = crate::native_ui::render::workspace_scene::intersect(member, clip).unwrap();
        assert_eq!((visible.x, visible.width), (250.0, 50.0), "可见部分只到内容右缘");
        let scene = HitScene::new(vec![clipped("fence", fence_rect, viewport, TargetKind::Fence, 50, 1000, &[("m", visible)])], None);
        // 正例：内容框内的部分命中成员。
        assert_eq!(scene.hit(260.0, 60.0).unwrap().region, HitRegion::Member("m".into()));
        assert_eq!(scene.hit(299.0, 60.0).unwrap().region, HitRegion::Member("m".into()));
        // 反例：跨出内容右缘、但仍在格子外框内的部分只命中格子内容区。
        let outside = scene.hit(320.0, 60.0).expect("仍在格子外框内");
        assert_eq!(outside.id, "fence");
        assert_eq!(outside.region, HitRegion::Content, "跨出内容右缘的部分不得命中成员");
        assert!(scene.hit(360.0, 60.0).is_some(), "成员之外的格子内容区仍可命中");
    }

    /// F5：脚本点必须一个在视口内（命中背景）、一个在视口外（无命中），标签与判定一致。
    #[test]
    fn plan_generates_in_viewport_background_and_true_outside_point()
    {
        let viewport = Rect::new(0.0, 0.0, 800.0, 600.0);
        let background = clipped("workspace-background", viewport, viewport, TargetKind::Background, 1, i32::MIN, &[]);
        let fence = clipped("fence", Rect::new(0.0, 0.0, 300.0, 200.0), viewport, TargetKind::Fence, 50, 1000, &[]);
        let entries = vec![background, fence];
        let plan = plan_for(&entries, 800.0, 600.0);
        let scene = HitScene::new(entries, None);
        let blank = plan.iter().find(|step| step.label.contains("屏内空白")).and_then(|step| step.point).expect("必须生成屏内空白点");
        assert!(blank.0 > 0.0 && blank.1 > 0.0 && blank.0 < 800.0 && blank.1 < 600.0, "空白点必须在视口内：{blank:?}");
        assert_eq!(scene.hit(blank.0, blank.1).map(|hit| hit.kind), Some(TargetKind::Background), "屏内空白点应命中背景");
        let outside = plan.iter().find(|step| step.label.contains("工作区外")).and_then(|step| step.point).expect("必须生成越界点");
        assert!(outside.0 < 0.0 || outside.1 < 0.0 || outside.0 >= 800.0 || outside.1 >= 600.0, "越界点必须在视口外：{outside:?}");
        assert!(scene.hit(outside.0, outside.1).is_none(), "越界点不应命中任何东西");
    }
}

/// 真实快照为空时使用的样例布局（只用于演示同一条命中/焦点路径，不写入任何文件）。
fn sample_scene(monitor_id: &str) -> crate::contracts::WorkspaceSnapshot
{
    let fence = |id: &str, x: f64, y: f64, w: f64, h: f64, z: u32, members: Vec<&str>, title: &str| {
        serde_json::json!({
            "id": id, "title": title, "monitorId": monitor_id,
            "bounds": {"left": x, "top": y, "width": w, "height": h},
            "members": members, "layoutMode": "tile", "scrollTop": 0,
            "collapsed": false, "lastExpandedHeight": h, "zIndex": z
        })
    };
    serde_json::from_value(serde_json::json!({
        "schemaVersion": 1,
        "revision": 0,
        "fences": [
            fence("sample-fence-a", 60.0, 60.0, 360.0, 280.0, 1, vec!["a1", "a2", "a3", "a4"], "样例围栏 A"),
            fence("sample-fence-b", 460.0, 60.0, 240.0, 280.0, 2, vec!["b1", "b2"], "样例围栏 B"),
            fence("sample-fence-c", 60.0, 380.0, 360.0, 200.0, 3, vec![], "样例围栏 C")
        ],
        "unclassifiedItems": [
            {"stableReference": "sample-item-1", "monitorId": monitor_id, "position": {"left": 500.0, "top": 380.0}, "zIndex": 0},
            {"stableReference": "sample-item-2", "monitorId": monitor_id, "position": {"left": 620.0, "top": 380.0}, "zIndex": 0}
        ]
    })).expect("内置样例必须可反序列化")
}

/// 诊断脚本的一步。
#[derive(Clone)]
struct Step
{
    action: FocusAction,
    /// 光标点（工作区局部 DIP）；键盘操作为 None。
    point: Option<(f32, f32)>,
    label: &'static str,
}

/// 一步的可核对日志。
#[derive(Clone, Debug, serde::Serialize)]
pub struct StepLog
{
    pub step: usize,
    pub monitor: String,
    pub action: String,
    pub point: Option<String>,
    pub hit: String,
    pub region: String,
    pub focus_before: Option<String>,
    pub focus_after: Option<String>,
    pub focus_changed: bool,
}

/// 命中与焦点诊断的完整结果。
#[derive(Clone, Debug, serde::Serialize)]
pub struct InputReport
{
    pub demo: super::host::DemoReport,
    /// 命中场景来自已保存快照还是内置样例（真实快照为空时用样例，日志里会注明）。
    pub source: String,
    /// 本轮结果能否当作「该运行屏真实布局」的证据（别名被拒时为 false）。
    pub verifiable: bool,
    /// 全局拓扑决策：每块活动屏用哪个来源屏、是否可验、原因。
    pub screens: Vec<ScreenPlan>,
    /// 枚举一（DPI 感知设置之前）的拓扑描述。
    pub topology_before: Vec<String>,
    /// 枚举二（DPI 感知生效后）的拓扑描述。
    pub topology_after: Vec<String>,
    /// 两次枚举是否一致；不一致时全部判定不可验、不绘制。
    pub topology_consistent: bool,
    /// 实际用于焦点边框的颜色（与绘制同一个值）。
    pub focus_border: String,
    pub notes: Vec<String>,
    pub fingerprint_before: Fingerprint,
    pub fingerprint_after: Fingerprint,
    pub fingerprint_unchanged: bool,
    pub steps: Vec<StepLog>,
    pub unverified: Vec<String>,
}

/// 布局/偏好指纹（只读散列）。
#[derive(Clone, Debug, serde::Serialize)]
pub struct Fingerprint
{
    pub layout: String,
    pub settings: String,
}

/// 一块活动屏的诊断决策：用哪个快照屏做来源、结果是否可验、原因。
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct ScreenPlan
{
    pub runtime_id: String,
    /// `None` 表示这块屏不绘制（身份不匹配且不允许别名）。
    pub source_id: Option<String>,
    /// 本轮该屏的结果能否当作「真实布局」的证据。
    pub verifiable: bool,
    /// 按前端投射过滤后，真正会落在这块屏上的对象数（0 表示这屏实际是空的）。
    pub effective_targets: usize,
    pub note: Option<String>,
}

/// 把一次枚举压成可比的描述（身份 + 工作区 + DPI），用于拓扑与几何变化比对。
pub fn describe_topology(monitors: &[crate::contracts::DesktopHostMonitor]) -> Vec<String>
{
    let mut described: Vec<String> = monitors
        .iter()
        .map(|monitor| format!("{} @ {},{},{}x{} dpi{}", monitor.id, monitor.work_x, monitor.work_y, monitor.work_width, monitor.work_height, monitor.dpi))
        .collect();
    described.sort();
    described
}

/// 两次拓扑描述是否一致（集合与每项都相同）。
pub fn topology_consistent(before: &[String], after: &[String]) -> bool
{
    before == after
}

/// 该屏自己持久持有的对象数（只算围栏/组件/门户，保持原有筛选口径）。
fn owns_count(s: &crate::contracts::WorkspaceSnapshot, monitor: &str) -> usize
{
    s.fences.iter().filter(|f| f.monitor_id == monitor).count() + s.components.iter().filter(|c| c.monitor_id == monitor).count() + s.folder_portals.iter().filter(|p| p.monitor_id == monitor).count()
}

/// 全局拓扑决策：**只认「运行屏身份 == 持久屏身份」这一条路径**。诊断期不提供跨屏别名。
///
/// 身份匹配 → 用该屏自己的持久对象绘制（`source_id == runtime_id`）；
/// 不匹配 → `source_id = None`、`verifiable = false`、不绘制，原因写明「别名未启用」。
/// 因此来源键与绘制键恒等，不存在「按 A 计数、按 C 筛选」这类分歧。
pub fn plan_topology(s: &crate::contracts::WorkspaceSnapshot, runtime_ids: &[String], primary_id: &str, geometry_of: impl Fn(&str) -> crate::native_ui::render::geometry::HostGeometry) -> Vec<ScreenPlan>
{
    let _ = primary_id;
    let mut plans: Vec<ScreenPlan> = Vec::new();
    for runtime_id in runtime_ids
    {
        let targets = owns_count(s, runtime_id);
        if targets > 0
        {
            // 适配仍要看这块宿主自己的几何：矩形放不进本屏表面就判不可验。
            let geometry = geometry_of(runtime_id);
            let (width, height) = geometry.dip_size();
            let fits = |rect: &crate::contracts::WorkspaceRect| rect.left >= 0. && rect.top >= 0. && rect.left + rect.width <= f64::from(width) + 0.5 && rect.top + rect.height <= f64::from(height) + 0.5;
            let all_fit = s.fences.iter().filter(|f| f.monitor_id == *runtime_id).all(|f| fits(&f.bounds))
                && s.components.iter().filter(|c| c.monitor_id == *runtime_id).all(|c| fits(&c.bounds))
                && s.folder_portals.iter().filter(|p| p.monitor_id == *runtime_id).all(|p| fits(&p.bounds));
            if !all_fit
            {
                plans.push(ScreenPlan { runtime_id: runtime_id.clone(), source_id: None, verifiable: false, effective_targets: 0, note: Some(format!("运行屏 {runtime_id} 的持久对象放不进本屏 {width}x{height} DIP 表面，本轮不可验")) });
                continue;
            }
            plans.push(ScreenPlan { runtime_id: runtime_id.clone(), source_id: Some(runtime_id.clone()), verifiable: true, effective_targets: targets, note: None });
        }
        else
        {
            plans.push(ScreenPlan { runtime_id: runtime_id.clone(), source_id: None, verifiable: false, effective_targets: 0, note: Some(format!("屏身份不匹配，别名未启用：运行屏 {runtime_id} 在快照里没有持久对象（诊断期不提供跨屏别名，不绘制、不可验）")) });
        }
    }
    plans
}

/// 从一屏的命中条目录出诊断脚本：所有点都从真实矩形与视口推出，不写死坐标。
fn plan_for(entries: &[HitEntry], width: f32, height: f32) -> Vec<Step>
{
    let sorted: Vec<&HitEntry> = {
        let mut list: Vec<&HitEntry> = entries.iter().filter(|entry| entry.kind != TargetKind::Background).collect();
        list.sort_by(|a, b| a.rect.y.total_cmp(&b.rect.y).then(a.rect.x.total_cmp(&b.rect.x)));
        list
    };
    let center = |entry: &HitEntry| (entry.rect.x + entry.rect.width / 2.0, entry.rect.y + entry.rect.height / 2.0);
    let header_point = |entry: &HitEntry| (entry.rect.x + 8.0, entry.rect.y + entry.header.max(1.0) / 2.0);
    let mut steps: Vec<Step> = Vec::new();
    if let Some(first) = sorted.first()
    {
        steps.push(Step { action: FocusAction::Click, point: Some(center(first)), label: "点击第一个格子中心" });
        if first.header > 0.0
        {
            steps.push(Step { action: FocusAction::Click, point: Some(header_point(first)), label: "点击同一格子标题栏" });
        }
        if let Some((_, rect)) = first.members.first()
        {
            steps.push(Step { action: FocusAction::Click, point: Some((rect.x + rect.width / 2.0, rect.y + rect.height / 2.0)), label: "点击内容区第一个成员" });
        }
        // 屏内空白：在视口内逐点找一个不属于任何格子的位置，命中结果必须是 workspace-background。
        let mut blank: Option<(f32, f32)> = None;
        for step in 0..64
        {
            let x = 12.0 + (step % 8) as f32 * ((width - 24.0).max(1.0) / 8.0);
            let y = 12.0 + (step / 8) as f32 * ((height - 24.0).max(1.0) / 8.0);
            if x <= 0.0 || y <= 0.0 || x >= width || y >= height
            {
                continue;
            }
            if !entries.iter().any(|entry| entry.kind != TargetKind::Background && entry.visible().is_some_and(|visible| visible.contains(x, y)))
            {
                blank = Some((x, y));
                break;
            }
        }
        steps.push(Step { action: FocusAction::Click, point: blank, label: "点屏内空白（应命中背景并失焦）" });
        if let Some(second) = sorted.get(1).or_else(|| sorted.first())
        {
            steps.push(Step { action: FocusAction::Click, point: Some(center(second)), label: "点击第二个格子中心" });
        }
        steps.push(Step { action: FocusAction::Next, point: None, label: "Tab 到下一个" });
        steps.push(Step { action: FocusAction::Next, point: None, label: "Tab 到下一个" });
        steps.push(Step { action: FocusAction::Previous, point: None, label: "Shift+Tab 回上一个" });
        steps.push(Step { action: FocusAction::Right, point: None, label: "方向键右" });
        steps.push(Step { action: FocusAction::Down, point: None, label: "方向键下" });
        steps.push(Step { action: FocusAction::Click, point: Some((-40.0, -40.0)), label: "点工作区外（负坐标，应无命中）" });
        // 最后停在第一个围栏上：保持态能直接看到焦点边框。
        if let Some(fence) = sorted.iter().find(|entry| entry.kind == TargetKind::Fence)
        {
            steps.push(Step { action: FocusAction::Click, point: Some(center(fence)), label: "点击围栏（保持焦点态）" });
            steps.push(Step { action: FocusAction::Click, point: Some(center(fence)), label: "保持焦点态" });
        }
    }
    steps
}

/// 身份场景：清空全部投射字段，保证「一块屏只画它自己的持久对象」。
///
/// 诊断期不投射（正式协调会把断开屏的内容投到主屏，那是正式行为，不在本诊断覆盖范围）；
/// 这样来源键与绘制键恒等，不会再出现「计数按 A、筛选按 C」这类分歧。
pub fn identity_scene(s: &crate::contracts::WorkspaceSnapshot) -> crate::contracts::WorkspaceSnapshot
{
    let mut scene = s.clone();
    for fence in &mut scene.fences
    {
        fence.projection_monitor_id = None;
        fence.projection_bounds = None;
    }
    for component in &mut scene.components
    {
        component.projection_monitor_id = None;
        component.projection_bounds = None;
    }
    for item in &mut scene.unclassified_items
    {
        item.projection_monitor_id = None;
        item.projection_position = None;
    }
    scene
}

/// 这一屏在有效场景里到底有多少个**非背景**可命中目标（= 真会画出且能点到的图元数）。
///
/// 判定、绘制、命中都用同一份有效场景，所以这里数出来的就是屏幕上的实际内容；
/// 返回 0 表示「过滤后只剩背景」，该屏不可验、不绘制。
pub fn screen_target_count(scene: &crate::contracts::WorkspaceSnapshot, prefs: &crate::contracts::settings::ApplicationPreferences, monitor_id: &str, geometry: crate::native_ui::render::geometry::HostGeometry) -> usize
{
    crate::native_ui::render::workspace_scene::scene_hits(scene, prefs, monitor_id, geometry, None, None, &crate::native_ui::render::ui_params::UiParams::load(prefs)).iter().filter(|entry| entry.kind != super::input::TargetKind::Background).count()
}

/// 可验结论只由「确认状态」正向导出：默认 false，只有全部条件成立才为 true。
pub fn derive_verifiable(topology_consistent: bool, topology_empty: bool, plans: &[ScreenPlan], targets: &[usize]) -> bool
{
    if !topology_consistent || topology_empty || plans.is_empty() || targets.len() != plans.len()
    {
        return false;
    }
    plans.iter().all(|plan| plan.source_id.is_some() && plan.verifiable) && targets.iter().all(|count| *count > 0)
}

/// 跑一次命中与焦点诊断：真实快照 + 真实表面，脚本驱动，日志逐条可核对。
///
/// 拓扑只有一个事实来源：宿主在 DPI 生效后建窗用的那份监视器列表（由 `run_scene_steps` 逐屏传入）。
/// 诊断期**只画身份精确匹配的屏**（不提供跨屏别名、不做投射）；任何不确定都失败关闭。
pub fn run_input() -> Result<InputReport>
{
    use crate::native_ui::render::workspace_scene::{draw_with_focus_content_thumbs_plugins_selected, focus_border_hex, layout_fingerprint, read_scene, scene_hits};
    let (snapshot, prefs) = read_scene()?;
    let has_items = |s: &crate::contracts::WorkspaceSnapshot| !s.fences.is_empty() || !s.components.is_empty() || !s.folder_portals.is_empty() || !s.unclassified_items.is_empty();
    let mut notes: Vec<String> = Vec::new();
    let source;
    let sample;
    let scene = if has_items(&snapshot)
    {
        source = "snapshot".to_string();
        &snapshot
    }
    else
    {
        source = "sample".to_string();
        notes.push("已保存的工作区快照里没有任何格子，改用内置样例（不写盘，仅内存）演示同一条命中/焦点路径".to_string());
        sample = sample_scene("__sample__");
        &sample
    };
    let fingerprint_before = {
        let (layout, settings) = layout_fingerprint()?;
        Fingerprint { layout, settings }
    };

    // 宿主实际建窗的拓扑与每块屏自己的几何（唯一事实）；step 0 只记录、不绘制。
    let observed: std::cell::RefCell<std::collections::BTreeMap<String, String>> = std::cell::RefCell::new(std::collections::BTreeMap::new());
    let geometry_map: std::cell::RefCell<std::collections::HashMap<String, crate::native_ui::render::geometry::HostGeometry>> = std::cell::RefCell::new(std::collections::HashMap::new());
    let confirmed_cell: std::cell::RefCell<Option<Confirmed>> = std::cell::RefCell::new(None);
    let topology_at_confirm: std::cell::RefCell<Vec<String>> = std::cell::RefCell::new(Vec::new());
    let frame_failed = std::cell::Cell::new(false);
    let geometry_changed = std::cell::Cell::new(false);
    let notes_cell = std::cell::RefCell::new(Vec::<String>::new());
    let mut focus = FocusState::default();
    let mut logs: Vec<StepLog> = Vec::new();
    let mut plans: std::collections::HashMap<String, Vec<Step>> = std::collections::HashMap::new();
    let step_count = 12usize; // 10 个交互步骤 + 围栏焦点 + 保持一帧用于取证

    let demo = super::host::run_scene_steps(
        |step, geometry, monitor, index, _family| {
            let monitor_id = monitor.id.clone();
            // 记录这块宿主自己的几何与身份；后续任何一帧的几何变化都判不可验。
            {
                let description = describe_topology(std::slice::from_ref(monitor)).pop().unwrap_or_default();
                let mut observed = observed.borrow_mut();
                match observed.get(&monitor_id)
                {
                    Some(previous) if *previous != description => geometry_changed.set(true),
                    _ => {}
                }
                observed.insert(monitor_id.clone(), description);
                let mut geometries = geometry_map.borrow_mut();
                match geometries.get(&monitor_id)
                {
                    Some(previous) if *previous != geometry => geometry_changed.set(true),
                    _ => {}
                }
                geometries.insert(monitor_id.clone(), geometry);
            }
            if step == 0
            {
                return DrawList::new();
            }

            // 第一帧之后：用宿主实际建窗拓扑确认一次；失败/为空 → 永久不可验、空绘制。
            if confirmed_cell.borrow().is_none()
            {
                let topology: Vec<String> = {
                    let observed = observed.borrow();
                    let mut values: Vec<String> = observed.values().cloned().collect();
                    values.sort();
                    values
                };
                let ids: Vec<String> = { geometry_map.borrow().keys().cloned().collect() };
                if topology.is_empty() || ids.is_empty()
                {
                    notes_cell.borrow_mut().push("宿主未提供任何建窗拓扑（零屏或无帧），拓扑确认失败：不可验、不绘制".to_string());
                    *confirmed_cell.borrow_mut() = Some(Confirmed { effective: scene.clone(), plans: Vec::new(), verifiable: false, topology: topology.clone() });
                    *topology_at_confirm.borrow_mut() = topology;
                }
                else
                {
                    // 身份精确匹配的唯一场景：清空投射，一块屏只画自己的对象。
                    let mut identity = identity_scene(scene);
                    if source == "sample"
                    {
                        let primary = ids.first().cloned().unwrap_or_default();
                        for fence in &mut identity.fences
                        {
                            fence.monitor_id = primary.clone();
                        }
                        for item in &mut identity.unclassified_items
                        {
                            item.monitor_id = primary.clone();
                        }
                    }
                    let geometries = geometry_map.borrow();
                    let plans_raw = plan_topology(&identity, &ids, "", |id| *geometries.get(id).unwrap_or(&geometry));
                    drop(geometries);
                    let targets: Vec<usize> = plans_raw.iter().map(|plan| match &plan.source_id
                    {
                        Some(_) => screen_target_count(&identity, &prefs, &plan.runtime_id, *geometry_map.borrow().get(&plan.runtime_id).unwrap_or(&geometry)),
                        None => 0,
                    }).collect();
                    let consistent = topology.len() == ids.len();
                    let verifiable = derive_verifiable(consistent, topology.is_empty(), &plans_raw, &targets) && source != "sample";
                    if !verifiable
                    {
                        notes_cell.borrow_mut().push(format!("身份匹配确认失败（拓扑 {:?}、各屏目标数 {:?}、来源 {:?}）：不可验、不绘制", topology, targets, plans_raw));
                    }
                    *topology_at_confirm.borrow_mut() = topology.clone();
                    *confirmed_cell.borrow_mut() = Some(Confirmed { effective: identity, plans: plans_raw, verifiable, topology });
                }
            }
            let confirmed_ref = confirmed_cell.borrow();
            let Some(confirmed_now) = confirmed_ref.as_ref() else { return DrawList::new() };
            if !confirmed_now.verifiable() || geometry_changed.get()
            {
                return DrawList::new();
            }
            // 后置自证：先构建最终绘制列表，再由它决定可验；空帧把最终结论置 false。
            let effective = &confirmed_now.effective;
            let Some(screen) = confirmed_now.plans.iter().find(|plan| plan.runtime_id == monitor_id).cloned() else { return DrawList::new() };
            let Some(_source_id) = screen.source_id.clone() else
            {
                if let Some(note) = &screen.note
                {
                    let mut notes = notes_cell.borrow_mut();
                    if !notes.contains(note)
                    {
                        notes.push(note.clone());
                    }
                }
                return DrawList::new();
            };
            // 绘制键恒等：按运行屏 id 取条目（身份场景里没有投射，不会串屏）。
            let entries = scene_hits(effective, &prefs, &monitor_id, geometry, focus.focused_id(), None, &crate::native_ui::render::ui_params::UiParams::load(&prefs));
            if entries.iter().filter(|entry| entry.kind != TargetKind::Background).count() == 0
            {
                frame_failed.set(true);
                return DrawList::new();
            }
            let (dip_width, dip_height) = geometry.dip_size();
            let plan = plans.entry(monitor_id.clone()).or_insert_with(|| plan_for(&entries, dip_width, dip_height)).clone();
            if index == 0
            {
                let current = HitScene::new(entries, focus.focused_id());
                let step_now = plan.get(step % plan.len().max(1));
                let (action, point, label) = match step_now
                {
                    Some(step) => (step.action, step.point, step.label),
                    None => (FocusAction::Click, None, "无脚本"),
                };
                let hit = point.and_then(|(x, y)| current.hit(x, y));
                let before = focus.focused_id().map(str::to_string);
                let change = focus.apply(action, &current, hit.as_ref());
                logs.push(StepLog {
                    step,
                    monitor: monitor_id.clone(),
                    action: format!("{}（{label}）", action.as_str()),
                    point: point.map(|(x, y)| format!("({x:.1},{y:.1})")),
                    hit: hit.as_ref().map(|hit| format!("{}:{}", hit.kind.as_str(), hit.id)).unwrap_or_else(|| "无".to_string()),
                    region: hit.as_ref().map(|hit| hit.region.as_str()).unwrap_or_else(|| "-".to_string()),
                    focus_before: before,
                    focus_after: focus.focused_id().map(str::to_string),
                    focus_changed: change.is_some(),
                });
            }
            draw_with_focus_content_thumbs_plugins_selected(effective, &prefs, &monitor_id, geometry, focus.focused_id(), None, None, None, &[], None, &mut Default::default(), std::time::Instant::now())
        },
        step_count,
        std::time::Duration::from_millis(std::env::var("DESKTOP_NATIVE_INPUT_HOLD_MS").ok().and_then(|value| value.parse().ok()).unwrap_or(320)),
    )?;

    let confirmed = confirmed_cell.into_inner();
    let topology_at_confirm = topology_at_confirm.into_inner();
    let topology_final: Vec<String> = {
        let observed = observed.borrow();
        let mut values: Vec<String> = observed.values().cloned().collect();
        values.sort();
        values
    };
    let consistent = !topology_final.is_empty() && topology_at_confirm == topology_final;
    let mut notes = notes;
    notes.extend(notes_cell.into_inner());
    if geometry_changed.get()
    {
        notes.push("运行中观察到 DPI/工作区变化：诊断只认证启动时冻结的拓扑，本轮判不可验".to_string());
    }
    if frame_failed.get()
    {
        notes.push("某一帧过滤后只剩背景：后置自证失败，最终结论判不可验".to_string());
    }
    let fingerprint_after = {
        let (layout, settings) = layout_fingerprint()?;
        Fingerprint { layout, settings }
    };
    let fingerprint_unchanged = fingerprint_before.layout == fingerprint_after.layout && fingerprint_before.settings == fingerprint_after.settings;
    let screens = confirmed.as_ref().map(|value| value.plans.clone()).unwrap_or_default();
    let verifiable = confirmed.as_ref().map(|value| value.verifiable()).unwrap_or(false) && consistent && !geometry_changed.get() && !frame_failed.get();
    let _ = confirmed;
    Ok(InputReport {
        demo,
        source,
        verifiable,
        screens,
        topology_before: topology_at_confirm.clone(),
        topology_after: topology_final,
        topology_consistent: consistent,
        focus_border: focus_border_hex(&prefs),
        notes,
        fingerprint_before,
        fingerprint_after,
        fingerprint_unchanged,
        steps: logs,
        unverified: vec![
            "真实输入通路未接入：宿主窗口不接收鼠标/键盘（诊断用脚本驱动同一套命中与焦点函数）".to_string(),
            "IME、触控与辅助技术未验证".to_string(),
            "混合 DPI 下的方向键就近选择只在单屏验证".to_string(),
            "方向键采用壳级「投影重叠优先」，与正式工作区的「当前容器优先」不完全等价".to_string(),
            "标题栏按钮尚未绘制，因此没有按钮级命中区".to_string(),
            "诊断期不提供跨屏别名、也不做投射：屏身份不匹配即不可验、不绘制；多屏身份稳定性留给后续独立任务".to_string(),
        ],
    })
}

/// 确认后的状态：身份场景 + 每屏计划 + 可验结论（默认 false，正向导出）。
struct Confirmed
{
    effective: crate::contracts::WorkspaceSnapshot,
    plans: Vec<ScreenPlan>,
    verifiable: bool,
    topology: Vec<String>,
}

impl Confirmed
{
    fn verifiable(&self) -> bool
    {
        self.verifiable && !self.topology.is_empty()
    }
}

#[cfg(test)]
mod input_decision_tests
{
    use super::*;

    /// 造一条命中：容器身份 + 命中区域。
    fn hit(id: &str, kind: TargetKind, region: HitRegion) -> Hit { Hit { id: id.to_string(), kind, region, entry: 0 } }

    /// 围栏成员取成员身份；未归类桌面项取自身；容器标题不参与单项悬停。
    #[test]
    fn hover_identity_prefers_member_then_item()
    {
        assert_eq!(hover_identity(&hit("fence.a", TargetKind::Fence, HitRegion::Member("item.1".into()))), Some("item.1".to_string()));
        assert_eq!(hover_identity(&hit("item.9", TargetKind::Item, HitRegion::Content)), Some("item.9".to_string()));
        assert_eq!(hover_identity(&hit("fence.a", TargetKind::Fence, HitRegion::Header)), None);
        assert_eq!(hover_identity(&hit("portal.b", TargetKind::Portal, HitRegion::Background)), None);
    }

    /// 预览覆盖区只放过预览自己的宿主格子。
    #[test]
    fn preview_owner_keeps_only_its_own_target()
    {
        assert!(!preview_suppresses(true, Some("tile.a"), Some("tile.a")), "预览宿主格子自身保留悬停");
        assert!(preview_suppresses(true, Some("tile.b"), Some("tile.a")), "被盖住的其它格子不再接收悬停");
        assert!(preview_suppresses(true, None, Some("tile.a")), "覆盖区内的空白同样抑制");
        assert!(!preview_suppresses(false, Some("tile.b"), Some("tile.a")), "没有预览时不抑制");
        assert!(!preview_suppresses(false, None, None), "没有预览也没有命中");
    }

    /// 造一条可命中的条目：矩形即可见范围。
    fn tile(id: &str, x: f32, y: f32, size: f32) -> HitEntry { HitEntry::new(id, TargetKind::Fence, Rect::new(x, y, size, size), 0., Vec::new(), 50, 0, None) }

    /// 显示归属取绘制顺序里最后一层覆盖该点的条目；右、下边是开区间。
    #[test]
    fn display_owner_picks_topmost_covering_entry()
    {
        let lower = tile("lower", 0.0, 0.0, 100.0);
        let upper = tile("upper", 50.0, 50.0, 100.0);
        let entries = [&lower, &upper];
        assert_eq!(display_owner(&entries, (75.0, 75.0)), Some(1), "重叠处取后画的");
        assert_eq!(display_owner(&entries, (10.0, 10.0)), Some(0), "只被下层覆盖");
        assert_eq!(display_owner(&entries, (100.0, 10.0)), None, "右边界开区间且超出上层");
        assert_eq!(display_owner(&entries, (149.0, 149.0)), Some(1), "上层内部");
    }

    /// 被裁剪到不可见的条目不能成为显示归属。
    #[test]
    fn display_owner_skips_clipped_entries()
    {
        let clipped = HitEntry::new("clipped", TargetKind::Fence, Rect::new(0.0, 0.0, 100.0, 100.0), 0., Vec::new(), 50, 0, Some(Rect::new(0.0, 0.0, 10.0, 10.0)));
        let entries = [&clipped];
        assert_eq!(display_owner(&entries, (50.0, 50.0)), None, "可见范围之外不接管");
        assert_eq!(display_owner(&entries, (5.0, 5.0)), Some(0), "可见范围内仍是归属");
    }

    /// 手势区：先看边缘与角（缩放，边内 4 / 角内 7 DIP），再看标题带（移动），折叠态与内容区都不进入。
    #[test]
    fn tile_gesture_zone_prefers_edges_then_header()
    {
        let rect = Rect::new(0.0, 0.0, 200.0, 150.0);
        assert_eq!(tile_gesture_zone(rect, 28.0, false, (0.5, 60.0)), Some(TileGestureKind::Resize { north: false, east: false, south: false, west: true }), "左边缘缩放");
        assert_eq!(tile_gesture_zone(rect, 28.0, false, (196.0, 148.0)), Some(TileGestureKind::Resize { north: false, east: true, south: true, west: false }), "右下角双向缩放");
        assert_eq!(tile_gesture_zone(rect, 28.0, false, (100.0, 20.0)), Some(TileGestureKind::Move), "标题带里按住移动");
        assert_eq!(tile_gesture_zone(rect, 28.0, false, (100.0, 80.0)), None, "内容区不进入手势");
        assert_eq!(tile_gesture_zone(Rect::new(0.0, 0.0, 200.0, 20.0), 20.0, true, (100.0, 10.0)), Some(TileGestureKind::Move), "折叠态不缩放但整块可移动");
        // 命中带形状对齐旧页面手柄：边内 4 DIP、角内 7 DIP，角优先。
        assert_eq!(tile_gesture_zone(rect, 28.0, false, (196.0, 60.0)), Some(TileGestureKind::Resize { north: false, east: true, south: false, west: false }), "右侧 4 DIP 内是边手柄");
        assert_eq!(tile_gesture_zone(rect, 28.0, false, (195.0, 60.0)), None, "右侧 5 DIP 处旧页面是内容，不能抓边");
        assert_eq!(tile_gesture_zone(rect, 28.0, false, (193.0, 143.0)), Some(TileGestureKind::Resize { north: false, east: true, south: true, west: false }), "右下角内侧 7 DIP 仍是角手柄");
        // 外侧带是验收项：旧页面手柄向矩形外探 4（边）/ 5（角）。
        let tile = Rect::new(100.0, 100.0, 200.0, 150.0);
        assert_eq!(tile_gesture_zone(tile, 28.0, false, (303.0, 175.0)), Some(TileGestureKind::Resize { north: false, east: true, south: false, west: false }), "右边外侧 3 DIP 可抓");
        assert_eq!(tile_gesture_zone(tile, 28.0, false, (306.0, 175.0)), None, "右边外侧 6 DIP 已超出边带");
        assert_eq!(tile_gesture_zone(tile, 28.0, false, (200.0, 96.0)), Some(TileGestureKind::Resize { north: true, east: false, south: false, west: false }), "上边外侧 4 DIP 可抓");
        assert_eq!(tile_gesture_zone(tile, 28.0, false, (304.0, 254.0)), Some(TileGestureKind::Resize { north: false, east: true, south: true, west: false }), "右下角外侧 4 DIP 仍是双向角");
        assert_eq!(tile_gesture_zone(tile, 28.0, false, (306.0, 256.0)), None, "角外侧超过 5 DIP 就不抓");
    }

    /// 手势候选按绘制顺序从高到低；标题带被上层显示区盖住后不再接移动，手柄带不受遮挡。
    #[test]
    fn gesture_at_skips_covered_header_but_keeps_outer_handle()
    {
        let fence = HitEntry::new("fence.a", TargetKind::Fence, Rect::new(0.0, 0.0, 200.0, 150.0), 28.0, Vec::new(), 50, 0, None);
        let item = HitEntry::new("item.x", TargetKind::Item, Rect::new(0.0, 0.0, 100.0, 30.0), 0.0, Vec::new(), 50, 1, None);
        let entries = [&fence, &item];
        assert_eq!(gesture_at(&entries, (50.0, 20.0), |_| Some(false)), None, "标题带被上层桌面项目盖住后不接移动");
        assert_eq!(gesture_at(&entries, (50.0, 100.0), |_| Some(false)), None, "内容区不进入手势");
        assert_eq!(gesture_at(&entries, (0.5, 60.0), |_| Some(false)), Some((0, TileGestureKind::Resize { north: false, east: false, south: false, west: true })), "外侧手柄带在遮挡之外仍可抓边");
    }

    /// 指针形状与手势区一一对应：八向按旧页面 CSS 分派，没有手势时回普通箭头。
    #[test]
    fn cursor_follows_the_same_zone_as_the_hit_band()
    {
        assert_eq!(cursor_for(None), DesktopCursor::Arrow, "没有手势就是普通指针");
        assert_eq!(cursor_for(Some(TileGestureKind::Move)), DesktopCursor::SizeAll, "标题带可移动");
        assert_eq!(cursor_for(Some(TileGestureKind::Resize { north: true, east: false, south: false, west: false })), DesktopCursor::SizeNs);
        assert_eq!(cursor_for(Some(TileGestureKind::Resize { north: false, east: false, south: true, west: false })), DesktopCursor::SizeNs);
        assert_eq!(cursor_for(Some(TileGestureKind::Resize { north: false, east: true, south: false, west: false })), DesktopCursor::SizeEw);
        assert_eq!(cursor_for(Some(TileGestureKind::Resize { north: false, east: false, south: false, west: true })), DesktopCursor::SizeEw);
        // 旧页面 nw/se 是 nwse-resize，ne/sw 是 nesw-resize。
        assert_eq!(cursor_for(Some(TileGestureKind::Resize { north: true, east: false, south: false, west: true })), DesktopCursor::SizeNwse);
        assert_eq!(cursor_for(Some(TileGestureKind::Resize { north: false, east: true, south: true, west: false })), DesktopCursor::SizeNwse);
        assert_eq!(cursor_for(Some(TileGestureKind::Resize { north: true, east: true, south: false, west: false })), DesktopCursor::SizeNesw);
        assert_eq!(cursor_for(Some(TileGestureKind::Resize { north: false, east: false, south: true, west: true })), DesktopCursor::SizeNesw);
    }

    /// 围栏发布插入槽：成员格四周各扩半个间隙，两槽正好在间隙中点相接，中间不留死区。
    #[test]
    fn fence_publishes_insertion_slots_between_member_cells()
    {
        // 两格 80 × 80，同行相隔 8；内容框从标题轨道下方 28 开始。
        let fence = HitEntry::new("fence.a", TargetKind::Fence, Rect::new(0., 0., 200., 120.), 28., vec![("a".into(), Rect::new(8., 36., 80., 80.)), ("b".into(), Rect::new(96., 36., 80., 80.))], 50, 0, None);
        let regions = HitScene::new(vec![fence], None).regions();
        let slot = |id: &str| regions.iter().find(|region| region.kind == "fence-slot" && region.id == id).expect("槽位应发布").clone();
        let (a, b) = (slot("a"), slot("b"));
        assert_eq!((a.left, a.top, a.width, a.height), (4., 36., 88., 80.)); // 每侧扩 8 / 2 = 4；只有一排时没有行距可扩。
        assert_eq!(b.left, a.left + a.width, "两槽在间隙中点相接，没有死区");
        assert_eq!(b.priority, -1, "槽位不参与取最大优先级的命中挑选");
        // 成员本身仍是最高优先级的命中区：拖到格子上先命中成员，不先命中槽。
        assert_eq!(regions.iter().filter(|region| region.left == 8. && region.top == 36.).map(|region| region.kind.as_str()).collect::<Vec<_>>(), vec!["desktop-item"]);
    }

    /// 打开目标只认桌面项目本体与围栏成员；标题轨道与格子内容不开项目。
    #[test]
    fn open_reference_targets_items_and_members_only()
    {
        let hit = |kind, region| Hit { id: "pidl:abc".into(), kind, region, entry: 0 };
        assert_eq!(open_reference(&hit(TargetKind::Item, HitRegion::Content)), Some("pidl:abc"));
        assert_eq!(open_reference(&hit(TargetKind::Fence, HitRegion::Member("pidl:member".into()))), Some("pidl:member"));
        assert_eq!(open_reference(&hit(TargetKind::Fence, HitRegion::Header)), None, "标题轨道不开项目");
        assert_eq!(open_reference(&hit(TargetKind::Component, HitRegion::Content)), None, "格子内容不开项目");
    }
}

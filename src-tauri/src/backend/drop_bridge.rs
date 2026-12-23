use crate::contracts::{HitRegion, ShellOperationResult, WorkspaceFenceScroll, WorkspacePoint, WorkspaceSnapshot};
use crate::backend::features::workspace::DropTarget;

/// 原生层已经校验会话与版本的投放输入，不携带 COM 对象。
pub(crate) struct DropInput
{
    pub monitor_id: String,                 // 目标显示器。
    pub pointer: WorkspacePoint,            // 已确认的 DIP 指针。
    pub regions: Vec<HitRegion>,            // 已渲染且裁剪后的命中区域。
    pub scrolls: Vec<WorkspaceFenceScroll>, // 本次临时滚动结果。
}

/// 围栏内的插入位：渲染端按网格发布「插入槽」（成员格四周扩出半个行列间隙），
/// 指针落在哪个槽，就按它落在槽心的哪一侧决定插到该成员之前还是之后。
///
/// 早先按成员中心算一维分界，网格换行后「第 4 项与第 5 项」的边界落在半空里，指针位置与落点脱钩；
/// 槽位自带行列，图标之间的间隙和图标左右都算落点，也不依赖图标命中区是否刚好在视口里。
///
/// 返回 `(插入到哪个成员之前（None 为末尾）, 插入线矩形（None 表示不画）)`；
/// 指针不在围栏本体上时返回外层 `None`。预览与提交都调这一份，保证画的和落的一致。
pub(crate) fn fence_insertion(fence: &crate::contracts::FenceSnapshot, regions: &[HitRegion], pointer: (f64, f64), excluded: &[String]) -> Option<(Option<String>, Option<crate::contracts::WorkspaceRect>)>
{
    // 手动折叠位不等于当前画面：OLE 拖停展开的成员也有真实命中区；收起时不发布成员。
    if fence.sort_mode != crate::contracts::FenceSortMode::None
    {
        return None;
    }
    let body = regions.iter().filter(|region| region.kind == "fence" && region.id == fence.id).max_by_key(|region| region.priority)?;
    if pointer.0 < body.left || pointer.0 >= body.left + body.width || pointer.1 < body.top || pointer.1 >= body.top + body.height
    {
        return None;
    }
    // 列表沿纵向排，按上下判前后；网格按左右判左右。
    let list = fence.layout_mode == crate::contracts::FenceLayoutMode::List;
    let index = |id: &str| fence.members.iter().position(|member| member == id); // 成员在围栏里的顺序。
    let slot_of = |id: &str| regions.iter().filter(|region| region.kind == "fence-slot" && region.id == id).max_by_key(|region| region.priority);
    let inside = |region: &HitRegion| pointer.0 >= region.left && pointer.0 < region.left + region.width && pointer.1 >= region.top && pointer.1 < region.top + region.height;
    // 插入槽互不重叠：命中哪个槽就落在它所在的成员位，槽外的空白（多为最后一排之后）一律末尾追加。
    let start = match regions.iter().find(|region| region.kind == "fence-slot" && index(&region.id).is_some() && inside(region))
    {
        Some(region) =>
        {
            let at = index(&region.id).unwrap_or(0);
            let after = if list { pointer.1 >= region.top + region.height / 2.0 } else { pointer.0 >= region.left + region.width / 2.0 };
            at + usize::from(after)
        }
        None => fence.members.len(),
    };
    // 被拖动的成员不参与落点：从目标位置往后找第一个没被排除的成员。
    let before = fence.members.iter().enumerate().skip(start).find(|(_, member)| !excluded.contains(member)).map(|(_, member)| member.clone());
    // 线画在目标槽位的前沿（正好落在图标之间的间隙中点），末尾追加画在最后一个槽的后沿；
    // 目标成员被滚出视口时没有槽位可依，宁可不画，也不承诺一个看不见的位置。
    let thickness = 3.0_f64; // 与既有插入线同宽。
    let marker = |slot: &HitRegion, front: bool| if list
    {
        crate::contracts::WorkspaceRect { left: slot.left, top: if front { slot.top } else { slot.top + slot.height - thickness }, width: slot.width, height: thickness }
    }
    else
    {
        crate::contracts::WorkspaceRect { left: if front { slot.left } else { slot.left + slot.width - thickness }, top: slot.top, width: thickness, height: slot.height }
    };
    let rect = match &before
    {
        Some(next) => slot_of(next).map(|slot| marker(slot, true)),
        None => fence.members.last().and_then(|id| slot_of(id)).map(|slot| marker(slot, false)),
    };
    // 只在落点变化时留一条读数：拖动 Over 每秒几十次，逐帧打会把日志淹掉。
    {
        static LAST: std::sync::Mutex<Option<(String, Option<String>)>> = std::sync::Mutex::new(None);
        let mark = (fence.id.clone(), before.clone());
        if let Ok(mut last) = LAST.lock()
            && last.as_ref() != Some(&mark)
        {
            *last = Some(mark);
            crate::log_info!("插入预览：围栏={} 轴={} 指针={:.0},{:.0} 插入前={:?} 线={:?}", fence.id, if list { "纵" } else { "横" }, pointer.0, pointer.1, before, rect);
        }
    }
    Some((before, rect))
}

/// 预检后固定的外部投放计划，文件执行期间不重新解释目标。
pub(crate) struct ExternalDrop
{
    pub(crate) target: DropTarget,          // 共享归属与原视图空间意图。
    pub(crate) snapshot: WorkspaceSnapshot, // 预检时的布局，用于隔离同期新增项目。
    pub(crate) sources: Vec<String>,        // 原始顺序。
    pub(crate) existing: Vec<String>,       // 只改变布局的已知项目。
    pub transfers: Vec<String>,             // 平台需要执行真实传输的完整来源。
    pub portal_root: Option<String>,        // 门户目标绑定根目录。
}

/// 浮岛投放的类型事实：接收收集箱或不可接收；右键拖入不产生事实。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IslandDropFact
{
    pub active: bool, // 是否处于接收态；离开与放下都发 false。
    pub kind: IslandDropKind,
}

/// 接收类型；音乐投放本轮不实现，不声明第三取值。
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum IslandDropKind
{
    Collect,
    Reject,
}

/// 浮岛投放端口：平台只负责 OLE 会话与格式提取，岛卡状态与收集收入在应用层。
pub(crate) trait IslandDropPort: Send + Sync + 'static
{
    fn collect_accepting(&self) -> bool;
    fn collect_default_mode(&self) -> String; // 设置中的默认收入方式，浮岛与桌面拖入必须同源。
    fn island_drop_fact(&self, fact: IslandDropFact); // 进入/离开时把带类型的事实广播给页面。
    fn receive_collect(&self, content: crate::backend::features::collect::IncomingContent, mode: String, collect_names: Option<Vec<String>>) -> Result<crate::backend::features::collect::ReceiveResult, String>;
    fn report_error(&self, error: String);
}

/// 无捕获的端口工厂：应用状态不保存句柄，端口跟随投放目标释放。
pub(crate) type DesktopDropFactory = fn(tauri::AppHandle) -> std::sync::Arc<dyn DesktopDropPort>;

/// 拖放用例端口：平台只提交原生事实，布局事务与文件操作在应用层。
pub(crate) trait DesktopDropPort: Send + Sync + 'static
{
    fn snapshot(&self) -> Result<WorkspaceSnapshot, String>;
    fn content_target(&self, snapshot: &WorkspaceSnapshot, region: &HitRegion, monitor_id: &str) -> Result<Option<String>, String>;
    fn commit_internal(&self, snapshot: WorkspaceSnapshot, input: DropInput, item_ids: Vec<String>, pointer_offset: &WorkspacePoint, free: bool, source_positions: Option<&[WorkspacePoint]>) -> Result<bool, String>;
    fn prepare_external(&self, snapshot: WorkspaceSnapshot, input: DropInput, sources: Vec<String>, copy_all: bool) -> Result<Option<ExternalDrop>, String>;
    fn complete_external(&self, plan: ExternalDrop, completed: ShellOperationResult) -> (bool, bool, Option<ShellOperationResult>);
    fn receive_content(&self, region: HitRegion, monitor_id: String, target_name: Option<String>, content: crate::backend::features::collect::IncomingContent, mode: String, collect_names: Option<Vec<String>>) -> Result<crate::backend::features::collect::ReceiveResult, String>;
}

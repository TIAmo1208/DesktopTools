use tauri::{AppHandle, Emitter, Manager};

use crate::contracts::{HitRegion, ShellOperationResult, WorkspacePoint, WorkspaceSnapshot};
use crate::backend::drop_bridge::{DropInput, ExternalDrop};
use crate::backend::features::workspace::{DropTarget, WorkspaceState};

/// 向原生会话提供当前布局事实，应用状态访问集中于应用层。
pub(crate) fn snapshot(app: &AppHandle) -> Result<WorkspaceSnapshot, String> { app.state::<WorkspaceState>().snapshot().map_err(|error| error.message) }

/// 从已确认几何解析共享目标，组件与失效围栏不得穿透到背景。
fn target_at(input: DropInput, snapshot: &WorkspaceSnapshot, dragged: &[String]) -> Result<Option<DropTarget>, String>
{
    let fence_id = drop_fence_at(&input.pointer, &input.regions, snapshot); // 共享围栏身份。
    let position = WorkspacePoint { left: input.pointer.left.max(0.0), top: input.pointer.top.max(0.0) }; // 保存位置不允许越过工作区原点。
    let region = input.regions.iter().filter(|region| position.left >= region.left && position.left < region.left + region.width && position.top >= region.top && position.top < region.top + region.height).max_by_key(|region| region.priority); // 最高语义接收者。
    let portal = region.filter(|region| region.kind == "component").and_then(|region| snapshot.folder_portals.iter().find(|portal| portal.id == region.id));
    let portal_path = region.and_then(|region| region.target_path.clone());
    if fence_id.is_none() && portal.is_none() && !region.is_some_and(|region| region.kind == "workspace-background" || (region.kind == "desktop-item" && snapshot.unclassified_items.iter().any(|item| item.stable_reference == region.id)))
    {
        return Ok(None);
    }
    let fence = fence_id.as_ref().and_then(|id| snapshot.fences.iter().find(|fence| &fence.id == id)); // 目标围栏的当前成员顺序。
    let fence_insertion = fence.and_then(|fence| drop_before_item_at(&input.pointer, &input.regions, fence, dragged)); // 外层表示有插入意图，内层 None 表示明确插到末尾。
    if fence_insertion.is_none() && !dragged.is_empty() && fence.is_some_and(|fence| dragged.iter().all(|id| fence.members.contains(id)))
    {
        return Ok(None);
    } // 原围栏内无插入预览时保持原顺序。
    let before_item_id = fence_insertion.flatten(); // 跨围栏空白投放仍追加到末尾。
    let insertion = if fence_id.is_none()
    {
        drop_grid_insertion_at(&input.pointer, &input.regions, dragged)
    }
    else
    {
        None
    }; // 桌面插入与围栏插入互斥。
    Ok(Some(DropTarget { monitor_id: input.monitor_id, revision: snapshot.revision, fence_id, portal_id: portal.map(|portal| portal.id.clone()), portal_path, before_item_id, position, free: false, insertion, scrolls: input.scrolls }))
}

/// 桌面原生源没有可用几何时，仅可选择领域已有的自动网格排布；多项自由落位不得猜排列。
pub(crate) fn commit_layout_drop(app:&AppHandle,snapshot:WorkspaceSnapshot,input:DropInput,item_ids:Vec<String>,pointer_offset:&WorkspacePoint,free:bool,source_positions:Option<&[WorkspacePoint]>) -> Result<bool,String> {
    let Some(next)=apply_layout_drop(&app.state::<WorkspaceState>(),snapshot,input,item_ids,pointer_offset,free,source_positions)? else{return Ok(false)};
    let _ = app.state::<crate::backend::platform::shell::DesktopItemState>().clear_redo_history();
    let _ = app.emit(crate::contracts::WORKSPACE_SNAPSHOT_CHANGED_EVENT, &next);
    Ok(true)
}
/// 以释放处的修订和目标确认真实布局事务；成功持久化后再由应用层广播。
pub(crate) fn apply_layout_drop(state:&WorkspaceState,snapshot:WorkspaceSnapshot,input:DropInput,item_ids:Vec<String>,pointer_offset:&WorkspacePoint,free:bool,source_positions:Option<&[WorkspacePoint]>)->Result<Option<WorkspaceSnapshot>,String>{
    let Some(anchor_item_id) = item_ids.first().cloned()
    else
    {
        return Ok(None);
    }; // 空来源不能构造布局事务。
    let Some(mut target) = target_at(input, &snapshot, &item_ids)?
    else
    {
        crate::log_info!("拖放：内部释放未提交，同围栏无插入意图或目标不可用，布局版本={}", snapshot.revision);
        return Ok(None);
    }; // 遮挡或失效目标拒绝投放。
    crate::log_info!("拖放：内部释放目标，围栏={:?}，插入后继={:?}，桌面插入={:?}", target.fence_id, target.before_item_id, target.insertion);
    target.position = grabbed_position(target.position,pointer_offset);
    let placements = if target.fence_id.is_some()
    {
        Vec::new()
    }
    else
    {
        desktop_placements(&snapshot,&item_ids,&target.monitor_id,target.position,free,target.insertion.as_ref(),source_positions)?
    }; // 完整组按原有自由或网格规则落位。
    let next = state.apply_on_monitor_at_revision(Some(&target.monitor_id), crate::contracts::WorkspaceCommand::CommitItemDrag { anchor_item_id, item_ids, placements, target_fence_id: target.fence_id, before_item_id: target.before_item_id, fence_scrolls: target.scrolls }, Some(snapshot.revision)).map_err(|error| error.message)?; // 持久化成功才报告内部提交。
    Ok(Some(next))
}

/// Web 提供的几何（包括错误的空数组）始终原样严格校验，None 仅来自原生无几何路径。
pub(crate) fn desktop_placements(s:&WorkspaceSnapshot,ids:&[String],monitor:&str,point:WorkspacePoint,free:bool,insertion:Option<&(String,String)>,source:Option<&[WorkspacePoint]>)->Result<Vec<crate::contracts::WorkspaceItemPlacement>,String>{
    if free && ids.len()>1 && source.is_none(){return Err("多项自由落位缺少按下时的源排列".into());}
    s.grid_drop_placements_at(ids,monitor,point,free,insertion,source).map_err(|e|e.message)
}

/// 释放指针和按下时的抓取点均为逻辑 DIP；裁剪与跨 DPI 不改变源框中的相对位置。
pub(crate) fn grabbed_position(pointer:WorkspacePoint, offset:&WorkspacePoint)->WorkspacePoint {
    WorkspacePoint {left:(pointer.left-offset.left).max(0.),top:(pointer.top-offset.top).max(0.)}
}

/// 在任何文件传输前拆分准确来源并完成布局容量预检。
pub(crate) fn prepare_external(app: &AppHandle, snapshot: WorkspaceSnapshot, input: DropInput, sources: Vec<String>, copy_all: bool) -> Result<Option<ExternalDrop>, String>
{
    let layout_only = sources.iter().filter(|id| !copy_all && snapshot.contains_item(id)).cloned().collect::<Vec<_>>(); // 非门户目标可直接调整已有桌面项目。
    let Some(target) = target_at(input, &snapshot, &layout_only)?
    else
    {
        return Ok(None);
    }; // 无效目标不启动文件操作。
    let portal_root = if let Some(id) = &target.portal_id
    {
        let portal = snapshot.folder_portals.iter().find(|portal| &portal.id == id).ok_or("门户目标不存在")?;
        let path = target.portal_path.as_deref().ok_or("门户当前目录未确认")?;
        let (_, current) = crate::backend::commands::folder_portal::checked_directory(&portal.root_path, path)?;
        Some(current.to_string_lossy().into_owned())
    }
    else
    {
        None
    }; // 页面目录只作为候选，释放前再次校验绑定范围。
    let existing = if portal_root.is_some() { Vec::new() } else { layout_only }; // 门户投放总是实际 Shell 文件操作。
    let transfers = sources.iter().filter(|id| !existing.contains(id)).cloned().collect::<Vec<_>>();
    if portal_root.is_none()
    {
        app.state::<WorkspaceState>().preflight_drop(&target, &existing, transfers.len()).map_err(|error| error.message)?;
    }
    Ok(Some(ExternalDrop { target, snapshot, sources, existing, transfers, portal_root }))
}

/// 消费文件事实，协调环境、共享归属和同一次撤销记录；不重新执行文件传输。
pub(crate) fn complete_external(app: &AppHandle, plan: ExternalDrop, mut completed: ShellOperationResult) -> (bool, bool, Option<ShellOperationResult>)
{
    let ExternalDrop { target: drop_target, snapshot, sources, existing, transfers, portal_root } = plan; // 释放时冻结的业务输入。
    let workspace = app.state::<WorkspaceState>(); // 当前权威工作区。
    let state = app.state::<crate::backend::platform::shell::DesktopItemState>(); // Shell 快照与补偿记录入口。
    let mut committed = false; // 文件成功不等于布局提交成功。
    let succeeded = completed.items.iter().any(|item| item.succeeded); // 只有文件实际成功才返回文件传输效果。
    if portal_root.is_some()
    {
        return (succeeded, false, state.record_drop_transfer(completed, None).ok());
    } // 门户拖放只改变真实目录，不改变桌面布局。
    let mut layout_change = None;
    let disposition = (|| -> Result<(), String> {
        let items = if transfers.is_empty() { state.snapshot() } else { state.refresh() }.map_err(|error| error.message)?;
        if !transfers.is_empty() && (drop_target.fence_id.is_none() || completed.aborted)
        {
            // 原生呈现路径没有 WebView 宿主：回退到系统显示器枚举，布局事务仍可完成。
            let monitors = match app.try_state::<std::sync::Arc<crate::backend::app::host::DesktopHostRuntime>>()
            {
                Some(runtime) => runtime.snapshot().map_err(|error| error.message)?.hosts.into_iter().map(|host| host.monitor).collect::<Vec<_>>(),
                None => crate::backend::platform::windows::enumerate_desktop_monitors().map_err(|error| error.to_string())?,
            };
            let placement_monitor = drop_target.fence_id.as_ref().and_then(|id| snapshot.fences.iter().find(|fence| &fence.id == id)).map(|fence| &fence.monitor_id).unwrap_or(&drop_target.monitor_id);
            let assignments = completed.items.iter().filter(|item| transfers.contains(&item.source_reference)).filter_map(|item| item.result_reference.as_ref()).filter(|id| !snapshot.unclassified_items.iter().any(|item| &item.stable_reference == *id)).map(|id| (id.clone(), placement_monitor.clone())).collect::<Vec<_>>(); // 只分配此次准确结果，不收走并发创建。
            workspace.reconcile_environment(crate::backend::features::workspace::WorkspaceEnvironment { new_item_positions: &[], transfer_assignments: true, monitors: &monitors, items: &items.items, assignments: &assignments, renames: &[], identities: &crate::backend::platform::windows::monitor_stable_ids() }).map_err(|error| error.message)?;
        }
        let mut ids = Vec::new(); // 保持来源相对顺序，合并结果身份只提交一次。
        if !completed.aborted
        {
            for source in &sources
            {
                let result = if existing.contains(source)
                {
                    Some(source.clone())
                }
                else
                {
                    completed.items.iter().find(|item| &item.source_reference == source && item.succeeded).and_then(|item| item.result_reference.clone()).filter(|id| items.items.iter().any(|item| &item.stable_reference == id))
                };
                if let Some(id) = result
                    && !ids.contains(&id)
                {
                    ids.push(id);
                }
            }
        } // 用户取消不提交已有归属，已完成文件保留在未归类。
        let final_snapshot = if ids.is_empty()
        {
            workspace.snapshot().map_err(|error| error.message)?
        }
        else
        {
            let (snapshot, change) = workspace.commit_external_drop(&drop_target, &ids, &existing, &items).map_err(|error| error.message)?;
            layout_change = Some(change);
            committed = true;
            snapshot
        };
        let _ = app.emit(crate::contracts::DESKTOP_ITEM_SNAPSHOT_CHANGED_EVENT, &items);
        let _ = app.emit(crate::contracts::WORKSPACE_SNAPSHOT_CHANGED_EVENT, &final_snapshot);
        Ok(())
    })();
    if let Err(error) = disposition
    {
        completed.message.push_str(&format!("；文件保持实际状态，布局未提交：{error}"));
        crate::log_error!("拖放：{}", completed.message);
        if let Ok(items) = state.snapshot()
        {
            let _ = app.emit(crate::contracts::DESKTOP_ITEM_SNAPSHOT_CHANGED_EVENT, &items);
        }
        if let Ok(snapshot) = workspace.snapshot()
        {
            let _ = app.emit(crate::contracts::WORKSPACE_SNAPSHOT_CHANGED_EVENT, &snapshot);
        }
    }

    let result = match state.record_drop_transfer(completed, layout_change)
    {
        Ok(result) =>
        {
            crate::log_info!("拖放：{}", result.message);
            Some(result)
        }
        Err(error) =>
        {
            crate::log_error!("拖放：记录结果失败：{}", error.message);
            None
        }
    }; // 保持文件结果与布局补偿在同一条历史中。
    (succeeded, committed, result)
}

/// 业务策略只接受当前显示器上仍存在且功能开启的组件实例。
pub(crate) fn content_target(app: &AppHandle, snapshot: &WorkspaceSnapshot, region: &HitRegion, monitor_id: &str) -> Result<Option<String>, String>
{
    if region.kind != "component"
    {
        return Ok(None);
    }
    let Some(component) = snapshot.components.iter().find(|component| component.instance_id == region.id && component.projection_monitor_id.as_ref().unwrap_or(&component.monitor_id) == monitor_id)
    else
    {
        return Ok(None);
    }; // Renderer 不能伪造目标类型。
    let preferences = app.state::<crate::preferences::SettingsState>().preferences()?; // 原生复核功能开关。
    if app.state::<crate::backend::features::component_runtime::ComponentRuntimeState>().snapshot(&snapshot.components).map_err(|error| error.message)?.instances.iter().find(|entry| entry.instance_id == component.instance_id).is_none_or(|entry| entry.status != crate::contracts::ComponentLoadStatus::Ready)
    {
        return Ok(None);
    } // 加载或权限校验失败的实例不能接收。
    let enabled = match component.component_id.as_str()
    {
        "official.collect-box" => preferences.collect_enabled,
        "official.music-control" => preferences.music_enabled,
        _ => false,
    }; // 空白名单组件不开放业务入口。
    Ok(enabled.then(|| component.component_id.clone()))
}

/// 在后台执行已拥有内容，目标身份再校验后交给既有业务模块。
pub(crate) fn receive_content(app: &AppHandle, region: HitRegion, monitor_id: String, target_name: Option<String>, content: crate::backend::features::collect::IncomingContent, mode: String, collect_names: Option<Vec<String>>) -> Result<crate::backend::features::collect::ReceiveResult, String>
{
    let current = snapshot(app)?; // 异步执行开始时目标仍须存在。
    let target = content_target(app, &current, &region, &monitor_id)?.ok_or("投放目标已失效或关闭")?; // 不回退到桌面。
    if target == "official.music-control"
    {
        let crate::backend::features::collect::IncomingContent::Files(mut paths) = content
        else
        {
            return Err("音乐控制仅接收单个媒体文件".into());
        };
        if paths.len() != 1
        {
            return Err("音乐控制仅接收单个媒体文件".into());
        }
        app.state::<crate::backend::platform::shell::DesktopItemState>().open_media_drop(paths.remove(0))?;
        return Ok(crate::backend::features::collect::ReceiveResult { processed: 1, skipped: 0, failures: Vec::new(), had_move: false });
    }
    let preferences = app.state::<crate::preferences::SettingsState>().preferences()?; // 当前配置目录。
    let config = crate::preferences::resolve_config_directory(&preferences.config_directory)?; // 与编辑窗共用收集目录。
    let result = crate::backend::commands::collect::with_collect_editor_state(app, &crate::backend::features::collect::directory(&config), target_name.as_deref(), |editing| {
        if let Some(names) = collect_names
        {
            crate::backend::features::collect::receive_items(&config, target_name.as_deref(), &names, editing)
        }
        else
        {
            crate::backend::features::collect::receive(&config, target_name.as_deref(), content, &mode, editing)
        }
    }); // 查询与收入共用编辑窗锁，三种正文追加均保护草稿；内部来源使用业务身份。
    let _ = app.emit("collect-items-changed", ()); // 部分收入或失败后同样重新读取磁盘事实。
    if let Ok(received) = &result
    {
        if received.skipped > 0 || !received.failures.is_empty()
        {
            report_content_error(app, format!("收集收入：已处理 {} 项，跳过 {} 项，失败 {} 项。{}", received.processed, received.skipped, received.failures.len(), received.failures.iter().map(|failure| format!("{}：{}", failure.name, failure.error)).collect::<Vec<_>>().join("；")));
        }
    }
    result
}

/// 浮岛收集箱卡是否已在设置中启用；只读岛卡顺序，不要求桌面格子存在。
pub(crate) fn island_collect_accepting(app: &AppHandle) -> Result<bool, String>
{
    let preferences = app.state::<crate::preferences::SettingsState>().preferences()?;
    Ok(preferences.island_card_order.iter().any(|id| id == crate::backend::platform::windows::drop_content::COLLECT))
}

/// 浮岛拖入只收入共享收集箱，不复用需要工作区命中区域的桌面投放目标。
pub(crate) fn receive_island_collect(app: &AppHandle, content: crate::backend::features::collect::IncomingContent, mode: String, collect_names: Option<Vec<String>>) -> Result<crate::backend::features::collect::ReceiveResult, String>
{
    if !island_collect_accepting(app)?
    {
        return Err("浮岛收集箱卡片未启用".into());
    }
    let preferences = app.state::<crate::preferences::SettingsState>().preferences()?; // 当前配置目录。
    let config = crate::preferences::resolve_config_directory(&preferences.config_directory)?;
    let result = crate::backend::commands::collect::with_collect_editor_state(app, &crate::backend::features::collect::directory(&config), None, |editing| {
        if let Some(names) = collect_names
        {
            crate::backend::features::collect::receive_items(&config, None, &names, editing)
        }
        else
        {
            crate::backend::features::collect::receive(&config, None, content, &mode, editing)
        }
    }); // 与桌面收集箱共用编辑窗锁和收入规则。
    let _ = app.emit("collect-items-changed", ());
    if let Ok(received) = &result
        && (received.skipped > 0 || !received.failures.is_empty())
    {
        report_content_error(app, format!("浮岛收集：已处理 {} 项，跳过 {} 项，失败 {} 项。{}", received.processed, received.skipped, received.failures.len(), received.failures.iter().map(|failure| format!("{}：{}", failure.name, failure.error)).collect::<Vec<_>>().join("；")));
    }
    result
}

/// 复用原生消息管道报告执行失败，消息循环中不弹同步错误框。
pub(crate) fn report_content_error(app: &AppHandle, error: String)
{
    crate::log_error!("拖放：内容收入失败，错误：{error}");
    let _ = app.state::<std::sync::Arc<crate::backend::features::notifications::ToastManager>>().publish(app, crate::backend::features::notifications::ToastRequest { r#type: "error".into(), content: error, source: "content-drop".into(), dedupe_key: None, loading: None, duration_ms: 6000, progress: None });
}

/// 将已确认的工作区 DIP 指针映射到实际存在的共享围栏。
fn drop_fence_at(point: &WorkspacePoint, regions: &[HitRegion], snapshot: &crate::contracts::WorkspaceSnapshot) -> Option<String>
{
    let x = point.left; // 已确认的工作区 DIP 横坐标。
    let y = point.top; // 已确认的工作区 DIP 纵坐标。
    let region = regions.iter().filter(|region| x >= region.left && x < region.left + region.width && y >= region.top && y < region.top + region.height).max_by_key(|region| region.priority)?; // 与宿主一致选择顶层语义区域。
    if region.kind == "fence"
    {
        snapshot.fences.iter().find(|fence| fence.id == region.id).map(|fence| fence.id.clone())
    }
    else if region.kind == "desktop-item"
    {
        snapshot.fences.iter().find(|fence| fence.members.contains(&region.id)).map(|fence| fence.id.clone())
    }
    else
    {
        None
    }
}

/// 桌面项目按当前主导轴和中心死区规则确定四向插入。
fn drop_grid_insertion_at(point: &WorkspacePoint, regions: &[HitRegion], dragged: &[String]) -> Option<(String, String)>
{
    let x = point.left; // 已确认的工作区 DIP 横坐标。
    let y = point.top; // 已确认的工作区 DIP 纵坐标。
    let region = regions.iter().filter(|region| x >= region.left && x < region.left + region.width && y >= region.top && y < region.top + region.height).max_by_key(|region| region.priority)?;
    if region.kind != "desktop-item" || dragged.contains(&region.id)
    {
        return None;
    }
    let dx = x - region.left - region.width / 2.0;
    let dy = y - region.top - region.height / 2.0;
    let direction = if dx.abs() >= dy.abs()
    {
        if dx.abs() <= region.width * 0.25
        {
            return None;
        }
        if dx < 0.0 { "left" } else { "right" }
    }
    else
    {
        if dy.abs() <= region.height * 0.25
        {
            return None;
        }
        if dy < 0.0 { "up" } else { "down" }
    };
    Some((region.id.clone(), direction.into()))
}

/// 按围栏布局轴解析当前可见成员的前后插入点。
fn drop_before_item_at(point: &WorkspacePoint, regions: &[HitRegion], fence: &crate::contracts::FenceSnapshot, dragged: &[String]) -> Option<Option<String>>
{
    if fence.sort_mode != crate::contracts::FenceSortMode::None
    {
        return None;
    }
    let x = point.left; // 已确认的工作区 DIP 横坐标。
    let y = point.top; // 已确认的工作区 DIP 纵坐标。
    let region = regions.iter().filter(|region| x >= region.left && x < region.left + region.width && y >= region.top && y < region.top + region.height).max_by_key(|region| region.priority)?; // 只使用实际顶层可见目标。
    if region.kind != "desktop-item" || dragged.contains(&region.id)
    {
        return None;
    }
    let members = fence.members.iter().filter(|id| !dragged.contains(id)).collect::<Vec<_>>(); // 插入次序先移除完整拖动组。
    let index = members.iter().position(|id| **id == region.id)?; // 目标必须仍属于当前围栏。
    let (distance, span) = if fence.layout_mode == crate::contracts::FenceLayoutMode::List
    {
        (y - region.top - region.height / 2.0, region.height)
    }
    else
    {
        (x - region.left - region.width / 2.0, region.width)
    }; // 列表使用纵轴，平铺使用横轴。
    if distance.abs() <= span * 0.25
    {
        return None;
    }
    Some(members.get(index + usize::from(distance > 0.0)).map(|id| (*id).clone()))
}

#[cfg(test)]
#[path = "desktop_drop.test.rs"]
mod tests;

/// 应用层拖放用例适配器：原生只持有该端口，不直接调用应用函数。
pub(crate) struct AppDesktopDrop
{
    pub app: AppHandle, // 端口实现持有的应用句柄。
}

impl crate::backend::drop_bridge::IslandDropPort for AppDesktopDrop
{
    fn collect_accepting(&self) -> bool { island_collect_accepting(&self.app).unwrap_or(false) }

    fn island_drop_fact(&self, fact: crate::backend::drop_bridge::IslandDropFact)
    {
        if let Err(error) = self.app.emit("island-drop-active", fact)
        {
            crate::log_warn!("浮岛投放：状态事件发布失败，错误={error}"); // 提示失败不影响投放本身。
        }
    }

    fn receive_collect(&self, content: crate::backend::features::collect::IncomingContent, mode: String, collect_names: Option<Vec<String>>) -> Result<crate::backend::features::collect::ReceiveResult, String> { receive_island_collect(&self.app, content, mode, collect_names) }

    fn report_error(&self, error: String) { report_content_error(&self.app, error) }
}

impl crate::backend::drop_bridge::DesktopDropPort for AppDesktopDrop
{
    fn snapshot(&self) -> Result<WorkspaceSnapshot, String> { snapshot(&self.app) }

    fn content_target(&self, snapshot: &WorkspaceSnapshot, region: &HitRegion, monitor_id: &str) -> Result<Option<String>, String> { content_target(&self.app, snapshot, region, monitor_id) }

    fn commit_internal(&self, snapshot: WorkspaceSnapshot, input: DropInput, item_ids: Vec<String>, pointer_offset: &WorkspacePoint, free: bool, source_positions: Option<&[WorkspacePoint]>) -> Result<bool, String> { commit_layout_drop(&self.app, snapshot, input, item_ids, pointer_offset, free, source_positions) }

    fn prepare_external(&self, snapshot: WorkspaceSnapshot, input: DropInput, sources: Vec<String>, copy_all: bool) -> Result<Option<ExternalDrop>, String> { prepare_external(&self.app, snapshot, input, sources, copy_all) }

    fn complete_external(&self, plan: ExternalDrop, completed: ShellOperationResult) -> (bool, bool, Option<ShellOperationResult>) { complete_external(&self.app, plan, completed) }

    fn receive_content(&self, region: HitRegion, monitor_id: String, target_name: Option<String>, content: crate::backend::features::collect::IncomingContent, mode: String, collect_names: Option<Vec<String>>) -> Result<crate::backend::features::collect::ReceiveResult, String> { receive_content(&self.app, region, monitor_id, target_name, content, mode, collect_names) }

    fn report_content_error(&self, error: String) { report_content_error(&self.app, error) }
}

#[cfg(test)] #[path="native_drop_review_tests.rs"] mod native_drop_review_tests;

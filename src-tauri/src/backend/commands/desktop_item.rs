use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;

use tauri::{AppHandle, Emitter, Manager, State};

use crate::contracts::{DESKTOP_ITEM_SNAPSHOT_CHANGED_EVENT, DESKTOP_RENAME_ITEM_EVENT, DesktopItemError, DesktopItemSnapshot, ShellOperationResult, WORKSPACE_SNAPSHOT_CHANGED_EVENT, WorkspaceContextMenuTarget, WorkspaceSnapshot};
use crate::backend::app::host::DesktopHostRuntime;
use crate::backend::platform::windows::NativeMenuTarget;
use crate::backend::platform::windows::ShellChangeEvent;
use crate::backend::platform::shell::DesktopItemState;
use crate::backend::features::workspace::WorkspaceState;

use super::workspace::{reconcile_workspace_environment, reconcile_workspace_items};

/// 异常路径仍发布当前工作区快照，让常驻场景保有一次重载兜底（正常路径由协调后的新快照触发）。
fn publish_workspace_fallback(app: &AppHandle)
{
    emit_workspace_fallback(app.try_state::<WorkspaceState>().as_deref(), |snapshot| {
        let _ = app.emit(WORKSPACE_SNAPSHOT_CHANGED_EVENT, snapshot);
    });
}

/// 兜底发布的决策本体：工作区已安装且当前快照可读时只交出这一份快照；缺状态或读取失败时不发布。
fn emit_workspace_fallback(workspace: Option<&WorkspaceState>, emit: impl FnOnce(&WorkspaceSnapshot))
{
    if let Some(workspace) = workspace
        && let Ok(snapshot) = workspace.snapshot()
    {
        emit(&snapshot);
    }
}

/// 异步读取可见项目图像，等待只发生在 transport 工作池。
#[tauri::command]
pub async fn get_desktop_item_image(app: AppHandle, item_id: String, pixels: u32) -> Result<Option<String>, DesktopItemError> { tauri::async_runtime::spawn_blocking(move || app.state::<DesktopItemState>().image(item_id, pixels)).await.map_err(|error| DesktopItemError::shell_operation_failed(&error))? }

/// 枚举真实 Shell 桌面项目并发布新的不可变快照。
#[tauri::command]
pub async fn get_desktop_item_snapshot(app: AppHandle, state: State<'_, DesktopItemState>, workspace: State<'_, WorkspaceState>, runtime: State<'_, Arc<DesktopHostRuntime>>) -> Result<DesktopItemSnapshot, DesktopItemError> { execute_get_desktop_item_snapshot(&app, &state, &workspace, &runtime) }

/// 两种 transport 共用的命令执行与事件发布。
pub(crate) fn execute_get_desktop_item_snapshot(app: &AppHandle, state: &DesktopItemState, workspace: &WorkspaceState, runtime: &DesktopHostRuntime) -> Result<DesktopItemSnapshot, DesktopItemError>
{
    // 已发布到内存状态的桌面项目快照。
    let snapshot = refresh_desktop_item_snapshot(state)?;
    app.emit(DESKTOP_ITEM_SNAPSHOT_CHANGED_EVENT, &snapshot).map_err(|error| {
        crate::log_error!("Shell：桌面项目快照事件发布失败，错误：{error}");
        DesktopItemError::event_publish_failed(&error)
    })?;
    // 已按正式宿主网格协调的工作区快照。
    let workspace_snapshot = match reconcile_workspace_items(workspace, runtime, &snapshot)
    {
        Ok(snapshot) => snapshot,
        Err(error) =>
        {
            publish_workspace_fallback(app); // 协调失败时仍让常驻按现有工作区快照重载一次，避免只剩图标事实更新。
            return Err(DesktopItemError::workspace_reconciliation_failed(&error));
        }
    };
    app.emit(WORKSPACE_SNAPSHOT_CHANGED_EVENT, &workspace_snapshot).map_err(|error| DesktopItemError::event_publish_failed(&error))?;

    Ok(snapshot)
}

/// 使用 Shell 默认动词打开一个或多个桌面项目。
#[tauri::command]
pub fn open_desktop_items(state: State<'_, DesktopItemState>, item_ids: Vec<String>) -> Result<(), DesktopItemError> { state.open(&item_ids) }

/// 使用 IFileOperation 重命名单个桌面项目。
#[tauri::command]
pub fn rename_desktop_item(state: State<'_, DesktopItemState>, workspace: State<'_, WorkspaceState>, item_id: String, new_name: String) -> Result<ShellOperationResult, DesktopItemError> { execute_rename_desktop_item(&state, &workspace, item_id, new_name) }

/// 两种 transport 共用的命令执行与事件发布。
pub(crate) fn execute_rename_desktop_item(state: &DesktopItemState, workspace: &WorkspaceState, item_id: String, new_name: String) -> Result<ShellOperationResult, DesktopItemError>
{
    let result = state.rename(&item_id, new_name)?; // 已记录统一时间线的实际 Shell 结果。
    clear_layout_redo_for_shell_operation(workspace, &result)?;
    Ok(result)
}

/// 将完整选择集合移入回收站或永久删除。
#[tauri::command]
pub fn delete_desktop_items(state: State<'_, DesktopItemState>, workspace: State<'_, WorkspaceState>, item_ids: Vec<String>, permanent: bool) -> Result<ShellOperationResult, DesktopItemError> { execute_delete_desktop_items(&state, &workspace, item_ids, permanent) }

/// 两种 transport 共用的命令执行与事件发布。
pub(crate) fn execute_delete_desktop_items(state: &DesktopItemState, workspace: &WorkspaceState, item_ids: Vec<String>, permanent: bool) -> Result<ShellOperationResult, DesktopItemError>
{
    let result = state.delete(&item_ids, permanent)?; // 已记录统一时间线的实际 Shell 结果。
    clear_layout_redo_for_shell_operation(workspace, &result)?;
    Ok(result)
}

/// 将完整选择集合复制或剪切到系统 Shell 剪贴板。
#[tauri::command]
pub fn set_desktop_item_clipboard(state: State<'_, DesktopItemState>, item_ids: Vec<String>, cut: bool) -> Result<ShellOperationResult, DesktopItemError> { state.set_clipboard(&item_ids, cut) }

/// 将系统 Shell 剪贴板内容粘贴到桌面命名空间。
#[tauri::command]
pub fn paste_desktop_items(state: State<'_, DesktopItemState>, workspace: State<'_, WorkspaceState>) -> Result<ShellOperationResult, DesktopItemError> { execute_paste_desktop_items(&state, &workspace) }

/// 两种 transport 共用的命令执行与事件发布。
pub(crate) fn execute_paste_desktop_items(state: &DesktopItemState, workspace: &WorkspaceState) -> Result<ShellOperationResult, DesktopItemError>
{
    let result = state.paste()?; // 已记录统一时间线的实际 Shell 粘贴结果。
    clear_layout_redo_for_shell_operation(workspace, &result)?;
    Ok(result)
}

/// 使用完整选择集合启动系统 OLE 拖放。
#[tauri::command]
pub async fn start_desktop_item_drag(app: AppHandle, state: State<'_, DesktopItemState>, token: u64, pointer_offset: crate::contracts::WorkspacePoint) -> Result<ShellOperationResult, DesktopItemError> { execute_start_desktop_item_drag(&app, &state, token, pointer_offset) }

/// 两个 transport 都只在接收输入的 UI 线程创建数据对象并启动 OLE 拖放。
pub(crate) fn execute_start_desktop_item_drag(app: &AppHandle, state: &DesktopItemState, token: u64, pointer_offset: crate::contracts::WorkspacePoint) -> Result<ShellOperationResult, DesktopItemError>
{
    start_cancellable_drag(app, state, token, pointer_offset, None, Arc::default())
}

/// 在调用线程（拥有输入窗口与鼠标捕获的线程）直接启动系统拖放。
///
/// `DoDragDrop` 的模态循环只收调用线程的鼠标消息：原生桌面必须在常驻泵线程调用本入口，
/// 先转到 Tauri 主线程会收不到松键，只能被释放检查取消。
pub(crate) fn start_cancellable_drag_on_caller(state: &DesktopItemState, token: u64, pointer_offset: crate::contracts::WorkspacePoint, source_positions: Option<Vec<crate::contracts::WorkspacePoint>>, lifetime: Arc<crate::backend::platform::shell::DragLifetime>, owner_window: Option<isize>) -> Result<ShellOperationResult, DesktopItemError>
{
    let prepared = state.take_prepared_drag(token)?; // 准备凭据已消费，只移交数据；Shell STA 不等待 UI 拖放。
    finish_started_drag(token, crate::backend::platform::windows::start_desktop_item_drag(prepared, pointer_offset, source_positions, lifetime, owner_window))
}

/// WebView transport：输入捕获在 Tauri 主线程，启动也必须回到主线程，等原生结果后再返回。
pub(crate) fn start_cancellable_drag(app: &AppHandle, state: &DesktopItemState, token: u64, pointer_offset: crate::contracts::WorkspacePoint, source_positions: Option<Vec<crate::contracts::WorkspacePoint>>, lifetime: Arc<crate::backend::platform::shell::DragLifetime>) -> Result<ShellOperationResult, DesktopItemError>
{
    let prepared = state.take_prepared_drag(token)?; // 准备凭据已消费，只移交数据；Shell STA 不等待 UI 拖放。
    let (reply, response) = std::sync::mpsc::channel(); // transport 工作线程等待原生结果，不阻塞 UI 消息循环。
    app.run_on_main_thread(move || {
        // 数据对象、拖动源与 DoDragDrop 必须在同一 OLE 公寓内创建和使用，不能跨线程封送。
        let _ = reply.send(crate::backend::platform::windows::start_desktop_item_drag(prepared, pointer_offset, source_positions, lifetime, None));
    })
    .map_err(|error| DesktopItemError::shell_operation_failed(&error))?;
    let result = response.recv().map_err(|error| DesktopItemError::shell_operation_failed(&error))?; // 不推测文件成功或取消结果。
    finish_started_drag(token, result)
}

/// 统一补时间线并记录交接结果；失败仍是明确错误。
fn finish_started_drag(token: u64, result: Result<ShellOperationResult, String>) -> Result<ShellOperationResult, DesktopItemError>
{
    let mut result = result.map_err(|error| DesktopItemError::shell_operation_failed(&error))?;
    result.completed_at_unix_micros = crate::backend::infrastructure::tools::time::next_timeline_timestamp();
    crate::log_info!("拖放：宿主 OLE 交接结束，凭据={token}，效果={}，取消={}", result.effect.as_deref().unwrap_or("无"), u8::from(result.aborted));
    Ok(result)
}

/// 准备完整选择集合；失败直接拒绝桌面项目拖动。
#[tauri::command]
pub async fn prepare_desktop_item_drag(state: State<'_, DesktopItemState>, item_ids: Vec<String>) -> Result<Option<crate::contracts::ShellDragPreparation>, DesktopItemError> { state.prepare_drag(&item_ids) }

/// 为两个 transport 准备收集箱系统拖出，失败项只报告本地准备事实。
#[tauri::command]
pub async fn prepare_collect_drag(app: AppHandle, names: Vec<String>) -> Result<crate::contracts::ShellDragPreparation, DesktopItemError> { tauri::async_runtime::spawn_blocking(move || execute_prepare_collect_drag(&app, names)).await.map_err(|error| DesktopItemError::shell_operation_failed(&error))? }

/// 从磁盘读取权威收集项并把双表示交给现有 Shell STA。
/// 收集拖出并带上"最后已提交行"的像素快照与物理抓取点；缺图时不要用本入口。
pub(crate) fn execute_prepare_collect_drag_with_image(app: &AppHandle, names: Vec<String>, image: std::sync::Arc<crate::backend::platform::windows::shell_image::ShellImage>, grab: (i32, i32)) -> Result<crate::contracts::ShellDragPreparation, DesktopItemError>
{
    let preferences = app.state::<crate::preferences::SettingsState>().preferences().map_err(|error| DesktopItemError::shell_operation_failed(&error))?;
    let config = crate::preferences::resolve_config_directory(&preferences.config_directory).map_err(|error| DesktopItemError::shell_operation_failed(&error))?;
    let export = crate::backend::features::collect::prepare_export(&config, &names).map_err(|error| DesktopItemError::shell_operation_failed(&error))?;
    if export.result.skipped > 0 || !export.result.failures.is_empty()
    {
        return Err(DesktopItemError::shell_operation_failed(&"收集拖出存在不可导入条目"));
    }
    app.state::<DesktopItemState>().prepare_collect_drag_with_image(export.paths, export.text, export.names, image, grab)
}

pub(crate) fn execute_prepare_collect_drag(app: &AppHandle, names: Vec<String>) -> Result<crate::contracts::ShellDragPreparation, DesktopItemError>
{
    let preferences = app.state::<crate::preferences::SettingsState>().preferences().map_err(|error| DesktopItemError::shell_operation_failed(&error))?; // 当前共享配置目录。
    let config = crate::preferences::resolve_config_directory(&preferences.config_directory).map_err(|error| DesktopItemError::shell_operation_failed(&error))?; // 和收入使用同一事实来源。
    let export = crate::backend::features::collect::prepare_export(&config, &names).map_err(|error| DesktopItemError::shell_operation_failed(&error))?; // 无效单项不拖垮后续可用条目。
    if export.result.skipped > 0 || !export.result.failures.is_empty()
    {
        crate::backend::app::desktop_drop::report_content_error(app, format!("拖出准备：可用 {} 项，跳过 {} 项，失败 {} 项。{}", export.result.processed, export.result.skipped, export.result.failures.len(), export.result.failures.iter().map(|failure| format!("{}：{}", failure.name, failure.error)).collect::<Vec<_>>().join("；")));
    }
    app.state::<DesktopItemState>().prepare_collect_drag(export.paths, export.text, export.names)
}

/// 释放点击或取消留下的准备数据。
#[tauri::command]
pub fn cancel_desktop_item_drag_preparation(state: State<'_, DesktopItemState>, token: u64) -> Result<(), DesktopItemError> { state.cancel_prepared_drag(token) }

/// 在正确语义目标显示原生菜单并提交选中的产品命令。
#[tauri::command]
#[allow(clippy::too_many_arguments)]
pub async fn show_workspace_context_menu(app: AppHandle, state: State<'_, DesktopItemState>, workspace: State<'_, WorkspaceState>, runtime: State<'_, Arc<DesktopHostRuntime>>, monitor_id: String, target: WorkspaceContextMenuTarget, client_x: f64, client_y: f64) -> Result<WorkspaceSnapshot, DesktopItemError> { execute_show_workspace_context_menu(&app, &state, &workspace, &runtime, monitor_id, target, client_x, client_y) }

/// 两种 transport 共用的命令执行与事件发布。
#[allow(clippy::too_many_arguments)]
pub(crate) fn execute_show_workspace_context_menu(app: &AppHandle, state: &DesktopItemState, workspace: &WorkspaceState, runtime: &DesktopHostRuntime, monitor_id: String, target: WorkspaceContextMenuTarget, client_x: f64, client_y: f64) -> Result<WorkspaceSnapshot, DesktopItemError>
{
    // 已应用 Shell 或产品菜单动作的权威工作区快照。
    let snapshot = show_workspace_context_menu_state(app, state, workspace, runtime, &monitor_id, target, client_x, client_y)?;
    app.emit(WORKSPACE_SNAPSHOT_CHANGED_EVENT, &snapshot).map_err(|error| DesktopItemError::event_publish_failed(&error))?;
    Ok(snapshot)
}

/// 为 Tauri 与本地 transport 共享原生菜单领域协调。
pub(crate) fn show_workspace_context_menu_state(app: &AppHandle, state: &DesktopItemState, workspace: &WorkspaceState, runtime: &DesktopHostRuntime, monitor_id: &str, target: WorkspaceContextMenuTarget, client_x: f64, client_y: f64) -> Result<WorkspaceSnapshot, DesktopItemError>
{
    crate::log_info!("菜单：收到请求，显示器={monitor_id}，目标={target:?}，位置=({client_x},{client_y})");
    let host_snapshot = runtime.snapshot().map_err(|error| DesktopItemError::shell_operation_failed(&error.message))?; // 当前宿主环境。
    let monitor = host_snapshot.hosts.iter().find(|host| host.monitor.id == monitor_id).map(|host| &host.monitor).ok_or_else(|| DesktopItemError::shell_operation_failed(&"当前显示器宿主不存在"))?; // 目标显示器。
    let snapshot = workspace.snapshot().map_err(|error| DesktopItemError::shell_operation_failed(&error))?; // 菜单打开前的事实。
    let action = super::workspace_menu::choose_workspace_menu(&snapshot, monitor, target, client_x, client_y, |target, x, y, commands| {
        let target = match target
        {
            NativeMenuTarget::Items(ids) => NativeMenuTarget::Items(state.selection_references(&ids)?),
            target => target,
        }; // 进入 STA 前校验 Shell 引用。
        state.show_menu(target, x, y, commands)
    })?; // 已解释的产品选择。
    let command = match action
    {
        super::workspace_menu::WorkspaceMenuAction::None => return Ok(snapshot),
        super::workspace_menu::WorkspaceMenuAction::RenameItem { item_id } =>
        {
            app.emit(DESKTOP_RENAME_ITEM_EVENT, &item_id).map_err(|error| {
                crate::log_error!("菜单：发布桌面项目重命名请求失败，错误：{error}");
                DesktopItemError::event_publish_failed(&error)
            })?;
            return Ok(snapshot); // 重命名由常驻层打开编辑窗并在提交时调用既有 Shell 重命名，此处不改布局。
        }
        super::workspace_menu::WorkspaceMenuAction::Refresh =>
        {
            let item_snapshot = state.refresh()?; // 刷新后的 Shell 事实。
            return reconcile_workspace_environment(workspace, runtime, &item_snapshot, true, &[]).map_err(|error| DesktopItemError::workspace_reconciliation_failed(&error));
        }
        super::workspace_menu::WorkspaceMenuAction::Layout(command) => command,
        super::workspace_menu::WorkspaceMenuAction::Weather =>
        {
            // 空白菜单没有来源与城市绑定，创建出的格子进入未选来源状态；创建入口已发布新快照。
            super::execute_create_weather_tile(app, None, monitor_id.to_string()).map_err(|message| DesktopItemError::shell_operation_failed(&message))?;
            return workspace.snapshot().map_err(|error| DesktopItemError::shell_operation_failed(&error));
        }
        super::workspace_menu::WorkspaceMenuAction::FolderPortal =>
        {
            // 页面菜单与原生菜单、注册表菜单共用同一条入口：选目录后由创建入口提交并发布新快照。
            super::create_folder_portal_from_menu(app, monitor_id.to_string()).map_err(|message| DesktopItemError::shell_operation_failed(&message))?;
            return workspace.snapshot().map_err(|error| DesktopItemError::shell_operation_failed(&error));
        }
        super::workspace_menu::WorkspaceMenuAction::Settings =>
        {
            // 与托盘、注册表菜单同一个设置窗入口。
            crate::backend::app::tray::set_settings_visible(app, true).map_err(|error| DesktopItemError::shell_operation_failed(&error.to_string()))?;
            return workspace.snapshot().map_err(|error| DesktopItemError::shell_operation_failed(&error));
        }
    }; // 进入现有事务路径的命令。
    let before_revision = snapshot.revision; // 判断产品菜单动作是否创建新统一时间线分支的修订号。
    let next = workspace.apply_on_monitor(Some(monitor_id), command).map_err(|error| DesktopItemError::shell_operation_failed(&error))?;
    if next.revision != before_revision
    {
        state.clear_redo_history()?;
    }
    Ok(next)
}

/// 枚举 transport 共享的桌面项目快照。
pub(crate) fn refresh_desktop_item_snapshot(state: &DesktopItemState) -> Result<DesktopItemSnapshot, DesktopItemError> { state.refresh() }

/// 返回本地事件轮询使用的当前桌面项目快照。
pub(crate) fn read_desktop_item_snapshot(state: &DesktopItemState) -> Result<DesktopItemSnapshot, DesktopItemError> { state.snapshot() }

/// 启动 250 ms 合并窗口和拖动结束门槛后的 Shell 变化协调。
pub fn start_desktop_item_change_monitor(app: AppHandle, changes: Receiver<ShellChangeEvent>)
{
    thread::spawn(move || {
        let mut renames = Vec::new(); // 布局成功提交前保留精确重命名，包括失败期间收到的下一批。
        let mut retry = None;
        loop
        {
            let first_change = match retry {
                Some(delay) => match changes.recv_timeout(delay) {
                    Ok(change) => change,
                    Err(RecvTimeoutError::Timeout) => ShellChangeEvent::Invalidated,
                    Err(RecvTimeoutError::Disconnected) => return,
                },
                None => match changes.recv() { Ok(change) => change, Err(_) => return },
            };
            app.state::<DesktopItemState>().images.invalidate(); // 立即拒绝旧图像结果，不等待通知合并完成。
            // 当前合并窗口内收集的精确重命名事实；来源关闭时协调线程直接结束。
            let merged = merge_change_window(first_change, SHELL_CHANGE_MERGE_BUDGET, || match changes.recv_timeout(SHELL_CHANGE_MERGE_WINDOW)
            {
                Ok(change) => ChangeWait::Received(change),
                Err(RecvTimeoutError::Timeout) => ChangeWait::Quiet,
                Err(RecvTimeoutError::Disconnected) => ChangeWait::Closed,
            });
            if merged.closed
            {
                return;
            }
            renames.extend(merged.renames);
            // 无后续通知也能重试；持续失败时退避到 30 秒，断开事件源立即退出。
            retry = Some(retry.map_or(Duration::from_secs(1), |delay| (delay * 2).min(Duration::from_secs(30))));
            // Shell 最终事实重新枚举后的桌面项目快照。
            app.state::<DesktopItemState>().images.invalidate(); // 合并窗口内的新变化也必须使缓存失效。
            let item_snapshot = match app.state::<DesktopItemState>().refresh()
            {
                Ok(snapshot) => snapshot,
                Err(error) =>
                {
                    crate::log_error!("Shell：变化后桌面项目协调失败，错误：{}", error.message);
                    continue;
                }
            };
            if let Err(error) = app.emit(DESKTOP_ITEM_SNAPSHOT_CHANGED_EVENT, &item_snapshot) {
                crate::log_warn!("Shell：桌面事实事件发布失败：{error}");
            }
            let Some(host) = app.try_state::<Arc<DesktopHostRuntime>>() else {
                publish_workspace_fallback(&app); // 宿主未就绪也保留已有工作区快照的重载兜底。
                continue;
            };
            // 精确重命名和最终枚举共同产生的权威工作区快照。
            let workspace_snapshot = match reconcile_workspace_environment(&app.state::<WorkspaceState>(), &host, &item_snapshot, true, &renames)
            {
                Ok(snapshot) => snapshot,
                Err(error) =>
                {
                    crate::log_error!("Shell：变化协调更新工作区失败，错误：{}", error.message);
                    publish_workspace_fallback(&app); // 协调失败不发新快照，但仍通知常驻按当前快照兜底重载。
                    continue;
                }
            };
            if let Err(error) = app.state::<DesktopItemState>().reconcile_operation_history(&item_snapshot, &renames) {
                crate::log_error!("Shell：操作历史对账失败，错误：{}", error.message);
            }
            let _ = app.emit(WORKSPACE_SNAPSHOT_CHANGED_EVENT, &workspace_snapshot);
            crate::log_debug!("Shell：桌面变化已协调，重命名={}，项目={}，布局修订={}", renames.len(), item_snapshot.items.len(), workspace_snapshot.revision);
            renames.clear();
            retry = None;
        }
    });
}

/// 新 Shell 文件操作提交后清除当前布局重做分支。
pub(crate) fn clear_layout_redo_for_shell_operation(workspace: &WorkspaceState, result: &ShellOperationResult) -> Result<(), DesktopItemError>
{
    if result.operation_id == 0
    {
        return Ok(());
    }
    workspace.clear_redo_history().map_err(|error| DesktopItemError::shell_operation_failed(&error))
}

/// 将一个 Shell 变化事件归并到精确重命名事实集合。
fn collect_shell_change(change: ShellChangeEvent, renames: &mut Vec<(String, String)>)
{
    if let ShellChangeEvent::Renamed { old_reference, new_reference } = change
    {
        renames.push((old_reference, new_reference));
    }
}

/// Shell 变化合并窗口：收到第一条后，继续吸收连续 250 ms 内到达的其余变化。
const SHELL_CHANGE_MERGE_WINDOW: Duration = Duration::from_millis(250);
const SHELL_CHANGE_MERGE_BUDGET: Duration = Duration::from_millis(1_000); // 连续变化风暴也必须每秒落地一次协调。

/// 合并窗口内下一次等待的结果。
enum ChangeWait
{
    /// 合并窗口内又收到一条变化。
    Received(ShellChangeEvent),
    /// 合并窗口安静结束。
    Quiet,
    /// Shell 变化来源已经关闭，协调线程应结束。
    Closed,
}

/// 一次合并窗口收集到的事实。
struct MergedChanges
{
    /// 窗口内全部精确重命名事实。
    renames: Vec<(String, String)>,
    /// Shell 变化来源是否已关闭。
    closed: bool,
}

/// 收到第一条变化后，把合并窗口内的其余变化归并成一次协调所需的精确重命名事实。
fn merge_change_window(first: ShellChangeEvent, budget: Duration, mut wait: impl FnMut() -> ChangeWait) -> MergedChanges
{
    // 当前合并窗口内收集到的精确重命名事实。
    let mut renames = Vec::new();
    collect_shell_change(first, &mut renames);
    // 上限：桌面被连续变化刷屏（新建文件时 Explorer 会成片通知）时，不能无限等「安静」。
    let deadline = std::time::Instant::now() + budget;
    loop
    {
        if std::time::Instant::now() >= deadline
        {
            return MergedChanges { renames, closed: false };
        }
        match wait()
        {
            ChangeWait::Received(change) => collect_shell_change(change, &mut renames),
            ChangeWait::Quiet => return MergedChanges { renames, closed: false },
            ChangeWait::Closed => return MergedChanges { renames, closed: true },
        }
    }
}

#[cfg(test)]
#[path = "desktop_item.test.rs"]
mod tests;

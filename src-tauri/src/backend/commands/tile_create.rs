//! 「在指定显示器创建一个格子」的唯一编排。
//!
//! 数量上限的权威在 `workspace` 创建命令里，类型尺寸的权威在 `component_runtime`；
//! 本模块只把「取显示器 → 定尺寸 → 避让 → 创建前基线 → 创建事务 → 取新实例」这条顺序收成一份，
//! 设置页、桌面菜单、Explorer 菜单与插件入口都走这里，不再各自重排。

use tauri::Manager;

/// 一次创建格子请求：调用方只给事实，顺序与取实例由本模块负责。
pub(crate) struct CreateTile<'a>
{
    /// 组件包身份（`official.*` 或 `plugin.*`）。
    pub component_id: &'a str,
    /// 新实例的初始状态；没有绑定的官方入口传空对象。
    pub state: serde_json::Value,
    /// 目标显示器；`None` 表示当前主显示器。
    pub monitor_id: Option<String>,
    /// 类型级默认尺寸（宽、高，DIP）；`None` 表示公共默认尺寸。
    pub size: Option<(f64, f64)>,
    /// 日志里区分入口（收集箱 / 天气 / 插件 / 功能格子）。
    pub label: &'a str,
}

/// 创建结果：本次新建的实例身份与实际落点显示器。
pub(crate) struct CreatedTile
{
    pub instance_id: String, // 工作区分配的新实例身份。
    pub monitor_id: String,  // 实际落点显示器。
}

/// 在目标显示器创建一个格子并返回本次新建的实例身份。
///
/// 只编排，不做门禁：数量上限由工作区创建命令统一裁决，类型尺寸由调用方按清单算好传进来。
pub(crate) fn create_tile(app: &tauri::AppHandle, request: CreateTile<'_>) -> Result<CreatedTile, String>
{
    let start = std::time::Instant::now(); // 事务前准备耗时：与真机台账的「创建是否慢」同一口径。
    let workspace = app.state::<crate::backend::features::workspace::WorkspaceState>();
    let runtime = super::host_runtime(app)?;
    let monitor_id = match request.monitor_id
    {
        Some(monitor_id) => monitor_id,
        None => super::primary_monitor_id(&runtime)?,
    };
    let (width, height) = request.size.unwrap_or((super::DEFAULT_TILE_WIDTH, super::DEFAULT_TILE_HEIGHT)); // 未声明类型尺寸时用公共默认。
    let bounds = workspace.next_component_bounds(&monitor_id, width, height).map_err(|error| error.message)?;
    // 创建前已存在的实例身份：创建后据此 diff 出本次新提交的那一个。
    let existing = workspace.snapshot().map_err(|error| error.message)?.components.into_iter().filter(|component| component.component_id == request.component_id).map(|component| component.instance_id).collect::<Vec<_>>();
    crate::log_info!("创建格子：{}事务前准备={}ms", request.label, start.elapsed().as_millis());
    let snapshot = super::workspace::execute_apply_workspace_command(app, &workspace, &app.state::<crate::backend::platform::shell::DesktopItemState>(), &runtime, monitor_id.clone(), crate::contracts::WorkspaceCommand::CreateComponent { component_id: request.component_id.to_string(), bounds, state: request.state }).map_err(|error| error.message)?;
    let instance_id = new_instance(request.component_id, &existing, &snapshot.components).ok_or_else(|| format!("格子创建结果缺失：{}", request.component_id))?;
    Ok(CreatedTile { instance_id, monitor_id })
}

/// 从创建后的快照里取本次新建的实例身份：同组件身份，且不在创建前的基线里。
pub(super) fn new_instance(component_id: &str, existing: &[String], components: &[crate::contracts::ComponentInstanceSnapshot]) -> Option<String>
{
    components.iter().find(|component| component.component_id == component_id && !existing.contains(&component.instance_id)).map(|component| component.instance_id.clone())
}

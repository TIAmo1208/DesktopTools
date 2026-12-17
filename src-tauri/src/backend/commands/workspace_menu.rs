use crate::contracts::{DesktopHostMonitor, DesktopItemError, TILE_MIN_HEIGHT, TILE_MIN_WIDTH, WorkspaceCommand, WorkspaceContextMenuTarget, WorkspacePoint, WorkspaceRect, WorkspaceSnapshot};
use crate::backend::platform::windows::{NativeMenuCommand, NativeMenuTarget};

/// 第一个动态移动到围栏命令编号。
const MOVE_TO_FENCE_FIRST: u32 = 0x7000;
/// 将完整选择集合移出围栏命令编号。
const REMOVE_FROM_FENCE: u32 = 0x7800;
/// 切换围栏折叠状态命令编号。
const TOGGLE_FENCE: u32 = 0x7801;
/// 切换围栏排列方式命令编号。
const TOGGLE_FENCE_LAYOUT: u32 = 0x7802;
/// 解散围栏命令编号。
const DISSOLVE_FENCE: u32 = 0x7803;
/// 切换围栏「折叠时自动展开」命令编号。
const TOGGLE_FENCE_AUTO_EXPAND: u32 = 0x780D;
/// 打开围栏「标题显示方式」选择菜单的命令编号（不是领域动作）。
const OPEN_FENCE_TITLE_MODE: u32 = 0x780E;
/// 打开围栏「功能选项显示」选择菜单的命令编号（不是领域动作）。
const OPEN_FENCE_BUTTON_MODE: u32 = 0x780F;
/// 打开围栏「排序方式」选择菜单的命令编号（复用标题栏排序下拉的同一份菜单）。
const OPEN_FENCE_SORT: u32 = 0x7810;
/// 打开围栏标题重命名编辑窗的命令编号（不是领域动作：编辑窗由常驻层创建，提交才走 `RenameFence`）。
pub(crate) const RENAME_FENCE: u32 = 0x7811;
/// 打开桌面文件/快捷方式重命名编辑窗的命令编号（提交走既有 Shell 重命名）。
pub(crate) const RENAME_ITEM: u32 = 0x7812;
/// 在菜单锚点创建围栏命令编号。
const CREATE_FENCE: u32 = 0x7804;
/// 在菜单锚点创建文件夹门户命令编号。
const CREATE_FOLDER_PORTAL: u32 = 0x7808;
/// 新建围栏并收纳完整选择集合的命令编号。
const CREATE_FENCE_WITH_ITEMS: u32 = 0x780B;
/// 在菜单锚点创建天气格子的命令编号。
const CREATE_WEATHER_TILE: u32 = 0x780C;
/// 重新枚举 Shell 项目并协调工作区命令编号。
const REFRESH_ITEMS: u32 = 0x7806;
/// 等待正式设置表面交付后启用的设置命令编号。
const OPEN_SETTINGS: u32 = 0x7807;

/// 一次右键菜单的计划：菜单项、目标与可用动作；渲染与选择由调用方负责。
pub(crate) struct MenuPlan
{
    /// 原生 Shell 目标（决定是否附带系统动词）。
    pub native_target: NativeMenuTarget,
    /// 产品命令列表（按渲染顺序）。
    pub commands: Vec<NativeMenuCommand>,
    /// 本次允许选择的命令编号。
    pub enabled: Vec<u32>,
    /// 目标项目集合（项目菜单用）。
    pub item_ids: Vec<String>,
    /// 目标围栏（围栏菜单用）。
    pub fence_id: Option<String>,
}

/// 菜单返回的产品动作，原生 Shell 动词仍由 Windows 执行。
pub(crate) enum WorkspaceMenuAction
{
    /// 取消或保持布局。
    None,
    /// 重新观察桌面。
    Refresh,
    /// 在菜单目标处创建一个未绑定来源与城市的天气格子。
    Weather,
    /// 选择目录并创建文件夹门户：与注册表菜单、设置页同一个创建入口。
    FolderPortal,
    /// 打开软件设置窗口：与托盘、注册表菜单同一个窗口入口。
    Settings,
    /// 提交单次布局事务。
    Layout(WorkspaceCommand),
    /// 为单个桌面文件或快捷方式请求常驻层打开重命名编辑窗。
    RenameItem { item_id: String },
}

/// 集中菜单快照、可用项、坐标转换与选择结果解释。
pub(super) fn choose_workspace_menu(snapshot: &WorkspaceSnapshot, monitor: &DesktopHostMonitor, target: WorkspaceContextMenuTarget, client_x: f64, client_y: f64, select: impl FnOnce(NativeMenuTarget, i32, i32, Vec<NativeMenuCommand>) -> Result<Option<u32>, DesktopItemError>) -> Result<WorkspaceMenuAction, DesktopItemError>
{
    if !client_x.is_finite() || !client_y.is_finite()
    {
        return Err(DesktopItemError::invalid_selection("菜单锚点坐标无效"));
    }
    // 菜单锚点的屏幕物理坐标（原生 Shell 动词复用同一锚点）。
    let screen_x = monitor.work_x + (client_x * monitor.scale_factor).round() as i32;
    let screen_y = monitor.work_y + (client_y * monitor.scale_factor).round() as i32;
    let mut plan = menu_plan(snapshot, target)?;
    // 命令交出去做渲染，计划本身留下解释选择。
    let commands = std::mem::take(&mut plan.commands);
    let native_target = plan.native_target.clone();
    let selected = select(native_target, screen_x, screen_y, commands)?;
    if let Some(selected) = selected
    {
        return action_for_choice(&plan, selected, snapshot, monitor, client_x, client_y);
    }
    Ok(WorkspaceMenuAction::None)
}

/// 围栏一级菜单里「换成下一级选择菜单」的入口；它本身不是领域动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FenceMenuOpener
{
    /// 标题显示方式（固定显示 / 悬浮隐藏）。
    TitleMode,
    /// 功能选项显示（固定显示 / 悬停显示）。
    ButtonMode,
    /// 排序方式（名称升序 / 名称降序 / 手动）。
    Sort,
}

/// 命令编号 → 围栏下一级菜单入口；不是入口返回 `None`。
pub(crate) fn fence_menu_opener(id: u32) -> Option<FenceMenuOpener>
{
    match id
    {
        OPEN_FENCE_TITLE_MODE => Some(FenceMenuOpener::TitleMode),
        OPEN_FENCE_BUTTON_MODE => Some(FenceMenuOpener::ButtonMode),
        OPEN_FENCE_SORT => Some(FenceMenuOpener::Sort),
        _ => None,
    }
}

/// 构造一次右键菜单的计划；渲染、选择与动作解释都在外面，两边共用同一份规则。
pub(crate) fn menu_plan(snapshot: &WorkspaceSnapshot, target: WorkspaceContextMenuTarget) -> Result<MenuPlan, DesktopItemError>
{
    // 当前菜单目标对应的原生 Shell 目标、产品命令和项目选择。
    let (native_target, product_commands, item_ids, fence_id) = match target
    {
        WorkspaceContextMenuTarget::Items { item_ids } =>
        {
            // 已通过当前 Shell 快照校验的多选稳定引用。
            let references = item_ids.clone();
            if item_ids.is_empty()
            {
                return Err(DesktopItemError::invalid_selection("菜单选择为空"));
            }
            // 当前选择集合全部成员共同支持的产品命令。
            let mut commands = snapshot.fences.iter().take((REMOVE_FROM_FENCE - MOVE_TO_FENCE_FIRST) as usize).enumerate().map(|(index, fence)| NativeMenuCommand { id: MOVE_TO_FENCE_FIRST.saturating_add(index as u32), label: format!("移动到围栏：{}", fence.title), enabled: item_ids.iter().any(|item_id| !fence.members.contains(item_id)), checked: None, danger: false, separator_before: false }).collect::<Vec<_>>();
            commands.insert(0, NativeMenuCommand { id: RENAME_ITEM, label: "重命名".to_string(), enabled: item_ids.len() == 1, checked: None, danger: false, separator_before: false });
            // 当前完整选择集合是否都具有移出围栏能力。
            let can_remove = item_ids.iter().all(|item_id| snapshot.fences.iter().any(|fence| fence.members.contains(item_id)));
            commands.push(NativeMenuCommand { id: REMOVE_FROM_FENCE, label: "移出围栏".to_string(), enabled: can_remove, checked: None, danger: false, separator_before: false });
            commands.push(NativeMenuCommand { id: CREATE_FENCE_WITH_ITEMS, label: "新建围栏并移入".to_string(), enabled: true, checked: None, danger: false, separator_before: false });
            (NativeMenuTarget::Items(references), commands, item_ids, None)
        }
        WorkspaceContextMenuTarget::Fence { fence_id } =>
        {
            // 当前菜单目标围栏权威快照。
            let fence = snapshot.fences.iter().find(|fence| fence.id == fence_id).ok_or_else(|| DesktopItemError::invalid_selection("围栏不存在"))?;
            // 围栏的标题显示方式、功能选项显示与自动展开都读同一张共享外观表，缺省用围栏快照里的值。
            let appearance = snapshot.tile_appearances.get(&format!("fence:{fence_id}"));
            let title_mode = appearance.map_or(crate::contracts::TileTitleMode::Fixed, |appearance| appearance.title_mode);
            let auto_expand = appearance.map_or(fence.auto_expand, |appearance| appearance.auto_expand);
            // 内容与顺序按旧基线 `FenceTile` + `DesktopTileBase`：重命名 → 公共外观组 → 折叠组 → 排序组 → 围栏组。
            // 「重命名」不是领域动作：常驻层打开临时可激活的标题编辑窗，提交才走 `RenameFence`。
            // 「标题显示方式」「功能选项显示」「排序方式」是下一级选择菜单的入口，由常驻层换成对应菜单后再提交。
            (
                NativeMenuTarget::ProductOnly,
                vec![
                    NativeMenuCommand { id: RENAME_FENCE, label: "重命名".to_string(), enabled: true, checked: None, danger: false, separator_before: false },
                    NativeMenuCommand { id: OPEN_FENCE_TITLE_MODE, label: "标题显示方式".to_string(), enabled: true, checked: None, danger: false, separator_before: false },
                    // 旧基线：悬浮标题下不能修改功能选项显示（领域层同样拒绝），置灰并保留该项。
                    NativeMenuCommand { id: OPEN_FENCE_BUTTON_MODE, label: "功能选项显示".to_string(), enabled: title_mode != crate::contracts::TileTitleMode::Hover, checked: None, danger: false, separator_before: false },
                    NativeMenuCommand { id: TOGGLE_FENCE_AUTO_EXPAND, label: "折叠时自动展开".to_string(), enabled: true, checked: Some(auto_expand), danger: false, separator_before: true },
                    NativeMenuCommand { id: TOGGLE_FENCE, label: if fence.collapsed { "展开" } else { "折叠" }.to_string(), enabled: true, checked: None, danger: false, separator_before: false },
                    NativeMenuCommand { id: OPEN_FENCE_SORT, label: "排序方式".to_string(), enabled: true, checked: None, danger: false, separator_before: true },
                    NativeMenuCommand { id: DISSOLVE_FENCE, label: "解除围栏".to_string(), enabled: true, checked: None, danger: true, separator_before: true },
                ],
                Vec::new(),
                Some(fence_id),
            )
        }
        WorkspaceContextMenuTarget::Background => (NativeMenuTarget::Background, vec![NativeMenuCommand { id: CREATE_FENCE, label: "新建围栏".to_string(), enabled: true, checked: None, danger: false, separator_before: false }, NativeMenuCommand { id: CREATE_FOLDER_PORTAL, label: "新建文件夹门户".to_string(), enabled: true, checked: None, danger: false, separator_before: false }, NativeMenuCommand { id: CREATE_WEATHER_TILE, label: "添加天气".to_string(), enabled: true, checked: None, danger: false, separator_before: false }, NativeMenuCommand { id: REFRESH_ITEMS, label: "刷新桌面项目".to_string(), enabled: true, checked: None, danger: false, separator_before: false }, NativeMenuCommand { id: OPEN_SETTINGS, label: "打开设置".to_string(), enabled: true, checked: None, danger: false, separator_before: false }], Vec::new(), None),
    };
    let enabled = product_commands.iter().filter(|command| command.enabled).map(|command| command.id).collect::<Vec<_>>();
    Ok(MenuPlan { native_target, commands: product_commands, enabled, item_ids, fence_id })
}

/// 把选中的命令编号解释成产品动作；编号不在允许集合里即报错。
pub(crate) fn action_for_choice(plan: &MenuPlan, selected: u32, snapshot: &WorkspaceSnapshot, monitor: &DesktopHostMonitor, client_x: f64, client_y: f64) -> Result<WorkspaceMenuAction, DesktopItemError>
{
    let item_ids = plan.item_ids.clone();
    let fence_id = plan.fence_id.clone();
    if !plan.enabled.contains(&selected)
    {
        return Err(DesktopItemError::invalid_selection("菜单返回了不可用的产品动作"));
    }
    if selected == REFRESH_ITEMS
    {
        return Ok(WorkspaceMenuAction::Refresh);
    }
    if selected == OPEN_SETTINGS
    {
        return Ok(WorkspaceMenuAction::Settings);
    }
    if selected == RENAME_ITEM
    {
        if item_ids.len() != 1
        {
            return Err(DesktopItemError::invalid_selection("重命名只支持单选项目"));
        }
        return Ok(WorkspaceMenuAction::RenameItem { item_id: item_ids[0].clone() });
    }

    // 产品菜单动作提交后的单一布局事务。
    let command = if (MOVE_TO_FENCE_FIRST..REMOVE_FROM_FENCE).contains(&selected)
    {
        // 动态移动命令编号对应的目标围栏。
        let target_fence = snapshot.fences.get((selected - MOVE_TO_FENCE_FIRST) as usize).ok_or_else(|| DesktopItemError::invalid_selection("目标围栏不存在"))?;
        WorkspaceCommand::CommitItemDrag { anchor_item_id: item_ids[0].clone(), item_ids, placements: Vec::new(), target_fence_id: Some(target_fence.id.clone()), before_item_id: None, fence_scrolls: Vec::new() }
    }
    else
    {
        match selected
        {
            REMOVE_FROM_FENCE => WorkspaceCommand::CommitItemDrag { anchor_item_id: item_ids[0].clone(), item_ids: item_ids.clone(), placements: snapshot.grid_drop_placements_at(&item_ids, &monitor.id, WorkspacePoint { left: client_x, top: client_y }, false, None, None).map_err(|error| DesktopItemError::workspace_reconciliation_failed(&error))?, target_fence_id: None, before_item_id: None, fence_scrolls: Vec::new() },
            TOGGLE_FENCE =>
            {
                let fence_id = fence_id.expect("围栏菜单命令包含目标围栏");
                let fence = snapshot.fences.iter().find(|fence| fence.id == fence_id).expect("围栏菜单目标已完成校验");
                WorkspaceCommand::SetFenceCollapsed { fence_id, collapsed: !fence.collapsed }
            }
            TOGGLE_FENCE_AUTO_EXPAND =>
            {
                let fence_id = fence_id.expect("围栏菜单命令包含目标围栏");
                let fence = snapshot.fences.iter().find(|fence| fence.id == fence_id).expect("围栏菜单目标已完成校验");
                WorkspaceCommand::SetFenceAutoExpand { fence_id, enabled: !fence.auto_expand }
            }
            TOGGLE_FENCE_LAYOUT =>
            {
                let fence_id = fence_id.expect("围栏菜单命令包含目标围栏");
                let fence = snapshot.fences.iter().find(|fence| fence.id == fence_id).expect("围栏菜单目标已完成校验");
                WorkspaceCommand::SetFenceLayout {
                    fence_id,
                    layout_mode: if fence.layout_mode == crate::contracts::FenceLayoutMode::Tile
                    {
                        crate::contracts::FenceLayoutMode::List
                    }
                    else
                    {
                        crate::contracts::FenceLayoutMode::Tile
                    },
                }
            }
            DISSOLVE_FENCE => WorkspaceCommand::DissolveFence { fence_id: fence_id.expect("围栏菜单命令包含目标围栏") },
            CREATE_WEATHER_TILE => return Ok(WorkspaceMenuAction::Weather),
            CREATE_FOLDER_PORTAL => return Ok(WorkspaceMenuAction::FolderPortal),
            CREATE_FENCE | CREATE_FENCE_WITH_ITEMS =>
            {
                // 当前 CSS 工作区可容纳的新围栏初始边界。
                let viewport_width = monitor.work_width as f64 / monitor.scale_factor;
                // 当前 CSS 工作区可容纳的新围栏初始高度。
                let viewport_height = monitor.work_height as f64 / monitor.scale_factor;
                let width = TILE_MIN_WIDTH.max(320.0_f64.min(viewport_width));
                let height = TILE_MIN_HEIGHT.max(240.0_f64.min(viewport_height));
                let title = format!("新围栏 {}", snapshot.fences.len() + 1); // 与空围栏入口共用默认标题。
                let bounds = WorkspaceRect { left: client_x.clamp(0.0, (viewport_width - width).max(0.0)), top: client_y.clamp(0.0, (viewport_height - height).max(0.0)), width, height }; // 沿用当前显示器的创建边界。
                if selected == CREATE_FENCE_WITH_ITEMS
                {
                    WorkspaceCommand::CreateFenceWithItems { title, bounds, item_ids }
                }
                else
                {
                    WorkspaceCommand::CreateFence { title, bounds }
                }
            }
            _ => return Ok(WorkspaceMenuAction::None),
        }
    };
    Ok(WorkspaceMenuAction::Layout(command))
}

/// 菜单动作自检：为背景与围栏两类目标列出每个可用项解释出的动作名，供无界面验证。
/// 不创建窗口、不改布局，只在进程内走同一份 plan 与解释规则。
pub(crate) fn selftest_report() -> serde_json::Value
{
    let monitor = DesktopHostMonitor { id: "selftest".into(), name: "自检".into(), primary: true, x: 0, y: 0, width: 1920, height: 1080, work_x: 0, work_y: 0, work_width: 1920, work_height: 1040, scale_factor: 1.0, dpi: 96 };
    let mut snapshot = WorkspaceSnapshot::default();
    let fence = crate::contracts::FenceSnapshot { id: "selftest-fence".into(), title: "自检围栏".into(), monitor_id: monitor.id.clone(), projection_monitor_id: None, projection_bounds: None, bounds: WorkspaceRect { left: 40.0, top: 40.0, width: 320.0, height: 240.0 }, members: Vec::new(), layout_mode: crate::contracts::FenceLayoutMode::Tile, scroll_top: 0.0, collapsed: false, auto_expand: false, last_expanded_height: 240.0, z_index: 1, sort_mode: Default::default() };
    snapshot.fences.push(fence);
    let mut report = serde_json::Map::new();
    for (label, target) in [("background", WorkspaceContextMenuTarget::Background), ("fence", WorkspaceContextMenuTarget::Fence { fence_id: "selftest-fence".into() })]
    {
        let Ok(plan) = menu_plan(&snapshot, target)
        else
        {
            report.insert(label.to_string(), serde_json::json!("计划失败"));
            continue;
        };
        let mut entries = Vec::new();
        for command in plan.commands.iter().filter(|command| command.enabled)
        {
            // 围栏一级菜单里的三个入口会在常驻层换成下一级选择菜单，不是领域动作，单独标注。
            let action = match crate::backend::commands::workspace_menu::fence_menu_opener(command.id)
            {
                Some(_) if plan.fence_id.is_some() => "submenu",
                None if command.id == RENAME_FENCE && plan.fence_id.is_some() => "rename-editor",
                _ => match action_for_choice(&plan, command.id, &snapshot, &monitor, 100.0, 100.0)
                {
                    Ok(WorkspaceMenuAction::Layout(_)) => "layout",
                    Ok(WorkspaceMenuAction::Refresh) => "refresh",
                    Ok(WorkspaceMenuAction::Weather) => "weather",
                    Ok(WorkspaceMenuAction::FolderPortal) => "folder-portal",
                    Ok(WorkspaceMenuAction::Settings) => "settings",
                    Ok(WorkspaceMenuAction::RenameItem { .. }) => "rename-item",
                    Ok(WorkspaceMenuAction::None) => "none",
                    Err(_) => "rejected",
                },
            };
            entries.push(serde_json::json!({ "label": command.label, "action": action }));
        }
        report.insert(label.to_string(), serde_json::Value::Array(entries));
    }
    serde_json::Value::Object(report)
}

#[cfg(test)]
#[path = "workspace_menu.test.rs"]
mod tests;

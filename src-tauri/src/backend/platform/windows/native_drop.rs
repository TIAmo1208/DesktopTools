// 原生宿主的 OLE 投放目标：把资源管理器里的文件拖进围栏/门户。
//
// 几何来源是常驻命中图（`HitScene::regions`），不另建一套几何；
// 文件事实与布局提交复用 `DesktopDropPort`，与页面路径同一套编排。
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use windows::Win32::Foundation::{E_FAIL, HWND, POINTL};
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_MOVE, DROPEFFECT_NONE, IDropTarget};
use windows::Win32::System::SystemServices::{MK_CONTROL, MODIFIERKEYS_FLAGS};

use super::drop_target::{DropHandler, DropPhase, create_drop_target, filesystem_drop_items, wait_transfer};

/// 一屏的投放几何快照：命中图变更后由常驻循环整体替换。
#[derive(Clone, Default)]
pub(crate) struct DropScene
{
    /// 该屏显示器稳定身份。
    pub monitor_id: String,
    /// 工作区原点（屏幕物理像素横坐标）。
    pub work_x: i32,
    /// 工作区原点（屏幕物理像素纵坐标）。
    pub work_y: i32,
    /// 显示缩放。
    pub scale: f64,
    /// 当前命中区域（工作区 DIP）。
    pub regions: Vec<crate::contracts::HitRegion>,
}

/// 常驻循环与 OLE 投放线程共用的几何槽位。
pub(crate) type DropSceneHandle = Arc<Mutex<DropScene>>;

/// 指针下的投放目标：取包含该点且优先级最高的区域。
pub(crate) fn region_at(regions: &[crate::contracts::HitRegion], x: f64, y: f64) -> Option<&crate::contracts::HitRegion>
{
    regions.iter().filter(|region| x >= region.left && x < region.left + region.width && y >= region.top && y < region.top + region.height).max_by_key(|region| region.priority)
}

/// 外部投放的落点：围栏与组件（含门户）落到内容，空白桌面与既有项目落到网格插入。
///
/// 背景与既有项目本来就在工作区层被 `target_at` 接住（`workspace-background` / 既有
/// `desktop-item` 会给网格插入位置），OLE 层不能先把它们拒掉，否则资源管理器拖到空白桌面
/// 会被判为不可放置。
fn accepts(region: &crate::contracts::HitRegion) -> bool { matches!(region.kind.as_str(), "fence" | "component" | "workspace-background" | "desktop-item") }

/// 屏幕物理像素 → 该屏工作区 DIP。
fn to_dip(scene: &DropScene, point: &POINTL) -> (f64, f64)
{
    let scale = if scene.scale > 0.0 { scene.scale } else { 1.0 };
    ((f64::from(point.x) - f64::from(scene.work_x)) / scale, (f64::from(point.y) - f64::from(scene.work_y)) / scale)
}

/// 在宿主窗口注册投放目标；返回的接口必须由调用方持有到窗口销毁。
pub(crate) fn install(hwnd: HWND, app: tauri::AppHandle, scene: DropSceneHandle) -> Result<IDropTarget, String>
{
    use tauri::Manager;
    let factory = app.try_state::<crate::backend::drop_bridge::DesktopDropFactory>().ok_or("原生投放端口工厂未注册")?;
    let port = factory(app.clone());
    let handler: DropHandler = Rc::new(move |phase: DropPhase<'_>| -> windows::core::Result<DROPEFFECT>
    {
        match phase
        {
            DropPhase::Enter(data, keys, point, allowed) =>
            {
                crate::log_info!("原生投放诊断：Enter 来源允许效果={}，修饰键={}", allowed.0, keys.0);
                if filesystem_drop_items(data).is_none_or(|items| items.is_empty())
                {
                    return Ok(DROPEFFECT_NONE);
                }
                let effect = hover(&scene, point, allowed, keys)?;
                crate::log_info!("原生投放：Enter 允许={}，协商={}", allowed.0, effect.0);
                Ok(effect)
            }
            DropPhase::Over(keys, point, allowed) => hover(&scene, point, allowed, keys),
            DropPhase::Leave => Ok(DROPEFFECT_NONE),
            DropPhase::Drop(data, keys, point, effect) =>
            {
                crate::log_info!("原生投放诊断：Drop 建议效果={}，修饰键={}", effect.0, keys.0);
                drop_files(&port, &app, &scene, data, keys, point, effect)
            }
        }
    });
    let target = create_drop_target(Some(hwnd), handler);
    unsafe { windows::Win32::System::Ole::RegisterDragDrop(hwnd, &target) }.map_err(|error| format!("注册原生投放目标失败：{error}"))?;
    Ok(target)
}

/// 悬停效果：指针落在围栏、组件、空白桌面或既有项目上才显示可投放。
fn hover(scene: &DropSceneHandle, point: &POINTL, allowed: DROPEFFECT, keys: MODIFIERKEYS_FLAGS) -> windows::core::Result<DROPEFFECT>
{
    let guard = scene.lock().map_err(|_| windows::core::Error::new(E_FAIL, "投放几何不可用"))?;
    let (x, y) = to_dip(&guard, point);
    if !region_at(&guard.regions, x, y).is_some_and(accepts)
    {
        return Ok(DROPEFFECT_NONE);
    }
    // 与页面路径同一套协商：同盘默认移动、Ctrl 复制、Shift 移动、Alt 拒绝。
    Ok(super::drop_target::negotiated_effect(allowed, keys, DROPEFFECT_MOVE, false))
}

/// 释放：预检 → 真实文件传输（可选）→ 提交布局；任一步失败都不留半成品。
fn drop_files(port: &Arc<dyn crate::backend::drop_bridge::DesktopDropPort>, app: &tauri::AppHandle, scene: &DropSceneHandle, data: &windows::Win32::System::Com::IDataObject, keys: MODIFIERKEYS_FLAGS, point: &POINTL, effect: DROPEFFECT) -> windows::core::Result<DROPEFFECT>
{
    use windows::Win32::System::Ole::DROPEFFECT_MOVE;
    let Some(sources) = filesystem_drop_items(data).filter(|items| !items.is_empty())
    else
    {
        return Ok(DROPEFFECT_NONE);
    };
    let input = {
        let guard = scene.lock().map_err(|_| windows::core::Error::new(E_FAIL, "投放几何不可用"))?;
        let (x, y) = to_dip(&guard, point);
        if !region_at(&guard.regions, x, y).is_some_and(accepts)
        {
            return Ok(DROPEFFECT_NONE);
        }
        // 释放时冻结的业务输入：显示器、指针与当前几何。
        crate::backend::drop_bridge::DropInput { monitor_id: guard.monitor_id.clone(), pointer: crate::contracts::WorkspacePoint { left: x, top: y }, regions: guard.regions.clone(), scrolls: Vec::new() }
    };
    let copy_all = keys.0 & MK_CONTROL.0 != 0;
    // 执行效果同样按来源允许集合协商：只有协商出移动才真的移动文件。
    let move_effect = super::drop_target::negotiated_effect(effect, keys, DROPEFFECT_MOVE, false) == DROPEFFECT_MOVE;
    match complete(port, app, data, input, sources, copy_all, move_effect)
    {
        Ok(succeeded) =>
        {
            if !succeeded
            {
                return Ok(DROPEFFECT_NONE);
            }
            if move_effect
            {
                // 移动必须回报给来源：先声明实际执行，再声明逻辑结果，否则来源认为未完成而回滚。
                use windows::Win32::UI::Shell::{CFSTR_LOGICALPERFORMEDDROPEFFECT, CFSTR_PERFORMEDDROPEFFECT};
                let _ = super::shell::set_drop_effect(data, CFSTR_PERFORMEDDROPEFFECT, DROPEFFECT_NONE);
                let _ = super::shell::set_drop_effect(data, CFSTR_LOGICALPERFORMEDDROPEFFECT, DROPEFFECT_MOVE);
                return Ok(DROPEFFECT_MOVE);
            }
            Ok(DROPEFFECT_COPY)
        }
        Err(error) =>
        {
            crate::log_warn!("原生投放：处理失败：{error}");
            Ok(DROPEFFECT_NONE)
        }
    }
}

/// 与页面路径一致的编排：预检、按目标做真实文件传输、再提交布局。
fn complete(port: &Arc<dyn crate::backend::drop_bridge::DesktopDropPort>, app: &tauri::AppHandle, data: &windows::Win32::System::Com::IDataObject, input: crate::backend::drop_bridge::DropInput, sources: Vec<String>, copy_all: bool, move_effect: bool) -> Result<bool, String>
{
    let snapshot = port.snapshot()?;
    let Some(plan) = port.prepare_external(snapshot, input, sources, copy_all)?
    else
    {
        return Ok(false);
    };
    let has_transfers = !plan.transfers.is_empty(); // 只有真实文件传输才改变文件系统。
    let completed = if !has_transfers
    {
        crate::contracts::ShellOperationResult { operation_id: 0, completed_at_unix_micros: 0, kind: crate::contracts::ShellOperationKind::Paste, aborted: false, operation_error: None, reversible: true, permanent: false, effect: None, items: Vec::new(), message: "已有桌面项目仅调整布局".into() }
    }
    else
    {
        use tauri::Manager;
        let state = app.state::<crate::backend::platform::shell::DesktopItemState>();
        let effect = if move_effect { windows::Win32::System::Ole::DROPEFFECT_MOVE } else { DROPEFFECT_COPY };
        let pending = match plan.portal_root.clone()
        {
            Some(directory) => state.begin_folder_drop_transfer(effect, plan.transfers.clone(), directory),
            None => state.begin_drop_transfer(data, effect, plan.transfers.clone()),
        }
        .map_err(|error| error.message)?;
        wait_transfer(pending).unwrap_or_else(|error| crate::contracts::ShellOperationResult { operation_id: 0, completed_at_unix_micros: 0, kind: crate::contracts::ShellOperationKind::Paste, aborted: false, operation_error: Some(E_FAIL.0), reversible: false, permanent: false, effect: Some(if move_effect { "移动" } else { "复制" }.into()), items: Vec::new(), message: format!("文件结果无法完整确认：{error}") })
    };
    // 提交前冻结读数：端口会消费计划与文件结果。
    let existing = plan.existing.len();
    let transfers = plan.transfers.len();
    let completed_items = completed.items.len();
    let (succeeded, committed, _operation) = port.complete_external(plan, completed);
    crate::log_info!("原生投放：existing={existing}，transfers={transfers}，完成项={completed_items}，成功={}，已提交布局={}", u8::from(succeeded), u8::from(committed));
    if committed
    {
        crate::log_info!("原生投放：外部项目已进入工作区");
    }
    Ok(succeeded)
}

#[cfg(test)]
mod tests
{
    use super::*;

    /// 造一个区域。
    fn region(id: &str, kind: &str, left: f64, top: f64, priority: i32) -> crate::contracts::HitRegion
    {
        crate::contracts::HitRegion { id: id.into(), kind: kind.into(), left, top, width: 100.0, height: 100.0, priority, target_path: None }
    }

    /// 命中取最高优先级；只有围栏与组件接受投放。
    #[test]
    fn region_at_prefers_priority_and_only_layout_targets_accept()
    {
        let regions = vec![region("background", "workspace-background", 0.0, 0.0, 1), region("fence", "fence", 10.0, 10.0, 50), region("item", "desktop-item", 20.0, 20.0, 70)];
        assert_eq!(region_at(&regions, 25.0, 25.0).map(|found| found.id.as_str()), Some("item"), "优先级最高者胜出");
        assert!(region_at(&regions, 25.0, 25.0).is_some_and(accepts), "既有项目接受投放（工作区层再校验插入位置）");
        assert_eq!(region_at(&regions, 15.0, 15.0).map(|found| found.id.as_str()), Some("fence"));
        assert!(region_at(&regions, 15.0, 15.0).is_some_and(accepts), "围栏接受投放");
        assert_eq!(region_at(&regions, 500.0, 500.0).map(|found| found.id.as_str()), None, "区域外没有目标");
    }

    /// 悬停效果：围栏、既有项目与空白桌面都可投放；只有区域外不可投放。
    #[test]
    fn hover_effect_follows_regions()
    {
        let scene: DropSceneHandle = Arc::new(Mutex::new(DropScene { monitor_id: "m".into(), work_x: 0, work_y: 0, scale: 1.0, regions: vec![region("background", "workspace-background", 0.0, 0.0, 1), region("fence", "fence", 100.0, 100.0, 50), region("item", "desktop-item", 300.0, 100.0, 70)] }));
        // 围栏内：可投放。
        assert_eq!(hover(&scene, &POINTL { x: 150, y: 150 }, DROPEFFECT(3), MODIFIERKEYS_FLAGS(0)).unwrap(), DROPEFFECT_MOVE, "同盘来源允许移动时协商出移动");
        // 既有项目与空白桌面：同样可投放（工作区层按网格插入处理）。
        assert_eq!(hover(&scene, &POINTL { x: 350, y: 150 }, DROPEFFECT(3), MODIFIERKEYS_FLAGS(0)).unwrap(), DROPEFFECT_MOVE);
        assert_eq!(hover(&scene, &POINTL { x: 20, y: 20 }, DROPEFFECT(3), MODIFIERKEYS_FLAGS(0)).unwrap(), DROPEFFECT_MOVE);
        // 区域外：不可投放。
        assert_eq!(hover(&scene, &POINTL { x: 5000, y: 5000 }, DROPEFFECT(3), MODIFIERKEYS_FLAGS(0)).unwrap(), DROPEFFECT_NONE);
    }

    /// 修饰键与来源允许集合决定最终效果：Ctrl 复制、Shift 移动、Alt 拒绝，来源只允许复制时只能是复制。
    #[test]
    fn hover_effect_honours_modifiers_and_source_whitelist()
    {
        use windows::Win32::System::Ole::MK_ALT;
        use windows::Win32::System::SystemServices::{MK_CONTROL, MK_SHIFT};
        let scene: DropSceneHandle = Arc::new(Mutex::new(DropScene { monitor_id: "m".into(), work_x: 0, work_y: 0, scale: 1.0, regions: vec![region("fence", "fence", 100.0, 100.0, 50)] }));
        let point = POINTL { x: 150, y: 150 };
        let both = DROPEFFECT(3); // 来源允许复制 + 移动。
        assert_eq!(hover(&scene, &point, both, MODIFIERKEYS_FLAGS(0)).unwrap(), DROPEFFECT_MOVE, "同盘默认移动");
        assert_eq!(hover(&scene, &point, both, MODIFIERKEYS_FLAGS(MK_CONTROL.0)).unwrap(), DROPEFFECT_COPY, "Ctrl 复制");
        assert_eq!(hover(&scene, &point, both, MODIFIERKEYS_FLAGS(MK_SHIFT.0)).unwrap(), DROPEFFECT_MOVE, "Shift 移动");
        assert_eq!(hover(&scene, &point, both, MODIFIERKEYS_FLAGS(MK_ALT)).unwrap(), DROPEFFECT_NONE, "Alt 拒绝");
        assert_eq!(hover(&scene, &point, DROPEFFECT_COPY, MODIFIERKEYS_FLAGS(0)).unwrap(), DROPEFFECT_COPY, "来源只允许复制");
    }

    /// 缩放与工作区原点都参与 DIP 换算。
    #[test]
    fn dip_conversion_uses_work_origin_and_scale()
    {
        let scene = DropScene { monitor_id: "m".into(), work_x: -1920, work_y: 40, scale: 1.5, regions: Vec::new() };
        let (x, y) = to_dip(&scene, &POINTL { x: -1800, y: 190 });
        assert!((x - 80.0).abs() < 1e-6, "横向：(-1800 - -1920) / 1.5 = 80");
        assert!((y - 100.0).abs() < 1e-6, "纵向：(190 - 40) / 1.5 = 100");
    }
}

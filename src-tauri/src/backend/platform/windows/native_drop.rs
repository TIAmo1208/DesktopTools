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
    let query=port.clone();let receive=port.clone();let local=port.clone();
    let handler=phase_handler(scene,move|region,monitor| {
        let snapshot=query.snapshot()?;
        if snapshot.folder_portals.iter().any(|p|p.id==region.id && p.monitor_id==monitor){return Ok(Target::Portal);}
        Ok(match query.content_target(&snapshot,region,monitor)?.as_deref(){Some(super::drop_content::COLLECT)=>Target::Collect,Some(super::drop_content::MEDIA)=>Target::Music,_=>Target::Reject})
    },move|region,monitor,paths| {
        // 格子空白无文档名；不能把组件类型当收集项文件名。
        receive.receive_content(region,monitor,None,crate::backend::features::collect::IncomingContent::Files(paths),"copy".into(),None).map(|v|v.processed>0)
    },move|input,session,free| {
        let snap=local.snapshot()?;
        local.commit_internal(snap,input,session.item_ids.clone(),&session.pointer_offset,free,session.source_positions.as_deref())
    },move|data,input,sources,keys,effect| {
        let ok=complete(&port,&app,data,input,sources,keys.0 & MK_CONTROL.0!=0,effect==DROPEFFECT_MOVE)?;
        if !ok{return Ok(DROPEFFECT_NONE);}
        if effect==DROPEFFECT_MOVE {
            use windows::Win32::UI::Shell::{CFSTR_LOGICALPERFORMEDDROPEFFECT,CFSTR_PERFORMEDDROPEFFECT};
            let _=super::shell::set_drop_effect(data,CFSTR_PERFORMEDDROPEFFECT,DROPEFFECT_NONE);
            let _=super::shell::set_drop_effect(data,CFSTR_LOGICALPERFORMEDDROPEFFECT,DROPEFFECT_MOVE);
        }
        Ok(effect)
    });
    let target = create_drop_target(Some(hwnd), handler);
    unsafe { windows::Win32::System::Ole::RegisterDragDrop(hwnd, &target) }.map_err(|error| format!("注册原生投放目标失败：{error}"))?;
    Ok(target)
}

#[derive(Clone,Copy,PartialEq,Eq)]
pub(crate) enum Target {Layout,Portal,Collect,Music,Reject}

/// Enter 时冻结来源格式，Over 只用几何和能力；Drop 复核真实来源、目标及授权再执行。
pub(crate) fn phase_handler(
    scene:DropSceneHandle,
    query:impl Fn(&crate::contracts::HitRegion,&str)->Result<Target,String>+'static,
    receive:impl Fn(crate::contracts::HitRegion,String,Vec<String>)->Result<bool,String>+'static,
    commit:impl Fn(crate::backend::drop_bridge::DropInput,&super::drop_target::SourceDragSession,bool)->Result<bool,String>+'static,
    layout:impl Fn(&windows::Win32::System::Com::IDataObject,crate::backend::drop_bridge::DropInput,Vec<String>,MODIFIERKEYS_FLAGS,DROPEFFECT)->Result<DROPEFFECT,String>+'static,
)->DropHandler {
    use std::cell::RefCell;
    // 每个 OLE 目标同一时刻只有一段 Enter/Over/Drop；Leave 即清理，跨目标重新查询。
    let offer=RefCell::new(None);let source_mask=std::cell::Cell::new(DROPEFFECT_NONE);let internal=std::cell::Cell::new(false);let cached=RefCell::new(None::<(String,String,Target)>);
    Rc::new(move |phase| {
        let (data,keys,point,allowed)=match phase {
            DropPhase::Leave=>{internal.set(false);offer.replace(None);cached.replace(None);return Ok(DROPEFFECT_NONE);},
            DropPhase::Enter(d,k,p,a)=>{source_mask.set(a);internal.set(super::drop_target::source_drag_session(d).is_some_and(|s|!s.portal_source && s.collect_names.is_none()));cached.replace(None);offer.replace(filesystem_drop_items(d).filter(|v|!v.is_empty()).map(|v|super::drop_content::file_targets(&v)));(None,k,p,a)},
            DropPhase::Over(k,p,a)=>(None,k,p,a), DropPhase::Drop(d,k,p,a)=>(Some(d),k,p,a),
        };
        // 源端各阶段只可收窄本会话授权；修饰键只选动作，不扩大授权。下一次 Enter 重新开始。
        let allowed=allowed & source_mask.get();source_mask.set(allowed);
        if allowed==DROPEFFECT_NONE || offer.borrow().is_none(){return Ok(DROPEFFECT_NONE);}
        let (region,monitor,x,y,regions)={let g=scene.lock().map_err(|_|windows::core::Error::new(E_FAIL,"投放几何不可用"))?;
            let (x,y)=to_dip(&g,point);let Some(r)=region_at(&g.regions,x,y).filter(|r|accepts(r))else{return Ok(DROPEFFECT_NONE)};
            (r.clone(),g.monitor_id.clone(),x,y,data.is_some().then(||g.regions.clone()))};
        let target=if region.kind!="component"{Target::Layout}else{
            let prev=cached.borrow().as_ref().filter(|(id,m,_)|id==&region.id && m==&monitor).map(|t|t.2);
            if let (None,Some(t))=(data,prev){t}else{let t=query(&region,&monitor).unwrap_or(Target::Reject);cached.replace(Some((region.id.clone(),monitor.clone(),t)));t}
        };
        let preferred=match target {Target::Layout|Target::Portal=>DROPEFFECT_MOVE,Target::Collect|Target::Music=>DROPEFFECT_COPY,Target::Reject=>return Ok(DROPEFFECT_NONE)};
        let effect=super::drop_target::negotiated_effect(if matches!(target,Target::Layout|Target::Portal){allowed}else{allowed&DROPEFFECT_COPY},keys,preferred,internal.get() && target==Target::Layout && keys.0 & MK_CONTROL.0==0);
        if effect==DROPEFFECT_NONE{return Ok(effect);}
        let required=match target {Target::Music=>Some(super::drop_content::MEDIA),Target::Collect=>Some(super::drop_content::COLLECT),_=>None};
        if let Some(r)=required && !offer.borrow().as_ref().is_some_and(|v|v.contains(&r)){return Ok(DROPEFFECT_NONE);}
        let Some(data)=data else{return Ok(effect)};
        let Some(paths)=filesystem_drop_items(data).filter(|v|!v.is_empty())else{return Ok(DROPEFFECT_NONE)};
        let result=if let Some(r)=required {
            if !super::drop_content::file_targets(&paths).contains(&r){return Ok(DROPEFFECT_NONE);}
            receive(region,monitor,paths).map(|ok|if ok{DROPEFFECT_COPY}else{DROPEFFECT_NONE})
        } else {
            let input=crate::backend::drop_bridge::DropInput{monitor_id:monitor,pointer:crate::contracts::WorkspacePoint{left:x,top:y},regions:regions.unwrap_or_default(),scrolls:Vec::new()};
            if internal.get() && target==Target::Layout && keys.0 & MK_CONTROL.0==0 && effect==DROPEFFECT_MOVE {
                let Some(s)=super::drop_target::source_drag_session(data).filter(|s|!s.portal_source && s.collect_names.is_none()) else {return Ok(DROPEFFECT_NONE)};
                commit(input,&s,keys.0 & windows::Win32::System::Ole::MK_ALT!=0).map(|ok|{if ok{s.layout_committed.store(true,std::sync::atomic::Ordering::Release);}DROPEFFECT_NONE}) // 只改布局，不通知来源删除文件。
            }else{layout(data,input,paths,keys,effect)}
        };
        match result {Ok(e)=>Ok(e),Err(err)=>{crate::log_warn!("原生投放：释放拒绝：{err}");Ok(DROPEFFECT_NONE)}}
    })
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

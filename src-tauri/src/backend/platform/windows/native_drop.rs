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
    /// 已绘制的收集行；只在确定顶层组件后查询，不参与跨格子优先级。
    pub collect_rows: std::collections::HashMap<String, Vec<crate::contracts::HitRegion>>,
    /// 当前允许投放的围栏及指针；OLE 离开或拒绝时清除。
    pub fence_pointer: Option<(String, (f32, f32))>,
    /// 最近一次绘制的临时滚动位置，只有投到该围栏才随事务提交。
    pub fence_scroll: Option<crate::contracts::WorkspaceFenceScroll>,
    pub committed_scroll: Option<crate::contracts::WorkspaceFenceScroll>, // 仅布局成功提交时确认。
    pub dragged: Vec<String>, // 滚动后重算插入线时排除源组。
    /// 本次拖放是否按复制提交（按住 Ctrl）。复制不排除源组，预览排除集合必须跟着变。
    pub copying: bool,
    pub open_fences: std::collections::HashSet<String>, // 当前屏实际展开的围栏，与可见成员一起发布。
    /// 本次拖动是否来自本进程（桌面内部调位置）。预览只有外部投放才显示「用 %1 打开」：
    /// 内部拖动的提交走 `commit_internal`，永远不会启动程序，预览必须和它一致。
    pub internal: bool,
}

/// 已确认目标的描边及可选插入线，均为工作区 DIP。
pub(crate) type FenceFrame = (crate::contracts::WorkspaceRect, Option<crate::contracts::WorkspaceRect>);
impl DropScene {
    pub(crate) fn fence_frame(&self, fence: &crate::contracts::FenceSnapshot, _hit: &crate::contracts::HitRegion, point:(f64,f64)) -> Option<FenceFrame> {
        let outer=self.regions.iter().find(|r|r.id==fence.id && r.kind=="fence")?;
        // 复制提交时源项目仍留在原地、副本另插：排除集合为空，和 `copy_all` 的真实提交保持一致。
        let excluded = self.excluded();
        // 与 `drop_before_item_at` 同一个函数：预览画的就是提交会落的位置。
        // 指针在围栏本体之外时只有描边、没有插入线，所以这里不能整体返回 None。
        let line = crate::backend::drop_bridge::fence_insertion(fence, &self.regions, point, excluded).and_then(|(_, line)| line);
        Some((crate::contracts::WorkspaceRect {left:outer.left,top:outer.top,width:outer.width,height:outer.height},line))
    }

    /// 预览要从成员序里排除的来源：移动排除源组，复制不排除。
    fn excluded(&self) -> &[String] { if self.copying { &[] } else { &self.dragged } }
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
pub(crate) fn install(hwnd: HWND, app: tauri::AppHandle, scene: DropSceneHandle, preview: impl Fn(Option<(crate::contracts::WorkspaceRect, Option<crate::contracts::WorkspaceRect>)>) + 'static) -> Result<IDropTarget, String>
{
    use tauri::Manager;
    let factory = app.try_state::<crate::backend::drop_bridge::DesktopDropFactory>().ok_or("原生投放端口工厂未注册")?;
    let port = factory(app.clone());
    let query=port.clone();let receive=port.clone();let local=port.clone();
    let preview_port = port.clone();
    let collect_default_app = app.clone();
    let collect_default = move || -> String {
        collect_default_app.try_state::<crate::preferences::SettingsState>().and_then(|state| state.preferences().ok()).map(|preferences| preferences.collect_file_import_mode).unwrap_or_else(|| "copy".into())
    }; // 每次 Enter/Over/Drop 读取权威偏好，设置刚改完的默认操作立即生效。
    let internal_scene = scene.clone();
    let external_scene = scene.clone();
    let handler=phase_handler(scene.clone(),move|region,monitor| {
        let snapshot=query.snapshot()?;
        if snapshot.folder_portals.iter().any(|p|p.id==region.id && p.monitor_id==monitor){return Ok(Target::Portal);}
        Ok(match query.content_target(&snapshot,region,monitor)?.as_deref(){Some(super::drop_content::COLLECT)=>Target::Collect,Some(super::drop_content::MEDIA)=>Target::Music,_=>Target::Reject})
    },move|region,monitor,target_name,content,mode,_names| {
        // 先在 COM 回调内取得自有数据，再在后台收入；等待期间沿用 OLE 消息泵。
        let port = receive.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        tauri::async_runtime::spawn_blocking(move || { let _ = tx.send(port.receive_content(region,monitor,target_name,content,mode,_names)); });
        wait_transfer(rx)
    },move|input,session,free| {
        let snap=local.snapshot()?;
        let scroll=input.scrolls.first().cloned();
        // 指针压在程序图标中央：内部拖动与外部投放一致，用该程序打开拖来的文件，不改布局也不动文件。
        // 拖到自己身上（指针还压着自己）不算：那是放下就结束的原地拖动。
        if let Some(program)=crate::backend::features::workspace::open_with_at(&input.pointer,&input.regions,&snap).filter(|program|!session.item_ids.iter().any(|id| id==program))
        {
            crate::log_info!("原生投放：用 {program} 打开 {} 项（桌面内部拖动）",session.item_ids.len());
            super::shell::open_with_program(&program,&session.item_ids)?;
            return Ok(false);
        }
        let committed=local.commit_internal(snap,input,session.item_ids.clone(),&session.pointer_offset,free,session.source_positions.as_deref())?;
        if committed && let Ok(mut g)=internal_scene.lock() { g.committed_scroll=scroll; }
        Ok(committed)
    },move|data,input,sources,keys,effect| {
        let scroll=input.scrolls.first().cloned();
        let (ok,committed)=complete(&port,&app,data,input,sources,keys.0 & MK_CONTROL.0!=0,effect==DROPEFFECT_MOVE)?;
        if committed && let Ok(mut g)=external_scene.lock() { g.committed_scroll=scroll; }
        if !ok{return Ok(DROPEFFECT_NONE);}
        if effect==DROPEFFECT_MOVE {
            use windows::Win32::UI::Shell::{CFSTR_LOGICALPERFORMEDDROPEFFECT,CFSTR_PERFORMEDDROPEFFECT};
            let _=super::shell::set_drop_effect(data,CFSTR_PERFORMEDDROPEFFECT,DROPEFFECT_NONE);
            let _=super::shell::set_drop_effect(data,CFSTR_LOGICALPERFORMEDDROPEFFECT,DROPEFFECT_MOVE);
        }
        Ok(effect)
    },collect_default);
    // 模态 DoDragDrop 期间常驻外层泵不运行，必须在 Over 回调内投递独立视觉层。
    let session = std::cell::RefCell::new(None);
    let description = super::drop_target::DropHint::default();
    let target = create_drop_target(Some(hwnd), Rc::new(move |phase| {
        use windows::Win32::UI::Shell::{DROPIMAGE_COPY,DROPIMAGE_MOVE,DROPIMAGE_NONE,DROPIMAGE_INVALID};
        let point = match &phase {
            DropPhase::Enter(data, keys, p, _) => {
                let mut ids = super::drop_target::source_drag_session(data).filter(|s| !s.portal_source && s.collect_names.is_none()).map(|s| s.item_ids.clone()).unwrap_or_default();
                // 外部来源（资源管理器等）没有本进程的拖放会话：路径就是桌面项目的 id，
                // 把已经在目标围栏里的那些也当成来源，否则预览会画「追加」，而释放按「同围栏无插入意图」什么都不做。
                if ids.is_empty()
                {
                    ids = filesystem_drop_items(data).unwrap_or_default();
                }
                if let Ok(mut g)=scene.lock() { g.dragged.clone_from(&ids); g.copying = keys.0 & MK_CONTROL.0 != 0; }
                session.replace(preview_port.snapshot().ok());
                description.enter(data);
                Some(**p)
            }
            // Ctrl 可以中途按下/松开：复制效果每次 Over 都重新判定，预览排除集合随之变化。
            DropPhase::Over(keys, p, _) => {
                if let Ok(mut g)=scene.lock() { g.copying = keys.0 & MK_CONTROL.0 != 0; }
                Some(**p)
            }
            _ => {
                description.leave();
                if let Ok(mut g) = scene.lock() {
                    let keep = if let DropPhase::Drop(_,_,p,_) = &phase {
                        let pos=to_dip(&g,p);
                        g.fence_scroll.as_ref().is_some_and(|scroll| region_at(&g.regions,pos.0,pos.1).is_some_and(|r| (r.kind=="fence" && r.id==scroll.fence_id) || (r.kind=="desktop-item" && session.borrow().as_ref().is_some_and(|snapshot| snapshot.fences.iter().any(|f| f.id==scroll.fence_id && f.members.contains(&r.id))))))
                    } else { false };
                    if !keep { g.fence_scroll=None; }
                    g.fence_pointer = None;
                    g.dragged.clear();
                    g.copying = false;
                }
                session.replace(None); preview(None); None
            }
        };
        let effect = handler(phase);
        if let Some(p) = point {
            let mut hint = if effect.as_ref().is_ok_and(|e| *e != DROPEFFECT_NONE) { (DROPIMAGE_INVALID,"",String::new()) } else { (DROPIMAGE_NONE,"不能放置",String::new()) };
            let mut fence_pointer = None;
            let frame = effect.as_ref().ok().filter(|e| **e != DROPEFFECT_NONE).and_then(|e| {
                let s = session.borrow(); let snapshot = s.as_ref()?;
                let g = scene.lock().ok()?; let point = to_dip(&g,&p);
                let hit = region_at(&g.regions,point.0,point.1)?;
                let fence = snapshot.fences.iter().find(|f| (hit.kind == "fence" && f.id == hit.id) || (hit.kind == "desktop-item" && f.members.contains(&hit.id)));
                let dest = fence.map(|f| if f.title.is_empty() {"围栏"} else {f.title.as_str()}).unwrap_or(if hit.kind == "component" { "文件夹门户" } else { "桌面" });
                hint = if let Some(c) = snapshot.components.iter().find(|c| c.instance_id == hit.id) {
                    if c.component_id == "official.music-control" { (DROPIMAGE_COPY,"播放媒体",String::new()) } else { (DROPIMAGE_COPY,"收入到收集箱",String::new()) }
                // 落点中心是程序图标就提示「用程序打开」：来源不参与判定，桌面内部拖动同样成立；
                // 指针压着被拖的那一枚自己时不算，那是原地放下。
                } else if let Some(program) = crate::backend::features::workspace::open_with_at(&crate::contracts::WorkspacePoint { left: point.0, top: point.1 }, &g.regions, snapshot).filter(|program| !g.dragged.iter().any(|id| id == program)) {
                    // 落点就是程序图标：画出图标自身，不再画插在线——松手是打开程序，不是插入。
                    let label = std::path::Path::new(&program).file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
                    hint = (DROPIMAGE_COPY, "用 %1 打开", label);
                    return Some((crate::contracts::WorkspaceRect { left: hit.left, top: hit.top, width: hit.width, height: hit.height }, None));
                } else if *e == DROPEFFECT_MOVE { (DROPIMAGE_MOVE,"移动到 %1",dest.into()) } else { (DROPIMAGE_COPY,"复制到 %1",dest.into()) };
                // 门户也给落位反馈：OLE 拖动期间收不到 `WM_MOUSEMOVE`，门户的悬停高亮
                // 永远等不到触发，用户看到的就是「拖到门户上没反应」。这里直接描出门户本体。
                if hit.kind == "component" && snapshot.folder_portals.iter().any(|portal| portal.id == hit.id)
                {
                    return Some((crate::contracts::WorkspaceRect { left: hit.left, top: hit.top, width: hit.width, height: hit.height }, None));
                }
                let fence = fence?;
                fence_pointer = Some((fence.id.clone(), (point.0 as f32, point.1 as f32)));
                // Enter 时的快照不随临时展开变化。只有渲染端已发布内容区，才允许显示插入反馈。
                if !g.open_fences.contains(&fence.id) { return None; }
                g.fence_frame(fence,hit,point)
            });
            if let Ok(mut g) = scene.lock() { g.fence_pointer = fence_pointer; }
            description.show(hint);
            preview(frame);
        }
        effect
    }));
    unsafe { windows::Win32::System::Ole::RegisterDragDrop(hwnd, &target) }.map_err(|error| format!("注册原生投放目标失败：{error}"))?;
    Ok(target)
}

#[derive(Clone,Copy,PartialEq,Eq)]
pub(crate) enum Target {Layout,Portal,Collect,Music,Reject}

/// 收集箱只对真实完成整批移动的结果声明已处理；部分成功、超限回退或证明写入失败都退回 COPY 保留来源。
pub(super) fn collect_receipt_effect(effect: DROPEFFECT, received: &crate::backend::features::collect::ReceiveResult, expected_sources: usize, confirm_move: impl FnOnce() -> bool) -> DROPEFFECT
{
    if received.processed == 0 { return DROPEFFECT_NONE; }
    if effect != DROPEFFECT_MOVE { return effect; }
    if received.moved_every_source(expected_sources) && confirm_move()
    {
        DROPEFFECT_MOVE
    }
    else
    {
        DROPEFFECT_COPY
    }
}

/// Enter 时冻结来源格式，Over 只用几何和能力；Drop 复核真实来源、目标及授权再执行。
pub(crate) fn phase_handler(
    scene:DropSceneHandle,
    query:impl Fn(&crate::contracts::HitRegion,&str)->Result<Target,String>+'static,
    receive:impl Fn(crate::contracts::HitRegion,String,Option<String>,crate::backend::features::collect::IncomingContent,String,Option<Vec<String>>)->Result<crate::backend::features::collect::ReceiveResult,String>+'static,
    commit:impl Fn(crate::backend::drop_bridge::DropInput,&super::drop_target::SourceDragSession,bool)->Result<bool,String>+'static,
    layout:impl Fn(&windows::Win32::System::Com::IDataObject,crate::backend::drop_bridge::DropInput,Vec<String>,MODIFIERKEYS_FLAGS,DROPEFFECT)->Result<DROPEFFECT,String>+'static,
    collect_default:impl Fn()->String+'static,
)->DropHandler {
    use std::cell::RefCell;
    // 每个 OLE 目标同一时刻只有一段 Enter/Over/Drop；Leave 即清理，跨目标重新查询。
    let offer=RefCell::new(None);let source_mask=std::cell::Cell::new(DROPEFFECT_NONE);let internal=std::cell::Cell::new(false);let collect_origin=std::cell::Cell::new(false);let cached=RefCell::new(None::<(String,String,Target)>);
    Rc::new(move |phase| {
        let (data,keys,point,allowed)=match phase {
            DropPhase::Leave=>{internal.set(false);collect_origin.set(false);if let Ok(mut g)=scene.lock(){g.internal=false;}offer.replace(None);cached.replace(None);return Ok(DROPEFFECT_NONE);},
            DropPhase::Enter(d,k,p,a)=>{source_mask.set(a);internal.set(super::drop_target::source_drag_session(d).is_some_and(|s|!s.portal_source && s.collect_names.is_none()));collect_origin.set(super::drop_target::collect_drag_origin(d));if let Ok(mut g)=scene.lock(){g.internal=internal.get();}cached.replace(None);let paths=filesystem_drop_items(d).unwrap_or_default();offer.replace(Some((!paths.is_empty(),super::drop_content::offer(d,&paths).targets)));(None,k,p,a)},
            DropPhase::Over(k,p,a)=>(None,k,p,a), DropPhase::Drop(d,k,p,a)=>(Some(d),k,p,a),
        };
        // 源端各阶段只可收窄本会话授权；修饰键只选动作，不扩大授权。下一次 Enter 重新开始。
        let allowed=allowed & source_mask.get();source_mask.set(allowed);
        if allowed==DROPEFFECT_NONE || offer.borrow().is_none(){return Ok(DROPEFFECT_NONE);}
        let (region,monitor,x,y,regions,row)={let g=scene.lock().map_err(|_|windows::core::Error::new(E_FAIL,"投放几何不可用"))?;
            let (x,y)=to_dip(&g,point);let Some(r)=region_at(&g.regions,x,y).filter(|r|accepts(r))else{return Ok(DROPEFFECT_NONE)};
            let row = data.and_then(|_|g.collect_rows.get(&r.id)).and_then(|rows| region_at(rows,x,y)).map(|row|row.id.clone());
            (r.clone(),g.monitor_id.clone(),x,y,data.is_some().then(||g.regions.clone()),row)};
        let target=if region.kind!="component"{Target::Layout}else{
            let prev=cached.borrow().as_ref().filter(|(id,m,_)|id==&region.id && m==&monitor).map(|t|t.2);
            if let (None,Some(t))=(data,prev){t}else{let t=query(&region,&monitor).unwrap_or(Target::Reject);cached.replace(Some((region.id.clone(),monitor.clone(),t)));t}
        };
        // 收集项拖出只面向外部目标：本进程任一收集箱的 Enter/Over/Drop 都必须拒绝，不能进入内部复制或追加。
        if target==Target::Collect && collect_origin.get(){return Ok(DROPEFFECT_NONE);}
        let preferred=match target {Target::Layout|Target::Portal=>DROPEFFECT_MOVE,Target::Collect|Target::Music=>DROPEFFECT_COPY,Target::Reject=>return Ok(DROPEFFECT_NONE)};
        let effect=if target==Target::Collect {
            let Some((choice,_))=super::drop_target::collect_drop_choice(&collect_default(),allowed,keys) else{return Ok(DROPEFFECT_NONE);};
            choice
        } else {
            super::drop_target::negotiated_effect(if matches!(target,Target::Layout|Target::Portal){allowed}else{allowed&DROPEFFECT_COPY},keys,preferred,internal.get() && target==Target::Layout && keys.0 & MK_CONTROL.0==0)
        }; // 收集箱支持默认操作与拖动时的显式修饰键，三种效果都真实反映到收入方式。
        if effect==DROPEFFECT_NONE{return Ok(effect);}
        let required=match target {Target::Music=>Some(super::drop_content::MEDIA),Target::Collect=>Some(super::drop_content::COLLECT),_=>None};
        if !offer.borrow().as_ref().is_some_and(|(files,targets)| required.map_or(*files, |r| targets.contains(&r))) {return Ok(DROPEFFECT_NONE);}
        let Some(data)=data else{return Ok(effect)};
        let paths=filesystem_drop_items(data).unwrap_or_default();
        let result=if let Some(r)=required {
            let current=super::drop_content::offer(data,&paths);
            if !current.targets.contains(&r){return Ok(DROPEFFECT_NONE);}
            // 拖入收入只接受外部内容；收集项来源已在目标判定处拒绝，不再把 collect_names 交给业务。
            let mode=if target==Target::Collect {super::drop_target::collect_mode_for_effect(effect).unwrap_or("copy")} else {"copy"}; // 音乐投放不写收集箱，沿用复制标记。
            let expected_sources=paths.len();
            super::drop_content::extract(data,paths,&current).and_then(|content|receive(region,monitor,row.filter(|_| target==Target::Collect),content,mode.to_string(),None)).map(|received| {
                if target!=Target::Collect{return if received.processed==0{DROPEFFECT_NONE}else{DROPEFFECT_COPY};}
                // 超限回退链接、跳过或部分失败时源文件仍需保留；不能把部分成功谎报为整批移动。
                collect_receipt_effect(effect,&received,expected_sources,||super::shell::confirm_target_performed_move(data))
            })
        } else {
            if paths.is_empty(){return Ok(DROPEFFECT_NONE);}
            let input=crate::backend::drop_bridge::DropInput{monitor_id:monitor,pointer:crate::contracts::WorkspacePoint{left:x,top:y},regions:regions.unwrap_or_default(),scrolls:scene.lock().ok().and_then(|g| g.fence_scroll.clone()).into_iter().collect()};
            if internal.get() && target==Target::Layout && keys.0 & MK_CONTROL.0==0 && effect==DROPEFFECT_MOVE {
                let Some(s)=super::drop_target::source_drag_session(data).filter(|s|!s.portal_source && s.collect_names.is_none()) else {return Ok(DROPEFFECT_NONE)};
                commit(input,&s,keys.0 & windows::Win32::System::Ole::MK_ALT!=0).map(|ok|{if ok{s.layout_committed.store(true,std::sync::atomic::Ordering::Release);}DROPEFFECT_NONE}) // 只改布局，不通知来源删除文件。
            }else{layout(data,input,paths,keys,effect)}
        };
        match result {
            Ok(e)=>Ok(e),
            Err(err)=>{crate::log_warn!("原生投放：释放拒绝：{err}");Ok(DROPEFFECT_NONE)}
        }
    })
}

/// 与页面路径一致的编排：预检、按目标做真实文件传输、再提交布局。
fn complete(port: &Arc<dyn crate::backend::drop_bridge::DesktopDropPort>, app: &tauri::AppHandle, data: &windows::Win32::System::Com::IDataObject, input: crate::backend::drop_bridge::DropInput, sources: Vec<String>, copy_all: bool, move_effect: bool) -> Result<(bool,bool), String>
{
    let snapshot = port.snapshot()?;
    // 拖到应用/程序图标上：交给程序自己打开，既不移动文件也不改布局。
    // 判定只看扩展名与当前快照成员，不做 Shell 解析，回调里不留 IO。
    if let Some(program) = crate::backend::features::workspace::open_with_at(&input.pointer, &input.regions, &snapshot)
    {
        crate::log_info!("原生投放：用 {program} 打开 {} 项", sources.len());
        return match super::shell::open_with_program(&program, &sources)
        {
            Ok(()) => Ok((true, false)),
            Err(error) =>
            {
                crate::log_warn!("原生投放：打开失败：{error}");
                Ok((false, false))
            }
        };
    }
    let Some(plan) = port.prepare_external(snapshot, input, sources, copy_all)?
    else
    {
        return Ok((false,false));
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
    Ok((succeeded,committed))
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

    /// 指针停在围栏空白或条目中央时仍要显示插入线：位置与「追加到末尾」的落点一致。
    #[test]
    fn fence_frame_shows_append_line_when_pointer_is_not_on_a_member_edge()
    {
        let fence = crate::contracts::FenceSnapshot { id: "fence".into(), title: "围栏".into(), monitor_id: "m".into(), projection_monitor_id: None, projection_bounds: None, bounds: crate::contracts::WorkspaceRect { left: 0.0, top: 0.0, width: 200.0, height: 400.0 }, members: vec!["a".into(), "b".into()], layout_mode: crate::contracts::FenceLayoutMode::List, sort_mode: crate::contracts::FenceSortMode::None, scroll_top: 0.0, collapsed: false, auto_expand: false, last_expanded_height: 400.0, z_index: 1 };
        let body = crate::contracts::HitRegion { id: "fence".into(), kind: "fence".into(), left: 0.0, top: 0.0, width: 200.0, height: 400.0, priority: 50, target_path: None };
        let item = |id: &str, top: f64| crate::contracts::HitRegion { id: id.into(), kind: "desktop-item".into(), left: 0.0, top, width: 100.0, height: 100.0, priority: 70, target_path: None };
        // 插入槽由渲染端按网格几何发布：列表布局逐行一格，槽位与成员同尺。
        let slot = |id: &str, top: f64| crate::contracts::HitRegion { id: id.into(), kind: "fence-slot".into(), left: 0.0, top, width: 100.0, height: 100.0, priority: -1, target_path: None };
        let slots = vec![slot("a", 0.0), slot("b", 100.0)];
        let scene = DropScene { regions: vec![body.clone(), item("a", 0.0), item("b", 100.0), slots[0].clone(), slots[1].clone()], ..Default::default() };
        // 围栏空白处（槽位之外）：命中区是围栏本身，插入线落在最后一个槽的下沿（列表沿纵轴）。
        let (_, line) = scene.fence_frame(&fence, &body, (50.0, 320.0)).expect("围栏内应给出外框");
        let line = line.expect("空白处也要有插入线");
        assert!((line.top - 197.0).abs() < 1e-6, "线贴在最后一个槽的下沿：{}", line.top);
        assert!((line.width - 100.0).abs() < 1e-6, "线宽度等于槽位宽度");
        // 第一个成员的上半区：插到它之前，线贴它的上边缘（列表沿纵轴）。
        let (_, centered) = scene.fence_frame(&fence, &item("a", 0.0), (50.0, 20.0)).expect("围栏内应给出外框");
        assert!((centered.expect("成员上半区有插入线").top - 0.0).abs() < 1e-6, "线贴第一个成员上边缘");
        // 成员上缘会插入到它之前，线贴在该成员上边缘。
        let (_, before) = scene.fence_frame(&fence, &item("b", 100.0), (50.0, 105.0)).expect("围栏内应给出外框");
        assert!((before.expect("上缘有插入线").top - 100.0).abs() < 1e-6, "上缘线画在前一个成员的边缘");
        // 整组来源本来就是这个围栏的成员时，线指向它当前所在的位置，不承诺一次不会发生的移动。
        let inside = DropScene { regions: vec![body.clone(), item("a", 0.0), item("b", 100.0), slots[0].clone(), slots[1].clone()], dragged: vec!["a".into()], ..Default::default() };
        let (_, same_fence) = inside.fence_frame(&fence, &item("a", 0.0), (50.0, 50.0)).expect("围栏内应给出外框");
        assert!((same_fence.expect("拖在自己的上半区仍显示保持位置").top - 100.0).abs() < 1e-6, "线指向剩下成员的上边缘，即保持原序");
        // Ctrl+拖是复制：源项目留在原地、副本另行追加，所以同围栏成员在空白处复制时要画出末尾线。
        let copying = DropScene { regions: vec![body.clone(), item("a", 0.0), item("b", 100.0), slots[0].clone(), slots[1].clone()], dragged: vec!["a".into()], copying: true, ..Default::default() };
        let (_, copied) = copying.fence_frame(&fence, &body, (50.0, 320.0)).expect("围栏内应给出外框");
        assert!((copied.expect("复制要画末尾线").top - 197.0).abs() < 1e-6, "复制同样追加到末尾");
        // 真实末尾被滚出可见区（没有命中区）时不画线：线落在最后一个可见成员后面会承诺一个不会发生的位置。
        let scrolled = DropScene { regions: vec![body.clone(), item("a", 0.0), slots[0].clone()], ..Default::default() };
        let (_, hidden) = scrolled.fence_frame(&fence, &body, (50.0, 320.0)).expect("围栏内应给出外框");
        assert_eq!(hidden, None, "真实末尾不可见时不画末尾线");
    }

    /// 缩放与工作区原点都参与 DIP 换算。
    #[test]
    fn dip_conversion_uses_work_origin_and_scale()
    {
        let scene = DropScene { monitor_id: "m".into(), work_x: -1920, work_y: 40, scale: 1.5, ..Default::default() };
        let (x, y) = to_dip(&scene, &POINTL { x: -1800, y: 190 });
        assert!((x - 80.0).abs() < 1e-6, "横向：(-1800 - -1920) / 1.5 = 80");
        assert!((y - 100.0).abs() < 1e-6, "纵向：(190 - 40) / 1.5 = 100");
    }

    /// 回归：收集来源落桌面收集格时 Enter/Over/Drop 全部拒绝，不调用收入或传输；同格式外部文件仍正常收入。
    #[test]
    fn collect_origin_rejected_by_desktop_collect_target_without_receive()
    {
        use crate::backend::features::collect::IncomingContent;
        use crate::backend::drop_bridge::DropInput;
        use crate::backend::platform::windows::{collect_data_object, drag_test_lock};
        use std::cell::Cell;
        use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
        let _serial = drag_test_lock();
        unsafe { OleInitialize(None) }.unwrap();
        let root = std::env::temp_dir().join(format!("desktop-tools-native-drop-collect-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        std::fs::create_dir_all(&root).unwrap();
        let note = root.join("note.md");
        std::fs::write(&note, "# 正文").unwrap();
        let path = note.to_string_lossy().into_owned();
        let data = collect_data_object(std::slice::from_ref(&path), "正文").expect("收集数据对象应可创建");
        let allowed = DROPEFFECT_COPY | DROPEFFECT_MOVE;
        let keys = MODIFIERKEYS_FLAGS(0);
        let point = POINTL { x: 50, y: 50 };
        let scene: DropSceneHandle = Arc::new(Mutex::new(DropScene { regions: vec![region("collect", "component", 0.0, 0.0, 50)], ..Default::default() }));
        let received = Rc::new(Cell::new(0usize));
        let committed = Rc::new(Cell::new(0usize));
        let laid_out = Rc::new(Cell::new(0usize));
        let handler = phase_handler(scene.clone(), |_, _| Ok(Target::Collect), {
            let received = Rc::clone(&received);
            let path = path.clone();
            move |_region: crate::contracts::HitRegion, _monitor: String, _row: Option<String>, content: IncomingContent, mode: String, names: Option<Vec<String>>| {
                received.set(received.get() + 1);
                assert_eq!(mode, "copy", "未按修饰键且默认复制时收入标记应为复制");
                assert!(names.is_none(), "桌面收入不得收到收集项内部身份");
                assert!(matches!(content, IncomingContent::Files(ref paths) if paths.as_slice() == [path.as_str()]), "外部真实文件应原样交给收入");
                Ok(crate::backend::features::collect::ReceiveResult { processed: 1, ..Default::default() })
            }
        }, {
            let committed = Rc::clone(&committed);
            move |_input: DropInput, _session: &super::super::drop_target::SourceDragSession, _free: bool| { committed.set(committed.get() + 1); Ok(false) }
        }, {
            let laid_out = Rc::clone(&laid_out);
            move |_data: &windows::Win32::System::Com::IDataObject, _input: DropInput, _paths: Vec<String>, _keys: MODIFIERKEYS_FLAGS, _effect: DROPEFFECT| { laid_out.set(laid_out.get() + 1); Ok(DROPEFFECT_COPY) }
        }, || "copy".into());
        // 收集来源：真实登记 collect_names 后，桌面 Collect 目标在 Enter/Over/Drop 都返回 NONE，业务一次也不执行。
        {
            let _origin = super::super::drop_target::SourceDragGuard::register(&data, &["note.md".into()], crate::contracts::WorkspacePoint { left: 0., top: 0. }, false, Some(vec!["note.md".into()]), None).unwrap();
            assert_eq!(handler(DropPhase::Enter(&data, keys, &point, allowed)).unwrap(), DROPEFFECT_NONE);
            assert_eq!(handler(DropPhase::Over(keys, &point, allowed)).unwrap(), DROPEFFECT_NONE);
            assert_eq!(handler(DropPhase::Drop(&data, keys, &point, allowed)).unwrap(), DROPEFFECT_NONE);
            assert_eq!((received.get(), committed.get(), laid_out.get()), (0, 0, 0), "拒收不能调用 receive/commit/layout");
            assert_eq!(handler(DropPhase::Leave).unwrap(), DROPEFFECT_NONE);
        }
        // 外部文件（系统 Shell 数据对象、无本进程源登记）：仍通过 Collect 目标收入，names 为空，效果为 COPY。
        let external = crate::backend::platform::windows::drag_data_object(windows::Win32::Foundation::HWND::default(), std::slice::from_ref(&path), true, None).expect("外部 Shell 数据对象应可创建");
        assert_eq!(handler(DropPhase::Enter(&external, keys, &point, allowed)).unwrap(), DROPEFFECT_COPY, "外部真实文件仍可收入");
        assert_eq!(handler(DropPhase::Over(keys, &point, allowed)).unwrap(), DROPEFFECT_COPY);
        assert_eq!(handler(DropPhase::Drop(&external, keys, &point, allowed)).unwrap(), DROPEFFECT_COPY);
        assert_eq!(received.get(), 1, "仅外部文件调用一次收入");
        assert_eq!((committed.get(), laid_out.get()), (0, 0));
        assert_eq!(handler(DropPhase::Leave).unwrap(), DROPEFFECT_NONE);
        drop(handler);
        drop(external);
        drop(data);
        unsafe { OleUninitialize() };
        std::fs::remove_file(&note).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// 回归：收集项拖出到桌面空白区（本进程 Layout 目标）应正常协商并进入布局/文件传输，而不是只对其他程序可用。
    #[test]
    fn collect_origin_offers_layout_drop_on_workspace_background()
    {
        use crate::backend::drop_bridge::DropInput;
        use crate::backend::platform::windows::{collect_data_object, drag_test_lock};
        use std::cell::Cell;
        use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
        let _serial = drag_test_lock();
        unsafe { OleInitialize(None) }.unwrap();
        let root = std::env::temp_dir().join(format!("desktop-tools-native-drop-layout-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        std::fs::create_dir_all(&root).unwrap();
        let note = root.join("note.md");
        std::fs::write(&note, "# 正文").unwrap();
        let path = note.to_string_lossy().into_owned();
        let data = collect_data_object(std::slice::from_ref(&path), "正文").expect("收集数据对象应可创建");
        let resolved = super::super::drop_target::filesystem_drop_items(&data);
        assert!(resolved.is_some(), "有效收集文件应能被 Shell 解析");
        assert_eq!(resolved, Some(vec![path.clone()]), "桌面应拿到同一个真实文件");
        let allowed = DROPEFFECT_COPY | DROPEFFECT_MOVE;
        let keys = MODIFIERKEYS_FLAGS(0);
        let point = POINTL { x: 50, y: 50 };
        let scene: DropSceneHandle = Arc::new(Mutex::new(DropScene { regions: vec![region("background", "workspace-background", 0.0, 0.0, 1)], ..Default::default() }));
        let laid_out = Rc::new(Cell::new(0usize));
        let handler = phase_handler(scene.clone(), |_, _| Ok(Target::Layout), |_, _, _, _, _, _| Ok(Default::default()), |_, _, _| Ok(false), {
            let laid_out = Rc::clone(&laid_out);
            move |_data: &windows::Win32::System::Com::IDataObject, _input: DropInput, paths: Vec<String>, _keys: MODIFIERKEYS_FLAGS, effect: DROPEFFECT| {
                laid_out.set(laid_out.get() + 1);
                assert_eq!(paths, vec![path.clone()], "桌面布局应拿到完整来源");
                Ok(effect)
            }
        }, || "copy".into());
        {
            let _origin = super::super::drop_target::SourceDragGuard::register(&data, &["note.md".into()], crate::contracts::WorkspacePoint { left: 0., top: 0. }, false, Some(vec!["note.md".into()]), None).unwrap();
            assert_eq!(handler(DropPhase::Enter(&data, keys, &point, allowed)).unwrap(), DROPEFFECT_MOVE, "收集项拖到空白桌面应被接受");
            assert_eq!(handler(DropPhase::Over(keys, &point, allowed)).unwrap(), DROPEFFECT_MOVE);
            assert_eq!(handler(DropPhase::Drop(&data, keys, &point, allowed)).unwrap(), DROPEFFECT_MOVE);
            assert_eq!(laid_out.get(), 1, "释放只调用一次布局/传输");
            let _ = handler(DropPhase::Leave);
        }
        drop(handler);
        drop(data);
        unsafe { OleUninitialize() };
        std::fs::remove_file(&note).unwrap();
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// 回归：只有整批真实移动且 OLE 回执写入成功才报 MOVE，超限回退/部分失败/证明失败均退回 COPY。
    #[test]
    fn collect_receipt_never_reports_unfinished_move()
    {
        use crate::backend::features::collect::{CollectFailure, ReceiveResult};
        use windows::Win32::System::Ole::DROPEFFECT_LINK;
        let complete = ReceiveResult { processed: 2, moved: 2, had_move: true, ..Default::default() };
        assert_eq!(collect_receipt_effect(DROPEFFECT_MOVE, &complete, 2, || true), DROPEFFECT_MOVE);
        assert_eq!(collect_receipt_effect(DROPEFFECT_MOVE, &complete, 2, || false), DROPEFFECT_COPY, "回执写入失败必须保守退回");
        for incomplete in [
            ReceiveResult { processed: 2, moved: 1, had_move: true, ..Default::default() },
            ReceiveResult { processed: 1, moved: 0, had_move: false, ..Default::default() },
            ReceiveResult { processed: 2, moved: 2, skipped: 1, had_move: true, ..Default::default() },
            ReceiveResult { processed: 2, moved: 2, had_move: true, failures: vec![CollectFailure { name: "坏项".into(), error: "失败".into() }], ..Default::default() },
        ]
        {
            let mut confirmed = false;
            assert_eq!(collect_receipt_effect(DROPEFFECT_MOVE, &incomplete, 2, || { confirmed = true; true }), DROPEFFECT_COPY);
            assert!(!confirmed, "没有真实完成整批移动时不得写入已处理 MOVE");
        }
        assert_eq!(collect_receipt_effect(DROPEFFECT_COPY, &complete, 2, || panic!("复制不得确认移动")), DROPEFFECT_COPY);
        assert_eq!(collect_receipt_effect(DROPEFFECT_LINK, &ReceiveResult { processed: 2, moved: 0, ..Default::default() }, 2, || panic!("链接不得确认移动")), DROPEFFECT_LINK);
        assert_eq!(collect_receipt_effect(DROPEFFECT_MOVE, &ReceiveResult::default(), 0, || panic!("没有处理结果不得确认移动")), DROPEFFECT_NONE);
    }
}

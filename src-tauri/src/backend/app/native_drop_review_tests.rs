//! 走 install 用的同一 phase_handler，再经 COM IDropTarget 调用 Enter/Over/Drop。不注册窗口、不搬动鼠标。
use std::{sync::{Arc,Mutex},rc::Rc};
use crate::backend::platform::windows::{drop_target::create_drop_target,native_drop::{phase_handler,Target,DropScene,region_at}};
use windows::Win32::{Foundation::POINTL,System::{Ole::{DROPEFFECT,DROPEFFECT_NONE,DROPEFFECT_COPY,DROPEFFECT_MOVE},SystemServices::{MODIFIERKEYS_FLAGS,MK_CONTROL}}};
use crate::backend::{features::collect,platform::windows as shell};
use std::{cell::Cell,fs};
use windows::Win32::{System::{Com::IDataObject,SystemServices::MK_SHIFT},UI::Shell::{IShellItemArray,BHID_DataObject,SHCreateItemFromParsingName,IShellItem,SHCreateShellItemArrayFromShellItem}};
use windows::core::HSTRING;

#[test]
fn registered_phase_route_negotiates_before_any_content_or_layout_mutation(){
    let _serial = crate::backend::platform::windows::drag_test_lock(); // 真实 OLE 投放路由用例串行。
    shell::initialize_shell_apartment().unwrap();
    let root=std::env::temp_dir().join(format!("dt-phase-{}",crate::backend::infrastructure::tools::time::next_timeline_timestamp()));fs::create_dir(&root).unwrap();
    let note=root.join("note.txt");let song=root.join("sample.wav");let portal=root.join("dest");fs::create_dir(&portal).unwrap();fs::write(&note,b"phase").unwrap();fs::write(&song,b"fixture (no playback)").unwrap();
    let object=|p:&std::path::Path|->IDataObject {let item:IShellItem=unsafe{SHCreateItemFromParsingName(&HSTRING::from(p.as_os_str()),None)}.unwrap();let list:IShellItemArray=unsafe{SHCreateShellItemArrayFromShellItem(&item)}.unwrap();unsafe{list.BindToHandler(None,&BHID_DataObject)}.unwrap()};
    let data=object(&note);let audio=object(&song);
    let mixed=shell::collect_data_object(&[note.to_string_lossy().into_owned(),song.to_string_lossy().into_owned()],"fixture").unwrap();
    let fail=Rc::new(Cell::new(false));let played=Rc::new(Cell::new(0));let fences=Rc::new(Cell::new(0));let config=root.join("config");
    use crate::{backend::features::workspace::WorkspaceState,contracts::{WorkspaceCommand,WorkspaceRect,WorkspacePoint,FenceSortMode,DesktopItem,DesktopItemAvailability}};
    let workspace_path=root.join("workspace.json");let store=Rc::new(WorkspaceState::load_with_components(workspace_path.clone(),&[],&[]).unwrap());
    let sample_ids=[note.to_string_lossy().into_owned(),song.to_string_lossy().into_owned()];
    store.update_item_names(&[DesktopItem{stable_reference:sample_ids[0].clone(),display_name:"Alpha".into(),system_image:None,availability:DesktopItemAvailability::Available},DesktopItem{stable_reference:sample_ids[1].clone(),display_name:"Zulu".into(),system_image:None,availability:DesktopItemAvailability::Available}]).unwrap();
    store.reconcile_items(800.,600.,&sample_ids).unwrap();
    let fence_id=store.apply_on_monitor(Some("primary"),WorkspaceCommand::CreateFence{title:"矩阵".into(),bounds:WorkspaceRect{left:150.,top:0.,width:250.,height:180.}}).unwrap().fences[0].id.clone();
    store.apply(WorkspaceCommand::SetFenceSort{fence_id:fence_id.clone(),sort_mode:FenceSortMode::NameAscending}).unwrap();
    store.apply(WorkspaceCommand::MoveItemToFence{item_id:sample_ids[1].clone(),fence_id:fence_id.clone(),before_item_id:None}).unwrap();
    let scene=Arc::new(Mutex::new(DropScene{internal: false,open_fences: Default::default(),fence_pointer: None, fence_scroll: None, committed_scroll: None, dragged: Vec::new(), copying: false, collect_rows: Default::default(),monitor_id:"primary".into(),work_x:100,work_y:200,scale:1.,regions:[("collect","component"),("music","component"),("folder","component"),(fence_id.as_str(),"fence"),("disabled","component"),("blank","workspace-background")].into_iter().enumerate().map(|(i,(id,kind))|crate::contracts::HitRegion{id:id.into(),kind:kind.into(),left:i as f64*50.,top:0.,width:50.,height:40.,priority:10,target_path:None}).collect()}));
    let check=fail.clone();let music=played.clone();let fc=fences.clone();let ws=store.clone();let native_ws=store.clone();let cfg=config.clone();let dest=portal.clone();
    let handler=phase_handler(scene.clone(),move|r,_|{if check.get(){return Err("fixture:权限已变".into())}Ok(match r.id.as_str(){"collect"=>Target::Collect,"music"=>Target::Music,"folder"=>Target::Portal,_=>Target::Reject})},move|r,_,row,content,mode,_|{
        match r.id.as_str(){"collect"=>collect::receive(&cfg,row.as_deref(),content,&mode,false),"music"=>{assert!(matches!(content, collect::IncomingContent::Files(files) if files.len()==1));music.set(music.get()+1);Ok(collect::ReceiveResult{processed:1,..Default::default()})},_=>panic!("非内容目标进入内容出口")}
    },move|input,source,free| {
        let snapshot=native_ws.snapshot().unwrap();
        crate::backend::app::desktop_drop::apply_layout_drop(&native_ws,snapshot,input,source.item_ids.clone(),&source.pointer_offset,free,source.source_positions.as_deref()).map(|v|v.is_some())
    },move|_,input,files,_,effect|{
        match region_at(&input.regions,input.pointer.left,input.pointer.top).unwrap().id.as_str(){
            "folder"=>{let owner=shell::ShellMenuOwner::create().unwrap();let result=shell::transfer_paths_to_directory(&owner,effect,dest.to_str(),&files)?;if !result.items.iter().any(|i|i.succeeded){eprintln!("fixture 文件夹传输未成功：{result:?}");return Err(format!("fixture 文件夹传输未成功：{result:?}"));}},
            id if id==fence_id=>{assert_eq!(files.len(),1);let rev=ws.snapshot().unwrap();let next=crate::backend::app::desktop_drop::apply_layout_drop(&ws,rev,input,files,&WorkspacePoint{left:0.,top:0.},false,None)?;assert!(next.is_some());fc.set(fc.get()+1)},_=>panic!("被拒目标穿透到布局")};Ok(effect)
    }, || "copy".into());
    let target=create_drop_target(None,handler);
    let phases=|obj:&IDataObject,index:i32,keys:MODIFIERKEYS_FLAGS,allow:DROPEFFECT,mode:&str|{
        let pos=POINTL{x:105+index*50,y:208};let mut e=allow;unsafe{target.DragEnter(obj,keys,pos,&mut e)}.unwrap();let enter=e;
        e=allow;unsafe{target.DragOver(keys,pos,&mut e)}.unwrap();let over=e;
        if mode=="query-fails"{fail.set(true);}if mode=="cancel"{unsafe{target.DragLeave()}.unwrap();}
        e=allow;unsafe{target.Drop(obj,keys,pos,&mut e)}.unwrap();fail.set(false);(enter,over,e)
    };
    let both=DROPEFFECT_COPY|DROPEFFECT_MOVE;let none=(DROPEFFECT_NONE,DROPEFFECT_NONE,DROPEFFECT_NONE);let cp=(DROPEFFECT_COPY,DROPEFFECT_COPY,DROPEFFECT_COPY);let plain=MODIFIERKEYS_FLAGS(0);let ctrl=MODIFIERKEYS_FLAGS(MK_CONTROL.0);
    assert_eq!(phases(&data,0,plain,both,""),cp);assert_eq!(collect::list_existing(&config).unwrap().len(),1);
    assert_eq!(phases(&data,0,plain,DROPEFFECT_MOVE,""),none,"默认复制但来源只允许移动时拒绝，不静默搬走文件");
    let shift=MODIFIERKEYS_FLAGS(MK_SHIFT.0);let collect_point=POINTL{x:105,y:208};let mut negotiated=both;unsafe{target.DragEnter(&data,shift,collect_point,&mut negotiated)}.unwrap();assert_eq!(negotiated,DROPEFFECT_MOVE,"Shift 临时把默认复制切换为移动");negotiated=both;unsafe{target.DragOver(shift,collect_point,&mut negotiated)}.unwrap();assert_eq!(negotiated,DROPEFFECT_MOVE);unsafe{target.DragLeave()}.unwrap();assert!(note.exists(),"仅协商不投放时不能移动文件");
    assert_eq!(phases(&audio,1,plain,both,""),cp);assert_eq!(played.get(),1);assert_eq!(phases(&mixed,1,plain,both,""),none);assert_eq!(phases(&data,1,plain,both,""),none);
    let no_drop=(DROPEFFECT_COPY,DROPEFFECT_COPY,DROPEFFECT_NONE);
    assert_eq!(phases(&data,0,plain,both,"query-fails"),no_drop);assert_eq!(phases(&data,0,plain,both,"cancel"),no_drop);assert_eq!(phases(&data,4,plain,both,""),none);
    assert_eq!(phases(&data,2,ctrl,DROPEFFECT_MOVE,""),none);assert!(!portal.join("note.txt").exists());
    let pt=POINTL{x:105,y:208};let mut e=both;unsafe{target.DragEnter(&data,plain,pt,&mut e)}.unwrap();assert_eq!(e,DROPEFFECT_COPY);
    e=DROPEFFECT_MOVE;unsafe{target.DragOver(plain,pt,&mut e)}.unwrap();assert_eq!(e,DROPEFFECT_NONE);
    e=both;unsafe{target.Drop(&data,plain,pt,&mut e)}.unwrap();assert_eq!(e,DROPEFFECT_NONE,"收窄过的授权不能在Drop重新扩大为复制");
    assert_eq!(phases(&data,2,ctrl,both,""),cp);assert_eq!(fs::read(portal.join("note.txt")).unwrap(),b"phase");
    assert_eq!(phases(&data,3,ctrl,both,""),cp);assert_eq!(fences.get(),1);assert_eq!(played.get(),1);assert_eq!(collect::list_existing(&config).unwrap().len(),1);assert_eq!(fs::read(&note).unwrap(),b"phase");
    // 同一受控数据对象注册为应用内部来源：只挪布局，绝不能叫源删除文件。
    let registered=shell::drop_target::SourceDragGuard::register(&data,&sample_ids[..1],WorkspacePoint{left:4.,top:2.},false,None,Some(vec![WorkspacePoint{left:3.,top:9.}])).unwrap();
    let moved_layout=(DROPEFFECT_MOVE,DROPEFFECT_MOVE,DROPEFFECT_NONE);
    assert_eq!(phases(&data,5,MODIFIERKEYS_FLAGS(windows::Win32::System::Ole::MK_ALT),both,""),moved_layout);assert!(registered.layout_committed());assert_eq!(store.snapshot().unwrap().fences[0].members,[sample_ids[1].clone()]);
    let loose=store.snapshot().unwrap().unclassified_items.into_iter().find(|it|it.stable_reference==sample_ids[0]).unwrap();assert_eq!((loose.position.left,loose.position.top),(251.,6.));
    scene.lock().unwrap().fence_scroll = Some(crate::contracts::WorkspaceFenceScroll { fence_id: store.snapshot().unwrap().fences[0].id.clone(), scroll_top: 24. });
    assert_eq!(phases(&data,3,plain,both,"cancel").2,DROPEFFECT_NONE);
    assert_eq!(store.snapshot().unwrap().fences[0].scroll_top,0.,"取消不得写回临时位置");
    assert_eq!(phases(&data,3,plain,both,""),moved_layout);
    assert_eq!(store.snapshot().unwrap().fences[0].scroll_top,24.,"成功落位才随事务写入滚动");assert_eq!(fs::read(&note).unwrap(),b"phase");drop(registered);
    assert_eq!(store.snapshot().unwrap().fences[0].members,sample_ids);
    // 用真实的纯 Unicode 数据对象走 Enter / Over / Drop；不得穿透到桌面或门户。
    use windows::Win32::System::Com::{FORMATETC, TYMED_HGLOBAL, DVASPECT_CONTENT};
    let text_only: IDataObject = unsafe { windows::Win32::UI::Shell::SHCreateDataObject(None, None, None) }.unwrap();
    let format = FORMATETC { cfFormat: 13, dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32, ..Default::default() };
    let medium = unsafe { mixed.GetData(&format) }.unwrap();
    unsafe { text_only.SetData(&format, &medium, true) }.unwrap();
    assert_eq!(phases(&text_only,5,plain,both,""),none);
    assert_eq!(phases(&text_only,2,plain,both,""),none);
    assert_eq!(phases(&text_only,0,plain,both,""),cp);
    assert!(collect::list_existing(&config).unwrap().iter().any(|item| item.content == "fixture"));
    // 再次落到已有笔记：选中的是同一实例的可见行，不能在空白另建一个条目。
    let target_note = collect::create(&config, "原文").unwrap();
    scene.lock().unwrap().collect_rows.insert("collect".into(), vec![crate::contracts::HitRegion { id: target_note.name.clone(), kind: "collect-row".into(), left: 0., top: 0., width: 12., height: 12., priority: 0, target_path: None }]);
    let count = collect::list_existing(&config).unwrap().len();
    assert_eq!(phases(&text_only,0,plain,both,""),cp);
    let after = collect::list_existing(&config).unwrap();
    assert_eq!(after.len(), count);
    assert!(after.iter().any(|item| item.name == target_note.name && item.content.starts_with("原文") && item.content.ends_with("fixture")));
    let mapping = after.iter().find(|item| item.kind == collect::CollectKind::File).unwrap();
    scene.lock().unwrap().collect_rows.get_mut("collect").unwrap()[0].id.clone_from(&mapping.name);
    assert_eq!(phases(&text_only,0,plain,both,""), no_drop);
    assert_eq!(collect::list_existing(&config).unwrap().len(), count, "投到非文本行不得改投空白");
    drop(text_only);
    drop(target);drop(store);let reopened=WorkspaceState::load_with_components(workspace_path,&[],&[]).unwrap();assert_eq!(reopened.snapshot().unwrap().fences[0].members,sample_ids);drop(reopened);
    drop((audio,data,mixed));shell::uninitialize_shell_apartment();fs::remove_dir_all(root).unwrap();
    eprintln!("phase matrix: collect=1, media destination=1 (simulated), persisted sorted fence=2 members (including existing), portal shell copy=1, unauthorized/rejected/cancelled=0 mutations");
}

#[test]
fn desktop_blank_drop_respects_grab_and_source_geometry_contract(){
    use crate::{backend::app::desktop_drop::{grabbed_position,desktop_placements},contracts::{WorkspacePoint as P,WorkspaceSnapshot}};
    let p=|x,y|P{left:x,top:y};let point=grabbed_position(p(210.,190.),&p(10.,22.));
    let scene:WorkspaceSnapshot=serde_json::from_value(serde_json::json!({"schemaVersion":1,"revision":0,"grid":{"left":0,"top":0,"columnWidth":50,"rowHeight":50,"columns":6,"rows":6},"fences":[],"components":[],"unclassifiedItems":[{"stableReference":"A","monitorId":"m","position":{"left":0,"top":0}},{"stableReference":"B","monitorId":"m","position":{"left":50,"top":0}}]})).unwrap();
    let ids=["A".to_string(),"B".to_string()];
    let place=|ids:&[String],free,geometry:Option<&[P]>|desktop_placements(&scene,ids,"m",point,free,None,geometry).map(|v|v.into_iter().map(|it|it.position).collect::<Vec<_>>());
    assert_eq!(place(&ids[..1],true,None).unwrap(),[p(200.,168.)]);
    assert!(place(&ids,true,None).is_err(),"多项自由落位缺几何不能猜排列");
    assert!(place(&ids,false,Some(&[])).is_err(),"原Web提交缺失声明的几何仍须拒绝");
    assert_eq!(place(&ids,false,None).unwrap(),[p(200.,150.),p(250.,150.)]);
    assert_eq!(place(&ids,true,Some(&[p(50.,35.),p(12.,100.)])).unwrap(),[p(200.,168.),p(162.,233.)]);
}

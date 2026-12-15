//! 只读最后已提交的卡片并在现有岛设备上光栅化可见行；未发布/拿不到帧时不造图。
use super::*;
use crate::native_ui::render::draw::ImageRef;


pub(super) fn collect_snapshot(rt:&IslandRuntime,name:&str,press:(f32,f32))->Option<(ImageRef,(i32,i32))>{
    if rt.geometry.state!=IslandState::Expanded || rt.motion.is_some(){return None;}
    let viewport=Rect::new(0.,0.,rt.geometry.window.width,rt.geometry.window.height);
    let (list,origin)=if let Some(frame)=rt.frames.last(){(frame,(0.,0.))}else{
        let layer=rt.host.last_layer("card:official.collect-box")?;(&layer.list,(layer.rect.x,layer.rect.y))
    };
    // 输入回调与设备所有者同一 STA，重放发生于两次光栅提交之间。
    crop(list,name,viewport,origin,press,rt.dpi,unsafe{&mut *rt.painter},unsafe{&*rt.devices})
}
fn crop(list:&DrawList,name:&str,viewport:Rect,origin:(f32,f32),press:(f32,f32),dpi:DpiScale,painter:&mut Painter,devices:&Devices)->Option<(ImageRef,(i32,i32))>{
    let key=format!("collect-row:{name}");
    let row=list.commands().iter().enumerate().find_map(|(i,c)|match c {DrawCommand::PushClip{rect} if list.tag_at(i)==Some(key.as_str())=>Some(*rect),_=>None})?;
    let viewport=Rect::new(viewport.x-origin.0,viewport.y-origin.1,viewport.width,viewport.height);
    let visible=super::super::workspace_scene::intersect(row,viewport)?;
    painter.drag_row_pixels(devices,list,visible,(press.0-origin.0,press.1-origin.1),dpi)
}

#[test]
fn published_row_replays_only_visible_pixels_and_freezes_off_center_grab(){
    let _apartment=ComApartment::enter().unwrap();let devices=Devices::with_driver(windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP).unwrap();let mut painter=Painter::new().unwrap();
    let mut committed=DrawList::new();let row=Rect::new(10.,20.,40.,24.);
    committed.push(DrawCommand::FillRoundRect{rect:Rect::new(0.,0.,80.,80.),radius:0.,color:Color(0x00ff00ff)});
    committed.push_tagged("collect-row:sample",DrawCommand::PushClip{rect:row});
    committed.push(DrawCommand::FillRoundRect{rect:row,radius:0.,color:Color(0xff0000ff)});
    committed.push(DrawCommand::FillRoundRect{rect:Rect::new(30.,20.,20.,24.),radius:0.,color:Color(0x0000ffff)});committed.push(DrawCommand::PopClip);
    for (dpi,w,h,grab) in [(96,40,20,(6,4)),(144,60,30,(9,6))]{
        let view=Rect::new(100.,224.,80.,56.);let origin=(100.,200.);let press=(116.,228.);let dpi=DpiScale::new(dpi);
        let (image,offset)=crop(&committed,"sample",view,origin,press,dpi,&mut painter,&devices).unwrap();
        assert_eq!((image.width(),image.height(),offset),(w,h,grab));
        let old=image.pixels().to_vec();for row in old.chunks_exact(w as usize*4){assert_eq!(&row[..4],&[0,0,255,255]);assert_eq!(&row[row.len()-4..],&[255,0,0,255]);}
        let mut next=committed.clone();next.push(DrawCommand::FillRoundRect{rect:row,radius:0.,color:Color(0xffffffff)});
        let (changed,_)=crop(&next,"sample",view,origin,press,dpi,&mut painter,&devices).unwrap();assert_ne!(image.pixels(),changed.pixels());assert_eq!(image.pixels(),old);
        assert!(crop(&committed,"removed",view,origin,press,dpi,&mut painter,&devices).is_none());
        eprintln!("published_collect_row dpi={} bgra={}x{} offset={offset:?} frozen_bytes={}",dpi.dpi,w,h,old.len());
    }
}

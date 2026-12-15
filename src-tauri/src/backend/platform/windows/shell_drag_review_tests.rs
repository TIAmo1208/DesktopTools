//! 使用生产闸门与实际 DIB，不启动系统拖放，不操作鼠标或剪贴板。
use super::*;
use super::super::drop_target::DragStartBlocker;
use super::super::shell_image::ShellImage;
use windows::Win32::System::Ole::{DROPEFFECT_COPY,DROPEFFECT_NONE};

#[test]
fn source_gate_claims_once_rejects_reentry_and_releases_after_cancel_or_unwind(){
    let _serial = crate::backend::platform::windows::drag_test_lock(); // 进程级拖放闸门/COM 用例串行。
    use std::cell::Cell;
    let calls=Cell::new(0);
    assert_eq!(run_source_drag_session(false,1,||panic!("释放后不能启动")),Err(DragStartBlocker::ButtonReleased));
    let cancelled=run_source_drag_session(true,1,||{
        assert!(shell_drag_active());calls.set(calls.get()+1);
        assert_eq!(run_source_drag_session(true,1,||panic!("二次源会话进入")),Err(DragStartBlocker::InFlight));
        assert!(shell_drag_active(),"被拒者不能释放持有人");DROPEFFECT_NONE
    });
    assert_eq!(cancelled,Ok(DROPEFFECT_NONE));assert_eq!(calls.get(),1);assert!(!shell_drag_active());
    let failed=std::panic::catch_unwind(||run_source_drag_session(true,1,||panic!("受控启动器异常")));
    assert!(failed.is_err());assert!(!shell_drag_active());
    assert_eq!(run_source_drag_session(true,1,||{calls.set(calls.get()+1);DROPEFFECT_COPY}),Ok(DROPEFFECT_COPY));assert_eq!(calls.get(),2);
}

#[test]
fn shell_dib_preserves_bgra_order_and_unpremultiplies_before_handoff(){
    let _serial = crate::backend::platform::windows::drag_test_lock(); // 进程级拖放闸门/COM 用例串行。
    use windows::Win32::Graphics::Gdi::{BITMAP,GetObjectW};
    // 半透明纯红、纯蓝、各通道不同的颜色、透明黑；第二行取前三种反序以防错误行步长。
    let source=vec![0,0,128,128,128,0,0,128,16,32,64,128,0,0,0,0, 16,32,64,128,128,0,0,128,0,0,128,128,0,0,0,0];
    let image=ShellImage{width:4,height:2,bgra:source,data_url:String::new()};let bitmap=image.drag_bitmap_sized().unwrap();let mut object=BITMAP::default();
    assert_ne!(unsafe{GetObjectW(bitmap.0.into(),std::mem::size_of::<BITMAP>() as i32,Some((&mut object as *mut BITMAP).cast()))},0);
    assert_eq!((object.bmWidth,object.bmHeight.abs(),object.bmBitsPixel),(4,2,32));assert!(!object.bmBits.is_null());
    let row=|i:usize|unsafe{std::slice::from_raw_parts(object.bmBits.cast::<u8>().add(i*object.bmWidthBytes as usize),16)};
    assert_eq!(row(0),[0,0,255,128,255,0,0,128,32,64,128,128,0,0,0,0]);
    assert_eq!(row(1),[32,64,128,128,255,0,0,128,0,0,255,128,0,0,0,0]);
}

/// 只探测自建临时 IDataObject；不访问系统剪贴板，不猜格式号、不解析私有介质。
#[test]
fn enumerate_collect_formats_before_and_after_image_attachment(){
    let _serial = crate::backend::platform::windows::drag_test_lock(); // 进程级拖放闸门/COM 用例串行。
    use windows::Win32::System::{Com::{DATADIR_GET,CoTaskMemFree},DataExchange::GetClipboardFormatNameW};
    fn inspect(data:&IDataObject,stage:&str)->Option<std::collections::BTreeSet<(u16,u32,u32,i32)>>{
        let e=match unsafe{data.EnumFormatEtc(DATADIR_GET.0 as u32)}{Ok(v)=>v,Err(err)=>{eprintln!("{stage} EnumFormatEtc DATADIR_GET={:#010x}",err.code().0);return None}};
        let mut found=std::collections::BTreeSet::new();
        for _ in 0..256 {
            let mut f=FORMATETC::default();let mut n=0;let hr=unsafe{e.Next(std::slice::from_mut(&mut f),Some(&mut n))};
            if n!=1 || hr.is_err(){eprintln!("{stage} EnumFormatEtc next={:#010x} fetched={n}",hr.0);return Some(found);}
            let mut buf=[0u16;256];let len=unsafe{GetClipboardFormatNameW(f.cfFormat.into(),&mut buf)};
            let name=if len>0 {String::from_utf16_lossy(&buf[..len as usize])}else{match f.cfFormat{1=>"CF_TEXT",13=>"CF_UNICODETEXT",15=>"CF_HDROP",_=>"<predefined/unnamed>"}.to_string()};
            let key=(f.cfFormat,f.tymed,f.dwAspect,f.lindex);found.insert(key);
            let fetched=match unsafe{data.GetData(&f)}{Ok(mut m)=>{let returned=m.tymed;unsafe{ReleaseStgMedium(&mut m)};format!("S_OK returned_tymed={returned:#x}")},Err(err)=>format!("{:#010x}",err.code().0)};
            eprintln!("{stage} id={} name={name:?} tymed={:#x} aspect={} index={} GetData={fetched}",key.0,key.1,key.2,key.3);
            if !f.ptd.is_null(){unsafe{CoTaskMemFree(Some(f.ptd.cast()))};}
        }
        panic!("fixture format enumeration did not terminate after 256 entries");
    }
    initialize_shell_apartment().unwrap();
    let root=std::env::temp_dir().join(format!("dt-format-review-{}",crate::backend::infrastructure::tools::time::next_timeline_timestamp()));std::fs::create_dir(&root).unwrap();let path=root.join("sample.txt");std::fs::write(&path,b"sample").unwrap();
    let refs=vec![path.to_string_lossy().into_owned()];let data=collect_data_object(&refs,"sample").unwrap();
    assert!(read_drop_effect(&data, CFSTR_PREFERREDDROPEFFECT).is_none(), "收集箱不替外部目标指定首选操作");
    // 用公开的 Shell 格式读回完整提示，长标签不能拆断 UTF-16 代理对。
    use windows::Win32::UI::Shell::{CFSTR_DROPDESCRIPTION,DROPDESCRIPTION,DROPIMAGE_MOVE,DROPIMAGE_INVALID};
    let label = format!("{}😀", "栏".repeat(258));
    let hint = super::super::drop_target::DropHint::default();
    hint.enter(&data);
    hint.show((DROPIMAGE_MOVE,"移动到 %1",label));
    let fmt = FORMATETC { cfFormat: unsafe{RegisterClipboardFormatW(CFSTR_DROPDESCRIPTION)} as u16,dwAspect:DVASPECT_CONTENT.0,lindex:-1,tymed:TYMED_HGLOBAL.0 as u32,..Default::default() };
    let mut medium=unsafe{data.GetData(&fmt)}.unwrap();
    let desc=unsafe { let h=medium.u.hGlobal; assert!(GlobalSize(h)>=size_of::<DROPDESCRIPTION>()); let p=GlobalLock(h).cast::<DROPDESCRIPTION>(); assert!(!p.is_null()); let d=p.read_unaligned(); let _=GlobalUnlock(h); ReleaseStgMedium(&mut medium); d };
    let decode = |s:&[u16]| String::from_utf16(&s[..s.iter().position(|v|*v==0).unwrap()]).unwrap();
    let message=desc.szMessage; let insert=desc.szInsert; let kind=desc.r#type;
    assert_eq!((kind,decode(&message),decode(&insert)),(DROPIMAGE_MOVE,"移动到 %1".into(),"栏".repeat(258)));
    hint.leave();
    assert_eq!(read_drop_effect(&data,CFSTR_DROPDESCRIPTION).unwrap().0,DROPIMAGE_INVALID.0 as u32);
    let before=inspect(&data,"before");let img=ShellImage{width:4,height:3,bgra:vec![120;48],data_url:String::new()};
    let attached=initialize_drag_image_at(&data,&refs,Some(&img),(1,2));eprintln!("attach={attached:?}");
    let after=inspect(&data,"after");if let (Some(a),Some(b))=(before,after){eprintln!("new DATADIR_GET entries: {:?}",b.difference(&a).collect::<Vec<_>>());}
    drop(data);uninitialize_shell_apartment();std::fs::remove_dir_all(root).unwrap();
    assert!(attached.is_ok(),"合法图像未能附着：{attached:?}");
}

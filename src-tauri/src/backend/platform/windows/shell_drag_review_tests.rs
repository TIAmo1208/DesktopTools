//! 使用生产闸门与实际 DIB，不启动系统拖放，不操作鼠标或剪贴板。
use super::*;
use super::super::drop_target::DragStartBlocker;
use super::super::shell_image::ShellImage;
use windows::Win32::System::Ole::{DROPEFFECT_COPY,DROPEFFECT_LINK,DROPEFFECT_MOVE,DROPEFFECT_NONE};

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
    // 普通拖放的 48×48 DIB 同样只做预乘→直通，并保持 B,G,R,A 通道顺序与顶向下行方向。
    let mut bgra=vec![0u8;48*48*4];bgra[..16].copy_from_slice(&source[..16]);bgra[48*4..48*4+16].copy_from_slice(&source[16..]);
    let image=ShellImage{width:48,height:48,bgra,data_url:String::new()};let bitmap=image.drag_bitmap().unwrap();let mut object=BITMAP::default();
    assert_ne!(unsafe{GetObjectW(bitmap.0.into(),std::mem::size_of::<BITMAP>() as i32,Some((&mut object as *mut BITMAP).cast()))},0);
    assert_eq!((object.bmWidth,object.bmHeight.abs(),object.bmBitsPixel),(48,48,32));assert!(!object.bmBits.is_null());
    let row=|i:usize|unsafe{std::slice::from_raw_parts(object.bmBits.cast::<u8>().add(i*object.bmWidthBytes as usize),16)};
    assert_eq!(row(0),[0,0,255,128,255,0,0,128,32,64,128,128,0,0,0,0]);
    assert_eq!(row(1),[32,64,128,128,255,0,0,128,0,0,255,128,0,0,0,0]);
}

/// 只探测自建临时 IDataObject；收集拖出不替外部目标指定首选效果，目标描述仍走系统格式。
#[test]
fn collect_data_object_leaves_effect_to_external_targets(){
    let _serial = crate::backend::platform::windows::drag_test_lock(); // 进程级拖放闸门/COM 用例串行。
    assert_eq!(drag_allowed_effects(true),DROPEFFECT_COPY,"收集条目只能复制出，外部目标不能拿走收集库底稿");
    assert_eq!(drag_allowed_effects(false),DROPEFFECT_COPY|DROPEFFECT_MOVE|DROPEFFECT_LINK,"普通桌面项目的拖放协商不变");
    initialize_shell_apartment().unwrap();
    let root=std::env::temp_dir().join(format!("dt-format-review-{}",crate::backend::infrastructure::tools::time::next_timeline_timestamp()));std::fs::create_dir(&root).unwrap();let path=root.join("sample.txt");std::fs::write(&path,b"sample").unwrap();
    let refs=vec![path.to_string_lossy().into_owned()];let data=collect_data_object(&refs,"sample").unwrap();
    assert_eq!(read_drop_effect(&data, CFSTR_PREFERREDDROPEFFECT),Some(DROPEFFECT_COPY), "收集箱对外首选复制，目标不得借拖出移走库内源文件");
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
    drop(data);uninitialize_shell_apartment();std::fs::remove_dir_all(root).unwrap();
}

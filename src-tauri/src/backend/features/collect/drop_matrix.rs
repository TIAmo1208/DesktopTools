//! 只碰本测试临时根的真实路径。验证业务和 Shell 后置状态，不模拟用户桌面或默认播放器。
use super::*;
use crate::backend::platform::windows as shell;
use windows::{Win32::{System::{Com::{CoCreateInstance,IPersistFile,CLSCTX_INPROC_SERVER},Ole::{DROPEFFECT_COPY,DROPEFFECT_MOVE,DROPEFFECT_LINK}},UI::Shell::{IShellLinkW,ShellLink}},core::{HSTRING,Interface}};

#[test]
fn temp_files_and_real_shortcuts_have_observable_drop_outcomes() {
    let root=std::env::temp_dir().join(format!("dt-drop-matrix-{}",crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    let _=fs::remove_dir_all(&root);
    let source=root.join("source");let target=root.join("portal").join("sub");let config=root.join("config");
    fs::create_dir_all(&source).unwrap();fs::create_dir_all(&target).unwrap();
    shell::initialize_shell_apartment().unwrap();
    let owner=shell::ShellMenuOwner::create().unwrap();
    let file=source.join("note.txt");let link=source.join("note.lnk");let image=source.join("image.png");let wav=source.join("tone.wav");
    fs::write(&file,b"matrix").unwrap();image::RgbImage::from_pixel(2,2,image::Rgb([10,20,30])).save(&image).unwrap();
    // 有效的单声道 PCM WAV，2 个 8-bit 样本；不启动媒体程序。
    let mut audio=b"RIFF\x26\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x40\x1f\0\0\x01\0\x08\0data\x02\0\0\0".to_vec();audio.extend([128,128]);fs::write(&wav,audio).unwrap();
    {let object:IShellLinkW=unsafe{CoCreateInstance(&ShellLink,None,CLSCTX_INPROC_SERVER)}.unwrap();unsafe{object.SetPath(&HSTRING::from(file.as_os_str()))}.unwrap();let persist:IPersistFile=object.cast().unwrap();unsafe{persist.Save(&HSTRING::from(link.as_os_str()),true)}.unwrap();}
    let paths=|p:&Path|vec![p.to_string_lossy().into_owned()];
    let as_files=|p:&Path|IncomingContent::Files(paths(p));
    // 统一复制偏好：普通文件、快捷方式、图片与媒体都复制到 collect 根目录，不修改外部来源。
    for p in [&file,&link,&image,&wav]{let result=receive(&config,None,as_files(p),"copy",false).unwrap();assert_eq!(result.processed,1);assert!(p.exists() && !result.had_move);}
    let listed=list_existing(&config).unwrap();assert_eq!(listed.len(),4);
    let manifest = manifest::load(&config).unwrap();
    for (p,kind) in [(&file,CollectKind::File),(&link,CollectKind::File),(&image,CollectKind::Image),(&wav,CollectKind::Media)] {
        let name=p.file_name().unwrap().to_string_lossy().into_owned();
        let item=listed.iter().find(|item|item.name==name).unwrap();
        assert_eq!((item.kind,item.storage,item.available),(kind,CollectStorage::RootFile,true));
        assert_eq!(Path::new(item.path.as_ref().unwrap()).parent(),Some(directory(&config).as_path()));
        assert_ne!(item.path.as_ref().unwrap(),p.to_string_lossy().as_ref());
        let entry=manifest.find(&name).unwrap();
        assert_eq!(entry.source.kind,manifest::CollectSourceKind::Copy);
        assert_eq!(entry.source.origin.as_deref(),Some(p.to_string_lossy().as_ref()));
        assert_eq!(fs::read(item.path.as_ref().unwrap()).unwrap(),fs::read(p).unwrap());
    }
    // 媒体只是内容类型，扩展名不决定复制/移动/链接；来源文件仍保持原样。
    let received_image=listed.iter().find(|it|it.kind==CollectKind::Image).unwrap();assert_eq!(fs::read(received_image.path.as_ref().unwrap()).unwrap(),fs::read(&image).unwrap());
    let received_audio=listed.iter().find(|it|it.kind==CollectKind::Media).unwrap();assert_eq!(received_audio.name,"tone.wav");
    let received_shortcut=listed.iter().find(|it|it.kind==CollectKind::File && it.name=="note.lnk").unwrap();assert_eq!(received_shortcut.storage,CollectStorage::RootFile);
    let missing=source.join("missing.txt");let bad=receive(&config,None,as_files(&missing),"copy",false).unwrap();assert_eq!((bad.processed,bad.failures.len()),(0,1));assert_eq!(list_existing(&config).unwrap().len(),4);
    // 批次中首项失败也要推进下一项；完成数以最终结果区分收入和跳过。
    let mut counts = Vec::new();
    let mixed = receive_with_progress(&config, None, IncomingContent::Files(vec![missing.to_string_lossy().into(), source.to_string_lossy().into(), file.to_string_lossy().into()]), "copy", 0, false, |done| counts.push(done)).unwrap();
    assert_eq!((counts, mixed.processed, mixed.skipped, mixed.failures.len()), (vec![1, 2], 1, 1, 1));
    assert_eq!(list_existing(&config).unwrap().len(),5, "目录跳过、缺失失败，其余文件仍成功收入");
    assert!(listed.iter().all(|item| get_item(&config,&item.name).unwrap().available));
    // 音乐验到正式格式白名单，不能声称默认播放器已经播放。
    assert!(shell::drop_content::file_targets(&paths(&wav)).contains(&shell::drop_content::MEDIA));
    for p in [&file,&link,&source,&missing] {assert!(!shell::drop_content::file_targets(&paths(p)).contains(&shell::drop_content::MEDIA));}
    assert!(!shell::drop_content::file_targets(&[paths(&wav)[0].clone(),paths(&file)[0].clone()]).contains(&shell::drop_content::MEDIA));
    // 真实 Shell 复制数据对象到当前深目录，后续移动至另一临时目录；核对源、目标和 .lnk 字节。
    let moved=root.join("moved");fs::create_dir(&moved).unwrap();
    for p in [&file,&link] {let bytes=fs::read(p).unwrap();let dest=target.join(p.file_name().unwrap());
        assert!(shell::transfer_paths_to_directory(&owner,DROPEFFECT_LINK,target.to_str(),&paths(p)).is_err());assert!(p.exists() && !dest.exists());
        let copy=shell::transfer_paths_to_directory(&owner,DROPEFFECT_COPY,target.to_str(),&paths(p)).unwrap();assert!(!copy.aborted && copy.items.iter().any(|it|it.succeeded));assert_eq!(fs::read(&dest).unwrap(),bytes);assert_eq!(fs::read(p).unwrap(),bytes);
        let mv=shell::transfer_paths_to_directory(&owner,DROPEFFECT_MOVE,moved.to_str(),&paths(&dest)).unwrap();assert!(!mv.aborted && mv.items.iter().any(|it|it.succeeded));assert!(!dest.exists());assert_eq!(fs::read(moved.join(p.file_name().unwrap())).unwrap(),bytes);assert!(p.exists());
    }
    drop(owner);shell::uninitialize_shell_apartment();fs::remove_dir_all(root).unwrap();
}

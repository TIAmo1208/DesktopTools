//! 在真正的 Shell STA PrepareDrag 处理器注入畸形位图，验证凭据保存边界而非伪造返回值。
use super::*;
use crate::backend::platform::windows::shell_image::ShellImage;

#[test]
fn failed_collect_drag_image_cannot_publish_or_resurrect_a_token(){
    let _serial = crate::backend::platform::windows::drag_test_lock(); // 真实 Shell STA/拖动图用例串行。
    let runtime=ShellStaRuntime::start().expect("启动独占测试 STA");
    let root=std::env::temp_dir().join(format!("dt-token-test-{}",crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    std::fs::create_dir(&root).unwrap();let path=root.join("sample.txt");std::fs::write(&path,b"sample").unwrap();
    let prepare=|pixels:Vec<u8>| {
        let (reply,recv)=mpsc::sync_channel(0);
        let image=ShellImage{width:2,height:1,bgra:pixels,data_url:String::new()};
        runtime.send(ShellRequest::PrepareDrag{references:vec![path.to_string_lossy().into_owned()],portal_source:false,collect:Some((vec!["sample.txt".into()],"sample".into())),image:Some(std::sync::Arc::new(image)),grab:Some((1,0)),reply}).unwrap();
        recv.recv().unwrap()
    };
    let first=prepare(vec![255;8]).unwrap().unwrap().token;
    assert!(prepare(vec![255;7]).is_err(),"2×1 BGRA 少一字节不应退回普通图标或返回令牌");
    assert!(runtime.take_prepared_drag(first).is_err(),"上一次旧令牌不能因失败复活");
    assert!(runtime.take_prepared_drag(first+1).is_err(),"失败的尝试不能留下可消费令牌");
    let next=prepare(vec![255;8]).unwrap().unwrap().token;assert_eq!(next,first+1,"失败未占用令牌序号");
    runtime.send(ShellRequest::CancelPreparedDrag(next)).unwrap();assert!(runtime.take_prepared_drag(next).is_err());
    drop(runtime);assert_eq!(std::fs::read(&path).unwrap(),b"sample");std::fs::remove_dir_all(root).unwrap();
}

use super::{DesktopHostRuntime, DesktopHostRuntimeData};

use crate::backend::platform::windows::ShellDesktopState;

/// 首次真正接管只发一次 `app-started`：重复提交与退出后重新接管都不再算首次。
#[test]
fn started_event_fires_once_on_first_commit()
{
    // 未接管的初始状态：没有显示器、也没有发过启动事件。
    let runtime = DesktopHostRuntime { data: std::sync::Mutex::new(DesktopHostRuntimeData { shell: ShellDesktopState { def_view: 1, explorer_host: 1, list_view: 2, original_items_visible: true }, native_monitors: Vec::new(), native_committed: false, started_event_sent: false }) };
    assert!(!runtime.note_native_takeover(false), "还没接手时不该发启动事件");
    assert!(runtime.note_native_takeover(true), "第一次接手要发一次");
    assert!(!runtime.note_native_takeover(true), "重复提交不再发");
    assert!(!runtime.note_native_takeover(false), "恢复 Explorer 不算接手");
    assert!(!runtime.note_native_takeover(true), "退出后重新接手仍不补发；启动事件只在进程内首次");
    assert!(runtime.snapshot().expect("快照可读").committed, "接管状态本身照常跟随最后一次写入");
}

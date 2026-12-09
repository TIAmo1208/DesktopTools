use std::sync::Arc;

use tauri::AppHandle;

use tauri::State;

use crate::backend::app::host::DesktopHostRuntime;
use crate::contracts::{DesktopHostError, DesktopHostSnapshot};

/// 返回原生接管状态与逐屏显示器当前权威快照。
#[tauri::command]
pub fn get_desktop_host_snapshot(state: State<'_, Arc<DesktopHostRuntime>>) -> Result<DesktopHostSnapshot, DesktopHostError> { read_desktop_host_snapshot(&state) }

/// 请求正常退出；原生菜单与托盘共用同一入口，不走 transport 命令。
pub(crate) fn exit_desktop_tools(app: AppHandle)
{
    crate::log_info!("应用：请求正常退出");
    app.exit(0);
}

/// transport 共享的宿主快照读取。
pub(crate) fn read_desktop_host_snapshot(runtime: &DesktopHostRuntime) -> Result<DesktopHostSnapshot, DesktopHostError> { runtime.snapshot() }

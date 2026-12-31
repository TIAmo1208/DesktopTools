//! 原生桌面接管状态与逐屏显示器快照。
//!
//! 旧逐屏 WebView2 桌面宿主已随原生渲染删除：这里只保留设置窗「运行状态」与工作区命令需要的
//! 最小状态——显示器来自系统枚举，接管事实由原生常驻守卫写入，不再有逐屏宿主窗口、命中图、
//! 渲染器心跳与输入拖动命令。

use std::sync::Mutex;

use crate::backend::platform::windows::{ShellDesktopState, enumerate_desktop_monitors};
use crate::contracts::{DesktopHostContextSnapshot, DesktopHostError, DesktopHostMonitor, DesktopHostReadiness, DesktopHostSnapshot, TakeoverPhase};

/// 原生桌面路径共享的接管状态。
struct DesktopHostRuntimeData
{
    /// 接管前 Explorer 桌面状态。
    shell: ShellDesktopState,
    /// 当前原生路径的显示器列表。
    native_monitors: Vec<DesktopHostMonitor>,
    /// 原生常驻桌面的真实接管状态：由接管守卫在隐藏/恢复 Explorer 时写入。
    native_committed: bool,
    /// `app-started` 是否已发出：首次接管只发一次，与接管状态本身分开记。
    started_event_sent: bool,
}

/// 供设置窗与工作区命令读取的桌面接管状态。
pub struct DesktopHostRuntime
{
    /// 跨命令共享的状态。
    data: Mutex<DesktopHostRuntimeData>,
}

/// 两种桌面宿主共用 Explorer 发现及独立 guardian 握手，不满足恢复前提则不开窗。
pub(crate) fn open_guarded_desktop(mode: crate::backend::app::recovery::GuardianMode) -> Result<(ShellDesktopState, crate::backend::app::recovery::GuardianProcess), String>
{
    // 接管前 Explorer 桌面层状态。
    let shell = crate::backend::platform::windows::discover_shell_desktop()?;
    // guardian 可执行文件路径。
    let guardian_path = std::env::current_exe().map_err(|error| format!("读取主程序路径失败: {error}"))?.parent().ok_or_else(|| "主程序路径缺少父目录".to_string())?.join("desktop-tools-guardian.exe");
    if !guardian_path.is_file()
    {
        return Err(format!("缺少 guardian 可执行文件: {}", guardian_path.display()));
    }
    // 已完成握手的独立 guardian。
    let guardian = crate::backend::app::recovery::GuardianProcess::start(&guardian_path, std::process::id(), shell, mode)?;
    Ok((shell, guardian))
}

impl DesktopHostRuntime
{
    /// 原生呈现路径的运行时：没有 WebView 宿主窗口，显示器来自系统枚举。
    pub fn headless() -> Result<std::sync::Arc<Self>, String>
    {
        let shell = crate::backend::platform::windows::discover_shell_desktop()?;
        let monitors = enumerate_desktop_monitors()?;
        Ok(std::sync::Arc::new(Self { data: Mutex::new(DesktopHostRuntimeData { shell, native_monitors: monitors, native_committed: false, started_event_sent: false }) }))
    }

    /// 原生常驻桌面隐藏或恢复 Explorer 时写入真实接管状态：合成快照据此报告。
    ///
    /// 返回值表示「这是本进程第一次真正接管」，调用方据此只发一次 `app-started`；
    /// 重复提交、退出后重新接管都不再算首次。
    pub fn note_native_takeover(&self, committed: bool) -> bool
    {
        let mut data = match self.data.lock()
        {
            Ok(data) => data,
            Err(error) => error.into_inner(),
        };
        data.native_committed = committed;
        if !committed || data.started_event_sent
        {
            return false;
        }
        data.started_event_sent = true;
        true
    }

    /// Explorer 桌面层拓扑变更后更新重新发现的宿主句柄；不改变接管提交状态或首次事件标记。
    pub(crate) fn note_native_shell(&self, shell: ShellDesktopState)
    {
        let mut data = match self.data.lock()
        {
            Ok(data) => data,
            Err(error) => error.into_inner(),
        };
        data.shell = shell;
    }

    /// 返回当前接管状态与逐屏显示器的不可变快照。
    pub fn snapshot(&self) -> Result<DesktopHostSnapshot, DesktopHostError>
    {
        // 当前共享状态。
        let data = self.data.lock().map_err(|_| DesktopHostError::state_unavailable())?;
        Ok(snapshot_from(&data))
    }

    /// 返回当前重新发现的 Explorer 桌面层状态。
    pub fn shell_state(&self) -> Result<ShellDesktopState, DesktopHostError> { self.data.lock().map(|data| data.shell).map_err(|_| DesktopHostError::state_unavailable()) }

    /// 校验显示器稳定身份仍属于当前枚举结果。
    pub fn validate_monitor_id(&self, monitor_id: &str) -> Result<(), DesktopHostError>
    {
        let data = self.data.lock().map_err(|_| DesktopHostError::state_unavailable())?;
        if data.native_monitors.iter().any(|monitor| monitor.id == monitor_id) { Ok(()) } else { Err(DesktopHostError::monitor_unavailable()) }
    }

    /// 退出清理：原生路径没有逐屏宿主窗口需要撤下，Explorer 恢复由原生常驻守卫负责。
    pub fn cleanup(&self) {}
}

/// 从共享状态生成不可变快照。
fn snapshot_from(data: &DesktopHostRuntimeData) -> DesktopHostSnapshot
{
    // 原生路径没有逐屏 WebView 宿主：显示器来自系统枚举，接管状态取常驻守卫写入的真实值。
    let readiness = DesktopHostReadiness { guardian: true, page: true, system_images: true, pixels: true, input: true, hit_map: true };
    let phase = if data.native_committed { TakeoverPhase::Committed } else { TakeoverPhase::Starting };
    DesktopHostSnapshot { phase, committed: data.native_committed, hosts: data.native_monitors.iter().cloned().map(|monitor| DesktopHostContextSnapshot { monitor, readiness }).collect() }
}

#[cfg(test)]
#[path = "mod.test.rs"]
mod tests;

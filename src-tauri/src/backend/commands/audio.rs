use tauri::{AppHandle, command};

/// 列出可选择的音频输出设备。
#[command]
pub fn list_audio_output_devices() -> Vec<crate::backend::platform::windows::audio::OutputDevice> { crate::backend::platform::windows::audio::output_devices() }

/// 启动系统音频频谱采集。
#[command]
pub fn start_audio_spectrum(app: AppHandle, device: String, bars: u8, fps: u8) -> Result<crate::backend::platform::windows::audio::SpectrumStatus, String> { crate::backend::platform::windows::audio::start(app, device, bars, fps) }

/// 停止系统音频频谱采集。
#[command]
pub fn stop_audio_spectrum() { crate::backend::platform::windows::audio::stop() }

/// 读取采集线程是否仍在运行。
#[command]
pub fn get_audio_spectrum_status() -> bool { crate::backend::platform::windows::audio::running() }

/// 开关设置页的设备列表通知监听，关闭面板后立即释放后端监听线程。
#[command]
pub fn set_audio_device_watch(app: AppHandle, active: bool) { crate::backend::platform::windows::audio::watch_settings(&app, active); }

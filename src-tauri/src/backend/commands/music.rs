use tauri::command;

/// 读取当前 Windows 媒体会话。
#[command]
pub fn get_current_music_session() -> Result<serde_json::Value, String> { crate::backend::platform::windows::music::snapshot() }

/// 读取独立时间轴与歌词缓存，不触发网络或媒体读取。
#[command]
pub fn get_music_details() -> serde_json::Value { crate::backend::platform::windows::music::details::snapshot() }

/// 执行当前媒体会话的播放控制动作。
#[command]
pub fn execute_music_action(action: String, expected_session: String) -> Result<(), String> { crate::backend::platform::windows::music::execute_action(&action, &expected_session) }

/// 请求当前媒体会话跳转到指定播放位置，单位毫秒。
#[command]
pub fn seek_music_position(expected_session: String, position_ms: u64) -> Result<(), String> { crate::backend::platform::windows::music::execute_seek(&expected_session, position_ms) }

use tauri::{AppHandle, Emitter, Manager, State};

/// 在设置窗口所属线程显示原生目录选择器，取消时不改变当前目录。
#[tauri::command]
pub async fn choose_config_directory(window: tauri::WebviewWindow) -> Result<Option<String>, String>
{
    if window.label() != "main"
    {
        return Err("目录选择仅适用于设置窗口".to_string());
    }
    let owner = window.hwnd().map_err(|error| error.to_string())?.0 as isize; // 设置窗口原生父句柄。
    let (sender, receiver) = std::sync::mpsc::sync_channel(1); // 主线程弹窗返回通道。
    window
        .run_on_main_thread(move || {
            let _ = sender.send(settings::choose_config_directory(owner));
        })
        .map_err(|error| error.to_string())?;
    tauri::async_runtime::spawn_blocking(move || receiver.recv().map_err(|error| error.to_string())).await.map_err(|error| error.to_string())??
}

/// 在设置窗口选择文件夹映射的绑定目录。
#[tauri::command]
pub async fn choose_folder_portal_directory(window: tauri::WebviewWindow) -> Result<Option<String>, String>
{
    if window.label() != "main"
    {
        return Err("目录选择仅适用于设置窗口".to_string());
    }
    let owner = window.hwnd().map_err(|error| error.to_string())?.0 as isize;
    let (sender, receiver) = std::sync::mpsc::sync_channel(1);
    window
        .run_on_main_thread(move || {
            let _ = sender.send(settings::choose_directory(owner, "选择文件夹映射目录"));
        })
        .map_err(|error| error.to_string())?;
    tauri::async_runtime::spawn_blocking(move || receiver.recv().map_err(|error| error.to_string())).await.map_err(|error| error.to_string())??
}

use crate::{
    contracts::settings::{ApplicationPreferences, ApplicationTheme, SettingsSnapshot},
    backend::platform::windows::settings,
    preferences::SettingsState,
};

/// 为所有窗口读取当前 Windows 强调色。
#[tauri::command]
pub fn get_windows_accent_color(state: State<'_, settings::WindowsAccentMonitor>) -> Result<String, String> { state.color() }

/// 返回已保存的偏好与 Windows 实际启动状态。
#[tauri::command]
pub fn get_settings(state: State<'_, SettingsState>) -> Result<SettingsSnapshot, String> { Ok(SettingsSnapshot { preferences: state.preferences()?, autostart: settings::autostart_enabled()?, version: env!("CARGO_PKG_VERSION").to_string(), debug_build: cfg!(debug_assertions) }) }

/// 仅控制调用命令的设置窗口，桌面宿主不可使用该入口。
#[tauri::command]
pub fn control_settings_window(window: tauri::WebviewWindow, action: String) -> Result<(), String>
{
    if window.label() != "main"
    {
        return Err("窗口控制仅适用于设置窗口".to_string());
    }
    let result = match action.as_str()
    {
        "drag" => window.start_dragging(),
        "minimize" => window.minimize(),
        "maximize" =>
        {
            if window.is_maximized().map_err(|error| error.to_string())?
            {
                window.unmaximize()
            }
            else
            {
                window.maximize()
            }
        }
        "close" => window.close(),
        _ => return Err("未知窗口操作".to_string()),
    }; // 由 Tauri 原生窗口接口完成操作。
    result.map_err(|error| format!("设置窗口操作失败：{error}"))
}

/// 为设置窗口与逐屏原生宿主返回相同偏好。
#[tauri::command]
pub fn get_preferences(state: State<'_, SettingsState>) -> Result<ApplicationPreferences, String> { state.preferences() }

/// 保存偏好并通知所有窗口；事件失败时保留已成功保存的真实结果。
#[tauri::command]
pub fn save_preferences(app: AppHandle, state: State<'_, SettingsState>, preferences: ApplicationPreferences) -> Result<ApplicationPreferences, String> { execute_apply_preferences(&app, &state, preferences) }

/// 统一的偏好应用流程：保存、原生提示更新与事件广播只在这一处表达，设置页保存与创建入口共用。
///
/// 顺序固定：归一 → 取目标显示器 → 取旧偏好 → 校验 → 落盘 → 原生热更新 → 广播。
/// 落盘之前任一步失败一律中止并返回错误；落盘之后每一步失败只记日志，不回滚已生效的偏好。
pub(crate) fn execute_apply_preferences(app: &AppHandle, state: &SettingsState, mut preferences: ApplicationPreferences) -> Result<ApplicationPreferences, String>
{
    preferences.normalize_appearance_mode(); // 联动时先写回三组，后续校验、广播与浮岛热更新共用同一份结果。
    let monitors = target_monitors(app)?; // 中止：拿不到显示器就不进入布局事务。
    let previous = state.preferences()?; // 中止：旧偏好不可读时不写。
    crate::preferences::validate_preferences(&preferences)?; // 中止：非法偏好不落盘。
    let saved = save(app, state, preferences, &monitors)?; // 中止：落盘失败保留原值。
    refresh_native(app, &previous, &saved); // 只告警：热更新失败不回滚已保存的偏好。
    broadcast(app, &previous, &saved); // 只告警：事件发布失败不影响保存结果。
    Ok(saved)
}

/// 本次偏好要落到哪些显示器上：原生宿主就绪时用它的逐屏清单，否则回退系统枚举。
fn target_monitors(app: &AppHandle) -> Result<Vec<crate::contracts::DesktopHostMonitor>, String>
{
    match app.try_state::<std::sync::Arc<crate::backend::app::host::DesktopHostRuntime>>()
    {
        Some(runtime) => runtime.snapshot().map_err(|error| error.message).map(|snapshot| snapshot.hosts.into_iter().map(|host| host.monitor).collect()),
        None => crate::backend::platform::windows::enumerate_desktop_monitors().map_err(|error| error.to_string()),
    }
}

/// 原子保存并返回权威偏好；失败只记一次日志，由调用方决定中止。
fn save(app: &AppHandle, state: &SettingsState, preferences: ApplicationPreferences, monitors: &[crate::contracts::DesktopHostMonitor]) -> Result<ApplicationPreferences, String>
{
    let workspace = app.state::<crate::backend::features::workspace::WorkspaceState>(); // 全部布局共同使用的权威状态。
    workspace.save_preferences(state, preferences, monitors).inspect_err(|error| crate::log_error!("设置：{error}"))
}

/// 把权威偏好送到各原生宿主；这里每一步失败都只记日志，已保存的偏好不回滚。
fn refresh_native(app: &AppHandle, previous: &ApplicationPreferences, saved: &ApplicationPreferences)
{
    crate::backend::platform::windows::refresh_policy::set_pause_policy(saved.pause_on_fullscreen, saved.pause_on_focus); // 暂停刷新开关随权威偏好立即生效。
    if previous.music_lyrics_enabled != saved.music_lyrics_enabled
    {
        crate::backend::platform::windows::music::request_convergence(); // 唤醒媒体监听线程，关闭时清空歌词、开启时重新取词。
    }
    if let Some(runtime) = app.try_state::<std::sync::Arc<crate::native_ui::render::NativeIslandRuntime>>()
    {
        runtime.apply_preferences(saved.clone()); // 保存成功后直接把权威偏好送到原生浮岛；事件广播失败也不丢热更新。
    }
    if let Err(error) = super::component::prune_loopback_for_visibility(&app.state::<crate::backend::features::component_runtime::ComponentRuntimeState>(), &app.state::<crate::backend::features::workspace::WorkspaceState>(), &app.state::<SettingsState>())
    {
        crate::log_warn!("设置：岛可见性变化后释放 loopback 通道失败，错误码={}", error.code); // 不阻断保存，下一次快照读取仍会裁剪。
    }
    let palette = crate::backend::features::notifications::active_palette(app, saved); // 与权威偏好同源解析，页面不再决定 Toast 配色。
    app.state::<std::sync::Arc<crate::backend::features::notifications::ToastManager>>().update_preferences(saved.clone(), palette); // 同锁更新偏好与 palette 并唤醒已入队消息。
    if let Some(window) = app.get_webview_window("main")
    {
        let theme = match saved.theme
        {
            ApplicationTheme::System => None,
            ApplicationTheme::Light => Some(tauri::Theme::Light),
            ApplicationTheme::Dark => Some(tauri::Theme::Dark),
        }; // 原生窗口标题栏主题。
        if let Err(error) = window.set_theme(theme)
        {
            crate::log_warn!("设置：标题栏主题更新失败，错误：{error}");
        }
    }
}

/// 广播权威偏好；网格变化时补发一次工作区快照，失败只记日志。
fn broadcast(app: &AppHandle, previous: &ApplicationPreferences, saved: &ApplicationPreferences)
{
    if let Err(error) = app.emit("preferences-changed", saved)
    {
        crate::log_warn!("设置：偏好事件发布失败，错误：{error}");
    }
    if previous.desktop_grid != saved.desktop_grid
        && let Ok(snapshot) = app.state::<crate::backend::features::workspace::WorkspaceState>().snapshot()
        && let Err(error) = app.emit(crate::contracts::WORKSPACE_SNAPSHOT_CHANGED_EVENT, snapshot)
    {
        crate::log_warn!("设置：网格快照事件发布失败，错误：{error}");
    }
}

/// 更新并复核当前 Windows 用户的开机启动条目。
#[tauri::command]
pub fn set_autostart(enabled: bool) -> Result<bool, String> { settings::set_autostart(enabled).inspect_err(|error| crate::log_error!("设置：{error}")) }

/// 当前生效的配置目录绝对路径；空偏好按当前用户目录解析，供设置页复制。
#[tauri::command]
pub fn resolved_config_directory(state: State<'_, SettingsState>) -> Result<String, String> { crate::preferences::resolve_config_directory(&state.preferences()?.config_directory).map(|path| path.to_string_lossy().into_owned()) }

/// 打开与当前日志初始化配置一致的目录。
#[tauri::command]
pub fn open_logs() -> Result<(), String>
{
    let directory = crate::backend::infrastructure::tools::log::default_directory()?; // 与启动日志共用当前用户固定目录。
    settings::open_log_directory(&directory).inspect_err(|error| crate::log_error!("设置：{error}"))
}

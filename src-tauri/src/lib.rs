mod app;
mod collect;
mod command_bridge;
mod commands;
mod component_runtime;
pub mod contracts;
mod drop_bridge;
mod file_proof;
mod host;
mod notifications;
mod persistence;
mod platform;
mod preferences;
pub mod recovery;
pub mod render;
pub mod render_tree;
mod shell;
/// 提供 Rust 后端共享基础工具。
pub mod tools;
mod weather;
mod workspace;

use app::ApplicationState;
use commands::get_desktop_item_image;
use commands::plugin::{open_uri, plugin_credential_clear, plugin_credential_exchange, plugin_credential_set, publish_island_message};
use commands::sync_message_appearance;
use commands::{apply_plugin_install, apply_plugin_installs, cancel_plugin_install, choose_plugin_directory, create_plugin_component, get_plugin_settings, open_plugin_directory, open_plugin_repository, prepare_plugin_install_from_archive, prepare_plugin_install_from_folder, resolved_plugin_directory, save_plugin_settings, uninstall_plugin};
use commands::{apply_workspace_command, apply_workspace_interaction, begin_desktop_host_input_drag, delete_desktop_items, end_desktop_host_input_drag, execute_music_action, exit_desktop_tools, get_application_snapshot, get_component_runtime_snapshot, get_current_music_session, get_desktop_host_snapshot, get_desktop_item_snapshot, get_workspace_snapshot, inspect_workspace_backup, invoke_component_capability, list_workspace_auto_snapshots, open_desktop_items, open_settings_window, paste_desktop_items, publish_desktop_host_readiness, publish_message_notification, record_desktop_host_input_probe, record_desktop_host_renderer_heartbeat, redo_workspace, rename_desktop_item, restore_workspace_backup, seek_music_position, set_application_status, set_desktop_item_clipboard, show_workspace_context_menu, start_desktop_item_change_monitor, start_desktop_item_drag, undo_workspace, update_desktop_host_hit_map, write_workspace_backup};
use commands::{cancel_desktop_item_drag_preparation, prepare_desktop_item_drag};
use commands::{dismiss_island_message, get_island_messages};
use component_runtime::ComponentRuntimeState;
use host::DesktopHostRuntime;
use notifications::ToastManager;
use shell::DesktopItemState;
use std::sync::Arc;
use std::sync::atomic::{AtomicI32, Ordering};
use tauri::{Listener, Manager, RunEvent};
use workspace::WorkspaceState;

/// 创建并运行 Desktop Tools 正式应用。
pub fn run()
{
    // 低完整性进程无法写入用户日志目录，也无法附着 Explorer 桌面层；先提示并退出，不进入 Tauri 初始化。
    if let Err(message) = crate::platform::windows::integrity::ensure_startup_integrity()
    {
        eprintln!("启动失败：{message}");
        std::process::exit(1);
    }
    if let Err(error) = tools::log::init(tools::log::LogConfig::default())
        && cfg!(debug_assertions)
    {
        eprintln!("日志系统初始化失败：{error}");
    }
    let (initial_menu_action, _instance_guard) = match app::desktop_menu::prepare_startup()
    {
        Ok(app::desktop_menu::Startup::Exit) => return,
        Ok(app::desktop_menu::Startup::Native(_instance_guard)) =>
        {
            let result = render::host::run_protected_desktop();
            if let Err(error) = &result
            {
                crate::log_error!("原生宿主：启动或运行失败，未提交接管：{error}");
                eprintln!("原生宿主失败：{error}");
            }
            let _ = tools::log::shutdown();
            if result.is_err()
            {
                std::process::exit(1);
            }
            return;
        }
        Ok(app::desktop_menu::Startup::Run(action, guard)) => (action, guard),
        Err(error) =>
        {
            crate::log_error!("桌面菜单：启动命令失败，错误：{error}");
            std::process::exit(1);
        }
    }; // 菜单辅助进程在启动 Shell 和 guardian 前退出。
    crate::log_info!("应用：Desktop Tools 正式应用启动");

    // WebView2 Controller 创建前生效的透明默认背景。
    unsafe {
        std::env::set_var("WEBVIEW2_DEFAULT_BACKGROUND_COLOR", "00000000");
    }

    // 应用启动时创建的专用 Shell STA 状态。
    let desktop_items = DesktopItemState::new().unwrap_or_else(|error| {
        crate::log_fatal!("Shell：专用 STA 运行时启动失败，错误：{}", error.message);
        let _ = tools::log::shutdown();
        panic!("FATAL Shell STA 运行时启动失败: {}", error.message);
    });
    // Tauri 应用构建结果。
    let app = tauri::Builder::default()
        .manage(ApplicationState::default())
        .manage(desktop_items)
        .invoke_handler(tauri::generate_handler![
            commands::island::get_island_snapshot,
            commands::island::set_island_state,
            commands::island::begin_island_drag,
            commands::island::island_cursor_inside,
            commands::get_foreground_snapshot,
            commands::settings::get_settings,
            commands::weather::weather_settings,
            commands::weather::subscribe_weather,
            commands::weather::unsubscribe_weather,
            commands::weather::list_weather_sources,
            commands::weather::get_weather_cities,
            commands::weather::get_weather_forecast,
            commands::weather::search_weather_cities,
            commands::weather::validate_weather_city,
            commands::weather::add_weather_city,
            commands::weather::remove_weather_city,
            commands::weather::create_weather_tile,
            commands::settings::control_settings_window,
            commands::settings::get_preferences,
            commands::settings::get_windows_accent_color,
            commands::settings::save_preferences,
            apply_plugin_install,
            apply_plugin_installs,
            cancel_plugin_install,
            choose_plugin_directory,
            prepare_plugin_install_from_archive,
            prepare_plugin_install_from_folder,
            create_plugin_component,
            resolved_plugin_directory,
            get_plugin_settings,
            open_plugin_repository,
            uninstall_plugin,
            open_plugin_directory,
            save_plugin_settings,
            commands::settings::set_autostart,
            commands::settings::open_logs,
            commands::settings::choose_config_directory,
            commands::settings::resolved_config_directory,
            commands::settings::choose_folder_portal_directory,
            get_application_snapshot,
            get_desktop_host_snapshot,
            get_desktop_item_snapshot,
            get_desktop_item_image,
            commands::folder_portal::get_folder_portal_snapshot,
            commands::folder_portal::open_folder_portal_path,
            commands::folder_portal::delete_folder_portal_items,
            commands::folder_portal::set_folder_portal_clipboard,
            commands::folder_portal::paste_folder_portal_items,
            commands::folder_portal::show_folder_portal_menu,
            platform::windows::popup_layer::get_popup_layer_request,
            platform::windows::popup_layer::set_popup_layer_frame,
            platform::windows::popup_layer::finish_popup_layer,
            commands::folder_portal::rename_folder_portal_item,
            commands::folder_portal::prepare_folder_portal_drag,
            commands::collect::get_collect_items,
            commands::collect::prepare_collect_export,
            commands::collect::receive_collect_items,
            commands::collect::read_collect_image,
            commands::collect::open_collect_link,
            commands::collect::open_collect_item,
            commands::collect::open_collect_editor,
            commands::collect::create_collect_item,
            commands::collect::save_collect_item,
            commands::collect::cleanup_collect_resources,
            commands::collect::import_collect_resource,
            commands::collect::import_collect_rendered_resource,
            commands::collect::write_collect_resource,
            commands::collect::rename_collect_item,
            commands::collect::set_collect_item_pinned,
            commands::collect::delete_collect_item,
            commands::collect::restore_collect_item,
            commands::create_collect_box,
            commands::create_tile_to_desktop,
            commands::enable_feature,
            open_settings_window,
            get_component_runtime_snapshot,
            invoke_component_capability,
            commands::loopback::register_loopback_channel,
            commands::loopback::read_loopback_channel,
            commands::loopback::request_loopback,
            commands::loopback::set_loopback_credential,
            commands::loopback::clear_loopback_credential,
            get_current_music_session,
            commands::music::get_music_details,
            execute_music_action,
            seek_music_position,
            commands::audio::list_audio_output_devices,
            commands::audio::start_audio_spectrum,
            commands::audio::stop_audio_spectrum,
            commands::audio::get_audio_spectrum_status,
            commands::audio::set_audio_device_watch,
            open_desktop_items,
            rename_desktop_item,
            delete_desktop_items,
            set_desktop_item_clipboard,
            paste_desktop_items,
            start_desktop_item_drag,
            prepare_desktop_item_drag,
            commands::desktop_item::prepare_collect_drag,
            cancel_desktop_item_drag_preparation,
            show_workspace_context_menu,
            get_workspace_snapshot,
            write_workspace_backup,
            inspect_workspace_backup,
            list_workspace_auto_snapshots,
            restore_workspace_backup,
            undo_workspace,
            redo_workspace,
            apply_workspace_command,
            apply_workspace_interaction,
            begin_desktop_host_input_drag,
            end_desktop_host_input_drag,
            exit_desktop_tools,
            publish_desktop_host_readiness,
            record_desktop_host_input_probe,
            record_desktop_host_renderer_heartbeat,
            set_application_status,
            publish_message_notification,
            sync_message_appearance,
            get_island_messages,
            dismiss_island_message,
            update_desktop_host_hit_map,
            plugin_credential_set,
            plugin_credential_clear,
            plugin_credential_exchange,
            publish_island_message,
            open_uri,
        ])
        .register_asynchronous_uri_scheme_protocol(crate::platform::windows::SETTINGS_PROTOCOL, |context, request, responder| {
            let app = context.app_handle().clone(); // 设置窗口页面来源。
            let handler = settings_command_handler(app.clone()); // 设置来源只保留只读与设置命令。
            crate::platform::windows::dispatch_settings_protocol(request, app, handler, move |response| responder.respond(response)); // wry 在创建 WebView 时调用 with_asynchronous_custom_protocol。
        })
        .register_asynchronous_uri_scheme_protocol(crate::platform::windows::island::ISLAND_PROTOCOL, |context, request, responder| {
            let app = context.app_handle().clone(); // 独立岛页面来源。
            let handler = desktop_host_command_handler(app.clone()); // 与逐屏宿主共用同一条命令边界。
            crate::platform::windows::island::dispatch_protocol(request, app, handler, move |response| responder.respond(response));
        })
        .setup(move |app| {
            let bootstrap = app.path().app_data_dir()?; // 启动定位目录，配置目录指针放在这里。
            let config_directory = crate::preferences::prepare_config_directory(&bootstrap)?; // 在后台写入线程启动前完成配置迁移。
            let settings_path = config_directory.join("settings.json"); // 当前用户的正式设置文件。
            let settings = crate::preferences::SettingsState::load(settings_path)?; // 配置迁移后读取插件目录偏好。
            let plugin_directory = crate::preferences::resolve_plugin_directory(&settings.preferences()?.plugin_directory, &config_directory).map_err(std::io::Error::other)?; // 启动直接解析插件偏好，不复制迁移，本次运行内保持不变。
            let component_runtime = ComponentRuntimeState::new(&plugin_directory); // 坏清单只进入 failures，不阻塞工作区加载。
            let default_components = component_runtime.default_instances(); // 首次工作区的官方默认实例。
            let component_capabilities = component_runtime.capability_declarations().to_vec(); // 注册表移入应用前取出工作区能力声明。
            app.manage(component_runtime);
            app.manage(settings);
            app.manage(crate::weather::WeatherState::new(&config_directory));
            std::fs::create_dir_all(config_directory.join("collect"))?;
            let _ = crate::platform::windows::directory_watch::start(app.handle().clone(), "collect".to_string(), config_directory.join("collect"));
            app.manage(crate::platform::windows::settings::WindowsAccentMonitor::install(app.handle().clone())?);
            let toast_preferences = app.state::<crate::preferences::SettingsState>().preferences()?; // 启动时已经解析好的当前偏好。
            let toast_palette = crate::notifications::active_palette(app.handle(), &toast_preferences); // 已选主题若声明了消息配色，首条消息就用它。
            app.manage(ToastManager::install(Some(app.handle().clone()), toast_preferences, toast_palette)?);
            crate::app::system_notifications::start(app.handle().clone()); // 系统通知并入同一消息通道，失败只降级。
            crate::app::tray::install(app.handle())?;
            // 当前 Windows 用户独占的正式工作区快照路径。
            let workspace_path = config_directory.join("workspace-layout.json");
            // 启动前完成恢复的权威工作区状态。
            let workspace = WorkspaceState::load_with_components(workspace_path, &default_components, &component_capabilities)?;
            workspace.initialize_grid_preferences(app.state::<crate::preferences::SettingsState>().preferences()?.desktop_grid)?;
            app.manage(workspace);

            // 正式逐屏宿主运行时。
            crate::platform::windows::install_host_events(app.handle(), crate::preferences::reader(app.handle()));
            let session_handle = app.handle().clone(); // 锁屏时隐藏按需设置窗口，解锁后不强制打开。
            app.listen("desktop-refresh-policy-changed", move |event| {
                let locked = serde_json::from_str::<serde_json::Value>(event.payload()).ok().and_then(|value| value.get("locked").and_then(serde_json::Value::as_bool)).unwrap_or(false);
                if locked && let Some(window) = session_handle.get_webview_window("main")
                {
                    let _ = window.hide();
                }
            });
            // 呈现路径二选一：#20 的默认路径切换由显式开关启用，默认仍走 WebView 桌面宿主。
            let native_desktop = std::env::var("DESKTOP_NATIVE_DESKTOP").is_ok_and(|value| value == "1");
            if native_desktop
            {
                // 没有 WebView 宿主窗口，但仍管理一个兼容运行时：布局事务、偏好保存、快照可用。
                app.manage(DesktopHostRuntime::headless()?);
                crate::render::spawn_native_desktop(app.handle().clone());
                crate::log_warn!("原生桌面路径：已启用（无 WebView 宿主与 renderer/environment watchdog；宿主运行时为原生兼容实现）");
            }
            else
            {
                let desktop_host = DesktopHostRuntime::start(app.handle())?;
                app.manage(Arc::clone(&desktop_host));
                DesktopHostRuntime::start_environment_watchdog(app.handle().clone(), Arc::clone(&app.state::<Arc<DesktopHostRuntime>>()));
                DesktopHostRuntime::start_renderer_watchdog(app.handle().clone(), Arc::clone(&app.state::<Arc<DesktopHostRuntime>>()));
            }
            crate::platform::windows::island::install(app.handle(), desktop_host_command_handler(app.handle().clone()), crate::preferences::reader(app.handle()), std::sync::Arc::new(crate::app::preferences_writer::AppPreferencesWriter { app: app.handle().clone() }), std::sync::Arc::new(crate::app::desktop_drop::AppDesktopDrop { app: app.handle().clone() })); // 仅偏好开启时懒建独立岛页面；投放收入仍走应用层端口。
            // Shell 变化通知由唯一协调线程消费。
            let changes = app.state::<DesktopItemState>().take_change_receiver().map_err(|error| error.message)?;
            start_desktop_item_change_monitor(app.handle().clone(), changes);
            ComponentRuntimeState::start_host_events(app.handle().clone(), crate::preferences::reader(app.handle()));
            crate::weather::activity::start(app.handle().clone(), crate::preferences::reader(app.handle()));
            crate::platform::windows::music::start_monitor(app.handle().clone(), crate::preferences::reader(app.handle()));
            app::desktop_menu::install(app.handle(), initial_menu_action)?;
            Ok(())
        })
        .build(tauri::generate_context!());

    // 已完成构建的正式 Tauri 应用。
    let app = match app
    {
        Ok(app) => app,
        Err(error) =>
        {
            crate::log_fatal!("应用：正式宿主启动失败，错误：{error}");
            let _ = tools::log::shutdown();
            panic!("FATAL Desktop Tools 正式宿主启动失败: {error}");
        }
    };
    // Tauri 退出事件携带的应用请求码。
    let requested_exit_code = Arc::new(AtomicI32::new(0));
    // 退出回调共享的应用请求码。
    let callback_exit_code = Arc::clone(&requested_exit_code);
    // Windows Tauri 事件循环返回的原生退出码。
    let runtime_exit_code = app.run_return(move |app, event| match event
    {
        RunEvent::ExitRequested { code, api, .. } =>
        {
            if code.is_none()
            {
                api.prevent_exit();
                return;
            } // 最后一个设置窗口关闭不退出托盘应用。
            if let Some(code) = code
            {
                callback_exit_code.store(code, Ordering::Relaxed);
            }
            crate::contracts::emit_plugin_event(app, "app-quitting", serde_json::json!({})); // 关窗之前先告知插件，插件还能做收尾。
            if let Some(runtime) = app.try_state::<Arc<DesktopHostRuntime>>()
            {
                runtime.cleanup();
            }
            crate::platform::windows::island::destroy(); // 退出分支均在 UI 线程，重复调用安全。
            if let Some(toast) = app.try_state::<Arc<ToastManager>>()
            {
                toast.inner().cleanup();
            }
        }
        RunEvent::Exit =>
        {
            app.state::<DesktopItemState>().images.shutdown(); // 退出时停止队列并回收独立图像 STA。
            app::desktop_menu::shutdown();
            if let Some(monitor) = app.try_state::<crate::platform::windows::settings::WindowsAccentMonitor>()
            {
                monitor.shutdown();
            }
            if let Some(runtime) = app.try_state::<Arc<DesktopHostRuntime>>()
            {
                runtime.cleanup();
            }
            crate::platform::windows::island::destroy(); // 退出分支均在 UI 线程，重复调用安全。
            if let Some(toast) = app.try_state::<Arc<ToastManager>>()
            {
                toast.inner().cleanup();
            }
        }
        _ =>
        {}
    });

    crate::log_info!("应用：Desktop Tools 正式应用退出");
    let _ = tools::log::shutdown();
    // Tauri Windows 运行时当前以零值结束事件循环，应用请求码保留 watchdog 等失败语义。
    let requested_exit_code = requested_exit_code.load(Ordering::Relaxed);
    std::process::exit(if requested_exit_code == 0 { runtime_exit_code } else { requested_exit_code });
}

/// 设置窗口页面命令处理器：来源白名单只保留只读与设置命令。
fn settings_command_handler(app: tauri::AppHandle) -> crate::command_bridge::NativeCommandHandler
{
    Arc::new(move |command, arguments| {
        let Some(runtime) = app.try_state::<Arc<DesktopHostRuntime>>()
        else
        {
            return Err(serde_json::json!({ "code": "desktop-host-starting", "message": "桌面宿主正在启动" }));
        }; // 设置窗口打开时运行时已经放进应用状态。
        crate::commands::dispatch_native_command(&app, &runtime, crate::commands::NativeCommandSource::Settings, command, arguments)
    })
}

/// 桌面宿主与独立岛页面共用的命令处理器。
fn desktop_host_command_handler(app: tauri::AppHandle) -> crate::command_bridge::NativeCommandHandler
{
    Arc::new(move |command, arguments| {
        let Some(runtime) = app.try_state::<Arc<DesktopHostRuntime>>()
        else
        {
            return Err(serde_json::json!({ "code": "desktop-host-starting", "message": "桌面宿主正在启动" }));
        }; // 与逐屏宿主同一条命令边界。
        crate::commands::dispatch_native_command(&app, &runtime, crate::commands::NativeCommandSource::DesktopHost, command, arguments)
    })
}

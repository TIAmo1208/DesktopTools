pub mod audio;
pub(crate) mod chinese;
pub(crate) mod credentials;
mod desktop_host;
pub(crate) mod directory_watch;
pub(crate) mod refresh_policy;
pub(crate) use desktop_host::cache_host_hit_regions;
pub(crate) use desktop_host::drag_payload_limit;
pub(crate) use desktop_host::{SETTINGS_PROTOCOL, active_theme_stylesheet, dispatch_settings_protocol, frontend_asset_response, settings_page_url, ui_overrides_css};
mod desktop_sources;
pub(crate) mod drop_content;
pub mod drop_target;
pub(crate) mod drop_selftest;
pub(crate) mod native_drop;
pub(crate) mod environment_watch;
pub(crate) mod file_proof;
pub(crate) mod foreground;
pub(crate) use shell::generic_system_image;
pub(crate) use shell::shell_parsing_path;
mod file_system;
pub(crate) mod integrity;
pub(crate) mod island_drop;
pub mod music;
pub mod netease_cdp;
pub(crate) mod popup_layer;
pub mod settings;
mod shell;
pub(crate) mod shell_image;
pub(crate) mod system_notifications;
pub(crate) mod system_theme;
// 数据对象构建工具保留原重导出路径：拖放入口在 shell 模块内直接使用，测试按 `platform::windows` 取。
#[allow(unused_imports)]
pub(crate) use shell::{build_prepared_drag_data, collect_data_object, collect_data_object_image, drag_data_object, transfer_desktop_data, transfer_paths_to_directory};

/// 真实 OLE 拖放/公寓测试的进程级串行锁。
///
/// 多个测试线程同时初始化 OLE、登记进程级拖放源会话或初始化拖动图会互相踩 COM/Shell 全局状态
/// （表现为偶发 0xC0000005）；这类用例共用一把锁串行执行，不靠减少测试线程数绕过。
#[cfg(test)]
pub(crate) fn drag_test_lock() -> std::sync::MutexGuard<'static, ()>
{
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|error| error.into_inner())
}

pub(crate) use desktop_host::NativeCommandHandler;
pub use desktop_host::{monitor_stable_id, monitor_stable_ids, normalize_device_interface, stable_monitor_id, NativeDesktopHost, ShellDesktopState, apply_host_hit_regions, create_desktop_hosts, desktop_item_monitor_assignments, desktop_items_setting_visible, desktop_items_visible, destroy_desktop_hosts, discover_shell_desktop, enumerate_desktop_monitors, load_desktop_hosts, page_load_finished_at, probe_host_pixels, reconcile_desktop_hosts, redraw_shell_desktop, reload_desktop_host, set_desktop_items_visible, set_host_visible, suspend_host_hit_regions};

pub use desktop_host::relay_workspace_drag;
#[cfg(test)]
pub(crate) use desktop_host::{clear_page_load_finished, mark_page_load_finished};

pub(crate) use file_system::move_resource_file;
pub use file_system::replace_file_atomic;

pub use shell::{NativeMenuCommand, NativeMenuTarget, ShellChangeEvent, ShellChangeWatcher, ShellCompensationAction, ShellMenuOwner, compensate_desktop_items, delete_desktop_items, enumerate_desktop_items, initialize_shell_apartment, open_desktop_items, paste_desktop_items, paste_folder_portal_items, rename_desktop_item, set_desktop_item_clipboard, set_desktop_item_clipboard_for_paths, show_native_context_menu, start_desktop_item_drag, start_shell_change_watcher, uninitialize_shell_apartment};

//! 可选原生开发入口。只创建工作台窗口，不进入 Tauri、WebView 或桌面接管生命周期。
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
#[path = "ui_workbench/scene.rs"]
mod scene;
#[cfg(windows)]
#[path = "ui_workbench/window.rs"]
mod window;

#[cfg(windows)]
fn main()
{
    let self_test = std::env::args_os().skip(1).any(|arg| arg == "--self-test");
    if let Err(error) = window::run(self_test)
    {
        if self_test
        {
            eprintln!("{error}");
            std::process::exit(1);
        }
        use windows::{
            Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MessageBoxW},
            core::{HSTRING, w},
        };
        unsafe { MessageBoxW(None, &HSTRING::from(error.to_string()), w!("原生开发工作台启动失败"), MB_ICONERROR) };
        std::process::exit(1);
    }
}
#[cfg(not(windows))]
fn main()
{
    eprintln!("原生开发工作台仅支持 Windows。");
}

// 启动 Desktop Tools 正式应用。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main()
{
    // 在任何启动分支前截获夹具意图，缺值、拼坏的参数也只能报错退出。
    if std::env::args_os().skip(1).any(|arg| arg.to_string_lossy().starts_with("--ui-fixture"))
    {
        if let Err(error) = desktop_tools_lib::native_ui::render::run_ui_fixture(std::env::args_os().skip(1))
        {
            eprintln!("原生 UI 夹具失败：{error}");
            std::process::exit(2);
        }
        return;
    }
    // 几何导出：把原生绘制路径的每屏每元素几何导成 JSON（不开窗、不接管桌面、不读用户数据）。
    // 自己解析 `--out=` / `--screen=` / `--state=`，跑完即退出，不进入 Tauri 启动路径。
    if std::env::args_os().skip(1).any(|arg| arg == "--native-geometry-dump")
    {
        match desktop_tools_lib::native_ui::render::run_geometry_dump(std::env::args().skip(1).collect())
        {
            Ok(()) => std::process::exit(0),
            Err(error) =>
            {
                eprintln!("原生几何导出失败：{error}");
                std::process::exit(1);
            }
        }
    }
    // 规格表对账：读夹具规格表（`desktop-tools/specs@1`）与原生几何导出（`desktop-tools/geometry@1`）逐项比对。
    // 退出码：0 无差异、1 有差异、2 环境或解析失败；跑完即退出，不进入 Tauri 启动路径。
    if std::env::args_os().skip(1).any(|arg| arg == "--native-spec-diff")
    {
        match desktop_tools_lib::native_ui::render::run_spec_diff(std::env::args().skip(1).collect())
        {
            Ok(code) => std::process::exit(code),
            Err(error) =>
            {
                eprintln!("规格表对账失败：{error}");
                std::process::exit(2);
            }
        }
    }
    // 刷新暂停探针：反复采样真实前台并打印暂停判定（不建窗口、不接管桌面、跑完即退出）。
    if std::env::args_os().skip(1).any(|arg| arg == "--refresh-policy-probe")
    {
        match desktop_tools_lib::native_ui::render::run_refresh_policy_probe(std::env::args().skip(1).collect())
        {
            Ok(()) => std::process::exit(0),
            Err(error) =>
            {
                eprintln!("刷新暂停探针失败：{error}");
                std::process::exit(1);
            }
        }
    }
    // 原生层级只读快照：仅在显式设置 DESKTOP_NATIVE_LAYER_TRACE 时写一次当前桌面层级事实，不建窗、不改层级、跑完即退出。
    if std::env::args_os().skip(1).any(|arg| arg == "--native-layer-trace-snapshot")
    {
        match desktop_tools_lib::native_ui::render::run_layer_trace_snapshot()
        {
            Ok(()) => std::process::exit(0),
            Err(error) =>
            {
                eprintln!("原生层级轨迹快照失败：{error}");
                std::process::exit(1);
            }
        }
    }
    // 诊断入口：只跑原生宿主演示，不进入 Tauri 启动路径；不加该参数时行为完全不变。
    // `--plugin-dir=<路径>` 给工作区诊断显式指定插件根（优先于环境变量与偏好，只影响诊断）。
    let plugin_dir = std::env::args_os().skip(1).find_map(|arg| arg.to_str().and_then(|value| value.strip_prefix("--plugin-dir=").map(std::path::PathBuf::from)));
    if let Some(mode) = std::env::args_os().skip(1).find(|arg| arg == "--native-surface-demo" || arg == "--native-surface-workspace" || arg == "--native-surface-actions" || arg == "--native-surface-content" || arg == "--native-content-overflow-example" || arg == "--native-surface-input" || arg == "--native-surface-input-live" || arg == "--native-surface-input-fixture" || arg == "--native-surface-menu" || arg == "--native-surface-island" || arg == "--native-surface-music" || arg == "--native-surface-portal" || arg == "--native-surface-preview" || arg == "--native-surface-preview-image" || arg == "--native-surface-resident" || arg == "--native-menu-selftest")
    {
        // 原生窗口的文字用偏好里的界面字体（主题 fontFamily 经偏好生效）；读不到偏好就用系统默认。
        desktop_tools_lib::native_ui::render::preload_ui_font();
        // 常驻原生桌面骨架：铺满主屏工作区、常驻消息循环；`DESKTOP_NATIVE_RESIDENT_MS` 仅供验证时自动退出。
        // 菜单动作自检：只走进程内的菜单计划与解释，不开窗口、不动桌面。
        if mode == "--native-menu-selftest"
        {
            println!("{}", serde_json::to_string_pretty(&desktop_tools_lib::native_ui::render::run_menu_selftest()).unwrap_or_default());
            return;
        }
        if mode == "--native-surface-resident"
        {
            match desktop_tools_lib::native_ui::render::run_resident()
            {
                Ok(report) => println!("{}", serde_json::to_string_pretty(&report).unwrap_or_default()),
                Err(error) =>
                {
                    eprintln!("原生常驻桌面失败：{error}");
                    std::process::exit(1);
                }
            }
            std::process::exit(0);
        }

        // 预览窗诊断：Markdown 块或图片首帧 → 独立置顶浮层（不接宿主悬停，只验证窗口与排版）。
        if mode == "--native-surface-preview" || mode == "--native-surface-preview-image"
        {
            let result = desktop_tools_lib::native_ui::render::run_preview(mode == "--native-surface-preview-image").map(|report| serde_json::to_string_pretty(&report));
            match result
            {
                Ok(Ok(json)) => println!("{json}"),
                Ok(Err(error)) =>
                {
                    eprintln!("原生预览诊断序列化失败：{error}");
                    std::process::exit(1);
                }
                Err(error) =>
                {
                    eprintln!("原生预览诊断失败：{error}");
                    std::process::exit(1);
                }
            }
            return;
        }
        // 动作区诊断：真实插件帧 → 原生命中 → `input.events` 重渲染，不建窗。
        if mode == "--native-surface-actions"
        {
            match desktop_tools_lib::native_ui::render::run_actions(plugin_dir.as_deref())
            {
                Ok(report) =>
                {
                    let json = serde_json::to_string_pretty(&report).unwrap_or_else(|error| {
                        eprintln!("原生动作诊断报告序列化失败：{error}");
                        std::process::exit(1)
                    });
                    if let Some(path) = std::env::var_os("DESKTOP_NATIVE_SURFACE_REPORT")
                    {
                        if let Err(error) = std::fs::write(&path, &json)
                        {
                            eprintln!("原生动作诊断报告写入失败（{}）：{error}", std::path::Path::new(&path).display());
                            std::process::exit(1);
                        }
                    }
                    println!("{json}");
                    std::process::exit(0);
                }
                Err(error) =>
                {
                    eprintln!("原生动作诊断失败：HRESULT=0x{:08X} {error}", error.code().0 as u32);
                    std::process::exit(1);
                }
            }
        }
        // 门户诊断：自包含数据 → 导航 / 滚动 / 三态断言 + 一次更新一次绘制，不建窗。
        if mode == "--native-surface-portal"
        {
            let report = match desktop_tools_lib::native_ui::render::run_portal()
            {
                Ok(report) => report,
                Err(error) => { eprintln!("门户诊断失败：{error}"); std::process::exit(1) }
            };
            let exit = report.exit_code;
            let json = match serde_json::to_string_pretty(&report)
            {
                Ok(json) => json,
                Err(error) => { eprintln!("门户诊断报告序列化失败：{error}"); std::process::exit(1) }
            };
            if let Some(path) = std::env::var_os("DESKTOP_NATIVE_SURFACE_REPORT")
            {
                if let Err(error) = std::fs::write(&path, &json)
                {
                    eprintln!("门户诊断报告写入失败（{}）：{error}", std::path::Path::new(&path).display());
                    std::process::exit(1);
                }
            }
            println!("{json}");
            std::process::exit(exit);
        }
        // 音乐格诊断：自包含数据 → 布局 + 绘制列表 + 一次更新一次绘制，不建窗。
        if mode == "--native-surface-music"
        {
            let json = match desktop_tools_lib::native_ui::render::run_music().map(|report| serde_json::to_string_pretty(&report))
            {
                Ok(Ok(json)) => json,
                Ok(Err(error)) => { eprintln!("音乐格诊断报告序列化失败：{error}"); std::process::exit(1) }
                Err(error) => { eprintln!("音乐格诊断失败：{error}"); std::process::exit(1) }
            };
            if let Some(path) = std::env::var_os("DESKTOP_NATIVE_SURFACE_REPORT")
            {
                if let Err(error) = std::fs::write(&path, &json)
                {
                    eprintln!("音乐格诊断报告写入失败（{}）：{error}", std::path::Path::new(&path).display());
                    std::process::exit(1);
                }
            }
            println!("{json}");
            std::process::exit(0);
        }
        // 浮岛诊断：三态几何 + 区域裁剪穿透 + 悬停消抖，不接管桌面。
        if mode == "--native-surface-island"
        {
            let json = match desktop_tools_lib::native_ui::render::run_island().map(|report| serde_json::to_string_pretty(&report))
            {
                Ok(Ok(json)) => json,
                Ok(Err(error)) => { eprintln!("原生浮岛诊断报告序列化失败：{error}"); std::process::exit(1) }
                Err(error) => { eprintln!("原生浮岛诊断失败：{error}"); std::process::exit(1) }
            };
            if let Some(path) = std::env::var_os("DESKTOP_NATIVE_SURFACE_REPORT")
            {
                if let Err(error) = std::fs::write(&path, &json)
                {
                    eprintln!("原生浮岛诊断报告写入失败（{}）：{error}", std::path::Path::new(&path).display());
                    std::process::exit(1);
                }
            }
            println!("{json}");
            std::process::exit(0);
        }
        // 菜单诊断：自包含场景里打开菜单并走键盘/鼠标/失活路径，报告结构与输入诊断同构。
        if mode == "--native-surface-menu"
        {
            let json = match desktop_tools_lib::native_ui::render::run_menu().map(|report| serde_json::to_string_pretty(&report))
            {
                Ok(Ok(json)) => json,
                Ok(Err(error)) => { eprintln!("原生菜单诊断报告序列化失败：{error}"); std::process::exit(1) }
                Err(error) => { eprintln!("原生菜单诊断失败：{error}"); std::process::exit(1) }
            };
            if let Some(path) = std::env::var_os("DESKTOP_NATIVE_SURFACE_REPORT")
            {
                if let Err(error) = std::fs::write(&path, &json)
                {
                    eprintln!("原生菜单诊断报告写入失败（{}）：{error}", std::path::Path::new(&path).display());
                    std::process::exit(1);
                }
            }
            println!("{json}");
            std::process::exit(0);
        }
        // 命中与焦点诊断的报告结构与其他诊断不同，统一转成 JSON 后再走同一段落盘/退出逻辑。
        if mode == "--native-surface-input" || mode == "--native-surface-input-live" || mode == "--native-surface-input-fixture"
        {
            let result = if mode != "--native-surface-input"
            {
                desktop_tools_lib::native_ui::render::run_live(mode == "--native-surface-input-fixture").map(|r| serde_json::to_string_pretty(&r))
            }
            else
            {
                desktop_tools_lib::native_ui::render::run_input().map(|r| serde_json::to_string_pretty(&r))
            };
            let json = match result
            {
                Ok(Ok(json)) => json,
                Ok(Err(error)) =>
                {
                    eprintln!("原生输入诊断报告序列化失败：{error}");
                    std::process::exit(1)
                }
                Err(error) =>
                {
                    eprintln!("原生输入诊断失败：{error}");
                    std::process::exit(1)
                }
            };
            if let Some(path) = std::env::var_os("DESKTOP_NATIVE_SURFACE_REPORT")
            {
                if let Err(error) = std::fs::write(&path, &json)
                {
                    eprintln!("原生输入诊断报告写入失败（{}）：{error}", std::path::Path::new(&path).display());
                    std::process::exit(1);
                }
            }
            println!("{json}");
            std::process::exit(0);
        }
        let report = if mode == "--native-surface-content" || mode == "--native-content-overflow-example"
        {
            desktop_tools_lib::native_ui::render::run_content(mode == "--native-content-overflow-example")
        }
        else if mode == "--native-surface-workspace"
        {
            desktop_tools_lib::native_ui::render::run_workspace(plugin_dir.as_deref())
        }
        else
        {
            desktop_tools_lib::native_ui::render::run_demo(std::time::Duration::from_secs(5))
        };
        match report
        {
            Ok(report) =>
            {
                let json = serde_json::to_string_pretty(&report).unwrap_or_else(|error| {
                    eprintln!("原生宿主报告序列化失败：{error}");
                    std::process::exit(1)
                });
                // 需要落盘时由调用方给路径，避免诊断输出污染正式产物目录。
                if let Some(path) = std::env::var_os("DESKTOP_NATIVE_SURFACE_REPORT")
                {
                    if let Err(error) = std::fs::write(&path, &json)
                    {
                        eprintln!("原生宿主报告写入失败（{}）：{error}", std::path::Path::new(&path).display());
                        std::process::exit(1);
                    }
                }
                println!("{json}");
                std::process::exit(0);
            }
            Err(error) =>
            {
                eprintln!("原生宿主演示失败：HRESULT=0x{:08X} {error}", error.code().0 as u32);
                std::process::exit(1);
            }
        }
    }
    desktop_tools_lib::run();
}

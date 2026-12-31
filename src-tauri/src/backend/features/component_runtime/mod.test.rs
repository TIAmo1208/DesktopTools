use super::{ComponentRuntimeState, validate_manifest};
use crate::contracts::{ComponentCapability, ComponentCapabilityDeclaration, ComponentInstanceSnapshot, ComponentLoadStatus, ComponentManifest, WorkspaceRect};
use serde_json::json;

/// 主题清单只按当前选中与停用名单挑选，三处主题解析共用这一条判定。
#[test]
fn active_theme_manifest_requires_selection_and_enabled_plugin()
{
    let mut manifest: ComponentManifest = serde_json::from_str(super::LOCAL_CLOCK_MANIFEST).unwrap();
    manifest.id = "plugin.theme".to_string();
    manifest.role = crate::contracts::ComponentRole::Theme;
    manifest.stylesheet = "theme.css".to_string();
    let manifests = vec![manifest]; // 当前清单里只有一个主题。
    let mut preferences = crate::contracts::settings::ApplicationPreferences::default();
    assert!(super::active_theme_manifest(&preferences, &manifests).is_none()); // 内置主题不读清单。
    preferences.theme_plugin_id = Some("plugin.theme".to_string());
    assert_eq!(super::active_theme_manifest(&preferences, &manifests).map(|manifest| manifest.id.as_str()), Some("plugin.theme")); // 选中即生效。
    preferences.disabled_plugins = vec!["plugin.theme".to_string()];
    assert!(super::active_theme_manifest(&preferences, &manifests).is_none()); // 停用后不生效。
    preferences.disabled_plugins.clear();
    preferences.theme_plugin_id = Some("plugin.missing".to_string());
    assert!(super::active_theme_manifest(&preferences, &manifests).is_none()); // 清单缺失时按未选处理。
}

/// 岛布尔值沿用 ini 旗标规则，主题即使声明也不允许上岛。
#[test]
fn island_manifest_flags_and_theme_ignore()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-island-flags-{}", std::process::id())); // 本测试独占主题资产目录。
    std::fs::create_dir_all(&directory).unwrap();
    let base = "[plugin]\nid=plugin.test\nname=test\nversion=1.0.0\nentry=main.js\n"; // 合法插件必填字段。
    for (extra, expected) in [("", false), ("island=1\n", true), ("island=0\n", false), ("island=true\n", true), ("island=false\n", false), ("island=yes\n", false), ("island=\n", false)]
    {
        let manifest = super::plugin_manifest_from_ini("test", &directory, &format!("{base}{extra}")).unwrap(); // 非法旗标不使注册失败。
        assert_eq!(manifest.island, expected, "{extra}");
    }
    std::fs::write(directory.join("theme.css"), ":root {}").unwrap();
    std::fs::write(directory.join("theme.json"), r#"{"appearance":{}}"#).unwrap();
    for flag in ["1", "0", "true", "false", "junk"]
    {
        let manifest = super::plugin_manifest_from_ini("test", &directory, &format!("{base}role=theme\nstylesheet=theme.css\nisland={flag}\n")).unwrap(); // 主题声明全部忽略且照常注册。
        assert!(!manifest.island);
    }
    assert!(!serde_json::from_str::<ComponentManifest>(super::LOCAL_CLOCK_MANIFEST).unwrap().island); // 官方 JSON 未声明时也为 false。
    std::fs::remove_dir_all(directory).unwrap();
}

/// 版本日期可选；有值必须是零填充的真实公历日期，非法值使该清单失败。
#[test]
fn plugin_updated_at_is_optional_and_validated()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-updated-at-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let base = "[plugin]\nid=plugin.test\nname=test\nversion=1.0.0\nentry=main.js\n";
    assert_eq!(super::plugin_manifest_from_ini("test", &directory, base).unwrap().updated_at, "");
    assert_eq!(super::plugin_manifest_from_ini("test", &directory, &format!("{base}updatedAt = 2026-12-31\n")).unwrap().updated_at, "2026-12-31");
    for invalid in ["2026-02-30", "2026-1-1", "2026/12/31", "2026-12-31T00:00:00", "日期"] {
        let error = super::plugin_manifest_from_ini("test", &directory, &format!("{base}updatedAt = {invalid}\n")).unwrap_err();
        assert_eq!(error, "插件更新日期无效，应为 YYYY-MM-DD", "{invalid}");
    }
    assert_eq!(serde_json::from_str::<ComponentManifest>(super::LOCAL_CLOCK_MANIFEST).unwrap().updated_at, ""); // 旧官方清单缺省为空。
    std::fs::remove_dir_all(directory).unwrap();
}

/// 官方音乐清单显式上岛；快照下发清单、合成实例与独立授权投影，不自动启用卡片。
#[test]
fn official_music_island_manifest_and_snapshot()
{
    let sources = [("official.music-control".to_string(), super::MUSIC_MANIFEST.to_string()), ("official.local-clock".to_string(), super::LOCAL_CLOCK_MANIFEST.to_string()), ("official.weather".to_string(), super::WEATHER_MANIFEST.to_string()), ("official.collect-box".to_string(), super::COLLECT_MANIFEST.to_string())]; // 使用随程序编译的真实官方清单。
    let directory = std::env::temp_dir().join("desktop-tools-official-music-island"); // 不读取仓库插件目录，也不创建持久布局。
    let runtime = ComponentRuntimeState::from_manifest_sources(&sources, Vec::new(), Vec::new(), &directory);
    let (_, available) = runtime.island_snapshot(&[]).unwrap(); // 未勾选时仍向设置页下发可用岛卡。
    assert_eq!(
        {
            let mut ids = available.manifests.iter().filter(|manifest| manifest.island).map(|manifest| manifest.id.as_str()).collect::<Vec<_>>();
            ids.sort_unstable();
            ids
        },
        ["official.collect-box", "official.music-control", "official.weather"]
    );
    assert!(available.instances.is_empty());
    let (instances, snapshot) = runtime.island_snapshot(&["official.music-control".into()]).unwrap(); // 与 get_island_snapshot 使用同一投影函数。
    assert_eq!(instances.len(), 1);
    assert_eq!(instances[0].instance_id, "island.official.music-control");
    assert_eq!(instances[0].component_id, "official.music-control");
    assert_eq!(snapshot.instances.len(), 1);
    assert_eq!(snapshot.instances[0].status, ComponentLoadStatus::Ready);
    assert_eq!(snapshot.instances[0].entry.as_deref(), Some("official:music-control"));
    assert_eq!(snapshot.instances[0].authorized_capabilities, [ComponentCapability::ReadCurrentMedia]);
    assert!(runtime.instances.lock().unwrap().is_empty()); // 岛投影不能写工作区注册集合。
}

/// 合成岛实例按首次卡片顺序注册，并沿用清单逐实例能力边界，不占桌面格子配额。
#[test]
fn island_instances_preserve_order_and_capabilities()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-island-instances-{}", std::process::id())); // 解析不要求入口脚本已经存在。
    std::fs::create_dir_all(&directory).unwrap();
    let mut plugins = Vec::new(); // 测试清单与实际 ini 解析共用同一路径。
    for (id, extra) in [("plugin.clock", "island=1\nrequired_capabilities=read-host-time\n"), ("plugin.media", "island=true\nrequired_capabilities=read-current-media\n"), ("plugin.off", "island=false\n")]
    {
        plugins.push(super::plugin_manifest_from_ini("test", &directory, &format!("[plugin]\nid={id}\nname=test\nversion=1.0.0\nentry=main.js\nmaxTiles=1\n{extra}")).unwrap());
    }
    let runtime = ComponentRuntimeState::from_manifest_sources(&[], Vec::new(), plugins, &directory); // 只含本测试声明的清单。
    let order = ["plugin.media", "plugin.missing", "plugin.off", "plugin.clock", "plugin.media"].map(str::to_string); // 包含未知、未启用与重复候选。
    let instances = runtime.island_instances(&order); // 不调用格子配额校验，也不写入工作区。
    assert_eq!(instances.iter().map(|instance| instance.instance_id.as_str()).collect::<Vec<_>>(), ["island.plugin.media", "island.plugin.clock"]);
    for instance in &instances
    {
        assert!(instance.monitor_id.is_empty());
        assert!(instance.projection_monitor_id.is_none() && instance.projection_bounds.is_none());
        assert_eq!(instance.bounds, WorkspaceRect { left: 0.0, top: 0.0, width: 0.0, height: 0.0 });
        assert_eq!(instance.state_version, 1);
        assert_eq!(instance.state, json!({}));
    }
    let mut desktop = instances[1].clone(); // 工作区实例只通过原有工作区入口注册。
    desktop.instance_id = "desktop.clock".into();
    let workspace_snapshot = runtime.snapshot(&[desktop.clone()]).unwrap();
    assert!(runtime.invoke_capability(&[desktop.clone()], "desktop.clock", ComponentCapability::ReadHostTime).is_ok());
    assert!(runtime.invoke_capability(&[desktop.clone()], "desktop.clock", ComponentCapability::ReadCurrentMedia).is_err());
    let (projected, snapshot) = runtime.island_snapshot(&order).unwrap(); // 岛按需投影，不修改共享工作区注册集合。
    assert_eq!(projected, instances);
    assert_eq!(runtime.instances.lock().unwrap().as_slice(), workspace_snapshot.instances.as_slice());
    assert_eq!(runtime.invoke_capability(&[desktop], "island.plugin.clock", ComponentCapability::ReadHostTime).unwrap_err().code, "invalid-component-instance");
    for registration in &snapshot.instances
    {
        assert_eq!(registration.status, ComponentLoadStatus::Ready);
        assert_eq!(registration.authorized_capabilities, runtime.catalog().manifests[&registration.component_id].required_capabilities);
    }
    assert!(runtime.invoke_capability(&instances, "island.plugin.clock", ComponentCapability::ReadHostTime).is_ok());
    assert_eq!(runtime.instances.lock().unwrap().as_slice(), workspace_snapshot.instances.as_slice()); // 能力查询也不污染工作区快照。
    assert_eq!(runtime.revision.load(std::sync::atomic::Ordering::Relaxed), workspace_snapshot.revision);
    assert_eq!(runtime.invoke_capability(&instances, "island.plugin.clock", ComponentCapability::ReadCurrentMedia).unwrap_err().code, "component-capability-denied");
    assert_eq!(runtime.invoke_capability(&instances, "island.plugin.off", ComponentCapability::ReadHostTime).unwrap_err().code, "invalid-component-instance");
    std::fs::remove_dir_all(directory).unwrap();
}

/// 主题清单与数据经过真实目录扫描，错误均进入隔离失败集合。
#[test]
fn theme_manifest_validates_assets_and_appearance()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-theme-{}", std::process::id())); // 本测试独占来源。
    let folder = directory.join("theme"); // 主题与普通格子复用同一清单。
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("main.js"), "").unwrap();
    std::fs::write(folder.join("theme.css"), ":root {}").unwrap();
    let base = "[plugin]\nid=plugin.theme\nname=theme\nversion=1.0.0\nentry=main.js\ncreatable=true\nmaxTiles=5\n"; // 保留原有 entry 校验。
    let theme = format!("{base}role=theme\nstylesheet=theme.css\n"); // 合法主题声明。
    std::fs::write(folder.join("theme.json"), r##"{"appearance":{"accentColor":"#Ab12Cd","desktopAccentColor":"#123456","cornerRadius":12,"islandRadius":16,"fontFamily":"Arial","fontSize":18},"notification":{"surface":"#0d1322","text":"#e8f1ff","success":"#00f5a0","weight":"semibold","cornerStyle":"bevel","cornerSize":12},"boot":{"durationMs":2600},"uiTokens":{"light":{"background":"#f7f5ef","text":"#26221c","actionHover":"#2f5f70"},"dark":{"surface":"#191f26","errorSurface":"#2b1d1c"}},"ui":{"settings.radius.surface":10,"settings.color.surface":"#101010","official.weather.card.radius":8}}"##).unwrap();
    std::fs::write(folder.join("manifest.ini"), &theme).unwrap();
    let runtime = ComponentRuntimeState::new(&directory); // 检查运行时下发载荷。
    assert!(runtime.catalog().failures.is_empty());
    let manifest = runtime.catalog().manifests["plugin.theme"].clone();
    assert_eq!(manifest.role, crate::contracts::ComponentRole::Theme);
    assert_eq!(manifest.stylesheet, "theme/theme.css");
    assert_eq!(manifest.version, "1.0.0");
    assert!(manifest.stylesheet_cache_key.starts_with("1.0.0-8-"));
    assert_eq!(manifest.script, "theme/main.js"); // 主题和格子一样可以带入口脚本。
    assert!(manifest.creatable); // 带入口脚本的主题可以声明创建格子。
    assert_eq!(manifest.max_tiles, 5);
    assert_eq!(manifest.theme_appearance.as_ref().unwrap().island_radius, Some(16));
    assert_eq!(serde_json::to_value(manifest.theme_appearance).unwrap()["accentColor"], "#Ab12Cd");
    let notification = manifest.theme_notification.clone().expect("主题可以声明消息配色"); // 未声明的字段留给内置调色板。
    assert_eq!((notification.surface.as_deref(), notification.text.as_deref()), (Some("#0d1322"), Some("#e8f1ff")));
    let ui_tokens = manifest.theme_ui_tokens.clone().expect("主题可以声明界面调色板");
    assert_eq!(ui_tokens.light.as_ref().and_then(|set| set.background.as_deref()), Some("#f7f5ef"));
    assert_eq!(ui_tokens.dark.as_ref().and_then(|set| set.error_surface.as_deref()), Some("#2b1d1c"));
    let theme_ui = manifest.theme_ui.as_ref().expect("主题可以声明 UI 参数");
    assert_eq!(theme_ui["settings.radius.surface"], 10);
    assert_eq!(theme_ui["settings.color.surface"], "#101010");
    assert_eq!(theme_ui["official.weather.card.radius"], 8);
    assert_eq!(notification.border, None);
    assert_eq!(notification.success.as_deref(), Some("#00f5a0")); // 状态色可选，逐项覆盖内置语义色。
    assert_eq!(notification.weight.as_deref(), Some("semibold")); // 字重只接受四个枚举。
    assert_eq!(notification.corner_style.as_deref(), Some("bevel"));
    assert_eq!(notification.corner_size, Some(12));
    assert_eq!(manifest.theme_boot.as_ref().and_then(|boot| boot.duration_ms), Some(2600)); // 启动覆盖层时长归主题数据。
    std::fs::remove_file(folder.join("main.js")).unwrap();
    let scriptless = ComponentRuntimeState::new(&directory).catalog().manifests["plugin.theme"].clone();
    assert!(scriptless.script.is_empty()); // 入口脚本缺失时不下发，无脚本主题不产生加载失败。
    assert!(!scriptless.creatable); // 没有格子入口的主题不能创建，也不读格子上限。
    assert_eq!(scriptless.max_tiles, 0);
    let unchanged = scriptless.stylesheet_cache_key.clone();
    assert_eq!(ComponentRuntimeState::new(&directory).catalog().manifests["plugin.theme"].stylesheet_cache_key, unchanged); // 未改文件时缓存键稳定。
    std::fs::write(folder.join("theme.css"), ":root { color: red; }").unwrap();
    let changed = ComponentRuntimeState::new(&directory).catalog().manifests["plugin.theme"].stylesheet_cache_key.clone();
    assert_ne!(changed, unchanged); // 文件大小变化即使时间戳粒度不足也会让缓存键变化。
    std::fs::write(folder.join("theme.css"), ":root {}").unwrap();
    std::fs::write(folder.join("main.js"), "").unwrap();
    for body in [base.to_string(), format!("{base}role=tile\n")]
    {
        std::fs::write(folder.join("manifest.ini"), body).unwrap();
        let runtime = ComponentRuntimeState::new(&directory); // 缺省与显式 tile 保持既有结果。
        let manifest = runtime.catalog().manifests["plugin.theme"].clone();
        assert_eq!(manifest.role, crate::contracts::ComponentRole::Tile);
        assert_eq!(manifest.script, "theme/main.js");
        assert!(manifest.creatable);
        assert_eq!(manifest.max_tiles, 5);
        assert!(manifest.stylesheet.is_empty() && manifest.theme_appearance.is_none());
    }
    for suffix in ["role=unknown\n", "role=theme\nstylesheet=../theme.css\n", "role=theme\nstylesheet=/theme.css\n", "role=theme\nstylesheet=C:/theme.css\n", "role=theme\nstylesheet=sub\\theme.css\n", "role=theme\nstylesheet=main.js\n", "role=theme\nstylesheet=missing.css\n"]
    {
        std::fs::write(folder.join("manifest.ini"), format!("{base}{suffix}")).unwrap();
        assert_eq!(ComponentRuntimeState::new(&directory).catalog().failures.len(), 1, "{suffix}");
    }
    // 纯数据主题：只声明主题身份，没有入口脚本与样式表。
    std::fs::write(folder.join("manifest.ini"), "[plugin]\nid=plugin.theme\nname=theme\nversion=1.0.0\nrole=theme\n").unwrap();
    let runtime = ComponentRuntimeState::new(&directory);
    assert!(runtime.catalog().failures.is_empty(), "纯数据主题应注册：{:?}", runtime.catalog().failures);
    let manifest = runtime.catalog().manifests["plugin.theme"].clone();
    assert!(manifest.script.is_empty() && manifest.stylesheet.is_empty(), "没有入口脚本与样式表：{manifest:?}");
    assert!(!manifest.creatable, "没有入口脚本的主题不能创建格子");
    std::fs::write(folder.join("manifest.ini"), &theme).unwrap();

    std::fs::write(folder.join("manifest.ini"), theme.replace("entry=main.js", "entry=../main.js")).unwrap();
    assert_eq!(ComponentRuntimeState::new(&directory).catalog().failures.len(), 1);
    std::fs::write(folder.join("manifest.ini"), &theme).unwrap();
    for body in [r##"{"appearance":{"accentColor":"#123456"},"notification":{"surface":"0d1322"}}"##, r##"{"appearance":{"accentColor":"#123456"},"notification":{"text":"#12345g"}}"##, r##"{"appearance":{"accentColor":"#123456"},"notification":{"unknown":"#123456"}}"##, r##"{"appearance":{"accentColor":"#123456"},"notification":{"weight":"heavy"}}"##, r##"{"appearance":{"accentColor":"#123456"},"notification":{"warning":"#12"}}"##, r##"{"appearance":{"accentColor":"#123456"},"notification":{"cornerSize":0}}"##, r##"{"appearance":{"accentColor":"#123456"},"notification":{"cornerSize":25}}"##, r##"{"appearance":{"accentColor":"#123456"},"notification":{"cornerStyle":"cut"}}"##, r##"{"appearance":{"accentColor":"#123456"},"notification":{"cornerEdge":"#fce300"}}"##, r##"{"appearance":{"accentColor":"#123456"},"boot":{"durationMs":20000}}"##]
    {
        std::fs::write(folder.join("theme.json"), body).unwrap();
        assert_eq!(ComponentRuntimeState::new(&directory).catalog().failures.len(), 1, "{body}"); // 消息配色非法或字段未知都拒绝注册。
    }
    std::fs::write(folder.join("theme.json"), r##"{"appearance":{"accentColor":"#Ab12Cd","desktopAccentColor":"#123456","cornerRadius":12,"islandRadius":16,"fontFamily":"Arial","fontSize":18},"notification":{"surface":"#0d1322","text":"#e8f1ff","success":"#00f5a0","weight":"semibold","cornerStyle":"bevel","cornerSize":12},"boot":{"durationMs":2600}}"##).unwrap();
    for body in [r##"{"appearance":{"accentColor":"red"}}"##, r##"{"appearance":{"desktopAccentColor":"#12345g"}}"##, r#"{"appearance":{"fontFamily":"Unknown"}}"#, r#"{"appearance":{"fontSize":19}}"#, r#"{"appearance":{"fontSize":11}}"#, r#"{"appearance":{"fontSize":12.5}}"#, r#"{"appearance":{"islandRadius":17}}"#, r#"{"appearance":{"islandRadius":-1}}"#, r#"{"appearance":{"islandRadius":1.5}}"#, r#"{"appearance":{"islandRadius":"12"}}"#, r#"{"appearance":{"cornerRadius":13}}"#, r#"{"appearance":{"cornerRadius":-1}}"#, "{}", "not-json"]
    {
        std::fs::write(folder.join("theme.json"), &body).unwrap();
        assert_eq!(ComponentRuntimeState::new(&directory).catalog().failures.len(), 1, "{body}");
    }
    std::fs::write(folder.join("theme.json"), " ".repeat(65537)).unwrap();
    assert_eq!(ComponentRuntimeState::new(&directory).catalog().failures.len(), 1);
    std::fs::remove_file(folder.join("theme.json")).unwrap();
    assert_eq!(ComponentRuntimeState::new(&directory).catalog().failures.len(), 1);
    std::fs::write(folder.join("theme.json"), r#"{"appearance":{}}"#).unwrap();
    let runtime = ComponentRuntimeState::new(&directory); // 缺省覆盖字段序列化为 null。
    assert_eq!(serde_json::to_value(&runtime.catalog().manifests["plugin.theme"].theme_appearance).unwrap(), json!({"accentColor":null,"desktopAccentColor":null,"cornerRadius":null,"islandRadius":null,"fontFamily":null,"fontSize":null}));
    let linked = folder.join("linked"); // 无需管理员权限的目录联接，用于覆盖重解析点路径。
    let output = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(&linked).arg(&folder).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    std::fs::write(folder.join("manifest.ini"), theme.replace("stylesheet=theme.css", "stylesheet=linked/theme.css")).unwrap();
    assert_eq!(ComponentRuntimeState::new(&directory).catalog().failures.len(), 1);
    std::fs::remove_dir(&linked).unwrap();
    std::fs::write(folder.join("manifest.ini"), &theme).unwrap();
    std::fs::remove_file(folder.join("theme.json")).unwrap();
    let output = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(folder.join("theme.json")).arg(&folder).output().unwrap(); // 数据文件名同样拒绝重解析点。
    assert!(output.status.success());
    assert_eq!(ComponentRuntimeState::new(&directory).catalog().failures.len(), 1);
    std::fs::remove_dir(folder.join("theme.json")).unwrap();
    std::fs::remove_dir_all(&directory).unwrap();
}

/// 主题自带字体按清单校验并在快照里给出插件根相对路径。
#[test]
fn theme_fonts_are_validated_and_published()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-theme-fonts-{}", std::process::id())); // 本测试独占来源。
    let folder = directory.join("theme");
    std::fs::create_dir_all(folder.join("fonts")).unwrap();
    std::fs::write(folder.join("theme.css"), ":root {}").unwrap();
    // 测试临时副本使用 Windows 自带字体，不依赖仓库中的主题或安装新字族。
    std::fs::copy(std::path::PathBuf::from(std::env::var_os("WINDIR").unwrap()).join("Fonts/segoeui.ttf"),folder.join("fonts/sample.ttf")).unwrap();
    std::fs::write(folder.join("fonts/bad.woff2"), vec![0u8; 128]).unwrap();
    std::fs::write(folder.join("manifest.ini"), "[plugin]\nid=plugin.theme\nname=theme\nversion=1.0.0\nentry=main.js\nrole=theme\nstylesheet=theme.css\n").unwrap();
    let theme = |fonts: &str, appearance: &str| format!("{{\"appearance\":{appearance},\"fonts\":{fonts}}}");
    let valid = r#"[{"family":"宋律宋体","file":"fonts/sample.ttf"}]"#; // 缺省字重与字形。
    let declared = r#"{"fontFamily":"宋律宋体"}"#;
    std::fs::write(folder.join("theme.json"), theme(valid, declared)).unwrap();
    let runtime = ComponentRuntimeState::new(&directory);
    assert!(runtime.catalog().failures.is_empty());
    let font = runtime.catalog().manifests["plugin.theme"].theme_fonts[0].clone();
    assert_eq!((font.family.as_str(), font.file.as_str(), font.weight, font.style.as_str()), ("宋律宋体", "theme/fonts/sample.ttf", 400, "normal"));
    let mut prefs = crate::contracts::settings::ApplicationPreferences { theme_plugin_id: Some("plugin.theme".into()), font_family: "宋律宋体".into(), ..Default::default() };
    let first = runtime.active_font(&prefs).unwrap();
    assert!(std::sync::Arc::ptr_eq(&first,&runtime.active_font(&prefs).unwrap()));
    prefs.disabled_plugins.push("plugin.theme".into()); assert!(runtime.active_font(&prefs).is_none());
    prefs.disabled_plugins.clear(); assert!(!std::sync::Arc::ptr_eq(&first,&runtime.active_font(&prefs).unwrap()));
    let before_rescan=runtime.active_font(&prefs).unwrap(); runtime.reload_plugins();
    assert!(!std::sync::Arc::ptr_eq(&before_rescan,&runtime.active_font(&prefs).unwrap()),"同名插件重扫也要失效");
    for body in [
        theme(r#"[{"family":"宋律宋体","file":"fonts/bad.woff2"}]"#, declared), // 有扩展名但内容不是字体。
        theme(r#"[{"family":"宋律宋体","file":"fonts/songti.ttf"}]"#, declared),           // 文件不存在。
        theme(r#"[{"family":"宋律宋体","file":"../songti.woff2"}]"#, declared),            // 跳出插件文件夹。
        theme(r#"[{"family":"宋律宋体","file":"fonts/songti.png"}]"#, declared),           // 扩展名不支持。
        theme(r#"[{"family":"Arial; color:red","file":"fonts/sample.ttf"}]"#, declared), // 族名带注入字符。
        theme(r#"[{"family":"宋律宋体","file":"fonts/sample.ttf","weight":99}]"#, declared),
        theme(r#"[{"family":"宋律宋体","file":"fonts/sample.ttf","style":"oblique"}]"#, declared),
        theme(r#"[{"family":"宋律宋体","file":"fonts/sample.ttf"},{"family":"宋律宋体","file":"fonts/sample.ttf"}]"#, declared),                               // 族名重复。
        theme(&format!("[{}]", (0..5).map(|index| format!(r#"{{"family":"字体{index}","file":"fonts/sample.ttf"}}"#)).collect::<Vec<_>>().join(",")), declared), // 超过数量上限。
        theme(valid, r#"{"fontFamily":"没有声明的字体"}"#),                                                                                                        // 外观字体既不在系统名单也不在本主题。
    ]
    {
        std::fs::write(folder.join("theme.json"), &body).unwrap();
        assert_eq!(ComponentRuntimeState::new(&directory).catalog().failures.len(), 1, "{body}");
    }
    std::fs::write(folder.join("fonts/big.woff2"), vec![0u8; 16 * 1024 * 1024 + 1]).unwrap();
    std::fs::write(folder.join("theme.json"), theme(r#"[{"family":"宋律宋体","file":"fonts/big.woff2"}]"#, declared)).unwrap();
    assert_eq!(ComponentRuntimeState::new(&directory).catalog().failures.len(), 1); // 单文件超过 16 MiB。
    std::fs::remove_dir_all(&directory).unwrap();
}

/// 仓库里的预设插件都能经真实扫描注册：清单、样式表或主题数据写错会在这里失败。
#[test]
fn repo_preset_plugins_register()
{
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugin"); // 仓库预设插件根。
    let runtime = ComponentRuntimeState::new(&root);
    let catalog = runtime.catalog();
    assert!(catalog.failures.is_empty(), "{:?}", catalog.failures);
    let theme = catalog.manifests.get("plugin.theme-songlv").unwrap(); // 主题预设必须注册为主题角色。
    assert_eq!(theme.role, crate::contracts::ComponentRole::Theme);
    // 宋律/青笺已迁移为纯数据主题：没有样式表与入口脚本，界面令牌走 uiTokens。
    assert!(theme.stylesheet.is_empty() && theme.script.is_empty(), "纯数据主题没有样式表与脚本：{theme:?}");
    assert!(theme.theme_ui_tokens.is_some(), "纯数据主题应声明界面令牌");
    assert!(catalog.manifests.contains_key("plugin.theme-qingjian"));
    assert!(catalog.manifests.contains_key("plugin.astrbot-status"));
    // 夜之城与封锁橙同样已迁移为纯数据主题：没有入口脚本与样式表，自带的时钟格子随之移除。
    let night_city = catalog.manifests.get("plugin.theme-nightcity").unwrap();
    assert_eq!(night_city.role, crate::contracts::ComponentRole::Theme);
    assert!(night_city.script.is_empty() && night_city.stylesheet.is_empty(), "夜之城应是纯数据主题：{night_city:?}");
    assert!(!night_city.creatable, "没有入口脚本的主题不能创建格子");
    assert!(night_city.theme_ui_tokens.is_some());
    let blockade = catalog.manifests.get("plugin.theme-blockade").unwrap();
    assert_eq!(blockade.role, crate::contracts::ComponentRole::Theme);
    assert!(blockade.script.is_empty() && blockade.stylesheet.is_empty(), "封锁橙应是纯数据主题：{blockade:?}");
    assert!(!blockade.creatable);
}

/// [tiles] 子节按行保留顺序，非法键、重复键和空节都让清单无效。
#[test]
fn plugin_tile_types_parse_in_order_and_reject_invalid_entries()
{
    let parsed = super::parse_plugin_tiles("[plugin]\nid = plugin.multi\n\n[tiles]\nstatus = 连通状态\nmessages = 消息数\n").unwrap();
    assert_eq!(parsed.iter().map(|tile_type| tile_type.key.as_str()).collect::<Vec<_>>(), ["status", "messages"]); // 第一节是默认类型。
    assert_eq!(parsed[0].name, "连通状态");
    assert!(super::parse_plugin_tiles("[plugin]\nid = plugin.multi\n").unwrap().is_empty(), "没有子节时按隐式单类型处理");
    for invalid in ["[plugin]\nid = p\n[tiles]\n", "[plugin]\nid = p\n[tiles]\nStatus = 甲\n", "[plugin]\nid = p\n[tiles]\na = 甲\na = 乙\n", "[plugin]\nid = p\n[tiles]\na = \n", "[plugin]\nid = p\n[tiles]\na = 一二三四五六七八九十一二三四五六七八九十一二三四五\n"]
    {
        assert!(super::parse_plugin_tiles(invalid).is_err(), "{invalid}");
    }
}

/// 点开头的目录不注册，作者@名称 的文件夹按同一份清单校验。
#[test]
fn plugin_scan_skips_dot_folders_and_accepts_author_prefix()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-plugin-folders-{}", std::process::id())); // 本测试独占目录。
    let _ = std::fs::remove_dir_all(&directory);
    let installed = directory.join("张三@时钟");
    std::fs::create_dir_all(&installed).unwrap();
    std::fs::write(installed.join("manifest.ini"), "[plugin]\nid = plugin.clock\nname = 时钟\nversion = 1.0.0\nentry = main.js\nauthor = 张三\n").unwrap();
    let hidden = directory.join(".install-1"); // 安装临时目录。
    std::fs::create_dir_all(&hidden).unwrap();
    std::fs::write(hidden.join("manifest.ini"), "[plugin]\nid = plugin.hidden\nname = hidden\nversion = 1.0.0\nentry = main.js\n").unwrap();
    let runtime = ComponentRuntimeState::new(&directory);
    let catalog = runtime.catalog();
    assert!(catalog.failures.is_empty(), "{:?}", catalog.failures);
    assert_eq!(catalog.manifests["plugin.clock"].script, "张三@时钟/main.js");
    assert!(!catalog.manifests.contains_key("plugin.hidden"), "点开头的目录不注册");
    std::fs::remove_dir_all(&directory).unwrap();
}

/// 两端字体白名单逐项相等，防止只修改一侧导致有效主题无法保存。
#[test]
fn theme_font_allowlist_matches_preferences_contract()
{
    let source = include_str!("../../../../../src/contracts/settings.ts"); // 前端偏好契约原文。
    let declaration = source.split("export const APPLICATION_FONTS = ").nth(1).unwrap().split(" as const;").next().unwrap(); // 只读取白名单数组。
    let fonts: Vec<String> = serde_json::from_str(declaration).unwrap();
    assert_eq!(fonts, super::APPLICATION_FONTS);
}

/// 插件槽允许声明已知能力集合；重复与未知能力仍失败，官方清单维持原限制。
#[test]
fn plugin_slot_validates_identity_entry_and_capability_sets()
{
    let mut manifest: ComponentManifest = serde_json::from_str(super::LOCAL_CLOCK_MANIFEST).unwrap(); // 从有效官方清单构造边界输入。
    manifest.id = "plugin.test".to_string();
    manifest.entry = super::PLUGIN_SLOT_ENTRY.to_string();
    for capability in [ComponentCapability::ReadHostTime, ComponentCapability::ReadCurrentMedia]
    {
        manifest.required_capabilities = vec![capability];
        assert_eq!(validate_manifest(&manifest), Ok(()));
    }
    manifest.required_capabilities = vec![ComponentCapability::ReadHostTime, ComponentCapability::ReadCurrentMedia, ComponentCapability::LoopbackChannel, ComponentCapability::PluginCredential, ComponentCapability::PublishIslandMessage, ComponentCapability::OpenUri];
    assert_eq!(validate_manifest(&manifest), Ok(()), "插件可声明多个已知能力");
    manifest.required_capabilities = vec![ComponentCapability::ReadHostTime, ComponentCapability::ReadHostTime];
    assert_eq!(validate_manifest(&manifest).unwrap_err().code, "invalid-component-manifest", "重复能力仍失败");
    assert!(serde_json::from_value::<ComponentCapability>(json!("read-registry")).is_err(), "未知能力在解析阶段失败");
    manifest.required_capabilities = vec![ComponentCapability::ReadHostTime];
    for (id, entry) in [("official.weather", "official:local-clock"), ("plugin.test", "official:local-clock"), ("official.local-clock", "plugin:slot"), ("plugin.test", "https://example.com/plugin.js")]
    {
        manifest.id = id.to_string();
        manifest.entry = entry.to_string();
        assert_eq!(validate_manifest(&manifest).unwrap_err().code, "invalid-component-manifest");
    }
    // 官方清单仍只允许自身需要的那一个能力。
    let mut official: ComponentManifest = serde_json::from_str(super::MUSIC_MANIFEST).unwrap();
    official.required_capabilities = vec![ComponentCapability::ReadCurrentMedia, ComponentCapability::ReadHostTime];
    assert_eq!(validate_manifest(&official).unwrap_err().code, "invalid-component-manifest");
}

/// 岛上实例与工作区实例共用能力授权：声明 loopback-channel 的岛插件可注册，未声明能力仍被拒。
#[test]
fn island_instances_authorize_only_declared_capabilities()
{
    let mut manifest: ComponentManifest = serde_json::from_str(super::LOCAL_CLOCK_MANIFEST).unwrap();
    manifest.id = "plugin.island-test".to_string();
    manifest.name = "岛测试".to_string();
    manifest.entry = super::PLUGIN_SLOT_ENTRY.to_string();
    manifest.island = true;
    manifest.required_capabilities = vec![ComponentCapability::LoopbackChannel, ComponentCapability::OpenUri];
    let source = serde_json::to_string(&manifest).unwrap();
    let directory = std::env::temp_dir().join(format!("desktop-tools-island-capability-{}", std::process::id())); // 不读仓库插件目录。
    let runtime = ComponentRuntimeState::from_manifest_sources(&[("plugin.island-test".to_string(), source)], Vec::new(), Vec::new(), &directory);
    let instances = runtime.island_instances(&["plugin.island-test".to_string()]);
    assert_eq!(instances.len(), 1);
    assert_eq!(instances[0].instance_id, "island.plugin.island-test");
    let registration = runtime.authorize_capability_on(&instances, "island.plugin.island-test", ComponentCapability::LoopbackChannel).expect("岛实例可按清单能力注册通道");
    assert_eq!(registration.component_id, "plugin.island-test");
    assert_eq!(runtime.authorize_capability_on(&instances, "island.plugin.island-test", ComponentCapability::PluginCredential).unwrap_err().code, "component-capability-denied", "未声明能力仍拒绝");
    assert_eq!(runtime.authorize_capability_on(&instances, "plugin.island-test", ComponentCapability::LoopbackChannel).unwrap_err().code, "invalid-component-instance", "岛授权只对合成实例身份有效");
}

/// 实际目录来源有界读取、坏清单隔离、缺失目录为空、官方身份优先。
#[test]
fn plugin_directory_sources_are_bounded_and_isolated()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-plugin-manifests-{}", std::process::id())); // 本测试独占的临时来源。
    assert!(ComponentRuntimeState::new(&directory).catalog().failures.is_empty());
    std::fs::create_dir_all(&directory).unwrap();
    let valid = directory.join("测试"); // 文件夹名必须等于 ini 的 name。
    std::fs::create_dir_all(valid.join("dist")).unwrap();
    std::fs::write(valid.join("dist/main.js"), "var ok = 1;").unwrap();
    std::fs::write(valid.join("manifest.ini"), "[plugin]\nid = plugin.test\nname = 测试\nversion = 1.2.3\nentry = dist/main.js\n").unwrap();
    std::fs::write(directory.join("plugin.test.json"), "{\"id\":\"plugin.flat\"}").unwrap(); // 根上的旧清单不再识别。
    let broken = directory.join("坏清单");
    std::fs::create_dir_all(&broken).unwrap();
    std::fs::write(broken.join("manifest.ini"), "not-ini").unwrap();
    let large = directory.join("过大");
    std::fs::create_dir_all(&large).unwrap();
    std::fs::write(large.join("manifest.ini"), " ".repeat(65537)).unwrap();
    let duplicate = directory.join("重复");
    std::fs::create_dir_all(&duplicate).unwrap();
    std::fs::write(duplicate.join("main.js"), "var clock = 1;").unwrap();
    std::fs::write(duplicate.join("manifest.ini"), "[plugin]\nid = plugin.test\nname = 重复\nversion = 1.0.0\nentry = main.js\n").unwrap();
    let runtime = ComponentRuntimeState::new(&directory); // 先注册的合法插件保留，后来的同身份只进失败。
    assert_eq!(runtime.catalog().manifests["plugin.test"].script, "测试/dist/main.js");
    assert_eq!(runtime.catalog().manifests["plugin.test"].entry, super::PLUGIN_SLOT_ENTRY);
    assert!(!runtime.catalog().manifests.contains_key("plugin.flat"));
    assert_eq!(runtime.catalog().manifests["official.local-clock"].name, serde_json::from_str::<ComponentManifest>(super::LOCAL_CLOCK_MANIFEST).unwrap().name);
    assert_eq!(runtime.catalog().failures.iter().map(|failure| failure.component_id.as_str()).collect::<Vec<_>>(), ["plugin.test", "坏清单", "过大"]);
    assert!(runtime.catalog().failures.iter().any(|failure| failure.message.contains("64 KiB")));
    std::fs::remove_dir_all(&directory).unwrap();
}

/// 名称、版本、入口和程序版本区间不通过时只进入 failures。
#[test]
fn plugin_folder_manifest_rejects_invalid_package_fields()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-plugin-ini-{}", std::process::id())); // 本测试独占的临时来源。
    let write = |folder: &str, body: &str, script: bool| {
        let path = directory.join(folder); // 一个待校验的插件文件夹。
        std::fs::create_dir_all(&path).unwrap();
        if script
        {
            std::fs::write(path.join("main.js"), "var x = 1;").unwrap();
        }
        std::fs::write(path.join("manifest.ini"), body).unwrap();
    };
    write("时钟", "[plugin]\nid = clock\nname = 时钟\nversion = 1.0.0\nentry = main.js\n", true);
    write("坏名", "[plugin]\nid = plugin.bad\nname = 坏名\nversion = 1.0.0\nentry = ../main.js\n", true);
    write("坏版本", "[plugin]\nid = plugin.badver\nname = 坏版本\nversion = 1.0\nentry = main.js\n", true);
    write("过高", "[plugin]\nid = plugin.high\nname = 过高\nversion = 1.0.0\nentry = main.js\nminAppVersion = 99.0.0\n", true);
    let runtime = ComponentRuntimeState::new(&directory);
    assert!(runtime.catalog().manifests.keys().all(|id| !id.starts_with("plugin.") && id != "clock"));
    assert_eq!(runtime.catalog().failures.len(), 4);
    std::fs::remove_dir_all(&directory).unwrap();
}

/// Debug 清单与默认实例严格跟随 Rust 构建模式。
#[test]
fn debug_widget_is_registered_only_in_debug_builds()
{
    let runtime = ComponentRuntimeState::new(&std::env::temp_dir().join(format!("desktop-tools-no-plugins-{}", std::process::id()))); // 当前构建注册表。
    let instances = runtime.default_instances(); // 当前构建默认实例。
    assert_eq!(instances.iter().any(|instance| instance.component_id == "official.debug-test"), cfg!(debug_assertions));
    assert_eq!(runtime.catalog().manifests.contains_key("official.debug-test"), cfg!(debug_assertions));
}

/// 天气格子由用户显式创建，默认集合不再注入天气实例。
#[test]
fn default_instances_do_not_contain_a_weather_tile()
{
    let runtime = ComponentRuntimeState::new(&std::env::temp_dir().join(format!("desktop-tools-no-plugins-{}", std::process::id()))); // 当前构建注册表。
    let instances = runtime.default_instances(); // 当前构建默认实例。

    assert!(runtime.catalog().manifests.contains_key("official.weather"), "天气清单本身仍须注册，否则用户无法创建天气格子");
    assert!(!instances.iter().any(|instance| instance.component_id == "official.weather"));
}

/// 独立身份保护新订阅，宿主清理不影响其他屏幕。
#[test]
fn time_subscriptions_are_scoped_and_do_not_reuse_identity()
{
    let first = ComponentRuntimeState::subscribe_time("test-clock-left".to_string()); // 左屏旧页面。
    let other = ComponentRuntimeState::subscribe_time("test-clock-right".to_string()); // 右屏保持活动。
    ComponentRuntimeState::clear_time_monitor("test-clock-left");
    assert!(!ComponentRuntimeState::has_time_consumers("test-clock-left"));
    let next = ComponentRuntimeState::subscribe_time("test-clock-left".to_string()); // 左屏重载后的新页面。
    assert_ne!(first, next);
    ComponentRuntimeState::unsubscribe_time(first);
    assert!(ComponentRuntimeState::has_time_consumers("test-clock-left"));
    assert!(ComponentRuntimeState::has_time_consumers("test-clock-right"));
    ComponentRuntimeState::unsubscribe_time(next);
    ComponentRuntimeState::unsubscribe_time(other);
    assert!(!ComponentRuntimeState::has_time_consumers("test-clock-left"));
    assert!(!ComponentRuntimeState::has_time_consumers("test-clock-right"));
}

/// 验证未授权能力在清单注册边界被拒绝。
#[test]
fn manifest_rejects_an_unauthorized_capability_set()
{
    let manifest = ComponentManifest { theme_ui_tokens: None, theme_ui: None, theme_notification: None, theme_boot: None, id: "official.local-clock".to_string(), name: "本地时间".to_string(), version: String::new(), stylesheet_cache_key: String::new(), icon_path: String::new(), entry: "official:local-clock".to_string(), script: String::new(), role: crate::contracts::ComponentRole::Tile, stylesheet: String::new(), theme_appearance: None, theme_fonts: Vec::new(), required_capabilities: Vec::new(), creatable: true, removable: true, island: false, persistence_version: 1, max_tiles: 0, tile_types: Vec::new(), repository: String::new(), description: String::new(), author: String::new(), updated_at: String::new() }; // 缺少宿主时间能力的无效官方清单。

    assert_eq!(validate_manifest(&manifest).expect_err("空能力集合应被拒绝").code, "invalid-component-manifest");
}

/// 验证缺失新字段的清单解析为不可创建、不可移除，显式声明按清单取值。
#[test]
fn declared_creation_and_removal_default_to_false()
{
    let absent = serde_json::from_str::<ComponentManifest>(r#"{"id":"official.local-clock","name":"本地时间","entry":"official:local-clock","requiredCapabilities":["read-host-time"],"persistenceVersion":1}"#).expect("缺失能力字段的清单应可解析");
    let declared = serde_json::from_str::<ComponentManifest>(r#"{"id":"official.collect-box","name":"收集箱","entry":"official:collect-box","requiredCapabilities":[],"creatable":true,"removable":false,"persistenceVersion":1}"#).expect("声明能力字段的清单应可解析");

    assert!(!absent.creatable && !absent.removable);
    assert!(declared.creatable && !declared.removable);
    assert_eq!(validate_manifest(&absent), Ok(()));
}

/// 验证注册表只发布成功注册清单声明的创建与移除能力。
#[test]
fn registered_manifests_publish_creation_and_removal_declarations()
{
    let runtime = ComponentRuntimeState::new(&std::env::temp_dir().join(format!("desktop-tools-no-plugins-{}", std::process::id()))); // 当前构建注册表。
    let declaration = |component_id: &str| runtime.capability_declarations().iter().find(|declaration| declaration.component_id == component_id).cloned(); // 当前构建的单项能力声明。

    assert_eq!(declaration("official.collect-box"), Some(ComponentCapabilityDeclaration { component_id: "official.collect-box".to_string(), creatable: true, removable: true, max_tiles: 0, tile_types: Vec::new() }));
    assert_eq!(declaration("official.weather"), Some(ComponentCapabilityDeclaration { component_id: "official.weather".to_string(), creatable: true, removable: true, max_tiles: 0, tile_types: Vec::new() }));
    assert_eq!(declaration("official.local-clock"), Some(ComponentCapabilityDeclaration { component_id: "official.local-clock".to_string(), creatable: true, removable: true, max_tiles: 1, tile_types: Vec::new() }));
    assert_eq!(declaration("official.music-control"), Some(ComponentCapabilityDeclaration { component_id: "official.music-control".to_string(), creatable: true, removable: true, max_tiles: 1, tile_types: Vec::new() }));
    assert_eq!(runtime.capability_declarations().len(), runtime.snapshot(&[]).unwrap().manifests.len());
}

/// 验证未知实例形成失败状态且不影响有效官方实例。
#[test]
fn failed_instance_is_isolated_from_ready_instances()
{
    let runtime = ComponentRuntimeState::new(&std::env::temp_dir().join(format!("desktop-tools-no-plugins-{}", std::process::id()))); // 已注册本地时间清单的组件运行时。
    let instance = |instance_id: &str, component_id: &str| ComponentInstanceSnapshot { instance_id: instance_id.to_string(), component_id: component_id.to_string(), monitor_id: "DISPLAY1".to_string(), projection_monitor_id: None, projection_bounds: None, bounds: WorkspaceRect { left: 20.0, top: 20.0, width: 220.0, height: 116.0 }, state_version: 1, state: json!({}) }; // 当前测试复用的组件实例构造器。

    let snapshot = runtime.snapshot(&[instance("clock", "official.local-clock"), instance("missing", "official.missing")]).expect("实例集合应可隔离注册");

    assert_eq!(snapshot.instances[0].status, ComponentLoadStatus::Ready);
    assert_eq!(snapshot.instances[1].status, ComponentLoadStatus::Failed);
    assert_eq!(snapshot.instances[0].authorized_capabilities, [ComponentCapability::ReadHostTime]);
}

/// 安装或删除文件夹后重扫清单。已有实例还在，坏清单只进 failures。
#[test]
fn reload_plugins_rescans_without_dropping_instances()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-plugin-reload-{}", std::process::id())); // 本测试独占目录。
    std::fs::create_dir_all(directory.join("时钟")).unwrap();
    std::fs::write(directory.join("时钟/main.js"), "var ok = 1;").unwrap();
    std::fs::write(directory.join("时钟/manifest.ini"), "[plugin]\nid = plugin.clock\nname = 时钟\nversion = 1.0.0\nentry = main.js\n").unwrap();
    let runtime = ComponentRuntimeState::new(&directory);
    let clock = runtime.default_instances().into_iter().find(|instance| instance.component_id == "official.local-clock").unwrap(); // 重扫前后都要留着的官方实例。
    assert!(runtime.snapshot(std::slice::from_ref(&clock)).unwrap().instances.iter().any(|instance| instance.instance_id == clock.instance_id));
    std::fs::create_dir_all(directory.join("坏清单")).unwrap();
    std::fs::write(directory.join("坏清单/manifest.ini"), "not-ini").unwrap();
    runtime.reload_plugins();
    assert!(runtime.catalog().manifests.contains_key("plugin.clock"));
    assert!(runtime.catalog().manifests.contains_key("official.local-clock"));
    assert!(runtime.catalog().failures.iter().any(|failure| failure.component_id == "坏清单"));
    let after = runtime.snapshot(std::slice::from_ref(&clock)).unwrap();
    assert!(after.instances.iter().any(|instance| instance.instance_id == clock.instance_id && instance.status == ComponentLoadStatus::Ready));
    std::fs::remove_dir_all(directory.join("时钟")).unwrap();
    runtime.reload_plugins();
    assert!(!runtime.catalog().manifests.contains_key("plugin.clock"));
    assert!(runtime.catalog().manifests.contains_key("official.local-clock"));
    std::fs::remove_dir_all(&directory).unwrap();
}

/// maxTiles 缺省或非法都不限；达到上限时拒绝再创建。
#[test]
fn plugin_max_tiles_limits_creation_and_ignores_invalid_values()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-plugin-max-tiles-{}", std::process::id())); // 本测试独占目录。
    let write = |folder: &str, id: &str, max_tiles: &str| {
        let path = directory.join(folder); // 一个待注册的插件文件夹。
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("main.js"), "var ok = 1;").unwrap();
        std::fs::write(path.join("manifest.ini"), format!("[plugin]\nid = {id}\nname = {folder}\nversion = 1.0.0\nentry = main.js\nmaxTiles = {max_tiles}\n")).unwrap();
    };
    write("限三", "plugin.three", "3");
    write("负数", "plugin.neg", "-1");
    write("坏值", "plugin.bad", "abc");
    let runtime = ComponentRuntimeState::new(&directory);
    assert_eq!(runtime.catalog().manifests["plugin.three"].max_tiles, 3);
    assert_eq!(runtime.catalog().manifests["plugin.neg"].max_tiles, 0);
    assert_eq!(runtime.catalog().manifests["plugin.bad"].max_tiles, 0);
    assert!(runtime.catalog().failures.iter().all(|failure| failure.component_id != "plugin.neg" && failure.component_id != "plugin.bad"));
    assert_eq!(super::plugin_tile_limit_message(3), "已达到该插件的格子上限（3 个）"); // 拒绝原因对所有类型一致。
    std::fs::remove_dir_all(directory).unwrap();
}

/// creatable 缺省为假，写 1 或 true 才可创建；removable 缺省为真。非法值不拒绝注册。
#[test]
fn plugin_creation_flags_follow_the_ini_defaults()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-plugin-flags-{}", std::process::id())); // 本测试独占目录。
    let write = |folder: &str, id: &str, extra: &str| {
        let path = directory.join(folder); // 一个待注册的插件文件夹。
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("main.js"), "var ok = 1;").unwrap();
        std::fs::write(path.join("manifest.ini"), format!("[plugin]\nid = {id}\nname = {folder}\nversion = 1.0.0\nentry = main.js\n{extra}")).unwrap();
    };
    write("缺省", "plugin.plain", "");
    write("可加", "plugin.add", "creatable = 1\nremovable = 0\n");
    write("真值", "plugin.yes", "creatable = true\n");
    write("坏旗", "plugin.junk", "creatable = yes\nremovable =\n");
    let runtime = ComponentRuntimeState::new(&directory);
    let manifest = |id: &str| runtime.catalog().manifests.get(id).unwrap().clone();
    assert!(!manifest("plugin.plain").creatable && manifest("plugin.plain").removable);
    assert!(manifest("plugin.add").creatable && !manifest("plugin.add").removable);
    assert!(manifest("plugin.yes").creatable && manifest("plugin.yes").removable);
    assert!(!manifest("plugin.junk").creatable && manifest("plugin.junk").removable);
    assert!(runtime.catalog().failures.iter().all(|failure| failure.component_id != "plugin.junk"));
    std::fs::remove_dir_all(directory).unwrap();
}

/// 入口脚本可以先不存在。非法仓库地址丢掉，合法的留下。
#[test]
fn missing_entry_script_still_registers_and_repository_is_filtered()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-plugin-repository-{}", std::process::id())); // 本测试独占目录。
    let path = directory.join("缺脚本"); // 没有 main.js 的插件。
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("manifest.ini"), "[plugin]\nid = plugin.missing-script\nname = 缺脚本\nversion = 1.0.0\nentry = main.js\nrepository = ftp://example.com/plugin\n").unwrap();
    let linked = directory.join("有仓库"); // 带合法仓库地址。
    std::fs::create_dir_all(&linked).unwrap();
    std::fs::write(linked.join("main.js"), "var ok = 1;").unwrap();
    std::fs::write(linked.join("manifest.ini"), "[plugin]\nid = plugin.repo\nname = 有仓库\nversion = 1.0.0\nentry = main.js\nrepository = https://example.com/plugin\n").unwrap();
    let runtime = ComponentRuntimeState::new(&directory);
    assert!(runtime.catalog().manifests.get("plugin.missing-script").expect("缺入口脚本仍应进入清单").repository.is_empty());
    assert_eq!(runtime.catalog().manifests["plugin.repo"].repository, "https://example.com/plugin");
    assert!(super::declared_plugin_repository("").is_err());
    assert_eq!(super::declared_plugin_repository("https://example.com/plugin").unwrap(), "https://example.com/plugin");
    std::fs::remove_dir_all(directory).unwrap();
}

/// 简介缺省为空。ini 不跨行，\n 还原成换行。
#[test]
fn plugin_description_keeps_escaped_newlines()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-plugin-description-{}", std::process::id())); // 本测试独占目录。
    let plain = directory.join("无简介");
    let wrapped = directory.join("有简介");
    std::fs::create_dir_all(&plain).unwrap();
    std::fs::create_dir_all(&wrapped).unwrap();
    std::fs::write(plain.join("main.js"), "var ok = 1;").unwrap();
    std::fs::write(wrapped.join("main.js"), "var ok = 1;").unwrap();
    std::fs::write(plain.join("manifest.ini"), "[plugin]\nid = plugin.plain\nname = 无简介\nversion = 1.0.0\nentry = main.js\n").unwrap();
    std::fs::write(wrapped.join("manifest.ini"), "[plugin]\nid = plugin.about\nname = 有简介\nversion = 1.0.0\nentry = main.js\ndescription = 第一行\\n第二行\nauthor = 张三\n").unwrap();
    let runtime = ComponentRuntimeState::new(&directory);
    assert!(runtime.catalog().manifests["plugin.plain"].description.is_empty());
    assert!(runtime.catalog().manifests["plugin.plain"].author.is_empty());
    assert_eq!(runtime.catalog().manifests["plugin.about"].description, "第一行\n第二行");
    assert_eq!(runtime.catalog().manifests["plugin.about"].author, "张三");
    std::fs::remove_dir_all(directory).unwrap();
}

/// ini 以逗号分隔声明能力，未知值与重复值只让该插件进入 failures。
#[test]
fn plugin_capabilities_are_parsed_from_the_ini()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-plugin-capabilities-{}", std::process::id())); // 本测试独占目录。
    let write = |folder: &str, id: &str, capabilities: &str| {
        let path = directory.join(folder); // 一个待注册的插件文件夹。
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("main.js"), "var ok = 1;").unwrap();
        std::fs::write(path.join("manifest.ini"), format!("[plugin]\nid = {id}\nname = {folder}\nversion = 1.0.0\nentry = main.js\n{capabilities}")).unwrap();
    };
    write("探活", "plugin.probe", "required_capabilities = probe-service-status\n");
    write("空白能力", "plugin.spaced", "required_capabilities =  read-current-media , \n");
    write("未知能力", "plugin.unknown", "required_capabilities = probe-service-status, readRegistry\n");
    write("重复能力", "plugin.repeat", "required_capabilities = probe-service-status,probe-service-status\n");
    let runtime = ComponentRuntimeState::new(&directory);
    let manifests = runtime.catalog().manifests.clone(); // 解析后的插件清单。
    assert_eq!(manifests["plugin.probe"].required_capabilities, [ComponentCapability::ProbeServiceStatus]);
    assert_eq!(manifests["plugin.spaced"].required_capabilities, [ComponentCapability::ReadCurrentMedia]);
    let failures = runtime.catalog().failures.clone(); // 非法声明形成的隔离失败。
    assert!(failures.iter().any(|failure| failure.component_id == "未知能力" && failure.message.contains("readRegistry")));
    assert!(failures.iter().any(|failure| failure.component_id == "重复能力"));
    assert!(!manifests.contains_key("plugin.unknown") && !manifests.contains_key("plugin.repeat"));
    std::fs::remove_dir_all(directory).unwrap();
}

/// 能力通道按实例校验：声明探活能力的插件成功，未声明的插件实例被拒绝。
#[test]
fn probe_service_status_is_authorized_per_instance()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-plugin-probe-gate-{}", std::process::id())); // 本测试独占目录。
    for (folder, id, capabilities) in [("探活", "plugin.probe", "probe-service-status"), ("时间", "plugin.clock", "read-host-time"), ("无能力", "plugin.plain", "")]
    {
        let path = directory.join(folder); // 一个待注册的插件文件夹。
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("main.js"), "var ok = 1;").unwrap();
        std::fs::write(path.join("manifest.ini"), format!("[plugin]\nid = {id}\nname = {folder}\nversion = 1.0.0\nentry = main.js\nrequired_capabilities = {capabilities}\n")).unwrap();
    }
    let runtime = ComponentRuntimeState::new(&directory); // 三个插件与官方清单共享的注册表。
    let instance = |instance_id: &str, component_id: &str| ComponentInstanceSnapshot { instance_id: instance_id.to_string(), component_id: component_id.to_string(), monitor_id: "DISPLAY1".to_string(), projection_monitor_id: None, projection_bounds: None, bounds: WorkspaceRect { left: 20.0, top: 20.0, width: 220.0, height: 116.0 }, state_version: 1, state: json!({}) }; // 当前测试复用的插件实例构造器。
    let instances = [instance("probe", "plugin.probe"), instance("clock", "plugin.clock"), instance("plain", "plugin.plain")]; // 声明者与未声明者。
    for denied in ["clock", "plain"]
    {
        assert_eq!(runtime.invoke_capability(&instances, denied, ComponentCapability::ProbeServiceStatus).unwrap_err().code, "component-capability-denied");
    }
    assert_eq!(runtime.invoke_capability(&instances, "probe", ComponentCapability::ReadHostTime).unwrap_err().code, "component-capability-denied"); // 反向也不越权。
    let result = runtime.invoke_capability(&instances, "probe", ComponentCapability::ProbeServiceStatus).expect("声明探活能力的插件应被授权");
    assert_eq!(result.capability, ComponentCapability::ProbeServiceStatus);
    assert!(["ok", "warn", "off", "unknown"].contains(&result.payload["level"].as_str().unwrap()));
    assert!(result.payload["checkedAt"].as_i64().unwrap() > 0);
    std::fs::remove_dir_all(directory).unwrap();
}

/// 插件可声明多个已知能力；未知与重复声明仍整份拒绝。
#[test]
fn plugin_capability_sets_accept_multiple_known_entries()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-plugin-loopback-gate-{}", std::process::id())); // 本测试独占目录。
    let write = |folder: &str, id: &str, capabilities: &str| {
        let path = directory.join(folder); // 一个待注册的插件文件夹。
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("main.js"), "var ok = 1;").unwrap();
        let manifest = format!(
            r#"[plugin]
id = {id}
name = {folder}
version = 1.0.0
entry = main.js
required_capabilities = {capabilities}
"#
        );
        std::fs::write(path.join("manifest.ini"), manifest).unwrap();
    };
    write("通道", "plugin.loopback", "loopback-channel");
    write("探活", "plugin.probe", "probe-service-status");
    write("组合", "plugin.both", "loopback-channel, probe-service-status");
    write("未知", "plugin.unknown", "loopback-channel, readRegistry");
    write("重复", "plugin.duplicate", "loopback-channel, loopback-channel");
    let runtime = ComponentRuntimeState::new(&directory);
    let manifests = runtime.catalog().manifests.clone(); // 解析后的插件清单。
    assert_eq!(manifests["plugin.loopback"].required_capabilities, [ComponentCapability::LoopbackChannel]);
    assert_eq!(manifests["plugin.probe"].required_capabilities, [ComponentCapability::ProbeServiceStatus], "两种能力并存");
    assert_eq!(manifests["plugin.both"].required_capabilities, [ComponentCapability::LoopbackChannel, ComponentCapability::ProbeServiceStatus], "插件可声明能力集合");
    assert!(!manifests.contains_key("plugin.unknown"), "未知能力整份拒绝");
    assert!(!manifests.contains_key("plugin.duplicate"), "重复能力整份拒绝");
    let instance = |instance_id: &str, component_id: &str| ComponentInstanceSnapshot { instance_id: instance_id.to_string(), component_id: component_id.to_string(), monitor_id: "DISPLAY1".to_string(), projection_monitor_id: None, projection_bounds: None, bounds: WorkspaceRect { left: 20.0, top: 20.0, width: 220.0, height: 116.0 }, state_version: 1, state: json!({}) }; // 当前测试复用的插件实例构造器。
    let instances = [instance("channel", "plugin.loopback"), instance("probe", "plugin.probe"), instance("both", "plugin.both")]; // 单能力与多能力实例。
    assert_eq!(runtime.invoke_capability(&instances, "channel", ComponentCapability::ProbeServiceStatus).unwrap_err().code, "component-capability-denied");
    assert_eq!(runtime.invoke_capability(&instances, "probe", ComponentCapability::LoopbackChannel).unwrap_err().code, "component-capability-denied");
    assert!(runtime.authorize_capability_on(&instances, "channel", ComponentCapability::LoopbackChannel).is_ok());
    assert!(runtime.authorize_capability_on(&instances, "both", ComponentCapability::ProbeServiceStatus).is_ok(), "多能力实例按声明逐项授权");
    assert!(runtime.authorize_capability_on(&instances, "both", ComponentCapability::PluginCredential).is_err(), "未声明的能力仍被拒绝");
    std::fs::remove_dir_all(directory).unwrap();
}

/// [tiles.size] 解析类型级默认与最小尺寸；未知类型、非法值与重复行只忽略该行。
#[test]
fn plugin_tile_sizes_parse_and_invalid_entries_fall_back()
{
    let text = r#"[plugin]
id = plugin.sized
name = 尺寸
version = 1.0.0
entry = main.js
creatable = 1

[tiles]
status = 状态
logs = 日志

[tiles.size]
status = 168x170, 168x114
logs = 0x10
unknown = 100x100
status = 1x1
"#;
    let mut tile_types = super::parse_plugin_tiles(text).unwrap();
    super::apply_plugin_tile_sizes(&mut tile_types, text);
    assert_eq!(tile_types[0].default_size, Some(crate::contracts::TileSize { width: 168, height: 170 }));
    assert_eq!(tile_types[0].minimum_size, Some(crate::contracts::TileSize { width: 168, height: 114 }));
    assert_eq!(tile_types[1].default_size, None, "非法尺寸退回公共默认值");
    assert_eq!(super::tile_default_size(&tile_types, &json!({ "tileType": "status" })), Some(crate::contracts::TileSize { width: 168, height: 170 }));
    assert_eq!(super::tile_minimum_size(&tile_types, &json!({ "tileType": "status" })), Some(crate::contracts::TileSize { width: 168, height: 114 }));
    assert_eq!(super::tile_default_size(&tile_types, &json!({})), Some(crate::contracts::TileSize { width: 168, height: 170 }), "缺类型时落到第一节");
    assert_eq!(super::tile_minimum_size(&tile_types, &json!({ "tileType": "logs" })), None);
    assert_eq!(super::tile_default_size(&[], &json!({})), None);
    assert_eq!(super::parse_tile_size_declaration("320x180"), Some((crate::contracts::TileSize { width: 320, height: 180 }, None)));
    assert_eq!(super::parse_tile_size_declaration(" 320 X 180 , 200x120 "), Some((crate::contracts::TileSize { width: 320, height: 180 }, Some(crate::contracts::TileSize { width: 200, height: 120 }))));
    assert!(super::parse_tile_size_declaration("320x180, 200x120, 1x1").is_none());
    assert!(super::parse_tile_size_declaration("320x").is_none());
    // 手势期查下限走清单：没有清单（未知组件身份）时不给下限，由调用方沿用公共底线。
    assert_eq!(super::minimum_of(None, &json!({})), None);
    assert_eq!(super::minimum_of(None, &json!({ "tileType": "status" })), None);
}

/// Debug 构建仍保留桌面 Debug 测试格子；浮岛不再注入测试卡。
#[test]
fn debug_island_card_is_not_injected()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-debug-island-{}", std::process::id())); // 不读取仓库插件目录。
    std::fs::create_dir_all(&directory).unwrap();
    let runtime = ComponentRuntimeState::new(&directory);
    assert!(runtime.island_instances(&[]).is_empty());
    assert!(runtime.island_instances(&["official.music-control".to_string()]).iter().all(|instance| instance.component_id != "official.debug-island"));
    std::fs::remove_dir_all(directory).unwrap();
}

/// 新通用能力的线上名字固定为 kebab-case，前端 bridge 与清单 ini 共用同一拼写。
#[test]
fn generic_capability_wire_names_are_kebab_case()
{
    for (capability, name) in [(ComponentCapability::PluginCredential, "plugin-credential"), (ComponentCapability::PublishIslandMessage, "publish-island-message"), (ComponentCapability::OpenUri, "open-uri"), (ComponentCapability::PluginCredentialExchange, "plugin-credential-exchange")]
    {
        assert_eq!(serde_json::to_value(capability).unwrap(), json!(name));
        assert_eq!(serde_json::from_value::<ComponentCapability>(json!(name)).unwrap(), capability);
    }
}

/// 岛可见实例只看「开关打开 + 卡片在顺序里 + 插件未停用」；停用与移除后立即消失。
#[test]
fn visible_island_instances_follow_switch_order_and_disabled_plugins()
{
    let mut island_plugin: ComponentManifest = serde_json::from_str(super::MUSIC_MANIFEST).unwrap();
    island_plugin.id = "plugin.island".to_string();
    island_plugin.name = "岛插件".to_string();
    island_plugin.entry = super::PLUGIN_SLOT_ENTRY.to_string();
    island_plugin.island = true;
    island_plugin.required_capabilities = vec![ComponentCapability::PublishIslandMessage];
    let source = serde_json::to_string(&island_plugin).unwrap();
    let directory = std::env::temp_dir().join(format!("desktop-tools-island-visible-{}", std::process::id())); // 不读仓库插件目录。
    let runtime = ComponentRuntimeState::from_manifest_sources(&[("official.music-control".to_string(), super::MUSIC_MANIFEST.to_string()), ("plugin.island".to_string(), source)], Vec::new(), Vec::new(), &directory);
    let ids = |preferences: &crate::contracts::settings::ApplicationPreferences| runtime.visible_island_instances(preferences).into_iter().map(|instance| instance.instance_id).collect::<Vec<_>>();
    let mut preferences = crate::contracts::settings::ApplicationPreferences::default();
    preferences.island_enabled = false;
    preferences.island_card_order = vec!["official.music-control".to_string()];
    assert!(ids(&preferences).is_empty(), "岛关闭时没有可见实例");
    preferences.island_enabled = true;
    assert_eq!(ids(&preferences), ["island.official.music-control"]);
    preferences.island_card_order = vec!["official.music-control".to_string(), "plugin.island".to_string(), "unknown.card".to_string(), "official.music-control".to_string()];
    assert_eq!(ids(&preferences), ["island.official.music-control", "island.plugin.island"], "未知卡片忽略、重复去重");
    preferences.disabled_plugins = vec!["PLUGIN.ISLAND".to_string()];
    assert_eq!(ids(&preferences), ["island.official.music-control"], "停用插件立即消失（大小写不敏感）");
    preferences.disabled_plugins.clear();
    preferences.island_card_order.clear();
    assert!(ids(&preferences).is_empty(), "移除卡片后不再保留实例");
}

/// 卡片从顺序里移除后，下一次可见性裁剪立即释放该岛实例的 loopback 通道。
#[test]
fn removing_a_card_releases_its_loopback_channels()
{
    let mut island_plugin: ComponentManifest = serde_json::from_str(super::MUSIC_MANIFEST).unwrap();
    island_plugin.id = "plugin.island".to_string();
    island_plugin.name = "岛插件".to_string();
    island_plugin.entry = super::PLUGIN_SLOT_ENTRY.to_string();
    island_plugin.island = true;
    island_plugin.required_capabilities = vec![ComponentCapability::LoopbackChannel];
    let source = serde_json::to_string(&island_plugin).unwrap();
    let directory = std::env::temp_dir().join(format!("desktop-tools-island-card-revoke-{}", std::process::id())); // 不读仓库插件目录。
    let runtime = ComponentRuntimeState::from_manifest_sources(&[("plugin.island".to_string(), source)], Vec::new(), Vec::new(), &directory);
    let mut preferences = crate::contracts::settings::ApplicationPreferences::default();
    preferences.island_enabled = true;
    preferences.island_card_order = vec!["plugin.island".to_string()];
    let request = crate::contracts::RegisterLoopbackChannel { instance_id: "island.plugin.island".to_string(), channel_id: "status".to_string(), mode: crate::contracts::LoopbackChannelMode::Request, port: None, base_url: Some("http://127.0.0.1:8766".to_string()), credential_ref: None, header_name: None, credential_prefix: None };
    runtime.loopback().register(request, "plugin.island").expect("可见岛实例可注册通道");
    let retained = runtime.visible_island_instances(&preferences).into_iter().map(|instance| instance.instance_id).collect::<std::collections::HashSet<_>>();
    runtime.loopback().prune(&retained);
    assert_eq!(runtime.loopback().channel_count("island.plugin.island"), 1, "卡片仍在时不得释放通道");
    preferences.island_card_order.clear(); // 用户移除卡片。
    let retained = runtime.visible_island_instances(&preferences).into_iter().map(|instance| instance.instance_id).collect::<std::collections::HashSet<_>>();
    runtime.loopback().prune(&retained);
    assert_eq!(runtime.loopback().channel_count("island.plugin.island"), 0, "移除卡片后立即释放通道");
}

/// 插件图标只接受插件目录内的单个 SVG 文件；路径穿越、非 SVG、缺失与超大只让图标失效，不影响插件加载。
#[test]
fn plugin_icon_requires_single_existing_small_svg()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-plugin-icon-{}", std::process::id())); // 本测试独占插件目录。
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(&directory).unwrap();
    let base = "[plugin]\nid=plugin.icon-test\nname=图标插件\nversion=1.0.0\nentry=main.js\n"; // 合法必填字段。
    let manifest = |extra: &str| super::plugin_manifest_from_ini("图标插件", &directory, &format!("{base}{extra}")).expect("图标失败不影响插件加载");
    std::fs::write(directory.join("icon.svg"), r#"<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg"/>"#).unwrap();
    assert_eq!(manifest("icon=icon.svg\n").icon_path, "图标插件/icon.svg", "合法图标下发相对插件根的路径");
    std::fs::write(directory.join("space.svg"), "\u{feff}\n<svg viewBox=\"0 0 24 24\"></svg>").unwrap();
    assert_eq!(manifest("icon=space.svg\n").icon_path, "图标插件/space.svg", "允许 BOM 与空白前缀");
    std::fs::write(directory.join("bad.svg"), "not an svg").unwrap();
    std::fs::write(directory.join("big.svg"), format!("<svg>{}</svg>", "x".repeat(64 * 1024))).unwrap();
    for bad in ["icon=../icon.svg\n", "icon=sub/icon.svg\n", "icon=icon.png\n", "icon=ICON.SVG\n", "icon=missing.svg\n", "icon=bad.svg\n", "icon=big.svg\n"]
    {
        assert_eq!(manifest(bad).icon_path, "", "{bad:?} 只让图标失效");
    }
    assert!(manifest("").icon_path.is_empty(), "未声明图标时为空");
    std::fs::remove_dir_all(&directory).unwrap();
}

/// 清单没写 entry 时用 `[entries]` 的 settings 作页面加载脚本；entry 优先；两者都没有只让该插件失败。
#[test]
fn entries_settings_supplies_page_script_without_entry()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-plugin-entries-{}", std::process::id())); // 本测试独占目录。
    let write = |folder: &str, id: &str, body: &str| {
        let path = directory.join(folder); // 一个待注册的插件文件夹。
        std::fs::create_dir_all(&path).unwrap();
        std::fs::write(path.join("index.js"), "var ok = 1;").unwrap();
        std::fs::write(path.join("main.js"), "var ok = 1;").unwrap();
        std::fs::write(path.join("manifest.ini"), format!("[plugin]\nid = {id}\nname = {folder}\nversion = 1.0.0\n{body}")).unwrap();
    };
    write("有设置入口", "plugin.entries", "\n[entries]\ntile = tiles/main.js\nsettings = index.js\n");
    // 迁移期并存：entry 优先，[entries] 里的畸形行不影响页面路径注册（与旧版本行为一致）。
    write("两者并存", "plugin.both", "entry = main.js\n\n[entries]\ntile = tiles/main.js\nsettings = index.js\n这一行没有等号\n");
    // entry 写了但为空：按未声明处理，回退 settings。
    write("空入口", "plugin.empty", "entry =\n\n[entries]\nsettings = index.js\n");
    write("无设置入口", "plugin.noentry", "\n[entries]\ntile = tiles/main.js\n");
    let runtime = ComponentRuntimeState::new(&directory);
    let manifests = runtime.catalog().manifests.clone();
    // 页面路径只加载一个 DOM 脚本：[entries] 的 settings 与原生渲染树入口分开。
    assert_eq!(manifests["plugin.entries"].script, "有设置入口/index.js");
    assert_eq!(manifests["plugin.both"].script, "两者并存/main.js", "写了 entry 时 entry 优先");
    assert_eq!(manifests["plugin.empty"].script, "空入口/index.js", "空 entry 按未声明处理");
    let failures = runtime.catalog().failures.clone();
    assert!(failures.iter().any(|failure| failure.component_id == "无设置入口" && failure.message.contains("[entries]")), "缺入口的插件应进 failures：{failures:?}");
    assert!(!manifests.contains_key("plugin.noentry"));
    std::fs::remove_dir_all(directory).unwrap();
}

/// 主题装饰参数：键在扁平 ui 段，颜色/枚举/区间非法让读取失败；未知键不参与装饰。
#[test]
fn theme_decoration_is_validated()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-theme-decoration-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default()));
    std::fs::create_dir_all(&directory).unwrap();
    let write = |ui: &str| std::fs::write(directory.join("theme.json"), format!("{{ \"appearance\": {{}}, \"ui\": {ui} }}")).unwrap();
    write(r#"{ "decoration.bevel.style": "bevel", "decoration.bevel.size": 8, "decoration.typography.titleWeight": 650, "decoration.texture.kind": "scanlines", "decoration.texture.opacity": 40 }"#);
    let tokens = super::read_theme_tokens(&directory).expect("合法装饰应可读");
    let decoration = tokens.decoration.expect("应解析出装饰参数");
    assert_eq!(decoration.bevel.as_ref().and_then(|bevel| bevel.size), Some(8));
    assert_eq!(decoration.typography.as_ref().and_then(|typography| typography.title_weight), Some(650));
    write(r#"{ "decoration.bevel.size": 25 }"#);
    assert!(super::read_theme_tokens(&directory).is_err(), "切角越界应失败");
    write(r#"{ "decoration.shadow.blur": 40 }"#);
    assert!(super::read_theme_tokens(&directory).is_err(), "阴影模糊越界应失败");
    write(r#"{ "decoration.texture.kind": "dots" }"#);
    let error = super::read_theme_tokens(&directory).expect_err("未知纹理应失败");
    assert!(error.contains("texture.kind"), "原因应点名字段：{error}");
    write(r#"{ "decoration.surface.fill": "rgb(1 2 3)" }"#);
    assert!(super::read_theme_tokens(&directory).is_err(), "非法颜色应失败");
    write(r#"{ "decoration.unknown": 1 }"#);
    assert!(super::read_theme_tokens(&directory).expect("未知标量键应忽略").decoration.is_none(), "未知键不进入装饰结构");
    std::fs::remove_dir_all(&directory).unwrap();
}

/// 界面调色板：非法颜色或未知键让整份主题注册失败。
#[test]
fn theme_ui_tokens_are_validated()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-theme-ui-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default()));
    let folder = directory.join("theme");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("main.js"), "").unwrap();
    std::fs::write(folder.join("theme.css"), ":root {}").unwrap();
    std::fs::write(folder.join("manifest.ini"), "[plugin]\nid=plugin.ui-theme\nname=theme\nversion=1.0.0\nentry=main.js\nrole=theme\nstylesheet=theme.css\n").unwrap();
    let write = |tokens: &str| std::fs::write(folder.join("theme.json"), format!("{{ \"appearance\": {{}}, {tokens} }}")).unwrap();
    write("\"uiTokens\": { \"light\": { \"background\": \"#f7f5ef\", \"actionHover\": \"#2f5f70ff\" } }");
    let runtime = ComponentRuntimeState::new(&directory);
    assert!(runtime.catalog().failures.is_empty(), "合法界面令牌应注册：{:?}", runtime.catalog().failures);
    write("\"uiTokens\": { \"light\": { \"background\": \"rgb(1 2 3)\" } }");
    let runtime = ComponentRuntimeState::new(&directory);
    assert!(runtime.catalog().failures.iter().any(|failure| failure.message.contains("界面令牌")), "非法颜色应失败：{:?}", runtime.catalog().failures);
    write("\"uiTokens\": { \"light\": { \"glow\": \"#112233\" } }");
    let runtime = ComponentRuntimeState::new(&directory);
    assert!(!runtime.catalog().failures.is_empty(), "未知键应失败");
    std::fs::remove_dir_all(&directory).unwrap();
}

/// 主题围栏/菜单令牌：从扁平 ui 的浅/深对象读取，非法颜色失败；未知键忽略。
#[test]
fn theme_fence_tokens_are_validated()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-theme-fence-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default())); // 本测试独占目录。
    std::fs::create_dir_all(&directory).unwrap();
    let write = |ui: &str| std::fs::write(directory.join("theme.json"), format!("{{ \"appearance\": {{}}, \"ui\": {ui} }}")).unwrap();
    write(r##"{ "fence.color.border": { "light": "#11223344" }, "fence.itemTextShadow": { "light": "none" }, "fence.color.surface": { "dark": "#05070d94" }, "menu.color.hover": { "dark": "#00f0ff24" } }"##);
    let tokens = super::read_theme_tokens(&directory).expect("合法令牌应可读");
    assert_eq!(tokens.fence.light.expect("应有浅色").border.as_deref(), Some("#11223344"));
    assert_eq!(tokens.fence.dark.expect("应有深色").surface.as_deref(), Some("#05070d94"));
    assert_eq!(tokens.menu.dark.expect("应有深色菜单").hover.as_deref(), Some("#00f0ff24"));
    write(r#"{ "fence.color.border": { "light": "rgb(1 2 3)" } }"#);
    let error = super::read_theme_tokens(&directory).expect_err("非法颜色应失败");
    assert!(error.contains("围栏令牌"), "原因应点名令牌：{error}");
    write(r##"{ "fence.glow": "#112233" }"##);
    assert!(super::read_theme_tokens(&directory).is_ok(), "未知键忽略");
    write(r#"{ "menu.color.hover": { "dark": "rgb(1 2 3)" } }"#);
    assert!(super::read_theme_tokens(&directory).is_err(), "菜单令牌非法颜色应失败");
    std::fs::remove_dir_all(directory).unwrap();
}

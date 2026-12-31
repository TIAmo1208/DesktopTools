use super::validate_creatable_plugin;
use crate::contracts::ComponentManifest;

/// 造一份只用于门禁判断的插件清单。
fn manifest(id: &str, entry: &str, creatable: bool) -> ComponentManifest { ComponentManifest { theme_ui_tokens: None, theme_ui: None, theme_notification: None, theme_boot: None, id: id.to_string(), name: id.to_string(), version: String::new(), stylesheet_cache_key: String::new(), icon_path: String::new(), entry: entry.to_string(), script: String::new(), role: crate::contracts::ComponentRole::Tile, stylesheet: String::new(), theme_appearance: None, theme_fonts: Vec::new(), required_capabilities: Vec::new(), creatable, removable: false, island: false, persistence_version: 1, max_tiles: 0, tile_types: Vec::new(), repository: String::new(), description: String::new(), author: String::new(), updated_at: String::new() } }

/// 非插件标识、缺失清单和未声明可创建都不能进入创建事务。
#[test]
fn create_plugin_component_rejects_ineligible_plugins()
{
    let manifests = [manifest("plugin.clock", "plugin:slot", false), manifest("official.weather", "official:weather", true)]; // 一个不可创建的插件和一份官方清单。
    assert_eq!(validate_creatable_plugin(&manifests, "official.weather").unwrap_err(), "插件标识无效");
    assert_eq!(validate_creatable_plugin(&manifests, "plugin.").unwrap_err(), "插件标识无效");
    assert_eq!(validate_creatable_plugin(&manifests, "plugin.missing").unwrap_err(), "插件清单不存在");
    assert_eq!(validate_creatable_plugin(&manifests, "plugin.clock").unwrap_err(), "该插件不支持创建");
    assert!(validate_creatable_plugin(&[manifest("plugin.clock", "plugin:slot", true)], "plugin.clock").is_ok());
}

/// 选中默认目录时偏好为空串，其他目录保留绝对路径。
/// 类型必须来自清单，未给时回落到第一节；没有声明类型的插件不写 state。
#[test]
fn resolve_tile_type_follows_the_manifest()
{
    let mut multi = manifest("plugin.multi", "plugin:slot", true);
    multi.tile_types = vec![crate::contracts::ComponentTileType { key: "status".to_string(), name: "连通状态".to_string(), default_size: None, minimum_size: None }, crate::contracts::ComponentTileType { key: "messages".to_string(), name: "消息数".to_string(), default_size: None, minimum_size: None }];
    assert_eq!(super::resolve_tile_type(&multi, Some("messages")).unwrap(), Some("messages".to_string()));
    assert_eq!(super::resolve_tile_type(&multi, None).unwrap(), Some("status".to_string()), "未给类型时用第一节");
    assert_eq!(super::resolve_tile_type(&multi, Some("")).unwrap(), Some("status".to_string()), "空串按默认类型处理");
    assert!(super::resolve_tile_type(&multi, Some("tokens")).is_err(), "未声明的类型不创建");
    assert_eq!(super::resolve_tile_type(&manifest("plugin.clock", "plugin:slot", true), None).unwrap(), None, "隐式单类型不写 state");
}

/// 选中默认目录时偏好为空串，其他目录保留绝对路径。
#[test]
fn plugin_directory_preference_uses_empty_string_for_the_default()
{
    let config = std::env::temp_dir().join(format!("desktop-tools-plugin-pref-{}", std::process::id())); // 本测试独占配置目录。
    let default = std::env::current_exe().unwrap().parent().unwrap().join("plugin"); // 空偏好解析出的可执行文件同级 plugin。
    assert_eq!(super::plugin_directory_preference(&default.to_string_lossy(), &config), "");
    assert_eq!(super::plugin_directory_preference(r"D:\plugins", &config), r"D:\plugins");
}

/// 一个来源校验失败时，其余来源仍生成计划。
#[test]
fn one_bad_install_source_keeps_the_other_plan()
{
    let root = std::env::temp_dir().join(format!("desktop-tools-plugin-batch-{}", std::process::id())); // 本测试独占目录。
    let good = root.join("good");
    std::fs::create_dir_all(good.join("Clock")).unwrap();
    std::fs::write(good.join("Clock/main.js"), "var ok = 1;").unwrap();
    std::fs::write(good.join("Clock/manifest.ini"), "[plugin]\nid = plugin.clock\nname = Clock\nversion = 1.0.0\nentry = main.js\n").unwrap();
    let bad = root.join("bad");
    std::fs::create_dir_all(&bad).unwrap();
    let prepared = super::prepare_sources(vec![good.to_string_lossy().into_owned(), bad.to_string_lossy().into_owned()], &root.join("plugins"), crate::preferences::inspect_plugin_folder);
    assert_eq!(prepared.plans.len(), 1);
    assert_eq!(prepared.plans[0].name, "Clock");
    assert_eq!(prepared.errors.len(), 1);
    std::fs::remove_dir_all(root).unwrap();
}

/// 说明文档只认插件根目录的 README.md，不接受子目录、其他名称、空文件或超限文件。
#[test]
fn plugin_readme_uses_root_readme_md_only()
{
    let root = std::env::temp_dir().join(format!("desktop-tools-plugin-readme-{}", std::process::id()));
    let folder = root.join("Demo");
    std::fs::create_dir_all(folder.join("docs")).unwrap();
    std::fs::write(folder.join("main.js"), "export default {}").unwrap();
    std::fs::write(folder.join("manifest.ini"), "[plugin]\nid = plugin.demo\nname = Demo\nversion = 1.0.0\nentry = main.js\n").unwrap();
    std::fs::write(folder.join("README.md"), "\u{feff}# Demo\n\n说明正文").unwrap();
    assert_eq!(super::read_plugin_readme_at(&root, "plugin.demo").unwrap().as_deref(), Some("# Demo\n\n说明正文"));
    std::fs::remove_file(folder.join("README.md")).unwrap();
    std::fs::write(folder.join("docs/README.md"), "嵌套说明").unwrap();
    std::fs::write(folder.join("说明.md"), "旧名称不回退").unwrap();
    assert_eq!(super::read_plugin_readme_at(&root, "plugin.demo").unwrap(), None);
    std::fs::write(folder.join("README.md"), "   \n").unwrap();
    assert_eq!(super::read_plugin_readme_at(&root, "plugin.demo").unwrap(), None);
    std::fs::write(folder.join("README.md"), "x".repeat(super::PLUGIN_README_LIMIT as usize + 1)).unwrap();
    assert_eq!(super::read_plugin_readme_at(&root, "plugin.demo").unwrap_err(), "插件说明文档超过 512 KiB 上限");
    std::fs::remove_file(folder.join("README.md")).unwrap();
    std::fs::write(folder.join("readme.md"), "小写名称不匹配").unwrap();
    assert_eq!(super::read_plugin_readme_at(&root, "plugin.demo").unwrap(), None);
    assert_eq!(super::read_plugin_readme_at(&root, "plugin.missing").unwrap_err(), "插件清单不存在");
    std::fs::remove_dir_all(root).unwrap();
}

/// README 图片只读插件目录内受支持的栅格文件，返回 data URL 并拒绝越界、缺失与超限。
#[test]
fn plugin_readme_images_are_limited_to_plugin_raster_files()
{
    let root = std::env::temp_dir().join(format!("desktop-tools-plugin-readme-image-{}", std::process::id()));
    let folder = root.join("Demo");
    std::fs::create_dir_all(folder.join("assets")).unwrap();
    std::fs::write(folder.join("main.js"), "export default {}").unwrap();
    std::fs::write(folder.join("manifest.ini"), "[plugin]\nid = plugin.demo\nname = Demo\nversion = 1.0.0\nentry = main.js\n").unwrap();
    std::fs::write(folder.join("assets/pic.png"), [1_u8, 2, 3, 4]).unwrap();
    assert_eq!(super::read_plugin_readme_image_at(&root, "plugin.demo", "./assets/pic.png").unwrap().as_deref(), Some("data:image/png;base64,AQIDBA=="));
    assert_eq!(super::read_plugin_readme_image_at(&root, "plugin.demo", "assets/pic.png").unwrap().as_deref(), Some("data:image/png;base64,AQIDBA=="));
    assert_eq!(super::read_plugin_readme_image_at(&root, "plugin.demo", "./assets/missing.png").unwrap(), None);
    assert_eq!(super::read_plugin_readme_image_at(&root, "plugin.demo", "../outside.png").unwrap_err(), "插件说明图片路径无效");
    assert_eq!(super::read_plugin_readme_image_at(&root, "plugin.demo", "/abs.png").unwrap_err(), "插件说明图片路径无效");
    assert_eq!(super::read_plugin_readme_image_at(&root, "plugin.demo", "https://example.com/a.png").unwrap_err(), "插件说明图片路径无效");
    std::fs::write(folder.join("assets/icon.svg"), "<svg/>").unwrap();
    assert_eq!(super::read_plugin_readme_image_at(&root, "plugin.demo", "./assets/icon.svg").unwrap_err(), "插件说明图片格式不受支持");
    let big = std::fs::File::create(folder.join("assets/big.png")).unwrap();
    big.set_len(super::PLUGIN_README_IMAGE_LIMIT + 1).unwrap();
    assert_eq!(super::read_plugin_readme_image_at(&root, "plugin.demo", "./assets/big.png").unwrap_err(), "插件说明图片超过 4 MiB 上限");
    std::fs::remove_dir_all(root).unwrap();
}

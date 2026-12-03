//! `render_tree::manifest` 单测：三显示位声明、旧入口兼容、路径越界与非法声明。

use crate::contracts::ComponentCapability;
use super::manifest::{ManifestMode, ManifestWarning, PluginManifest};
use super::slot::DisplaySlot;

/// 新格式：三个显示位都声明，值后带方案 §3.6 示例里的行内注释。
const NEW_FORMAT: &str = r#"
# 演示插件
[plugin]
id = plugin.demo
name = 演示
version = 1.0.0

[entries]
tile = tiles/main.js        ; 渲染树（原生）
island = island/main.js     ; 渲染树（原生）
settings = settings/main.js ; DOM（设置窗是 WebView）
"#;

/// 只声明一个显示位的新格式。
const TILE_ONLY: &str = "[plugin]\nid = plugin.demo\n\n[entries]\ntile = tiles/main.js\n";

/// 解析一段 `[entries]` 文本。
fn parse_entries(entries: &str) -> Result<PluginManifest, super::manifest::ManifestError> { PluginManifest::parse(&format!("[plugin]\nid = plugin.demo\n\n[entries]\n{entries}\n")) }

/// 新格式：三个显示位逐一取到入口文件，且没有兼容警告。
#[test]
fn parses_new_format_for_all_three_slots()
{
    let manifest = PluginManifest::parse(NEW_FORMAT).expect("应解析成功");
    assert_eq!(manifest.plugin_id.as_deref(), Some("plugin.demo"));
    assert_eq!(manifest.entry_for(DisplaySlot::Tile), Some("tiles/main.js"));
    assert_eq!(manifest.entry_for(DisplaySlot::Island), Some("island/main.js"));
    assert_eq!(manifest.entry_for(DisplaySlot::Settings), Some("settings/main.js"));
    assert_eq!(manifest.declared_slots(), DisplaySlot::ALL.to_vec());
    assert!(manifest.warnings.is_empty(), "{:?}", manifest.warnings);
    assert!(matches!(manifest.mode, ManifestMode::Entries(_)));
}

/// 未声明的显示位 = 没有这个显示。
#[test]
fn undeclared_slot_has_no_entry()
{
    let manifest = PluginManifest::parse(TILE_ONLY).expect("应解析成功");
    assert_eq!(manifest.entry_for(DisplaySlot::Tile), Some("tiles/main.js"));
    assert_eq!(manifest.entry_for(DisplaySlot::Island), None);
    assert_eq!(manifest.entry_for(DisplaySlot::Settings), None);
    assert_eq!(manifest.declared_slots(), vec![DisplaySlot::Tile]);
}

/// 旧单入口清单：可加载，但必须留下兼容警告；三个显示位都指向同一入口。
#[test]
fn legacy_entry_is_accepted_with_warning()
{
    let manifest = PluginManifest::parse("[plugin]\nid = plugin.old\nentry = index.js\n").expect("应解析成功");
    assert_eq!(manifest.mode, ManifestMode::Legacy { entry: "index.js".to_string() });
    assert_eq!(manifest.warnings, vec![ManifestWarning::LegacyEntry { entry: "index.js".to_string() }]);
    for slot in DisplaySlot::ALL
    {
        assert_eq!(manifest.entry_for(slot), Some("index.js"));
    }
    assert!(manifest.warnings[0].to_string().contains("旧单入口"));
}

/// 同时声明 `[entries]` 与 `entry`：以新格式为准并警告忽略旧入口。
#[test]
fn entries_take_precedence_over_legacy_entry()
{
    let manifest = PluginManifest::parse("[plugin]\nentry = index.js\n\n[entries]\ntile = tiles/main.js\n").expect("应解析成功");
    assert_eq!(manifest.entry_for(DisplaySlot::Tile), Some("tiles/main.js"));
    assert_eq!(manifest.entry_for(DisplaySlot::Island), None);
    assert_eq!(manifest.warnings, vec![ManifestWarning::IgnoredLegacyEntry { entry: "index.js".to_string() }]);
}

/// 非法位名直接拒绝。
#[test]
fn rejects_unknown_display_slot()
{
    let error = parse_entries("overlay = overlay/main.js").expect_err("应报错");
    assert!(error.detail.contains("未知的显示位"), "{error}");
    assert_eq!(error.line, 5);
}

/// 绝对路径、盘符与反斜杠一律拒绝。
#[test]
fn rejects_absolute_paths()
{
    for value in ["/abs/main.js", "C:/abs/main.js", "\\\\server\\share\\main.js", "C:\\tiles\\main.js"]
    {
        let error = parse_entries(&format!("tile = {value}")).expect_err("应报错");
        assert!(error.detail.contains("相对路径") || error.detail.contains("插件根"), "{value}: {error}");
    }
}

/// `..` 越出插件根一律拒绝（包括中间段）。
#[test]
fn rejects_parent_traversal()
{
    for value in ["../main.js", "a/../../main.js", "./../main.js"]
    {
        let error = parse_entries(&format!("tile = {value}")).expect_err("应报错");
        assert!(error.detail.contains("越出插件根"), "{value}: {error}");
    }
}

/// 同一显示位重复声明直接拒绝。
#[test]
fn rejects_duplicate_slot_declaration()
{
    let error = parse_entries("tile = a.js\ntile = b.js").expect_err("应报错");
    assert!(error.detail.contains("重复声明"), "{error}");
}

/// 一个文件只能实现一个显示位。
#[test]
fn rejects_shared_file_between_slots()
{
    let error = parse_entries("tile = tiles/main.js\nisland = tiles/main.js").expect_err("应报错");
    assert!(error.detail.contains("一个文件只能实现一个显示位"), "{error}");
}

/// 既没有 `[entries]` 也没有旧 `entry`：清单不完整。
#[test]
fn rejects_manifest_without_entries_or_entry()
{
    let error = PluginManifest::parse("[plugin]\nid = plugin.demo\n").expect_err("应报错");
    assert!(error.detail.contains("缺少 [entries]"), "{error}");
}

/// 空值与非 `.js` 扩展名都拒绝；`.mjs` 也不行（页面路径只路由 `.js`，两端同一规则）。
#[test]
fn rejects_empty_value_and_non_script_extension()
{
    let empty = parse_entries("tile = ; 只有注释").expect_err("应报错");
    assert!(empty.detail.contains("入口文件为空"), "{empty}");
    let extension = parse_entries("tile = tiles/main.css").expect_err("应报错");
    assert!(extension.detail.contains(".js 文件"), "{extension}");
    let esm = parse_entries("tile = tiles/main.mjs").expect_err("应报错");
    assert!(esm.detail.contains(".js 文件"), "{esm}");
}

/// BOM 与 `./` 前缀都能正确处理。
#[test]
fn accepts_bom_and_dot_prefix()
{
    let manifest = PluginManifest::parse("\u{feff}[plugin]\nentry = ./index.js\n").expect("应解析成功");
    assert_eq!(manifest.entry_for(DisplaySlot::Tile), Some("./index.js"));
}

/// 能力声明与页面路径同一份解析规则：合法名字进集合，未知与重复让整份清单失败并带行号。
#[test]
fn parses_required_capabilities_with_page_path_rules()
{
    let declared = PluginManifest::parse("[plugin]\nid = plugin.demo\nrequired_capabilities = read-host-time, read-current-media\n\n[entries]\ntile = tile/main.js\n").expect("应通过");
    assert_eq!(declared.required_capabilities, vec![ComponentCapability::ReadHostTime, ComponentCapability::ReadCurrentMedia], "按声明顺序保留");
    let none = PluginManifest::parse("[plugin]\nid = plugin.demo\n\n[entries]\ntile = tile/main.js\n").expect("缺省应通过");
    assert!(none.required_capabilities.is_empty(), "未声明能力时为空集合");
    let unknown = PluginManifest::parse("[plugin]\nid = plugin.demo\nrequired_capabilities = fly-to-moon\n\n[entries]\ntile = tile/main.js\n").expect_err("未知能力必须拒绝");
    assert_eq!(unknown.line, 3, "错误要指向声明那一行");
    assert!(unknown.detail.contains("fly-to-moon"), "错误要带能力名：{unknown}");
    let duplicate = PluginManifest::parse("[plugin]\nid = plugin.demo\nrequired_capabilities = read-host-time, read-host-time\n\n[entries]\ntile = tile/main.js\n").expect_err("重复能力必须拒绝");
    assert!(duplicate.detail.contains("重复"), "{duplicate}");
}

/// `[state]` 完整声明可解析：字段名、路径与凭据槽原样保留，作者随清单一起带上。
#[test]
fn parses_state_source_with_author()
{
    let text = "[plugin]\nid = plugin.dsh-status\nauthor = 项目组\nrequired_capabilities = loopback-channel\nentry = index.js\n\n[state]\nurl_setting = baseUrl\nidentity_key = bridgeId\nhealth_path = /health\npath = /snapshot\ncredential_slot = token\n";
    let manifest = PluginManifest::parse(text).expect("应解析成功");
    assert_eq!(manifest.author.as_deref(), Some("项目组"));
    let state = manifest.state.expect("应声明 [state]");
    assert_eq!(
        state.mode,
        super::manifest::StateMode::Request { url_setting: "baseUrl".to_string(), identity_key: "bridgeId".to_string(), health_path: "/health".to_string(), path: "/snapshot".to_string() }
    );
    assert_eq!(state.credential, Some(super::manifest::StateCredential::Slot("token".to_string())));
}

/// 没声明 `[state]` 的插件没有状态来源，宿主不注入 `input.snapshot`。
#[test]
fn state_source_is_absent_by_default()
{
    let manifest = PluginManifest::parse(TILE_ONLY).expect("应解析成功");
    assert_eq!(manifest.state, None);
}

/// `[state]` 必须与 loopback-channel 一同声明：没有能力的实例不能拿到插件自有数据。
#[test]
fn rejects_state_without_loopback_capability()
{
    let error = PluginManifest::parse("[plugin]\nid = plugin.demo\n\n[entries]\ntile = tile/main.js\n\n[state]\nurl_setting = baseUrl\nidentity_key = bridgeId\nhealth_path = /health\npath = /snapshot\n").expect_err("缺能力应拒绝");
    assert!(error.detail.contains("loopback-channel"), "{error}");
}

/// 未知键、缺键与非法值都让清单失败，不静默忽略；两种模式不接受的键互相拒绝。
#[test]
fn rejects_invalid_state_declarations()
{
    let base = "[plugin]\nid = plugin.demo\nrequired_capabilities = loopback-channel\n\n[entries]\ntile = tile/main.js\n\n[state]\nurl_setting = baseUrl\nidentity_key = bridgeId\nhealth_path = /health\npath = /snapshot\n";
    let unknown = PluginManifest::parse(&format!("{base}glow = on\n")).expect_err("未知键应拒绝");
    assert!(unknown.detail.contains("不认识键 glow"), "{unknown}");
    let bad_mode = PluginManifest::parse(&format!("{base}mode = push\n")).expect_err("未知模式应拒绝");
    assert!(bad_mode.detail.contains("只接受 request 或 listen"), "{bad_mode}");
    let missing = PluginManifest::parse("[plugin]\nid = plugin.demo\nrequired_capabilities = loopback-channel\n\n[entries]\ntile = tile/main.js\n\n[state]\nurl_setting = baseUrl\n").expect_err("缺键应拒绝");
    assert!(missing.detail.contains("缺少"), "{missing}");
    let relative = PluginManifest::parse(&base.replace("path = /snapshot", "path = snapshot")).expect_err("相对路径应拒绝");
    assert!(relative.detail.contains("必须以 / 开头"), "{relative}");
    let slot = PluginManifest::parse(&format!("{base}credential_slot = Token 槽\n")).expect_err("非法凭据槽应拒绝");
    assert!(slot.detail.contains("credential_slot"), "{slot}");
    let duplicate = PluginManifest::parse(&format!("{base}path = /other\n")).expect_err("重复键应拒绝");
    assert!(duplicate.detail.contains("重复"), "{duplicate}");
    let listen_with_path = PluginManifest::parse(&format!("{base}mode = listen\nport = 8765\n")).expect_err("listen 不接受 path");
    assert!(listen_with_path.detail.contains("mode = listen 时不接受"), "{listen_with_path}");
    let request_with_port = PluginManifest::parse(&format!("{base}port = 8765\n")).expect_err("request 不接受 port");
    assert!(request_with_port.detail.contains("mode = listen"), "{request_with_port}");
    let ref_without_header = PluginManifest::parse("[plugin]\nid = plugin.demo\nrequired_capabilities = loopback-channel\n\n[entries]\ntile = tile/main.js\n\n[state]\nmode = listen\nport = 8765\ncredential_ref = DesktopTools/astrbot-status\n").expect_err("缺 header 应拒绝");
    assert!(ref_without_header.detail.contains("header"), "{ref_without_header}");
    let foreign_ref = PluginManifest::parse("[plugin]\nid = plugin.demo\nrequired_capabilities = loopback-channel\n\n[entries]\ntile = tile/main.js\n\n[state]\nmode = listen\nport = 8765\ncredential_ref = DesktopTools/plugin/plugin.other/token\nheader = X-Status-Token\n").expect_err("别人的命名空间应拒绝");
    assert!(foreign_ref.detail.contains("不在允许范围"), "{foreign_ref}");
}

/// 监听模式：端口 + 保留凭据目标 + 头名可解析；不要求请求模式那套键。
#[test]
fn parses_listen_state_source()
{
    let text = "[plugin]\nid = plugin.astrbot-status\nrequired_capabilities = loopback-channel\nentry = index.js\n\n[state]\nmode = listen\nport = 8765\ncredential_ref = DesktopTools/astrbot-status\nheader = X-Status-Token\n";
    let manifest = PluginManifest::parse(text).expect("应解析成功");
    let state = manifest.state.expect("应声明 [state]");
    assert_eq!(state.mode, super::manifest::StateMode::Listen { port: 8765 });
    assert_eq!(state.credential, Some(super::manifest::StateCredential::Ref { target: "DesktopTools/astrbot-status".to_string(), header: "X-Status-Token".to_string() }));
}
/// 切换形态：`[entries]` 同时声明 tile 与 settings，页面入口取 settings，无兼容警告。
#[test]
fn parses_switched_manifest_without_warning()
{
    let text = "[plugin]\nid = plugin.dsh-status\nauthor = 项目组\nrequired_capabilities = loopback-channel\n\n[entries]\ntile = tiles/main.js\nsettings = index.js\n\n[state]\nurl_setting = baseUrl\nidentity_key = bridgeId\nhealth_path = /health\npath = /snapshot\n";
    let manifest = PluginManifest::parse(text).expect("应解析成功");
    assert_eq!(manifest.entry_for(DisplaySlot::Tile), Some("tiles/main.js"));
    assert_eq!(manifest.entry_for(DisplaySlot::Settings), Some("index.js"));
    assert_eq!(manifest.entry_for(DisplaySlot::Island), None);
    assert!(manifest.warnings.is_empty(), "{:?}", manifest.warnings);
    assert!(manifest.state.is_some());
}

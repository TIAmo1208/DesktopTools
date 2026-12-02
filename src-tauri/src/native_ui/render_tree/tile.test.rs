//! `render_tree::tile` 单测：一帧运行时的绘制、命中区与失败关闭。
//!
//! 用临时目录里的 fixture 插件，不触碰仓库 `plugin/` 下的真实插件。

use std::path::PathBuf;

use super::draw::Rect;
use super::error::RenderTreeError;
use super::host::TileRequest;
use super::loader::PluginSession;
use super::palette::TokenPalette;
use super::tile::render_tile_frame;

/// 临时插件目录：用完即删。
struct Fixture
{
    root: PathBuf,
}

impl Fixture
{
    /// 创建独占的临时目录（并行测试用名字区分）。
    fn new(name: &str) -> Self
    {
        let root = std::env::temp_dir().join(format!("desktop-tools-tile-frame-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("创建临时插件目录失败");
        Self { root }
    }

    /// 写文件并打开会话。
    fn open(&self, files: &[(&str, &str)], manifest: &str) -> PluginSession
    {
        std::fs::write(self.root.join("manifest.ini"), manifest).expect("写清单失败");
        for (name, content) in files
        {
            let path = self.root.join(name);
            if let Some(parent) = path.parent()
            {
                std::fs::create_dir_all(parent).expect("创建目录失败");
            }
            std::fs::write(path, content).expect("写脚本失败");
        }
        PluginSession::open(&self.root, "manifest.ini", manifest).expect("会话应打开")
    }
}

impl Drop for Fixture
{
    /// 清理临时目录。
    fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.root); }
}

const MANIFEST: &str = "[plugin]\nid = plugin.demo\nrequired_capabilities = read-host-time\n\n[entries]\ntile = tile/main.js\n";

/// 带一个交互按钮的格子脚本。
const BUTTON_TILE: &str = r#"
export default function render(input) {
    return {
        type: "column",
        gap: 6,
        padding: 8,
        background: "--fence-surface",
        children: [
            { type: "text", text: "待决 " + (input.hostTime ? input.hostTime.unixMillis : 0), tone: "--fence-text" },
            { type: "row", action: "approve", gap: 4, children: [
                { type: "text", text: "批准", tone: "--fence-active" }
            ]}
        ]
    };
}
"#;

/// 一帧同时产出绘制命令与命中区：命中矩形与绘制来自同一次布局，快照按清单注入。
#[test]
fn frame_carries_draw_and_shared_geometry_actions()
{
    let fixture = Fixture::new("frame");
    let session = fixture.open(&[("tile/main.js", BUTTON_TILE)], MANIFEST);
    let request = TileRequest::new("tile-1", "dsh").with_snapshot(super::host::TileSnapshot { host_time_unix_millis: Some(1_700_000_000_000), media: None, plugin: None });
    let frame = render_tile_frame(&session, &request, Rect::new(0.0, 0.0, 396.0, 300.0), &TokenPalette::dark()).expect("应渲染成功");
    assert!(!frame.is_rejected(), "普通树不应被拒绝");
    assert!(frame.draw.len() > 0, "应产出绘制命令");
    assert_eq!(frame.actions.len(), 1, "只应有一个命中区");
    let hit = &frame.actions[0];
    assert_eq!(hit.action, "approve");
    assert_eq!(hit.path, "$.children[1]", "命中区带节点路径");
    assert!(hit.rect.width > 0.0 && hit.rect.height > 0.0, "命中区必须有尺寸");
    // 命中矩形落在容器内容盒内。
    assert!(hit.rect.x >= 0.0 && hit.rect.right() <= 396.0 && hit.rect.y >= 0.0 && hit.rect.bottom() <= 300.0, "命中区越界：{:?}", hit.rect);
    assert_eq!(frame.stats.nodes, 4, "统计与解析层一致");
}

/// 尺寸无效直接失败关闭：不拿零尺寸/NaN 布局，也不返回空帧。
#[test]
fn invalid_bounds_fail_closed()
{
    let fixture = Fixture::new("bounds");
    let session = fixture.open(&[("tile/main.js", BUTTON_TILE)], MANIFEST);
    let request = TileRequest::new("tile-1", "dsh");
    for bounds in [Rect::new(0.0, 0.0, 0.0, 300.0), Rect::new(0.0, 0.0, f32::NAN, 300.0), Rect::new(0.0, 0.0, 396.0, -1.0)]
    {
        let error = render_tile_frame(&session, &request, bounds, &TokenPalette::dark()).expect_err("无效尺寸必须拒绝");
        assert!(matches!(error, RenderTreeError::InvalidBounds { .. }), "错误类型不符：{error:?}");
    }
}

/// 令牌缺失不猜颜色：适配层报错并带节点路径。
#[test]
fn missing_palette_token_fails_with_path()
{
    let fixture = Fixture::new("palette");
    let session = fixture.open(&[("tile/main.js", BUTTON_TILE)], MANIFEST);
    let request = TileRequest::new("tile-1", "dsh");
    let error = render_tile_frame(&session, &request, Rect::new(0.0, 0.0, 396.0, 300.0), &TokenPalette::empty()).expect_err("空颜色表应报错");
    match error
    {
        RenderTreeError::PaletteMiss { token, .. } => assert!(token.starts_with("--fence-"), "应报出具体令牌：{token}"),
        other => panic!("错误类型不符：{other:?}"),
    }
}

/// 快照只按清单声明的能力生成：未声明保持空，宿主时间与能力通道同源。
#[test]
fn snapshot_follows_declared_capabilities()
{
    use crate::contracts::ComponentCapability;
    let empty = super::tile::snapshot_for(&[], None);
    assert!(empty.host_time_unix_millis.is_none() && empty.media.is_none(), "未声明能力不应生成任何快照");
    let clock = super::tile::snapshot_for(&[ComponentCapability::ReadHostTime], None);
    let millis = clock.host_time_unix_millis.expect("声明 read-host-time 应给宿主时间");
    assert!(millis > 1_600_000_000_000, "宿主时间应是毫秒时间戳：{millis}");
    assert!(clock.media.is_none(), "未声明 read-current-media 不应给媒体");
    let other = super::tile::snapshot_for(&[ComponentCapability::LoopbackChannel], None);
    assert!(other.host_time_unix_millis.is_none() && other.media.is_none(), "其它能力不产生只读快照");
}

/// 插件自有数据只在声明 `loopback-channel` 时注入：调用方填了也不越权交给插件。
#[test]
fn plugin_snapshot_is_gated_by_loopback_capability()
{
    use crate::contracts::ComponentCapability;
    let data = serde_json::json!({ "pending": 2 });
    let gated = super::tile::snapshot_for(&[ComponentCapability::ReadHostTime], Some(&data));
    assert!(gated.plugin.is_none(), "未声明 loopback-channel 不应注入插件数据");
    let declared = super::tile::snapshot_for(&[ComponentCapability::LoopbackChannel], Some(&data));
    assert_eq!(declared.plugin, Some(data), "声明后应原样注入");
}

/// 一步到位：按能力生成快照、注入事件，再渲染成帧（插件读到真实宿主时间）。
#[test]
fn render_instance_feeds_snapshot_and_events()
{
    use crate::contracts::ComponentCapability;
    let fixture = Fixture::new("instance");
    let session = fixture.open(&[("tile/main.js", BUTTON_TILE)], MANIFEST);
    let frame = super::tile::render_tile_instance(&session, &[ComponentCapability::ReadHostTime], None, "tile-1", "dsh", &[], Rect::new(0.0, 0.0, 396.0, 300.0), &TokenPalette::dark()).expect("应渲染成功");
    assert!(!frame.is_rejected());
    let text = frame.draw.commands().iter().find_map(|command| match command {
        crate::native_ui::render::draw::DrawCommand::Text { text, .. } => Some(text.clone()),
        _ => None,
    }).unwrap_or_default();
    assert!(text.contains("待决 "), "应画出待决行：{text}");
    assert!(!text.contains("待决 0"), "宿主时间应注入而不是零：{text}");
    assert_eq!(frame.actions.len(), 1, "命中区仍随帧产出");
}

/// 批量装配：单个实例失败只记录原因，其他实例照常出帧。
#[test]
fn render_frames_isolates_failures()
{
    use crate::contracts::ComponentCapability;
    let fixture = Fixture::new("batch");
    let session = fixture.open(&[("tile/main.js", BUTTON_TILE)], MANIFEST);
    let instances = [
        super::tile::TileInstance { instance_id: "ok", tile_type: "dsh", session: &session, capabilities: &[ComponentCapability::ReadHostTime], plugin_snapshot: None, bounds: Rect::new(0.0, 0.0, 396.0, 300.0) },
        // 零宽内容盒必须失败关闭，且不影响前一个实例。
        super::tile::TileInstance { instance_id: "broken", tile_type: "dsh", session: &session, capabilities: &[], plugin_snapshot: None, bounds: Rect::new(0.0, 0.0, 0.0, 300.0) },
    ];
    let batch = super::tile::render_frames(&instances, &TokenPalette::dark());
    assert_eq!(batch.tiles.len(), 1, "成功实例应出帧");
    assert!(batch.tiles.get("ok").is_some(), "帧键应是实例标识");
    assert_eq!(batch.failures.len(), 1, "失败实例应被记录");
    assert_eq!(batch.failures[0].0, "broken");
    assert!(batch.failures[0].1.contains("尺寸无效"), "失败原因应可读：{}", batch.failures[0].1);
}

/// 真实插件（仓库里的 DSH 接入）的 tiles/main.js 能渲成一帧：证明迁移产物符合原生契约。
#[test]
fn real_dsh_plugin_tile_renders_a_native_frame()
{
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugin/DSH 接入");
    let manifest = "[plugin]\nid = plugin.dsh-status\n\n[entries]\ntile = tiles/main.js\n";
    let session = PluginSession::open(&root, "manifest.ini", manifest).expect("会话应打开");
    let frame = render_tile_frame(&session, &TileRequest::new("tile-1", "dsh"), Rect::new(0.0, 0.0, 360.0, 280.0), &TokenPalette::dark()).expect("应渲染成功");
    assert!(!frame.is_rejected(), "真实插件树不应超限");
    assert!(frame.stats.nodes >= 5, "应解析出完整节点树：{}", frame.stats.nodes);
    let texts: Vec<&str> = frame.draw.commands().iter().filter_map(|command| match command {
        crate::native_ui::render::draw::DrawCommand::Text { text, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert!(texts.iter().any(|text| *text == "DSH 接入"), "应画出标题：{texts:?}");
    assert!(texts.iter().any(|text| text.contains("等待状态注入")), "未接线时应画明确的等待态：{texts:?}");
    assert!(texts.iter().any(|text| *text == "tile-1"), "应带实例标识：{texts:?}");
}

/// 插件自有数据按 `input.snapshot` 注入；未接线时插件侧读到 undefined。
#[test]
fn plugin_snapshot_is_injected_as_input_snapshot()
{
    let fixture = Fixture::new("plugin-snapshot");
    let script = "export default function render(input) { return { type: 'text', text: input.snapshot ? ('状态 ' + input.snapshot.status) : '无快照', tone: '--fence-text' }; }\n";
    // 插件自有快照按 loopback-channel 声明门控，清单必须先声明该能力。
    const LOOPBACK_MANIFEST: &str = "[plugin]\nid = plugin.demo\nrequired_capabilities = loopback-channel\n\n[entries]\ntile = tile/main.js\n";
    let session = fixture.open(&[("tile/main.js", script)], LOOPBACK_MANIFEST);
    let request = TileRequest::new("tile-1", "dsh").with_snapshot(super::host::TileSnapshot { host_time_unix_millis: None, media: None, plugin: Some(serde_json::json!({ "status": "已连接" })) });
    let frame = render_tile_frame(&session, &request, Rect::new(0.0, 0.0, 360.0, 280.0), &TokenPalette::dark()).expect("应渲染成功");
    let texts: Vec<&str> = frame.draw.commands().iter().filter_map(|command| match command {
        crate::native_ui::render::draw::DrawCommand::Text { text, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert!(texts.iter().any(|text| *text == "状态 已连接"), "插件应读到自有快照：{texts:?}");
}

/// 真实插件（仓库里的 AstrBot 状态）六类格子都能渲成帧：证明迁移产物符合原生契约。
#[test]
fn real_astrbot_plugin_renders_all_six_tiles()
{
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugin/AstrBot 状态");
    let manifest = "[plugin]\nid = plugin.astrbot-status\nrequired_capabilities = loopback-channel\n\n[entries]\ntile = tiles/main.js\n";
    let session = PluginSession::open(&root, "manifest.ini", manifest).expect("会话应打开");
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).expect("时钟有效").as_secs() as i64;
    let snapshot = serde_json::json!({
        "schemaVersion": 2,
        "collectedAt": now - 3,
        "service": { "online": true, "probe": { "level": "ok", "checkedAt": now - 3 }, "startTime": now - 3_600 },
        "platforms": { "summary": { "total": 2, "running": 1, "error": 1 }, "items": [{ "id": "qq", "displayName": "QQ 主号", "status": "running", "startedAt": now - 7_200, "errorCount": 0, "lastError": null }] },
        "resources": { "cpuPercent": 18.4, "memory": { "processMb": 412.6, "systemMb": 15_320.2 }, "threadCount": 62 },
        "messages": { "total": 1_284, "series": [{ "ts": now - 3_600, "count": 10 }, { "ts": now, "count": 30 }] },
        "logs": { "tail": [{ "ts": now - 60, "level": "ERROR", "text": "连接关闭" }] }
    });
    let expected = [("status", "在线"), ("uptime", "小时"), ("platforms", "QQ 主号"), ("resources", "CPU"), ("messages", "今日"), ("logs", "连接关闭")];
    for (tile_type, needle) in expected
    {
        let request = TileRequest::new("tile-1", tile_type).with_snapshot(super::host::TileSnapshot { host_time_unix_millis: Some(now * 1_000), media: None, plugin: Some(snapshot.clone()) });
        let frame = render_tile_frame(&session, &request, Rect::new(0.0, 0.0, 360.0, 280.0), &TokenPalette::dark()).unwrap_or_else(|error| panic!("{tile_type} 应渲染成功：{error}"));
        assert!(!frame.is_rejected(), "{tile_type} 的树不应超限");
        let texts: Vec<&str> = frame.draw.commands().iter().filter_map(|command| match command {
            crate::native_ui::render::draw::DrawCommand::Text { text, .. } => Some(text.as_str()),
            _ => None,
        }).collect();
        assert!(texts.iter().any(|text| text.contains(needle)), "{tile_type} 应画出 {needle}：{texts:?}");
    }
    // 没有快照时只画等待态，不编造读数。
    let waiting = render_tile_frame(&session, &TileRequest::new("tile-1", "status"), Rect::new(0.0, 0.0, 360.0, 280.0), &TokenPalette::dark()).expect("应渲染成功");
    let texts: Vec<&str> = waiting.draw.commands().iter().filter_map(|command| match command {
        crate::native_ui::render::draw::DrawCommand::Text { text, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert!(texts.iter().any(|text| text.contains("等待 AstrBot 推送")), "未接线时应画等待态：{texts:?}");
}

/// 真实 DSH 树入口消费 \`input.snapshot\`：注入状态后不再显示等待态。
#[test]
fn real_dsh_tile_renders_injected_status()
{
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugin/DSH 接入");
    let manifest = "[plugin]\nid = plugin.dsh-status\nrequired_capabilities = loopback-channel\n\n[entries]\ntile = tiles/main.js\n";
    let session = PluginSession::open(&root, "manifest.ini", manifest).expect("会话应打开");
    let snapshot = super::host::TileSnapshot {
        host_time_unix_millis: None,
        media: None,
        // 形状与 DSH 桥 /snapshot 一致：stale、balance.wallets、sessions[].status、pending[]。
        plugin: Some(serde_json::json!({
            "stale": false,
            "balance": { "status": "ready", "wallets": [{ "currency": "CNY", "amount": "12.30" }] },
            "sessions": [{ "status": "running" }, { "status": "idle" }],
            "pending": [{ "id": "a" }, { "id": "b" }]
        })),
    };
    let frame = render_tile_frame(&session, &TileRequest::new("tile-1", "dsh").with_snapshot(snapshot), Rect::new(0.0, 0.0, 360.0, 280.0), &TokenPalette::dark()).expect("应渲染成功");
    let texts: Vec<&str> = frame.draw.commands().iter().filter_map(|command| match command {
        crate::native_ui::render::draw::DrawCommand::Text { text, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
    for expected in ["已连接", "待决 2", "运行 1", "CNY 12.30"]
    {
        assert!(texts.iter().any(|text| *text == expected), "应画出 {expected}：{texts:?}");
    }
    assert!(!texts.iter().any(|text| text.contains("等待状态注入")), "有快照时不应再显示等待态：{texts:?}");
}

/// 快照不完整时只画能证实的部分：缺钱包不画金额行，不拿 0 冒充未知。
#[test]
fn real_dsh_tile_omits_unavailable_fields()
{
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../plugin/DSH 接入");
    let manifest = "[plugin]\nid = plugin.dsh-status\nrequired_capabilities = loopback-channel\n\n[entries]\ntile = tiles/main.js\n";
    let session = PluginSession::open(&root, "manifest.ini", manifest).expect("会话应打开");
    let snapshot = super::host::TileSnapshot { host_time_unix_millis: None, media: None, plugin: Some(serde_json::json!({ "stale": true, "balance": { "status": "ready", "wallets": [] } })) };
    let frame = render_tile_frame(&session, &TileRequest::new("tile-1", "dsh").with_snapshot(snapshot), Rect::new(0.0, 0.0, 360.0, 280.0), &TokenPalette::dark()).expect("应渲染成功");
    let texts: Vec<&str> = frame.draw.commands().iter().filter_map(|command| match command {
        crate::native_ui::render::draw::DrawCommand::Text { text, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert!(texts.iter().any(|text| *text == "数据陈旧"), "stale=true 应写陈旧：{texts:?}");
    assert!(!texts.iter().any(|text| text.contains("待决 ") || text.contains("运行 ")), "缺字段不应画计数：{texts:?}");
}

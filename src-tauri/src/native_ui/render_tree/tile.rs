//! 插件格子的「一帧」：把已加载的插件实例渲染成可绘制的绘制列表与命中区。
//!
//! 只做一件事：`PluginSession::render` → 树（超限用兜底节点）→ **一次布局** → 绘制命令 + `ActionHit`。
//! 布局只跑一次，绘制与命中同源（与原生工作区同一条规则）；不建窗口、不碰 Direct2D、不决定刷新时机，
//! 这些由调用方（原生宿主）负责。

use std::collections::HashMap;

use crate::native_ui::render::draw::DrawList as CommandList;
use crate::native_ui::render_tree::adapter::convert;
use crate::native_ui::render_tree::draw::Rect;
use crate::native_ui::render_tree::error::RenderTreeError;
use crate::native_ui::render_tree::host::{TileRender, TileRequest, TileSnapshot};
use crate::native_ui::render_tree::layout::{ActionHit, TextMetrics, layout_detailed};
use crate::native_ui::render_tree::loader::PluginSession;
use crate::native_ui::render_tree::node::{LimitReason, TreeStats};
use crate::native_ui::render_tree::palette::TokenPalette;
use crate::native_ui::render_tree::slot::DisplaySlot;

/// 插件格子的一帧。
#[derive(Clone, Debug, PartialEq)]
pub struct TileFrame
{
    /// 可直接提交给原生绘制的命令（内容盒局部 DIP）。
    pub draw: CommandList,
    /// 可交互区域，与绘制来自同一次布局。
    pub actions: Vec<ActionHit>,
    /// 树的规模统计（超限时是触发上限的读数）。
    pub stats: TreeStats,
    /// 超限原因；非空表示画的是兜底句。
    pub rejection: Option<LimitReason>,
    /// 静态树及超限兜底均不创建轨道。
    pub opacity_motion: Option<Box<super::motion::TileOpacity>>,
}

impl TileFrame
{
    /// 是否画的是兜底句。
    pub fn is_rejected(&self) -> bool { self.rejection.is_some() }
}

/// 按清单声明的能力生成本轮只读快照：数据取自能力通道的同一份来源，不另开读取路径。
///
/// 未声明的能力保持 `None`（入口里就是 `undefined`）；媒体读取失败时本轮不给媒体，不编造空对象。
/// `plugin` 是装配方（宿主）拉到的插件自有数据，只有声明 `loopback-channel` 的实例才注入。
pub fn snapshot_for(capabilities: &[crate::contracts::ComponentCapability], plugin: Option<&serde_json::Value>) -> TileSnapshot
{
    use crate::contracts::ComponentCapability;
    let mut snapshot = TileSnapshot::default();
    if capabilities.contains(&ComponentCapability::ReadHostTime)
    {
        snapshot.host_time_unix_millis = Some(crate::backend::infrastructure::tools::time::host_unix_millis());
    }
    if capabilities.contains(&ComponentCapability::ReadCurrentMedia)
    {
        snapshot.media = crate::backend::platform::windows::music::snapshot().ok(); // 读取失败保持 None，不注入假快照。
    }
    if capabilities.contains(&ComponentCapability::LoopbackChannel)
    {
        snapshot.plugin = plugin.cloned(); // 拉取失败或未声明 [state] 时保持 None，插件侧显示等待态。
    }
    snapshot
}

/// 已渲染的插件格子帧，按实例标识索引；宿主在绘制前准备好，绘制线程只读。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PluginTiles(HashMap<String, TileFrame>);

impl PluginTiles
{
    /// 空集合。
    pub fn new() -> Self { Self::default() }

    /// 取某实例的帧。
    pub fn get(&self, instance_id: &str) -> Option<&TileFrame> { self.0.get(instance_id) }

    /// 记录某实例的帧（后写覆盖，同一实例只保留最新一帧）。
    pub fn insert(&mut self, instance_id: impl Into<String>, frame: TileFrame) { self.0.insert(instance_id.into(), frame); }

    /// 只在所属屏出帧时采样。返回仍有轨道在播放，包括当前透明度恰好没变的区间。
    pub(crate) fn sample_animations(&mut self, now: std::time::Instant, animate: bool) -> bool
    {
        let mut active = false;
        for frame in self.0.values_mut()
        {
            if let Some(track) = &mut frame.opacity_motion
            {
                active |= track.sample_at(&mut frame.draw, now, animate);
            }
        }
        active
    }

    /// 推进本屏全部轨道；返回实际透明度是否改变，平台据此决定是否重绘。
    pub fn advance_animations(&mut self, delta_ms: f64) -> bool
    {
        if !delta_ms.is_finite() || delta_ms <= 0. { return false; }
        let mut dirty = false;
        for frame in self.0.values_mut()
        {
            if let Some(track) = &mut frame.opacity_motion { dirty |= track.advance(&mut frame.draw, delta_ms); }
        }
        dirty
    }

    /// 已渲染的实例数。
    pub fn len(&self) -> usize { self.0.len() }

    /// 是否为空。
    pub fn is_empty(&self) -> bool { self.0.is_empty() }
}

/// 为一个插件实例渲染一帧：按清单能力生成快照 → 组装请求 → 渲染。
///
/// 调用方负责持有会话、拉取插件自有数据与判定刷新时机；本函数不读偏好、不写盘、不发请求。
pub fn render_tile_instance(
    session: &PluginSession,
    capabilities: &[crate::contracts::ComponentCapability],
    plugin_snapshot: Option<&serde_json::Value>,
    instance_id: &str,
    tile_type: &str,
    events: &[crate::native_ui::render_tree::host::TileEvent],
    bounds: Rect,
    palette: &TokenPalette,
) -> Result<TileFrame, RenderTreeError>
{
    let request = TileRequest::new(instance_id, tile_type).with_events(events.to_vec()).with_snapshot(snapshot_for(capabilities, plugin_snapshot));
    render_tile_frame(session, &request, bounds, palette)
}

/// 一个待渲染的插件格子实例（由装配方准备）。
pub struct TileInstance<'a>
{
    /// 实例标识（帧集合的键）。
    pub instance_id: &'a str,
    /// 格子类型（插件自定义，宿主透传）。
    pub tile_type: &'a str,
    /// 已打开的插件会话。
    pub session: &'a PluginSession,
    /// 清单声明的能力（决定注入哪些快照）。
    pub capabilities: &'a [crate::contracts::ComponentCapability],
    /// 本轮插件自有数据（`[state]` 拉取结果）；未声明或拉取失败时为 `None`。
    pub plugin_snapshot: Option<&'a serde_json::Value>,
    /// 内容盒（DIP）。
    pub bounds: Rect,
}

/// 一批实例的渲染结果：单个实例失败只记录原因，不影响其他实例。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FrameBatch
{
    /// 成功渲染的帧。
    pub tiles: PluginTiles,
    /// 失败实例与原因（按输入顺序）。
    pub failures: Vec<(String, String)>,
}

/// 为一批实例渲染帧：每个实例独立失败，不相互牵连。
pub fn render_frames(instances: &[TileInstance<'_>], palette: &TokenPalette) -> FrameBatch
{
    let mut batch = FrameBatch::default(); // 逐实例累计，不因单个失败中断整批。
    for instance in instances
    {
        match render_tile_instance(instance.session, instance.capabilities, instance.plugin_snapshot, instance.instance_id, instance.tile_type, &[], instance.bounds, palette)
        {
            Ok(frame) => batch.tiles.insert(instance.instance_id, frame),
            Err(error) => batch.failures.push((instance.instance_id.to_string(), error.to_string())),
        }
    }
    batch
}

/// 渲染一帧：加载结果 → 树（超限用兜底）→ 布局 → 绘制命令 + 命中区。
///
/// 尺寸无效直接失败关闭：不拿零尺寸或 NaN 去布局，也不返回空帧冒充成功。
pub fn render_tile_frame(session: &PluginSession, request: &TileRequest, bounds: Rect, palette: &TokenPalette) -> Result<TileFrame, RenderTreeError>
{
    if !bounds.width.is_finite() || !bounds.height.is_finite() || bounds.width <= 0.0 || bounds.height <= 0.0
    {
        return Err(RenderTreeError::InvalidBounds { size: format!("{}×{}", bounds.width, bounds.height) });
    }
    let render = session.render(DisplaySlot::Tile, request)?;
    let (tree, stats, rejection) = match render
    {
        TileRender::Tree { tree, stats } => (tree, stats, None),
        // 超限不画插件内容，只画兜底句（与解析层的失败关闭一致）。
        TileRender::Rejected { reason, stats, fallback } => (fallback, stats, Some(reason)),
    };
    let layout = layout_detailed(&tree, bounds, TextMetrics::default());
    let mut draw = convert(&layout.draw, palette)?;
    let opacity_motion = tree.motion.map(|spec| super::motion::TileOpacity::start(spec, &mut draw, session, &request.instance_id)).transpose()?;
    Ok(TileFrame { draw, actions: layout.actions, stats, rejection, opacity_motion })
}
//! 插件格子的「一帧」：把已加载的插件实例渲染成可绘制的绘制列表与命中区。
//!
//! 只做一件事：`PluginSession::render` → 树（超限用兜底节点）→ **一次布局** → 绘制命令 + `ActionHit`。
//! 布局只跑一次，绘制与命中同源（与原生工作区同一条规则）；不建窗口、不碰 Direct2D、不决定刷新时机，
//! 这些由调用方（原生宿主）负责。

use crate::render::draw::DrawList as CommandList;
use crate::render_tree::adapter::convert;
use crate::render_tree::draw::Rect;
use crate::render_tree::error::RenderTreeError;
use crate::render_tree::host::{TileRender, TileRequest, TileSnapshot};
use crate::render_tree::layout::{ActionHit, TextMetrics, layout_detailed};
use crate::render_tree::loader::PluginSession;
use crate::render_tree::node::{LimitReason, TreeStats};
use crate::render_tree::palette::TokenPalette;
use crate::render_tree::slot::DisplaySlot;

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
}

impl TileFrame
{
    /// 是否画的是兜底句。
    pub fn is_rejected(&self) -> bool { self.rejection.is_some() }
}

/// 按清单声明的能力生成本轮只读快照：数据取自能力通道的同一份来源，不另开读取路径。
///
/// 未声明的能力保持 `None`（入口里就是 `undefined`）；媒体读取失败时本轮不给媒体，不编造空对象。
pub fn snapshot_for(capabilities: &[crate::contracts::ComponentCapability]) -> TileSnapshot
{
    use crate::contracts::ComponentCapability;
    let mut snapshot = TileSnapshot::default();
    if capabilities.contains(&ComponentCapability::ReadHostTime)
    {
        snapshot.host_time_unix_millis = Some(crate::tools::time::host_unix_millis());
    }
    if capabilities.contains(&ComponentCapability::ReadCurrentMedia)
    {
        snapshot.media = crate::platform::windows::music::snapshot().ok(); // 读取失败保持 None，不注入假快照。
    }
    snapshot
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
    let draw = convert(&layout.draw, palette)?;
    Ok(TileFrame { draw, actions: layout.actions, stats, rejection })
}
//! 布局求解：把规格表的 flex 参数交给 taffy，读回每个子项的盒子矩形（DIP，相对容器左上角）。
//!
//! 边界：
//! - 只做盒模型：不产生绘制指令、不做命中、不读偏好或时钟；
//! - 输入用 [`RowInput`] / [`RowChild`] 描述一行 flex 的容器与子项，尺寸由调用方从规格表与
//!   文本行高换算后传入（文本宽度仍走 `caption_width` 这类测量函数，本模块只管排布）；
//! - 输出按子项顺序排列，调用方直接喂给绘制与几何导出，避免第二套布局公式。

use taffy::prelude::{AvailableSpace, Dimension, Display, FlexDirection, LengthPercentage, Size, Style, TaffyAuto, TaffyTree, length};

use crate::native_ui::render::draw::Rect;
use crate::native_ui::render::spec::{AlignItems, Edges};

/// 一行 flex 的容器参数：宽高、内边距、间距与交叉轴对齐。
pub struct RowInput
{
    /// 容器宽（DIP）。
    pub width: f32,
    /// 容器高（DIP）。
    pub height: f32,
    /// 内边距（DIP，来自规格表 `padding`）。
    pub padding: Edges,
    /// 主轴间距（DIP，来自规格表 `gap`）。
    pub gap: f32,
    /// 交叉轴对齐（来自规格表 `align-items`）。
    pub align: AlignItems,
}

/// 一行 flex 的子项：固定宽或占满剩余（`grow`），高度由调用方给定。
pub struct RowChild
{
    /// 固定宽；`None` 表示按 `grow` 分配剩余空间。
    pub width: Option<f32>,
    /// 高度（DIP）。
    pub height: f32,
}

/// 求一行 flex 的子盒矩形；容器放不下时 `grow` 子项钳到 0 宽，不向外溢出。
pub fn flex_row(container: &RowInput, children: &[RowChild]) -> Result<Vec<Rect>, String>
{
    let mut tree: TaffyTree<()> = TaffyTree::new();
    let nodes: Result<Vec<_>, _> = children
        .iter()
        .map(|child| {
            let style = Style { size: Size { width: child.width.map_or(Dimension::AUTO, Dimension::length), height: Dimension::length(child.height) }, flex_grow: if child.width.is_none() { 1.0 } else { 0.0 }, flex_shrink: 1.0, ..Default::default() };
            tree.new_leaf(style)
        })
        .collect();
    let nodes = nodes.map_err(|error| format!("布局子项创建失败：{error}"))?;
    let root_style = Style { display: Display::Flex, flex_direction: FlexDirection::Row, align_items: align_items(&container.align), padding: taffy::geometry::Rect { left: length(container.padding.left), right: length(container.padding.right), top: length(container.padding.top), bottom: length(container.padding.bottom) }, gap: Size { width: length(container.gap), height: length(container.gap) }, size: Size { width: Dimension::length(container.width), height: Dimension::length(container.height) }, ..Default::default() };
    let root = tree.new_with_children(root_style, &nodes).map_err(|error| format!("布局容器创建失败：{error}"))?;
    tree.compute_layout(root, Size { width: AvailableSpace::Definite(container.width), height: AvailableSpace::Definite(container.height) }).map_err(|error| format!("布局求解失败：{error}"))?;
    nodes
        .iter()
        .map(|node| {
            let layout = tree.layout(*node).map_err(|error| format!("布局读取失败：{error}"))?;
            Ok(Rect::new(layout.location.x.max(0.), layout.location.y.max(0.), layout.size.width.max(0.), layout.size.height.max(0.)))
        })
        .collect()
}

/// 规格表的对齐枚举 → taffy 的交叉轴对齐；`normal` 按 `stretch` 处理（CSS 初始行为）。
fn align_items(align: &AlignItems) -> taffy::prelude::AlignItems
{
    use taffy::prelude::AlignItems as TaffyAlign;
    match align
    {
        AlignItems::Center => TaffyAlign::CENTER,
        AlignItems::Start => TaffyAlign::FLEX_START,
        AlignItems::End => TaffyAlign::FLEX_END,
        AlignItems::Baseline => TaffyAlign::BASELINE,
        AlignItems::Normal | AlignItems::Stretch | AlignItems::Other(_) => TaffyAlign::STRETCH,
    }
}

#[cfg(test)]
#[path = "layout.test.rs"]
mod tests;

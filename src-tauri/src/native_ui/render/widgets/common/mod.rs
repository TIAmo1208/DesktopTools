//! 公共绘制部件：`surface` 与 `label` 的纯函数实现，绘制与命中同源。
//!
//! 契约：
//! - 输入是（状态、样式、矩形）与测量函数，输出是 `{ commands, hits }`；不读时钟、不改全局状态、
//!   不缓存布局，同一输入必得同一输出；
//! - 调用方把 `commands` 并入统一 [`DrawList`]，脏区差分、裁剪与透明度栈继续生效；
//! - 命中区带稳定 id，由调用方映射回业务动作；部件自己不认识业务；
//! - 字号、字重、圆角、行高由主题令牌与规格表在调用处换算后传入，部件不读偏好。

use crate::native_ui::render::draw::{DrawCommand, DrawList, Rect};

mod label;
mod surface;

pub use label::{LabelStyle, caption_width, label};
pub use surface::{SurfaceState, SurfaceStyle, surface};

/// 一条待并入 DrawList 的指令：`key` 是几何导出用的清单键，`None` 表示纯装饰。
pub struct Tagged
{
    /// 清单键；`None` 表示不进几何导出。
    pub key: Option<&'static str>,
    /// 绘制指令。
    pub command: DrawCommand,
}

/// 命中区：与绘制同源、带稳定 id。
#[derive(Clone, Debug, PartialEq)]
pub struct HitArea
{
    /// 稳定 id（调用方据此映射动作，例如 `header.collapse`）。
    pub id: String,
    /// 命中矩形。
    pub rect: Rect,
    /// 指针提示。
    pub cursor: Cursor,
}

/// 指针提示。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cursor
{
    /// 默认箭头。
    Default,
    /// 手型（可点）。
    Hand,
}

/// 部件产出：绘制指令 + 命中区。
pub struct WidgetOutput
{
    /// 绘制指令（按绘制顺序）。
    pub commands: Vec<Tagged>,
    /// 命中区（与绘制同源）。
    pub hits: Vec<HitArea>,
}

impl WidgetOutput
{
    /// 把指令并入统一 DrawList；调用方仍可在同一列表上继续做裁剪与透明度栈。
    pub fn emit(&self, list: &mut DrawList)
    {
        for tagged in &self.commands
        {
            match tagged.key
            {
                Some(key) => list.push_tagged(key, tagged.command.clone()),
                None => list.push(tagged.command.clone()),
            }
        }
    }
}

#[cfg(test)]
#[path = "tests.rs"]
mod tests;

//! 文本标签：单行省略、两行末行省略；测量函数由调用方传入，部件本身不读时钟也不缓存布局。

use crate::native_ui::render::draw::{Color, DrawCommand, Rect, TextAlign};

use super::{Tagged, WidgetOutput};

/// 文本宽度测量：复用文本度量（DirectWrite，不可用时按字符估算）。
pub fn caption_width(text: &str, size: f32, weight: u16) -> f32 { super::super::text_metrics::caption_width(text, size, weight) }

/// 标签样式：字号与行高由规格表换算后传入。
pub struct LabelStyle
{
    /// 字号（PX）。
    pub size: f32,
    /// 字重。
    pub weight: u16,
    /// 文字色。
    pub color: Color,
    /// 行高（DIP）。
    pub line_height: f32,
    /// 最多行数：1 为单行，2 起按两行排版（末行省略）。
    pub max_lines: u16,
    /// 单行是否用系统省略号收尾；关闭时按矩形裁剪（与既有标题绘制一致）。
    pub ellipsis: bool,
    /// 对齐方式。
    pub align: TextAlign,
}

/// 画文本：单行走 [`DrawCommand::Caption`]（系统省略号），多行先按宽度切首行、余额交给末行省略。
///
/// `key` 只打在首行（几何导出按清单键取元素，多行不能重复同一个键）；`measure` 让单测可以用
/// 确定性宽度，生产调用传 [`caption_width`]。
pub fn label(rect: Rect, text: &str, style: &LabelStyle, key: Option<&'static str>, measure: &dyn Fn(&str, f32, u16) -> f32) -> WidgetOutput
{
    let rect = rect.normalized();
    let text = text.trim();
    let mut commands = Vec::new();
    if rect.width <= 0. || rect.height <= 0. || text.is_empty()
    {
        return WidgetOutput { commands, hits: Vec::new() };
    }
    let line = style.line_height.max(1.).min(rect.height);
    if style.max_lines <= 1
    {
        let rect = Rect::new(rect.x, rect.y, rect.width, line);
        let command = if style.ellipsis
        {
            DrawCommand::Caption { rect, text: text.to_string(), size: style.size, weight: style.weight, color: style.color, align: style.align }
        }
        else
        {
            DrawCommand::Text { rect, text: text.to_string(), size: style.size, weight: style.weight, color: style.color, align: style.align, max_lines: 1 }
        };
        commands.push(Tagged { key, command });
    }
    else
    {
        // 首行按实际宽度切分；切不下的余额进第二行，第二行仍超宽时由系统省略号收尾。
        let (first, rest) = split_first_line(text, rect.width, style.size, style.weight, measure);
        commands.push(Tagged { key, command: DrawCommand::Text { rect: Rect::new(rect.x, rect.y, rect.width, line), text: first, size: style.size, weight: style.weight, color: style.color, align: style.align, max_lines: 1 } });
        if !rest.is_empty() && rect.height >= line * 2.
        {
            commands.push(Tagged { key: None, command: DrawCommand::Caption { rect: Rect::new(rect.x, rect.y + line, rect.width, (rect.height - line).min(line)), text: rest, size: style.size, weight: style.weight, color: style.color, align: style.align } });
        }
    }
    WidgetOutput { commands, hits: Vec::new() }
}

/// 首行能放下的最长前缀（二分测量，避免逐字量）；余下部分去掉首尾空白。
fn split_first_line(text: &str, width: f32, size: f32, weight: u16, measure: &dyn Fn(&str, f32, u16) -> f32) -> (String, String)
{
    if measure(text, size, weight) <= width
    {
        return (text.to_string(), String::new());
    }
    let characters: Vec<char> = text.chars().collect();
    let (mut low, mut high, mut best) = (1usize, characters.len(), 1usize);
    while low <= high
    {
        let mid = (low + high) / 2;
        let candidate: String = characters[..mid].iter().collect();
        if measure(&candidate, size, weight) <= width
        {
            best = mid;
            low = mid + 1;
        }
        else
        {
            high = mid - 1;
        }
    }
    let first: String = characters[..best].iter().collect();
    let rest: String = characters[best..].iter().collect();
    (first.trim_end().to_string(), rest.trim_start().to_string())
}

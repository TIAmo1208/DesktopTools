//! 在序列化丢失语义标签、把非有限浮点数写成 null 前，校验原始绘制指令。
use crate::native_ui::render::draw::{DrawCommand, DrawList, Rect, StackError, validate_stacks};
use crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_TITLE;

/// 指令位置与 JSON 数组下标一致；未标注的指令不冒用相邻元素的键。
fn location(list: &DrawList, index: usize) -> String { format!("commands[{index}] key={}", list.tag_at(index).unwrap_or("<未标注>")) }

/// 已验证的前缀中，倒查尚未闭合的最内层 push（仅在报告错误时调用）。
fn open_push(commands: &[DrawCommand]) -> Option<usize>
{
    let mut closed = 0;
    for (index, command) in commands.iter().enumerate().rev()
    {
        match command
        {
            DrawCommand::PopClip | DrawCommand::PopOpacity => closed += 1,
            DrawCommand::PushClip { .. } | DrawCommand::PushOpacity { .. } if closed == 0 => return Some(index),
            DrawCommand::PushClip { .. } | DrawCommand::PushOpacity { .. } => closed -= 1,
            _ =>
            {}
        }
    }
    None
}

/// 复用正式 DrawList 的混合栈契约，只补充首个失败位置和源 push 的实测值。
fn check_stack(list: &DrawList) -> Result<(), String>
{
    let commands = list.commands();
    let mut consumed = 0;
    let Err(error) = validate_stacks(commands.iter().inspect(|_| consumed += 1))
    else
    {
        return Ok(());
    };
    let index = consumed - 1;
    let prefix = if matches!(error, StackError::LeftOpen(_)) { consumed } else { index };
    let open = open_push(&commands[..prefix]).map(|i| format!("{} {:?}", location(list, i), commands[i])).unwrap_or_else(|| "空栈".into());
    if matches!(error, StackError::LeftOpen(_))
    {
        return Err(format!("序列结束（共 {consumed} 条指令）：{error:?}，未闭合的栈顶={open}"));
    }
    Err(format!("{}：栈配对失败 {error:?}，栈顶={open}", location(list, index)))
}

/// 矩形的计算边界也必须有限，否则有限的 x 和 width 仍可能相加溢出。
fn check_rect(rect: Rect) -> Result<(), String>
{
    if ![rect.x, rect.y, rect.width, rect.height, rect.right(), rect.bottom()].into_iter().all(f32::is_finite) || rect.width < 0. || rect.height < 0.
    {
        return Err(format!("非法矩形 rect={rect:?}，right={} bottom={}", rect.right(), rect.bottom()));
    }
    Ok(())
}

fn scalar(name: &str, value: f32, dimension: bool) -> Result<(), String>
{
    if !value.is_finite() || (dimension && value < 0.)
    {
        return Err(format!("非法数值 {name}={value}"));
    }
    Ok(())
}

fn points(values: &[(f32, f32)]) -> Result<(), String>
{
    for (index, &(x, y)) in values.iter().enumerate()
    {
        if !x.is_finite() || !y.is_finite()
        {
            return Err(format!("非法顶点 points[{index}]=({x}, {y})"));
        }
    }
    Ok(())
}

/// 非滚动标题的布局盒应完整留在所有活动裁剪边内；不检查正文、图标等滚动内容。
fn check_title(rect: Rect, clips: &[Rect]) -> Result<(), String>
{
    let Some((first, rest)) = clips.split_first()
    else
    {
        return Ok(());
    };
    let (mut left, mut top, mut right, mut bottom) = (first.x, first.y, first.right(), first.bottom());
    for clip in rest
    {
        left = left.max(clip.x);
        top = top.max(clip.y);
        right = right.min(clip.right());
        bottom = bottom.min(clip.bottom());
    }
    if rect.x < left || rect.y < top || rect.right() > right || rect.bottom() > bottom
    {
        return Err(format!("标题布局盒被裁切 rect={rect:?}，有效裁剪边界 left={left} top={top} right={right} bottom={bottom}"));
    }
    Ok(())
}

pub(super) fn validate(list: &DrawList) -> Result<(), String>
{
    check_stack(list)?;
    let mut clips = Vec::new();
    for (index, command) in list.commands().iter().enumerate()
    {
        use DrawCommand::*;
        let result = (|| match command
        {
            FillRoundRect { rect, radius, .. } =>
            {
                check_rect(*rect)?;
                scalar("radius", *radius, true)
            }
            FillLinearGradient { rect, radius, angle, .. } =>
            {
                check_rect(*rect)?;
                scalar("radius", *radius, true)?;
                scalar("angle", *angle, false)
            }
            StrokeRoundRect { rect, radius, width, .. } =>
            {
                check_rect(*rect)?;
                scalar("radius", *radius, true)?;
                scalar("width", *width, true)
            }
            FillPolygon { points: p, .. } => points(p),
            FillPolygonGradient { points: p, angle, .. } =>
            {
                points(p)?;
                scalar("angle", *angle, false)
            }
            StrokePolygon { points: p, width, .. } =>
            {
                points(p)?;
                scalar("width", *width, true)
            }
            Text { rect, size, .. } | Caption { rect, size, .. } | CenteredCaption { rect, size, .. } | TabularCaption { rect, size, .. } =>
            {
                check_rect(*rect)?;
                scalar("size", *size, true)?;
                if list.tag_at(index) == Some(FRAME_HEADER_TITLE)
                {
                    check_title(*rect, &clips)?;
                }
                Ok(())
            }
            Image { rect, .. } => check_rect(*rect),
            ImageSlice { rect, source, .. } =>
            {
                check_rect(*rect)?;
                scalar("source width", source.width, true)?;
                scalar("source height", source.height, true)
            }
            PushClip { rect } =>
            {
                check_rect(*rect)?;
                clips.push(*rect);
                Ok(())
            }
            PopClip =>
            {
                clips.pop();
                Ok(())
            }
            PushOpacity { opacity } => scalar("opacity", *opacity, false),
            PopOpacity => Ok(()),
        })();
        result.map_err(|why| format!("{}：{why}", location(list, index)))?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "ui_fixture_invariants.test.rs"]
mod tests;

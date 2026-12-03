//! 单围栏选中夹具：比较实际选中描边的可见墨迹和同帧记录的成员内容框。
use crate::native_ui::render::draw::{DrawCommand, DrawList, Rect};
use crate::native_ui::render::geometry_dump::keys::{FENCE_ITEMS, FENCE_ITEM_SELECTION};
use crate::native_ui::render::workspace_scene::intersect;

/// 只检查选中夹具；不拿格子外框代替滚动内容框，也不把描边中线当可见外缘。
pub(super) fn check(list: &DrawList) -> Result<(), String>
{
    let mut grids = list.boxes().iter().filter(|(key, _, _)| key == FENCE_ITEMS);
    let (_, grid, _) = grids.next().ok_or_else(|| format!("缺少 key={FENCE_ITEMS} 内容框"))?;
    if grids.next().is_some() { return Err(format!("单围栏夹具出现多个 key={FENCE_ITEMS} 内容框")); }
    let mut clips = Vec::new();
    let mut found = false;
    for (index, command) in list.commands().iter().enumerate()
    {
        if list.tag_at(index) == Some(FENCE_ITEM_SELECTION)
        {
            found = true;
            let DrawCommand::StrokeRoundRect { rect, width, .. } = command else { return Err(format!("commands[{index}] key={FENCE_ITEM_SELECTION} 不是选中描边：{command:?}")); };
            let half = width * 0.5;
            let ink = Rect::new(rect.x - half, rect.y - half, rect.width + width, rect.height + width);
            // 未来正式路径若在内容裁剪栈内绘制，同一检查应接受被有效裁剪的边界成员。
            if let Some(visible) = clips.iter().try_fold(ink, |area, clip| intersect(area, *clip))
                && (visible.x < grid.x || visible.y < grid.y || visible.right() > grid.right() || visible.bottom() > grid.bottom())
            {
                return Err(format!("commands[{index}] key={FENCE_ITEM_SELECTION} 选中描边越过 key={FENCE_ITEMS}：中线={rect:?} 线宽={width} DIP，可见外缘={visible:?}，内容框={grid:?}"));
            }
        }
        match command
        {
            DrawCommand::PushClip { rect } => clips.push(*rect),
            DrawCommand::PopClip => { clips.pop(); },
            _ => {},
        }
    }
    if !found { return Err(format!("未绘制 key={FENCE_ITEM_SELECTION}，内容框={grid:?}")); }
    Ok(())
}

#[cfg(test)]
#[path = "fixture_selection.test.rs"]
mod tests;

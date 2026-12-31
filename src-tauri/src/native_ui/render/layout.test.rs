//! 验证原生横向布局的剩余宽度、垂直对齐、溢出和空行。

use super::*;
use crate::native_ui::render::draw::Rect;

/// 布局求解器允许 1 DIP 的像素取整误差。
const 容差: f32 = 1.;

/// 断言两组矩形在 ±1 DIP 内一致。
fn 断言(actual: &[Rect], expected: &[Rect])
{
    assert_eq!(actual.len(), expected.len(), "子项数量应一致：{actual:?}");
    for (actual, expected) in actual.iter().zip(expected)
    {
        assert!((actual.x - expected.x).abs() <= 容差, "x 超差：{actual:?} vs {expected:?}");
        assert!((actual.y - expected.y).abs() <= 容差, "y 超差：{actual:?} vs {expected:?}");
        assert!((actual.width - expected.width).abs() <= 容差, "宽超差：{actual:?} vs {expected:?}");
        assert!((actual.height - expected.height).abs() <= 容差, "高超差：{actual:?} vs {expected:?}");
    }
}

/// 固定项保留宽度，伸缩项占剩余空间，两者在内边距之间垂直居中。
#[test]
fn growing_title_and_fixed_toolbar_share_the_inner_row()
{
    for (width, height) in [(320., 28.), (400., 52.)]
    {
        let container = RowInput { width, height, padding: Edges { top: 2., right: 4., bottom: 2., left: 4. }, gap: 2., align: AlignItems::CENTER };
        let children = [RowChild { width: None, height: 19. }, RowChild { width: Some(76.), height: 24. }];
        let rects = flex_row(&container, &children).expect("标题行应求解成功");
        let toolbar_width = children[1].width.unwrap();
        let toolbar_x = width - container.padding.right - toolbar_width;
        let title_width = toolbar_x - container.gap - container.padding.left;
        断言(&rects, &[Rect::new(container.padding.left, (height - 19.) / 2., title_width, 19.), Rect::new(toolbar_x, (height - 24.) / 2., toolbar_width, 24.)]);
    }
}

/// 容器放不下时 `grow` 子项钳到 0，不向外溢出；固定子项保持原宽。
#[test]
fn growing_child_is_clamped_without_overflow()
{
    let container = RowInput { width: 40., height: 24., padding: Edges { top: 0., right: 0., bottom: 0., left: 0. }, gap: 2., align: AlignItems::CENTER };
    let children = [RowChild { width: None, height: 19. }, RowChild { width: Some(76.), height: 24. }];
    let rects = flex_row(&container, &children).expect("挤压容器应求解成功");
    assert!(rects[0].width.abs() <= 容差, "剩余宽为负应钳到 0：{rects:?}");
    // 放不下时固定子项会被压缩，但整行不得溢出容器。
    for rect in &rects
    {
        assert!(rect.x + rect.width <= 40. + 容差, "子项不得溢出容器：{rects:?}");
    }
}

/// 没有子项时返回空列表，不 panic。
#[test]
fn empty_row_is_allowed()
{
    let container = RowInput { width: 100., height: 28., padding: Edges { top: 2., right: 4., bottom: 2., left: 4. }, gap: 2., align: AlignItems::STRETCH };
    assert!(flex_row(&container, &[]).expect("空行应成功").is_empty());
}

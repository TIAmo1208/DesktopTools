//! `render::layout` 的单元测试：用规格表里的两个单元（围栏标题区、收集箱折叠态）验证求解结果。

use super::*;
use crate::native_ui::render::draw::Rect;
use crate::native_ui::render::spec::{AlignItems, Edges};

/// 允许的几何误差：与共享清单一致（位置与尺寸 ±1 DIP）。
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

/// 围栏标题区（宽 480×360，标题轨道 476×28）：标题占剩余宽、工具列 76×24，间距 2。
#[test]
fn fence_header_matches_spec()
{
    let container = RowInput { width: 476., height: 28., padding: Edges { top: 2., right: 4., bottom: 2., left: 4. }, gap: 2., align: AlignItems::Center };
    let children = [RowChild { width: None, height: 19. }, RowChild { width: Some(76.), height: 24. }];
    let rects = flex_row(&container, &children).expect("围栏标题应求解成功");
    // 规格表（相对格子外框）：标题 6, 6.5, 390×19；工具列 398, 4, 76×24。
    // 容器是标题轨道（2, 2），所以相对轨道要各减 2。
    断言(&rects, &[Rect::new(4., 4.5, 390., 19.), Rect::new(396., 2., 76., 24.)]);
}

/// 收集箱折叠态（标题轨道 416×52）：标题占剩余宽、工具列 76×24，垂直居中。
#[test]
fn collect_box_folded_header_matches_spec()
{
    let container = RowInput { width: 416., height: 52., padding: Edges { top: 2., right: 4., bottom: 2., left: 4. }, gap: 2., align: AlignItems::Center };
    let children = [RowChild { width: None, height: 19. }, RowChild { width: Some(76.), height: 24. }];
    let rects = flex_row(&container, &children).expect("收集箱折叠标题应求解成功");
    // 规格表（相对格子外框）：标题 6, 18.5, 330×19；工具列 338, 16, 76×24；轨道在 (2, 2)。
    断言(&rects, &[Rect::new(4., 16.5, 330., 19.), Rect::new(336., 14., 76., 24.)]);
}

/// 容器放不下时 `grow` 子项钳到 0，不向外溢出；固定子项保持原宽。
#[test]
fn growing_child_is_clamped_without_overflow()
{
    let container = RowInput { width: 40., height: 24., padding: Edges { top: 0., right: 0., bottom: 0., left: 0. }, gap: 2., align: AlignItems::Center };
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
    let container = RowInput { width: 100., height: 28., padding: Edges { top: 2., right: 4., bottom: 2., left: 4. }, gap: 2., align: AlignItems::Normal };
    assert!(flex_row(&container, &[]).expect("空行应成功").is_empty());
}

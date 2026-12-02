//! `widgets::common` 的单元测试：直接断言部件输出的矩形、颜色与命中区。
//!
//! 测量函数在单测里给定（每字符 10 DIP），不依赖 DirectWrite，结果稳定。

use crate::native_ui::render::draw::{Color, DrawCommand, DrawList, Rect, TextAlign};

use super::*;

/// 单测用的确定性测量：每个字符 10 DIP 宽。
fn 每字十像素(text: &str, _size: f32, _weight: u16) -> f32 { text.chars().count() as f32 * 10. }

/// 单行标签样式。
fn 单行样式() -> LabelStyle { LabelStyle { size: 13., weight: 650, color: Color::rgba(232, 239, 240, 255), line_height: 19., max_lines: 1, ellipsis: true, align: TextAlign::Start } }

/// 表面：填充矩形、圆角与命中区都和输入一致；纯装饰不产生命中。
#[test]
fn surface_matches_rect_and_hit()
{
    let rect = Rect::new(10., 20., 24., 24.);
    let style = SurfaceStyle::new(Color::rgba(255, 255, 255, 16), 3.).interactive();
    let output = surface(rect, SurfaceState::Normal, &style, "header.collapse");
    assert_eq!(output.commands.len(), 1);
    match &output.commands[0].command
    {
        DrawCommand::FillRoundRect { rect: drawn, radius, color } =>
        {
            assert_eq!(*drawn, rect, "填充矩形应与输入一致");
            assert_eq!(*radius, 3.0);
            assert_eq!(*color, Color::rgba(255, 255, 255, 16));
        }
        other => panic!("应输出圆角填充，实际 {other:?}"),
    }
    assert_eq!(output.hits.len(), 1);
    assert_eq!(output.hits[0].id, "header.collapse");
    assert_eq!(output.hits[0].rect, rect);
    assert_eq!(output.hits[0].cursor, Cursor::Hand);
}

/// 状态只换底色，不改几何；按下 > 悬停 > 常态逐级回退。
#[test]
fn surface_state_changes_fill_only()
{
    let rect = Rect::new(0., 0., 10., 10.);
    let normal = Color::rgba(1, 1, 1, 255);
    let hover = Color::rgba(2, 2, 2, 255);
    let mut style = SurfaceStyle::new(normal, 0.);
    style.hover = Some(hover);
    let fill = |state| match &surface(rect, state, &style, "x").commands[0].command
    {
        DrawCommand::FillRoundRect { color, .. } => *color,
        other => panic!("应输出圆角填充，实际 {other:?}"),
    };
    assert_eq!(fill(SurfaceState::Normal), normal);
    assert_eq!(fill(SurfaceState::Hover), hover);
    assert_eq!(fill(SurfaceState::Pressed), hover, "没有按下色时回退到悬停色");
    for state in [SurfaceState::Normal, SurfaceState::Hover, SurfaceState::Pressed]
    {
        assert_eq!(surface(rect, state, &style, "x").hits.len(), 0, "非交互表面不产生命中区");
    }
}

/// 空矩形不产出指令与命中区。
#[test]
fn surface_skips_empty_rect()
{
    let style = SurfaceStyle::new(Color::rgba(1, 1, 1, 255), 2.).interactive();
    let output = surface(Rect::new(0., 0., 0., 12.), SurfaceState::Normal, &style, "x");
    assert!(output.commands.is_empty());
    assert!(output.hits.is_empty());
}

/// 单行标签：一条省略指令，矩形就是传入矩形，清单键只打在这一行。
#[test]
fn label_single_line_keeps_rect()
{
    let rect = Rect::new(6., 6.5, 382., 19.);
    let output = label(rect, "标题", &单行样式(), Some("frame.header.title"), &每字十像素);
    assert_eq!(output.commands.len(), 1);
    assert_eq!(output.commands[0].key, Some("frame.header.title"));
    match &output.commands[0].command
    {
        DrawCommand::Caption { rect: drawn, text, size, weight, .. } =>
        {
            assert_eq!(*drawn, rect);
            assert_eq!(text, "标题");
            assert_eq!((*size, *weight), (13.0, 650));
        }
        other => panic!("单行应输出省略指令，实际 {other:?}"),
    }
    assert!(output.hits.is_empty(), "文本不参与命中");
}

/// 关闭省略时单行按矩形裁剪（与既有标题绘制一致，不改变现状）。
#[test]
fn label_single_line_without_ellipsis_uses_text()
{
    let mut style = 单行样式();
    style.ellipsis = false;
    let output = label(Rect::new(0., 0., 40., 19.), "很长的标题", &style, None, &每字十像素);
    assert_eq!(output.commands.len(), 1);
    assert!(matches!(output.commands[0].command, DrawCommand::Text { max_lines: 1, .. }), "关闭省略应输出文本裁剪指令");
}

/// 两行标签：首行按宽度切分，末行在第二行起点、高度为剩余行高。
#[test]
fn label_two_lines_split_and_ellipsis()
{
    let mut style = 单行样式();
    style.max_lines = 2;
    let rect = Rect::new(0., 0., 50., 38.);
    let output = label(rect, "abcdefghij", &style, Some("k"), &每字十像素);
    assert_eq!(output.commands.len(), 2);
    match (&output.commands[0].command, &output.commands[1].command)
    {
        (DrawCommand::Text { rect: first, text, max_lines, .. }, DrawCommand::Caption { rect: second, text: rest, .. }) =>
        {
            assert_eq!(*first, Rect::new(0., 0., 50., 19.));
            assert_eq!(text, "abcde");
            assert_eq!(*max_lines, 1);
            assert_eq!(*second, Rect::new(0., 19., 50., 19.));
            assert_eq!(rest, "fghij");
        }
        other => panic!("两行应输出文本 + 省略，实际 {other:?}"),
    }
    assert_eq!(output.commands[0].key, Some("k"));
    assert_eq!(output.commands[1].key, None, "末行不重复清单键");
}

/// 宽度足够时两行样式也只出一行，且不溢出矩形。
#[test]
fn label_two_lines_falls_back_to_one()
{
    let mut style = 单行样式();
    style.max_lines = 2;
    let output = label(Rect::new(0., 0., 200., 38.), "短标题", &style, None, &每字十像素);
    assert_eq!(output.commands.len(), 1);
    // 高度不足两行时也只画首行。
    let squashed = label(Rect::new(0., 0., 50., 19.), "abcdefghij", &style, None, &每字十像素);
    assert_eq!(squashed.commands.len(), 1);
}

/// 空文本与空矩形都不产出指令。
#[test]
fn label_skips_empty_input()
{
    assert!(label(Rect::new(0., 0., 10., 10.), "   ", &单行样式(), None, &每字十像素).commands.is_empty());
    assert!(label(Rect::new(0., 0., 0., 10.), "标题", &单行样式(), None, &每字十像素).commands.is_empty());
}

/// 产出并入 DrawList 后标签生效，顺序与产出一致。
#[test]
fn emit_keeps_tags_and_order()
{
    let mut list = DrawList::default();
    let mut style = 单行样式();
    style.max_lines = 2;
    let output = label(Rect::new(0., 0., 50., 38.), "abcdefghij", &style, Some("frame.header.title"), &每字十像素);
    output.emit(&mut list);
    assert_eq!(list.len(), 2);
    assert_eq!(list.tag_at(0), Some("frame.header.title"));
    assert_eq!(list.tag_at(1), None);
    assert!(list.is_balanced(), "标签与指令成对，栈应平衡");
}

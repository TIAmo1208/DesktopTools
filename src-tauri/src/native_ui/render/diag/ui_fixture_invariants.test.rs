//! 直接注入畸形指令，不依赖布局、COM、窗口或图形设备。
use super::*;
use crate::native_ui::render::draw::{Color, TextAlign};
use crate::native_ui::render::geometry_dump::keys::{FENCE_ITEM_NAME, FRAME_HEADER, FRAME_VIEWPORT};

fn caption(rect: Rect) -> DrawCommand { DrawCommand::Caption { rect, text: "标题".into(), size: 12., weight: 400, color: Color(0xff), align: TextAlign::Start } }

#[test]
fn wrong_pop_and_unclosed_push_name_the_offending_commands()
{
    use DrawCommand::*;
    let mut list = DrawList::new();
    list.push_tagged(FRAME_HEADER, PopOpacity);
    let error = validate(&list).unwrap_err();
    assert!(error.contains("commands[0] key=frame.header") && error.contains("UnmatchedPop(Opacity)") && error.contains("空栈"), "{error}");

    let mut list = DrawList::new();
    list.push_tagged(FRAME_VIEWPORT, PushClip { rect: Rect::new(5., 6., 30., 40.) });
    list.push_tagged(FRAME_HEADER, PushOpacity { opacity: 0.25 });
    list.push(PopOpacity);
    let error = validate(&list).unwrap_err();
    assert!(error.contains("LeftOpen(Clip)") && error.contains("commands[0] key=frame.viewport") && error.contains("width: 30"), "{error}");
    list.push_tagged(FRAME_HEADER, PopOpacity);
    let error = validate(&list).unwrap_err();
    assert!(error.contains("commands[3] key=frame.header") && error.contains("Crossed(Clip, Opacity)") && error.contains("commands[0] key=frame.viewport"), "{error}");
}

#[test]
fn invalid_geometry_identifies_field_value_key_and_index()
{
    use DrawCommand::*;
    let rect = Rect::new(0., 0., 32., 12.);
    for (command, measured) in [(caption(Rect::new(0., 0., -1., 12.)), "width: -1"), (caption(Rect::new(f32::INFINITY, 0., 32., 12.)), "x: inf"), (caption(Rect::new(f32::MAX, 0., f32::MAX, 12.)), "right=inf"), (StrokePolygon { points: vec![(0., 1.), (f32::NAN, -2.)], width: 1., color: Color(0) }, "points[1]=(NaN, -2)"), (StrokeRoundRect { rect, radius: 1., width: -3., color: Color(0) }, "width=-3"), (FillRoundRect { rect, radius: -4., color: Color(0) }, "radius=-4"), (FillLinearGradient { rect, radius: 0., from: Color(0), to: Color(0), angle: f32::NEG_INFINITY }, "angle=-inf"), (Text { rect, text: "字".into(), size: -2., weight: 400, color: Color(0), align: TextAlign::Start, max_lines: 1 }, "size=-2")]
    {
        let mut list = DrawList::new();
        list.push(caption(rect));
        list.push_tagged(FRAME_HEADER_TITLE, command);
        let error = validate(&list).unwrap_err();
        assert!(error.contains("commands[1] key=frame.header.title") && error.contains(measured), "{error}");
    }
}

#[test]
fn title_uses_active_clip_intersection_but_scrolled_text_may_cross_it()
{
    use DrawCommand::*;
    let mut list = DrawList::new();
    let outer = Rect::new(-4., 8., 104., 40.);
    let inner = Rect::new(10., -4., 110., 80.);
    list.push(PushClip { rect: outer });
    list.push(PushOpacity { opacity: 0.8 });
    list.push(PushClip { rect: inner });
    list.push_tagged(FENCE_ITEM_NAME, caption(inner)); // 滚动行超出外层上边界是合法的。
    list.push_tagged(FRAME_HEADER_TITLE, caption(Rect::new(10., 8., 90., 40.))); // 四边恰好贴合。
    let mut broken = list.clone();
    broken.push_tagged(FRAME_HEADER_TITLE, caption(Rect::new(10., 7., 90., 40.)));
    for cmd in [PopClip, PopOpacity, PopClip]
    {
        broken.push(cmd);
    }
    let error = validate(&broken).unwrap_err();
    assert!(error.contains("commands[5] key=frame.header.title") && error.contains("y: 7") && error.contains("left=10 top=8 right=100 bottom=48"), "{error}");
    list.push(PopClip);
    list.push_tagged(FRAME_HEADER_TITLE, caption(outer)); // 内层已弹出，左边界重新生效。
    list.push(PopOpacity);
    list.push(PopClip);
    list.push_tagged(FRAME_HEADER_TITLE, caption(inner)); // 无活动裁剪时不沿用旧边界。
    validate(&list).unwrap();
}

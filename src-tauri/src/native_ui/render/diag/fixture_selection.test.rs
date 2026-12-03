//! 既测正式夹具的首两项，也用真实滚动成员测边缘；合成笔画单独区分中线和外缘。
use super::*;
use crate::contracts::WorkspaceRect;
use crate::native_ui::render::draw::Color;
use crate::native_ui::render::geometry_dump::{MONITOR, draw_fixture_screen, fixture_preferences, fixture_snapshot, host_geometry};
use crate::native_ui::render::workspace_scene::draw_with_focus_content_thumbs_plugins_selected;

#[test]
fn contract_selects_first_two_members_without_changing_the_normal_frame()
{
    let prefs = fixture_preferences("dark");
    let (list, _) = draw_fixture_screen("fence", "选中", 480, 360, &prefs, host_geometry(1.25)).unwrap();
    let (normal, _) = draw_fixture_screen("fence", "展开", 480, 360, &prefs, host_geometry(1.25)).unwrap();
    assert!(list.commands().starts_with(normal.commands()));
    assert_eq!(list.commands().len(), normal.commands().len() + 2);
    for i in normal.commands().len()..list.commands().len() { assert_eq!(list.tag_at(i), Some(FENCE_ITEM_SELECTION)); }
    check(&list).unwrap();
}

#[test]
fn partially_visible_selected_member_exposes_unclipped_production_stroke()
{
    let prefs = fixture_preferences("dark");
    let mut snapshot = fixture_snapshot("fence", "展开", WorkspaceRect { left: 0., top: 0., width: 480., height: 360. });
    // 首行只露出一部分；选择第三项，与契约默认选中两项的场景隔离。
    snapshot.fences[0].scroll_top = 16.;
    let selected = &snapshot.fences[0].members[2..3];
    let list = draw_with_focus_content_thumbs_plugins_selected(&snapshot, &prefs, MONITOR, host_geometry(1.), None, None, None, None, selected, None);
    let error = check(&list).expect_err("当前正式路径在滚动裁剪出栈后绘制了完整选中框");
    assert!(error.contains(FENCE_ITEM_SELECTION) && error.contains("线宽=2 DIP") && error.contains(FENCE_ITEMS), "{error}");
}

#[test]
fn stroke_center_inside_does_not_excuse_visible_overflow_but_effective_clip_does()
{
    let grid = Rect::new(0., 0., 40., 30.);
    let stroke = DrawCommand::StrokeRoundRect { rect: Rect::new(0.5, 1., 20., 12.), radius: 2., width: 2., color: Color(0xffffffff) };
    for clipped in [false, true]
    {
        let mut list = DrawList::new();
        list.note_box(FENCE_ITEMS, grid);
        if clipped { list.push(DrawCommand::PushClip { rect: grid }); }
        list.push_tagged(FENCE_ITEM_SELECTION, stroke.clone());
        if clipped { list.push(DrawCommand::PopClip); }
        assert_eq!(check(&list).is_ok(), clipped);
    }
}

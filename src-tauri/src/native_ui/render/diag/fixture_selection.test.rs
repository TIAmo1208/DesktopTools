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
    let start = normal.commands().len();
    let tail = &list.commands()[start..];
    let [DrawCommand::PushClip { rect }, DrawCommand::StrokeRoundRect { .. }, DrawCommand::StrokeRoundRect { .. }, DrawCommand::PopClip] = tail else { panic!("两条描边应共享成对内容裁剪") };
    let grid = list.boxes().iter().find(|(tag, _, _)| *tag == FENCE_ITEMS).unwrap().1;
    assert_eq!(*rect, grid);
    for i in start + 1..start + 3 { assert_eq!(list.tag_at(i), Some(FENCE_ITEM_SELECTION)); }
    check(&list).unwrap();
}

#[test]
fn partially_visible_selected_member_uses_the_production_content_clip()
{
    let prefs = fixture_preferences("dark");
    let mut snapshot = fixture_snapshot("fence", "展开", WorkspaceRect { left: 0., top: 0., width: 480., height: 360. });
    // 首行只露出一部分；选择第三项，与契约默认选中两项的场景隔离。
    snapshot.fences[0].scroll_top = 16.;
    let selected = &snapshot.fences[0].members[2..3];
    let list = draw_with_focus_content_thumbs_plugins_selected(&snapshot, &prefs, MONITOR, host_geometry(1.), None, None, None, None, selected, None, &mut Default::default(), std::time::Instant::now());
    let grid = list.boxes().iter().find(|(tag, _, _)| *tag == FENCE_ITEMS).unwrap().1;
    let index = (0..list.len()).find(|i| list.tag_at(*i) == Some(FENCE_ITEM_SELECTION)).unwrap();
    assert!(matches!(list.commands()[index - 1], DrawCommand::PushClip { rect } if rect == grid));
    assert!(matches!(list.commands()[index + 1], DrawCommand::PopClip));
    check(&list).expect("正式描边必须共享内容裁剪");

    let mut unclipped = DrawList::new();
    unclipped.note_box(FENCE_ITEMS, grid);
    unclipped.push_tagged(FENCE_ITEM_SELECTION, list.commands()[index].clone());
    assert!(check(&unclipped).is_err(), "同一笔画失去内容裁剪时必须失败");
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

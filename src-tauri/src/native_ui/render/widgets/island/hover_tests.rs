use super::*;
fn measure(s: &str, n: f32) -> Result<f32> { Ok(s.chars().count() as f32 * n) }
#[test]
fn longest_visible_detail_sets_width_until_removed_and_all_anchors_fit()
{
    let input = CapsuleInput { messages: MessageInput { count: 1, text: Some("消息".into()) }, plugins: (0..17).map(|i| format!("卡片{i}")).collect(), ..Default::default() };
    let mut h = Hover::new(input, vec![("消息".into(), "长".repeat(200), "10:52".into())], "".into(), "".into());
    h.refresh(false, measure).unwrap();
    assert_eq!(h.width, 392.);
    assert_eq!(h.anchors.len(), 18);
    let r = Rect::new(12., 17., h.width, h.height());
    for i in 0..18
    {
        let a = h.anchor_rect(r, i);
        assert!(a.right() <= r.right() - 12. && a.bottom() < r.bottom());
        assert_eq!(h.hit(r, a.x + 14., a.y + 14.), Hit::Anchor(i));
    }
    h.selected = Some(17);
    assert_eq!(h.width, 392.);
    h.enter();
    assert_eq!(h.selected, Some(0));
    assert!(h.act(Hit::Dismiss(0)));
    h.input.plugins.truncate(2);
    h.refresh(false, measure).unwrap();
    assert!(h.width < 392.);
    assert_eq!(h.anchors.len(), 2);
    assert!(matches!(h.anchors[h.selected.unwrap()], AnchorKind::Plugin(_)));
}
#[test]
fn music_controls_do_not_share_capsule_expansion_and_disabled_controls_stay_inert()
{
    let input = CapsuleInput { music: MusicInput { session: true, playing: true, title: Some("歌名".into()), ..Default::default() }, ..Default::default() };
    let mut h = Hover::new(input, vec![], "艺人".into(), "播放器".into());
    h.refresh(false, measure).unwrap();
    let r = Rect::new(0., 0., h.width, h.height());
    for (i, action) in [Hit::Disabled, Hit::TogglePlayback, Hit::Disabled].into_iter().enumerate()
    {
        let b = h.control(r, i, true);
        assert_eq!(h.hit(r, b.x + 2., b.y + 2.), action);
        assert_eq!(h.act(action), action == Hit::TogglePlayback);
    }
    assert!(!h.input.music.playing);
    assert_eq!(h.hit(r, r.x + 4., r.y + r.height / 2.), Hit::Body);
}
#[test]
fn hover_measures_reading_anchors_before_transition_without_extending_capsule()
{
    let input = CapsuleInput { messages: MessageInput { count: 1, text: None }, ..Default::default() };
    let mut hover = Hover::new(input, vec![("来源".into(), "长消息".repeat(20), String::new())], String::new(), String::new());
    hover.capsule_messages = Some(MessageInput::default());
    let capsule = hover.refresh(false, measure).unwrap();
    let empty = Hover::new(CapsuleInput::default(), vec![], String::new(), String::new()).refresh(false, measure).unwrap();
    assert_eq!(capsule.length, empty.length, "胶囊不复活过期锚点");
    assert_eq!(hover.anchors, [AnchorKind::Messages]);
    let width = hover.width;
    assert_eq!(width, 392., "进入前已算到消息自然宽");
    hover.enter();
    assert_eq!(hover.width, width, "切态不重新撑宽");
}

#[test]
fn saved_font_size_changes_capsule_measurement_and_hover_text()
{
    let input = CapsuleInput { clock: "13:21".into(), ..Default::default() };
    let mut hover = Hover::new(input, vec![], String::new(), String::new());
    let before = hover.refresh(false, measure).unwrap().length;
    hover.font_size = 18.;
    assert!(hover.refresh(false, measure).unwrap().length > before);
    let card = Rect::new(0., 0., hover.width, hover.height());
    let mut list = DrawList::new();
    hover.paint(&mut list, card, Color(0xffffffff), Color(0x000000ff), 1.);
    assert!(list.commands().iter().any(|cmd| matches!(cmd, DrawCommand::Caption { text, size, .. } if text == "13:21" && *size == 18.)));
}

#[test]
fn notice_text_is_centered_in_the_close_button_rail()
{
    let input = CapsuleInput { messages: MessageInput { count: 1, text: Some("消息".into()) }, ..Default::default() };
    let mut hover = Hover::new(input, vec![("来源".into(), "正文".into(), "10:00".into())], String::new(), String::new());
    hover.refresh(false, measure).unwrap();
    let card = Rect::new(0., 0., hover.width, hover.height());
    let rail = hover.control(card, 0, false);
    let mut list = DrawList::new();
    hover.paint(&mut list, card, Color(0xffffffff), Color(0x000000ff), 1.);
    let rect = list.commands().iter().find_map(|cmd| match cmd {
        DrawCommand::Caption { rect, text, .. } if text.contains("正文") => Some(*rect),
        _ => None,
    }).unwrap();
    assert!(rect.y > rail.y && rect.bottom() < rail.bottom());
    assert_eq!(rect.y + rect.height / 2., rail.y + rail.height / 2.);
}

#[test]
fn every_move_does_not_extend_hover_entry_or_leave_deadline()
{
    let mut state = HoverState::new();
    state.pointer_enter(100);
    state.pointer_enter(270);
    assert!(state.tick(279).is_none());
    assert!(state.tick(280).is_some());
    state.pointer_leave(400);
    state.pointer_enter(550);
    assert!(state.tick(600).is_none());
    state.pointer_leave(700);
    state.pointer_leave(850);
    assert!(state.tick(880).is_some());
}

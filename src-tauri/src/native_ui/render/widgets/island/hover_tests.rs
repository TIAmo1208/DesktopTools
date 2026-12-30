use super::*;
fn measure(s: &str, n: f32) -> Result<f32> { Ok(s.chars().count() as f32 * n) }
#[test]
fn longest_visible_detail_sets_width_until_removed_and_all_anchors_fit()
{
    let input = CapsuleInput { messages: MessageInput { count: 1, text: Some("消息".into()) }, plugins: (0..17).map(|i| format!("卡片{i}")).collect(), ..Default::default() };
    let mut h = Hover::new(input, vec![("消息".into(), "长".repeat(200), "10:52".into())], Vec::new(), "".into(), "".into());
    h.refresh(false, measure).unwrap();
    assert_eq!(h.width, 392.);
    assert_eq!(h.anchors.len(), 18);
    let r = Rect::new(12., 17., h.width, h.height());
    assert_eq!(h.anchor_rect(r, 1).x - h.anchor_rect(r, 0).right(), 12.);
    assert_eq!(h.anchor_rect(r, 8).y - h.anchor_rect(r, 0).bottom(), 12., "336 DIP 的锚点轨最多放八枚");
    assert_eq!(r.y + h.detail_y() - h.anchor_rect(r, 17).bottom(), 8.);
    for i in 0..18
    {
        let a = h.anchor_rect(r, i);
        assert!(a.right() <= r.right() - 12. && a.bottom() < r.bottom());
        assert_eq!(h.hit(r, a.x + 14., a.y + 14.), Hit::Anchor(i));
    }
    h.receiving = Some(true);
    assert_eq!(h.hit(r, r.x + 26., r.y + 26.), Hit::Body, "投放提示不是第一个锚点");
    let shifted = h.anchor_rect(r, 1);
    assert_eq!(h.hit(r, shifted.x + 14., shifted.y + 14.), Hit::Anchor(0));
    h.receiving = None;
    h.selected = Some(17);
    assert_eq!(h.width, 392.);
    h.enter();
    assert_eq!(h.selected, Some(0));
    h.notices.clear();
    h.input.messages = MessageInput::default();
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
    let mut h = Hover::new(input, vec![], Vec::new(), "艺人".into(), "播放器".into());
    h.refresh(false, measure).unwrap();
    let r = Rect::new(0., 0., h.width, h.height());
    for (i, action) in [Hit::Disabled, Hit::TogglePlayback, Hit::Disabled].into_iter().enumerate()
    {
        let b = h.control(r, i, true);
        assert_eq!(h.hit(r, b.x + 2., b.y + 2.), action);
    }
    assert!(h.input.music.playing, "悬停命中只返回动作，播放态由 live_input 动作回调修改");
    assert_eq!(h.hit(r, r.x + 4., r.y + r.height / 2.), Hit::Body);
}
#[test]
fn hover_measures_reading_anchors_before_transition_without_extending_capsule()
{
    let input = CapsuleInput { messages: MessageInput { count: 1, text: None }, ..Default::default() };
    let mut hover = Hover::new(input, vec![("来源".into(), "长消息".repeat(20), String::new())], Vec::new(), String::new(), String::new());
    hover.capsule_messages = Some(MessageInput::default());
    let capsule = hover.refresh(false, measure).unwrap();
    let empty = Hover::new(CapsuleInput::default(), vec![], Vec::new(), String::new(), String::new()).refresh(false, measure).unwrap();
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
    let mut hover = Hover::new(input, vec![], Vec::new(), String::new(), String::new());
    let before = hover.refresh(false, measure).unwrap().length;
    hover.font_size = 18.;
    assert!(hover.refresh(false, measure).unwrap().length > before);
    let card = Rect::new(0., 0., hover.width, hover.height());
    let mut list = DrawList::new();
    hover.paint(&mut list, card, Color(0xffffffff), Color(0x000000ff), Color(0xff7f00ff), 1.);
    assert!(list.commands().iter().any(|cmd| matches!(cmd, DrawCommand::Caption { text, size, .. } if text == "13:21" && *size == 18.)));
}

#[test]
fn notice_text_is_centered_in_the_close_button_rail()
{
    let input = CapsuleInput { messages: MessageInput { count: 1, text: Some("消息".into()) }, ..Default::default() };
    let mut hover = Hover::new(input, vec![("来源".into(), "正文".into(), "10:00".into())], vec![NoticeGlyph::Type(notice_glyph::SUCCESS)], String::new(), String::new());
    hover.refresh(false, measure).unwrap();
    let card = Rect::new(0., 0., hover.width, hover.height());
    let rail = hover.control(card, 0, false);
    let mut list = DrawList::new();
    hover.paint(&mut list, card, Color(0xffffffff), Color(0x000000ff), Color(0xff7f00ff), 1.);
    let rect = list
        .commands()
        .iter()
        .find_map(|cmd| match cmd
        {
            DrawCommand::Caption { rect, text, .. } if text.contains("正文") => Some(*rect),
            _ => None,
        })
        .unwrap();
    let icon = list
        .commands()
        .iter()
        .find_map(|cmd| match cmd
        {
            DrawCommand::Image { rect, .. } if rect.y >= rail.y && rect.x < rail.x => Some(*rect),
            _ => None,
        })
        .unwrap();
    assert_eq!((icon.width, rect.x - icon.right()), (26., 8.));
    assert_eq!(icon.y + icon.height / 2., rail.y + rail.height / 2.);
    assert!(rect.y > rail.y && rect.bottom() < rail.bottom());
    assert_eq!(rect.y + rect.height / 2., rail.y + rail.height / 2.);
    hover.notice_glyphs.clear();
    hover.refresh(false, measure).unwrap();
    let mut plain = DrawList::new();
    hover.paint(&mut plain, card, Color(0xffffffff), Color(0x000000ff), Color(0xff7f00ff), 1.);
    let anchor = hover.anchor_rect(card, 0);
    assert!(plain.commands().iter().any(|cmd| matches!(cmd, DrawCommand::StrokeRoundRect { rect:r,width,.. } if *width == 2. && r.x == anchor.x - 1. && r.width == anchor.width + 2.)));
    assert!(plain.commands().iter().any(|cmd| matches!(cmd, DrawCommand::Caption { rect:r,text,.. } if text.contains("正文") && r.x == icon.x)), "没有图标时不保留空列");
}

#[test]
fn hovered_notice_scrolls_only_its_body_and_close_tracks_press()
{
    let input = CapsuleInput { messages: MessageInput { count: 1, text: None }, ..Default::default() };
    let mut h = Hover::new(input, vec![("来源".into(), "长".repeat(80), "10:01".into())], vec![], String::new(), String::new());
    h.refresh(false, measure).unwrap();
    let card = Rect::new(0., 0., h.width, h.height());
    let body = h.notice_body(card, 0);
    let rail = h.control(card, 0, false);
    let over = Some((body.x + 1., body.y + 1.));
    let close = Some((rail.x + 1., rail.y + 1.));
    let ink = Color(0xffffffff);
    let paint = |h: &Hover| {
        let mut l = DrawList::new();
        h.paint(&mut l, card, ink, Color(0), ink, 1.);
        l
    };
    h.sample_pointer(card, over, None, 0, true);
    assert!(h.sample_pointer(card, over, None, 500, true));
    let l = paint(&h);
    assert!(l.commands().iter().any(|c| matches!(c,DrawCommand::PushClip{rect} if *rect==body)));
    assert!(l.commands().iter().any(|c| matches!(c,DrawCommand::Caption{rect,text,..} if text.contains('长') && rect.x<body.x)));
    assert!(h.sample_pointer(card, over, None, 501, false));
    assert!(!h.sample_pointer(card, over, None, 900, false));
    for (down, alpha) in [(None, 0.12), (Some(Hit::Dismiss(0)), 0.18)]
    {
        assert!(h.sample_pointer(card, close, down, 901, true));
        assert!(paint(&h).commands().iter().any(|c| matches!(c,DrawCommand::FillRoundRect{rect,color,..} if *rect==rail && *color==ink.with_alpha(alpha))));
        assert!(!h.sample_pointer(card, close, down, 950, true));
    }
    assert!(h.sample_pointer(card, None, None, 960, true));
    assert_eq!(h.hit(card, rail.x + 1., rail.y + 1.), Hit::Dismiss(0));
}

#[test]
fn hover_loading_row_changes_pixels_between_spin_steps()
{
    let input = CapsuleInput { messages: MessageInput { count: 1, text: None }, ..Default::default() };
    let mut hover = Hover::new(input, vec![("来源".into(), "加载中".into(), String::new())], vec![NoticeGlyph::Type(notice_glyph::LOADING)], String::new(), String::new());
    hover.refresh(false, measure).unwrap();
    let card = Rect::new(0., 0., hover.width, hover.height());
    let mut images = |step| {
        hover.loading_step = step;
        let mut list = DrawList::new();
        hover.paint(&mut list, card, Color(0xffffffff), Color(0x000000ff), Color(0xff7f00ff), 1.);
        list.commands()
            .iter()
            .filter_map(|cmd| match cmd
            {
                DrawCommand::Image { image, .. } => Some(image.pixels().to_vec()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let first = images(0);
    let next = images(1);
    assert_eq!(first.len(), 3, "消息锚点、行图标、关闭键");
    assert_eq!(first[0], next[0]);
    assert!(first[1] != next[1], "换档必须改变加载行的像素");
    assert_eq!(first[2], next[2]);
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

/// 悬停大字号：音乐三行盒按 18/17/16 + 3 增长，消息正文行盒 24 居中于固定 28 按钮轨，副行与时间同角色。
#[test]
fn larger_hover_uses_additive_role_line_boxes_and_capsule_roles()
{
    let music = CapsuleInput { music: MusicInput { session: true, playing: true, title: Some("歌名".into()), ..Default::default() }, ..Default::default() };
    let mut hover = Hover::new(music, vec![], Vec::new(), "艺人".into(), "播放器".into());
    hover.font_size = 18.;
    let capsule = hover.refresh(false, measure).unwrap();
    assert_eq!(capsule.role_sizes(), (16., 17.), "音乐胶囊正文为标准 −2、计数为标准 −1");
    let detail_y = hover.detail_y();
    assert!((hover.height() - (detail_y + 60. + PAD)).abs() < 0.01, "音乐三行 21+20+19 超过原 48 封面最小高");
    let card = Rect::new(0., 0., hover.width, hover.height());
    let mut list = DrawList::new();
    hover.paint(&mut list, card, Color(0xffffffff), Color(0x000000ff), Color(0xff7f00ff), 1.);
    let rows: Vec<_> = list
        .commands()
        .iter()
        .filter_map(|cmd| match cmd
        {
            DrawCommand::Caption { rect, text, size, .. } if text == "歌名" || text == "艺人" || text == "播放器" => Some((text.as_str(), *rect, *size)),
            _ => None,
        })
        .collect();
    assert_eq!(rows.len(), 3, "曲名/艺人/来源三行：{rows:?}");
    let mut ordered = rows.clone();
    ordered.sort_by(|a, b| a.1.y.total_cmp(&b.1.y));
    assert_eq!(ordered.iter().map(|row| (row.0, row.2, row.1.height)).collect::<Vec<_>>(), [("歌名", 18., 21.), ("艺人", 17., 20.), ("播放器", 16., 19.)]);
    for pair in ordered.windows(2)
    {
        assert!(pair[0].1.bottom() <= pair[1].1.y + 0.01, "三行盒不相交：{pair:?}");
    }
    // 消息选中：正文与时间分别用 18 / 16 角色，正文行盒 24 在 28 按钮轨内垂直居中。
    let messages = CapsuleInput { messages: MessageInput { count: 1, text: Some("消息".into()) }, ..Default::default() };
    let mut hover = Hover::new(messages, vec![("来源".into(), "正文".into(), "10:52".into())], vec![NoticeGlyph::Bell], String::new(), String::new());
    hover.font_size = 18.;
    let capsule = hover.refresh(false, measure).unwrap();
    assert_eq!(capsule.role_sizes(), (18., 17.));
    let card = Rect::new(0., 0., hover.width, hover.height());
    let rail = hover.control(card, 0, false);
    let body = hover.notice_body(card, 0);
    assert_eq!(body.height, 24.);
    assert!((body.y + body.height / 2. - (rail.y + rail.height / 2.)).abs() < 0.01);
    let mut list = DrawList::new();
    hover.paint(&mut list, card, Color(0xffffffff), Color(0x000000ff), Color(0xff7f00ff), 1.);
    let text = list
        .commands()
        .iter()
        .find_map(|cmd| match cmd
        {
            DrawCommand::Caption { text, size, rect, .. } if text.contains("正文") => Some((*size, *rect)),
            _ => None,
        })
        .unwrap();
    let time = list
        .commands()
        .iter()
        .find_map(|cmd| match cmd
        {
            DrawCommand::Caption { text, size, rect, .. } if text == "10:52" => Some((*size, *rect)),
            _ => None,
        })
        .unwrap();
    assert_eq!((text.0, text.1.height), (18., 24.));
    assert_eq!((time.0, time.1.height), (16., 24.));
    // 音乐胶囊正文走标准 −2 角色（18 → 16），不按倍率。
    let music_only = CapsuleInput { music: MusicInput { session: true, playing: true, title: Some("歌名".into()), ..Default::default() }, ..Default::default() };
    let mut hover = Hover::new(music_only, vec![], Vec::new(), String::new(), String::new());
    hover.font_size = 18.;
    let capsule = hover.refresh(false, measure).unwrap();
    assert_eq!(capsule.role_sizes(), (16., 17.));
}

/// 下半屏的向上排布不是镜像：列与文字顺序保持从左到右/从上到下，只有锚点首行贴底、
/// 后续行向上追加，详情在锚点上方。绘制、命中、关闭键与媒体控制必须引用同一份几何。
#[test]
fn bottom_anchor_keeps_reading_order_and_aligns_paint_with_hit_controls()
{
    let input = CapsuleInput { music: MusicInput { session: true, playing: true, title: Some("歌名".into()), ..Default::default() }, messages: MessageInput { count: 1, text: Some("消息".into()) }, plugins: (0..15).map(|i| format!("插件{i}")).collect(), ..Default::default() };
    let mut hover = Hover::new(input, vec![("来源".into(), "实际的正文".into(), "10:52".into())], vec![NoticeGlyph::Bell], "艺人".into(), "播放器".into());
    hover.refresh(false, measure).unwrap();
    assert!(hover.anchors.len() > hover.columns());
    let r = Rect::new(30., 20., hover.width, hover.height());
    let columns = hover.columns();
    for i in 0..hover.anchors.len()
    {
        let top = hover.anchor_rect_with(r, i, CompactAnchor::Top);
        let bottom = hover.anchor_rect_with(r, i, CompactAnchor::Bottom);
        assert_eq!((bottom.x, bottom.width, bottom.height), (top.x, top.width, top.height), "Bottom 不镜像列顺序与锚点大小");
        if i < columns
        {
            assert_eq!(bottom.bottom(), r.bottom() - PAD, "首行贴住卡片底部内边距");
        }
        assert_eq!(hover.hit_with(r, bottom.x + bottom.width / 2., bottom.y + bottom.height / 2., CompactAnchor::Bottom), Hit::Anchor(i));
        if i >= columns
        {
            assert_eq!(hover.anchor_rect_with(r, i, CompactAnchor::Bottom).y, hover.anchor_rect_with(r, i - columns, CompactAnchor::Bottom).y - STEP, "后续行向上追加");
        }
    }
    let messages = hover.anchors.iter().position(|anchor| matches!(anchor, AnchorKind::Messages)).unwrap();
    let music = hover.anchors.iter().position(|anchor| matches!(anchor, AnchorKind::Music)).unwrap();
    hover.selected = Some(messages);
    let mut list = DrawList::new();
    hover.paint_with(&mut list, r, Color(0xffffffff), Color(0x000000ff), Color(0xff7f00ff), 1., CompactAnchor::Bottom);
    let selected = hover.anchor_rect_with(r, messages, CompactAnchor::Bottom);
    assert!(list.commands().iter().any(|cmd| matches!(cmd, DrawCommand::StrokeRoundRect { rect, radius, width, .. } if *radius == 15. && *width == 2. && rect.x == selected.x - 1. && rect.y == selected.y - 1. && rect.width == selected.width + 2.)), "高亮必须与底边锚点实际位置一致");
    let close = hover.control_with(r, 0, false, CompactAnchor::Bottom);
    assert_eq!(hover.hit_with(r, close.x + close.width / 2., close.y + close.height / 2., CompactAnchor::Bottom), Hit::Dismiss(0));
    let detail = hover.detail_rect(r, CompactAnchor::Bottom);
    assert_eq!(detail.y, r.y + PAD, "详情从顶部内边距开始");
    assert!(detail.bottom() <= selected.y, "详情不得压住底部锚点行");
    let body = list
        .commands()
        .iter()
        .find_map(|cmd| match cmd
        {
            DrawCommand::Caption { rect, text, .. } if text.contains("实际的正文") => Some(*rect),
            _ => None,
        })
        .expect("消息正文");
    assert!(detail.contains(body.x + 0.5, body.y + 0.5), "正文指令必须落在 Bottom 的详情命中矩形内");
    assert!(hover.sample_pointer_with(r, Some((close.x + 1., close.y + 1.)), None, 0, true, CompactAnchor::Bottom));
    assert_eq!(hover.close_feedback, Some((0, false)), "关闭键反馈使用同一底边控件矩形");
    hover.selected = Some(music);
    let toggle = hover.control_with(r, 1, true, CompactAnchor::Bottom);
    assert_eq!(hover.hit_with(r, toggle.x + toggle.width / 2., toggle.y + toggle.height / 2., CompactAnchor::Bottom), Hit::TogglePlayback);
    assert!(toggle.bottom() <= r.bottom() - PAD && toggle.y > detail.y, "媒体控制位于上方详情块内");
}

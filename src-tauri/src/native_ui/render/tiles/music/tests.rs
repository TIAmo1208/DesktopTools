use super::*;
use crate::backend::platform::windows::shell_image::ShellImage;
use std::sync::Arc;

fn track() -> MusicView { MusicView { has_session: true, title: "晴天".into(), artist: "周杰伦".into(), source: "Fixture 播放器".into(), playback: "playing".into(), enabled: [true, false, true], ..Default::default() } }
fn scene(w: f32, h: f32, v: &MusicView) -> MusicLayout { music_layout(Rect::new(12.0, 40.0, w, h), v, 13.0, true, true, None) }
const TEXT: Color = Color(0xe8eff0ff);
const EDGE: Color = Color(0xffffff40);

#[test]
fn fixture_content_geometry_shared_by_all_session_states()
{
    for v in [track(), MusicView { playback: "paused".into(), ..track() }, MusicView::default()]
    {
        let compact = scene(216.0, 148.0, &v);
        assert_eq!(compact.artwork, Rect::new(12.0, 40.0, 216.0, 130.0));
        assert_eq!(compact.metadata, Rect::new(18.0, 82.0, 204.0, 52.0));
        assert_eq!(compact.spectrum, Some(Rect::new(12.0, 170.0, 216.0, 18.0)));
        assert_eq!(compact.buttons, [Rect::new(21.0, 137.0, 40.0, 24.0), Rect::new(65.0, 137.0, 40.0, 24.0), Rect::new(109.0, 137.0, 40.0, 24.0)]);
        let wide = scene(396.0, 148.0, &v);
        assert_eq!(wide.artwork, Rect::new(12.0, 40.0, 148.0, 148.0));
        assert_eq!(wide.source, Rect::new(172.0, 76.0, 236.0, 16.0));
        assert_eq!(wide.spectrum, Some(Rect::new(172.0, 98.0, 236.0, 18.0)));
        assert_eq!(wide.actions, Rect::new(172.0, 158.0, 236.0, 30.0));
        assert_eq!(wide.buttons, [Rect::new(175.0, 161.0, 69.328125, 24.0), Rect::new(255.328125, 161.0, 69.328125, 24.0), Rect::new(335.65625, 161.0, 69.34375, 24.0)]);
        let list = draw_music(&v, &wide, TEXT, EDGE);
        let texts: Vec<_> = list.commands().iter().filter_map(|c| if let DrawCommand::Caption { text, .. } = c { Some(text.as_str()) } else { None }).collect();
        let suffix = if v.playback == "playing" { "正在播放" } else { "已暂停" };
        if v.has_session
        {
            assert_eq!(texts, ["晴天", "周杰伦", &format!("Fixture 播放器 · {suffix}")]);
        }
        else
        {
            assert_eq!(texts, ["", "", ""]);
        }
        assert_eq!(list.commands().iter().filter(|c| matches!(c,DrawCommand::PushOpacity{opacity} if *opacity==0.48)).count(), if v.has_session { 1 } else { 3 });
        for (i, key) in ["music.prev", "music.play", "music.next"].iter().enumerate()
        {
            let (j, _) = list.commands().iter().enumerate().find(|(j, _)| list.tag_at(*j) == Some(key)).unwrap();
            assert!(matches!(list.commands()[j],DrawCommand::StrokeRoundRect{rect,width:1.0,radius:2.5,..} if rect.x==wide.buttons[i].x+0.5 && rect.width==wide.buttons[i].width-1.0));
            assert!(list.boxes().iter().any(|(name, outer, radius)| name == key && *outer == wide.buttons[i] && *radius == 3.0));
        }
    }
}

#[test]
fn hidden_source_preserves_status_and_optional_band_releases_space()
{
    let v = track();
    let l = music_layout(Rect::new(0.0, 0.0, 216.0, 148.0), &v, 13.0, false, false, None);
    assert!(l.spectrum.is_none());
    assert_eq!(l.artwork.height, 148.0);
    assert_eq!(l.actions.bottom(), 142.0);
    let list = draw_music(&v, &l, TEXT, EDGE);
    assert!(list.commands().iter().any(|c| matches!(c,DrawCommand::Caption{text,..} if text=="正在播放")));
    assert_eq!(music_minimum_content_height(13.0, false, true), 94.0);
    assert_eq!(music_minimum_content_height(13.0, true, false), 112.0);
    assert!(music_minimum_content_height(18.0, true, true) > 112.0);
}

#[test]
fn lyrics_and_layout_use_independent_hysteresis()
{
    let v = MusicView { lyrics: vec![("当前".into(), None)], ..track() };
    let make = |w, h, last| music_layout(Rect::new(0.0, 0.0, w, h), &v, 13.0, true, true, last);
    assert_eq!(make(235.0, 160.0, None).kind, MusicLayoutKind::Compact);
    assert_eq!(make(236.0, 160.0, None).kind, MusicLayoutKind::Wide);
    let right = make(420.0, 167.0, None);
    assert_eq!(right.lyrics, Some(Rect::new(264.0, 0.0, 156.0, 167.0)));
    assert_eq!(make(404.0, 160.0, Some((right.kind, right.placement))).placement, LyricsPlacement::Right);
    assert_eq!(make(403.0, 160.0, Some((right.kind, right.placement))).placement, LyricsPlacement::None);
    let bottom = make(420.0, 168.0, None);
    assert_eq!(bottom.lyrics, Some(Rect::new(0.0, 118.0, 420.0, 50.0)));
    assert_eq!(make(420.0, 152.0, Some((bottom.kind, bottom.placement))).placement, LyricsPlacement::Bottom);
    assert_eq!(make(420.0, 151.0, Some((bottom.kind, bottom.placement))).placement, LyricsPlacement::Right);
    assert_eq!(scene(500.0, 200.0, &MusicView::default()).placement, LyricsPlacement::None);
}

#[test]
fn translated_current_lyric_and_cover_crop_use_actual_rects()
{
    let artwork = ImageRef::new(Arc::new(ShellImage { width: 4, height: 2, bgra: vec![255; 32], data_url: String::new() }));
    let v = MusicView { lyrics: (0..12).map(|i| (i.to_string(), (i == 5).then(|| "译文".into()))).collect(), current_lyric: Some(5), artwork: Some(artwork.clone()), ..track() };
    let l = scene(216.0, 200.0, &v);
    let list = draw_music(&v, &l, TEXT, EDGE);
    let lines: Vec<_> = list
        .commands()
        .iter()
        .filter_map(|c| {
            if let DrawCommand::Caption { text, rect, size, .. } = c
            {
                Some((text.as_str(), rect.height, *size))
            }
            else
            {
                None
            }
        })
        .skip(3)
        .collect();
    assert_eq!(lines, [("4", 16.0, 13.0), ("5", 17.0, 14.0), ("译文", 16.0, 12.0), ("6", 16.0, 13.0)]);
    assert!(list.commands().iter().any(|c| matches!(c,DrawCommand::Image{image,rect} if image==&artwork && rect.width==364.0 && rect.height==182.0 && rect.x==-62.0)));
    assert_eq!(list.commands().iter().filter(|c| matches!(c, DrawCommand::FillLinearGradient { .. })).count(), 2);
    // 超小窗口只放得下当前句，译文让位。
    let small = scene(396.0, 168.0, &v);
    let large_font = music_layout(small.content, &v, 20.0, true, true, None);
    assert!(large_font.lyrics.unwrap().height < 35.0);
    assert!(!draw_music(&v, &large_font, TEXT, EDGE).commands().iter().any(|c| matches!(c,DrawCommand::Caption{text,..} if text=="译文")));
}

#[test]
fn header_and_button_icon_cache_respects_scale_color_and_identity()
{
    let open = collapse_icon(false, TEXT, 1.25);
    let closed = collapse_icon(true, TEXT, 1.25);
    assert_eq!((open.width(), open.height()), (20, 20));
    assert_eq!(open, collapse_icon(false, TEXT, 1.25));
    assert_ne!(open.pixels(), closed.pixels());
    let dim = collapse_icon(false, TEXT.with_alpha(0.5), 1.25);
    assert!(dim.pixels().chunks_exact(4).map(|p| p[3]).max().unwrap() <= 128);
}

/// 溢出 80 DIP：20 DIP/s，首端停顿 600ms，完成半程时偏移 -40，关闭动效立即回到单行省略。
#[test]
fn measured_scroll_is_event_driven_and_reduced_motion_resets_it()
{
    let mut motion = MusicMotion::default();
    let v = track();
    let l = scene(396.0, 148.0, &v);
    let mut measures = 0;
    for (time, dx) in [(100, 0.0), (700, 0.0), (2700, 40.0), (4700, 80.0), (5300, 80.0), (7300, 40.0)]
    {
        let (list, buttons, again) = motion.draw(time, true, "song", &v, &l, TEXT, EDGE, |s, _| {
            measures += 1;
            Some(if s == "晴天" { 316.0 } else { 10.0 })
        });
        assert!(again);
        assert_eq!(buttons, l.buttons);
        assert!(list.validate().is_ok());
        assert!(list.commands().iter().any(|c| matches!(c,DrawCommand::Caption{text,rect,..} if text=="晴天" && rect.x==l.title.x-dx && rect.width==316.0)));
    }
    assert_eq!(measures, 3);
    assert_eq!(motion.draw(7400, false, "song", &v, &l, TEXT, EDGE, |_, _| panic!()), (draw_music(&v, &l, TEXT, EDGE), l.buttons, false));
}

#[test]
fn animations_sample_transient_buttons_and_swap_lyrics_only_after_fade_out()
{
    let mut motion = MusicMotion::default();
    let old = MusicView { current_lyric: Some(0), lyrics: vec![("旧行".into(), None)], ..track() };
    let wide = scene(420.0, 200.0, &old);
    let narrow = scene(216.0, 200.0, &old);
    let mut sample = |now, key, v, l| motion.draw(now, true, key, v, l, TEXT, EDGE, |_, _| Some(8.0));
    let (_, _, active) = sample(0, "a", &old, &wide);
    assert!(active);
    assert!(!sample(180, "a", &old, &wide).2);
    let (_, buttons, active) = sample(200, "a", &old, &narrow);
    assert!(active);
    assert_ne!(buttons, narrow.buttons);
    let (_, buttons, active) = sample(380, "a", &old, &narrow);
    assert!(!active);
    assert_eq!(buttons, narrow.buttons);
    let new = MusicView { lyrics: vec![("新行".into(), None)], ..old.clone() };
    for (now, expected) in [(400, "旧行"), (519, "旧行"), (520, "新行"), (640, "新行")]
    {
        let (list, _, active) = sample(now, "b", &new, &narrow);
        assert!(list.commands().iter().any(|c| matches!(c,DrawCommand::Caption{text,..} if text==expected)));
        assert_eq!(active, now < 640);
    }
}

#[test]
fn delayed_lyric_rows_use_real_row_step_and_resume_at_rest()
{
    let mut motion = MusicMotion::default();
    let v = MusicView { lyrics: (0..8).map(|i| (i.to_string(), None)).collect(), current_lyric: Some(2), ..track() };
    let l = scene(440.0, 146.0, &v);
    motion.draw(0, true, "a", &v, &l, TEXT, EDGE, |_, _| None);
    motion.draw(180, true, "a", &v, &l, TEXT, EDGE, |_, _| None);
    let new = MusicView { current_lyric: Some(3), ..v };
    let rect_size = |list: &DrawList| {
        list.commands()
            .iter()
            .find_map(|c| match c
            {
                DrawCommand::Caption { text, size, rect, .. } if text == "3" => Some((rect.y, *size)),
                _ => None,
            })
            .unwrap()
    };
    let rest = rect_size(&draw_music(&new, &l, TEXT, EDGE));
    let (start, _, _) = motion.draw(200, true, "a", &new, &l, TEXT, EDGE, |_, _| None);
    let (delayed, _, _) = motion.draw(279, true, "a", &new, &l, TEXT, EDGE, |_, _| None);
    assert_eq!(rect_size(&start), rect_size(&delayed));
    assert_eq!(rect_size(&start), (rest.0 + 18.0, 13.0));
    let (settled, _, again) = motion.draw(520, true, "a", &new, &l, TEXT, EDGE, |_, _| None);
    assert_eq!(rect_size(&settled), rest);
    assert!(!again);
}

#[test]
fn diagnostic_skips_only_identical_frames()
{
    let mut presenter = MusicPresenter::default();
    let mut view = track();
    let layout = scene(396.0, 148.0, &view);
    assert!(presenter.submit(&view, &layout, TEXT, EDGE).is_some());
    assert!(presenter.submit(&view, &layout, TEXT, EDGE).is_none());
    view.enabled[0] = false;
    assert!(presenter.submit(&view, &layout, TEXT, EDGE).is_some());
    assert!(presenter.submit(&view, &layout, Color(0xffffffff), EDGE).is_some());
}

#[test]
fn spectrum_uses_peak_not_index_and_baseline_is_centered()
{
    let v = MusicView { bins: vec![0, 255, 0, 128], bands: Some(2), ..track() };
    let l = scene(396.0, 148.0, &v);
    let fills = |v: &MusicView| {
        draw_music(v, &l, TEXT, EDGE)
            .commands()
            .iter()
            .filter_map(|c| {
                if let DrawCommand::FillRoundRect { color, rect, .. } = c
                {
                    (*color != Color::TRANSPARENT).then_some(*rect)
                }
                else
                {
                    None
                }
            })
            .collect::<Vec<_>>()
    };
    let bars = fills(&v);
    assert_eq!(bars.len(), 2);
    assert_eq!(bars[0].height, 18.0);
    assert_eq!(bars[0].width, 12.0 * 0.72);
    assert_eq!(bars[1].height, 18.0 * 128.0 / 255.0);
    let silent = MusicView { bins: vec![0; 4], ..v };
    assert_eq!(fills(&silent), [Rect::new(278.0, 115.0, 24.0, 1.0)]);
}

/// 曲目身份与视图字段解析只有一处：桌面格子与浮岛不再各写一遍。
#[test]
fn snapshot_projection_shares_track_identity()
{
    let media = serde_json::json!({"sessionId": "3", "title": "晴天", "artist": "周杰伦", "source": "cloudmusic.exe", "playback": "playing", "canPlayPause": true});
    let (session, view) = super::view_from_snapshot(&media);
    assert_eq!(session, "3");
    assert!(view.has_session);
    assert_eq!(view.title, "晴天");
    assert_eq!(view.playback, "playing");
    assert!(view.enabled[1], "canPlayPause 映射到第二个能力位");
    let timeline = serde_json::json!({"sessionId": "3", "title": "晴天", "artist": "周杰伦", "positionMs": 1000.0});
    assert!(super::timeline_matches_track(&media, &timeline));
    let other = serde_json::json!({"sessionId": "3", "title": "七里香", "artist": "周杰伦"});
    assert!(!super::timeline_matches_track(&media, &other), "标题不同不是同一首");
    assert!(!super::view_from_snapshot(&serde_json::Value::Null).1.has_session, "无会话时不留半份事实");
}

/// 圆形封面蒙版：圆外四角清零、圆内保持原值，预乘 Alpha 同步乘算。
#[test]
fn circle_mask_clears_corners_and_keeps_centre()
{
    let image = ImageRef::new(std::sync::Arc::new(crate::backend::platform::windows::shell_image::ShellImage { width: 16, height: 16, bgra: vec![200u8; 16 * 16 * 4], data_url: String::new() }));
    let masked = super::circle_mask(&image);
    let pixel = |x: usize, y: usize| masked.bgra[(y * 16 + x) * 4 + 3];
    assert_eq!(pixel(0, 0), 0, "圆外四角必须完全透明");
    assert_eq!(pixel(15, 15), 0);
    assert_eq!(pixel(8, 8), 200, "圆心保持原值");
    assert!(pixel(2, 2) < 200, "边缘按覆盖率衰减");
}

/// 大封面先降采样到锚点像素尺寸再羽化：边缘必须有中间透明度，否则缩到 28 DIP 就是硬边。
#[test]
fn large_cover_downsamples_before_masking()
{
    let image = ImageRef::new(std::sync::Arc::new(crate::backend::platform::windows::shell_image::ShellImage { width: 256, height: 256, bgra: vec![255u8; 256 * 256 * 4], data_url: String::new() }));
    let masked = super::circle_mask(&image);
    assert_eq!((masked.width, masked.height), (64, 64), "蒙版尺寸收敛到锚点像素边长");
    let alphas: Vec<u8> = masked.bgra.chunks(4).map(|pixel| pixel[3]).collect();
    assert_eq!(alphas[0], 0, "四角仍然全透明");
    assert!(alphas.iter().any(|alpha| *alpha > 0 && *alpha < 255), "边缘需要中间透明度，否则是硬边");
}

/// 18 字号：三行信息盒按固定 DIP 差值增长（21/21），来源角色为 17；宽窄门槛与最小高仍按加性规则。
#[test]
fn additive_roles_grow_music_line_boxes_and_source_size()
{
    let v = MusicView { lyrics: ["一", "二", "三"].map(|s| (s.into(), None)).to_vec(), ..track() };
    let layout = music_layout(Rect::new(12.0, 40.0, 420.0, 260.0), &v, 18.0, true, true, None);
    assert_eq!((layout.font_size, layout.title_size, layout.artist_size, layout.source_size), (18., 18., 18., 17.));
    assert_eq!(layout.metadata.height, 67.0, "21 + 2 + 21 + 2 + 21");
    assert_eq!((layout.title.height, layout.artist.height, layout.source.height), (21.0, 21.0, 21.0));
    assert_eq!(music_minimum_content_height(18.0, true, false), 127.0, "67 + 30 + 30");
    assert!(music_minimum_content_height(18.0, false, true) > 94.0);
    assert_eq!(music_kind(315.0, 18.0, None), MusicLayoutKind::Compact);
    assert_eq!(music_kind(316.0, 18.0, None), MusicLayoutKind::Wide);
    assert_eq!(music_kind(219.0, 12.0, None), MusicLayoutKind::Compact);
    assert_eq!(music_kind(220.0, 12.0, None), MusicLayoutKind::Wide);
    // 13 基线尺寸与内容角色完全不变。
    let baseline = scene(420.0, 260.0, &v);
    assert_eq!((baseline.title_size, baseline.artist_size, baseline.source_size), (13.0, 13.0, 12.0));
    assert_eq!((baseline.title.height, baseline.artist.height, baseline.source.height), (16.0, 16.0, 16.0));
}

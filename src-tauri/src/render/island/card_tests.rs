//! 使用 DirectWrite 与真正的卡片绘制入口检查已注入样本，不连接媒体、天气或磁盘数据。
use super::*;
fn frame(c: &IslandCard) -> DrawList
{
    let mut l = DrawList::new();
    c.paint(&mut l, Rect::new(0., 0., 400., c.height), Color(0xffffffff), Color(0x505050ff), DpiScale::new(144), None);
    l
}
fn labels(l: &DrawList) -> Vec<&str>
{
    l.commands()
        .iter()
        .filter_map(|c| match c
        {
            DrawCommand::Text { text, .. } | DrawCommand::Caption { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect()
}
fn fixture() -> Vec<IslandCard>
{
    let _com = ComApartment::enter().unwrap();
    let mut p = Painter::new().unwrap();
    let h = Hover::new(CapsuleInput { music: MusicInput { session: true, playing: true, title: Some("晴天".into()), ..Default::default() }, ..Default::default() }, (0..7).map(|i| ("诊断消息".into(), format!("条目{i}"), "10:52".into())).collect(), "艺人".into(), "播放器".into());
    card_samples::injected(&h, &mut p).unwrap()
}
#[test]
fn expanded_music_three_metadata_rows_buttons_artwork_and_fixed_lyric_slots()
{
    let mut cards = fixture();
    let c = &mut cards[0];
    let image = frame(c);
    assert!(image.commands().iter().any(|cmd| matches!(cmd,DrawCommand::Image{rect,image} if image.width()==2 && image.height()==1 && rect.width==176. && rect.height==88.)), "非方形缓存封面覆盖 88 DIP 盒，不拉伸");
    let text = labels(&image);
    for s in ["晴天", "周杰伦", "上一句", "当前句", "下一句", "1:02", "3:05"]
    {
        assert!(text.contains(&s), "{s}");
    }
    assert!(text.iter().any(|s| s.contains("诊断播放器")));
    assert!(image.commands().windows(2).any(|pair| matches!((&pair[0], &pair[1]), (DrawCommand::PushClip { rect }, DrawCommand::Image { image, .. }) if rect.width == 88. && rect.height == 88. && image.width() == 2 && image.height() == 1)), "封面实际绘制须裁剪到 88 DIP 方盒");
    let r = Rect::new(0., 0., 400., c.height);
    let b = card_music::Music::buttons(c.body_box(r));
    for (i, cell) in b.iter().enumerate()
    {
        assert_eq!(c.hit(r, cell.x + 14., cell.y + 14.), (i == 1).then_some(cards::Action::Playback));
    }
    c.apply(cards::Action::Playback);
    assert!(labels(&frame(c)).iter().any(|s| s.contains("已暂停")));
    let h = c.height;
    c.apply(cards::Action::Fold);
    assert!(c.height < h);
    assert!(!labels(&frame(c)).contains(&"当前句"));
}
#[test]
fn message_fold_shows_latest_only_then_five_and_dismiss_promotes_next()
{
    let mut cards = fixture();
    let c = &mut cards[3];
    assert_eq!(labels(&frame(c)).iter().filter(|s| s.starts_with("条目")).copied().collect::<Vec<_>>(), ["条目0"]);
    let folded = c.height;
    c.apply(cards::Action::Fold);
    assert!(c.height > folded);
    assert_eq!(labels(&frame(c)).iter().filter(|s| s.starts_with("条目")).copied().collect::<Vec<_>>(), ["条目0", "条目1", "条目2", "条目3", "条目4"]);
    let r = Rect::new(0., 0., 400., c.height);
    let b = c.body_box(r);
    let close = c.hit(r, b.right() - 14., b.y + 14.).unwrap();
    assert!(matches!(close, cards::Action::Dismiss(_)));
    assert!(c.apply(close));
    assert_eq!(labels(&frame(c)).iter().filter(|s| s.starts_with("条目")).copied().collect::<Vec<_>>(), ["条目1", "条目2", "条目3", "条目4", "条目5"]);
}
#[test]
fn weather_collection_plugin_use_local_facts_only()
{
    let cards = fixture();
    let weather = frame(&cards[1]);
    assert!(labels(&weather).iter().any(|s| s.contains("南沙") && s.contains("26°")));
    assert!(labels(&weather).iter().any(|s| s.contains("11:00 27°")));
    assert!(labels(&weather).iter().any(|s| s.contains("22° – 28°")));
    let collect = frame(&cards[2]);
    for s in ["诊断便笺", "暂无缩略图", "源路径无法访问"]
    {
        assert!(labels(&collect).contains(&s));
    }
    let plugin = frame(&cards[4]);
    assert_eq!(labels(&plugin), ["示例插件", "只读插件摘要"]);
}

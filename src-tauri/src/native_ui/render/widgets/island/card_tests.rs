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
fn plugin_toolbar_keeps_fold_and_requires_a_declared_navigation_target()
{
    let mut c = IslandCard::prepared("plugin.dsh-status", "DSH", cards::Body::Plugin("摘要".into()), false);
    let r = Rect::new(0., 0., 400., c.height);
    assert_eq!(c.hit(r, 370., 30.), Some(cards::Action::Fold));
    assert_eq!(c.hit(r, 338., 30.), None);
    c.open_uri = Some("dsh:home".into());
    assert_eq!(c.hit(r, 338., 30.), Some(cards::Action::OpenPlugin));
    assert!(labels(&frame(&c)).contains(&"↗"));
    let expanded_height = c.height;
    c.apply(cards::Action::Fold);
    assert!(c.height < expanded_height && !labels(&frame(&c)).contains(&"摘要"));
    c.apply(cards::Action::Fold);
    assert!(c.height == expanded_height && labels(&frame(&c)).contains(&"摘要"));
}
#[test]
fn weather_collection_plugin_use_local_facts_only()
{
    let cards = fixture();
    let weather = frame(&cards[1]);
    let values = labels(&weather);
    for label in ["南沙 · 今天 22°–28°", "26°", "11:00", "27°", "28° / 22°"] { assert!(values.contains(&label), "缺少天气实测值：{label}"); }
    let collect = frame(&cards[2]);
    for s in ["诊断便笺", "暂无缩略图", "源路径无法访问"]
    {
        assert!(labels(&collect).contains(&s));
    }
    let plugin = frame(&cards[4]);
    assert_eq!(labels(&plugin), ["示例插件", "只读插件摘要"]);
}

/// 小时条只保留有效未来样本，不把末尾截成第六个小时；两态都能连续抵达实际末条。
#[test]
fn island_weather_scrolls_to_last_valid_supplied_hour() {
    let six=fixture().into_iter().find(|c|c.id=="official.weather").unwrap();
    let r=Rect::new(0.,0.,400.,six.height);assert!(six.weather_hour_bar(r).is_none());
    let now=chrono::DateTime::parse_from_rfc3339("2026-12-03T00:00:00Z").unwrap().with_timezone(&chrono::Utc);
    let hours:Vec<_>=(-1..17).map(|i|serde_json::json!({"forecastTime":(now+chrono::Duration::hours(i)).to_rfc3339(),"temperature":{"value":i}})).chain(std::iter::once(serde_json::json!({"forecastTime":"invalid"}))).collect();
    let value=serde_json::json!({"source":"foreca","city":{"name":"样本","tz":"UTC"},"hourly":{"hours":hours}});
    let mut c=IslandCard::prepared("official.weather","天气",cards::Body::weather(&value,now),true);
    for _ in 0..2 {
        let r=Rect::new(0.,0.,400.,c.height);c.set_weather_hour_fraction(r,0.);
        assert!(labels(&frame(&c)).contains(&"00:00")); assert!(!labels(&frame(&c)).contains(&"16:00"));
        let left=c.weather_hour_bar(r).unwrap().1.x;assert!(c.scroll_weather_hour(r,2.5));let mid=c.weather_hour_bar(r).unwrap().1.x;assert!(mid>left && mid<left+2.5);
        assert!(c.set_weather_hour_fraction(r,2.));let (track,thumb)=c.weather_hour_bar(r).unwrap();assert!((thumb.right()-track.right()).abs()<0.01);
        let list=frame(&c);let last=list.commands().iter().find_map(|cmd|match cmd{DrawCommand::Caption{rect,text,..} if text=="16:00"=>Some(rect),_=>None}).unwrap();assert!((last.right()-track.right()).abs()<0.01);
        c.apply(cards::Action::Fold);
    }
}

/// 长天况和城市使用各自的列、行；与小时格及彼此的文字盒不能相交。
#[test]
fn weather_card_text_boxes_do_not_intersect()
{
    let mut card = fixture().into_iter().find(|card| card.id == "official.weather").unwrap();
    let cards::Body::Weather { city, detail, condition, .. } = &mut card.body else { panic!("天气样本") };
    *city = "很长的城市与行政区域名称".repeat(3);
    *detail = format!("{city} · 今天 22°–28°");
    *condition = "雷阵雨转阴伴有短时强降水".repeat(2);
    for _ in 0..2 {
        let list = frame(&card);
        let boxes: Vec<_> = list.commands().iter().filter_map(|c| match c { DrawCommand::Caption{rect,text,..} | DrawCommand::Text{rect,text,..} => Some((rect,text)), _=>None }).collect();
        for (i,(a,name)) in boxes.iter().enumerate() {
            for (b,other) in &boxes[i+1..] {
                assert!(a.right() <= b.x+0.01 || b.right() <= a.x+0.01 || a.bottom() <= b.y+0.01 || b.bottom() <= a.y+0.01, "折叠={} {name} {a:?} 与 {other} {b:?} 相交",card.folded);
            }
        }
        card.apply(cards::Action::Fold);
    }
}

/// 浮岛天气卡：折叠显示当前天气 + 6 个小时格 + 城市；展开再出 7 天与来源署名，
/// 高度与绘制同源（所有文字/图形都落在卡片内）。
#[test]
fn weather_card_restores_current_hours_days_and_source()
{
    let mut cards = fixture();
    let index = cards.iter().position(|c| c.id == "official.weather").expect("样本应含天气卡");
    let card = &mut cards[index];
    if !card.folded { card.apply(cards::Action::Fold); }
    let folded_height = card.height;
    let folded = frame(card);
    let folded_labels = labels(&folded);
    for expected in ["26°", "多云", "南沙"]
    {
        assert!(folded_labels.contains(&expected), "折叠态应有 {expected}：{folded_labels:?}");
    }
    // 折叠态：6 个小时格（时间 + 温度），没有日预报，也不显示来源署名。
    let hour_labels = folded_labels.iter().filter(|label| label.chars().all(|c| c.is_ascii_digit() || c == ':') && label.len() == 5).count();
    assert_eq!(hour_labels, 6, "折叠态显示 6 个小时格：{folded_labels:?}");
    assert!(!folded_labels.iter().any(|label| label.starts_with("10-02")), "折叠态不画日预报");
    assert!(!folded_labels.contains(&"diagnostic-forecast"), "折叠态不显示来源署名");
    // 每格都自带图形：16 DIP 的图元不应少于 6 个（当前 + 小时）。
    let glyphs = folded
        .commands()
        .iter()
        .filter(|command| matches!(command, DrawCommand::FillRoundRect { rect, .. } | DrawCommand::StrokeRoundRect { rect, .. } if rect.width <= 16.01 && rect.height <= 16.01))
        .count();
    assert!(glyphs >= 7, "当前与 6 个小时格都要有图形：{glyphs}");
    // 展开：7 天（日期 / 天况 / 最高最低）、来源与详情行，高度随内容增高。
    card.apply(cards::Action::Fold);
    assert!(card.height > folded_height, "展开态更高");
    let expanded = frame(card);
    let expanded_labels = labels(&expanded);
    for date in ["10-01", "10-02", "10-03", "10-04", "10-05", "10-06", "10-07"]
    {
        assert!(expanded_labels.contains(&date), "展开态应有日期 {date}：{expanded_labels:?}");
    }
    assert!(expanded_labels.contains(&"diagnostic-forecast"), "展开态显示来源署名");
    assert!(expanded_labels.iter().any(|label| label.contains("南沙 · 今天 22°–28°")), "展开态详情行：{expanded_labels:?}");
    // 高度与绘制同源：任何文字的底边都不超过卡片高度。
    for command in expanded.commands()
    {
        if let DrawCommand::Text { rect, .. } | DrawCommand::Caption { rect, .. } = command
        {
            assert!(rect.bottom() <= card.height + 0.01, "文字超出卡片高度：{rect:?} > {}", card.height);
        }
    }
}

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
    let h = Hover::new(CapsuleInput { music: MusicInput { session: true, playing: true, title: Some("晴天".into()), ..Default::default() }, ..Default::default() }, (0..7).map(|i| ("诊断消息".into(), format!("条目{i}"), "10:52".into())).collect(), Vec::new(), "艺人".into(), "播放器".into());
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
    let b = c.music_buttons(c.body_box(r));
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
fn linked_message_body_opens_and_close_keeps_separate_stable_action()
{
    let mut cards = fixture();
    let card = &mut cards[3];
    card.folded = false;
    let rect = Rect::new(0., 0., 400., card.height);
    let body = card.body_box(rect);
    let point = (body.x + 48., body.y + 8.);
    assert_eq!(card.hit(rect, point.0, point.1), None, "原生正文无 URI");
    let cards::Body::Messages(rows) = &mut card.body else { unreachable!() };
    rows[0].navigable = true;
    rows[0].notice.id = 42;
    assert_eq!(card.hit(rect, point.0, point.1), Some(cards::Action::OpenNotice(42)));
    assert_eq!(card.hit(rect, body.right() - 14., point.1), Some(cards::Action::DismissPluginNotice(42)));
}

/// 系统通知正文按采集到的 AUMID 启动来源应用；关闭仍只 dismiss；无 AUMID 的正文保持只读。
#[test]
fn system_notice_body_activates_the_source_app_and_close_still_dismisses()
{
    use crate::backend::features::notifications::IslandMessage;
    let message = |id: u64, external: bool, aumid: Option<&str>| IslandMessage {
        id, r#type: "info".into(), content: format!("正文{id}"), source: "计算器".into(),
        loading: false, received_at_ms: id, progress: None, icon_url: None,
        app_user_model_id: aumid.map(str::to_string), external,
    };
    let _com = ComApartment::enter().unwrap();
    let mut painter = Painter::new().unwrap();
    let fonts = cards::IslandFonts::baseline();
    let mut measure = TextMeasure::new(&mut painter);
    let rows = cards::MessageRow::recent(
        vec![message(2, false, None), message(1, true, Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"))],
        chrono::Local::now(),
        &mut measure, &fonts,
    ).unwrap();
    // 最新在前：原生 id=2 在第一行，系统通知 id=1 在第二行，行高 36、间距 9。
    let card = IslandCard::prepared("official.island-messages", "消息通知", cards::Body::Messages(rows), false, &fonts, &mut measure).unwrap();
    let r = Rect::new(0., 0., 400., card.height);
    let b = card.body_box(r);
    let list = frame(&card);
    assert!(labels(&list).contains(&"·"), "来源与时间必须由独立分隔点隔开");
    let source = list.commands().iter().find_map(|c| match c { DrawCommand::Caption { text,rect,.. } if text=="计算器" => Some(*rect), _=>None }).unwrap();
    let dot = list.commands().iter().find_map(|c| match c { DrawCommand::Caption { text,rect,.. } if text=="·" => Some(*rect), _=>None }).unwrap();
    let time = list.commands().iter().find_map(|c| match c { DrawCommand::TabularCaption { rect,.. } => Some(*rect), _=>None }).unwrap();
    assert_eq!((dot.x-source.right(), time.x-dot.right(), time.height), (4.,4.,14.));
    assert!(time.right() <= b.right()-36. && source.width < 70., "短来源不挤出空列，保留关闭键轨道");
    let system_y = b.y + 34. + 9.;
    assert_eq!(card.hit(r, b.x + 40., b.y + 8.), None, "原生消息没有 AUMID，正文只读不从正文猜 URI");
    assert_eq!(card.hit(r, b.x + 40., system_y + 8.), Some(cards::Action::ActivateApp(1)), "系统通知正文按稳定 id 启动来源应用");
    assert_eq!(card.hit(r, b.right() - 14., system_y + 8.), Some(cards::Action::Dismiss(1)), "关闭热区仍只 dismiss");
}

#[test]
fn plugin_toolbar_keeps_fold_and_requires_a_declared_navigation_target()
{
    let mut c = IslandCard::prepared("plugin.dsh-status", "DSH", cards::Body::Plugin("摘要".into()), false, &cards::IslandFonts::baseline(), &mut cards::DirectMeasure).unwrap();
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
    let mut c=IslandCard::prepared("official.weather","天气",cards::Body::weather(&value,now),true,&cards::IslandFonts::baseline(),&mut cards::DirectMeasure).unwrap();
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
    card.reflow(&mut cards::DirectMeasure).unwrap();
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

/// 小时格的时间、图标与温度共用格子中线：时间与温度都居中，且与同一格的另一行同轴。
#[test]
fn weather_card_hour_cells_share_center_axis()
{
    let card = fixture().into_iter().find(|card| card.id == "official.weather").unwrap();
    let list = frame(&card);
    let mut times = Vec::new();
    let mut temperatures = Vec::new();
    for command in list.commands()
    {
        if let DrawCommand::Caption { rect, text, align, .. } = command
        {
            if text.len() == 5 && text.as_bytes()[2] == b':'
            {
                assert_eq!(*align, TextAlign::Center, "小时时间应居中：{text}");
                times.push(*rect);
            }
            if text == "27°" || text == "28°"
            {
                assert_eq!(*align, TextAlign::Center, "小时温度应居中：{text}");
                temperatures.push(*rect);
            }
        }
    }
    assert!(!times.is_empty() && !temperatures.is_empty(), "样本应含小时时间与温度");
    for temperature in temperatures
    {
        assert!(times.iter().any(|time| (time.x - temperature.x).abs() < 0.01 && (time.width - temperature.width).abs() < 0.01), "温度与时间不同轴：{temperature:?}");
    }
}

/// 卡头工具轨：句柄与折叠/打开键都取 24 DIP 轨高，显示盒、命中盒与焦点描边外沿完全一致。
#[test]
fn toolbar_controls_share_display_hit_and_focus_geometry()
{
    let mut card = fixture().into_iter().find(|card| card.id == "official.music-control").unwrap();
    card.open_uri = Some("dsh:home".into());
    let r = Rect::new(0., 0., 400., card.height);
    let handle = IslandCard::handle_box(r);
    assert_eq!((handle.width, handle.height), (56., 24.), "句柄与工具轨同高");
    assert!((handle.y - r.y - 16.).abs() < 0.01 && (handle.bottom() - (r.y + 40.)).abs() < 0.01, "句柄竖直居中于 24 DIP 工具轨：{handle:?}");
    assert!(((handle.x - r.x) - (r.width - handle.width) / 2.).abs() < 0.01, "句柄水平居中");
    // 焦点描边画在内沿：2 DIP 描边外沿（各外扩 1）正好等于显示/命中盒。
    let ring = super::accessibility::focus_ring(handle);
    assert!((ring.x - 1. - handle.x).abs() < 0.01 && (ring.y - 1. - handle.y).abs() < 0.01 && (ring.right() + 1. - handle.right()).abs() < 0.01 && (ring.bottom() + 1. - handle.bottom()).abs() < 0.01, "焦点描边不得比按钮大");
    let fold = IslandCard::fold_box(r);
    assert_eq!((fold.width, fold.height), (24., 24.));
    assert!((fold.y - handle.y).abs() < 0.01, "折叠键与句柄同轨");
    assert_eq!(card.hit(r, fold.x + 12., fold.y + 12.), Some(cards::Action::Fold));
    let open = IslandCard::open_box(r);
    assert_eq!((open.width, open.height), (24., 24.));
    assert_eq!(card.hit(r, open.x + 12., open.y + 12.), Some(cards::Action::OpenPlugin));
    assert!((fold.x - open.right() - 4.).abs() < 0.01, "两个工具键相隔 4 DIP");
    // 常态不画底板：句柄区域只有居中的 20 × 3 抓取条，没有与 56 × 24 同盒的填充。
    let list = frame(&card);
    assert!(!list.commands().iter().any(|command| matches!(command, DrawCommand::FillRoundRect { rect, .. } if (rect.x - handle.x).abs() < 0.01 && (rect.y - handle.y).abs() < 0.01 && (rect.width - 56.).abs() < 0.01)), "句柄常态不铺背景");
    let bar = list.commands().iter().find_map(|command| match command { DrawCommand::FillRoundRect { rect, .. } if (rect.width - 20.).abs() < 0.01 && (rect.height - 3.).abs() < 0.01 => Some(*rect), _ => None }).expect("抓取条");
    assert!((bar.x + bar.width / 2. - (handle.x + handle.width / 2.)).abs() < 0.01 && (bar.y + bar.height / 2. - (handle.y + handle.height / 2.)).abs() < 0.01, "抓取条与句柄同心");
}

/// 折叠态天气：卡片加高到 128 DIP，左侧摘要贴顶贴底、右侧小时三项在 66 DIP 内铺满，两列同沿。
#[test]
fn folded_weather_columns_fill_and_align()
{
    let mut card = fixture().into_iter().find(|card| card.id == "official.weather").unwrap();
    if !card.folded
    {
        card.apply(cards::Action::Fold);
    }
    assert!((card.height - 128.).abs() < 0.01, "折叠态天气卡应加高到 128 DIP，实际 {}", card.height);
    let r = Rect::new(0., 0., 400., card.height);
    let body = card.body_box(r);
    let strip = card.weather_hour_area(r).expect("样本应有小时条");
    assert!((strip.height - 66.).abs() < 0.01, "折叠态小时条高 66 DIP：{strip:?}");
    assert!((strip.y - body.y).abs() < 0.01 && (strip.bottom() - body.bottom()).abs() < 0.01, "左右两列同顶同底：{strip:?} / {body:?}");
    let list = frame(&card);
    let text_box = |needle: &str| list.commands().iter().find_map(|command| match command
    {
        DrawCommand::Text { rect, text, .. } | DrawCommand::Caption { rect, text, .. } if text == needle => Some(*rect),
        _ => None,
    });
    let detail = text_box("南沙").expect("折叠详情显示城市");
    assert!((detail.bottom() - strip.bottom()).abs() < 0.01, "详情贴摘要底部：{detail:?}");
    let temperature = text_box("26°").expect("当前温度");
    assert!((temperature.y - body.y).abs() < 0.01, "当前温度贴顶：{temperature:?}");
    // 小时三项：时间贴顶、温度贴底、图形居中，纵向铺满整条。
    let time = list.commands().iter().find_map(|command| match command
    {
        DrawCommand::Caption { rect, text, .. } if text.len() == 5 && text.as_bytes()[2] == b':' => Some(*rect),
        _ => None,
    }).expect("小时时间");
    let turn = text_box("27°").or_else(|| text_box("28°")).expect("小时温度");
    assert!((time.y - strip.y).abs() < 0.01, "时间贴顶：{time:?}");
    assert!((turn.bottom() - strip.bottom()).abs() < 0.01, "小时温度贴底：{turn:?}");
}

/// 当前天气的长天况与详情按摘要列宽换行：文本完整、不越到右侧小时列，卡片高度随之增加。
#[test]
fn weather_card_summary_wraps_instead_of_clipping()
{
    let mut card = fixture().into_iter().find(|card| card.id == "official.weather").unwrap();
    let short_height = card.height;
    let condition = "雷阵雨转阴伴有短时强降水".repeat(2);
    let detail = format!("{} · 今天 22°–28°", "很长的城市与行政区域名称".repeat(2));
    let cards::Body::Weather { city, detail: detail_field, condition: condition_field, .. } = &mut card.body else { panic!("天气样本") };
    *city = "很长的城市".into();
    *detail_field = detail.clone();
    *condition_field = condition.clone();
    card.reflow(&mut cards::DirectMeasure).unwrap(); // 正文替换后按新文本与同一份字体/量测入口重排。
    assert!(card.height > short_height, "长文本应增高卡片：{} vs {short_height}", card.height);
    let list = frame(&card);
    let rect = Rect::new(0., 0., 400., card.height);
    let strip_x = card.weather_hour_area(rect).expect("样本应有小时条").x;
    let text_box = |needle: &str| list.commands().iter().find_map(|command| match command
    {
        DrawCommand::Text { rect, text, .. } if text == needle => Some(*rect),
        _ => None,
    });
    for needle in [condition.as_str(), detail.as_str()]
    {
        let box_rect = text_box(needle).unwrap_or_else(|| panic!("长文本应按换行绘制：{needle}"));
        assert!(box_rect.right() <= strip_x + 0.01, "摘要文本越到小时列：{box_rect:?} > {strip_x}");
        assert!(box_rect.bottom() <= card.height + 0.01, "摘要文本超出卡片：{box_rect:?}");
    }
}

/// 消息行与锚点共用三档图形：应用 Logo 位图 → 类型图形 → 铃铛，解码失败不留空白。
#[test]
fn message_rows_share_the_anchor_three_tier_glyph()
{
    use crate::backend::features::notifications::IslandMessage;
    use base64::Engine;
    let mut encoded = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(2, 1, image::Rgba([255, 0, 0, 255]))).write_to(&mut encoded, image::ImageFormat::Png).unwrap();
    let logo = format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(encoded.into_inner()));
    let notice = |id: u64, received_at_ms: u64, ty: &str, icon: Option<&str>| IslandMessage { id, r#type: ty.into(), content: format!("条目{id}"), source: "app".into(), loading: false, received_at_ms, progress: None, icon_url: icon.map(str::to_string), app_user_model_id: None, external: false };
    let _com = ComApartment::enter().unwrap();
    let mut painter = Painter::new().unwrap();
    let fonts = cards::IslandFonts::baseline();
    let mut measure = TextMeasure::new(&mut painter);
    let rows = cards::MessageRow::recent(
        vec![notice(1, 100, "info", Some("data:image/png;base64,AAAA")), notice(2, 200, "success", None), notice(3, 300, "info", Some(&logo))],
        chrono::Local::now(),
        &mut measure, &fonts,
    )
    .unwrap();
    assert!(matches!(&rows[0].glyph, NoticeGlyph::Logo(_)), "有应用 Logo 用它");
    assert!(matches!(&rows[1].glyph, NoticeGlyph::Type(_)), "无 Logo 的成功用类型图形");
    assert!(matches!(&rows[2].glyph, NoticeGlyph::Bell), "解码失败回落铃铛，不留空白");
    let card = IslandCard::prepared("official.island-messages", "消息通知", cards::Body::Messages(rows), false, &fonts, &mut measure).unwrap();
    let list = frame(&card);
    // 图标位 26 DIP（原 16）：与 hover 行同一套圆形遮罩，非方图先居中方裁成正方形再铺满图标盒。
    assert!(
        list.commands().iter().any(|cmd| matches!(cmd, DrawCommand::Image { rect, .. } if rect.width == 26. && rect.height == 26.)),
        "Logo 按 26 DIP 圆形图标绘制"
    );
}

/// 标准 18 时各角色按固定 DIP 差值增长；实测行盒、卡高、按钮/命中与绘制同源，显式天气差值只取一层。
#[test]
fn larger_fonts_grow_measured_card_layouts_with_additive_roles()
{
    use crate::native_ui::render::ui_params::UiParams;
    use crate::native_ui::render::typography::Typography;
    let small = cards::IslandFonts::baseline();
    let big = cards::IslandFonts::resolve(&Typography::new(18.), &UiParams::baseline());
    assert_eq!((big.title, big.plugin, big.message), (18., 18., 17.));
    assert_eq!((big.weather_temp_folded, big.weather_temp_expanded), (23., 25.));
    assert_eq!((big.weather_cond_folded, big.weather_cond_expanded), (17., 18.));
    assert_eq!((big.weather_detail_folded, big.weather_detail_expanded), (17., 16.));
    assert_eq!((big.weather_hour_folded, big.weather_hour_expanded, big.weather_forecast), (17., 16., 16.));
    assert_eq!((big.hover_title, big.hover_artist, big.hover_meta), (18., 17., 16.));
    assert_eq!((big.music_title, big.music_source, big.music_time), (18., 17., 16.));
    assert_eq!((big.lyric_current, big.lyric_other, big.capsule_count, big.capsule_time), (18., 17., 17., 16.));
    assert_eq!((big.collect_title, big.collect_detail, big.collect_subtitle), (17., 16., 17.));
    assert_eq!((big.weather_glyph_folded, big.weather_glyph_expanded), (24., 28.), "非文本图形保持绝对尺寸");
    // 天气折叠/展开共用键：显式 +4 同时替代两形态默认 Δ（+5/+7），不是叠加。
    let overridden = UiParams::build(&std::collections::BTreeMap::new(), &std::collections::BTreeMap::from([
        ("island.card.title.fontOffset".to_string(), 2.),
        ("island.card.plugin.fontOffset".to_string(), -2.),
        ("island.card.message.fontOffset".to_string(), 1.),
        ("island.card.weather.tempFontOffset".to_string(), 4.),
        ("island.card.weather.condFontOffset".to_string(), 1.),
        ("island.card.weather.detailFontOffset".to_string(), -1.),
    ]), &std::collections::BTreeMap::new());
    let fixed = cards::IslandFonts::resolve(&Typography::new(18.), &overridden);
    assert_eq!((fixed.title, fixed.plugin, fixed.message), (20., 16., 19.), "标题/插件/消息显式差值取代各自默认 Δ");
    assert_eq!((fixed.weather_temp_folded, fixed.weather_temp_expanded), (22., 22.));
    assert_eq!((fixed.weather_cond_folded, fixed.weather_cond_expanded), (19., 19.));
    assert_eq!((fixed.weather_detail_folded, fixed.weather_detail_expanded), (17., 17.));
    let messages = overridden.report(&["island.card.weather"]);
    assert!(!messages.iter().any(|message| message.contains("不同的默认值")), "折叠/展开共键默认差值不误报：{messages:?}");

    let base = fixture();
    // 天气：两形态高度都增长；小时行盒、日预报行盒与绘制矩形取自同一份实测布局。
    let weather = &base[1].body;
    let small_folded = IslandCard::prepared("official.weather", "天气", weather.clone(), true, &small, &mut cards::DirectMeasure).unwrap();
    assert!((small_folded.height - 128.).abs() < 0.01);
    let mut folded = IslandCard::prepared("official.weather", "天气", weather.clone(), true, &big, &mut cards::DirectMeasure).unwrap();
    assert!(folded.height > small_folded.height);
    let r = Rect::new(0., 0., 400., folded.height);
    let strip = folded.weather_hour_area(r).unwrap();
    let list = frame(&folded);
    let hour_rows: Vec<_> = list.commands().iter().filter_map(|cmd| match cmd {
        DrawCommand::Caption { rect, text, .. } if (text.ends_with('°') && text != "26°") || (text.len() == 5 && text.as_bytes().get(2) == Some(&b':')) => Some(*rect),
        _ => None,
    }).collect();
    assert!(hour_rows.len() >= 2 && hour_rows.len() % 2 == 0, "折叠天气每个可见小时格各含时间与温度：{}；放不下的完整小时留给横向滚动", hour_rows.len());
    for row in &hour_rows {
        assert_eq!(row.height, 22., "17 字号实测行高");
        assert!(row.y >= strip.y - 0.01 && row.bottom() <= strip.bottom() + 0.01);
    }
    let small_expanded = IslandCard::prepared("official.weather", "天气", weather.clone(), false, &small, &mut cards::DirectMeasure).unwrap();
    let small_folded_card = IslandCard::prepared("official.weather", "天气", weather.clone(), true, &small, &mut cards::DirectMeasure).unwrap();
    let _ = small_folded_card;
    assert!((small_expanded.height - 283.).abs() < 0.01);
    folded.apply(cards::Action::Fold);
    assert!(folded.height > small_expanded.height);
    let expanded = frame(&folded);
    let forecast: Vec<_> = expanded.commands().iter().filter_map(|cmd| match cmd {
        DrawCommand::Caption { rect, text, size, .. } if text == "10-01" || text == "diagnostic-forecast" => Some((*rect, *size)),
        _ => None,
    }).collect();
    assert_eq!(forecast.len(), 2);
    for (rect, size) in forecast {
        assert_eq!((rect.height, size), (21., 16.));
        assert!(rect.bottom() <= folded.height + 0.01);
    }

    // 插件：单行行盒按实测增长（13 基线 20，18 标准为 23）。
    let plugin_small = IslandCard::prepared("plugin.dsh-status", "DSH", cards::Body::Plugin("摘要".into()), false, &small, &mut cards::DirectMeasure).unwrap();
    let plugin_big = IslandCard::prepared("plugin.dsh-status", "DSH", cards::Body::Plugin("摘要".into()), false, &big, &mut cards::DirectMeasure).unwrap();
    assert!((plugin_small.height - 82.).abs() < 0.01);
    assert!((plugin_big.height - 85.).abs() < 0.01);

    // 消息：正文盒最少一行行盒（17 + 6），副行盒 16 + 3，行高 = 23 + 19 + 2；绘制与命中同源。
    let message_body = base[3].body.clone();
    let small_messages = IslandCard::prepared("official.island-messages", "消息通知", message_body.clone(), false, &small, &mut cards::DirectMeasure).unwrap();
    let big_messages = IslandCard::prepared("official.island-messages", "消息通知", message_body, false, &big, &mut cards::DirectMeasure).unwrap();
    assert!(big_messages.height > small_messages.height);
    assert!((cards::MessageRow::meta_height(&small) - 14.).abs() < 0.01);
    assert_eq!(cards::MessageRow::meta_height(&big), 19.);
    let r = Rect::new(0., 0., 400., big_messages.height);
    let b = big_messages.body_box(r);
    let big_message_list = frame(&big_messages);
    let body = big_message_list.commands().iter().find_map(|cmd| match cmd { DrawCommand::Text { rect, text, size, .. } if text == "条目0" => Some((*rect, *size)), _ => None }).expect("首条正文");
    assert_eq!((body.0.height, body.1), (23., 17.));
    assert_eq!(big_messages.hit(r, b.x + 40., b.y + 8.), None);
    assert!(matches!(big_messages.hit(r, b.right() - 14., b.y + 14.), Some(cards::Action::Dismiss(_))));

    // 音乐：卡头行盒、按钮、进度命中与歌词行盒一起下移；歌词按当前行角色字号增长。
    let music_body = base[0].body.clone();
    let small_music = IslandCard::prepared("official.music-control", "音乐", music_body.clone(), false, &small, &mut cards::DirectMeasure).unwrap();
    let big_music = IslandCard::prepared("official.music-control", "音乐", music_body, false, &big, &mut cards::DirectMeasure).unwrap();
    assert!(big_music.height > small_music.height);
    let header = big_music.music_header();
    assert!(header > 88.);
    let r = Rect::new(0., 0., 400., big_music.height);
    let b = big_music.body_box(r);
    let buttons = big_music.music_buttons(b);
    assert_eq!(buttons[0].y, b.y + header - 28.);
    assert_eq!(big_music.music_seek_box(b).y, b.y + header + 2.);
    assert_eq!(big_music.hit(r, buttons[1].x + 14., buttons[1].y + 14.), Some(cards::Action::Playback));
    assert_eq!(big_music.hit(r, buttons[2].x + 14., buttons[2].y + 14.), None, "样本只启用播放键");
    let big_music_list = frame(&big_music);
    let lyric = big_music_list.commands().iter().find_map(|cmd| match cmd { DrawCommand::Caption { rect, text, size, .. } if text == "当前句" => Some((*rect, *size)), _ => None }).expect("当前歌词");
    assert_eq!((lyric.0.height, lyric.1), (big.lyric_current + 5., big.lyric_current));
    let title = big_music_list.commands().iter().any(|cmd| matches!(cmd, DrawCommand::Caption { text, size, .. } if text == "晴天" && *size == 18.));
    assert!(title, "曲名按标题角色最终字号绘制");

    // 收集：文本行盒随标题/详情角色增长，卡片高度等于最后一个网格矩形底边 + 固定卡头。
    let collect_body = base[2].body.clone();
    let small_collect = IslandCard::prepared("official.collect-box", "收集箱", collect_body.clone(), false, &small, &mut cards::DirectMeasure).unwrap();
    let big_collect = IslandCard::prepared("official.collect-box", "收集箱", collect_body, false, &big, &mut cards::DirectMeasure).unwrap();
    assert!(big_collect.height > small_collect.height);
    let cards::Body::Collect { items, limit } = &big_collect.body else { unreachable!() };
    let last_bottom = cards::collect_rects(items, if big_collect.folded { *limit } else { 50 }, &big).last().unwrap().bottom();
    assert!((big_collect.height - (62. + last_bottom)).abs() < 0.01);
    let big_collect_list = frame(&big_collect);
    let collect_title = big_collect_list.commands().iter().find_map(|cmd| match cmd { DrawCommand::Caption { rect, text, size, .. } if text == "诊断便笺" => Some((*rect, *size)), _ => None }).expect("收集标题");
    let collect_detail = big_collect_list.commands().iter().find_map(|cmd| match cmd { DrawCommand::Caption { rect, text, size, .. } if text == "这是只读示意文本" => Some((*rect, *size)), _ => None }).expect("收集摘要");
    assert_eq!((collect_title.0.height, collect_title.1), (23., 17.));
    assert_eq!((collect_detail.0.height, collect_detail.1), (23., 16.));
}

/// 标准 18 字号下，两形态的小时列宽必须容纳实测的完整时间与温度，不出现省略号截断。
#[test]
fn weather_hour_labels_fit_measured_columns_at_standard_18()
{
    use crate::native_ui::render::typography::Typography;
    use crate::native_ui::render::ui_params::UiParams;
    let base = fixture();
    let weather = base[1].body.clone();
    let small = cards::IslandFonts::baseline();
    let big = cards::IslandFonts::resolve(&Typography::new(18.), &UiParams::baseline());
    for (fonts, folded) in [(&small, true), (&small, false), (&big, true), (&big, false)]
    {
        let card = IslandCard::prepared("official.weather", "天气", weather.clone(), folded, fonts, &mut cards::DirectMeasure).unwrap();
        let hour_size = if folded { fonts.weather_hour_folded } else { fonts.weather_hour_expanded };
        let list = frame(&card);
        let mut seen = 0;
        for command in list.commands()
        {
            let DrawCommand::Caption { rect, text, size, .. } = command else { continue };
            if *size != hour_size
            {
                continue;
            }
            seen += 1;
            let natural = cards::Measure::width(&mut cards::DirectMeasure, text, &TextStyle::caption(*size, 400)).unwrap();
            assert!(natural <= rect.width + 0.01, "小时字号 {hour_size}、折叠={folded} 的 {text} 自然宽 {natural:.2} 超出列宽 {:.2}，会被截断", rect.width);
        }
        assert!(seen >= 4, "折叠={folded} 应至少绘出一格的小时时间与温度");
    }
    // 标准 18：放不下的完整小时留在横向滚动里；滚至末端时最后一个有效小时须完整可见。
    let last_time = match &base[1].body
    {
        cards::Body::Weather { hours, .. } => hours.last().unwrap().time.clone(),
        _ => panic!("应为天气卡"),
    };
    for folded in [true, false]
    {
        let mut card = IslandCard::prepared("official.weather", "天气", weather.clone(), folded, &big, &mut cards::DirectMeasure).unwrap();
        let r = Rect::new(0., 0., 400., card.height);
        let strip = card.weather_hour_area(r).unwrap();
        assert!(card.weather_hour_bar(r).is_some(), "折叠={folded} 在标准 18 下放不下全部小时，应有横向滚动条");
        assert!(card.set_weather_hour_fraction(r, 1.), "滚至最末有效小时");
        let list = frame(&card);
        let last = list.commands().iter().find_map(|command| match command
        {
            DrawCommand::Caption { rect, text, .. } if text == &last_time => Some(*rect),
            _ => None,
        }).unwrap_or_else(|| panic!("滚动到末端后应见最后一个有效小时 {last_time}"));
        assert!((last.right() - strip.right()).abs() < 0.02, "末端小时右沿对齐滚动条轨道：{} vs {}", last.right(), strip.right());
    }
}

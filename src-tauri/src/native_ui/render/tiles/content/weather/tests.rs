use super::*;
use crate::native_ui::render::ui_params::UiParams;

/// 一次预报只失效仍绑定这个来源+城市的实例；重复包及切换后的迟到包不覆盖画面。
#[test]
fn weather_event_updates_matching_bindings_without_disk()
{
    let tile = |id: &str, city: &str| serde_json::json!({"instanceId":id,"componentId":"official.weather","monitorId":"fixture","bounds":{"left":0,"top":0,"width":400,"height":200},"stateVersion":1,"state":{"weatherSource":"foreca","weatherCityId":city}});
    let mut scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({"schemaVersion":1,"revision":1,"fences":[],"unclassifiedItems":[],"components":[tile("one","A"),tile("two","A"),tile("other","B")]})).unwrap();
    let value = serde_json::json!({"source":"foreca","city":{"id":"A","name":"城市A","adm1":"","adm2":"","country":"","lat":"0","lon":"0","tz":"UTC","fxLink":""},"current":{"temperature":{"value":17},"condition":{"text":"阴"}}});
    let mut content = Content::default();
    assert!(content.apply_weather_event(&scene, 13, &value));
    for id in ["one", "two"]
    {
        assert_eq!(content.weather[id].temperature, "17°");
        assert_eq!(content.instance_epoch(id), 1);
    }
    assert_eq!(content.instance_epoch("other"), 0);
    assert!(!content.apply_weather_event(&scene, 13, &value));
    for c in &mut scene.components
    {
        c.state["weatherCityId"] = serde_json::json!("B");
    }
    assert!(!content.apply_weather_event(&scene, 13, &value));
}

/// 没有天气来源时仍使用实例的固定档与应用字号；旧的模式值不锁定自动布局。
#[test]
fn weather_reads_display_preferences_without_forecast()
{
    let state = WeatherState::new(Path::new("."));
    for (locked, mode, expected) in [(true, "hourly", Some(WeatherMode::Hourly)), (true, "daily", Some(WeatherMode::Daily)), (true, "full", Some(WeatherMode::Full)), (true, "invalid", Some(WeatherMode::Summary)), (false, "full", None)]
    {
        let w = Weather::read(&state, &serde_json::json!({"weatherModeFixed": locked, "weatherMode": mode}), 16);
        assert_eq!((w.font, w.fixed), (16., expected));
        assert_eq!(w.condition, "未选择天气来源");
    }
}

/// 人工温度只用于图元契约：最小内容高，窄/宽框都保留温度、状况、今天的范围且不越界。
#[test]
fn compact_weather_preserves_status_and_bounds()
{
    for width in [164., 649.]
    {
        let weather = Weather { font: 13., source: Source::Qweather, last_mode: std::cell::Cell::new(WeatherMode::Summary), presented: Default::default(), fixed: None, title: None, detail: None, footer: None, failure: None, temperature: "23°".into(), condition: "仅供测试的长天气描述".into(), code: Some("100".to_string()), today_range: Some("今天 10° – 20°".into()), hours: Vec::new(), days: Vec::new(), hourly_error: None, daily_error: None };
        let content = Content { clock: String::new().into(), collect: Vec::new(), collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., weather: HashMap::from([("id".to_string(), weather)]), ..Default::default() };
        let r = Rect::new(0., 0., width, 120.);
        let mut l = DrawList::new();
        content.draw(&mut l, "official.weather", "id", r, 28., Color::TRANSPARENT);
        let DrawCommand::PushClip { rect: clip } = l.commands()[0]
        else
        {
            panic!("missing clip")
        };
        let rows: Vec<_> = l
            .commands()
            .iter()
            .filter_map(|c| {
                if let DrawCommand::Caption { rect, text, size, weight, .. } = c
                {
                    Some((rect, text, size, weight))
                }
                else
                {
                    None
                }
            })
            .collect();
        // 比较真实 DWrite 未裁切文本宽度与该天气图元的行框，而非只看指令条数。
        use windows::{Win32::Graphics::DirectWrite::*, core::w};
        let _apt = crate::native_ui::render::host::ComApartment::enter().unwrap();
        let factory: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.unwrap();
        // 状况文字按调参定稿的默认字号（正文 13 时 10 DIP）测量，与绘制同一份默认值。
        let format = unsafe { factory.CreateTextFormat(w!("Microsoft YaHei UI"), None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, 10., w!("zh-CN")) }.unwrap();
        let text: Vec<u16> = rows[1].1.encode_utf16().collect();
        let layout = unsafe { factory.CreateTextLayout(&text, &format, 4096., 100.) }.unwrap();
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut metrics) }.unwrap();
        assert_eq!(metrics.width > rows[1].0.width + 0.1, width == 164., "box={width} text={} available={}", metrics.width, rows[1].0.width);
        assert_eq!(rows.len(), 3);
        for (rect, _, _, _) in &rows
        {
            assert!(rect.width > 0. && rect.height >= 12. && rect.x >= clip.x && rect.y >= clip.y && rect.bottom() <= clip.bottom() && rect.right() <= clip.right());
        }
        let (rect, temperature, size, weight) = rows[0];
        assert_eq!((*size, *weight), (40., 400));
        assert!(rect.width > crate::native_ui::render::text_metrics::caption_width(temperature, *size, *weight));
        assert!(rect.height >= crate::native_ui::render::text_metrics::wrapped_height(temperature, *size, *weight, rect.width));
        assert_eq!(rows[1].1, "仅供测试的长天气描述");
        assert_eq!(rows[2].1, "今天 10° – 20°");
        assert!(rows[2].0.y >= rows[1].0.bottom());
    }
}

/// 四个显式档位都用实测尺寸装温度；96/120/144 DPI 的可用盒换算不改变文字字号。
#[test]
fn current_temperature_has_room_for_its_natural_width_and_height()
{
    use crate::native_ui::render::{geometry::DpiScale, geometry_dump::keys, ui_params::UiParams};
    for dpi in [96, 120, 144]
    {
        let scale = DpiScale::new(dpi);
        for (mode, width, height) in [(WeatherMode::Summary, 168., 68.), (WeatherMode::Hourly, 380., 120.), (WeatherMode::Daily, 200., 300.), (WeatherMode::Full, 430., 320.)]
        {
            let mut weather = geometry_weather("就绪");
            weather.fixed = Some(mode);
            weather.temperature = "-12°".into();
            let content = Content { weather: HashMap::from([("id".into(), weather)]), ..Default::default() };
            let area = Rect::new(0., 0., scale.px_to_dip(scale.dip_to_px(width)), scale.px_to_dip(scale.dip_to_px(height)));
            let mut list = DrawList::new();
            content.draw_weather(&mut list, area, "id", Color::TRANSPARENT, &UiParams::baseline());
            let command = list.commands().iter().enumerate().find(|(i, _)| list.tag_at(*i) == Some(keys::WEATHER_CURRENT_TEMPERATURE)).unwrap().1;
            let DrawCommand::Caption { rect, text, size, weight, .. } = command
            else
            {
                panic!("当前温度必须有文字盒")
            };
            assert_eq!(*size, 40.);
            assert!(rect.width > caption_width(text, *size, *weight));
            assert!(rect.height >= crate::native_ui::render::text_metrics::wrapped_height(text, *size, *weight, rect.width));
            assert!(rect.right() <= area.right() && rect.bottom() <= area.bottom());
        }
    }
}

/// 供应商代码分组：晴/多云/阴/雨/雪/未知各自独立，未知不伪装晴。
#[test]
fn weather_glyph_kind_follows_official_code_ranges()
{
    use WeatherGlyphKind::{Clear, Overcast, Partly, Rain, Snow, Unknown};
    for (code, kind) in [(Some("100"), Clear), (Some("150"), Clear), (Some("101"), Partly), (Some("153"), Partly), (Some("104"), Overcast), (Some("305"), Rain), (Some("399"), Rain), (Some("404"), Rain), (Some("400"), Snow), (Some("499"), Snow), (Some("500"), Overcast), (Some("9999"), Unknown), (Some("abc"), Unknown), (None, Unknown)]
    {
        assert_eq!(weather_glyph_kind(Source::Qweather, code), kind, "代码 {code:?} 的种类");
    }
}

/// 天气图形按类别画不同图元：晴=太阳、雨=云加雨点、雪=云加雪花、未知=一条短横；
/// 图元都落在给定方框内，未知不画太阳。
#[test]
fn weather_glyph_draws_distinct_kinds_inside_bounds()
{
    let rect = Rect::new(10., 20., 28., 28.);
    let draw = |code: Option<&str>| {
        let mut list = DrawList::new();
        weather_glyph(&mut list, rect, Source::Qweather, code, Color::TRANSPARENT);
        list
    };
    let sun = draw(Some("100"));
    let rain = draw(Some("305"));
    let snow = draw(Some("400"));
    let unknown = draw(Some("9999"));
    assert_eq!(sun.commands().len(), 5, "太阳 = 1 描边 + 4 射线");
    assert_eq!(rain.commands().len(), 6, "雨 = 3 块云 + 3 个雨点，不画太阳");
    assert_eq!(snow.commands().len(), 9, "雪 = 3 块云 + 3 枚雪花（各两笔）");
    assert_eq!(unknown.commands().len(), 1, "未知只画一条短横");
    assert!(!unknown.commands().iter().any(|command| matches!(command, DrawCommand::StrokeRoundRect { .. })), "未知不画太阳圆");
    for list in [&sun, &rain, &snow, &unknown]
    {
        for command in list.commands()
        {
            let r = match command
            {
                DrawCommand::FillRoundRect { rect, .. } | DrawCommand::StrokeRoundRect { rect, .. } => rect,
                _ => continue,
            };
            assert!(r.x >= rect.x - 0.01 && r.y >= rect.y - 0.01 && r.right() <= rect.right() + 0.01 && r.bottom() <= rect.bottom() + 0.01, "图元越界：{r:?}");
        }
    }
}

/// 悬停/按下反馈：翻页按钮出现底色且按下更明显；滚动条滑块悬停/按下提高不透明度。
#[test]
fn hover_and_pressed_states_change_control_feedback()
{
    // 滚动条滑块：默认 45%，悬停 60%，按下 75%。
    let rows = (0..10).map(|index| CollectRow { title: format!("第{index}条"), summary: String::new(), source: Some(CollectSource::Markdown(String::new())), image: None }).collect::<Vec<_>>();
    let bar = Content { clock: String::new().into(), weather: HashMap::new(), collect: rows, collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    let area = Rect::new(10., 34., 180., 60.);
    let outer = Rect::new(0., 0., 200., 100.);
    let thumb_alpha = |content: &Content| {
        let mut list = DrawList::new();
        content.draw(&mut list, "official.collect-box", "c1", outer, 28., Color::TRANSPARENT);
        list.commands()
            .iter()
            .filter_map(|command| match command
            {
                DrawCommand::FillRoundRect { radius, color, .. } if (*radius - 2.).abs() < 0.01 => Some(color.to_unit()[3]),
                _ => None,
            })
            .next()
    };
    assert!((thumb_alpha(&bar).expect("应有滑块") - 0.45).abs() < 0.01);
    bar.set_hover("c1", Some("scrollbar"));
    assert!((thumb_alpha(&bar).expect("应有滑块") - 0.60).abs() < 0.01);
    bar.set_pressed("c1", Some("scrollbar"));
    assert!((thumb_alpha(&bar).expect("应有滑块") - 0.75).abs() < 0.01);
    let _ = area;
}

/// 完整、侧排和紧凑档共用连续偏移，右端最后一格完整可见。
#[test]
fn hourly_scroll_reaches_the_last_hour_without_paging()
{
    let content = Content { weather: HashMap::from([("id".into(), geometry_weather("就绪"))]), ..Default::default() };
    for (width, height) in [(454., 372.), (404., 172.), (360., 280.)]
    {
        let outer = Rect::new(0., 0., width, height);
        let area = crate::native_ui::render::workspace_scene::component_area("official.weather", outer, 28.);
        let draw = || {
            let mut list = DrawList::new();
            content.draw(&mut list, "official.weather", "id", outer, 28., Color::TRANSPARENT);
            list
        };
        let hour = |list: &DrawList, time: &str| {
            list.commands().iter().find_map(|cmd| match cmd
            {
                DrawCommand::Caption { rect, text, .. } if text == time => Some(*rect),
                _ => None,
            })
        };
        content.set_weather_scroll_fraction("id", area, 0.);
        let first = draw();
        let start = hour(&first, "00:00").unwrap().x;
        assert!(hour(&first, "‹").is_none() && hour(&first, "›").is_none());
        assert!(content.scroll_weather("id", area, 3.5));
        assert!((hour(&draw(), "00:00").unwrap().x - start + 3.5).abs() < 0.01);
        content.set_weather_scroll_fraction("id", area, 2.);
        assert!(!content.scroll_weather("id", area, 99.));
        let (track, thumb) = content.weather_scrollbar("id", area).unwrap();
        assert!((thumb.right() - track.right()).abs() < 0.01);
        assert!((hour(&draw(), "23:00").unwrap().right() - track.right()).abs() < 0.01);
    }
}

/// 小时列宽由可读内容宽决定：默认字号下比旧 56 DIP 更紧凑，字号放大仍不裁时间，且容得下 1.8 倍图标。
#[test]
fn hourly_columns_are_compact_and_keep_text_readable()
{
    assert!((HOUR_GLYPH - 28.8).abs() < 0.01, "小时图标是 16 DIP 的 1.8 倍：{HOUR_GLYPH}");
    for font in [12., 13., 15., 18.]
    {
        let cell = hour_stride(454., 24, font) - HOUR_CELL_GAP;
        let time = crate::native_ui::render::text_metrics::caption_width("00:00", (font - 2.).max(11.), 400);
        assert!(cell >= time + 2. * HOUR_CELL_PAD - 0.01, "字号 {font} 的小时格不能裁时间：{cell} < {time}");
        assert!(cell >= HOUR_GLYPH, "字号 {font} 的小时格要容得下 1.8 倍图标");
    }
    let stride = hour_stride(454., 24, 13.);
    assert!(stride - HOUR_CELL_GAP < 40., "默认字号列宽应收紧到上一轮的约 46 DIP 以下：{stride}");
    assert!((454. + HOUR_CELL_GAP) / stride >= 8., "默认字号一行至少排 8 个可读小时");
    assert_eq!((HOUR_CELL_PAD, HOUR_CELL_GAP), (4., 4.), "列内边距与列间距比上一轮各再收 1–2 DIP");
}

/// 1.8 倍图标不挤压文字、行高不越界：时间在上、图标居中、温度在下，整行落在内容盒内。
#[test]
fn hourly_row_grows_with_the_bigger_glyph_and_stays_inside_the_content_box()
{
    let content = Content { weather: HashMap::from([("id".into(), geometry_weather("就绪"))]), ..Default::default() };
    for (width, height) in [(454., 372.), (404., 172.), (360., 280.)]
    {
        let outer = Rect::new(0., 0., width, height);
        let area = crate::native_ui::render::workspace_scene::component_area("official.weather", outer, 28.);
        let weather = &content.weather["id"];
        let layout = weather_layout::Layout::new(area, weather);
        let hourly = layout.hourly.expect("这三种尺寸都应有小时模块");
        assert!(hourly.bottom() <= area.bottom() + 0.01, "{width}×{height} 小时模块不能越出内容盒：{hourly:?} / {area:?}");
        let mut list = DrawList::new();
        content.draw(&mut list, "official.weather", "id", outer, 28., Color::TRANSPARENT);
        let caption = |time: &str| {
            list.commands().iter().find_map(|command| match command
            {
                DrawCommand::Caption { rect, text, .. } if text == time => Some(*rect),
                _ => None,
            })
        };
        let (Some(start), Some(end)) = (caption("00:00"), caption("2°"))
        else
        {
            panic!("{width}×{height}：应有首个小时的时间与温度")
        };
        assert!(start.y >= hourly.y - 0.01 && start.bottom() <= hourly.bottom() + 0.01, "时间行在模块内：{start:?} / {hourly:?}");
        assert!(end.y >= start.bottom() && end.bottom() <= hourly.bottom() + 0.01, "温度行在时间下方且不越界：{start:?} {end:?} / {hourly:?}");
    }
}

/// 滚动条拖动换算：按下不跳、拖动 1:1 跟手、拖出两端夹紧；按下与拖动共用同一份换算。
#[test]
fn hourly_bar_drag_keeps_the_grab_point_and_follows_the_pointer()
{
    let content = Content { weather: HashMap::from([("id".into(), geometry_weather("就绪"))]), ..Default::default() };
    let area = crate::native_ui::render::workspace_scene::component_area("official.weather", Rect::new(0., 0., 454., 372.), 28.);
    let (track, thumb) = content.weather_scrollbar("id", area).expect("应显示滚动条");
    let press = (thumb.x + thumb.width / 2., thumb.y + thumb.height / 2.);
    let grab = weather_bar_grab(track, thumb, press);
    assert!((grab - thumb.width / 2.).abs() < 0.01, "按在滑块中部应保持抓取点");
    // 按下本身不应让滑块跳位（位置仍等于按下点换算出的滑块起点）。
    content.set_weather_scroll_fraction("id", area, weather_bar_fraction(track, thumb, press.0, grab));
    let (_, pressed) = content.weather_scrollbar("id", area).unwrap();
    assert!((pressed.x - thumb.x).abs() < 0.01, "按下不能跳位：{} → {}", thumb.x, pressed.x);
    let (_, before) = content.weather_scrollbar("id", area).unwrap();
    // 向右拖 40 DIP：滑块跟指针 1:1，不是按滚动上限放大。
    assert!(content.set_weather_scroll_fraction("id", area, weather_bar_fraction(track, thumb, press.0 + 40., grab)));
    let (_, after) = content.weather_scrollbar("id", area).unwrap();
    assert!((after.x - before.x - 40.).abs() < 0.01, "滑块应跟手 40 DIP：{} → {}", before.x, after.x);
    // 拖出轨道右端：夹在末端，最后一小时完整可见。
    content.set_weather_scroll_fraction("id", area, weather_bar_fraction(track, thumb, press.0 + 10_000., grab));
    let (_, end) = content.weather_scrollbar("id", area).unwrap();
    assert!((end.right() - track.right()).abs() < 0.01, "拖出右端应停在末端");
    // 按在轨道空白处：滑块中心对齐指针（不是按抓取点）。
    content.set_weather_scroll_fraction("id", area, 0.);
    let (face, tip) = content.weather_scrollbar("id", area).unwrap();
    let blank = (face.x + face.width * 0.6, face.y + face.height / 2.);
    let grab = weather_bar_grab(face, tip, blank);
    assert!((grab - tip.width / 2.).abs() < 0.01, "按轨道空白处应让滑块居中");
    content.set_weather_scroll_fraction("id", area, weather_bar_fraction(face, tip, blank.0, grab));
    let (_, centered) = content.weather_scrollbar("id", area).unwrap();
    assert!((centered.x + centered.width / 2. - blank.0).abs() < 0.01, "滑块中心应对齐按下点");
}

/// 逐模块错误：空列表用错误原因代替通用占位；没有错误时仍是通用占位。
#[test]
fn weather_module_errors_replace_generic_placeholders()
{
    let weather = Weather { font: 13., source: Source::Qweather, last_mode: std::cell::Cell::new(WeatherMode::Summary), presented: Default::default(), fixed: None, title: None, detail: None, footer: None, failure: None, temperature: "--".into(), condition: "当前天气暂不可用".into(), code: None, today_range: None, hours: Vec::new(), days: Vec::new(), hourly_error: Some("小时接口限流".into()), daily_error: Some("日预报暂缺".into()) };
    let content = Content { clock: String::new().into(), collect: Vec::new(), collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., weather: HashMap::from([("id".to_string(), weather)]), ..Default::default() };
    let captions = |area: Rect| {
        let mut list = DrawList::new();
        content.draw(&mut list, "official.weather", "id", area, 28., Color::TRANSPARENT);
        list.commands()
            .iter()
            .filter_map(|command| match command
            {
                DrawCommand::Caption { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let hourly = captions(Rect::new(0., 0., 404., 172.));
    assert!(hourly.contains(&"小时接口限流".to_string()), "小时空的错误原因应显示：{hourly:?}");
    assert!(!hourly.contains(&"小时预报暂不可用".to_string()), "有原因时不再显示通用占位");
    let daily = captions(Rect::new(0., 0., 224., 352.));
    assert!(daily.contains(&"日预报暂缺".to_string()), "日预报错误原因应显示：{daily:?}");
    assert!(!daily.contains(&"日预报暂不可用".to_string()), "有原因时不再显示通用占位");
    // 没有错误原因时仍是通用占位。
    let plain = Weather { hourly_error: None, daily_error: None, ..weather_fields() };
    let content = Content { clock: String::new().into(), collect: Vec::new(), collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., weather: HashMap::from([("id".to_string(), plain)]), ..Default::default() };
    let mut list = DrawList::new();
    content.draw(&mut list, "official.weather", "id", Rect::new(0., 0., 404., 172.), 28., Color::TRANSPARENT);
    assert!(list.commands().iter().any(|command| matches!(command, DrawCommand::Caption { text, .. } if text == "小时预报暂不可用")));
}

/// 空天气（无任何模块）的字段默认值，供上面的用例复用。
fn weather_fields() -> Weather { Weather { font: 13., source: Source::Qweather, last_mode: std::cell::Cell::new(WeatherMode::Summary), presented: Default::default(), fixed: None, title: None, detail: None, footer: None, failure: None, temperature: "--".into(), condition: "当前天气暂不可用".into(), code: None, today_range: None, hours: Vec::new(), days: Vec::new(), hourly_error: None, daily_error: None } }

/// 日预报把今天标成「今天」；完整预报带小时预报与 7 天预报两个模块标题。
#[test]
fn weather_daily_marks_today_and_full_has_module_titles()
{
    let weather = Weather { font: 13., source: Source::Qweather, last_mode: std::cell::Cell::new(WeatherMode::Summary), presented: Default::default(), fixed: None, title: None, detail: None, footer: None, failure: None, temperature: "23°".into(), condition: "多云".into(), code: Some("100".into()), today_range: Some("今天 10°–21°".into()), hours: vec![WeatherHour { time: "14:00".into(), code: Some("100".into()), temperature: "25°".into() }], days: vec![WeatherDay { description: "多云".into(), weekday: "周三".into(), is_today: true, code: Some("100".into()), range: "10° / 21°".into() }, WeatherDay { description: "多云".into(), weekday: "周四".into(), is_today: false, code: Some("101".into()), range: "9° – 19°".into() }], hourly_error: None, daily_error: None };
    let content = Content { clock: String::new().into(), collect: Vec::new(), collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., weather: HashMap::from([("id".to_string(), weather)]), ..Default::default() };
    let mut daily = DrawList::new();
    content.draw(&mut daily, "official.weather", "id", Rect::new(0., 0., 224., 360.), 28., Color::TRANSPARENT);
    let daily_texts: Vec<&str> = daily
        .commands()
        .iter()
        .filter_map(|command| match command
        {
            DrawCommand::Caption { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(daily_texts.contains(&"今天"), "日预报首行应是今天：{daily_texts:?}");
    assert!(daily_texts.contains(&"周四"), "其余行仍是星期：{daily_texts:?}");
    let mut full = DrawList::new();
    content.draw(&mut full, "official.weather", "id", Rect::new(0., 0., 454., 400.), 28., Color::TRANSPARENT);
    let full_texts: Vec<&str> = full
        .commands()
        .iter()
        .filter_map(|command| match command
        {
            DrawCommand::Caption { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(full_texts.contains(&"小时预报"), "完整预报应有小时预报标题：{full_texts:?}");
    assert!(full_texts.contains(&"7 天预报"), "完整预报应有 7 天预报标题：{full_texts:?}");
}

/// 模块选择按内容区尺寸的优先级链：完整 → 7 天 → 小时 → 摘要，宽高必须同时满足。
#[test]
fn weather_mode_follows_size_thresholds()
{
    assert_eq!(weather_mode(429., 320.), WeatherMode::Daily, "差 1 DIP 就不是完整预报");
    assert_eq!(weather_mode(430., 319.), WeatherMode::Daily);
    assert_eq!(weather_mode(430., 320.), WeatherMode::Full);
    assert_eq!(weather_mode(199., 300.), WeatherMode::Summary, "7 天不成、又不是小时尺寸时退到摘要");
    assert_eq!(weather_mode(200., 300.), WeatherMode::Daily);
    assert_eq!(weather_mode(380., 120.), WeatherMode::Hourly);
    assert_eq!(weather_mode(379., 120.), WeatherMode::Summary);
    assert_eq!(weather_mode(168., 68.), WeatherMode::Summary);
}

/// 整包预报解析：当前、今天范围、小时与日预报；缺失的模块留空，不补假值。
#[test]
fn weather_parses_current_hours_and_days()
{
    let tz = "Asia/Shanghai".parse::<chrono_tz::Tz>().unwrap();
    let today = chrono::Utc::now().with_timezone(&tz).date_naive();
    let start = format!("{}T00:00:00+08:00", today);
    let hour = format!("{}T14:00:00+08:00", today);
    let value = serde_json::json!({
        "current": { "temperature": { "value": 23.4 }, "condition": { "text": "多云", "code": "100" } },
        "hourly": { "hours": [{ "forecastTime": hour, "temperature": { "value": 24.6 }, "condition": { "text": "晴", "code": "100" } }] },
        "daily": { "days": [{ "forecastStartTime": start, "temperatureMin": { "value": 10.2 }, "temperatureMax": { "value": 20.8 }, "daytime": { "condition": { "text": "多云", "code": "101" } } }] }
    });
    let weather = Weather::from_forecast(&value, tz);
    assert_eq!(weather.temperature, "23°");
    assert_eq!(weather.condition, "多云");
    assert_eq!(weather.today_range.as_deref(), Some("今天 10°–21°"));
    assert_eq!(weather.hours.len(), 1);
    assert_eq!(weather.hours[0].time, "14:00");
    assert_eq!(weather.hours[0].temperature, "25°");
    assert_eq!(weather.hours[0].code.as_deref(), Some("100"), "小时天气代码被保留");
    assert_eq!(weather.days.len(), 1);
    assert_eq!(weather.days[0].range, "10° / 21°");
    assert!(weather.days[0].is_today, "今天的日预报要标出来");
    assert_eq!(weather.days[0].code.as_deref(), Some("101"), "日预报代码被保留");
    // 模块错误进预览 / 绘制：解析时原样保留。
    let with_errors = Weather::from_forecast(&serde_json::json!({ "moduleErrors": { "hourly": "小时接口限流", "daily": "日预报暂缺" } }), tz);
    assert_eq!(with_errors.hourly_error.as_deref(), Some("小时接口限流"));
    assert_eq!(with_errors.daily_error.as_deref(), Some("日预报暂缺"));
    // 没有当前与日预报时保留占位句，不编造数字。
    let empty = Weather::from_forecast(&serde_json::json!({}), tz);
    assert_eq!(empty.temperature, "--");
    assert_eq!(empty.today_range, None);
    assert!(empty.hours.is_empty() && empty.days.is_empty());
}

/// 供应商示例允许省略秒（`YYYY-MM-DDTHH:MM+08:00`）：小时时间标签与「今天」标记同样要成立，
/// 与来源校验、缓存刷新窗口走同一条解析入口。
#[test]
fn weather_parses_supplier_times_without_seconds()
{
    let tz = "Asia/Shanghai".parse::<chrono_tz::Tz>().unwrap();
    let today = chrono::Utc::now().with_timezone(&tz).date_naive();
    let value = serde_json::json!({
        "hourly": { "hours": [{ "forecastTime": format!("{}T14:00+08:00", today), "temperature": { "value": 24.6 }, "condition": { "text": "晴", "code": "100" } }] },
        "daily": { "days": [{ "forecastStartTime": format!("{}T00:00+08:00", today), "temperatureMin": { "value": 10.2 }, "temperatureMax": { "value": 20.8 }, "daytime": { "condition": { "text": "多云", "code": "101" } } }] }
    });
    let weather = Weather::from_forecast(&value, tz);
    assert_eq!(weather.hours[0].time, "14:00", "省略秒的小时时间要显示真实时刻");
    assert!(weather.days[0].is_today, "省略秒的日起始时间仍要认出今天");
    assert_eq!(weather.today_range.as_deref(), Some("今天 10°–21°"));
}

/// 实机反馈：默认 360×280 建出的天气格（内容区 336×228）只显示当前天气。
/// 摘要档现在在放得下时补出紧凑小时条与横向 7 天，两个模块都不能压到底栏。
#[test]
fn summary_mode_fills_hourly_and_seven_day_at_default_tile_size()
{
    let weather = Weather { font: 13., source: Source::Qweather, last_mode: std::cell::Cell::new(WeatherMode::Summary), presented: Default::default(), fixed: None, title: None, detail: None, footer: Some("和风 · 10:00 更新".into()), failure: None, temperature: "3°".into(), condition: "晴".into(), code: Some("100".into()), today_range: Some("今天 -3°–6°".into()), hours: (0..24).map(|i| WeatherHour { time: format!("{i:02}:00"), code: Some("100".into()), temperature: "5°".into() }).collect(), days: (0..7).map(|i| WeatherDay { description: "多云".into(), weekday: ["周一", "周二", "周三", "周四", "周五", "周六", "周日"][i].into(), is_today: i == 0, code: Some("101".into()), range: "1° / 9°".into() }).collect(), hourly_error: None, daily_error: None };
    let layout = weather_layout::Layout::new(Rect::new(0., 0., 336., 228.), &weather);
    let hourly = layout.hourly.expect("默认尺寸下应画紧凑小时条");
    let daily = layout.daily.expect("默认尺寸下应画横向 7 天");
    assert!(layout.compact, "默认尺寸走摘要档的紧凑模块");
    assert!(hourly.bottom() <= 228. - 18. + 0.01, "小时条不能压到底栏：{hourly:?}");
    assert!(daily.bottom() <= 228. - 18. + 0.01, "7 天不能压到底栏：{daily:?}");
    // 真正画出图元与文字，而不是只算了盒子：真实 360×280 格子上走同一条绘制入口。
    let content = Content { clock: String::new().into(), collect: Vec::new(), collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., weather: HashMap::from([("id".to_string(), weather)]), ..Default::default() };
    let mut list = DrawList::new();
    content.draw(&mut list, "official.weather", "id", Rect::new(0., 0., 360., 280.), 28., Color::TRANSPARENT);
    let texts: Vec<&str> = list
        .commands()
        .iter()
        .filter_map(|command| match command
        {
            DrawCommand::Caption { text, .. } | DrawCommand::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(texts.contains(&"00:00"), "小时标签要出现：{texts:?}");
    assert_eq!(texts.iter().filter(|text| ["今天", "周一", "周二", "周三", "周四", "周五", "周六", "周日"].contains(text)).count(), 7, "7 天都要画出来：{texts:?}");
}

/// 显式固定「摘要」必须保持摘要：即使用户把格子放大到能放下紧凑模块，也不自动补预报。
#[test]
fn fixed_summary_stays_summary_even_with_room()
{
    let weather = Weather { font: 13., source: Source::Qweather, last_mode: std::cell::Cell::new(WeatherMode::Summary), presented: Default::default(), fixed: Some(WeatherMode::Summary), title: None, detail: None, footer: None, failure: None, temperature: "3°".into(), condition: "晴".into(), code: Some("100".into()), today_range: Some("今天 -3°–6°".into()), hours: (0..24).map(|i| WeatherHour { time: format!("{i:02}:00"), code: Some("100".into()), temperature: "5°".into() }).collect(), days: (0..7).map(|i| WeatherDay { description: "多云".into(), weekday: ["周一", "周二", "周三", "周四", "周五", "周六", "周日"][i].into(), is_today: i == 0, code: Some("101".into()), range: "1° / 9°".into() }).collect(), hourly_error: None, daily_error: None };
    let layout = weather_layout::Layout::new(Rect::new(0., 0., 336., 228.), &weather);
    assert!(!layout.compact, "固定摘要不补紧凑模块");
    assert!(layout.hourly.is_none() && layout.daily.is_none(), "固定摘要只画当前天气");
}

/// 同一组数字在两家来源的含义不同：彩云的云量档 0..=4、310/321/332 要和和风分开解释；
/// 和风没有定义的数字（0/1/2/332）保持未知，不伪装晴天。
#[test]
fn weather_glyph_kind_is_source_aware_for_foreca_codes()
{
    use WeatherGlyphKind::{Clear, Overcast, Partly, Rain, Snow, Unknown};
    for (code, kind) in [("0", Clear), ("1", Partly), ("2", Partly), ("3", Overcast), ("4", Overcast), ("310", Rain), ("321", Rain), ("332", Snow), ("300", Rain), ("342", Snow)]
    {
        assert_eq!(weather_glyph_kind(Source::Foreca, Some(code)), kind, "彩云 {code} 的种类");
    }
    // 相同数字、不同来源：彩云 2 是少云；和风 2 未定义 → 未知。
    assert_eq!(weather_glyph_kind(Source::Foreca, Some("2")), Partly);
    assert_eq!(weather_glyph_kind(Source::Qweather, Some("2")), Unknown);
    // 332：彩云为降雪；和风未定义。
    assert_eq!(weather_glyph_kind(Source::Foreca, Some("332")), Snow);
    assert_eq!(weather_glyph_kind(Source::Qweather, Some("332")), Unknown);
    // 310 两家都算降水（和风暴雨、彩云阵雨），种类一致但依据不同分段。
    assert_eq!(weather_glyph_kind(Source::Qweather, Some("310")), Rain);
}

/// 回归（真机）：天气小时条要能按住拖动。
///
/// 复现实机 449×182 的天气格：绘制出来的小时条轨道与命中几何同源；轨道与整条小时列
/// （时间/温度行）都登记为 `weather-scrollbar`，按在小时列上不跳位、拖动 1:1 跟手。
#[test]
fn hourly_strip_is_a_draggable_scroll_surface_not_only_the_thin_bar()
{
    use crate::native_ui::render::geometry::{DpiScale, HostGeometry, PixelRect};
    use crate::native_ui::render::input::{HitScene, TargetKind};
    use crate::native_ui::render::workspace_scene::{component_content_box, component_control_at, scene_hits};
    const INSTANCE: &str = "official.weather.default";
    let mut weather = geometry_weather("就绪");
    weather.font = 13.;
    let content = Content { weather: HashMap::from([(INSTANCE.into(), weather)]), ..Default::default() };
    let p = ApplicationPreferences { weather_enabled: true, font_size: 13, ..Default::default() };
    let g = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, 1280, 720), DpiScale::new(96));
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
        "components": [{ "instanceId": INSTANCE, "componentId": "official.weather", "monitorId": "A", "bounds": { "left": 40, "top": 40, "width": 449, "height": 182 }, "stateVersion": 1, "state": {} }],
        "tileAppearances": { "component:official.weather.default": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": false, "autoExpand": false } }
    }))
    .expect("天气场景");
    let component = scene.components.iter().find(|component| component.instance_id == INSTANCE).expect("天气组件");
    let area = component_content_box(&scene, &p, "A", g, INSTANCE).expect("内容盒");
    let (track, thumb) = content.weather_scrollbar(INSTANCE, area).expect("24 小时应溢出并画出滑块");
    let hourly = weather_layout::Layout::new(area, &content.weather[INSTANCE]).hourly.expect("小时模块");
    // 绘制与命中同源：从正式绘制列表按标签取轨道细线，横向范围必须与命中轨道完全一致。
    let mut list = DrawList::new();
    content.draw(&mut list, "official.weather", INSTANCE, Rect::new(40., 40., 449., 182.), 28., Color::TRANSPARENT);
    let painted = list
        .commands()
        .iter()
        .enumerate()
        .find_map(|(index, command)| match command
        {
            DrawCommand::FillRoundRect { rect, .. } if list.tag_at(index) == Some(crate::native_ui::render::geometry_dump::keys::WEATHER_HOURLY_TRACK) => Some(*rect),
            _ => None,
        })
        .expect("应画出小时条轨道");
    assert!((painted.x - track.x).abs() < 0.01 && (painted.width - track.width).abs() < 0.01, "轨道绘制与命中同源：{painted:?} / {track:?}");
    assert!(painted.y >= track.y && painted.bottom() <= track.bottom(), "细线在 24 DIP 可抓取轨道内：{painted:?} / {track:?}");
    let control = |point: (f32, f32)| component_control_at(&scene, &p, g, component, &content, None, point);
    // 真机按下落在小时列的时间行上：必须登记成滚动条控件，scroll_drag 才会启动。
    let row_press = (hourly.x + 60., hourly.y + 48.);
    assert!(content.weather_hourly_contains(INSTANCE, area, row_press), "按下点应在小时模块内");
    assert_eq!(control(row_press).as_deref(), Some("weather-scrollbar"), "小时列可开始滚动拖动");
    assert_eq!(control((track.x + track.width / 2., track.y + track.height / 2.)).as_deref(), Some("weather-scrollbar"), "细线轨道同样可拖");
    // 常驻只查最上层组件：命中图必须把同一块天气登记在该点上，否则控件永远不可达。
    let top = HitScene::new(scene_hits(&scene, &p, "A", g, None, None, &UiParams::load(&p)), None).hit(row_press.0, row_press.1).expect("小时列应命中组件");
    assert_eq!((top.kind, top.id.as_str()), (TargetKind::Component, INSTANCE), "命中图最上层应是天气组件");
    assert_eq!(control((area.x + 8., area.y + 8.)).as_deref(), None, "当前天气区不接管滚动");
    // 细线离外壳底边还有内边距：下方的抓取带同样能起拖；最后 4 DIP 留给缩放手柄，不能被滚动条吃掉。
    assert_eq!(control((hourly.x + 60., area.bottom() + 3.)).as_deref(), Some("weather-scrollbar"), "细线下方的内边距在抓取带内");
    assert_eq!(control((hourly.x + 60., 222. - 2.)).as_deref(), None, "底部缩放手柄带不被滚动条接管");
    // 抓取偏移：按在小时列上保持当前比例（按下不跳位），随后拖动 40 DIP 滑块 1:1 跟手。
    let grab = weather_bar_grab(track, thumb, row_press);
    let before = content.weather_scrollbar(INSTANCE, area).expect("滑块").1;
    content.set_weather_scroll_fraction(INSTANCE, area, weather_bar_fraction(track, thumb, row_press.0, grab));
    let pressed = content.weather_scrollbar(INSTANCE, area).expect("滑块").1;
    assert!((pressed.x - before.x).abs() < 0.01, "按在小时列上不能跳位：{} → {}", before.x, pressed.x);
    content.set_weather_scroll_fraction(INSTANCE, area, weather_bar_fraction(track, thumb, row_press.0 + 40., grab));
    let moved = content.weather_scrollbar(INSTANCE, area).expect("滑块").1;
    assert!((moved.x - before.x - 40.).abs() < 0.01, "拖动应 1:1 跟手：{} → {}", before.x, moved.x);
    // 小时没有溢出时没有滚动条，也不接管拖动。
    let mut few = geometry_weather("就绪");
    few.font = 13.;
    few.hours.truncate(2);
    let few_content = Content { weather: HashMap::from([(INSTANCE.into(), few)]), ..Default::default() };
    assert_eq!(component_control_at(&scene, &p, g, component, &few_content, None, row_press).as_deref(), None, "没有溢出时不接管拖动");
}

/// 同一实例调大再还原：真实绘制结果与小时条命中一起重新排版，不沿用低档。
#[test]
fn weather_reflows_tuned_fonts_and_restores_auto_mode()
{
    use crate::native_ui::render::ui_params::UiParams;
    use std::collections::BTreeMap;
    let content = Content { weather: HashMap::from([("id".into(), geometry_weather("就绪"))]), ..Default::default() };
    let area = Rect::new(0., 0., 430., 320.);
    let draw = |params: &UiParams| {
        let mut list = DrawList::new();
        content.draw_weather(&mut list, area, "id", Color::TRANSPARENT, params);
        list
    };
    let baseline = UiParams::baseline();
    let base = draw(&baseline);
    assert_eq!(content.weather_display_mode("id"), Some((false, "full")));
    let base_bar = content.weather_scrollbar("id", area).unwrap();
    let large = UiParams::build(&BTreeMap::new(), &BTreeMap::new(), &BTreeMap::from([("official.weather.summary.temp.fontSize".into(), 64.), ("official.weather.summary.detail.fontSize".into(), 32.), ("official.weather.hourly.time.fontSize".into(), 32.), ("official.weather.hourly.temp.fontSize".into(), 32.), ("official.weather.daily.date.fontSize".into(), 32.), ("official.weather.daily.tempFontSize".into(), 32.)]));
    let large_frame = draw(&large);
    assert_ne!(content.weather_display_mode("id"), Some((false, "full")), "当前模块装不下时自动退档");
    let time = large_frame
        .commands()
        .iter()
        .find_map(|command| match command
        {
            DrawCommand::Caption { text, rect, size, .. } if text == "00:00" => Some((rect, size)),
            _ => None,
        })
        .unwrap();
    assert!(*time.1 == 32. && time.0.width >= caption_width("00:00", 32., 400), "时间列必须按实际字号量宽");
    let large_bar = content.weather_scrollbar("id", area).expect("使用实际布局的滚动条");
    assert_ne!(large_bar, base_bar);
    assert!(content.weather_hourly_contains("id", area, (time.0.x + 1., time.0.y + 1.)));
    assert_eq!(draw(&baseline).commands(), base.commands(), "调小后完整恢复同尺寸与内容");
    assert_eq!(content.weather_display_mode("id"), Some((false, "full")));
    assert_eq!(content.weather_scrollbar("id", area), Some(base_bar));
}

/// 当底栏宽度变小时，先省略来源，不缩窄仍能完整呈现的失败说明。
#[test]
fn weather_footer_keeps_failure_width_as_available_width_changes()
{
    let mut weather = geometry_weather("就绪");
    weather.fixed = Some(WeatherMode::Summary);
    weather.footer = Some("超长的供应商和更新时间".repeat(20));
    weather.failure = Some("读取失败".into());
    let content = Content { weather: HashMap::from([("id".into(), weather)]), ..Default::default() };
    let measure = |width| {
        let mut list = DrawList::new();
        content.draw_weather(&mut list, Rect::new(0., 0., width, 140.), "id", Color::TRANSPARENT, &crate::native_ui::render::ui_params::UiParams::baseline());
        let get = |pick: fn(&str) -> bool| {
            list.commands()
                .iter()
                .find_map(|command| match command
                {
                    DrawCommand::Caption { rect, text, .. } if pick(text) => Some(*rect),
                    _ => None,
                })
                .unwrap()
        };
        (get(|s| s.starts_with("超长")), get(|s| s == "读取失败"))
    };
    let (narrow, narrow_error) = measure(168.);
    let (wide, wide_error) = measure(250.);
    assert_eq!(narrow_error.width, wide_error.width);
    assert!(narrow_error.width > caption_width("读取失败", 11., 400));
    assert!(wide.width > narrow.width && narrow.right() < narrow_error.x && wide.right() < wide_error.x);
}

/// 元素键只改指定文字尺寸：小时时间用覆盖值，其它文字保持默认；读取记录供浮层清单使用。
#[test]
fn element_font_sizes_are_scoped()
{
    let content = Content { weather: HashMap::from([("id".into(), geometry_weather("就绪"))]), ..Default::default() };
    // 留足高度，让本测试只核对键的作用范围，不触发自动退档（另有退档测试）。
    let area = Rect::new(0., 0., 454., 440.);
    let mut base = DrawList::new();
    content.draw(&mut base, "official.weather", "id", area, 28., Color::TRANSPARENT);
    let key = "official.weather.hourly.time.fontSize";
    let params = crate::native_ui::render::ui_params::UiParams::build(&std::collections::BTreeMap::new(), &std::collections::BTreeMap::new(), &std::collections::BTreeMap::from([(key.to_string(), 20.)]));
    let mut tuned = DrawList::new();
    content.draw_with_params(&mut tuned, "official.weather", "id", area, 28., Color::TRANSPARENT, &params, &crate::native_ui::render::theme::RowStyle::default(), &mut Default::default(), std::time::Instant::now());
    let weather = &content.weather["id"];
    let hour = weather.hours.first().expect("夹具应有小时");
    let size_of = |list: &DrawList, text: &str| {
        list.commands().iter().find_map(|command| match command
        {
            DrawCommand::Caption { text: candidate, size, .. } if candidate.as_str() == text => Some(*size),
            _ => None,
        })
    };
    assert_eq!(size_of(&base, &hour.time), Some((weather.font - 2.).max(11.)), "默认小时时间字号按基础档");
    assert_eq!(size_of(&tuned, &hour.time), Some(20.), "覆盖后只改小时时间");
    assert_eq!(size_of(&tuned, &hour.temperature), size_of(&base, &hour.temperature), "小时温度不受影响");
    assert!(params.reads_for("official.weather").iter().any(|(read, ..)| read == key), "取值应进入读取记录");
}

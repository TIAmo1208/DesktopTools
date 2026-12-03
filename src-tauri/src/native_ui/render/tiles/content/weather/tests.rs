use super::*;

/// 没有天气来源时仍使用实例的固定档与应用字号；旧的模式值不锁定自动布局。
#[test]
fn weather_reads_display_preferences_without_forecast()
{
    let state = WeatherState::new(Path::new("."));
    for (locked, mode, expected) in [
        (true, "hourly", Some(WeatherMode::Hourly)), (true, "daily", Some(WeatherMode::Daily)),
        (true, "full", Some(WeatherMode::Full)), (true, "invalid", Some(WeatherMode::Summary)),
        (false, "full", None),
    ] {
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
        let weather = Weather { font: 13., source: Source::Qweather, last_mode: std::cell::Cell::new(WeatherMode::Summary), fixed: None, title:None,detail:None,footer:None,failure:None,temperature: "23°".into(), condition: "仅供测试的长天气描述".into(), code: Some("100".to_string()), today_range: Some("今天 10° – 20°".into()), hours: Vec::new(), days: Vec::new(), hourly_error: None, daily_error: None };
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
        let format = unsafe { factory.CreateTextFormat(w!("Microsoft YaHei UI"), None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, 13., w!("zh-CN")) }.unwrap();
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
        assert_eq!((rows[0].0.height, *rows[0].2, *rows[0].3), (26., 26., 400));
        assert_eq!(rows[1].1, "仅供测试的长天气描述");
        assert_eq!(rows[2].1, "今天 10° – 20°");
        assert!(rows[2].0.y >= rows[1].0.bottom());
    }
}

/// 供应商代码分组：晴/多云/阴/雨/雪/未知各自独立，未知不伪装晴。
#[test]
fn weather_glyph_kind_follows_official_code_ranges()
{
    use WeatherGlyphKind::{Clear, Overcast, Partly, Rain, Snow, Unknown};
    for (code, kind) in [
        (Some("100"), Clear),
        (Some("150"), Clear),
        (Some("101"), Partly),
        (Some("153"), Partly),
        (Some("104"), Overcast),
        (Some("305"), Rain),
        (Some("399"), Rain),
        (Some("404"), Rain),
        (Some("400"), Snow),
        (Some("499"), Snow),
        (Some("500"), Overcast),
        (Some("9999"), Unknown),
        (Some("abc"), Unknown),
        (None, Unknown),
    ]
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
    let hours = (0..12).map(|index| WeatherHour { time: format!("{index:02}:00"), code: None, temperature: "20°".into() }).collect::<Vec<_>>();
    let weather = Weather { font: 13., source: Source::Qweather, last_mode: std::cell::Cell::new(WeatherMode::Summary), fixed: None, title:None,detail:None,footer:None,failure:None,temperature: "23°".into(), condition: "多云".into(), code: None, today_range: None, hours, days: Vec::new(), hourly_error: None, daily_error: None };
    let content = Content { clock: String::new().into(), weather: HashMap::from([("id".to_string(), weather)]), collect: Vec::new(), collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    let r = Rect::new(0., 0., 404., 172.);
    let button_alphas = |content: &Content| {
        let mut list = DrawList::new();
        content.draw(&mut list, "official.weather", "id", r, 28., Color::TRANSPARENT);
        list.commands().iter().filter_map(|command| match command {
            DrawCommand::FillRoundRect { radius, color, .. } if (*radius - 4.).abs() < 0.01 => Some(color.to_unit()[3]),
            _ => None,
        }).collect::<Vec<_>>()
    };
    assert!(button_alphas(&content).is_empty(), "未悬停时按钮没有底色");
    content.set_hover("id", Some("page-next"));
    let hover = button_alphas(&content);
    assert_eq!(hover.len(), 1, "悬停时只有一个按钮有底色");
    assert!((hover[0] - 0.12).abs() < 0.01, "悬停底色 12%：{}", hover[0]);
    content.set_pressed("id", Some("page-next"));
    let press = button_alphas(&content);
    assert!((press[0] - 0.20).abs() < 0.01, "按下底色 20%：{}", press[0]);
    content.set_pressed("id", None);
    content.set_hover("id", None);
    assert!(button_alphas(&content).is_empty(), "清掉状态后没有底色");
    // 滚动条滑块：默认 45%，悬停 60%，按下 75%。
    let rows = (0..10).map(|index| CollectRow { title: format!("第{index}条"), summary: String::new(), source: CollectSource::Markdown(String::new()), image: None }).collect::<Vec<_>>();
    let bar = Content { clock: String::new().into(), weather: HashMap::new(), collect: rows, collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    let area = Rect::new(10., 34., 180., 60.);
    let outer = Rect::new(0., 0., 200., 100.);
    let thumb_alpha = |content: &Content| {
        let mut list = DrawList::new();
        content.draw(&mut list, "official.collect-box", "c1", outer, 28., Color::TRANSPARENT);
        list.commands().iter().filter_map(|command| match command {
            DrawCommand::FillRoundRect { radius, color, .. } if (*radius - 2.).abs() < 0.01 => Some(color.to_unit()[3]),
            _ => None,
        }).next()
    };
    assert!((thumb_alpha(&bar).expect("应有滑块") - 0.45).abs() < 0.01);
    bar.set_hover("c1", Some("scrollbar"));
    assert!((thumb_alpha(&bar).expect("应有滑块") - 0.60).abs() < 0.01);
    bar.set_pressed("c1", Some("scrollbar"));
    assert!((thumb_alpha(&bar).expect("应有滑块") - 0.75).abs() < 0.01);
    let _ = area;
}

/// 小时分页：可见格数与页数按宽度取整；滚轮翻页后画第二页并显示页码。
#[test]
fn hourly_paging_shows_second_page_and_indicator()
{
    assert_eq!(hourly_paging(380., 24), (6, 4), "380 宽可见 6 格、24 小时 4 页");
    assert_eq!(hourly_paging(100., 5), (1, 5), "窄盒只放 1 格");
    assert_eq!(hourly_paging(2000., 24), (12, 2), "最多 12 格");
    assert_eq!(hourly_paging(380., 0), (1, 1), "没有小时时按 1 格 1 页");
    let content = Content { weather: HashMap::from([("id".into(),geometry_weather("就绪"))]), ..Default::default() };
    for (outer, visible) in [(Rect::new(0.,0.,404.,172.),4), (Rect::new(0.,0.,454.,372.),6)] {
        let area = crate::native_ui::render::workspace_scene::component_area("official.weather",outer,28.);
        let list_at_page = |step| {
            content.step_weather_page("id",area,step);
            let mut list=DrawList::new(); content.draw(&mut list,"official.weather","id",outer,28.,Color::TRANSPARENT); list
        };
        let first=list_at_page(-24);
        let times=|l:&DrawList| l.commands().iter().filter_map(|c| match c { DrawCommand::Caption{text,..} if text.len()==5 && text.contains(':') => Some(text.clone()), _=>None }).collect::<Vec<_>>();
        assert_eq!(times(&first).len(),visible);
        let buttons=|l:&DrawList| l.commands().iter().filter_map(|c| match c {DrawCommand::Caption{text,rect,..} if text=="‹" || text=="›"=>Some(*rect),_=>None}).collect::<Vec<_>>();
        let b=buttons(&first); let hit=|r:Rect| content.weather_hourly_button_at("id",area,(r.x+1.,r.y+1.));
        assert_eq!((hit(b[0]),hit(b[1])),(None,Some(1)));
        assert_eq!(times(&list_at_page(1))[0],format!("{visible:02}:00"));
        assert_eq!(times(&list_at_page(24)).last().unwrap(),"23:00");
        assert_eq!((hit(b[0]),hit(b[1])),(Some(-1),None));
    }
}

/// 逐模块错误：空列表用错误原因代替通用占位；没有错误时仍是通用占位。
#[test]
fn weather_module_errors_replace_generic_placeholders()
{
    let weather = Weather { font: 13., source: Source::Qweather, last_mode: std::cell::Cell::new(WeatherMode::Summary), fixed: None, title:None,detail:None,footer:None,failure:None,temperature: "--".into(), condition: "当前天气暂不可用".into(), code: None, today_range: None, hours: Vec::new(), days: Vec::new(), hourly_error: Some("小时接口限流".into()), daily_error: Some("日预报暂缺".into()) };
    let content = Content { clock: String::new().into(), collect: Vec::new(), collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., weather: HashMap::from([("id".to_string(), weather)]), ..Default::default() };
    let captions = |area: Rect| {
        let mut list = DrawList::new();
        content.draw(&mut list, "official.weather", "id", area, 28., Color::TRANSPARENT);
        list.commands().iter().filter_map(|command| match command {
            DrawCommand::Caption { text, .. } => Some(text.clone()),
            _ => None,
        }).collect::<Vec<_>>()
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
fn weather_fields() -> Weather
{
    Weather { font: 13., source: Source::Qweather, last_mode: std::cell::Cell::new(WeatherMode::Summary), fixed: None, title:None,detail:None,footer:None,failure:None,temperature: "--".into(), condition: "当前天气暂不可用".into(), code: None, today_range: None, hours: Vec::new(), days: Vec::new(), hourly_error: None, daily_error: None }
}

/// 日预报把今天标成「今天」；完整预报带小时预报与 7 天预报两个模块标题。
#[test]
fn weather_daily_marks_today_and_full_has_module_titles()
{
    let weather = Weather { font: 13., source: Source::Qweather, last_mode: std::cell::Cell::new(WeatherMode::Summary), fixed: None, title:None,detail:None,footer:None,failure:None,temperature: "23°".into(), condition: "多云".into(), code: Some("100".into()), today_range: Some("今天 10°–21°".into()), hours: vec![WeatherHour { time: "14:00".into(), code: Some("100".into()), temperature: "25°".into() }], days: vec![WeatherDay { description:"多云".into(),weekday: "周三".into(), is_today: true, code: Some("100".into()), range: "10° / 21°".into() }, WeatherDay { description:"多云".into(),weekday: "周四".into(), is_today: false, code: Some("101".into()), range: "9° – 19°".into() }], hourly_error: None, daily_error: None };
    let content = Content { clock: String::new().into(), collect: Vec::new(), collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., weather: HashMap::from([("id".to_string(), weather)]), ..Default::default() };
    let mut daily = DrawList::new();
    content.draw(&mut daily, "official.weather", "id", Rect::new(0., 0., 224., 360.), 28., Color::TRANSPARENT);
    let daily_texts: Vec<&str> = daily.commands().iter().filter_map(|command| match command {
        DrawCommand::Caption { text, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert!(daily_texts.contains(&"今天"), "日预报首行应是今天：{daily_texts:?}");
    assert!(daily_texts.contains(&"周四"), "其余行仍是星期：{daily_texts:?}");
    let mut full = DrawList::new();
    content.draw(&mut full, "official.weather", "id", Rect::new(0., 0., 454., 400.), 28., Color::TRANSPARENT);
    let full_texts: Vec<&str> = full.commands().iter().filter_map(|command| match command {
        DrawCommand::Caption { text, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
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
    let weather = Weather {
        font: 13.,
        source: Source::Qweather,
        last_mode: std::cell::Cell::new(WeatherMode::Summary),
        fixed: None,
        title: None,
        detail: None,
        footer: Some("和风 · 10:00 更新".into()),
        failure: None,
        temperature: "3°".into(),
        condition: "晴".into(),
        code: Some("100".into()),
        today_range: Some("今天 -3°–6°".into()),
        hours: (0..24).map(|i| WeatherHour { time: format!("{i:02}:00"), code: Some("100".into()), temperature: "5°".into() }).collect(),
        days: (0..7).map(|i| WeatherDay { description: "多云".into(), weekday: ["周一", "周二", "周三", "周四", "周五", "周六", "周日"][i].into(), is_today: i == 0, code: Some("101".into()), range: "1° / 9°".into() }).collect(),
        hourly_error: None,
        daily_error: None,
    };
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
    let texts: Vec<&str> = list.commands().iter().filter_map(|command| match command {
        DrawCommand::Caption { text, .. } | DrawCommand::Text { text, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert!(texts.contains(&"00:00"), "小时标签要出现：{texts:?}");
    assert_eq!(texts.iter().filter(|text| ["今天", "周一", "周二", "周三", "周四", "周五", "周六", "周日"].contains(text)).count(), 7, "7 天都要画出来：{texts:?}");
}

/// 显式固定「摘要」必须保持摘要：即使用户把格子放大到能放下紧凑模块，也不自动补预报。
#[test]
fn fixed_summary_stays_summary_even_with_room()
{
    let weather = Weather {
        font: 13.,
        source: Source::Qweather,
        last_mode: std::cell::Cell::new(WeatherMode::Summary),
        fixed: Some(WeatherMode::Summary),
        title: None,
        detail: None,
        footer: None,
        failure: None,
        temperature: "3°".into(),
        condition: "晴".into(),
        code: Some("100".into()),
        today_range: Some("今天 -3°–6°".into()),
        hours: (0..24).map(|i| WeatherHour { time: format!("{i:02}:00"), code: Some("100".into()), temperature: "5°".into() }).collect(),
        days: (0..7).map(|i| WeatherDay { description: "多云".into(), weekday: ["周一", "周二", "周三", "周四", "周五", "周六", "周日"][i].into(), is_today: i == 0, code: Some("101".into()), range: "1° / 9°".into() }).collect(),
        hourly_error: None,
        daily_error: None,
    };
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

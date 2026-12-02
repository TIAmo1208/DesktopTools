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
        let weather = Weather { font: 13., fixed: None, title:None,detail:None,footer:None,failure:None,temperature: "23°".into(), condition: "仅供测试的长天气描述".into(), code: Some("100".to_string()), today_range: Some("今天 10° – 20°".into()), hours: Vec::new(), days: Vec::new(), hourly_error: None, daily_error: None };
        let content = Content { clock: String::new().into(), collect: Vec::new(), collect_names: Vec::new(), collect_note: None, collect_image_width: 78., weather: HashMap::from([("id".to_string(), weather)]), ..Default::default() };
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

/// 天气图形：晴天只有太阳（描边 + 四向射线），雨天叠加云；图元都落在给定方框内。
#[test]
fn weather_glyph_draws_sun_and_cloud_inside_bounds()
{
    let rect = Rect::new(10., 20., 28., 28.);
    let mut sun = DrawList::new();
    weather_glyph(&mut sun, rect, Some("100"), Color::TRANSPARENT);
    let mut rain = DrawList::new();
    weather_glyph(&mut rain, rect, Some("300"), Color::TRANSPARENT);
    assert_eq!(sun.commands().len(), 5, "太阳 = 1 描边 + 4 射线");
    assert_eq!(rain.commands().len(), 8, "雨天再加 3 块云");
    for command in rain.commands()
    {
        let r = match command
        {
            DrawCommand::FillRoundRect { rect, .. } | DrawCommand::StrokeRoundRect { rect, .. } => rect,
            _ => continue,
        };
        assert!(r.x >= rect.x - 0.01 && r.y >= rect.y - 0.01 && r.right() <= rect.right() + 0.01 && r.bottom() <= rect.bottom() + 0.01, "图元越界：{r:?}");
    }
}

/// 悬停/按下反馈：翻页按钮出现底色且按下更明显；滚动条滑块悬停/按下提高不透明度。
#[test]
fn hover_and_pressed_states_change_control_feedback()
{
    let hours = (0..12).map(|index| WeatherHour { time: format!("{index:02}:00"), code: None, temperature: "20°".into() }).collect::<Vec<_>>();
    let weather = Weather { font: 13., fixed: None, title:None,detail:None,footer:None,failure:None,temperature: "23°".into(), condition: "多云".into(), code: None, today_range: None, hours, days: Vec::new(), hourly_error: None, daily_error: None };
    let content = Content { clock: String::new().into(), weather: HashMap::from([("id".to_string(), weather)]), collect: Vec::new(), collect_names: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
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
    let bar = Content { clock: String::new().into(), weather: HashMap::new(), collect: rows, collect_names: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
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
    let weather = Weather { font: 13., fixed: None, title:None,detail:None,footer:None,failure:None,temperature: "--".into(), condition: "当前天气暂不可用".into(), code: None, today_range: None, hours: Vec::new(), days: Vec::new(), hourly_error: Some("小时接口限流".into()), daily_error: Some("日预报暂缺".into()) };
    let content = Content { clock: String::new().into(), collect: Vec::new(), collect_names: Vec::new(), collect_note: None, collect_image_width: 78., weather: HashMap::from([("id".to_string(), weather)]), ..Default::default() };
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
    let content = Content { clock: String::new().into(), collect: Vec::new(), collect_names: Vec::new(), collect_note: None, collect_image_width: 78., weather: HashMap::from([("id".to_string(), plain)]), ..Default::default() };
    let mut list = DrawList::new();
    content.draw(&mut list, "official.weather", "id", Rect::new(0., 0., 404., 172.), 28., Color::TRANSPARENT);
    assert!(list.commands().iter().any(|command| matches!(command, DrawCommand::Caption { text, .. } if text == "小时预报暂不可用")));
}

/// 空天气（无任何模块）的字段默认值，供上面的用例复用。
fn weather_fields() -> Weather
{
    Weather { font: 13., fixed: None, title:None,detail:None,footer:None,failure:None,temperature: "--".into(), condition: "当前天气暂不可用".into(), code: None, today_range: None, hours: Vec::new(), days: Vec::new(), hourly_error: None, daily_error: None }
}

/// 日预报把今天标成「今天」；完整预报带小时预报与 7 天预报两个模块标题。
#[test]
fn weather_daily_marks_today_and_full_has_module_titles()
{
    let weather = Weather { font: 13., fixed: None, title:None,detail:None,footer:None,failure:None,temperature: "23°".into(), condition: "多云".into(), code: Some("100".into()), today_range: Some("今天 10°–21°".into()), hours: vec![WeatherHour { time: "14:00".into(), code: Some("100".into()), temperature: "25°".into() }], days: vec![WeatherDay { description:"多云".into(),weekday: "周三".into(), is_today: true, code: Some("100".into()), range: "10° / 21°".into() }, WeatherDay { description:"多云".into(),weekday: "周四".into(), is_today: false, code: Some("101".into()), range: "9° – 19°".into() }], hourly_error: None, daily_error: None };
    let content = Content { clock: String::new().into(), collect: Vec::new(), collect_names: Vec::new(), collect_note: None, collect_image_width: 78., weather: HashMap::from([("id".to_string(), weather)]), ..Default::default() };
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

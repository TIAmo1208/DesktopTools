//! 天气快照、分页交互与绘制。
use super::*;

mod weather_layout;
#[cfg(test)]
mod tests;

/// 已解析的显示字段；绝不把无当前缓存当作实时天气。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::native_ui::render) struct Weather
{
    font: f32, // 应用正文字号（DIP）。
    fixed: Option<WeatherMode>, // 未固定时按内容尺寸选档。
    title: Option<String>,
    detail: Option<String>,
    footer: Option<String>,
    failure: Option<String>,
    temperature: String,
    condition: String,
    code: Option<String>, // 当前天气图形代码（和风/彩云的天气 code）。
    today_range: Option<String>, // 「今天 10°–20°」；日预报缺失时不编造。
    hours: Vec<WeatherHour>,
    days: Vec<WeatherDay>,
    hourly_error: Option<String>, // `moduleErrors.hourly`：模块失败原因（页面在列表下方显示）。
    daily_error: Option<String>,  // `moduleErrors.daily`。
}

/// 小时预报的一格：本地时间、天气与温度。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::native_ui::render) struct WeatherHour
{
    time: String,
    code: Option<String>,
    temperature: String,
}

/// 日预报的一行：星期、天气与最低–最高。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::native_ui::render) struct WeatherDay
{
    description: String,
    weekday: String,
    is_today: bool, // 是今天：显示「今天」而不是星期（与页面同一判断）。
    code: Option<String>,
    range: String,
}

/// 天气图形代码：只接受数字串，其余当没有图形（不猜天气）。
fn condition_code(value: Option<&Value>) -> Option<String> { value.and_then(Value::as_str).map(str::trim).filter(|code| !code.is_empty() && code.chars().all(|character| character.is_ascii_digit())).map(str::to_string) }

/// 天气图形：太阳（圆 + 四向射线）与 code ≥ 300 时的云。圆用整圆角矩形近似（半径为半边长）。
fn weather_glyph(list: &mut DrawList, rect: Rect, code: Option<&str>, color: Color)
{
    let unit = rect.width.min(rect.height) / 24.;
    if unit <= 0.
    {
        return;
    }
    let cx = rect.x + rect.width / 2.;
    let cy = rect.y + rect.height / 2.;
    let circle = |radius: f32| Rect::new(cx - radius, cy - radius, radius * 2., radius * 2.);
    let sun = 4. * unit;
    list.push(DrawCommand::StrokeRoundRect { rect: circle(sun), radius: sun, width: (1.4 * unit).max(0.5), color });
    for (dx, dy, w, h) in [(0., -10., 1.4, 4.), (0., 10., 1.4, 4.), (-10., 0., 4., 1.4), (10., 0., 4., 1.4)]
    {
        let bar = Rect::new(cx + dx * unit - w * unit / 2., cy + dy * unit - h * unit / 2., w * unit, h * unit);
        list.push(DrawCommand::FillRoundRect { rect: bar, radius: (0.7 * unit).max(0.5), color });
    }
    if code.and_then(|code| code.parse::<i32>().ok()).is_some_and(|code| code >= 300)
    {
        // 云：底部横条 + 两个圆，近似设计稿的云轮廓。
        list.push(DrawCommand::FillRoundRect { rect: Rect::new(cx - 5. * unit, cy + 4. * unit, 10. * unit, 3. * unit), radius: 1.5 * unit, color });
        list.push(DrawCommand::FillRoundRect { rect: Rect::new(cx - 4. * unit, cy + 1. * unit, 4. * unit, 4. * unit), radius: 2. * unit, color });
        list.push(DrawCommand::FillRoundRect { rect: Rect::new(cx - 0.5 * unit, cy - 1. * unit, 5. * unit, 5. * unit), radius: 2.5 * unit, color });
    }
}

/// 内容区按尺寸选模块（视觉规范：完整 → 7 天 → 小时 → 摘要的优先级链）。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::native_ui::render) enum WeatherMode
{
    Summary,
    Hourly,
    Daily,
    Full,
}

/// 门槛取视觉规范的「内容区进入门槛」，宽高必须同时满足；自动模式不用历史模式。
pub(in crate::native_ui::render) fn weather_mode(width: f32, height: f32) -> WeatherMode
{
    if width >= 430. && height >= 320.
    {
        WeatherMode::Full
    }
    else if width >= 200. && height >= 300.
    {
        WeatherMode::Daily
    }
    else if width >= 380. && height >= 120.
    {
        WeatherMode::Hourly
    }
    else
    {
        WeatherMode::Summary
    }
}

/// 温度统一四舍五入到整数并带度号；没有值就给占位，不猜。
fn temperature_text(value: Option<f64>) -> String
{
    value.map_or_else(|| "--".to_string(), |v| format!("{}°", (v + 0.5).floor() as i32))
}

/// 本地时区的日期，用于判断日预报里的「今天」。
fn local_date(time: &str, tz: chrono_tz::Tz) -> Option<chrono::NaiveDate>
{
    chrono::DateTime::parse_from_rfc3339(time).ok().map(|value| value.with_timezone(&tz).date_naive())
}

impl Weather
{
    fn empty(condition: &str) -> Self { Self { font: 13., fixed: None, title: None, detail: None, footer: None, failure: None, temperature: temperature_text(None), condition: condition.into(), code: None, today_range: None, hours: Vec::new(), days: Vec::new(), hourly_error: None, daily_error: None } }
    pub(super) fn read(state: &WeatherState, config: &Value, font: u8) -> Self
    {
        let fixed = (config["weatherModeFixed"].as_bool() == Some(true)).then(|| match config["weatherMode"].as_str() {
            Some("hourly") => WeatherMode::Hourly,
            Some("daily") => WeatherMode::Daily,
            Some("full") => WeatherMode::Full,
            _ => WeatherMode::Summary,
        });
        Self { font: f32::from(font), fixed, ..Self::read_data(state, config) }
    }

    fn read_data(state: &WeatherState, config: &Value) -> Self
    {
        let Some(source) = config.get("weatherSource").and_then(|v| serde_json::from_value::<Source>(v.clone()).ok())
        else
        {
            return Self::empty("未选择天气来源");
        };
        let Some(id) = config["weatherCityId"].as_str()
        else
        {
            return Self::empty("未选择城市");
        };
        let Ok(city) = state.validated_city(source, id)
        else
        {
            return Self::empty("城市暂不可用");
        };
        let Ok(tz) = city.tz.parse::<chrono_tz::Tz>()
        else
        {
            return Self::empty("城市时区不可用");
        };
        let title = format!("{} · {}", city.name, [&city.adm2, &city.adm1, &city.country].into_iter().find(|s| !s.is_empty()).map(String::as_str).unwrap_or(""));
        let detail = (source == Source::Qweather && !city.fx_link.is_empty()).then(|| city.fx_link.clone());
        let mut weather = match state.forecast(source, city) {
            Ok(value) => Self::from_forecast(&value, tz),
            Err(message) => Self { failure: Some(message), ..Self::empty("暂不可用") },
        };
        weather.title = Some(title);
        weather.detail = detail;
        let attribution = match source { Source::Qweather => "和风", Source::Foreca => "Powered by Foreca" };
        weather.footer = Some(format!("{attribution} · {}", weather.footer.as_deref().unwrap_or("正在获取天气")));
        weather
    }
    /// 从整包预报里取当前、当天范围、小时与 7 天；缺失的模块留空，不补假值。
    fn from_forecast(value: &Value, tz: chrono_tz::Tz) -> Self
    {
        let mut weather = Self::empty(if value.pointer("/moduleErrors/current").is_some() { "暂不可用" } else { "正在获取天气" });
        weather.footer = value["fetchedAt"].as_i64().and_then(|ms| tz.timestamp_millis_opt(ms).single()).map(|t| format!("{} 更新", t.format("%H:%M")));
        if let Some(v) = value.pointer("/current/temperature/value").and_then(Value::as_f64)
        {
            weather.temperature = temperature_text(Some(v));
        }
        if let Some(text) = value.pointer("/current/condition/text").and_then(Value::as_str).filter(|s| !s.is_empty()).or_else(|| value.pointer("/moduleErrors/current").and_then(Value::as_str).filter(|s| !s.is_empty()))
        {
            weather.condition = text.into();
        }
        weather.code = condition_code(value.pointer("/current/condition/code"));
        weather.hourly_error = value.pointer("/moduleErrors/hourly").and_then(Value::as_str).map(str::trim).filter(|message| !message.is_empty()).map(str::to_string);
        weather.daily_error = value.pointer("/moduleErrors/daily").and_then(Value::as_str).map(str::trim).filter(|message| !message.is_empty()).map(str::to_string);
        let today = chrono::Utc::now().with_timezone(&tz).date_naive();
        let days = value.pointer("/daily/days").and_then(Value::as_array).cloned().unwrap_or_default();
        for day in days.iter().take(7)
        {
            let (Some(low), Some(high)) = (day.pointer("/temperatureMin/value").and_then(Value::as_f64), day.pointer("/temperatureMax/value").and_then(Value::as_f64))
            else
            {
                continue;
            };
            let start = day.get("forecastStartTime").and_then(Value::as_str);
            let date = start.and_then(|time| local_date(time, tz));
            if date == Some(today) && weather.today_range.is_none()
            {
                weather.today_range = Some(format!("今天 {}–{}", temperature_text(Some(low)), temperature_text(Some(high))));
            }
            let weekday = date.map(|date| ["周一", "周二", "周三", "周四", "周五", "周六", "周日"][date.weekday().num_days_from_monday() as usize]).unwrap_or("--").to_string();
            weather.days.push(WeatherDay { description: day.pointer("/daytime/condition/text").and_then(Value::as_str).unwrap_or("--").into(), weekday, is_today: date == Some(today), code: condition_code(day.pointer("/daytime/condition/code")), range: format!("{} / {}", temperature_text(Some(low)), temperature_text(Some(high))) });
        }
        if let Some(hours) = value.pointer("/hourly/hours").and_then(Value::as_array)
        {
            for hour in hours.iter().take(24)
            {
                let time = hour.get("forecastTime").and_then(Value::as_str).and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok()).map(|time| time.with_timezone(&tz).format("%H:%M").to_string()).unwrap_or_else(|| "--:--".to_string());
                let temperature = temperature_text(hour.pointer("/temperature/value").and_then(Value::as_f64));
                weather.hours.push(WeatherHour { time, code: condition_code(hour.pointer("/condition/code")), temperature });
            }
        }
        if weather.today_range.is_none() && value["current"].is_object() { weather.today_range = Some("今天 --–--".into()); }
        weather
    }
}

/// 小时预报标题行的翻页按钮（上一条、下一条）：贴内容盒右侧，各 24×24 DIP，间距 4。
pub(in crate::native_ui::render) fn weather_hourly_buttons(area: Rect) -> (Rect, Rect)
{
    let next = Rect::new(area.right() - 24., area.y + 7., 24., 24.);
    let prev = Rect::new(next.x - 28., next.y, 24., 24.);
    (prev, next)
}

/// 小时预报分页：可见格数 = (宽 + 8) / 64 取整、夹在 1–12，且不超过总数；页数向上取整。
pub(in crate::native_ui::render) fn hourly_paging(width: f32, hours: usize) -> (usize, usize)
{
    let visible = (((width + 8.) / 64.).floor() as usize).clamp(1, 12).min(hours.max(1));
    let pages = (hours.max(1) + visible - 1) / visible;
    (visible, pages)
}

impl Content
{
    /// 城市来自同一已验证绑定，获取预报失败不影响标题与详情。
    pub(in crate::native_ui::render) fn weather_title(&self, instance: &str) -> Option<&str> { self.weather.get(instance)?.title.as_deref() }
    pub(in crate::native_ui::render) fn weather_detail_url(&self, instance: &str) -> Option<&str> { self.weather.get(instance)?.detail.as_deref() }

    /// 小时模块的实际命中区与绘制共用同一个布局。
    pub(in crate::native_ui::render) fn weather_hourly_contains(&self, instance: &str, area: Rect, point: (f32, f32)) -> bool
    {
        self.weather.get(instance).and_then(|w| weather_layout::Layout::new(area, w).hourly).is_some_and(|r| r.contains(point.0, point.1))
    }

    /// 小时翻页按钮命中：点在可用按钮上返回步长（-1/1），禁用态与按钮外返回 None。
    pub(in crate::native_ui::render) fn weather_hourly_button_at(&self, instance: &str, area: Rect, point: (f32, f32)) -> Option<isize>
    {
        let w = self.weather.get(instance)?;
        let module = weather_layout::Layout::new(area, w).hourly?;
        let (_, pages) = hourly_paging(module.width, w.hours.len());
        if pages <= 1
        {
            return None;
        }
        let page = self.weather_page(instance, module.width);
        let (prev, next) = weather_hourly_buttons(module);
        if page + 1 < pages && next.contains(point.0, point.1)
        {
            return Some(1);
        }
        if page > 0 && prev.contains(point.0, point.1)
        {
            return Some(-1);
        }
        None
    }

    /// 某实例当前小时预报页（越界时按页数收束）。
    pub(in crate::native_ui::render) fn weather_page(&self, instance: &str, width: f32) -> usize
    {
        let hours = self.weather.get(instance).map_or(0, |weather| weather.hours.len());
        let (_, pages) = hourly_paging(width, hours);
        self.weather_pages.borrow().get(instance).copied().unwrap_or(0).min(pages.saturating_sub(1))
    }

    /// 翻页：`step` 正负决定方向，越界钳位后返回新页。
    pub(in crate::native_ui::render) fn step_weather_page(&self, instance: &str, area: Rect, step: isize) -> usize
    {
        let Some(module) = self.weather.get(instance).and_then(|w| weather_layout::Layout::new(area,w).hourly) else { return 0; };
        let width = module.width;
        let hours = self.weather.get(instance).map_or(0, |weather| weather.hours.len());
        let (_, pages) = hourly_paging(width, hours);
        let current = self.weather_page(instance, width) as isize;
        let next = (current + step).clamp(0, pages.saturating_sub(1) as isize) as usize;
        self.weather_pages.borrow_mut().insert(instance.to_string(), next);
        next
    }

    pub(super) fn draw_weather(&self, list: &mut DrawList, area: Rect, id: &str, color: Color)
    {
        if let Some(w) = self.weather.get(id)
        {
            let layout = weather_layout::Layout::new(area,w);
            let page = layout.hourly.map_or(0, |r| self.weather_page(id,r.width));
            let (hover,press) = self.hover_press(id);
            layout.paint(list,w,color,page,hover.as_deref(),press.as_deref());
        }
    }
}

/// 天气夹具：`forecast = true` 时当前天气、12 小时与 7 天预报都有数据；
pub(super) fn geometry_weather(state: &str) -> Weather
{
    let ready = state == "就绪";
    let mut w = Weather::empty(if ready { "晴" } else if state == "加载中" { "正在获取天气" } else { "暂不可用" });
    w.title = Some("北京 · 北京".into());
    w.detail = Some("https://www.qweather.com/weather/beijing-101010100.html".into());
    w.footer = Some(if ready { "和风 · 00:50 更新" } else { "和风 · 正在获取天气" }.into());
    if ready {
        w.temperature = "3°".into(); w.code = Some("100".into()); w.today_range = Some("今天 -3°–6°".into());
        w.hours = (0..24).map(|i| WeatherHour { time:format!("{i:02}:00"),code:Some("100".into()),temperature:format!("{}°",2+i%6) }).collect();
        w.days = (0..7).map(|i| WeatherDay { weekday:["周一","周二","周三","周四","周五","周六","周日"][i].into(),is_today:i==0,description:"多云".into(),code:Some("101".into()),range:format!("{}° / {}°",i as i32-3,i+6) }).collect();
    } else if state == "错误" { w.failure = Some("fixture 指定读取失败".into()); }
    w
}

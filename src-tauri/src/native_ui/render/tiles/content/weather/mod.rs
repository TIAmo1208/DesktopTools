//! 天气快照、分页交互与绘制。
use super::*;
#[cfg(test)]
use crate::native_ui::render::text_metrics::caption_width;

mod weather_layout;
#[cfg(test)]
mod tests;

/// 已解析的显示字段；绝不把无当前缓存当作实时天气。
#[derive(Clone, Debug, PartialEq)]
pub(in crate::native_ui::render) struct Weather
{
    pub(super) font: f32, // 应用正文字号（DIP）。
    /// 预报来源：同一数字在两家供应商含义不同，图形种类必须按来源解释。
    pub(super) source: Source,
    pub(super) fixed: Option<WeatherMode>, // 未固定时按内容尺寸选档。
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
    /// 最近一次按内容区几何选出的档位：自动状态下菜单要反映看得见的档位。
    pub(super) last_mode: std::cell::Cell<WeatherMode>,
    /// 最近生成的滚动命中盒，与绘制时的布局【不】分开重算。
    presented: std::cell::Cell<Option<(Rect, weather_layout::Layout)>>,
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
/// 天气图形种类：按供应商官方代码分段区分，未知不伪装晴天。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum WeatherGlyphKind
{
    /// 晴（含夜间晴）。
    Clear,
    /// 多云（日间多云、局部多云）。
    Partly,
    /// 阴、雾霾与沙尘：只画云，不画太阳。
    Overcast,
    /// 雨（含雷阵雨、雨夹雪按雨处理）。
    Rain,
    /// 雪（含阵雪、小到暴雪）。
    Snow,
    /// 没有可识别代码：画短横占位，不假装晴。
    Unknown,
}

/// 档位的稳定标识（菜单与命中检查共用）。
pub(super) fn mode_label(mode: WeatherMode) -> &'static str
{
    match mode
    {
        WeatherMode::Summary => "summary",
        WeatherMode::Hourly => "hourly",
        WeatherMode::Daily => "daily",
        WeatherMode::Full => "full",
    }
}

/// 按预报来源解释天气代码 → 图形种类。两家供应商的数字含义不同，必须在呈现投影这一步
/// 按来源归一，而不是把同一组数字套同一套分段：
/// - 和风：1xx 晴/多云/阴，3xx 雨，4xx 雪与雨夹雪，5xx 雾霾沙尘；
/// - 彩云：无降水为云量档 `0..=4`，有降水为 `300 + 强度*10 + 类型`（0 雨、1 雨夹雪、2 雪）。
/// 两家都没定义的数字一律 `Unknown`，不伪装晴天。
pub(crate) fn weather_glyph_kind(source: Source, code: Option<&str>) -> WeatherGlyphKind
{
    let Some(code) = code.and_then(|code| code.trim().parse::<u32>().ok())
    else
    {
        return WeatherGlyphKind::Unknown;
    };
    match source
    {
        Source::Qweather => match code
        {
            100 | 150 => WeatherGlyphKind::Clear,
            101..=103 | 151..=153 => WeatherGlyphKind::Partly,
            104 => WeatherGlyphKind::Overcast,
            404..=406 | 456 => WeatherGlyphKind::Rain,
            400..=403 | 407..=410 | 457 | 499 => WeatherGlyphKind::Snow,
            300..=318 | 399 => WeatherGlyphKind::Rain,
            500..=515 => WeatherGlyphKind::Overcast,
            _ => WeatherGlyphKind::Unknown,
        },
        Source::Foreca => match code
        {
            // 云量档：0 晴、1–2 少云/半云、3–4 多云/阴。
            0 => WeatherGlyphKind::Clear,
            1..=2 => WeatherGlyphKind::Partly,
            3..=4 => WeatherGlyphKind::Overcast,
            // 降水档：末位是类型（0 雨、1 雨夹雪、2 雪），十位是强度。
            300..=349 => match code % 10
            {
                0 | 1 => WeatherGlyphKind::Rain,
                2 => WeatherGlyphKind::Snow,
                _ => WeatherGlyphKind::Unknown,
            },
            _ => WeatherGlyphKind::Unknown,
        },
    }
}

/// 天气图形：太阳 / 太阳加云 / 云 / 云加雨 / 云加雪 / 未知短横，只产出绘制指令，
/// 天气格与浮岛天气卡共用同一份几何（`weather_glyph_kind` 决定画哪一套）。
pub(crate) fn weather_glyph(list: &mut DrawList, rect: Rect, source: Source, code: Option<&str>, color: Color)
{
    let unit = rect.width.min(rect.height) / 24.;
    if unit <= 0.
    {
        return;
    }
    let cx = rect.x + rect.width / 2.;
    let cy = rect.y + rect.height / 2.;
    let circle = |cx: f32, cy: f32, radius: f32| Rect::new(cx - radius, cy - radius, radius * 2., radius * 2.);
    // 太阳：描边圆 + 四向光芒。
    let sun = |list: &mut DrawList, cx: f32, cy: f32, scale: f32|
    {
        let radius = 4. * unit * scale;
        list.push(DrawCommand::StrokeRoundRect { rect: circle(cx, cy, radius), radius, width: (1.4 * unit * scale).max(0.5), color });
        for (dx, dy, w, h) in [(0., -10., 1.4, 4.), (0., 10., 1.4, 4.), (-10., 0., 4., 1.4), (10., 0., 4., 1.4)]
        {
            let bar = Rect::new(cx + dx * unit * scale - w * unit * scale / 2., cy + dy * unit * scale - h * unit * scale / 2., w * unit * scale, h * unit * scale);
            list.push(DrawCommand::FillRoundRect { rect: bar, radius: (0.7 * unit * scale).max(0.5), color });
        }
    };
    // 云：底部横条 + 两个圆（与设计稿轮廓一致），可整体下移给雨雪留出落点。
    let cloud = |list: &mut DrawList, cx: f32, cy: f32, scale: f32, offset: f32|
    {
        let y = cy + offset * unit;
        list.push(DrawCommand::FillRoundRect { rect: Rect::new(cx - 5. * unit * scale, y + 4. * unit * scale, 10. * unit * scale, 3. * unit * scale), radius: 1.5 * unit * scale, color });
        list.push(DrawCommand::FillRoundRect { rect: Rect::new(cx - 4. * unit * scale, y + 1. * unit * scale, 4. * unit * scale, 4. * unit * scale), radius: 2. * unit * scale, color });
        list.push(DrawCommand::FillRoundRect { rect: Rect::new(cx - 0.5 * unit * scale, y - 1. * unit * scale, 5. * unit * scale, 5. * unit * scale), radius: 2.5 * unit * scale, color });
    };
    match weather_glyph_kind(source, code)
    {
        WeatherGlyphKind::Clear => sun(list, cx, cy, 1.),
        WeatherGlyphKind::Partly =>
        {
            // 太阳缩到左上角，云压在右下：多云不等于晴。
            sun(list, cx - 3. * unit, cy - 3. * unit, 0.72);
            cloud(list, cx + 1. * unit, cy + 1. * unit, 0.82, 0.);
        }
        WeatherGlyphKind::Overcast => cloud(list, cx, cy - 1. * unit, 1., 0.),
        WeatherGlyphKind::Rain =>
        {
            cloud(list, cx, cy - 4. * unit, 1., 0.);
            for dx in [-4., 0., 4.]
            {
                let drop = Rect::new(cx + dx * unit - 0.7 * unit, cy + 4.5 * unit, 1.4 * unit, 3.6 * unit);
                list.push(DrawCommand::FillRoundRect { rect: drop, radius: (0.7 * unit).max(0.5), color });
            }
        }
        WeatherGlyphKind::Snow =>
        {
            cloud(list, cx, cy - 4. * unit, 1., 0.);
            for dx in [-4., 0., 4.]
            {
                // 雪花用短横加竖条组成十字，避免与雨的斜点混同。
                let center = (cx + dx * unit, cy + 6. * unit);
                list.push(DrawCommand::FillRoundRect { rect: Rect::new(center.0 - 1.4 * unit, center.1 - 0.6 * unit, 2.8 * unit, 1.2 * unit), radius: 0.6 * unit, color });
                list.push(DrawCommand::FillRoundRect { rect: Rect::new(center.0 - 0.6 * unit, center.1 - 1.4 * unit, 1.2 * unit, 2.8 * unit), radius: 0.6 * unit, color });
            }
        }
        WeatherGlyphKind::Unknown =>
        {
            // 未知：一条短横占位，绝不画太阳。
            list.push(DrawCommand::FillRoundRect { rect: Rect::new(cx - 5. * unit, cy - 0.8 * unit, 10. * unit, 1.6 * unit), radius: 0.8 * unit, color });
        }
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
#[cfg(test)]
pub(in crate::native_ui::render) fn weather_mode(width: f32, height: f32) -> WeatherMode
{
    [WeatherMode::Full, WeatherMode::Daily, WeatherMode::Hourly].into_iter().find(|mode| mode.fits(width, height)).unwrap_or(WeatherMode::Summary)
}

impl WeatherMode {
    /// 保留视觉规范的基础门槛；实际布局还须容纳当前字号下的模块。
    fn fits(self, width: f32, height: f32) -> bool {
        match self {
            Self::Full => width >= 430. && height >= 320.,
            Self::Daily => width >= 200. && height >= 300.,
            Self::Hourly => width >= 380. && height >= 120.,
            Self::Summary => true,
        }
    }
}

/// 温度统一四舍五入到整数并带度号；没有值就给占位，不猜。
fn temperature_text(value: Option<f64>) -> String
{
    value.map_or_else(|| "--".to_string(), |v| format!("{}°", (v + 0.5).floor() as i32))
}

/// 本地时区的日期，用于判断日预报里的「今天」；时间解析与来源校验、缓存窗口共用同一条入口。
fn local_date(time: &str, tz: chrono_tz::Tz) -> Option<chrono::NaiveDate>
{
    crate::backend::features::weather::forecast_time(time).map(|value| value.with_timezone(&tz).date_naive())
}

impl Weather
{
    fn empty(condition: &str) -> Self { Self { font: 13., source: Source::Qweather, fixed: None, title: None, detail: None, footer: None, failure: None, temperature: temperature_text(None), condition: condition.into(), code: None, today_range: None, hours: Vec::new(), days: Vec::new(), last_mode: std::cell::Cell::new(WeatherMode::Summary), presented: Default::default(), hourly_error: None, daily_error: None } }
    pub(super) fn read(state: &WeatherState, config: &Value, font: u8) -> Self
    {
        let mut weather=Self::read_data(state, config); weather.set_display(config,font); weather
    }
    fn set_display(&mut self, config:&Value,font:u8) {
        self.fixed = (config["weatherModeFixed"].as_bool() == Some(true)).then(|| match config["weatherMode"].as_str() {
            Some("hourly") => WeatherMode::Hourly,
            Some("daily") => WeatherMode::Daily,
            Some("full") => WeatherMode::Full,
            _ => WeatherMode::Summary,
        });
        self.font=f32::from(font);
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
        let forecast=state.forecast(source,city.clone());
        Self::project(source,&city,forecast.as_ref().map_err(String::as_str))
    }
    /// 首读与事件采纳共用字段、城市时区、归属及错误投影。
    fn project(source:Source, city:&crate::backend::features::weather::City, forecast:Result<&Value,&str>)->Self {
        let Ok(tz)=city.tz.parse::<chrono_tz::Tz>() else {return Self::empty("城市时区不可用")};
        let title = format!("{} · {}", city.name, [&city.adm2, &city.adm1, &city.country].into_iter().find(|s| !s.is_empty()).map(String::as_str).unwrap_or(""));
        let detail=(source==Source::Qweather && !city.fx_link.is_empty()).then(||city.fx_link.clone());
        let mut weather=match forecast {Ok(value)=>Self::from_forecast(value,tz),Err(message)=> Self{failure:Some(message.into()),..Self::empty("暂不可用")}};
        weather.title = Some(title);
        weather.detail = detail;
        weather.source = source; // 图形种类按实际来源解释同一组数字（和风/彩云含义不同）。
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
                // 小时标签与来源校验、缓存窗口同一解析入口：省略秒的供应商时间也要显示真实时刻。
                let time = hour.get("forecastTime").and_then(Value::as_str).and_then(crate::backend::features::weather::forecast_time).map(|time| time.with_timezone(&tz).format("%H:%M").to_string()).unwrap_or_else(|| "--:--".to_string());
                let temperature = temperature_text(hour.pointer("/temperature/value").and_then(Value::as_f64));
                weather.hours.push(WeatherHour { time, code: condition_code(hour.pointer("/condition/code")), temperature });
            }
        }
        if weather.today_range.is_none() && value["current"].is_object() { weather.today_range = Some("今天 --–--".into()); }
        weather
    }
}

/// 小时格两侧内边距（DIP）：只留文本呼吸，不再用固定 56 DIP 列宽撑出空白。
const HOUR_CELL_PAD: f32 = 4.;
/// 小时列间距（DIP）：比旧 8 DIP、上一轮 6 DIP 更紧凑，字号与内容不变。
const HOUR_CELL_GAP: f32 = 4.;
/// 一行最多显示 12 个完整小时（视觉规范上限）。
const HOUR_VISIBLE_MAX: usize = 12;
/// 小时格天气图标边长（DIP）：视觉稿 16 DIP 的 1.8 倍；与时间、温度共用列中线。
const HOUR_GLYPH: f32 = 16. * 1.8;
/// 普通小时行里时间/图标/温度之间的上下间距（DIP）。
const HOUR_ROW_GAP: f32 = 6.;
/// 紧凑小时行（摘要档）上下间距（DIP），比完整档更紧。
const HOUR_ROW_GAP_COMPACT: f32 = 3.;
/// 紧凑档滚动条预留高度（DIP）：滚轮线画在行底，留 2 DIP 不压温度；完整档仍用 10。
const COMPACT_BAR_RESERVE: f32 = 8.;

/// 可见小时列等宽：按实测的最小可读列宽决定能展示多少列。
fn hour_stride_for_cell(width: f32, hours: usize, cell: f32) -> f32
{
    let slot = cell + HOUR_CELL_GAP;
    let visible = (((width + HOUR_CELL_GAP) / slot).floor() as usize).clamp(1, HOUR_VISIBLE_MAX).min(hours.max(1));
    (width + HOUR_CELL_GAP) / visible as f32
}
fn hour_limit(width: f32, hours: usize, cell: f32) -> f32 { (hour_stride_for_cell(width, hours, cell) * hours as f32 - HOUR_CELL_GAP - width).max(0.) }

#[cfg(test)]
fn hour_stride(width: f32, hours: usize, font: f32) -> f32 {
    let cell = caption_width("00:00", (font - 2.).max(11.), 400).max(caption_width("-18°", font, 400)).max(HOUR_GLYPH) + 2. * HOUR_CELL_PAD;
    hour_stride_for_cell(width, hours, cell)
}

/// 小时条按下：指针相对滑块的抓取偏移。按在滑块上保持手指位置；按在轨道空白处让滑块中心对齐指针。
/// 按在小时列上（轨道以外的整条小时模块）也要能继续拖动：抓取偏移取「指针 - 滑块起点」，
/// 按下瞬间比例不变、之后拖动 1:1 跟手，不会因为没按在细线上而跳位。
pub(in crate::native_ui::render) fn weather_bar_grab(track: Rect, thumb: Rect, point: (f32, f32)) -> f32
{
    if thumb.contains(point.0, point.1) { point.0 - thumb.x } else if track.contains(point.0, point.1) { thumb.width / 2. } else { point.0 - thumb.x }
}
/// 小时滚动条拖动：指针 → 偏移比例。换算用的是滑块行程（不是滚动上限），因此按住后偏移不会跳、拖起来 1:1 跟手，两端夹紧。
pub(in crate::native_ui::render) fn weather_bar_fraction(track: Rect, thumb: Rect, x: f32, grab: f32) -> f32
{
    let travel = (track.width - thumb.width).max(1.);
    ((x - track.x - grab).clamp(0., travel)) / travel
}

impl weather_layout::Layout {
    fn bar(&self, hours:usize, offset:f32)->Option<(Rect,Rect)> {
        let r=self.hourly?; let limit=self.scroll_limit(hours);
        if limit<0.01 || r.width<=0. { return None; }
        // 整条 24 DIP 可抓取，细线画在点击带底部，不占用额外文字行高。
        let track=Rect::new(r.x,r.bottom()-24.,r.width,24.);
        let width=(r.width*r.width/(r.width+limit)).max(24.).min(track.width);
        Some((track,Rect::new(track.x+(track.width-width)*offset.clamp(0.,limit)/limit,track.y,width,track.height)))
    }
}

impl Content
{
    /// 只收权威预报包；同一份数据投影一次，仅让当前仍绑定到该来源+城市的块失效。
    pub(in crate::native_ui::render) fn apply_weather_event(&mut self, scene:&WorkspaceSnapshot, font:u8, forecast:&Value)->bool {
        use crate::backend::features::weather::{City,validate_city_for_source};
        let (Ok(source),Ok(city))=(serde_json::from_value::<Source>(forecast["source"].clone()),serde_json::from_value::<City>(forecast["city"].clone())) else {return false};
        if validate_city_for_source(source,&city).is_err(){return false;}
        let mut projection=None; let mut changed=false;
        for c in scene.components.iter().filter(|c|c.component_id=="official.weather" && c.state["weatherSource"].as_str()==Some(source.key()) && c.state["weatherCityId"].as_str()==Some(&city.id)) {
            let mut next=projection.get_or_insert_with(||Weather::project(source,&city,Ok(forecast))).clone();
            next.set_display(&c.state,font);
            if let Some(old)=self.weather.get(&c.instance_id){next.last_mode.set(old.last_mode.get());next.presented.set(old.presented.get());if old==&next {continue;}next.presented.set(None);}
            self.weather.insert(c.instance_id.clone(),next); self.bump_instance(&c.instance_id); changed=true;
        }
        changed
    }
    /// 城市来自同一已验证绑定，获取预报失败不影响标题与详情。
    pub(in crate::native_ui::render) fn weather_title(&self, instance: &str) -> Option<&str> { self.weather.get(instance)?.title.as_deref() }
    pub(in crate::native_ui::render) fn weather_detail_url(&self, instance: &str) -> Option<&str> { self.weather.get(instance)?.detail.as_deref() }

    /// 天气格当前的显示模式：（是否固定档、模式标识）；没有该实例给 `None`。
    /// 菜单据此画「固定显示模式」勾选与「切换显示模式」单选。
    pub(in crate::native_ui::render) fn weather_display_mode(&self, instance: &str) -> Option<(bool, &'static str)>
    {
        let weather = self.weather.get(instance)?;
        // 固定档读保存值；自动档读最近一次几何实际选中的档（不再是保存的 summary）。
        let (fixed, mode) = match weather.fixed
        {
            Some(mode) => (true, mode),
            None => (false, weather.last_mode.get()),
        };
        Some((fixed, mode_label(mode)))
    }

    /// 优先借用本实例实际生成的布局；没画过或内容盒已变化时才使用诊断基线。
    fn weather_input_layout(&self, instance: &str, area: Rect) -> Option<weather_layout::Layout> {
        let w = self.weather.get(instance)?;
        Some(w.presented.get().filter(|(old_area, _)| *old_area == area).map_or_else(|| weather_layout::Layout::new(area,w), |(_, layout)| layout))
    }

    /// 小时模块的实际命中区与绘制共用同一个布局。
    pub(in crate::native_ui::render) fn weather_hourly_contains(&self, instance: &str, area: Rect, point: (f32, f32)) -> bool
    {
        self.weather_input_layout(instance, area).and_then(|layout| layout.hourly).is_some_and(|r| r.contains(point.0, point.1))
    }

    /// 命中、拖动与绘制使用同一轨道和滑块。
    pub(in crate::native_ui::render) fn weather_scrollbar(&self, instance:&str, area:Rect)->Option<(Rect,Rect)> {
        let w=self.weather.get(instance)?;
        self.weather_input_layout(instance,area)?.bar(w.hours.len(),self.weather_offset(instance))
    }
    fn weather_offset(&self, instance:&str)->f32 { self.weather_offsets.borrow().get(instance).copied().unwrap_or(0.) }
    fn set_weather_offset(&self, instance:&str,area:Rect, value:impl FnOnce(f32,f32)->f32)->bool {
        let Some(w)=self.weather.get(instance) else {return false};
        let Some(layout)=self.weather_input_layout(instance,area) else {return false};
        let limit=layout.scroll_limit(w.hours.len()); let old=self.weather_offset(instance).clamp(0.,limit);
        let next=value(old,limit).clamp(0.,limit); if old==next {return false;}
        self.weather_offsets.borrow_mut().insert(instance.into(),next); self.bump_instance(instance); true
    }
    pub(in crate::native_ui::render) fn set_weather_scroll_fraction(&self,instance:&str,area:Rect,fraction:f32)->bool { self.set_weather_offset(instance,area,|_,limit|fraction*limit) }
    pub(in crate::native_ui::render) fn scroll_weather(&self,instance:&str,area:Rect,delta:f32)->bool { self.set_weather_offset(instance,area,|old,_|old+delta) }

    pub(super) fn draw_weather(&self, list: &mut DrawList, area: Rect, id: &str, color: Color, params: &crate::native_ui::render::ui_params::UiParams)
    {
        if let Some(w) = self.weather.get(id)
        {
            let layout = weather_layout::Layout::with_params(area,w,params);
            w.last_mode.set(layout.mode());
            w.presented.set(Some((area, layout)));
            let offset = self.weather_offset(id);
            let (hover,press) = self.hover_press(id);
            layout.paint(list,w,color,offset,hover.as_deref(),press.as_deref(),params);
        }
    }
}

#[cfg(feature = "ui-workbench")]
impl Weather
{
    /// 只替换合成快照中的城市绑定，不改变天气是否就绪。
    pub(super) fn override_fixture_city(&mut self, sample: &str) { if let Some(city) = self.title.as_mut() { *city = sample.into(); } }

    /// 天气块的内容指纹：只有这些事实变化时才重建该块的绘制列表。
    pub(super) fn fingerprint(&self) -> u64
    {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.font.to_bits().hash(&mut hasher);
        self.source.key().hash(&mut hasher);
        self.fixed.map(mode_label).hash(&mut hasher);
        mode_label(self.last_mode.get()).hash(&mut hasher);
        self.code.hash(&mut hasher);
        self.temperature.hash(&mut hasher);
        self.condition.hash(&mut hasher);
        self.today_range.hash(&mut hasher);
        self.title.hash(&mut hasher);
        self.detail.hash(&mut hasher);
        self.footer.hash(&mut hasher);
        self.failure.hash(&mut hasher);
        self.hourly_error.hash(&mut hasher);
        self.daily_error.hash(&mut hasher);
        for hour in &self.hours { (hour.time.as_str(), hour.code.as_deref(), hour.temperature.as_str()).hash(&mut hasher); }
        for day in &self.days { (day.weekday.as_str(), day.description.as_str(), day.code.as_deref(), day.range.as_str(), day.is_today).hash(&mut hasher); }
        hasher.finish()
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

//! 诊断首帧的只读内容。读取权威用例，不启动刷新调度，不持有条目正文或凭据。
use super::{
    draw::{Color, DrawCommand, DrawList, Rect, TextAlign},
    host::{DemoReport, run_scene},
    workspace_scene::{config_dir, draw_with_content, read_scene_from},
};
use crate::{
    collect,
    contracts::{WorkspaceSnapshot, settings::ApplicationPreferences},
    weather::{Source, WeatherState},
};
use chrono::{Local, TimeZone, Timelike};
use serde_json::Value;
use chrono::Datelike;
use std::{collections::HashMap, path::Path, time::Duration};

/// 适配现有墙钟事件 Utc::now() 的本地文本展示；zh-CN 数字、AM/PM 和秒显示与 LocalClock 相同。
fn clock_text<T: TimeZone>(ms: Option<i64>, zone: &T, hour12: bool, seconds: bool) -> String
{
    let Some(t) = ms.filter(|&ms| ms != 0).and_then(|ms| zone.timestamp_millis_opt(ms).single())
    else
    {
        return "--:--:--".into();
    };
    let prefix = if hour12 { if t.hour() < 12 { "上午" } else { "下午" } } else { "" };
    let h = if hour12 { t.hour12().1 } else { t.hour() };
    let mut out = format!("{prefix}{h:02}:{:02}", t.minute());
    if seconds
    {
        out.push_str(&format!(":{:02}", t.second()));
    }
    out
}

/// 已解析的显示字段；绝不把无当前缓存当作实时天气。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Weather
{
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
pub(super) struct WeatherHour
{
    time: String,
    code: Option<String>,
    temperature: String,
}

/// 日预报的一行：星期、天气与最低–最高。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct WeatherDay
{
    weekday: String,
    is_today: bool, // 是今天：显示「今天」而不是星期（与页面同一判断）。
    code: Option<String>,
    range: String,
}

/// 天气图形代码：只接受数字串，其余当没有图形（不猜天气）。
fn condition_code(value: Option<&Value>) -> Option<String> { value.and_then(Value::as_str).map(str::trim).filter(|code| !code.is_empty() && code.chars().all(|character| character.is_ascii_digit())).map(str::to_string) }

/// 拖动/点击滚动条时的偏移换算：指针相对滑块顶部的抓取偏移 `grab`，结果钳在 `0..max`。
pub(super) fn collect_scroll_from_pointer(area: Rect, scroll_max: f32, pointer_y: f32, grab: f32) -> f32
{
    let total = (area.height + scroll_max).max(1.); // 内容总高 = 内容盒高 + 可滚动范围。
    let thumb_h = (area.height * area.height / total).max(16.).min(area.height);
    let travel = (area.height - thumb_h).max(0.);
    if travel <= 0. || scroll_max <= 0.
    {
        return 0.;
    }
    let progress = ((pointer_y - area.y - grab) / travel).clamp(0., 1.);
    progress * scroll_max
}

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
pub(super) enum WeatherMode
{
    Summary,
    Hourly,
    Daily,
    Full,
}

/// 门槛取视觉规范的「内容区进入门槛」，宽高必须同时满足；自动模式不用历史模式。
pub(super) fn weather_mode(width: f32, height: f32) -> WeatherMode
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
    fn empty(condition: &str) -> Self { Self { temperature: temperature_text(None), condition: condition.into(), code: None, today_range: None, hours: Vec::new(), days: Vec::new(), hourly_error: None, daily_error: None } }
    fn read(state: &WeatherState, config: &Value) -> Self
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
        match state.forecast(source, city)
        {
            Ok(value) => Self::from_forecast(&value, tz),
            Err(_) => Self::empty("当前天气暂不可用"),
        }
    }
    /// 从整包预报里取当前、当天范围、小时与 7 天；缺失的模块留空，不补假值。
    fn from_forecast(value: &Value, tz: chrono_tz::Tz) -> Self
    {
        let mut weather = Self::empty("当前天气暂不可用");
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
        for day in &days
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
                weather.today_range = Some(format!("今天 {} – {}", temperature_text(Some(low)), temperature_text(Some(high))));
            }
            let weekday = date.map(|date| ["周一", "周二", "周三", "周四", "周五", "周六", "周日"][date.weekday().num_days_from_monday() as usize]).unwrap_or("--").to_string();
            weather.days.push(WeatherDay { weekday, is_today: date == Some(today), code: condition_code(day.pointer("/daytime/condition/code")), range: format!("{} – {}", temperature_text(Some(low)), temperature_text(Some(high))) });
        }
        if let Some(hours) = value.pointer("/hourly/hours").and_then(Value::as_array)
        {
            for hour in hours.iter().take(12)
            {
                let time = hour.get("forecastTime").and_then(Value::as_str).and_then(|time| chrono::DateTime::parse_from_rfc3339(time).ok()).map(|time| time.with_timezone(&tz).format("%H:%M").to_string()).unwrap_or_else(|| "--:--".to_string());
                let temperature = temperature_text(hour.pointer("/temperature/value").and_then(Value::as_f64));
                weather.hours.push(WeatherHour { time, code: condition_code(hour.pointer("/condition/code")), temperature });
            }
        }
        weather
    }
}
/// 收集箱的一行：标题 + 压缩空行后的摘要（最多三行由绘制侧截断）。
#[derive(Debug)]
pub(super) struct CollectRow
{
    title: String,
    summary: String,
    source: CollectSource, // 悬停预览的内容来源（图片或 Markdown）。
    image: Option<super::draw::ImageRef>, // 图片条目的列表缩略图：解码首帧后共享像素。
}

/// 收集项预览来源：图片项给文件路径，其余给 Markdown 正文。
#[derive(Debug)]
pub(super) enum CollectSource
{
    Markdown(String),
    Image(std::path::PathBuf),
}

/// 图片条目的列表缩略图：复用预览的首帧解码（格式白名单、尺寸上限），失败就不画图、不占位。
fn decode_thumbnail(path: &Path) -> Option<super::draw::ImageRef>
{
    let frame = super::preview::decode_first_frame(path).ok()?;
    let image = crate::platform::windows::shell_image::ShellImage { width: frame.width as i32, height: frame.height as i32, bgra: frame.bgra, data_url: String::new() };
    Some(super::draw::ImageRef::new(std::sync::Arc::new(image)))
}

/// 收集项 → 列表行：标题/摘要按类型与可用性取页面口径（文本取首个 Markdown 标题或文件名；图片显示「图片」；
/// 文件显示路径；失效条目标题带「（不可用）」、摘要写「源路径无法访问」，也不再解码缩略图）。
fn collect_row(item: &crate::collect::CollectItem) -> CollectRow
{
    let base_title = match item.kind
    {
        crate::collect::CollectKind::Text => markdown_title(&item.content).unwrap_or_else(|| item.name.trim_end_matches(".md").to_string()),
        _ => item.display_name.clone(),
    };
    let title = if item.available { base_title } else { format!("{base_title}（不可用）") };
    let summary = if !item.available
    {
        "源路径无法访问".to_string()
    }
    else
    {
        match item.kind
        {
            crate::collect::CollectKind::Text => compact_summary(&collect_excerpt(&item.content)),
            crate::collect::CollectKind::Image => "图片".to_string(),
            crate::collect::CollectKind::File => item.path.clone().unwrap_or_else(|| item.display_name.clone()),
        }
    };
    CollectRow
    {
        title,
        summary,
        source: match (item.kind, item.path.as_deref())
        {
            (crate::collect::CollectKind::Image, Some(path)) => CollectSource::Image(std::path::PathBuf::from(path)),
            _ => CollectSource::Markdown(item.content.clone()),
        },
        image: match (item.kind, item.available, item.path.as_deref())
        {
            (crate::collect::CollectKind::Image, true, Some(path)) => decode_thumbnail(std::path::Path::new(path)),
            _ => None,
        },
    }
}

/// 文本收集项的首个 Markdown 标题（`# 标题` 到 `###### 标题`），没有就给 None。
fn markdown_title(content: &str) -> Option<String>
{
    content.lines().find_map(|line|
    {
        let trimmed = line.trim_start();
        let hashes = trimmed.chars().take_while(|character| *character == '#').count();
        (1..=6).contains(&hashes).then(|| trimmed[hashes..].trim()).filter(|title| !title.is_empty()).map(str::to_string)
    })
}

/// 收集箱一行的实际高度：标题 18 + 摘要实际行数（最多三行）× 18；图片条目至少等于图像槽高（宽 × 2/3）。
fn collect_row_height(item: &CollectRow, image_width: f32) -> f32
{
    let lines = (item.summary.lines().count().min(3)) as f32;
    let mut height = 18. + lines * 12. * 1.5;
    if item.image.is_some()
    {
        height = height.max(image_width * 2. / 3.);
    }
    height
}

/// Markdown 摊平成纯文本摘要（页面 `collectExcerpt` 同口径）：行内强调/链接只取文字，图片转「[图片：说明]」，
/// 代码块、列表项与段落之间保留换行；不做渲染，不执行任何脚本。
fn collect_excerpt(markdown: &str) -> String
{
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let mut out = String::new();
    let mut image_alt = String::new();
    let mut in_image = false;
    for event in Parser::new(markdown)
    {
        match event
        {
            Event::Start(Tag::Image { .. }) => in_image = true,
            Event::End(TagEnd::Image) =>
            {
                in_image = false;
                out.push_str(&format!("[图片：{}]", image_alt.trim()));
                image_alt.clear();
            }
            Event::Text(text) | Event::Code(text) =>
            {
                if in_image
                {
                    image_alt.push_str(&text);
                }
                else
                {
                    out.push_str(&text);
                }
            }
            Event::SoftBreak | Event::HardBreak => out.push('\n'),
            Event::End(TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item | TagEnd::CodeBlock) => out.push('\n'),
            _ =>
            {}
        }
    }
    out
}

/// 收集项摘要：去掉无意义空行与行首缩进，最多保留三行（视觉规范的展开态上限）。
fn compact_summary(content: &str) -> String
{
    content
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .take(3)
        .collect::<Vec<_>>()
        .join("\n")
}

pub(super) struct Content
{
    /// 文件夹门户目录会话：当前路径、条目、滚动与选中（不持久化）。
    portals: super::portal_session::PortalSessions,
    clock: std::cell::RefCell<String>, // 本地时间文本：输入原型按秒刷新（页面同样走定时器）。
    weather: HashMap<String, Weather>,
    collect: Vec<CollectRow>,
    collect_names: Vec<String>, // 与 collect 同序的文件名，双击打开编辑窗用。
    collect_note: Option<String>,
    collect_image_width: f32, // 列表图片宽度（偏好 collectImagePreviewWidth，高 = 宽 × 2/3）。
    scrolls: std::cell::RefCell<HashMap<String, f32>>, // 实例 → 收集箱滚动偏移（DIP，不持久化）。
    weather_pages: std::cell::RefCell<HashMap<String, usize>>, // 实例 → 小时预报页码（不持久化）。
    hovers: std::cell::RefCell<HashMap<String, String>>, // 实例 → 悬停控件（不持久化）。
    presses: std::cell::RefCell<HashMap<String, String>>, // 实例 → 按下控件（不持久化）。
}
/// 小时预报标题行的翻页按钮（上一条、下一条）：贴内容盒右侧，各 24×18 DIP。
pub(super) fn weather_hourly_buttons(area: Rect) -> (Rect, Rect)
{
    let next = Rect::new(area.right() - 24., area.y, 24., 18.);
    let prev = Rect::new(next.x - 24., area.y, 24., 18.);
    (prev, next)
}

/// 小时预报分页：可见格数 = (宽 + 8) / 64 取整、夹在 1–12，且不超过总数；页数向上取整。
pub(super) fn hourly_paging(width: f32, hours: usize) -> (usize, usize)
{
    let visible = (((width + 8.) / 64.).floor() as usize).clamp(1, 12).min(hours.max(1));
    let pages = (hours.max(1) + visible - 1) / visible;
    (visible, pages)
}

/// 收集箱底部固定两条带（视觉规范：投放带与状态栏各 24 DIP）；返回（列表区、投放带、状态栏）。
pub(super) fn collect_bands(area: Rect) -> (Rect, Rect, Rect)
{
    // 矮于 72 的内容盒不切两条带：页面最小内容视口 164×110 才有这个空间，过矮时先保证列表可见。
    if area.height < 72.
    {
        let empty = Rect::new(area.x, area.bottom(), area.width, 0.);
        return (area, empty, empty);
    }
    let list_h = (area.height - 48.).max(0.);
    let status = Rect::new(area.x, area.bottom() - 24., area.width, 24.);
    let drop = Rect::new(area.x, status.y - 24., area.width, 24.);
    (Rect::new(area.x, area.y, area.width, list_h), drop, status)
}

impl Content
{
    /// 继承上一份内容里的门户会话：绑定路径不变则保留当前目录与交互状态并重读目录。
    pub(super) fn keep_portals_from(&mut self, old: &mut Self)
    {
        self.portals.adopt(&mut old.portals);
    }

    /// 某个门户实例的只读视图。
    pub(super) fn portal_view(&self, id: &str) -> Option<super::portal_tile::PortalView> { self.portals.view(id) }

    /// 某个门户实例的可变会话集合（导航、滚动、选中与重试）。
    pub(super) fn portals_mut(&mut self) -> &mut super::portal_session::PortalSessions { &mut self.portals }

    /// 某个门户实例的只读会话集合（条目路径与绑定根目录）。
    pub(super) fn portal_sessions(&self) -> &super::portal_session::PortalSessions { &self.portals }

    /// 某个门户实例的滚动偏移。
    pub(super) fn portal_scroll(&self, id: &str) -> f32 { self.portals.scroll(id) }


    /// 收集箱滚动条几何：轨道（右侧 4 DIP 整列）与滑块；不可滚动时返回 None。
    pub(super) fn collect_scrollbar(&self, area: Rect, instance: &str) -> Option<(Rect, Rect)>
    {
        let scroll_max = self.collect_scroll_max(area);
        if scroll_max <= 0.
        {
            return None;
        }
        let total = self.collect_total_height(area).max(1.);
        let thumb_h = (area.height * area.height / total).max(16.).min(area.height);
        let travel = (area.height - thumb_h).max(0.);
        let progress = (self.collect_scroll(instance) / scroll_max).clamp(0., 1.);
        Some((Rect::new(area.right() - 4., area.y, 4., area.height), Rect::new(area.right() - 4., area.y + travel * progress, 4., thumb_h)))
    }

    /// 记录某实例的悬停控件；`None` 清掉。
    pub(super) fn set_hover(&self, instance: &str, control: Option<&str>)
    {
        match control
        {
            Some(control) => self.hovers.borrow_mut().insert(instance.to_string(), control.to_string()),
            None => self.hovers.borrow_mut().remove(instance),
        };
    }

    /// 记录某实例的按下控件；`None` 清掉。
    pub(super) fn set_pressed(&self, instance: &str, control: Option<&str>)
    {
        match control
        {
            Some(control) => self.presses.borrow_mut().insert(instance.to_string(), control.to_string()),
            None => self.presses.borrow_mut().remove(instance),
        };
    }

    /// 某实例的悬停/按下控件（绘制用）。
    fn hover_press(&self, instance: &str) -> (Option<String>, Option<String>)
    {
        (self.hovers.borrow().get(instance).cloned(), self.presses.borrow().get(instance).cloned())
    }

    /// 小时翻页按钮命中：点在可用按钮上返回步长（-1/1），禁用态与按钮外返回 None。
    pub(super) fn weather_hourly_button_at(&self, instance: &str, area: Rect, point: (f32, f32)) -> Option<isize>
    {
        let hours = self.weather.get(instance).map_or(0, |weather| weather.hours.len());
        let (_, pages) = hourly_paging(area.width, hours);
        if pages <= 1
        {
            return None;
        }
        let page = self.weather_page(instance, area.width);
        let (prev, next) = weather_hourly_buttons(area);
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

    /// 收集箱内容总高（含间距），用于滚动范围。
    pub(super) fn collect_total_height(&self, area: Rect) -> f32
    {
        let mut height = 0f32;
        for item in &self.collect
        {
            height += collect_row_height(item, self.collect_image_width) + 6.;
        }
        height
    }

    /// 可滚动范围：内容高于内容盒时的最大偏移。
    pub(super) fn collect_scroll_max(&self, area: Rect) -> f32 { (self.collect_total_height(area) - area.height).max(0.) }

    /// 读取/写入某实例的滚动偏移；到边界钳位。
    pub(super) fn collect_scroll(&self, instance: &str) -> f32 { self.scrolls.borrow().get(instance).copied().unwrap_or(0.) }
    pub(super) fn set_collect_scroll(&self, instance: &str, value: f32) { self.scrolls.borrow_mut().insert(instance.to_string(), value.max(0.)); }


    /// 某实例当前小时预报页（越界时按页数收束）。
    pub(super) fn weather_page(&self, instance: &str, width: f32) -> usize
    {
        let hours = self.weather.get(instance).map_or(0, |weather| weather.hours.len());
        let (_, pages) = hourly_paging(width, hours);
        self.weather_pages.borrow().get(instance).copied().unwrap_or(0).min(pages.saturating_sub(1))
    }

    /// 翻页：`step` 正负决定方向，越界钳位后返回新页。
    pub(super) fn step_weather_page(&self, instance: &str, width: f32, step: isize) -> usize
    {
        let hours = self.weather.get(instance).map_or(0, |weather| weather.hours.len());
        let (_, pages) = hourly_paging(width, hours);
        let current = self.weather_page(instance, width) as isize;
        let next = (current + step).clamp(0, pages.saturating_sub(1) as isize) as usize;
        self.weather_pages.borrow_mut().insert(instance.to_string(), next);
        next
    }

    /// 收集箱行布局（含滚动）：每条 = 标题 18 + 摘要（≤3 行，12×1.5×3）+ 间距 6（视觉规范的条目间距）；只保留与内容盒相交的行。
    pub(super) fn collect_layout_for(&self, area: Rect, instance: &str) -> Vec<(usize, Rect)>
    {
        let scroll = self.collect_scroll(instance);
        let mut layout = Vec::new();
        let mut y = 0f32;
        for (index, item) in self.collect.iter().enumerate()
        {
            let bottom = y + collect_row_height(item, self.collect_image_width);
            let top = area.y + y - scroll;
            let bottom = area.y + bottom - scroll;
            if bottom > area.y && top < area.bottom()
            {
                let clipped_top = top.max(area.y);
                let clipped_bottom = bottom.min(area.bottom());
                layout.push((index, Rect::new(area.x, clipped_top, area.width, clipped_bottom - clipped_top)));
            }
            y = bottom - area.y + scroll + 6.;
        }
        layout
    }

    /// 收集箱行布局（无滚动）：测试与不滚动的调用方用。
    pub(super) fn collect_layout(&self, area: Rect) -> Vec<(usize, Rect)>
    {
        let mut layout = Vec::new();
        let mut y = 0f32;
        for (index, item) in self.collect.iter().enumerate()
        {
            if y >= area.height
            {
                break;
            }
            let title_h = (area.height - y).min(18.);
            let mut bottom = y + title_h;
            if !item.summary.is_empty() && bottom < area.height
            {
                let lines = (item.summary.lines().count().min(3)) as f32;
                bottom += (area.height - bottom).min(lines * 12. * 1.5);
            }
            layout.push((index, Rect::new(area.x, area.y + y, area.width, bottom - y)));
            y = bottom + 6.;
        }
        layout
    }

    /// 指针落在那一条收集项上；不在任何一行的可见范围内给 None。
    pub(super) fn collect_row_at(&self, area: Rect, instance: &str, point: (f32, f32)) -> Option<usize>
    {
        self.collect_layout_for(area, instance).into_iter().find(|(_, rect)| rect.contains(point.0, point.1)).map(|(index, _)| index)
    }

    /// 最新一条收集项的（标题、摘要首行）：收起态标题轨道用（页面 collapsedTitle / subtitle）。
    pub(super) fn collect_peek(&self) -> Option<(&str, &str)>
    {
        let row = self.collect.first()?;
        Some((row.title.as_str(), row.summary.lines().next().unwrap_or("")))
    }

    /// 第 index 条的预览内容。
    pub(super) fn collect_preview(&self, index: usize) -> Option<&CollectSource> { self.collect.get(index).map(|row| &row.source) }

    /// 第 `index` 行的收集项文件名（与绘制行同序，双击打开编辑窗用）。
    pub(super) fn collect_name(&self, index: usize) -> Option<&str> { self.collect_names.get(index).map(String::as_str) }

    pub(super) fn read(dir: &Path, s: &WorkspaceSnapshot, p: &ApplicationPreferences) -> Self
    {
        let w = WeatherState::new(dir);
        let weather = s.components.iter().filter(|c| c.component_id == "official.weather").map(|c| (c.instance_id.clone(), Weather::read(&w, &c.state))).collect();
        // 列表失败与空列表分开：失败给可读原因，不伪装成「没有收集项」。
        let (collect, collect_names, collect_note) = match collect::list_existing(dir)
        {
            Ok(items) => (items.iter().map(collect_row).collect(), items.iter().map(|item| item.name.clone()).collect(), None),
            Err(_) => (Vec::new(), Vec::new(), Some("收集项暂不可用".to_string())),
        };
        Self { collect_image_width: p.collect_image_preview_width as f32, clock: std::cell::RefCell::new(clock_text(Some(crate::tools::time::host_unix_millis()), &Local, p.clock_hour12, p.clock_show_seconds)), weather, collect, collect_names, collect_note, portals: super::portal_session::PortalSessions::read(&s.folder_portals, p.folder_portal_enabled), scrolls: Default::default(), weather_pages: Default::default(), hovers: Default::default(), presses: Default::default() }
    }
    /// 按当前偏好重算本地时间；文本变化返回 true（输入原型在定时器里调用并重绘）。
    pub(super) fn update_clock(&self, p: &ApplicationPreferences) -> bool
    {
        let text = clock_text(Some(crate::tools::time::host_unix_millis()), &Local, p.clock_hour12, p.clock_show_seconds);
        let mut clock = self.clock.borrow_mut();
        if *clock == text
        {
            return false;
        }
        *clock = text;
        true
    }

    /// 每条行框受格子内容内边距与剩余高度双重限制；收集箱按行模型绘制，超出内容盒的行不画（原生暂无滚动）。
    pub(super) fn draw(&self, list: &mut DrawList, component: &str, id: &str, r: Rect, header: f32, color: Color)
    {
        let area = Rect::new(r.x + 10., r.y + header + 6., (r.width - 20.).max(0.), (r.height - header - 12.).max(0.));
        if area.width <= 0. || area.height <= 0.
        {
            return;
        }
        list.push(DrawCommand::PushClip { rect: area });
        let mut row = |label: &str, y: f32, size: f32, weight: u16, align: TextAlign| {
            let h = (area.height - y).min(size * 1.5);
            if h > 0.
            {
                list.push(DrawCommand::Caption { rect: Rect::new(area.x, area.y + y, area.width, h), text: label.into(), size, weight, color, align });
            }
        };
        match component
        {
            "official.local-clock" =>
            {
                let clock = self.clock.borrow().clone();
                // 时钟用等宽数字：走秒时字宽不跳（页面 font-variant-numeric: tabular-nums）。
                let y = ((area.height - 30.) / 2.).max(0.);
                let h = (area.height - y).min(20. * 1.5);
                if h > 0.
                {
                    list.push(DrawCommand::TabularCaption { rect: Rect::new(area.x, area.y + y, area.width, h), text: clock, size: 20., weight: 400, color, align: TextAlign::Center });
                }
            }
            "official.collect-box" =>
            {
                if let Some(note) = &self.collect_note
                {
                    row(note, 0., 13., 400, TextAlign::Start);
                }
                else if self.collect.is_empty()
                {
                    row("暂无收集项", 0., 13., 400, TextAlign::Start);
                }
                else
                {
                    // 展开态：行几何与命中共用 collect_layout，超出列表区的行不画。
                    let (area, _, status) = collect_bands(area);
                    for (index, rect) in self.collect_layout_for(area, id)
                    {
                        let item = &self.collect[index];
                        let title_h = 18f32.min(rect.height);
                        // 图片条目：左侧 78×52 图像槽（contain 居中），文字右移 86 DIP。
                        let text_x = if let Some(image) = &item.image
                        {
                            let slot_h = (self.collect_image_width * 2. / 3.).min(rect.height);
                            let slot = Rect::new(rect.x, rect.y, self.collect_image_width.min(rect.width), slot_h);
                            let target = super::draw::fit_center((image.width(), image.height()), slot);
                            if target.width > 0. && target.height > 0.
                            {
                                list.push(DrawCommand::Image { rect: target, image: image.clone() });
                            }
                            rect.x + self.collect_image_width + 8.
                        }
                        else
                        {
                            rect.x
                        };
                        let text_w = (rect.right() - text_x).max(0.);
                        list.push(DrawCommand::Caption { rect: Rect::new(text_x, rect.y, text_w, title_h), text: item.title.clone(), size: 13., weight: 400, color, align: TextAlign::Start });
                        if !item.summary.is_empty() && rect.height > title_h
                        {
                            list.push(DrawCommand::Caption { rect: Rect::new(text_x, rect.y + title_h, text_w, rect.height - title_h), text: item.summary.clone(), size: 12., weight: 400, color, align: TextAlign::Start });
                        }
                    }
                    // 滚动条：只画 4 DIP 覆盖式滑块（页面是系统滚动条，原生先给可滚动提示，不占行宽）。
                    if let Some((_, thumb)) = self.collect_scrollbar(area, id)
                    {
                        let (hover, press) = self.hover_press(id);
                        let alpha = if press.as_deref() == Some("scrollbar") { 0.75 } else if hover.as_deref() == Some("scrollbar") { 0.6 } else { 0.45 };
                        list.push(DrawCommand::FillRoundRect { rect: thumb, radius: 2., color: color.with_alpha(alpha) });
                    }
                    // 状态栏：与页面同一口径（读取失败 / N 项），次要色 70%；矮内容盒没有状态轨道就不画。
                    if status.height > 0.
                    {
                        let status_text = if self.collect_note.is_some() { "读取失败".to_string() } else { format!("{} 项", self.collect.len()) };
                        list.push(DrawCommand::Caption { rect: status, text: status_text, size: 12., weight: 400, color: color.with_alpha(0.7), align: TextAlign::Start });
                    }
                }
            }
            "official.weather" =>
            {
                if let Some(w) = self.weather.get(id)
                {
                    match weather_mode(area.width, area.height)
                    {
                        WeatherMode::Summary => weather_current(list, area, w, color),
                        WeatherMode::Hourly =>
                        {
                            let (hover, press) = self.hover_press(id);
                            weather_hourly(list, area, w, color, self.weather_page(id, area.width), hover.as_deref(), press.as_deref());
                        }
                        WeatherMode::Daily => weather_daily(list, area, w, color),
                        WeatherMode::Full =>
                        {
                            let (hover, press) = self.hover_press(id);
                            weather_full(list, area, w, color, self.weather_page(id, area.width), hover.as_deref(), press.as_deref());
                        }
                    }
                }
            }            _ =>
            {}
        }
        list.push(DrawCommand::PopClip);
    }
}

/// 当前天气块：温度在左，右侧是天气与今天的范围；范围缺失时只画天气。
fn weather_current(list: &mut DrawList, area: Rect, w: &Weather, color: Color)
{
    // 主图标 28px（视觉规范），左侧占位后温度与文字依次排开。
    let icon = 28f32.min(area.height).min(area.width * 0.25);
    weather_glyph(list, Rect::new(area.x, area.y, icon, icon), w.code.as_deref(), color);
    let temp_w = (area.width * 0.4).min(78.);
    let gap = 8f32.min((area.width - temp_w) / 2.).max(0.);
    let x = area.x + icon + 8.;
    let txt_x = x + temp_w + gap;
    let txt_w = (area.right() - txt_x).max(0.);
    let line_h = (area.height / 2.).min(19.5);
    let temp_h = area.height.min(26.);
    list.push(DrawCommand::Caption { rect: Rect::new(x, area.y, temp_w, temp_h), text: w.temperature.clone(), size: 26., weight: 400, color, align: TextAlign::Start });
    list.push(DrawCommand::Caption { rect: Rect::new(txt_x, area.y, txt_w, line_h), text: w.condition.clone(), size: 13., weight: 400, color, align: TextAlign::Start });
    if let Some(range) = &w.today_range
    {
        list.push(DrawCommand::Caption { rect: Rect::new(txt_x, area.y + line_h, txt_w, line_h), text: range.clone(), size: 12., weight: 400, color, align: TextAlign::Start });
    }
}

/// 小时预报：每格不少于 56 DIP、间距 8、最多 12 格；只画第一页（原生暂无翻页）。
fn weather_hourly(list: &mut DrawList, area: Rect, w: &Weather, color: Color, page: usize, hover: Option<&str>, press: Option<&str>)
{
    // 标题行：左边模块名、右边翻页按钮（与页面同一组，禁用态用次要色）。
    let (visible, pages) = hourly_paging(area.width, w.hours.len());
    list.push(DrawCommand::Caption { rect: Rect::new(area.x, area.y, (area.width - 56.).max(0.), 14.), text: "小时预报".into(), size: 12., weight: 400, color, align: TextAlign::Start });
    let (prev, next) = weather_hourly_buttons(area);
    if pages > 1
    {
        let disabled = color.with_alpha(0.38);
        for (control, rect) in [("page-prev", prev), ("page-next", next)]
        {
            if press == Some(control)
            {
                list.push(DrawCommand::FillRoundRect { rect, radius: 4., color: color.with_alpha(0.20) });
            }
            else if hover == Some(control)
            {
                list.push(DrawCommand::FillRoundRect { rect, radius: 4., color: color.with_alpha(0.12) });
            }
        }
        list.push(DrawCommand::Caption { rect: prev, text: "‹".into(), size: 13., weight: 400, color: if page == 0 { disabled } else { color }, align: TextAlign::Center });
        list.push(DrawCommand::Caption { rect: next, text: "›".into(), size: 13., weight: 400, color: if page + 1 >= pages { disabled } else { color }, align: TextAlign::Center });
    }
    let cells = Rect::new(area.x, area.y + 16., area.width, (area.height - 16.).max(0.));
    let cell_w = ((cells.width - 8. * (visible as f32 - 1.)) / visible as f32).max(0.);
    let start = page * visible;
    for (index, hour) in w.hours.iter().skip(start).take(visible).enumerate()
    {
        let x = cells.x + index as f32 * (cell_w + 8.);
        list.push(DrawCommand::Caption { rect: Rect::new(x, cells.y, cell_w, 14.), text: hour.time.clone(), size: 11., weight: 400, color, align: TextAlign::Center });
        let icon = 16f32.min(cell_w).min(18.);
        weather_glyph(list, Rect::new(x + (cell_w - icon) / 2., cells.y + 15., icon, icon), hour.code.as_deref(), color);
        list.push(DrawCommand::Caption { rect: Rect::new(x, cells.y + 34., cell_w, 18.), text: hour.temperature.clone(), size: 13., weight: 400, color, align: TextAlign::Center });
    }
    if w.hours.is_empty()
    {
        let notice = w.hourly_error.clone().unwrap_or_else(|| "小时预报暂不可用".to_string());
        list.push(DrawCommand::Caption { rect: Rect::new(area.x, area.y + 16., area.width, 14.), text: notice, size: 12., weight: 400, color, align: TextAlign::Start });
    }
    else if let Some(notice) = &w.hourly_error
    {
        let y = area.bottom() - 12.;
        if y >= area.y + 50.
        {
            list.push(DrawCommand::Caption { rect: Rect::new(area.x, y, area.width, 12.), text: notice.clone(), size: 11., weight: 400, color, align: TextAlign::Start });
        }
    }
}

/// 日预报：最多 7 行，每行星期、天气、最低–最高；超高时压缩行高、放不下的行不画。
fn weather_daily(list: &mut DrawList, area: Rect, w: &Weather, color: Color)
{
    let rows = w.days.len().min(7).max(1);
    let row_h = (area.height / rows as f32).clamp(18., 30.);
    for (index, day) in w.days.iter().take(rows).enumerate()
    {
        let y = area.y + index as f32 * row_h;
        if y + row_h > area.bottom() + 0.01
        {
            break;
        }
        let range_w = (area.width * 0.35).min(110.);
        let label = if day.is_today { "今天".to_string() } else { day.weekday.clone() };
        list.push(DrawCommand::Caption { rect: Rect::new(area.x, y, 44., row_h), text: label, size: 13., weight: 400, color, align: TextAlign::Start });
        let icon = 16f32.min(row_h).min((area.width - 44. - range_w).max(0.));
        weather_glyph(list, Rect::new(area.x + 44., y + (row_h - icon) / 2., icon, icon), day.code.as_deref(), color);
        list.push(DrawCommand::Caption { rect: Rect::new(area.right() - range_w, y, range_w, row_h), text: day.range.clone(), size: 13., weight: 400, color, align: TextAlign::End });
    }
    if w.days.is_empty()
    {
        let notice = w.daily_error.clone().unwrap_or_else(|| "日预报暂不可用".to_string());
        list.push(DrawCommand::Caption { rect: Rect::new(area.x, area.y, area.width, 14.), text: notice, size: 12., weight: 400, color, align: TextAlign::Start });
    }
    else if let Some(notice) = &w.daily_error
    {
        let used = (w.days.len().min(7).max(1)) as f32 * row_h;
        if area.y + used + 12. <= area.bottom()
        {
            list.push(DrawCommand::Caption { rect: Rect::new(area.x, area.y + used, area.width, 12.), text: notice.clone(), size: 11., weight: 400, color, align: TextAlign::Start });
        }
    }
}

/// 完整预报：当前天气在上，小时条在中，日预报占剩余高度。
fn weather_full(list: &mut DrawList, area: Rect, w: &Weather, color: Color, page: usize, hover: Option<&str>, press: Option<&str>)
{
    let current_h = area.height.min(66.);
    weather_current(list, Rect::new(area.x, area.y, area.width, current_h), w, color);
    // 模块标题与页面同一组：小时预报、7 天预报各占 18 DIP。
    let hourly_top = area.y + current_h + 6.;
    if hourly_top + 18. + 44. <= area.bottom()
    {
        weather_hourly(list, Rect::new(area.x, hourly_top, area.width, 18. + 44.), w, color, page, hover, press);
    }
    let daily_top = hourly_top + 18. + 44. + 8.;
    if daily_top + 18. < area.bottom()
    {
        list.push(DrawCommand::Caption { rect: Rect::new(area.x, daily_top, area.width, 18.), text: "7 天预报".into(), size: 12., weight: 400, color, align: TextAlign::Start });
        weather_daily(list, Rect::new(area.x, daily_top + 18., area.width, area.bottom() - daily_top - 18.), w, color);
    }
}

/// 真实快照仅在这个显式入口内启用时钟和展开收集箱；样例分支完全不读取真实数据。
pub fn run_content(example: bool) -> windows::core::Result<DemoReport>
{
    if example
    {
        return run_scene(Duration::from_secs(8), |_, _, _, _| {
            let mut l = DrawList::new();
            let r = Rect::new(36., 36., 164., 90.);
            l.push(DrawCommand::FillRoundRect { rect: r, radius: 4., color: Color(0x202628ff) });
            for (y, label) in [(6., "截断样例 · 非真实天气"), (34., "示例市超长中文地点 · District 123456789 · 城市名称超长截断验证")]
            {
                l.push(DrawCommand::Caption { rect: Rect::new(r.x + 10., r.y + y, r.width - 20., 24.), text: label.into(), size: 13., weight: 400, color: Color(0xe8eff0ff), align: TextAlign::Start });
            }
            l
        }, None);
    }
    let dir = config_dir()?;
    let (mut scene, mut preferences) = read_scene_from(&dir)?;
    let content = Content::read(&dir, &scene, &preferences);
    preferences.clock_enabled = true;
    for c in &scene.components
    {
        if c.component_id == "official.collect-box"
        {
            if let Some(a) = scene.tile_appearances.get_mut(&format!("component:{}", c.instance_id))
            {
                a.collapsed = false;
            }
        }
    }
    let monitors = crate::platform::windows::enumerate_desktop_monitors().map_err(|s| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, s))?;
    let remap = single_screen_projection(&scene, &monitors);
    if let Some((old, new)) = &remap
    {
        eprintln!("内容诊断：已重映射 {old} → {new}，仅内存显示，不更改布局");
    }
    run_scene(Duration::from_secs(8), |g, m, _, _| {
        let id = remap.as_ref().filter(|(_, new)| new == &m.id).map_or(m.id.as_str(), |(old, _)| old.as_str());
        draw_with_content(&scene, &preferences, id, g, Some(&content), None)
    }, None)
}

/// 不推断更换显示器的原因；只有三个目标均存在、同属一个旧屏并且边界可原样绘制时才接受别名。
fn single_screen_projection(s: &WorkspaceSnapshot, monitors: &[crate::contracts::DesktopHostMonitor]) -> Option<(String, String)>
{
    let [m] = monitors
    else
    {
        return None;
    };
    if m.dpi == 0
    {
        return None;
    }
    let (w, h) = (m.work_width as f64 * 96. / m.dpi as f64, m.work_height as f64 * 96. / m.dpi as f64);
    let kinds = ["official.local-clock", "official.weather", "official.collect-box"];
    let mut seen = [false; 3];
    let mut old = None;
    for c in &s.components
    {
        let Some(k) = kinds.iter().position(|&id| id == c.component_id)
        else
        {
            continue;
        };
        seen[k] = true;
        let id = c.projection_monitor_id.as_ref().unwrap_or(&c.monitor_id);
        let r = c.projection_monitor_id.as_ref().and(c.projection_bounds).unwrap_or(c.bounds);
        if id.is_empty() || id == &m.id || old.is_some_and(|o| o != id) || !(r.left >= 0. && r.top >= 0. && r.width > 0. && r.height > 0. && r.left + r.width <= w && r.top + r.height <= h)
        {
            return None;
        }
        old = Some(id);
    }
    if !seen.into_iter().all(|b| b)
    {
        return None;
    }
    Some((old?.clone(), m.id.clone()))
}

#[cfg(test)]
mod tests
{
    use super::*;
    #[test]
    fn diagnostic_projection_rejects_ambiguous_or_offscreen_layout()
    {
        let bounds = serde_json::json!({"left":0,"top":0,"width":200,"height":90});
        let tiles: Vec<_> = ["official.local-clock", "official.weather", "official.collect-box"].into_iter().map(|id| serde_json::json!({"instanceId":id,"componentId":id,"monitorId":"old","bounds":bounds,"stateVersion":1,"state":{}})).collect();
        let mut scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({"schemaVersion":1,"revision":1,"fences":[],"components":tiles,"unclassifiedItems":[]})).unwrap();
        let m = crate::contracts::DesktopHostMonitor { id: "new".into(), name: "display".into(), primary: true, x: 0, y: 0, width: 300, height: 190, work_x: 0, work_y: 0, work_width: 300, work_height: 190, dpi: 96, scale_factor: 1. };
        let one = std::slice::from_ref(&m);
        assert!(single_screen_projection(&scene, one).is_some());
        assert!(single_screen_projection(&scene, &[m.clone(), m.clone()]).is_none());
        scene.components[0].bounds.left = 250.;
        assert!(single_screen_projection(&scene, one).is_none());
        scene.components[0].bounds.left = 0.;
        scene.components[0].monitor_id = "elsewhere".into();
        assert!(single_screen_projection(&scene, one).is_none());
        scene.components.remove(0);
        assert!(single_screen_projection(&scene, one).is_none());
    }
    #[test]
    fn clock_matches_shared_intl_fixture()
    {
        #[derive(serde::Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Case
        {
            name: String,
            ms: Option<i64>,
            hour12: bool,
            seconds: bool,
            zone: String,
            expected: String,
        }
        let cases: Vec<Case> = serde_json::from_str(include_str!("../../../src/features/tile-content/clock/clockText.golden.json")).unwrap();
        for c in cases
        {
            let zone = c.zone.parse::<chrono_tz::Tz>().unwrap();
            assert_eq!(clock_text(c.ms, &zone, c.hour12, c.seconds), c.expected, "{}", c.name);
        }
    }
    /// 时钟：绘制读当前文本（20px、居中、等宽数字指令），刷新接口按偏好重算并在文本变化时回报。
    #[test]
    fn clock_draws_current_text_and_refreshes()
    {
        let content = Content { portals: Default::default(), clock: "10:00".to_string().into(), weather: HashMap::new(), collect: Vec::new(), collect_names: Vec::new(), collect_note: None, collect_image_width: 78., scrolls: Default::default(), weather_pages: Default::default(), hovers: Default::default(), presses: Default::default() };
        let mut list = DrawList::new();
        content.draw(&mut list, "official.local-clock", "id", Rect::new(0., 0., 200., 120.), 28., Color::TRANSPARENT);
        let shown = list.commands().iter().any(|command| matches!(command, DrawCommand::TabularCaption { text, size, .. } if text == "10:00" && (*size - 20.).abs() < 0.01));
        assert!(shown, "应画出当前时钟文本且字号 20：{:?}", list.commands());
        assert!(content.update_clock(&ApplicationPreferences::default()), "真实时间与测试文本不同，刷新应回报变化");
    }

    /// 收集箱：标题与压缩后的摘要按顺序绘制，超出内容盒的行被高度截断；列表失败与空列表分开显示。
    #[test]
    fn collect_box_draws_rows_and_separates_failure_from_empty()
    {
        let rows = vec![
            CollectRow { title: "第一条".into(), summary: compact_summary("第一行\n\n第二行"), source: CollectSource::Markdown("第一行正文".into()), image: None },
            CollectRow { title: "第二条".into(), summary: "只在够高时出现".into(), source: CollectSource::Markdown("第二段".into()), image: None },
        ];
        let content = Content { portals: Default::default(), clock: String::new().into(), weather: HashMap::new(), collect: rows, collect_names: Vec::new(), collect_note: None, collect_image_width: 78., scrolls: Default::default(), weather_pages: Default::default(), hovers: Default::default(), presses: Default::default() };
        let r = Rect::new(0., 0., 320., 200.);
        let mut list = DrawList::new();
        content.draw(&mut list, "official.collect-box", "id", r, 28., Color::TRANSPARENT);
        let texts: Vec<&str> = list.commands().iter().filter_map(|command| match command {
            DrawCommand::Caption { text, .. } => Some(text.as_str()),
            _ => None,
        }).collect();
        assert_eq!(texts, vec!["第一条", "第一行\n第二行", "第二条", "只在够高时出现", "2 项"], "顺序与摘要压缩按行模型，底部是状态栏");
        // 高度不足时只画放得下的行：标题 18 必须完整，摘要至少要有 1 行高度。
        let mut short = DrawList::new();
        content.draw(&mut short, "official.collect-box", "id", Rect::new(0., 0., 320., 28. + 12. + 14.), 28., Color::TRANSPARENT);
        let short_texts: Vec<&str> = short.commands().iter().filter_map(|command| match command {
            DrawCommand::Caption { text, .. } => Some(text.as_str()),
            _ => None,
        }).collect();
        assert_eq!(short_texts, vec!["第一条"], "放不下的条目与摘要不画：{short_texts:?}");
        // 列表失败不伪装成空列表；空列表给「暂无收集项」。
        let failed = Content { portals: Default::default(), clock: String::new().into(), weather: HashMap::new(), collect: Vec::new(), collect_names: Vec::new(), collect_note: Some("收集项暂不可用".into()), collect_image_width: 78., scrolls: Default::default(), weather_pages: Default::default(), hovers: Default::default(), presses: Default::default() };
        let mut failure = DrawList::new();
        failed.draw(&mut failure, "official.collect-box", "id", r, 28., Color::TRANSPARENT);
        assert!(failure.commands().iter().any(|command| matches!(command, DrawCommand::Caption { text, .. } if text == "收集项暂不可用")));
        let empty = Content { portals: Default::default(), clock: String::new().into(), weather: HashMap::new(), collect: Vec::new(), collect_names: Vec::new(), collect_note: None, collect_image_width: 78., scrolls: Default::default(), weather_pages: Default::default(), hovers: Default::default(), presses: Default::default() };
        let mut blank = DrawList::new();
        empty.draw(&mut blank, "official.collect-box", "id", r, 28., Color::TRANSPARENT);
        assert!(blank.commands().iter().any(|command| matches!(command, DrawCommand::Caption { text, .. } if text == "暂无收集项")));
    }

    /// 滚动条：内容超出时画一条 4 DIP 滑块（只在列表区，不含底部两条带），滑到末尾贴列表区底部；不超出时不画。
    /// 收集箱行的文件名与绘制行同序：双击按行号取到正确的编辑目标。
    #[test]
    fn collect_names_follow_row_order()
    {
        let row = |title: &str| CollectRow { title: title.into(), summary: String::new(), source: CollectSource::Markdown(String::new()), image: None };
        let content = Content { portals: Default::default(), clock: String::new().into(), weather: HashMap::new(), collect: vec![row("甲"), row("乙")], collect_names: vec!["a.md".into(), "b.md".into()], collect_note: None, collect_image_width: 78., scrolls: Default::default(), weather_pages: Default::default(), hovers: Default::default(), presses: Default::default() };
        assert_eq!(content.collect_name(0), Some("a.md"));
        assert_eq!(content.collect_name(1), Some("b.md"));
        assert_eq!(content.collect_name(2), None);
    }

    #[test]
    fn collect_scrollbar_appears_only_when_content_overflows()
    {
        let rows = (0..10).map(|index| CollectRow { title: format!("第{index}条"), summary: String::new(), source: CollectSource::Markdown(String::new()), image: None }).collect::<Vec<_>>();
        let content = Content { portals: Default::default(), clock: String::new().into(), weather: HashMap::new(), collect: rows, collect_names: Vec::new(), collect_note: None, collect_image_width: 78., scrolls: Default::default(), weather_pages: Default::default(), hovers: Default::default(), presses: Default::default() };
        let outer = Rect::new(0., 0., 200., 220.); // 组件外框。
        let content_box = Rect::new(10., 34., 180., 180.); // 内容盒：10 内边距、28 标题、底部 6（外框 220 高）。
        let area = collect_bands(content_box).0; // 列表区：去掉投放带与状态栏各 24。
        assert_eq!(area.height, 132., "列表区 = 内容盒 - 48");
        let bars = |content: &Content| {
            let mut list = DrawList::new();
            content.draw(&mut list, "official.collect-box", "c1", outer, 28., Color::TRANSPARENT);
            list.commands().iter().filter_map(|command| match command {
                DrawCommand::FillRoundRect { rect, radius, .. } if (*radius - 2.).abs() < 0.01 => Some(*rect),
                _ => None,
            }).collect::<Vec<_>>()
        };
        let top = bars(&content);
        assert_eq!(top.len(), 1, "可滚动时有一条滑块");
        assert!((top[0].x - (area.right() - 4.)).abs() < 0.01 && (top[0].width - 4.).abs() < 0.01, "滑块贴列表区右侧 4 DIP：{:?}", top[0]);
        assert!((top[0].y - area.y).abs() < 0.01, "未滚动时滑块在顶部：{:?}", top[0]);
        content.set_collect_scroll("c1", content.collect_scroll_max(area));
        let bottom = bars(&content);
        assert!((bottom[0].bottom() - area.bottom()).abs() < 0.01, "滚到底时滑块贴列表区底部：{:?}", bottom[0]);
        let single = Content { portals: Default::default(), clock: String::new().into(), weather: HashMap::new(), collect: vec![CollectRow { title: "只有一条".into(), summary: String::new(), source: CollectSource::Markdown(String::new()), image: None }], collect_names: Vec::new(), collect_note: None, collect_image_width: 78., scrolls: Default::default(), weather_pages: Default::default(), hovers: Default::default(), presses: Default::default() };
        assert!(bars(&single).is_empty(), "内容不超出时不画滑块");
        // 拖动换算：顶部给 0、底部给满偏移、中间按比例。
        let scroll_max = content.collect_scroll_max(area);
        let (track, thumb) = content.collect_scrollbar(area, "c1").expect("可滚动时应有滑块");
        assert_eq!(track.height, area.height, "轨道占满列表区高");
        let top = collect_scroll_from_pointer(area, scroll_max, area.y + thumb.height / 2., thumb.height / 2.);
        assert!(top.abs() < 0.01, "拖到顶部为 0：{top}");
        let bottom = collect_scroll_from_pointer(area, scroll_max, area.bottom(), thumb.height / 2.);
        assert!((bottom - scroll_max).abs() < 0.01, "拖到底部为满偏移：{bottom}");
        let middle = collect_scroll_from_pointer(area, scroll_max, area.y + thumb.height / 2. + (area.height - thumb.height) / 2., thumb.height / 2.);
        assert!(middle > 0. && middle < scroll_max, "中间按比例：{middle}");
    }
    /// 滚动：偏移改变可见行与命中；滚出内容盒的行不再命中，滚动范围到内容总高为止。
    #[test]
    fn collect_scroll_moves_rows_and_clamps()
    {
        let rows = (0..6).map(|index| CollectRow { title: format!("第{index}条"), summary: String::new(), source: CollectSource::Markdown(String::new()), image: None }).collect::<Vec<_>>();
        let content = Content { portals: Default::default(), clock: String::new().into(), weather: HashMap::new(), collect: rows, collect_names: Vec::new(), collect_note: None, collect_image_width: 78., scrolls: Default::default(), weather_pages: Default::default(), hovers: Default::default(), presses: Default::default() };
        let area = Rect::new(0., 0., 300., 100.);
        let total = content.collect_total_height(area);
        assert_eq!(total, 6. * (18. + 6.), "每条标题 18 加间距 6");
        assert_eq!(content.collect_scroll_max(area), total - 100., "滚动范围 = 内容高 - 内容盒高");
        assert_eq!(content.collect_row_at(area, "c1", (10., 10.)), Some(0), "未滚动时第一条在顶部");
        content.set_collect_scroll("c1", 26.);
        assert_eq!(content.collect_row_at(area, "c1", (10., 10.)), Some(1), "滚 26 DIP 后第一条移出、第二条到顶");
        content.set_collect_scroll("c1", 9999.);
        let last = content.collect_layout_for(area, "c1");
        assert!(last.iter().all(|(_, rect)| rect.bottom() <= area.bottom() + 0.01), "行不越出内容盒：{last:?}");
        assert_eq!(content.collect_scroll("c2"), 0., "不同实例互不影响");
    }

    /// 行命中：指针落在某条收集项的可见范围内才给出下标；行几何与绘制同源。
    #[test]
    fn collect_row_hit_matches_drawn_rows()
    {
        let rows = vec![
            CollectRow { title: "第一条".into(), summary: "摘要一".into(), source: CollectSource::Markdown("正文一".into()), image: None },
            CollectRow { title: "第二条".into(), summary: "摘要二".into(), source: CollectSource::Image(std::path::PathBuf::from("C:/tmp/pic.png")), image: None },
        ];
        let content = Content { portals: Default::default(), clock: String::new().into(), weather: HashMap::new(), collect: rows, collect_names: Vec::new(), collect_note: None, collect_image_width: 78., scrolls: Default::default(), weather_pages: Default::default(), hovers: Default::default(), presses: Default::default() };
        let area = Rect::new(10., 40., 300., 200.);
        let layout = content.collect_layout(area);
        assert_eq!(layout.len(), 2);
        let first = layout[0].1;
        let second = layout[1].1;
        assert_eq!(content.collect_row_at(area, "id", (first.x + 1., first.y + 1.)), Some(0), "第一条内的点");
        assert_eq!(content.collect_row_at(area, "id", (second.x + 1., second.y + 1.)), Some(1), "第二条内的点");
        assert_eq!(content.collect_row_at(area, "id", (first.x + 1., first.bottom() + 1.)), None, "行间距不属于任何一条");
        assert_eq!(content.collect_row_at(area, "id", (5., 5.)), None, "内容盒外不命中");
        assert!(matches!(content.collect_preview(0), Some(CollectSource::Markdown(text)) if text == "正文一"));
        assert!(matches!(content.collect_preview(1), Some(CollectSource::Image(path)) if path.ends_with("pic.png")));
    }

    /// 图片条目：列表画 78×52 图像槽（宽取偏好、高 = 宽 × 2/3），缩略图按 contain 居中；行高至少等于槽高。
    #[test]
    fn image_collect_row_draws_thumbnail_in_slot()
    {
        let dir = std::env::temp_dir().join(format!("desktop-tools-collect-thumb-{}", std::process::id()));
        let collect = dir.join("collect");
        std::fs::create_dir_all(&collect).unwrap();
        let file = std::fs::File::create(collect.join("pic.png")).unwrap();
        let mut encoder = png::Encoder::new(file, 96, 40);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().unwrap().write_image_data(&[10, 20, 30, 255].repeat(96 * 40)).unwrap();
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({ "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [], "components": [] })).unwrap();
        let p = ApplicationPreferences::default();
        let content = Content::read(&dir, &scene, &p);
        assert_eq!(content.collect.len(), 1);
        assert!(content.collect[0].image.is_some(), "图片条目应解码出缩略图");
        let outer = Rect::new(0., 0., 360., 280.);
        let area = Rect::new(10., 34., 340., 234.); // 内容盒（不含底部两条带）。
        let list_area = collect_bands(area).0;
        assert_eq!(content.collect_total_height(list_area), 52. + 6., "图片行高 = 78 × 2/3 = 52，加间距 6");
        let mut list = DrawList::new();
        content.draw(&mut list, "official.collect-box", "c1", outer, 28., Color::TRANSPARENT);
        let image = list.commands().iter().find_map(|command| match command {
            DrawCommand::Image { rect, .. } => Some(*rect),
            _ => None,
        }).expect("应画缩略图");
        assert!((image.width - 78.).abs() < 0.01 && (image.height - 32.5).abs() < 0.01, "96×40 等比 78×32.5：{image:?}");
        assert!((image.y - (list_area.y + (52. - 32.5) / 2.)).abs() < 0.01, "缩略图在槽内竖向居中：{image:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 列表行取页面口径：文本标题取首个 Markdown 标题、图片摘要「图片」、文件摘要路径、失效条目带「（不可用）」。
    #[test]
    fn collect_rows_follow_page_titles_and_summaries()
    {
        let item = |name: &str, kind: crate::collect::CollectKind, display: &str, path: Option<&str>, content: &str, available: bool| crate::collect::CollectItem { name: name.into(), kind, display_name: display.into(), path: path.map(str::to_string), content: content.into(), created_unix_ms: 0, pinned: false, available };
        let text_row = collect_row(&item("note.md", crate::collect::CollectKind::Text, "note", None, "# 标题\n正文第一行\n正文第二行", true));
        assert_eq!(text_row.title, "标题", "文本标题取首个 Markdown 标题");
        assert_eq!(text_row.summary, "标题\n正文第一行\n正文第二行", "摘要摊平 Markdown、压缩空行后保留三行");
        let image_row = collect_row(&item("img1", crate::collect::CollectKind::Image, "风景.png", None, "", true));
        assert_eq!((image_row.title.as_str(), image_row.summary.as_str()), ("风景.png", "图片"), "图片条目标题用显示名、摘要「图片」");
        let file_row = collect_row(&item("file1", crate::collect::CollectKind::File, "报告.pdf", Some("C:/x/报告.pdf"), "", true));
        assert_eq!(file_row.summary, "C:/x/报告.pdf", "文件摘要显示路径");
        let missing = collect_row(&item("img2", crate::collect::CollectKind::Image, "旧图.png", Some("C:/missing.png"), "", false));
        assert_eq!(missing.title, "旧图.png（不可用）");
        assert_eq!(missing.summary, "源路径无法访问");
        assert!(missing.image.is_none(), "失效条目不解码缩略图");
    }

    /// Markdown 摊平：行内强调/链接只留文字、图片转「[图片：说明]」、代码与列表保留换行（页面 collectExcerpt 口径）。
    #[test]
    fn collect_excerpt_flattens_markdown_like_the_page()
    {
        let source = "# 标题\n正文 **强调** [链接](https://example.com)\n\n```ts\nconst value = 1;\n```\n\n![说明](image.png)\n\n- 第一项\n- 第二项";
        let summary = collect_excerpt(source);
        assert!(summary.contains("正文 强调 链接"), "行内强调与链接摊平成文字：{summary}");
        assert!(summary.contains("const value = 1;"), "代码块内容保留：{summary}");
        assert!(summary.contains("[图片：说明]"), "图片转文字占位：{summary}");
        assert!(summary.contains("第一项\n第二项"), "列表项各占一行：{summary}");
        assert!(!summary.contains("**") && !summary.contains("链接](") && !summary.contains("]("), "不残留 Markdown 语法：{summary}");
    }

    /// 摘要压缩去掉空行与行首缩进，最多三行。
    #[test]
    fn collect_summary_keeps_three_non_empty_lines()
    {
        assert_eq!(compact_summary("  # 标题\n\n\n正文一\n  正文二  \n正文三\n正文四"), "# 标题\n正文一\n正文二");
        assert_eq!(compact_summary(""), "");
    }

    /// 人工温度只用于图元契约：最小内容高，窄/宽框都保留温度、状况、今天的范围且不越界。
    #[test]
    fn compact_weather_preserves_status_and_bounds()
    {
        for width in [164., 649.]
        {
            let weather = Weather { temperature: "23°".into(), condition: "仅供测试的长天气描述".into(), code: Some("100".to_string()), today_range: Some("今天 10° – 20°".into()), hours: Vec::new(), days: Vec::new(), hourly_error: None, daily_error: None };
            let content = Content { portals: Default::default(), clock: String::new().into(), collect: Vec::new(), collect_names: Vec::new(), collect_note: None, collect_image_width: 78., scrolls: Default::default(), weather_pages: Default::default(), hovers: Default::default(), presses: Default::default(), weather: HashMap::from([("id".to_string(), weather)]) };
            let r = Rect::new(0., 0., width, 96.);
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
            let _apt = super::super::host::ComApartment::enter().unwrap();
            let factory: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.unwrap();
            let format = unsafe { factory.CreateTextFormat(w!("Microsoft YaHei UI"), None, DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, 13., w!("zh-CN")) }.unwrap();
            let text: Vec<u16> = rows[1].1.encode_utf16().collect();
            let layout = unsafe { factory.CreateTextLayout(&text, &format, 4096., 100.) }.unwrap();
            let mut metrics = DWRITE_TEXT_METRICS::default();
            unsafe { layout.GetMetrics(&mut metrics) }.unwrap();
            assert_eq!(metrics.width > rows[1].0.width, width == 164., "box={width} text={} available={}", metrics.width, rows[1].0.width);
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
        let weather = Weather { temperature: "23°".into(), condition: "多云".into(), code: None, today_range: None, hours, days: Vec::new(), hourly_error: None, daily_error: None };
        let content = Content { portals: Default::default(), clock: String::new().into(), weather: HashMap::from([("id".to_string(), weather)]), collect: Vec::new(), collect_names: Vec::new(), collect_note: None, collect_image_width: 78., scrolls: Default::default(), weather_pages: Default::default(), hovers: Default::default(), presses: Default::default() };
        let r = Rect::new(0., 0., 404., 160.);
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
        let bar = Content { portals: Default::default(), clock: String::new().into(), weather: HashMap::new(), collect: rows, collect_names: Vec::new(), collect_note: None, collect_image_width: 78., scrolls: Default::default(), weather_pages: Default::default(), hovers: Default::default(), presses: Default::default() };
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
        let hours = (0..12).map(|index| WeatherHour { time: format!("{index:02}:00"), code: None, temperature: "20°".into() }).collect::<Vec<_>>();
        let weather = Weather { temperature: "23°".into(), condition: "多云".into(), code: None, today_range: None, hours, days: Vec::new(), hourly_error: None, daily_error: None };
        let content = Content { portals: Default::default(), clock: String::new().into(), weather: HashMap::from([("id".to_string(), weather)]), collect: Vec::new(), collect_names: Vec::new(), collect_note: None, collect_image_width: 78., scrolls: Default::default(), weather_pages: Default::default(), hovers: Default::default(), presses: Default::default() };
        let r = Rect::new(0., 0., 404., 160.); // 内容盒 384×120：小时档。
        let mut first = DrawList::new();
        content.draw(&mut first, "official.weather", "id", r, 28., Color::TRANSPARENT);
        let texts: Vec<&str> = first.commands().iter().filter_map(|command| match command {
            DrawCommand::Caption { text, .. } => Some(text.as_str()),
            _ => None,
        }).collect();
        assert!(texts.contains(&"00:00") && texts.contains(&"05:00"), "第一页是前 6 格：{texts:?}");
        assert!(!texts.contains(&"06:00"), "第二页的小时不在第一页：{texts:?}");
        assert!(texts.contains(&"‹") && texts.contains(&"›"), "多页时标题右侧有翻页按钮：{texts:?}");
        assert_eq!(content.step_weather_page("id", 384., 1), 1, "翻到第二页");
        let mut second = DrawList::new();
        content.draw(&mut second, "official.weather", "id", r, 28., Color::TRANSPARENT);
        let texts: Vec<&str> = second.commands().iter().filter_map(|command| match command {
            DrawCommand::Caption { text, .. } => Some(text.as_str()),
            _ => None,
        }).collect();
        assert!(texts.contains(&"06:00") && texts.contains(&"11:00"), "第二页是后 6 格：{texts:?}");
        assert!(texts.contains(&"‹") && texts.contains(&"›"), "第二页仍有翻页按钮：{texts:?}");
        assert_eq!(content.step_weather_page("id", 384., 1), 1, "已在最后一页不再越界");
        assert_eq!(content.step_weather_page("id", 384., -5), 0, "向前越界钳到第一页");
        // 按钮命中：最后一页只有「上一页」可用，第一页只有「下一页」可用。
        let area = Rect::new(10., 34., 384., 120.);
        let (prev, next) = weather_hourly_buttons(area);
        assert_eq!(content.step_weather_page("id", 384., 5), 1, "回到最后一页");
        assert_eq!(content.weather_hourly_button_at("id", area, (next.x + 1., next.y + 1.)), None, "最后一页的下一页禁用");
        assert_eq!(content.weather_hourly_button_at("id", area, (prev.x + 1., prev.y + 1.)), Some(-1), "最后一页的上一页可用");
        content.step_weather_page("id", 384., -1);
        assert_eq!(content.weather_hourly_button_at("id", area, (prev.x + 1., prev.y + 1.)), None, "第一页的上一页禁用");
        assert_eq!(content.weather_hourly_button_at("id", area, (next.x + 1., next.y + 1.)), Some(1), "第一页的下一页可用");
    }

    /// 逐模块错误：空列表用错误原因代替通用占位；没有错误时仍是通用占位。
    #[test]
    fn weather_module_errors_replace_generic_placeholders()
    {
        let weather = Weather { temperature: "--".into(), condition: "当前天气暂不可用".into(), code: None, today_range: None, hours: Vec::new(), days: Vec::new(), hourly_error: Some("小时接口限流".into()), daily_error: Some("日预报暂缺".into()) };
        let content = Content { portals: Default::default(), clock: String::new().into(), collect: Vec::new(), collect_names: Vec::new(), collect_note: None, collect_image_width: 78., scrolls: Default::default(), weather_pages: Default::default(), hovers: Default::default(), presses: Default::default(), weather: HashMap::from([("id".to_string(), weather)]) };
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
        let content = Content { portals: Default::default(), clock: String::new().into(), collect: Vec::new(), collect_names: Vec::new(), collect_note: None, collect_image_width: 78., scrolls: Default::default(), weather_pages: Default::default(), hovers: Default::default(), presses: Default::default(), weather: HashMap::from([("id".to_string(), plain)]) };
        let mut list = DrawList::new();
        content.draw(&mut list, "official.weather", "id", Rect::new(0., 0., 404., 172.), 28., Color::TRANSPARENT);
        assert!(list.commands().iter().any(|command| matches!(command, DrawCommand::Caption { text, .. } if text == "小时预报暂不可用")));
    }

    /// 空天气（无任何模块）的字段默认值，供上面的用例复用。
    fn weather_fields() -> Weather
    {
        Weather { temperature: "--".into(), condition: "当前天气暂不可用".into(), code: None, today_range: None, hours: Vec::new(), days: Vec::new(), hourly_error: None, daily_error: None }
    }

    /// 日预报把今天标成「今天」；完整预报带小时预报与 7 天预报两个模块标题。
    #[test]
    fn weather_daily_marks_today_and_full_has_module_titles()
    {
        let weather = Weather { temperature: "23°".into(), condition: "多云".into(), code: Some("100".into()), today_range: Some("今天 10° – 21°".into()), hours: vec![WeatherHour { time: "14:00".into(), code: Some("100".into()), temperature: "25°".into() }], days: vec![WeatherDay { weekday: "周三".into(), is_today: true, code: Some("100".into()), range: "10° – 21°".into() }, WeatherDay { weekday: "周四".into(), is_today: false, code: Some("101".into()), range: "9° – 19°".into() }], hourly_error: None, daily_error: None };
        let content = Content { portals: Default::default(), clock: String::new().into(), collect: Vec::new(), collect_names: Vec::new(), collect_note: None, collect_image_width: 78., scrolls: Default::default(), weather_pages: Default::default(), hovers: Default::default(), presses: Default::default(), weather: HashMap::from([("id".to_string(), weather)]) };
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
        assert_eq!(weather.today_range.as_deref(), Some("今天 10° – 21°"));
        assert_eq!(weather.hours.len(), 1);
        assert_eq!(weather.hours[0].time, "14:00");
        assert_eq!(weather.hours[0].temperature, "25°");
        assert_eq!(weather.hours[0].code.as_deref(), Some("100"), "小时天气代码被保留");
        assert_eq!(weather.days.len(), 1);
        assert_eq!(weather.days[0].range, "10° – 21°");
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
}

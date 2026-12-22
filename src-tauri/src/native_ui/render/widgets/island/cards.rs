//! 展开卡片的只读快照投影。尺寸与命中共享，展示时不读取文件、访问网络或挂载插件。
use super::*;
use crate::{
    backend::features::collect::{CollectItem, CollectKind},
    backend::features::notifications::IslandMessage,
    native_ui::render::{
        draw::ImageRef,
        typography::{Role, TextMeasure, TextStyle, Typography},
        ui_params::UiParams,
    },
};
use card_music::Music;
use crate::native_ui::render::content::{collect_summary, collect_title, weather_glyph};
use chrono::{Datelike, TimeZone, Timelike};
const PAD: f32 = 16.;
/// 卡头功能区高度：工具按钮、拖拽键的显示尺寸与命中尺寸都是这一条 `24 DIP` 轨高。
const HEAD: f32 = 24.;
const GAP: f32 = 6.;
const W: f32 = 368.;
/// 摘要列基准宽与小时列基准宽：沿用旧页面 `flex: 1 1 78px` / `flex: 4 1 106px`。
const SUMMARY_BASIS: f32 = 78.;
const HOURS_BASIS: f32 = 106.;
/// 摘要与小时列之间的横向间距（旧 `gap: 6px 8px` 的列间距）。
const COLUMN_GAP: f32 = 8.;
/// 摘要列分走剩余宽的比例（旧 flex-grow 1 : 4）。
const SUMMARY_SHARE: f32 = 0.2;
/// 小时格文字两侧内边距：基线字号下仍容纳既有的 7 列，放大后的时间与温度也各自留出间隔。
const HOUR_CELL_PAD: f32 = 2.;
/// 折叠天气详情的最小行盒（旧绝对字号时代沿用的行高下限）。
const DETAIL_MIN_LINE: f32 = 16.;
/// 日预报与来源署名的行高下限（旧绝对字号时代沿用的行盒）。
const FORECAST_MIN_LINE: f32 = 16.;
/// 摘要列宽：并排时按旧页面的 1 : 4 增长分配剩余宽，没有小时时独占整行。
fn summary_column(width: f32) -> f32
{
    SUMMARY_BASIS + (width - SUMMARY_BASIS - COLUMN_GAP - HOURS_BASIS).max(0.) * SUMMARY_SHARE
}

/// 浮岛文本角色最终字号：只由 Typography 与 UI 参数快照合成一次，布局、绘制、命中都读这一份。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct IslandFonts
{
    pub title: f32,
    pub plugin: f32,
    pub message: f32,
    pub weather_temp_folded: f32,
    pub weather_temp_expanded: f32,
    pub weather_cond_folded: f32,
    pub weather_cond_expanded: f32,
    pub weather_detail_folded: f32,
    pub weather_detail_expanded: f32,
    pub weather_hour_folded: f32,
    pub weather_hour_expanded: f32,
    pub weather_forecast: f32,
    pub weather_glyph_folded: f32,
    pub weather_glyph_expanded: f32,
    pub hover_title: f32,
    pub hover_artist: f32,
    pub hover_meta: f32,
    pub music_title: f32,
    pub music_source: f32,
    pub music_time: f32,
    pub lyric_current: f32,
    pub lyric_other: f32,
    pub capsule_count: f32,
    pub capsule_time: f32,
    pub collect_title: f32,
    pub collect_detail: f32,
    pub collect_subtitle: f32,
}
impl Default for IslandFonts
{
    fn default() -> Self { Self::resolve(&Typography::new(13.), &UiParams::baseline()) }
}
/// 天气共用覆盖键按两形态各自默认 Δ 解析，显式配置只选一层且同时作用于折叠/展开。
fn weather_size(typography: &Typography, params: &UiParams, suffix: &str, role: Role) -> f32
{
    let (min_delta, max_delta) = role.delta_bounds();
    let offset = params.font_offset_scoped_with_default("island.card.weather", suffix, role.default_delta(), min_delta, max_delta);
    typography.size_at_offset(role, offset)
}
impl IslandFonts
{
    /// 13px 基线角色表：测试夹具与不读设置的几何路径用同一份解析结果。
    pub(crate) fn baseline() -> Self { Self::resolve(&Typography::new(13.), &UiParams::baseline()) }

    /// 解析所有浮岛文本角色：正文标题/插件/消息与天气有显式 fontOffset，其余只跟标准字号差值。
    pub(crate) fn resolve(typography: &Typography, params: &UiParams) -> Self
    {
        Self {
            title: typography.size_for_key(params, "island.card.title.fontOffset", Role::IslandCardTitle),
            plugin: typography.size_for_key(params, "island.card.plugin.fontOffset", Role::IslandPlugin),
            message: typography.size_for_key(params, "island.card.message.fontOffset", Role::IslandMessage),
            weather_temp_folded: weather_size(typography, params, "tempFontOffset", Role::IslandWeatherTempFolded),
            weather_temp_expanded: weather_size(typography, params, "tempFontOffset", Role::IslandWeatherTempExpanded),
            weather_cond_folded: weather_size(typography, params, "condFontOffset", Role::IslandWeatherCondFolded),
            weather_cond_expanded: weather_size(typography, params, "condFontOffset", Role::IslandWeatherCondExpanded),
            weather_detail_folded: weather_size(typography, params, "detailFontOffset", Role::IslandWeatherDetailFolded),
            weather_detail_expanded: weather_size(typography, params, "detailFontOffset", Role::IslandWeatherDetailExpanded),
            weather_hour_folded: typography.size(Role::IslandWeatherHourFolded),
            weather_hour_expanded: typography.size(Role::IslandWeatherHourExpanded),
            weather_forecast: typography.size(Role::IslandWeatherForecast),
            weather_glyph_folded: weather_glyph_size(params, true),
            weather_glyph_expanded: weather_glyph_size(params, false),
            hover_title: typography.size(Role::IslandHoverTitle),
            hover_artist: typography.size(Role::IslandHoverArtist),
            hover_meta: typography.size(Role::IslandHoverMeta),
            music_title: typography.size(Role::IslandMusicTitle),
            music_source: typography.size(Role::IslandMusicSource),
            music_time: typography.size(Role::IslandMusicTime),
            lyric_current: typography.size(Role::IslandLyricCurrent),
            lyric_other: typography.size(Role::IslandLyricOther),
            capsule_count: typography.size(Role::IslandCapsuleCount),
            capsule_time: typography.size(Role::IslandCapsuleTime),
            collect_title: typography.size(Role::CollectRowTitle),
            collect_detail: typography.size(Role::CollectRowDetail),
            collect_subtitle: typography.size(Role::CollectSubtitle),
        }
    }
}

/// 天气图形尺寸不是文本差值，仍按绝对 DIP 12..=48：折叠缺省 24、展开缺省 28。
/// 同一键只有一个已记录的默认（展开 28，负责越界诊断）；折叠在未配置/越界时回退自己的 24，避免把两形态缺省误报成“同键多默认”。
fn weather_glyph_size(params: &UiParams, folded: bool) -> f32
{
    let expanded = params.len("island.card.weather.glyphSize", 28., 12., 48.);
    if !folded
    {
        return expanded;
    }
    params.merged_ui().get("island.card.weather.glyphSize").copied().filter(|value| (12. ..=48.).contains(value)).unwrap_or(24.)
}

/// 新布局量测入口的轻量抽象：正式路径绑定 Painter 的 `TextMeasure`，失败向上返回，不伪造尺寸。
pub(crate) trait Measure
{
    fn height(&mut self, text: &str, style: &TextStyle, width: f32) -> Result<f32>;
    fn width(&mut self, text: &str, style: &TextStyle) -> Result<f32>;
}
impl Measure for TextMeasure<'_>
{
    fn height(&mut self, text: &str, style: &TextStyle, width: f32) -> Result<f32> { TextMeasure::wrapped_height(self, text, style, width) }
    fn width(&mut self, text: &str, style: &TextStyle) -> Result<f32> { TextMeasure::width(self, text, style) }
}
/// 测试夹具专用：直接调用同一线程 DirectWrite 真实量测入口，仍不提供估算兜底。
#[cfg(test)]
pub(crate) struct DirectMeasure;
#[cfg(test)]
impl Measure for DirectMeasure
{
    fn height(&mut self, text: &str, style: &TextStyle, width: f32) -> Result<f32> { crate::native_ui::render::text_metrics::measure_style_height(text, style, width, crate::native_ui::render::text_metrics::current_generation()) }
    fn width(&mut self, text: &str, style: &TextStyle) -> Result<f32> { crate::native_ui::render::text_metrics::measure_style_width(text, style, crate::native_ui::render::text_metrics::current_generation()) }
}

#[derive(Clone, Debug)]
pub(crate) enum Body
{
    Music(Music),
    Weather
    {
        city: String,
        source: String,
        /// 实际预报来源：同一组数字在不同供应商含义不同，图形按它解释。
        source_kind: crate::backend::features::weather::Source,
        /// 当前温度与天况（旧 `island-weather__main`）。
        temperature: String,
        condition: String,
        /// 图形代码；未知时画短横，不伪装晴天。
        code: Option<String>,
        /// 城市 + 今天的温度区间（旧 `island-weather__detail`）。
        detail: String,
        hours: Vec<IslandWeatherHour>,
        hour_offset:f32, // 只影响此卡的小时行，单位 DIP。
        city_id:String, // 刷新时按来源和真实城市标识保留偏移，换绑不继承。
        days: Vec<IslandWeatherDay>,
    },
    Collect
    {
        items: Vec<(CollectItem, Option<ImageRef>)>,
        limit: usize,
    },
    Messages(Vec<MessageRow>),
    Plugin(String),
}
/// 天气卡的小时格：时间、图形代码与温度（旧 `island-weather__hour`）。
#[derive(Clone, Debug)]
pub(crate) struct IslandWeatherHour
{
    pub time: String,
    pub code: Option<String>,
    pub temperature: String,
}
/// 天气卡的日格：日期、天况与最高/最低（旧 `island-weather__day`，旧设计没有日图形列）。
#[derive(Clone, Debug)]
pub(crate) struct IslandWeatherDay
{
    pub date: String,
    pub condition: String,
    pub high: String,
    pub low: String,
}
#[derive(Clone, Debug)]
pub(crate) struct MessageRow
{
    pub(super) notice: IslandMessage,
    pub(crate) key: String,
    pub(crate) navigable: bool,
    pub(super) stamp: String,
    pub(super) height: f32,
    /// 副行按真实字族实测来源宽度，给分隔点和完整时间留位。
    source_width: f32,
    separator_width: f32,
    /// 与锚点共用同一条三档规则：应用 Logo → 类型图形 → 铃铛。
    pub(super) glyph: NoticeGlyph,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action
{
    Fold,
    OpenPlugin,
    Playback,
    Previous,
    Next,
    Seek,
    CollectRow(usize),
    Dismiss(u64),
    OpenNotice(u64),
    /// 按系统通知采集到的 AUMID 启动来源应用；不猜正文里的 URI。
    ActivateApp(u64),
    DismissPluginNotice(u64),
}
/// 消息输入为原生队列的只读投影，最多取最近五条；测量使用与绘制相同的消息正文/副行角色字号和 304 DIP 轨道。
impl MessageRow
{
    /// 合并两个不同所有者的投影时，保留时间顺序及最多五条的呈现预算。
    pub(crate) fn sort_recent(rows: &mut Vec<Self>) {
        rows.sort_by(|a, b| (b.notice.received_at_ms, b.notice.id).cmp(&(a.notice.received_at_ms, a.notice.id)).then_with(|| a.key.cmp(&b.key)));
        rows.truncate(5);
    }

    pub(super) fn dismiss_action(&self) -> Action {
        if self.navigable { Action::DismissPluginNotice(self.notice.id) } else { Action::Dismiss(self.notice.id) }
    }

    /// 悬停与展开用同一本地日历日，当天只显示时分，跨日保留月日。
    pub(crate) fn display_time(ms: u64, now: chrono::DateTime<chrono::Local>) -> String {
        i64::try_from(ms).ok().and_then(|ts| chrono::Local.timestamp_millis_opt(ts).single()).map(|t| {
            let time = format!("{:02}:{:02}", t.hour(), t.minute());
            if t.date_naive() == now.date_naive() { time } else { format!("{}/{} {time}", t.month(), t.day()) }
        }).unwrap_or_default()
    }

    /// 行盒 = 实测正文折行高（最少一行行高、最多四行）+ 来源/时间副行高 + 2 DIP 间距，绘制与命中共用。
    pub(super) fn meta_height(fonts: &IslandFonts) -> f32 { fonts.hover_meta + 3.0 }
    /// 用当前角色字号与量测入口重算正文行高、来源/分隔/时间宽度；错配的旧测量不会进入新卡。
    pub(super) fn measure(&mut self, fonts: &IslandFonts, measure: &mut dyn Measure) -> Result<()>
    {
        let body_style = TextStyle::wrapped(fonts.message, 400, 4);
        let meta = fonts.hover_meta;
        // 正文可用宽是 296（图标列 36 + 正文 296 + 右留白 36 = 368），量高必须用同一个数。
        // 短文本补到一行行盒（13 基线 18），长文本按实测四行上限自然增长。
        let body_height = measure.height(&self.notice.content, &body_style, 296.)?.max(fonts.message + 6.);
        self.height = body_height + Self::meta_height(fonts) + 2.;
        self.separator_width = if self.stamp.is_empty() || self.notice.source.is_empty() { 0. } else { measure.width("·", &TextStyle::caption(meta, 400))?.ceil() };
        let time_width = measure.width(&self.stamp, &TextStyle::tabular(meta, 400))?.ceil();
        let gaps = if self.separator_width > 0. { 8. } else { 0. };
        self.source_width = measure.width(&self.notice.source, &TextStyle::caption(meta, 400))?.ceil().min((296. - time_width - self.separator_width - gaps).max(0.));
        Ok(())
    }
    pub(crate) fn recent(mut rows: Vec<IslandMessage>, now: chrono::DateTime<chrono::Local>, measure: &mut dyn Measure, fonts: &IslandFonts) -> Result<Vec<Self>>
    {
        rows.sort_by_key(|r| std::cmp::Reverse((r.received_at_ms, r.id)));
        rows.into_iter()
            .map(|notice| {
                let stamp = Self::display_time(notice.received_at_ms, now);
                let glyph = notice_glyph(&notice.r#type, notice.icon_url.as_deref(), notice.loading);
                let mut row = Self { key: format!("native:{}", notice.id), navigable: false, notice, stamp, height: 0., source_width: 0., separator_width: 0., glyph };
                row.measure(fonts, measure)?;
                Ok(row)
            })
            .collect()
    }
}

/// 天气卡某一形态的实测几何：摘要列、小时条、日预报与来源都从这里读，绘制/命中/滚动共用。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct WeatherGeo
{
    side: bool,
    summary_w: f32,
    main_h: f32,
    detail_h: f32,
    overview_h: f32,
    hours_w: f32,
    cols: usize,
    cell: f32,
    limit: f32,
    hour_row: f32,
    hour_icon: f32,
    hours_h: f32,
    forecast_line: f32,
    day_step: f32,
    days_h: f32,
    source_h: f32,
}
#[derive(Clone, Debug, Default)]
pub(super) struct CardMetrics
{
    plugin_h: f32,
    weather: Option<[WeatherGeo; 2]>,
}
impl Body
{
    /// 天气卡投影：当前、有效未来小时、最多 7 天（含当天），与 `IslandWeather.tsx`
    /// 和 `islandWeather.css` 的区块一一对应；只读已取到的预报事实，缺失项不补值。
    pub fn weather(value: &serde_json::Value, now: chrono::DateTime<chrono::Utc>) -> Self
    {
        let text = |p| value.pointer(p).and_then(|s| s.as_str()).unwrap_or("").to_owned();
        let city = text("/city/name");
        let source = text("/source");
        let temp = |v: &serde_json::Value, p| v.pointer(p).and_then(|v| v.as_f64()).map(|v| format!("{v:.0}°"));
        let code = |v: &serde_json::Value, p| v.pointer(p).and_then(|v| v.as_str()).map(str::trim).filter(|code| !code.is_empty()).map(str::to_string);
        let temperature = temp(value, "/current/temperature/value").unwrap_or_else(|| "--".into());
        let condition = match text("/current/condition/text")
        {
            text if text.is_empty() => "暂无天气".to_string(),
            text => text,
        };
        let current_code = code(value, "/current/condition/code");
        let tz = text("/city/tz").parse::<chrono_tz::Tz>().ok();
        let mut hours = vec![];
        let mut days: Vec<IslandWeatherDay> = vec![];
        let mut today = (String::new(), String::new());
        if let Some(tz) = tz
        {
            let today_key = now.with_timezone(&tz).date_naive();
            for h in value.pointer("/hourly/hours").and_then(|v| v.as_array()).into_iter().flatten()
            {
                if let (Some(t), Some(v)) = (h["forecastTime"].as_str().and_then(crate::backend::features::weather::forecast_time), temp(h, "/temperature/value"))
                {
                    if t >= now
                    {
                        hours.push(IslandWeatherHour { time: t.with_timezone(&tz).format("%H:%M").to_string(), code: code(h, "/condition/code"), temperature: v });
                    }
                }
            }
            for d in value.pointer("/daily/days").and_then(|v| v.as_array()).into_iter().flatten()
            {
                if let (Some(t), Some(lo), Some(hi)) = (d["forecastStartTime"].as_str().and_then(crate::backend::features::weather::forecast_time), temp(d, "/temperatureMin/value"), temp(d, "/temperatureMax/value"))
                {
                    let t = t.with_timezone(&tz);
                    if t.date_naive() >= today_key
                    {
                        if t.date_naive() == today_key
                        {
                            today = (lo.clone(), hi.clone());
                        }
                        days.push(IslandWeatherDay { date: t.format("%m-%d").to_string(), condition: d.pointer("/daytime/condition/text").and_then(|v| v.as_str()).unwrap_or("").to_string(), high: hi, low: lo });
                        if days.len() == 7
                        {
                            break;
                        }
                    }
                }
            }
        }
        // 详情行：城市 + 今天的温度区间；没有当天日预报时只显示城市（旧投影同义）。
        let detail = if today.0.is_empty() { city.clone() } else { format!("{city} · 今天 {}–{}", today.0, today.1) };
        // 来源标识由设置投影给出；未知标识按和风（唯一有 1xx/3xx/4xx 分段的空间），不按数字猜来源。
        let source_kind = serde_json::from_value::<crate::backend::features::weather::Source>(serde_json::json!(source)).unwrap_or_default();
        Self::Weather { city, source, source_kind, temperature, condition, code: current_code, detail, hours, days, hour_offset:0., city_id:text("/city/id").into() }
    }
    /// 可实测的正文布局：插件单行行盒、天气两形态概览与日预报几何；结果与绘制/命中同源。
    fn measure(body: &mut Self, fonts: &IslandFonts, measure: &mut dyn Measure) -> Result<CardMetrics>
    {
        let mut metrics = CardMetrics::default();
        match body
        {
            Self::Plugin(text) =>
            {
                let measured = if text.is_empty() { 0. } else { measure.height(text, &TextStyle::caption(fonts.plugin, 400), W)?.ceil() };
                metrics.plugin_h = measured.max(20.);
            }
            Self::Weather { city, source, condition, detail, hours, days, .. } =>
            {
                let mut geo = |folded: bool| -> Result<WeatherGeo> {
                    let (temp, cond, detail_size, glyph, hour_size, hour_icon) = if folded
                    {
                        (fonts.weather_temp_folded, fonts.weather_cond_folded, fonts.weather_detail_folded, fonts.weather_glyph_folded, fonts.weather_hour_folded, 18.)
                    }
                    else
                    {
                        (fonts.weather_temp_expanded, fonts.weather_cond_expanded, fonts.weather_detail_expanded, fonts.weather_glyph_expanded, fonts.weather_hour_expanded, 16.)
                    };
                    let side = W >= SUMMARY_BASIS + COLUMN_GAP + HOURS_BASIS;
                    let summary_w = if side && !hours.is_empty() { summary_column(W) } else { W };
                    let hours_w = if side { (W - summary_w - COLUMN_GAP).max(0.) } else { W };
                    let text_w = (summary_w - glyph - 6.).max(0.);
                    let condition_h = measure.height(condition, &TextStyle::wrapped(cond, 400, 0), text_w)?.ceil().max(cond + 4.);
                    let detail_line = if folded { city.as_str() } else { detail.as_str() };
                    let detail_h = measure.height(detail_line, &TextStyle::wrapped(detail_size, 400, 0), summary_w)?.ceil().max(DETAIL_MIN_LINE);
                    let main_h = (temp + 2. + condition_h).max(glyph);
                    let summary_h = main_h + 2. + detail_h;
                    // 最小列宽由当前字号下时间与温度的实测宽度决定：放不下的完整小时留在横向滚动里，不缩小字号，也不让绘制端把时间省略成前缀。
                    let hour_style = TextStyle::caption(hour_size, 400);
                    let mut hour_text_w: f32 = hour_icon;
                    for hour in hours.iter()
                    {
                        hour_text_w = hour_text_w.max(measure.width(&hour.time, &hour_style)?).max(measure.width(&hour.temperature, &hour_style)?);
                    }
                    let min_cell = hour_text_w + 2. * HOUR_CELL_PAD;
                    let cols = ((hours_w / min_cell).floor() as usize).max(1).min(hours.len().max(1));
                    let cell = if cols > 0 { hours_w / cols as f32 } else { 0. };
                    let limit = cell * hours.len().saturating_sub(cols) as f32;
                    let hour_sample = hours.first();
                    let hour_text_h = match hour_sample
                    {
                        Some(h) =>
                        {
                            let style = TextStyle::caption(hour_size, 400);
                            let time_h = measure.height(&h.time, &style, W)?.ceil();
                            let temp_h = measure.height(&h.temperature, &style, W)?.ceil();
                            time_h.max(temp_h)
                        }
                        None => 0.,
                    };
                    let hour_row = hour_text_h.max(hour_icon);
                    let hour_content = if folded { hour_row * 3. + 12. } else { hour_row * 3. };
                    let hours_h = if hours.is_empty() { 0. } else { hour_content + if hours.len() > cols { 10. } else { 0. } };
                    let overview_h = if side { summary_h.max(hours_h) } else { summary_h + if hours.is_empty() { 0. } else { 8. + hours_h } };
                    let forecast_line = measure.height("10-01", &TextStyle::caption(fonts.weather_forecast, 400), W)?.ceil().max(FORECAST_MIN_LINE);
                    let day_step = forecast_line + 4.;
                    let days_h = if folded { 0. } else { 4. + days.len() as f32 * day_step };
                    let source_h = if folded { 0. } else { 4. + forecast_line };
                    let _ = source;
                    Ok(WeatherGeo { side, summary_w, main_h, detail_h, overview_h, hours_w, cols, cell, limit, hour_row, hour_icon, hours_h, forecast_line, day_step, days_h, source_h })
                };
                metrics.weather = Some([geo(false)?, geo(true)?]);
            }
            Self::Messages(rows) =>
            {
                for row in rows.iter_mut()
                {
                    row.measure(fonts, measure)?;
                }
            }
            _ =>
            {}
        }
        Ok(metrics)
    }
}

/// 四列 3:2 缩略图，文本、媒体与其他文件独占整行。源图片只接受调用方已缓存像素；
/// 文本行盒按收集标题/详情角色差值增长，列数与缩略图槽宽保持固定。
pub(super) fn collect_rects(items: &[(CollectItem, Option<ImageRef>)], limit: usize, fonts: &IslandFonts) -> Vec<Rect>
{
    let mut y = 0.;
    let mut col = 0;
    let w = (W - 12.) / 4.;
    let h = w * 2. / 3.;
    let row_h = collect_row_heights(fonts).0;
    items
        .iter()
        .take(limit.min(50))
        .map(|(item, _)| {
            if matches!(item.kind, CollectKind::Image)
            {
                let r = Rect::new(col as f32 * (w + 4.), y, w, h);
                col += 1;
                if col == 4
                {
                    col = 0;
                    y += h + 4.;
                }
                r
            }
            else
            {
                if col > 0
                {
                    y += h + 4.;
                    col = 0;
                }
                let r = Rect::new(0., y, W, row_h);
                y += row_h + 4.;
                r
            }
        })
        .collect()
}
/// 收集卡文本行盒：标题行 18、详情行 18（13 基线），随角色最终字号同幅增长。
fn collect_row_heights(fonts: &IslandFonts) -> (f32, f32, f32)
{
    let title = fonts.collect_title + 6.;
    let detail = fonts.collect_detail + 7.;
    (title + detail, title, detail)
}
pub(super) fn collect_body_height(items: &[(CollectItem, Option<ImageRef>)], limit: usize, fonts: &IslandFonts) -> f32
{
    collect_rects(items, limit, fonts).last().map_or(fonts.collect_subtitle + 8., |r| r.bottom())
}

/// 一张展开卡片的绘制：标题轨、拖拽句柄与内容体；只读布局，不改命中几何。
impl IslandCard
{
    /// 用当前 Typography 角色字号与新量测入口准备卡片，两种折叠形态的实测几何一次算好。
    pub(crate) fn prepared(id: &str, title: &str, body: Body, folded: bool, fonts: &IslandFonts, measure: &mut dyn Measure) -> Result<Self>
    {
        let mut body = body;
        let metrics = Body::measure(&mut body, fonts, measure)?;
        let mut card = Self { id: id.into(), title: title.into(), body, folded, open_uri: None, height: 0., fonts: *fonts, metrics };
        card.recompute_height();
        Ok(card)
    }
    /// 正文被就地替换（测试夹具或卡片更新）后用同一份量测入口重排；失败不覆盖旧几何。
    pub(super) fn reflow(&mut self, measure: &mut dyn Measure) -> Result<()>
    {
        let metrics = Body::measure(&mut self.body, &self.fonts, measure)?;
        self.metrics = metrics;
        self.recompute_height();
        Ok(())
    }
    pub(super) fn recompute_height(&mut self)
    {
        self.height = 2. * PAD + HEAD + GAP + self.body_height(self.folded).max(0.);
    }
    fn body_height(&self, folded: bool) -> f32
    {
        match &self.body
        {
            Body::Music(m) => m.height(folded, &self.fonts),
            Body::Messages(rows) => rows.iter().take(if folded { 1 } else { 5 }).map(|r| r.height + 9.).sum::<f32>() - 9.,
            Body::Plugin(_) => if folded { 0. } else { self.metrics.plugin_h },
            Body::Weather { .. } =>
            {
                let geo = self.weather_geo(folded);
                geo.overview_h + geo.days_h + geo.source_h
            }
            Body::Collect { items, limit } => collect_body_height(items, if folded { *limit } else { 50 }, &self.fonts),
        }
    }
    fn weather_geo(&self, folded: bool) -> WeatherGeo
    {
        self.metrics.weather.map(|pair| pair[usize::from(folded)]).unwrap_or_default()
    }
    pub(super) fn body_box(&self, r: Rect) -> Rect { Rect::new(r.x + PAD, r.y + PAD + HEAD + GAP, W, (r.height - 2. * PAD - HEAD - GAP).max(0.)) }
    /// 摘要与小时条分列，右侧小时网格只占一行，视觉、指针和可滚距离都使用这个盒。
    fn hour_strip(&self,card:Rect)->Option<(Rect,f32,f32,f32)> {
        let Body::Weather {hours,hour_offset,..}=&self.body else{return None};if hours.is_empty(){return None;}
        let b=self.body_box(card);
        let geo=self.weather_geo(self.folded);
        let (side,summary_w,hours_w,cols,cell,limit,overview_h,hours_h)=(geo.side,geo.summary_w,geo.hours_w,geo.cols,geo.cell,geo.limit,geo.overview_h,geo.hours_h);
        let _=(summary_w,cols);
        // 折叠并排时小时条取整块概览高，和左侧摘要上下沿对齐；展开态仍只占一行。
        let height=if side&&self.folded{overview_h}else{hours_h};
        // 不并排时摘要在上、小时条在下：位置由同一份概览高度反推，绘制与高度仍同源。
        let y=if side{b.y}else{b.y+overview_h-height-8.};
        Some((Rect::new(if side{b.x+summary_w+COLUMN_GAP}else{b.x},y,hours_w,height),cell,limit,hour_offset.clamp(0.,limit)))
    }
    #[cfg(test)]
    pub(super) fn weather_hour_area(&self,card:Rect)->Option<Rect>{Some(self.hour_strip(card)?.0)}
    pub(super) fn weather_hour_bar(&self,card:Rect)->Option<(Rect,Rect)> {
        let (area,_,limit,offset)=self.hour_strip(card)?; if limit<=0.{return None;}
        let track=Rect::new(area.x,area.bottom()-24.,area.width,24.);let w=(track.width*track.width/(track.width+limit)).clamp(24.,track.width);
        Some((track,Rect::new(track.x+(track.width-w)*offset/limit,track.y,w,track.height)))
    }
    pub(super) fn set_weather_hour_fraction(&mut self,card:Rect,fraction:f32)->bool {
        let Some((_,_,limit,old))=self.hour_strip(card) else{return false};let next=fraction.clamp(0.,1.)*limit;
        if next==old{return false;} if let Body::Weather{hour_offset,..}=&mut self.body{*hour_offset=next;} true
    }
    pub(super) fn scroll_weather_hour(&mut self,card:Rect,delta:f32)->bool {
        let Some((_,_,limit,old))=self.hour_strip(card) else{return false};limit>0. && self.set_weather_hour_fraction(card,(old+delta)/limit)
    }
    pub(super) fn keep_weather_scroll(&mut self,old:&Self) {
        if let (Body::Weather{source_kind,city_id,hour_offset,..},Body::Weather{source_kind:prior,city_id:id,hour_offset:offset,..})=(&mut self.body,&old.body)
            && !id.is_empty() && source_kind==prior && city_id==id {*hour_offset=*offset;}
    }
    pub(super) fn music_header(&self) -> f32
    {
        if let Body::Music(m) = &self.body { m.header_height(&self.fonts) } else { 0. }
    }
    pub(super) fn music_buttons(&self, body: Rect) -> [Rect; 3] { Music::buttons(body, self.music_header()) }
    pub(super) fn music_seek_box(&self, body: Rect) -> Rect { Music::seek_box(body, self.music_header()) }
    fn toolbar(&self) -> bool { self.id.starts_with("official.") && self.id != "official.empty" || self.id.starts_with("plugin.") || matches!(self.body, Body::Music(_) | Body::Messages(_) | Body::Weather { .. } | Body::Collect { .. }) }
    pub(super) fn open_box(r: Rect) -> Rect { Rect::new(r.right() - PAD - 2. * HEAD - 4., r.y + PAD, HEAD, HEAD) }
    pub(super) fn fold_box(r: Rect) -> Rect { Rect::new(r.right() - PAD - HEAD, r.y + PAD, HEAD, HEAD) }
    /// 卡头拖拽句柄：显示与命中同为 `56 × HEAD`，在工具轨里零边距、竖直居中（`浮岛.md` §100）。
    pub(super) fn handle_box(r: Rect) -> Rect { Rect::new(r.x + (r.width - 56.) / 2., r.y + PAD, 56., HEAD) }
    pub(super) fn hit(&self, r: Rect, x: f32, y: f32) -> Option<Action>
    {
        if self.toolbar() && Self::fold_box(r).contains(x, y)
        {
            return Some(Action::Fold);
        }
        if self.open_uri.is_some() && Self::open_box(r).contains(x, y) { return Some(Action::OpenPlugin); }
        let b = self.body_box(r);
        match &self.body
        {
            Body::Music(m) if m.view.button_enabled(1) && self.music_buttons(b)[1].contains(x, y) => Some(Action::Playback),
            Body::Messages(rows) =>
            {
                let mut y0 = b.y;
                rows.iter().take(if self.folded { 1 } else { 5 }).find_map(|row| {
                    let close = Rect::new(b.right() - 28., y0, 28., 28.);
                    let body = Rect::new(b.x, y0, (close.x - b.x).max(0.), row.height);
                    y0 += row.height + 9.;
                    if close.contains(x, y)
                    {
                        Some(row.dismiss_action())
                    }
                    else if !body.contains(x, y)
                    {
                        None
                    }
                    else if row.notice.app_user_model_id.is_some()
                    {
                        // 系统通知的来源身份来自采集；没有 AUMID 时正文保持只读。
                        Some(Action::ActivateApp(row.notice.id))
                    }
                    else
                    {
                        row.navigable.then_some(Action::OpenNotice(row.notice.id))
                    }
                })
            }
            _ => None,
        }
    }
    /// 仅更新诊断快照副本；返回 false 表示末条消息关闭后移除空卡，不触碰正式队列。
    pub(super) fn apply(&mut self, action: Action) -> bool
    {
        match (&mut self.body, action)
        {
            (_, Action::Fold) => self.folded = !self.folded,
            (Body::Music(m), Action::Playback) if m.view.button_enabled(1) => m.view.playback = if m.view.playback == "playing" { "paused" } else { "playing" }.into(),
            (Body::Messages(rows), Action::Dismiss(id)) =>
            {
                rows.retain(|r| r.navigable || r.notice.id != id);
                if rows.is_empty()
                {
                    return false;
                }
            }
            _ =>
            {}
        }
        self.recompute_height();
        true
    }
    pub(super) fn set_folded(&mut self, folded: bool)
    {
        if self.folded != folded
        {
            self.folded = folded;
            self.recompute_height();
        }
    }
    pub(super) fn paint(&self, list: &mut DrawList, r: Rect, text: Color, border: Color, dpi: DpiScale, draft: Option<u64>)
    {
        let fonts = &self.fonts;
        let b = self.body_box(r);
        let label = |l: &mut DrawList, r: Rect, s: &str, size, color| capsule::caption(l, r, s.into(), size, color, TextAlign::Start);
        let muted = text.with_alpha(0.78);
        let title_size = fonts.title;
        let plugin_size = fonts.plugin;
        let message_size = fonts.message;
        label(list, Rect::new(r.x + PAD, r.y + PAD, 140., HEAD), &self.title, title_size, text);
        // 拖拽句柄：显示盒与命中盒同为 56 × HEAD，但常态不铺底板，只画居中的 20 × 3 抓取条；
        // 按下/聚焦的反馈由工具轨外沿内的焦点描边给出（不在句柄上加大于按钮的底板）。
        let grip = Self::handle_box(r);
        list.push(DrawCommand::FillRoundRect { rect: Rect::new(grip.x + (grip.width - 20.) / 2., grip.y + (grip.height - 3.) / 2., 20., 3.), radius: 2., color: text.with_alpha(0.35) });
        if self.id == "plugin.dsh-status"
        {
            capsule::caption(list, Self::open_box(r), "↗".into(), 16., if self.open_uri.is_some() { text } else { muted }, TextAlign::Center);
        }
        if self.toolbar()
        {
            let f = Self::fold_box(r);
            list.push(DrawCommand::Image { rect: Rect::new(f.x + 4., f.y + 4., 16., 16.), image: crate::native_ui::render::music_tile::collapse_icon(self.folded, text, dpi.scale()) });
        }
        match &self.body
        {
            Body::Music(m) => m.draw(list, b, self.folded, text, border, dpi, draft, fonts),
            Body::Plugin(s) => { if !self.folded { label(list, b, s, plugin_size, text); } },
            Body::Weather { city, source, source_kind, temperature, condition, code, detail, hours, days, .. } =>
            {
                let folded = self.folded;
                let geo = self.weather_geo(folded);
                let (glyph, temp_size, cond_size, detail_size, hour_font) = if folded
                {
                    (fonts.weather_glyph_folded, fonts.weather_temp_folded, fonts.weather_cond_folded, fonts.weather_detail_folded, fonts.weather_hour_folded)
                }
                else
                {
                    (fonts.weather_glyph_expanded, fonts.weather_temp_expanded, fonts.weather_cond_expanded, fonts.weather_detail_expanded, fonts.weather_hour_expanded)
                };
                let WeatherGeo { summary_w, main_h, detail_h, overview_h, hour_row, hour_icon, .. } = geo;
                // 摘要：图形跨度两行，温度与天况在右（旧 `.island-weather__main` 网格）。
                weather_glyph(list, Rect::new(b.x, b.y + (main_h - glyph) / 2., glyph, glyph), *source_kind, code.as_deref(), text);
                let text_x = b.x + glyph + 6.;
                let text_w = (summary_w - glyph - 6.).max(0.);
                label(list, Rect::new(text_x, b.y, text_w, temp_size), temperature, temp_size, text);
                // 天况在摘要列宽内换行：长天况不截断，也不压到右侧小时列。
                list.push(DrawCommand::Text { rect: Rect::new(text_x, b.y + temp_size + 2., text_w, (main_h - temp_size - 2.).max(0.)), text: condition.clone(), size: cond_size, weight: 400, color: muted, align: TextAlign::Start, max_lines: 0 });
                // 折叠时详情行显示城市名，展开时显示「城市 · 今天 低–高」（旧 JSX 同一分支）；过长换行。
                let detail_line = if folded { city.as_str() } else { detail.as_str() };
                // 折叠态详情贴摘要底部，与右侧小时条下沿对齐；展开态仍紧跟主行。
                let detail_y = if folded { b.y + overview_h - detail_h } else { b.y + main_h + 2. };
                list.push(DrawCommand::Text { rect: Rect::new(b.x, detail_y, summary_w, detail_h), text: detail_line.into(), size: detail_size, weight: 400, color: muted, align: TextAlign::Start, max_lines: 0 });
                if let Some((strip,cell,_,offset))=self.hour_strip(r) {
                    // 折叠态时间/图标/温度在整条小时内纵向三等分（最后一行贴底）；行盒按文字实测并保留图标固定尺寸。
                    let bar = self.weather_hour_bar(r);
                    let content_h = strip.height - if bar.is_some() { 10. } else { 0. };
                    let step = if folded { ((content_h - hour_row) / 2.).max(hour_row) } else { hour_row };
                    list.push(DrawCommand::PushClip{rect:strip});
                    for (i,hour) in hours.iter().enumerate().skip((offset/cell).floor() as usize) {
                        let x=strip.x+i as f32*cell-offset;if x>=strip.right(){break;}
                        // 时间、图标与温度共用格子中线（旧页面 `justify-items: center`）。
                        capsule::caption(list,Rect::new(x,strip.y,cell,hour_row),hour.time.clone(),hour_font,text.with_alpha(0.82),TextAlign::Center);
                        weather_glyph(list,Rect::new(x+(cell-hour_icon)/2.,strip.y+step,hour_icon,hour_icon),*source_kind,hour.code.as_deref(),text);
                        capsule::caption(list,Rect::new(x,strip.y+2.*step,cell,hour_row),hour.temperature.clone(),hour_font,text,TextAlign::Center);
                    }
                    if let Some((track,thumb))=bar {
                        for (rect,alpha) in [(track,0.12),(thumb,0.50)] {list.push(DrawCommand::FillRoundRect{rect:Rect::new(rect.x,rect.bottom()-6.,rect.width,4.),radius:2.,color:text.with_alpha(alpha)});}
                    }
                    list.push(DrawCommand::PopClip);
                }
                // 展开：日预报（日期 / 天况单行省略 / 最高·最低）与来源署名；行高与步进按预报角色实测。
                if !folded
                {
                    let forecast = fonts.weather_forecast;
                    let mut y = b.y + overview_h + 4.;
                    for day in days
                    {
                        label(list, Rect::new(b.x, y, 56., geo.forecast_line), &day.date, forecast, text.with_alpha(0.82));
                        label(list, Rect::new(b.x + 60., y, (b.width - 60. - 96.).max(0.), geo.forecast_line), &day.condition, forecast, text);
                        label(list, Rect::new(b.right() - 96., y, 96., geo.forecast_line), &format!("{} / {}", day.high, day.low), forecast, text);
                        y += geo.day_step;
                    }
                    label(list, Rect::new(b.x, y + 4., b.width, geo.forecast_line), source, forecast, muted);
                }
            }
            Body::Collect { items, limit } =>
            {
                if items.is_empty()
                {
                    label(list, b, "暂无收集项", fonts.collect_subtitle, muted);
                }
                let (_, title_h, detail_h) = collect_row_heights(fonts);
                for ((item, img), cell) in items.iter().zip(collect_rects(items, if self.folded { *limit } else { 50 }, fonts))
                {
                    let rect = Rect::new(b.x + cell.x, b.y + cell.y, cell.width, cell.height);
                    // 行裁剪随本帧提交；拖出预览读取条目身份对应的当前内容，不从这一帧裁像素。
                    list.push(DrawCommand::PushClip{rect});
                    if !item.available
                    {
                        list.push(DrawCommand::PushOpacity { opacity: 0.48 });
                    }
                    if matches!(item.kind, CollectKind::Image)
                    {
                        if !item.available
                        {
                            label(list, rect, "文件不可用", fonts.collect_detail, muted);
                        }
                        else if let Some(img) = img.as_ref().filter(|i| i.width() > 0 && i.height() > 0)
                        {
                            // 与桌面行共用「完整等比缩略图」语义：格内 fit 居中、不裁切，不改已确认的网格。
                            let target = crate::native_ui::render::draw::fit_center((img.width(), img.height()), rect);
                            if target.width > 0. && target.height > 0.
                            {
                                list.push(DrawCommand::PushClip { rect });
                                list.push(DrawCommand::Image { rect: target, image: img.clone() });
                                list.push(DrawCommand::PopClip);
                            }
                        }
                        else
                        {
                            label(list, rect, "暂无缩略图", fonts.collect_detail, muted);
                        }
                    }
                    else
                    {
                        let (title, summary) = (collect_title(item), collect_summary(item));
                        label(list, Rect::new(rect.x, rect.y, rect.width, title_h), &title, fonts.collect_title, text);
                        label(
                            list,
                            Rect::new(rect.x, rect.y + title_h, rect.width, detail_h),
                            &summary,
                            fonts.collect_detail,
                            muted,
                        );
                    }
                    if !item.available
                    {
                        list.push(DrawCommand::PopOpacity);
                    }
                    list.push(DrawCommand::PopClip);
                }
            }
            Body::Messages(rows) =>
            {
                let meta_size = fonts.hover_meta;
                let meta_height = MessageRow::meta_height(fonts);
                let mut y = b.y;
                for (i, row) in rows.iter().take(if self.folded { 1 } else { 5 }).enumerate()
                {
                    if i > 0
                    {
                        list.push(DrawCommand::FillRoundRect { rect: Rect::new(b.x, y - 5., b.width, 1.), radius: 0., color: border });
                    }
                    let n = &row.notice;
                    // 图标盒 30 DIP 放 26 DIP 墨迹：16 DIP 下应用 Logo 缩成色块，24 DIP 仍偏小。
                    // 与 hover 行同一套圆形遮罩，深浅主题下都保持可辨认。
                    let icon = Rect::new(b.x, y - 4., 30., 30.);
                    let glyph_box = Rect::new(icon.x + 2., icon.y + 2., 26., 26.);
                    // 与锚点同一条三档规则；加载中沿用 60% 不透明度。
                    match &row.glyph
                    {
                        NoticeGlyph::Logo(image) =>
                        {
                            let masked = notice_glyph::circular_logo(image, notice_glyph::pixels_at(dpi.scale()));
                            let rect = crate::native_ui::render::draw::fit_center((masked.width(), masked.height()), glyph_box);
                            if rect.width > 0.0
                            {
                                if n.loading
                                {
                                    list.push(DrawCommand::PushOpacity { opacity: 0.6 });
                                }
                                list.push(DrawCommand::Image { rect, image: masked.clone() });
                                if n.loading
                                {
                                    list.push(DrawCommand::PopOpacity);
                                }
                            }
                        }
                        NoticeGlyph::Type(svg) => {
                            let ink = text.with_alpha(if n.loading { 0.6 } else { 1. });
                            let image = if *svg == notice_glyph::LOADING { capsule::icon_rotated(svg, ink, dpi.scale(), notice_glyph::loading_degrees()) } else { capsule::icon(svg, ink, dpi.scale()) };
                            list.push(DrawCommand::Image { rect: glyph_box, image });
                        }
                        NoticeGlyph::Bell => list.push(DrawCommand::Image { rect: glyph_box, image: capsule::icon(notice_glyph::BELL, text.with_alpha(if n.loading { 0.6 } else { 1. }), dpi.scale()) }),
                    }
                    let body_height = (row.height - meta_height - 2.).max(0.);
                    list.push(DrawCommand::Image { rect: Rect::new(b.right() - 22., y + 6., 16., 16.), image: capsule::icon(include_str!("../../../../../../resources/editor-x.svg"), text, 0.8 * dpi.scale()) });
                    list.push(DrawCommand::Text { rect: Rect::new(b.x + 36., y, 296., body_height), text: n.content.clone(), size: message_size, weight: 400, color: text, align: TextAlign::Start, max_lines: 4 });
                    let meta_y = y + row.height - meta_height;
                    let source = Rect::new(b.x + 36., meta_y, row.source_width, meta_height);
                    label(list, source, &n.source, meta_size, muted);
                    let mut time_x = source.right();
                    if row.separator_width > 0. {
                        let dot = Rect::new(time_x + 4., meta_y, row.separator_width, meta_height);
                        label(list, dot, "·", meta_size, muted);
                        time_x = dot.right() + 4.;
                    }
                    list.push(DrawCommand::TabularCaption { rect: Rect::new(time_x,meta_y,(b.right()-36.-time_x).max(0.),meta_height), text:row.stamp.clone(),size:meta_size,weight:400,color:muted,align:TextAlign::Start });
                    y += row.height + 9.;
                }
            }
        }
    }
}

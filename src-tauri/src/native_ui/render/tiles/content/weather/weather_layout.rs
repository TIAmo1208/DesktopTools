//! 天气模块的 DIP 布局：同一个小时模块盒同时决定分页、绘制和命中。
use super::*;
use crate::native_ui::render::{
    geometry_dump::keys,
    text_metrics::{caption_width, wrapped_height},
    ui_params::UiParams,
};

/// 当前天气图形边长（DIP）：与布局、文字起点同源。
const WEATHER_ICON: f32 = 28.;
/// 紧凑预报紧接摘要，每行由实际字高决定；间距只分隔相邻内容。
const COMPACT_SECTION_GAP: f32 = 1.;
const COMPACT_DAY_GAP: f32 = 1.;

/// 天气的元素尺寸只解析一次；同一输入同时用于选档、测量与绘制。
fn px(params: &UiParams, key: &str, base: f32, min: f32, max: f32) -> f32 { params.len(&format!("official.weather.{key}"), base, min, max) }

/// 各档只保留实际可见的模块；底栏不参与预报行高分配。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Layout
{
    mode: WeatherMode,
    current: Rect,
    pub(super) hourly: Option<Rect>,
    pub(super) daily: Option<Rect>,
    footer: Rect,
    pub(super) font: f32,
    sizes: Sizes,
    hour_cell: f32,
    day_description_h: f32,
    temperature_h: f32,
    temperature_w: f32,
    /// 摘要档的紧凑模块：没有标题与翻页按钮，命中也不提供小时翻页。
    pub(super) compact: bool,
}
/// 用实际绘制尺寸分配每一行与列，默认值仍按界面正文字号缩放。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Sizes
{
    temp: f32,
    condition: f32,
    detail: f32,
    hour_time: f32,
    hour_temp: f32,
    day_label: f32,
    day_icon: f32,
    day_range: f32,
    day_range_compact: f32,
}
impl Sizes
{
    fn read(font: f32, params: &UiParams) -> Self { Self { temp: px(params, "summary.temp.fontSize", 40. * font / 13., 6., 64.), condition: px(params, "summary.cond.fontSize", 10. * font / 13., 6., 32.), detail: px(params, "summary.detail.fontSize", 11. * font / 13., 6., 32.), hour_time: px(params, "hourly.time.fontSize", (font - 2.).max(11.), 6., 32.), hour_temp: px(params, "hourly.temp.fontSize", 10. * font / 13., 6., 32.), day_label: px(params, "daily.date.fontSize", font, 6., 32.), day_icon: px(params, "daily.iconSize", 16., 8., 48.), day_range: px(params, "daily.tempFontSize", (font - 1.).max(8.), 6., 32.), day_range_compact: px(params, "daily.tempFontSize", (font - 2.).max(11.), 6., 32.) } }
}
fn line(size: f32, cjk: bool) -> f32 { (size * if cjk { 1.44 } else { 1.32 }).round() }
fn width(text: &str, size: f32) -> f32 { caption_width(text, size, 400) }
fn caption(rect: Rect, text: &str, size: f32, color: Color, align: TextAlign) -> DrawCommand { DrawCommand::Caption { rect, text: text.into(), size, weight: 400, color, align } }
fn rule(list: &mut DrawList, r: Rect, color: Color) { list.push(DrawCommand::FillRoundRect { rect: Rect::new(r.x, r.y, r.width, 1.), radius: 0., color }); }
impl Layout
{
    /// 未绘制的诊断或实例以基线尺寸计算；此入口不改菜单观察到的档位。
    pub(super) fn new(r: Rect, w: &Weather) -> Self { Self::with_params(r, w, &UiParams::baseline()) }

    /// 先过既定宽高门槛，再检查当前字号测得的模块是否能排下，绝不使用上一档选档。
    pub(super) fn with_params(r: Rect, w: &Weather, params: &UiParams) -> Self
    {
        let sizes = Sizes::read(w.font, params);
        if let Some(fixed) = w.fixed
        {
            return Self::for_mode(r, w, sizes, fixed);
        }
        for mode in [WeatherMode::Full, WeatherMode::Daily, WeatherMode::Hourly]
        {
            if !mode.fits(r.width * 13. / w.font, r.height * 13. / w.font)
            {
                continue;
            }
            let layout = Self::for_mode(r, w, sizes, mode);
            let bottom = if mode == WeatherMode::Hourly { r.bottom() } else { layout.footer.y };
            let fits_width = layout.hourly.is_none_or(|hour| hour.width + 0.001 >= layout.hour_cell);
            let fits_height = layout.current.bottom() <= bottom && layout.hourly.is_none_or(|hour| hour.bottom() <= bottom) && layout.daily.is_none_or(|day| day.bottom() <= bottom);
            if fits_width && fits_height
            {
                return layout;
            }
        }
        Self::for_mode(r, w, sizes, WeatherMode::Summary)
    }

    fn for_mode(r: Rect, w: &Weather, sizes: Sizes, mode: WeatherMode) -> Self
    {
        let font = w.font;
        // 温度不能省略；给真实文字整行的自然高，以及向上取整后的自然宽和一 DIP 取整余量。
        let temperature_w = width(&w.temperature, sizes.temp).ceil() + 1.;
        let temperature_h = wrapped_height(&w.temperature, sizes.temp, 400, 10_000.).ceil().max(sizes.temp);
        let main = temperature_h.max(WEATHER_ICON).max(line(sizes.condition, true));
        let detail_y = main.max(sizes.temp + 8.);
        let current_h = detail_y + line(sizes.detail, true);
        let hour_text_h = line(sizes.hour_time, false) + line(sizes.hour_temp, false);
        let hour_header = if mode == WeatherMode::Full { 30. } else { 39. };
        let hour_h = if w.hours.is_empty()
        {
            hour_header + 8. + line(font - 1., true)
        }
        else
        {
            hour_header + hour_text_h + 2. * HOUR_ROW_GAP + HOUR_GLYPH + if w.hourly_error.is_some() { 8. + line(font - 1., true) } else { 0. }
        };
        let hour_cell = w.hours.iter().map(|hour| width(&hour.time, sizes.hour_time).max(width(&hour.temperature, sizes.hour_temp))).fold(HOUR_GLYPH, f32::max) + 2. * HOUR_CELL_PAD;
        let bar_h = |width: f32| -> f32 { if hour_limit(width, w.hours.len(), hour_cell) > 0.01 { 10. } else { 0. } };
        let natural_width = (44. + temperature_w + width(&w.condition, sizes.condition)).max(w.today_range.as_deref().map_or(0., |s| width(s, sizes.detail)));
        let side = mode == WeatherMode::Hourly;
        let current = Rect::new(r.x, r.y, if side { natural_width.min((r.width - 8. - hour_cell).max(0.)) } else { r.width }, current_h);
        let mut hourly = match mode
        {
            WeatherMode::Hourly => Some(Rect::new(current.right() + 8., r.y, (r.right() - current.right() - 8.).max(0.), hour_h)),
            WeatherMode::Full => Some(Rect::new(r.x, current.bottom() + 2., r.width, hour_h)),
            _ => None,
        };
        // 轨道沿用原留白；正文的实际行高先完整计入模块高度。
        if let Some(hour) = hourly.as_mut()
        {
            hour.height += bar_h(hour.width).min((r.bottom() - hour.bottom()).max(0.));
        }
        let count = w.days.len().min(7);
        let col = ((r.width - 48.) / 7.).max(1.);
        let day_description_h = if mode == WeatherMode::Full
        {
            w.days.iter().take(7).map(|day| wrapped_height(&day.description, font * 0.8333, 400, col).ceil().max(16.)).fold(0., f32::max)
        }
        else
        {
            line(font * 0.8333, true).max(16.)
        };
        let day_h = if count == 0
        {
            8. + line(font - 1., true)
        }
        else if mode == WeatherMode::Full
        {
            line(sizes.day_label, true) + sizes.day_icon + 18. + day_description_h + line(sizes.day_range, false)
        }
        else
        {
            Self::daily_row_height(font, sizes) * count as f32 + 5. * count.saturating_sub(1) as f32
        };
        let mut daily = matches!(mode, WeatherMode::Full | WeatherMode::Daily).then(|| Rect::new(r.x, hourly.unwrap_or(current).bottom() + if mode == WeatherMode::Full { 3. } else { 8. }, r.width, 7. + line(font, true) + 8. + day_h + if count > 0 && w.daily_error.is_some() { 8. + line(font - 1., true) } else { 0. }));
        let footer_h = (line(sizes.detail, true) + 3.).max(18.);
        let footer = Rect::new(r.x, r.bottom() - footer_h, r.width, footer_h);
        let mut compact = false;
        // 自动摘要仍可加入原有紧凑模块；固定摘要不加入。
        if mode == WeatherMode::Summary && w.fixed.is_none()
        {
            let mut y = current.bottom() + COMPACT_SECTION_GAP;
            let hour_block = (if bar_h(r.width) > 0.01 { COMPACT_BAR_RESERVE } else { 0. }) + hour_text_h + 2. * HOUR_ROW_GAP_COMPACT + HOUR_GLYPH;
            if !w.hours.is_empty() && y + hour_block <= footer.y
            {
                hourly = Some(Rect::new(r.x, y, r.width, hour_block));
                y += hour_block + COMPACT_SECTION_GAP;
                compact = true;
            }
            let day_block = line(sizes.day_label, true) + 2. * COMPACT_DAY_GAP + sizes.day_icon + day_description_h + COMPACT_SECTION_GAP + line(sizes.day_range_compact, false);
            if !w.days.is_empty() && y + day_block <= footer.y
            {
                daily = Some(Rect::new(r.x, y, r.width, day_block));
                compact = true;
            }
        }
        Self { mode, current, hourly, daily, footer, font, sizes, hour_cell, day_description_h, temperature_w, temperature_h, compact }
    }

    fn daily_row_height(font: f32, sizes: Sizes) -> f32 { line(sizes.day_label, true).max(line(sizes.day_range, false)).max(line(font * 0.8333, true)).max(sizes.day_icon + 6.).max(22.) }

    pub(super) fn mode(&self) -> WeatherMode { self.mode }
    pub(super) fn scroll_limit(&self, hours: usize) -> f32 { self.hourly.map_or(0., |r| hour_limit(r.width, hours, self.hour_cell)) }
    pub(super) fn paint(&self, list: &mut DrawList, w: &Weather, color: Color, offset: f32, hover: Option<&str>, press: Option<&str>, params: &UiParams)
    {
        let r = self.current;
        let Sizes { temp, condition: cond, detail, .. } = self.sizes;
        let main = self.temperature_h.max(WEATHER_ICON).max(line(cond, true));
        list.note_box(keys::WEATHER_CURRENT, r);
        let glyph = Rect::new(r.x, r.y + (main - 28.) / 2., 28., 28.);
        list.note_box(keys::WEATHER_CURRENT_GLYPH, glyph);
        weather_glyph(list, glyph, w.source, w.code.as_deref(), color);
        let t = Rect::new(r.x + 36., r.y + (main - self.temperature_h) / 2., self.temperature_w, self.temperature_h);
        list.push_tagged(keys::WEATHER_CURRENT_TEMPERATURE, caption(t, &w.temperature, temp, color, TextAlign::Start));
        let x = t.right() + 8.;
        let h = line(cond, true);
        list.push_tagged(keys::WEATHER_CURRENT_CONDITION, caption(Rect::new(x, r.y + (main - h) / 2., width(&w.condition, cond).min((r.right() - x).max(0.)), h), &w.condition, cond, color, TextAlign::Start));
        let r2 = Rect::new(r.x, r.y + main.max(temp + 8.), r.width, line(detail, true));
        if let Some(range) = &w.today_range
        {
            list.push_tagged(keys::WEATHER_CURRENT_RANGE, caption(r2, range, detail, color, TextAlign::Start));
        }
        else
        {
            list.push(caption(r2, if w.condition == "正在获取天气" { "正在获取" } else { "暂不可用" }, detail, color, TextAlign::Start));
        }
        if let Some(r) = self.hourly
        {
            self.paint_hours(list, r, w, color, offset, hover, press, params);
        }
        if let Some(r) = self.daily
        {
            if self.compact
            {
                self.paint_days_compact(list, r, w, color);
            }
            else
            {
                self.paint_days(list, r, w, color);
            }
        }
        if let Some(text) = &w.footer
        {
            let r = self.footer;
            let size = detail;
            list.note_text_style("weather.footer", size, 400, color);
            list.push_tagged("weather.footer", DrawCommand::PushClip { rect: r });
            rule(list, r, color);
            let failure = w.failure.as_deref().unwrap_or("");
            let natural = width(text, size);
            let error_w = width(failure, size);
            let space = (r.width - if failure.is_empty() { 0. } else { 8. }).max(0.);
            let shrink = (space / (natural + error_w).max(1.)).min(1.);
            let left = natural * shrink;
            let h = line(size, true);
            list.push(caption(Rect::new(r.x, r.y + 3., left, h), text, size, color, TextAlign::Start));
            if !failure.is_empty()
            {
                list.push(caption(Rect::new(r.x + left + 8., r.y + 3., space - left, h), failure, size, Color(0xdf3939ff), TextAlign::Start));
            }
            list.push(DrawCommand::PopClip);
        }
    }
    /// 摘要档的横向 7 天：与完整档同一列网格，去掉标题、描述限一行，模块高度因此是确定的。
    fn paint_days_compact(&self, list: &mut DrawList, r: Rect, w: &Weather, color: Color)
    {
        let Sizes { day_label: label_size, day_icon: icon, day_range_compact: range_size, .. } = self.sizes;
        let hh = line(label_size, true);
        let small = self.font * 0.8333;
        let description_h = self.day_description_h;
        let cw = ((r.width - 48.) / 7.).max(1.);
        list.note_box(keys::WEATHER_DAILY, r);
        for (i, day) in w.days.iter().take(7).enumerate()
        {
            let label = if day.is_today { "今天" } else { &day.weekday };
            let x = r.x + i as f32 * (cw + 8.);
            list.note_box(keys::WEATHER_DAY, Rect::new(x, r.y, cw, r.height));
            list.push(caption(Rect::new(x, r.y, cw, line(label_size, true)), label, label_size, color, TextAlign::Center));
            weather_glyph(list, Rect::new(x + (cw - icon) / 2., r.y + hh + COMPACT_DAY_GAP, icon, icon), w.source, day.code.as_deref(), color);
            list.push(DrawCommand::Text { rect: Rect::new(x, r.y + hh + 2. * COMPACT_DAY_GAP + icon, cw, description_h), text: day.description.clone(), size: small, weight: 400, color, align: TextAlign::Center, max_lines: 1 });
            list.push(caption(Rect::new(x, r.y + hh + 2. * COMPACT_DAY_GAP + icon + description_h + COMPACT_SECTION_GAP, cw, line(range_size, false)), &day.range, range_size, color, TextAlign::Center));
        }
    }

    fn paint_hours(&self, list: &mut DrawList, r: Rect, w: &Weather, color: Color, offset: f32, hover: Option<&str>, press: Option<&str>, params: &UiParams)
    {
        let font = self.font;
        let Sizes { hour_time: size, hour_temp: temp_size, .. } = self.sizes;
        let bar_height = px(params, "hourly.scrollbar.height", 3., 1., 12.);
        let bar_radius = px(params, "hourly.scrollbar.thumbRadius", 8., 0., 8.);
        let track_alpha = px(params, "hourly.scrollbar.trackAlpha", 0., 0., 1.);
        let time_h = line(size, false);
        list.note_box(keys::WEATHER_HOURLY, r);
        if !self.compact
        {
            rule(list, r, color);
            let h = line(font, true);
            list.push_tagged(keys::WEATHER_HOURLY_TITLE, caption(Rect::new(r.x, r.y + 7. + (24. - h) / 2., r.width, h), "小时预报", font, color, TextAlign::Start));
        }
        let stride = hour_stride_for_cell(r.width, w.hours.len(), self.hour_cell);
        let cw = (stride - HOUR_CELL_GAP).max(0.);
        let offset = offset.clamp(0., self.scroll_limit(w.hours.len()));
        let (y, gap) = if self.compact
        {
            (r.y, HOUR_ROW_GAP_COMPACT)
        }
        else
        {
            (r.y + if self.mode == WeatherMode::Full { 30. } else { 39. }, HOUR_ROW_GAP)
        };
        list.push(DrawCommand::PushClip { rect: r });
        for (i, hour) in w.hours.iter().enumerate()
        {
            let x = r.x + i as f32 * stride - offset;
            if x + cw <= r.x || x >= r.right()
            {
                continue;
            }
            list.begin_group(keys::WEATHER_HOUR);
            list.push(caption(Rect::new(x, y, cw, time_h), &hour.time, size, color, TextAlign::Center));
            weather_glyph(list, Rect::new(x + (cw - HOUR_GLYPH) / 2., y + time_h + gap, HOUR_GLYPH, HOUR_GLYPH), w.source, hour.code.as_deref(), color);
            list.push(caption(Rect::new(x, y + time_h + HOUR_GLYPH + 2. * gap, cw, line(temp_size, false)), &hour.temperature, temp_size, color, TextAlign::Center));
            list.end_group();
        }
        list.push(DrawCommand::PopClip);
        let bar = self.bar(w.hours.len(), offset);
        if w.hours.is_empty() || w.hourly_error.is_some()
        {
            let h = line(font - 1., true);
            list.push(caption(
                Rect::new(r.x, r.bottom() - h - if bar.is_some() { 10. } else { 0. }, r.width, h),
                w.hourly_error.as_deref().unwrap_or(
                    if w.failure.is_some()
                    {
                        "暂不可用"
                    }
                    else if w.condition == "正在获取天气"
                    {
                        "正在获取"
                    }
                    else
                    {
                        "小时预报暂不可用"
                    },
                ),
                font - 1.,
                color,
                TextAlign::Start,
            ));
        }
        if let Some((track, thumb)) = bar
        {
            for (key, rect, alpha) in [
                (keys::WEATHER_HOURLY_TRACK, track, track_alpha),
                (
                    keys::WEATHER_HOURLY_THUMB,
                    thumb,
                    if press == Some("weather-scrollbar")
                    {
                        0.75
                    }
                    else if hover == Some("weather-scrollbar")
                    {
                        0.60
                    }
                    else
                    {
                        0.45
                    },
                ),
            ]
            {
                list.push_tagged(key, DrawCommand::FillRoundRect { rect: Rect::new(rect.x, rect.bottom() - 6., rect.width, bar_height), radius: bar_radius, color: color.with_alpha(alpha) });
            }
        }
    }
    fn paint_days(&self, list: &mut DrawList, r: Rect, w: &Weather, color: Color)
    {
        let font = self.font;
        let hh = line(font, true);
        let top = r.y + 7. + hh + 8.;
        let horizontal = self.mode == WeatherMode::Full;
        let cw = ((r.width - 48.) / 7.).max(1.);
        let small = font * 0.8333;
        let Sizes { day_label: label_size, day_icon: icon, day_range: range_size, .. } = self.sizes;
        let label_h = line(label_size, true);
        let row_h = Self::daily_row_height(font, self.sizes);
        list.note_box(keys::WEATHER_DAILY, r);
        rule(list, r, color);
        list.push_tagged(keys::WEATHER_DAILY_TITLE, caption(Rect::new(r.x, r.y + 7., r.width, hh), "7 天预报", font, color, TextAlign::Start));
        let description_h = self.day_description_h;
        for (i, day) in w.days.iter().take(7).enumerate()
        {
            let label = if day.is_today { "今天" } else { &day.weekday };
            if horizontal
            {
                let x = r.x + i as f32 * (cw + 8.);
                let y = top + label_h + icon + 12.;
                let dh = label_h + icon + 18. + description_h + line(range_size, false);
                list.note_box(keys::WEATHER_DAY, Rect::new(x, top, cw, dh));
                list.push(caption(Rect::new(x, top, cw, label_h), label, label_size, color, TextAlign::Center));
                weather_glyph(list, Rect::new(x + (cw - icon) / 2., top + label_h + 6., icon, icon), w.source, day.code.as_deref(), color);
                list.push(DrawCommand::Text { rect: Rect::new(x, y, cw, description_h), text: day.description.clone(), size: small, weight: 400, color, align: TextAlign::Center, max_lines: 0 });
                list.push(caption(Rect::new(x, y + description_h + 6., cw, line(range_size, false)), &day.range, range_size, color, TextAlign::Center));
            }
            else
            {
                let y = top + i as f32 * (row_h + 5.);
                let rw = width(&day.range, range_size);
                let lw = width(label, label_size).max(42.);
                let desc_x = r.x + lw + 6. + icon + 8.;
                list.note_box(keys::WEATHER_DAY, Rect::new(r.x, y, r.width, row_h));
                list.push(caption(Rect::new(r.x, y, lw, row_h), label, label_size, color, TextAlign::Start));
                weather_glyph(list, Rect::new(r.x + lw + 6., y + (row_h - icon) / 2., icon, icon), w.source, day.code.as_deref(), color);
                list.push(caption(Rect::new(desc_x, y, (r.right() - desc_x - rw - 6.).max(0.), row_h), &day.description, small, color, TextAlign::Start));
                list.push(caption(Rect::new(r.right() - rw, y, rw, row_h), &day.range, range_size, color, TextAlign::End));
            }
        }
        if w.days.is_empty() || w.daily_error.is_some()
        {
            let h = line(font - 1., true);
            list.push(caption(
                Rect::new(r.x, r.bottom() - h, r.width, h),
                w.daily_error.as_deref().unwrap_or(
                    if w.failure.is_some()
                    {
                        "暂不可用"
                    }
                    else if w.condition == "正在获取天气"
                    {
                        "正在获取"
                    }
                    else
                    {
                        "日预报暂不可用"
                    },
                ),
                font - 1.,
                color,
                TextAlign::Start,
            ));
        }
    }
}

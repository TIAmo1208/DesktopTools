//! 展开卡片的只读快照投影。尺寸与命中共享，展示时不读取文件、访问网络或挂载插件。
use super::*;
use crate::{
    backend::features::collect::{CollectItem, CollectKind},
    backend::features::notifications::IslandMessage,
    native_ui::render::draw::ImageRef,
};
use card_music::Music;
use crate::native_ui::render::content::weather_glyph;
use chrono::{Datelike, TimeZone, Timelike};
const PAD: f32 = 16.;
const HEAD: f32 = 28.;
const GAP: f32 = 6.;
const W: f32 = 368.;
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
}
/// 消息输入为原生队列的只读投影，最多取最近五条；测量使用与绘制相同的 12px 正文字号和 304 DIP 轨道。
impl MessageRow
{
    pub fn recent(mut rows: Vec<IslandMessage>, now: chrono::DateTime<chrono::Local>, mut measure: impl FnMut(&str) -> Result<f32>) -> Result<Vec<Self>>
    {
        rows.sort_by_key(|r| std::cmp::Reverse((r.received_at_ms, r.id)));
        rows.into_iter()
            .map(|notice| {
                let stamp = i64::try_from(notice.received_at_ms)
                    .ok()
                    .and_then(|ts| chrono::Local.timestamp_millis_opt(ts).single())
                    .map(|t| {
                        if t.date_naive() == now.date_naive()
                        {
                            format!("{:02}:{:02}", t.hour(), t.minute())
                        }
                        else
                        {
                            format!("{:02}-{:02} {:02}:{:02}", t.month(), t.day(), t.hour(), t.minute())
                        }
                    })
                    .unwrap_or_default();
                let height = measure(&notice.content)?.clamp(18., 72.) + 18.;
                Ok(Self { key: format!("native:{}", notice.id), navigable: false, notice, stamp, height })
            })
            .collect()
    }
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
    /// 天气卡概览几何：摘要（左）与小时格（右）；宽度不足时小时块换到下一行。
    /// 绘制与高度共用这一份，画的和量的永远一致。
    fn weather_overview(folded: bool, width: f32, hours: usize) -> (bool, f32, f32)
    {
        let glyph: f32 = if folded { 16. } else { 28. };
        let temp: f32 = if folded { 13. } else { 20. };
        let condition = if folded { 11. } else { 13. };
        let summary_h = glyph.max(temp + 2. + condition) + 2. + 16.; // 图形跨温度与天况两行；详情单列。
        let side = width >= 78. + 8. + 106.;
        let hours_w = if side { (width - 78. - 8.).max(0.) } else { width };
        let cols = ((hours_w / 34.).floor() as usize).max(1).min(hours.max(1));
        let hours_h = if hours == 0 { 0. } else if hours > cols { 58. } else {48.};
        let overview_h = if side { summary_h.max(hours_h) } else { summary_h + if hours == 0 { 0. } else { 8. + hours_h } };
        (side, summary_h, overview_h)
    }
    fn height(&self, fold: bool) -> f32
    {
        match self
        {
            Self::Music(m) => m.height(fold),
            Self::Messages(rows) => rows.iter().take(if fold { 1 } else { 5 }).map(|r| r.height + 9.).sum::<f32>() - 9.,
            Self::Plugin(_) => if fold { 0. } else { 20. },
            Self::Weather { hours, days, .. } =>
            {
                let (_, _, overview_h) = Body::weather_overview(fold, W, hours.len());
                let days_h = if fold { 0. } else { 4. + days.len() as f32 * 20. };
                let source_h = if fold { 0. } else { 4. + 16. };
                overview_h + days_h + source_h
            }
            Self::Collect { items, limit } => collect_rects(items, if fold { *limit } else { 50 }).last().map_or(20., |r| r.bottom()),
        }
    }
}
/// 四列 3:2 缩略图，文本与文件独占整行。源图片只接受调用方已缓存像素。
pub(super) fn collect_rects(items: &[(CollectItem, Option<ImageRef>)], limit: usize) -> Vec<Rect>
{
    let mut y = 0.;
    let mut col = 0;
    let w = (W - 12.) / 4.;
    let h = w * 2. / 3.;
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
                let r = Rect::new(0., y, W, 36.);
                y += 40.;
                r
            }
        })
        .collect()
}
impl IslandCard
{
    pub(crate) fn prepared(id: &str, title: &str, body: Body, folded: bool) -> Self
    {
        let height = 2. * PAD + HEAD + GAP + body.height(folded).max(0.);
        Self { id: id.into(), title: title.into(), body, height, folded, open_uri: None }
    }
    pub(super) fn body_box(&self, r: Rect) -> Rect { Rect::new(r.x + PAD, r.y + PAD + HEAD + GAP, W, (r.height - 2. * PAD - HEAD - GAP).max(0.)) }
    /// 摘要与小时条分列，右侧小时网格只占一行，视觉、指针和可滚距离都使用这个盒。
    fn hour_strip(&self,card:Rect)->Option<(Rect,f32,f32,f32)> {
        let Body::Weather {hours,hour_offset,..}=&self.body else{return None};if hours.is_empty(){return None;}
        let b=self.body_box(card);let (side,summary,_)=Body::weather_overview(self.folded,b.width,hours.len());
        let width=if side{b.width-86.}else{b.width};
        let cols=((width/34.).floor() as usize).max(1).min(hours.len());let cell=width/cols as f32;
        let limit=cell*hours.len().saturating_sub(cols) as f32;
        Some((Rect::new(if side{b.x+86.}else{b.x},if side{b.y}else{b.y+summary+8.},width,if limit>0.{58.}else{48.}),cell,limit,hour_offset.clamp(0.,limit)))
    }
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
    fn toolbar(&self) -> bool { self.id.starts_with("official.") && self.id != "official.empty" || self.id.starts_with("plugin.") || matches!(self.body, Body::Music(_) | Body::Messages(_) | Body::Weather { .. } | Body::Collect { .. }) }
    pub(super) fn open_box(r: Rect) -> Rect { Rect::new(r.right() - PAD - 60., r.y + PAD, 28., 28.) }
    fn fold_box(r: Rect) -> Rect { Rect::new(r.right() - PAD - 28., r.y + PAD, 28., 28.) }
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
            Body::Music(m) if m.view.button_enabled(1) && Music::buttons(b)[1].contains(x, y) => Some(Action::Playback),
            Body::Messages(rows) =>
            {
                let mut y0 = b.y;
                rows.iter().take(if self.folded { 1 } else { 5 }).find_map(|row| {
                    let close = Rect::new(b.right() - 28., y0, 28., 28.);
                    y0 += row.height + 9.;
                    close.contains(x, y).then_some(Action::Dismiss(row.notice.id))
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
                rows.retain(|r| r.notice.id != id);
                if rows.is_empty()
                {
                    return false;
                }
            }
            _ =>
            {}
        }
        self.height = 2. * PAD + HEAD + GAP + self.body.height(self.folded);
        true
    }
    pub(super) fn paint(&self, list: &mut DrawList, r: Rect, text: Color, border: Color, dpi: DpiScale, draft: Option<u64>)
    {
        let b = self.body_box(r);
        let label = |l: &mut DrawList, r: Rect, s: &str, size, color| capsule::caption(l, r, s.into(), size, color, TextAlign::Start);
        let muted = text.with_alpha(0.78);
        label(list, Rect::new(r.x + PAD, r.y + PAD, 140., 28.), &self.title, 13., text);
        list.push(DrawCommand::FillRoundRect { rect: Rect::new(r.x + (r.width - 20.) / 2., r.y + 29., 20., 3.), radius: 2., color: text.with_alpha(0.35) });
        if self.id == "plugin.dsh-status"
        {
            capsule::caption(list, Self::open_box(r), "↗".into(), 16., if self.open_uri.is_some() { text } else { muted }, TextAlign::Center);
        }
        if self.toolbar()
        {
            let f = Self::fold_box(r);
            list.push(DrawCommand::Image { rect: Rect::new(f.x + 6., f.y + 6., 16., 16.), image: crate::native_ui::render::music_tile::collapse_icon(self.folded, text, dpi.scale()) });
        }
        match &self.body
        {
            Body::Music(m) => m.draw(list, b, self.folded, text, border, dpi, draft),
            Body::Plugin(s) => { if !self.folded { label(list, b, s, 13., text); } },
            Body::Weather { city, source, source_kind, temperature, condition, code, detail, hours, days, .. } =>
            {
                let folded = self.folded;
                let glyph: f32 = if folded { 16. } else { 28. };
                let temp_size: f32 = if folded { 13. } else { 20. };
                let cond_size: f32 = if folded { 11. } else { 13. };
                let (side, summary_h, overview_h) = Body::weather_overview(folded, b.width, hours.len());
                // 摘要：图形跨度两行，温度与天况在右（旧 `.island-weather__main` 网格）。
                let main_h = summary_h - 2. - 16.;
                let summary_width = if side && !hours.is_empty() {78.} else {b.width};
                weather_glyph(list, Rect::new(b.x, b.y + (main_h - glyph) / 2., glyph, glyph), *source_kind, code.as_deref(), text);
                let text_x = b.x + glyph + 6.;
                let text_w = (summary_width - glyph - 6.).max(0.);
                label(list, Rect::new(text_x, b.y, text_w, temp_size), temperature, temp_size, text);
                label(list, Rect::new(text_x, b.y + temp_size + 2., text_w, cond_size), condition, cond_size, muted);
                // 折叠时详情行显示城市名，展开时显示「城市 · 今天 低–高」（旧 JSX 同一分支）。
                let detail_line = if folded { city.as_str() } else { detail.as_str() };
                label(list, Rect::new(b.x, b.y + main_h + 2., summary_width, 16.), detail_line, 11., muted);
                if let Some((strip,cell,_,offset))=self.hour_strip(r) {
                    list.push(DrawCommand::PushClip{rect:strip});
                    for (i,hour) in hours.iter().enumerate().skip((offset/cell).floor() as usize) {
                        let x=strip.x+i as f32*cell-offset;if x>=strip.right(){break;}
                        label(list,Rect::new(x,strip.y,cell,16.),&hour.time,11.,text.with_alpha(0.82));
                        weather_glyph(list,Rect::new(x+(cell-16.)/2.,strip.y+16.,16.,16.),*source_kind,hour.code.as_deref(),text);
                        label(list,Rect::new(x,strip.y+32.,cell,16.),&hour.temperature,11.,text);
                    }
                    if let Some((track,thumb))=self.weather_hour_bar(r) {
                        for (rect,alpha) in [(track,0.12),(thumb,0.50)] {list.push(DrawCommand::FillRoundRect{rect:Rect::new(rect.x,rect.bottom()-6.,rect.width,4.),radius:2.,color:text.with_alpha(alpha)});}
                    }
                    list.push(DrawCommand::PopClip);
                }
                // 展开：日预报（日期 / 天况单行省略 / 最高·最低）与来源署名。
                if !folded
                {
                    let mut y = b.y + overview_h + 4.;
                    for day in days
                    {
                        label(list, Rect::new(b.x, y, 56., 16.), &day.date, 11., text.with_alpha(0.82));
                        label(list, Rect::new(b.x + 60., y, (b.width - 60. - 96.).max(0.), 16.), &day.condition, 11., text);
                        label(list, Rect::new(b.right() - 96., y, 96., 16.), &format!("{} / {}", day.high, day.low), 11., text);
                        y += 20.;
                    }
                    label(list, Rect::new(b.x, y + 4., b.width, 16.), source, 11., muted);
                }
            }
            Body::Collect { items, limit } =>
            {
                if items.is_empty()
                {
                    label(list, b, "暂无收集项", 12., muted);
                }
                for ((item, img), cell) in items.iter().zip(collect_rects(items, if self.folded { *limit } else { 50 }))
                {
                    let rect = Rect::new(b.x + cell.x, b.y + cell.y, cell.width, cell.height);
                    // 行裁剪随本帧提交；拖出时按稳定身份取这一版几何，不再用新列表按行号猜。
                    list.push_tagged(&format!("collect-row:{}",item.name),DrawCommand::PushClip{rect});
                    if !item.available
                    {
                        list.push(DrawCommand::PushOpacity { opacity: 0.48 });
                    }
                    if matches!(item.kind, CollectKind::Image)
                    {
                        if let Some(img) = img.as_ref().filter(|i| i.width() > 0 && i.height() > 0)
                        {
                            let ratio = (rect.width / img.width() as f32).max(rect.height / img.height() as f32);
                            let (w, h) = (img.width() as f32 * ratio, img.height() as f32 * ratio);
                            list.push(DrawCommand::PushClip { rect });
                            list.push(DrawCommand::Image { rect: Rect::new(rect.x + (rect.width - w) / 2., rect.y + (rect.height - h) / 2., w, h), image: img.clone() });
                            list.push(DrawCommand::PopClip);
                        }
                        else
                        {
                            label(list, rect, "暂无缩略图", 11., muted);
                        }
                    }
                    else
                    {
                        label(list, Rect::new(rect.x, rect.y, rect.width, 18.), &item.display_name, 12., text);
                        label(
                            list,
                            Rect::new(rect.x, rect.y + 18., rect.width, 18.),
                            if !item.available
                            {
                                "源路径无法访问"
                            }
                            else if matches!(item.kind, CollectKind::File)
                            {
                                item.path.as_deref().unwrap_or("")
                            }
                            else
                            {
                                &item.content
                            },
                            11.,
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
                let mut y = b.y;
                for (i, row) in rows.iter().take(if self.folded { 1 } else { 5 }).enumerate()
                {
                    if i > 0
                    {
                        list.push(DrawCommand::FillRoundRect { rect: Rect::new(b.x, y - 5., b.width, 1.), radius: 0., color: border });
                    }
                    let n = &row.notice;
                    let svg = match n.r#type.as_str()
                    {
                        "success" => include_str!("../../../../../../resources/editor-check.svg"),
                        "warning" => include_str!("../../../../../../resources/message-warning.svg"),
                        "error" => include_str!("../../../../../../resources/message-error.svg"),
                        _ => include_str!("../../../../../../resources/info.svg"),
                    };
                    for (x, s, alpha) in [(b.x + 2., svg, if n.loading { 0.6 } else { 1. }), (b.right() - 22., include_str!("../../../../../../resources/editor-x.svg"), 1.)]
                    {
                        list.push(DrawCommand::Image { rect: Rect::new(x, y + 2., 16., 16.), image: capsule::icon(s, text.with_alpha(alpha), 0.8 * dpi.scale()) });
                    }
                    list.push(DrawCommand::Text { rect: Rect::new(b.x + 28., y, 304., row.height - 18.), text: n.content.clone(), size: 12., weight: 400, color: text, align: TextAlign::Start, max_lines: 4 });
                    let stamp = Rect::new(b.right() - 36. - 76., y + row.height - 16., 76., 16.);
                    label(list, Rect::new(b.x + 28., stamp.y, 224., 16.), &n.source, 11., muted);
                    capsule::caption(list, stamp, row.stamp.clone(), 11., muted, TextAlign::End);
                    y += row.height + 9.;
                }
            }
        }
    }
}

//! 展开卡片的只读快照投影。尺寸与命中共享，展示时不读取文件、访问网络或挂载插件。
use super::*;
use crate::{
    backend::features::collect::{CollectItem, CollectKind},
    backend::features::notifications::IslandMessage,
    native_ui::render::draw::ImageRef,
};
use card_music::Music;
use crate::native_ui::render::content::weather_glyph;
use crate::native_ui::render::text_metrics::wrapped_height;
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
/// 摘要详情行字号（旧 `island-weather__detail`）。
const DETAIL_SIZE: f32 = 11.;
/// 小时格最小列宽（旧 `minmax(min(100%, 34px), 1fr)`）。
const HOUR_CELL_MIN: f32 = 34.;
/// 折叠态天气有小时条时的内容高：摘要贴顶贴底、小时三项纵向铺满；出滚动条再加 10 DIP。
const FOLDED_WEATHER_H: f32 = 66.;
/// 摘要列宽：并排时按旧页面的 1 : 4 增长分配剩余宽，没有小时时独占整行。
fn summary_column(width: f32) -> f32
{
    SUMMARY_BASIS + (width - SUMMARY_BASIS - COLUMN_GAP - HOURS_BASIS).max(0.) * SUMMARY_SHARE
}
/// 小时行内容高：折叠态用 `FOLDED_WEATHER_H`（出条再留 10 DIP），展开态仍是一行 48 DIP。
fn hours_height(folded: bool, hours: usize, cols: usize) -> f32
{
    if hours == 0
    {
        return 0.;
    }
    let content = if folded { FOLDED_WEATHER_H } else { 48. };
    content + if hours > cols { 10. } else { 0. }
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
/// 消息输入为原生队列的只读投影，最多取最近五条；测量使用与绘制相同的 12px 正文字号和 304 DIP 轨道。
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

    pub fn recent(mut rows: Vec<IslandMessage>, now: chrono::DateTime<chrono::Local>, painter: &mut Painter, message_size: f32) -> Result<Vec<Self>>
    {
        rows.sort_by_key(|r| std::cmp::Reverse((r.received_at_ms, r.id)));
        rows.into_iter()
            .map(|notice| {
                let stamp = Self::display_time(notice.received_at_ms, now);
                // 正文可用宽是 296（图标列 36 + 正文 296 + 右留白 36 = 368），量高必须用同一个数。
                let height = painter.measure(&notice.content,message_size,400,296.)?.clamp(18., 72.) + 16.;
                let separator_width = if stamp.is_empty() || notice.source.is_empty() { 0. } else { painter.measure_caption_width("·",11.,400)?.ceil() };
                let time_width = painter.measure_tabular_width(&stamp,11.,400)?.ceil();
                let gaps = if separator_width > 0. { 8. } else { 0. };
                let source_width = painter.measure_caption_width(&notice.source,11.,400)?.ceil().min((296.-time_width-separator_width-gaps).max(0.));
                let glyph = notice_glyph(&notice.r#type, notice.icon_url.as_deref(), notice.loading);
                Ok(Self { key: format!("native:{}", notice.id), navigable: false, notice, stamp, height, source_width, separator_width, glyph })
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
    /// 摘要文本按可用宽真实换行，绘制与高度共用这一份，画的和量的永远一致。
    /// 返回（是否并排、摘要列宽、主行高、详情高、整块高）。
    fn weather_overview(&self, folded: bool, width: f32) -> (bool, f32, f32, f32, f32)
    {
        let Self::Weather { city, detail, condition, hours, .. } = self else { return (false, width, 0., 0., 0.) };
        // 收缩态不再缩成小字：图形、温度、天况与详情都放大到接近展开态，填满左侧摘要列。
        let glyph: f32 = if folded { 24. } else { 28. };
        let temp: f32 = if folded { 18. } else { 20. };
        let condition_size = if folded { 12. } else { 13. };
        let detail_size = if folded { DETAIL_SIZE + 1. } else { DETAIL_SIZE };
        let side = width >= SUMMARY_BASIS + COLUMN_GAP + HOURS_BASIS;
        let summary_w = if side && !hours.is_empty() { summary_column(width) } else { width };
        let hours_w = if side { (width - summary_w - COLUMN_GAP).max(0.) } else { width };
        let text_w = (summary_w - glyph - 6.).max(0.);
        let condition_h = wrapped_height(condition, condition_size, 400, text_w).ceil().max(condition_size + 4.);
        let detail_line = if folded { city.as_str() } else { detail.as_str() };
        let detail_h = wrapped_height(detail_line, detail_size, 400, summary_w).ceil().max(16.);
        let main_h = (temp + 2. + condition_h).max(glyph);
        let summary_h = main_h + 2. + detail_h;
        let cols = ((hours_w / HOUR_CELL_MIN).floor() as usize).max(1).min(hours.len().max(1));
        let hours_h = hours_height(folded, hours.len(), cols);
        let overview_h = if side { summary_h.max(hours_h) } else { summary_h + if hours.is_empty() { 0. } else { 8. + hours_h } };
        (side, summary_w, main_h, detail_h, overview_h)
    }
    fn height(&self, fold: bool) -> f32
    {
        match self
        {
            Self::Music(m) => m.height(fold),
            Self::Messages(rows) => rows.iter().take(if fold { 1 } else { 5 }).map(|r| r.height + 9.).sum::<f32>() - 9.,
            Self::Plugin(_) => if fold { 0. } else { 20. },
            Self::Weather { days, .. } =>
            {
                let (_, _, _, _, overview_h) = self.weather_overview(fold, W);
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
/// 卡片绘制字号：`ui_values` 是主题+覆盖的生效值表，键或值不合法时回退基础档。
fn card_size(ui_values: &std::collections::BTreeMap<String, f32>, key: &str, base: f32, min: f32, max: f32) -> f32 { ui_values.get(&format!("island.card.{key}")).copied().filter(|value| (min..=max).contains(value)).unwrap_or(base) }

/// 一张展开卡片的绘制：标题轨、拖拽句柄与内容体；只读布局，不改命中几何。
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
        let b=self.body_box(card);let (side,summary_w,_,_,overview_h)=self.body.weather_overview(self.folded,b.width);
        let width=if side{(b.width-summary_w-COLUMN_GAP).max(0.)}else{b.width};
        let cols=((width/HOUR_CELL_MIN).floor() as usize).max(1).min(hours.len());let cell=width/cols as f32;
        let limit=cell*hours.len().saturating_sub(cols) as f32;
        // 折叠并排时小时条取整块概览高，和左侧摘要上下沿对齐；展开态仍只占一行。
        let height=if side&&self.folded{overview_h}else{hours_height(self.folded,hours.len(),cols)};
        // 不并排时摘要在上、小时条在下：位置由同一份概览高度反推，绘制与高度仍同源。
        let y=if side{b.y}else{b.y+overview_h-height-8.};
        Some((Rect::new(if side{b.x+summary_w+COLUMN_GAP}else{b.x},y,width,height),cell,limit,hour_offset.clamp(0.,limit)))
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
            Body::Music(m) if m.view.button_enabled(1) && Music::buttons(b)[1].contains(x, y) => Some(Action::Playback),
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
        self.height = 2. * PAD + HEAD + GAP + self.body.height(self.folded);
        true
    }
    /// 只改当前卡片的折叠呈现与实测高度，不产生偏好动作；拖排临时收起着色后由调用方恢复原值。
    pub(super) fn set_folded(&mut self, folded: bool)
    {
        if self.folded != folded
        {
            self.folded = folded;
            self.height = 2. * PAD + HEAD + GAP + self.body.height(self.folded);
        }
    }
    pub(super) fn paint(&self, list: &mut DrawList, r: Rect, text: Color, border: Color, dpi: DpiScale, draft: Option<u64>, ui_values: &std::collections::BTreeMap<String, f32>)
    {
        let b = self.body_box(r);
        let label = |l: &mut DrawList, r: Rect, s: &str, size, color| capsule::caption(l, r, s.into(), size, color, TextAlign::Start);
        let muted = text.with_alpha(0.78);
        let title_size = card_size(ui_values, "title.fontSize", 13., 6., 32.);
        let plugin_size = card_size(ui_values, "plugin.fontSize", 13., 6., 32.);
        let message_size = card_size(ui_values, "message.fontSize", 12., 6., 32.);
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
            Body::Music(m) => m.draw(list, b, self.folded, text, border, dpi, draft),
            Body::Plugin(s) => { if !self.folded { label(list, b, s, plugin_size, text); } },
            Body::Weather { city, source, source_kind, temperature, condition, code, detail, hours, days, .. } =>
            {
                let folded = self.folded;
                // 收缩态与展开态只差一档：收缩态不再用 16/13/11 的小字小图。
                let glyph: f32 = card_size(ui_values, "weather.glyphSize", if folded { 24. } else { 28. }, 12., 48.);
                let temp_size: f32 = card_size(ui_values, "weather.tempFontSize", if folded { 18. } else { 20. }, 10., 48.);
                let cond_size: f32 = card_size(ui_values, "weather.condFontSize", if folded { 12. } else { 13. }, 8., 28.);
                let detail_size: f32 = card_size(ui_values, "weather.detailFontSize", if folded { DETAIL_SIZE + 1. } else { DETAIL_SIZE }, 8., 24.);
                let (_, summary_w, main_h, detail_h, overview_h) = self.body.weather_overview(folded, b.width);
                // 摘要：图形跨度两行，温度与天况在右（旧 `.island-weather__main` 网格）。
                weather_glyph(list, Rect::new(b.x, b.y + (main_h - glyph) / 2., glyph, glyph), *source_kind, code.as_deref(), text);
                let text_x = b.x + glyph + 6.;
                let text_w = (summary_w - glyph - 6.).max(0.);
                label(list, Rect::new(text_x, b.y, text_w, temp_size), temperature, temp_size, text);
                // 天况在摘要列宽内换行：长天况不截断，也不压到右侧小时列。
                list.push(DrawCommand::Text { rect: Rect::new(text_x, b.y + temp_size + 2., text_w, main_h - temp_size - 2.), text: condition.clone(), size: cond_size, weight: 400, color: muted, align: TextAlign::Start, max_lines: 0 });
                // 折叠时详情行显示城市名，展开时显示「城市 · 今天 低–高」（旧 JSX 同一分支）；过长换行。
                let detail_line = if folded { city.as_str() } else { detail.as_str() };
                // 折叠态详情贴摘要底部，与右侧小时条下沿对齐；展开态仍紧跟主行。
                let detail_y = if folded { b.y + overview_h - detail_h } else { b.y + main_h + 2. };
                list.push(DrawCommand::Text { rect: Rect::new(b.x, detail_y, summary_w, detail_h), text: detail_line.into(), size: detail_size, weight: 400, color: muted, align: TextAlign::Start, max_lines: 0 });
                if let Some((strip,cell,_,offset))=self.hour_strip(r) {
                    // 折叠态时间/图标/温度 12/18/12，在整条小时内纵向三等分（最后一行贴底）；
                    // 展开态仍是 11/16/11、行高 16 的一行。
                    let (row_h, icon, font) = if folded { (18., 18., 12.) } else { (16., 16., 11.) };
                    let bar = self.weather_hour_bar(r);
                    let content_h = strip.height - if bar.is_some() { 10. } else { 0. };
                    let step = if folded { ((content_h - row_h) / 2.).max(row_h) } else { row_h };
                    list.push(DrawCommand::PushClip{rect:strip});
                    for (i,hour) in hours.iter().enumerate().skip((offset/cell).floor() as usize) {
                        let x=strip.x+i as f32*cell-offset;if x>=strip.right(){break;}
                        // 时间、图标与温度共用格子中线（旧页面 `justify-items: center`）。
                        capsule::caption(list,Rect::new(x,strip.y,cell,row_h),hour.time.clone(),font,text.with_alpha(0.82),TextAlign::Center);
                        weather_glyph(list,Rect::new(x+(cell-icon)/2.,strip.y+step,icon,icon),*source_kind,hour.code.as_deref(),text);
                        capsule::caption(list,Rect::new(x,strip.y+2.*step,cell,row_h),hour.temperature.clone(),font,text,TextAlign::Center);
                    }
                    if let Some((track,thumb))=bar {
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
                    list.push(DrawCommand::Image { rect: Rect::new(b.right() - 22., y + 6., 16., 16.), image: capsule::icon(include_str!("../../../../../../resources/editor-x.svg"), text, 0.8 * dpi.scale()) });
                    list.push(DrawCommand::Text { rect: Rect::new(b.x + 36., y, 296., row.height - 16.), text: n.content.clone(), size: message_size, weight: 400, color: text, align: TextAlign::Start, max_lines: 4 });
                    let meta_y = y + row.height - 14.;
                    let source = Rect::new(b.x + 36., meta_y, row.source_width, 14.);
                    label(list, source, &n.source, 11., muted);
                    let mut time_x = source.right();
                    if row.separator_width > 0. {
                        let dot = Rect::new(time_x + 4., meta_y, row.separator_width, 14.);
                        label(list, dot, "·", 11., muted);
                        time_x = dot.right() + 4.;
                    }
                    list.push(DrawCommand::TabularCaption { rect: Rect::new(time_x,meta_y,(b.right()-36.-time_x).max(0.),14.), text:row.stamp.clone(),size:11.,weight:400,color:muted,align:TextAlign::Start });
                    y += row.height + 9.;
                }
            }
        }
    }
}

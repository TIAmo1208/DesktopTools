//! 展开卡片的只读快照投影。尺寸与命中共享，展示时不读取文件、访问网络或挂载插件。
use super::*;
use crate::{
    backend::features::collect::{CollectItem, CollectKind},
    backend::features::notifications::IslandMessage,
    native_ui::render::draw::ImageRef,
};
use card_music::Music;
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
        current: String,
        hours: Vec<String>,
        days: Vec<String>,
    },
    Collect
    {
        items: Vec<(CollectItem, Option<ImageRef>)>,
        limit: usize,
    },
    Messages(Vec<MessageRow>),
    Plugin(String),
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
    pub fn weather(value: &serde_json::Value, now: chrono::DateTime<chrono::Utc>) -> Self
    {
        let text = |p| value.pointer(p).and_then(|s| s.as_str()).unwrap_or("").to_owned();
        let city = text("/city/name");
        let source = text("/source");
        let temp = |v: &serde_json::Value, p| v.pointer(p).and_then(|v| v.as_f64()).map(|v| format!("{v:.0}°"));
        let cond = text("/current/condition/text");
        let current = if let Some(t) = temp(value, "/current/temperature/value")
        {
            format!("{t}  {cond}")
        }
        else
        {
            "暂无天气快照".into()
        };
        let tz = text("/city/tz").parse::<chrono_tz::Tz>().ok();
        let mut hours = vec![];
        let mut days = vec![];
        if let Some(tz) = tz
        {
            for h in value.pointer("/hourly/hours").and_then(|v| v.as_array()).into_iter().flatten()
            {
                if let (Some(t), Some(v)) = (h["forecastTime"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()), temp(h, "/temperature/value"))
                {
                    if t >= now
                    {
                        hours.push(format!("{} {v}", t.with_timezone(&tz).format("%H:%M")));
                        if hours.len() == 6
                        {
                            break;
                        }
                    }
                }
            }
            for d in value.pointer("/daily/days").and_then(|v| v.as_array()).into_iter().flatten()
            {
                if let (Some(t), Some(lo), Some(hi)) = (d["forecastStartTime"].as_str().and_then(|s| chrono::DateTime::parse_from_rfc3339(s).ok()), temp(d, "/temperatureMin/value"), temp(d, "/temperatureMax/value"))
                {
                    let t = t.with_timezone(&tz);
                    if t.date_naive() >= now.with_timezone(&tz).date_naive()
                    {
                        days.push(format!("{}   {}   {lo} – {hi}", t.format("%m-%d"), d.pointer("/daytime/condition/text").and_then(|v| v.as_str()).unwrap_or("")));
                        if days.len() == 7
                        {
                            break;
                        }
                    }
                }
            }
        }
        Self::Weather { city, source, current, hours, days }
    }
    fn foldable(&self) -> bool
    {
        match self
        {
            Self::Messages(rows) => rows.len() > 1,
            Self::Collect { items, limit } => items.len() > *limit,
            Self::Weather { days, .. } => !days.is_empty(),
            Self::Music(_) => true,
            Self::Plugin(_) => false,
        }
    }
    fn height(&self, fold: bool) -> f32
    {
        match self
        {
            Self::Music(m) => m.height(fold),
            Self::Messages(rows) => rows.iter().take(if fold { 1 } else { 5 }).map(|r| r.height + 9.).sum::<f32>() - 9.,
            Self::Plugin(_) => 20.,
            Self::Weather { hours, days, .. } => 44. + if hours.is_empty() { 0. } else { 40. } + if fold { 0. } else { days.len() as f32 * 20. },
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
        Self { id: id.into(), title: title.into(), body, height, folded }
    }
    pub(super) fn body_box(&self, r: Rect) -> Rect { Rect::new(r.x + PAD, r.y + PAD + HEAD + GAP, W, (r.height - 2. * PAD - HEAD - GAP).max(0.)) }
    fn fold_box(r: Rect) -> Rect { Rect::new(r.right() - PAD - 28., r.y + PAD, 28., 28.) }
    pub(super) fn hit(&self, r: Rect, x: f32, y: f32) -> Option<Action>
    {
        if self.body.foldable() && Self::fold_box(r).contains(x, y)
        {
            return Some(Action::Fold);
        }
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
            (body, Action::Fold) if body.foldable() => self.folded = !self.folded,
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
        list.push(DrawCommand::FillRoundRect { rect: Rect::new(r.x + (r.width - 36.) / 2., r.y + 28., 36., 4.), radius: 2., color: text.with_alpha(0.35) });
        if self.body.foldable()
        {
            let f = Self::fold_box(r);
            list.push(DrawCommand::Image { rect: Rect::new(f.x + 6., f.y + 6., 16., 16.), image: crate::native_ui::render::music_tile::collapse_icon(self.folded, text, dpi.scale()) });
        }
        match &self.body
        {
            Body::Music(m) => m.draw(list, b, self.folded, text, border, dpi, draft),
            Body::Plugin(s) => label(list, b, s, 13., text),
            Body::Weather { city, source, current, hours, days } =>
            {
                label(list, Rect::new(b.x, b.y, b.width, 22.), &format!("{city}  {current}"), 13., text);
                let mut y = b.y + 24.;
                for (i, h) in hours.iter().enumerate()
                {
                    let w = b.width / 6.;
                    label(list, Rect::new(b.x + i as f32 * w, y, w, 36.), h, 11., text);
                }
                if !hours.is_empty()
                {
                    y += 40.;
                }
                if !self.folded
                {
                    for d in days
                    {
                        label(list, Rect::new(b.x, y, b.width, 20.), d, 12., text);
                        y += 20.;
                    }
                }
                label(list, Rect::new(b.x, y, b.width, 20.), source, 11., muted);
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

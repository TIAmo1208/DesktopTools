//! 只供 --native-surface-island 的离线样本。使用与宿主一致的只读输入，不读取任何个人数据。
use super::{
    card_music::Music,
    cards::{Body, MessageRow},
    *,
};
use crate::{
    backend::features::collect::{CollectItem, CollectKind, CollectStorage},
    backend::features::notifications::IslandMessage,
    native_ui::render::music_tile::MusicView,
};
use chrono::TimeZone;
pub(super) fn injected(h: &Hover, p: &mut Painter) -> Result<Vec<IslandCard>>
{
    let now = chrono::Utc.with_ymd_and_hms(2026, 10, 1, 2, 52, 0).unwrap();
    // 非方形的本地两色像素样本用来检验 cover 裁剪；不打开真实媒体封面。
    let artwork = crate::native_ui::render::draw::ImageRef::new(std::sync::Arc::new(crate::backend::platform::windows::shell_image::ShellImage { width: 2, height: 1, bgra: vec![66, 58, 24, 255, 120, 144, 88, 255], data_url: String::new() }));
    let music = Music { lyric_width: 0., lyric_offset: 0., session: "fixture".into(), timeline_sample: None, range: None, view: MusicView { artwork: Some(artwork), has_session: h.input.music.session, title: h.input.music.title.clone().unwrap_or_default(), artist: "周杰伦".into(), source: "诊断播放器".into(), playback: if h.input.music.playing { "playing" } else { "paused" }.into(), enabled: [false, true, false], lyrics: ["上一句", "当前句", "下一句"].map(|s| (s.into(), None)).to_vec(), current_lyric: Some(1), ..Default::default() }, position_ms: Some(62000), duration_ms: Some(185000) };
    // 天气样本覆盖 6 小时（晴/多云/雨/雪/阴/未知码）与 7 天，用来检查轨道、图形与来源署名。
    let weather = serde_json::json!({
        "source":"diagnostic-forecast",
        "city":{"name":"南沙","tz":"Asia/Shanghai"},
        "current":{"temperature":{"value":26},"condition":{"text":"多云","code":"101"}},
        "hourly":{"hours":[
            {"forecastTime":"2026-10-01T11:00+08:00","temperature":{"value":27},"condition":{"code":"101","text":"多云"}},
            {"forecastTime":"2026-10-01T12:00+08:00","temperature":{"value":28},"condition":{"code":"100","text":"晴"}},
            {"forecastTime":"2026-10-01T13:00+08:00","temperature":{"value":27},"condition":{"code":"305","text":"小雨"}},
            {"forecastTime":"2026-10-01T14:00+08:00","temperature":{"value":24},"condition":{"code":"400","text":"小雪"}},
            {"forecastTime":"2026-10-01T15:00+08:00","temperature":{"value":23},"condition":{"code":"104","text":"阴"}},
            {"forecastTime":"2026-10-01T16:00+08:00","temperature":{"value":22},"condition":{"code":"9999","text":"未知"}}
        ]},
        "daily":{"days":[
            {"forecastStartTime":"2026-10-01T00:00+08:00","temperatureMin":{"value":22},"temperatureMax":{"value":28},"daytime":{"condition":{"text":"多云"}}},
            {"forecastStartTime":"2026-10-02T00:00+08:00","temperatureMin":{"value":21},"temperatureMax":{"value":27},"daytime":{"condition":{"text":"小雨"}}},
            {"forecastStartTime":"2026-10-03T00:00+08:00","temperatureMin":{"value":20},"temperatureMax":{"value":26},"daytime":{"condition":{"text":"晴"}}},
            {"forecastStartTime":"2026-10-04T00:00+08:00","temperatureMin":{"value":19},"temperatureMax":{"value":25},"daytime":{"condition":{"text":"小雪"}}},
            {"forecastStartTime":"2026-10-05T00:00+08:00","temperatureMin":{"value":18},"temperatureMax":{"value":24},"daytime":{"condition":{"text":"阴"}}},
            {"forecastStartTime":"2026-10-06T00:00+08:00","temperatureMin":{"value":17},"temperatureMax":{"value":23},"daytime":{"condition":{"text":"阵雨"}}},
            {"forecastStartTime":"2026-10-07T00:00+08:00","temperatureMin":{"value":16},"temperatureMax":{"value":22},"daytime":{"condition":{"text":"晴"}}}
        ]}
    });
    let items = [(CollectKind::Text, "诊断便笺", "这是只读示意文本"), (CollectKind::Image, "诊断图片", ""), (CollectKind::File, "诊断文件", "")].into_iter().enumerate().map(|(i, (kind, name, content))| (CollectItem { name: format!("sample-{i}"), kind, storage: if kind == CollectKind::Text { CollectStorage::Markdown } else { CollectStorage::Mapping }, display_name: name.into(), path: None, content: content.into(), created_unix_ms: 0, pinned: false, available: i != 2 }, None)).collect();
    let notices = h.notices.iter().enumerate().map(|(i, (source, body, _))| IslandMessage { id: (h.notices.len() - i) as u64, r#type: if i == 0 { "success" } else { "info" }.into(), content: body.into(), source: source.into(), loading: false, received_at_ms: (now.timestamp_millis() - 1000 * i as i64) as u64, progress: None, icon_url: None, app_user_model_id: None, external: false }).collect();
    let fonts = cards::IslandFonts::baseline();
    let mut measure = crate::native_ui::render::typography::TextMeasure::new(p);
    let messages = MessageRow::recent(notices, now.with_timezone(&chrono::Local), &mut measure, &fonts)?;
    Ok(vec![IslandCard::prepared("official.music-control", "音乐", Body::Music(music), false, &fonts, &mut measure)?, IslandCard::prepared("official.weather", "天气", Body::weather(&weather, now), false, &fonts, &mut measure)?, IslandCard::prepared("official.collect-box", "收集箱", Body::Collect { items, limit: 3 }, false, &fonts, &mut measure)?, IslandCard::prepared("official.island-messages", "消息通知", Body::Messages(messages), true, &fonts, &mut measure)?, IslandCard::prepared("fixture.plugin", "示例插件", Body::Plugin("只读插件摘要".into()), false, &fonts, &mut measure)?])
}

//! 只供 --native-surface-island 的离线样本。使用与宿主一致的只读输入，不读取任何个人数据。
use super::{
    card_music::Music,
    cards::{Body, MessageRow},
    *,
};
use crate::{
    backend::features::collect::{CollectItem, CollectKind},
    backend::features::notifications::IslandMessage,
    native_ui::render::music_tile::MusicView,
};
use chrono::TimeZone;
pub(super) fn injected(h: &Hover, p: &mut Painter) -> Result<Vec<IslandCard>>
{
    let now = chrono::Utc.with_ymd_and_hms(2026, 10, 1, 2, 52, 0).unwrap();
    // 非方形的本地两色像素样本用来检验 cover 裁剪；不打开真实媒体封面。
    let artwork = crate::native_ui::render::draw::ImageRef::new(std::sync::Arc::new(crate::backend::platform::windows::shell_image::ShellImage { width: 2, height: 1, bgra: vec![66, 58, 24, 255, 120, 144, 88, 255], data_url: String::new() }));
    let music = Music { session: "fixture".into(), timeline_sample: None, range: None, view: MusicView { artwork: Some(artwork), has_session: h.input.music.session, title: h.input.music.title.clone().unwrap_or_default(), artist: "周杰伦".into(), source: "诊断播放器".into(), playback: if h.input.music.playing { "playing" } else { "paused" }.into(), enabled: [false, true, false], lyrics: ["上一句", "当前句", "下一句"].map(|s| (s.into(), None)).to_vec(), current_lyric: Some(1), ..Default::default() }, position_ms: Some(62000), duration_ms: Some(185000) };
    let weather = serde_json::json!({"source":"诊断预报来源","city":{"name":"南沙","tz":"Asia/Shanghai"},"current":{"temperature":{"value":26},"condition":{"text":"多云"}},"hourly":{"hours":[{"forecastTime":"2026-10-01T11:00:00+08:00","temperature":{"value":27}}]},"daily":{"days":[{"forecastStartTime":"2026-10-01T00:00:00+08:00","temperatureMin":{"value":22},"temperatureMax":{"value":28},"daytime":{"condition":{"text":"多云"}}}]}});
    let items = [(CollectKind::Text, "诊断便笺", "这是只读示意文本"), (CollectKind::Image, "诊断图片", ""), (CollectKind::File, "诊断文件", "")].into_iter().enumerate().map(|(i, (kind, name, content))| (CollectItem { name: format!("sample-{i}"), kind, display_name: name.into(), path: None, content: content.into(), created_unix_ms: 0, pinned: false, available: i != 2 }, None)).collect();
    let notices = h.notices.iter().enumerate().map(|(i, (source, body, _))| IslandMessage { id: (h.notices.len() - i) as u64, r#type: if i == 0 { "success" } else { "info" }.into(), content: body.into(), source: source.into(), loading: false, received_at_ms: (now.timestamp_millis() - 1000 * i as i64) as u64, progress: None, icon_url: None, external: false }).collect();
    let messages = MessageRow::recent(notices, now.with_timezone(&chrono::Local), |s| p.measure(s, 12., 400, 304.))?;
    Ok(vec![IslandCard::prepared("official.music-control", "音乐", Body::Music(music), false), IslandCard::prepared("official.weather", "天气", Body::weather(&weather, now), false), IslandCard::prepared("official.collect-box", "收集箱", Body::Collect { items, limit: 3 }, false), IslandCard::prepared("official.island-messages", "消息通知", Body::Messages(messages), true), IslandCard::prepared("fixture.plugin", "示例插件", Body::Plugin("只读插件摘要".into()), false)])
}

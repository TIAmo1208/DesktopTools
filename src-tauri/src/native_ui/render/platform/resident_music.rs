//! 常驻音乐适配：复用媒体缓存与频谱采集者，输入线程只消费已完成的结果。
use super::super::{content::Content, draw::ImageRef, music_tile::MusicView, preview};
use crate::{
    contracts::{WorkspaceSnapshot, settings::ApplicationPreferences},
    backend::platform::windows::{audio, music},
};
use base64::{Engine, engine::general_purpose::STANDARD};
use serde_json::Value;
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
    time::Instant,
};
use tauri::{Listener, Manager};

/// 同一份场景只需要一个采集实例；折叠、隐藏和移除不再占用设备。
#[derive(Clone, Default, PartialEq)]
struct Config
{
    present: bool,
    lyrics: bool,
    spectrum: Option<(String, u8, u8)>,
}

enum Work
{
    Refresh,
    Devices,
    Configure(Config),
    Action(String, String),
    Collapse(String, bool),
    Exit,
}

#[derive(Default)]
struct Facts
{
    view: MusicView,
    session: String,
    starts: Vec<f64>,
    position: f64,
    duration: f64,
    advancing: bool,
}

/// 两种事件独立到达：曲目身份不一致时不能把上一首的歌词放进新会话。
fn project(snapshot: &Value, details: &Value, lyrics: bool) -> Facts
{
    let media = &snapshot["media"];
    let field = |key: &str| media[key].as_str().unwrap_or_default().to_string();
    let session = field("sessionId");
    let mut facts = Facts { view: MusicView { has_session: !session.is_empty(), title: field("title"), artist: field("artist"), source: field("source"), playback: field("playback"), enabled: ["canPrevious", "canPlayPause", "canNext"].map(|key| media[key].as_bool().unwrap_or(false)), ..Default::default() }, session, ..Default::default() };
    let timeline = &details["timeline"];
    if !facts.view.has_session || !["sessionId", "title", "artist"].iter().all(|key| timeline[*key] == media[*key])
    {
        return facts;
    }
    facts.position = timeline["positionMs"].as_f64().unwrap_or_default();
    facts.duration = timeline["durationMs"].as_f64().unwrap_or_default();
    facts.advancing = timeline["advancing"].as_bool() == Some(true) && facts.view.playback == "playing";
    if lyrics && let Some(lines) = details["lyrics"].as_array()
    {
        for line in lines
        {
            if let (Some(start), Some(text)) = (line["startMs"].as_f64(), line["text"].as_str())
            {
                facts.starts.push(start);
                facts.view.lyrics.push((text.to_string(), line["translation"].as_str().map(str::to_string)));
            }
        }
    }
    facts
}

/// 只接受媒体模块已经限长的 data URL，不对 URI 发请求。解码与缩略图复用相同的限制。
fn decode_art(url: &str) -> Option<ImageRef>
{
    let (_, data) = url.strip_prefix("data:image/")?.split_once(";base64,")?;
    if data.len() > (2 * 1024 * 1024usize).div_ceil(3) * 4
    {
        return None;
    }
    let bytes = STANDARD.decode(data).ok()?;
    let frame = preview::decode_reader(image::ImageReader::new(std::io::Cursor::new(bytes))).ok()?;
    Some(ImageRef::new(Arc::new(crate::backend::platform::windows::shell_image::ShellImage { width: frame.width as i32, height: frame.height as i32, bgra: frame.bgra, data_url: String::new() })))
}

/// 只认当前会话、当前能力和与回读状态匹配的动作；不能用按下时的旧状态重放。
fn resolve_action<'a>(control: &'a str, content: &Content) -> Option<(&'a str, &'a str)>
{
    let (action, session) = control.strip_prefix("music:")?.split_once(':')?;
    if session.is_empty() || session != content.music_session
    {
        return None;
    }
    let index = match action
    {
        "previous" => 0,
        "next" => 2,
        "pause" if content.music.playback == "playing" => 1,
        "play" if content.music.playback != "playing" => 1,
        _ => return None,
    };
    content.music.button_enabled(index).then_some((action, session))
}

fn warn(app: &tauri::AppHandle, message: String)
{
    use crate::backend::features::notifications::{ToastManager, ToastRequest};
    if let Some(manager) = app.try_state::<Arc<ToastManager>>()
    {
        let _ = manager.inner().publish(app, ToastRequest { r#type: "warning".into(), content: message, source: "desktop-music-control".into(), dedupe_key: None, loading: None, duration_ms: 4000, progress: None });
    }
}

/// 数据刷新与动作串行；只有设备/帧率等采集参数变化才重开设备。频谱帧走独立单槽，不排队。
struct Update
{
    facts: Facts,
    anchor: Instant,
    completed: bool,
}

pub(super) struct MusicRuntime
{
    app: tauri::AppHandle,
    events: Vec<tauri::EventId>,
    worker: Option<thread::JoinHandle<()>>,
    tx: mpsc::Sender<Work>,
    rx: mpsc::Receiver<Update>,
    bins: Arc<Mutex<Option<Vec<u8>>>>,
    config: Config,
    busy: bool,
    starts: Vec<f64>,
    anchor: Instant,
    position: f64,
    duration: f64,
    advancing: bool,
}

impl MusicRuntime
{
    pub(super) fn new(app: tauri::AppHandle) -> Self
    {
        let (tx, work) = mpsc::channel();
        let (result, rx) = mpsc::channel();
        let bins = Arc::new(Mutex::new(None));
        let pending = Arc::new(AtomicBool::new(false));
        let mut events = Vec::new();
        for name in [music::MUSIC_SESSION_CHANGED_EVENT, music::details::EVENT]
        {
            let tx = tx.clone();
            let pending = pending.clone();
            events.push(app.listen(name, move |_| {
                if !pending.swap(true, Ordering::AcqRel)
                {
                    let _ = tx.send(Work::Refresh);
                }
            }));
        }
        #[derive(serde::Deserialize)]
        struct Frame
        {
            bins: Vec<u8>,
        }
        let slot = bins.clone();
        events.push(app.listen(audio::SPECTRUM_EVENT, move |event| {
            if let Ok(frame) = serde_json::from_str::<Frame>(event.payload())
                && frame.bins.len() <= 64
            {
                *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(frame.bins);
            }
        }));
        let device_tx = tx.clone();
        events.push(app.listen(audio::DEVICES_EVENT, move |_| {
            let _ = device_tx.send(Work::Devices);
        }));
        let latest = bins.clone();
        let handle = app.clone();
        let worker = thread::spawn(move || {
            let mut config = Config::default();
            let (mut last_url, mut art) = (String::new(), None);
            let mut failed = false;
            let start = |(device, bars, fps): &(String, u8, u8)| {
                if let Err(error) = audio::start(handle.clone(), device.clone(), *bars, *fps)
                {
                    *latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(Vec::new());
                    crate::log_warn!("音乐频谱不可用：{error}");
                }
            };
            while let Ok(work) = work.recv()
            {
                let mut completed = false;
                match work
                {
                    Work::Exit => break,
                    Work::Configure(next) =>
                    {
                        if config.spectrum != next.spectrum
                        {
                            audio::watch_music(&handle, next.spectrum.is_some());
                            match &next.spectrum
                            {
                                Some(settings) => start(settings),
                                None => audio::stop(),
                            }
                            *latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(Vec::new());
                        }
                        config = next;
                    }
                    Work::Collapse(id, collapsed) =>
                    {
                        let command = crate::contracts::WorkspaceCommand::SetTileAppearance { target: crate::contracts::WorkspaceFocusTarget::Component { component_id: id }, change: crate::contracts::TileAppearanceChange::Collapsed(collapsed) };
                        let result = handle.state::<crate::backend::features::workspace::WorkspaceState>().apply_on_monitor(None, command).and_then(|next| crate::backend::commands::workspace::publish_workspace_snapshot(&handle, &next));
                        if let Err(error) = result
                        {
                            crate::log_warn!("音乐格折叠失败：{}", error.message);
                        }
                        continue;
                    }
                    Work::Devices =>
                    {
                        // 已有流由音频模块自行恢复；只对初次启动失败的场景按设备事件重试。
                        if let Some(settings) = &config.spectrum
                            && !audio::running()
                        {
                            start(settings);
                        }
                        continue;
                    }
                    Work::Refresh =>
                    {
                        pending.store(false, Ordering::Release);
                    }
                    Work::Action(action, id) =>
                    {
                        if let Err(error) = music::execute_action(&action, &id)
                        {
                            warn(&handle, error);
                        }
                        completed = true;
                    }
                }
                if !config.present && !completed
                {
                    continue;
                }
                let snapshot = music::snapshot().unwrap_or_default();
                let anchor = Instant::now();
                let mut facts = project(&snapshot, &music::details::snapshot(), config.lyrics);
                let url = snapshot["media"]["artworkUrl"].as_str().unwrap_or("");
                if url != last_url
                {
                    art = decode_art(url);
                    last_url = url.to_string();
                }
                facts.view.artwork = art.clone();
                if let Some(error) = snapshot["error"].as_str()
                {
                    if !failed
                    {
                        warn(&handle, error.into());
                    }
                    failed = true;
                }
                else
                {
                    failed = false;
                }
                if result.send(Update { facts, anchor, completed }).is_err()
                {
                    break;
                }
            }
            if config.spectrum.is_some()
            {
                audio::stop();
                audio::watch_music(&handle, false);
            }
        });
        Self { app, events, worker: Some(worker), tx, rx, bins, config: Default::default(), busy: false, starts: Vec::new(), anchor: Instant::now(), position: 0., duration: 0., advancing: false }
    }

    pub(super) fn configure(&mut self, scene: &WorkspaceSnapshot, p: &ApplicationPreferences)
    {
        let present = p.music_enabled && scene.components.iter().any(|c| c.component_id == "official.music-control" && !scene.tile_appearances.get(&format!("component:{}", c.instance_id)).is_some_and(|a| a.collapsed));
        let next = Config { present, lyrics: p.music_lyrics_enabled, spectrum: (present && p.music_spectrum_enabled).then(|| (p.music_spectrum_device.clone(), p.music_spectrum_bars, p.music_spectrum_fps)) };
        if self.config != next
        {
            self.config = next.clone();
            let _ = self.tx.send(Work::Configure(next));
        }
    }

    /// 按下与释放匹配后禁用三个按钮，命令只发一次，实际调用及错误通知均不在输入线程。
    pub(super) fn collapse(&self, instance: &str, collapsed: bool) { let _ = self.tx.send(Work::Collapse(instance.to_string(), collapsed)); }

    pub(super) fn execute(&mut self, control: &str, content: &mut Content) -> bool
    {
        let Some((action, session)) = resolve_action(control, content)
        else
        {
            return false;
        };
        if self.busy || self.tx.send(Work::Action(action.into(), session.into())).is_err()
        {
            return false;
        }
        self.busy = true;
        content.music.enabled = [false; 3];
        true
    }

    /// 歌词仅在跨过下一句时重绘，暂停后冻结；每轮只拿最新频谱，不重建命中图。
    pub(super) fn update(&mut self, content: &mut Content, bands: u8) -> bool
    {
        let mut dirty = false;
        for update in self.rx.try_iter()
        {
            if update.completed
            {
                self.busy = false;
            }
            let f = update.facts;
            self.starts = f.starts;
            self.anchor = update.anchor;
            self.position = f.position;
            self.duration = f.duration;
            self.advancing = f.advancing;
            let mut view = f.view;
            if self.busy
            {
                view.enabled = [false; 3];
            }
            view.bands = Some(bands.into());
            if content.music_session == f.session && view.playback == "playing"
            {
                view.bins = std::mem::take(&mut content.music.bins);
            }
            if content.music_session != f.session || content.music.title != view.title || content.music.artist != view.artist
            {
                content.music_song_key = format!("{}\0{}\0{}", f.session, view.title, view.artist);
            }
            content.music_session = f.session;
            content.music = view;
            dirty = true;
        }
        if !self.config.present
        {
            return false;
        }
        if let Ok(mut slot) = self.bins.try_lock()
            && let Some(mut bins) = slot.take()
            && self.config.spectrum.is_some()
            && content.music.playback == "playing"
        {
            if bins.iter().all(|&v| v == 0)
            {
                bins.clear();
            }
            if content.music.bins != bins
            {
                content.music.bins = bins;
                dirty = true;
            }
        }
        if !self.starts.is_empty()
        {
            let mut position = self.position + if self.advancing { self.anchor.elapsed().as_secs_f64() * 1000. } else { 0. };
            if self.duration > 0.
            {
                position = position.min(self.duration);
            }
            let index = self.starts.partition_point(|start| *start <= position).checked_sub(1);
            if index != content.music.current_lyric
            {
                content.music.current_lyric = index;
                dirty = true;
            }
        }
        dirty
    }
}

impl Drop for MusicRuntime
{
    fn drop(&mut self)
    {
        for event in self.events.drain(..)
        {
            self.app.unlisten(event);
        }
        let _ = self.tx.send(Work::Exit);
        // 拓扑重启之前确保旧采集者已经释放，不能迟到停掉下一轮采集者。
        if let Some(worker) = self.worker.take()
        {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests
{
    use super::*;
    /// 软件链：共享缓存回读 → 内容/能力 → 布局命中 → 动作解释；不连接或改变真实播放器。
    #[test]
    fn music_click_tracks_readback_and_rejects_stale_session()
    {
        use crate::native_ui::render::{
            geometry::{DpiScale, HostGeometry, PixelRect},
            workspace_scene::music_control_at,
        };
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({"schemaVersion":1,"revision":1,"fences":[],"unclassifiedItems":[],"components":[{"instanceId":"tile","componentId":"official.music-control","monitorId":"A","bounds":{"left":0,"top":0,"width":420,"height":200},"stateVersion":1,"state":{}}]})).unwrap();
        let p = ApplicationPreferences { music_enabled: true, music_spectrum_enabled: true, ..Default::default() };
        let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
        let mut content = Content::default();
        let apply = |content: &mut Content, id: &str, playback: &str| {
            let snapshot = serde_json::json!({"media":{"sessionId":id,"playback":playback,"canPrevious":true,"canNext":false,"canPlayPause":true}});
            let facts = project(&snapshot, &Value::Null, true);
            content.music = facts.view;
            content.music_session = facts.session;
        };
        let area = crate::native_ui::render::workspace_scene::component_content_box(&scene, &p, "A", g, "tile").unwrap();
        let hit = |c: &Content, x: f32, y: f32| music_control_at(&scene, &p, g, "tile", c, (x, y), Some(c.music_layout("tile", area, &p).buttons));
        assert!(hit(&content, 260., 162.).is_none());
        apply(&mut content, "S1", "playing");
        assert_eq!(hit(&content, 175., 161.).as_deref(), Some("music:previous:S1"));
        assert!(hit(&content, 175., 185.).is_none(), "底边在框外");
        assert!(hit(&content, 250., 162.).is_none(), "按钮间隙不可点击");
        assert!(hit(&content, 350., 162.).is_none(), "禁用下一首");
        let down = hit(&content, 260., 162.).unwrap();
        assert_eq!(resolve_action(&down, &content), Some(("pause", "S1")));
        apply(&mut content, "S1", "paused");
        assert_eq!(resolve_action(&down, &content), None);
        let down = hit(&content, 260., 162.).unwrap();
        assert_eq!(resolve_action(&down, &content), Some(("play", "S1")));
        apply(&mut content, "S2", "paused");
        assert_ne!(hit(&content, 260., 162.), Some(down.clone()));
        assert_eq!(resolve_action(&down, &content), None);
    }
    #[test]
    fn music_cover_decodes_real_png_and_handles_missing_media()
    {
        let mut encoded = std::io::Cursor::new(Vec::new());
        let rgba = image::RgbaImage::from_pixel(2, 1, image::Rgba([255, 0, 0, 128]));
        image::DynamicImage::ImageRgba8(rgba).write_to(&mut encoded, image::ImageFormat::Png).unwrap();
        let url = format!("data:image/png;base64,{}", STANDARD.encode(encoded.into_inner()));
        let image = decode_art(&url).expect("受限解码的真实 PNG 数据");
        assert_eq!((image.width(), image.height()), (2, 1));
        assert_eq!(image.pixels(), &[0, 0, 128, 128, 0, 0, 128, 128]);
        assert!(decode_art("").is_none());
        assert!(decode_art("data:image/png;base64,AAAA").is_none());
        assert!(decode_art("https://example.invalid/cover.png").is_none());
        let empty = project(&serde_json::json!({"media":null}), &serde_json::json!({"timeline":null,"lyrics":[]}), true);
        assert!(!empty.view.has_session);
        assert_eq!(empty.view.enabled, [false; 3]);
        assert!(empty.view.artwork.is_none());
    }

    #[test]
    fn music_mismatched_timeline_never_shows_previous_song()
    {
        let snapshot = serde_json::json!({"media":{"sessionId":"a", "title":"新", "artist":"A", "playback":"playing", "canPlayPause":true}});
        let mut details = serde_json::json!({"timeline":{"sessionId":"a","title":"旧","artist":"A","positionMs":1000,"advancing":true}, "lyrics":[{"startMs":500,"text":"词"}]});
        let old = project(&snapshot, &details, true);
        assert!(old.starts.is_empty());
        assert_eq!(old.view.enabled, [false, true, false]);
        details["timeline"]["title"] = "新".into();
        assert_eq!(project(&snapshot, &details, true).starts, vec![500.]);
        assert!(project(&snapshot, &details, false).starts.is_empty());
    }
}

//! 原生浮岛的数据投影桥：只读取既有权威状态，把事件流拟合成重投影信号。
//!
//! 本模块不拥有业务状态、不启动轮询，也不触碰窗口生命周期。频谱是唯一的帧流输入，
//! 直接随既有事件交给渲染运行时；其余事件只要求重新读取本模块的单向投影。

use std::{sync::Arc, time::{Duration, Instant}};

use serde_json::Value;
use tauri::{AppHandle, Manager};

use crate::{
    backend::features::collect::{CollectItem, CollectKind},
    contracts::{ComponentLoadStatus, IslandPluginMessage, settings::ApplicationPreferences},
    backend::features::notifications::{IslandMessage, ToastManager},
    native_ui::render::{draw::ImageRef, music_tile::MusicView},
};
use super::island::{NoticeGlyph, notice_glyph};

/// 会改变浮岛只读输入的既有事件。调用方只订阅这些事件，不另开定时轮询。
pub(crate) const SOURCE_EVENTS: &[&str] = &[
    "preferences-changed",
    crate::contracts::COMPONENT_RUNTIME_SNAPSHOT_CHANGED_EVENT,
    "island-messages-changed",
    crate::backend::platform::windows::music::MUSIC_SESSION_CHANGED_EVENT,
    crate::backend::platform::windows::music::details::EVENT,
    crate::backend::platform::windows::audio::SPECTRUM_EVENT,
    crate::backend::platform::windows::audio::DEVICES_EVENT,
    "weather-configuration-changed", // 预报数据走可信原生通道，不因网页广播再次读盘。
    "collect-items-changed",
    crate::contracts::ISLAND_PLUGIN_MESSAGE_EVENT,
    crate::contracts::PLUGIN_SETTINGS_CHANGED_EVENT,
];

/// 事件对投影的最小影响。频谱帧不写第二份业务缓存，直接进入下一帧；其它事件重读权威状态。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum SourceEvent
{
    Refresh,
    Spectrum(Vec<u8>),
    PluginMessage(IslandPluginMessage),
}

/// 把现有事件载荷收敛成渲染输入。未知事件不属于本桥。
pub(crate) fn source_event(name: &str, payload: &str) -> Option<SourceEvent>
{
    if name == crate::backend::platform::windows::audio::SPECTRUM_EVENT
    {
        let bins = serde_json::from_str::<Value>(payload).ok()?.get("bins")?.as_array()?.iter().map(|value| value.as_u64().and_then(|value| u8::try_from(value).ok())).collect::<Option<Vec<_>>>()?;
        return (bins.len() <= 64).then_some(SourceEvent::Spectrum(bins));
    }
    if name == crate::contracts::ISLAND_PLUGIN_MESSAGE_EVENT
    {
        return serde_json::from_str(payload).ok().map(SourceEvent::PluginMessage);
    }
    SOURCE_EVENTS.contains(&name).then_some(SourceEvent::Refresh)
}

/// 原生 Toast 与插件本地条目的统一锚点输入；展开消息卡仍只读取 `IslandProjection.messages`。
///
/// 正文与图形取同一份“最新条目”比较，调用方不必再排一次序。
pub(crate) struct MessageAnchor
{
    /// 内容单元：计数与仍可显示的正文。
    pub input: crate::native_ui::render::island_content::MessageInput,
    /// 最新条目的三档图形：应用 Logo → 类型图形 → 铃铛。
    pub glyph: NoticeGlyph,
}

impl Default for MessageAnchor
{
    fn default() -> Self { Self { input: Default::default(), glyph: NoticeGlyph::Bell } }
}

/// 最新条目：正文与图形都从它取，避免两处各写一套排序。
#[derive(Clone, Copy)]
enum Latest<'a>
{
    Native(&'a IslandMessage),
    Plugin(&'a super::island_messages::PluginNotice),
}

pub(crate) fn message_anchor(native: &[IslandMessage], plugin: &[super::island_messages::PluginNotice], now_ms: u64, reading: bool) -> MessageAnchor
{
    let native = native
        .iter()
        .filter(|message| reading || native_notice_alive(message, now_ms))
        .collect::<Vec<_>>();
    let latest_native = native.iter().max_by_key(|message| (message.received_at_ms, message.id)).copied();
    let latest_plugin = plugin.first();
    let latest = match (latest_native, latest_plugin)
    {
        (Some(native), Some(plugin)) if plugin.received_at_ms >= native.received_at_ms => Some(Latest::Plugin(plugin)),
        (Some(native), _) => Some(Latest::Native(native)),
        (None, Some(plugin)) => Some(Latest::Plugin(plugin)),
        (None, None) => None,
    };
    let text = latest
        .and_then(|latest| match latest
        {
            Latest::Native(message) => (now_ms < message.received_at_ms.saturating_add(super::island_messages::CONTENT_MS)).then_some(message.content.as_str()),
            Latest::Plugin(notice) => notice.content_visible.then_some(notice.text.as_str()),
        })
        .filter(|text| !text.is_empty())
        .map(str::to_string);
    // 胶囊锚点保留分档（Logo → 加载 → 类型 → 铃铛）；hover 面板里的锚点由绘制侧固定成铃铛。
    let glyph = match latest
    {
        Some(Latest::Native(message)) => notice_glyph(&message.r#type, message.icon_url.as_deref(), message.loading),
        Some(Latest::Plugin(notice)) => notice_glyph(notice_type(notice.tone), None, false),
        None => NoticeGlyph::Bell,
    };
    MessageAnchor { input: crate::native_ui::render::island_content::MessageInput { count: native.len().saturating_add(plugin.len()).min(u32::MAX as usize) as u32, text }, glyph }
}

/// 插件语气对应的消息类型；锚点图形与展开消息行共用，不各写一套映射。
pub(crate) fn notice_type(tone: super::island_messages::NoticeTone) -> &'static str
{
    use super::island_messages::NoticeTone;
    match tone
    {
        NoticeTone::Done => "success",
        NoticeTone::Error => "error",
        NoticeTone::Waiting => "warning",
        NoticeTone::Info => "info",
    }
}

fn native_notice_alive(message: &IslandMessage, now_ms: u64) -> bool
{
    let active_loading = message.loading && message.progress.is_some_and(|progress| progress.is_finite() && (0.0..1.0).contains(&progress));
    message.r#type == "error" || active_loading || now_ms < message.received_at_ms.saturating_add(super::island_messages::CONTENT_MS.max(super::island_messages::ANCHOR_MS))
}

/// 一次完整且无副作用的浮岛输入；卡片顺序与收起态已经按偏好解析。
#[derive(Clone, Debug)]
pub(crate) struct IslandProjection
{
    pub preferences: ApplicationPreferences,
    pub cards: Vec<CardProjection>,
    pub music: MusicProjection,
    pub messages: Vec<IslandMessage>,
}

/// 展开卡片的只读投影。
#[derive(Clone, Debug)]
pub(crate) struct CardProjection
{
    pub id: String,
    pub title: String,
    pub collapsed: bool,
    pub body: CardBody,
}

/// 卡片正文只保留现有业务事实，不在桥内派生绘制几何。
#[derive(Clone, Debug)]
pub(crate) enum CardBody
{
    Music,
    Weather(Value),
    Collect
    {
        items: Vec<(CollectItem, Option<ImageRef>)>,
        collapsed_count: usize,
    },
    Messages,
    Plugin(PluginSummary),
}

/// 插件卡在原生自绘树完全接入前的既定降级：清单名称 + 可选一行摘要。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PluginSummary
{
    pub component_id: String,
    pub instance_id: String,
    pub name: String,
    pub summary: String,
    /// 组件实例状态里的既有摘要；None 表示从未声明，回落 `summary`。
    pub declared_summary: Option<super::island_messages::PluginSummaryState>,
    pub ready: bool,
}

/// 插件常驻锚点；显式隐藏的插件不出现在此表，卡片本身仍保留。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PluginAnchor
{
    pub component_id: String,
    pub text: String,
    pub status: Option<String>,
    pub uri: Option<String>,
}

/// 摘要取组件实例自己的声明（各板块内部实现）；从未声明时回落清单名称。
pub(crate) fn plugin_anchors(projection: &IslandProjection) -> Vec<PluginAnchor>
{
    projection
        .cards
        .iter()
        .filter_map(|card| {
            let CardBody::Plugin(plugin) = &card.body else { return None };
            match plugin.declared_summary.as_ref()
            {
                Some(super::island_messages::PluginSummaryState::Hidden) => None,
                Some(super::island_messages::PluginSummaryState::Visible { text, status, uri }) => Some(PluginAnchor { component_id: plugin.component_id.clone(), text: text.clone(), status: status.clone(), uri: uri.clone() }),
                None => Some(PluginAnchor { component_id: plugin.component_id.clone(), text: plugin.summary.clone(), status: None, uri: None }),
            }
        })
        .collect()
}

/// 媒体会话、时间轴、歌词与动作能力的同代投影；频谱由 `SourceEvent::Spectrum` 补入。
#[derive(Clone, Debug, Default)]
pub(crate) struct MusicProjection
{
    pub session_id: String,
    pub view: MusicView,
    pub position_ms: Option<u64>,
    pub duration_ms: Option<u64>,
    /// 系统时间轴样本标识，直接取 `lastUpdatedTimeTicks`；不使用本次读取的墙钟时间推断。
    pub timeline_sample: Option<u64>,
    pub lyric_span: Option<(u64, u64)>,
    pub can_seek: bool,
    pub seek_min_ms: Option<u64>,
    pub seek_max_ms: Option<u64>,
    /// 锚点圆专用的圆形封面；方形封面临时不可直接圆裁，所以按 URL 单独烘一份带蒙版的位图。
    pub anchor_artwork: Option<crate::native_ui::render::draw::ImageRef>,
}

/// 浮岛回传的动作端口。执行前仍由既有业务模块按当前事实复核身份与能力。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum IslandAction
{
    MusicTransport
    {
        action: String,
        session_id: String,
    },
    SeekMusic
    {
        session_id: String,
        position_ms: u64,
    },
    DismissMessage(u64),
    OpenCollect(String),
    OpenPluginUri
    {
        component_id: String,
        uri: String,
    },
}

/// 插件是否启用：停用名单与 `visible_island_instances` 同一判定（大小写不敏感）。
fn plugin_enabled(preferences: &ApplicationPreferences, component_id: &str) -> bool
{
    !preferences.disabled_plugins.iter().any(|disabled| disabled.eq_ignore_ascii_case(component_id))
}

/// 单向读取正式浮岛投影；失败不产生半份缓存，由调用方保留上一帧或显示失败态。
pub(crate) fn project(app: &AppHandle) -> Result<IslandProjection, String>
{
    let preferences = app.state::<crate::preferences::SettingsState>().preferences()?;
    let (instances, runtime) = app.state::<crate::backend::features::component_runtime::ComponentRuntimeState>().island_snapshot(&preferences.island_card_order).map_err(|error| error.message)?;
    let messages = app.try_state::<Arc<ToastManager>>().map(|manager| manager.inner().island_messages()).unwrap_or_default();
    let music = project_music();
    let collect = preferences.island_card_order.iter().any(|id| id == "official.collect-box").then(|| project_collect(app, preferences.island_collect_collapsed_count as usize)).transpose()?;
    let weather = preferences.island_card_order.iter().any(|id| id == "official.weather").then(|| project_weather(app, &preferences).unwrap_or_else(|| serde_json::json!({})));

    let mut manifests = runtime.manifests.into_iter().map(|manifest| (manifest.id.clone(), manifest)).collect::<std::collections::HashMap<_, _>>();
    let registrations = runtime.instances.into_iter().map(|registration| (registration.instance_id.clone(), registration)).collect::<std::collections::HashMap<_, _>>();
    // 停用的插件立即退出浮岛卡片来源：桌面格子按停用名单隐藏，浮岛也必须同源，不能只刷桌面。
    let instances = instances
        .into_iter()
        .filter(|instance| plugin_enabled(&preferences, &instance.component_id))
        .map(|instance| (instance.component_id.clone(), instance))
        .collect::<std::collections::HashMap<_, _>>();
    let mut cards = Vec::new();
    for id in &preferences.island_card_order
    {
        let body = match id.as_str()
        {
            "official.music-control" => Some(CardBody::Music),
            "official.weather" => weather.clone().map(CardBody::Weather),
            "official.collect-box" => collect.clone().map(|(items, collapsed_count)| CardBody::Collect { items, collapsed_count }),
            "official.island-messages" if preferences.island_message_card_visible => Some(CardBody::Messages),
            _ if id.starts_with("plugin.") => match (instances.get(id), manifests.remove(id))
            {
                (Some(instance), Some(manifest)) =>
                {
                    let registration = registrations.get(&instance.instance_id);
                    let declared_summary = plugin_summary_state(&instance.state);
                    let summary = match &declared_summary
                    {
                        Some(super::island_messages::PluginSummaryState::Visible { text, .. }) => text.clone(),
                        _ => manifest.name.clone(),
                    };
                    Some(CardBody::Plugin(PluginSummary { component_id: id.clone(), instance_id: instance.instance_id.clone(), name: manifest.name, summary, declared_summary, ready: registration.is_some_and(|value| value.status == ComponentLoadStatus::Ready) }))
                }
                _ => None,
            },
            _ => None,
        };
        if let Some(body) = body
        {
            let title = match &body
            {
                CardBody::Music => "音乐".to_string(),
                CardBody::Weather(_) => "天气".to_string(),
                CardBody::Collect { .. } => "收集箱".to_string(),
                CardBody::Messages => "消息通知".to_string(),
                CardBody::Plugin(plugin) => plugin.name.clone(),
            };
            cards.push(CardProjection { id: id.clone(), title, collapsed: card_collapsed(&preferences, id), body });
        }
    }
    Ok(IslandProjection { preferences, cards, music, messages })
}

/// 统一消息关闭端口：原生身份走 Toast 离场，本地身份只撤下浮岛条目。
pub(crate) fn dismiss_notice(app: &AppHandle, local: &mut super::island_messages::IslandMessages, key: &str) -> Result<bool, String>
{
    if let Some(id) = key.strip_prefix("native:").and_then(|value| value.parse::<u64>().ok())
    {
        execute(app, IslandAction::DismissMessage(id))?;
        return Ok(true);
    }
    Ok(local.dismiss(key))
}

/// 插件消息导航在存储与动作入口各校验一次；关闭或只读条目不产生动作。
pub(crate) fn open_notice(app: &AppHandle, local: &super::island_messages::IslandMessages, key: &str) -> Result<bool, String>
{
    let Some((component_id, uri)) = local.navigation(key)
    else
    {
        return Ok(false);
    };
    execute(app, IslandAction::OpenPluginUri { component_id: component_id.to_string(), uri: uri.to_string() })?;
    Ok(true)
}

/// 按稳定消息 id 取系统通知的 AUMID 并启动来源应用；条目消失、没有 AUMID 都明确失败。
///
/// 失败只记录来源显示名与原因，不写正文、AUMID 或猜测的 URI；原生内部消息没有 AUMID，永远不进入这里。
pub(crate) fn activate_notice(app: &AppHandle, id: u64) -> Result<(), String>
{
    let manager = app.try_state::<Arc<ToastManager>>().ok_or("消息状态尚未初始化")?;
    let messages = manager.inner().island_messages();
    let result = activate_notice_with(&messages, id, &crate::backend::features::notifications::activation::activate);
    if let Err(error) = &result
    {
        let source = messages.iter().find(|message| message.id == id).map_or("未知来源".to_string(), |message| message.source.clone());
        crate::log_warn!("系统通知：启动来源应用失败，来源={source}，错误={error}"); // 不写正文或 AUMID。
        // 第三方只能把应用拉起来，没有接口定位到具体会话；失败时必须告诉用户，不能点了没反应。
        if let Some(state) = app.try_state::<Arc<ToastManager>>()
        {
            let text = if messages.iter().any(|message| message.id == id && message.app_user_model_id.is_none())
            {
                format!("{source} 没有注册可激活的应用身份，无法打开")
            }
            else
            {
                format!("无法打开 {source}：可能未安装、未注册或被系统拒绝")
            };
            let _ = state.inner().publish(app, crate::backend::features::notifications::ToastRequest { r#type: "warning".into(), content: text, source: "desktop-island".into(), dedupe_key: None, loading: None, duration_ms: 5_000, progress: None });
        }
    }
    else
    {
        // 点过就等于看过：只移除被触发的这一条，其余消息保持原样。
        let _ = manager.inner().dismiss(app, id);
    }
    result
}

/// 纯选择逻辑：按稳定 id 找系统通知条目，用它的 AUMID 调用注入的激活入口；单测不真的启动应用。
fn activate_notice_with(messages: &[IslandMessage], id: u64, activate: &dyn Fn(&str) -> Result<(), String>) -> Result<(), String>
{
    let message = messages.iter().find(|message| message.id == id && message.external).ok_or("系统通知条目已不在当前投影")?;
    let aumid = message.app_user_model_id.as_deref().ok_or("该通知没有可激活的来源应用 AUMID")?;
    activate(aumid)
}

/// 动作只转交既有业务入口；不会乐观修改投影或建立第二份队列。
pub(crate) fn execute(app: &AppHandle, action: IslandAction) -> Result<(), String>
{
    match action
    {
        IslandAction::MusicTransport { action, session_id } => crate::backend::platform::windows::music::execute_action(&action, &session_id),
        IslandAction::SeekMusic { session_id, position_ms } => crate::backend::platform::windows::music::execute_seek(&session_id, position_ms),
        IslandAction::DismissMessage(id) =>
        {
            let manager = app.try_state::<Arc<ToastManager>>().ok_or("消息状态尚未初始化")?;
            manager.inner().dismiss(app, id)
        }
        IslandAction::OpenCollect(name) => crate::backend::commands::collect::execute_open_collect_item(app, name),
        IslandAction::OpenPluginUri { component_id, uri } =>
        {
            let settings = app.state::<crate::preferences::SettingsState>();
            let preferences = settings.preferences()?;
            let instance = app
                .state::<crate::backend::features::component_runtime::ComponentRuntimeState>()
                .visible_island_instances(&preferences)
                .into_iter()
                .find(|instance| instance.component_id == component_id)
                .ok_or("浮岛插件实例不可用")?;
            crate::backend::commands::plugin::execute_open_uri(
                &app.state::<crate::backend::features::component_runtime::ComponentRuntimeState>(),
                &app.state::<crate::backend::features::workspace::WorkspaceState>(),
                &settings,
                instance.instance_id,
                uri,
            )
            .map_err(|error| error.message)
        }
    }
}

/// 音乐主快照与第二事实只有身份完全一致时合并，避免把上一首歌词投给新会话。
pub(super) fn project_music() -> MusicProjection
{
    let snapshot = crate::backend::platform::windows::music::snapshot().unwrap_or_default();
    let media = &snapshot["media"];
    let (session_id, view) = crate::native_ui::render::music_tile::view_from_snapshot(media);
    let mut result = MusicProjection {
        view: MusicView { bins: crate::backend::platform::windows::audio::spectrum_snapshot(), ..view },
        session_id,
        can_seek: media["canSeek"].as_bool().unwrap_or(false),
        seek_min_ms: finite_ms(&media["seekMinMs"]),
        seek_max_ms: finite_ms(&media["seekMaxMs"]),
        ..Default::default()
    };
    let details = crate::backend::platform::windows::music::details::snapshot();
    let timeline = &details["timeline"];
    let same_track = result.view.has_session && crate::native_ui::render::music_tile::timeline_matches_track(media, timeline);
    if same_track
    {
        result.position_ms = finite_ms(&timeline["positionMs"]);
        result.duration_ms = finite_ms(&timeline["durationMs"]);
        result.timeline_sample = timeline["lastUpdatedTimeTicks"].as_str().and_then(|value| value.parse().ok());
        if let Some(lines) = details["lyrics"].as_array()
        {
            let position = result.position_ms.unwrap_or_default();
            for line in lines
            {
                let (Some(start), Some(text)) = (finite_ms(&line["startMs"]), line["text"].as_str()) else { continue };
                if start <= position
                {
                    result.view.current_lyric = Some(result.view.lyrics.len());
                    result.lyric_span = Some((start, result.duration_ms.unwrap_or(start)));
                }
                else if let Some((begin, end)) = &mut result.lyric_span { *end = if *end <= *begin { start } else { (*end).min(start) }; }
                result.view.lyrics.push((text.to_string(), line["translation"].as_str().map(str::to_string)));
            }
        }
    }
    result.view.artwork = cover_art(media["artworkUrl"].as_str().unwrap_or_default());
    result.anchor_artwork = anchor_art(media["artworkUrl"].as_str().unwrap_or_default());
    result
}

/// 封面按 URL 缓存：同一张只解码一次，切歌才重新解码；解码入口与桌面音乐格子共用。
///
/// 此前投影从不给 `artwork` 赋值，浮岛音乐卡因此永远走占位块，而桌面格子有封面。
fn cover_art(url: &str) -> Option<crate::native_ui::render::draw::ImageRef>
{
    static CACHE: std::sync::Mutex<Option<(String, Option<crate::native_ui::render::draw::ImageRef>)>> = std::sync::Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
    if let Some((cached, image)) = cache.as_ref()
        && cached == url
    {
        return image.clone();
    }
    let image = (!url.is_empty()).then(|| crate::native_ui::render::music_tile::decode_artwork(url)).flatten();
    *cache = Some((url.to_string(), image.clone()));
    image
}

/// 锚点圆用的圆形封面：按 URL 缓存，切歌才重新做一次蒙版。
fn anchor_art(url: &str) -> Option<crate::native_ui::render::draw::ImageRef>
{
    static CACHE: std::sync::Mutex<Option<(String, Option<crate::native_ui::render::draw::ImageRef>)>> = std::sync::Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
    if let Some((cached, image)) = cache.as_ref()
        && cached == url
    {
        return image.clone();
    }
    let image = (!url.is_empty()).then(|| crate::native_ui::render::music_tile::decode_artwork_circle(url)).flatten();
    *cache = Some((url.to_string(), image.clone()));
    image
}

fn finite_ms(value: &Value) -> Option<u64>
{
    let value = value.as_f64()?;
    (value.is_finite() && value >= 0.0 && value <= u64::MAX as f64).then_some(value.round() as u64)
}

impl IslandProjection {
    /// 接受可信后台直接投递的预报，不重读缓存；换绑、移除或重复提交均不重画。
    pub(super) fn apply_weather_event(&mut self, forecast:&Value)->Option<&Value> {
        use crate::backend::features::weather::{City,Source,validate_city_for_source};
        let source:Source=serde_json::from_value(forecast["source"].clone()).ok()?;
        let p=&self.preferences;
        if !p.island_enabled || source.key()!=p.island_weather_source || forecast.pointer("/city/id").and_then(Value::as_str)!=Some(p.island_weather_city_id.as_str()) {return None;}
        let city:City=serde_json::from_value(forecast["city"].clone()).ok()?;validate_city_for_source(source,&city).ok()?;
        let card=self.cards.iter_mut().find(|card|card.id=="official.weather")?;
        let CardBody::Weather(current)=&mut card.body else{return None;};if current==forecast{return None;}
        current.clone_from(forecast);Some(current)
    }
}

pub(super) fn project_weather(app: &AppHandle, preferences: &ApplicationPreferences) -> Option<Value>
{
    if preferences.island_weather_source.is_empty() || preferences.island_weather_city_id.is_empty()
    {
        return None;
    }
    let source = serde_json::from_value(Value::String(preferences.island_weather_source.clone())).ok()?;
    app.state::<crate::backend::features::weather::WeatherState>().forecast_for_city(source, &preferences.island_weather_city_id).ok()
}

pub(super) fn project_collect(app: &AppHandle, collapsed_count: usize) -> Result<(Vec<(CollectItem, Option<ImageRef>)>, usize), String>
{
    let settings = app.state::<crate::preferences::SettingsState>();
    let config = crate::preferences::resolve_config_directory(&settings.preferences()?.config_directory)?;
    let mut items = crate::backend::features::collect::list_existing(&config).map_err(|error| format!("读取收集项失败：{error}"))?;
    items.truncate(50);
    let images = app.state::<crate::backend::platform::shell::DesktopItemState>();
    let deadline = Instant::now() + Duration::from_secs(2); // 首屏全部缩略图共用一条有界等待，不按条目叠加超时。
    // 先为全部图片排队（同一底层加载表的去重后台任务），再在后台读取线程等待；
    // 一张慢图只消耗自己的等待，不阻止后续图片的本地回退任务先完成并被缓存。
    let mut projected: Vec<(CollectItem, Option<ImageRef>)> = items
        .into_iter()
        .map(|item| {
            let thumbnail = if item.kind == CollectKind::Image && item.available
            {
                item.path.as_deref().and_then(|path| super::content::collect_thumbnail_lookup(&images.images, path, super::content::COLLECT_THUMB_PIXELS))
            }
            else
            {
                None
            };
            (item, thumbnail)
        })
        .collect();
    for (item, thumbnail) in &mut projected
    {
        if item.kind == CollectKind::Image && item.available && thumbnail.is_none()
            && let Some(path) = item.path.as_deref()
        {
            *thumbnail = super::content::collect_thumbnail(&images.images, path, deadline);
        }
    }
    Ok((projected, collapsed_count.clamp(1, 10)))
}

fn plugin_summary_state(state: &Value) -> Option<super::island_messages::PluginSummaryState>
{
    let value = state.get("islandSnapshot").or_else(|| state.get("islandSummary"))?;
    let text = if value.is_null() { None } else { value.as_str().or_else(|| value.get("text").and_then(Value::as_str)) };
    let text = text.map(|text| text.chars().map(|character| if character.is_control() { ' ' } else { character }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" "));
    let Some(text) = text.filter(|text| !text.is_empty())
    else
    {
        return Some(super::island_messages::PluginSummaryState::Hidden);
    };
    let text = text.chars().take(40).collect();
    let status = value.get("status").and_then(Value::as_str).map(str::to_string);
    let uri = value
        .pointer("/navigation/uri")
        .and_then(Value::as_str)
        .or_else(|| value.get("uri").and_then(Value::as_str))
        .and_then(|uri| {
            let uri = uri.trim();
            let scheme = uri.split_once(':')?.0;
            (!uri.is_empty() && uri.chars().count() <= 512 && !uri.chars().any(char::is_control) && (scheme.eq_ignore_ascii_case("dsh") || scheme.eq_ignore_ascii_case("https"))).then(|| uri.to_string())
        });
    Some(super::island_messages::PluginSummaryState::Visible { text, status, uri })
}

pub(super) fn card_collapsed(preferences: &ApplicationPreferences, id: &str) -> bool
{
    let default = preferences.island_card_default_collapsed.get(id).copied().unwrap_or_else(|| match id
    {
        "official.collect-box" => preferences.island_collect_collapsed_default,
        "official.island-messages" => true,
        _ => false,
    });
    if preferences.island_card_collapse_memory.get(id) == Some(&false)
    {
        default
    }
    else
    {
        preferences.island_card_collapsed.get(id).copied().unwrap_or(default)
    }
}

#[cfg(test)]
mod tests
{
    use super::*;

    #[test]
    fn island_adopts_matching_weather_once_without_reread() {
        let prefs=ApplicationPreferences{island_enabled:true,island_weather_source:"foreca".into(),island_weather_city_id:"A".into(),..Default::default()};
        let mut projection=IslandProjection{preferences:prefs,cards:vec![CardProjection{id:"official.weather".into(),title:"天气".into(),collapsed:false,body:CardBody::Weather(Value::Null)}],music:Default::default(),messages:vec![]};
        let mut value=serde_json::json!({"source":"foreca","city":{"id":"A","name":"样本","adm1":"","adm2":"","country":"","lat":"0","lon":"0","tz":"UTC","fxLink":""},"current":{"temperature":{"value":8}}});
        assert_eq!(projection.apply_weather_event(&value),Some(&value));assert!(projection.apply_weather_event(&value).is_none());
        projection.preferences.island_weather_city_id="B".into();assert!(projection.apply_weather_event(&value).is_none());
        value["city"]["id"]=serde_json::json!("B");value.as_object_mut().unwrap().remove("current");value["moduleErrors"]=serde_json::json!({"current":"离线"});
        let accepted=projection.apply_weather_event(&value).unwrap();assert!(accepted.get("current").is_none());assert_eq!(accepted["moduleErrors"]["current"],"离线");
        projection.cards.clear();assert!(projection.apply_weather_event(&value).is_none());
    }

    #[test]
    fn source_events_refresh_except_for_bounded_spectrum_frames()
    {
        assert_eq!(source_event("collect-items-changed", "null"), Some(SourceEvent::Refresh));
        assert!(!SOURCE_EVENTS.contains(&"weather-forecast-changed"));
        assert_eq!(source_event("weather-forecast-changed", "{}"), None);
        assert_eq!(source_event("weather-configuration-changed", "null"),Some(SourceEvent::Refresh));
        assert_eq!(source_event(crate::backend::platform::windows::audio::SPECTRUM_EVENT, r#"{"bins":[0,128,255]}"#), Some(SourceEvent::Spectrum(vec![0, 128, 255])));
        assert_eq!(source_event(crate::backend::platform::windows::audio::SPECTRUM_EVENT, r#"{"bins":[256]}"#), None);
        assert!(matches!(source_event(crate::contracts::ISLAND_PLUGIN_MESSAGE_EVENT, r#"{"source":"plugin.demo","key":"1","kind":"done","text":"完成","unixMillis":1}"#), Some(SourceEvent::PluginMessage(message)) if message.text == "完成"));
        assert_eq!(source_event("unrelated", "null"), None);
    }

    /// 停用插件后浮岛卡片来源同步移除；重新启用后恢复（判定与桌面格子同一停用名单）。
    #[test]
    fn disabled_plugins_leave_island_card_sources()
    {
        let mut preferences = ApplicationPreferences::default();
        preferences.island_card_order = vec!["plugin.dsh-status".into(), "plugin.other".into()];
        assert!(plugin_enabled(&preferences, "plugin.dsh-status"));
        preferences.disabled_plugins = vec!["PLUGIN.DSH-STATUS".into()];
        assert!(!plugin_enabled(&preferences, "plugin.dsh-status"), "停用后浮岛卡片来源必须同步移除");
        assert!(plugin_enabled(&preferences, "plugin.other"), "其他插件不受影响");
        preferences.disabled_plugins.clear();
        assert!(plugin_enabled(&preferences, "plugin.dsh-status"), "重新启用后恢复");
    }

    #[test]
    fn unified_message_input_counts_both_sources_and_hides_expired_plugin_text()
    {
        use super::super::island_messages::{NoticeTone, PluginNotice};
        let native = IslandMessage { id: 1, r#type: "info".into(), content: "原生".into(), source: "app".into(), loading: false, received_at_ms: 100, progress: None, icon_url: None, app_user_model_id: None, external: false };
        let plugin = PluginNotice { key: "plugin:plugin.demo:k".into(), action_id: 1, component_id: "plugin.demo".into(), text: "插件".into(), received_at_ms: 200, tone: NoticeTone::Info, uri: None, content_visible: true };
        let anchor = message_anchor(&[native.clone()], std::slice::from_ref(&plugin), 201, false);
        assert_eq!(anchor.input.count, 2);
        assert_eq!(anchor.input.text.as_deref(), Some("插件"));
        assert_eq!(anchor.glyph, NoticeGlyph::Bell, "插件信息条目没有应用 Logo，按类型回落铃铛");
        let anchor = message_anchor(&[native], &[PluginNotice { content_visible: false, ..plugin.clone() }], 201, false);
        assert_eq!(anchor.input.text, None, "最新条目正文期结束后只留统一锚点，不让更旧正文重新抢占胶囊");
        let done = PluginNotice { tone: NoticeTone::Done, ..plugin.clone() };
        assert_eq!(notice_type(NoticeTone::Done), "success");
        assert!(matches!(message_anchor(&[], std::slice::from_ref(&done), 201, false).glyph, NoticeGlyph::Type(_)), "插件完成条目在胶囊锚点用类型图形");
        let old = IslandMessage { received_at_ms: 1, ..native_message("旧", 2) };
        assert_eq!(message_anchor(std::slice::from_ref(&old), &[], 1 + super::super::island_messages::ANCHOR_MS + 1, false).input.count, 0);
        assert_eq!(message_anchor(&[old], &[], 1 + super::super::island_messages::ANCHOR_MS + 1, true).input.count, 1, "阅读期保留");
        let system = IslandMessage { icon_url: Some(logo_url()), ..native_message("系统通知", 3) };
        assert!(matches!(message_anchor(&[system], &[], 201, false).glyph, NoticeGlyph::Logo(_)), "系统通知条目在胶囊锚点用来源应用 Logo");
    }

    /// 一像素真实 PNG 数据 URL：与系统通知 Logo 走同一条解码路径。
    fn logo_url() -> String
    {
        use base64::Engine;
        let mut encoded = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(1, 1, image::Rgba([255, 0, 0, 255]))).write_to(&mut encoded, image::ImageFormat::Png).unwrap();
        format!("data:image/png;base64,{}", base64::engine::general_purpose::STANDARD.encode(encoded.into_inner()))
    }

    fn native_message(content: &str, id: u64) -> IslandMessage
    {
        IslandMessage { id, r#type: "info".into(), content: content.into(), source: "app".into(), loading: false, received_at_ms: 100, progress: None, icon_url: None, app_user_model_id: None, external: false }
    }

    /// 只有系统通知条目带着采集到的 AUMID 才会请求启动；原生消息与已消失的 id 绝不猜来源。
    #[test]
    fn system_notice_activates_only_its_captured_aumid()
    {
        let mut system = native_message("系统通知", 9);
        system.external = true;
        system.app_user_model_id = Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into());
        let called = std::cell::RefCell::new(Vec::new());
        let activate = |aumid: &str| {
            called.borrow_mut().push(aumid.to_string());
            Ok(())
        };
        assert!(activate_notice_with(std::slice::from_ref(&system), 9, &activate).is_ok());
        assert_eq!(called.into_inner(), ["Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"], "按该条通知的 AUMID 启动");
        let native = native_message("正文里有 https://example.invalid", 10);
        let fail = |_: &str| -> Result<(), String> { panic!("没有 AUMID 不应调用激活") };
        assert!(activate_notice_with(std::slice::from_ref(&native), 10, &fail).is_err(), "原生消息没有 AUMID，保持只读");
        assert!(activate_notice_with(std::slice::from_ref(&system), 11, &fail).is_err(), "id 刷新后找不到时不能启动别条");
    }

    #[test]
    fn plugin_anchor_summary_uses_declared_state_and_falls_back_to_catalog_name()
    {
        use super::super::island_messages::PluginSummaryState;
        // 摘要只取组件实例自己的声明，浮岛不另存一份。
        let anchor_text = |declared: Option<PluginSummaryState>| {
            let plugin = PluginSummary { component_id: "plugin.demo".into(), instance_id: "island.plugin.demo".into(), name: "演示".into(), summary: "兼容摘要".into(), declared_summary: declared, ready: true };
            let projection = IslandProjection { preferences: Default::default(), cards: vec![CardProjection { id: "plugin.demo".into(), title: "演示".into(), collapsed: false, body: CardBody::Plugin(plugin) }], music: Default::default(), messages: vec![] };
            plugin_anchors(&projection)
        };
        assert_eq!(anchor_text(None)[0].text, "兼容摘要", "从未声明时回落清单名");
        assert_eq!(anchor_text(Some(PluginSummaryState::Visible { text: "正式摘要".into(), status: Some("pending".into()), uri: None }))[0].text, "正式摘要");
        assert!(anchor_text(Some(PluginSummaryState::Hidden)).is_empty(), "显式隐藏的插件不出现在锚点表");
    }

    #[test]
    fn collapse_projection_keeps_memory_precedence_and_defaults()
    {
        let mut preferences = ApplicationPreferences::default();
        assert!(card_collapsed(&preferences, "official.island-messages"));
        assert!(card_collapsed(&preferences, "official.collect-box"));
        assert!(!card_collapsed(&preferences, "plugin.demo"));
        preferences.island_card_collapsed.insert("plugin.demo".into(), true);
        assert!(card_collapsed(&preferences, "plugin.demo"));
        preferences.island_card_collapse_memory.insert("plugin.demo".into(), false);
        assert!(!card_collapsed(&preferences, "plugin.demo"));
        preferences.island_card_default_collapsed.insert("plugin.demo".into(), true);
        assert!(card_collapsed(&preferences, "plugin.demo"));
    }

    /// 真机当前配置：五张卡记忆全关，只有天气设了默认收起，其余按各自内置默认。
    #[test]
    fn memory_off_profile_follows_defaults_not_last_saved_state()
    {
        let flag = |value: bool| -> std::collections::BTreeMap<String, bool> { [("official.weather".to_string(), value)].into_iter().collect() };
        let memory_off: std::collections::BTreeMap<String, bool> = ["official.collect-box", "official.island-messages", "official.music-control", "official.weather", "plugin.dsh-status"].into_iter().map(|id| (id.to_string(), false)).collect(); // 设置里逐卡关掉记忆。
        let saved: std::collections::BTreeMap<String, bool> = [("official.island-messages", true), ("official.weather", true), ("plugin.dsh-status", false)].into_iter().map(|(id, value)| (id.to_string(), value)).collect(); // 记忆开启时留下的旧值。
        let preferences = ApplicationPreferences { island_card_collapse_memory: memory_off, island_card_default_collapsed: flag(true), island_card_collapsed: saved, island_collect_collapsed_default: true, ..Default::default() };
        assert!(card_collapsed(&preferences, "official.weather"), "天气设了默认收起");
        assert!(card_collapsed(&preferences, "official.collect-box"), "收集箱按内置默认收起");
        assert!(card_collapsed(&preferences, "official.island-messages"), "消息卡按内置默认收起");
        assert!(!card_collapsed(&preferences, "official.music-control"), "音乐卡没有默认收起，仍展开");
        assert!(!card_collapsed(&preferences, "plugin.dsh-status"), "插件卡没有默认收起，仍展开");
    }

    #[test]
    fn plugin_summary_is_single_line_bounded_and_accepts_both_existing_shapes()
    {
        assert!(matches!(plugin_summary_state(&serde_json::json!({"islandSummary":{"text":"  已连接\n 3 项待决  ","status":"pending","navigation":{"uri":"dsh://open"}}})), Some(super::super::island_messages::PluginSummaryState::Visible { text, status: Some(status), uri: Some(uri) }) if text == "已连接 3 项待决" && status == "pending" && uri == "dsh://open"));
        assert!(matches!(plugin_summary_state(&serde_json::json!({"islandSnapshot":"abcdefghijklmnopqrstuvwxyz-ABCDEFGHIJKLMN"})), Some(super::super::island_messages::PluginSummaryState::Visible { text, .. }) if text.chars().count() == 40));
        assert_eq!(plugin_summary_state(&serde_json::json!({"islandSummary":{"text":"\u{0001}"}})), Some(super::super::island_messages::PluginSummaryState::Hidden));
        assert_eq!(plugin_summary_state(&serde_json::json!({})), None);
    }

    #[test]
    fn music_projection_rejects_invalid_millisecond_values()
    {
        assert_eq!(finite_ms(&serde_json::json!(-1)), None);
        assert_eq!(finite_ms(&serde_json::json!(f64::NAN)), None);
        assert_eq!(finite_ms(&serde_json::json!(1234.6)), Some(1235));
    }
}

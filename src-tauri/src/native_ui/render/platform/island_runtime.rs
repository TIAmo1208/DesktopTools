//! 正式原生浮岛运行时：连接既有业务投影、偏好、系统可见性策略与原生 HWND。
//! 业务事实始终由 `island_sources` 单向读取；本模块不复制消息、媒体、天气、收集箱或插件服务。

use std::{
    sync::{Arc, Mutex, OnceLock, mpsc},
    time::{Duration, Instant},
};

use chrono::Timelike;
use tauri::{AppHandle, Emitter, Listener, Manager};

/// 主题数据 + 调参覆盖：浮岛绘制只读 `theme.ui`；字号不在快照里注入旧 `.fontSize` 键，统一由角色 Δ 解析。
fn island_theme_and_params(preferences: &crate::contracts::settings::ApplicationPreferences) -> (super::theme::NativeTheme, super::ui_params::UiParams)
{
    let mut theme = super::theme::resolve_for(preferences, super::theme::ThemeScope::Island); // 浮岛独立解析，不借用桌面缓存。
    let params = super::ui_params::UiParams::load_with_theme(preferences, &theme);
    theme.ui = params.merged_ui(); // 同一 scope 的 theme.ui 只保留主题与显式覆盖值。
    (theme, params)
}
fn theme_with_overrides(preferences: &crate::contracts::settings::ApplicationPreferences) -> super::theme::NativeTheme
{
    island_theme_and_params(preferences).0
}
use windows::{
    Win32::{
        System::Ole::{OleInitialize, OleUninitialize},
        UI::{
            Input::KeyboardAndMouse::{GetAsyncKeyState, VK_LBUTTON},
            WindowsAndMessaging::{SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW},
        },
    },
    core::BOOL,
};

use crate::{
    contracts::settings::ApplicationPreferences,
    backend::platform::windows::refresh_policy::ForegroundSnapshot,
    native_ui::render::{
        draw::Rect,
        geometry::{DpiScale, PixelRect},
        host::Devices,
        island::{IslandCard, IslandConfig, IslandEdge, IslandFonts, IslandState, IslandWindow, RuntimeAction},
        island_content::{self, CapsuleInput, MusicInput},
        painter::Painter,
        presentation::device_loss::device_lost,
        typography::{TextMeasure, TextStyle, Typography},
    },
};

use super::island::{ProductionBody as Body, ProductionHover as Hover, ProductionMessageRow as MessageRow, ProductionMusic as Music};
use super::island_sources::{self, CardBody, IslandProjection, SourceEvent};

#[derive(Debug)]
enum Signal
{
    Preferences(ApplicationPreferences),
    Policy(ForegroundSnapshot),
    Source(SourceEvent),
    CardChanged(&'static str),
    CardLoaded(&'static str, (String,String), u64, Result<CardBody,String>),
    SpectrumReady(Arc<Mutex<Option<Vec<u8>>>>),
    MusicChanged(Arc<std::sync::atomic::AtomicBool>),
    /// 权威天气事件到达：岛侧取自己那份预报并贴到卡上（不读盘）。
    WeatherReady,
    Drop(usize),
    Screenshot(bool),
    SetState(Result<String, String>, mpsc::SyncSender<Result<(), String>>),
    BeginDrag(mpsc::SyncSender<Result<(bool, f64), String>>),
    CursorInside(mpsc::SyncSender<Result<bool, String>>),
    Shutdown,
}

/// 每个读取批捕获开始时代次；权威事件、换绑或配置变化只作废先前的读，不永久封锁同城。
#[derive(Default)]
struct WeatherReadEpoch(u64);
impl WeatherReadEpoch {
    fn invalidate(&mut self){self.0=self.0.wrapping_add(1);}
    fn accepts(&self,started:u64,binding:&(String,String),p:&ApplicationPreferences)->bool {
        self.0==started && p.island_enabled && binding.0==p.island_weather_source && binding.1==p.island_weather_city_id
    }
}
struct RuntimeDropPort
{
    inner: crate::backend::app::desktop_drop::AppDesktopDrop,
    sender: mpsc::Sender<Signal>,
}
impl crate::backend::drop_bridge::IslandDropPort for RuntimeDropPort
{
    fn collect_accepting(&self) -> bool { crate::backend::drop_bridge::IslandDropPort::collect_accepting(&self.inner) }
    fn collect_default_mode(&self) -> String { crate::backend::drop_bridge::IslandDropPort::collect_default_mode(&self.inner) }
    fn island_drop_fact(&self, fact: crate::backend::drop_bridge::IslandDropFact)
    {
        let kind = if !fact.active
        {
            0
        }
        else if fact.kind == crate::backend::drop_bridge::IslandDropKind::Collect
        {
            1
        }
        else
        {
            2
        };
        let _ = self.sender.send(Signal::Drop(kind));
        crate::backend::drop_bridge::IslandDropPort::island_drop_fact(&self.inner, fact);
    }
    fn receive_collect(&self, content: crate::backend::features::collect::IncomingContent, mode: String, names: Option<Vec<String>>) -> Result<crate::backend::features::collect::ReceiveResult, String> { crate::backend::drop_bridge::IslandDropPort::receive_collect(&self.inner, content, mode, names) }
    fn report_error(&self, error: String) { crate::backend::drop_bridge::IslandDropPort::report_error(&self.inner, error); }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Visibility
{
    enabled: bool,
    hide_on_fullscreen: bool,
    locked: Option<bool>,
    fullscreen: Option<bool>,
    screenshot: bool,
}
impl Visibility
{
    fn visible(self) -> bool { self.enabled && self.locked != Some(true) && !(self.hide_on_fullscreen && self.fullscreen == Some(true)) && !self.screenshot }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LifecycleAction
{
    None,
    Open,
    Refresh,
    Show,
    Hide,
    ReassertTopmost,
    Close,
}
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Lifecycle
{
    window_open: bool,
    window_visible: bool,
    stopping: bool,
}
impl Lifecycle
{
    fn reconcile(&mut self, v: Visibility, changed: bool, policy: bool) -> LifecycleAction
    {
        if self.stopping
        {
            return LifecycleAction::None;
        }
        if v.enabled && !self.window_open
        {
            self.window_open = true;
            self.window_visible = v.visible();
            return LifecycleAction::Open;
        }
        if !self.window_open
        {
            return LifecycleAction::None;
        }
        let visible = v.visible();
        if visible != self.window_visible
        {
            self.window_visible = visible;
            return if visible { LifecycleAction::Show } else { LifecycleAction::Hide };
        }
        if changed
        {
            LifecycleAction::Refresh
        }
        else if visible && policy
        {
            LifecycleAction::ReassertTopmost
        }
        else
        {
            LifecycleAction::None
        }
    }
    fn shutdown(&mut self) -> LifecycleAction
    {
        if self.stopping
        {
            return LifecycleAction::None;
        }
        self.stopping = true;
        self.window_visible = false;
        if std::mem::take(&mut self.window_open) { LifecycleAction::Close } else { LifecycleAction::None }
    }
}

/// 岛运行期的唤醒发送端：天气事件由后台调度线程产生，需要一个进程级入口把岛叫醒。
///
/// 只保存 `Sender`（不是裸句柄），岛退出时撤销；没有岛时 `wake_island` 是空操作。
static ISLAND_WAKE: std::sync::Mutex<Option<mpsc::Sender<Signal>>> = std::sync::Mutex::new(None);

/// 叫醒岛循环；没有运行中的岛时静默返回。
pub(crate) fn wake_island()
{
    if let Ok(wake) = ISLAND_WAKE.lock()
        && let Some(sender) = wake.as_ref()
    {
        let _ = sender.send(Signal::WeatherReady);
    }
}

/// 收集缩略图后台完成后叫醒岛循环重读收集卡；只要求 official.collect-box，不触发其它卡或整包重投影。
pub(crate) fn refresh_collect_card()
{
    if let Ok(wake) = ISLAND_WAKE.lock()
        && let Some(sender) = wake.as_ref()
        && sender.send(Signal::CardChanged("official.collect-box")).is_ok()
    {
        #[cfg(test)]
        TEST_COLLECT_CARD_REFRESHES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// 测试观察点：浮岛收集卡重读请求次数（只在测试构建存在，生产路径不计数）。
#[cfg(test)]
static TEST_COLLECT_CARD_REFRESHES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

#[cfg(test)]
pub(crate) fn take_test_collect_card_refreshes() -> usize
{
    TEST_COLLECT_CARD_REFRESHES.swap(0, std::sync::atomic::Ordering::SeqCst)
}

/// 测试用：串行化对进程级 ISLAND_WAKE 假端口的安装/断言/撤销。
#[cfg(test)]
pub(crate) fn lock_test_island_wake() -> std::sync::MutexGuard<'static, ()>
{
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|error| error.into_inner())
}

/// 测试用：装一个假的岛唤醒端，让"岛在运行"这条分支可被断言；返回撤销用的一次性句柄。
#[cfg(test)]
pub(crate) fn install_test_island_wake()
{
    let (sender, receiver) = mpsc::channel();
    // 保留接收端：发送端若在测试期间被丢弃，"岛在运行"会误判为假。
    static KEEP: std::sync::Mutex<Option<std::sync::mpsc::Receiver<Signal>>> = std::sync::Mutex::new(None);
    if let Ok(mut keep) = KEEP.lock()
    {
        *keep = Some(receiver);
    }
    if let Ok(mut wake) = ISLAND_WAKE.lock()
    {
        *wake = Some(sender);
    }
}

/// 测试用：撤销假的岛唤醒端。
#[cfg(test)]
pub(crate) fn clear_test_island_wake() { clear_island_wake(); }

/// 岛是否正在运行：天气分发据此决定要不要把 payload 放进岛侧槽位。
pub(crate) fn island_running() -> bool
{
    ISLAND_WAKE.lock().map(|wake| wake.is_some()).unwrap_or(false)
}

/// 撤销唤醒发送端（岛退出时调用，避免对已关闭的通道发消息）。
#[cfg(test)]
fn clear_island_wake()
{
    if let Ok(mut wake) = ISLAND_WAKE.lock()
    {
        *wake = None;
    }
}

pub struct NativeIslandRuntime
{
    sender: mpsc::Sender<Signal>,
    join: Mutex<Option<std::thread::JoinHandle<()>>>,
}
impl NativeIslandRuntime
{
    pub(crate) fn set_state(&self, state: Result<&str, String>) -> Result<(), String>
    {
        let (reply, receive) = mpsc::sync_channel(1);
        let owned = state.map(str::to_string);
        self.sender.send(Signal::SetState(owned, reply)).map_err(|_| "原生浮岛运行时已退出".to_string())?;
        receive.recv().map_err(|_| "原生浮岛状态更新中断".to_string())?
    }
    pub(crate) fn begin_drag(&self) -> Result<crate::backend::commands::island::IslandDragResult, String>
    {
        let (reply, receive) = mpsc::sync_channel(1);
        self.sender.send(Signal::BeginDrag(reply)).map_err(|_| "原生浮岛运行时已退出".to_string())?;
        let (inside, offset) = receive.recv().map_err(|_| "原生浮岛拖动中断".to_string())??;
        Ok(crate::backend::commands::island::IslandDragResult { pointer_inside: inside, offset: Some(offset) })
    }
    pub(crate) fn cursor_inside(&self) -> Result<bool, String>
    {
        let (reply, receive) = mpsc::sync_channel(1);
        self.sender.send(Signal::CursorInside(reply)).map_err(|_| "原生浮岛运行时已退出".to_string())?;
        receive.recv().map_err(|_| "原生浮岛光标查询中断".to_string())?
    }
    pub fn apply_preferences(&self, p: ApplicationPreferences) { let _ = self.sender.send(Signal::Preferences(p)); }
    pub fn request_refresh(&self) { let _ = self.sender.send(Signal::Source(SourceEvent::Refresh)); }
    pub fn set_screenshot_hidden(&self, hidden: bool) { if SCREENSHOT_HIDE_ENABLED { let _ = self.sender.send(Signal::Screenshot(hidden)); } }
    pub fn shutdown(&self)
    {
        let _ = self.sender.send(Signal::Shutdown);
        if let Some(join) = self.join.lock().unwrap_or_else(|e| e.into_inner()).take()
            && join.thread().id() != std::thread::current().id()
        {
            let _ = join.join();
        }
    }
}

/// 调试构建保留浮岛以便截图；发布构建在截图快捷键触发时隐藏。
const fn screenshot_hide_enabled(debug: bool, preference: bool) -> bool { !debug && preference }
const SCREENSHOT_HIDE_ENABLED: bool = screenshot_hide_enabled(cfg!(debug_assertions), true);

static ACTIVE: OnceLock<Mutex<Option<std::sync::Weak<NativeIslandRuntime>>>> = OnceLock::new();
fn active() -> &'static Mutex<Option<std::sync::Weak<NativeIslandRuntime>>> { ACTIVE.get_or_init(Default::default) }

/// 截图钩子线程调用：先隐藏，恢复由运行时对截图工具前台与 1200ms 兜底判定。
pub(crate) fn hide_for_screenshot()
{
    if let Some(runtime) = active().lock().ok().and_then(|slot| slot.as_ref().and_then(std::sync::Weak::upgrade))
    {
        runtime.set_screenshot_hidden(true);
    }
}

pub fn spawn_native_island(app: AppHandle) -> Arc<NativeIslandRuntime>
{
    let (sender, receiver) = mpsc::channel();
    if let Ok(mut wake) = ISLAND_WAKE.lock()
    {
        *wake = Some(sender.clone());
    }
    let runtime = Arc::new(NativeIslandRuntime { sender: sender.clone(), join: Mutex::new(None) });
    *active().lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(&runtime));
    let spectrum = Arc::new(Mutex::new(None));
    let music_dirty = Arc::new(std::sync::atomic::AtomicBool::new(false));
    for &event in island_sources::SOURCE_EVENTS
    {
        let sender = sender.clone();
        let name = event.to_string();
        let spectrum = spectrum.clone();
        let music_dirty=music_dirty.clone();
        let _ = app.listen(event, move |event| {
            if let Some(source) = island_sources::source_event(&name, event.payload())
            {
                match source {
                    SourceEvent::Spectrum(bins) => { if spectrum.lock().unwrap_or_else(|e| e.into_inner()).replace(bins).is_none() { let _ = sender.send(Signal::SpectrumReady(spectrum.clone())); } }
                    SourceEvent::Refresh if name == crate::backend::platform::windows::music::details::EVENT || name == crate::backend::platform::windows::music::MUSIC_SESSION_CHANGED_EVENT => {
                        if !music_dirty.swap(true,std::sync::atomic::Ordering::AcqRel) { let _=sender.send(Signal::MusicChanged(music_dirty.clone())); }
                    }
                    SourceEvent::Refresh if name == "collect-items-changed" => { let _=sender.send(Signal::CardChanged("official.collect-box")); }
                    // 预报**数据**事件不再转发：权威 payload 走 `Signal::WeatherReady` 直接贴，避免二次读盘。
                    SourceEvent::Refresh if name == "weather-configuration-changed" => { let _=sender.send(Signal::CardChanged("official.weather")); }
                    other => { let _ = sender.send(Signal::Source(other)); }
                }
            }
        });
    }
    {
        let sender = sender.clone();
        let _ = app.listen("desktop-refresh-policy-changed", move |_| {
            let _ = sender.send(Signal::Policy(crate::backend::platform::windows::refresh_policy::foreground_snapshot()));
        });
    }
    {
        // 系统强调色变化不写偏好：直接让浮岛按现有 Refresh 重新解析主题并 replace。
        let sender = sender.clone();
        let _ = app.listen("windows-accent-color-changed", move |_| {
            let _ = sender.send(Signal::Source(SourceEvent::Refresh));
        });
    }
    let worker = app.clone();
    let join = std::thread::Builder::new().name("native-island".into()).spawn(move || run(worker, receiver, sender)).expect("创建原生浮岛线程");
    *runtime.join.lock().unwrap_or_else(|e| e.into_inner()) = Some(join);
    runtime
}

struct Surface
{
    // 字段按声明顺序释放：先撤销 OLE 注册，再销毁 HWND。
    _drop: Option<crate::backend::platform::windows::island_drop::IslandDropTargets>,
    window: IslandWindow,
}

/// 一次同步收集项拖出的胶囊态守卫。
/// 实际收回已在创建前完成；正常返回、错误或 unwind 离开作用域时都清除拖出标记并保持胶囊。
struct CollectDragCapsule<'a>
{
    window: &'a IslandWindow,
}

impl Drop for CollectDragCapsule<'_>
{
    fn drop(&mut self) { self.window.end_collect_outgoing_drag(); }
}

fn edge(value: &str) -> IslandEdge
{
    match value
    {
        "bottom" => IslandEdge::Bottom,
        "left" => IslandEdge::Left,
        "right" => IslandEdge::Right,
        _ => IslandEdge::Top,
    }
}

pub(super) fn build_config(projection: &IslandProjection, plugin_notices: &[super::island_messages::PluginNotice], _reading: bool, painter: &mut Painter, anchor_order: &mut AnchorOrder) -> windows::core::Result<IslandConfig>
{
    let p = &projection.preferences;
    let music_visible = p.island_anchor_visible.get("music").copied().unwrap_or(true);
    let message_visible = p.island_anchor_visible.get("message").copied().unwrap_or(true);
    let now = now_millis();
    let (_, params) = island_theme_and_params(p);
    let typography = Typography::from_preferences(p);
    let fonts = IslandFonts::resolve(&typography, &params);
    let capsule_plugins = plugin_notices.iter().filter(|notice| notice.expires_at().is_none_or(|deadline| now < deadline)).cloned().collect::<Vec<_>>();
    let messages = |reading| if message_visible { island_sources::message_anchor(&projection.messages, if reading { plugin_notices } else { &capsule_plugins }, now, reading) } else { island_sources::MessageAnchor::default() };
    let reading_messages = messages(true);
    let collapsed_messages = messages(false);
    let lyric = projection.music.view.current_lyric.and_then(|i| projection.music.view.lyrics.get(i)).map(|line| line.0.clone());
    let (plugin_ids, plugins) = island_sources::plugin_anchors(projection).into_iter().filter(|plugin| crate::contracts::settings::island_plugin_anchor_visible(p, &plugin.component_id)).map(|plugin| (plugin.component_id, plugin.text)).unzip();
    let mut input = CapsuleInput {
        clock: format!("{:02}:{:02}", chrono::Local::now().hour(), chrono::Local::now().minute()),
        music: MusicInput { session: music_visible && projection.music.view.has_session, playing: projection.music.view.playback == "playing", lyric, title: (!projection.music.view.title.is_empty()).then(|| projection.music.view.title.clone()), artwork: projection.music.view.artwork.clone(), anchor_artwork: projection.music.anchor_artwork.clone() },
        // 进入 hover 前先算阅读期锚点，不能等窗口切态后再插入消息。
        messages: reading_messages.input.clone(),
        plugins,
        order: Vec::new(),
    };
    // 锚点按插入序排：跨刷新保留已出现锚点的相对位置，新锚点只追加到右端。
    input.order = anchor_order.refresh(&input);
    // hover 行时间列：旧界面在来源与正文之后显示 hh:mm，空串会留下落单的分隔点。
    let clock = chrono::Local::now();
    let stamp = |ms| MessageRow::display_time(ms, clock);
    let mut combined = projection.messages.iter().map(|m| (m.received_at_ms, (m.source.clone(), m.content.clone(), stamp(m.received_at_ms)), format!("native:{}", m.id), false, crate::native_ui::render::island::notice_glyph::notice_glyph(&m.r#type, m.icon_url.as_deref(), m.loading), m.app_user_model_id.is_some().then_some(m.id))).chain(plugin_notices.iter().map(|m| (m.received_at_ms, (m.component_id.clone(), m.text.clone(), stamp(m.received_at_ms)), m.key.clone(), m.uri.is_some(), crate::native_ui::render::island::notice_glyph::notice_glyph(crate::native_ui::render::island_sources::notice_type(m.tone), None, false), None))).collect::<Vec<_>>();
    combined.sort_by_key(|item| std::cmp::Reverse(item.0));
    combined.truncate(5);
    let notices = combined.iter().map(|item| item.1.clone()).collect();
    let notice_glyphs = combined.iter().map(|item| item.4.clone()).collect::<Vec<_>>(); // 与 notices 同序，供行内图标列使用。
    let mut hover = Hover::new(input, notices, notice_glyphs, projection.music.view.artist.clone(), projection.music.view.source.clone());
    hover.capsule_messages = Some(collapsed_messages.input);
    hover.capsule_glyph = collapsed_messages.glyph;
    // hover 标题角色（默认 Δ0 = 标准字号）驱动胶囊与详情三档角色。
    hover.font_size = fonts.hover_title;
    hover.plugin_ids = plugin_ids;
    hover.media_controls = projection.music.view.enabled;
    hover.media_session = projection.music.session_id.clone();
    hover.notice_ids = combined.iter().map(|item| item.2.clone()).collect();
    hover.notice_links = combined.iter().map(|item| item.3).collect();
    hover.notice_apps = combined.iter().map(|item| item.5).collect();
    // 四边胶囊都使用横向内容规则；左右侧仅贴屏方向与宽度伸展方向不同。
    let mut capsule = hover.refresh(false, |s, n| TextMeasure::new(&mut *painter).width(s, &TextStyle::caption(n, 400)))?;
    capsule.advancing = projection.music.view.playback == "playing";
    capsule.sampled_at = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
    capsule.timeline = projection.music.position_ms.map(|pos| (pos, projection.music.lyric_span));
    let mut measure = TextMeasure::new(painter);
    let mut rows = MessageRow::recent(projection.messages.clone(), clock, &mut measure, &fonts)?;
    // 展开卡只额外收录有校验过的打开目标的插件消息；原生消息不猜链接。
    for notice in plugin_notices.iter().filter(|notice| notice.uri.is_some())
    {
        let projected = crate::backend::features::notifications::IslandMessage {
            id: notice.action_id, content: notice.text.clone(), source: notice.component_id.clone(), received_at_ms: notice.received_at_ms,
            r#type: island_sources::notice_type(notice.tone).into(),
            loading: false, progress: None, icon_url: None, app_user_model_id: None, external: false,
        };
        let mut plugin = MessageRow::recent(vec![projected], clock, &mut measure, &fonts)?;
        if let Some(row) = plugin.first_mut() { row.key.clone_from(&notice.key); row.navigable = true; }
        rows.append(&mut plugin);
    }
    MessageRow::sort_recent(&mut rows);
    let mut cards = Vec::new();
    for card in &projection.cards
    {
        let body = match &card.body
        {
            CardBody::Music => Body::Music(Music::projected(&projection.music, &mut measure, &fonts)?),
            CardBody::Weather(value) => Body::weather(&value, chrono::Utc::now()),
            CardBody::Collect { items, collapsed_count } => Body::Collect { items: items.clone(), limit: *collapsed_count },
            CardBody::Messages => Body::Messages(rows.clone()),
            CardBody::Plugin(plugin) => Body::Plugin(if plugin.summary.is_empty() { plugin.name.clone() } else { plugin.summary.clone() }),
        };
        let mut prepared = IslandCard::prepared(&card.id, &card.title, body, card.collapsed, &fonts, &mut measure)?;
        if let CardBody::Plugin(plugin) = &card.body && plugin.component_id == "plugin.dsh-status" && plugin.ready
        {
            if let Some(super::island_messages::PluginSummaryState::Visible { status, uri, .. }) = plugin.declared_summary.as_ref() && status.as_deref() != Some("failed") { prepared.open_uri = uri.clone(); }
        }
        cards.push(prepared);
    }
    if cards.is_empty()
    {
        cards.push(IslandCard::prepared("official.empty", "浮岛", Body::Plugin("暂无卡片".into()), false, &fonts, &mut measure)?);
    }
    Ok(IslandConfig { edge: edge(&p.island_edge), offset: p.island_offset as f32, radius: p.island_radius as f32, notch: p.island_form == "notch", cards, capsule, hover_content: hover })
}

fn now_millis() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0) }

fn system_animations_enabled() -> bool
{
    let mut enabled = BOOL(0);
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(std::ptr::addr_of_mut!(enabled).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).is_ok() && enabled.as_bool() }
}
fn effective_motion(p: &ApplicationPreferences, system: bool) -> bool { if p.follow_system_reduced_motion { system } else { p.interface_animations } }

fn primary_work() -> Result<(PixelRect, Rect, DpiScale), String>
{
    let monitors = crate::backend::platform::windows::enumerate_desktop_monitors()?;
    let monitor = monitors.iter().find(|m| m.primary).or_else(|| monitors.first()).ok_or("没有活动显示器")?;
    let dpi = DpiScale::new((96. * monitor.scale_factor) as u32);
    let px = PixelRect::from_xywh(monitor.work_x, monitor.work_y, monitor.work_width as i32, monitor.work_height as i32);
    Ok((px, Rect::new(0., 0., monitor.work_width as f32 / dpi.scale(), monitor.work_height as f32 / dpi.scale()), dpi))
}

fn open_surface(app: &AppHandle, sender: &mpsc::Sender<Signal>, projection: &IslandProjection, plugin_notices: &[super::island_messages::PluginNotice], state: IslandState, painter: &mut Painter, devices: &mut Devices, visible: bool, anchor_order: &mut AnchorOrder) -> windows::core::Result<Surface>
{
    let (px, dip, dpi) = primary_work().map_err(|e| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, e))?;
    let config = build_config(projection, plugin_notices, state != IslandState::Collapsed, painter, anchor_order)?;
    let window = IslandWindow::open(config, state, theme_with_overrides(&projection.preferences), painter, devices, px, dip, dpi)?;
    let drop = window.register_drop(Arc::new(RuntimeDropPort { inner: crate::backend::app::desktop_drop::AppDesktopDrop { app: app.clone() }, sender: sender.clone() })).map_err(|e| crate::log_warn!("原生浮岛：OLE 注册降级：{e}")).ok();
    window.use_authoritative_actions();
    window.set_motion_enabled(effective_motion(&projection.preferences, system_animations_enabled()));
    window.set_visible(visible);
    Ok(Surface { _drop: drop, window })
}

fn start_collect_drag(app: &AppHandle, owner: isize, window: &IslandWindow, name: String)
{
    let result = crate::backend::commands::desktop_item::execute_prepare_collect_drag(app, vec![name]);
    let Ok(prepared) = result
    else
    {
        return;
    };
    let pressed = unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } < 0;
    let state = app.state::<crate::backend::platform::shell::DesktopItemState>();
    if !pressed
    {
        let _ = state.cancel_prepared_drag(prepared.token);
        return;
    }
    if let Err(error) = window.begin_collect_outgoing_drag()
    {
        crate::log_warn!("原生浮岛：收集项拖出前收回胶囊失败，已取消本次拖出：{error}");
        let _ = state.cancel_prepared_drag(prepared.token);
        return;
    }
    // 同步 DoDragDrop 尚未开始就已是真实胶囊；守卫覆盖启动失败、正常投放、取消与 unwind。
    let _capsule = CollectDragCapsule { window };
    // 浮岛有自己的 HWND 和输入泵，不能把 OLE 捕获交给设置窗所在的 Tauri 线程。
    if let Err(error) = crate::backend::commands::desktop_item::start_cancellable_drag_on_caller(&state, prepared.token, crate::contracts::WorkspacePoint { left: 0., top: 0. }, None, Arc::default(), Some(owner)) {
        crate::log_warn!("浮岛收集项拖出失败：{}", error.message);
    }
}

fn persist(app: &AppHandle, owner: isize, window: &IslandWindow, local_messages: &mut super::island_messages::IslandMessages, projection: &mut IslandProjection, session_folds: &mut SessionFolds, action: RuntimeAction)
{
    let settings = app.state::<crate::preferences::SettingsState>();
    let saved = match action
    {
        RuntimeAction::Source(action) =>
        {
            let _ = island_sources::execute(app, action);
            return;
        }
        RuntimeAction::DismissNotice(key) =>
        {
            let _ = island_sources::dismiss_notice(app, local_messages, &key);
            return;
        }
        RuntimeAction::OpenNotice(key) =>
        {
            let _ = island_sources::open_notice(app, local_messages, &key);
            return;
        }
        RuntimeAction::ActivateApp(id) =>
        {
            let _ = island_sources::activate_notice(app, id);
            return;
        }
        RuntimeAction::DragCollect(name) =>
        {
            start_collect_drag(app, owner, window, name);
            return;
        }
        RuntimeAction::Landing { edge, offset } => crate::preferences::PreferencesWriter::apply_island_landing(settings.inner(), &edge, offset).ok().flatten(),
        RuntimeAction::CardOrder(order) =>
        {
            let Ok(current) = settings.preferences()
            else
            {
                return;
            };
            let visible = order.iter().cloned().collect::<std::collections::HashSet<_>>();
            let mut next = order.iter();
            let full = current.island_card_order.iter().map(|id| if visible.contains(id) { next.next().cloned().unwrap_or_else(|| id.clone()) } else { id.clone() }).collect();
            let _ = crate::backend::commands::island::save_island_card_order(app.clone(), full);
            return;
        }
        RuntimeAction::CardCollapsed { id, collapsed } =>
        {
            let Ok(current) = settings.preferences()
            else
            {
                return;
            };
            let saved = if current.island_card_collapse_memory.get(&id) == Some(&false)
            {
                session_folds.set(id.clone(), collapsed);
                current
            }
            else
            {
                let mut flags = current.island_card_collapsed.clone();
                flags.insert(id, collapsed);
                crate::backend::commands::island::save_island_card_collapsed(app.clone(), flags).unwrap_or_else(|error| { crate::log_warn!("原生浮岛：保存卡片收起态失败：{error}"); current })
            };
            // 在处理下一个频谱或通知前采用实际保存结果，不等异步偏好回包。
            let previous = std::mem::replace(&mut projection.preferences, saved);
            session_folds.apply(projection, &previous);
            return;
        }
    };
    if let Some(saved) = saved
    {
        let _ = app.emit("preferences-changed", saved);
    }
}

fn run(app: AppHandle, receiver: mpsc::Receiver<Signal>, sender: mpsc::Sender<Signal>)
{
    let initialized = unsafe { OleInitialize(None).is_ok() };
    let result = run_surfaces(app, &receiver, sender); // 返回前已按序撤销 OLE 注册、销毁 HWND、释放设备。
    if initialized
    {
        unsafe { OleUninitialize() };
    }
    if let Err(error) = result
    {
        crate::log_error!("原生浮岛：已停止呈现：{error}");
        // 本次运行降级为无表面；阻塞等消息，不重画或重试，仍答复排队的同步请求。
        answer_without_surface(receiver, &error);
    }
    crate::log_info!("原生浮岛：运行时退出");
}

fn answer_without_surface(receiver: mpsc::Receiver<Signal>, error: &str)
{
    for signal in receiver
    {
        match signal
        {
            Signal::Shutdown => break,
            Signal::SetState(_, reply) => { let _ = reply.send(Err(error.to_string())); }
            Signal::BeginDrag(reply) => { let _ = reply.send(Err(error.to_string())); }
            Signal::CursorInside(reply) => { let _ = reply.send(Err(error.to_string())); }
            _ => {}
        }
    }
}

fn graphics() -> Result<(Box<Devices>, Box<Painter>), String>
{
    let devices = Devices::new().map_err(|e| format!("图形设备初始化失败：{e}"))?;
    let painter = Painter::new().map_err(|e| format!("绘制器初始化失败：{e}"))?;
    Ok((Box::new(devices), Box::new(painter)))
}

/// 内容刷新与设置刷新都按同一规则合成会话选择；默认值或记忆开关变化即丢弃旧选择。
fn refresh_card_folds(projection: &mut IslandProjection, previous: &ApplicationPreferences, session: &mut std::collections::HashMap<String, bool>)
{
    let p = &projection.preferences;
    session.retain(|id, _| p.island_card_collapse_memory.get(id) == Some(&false) && previous.island_card_collapse_memory.get(id) == Some(&false) && island_sources::card_collapsed(previous, id) == island_sources::card_collapsed(p, id));
    for card in &mut projection.cards { card.collapsed = session.get(&card.id).copied().unwrap_or_else(|| island_sources::card_collapsed(p, &card.id)); }
}

/// 退出展开态时丢掉「记忆收起状态」关闭的卡的本次选择：这类卡只记一次展开内的操作，不跨胶囊往返。
fn drop_session_folds(projection: &mut IslandProjection, session: &mut std::collections::HashMap<String, bool>)
{
    session.clear();
    let previous = projection.preferences.clone(); // 同一份偏好同时充当「上一次」，只剩默认值一路参与合成。
    refresh_card_folds(projection, &previous, session);
}

/// 浮岛卡片后台读取队列：同一时刻只读一张卡，待读集合按 id 排序；在途读取期间新到的需求只登记不丢失。
#[derive(Default)]
struct PendingCardReads
{
    pending: std::collections::BTreeSet<&'static str>,
    reading: bool,
}

impl PendingCardReads
{
    /// 登记一张卡的读取需求；重复登记只保留一份。
    fn require(&mut self, id: &'static str) { self.pending.insert(id); }

    /// 在途读取尚未结束时视为仍被需求覆盖，读回结果不得覆盖更新后的配置或事件。
    fn is_required(&self, id: &str) -> bool { self.pending.contains(id) }

    /// 本次后台读取已回包；清理在途标志（待读集合仍保留在途时登记的下一批）。
    fn finish_read(&mut self) { self.reading = false; }

    /// 取出下一张仍存在的卡并标记在途；不存在的卡只出队不启动线程。
    fn start_next(&mut self, exists: impl FnOnce(&str) -> bool) -> Option<&'static str>
    {
        if self.reading { return None; }
        let id = self.pending.pop_first()?;
        if !exists(&id) { return None; }
        self.reading = true;
        Some(id)
    }
}

/// 浮岛插件消息投影：消息队列、当前可见快照与下一截止时刻一起刷新，避免调用方各自配对。
struct NoticeProjection
{
    messages: super::island_messages::IslandMessages,
    notices: Vec<super::island_messages::PluginNotice>,
    deadline: Option<u64>,
}

impl NoticeProjection
{
    fn new(messages: super::island_messages::IslandMessages) -> Self
    {
        let mut state = Self { messages, notices: Vec::new(), deadline: None };
        state.refresh(now_millis(), false);
        state
    }

    /// 按当前时刻与展开/收起态重算可见通知列表及下一次过期/内容切换截止时刻。
    fn refresh(&mut self, now: u64, reading: bool)
    {
        self.notices = self.messages.view(now, reading);
        self.deadline = self.messages.next_deadline(now, reading);
    }

    fn deadline_due(&self, now: u64) -> bool { self.deadline.is_some_and(|deadline| deadline <= now) }

    /// 送入一条插件消息并按同一时刻重算投影；返回消息队列是否发生变化。
    fn receive(&mut self, message: crate::contracts::IslandPluginMessage, visible: bool, now: u64, reading: bool) -> Result<bool, String>
    {
        let changed = self.messages.receive(message, visible)?;
        self.refresh(now, reading);
        Ok(changed)
    }

    /// 锁屏或隐藏时清掉隐藏期通知与截止时刻，恢复后不补弹历史消息。
    fn hide(&mut self)
    {
        self.messages.clear_hidden();
        self.notices.clear();
        self.deadline = None;
    }
}

/// 浮岛锚点插入序：跨刷新保留已出现锚点，新锚点只追加到右端；窗口重建沿用同一份顺序。
#[derive(Default)]
pub(super) struct AnchorOrder(Vec<island_content::AnchorKind>);

impl AnchorOrder
{
    /// 按当前输入保留已有锚点顺序并返回给胶囊配置，新锚点由输入追加。
    fn refresh(&mut self, input: &island_content::CapsuleInput) -> Vec<island_content::AnchorKind>
    {
        island_content::retain_anchor_order(&mut self.0, &island_content::present_kinds(input));
        self.0.clone()
    }
}

/// 浮岛图形设备恢复状态：设备丢失先登记待恢复错误，重建后十秒内再次丢失/创建失败则终止。
#[derive(Default)]
struct SurfaceRecovery
{
    pending: Option<windows::core::Error>,
    last_rebuild: Option<Instant>,
}

impl SurfaceRecovery
{
    fn request(&mut self, error: windows::core::Error) { self.pending = Some(error); }

    fn take(&mut self) -> Option<windows::core::Error> { self.pending.take() }

    fn is_pending(&self) -> bool { self.pending.is_some() }

    /// 设备重建后的十秒保护窗内不再重复恢复，避免丢失/重建循环。
    fn cooldown_active(&self, now: Instant) -> bool { self.last_rebuild.is_some_and(|at| now.duration_since(at) < Duration::from_secs(10)) }

    fn record_rebuild(&mut self, now: Instant) { self.last_rebuild = Some(now); }
}

/// 本轮运行内的卡片收起选择：只对「不记忆」的卡生效，退出展开态即丢弃。
#[derive(Default)]
struct SessionFolds(std::collections::HashMap<String, bool>);

impl SessionFolds
{
    /// 内容或设置重投影后按同一规则重算卡面折叠态。
    fn apply(&mut self, projection: &mut IslandProjection, previous: &ApplicationPreferences) { refresh_card_folds(projection, previous, &mut self.0); }

    /// 记录一次会话内折叠选择；是否保存由偏好决定，不写回这里。
    fn set(&mut self, id: String, collapsed: bool) { self.0.insert(id, collapsed); }

    fn is_empty(&self) -> bool { self.0.is_empty() }

    /// 退出展开态时丢掉只属于本次展开的收起选择。
    fn discard(&mut self, projection: &mut IslandProjection) { drop_session_folds(projection, &mut self.0); }
}

/// 浮岛可见性合成：各自独立的开关、系统锁屏/全屏策略与截图隐藏信号只在这一处合并。
fn island_visibility(preferences: &ApplicationPreferences, invalid_state: bool, policy: &crate::backend::platform::windows::refresh_policy::ForegroundSnapshot, screenshot_hidden: bool) -> Visibility
{
    let prefs = preferences;
    Visibility {
        enabled: prefs.island_enabled && !invalid_state,
        hide_on_fullscreen: prefs.island_hide_on_fullscreen,
        locked: policy.locked,
        fullscreen: policy.fullscreen,
        screenshot: screenshot_hidden && screenshot_hide_enabled(cfg!(debug_assertions), prefs.island_hide_on_screenshot),
    }
}

/// 截图隐藏状态机：隐藏信号开始计时，见到前台后再消失或超过 1200ms 后恢复显示。
#[derive(Default)]
struct ScreenshotHide
{
    hidden: bool,
    since: Option<Instant>,
    foreground_seen: bool,
}

impl ScreenshotHide
{
    /// 接收宿主截图隐藏信号；重新隐藏时重置计时与前台观察。
    fn set(&mut self, hidden: bool) { self.set_at(hidden, Instant::now()); }

    /// 按给定时刻接收隐藏信号，计时入口与测试共用同一份状态变化的定义。
    fn set_at(&mut self, hidden: bool, now: Instant)
    {
        self.hidden = hidden;
        self.since = hidden.then_some(now);
        self.foreground_seen = false;
    }

    fn is_hidden(&self) -> bool { self.hidden }

    /// 按当前前台事实与时刻推进；隐藏已见过前台且前台消失，或达到 1200ms 上限时恢复显示。
    fn update(&mut self, foreground: bool, now: Instant)
    {
        if !self.hidden
        {
            return;
        }
        self.foreground_seen |= foreground;
        if (!foreground && self.foreground_seen) || self.since.is_some_and(|at| now.duration_since(at) >= Duration::from_millis(1_200))
        {
            self.hidden = false;
            self.since = None;
        }
    }
}

fn run_surfaces(app: AppHandle, receiver: &mpsc::Receiver<Signal>, sender: mpsc::Sender<Signal>) -> Result<(), String>
{
    let (mut devices, mut painter) = graphics()?;
    let mut projection = island_sources::project(&app)?;
    // 浮岛只创建一次绘制器，启动时必须显式套用偏好字体，否则一直用系统界面字体。
    painter.apply_theme_font(Some(&app), &projection.preferences).map_err(|error| format!("浮岛绘制器字体初始化失败：{error}"))?;
    let mut card_reads = PendingCardReads::default();
    // 已由权威天气事件采纳的绑定：同绑定的在途磁盘读返回后不得覆盖它。
    let mut weather_epoch = WeatherReadEpoch::default();
    // 不记忆的卡只保留本次运行的选择，不能被频谱或通知刷新回默认态。
    let mut session_folds = SessionFolds::default();
    let mut recovery = SurfaceRecovery::default();
    let mut retry_open_at = Instant::now(); // 显示器暂不可用等非设备错误不应永久停用。
    let mut policy = crate::backend::platform::windows::refresh_policy::foreground_snapshot();
    let mut screenshot = ScreenshotHide::default();
    let mut lifecycle = Lifecycle::default();
    let mut surface: Option<Surface> = None;
    let mut system_motion = system_animations_enabled();
    let mut invalid_state = false;
    let mut reopen_state = IslandState::Collapsed;
    let wake = sender.clone();
    let mut notice_projection = NoticeProjection::new(super::island_messages::IslandMessages::new(move || {
        let _ = wake.send(Signal::Source(SourceEvent::Refresh));
    }));
    // 胶囊/hover 锚点插入序：跨刷新保留，新锚点只追加到右端。
    let mut anchor_order = AnchorOrder::default();

    loop
    {
        let visibility = island_visibility(&projection.preferences, invalid_state, &policy, screenshot.is_hidden());
        if let Some(error) = recovery.take()
        {
            if let Some(old) = surface.take()
            {
                reopen_state = old.window.state();
                drop(old); // HWND 内持有指向设备/绘制器的指针，必须先销毁。
            }
            drop((painter, devices));
            if recovery.cooldown_active(Instant::now())
            {
                return Err(format!("设备重建后再次丢失：{error}"));
            }
            crate::log_warn!("原生浮岛：设备已失效，重建本线程设备链：{error}");
            (devices, painter) = graphics()?;
            painter.apply_theme_font(Some(&app), &projection.preferences).map_err(|e|e.to_string())?;
            recovery.record_rebuild(Instant::now());
            lifecycle = Lifecycle::default();
        }
        if Instant::now() >= retry_open_at && lifecycle.reconcile(visibility, false, false) == LifecycleAction::Open
        {
            match open_surface(&app, &sender, &projection, &notice_projection.notices, reopen_state, &mut painter, &mut devices, visibility.visible(), &mut anchor_order)
            {
                Ok(next) => surface = Some(next),
                Err(error) if device_lost(&error) => { recovery.request(error); continue; }
                Err(error) if recovery.cooldown_active(Instant::now()) => return Err(format!("图形设备重建后创建浮岛失败：{error}")),
                Err(error) =>
                {
                    crate::log_warn!("原生浮岛：创建窗口失败，稍后重试：{error}");
                    lifecycle = Lifecycle::default();
                    retry_open_at = Instant::now() + Duration::from_secs(2);
                }
            }
        }
        let mut topology_changed = false;
        if let Some(s) = surface.as_ref()
        {
            if let Err(error) = s.window.pump_for(8)
            {
                if device_lost(&error) { recovery.request(error); }
                else { crate::log_warn!("原生浮岛：处理帧失败：{error}"); }
            }
            for a in s.window.drain_actions()
            {
                persist(&app, s.window.hwnd.0 as isize, &s.window, &mut notice_projection.messages, &mut projection, &mut session_folds, a);
            }
            let changes = s.window.take_runtime_changes();
            topology_changed = changes.0;
            if changes.1
            {
                system_motion = system_animations_enabled();
                s.window.set_motion_enabled(effective_motion(&projection.preferences, system_motion));
            }
        }
        if recovery.is_pending() { continue; } // 尚未出队任何同步请求。
        if topology_changed
        {
            reopen_state = surface.as_ref().map(|s| s.window.state()).unwrap_or(IslandState::Collapsed);
            drop(surface.take());
            lifecycle.window_open = false;
            lifecycle.window_visible = false;
        }

        let reading = surface.as_ref().is_some_and(|s| s.window.state() != IslandState::Collapsed);
        let now = now_millis();
        let deadline_due = notice_projection.deadline_due(now);
        if deadline_due
        {
            notice_projection.refresh(now, reading);
        }
        let signal = match receiver.recv_timeout(Duration::from_millis(16)) {
            Ok(Signal::SpectrumReady(slot)) => slot.lock().unwrap_or_else(|e|e.into_inner()).take().map(|bins| Signal::Source(SourceEvent::Spectrum(bins))).ok_or(mpsc::RecvTimeoutError::Timeout),
            signal => signal,
        };
        let mut refresh = deadline_due;
        let mut policy_event = false;
        match signal
        {
            Ok(Signal::Shutdown) | Err(mpsc::RecvTimeoutError::Disconnected) =>
            {
                let _ = lifecycle.shutdown();
                break;
            }
            Ok(Signal::Preferences(p)) =>
            {
                // 快速连续点击时，队首回包可能早于最后一次同步保存；不要倒退到旧偏好。
                let changed=|p:&ApplicationPreferences|p.island_weather_source!=projection.preferences.island_weather_source || p.island_weather_city_id!=projection.preferences.island_weather_city_id || p.island_enabled!=projection.preferences.island_enabled || p.island_card_order!=projection.preferences.island_card_order;
                let notified_change=changed(&p); // 即使已快速切回 A，中间 B 的通知也要作废旧 A 批次。
                let p = app.state::<crate::preferences::SettingsState>().preferences().unwrap_or(p);
                if notified_change || changed(&p) {
                    weather_epoch.invalidate();card_reads.require("official.weather");
                }
                let previous = std::mem::replace(&mut projection.preferences, p);
                session_folds.apply(&mut projection, &previous);
                refresh = true;
            }
            Ok(Signal::Policy(p)) =>
            {
                policy = p;
                policy_event = true;
            }
            Ok(Signal::SpectrumReady(_)) => unreachable!("频谱槽已在出队时取走"),
            Ok(Signal::WeatherReady) => {
                // 同一份权威预报：只贴到匹配绑定与活动卡，不重读磁盘、不重建整包。
                for forecast in super::resident::take_island_weather_forecasts() {
                    let Some(value) = projection.apply_weather_event(&forecast).cloned() else { continue };
                    weather_epoch.invalidate();
                    if let Some(s) = surface.as_ref()
                        && let Err(error) = s.window.replace_card_body("official.weather", Body::weather(&value, chrono::Utc::now()))
                    {
                        if device_lost(&error) { recovery.request(error); } else { crate::log_warn!("浮岛天气卡更新失败：{error}"); }
                    }
                }
            }
            Ok(Signal::MusicChanged(pending)) => {
                pending.store(false,std::sync::atomic::Ordering::Release);
                projection.music = island_sources::project_music();
                refresh = true; // 音乐事件不重读天气、收集目录与缩略图。
            }
            Ok(Signal::CardChanged(id)) => { if id=="official.weather" {weather_epoch.invalidate();} if projection.cards.iter().any(|c|c.id==id) { card_reads.require(id); } }
            Ok(Signal::CardLoaded(id,binding,started,loaded)) => {
                card_reads.finish_read();
                // 不清 card_reads：在途时到达的配置变化仍须启动下一批读取。
                let p=&projection.preferences;
                if id=="official.weather" && (binding.0!=p.island_weather_source || binding.1!=p.island_weather_city_id) {card_reads.require(id);}
                if (id!="official.weather" || weather_epoch.accepts(started,&binding,p)) && !card_reads.is_required(&id) && let Some(card)=projection.cards.iter_mut().find(|c|c.id==id) {
                    match loaded {Ok(mut data)=>{
                        let body=match &mut data {
                            CardBody::Weather(value)=>Some(Body::weather(value,chrono::Utc::now())),
                            CardBody::Collect { items,collapsed_count }=>{*collapsed_count=(p.island_collect_collapsed_count as usize).clamp(1,10); Some(Body::Collect {items:items.clone(),limit:*collapsed_count})},
                            _=>None,
                        };card.body=data;
                        if let (Some(surface),Some(body))=(&surface,body) && let Err(error)=surface.window.replace_card_body(id,body) { if device_lost(&error){recovery.request(error);}else{crate::log_warn!("浮岛卡片更新失败：{error}");} }
                    },Err(e)=>crate::log_warn!("浮岛 {id} 更新失败：{e}")}
                }
            }
            Ok(Signal::Source(SourceEvent::Spectrum(bins))) =>
            {
                if projection.music.view.bins != bins {
                    if let Some(s) = surface.as_ref() && let Err(error) = s.window.update_spectrum(&bins) {
                        if device_lost(&error) { recovery.request(error); } else { crate::log_warn!("浮岛频谱更新失败：{error}"); }
                    }
                    projection.music.view.bins = bins;
                }
            }
            Ok(Signal::Drop(kind)) =>
            {
                if let Some(s) = &surface
                {
                    s.window.set_drop_kind(kind);
                }
            }
            Ok(Signal::SetState(request, reply)) =>
            {
                let result = match request
                {
                    Err(error) =>
                    {
                        invalid_state = true;
                        if let Some(surface) = &surface
                        {
                            surface.window.set_visible(false);
                        }
                        Err(error)
                    }
                    Ok(name) =>
                    {
                        let state = match name.as_str()
                        {
                            "collapsed" => Ok(IslandState::Collapsed),
                            "hover" => Ok(IslandState::Compact),
                            "expanded" => Ok(IslandState::Expanded),
                            _ => Err("未知岛状态".to_string()),
                        };
                        match state
                        {
                            Ok(state) =>
                            {
                                invalid_state = false;
                                surface.as_ref().ok_or("原生浮岛尚未创建".to_string()).and_then(|surface| surface.window.switch(state, "兼容命令").map_err(|error| {
                                    let message = error.to_string();
                                    if device_lost(&error) { recovery.request(error); }
                                    message
                                }))
                            }
                            Err(error) =>
                            {
                                invalid_state = true;
                                if let Some(surface) = &surface
                                {
                                    surface.window.set_visible(false);
                                }
                                Err(error)
                            }
                        }
                    }
                };
                let _ = reply.send(result);
            }
            Ok(Signal::BeginDrag(reply)) =>
            {
                let result = surface.as_ref().ok_or("原生浮岛尚未创建".to_string()).and_then(|s| s.window.begin_drag_now().map_err(|e| e.to_string()));
                let _ = reply.send(result);
            }
            Ok(Signal::CursorInside(reply)) =>
            {
                let result = surface.as_ref().ok_or("原生浮岛尚未创建".to_string()).and_then(|s| s.window.cursor_inside().map_err(|e| e.to_string()));
                let _ = reply.send(result);
            }
            Ok(Signal::Source(SourceEvent::PluginMessage(message))) =>
            {
                let now = now_millis();
                let reading = surface.as_ref().is_some_and(|s| s.window.state() != IslandState::Collapsed);
                let _ = notice_projection.receive(message, visibility.visible(), now, reading);
                refresh = true;
            }
            Ok(Signal::Source(SourceEvent::Refresh)) => match island_sources::project(&app)
            {
                Ok(next) =>
                {
                    weather_epoch.invalidate(); // 此次完整重投影已包含当前绑定的初读。
                    let previous = std::mem::replace(&mut projection, next).preferences;
                    session_folds.apply(&mut projection, &previous);
                    notice_projection.refresh(now, reading);
                    refresh = true;
                }
                Err(e) => crate::log_warn!("原生浮岛：重读投影失败：{e}"),
            },
            Ok(Signal::Screenshot(hidden)) =>
            {
                screenshot.set(hidden);
            }
            Err(mpsc::RecvTimeoutError::Timeout) =>
            {}
        }
        if let Some(id)=card_reads.start_next(|id| projection.cards.iter().any(|c|c.id==id)) {
            let started=weather_epoch.0;
            let app=app.clone();let p=projection.preferences.clone();let sender=sender.clone();
            std::thread::spawn(move||{
                let read=std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| if id=="official.weather" {
                    Ok(CardBody::Weather(island_sources::project_weather(&app,&p).unwrap_or_else(||serde_json::json!({}))))
                } else {island_sources::project_collect(&app,p.island_collect_collapsed_count as usize).map(|(items,collapsed_count)| CardBody::Collect{items,collapsed_count})})).unwrap_or_else(|_|Err("卡片读取中断".into()));
                let _=sender.send(Signal::CardLoaded(id,(p.island_weather_source,p.island_weather_city_id),started,read));
            });
        }
        if screenshot.is_hidden()
        {
            let foreground = crate::backend::platform::windows::refresh_policy::screenshot_foreground();
            screenshot.update(foreground, Instant::now());
        }
        let visibility = island_visibility(&projection.preferences, invalid_state, &policy, screenshot.is_hidden());
        // 退回胶囊就丢弃「记忆收起状态」关闭的卡的本次选择：下次展开按默认收起重算。
        if surface.as_ref().is_some_and(|s| s.window.state() == IslandState::Collapsed) && !session_folds.is_empty()
        {
            session_folds.discard(&mut projection);
            refresh = true;
        }
        // 依据绘制器已采纳的字体，而非可能在另一条信号中更新的投影快照。
        if refresh {
            match painter.apply_theme_font(Some(&app), &projection.preferences) {
                Ok(changed) => {
                    if changed {
                        if let Some(s) = surface.as_ref() { s.window.invalidate_font(); }
                        refresh = true;
                    }
                }
                Err(error) => crate::log_warn!("浮岛绘制器切换字体失败：{error}"),
            }
        }
        match lifecycle.reconcile(visibility, refresh, policy_event)
        {
            LifecycleAction::Open =>
            {
                lifecycle.window_open = false; // 统一由下一轮的 Open 分支创建和处理失败。
            }
            LifecycleAction::Refresh =>
            {
                if let Some(s) = surface.as_mut()
                {
                    s.window.set_motion_enabled(effective_motion(&projection.preferences, system_motion));
                    let reading = s.window.state() != IslandState::Collapsed;
                    if let Err(error) = build_config(&projection, &notice_projection.notices, reading, &mut painter, &mut anchor_order).and_then(|config| s.window.replace(config, theme_with_overrides(&projection.preferences)))
                    {
                        if device_lost(&error) { recovery.request(error); }
                        else { crate::log_warn!("原生浮岛：刷新失败：{error}"); }
                    }
                }
            }
            LifecycleAction::Show =>
            {
                if let Some(s) = &surface
                {
                    s.window.set_visible(true);
                }
            }
            LifecycleAction::Hide =>
            {
                notice_projection.hide();
                if let Some(s) = &surface
                {
                    s.window.set_visible(false);
                }
            }
            LifecycleAction::ReassertTopmost =>
            {
                if let Some(s) = &surface
                {
                    s.window.reassert_topmost();
                }
            }
            LifecycleAction::None | LifecycleAction::Close =>
            {}
        }
    }
    Ok(()) // 先析构 surface，再析构 painter/devices，外层最后解除 OLE。
}

#[cfg(test)]
mod tests
{
    use super::*;
    #[test]
    fn screenshot_hiding_requires_release_and_opt_in() {
        for debug in [true,false] { for pref in [true,false] { assert_eq!(screenshot_hide_enabled(debug,pref), !debug && pref); } }
    }
    #[test]
    fn island_visibility_combines_enabled_and_policy() {
        let mut preferences = ApplicationPreferences { island_enabled: true, island_hide_on_fullscreen: true, ..Default::default() };
        let mut policy = crate::backend::platform::windows::refresh_policy::ForegroundSnapshot::default();
        policy.locked = Some(false);
        policy.fullscreen = Some(false);
        assert!(island_visibility(&preferences, false, &policy, false).visible());
        assert!(!island_visibility(&preferences, true, &policy, false).visible(), "无效状态强制隐藏");
        policy.locked = Some(true);
        assert!(!island_visibility(&preferences, false, &policy, false).visible(), "锁屏优先隐藏");
        policy.locked = Some(false);
        policy.fullscreen = Some(true);
        assert!(!island_visibility(&preferences, false, &policy, false).visible(), "全屏按偏好隐藏");
        preferences.island_enabled = false;
        policy.fullscreen = Some(false);
        assert!(!island_visibility(&preferences, false, &policy, false).visible(), "关闭浮岛即不可见");
    }
    #[test]
    fn screenshot_hide_state_clears_after_foreground_or_timeout() {
        let start = Instant::now();
        let mut state = ScreenshotHide::default();
        state.set_at(true, start);
        state.update(false, start);
        assert!(state.is_hidden(), "未见前台时等待恢复");
        state.update(true, start + Duration::from_millis(100));
        state.update(false, start + Duration::from_millis(200));
        assert!(!state.is_hidden(), "见过前台且前台消失后恢复显示");
        state.set_at(true, start);
        state.update(false, start + Duration::from_millis(1_199));
        assert!(state.is_hidden());
        state.update(false, start + Duration::from_millis(1_200));
        assert!(!state.is_hidden());
        state.set(true);
        state.set(false);
        assert!(!state.is_hidden());
    }
    #[test]
    fn pending_card_reads_serialize_and_keep_inflight_requirements() {
        let mut reads = PendingCardReads::default();
        reads.require("official.weather");
        reads.require("official.collect-box");
        reads.require("official.weather");
        assert_eq!(reads.start_next(|_| true), Some("official.collect-box".into()), "待读按 id 排序且一次只取一张");
        assert!(reads.start_next(|_| true).is_none(), "在途读取未回包时不再启动第二张");
        assert!(reads.is_required("official.weather"), "在途时到达的配置变化仍保留在待读集合");
        reads.finish_read();
        assert_eq!(reads.start_next(|id| id != "official.weather"), None, "卡片已移除时只出队不启动读取");
        assert!(!reads.is_required("official.weather"));
        reads.require("official.weather");
        assert_eq!(reads.start_next(|_| true), Some("official.weather".into()));
    }
    #[test]
    fn notice_projection_deadline_is_due_and_hide_clears_it() {
        let mut projection = NoticeProjection { messages: super::super::island_messages::IslandMessages::new(|| {}), notices: Vec::new(), deadline: Some(50) };
        assert!(!projection.deadline_due(49));
        assert!(projection.deadline_due(50));
        projection.hide();
        assert!(!projection.deadline_due(100));
        assert!(projection.notices.is_empty());
    }
    #[test]
    fn surface_recovery_requests_once_and_respects_rebuild_cooldown() {
        let start = Instant::now();
        let mut recovery = SurfaceRecovery::default();
        assert!(!recovery.is_pending() && !recovery.cooldown_active(start));
        recovery.request(windows::core::Error::new(windows::Win32::Foundation::E_FAIL, "设备丢失"));
        assert!(recovery.is_pending());
        assert!(recovery.take().is_some());
        assert!(!recovery.is_pending());
        recovery.record_rebuild(start);
        assert!(recovery.cooldown_active(start + Duration::from_secs(9)));
        assert!(!recovery.cooldown_active(start + Duration::from_secs(10)));
    }
    #[test]
    fn card_fold_survives_reprojection_without_writing_session_only_choices()
    {
        let id = "official.music-control";
        let mut p = IslandProjection { preferences: Default::default(), cards: vec![island_sources::CardProjection { id: id.into(), title: "音乐".into(), collapsed: false, body: CardBody::Music }], music: Default::default(), messages: vec![] };
        p.preferences.island_card_collapse_memory.insert(id.into(), false);
        let previous = p.preferences.clone();
        let mut session = std::collections::HashMap::from([(id.into(), true)]);
        refresh_card_folds(&mut p, &previous, &mut session);
        assert!(p.cards[0].collapsed && !p.preferences.island_card_collapsed.contains_key(id));
        p.preferences.island_card_collapse_memory.insert(id.into(), true);
        refresh_card_folds(&mut p, &previous, &mut session);
        assert!(!p.cards[0].collapsed && session.is_empty());
        // 默认开启记忆：模拟保存已完成但旧卡片投影先到，必须采用已保存偏好而非旧卡片。
        p.preferences.island_card_collapse_memory.clear();
        let stale = p.preferences.clone();
        p.preferences.island_card_collapsed.insert(id.into(), true);
        p.cards[0].collapsed = false;
        refresh_card_folds(&mut p, &stale, &mut session);
        assert!(p.cards[0].collapsed);
    }
    /// 记忆关闭的卡只在本次展开内保持：退回胶囊后按「默认收起」重算，不再沿用上一次展开的选择。
    #[test]
    fn capsule_return_drops_session_only_folds()
    {
        let id = "official.weather";
        let mut p = IslandProjection { preferences: Default::default(), cards: vec![island_sources::CardProjection { id: id.into(), title: "天气".into(), collapsed: false, body: CardBody::Weather(serde_json::Value::Null) }], music: Default::default(), messages: vec![] }; // 本次展开里用户点开了这张卡。
        p.preferences.island_card_collapse_memory.insert(id.into(), false); // 设置里关掉了记忆。
        p.preferences.island_card_default_collapsed.insert(id.into(), true); // 默认收起。
        let mut session = std::collections::HashMap::from([(id.into(), false)]); // 只在本次展开有效的选择。
        drop_session_folds(&mut p, &mut session);
        assert!(session.is_empty(), "退回胶囊丢弃会话选择");
        assert!(p.cards[0].collapsed, "下次展开按默认收起重建");
    }

    #[test]
    fn lost_surface_answers_queued_commands_before_shutdown()
    {
        let (send, receive) = mpsc::channel();
        let (state, state_reply) = mpsc::sync_channel(1);
        let (drag, drag_reply) = mpsc::sync_channel(1);
        let (cursor, cursor_reply) = mpsc::sync_channel(1);
        for signal in [Signal::SetState(Ok("expanded".into()), state), Signal::BeginDrag(drag), Signal::CursorInside(cursor), Signal::Shutdown]
        {
            send.send(signal).unwrap();
        }
        answer_without_surface(receive, "设备不可用");
        assert_eq!(state_reply.try_recv().unwrap().unwrap_err(), "设备不可用");
        assert_eq!(drag_reply.try_recv().unwrap().unwrap_err(), "设备不可用");
        assert_eq!(cursor_reply.try_recv().unwrap().unwrap_err(), "设备不可用");
    }

    fn v() -> Visibility { Visibility { enabled: true, hide_on_fullscreen: true, locked: Some(false), fullscreen: Some(false), screenshot: false } }
    #[test]
    fn lifecycle_hot_update_does_not_recreate()
    {
        let mut l = Lifecycle::default();
        assert_eq!(l.reconcile(v(), true, false), LifecycleAction::Open);
        assert_eq!(l.reconcile(v(), true, false), LifecycleAction::Refresh);
    }
    #[test]
    fn suppression_only_hides_and_shutdown_closes_once()
    {
        let mut l = Lifecycle::default();
        assert_eq!(l.reconcile(v(), false, false), LifecycleAction::Open);
        let mut x = v();
        x.locked = Some(true);
        assert_eq!(l.reconcile(x, false, true), LifecycleAction::Hide);
        assert!(l.window_open);
        assert_eq!(l.shutdown(), LifecycleAction::Close);
        assert_eq!(l.shutdown(), LifecycleAction::None);
    }
    #[test]
    fn unknown_policy_keeps_visible_and_policy_reasserts_topmost()
    {
        let mut l = Lifecycle::default();
        assert_eq!(l.reconcile(v(), false, false), LifecycleAction::Open);
        let mut x = v();
        x.locked = None;
        x.fullscreen = None;
        assert_eq!(l.reconcile(x, false, true), LifecycleAction::ReassertTopmost);
    }
}

#[cfg(test)]
#[test]
fn island_weather_rejects_only_old_reads_even_after_rebinding_to_same_city(){
    let mut epoch=WeatherReadEpoch::default();
    let a=("foreca".to_string(),"A".to_string()); let b=("foreca".to_string(),"B".to_string());
    let mut p=ApplicationPreferences{island_enabled:true,island_weather_source:a.0.clone(),island_weather_city_id:a.1.clone(),..Default::default()};
    let first=epoch.0;epoch.invalidate();let mut visible="event A"; // 同绑定先收到权威新值。
    if epoch.accepts(first,&a,&p){visible="stale A";}assert_eq!(visible,"event A");
    epoch.invalidate();let configured=epoch.0; // 同城配置变化后新发起的读取可以清空旧天气。
    if epoch.accepts(configured,&a,&p){visible="credentials removed";}assert_eq!(visible,"credentials removed");
    let old_a=epoch.0;p.island_weather_city_id=b.1.clone();epoch.invalidate();let old_b=epoch.0;
    assert!(!epoch.accepts(old_a,&a,&p));assert!(epoch.accepts(old_b,&b,&p));
    p.island_weather_city_id=a.1.clone();epoch.invalidate(); // A→B→A
    assert!(!epoch.accepts(old_a,&a,&p) && !epoch.accepts(old_b,&b,&p));assert!(epoch.accepts(epoch.0,&a,&p));
}

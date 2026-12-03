//! 正式原生浮岛运行时：连接既有业务投影、偏好、系统可见性策略与原生 HWND。
//! 业务事实始终由 `island_sources` 单向读取；本模块不复制消息、媒体、天气、收集箱或插件服务。

use std::{
    sync::{Arc, Mutex, OnceLock, mpsc},
    time::{Duration, Instant},
};

use chrono::Timelike;
use tauri::{AppHandle, Emitter, Listener, Manager};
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
        island::{IslandCard, IslandConfig, IslandEdge, IslandState, IslandWindow, RuntimeAction},
        island_content::{CapsuleInput, MessageInput, MusicInput},
        painter::Painter,
        presentation::device_loss::device_lost,
    },
};

use super::island::{ProductionBody as Body, ProductionHover as Hover, ProductionMessageRow as MessageRow, ProductionMusic as Music};
use super::island_sources::{self, CardBody, IslandAction, IslandProjection, SourceEvent};

#[derive(Debug)]
enum Signal
{
    Preferences(ApplicationPreferences),
    Policy(ForegroundSnapshot),
    Source(SourceEvent),
    Drop(usize),
    Screenshot(bool),
    SetState(Result<String, String>, mpsc::SyncSender<Result<(), String>>),
    BeginDrag(mpsc::SyncSender<Result<(bool, f64), String>>),
    CursorInside(mpsc::SyncSender<Result<bool, String>>),
    Shutdown,
}

struct RuntimeDropPort
{
    inner: crate::backend::app::desktop_drop::AppDesktopDrop,
    sender: mpsc::Sender<Signal>,
}
impl crate::backend::drop_bridge::IslandDropPort for RuntimeDropPort
{
    fn collect_accepting(&self) -> bool { crate::backend::drop_bridge::IslandDropPort::collect_accepting(&self.inner) }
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
    pub fn set_screenshot_hidden(&self, hidden: bool) { let _ = self.sender.send(Signal::Screenshot(hidden)); }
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
    let runtime = Arc::new(NativeIslandRuntime { sender: sender.clone(), join: Mutex::new(None) });
    *active().lock().unwrap_or_else(|e| e.into_inner()) = Some(Arc::downgrade(&runtime));
    for &event in island_sources::SOURCE_EVENTS
    {
        let sender = sender.clone();
        let name = event.to_string();
        let _ = app.listen(event, move |event| {
            if let Some(source) = island_sources::source_event(&name, event.payload())
            {
                let _ = sender.send(Signal::Source(source));
            }
        });
    }
    {
        let sender = sender.clone();
        let _ = app.listen("desktop-refresh-policy-changed", move |_| {
            let _ = sender.send(Signal::Policy(crate::backend::platform::windows::refresh_policy::foreground_snapshot()));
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

fn build_config(projection: &IslandProjection, local_messages: &super::island_messages::IslandMessages, plugin_notices: &[super::island_messages::PluginNotice], reading: bool, painter: &mut Painter) -> windows::core::Result<IslandConfig>
{
    let p = &projection.preferences;
    let music_visible = p.island_anchor_visible.get("music").copied().unwrap_or(true);
    let message_visible = p.island_anchor_visible.get("message").copied().unwrap_or(true);
    let lyric = projection.music.view.current_lyric.and_then(|i| projection.music.view.lyrics.get(i)).map(|line| line.0.clone());
    let input = CapsuleInput {
        clock: format!("{:02}:{:02}", chrono::Local::now().hour(), chrono::Local::now().minute()),
        music: MusicInput { session: music_visible && projection.music.view.has_session, playing: projection.music.view.playback == "playing", lyric, title: (!projection.music.view.title.is_empty()).then(|| projection.music.view.title.clone()) },
        messages: if message_visible
        {
            island_sources::message_input(&projection.messages, plugin_notices, now_millis(), reading)
        }
        else
        {
            MessageInput::default()
        },
        plugins: island_sources::plugin_anchors(projection, local_messages).into_iter().filter(|plugin| crate::contracts::settings::island_plugin_anchor_visible(p, &plugin.component_id)).map(|plugin| plugin.text).collect(),
    };
    let mut combined = projection.messages.iter().map(|m| (m.received_at_ms, (m.source.clone(), m.content.clone(), String::new()), format!("native:{}", m.id), false)).chain(plugin_notices.iter().map(|m| (m.received_at_ms, (m.component_id.clone(), m.text.clone(), String::new()), m.key.clone(), m.uri.is_some()))).collect::<Vec<_>>();
    combined.sort_by_key(|item| std::cmp::Reverse(item.0));
    combined.truncate(5);
    let notices = combined.iter().map(|item| item.1.clone()).collect();
    let mut hover = Hover::new(input, notices, projection.music.view.artist.clone(), projection.music.view.source.clone());
    hover.media_controls = projection.music.view.enabled;
    hover.media_session = projection.music.session_id.clone();
    hover.notice_ids = combined.iter().map(|item| item.2.clone()).collect();
    hover.notice_links = combined.iter().map(|item| item.3).collect();
    let capsule = hover.refresh(matches!(edge(&p.island_edge), IslandEdge::Left | IslandEdge::Right), |s, n| painter.measure_caption_width(s, n, 400))?;
    let rows = MessageRow::recent(projection.messages.clone(), chrono::Local::now(), |s| painter.measure(s, 12., 400, 304.))?;
    let mut cards = Vec::new();
    for card in &projection.cards
    {
        let body = match &card.body
        {
            CardBody::Music => Body::Music(Music::projected(&projection.music)),
            CardBody::Weather(value) => Body::weather(value, chrono::Utc::now()),
            CardBody::Collect { items, collapsed_count } => Body::Collect { items: items.clone(), limit: *collapsed_count },
            CardBody::Messages => Body::Messages(rows.clone()),
            CardBody::Plugin(plugin) => Body::Plugin(if plugin.summary.is_empty() { plugin.name.clone() } else { plugin.summary.clone() }),
        };
        cards.push(IslandCard::prepared(&card.id, &card.title, body, card.collapsed));
    }
    if cards.is_empty()
    {
        cards.push(IslandCard::prepared("official.empty", "浮岛", Body::Plugin("暂无卡片".into()), false));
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

fn open_surface(app: &AppHandle, sender: &mpsc::Sender<Signal>, projection: &IslandProjection, local_messages: &super::island_messages::IslandMessages, plugin_notices: &[super::island_messages::PluginNotice], state: IslandState, painter: &mut Painter, devices: &mut Devices, visible: bool) -> windows::core::Result<Surface>
{
    let (px, dip, dpi) = primary_work().map_err(|e| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, e))?;
    let config = build_config(projection, local_messages, plugin_notices, state != IslandState::Collapsed, painter)?;
    let window = IslandWindow::open(config, state, super::theme::resolve(&projection.preferences), painter, devices, px, dip, dpi)?;
    let drop = window.register_drop(Arc::new(RuntimeDropPort { inner: crate::backend::app::desktop_drop::AppDesktopDrop { app: app.clone() }, sender: sender.clone() })).map_err(|e| crate::log_warn!("原生浮岛：OLE 注册降级：{e}")).ok();
    window.use_authoritative_actions();
    window.set_motion_enabled(effective_motion(&projection.preferences, system_animations_enabled()));
    window.set_visible(visible);
    Ok(Surface { _drop: drop, window })
}

fn start_collect_drag(app: &AppHandle, name: String)
{
    let Ok(prepared) = crate::backend::commands::desktop_item::execute_prepare_collect_drag(app, vec![name])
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
    let _ = crate::backend::commands::desktop_item::execute_start_desktop_item_drag(app, &state, prepared.token, crate::contracts::WorkspacePoint { left: 0., top: 0. });
}

fn persist(app: &AppHandle, local_messages: &mut super::island_messages::IslandMessages, action: RuntimeAction)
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
        RuntimeAction::DragCollect(name) =>
        {
            start_collect_drag(app, name);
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
            if current.island_card_collapse_memory.get(&id) == Some(&false)
            {
                return;
            }
            let mut flags = current.island_card_collapsed;
            flags.insert(id, collapsed);
            let _ = crate::backend::commands::island::save_island_card_collapsed(app.clone(), flags);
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

fn run_surfaces(app: AppHandle, receiver: &mpsc::Receiver<Signal>, sender: mpsc::Sender<Signal>) -> Result<(), String>
{
    let (mut devices, mut painter) = graphics()?;
    let mut projection = island_sources::project(&app)?;
    let mut recovery = None;
    let mut last_rebuild: Option<Instant> = None;
    let mut retry_open_at = Instant::now(); // 显示器暂不可用等非设备错误不应永久停用。
    let mut policy = crate::backend::platform::windows::refresh_policy::foreground_snapshot();
    let mut screenshot = false;
    let mut screenshot_at = None;
    let mut screenshot_seen = false;
    let mut lifecycle = Lifecycle::default();
    let mut surface: Option<Surface> = None;
    let mut system_motion = system_animations_enabled();
    let mut invalid_state = false;
    let mut reopen_state = IslandState::Collapsed;
    let wake = sender.clone();
    let mut local_messages = super::island_messages::IslandMessages::new(move || {
        let _ = wake.send(Signal::Source(SourceEvent::Refresh));
    });
    let mut plugin_notices = local_messages.view(now_millis(), false);
    let mut message_deadline = local_messages.next_deadline(now_millis(), false);

    loop
    {
        let visibility = Visibility { enabled: projection.preferences.island_enabled && !invalid_state, hide_on_fullscreen: projection.preferences.island_hide_on_fullscreen, locked: policy.locked, fullscreen: policy.fullscreen, screenshot };
        if let Some(error) = recovery.take()
        {
            if let Some(old) = surface.take()
            {
                reopen_state = old.window.state();
                drop(old); // HWND 内持有指向设备/绘制器的指针，必须先销毁。
            }
            drop((painter, devices));
            if last_rebuild.is_some_and(|t| t.elapsed() < Duration::from_secs(10))
            {
                return Err(format!("设备重建后再次丢失：{error}"));
            }
            crate::log_warn!("原生浮岛：设备已失效，重建本线程设备链：{error}");
            (devices, painter) = graphics()?;
            last_rebuild = Some(Instant::now());
            lifecycle = Lifecycle::default();
        }
        if Instant::now() >= retry_open_at && lifecycle.reconcile(visibility, false, false) == LifecycleAction::Open
        {
            match open_surface(&app, &sender, &projection, &local_messages, &plugin_notices, reopen_state, &mut painter, &mut devices, visibility.visible())
            {
                Ok(next) => surface = Some(next),
                Err(error) if device_lost(&error) => { recovery = Some(error); continue; }
                Err(error) if last_rebuild.is_some_and(|t| t.elapsed() < Duration::from_secs(10)) => return Err(format!("图形设备重建后创建浮岛失败：{error}")),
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
                if device_lost(&error) { recovery = Some(error); }
                else { crate::log_warn!("原生浮岛：处理帧失败：{error}"); }
            }
            for a in s.window.drain_actions()
            {
                persist(&app, &mut local_messages, a);
            }
            let changes = s.window.take_runtime_changes();
            topology_changed = changes.0;
            if changes.1
            {
                system_motion = system_animations_enabled();
                s.window.set_motion_enabled(effective_motion(&projection.preferences, system_motion));
            }
        }
        if recovery.is_some() { continue; } // 尚未出队任何同步请求。
        if topology_changed
        {
            reopen_state = surface.as_ref().map(|s| s.window.state()).unwrap_or(IslandState::Collapsed);
            drop(surface.take());
            lifecycle.window_open = false;
            lifecycle.window_visible = false;
        }

        let reading = surface.as_ref().is_some_and(|s| s.window.state() != IslandState::Collapsed);
        let now = now_millis();
        let deadline_due = message_deadline.is_some_and(|deadline| deadline <= now);
        if deadline_due
        {
            plugin_notices = local_messages.view(now, reading);
            message_deadline = local_messages.next_deadline(now, reading);
        }
        let signal = receiver.recv_timeout(Duration::from_millis(16));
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
                projection.preferences = p;
                refresh = true;
            }
            Ok(Signal::Policy(p)) =>
            {
                policy = p;
                policy_event = true;
            }
            Ok(Signal::Source(SourceEvent::Spectrum(bins))) =>
            {
                projection.music.view.bins = bins;
                refresh = true;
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
                                    if device_lost(&error) { recovery = Some(error); }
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
                let _ = local_messages.receive(message, visibility.visible());
                let now = now_millis();
                let reading = surface.as_ref().is_some_and(|s| s.window.state() != IslandState::Collapsed);
                plugin_notices = local_messages.view(now, reading);
                message_deadline = local_messages.next_deadline(now, reading);
                refresh = true;
            }
            Ok(Signal::Source(SourceEvent::Refresh)) => match island_sources::project(&app)
            {
                Ok(next) =>
                {
                    projection = next;
                    let ids = projection.cards.iter().filter_map(|c| if matches!(c.body, CardBody::Plugin(_)) { Some(c.id.as_str()) } else { None }).collect::<Vec<_>>();
                    local_messages.retain_summaries(ids);
                    refresh = true;
                }
                Err(e) => crate::log_warn!("原生浮岛：重读投影失败：{e}"),
            },
            Ok(Signal::Screenshot(hidden)) =>
            {
                screenshot = hidden;
                if hidden
                {
                    screenshot_at = Some(Instant::now());
                    screenshot_seen = false;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) =>
            {}
        }
        if screenshot
        {
            let foreground = crate::backend::platform::windows::refresh_policy::screenshot_foreground();
            screenshot_seen |= foreground;
            if (!foreground && screenshot_seen) || screenshot_at.is_some_and(|at| at.elapsed() >= Duration::from_millis(1_200))
            {
                screenshot = false;
                screenshot_at = None;
            }
        }
        let visibility = Visibility { enabled: projection.preferences.island_enabled && !invalid_state, hide_on_fullscreen: projection.preferences.island_hide_on_fullscreen, locked: policy.locked, fullscreen: policy.fullscreen, screenshot };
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
                    if let Err(error) = build_config(&projection, &local_messages, &plugin_notices, reading, &mut painter).and_then(|config| s.window.replace(config, super::theme::resolve(&projection.preferences)))
                    {
                        if device_lost(&error) { recovery = Some(error); }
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
                local_messages.clear_hidden();
                plugin_notices.clear();
                message_deadline = None;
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

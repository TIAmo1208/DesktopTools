use serde::Serialize;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, OnceLock, mpsc};
use std::time::{Duration, Instant};
use windows::Media::Control::{GlobalSystemMediaTransportControlsSession as Session, GlobalSystemMediaTransportControlsSessionManager as SessionManager, GlobalSystemMediaTransportControlsSessionPlaybackStatus as PlaybackStatus};
#[path = "music_details.rs"]
pub mod details;

pub const MUSIC_SESSION_CHANGED_EVENT: &str = "music-session-changed";

static MEDIA_CACHE: Mutex<Option<serde_json::Value>> = Mutex::new(None); // 事件线程发布的唯一权威媒体快照。
static MEDIA_REVISION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0); // 媒体属性变化时使封面缓存失效。

/// 唤醒监听线程的系统事件或显式收敛请求。
#[derive(Clone, Copy)]
enum MonitorSignal
{
    CurrentSessionChanged,
    SessionsChanged,
    MediaPropertiesChanged,
    PlaybackInfoChanged,
    Converge,
}

impl MonitorSignal
{
    /// 这些信号可能先于播放器的最终媒体属性到达，需要短期收敛。
    fn starts_convergence(self) -> bool { !matches!(self, Self::MediaPropertiesChanged) }

    /// 属性事件已经更新缓存修订，其余信号强制读取完整媒体属性。
    fn force_properties(self) -> bool { matches!(self, Self::CurrentSessionChanged | Self::SessionsChanged | Self::PlaybackInfoChanged | Self::Converge) }
}

static MONITOR_SIGNAL: OnceLock<mpsc::SyncSender<MonitorSignal>> = OnceLock::new(); // 页面恢复和媒体动作复用监听线程。
const CONVERGENCE_DELAYS: [Duration; 3] = [Duration::from_millis(250), Duration::from_secs(1), Duration::from_secs(3)]; // 相对触发时刻的有限检查节奏。

/// 保存一次有限收敛过程的起点、下一期限和最近完整快照。
struct Convergence
{
    started: Instant,
    next: usize,
    previous: serde_json::Value,
}

impl Convergence
{
    /// 立即读取完成后，从 250ms 检查开始。
    fn new(previous: serde_json::Value) -> Self { Self { started: Instant::now(), next: 0, previous } }

    /// 下一次检查的绝对期限。
    fn deadline(&self) -> Instant { self.started + CONVERGENCE_DELAYS[self.next] }

    /// 连续相同或完成 3 秒检查后停止，否则推进到下一期限。
    fn observe(&mut self, current: &serde_json::Value) -> bool
    {
        if &self.previous == current
        {
            return false;
        }
        self.previous = current.clone();
        self.next += 1;
        self.next < CONVERGENCE_DELAYS.len()
    }
}

/// 页面读取缓存，不重复打开系统媒体属性与封面流。
pub fn snapshot() -> Result<serde_json::Value, String> { MEDIA_CACHE.lock().map_err(|_| "媒体缓存不可用".to_string())?.clone().ok_or_else(|| "媒体状态正在初始化".to_string()) }

/// 请求监听线程立即读取并开始有限收敛检查。
pub fn request_convergence()
{
    if let Some(sender) = MONITOR_SIGNAL.get()
    {
        let _ = sender.try_send(MonitorSignal::Converge);
    }
}

/// 有媒体会话时每秒复核一次：网易云不投递会话级属性/播放状态事件，停止依赖 30 秒兜底才能看到外部播放状态变化。
fn monitor_idle(has_media: bool) -> Duration { Duration::from_secs(if has_media { 1 } else { 2 }) }

// 保留 COM 会话对象并分配代次，避免同一应用的不同会话被视作同一目标。
static CURRENT_SESSION: Mutex<(u64, Option<Session>)> = Mutex::new((0, None));
/// 读取线程内缓存的当前会话属性：身份、属性版本、标题、艺人、封面。
type CachedProperties = (String, u64, String, String, Option<String>);
thread_local! { static PROPERTIES: std::cell::RefCell<Option<CachedProperties>> = const { std::cell::RefCell::new(None) }; }

/// 丢弃会话与属性缓存。播放器退出后会话对象仍然存在，缓存分支会绕开那个已经失败的 RPC，
/// 把旧曲目一直复活成「有会话」，所以读取失败时必须清掉。
fn forget_session_cache()
{
    PROPERTIES.with(|cache| *cache.borrow_mut() = None);
    CURRENT_SESSION.lock().unwrap_or_else(|error| error.into_inner()).1 = None;
}
static ACTION_BUSY: AtomicBool = AtomicBool::new(false); // 两个 transport 共用的单次命令门闩。
static SESSION_MANAGER: Mutex<Option<SessionManager>> = Mutex::new(None); // 会话身份仅在同一个管理器内稳定；空态会换实例。
static MANAGER_EPOCH: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0); // 管理器实例代次，变化时监听线程重新订阅。
static REFRESH_CLOCK: LazyLock<Instant> = LazyLock::new(Instant::now); // 管理器换代的限流时钟。
static LAST_REFRESH_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0); // 上次换代时刻（毫秒）。

/// 动作线程退出或展开时释放门闩，超时调用方不能提前放行另一动作。
struct ActionGuard;
impl Drop for ActionGuard
{
    /// 仅在实际动作线程结束后允许下一次命令。
    fn drop(&mut self) { ACTION_BUSY.store(false, Ordering::Release); }
}

// 在统一期限内等待 WinRT 操作，超时请求取消且不重放命令。
macro_rules! wait_media {
    ($operation:expr, $deadline:expr) => {{
        let operation = $operation?; // 本次可取消的 WinRT 操作。
        loop
        {
            if Instant::now() >= $deadline
            {
                let _ = operation.Cancel();
                break Err(windows::core::Error::new(windows::core::HRESULT(0x800705B4u32 as i32), "媒体操作超时，结果未确认"));
            }
            if operation.Status()?.0 != 0
            {
                break operation.GetResults();
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }};
}

/// 读取与动作共用同一管理器，初始化失败允许后续重试。
fn session_manager(deadline: Instant) -> windows::core::Result<SessionManager>
{
    if let Some(manager) = SESSION_MANAGER.lock().unwrap_or_else(|error| error.into_inner()).as_ref()
    {
        return Ok(manager.clone());
    }
    let manager = wait_media!(SessionManager::RequestAsync(), deadline)?; // 首次初始化的管理器。
    let mut slot = SESSION_MANAGER.lock().unwrap_or_else(|error| error.into_inner());
    if slot.is_none()
    {
        *slot = Some(manager);
        MANAGER_EPOCH.fetch_add(1, Ordering::AcqRel);
    }
    Ok(slot.as_ref().expect("媒体管理器已经初始化").clone())
}

/// 换一个管理器实例：长驻实例看不到之后才启动的播放器（实测开两个播放器后列表仍然为空）。
///
/// 空态每 3 秒最多换一次，避免无媒体时常驻线程反复建管理器。
fn refresh_session_manager(deadline: Instant) -> windows::core::Result<Option<SessionManager>>
{
    let now = REFRESH_CLOCK.elapsed().as_millis() as u64;
    let last = LAST_REFRESH_MS.load(Ordering::Relaxed);
    if now.saturating_sub(last) < 3_000
    {
        return Ok(None);
    }
    LAST_REFRESH_MS.store(now, Ordering::Relaxed);
    let manager = wait_media!(SessionManager::RequestAsync(), deadline)?;
    *SESSION_MANAGER.lock().unwrap_or_else(|error| error.into_inner()) = Some(manager.clone());
    MANAGER_EPOCH.fetch_add(1, Ordering::AcqRel);
    Ok(Some(manager))
}

/// 当前系统媒体会话的可序列化事实，不包含播放器推测值。
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MusicSnapshot
{
    pub session_id: String,          // 当前保留会话的实例代次。
    pub source: String,              // Windows 提供的来源身份。
    pub title: String,               // 媒体标题，缺失时为空。
    pub artist: String,              // 艺人，缺失时为空。
    pub playback: &'static str,      // 已确认的播放状态。
    pub can_previous: bool,          // 当前会话是否支持上一曲。
    pub can_play_pause: bool,        // 当前状态对应动作是否支持。
    pub can_next: bool,              // 当前会话是否支持下一曲。
    pub can_seek: bool,              // 当前会话是否声明可跳转播放位置；只读进度条据此决定能否拖动。
    pub seek_min_ms: Option<f64>,    // 系统给出的可跳转下界；缺失表示播放器没有给出区间。
    pub seek_max_ms: Option<f64>,    // 系统给出的可跳转上界；只有上下界有效且上界大于下界才算可拖动。
    pub artwork_url: Option<String>, // 当前封面数据 URL。
}

/// 在专用 WinRT 线程读取媒体，两个 transport 共用此入口。
fn read_snapshot(force_properties: bool) -> Result<serde_json::Value, String>
{
    struct ReadRequest
    {
        force_properties: bool,
        reply: mpsc::Sender<Result<serde_json::Value, String>>,
    }
    static WORKER: OnceLock<mpsc::SyncSender<ReadRequest>> = OnceLock::new(); // 每个进程只有一个有界读取队列。
    let worker = WORKER.get_or_init(|| {
        let (sender, receiver) = mpsc::sync_channel::<ReadRequest>(1); // 最多保留一次等待中的读取。
        std::thread::spawn(move || {
            use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
            let initialized = unsafe { RoInitialize(RO_INIT_MULTITHREADED) }; // WinRT 生命周期限定于工作线程。
            for request in receiver
            {
                let result = match &initialized
                {
                    Ok(()) => read_current_session(request.force_properties).map(|snapshot| serde_json::json!({ "media": snapshot })).map_err(|error| format!("读取媒体失败：{error}")),
                    Err(error) => Err(format!("初始化媒体控制失败：{error}")),
                }; // 初始化失败不能进入媒体 API。
                let _ = request.reply.send(result);
            }
            if initialized.is_ok()
            {
                unsafe { RoUninitialize() };
            }
        });
        sender
    }); // 惰性创建，不在未使用音乐功能时连接播放器。
    let (reply, response) = mpsc::channel(); // 当前调用独立的返回通道。
    worker.try_send(ReadRequest { force_properties, reply }).map_err(|_| "媒体读取仍在处理中".to_string())?;
    response.recv_timeout(Duration::from_secs(5)).map_err(|_| "媒体连接超时".to_string())?
}

/// 由 WinRT 事件唤醒读取；正常空闲时阻塞，仅故障和有限收敛使用超时等待。
pub fn start_monitor(app: tauri::AppHandle, read_preferences: crate::preferences::PreferencesReader)
{
    std::thread::spawn(move || {
        use windows::Foundation::TypedEventHandler;
        use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
        let initialized = unsafe { RoInitialize(RO_INIT_MULTITHREADED) }; // 事件绑定线程的 WinRT 生命周期。
        if let Err(error) = initialized
        {
            crate::log_error!("媒体：事件线程初始化失败，错误={error}");
            return;
        }
        let (sender, receiver) = mpsc::sync_channel(8); // 保留少量事件类型，读取仍由单一工作线程串行执行。
        let _ = MONITOR_SIGNAL.set(sender.clone());
        crate::log_info!("媒体：事件线程已启动（当前会话 + 会话集合 + 属性事件；无会话 2 秒、有会话 1 秒复核）");
        let mut manager_subscription: Option<(SessionManager, i64, i64)> = None; // 管理器与当前会话、会话集合令牌。
        let mut manager_epoch: u64 = 0; // 当前订阅对应的管理器代次。
        let mut session_subscription: Option<(Session, i64, i64)> = None; // 当前会话的媒体与播放事件。
        let mut convergence: Option<Convergence> = None; // 只在明确触发后存在的有限检查过程。
        let mut wake = MonitorWake::Signal(MonitorSignal::CurrentSessionChanged); // 启动时立即订阅并读取一次。
        loop
        {
            let subscribed = (|| -> windows::core::Result<()> {
                let manager = session_manager(Instant::now() + Duration::from_secs(4))?; // 唯一系统媒体管理器。
                let epoch = MANAGER_EPOCH.load(Ordering::Acquire);
                if manager_subscription.is_none() || manager_epoch != epoch
                {
                    // 换代后旧实例上的回调先摘掉，事件改由新实例投递。
                    if let Some((previous, current, sessions)) = manager_subscription.take()
                    {
                        let _ = previous.RemoveCurrentSessionChanged(current);
                        let _ = previous.RemoveSessionsChanged(sessions);
                    }
                    let notify = sender.clone(); // 管理器回调只通知，不执行读取。
                    let current = manager.CurrentSessionChanged(&TypedEventHandler::new(move |_, _| {
                        crate::log_debug!("媒体：收到 CurrentSessionChanged");
                        let _ = notify.try_send(MonitorSignal::CurrentSessionChanged);
                        Ok(())
                    }))?; // 会话更换通知。
                    let notify = sender.clone();
                    let sessions = match manager.SessionsChanged(&TypedEventHandler::new(move |_, _| {
                        crate::log_debug!("媒体：收到 SessionsChanged（进程内有会话增删）");
                        let _ = notify.try_send(MonitorSignal::SessionsChanged);
                        Ok(())
                    }))
                    {
                        Ok(token) => token,
                        Err(error) =>
                        {
                            let _ = manager.RemoveCurrentSessionChanged(current);
                            return Err(error);
                        }
                    }; // 两个管理器事件必须同时建立。
                    manager_subscription = Some((manager.clone(), current, sessions));
                    manager_epoch = epoch;
                }
                let session = match manager.GetCurrentSession()
                {
                    Ok(session) => Some(session),
                    Err(error) if is_absent_session(&error) => None,
                    Err(error) => return Err(error),
                }; // 无媒体会话也是有效状态。
                if session_subscription.as_ref().map(|entry| &entry.0) != session.as_ref()
                {
                    if let Some((previous, media, playback)) = session_subscription.take()
                    {
                        let _ = previous.RemoveMediaPropertiesChanged(media);
                        let _ = previous.RemovePlaybackInfoChanged(playback);
                    }
                    if let Some(session) = session
                    {
                        let notify = sender.clone(); // 属性事件通知。
                        let media = session.MediaPropertiesChanged(&TypedEventHandler::new(move |_, _| {
                            MEDIA_REVISION.fetch_add(1, Ordering::Relaxed);
                            let _ = notify.try_send(MonitorSignal::MediaPropertiesChanged);
                            Ok(())
                        }))?; // 当前会话属性令牌。
                        let notify = sender.clone(); // 播放状态事件通知。
                        let playback = match session.PlaybackInfoChanged(&TypedEventHandler::new(move |_, _| {
                            let _ = notify.try_send(MonitorSignal::PlaybackInfoChanged);
                            Ok(())
                        }))
                        {
                            Ok(token) => token,
                            Err(error) =>
                            {
                                let _ = session.RemoveMediaPropertiesChanged(media);
                                return Err(error);
                            }
                        }; // 部分绑定失败时撤销已注册回调。
                        session_subscription = Some((session, media, playback));
                    }
                }
                Ok(())
            })(); // 先订阅后读取，期间变化留在通知通道中。
            let force_properties = match wake
            {
                MonitorWake::Signal(signal) => signal.force_properties(),
                MonitorWake::Deadline =>
                {
                    crate::log_debug!("媒体：定时复核（无会话 2 秒 / 有会话 1 秒）");
                    true
                }
                MonitorWake::Retry => false,
            };
            let current = match subscribed
            {
                Ok(()) => read_snapshot(force_properties),
                Err(error) => Err(format!("媒体事件订阅失败：{error}")),
            }
            .unwrap_or_else(|error| serde_json::json!({ "media": null, "error": error })); // 故障参与事件发布。
            let failed = current.get("error").is_some();
            let has_media = !current["media"].is_null(); // 本轮是否已有会话：决定空闲等待的长短。
            if let Some(error) = current.get("error").and_then(|value| value.as_str())
            {
                crate::log_warn!("媒体：本次读取失败：{error}");
            }
            if current["media"].is_null()
            {
                details::update(None, String::new());
            }
            let mut cache = MEDIA_CACHE.lock().unwrap_or_else(|error| error.into_inner()); // 更新缓存后再广播。
            if cache.as_ref() != Some(&current)
            {
                crate::log_debug!("媒体：权威快照更新，会话存在={}，来源={}，播放状态={}，标题长度={}，艺人长度={}，封面存在={}", !current["media"].is_null(), current["media"]["source"].as_str().unwrap_or("<无>"), current["media"]["playback"].as_str().unwrap_or("<无>"), current["media"]["title"].as_str().unwrap_or_default().chars().count(), current["media"]["artist"].as_str().unwrap_or_default().chars().count(), current["media"]["artworkUrl"].is_string()); // 只记录字段是否完整，不记录曲目正文或图片数据。
                if let Some(error) = current.get("error").and_then(|value| value.as_str())
                {
                    let _ = crate::backend::infrastructure::tools::log::warn(format!("媒体同步失败：{error}"));
                }
                *cache = Some(current.clone());
                drop(cache);
                use tauri::Emitter;
                let _ = app.emit(MUSIC_SESSION_CHANGED_EVENT, current.clone());
            }
            else
            {
                drop(cache);
            }
            details::publish(&app, &read_preferences); // 完整媒体先发布，第二事实不参与收敛比较。
            convergence = match wake
            {
                MonitorWake::Signal(signal) if signal.starts_convergence() || convergence.is_some() => Some(Convergence::new(current)),
                MonitorWake::Signal(_) => None,
                MonitorWake::Deadline => convergence.take().and_then(|mut active| active.observe(&current).then_some(active)),
                MonitorWake::Retry => convergence,
            };
            wake = if let Some(active) = &convergence
            {
                match receiver.recv_timeout(active.deadline().saturating_duration_since(Instant::now()))
                {
                    Ok(signal) => MonitorWake::Signal(signal),
                    Err(mpsc::RecvTimeoutError::Timeout) => MonitorWake::Deadline,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            else if failed
            {
                match receiver.recv_timeout(Duration::from_secs(5))
                {
                    Ok(signal) => MonitorWake::Signal(signal),
                    Err(mpsc::RecvTimeoutError::Timeout) => MonitorWake::Retry,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            }
            else
            {
                // 网易云等播放器不会投递会话级播放/属性事件；有会话就每秒完整复核，播放、暂停、切歌与时间轴都及时刷新。
                let idle = monitor_idle(has_media);
                match receiver.recv_timeout(idle)
                {
                    Ok(signal) => MonitorWake::Signal(signal),
                    Err(mpsc::RecvTimeoutError::Timeout) => MonitorWake::Deadline,
                    Err(mpsc::RecvTimeoutError::Disconnected) => break,
                }
            };
        }
        if let Some((session, media, playback)) = session_subscription
        {
            let _ = session.RemoveMediaPropertiesChanged(media);
            let _ = session.RemovePlaybackInfoChanged(playback);
        }
        if let Some((manager, current, sessions)) = manager_subscription
        {
            let _ = manager.RemoveCurrentSessionChanged(current);
            let _ = manager.RemoveSessionsChanged(sessions);
        }
        crate::log_info!("媒体：事件线程已结束");
        unsafe {
            RoUninitialize();
        }
    });
}

/// 区分系统信号、收敛期限和故障重试。
#[derive(Clone, Copy)]
enum MonitorWake
{
    Signal(MonitorSignal),
    Deadline,
    Retry,
}

/// 时间轴投影：真实时间轴按 LastUpdatedTime 外推；网易云等 end 与 LastUpdatedTime 全 0 的播放器在 Playing 时按本地挂钟推进。
/// 零时间轴的上报位置恒为 0，本地锚点由 `music_details::update` 在事件间延续，这里只给出推进方向与时长。
fn project_timeline(playing: bool, position_ticks: i64, end_ticks: i64, updated_ticks: i64, now_ms: i64) -> (bool, f64, f64)
{
    let zero_timeline = end_ticks == 0 && updated_ticks == 0; // 只发元数据的播放器不填结束时间与最后更新时间。
    let updated_ms = updated_ticks / 10_000 - 11_644_473_600_000i64; // WinRT 的 1601 纪元转换为 Unix 毫秒。
    let age = now_ms.saturating_sub(updated_ms);
    let advancing = playing && (zero_timeline || (updated_ticks > 0 && age >= 0 && end_ticks > 0));
    let duration_ms = (end_ticks as f64 / 10_000.0).max(0.0);
    let position_ms = if zero_timeline
    {
        // 零时间轴通常 Position 恒为 0；若播放器上报了公开位置，保留它作为跳转锚点（best-effort）。
        (position_ticks as f64 / 10_000.0).max(0.0)
    }
    else
    {
        let raw = position_ticks as f64 / 10_000.0 + if advancing { age as f64 } else { 0.0 };
        if duration_ms > 0.0 { raw.clamp(0.0, duration_ms) } else { raw.max(0.0) }
    };
    (advancing, duration_ms, position_ms)
}

/// 在已经初始化 WinRT 的工作线程读取当前媒体；无会话与 API 故障分别返回。
///
/// 失败时先丢缓存再上报：下一轮会重新走真实 RPC，不会从缓存里复活已经退出的会话。
pub fn read_current_session(force_properties: bool) -> windows::core::Result<Option<MusicSnapshot>>
{
    let result = read_current_session_inner(force_properties);
    if result.is_err()
    {
        forget_session_cache();
    }
    result
}

fn read_current_session_inner(force_properties: bool) -> windows::core::Result<Option<MusicSnapshot>>
{
    let deadline = Instant::now() + Duration::from_secs(4); // 为外层五秒返回期限预留调度空间。
    let manager = session_manager(deadline)?; // 与动作共用同一个管理器。
    // 系统的「当前会话」是启发式判断：它可以为空，而会话列表里仍有播放器（实测开两个播放器后为空）。
    let (session, from_list) = match manager.GetCurrentSession()
    {
        Ok(session) => (session, false),
        Err(error) if is_absent_session(&error) => match list_sessions(&manager)
        {
            Some((session, total)) =>
            {
                crate::log_debug!("媒体：系统当前会话为空，改从会话列表取（共 {total} 条）");
                (session, true)
            }
            None =>
            {
                // 列表也为空：换一个管理器实例再问一次，这是「先开软件、后开播放器」的唯一出路。
                match refresh_session_manager(deadline).ok().flatten().and_then(|fresh| list_sessions(&fresh))
                {
                    Some((session, total)) =>
                    {
                        crate::log_debug!("媒体：换管理器后取到会话（共 {total} 条）");
                        (session, true)
                    }
                    None =>
                    {
                        crate::log_debug!("媒体：会话列表仍为空，保持无会话");
                        CURRENT_SESSION.lock().unwrap_or_else(|error| error.into_inner()).1 = None;
                        return Ok(None);
                    }
                }
            }
        },
        Err(error) => return Err(error),
    }; // windows-core 将成功调用返回的空接口映射为 Error::empty()，仅此情况代表无会话。
    let session_id = {
        let mut current = CURRENT_SESSION.lock().unwrap_or_else(|error| error.into_inner()); // 当前会话保留记录。
        if current.1.as_ref() != Some(&session)
        {
            current.0 += 1;
            current.1 = Some(session.clone());
        }
        current.0.to_string()
    }; // 会话对象变化时更新代次，不使用来源名称识别实例。
    let revision = MEDIA_REVISION.load(Ordering::Relaxed); // 读取开始前的属性版本。
    let previous = PROPERTIES.with(|cache| cache.borrow().clone()); // 强制核对后可复用相同曲目的封面。
    let cached = previous.clone().filter(|value| !force_properties && value.0 == session_id && value.1 == revision); // 播放状态变化复用封面。
    let (title, artist, artwork_url) = if let Some((_, _, title, artist, artwork)) = cached
    {
        (title, artist, artwork)
    }
    else
    {
        let properties = wait_media!(session.TryGetMediaPropertiesAsync(), deadline)?; // 当前曲目元数据。
        let title = properties.Title()?.to_string(); // 当前标题。
        let artist = properties.Artist()?.to_string(); // 当前艺人。
        let artwork = previous.filter(|value| force_properties && value.0 == session_id && value.2 == title && value.3 == artist).and_then(|value| value.4).or_else(|| read_artwork(&properties, deadline).ok().flatten()); // 收敛检查相同曲目不重复读取封面。
        PROPERTIES.with(|cache| *cache.borrow_mut() = Some((session_id.clone(), revision, title.clone(), artist.clone(), artwork.clone())));
        (title, artist, artwork)
    };
    let info = session.GetPlaybackInfo()?; // 播放状态与能力的系统快照。
    let controls = info.Controls()?; // 当前播放器声明的控制能力。
    let status = info.PlaybackStatus()?; // 当前确定的播放状态。
    let playback = match status
    {
        PlaybackStatus::Playing => "playing",
        PlaybackStatus::Paused => "paused",
        PlaybackStatus::Stopped => "stopped",
        _ => "unknown",
    }; // 未知状态不推测播放方向。
    // 会话来自列表兜底时「当前会话」本就为空，不能再拿它做一致性比较。
    if !from_list && manager.GetCurrentSession().ok().as_ref() != Some(&session)
    {
        return Err(windows::core::Error::new(windows::core::HRESULT(0x80004004u32 as i32), "播放来源已变化，正在重新同步媒体"));
    }
    let can_seek = controls.IsPlaybackPositionEnabled().unwrap_or(false);
    // 时间轴读取失败只清空第二类事实，不改变播放控制能力；跳转区间与时间轴同一次读取，避免重复 COM 调用。
    let (timeline, seek_range) = (|| -> windows::core::Result<(details::Timeline, Option<(f64, f64)>)> {
        let properties = session.GetTimelineProperties()?;
        let position = properties.Position()?.Duration;
        let end = properties.EndTime()?.Duration;
        let updated = properties.LastUpdatedTime()?.UniversalTime;
        let min = properties.MinSeekTime()?.Duration as f64 / 10_000.0;
        let max = properties.MaxSeekTime()?.Duration as f64 / 10_000.0;
        let seek_range = if max.is_finite() && min.is_finite() && max > min.max(0.0)
        {
            Some((min.max(0.0), max))
        }
        else
        {
            None
        };
        let now_ms = chrono::Utc::now().timestamp_millis();
        let (advancing, duration_ms, position_ms) = project_timeline(status == PlaybackStatus::Playing, position, end, updated, now_ms);
        Ok((details::Timeline { session_id: session_id.clone(), title: title.clone(), artist: artist.clone(), position_ticks: position.to_string(), end_time_ticks: end.to_string(), last_updated_time_ticks: updated.to_string(), playback_status: status.0, position_ms, duration_ms, advancing }, seek_range))
    })()
    .map_or((None, None), |(timeline, seek)| (Some(timeline), seek));
    let source = session.SourceAppUserModelId()?.to_string(); // 播放源身份：歌词源按它切换，未知来源走通用兜底。
    details::update(timeline, source.clone());
    Ok(Some(MusicSnapshot {
        session_id,
        source,
        title,
        artist,
        playback,
        can_previous: controls.IsPreviousEnabled()?,
        can_play_pause: match status
        {
            PlaybackStatus::Playing => controls.IsPauseEnabled()?,
            PlaybackStatus::Paused | PlaybackStatus::Stopped => controls.IsPlayEnabled()?,
            _ => false,
        },
        can_next: controls.IsNextEnabled()?,
        can_seek,
        seek_min_ms: seek_range.map(|(min, _)| min),
        seek_max_ms: seek_range.map(|(_, max)| max),
        artwork_url,
    }))
}

/// 仅识别 Windows 绑定对空接口的转换错误，不吞掉真实 HRESULT 故障。
fn is_absent_session(error: &windows::core::Error) -> bool { error.code().0 == 0 }

/// 会话列表兜底：优先正在播放的一条，其次第一条；列表为空或不可读时为 None。
///
/// 部分系统版本里 `GetCurrentSession` 长期返回空（与会话是否存在无关），只靠它会一直显示无媒体。
fn list_sessions(manager: &SessionManager) -> Option<(Session, u32)>
{
    let list = manager.GetSessions().ok()?;
    let total = list.Size().ok()?;
    if total == 0
    {
        return None;
    }
    let mut first: Option<Session> = None;
    for index in 0..total
    {
        let Ok(session) = list.GetAt(index) else { continue };
        let playing = session.GetPlaybackInfo().and_then(|info| info.PlaybackStatus()).map(|status| status == PlaybackStatus::Playing).unwrap_or(false);
        if playing
        {
            return Some((session, total));
        }
        if first.is_none()
        {
            first = Some(session);
        }
    }
    first.map(|session| (session, total))
}

/// 将 GSMTC 封面转换为前端可使用的数据 URL。
fn read_artwork(properties: &windows::Media::Control::GlobalSystemMediaTransportControlsSessionMediaProperties, deadline: Instant) -> windows::core::Result<Option<String>>
{
    use windows::Storage::Streams::DataReader;
    let reference = match properties.Thumbnail()
    {
        Ok(value) => value,
        Err(_) => return Ok(None),
    };
    let stream = match wait_media!(reference.OpenReadAsync(), deadline)
    {
        Ok(value) => value,
        Err(_) => return Ok(None),
    };
    let size = stream.Size()?; // 先检查完整大小，不截断图片编码。
    if size == 0 || size > 2 * 1024 * 1024
    {
        return Ok(None);
    }
    let reader = DataReader::CreateDataReader(&stream)?;
    if wait_media!(reader.LoadAsync(size as u32), deadline)? != size as u32
    {
        return Ok(None);
    }
    let mut bytes = vec![0; size as usize];
    reader.ReadBytes(&mut bytes)?;
    let Some(mime) = artwork_mime(&bytes)
    else
    {
        return Ok(None);
    }; // 以文件签名识别格式，兼容非标准 MIME 列表。
    Ok(Some(format!("data:{mime};base64,{}", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes))))
}

/// 只允许已支持的栅格图片文件签名。
fn artwork_mime(bytes: &[u8]) -> Option<&'static str>
{
    if bytes.starts_with(&[0xff, 0xd8, 0xff])
    {
        Some("image/jpeg")
    }
    else if bytes.starts_with(b"\x89PNG\r\n\x1a\n")
    {
        Some("image/png")
    }
    else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")
    {
        Some("image/gif")
    }
    else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")
    {
        Some("image/webp")
    }
    else if bytes.starts_with(b"BM")
    {
        Some("image/bmp")
    }
    else
    {
        None
    }
}

/// 对当前 GSMTC 会话执行一个已声明的媒体动作。
pub fn execute_action(action: &str, expected_session: &str) -> Result<(), String>
{
    if !matches!(action, "previous" | "play" | "pause" | "next") || expected_session.is_empty()
    {
        return Err("媒体动作或会话参数无效".to_string());
    }
    let action = action.to_string(); // 发送到工作线程的明确动作。
    let expected_session = expected_session.to_string(); // 用户点击时的会话代次。
    if ACTION_BUSY.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err()
    {
        return Err("媒体动作仍在处理中，请稍后重新操作".to_string());
    }
    let (reply, response) = mpsc::channel(); // 调用方有界等待，不 join 潜在卡住的 COM 调用。
    std::thread::spawn(move || {
        let action_guard = ActionGuard; // 在线程真实结束时解锁。
        std::hint::black_box(&action_guard); // 守卫必须保持到线程闭包结束。
        let result = (|| -> Result<(), String> {
            use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
            unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|error| format!("初始化媒体控制失败：{error}"))?;
            let result = (|| -> windows::core::Result<()> {
                let deadline = Instant::now() + Duration::from_secs(4); // 整条动作链共用期限，不排队重放。
                let manager = session_manager(deadline)?; // 与快照共用管理器，避免身份误判。
                let session = manager.GetCurrentSession()?; // 执行前重新获取实际目标。
                let target_matches = {
                    let current = CURRENT_SESSION.lock().unwrap_or_else(|error| error.into_inner()); // 最近发布的会话实例。
                    current.0.to_string() == expected_session && current.1.as_ref() == Some(&session)
                }; // 应用身份相同但实例不同也拒绝。
                if !target_matches
                {
                    return Err(windows::core::Error::new(windows::core::HRESULT(0x80004004u32 as i32), "播放来源已变化，请重新操作"));
                }
                let controls = session.GetPlaybackInfo()?.Controls()?; // 执行时重新校验播放器能力。
                let enabled = match action.as_str()
                {
                    "previous" => controls.IsPreviousEnabled()?,
                    "play" => controls.IsPlayEnabled()?,
                    "pause" => controls.IsPauseEnabled()?,
                    "next" => controls.IsNextEnabled()?,
                    _ => false,
                }; // 与前端显示的明确动作一致。
                if !enabled
                {
                    return Err(windows::core::Error::new(windows::core::HRESULT(0x80004001u32 as i32), "播放器不支持当前动作"));
                }
                if Instant::now() >= deadline
                {
                    return Err(windows::core::Error::new(windows::core::HRESULT(0x800705B4u32 as i32), "媒体操作超时，未发送动作"));
                }
                let _ = crate::backend::infrastructure::tools::log::debug(format!("发送媒体动作：动作={action}，会话={expected_session}"), file!(), line!());
                let operation = match action.as_str()
                {
                    "previous" => session.TrySkipPreviousAsync(),
                    "play" => session.TryPlayAsync(),
                    "pause" => session.TryPauseAsync(),
                    "next" => session.TrySkipNextAsync(),
                    _ => unreachable!(),
                }; // 动作只发出一次，超时也不能重试。
                if wait_media!(operation, deadline)?
                {
                    Ok(())
                }
                else
                {
                    Err(windows::core::Error::new(windows::core::HRESULT(0x80004005u32 as i32), "播放器拒绝了媒体动作"))
                }
            })();
            unsafe { RoUninitialize() };
            result.map_err(|error| format!("媒体控制未完成：{error}，正在重新同步媒体"))
        })(); // 初始化失败也通过同一结果通道返回。
        if let Err(error) = &result
        {
            let _ = crate::backend::infrastructure::tools::log::warn(error.clone());
        }
        let _ = reply.send(result);
    });
    let result = match response.recv_timeout(Duration::from_secs(5))
    {
        Ok(outcome) => outcome, // 动作线程在期限内返回的实际结果。
        Err(_) => Err("媒体动作结果未确认，正在重新同步媒体".to_string()),
    };
    request_convergence(); // 所有动作（含播放/暂停）成功、失败或结果未确认都回读：播放器状态可能已改变或变更稍后到达。
    result
}

/// 对当前 GSMTC 会话请求跳转播放位置；只发送一次，结果不明时不自动重放。
pub fn execute_seek(expected_session: &str, position_ms: u64) -> Result<(), String>
{
    if expected_session.is_empty()
    {
        return Err("媒体跳转会话参数无效".to_string());
    }
    let expected_session = expected_session.to_string(); // 用户拖动时的会话代次。
    let requested_ticks = position_ms.saturating_mul(10_000).min(i64::MAX as u64) as i64; // 毫秒换成 GSMTC 使用的 100ns ticks。
    if ACTION_BUSY.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err()
    {
        return Err("媒体动作仍在处理中，请稍后重新操作".to_string());
    }
    let (reply, response) = mpsc::channel(); // 调用方有界等待，不 join 潜在卡住的 COM 调用。
    std::thread::spawn(move || {
        let action_guard = ActionGuard; // 在线程真实结束时解锁。
        std::hint::black_box(&action_guard);
        let result = (|| -> Result<(), String> {
            use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
            unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|error| format!("初始化媒体控制失败：{error}"))?;
            let result = (|| -> windows::core::Result<()> {
                let deadline = Instant::now() + Duration::from_secs(4); // 整条跳转链共用期限，超时不重放。
                let manager = session_manager(deadline)?;
                let session = manager.GetCurrentSession()?; // 发送前重新获取实际目标。
                let target_matches = {
                    let current = CURRENT_SESSION.lock().unwrap_or_else(|error| error.into_inner());
                    current.0.to_string() == expected_session && current.1.as_ref() == Some(&session)
                }; // 会话代次与实例都必须未变。
                if !target_matches
                {
                    return Err(windows::core::Error::new(windows::core::HRESULT(0x80004004u32 as i32), "播放来源已变化，请重新操作"));
                }
                let controls = session.GetPlaybackInfo()?.Controls()?; // 能力位只作提示：部分播放器不声明但仍接受跳转，因此仍尝试一次。
                if !controls.IsPlaybackPositionEnabled().unwrap_or(false)
                {
                    let _ = crate::backend::infrastructure::tools::log::debug("媒体：播放器未声明可跳转，仍尝试发送位置", file!(), line!());
                }
                // 用系统给出的可跳转区间夹紧目标，不把越界位置发给播放器；量程缺失时只保留非负请求。
                let timeline = session.GetTimelineProperties()?;
                let min = timeline.MinSeekTime()?.Duration.max(0); // 系统可能给出负区间，非负请求不能夹成负值。
                let max = timeline.MaxSeekTime()?.Duration.max(0);
                let target = if max > min { requested_ticks.clamp(min, max) } else { requested_ticks.max(0) };
                if Instant::now() >= deadline
                {
                    return Err(windows::core::Error::new(windows::core::HRESULT(0x800705B4u32 as i32), "媒体跳转超时，未发送动作"));
                }
                let _ = crate::backend::infrastructure::tools::log::debug(format!("请求媒体跳转：位置={position_ms}ms，目标={target}ticks，会话={expected_session}"), file!(), line!());
                if wait_media!(session.TryChangePlaybackPositionAsync(target), deadline)?
                {
                    Ok(())
                }
                else
                {
                    Err(windows::core::Error::new(windows::core::HRESULT(0x80004005u32 as i32), "播放器拒绝了进度跳转"))
                }
            })();
            unsafe { RoUninitialize() };
            result.map_err(|error| format!("媒体跳转未完成：{error}，正在重新同步媒体"))
        })(); // 初始化失败也通过同一结果通道返回。
        if let Err(error) = &result
        {
            let _ = crate::backend::infrastructure::tools::log::warn(error.clone());
        }
        let _ = reply.send(result);
    });
    let result = match response.recv_timeout(Duration::from_secs(5))
    {
        Ok(value) => value,
        Err(_) => Err("媒体跳转结果未确认，正在重新同步媒体".to_string()),
    };
    // 成功、失败与结果未确认都回读位置；播放器更新时间轴有延迟，用几次有界回读代替事件订阅，已发出的跳转不重放。
    request_convergence();
    std::thread::spawn(|| {
        for delay in [Duration::from_millis(150), Duration::from_millis(400), Duration::from_millis(900)]
        {
            std::thread::sleep(delay);
            request_convergence();
        }
    });
    result
}

#[cfg(test)]
mod empty_session_tests
{
    /// 零时间轴播放器在 Playing 时按本地挂钟推进；真实时间轴保持原有外推与夹紧。
    #[test]
    fn timeline_projection_handles_zero_and_real_timelines()
    {
        // 网易云：position/end/lastUpdated 全 0。锚点由音乐事实层延续，这里只要求 Playing 时 advancing 为真。
        assert_eq!(super::project_timeline(true, 0, 0, 0, 1_000_000), (true, 0.0, 0.0));
        assert_eq!(super::project_timeline(false, 0, 0, 0, 1_000_000), (false, 0.0, 0.0));
        // 零时间轴若上报了公开 Position，保留为跳转锚点。
        assert_eq!(super::project_timeline(true, 50_000_000, 0, 0, 1_000_000), (true, 0.0, 5_000.0));
        // 真实时间轴：位置 10s、总长 100s、LastUpdatedTime 比 now 早 2s → 外推到 12s。
        let updated = (998_000i64 + 11_644_473_600_000) * 10_000;
        let (advancing, duration, position) = super::project_timeline(true, 100_000_000, 1_000_000_000, updated, 1_000_000);
        assert!(advancing);
        assert_eq!(duration, 100_000.0);
        assert!((position - 12_000.0).abs() < 0.001);
        // 暂停不再外推；外推不越过总时长。
        assert!(!super::project_timeline(false, 100_000_000, 1_000_000_000, updated, 1_000_000).0);
        assert_eq!(super::project_timeline(true, 999_000_000, 1_000_000_000, updated, 1_000_000).2, 100_000.0);
        // updated 为 0 但 end 有效：不猜测推进。
        assert!(!super::project_timeline(true, 0, 1_000_000_000, 0, 1_000_000).0);
    }

    /// 已有媒体会话时每秒复核，不因播放器停在暂停态退到长间隔。
    #[test]
    fn existing_media_session_rechecks_every_second()
    {
        assert_eq!(super::monitor_idle(true), std::time::Duration::from_secs(1), "暂停态播放器也必须有短复核周期");
        assert_eq!(super::monitor_idle(false), std::time::Duration::from_secs(2), "无会话时继续等待播放器出现");
    }

    /// 有限收敛在连续相同快照时提前停止，变化持续时最多执行到 3 秒检查。
    #[test]
    fn convergence_stops_after_stability_or_final_deadline()
    {
        let first = serde_json::json!({"media":{"title":"A"}});
        let mut stable = super::Convergence::new(first.clone());
        assert!(!stable.observe(&first));

        let mut changing = super::Convergence::new(first);
        assert!(changing.observe(&serde_json::json!({"media":{"title":"B"}})));
        assert!(changing.observe(&serde_json::json!({"media":{"title":"C"}})));
        assert!(!changing.observe(&serde_json::json!({"media":{"title":"D"}})));
    }

    /// 媒体属性事件单次读取，其他指定信号启动完整属性收敛。
    #[test]
    fn monitor_signals_match_the_convergence_contract()
    {
        use super::MonitorSignal::*;
        assert!(!MediaPropertiesChanged.starts_convergence());
        assert!(!MediaPropertiesChanged.force_properties());
        for signal in [CurrentSessionChanged, SessionsChanged, PlaybackInfoChanged, Converge]
        {
            assert!(signal.starts_convergence());
            assert!(signal.force_properties());
        }
    }

    /// 图片类型不依赖播放器提供的 MIME 列表，非图片不得通过。
    #[test]
    fn artwork_signatures()
    {
        assert_eq!(super::artwork_mime(&[0xff, 0xd8, 0xff]), Some("image/jpeg"));
        assert_eq!(super::artwork_mime(b"\x89PNG\r\n\x1a\n"), Some("image/png"));
        assert_eq!(super::artwork_mime(b"RIFF1234WEBP"), Some("image/webp"));
        assert_eq!(super::artwork_mime(b"RIFF1234WAVE"), None);
        assert_eq!(super::artwork_mime(b"<svg/>"), None);
        assert_eq!(super::artwork_mime(b""), None);
    }
    /// 对比同管理器和跨管理器身份，并检查真实封面流属性，不控制播放器。
    #[test]
    #[ignore = "只读媒体诊断，需显式执行"]
    fn diagnose_session_identity_and_artwork() -> windows::core::Result<()>
    {
        use super::SessionManager;
        use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
        unsafe {
            RoInitialize(RO_INIT_MULTITHREADED)?;
        }
        let result = (|| -> windows::core::Result<()> {
            let first = SessionManager::RequestAsync()?.get()?; // 第一次管理器。
            let second = SessionManager::RequestAsync()?.get()?; // 模拟控制线程重新创建管理器。
            let session = first.GetCurrentSession()?; // 当前媒体对象。
            eprintln!("同管理器身份相同={}，跨管理器身份相同={}", session == first.GetCurrentSession()?, session == second.GetCurrentSession()?);
            let properties = session.TryGetMediaPropertiesAsync()?.get()?; // 当前媒体元数据。
            match properties.Thumbnail()
            {
                Ok(reference) =>
                {
                    let stream = reference.OpenReadAsync()?.get()?; // 原始封面流。
                    eprintln!("封面字节={}，MIME={:?}", stream.Size()?, stream.ContentType()?.to_string());
                }
                Err(error) => eprintln!("封面引用错误={error}"),
            }
            Ok(())
        })();
        unsafe {
            RoUninitialize();
        }
        result
    }
    use super::is_absent_session;
    use std::cell::Cell;
    use std::time::{Duration, Instant};
    use windows::Media::Control::GlobalSystemMediaTransportControlsSession;
    use windows::core::{Error, HRESULT, Type};

    /// 复现 GetCurrentSession 成功返回空指针时绑定层产生的真实错误。
    #[test]
    fn null_session_is_empty_not_connection_failure()
    {
        let error = unsafe { GlobalSystemMediaTransportControlsSession::from_abi(std::ptr::null_mut()) }.unwrap_err(); // 与生成绑定相同的空接口转换。
        assert!(is_absent_session(&error));
        assert!(!is_absent_session(&Error::from_hresult(HRESULT(0x80070005u32 as i32))));
    }

    /// 只模拟 WinRT 等待协议，验证超时确实取消且不读取未完成结果。
    struct PendingOperation
    {
        cancelled: Cell<bool>,
    }
    #[allow(non_snake_case)]
    impl PendingOperation
    {
        /// 返回持续未完成状态。
        fn Status(&self) -> windows::core::Result<(i32,)> { Ok((0,)) }
        /// 记录取消请求。
        fn Cancel(&self) -> windows::core::Result<()>
        {
            self.cancelled.set(true);
            Ok(())
        }
        /// 未完成操作不得读取结果。
        fn GetResults(&self) -> windows::core::Result<bool> { panic!("未完成操作不应读取结果") }
    }

    /// 超时只取消本次操作，不把未知结果当成功。
    #[test]
    fn pending_operation_is_cancelled_at_deadline() -> windows::core::Result<()>
    {
        let operation = PendingOperation { cancelled: Cell::new(false) }; // 永不完成的操作。
        let deadline = Instant::now() + Duration::from_millis(1); // 测试用短期限。
        let result = wait_media!(Ok::<_, Error>(&operation), deadline); // 执行生产等待逻辑。
        assert_eq!(result.unwrap_err().code(), HRESULT(0x800705B4u32 as i32));
        assert!(operation.cancelled.get());
        Ok(())
    }

    /// 非法动作在接触真实播放器之前拒绝。
    #[test]
    fn invalid_action_is_rejected_before_system_access()
    {
        assert!(super::execute_action("play-pause", "1").is_err());
        assert!(super::execute_action("play", "").is_err());
    }

    /// 按需验证当前机器真实 GSMTC 只读路径，不控制播放器。
    #[test]
    #[ignore = "只读实机验证，需显式执行"]
    fn current_machine_media_snapshot()
    {
        let snapshot = super::read_snapshot(true).expect("读取实际 Windows 媒体快照"); // 当前系统的真实快照。
        assert!(snapshot.get("media").is_some());
        if !snapshot["media"].is_null()
        {
            assert!(snapshot["media"]["sessionId"].as_str().is_some_and(|value| !value.is_empty()));
        }
        eprintln!("GSMTC 只读验证通过：存在会话={}", !snapshot["media"].is_null());
        eprintln!("媒体诊断：来源={}，标题长度={}，艺人长度={}，封面存在={}", snapshot["media"]["source"].as_str().unwrap_or("<无>"), snapshot["media"]["title"].as_str().unwrap_or_default().chars().count(), snapshot["media"]["artist"].as_str().unwrap_or_default().chars().count(), snapshot["media"]["artworkUrl"].is_string());
        let next = super::read_snapshot(true).expect("重复读取媒体"); // 同一会话连续读取身份必须稳定。
        assert_eq!(snapshot["media"]["sessionId"], next["media"]["sessionId"]);
        if !snapshot["media"].is_null()
        {
            std::thread::spawn(|| -> windows::core::Result<()> {
                use windows::Win32::System::WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize};
                unsafe {
                    RoInitialize(RO_INIT_MULTITHREADED)?;
                }
                let manager = super::session_manager(Instant::now() + Duration::from_secs(4))?; // 模拟控制线程。
                let session = manager.GetCurrentSession()?; // 不发送控制命令。
                assert!(super::CURRENT_SESSION.lock().unwrap().1.as_ref() == Some(&session));
                drop(session);
                drop(manager);
                unsafe {
                    RoUninitialize();
                }
                Ok(())
            })
            .join()
            .unwrap()
            .unwrap();
            eprintln!("跨线程目标校验通过，封面存在={}", snapshot["media"]["artworkUrl"].is_string());
        }
    }
}

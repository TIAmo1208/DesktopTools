use std::collections::{HashMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, UNIX_EPOCH};

use crate::backend::platform::windows::shell_image::{ShellImage, extract_thumbnail};
use crate::backend::platform::windows::{initialize_shell_apartment, uninitialize_shell_apartment};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::System::Threading::{CreateEventW, SetEvent};
use windows::Win32::UI::WindowsAndMessaging::{DispatchMessageW, MSG, PM_REMOVE, PeekMessageW, TranslateMessage, WM_QUIT};

type ImageResult = Option<Arc<ShellImage>>; // 无缩略图也缓存，避免重复调用处理器。

/// 同一路径改写后必须换身份：路径、尺寸、Shell 代次与文件 mtime + 长度共同键控。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ImageKey
{
    reference: String,
    pixels: u32,
    generation: u64,
    modified: u64,
    length: u64,
}

/// 缓存项记录写入时间，成功项长期复用，失败项只在有限窗口内挡住重复提取。
struct CachedImage
{
    key: ImageKey,
    image: ImageResult,
    stored_at: Instant,
}

const MAX_IMAGE_CACHE_ENTRIES: usize = 256;
const MAX_IMAGE_CACHE_BYTES: usize = 16 * 1024 * 1024;
const MAX_IMAGE_WAITING: usize = 256;
const MAX_IMAGE_REPLIES_PER_KEY: usize = 16;
const NEGATIVE_IMAGE_TTL: Duration = Duration::from_secs(30);

/// 读取文件当前 mtime 与长度；不存在或不可读时视为空戳，同一文件改写必须有新身份。
fn image_file_stamp(reference: &str) -> (u64, u64)
{
    std::fs::metadata(reference)
        .ok()
        .map(|metadata| {
            let modified = metadata.modified().ok().and_then(|value| value.duration_since(UNIX_EPOCH).ok()).map(|value| value.as_nanos() as u64).unwrap_or(0);
            (modified, metadata.len())
        })
        .unwrap_or((0, 0))
}

/// 同步保护有界 LRU 和待处理请求，慢提取期间不持锁。
#[derive(Default)]
struct ImageQueue
{
    generation: u64,                                            // 任意 Shell 内容变化后使旧结果失效。
    stopped: bool,                                              // 关闭后拒绝入队。
    order: VecDeque<ImageKey>,                                  // 尚未执行的去重请求。
    waiting: HashMap<ImageKey, Vec<mpsc::Sender<ImageResult>>>, // 同一请求的结果接收者。
    cache: VecDeque<CachedImage>,                               // 从最久未用到最近使用排列。
}

impl ImageQueue
{
    /// 插入结果并限制像素与编码后的总缓存量。
    fn remember(&mut self, key: ImageKey, image: ImageResult)
    {
        // 同一身份只保留最新且可用的结果；失败不能覆盖已成功的回退像素。
        if image.is_none() && self.cache.iter().any(|cached| cached.key == key && cached.image.is_some())
        {
            return;
        }
        self.cache.retain(|cached| cached.key != key);
        self.cache.push_back(CachedImage { key, image, stored_at: Instant::now() });
        while self.cache.len() > MAX_IMAGE_CACHE_ENTRIES || self.cache.iter().filter_map(|cached| cached.image.as_ref()).map(|image| image.bgra.len() + image.data_url.len()).sum::<usize>() > MAX_IMAGE_CACHE_BYTES
        {
            self.cache.pop_front();
        }
    }

    /// 按同一身份取缓存；`allow_negative` 为真时负项只在 TTL 内有效，过期即删除。
    fn take_cached(&mut self, key: &ImageKey, allow_negative: bool) -> Option<ImageResult>
    {
        let index = self.cache.iter().rposition(|cached| &cached.key == key)?;
        let cached = self.cache.remove(index)?;
        let negative_fresh = allow_negative && cached.stored_at.elapsed() < NEGATIVE_IMAGE_TTL;
        if cached.image.is_none() && !negative_fresh
        {
            return None;
        }
        let image = cached.image.clone();
        self.cache.push_back(cached);
        Some(image)
    }

    /// 合并等待者；新键受总量上限、同键受每键上限保护，超限请求立刻得到无图结果。
    fn queue_waiting(&mut self, key: ImageKey, reply: mpsc::Sender<ImageResult>) -> bool
    {
        if let Some(replies) = self.waiting.get_mut(&key)
        {
            if replies.len() >= MAX_IMAGE_REPLIES_PER_KEY
            {
                let _ = reply.send(None);
            }
            else
            {
                replies.push(reply);
            }
            return false;
        }
        if self.waiting.len() >= MAX_IMAGE_WAITING
        {
            let _ = reply.send(None);
            return false;
        }
        self.order.push_back(key.clone());
        self.waiting.insert(key, vec![reply]);
        true
    }

    /// 变化或关闭时拒绝旧队列和在途任务的结果。
    fn invalidate(&mut self)
    {
        self.generation = self.generation.wrapping_add(1);
        self.cache.clear();
        self.order.clear();
        for (_, replies) in self.waiting.drain()
        {
            for reply in replies
            {
                let _ = reply.send(None);
            }
        }
    }
}

/// 每个运行时一个进程内身份，收集箱缓存用它与代次一起判断结果是否仍属于同一图像服务。
static NEXT_IMAGE_RUNTIME_ID: AtomicU64 = AtomicU64::new(1);

/// 一个可停止的图像 STA，持有请求唤醒事件与进程内缓存。
pub(crate) struct ImageRuntime
{
    inner: Arc<ImageRuntimeInner>, // 可克隆句柄只共享队列和事件，不共享 COM 公寓线程。
}

struct ImageRuntimeInner
{
    id: u64,                               // 进程内运行时身份。
    queue: Arc<Mutex<ImageQueue>>,         // 只共享复制后的图像和请求，不共享 COM。
    event: isize,                          // 线程结束后统一释放的原生唤醒事件。
    worker: Mutex<Option<JoinHandle<()>>>, // 正常退出时只回收一次。
}

impl Clone for ImageRuntime
{
    fn clone(&self) -> Self { Self { inner: Arc::clone(&self.inner) } }
}

impl ImageRuntime
{
    /// 初始化独立 COM apartment，确认成功后接受请求。
    pub fn start() -> Result<Self, String>
    {
        let queue = Arc::new(Mutex::new(ImageQueue::default())); // 所有消费者共用有界队列。
        let thread_queue = Arc::clone(&queue); // 工作线程共享状态。
        let event = unsafe { CreateEventW(None, false, false, None) }.map_err(|error| error.to_string())?; // 自动复位事件。
        let event_raw = event.0 as isize; // HANDLE 不直接跨线程传递。
        let (ready, initialized) = mpsc::channel(); // COM 初始化反馈。
        let worker = std::thread::Builder::new().name("desktop-tools-image-sta".into()).spawn(move || {
            if let Err(error) = initialize_shell_apartment()
            {
                let _ = ready.send(Err(error));
                return;
            }
            let _ = ready.send(Ok(()));
            crate::log_info!("系统图像：独立 STA 已启动");
            'work: loop
            {
                let mut message = MSG::default(); // 空闲期间处理 Windows 与 COM 消息。
                while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool()
                {
                    if message.message == WM_QUIT
                    {
                        break 'work;
                    }
                    unsafe {
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
                let next = {
                    let mut state = thread_queue.lock().unwrap(); // 锁外执行可能缓慢的提取。
                    if state.stopped
                    {
                        break;
                    }
                    state.order.pop_front()
                };
                let Some(key) = next
                else
                {
                    if let Err(error) = super::wait_for_shell_activity(HANDLE(event_raw as *mut _))
                    {
                        crate::log_error!("系统图像：{error}");
                        break;
                    }
                    continue;
                };
                let image = match extract_thumbnail(&key.reference, key.pixels)
                {
                    Ok(image) => image.map(Arc::new),
                    Err(error) =>
                    {
                        crate::log_debug!("系统图像：缩略图读取失败，保留图标，项目：{}，错误：{error}", key.reference);
                        None
                    }
                }; // 提取失败不改变桌面项目可用性。
                let still_current = image_file_stamp(&key.reference) == (key.modified, key.length); // 文件在提取期间改写时，旧戳结果不得写回缓存或交给新代次。
                let mut state = thread_queue.lock().unwrap(); // 提交前再次校验代次。
                if state.stopped || state.generation != key.generation
                {
                    continue;
                }
                if let Some(replies) = state.waiting.remove(&key)
                {
                    if still_current
                    {
                        state.remember(key, image.clone());
                    }
                    let reply_image = if still_current { image.clone() } else { None };
                    for reply in replies
                    {
                        let _ = reply.send(reply_image.clone());
                    }
                }
            }
            let mut state = thread_queue.lock().unwrap(); // 所有等待者在退出时得到明确结束。
            state.stopped = true;
            state.invalidate();
            drop(state);
            uninitialize_shell_apartment();
            crate::log_info!("系统图像：独立 STA 已退出");
        });
        let worker = match worker
        {
            Ok(worker) => worker,
            Err(error) =>
            {
                let _ = unsafe { CloseHandle(event) };
                return Err(error.to_string());
            }
        }; // 启动失败也释放事件。
        if let Err(error) = initialized.recv().map_err(|error| error.to_string()).and_then(|result| result)
        {
            let _ = worker.join();
            let _ = unsafe { CloseHandle(event) };
            return Err(error);
        }
        Ok(Self { inner: Arc::new(ImageRuntimeInner { id: NEXT_IMAGE_RUNTIME_ID.fetch_add(1, Ordering::Relaxed), queue, event: event_raw, worker: Mutex::new(Some(worker)) }) })
    }

    /// 返回共享请求的接收端；调用方可以在 transport 工作线程等待。
    pub fn request(&self, reference: String, pixels: u32) -> Result<mpsc::Receiver<ImageResult>, String>
    {
        let (reply, response) = mpsc::channel(); // 非阻塞结果发布。
        let stamp = image_file_stamp(&reference);
        let mut state = self.inner.queue.lock().map_err(|_| "图像队列不可用")?; // 入队与失效串行。
        if state.stopped
        {
            return Err("图像线程已停止".into());
        }
        let key = ImageKey { reference, pixels, generation: state.generation, modified: stamp.0, length: stamp.1 }; // 请求代次与文件戳在入口固定。
        if let Some(image) = state.take_cached(&key, true)
        {
            let _ = reply.send(image);
        }
        else
        {
            if state.queue_waiting(key, reply)
            {
                unsafe { SetEvent(HANDLE(self.inner.event as *mut _)) }.map_err(|error| error.to_string())?;
            }
        }
        Ok(response)
    }

    /// 拖动只读取已完成图像，绝不等待缩略图处理器。
    pub fn cached(&self, reference: &str) -> ImageResult
    {
        let stamp = image_file_stamp(reference); // 只命中当前文件戳，旧图不因路径相同被复用。
        let mut state = self.inner.queue.lock().ok()?; // 原生准备阶段仅短暂访问缓存。
        let index = state.cache.iter().rposition(|cached| cached.key.reference == reference && cached.key.modified == stamp.0 && cached.key.length == stamp.1 && cached.image.is_some())?; // 优先最近显示的尺寸。
        let entry = state.cache.remove(index)?; // 拖动访问同样更新 LRU。
        let image = entry.image.clone(); // Arc 只包含复制的像素。
        state.cache.push_back(entry);
        image
    }

    /// Shell 通知当前仅区分重命名，因此保守失效整份有界图像缓存。
    pub fn invalidate(&self)
    {
        if let Ok(mut state) = self.inner.queue.lock()
        {
            state.invalidate();
        }
    }

    /// 正常退出停止入队，释放等待者并等待所属线程自行清理 COM。
    pub fn shutdown(&self)
    {
        if let Ok(mut state) = self.inner.queue.lock()
        {
            state.stopped = true;
            state.invalidate();
        }
        let _ = unsafe { SetEvent(HANDLE(self.inner.event as *mut _)) };
        if let Some(worker) = self.inner.worker.lock().unwrap().take()
        {
            let _ = worker.join();
        }
    }

    /// 进程内身份；收集箱缩略图缓存用它隔离不同测试/运行时。
    pub(crate) fn identity(&self) -> u64 { self.inner.id }

    /// 当前缓存代次；Shell 失效后旧结果不再写回新代次的收集行。
    pub(crate) fn generation(&self) -> u64
    {
        self.inner.queue.lock().map(|state| state.generation).unwrap_or(0)
    }

    /// 收集箱与图像队列共用的文件身份：mtime 纳秒 + 文件长度。
    pub(crate) fn file_stamp(reference: &str) -> (u64, u64) { image_file_stamp(reference) }

    /// 收集箱专用重试入口：Shell 失败结果不永久挡住刷新，已有成功缓存仍直接命中。
    pub fn request_retry(&self, reference: String, pixels: u32) -> Result<mpsc::Receiver<ImageResult>, String>
    {
        let (reply, response) = mpsc::channel();
        let stamp = image_file_stamp(&reference);
        let mut state = self.inner.queue.lock().map_err(|_| "图像队列不可用")?;
        if state.stopped
        {
            return Err("图像线程已停止".into());
        }
        let key = ImageKey { reference, pixels, generation: state.generation, modified: stamp.0, length: stamp.1 };
        if let Some(image) = state.take_cached(&key, false)
        {
            let _ = reply.send(image);
            return Ok(response);
        }
        if state.queue_waiting(key, reply)
        {
            unsafe { SetEvent(HANDLE(self.inner.event as *mut _)) }.map_err(|error| error.to_string())?;
        }
        Ok(response)
    }
}

impl ImageRuntimeInner
{
    /// 工作线程退出后释放唯一事件句柄。
    fn shutdown(&self)
    {
        if let Ok(mut state) = self.queue.lock()
        {
            state.stopped = true;
            state.invalidate();
        }
        let _ = unsafe { SetEvent(HANDLE(self.event as *mut _)) };
        if let Some(worker) = self.worker.lock().unwrap().take()
        {
            let _ = worker.join();
        }
    }
}

impl Drop for ImageRuntimeInner
{
    fn drop(&mut self)
    {
        self.shutdown();
        let _ = unsafe { CloseHandle(HANDLE(self.event as *mut _)) };
    }
}

#[cfg(test)]
mod tests
{
    use super::*;

    fn queue_key(reference: &str, pixels: u32, queue: &ImageQueue) -> ImageKey
    {
        let stamp = image_file_stamp(reference);
        ImageKey { reference: reference.into(), pixels, generation: queue.generation, modified: stamp.0, length: stamp.1 }
    }

    /// 失效必须释放等待者、清除缓存并拒绝旧代次，负缓存也必须有界。
    #[test]
    fn invalidation_and_negative_cache_are_bounded()
    {
        let mut queue = ImageQueue::default(); // 不依赖用户桌面文件的队列测试。
        let (reply, response) = mpsc::channel(); // 模拟正在等待的可见项目。
        let key = queue_key("sample.png", 48, &queue); // 失效前的身份。
        queue.order.push_back(key.clone());
        queue.waiting.insert(key.clone(), vec![reply]);
        queue.remember(key.clone(), None);
        queue.invalidate();
        assert!(response.recv().unwrap().is_none());
        assert_ne!(queue.generation, key.generation);
        assert!(queue.waiting.is_empty() && queue.order.is_empty() && queue.cache.is_empty());
        for index in 0..300
        {
            queue.remember(queue_key(&index.to_string(), 48, &queue), None);
        }
        assert_eq!(queue.cache.len(), 256);
        assert_eq!(queue.cache.front().unwrap().key.reference, "44");
    }

    /// 回退/重试写入的可用像素不能被后来的失败结果覆盖，同一身份只留一份缓存。
    #[test]
    fn remember_prefers_success_and_deduplicates()
    {
        let mut queue = ImageQueue::default();
        let key = queue_key("same.png", 96, &queue);
        let image = Arc::new(ShellImage { width: 1, height: 1, bgra: vec![1, 2, 3, 255], data_url: String::new() });
        queue.remember(key.clone(), Some(image.clone()));
        queue.remember(key.clone(), None);
        assert_eq!(queue.cache.len(), 1);
        assert!(queue.cache[0].image.is_some());
        queue.remember(key.clone(), Some(image));
        assert_eq!(queue.cache.len(), 1);
        queue.remember(key, None);
        assert!(queue.cache[0].image.is_some(), "失败不得覆盖已成功像素");
    }

    /// 收集箱重试入口绕过旧负缓存并重新提取；普通 request 仍保持原负缓存语义。
    #[test]
    fn retry_bypasses_negative_cache_while_request_keeps_it()
    {
        let runtime = ImageRuntime::start().expect("Shell 图像 STA 应可启动");
        let path = std::env::temp_dir().join(format!("desktop-tools-image-retry-{}.png", std::process::id()));
        image::RgbaImage::from_pixel(24, 12, image::Rgba([30, 80, 140, 255])).save(&path).unwrap();
        let reference = path.to_string_lossy().into_owned();
        let generation = runtime.generation();
        let stamp = ImageRuntime::file_stamp(&reference);
        runtime.inner.queue.lock().unwrap().remember(ImageKey { reference: reference.clone(), pixels: 96, generation, modified: stamp.0, length: stamp.1 }, None);
        let normal = runtime.request(reference.clone(), 96).unwrap().recv().unwrap();
        assert!(normal.is_none(), "普通 request 仍命中负缓存");
        let retried = runtime.request_retry(reference, 96).unwrap().recv().unwrap();
        assert!(retried.is_some(), "retry 绕过旧失败并重新得到 Shell 缩略图");
        runtime.shutdown();
        std::fs::remove_file(&path).unwrap();
    }

    /// 同路径改写后 mtime/长度换身份：旧缓存、旧戳请求不得返回旧图，新请求必须重新提取。
    #[test]
    fn cache_identity_follows_rewrites_and_rejects_old_stamp()
    {
        use std::fs::File;
        use std::time::SystemTime;

        let runtime = ImageRuntime::start().expect("Shell 图像 STA 应可启动");
        let path = std::env::temp_dir().join(format!("desktop-tools-image-rewrite-{}.png", std::process::id()));
        let reference = path.to_string_lossy().into_owned();
        image::RgbaImage::from_pixel(24, 12, image::Rgba([230, 30, 30, 255])).save(&path).unwrap();
        let old_stamp = ImageRuntime::file_stamp(&reference);
        let old_key = ImageKey { reference: reference.clone(), pixels: 96, generation: runtime.generation(), modified: old_stamp.0, length: old_stamp.1 };
        let first = runtime.request(reference.clone(), 96).unwrap().recv().unwrap().expect("首次提取应有旧图");
        assert!(runtime.cached(&reference).is_some());

        image::RgbaImage::from_pixel(32, 16, image::Rgba([20, 180, 60, 255])).save(&path).unwrap();
        let changed_stamp = ImageRuntime::file_stamp(&reference);
        assert_ne!(old_stamp, changed_stamp, "改写改变长度/mtime，必须换缓存身份");
        assert!(runtime.cached(&reference).is_none(), "同一路径旧成功图不能命中新文件戳");
        let rewritten = runtime.request(reference.clone(), 96).unwrap().recv().unwrap().expect("新戳请求重新提取");
        assert_eq!((rewritten.width, rewritten.height), (32, 16), "改写后的新请求直接拿到新内容");
        runtime.inner.queue.lock().unwrap().remember(old_key.clone(), Some(first.clone()));
        let after_old_insert = runtime.cached(&reference).expect("新戳结果仍在，旧戳回填不能覆盖或遮蔽它");
        assert_eq!((after_old_insert.width, after_old_insert.height), (32, 16), "旧戳回填也不得被新戳 cached 命中");
        assert!(!Arc::ptr_eq(&first, &after_old_insert), "新戳缓存没有拿到旧图");
        let second = runtime.request(reference.clone(), 96).unwrap().recv().unwrap().expect("新戳缓存可复用");
        assert_eq!((second.width, second.height), (32, 16), "新请求返回新尺寸而非旧图");
        assert!(Arc::ptr_eq(&rewritten, &second));
        assert!(runtime.cached(&reference).is_some());

        // 长度不变只改 mtime：也必须换身份，不能因为路径与长度相同继续返回旧缓存。
        File::options().write(true).open(&path).unwrap().set_modified(SystemTime::now() + Duration::from_secs(5)).unwrap();
        let same_length_stamp = ImageRuntime::file_stamp(&reference);
        assert_eq!(same_length_stamp.1, changed_stamp.1, "测试必须保持长度相同");
        assert_ne!(same_length_stamp, changed_stamp, "仅 mtime 改变也要新身份");
        assert!(runtime.cached(&reference).is_none(), "同长度新 mtime 不命中上一版本图");
        let third = runtime.request(reference.clone(), 96).unwrap().recv().unwrap().expect("同长度改写后应重新提取");
        assert_eq!((third.width, third.height), (32, 16));
        assert!(!Arc::ptr_eq(&second, &third), "返回重新提取的新结果而不是旧成功缓存");
        runtime.shutdown();
        std::fs::remove_file(&path).unwrap();
    }

    /// 等待者键数、每键等待者、负缓存条目与 TTL 均有上限或过期出口。
    #[test]
    fn waiting_and_negative_cache_are_bounded_and_expire()
    {
        let mut queue = ImageQueue::default();
        let key = queue_key("missing.png", 96, &queue);
        queue.remember(key.clone(), None);
        assert!(matches!(queue.take_cached(&key, true), Some(None)), "新负缓存应挡住普通请求");
        queue.cache[0].stored_at = Instant::now() - NEGATIVE_IMAGE_TTL - Duration::from_millis(1);
        assert!(queue.take_cached(&key, true).is_none(), "过期负缓存按未命中处理");
        assert!(queue.cache.is_empty(), "过期项被驱逐");

        let mut first_key = None;
        for index in 0..(MAX_IMAGE_REPLIES_PER_KEY + 5)
        {
            let (reply, response) = mpsc::channel();
            queue.queue_waiting(key.clone(), reply);
            if index < MAX_IMAGE_REPLIES_PER_KEY
            {
                assert!(response.try_recv().is_err(), "同一键在上限内合并等待");
            }
            else
            {
                assert!(response.try_recv().is_ok_and(|value| value.is_none()), "超出每键上限立刻无图结束");
            }
            first_key = Some(key.clone());
        }
        assert_eq!(first_key, Some(key.clone()));
        assert_eq!(queue.waiting.get(&key).map(Vec::len), Some(MAX_IMAGE_REPLIES_PER_KEY));
        for index in 0..(MAX_IMAGE_WAITING + 10)
        {
            let (reply, response) = mpsc::channel();
            queue.queue_waiting(queue_key(&format!("missing-{index}.png"), 96, &queue), reply);
            if index < MAX_IMAGE_WAITING - 1
            {
                assert!(response.try_recv().is_err(), "上限内请求留待处理");
            }
            else
            {
                assert!(response.try_recv().is_ok_and(|value| value.is_none()), "超过等待键上限立刻无图结束");
            }
        }
        assert!(queue.waiting.len() <= MAX_IMAGE_WAITING && queue.order.len() <= MAX_IMAGE_WAITING);
    }
}

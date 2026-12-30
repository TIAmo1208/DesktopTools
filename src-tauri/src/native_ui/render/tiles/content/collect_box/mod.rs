//! 收集行、预览来源、列表滚动、命中与绘制。
use super::*;
use crate::native_ui::render::input::VerticalScrollbar;

#[cfg(test)]
mod tests;

/// 收集箱角色字号快照：标准字号与 UiParams 差值一次解析，绘制、命中、滚动共用这一份。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::native_ui::render) struct CollectFace
{
    /// 标准文本字号来源。
    pub(in crate::native_ui::render) typography: crate::native_ui::render::typography::Typography,
    /// 卡片标题最终字号（`official.collect-box.title.fontOffset`，全局回退 `official.title.fontOffset`）。
    pub(in crate::native_ui::render) header_title: f32,
    /// 折叠摘要最终字号。
    pub(in crate::native_ui::render) subtitle: f32,
    /// 列表行标题最终字号。
    pub(in crate::native_ui::render) row_title: f32,
    /// 列表行摘要最终字号。
    pub(in crate::native_ui::render) row_detail: f32,
    /// 空态/状态文字最终字号。
    pub(in crate::native_ui::render) status: f32,
    /// 参与布局的解析差值，纳入块指纹。
    pub(in crate::native_ui::render) title_offset: f32,
    pub(in crate::native_ui::render) row_title_offset: f32,
    pub(in crate::native_ui::render) row_detail_offset: f32,
}

impl Default for CollectFace
{
    /// 13px 基线的角色默认（不读主题/设置）：测试夹具与未刷新内容用它保持原输出。
    fn default() -> Self
    {
        use crate::native_ui::render::typography::Role;
        Self::from_offsets(crate::native_ui::render::typography::Typography::new(crate::native_ui::render::typography::BASELINE_STANDARD), Role::ReducedCardTitle.default_delta(), Role::CollectRowTitle.default_delta(), Role::CollectRowDetail.default_delta())
    }
}

impl CollectFace
{
    fn from_offsets(typography: crate::native_ui::render::typography::Typography, title_offset: f32, row_title_offset: f32, row_detail_offset: f32) -> Self
    {
        use crate::native_ui::render::typography::Role;
        Self { typography, header_title: typography.size_at_offset(Role::ReducedCardTitle, title_offset), subtitle: typography.size(Role::CollectSubtitle), row_title: typography.size_at_offset(Role::CollectRowTitle, row_title_offset), row_detail: typography.size_at_offset(Role::CollectRowDetail, row_detail_offset), status: typography.size(Role::CollectStatus), title_offset, row_title_offset, row_detail_offset }
    }

    /// 从当前偏好与场景参数快照解析收集箱全部角色字号；显式 fontOffset 只取代默认 Δ。
    pub(in crate::native_ui::render) fn resolve(p: &ApplicationPreferences, params: &crate::native_ui::render::ui_params::UiParams) -> Self
    {
        use crate::native_ui::render::typography::Role;
        let typography = crate::native_ui::render::typography::Typography::from_preferences(p);
        let title_offset = params.font_offset_scoped("official.collect-box", "title.fontOffset", Role::ReducedCardTitle);
        let row_title_offset = params.font_offset("official.collect-box.row.title.fontOffset", Role::CollectRowTitle);
        let row_detail_offset = params.font_offset("official.collect-box.row.detail.fontOffset", Role::CollectRowDetail);
        Self::from_offsets(typography, title_offset, row_title_offset, row_detail_offset)
    }

    /// 卡片标题单行高（保留 1.4615 基线比例常量）。
    pub(in crate::native_ui::render) fn header_line(&self) -> f32 { (self.header_title * 1.4615).round() }

    /// 折叠摘要单行高（保留 12px 基线 14.4 = 1.2 倍行高）。
    pub(in crate::native_ui::render) fn subtitle_line(&self) -> f32 { calibrated_line_height(self.subtitle, 12., 14.4) }

    /// 列表行标题行高（13px 基线 20）。
    pub(in crate::native_ui::render) fn row_title_line(&self) -> f32 { calibrated_line_height(self.row_title, 12., 20.) }

    /// 列表行摘要每行行高（13px 基线 19.5）。
    pub(in crate::native_ui::render) fn row_detail_line(&self) -> f32 { calibrated_line_height(self.row_detail, 11., 19.5) }

    /// 空态/状态文字单行高（13px 基线 19.5）。
    pub(in crate::native_ui::render) fn status_line(&self) -> f32 { calibrated_line_height(self.status, 13., 19.5) }

    /// 状态栏与投放带共用高度：13px 基线 24，随状态文字实测只增长不缩小。
    pub(in crate::native_ui::render) fn status_band(&self) -> f32 { (self.status_line() + 4.5).max(24.) }

    /// 折叠态卡片高度：13px 基线 56，标题 + 折叠摘要块变高时增长且不裁切。
    pub(in crate::native_ui::render) fn closed_height(&self) -> f32 { (self.header_line() + 6. + self.subtitle_line() + 8.).max(56.) }

    /// 展开态标题轨道高：13px 基线 28，标题行盒变高时增长。
    pub(in crate::native_ui::render) fn expanded_track(&self) -> f32 { (self.header_line() + 4.).max(28.) }
}

/// 单行真实行盒：用 TextMeasure 量角色字号下的行高，并按 13px 基线常量校准，保证基线输出不变。
/// 测量失败时按同一条线性比例回退（不按字符估算宽度）。
fn calibrated_line_height(size: f32, baseline_size: f32, baseline_height: f32) -> f32
{
    const SAMPLE: &str = "字";
    let generation = crate::native_ui::render::text_metrics::current_generation();
    let measure = |at: f32| crate::native_ui::render::text_metrics::measure_style_height(SAMPLE, &crate::native_ui::render::typography::TextStyle::caption(at, 400), 100., generation).ok().filter(|height| *height > 0.);
    match (measure(size), measure(baseline_size))
    {
        (Some(current), Some(baseline)) => current * (baseline_height / baseline),
        _ => baseline_height * size.max(0.) / baseline_size,
    }
}

/// 拖动/点击滚动条时的偏移换算：指针相对滑块顶部的抓取偏移 `grab`，结果钳在 `0..max`。
pub(in crate::native_ui::render) fn collect_scroll_from_pointer(area: Rect, scroll_max: f32, pointer_y: f32, grab: f32) -> f32 { VerticalScrollbar::new(area, scroll_max, 0.).map_or(0., |bar| bar.offset(pointer_y, grab)) }

/// 收集箱的一行：标题 + 压缩空行后的摘要（最多三行由绘制侧截断）。
#[derive(Clone, Debug)]
pub(in crate::native_ui::render) struct CollectRow
{
    pub(in crate::native_ui::render) title: String,
    pub(in crate::native_ui::render) summary: String,
    pub(in crate::native_ui::render) source: Option<CollectSource>,                           // 悬停预览的内容来源（图片或 Markdown）。
    pub(in crate::native_ui::render) image: Option<crate::native_ui::render::draw::ImageRef>, // 图片条目的列表缩略图：共享 Shell 缓存像素。
}

/// 收集箱一行的身份事实：文件名、置顶与类型（排序、筛选与双击打开用）。
#[derive(Clone, Debug)]
pub(in crate::native_ui::render) struct CollectMeta
{
    pub name: String,
    /// 当前文件事实；失效行仍可展示，但不可打开或拖出。
    pub available: bool,
    /// 置顶优先：旧界面排序先按置顶分组。
    pub pinned: bool,
    pub kind: crate::backend::features::collect::CollectKind,
}

/// 会话内排序：旧界面 `useState("time")`，不持久化。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::native_ui::render) enum CollectSort
{
    Time,
    Name,
}

/// 一个收集箱实例的视图：排列与筛选来自组件 state（旧界面 `{layout, filters}`），排序只在本会话内。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::native_ui::render) struct CollectView
{
    pub sort: CollectSort,
    /// `separated` = 按类型分离（旧界面 layout）；否则混排。
    pub separated: bool,
    /// 文本 / 图片 / 媒体 / 其他文件是否显示。
    pub filters: [bool; 4],
}

impl Default for CollectView
{
    fn default() -> Self { Self { sort: CollectSort::Time, separated: false, filters: [true; 4] } }
}

impl CollectView
{
    /// 组件 state → 视图：缺字段或类型不对给默认值（旧界面 `readCollectBoxState` 同口径）。
    pub(in crate::native_ui::render) fn read(state: &serde_json::Value) -> Self
    {
        let filter = |name: &str| state.get("filters").and_then(|filters| filters.get(name)).and_then(serde_json::Value::as_bool).unwrap_or(true);
        Self { sort: CollectSort::Time, separated: state.get("layout").and_then(serde_json::Value::as_str) == Some("separated"), filters: [filter("text"), filter("image"), filter("media"), filter("file")] }
    }
}

// 文件名排序入口：Windows 平台自带的比较函数，语义与浏览器 `localeCompare()` 同源（系统默认语言 + 默认选项）。
// windows crate 未启用 `Win32_Globalization`（启用要改共享 manifest 并重编整棵依赖树），这里只声明这一个入口。
#[link(name = "kernel32")]
unsafe extern "system" {
    /// `CompareStringEx(locale = LOCALE_NAME_USER_DEFAULT(空指针), flags = 0, a, len, b, len, …)`。
    fn CompareStringEx(lplocalename: *const u16, dwcmpflags: u32, lpstring1: *const u16, cchcount1: i32, lpstring2: *const u16, cchcount2: i32, lpversioninformation: *const std::ffi::c_void, lpreserved: *const std::ffi::c_void, lparam: isize) -> i32;
}

/// 文件名排序：旧界面 `a.name.localeCompare(b.name)`（不传 locale/options）的等价实现。
/// 浏览器用 ICU、Windows 用 NLS，都按「用户默认语言 + 默认选项」排序，中文因此按拼音而不是码点；
/// 调用失败时退回不区分大小写的字节序，排序不会因为平台调用失败而乱。
fn compare_collect_names(left: &str, right: &str) -> std::cmp::Ordering
{
    let first: Vec<u16> = left.encode_utf16().collect();
    let second: Vec<u16> = right.encode_utf16().collect();
    // cchCount 传实际长度（0 即空串），不是 null 结尾的 -1；空文件名不会越界读。
    let result = unsafe { CompareStringEx(std::ptr::null(), 0, first.as_ptr(), first.len() as i32, second.as_ptr(), second.len() as i32, std::ptr::null(), std::ptr::null(), 0) };
    match result
    {
        1 => std::cmp::Ordering::Less,
        2 => std::cmp::Ordering::Equal,
        3 => std::cmp::Ordering::Greater,
        _ => left.to_lowercase().cmp(&right.to_lowercase()).then_with(|| left.cmp(right)),
    }
}

/// 内容类型 → 筛选列下标（文本 0、图片 1、媒体 2、其他文件 3）；保存方式不参与分组。
fn collect_kind_index(kind: crate::backend::features::collect::CollectKind) -> usize
{
    match kind
    {
        crate::backend::features::collect::CollectKind::Text => 0,
        crate::backend::features::collect::CollectKind::Image => 1,
        crate::backend::features::collect::CollectKind::Media => 2,
        crate::backend::features::collect::CollectKind::File => 3,
    }
}

/// 收集项预览来源：图片项给文件路径，其余给 Markdown 正文。
#[derive(Clone, Debug)]
pub(in crate::native_ui::render) enum CollectSource
{
    Markdown(String),
    Image(std::path::PathBuf),
    /// 普通文件项中的 SVG 只允许原生悬停栅格化，不给图像槽或 WebView。
    NativeVector(std::path::PathBuf),
}

/// 收集箱列表缩略图统一请求 96 物理像素，与浮岛收集卡同尺寸，共享 Shell 图像 STA 与有界缓存。
pub(in crate::native_ui::render) const COLLECT_THUMB_PIXELS: u32 = 96;

/// 收集箱缩略图任务的身份：运行时/代次/路径/像素/文件时间戳/大小，任一变化都重新出图。
type CollectThumbKey = (u64, u64, String, u32, u64, u64);

/// 一次收集缩略图任务：只交给固定工作池，不随图片数创建线程。
struct CollectThumbJob
{
    key: CollectThumbKey,
    path: String,
    pixels: u32,
    images: crate::backend::platform::shell::ImageRuntime,
}

/// 桌面与浮岛共用的异步缩略图完成表：就绪 LRU 有界，loading 去重，完成后唤醒等待者。
#[derive(Default)]
struct CollectThumbs
{
    state: std::sync::Mutex<CollectThumbState>,
    changed: std::sync::Condvar,
    work: std::sync::Condvar,
}

#[derive(Default)]
struct CollectThumbState
{
    loading: std::collections::HashSet<CollectThumbKey>,
    queue: std::collections::VecDeque<CollectThumbJob>,
    ready: std::collections::VecDeque<(CollectThumbKey, crate::native_ui::render::draw::ImageRef)>,
    failed: std::collections::VecDeque<(CollectThumbKey, std::time::Instant)>,
}

static COLLECT_THUMBS: std::sync::LazyLock<CollectThumbs> = std::sync::LazyLock::new(CollectThumbs::default);
static COLLECT_THUMB_WORKERS: std::sync::Once = std::sync::Once::new();
#[cfg(test)]
static COLLECT_THUMB_WORKER_SPAWNS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
const COLLECT_THUMB_CACHE_LIMIT: usize = 256;
const COLLECT_THUMB_MAX_ATTEMPTS: u32 = 3;
const COLLECT_THUMB_WORKER_COUNT: usize = 4; // 固定并发，慢 Shell 最多占住自己的槽位。
const COLLECT_THUMB_QUEUE_LIMIT: usize = 128; // 排队+运行中的任务总量上限，恶意缺失路径不会无限积压。
const COLLECT_THUMB_FAILED_LIMIT: usize = 256; // 失败/背压冷却表上限，过期自动驱逐。
const COLLECT_THUMB_FAILED_TTL: std::time::Duration = std::time::Duration::from_secs(30);
const COLLECT_THUMB_BACKPRESSURE_TTL: std::time::Duration = std::time::Duration::from_secs(3);
const COLLECT_THUMB_RECEIVE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
const COLLECT_THUMB_RETRY_DELAY: std::time::Duration = std::time::Duration::from_millis(150);

impl CollectThumbs
{
    fn key(images: &crate::backend::platform::shell::ImageRuntime, path: &str, pixels: u32) -> CollectThumbKey
    {
        let (modified, length) = images_file_stamp(path);
        (images.identity(), images.generation(), path.to_string(), pixels, modified, length)
    }

    fn ready(&self, key: &CollectThumbKey) -> Option<crate::native_ui::render::draw::ImageRef>
    {
        let mut state = self.state.lock().ok()?;
        let index = state.ready.iter().rposition(|(cached, _)| cached == key)?;
        let entry = state.ready.remove(index)?;
        let image = entry.1.clone();
        state.ready.push_back(entry);
        Some(image)
    }

    /// 仅接收去重、未冷却且队列未满的新任务；被拒请求不阻塞调用方，只留短冷却防止反复刷新重排。
    fn begin(&self, job: CollectThumbJob) -> bool
    {
        let Ok(mut state) = self.state.lock()
        else
        {
            return false;
        };
        let now = std::time::Instant::now();
        state.failed.retain(|(_, until)| *until > now);
        let key = &job.key;
        if state.ready.iter().any(|(cached, _)| cached == key) || state.loading.contains(key) || state.failed.iter().any(|(cached, _)| cached == key)
        {
            return false;
        }
        if state.loading.len() >= COLLECT_THUMB_QUEUE_LIMIT || state.queue.len() >= COLLECT_THUMB_QUEUE_LIMIT
        {
            Self::push_failed(&mut state, key.clone(), now + COLLECT_THUMB_BACKPRESSURE_TTL);
            return false;
        }
        state.loading.insert(key.clone());
        state.queue.push_back(job);
        self.work.notify_one();
        true
    }

    fn push_failed(state: &mut CollectThumbState, key: CollectThumbKey, until: std::time::Instant)
    {
        state.failed.retain(|(cached, _)| cached != &key);
        while state.failed.len() >= COLLECT_THUMB_FAILED_LIMIT
        {
            state.failed.pop_front();
        }
        state.failed.push_back((key, until));
    }

    /// 完成时校验新鲜度：旧戳/旧代次结果只释放 loading，不写 ready、失败表或触发通知。
    fn finish(&self, key: &CollectThumbKey, image: Option<crate::native_ui::render::draw::ImageRef>, current: bool) -> bool
    {
        let mut success = false;
        if let Ok(mut state) = self.state.lock()
        {
            state.loading.remove(key);
            if current
            {
                if let Some(image) = image
                {
                    state.ready.retain(|(cached, _)| cached != key && !(cached.0 == key.0 && cached.2 == key.2 && cached.3 == key.3));
                    state.ready.push_back((key.clone(), image));
                    while state.ready.len() > COLLECT_THUMB_CACHE_LIMIT
                    {
                        state.ready.pop_front();
                    }
                    state.failed.retain(|(cached, _)| cached != key);
                    // 在释放完成表锁前发出刷新：等锁的读取线程（桌面/浮岛）一旦看见就绪图，刷新通知已排队。
                    crate::native_ui::render::resident::collect_thumbnail_changed();
                    success = true;
                }
                else
                {
                    Self::push_failed(&mut state, key.clone(), std::time::Instant::now() + COLLECT_THUMB_FAILED_TTL);
                }
            }
        }
        self.changed.notify_all();
        success
    }
}

/// 与图像队列同口径的文件身份（mtime 纳秒 + 长度）；缺失文件为空戳。
fn images_file_stamp(path: &str) -> (u64, u64) { crate::backend::platform::shell::ImageRuntime::file_stamp(path) }

/// 一次缩略图提取：先做本地 96px 回退，成功即结束且完全不排 Shell；回退失败才走共享 Shell，
/// 单次等待有上限并有限重试，慢 Shell 只占固定工作池里的一个槽位，不无限挂住任务。
fn settle_collect_thumbnail(path: &str, pixels: u32, mut request: impl FnMut() -> Option<std::sync::mpsc::Receiver<Option<std::sync::Arc<crate::backend::platform::windows::shell_image::ShellImage>>>>, mut fallback: impl FnMut(&str, u32) -> Option<crate::native_ui::render::draw::ImageRef>, mut still_current: impl FnMut() -> bool, receive_timeout: std::time::Duration, retry_delay: std::time::Duration, max_attempts: u32) -> Option<crate::native_ui::render::draw::ImageRef>
{
    for attempt in 1..=max_attempts.max(1)
    {
        if !still_current()
        {
            return None;
        }
        if attempt == 1
            && let Some(image) = fallback(path, pixels)
        {
            return Some(image); // 回退成功不排 Shell，不存在迟到结果覆盖或重复任务。
        }
        if let Some(receiver) = request()
        // 仅回退失败才排入共享 Shell STA。
        {
            match receiver.recv_timeout(receive_timeout)
            {
                Ok(Some(image)) => return Some(crate::native_ui::render::draw::ImageRef::new(image)),
                Ok(None) | Err(std::sync::mpsc::RecvTimeoutError::Disconnected) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) =>
                {}
            }
        }
        if !still_current()
        {
            return None;
        }
        if attempt < max_attempts && !retry_delay.is_zero()
        {
            std::thread::sleep(retry_delay.saturating_mul(attempt));
        }
    }
    None
}

/// 单个后台任务的完整生命周期：提取、校验新鲜度、提交完成表，再通知桌面与浮岛。
fn run_collect_thumbnail_job(job: CollectThumbJob)
{
    let path = job.path;
    let pixels = job.pixels;
    let key = job.key;
    let images = job.images;
    let request_runtime = images.clone();
    let request_path = path.clone();
    let current_runtime = images.clone();
    let current_path = path.clone();
    let current_key = key.clone();
    let image = settle_collect_thumbnail(
        &path,
        pixels,
        || request_runtime.request_retry(request_path.clone(), pixels).ok(),
        |fallback_path, side| decode_thumbnail_fallback(Path::new(fallback_path), side),
        move || {
            let (modified, length) = images_file_stamp(&current_path);
            current_runtime.identity() == current_key.0 && current_runtime.generation() == current_key.1 && (modified, length) == (current_key.4, current_key.5)
        },
        COLLECT_THUMB_RECEIVE_TIMEOUT,
        COLLECT_THUMB_RETRY_DELAY,
        COLLECT_THUMB_MAX_ATTEMPTS,
    );
    let fresh = CollectThumbs::key(&images, &path, pixels) == key; // 文件在提取期间改写/运行时换代都算旧结果。
    let success = COLLECT_THUMBS.finish(&key, image, fresh);
    if !fresh
    {
        return;
    }
    if !success
    {
        crate::log_warn!("收集箱：缩略图提取与回退均失败，保持条目可用，项目：{path}");
    }
}

/// 固定工作池消费共享队列；线程是常驻后台的 detached 工作者，不随图片数增长，也不 join UI。
fn collect_thumbnail_worker()
{
    loop
    {
        let job = {
            let mut state = COLLECT_THUMBS.state.lock().unwrap_or_else(|error| error.into_inner());
            loop
            {
                if let Some(job) = state.queue.pop_front()
                {
                    break job;
                }
                state = COLLECT_THUMBS.work.wait(state).unwrap_or_else(|error| error.into_inner());
            }
        };
        run_collect_thumbnail_job(job);
    }
}

fn ensure_collect_thumbnail_workers()
{
    COLLECT_THUMB_WORKERS.call_once(|| {
        for index in 0..COLLECT_THUMB_WORKER_COUNT
        {
            let spawned = std::thread::Builder::new().name(format!("desktop-tools-collect-thumb-{index}")).spawn(collect_thumbnail_worker);
            match spawned
            {
                Ok(_) =>
                {
                    #[cfg(test)]
                    COLLECT_THUMB_WORKER_SPAWNS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                }
                Err(error) => crate::log_warn!("收集箱：无法启动缩略图工作线程 {index}：{error}"),
            }
        }
    });
}

#[cfg(test)]
fn collect_thumbnail_worker_spawns() -> usize { COLLECT_THUMB_WORKER_SPAWNS.load(std::sync::atomic::Ordering::SeqCst) }

/// 测试用：收集箱共享工作池与完成表是进程级资源，占满队列的恶意夹具不能与其它运行时用例并行互相影响。
#[cfg(test)]
static COLLECT_THUMBS_TEST_SERIAL: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 收集箱列表与浮岛共用的非阻塞缩略图入口：命中就绪缓存直接返回，否则只排队并返回 None。
pub(in crate::native_ui::render) fn collect_thumbnail_lookup(images: &crate::backend::platform::shell::ImageRuntime, path: &str, pixels: u32) -> Option<crate::native_ui::render::draw::ImageRef>
{
    let key = CollectThumbs::key(images, path, pixels);
    if let Some(image) = COLLECT_THUMBS.ready(&key)
    {
        return Some(image);
    }
    if let Some(image) = images.cached(path)
    // 图像队列按当前文件戳命中，改写后的旧图不会从这里返回。
    {
        return Some(crate::native_ui::render::draw::ImageRef::new(image));
    }
    ensure_collect_thumbnail_workers();
    COLLECT_THUMBS.begin(CollectThumbJob { key, path: path.to_string(), pixels, images: images.clone() });
    None
}

/// 给浮岛读取线程等后台调用：非阻塞排队后等待至本次截止时间，不占常驻泵线程。
pub(in crate::native_ui::render) fn collect_thumbnail(images: &crate::backend::platform::shell::ImageRuntime, path: &str, deadline: std::time::Instant) -> Option<crate::native_ui::render::draw::ImageRef>
{
    if let Some(image) = collect_thumbnail_lookup(images, path, COLLECT_THUMB_PIXELS)
    {
        return Some(image);
    }
    let key = CollectThumbs::key(images, path, COLLECT_THUMB_PIXELS); // 以排队后的当前文件戳等待，改写后的新任务不会等错旧键。
    let mut state = COLLECT_THUMBS.state.lock().ok()?;
    loop
    {
        if let Some(index) = state.ready.iter().rposition(|(cached, _)| cached == &key)
        {
            let entry = state.ready.remove(index)?;
            let image = entry.1.clone();
            state.ready.push_back(entry);
            return Some(image);
        }
        if !state.loading.contains(&key)
        {
            return None;
        }
        let now = std::time::Instant::now();
        if now >= deadline
        {
            return None;
        }
        let (next, _) = COLLECT_THUMBS.changed.wait_timeout(state, deadline.saturating_duration_since(now)).ok()?;
        state = next;
    }
}

/// 没有 Shell 图像 STA 的测试/诊断回退：按 96px 目标解码首帧，不展开整幅预览尺寸。
fn decode_thumbnail_fallback(path: &Path, pixels: u32) -> Option<crate::native_ui::render::draw::ImageRef>
{
    let side = pixels.max(1);
    let frame = crate::native_ui::render::preview::decode_compact_thumbnail_sized(path, (side, side)).ok()?;
    let image = crate::backend::platform::windows::shell_image::ShellImage { width: frame.width as i32, height: frame.height as i32, bgra: frame.bgra, data_url: String::new() };
    Some(crate::native_ui::render::draw::ImageRef::new(std::sync::Arc::new(image)))
}

/// 收集项标题：文本取首个 Markdown 标题（没有就给文件名词干），其他内容用显示名。
pub(in crate::native_ui::render) fn collect_title(item: &crate::backend::features::collect::CollectItem) -> String
{
    match item.kind
    {
        crate::backend::features::collect::CollectKind::Text => markdown_title(&item.content).unwrap_or_else(|| item.display_name.clone()),
        _ => item.display_name.clone(),
    }
}

/// 图片的实际格式标签：优先取真实源路径的扩展名，其次显示名；统一大写，不写笼统的「图片」。
fn collect_image_format(item: &crate::backend::features::collect::CollectItem) -> String
{
    let extension = |value: &str| Path::new(value).extension().and_then(|extension| extension.to_str()).filter(|extension| !extension.is_empty()).map(str::to_ascii_uppercase);
    item.path.as_deref().and_then(extension).or_else(|| extension(&item.display_name)).unwrap_or_else(|| "未知格式".to_string())
}

/// 收集项摘要：只有映射目标缺失/不可访问时降级；可用项按内容类型给真实格式或预览文字。
pub(in crate::native_ui::render) fn collect_summary(item: &crate::backend::features::collect::CollectItem) -> String
{
    if !item.available
    {
        "源路径无法访问".to_string()
    }
    else
    {
        match item.kind
        {
            crate::backend::features::collect::CollectKind::Text => compact_summary(&collect_excerpt(&item.content)),
            crate::backend::features::collect::CollectKind::Image => collect_image_format(item),
            crate::backend::features::collect::CollectKind::Media => crate::backend::features::collect::media_label(Path::new(&item.display_name)).or_else(|| item.path.as_deref().and_then(|path| crate::backend::features::collect::media_label(Path::new(path)))).unwrap_or("媒体").to_string(),
            crate::backend::features::collect::CollectKind::File => item.path.clone().unwrap_or_else(|| item.display_name.clone()),
        }
    }
}

/// 内容与已取到的缩略图 → 列表行：预览来源只看真实内容类型与可用性，不区分是复制、移动还是映射。
pub(in crate::native_ui::render) fn collect_row_with_thumb(item: &crate::backend::features::collect::CollectItem, image: Option<crate::native_ui::render::draw::ImageRef>) -> CollectRow
{
    let base_title = collect_title(item);
    let title = if item.available { base_title } else { format!("{base_title}（不可用）") };
    let summary = if !item.available
    {
        match item.path.as_deref().filter(|path| !path.is_empty())
        {
            Some(path) => format!("{path}\n源路径无法访问"),
            None => "源路径无法访问".to_string(),
        }
    }
    else
    {
        collect_summary(item)
    };
    CollectRow {
        title,
        summary,
        source: match (item.available, item.kind, item.path.as_deref())
        {
            (true, crate::backend::features::collect::CollectKind::Image, Some(path)) => Some(CollectSource::Image(path.into())),
            (true, crate::backend::features::collect::CollectKind::File, Some(path)) if std::path::Path::new(path).extension().and_then(|value| value.to_str()).is_some_and(crate::backend::features::image_formats::is_native_vector_preview_extension) => Some(CollectSource::NativeVector(path.into())),
            (true, crate::backend::features::collect::CollectKind::Text, _) => Some(CollectSource::Markdown(item.content.clone())),
            _ => None,
        },
        image: if item.kind == crate::backend::features::collect::CollectKind::Image && item.available
        {
            image
        }
        else
        {
            None
        },
    }
}

/// 只有可用的图片内容才向缩略图提供者取图；映射与根目录文件走同一分支，失效映射直接降级。
fn collect_row_with_provider(item: &crate::backend::features::collect::CollectItem, mut thumbnail: impl FnMut(&str) -> Option<crate::native_ui::render::draw::ImageRef>) -> CollectRow
{
    let image = if item.kind == crate::backend::features::collect::CollectKind::Image && item.available
    {
        item.path.as_deref().and_then(|path| thumbnail(path))
    }
    else
    {
        None
    };
    collect_row_with_thumb(item, image)
}

/// 列表行读取入口：有图像服务时所有图片（含映射）只取就绪缓存/排队，绝不在读取线程等待提取；
/// 没有服务的诊断/旧测试仍走纯解码回退。
pub(super) fn collect_row_with_images(item: &crate::backend::features::collect::CollectItem, images: Option<&crate::backend::platform::shell::ImageRuntime>) -> CollectRow
{
    match images
    {
        Some(images) => collect_row_with_provider(item, |path| collect_thumbnail_lookup(images, path, COLLECT_THUMB_PIXELS)),
        None => collect_row_with_provider(item, |path| decode_thumbnail_fallback(std::path::Path::new(path), COLLECT_THUMB_PIXELS)),
    }
}

pub(super) fn collect_row(item: &crate::backend::features::collect::CollectItem) -> CollectRow { collect_row_with_images(item, None) }

/// 收起态的标题与摘要（页面 `CollectBox` 同口径）：取创建时间最新的一条，与置顶无关；
/// 文本给首个 Markdown 标题（没有就用文件名）与正文摘要首行，图片给实际格式，媒体给「音频/视频」，其他文件给「文件」。
/// 摘要为空就是没有第二行，不拿列表行的占位文案（如「源路径无法访问」）冒充摘要。
pub(in crate::native_ui::render) fn latest_peek(items: &[crate::backend::features::collect::CollectItem]) -> Option<(String, String)>
{
    let latest = items.iter().max_by_key(|item| item.created_unix_ms)?;
    let title = match latest.kind
    {
        crate::backend::features::collect::CollectKind::Text => markdown_title(&latest.content).unwrap_or_else(|| latest.display_name.clone()),
        _ => latest.display_name.clone(),
    };
    let summary = match latest.kind
    {
        crate::backend::features::collect::CollectKind::Text => collect_excerpt(&latest.content).lines().next().unwrap_or("").trim().to_string(),
        crate::backend::features::collect::CollectKind::Image =>
        {
            if latest.available
            {
                collect_image_format(latest)
            }
            else
            {
                "源路径无法访问".to_string()
            }
        }
        crate::backend::features::collect::CollectKind::Media => crate::backend::features::collect::media_label(Path::new(&latest.display_name)).or_else(|| latest.path.as_deref().and_then(|path| crate::backend::features::collect::media_label(Path::new(path)))).unwrap_or("媒体").to_string(),
        crate::backend::features::collect::CollectKind::File => "文件".to_string(),
    };
    Some((title, summary))
}

/// 文本收集项的首个 Markdown 标题（`# 标题` 到 `###### 标题`），没有就给 None。
fn markdown_title(content: &str) -> Option<String>
{
    content.lines().find_map(|line| {
        let trimmed = line.trim_start();
        let hashes = trimmed.chars().take_while(|character| *character == '#').count();
        (1..=6).contains(&hashes).then(|| trimmed[hashes..].trim()).filter(|title| !title.is_empty()).map(str::to_string)
    })
}

/// 收集箱一行的实际高度：旧界面 `.official-component__collect li` 的盒模型，文字行盒按角色字号派生——
/// 边框 1 + 内距 6、标题行高 13px 基线 20、摘要每行 13px 基线 19.5 最多三行；有图片时至少容纳图像槽（宽 × 2/3）。
fn collect_summary_lines(item: &CollectRow) -> impl Iterator<Item = &str> { item.summary.lines().take(3) }

/// 按条目来源保留图像槽，不依赖解码能否成功。
fn has_image_slot(item: &CollectRow) -> bool { matches!(item.source, Some(CollectSource::Image(_))) }

/// 一行收集项的布局盒：标题/摘要行高按角色快照派生，与图片槽取最大后加固定内距与边框。
#[derive(Clone, Copy)]
struct CollectRowBox
{
    title_h: f32,
    summary_h: f32,
    height: f32,
}

fn collect_row_box(item: &CollectRow, image_width: f32, face: &CollectFace) -> CollectRowBox
{
    let title_h = face.row_title_line();
    let summary_h = face.row_detail_line();
    let text = title_h + collect_summary_lines(item).count() as f32 * summary_h;
    let image = if has_image_slot(item) { image_width * 2. / 3. } else { 0. };
    CollectRowBox { title_h, summary_h, height: text.max(image) + 12. + 2. }
}

/// 一条收集行的内容绘制：图像槽、标题与摘要规则。
fn draw_collect_row(list: &mut DrawList, item: &CollectRow, rect: Rect, visible_rect: Rect, image_width: f32, color: Color, face: &CollectFace)
{
    let metrics = collect_row_box(item, image_width, face);
    let content_x = rect.x + 1. + 6.;
    // 图片条目：左侧图像槽（宽取偏好，高 = 宽 × 2/3，纵向居中），文字右移槽宽 + 间距 10（旧 `gap: 10px`）。
    let text_x = if has_image_slot(item)
    {
        let slot_w = image_width.min((rect.width - 2.).max(0.));
        let slot_h = (slot_w * 2. / 3.).min((rect.height - 2.).max(0.));
        let slot = Rect::new(content_x, rect.y + (rect.height - slot_h) / 2., slot_w, slot_h);
        if let Some(image) = &item.image
        {
            let target = crate::native_ui::render::draw::fit_center((image.width(), image.height()), slot);
            if target.width > 0. && target.height > 0.
            {
                list.push_tagged(crate::native_ui::render::geometry_dump::keys::COLLECT_ITEM_IMAGE, DrawCommand::Image { rect: target, image: image.clone() });
            }
        }
        else if slot.width > 0. && slot.height > 0.
        {
            // 可用图片只是尚未就绪：中性占位，绝不冒充「不可用」；后台结果到达后由常驻刷新替换。
            list.push(DrawCommand::FillRoundRect { rect: slot, radius: 4., color: color.with_alpha(0.08) });
            list.push(DrawCommand::Caption { rect: slot, text: "加载中".into(), size: face.row_detail, weight: 400, color: color.with_alpha(0.55), align: TextAlign::Center });
        }
        content_x + slot_w + 10.
    }
    else
    {
        content_x
    };
    let text_w = (rect.right() - 7. - text_x).max(0.);
    let title_y = rect.y + 1. + 6.;
    if text_w > 0. && title_y < visible_rect.bottom() && title_y + metrics.title_h > visible_rect.y
    {
        list.push_tagged(crate::native_ui::render::geometry_dump::keys::COLLECT_ITEM_TITLE, DrawCommand::Caption { rect: Rect::new(text_x, title_y, text_w, metrics.title_h), text: item.title.clone(), size: face.row_title, weight: 400, color, align: TextAlign::Start });
    }
    let summary_top = title_y + metrics.title_h;
    if text_w > 0.
    {
        // 预留与绘制消费同一组摘要行；每行按当下列宽省略，不在已分配的行内再次换行。
        for (index, line) in collect_summary_lines(item).enumerate()
        {
            let line_box = Rect::new(text_x, summary_top + index as f32 * metrics.summary_h, text_w, metrics.summary_h);
            if line_box.y < visible_rect.bottom() && line_box.bottom() > visible_rect.y
            {
                list.push_tagged(crate::native_ui::render::geometry_dump::keys::COLLECT_ITEM_SUMMARY, DrawCommand::Caption { rect: line_box, text: line.into(), size: face.row_detail, weight: 400, color: color.with_alpha(0.78), align: TextAlign::Start });
            }
        }
    }
}

/// Markdown 摊平成纯文本摘要（页面 `collectExcerpt` 同口径）：行内强调/链接只取文字，图片转「[图片：说明]」，
/// 代码块、列表项与段落之间保留换行；不做渲染，不执行任何脚本。
fn collect_excerpt(markdown: &str) -> String
{
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let mut out = String::new();
    let mut image_alt = String::new();
    let mut in_image = false;
    for event in Parser::new(markdown)
    {
        match event
        {
            Event::Start(Tag::Image { .. }) => in_image = true,
            Event::End(TagEnd::Image) =>
            {
                in_image = false;
                out.push_str(&format!("[图片：{}]", image_alt.trim()));
                image_alt.clear();
            }
            Event::Text(text) | Event::Code(text) =>
            {
                if in_image
                {
                    image_alt.push_str(&text);
                }
                else
                {
                    out.push_str(&text);
                }
            }
            Event::SoftBreak | Event::HardBreak => out.push('\n'),
            Event::End(TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::Item | TagEnd::CodeBlock) => out.push('\n'),
            _ =>
            {}
        }
    }
    out
}

/// 收集项摘要：去掉无意义空行与行首缩进，最多保留三行（视觉规范的展开态上限）。
fn compact_summary(content: &str) -> String { content.lines().map(str::trim).filter(|line| !line.is_empty()).take(3).collect::<Vec<_>>().join("\n") }

/// 按角色快照切收集箱底部两条带：13px 基线各 24 DIP，状态文字变高时同步增长并互挤；返回（列表区、投放带、状态栏）。
fn collect_bands_for(area: Rect, face: &CollectFace) -> (Rect, Rect, Rect)
{
    let band = face.status_band();
    // 矮于三倍带高的内容盒不切两条带：页面最小内容视口 164×110 才有这个空间，过矮时先保证列表可见。
    if area.height < band * 3.
    {
        let empty = Rect::new(area.x, area.bottom(), area.width, 0.);
        return (area, empty, empty);
    }
    let list_h = (area.height - 2. * band).max(0.);
    let status = Rect::new(area.x, area.bottom() - band, area.width, band);
    let drop = Rect::new(area.x, status.y - band, area.width, band);
    (Rect::new(area.x, area.y, area.width, list_h), drop, status)
}

/// 13px 基线测试与未接入内容的诊断调用保留的默认带高入口。
#[cfg(test)]
pub(in crate::native_ui::render) fn collect_bands(area: Rect) -> (Rect, Rect, Rect) { collect_bands_for(area, &CollectFace::default()) }

impl Content
{
    /// 收集箱底部两条带（列表区、投放带、状态栏）：绘制、命中、投放与滚动共用同一份角色快照。
    pub(in crate::native_ui::render) fn collect_bands(&self, area: Rect) -> (Rect, Rect, Rect) { collect_bands_for(area, &self.collect_face) }

    /// 收集箱字号/行高角色快照：标题布局、命中与诊断读取这一份。
    pub(in crate::native_ui::render) fn collect_face(&self) -> CollectFace { self.collect_face }

    /// 收集箱滚动条几何：轨道（右侧 4 DIP 整列）与滑块；不可滚动时返回 None。
    pub(in crate::native_ui::render) fn collect_scrollbar(&self, area: Rect, instance: &str) -> Option<(Rect, Rect)> { self.collect_vertical_bar(area, instance).map(|bar| (bar.track, bar.thumb)) }

    fn collect_vertical_bar(&self, area: Rect, instance: &str) -> Option<VerticalScrollbar> { VerticalScrollbar::new(area, self.collect_scroll_max(area, instance), self.collect_scroll(instance)) }

    /// 某实例的可见行源下标：先按该实例的筛选，再按置顶/排序；分离布局再按类型分组（旧界面 `orderCollectViewItems`）。
    fn collect_order(&self, instance: &str) -> Vec<usize>
    {
        let view = self.collect_view(instance);
        let mut order: Vec<usize> = (0..self.collect.len()).filter(|index| self.collect_meta.get(*index).is_none_or(|meta| view.filters[collect_kind_index(meta.kind)])).collect();
        if view.sort == CollectSort::Name
        {
            // 名称排序：置顶优先，再按系统默认语言的排序（旧界面 `localeCompare`，中文按拼音）；
            // `sort_by` 稳定，排序相等时保留来源顺序（后端按时间倒序）。
            order.sort_by(|a, b| {
                let (left, right) = (&self.collect_meta[*a], &self.collect_meta[*b]);
                right.pinned.cmp(&left.pinned).then_with(|| compare_collect_names(&left.name, &right.name))
            });
        }
        if view.separated
        {
            // 分离：文本 → 图片 → 媒体 → 其他文件，各组内保持当前顺序。
            let mut grouped = Vec::with_capacity(order.len());
            for kind in 0..4
            {
                grouped.extend(order.iter().copied().filter(|index| self.collect_meta.get(*index).is_some_and(|meta| collect_kind_index(meta.kind) == kind)));
            }
            order = grouped;
        }
        order
    }

    /// 某实例的视图状态；未登记给默认值（混排、全部显示、按时间）。
    pub(in crate::native_ui::render) fn collect_view(&self, instance: &str) -> CollectView { self.collect_views.get(instance).copied().unwrap_or_default() }

    /// 记录某实例的视图状态（排序只在本会话内，筛选/排列由调用方另存到组件 state）。
    pub(in crate::native_ui::render) fn set_collect_view(&mut self, instance: &str, view: CollectView)
    {
        self.collect_views.insert(instance.to_string(), view);
        self.prune_collect_selections();
    }

    pub(super) fn prune_collect_selections(&mut self)
    {
        self.collect_selections.retain(|id, selected| {
            let Some(view) = self.collect_views.get(id)
            else
            {
                return false;
            };
            let visible: std::collections::HashSet<_> = self.collect_meta.iter().filter(|m| m.available && view.filters[collect_kind_index(m.kind)]).map(|m| m.name.as_str()).collect();
            selected.retain_ids(|name| visible.contains(name));
            !selected.is_empty()
        });
    }

    fn selectable_collect_names(&self, id: &str) -> Vec<String> { self.collect_order(id).into_iter().filter_map(|i| self.available_collect_name(i).map(str::to_owned)).collect() }

    /// 按下至启动之间若刷新、失效或筛选改变了组，不把不可见文件带出。
    pub(in crate::native_ui::render) fn collect_drag_matches(&self, id: &str, frozen: &[String]) -> bool
    {
        let Some(sel) = self.collect_selections.get(id)
        else
        {
            return false;
        };
        let selected: std::collections::HashSet<_> = sel.ids().iter().collect();
        self.selectable_collect_names(id).into_iter().filter(|name| selected.contains(name)).eq(frozen.iter().cloned())
    }

    pub(in crate::native_ui::render) fn select_all_collect(&mut self, id: &str) -> bool
    {
        if !self.collect_views.contains_key(id)
        {
            return false;
        }
        let names = self.selectable_collect_names(id);
        self.collect_selections.entry(id.into()).or_default().select_all(names);
        self.bump_instance(id);
        true
    }

    /// 只从本格可见、可用的条目中选择，导出集合按当前呈现顺序而不是点击顺序排列。
    pub(in crate::native_ui::render) fn select_collect(&mut self, id: &str, row: usize, ctrl: bool, shift: bool, preserve_group: bool) -> Vec<String>
    {
        let Some(target) = self.available_collect_name(row).map(str::to_owned)
        else
        {
            return vec![];
        };
        let order = self.selectable_collect_names(id);
        let sel = self.collect_selections.entry(id.into()).or_default();
        if !(preserve_group && !ctrl && !shift && sel.contains(&target))
        {
            sel.click_identity(target.clone(), ctrl, |anchor, name| {
                if !shift
                {
                    return None;
                }
                let a = order.iter().position(|v| v == anchor)?;
                let b = order.iter().position(|v| v == name)?;
                Some(order[a.min(b)..=a.max(b)].to_vec())
            });
        }
        let names = if sel.contains(&target) { order.into_iter().filter(|n| sel.contains(n)).collect() } else { vec![] };
        self.bump_instance(id);
        names
    }

    /// 某实例当前悬停的行号（不持久化；只影响条目强调表面）。
    pub(in crate::native_ui::render) fn collect_hover(&self, instance: &str) -> Option<usize> { self.collect_hover_rows.borrow().get(instance).copied() }

    /// 原子保存成功后的快速采纳，只处理现有文本；过大或未知条目交给后台全量读取。
    pub(in crate::native_ui::render) fn apply_collect_saved(&mut self, name: &str, text: &str) -> bool
    {
        // ponytail: 输入线程只即时投影小笔记，大正文继续走后台读取。
        if text.len() > 64 * 1024
        {
            return false;
        }
        let Some(index) = self.collect_meta.iter().position(|meta| meta.name == name && meta.kind == crate::backend::features::collect::CollectKind::Text)
        else
        {
            return false;
        };
        let Some(row) = self.collect.get_mut(index)
        else
        {
            return false;
        };
        if matches!(&row.source,Some(CollectSource::Markdown(current)) if current==text)
        {
            return true;
        }
        let excerpt = collect_excerpt(text);
        row.title = markdown_title(text).unwrap_or_else(|| name.trim_end_matches(".md").into());
        row.summary = compact_summary(&excerpt);
        row.source = Some(CollectSource::Markdown(text.into()));
        if self.collect_peek_name.as_deref() == Some(name)
        {
            self.collect_peek = Some((row.title.clone(), excerpt.lines().next().unwrap_or("").trim().into()));
        }
        self.bump_kind("collect");
        true
    }

    /// 记录某实例悬停的行号；`None` 清掉。
    pub(in crate::native_ui::render) fn set_collect_hover(&self, instance: &str, row: Option<usize>)
    {
        match row
        {
            Some(row) => self.collect_hover_rows.borrow_mut().insert(instance.to_string(), row),
            None => self.collect_hover_rows.borrow_mut().remove(instance),
        };
    }

    /// 某实例当前可见的行数（筛选后）。
    pub(in crate::native_ui::render) fn collect_visible(&self, instance: &str) -> usize { self.collect_order(instance).len() }

    /// 某实例可见内容总高（含间距），用于滚动范围。
    pub(in crate::native_ui::render) fn collect_total_height(&self, instance: &str) -> f32
    {
        let mut height = 0f32;
        for index in self.collect_order(instance)
        {
            height += collect_row_box(&self.collect[index], self.collect_image_width, &self.collect_face).height + 6.;
        }
        height
    }

    /// 可滚动范围：内容高于内容盒时的最大偏移。
    pub(in crate::native_ui::render) fn collect_scroll_max(&self, area: Rect, instance: &str) -> f32 { (self.collect_total_height(instance) - area.height).max(0.) }

    /// 读取/写入某实例的滚动偏移；到边界钳位。
    pub(in crate::native_ui::render) fn collect_scroll(&self, instance: &str) -> f32 { self.scrolls.borrow().get(instance).copied().unwrap_or(0.) }
    pub(in crate::native_ui::render) fn set_collect_scroll(&self, instance: &str, value: f32)
    {
        self.scrolls.borrow_mut().insert(instance.to_string(), value.max(0.));
        self.bump_instance(instance); // 滚动后该块必须重建，不能复用旧行位置。
    }

    /// 收集箱行布局（含滚动）：列表 1px 内距、每条按旧 CSS 的 li 盒、行间距 6；只保留与内容盒相交的行。
    pub(in crate::native_ui::render) fn collect_layout_for(&self, area: Rect, instance: &str) -> Vec<(usize, Rect)> { self.collect_rows_in(area, instance).into_iter().map(|(i, _, visible)| (i, visible)).collect() }

    /// 文字和缩略图按完整行排版，只有指针命中及视口裁剪取可见片段。
    fn collect_rows_in(&self, area: Rect, instance: &str) -> Vec<(usize, Rect, Rect)>
    {
        let scroll = self.collect_scroll(instance);
        let mut layout = Vec::new();
        let mut y = 1f32;
        for index in self.collect_order(instance)
        {
            let height = collect_row_box(&self.collect[index], self.collect_image_width, &self.collect_face).height;
            let top = area.y + y - scroll;
            let bottom = top + height;
            if bottom > area.y && top < area.bottom()
            {
                let clipped_top = top.max(area.y);
                let clipped_bottom = bottom.min(area.bottom());
                let full = Rect::new(area.x + 1., top, (area.width - 2.).max(0.), height);
                layout.push((index, full, Rect::new(full.x, clipped_top, full.width, clipped_bottom - clipped_top)));
            }
            y += height + 6.;
        }
        layout
    }

    /// 指针落在那一条收集项上；不在任何一行的可见范围内给 None。
    pub(in crate::native_ui::render) fn collect_row_at(&self, area: Rect, instance: &str, point: (f32, f32)) -> Option<usize> { self.collect_layout_for(area, instance).into_iter().find(|(_, rect)| rect.contains(point.0, point.1)).map(|(index, _)| index) }

    /// 最新一条收集项的（标题、摘要首行）：收起态标题轨道用（页面 collapsedTitle / subtitle）。
    /// 摘要为空表示页面不画第二行（`{subtitle && <p>}`），折叠标题仍按两行块居中。
    pub(in crate::native_ui::render) fn collect_peek(&self) -> Option<(&str, &str)> { self.collect_peek.as_ref().map(|(title, summary)| (title.as_str(), summary.as_str())) }

    /// 收集箱列表是否已成功读取过：新建按钮的可用条件（旧界面 `toolbar.ready`）。
    pub(in crate::native_ui::render) fn collect_ready(&self) -> bool { self.collect_ready }

    /// 第 index 条的预览内容。
    pub(in crate::native_ui::render) fn collect_preview(&self, index: usize) -> Option<&CollectSource> { self.collect.get(index)?.source.as_ref() }

    /// 第 `index` 行的收集项文件名（与绘制行同序，双击打开编辑窗用）。
    pub(in crate::native_ui::render) fn collect_name(&self, index: usize) -> Option<&str> { self.collect_meta.get(index).map(|meta| meta.name.as_str()) }

    pub(in crate::native_ui::render) fn available_collect_name(&self, index: usize) -> Option<&str> { self.collect_meta.get(index).filter(|meta| meta.available).map(|meta| meta.name.as_str()) }

    pub(super) fn draw_collect(&self, list: &mut DrawList, area: Rect, id: &str, color: Color, _params: &crate::native_ui::render::ui_params::UiParams, row_style: &crate::native_ui::render::theme::RowStyle)
    {
        // 行/状态文字与行盒/带高都取同一份角色快照，布局与命中不再各算一套。
        let face = &self.collect_face;
        let mut row = |label: &str, y: f32, align: TextAlign, key: &str| {
            let h = (area.height - y).min(face.status_line());
            if h > 0.
            {
                list.push_tagged(key, DrawCommand::Caption { rect: Rect::new(area.x, area.y + y, area.width, h), text: label.into(), size: face.status, weight: 400, color, align });
            }
        };
        let visible = self.collect_visible(id);
        if let Some(note) = &self.collect_note
        {
            row(note, 0., TextAlign::Start, crate::native_ui::render::geometry_dump::keys::COLLECT_EMPTY);
        }
        else if self.collect.is_empty()
        {
            row("暂无收集项", 0., TextAlign::Start, crate::native_ui::render::geometry_dump::keys::COLLECT_EMPTY);
        }
        else if visible == 0
        {
            // 旧界面：有条目但被筛选全部隐藏时给「无匹配收集项」，不伪装成空收集箱。
            row("无匹配收集项", 0., TextAlign::Start, crate::native_ui::render::geometry_dump::keys::COLLECT_EMPTY);
        }
        else
        {
            // 展开态：行几何与命中共用 collect_layout，超出列表区的行不画。
            let (area, drop_band, status) = self.collect_bands(area);
            list.note_box(crate::native_ui::render::geometry_dump::keys::COLLECT_LIST, area);
            if drop_band.height > 0.
            {
                list.note_box(crate::native_ui::render::geometry_dump::keys::COLLECT_DROP_BAND, drop_band);
            }
            // 分离排列的类型分隔线：旧界面 `li[data-group-start]::before` 的 1px 线，位于该组第一条上方 4 DIP。
            let separated = self.collect_view(id).separated;
            // 行顶焦点条槽位按收集箱实例隔离；选中行常亮整条，只有悬停的非选中行播一次展开动画。
            let slot = format!("collect-row:{id}");
            let hover_row = self.collect_hover(id);
            let selected_row = |index: usize| self.collect_name(index).is_some_and(|name| self.collect_selections.get(id).is_some_and(|s| s.contains(name)));
            let animating = hover_row.filter(|&index| !selected_row(index));
            if row_style.focus_top
            {
                match animating.map(|index| index.to_string())
                {
                    Some(key) => _ = crate::native_ui::render::focus_bar::row_bar_progress(&slot, Some(&key), row_style.animate, row_style.duration_ms),
                    None => _ = crate::native_ui::render::focus_bar::row_bar_progress(&slot, None, row_style.animate, row_style.duration_ms),
                }
            }
            let mut previous_kind: Option<usize> = None;
            list.push(DrawCommand::PushClip { rect: area });
            for (index, rect, visible_rect) in self.collect_rows_in(area, id)
            {
                let kind = self.collect_meta.get(index).map(|meta| collect_kind_index(meta.kind));
                if separated && previous_kind.is_some() && kind != previous_kind && rect.y - 4. > area.y
                {
                    list.push(DrawCommand::FillRoundRect { rect: Rect::new(area.x, rect.y - 4., area.width, 1.), radius: 0., color: color.with_alpha(0.38) });
                }
                previous_kind = kind.or(previous_kind);
                let item = &self.collect[index];
                // 收集项外框就是这一行的行框（列表区内的可见部分）。
                list.note_box(crate::native_ui::render::geometry_dump::keys::COLLECT_ITEM, visible_rect);
                let selected = selected_row(index);
                let hovered = hover_row == Some(index);
                let row_box = Rect::new(rect.x + 0.5, rect.y + 0.5, (rect.width - 1.).max(0.), (rect.height - 1.).max(0.));
                if row_style.wash
                {
                    // 中性选中/悬停：选中 10%（再悬停 14%）、悬停 6%，配 1px 发丝边；橙色只出现在行顶条。
                    if selected || hovered
                    {
                        let alpha = if selected { if hovered { 0.14 } else { 0.10 } } else { 0.06 };
                        list.push(DrawCommand::FillRoundRect { rect: row_box, radius: 2., color: row_style.ink.with_alpha(alpha) });
                        list.push(DrawCommand::StrokeRoundRect { rect: row_box, radius: 2., width: 1., color: row_style.border });
                    }
                }
                else if selected || hovered
                {
                    list.push(DrawCommand::FillRoundRect { rect: row_box, radius: 2., color: color.with_alpha(if selected { 0.22 } else { 0.10 }) });
                }
                if row_style.focus_top && (selected || hovered)
                {
                    let progress = if selected
                    {
                        (1., 1.)
                    }
                    else
                    {
                        let key = index.to_string();
                        crate::native_ui::render::focus_bar::row_bar_progress(&slot, Some(&key), row_style.animate, row_style.duration_ms)
                    };
                    if let Some(bar) = crate::native_ui::render::focus_bar::bar_command(rect, row_style.focus, progress)
                    {
                        list.push(bar);
                    }
                }
                draw_collect_row(list, item, rect, visible_rect, self.collect_image_width, color, face);
            }
            list.push(DrawCommand::PopClip);
            // 滚动条：只画 4 DIP 覆盖式滑块（页面是系统滚动条，原生先给可滚动提示，不占行宽）。
            if let Some(bar) = self.collect_vertical_bar(area, id)
            {
                let (hover, press) = self.hover_press(id);
                bar.draw(list, color, hover.as_deref() == Some("scrollbar"), press.as_deref() == Some("scrollbar"));
            }
            // 状态栏：与页面同一口径（读取失败 / N 项），次要色 70%；矮内容盒没有状态轨道就不画。
            if status.height > 0.
            {
                // 状态栏同旧界面：有筛选时给「显示 可见 / 总数 项」，否则给「N 项」。
                let status_text = if self.collect_note.is_some()
                {
                    "读取失败".to_string()
                }
                else if visible < self.collect.len()
                {
                    format!("显示 {visible} / {} 项", self.collect.len())
                }
                else
                {
                    format!("{} 项", self.collect.len())
                };
                list.push_tagged(crate::native_ui::render::geometry_dump::keys::COLLECT_STATUS, DrawCommand::Caption { rect: status, text: status_text, size: face.status, weight: 400, color: color.with_alpha(0.7), align: TextAlign::Start });
            }
        }
    }
}

/// 收集箱夹具：与旧 UI 夹具同形（3 条文字、1 条图片、1 条其他文件），
/// 其中一条摘要足够长以覆盖三行截断；图片用自造纯色像素，不读磁盘。
pub(super) fn geometry_collect_rows() -> Vec<CollectRow>
{
    let preview = crate::native_ui::render::draw::ImageRef::new(std::sync::Arc::new(crate::backend::platform::windows::shell_image::ShellImage { width: 96, height: 64, bgra: vec![0x80; 96 * 64 * 4], data_url: String::new() }));
    let text = |title: &str, summary: &str| CollectRow { title: title.to_string(), summary: summary.to_string(), source: Some(CollectSource::Markdown(String::new())), image: None };
    vec![text("会议纪要.md", "讨论了原生还原契约、四件套前置与矩阵覆盖范围\n结论是先把旧 UI 的硬指标固化\n再逐屏对齐"), CollectRow { title: "桌面截图.png".to_string(), summary: "图片条目".to_string(), source: Some(CollectSource::Image(std::path::PathBuf::from("桌面截图.png"))), image: Some(preview) }, text("资料映射.lnk", ""), text("长文本.md", "一行很长的摘要文本，用来验证收集箱条目的三行省略与行高节奏是否和旧 UI 一致；再补充一些字符让摘要必然溢出。"), text("不可用条目.md", "")]
}

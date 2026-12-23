//! 原生预览用的有界动图帧流。
//!
//! # 资源所有权与背压
//! 每个 [`AnimationStream`] 只创建一个后台解码线程。`GifDecoder` / `ApngDecoder` / `WebPDecoder`
//! 及其 `Frames` 迭代器留在该线程内；这些迭代器不要求 `Send`，也不进入 UI 线程或通道。
//! 线程逐帧解完整源画布，在工作线程内直接采样、预乘并转成目标尺寸的 BGRA [`PreviewFrame`]，
//! 然后丢弃整幅 RGBA 源帧，只把 [`AnimationFrame`] 放进容量为 1 的 `sync_channel`。通道满时
//! `send` 阻塞形成背压：UI 可能持有窗口当前帧与预取槽各一帧，通道一帧，worker 阻塞发送时另持
//! 已准备一帧，最多四个目标尺寸缓冲（每帧 BGRA ≤ 32 MiB，合计 ≤ 128 MiB），不会预解码整个动画。
//!
//! `start` 立即返回；文件读取、格式判断、预算校验、头信息解析和逐帧解码都在 worker 内执行。
//! 成功放入通道后调用 `resident::wake_pump()` 唤醒现有消息泵。正常结束（单帧、有限循环终点）会
//! 关闭发送端，之后 `try_next` 返回 `Disconnected`；解码错误或预算耗尽经通道发送一次 `Err` 后
//! 停止。Drop [`AnimationStream`] 会释放接收端：阻塞中的发送立即失败，正在解码的一帧完成后下一次
//! 发送也会失败并退出；不能中断解码库当前调用，但不会继续解码后续帧或循环。线程句柄只分离，不在
//! UI 线程 join。generation/归属校验不在本层，迟到的结果由调用方负责丢弃。
//!
//! # 预算
//! 报文校验采用“先文件元数据、再格式头信息、后逐帧累计”：
//! - 动图候选文件不超过 32 MiB；解码器不接受压缩字节流预算，只能先约束文件长度。
//! - 单个源画布单边不超过 8192、像素不超过 16 Mi；`image::Limits` 的 `max_alloc` 设为 384 MiB，
//!   作为解码器尽力执行的分配预算。GIF/APNG 尊重该预算；WebP 包装层不把它传给底层内存限制，
//!   因此 WebP 额外受文件长度、源尺寸、帧数和累计像素这些硬门禁约束。
//! - 单次预览生命周期最多解码 256 帧、累计源像素最多 128 Mi；即使 GIF 标为无限循环，也只在
//!   预算内重复，触顶时发一次 `Err` 停止。
//! - 目标尺寸单边不超过 4096、像素不超过 8 Mi（BGRA 单帧不超过 32 MiB）；输出只按预览框需要
//!   等比缩小，不放大源图，与静态预览的采样口径一致。
//!
//! # 循环与延迟
//! `LoopCount::Finite(n)` 在本模块统一采用保守解释：**最多完整播放 n 遍，首遍计入，绝不额外多播**。
//! 本地 `image 0.25.10` 源码中，GIF 把 `gif` 解码器的 `Repeat::Finite(n)` 原样映射为
//! `LoopCount::Finite(n)`，把 `Repeat::Infinite` 及 `Finite(0)` 映射为无限；APNG 直接映射
//! `acTL.num_plays`（本地 `png 0.18.1` 注释为“循环次数，0 为无限”）；WebP 把底层 `Forever` 映射为
//! 无限、`Times(n)` 映射为有限。各容器对 n 是否含首轮存在口径差异，所以这里若有歧义只减少播放
//! 次数而不增加。有限循环只按剩余遍数重开解码器；无限循环持续重开，直到接收端断开或预算耗尽。
//! 单帧 GIF 仍被 [`detect_animation`] 识别为 GIF 流，但 worker 发完这一帧即正常结束，不按循环元数据
//! 重放。
//!
//! 帧间隔取自 `image::Frame::delay()` 转换得到的 `Duration`。源元数据允许 0ms 或极小间隔，直接
//! 用作计时会形成零等待自旋，因此显示层统一设下限 [`MIN_FRAME_DELAY_MS`] = 20ms；这不是修改 GIF
//! 元数据，只约束 UI 下一次换帧的最早时刻。

use std::fs::{File, Metadata};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::thread::JoinHandle;
use std::time::Duration;

use image::codecs::gif::GifDecoder;
use image::codecs::png::{ApngDecoder, PngDecoder};
use image::codecs::webp::WebPDecoder;
use image::{AnimationDecoder, ImageDecoder, ImageFormat, metadata::LoopCount};

use super::preview::PreviewFrame;

/// 动图候选文件的最大长度；解码器按文件流读取，压缩字节上限只能在这里先检查。
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;
/// 单帧源画布的最大边长。
const MAX_SOURCE_SIDE: u32 = 8192;
/// 单帧源画布的最大像素数（16 Mi 像素，整幅 RGBA 为 64 MiB）。
const MAX_SOURCE_PIXELS: u64 = 16 * 1024 * 1024;
/// 交给 `image::Limits` 的单次解码分配预算；WebP 包装层并不执行其中的内存限制。
const MAX_DECODE_ALLOC_BYTES: u64 = 384 * 1024 * 1024;
/// 单次预览生命周期内允许解码的总帧数（含循环重开的各遍）。
const MAX_DECODED_FRAMES: u32 = 256;
/// 单次预览生命周期内累计的源像素预算（按每帧整幅逻辑画布计）。
const MAX_CUMULATIVE_SOURCE_PIXELS: u64 = 128 * 1024 * 1024;
/// 目标帧的最大边长。
const MAX_TARGET_SIDE: u32 = 4096;
/// 目标帧的最大像素数（8 Mi 像素，预乘 BGRA 单帧最大 32 MiB）。
const MAX_TARGET_PIXELS: u64 = 8 * 1024 * 1024;
/// 显示层最小帧间隔；只限制下一次换帧时间，不回写动图原始元数据。
const MIN_FRAME_DELAY_MS: u32 = 20;

/// `detect_animation` 可报告的动图格式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum AnimationFormat
{
    Gif,
    Apng,
    WebP,
}

/// 送往 UI 的一帧：目标尺寸、预乘 Alpha BGRA 像素及规范化后的显示间隔。
#[derive(Debug)]
pub(super) struct AnimationFrame
{
    pub frame: PreviewFrame,
    pub delay_ms: u32,
}

/// 一条有界动图流：持有后台唯一解码线程的句柄和容量为 1 的接收端。
///
/// 缓冲中的每个元素对应工作线程的一次 `send`：`Ok(frame)` 是一帧可显示图像，`Err(reason)` 是
/// 一次终止性错误。接收端按声明顺序析构，接收端先断开后发送线程自然退出；句柄析构只分离线程，
/// 从不阻塞 UI。`try_next(&self)` 原样暴露 `Receiver::try_recv` 的四种非阻塞状态。
pub(super) struct AnimationStream
{
    frames: Receiver<Result<AnimationFrame, String>>,
    _worker: JoinHandle<()>,
}

impl AnimationStream
{
    /// 校验目标尺寸后立即启动后台解码流；文件与预算错误在 worker 内通过通道发送一次 `Err`。
    ///
    /// `start` 只可能因目标尺寸非法或操作系统拒绝创建线程而同步返回 `Err`。
    pub(super) fn start(path: PathBuf, target: (u32, u32)) -> Result<Self, String>
    {
        validate_target(target)?;
        let (tx, rx) = sync_channel(1); // 容量 1：一帧待播；满时阻塞 worker，形成背压。
        let worker = std::thread::Builder::new()
            .name("desktop-preview-animation".into())
            .spawn(move || worker_main(path, target, tx))
            .map_err(|error| format!("启动动图解码线程失败：{error}"))?;
        Ok(Self { frames: rx, _worker: worker })
    }

    /// 非阻塞取帧，完整映射 `TryRecv`：
    /// - `Ok(Ok(frame))`：拿到一帧；
    /// - `Err(TryRecvError::Empty)`：暂未就绪，等待 worker 的 `wake_pump()` 或下一轮检查；
    /// - `Ok(Err(reason))`：收到一次终止性错误，随后通道会断开；
    /// - `Err(TryRecvError::Disconnected)`：正常结束（单帧/有限循环终点）或已发送错误并停止。
    pub(super) fn try_next(&self) -> Result<Result<AnimationFrame, String>, std::sync::mpsc::TryRecvError>
    {
        self.frames.try_recv()
    }
}

/// 检测文件是否为可流式播放的动图。
///
/// 仅 GIF、动画 PNG（APNG）和动画 WebP 返回 `Some`；GIF 始终返回 `Some(AnimationFormat::Gif)`
/// （含单帧），APNG/WebP 分别经 `PngDecoder::is_apng` 和 `WebPDecoder::has_animation` 判定。
/// 文件不存在/不可读、格式无法识别、动画头损坏或动图候选已超预算时返回可读 `Err`，由调用方决定
/// 回退静态首帧或报错。普通静态 PNG/WebP 及其他静态格式返回 `Ok(None)`。
pub(super) fn detect_animation(path: &Path) -> Result<Option<AnimationFormat>, String>
{
    Ok(open_animation(path)?.map(|opened| opened.format))
}

/// 一个已按预算打开、尚未消费的解码器及播放元数据。
struct OpenedAnimation
{
    format: AnimationFormat,
    dimensions: (u32, u32),
    loop_policy: LoopPolicy,
    decoder: OpenDecoder,
}

/// 三种动图解码器的静态分派；全部由 `image 0.25` 的现有特性提供。
enum OpenDecoder
{
    Gif(GifDecoder<BufReader<File>>),
    Apng(ApngDecoder<BufReader<File>>),
    WebP(WebPDecoder<BufReader<File>>),
}

impl OpenDecoder
{
    /// 消费解码器，产生逐帧惰性迭代器；`Frames<'static>` 留在 worker 内，不跨线程发送。
    fn into_frames(self) -> image::Frames<'static>
    {
        match self
        {
            Self::Gif(decoder) => decoder.into_frames(),
            Self::Apng(decoder) => decoder.into_frames(),
            Self::WebP(decoder) => decoder.into_frames(),
        }
    }
}

/// 保守循环策略：`Finite(n)` 是按总播放遍数（首遍计入）封顶，不再把它解释成“首遍之外再播 n 遍”。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoopPolicy
{
    Infinite,
    Finite(u32),
}

impl LoopPolicy
{
    /// 把 `image` 的循环计数转换成统一策略；`Finite` 的 `NonZeroU32` 保证至少一遍。
    fn from_count(count: LoopCount) -> Self
    {
        match count
        {
            LoopCount::Infinite => Self::Infinite,
            LoopCount::Finite(passes) => Self::Finite(passes.get()),
        }
    }

    /// 已经完成 `completed_passes` 个完整遍后，是否还能重开下一遍。
    fn has_next_pass(self, completed_passes: u32) -> bool
    {
        match self
        {
            Self::Infinite => true,
            Self::Finite(total) => completed_passes < total,
        }
    }
}

/// 打开候选文件并读取格式头；只有通过静态检查、预算检查且属于动图流时才返回 `Some`。
fn open_animation(path: &Path) -> Result<Option<OpenedAnimation>, String>
{
    let metadata = source_metadata(path)?; // 只查存在性、普通文件与空文件，静态大文件不在这里拒绝。
    let format = guessed_format(path)?; // 只读魔数识别；真正的解码器稍后重新打开文件。
    match format
    {
        ImageFormat::Gif =>
        {
            validate_file_bytes(metadata.len())?;
            let decoder = open_gif(path)?;
            let (width, height) = decoder.dimensions();
            let dimensions = checked_source_dimensions(width, height, "GIF")?;
            let loop_policy = LoopPolicy::from_count(decoder.loop_count()); // 读取循环扩展后固定策略。
            Ok(Some(OpenedAnimation { format: AnimationFormat::Gif, dimensions, loop_policy, decoder: OpenDecoder::Gif(decoder) }))
        }
        ImageFormat::Png =>
        {
            validate_file_bytes(metadata.len())?;
            let decoder = PngDecoder::with_limits(open_reader(path)?, decode_limits())
                .map_err(|error| format!("读取 PNG/APNG 头信息失败：{error}"))?;
            let (width, height) = decoder.dimensions();
            let dimensions = checked_source_dimensions(width, height, "PNG/APNG")?;
            let animated = decoder.is_apng().map_err(|error| format!("读取 APNG 动画头信息失败：{error}"))?;
            if !animated
            {
                return Ok(None); // 静态 PNG 仍走既有的流式首帧解码，不占用动画预算。
            }
            let apng = decoder.apng().map_err(|error| format!("打开 APNG 解码器失败：{error}"))?;
            let loop_policy = LoopPolicy::from_count(apng.loop_count()); // APNG 的 acTL num_plays 进入统一策略。
            Ok(Some(OpenedAnimation { format: AnimationFormat::Apng, dimensions, loop_policy, decoder: OpenDecoder::Apng(apng) }))
        }
        ImageFormat::WebP =>
        {
            validate_file_bytes(metadata.len())?;
            let mut decoder = WebPDecoder::new(open_reader(path)?)
                .map_err(|error| format!("读取 WebP 头信息失败：{error}"))?;
            let (width, height) = decoder.dimensions();
            let dimensions = checked_source_dimensions(width, height, "WebP")?;
            decoder.set_limits(decode_limits()).map_err(|error| format!("WebP 超出动图预算：{error}"))?;
            if !decoder.has_animation()
            {
                return Ok(None); // 静态 WebP 不是动图流。
            }
            let loop_policy = LoopPolicy::from_count(decoder.loop_count()); // ANIM 的 loop_count 经包装层映射。
            Ok(Some(OpenedAnimation { format: AnimationFormat::WebP, dimensions, loop_policy, decoder: OpenDecoder::WebP(decoder) }))
        }
        _ => Ok(None),
    }
}

/// 用 `image` 的格式猜测读取文件魔数，不持有后续解码用的文件句柄。
fn guessed_format(path: &Path) -> Result<ImageFormat, String>
{
    let reader = image::ImageReader::open(path)
        .map_err(|error| format!("打开动图失败：{error}"))?
        .with_guessed_format()
        .map_err(|error| format!("识别动图格式失败：{error}"))?;
    reader.format().ok_or_else(|| "无法识别的动图格式".to_string())
}

/// 为单个解码器重新打开带缓冲的文件；解码器必须独占读取位置。
fn open_reader(path: &Path) -> Result<BufReader<File>, String>
{
    File::open(path)
        .map(BufReader::new)
        .map_err(|error| format!("打开动图文件失败：{error}"))
}

/// 打开 GIF 解码器、设置资源限制并确认源像素不超预算。
fn open_gif(path: &Path) -> Result<GifDecoder<BufReader<File>>, String>
{
    let mut decoder = GifDecoder::new(open_reader(path)?)
        .map_err(|error| format!("读取 GIF 头信息失败：{error}"))?;
    decoder.set_limits(decode_limits()).map_err(|error| format!("GIF 超出动图预算：{error}"))?;
    let (width, height) = decoder.dimensions();
    checked_source_dimensions(width, height, "GIF")?;
    Ok(decoder)
}

/// `image::Limits` 只表达像素尺寸与尽力而为的分配上限；源像素硬门禁另行检查。
fn decode_limits() -> image::Limits
{
    let mut limits = image::Limits::default(); // 先保留默认值，再收紧动画需要的三项预算。
    limits.max_image_width = Some(MAX_SOURCE_SIDE);
    limits.max_image_height = Some(MAX_SOURCE_SIDE);
    limits.max_alloc = Some(MAX_DECODE_ALLOC_BYTES);
    limits
}

/// 读取路径元数据并拒绝不存在、非普通文件或空文件。
fn source_metadata(path: &Path) -> Result<Metadata, String>
{
    let metadata = std::fs::metadata(path).map_err(|error| format!("读取动图文件信息失败：{error}"))?;
    if !metadata.is_file()
    {
        return Err("动图路径不是普通文件".to_string());
    }
    if metadata.len() == 0
    {
        return Err("动图文件为空".to_string());
    }
    Ok(metadata)
}

/// 压缩文件长度门禁；它不能约束解码器的读取方式，但能挡住超大输入文件。
fn validate_file_bytes(len: u64) -> Result<(), String>
{
    if len > MAX_FILE_BYTES
    {
        return Err(format!("动图文件超过 32 MiB 预算：{len} 字节"));
    }
    Ok(())
}

/// 检查单帧源画布尺寸、边长与像素数，返回原尺寸供重开校验和采样使用。
fn checked_source_dimensions(width: u32, height: u32, format: &str) -> Result<(u32, u32), String>
{
    if width == 0 || height == 0
    {
        return Err(format!("{format} 源尺寸无效：{width}x{height}"));
    }
    if width > MAX_SOURCE_SIDE || height > MAX_SOURCE_SIDE
    {
        return Err(format!("{format} 源边长超出动图预算：{width}x{height}（单边上限 {MAX_SOURCE_SIDE}）"));
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_SOURCE_PIXELS
    {
        return Err(format!("{format} 源像素超出动图预算：{width}x{height}={pixels} 像素（上限 {MAX_SOURCE_PIXELS}）"));
    }
    Ok((width, height))
}

/// 校验 `AnimationStream::start` 的目标尺寸，避免调用方传入零尺寸或超预算缓冲。
fn validate_target(target: (u32, u32)) -> Result<(), String>
{
    let (width, height) = target;
    if width == 0 || height == 0
    {
        return Err(format!("动画目标尺寸为空：{width}x{height}"));
    }
    if width > MAX_TARGET_SIDE || height > MAX_TARGET_SIDE
    {
        return Err(format!("动画目标边长超出预算：{width}x{height}（单边上限 {MAX_TARGET_SIDE}）"));
    }
    let pixels = u64::from(width) * u64::from(height);
    if pixels > MAX_TARGET_PIXELS
    {
        return Err(format!("动画目标像素超出预算：{pixels}（上限 {MAX_TARGET_PIXELS}）"));
    }
    Ok(())
}

/// 单次预览解码工作的累计预算：每个已解出的源帧先占额，失败即终止整条流。
#[derive(Default)]
struct WorkBudget
{
    decoded_frames: u32,
    decoded_source_pixels: u64,
}

impl WorkBudget
{
    /// 为一幅已解出的完整源画布记账；帧数或累计源像素触顶时返回终止性错误。
    fn reserve_frame(&mut self, width: u32, height: u32) -> Result<(), String>
    {
        if self.decoded_frames >= MAX_DECODED_FRAMES
        {
            return Err(format!("动图超过单次预览的解码帧预算（最多 {MAX_DECODED_FRAMES} 帧）"));
        }
        let pixels = u64::from(width) * u64::from(height); // 通过源像素上限校验的整幅画布大小。
        let next_pixels = self.decoded_source_pixels.checked_add(pixels)
            .ok_or_else(|| "动图累计源像素计数溢出".to_string())?;
        if next_pixels > MAX_CUMULATIVE_SOURCE_PIXELS
        {
            return Err(format!("动图超过单次预览的累计源像素预算（最多 {MAX_CUMULATIVE_SOURCE_PIXELS} 像素）"));
        }
        self.decoded_frames += 1;
        self.decoded_source_pixels = next_pixels;
        Ok(())
    }
}

/// worker 的结束方式；只有 `Failed` 需要把错误结果放进通道一次。
enum WorkerExit
{
    Finished,
    Disconnected,
    Failed(String),
}

/// 后台线程入口：所有错误统一经容量 1 通道发送一次，之后线程结束。
fn worker_main(path: PathBuf, target: (u32, u32), tx: SyncSender<Result<AnimationFrame, String>>)
{
    match decode_stream(&path, target, &tx)
    {
        WorkerExit::Finished | WorkerExit::Disconnected => {}
        WorkerExit::Failed(error) =>
        {
            let _ = publish(&tx, Err(error)); // 发送失败说明 UI 已 Drop，无需再唤醒或重试。
        }
    }
}

/// 向 UI 放入一条结果；入队成功后唤醒现有消息泵，返回是否仍连接。
fn publish(tx: &SyncSender<Result<AnimationFrame, String>>, result: Result<AnimationFrame, String>) -> bool
{
    if tx.send(result).is_err()
    {
        return false;
    }
    crate::native_ui::render::resident::wake_pump(); // 结果已入队；UI 下次被唤醒即可 try_recv。
    true
}

/// 单条流的主循环：第一遍使用 `start` 已打开的解码器，之后每次循环都重新打开并复核格式与尺寸。
fn decode_stream(path: &Path, target: (u32, u32), tx: &SyncSender<Result<AnimationFrame, String>>) -> WorkerExit
{
    let first = match open_animation(path)
    {
        Ok(Some(opened)) => opened,
        Ok(None) => return WorkerExit::Failed("所选文件不是可播放的动图".to_string()),
        Err(error) => return WorkerExit::Failed(error),
    };
    let format = first.format; // 后续重开时必须仍为同一种格式。
    let source = first.dimensions; // 后续重开时必须仍为同一源尺寸。
    let policy = first.loop_policy; // 首遍读取的保守循环策略在整条流生命周期内保持不变。
    let mut pending_first = Some(first); // 首遍复用探测时已打开的 decoder，避免重复读头。
    let mut completed_passes: u32 = 0; // 已完成解码的完整遍数，有限循环据此停止。
    let mut work = WorkBudget::default(); // 单次预览解码帧数/累计源像素账本。
    loop
    {
        let opened = match pending_first.take()
        {
            Some(opened) => opened,
            None => match reopen_matching(path, format, source)
            {
                Ok(opened) => opened,
                Err(error) => return WorkerExit::Failed(error),
            },
        };
        let mut frames = opened.decoder.into_frames(); // 迭代器只在 worker 栈上存活。
        let mut pass_frames: u32 = 0; // 当前遍已解出的帧数，用于单帧识别与进度记账。
        while let Some(item) = frames.next()
        {
            let decoded = match item
            {
                Ok(frame) => frame,
                Err(error) => return WorkerExit::Failed(format!("动图帧解码失败：{error}")),
            };
            let buffer = decoded.buffer(); // 解码器已合成 disposal/透明的整幅 RGBA 画布。
            let (frame_width, frame_height) = (buffer.width(), buffer.height());
            if (frame_width, frame_height) != source
            {
                return WorkerExit::Failed(format!(
                    "动图帧尺寸与头信息不一致：头信息 {source:?}，实际 {frame_width}x{frame_height}"
                ));
            }
            if let Err(error) = work.reserve_frame(frame_width, frame_height)
            {
                return WorkerExit::Failed(error);
            }
            let prepared = match prepare_frame(decoded, source, target)
            {
                Ok(frame) => frame,
                Err(error) => return WorkerExit::Failed(error),
            };
            pass_frames = pass_frames.saturating_add(1); // 预算已保证总帧数有界，不会回绕。
            if !publish(tx, Ok(prepared))
            {
                return WorkerExit::Disconnected; // Drop 已断开接收端，立刻停止并释放解码器。
            }
        }
        completed_passes = completed_passes.saturating_add(1); // 本遍迭代器已正常耗尽。
        if pass_frames == 0
        {
            return WorkerExit::Failed(if completed_passes == 1
            {
                "动图不包含可播放帧".to_string()
            }
            else
            {
                "动图在循环重开时提前结束".to_string()
            });
        }
        if completed_passes == 1 && pass_frames == 1
        {
            return WorkerExit::Finished; // 单帧动图只交付一次，不按循环元数据反复重放。
        }
        if !policy.has_next_pass(completed_passes)
        {
            return WorkerExit::Finished; // 有限循环已用尽；无限循环继续，直到 Drop 或预算触顶。
        }
    }
}

/// 为下一遍重新打开文件，并检查格式、源尺寸未被替换；同时重新执行元数据和头信息预算。
fn reopen_matching(path: &Path, format: AnimationFormat, source: (u32, u32)) -> Result<OpenedAnimation, String>
{
    let opened = open_animation(path)?.ok_or_else(|| "动图循环重开时源文件不再可播放".to_string())?;
    if opened.format != format || opened.dimensions != source
    {
        return Err("动图播放期间源文件发生变化，停止循环".to_string());
    }
    Ok(opened)
}

/// 把解码器返回的整幅 RGBA 源帧直接采样为目标尺寸的预乘 BGRA；整幅源帧随后在 worker 释放。
fn prepare_frame(frame: image::Frame, source: (u32, u32), target: (u32, u32)) -> Result<AnimationFrame, String>
{
    let delay_ms = normalize_delay_ms(Duration::from(frame.delay())); // 显示层 Floor 留待 UI 按到期时刻换帧。
    let buffer = frame.buffer(); // RGBA8、行优先连续存储的已合成整幅画布。
    let (source_width, source_height) = (buffer.width(), buffer.height());
    if (source_width, source_height) != source
    {
        return Err(format!("动图源帧尺寸变化：预期 {source:?}，实际 {source_width}x{source_height}"));
    }
    let raw = buffer.as_raw(); // 每像素四个直通 RGBA 字节，无行尾填充。
    let source_bytes = u64::from(source_width) * u64::from(source_height) * 4; // 校验像素缓冲长度与尺寸一致。
    if u64::try_from(raw.len()).ok() != Some(source_bytes)
    {
        return Err("动图源帧像素长度与尺寸不一致".to_string());
    }
    let (width, height) = output_size(source_width, source_height, target); // 只缩小、不放大的目标尺寸。
    let output_bytes = u64::from(width) * u64::from(height) * 4; // 目标预乘 BGRA 缓冲字节数。
    if output_bytes > MAX_TARGET_PIXELS * 4
    {
        return Err("动图画布转换结果超出目标帧缓冲预算".to_string());
    }
    let output_len = usize::try_from(output_bytes).map_err(|_| "动图目标帧缓冲长度溢出".to_string())?;
    let mut bgra: Vec<u8> = Vec::new(); // 目标尺寸预乘 BGRA 输出；先预约精确容量避免中途扩容。
    bgra.try_reserve_exact(output_len).map_err(|error| format!("分配动图目标帧失败：{error}"))?;
    let row_stride = usize::try_from(source_width)
        .ok()
        .and_then(|value| value.checked_mul(4))
        .ok_or_else(|| "动图源行跨度过大".to_string())?; // 每行源 RGBA 字节数。
    for y in 0..height
    {
        let source_y = sample(y, source_height, height) as usize; // 目标像素中心对应的源行。
        let row_start = source_y * row_stride; // 该源行在 raw 中的起始字节。
        for x in 0..width
        {
            let source_x = sample(x, source_width, width) as usize; // 目标像素中心对应的源列。
            let index = row_start + source_x * 4; // 源像素在连续 RGBA 缓冲中的字节下标。
            let red = raw[index];
            let green = raw[index + 1];
            let blue = raw[index + 2];
            let alpha = raw[index + 3];
            bgra.extend_from_slice(&[
                premultiply(blue, alpha),
                premultiply(green, alpha),
                premultiply(red, alpha),
                alpha,
            ]);
        }
    }
    Ok(AnimationFrame { frame: PreviewFrame { width, height, bgra }, delay_ms })
}

/// 与静态预览一致的等比缩小口径：目标框内 contain，不放大源图，边长至少 1 像素。
fn output_size(source_width: u32, source_height: u32, target: (u32, u32)) -> (u32, u32)
{
    let scale = (f64::from(target.0) / f64::from(source_width))
        .min(f64::from(target.1) / f64::from(source_height))
        .min(1.0); // 只允许缩小到目标框内，小图保持原尺寸。
    (
        (f64::from(source_width) * scale).round().max(1.0) as u32,
        (f64::from(source_height) * scale).round().max(1.0) as u32,
    )
}

/// 取目标像素中心对应的源下标，沿用静态预览的采样公式。
fn sample(index: u32, source: u32, destination: u32) -> u32
{
    let numerator = (u64::from(index) * 2 + 1) * u64::from(source); // 目标像素覆盖的源中心位置。
    (numerator / (2 * u64::from(destination))) as u32
}

/// 直通 Alpha 分量转预乘 Alpha（Direct2D 位图要求预乘）。
fn premultiply(channel: u8, alpha: u8) -> u8
{
    (u16::from(channel) * u16::from(alpha) / 255) as u8
}

/// 将帧间隔规范成 u32 毫秒并应用显示层下限，避免 0ms 自旋；极大间隔饱和不到溢回 0。
fn normalize_delay_ms(delay: Duration) -> u32
{
    u32::try_from(delay.as_millis()).unwrap_or(u32::MAX).max(MIN_FRAME_DELAY_MS)
}

#[cfg(test)]
mod tests
{
    use super::*;
    use base64::Engine as _;
    use image::codecs::gif::{GifEncoder, Repeat};
    use image::{Delay, Rgba, RgbaImage};
    use std::num::NonZeroU32;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc::RecvTimeoutError;
    use std::time::Duration;

    static NEXT_TEMP_FILE: AtomicU64 = AtomicU64::new(0);

    /// 测试临时文件：按进程 + 原子序号命名，析构时清理。
    struct TestFile
    {
        path: PathBuf,
    }

    impl TestFile
    {
        fn new(name: &str, extension: &str) -> Self
        {
            let serial = NEXT_TEMP_FILE.fetch_add(1, Ordering::Relaxed); // 同进程并发测试的文件名序号。
            let path = std::env::temp_dir().join(format!(
                "desktop-tools-animation-{}-{}-{}.{}",
                std::process::id(),
                serial,
                name,
                extension
            ));
            let _ = std::fs::remove_file(&path); // 清掉异常退出可能遗留的同序号文件。
            Self { path }
        }

        fn path(&self) -> &Path
        {
            &self.path
        }
    }

    impl Drop for TestFile
    {
        fn drop(&mut self)
        {
            let _ = std::fs::remove_file(&self.path); // 测试结束即清理，不污染用户目录。
        }
    }

    /// 用 image 自带的 GIF 编码器合成多帧夹具；delay 单位为毫秒（编码器按 10ms 粒度写入）。
    fn write_gif(name: &str, width: u32, height: u32, frames: &[(u8, u8, u8, u8, u32)], repeat: Repeat) -> TestFile
    {
        let file = TestFile::new(name, "gif"); // 临时 GIF 路径，Drop 清理。
        let mut encoder = GifEncoder::new(File::create(file.path()).unwrap()); // 写入该临时文件的编码器。
        encoder.set_repeat(repeat).unwrap(); // 必须在首帧前登记，让首帧初始化底层 gif::Encoder 时生效。
        encoder
            .encode_frames(frames.iter().map(|&(red, green, blue, alpha, delay_ms)| {
                let pixels = RgbaImage::from_pixel(width, height, Rgba([red, green, blue, alpha])); // 纯色整幅源帧。
                image::Frame::from_parts(pixels, 0, 0, Delay::from_numer_denom_ms(delay_ms, 1))
            }))
            .unwrap();
        drop(encoder); // 先写完 GIF 尾块并关闭文件，再让 worker 打开。
        file
    }

    /// 测试内阻塞等候 worker 结果，避免用固定 sleep 猜解码耗时。
    fn next_blocking(stream: &AnimationStream) -> Result<AnimationFrame, String>
    {
        match stream.frames.recv_timeout(Duration::from_secs(5))
        {
            Ok(result) => result,
            Err(error) => panic!("等待动图帧超时或断开：{error:?}"),
        }
    }

    #[test]
    fn detects_gif_and_rejects_static_or_missing_files()
    {
        let gif = write_gif("detect-single", 1, 1, &[(255, 0, 0, 255, 20)], Repeat::Finite(1)); // 单帧也按 GIF 流识别。
        assert_eq!(detect_animation(gif.path()).unwrap(), Some(AnimationFormat::Gif));

        let png = TestFile::new("detect-static-png", "png"); // 普通静态 PNG 不得误报为 APNG。
        RgbaImage::from_pixel(2, 2, Rgba([10, 20, 30, 255])).save(png.path()).unwrap();
        assert_eq!(detect_animation(png.path()).unwrap(), None);

        let webp = TestFile::new("detect-static-webp", "webp"); // 静态 WebP 有 has_animation() == false。
        image::RgbImage::from_pixel(2, 2, image::Rgb([10, 20, 30])).save(webp.path()).unwrap();
        assert_eq!(detect_animation(webp.path()).unwrap(), None);

        let missing = TestFile::new("missing", "gif"); // 未创建文件，只能走到读取元数据失败。
        assert!(detect_animation(missing.path()).is_err());

        let corrupt = TestFile::new("corrupt", "gif"); // 截断的 GIF 头必须报可读错误而非 Some。
        std::fs::write(corrupt.path(), b"GIF89a").unwrap();
        let error = detect_animation(corrupt.path()).expect_err("截断 GIF 应失败");
        assert!(error.contains("GIF"), "{error}");
    }

    #[test]
    fn streams_multi_frame_gif_with_delay_floor_and_conservative_finite_loops()
    {
        let source = write_gif(
            "finite-loop",
            2,
            2,
            &[(255, 0, 0, 255, 0), (0, 0, 255, 255, 70)],
            Repeat::Finite(2),
        ); // Repeat::Finite(2) 按总播放 2 遍，而非常见“首遍额外再播 2 次”的口径。
        let stream = AnimationStream::start(source.path().to_path_buf(), (8, 8)).unwrap(); // 目标大于源，不放大。

        let first = next_blocking(&stream).unwrap(); // 第一遍第 1 帧：红色、原始 0ms 被规范到 20ms。
        assert_eq!((first.frame.width, first.frame.height), (2, 2));
        assert_eq!(first.frame.bgra.len(), 2 * 2 * 4);
        assert_eq!(first.delay_ms, MIN_FRAME_DELAY_MS);
        assert!(first.frame.bgra[2] > first.frame.bgra[0], "第一帧应偏红");
        assert!(first.frame.bgra.chunks_exact(4).all(|pixel| pixel[3] == 255));

        let second = next_blocking(&stream).unwrap(); // 第一遍第 2 帧：蓝色、70ms 保持。
        assert_eq!(second.delay_ms, 70);
        assert!(second.frame.bgra[0] > second.frame.bgra[2], "第二帧应偏蓝");

        let third = next_blocking(&stream).unwrap(); // 第二遍重开后的第 1 帧，颜色回到红色。
        assert_eq!(third.delay_ms, MIN_FRAME_DELAY_MS);
        assert!(third.frame.bgra[2] > third.frame.bgra[0], "第二遍首帧应重新为红");

        let fourth = next_blocking(&stream).unwrap(); // 第二遍第 2 帧后有限循环用尽。
        assert_eq!(fourth.delay_ms, 70);
        assert!(fourth.frame.bgra[0] > fourth.frame.bgra[2], "第二遍末帧应为蓝");
        assert!(matches!(stream.frames.recv_timeout(Duration::from_secs(5)), Err(RecvTimeoutError::Disconnected)));
    }

    #[test]
    fn infinite_loop_reopens_multi_frame_gif()
    {
        let source = write_gif(
            "infinite-loop",
            1,
            1,
            &[(255, 0, 0, 255, 20), (0, 0, 255, 255, 20)],
            Repeat::Infinite,
        ); // Netscape 循环值为 0，解码后应为 LoopCount::Infinite。
        let stream = AnimationStream::start(source.path().to_path_buf(), (16, 16)).unwrap(); // 小图目标不放大。
        for index in 0..4
        {
            let rendered = next_blocking(&stream).unwrap(); // 跨至少一次重开后的连续帧。
            assert_eq!(rendered.delay_ms, 20);
            if index % 2 == 0
            {
                assert!(rendered.frame.bgra[2] > rendered.frame.bgra[0], "偶数帧应回到红色");
            }
            else
            {
                assert!(rendered.frame.bgra[0] > rendered.frame.bgra[2], "奇数帧应为蓝色");
            }
        }
        drop(stream); // 断开接收端；worker 阻塞的 send 返回失败后自然退出，测试不 join。
    }

    /// Pillow 生成的极小 APNG 与动态 WebP（各 2 帧、4×4、延迟 80/120ms、有限 1 遍）走真实解码线程，
    /// 核对格式探测、缩小到目标、预乘 BGRA、延迟和有限结束；不依赖测试机安装图片编码器。
    #[test]
    fn streams_synthetic_apng_and_animated_webp_to_target()
    {
        let apng = "iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAYAAACp8Z5+AAAACGFjVEwAAAACAAAAAYSKo+YAAAAaZmNUTAAAAAAAAAAEAAAABAAAAAAAAAAAAAIAGQAADrJkGAAAABVJREFUeJxj/M/A8J8BCTAhc4gTAACD0QIGBLwkRwAAABpmY1RMAAAAAQAAAAQAAAAEAAAAAAAAAAAAAwAZAACooad8AAAAGWZkQVQAAAACeJxjZGj438CABJiQOcQJAACDEwIHJp1LmwAAAABJRU5ErkJggg==";
        let webp = "UklGRtwAAABXRUJQVlA4WAoAAAASAAAAAwAAAwAAQU5JTQYAAAAAAAAAAQBBTk1GSgAAAAAAAAAAAAMAAAMAAFAAAAJWUDggMgAAADABAJ0BKgQABAABQCYloAADcAD+8ut///mwP/bz/wR6Af//0uD//pcH//S4P/SkAAAAQU5NRl4AAAAAAAAAAAADAAADAAB4AAACQUxQSAoAAAABB1DAiAhERP8DVlA4IDQAAAAwAQCdASoEAAQAAUAmJaAAA3AA/uxw3//72C//3Gf//cZ/9bv//27P//cgH/9yAftLAAAA";
        for (name, extension, encoded, format) in [("synthetic-apng", "png", apng, AnimationFormat::Apng), ("synthetic-webp", "webp", webp, AnimationFormat::WebP)]
        {
            let source = TestFile::new(name, extension);
            let bytes = base64::engine::general_purpose::STANDARD.decode(encoded).expect("夹具 base64 可解码");
            std::fs::write(source.path(), bytes).expect("写合成动图");
            assert_eq!(detect_animation(source.path()).unwrap(), Some(format), "{format:?} 应按头信息识别为动图");
            let stream = AnimationStream::start(source.path().to_path_buf(), (2, 2)).expect("目标合法");
            let first = next_blocking(&stream).expect("第一帧可解码");
            assert_eq!((first.frame.width, first.frame.height), (2, 2), "{format:?} 等比缩小到目标框");
            assert_eq!(first.frame.bgra.len(), 2 * 2 * 4);
            assert_eq!(first.delay_ms, 80, "{format:?} 首帧延迟由容器提供");
            assert!(first.frame.bgra[2] > first.frame.bgra[0], "{format:?} 首帧为红");
            let second = next_blocking(&stream).expect("第二帧可解码");
            assert_eq!(second.delay_ms, 120, "{format:?} 第二帧延迟由容器提供");
            assert!(second.frame.bgra[0] > second.frame.bgra[2], "{format:?} 第二帧为蓝");
            assert!(matches!(stream.frames.recv_timeout(Duration::from_secs(5)), Err(RecvTimeoutError::Disconnected)), "{format:?} 有限一遍后正常结束");
        }
    }

    #[test]
    fn single_frame_gif_stream_ends_and_downscales_to_target()
    {
        let source = write_gif("single-downscale", 4, 2, &[(0, 255, 0, 255, 40)], Repeat::Infinite); // 即使标无限也只发一帧。
        let stream = AnimationStream::start(source.path().to_path_buf(), (2, 2)).unwrap(); // 4x2 缩进 2x2 框应为 2x1。
        let rendered = next_blocking(&stream).unwrap();
        assert_eq!((rendered.frame.width, rendered.frame.height), (2, 1));
        assert_eq!(rendered.frame.bgra.len(), 2 * 1 * 4);
        assert_eq!(rendered.delay_ms, 40);
        assert!(rendered.frame.bgra[1] > rendered.frame.bgra[0], "绿色帧的 G 通道应占优");
        assert!(rendered.frame.bgra.chunks_exact(4).all(|pixel| pixel[3] == 255));
        assert!(matches!(stream.frames.recv_timeout(Duration::from_secs(5)), Err(RecvTimeoutError::Disconnected)));
    }

    #[test]
    fn converts_rgba_to_target_sized_premultiplied_bgra()
    {
        let pixels = RgbaImage::from_fn(2, 1, |x, _| {
            if x == 0
            {
                Rgba([200, 100, 50, 128]) // 半透明像素用于核对预乘误差与 B/G/R 重排。
            }
            else
            {
                Rgba([10, 20, 30, 255]) // 不透明像素保持颜色并输出 Alpha=255。
            }
        });
        let frame = image::Frame::from_parts(pixels, 0, 0, Delay::from_numer_denom_ms(35, 1)); // 合成 35ms 的源帧。
        let prepared = prepare_frame(frame, (2, 1), (8, 8)).unwrap(); // 源小于目标，不放大。
        assert_eq!((prepared.frame.width, prepared.frame.height), (2, 1));
        assert_eq!(prepared.delay_ms, 35);
        assert_eq!(&prepared.frame.bgra[0..4], &[25, 50, 100, 128]);
        assert_eq!(&prepared.frame.bgra[4..8], &[30, 20, 10, 255]);
        assert_eq!(output_size(400, 200, (100, 100)), (100, 50));
        assert_eq!(output_size(2, 2, (8, 8)), (2, 2));
    }

    #[test]
    fn budgets_reject_invalid_targets_and_bound_work()
    {
        assert!(validate_target((0, 16)).unwrap_err().contains("为空"));
        assert!(validate_target((MAX_TARGET_SIDE + 1, 1)).unwrap_err().contains("边长"));
        assert!(validate_target((MAX_TARGET_SIDE, MAX_TARGET_SIDE)).unwrap_err().contains("像素"));
        assert!(validate_target((MAX_TARGET_SIDE, MAX_TARGET_SIDE / 2)).is_ok()); // 恰好 8 Mi 像素的目标可接受。
        assert!(checked_source_dimensions(0, 1, "测试").is_err());
        assert!(checked_source_dimensions(MAX_SOURCE_SIDE + 1, 1, "测试").unwrap_err().contains("边长"));
        assert!(checked_source_dimensions(4097, 4096, "测试").unwrap_err().contains("像素"));
        assert!(checked_source_dimensions(MAX_SOURCE_SIDE, MAX_SOURCE_SIDE / 4, "测试").is_ok()); // 8192x2048 恰为 16 Mi 像素。
        assert!(validate_file_bytes(MAX_FILE_BYTES).is_ok());
        assert!(validate_file_bytes(MAX_FILE_BYTES + 1).unwrap_err().contains("32 MiB"));

        let mut work = WorkBudget::default(); // 正常记账一帧后两项计数都推进。
        work.reserve_frame(16, 16).unwrap();
        assert_eq!(work.decoded_frames, 1);
        assert_eq!(work.decoded_source_pixels, 256);
        let mut frame_limit = WorkBudget { decoded_frames: MAX_DECODED_FRAMES, decoded_source_pixels: 0 }; // 已到帧数上限。
        assert!(frame_limit.reserve_frame(1, 1).unwrap_err().contains("帧预算"));
        let mut pixel_limit = WorkBudget { decoded_frames: 0, decoded_source_pixels: MAX_CUMULATIVE_SOURCE_PIXELS }; // 已到累计像素上限。
        assert!(pixel_limit.reserve_frame(1, 1).unwrap_err().contains("像素预算"));

        assert_eq!(normalize_delay_ms(Duration::ZERO), MIN_FRAME_DELAY_MS);
        assert_eq!(normalize_delay_ms(Duration::from_millis(10)), MIN_FRAME_DELAY_MS);
        assert_eq!(normalize_delay_ms(Duration::from_millis(70)), 70);
        assert_eq!(normalize_delay_ms(Duration::from_millis(u64::from(u32::MAX) + 100)), u32::MAX);
    }

    #[test]
    fn loop_policy_is_conservative_and_infinite_repeats()
    {
        let finite = LoopPolicy::from_count(LoopCount::Finite(NonZeroU32::new(3).unwrap())); // 本地 API 给的是非零总遍数。
        assert_eq!(finite, LoopPolicy::Finite(3));
        assert!(finite.has_next_pass(1));
        assert!(finite.has_next_pass(2));
        assert!(!finite.has_next_pass(3), "Finite(3) 只播三遍，首遍计入");
        assert!(!finite.has_next_pass(4));
        let infinite = LoopPolicy::from_count(LoopCount::Infinite); // 无限策略在任意已播遍数后仍可重开。
        assert_eq!(infinite, LoopPolicy::Infinite);
        assert!(infinite.has_next_pass(u32::MAX));
    }

    #[test]
    fn start_rejects_invalid_target_and_reports_missing_file_once()
    {
        let invalid = AnimationStream::start(PathBuf::from("unused.gif"), (0, 16)); // 零目标尺寸应同步拒绝，不创建线程。
        assert!(invalid.is_err());

        let missing = TestFile::new("stream-missing", "gif"); // 未创建文件：start 成功，错误经通道发送。
        let stream = AnimationStream::start(missing.path().to_path_buf(), (16, 16)).unwrap();
        let first = stream.frames.recv_timeout(Duration::from_secs(5)).expect("worker 必须先发送一条错误");
        assert!(first.is_err(), "缺失文件应通过 Err 返回可读原因");
        assert!(matches!(stream.frames.recv_timeout(Duration::from_secs(5)), Err(RecvTimeoutError::Disconnected)));
    }
}

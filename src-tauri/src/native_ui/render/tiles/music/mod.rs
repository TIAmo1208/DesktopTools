//! 桌面音乐控件。输入为宿主已分配的内容盒和媒体快照；这里不读取播放器、不启动计时器。
//! 布局规则逐项对应旧 MusicControl.css、musicLayout.ts、musicLyricsLayout.ts。

use super::draw::{Color, DrawCommand, DrawList, ImageRef, Rect, TextAlign};
use super::geometry_dump::keys;
mod motion;
mod paint;
pub use motion::MusicMotion;
pub use paint::{collapse_icon, collect_new_icon, detail_icon, draw_music, fence_layout_icon, fence_sort_icon};
#[cfg(test)]
mod tests;
mod layout;
pub use layout::{MusicLayout, MusicLayoutKind, LyricsPlacement, music_kind, music_layout, music_minimum_content_height};
use layout::music_boxes;

pub const SPECTRUM_BANDS: usize = 32;

/// 这是会话事实而非标题非空判断。已解码封面按引用共享，歌词索引由宿主的时间轴投影给出。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MusicView
{
    pub has_session: bool,
    pub title: String,
    pub artist: String,
    pub source: String,
    pub playback: String,
    pub enabled: [bool; 3],
    pub artwork: Option<ImageRef>,
    pub lyrics: Vec<(String, Option<String>)>,
    pub current_lyric: Option<usize>,
    pub bins: Vec<u8>,
    pub muted: bool,
    pub bands: Option<usize>,
    /// 已有时间轴诊断字段。桌面格子与浮岛不同，不展示进度条。
    pub progress: Option<f64>,
}
impl MusicView
{
    pub fn button_enabled(&self, index: usize) -> bool { self.has_session && self.enabled.get(index).copied().unwrap_or(false) }
}

/// 诊断连续提交时比较全部输入，而非仅比较歌曲名称或窗口大小。相等时不生成指令。
#[derive(Default)]
struct MusicPresenter
{
    last: Option<(MusicView, MusicLayout, Color, Color)>,
}
impl MusicPresenter
{
    fn submit(&mut self, view: &MusicView, layout: &MusicLayout, text: Color, border: Color) -> Option<DrawList>
    {
        if self.last.as_ref().is_some_and(|(v, l, t, b)| v == view && l == layout && *t == text && *b == border)
        {
            return None;
        }
        self.last = Some((view.clone(), layout.clone(), text, border));
        Some(draw_music(view, layout, text, border))
    }
}

/// 保留已有自包含诊断入口与报告格式；命令与常驻路径共用同一布局及画笔。
#[derive(Clone, Debug, serde::Serialize)]
pub struct MusicReport
{
    pub pid: u32,
    pub with_track: Vec<String>,
    pub without_track: Vec<String>,
    pub draws_with_track: usize,
    pub skipped_with_track: usize,
    pub exit_code: i32,
}
pub fn run_music() -> windows::core::Result<MusicReport>
{
    let playing = MusicView { has_session: true, title: "晴天".into(), artist: "周杰伦".into(), playback: "playing".into(), enabled: [true; 3], bins: vec![128; 32], ..Default::default() };
    let mut report = MusicReport { pid: std::process::id(), with_track: Vec::new(), without_track: Vec::new(), draws_with_track: 0, skipped_with_track: 0, exit_code: 0 };
    for view in [&playing, &MusicView::default()]
    {
        let mut presenter = MusicPresenter::default();
        for width in [396.0, 216.0, 216.0]
        {
            let layout = music_layout(Rect::new(12.0, 40.0, width, 148.0), view, 13.0, true, true, None);
            let Some(list) = presenter.submit(view, &layout, Color(0xe8eff0ff), Color(0xffffff40))
            else
            {
                if view.has_session
                {
                    report.skipped_with_track += 1;
                }
                continue;
            };
            let line = format!("{:?}: artwork={:?} metadata={:?} spectrum={:?} buttons={:?} commands={}", layout.kind, layout.artwork, layout.metadata, layout.spectrum, layout.buttons, list.commands().len());
            if view.has_session
            {
                report.with_track.push(line);
                report.draws_with_track += 1;
            }
            else
            {
                report.without_track.push(line);
            }
        }
    }
    Ok(report)
}

/// 从权威媒体快照取出曲目事实；桌面格子与浮岛共用这一份解析，字段名与默认值只在这里。
pub fn view_from_snapshot(media: &serde_json::Value) -> (String, MusicView)
{
    let field = |key: &str| media[key].as_str().unwrap_or_default().to_string();
    let session = field("sessionId");
    let view = MusicView
    {
        has_session: !session.is_empty(),
        title: field("title"),
        artist: field("artist"),
        source: field("source"),
        playback: field("playback"),
        enabled: ["canPrevious", "canPlayPause", "canNext"].map(|key| media[key].as_bool().unwrap_or(false)),
        ..Default::default()
    };
    (session, view)
}

/// 时间轴是否属于当前曲目：会话身份、标题与艺人三者一致才算同一首，否则不把上一首的歌词贴到新会话。
pub fn timeline_matches_track(media: &serde_json::Value, timeline: &serde_json::Value) -> bool
{
    ["sessionId", "title", "artist"].iter().all(|key| timeline[*key] == media[*key])
}

/// 封面数据 URL 解码为绘制用图像；两处呈现共用同一条大小上限与解码规则。
pub fn decode_artwork(url: &str) -> Option<ImageRef>
{
    let (_, data) = url.strip_prefix("data:image/")?.split_once(";base64,")?;
    if data.len() > (2 * 1024 * 1024usize).div_ceil(3) * 4
    {
        return None;
    }
    use base64::Engine;
    let bytes = base64::engine::general_purpose::STANDARD.decode(data).ok()?;
    let frame = super::preview::decode_reader(image::ImageReader::new(std::io::Cursor::new(bytes))).ok()?;
    Some(ImageRef::new(std::sync::Arc::new(crate::backend::platform::windows::shell_image::ShellImage { width: frame.width as i32, height: frame.height as i32, bgra: frame.bgra, data_url: String::new() })))
}

/// 圆形封面：把像素按圆形蒙版裁一遍（预乘 Alpha 同步乘算），供 28 DIP 锚点圆直接铺满。
pub fn decode_artwork_circle(url: &str) -> Option<ImageRef>
{
    decode_artwork(url).map(|image| ImageRef::new(std::sync::Arc::new(circle_mask(&image))))
}

/// 锚点圆的像素边长：28 DIP 在 200% 缩放下是 56 px，留一点余量。
const ANCHOR_PIXELS: usize = 64;

/// 圆形蒙版本身：先把封面框成正方形并降采样到锚点像素尺寸，再在这个尺寸上做羽化。
///
/// 蒙版若做在原图尺寸（封面常是 300 px 以上），缩到 28 DIP 后 1 px 过渡只剩零点几像素，
/// 看上去就是硬边；所以过渡必须发生在最终像素尺寸上。
pub(in crate::native_ui::render) fn circle_mask(image: &ImageRef) -> crate::backend::platform::windows::shell_image::ShellImage
{
    circle_mask_at(image, ANCHOR_PIXELS)
}

/// 指定像素边长的圆形蒙版：图标这类硬边图形按自己绘制端的像素尺寸做，交给绘制端缩放会发虚。
pub(in crate::native_ui::render) fn circle_mask_at(image: &ImageRef, max_side: usize) -> crate::backend::platform::windows::shell_image::ShellImage
{
    let source = image.arc();
    let side = (source.width.max(0) as usize).min(source.height.max(0) as usize).min(max_side).max(1);
    let mut bgra = downsample(&source, side);
    let (centre, radius) = (side as f32 / 2.0, side as f32 / 2.0);
    for y in 0..side
    {
        for x in 0..side
        {
            let distance = ((x as f32 + 0.5 - centre).powi(2) + (y as f32 + 0.5 - centre).powi(2)).sqrt();
            let coverage = ((radius - distance) / 1.5 + 0.5).clamp(0.0, 1.0); // 1.5 px 过渡带。
            if coverage >= 1.0
            {
                continue;
            }
            let base = (y * side + x) * 4;
            for channel in 0..4
            {
                let value = f32::from(bgra[base + channel]) * coverage;
                bgra[base + channel] = value.round() as u8;
            }
        }
    }
    crate::backend::platform::windows::shell_image::ShellImage { width: side as i32, height: side as i32, bgra, data_url: String::new() }
}

/// 居中方裁 + 盒式平均降采样：目标像素取源图对应区域的均值，避免最近邻采样的锯齿。
fn downsample(source: &crate::backend::platform::windows::shell_image::ShellImage, side: usize) -> Vec<u8>
{
    let (sw, sh) = (source.width.max(1) as usize, source.height.max(1) as usize);
    let edge = sw.min(sh);
    let (x0, y0) = ((sw - edge) / 2, (sh - edge) / 2);
    resample_rect(source, (x0, y0, x0 + edge, y0 + edge), side, side)
}

/// 把源图的一块矩形按盒式平均缩放到目标尺寸；目标比源矩形大时退化为最近邻，不引入新细节。
///
/// 图标字标要先按内容裁小再放大到圆内接正方形，所以缩放不能只认「居中方裁」这一种取景。
pub(in crate::native_ui::render) fn resample_rect(source: &crate::backend::platform::windows::shell_image::ShellImage, rect: (usize, usize, usize, usize), out_width: usize, out_height: usize) -> Vec<u8>
{
    let (sw, sh) = (source.width.max(1) as usize, source.height.max(1) as usize);
    let (x0, y0) = (rect.0.min(sw - 1), rect.1.min(sh - 1));
    let (x1, y1) = (rect.2.min(sw).max(x0 + 1), rect.3.min(sh).max(y0 + 1));
    let (edge_x, edge_y) = (x1 - x0, y1 - y0);
    let mut out = vec![0u8; out_width * out_height * 4];
    for y in 0..out_height
    {
        for x in 0..out_width
        {
            let sx0 = x0 + x * edge_x / out_width;
            let sx1 = (x0 + (x + 1) * edge_x / out_width).max(sx0 + 1);
            let sy0 = y0 + y * edge_y / out_height;
            let sy1 = (y0 + (y + 1) * edge_y / out_height).max(sy0 + 1);
            let mut sum = [0u32; 4];
            let mut count = 0u32;
            for sy in sy0..sy1
            {
                for sx in sx0..sx1
                {
                    let base = (sy * sw + sx) * 4;
                    for channel in 0..4
                    {
                        sum[channel] += u32::from(source.bgra[base + channel]);
                    }
                    count += 1;
                }
            }
            let base = (y * out_width + x) * 4;
            for channel in 0..4
            {
                out[base + channel] = ((sum[channel] + count / 2) / count) as u8;
            }
        }
    }
    out
}

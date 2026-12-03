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

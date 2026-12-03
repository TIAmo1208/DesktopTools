//! 音乐与天气共用的标题命令悬停态；时间和重绘都由常驻循环负责。
use crate::native_ui::render::motion::{Curve, Motion};
use std::collections::HashMap;

const FADE_MS: f64 = 200.;

struct Track
{
    screen: usize,
    hot: bool,
    opacity: f32,
    start_ms: u64,
    motion: Option<Motion<f32>>,
}

/// 只保存指针所在标题和仍在退出的标题；退出末帧采样后释放。
#[derive(Default)]
pub(in crate::native_ui::render) struct HeaderCommands(HashMap<String, Track>);

impl HeaderCommands
{
    pub(in crate::native_ui::render) fn opacity(&self, id: &str) -> f32 { self.0.get(id).map_or(0., |t| t.opacity) }

    /// 悬浮标题轨道保持到命令组淡出结束，固定标题轨道不依赖此状态。
    pub(in crate::native_ui::render) fn presented(&self, id: &str) -> bool { self.0.contains_key(id) }

    /// move 属于全局唯一指针；迟到的 leave 只能清除发出它的屏。
    pub(in crate::native_ui::render) fn pointer(&mut self, screen: usize, id: Option<&str>, leave: bool, now_ms: u64)
    {
        for (key, track) in &mut self.0
        {
            if leave && track.screen != screen
            {
                continue;
            }
            let hot = id == Some(key.as_str());
            if hot
            {
                track.screen = screen;
            }
            if hot == track.hot
            {
                continue;
            }
            track.hot = hot;
            let to = if hot { 1. } else { 0. };
            track.motion = Some(match &track.motion
            {
                Some(motion) => motion.retarget((now_ms - track.start_ms) as f64, to, FADE_MS, Curve::EaseOut),
                None => Motion::tween(track.opacity, to, FADE_MS, Curve::EaseOut),
            });
            track.start_ms = now_ms;
        }
        if let Some(id) = id
            && !self.0.contains_key(id)
        {
            self.0.insert(id.to_owned(), Track { screen, hot: true, opacity: 0., start_ms: now_ms, motion: Some(Motion::tween(0., 1., FADE_MS, Curve::EaseOut)) });
        }
    }

    /// 诊断夹具：把某个标题直接推进到悬停稳定态，复用同一条指针轨道与终态采样。
    /// 不创建计时器、不伪造指针坐标，只声明「这个标题的工具列可见」。
    pub(in crate::native_ui::render) fn pin_hover(&mut self, screen: usize, id: &str)
    {
        self.pointer(screen, Some(id), false, 0);
        self.sample(0, false, |_| {});
    }

    /// 只为变化帧与退出末帧标脏；终态不再请求重绘，关闭动画时直接落到目标。
    pub(in crate::native_ui::render) fn sample(&mut self, now_ms: u64, animate: bool, mut dirty: impl FnMut(usize)) -> bool
    {
        let mut active = false;
        self.0.retain(|_, t| {
            let Some(motion) = &t.motion
            else
            {
                return true;
            };
            let elapsed = (now_ms - t.start_ms) as f64;
            let done = !animate || motion.done_at(elapsed);
            let opacity = if done { if t.hot { 1. } else { 0. } } else { motion.value_at(elapsed) };
            if opacity != t.opacity || done && !t.hot
            {
                dirty(t.screen);
            }
            t.opacity = opacity;
            if done
            {
                t.motion = None;
            }
            active |= !done;
            !done || t.hot
        });
        active
    }
}

#[cfg(test)]
mod tests
{
    use super::*;

    #[test]
    fn fixture_hover_pins_the_settled_toolbar_and_stays_presented()
    {
        let mut state = HeaderCommands::default();
        state.pin_hover(0, "fence");
        assert_eq!(state.opacity("fence"), 1.);
        assert!(state.presented("fence"));
        // 稳定态不应再请求重绘。
        assert!(!state.sample(500, true, |_| panic!("悬停稳定态不应标脏")), "稳定态没有下次采样期限");
    }

    #[test]
    fn enter_reverse_between_frames_and_settle()
    {
        let mut state = HeaderCommands::default();
        state.pointer(0, Some("music"), false, 0);
        assert_eq!(state.opacity("music"), 0.);
        state.sample(50, true, |_| {});
        let before = state.opacity("music");
        state.pointer(0, None, true, 100);
        state.sample(100, true, |_| {});
        let turn = state.opacity("music");
        // CSS ease-out 在 50% 时间处约为 68.46%，不能取上次绘制的 50ms 值。
        assert!(before < turn && (turn - 0.6846).abs() < 0.001);
        state.sample(150, true, |_| {});
        assert!(state.opacity("music") < turn);
        let mut dirty = vec![];
        state.sample(300, true, |screen| dirty.push(screen));
        assert!(!state.presented("music"));
        assert_eq!(state.opacity("music"), 0.);
        state.sample(301, true, |screen| dirty.push(screen));
        assert_eq!(dirty, [0]);
    }

    #[test]
    fn late_leave_does_not_hide_new_screen_and_rest_does_not_repaint()
    {
        let mut state = HeaderCommands::default();
        state.pointer(0, Some("music"), false, 0);
        state.sample(200, true, |_| {});
        assert_eq!(state.opacity("music"), 1.);
        state.pointer(1, Some("weather"), false, 400);
        state.pointer(0, None, true, 410);
        state.sample(600, true, |_| {});
        assert!(!state.presented("music"));
        assert_eq!(state.opacity("weather"), 1.);
        state.pointer(1, Some("weather"), false, 610);
        state.sample(620, true, |_| panic!("终态不应标脏"));
    }
}

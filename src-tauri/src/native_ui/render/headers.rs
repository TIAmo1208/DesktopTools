//! 标题工具列命令的悬停与退出态：外壳层持有，内容层只转发同一个句柄。
use crate::native_ui::render::motion::{Curve, Motion};
use std::sync::Mutex;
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
///
/// 由常驻循环与浮岛输入线程各自创建、单线程读写；绘制与命中只借用，不拥有。
#[derive(Default)]
pub(in crate::native_ui::render) struct HeaderCommands(Mutex<HashMap<String, Track>>);

impl HeaderCommands
{
    pub(in crate::native_ui::render) fn opacity(&self, id: &str) -> f32 { self.0.lock().unwrap_or_else(|error| error.into_inner()).get(id).map_or(0., |t| t.opacity) }

    /// 悬浮标题轨道保持到命令组淡出结束，固定标题轨道不依赖此状态。
    pub(in crate::native_ui::render) fn presented(&self, id: &str) -> bool { self.0.lock().unwrap_or_else(|error| error.into_inner()).contains_key(id) }

    /// move 属于全局唯一指针；迟到的 leave 只能清除发出它的屏。
    pub(in crate::native_ui::render) fn pointer(&self, screen: usize, id: Option<&str>, leave: bool, now_ms: u64)
    {
        let mut tracks = self.0.lock().unwrap_or_else(|error| error.into_inner());
        for (key, track) in &mut *tracks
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
            && !tracks.contains_key(id)
        {
            tracks.insert(id.to_owned(), Track { screen, hot: true, opacity: 0., start_ms: now_ms, motion: Some(Motion::tween(0., 1., FADE_MS, Curve::EaseOut)) });
        }
    }

    /// 诊断夹具：把某个标题直接推进到悬停稳定态，复用同一条指针轨道与终态采样。
    /// 不创建计时器、不伪造指针坐标，只声明「这个标题的工具列可见」。
    pub(in crate::native_ui::render) fn pin_hover(&self, screen: usize, id: &str)
    {
        self.pointer(screen, Some(id), false, 0);
        self.sample(0, false, |_| {});
    }

    /// 只为变化帧与退出末帧标脏；终态不再请求重绘，关闭动画时直接落到目标。
    pub(in crate::native_ui::render) fn sample(&self, now_ms: u64, animate: bool, mut dirty: impl FnMut(usize)) -> bool
    {
        let mut tracks = self.0.lock().unwrap_or_else(|error| error.into_inner()); // 采样会改透明度，不能与同一屏的绘制借用重叠。
        let mut active = false;
        tracks.retain(|_, t| {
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
    use super::HeaderCommands;

    /// 指针进入后逐帧抬升，离开后回落到零；关闭动画直接落终态。
    #[test]
    fn pointer_fades_in_out_and_samples_by_screen()
    {
        let dirty_screens = std::cell::RefCell::new(Vec::new());
        let state = HeaderCommands::default();
        state.pointer(0, Some("m1"), false, 0);
        state.sample(100, true, |screen| dirty_screens.borrow_mut().push(screen));
        let mid = state.opacity("m1");
        assert!(mid > 0. && mid < 1., "淡入中：{mid}");
        assert!(state.presented("m1"));
        state.sample(1000, true, |_| {});
        assert_eq!(state.opacity("m1"), 1.);
        state.pointer(0, None, true, 1000);
        state.sample(1100, true, |_| {});
        let out = state.opacity("m1");
        assert!(out < 1., "淡出中：{out}");
        state.sample(2000, true, |_| {});
        assert!(!state.presented("m1"), "退出末帧后释放轨道");
        assert!(dirty_screens.borrow().iter().all(|screen| *screen == 0));
    }

    /// 另一屏迟到的 leave 不能清掉当前屏已呈现的标题。
    #[test]
    fn late_leave_from_another_screen_is_ignored()
    {
        let state = HeaderCommands::default();
        state.pin_hover(1, "w1");
        assert_eq!(state.opacity("w1"), 1.);
        state.pointer(0, None, true, 500);
        state.sample(900, true, |_| {});
        assert!(state.presented("w1"), "其它屏的 leave 不应影响本屏");
        state.pointer(1, None, true, 500);
        state.sample(900, true, |_| {});
        assert!(!state.presented("w1"));
    }
}

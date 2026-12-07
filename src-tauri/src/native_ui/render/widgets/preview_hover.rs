//! 悬停预览的计时状态机。
//!
//! 指针在同一个可预览对象上连续停留 `500ms` 才显示预览（视觉规范）；切换目标重新计时，离开立即关闭。
//! 纯状态机不碰窗口：时间由调用方传入，单测可直接验证阈值与切换行为。

/// 悬停显示的延迟（治理自视觉规范：条目悬停 `500ms`）。
pub(super) const HOVER_DELAY_MS: u64 = 500;

/// 一次更新该做的动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum HoverAction
{
    /// 什么都不做（继续计时或维持现状）。
    Keep,
    /// 到达阈值，打开预览。
    Show,
    /// 指针离开或切换目标，关闭预览。
    Hide,
}

/// 悬停计时状态：当前计时目标、计时起点、是否已显示。
pub(super) struct HoverPreview
{
    target: Option<String>,
    since_ms: u64,
    visible: bool,
}

impl HoverPreview
{
    pub(super) fn new() -> Self { Self { target: None, since_ms: 0, visible: false } }

    /// 指针当前在哪个可预览对象上（`None` = 不在任何可预览对象上），返回该做的动作。
    pub(super) fn update(&mut self, target: Option<&str>, now_ms: u64) -> HoverAction
    {
        let action = self.observe(target, now_ms);
        if action == HoverAction::Keep && self.take_due(now_ms) { HoverAction::Show } else { action }
    }

    pub(super) fn observe(&mut self, target: Option<&str>, now: u64) -> HoverAction {
        if self.target.as_deref() == target { return HoverAction::Keep; }
        let action = self.leave();
        self.target = target.map(str::to_owned);
        self.since_ms = now;
        action
    }
    pub(super) fn take_due(&mut self, now: u64) -> bool {
        if !self.visible && self.target.is_some() && now.saturating_sub(self.since_ms) >= HOVER_DELAY_MS { self.visible = true; true } else { false }
    }
    pub(super) fn remaining_ms(&self, now: u64) -> Option<u64> {
        (!self.visible && self.target.is_some()).then(|| HOVER_DELAY_MS.saturating_sub(now.saturating_sub(self.since_ms)))
    }
    pub(super) fn target(&self) -> Option<&str> { self.target.as_deref() }

    /// 显式关闭（失焦、Esc、滚动、拖动开始等）。
    pub(super) fn hide(&mut self) -> HoverAction { self.leave() }

    fn leave(&mut self) -> HoverAction
    {
        self.target = None;
        if self.visible
        {
            self.visible = false;
            HoverAction::Hide
        }
        else
        {
            HoverAction::Keep
        }
    }
}

#[cfg(test)]
mod tests
{
    use super::*;

    #[test]
    fn idle_pointer_shows_without_a_second_mousemove() {
        let mut hover = HoverPreview::new();
        hover.observe(Some("box:a.md"), 100);
        assert!(!hover.take_due(599));
        assert!(hover.take_due(600));
        assert!(!hover.take_due(601));
        assert_eq!(hover.observe(Some("box:b.md"), 700), HoverAction::Hide);
        hover.hide();
        assert!(!hover.take_due(1200));
    }

    /// 停留满 500ms 才显示；同一目标继续停留不重复显示。
    #[test]
    fn shows_after_the_delay_exactly_once()
    {
        let mut hover = HoverPreview::new();
        assert_eq!(hover.update(Some("collect"), 1_000), HoverAction::Keep, "刚进入不显示");
        assert_eq!(hover.update(Some("collect"), 1_499), HoverAction::Keep, "差 1ms 仍不显示");
        assert_eq!(hover.update(Some("collect"), 1_500), HoverAction::Show, "满 500ms 显示");
        assert_eq!(hover.update(Some("collect"), 2_000), HoverAction::Keep, "已显示不重复触发");
    }

    /// 切换目标先关旧预览；离开立即关闭；不在对象上时不显示。
    #[test]
    fn switch_and_leave_close_the_preview()
    {
        let mut hover = HoverPreview::new();
        assert_eq!(hover.update(Some("a"), 0), HoverAction::Keep);
        assert_eq!(hover.update(Some("a"), 600), HoverAction::Show);
        assert_eq!(hover.update(Some("b"), 700), HoverAction::Hide, "切目标先关旧预览");
        assert_eq!(hover.update(Some("b"), 800), HoverAction::Keep, "新目标重新计时");
        assert_eq!(hover.update(Some("b"), 1_300), HoverAction::Show);
        assert_eq!(hover.update(None, 1_400), HoverAction::Hide, "指针离开关闭");
        assert_eq!(hover.update(None, 1_500), HoverAction::Keep, "没有预览时离开不触发");
        assert_eq!(hover.hide(), HoverAction::Keep, "没有预览时显式关闭不触发");
    }
}

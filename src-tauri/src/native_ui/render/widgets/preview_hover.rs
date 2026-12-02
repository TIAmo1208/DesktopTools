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
        let Some(id) = target
        else
        {
            return self.leave();
        };
        if self.visible
        {
            // 已显示：同一对象维持，切到别的对象先把旧预览关掉，下一次移动再为新目标计时。
            return if self.target.as_deref() == Some(id) { HoverAction::Keep } else { self.leave() };
        }
        if self.target.as_deref() != Some(id)
        {
            self.target = Some(id.to_string());
            self.since_ms = now_ms;
        }
        if now_ms.saturating_sub(self.since_ms) >= HOVER_DELAY_MS
        {
            self.visible = true;
            HoverAction::Show
        }
        else
        {
            HoverAction::Keep
        }
    }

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

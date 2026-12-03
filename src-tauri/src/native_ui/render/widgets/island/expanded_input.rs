//! 展开态输入：矩形客户区始终归本窗；只重绘滚动内容，不逐帧移动 HWND。
use super::{
    expanded::{self, Dwell, Expanded, ScrollDrag},
    *,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, VK_ESCAPE};

#[derive(Default)]
pub(super) struct Interaction
{
    pub layout: Option<Expanded>,
    pub dwell: Dwell,
    /// 已见指针在展开窗口内，用于区分真正离窗与初始就在窗外。
    pub pointer_inside: bool,
    pub scroll: f32,
    drag: Option<ScrollDrag>,
    // 卡头排序保留手势：本批只负责 pending/active 时阻止退回，不提交顺序。
    sort: Option<gestures::Sort>,
    pub(super) focus: Option<accessibility::Focus>,
    blank_press: Option<(f32, f32)>,
    card_press: Option<(usize, cards::Action, f32, f32)>,
    pub(super) card_action: Option<(usize, cards::Action)>,
    pub(super) keyboard_action: bool,
    pub collapse: bool,
    pub dirty: bool,
}
impl Interaction
{
    pub fn blocked(&self) -> bool { self.drag.is_some() || self.sort.is_some() || self.blank_press.is_some() || self.card_press.is_some() }
    pub fn thumb(&self, theme: &crate::native_ui::render::theme::NativeTheme) -> Option<(Rect, Color)>
    {
        let bar = self.layout.as_ref()?.scrollbar?;
        let color = theme.palette.resolve_name("--fence-text").unwrap_or(Color(0xffffffff)).with_alpha(if self.drag.is_some() { 0.75 } else { 0.5 });
        Some((bar.thumb, color))
    }

    pub fn paint(&self, list: &mut DrawList, theme: &crate::native_ui::render::theme::NativeTheme)
    {
        if let Some((rect, color)) = self.thumb(theme) { list.push(DrawCommand::FillRoundRect { rect, radius: 3., color }); }
    }
}
impl IslandRuntime
{
    pub(super) fn refresh_expanded(&mut self) -> Result<()>
    {
        if self.geometry.state == IslandState::Expanded
        {
            let layout = expanded::layout(&self.config, self.geometry.window, self.expanded.scroll, true).map_err(|e| Error::new(E_FAIL, e))?;
            self.expanded.scroll = layout.scroll_top;
            self.geometry = layout.geometry.clone();
            self.expanded.layout = Some(layout);
        }
        self.expanded.dirty = false;
        Ok(())
    }
}
fn release(hwnd: HWND)
{
    unsafe {
        if GetCapture() == hwnd
        {
            let _ = ReleaseCapture();
        }
    }
}
/// WndProc 中只采样与登记目标，不提交帧、不切窗。
pub(super) fn handle(rt: &mut IslandRuntime, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> bool
{
    let e = &mut rt.expanded;
    let Some(layout) = e.layout.as_ref()
    else
    {
        return false;
    };
    let x = rt.dpi.px_to_dip(lp.0 as i16 as i32);
    let y = rt.dpi.px_to_dip((lp.0 >> 16) as i16 as i32);
    let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
    match msg
    {
        WM_MOUSEWHEEL =>
        {
            let delta = (wp.0 >> 16) as i16 as f32;
            let top = (e.scroll - 48. * delta / 120.).clamp(0., layout.max_scroll);
            if top != e.scroll
            {
                e.scroll = top;
                e.dirty = true;
            }
        }
        WM_LBUTTONDOWN =>
        {
            let handle = layout.visible_cards().find_map(|(i, _)| {
                let r = layout.geometry.cards[i];
                (rt.config.cards[i].id != "scroll-fixture" && Rect::new(r.x + (r.width - 56.) / 2., r.y + 16., 56., 28.).contains(x, y)).then_some(i)
            });
            e.dwell.observe(layout, x, y, now, false);
            if let Some(drag) = layout.begin_drag(x, y)
            {
                e.scroll = drag.scroll_at(y);
                e.drag = Some(drag);
                e.dirty = true;
            }
            else if let Some((index, action)) = layout.visible_cards().find_map(|(i, visible)| visible.contains(x, y).then(|| rt.config.cards[i].hit(layout.geometry.cards[i], x, y)).flatten().map(|a| (i, a)))
            {
                e.card_press = Some((index, action, x, y));
            }
            else if let Some(i) = handle
            {
                let id = rt.config.cards[i].id.clone();
                e.focus = Some(accessibility::Focus { id: id.clone(), action: None });
                e.dirty = true;
                e.sort = Some(gestures::Sort::new(id, x, y, now));
            }
            else if layout.blank(x, y)
            {
                e.blank_press = Some((x, y));
            }
            else
            {
                return true;
            }
            e.dwell.observe(layout, x, y, now, true);
            unsafe {
                SetCapture(hwnd);
            }
        }
        WM_MOUSEMOVE =>
        {
            let w = layout.geometry.window;
            if Rect::new(0., 0., w.width, w.height).contains(x, y)
            {
                e.pointer_inside = true;
            }
            if let Some(drag) = e.drag
            {
                e.scroll = drag.scroll_at(y);
                e.dirty = true;
            }
            if let Some(sort) = &e.sort
            {
                if sort.cancelled(x, y, now) || (sort.active(now) && !layout.column.contains(x, y))
                {
                    e.sort = None;
                    release(hwnd);
                    return true;
                }
            }
            if e.card_press.is_some_and(|(_, _, sx, sy)| (x - sx).hypot(y - sy) > 4.)
            {
                e.card_press = None;
                release(hwnd);
                return true;
            }
            if e.blank_press.is_some_and(|(sx, sy)| (x - sx).hypot(y - sy) > 4.)
            {
                e.blank_press = None;
                release(hwnd);
                return true;
            }
            if e.dwell.observe(layout, x, y, now, e.blocked())
            {
                e.collapse = true;
            }
        }
        WM_LBUTTONUP =>
        {
            if let Some(drag) = e.drag.take()
            {
                e.scroll = drag.scroll_at(y);
                e.dirty = true;
            }
            if let Some((i, action, sx, sy)) = e.card_press.take()
            {
                if (x - sx).hypot(y - sy) <= 4. && rt.config.cards.get(i).is_some_and(|c| c.hit(layout.geometry.cards[i], x, y) == Some(action))
                {
                    e.card_action = Some((i, action));
                }
            }
            if let Some((sx, sy)) = e.blank_press.take()
            {
                if (x - sx).hypot(y - sy) <= 4. && layout.blank(x, y)
                {
                    e.collapse = true;
                }
            }
            if let Some(sort) = e.sort.take()
            {
                if sort.active(now) && layout.column.contains(x, y)
                {
                    let from = rt.config.cards.iter().position(|c| c.id == sort.id);
                    let to = layout.visible_cards().filter(|(i, _)| rt.config.cards[*i].id != "scroll-fixture").min_by(|(_, a), (_, b)| ((a.y + a.height / 2.) - y).abs().total_cmp(&((b.y + b.height / 2.) - y).abs())).map(|(i, _)| i);
                    if let (Some(from), Some(to)) = (from, to)
                    {
                        if gestures::reorder(&mut rt.config.cards, from, to)
                        {
                            e.dirty = true;
                            rt.actions.push(RuntimeAction::CardOrder(rt.config.cards.iter().map(|card| card.id.clone()).collect()));
                            rt.events.push(format!("[sort] 卡头拖放 {from}→{to}，等待正式运行时写偏好"));
                        }
                    }
                }
            }
            e.dwell.observe(layout, x, y, now, false);
            release(hwnd);
        }
        WM_CAPTURECHANGED | WM_CANCELMODE =>
        {
            if e.drag.take().is_some()
            {
                e.dirty = true;
            }
            e.sort = None;
            e.card_press = None;
            e.blank_press = None;
            if msg == WM_CANCELMODE
            {
                release(hwnd);
            }
        }
        WM_KEYDOWN if wp.0 == VK_ESCAPE.0 as usize =>
        {
            // 手势在途时仅取消手势；空闲且确实收到 Esc 时才收起，不抢键盘焦点。
            if !e.blocked() && rt.drop_kind == 0
            {
                e.collapse = true;
            }
            e.drag = None;
            e.sort = None;
            e.card_press = None;
            e.blank_press = None;
            e.dirty = true;
            release(hwnd);
        }
        _ => return false,
    }
    true
}

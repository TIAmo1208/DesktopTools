//! 紧凑窗口原生拖动与展开卡排序。诊断只更新内存位置/顺序，不保存用户偏好。
use super::*;
use windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture;
pub(super) const MOVE_HOLD: u64 = 250;
pub(super) const SORT_HOLD: u64 = 400;
pub(super) const SLOP: f32 = 4.;
#[derive(Clone, Copy)]
pub(super) struct AxisMove
{
    start: RECT,
    work: RECT,
    vertical: bool,
}
impl AxisMove
{
    pub fn new(start: RECT, work: PixelRect, vertical: bool) -> Self { Self { start, work: RECT { left: work.left, top: work.top, right: work.right, bottom: work.bottom }, vertical } }
    /// WM_MOVING 提供的是屏幕像素矩形，不改变尺寸；贴边方向上的坐标始终保持起点。
    pub fn clamp(self, proposed: &mut RECT)
    {
        let w = self.start.right - self.start.left;
        let h = self.start.bottom - self.start.top;
        let x = if self.vertical
        {
            self.start.left
        }
        else
        {
            proposed.left.clamp(self.work.left, (self.work.right - w).max(self.work.left))
        };
        let y = if self.vertical
        {
            proposed.top.clamp(self.work.top, (self.work.bottom - h).max(self.work.top))
        }
        else
        {
            self.start.top
        };
        *proposed = RECT { left: x, top: y, right: x + w, bottom: y + h };
    }
}
impl IslandWindow
{
    /// 250ms 截止后将鼠标交给 Windows 移动循环。收尾读真实 HWND 与指针，而非用鼠标当中心。
    pub(super) fn drag_if_due(&self, now: u64) -> Result<()>
    {
        let rt = unsafe { &mut *self.runtime };
        if rt.geometry.state == IslandState::Expanded || rt.moving.is_some() || rt.drop_kind != 0 || !rt.press.is_some_and(|(_, _, h)| matches!(h, Hit::Body | Hit::Anchor(_))) || now.saturating_sub(rt.pressed_at) < MOVE_HOLD
        {
            return Ok(());
        }
        rt.press = None;
        rt.hover.pending = None;
        rt.hover_margin_since = None;
        // 长按可能在切态补间中开始；拖动接管原生窗口，旧帧链不得再回写位置。
        rt.motion = None;
        rt.ink = Default::default();
        let mut start = RECT::default();
        unsafe {
            GetWindowRect(self.hwnd, &mut start)?;
        }
        rt.moving = Some(AxisMove::new(start, rt.work_px, rt.config.edge.horizontal()));
        rt.events.push("[drag] 250ms 到期，进入 Windows 标题栏移动循环".into());
        self.publish_frame()?;
        unsafe {
            let _ = ReleaseCapture();
            SendMessageW(self.hwnd, WM_NCLBUTTONDOWN, Some(WPARAM(HTCAPTION as usize)), None);
        }
        let rt = unsafe { &mut *self.runtime };
        rt.moving = None;
        let mut end = RECT::default();
        let mut cursor = POINT::default();
        unsafe {
            GetWindowRect(self.hwnd, &mut end)?;
            GetCursorPos(&mut cursor)?;
        }
        let work = rt.work_px;
        let _ = apply_drag_landing(rt, end, work);
        let inside = cursor.x >= end.left && cursor.x < end.right && cursor.y >= end.top && cursor.y < end.bottom;
        let edge = match rt.config.edge
        {
            IslandEdge::Top => "top",
            IslandEdge::Bottom => "bottom",
            IslandEdge::Left => "left",
            IslandEdge::Right => "right",
        };
        rt.actions.push(RuntimeAction::Landing { edge: edge.into(), offset: rt.config.offset as f64 });
        rt.events.push(format!("[drag] 松手位置：沿边偏移 {:.1} DIP，pointerInside={inside}，等待正式运行时写偏好", rt.config.offset));
        // 首次落地直接提交目标态：并集放大补间会先把松手首帧画回拖动前的位置（浮岛.md §58）。
        self.switch_with_motion(if inside { IslandState::Compact } else { IslandState::Collapsed }, "拖动释放，不重播单击", false)
    }
}

/// Windows 的模态移动循环已经改变了真实 HWND；先把几何缓存与落点偏移同步到松手矩形，
/// 后续重算与动画禁用决策都以当前落点为起点，不能继续把拖动前的几何当起点。
pub(super) fn apply_drag_landing(rt: &mut IslandRuntime, end: RECT, work: PixelRect) -> f32
{
    let card = rt.geometry.cards[0];
    let scale = rt.dpi.scale();
    let landed = Rect::new(
        (end.left - work.left) as f32 / scale,
        (end.top - work.top) as f32 / scale,
        (end.right - end.left) as f32 / scale,
        (end.bottom - end.top) as f32 / scale,
    );
    translate_local_pointer(&mut rt.last_pointer, rt.geometry.window, landed);
    rt.geometry.window = landed;
    rt.config.offset = if rt.config.edge.horizontal()
    {
        (end.top - work.top) as f32 / scale + card.y + card.height / 2. - work.height() as f32 / (2. * scale)
    }
    else
    {
        (end.left - work.left) as f32 / scale + card.x + card.width / 2. - work.width() as f32 / (2. * scale)
    };
    rt.config.offset
}
/// 用稳定卡 ID 记下按下项。提前离开阈值取消；持满 400ms 后只有释放才提交。
#[derive(Clone, Debug)]
pub(super) struct Sort
{
    pub id: String,
    x: f32,
    y: f32,
    at: u64,
}
impl Sort
{
    pub fn new(id: String, x: f32, y: f32, at: u64) -> Self { Self { id, x, y, at } }
    pub fn active(&self, now: u64) -> bool { now.saturating_sub(self.at) >= SORT_HOLD }
    pub fn cancelled(&self, x: f32, y: f32, now: u64) -> bool { !self.active(now) && (x - self.x).hypot(y - self.y) > SLOP }
}
/// 完整顺序中只挪动可排序的可见 ID；诊断的填充卡固定在原槽位。
pub(super) fn reorder(cards: &mut [IslandCard], from: usize, to: usize) -> bool
{
    if from == to || to >= cards.len() || from >= cards.len() || cards[from].id == "scroll-fixture" || cards[to].id == "scroll-fixture"
    {
        return false;
    }
    let mut last = from;
    if from < to
    {
        for i in from + 1..=to
        {
            if cards[i].id != "scroll-fixture"
            {
                cards.swap(last, i);
                last = i;
            }
        }
    }
    else
    {
        for i in (to..from).rev()
        {
            if cards[i].id != "scroll-fixture"
            {
                cards.swap(last, i);
                last = i;
            }
        }
    }
    true
}
#[cfg(test)]
mod tests
{
    use super::*;
    #[test]
    fn four_edges_clamp_only_the_along_axis_at_negative_origins()
    {
        let start = RECT { left: -1100, top: 100, right: -900, bottom: 144 };
        for vertical in [false, true]
        {
            let m = AxisMove::new(start, PixelRect::new(-1200, 0, -400, 600), vertical);
            let mut r = RECT { left: -2000, top: 800, right: 0, bottom: 2000 };
            m.clamp(&mut r);
            assert_eq!((r.right - r.left, r.bottom - r.top), (200, 44));
            assert_eq!((r.left, r.top), if vertical { (-1100, 556) } else { (-1200, 100) });
        }
    }
    #[test]
    fn sort_has_hold_slop_and_skips_nonparticipants()
    {
        let s = Sort::new("a".into(), 2., 2., 100);
        assert!(!s.active(499) && s.active(500));
        assert!(!s.cancelled(6., 2., 499) && s.cancelled(7., 2., 499) && !s.cancelled(19., 2., 500));
        let mut c = fixture_cards();
        let mut spacer = c[0].clone();
        spacer.id = "scroll-fixture".into();
        c.insert(1, spacer);
        assert!(reorder(&mut c, 0, 2));
        assert_eq!(c.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), ["weather", "scroll-fixture", "music"]);
    }
}

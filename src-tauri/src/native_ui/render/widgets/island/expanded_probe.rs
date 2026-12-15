//! 当前构建的 HWND 消息探针；不移动指针、不向桌面或其它窗口注入输入。
use super::*;
fn check(pass: bool, reason: &str) -> Result<()> { if pass { Ok(()) } else { Err(Error::new(E_FAIL, reason)) } }
pub(super) fn probe(w: &IslandWindow, dpi: DpiScale, events: &mut Vec<String>) -> Result<()>
{
    w.switch(IslandState::Expanded, "展开态探针")?;
    let state = || unsafe { (&*w.runtime).expanded.layout.clone().expect("展开态几何") };
    let msg = |kind, wp, x, y| {
        let (x, y) = dpi.dip_point_to_px(x, y);
        unsafe {
            SendMessageW(w.hwnd, kind, Some(WPARAM(wp)), Some(LPARAM(((y as isize) << 16) | x as u16 as isize)));
        }
    };
    let first = state();
    let work = first.geometry.window;
    let blank = if first.column.x > 2. { 1. } else { work.width - 1. };
    let mut before = RECT::default();
    unsafe {
        GetWindowRect(w.hwnd, &mut before)?;
    }
    // 诊断窗是整屏大小的透明宿主：取点必须从浮岛自身矩形起算，不能按窗口左上角算。
    let (bx, by) = dpi.dip_point_to_px(work.x + blank, work.y + 16.);
    let hit = window_at(before.left + bx, before.top + by);
    check(hit == w.hwnd, &format!("展开透明列没有命中 HWND：窗矩形=({},{},{},{}) 岛=({:.1},{:.1},{:.1},{:.1}) 取点=({:.1},16) 物理=({},{}) 命中={:?} 本窗={:?}", before.left, before.top, before.right, before.bottom, work.x, work.y, work.width, work.height, blank, before.left + bx, before.top + by, hit, w.hwnd))?;
    let bar = first.scrollbar.ok_or_else(|| Error::new(E_FAIL, "诊断 fixture 应溢出"))?;
    msg(WM_MOUSEWHEEL, (-120i16 as u16 as usize) << 16, blank, 16.);
    w.pump_for(8)?;
    check(state().scroll_top > 0., "滚轮未更新滚动量")?;
    let thumb = state().scrollbar.unwrap().thumb;
    let tx = thumb.x + thumb.width / 2.;
    let ty = thumb.y + thumb.height / 2.;
    msg(WM_LBUTTONDOWN, 1, tx, ty);
    check(unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() } == w.hwnd, "拖条未获取捕获")?;
    msg(WM_MOUSEMOVE, 1, tx, bar.track.bottom());
    msg(WM_LBUTTONUP, 0, tx, bar.track.bottom());
    w.pump_for(8)?;
    let bottom = state();
    check((bottom.scroll_top - bottom.max_scroll).abs() < 0.01, "拖条未达到底部")?;
    let mut after = RECT::default();
    unsafe {
        GetWindowRect(w.hwnd, &mut after)?;
    }
    check(before == after, "滚动改变了 HWND 矩形")?;
    // 回顶并按下首卡的排序手柄，观察第二个位置不能触发退回。释放后从零计时。
    msg(WM_MOUSEWHEEL, (i16::MAX as usize) << 16, blank, 16.);
    w.pump_for(8)?;
    let card = state().geometry.cards[0];
    let cx = card.x + card.width / 2.;
    let cy = card.y + 22.;
    msg(WM_LBUTTONDOWN, 1, cx, cy);
    check(!w.poll_observe(1000, (blank, 16.))? && !w.poll_observe(1200, (blank, 16.))?, "排序手势期间误退回")?;
    msg(WM_LBUTTONUP, 0, cx, cy);
    w.poll_observe(2000, (cx, cy))?;
    w.poll_observe(2010, (blank, 16.))?;
    check(!w.poll_observe(2129, (blank, 16.))? && w.poll_observe(2130, (blank, 16.))?, "展开透明列 119/120ms 不符")?;
    w.switch(IslandState::Expanded, "透明列主键探针")?;
    msg(WM_LBUTTONDOWN, 1, blank, 16.);
    msg(WM_LBUTTONUP, 0, blank, 16.);
    w.pump_for(8)?;
    check(w.state() == IslandState::Collapsed, "透明列点击未收起")?;
    events.push(format!("[expanded] 整窗 HWND={}×{}px，透明列 WindowFromPoint 命中；卡宽400 + 槽16 DIP；实投滚轮与拖条到底 {:.1}/{:.1} DIP，窗口矩形不变；排序按下期间禁退，释放后用注入时刻验证 119/120ms；空白主键收起", before.right - before.left, before.bottom - before.top, bottom.scroll_top, bottom.max_scroll));
    Ok(())
}

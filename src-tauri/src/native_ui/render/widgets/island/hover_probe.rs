//! 命令行诊断：消息投给本次创建的 HWND，不移动系统光标、不触发真实媒体命令。
use super::*;
pub(in crate::native_ui::render::island) fn probe(window: &IslandWindow, dpi: DpiScale, events: &mut Vec<String>) -> Result<()>
{
    let now = || unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
    let send = |msg, point: (f32, f32)| {
        let (x, y) = dpi.dip_point_to_px(point.0, point.1);
        unsafe {
            SendMessageW(window.hwnd, msg, None, Some(LPARAM(((y as isize) << 16) | (x as u16 as isize))));
        }
    };
    let check = |ok, msg: &str| if ok { Ok(()) } else { Err(Error::new(E_FAIL, msg)) };
    window.switch(IslandState::Collapsed, "hover 路径探针")?;
    let card = window.geometry().cards[0];
    let corner = (card.x + 0.5, card.y + 0.5);
    let mut win = RECT::default();
    unsafe {
        GetWindowRect(window.hwnd, &mut win)?;
    }
    let (cx, cy) = dpi.dip_point_to_px(corner.0, corner.1);
    let actual = window_at(win.left + cx, win.top + cy) == window.hwnd;
    check(actual, "WindowFromPoint：胶囊透明角未归本窗")?;
    send(WM_MOUSEMOVE, corner);
    send(WM_LBUTTONDOWN, corner);
    send(WM_LBUTTONUP, corner);
    window.tick_compact_pointer(now() + 200)?;
    check(window.state() == IslandState::Collapsed && !unsafe { (*window.runtime).pending_expand }, "透明角误触 hover 或单击展开")?;
    let center = (card.x + card.width / 2., card.y + card.height / 2.);
    send(WM_MOUSEMOVE, center);
    let deadline = unsafe { (*window.runtime).hover.pending }.ok_or_else(|| Error::new(E_FAIL, "未登记胶囊移入"))?.1;
    window.tick_compact_pointer(deadline - 1)?;
    check(window.state() == IslandState::Collapsed, "进入不足 180ms")?;
    window.tick_compact_pointer(deadline)?;
    check(window.state() == IslandState::Compact, "180ms 未进入")?;
    let r = window.geometry().cards[0];
    let anchor = unsafe { (&*window.runtime).config.hover_content.anchor_rect(r, 1) };
    send(WM_MOUSEMOVE, (anchor.x + 14., anchor.y + 14.));
    window.pump_for(10)?;
    let music_rect = window.geometry().cards[0];
    let h = unsafe { &(*window.runtime).config.hover_content };
    check(h.anchors.len() == 4 && h.selected == Some(1) && r.width == music_rect.width, "hover 锚点/切选宽度不符")?;
    let playing = h.input.music.playing;
    let action = h.control(music_rect, 1, true);
    send(WM_LBUTTONDOWN, (action.x + 14., action.y + 14.));
    send(WM_LBUTTONUP, (action.x + 14., action.y + 14.));
    window.pump_for(10)?;
    check(window.state() == IslandState::Compact && unsafe { (*window.runtime).config.hover_content.input.music.playing } != playing, "音乐控件未生效或误展开")?;
    let corner = (music_rect.x + 0.5, music_rect.y + 0.5);
    send(WM_MOUSEMOVE, corner);
    let start = unsafe { (*window.runtime).hover_margin_since }.ok_or_else(|| Error::new(E_FAIL, "未登记 hover 透明边距"))?;
    window.tick_compact_pointer(start + 119)?;
    check(window.state() == IslandState::Compact, "透明边距不足 120ms")?;
    window.tick_compact_pointer(start + 120)?;
    check(window.state() == IslandState::Collapsed, "透明边距 120ms 未回落")?;
    events.push(format!("[hover] WindowFromPoint 胶囊透明角归本窗={actual}，不展开；HWND 移入后按截止时刻 179/180ms 切换；4 枚锚点，消息/音乐详情尺寸 {}×{} / {}×{}，fixture 播放暂停不展开，透明角 119/120ms 回落", r.width, r.height, music_rect.width, music_rect.height));
    Ok(())
}

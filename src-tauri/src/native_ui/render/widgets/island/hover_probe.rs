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
    // 刘海贴边角的补面属于内容，四角的可见性随形态和贴边方向变化：在卡片四角里选一个真实透明的圆角外沿点。
    let transparent_corner = |rect: Rect| -> Result<(f32, f32)> {
        for corner in
            [(rect.x + 1.0, rect.y + rect.height - 1.0), (rect.right() - 1.0, rect.y + rect.height - 1.0), (rect.x + 1.0, rect.y + 1.0), (rect.right() - 1.0, rect.y + 1.0)]
        {
            let (px, py) = dpi.dip_point_to_px(corner.0, corner.1);
            let (x, y) = dpi.px_point_to_dip(px, py);
            if !super::content_contains(unsafe { &*window.runtime }, x, y)
            {
                return Ok(corner);
            }
        }
        Err(Error::new(E_FAIL, "未找到透明圆角采样点"))
    };
    window.switch(IslandState::Collapsed, "hover 路径探针")?;
    let card = window.geometry().cards[0];
    // 四角候选离边 1 DIP；取整后仍落在矩形 HWND 内，不重复半 DIP 在 100% DPI 越界的旧路。
    let corner = transparent_corner(card)?;
    let mut win = RECT::default();
    unsafe {
        GetWindowRect(window.hwnd, &mut win)?;
    }
    let (cx, cy) = dpi.dip_point_to_px(corner.0, corner.1);
    let actual = window_at(win.left + cx, win.top + cy) == window.hwnd;
    check(actual, "WindowFromPoint：胶囊透明角未归本窗")?;
    send(WM_MOUSEMOVE, corner);
    // 命中判定依据：外扩量与显示轮廓（矩形 + 圆角）决定角点算不算内容。
    let (overhang, outline) = unsafe { ((*window.runtime).geometry.overhang, (*window.runtime).geometry.outline()) };
    let inside_corner = super::content_contains(unsafe { &*window.runtime }, corner.0, corner.1);
    send(WM_LBUTTONDOWN, corner);
    let corner_pressed = unsafe { (*window.runtime).press.is_some() };
    send(WM_LBUTTONUP, corner);
    window.tick_compact_pointer(now() + 200)?;
    check(window.state() == IslandState::Collapsed && !unsafe { (*window.runtime).pending_expand }, &format!("透明角误触 hover 或单击展开：state={:?} pending={} 按下={} 指针={:?} 命中内容={inside_corner} 按下登记={corner_pressed} 外扩={overhang:.2} 轮廓={outline:?} 角=({:.2},{:.2}) 卡=({:.1},{:.1},{:.1},{:.1})", window.state(), unsafe { (*window.runtime).pending_expand }, unsafe { (*window.runtime).press.is_some() }, unsafe { (*window.runtime).last_pointer }, corner.0, corner.1, card.x, card.y, card.width, card.height))?;
    let center = (card.x + card.width / 2., card.y + card.height / 2.);
    send(WM_MOUSEMOVE, center);
    let deadline = unsafe { (*window.runtime).hover.pending }.ok_or_else(|| Error::new(E_FAIL, "未登记胶囊移入"))?.1;
    window.tick_compact_pointer(deadline - 1)?;
    check(window.state() == IslandState::Collapsed, "进入不足 180ms")?;
    window.tick_compact_pointer(deadline)?;
    check(window.state() == IslandState::Compact, "180ms 未进入")?;
    let r = window.geometry().cards[0];
    let compact_anchor = unsafe { (*window.runtime).geometry.compact_anchor };
    let anchor = unsafe { (&*window.runtime).config.hover_content.anchor_rect_with(r, 1, compact_anchor) };
    send(WM_MOUSEMOVE, (anchor.x + 14., anchor.y + 14.));
    window.pump_for(10)?;
    let music_rect = window.geometry().cards[0];
    let h = unsafe { &(*window.runtime).config.hover_content };
    check(h.anchors.len() == 4 && h.selected == Some(1) && r.width == music_rect.width, "hover 锚点/切选宽度不符")?;
    let playing = h.input.music.playing;
    let action = h.control_with(music_rect, 1, true, compact_anchor);
    send(WM_LBUTTONDOWN, (action.x + 14., action.y + 14.));
    send(WM_LBUTTONUP, (action.x + 14., action.y + 14.));
    window.pump_for(10)?;
    check(window.state() == IslandState::Compact && unsafe { (*window.runtime).config.hover_content.input.music.playing } != playing, "音乐控件未生效或误展开")?;
    let corner = transparent_corner(music_rect)?;
    send(WM_MOUSEMOVE, corner);
    let start = unsafe { (*window.runtime).hover_margin_since }.ok_or_else(|| Error::new(E_FAIL, "未登记 hover 透明边距"))?;
    window.tick_compact_pointer(start + 119)?;
    check(window.state() == IslandState::Compact, "透明边距不足 120ms")?;
    window.tick_compact_pointer(start + 120)?;
    check(window.state() == IslandState::Collapsed, "透明边距 120ms 未回落")?;
    events.push(format!("[hover] WindowFromPoint 胶囊透明角归本窗={actual}，不展开；HWND 移入后按截止时刻 179/180ms 切换；4 枚锚点，消息/音乐详情尺寸 {}×{} / {}×{}，fixture 播放暂停不展开，透明角 119/120ms 回落", r.width, r.height, music_rect.width, music_rect.height));
    Ok(())
}

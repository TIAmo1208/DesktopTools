//! 注入真实 HWND 消息，避免合成全局键鼠或要求用户在诊断时完成系统模态拖动。
use super::*;
use windows::Win32::UI::Input::KeyboardAndMouse::{VK_DOWN, VK_ESCAPE, VK_UP};
pub(super) fn probe(w: &IslandWindow, dpi: DpiScale, events: &mut Vec<String>) -> Result<()>
{
    let ok = |v, msg: &str| if v { Ok(()) } else { Err(Error::new(E_FAIL, msg)) };
    let mouse = |kind, x, y| {
        let (x, y) = dpi.dip_point_to_px(x, y);
        unsafe {
            SendMessageW(w.hwnd, kind, Some(WPARAM(usize::from(kind != WM_LBUTTONUP))), Some(LPARAM(((y as isize) << 16) | x as u16 as isize)));
        }
    };
    w.switch(IslandState::Collapsed, "长按探针")?;
    let r = w.geometry().cards[0];
    let (x, y) = (r.x + r.width / 2., r.y + r.height / 2.);
    mouse(WM_LBUTTONDOWN, x, y);
    let start = unsafe { (*w.runtime).pressed_at };
    w.drag_if_due(start + 249)?;
    ok(unsafe { (*w.runtime).press.is_some() }, "249ms 提前进入拖窗")?;
    mouse(WM_MOUSEMOVE, x + 5., y);
    mouse(WM_LBUTTONUP, x + 5., y);
    w.pump_for(8)?;
    ok(w.state() == IslandState::Collapsed, "超过4 DIP 的移动误展开")?;
    let mut original = RECT::default();
    unsafe {
        GetWindowRect(w.hwnd, &mut original)?;
    }
    let rt = unsafe { &mut *w.runtime };
    let vertical = rt.config.edge.horizontal();
    rt.moving = Some(gestures::AxisMove::new(original, rt.work_px, vertical));
    let mut proposed = RECT { left: original.left + 40, top: original.top + 40, right: original.right + 40, bottom: original.bottom + 40 };
    unsafe {
        SendMessageW(w.hwnd, WM_MOVING, None, Some(LPARAM((&mut proposed as *mut RECT) as isize)));
    }
    ok(if vertical { proposed.left == original.left } else { proposed.top == original.top }, "WM_MOVING 没有锁住贴边轴")?;
    unsafe {
        (*w.runtime).moving = None;
    }
    w.switch(IslandState::Expanded, "排序和键盘探针")?;
    let ids = || unsafe { (&*w.runtime).config.cards.iter().map(|c| c.id.clone()).collect::<Vec<_>>() };
    let before = ids();
    // 左右侧首次展开按屏幕相对锚点选初滚动位置；诊断追加了一张整屏高的滚动夹具，
    // 可能停在末卡。这里先用真实滚轮消息回顶，再按首卡探针；否则负坐标的按下不进入首卡手势。
    let initial = w.geometry();
    let (wheel_x, wheel_y) = dpi.dip_point_to_px(initial.cards[0].x + initial.cards[0].width / 2., 16.);
    unsafe {
        SendMessageW(w.hwnd, WM_MOUSEWHEEL, Some(WPARAM((i16::MAX as usize) << 16)), Some(LPARAM(((wheel_y as isize) << 16) | wheel_x as u16 as isize)));
    }
    w.pump_for(8)?;
    let g = w.geometry();
    ok(g.cards[0].y >= 0. && g.cards[0].bottom() <= g.window.height, "诊断滚轮未回到首卡完整可见的位置")?;
    let a = g.cards[0];
    let b = g.cards[1];
    let (hx, hy) = (a.x + a.width / 2., a.y + 30.);
    let by = (b.y + b.height - 8.).min(g.window.height - 1.);
    mouse(WM_LBUTTONDOWN, hx, hy);
    // 真实捕获会额外排队一条来自物理指针的 WM_MOUSEMOVE，与本探针注入的局部坐标无关。
    // 在同一线程的同步消息序列内持满 400ms，避免把用户当前位置误当成提前移动。
    let (sort_started, card_pressed) = unsafe { let state = &(*w.runtime).expanded; (state.sort_started(), state.card_pressed()) };
    ok(unsafe { (&*w.runtime).expanded.blocked() }, &format!("按下卡头未登记手势（sort={sort_started} card={card_pressed}）"))?;
    std::thread::sleep(std::time::Duration::from_millis(410));
    mouse(WM_MOUSEMOVE, hx, by);
    mouse(WM_LBUTTONUP, hx, by);
    w.pump_for(8)?;
    ok(ids()[1] == before[0], &format!("卡头满400ms拖放未在松手时重排：按下=({hx:.1},{hy:.1}) 松开=({hx:.1},{by:.1}) 卡a=({:.1},{:.1},{:.1},{:.1}) 卡b=({:.1},{:.1},{:.1},{:.1}) 窗高={:.1} 状态={:?} 排序手势={sort_started} 卡点击={card_pressed} 前后={before:?}→{:?}", a.x, a.y, a.width, a.height, b.x, b.y, b.width, b.height, g.window.height, w.state(), ids()))?;
    ok(w.state() == IslandState::Expanded, "卡头拖放后浮岛被收起")?;
    unsafe {
        SendMessageW(w.hwnd, WM_KEYDOWN, Some(WPARAM(VK_UP.0 as usize)), None);
    }
    w.pump_for(8)?;
    ok(ids() == before, "键盘上移未恢复同一顺序")?;
    unsafe {
        SendMessageW(w.hwnd, WM_KEYDOWN, Some(WPARAM(VK_DOWN.0 as usize)), None);
        SendMessageW(w.hwnd, WM_KEYDOWN, Some(WPARAM(VK_UP.0 as usize)), None);
    }
    w.pump_for(8)?;
    ok(ids() == before, "键盘上下移动不对称")?;
    mouse(WM_LBUTTONDOWN, hx, hy);
    unsafe {
        SendMessageW(w.hwnd, WM_KEYDOWN, Some(WPARAM(VK_ESCAPE.0 as usize)), None);
    }
    mouse(WM_LBUTTONUP, hx, by);
    ok(ids() == before, "Esc 取消后仍提交排序")?;
    let spoken = unsafe { (&*w.runtime).last_spoken.clone() };
    ok(!spoken.is_empty(), "缺少无障碍状态文本")?;
    events.push(format!("[gestures] HWND 249ms 未拖，5 DIP 取消点击，注入 WM_MOVING 同边限轴；400ms 实际持有后卡头松手重排，键盘上下恢复原序、Esc 取消；可访问名称={spoken}。系统模态移动的真人放手和读屏朗读未代验。"));
    Ok(())
}

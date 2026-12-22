//! 正式输入路由的离线诊断：只观察窗口发出的命令，不调播放器、文件打开或系统拖出。
use super::super::island_sources::IslandAction;
use super::*;
pub(super) fn probe(w: &IslandWindow, dpi: DpiScale, events: &mut Vec<String>) -> Result<()>
{
    let check = |v, m: &str| if v { Ok(()) } else { Err(Error::new(E_FAIL, m)) };
    w.switch(IslandState::Expanded, "正式输入协议探针")?;
    w.use_authoritative_actions();
    let _ = w.drain_actions();
    let row = |id: &str| -> Result<(usize, Rect)> {
        let rt = unsafe { &mut *w.runtime };
        let i = rt.config.cards.iter().position(|c| c.id == id).ok_or_else(|| Error::new(E_FAIL, "探针缺少样本卡"))?;
        let l = rt.expanded.layout.as_ref().unwrap();
        rt.expanded.scroll = (l.scroll_top + l.geometry.cards[i].y).clamp(0., l.max_scroll);
        rt.refresh_expanded()?;
        Ok((i, rt.config.cards[i].body_box(rt.geometry.cards[i])))
    };
    let send = |msg, x, y| {
        let (x, y) = dpi.dip_point_to_px(x, y);
        unsafe {
            SendMessageW(w.hwnd, msg, Some(WPARAM(usize::from(msg != WM_LBUTTONUP))), Some(LPARAM(((y as isize) << 16) | x as u16 as isize)));
        }
    };
    let (i, b) = row("official.music-control")?;
    let track = { let rt = unsafe { &*w.runtime }; let card = &rt.config.cards[i]; card.music_seek_box(b) };
    let py = track.y + 8.;
    if let cards::Body::Music(m) = &mut unsafe { &mut *w.runtime }.config.cards[i].body
    {
        m.session = "sample-session".into();
        m.range = Some((2000, 8000));
        m.timeline_sample = Some(100);
    }
    send(WM_LBUTTONDOWN, track.x + 1., py);
    send(WM_MOUSEMOVE, track.right() - 1., py);
    check(w.drain_actions().is_empty(), "进度拖动中不应调用跳转")?;
    send(WM_LBUTTONUP, track.right() + 8., py);
    check(matches!(w.drain_actions().as_slice(),[RuntimeAction::Source(IslandAction::SeekMusic{session_id,position_ms:8000})] if session_id=="sample-session"), "松手未提交一次匹配会话且有界的 seek")?;
    let rt = unsafe { &mut *w.runtime };
    live_input::reconcile(rt);
    check(rt.pending_seek.is_some(), "重复权威样本误清草稿")?;
    if let cards::Body::Music(m) = &mut rt.config.cards[i].body
    {
        m.timeline_sample = Some(101);
    }
    live_input::reconcile(rt);
    check(rt.pending_seek.is_none(), "新时间轴样本未接回显示")?;
    send(WM_LBUTTONDOWN, track.x + 12., py);
    if let cards::Body::Music(m) = &mut unsafe { &mut *w.runtime }.config.cards[i].body
    {
        m.session = "changed-session".into();
    }
    send(WM_LBUTTONUP, track.right(), py);
    check(w.drain_actions().is_empty(), "切会话后旧按下仍提交 seek")?;
    let (_, b) = row("official.collect-box")?;
    let (x, y) = (b.x + 8., b.y + 8.);
    send(WM_LBUTTONDOWN, x, y);
    send(WM_LBUTTONUP, x, y);
    check(matches!(w.drain_actions().as_slice(),[RuntimeAction::Source(IslandAction::OpenCollect(n))] if n=="sample-0"), "点击没有只交付收集项身份")?;
    send(WM_LBUTTONDOWN, x, y);
    send(WM_MOUSEMOVE, x + 4., y);
    check(w.drain_actions().is_empty(), "4 DIP 不应启动拖出")?;
    send(WM_MOUSEMOVE, x + 6., y);
    send(WM_LBUTTONUP, x + 6., y);
    check(matches!(w.drain_actions().as_slice(),[RuntimeAction::DragCollect(n)] if n=="sample-0"), "拖出未交付一次身份或重复触发打开")?;
    events.push("[live-input] 真实 HWND 消息：seek 只有松手提交 sample-session/8000ms；新样本接回，换会话抛弃旧手势。点击只发 OpenCollect(sample-0)，移动 4 DIP 无动作，超过阈值只发 DragCollect(sample-0)；未调用外部业务。".into());
    Ok(())
}

//! 只针对离线注入样本的 HWND 卡片验证：定位指定卡、点控件、检查投影与窗口尺寸。
use super::*;
pub(super) fn probe(window: &IslandWindow, dpi: DpiScale, events: &mut Vec<String>) -> Result<()>
{
    let check = |ok, msg: &str| if ok { Ok(()) } else { Err(Error::new(E_FAIL, msg)) };
    window.switch(IslandState::Expanded, "五类只读卡片样本")?;
    let viewport = window.geometry().window;
    let scroll_to = |id: &str| -> Result<(usize, Rect)> {
        let rt = unsafe { &mut *window.runtime };
        let i = rt.config.cards.iter().position(|c| c.id == id).ok_or_else(|| Error::new(E_FAIL, "缺少卡片样本"))?;
        let layout = rt.expanded.layout.as_ref().unwrap();
        rt.expanded.scroll = (layout.scroll_top + layout.geometry.cards[i].y).clamp(0., layout.max_scroll);
        rt.refresh_expanded()?;
        window.publish_frame()?;
        Ok((i, window.geometry().cards[i]))
    };
    let click = |rect: Rect| -> Result<()> {
        let (x, y) = dpi.dip_point_to_px(rect.x + rect.width / 2., rect.y + rect.height / 2.);
        let pt = LPARAM(((y as isize) << 16) | x as u16 as isize);
        unsafe {
            SendMessageW(window.hwnd, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(pt));
            SendMessageW(window.hwnd, WM_LBUTTONUP, None, Some(pt));
        }
        window.pump_for(8)
    };
    let (i, r) = scroll_to("official.music-control")?;
    let body = unsafe { (&*window.runtime).config.cards[i].body_box(r) };
    let button = card_music::Music::buttons(body)[1];
    click(button)?;
    check(!unsafe { (*window.runtime).config.hover_content.input.music.playing }, "展开播放按钮没有更新同一份诊断快照")?;
    click(button)?;
    let (i, r) = scroll_to("official.island-messages")?;
    let fold = Rect::new(r.right() - 44., r.y + 16., 28., 28.);
    click(fold)?;
    let grown = window.geometry().cards[i];
    check(grown.height > r.height, "消息卡没有从一条展开至五条")?;
    let b = unsafe { (&*window.runtime).config.cards[i].body_box(grown) };
    let n = unsafe { (*window.runtime).config.hover_content.input.messages.count };
    click(Rect::new(b.right() - 28., b.y, 28., 28.))?;
    check(unsafe { (*window.runtime).config.hover_content.input.messages.count } == n - 1, "关闭消息未按条目身份同步快照")?;
    check(window.geometry().window == viewport, "展开卡内部操作改变窗口边界")?;
    events.push(format!("[cards] 5 类注入快照已绘制；音乐主键暂停/播放回写本地样本；消息从一条 {} DIP 展到五条 {} DIP，关闭最新后合并计数 {}→{}；窗口不变。未调用系统媒体命令、天气请求、收集文件或插件。", r.height, grown.height, n, n - 1));
    Ok(())
}

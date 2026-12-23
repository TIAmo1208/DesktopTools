//! 浮岛延迟槽位的阶段解释器：窗口过程只登记意图，消息泵每轮按卡片动作、交互阶段、可见帧阶段顺序执行。

use super::super::island_sources::IslandAction;
use super::{Hit, IslandCard, IslandRuntime, IslandState, IslandWindow, RuntimeAction, accessibility, cards};
use windows::Win32::{Foundation::{POINT, RECT}, UI::WindowsAndMessaging::{GetCursorPos, GetWindowRect, IsWindowVisible}};
use windows::core::Result;

/// 动作解释后是否继续当前轮余下阶段。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum CardActionOutcome
{
    Proceed,
    ContinueOuter,
}

/// 先映射收起控件；命不中也覆盖旧卡片动作槽，不能留到下一轮。
fn map_hover_control(rt: &mut IslandRuntime)
{
    if let Some(action) = rt.pending_control.take()
    {
        rt.expanded.card_action = rt.config.cards.iter().enumerate().find_map(|(i, c)| match (&c.body, action)
        {
            (cards::Body::Music(_), Hit::Transport(0)) => Some((i, cards::Action::Previous)),
            (cards::Body::Music(_), Hit::Transport(2)) => Some((i, cards::Action::Next)),
            (cards::Body::Music(_), Hit::TogglePlayback) => Some((i, cards::Action::Playback)),
            (cards::Body::Messages(rows), Hit::Dismiss(n)) => rows.get(n).map(|r| (i, cards::Action::Dismiss(r.notice.id))),
            _ => None,
        });
    }
}

/// 处理当前卡片动作；注入测宽，让失败的消费边界能在测试中重放。
pub(super) fn explain_card_actions(rt: &mut IslandRuntime, measure: impl FnMut(&str, f32) -> Result<f32>) -> Result<CardActionOutcome>
{
    map_hover_control(rt);
    let Some((i, action)) = rt.expanded.card_action.take()
    else
    {
        return Ok(CardActionOutcome::Proceed);
    };
    let Some(c) = rt.config.cards.get_mut(i)
    else
    {
        return Ok(CardActionOutcome::Proceed);
    };
    let dismissed = if std::mem::take(&mut rt.expanded.keyboard_action)
    {
        match (&c.body, action)
        {
            (cards::Body::Messages(rows), cards::Action::Dismiss(id)) => rows.iter().position(|r| !r.navigable && r.notice.id == id),
            _ => None,
        }
    }
    else
    {
        None
    };
    match action
    {
        cards::Action::Previous | cards::Action::Next =>
        {
            if let cards::Body::Music(m) = &c.body
            {
                if let Some(op) = m.transport(if action == cards::Action::Previous { 0 } else { 2 })
                {
                    rt.actions.push(op);
                }
            }
            return Ok(CardActionOutcome::ContinueOuter);
        }
        cards::Action::CollectRow(n) =>
        {
            if let cards::Body::Collect { items, .. } = &c.body
            {
                if let Some((it, _)) = items.get(n).filter(|(it, _)| it.available)
                {
                    rt.actions.push(RuntimeAction::Source(IslandAction::OpenCollect(it.name.clone())));
                }
            }
            return Ok(CardActionOutcome::ContinueOuter);
        }
        cards::Action::OpenPlugin =>
        {
            if let Some(uri) = &c.open_uri
            {
                rt.actions.push(RuntimeAction::Source(IslandAction::OpenPluginUri { component_id: c.id.clone(), uri: uri.clone() }));
            }
            return Ok(CardActionOutcome::ContinueOuter);
        }
        cards::Action::ActivateApp(id) =>
        {
            // 按稳定消息 id 重新找到当前行，异步刷新换了另一条消息时不误启动。
            if rt.authoritative && let cards::Body::Messages(rows) = &c.body
                && let Some(row) = rows.iter().find(|row| row.notice.id == id && row.notice.app_user_model_id.is_some())
            {
                rt.actions.push(RuntimeAction::ActivateApp(row.notice.id));
            }
            return Ok(CardActionOutcome::ContinueOuter);
        }
        cards::Action::OpenNotice(id) | cards::Action::DismissPluginNotice(id) =>
        {
            if rt.authoritative && let cards::Body::Messages(rows) = &c.body
                && let Some(row) = rows.iter().find(|row| row.navigable && row.notice.id == id)
            {
                let key = row.key.clone();
                rt.actions.push(if action == cards::Action::OpenNotice(id) { RuntimeAction::OpenNotice(key) } else { RuntimeAction::DismissNotice(key) });
            }
            return Ok(CardActionOutcome::ContinueOuter);
        }
        cards::Action::Seek => return Ok(CardActionOutcome::ContinueOuter),
        cards::Action::Fold => rt.actions.push(RuntimeAction::CardCollapsed { id: c.id.clone(), collapsed: !c.folded }),
        cards::Action::Playback =>
        {
            if rt.authoritative
            {
                if let cards::Body::Music(m) = &c.body
                {
                    if let Some(op) = m.transport(1)
                    {
                        rt.actions.push(op);
                    }
                }
                return Ok(CardActionOutcome::ContinueOuter);
            }
        }
        cards::Action::Dismiss(id) =>
        {
            if rt.authoritative
            {
                if let cards::Body::Messages(rows) = &c.body
                {
                    if let Some(row) = rows.iter().find(|r| !r.navigable && r.notice.id == id)
                    {
                        rt.actions.push(RuntimeAction::DismissNotice(row.key.clone()));
                    }
                }
                return Ok(CardActionOutcome::ContinueOuter);
            }
        }
    }
    let keep = c.apply(action);
    let h = &mut rt.config.hover_content;
    match &c.body
    {
        cards::Body::Music(m) => h.input.music.playing = m.view.playback == "playing",
        cards::Body::Messages(rows) =>
        {
            h.notices = rows.iter().map(|r| (r.notice.source.clone(), r.notice.content.clone(), r.stamp.clone())).collect();
            h.input.messages.count = rows.len() as u32;
            h.input.messages.text = rows.first().map(|r| r.notice.content.clone());
            if let Some(index) = dismissed
            {
                let visible = rows.len().min(if c.folded { 1 } else { 5 });
                rt.expanded.focus = rows.get(index.min(visible.saturating_sub(1))).map(|r| accessibility::Focus { id: c.id.clone(), action: Some(r.dismiss_action()) });
            }
        }
        _ =>
        {}
    }
    if !keep
    {
        rt.config.cards.remove(i);
        if dismissed.is_some()
        {
            rt.expanded.focus = rt.config.cards.iter().skip(i).chain(rt.config.cards[..i].iter()).find(|c| c.id != "scroll-fixture").map(|c| accessibility::Focus { id: c.id.clone(), action: None });
        }
    }
    rt.config.capsule = h.refresh(false, measure)?;
    rt.repaint_hover = true;
    rt.expanded.dirty = rt.hover.current == IslandState::Expanded;
    rt.events.push(format!("[cards] 诊断快照操作 {action:?}"));
    Ok(CardActionOutcome::Proceed)
}

/// 到期的拖动预览草稿超时后清位并标脏展开内容。
pub(super) fn expire_pending_seek(rt: &mut IslandRuntime, now: u64)
{
    if rt.pending_seek.as_ref().is_some_and(|(_, deadline)| now >= *deadline)
    {
        rt.pending_seek = None;
        rt.expanded.dirty = true;
    }
}

/// 交互阶段：落实悬停重排、展开脏标志、投放变化、拖动、透明边距回落、展开切换、轮询与转场推进。
pub(super) fn apply_interaction_stage(window: &IslandWindow, rt: &mut IslandRuntime, now: u64) -> Result<()>
{
    if std::mem::take(&mut rt.repaint_hover) && window.state() == IslandState::Compact
    {
        // 在途帧链会重定向；没有帧链时立即落位。
        window.refresh_geometry()?;
    }
    rt.expanded.update_preview_using(&mut rt.config.cards, now, Some(&rt.geometry.cards));
    rt.expanded.sort_autoscroll(&rt.config.cards, now);
    if rt.hover.current == IslandState::Expanded && rt.expanded.collapse
    {
        window.switch(IslandState::Collapsed, "展开透明区")?;
    }
    else if rt.expanded.dirty
    {
        rt.refresh_expanded()?;
        window.publish_frame()?;
    }
    if let Some(kind) = rt.drop_changed.take()
    {
        rt.drop_kind = kind;
        rt.config.hover_content.receiving = (kind != 0).then_some(kind == 1);
        let painter = unsafe { &mut *rt.painter };
        rt.config.capsule = rt.config.hover_content.refresh(false, |s, n| crate::native_ui::render::typography::TextMeasure::new(painter).width(s, &crate::native_ui::render::typography::TextStyle::caption(n, 400)))?;
        rt.hover.pending = None;
        rt.hover_margin_since = None;
        rt.expanded.dwell = Default::default();
        if kind != 0 && window.state() == IslandState::Collapsed
        {
            window.switch(IslandState::Compact, "OLE 接收锚点")?;
        }
        else if rt.geometry.state == IslandState::Expanded
        {
            rt.config.cards.retain(|c| c.id != "drop-receive");
            if kind != 0
            {
                let fonts = rt.config.cards.first().map(|card| card.fonts).unwrap_or_else(cards::IslandFonts::baseline);
                let mut measure = crate::native_ui::render::typography::TextMeasure::new(painter);
                rt.config.cards.insert(0, IslandCard::prepared("drop-receive", "拖入", cards::Body::Plugin(if kind == 1 { "松开加入收集箱" } else { "无法接收" }.into()), false, &fonts, &mut measure)?);
            }
            rt.refresh_expanded()?;
            window.publish_frame()?;
        }
        else if kind == 0
        {
            let mut cursor = POINT::default();
            let mut win = RECT::default();
            let inside = unsafe { GetCursorPos(&mut cursor).is_ok() && GetWindowRect(window.hwnd, &mut win).is_ok() } && cursor.x >= win.left && cursor.x < win.right && cursor.y >= win.top && cursor.y < win.bottom;
            window.switch(if inside { IslandState::Compact } else { IslandState::Collapsed }, "投放结束按实际光标回落")?;
        }
        else
        {
            window.apply_geometry_and_paint()?;
        }
    }
    window.drag_if_due(now)?;
    window.tick_compact_pointer(now)?;
    if std::mem::take(&mut rt.pending_expand) && window.state() != IslandState::Expanded
    {
        window.switch(IslandState::Expanded, "胶囊整条单击")?;
    }
    if rt.pending_poll
    {
        rt.pending_poll = false;
        let _ = window.tick_polling(now)?;
    }
    window.advance_motion(now)?;
    Ok(())
}

/// 可见帧阶段：只推进可见窗口里的悬停采样、胶囊滚动与展开音乐歌词滚动。
pub(super) fn apply_visible_stage(window: &IslandWindow, rt: &mut IslandRuntime, now: u64) -> Result<()>
{
    if !unsafe { IsWindowVisible(window.hwnd).as_bool() }
    {
        return Ok(());
    }
    // hover 面板里的 loading 行同样要转：档位变了才重绘，复用同一条 16ms 循环。
    if rt.geometry.state == IslandState::Compact && rt.motion.is_none()
    {
        let h = &mut rt.config.hover_content;
        let changed = h.sample_pointer_with(rt.geometry.cards[0], rt.last_pointer, rt.press.map(|(_, _, hit)| hit), now, rt.motion_enabled, rt.geometry.compact_anchor);
        let step = if rt.motion_enabled && h.has_loading_row() { super::notice_glyph::loading_step() % 36 } else { 0 };
        if changed || h.loading_step != step { h.loading_step = step; window.publish_frame()?; }
    }
    if rt.geometry.state == IslandState::Collapsed { window.advance_capsule(now)?; }
    else if rt.geometry.state == IslandState::Expanded && rt.motion.is_none() && !rt.expanded.blocked()
    {
        let c = &rt.config.capsule;
        let elapsed = c.timeline.map_or(0, |(pos, span)| pos.saturating_sub(span.map_or(0, |s| s.0)).saturating_add(if c.advancing { now.saturating_sub(c.sampled_at) } else { 0 }));
        let mut changed = false;
        for card in &mut rt.config.cards
        {
            if !card.folded && let cards::Body::Music(m) = &mut card.body
            {
                let excess = (m.lyric_width - 368.).max(0.);
                let offset = if rt.motion_enabled && excess > 0. { let t = (elapsed as f32 * 0.02) % (excess * 2.); t.min(excess * 2. - t) } else { 0. };
                if (offset - m.lyric_offset).abs() >= 0.25 || (offset == 0. && m.lyric_offset != 0.) { m.lyric_offset = offset; changed = true; }
            }
        }
        if changed { window.publish_card("official.music-control")?; }
    }
    Ok(())
}

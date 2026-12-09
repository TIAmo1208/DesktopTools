//! 浮岛延迟槽位的阶段解释器；只处理卡片动作这一刀。

use super::super::island_sources::IslandAction;
use super::{Hit, IslandRuntime, IslandState, RuntimeAction, accessibility, cards};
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
    rt.config.capsule = h.refresh(rt.config.edge.horizontal(), measure)?;
    rt.repaint_hover = true;
    rt.expanded.dirty = rt.hover.current == IslandState::Expanded;
    rt.events.push(format!("[cards] 诊断快照操作 {action:?}"));
    Ok(CardActionOutcome::Proceed)
}

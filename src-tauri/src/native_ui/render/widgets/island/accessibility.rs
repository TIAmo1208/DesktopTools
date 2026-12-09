//! 键盘轨道、焦点描边与 UIA 礼貌通知。无激活窗口不注册全局按键、不抢前台。
use super::*;
use cards::{Action, Body};
use windows::{
    Win32::UI::{
        Accessibility::{NotificationKind_Other, NotificationProcessing_CurrentThenMostRecent, UiaClientsAreListening, UiaHostProviderFromHwnd, UiaRaiseNotificationEvent},
        Input::KeyboardAndMouse::{GetKeyState, VK_DOWN, VK_ESCAPE, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB, VK_UP},
    },
    core::BSTR,
};
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Focus
{
    pub id: String,
    pub action: Option<Action>,
}
fn entries(rt: &IslandRuntime) -> Vec<(Focus, Rect)>
{
    let mut result = vec![];
    for (c, r) in rt.config.cards.iter().zip(&rt.geometry.cards)
    {
        if c.id == "scroll-fixture"
        {
            continue;
        }
        let mut add = |action, rect| result.push((Focus { id: c.id.clone(), action }, rect));
        // 工具轨三项与绘制/命中同源：句柄 56 × 24，折叠键 24 × 24。
        add(None, IslandCard::handle_box(*r));
        let fold = IslandCard::fold_box(*r);
        if c.hit(*r, fold.x + 14., fold.y + 14.) == Some(Action::Fold)
        {
            add(Some(Action::Fold), fold);
        }
        if c.open_uri.is_some() { add(Some(Action::OpenPlugin), IslandCard::open_box(*r)); }
        let body = c.body_box(*r);
        match &c.body
        {
            Body::Music(m) =>
            {
                for (i, b) in card_music::Music::buttons(body).into_iter().enumerate()
                {
                    if m.view.button_enabled(i)
                    {
                        add(Some([Action::Previous, Action::Playback, Action::Next][i]), b);
                    }
                }
                if !c.folded && m.range.is_some()
                {
                    add(Some(Action::Seek), card_music::Music::seek_box(body));
                }
            }
            Body::Collect { items, limit } =>
            {
                for (i, (r, (item, _))) in cards::collect_rects(items, if c.folded { *limit } else { 50 }).into_iter().zip(items).enumerate()
                {
                    if item.available
                    {
                        add(Some(Action::CollectRow(i)), Rect::new(body.x + r.x, body.y + r.y, r.width, r.height));
                    }
                }
            }
            Body::Messages(rows) =>
            {
                let mut y = body.y;
                for row in rows.iter().take(if c.folded { 1 } else { 5 })
                {
                    if row.notice.app_user_model_id.is_some()
                    {
                        add(Some(Action::ActivateApp(row.notice.id)), Rect::new(body.x, y, (body.width - 28.).max(0.), row.height));
                    }
                    else if row.navigable
                    {
                        add(Some(Action::OpenNotice(row.notice.id)), Rect::new(body.x, y, (body.width - 28.).max(0.), row.height));
                    }
                    add(Some(row.dismiss_action()), Rect::new(body.right() - 28., y, 28., 28.));
                    y += row.height + 9.;
                }
            }
            _ =>
            {}
        }
    }
    result
}
/// 焦点描边画在控件盒内沿：2 DIP 描边的外沿正好等于显示/命中盒，不越出 24 DIP 工具轨。
pub(super) fn focus_ring(r: Rect) -> Rect { Rect::new(r.x + 1., r.y + 1., (r.width - 2.).max(0.), (r.height - 2.).max(0.)) }
pub(super) fn focus_ink(rt: &IslandRuntime, list: &mut DrawList, color: Color)
{
    if let Some(f) = &rt.expanded.focus
    {
        if let Some((_, r)) = entries(rt).into_iter().find(|(k, _)| k == f)
        {
            list.push(DrawCommand::StrokeRoundRect { rect: focus_ring(r), radius: 5., width: 2., color });
        }
    }
}
pub(super) fn key(rt: &mut IslandRuntime, wp: WPARAM) -> bool
{
    let key = wp.0 as u16;
    if key == VK_ESCAPE.0
    {
        return false;
    }
    if rt.expanded.blocked()
    {
        return true;
    }
    let es = entries(rt);
    if es.is_empty()
    {
        return false;
    }
    let index = rt.expanded.focus.as_ref().and_then(|f| es.iter().position(|(k, _)| k == f));
    if key == VK_TAB.0
    {
        let back = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
        let i = index.map_or(if back { es.len() - 1 } else { 0 }, |i| if back { (i + es.len() - 1) % es.len() } else { (i + 1) % es.len() });
        let (f, r) = es[i].clone();
        rt.expanded.focus = Some(f);
        let height = rt.geometry.window.height;
        if r.y < 0.
        {
            rt.expanded.scroll += r.y;
        }
        else if r.bottom() > height
        {
            rt.expanded.scroll += r.bottom() - height;
        }
        rt.expanded.dirty = true;
        return true;
    }
    let Some(i) = index
    else
    {
        return false;
    };
    let focus = &es[i].0;
    let Some(from) = rt.config.cards.iter().position(|c| c.id == focus.id)
    else
    {
        return false;
    };
    if focus.action == Some(Action::Seek)
    {
        return live_input::seek_key(rt, from, es[i].1, key);
    }
    if let Some(action) = focus.action
    {
        if key == VK_RETURN.0 || key == VK_SPACE.0
        {
            rt.expanded.keyboard_action = true;
            rt.expanded.card_action = Some((from, action));
            return true;
        }
    }
    else if key == VK_UP.0 || key == VK_DOWN.0
    {
        let to = if key == VK_UP.0
        {
            (0..from).rev().find(|i| rt.config.cards[*i].id != "scroll-fixture")
        }
        else
        {
            (from + 1..rt.config.cards.len()).find(|i| rt.config.cards[*i].id != "scroll-fixture")
        };
        if let Some(to) = to
        {
            gestures::reorder(&mut rt.config.cards, from, to);
            rt.expanded.dirty = true;
            rt.events.push(format!("[sort] 键盘 {from}→{to}，未写偏好"));
        }
        return true;
    }
    false
}
/// 持续进度只播报分档，不因每帧重绘或时间轴变化刷屏。
fn status(rt: &IslandRuntime) -> String
{
    if rt.drop_kind != 0
    {
        return if rt.drop_kind == 1 { "收集箱，松开加入收集箱" } else { "拖入，无法接收" }.into();
    }
    if let Some(f) = rt.expanded.focus.as_ref()
    {
        if let Some(c) = rt.config.cards.iter().find(|c| c.id == f.id)
        {
            let action = match f.action
            {
                None => "排序手柄，上下键移动",
                Some(Action::Fold) if c.folded => "展开卡片",
                Some(Action::Fold) => "收起卡片",
                Some(Action::OpenPlugin) => "打开 DSH",
                Some(Action::Seek) => "播放进度",
                Some(Action::Next) => "下一曲",
                Some(Action::Previous) => "上一曲",
                Some(Action::CollectRow(_)) => "打开收集项",
                Some(Action::Playback) => "播放或暂停",
                Some(Action::Dismiss(_) | Action::DismissPluginNotice(_)) => "关闭消息",
                Some(Action::OpenNotice(_)) => "打开消息",
                Some(Action::ActivateApp(_)) => "打开来源应用",
            };
            let position = rt.config.cards.iter().filter(|c| c.id != "scroll-fixture").position(|c| c.id == f.id).unwrap_or(0) + 1;
            return format!("第{position}张，{}，{action}", c.title);
        }
    }
    let h = &rt.config.hover_content;
    if rt.geometry.state == IslandState::Compact
    {
        if let Some(a) = h.selected.and_then(|i| h.anchors.get(i))
        {
            match a
            {
                island_content::AnchorKind::Plugin(s) => return s.clone(),
                island_content::AnchorKind::Music => return format!("音乐，{}，{}", if h.input.music.playing { "正在播放" } else { "已暂停" }, h.input.music.title.as_deref().unwrap_or("")),
                _ =>
                {}
            }
        }
    }
    if h.input.messages.count > 0
    {
        let recent = rt.config.cards.iter().find_map(|c| match &c.body
        {
            Body::Messages(rows) => rows.first().map(|r| &r.notice),
            _ => None,
        });
        if let Some(n) = recent
        {
            let word = match n.r#type.as_str()
            {
                "error" => "失败",
                "success" => "完成",
                "warning" => "警告",
                _ => "通知",
            };
            let progress = n.progress.filter(|p| p.is_finite()).map(|p| ((p.clamp(0., 1.) * 4.).floor() as u8) * 25).filter(|p| *p > 0).map_or(String::new(), |p| format!("，{p}%"));
            return format!("{}，{word}，{}{}", n.source, n.content, progress);
        }
    }
    let c = island_content::capsule(&h.input, false);
    format!("浮岛，{}", c.main.text)
}
pub(super) fn announce(hwnd: HWND, rt: &mut IslandRuntime)
{
    let anchors = &rt.config.hover_content.anchors;
    if rt.known_anchors.as_ref() != Some(anchors)
    {
        if let Some(prev) = &rt.known_anchors
        {
            rt.new_anchor_count += anchors.iter().filter(|a| !prev.contains(a)).count();
        }
        rt.known_anchors = Some(anchors.clone());
    }
    let mut s = status(rt);
    if rt.last_spoken == s
    {
        return;
    }
    rt.last_spoken = s.clone();
    if rt.new_anchor_count != 0
    {
        s.push_str(&format!("，新增 {} 条", std::mem::take(&mut rt.new_anchor_count)));
    }
    unsafe {
        let _ = SetWindowTextW(hwnd, &HSTRING::from(s.as_str()));
        if UiaClientsAreListening().as_bool()
        {
            match UiaHostProviderFromHwnd(hwnd).and_then(|provider| UiaRaiseNotificationEvent(&provider, NotificationKind_Other, NotificationProcessing_CurrentThenMostRecent, &BSTR::from(s.as_str()), &BSTR::from("desktop-tools.island")))
            {
                Ok(()) => rt.events.push("[a11y] 已发送 UIA 通知".into()),
                Err(e) => rt.events.push(format!("[a11y] 发送 UIA 通知失败：{e}")),
            }
        }
    }
}

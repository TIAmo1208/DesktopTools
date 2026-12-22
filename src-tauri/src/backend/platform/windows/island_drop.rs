use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use windows::Win32::Foundation::HWND;
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE, IDropTarget, OleInitialize, RegisterDragDrop, RevokeDragDrop};

use super::drop_content;
use super::drop_target::{self, DropPhase};
use crate::backend::drop_bridge::{IslandDropFact, IslandDropKind};

/// 浮岛只接收收集箱内容，不持有工作区布局或投放预览。
pub(crate) struct IslandDropTargets
{
    window: HWND,                // 唯一的浮岛窗口。
    target: Option<IDropTarget>, // 注册期间保持投放对象存活。
    ole: bool,                   // 当前线程是否由浮岛配对初始化 OLE。
}

impl IslandDropTargets
{
    /// 诊断注入用：按窗口取已注册的 Shell 目标，不改变注册状态。
    pub(crate) fn target_for(&self, hwnd: HWND) -> Option<IDropTarget> { self.target.as_ref().filter(|_| self.window == hwnd).cloned() }
}

/// 当前 OLE 会话在进入时冻结的源内容摘要。
struct IslandDropSession
{
    offer: drop_content::ContentOffer,  // 进入时固定的可接收类型。
}

/// 使用当前原生浮岛的可见卡片区域判定命中。
pub(crate) type HitTest = Rc<dyn Fn(i32, i32) -> bool>;

/// 仅给原生浮岛 HWND 注册，透明区不接收投放。
pub(crate) fn register_with_hit_test(hwnd: HWND, port: Arc<dyn crate::backend::drop_bridge::IslandDropPort>, hit: HitTest) -> Result<IslandDropTargets, String>
{
    let ole = initialize_ole()?; // 先确保当前 UI 线程可注册 OLE 目标。
    use windows::Win32::UI::Shell::{DROPIMAGE_COPY,DROPIMAGE_NONE};
    let description = drop_target::DropHint::default();
    let handler_session = RefCell::new(None::<IslandDropSession>); // 本次原生会话的进入事实。
    let handler_engaged = Cell::new(None::<IslandDropKind>); // 本次拖入是否进过接收路径及类型；右键保持 None。
    let handler_collectable = Cell::new(false); // 本次拖入的格式能否收入，与当前光标是否在显示区域无关。
    let handler_right_drag = Cell::new(false); // 右键拖入整段会话都不进入接收路径。
    let handler_collect_origin = Cell::new(false); // 收集项拖出整段会话都拒绝，连事实也不发。
    let target = drop_target::create_drop_target(
        Some(hwnd),
        Rc::new(move |phase| match phase
        {
            DropPhase::Enter(data, keys, point, allowed) =>
            {
                *handler_session.borrow_mut() = None;
                handler_engaged.set(None);
                handler_collectable.set(false);
                let right_button = keys.0 & windows::Win32::System::SystemServices::MK_RBUTTON.0 != 0;
                handler_right_drag.set(right_button);
                let collect_origin = drop_target::collect_drag_origin(data);
                handler_collect_origin.set(collect_origin);
                if collect_origin
                {
                    return Ok(DROPEFFECT_NONE); // 收集项拖出只面向外部目标，浮岛自身也不得收入或显示接收态。
                }
                let paths = drop_content::collect_file_paths(data).unwrap_or_default(); // 保留失效路径，由收入规则逐项处理。
                let offer = drop_content::offer(data, &paths); // 只探测格式，不读取正文。
                let inside_display = hit(point.x, point.y); // 透明列不算显示区域。
                let decision = island_enter_decision(right_button, port.collect_accepting(), offer.targets.contains(&drop_content::COLLECT), inside_display, allowed);
                // 收入能力与光标位置分开记录：从透明列移进卡片时 Over 仍要能激活接收态。
                let collectable_offer = !right_button && port.collect_accepting() && offer.targets.contains(&drop_content::COLLECT) && collect_effect(allowed) != DROPEFFECT_NONE;
                handler_collectable.set(collectable_offer);
                if let Some(fact) = decision.fact
                {
                    port.island_drop_fact(fact); // 不可接收也要让页面拿到事实，否则「无法接收」永远不可达。
                    handler_engaged.set(Some(fact.kind));
                }
                if collectable_offer
                {
                    *handler_session.borrow_mut() = Some(IslandDropSession { offer }); // 数据对象只在原生回调生命周期内有效。
                }
                if !right_button { description.enter(data); description.show(if decision.fact.is_some_and(|f| f.kind==IslandDropKind::Collect) { (DROPIMAGE_COPY,"收入到收集箱",String::new()) } else { (DROPIMAGE_NONE,"无法接收",String::new()) }); }
                Ok(decision.effect)
            }
            DropPhase::Over(_keys, point, allowed) =>
            {
                if handler_right_drag.get() || handler_collect_origin.get()
                {
                    return Ok(DROPEFFECT_NONE); // 右键会话不显示接收态；收集来源整段会话拒绝。
                }
                // 同一窗口内从卡片移到透明列（或反向）必须同步接收态，不能只看进入时的位置。
                let next = if hit(point.x, point.y)
                {
                    Some(if handler_collectable.get() { IslandDropKind::Collect } else { IslandDropKind::Reject })
                }
                else
                {
                    None
                };
                let current = handler_engaged.get();
                if next != current
                {
                    match (next, current)
                    {
                        (Some(kind), _) => port.island_drop_fact(IslandDropFact { active: true, kind }),
                        (None, Some(kind)) => port.island_drop_fact(IslandDropFact { active: false, kind }),
                        (None, None) =>
                        {}
                    }
                    handler_engaged.set(next);
                }
                let effect = island_over_effect(next, allowed);
                description.show(if next==Some(IslandDropKind::Collect) && effect==DROPEFFECT_COPY { (DROPIMAGE_COPY,"收入到收集箱",String::new()) } else { (DROPIMAGE_NONE,"无法接收",String::new()) });
                Ok(effect)
            }
            DropPhase::Drop(data, _keys, point, allowed) =>
            {
                description.leave();
                let engaged = handler_engaged.replace(None); // 放下即结束会话，随后 Leave 不再重复通知。
                let session = handler_session.borrow_mut().take();
                handler_collectable.set(false);
                let right_drag = handler_right_drag.replace(false);
                let collect_origin = handler_collect_origin.replace(false);
                if let Some(fact) = island_leave_decision(engaged)
                {
                    port.island_drop_fact(fact);
                }
                if collect_origin
                {
                    return Ok(DROPEFFECT_NONE); // 收集项拖出永不进入收入路径。
                }
                // 释放点必须仍在显示区域内；快速移动可能没有最后一次 Over，因此按当前坐标与会话资格判定。
                let inside_display = hit(point.x, point.y);
                let has_collect = session.as_ref().is_some_and(|session| session.offer.targets.contains(&drop_content::COLLECT));
                let decision = island_drop_decision(if inside_display && !right_drag { Some(IslandDropKind::Collect) } else { None }, session.is_some(), has_collect, allowed);
                let (Some(session), IslandDropDecision::Income) = (session, decision)
                else
                {
                    return Ok(DROPEFFECT_NONE); // reject：不收入、不执行、回退原内容。
                };
                let paths = drop_content::collect_file_paths(data).unwrap_or_default();
                let content = match drop_content::extract(data, paths, &session.offer)
                {
                    Ok(content) => content,
                    Err(error) =>
                    {
                        port.report_error(error);
                        return Ok(DROPEFFECT_NONE);
                    }
                }; // 数据对象只在原生回调生命周期内有效。
                let (sender, receiver) = std::sync::mpsc::channel(); // 后台收入完成后回到 OLE 消息泵。
                let worker_port = port.clone();
                tauri::async_runtime::spawn_blocking(move || {
                    let _ = sender.send(worker_port.receive_collect(content, "copy".into(), None));
                });
                match drop_target::wait_transfer(receiver)
                {
                    Ok(received) if received.processed > 0 => Ok(DROPEFFECT_COPY),
                    Ok(_) => Ok(DROPEFFECT_NONE),
                    Err(error) =>
                    {
                        port.report_error(error);
                        Ok(DROPEFFECT_NONE)
                    }
                }
            }
            DropPhase::Leave =>
            {
                description.leave();
                handler_session.borrow_mut().take();
                handler_right_drag.set(false); // 会话结束即复位，下一次拖入重新判定。
                handler_collect_origin.set(false);
                handler_collectable.set(false);
                if let Some(fact) = island_leave_decision(handler_engaged.replace(None))
                {
                    port.island_drop_fact(fact);
                }
                Ok(DROPEFFECT_NONE)
            }
        }),
    );
    if let Err(error) = unsafe { RegisterDragDrop(hwnd, &target) }
    {
        if ole
        {
            unsafe { windows::Win32::System::Ole::OleUninitialize() };
        }
        return Err(format!("浮岛拖放目标注册失败：{error}"));
    }
    Ok(IslandDropTargets { window: hwnd, target: Some(target), ole })
}

/// 收集箱收纳不删除源内容，只协商复制效果。
fn collect_effect(allowed: DROPEFFECT) -> DROPEFFECT { if (allowed & DROPEFFECT_COPY).0 != 0 { DROPEFFECT_COPY } else { DROPEFFECT_NONE } }

/// 不可接收时回给源的有效效果：Enter 不能返回 NONE，否则 OS 不进入 Over/Drop/Leave，页面收不到事实。
fn reject_effect(allowed: DROPEFFECT) -> DROPEFFECT
{
    for candidate in [DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE]
    {
        if (allowed & candidate).0 != 0
        {
            return candidate;
        }
    }
    DROPEFFECT_COPY // 源没有声明任何效果时仍返回非 NONE，事实先于最终效果送达页面。
}

/// 一次进入的纯决策：回给 OS 的投放效果与要广播的进入事实。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct IslandEnterDecision
{
    pub effect: DROPEFFECT,           // 交给 OS 的投放效果。
    pub fact: Option<IslandDropFact>, // 右键与透明列不广播事实。
}

/// 进入判定：右键一律拒绝；显示区域之外不广播事实；其余返回有效效果并广播 collect 或 reject 事实。
/// 收入会话由调用方按格式能力单独记录，从透明列移进卡片时由 Over 重新激活接收态。
pub(crate) fn island_enter_decision(right_button: bool, accepting: bool, offer_has_collect: bool, inside_display: bool, allowed: DROPEFFECT) -> IslandEnterDecision
{
    if right_button
    {
        return IslandEnterDecision { effect: DROPEFFECT_NONE, fact: None };
    }
    if !inside_display
    {
        // 透明列只保持 OS 拖放会话，页面不显示接收态，放下时也不会收入。
        return IslandEnterDecision { effect: reject_effect(allowed), fact: None };
    }
    if accepting && offer_has_collect && collect_effect(allowed) != DROPEFFECT_NONE
    {
        return IslandEnterDecision { effect: DROPEFFECT_COPY, fact: Some(IslandDropFact { active: true, kind: IslandDropKind::Collect }) };
    }
    // 不可接收也要返回有效效果：进入先用源允许的效果，随后的 Over 立刻改报 NONE，光标表现为不可接收。
    IslandEnterDecision { effect: reject_effect(allowed), fact: Some(IslandDropFact { active: true, kind: IslandDropKind::Reject }) }
}

/// 移动判定：只有已进入收集箱接收路径才报复制效果；reject 立即报禁止。
pub(crate) fn island_over_effect(engaged: Option<IslandDropKind>, allowed: DROPEFFECT) -> DROPEFFECT
{
    match engaged
    {
        Some(IslandDropKind::Collect) => collect_effect(allowed),
        _ => DROPEFFECT_NONE,
    }
}

/// 放下时的两种去向：走既有收入路径，或不收入并回退原内容。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum IslandDropDecision
{
    Income,
    Ignore,
}

/// 放下判定：只有收集箱会话、格式仍含收集箱且源允许复制才收入；reject 只回退。
pub(crate) fn island_drop_decision(engaged: Option<IslandDropKind>, has_session: bool, offer_has_collect: bool, allowed: DROPEFFECT) -> IslandDropDecision
{
    if engaged == Some(IslandDropKind::Collect) && has_session && offer_has_collect && collect_effect(allowed) != DROPEFFECT_NONE
    {
        return IslandDropDecision::Income;
    }
    IslandDropDecision::Ignore
}

/// 离开或放下时补发的 inactive 事实：类型沿用本次进入，未进入接收路径（右键）不发事件。
pub(crate) fn island_leave_decision(engaged: Option<IslandDropKind>) -> Option<IslandDropFact> { engaged.map(|kind| IslandDropFact { active: false, kind }) }

/// 已初始化的 UI 线程不重复初始化，避免销毁时误减宿主 OLE 引用。
fn initialize_ole() -> Result<bool, String>
{
    use windows::Win32::System::Com::{APTTYPE, APTTYPEQUALIFIER, CoGetApartmentType};
    let mut apartment = APTTYPE::default();
    let mut qualifier = APTTYPEQUALIFIER::default();
    if unsafe { CoGetApartmentType(&mut apartment, &mut qualifier) }.is_ok()
    {
        return Ok(false);
    }
    unsafe { OleInitialize(None) }.map_err(|error| format!("初始化浮岛 OLE 拖放失败：{error}"))?;
    Ok(true)
}

#[cfg(test)]
#[path = "island_drop.test.rs"]
mod tests;

impl Drop for IslandDropTargets
{
    /// 先撤销注册再释放该线程的 OLE 初始化。
    fn drop(&mut self)
    {
        let _ = unsafe { RevokeDragDrop(self.window) };
        drop(self.target.take());
        if self.ole
        {
            unsafe { windows::Win32::System::Ole::OleUninitialize() };
        }
    }
}

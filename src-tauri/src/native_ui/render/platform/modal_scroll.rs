//! 源端 DoDragDrop 接管本线程时，只借用系统模态消息循环推进围栏滚动。
use super::*;
use std::{cell::RefCell, rc::Rc};

type Tick = (usize, Box<dyn FnMut()>);
thread_local! { static ACTIVE: RefCell<Option<Tick>> = const {RefCell::new(None)}; }

unsafe extern "system" fn timer(_: HWND, _: u32, id: usize, _: u32) {
    ACTIVE.with(|slot| {
        // COM 绘制若重入消息分发，跳过嵌套帧，不重借桌面状态。
        if let Ok(mut current) = slot.try_borrow_mut() && let Some((active, tick)) = current.as_mut() && *active == id { tick(); }
    });
}

/// 定时器只活在源拖放调用栈上；退出/异常均清除回调，旧计时消息不能再访问状态。
struct ModalTimer(usize);
impl Drop for ModalTimer {
    fn drop(&mut self) {
        let _ = unsafe { KillTimer(None,self.0) };
        ACTIVE.with_borrow_mut(|slot| {slot.take();});
    }
}

fn dispatch<T:'static>(state:T, mut tick:impl FnMut(&mut T)+'static, action:impl FnOnce()) -> T {
    let id=unsafe {SetTimer(None,0,16,Some(timer))};
    if id==0 { crate::log_warn!("围栏：无法启动拖放滚动计时器"); action(); return state; }
    let guard=ModalTimer(id);
    let state=Rc::new(RefCell::new(state)); let owned=state.clone();
    ACTIVE.with_borrow_mut(|slot| *slot=Some((id, Box::new(move ||tick(&mut owned.borrow_mut())))));
    action();
    drop(guard);
    Rc::try_unwrap(state).ok().expect("模态滚动回调已释放").into_inner()
}

/// 移交所有权而不是留下指向外层栈的指针；沿用现有设备、帧缓存与命中场景。
pub(super) fn run(shared:Shared,screens:Vec<Screen>,painter:Painter,thumbs:Option<Thumbs>,devices:&Devices,action:DragStartAction) -> Result<(Shared,Vec<Screen>,Painter,Option<Thumbs>)> {
    let devices=Devices {context:devices.context.clone(),composition:devices.composition.clone()};
    let (shared,screens,painter,thumbs,error)=dispatch((shared,screens,painter,thumbs,None),move |(shared,screens,painter,thumbs,error)| {
        if error.is_some() {return;}
        for screen in screens {
            let active=screen.drop_dwell.waiting.is_some() || !screen.drop_dwell.opened.is_empty() || screen.drop_scroll_origin.is_some() || screen.drop_scene.lock().is_ok_and(|g|g.fence_pointer.is_some());
            if !active {continue;}
            tick_drop_scroll(shared,screen,Instant::now());
            if screen.dirty && let Err(e)=paint_screen(shared,screen,painter,&devices,thumbs.as_ref()) {
                if let Some(drag)=&shared.drag_pause {drag.lifetime.cancel();}
                *error=Some(Error::from(e)); break;
            }
        }
    },action);
    if let Some(e)=error {return Err(e);}
    Ok((shared,screens,painter,thumbs))
}

#[cfg(test)]
#[test]
fn modal_messages_tick_without_mouse_moves_and_release_callback() {
    let count=dispatch(0u32,|n|*n+=1,|| {
        let until=Instant::now()+Duration::from_millis(500);
        while Instant::now()<until {
            let mut msg=MSG::default();
            if unsafe {PeekMessageW(&mut msg,None,WM_TIMER,WM_TIMER,PM_REMOVE)}.as_bool() { unsafe {DispatchMessageW(&msg)}; break; }
            unsafe {MsgWaitForMultipleObjectsEx(None,20,QS_TIMER,MWMO_INPUTAVAILABLE)};
        }
    });
    assert!(count>0); assert!(ACTIVE.with_borrow(Option::is_none));
}

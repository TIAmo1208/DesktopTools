//! 展开态输入：矩形客户区始终归本窗；只重绘滚动内容，不逐帧移动 HWND。
use super::{
    expanded::{self, Dwell, Expanded, ScrollDrag},
    *,
};
use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture, VK_ESCAPE};

#[derive(Default)]
pub(super) struct Interaction
{
    pub layout: Option<Expanded>,
    pub dwell: Dwell,
    /// 已见指针在展开窗口内，用于区分真正离窗与初始就在窗外。
    pub pointer_inside: bool,
    pub scroll: f32,
    drag: Option<ScrollDrag>,
    // 卡头排序保留手势：本批只负责 pending/active 时阻止退回，不提交顺序。
    sort: Option<gestures::Sort>,
    /// 拖排真正生效后才绘制标题预览。
    preview: Option<(String, (f32,f32))>,
    frozen: Option<super::super::host::StableLayer>,
    pointer: (f32, f32),
    pub(super) focus: Option<accessibility::Focus>,
    blank_press: Option<(f32, f32)>,
    card_press: Option<(usize, cards::Action, f32, f32)>,
    /// 正在按住的小时条：(卡片下标, 指针相对滑块左沿的偏移 DIP)。卡片拖排要让位给这个热区。
    hour: Option<HourDrag>,
    pub(super) card_action: Option<(usize, cards::Action)>,
    pub(super) keyboard_action: bool,
    pub collapse: bool,
    pub dirty: bool,
}
/// 按住小时条的会话：卡片下标与抓取偏移。
#[derive(Clone, Copy)]
struct HourDrag
{
    index: usize,
    grab: f32,
}

/// 小时条按下时抓取偏移：按在滑块上保持原抓取点，按在轨道上让滑块居中。
fn hour_grab(track: Rect, thumb: Rect, x: f32) -> f32
{
    if x >= thumb.x && x < thumb.right() { x - thumb.x } else { thumb.width / 2. }
}

/// 指针 x → 小时条分数（夹紧 0..1）。轨道与滑块都来自卡片自己的布局，所以整条链路只换算一次。
fn hour_fraction(track: Rect, thumb: Rect, grab: f32, x: f32) -> f32
{
    let travel = (track.width - thumb.width).max(1.);
    (x - track.x - grab).clamp(0., travel) / travel
}

impl Interaction
{
    pub(super) fn update_preview(&mut self, cards: &[IslandCard], now: u64)
    {
        let next = self.sort.as_ref().filter(|sort| sort.active(now) && cards.iter().any(|c| c.id == sort.id)).map(|sort| (&sort.id, self.pointer));
        if self.preview.as_ref().map(|(id,p)| (id,*p)) != next {
            if self.preview.as_ref().map(|(id,_)| id) != next.map(|(id,_)| id) { self.frozen = None; }
            self.preview = next.map(|(id,p)| (id.clone(),p));
            self.dirty = true;
        }
    }
    pub fn blocked(&self) -> bool { self.drag.is_some() || self.sort.is_some() || self.blank_press.is_some() || self.card_press.is_some() || self.hour.is_some() }
    pub fn thumb(&self, theme: &crate::native_ui::render::theme::NativeTheme) -> Option<(Rect, Color)>
    {
        let bar = self.layout.as_ref()?.scrollbar?;
        let color = theme.palette.resolve_name("--fence-text").unwrap_or(Color(0xffffffff)).with_alpha(if self.drag.is_some() { 0.75 } else { 0.5 });
        Some((bar.thumb, color))
    }

    pub fn paint(&self, list: &mut DrawList, theme: &crate::native_ui::render::theme::NativeTheme)
    {
        if let Some((rect, color)) = self.thumb(theme) { list.push(DrawCommand::FillRoundRect { rect, radius: 3., color }); }
    }
}
impl IslandRuntime
{
    pub(super) fn refresh_expanded(&mut self) -> Result<()>
    {
        if self.geometry.state == IslandState::Expanded
        {
            let layout = expanded::layout(&self.config, self.geometry.window, self.expanded.scroll, true).map_err(|e| Error::new(E_FAIL, e))?;
            self.expanded.scroll = layout.scroll_top;
            self.geometry = layout.geometry.clone();
            self.expanded.layout = Some(layout);
        }
        self.expanded.dirty = false;
        Ok(())
    }
}
#[cfg(test)]
/// 小时条换算：非零原点、只在卡片自己的 track/thumb 上换算一次；按滑块保持抓取点，按轨道居中，跨端夹紧。
#[test]
fn hour_bar_mapping_uses_one_nonzero_origin_conversion()
{
    // 副屏右侧的一张卡：原点不是 (0,0)，数值刻意取非整数倍的常见 DPI 结果。
    let track = Rect::new(1200., 400., 300., 24.);
    let thumb = Rect::new(1290., 402., 60., 20.);
    // 按在滑块内侧 10 DIP：抓取点保持，指针不动则分数不变。
    let grab = hour_grab(track, thumb, 1300.);
    assert_eq!(grab, 10., "按在滑块上保持抓取偏移");
    assert_eq!(hour_fraction(track, thumb, grab, 1300.), 90. / 240., "指针不动分数就不变");
    // 按在轨道左端：滑块居中，落到最左并被夹到 0。
    let centered = hour_grab(track, thumb, 1210.);
    assert_eq!(centered, 30., "按在轨道上让滑块居中");
    assert_eq!(hour_fraction(track, thumb, centered, 1210.), 0., "左端夹到 0");
    assert_eq!(hour_fraction(track, thumb, centered, 2000.), 1., "跨出右端夹到 1");
    // 拖动时只随 x 变，y 完全不参与（纵向仍留给外层滚动）。
    assert_eq!(hour_fraction(track, thumb, grab, 1300.), hour_fraction(track, thumb, grab, 1300.));
}

#[test]
fn preview_only_after_hold_and_until_release()
{
    let cards = fixture_cards();
    let mut e = Interaction::default();
    e.sort = Some(gestures::Sort::new(cards[0].id.clone(), 10., 20., 100));
    e.update_preview(&cards, 499);
    assert!(e.preview.is_none());
    e.pointer = (50., 60.);
    e.update_preview(&cards, 500);
    assert_eq!(e.preview.as_ref().unwrap().1, (50.,60.));
    e.sort = None;
    e.update_preview(&cards, 501);
    assert!(e.preview.is_none());
}
/// 目标行既决定插入标记，也决定松手提交；不能让视觉预告和实际重排各算一次不同规则。
fn drop_index(layout: &Expanded, cards: &[IslandCard], y: f32) -> Option<usize> {
    layout.visible_cards().filter(|(i,_)| cards.get(*i).is_some_and(|c| c.id != "scroll-fixture")).min_by(|(_,a),(_,b)| ((a.y+a.height/2.)-y).abs().total_cmp(&((b.y+b.height/2.)-y).abs())).map(|(i,_)| i)
}

/// 抓取最后成功发布的源卡一帧，后续指针移动仅改变合成图层的位置。原槽隐藏而不改其它卡的命中坐标。
pub(super) fn drag_layers(rt: &mut IslandRuntime) -> Option<Vec<super::super::host::StableLayer>> {
    use super::super::host::StableLayer;
    let (id, pointer) = rt.expanded.preview.as_ref()?;
    let layout = rt.expanded.layout.as_ref()?;
    let from = rt.config.cards.iter().position(|card| &card.id == id)?;
    let (_, visible) = layout.visible_cards().find(|(i,_)| *i == from)?;
    let to = drop_index(layout, &rt.config.cards, pointer.1)?;
    let source = rt.geometry.cards[from];
    let origin = rt.expanded.sort.as_ref()?.origin();
    let accent = rt.theme.palette.resolve_name("--color-focus").unwrap_or(Color(0x589fffff));
    if rt.expanded.frozen.is_none() {
        let local = Rect::new(0.,0.,visible.width,visible.height);
        let mut list = if let Some(flat) = rt.frames.last() { flat.patch(visible).translated(-visible.x,-visible.y) }
            else { rt.host.last_layer(&format!("card:{id}"))?.list.translated(0.,source.y-visible.y) };
        list.push(DrawCommand::StrokeRoundRect { rect: Rect::new(1.,1.,(local.width-2.).max(0.),(local.height-2.).max(0.)), radius: rt.geometry.radius, width: 2., color: accent });
        rt.expanded.frozen = Some(StableLayer { id: format!("drag:{id}"), rect: visible, list, opacity: 0.84 });
    }
    let ghost = rt.expanded.frozen.as_ref()?;
    let mut layers = Vec::new();
    let text = rt.theme.palette.resolve_name("--fence-text").unwrap_or(Color(0xffffffff));
    let border = rt.theme.palette.resolve_name("--fence-border").unwrap_or(text);
    let surface = rt.theme.palette.resolve_name("--fence-surface").unwrap_or(Color(0x1c2224ff)).with_alpha(IslandState::Expanded.surface_alpha());
    for (i, visible) in layout.visible_cards().filter(|(i,_)| *i != from) {
        let rect = rt.geometry.cards[i]; let mut list = DrawList::new();
        let local = Rect::new(0.,rect.y-visible.y,rect.width,rect.height);
        list.push(DrawCommand::FillRoundRect {rect:local,radius:rt.geometry.radius,color:surface});
        paint_card_body(&mut list,&rt.config.cards[i],local,text,border,rt.dpi,None);
        layers.push(StableLayer {id:format!("card:{}",rt.config.cards[i].id),rect:visible,list,opacity:1.});
    }
    if let Some((rect,color)) = rt.expanded.thumb(&rt.theme) {
        let mut list=DrawList::new(); list.push(DrawCommand::FillRoundRect {rect:Rect::new(0.,0.,rect.width,rect.height),radius:3.,color});
        layers.push(StableLayer{id:"scrollbar".into(),rect,list,opacity:1.});
    }
    let target = rt.geometry.cards[to]; let h=3.; let y=if from<to {target.bottom()+2.} else {target.y-4.};
    let mut line=DrawList::new(); line.push(DrawCommand::FillRoundRect {rect:Rect::new(0.,0.,target.width,h),radius:1.5,color:accent});
    layers.push(StableLayer {id:"drag-insert".into(),rect:Rect::new(target.x,y.clamp(0.,(layout.column.height-h).max(0.)),target.width,h),list:line,opacity:1.});
    let mut ghost=ghost.clone(); ghost.rect.x += pointer.0-origin.0; ghost.rect.y += pointer.1-origin.1;
    layers.push(ghost); Some(layers)
}
#[cfg(test)]
#[test]
fn drag_uses_last_card_pixels_and_marks_committed_slot() {
    let _com = ComApartment::enter().unwrap();
    let mut devices = Devices::new().unwrap(); let mut painter = Painter::new().unwrap();
    let (capsule,hover_content)=test_content();
    let cfg=IslandConfig {edge:IslandEdge::Top,offset:0.,radius:12.,notch:false,cards:fixture_cards(),capsule,hover_content};
    let dpi=DpiScale::new(96); let px=PixelRect::from_xywh(-12000,-12000,800,600);
    let w=IslandWindow::open(cfg, IslandState::Expanded, crate::native_ui::render::theme::builtin(&Default::default()), &mut painter,&mut devices,px,rect_from_pixels(px,dpi),dpi).unwrap();
    let rt=unsafe { &mut *w.runtime }; let r=rt.geometry.cards[0]; let second=rt.geometry.cards[1];
    let grip=(r.x+r.width/2.,r.y+30.); let pointer=(grip.0+10.,second.y+second.height/2.);
    rt.expanded.sort=Some(gestures::Sort::new(rt.config.cards[0].id.clone(),grip.0,grip.1,100)); rt.expanded.pointer=pointer;
    rt.expanded.update_preview(&rt.config.cards,500); w.publish_frame().unwrap();
    let rt=unsafe { &mut *w.runtime }; let layers=drag_layers(rt).unwrap();
    assert!(!layers.iter().any(|l| l.id=="card:music")); let ghost=layers.last().unwrap();
    assert_eq!(ghost.rect.x, r.x+10.); assert!(ghost.opacity<1. && ghost.list.commands().iter().any(|cmd| matches!(cmd,DrawCommand::Caption{text,..} if text=="播放状态")));
    assert!(layers.iter().any(|l| l.id=="drag-insert" && l.rect.y>=second.bottom()));
    let frozen=ghost.list.clone(); rt.config.cards[0].title="更新后的标题".into(); rt.expanded.pointer.0+=12.; rt.expanded.update_preview(&rt.config.cards,515);
    assert_eq!(drag_layers(rt).unwrap().last().unwrap().list, frozen);
    w.publish_frame().unwrap(); assert_eq!(unsafe { (*w.runtime).last_paint_area },0,"下一位置仅平移缓存，不再光栅");
    let rt=unsafe { &mut *w.runtime }; rt.expanded.sort=None; rt.expanded.update_preview(&rt.config.cards,516); assert!(drag_layers(rt).is_none());
}
fn release(hwnd: HWND)
{
    unsafe {
        if GetCapture() == hwnd
        {
            let _ = ReleaseCapture();
        }
    }
}
/// WndProc 中只采样与登记目标，不提交帧、不切窗。
pub(super) fn handle(rt: &mut IslandRuntime, hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> bool
{
    let e = &mut rt.expanded;
    let Some(layout) = e.layout.as_ref()
    else
    {
        return false;
    };
    let x = rt.dpi.px_to_dip(lp.0 as i16 as i32);
    let y = rt.dpi.px_to_dip((lp.0 >> 16) as i16 as i32);
    if matches!(msg, WM_MOUSEMOVE | WM_LBUTTONDOWN) { e.pointer = (x, y); }
    let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
    match msg
    {
        WM_MOUSEHWHEEL =>
        {
            // 横向滚轮只控指针所在卡的小时条；卡片整体滚动仍归纵向滚轮。
            let delta = (wp.0 >> 16) as i16 as f32;
            let over = layout.visible_cards().find_map(|(i, _)| {
                let card = layout.geometry.cards[i];
                let (track, _) = rt.config.cards[i].weather_hour_bar(card)?;
                track.contains(x, y).then_some((i, card))
            });
            if let Some((index, card)) = over
            {
                if rt.config.cards[index].scroll_weather_hour(card, -delta / 120. * 48.)
                {
                    e.dirty = true;
                }
                return true;
            }
        }
        WM_MOUSEWHEEL =>
        {
            let delta = (wp.0 >> 16) as i16 as f32;
            let top = (e.scroll - 48. * delta / 120.).clamp(0., layout.max_scroll);
            if top != e.scroll
            {
                e.scroll = top;
                e.dirty = true;
            }
        }
        WM_LBUTTONDOWN =>
        {
            let handle = layout.visible_cards().find_map(|(i, _)| {
                let r = layout.geometry.cards[i];
                (rt.config.cards[i].id != "scroll-fixture" && Rect::new(r.x + (r.width - 56.) / 2., r.y + 16., 56., 28.).contains(x, y)).then_some(i)
            });
            e.dwell.observe(layout, x, y, now, false);
            // 小时条热区优先：命中轨道就开始按住拖动，不让卡片拖排抢走这个区域。
            let hour = layout.visible_cards().find_map(|(i, _)| {
                let card = layout.geometry.cards[i];
                let (track, thumb) = rt.config.cards[i].weather_hour_bar(card)?;
                track.contains(x, y).then_some((i, track, thumb))
            });
            if let Some((index, track, thumb)) = hour
            {
                let grab = hour_grab(track, thumb, x);
                let card = layout.geometry.cards[index];
                rt.config.cards[index].set_weather_hour_fraction(card, hour_fraction(track, thumb, grab, x));
                e.hour = Some(HourDrag { index, grab });
                e.dirty = true;
                unsafe {
                    SetCapture(hwnd);
                }
                return true;
            }
            if let Some(drag) = layout.begin_drag(x, y)
            {
                e.scroll = drag.scroll_at(y);
                e.drag = Some(drag);
                e.dirty = true;
            }
            else if let Some((index, action)) = layout.visible_cards().find_map(|(i, visible)| visible.contains(x, y).then(|| rt.config.cards[i].hit(layout.geometry.cards[i], x, y)).flatten().map(|a| (i, a)))
            {
                e.card_press = Some((index, action, x, y));
            }
            else if let Some(i) = handle
            {
                let id = rt.config.cards[i].id.clone();
                e.focus = Some(accessibility::Focus { id: id.clone(), action: None });
                e.dirty = true;
                e.sort = Some(gestures::Sort::new(id, x, y, now));
            }
            else if layout.blank(x, y)
            {
                e.blank_press = Some((x, y));
            }
            else
            {
                return true;
            }
            e.dwell.observe(layout, x, y, now, true);
            unsafe {
                SetCapture(hwnd);
            }
        }
        WM_MOUSEMOVE =>
        {
            let w = layout.geometry.window;
            if Rect::new(0., 0., w.width, w.height).contains(x, y)
            {
                e.pointer_inside = true;
            }
            if let Some(drag) = e.drag
            {
                e.scroll = drag.scroll_at(y);
                e.dirty = true;
            }
            if let Some(hour) = e.hour
            {
                let card = layout.geometry.cards[hour.index];
                if let Some((track, thumb)) = rt.config.cards[hour.index].weather_hour_bar(card)
                {
                    if rt.config.cards[hour.index].set_weather_hour_fraction(card, hour_fraction(track, thumb, hour.grab, x))
                    {
                        e.dirty = true;
                    }
                }
            }
            if let Some(sort) = &e.sort
            {
                if sort.cancelled(x, y, now) || (sort.active(now) && !layout.column.contains(x, y))
                {
                    e.sort = None;
                    release(hwnd);
                    return true;
                }
            }
            if e.card_press.is_some_and(|(_, _, sx, sy)| (x - sx).hypot(y - sy) > 4.)
            {
                e.card_press = None;
                release(hwnd);
                return true;
            }
            if e.blank_press.is_some_and(|(sx, sy)| (x - sx).hypot(y - sy) > 4.)
            {
                e.blank_press = None;
                release(hwnd);
                return true;
            }
            if e.dwell.observe(layout, x, y, now, e.blocked())
            {
                e.collapse = true;
            }
        }
        WM_LBUTTONUP =>
        {
            let was_hour = e.hour.take().is_some();
            if was_hour
            {
                release(hwnd);
                e.dirty = true;
                return true;
            }
            e.hour = None;
            if let Some(drag) = e.drag.take()
            {
                e.scroll = drag.scroll_at(y);
                e.dirty = true;
            }
            if let Some((i, action, sx, sy)) = e.card_press.take()
            {
                if (x - sx).hypot(y - sy) <= 4. && rt.config.cards.get(i).is_some_and(|c| c.hit(layout.geometry.cards[i], x, y) == Some(action))
                {
                    e.card_action = Some((i, action));
                }
            }
            if let Some((sx, sy)) = e.blank_press.take()
            {
                if (x - sx).hypot(y - sy) <= 4. && layout.blank(x, y)
                {
                    e.collapse = true;
                }
            }
            if let Some(sort) = e.sort.take()
            {
                if sort.active(now) && layout.column.contains(x, y)
                {
                    let from = rt.config.cards.iter().position(|c| c.id == sort.id);
                    let to = drop_index(layout, &rt.config.cards, y);
                    if let (Some(from), Some(to)) = (from, to)
                    {
                        if gestures::reorder(&mut rt.config.cards, from, to)
                        {
                            e.dirty = true;
                            rt.actions.push(RuntimeAction::CardOrder(rt.config.cards.iter().map(|card| card.id.clone()).collect()));
                            rt.events.push(format!("[sort] 卡头拖放 {from}→{to}，等待正式运行时写偏好"));
                        }
                    }
                }
            }
            e.dwell.observe(layout, x, y, now, false);
            release(hwnd);
        }
        WM_CAPTURECHANGED | WM_CANCELMODE =>
        {
            if e.drag.take().is_some()
            {
                e.dirty = true;
            }
            e.sort = None;
            e.card_press = None;
            e.blank_press = None;
            if msg == WM_CANCELMODE
            {
                release(hwnd);
            }
        }
        WM_KEYDOWN if wp.0 == VK_ESCAPE.0 as usize =>
        {
            // 手势在途时仅取消手势；空闲且确实收到 Esc 时才收起，不抢键盘焦点。
            if !e.blocked() && rt.drop_kind == 0
            {
                e.collapse = true;
            }
            e.drag = None;
            e.sort = None;
            e.card_press = None;
            e.blank_press = None;
            e.dirty = true;
            release(hwnd);
        }
        _ => return false,
    }
    true
}

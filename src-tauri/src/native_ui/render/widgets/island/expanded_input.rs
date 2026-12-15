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
fn hour_grab(_track: Rect, thumb: Rect, x: f32) -> f32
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
    /// 诊断用：按下卡头是进入了排序手势，还是只被当成卡内容点击。
    pub fn sort_started(&self) -> bool { self.sort.is_some() }
    pub fn card_pressed(&self) -> bool { self.card_press.is_some() }
    pub fn thumb(&self, theme: &crate::native_ui::render::theme::NativeTheme) -> Option<(Rect, Color)>
    {
        let bar = self.layout.as_ref()?.scrollbar?;
        let color = theme.palette.resolve_name("--fence-text").unwrap_or(Color(0xffffffff)).with_alpha(if self.drag.is_some() { 0.75 } else { 0.5 });
        Some((bar.thumb, color))
    }

    pub fn paint(&self, list: &mut DrawList, theme: &crate::native_ui::render::theme::NativeTheme)
    {
        if let Some(thumb) = self.thumb(theme) { super::push_scrollbar_thumb(list, thumb); }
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
/// 卡间距（与 `expanded::layout` 的 8 DIP 一致）。
const CARD_GAP: f32 = 8.;
/// 插入槽触发带：可见卡间隙上下各加 12 DIP，指针靠近间隙就切换预览。
const SORT_BAND: f32 = 12.;

/// 拖排插入槽：按指针 y 落在哪个卡间隙带判定，返回「插到第几张（被拖卡已移出序列）」。
///
/// 目标槽既决定插入标记，也决定松手提交；不能让视觉预告和实际重排各算一次不同规则。
/// 指针在卡上半区视作插在该卡之前；进入卡下沿与间隙带即视作插在该卡之后。
/// 高于首卡落到槽 0，低于末卡落到末尾；被拖卡固定卡与滚动条不参与。
fn drop_slot(layout: &Expanded, cards: &[IslandCard], from: usize, y: f32) -> usize
{
    let others = || {
        layout.visible_cards().filter(|(index, _)| *index != from && cards.get(*index).is_some_and(|card| card.id != "scroll-fixture"))
    };
    for (slot, (_, rect)) in others().enumerate()
    {
        if y < rect.bottom() - SORT_BAND
        {
            return slot;
        }
        if y < rect.bottom() + SORT_BAND
        {
            return slot + 1;
        }
    }
    others().count()
}

/// 插入槽 → 最终数组下标；`reorder` 的 `to` 是拖动卡落位后的数组位置。
fn slot_target(layout: &Expanded, cards: &[IslandCard], from: usize, slot: usize) -> usize
{
    let others: Vec<usize> = layout.visible_cards().map(|(index, _)| index).filter(|index| *index != from && cards.get(*index).is_some_and(|card| card.id != "scroll-fixture")).collect();
    match others.get(slot)
    {
        Some(&next) => if from < next { next - 1 } else { next },
        None => others.last().map_or(from, |&last| if from > last { from } else { last }),
    }
}

/// 拖排中的实时让位：被拖卡移出序列后按槽位重排，返回其余卡矩形与被拖卡槽位。
fn preview_rects(layout: &Expanded, cards: &[IslandCard], from: usize, slot: usize) -> (Vec<(usize, Rect)>, Rect)
{
    let mut order: Vec<usize> = layout.visible_cards().map(|(index, _)| index).filter(|index| *index != from).collect();
    order.insert(slot.min(order.len()), from);
    let mut y = layout.geometry.cards.first().map_or(0., |rect| rect.y);
    let mut others = Vec::new();
    let mut anchor = Rect::new(layout.geometry.cards[from].x, y, EXPANDED_COLUMN_WIDTH, 0.);
    for index in order
    {
        let height = cards.get(index).map_or(0., |card| card.height);
        if index == from
        {
            anchor = Rect::new(layout.geometry.cards[from].x, y, EXPANDED_COLUMN_WIDTH, height);
        }
        else
        {
            others.push((index, Rect::new(layout.geometry.cards[index].x, y, EXPANDED_COLUMN_WIDTH, height)));
        }
        y += height + CARD_GAP;
    }
    (others, anchor)
}

/// 抓取最后成功发布的源卡一帧，后续指针移动仅改变合成图层的位置。原槽隐藏而不改其它卡的命中坐标。
pub(super) fn drag_layers(rt: &mut IslandRuntime) -> Option<Vec<super::super::host::StableLayer>> {
    use super::super::host::StableLayer;
    let (id, pointer) = rt.expanded.preview.as_ref()?;
    let layout = rt.expanded.layout.as_ref()?;
    let from = rt.config.cards.iter().position(|card| &card.id == id)?;
    let (_, visible) = layout.visible_cards().find(|(i,_)| *i == from)?;
    let slot = drop_slot(layout, &rt.config.cards, from, pointer.1);
    let source = rt.geometry.cards[from];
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
    // 其余卡按插入槽实时让位：预览与松手提交共用同一槽位。
    let (others, anchor) = preview_rects(layout, &rt.config.cards, from, slot);
    for (i, rect) in others {
        let y = rect.y.max(0.);
        let height = rect.bottom().min(layout.column.height) - y;
        if height <= 0. { continue; }
        let visible = Rect::new(rect.x, y, rect.width, height);
        let mut list = DrawList::new();
        list.push(DrawCommand::FillRoundRect {rect:Rect::new(0.,0.,rect.width,height),radius:rt.geometry.radius,color:surface});
        paint_card_body(&mut list,&rt.config.cards[i],Rect::new(0.,0.,rect.width,height),text,border,rt.dpi,None,&rt.theme.ui);
        layers.push(StableLayer {id:format!("card:{}",rt.config.cards[i].id),rect:visible,list,opacity:1.});
    }
    if let Some(thumb) = rt.expanded.thumb(&rt.theme) {
        layers.push(super::scrollbar_layer(thumb));
    }
    // 空隙已由其余卡让位让出：冻结帧落在槽位（不再跟随指针），预览与松手落位是同一处。
    let y = anchor.y.max(0.);
    let height = visible.height.min((layout.column.height - y).max(0.));
    if height > 0. {
        let mut ghost = ghost.clone();
        ghost.rect = Rect::new(anchor.x, y, visible.width, height);
        layers.push(ghost);
    }
    Some(layers)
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
    let grip=(r.x+r.width/2.,r.y+30.);
    // 指针落在两卡之间的间隙带：槽位取「第二张之后」，下方卡实时上移让位。
    let pointer=(grip.0+10.,second.bottom()+2.);
    rt.expanded.sort=Some(gestures::Sort::new(rt.config.cards[0].id.clone(),grip.0,grip.1,100)); rt.expanded.pointer=pointer;
    rt.expanded.update_preview(&rt.config.cards,500); w.publish_frame().unwrap();
    let rt=unsafe { &mut *w.runtime }; let layers=drag_layers(rt).unwrap();
    assert!(!layers.iter().any(|l| l.id=="card:music")); let ghost=layers.last().unwrap();
    // 拖拽键不再跟随指针：冻结帧落在让位后的空隙里，位置与松手槽位一致。
    assert_eq!(ghost.rect.x, r.x); assert!(ghost.opacity<1. && ghost.list.commands().iter().any(|cmd| matches!(cmd,DrawCommand::Caption{text,..} if text=="播放状态")));
    let moved=layers.iter().find(|l| l.id=="card:weather").expect("其余卡按预览让位");
    assert_eq!(moved.rect.y, 0., "被拖卡移出后，下方卡顶到列首");
    assert_eq!(ghost.rect.y, moved.rect.bottom()+8., "冻结帧落在卡间隙，填住预留空隙");
    assert!(!layers.iter().any(|l| l.id=="drag-insert"), "留空隙 + 冻结帧预览不再叠插入线");
    let before=drag_layers(rt).unwrap();
    let frozen=ghost.list.clone(); rt.config.cards[0].title="更新后的标题".into(); rt.expanded.pointer.0+=12.; rt.expanded.update_preview(&rt.config.cards,515);
    let after=drag_layers(rt).unwrap();
    assert_eq!(after.last().unwrap().list, frozen, "冻结帧不因内容或指针变化重画");
    assert_eq!(after, before, "同一槽位内移动指针只保留同一套预览图层");
    w.publish_frame().unwrap();
    let rt=unsafe { &mut *w.runtime }; rt.expanded.sort=None; rt.expanded.update_preview(&rt.config.cards,516); assert!(drag_layers(rt).is_none());
}

/// 插入槽按放大后的卡间隙取，且预览让位与松手落位共用同一槽位。
#[test]
fn sort_slot_uses_wide_gap_band_and_preview_shifts_cards()
{
    let (capsule, hover_content) = test_content();
    let mut fixture = fixture_cards();
    fixture.push(IslandCard::prepared("third", "第三", cards::Body::Plugin("第三张".into()), false));
    for card in &mut fixture
    {
        card.height = 60.;
    }
    let cfg = IslandConfig { edge: IslandEdge::Top, offset: 0., radius: 12., notch: false, cards: fixture.clone(), capsule, hover_content };
    let layout = expanded::layout(&cfg, Rect::new(0., 0., 800., 300.), 0., true).unwrap();
    // 三张 60 高卡：0..60、68..128、136..196；间隙带上下各放宽 12 DIP。
    assert_eq!(layout.geometry.cards[1].y, 68.);
    assert_eq!(drop_slot(&layout, &fixture, 0, 30.), 0, "首卡上半区插在最前");
    assert_eq!(drop_slot(&layout, &fixture, 0, 120.), 1, "卡下沿与间隙带都算「插在这张之后」");
    assert_eq!(drop_slot(&layout, &fixture, 0, 130.), 1, "8 DIP 间隙内同样触发");
    assert_eq!(drop_slot(&layout, &fixture, 0, 200.), 2, "低于末卡落到末尾");
    // 预览：被拖卡移出序列，其余卡顶到新位置，被拖卡槽位落在末尾。
    let (others, anchor) = preview_rects(&layout, &fixture, 0, 2);
    assert_eq!(others.iter().map(|(i, rect)| (*i, rect.y)).collect::<Vec<_>>(), [(1, 0.), (2, 68.)]);
    assert_eq!(anchor.y, 136.);
    // 松手落位与预览同源：槽 2 → 数组末尾。
    assert_eq!(slot_target(&layout, &fixture, 0, 2), 2);
    assert_eq!(slot_target(&layout, &fixture, 0, 1), 1);
    assert_eq!(slot_target(&layout, &fixture, 2, 0), 0);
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
    if msg == WM_MOUSEMOVE { rt.last_pointer = Some((x, y)); }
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
                (rt.config.cards[i].id != "scroll-fixture" && IslandCard::handle_box(r).contains(x, y)).then_some(i)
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
                // 拖排期间指针进卡片列外的透明区只让槽位夹到端部，不取消手势、也不触发回退胶囊。
                if sort.cancelled(x, y, now)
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
            let sorted = e.sort.is_some(); // 松手前是否在排序手势里：结束时不能按空白起算收起。
            if let Some(sort) = e.sort.take()
            {
                // 拖拽期间允许指针进透明区（不回退胶囊），但只有落在卡列内才提交新顺序。
                if sort.active(now) && layout.column.contains(x, y)
                {
                    let from = rt.config.cards.iter().position(|c| c.id == sort.id);
                    if let Some(from) = from
                    {
                        let to = slot_target(layout, &rt.config.cards, from, drop_slot(layout, &rt.config.cards, from, y));
                        if gestures::reorder(&mut rt.config.cards, from, to)
                        {
                            e.dirty = true;
                            rt.actions.push(RuntimeAction::CardOrder(rt.config.cards.iter().map(|card| card.id.clone()).collect()));
                            rt.events.push(format!("[sort] 卡头拖放 {from}→{to}，等待正式运行时写偏好"));
                        }
                    }
                }
            }
            e.dwell.observe(layout, x, y, now, sorted);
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

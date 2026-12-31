//! 展开态终态布局。窗口用屏幕 DIP，其余矩形、指针及滚动量均为窗口局部 DIP。
use super::{CAPSULE_GAP, CompactAnchor, EXPANDED_COLUMN_WIDTH, IslandConfig, IslandEdge, IslandGeometry, IslandState, Rect, SCROLLBAR_GUTTER, TransparentMargin};

/// 绘制用未裁剪卡盒与配置逐项对应；投放/可见性检查用 `visible_cards`。
#[derive(Clone, Debug)]
pub(super) struct Expanded
{
    pub geometry: IslandGeometry,
    pub column: Rect,
    pub gutter: Rect,
    pub scroll_top: f32,
    pub max_scroll: f32,
    pub scrollbar: Option<Scrollbar>,
}

/// 固定在视口内的滚动条，不随卡片平移。
#[derive(Clone, Copy, Debug)]
pub(super) struct Scrollbar
{
    pub track: Rect,
    pub thumb: Rect,
}

/// 工作区由宿主取得，卡高来自当前折叠/展开内容实测，切态尚未稳定时不出条。
pub(super) fn layout(config: &IslandConfig, work: Rect, scroll_top: f32, settled: bool) -> Result<Expanded, String>
{
    let width = EXPANDED_COLUMN_WIDTH + SCROLLBAR_GUTTER;
    if work.width < width || work.height <= 0. || ![work.x, work.y, work.width, work.height, config.offset, config.radius, scroll_top].into_iter().all(f32::is_finite)
    {
        return Err("展开浮岛工作区或定位值无效".into());
    }
    if config.cards.is_empty() || config.cards.iter().any(|card| !card.height.is_finite() || card.height <= 0.)
    {
        return Err("展开浮岛缺少有效的实测卡高".into());
    }
    let gap = if config.notch { 0. } else { CAPSULE_GAP };
    let max_x = work.width - width;
    let x = match config.edge
    {
        IslandEdge::Left => gap.min(max_x),
        IslandEdge::Right => (max_x - gap).max(0.),
        // 居中对齐卡本体；右手槽只参与边界夹取。
        _ => ((work.width - EXPANDED_COLUMN_WIDTH) / 2. + config.offset).clamp(0., max_x),
    };
    let column = Rect::new(x, 0., width, work.height);
    let right = config.edge == IslandEdge::Right;
    let gutter = Rect::new(if right { x } else { x + EXPANDED_COLUMN_WIDTH }, 0., SCROLLBAR_GUTTER, work.height);
    let card_x = if right { gutter.right() } else { x };
    let stack = config.cards.iter().map(|card| card.height).sum::<f32>() + 8. * (config.cards.len() - 1) as f32;
    let height = stack + if config.edge == IslandEdge::Bottom { CAPSULE_GAP } else { 0. };
    if !height.is_finite()
    {
        return Err("展开浮岛卡列总高度无效".into());
    }
    let spare = (work.height - height).max(0.);
    let max_scroll = (height - work.height).max(0.);
    let scroll_top = scroll_top.clamp(0., max_scroll);
    // 上下侧沿用原规则；左右侧让可见列跟随当前 hover 位置，并在工作区内避让。
    let mut y = match config.edge
    {
        IslandEdge::Bottom => spare,
        IslandEdge::Top => 0.,
        _ => side_column_top(config, work, spare, height),
    } - scroll_top;
    let cards = config
        .cards
        .iter()
        .map(|card| {
            let rect = Rect::new(card_x, y, EXPANDED_COLUMN_WIDTH, card.height);
            y += card.height + 8.;
            rect
        })
        .collect();
    let scrollbar = (settled && max_scroll > 0. && work.height > 8.).then(|| {
        let track = Rect::new(if right { x } else { gutter.x + 4. }, 4., 12., work.height - 8.);
        let h = (track.height * (work.height / height)).max(24.).min(track.height);
        let thumb = Rect::new(track.x + 3., track.y + (track.height - h) * (scroll_top / max_scroll), 6., h);
        Scrollbar { track, thumb }
    });
    Ok(Expanded { geometry: IslandGeometry { state: IslandState::Expanded, window: work, cards, radius: config.radius, overhang: 0., compact_anchor: CompactAnchor::Top }, column, gutter, scroll_top, max_scroll, scrollbar })
}

/// 左右侧展开列跟随的 hover 屏幕高度：向下生长取卡片顶边；向上生长取稳定在底部的锚点行顶边。
fn side_hover_follow_y(config: &IslandConfig, work: Rect) -> Option<f32>
{
    let geometry = super::geometry(config, IslandState::Compact, work).ok()?;
    let card = *geometry.cards.first()?;
    let local = match geometry.compact_anchor
    {
        CompactAnchor::Top => geometry.window.y + card.y,
        CompactAnchor::Bottom => geometry.window.y + card.y + card.height - 12. - 28.,
    };
    Some(local - work.y)
}

/// 左右侧展开列的首选起始位置：跟随当前 hover 的稳定锚点边；不足时夹在工作区内。
fn side_column_top(config: &IslandConfig, work: Rect, spare: f32, stack: f32) -> f32
{
    let followed = side_hover_follow_y(config, work);
    let followed = followed.unwrap_or(spare / 2.);
    if stack > work.height
    {
        // 溢出时布局随后统一减 scroll_top；滚动量由 initial_scroll 按当前 hover 高度选卡。
        0.
    }
    else
    {
        followed.clamp(0., spare.max(0.))
    }
}

/// 左右侧首次展开的滚动量：内容不溢出时从跟随位置开始；溢出时选一张卡停在当前 hover 的高度。
/// 上下侧保持从顶部开始，返回 0。
pub(super) fn initial_scroll(config: &IslandConfig, work: Rect) -> f32
{
    if !config.edge.horizontal() || config.cards.is_empty()
    {
        return 0.;
    }
    let stack = config.cards.iter().map(|card| card.height).sum::<f32>() + 8. * (config.cards.len() - 1) as f32;
    let max_scroll = (stack - work.height).max(0.);
    if max_scroll <= 0.
    {
        return 0.;
    }
    let followed = side_hover_follow_y(config, work).unwrap_or(work.height / 2.);
    let mut offset = 0.;
    let mut best_error = f32::INFINITY;
    let mut best = 0.;
    for card in &config.cards
    {
        let wanted = followed.clamp(0., (work.height - card.height).max(0.));
        let scroll = (offset - wanted).clamp(0., max_scroll);
        let error = ((offset - scroll) - wanted).abs();
        if error < best_error
        {
            best_error = error;
            best = scroll;
        }
        offset += card.height + 8.;
    }
    best
}
/// 按“首次跟随”滚动量定一个展开布局；纯几何与运行入口共用。
pub(super) fn layout_follow(config: &IslandConfig, work: Rect) -> Result<Expanded, String>
{
    layout(config, work, initial_scroll(config, work), true)
}

impl Expanded
{
    /// 保留配置下标，不把向上卷出的卡误配给第一张仍可见的卡。
    pub fn visible_cards(&self) -> impl Iterator<Item = (usize, Rect)> + '_
    {
        self.geometry.cards.iter().enumerate().filter_map(|(index, rect)| {
            let y = rect.y.max(0.);
            let height = rect.bottom().min(self.column.height) - y;
            (height > 0.).then(|| (index, Rect::new(rect.x, y, rect.width, height)))
        })
    }

    /// 透明退回区与视觉几何同源：列外整列，加上列内卡列上下端的空白。
    ///
    /// 滚动条槽、卡本体与 `8 DIP` 卡间隙仍受保护；卡列上下端各留半个间隙的量，
    /// 指针从卡移出到列端空白即算离开，不再把整列高度当作可停留区。
    pub fn blank(&self, x: f32, y: f32) -> bool
    {
        let window = self.geometry.window;
        if !Rect::new(0., 0., window.width, window.height).contains(x, y)
        {
            return false;
        }
        if !self.column.contains(x, y)
        {
            return true;
        }
        if self.gutter.contains(x, y)
        {
            return false;
        }
        let (mut top, mut bottom) = (f32::INFINITY, f32::NEG_INFINITY);
        for (_, rect) in self.visible_cards()
        {
            top = top.min(rect.y);
            bottom = bottom.max(rect.bottom());
        }
        !top.is_finite() || !bottom.is_finite() || y < top - 4. || y >= bottom + 4.
    }

    /// 点轨道先定位至指针中心；点滑块保持抓取点。调用者负责主键、指针 ID 和捕获生命周期。
    pub fn begin_drag(&self, x: f32, y: f32) -> Option<ScrollDrag>
    {
        let bar = self.scrollbar?;
        if !bar.track.contains(x, y)
        {
            return None;
        }
        let travel = bar.track.height - bar.thumb.height;
        let ratio = if travel > 0. { self.max_scroll / travel } else { 0. };
        let top = if ratio > 0. && !bar.thumb.contains(x, y)
        {
            ((y - bar.track.y - bar.thumb.height / 2.) * ratio).clamp(0., self.max_scroll)
        }
        else
        {
            self.scroll_top
        };
        Some(ScrollDrag { y, top, ratio, max: self.max_scroll })
    }
}

/// 拖动使用按下时的量程；以返回值重新布局会再按最新内容高夹取。
#[derive(Clone, Copy, Debug)]
pub(super) struct ScrollDrag
{
    y: f32,
    top: f32,
    ratio: f32,
    max: f32,
}
impl ScrollDrag
{
    pub fn scroll_at(&self, y: f32) -> f32 { (self.top + (y - self.y) * self.ratio).clamp(0., self.max) }
}

/// 展开透明区退回到点判定：停在列外或卡列上下空白满 120ms 回落；受保护区与卡片取消计时。
#[derive(Clone, Debug, Default)]
pub(super) struct Dwell
{
    margin: TransparentMargin,
}
impl Dwell
{
    /// 在移入、移出、定时到点及操作开始/结束时，用最新布局和位置复核。
    /// blocked 包括排序按下待长按、已拖卡、拖滚动条与其他在途操作，适用于所有指针。
    ///
    /// 不再要求「先经过卡片才计时」：窗口会在指针下改变尺寸，只靠首次空白样本判断会让回退概率性失效。
    pub fn observe(&mut self, layout: &Expanded, x: f32, y: f32, now: u64, blocked: bool) -> bool
    {
        if blocked
        {
            self.margin.observe(now, true);
        }
        else if layout.blank(x, y)
        {
            if self.margin.observe(now, false) == Some(true)
            {
                return true;
            }
        }
        else
        {
            // 卡片、卡间隙与滚动条槽都受保护：取消计时，回到空白重新起算。
            self.margin.observe(now, true);
        }
        false
    }
}

#[cfg(test)]
mod tests
{
    use super::super::{fixture_cards, test_content};
    use super::*;

    fn config(edge: IslandEdge) -> IslandConfig
    {
        let (capsule, hover_content) = test_content();
        let mut cards = fixture_cards();
        cards[0].height = 70.;
        cards[1].height = 90.;
        IslandConfig { edge, offset: 50., radius: 12., notch: false, cards, capsule, hover_content }
    }

    #[test]
    fn four_edges_keep_work_window_and_order()
    {
        let work = Rect::new(-800., 37., 800., 300.);
        // 左右侧短内容从当前 hover 的固定顶边跟随（Music 夹具的跟随位置压到 spare=132 上限），不再垂直居中到 66。
        for (edge, card_x, y, gutter_x) in [(IslandEdge::Top, 250., 0., 650.), (IslandEdge::Bottom, 250., 126., 650.), (IslandEdge::Left, 6., 132., 406.), (IslandEdge::Right, 394., 132., 378.)]
        {
            let mut cfg = config(edge);
            cfg.cards.reverse();
            let e = layout(&cfg, work, 50., true).unwrap();
            assert_eq!(e.geometry.window, work);
            assert_eq!(e.geometry.cards, [Rect::new(card_x, y, 400., 90.), Rect::new(card_x, y + 98., 400., 70.)]);
            assert_eq!(e.gutter, Rect::new(gutter_x, 0., 16., 300.));
            assert!(e.scrollbar.is_none());
            assert!(!e.blank(gutter_x + 8., 299.));
        }
        let mut cfg = config(IslandEdge::Top);
        cfg.offset = 500.;
        assert_eq!(layout(&cfg, work, 0., false).unwrap().column.right(), work.width);
        cfg.edge = IslandEdge::Right;
        cfg.notch = true;
        assert_eq!(layout(&cfg, work, 0., false).unwrap().geometry.cards[0].right(), work.width);
    }

    #[test]
    fn overflow_thumb_drag_reaches_last_card_without_reindexing()
    {
        let cfg = config(IslandEdge::Bottom);
        let work = Rect::new(30., 50., 800., 80.);
        let start = layout(&cfg, work, 0., true).unwrap();
        assert_eq!(start.geometry.cards[0].y, 0.);
        let bar = start.scrollbar.unwrap();
        let drag = start.begin_drag(bar.thumb.x + 1., bar.thumb.y + 2.).unwrap();
        assert_eq!(drag.scroll_at(bar.thumb.y + 2.), 0.);
        let end = layout(&cfg, work, drag.scroll_at(800.), true).unwrap();
        assert_eq!(end.geometry.window, work);
        assert_eq!(end.scroll_top, 94.);
        assert_eq!(end.visible_cards().collect::<Vec<_>>(), [(1, Rect::new(250., 0., 400., 74.))]);
        let bar = end.scrollbar.unwrap();
        assert!((bar.thumb.bottom() - bar.track.bottom()).abs() < 0.001);
        assert_eq!(end.begin_drag(bar.track.x, bar.track.y).unwrap().scroll_at(bar.track.y), 0.);
    }

    #[test]
    fn blank_covers_column_space_outside_the_card_stack()
    {
        let e = layout(&config(IslandEdge::Top), Rect::new(0., 0., 800., 300.), 0., true).unwrap();
        // 卡列 0..70 与 78..168：卡本体与卡间隙受保护，卡列下方整片是透明退回区。
        assert!(!e.blank(300., 35.) && !e.blank(300., 74.) && !e.blank(300., 120.));
        assert!(e.blank(300., 200.) && e.blank(300., 299.));
        // 列外透明列与滚动条槽维持原判定。
        assert!(e.blank(10., 10.) && !e.blank(658., 200.));
        // 贴底时卡列上方同样是透明退回区。
        let bottom = layout(&config(IslandEdge::Bottom), Rect::new(0., 0., 800., 300.), 0., true).unwrap();
        assert!(bottom.blank(300., 10.) && !bottom.blank(300., 200.));
    }

    #[test]
    fn dwell_requires_blank_for_120ms_and_cancels_on_protected()
    {
        let e = layout(&config(IslandEdge::Top), Rect::new(0., 0., 800., 300.), 0., true).unwrap();
        let mut d = Dwell::default();
        let mut sample = |x, y, t, blocked| d.observe(&e, x, y, t, blocked);
        // 首次空白即起算：119ms 不回落、120ms 回落（不再要求先经过卡片）。
        assert!(!sample(10., 25., 0, false) && !sample(10., 25., 119, false) && sample(10., 25., 120, false));
        // 卡片、卡间隙与滚动条槽都取消计时；回到空白从零重新起算。
        assert!(!sample(300., 35., 200, false) && !sample(10., 25., 210, false) && !sample(10., 25., 329, false) && sample(10., 25., 330, false));
        assert!(!sample(651., 25., 340, false) && !sample(10., 25., 350, false));
        // 操作在途（排序、拖滚动条、第二指针）即使到点也不回落；释放后在空白重新计时。
        assert!(!sample(10., 25., 400, true) && !sample(10., 25., 900, true) && !sample(10., 25., 910, false) && !sample(10., 25., 1029, false) && sample(10., 25., 1030, false));
        // 列内卡列下方同样是透明退回区。
        assert!(!sample(300., 200., 1100, false) && !sample(300., 200., 1219, false) && sample(300., 200., 1220, false));
    }
}

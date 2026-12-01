//! 展开态终态布局。窗口用屏幕 DIP，其余矩形、指针及滚动量均为窗口局部 DIP。
use super::{CAPSULE_GAP, EXPANDED_COLUMN_WIDTH, IslandConfig, IslandEdge, IslandGeometry, IslandState, Rect, SCROLLBAR_GUTTER, TransparentMargin, outline_contains};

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
    // 左右边的列占满工作区高度，没有沿边偏移余量；短内容在列内安全居中。
    let mut y = match config.edge
    {
        IslandEdge::Bottom => spare,
        IslandEdge::Top => 0.,
        _ => spare / 2.,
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
    Ok(Expanded { geometry: IslandGeometry { state: IslandState::Expanded, window: work, cards, radius: config.radius, overhang: 0. }, column, gutter, scroll_top, max_scroll, scrollbar })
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

    /// 仅窗口内且列外是透明退回区；未出条的空槽、卡间隙与列端留白均受保护。
    pub fn blank(&self, x: f32, y: f32) -> bool
    {
        let window = self.geometry.window;
        Rect::new(0., 0., window.width, window.height).contains(x, y) && !self.column.contains(x, y)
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

/// 展开只从卡片进入透明列后计时；沿用岛已有的连续 120ms 计时器。
#[derive(Clone, Debug, Default)]
pub(super) struct Dwell
{
    armed: bool,
    margin: TransparentMargin,
}
impl Dwell
{
    /// 在移入、移出、定时到点及操作开始/结束时，用最新布局和位置复核。
    /// blocked 包括排序按下待长按、已拖卡、拖滚动条与其他在途操作，适用于所有指针。
    pub fn observe(&mut self, layout: &Expanded, x: f32, y: f32, now: u64, blocked: bool) -> bool
    {
        if blocked
        {
            self.margin.observe(now, true);
            // 排序起于卡片；第二指针只取消旧期限，不消费卡片来源。释放落在空白时从零计时。
        }
        else if layout.blank(x, y)
        {
            if self.armed && self.margin.observe(now, false) == Some(true)
            {
                self.armed = false;
                return true;
            }
        }
        else
        {
            let pending = self.margin.polling();
            self.margin.observe(now, true);
            let on_card = layout.column.contains(x, y) && layout.geometry.cards.iter().any(|rect| outline_contains(&[(*rect, layout.geometry.radius.min(rect.width / 2.).min(rect.height / 2.))], x, y));
            self.armed = on_card || (layout.column.contains(x, y) && self.armed && !pending);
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
        for (edge, card_x, y, gutter_x) in [(IslandEdge::Top, 250., 0., 650.), (IslandEdge::Bottom, 250., 126., 650.), (IslandEdge::Left, 6., 66., 406.), (IslandEdge::Right, 394., 66., 378.)]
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
    fn dwell_requires_card_then_blank_and_cancels_on_return_or_sort()
    {
        let e = layout(&config(IslandEdge::Top), Rect::new(0., 0., 800., 300.), 0., true).unwrap();
        let mut d = Dwell::default();
        let mut sample = |x, t, sorting| d.observe(&e, x, 25., t, sorting);
        assert!(!sample(10., 0, false) && !sample(10., 120, false));
        assert!(!sample(300., 130, false) && !sample(10., 140, false));
        assert!(!sample(651., 259, false) && !sample(10., 500, false)); // 未出条的槽取消计时，不当作卡片重新武装。
        assert!(!sample(300., 510, false) && !sample(10., 520, false));
        assert!(!sample(10., 640, true) && !sample(20., 1040, true)); // 第二指针与到点同时出现仍不退回。
        assert!(!sample(10., 1050, false) && !sample(20., 1169, false)); // 排序释放在空白，旧期限作废。
        assert!(!sample(300., 1170, false) && !sample(10., 1180, false)); // 卡片返回取消。
        assert!(!sample(20., 1299, false) && sample(25., 1300, false));
    }
}

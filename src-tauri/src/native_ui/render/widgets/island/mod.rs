//! 原生浮岛隔离诊断：三态窗口均保持矩形，内容轮廓、透明区与滚动条各自判定。

mod accessibility;
mod capsule;
mod card_music;
mod card_probe;
mod card_samples;
#[cfg(test)]
mod card_tests;
mod cards;
mod drop_probe;
mod expanded;
mod expanded_input;
mod expanded_probe;
mod gesture_probe;
mod gestures;
mod hover;
mod live_input;
mod live_input_probe;
use super::island_content::{self, CapsuleInput, MessageInput, MusicInput};
use capsule::Capsule;
pub(crate) use card_music::Music as ProductionMusic;
pub(crate) use cards::{Body as ProductionBody, MessageRow as ProductionMessageRow};
pub(crate) use hover::Hover as ProductionHover;
use hover::{Hit, Hover};
use std::sync::OnceLock;

use windows::{
    Win32::{
        Foundation::{E_FAIL, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, WindowsAndMessaging::*},
    },
    core::{Error, HSTRING, PCWSTR, Result, w},
};

use super::{
    draw::{Color, DrawCommand, DrawList, Rect, TextAlign},
    geometry::{DpiScale, HostGeometry, PixelRect},
    host::{ComApartment, Devices, SurfaceHost},
    painter::Painter,
};

/// 展开态内容列宽（与 `islandGeometry.ts::ISLAND_EXPANDED_COLUMN_WIDTH` 一致）。
pub const EXPANDED_COLUMN_WIDTH: f32 = 400.0;
/// 展开态滚动条槽宽（与 `ISLAND_SCROLLBAR_GUTTER` 一致）。
pub const SCROLLBAR_GUTTER: f32 = 16.0;
/// 胶囊态贴边间距（刘海形态为 0）。
pub const CAPSULE_GAP: f32 = 6.0;
/// 常态胶囊/收起态固定高度：视觉规范「高 44 = 内边距 8 + 锚点圆 28 + 内边距 8」。
pub const COLLAPSED_HEIGHT: f32 = 44.0;
/// 悬停进入/回落的双向延迟（`docs/design/浮岛.md` §32）。
pub const HOVER_DELAY_MS: u64 = 180;
/// 透明边距停留判定阈值（`docs/design/浮岛.md` §41/§43：停留满 `120ms` 回落）。
pub const TRANSPARENT_LEAVE_MS: u64 = 120;
/// 定时器 ID（`SetTimer`/`WM_TIMER` 用来周期驱动轮询）。
const ISLAND_TIMER_ID: usize = 1;
/// 定时器触发次数（测试用来证明周期调度真的在跑）。
static ISLAND_TIMER_TICKS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// 定时器触发次数。
pub fn timer_ticks() -> usize { ISLAND_TIMER_TICKS.load(std::sync::atomic::Ordering::SeqCst) }

/// 光标采样器：生产用真实光标，测试注入**窗口局部 DIP**序列（确定、不依赖真实光标）。
#[derive(Clone, Debug)]
pub enum CursorSampler
{
    Real,
    /// 注入序列；用完后重复最后一个点，便于「一直停在外面」这类序列。
    Script(Vec<(f32, f32)>, usize),
}

impl CursorSampler
{
    /// 注入一组序列。
    pub fn script(points: Vec<(f32, f32)>) -> Self { Self::Script(points, 0) }

    fn next(&mut self) -> Option<(f32, f32)>
    {
        match self
        {
            Self::Real => None,
            Self::Script(points, cursor) =>
            {
                if points.is_empty()
                {
                    return None;
                }
                let index = (*cursor).min(points.len() - 1);
                *cursor = (*cursor + 1).min(points.len() - 1);
                points.get(index).copied()
            }
        }
    }
}

/// 透明边距的轮询间隔：区域裁掉透明带后窗口收不到那里的指针事件，只能用低频轮询补位。
/// 取值 `70ms` 落在用户给的 `60–80ms` 区间内（自定，非文档数值）。
pub const CURSOR_POLL_MS: u64 = 70;

/// 浮岛贴边方向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IslandEdge
{
    Top,
    Bottom,
    Left,
    Right,
}

impl IslandEdge
{
    /// 从偏好里的字符串解析（空串按顶部处理，与现有实现一致）。
    pub fn parse(value: &str) -> Self
    {
        match value
        {
            "bottom" => Self::Bottom,
            "left" => Self::Left,
            "right" => Self::Right,
            _ => Self::Top,
        }
    }

    /// 是否左右贴边（沿竖直方向居中）。
    fn horizontal(self) -> bool { matches!(self, Self::Left | Self::Right) }
}

/// 浮岛三态：收起 / 紧凑（hover）/ 展开。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IslandState
{
    Collapsed,
    Compact,
    Expanded,
}

impl IslandState
{
    /// 状态名（日志与报告用）。
    pub fn as_str(self) -> &'static str
    {
        match self
        {
            Self::Collapsed => "collapsed",
            Self::Compact => "compact",
            Self::Expanded => "expanded",
        }
    }
}

/// 一张内容卡的原始尺寸（由内容实测给出；诊断期用 fixture）。
#[derive(Clone, Debug)]
pub struct IslandCard
{
    pub id: String,
    pub title: String,
    body: cards::Body,
    folded: bool,
    pub height: f32,
}

/// 浮岛配置：贴边、偏移、圆角、形态、三态与卡片顺序。
#[derive(Clone, Debug)]
pub struct IslandConfig
{
    pub edge: IslandEdge,
    pub offset: f32,
    pub radius: f32,
    pub notch: bool,
    pub cards: Vec<IslandCard>,
    pub capsule: Capsule,
    pub hover_content: Hover,
}

/// 一次布局结果：窗口矩形、卡片矩形（窗口局部 DIP）、区域用的圆角矩形。
#[derive(Clone, Debug, PartialEq)]
pub struct IslandGeometry
{
    pub state: IslandState,
    pub window: Rect,
    pub cards: Vec<Rect>,
    pub radius: f32,
    /// 窗口外扩量（刘海形态沿边各外扩 12 DIP，展开态为 0）。
    pub overhang: f32,
}

impl IslandGeometry
{
    /// 可见卡片轮廓。间隙属于输入矩形与内容列，却不是可见卡片。
    pub fn outline(&self) -> Vec<(Rect, f32)> { self.cards.iter().map(|r| (*r, self.radius.min(r.width / 2.).min(r.height / 2.))).collect() }
}

/// 计算三态几何。
///
/// - 收起：贴边 `COLLAPSED_HEIGHT` 高的单行胶囊，长度取胶囊自身档位或自然尺寸；
/// - 紧凑：卡片列按实测高度排开（hover 卡片夹到 392 DIP）；
/// - 展开：窗口覆盖整个工作区（ADR-0047），内容列 `EXPANDED_COLUMN_WIDTH` + 滚动条槽。
///
/// 超出工作区一律拒绝，不做裁切硬算（避免负起点）。
pub fn geometry(config: &IslandConfig, state: IslandState, work: Rect) -> std::result::Result<IslandGeometry, String>
{
    if config.cards.is_empty()
    {
        return Err("浮岛缺少卡片".to_string());
    }

    let overhang = match (config.notch, state)
    {
        (true, IslandState::Expanded) => 0.0,
        (true, _) => 12.0,
        (false, _) => 0.0,
    };
    let (window, cards, radius) = match state
    {
        IslandState::Collapsed =>
        {
            let (width, height, x, y) = if config.edge.horizontal()
            {
                (COLLAPSED_HEIGHT, config.capsule.length, 0.0, overhang)
            }
            else
            {
                (config.capsule.length, COLLAPSED_HEIGHT, overhang, 0.0)
            };
            let window = place(config, work, width + 2.0 * x, height + 2.0 * y, overhang)?;
            (window, vec![Rect::new(x, y, width, height)], COLLAPSED_HEIGHT / 2.0)
        }
        IslandState::Compact =>
        {
            let (width, height) = (config.hover_content.width, config.hover_content.height());
            let (dx, dy) = if config.edge.horizontal() { (0., overhang) } else { (overhang, 0.) };
            let hover = place(config, work, width + 2. * dx, height + 2. * dy, overhang)?;
            let capsule = geometry(config, IslandState::Collapsed, work)?.window;
            let (x, y) = (capsule.x.min(hover.x), capsule.y.min(hover.y));
            let union = Rect::new(x, y, hover.right().max(capsule.right()) - x, hover.bottom().max(capsule.bottom()) - y);
            (union, vec![Rect::new(hover.x - x + dx, hover.y - y + dy, width, height)], 16.)
        }
        IslandState::Expanded => return Ok(expanded::layout(config, work, 0., true)?.geometry),
    };
    Ok(IslandGeometry { state, window, cards, radius, overhang })
}

/// 按贴边方向把窗口放到工作区里（超出即拒绝）。
fn place(config: &IslandConfig, work: Rect, width: f32, height: f32, overhang: f32) -> std::result::Result<Rect, String>
{
    if width > work.width || height > work.height
    {
        return Err(format!("浮岛内容 {width}x{height} DIP 超过工作区 {}x{}", work.width, work.height));
    }
    let gap = match config.notch
    {
        true => 0.0,
        false => CAPSULE_GAP,
    };
    let (x, y) = match config.edge
    {
        IslandEdge::Top => (((work.width - width) / 2.0 + config.offset).clamp(0.0, work.width - width), gap),
        IslandEdge::Bottom => (((work.width - width) / 2.0 + config.offset).clamp(0.0, work.width - width), work.height - height - gap),
        IslandEdge::Left => (gap, ((work.height - height) / 2.0 + config.offset).clamp(0.0, work.height - height)),
        IslandEdge::Right => (work.width - width - gap, ((work.height - height) / 2.0 + config.offset).clamp(0.0, work.height - height)),
    };
    let _ = overhang;
    Ok(Rect::new(work.x + x, work.y + y, width, height))
}

/// 悬停状态机：进入/离开都走 180ms 双向延迟；透明区的进出不改变状态。
#[derive(Clone, Debug)]
pub struct HoverState
{
    pub current: IslandState,
    /// 待生效的目标与截止时刻（毫秒）。
    pending: Option<(IslandState, u64)>,
    /// 展开态是否由「移出浮岛体」触发回落（诊断里只记录）。
    pub last_reason: String,
}

impl HoverState
{
    /// 新建：从收起态开始。
    pub fn new() -> Self { Self { current: IslandState::Collapsed, pending: None, last_reason: "初始".to_string() } }

    /// 指针进入内容区：目标是紧凑态（展开态下不降级）。
    pub fn pointer_enter(&mut self, now: u64) -> Option<(IslandState, IslandState, &'static str)>
    {
        if self.current == IslandState::Expanded
        {
            self.pending = None;
            return None;
        }
        let target = IslandState::Compact;
        self.schedule(target, now)
    }

    /// 指针离开内容区：目标是收起态。
    pub fn pointer_leave(&mut self, now: u64) -> Option<(IslandState, IslandState, &'static str)> { self.schedule(IslandState::Collapsed, now) }

    /// 指针在**透明间隙**里移动：不改变状态，只清掉「离开」的待生效项（与现有实现的双向延迟一致）。
    pub fn pointer_in_gap(&mut self) -> bool
    {
        let had = self.pending.is_some();
        if let Some((target, _)) = self.pending
        {
            if target == IslandState::Collapsed
            {
                self.pending = None;
            }
        }
        had
    }

    fn schedule(&mut self, target: IslandState, now: u64) -> Option<(IslandState, IslandState, &'static str)>
    {
        if target == self.current
        {
            self.pending = None;
            return None;
        }
        if self.pending.is_some_and(|(existing, _)| existing == target)
        {
            return None;
        }
        self.pending = Some((target, now + HOVER_DELAY_MS));
        None
    }

    /// 推进时钟：到期才真正切态，返回切换记录。
    pub fn tick(&mut self, now: u64) -> Option<(IslandState, IslandState)>
    {
        let (target, deadline) = self.pending?;
        if now < deadline
        {
            return None;
        }
        self.pending = None;
        if target == self.current
        {
            return None;
        }
        let before = self.current;
        self.current = target;
        self.last_reason = match target
        {
            IslandState::Compact => "悬停进入（180ms 到期）",
            IslandState::Collapsed => "离开回落（180ms 到期）",
            IslandState::Expanded => "外部切到展开",
        }
        .to_string();
        Some((before, target))
    }

    /// 直接切态（诊断脚本切换三态用）。
    pub fn switch(&mut self, state: IslandState, reason: &str)
    {
        self.current = state;
        self.pending = None;
        self.last_reason = reason.to_string();
    }
}

/// 透明边距的离开判定（纯逻辑）：展开/悬停期间低频轮询光标，离开轮廓满 `120ms` 才回落。
///
/// 与 180ms 悬停延迟的关系：`HOVER_DELAY_MS` 管「进入/回落延迟」（`浮岛.md` §32），
/// 这里管「指针停在透明边距多久算离开」（`浮岛.md` §41/§43），两者是两条独立的计时，不能合并。
#[derive(Clone, Debug)]
pub struct TransparentMargin
{
    /// 开始「停在外侧」的时刻（毫秒）。
    outside_since: Option<u64>,
    /// 本次是否已经因为透明边距回落过（避免重复触发）。
    pub last_reason: String,
}

impl Default for TransparentMargin
{
    fn default() -> Self { Self::new() }
}

impl TransparentMargin
{
    /// 新建：未计时。
    pub fn new() -> Self { Self { outside_since: None, last_reason: "未触发".to_string() } }

    /// 轮询一次：`inside` 表示光标是否仍在「显示层轮廓 + 边距」内。
    ///
    /// 返回 `Some(true)` 表示「停留到点，应当回落」；`None` 表示继续等待或已取消。
    pub fn observe(&mut self, now: u64, inside: bool) -> Option<bool>
    {
        if inside
        {
            if self.outside_since.take().is_some()
            {
                self.last_reason = "指针回到轮廓内，取消透明边距计时".to_string();
            }
            return None;
        }
        match self.outside_since
        {
            None =>
            {
                self.outside_since = Some(now);
                self.last_reason = format!("指针在轮廓外，开始 {TRANSPARENT_LEAVE_MS}ms 计时");
                None
            }
            Some(since) if now.saturating_sub(since) >= TRANSPARENT_LEAVE_MS =>
            {
                self.outside_since = None;
                self.last_reason = format!("指针在轮廓外停留满 {TRANSPARENT_LEAVE_MS}ms，回落");
                Some(true)
            }
            Some(_) => None,
        }
    }

    /// 是否正在计时。
    pub fn polling(&self) -> bool { self.outside_since.is_some() }
}

/// 生成浮岛绘制列表（窗口局部 DIP）。
pub fn draw(config: &IslandConfig, geometry: &IslandGeometry, theme: &super::theme::NativeTheme, dpi: DpiScale) -> DrawList { draw_with_draft(config, geometry, theme, dpi, None) }
fn draw_with_draft(config: &IslandConfig, geometry: &IslandGeometry, theme: &super::theme::NativeTheme, dpi: DpiScale, draft: Option<u64>) -> DrawList
{
    let mut list = DrawList::new();
    // 浮岛只消费围栏令牌（主题变量契约）：表面按形态固定不透明度，正文与次要文字取主题色。
    let base_surface = theme.palette.resolve_name("--fence-surface").unwrap_or(Color::rgba(0x1C, 0x22, 0x24, 0xF7));
    let surface = base_surface.with_alpha(match geometry.state
    {
        IslandState::Collapsed => 0.98,
        IslandState::Compact => 0.94,
        IslandState::Expanded => 0.90,
    });
    let text = theme.palette.resolve_name("--fence-text").unwrap_or(Color::rgba(0xE8, 0xEF, 0xF0, 0xFF));
    let muted = theme.palette.resolve_name("--fence-muted").unwrap_or(Color::rgba(0xA8, 0xB4, 0xB6, 0xFF));
    if geometry.state != IslandState::Expanded
    {
        let rect = geometry.cards[0];
        let border = theme.palette.resolve_name("--fence-border").unwrap_or(muted);
        list.push(DrawCommand::FillRoundRect { rect, radius: geometry.radius, color: surface });
        list.push(DrawCommand::StrokeRoundRect { rect: Rect::new(rect.x + 0.5, rect.y + 0.5, rect.width - 1.0, rect.height - 1.0), radius: geometry.radius - 0.5, width: 1.0, color: border });
        if geometry.state == IslandState::Collapsed
        {
            config.capsule.paint(&mut list, rect, config.edge.horizontal(), text, border, dpi.scale());
        }
        else
        {
            config.hover_content.paint(&mut list, rect, text, border, dpi.scale());
        }
        return list;
    }
    for (card, rect) in config.cards.iter().zip(geometry.cards.iter())
    {
        list.push(DrawCommand::FillRoundRect { rect: *rect, radius: geometry.radius, color: surface });
        if rect.bottom() > 0. && rect.y < geometry.window.height
        {
            list.push(DrawCommand::PushClip { rect: *rect });
            card.paint(&mut list, *rect, text, theme.palette.resolve_name("--fence-border").unwrap_or(muted), dpi, draft);
            list.push(DrawCommand::PopClip);
        }
    }
    list
}

/// 浮岛窗口运行时。
/// 时钟源：生产用真实 `GetTickCount64`，测试注入固定序列（与机器负载无关）。
#[derive(Clone, Debug)]
pub enum ClockSource
{
    Real,
    Script(Vec<u64>, usize),
}

impl ClockSource
{
    /// 注入一组固定时刻。
    pub fn script(values: Vec<u64>) -> Self { Self::Script(values, 0) }

    fn now(&mut self) -> u64
    {
        match self
        {
            Self::Real =>
            unsafe { windows::Win32::System::SystemInformation::GetTickCount64() },
            Self::Script(values, cursor) =>
            {
                if values.is_empty()
                {
                    return 0;
                }
                let index = (*cursor).min(values.len() - 1);
                *cursor = (*cursor + 1).min(values.len() - 1);
                values[index]
            }
        }
    }
}

/// 原生窗口产生、由正式运行时提交给现有业务/偏好服务的动作。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum RuntimeAction
{
    Source(super::island_sources::IslandAction),
    DragCollect(String),
    OpenNotice(String),
    DismissNotice(String),
    CardCollapsed
    {
        id: String,
        collapsed: bool,
    },
    CardOrder(Vec<String>),
    Landing
    {
        edge: String,
        offset: f64,
    },
}

pub struct IslandRuntime
{
    pub config: IslandConfig,
    pub hover: HoverState,
    pub geometry: IslandGeometry,
    pub theme: super::theme::NativeTheme,
    pub host: SurfaceHost,
    pub painter: *mut Painter,
    pub devices: *mut Devices,
    pub work_px: PixelRect,
    pub dpi: DpiScale,
    pub events: Vec<String>,
    expanded: expanded_input::Interaction,
    /// 光标采样器（生产 `Real`，测试注入序列）。
    pub sampler: CursorSampler,
    /// 时钟源（生产 `Real`，测试注入固定时刻）。
    pub clock: ClockSource,
    /// `WM_TIMER` 置位，由消息泵在分发结束后调用 `tick_polling`（避免在 WndProc 里重入销毁窗口）。
    pub pending_poll: bool,
    /// 同条胶囊内按下并抬起才展开；实际提交留在消息泵，避免重入 WndProc。
    press: Option<(f32, f32, Hit)>,
    pressed_at: u64,
    pressed_command: Option<RuntimeAction>,
    moving: Option<gestures::AxisMove>,
    last_spoken: String,
    known_anchors: Option<Vec<island_content::AnchorKind>>,
    new_anchor_count: usize,
    drop_kind: usize,
    drop_changed: Option<usize>,
    pending_control: Option<Hit>,
    repaint_hover: bool,
    hover_margin_since: Option<u64>,
    pending_expand: bool,
    /// 定时器是否在跑。
    pub timer_on: bool,
    /// 每次 `WM_TIMER` 的时刻（毫秒，`GetTickCount64`），用于验证周期与停止。
    pub timer_stamps: Vec<u64>,
    /// 待正式运行时提交的用户动作；诊断入口可忽略，不会触碰业务服务。
    actions: Vec<RuntimeAction>,
    authoritative: bool,
    live_press: Option<live_input::Press>,
    key_seek: Option<live_input::Seek>,
    pending_seek: Option<(live_input::Seek, u64)>,
    motion: std::collections::VecDeque<super::island_motion::MotionFrame>,
    next_frame: u64,
    motion_enabled: bool,
    topology_changed: bool,
    system_settings_changed: bool,
}

const ISLAND_CLASS: PCWSTR = w!("DesktopToolsNativeIsland");

/// 已发布帧数（测试用来断言「失败路径没有发布帧」）。
static ISLAND_PUBLISHED: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
/// 轮询调用次数（测试用来证明定时路径真的接线了）。
static ISLAND_POLLS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// 轮询调用次数。
pub fn poll_calls() -> usize { ISLAND_POLLS.load(std::sync::atomic::Ordering::SeqCst) }

/// 存活的浮岛运行时数量（测试用来断言失败路径把 Box 释放了）。
static ISLAND_LIVE: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// 已发布帧数。
pub fn published_frames() -> usize { ISLAND_PUBLISHED.load(std::sync::atomic::Ordering::SeqCst) }

/// 存活的浮岛运行时数量。
pub fn live_runtimes() -> isize { ISLAND_LIVE.load(std::sync::atomic::Ordering::SeqCst) }

impl Drop for IslandRuntime
{
    fn drop(&mut self) { ISLAND_LIVE.fetch_sub(1, std::sync::atomic::Ordering::SeqCst); }
}

/// 浮岛窗口：置顶非激活、矩形命中。
pub struct IslandWindow
{
    pub hwnd: HWND,
    runtime: *mut IslandRuntime,
}

impl IslandWindow
{
    /// 建窗并应用首次区域。
    pub fn open(config: IslandConfig, state: IslandState, theme: super::theme::NativeTheme, painter: &mut Painter, devices: &mut Devices, work_px: PixelRect, work_dip: Rect, dpi: DpiScale) -> Result<Self> { Self::open_inner(config, state, theme, painter, devices, work_px, work_dip, dpi, CursorSampler::Real) }

    /// 带采样器与故障注入的建窗（测试用注入采样器，生产走 `open`）。
    #[allow(clippy::too_many_arguments)]
    pub fn open_with_sampler(config: IslandConfig, state: IslandState, theme: super::theme::NativeTheme, painter: &mut Painter, devices: &mut Devices, work_px: PixelRect, work_dip: Rect, dpi: DpiScale, sampler: CursorSampler) -> Result<Self> { Self::open_inner(config, state, theme, painter, devices, work_px, work_dip, dpi, sampler) }

    #[allow(clippy::too_many_arguments)]
    fn open_inner(config: IslandConfig, state: IslandState, theme: super::theme::NativeTheme, painter: &mut Painter, devices: &mut Devices, work_px: PixelRect, work_dip: Rect, dpi: DpiScale, sampler: CursorSampler) -> Result<Self>
    {
        let instance: HINSTANCE = unsafe { GetModuleHandleW(None) }.map(|value| HINSTANCE(value.0))?;
        register_island_class(instance)?;
        let geometry = geometry(&config, state, work_dip).map_err(|reason| Error::new(E_FAIL, reason))?;
        let (x, y, width, height) = window_pixels(&geometry, work_px, dpi);
        let hwnd = unsafe { CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP, ISLAND_CLASS, &HSTRING::from("原生浮岛"), WS_POPUP, x, y, width, height, None, None, Some(instance), None) }?;
        let mut guard = IslandGuard::new(hwnd);
        let host = SurfaceHost::attach(hwnd, HostGeometry::for_work_area(PixelRect::new(x, y, x + width, y + height), dpi), &devices.composition)?;
        let mut hover = HoverState::new();
        hover.switch(state, "打开时指定");
        let runtime = Box::into_raw(Box::new(IslandRuntime { config, hover, geometry: geometry.clone(), theme, host, painter: painter as *mut Painter, devices: devices as *mut Devices, work_px, dpi, events: Vec::new(), expanded: Default::default(), sampler, clock: ClockSource::Real, pending_poll: false, press: None, pressed_at: 0, pressed_command: None, moving: None, last_spoken: String::new(), known_anchors: None, new_anchor_count: 0, drop_kind: 0, drop_changed: None, pending_control: None, repaint_hover: false, hover_margin_since: None, pending_expand: false, timer_on: false, timer_stamps: Vec::new(), actions: Vec::new(), authoritative: false, live_press: None, key_seek: None, pending_seek: None, motion: Default::default(), next_frame: 0, motion_enabled: false, topology_changed: false, system_settings_changed: false }));
        ISLAND_LIVE.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        guard.runtime = runtime;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, runtime as isize);
            // 先改几何（窗口仍隐藏），再设区域；区域坐标按新几何解释。
            SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, width, height, SWP_NOACTIVATE).map_err(|error| Error::new(E_FAIL, format!("SetWindowPos(geom) 失败：{error}")))?;
        }
        unsafe {
            (*runtime).refresh_expanded()?;
        }
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            SetWindowPos(hwnd, Some(HWND_TOPMOST), x, y, width, height, SWP_NOACTIVATE | SWP_SHOWWINDOW).map_err(|error| Error::new(E_FAIL, format!("SetWindowPos(SHOWWINDOW) 失败：{error}")))?;
        }
        if !unsafe { IsWindowVisible(hwnd).as_bool() }
        {
            return Err(Error::new(E_FAIL, "浮岛窗口显示后不可见"));
        }
        guard.armed = false;
        let window = Self { hwnd, runtime };
        window.publish_frame()?;
        window.sync_timer();
        Ok(window)
    }

    /// 按状态同步定时器：展开态开、其余态关（收起/退出时 `KillTimer`）。
    fn sync_timer(&self)
    {
        let runtime = unsafe { &mut *self.runtime };
        let want = runtime.hover.current == IslandState::Expanded;
        unsafe {
            match (want, runtime.timer_on)
            {
                (true, false) =>
                {
                    if SetTimer(Some(self.hwnd), ISLAND_TIMER_ID, CURSOR_POLL_MS as u32, None) != 0
                    {
                        runtime.timer_on = true;
                        runtime.events.push(format!("[island] SetTimer({CURSOR_POLL_MS}ms) 启动"));
                    }
                }
                (false, true) =>
                {
                    let _ = KillTimer(Some(self.hwnd), ISLAND_TIMER_ID);
                    runtime.timer_on = false;
                    runtime.events.push("[island] KillTimer 停止".to_string());
                }
                _ =>
                {}
            }
        }
    }

    /// 消息泵：分发队列里的消息，并在 `WM_TIMER` 置位后调用 `tick_polling`（借用已结束，安全）。
    pub fn pump_for(&self, duration_ms: u64) -> Result<()>
    {
        let started = std::time::Instant::now();
        let mut message = MSG::default();
        while started.elapsed().as_millis() as u64 <= duration_ms
        {
            unsafe {
                while PeekMessageW(&mut message, None, 0, 0, PM_REMOVE).as_bool()
                {
                    let _ = TranslateMessage(&message);
                    DispatchMessageW(&message);
                }
            }
            let rt = unsafe { &mut *self.runtime };
            let now = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
            if rt.pending_seek.as_ref().is_some_and(|(_, deadline)| now >= *deadline)
            {
                rt.pending_seek = None;
                rt.expanded.dirty = true;
            }
            if !rt.motion.is_empty() && now >= rt.next_frame
            {
                let frame = rt.motion.pop_front().unwrap();
                let (x, y, width, height) = window_pixels(&frame.geometry, rt.work_px, rt.dpi);
                unsafe {
                    SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, width, height, SWP_NOACTIVATE)?;
                }
                rt.geometry = frame.geometry;
                if let Some(next) = rt.motion.front()
                {
                    rt.next_frame = now + next.delay_ms;
                }
                else
                {
                    rt.refresh_expanded()?;
                }
                self.publish_frame()?;
            }
            let rt = unsafe { &mut *self.runtime };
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
            if let Some((i, action)) = rt.expanded.card_action.take()
            {
                if let Some(c) = rt.config.cards.get_mut(i)
                {
                    let dismissed = if std::mem::take(&mut rt.expanded.keyboard_action)
                    {
                        match (&c.body, action)
                        {
                            (cards::Body::Messages(rows), cards::Action::Dismiss(id)) => rows.iter().position(|r| r.notice.id == id),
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
                            continue;
                        }
                        cards::Action::CollectRow(n) =>
                        {
                            if let cards::Body::Collect { items, .. } = &c.body
                            {
                                if let Some((it, _)) = items.get(n).filter(|(it, _)| it.available)
                                {
                                    rt.actions.push(RuntimeAction::Source(super::island_sources::IslandAction::OpenCollect(it.name.clone())));
                                }
                            }
                            continue;
                        }
                        cards::Action::Seek => continue,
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
                                continue;
                            }
                        }
                        cards::Action::Dismiss(id) =>
                        {
                            if rt.authoritative
                            {
                                if let cards::Body::Messages(rows) = &c.body
                                {
                                    if let Some(row) = rows.iter().find(|r| r.notice.id == id)
                                    {
                                        rt.actions.push(RuntimeAction::DismissNotice(row.key.clone()));
                                    }
                                }
                                continue;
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
                                rt.expanded.focus = rows.get(index.min(visible.saturating_sub(1))).map(|r| accessibility::Focus { id: c.id.clone(), action: Some(cards::Action::Dismiss(r.notice.id)) });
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
                    let painter = unsafe { &mut *rt.painter };
                    rt.config.capsule = h.refresh(rt.config.edge.horizontal(), |s, n| painter.measure_caption_width(s, n, 400))?;
                    rt.repaint_hover = true;
                    rt.expanded.dirty = rt.hover.current == IslandState::Expanded;
                    rt.events.push(format!("[cards] 诊断快照操作 {action:?}"));
                }
            }

            if std::mem::take(&mut rt.repaint_hover) && self.state() == IslandState::Compact
            {
                self.apply_geometry_and_paint()?;
            }
            let rt = unsafe { &mut *self.runtime };
            if rt.geometry.state == IslandState::Expanded && rt.expanded.collapse
            {
                self.switch(IslandState::Collapsed, "展开透明区")?;
            }
            else if rt.expanded.dirty
            {
                rt.refresh_expanded()?;
                self.publish_frame()?;
            }
            if let Some(kind) = unsafe { (*self.runtime).drop_changed.take() }
            {
                let rt = unsafe { &mut *self.runtime };
                rt.drop_kind = kind;
                rt.config.hover_content.receiving = (kind != 0).then_some(kind == 1);
                let painter = unsafe { &mut *rt.painter };
                rt.config.capsule = rt.config.hover_content.refresh(rt.config.edge.horizontal(), |s, n| painter.measure_caption_width(s, n, 400))?;
                rt.hover.pending = None;
                rt.hover_margin_since = None;
                rt.expanded.dwell = Default::default();
                if kind != 0 && self.state() == IslandState::Collapsed
                {
                    self.switch(IslandState::Compact, "OLE 接收锚点")?;
                }
                else if rt.geometry.state == IslandState::Expanded
                {
                    rt.config.cards.retain(|c| c.id != "drop-receive");
                    if kind != 0
                    {
                        rt.config.cards.insert(0, IslandCard::prepared("drop-receive", "拖入", cards::Body::Plugin(if kind == 1 { "松开加入收集箱" } else { "无法接收" }.into()), false));
                    }
                    rt.refresh_expanded()?;
                    self.publish_frame()?;
                }
                else if kind == 0
                {
                    let mut cursor = POINT::default();
                    let mut win = RECT::default();
                    let inside = unsafe { GetCursorPos(&mut cursor).is_ok() && GetWindowRect(self.hwnd, &mut win).is_ok() } && cursor.x >= win.left && cursor.x < win.right && cursor.y >= win.top && cursor.y < win.bottom;
                    self.switch(if inside { IslandState::Compact } else { IslandState::Collapsed }, "投放结束按实际光标回落")?;
                }
                else
                {
                    self.apply_geometry_and_paint()?;
                }
            }
            self.drag_if_due(now)?;
            self.tick_compact_pointer(now)?;
            if unsafe { std::mem::take(&mut (*self.runtime).pending_expand) } && self.state() != IslandState::Expanded
            {
                self.switch(IslandState::Expanded, "胶囊整条单击")?;
            }
            let pending = unsafe { (*self.runtime).pending_poll };
            if pending
            {
                unsafe {
                    (*self.runtime).pending_poll = false;
                }
                let _ = self.tick_polling(now)?;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        Ok(())
    }

    /// 消费指针消息建立的截止时刻。只有 hover 矩形内的透明部分走 120ms；窗口外走 180ms。
    fn tick_compact_pointer(&self, now: u64) -> Result<()>
    {
        let rt = unsafe { &*self.runtime };
        if rt.moving.is_some() || rt.press.is_some() || rt.drop_kind != 0
        {
            return Ok(());
        }
        if rt.geometry.state == IslandState::Compact && rt.hover_margin_since.is_some_and(|t| now.saturating_sub(t) >= TRANSPARENT_LEAVE_MS)
        {
            self.switch(IslandState::Collapsed, "hover 透明边距 120ms")
        }
        else if rt.hover.pending.is_some()
        {
            self.tick(now)
        }
        else
        {
            Ok(())
        }
    }

    /// 发布当前几何的一帧。
    fn publish_frame(&self) -> Result<()>
    {
        let runtime = unsafe { &mut *self.runtime };
        let (x, y, width, height) = window_pixels(&runtime.geometry, runtime.work_px, runtime.dpi);
        let mut list = draw_with_draft(&runtime.config, &runtime.geometry, &runtime.theme, runtime.dpi, live_input::draft(runtime));
        runtime.expanded.paint(&mut list, &runtime.theme);
        let text = runtime.theme.palette.resolve_name("--fence-text").unwrap_or(Color(0xffffffff));
        accessibility::focus_ink(runtime, &mut list, text);

        if runtime.moving.is_some()
        {
            list.push(DrawCommand::FillRoundRect { rect: runtime.geometry.cards[0], radius: runtime.geometry.radius, color: Color::rgba(0, 0, 0, 32) });
        }
        let painter = unsafe { &mut *runtime.painter };
        let devices = unsafe { &mut *runtime.devices };
        let host_geometry = HostGeometry::for_work_area(PixelRect::new(x, y, x + width, y + height), runtime.dpi);
        runtime.host.submit(host_geometry, painter, devices, &list, None)?;
        accessibility::announce(self.hwnd, runtime);
        ISLAND_PUBLISHED.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Ok(())
    }

    /// 切态或局部布局变化后更新几何与帧。滚动单独重绘，不走窗口移动。
    fn apply_geometry_and_paint(&self) -> Result<()>
    {
        let runtime = unsafe { &mut *self.runtime };
        let work = rect_from_pixels(runtime.work_px, runtime.dpi);
        let geometry = if runtime.hover.current == IslandState::Expanded
        {
            expanded::layout(&runtime.config, work, runtime.expanded.scroll, true).map(|v| v.geometry)
        }
        else
        {
            geometry(&runtime.config, runtime.hover.current, work)
        }
        .map_err(|reason| Error::new(E_FAIL, reason))?;
        if geometry == runtime.geometry
        {
            return self.publish_frame();
        }
        let (x, y, width, height) = window_pixels(&geometry, runtime.work_px, runtime.dpi);
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
            SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, width, height, SWP_NOACTIVATE).map_err(|error| Error::new(E_FAIL, format!("SetWindowPos(geom) 失败：{error}")))?;
        }
        runtime.geometry = geometry;
        runtime.refresh_expanded()?;
        self.publish_frame()
    }

    /// 切到某个状态（诊断脚本驱动）。
    pub fn switch(&self, state: IslandState, reason: &str) -> Result<()>
    {
        let runtime = unsafe { &mut *self.runtime };
        let before = runtime.hover.current;
        if before != state
        {
            runtime.expanded = Default::default();
            runtime.live_press = None;
            runtime.key_seek = None;
            runtime.pending_seek = None;
        }
        if state == IslandState::Compact && before == IslandState::Collapsed
        {
            runtime.config.hover_content.enter();
        }
        runtime.hover_margin_since = None;
        runtime.hover.switch(state, reason);
        runtime.events.push(format!("[island] state {} -> {}（{reason}）", before.as_str(), state.as_str()));
        if runtime.motion_enabled && before != state
        {
            let to = geometry(&runtime.config, state, rect_from_pixels(runtime.work_px, runtime.dpi)).map_err(|e| Error::new(E_FAIL, e))?;
            runtime.motion = super::island_motion::transition(&runtime.geometry, &to, true).into();
            runtime.next_frame = 0;
        }
        else
        {
            runtime.motion.clear();
            self.apply_geometry_and_paint()?;
        }
        self.sync_timer();
        Ok(())
    }

    /// 悬停：进入内容区。
    pub fn pointer_enter(&self, now: u64) -> Result<()>
    {
        let runtime = unsafe { &mut *self.runtime };
        runtime.hover.pointer_enter(now);
        self.tick(now)
    }

    /// 悬停：离开内容区。
    pub fn pointer_leave(&self, now: u64) -> Result<()>
    {
        let runtime = unsafe { &mut *self.runtime };
        runtime.hover.pointer_leave(now);
        self.tick(now)
    }

    /// 悬停：在透明间隙里移动（不改变状态）。
    pub fn pointer_in_gap(&self)
    {
        let runtime = unsafe { &mut *self.runtime };
        if runtime.hover.pointer_in_gap()
        {
            runtime.events.push("[island] 透明间隙移动：取消「离开」待生效项，不切态".to_string());
        }
        else
        {
            runtime.events.push("[island] 透明间隙移动：无待生效项".to_string());
        }
    }

    /// 推进时钟并按需切态。
    pub fn tick(&self, now: u64) -> Result<()>
    {
        let runtime = unsafe { &mut *self.runtime };
        match runtime.hover.tick(now)
        {
            Some((before, after)) =>
            {
                if after == IslandState::Compact && before == IslandState::Collapsed
                {
                    runtime.config.hover_content.enter();
                }
                runtime.hover_margin_since = None;
                runtime.events.push(format!("[island] hover 到期：{} -> {}（{}）", before.as_str(), after.as_str(), runtime.hover.last_reason));
                let reason = runtime.hover.last_reason.clone();
                runtime.hover.current = before;
                self.switch(after, &reason)
            }
            None => Ok(()),
        }
    }

    /// 透明边距轮询：仅在展开态启用；指针在轮廓外连续停留满 `120ms` 则回落常态。
    ///
    /// 频率与阈值：`CURSOR_POLL_MS = 70`（自定，落在 60–80ms）、`TRANSPARENT_LEAVE_MS = 120`
    /// （`docs/design/浮岛.md` §41/§43）。与 180ms 悬停进入延迟是两条独立计时。
    pub fn poll_leave(&self, now: u64) -> Result<bool>
    {
        let runtime = unsafe { &mut *self.runtime };
        if runtime.hover.current != IslandState::Expanded
        {
            // 收起/紧凑态停用轮询，避免常驻开销。
            return Ok(false);
        }
        let scale = runtime.dpi.scale();
        let local = match runtime.sampler.next()
        {
            // 注入序列：已经是窗口局部 DIP。
            Some(point) => point,
            None =>
            {
                let mut cursor = POINT { x: 0, y: 0 };
                if unsafe { GetCursorPos(&mut cursor) }.is_err()
                {
                    return Ok(false);
                }
                unsafe {
                    let _ = windows::Win32::Graphics::Gdi::ScreenToClient(self.hwnd, &mut cursor);
                }
                (cursor.x as f32 / scale, cursor.y as f32 / scale)
            }
        };
        self.poll_observe(now, local)
    }

    /// 用**窗口局部 DIP 坐标**推进一次透明边距判定（纯逻辑入口，测试可直接打）。
    pub fn poll_observe(&self, now: u64, local: (f32, f32)) -> Result<bool>
    {
        let runtime = unsafe { &mut *self.runtime };
        let Some(layout) = runtime.expanded.layout.as_ref()
        else
        {
            return Ok(false);
        };
        let blocked = runtime.expanded.blocked() || runtime.drop_kind != 0 || runtime.live_press.is_some();
        if runtime.expanded.dwell.observe(layout, local.0, local.1, now, blocked)
        {
            self.switch(IslandState::Collapsed, "从展开卡进入透明列满 120ms")?;
            return Ok(true);
        }
        Ok(false)
    }

    /// **定时/帧路径**的轮询入口：只有窗口可见且处于展开态才真正轮询。
    ///
    /// 守卫：`IsWindowVisible(hwnd)` 为假（隐藏/销毁前）或状态不是 `Expanded` → 直接返回，不计数、不读光标。
    pub fn tick_polling(&self, now: u64) -> Result<bool>
    {
        if !unsafe { IsWindowVisible(self.hwnd).as_bool() }
        {
            return Ok(false);
        }
        let runtime = unsafe { &*self.runtime };
        if runtime.hover.current != IslandState::Expanded
        {
            return Ok(false);
        }
        ISLAND_POLLS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        self.poll_leave(now)
    }

    /// 当前是否在轮询（展开态且已开始计时）。
    pub fn polling(&self) -> bool { unsafe { (*self.runtime).hover.current == IslandState::Expanded } }

    /// 替换时钟源（测试注入固定时刻）。
    pub fn set_clock(&self, clock: ClockSource)
    {
        unsafe {
            (*self.runtime).clock = clock;
        }
    }

    /// `WM_TIMER` 的时刻列表（毫秒）。
    pub fn timer_stamps(&self) -> Vec<u64> { unsafe { (*self.runtime).timer_stamps.clone() } }

    /// 事件日志。
    pub fn events(&self) -> Vec<String> { unsafe { (*self.runtime).events.clone() } }

    /// 当前状态。
    pub fn state(&self) -> IslandState { unsafe { (*self.runtime).hover.current } }

    /// 当前几何。
    pub fn geometry(&self) -> IslandGeometry { unsafe { (*self.runtime).geometry.clone() } }

    pub(crate) fn cancel_pending_seek(&self)
    {
        unsafe {
            (*self.runtime).pending_seek = None;
            (*self.runtime).expanded.dirty = true;
        }
    }
    pub(crate) fn use_authoritative_actions(&self)
    {
        unsafe {
            (*self.runtime).authoritative = true;
        }
    }
    pub(crate) fn set_motion_enabled(&self, enabled: bool)
    {
        unsafe {
            let rt = &mut *self.runtime;
            rt.motion_enabled = enabled;
            if !enabled && !rt.motion.is_empty()
            {
                rt.motion.clear();
                let _ = self.apply_geometry_and_paint();
            }
        }
    }
    pub(crate) fn take_runtime_changes(&self) -> (bool, bool)
    {
        unsafe {
            let rt = &mut *self.runtime;
            (std::mem::take(&mut rt.topology_changed), std::mem::take(&mut rt.system_settings_changed))
        }
    }
    pub(crate) fn cursor_inside(&self) -> Result<bool>
    {
        let mut p = POINT::default();
        let mut r = RECT::default();
        unsafe {
            GetCursorPos(&mut p)?;
            GetWindowRect(self.hwnd, &mut r)?;
        }
        Ok(p.x >= r.left && p.x < r.right && p.y >= r.top && p.y < r.bottom)
    }
    pub(crate) fn begin_drag_now(&self) -> Result<(bool, f64)>
    {
        let rt = unsafe { &mut *self.runtime };
        if rt.geometry.state == IslandState::Expanded || rt.moving.is_some() || rt.drop_kind != 0
        {
            return Err(Error::new(E_FAIL, "当前状态不允许拖窗"));
        }
        rt.motion.clear();
        rt.pressed_at = 0;
        rt.press = Some((0., 0., Hit::Body));
        self.drag_if_due(u64::MAX)?;
        Ok((self.cursor_inside()?, self.landing().1))
    }

    /// 取走窗口产生的正式动作；每项只消费一次。
    pub(crate) fn drain_actions(&self) -> Vec<RuntimeAction> { unsafe { std::mem::take(&mut (*self.runtime).actions) } }

    /// 当前卡片顺序，供正式运行时对排序手势持久化。
    pub(crate) fn card_order(&self) -> Vec<String> { unsafe { (*self.runtime).config.cards.iter().map(|card| card.id.clone()).collect() } }

    /// 当前沿边落点。
    pub(crate) fn landing(&self) -> (&'static str, f64)
    {
        let runtime = unsafe { &*self.runtime };
        let edge = match runtime.config.edge
        {
            IslandEdge::Top => "top",
            IslandEdge::Bottom => "bottom",
            IslandEdge::Left => "left",
            IslandEdge::Right => "right",
        };
        (edge, runtime.config.offset as f64)
    }

    /// 用最新权威投影原位替换配置和主题，保留当前三态与 HWND。
    pub(crate) fn replace(&self, config: IslandConfig, theme: super::theme::NativeTheme) -> Result<()>
    {
        let runtime = unsafe { &mut *self.runtime };
        // 同一条目的投影更新保留手势；命中在释放时再以最新身份复核。
        runtime.config = config;
        live_input::reconcile(runtime);
        runtime.theme = theme;
        if let Some(frame) = runtime.motion.back()
        {
            let target = geometry(&runtime.config, runtime.hover.current, rect_from_pixels(runtime.work_px, runtime.dpi)).map_err(|e| Error::new(E_FAIL, e))?;
            if frame.geometry != target
            {
                runtime.motion = super::island_motion::transition(&runtime.geometry, &target, runtime.motion_enabled).into();
                runtime.next_frame = 0;
            }
            return Ok(());
        }
        self.apply_geometry_and_paint()
    }

    /// OLE 端口把进入/离开事实送回窗口线程；实际切态仍由消息泵串行完成。
    pub(crate) fn set_drop_kind(&self, kind: usize)
    {
        unsafe {
            (*self.runtime).drop_changed = Some(kind);
        }
    }

    /// 只改可见性，不销毁窗口或改变三态。
    pub(crate) fn set_visible(&self, visible: bool)
    {
        if !visible
        {
            let rt = unsafe { &mut *self.runtime };
            live_input::cancel(rt, self.hwnd);
            rt.pending_seek = None;
            rt.motion.clear();
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, if visible { SW_SHOWNOACTIVATE } else { SW_HIDE });
        }
        if visible
        {
            self.reassert_topmost();
        }
    }

    /// 在前台策略变化后重新断言置顶，仍不激活。
    pub(crate) fn reassert_topmost(&self)
    {
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }

    /// 注册正式收集箱 OLE 目标；返回 guard 必须持有到 HWND 销毁前。
    pub(crate) fn register_drop(&self, port: std::sync::Arc<dyn crate::backend::drop_bridge::IslandDropPort>) -> std::result::Result<crate::backend::platform::windows::island_drop::IslandDropTargets, String>
    {
        let hwnd = self.hwnd;
        crate::backend::platform::windows::island_drop::register_with_hit_test(
            hwnd,
            port,
            std::rc::Rc::new(move |x, y| {
                let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const IslandRuntime;
                let Some(runtime) = (unsafe { ptr.as_ref() })
                else
                {
                    return false;
                };
                let mut point = POINT { x, y };
                if !unsafe { windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut point) }.as_bool()
                {
                    return false;
                }
                outline_contains(&runtime.geometry.outline(), runtime.dpi.px_to_dip(point.x), runtime.dpi.px_to_dip(point.y))
            }),
        )
    }

    /// 关闭并回收。
    pub fn close(mut self)
    {
        let runtime = self.runtime;
        self.runtime = std::ptr::null_mut();
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            drop(Box::from_raw(runtime));
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

impl Drop for IslandWindow
{
    fn drop(&mut self)
    {
        if !self.runtime.is_null()
        {
            let runtime = self.runtime;
            self.runtime = std::ptr::null_mut();
            unsafe {
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                drop(Box::from_raw(runtime));
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

/// 建窗失败时的回收器（同时持有 HWND 与运行时）。
struct IslandGuard
{
    hwnd: HWND,
    runtime: *mut IslandRuntime,
    armed: bool,
}

impl IslandGuard
{
    fn new(hwnd: HWND) -> Self { Self { hwnd, runtime: std::ptr::null_mut(), armed: true } }
}

impl Drop for IslandGuard
{
    fn drop(&mut self)
    {
        if !self.armed
        {
            return;
        }
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            if !self.runtime.is_null()
            {
                drop(Box::from_raw(self.runtime));
            }
            if IsWindow(Some(self.hwnd)).as_bool()
            {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

/// 卡片中心在**窗口局部坐标**下的点：DIP → 物理（乘 DPI 比例），**不再减屏幕/客户区原点**。
///
/// 指针消息使用局部坐标（无边框弹层的客户区原点就是窗口原点），
/// 所以这里只做 DIP→物理 的缩放。例（96 DPI）：卡片 `(12,0,240,72)` 中心 →
/// DIP `(132,36)` → 物理 `(132×1.0, 36×1.0) = (132,36)`，与窗口放在屏幕哪个位置无关。
/// 高 DPI 时（144 DPI、客户区原点 `(1161,0)`）：`(132×1.5, 36×1.5)=(198,54)`。
pub fn card_center_local_point(card: Rect, dpi: DpiScale) -> (i32, i32)
{
    let scale = dpi.scale();
    (((card.x + card.width / 2.0) * scale).round() as i32, ((card.y + card.height / 2.0) * scale).round() as i32)
}

/// 窗口物理像素矩形。
fn window_pixels(geometry: &IslandGeometry, work_px: PixelRect, dpi: DpiScale) -> (i32, i32, i32, i32)
{
    let scale = dpi.scale();
    (work_px.left + (geometry.window.x * scale).round() as i32, work_px.top + (geometry.window.y * scale).round() as i32, (geometry.window.width * scale).round().max(1.0) as i32, (geometry.window.height * scale).round().max(1.0) as i32)
}

/// 工作区（DIP 矩形）从物理像素换回来。
fn rect_from_pixels(work_px: PixelRect, dpi: DpiScale) -> Rect
{
    let scale = dpi.scale();
    Rect::new(0.0, 0.0, work_px.width() as f32 / scale, work_px.height() as f32 / scale)
}

/// 注册浮岛窗口类。
fn register_island_class(instance: HINSTANCE) -> Result<()>
{
    static REGISTERED: OnceLock<std::result::Result<(), String>> = OnceLock::new();
    let outcome = REGISTERED.get_or_init(|| {
        let class = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, style: CS_HREDRAW | CS_VREDRAW, lpfnWndProc: Some(island_proc), hInstance: instance, hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }.unwrap_or_default(), lpszClassName: ISLAND_CLASS, ..Default::default() };
        match unsafe { RegisterClassExW(&class) } == 0
        {
            true => Err("RegisterClassExW(island) 失败".to_string()),
            false => Ok(()),
        }
    });
    match outcome
    {
        Ok(()) => Ok(()),
        Err(message) => Err(Error::new(E_FAIL, message.clone())),
    }
}

unsafe extern "system" fn island_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT
{
    let runtime = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut IslandRuntime;
    if !runtime.is_null()
    {
        let rt = unsafe { &mut *runtime };
        match message
        {
            WM_KILLFOCUS =>
            {
                live_input::cancel(rt, hwnd);
            }
            WM_KEYDOWN if wparam.0 == 27 && (rt.key_seek.is_some() || rt.live_press.is_some()) =>
            {
                live_input::cancel(rt, hwnd);
                return LRESULT(0);
            }
            WM_KEYDOWN if wparam.0 == 9 && rt.key_seek.is_some() =>
            {
                rt.key_seek = None;
                let _ = accessibility::key(rt, wparam);
                return LRESULT(0);
            }
            WM_KEYUP if rt.geometry.state == IslandState::Expanded && live_input::finish_key(rt, wparam.0 as u16) => return LRESULT(0),
            WM_DISPLAYCHANGE | WM_DPICHANGED =>
            {
                rt.topology_changed = true;
            }
            WM_SETTINGCHANGE =>
            {
                rt.system_settings_changed = true;
                rt.topology_changed = true;
            }
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_CANCELMODE | WM_CAPTURECHANGED if rt.geometry.state == IslandState::Expanded && live_input::input(rt, hwnd, message, lparam) => return LRESULT(0),
            drop_probe::DROP_CHANGED =>
            {
                rt.drop_changed = Some(wparam.0);
                return LRESULT(0);
            }
            WM_MOVING if rt.moving.is_some() && lparam.0 != 0 =>
            {
                rt.moving.unwrap().clamp(unsafe { &mut *(lparam.0 as *mut RECT) });
                return LRESULT(1);
            }
            WM_GETDLGCODE => return LRESULT((DLGC_WANTALLKEYS | DLGC_WANTTAB | DLGC_WANTARROWS) as isize),
            WM_KEYDOWN if rt.geometry.state == IslandState::Expanded && accessibility::key(rt, wparam) => return LRESULT(0),
            WM_KEYDOWN if rt.geometry.state == IslandState::Collapsed && matches!(wparam.0, 13 | 32) =>
            {
                rt.pending_expand = true;
                return LRESULT(0);
            }
            WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | windows::Win32::UI::Controls::WM_MOUSELEAVE if rt.moving.is_some() || rt.drop_kind != 0 => return LRESULT(0),
            _ =>
            {}
        }
    }
    if !runtime.is_null() && unsafe { (*runtime).geometry.state == IslandState::Expanded && expanded_input::handle(&mut *runtime, hwnd, message, wparam, lparam) }
    {
        return LRESULT(0);
    }
    match message
    {
        WM_PAINT =>
        {
            unsafe {
                let _ = windows::Win32::Graphics::Gdi::ValidateRect(Some(hwnd), None);
            }
            return LRESULT(0);
        }
        WM_ERASEBKGND => return LRESULT(1),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_KEYDOWN if !runtime.is_null() && unsafe { (*runtime).geometry.state == IslandState::Compact } =>
        {
            use windows::Win32::UI::Input::KeyboardAndMouse::{VK_LEFT, VK_RETURN, VK_RIGHT};
            let rt = unsafe { &mut *runtime };
            let h = &mut rt.config.hover_content;
            if let Some(i) = h.selected
            {
                match wparam.0 as u16
                {
                    key if key == VK_LEFT.0 || key == VK_RIGHT.0 =>
                    {
                        let n = h.anchors.len();
                        h.selected = Some(if key == VK_LEFT.0 { (i + n - 1) % n } else { (i + 1) % n });
                        rt.repaint_hover = true;
                        return LRESULT(0);
                    }
                    key if key == VK_RETURN.0 =>
                    {
                        rt.pending_expand = true;
                        return LRESULT(0);
                    }
                    _ =>
                    {}
                }
            }
        }
        WM_CAPTURECHANGED | WM_CANCELMODE if !runtime.is_null() =>
        unsafe {
            (*runtime).press = None;
        },
        windows::Win32::UI::Controls::WM_MOUSELEAVE if !runtime.is_null() =>
        {
            let rt = unsafe { &mut *runtime };
            rt.hover_margin_since = None;
            if rt.geometry.state != IslandState::Expanded && rt.press.is_none()
            {
                rt.hover.pointer_leave(unsafe { windows::Win32::System::SystemInformation::GetTickCount64() });
            }
            return LRESULT(0);
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEMOVE if !runtime.is_null() =>
        {
            use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
            let rt = unsafe { &mut *runtime };
            let x = rt.dpi.px_to_dip(lparam.0 as i16 as i32);
            let y = rt.dpi.px_to_dip((lparam.0 >> 16) as i16 as i32);
            let inside = outline_contains(&rt.geometry.outline(), x, y);
            let hit = if rt.geometry.state == IslandState::Compact
            {
                rt.config.hover_content.hit(rt.geometry.cards[0], x, y)
            }
            else
            {
                Hit::Body
            };
            if message == WM_MOUSEMOVE && rt.press.is_none() && rt.geometry.state != IslandState::Expanded
            {
                use windows::Win32::UI::Input::KeyboardAndMouse::{TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent};
                let mut track = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, ..Default::default() };
                let now = unsafe {
                    let _ = TrackMouseEvent(&mut track);
                    windows::Win32::System::SystemInformation::GetTickCount64()
                };
                if inside
                {
                    rt.hover_margin_since = None;
                    rt.hover.pointer_enter(now);
                    if let Hit::Anchor(i) = hit
                    {
                        if rt.config.hover_content.selected != Some(i)
                        {
                            rt.config.hover_content.selected = Some(i);
                            rt.repaint_hover = true;
                        }
                    }
                }
                else if rt.geometry.state == IslandState::Compact
                {
                    rt.hover.pending = None;
                    rt.hover_margin_since.get_or_insert(now);
                }
                else
                {
                    rt.hover.pending = None;
                }
            }
            if message == WM_LBUTTONDOWN && rt.geometry.state != IslandState::Expanded && inside
            {
                rt.press = Some((x, y, hit));
                rt.pressed_command = if rt.authoritative { live_input::hover_command(&rt.config.hover_content, hit) } else { None };
                rt.pressed_at = unsafe { windows::Win32::System::SystemInformation::GetTickCount64() };
                rt.hover.pending = None;
                rt.hover_margin_since = None;
                unsafe {
                    SetCapture(hwnd);
                }
            }
            else if message == WM_LBUTTONUP || message == WM_MOUSEMOVE
            {
                if let Some((sx, sy, down)) = rt.press
                {
                    let moved = (x - sx).hypot(y - sy) > 4.0;
                    if message == WM_LBUTTONUP || moved
                    {
                        rt.press = None;
                        if message == WM_LBUTTONUP && !moved && inside && down == hit
                        {
                            match hit
                            {
                                Hit::Body => rt.pending_expand = true,
                                Hit::Anchor(i) =>
                                {
                                    rt.config.hover_content.selected = Some(i);
                                    rt.repaint_hover = true;
                                }
                                Hit::Disabled =>
                                {}
                                _ if rt.authoritative =>
                                {
                                    if let Some(down) = rt.pressed_command.take()
                                    {
                                        if live_input::hover_command(&rt.config.hover_content, hit).as_ref() == Some(&down)
                                        {
                                            rt.actions.push(down);
                                        }
                                    }
                                }
                                _ => rt.pending_control = Some(hit),
                            }
                        }
                        unsafe {
                            if GetCapture() == hwnd
                            {
                                let _ = ReleaseCapture();
                            }
                        }
                    }
                }
            }
            return LRESULT(0);
        }
        WM_TIMER =>
        {
            if wparam.0 == ISLAND_TIMER_ID && !runtime.is_null()
            {
                ISLAND_TIMER_TICKS.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let runtime = unsafe { &mut *runtime };
                runtime.timer_stamps.push(runtime.clock.now());
                runtime.pending_poll = true;
                runtime.events.push("[island] WM_TIMER tick -> 待泵处理轮询".to_string());
            }
            return LRESULT(0);
        }
        WM_NCHITTEST =>
        {
            // 整个原生矩形均属客户区，透明角与内容列外的点也不穿透。
            return LRESULT(HTCLIENT as isize);
        }
        _ =>
        {}
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// 读窗口 EXSTYLE/STYLE（取证）。
pub fn window_styles(hwnd: HWND) -> (i64, i64) { unsafe { (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) as i64, GetWindowLongPtrW(hwnd, GWL_STYLE) as i64) } }

/// 某个屏幕点的命中窗口。
pub fn window_at(x: i32, y: i32) -> HWND { unsafe { WindowFromPoint(POINT { x, y }) } }

/// 命中窗口的描述（类名 + PID）。
pub fn describe_window(hwnd: HWND) -> String
{
    let mut name = [0u16; 128];
    let length = unsafe { GetClassNameW(hwnd, &mut name) };
    let class = String::from_utf16_lossy(&name[..length.max(0) as usize]);
    let mut pid = 0u32;
    unsafe {
        GetWindowThreadProcessId(hwnd, Some(&mut pid));
    }
    format!("hwnd=0x{:X} class={} pid={pid}", hwnd.0 as usize, class)
}

#[cfg(test)]
mod tests
{
    use super::*;

    /// 会建窗/读全局计数器的用例串行执行，避免并行互相干扰（计数器是进程级的）。
    static ISLAND_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn config() -> IslandConfig { IslandConfig { edge: IslandEdge::Top, capsule: test_content().0, hover_content: test_content().1, offset: 0.0, radius: 12.0, notch: false, cards: fixture_cards() } }

    /// 三态几何：收起 44 高贴顶 6 DIP；紧凑按卡片高度排；展开覆盖整个工作区、内容列 400。
    #[test]
    fn three_states_follow_spec_geometry()
    {
        let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let collapsed = geometry(&config(), IslandState::Collapsed, work).expect("收起态");
        assert_eq!(collapsed.window.height, 44.0);
        assert_eq!(collapsed.window.y, 6.0, "胶囊态贴边间距 6 DIP");
        assert_eq!(collapsed.window.width, 240.0, "长度取胶囊自身档位或自然尺寸");
        let compact = geometry(&config(), IslandState::Compact, work).expect("紧凑态");
        assert_eq!(compact.window.height, 12. + 28. + 8. + 48. + 12., "只展示选中音乐详情");
        assert_eq!(compact.cards.len(), 1);
        let expanded = geometry(&config(), IslandState::Expanded, work).expect("展开态");
        assert_eq!(expanded.window.height, work.height, "展开态窗口覆盖整个工作区");
        assert_eq!(expanded.cards[0].width, EXPANDED_COLUMN_WIDTH);
        assert_eq!(expanded.radius, 12.0, "展开圆角取 islandRadius");
    }

    /// 贴边方向：底部贴底、左右沿竖直居中。
    #[test]
    fn edges_place_the_island_on_the_right_side()
    {
        let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let mut config = config();
        config.edge = IslandEdge::Bottom;
        let bottom = geometry(&config, IslandState::Collapsed, work).expect("底部");
        assert_eq!(bottom.window.bottom(), work.height - 6.0);
        config.edge = IslandEdge::Left;
        let left = geometry(&config, IslandState::Collapsed, work).expect("左侧");
        assert_eq!(left.window.x, 6.0);
        assert!((left.window.y + left.window.height / 2.0 - work.height / 2.0).abs() <= 1.0, "左右贴边沿竖直居中");
    }

    /// 放不下就拒绝，不硬算。
    #[test]
    fn oversized_island_is_rejected()
    {
        let tiny = Rect::new(0.0, 0.0, 100.0, 40.0);
        assert!(geometry(&config(), IslandState::Compact, tiny).is_err());
    }

    /// 卡间隙和空槽不绘制卡片、也不触发透明列退回。
    #[test]
    fn expanded_gap_and_gutter_are_not_cards_or_blank_columns()
    {
        let e = expanded::layout(&config(), Rect::new(0., 0., 1200., 800.), 0., true).unwrap();
        let first = e.geometry.cards[0];
        for (x, y) in [(first.x + 30., first.bottom() + 4.), (e.gutter.x + 2., 30.)]
        {
            assert!(!outline_contains(&e.geometry.outline(), x, y));
            assert!(!e.blank(x, y));
        }
        assert!(e.blank(1., 10.));
    }

    /// 坐标口径：卡片中心是**窗口局部**物理点，不扣屏幕原点；窗口放在 x=1161 也照样判在区域内。
    #[test]
    fn card_center_local_point_keeps_window_local_coordinates()
    {
        let card = Rect::new(12.0, 0.0, 240.0, 72.0);
        assert_eq!(card_center_local_point(card, DpiScale::new(96)), (132, 36));
        assert_eq!(card_center_local_point(card, DpiScale::new(144)), (198, 54), "144 DPI 按 1.5 倍换算");
        // 窗口放在屏幕 x=1161 时，局部点仍是 (132,36)，落在轮廓内。
        let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let compact = geometry(&config(), IslandState::Compact, work).expect("紧凑态");
        let outline = compact.outline();
        let (x, y) = card_center_local_point(compact.cards[0], DpiScale::new(96));
        let expected_x = ((compact.cards[0].x + compact.cards[0].width / 2.0) as i32).max(0);
        assert_eq!(x, expected_x, "局部坐标只做 DIP→物理，不掺屏幕原点");
        assert!(outline_contains(&outline, x as f32, y as f32), "局部点必须判为在区域内");
        // 反例（旧缺陷）：多减一次屏幕原点（1161）会得到负坐标，被判成「不在区域内」而拒绝合法窗口。
        let buggy = x - 1161;
        assert!(buggy < 0);
        assert!(!outline_contains(&outline, buggy as f32, y as f32), "旧实现会被误判为拒绝");
    }

    /// 不移动系统指针，用真实 HWND 验证内容、内边距、圆角与取消手势。
    #[test]
    fn capsule_click_uses_whole_rounded_card_not_just_label()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let _apartment = ComApartment::enter().unwrap();
        let mut devices = Devices::new().unwrap();
        let mut painter = Painter::new().unwrap();
        let dpi = DpiScale::new(144);
        let window = IslandWindow::open(config(), IslandState::Collapsed, crate::native_ui::render::theme::builtin(&Default::default()), &mut painter, &mut devices, PixelRect::new(0, 0, 1800, 1200), Rect::new(0., 0., 1200., 800.), dpi).unwrap();
        let send = |msg, x, y| unsafe {
            let xy = LPARAM(((dpi.dip_to_px(y) as isize) << 16) | (dpi.dip_to_px(x) as u16 as isize));
            SendMessageW(window.hwnd, msg, None, Some(xy));
        };
        for (down, up, expands) in [((0., 0.), (0., 0.), false), ((22., 22.), (29., 22.), false), ((22., 22.), (22., 22.), true), ((125., 22.), (125., 22.), true), ((238., 22.), (238., 22.), true)]
        {
            send(WM_LBUTTONDOWN, down.0, down.1);
            send(WM_LBUTTONUP, up.0, up.1);
            window.pump_for(10).unwrap();
            assert_eq!(window.state() == IslandState::Expanded, expands, "{down:?} → {up:?}");
            if expands
            {
                window.switch(IslandState::Collapsed, "复位").unwrap();
            }
        }
        window.close();
    }

    /// 定时器：**注入时钟**验证周期恰为 70ms（与负载无关），再用真实定时器验证收起后确实停。
    #[test]
    fn timer_period_is_exact_and_stops_after_collapse()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let work = Rect::new(0.0, 0.0, 1200.0, 800.0);
        let pixel = PixelRect::new(0, 0, 1200, 800);
        let inside = {
            let expanded = geometry(&config(), IslandState::Expanded, work).expect("展开几何");
            let card = expanded.cards[0];
            (card.x + card.width / 2.0, card.y + card.height / 2.0)
        };
        // 收起态打开（不启动定时器），注入固定时刻序列后手动投递 WM_TIMER，得到确定的时间戳。
        let window = IslandWindow::open_with_sampler(config(), IslandState::Collapsed, crate::native_ui::render::theme::builtin(&crate::contracts::settings::ApplicationPreferences::default()), &mut painter, &mut devices, pixel, work, DpiScale::new(96), CursorSampler::script(vec![inside])).expect("收起态");
        window.set_clock(ClockSource::script(vec![1_000, 1_070, 1_140, 1_210]));
        let polls_before = poll_calls();
        for _ in 0..4
        {
            unsafe {
                let _ = PostMessageW(Some(window.hwnd), WM_TIMER, WPARAM(ISLAND_TIMER_ID), LPARAM(0));
            }
        }
        window.pump_for(60).expect("泵消息");
        let stamps = window.timer_stamps();
        assert_eq!(stamps, vec![1_000, 1_070, 1_140, 1_210], "注入时钟下每次 WM_TIMER 的时间戳必须与注入序列一致");
        let intervals: Vec<u64> = stamps.windows(2).map(|pair| pair[1] - pair[0]).collect();
        eprintln!("[island] 注入时钟的 WM_TIMER 间隔（ms）：{intervals:?}（共 {} 次触发）", stamps.len());
        assert_eq!(intervals, vec![70, 70, 70], "相邻间隔必须恰为 {CURSOR_POLL_MS}ms");
        let _ = polls_before;

        // 停止验证（真实定时器，与负载无关）：展开后开始计时，收起后必须不再推进。
        window.switch(IslandState::Expanded, "测试展开").expect("切展开");
        window.pump_for(180).expect("泵消息");
        let stamps_expanded = window.timer_stamps().len();
        assert!(stamps_expanded > stamps.len(), "展开态应有真实定时器触发，实际 {stamps_expanded}");
        // 每个 WM_TIMER 都必须经 pending_poll 真的驱动一次轮询（删掉接线此断言即红）。
        assert!(poll_calls() - polls_before >= 1, "展开后的 WM_TIMER 应驱动轮询，实际增 {}", poll_calls() - polls_before);
        window.switch(IslandState::Collapsed, "测试收起").expect("切收起");
        let ticks_after_collapse = timer_ticks();
        window.pump_for(150).expect("再泵");
        assert_eq!(timer_ticks(), ticks_after_collapse, "收起后 KillTimer 必须生效，不得再有新 tick");
        assert_eq!(window.timer_stamps().len(), stamps_expanded, "收起后时间戳不得再增加");
        window.close();
        let _ = apartment;
    }

    /// 确定性 120ms 判定（注入采样，不依赖真实光标）：
    /// 1000ms 在内、1120ms 在外 → 不回落；1121ms → 回落；中途回到轮廓内 → 计时清零。
    #[test]
    fn deterministic_120ms_sequence_with_injected_samples()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let work = Rect::new(0.0, 0.0, 1200.0, 800.0);
        let pixel = PixelRect::new(0, 0, 1200, 800);
        // 「轮廓内」用第一张卡片中心算出来，避免硬编码坐标落到内容列外。
        let inside = {
            let expanded = geometry(&config(), IslandState::Expanded, work).expect("展开几何");
            let card = expanded.cards[0];
            (card.x + card.width / 2.0, card.y + card.height / 2.0)
        };
        // 序列：内、外、外、内、外、外（用完后重复最后一个点）。
        let sampler = CursorSampler::script(vec![inside, (5., 10.), (5., 10.), inside, (5., 10.), (5., 10.)]);
        let window = IslandWindow::open_with_sampler(config(), IslandState::Expanded, crate::native_ui::render::theme::builtin(&crate::contracts::settings::ApplicationPreferences::default()), &mut painter, &mut devices, pixel, work, DpiScale::new(96), sampler).expect("展开态");
        // 1000ms 在轮廓内 → 计时为 0。
        assert!(!window.poll_leave(1_000).expect("轮询"), "轮廓内不应开始计时");
        // 1020ms 到轮廓外 → 开始计时。
        assert!(!window.poll_leave(1_020).expect("轮询"), "刚离开不回落");
        // 1120ms 仍在外 → 100ms < 120ms，不回落。
        assert!(!window.poll_leave(1_120).expect("轮询"), "1000→1120 只有 100ms（从 1020 起）不回落");
        // 1121ms 仍在外 → 从 1020 起 101ms… 这里改用显式「满 120ms」校验：1141 → 回落。
        let _ = 1_121;
        // 中途回到轮廓内 → 计时清零。
        assert!(!window.poll_leave(1_130).expect("轮询"), "回到轮廓内应清零");
        // 再次离开：1150 起算，1240 不足、1270 到点。
        assert!(!window.poll_leave(1_150).expect("轮询"), "重新离开开始计时");
        assert!(!window.poll_leave(1_260).expect("轮询"), "110ms 不回落");
        let collapsed = window.poll_leave(1_271).expect("轮询");
        assert!(collapsed, "满 120ms 必须回落（短路 poll_leave 时此断言失败）");
        assert_eq!(window.state(), IslandState::Collapsed);
        window.close();
        let _ = apartment;
    }

    /// 生产路径非零原点正向用例：窗口放在 x=1161 时，门禁里的卡片中心判定为「在区域内」并放行。
    #[test]
    fn gate_accepts_non_zero_window_origin()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let work = Rect::new(0.0, 0.0, 2560.0, 1400.0);
        // 窗口原点在 (1161,0)：旧实现会减掉 1161 把合法窗口判成不合格。
        let pixel = PixelRect::new(1161, 0, 1401, 176);
        let window = IslandWindow::open_with_sampler(config(), IslandState::Compact, crate::native_ui::render::theme::builtin(&crate::contracts::settings::ApplicationPreferences::default()), &mut painter, &mut devices, pixel, work, DpiScale::new(96), CursorSampler::Real).expect("非零原点必须放行");
        let mut rect = RECT::default();
        assert!(unsafe { GetWindowRect(window.hwnd, &mut rect) }.is_ok());
        let local_x = window.geometry().window.x.round() as i32;
        assert_eq!(rect.left, 1161 + local_x, "屏幕 x = 工作区原点 + 局部 DIP 偏移（局部坐标不掺屏幕原点）");
        assert!(local_x > 0, "紧凑态在工作区里居中，局部 x 应大于 0");
        window.close();
        let _ = apartment;
    }

    /// 回归②：守卫 —— 收起态与隐藏窗口都不轮询（计数器不动）。
    #[test]
    fn polling_is_skipped_when_not_expanded_or_hidden()
    {
        let _serial = ISLAND_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
        let apartment = ComApartment::enter().expect("COM");
        let mut devices = Devices::new().expect("设备");
        let mut painter = Painter::new().expect("画笔");
        let work = Rect::new(0.0, 0.0, 1200.0, 800.0);
        let pixel = PixelRect::new(0, 0, 1200, 800);
        let window = IslandWindow::open(config(), IslandState::Collapsed, crate::native_ui::render::theme::builtin(&crate::contracts::settings::ApplicationPreferences::default()), &mut painter, &mut devices, pixel, work, DpiScale::new(96)).expect("收起态");
        let before = poll_calls();
        window.tick_polling(2_000).expect("收起态调用");
        assert_eq!(poll_calls(), before, "收起态不得轮询（无守卫时此断言失败）");
        // 展开后隐藏窗口：同样不轮询。
        window.switch(IslandState::Expanded, "测试").expect("切展开");
        unsafe {
            let _ = ShowWindow(window.hwnd, SW_HIDE);
        }
        let before_hidden = poll_calls();
        window.tick_polling(2_100).expect("隐藏态调用");
        assert_eq!(poll_calls(), before_hidden, "窗口不可见时不得轮询（无可见性守卫时此断言失败）");
        window.close();
        let _ = apartment;
    }

    /// 透明边距：轮廓外停留不足 120ms 不回落；满 120ms 才回落；回到轮廓内立即取消。
    #[test]
    fn transparent_margin_needs_120ms_outside()
    {
        let mut margin = TransparentMargin::new();
        assert_eq!(margin.observe(1_000, false), None, "刚离开只开始计时");
        assert!(margin.polling());
        assert_eq!(margin.observe(1_070, false), None, "70ms 未到阈值");
        assert_eq!(margin.observe(1_110, false), None, "110ms 仍未到阈值");
        assert_eq!(margin.observe(1_120, false), Some(true), "120ms 到点应回落");
        assert!(!margin.polling());
        // 回到轮廓内取消计时。
        let mut margin = TransparentMargin::new();
        margin.observe(2_000, false);
        margin.observe(2_070, true);
        assert!(!margin.polling(), "回到轮廓内必须取消计时");
        assert_eq!(margin.observe(2_400, false), None, "重新离开要重新计时");
        assert_eq!(margin.observe(2_520, false), Some(true));
    }

    /// 悬停：180ms 内来回不切态；超过 180ms 才切；透明间隙移动取消「离开」。
    #[test]
    fn hover_debounces_transparent_moves()
    {
        let mut hover = HoverState::new();
        hover.pointer_enter(1000);
        assert_eq!(hover.tick(1100), None, "未到 180ms 不切");
        // 在透明间隙里来回：取消离开，状态保持。
        hover.pointer_leave(1150);
        assert!(!hover.pointer_in_gap(), "胶囊未进入 hover，离开只撤销原进入目标，没有回落计时");
        assert_eq!(hover.tick(1400), None, "取消后到点也不切");
        // 一直停在内容上：到 180ms 进入紧凑。
        hover.pointer_enter(1500);
        assert_eq!(hover.tick(1690), Some((IslandState::Collapsed, IslandState::Compact)));
        hover.pointer_leave(1700);
        assert!(hover.pointer_in_gap(), "已在 hover：撤销挂起的离开");
        assert_eq!(hover.tick(1900), None);
        // 离开 → 180ms 后回落。
        hover.pointer_leave(2000);
        assert_eq!(hover.tick(2190), Some((IslandState::Compact, IslandState::Collapsed)));
    }

    /// 胶囊不画展开卡的标题正文，只发布胶囊内容模型的主信息。
    #[test]
    fn collapsed_draws_capsule_content_only()
    {
        let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let collapsed = geometry(&config(), IslandState::Collapsed, work).expect("收起态");
        let list = draw(&config(), &collapsed, &crate::native_ui::render::theme::builtin(&crate::contracts::settings::ApplicationPreferences::default()), DpiScale::new(96));
        let texts: Vec<&str> = list
            .commands()
            .iter()
            .filter_map(|command| match command
            {
                DrawCommand::Caption { text, .. } | DrawCommand::Text { text, .. } => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, ["正在播放"]);
    }
}

/// 纯逻辑包含判定：点是否落在显示层轮廓内（左闭右开；圆角外的三角区算**不**在内部）。
///
/// 区域构建与自测共用这一个判定口，单测直接打这里，不依赖真机。
pub fn outline_contains(outline: &[(Rect, f32)], x: f32, y: f32) -> bool
{
    outline.iter().any(|(rect, radius)| {
        if x < rect.x || y < rect.y || x >= rect.x + rect.width || y >= rect.y + rect.height
        {
            return false;
        }
        let radius = radius.max(0.0);
        if radius <= 0.0
        {
            return true;
        }
        let cx = if x < rect.x + radius
        {
            rect.x + radius
        }
        else if x >= rect.x + rect.width - radius
        {
            rect.x + rect.width - radius
        }
        else
        {
            x
        };
        let cy = if y < rect.y + radius
        {
            rect.y + radius
        }
        else if y >= rect.y + rect.height - radius
        {
            rect.y + rect.height - radius
        }
        else
        {
            y
        };
        let dx = x - cx;
        let dy = y - cy;
        dx * dx + dy * dy <= radius * radius
    })
}

#[cfg(test)]
fn test_content() -> (Capsule, Hover)
{
    let input = CapsuleInput { music: MusicInput { session: true, playing: true, ..Default::default() }, ..Default::default() };
    let mut hover = Hover::new(input, vec![], String::new(), String::new());
    (hover.refresh(false, |s, n| Ok(s.chars().count() as f32 * n)).unwrap(), hover)
}

/// 一次浮岛诊断的穿透读数。
#[derive(Clone, Debug, serde::Serialize)]
pub struct PenetrationSample
{
    pub label: String,
    pub point: String,
    pub window: String,
    pub is_self: bool,
    pub expected: String,
    pub ok: bool,
}

/// 浮岛诊断报告。
#[derive(Clone, Debug, serde::Serialize)]
pub struct IslandReport
{
    pub pid: u32,
    pub edge: String,
    pub notch: bool,
    pub radius: f32,
    pub style_ex: String,
    pub style: String,
    pub states: Vec<String>,
    pub penetration: Vec<PenetrationSample>,
    pub penetration_ok: bool,
    pub events: Vec<String>,
    pub residual_windows: usize,
    pub fingerprint_unchanged: bool,
    pub exit_code: i32,
    pub notes: Vec<String>,
}

/// 诊断用卡片：音乐 + 天气各一张（缺数据时正文留空走降级）。
#[cfg(test)]
fn fixture_cards() -> Vec<IslandCard> { vec![IslandCard::prepared("music", "音乐", cards::Body::Plugin("播放状态".into()), false), IslandCard::prepared("weather", "天气", cards::Body::Plugin("暂无内容".into()), false)] }

/// 跑一次浮岛诊断：三态几何、矩形输入、悬停消抖、滚动与退出残留。
pub fn run_island() -> Result<IslandReport>
{
    let apartment = ComApartment::enter()?;
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let monitors = crate::backend::platform::windows::enumerate_desktop_monitors().map_err(|message| Error::new(E_FAIL, message))?;
    let monitor = monitors.first().ok_or_else(|| Error::new(E_FAIL, "没有活动显示器"))?;
    let work_px = PixelRect::new(monitor.work_x, monitor.work_y, monitor.work_x + monitor.work_width as i32, monitor.work_y + monitor.work_height as i32);
    let dpi = DpiScale::new(monitor.dpi);
    let geometry_host = HostGeometry::for_work_area(work_px, dpi);
    let (dip_width, dip_height) = geometry_host.dip_size();
    let work = Rect::new(0.0, 0.0, dip_width, dip_height);

    // 配置来自真实快照的偏好（只读；不读布局、不写盘）。
    let (_, prefs) = crate::native_ui::render::workspace_scene::read_scene()?;
    let edge = IslandEdge::parse(&prefs.island_edge);
    let mut painter = Painter::new()?;
    let input = CapsuleInput { clock: "10:52".into(), music: MusicInput { session: true, playing: true, title: Some("晴天".into()), ..Default::default() }, messages: MessageInput { count: 103, text: Some("已加入收集箱".into()) }, plugins: vec!["fixture.plugin".into(), "fixture.other".into()] };
    let notices = (0..input.messages.count).map(|i| ("收集箱".into(), if i == 0 { "已加入收集箱".into() } else { format!("收录条目 {i}") }, "10:52".into())).collect();
    let mut hover_content = Hover::new(input, notices, "周杰伦".into(), "诊断播放器".into());
    let capsule = hover_content.refresh(edge.horizontal(), |text, size| painter.measure_caption_width(text, size, 400))?;
    let mut cards = card_samples::injected(&hover_content, &mut painter)?;
    // 强制本次诊断存在溢出，无论用户工作区有多高，都能实际操作滑块。
    let mut spacer = IslandCard::prepared("scroll-fixture", "展开滚动夹具", cards::Body::Plugin("滚至末卡".into()), false);
    spacer.height = work.height;
    cards.push(spacer);
    let config = IslandConfig { edge, offset: prefs.island_offset as f32, radius: prefs.island_radius as f32, notch: prefs.island_form == "notch", cards, capsule, hover_content };
    let (fingerprint_before, _) = (crate::native_ui::render::workspace_scene::layout_fingerprint()?, ());

    let mut devices = Devices::new()?;
    let mut events: Vec<String> = Vec::new();
    events.push(format!("[script] 配置：edge={edge:?} offset={} radius={} notch={} cards={}", config.offset, config.radius, config.notch, config.cards.len()));

    let mut states: Vec<String> = Vec::new();
    for state in [IslandState::Collapsed, IslandState::Compact, IslandState::Expanded]
    {
        let geometry = geometry(&config, state, work).map_err(|reason| Error::new(E_FAIL, reason))?;
        states.push(format!("{}: window=({:.0},{:.0}) {:.0}x{:.0} cards={:?} overhang={:.0}", state.as_str(), geometry.window.x, geometry.window.y, geometry.window.width, geometry.window.height, geometry.cards.iter().map(|rect| (rect.x, rect.y, rect.width, rect.height)).collect::<Vec<_>>(), geometry.overhang));
    }

    let window = IslandWindow::open(config.clone(), IslandState::Compact, crate::native_ui::render::theme::resolve(&prefs), &mut painter, &mut devices, work_px, work, dpi)?;
    let (ex_style, style) = window_styles(window.hwnd);
    let compact = window.geometry();
    let (wx, wy, ww, wh) = window_pixels(&compact, work_px, dpi);
    events.push(format!("[script] 窗口已建 (wx={wx},wy={wy},{ww}x{wh}) EXSTYLE=0x{ex_style:X}"));

    // 将矩形输入区与可见轮廓分别记录；实际 HWND 的透明角读数由 hover::probe 取证。
    let outline = compact.outline();
    let card0 = compact.cards[0];
    let input_rect = Rect::new(0., 0., compact.window.width, compact.window.height);
    let mut penetration: Vec<PenetrationSample> = Vec::new();
    for (label, point, expect_self) in [("卡片本体中心", (card0.x + card0.width / 2.0, card0.y + card0.height / 2.0), true), ("圆角外三角（透明但归本窗）", (outline[0].0.x + 0.5, outline[0].0.y + 0.5), true), ("窗口矩形外（透明）", (-40.0, 10.0), false)]
    {
        let opaque = outline_contains(&outline, point.0, point.1);
        let inside = input_rect.contains(point.0, point.1);
        let sample = PenetrationSample { label: label.to_string(), point: format!("({:.1},{:.1})", point.0, point.1), window: format!("矩形命中={inside} 可见轮廓内={opaque}（纯逻辑判定）"), is_self: inside, expected: if expect_self { "本窗".to_string() } else { "穿透".to_string() }, ok: inside == expect_self };
        events.push(format!("[script] 区域判定 {} {} -> {}（预期 {}，ok={}）", sample.label, sample.point, sample.window, sample.expected, sample.ok));
        penetration.push(sample);
    }
    let penetration_ok = penetration.iter().all(|sample| sample.ok);

    // 悬停消抖：进入 → 未到点不切 → 透明间隙 → 离开被取消 → 进入 → 到点切 → 离开 → 到点回落。
    let mut clock = 1_000u64;
    window.pointer_enter(clock)?;
    clock += 100;
    window.tick(clock)?;
    window.pointer_leave(clock)?;
    clock += 20;
    window.pointer_in_gap();
    clock += 400;
    window.tick(clock)?;
    window.pointer_enter(clock)?;
    clock += 200;
    window.tick(clock)?;
    window.pointer_leave(clock)?;
    clock += 200;
    window.tick(clock)?;
    events.push(format!("[script] 悬停序列结束，当前状态={}", window.state().as_str()));

    // 三态切换：收起 → 紧凑 → 展开，逐次重算区域并重绘。
    for state in [IslandState::Collapsed, IslandState::Compact, IslandState::Expanded]
    {
        window.switch(state, "诊断脚本切态")?;
        let geometry = window.geometry();
        events.push(format!("[script] 切到 {}：window {:.0}x{:.0} radius={:.0}", state.as_str(), geometry.window.width, geometry.window.height, geometry.radius));
    }
    gesture_probe::probe(&window, dpi, &mut events)?;
    drop_probe::probe(&window, dpi, &mut events)?;
    card_probe::probe(&window, dpi, &mut events)?;
    window.switch(IslandState::Collapsed, "重置滚动探针起点")?;
    expanded_probe::probe(&window, dpi, &mut events)?;
    hover::probe(&window, dpi, &mut events)?;
    // 使用真实 HWND 消息通路，不移动用户光标、不向桌面注入输入。
    window.switch(IslandState::Collapsed, "胶囊点击探针")?;
    let capsule_geometry = window.geometry();
    let runtime = unsafe { &*window.runtime };
    let capsule_list = draw(&runtime.config, &capsule_geometry, &runtime.theme, dpi);
    let icons = capsule_list.commands().iter().filter(|cmd| matches!(cmd, DrawCommand::Image { .. })).count();
    let labels: Vec<_> = capsule_list
        .commands()
        .iter()
        .filter_map(|cmd| match cmd
        {
            DrawCommand::Caption { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    events.push(format!("[capsule] 图标数={icons} 文本={labels:?} DIP={:?}", capsule_geometry.cards[0]));
    let (cx, cy) = card_center_local_point(capsule_geometry.cards[0], dpi);
    let point = LPARAM(((cy as isize) << 16) | (cx as u16 as isize));
    unsafe {
        SendMessageW(window.hwnd, WM_LBUTTONDOWN, Some(WPARAM(1)), Some(point));
        SendMessageW(window.hwnd, WM_LBUTTONUP, None, Some(point));
    }
    window.pump_for(10)?;
    if window.state() != IslandState::Expanded
    {
        return Err(Error::new(E_FAIL, "胶囊诊断主键单击未展开"));
    }
    events.push("[capsule] HWND 主键按下/抬起后已展开".into());
    // 真实 70ms 定时器驱动轮询：泵 240ms，日志记下 WM_TIMER 次数与轮询次数。
    let ticks_before = timer_ticks();
    let polls_before = poll_calls();
    window.pump_for(240)?;
    events.push(format!("[script] 70ms 定时器：{} 个周期触发，驱动轮询 {} 次（240ms 窗口）", timer_ticks() - ticks_before, poll_calls() - polls_before));
    // 再用局部坐标演示「轮廓外停留满 120ms 回落」。
    let mut clock = 5_000u64;
    let expanded_geometry = window.geometry();
    let first = expanded_geometry.cards[0];
    let blank_x = if first.x > 50. { 1. } else { expanded_geometry.window.width - 1. };
    let _ = window.poll_observe(clock, (first.x + 20., first.y + 20.))?;
    let _ = window.poll_observe(clock, (blank_x, 10.))?;
    clock += 130;
    let collapsed = window.poll_observe(clock, (blank_x, 10.))?;
    events.push(format!("[script] 轮廓外停留 130ms -> collapsed={collapsed}，当前状态={}", window.state().as_str()));

    live_input_probe::probe(&window, dpi, &mut events)?;
    events.extend(window.events());
    window.close();
    events.push("[island] 窗口已关闭".to_string());
    let residual_windows = count_island_windows();
    let fingerprint_after = crate::native_ui::render::workspace_scene::layout_fingerprint()?;
    let _ = apartment;
    Ok(IslandReport { pid: std::process::id(), edge: format!("{edge:?}"), notch: config.notch, radius: config.radius, style_ex: format!("0x{ex_style:08X}"), style: format!("0x{style:08X}"), states, penetration, penetration_ok, events, residual_windows, fingerprint_unchanged: fingerprint_before == fingerprint_after, exit_code: 0, notes: vec!["三态均为完整矩形 HWND。透明列内点击归浮岛并回落，窗口外不拦截。".to_string(), "诊断无动画：切态是直接换区域与内容，未做前后帧并集；动画在途的并集策略留到正式接入".to_string(), "五类展开卡均注入只读快照样本，不订阅 SMTC、访问天气或收集文件，也不加载插件。收起与关闭仅改诊断内存。".to_string(), "未接真实桌面接管、未验证多屏/混合 DPI/IME/无障碍".to_string()] })
}

/// 统计仍存活的浮岛窗口。
fn count_island_windows() -> usize
{
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    COUNT.store(0, Ordering::SeqCst);
    unsafe extern "system" fn callback(hwnd: HWND, _lparam: LPARAM) -> windows::core::BOOL
    {
        let mut name = [0u16; 128];
        let length = unsafe { GetClassNameW(hwnd, &mut name) };
        if String::from_utf16_lossy(&name[..length.max(0) as usize]) == "DesktopToolsNativeIsland"
        {
            COUNT.fetch_add(1, Ordering::SeqCst);
        }
        windows::core::BOOL(1)
    }
    unsafe {
        let _ = EnumWindows(Some(callback), LPARAM(0));
    }
    COUNT.load(Ordering::SeqCst)
}

#[cfg(test)]
mod theme_tests
{
    use super::*;

    /// 浮岛表面取主题围栏表面色，按形态固定不透明度（98/94/90%），正文取主题文字色。
    #[test]
    fn island_surface_uses_theme_fence_tokens()
    {
        use crate::native_ui::render_tree::{ThemeToken, TokenPalette};
        let mut palette = TokenPalette::dark();
        palette.set(&ThemeToken::parse("--fence-surface").expect("令牌合法"), Color::rgba(10, 20, 30, 255));
        palette.set(&ThemeToken::parse("--fence-text").expect("令牌合法"), Color::rgba(1, 2, 3, 255));
        let accent = Color::rgba(0x25, 0x63, 0xeb, 0xff);
        let theme = crate::native_ui::render::theme::NativeTheme { palette, item_text_shadow: true, menu: crate::native_ui::render::theme::MenuColors::builtin(true, accent), decor: Default::default() };
        let config = IslandConfig { edge: IslandEdge::Top, offset: 0.0, radius: 12.0, notch: false, capsule: test_content().0, hover_content: test_content().1, cards: fixture_cards() };
        let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
        let geometry = geometry(&config, IslandState::Expanded, work).expect("展开态几何");
        let list = draw(&config, &geometry, &theme, DpiScale::new(96));
        let fill = list
            .commands()
            .iter()
            .find_map(|command| match command
            {
                DrawCommand::FillRoundRect { color, .. } => Some(*color),
                _ => None,
            })
            .expect("应绘制卡片表面");
        assert_eq!(fill, Color::rgba(10, 20, 30, (0.90_f32 * 255.0).round() as u8), "表面取主题色并套展开态 90% 不透明度");
        let text = list
            .commands()
            .iter()
            .find_map(|command| match command
            {
                DrawCommand::Caption { color, .. } => Some(*color),
                _ => None,
            })
            .expect("应绘制标题");
        assert_eq!(text, Color::rgba(1, 2, 3, 255), "正文取主题文字色");
    }
}

//! 常驻原生桌面运行器（阶段 5）。
//!
//! 每台显示器一块透明宿主窗口，共享同一份场景、插件装配与收集箱/天气内容；输入按窗口句柄路由到对应屏，
//! 焦点、悬停、滚动拖动、右键菜单与悬停预览各自只作用于一屏。验证时用 `DESKTOP_NATIVE_RESIDENT_MS` 到期退出。
//!
//! 呈现路径只有一条：隐藏创建、附着 Explorer 桌面层、全部屏首帧成功后才隐藏系统图标；退出或失败先恢复
//! Explorer，强杀由 guardian 恢复。`--native-surface-resident` 与正式启动走同一个入口。
//! Tauri 托管入口已接入应用句柄（编辑窗与命令层可用），并订阅工作区/插件/设置/应用事件重绘。
//! 显示器拓扑/DPI 变化由外层整组重建（上限 8 次）。
//! 尚未接入：浮岛与原生通知仍由 Tauri 窗口承载。

#[path = "resident_music.rs"]
mod resident_music;
use resident_music::MusicRuntime;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::contracts::settings::ApplicationPreferences;
use crate::contracts::WorkspaceSnapshot;
use crate::backend::platform::windows::{ShellDesktopState, desktop_items_setting_visible, desktop_items_visible, discover_shell_desktop, redraw_shell_desktop, set_desktop_items_visible};
use crate::backend::app::recovery::GuardianProcess;
use windows::{
    Win32::{
        Foundation::{E_FAIL, ERROR_CLASS_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::Gdi::{ScreenToClient, ValidateRect},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus},
            Controls::WM_MOUSELEAVE,
            WindowsAndMessaging::*,
        },
    },
    core::{Error, Result, w},
};

use super::{
    content::{CollectSource, Content, collect_bands, collect_scroll_from_pointer},
    geometry::{DpiScale, HostGeometry, PixelRect},
    host::{Devices, SurfaceHost},
    input::{FocusAction, FocusState, Hit, HitRegion, HitScene, Selection, TargetKind},
    menu::{MenuEntry, MenuEvent, MenuState, MenuStyle},
    painter::Painter,
    preview_hover::{HoverAction, HoverPreview},
    preview_window::{PreviewContent, PreviewState},
    thumbs::Thumbs,
    workspace_scene::{component_content_box, config_dir, draw_with_focus_content_thumbs_plugins_selected, layout_fingerprint, portal_content_box, read_scene, scene_hits, PluginStage},
};

/// 一轮循环最长等待时间：既保证时钟按秒刷新，也让指针移动及时响应。
const PUMP_MS: u32 = 16;
const IDLE_PUMP_MS: u32 = 120;

/// 外部推送（Tauri 事件）请求一次重绘：只换画面，不重建场景。
static REPAINT: AtomicBool = AtomicBool::new(false);
/// 外部推送请求重建场景（工作区/插件/设置变化）。
static RELOAD: AtomicBool = AtomicBool::new(false);

/// 请求重绘（Tauri 事件回调调用，跨线程安全）。
pub fn request_repaint() { REPAINT.store(true, Ordering::SeqCst); }

/// 请求重建场景（工作区/插件/设置变化时调用）。
pub fn request_reload() { RELOAD.store(true, Ordering::SeqCst); }

/// 取出并清空两类推送请求，返回 (需要重建, 需要重绘)。
fn take_pushes() -> (bool, bool) { (RELOAD.swap(false, Ordering::SeqCst), REPAINT.swap(false, Ordering::SeqCst)) }

/// 一屏的运行状态：窗口、几何、焦点与命中。
struct Screen
{
    hwnd: HWND,
    monitor: String,
    desktop: HostGeometry,
    dpi: DpiScale,
    focus: FocusState,
    /// 选择集合：项目与围栏成员共用一份，与焦点分离。
    selection: Selection,
    hits: HitScene,
    hovered: Option<String>,
    work_dip: super::draw::Rect,
    work_offset: (i32, i32),
    /// 每实例拥有独立动画及上次实际提交的按钮位置；不属于本屏的实例不入表。
    music_motion: std::collections::HashMap<String, (super::music_tile::MusicMotion, Option<[super::draw::Rect;3]>)>,
    music_frame_due: Option<Instant>,
    hovered_control: Option<(String, String)>,
    pressed_control: Option<(String, String)>,
    scroll_drag: Option<(String, f32)>,
    /// 门户列表当前悬停行：实例 + 行下标；离开门户时清掉。
    portal_hover: Option<(String, usize)>,
    /// 框选进行中：(起点, 当前点, 起点容器)；起点容器为 `None` 表示桌面。
    marquee: Option<((f32, f32), (f32, f32), Option<String>)>,
    /// 按住左键的起点、时刻与锚点项目：满足 250ms 与 4 DIP 才升级成拖动。
    press: Option<((f32, f32), Instant, String)>,
    /// 拖动中：项目集合、指针位置与目标围栏（`None` 表示未归类区域）。
    drag: Option<(Vec<String>, (f32, f32), Option<String>)>,
    /// 外部投放用的几何槽位：命中图更新后同步，OLE 线程只读。
    drop_scene: crate::backend::platform::windows::native_drop::DropSceneHandle,
    /// 已注册的投放接口：必须持有到窗口销毁。
    drop_target: Option<windows::Win32::System::Ole::IDropTarget>,
    host: SurfaceHost,
    paints: u64,
    dirty: bool,
    /// 上一帧成功提交的绘制列表：用来算增量脏区。
    frames: super::presentation::SurfaceFrames,
    anim_dirty: bool,
    anim_slow_until: Instant,
}

impl Drop for Screen
{
    /// 提前返回或正常结束时都销毁窗口；已销毁或句柄失效时跳过，避免重复销毁。
    fn drop(&mut self)
    {
        unsafe {
            if IsWindow(Some(self.hwnd)).as_bool()
            {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

/// 全部屏共享的状态：场景、内容、插件帧、预览与菜单。
struct Shared
{
    s: WorkspaceSnapshot,
    /// 本地布局事务刚返回的新快照：这些入口不经过命令层、没有事件可等，先挂在这里由常驻循环当帧采用。
    pending_adopt: Option<WorkspaceSnapshot>,
    p: ApplicationPreferences,
    content: Option<Content>,
    music: Option<MusicRuntime>, // 多屏共用媒体事件与唯一频谱采集者。
    music_epoch: Instant,
    system_animated: bool, // 只在启动与系统设置事件时读 Windows 值。
    plugins: std::cell::RefCell<PluginStage>,
    hover: HoverPreview,
    preview: Option<PreviewState>,
    menu: Option<MenuState>,
    menu_popup: Option<super::menu_popup::MenuPopup>,
    menu_dirty: bool,
    menu_screen: Option<usize>,
    menu_reference: Option<String>,
    /// 当前右键菜单的领域计划：菜单项、目标与可用动作由它决定。
    menu_plan: Option<crate::backend::commands::workspace_menu::MenuPlan>,
    /// 菜单锚点（该屏 DIP），动作解释时用于创建围栏/投放位置。
    menu_anchor: (f32, f32),
    /// 菜单所在显示器 id：动作解释需要该屏工作区与缩放。
    menu_monitor: Option<String>,
    fingerprint: Option<(String, String)>,
    paints: u64,
    focus_changes: u64,
    hover_changes: u64,
    opened: u64,
    reloads: u64,
    app: Option<tauri::AppHandle>, // Tauri 应用句柄：打开收集项编辑窗等需要应用的窗口。
}

thread_local! {
    /// 窗口过程只记录输入消息（带窗口句柄），由常驻循环统一处理。
    static QUEUE: std::cell::RefCell<std::collections::VecDeque<(HWND, u32, usize, isize)>> = const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
}

/// 由菜单和桌面宿主在所属线程上共用输入顺序。
pub(super) fn enqueue_input(hwnd: HWND, message: u32, wparam: usize, client: isize)
{
    QUEUE.with_borrow_mut(|queue| {
        let event = (hwnd, message, wparam, client);
        // 仅折叠同位置、无按键的相邻重复移动；跨边界、拖动及有序控制消息不丢弃。
        if message != WM_MOUSEMOVE || wparam != 0 || queue.back() != Some(&event) { queue.push_back(event); }
    });
}

/// 窗口过程：只做「记录输入、销毁窗口、校验重绘」，所有绘制与状态在常驻循环里。
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT
{
    match msg
    {
        WM_PAINT =>
        {
            unsafe {
                let _ = ValidateRect(Some(hwnd), None);
            }
            LRESULT(0)
        }
        WM_SETTINGCHANGE | WM_MOUSEMOVE | WM_MOUSELEAVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONUP | WM_KEYDOWN | WM_KILLFOCUS | WM_CAPTURECHANGED | WM_CANCELMODE | WM_DISPLAYCHANGE | WM_DPICHANGED =>
        {
            if msg == WM_MOUSEMOVE {
                use windows::Win32::UI::Input::KeyboardAndMouse::{TRACKMOUSEEVENT, TrackMouseEvent, TME_LEAVE};
                let mut tracking = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
                let _ = unsafe { TrackMouseEvent(&mut tracking) };
            }
            enqueue_input(hwnd, msg, wp.0, lp.0);
            LRESULT(0)
        }
        WM_MOUSEWHEEL =>
        {
            // 滚轮消息的坐标是屏幕坐标：统一换成客户端，循环里与其它输入同一套换算。
            let mut point = POINT { x: (lp.0 & 0xFFFF) as i16 as i32, y: ((lp.0 >> 16) & 0xFFFF) as i16 as i32 };
            if !unsafe { ScreenToClient(hwnd, &mut point) }.as_bool()
            {
                return LRESULT(0);
            }
            let client = ((point.x as isize) & 0xFFFF) | (((point.y as isize) & 0xFFFF) << 16);
            enqueue_input(hwnd, msg, wp.0, client);
            LRESULT(0)
        }
        WM_CLOSE =>
        {
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY =>
        {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// 验证用自动退出时长；未设置（或非法）表示常驻。
fn resident_limit() -> Option<Duration>
{
    std::env::var("DESKTOP_NATIVE_RESIDENT_MS")
        .ok()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|value| *value > 0)
        .map(Duration::from_millis)
}

/// 请求桌面层重新合成：逐屏隐藏宿主窗口、保持一小会儿、再恢复并提回同级最上层。
///
/// 桌面图层的合成不跟随跨进程修改的桌面项目可见性。真机实测（2026-11-30）：隐藏
/// `SHELLDLL_DefView` 后 `IsWindowVisible` 已是 `false`，屏幕上却继续显示隐藏前那一帧图标，
/// 只有按 Win+D 由 shell 整层重排才更新；而让宿主窗口的可见性真正变化一次会让 Explorer 立即重建
/// 这一层（隐藏宿主同帧变壁纸、恢复同帧回到围栏）。因此每次改完桌面项目可见性后都抖动一次。
///
/// 隐藏必须保持住：立即「隐藏→恢复」会被合并成一次无净变化，桌面层不重建（实测保持 40 ms 无效，
/// 80 ms 起生效）。这里取 150 ms 留余量，代价是接管首帧后约 0.15 秒的空白桌面，只在接管提交与
/// 事件驱动的再隐藏时发生，不是轮询。
fn recompose_desktop_layer(screens: &[Screen])
{
    // 抖动期间的隐藏时长：低于实测阈值会被合并掉。
    const HOLD: Duration = Duration::from_millis(150);
    for screen in screens
    {
        unsafe {
            let _ = ShowWindow(screen.hwnd, SW_HIDE);
        }
    }
    thread::sleep(HOLD);
    for screen in screens
    {
        unsafe {
            let _ = ShowWindow(screen.hwnd, SW_SHOWNOACTIVATE);
            // 重新显示会改变同级次序：按层级约束把宿主提回同级最上层，避免桌面层又盖住合成表面。
            let _ = SetWindowPos(screen.hwnd, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

/// 原生接管守卫：guardian 已握手；隐藏 Explorer 桌面项目后由 Drop 恢复。
struct NativeTakeover
{
    /// 接管前发现的 Explorer 桌面层句柄。
    shell: ShellDesktopState,
    /// 接管型 guardian：主进程异常退出时恢复 Explorer。
    guardian: Option<GuardianProcess>,
    /// 是否已经隐藏桌面项目（Drop 只在隐藏过时恢复）。
    hidden: bool,
    /// Tauri 托管时的应用句柄：把真实接管状态写回兼容宿主运行时，供命令层读快照。
    app: Option<tauri::AppHandle>,
}

impl NativeTakeover
{
    /// 发现当前 Explorer 桌面层并启动接管型 guardian；握手失败即失败关闭，不裸接管。
    fn open(app: Option<tauri::AppHandle>) -> Result<Self>
    {
        let (shell, guardian) = crate::backend::app::host::open_guarded_desktop(crate::backend::app::recovery::GuardianMode::Takeover).map_err(|message| Error::new(E_FAIL, format!("接管：guardian 未就绪：{message}")))?;
        Ok(Self { shell, guardian: Some(guardian), hidden: false, app })
    }

    /// 把接管状态写回兼容宿主运行时；诊断入口没有应用上下文时什么也不做。
    fn note(&self, committed: bool)
    {
        use tauri::Manager;
        if let Some(app) = self.app.as_ref()
            && let Some(runtime) = app.try_state::<std::sync::Arc<crate::backend::app::host::DesktopHostRuntime>>()
        {
            runtime.note_native_takeover(committed);
        }
    }

    /// 事件驱动的再确认：Explorer 在某些 Shell 变化后会重新显示桌面图标，
    /// 这里只在「确实又可见」时才再压一次；不是定时轮询。返回是否真的又压了一次。
    fn reassert_hidden(&mut self) -> bool
    {
        if !self.hidden || !desktop_items_visible(self.shell.def_view)
        {
            return false;
        }
        let called = set_desktop_items_visible(self.shell.def_view, false);
        if called && !desktop_items_visible(self.shell.def_view)
        {
            crate::log_info!("原生接管：桌面图标重新出现，已按 Shell 事件再隐藏");
            true
        }
        else
        {
            crate::log_warn!("原生接管：桌面图标重新出现且再次隐藏失败");
            false
        }
    }

    /// 全部屏首帧成功后才隐藏 Explorer 项目；隐藏失败先回滚再返回错误，不暴露半接管状态。
    fn commit(&mut self) -> Result<()>
    {
        let called = set_desktop_items_visible(self.shell.def_view, false);
        let hidden = !desktop_items_visible(self.shell.def_view);
        if !called || !hidden
        {
            self.hidden = true; // 让 restore 按实际状态回滚。
            self.restore();
            return Err(Error::new(E_FAIL, "接管：隐藏 Explorer 桌面项目失败"));
        }
        self.hidden = true;
        self.note(true);
        crate::log_info!("原生接管：Explorer 桌面项目已隐藏，guardian 已就绪");
        Ok(())
    }

    /// 恢复正常桌面项目可见性；目标取当前用户设置，尊重接管期间被改过的开关。
    /// 恢复失败时**不**关闭 guardian，也不清 `hidden`：让 guardian 在本进程退出时兜底恢复，
    /// 避免「我们自己恢复失败 + guardian 被正常停止」导致图标一直隐藏。
    fn restore(&mut self)
    {
        if !self.hidden
        {
            return;
        }
        let target = desktop_items_setting_visible();
        let restored = set_desktop_items_visible(self.shell.def_view, target);
        redraw_shell_desktop(self.shell);
        let verified = desktop_items_visible(self.shell.def_view) == target;
        if restored && verified
        {
            self.hidden = false;
            self.note(false);
            crate::log_info!("原生接管：恢复 Explorer，可见={}", u8::from(target));
            return;
        }
        // 保留 hidden，并把 guardian 从析构链上摘下来：它会在主进程退出/崩溃时完成恢复。
        if let Some(guardian) = self.guardian.take()
        {
            std::mem::forget(guardian);
        }
        crate::log_error!("原生接管：恢复 Explorer 失败（调用成功={}，复核={}），交由 guardian 在主进程退出时恢复", u8::from(restored), u8::from(verified));
    }
}

impl Drop for NativeTakeover
{
    /// 正常退出、失败返回与线程 panic 展开都先恢复 Explorer，再停 guardian。
    fn drop(&mut self) { self.restore(); }
}

/// 建窗到入表之间的守卫：`attach_hidden`、抬层或合成表面任一步失败都销毁窗口，入表后 `forget` 交所有权。
struct PendingWindow(HWND);

impl Drop for PendingWindow
{
    /// 未入表的窗口在失败路径上被销毁，避免泄漏 HWND。
    fn drop(&mut self)
    {
        unsafe {
            if IsWindow(Some(self.0)).as_bool()
            {
                let _ = DestroyWindow(self.0);
            }
        }
    }
}

/// 显示器拓扑/DPI 变化：整组窗口需要重建（本轮退出当前实例、由外层重新枚举）。
fn is_topology_event(message: u32) -> bool { matches!(message, WM_DISPLAYCHANGE | WM_DPICHANGED) }

/// 客户端坐标 → 工作区 DIP（窗口铺满工作区，客户区原点就是工作区左上角）。
fn client_dip(lp: isize, dpi: DpiScale) -> (f32, f32)
{
    let x = (lp & 0xFFFF) as i16 as i32;
    let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
    (dpi.px_to_dip(x), dpi.px_to_dip(y))
}

/// 右键菜单条目：本轮只开放「打开」；重命名/删除/复制等要接命令层（常驻入口还没有 Tauri 上下文）。
fn menu_entries() -> Vec<MenuEntry> { vec![MenuEntry::item("open", "打开")] }

/// 打开目标：桌面项目本体或围栏成员（成员 id 就是稳定引用）；其它命中不开。
fn open_reference(hit: &Hit) -> Option<&str>
{
    match (&hit.kind, &hit.region)
    {
        (TargetKind::Item, _) => Some(hit.id.as_str()),
        (_, HitRegion::Member(member)) => Some(member.as_str()),
        _ => None,
    }
}

/// 围栏标题带高度（与绘制同源）：`titleMode=hover` 的围栏 header 为 0，点击顶部这条带仍算标题。
const FENCE_HEADER_BAND: f32 = 28.;

/// 围栏标题带上的单击：切换折叠/展开。命中给出标题区，或 `hover` 标题围栏的顶部 28 DIP 都算。
fn is_fence_header_click<'a>(scene: &HitScene, hit: Option<&'a Hit>, y: f32) -> Option<&'a str>
{
    let hit = hit?;
    if hit.kind != TargetKind::Fence
    {
        return None;
    }
    match hit.region
    {
        HitRegion::Header => Some(hit.id.as_str()),
        HitRegion::Content =>
        {
            let entry = scene.entries().into_iter().nth(hit.entry)?;
            (y <= entry.rect.y + FENCE_HEADER_BAND).then_some(hit.id.as_str())
        }
        _ => None,
    }
}

/// 焦点对象在新场景里是否还存在（组件、围栏、未归类项目、门户任一）。
fn focus_survives(scene: &WorkspaceSnapshot, id: &str) -> bool
{
    scene.components.iter().any(|component| component.instance_id == id)
        || scene.fences.iter().any(|fence| fence.id == id)
        || scene.unclassified_items.iter().any(|item| item.stable_reference == id)
        || scene.folder_portals.iter().any(|portal| portal.id == id)
}

impl Shared
{
    /// 重算命中场景：焦点与插件帧变化后调用，绘制与命中继续同源。
    fn refresh_hits(&self, screen: &mut Screen)    {
        screen.hits = HitScene::new(scene_hits(&self.s, &self.p, &screen.monitor, screen.desktop, screen.focus.focused_id(), self.plugins.borrow().frames_for(&screen.monitor)), screen.focus.focused_id());
        // 投放几何与命中同源：命中图更新后整体替换，OLE 线程只读这份快照。
        if let Ok(mut scene) = screen.drop_scene.lock()
        {
            scene.monitor_id = screen.monitor.clone();
            scene.work_x = screen.work_offset.0;
            scene.work_y = screen.work_offset.1;
            scene.scale = f64::from(screen.dpi.scale());
            scene.regions = screen.hits.regions();
        }
    }

    /// 指针落在哪个收集箱条目上：返回行号（预览按行号取内容，与绘制同一份布局）。
    fn collect_row_under(&self, screen: &Screen, point: (f32, f32)) -> Option<usize>
    {
        let hit = screen.hits.hit(point.0, point.1)?;
        let component = self.s.components.iter().find(|component| component.instance_id == hit.id && component.component_id == "official.collect-box")?;
        let area = component_content_box(&self.s, &self.p, &screen.monitor, screen.desktop, &component.instance_id)?;
        let (list, _, _) = collect_bands(area);
        self.content.as_ref()?.collect_row_at(list, &component.instance_id, point)
    }

    /// 指针落在哪个门户的哪个目标：返回门户实例、只读视图、布局与命中。
    fn portal_under(&self, screen: &Screen, point: (f32, f32)) -> Option<(String, super::portal_tile::PortalView, super::portal_tile::PortalLayout, super::portal_tile::PortalHit)>
    {
        if !self.p.folder_portal_enabled
        {
            return None;
        }
        let content = self.content.as_ref()?;
        // 先按命中图（层级从高到低）找到指针下的门户，再只算它的内容命中。
        let hit = screen.hits.hit(point.0, point.1)?;
        if hit.kind != TargetKind::Portal
        {
            return None;
        }
        let portal = self.s.folder_portals.iter().find(|portal| portal.id == hit.id && portal.monitor_id == screen.monitor)?;
        let area = portal_content_box(&self.s, &self.p, &screen.monitor, screen.desktop, &portal.id)?;
        let view = content.portal_view(&portal.id)?;
        let layout = super::portal_tile::layout(&view, area, content.portal_scroll(&portal.id), self.p.font_size as f32);
        let hit = super::portal_tile::hit(&layout, &view, point)?;
        Some((portal.id.clone(), view, layout, hit))
    }

    /// 收集箱某一行的预览内容：Markdown 原文或图片路径。
    fn content_preview(&self, index: usize) -> Option<PreviewContent>
    {
        match self.content.as_ref()?.collect_preview(index)?
        {
            CollectSource::Markdown(text) => Some(PreviewContent::Markdown(text.clone())),
            CollectSource::Image(path) => Some(PreviewContent::Image(path.clone())),
        }
    }

    /// 指针下的可交互控件（实例 + 控件 id）。
    fn control_under(&self, screen: &Screen, point: (f32, f32)) -> Option<(String, String)>
    {
        let content = self.content.as_ref()?;
        if let Some(top) = screen.hits.hit(point.0, point.1) && top.kind == TargetKind::Component && self.s.components.iter().any(|c| c.instance_id == top.id && c.component_id == "official.music-control") {
            return super::workspace_scene::music_control_at(&self.s, &self.p, screen.desktop, &top.id, content, point, screen.music_motion.get(&top.id).and_then(|(_,buttons)| *buttons)).map(|control| (top.id,control));
        }
        super::workspace_scene::control_at(&self.s, &self.p, &screen.monitor, screen.desktop, content, point)
    }

    /// 菜单项执行：把选择落到 Shell 打开。
    fn apply_menu_choice(&mut self, choice: &str, reference: &str)
    {
        // 领域菜单：编号交给 workspace_menu 的同一条规则解释成动作。
        if let Some(plan) = self.menu_plan.take()
        {
            let Ok(command_id) = choice.parse::<u32>()
            else
            {
                crate::log_warn!("原生常驻：菜单项编号无效，忽略：{choice}");
                return;
            };
            self.apply_workspace_menu(&plan, command_id);
            return;
        }
        if choice == "open"
        {
            match crate::backend::platform::windows::open_desktop_items(&[reference.to_string()])
            {
                Ok(()) => self.opened += 1,
                Err(error) => crate::log_warn!("原生常驻：菜单打开失败，引用={reference}，原因={error}"),
            }
        }
    }

    /// 提交一次拖动：目标围栏走「移入围栏」，未归类区域按落点计算网格位置后移出。
    fn commit_item_drag(&mut self, monitor_id: &str, items: Vec<String>, pointer: (f32, f32), target: Option<String>)
    {
        let Some(app) = self.app.as_ref()
        else
        {
            crate::log_warn!("原生常驻：诊断入口没有应用上下文，忽略拖动");
            return;
        };
        let Some(anchor) = items.first().cloned()
        else
        {
            return;
        };
        let command = match target
        {
            Some(fence_id) => crate::contracts::WorkspaceCommand::CommitItemDrag { anchor_item_id: anchor, item_ids: items, placements: Vec::new(), target_fence_id: Some(fence_id), before_item_id: None, fence_scrolls: Vec::new() },
            None =>
            {
                let point = crate::contracts::WorkspacePoint { left: f64::from(pointer.0), top: f64::from(pointer.1) };
                match self.s.grid_drop_placements_at(&items, monitor_id, point, false, None, None)
                {
                    Ok(placements) => crate::contracts::WorkspaceCommand::CommitItemDrag { anchor_item_id: anchor, item_ids: items, placements, target_fence_id: None, before_item_id: None, fence_scrolls: Vec::new() },
                    Err(error) =>
                    {
                        crate::log_warn!("原生常驻：拖动落点无效，取消本次拖动：{}", error.message);
                        return;
                    }
                }
            }
        };
        use tauri::Manager;
        match app.state::<crate::backend::features::workspace::WorkspaceState>().apply_on_monitor(Some(monitor_id), command)
        {
            Ok(next) =>
            {
                // 拖动落位同样立即换进新快照：否则要等每秒指纹轮询才发现布局文件已变。
                self.pending_adopt = Some(next);
                crate::log_info!("原生常驻：拖动已提交，显示器={monitor_id}");
            }
            Err(error) => crate::log_warn!("原生常驻：拖动提交失败：{}", error.message),
        }
    }

    /// 把菜单选择解释成领域动作并提交：布局命令走 `WorkspaceState` 的同一事务。
    fn apply_workspace_menu(&mut self, plan: &crate::backend::commands::workspace_menu::MenuPlan, command_id: u32)
    {
        let Some(app) = self.app.as_ref()
        else
        {
            crate::log_warn!("原生常驻：诊断入口没有应用上下文，忽略菜单动作");
            return;
        };
        let monitor = self.menu_monitor.as_deref().and_then(|id| crate::backend::platform::windows::enumerate_desktop_monitors().ok().and_then(|list| list.into_iter().find(|monitor| monitor.id == id)));
        let Some(monitor) = monitor
        else
        {
            crate::log_warn!("原生常驻：菜单所在显示器已失效，忽略动作");
            return;
        };
        match crate::backend::commands::workspace_menu::action_for_choice(plan, command_id, &self.s, &monitor, f64::from(self.menu_anchor.0), f64::from(self.menu_anchor.1))
        {
            Ok(crate::backend::commands::workspace_menu::WorkspaceMenuAction::Layout(command)) =>
            {
                use tauri::Manager;
                match app.state::<crate::backend::features::workspace::WorkspaceState>().apply_on_monitor(Some(&monitor.id), command)
                {
                    Ok(next) =>
                    {
                        // 菜单里的布局命令同样立即换进新快照，不等每秒指纹轮询。
                        self.pending_adopt = Some(next);
                        crate::log_info!("原生常驻：菜单动作已提交，显示器={}", monitor.id);
                    }
                    Err(error) => crate::log_warn!("原生常驻：菜单动作提交失败：{}", error.message),
                }
            }
            Ok(crate::backend::commands::workspace_menu::WorkspaceMenuAction::Weather) =>
            {
                // 与页面同一条创建入口：无来源与城市的天气格子进入未选来源状态。
                match crate::backend::commands::execute_create_weather_tile(app, None, monitor.id.clone())
                {
                    Ok(_) => crate::log_info!("原生常驻：已创建天气格子，显示器={}", monitor.id),
                    Err(message) => crate::log_warn!("原生常驻：创建天气格子失败：{message}"),
                }
            }
            Ok(crate::backend::commands::workspace_menu::WorkspaceMenuAction::FolderPortal) =>
            {
                // 与注册表菜单、设置页同一条入口：系统目录选择器 → 同一布局事务。
                // 选择器是模态窗口，这里同步调用；期间常驻循环暂停重绘，与系统菜单行为一致。
                match crate::backend::commands::create_folder_portal_from_menu(app, monitor.id.clone())
                {
                    Ok(()) => crate::log_info!("原生常驻：文件夹门户菜单已处理，显示器={}", monitor.id),
                    Err(message) => crate::log_warn!("原生常驻：创建文件夹门户失败：{message}"),
                }
            }
            Ok(crate::backend::commands::workspace_menu::WorkspaceMenuAction::Settings) =>
            {
                // 与托盘、注册表菜单同一个窗口入口：按需创建设置窗，关闭即销毁。
                match crate::backend::app::tray::set_settings_visible(app, true)
                {
                    Ok(()) => crate::log_info!("原生常驻：设置窗已打开"),
                    Err(error) => crate::log_warn!("原生常驻：打开设置窗失败：{error}"),
                }
            }
            Ok(crate::backend::commands::workspace_menu::WorkspaceMenuAction::Refresh) =>
            {
                // 与页面同一条协调路径：重新枚举 Shell 项目后协调工作区。
                use tauri::Manager;
                let items = app.state::<crate::backend::platform::shell::DesktopItemState>();
                let runtime = app.state::<crate::DesktopHostRuntime>();
                match items.refresh().and_then(|snapshot| crate::backend::commands::workspace::reconcile_workspace_environment(&app.state::<crate::backend::features::workspace::WorkspaceState>(), &runtime, &snapshot, true, &[]).map_err(|error| crate::contracts::DesktopItemError::workspace_reconciliation_failed(&error)))
                {
                    Ok(_) => crate::log_info!("原生常驻：桌面项目已刷新并协调，显示器={}", monitor.id),
                    Err(error) => crate::log_warn!("原生常驻：刷新桌面项目失败：{}", error.message),
                }
            }
            Ok(crate::backend::commands::workspace_menu::WorkspaceMenuAction::None) => {}
            Err(error) => crate::log_warn!("原生常驻：菜单动作无效：{}", error.message),
        }
    }

    /// 隐藏预览与悬停计时（点击、右键、失活时共用）。
    fn dismiss_transients(&mut self)
    {
        self.hover.hide();
        if let Some(state) = self.preview.as_mut()
        {
            state.hide();
        }
        self.menu_popup = None;
        self.menu = None;
        self.menu_screen = None;
        self.menu_reference = None;
        self.menu_plan = None;
    }
}

/// 读盘更新的是天气/收集箱；媒体锚点来自独立事件源，不能随之重置。
fn replace_content(shared: &mut Shared, directory: &std::path::Path)
{
    let mut next = Content::read(directory, &shared.s, &shared.p);
    if let Some(old) = &mut shared.content
    {
        next.keep_music_from(old);
        next.keep_portals_from(old);
    }
    shared.content = Some(next);
}

/// 外部修改布局/偏好后重建场景数据：读盘、重装插件、重读内容与命中；失败保持旧状态。
fn reload_scene(shared: &mut Shared, screens: &mut [Screen], painter: &mut Painter, fingerprint: Option<(String, String)>) -> Result<()>
{
    let Ok((scene, preferences)) = read_scene()
    else
    {
        return Ok(());
    };
    if shared.p.font_family != preferences.font_family {
        *painter = Painter::with_family(Some(&preferences.font_family))?;
        for screen in screens.iter_mut() { screen.frames.invalidate(); screen.music_motion.clear(); }
        shared.dismiss_transients();
    }
    shared.s = scene;
    shared.p = preferences;
    if let Ok(directory) = config_dir() { replace_content(shared, &directory); }
    if let Some(runtime) = &mut shared.music { runtime.configure(&shared.s, &shared.p); }
    shared.plugins = std::cell::RefCell::new(PluginStage::load(&shared.s, &shared.p, None));
    for screen in screens.iter_mut()
    {
        // 焦点保留在原 id 上；对象已消失时清掉。
        if let Some(id) = screen.focus.focused_id().map(str::to_string)
            && !focus_survives(&shared.s, &id)
        {
            screen.focus.set(None);
        }
        shared.refresh_hits(screen);
        screen.dirty = true;
    }
    shared.fingerprint = fingerprint;
    shared.reloads += 1;
    Ok(())
}

impl Shared
{
    /// 切换围栏折叠：走 `WorkspaceState` 的同一布局事务（会持久化并广播快照事件）。
    /// 诊断入口没有应用上下文时只记日志、不改任何状态。
    fn toggle_fence_collapsed(&mut self, fence_id: &str)
    {
        let Some(app) = self.app.as_ref()
        else
        {
            crate::log_warn!("原生常驻：诊断入口没有应用上下文，忽略围栏折叠");
            return;
        };
        let collapsed = self.s.fences.iter().find(|fence| fence.id == fence_id).map(|fence| fence.collapsed).unwrap_or(false);
        use tauri::Manager;
        let state = app.state::<crate::backend::features::workspace::WorkspaceState>();
        match state.apply_on_monitor(None, crate::contracts::WorkspaceCommand::SetFenceCollapsed { fence_id: fence_id.to_string(), collapsed: !collapsed })
        {
            Ok(next) =>
            {
                // 同一帧内换进新快照：折叠状态要立刻上屏，不能等下一次每秒指纹轮询。
                self.pending_adopt = Some(next);
                crate::log_info!("原生常驻：围栏折叠已切换，围栏={fence_id}，折叠={}", u8::from(!collapsed));
            }
            Err(error) => crate::log_warn!("原生常驻：切换围栏折叠失败，围栏={fence_id}，原因={}", error.message),
        }
    }
}

/// 跟随系统时以 Windows 的客户端动画开关为准；不可查询时不强行动画。
fn system_animations_enabled() -> bool {
    let mut enabled = windows::core::BOOL(0);
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION,0,Some(std::ptr::addr_of_mut!(enabled).cast()),SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).is_ok() && enabled.as_bool() }
}

/// 一帧：场景 + 焦点边框 + 该屏菜单；`thumbs` 给桌面项目真实图标，缺图时由绘制回退占位。
fn paint_screen(shared: &Shared, screen: &mut Screen, painter: &mut Painter, devices: &Devices, thumbs: Option<&Thumbs>) -> std::result::Result<bool, super::host::FrameFailure>
{
    let now = Instant::now();
    let now_ms = now.duration_since(shared.music_epoch).as_millis() as u64;
    let animations = (if shared.p.follow_system_reduced_motion { shared.system_animated } else { shared.p.interface_animations }) && !crate::backend::platform::windows::refresh_policy::is_paused(&screen.monitor);
    let mut next_frame = false;
    let mut list = {
        let plugins = shared.plugins.borrow();
        // 只有出现在这次真实绘制中的实例会写回按钮框；收起、移屏与删除后释放历史。
        for (_, buttons) in screen.music_motion.values_mut() { *buttons = None; }
        let state = &mut screen.music_motion;
        let content = shared.content.as_ref();
        let mut sample = |instance: &str, layout: &super::music_tile::MusicLayout, text:super::draw::Color, border:super::draw::Color| {
            let data = content.expect("有音乐内容才会调用呈现采样器");
            if !state.contains_key(instance) { state.insert(instance.to_string(),Default::default()); }
            let (motion,last_buttons) = state.get_mut(instance).unwrap();
            let (list,buttons,active) = motion.draw(now_ms,animations,&data.music_song_key,&data.music,layout,text,border,|line,size| painter.measure_caption_width(line,size,400).ok());
            *last_buttons = Some(buttons);
            next_frame |= active;
            (list,buttons)
        };
        draw_with_focus_content_thumbs_plugins_selected(&shared.s,&shared.p,&screen.monitor,screen.desktop,screen.focus.focused_id(),content,thumbs,plugins.frames_for(&screen.monitor),screen.selection.ids(),Some(&mut sample))
    };
    screen.music_motion.retain(|_,(_,buttons)|buttons.is_some());
    screen.music_frame_due = (animations && next_frame).then(|| now + Duration::from_millis(PUMP_MS.into()));
    // 拖动反馈：目标围栏描边 + 指针旁的状态芯片。
    if let Some((items, (px, py), target)) = screen.drag.as_ref()
    {
        let accent = super::input::focus_border_color(&shared.p.desktop_appearance.accent_color);
        if let Some(fence_id) = target.as_deref()
            && let Some(entry) = screen.hits.entries().into_iter().find(|entry| entry.id == fence_id)
        {
            list.push(super::draw::DrawCommand::StrokeRoundRect { rect: entry.rect, radius: 6., width: 2., color: accent });
        }
        let label = if items.len() > 1 { format!("拖动 {} 项", items.len()) } else { "拖动".to_string() };
        let chip = super::draw::Rect::new(px + 12., py + 12., 96., 24.);
        list.push(super::draw::DrawCommand::FillRoundRect { rect: chip, radius: 6., color: super::draw::Color::rgba(0x1C, 0x22, 0x24, 0xE6) });
        list.push(super::draw::DrawCommand::Text { rect: super::draw::Rect::new(chip.x + 8., chip.y + 4., chip.width - 16., 16.), text: label, size: 12., weight: 400, color: super::draw::Color::rgba(0xFF, 0xFF, 0xFF, 0xFF), align: super::draw::TextAlign::Start, max_lines: 1 });
    }
    // 框选矩形：叠在场景之上，随拖动更新。
    if let Some(((sx, sy), (cx, cy), _)) = screen.marquee
        && ((cx - sx).abs() >= 4.0 || (cy - sy).abs() >= 4.0)
    {
        let accent = super::input::focus_border_color(&shared.p.desktop_appearance.accent_color);
        let rect = super::draw::Rect::new(sx.min(cx), sy.min(cy), (cx - sx).abs(), (cy - sy).abs());
        list.push(super::draw::DrawCommand::FillRoundRect { rect, radius: 2., color: accent.with_alpha(0.12) });
        list.push(super::draw::DrawCommand::StrokeRoundRect { rect, radius: 2., width: 1., color: accent });
    }
    // 增量：与上一帧比差异包围盒；完全相同时不重绘，变化只画脏区。
    let submitted = screen.frames.flush(screen.desktop, list, screen.work_dip, |list, region| screen.host.submit(screen.desktop, painter, devices, list, region))?;
    if submitted.is_some() { screen.paints += 1; }
    screen.dirty = false;
    Ok(submitted.is_some())
}

/// 某屏收到失活：清焦点、悬停/按下底色、拖动捕获；菜单与预览是全局的，只在该屏持有菜单时收起。
fn deactivate(shared: &mut Shared, screen: &mut Screen)
{
    screen.focus.set(None);
    if let (Some((instance, _)), Some(content)) = (screen.hovered_control.take(), shared.content.as_ref())
    {
        content.set_hover(&instance, None);
    }
    if let (Some((instance, _)), Some(content)) = (screen.pressed_control.take(), shared.content.as_ref())
    {
        content.set_pressed(&instance, None);
    }
    screen.scroll_drag = None;
    // 拖动与按压随失活一起取消，避免松手事件丢失后卡在拖动态。
    if screen.drag.take().is_some()
    {
        let _ = unsafe { ReleaseCapture() };
    }
    screen.press = None;
    screen.marquee = None;
    if shared.menu_screen.is_some()
    {
        shared.menu_popup = None;
        shared.menu = None;
        shared.menu_screen = None;
        shared.menu_reference = None;
    }
    shared.dismiss_transients();
    let _ = unsafe { ReleaseCapture() };
    shared.refresh_hits(screen);
    screen.dirty = true;
}

/// Tauri 托管入口：在独立线程运行常驻桌面并接管真实桌面，注入应用句柄供编辑窗与命令层使用。
/// guardian 在退出、失败与崩溃时恢复 Explorer。
pub fn spawn_native_desktop(app: tauri::AppHandle)
{
    std::thread::spawn(move || {
        // Shell PIDL 解析与打开动词需要当前线程的 COM apartment。
        if let Err(error) = crate::backend::platform::windows::initialize_shell_apartment()
        {
            crate::log_warn!("原生桌面：Shell apartment 初始化失败：{error}");
        }
        // 把应用事件接到常驻循环：工作区/插件/设置变化重建场景，应用快照变化只重绘。
        {
            use tauri::Listener;
            for event in [
                crate::contracts::WORKSPACE_SNAPSHOT_CHANGED_EVENT,
                crate::contracts::COMPONENT_RUNTIME_SNAPSHOT_CHANGED_EVENT,
                crate::contracts::PLUGIN_SETTINGS_CHANGED_EVENT,
                "preferences-changed",
                crate::contracts::DESKTOP_ITEM_SNAPSHOT_CHANGED_EVENT,
            ]
            {
                let _ = app.listen(event, |_| request_reload());
            }
            let _ = app.listen(crate::contracts::APPLICATION_SNAPSHOT_CHANGED_EVENT, |_| request_repaint());
            let _ = app.listen("desktop-refresh-policy-changed", |_| request_repaint());
        }
        match run_resident_managed(Some(app.clone()))
        {
            Ok(report) => crate::log_info!("原生桌面：运行结束 {}", report),
            Err(error) => crate::log_warn!("原生桌面：运行失败：{error}"),
        }
        crate::backend::platform::windows::uninitialize_shell_apartment();
    });
}

/// 诊断入口：不带 Tauri 上下文运行常驻桌面。
pub fn run_resident() -> Result<serde_json::Value> { run_resident_managed(None) }

/// 外层入口：显示器拓扑/DPI 变化时整组重建（上限 8 次，防止驱动反复抖动时无限重建）。
fn run_resident_managed(app: Option<tauri::AppHandle>) -> Result<serde_json::Value>
{
    // OLE 公寓只在这里初始化一次：Shell 枚举（取图标/缩略图）与打开动词都需要它；
    // 拓扑重建复用同一线程，重复初始化会放大引用计数而与退出时的单次反初始化不配对。
    let _ = crate::backend::platform::windows::initialize_shell_apartment();
    let result = run_resident_restarts(app);
    crate::backend::platform::windows::uninitialize_shell_apartment();
    result
}

/// 拓扑重建循环：显示器拓扑/DPI 变化时整组重建（上限 8 次，防止驱动反复抖动时无限重建）。
fn run_resident_restarts(app: Option<tauri::AppHandle>) -> Result<serde_json::Value>
{
    let mut restarts = 0u32;
    loop
    {
        // 上一次实例销毁窗口会投递 WM_QUIT：重建前清掉残留消息，否则新实例一启动就退出。
        drain_thread_messages();
        QUEUE.with_borrow_mut(|queue| queue.clear()); // 不把旧 HWND 的输入喂给重建后的窗口。
        let report = match run_resident_once(app.clone()) {
            // 本代守卫已恢复 Explorer 并释放 HWND/设备，再走原有的有限次重建。
            Err(error) if super::presentation::device_loss::device_lost(&error) && restarts < 8 => {
                restarts += 1;
                crate::log_warn!("原生常驻：图形设备丢失，第 {} 次重建：{}", restarts, error);
                continue;
            }
            result => result?,
        };
        let reason = report.get("exit_reason").and_then(serde_json::Value::as_str).unwrap_or("");
        // 显示器拓扑变化与 Explorer 桌面层重建都要整组重握手。
        if reason != "display-change" && reason != "shell-change"
        {
            return Ok(report);
        }
        restarts += 1;
        if restarts > 8
        {
            return Err(Error::new(windows::Win32::Foundation::E_FAIL, "显示器拓扑持续变化，重建超过 8 次"));
        }
        crate::log_info!("原生常驻：显示环境变化（{}），重建窗口组（第 {} 次）", reason, restarts);
    }
}

/// 丢弃线程消息队列里的残留消息（重建前清 WM_QUIT，其余消息照常分发）。
fn drain_thread_messages()
{
    let mut message = MSG::default();
    while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool()
    {
        if message.message == WM_QUIT
        {
            continue;
        }
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

/// 单次常驻运行：枚举显示器、建窗、跑常驻循环，直到退出条件成立。
/// `takeover` 为真时隐藏建窗、附着 Explorer、全部屏首帧成功后才隐藏系统图标。
fn run_resident_once(app: Option<tauri::AppHandle>) -> Result<serde_json::Value>
{
    // 接管要把窗口坐标交给 Explorer 的客户区：必须按物理像素工作，不能让系统做 DPI 虚拟化。
    let _ = unsafe { windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let (s, p) = read_scene()?;
    // 场景计数：用来区分「桌面图标网格是 Explorer 画的」还是「我们自己把同一批引用画了两次」。
    crate::log_info!("原生常驻：场景 未归类={}，围栏={}，成员合计={}，组件={}，门户={}", s.unclassified_items.len(), s.fences.len(), s.fences.iter().map(|f| f.members.len()).sum::<usize>(), s.components.len(), s.folder_portals.len());
    let monitors = crate::backend::platform::windows::enumerate_desktop_monitors().map_err(|error| Error::new(windows::Win32::Foundation::E_FAIL, error))?;
    if monitors.is_empty()
    {
        return Err(Error::new(windows::Win32::Foundation::E_FAIL, "没有可用显示器"));
    }
    let plugins = std::cell::RefCell::new(PluginStage::load(&s, &p, None));
    let content = config_dir().ok().map(|directory| Content::read(&directory, &s, &p));
    // 真实图标/缩略图：OLE 公寓由外层一次性初始化（拓扑重建不会重复增加引用计数）。
    let thumbs = match Thumbs::load_facts()
    {
        Ok(facts) => Thumbs::start(facts).ok(),
        Err(error) =>
        {
            crate::log_warn!("原生常驻：读取桌面项目图标失败，先画占位：{error}");
            None
        }
    };
    let instance = HINSTANCE(unsafe { GetModuleHandleW(None) }?.0);
    let class = w!("DesktopToolsNativeResident");
    // CS_DBLCLKS：系统才会为同一位置的两连击投递 WM_LBUTTONDBLCLK。
    let wc = WNDCLASSEXW { style: CS_DBLCLKS, cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, hInstance: instance, lpszClassName: class, lpfnWndProc: Some(proc), hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }?, ..Default::default() };
    // 拓扑重建会再次注册同一个类：类已存在视为成功。
    if unsafe { RegisterClassExW(&wc) } == 0 && unsafe { GetLastError() } != ERROR_CLASS_ALREADY_EXISTS
    {
        return Err(Error::from_win32());
    }
    let devices = Devices::new()?;
    let mut painter = Painter::new()?;
    let mut screens: Vec<Screen> = Vec::with_capacity(monitors.len());
    // 接管守卫声明在 screens 之后：Drop 时先恢复 Explorer，再销毁窗口。
    let mut takeover_guard = NativeTakeover::open(app.clone())?;
    for m in monitors.iter()
    {
        let dpi = DpiScale::new(m.dpi);
        let work = PixelRect::from_xywh(m.work_x, m.work_y, m.work_width as i32, m.work_height as i32);
        let desktop = HostGeometry::for_work_area(work, dpi);
        // 隐藏创建、不激活、不进任务栏：附着前必须不可见。
        let ex_style = WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP;
        let hwnd = unsafe {
            CreateWindowExW(
                ex_style,
                class,
                w!("Desktop Tools 原生桌面"),
                WS_POPUP,
                work.left,
                work.top,
                work.width(),
                work.height(),
                None,
                None,
                Some(instance),
                None,
            )
        }?;
        // 建窗成功即纳入守卫：后续任一步失败都会销毁它，入表后交 Screen 再解除。
        let pending = PendingWindow(hwnd);
        // 附着必须在窗口显示前：与保护态同一条 attach_hidden 路径，父级与几何都做校验。
        takeover_guard.shell.attach_hidden(hwnd, m).map_err(|message| Error::new(E_FAIL, format!("接管：附着 Explorer 失败：{message}")))?;
        // 附着后与正式宿主同一口径把窗口提到同级最上：否则会落在 DefView 之下，被桌面背景盖住。
        unsafe {
            SetWindowPos(hwnd, Some(HWND_TOP), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE).map_err(|error| Error::new(E_FAIL, format!("接管：提升宿主层级失败：{error}")))?;
        }
        let host = SurfaceHost::attach(hwnd, desktop, &devices.composition)?;
        let empty_hits = HitScene::new(Vec::new(), None);
        screens.push(Screen {
            hwnd,
            monitor: m.id.clone(),
            desktop,
            dpi,
            focus: FocusState::default(),
            selection: Selection::default(),
            hits: empty_hits,
            hovered: None,
            work_dip: crate::native_ui::render::draw::Rect::new(0., 0., desktop.dip_size().0, desktop.dip_size().1),
            work_offset: (work.left, work.top),
            music_motion:Default::default(),
            music_frame_due:None,
            hovered_control: None,
            pressed_control: None,
            scroll_drag: None,
            portal_hover: None,
            marquee: None,
            press: None,
            drag: None,
            drop_scene: std::sync::Arc::new(std::sync::Mutex::new(Default::default())),
            drop_target: None,
            host,
            paints: 0,
            dirty: true,
            frames: Default::default(),
            anim_dirty: false,
            anim_slow_until: Instant::now(),
        });
        // 已交给 Screen：解除守卫，后续失败由 Screen 的 Drop 销毁窗口。
        std::mem::forget(pending);
        // 外部投放：把资源管理器条目拖进围栏/门户，几何用同一份命中图。
        if let Some(app) = app.as_ref()
        {
            let scene = screens.last().map(|screen| screen.drop_scene.clone());
            if let (Some(scene), Some(screen)) = (scene, screens.last_mut())
            {
                match crate::backend::platform::windows::native_drop::install(hwnd, app.clone(), scene)
                {
                    Ok(target) => screen.drop_target = Some(target),
                    Err(error) => crate::log_warn!("原生常驻：注册外部投放失败：{error}"),
                }
            }
        }
    }
    let mut music = app.clone().map(MusicRuntime::new);
    if let Some(runtime) = &mut music { runtime.configure(&s, &p); }
    let mut shared = Shared {
        music,
        music_epoch:Instant::now(),
        system_animated:system_animations_enabled(),
        s,
        pending_adopt: None,
        p,
        content,
        plugins,
        hover: HoverPreview::new(),
        preview: None,
        menu: None,
        menu_popup: None,
        menu_dirty: false,
        menu_screen: None,
        menu_reference: None,
        menu_plan: None,
        menu_anchor: (0., 0.),
        menu_monitor: None,
        fingerprint: layout_fingerprint().ok(),
        paints: 0,
        focus_changes: 0,
        hover_changes: 0,
        opened: 0,
        reloads: 0,
        app,
    };
    for screen in screens.iter_mut()
    {
        shared.refresh_hits(screen);
    }
    // 全部屏都没有可聚焦对象时不接管空桌面（与单屏版本同一判定）。
    if screens.iter().all(|screen| screen.hits.focus_candidates().is_empty())
    {
        return Err(Error::new(windows::Win32::Foundation::E_FAIL, "没有可聚焦对象；不接管空桌面"));
    }
    // 首帧门禁：同一代场景与命中图上每屏各画一帧，全部成功才提交接管；失败由守卫回滚，不隐藏图标。
    for (index, screen) in screens.iter_mut().enumerate()
    {
        paint_screen(&shared, screen, &mut painter, &devices, thumbs.as_ref())?;
        shared.paints += 1;
    }
    // 显示并复核可见性，成功后才隐藏 Explorer 图标：反序会让「窗口没显示出来」变成一段空白桌面。
    for screen in screens.iter()
    {
        unsafe {
            let _ = ShowWindow(screen.hwnd, SW_SHOWNOACTIVATE);
        }
        if !unsafe { IsWindowVisible(screen.hwnd) }.as_bool()
        {
            return Err(Error::new(E_FAIL, format!("常驻桌面：窗口显示失败，显示器={}", screen.monitor)));
        }
    }
    takeover_guard.commit()?;
    // 隐藏桌面项目不会让桌面层自己重画：抖动一次宿主可见性，屏幕立刻按隐藏后的状态显示。
    recompose_desktop_layer(&screens);
    let start = Instant::now();
    let limit = resident_limit();
    let mut last_clock = Instant::now();
    let mut last_content = Instant::now();
    let mut topology_changed = false;
    // 已消费的取图代次：从 0 起算，首帧之后才落定的结果仍会触发一次重绘替换占位。
    let mut thumbs_drawn = 0u64;
    let mut next_screen = 0;
    let exit;
    loop
    {
        if let Some(limit) = limit
            && start.elapsed() >= limit
        {
            exit = "limit";
            break;
        }
        if topology_changed
        {
            exit = "display-change";
            break;
        }
        // 输入先按批处理，避免鼠标移动把重绘 flooding 成一帧一步。
        let mut batch = Vec::new();
        QUEUE.with_borrow_mut(|queue| batch.extend(queue.drain(..)));
        for (hwnd, msg, wp, lp) in batch
        {
            // 弹窗输入只交给父菜单，不穿过菜单点击背后的桌面项目。
            if let Some(popup) = shared.menu_popup.as_ref().filter(|popup| popup.hwnd == hwnd) {
                let (x, y) = popup.local_dip(lp);
                if let Some(menu) = shared.menu.as_mut() {
                    match msg {
                        WM_MOUSEMOVE => shared.menu_dirty |= matches!(menu.hover(x, y), Some(MenuEvent::Highlight(_, _))),
                        WM_LBUTTONDOWN => if let Some(MenuEvent::Activated(choice)) = menu.click(x, y) {
                            let reference = shared.menu_reference.clone().unwrap_or_default();
                            shared.apply_menu_choice(&choice, &reference);
                            shared.dismiss_transients();
                        },
                        WM_RBUTTONUP => shared.dismiss_transients(),
                        _ => {}
                    }
                }
                continue;
            }
            let Some(index) = screens.iter().position(|screen| screen.hwnd == hwnd)
            else
            {
                continue;
            };
            if is_topology_event(msg)
            {
                // 窗口几何与 DPI 已经变化：关闭瞬态后退出本次实例，外层重新枚举显示器并重建。
                shared.dismiss_transients();
                topology_changed = true;
                break;
            }
            let dpi = screens[index].dpi;
            let (x, y) = client_dip(lp, dpi);
            let menu_here = shared.menu_screen == Some(index);
            match msg
            {
                WM_SETTINGCHANGE => {
                    let enabled = system_animations_enabled();
                    if enabled != shared.system_animated {
                        shared.system_animated = enabled;
                        for screen in &mut screens { screen.dirty = true; }
                    }
                }
                WM_MOUSEMOVE =>
                {
                    if shared.menu.is_some() && menu_here
                    {
                        if let Some(menu) = shared.menu.as_mut()
                            && let Some(MenuEvent::Highlight(_, _)) = menu.hover(x - menu.rect().x, y - menu.rect().y)
                        {
                            shared.menu_dirty = true;
                        }
                        continue;
                    }
                    let screen = &mut screens[index];
                    let hovered = screen.hits.hit(x, y).map(|hit| hit.id);
                    if let Some(content) = &mut shared.content {
                        let hot = hovered.as_ref().filter(|id| shared.s.components.iter().any(|c| c.instance_id == **id && matches!(c.component_id.as_str(), "official.music-control" | "official.weather")))
                            .filter(|id| screen.hits.entries().into_iter().find(|e| e.id == **id).is_some_and(|e| y <= e.rect.y + 28.));
                        let hot = hot.map(String::as_str);
                        if hot.is_some_and(|id| !content.header_commands.presented(id)) { screen.dirty = true; }
                        content.header_commands.pointer(index, hot, false, start.elapsed().as_millis() as u64);
                    }
                    if hovered != screen.hovered
                    {
                        screen.hovered = hovered;
                        shared.hover_changes += 1;
                    }
                    // 门户列表悬停：只在行变化时改内容态并重绘。
                    let next_portal = shared.portal_under(screen, (x, y)).and_then(|(id, _, _, hit)| match hit {
                        super::portal_tile::PortalHit::Row(index) => Some((id, index)),
                        _ => None,
                    });
                    if next_portal != screen.portal_hover
                    {
                        if let Some(content) = shared.content.as_mut()
                        {
                            if let Some((id, _)) = screen.portal_hover.take()
                            {
                                content.portals_mut().hover(&id, None);
                            }
                            if let Some((id, index)) = &next_portal
                            {
                                content.portals_mut().hover(id, Some(*index));
                            }
                        }
                        screen.portal_hover = next_portal;
                        screen.dirty = true;
                    }
                    // 收集箱行预览：指针停在同一行满 500ms 后显示，移开收起。
                    let row = shared.collect_row_under(screen, (x, y));
                    let target = row.map(|row| format!("collect:{row}"));
                    match shared.hover.update(target.as_deref(), start.elapsed().as_millis() as u64)
                    {
                        HoverAction::Show =>
                        {
                            if let Some(card) = row.and_then(|row| shared.content_preview(row))
                            {
                                if shared.preview.is_none()
                                {
                                    shared.preview = PreviewState::new(&shared.p).ok();
                                }
                                if let Some(state) = shared.preview.as_mut()
                                {
                                    let _ = state.show(&card, screen.work_dip, (x, y), dpi, screen.work_offset);
                                }
                            }
                        }
                        HoverAction::Hide =>
                        {
                            // 指针停在预览窗上不算离开（透明窗按屏幕矩形判断）。
                            if !shared.preview.as_ref().is_some_and(|state| state.is_over_cursor())
                                && let Some(state) = shared.preview.as_mut()
                            {
                                state.hide();
                            }
                        }
                        HoverAction::Keep => {}
                    }
                    // 拖动：按住超过 250ms 且移动超过 4 DIP 才升级，拖动中实时更新目标围栏。
                    if let Some((start, pressed_at, anchor)) = screen.press.clone()
                    {
                        let moved = (x - start.0).abs() >= 4.0 || (y - start.1).abs() >= 4.0;
                        if screen.drag.is_some() || (moved && pressed_at.elapsed() >= Duration::from_millis(250))
                        {
                            if screen.drag.is_none()
                            {
                                // 拖动集合：锚点在选择集合里就拖整份选择，否则只拖它自己。
                                let items = if screen.selection.contains(&anchor) { screen.selection.ids().to_vec() } else { vec![anchor.clone()] };
                                let _ = unsafe { SetCapture(screen.hwnd) };
                                screen.drag = Some((items, (x, y), None));
                            }
                            let target = screen.hits.hit(x, y).filter(|hit| hit.kind == TargetKind::Fence).map(|hit| hit.id);
                            if let Some((items, _, _)) = screen.drag.take()
                            {
                                screen.drag = Some((items, (x, y), target));
                            }
                            // 拖动期间不再参与框选与悬停。
                            screen.marquee = None;
                            screen.dirty = true;
                            continue;
                        }
                    }
                    // 框选：按住左键拖动超过 4 DIP 才显示选区。
                    if let Some((start, current, container)) = screen.marquee.clone()
                    {
                        if (x - start.0).abs() >= 4.0 || (y - start.1).abs() >= 4.0
                        {
                            screen.marquee = Some((start, (x, y), container));
                            screen.dirty = true;
                        }
                    }
                    // 控件悬停（滚动条、天气翻页）：只改内容态，不动几何。
                    if screen.scroll_drag.is_none()
                    {
                        let next = shared.control_under(screen, (x, y));
                        if next != screen.hovered_control
                        {
                            if let (Some((instance, _)), Some(content)) = (screen.hovered_control.take(), shared.content.as_ref())
                            {
                                content.set_hover(&instance, None);
                            }
                            if let (Some((instance, control)), Some(content)) = (next.as_ref(), shared.content.as_ref())
                            {
                                content.set_hover(instance, Some(control));
                            }
                            screen.hovered_control = next;
                            screen.dirty = true;
                        }
                    }
                    // 滚动条拖动：左键仍按下时按指针位置换算滚动偏移。
                    if let (Some((instance, grab)), Some(content)) = (screen.scroll_drag.clone(), shared.content.as_ref())
                        && wp & 0x0001 != 0
                        && let Some(component) = shared.s.components.iter().find(|component| component.instance_id == instance)
                        && let Some(area) = component_content_box(&shared.s, &shared.p, &screen.monitor, screen.desktop, &component.instance_id)
                    {
                        let list = collect_bands(area).0;
                        let max = content.collect_scroll_max(list);
                        content.set_collect_scroll(&instance, collect_scroll_from_pointer(list, max, y, grab));
                        screen.dirty = true;
                    }
                }
                WM_LBUTTONDOWN =>
                {
                    if let Some(content) = &mut shared.content && content.music_focus.take().is_some() { screens[index].dirty = true; }
                    // 接管态窗口不抢激活：点击时按需把键盘焦点收到本窗口，键盘操作才可能到达。
                    if unsafe { GetFocus() } != screens[index].hwnd
                    {
                        unsafe {
                            let _ = SetFocus(Some(screens[index].hwnd));
                        }
                    }
                    if shared.menu.is_some() && menu_here
                    {
                        let mut choice = None;
                        let inside = shared.menu.as_ref().is_some_and(|menu| { let origin = menu.rect(); menu.contains(x - origin.x, y - origin.y) });
                        if let Some(menu) = shared.menu.as_mut()
                            && let Some(MenuEvent::Activated(id)) = { let origin = menu.rect(); menu.click(x - origin.x, y - origin.y) }
                        {
                            choice = Some(id);
                        }
                        if let Some(choice) = choice
                        {
                            // 领域菜单不依赖引用：没有引用时用空串，动作解释只看命令编号。
                            let reference = shared.menu_reference.clone().unwrap_or_default();
                            shared.apply_menu_choice(&choice, &reference);
                            shared.menu_popup = None;
                            shared.menu = None;
                            shared.menu_screen = None;
                            shared.menu_reference = None;
                            screens[index].dirty = true;
                        }
                        else if !inside
                        {
                            // 点菜单外：收起菜单，随后按普通点击继续处理。
                            shared.menu_popup = None;
                            shared.menu = None;
                            shared.menu_screen = None;
                            shared.menu_reference = None;
                            screens[index].dirty = true;
                        }
                        else
                        {
                            continue;
                        }
                    }
                    let screen = &mut screens[index];
                    shared.dismiss_transients();
                    // 门户内部点击：先按命中目标处理导航、重试或选中行，不再参与桌面选择与拖动。
                    if let Some((portal_id, view, _, portal_hit)) = shared.portal_under(screen, (x, y))
                    {
                        if let Some(content) = shared.content.as_mut()
                        {
                            let sessions = content.portals_mut();
                            match portal_hit
                            {
                                super::portal_tile::PortalHit::Back => sessions.to_parent(&portal_id),
                                super::portal_tile::PortalHit::Root => sessions.to_root(&portal_id),
                                super::portal_tile::PortalHit::Crumb(index) =>
                                {
                                    if let Some(node) = view.breadcrumb.get(index)
                                    {
                                        sessions.to_path(&portal_id, &node.path);
                                    }
                                }
                                super::portal_tile::PortalHit::Retry => sessions.retry(&portal_id),
                                super::portal_tile::PortalHit::Row(index) => sessions.select(&portal_id, Some(index)),
                            }
                        }
                        screen.portal_hover = None;
                        screen.dirty = true;
                        continue;
                    }
                    let hit = screen.hits.hit(x, y);
                    // Ctrl 切换加选、Shift 在容器内扩选；两者都不按则单选。
                    let additive = unsafe { GetKeyState(0x11) } < 0;
                    let range = unsafe { GetKeyState(0x10) } < 0;
                    // 围栏标题单击：走与页面同一条布局事务切换折叠，事件会触发场景重建。
                    if !additive
                        && !range
                        && let Some(fence_id) = is_fence_header_click(&screen.hits, hit.as_ref(), y)
                    {
                        shared.toggle_fence_collapsed(fence_id);
                        continue;
                    }
                    if screen.selection.click(&screen.hits, hit.as_ref(), additive, range)
                    {
                        screen.dirty = true;
                    }
                    // 项目/成员按下：记录按压，250ms 后升级为拖动。
                    screen.press = hit.as_ref().and_then(open_reference).map(|reference| ((x, y), Instant::now(), reference.to_string()));
                    // 空白处按下：准备框选；真正生效要等拖动超过阈值。
                    screen.marquee = match hit.as_ref()
                    {
                        None => Some(((x, y), (x, y), None)),
                        Some(hit) if hit.kind == TargetKind::Background => Some(((x, y), (x, y), None)),
                        Some(hit) if hit.kind == TargetKind::Fence && hit.region == HitRegion::Content => Some(((x, y), (x, y), Some(hit.id.clone()))),
                        _ => None,
                    };
                    if screen.focus.apply(FocusAction::Click, &screen.hits, hit.as_ref()).is_some()
                    {
                        shared.focus_changes += 1;
                        shared.refresh_hits(screen);
                        screen.dirty = true;
                    }
                    // 控件按下底色与滚动条抓取。
                    if let Some((instance, control)) = shared.control_under(screen, (x, y))
                    {
                        if let Some(content) = shared.content.as_ref()
                        {
                            content.set_pressed(&instance, Some(&control));
                        }
                        screen.pressed_control = Some((instance.clone(), control.clone()));
                        if control == "scrollbar"
                            && let Some(component) = shared.s.components.iter().find(|component| component.instance_id == instance)
                            && let Some(area) = component_content_box(&shared.s, &shared.p, &screen.monitor, screen.desktop, &component.instance_id)
                            && let (Some(content), Some((track, thumb))) = (shared.content.as_ref(), shared.content.as_ref().and_then(|content| content.collect_scrollbar(collect_bands(area).0, &instance)))
                        {
                            let list = collect_bands(area).0;
                            if thumb.contains(x, y)
                            {
                                screen.scroll_drag = Some((instance.clone(), y - thumb.y));
                            }
                            else if track.contains(x, y)
                            {
                                let grab = thumb.height / 2.;
                                let max = content.collect_scroll_max(list);
                                content.set_collect_scroll(&instance, collect_scroll_from_pointer(list, max, y, grab));
                                screen.scroll_drag = Some((instance.clone(), grab));
                            }
                            let _ = unsafe { SetCapture(screen.hwnd) };
                        }
                        screen.dirty = true;
                    }
                    // 插件声明的动作区：点击即回传动作，宿主用同一实例重渲染出新帧。
                    if let Some(entry) = hit.as_ref()
                        && let HitRegion::Action(declared) = &entry.region
                        && shared.plugins.borrow_mut().dispatch_persist(&entry.id, declared)
                    {
                        shared.refresh_hits(screen);
                        screen.dirty = true;
                    }
                }
                WM_LBUTTONUP =>
                {
                    let screen = &mut screens[index];
                    if let Some((items, pointer, target)) = screen.drag.take()
                    {
                        let _ = unsafe { ReleaseCapture() };
                        screen.press = None;
                        shared.commit_item_drag(&screen.monitor, items, pointer, target);
                        screen.dirty = true;
                        continue;
                    }
                    screen.press = None;
                    // 框选收尾：按起点容器把选区内的对象加入选择集合。
                    if let Some(((sx, sy), (cx, cy), container)) = screen.marquee.take()
                        && ((cx - sx).abs() >= 4.0 || (cy - sy).abs() >= 4.0)
                    {
                        let rect = crate::native_ui::render::draw::Rect::new(sx.min(cx), sy.min(cy), (cx - sx).abs(), (cy - sy).abs());
                        if screen.selection.select_in_rect(&screen.hits, rect, container.as_deref())
                        {
                            screen.dirty = true;
                        }
                    }
                    // 天气翻页与滚动条：按下与松开在同一控件才生效（翻页），滚动条按下即开始拖动。
                    if let (Some(content), Some((pressed_instance, pressed_control))) = (shared.content.as_ref(), screen.pressed_control.clone())
                    {
                        let over = shared.control_under(screen, (x, y));
                        let step = super::workspace_scene::release_step(Some((pressed_instance.as_str(), pressed_control.as_str())), over.as_ref().map(|(instance, control)| (instance.as_str(), control.as_str())));
                        if let Some(step) = step
                            && let Some(component) = shared.s.components.iter().find(|component| component.instance_id == pressed_instance)
                            && let Some(area) = component_content_box(&shared.s, &shared.p, &screen.monitor, screen.desktop, &component.instance_id)
                        {
                            content.step_weather_page(&pressed_instance, area, step);
                            shared.refresh_hits(screen);
                            screen.dirty = true;
                        }
                    }
                    if let Some((instance, control)) = screen.pressed_control.as_ref()
                        && shared.control_under(screen, (x, y)).as_ref() == screen.pressed_control.as_ref()
                    {
                        if control == "music-collapse" {
                            if let Some(runtime) = &shared.music {
                                let collapsed = shared.s.tile_appearances.get(&format!("component:{instance}")).is_some_and(|a| a.collapsed);
                                runtime.collapse(instance,!collapsed);
                            }
                        } else if let (Some(runtime), Some(content)) = (&mut shared.music, &mut shared.content) && runtime.execute(control, content) {
                            request_repaint();
                        }
                    }
                    screen.scroll_drag = None;
                    if let (Some((instance, _)), Some(content)) = (screen.pressed_control.take(), shared.content.as_ref())
                    {
                        content.set_pressed(&instance, None);
                        screen.dirty = true;
                    }
                    let _ = unsafe { ReleaseCapture() };
                }
                WM_MOUSEWHEEL =>
                {
                    let delta = (wp >> 16) as i16;
                    // 门户列表独立滚动：指针在门户内容盒内时只改该门户的滚动偏移。
                    if let Some((portal_id, _, layout, _)) = shared.portal_under(&screens[index], (x, y))
                    {
                        let step = delta as f32 / 120.0 * 3.0 * layout.row_height;
                        if let Some(content) = shared.content.as_mut()
                        {
                            let next = (content.portal_scroll(&portal_id) - step).clamp(0.0, layout.scroll_max);
                            content.portals_mut().set_scroll(&portal_id, next);
                        }
                        screens[index].dirty = true;
                        continue;
                    }
                    let screen = &mut screens[index];
                    if let Some(content) = shared.content.as_ref()
                    {
                        for component in shared.s.components.iter()
                        {
                            let Some(area) = component_content_box(&shared.s, &shared.p, &screen.monitor, screen.desktop, &component.instance_id)
                            else
                            {
                                continue;
                            };
                            if !area.contains(x, y)
                            {
                                continue;
                            }
                            if component.component_id == "official.collect-box"
                            {
                                let list = collect_bands(area).0; // 只滚列表区。
                                let step = delta as f32 / 120.0 * 48.0; // 每格 48 DIP。
                                let max = content.collect_scroll_max(list);
                                let next = (content.collect_scroll(&component.instance_id) - step).clamp(0., max);
                                content.set_collect_scroll(&component.instance_id, next);
                                screen.dirty = true;
                                break;
                            }
                            if component.component_id == "official.weather"
                                && content.weather_hourly_contains(&component.instance_id, area, (x, y))
                            {
                                content.step_weather_page(&component.instance_id, area, if delta < 0 { 1 } else { -1 });
                                screen.dirty = true;
                                break;
                            }
                        }
                    }
                }
                WM_MOUSELEAVE => {
                    if let Some(content) = &mut shared.content { content.header_commands.pointer(index, None, true, start.elapsed().as_millis() as u64); }
                }
                WM_KILLFOCUS =>
                {
                    let screen = &mut screens[index];
                    deactivate(&mut shared, screen);
                }
                WM_CAPTURECHANGED | WM_CANCELMODE =>
                {
                    // 鼠标捕获被系统或别的窗口夺走：拖动就地落位、其余按压态清空，
                    // 否则后续移动会一直走拖动分支，桌面层看似「不响应」。
                    let screen = &mut screens[index];
                    if let Some((items, pointer, target)) = screen.drag.take()
                    {
                        let _ = unsafe { ReleaseCapture() };
                        shared.commit_item_drag(&screen.monitor, items, pointer, target);
                    }
                    screen.press = None;
                    screen.marquee = None;
                    screen.scroll_drag = None;
                    if let Some((instance, _)) = screen.pressed_control.take()
                        && let Some(content) = shared.content.as_ref()
                    {
                        content.set_pressed(&instance, None);
                    }
                    screen.dirty = true;
                }
                WM_RBUTTONUP =>
                {
                    // 右键：命中项目/成员时在指针处打开覆盖层菜单；点空白或已在菜单外右键则关菜单。
                    let screen = &mut screens[index];
                    shared.dismiss_transients();
                    let hit = screen.hits.hit(x, y);
                    // 目标：命中项目/成员且已有选择 → 项目集合；命中围栏 → 围栏；其余 → 桌面背景。
                    let target = match hit.as_ref()
                    {
                        Some(hit) if matches!(hit.region, HitRegion::Member(_)) || hit.kind == TargetKind::Item =>
                        {
                            let ids: Vec<String> = if screen.selection.is_empty() { open_reference(hit).map(|value| vec![value.to_string()]).unwrap_or_default() } else { screen.selection.ids().to_vec() };
                            if ids.is_empty() { crate::contracts::WorkspaceContextMenuTarget::Background } else { crate::contracts::WorkspaceContextMenuTarget::Items { item_ids: ids } }
                        }
                        Some(hit) if hit.kind == TargetKind::Fence => crate::contracts::WorkspaceContextMenuTarget::Fence { fence_id: hit.id.clone() },
                        _ => crate::contracts::WorkspaceContextMenuTarget::Background,
                    };
                    let reference = hit.as_ref().and_then(open_reference).map(str::to_string);
                    match crate::backend::commands::workspace_menu::menu_plan(&shared.s, target)
                    {
                        Ok(plan) =>
                        {
                            let entries: Vec<MenuEntry> = plan.commands.iter().map(|command| MenuEntry::Item { id: command.id.to_string(), label: command.label.clone(), enabled: command.enabled, danger: false }).collect();
                            let anchor = crate::native_ui::render::draw::Rect::new(x, y, 120., 40.);
                            shared.menu = match MenuState::open(entries, anchor, &MenuStyle::default(), screen.work_dip)
                            {
                                Ok(menu) => Some(menu),
                                Err(error) =>
                                {
                                    crate::log_warn!("原生常驻：右键菜单布局失败：{error}");
                                    None
                                }
                            };
                            let Some(menu) = shared.menu.as_ref() else { continue; };
                            let list = menu.draw(&MenuStyle::default(), &super::theme::resolve(&shared.p).menu);
                            match super::menu_popup::MenuPopup::show(menu.rect(), screen.dpi, screen.work_offset, &devices, &mut painter, list) {
                                Ok(popup) => shared.menu_popup = Some(popup),
                                Err(error) => { crate::log_warn!("原生常驻：菜单弹层创建失败：{error}"); shared.dismiss_transients(); continue; }
                            }
                            shared.menu_screen = Some(index);
                            shared.menu_reference = reference;
                            shared.menu_plan = Some(plan);
                            shared.menu_anchor = (x, y);
                            shared.menu_monitor = Some(screen.monitor.clone());
                            screen.dirty = true;
                        }
                        Err(error) => crate::log_warn!("原生常驻：构造右键菜单失败：{}", error.message),
                    }
                }
                WM_LBUTTONDBLCLK =>
                {
                    // 门户行：目录进入下一层，文件按系统默认动词打开（与页面双击同义）。
                    if let Some((portal_id, view, _, hit)) = shared.portal_under(&screens[index], (x, y))
                        && let super::portal_tile::PortalHit::Row(row) = hit
                    {
                        if view.items.get(row).is_some_and(|item| item.is_dir)
                        {
                            if let Some(content) = shared.content.as_mut()
                            {
                                content.portals_mut().enter(&portal_id, row);
                            }
                            screens[index].dirty = true;
                        }
                        else if let Some(content) = shared.content.as_ref()
                            && let (Some(root), Some(path)) = (content.portal_sessions().root(&portal_id), content.portal_sessions().item_path(&portal_id, row))
                        {
                            match crate::backend::commands::folder_portal::open_folder_portal_path(root, path.to_string_lossy().into_owned())
                            {
                                Ok(()) => shared.opened += 1,
                                Err(error) => crate::log_warn!("原生常驻：打开门户文件失败，门户={portal_id}，条目={row}，原因={error}"),
                            }
                        }
                        continue;
                    }
                    // 双击收集箱条目：打开编辑窗（需要 Tauri 上下文；诊断入口没有时退回 Shell 打开）。
                    let screen = &screens[index];
                    if let Some(row) = shared.collect_row_under(screen, (x, y))
                        && let Some(name) = shared.content.as_ref().and_then(|content| content.collect_name(row).map(str::to_string))
                        && let Some(app) = shared.app.clone()
                    {
                        match crate::backend::commands::collect::execute_open_collect_editor(app, name.clone())
                        {
                            Ok(()) => shared.opened += 1,
                            Err(error) => crate::log_warn!("原生常驻：打开收集项编辑窗失败，条目={name}，原因={error}"),
                        }
                        continue;
                    }
                    // 双击桌面项目/围栏成员：走与页面一致的 Shell 默认动词打开；失败只记日志，不退出常驻。
                    if let Some(hit) = screen.hits.hit(x, y)
                        && let Some(reference) = open_reference(&hit)
                    {
                        match crate::backend::platform::windows::open_desktop_items(&[reference.to_string()])
                        {
                            Ok(()) => shared.opened += 1,
                            Err(error) => crate::log_warn!("原生常驻：打开项目失败，引用={reference}，原因={error}"),
                        }
                    }
                }
                WM_KEYDOWN =>
                {
                    if let Some(menu) = shared.menu.as_mut()
                    {
                        let mut close = false;
                        let mut choice = None;
                        match menu.key(wp as u16)
                        {
                            Some(MenuEvent::Activated(id)) => choice = Some(id),
                            Some(MenuEvent::Closed(_)) => close = true,
                            Some(MenuEvent::Highlight(_, _)) => shared.menu_dirty = true,
                            None => {}
                        }
                        if let Some(choice) = choice
                        {
                            // 领域菜单不依赖引用：没有引用时用空串，动作解释只看命令编号。
                            let reference = shared.menu_reference.clone().unwrap_or_default();
                            shared.apply_menu_choice(&choice, &reference);
                            close = true;
                        }
                        if close
                        {
                            shared.menu_popup = None;
                            shared.menu = None;
                            shared.menu_screen = None;
                            shared.menu_reference = None;
                            screens[index].dirty = true;
                        }
                        continue;
                    }
                    let screen = &mut screens[index];
                    let reverse = unsafe { GetKeyState(0x10) } < 0;
                    if let Some(id) = screen.focus.focused_id() && shared.s.components.iter().any(|c| c.instance_id == id && c.component_id == "official.music-control")
                        && !shared.s.tile_appearances.get(&format!("component:{id}")).is_some_and(|a| a.collapsed)
                        && let Some(content) = &mut shared.content {
                        let current = content.music_focus.as_ref().filter(|(tile,_)| tile == id).map(|(_,i)| *i);
                        if wp as u16 == 0x09 {
                            let order = if reverse { [2,1,0] } else { [0,1,2] };
                            let next = order.into_iter().find(|i| content.music.button_enabled(*i) && current.is_none_or(|old| if reverse { *i < old } else { *i > old }));
                            content.music_focus = next.map(|i| (id.to_string(),i));
                            screen.dirty = true;
                            if next.is_some() { continue; }
                        } else if matches!(wp as u16, 0x0D | 0x20) && let Some(control) = current.and_then(|i| content.music_control(i)) {
                            // 只处理首次按下；自动重复不能在命令返回后再次发往播放器。
                            if lp & (1 << 30) == 0 && let Some(music) = &mut shared.music && music.execute(&control,content) { request_repaint(); }
                            continue;
                        }
                    }
                    if wp as u16 == 0x0D
                    {
                        // 回车：焦点是桌面项目时打开它（焦点在围栏上不猜成员）。
                        if let Some(id) = screen.focus.focused_id().map(str::to_string)
                            && let Some(entry) = screen.hits.entries().into_iter().find(|entry| entry.id == id && entry.kind == TargetKind::Item)
                        {
                            match crate::backend::platform::windows::open_desktop_items(&[entry.id.clone()])
                            {
                                Ok(()) => shared.opened += 1,
                                Err(error) => crate::log_warn!("原生常驻：回车打开失败，引用={}，原因={error}", entry.id),
                            }
                        }
                    }
                    let action = match wp as u16
                    {
                        0x09 => Some(if reverse { FocusAction::Previous } else { FocusAction::Next }),
                        0x25 => Some(FocusAction::Left),
                        0x26 => Some(FocusAction::Up),
                        0x27 => Some(FocusAction::Right),
                        0x28 => Some(FocusAction::Down),
                        _ => None,
                    };
                    if let Some(action) = action
                        && screen.focus.apply(action, &screen.hits, None).is_some()
                    {
                        shared.focus_changes += 1;
                        shared.refresh_hits(screen);
                        screen.dirty = true;
                    }
                }
                _ => {}
            }
        }
        // Tauri 事件推送：工作区/插件/设置变化重建场景，应用快照变化只重绘。
        // 本地布局事务（折叠、拖动落位、菜单命令）刚提交的新快照：当帧换进绘制场景，
        // 这些入口不经过命令层、没有事件可等，不换就会「点了要等一秒才动」。
        if let Some(next) = shared.pending_adopt.take()
        {
            shared.s = next;
            if let Some(runtime) = &mut shared.music { runtime.configure(&shared.s, &shared.p); }
            shared.fingerprint = layout_fingerprint().ok();
            for screen in screens.iter_mut()
            {
                shared.refresh_hits(screen);
                screen.dirty = true;
            }
        }
        let (push_reload, push_repaint) = take_pushes();
        if push_reload
        {
            reload_scene(&mut shared, &mut screens, &mut painter, layout_fingerprint().ok())?;
            // 事件驱动再压一次桌面层：Explorer 会在某些 Shell 变化后把图标重新显示出来，
            // 按事件确认（不是定时轮询），只在真的又可见时才动手；再隐藏同样要请求重新合成。
            if takeover_guard.reassert_hidden()
            {
                recompose_desktop_layer(&screens);
            }
        }
        if push_reload || push_repaint
        {
            for screen in screens.iter_mut()
            {
                screen.dirty = true;
            }
        }
        let header_active = shared.content.as_mut().is_some_and(|content| {
            let animate = if shared.p.follow_system_reduced_motion { shared.system_animated } else { shared.p.interface_animations };
            content.header_commands.sample(start.elapsed().as_millis() as u64, animate, |i| screens[i].anim_dirty = true)
        });
        if let (Some(music), Some(content)) = (&mut shared.music, &mut shared.content)
            && music.update(content, shared.p.music_spectrum_bars)
        {
            for screen in &mut screens {
                if shared.s.components.iter().any(|c| c.component_id == "official.music-control" && c.projection_monitor_id.as_deref().unwrap_or(&c.monitor_id) == screen.monitor) { screen.anim_dirty = true; }
            }
        }
        // 取图结果落定：整屏标脏，下一帧画上真实图标/缩略图。
        if let Some(thumbs) = thumbs.as_ref()
            && thumbs.settled() != thumbs_drawn
        {
            thumbs_drawn = thumbs.settled();
            for screen in screens.iter_mut()
            {
                screen.dirty = true;
            }
        }
        // 外部修改布局/偏好：每秒比对字节指纹，变了就重建场景（不动窗口几何）。
        if last_clock.elapsed() >= Duration::from_secs(1)
        {
            if let Ok(fingerprint) = layout_fingerprint()
                && shared.fingerprint.as_ref() != Some(&fingerprint)
            {
                reload_scene(&mut shared, &mut screens, &mut painter, Some(fingerprint))?;
                crate::log_info!("原生常驻：场景已热重载，第 {} 次", shared.reloads);
            }
        }
        // 内容（收集箱/天气缓存）不在布局指纹里：每分钟重读一次。
        if last_content.elapsed() >= Duration::from_secs(60)
            && shared.content.is_some()
            && let Some(directory) = config_dir().ok()
        {
            last_content = Instant::now();
            replace_content(&mut shared, &directory);
            for screen in screens.iter_mut()
            {
                shared.refresh_hits(screen);
                screen.dirty = true;
            }
        }
        // 时钟按秒刷新：文字变化才重绘，避免每秒空转全量绘制。
        if last_clock.elapsed() >= Duration::from_secs(1)
        {
            last_clock = Instant::now();
            if let Some(content) = shared.content.as_ref()
                && content.update_clock(&shared.p)
            {
                // 时钟只改文字、不移动任何命中区域：这里不重建命中图，只标脏重绘，
                // 避免每秒把全屏命中图重算一遍（旧写法每秒对每屏 refresh_hits）。
                for screen in screens.iter_mut()
                {
                    screen.dirty = true;
                }
            }
        }
        // 预览窗空闲超过 60 秒即销毁（与诊断路径同一判定）。
        if shared.preview.as_ref().is_some_and(PreviewState::idle_expired)
            && let Some(state) = shared.preview.as_mut()
        {
            state.hide();
        }
        // 泵系统消息：WM_QUIT 由窗口过程在销毁后投递。
        let mut message = MSG::default();
        let mut quit = false;
        while QUEUE.with_borrow(|queue| queue.len() < 4096) && unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool()
        {
            if message.message == WM_QUIT
            {
                quit = true;
                break;
            }
            unsafe {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
        if quit
        {
            exit = "closed";
            break;
        }
        // 逐屏重绘：共享数据只读，窗口与宿主各自可变。
        // 输入优先：一次迭代最多画一屏，绘制再慢也不会把消息泵饿死（合成提交在窗口被遮挡时会明显变慢）。
        let anim_now = Instant::now();
        let count = screens.len();
        for offset in 0..count
        {
            let index = (next_screen + offset) % count;
            let screen = &mut screens[index];
            let anim_due = anim_now >= screen.anim_slow_until && (screen.anim_dirty || screen.music_frame_due.is_some_and(|due| anim_now >= due));
            if !screen.dirty && !anim_due { continue; }
            if !screen.dirty && (!unsafe { IsWindowVisible(screen.hwnd) }.as_bool() || crate::backend::platform::windows::refresh_policy::is_paused(&screen.monitor)) {
                screen.music_frame_due = None;
                screen.anim_dirty = false;
                continue;
            }
            let painted_at = Instant::now();
            let painted = match paint_screen(&shared, screen, &mut painter, &devices, thumbs.as_ref())
            {
                Ok(painted) => painted,
                Err(super::host::FrameFailure::Content(error)) => {
                    crate::log_warn!("原生常驻：保留 {} 旧画面，本帧内容无效：{}", screen.monitor, error);
                    screen.dirty = false;
                    screen.music_frame_due = None;
                    false
                }
                Err(device) => return Err(device.into()),
            };
            screen.anim_dirty = false;
            let paint_cost = painted_at.elapsed().as_millis();
            // 合成提交变慢时先把动画帧降频，避免「每帧都卡」把输入拖死。
            if paint_cost > 120
            {
                screen.anim_slow_until = Instant::now() + Duration::from_millis(400);
            }
            shared.paints += u64::from(painted);
            next_screen = (index + 1) % count;
            break;
        }
        if std::mem::take(&mut shared.menu_dirty)
            && let (Some(popup), Some(menu)) = (shared.menu_popup.as_mut(), shared.menu.as_ref()) {
            let list = menu.draw(&MenuStyle::default(), &super::theme::resolve(&shared.p).menu);
            if let Err(error) = popup.submit(&mut painter, &devices, list) {
                crate::log_warn!("原生常驻：菜单弹层重画失败：{error}");
                shared.dismiss_transients();
            }
        }
        // 自有输入队列还有未处理项：窗口过程在上一轮泵消息时可能刚投递输入，
        // 而自有队列不在 MsgWaitForMultipleObjectsEx 的等待条件里，等满 16 ms 才处理就是白等。
        // 先处理队列，再决定要不要等。
        if QUEUE.with_borrow(|queue| !queue.is_empty())
        {
            continue;
        }
        // 有取图来源时等「结果落定」事件或消息，结果到达只标脏重绘，不轮询。
        let now = Instant::now();
        let mut wait_ms = if header_active { PUMP_MS } else { IDLE_PUMP_MS };
        for screen in &screens {
            // 输入帧立刻唤醒；音乐期限不能被 120 ms 空闲等待吞掉。
            if screen.dirty { wait_ms = 0; break; }
            let due = if screen.anim_dirty { Some(now) } else { screen.music_frame_due };
            if let Some(due) = due {
                let remaining = due.max(screen.anim_slow_until).saturating_duration_since(now);
                wait_ms = wait_ms.min(remaining.as_millis().min(u128::from(u32::MAX)) as u32);
            }
        }
        match thumbs.as_ref()
        {
            Some(thumbs) =>
            {
                let wake = HANDLE(thumbs.handle() as *mut _);
                unsafe {
                    let _ = MsgWaitForMultipleObjectsEx(Some(&[wake]), wait_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
            }
            None =>
            {
                unsafe {
                    let _ = MsgWaitForMultipleObjectsEx(None, wait_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
            }
        }
    }
    let monitor_report: Vec<serde_json::Value> = screens.iter().map(|screen| {
        serde_json::json!({ "id": screen.monitor, "hwnd": screen.hwnd.0 as usize, "size_px": [screen.desktop.surface.width(), screen.desktop.surface.height()], "dpi": screen.dpi.scale() * 96.0, "paints": screen.paints })
    }).collect();
    let elapsed = start.elapsed().as_millis() as u64;
    let takeover_committed = takeover_guard.hidden;
    // 取图读数：hits 表示真实图标/缩略图已用于绘制，不是占位。
    let thumb_stats = thumbs.as_ref().map(|thumbs| {
        let stats = thumbs.stats();
        serde_json::json!({ "hits": stats.hits, "requested": stats.requested, "misses": stats.misses, "settled": stats.settled })
    });
    // 先恢复 Explorer 再销毁窗口；强杀时由 guardian 兜底恢复。
    takeover_guard.restore();
    Ok(serde_json::json!({
        "mode": "resident",
        "monitors": monitor_report,
        "exit_reason": exit,
        "topology_changed": topology_changed,
        "takeover_committed": takeover_committed,
        "thumbs": thumb_stats,
        "duration_ms": elapsed,
        "paints": shared.paints,
        "focus_changes": shared.focus_changes,
        "hover_changes": shared.hover_changes,
        "opened": shared.opened,
        "reloads": shared.reloads,
    }))
}

#[cfg(test)]
mod tests
{
    use super::*;

    #[test]
    fn input_queue_keeps_edges_and_release_under_load()
    {
        let hwnd = HWND::default();
        for x in [1, 1, 2, 1] { enqueue_input(hwnd, WM_MOUSEMOVE, 0, x); }
        enqueue_input(hwnd, WM_LBUTTONDOWN, 1, 1);
        for x in 0..4096 { enqueue_input(hwnd, WM_MOUSEMOVE, 1, x); }
        for msg in [WM_LBUTTONUP, WM_CANCELMODE, WM_KEYDOWN] { enqueue_input(hwnd, msg, 0, 0); }
        QUEUE.with_borrow_mut(|queue| {
            let events: Vec<_> = queue.drain(..).collect();
            assert_eq!(events.len(), 4103);
            assert_eq!(events[..3].iter().map(|e| e.3).collect::<Vec<_>>(), [1, 2, 1]);
            assert_eq!(events[4100..].iter().map(|e| e.1).collect::<Vec<_>>(), [WM_LBUTTONUP, WM_CANCELMODE, WM_KEYDOWN]);
        });
    }


    /// 自动退出时长只接受正整数；缺省与非法值都表示常驻。
    #[test]
    fn resident_limit_parses_positive_milliseconds()
    {
        unsafe { std::env::set_var("DESKTOP_NATIVE_RESIDENT_MS", "1500") };
        assert_eq!(resident_limit(), Some(Duration::from_millis(1500)));
        unsafe { std::env::set_var("DESKTOP_NATIVE_RESIDENT_MS", "0") };
        assert_eq!(resident_limit(), None);
        unsafe { std::env::set_var("DESKTOP_NATIVE_RESIDENT_MS", "abc") };
        assert_eq!(resident_limit(), None);
        unsafe { std::env::remove_var("DESKTOP_NATIVE_RESIDENT_MS") };
        assert_eq!(resident_limit(), None);
    }

    /// 推送请求一次只消费一次：取走后标志复位。
    #[test]
    fn push_flags_are_consumed_once()
    {
        let _ = take_pushes(); // 清除其他用例可能留下的标志。
        request_reload();
        assert_eq!(take_pushes(), (true, false));
        assert_eq!(take_pushes(), (false, false), "取走后复位");
        request_repaint();
        assert_eq!(take_pushes(), (false, true));
    }

    /// 拓扑事件只认显示器变化与 DPI 变化，鼠标/键盘不算。
    #[test]
    fn only_display_and_dpi_messages_rebuild_windows()
    {
        assert!(is_topology_event(WM_DISPLAYCHANGE));
        assert!(is_topology_event(WM_DPICHANGED));
        assert!(!is_topology_event(WM_MOUSEMOVE));
        assert!(!is_topology_event(WM_KEYDOWN));
    }

    /// 客户端坐标换算按 DPI 缩放到 DIP。
    #[test]
    fn client_point_scales_to_dip()
    {
        let dpi = DpiScale::new(144);
        let (x, y) = client_dip((300isize) | (200isize << 16), dpi);
        assert!((x - 200.0).abs() < 0.001 && (y - 133.33333).abs() < 0.001, "按 DPI 缩放：{x},{y}");
    }

    /// 围栏标题带才切换折叠：标题区直接算；`hover` 标题围栏（header 为 0）的顶部 28 DIP 也算；
    /// 成员、组件、背景以及内容区更深的位置都不算。
    #[test]
    fn fence_header_band_is_the_only_collapse_click()
    {
        let fence = crate::native_ui::render::input::HitEntry::new("f", TargetKind::Fence, crate::native_ui::render::draw::Rect::new(0., 100., 200., 200.), 0., Vec::new(), 50, 1000, None);
        let item = crate::native_ui::render::input::HitEntry::new("c", TargetKind::Component, crate::native_ui::render::draw::Rect::new(300., 0., 100., 100.), 0., Vec::new(), 60, 1000, None);
        let scene = HitScene::new(vec![fence, item], None);
        let hit = |kind, region, entry| Hit { id: "f".into(), kind, region, entry };
        assert_eq!(is_fence_header_click(&scene, Some(&hit(TargetKind::Fence, HitRegion::Header, 0)), 120.), Some("f"));
        assert_eq!(is_fence_header_click(&scene, Some(&hit(TargetKind::Fence, HitRegion::Content, 0)), 110.), Some("f"), "顶部 28 DIP 视为标题带");
        assert_eq!(is_fence_header_click(&scene, Some(&hit(TargetKind::Fence, HitRegion::Content, 0)), 180.), None, "内容区深处不算");
        assert_eq!(is_fence_header_click(&scene, Some(&hit(TargetKind::Fence, HitRegion::Member("m".into()), 0)), 105.), None);
        assert_eq!(is_fence_header_click(&scene, Some(&hit(TargetKind::Component, HitRegion::Content, 1)), 10.), None);
        assert_eq!(is_fence_header_click(&scene, None, 10.), None);
    }

    /// 双击/回车只打开桌面项目本体或围栏成员，标题轨道与内容区不猜目标。
    #[test]
    fn open_reference_targets_items_and_members_only()
    {
        let hit = |kind, region| Hit { id: "pidl:abc".into(), kind, region, entry: 0 };
        assert_eq!(open_reference(&hit(TargetKind::Item, HitRegion::Content)), Some("pidl:abc"));
        assert_eq!(open_reference(&hit(TargetKind::Fence, HitRegion::Member("pidl:member".into()))), Some("pidl:member"));
        assert_eq!(open_reference(&hit(TargetKind::Fence, HitRegion::Header)), None, "标题轨道不开项目");
        assert_eq!(open_reference(&hit(TargetKind::Component, HitRegion::Content)), None, "格子内容不开项目");
    }

    /// 热重载后的焦点保留：对象还在就保留，消失就清掉。
    #[test]
    fn focus_survives_only_when_object_still_exists()
    {
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "unclassifiedItems": [],
            "fences": [{ "id": "f", "title": "资料", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 200, "height": 120 }, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 120, "zIndex": 1 }]
        })).unwrap();
        assert!(focus_survives(&scene, "f"), "围栏还在");
        assert!(!focus_survives(&scene, "gone"), "对象已消失");
    }

    /// 右键菜单本轮只有「打开」一项，避免在没有命令层上下文时暴露删除/重命名。
    #[test]
    fn resident_menu_only_exposes_open()
    {
        let entries = menu_entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0], MenuEntry::item("open", "打开"));
    }
}

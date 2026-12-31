//! 常驻原生桌面运行器（阶段 5）。
//!
//! 每台显示器一块透明宿主窗口，共享同一份场景、插件装配与收集箱/天气内容；输入按窗口句柄路由到对应屏，
//! 焦点、悬停、滚动拖动、右键菜单与悬停预览各自只作用于一屏。验证时用 `DESKTOP_NATIVE_RESIDENT_MS` 到期退出。
//!
//! 呈现路径只有一条：隐藏创建独立顶层透明宿主并锚定在 Explorer 桌面壳正上方、普通窗口下方；全部屏首帧成功后才隐藏
//! 系统图标。应用层不挂进 Shell 窗口树、不参与壁纸绘制或刷新，系统壁纸/动态壁纸独立更新；退出或失败先恢复
//! Explorer，强杀由 guardian 恢复。`--native-surface-resident` 与正式启动走同一个入口。
//! Tauri 托管入口已接入应用句柄（编辑窗与命令层可用），并订阅工作区/插件/设置/应用事件重绘。
//! 显示器拓扑/DPI 变化由外层整组重建（上限 8 次）。
//! 尚未接入：浮岛与原生通知仍由 Tauri 窗口承载。

#[path = "menu_session.rs"]
mod menu_session;
#[path = "modal_scroll.rs"]
mod modal_scroll;
#[path = "resident_music.rs"]
mod resident_music;
#[path = "session.rs"]
mod session;
#[path = "show_desktop.rs"]
mod show_desktop;
#[path = "topology_watch.rs"]
mod topology_watch;
use crate::backend::platform::shell::DragLifetime;
use menu_session::{Cascade, MenuScreen, MenuSession};
use resident_music::MusicRuntime;
use session::{Command, ControlInput, ControlView, DesktopSession, PortalCommand, PortalPointer, SelectEvent, StepOutcome, SurfaceEvent, SurfaceSession, WindowCommand, reference_label, selection_summary};
use show_desktop::ShowDesktopLayer;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use crate::backend::app::recovery::GuardianProcess;
use crate::backend::platform::windows::{ShellDesktopState, anchor_layer_above_shell, desktop_items_setting_visible, desktop_items_visible, discover_shell_desktop, redraw_shell_desktop, set_desktop_items_visible};
use crate::contracts::WorkspaceSnapshot;
use crate::contracts::settings::ApplicationPreferences;
use crate::native_ui::render::layer_trace;
use windows::{
    Win32::{
        Foundation::{E_FAIL, ERROR_CLASS_ALREADY_EXISTS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::Gdi::{ScreenToClient, ValidateRect},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Accessibility::{NotificationKind_Other, NotificationProcessing_CurrentThenMostRecent, UiaClientsAreListening, UiaHostProviderFromHwnd, UiaRaiseNotificationEvent},
            Controls::WM_MOUSELEAVE,
            Input::KeyboardAndMouse::{GetAsyncKeyState, GetCapture, GetFocus, GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent},
            WindowsAndMessaging::*,
        },
    },
    core::{BSTR, Error, HSTRING, Result, w},
};

use super::{
    content::{CollectSort, CollectSource, CollectView, Content},
    geometry::{DpiScale, HostGeometry, PixelRect},
    host::{Devices, SurfaceHost},
    input::{DesktopCursor, FocusAction, Hit, HitRegion, HitScene, ItemPress, TargetKind, TileGestureKind, cursor_for, gesture_at, hover_identity, open_reference, preview_suppresses, tile_gesture_bounds},
    menu::{MenuEntry, MenuEvent, MenuStyle},
    menu_popup::MenuPopup,
    painter::Painter,
    preview_hover::{HoverAction, HoverPreview},
    preview_window::{PreviewContent, PreviewState},
    rename_edit::{PortalItemTarget, RENAME_BLUR, RENAME_CANCEL, RENAME_COMMIT, RenameColors, RenameEdit, RenameTarget, color_ref, rename_pixels},
    thumbs::Thumbs,
    workspace_scene::{BlockKeys, PluginStage, SceneCache, component_content_box, config_dir, draw_with_focus_content_thumbs_plugins_selected_cached, item_name_rect, portal_content_box, read_scene, scene_hits},
};
#[cfg(test)]
use crate::native_ui::render::content::collect_bands;
use crate::native_ui::render::draw::Rect;

/// 同屏的悬停反馈和动画共用一个帧预算。
const FRAME_INTERVAL: Duration = Duration::from_nanos(1_000_000_000u64.div_ceil(60));
/// 没有动画要跟时的等待上限：输入消息会唤醒等待，空闲时不必 16ms 空转（旧值让空闲 CPU 白烧）。
const IDLE_PUMP_MS: u32 = 120;

/// 外部推送（Tauri 事件）请求一次重绘：只换画面，不重建场景。
static REPAINT: AtomicBool = AtomicBool::new(false);
/// 系统强调色变化：重解析主题并失效场景块，不能用普通重绘代替。
static ACCENT_CHANGED: AtomicBool = AtomicBool::new(false);
/// 外部推送请求重建场景（工作区/插件/设置变化）。
static RELOAD: AtomicBool = AtomicBool::new(false);
/// 收集缩略图后台完成：独立标脏，由常驻泵合并成一次只重读收集类别的刷新，不等磁盘轮询。
static COLLECT_THUMBS_DIRTY: AtomicBool = AtomicBool::new(false);

/// 外部数据已到时唤醒现有 Win32 消息泵，不等空闲轮询，也不强制绘制其它屏。
static PUMP_THREAD: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
pub(super) fn wake_pump()
{
    let id = PUMP_THREAD.load(Ordering::Acquire);
    if id != 0
    {
        unsafe {
            let _ = PostThreadMessageW(id, WM_NULL, WPARAM(0), LPARAM(0));
        }
    }
}
struct PumpGuard;
impl Drop for PumpGuard
{
    fn drop(&mut self) { PUMP_THREAD.store(0, Ordering::Release); }
}

/// 跨线程的单屏请求按显示器去重，由常驻泵统一消费。
static SCREEN_REPAINTS: std::sync::Mutex<std::collections::BTreeSet<String>> = std::sync::Mutex::new(std::collections::BTreeSet::new());

pub fn request_repaint_screen(monitor: &str)
{
    if SCREEN_REPAINTS.lock().unwrap_or_else(|e| e.into_inner()).insert(monitor.to_owned())
    {
        wake_pump();
    }
}

/// 广播：所有屏各画一帧（数据/设置变化）。悬停、动画和单屏操作走所属屏。
pub fn request_repaint()
{
    if !REPAINT.swap(true, Ordering::SeqCst)
    {
        wake_pump();
    }
}

/// 请求重建场景（工作区/插件/设置变化时调用）。
pub fn request_reload()
{
    mark_notice();
    if !RELOAD.swap(true, Ordering::SeqCst)
    {
        wake_pump();
    }
}

/// 收集缩略图后台任务完成或回退到图：唤醒泵重读桌面收集类别，并叫醒浮岛只重读收集卡（跨线程安全）。
pub(super) fn collect_thumbnail_changed()
{
    COLLECT_THUMBS_DIRTY.store(true, Ordering::Release);
    super::island_runtime::refresh_collect_card();
    wake_pump();
}

/// 取出并清空两类推送请求，返回 (需要重建, 需要重绘)。
fn take_pushes() -> (bool, bool) { (RELOAD.swap(false, Ordering::SeqCst), REPAINT.swap(false, Ordering::SeqCst)) }
/// 待重读的内容类别位：多个通知在合并窗口内累积，一次后台读取只读这些类别。
static RELOAD_KINDS: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// 取出并清空类别位；没有显式类别时按全量（启动后的首次读取）。
fn take_reload_kinds() -> u8
{
    let kinds = RELOAD_KINDS.swap(0, Ordering::SeqCst);
    if kinds == 0 { crate::native_ui::render::content::RELOAD_ALL } else { kinds }
}
/// 最早一条尚未呈现的通知到达时刻：把「通知→首个可见帧」记成一段实测。
///
/// 只保留最早一条：用户感知的是第一个迟到的画面，后续同类通知不重置起点。
static NOTICE_AT: std::sync::Mutex<Option<std::time::Instant>> = std::sync::Mutex::new(None);

/// 记下最早一条未呈现通知的到达时刻。
fn mark_notice()
{
    if let Ok(mut slot) = NOTICE_AT.lock()
    {
        slot.get_or_insert_with(std::time::Instant::now);
    }
}

/// 取走最早一条通知的到达时刻（呈现后清空）。
fn take_notice() -> Option<std::time::Instant> { NOTICE_AT.lock().ok().and_then(|mut slot| slot.take()) }

/// 只重读指定类别的内容：通知方声明自己改变了什么，未变的功能块保留上一次结果。
fn request_reload_kinds(kinds: u8)
{
    RELOAD_KINDS.fetch_or(kinds, Ordering::SeqCst);
    mark_notice();
    request_reload();
}

/// 已保存的收集正文：命令层保存成功后写入，桌面主循环下一轮取走并即时投影。
///
/// 按文件名合并：同名后写覆盖前写（只留最新一版），不同名共存、互不顶掉。
/// 正文不进公共事件、不落日志。
static COLLECT_SAVED: std::sync::Mutex<Option<std::collections::HashMap<String, String>>> = std::sync::Mutex::new(None);

/// 命令层入口：收集项保存成功后把最新正文交给桌面主循环，`name` 是相对文件名。
pub(crate) fn collect_saved(name: &str, text: &str)
{
    if let Ok(mut slot) = COLLECT_SAVED.lock()
    {
        slot.get_or_insert_with(std::collections::HashMap::new).insert(name.to_string(), text.to_string());
    }
    request_repaint();
}

/// 主循环整批取走待投影的正文；没有就是空批。
fn take_collect_saved() -> Vec<(String, String)> { COLLECT_SAVED.lock().ok().and_then(|mut slot| slot.take()).map(|pending| pending.into_iter().collect()).unwrap_or_default() }

/// 权威天气事件槽位：同一份脱敏预报分给桌面与浮岛，不经过 WebView 事件载荷。
///
/// 只保留最新一份（后到覆盖先到）：一次业务事件只更新一份权威数据，两个呈现位各取一次。
static WEATHER_FORECASTS: std::sync::Mutex<Option<std::collections::HashMap<String, std::sync::Arc<serde_json::Value>>>> = std::sync::Mutex::new(None);
/// 浮岛侧的同一份预报：**各自一份槽位**，两个呈现位不会互相 `take` 掉对方的。
/// 单次分发写入两处，`Arc` 相同，数据只有一份。
static WEATHER_FORECASTS_ISLAND: std::sync::Mutex<Option<std::sync::Arc<serde_json::Value>>> = std::sync::Mutex::new(None);

/// 一份预报的合并键：同一来源 + 同一城市只保留最新一份，不同绑定之间不互相吞掉。
fn forecast_binding_key(forecast: &serde_json::Value) -> String
{
    let source = forecast["source"].as_str().unwrap_or_default();
    let city = forecast["city"]["id"].as_str().unwrap_or_default();
    format!("{source}\u{1f}{city}")
}

/// 后台调度取数成功后调用：把同一份预报投给原生呈现位，不读盘、不广播正文。
///
/// 按 `(source, city.id)` 合并：相邻到达的两个不同绑定都会保留，各自更新对应的格子与浮岛卡。
pub(crate) fn weather_forecast(forecast: &serde_json::Value, island_target: bool)
{
    let key = forecast_binding_key(forecast);
    let shared = std::sync::Arc::new(forecast.clone());
    if let Ok(mut slot) = WEATHER_FORECASTS.lock()
    {
        slot.get_or_insert_with(std::collections::HashMap::new).insert(key.clone(), std::sync::Arc::clone(&shared));
    }
    // 只有岛正在运行才入槽：没有岛消费者时不能无限积累（否则一个长时间开着的桌面会一直攒 payload）。
    if island_target && super::island_runtime::island_running()
    {
        // 浮岛只有一个当前绑定。无关桌面城市不入岛槽，更不能淘汰它的最新消息。
        if let Ok(mut slot) = WEATHER_FORECASTS_ISLAND.lock()
        {
            *slot = Some(shared);
        }
        super::island_runtime::wake_island();
    }
    request_repaint();
}

/// 取走全部待消费的预报（每个绑定一份；桌面主循环一次取空，浮岛另行消费）。
pub(crate) fn take_weather_forecasts() -> Vec<std::sync::Arc<serde_json::Value>> { WEATHER_FORECASTS.lock().ok().and_then(|mut slot| slot.take()).map(|pending| pending.into_values().collect()).unwrap_or_default() }

/// 浮岛侧取走自己那份（与桌面互不抢占）。
pub(crate) fn take_island_weather_forecasts() -> Vec<std::sync::Arc<serde_json::Value>> { WEATHER_FORECASTS_ISLAND.lock().ok().and_then(|mut slot| slot.take()).into_iter().collect() }

/// 一屏的运行状态：窗口、几何、焦点与命中。
/// 命中图上次重算的输入签名：工作区修订、显示器几何、焦点、偏好与插件帧任何一项变化都必须重算。
#[derive(Clone, PartialEq)]
struct HitInputs
{
    scene: WorkspaceSnapshot,
    geometry: HostGeometry,
    focus: Option<String>,
    preferences: ApplicationPreferences,
    plugins: Option<crate::native_ui::render_tree::PluginTiles>,
    font_generation: crate::native_ui::render::typography::FontGeneration,
}

impl HitInputs
{
    fn capture(scene: &WorkspaceSnapshot, geometry: HostGeometry, focus: Option<&str>, preferences: &ApplicationPreferences, plugins: Option<&crate::native_ui::render_tree::PluginTiles>, font_generation: crate::native_ui::render::typography::FontGeneration) -> Self { Self { scene: scene.clone(), geometry, focus: focus.map(str::to_string), preferences: preferences.clone(), plugins: plugins.cloned(), font_generation } }

    fn same_as(&self, scene: &WorkspaceSnapshot, geometry: HostGeometry, focus: Option<&str>, preferences: &ApplicationPreferences, plugins: Option<&crate::native_ui::render_tree::PluginTiles>, font_generation: crate::native_ui::render::typography::FontGeneration) -> bool { self.scene == *scene && self.geometry == geometry && self.focus.as_deref() == focus && self.preferences == *preferences && self.plugins.as_ref() == plugins && self.font_generation == font_generation }
}

struct Screen
{
    hwnd: HWND,
    monitor: String,
    desktop: HostGeometry,
    dpi: DpiScale,
    /// 选择、焦点、项目按压与框选由会话唯一持有；窗口不保存副本。
    session: SurfaceSession,
    hits: HitScene,
    hit_inputs: Option<HitInputs>,
    hovered: Option<String>,
    work_dip: super::draw::Rect,
    work_offset: (i32, i32),
    /// 每实例拥有独立动画及上次实际提交的按钮位置；不属于本屏的实例不入表。
    music_motion: std::collections::HashMap<String, (super::music_tile::MusicMotion, Option<[super::draw::Rect; 3]>)>,
    /// 此屏的橙条轨道与最早到期时刻。
    motion: super::focus_bar::ScreenMotion,
    motion_due: Option<Instant>,
    /// 只在本屏音乐采样或内容更新时推进，避免无关动画刷新音乐块。
    music_revision: u64,
    music_frame_due: Option<Instant>,
    music_next_allowed: Instant, // 合并频谱推送与歌词动画，两者共用用户配置的帧预算。
    hovered_control: Option<(String, String)>,
    /// 门户列表当前悬停行：实例 + 行下标；离开门户时清掉。
    portal_hover: Option<(String, usize)>,
    /// 这一屏发布命中区时的门户目录哈希：目录变了就得重发，否则投放会按旧目录移动真实文件。
    portal_dirs: u64,
    /// 收集箱当前悬停行：实例 + 行下标；只改条目强调表面，与预览行共用命中。
    collect_hover: Option<(String, usize)>,
    /// 逐块复用的场景缓存：全局输入不变时未变的内容块直接复用上一帧绘制列表。
    scene_cache: SceneCache,
    /// 拖动中：项目集合、指针位置与目标围栏（`None` 表示未归类区域）。
    drag: Option<(Vec<String>, (f32, f32), Option<String>)>,
    /// 格子按住待跟手：起点几何 + 手势种类；下一次指针移动即变成拖拽/缩放。
    tile_press: Option<TileGesture>,
    /// 收集行按下时冻结身份；列表刷新或排序不能把拖出目标换成另一条。
    collect_press: Option<CollectPress>,
    /// 格子拖拽/缩放进行中：实时预览边界，释放时提交一次。
    tile_drag: Option<TileGesture>,
    /// 指针当前落在这块格子的哪种手势区：按下、hover 与窗口光标共用这一条判定，不各算一套。
    hover_zone: Option<TileGestureKind>,
    /// 单项 hover 身份（围栏成员 / 顶层未归类项）；容器身份仍走 `hovered`，两者不合并。
    hover_member: Option<String>,
    fence_scroll_hover: Option<String>,
    fence_scroll_drag: Option<(String, f32)>,
    /// 外部投放用的几何槽位：命中图更新后同步，OLE 线程只读。
    drop_scene: crate::backend::platform::windows::native_drop::DropSceneHandle,
    /// 行布局与收集块共用失效条件；音乐动画帧不重复对收集项排序。
    collect_drop_keys: Vec<(String, super::draw::Rect, u64)>,
    // OLE 临时滚动的原点及布局修订；不能覆盖并发采纳的新布局。
    drop_scroll_origin: Option<(String, f64, u64)>,
    drop_scroll_due: Option<Instant>,
    drop_dwell: FenceDwell, // 只随原生拖入临时展开，不写布局。
    // 真实 Over 与边缘滚动共用同一对子层。
    drop_feedback: Option<std::rc::Rc<dyn Fn(Option<crate::backend::platform::windows::native_drop::FenceFrame>)>>,
    /// 已注册的投放接口：必须持有到窗口销毁。
    drop_target: Option<windows::Win32::System::Ole::IDropTarget>,
    host: SurfaceHost,
    paints: u64,
    dirty: bool,
    /// 下一次可合并的悬停反馈；暂停期间只记恢复需求。
    next_frame: Instant,
    resume_pending: bool,
    /// 慢提交只延后本屏动画，不影响另一屏的到期时间。
    anim_slow_until: Instant,
    /// 上一帧成功提交的绘制列表：用来算增量脏区。
    frames: super::presentation::SurfaceFrames,
}

/// 宿主因系统主题、调参版本或偏好通知手工使一屏场景失效的唯一入口。
/// 两个引用来自同一屏；资源重建、命中刷新与唤醒各由原触发方负责。
fn invalidate_screen_scene(scene_cache: &mut SceneCache, dirty: &mut bool)
{
    scene_cache.clear();
    *dirty = true;
}

/// 主题/偏好/调参变化只标脏并同步参数快照；参数指纹变化时由 SceneCache 内部清块，不再由宿主手工清缓存。
fn sync_screen_scene(scene_cache: &mut SceneCache, dirty: &mut bool, p: &ApplicationPreferences)
{
    let _ = scene_cache.sync_params(p);
    *dirty = true;
}

/// 画帧和等待共用同一个截止时间，内容变化可在暂停期间合并提交一次。
fn frame_due(now: Instant, dirty: bool, animation: Option<Instant>, visible: bool, paused: bool, next_frame: Instant) -> Option<Instant>
{
    if dirty { return Some(now); }
    if visible && !paused { animation.map(|due| due.max(next_frame)) } else { None }
}

impl Screen
{
    /// 同屏的悬停、时钟等可替换样本共用已安排的期限。
    fn request_motion_frame(&mut self)
    {
        self.motion_due = Some(self.motion_due.map_or(self.next_frame, |due| due.min(self.next_frame)));
    }

    fn animation_due(&self, header: Option<Instant>) -> Option<Instant>
    {
        [self.motion_due, self.music_frame_due, header].into_iter().flatten().min().map(|due| due.max(self.anim_slow_until))
    }

    /// 当前宿主屏作为打开菜单的坐标和动作上下文。
    fn menu_screen(&self) -> MenuScreen { MenuScreen { work: self.work_dip, dpi: self.dpi, offset_px: self.work_offset, monitor: Some(self.monitor.clone()) } }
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

/// 一级菜单动作的互斥目标；领域计划可以同时带命中引用。
enum MenuTarget
{
    Tile(String),
    FenceSort(String),
    CollectSort(String),
    /// 菜单打开时的记录身份；列表重排不改变移除目标。
    CollectItem
    {
        instance: String,
        name: String,
    },
    PortalCrumbs
    {
        portal: String,
        paths: Vec<String>,
    },
    Workspace
    {
        plan: Option<crate::backend::commands::workspace_menu::MenuPlan>,
        reference: Option<String>,
    },
}

/// 点选或键盘激活来自哪一层，不以父计划有围栏代替事件来源。
#[derive(Clone, Copy)]
enum MenuEntryOrigin
{
    Root,
    Child,
}

impl MenuTarget
{
    /// 围栏级联和重命名共用父计划的围栏身份。
    fn planned_fence(&self) -> Option<&str>
    {
        match self
        {
            Self::Workspace { plan: Some(plan), .. } => plan.fence_id.as_deref(),
            _ => None,
        }
    }
}

/// 全部屏共享的状态：场景、内容、插件帧、预览与菜单。
/// 桌面上某个文件/快捷方式的名称文本盒：未归类项取自身格子，围栏成员取所属围栏的成员格子与布局方式。
/// 名称盒与绘制同源按角色最终字号与实测行盒解析（未归类项 DesktopItemName、成员 FenceMemberName，默认标准−1）。
fn desktop_item_name_rect(s: &WorkspaceSnapshot, hits: &HitScene, item_id: &str, p: &ApplicationPreferences) -> Option<Rect>
{
    use crate::native_ui::render::typography::Role;
    let item_face = super::workspace_scene::ItemNameFace::resolve(p, Role::DesktopItemName);
    let member_face = super::workspace_scene::ItemNameFace::resolve(p, Role::FenceMemberName);
    for entry in hits.entries()
    {
        if entry.kind == TargetKind::Item && entry.id == item_id
        {
            return Some(item_name_rect(entry.rect, false, &item_face));
        }
        // 部分可见成员在命中图里被裁到了内容框/视口；定位编辑窗必须取绘制用的原始格子。
        let cell = entry.clipped_member_frames.iter().find(|(member, _)| member == item_id).map(|(_, rect)| *rect).or_else(|| entry.members.iter().find(|(member, _)| member == item_id).map(|(_, rect)| *rect));
        if let Some(cell) = cell
        {
            let list_mode = s.fences.iter().find(|fence| fence.id == entry.id && fence.members.iter().any(|member| member == item_id)).is_some_and(|fence| fence.layout_mode == crate::contracts::FenceLayoutMode::List);
            return Some(item_name_rect(cell, list_mode, &member_face));
        }
    }
    None
}

/// 重命名编辑窗预填的当前显示名：优先 Shell 已枚举的显示名，未就绪时退回引用末段。
fn desktop_item_title(item_id: &str, thumbs: Option<&Thumbs>) -> String { thumbs.and_then(|thumbs| thumbs.label(item_id)).map(str::to_string).unwrap_or_else(|| std::path::Path::new(item_id).file_name().and_then(|name| name.to_str()).map(str::to_string).unwrap_or_else(|| item_id.trim_start_matches(r"\\?\").to_string())) }

/// 桌面项目提交前过滤空名与原值：两种情况都不发 Shell 请求，原名在画面上保持不变。
fn desktop_rename_name<'a>(original_name: &str, text: &'a str) -> Option<&'a str> { if text.trim().is_empty() || text == original_name { None } else { Some(text) } }

/// 编辑窗字号（DIP，保留小数）：围栏标题与桌面项目复用 FenceTitle 角色最终字号（`fence.title.fontOffset`
/// 回退全局 `official.title.fontOffset`，不再读独立 edit 键）；门户行仍按门户布局字号，仅夹到旧有效范围。
fn rename_editor_font_size(p: &ApplicationPreferences, override_size: Option<f32>) -> f32
{
    match override_size
    {
        Some(size) => size.clamp(8., 32.),
        None =>
        {
            let params = crate::native_ui::render::ui_params::UiParams::load(p);
            super::workspace_scene::title_size_typography("fence", crate::native_ui::render::typography::Role::FenceTitle, p, &params)
        }
    }
}

/// 门户项目提交前过滤空名、纯空白与原值（去首尾空白后仍是原名）：不调用 Shell，原名保持。
fn portal_rename_name<'a>(original_name: &str, text: &'a str) -> Option<&'a str>
{
    let name = text.trim();
    (!name.is_empty() && name != original_name).then_some(name)
}

/// 按当前门户会话、滚动与屏幕几何定位目标行名称盒：门户、绑定根、当前目录与条目都必须仍匹配，滚出视口或折叠即放弃。
fn portal_item_name_box(s: &WorkspaceSnapshot, p: &ApplicationPreferences, content: &Content, monitor: &str, desktop: HostGeometry, ticket: &crate::backend::commands::folder_portal::PortalRenameTicket) -> Option<(Rect, f32)>
{
    if !p.folder_portal_enabled || ticket.portal_id.is_empty()
    {
        return None;
    }
    // 纯内存定位：票据的根/目录已由后台菜单线程规范化，泵线程不 canonicalize（慢盘/SMB 不冻结桌面消息）。
    s.folder_portals.iter().find(|portal| portal.id == ticket.portal_id && portal.monitor_id == monitor)?;
    let view = content.portal_view(&ticket.portal_id)?;
    if view.root != ticket.root_path || view.current != ticket.current_path || view.state != super::portal_tile::PortalState::Ready
    {
        return None;
    }
    let index = view.items.iter().position(|item| item.name == ticket.name)?;
    let area = super::workspace_scene::portal_content_box(s, p, monitor, desktop, &ticket.portal_id)?;
    let layout = super::portal_tile::layout(&view, area, content.portal_scroll(&ticket.portal_id), p.font_size as f32);
    let rect = super::portal_tile::visible_name_rect(&layout, index)?;
    Some((rect, layout.font_size))
}

/// 后台线程验证菜单前基线身份是否仍是磁盘当前对象；不能重新采集并覆盖 ticket.identity。
fn portal_ticket_still_current(ticket: &crate::backend::commands::folder_portal::PortalRenameTicket) -> bool { ticket.identity.matches(&std::path::Path::new(&ticket.current_path).join(&ticket.name)) }

/// 提交时在泵线程捕获的纯内存门户事实；此函数不调用任何文件系统 API。
#[derive(Clone, Debug, Eq, PartialEq)]
struct PortalRenameGuard
{
    /// 工作区场景中该门户的原始绑定根字符串；规范化与身份比对交给提交后台线程。
    portal_root_path: String,
}

/// 提交入口的纯内存过滤：同一门户仍在工作区、会话根与当前目录未变且条目仍在；不查盘。
fn portal_rename_guard(s: &WorkspaceSnapshot, content: Option<&Content>, target: &PortalItemTarget) -> std::result::Result<PortalRenameGuard, String>
{
    let portal = s.folder_portals.iter().find(|portal| portal.id == target.portal_id).ok_or_else(|| "门户已不存在".to_string())?;
    let content = content.ok_or_else(|| "门户会话不可用".to_string())?;
    let view = content.portal_view(&target.portal_id).ok_or_else(|| "门户会话已不存在".to_string())?;
    if view.root != target.root_path || view.current != target.current_path
    {
        return Err("门户已离开原目录".to_string());
    }
    if !view.items.iter().any(|item| item.name == target.original_name)
    {
        return Err("条目已不在当前目录".to_string());
    }
    Ok(PortalRenameGuard { portal_root_path: portal.root_path.clone() })
}

/// 提交后台线程的复核：绑定根仍规范化到同一路径且文件身份未变。必须在后台目录/提交线程调用，泵线程不调用。
fn portal_rename_guard_precheck(guard: &PortalRenameGuard, target: &PortalItemTarget) -> std::result::Result<(), String>
{
    let root = std::path::Path::new(&guard.portal_root_path).canonicalize().map_err(|_| "绑定目录已不可访问".to_string())?;
    if root != std::path::Path::new(&target.root_path)
    {
        return Err("门户绑定目录已变化".to_string());
    }
    let path = std::path::Path::new(&target.current_path).join(&target.original_name);
    if !target.identity.matches(&path)
    {
        return Err("文件已变化或不存在".to_string());
    }
    Ok(())
}

/// 把 Shell 已确认的门户重命名落进当前会话：只改仍停留在原目录的同一门户行，随后由目录重读核对磁盘事实。
fn apply_portal_rename_confirmed(shared: &mut Shared, done: &PortalRenameDone) -> bool
{
    if !done.confirmed
    {
        return false;
    }
    let Some(content) = shared.session.content.as_mut()
    else
    {
        return false;
    };
    let portals = content.portals_mut();
    if portals.root(&done.portal_id).as_deref() != Some(done.root_path.as_str()) || portals.current(&done.portal_id).as_deref() != Some(done.current_path.as_str())
    {
        return false; // 已换绑或离开原目录：不改当前目录里的同名条目，交给目录重读显示真实状态。
    }
    if !portals.rename_item(&done.portal_id, &done.old_name, &done.new_name)
    {
        return false;
    }
    shared.hits_request = true; // 重排后的行顺序与目录投放区域必须重建。
    true
}

/// F2 只重命名焦点所在的围栏标题；桌面项目不再有桌面级 F2 入口，改名只由系统 Shell 菜单的 rename 动词进入。
fn f2_fence_rename_target(s: &WorkspaceSnapshot, focused: Option<&str>) -> Option<String>
{
    let focused = focused?;
    s.fences.iter().any(|fence| fence.id == focused).then(|| focused.to_string())
}

struct Shared
{
    s: WorkspaceSnapshot,
    /// 本地布局事务刚返回的新快照：这些入口不经过命令层、没有事件可等，先挂在这里由常驻循环当帧采用。
    pending_adopt: Option<WorkspaceSnapshot>,
    /// 跨屏拖动预览：目标显示器 + 目标屏本地 DIP 边界；由目标屏绘制，源屏不画本地框。
    cross_preview: Option<(String, crate::contracts::WorkspaceRect)>,
    /// 拖动中的冻结内容：源屏与目标屏读同一份，只有位移基准不同（见 [`FrozenDrag`]）。
    frozen: Option<FrozenDrag>,
    /// 系统拖放暂停态：单在途守卫，任何返回路径都必须清空。
    drag_pause: Option<DragPause>,
    /// 因跨屏预览切换需要重绘的显示器：只由输入事件写入，循环取走后清空（不每轮静态标脏）。
    cross_dirty: Vec<String>,
    /// 测试注入的临时工作区状态：生产路径仍走 Tauri 托管状态，测试用临时目录验证真实事务。
    #[cfg(test)]
    test_workspace: Option<crate::backend::features::workspace::WorkspaceState>,
    /// 待接管的工作区焦点（折叠、展开、悬停自动展开都会写）：由常驻循环落到对应屏的焦点状态，
    /// 只改桌面层内部的格子焦点与置顶，不激活 OS 窗口、不扩大后台抢焦点范围。
    focus_request: Option<String>,
    /// 命中图需要按新布局重建（门户列表/平铺切换等只改内容几何的动作）。
    hits_request: bool,
    p: ApplicationPreferences,
    /// 标题工具列的命令状态归外壳：内容重读只换句柄的持有者，不换状态本体。
    titles: std::sync::Arc<crate::native_ui::render::headers::HeaderCommands>,
    session: DesktopSession,
    music: Option<MusicRuntime>, // 多屏共用媒体事件与唯一频谱采集者。
    music_epoch: Instant,
    system_animated: bool, // 只在启动与系统设置事件时读 Windows 值。
    system_dark: bool,     // 当前系统应用深浅模式；跟随系统时主题解析与系统事件比较都用它。
    plugins: std::cell::RefCell<PluginStage>,
    hover: HoverPreview,
    preview: Option<PreviewState>,
    /// 一级与二级菜单的成对资源和路由上下文。
    menu: Option<MenuSession>,
    /// 宿主本轮合并悬停/键盘高亮重绘，不由弹层自行提交。
    menu_dirty: bool,
    /// 围栏标题重命名：用户显式动作打开的临时可激活编辑窗（同一时刻最多一扇）。
    rename_edit: Option<RenameEdit>,
    /// 重命名会话代次：给编辑窗的提交/取消消息配对，旧消息不能落到新会话上。
    rename_generation: u64,
    /// 发起重命名的那一屏：编辑结束后把键盘焦点交回它的宿主（旧界面编辑框卸载后焦点回正文）。
    rename_monitor: Option<String>,
    /// 悬停临时展开中的格子：(格子身份, 进入前的折叠位)；只改内存快照，离开即恢复，不写回偏好。
    hover_expand: Option<(String, bool)>,
    /// 刚被手动折叠的格子：指针离开前不再被悬停自动展开（否则点完立刻自己展开）。
    hover_expand_suppressed: Option<String>,
    /// 菜单刚关闭：按真实指针重新收敛一次悬停临时展开（事件驱动，不是轮询）。
    hover_expand_resettle: bool,
    /// 围栏滚轮停手后待提交的滚动位置：(围栏, 位置, 显示器)；旧页面同一时刻只允许一个写请求，这里同样合并。
    fence_scroll_pending: Option<(String, f32, String)>,
    /// 上述提交的到期时刻：滚轮帧只改本地快照，停手后再落布局事务。
    fence_scroll_due: Option<Instant>,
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

// 只保留最新一次完整设置广播，不在窗口回调中等待磁盘或 Shell。
static PENDING_PREFERENCES: std::sync::Mutex<Option<ApplicationPreferences>> = std::sync::Mutex::new(None);
/// 系统 Shell 菜单 rename 动词请求：菜单线程写入单个项目引用，由常驻循环打开编辑窗。
static PENDING_RENAME_ITEM: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// 系统 Shell 菜单选中 rename 动词后，请求常驻循环按项目名称盒打开编辑窗（后台菜单线程调用，跨线程安全）。
pub(crate) fn request_desktop_item_rename(item_id: String)
{
    *PENDING_RENAME_ITEM.lock().unwrap_or_else(|error| error.into_inner()) = Some(item_id);
    wake_pump();
}

/// 后台 Shell 提交完成的门户重命名回执：只交回常驻泵线程处理，后台线程不直接碰 UI。
struct PortalRenameDone
{
    portal_id: String,
    root_path: String,
    current_path: String,
    old_name: String,
    new_name: String,
    /// Shell 是否确认至少一项成功；未确认时只触发目录重读核对，不改本地行。
    confirmed: bool,
}

/// 待常驻泵线程处理的门户重命名回执队列（正常情况下每次只有一条）。
static PENDING_PORTAL_RENAMES: std::sync::Mutex<Vec<PortalRenameDone>> = std::sync::Mutex::new(Vec::new());
/// 后台线程验证 `ticket.identity.matches` 后交回泵线程打开编辑窗的票据；泵线程不触碰磁盘身份采集。
static VERIFIED_PORTAL_RENAMES: std::sync::Mutex<Vec<crate::backend::commands::folder_portal::PortalRenameTicket>> = std::sync::Mutex::new(Vec::new());

/// 桌面项目快照里的最新已枚举事实：后台事件线程写入，常驻循环换进 `Thumbs`（绘制帧内不枚举）。
static FACTS_QUEUE: std::sync::Mutex<Option<(u64, Vec<crate::contracts::DesktopItem>)>> = std::sync::Mutex::new(None);
/// 唤醒图标事实准备线程。
static FACTS_WAKE: std::sync::Condvar = std::sync::Condvar::new();
/// 准备好的事实表 + 目录集合 + 对应快照版本，等泵线程换入。
static FACTS_READY: std::sync::Mutex<Option<(u64, std::collections::HashMap<String, crate::native_ui::render::thumbs::ItemFact>, std::collections::HashSet<String>)>> = std::sync::Mutex::new(None);
/// 最近一次请求的快照版本：后台只提交仍是最新的结果，迟到代直接丢弃。
static FACTS_LATEST: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
/// 准备线程只启动一次：拓扑重建复用同一份，不重复开线程。
static FACTS_WORKER: std::sync::OnceLock<()> = std::sync::OnceLock::new();

/// 图标事实后台准备：单线程、单槽队列只保留最新一份快照，泵线程不逐文件判目录也不解码图标。
fn start_facts_worker()
{
    FACTS_WORKER.get_or_init(|| {
        let _ = std::thread::Builder::new().name("desktop-tools-facts".into()).spawn(|| {
            loop
            {
                let job = {
                    let mut queue = FACTS_QUEUE.lock().unwrap_or_else(|error| error.into_inner());
                    while queue.is_none()
                    {
                        queue = FACTS_WAKE.wait(queue).unwrap_or_else(|error| error.into_inner());
                    }
                    queue.take()
                };
                let Some((revision, items)) = job
                else
                {
                    continue;
                };
                // 已被更新的快照取代：不准备过期版本。
                if revision != FACTS_LATEST.load(Ordering::SeqCst)
                {
                    continue;
                }
                let (facts, folders) = crate::native_ui::render::thumbs::prepare_facts(&items);
                if revision == FACTS_LATEST.load(Ordering::SeqCst)
                {
                    *FACTS_READY.lock().unwrap_or_else(|error| error.into_inner()) = Some((revision, facts, folders));
                    request_repaint();
                }
            }
        });
    });
}

/// 把一条输入消息交给常驻循环（菜单弹层窗口过程也走这里，菜单状态机仍只有一份）。
pub(super) fn enqueue_input(hwnd: HWND, message: u32, wparam: usize, client: isize)
{
    QUEUE.with_borrow_mut(|queue| {
        let event = (hwnd, message, wparam, client);
        // 仅折叠同位置、无按键的相邻重复移动；跨边界、拖动及有序控制消息不丢弃。
        if message != WM_MOUSEMOVE || wparam != 0 || queue.back() != Some(&event)
        {
            queue.push_back(event);
        }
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
        // 整块工作区都是我们的客户区：空白由桌面层做框选与背景菜单，窗口级别不做逐点穿透。
        // 格子之间的遮挡由命中图按绘制顺序裁决（见 `tile_target_at` / `control_under`）。
        WM_NCHITTEST => LRESULT(HTCLIENT as isize),
        WM_SETCURSOR =>
        {
            // 命中区已由常驻循环算好（含外侧手柄带与控件优先级），这里只按那份结果换指针。
            if (lp.0 as u32) & 0xFFFF == HTCLIENT as u32
            {
                let id = match desired_cursor(hwnd)
                {
                    DesktopCursor::Arrow => IDC_ARROW,
                    DesktopCursor::SizeAll => IDC_SIZEALL,
                    DesktopCursor::SizeNs => IDC_SIZENS,
                    DesktopCursor::SizeEw => IDC_SIZEWE,
                    DesktopCursor::SizeNwse => IDC_SIZENWSE,
                    DesktopCursor::SizeNesw => IDC_SIZENESW,
                };
                unsafe {
                    let _ = SetCursor(Some(LoadCursorW(None, id).unwrap_or_default()));
                }
                LRESULT(1)
            }
            else
            {
                unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
            }
        }
        // Shift+F10 由系统作为 WM_SYSKEYDOWN 送来；只将该组合规范成普通按键入队，Alt 组合不进入桌面焦点导航。
        WM_SYSKEYDOWN if wp.0 as u16 == 0x79 =>
        {
            if let Some(normalized) = normalized_system_key_message(msg, wp.0 as u16, unsafe { GetKeyState(0x10) } < 0, unsafe { GetKeyState(0x12) } < 0)
            {
                enqueue_input(hwnd, normalized, wp.0, lp.0);
                LRESULT(0)
            }
            else
            {
                unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
            }
        }
        // 系统默认鼠标激活会把顶层宿主直接提到普通窗口上方，整块全屏透明层随后拦截前台窗口与任务栏。
        // 保留鼠标消息，由常驻泵确认桌面内命中需要键盘时再显式交接焦点，并在同一轮恢复普通带位置。
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_SETTINGCHANGE | WM_MOUSEMOVE | WM_MOUSELEAVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONUP | WM_KEYDOWN | WM_KILLFOCUS | WM_CAPTURECHANGED | WM_CANCELMODE | WM_DISPLAYCHANGE | WM_DPICHANGED =>
        {
            if msg == WM_MOUSEMOVE
            {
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
        _ =>
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

/// 验证用自动退出时长；未设置（或非法）表示常驻。
fn resident_limit() -> Option<Duration> { std::env::var("DESKTOP_NATIVE_RESIDENT_MS").ok().and_then(|value| value.trim().parse::<u64>().ok()).filter(|value| *value > 0).map(Duration::from_millis) }

/// 隐藏桌面项目后的接管可见性重建：逐屏隐藏独立应用层、保持一小会儿、再恢复并重新锚定到桌面壳正上方。
///
/// 只在首次接管和 Explorer 重新显示桌面图标的再压一次时使用，**不再用于壁纸内容变化**。
/// 应用层已是独立顶层窗口，不挂进 Shell；系统壁纸、幻灯片与动态壁纸在其下方独立绘制、更新和动画。
/// 隐藏保持沿用真机有效下限并取 150 ms 余量，确保接管提交后画面按隐藏图标后的状态显示。
fn recompose_desktop_layer(screens: &[Screen], shell: ShellDesktopState)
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
        }
        if let Err(error) = anchor_layer_above_shell(screen.hwnd, shell)
        {
            crate::log_warn!("原生常驻：可见性重建后锚定显示器={} 失败：{error}", screen.monitor);
        }
    }
}

/// 拓扑事件后的分派结果：确认同层、原地重新附着、等下一次拓扑事件再试、或整组重建。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TopologyDecision
{
    Confirm(ShellDesktopState),
    Reattach(ShellDesktopState),
    Retry,
    Rebuild,
}

/// 拓扑事件的纯分派（发现函数由调用方注入，便于无 Explorer 真机的定向单测）。
///
/// - 原宿主窗口已失效：立即整组重建，不再向失效句柄或旧 shell 恢复/附着；
/// - 仍有效但暂不可发现（Explorer 重建瞬间）：等待下一次桌面窗口事件的新代际，不无限 sleep/轮询；
/// - 发现完整层级：比较 explorer_host/def_view/list_view；相同仅确认，不同原地重新附着。
fn decide_topology(current: ShellDesktopState, screens_live: bool, discover: impl FnOnce() -> std::result::Result<ShellDesktopState, String>) -> TopologyDecision
{
    if !screens_live
    {
        return TopologyDecision::Rebuild;
    }
    match discover()
    {
        Err(_) => TopologyDecision::Retry,
        Ok(next) if next.explorer_host == current.explorer_host && next.def_view == current.def_view && next.list_view == current.list_view => TopologyDecision::Confirm(next),
        Ok(next) => TopologyDecision::Reattach(next),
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

    /// 拓扑已变且原窗口仍存活：先隐藏新 DefView（可能默认显示），切到新 shell；旧 DefView 若仍存活按用户设置恢复。
    /// 新视图隐藏失败时保留旧 shell 并返回错误，由调用方转整组重建，绝不把旧 shell 的恢复覆盖到新层。
    fn adopt_changed_shell(&mut self, next: ShellDesktopState) -> std::result::Result<(), String>
    {
        if !self.hidden
        {
            self.shell = next;
            return Ok(());
        }
        // Win+D 只把同一个 DefView 在 Progman/WorkerW 之间迁移；列表已处于隐藏目标时只需更新承载宿主。
        // 不再为同视图重复调用带固定稳定等待的跨进程隐藏，避免把自有层的置顶/降层拖后约 240ms。
        if self.shell.def_view == next.def_view && self.shell.list_view == next.list_view && !desktop_items_visible(next.def_view)
        {
            self.shell = next;
            self.note_shell();
            crate::log_info!("原生接管：桌面视图未换且列表保持隐藏，只更新承载宿主={:#x}，视图={:#x}", next.explorer_host, next.def_view);
            return Ok(());
        }
        let previous = self.shell;
        let called = set_desktop_items_visible(next.def_view, false);
        let hidden = called && !desktop_items_visible(next.def_view);
        if !hidden
        {
            return Err("隐藏新的 Explorer 桌面视图失败".to_string());
        }
        self.shell = next;
        self.hidden = true;
        self.note_shell();
        // 旧 DefView 不再由本接管持有：若仍存活，恢复为用户当前期望的图标可见性，避免留下旧隐藏层。
        if previous.def_view != next.def_view && unsafe { IsWindow(Some(HWND(previous.def_view as *mut _))) }.as_bool()
        {
            let target = desktop_items_setting_visible();
            let restored = set_desktop_items_visible(previous.def_view, target);
            let verified = desktop_items_visible(previous.def_view) == target;
            if restored && verified
            {
                crate::log_info!("原生接管：旧 Explorer 桌面视图已按用户设置恢复，可见={}", u8::from(target));
            }
            else
            {
                crate::log_warn!("原生接管：旧 Explorer 桌面视图恢复失败（调用成功={}，复核={}），旧层可能随后销毁", u8::from(restored), u8::from(verified));
            }
        }
        crate::log_info!("原生接管：已接管新的 Explorer 桌面视图，宿主={:#x}，视图={:#x}", next.explorer_host, next.def_view);
        Ok(())
    }

    /// 把重新发现后的 Explorer 句柄写回运行时，避免工作区位置命令继续使用已失效的旧宿主。
    fn note_shell(&self)
    {
        use tauri::Manager;
        if let Some(app) = self.app.as_ref()
            && let Some(runtime) = app.try_state::<std::sync::Arc<crate::backend::app::host::DesktopHostRuntime>>()
        {
            runtime.note_native_shell(self.shell);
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
        // 先按接管时记录的 shell 恢复；若该层已随 Explorer 重建/拓扑变化失效，改按当前可发现的 shell 恢复，
        // 既不留旧隐藏态，也让旧 guardian 正常停止后由后续实例重新接管，绝不把失效句柄交给新层。
        let mut shell = self.shell;
        let mut restored = set_desktop_items_visible(shell.def_view, target);
        let mut verified = restored && desktop_items_visible(shell.def_view) == target;
        if !restored || !verified
        {
            let old_live = unsafe { IsWindow(Some(HWND(shell.def_view as *mut _))) }.as_bool();
            if let Ok(current) = discover_shell_desktop()
                && (current.def_view != shell.def_view || !old_live)
            {
                let current_restored = set_desktop_items_visible(current.def_view, target);
                let current_verified = current_restored && desktop_items_visible(current.def_view) == target;
                shell = current;
                restored = current_restored;
                verified = current_verified;
            }
        }
        redraw_shell_desktop(shell);
        if restored && verified
        {
            self.shell = shell;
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

    /// 同进程重建前的退场：尽力恢复当前仍存在的桌面视图，并正常停止旧 guardian，避免新实例与旧守护并存。
    fn retire_for_rebuild(&mut self)
    {
        if self.hidden
        {
            let target = desktop_items_setting_visible();
            let mut shell = self.shell;
            let mut restored = set_desktop_items_visible(shell.def_view, target);
            let mut verified = restored && desktop_items_visible(shell.def_view) == target;
            if !restored || !verified
            {
                let old_live = unsafe { IsWindow(Some(HWND(shell.def_view as *mut _))) }.as_bool();
                if let Ok(current) = discover_shell_desktop()
                    && (current.def_view != shell.def_view || !old_live)
                {
                    let current_restored = set_desktop_items_visible(current.def_view, target);
                    let current_verified = current_restored && desktop_items_visible(current.def_view) == target;
                    shell = current;
                    restored = current_restored;
                    verified = current_verified;
                }
            }
            redraw_shell_desktop(shell);
            if restored && verified
            {
                self.shell = shell;
                self.hidden = false;
                crate::log_info!("原生常驻：重建前已恢复 Explorer，可见={}", u8::from(target));
            }
            else
            {
                // 旧桌面层已随 Explorer 销毁或暂时不可发现：不把失效句柄交给新层，由重建后的实例重新接管。
                crate::log_warn!("原生常驻：重建前旧 Explorer 桌面视图不可恢复（调用成功={}，复核={}），交由重建后的接管处理", u8::from(restored), u8::from(verified));
            }
        }
        self.hidden = false;
        self.note(false);
        if let Some(mut guardian) = self.guardian.take()
        {
            guardian.shutdown();
        }
    }
}

impl Drop for NativeTakeover
{
    /// 正常退出、失败返回与线程 panic 展开都先恢复 Explorer，再停 guardian。
    fn drop(&mut self) { self.restore(); }
}

/// 建窗到入表之间的守卫：DirectComposition 绑定、显示、锚层或投放注册任一步失败都销毁窗口，入表后 `forget` 交所有权。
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

/// 真实指针下的格子身份：屏幕坐标 → 各宿主窗口客户区 DIP → 命中图；指针不在任何宿主窗口上时返回 `None`。
///
/// 菜单关闭后用它一次性收敛悬停临时展开（不是轮询）：指针仍压在这个格子上就保持/重新展开，指向别处就还原。
fn cursor_target(screens: &[Screen]) -> Option<String>
{
    let mut point = POINT::default();
    if unsafe { GetCursorPos(&mut point) }.is_err()
    {
        return None;
    }
    for screen in screens
    {
        let mut local = point;
        if !unsafe { ScreenToClient(screen.hwnd, &mut local) }.as_bool()
        {
            continue;
        }
        let (x, y) = (screen.dpi.px_to_dip(local.x), screen.dpi.px_to_dip(local.y));
        if !screen.work_dip.contains(x, y)
        {
            continue;
        }
        return screen.hits.hit(x, y).map(|hit| hit.id);
    }
    None
}

/// 右键菜单条目：本轮只开放「打开」；重命名/删除/复制等要接命令层（常驻入口还没有 Tauri 上下文）。
#[cfg(test)]
fn menu_entries() -> Vec<MenuEntry> { vec![MenuEntry::item("open", "打开")] }

/// 只把命中的当前目录子项交给 Shell；标题、面包屑与空白仍用门户菜单。
fn portal_row_menu(portal_id: &str, view: &super::portal_tile::PortalView, hit: super::portal_tile::PortalHit, monitor: &str, point: (f32, f32)) -> Option<(usize, crate::backend::commands::folder_portal::PortalMenuRequest)>
{
    let super::portal_tile::PortalHit::Row(row) = hit
    else
    {
        return None;
    };
    let item = view.items.get(row)?;
    Some((row, crate::backend::commands::folder_portal::PortalMenuRequest { portal_id: portal_id.into(), root_path: view.root.clone(), current_path: view.current.clone(), names: vec![item.name.clone()], monitor_id: monitor.into(), client_x: point.0.into(), client_y: point.1.into() }))
}

/// 指针是否停在某个格子的标题带：音乐/天气/收集箱组件与围栏共用同一条 HeaderCommands 轨道。
/// 固定按钮偏好不建立悬停动效；围栏的悬浮标题（header 为 0）仍按顶部 28 DIP 标题带算。
fn header_hot(s: &WorkspaceSnapshot, scene: &HitScene, id: &str, y: f32) -> bool
{
    let Some(entry) = scene.entries().into_iter().find(|entry| entry.id == id)
    else
    {
        return false;
    };
    match entry.kind
    {
        TargetKind::Fence => y <= entry.rect.y + entry.header.max(FENCE_HEADER_BAND),
        TargetKind::Portal => s.folder_portals.iter().any(|portal| portal.id == id && (entry.header > 0. || portal.appearance.title_mode == crate::contracts::TileTitleMode::Hover) && y <= entry.rect.y + entry.header.max(FENCE_HEADER_BAND)),
        TargetKind::Component => s.components.iter().any(|component| component.instance_id == id && matches!(component.component_id.as_str(), "official.music-control" | "official.weather" | "official.collect-box")) && y <= entry.rect.y + entry.header.max(FENCE_HEADER_BAND) && !s.tile_appearances.get(&format!("component:{id}")).is_some_and(|a| a.button_mode != Default::default() && (a.collapsed || a.title_mode == crate::contracts::TileTitleMode::Fixed)),
        _ => false,
    }
}

/// 围栏标题带高度（与绘制同源）：`titleMode=hover` 的围栏 header 为 0，点击顶部这条带仍算标题。
const FENCE_HEADER_BAND: f32 = 28.;

/// 围栏标题带上的单击：切换折叠/展开。命中给出标题区，或 `hover` 标题围栏的顶部 28 DIP 都算。
#[cfg(test)]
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
            (y <= entry.rect.y + entry.header.max(FENCE_HEADER_BAND)).then_some(hit.id.as_str())
        }
        _ => None,
    }
}

/// 折叠按钮命令的下一状态：按当前状态取反，点一次就在收起与展开之间切一次。
fn next_fold_state(collapsed: bool) -> bool { !collapsed }

/// 格子当前的有效折叠位（绘制与命中读的那份外观；围栏没有外观条目时回落到兼容投影字段）。
fn tile_collapsed(s: &WorkspaceSnapshot, id: &str) -> Option<bool>
{
    if let Some(fence) = s.fences.iter().find(|fence| fence.id == id)
    {
        return Some(s.tile_appearances.get(&format!("fence:{id}")).map_or(fence.collapsed, |appearance| appearance.collapsed));
    }
    if let Some(portal) = s.folder_portals.iter().find(|portal| portal.id == id)
    {
        return Some(portal.appearance.collapsed);
    }
    s.tile_appearances.get(&format!("component:{id}")).map(|appearance| appearance.collapsed)
}

/// 格子外观里是否开了「折叠时自动展开」：围栏读兼容投影字段，门户读实例外观，组件读共享外观表。
fn auto_expand_enabled(s: &WorkspaceSnapshot, id: &str) -> bool
{
    if let Some(fence) = s.fences.iter().find(|fence| fence.id == id)
    {
        return s.tile_appearances.get(&format!("fence:{id}")).map_or(fence.auto_expand, |appearance| appearance.auto_expand);
    }
    if let Some(portal) = s.folder_portals.iter().find(|portal| portal.id == id)
    {
        return portal.appearance.auto_expand;
    }
    s.tile_appearances.get(&format!("component:{id}")).is_some_and(|appearance| appearance.auto_expand)
}

/// 悬停临时展开：把格子的**有效折叠位**改成 `collapsed`，只改内存快照，不写盘、不进布局事务。
///
/// 围栏与组件的绘制/命中读 `tile_appearances`，门户读实例外观；只改 `FenceSnapshot::collapsed`
/// 这类兼容投影字段不会改变呈现（旧实现的悬停展开就是因此「没生效」）。
fn set_tile_collapsed_transient(s: &mut WorkspaceSnapshot, id: &str, collapsed: bool)
{
    if let Some(fence) = s.fences.iter_mut().find(|fence| fence.id == id)
    {
        fence.collapsed = collapsed;
        if let Some(appearance) = s.tile_appearances.get_mut(&format!("fence:{id}"))
        {
            appearance.collapsed = collapsed;
        }
        return;
    }
    if let Some(portal) = s.folder_portals.iter_mut().find(|portal| portal.id == id)
    {
        portal.appearance.collapsed = collapsed;
        return;
    }
    if let Some(appearance) = s.tile_appearances.get_mut(&format!("component:{id}"))
    {
        appearance.collapsed = collapsed;
    }
}

/// 保存的折叠位：悬停临时展开时取进入前记录的值，供菜单文案与开关使用（不读被临时改过的外观）。
fn saved_collapsed(s: &WorkspaceSnapshot, current: &Option<(String, bool)>, id: &str) -> Option<bool>
{
    match current
    {
        Some((expanded, original)) if expanded == id => Some(*original),
        _ => tile_collapsed(s, id),
    }
}

/// 指针下的格子是否应临时展开：已（保存或临时）折叠且开启了自动展开。
///
/// 临时展开中的格子按进入前的折叠位判断，避免每次鼠标移动都「收起—再展开」。
fn hover_expand_allowed(s: &WorkspaceSnapshot, current: &Option<(String, bool)>, id: &str) -> bool
{
    let collapsed = match current
    {
        Some((expanded, original)) if expanded == id => *original,
        _ => tile_collapsed(s, id).unwrap_or(false),
    };
    collapsed && auto_expand_enabled(s, id)
}

/// 同一套展开判定消费普通命中与一条独立的预览所有者事实；消息类型不参与决策。
fn step_hover_expand(s: &mut WorkspaceSnapshot, current: &mut Option<(String, bool)>, suppressed: &mut Option<String>, hovered: Option<&str>, preview_owner: Option<&str>) -> (bool, bool)
{
    if current.as_ref().is_some_and(|(id, _)| Some(id.as_str()) == preview_owner)
    {
        // 只维持原所有者，不让预览触发新展开或解除手动折叠抑制。
        return (false, true);
    }
    (advance_hover_expand(s, current, suppressed, hovered), false)
}

/// 推进悬停临时展开：指针换到别的目标或离开时先还原上一个，再展开新目标；返回命中几何是否变化。
fn advance_hover_expand(s: &mut WorkspaceSnapshot, current: &mut Option<(String, bool)>, suppressed: &mut Option<String>, hovered: Option<&str>) -> bool
{
    // 指针已经离开被抑制的格子：解除抑制，之后可以正常悬停展开。
    if suppressed.as_deref().is_some_and(|id| hovered != Some(id))
    {
        *suppressed = None;
    }
    let want = hovered.filter(|id| Some(*id) != suppressed.as_deref()).filter(|id| hover_expand_allowed(s, current, id)).map(str::to_string);
    if want.as_ref() == current.as_ref().map(|(id, _)| id)
    {
        return false;
    }
    release_hover_expand(s, current);
    if let Some(id) = want
    {
        let original = tile_collapsed(s, &id).unwrap_or(false);
        set_tile_collapsed_transient(s, &id, false);
        *current = Some((id, original));
    }
    true
}

/// 还原悬停临时展开（只写内存快照）；返回是否真的改过。
fn release_hover_expand(s: &mut WorkspaceSnapshot, current: &mut Option<(String, bool)>) -> bool
{
    let Some((id, original)) = current.take()
    else
    {
        return false;
    };
    set_tile_collapsed_transient(s, &id, original);
    true
}

/// 快照被整体替换后把临时展开重新施加到新快照：旧的写入随旧快照丢弃，不能留在界面上「保持展开」，
/// 也不能把临时值当成用户偏好。新快照已不满足条件（格子消失、关闭自动展开、已永久展开）时直接丢弃。
fn reapply_hover_expand(s: &mut WorkspaceSnapshot, current: &mut Option<(String, bool)>, suppressed: Option<&str>)
{
    let Some((id, _)) = current.clone()
    else
    {
        return;
    };
    if Some(id.as_str()) == suppressed || tile_collapsed(s, &id) != Some(true) || !auto_expand_enabled(s, &id)
    {
        *current = None;
        return;
    }
    set_tile_collapsed_transient(s, &id, false);
    *current = Some((id, true));
}

/// 只在内容区两端各 15% 滚动，越靠边越快；每个约 16ms 帧最多移动 12 DIP。
fn edge_scroll_step(top: f32, height: f32, y: f32) -> f32
{
    if height <= 0. || y < top || y >= top + height
    {
        return 0.;
    }
    let d = 2. * (y - top) / height - 1.;
    d.signum() * 12. * ((d.abs() - 0.7) / 0.3).clamp(0., 1.)
}

/// 只有本次拖停打开的围栏才由离开计时收回，原已展开的围栏不入表。
#[derive(Default)]
struct FenceDwell
{
    waiting: Option<(String, Instant)>,
    opened: std::collections::HashMap<String, (u64, Option<Instant>)>,
}
impl FenceDwell
{
    fn step(&mut self, scene: &mut WorkspaceSnapshot, target: Option<&str>, cursor: Option<&str>, now: Instant) -> bool
    {
        let mut changed = false;
        self.opened.retain(|id, (revision, leave)| {
            if *revision != scene.revision
            {
                // 成功投放会采纳新快照；持久折叠位仍为真时延续当前临时展开。
                // 已手动展开或已删除的围栏不再由旧计时器收起。
                if tile_collapsed(scene, id) != Some(true)
                {
                    return false;
                }
                *revision = scene.revision;
                set_tile_collapsed_transient(scene, id, false);
                changed = true;
            }
            if target == Some(id.as_str()) || cursor == Some(id.as_str())
            {
                *leave = None;
                return true;
            }
            if now < *leave.get_or_insert(now + Duration::from_millis(600))
            {
                return true;
            }
            set_tile_collapsed_transient(scene, id, true);
            changed = true;
            false
        });
        let Some(id) = target.filter(|id| tile_collapsed(scene, id) == Some(true))
        else
        {
            self.waiting = None;
            return changed;
        };
        if !self.waiting.as_ref().is_some_and(|(old, _)| old == id)
        {
            self.waiting = Some((id.into(), now + Duration::from_millis(400)));
        }
        if self.waiting.as_ref().is_some_and(|(_, due)| now >= *due)
        {
            self.waiting = None;
            set_tile_collapsed_transient(scene, id, false);
            self.opened.insert(id.into(), (scene.revision, None));
            changed = true;
        }
        changed
    }
    fn deadline(&self) -> Option<Instant> { self.waiting.as_ref().map(|(_, due)| *due).into_iter().chain(self.opened.values().filter_map(|(_, due)| *due)).min() }
}

fn tick_drop_scroll(shared: &mut Shared, screen: &mut Screen, now: Instant)
{
    let (pointer, committed) = match screen.drop_scene.lock()
    {
        Ok(mut g) => (g.fence_pointer.clone(), g.committed_scroll.take()),
        Err(_) => return,
    };
    // 松开后指针仍在本围栏上时继续保持；覆盖它的其它程序不能代替宿主命中。
    let cursor = if pointer.is_none() && !screen.drop_dwell.opened.is_empty()
    {
        let mut p = POINT::default();
        if unsafe { GetCursorPos(&mut p) }.is_ok() && unsafe { WindowFromPoint(p) } == screen.hwnd && unsafe { ScreenToClient(screen.hwnd, &mut p) }.as_bool()
        {
            screen.hits.hit(screen.dpi.px_to_dip(p.x), screen.dpi.px_to_dip(p.y)).map(|hit| hit.id)
        }
        else
        {
            None
        }
    }
    else
    {
        None
    };
    if screen.drop_dwell.step(&mut shared.s, pointer.as_ref().map(|(id, _)| id.as_str()), cursor.as_deref(), now)
    {
        shared.refresh_hits(screen);
        screen.dirty = true;
        if let Some(show) = &screen.drop_feedback
        {
            let frame = pointer.as_ref().and_then(|(id, p)| {
                let g = screen.drop_scene.lock().ok()?;
                if !g.open_fences.contains(id)
                {
                    return None;
                }
                let point = (p.0.into(), p.1.into());
                let hit = crate::backend::platform::windows::native_drop::region_at(&g.regions, point.0, point.1)?;
                g.fence_frame(shared.s.fences.iter().find(|f| &f.id == id)?, hit, point)
            });
            show(frame);
        }
    }
    if screen.drop_scroll_origin.as_ref().is_some_and(|(old, _, revision)| pointer.as_ref().is_none_or(|(id, _)| id != old) || committed.is_some() || *revision != shared.s.revision)
    {
        let (old, original, revision) = screen.drop_scroll_origin.take().unwrap();
        if revision == shared.s.revision
            && let Some(f) = shared.s.fences.iter_mut().find(|f| f.id == old)
        {
            f.scroll_top = committed.filter(|v| v.fence_id == old).map_or(original, |v| v.scroll_top);
            shared.refresh_hits(screen);
            screen.dirty = true;
        }
        if let Ok(mut g) = screen.drop_scene.lock()
        {
            g.fence_scroll = None;
        }
        screen.drop_scroll_due = None;
    }
    let Some((id, point)) = pointer
    else
    {
        screen.drop_scroll_due = None;
        return;
    };
    if screen.drop_scroll_due.is_some_and(|due| due > now)
    {
        return;
    }
    screen.drop_scroll_due = None;
    if !screen.hits.hit(point.0, point.1).is_some_and(|h| h.id == id && fence_wheel_applies(h.kind, &h.region))
    {
        return;
    }
    let Some((bar, current)) = fence_bar(shared, screen, &id)
    else
    {
        return;
    };
    let next = (current + edge_scroll_step(bar.track.y, bar.track.height, point.1)).clamp(0., bar.max);
    if (next - current).abs() < 0.01
    {
        return;
    }
    let Some(f) = shared.s.fences.iter_mut().find(|f| f.id == id)
    else
    {
        return;
    };
    screen.drop_scroll_origin.get_or_insert_with(|| (id.clone(), f.scroll_top, shared.s.revision));
    f.scroll_top = next.into();
    shared.refresh_hits(screen);
    let frame = screen.drop_scene.lock().ok().and_then(|mut g| {
        g.fence_scroll = Some(crate::contracts::WorkspaceFenceScroll { fence_id: id.clone(), scroll_top: next.into() });
        let point = (point.0.into(), point.1.into());
        let hit = crate::backend::platform::windows::native_drop::region_at(&g.regions, point.0, point.1)?;
        let fence = shared.s.fences.iter().find(|f| f.id == id)?;
        g.fence_frame(fence, hit, point)
    });
    if let Some(show) = &screen.drop_feedback
    {
        show(frame);
    }
    screen.dirty = true;
    screen.drop_scroll_due = Some(now + Duration::from_millis(16));
}

/// 围栏滚轮每格的位移：旧页面由 Chromium 的 overflow 滚动，一格 120 单位滚 100 CSS px；
/// 夹具实测 `deltaY 240 → scrollTop 240`（`build/reference/交互.json`）。
fn fence_wheel_step(delta: i16) -> f32 { f32::from(delta) / 120.0 * 100.0 }

/// 围栏滚动位置：向下滚（正 delta）减小，夹在 `[0, max]`，不越过内容两端。
fn fence_scroll_after(current: f32, delta: i16, max: f32) -> f32 { (current - fence_wheel_step(delta)).clamp(0., max.max(0.)) }

/// 围栏滚轮只在内容/成员上生效：标题带用于悬停工具列，不能因为滚轮把围栏内容滚走。
fn fence_wheel_applies(kind: TargetKind, region: &HitRegion) -> bool { kind == TargetKind::Fence && (matches!(region, HitRegion::Content | HitRegion::Member(_)) || matches!(region, HitRegion::Action(key) if key == super::input::FENCE_SCROLLBAR_ACTION)) }

/// 围栏内容区的滚轮目标：命中围栏内容/成员时返回 (围栏标识, 新滚动位置)，标题带与其它目标返回 `None`。
fn fence_wheel_target(shared: &Shared, screen: &Screen, point: (f32, f32), delta: i16) -> Option<(String, f32)>
{
    let hit = screen.hits.hit(point.0, point.1)?;
    if !fence_wheel_applies(hit.kind, &hit.region)
    {
        return None;
    }
    let (bar, current) = fence_bar(shared, screen, &hit.id)?;
    let next = fence_scroll_after(current, delta, bar.max);
    ((next - current).abs() >= 0.01).then_some((hit.id, next))
}

/// 绘制、滚轮和拖动都按当前命中视口计算；已捕获时不要求指针仍在格子内。
fn fence_bar(shared: &Shared, screen: &Screen, id: &str) -> Option<(super::input::VerticalScrollbar, f32)>
{
    let entry = screen.hits.entries().into_iter().find(|entry| entry.id == id)?;
    let fence = shared.s.fences.iter().find(|fence| fence.id == id)?;
    let appearance = shared.s.tile_appearances.get(&format!("fence:{id}"));
    if appearance.map_or(fence.collapsed, |a| a.collapsed)
    {
        return None;
    }
    // 命中图给悬浮标题补了热带；该带不占列表高度。
    let header = if appearance.is_some_and(|a| a.title_mode == crate::contracts::TileTitleMode::Hover)
    {
        0.
    }
    else
    {
        entry.header
    };
    let clip = super::workspace_scene::fence_viewport(entry.rect, header);
    Some((super::workspace_scene::fence_scrollbar(&shared.p, fence, clip)?, fence.scroll_top as f32))
}

fn is_fence_track(hit: &Hit) -> bool { hit.kind == TargetKind::Fence && matches!(&hit.region, HitRegion::Action(key) if key == super::input::FENCE_SCROLLBAR_ACTION) }

fn fence_track_at(shared: &Shared, screen: &Screen, hit: &Hit) -> Option<super::input::VerticalScrollbar> { is_fence_track(hit).then(|| fence_bar(shared, screen, &hit.id).map(|(bar, _)| bar)).flatten() }

/// 围栏标题按钮的执行端：生产实现是 [`Shared`]，单测用 spy 记录分派，既不开窗口也不碰桌面。
/// 排序按钮不在这里执行：它只报告命中索引，由调用方在按钮下方弹出排序菜单。
trait FenceHeaderSink
{
    fn fence_collapse(&mut self, fence_id: &str);
    fn fence_toggle_layout(&mut self, fence_id: &str);
}

impl FenceHeaderSink for Shared
{
    fn fence_collapse(&mut self, fence_id: &str) { self.toggle_fence_collapsed(fence_id) }
    fn fence_toggle_layout(&mut self, fence_id: &str) { self.toggle_fence_layout(fence_id) }
}

/// 围栏标题按钮单击的分派结果；按钮索引与 [`crate::native_ui::render::workspace_scene::fence_header_buttons`] 同源。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FenceHeaderClick
{
    Collapse,
    Sort,
    Layout,
}

/// 围栏标题按钮单击：几何取绘制同一份 [`crate::native_ui::render::workspace_scene::fence_header_button_at`]。
/// 返回 `Some` 表示这次点击已被按钮消费（调用方必须跳过选择、按压与框选准备），
/// `None` 表示点不在按钮上，按原有空白区路径继续。
/// 折叠与平铺直接下命令；排序交由调用方打开下拉菜单（需要屏幕、绘制器与弹层窗口）。
fn dispatch_fence_header_click(sink: &mut impl FenceHeaderSink, fence_id: &str, fence_rect: super::draw::Rect, track: f32, point: (f32, f32)) -> Option<FenceHeaderClick>
{
    match crate::native_ui::render::workspace_scene::fence_header_button_at(fence_rect, track, point)
    {
        Some(0) =>
        {
            sink.fence_collapse(fence_id);
            Some(FenceHeaderClick::Collapse)
        }
        Some(1) => Some(FenceHeaderClick::Sort),
        Some(2) =>
        {
            sink.fence_toggle_layout(fence_id);
            Some(FenceHeaderClick::Layout)
        }
        _ => None,
    }
}

/// 排序下拉菜单的锚点：排序按钮左下角（旧界面从按钮下沿展开），菜单因此不遮住按钮本身。
fn fence_sort_menu_anchor(fence_rect: super::draw::Rect, track: f32) -> (f32, f32)
{
    let button = crate::native_ui::render::workspace_scene::fence_header_buttons(fence_rect, track)[1];
    (button.x, button.y + button.height)
}

/// 排序下拉菜单的三项：名称升序、名称降序、手动；当前状态用勾选列表示。
fn fence_sort_menu_entries(mode: crate::contracts::FenceSortMode) -> Vec<MenuEntry>
{
    use crate::contracts::FenceSortMode;
    vec![MenuEntry::checked("sort-name-ascending", "名称升序", mode == FenceSortMode::NameAscending), MenuEntry::checked("sort-name-descending", "名称降序", mode == FenceSortMode::NameDescending), MenuEntry::checked("sort-none", "手动", mode == FenceSortMode::None)]
}

/// 排序菜单项编号 → 排序状态；非排序编号返回 `None`，不当作命令。
fn fence_sort_choice(choice: &str) -> Option<crate::contracts::FenceSortMode>
{
    use crate::contracts::FenceSortMode;
    match choice
    {
        "sort-name-ascending" => Some(FenceSortMode::NameAscending),
        "sort-name-descending" => Some(FenceSortMode::NameDescending),
        "sort-none" => Some(FenceSortMode::None),
        _ => None,
    }
}

/// 领域计划 → 自绘菜单条目：分组线与勾选状态都来自计划，跳过首项与连续重复的分隔线。
fn plan_menu_entries(commands: &[crate::backend::platform::windows::NativeMenuCommand]) -> Vec<MenuEntry> { plan_menu_entries_with(commands, |_| None) }

/// 同上，并允许给指定命令挂二级菜单（围栏的三组选择入口）；分隔线规则与普通计划完全一致。
fn plan_menu_entries_with(commands: &[crate::backend::platform::windows::NativeMenuCommand], children: impl Fn(u32) -> Option<Vec<MenuEntry>>) -> Vec<MenuEntry>
{
    let mut entries: Vec<MenuEntry> = Vec::new();
    for command in commands
    {
        if command.separator_before && !entries.is_empty() && !matches!(entries.last(), Some(MenuEntry::Separator))
        {
            entries.push(MenuEntry::Separator);
        }
        match children(command.id)
        {
            Some(children) => entries.push(MenuEntry::submenu(&command.id.to_string(), &command.label, children)),
            None => entries.push(MenuEntry::Item { id: command.id.to_string(), label: command.label.clone(), enabled: command.enabled, danger: command.danger, checked: command.checked, radio: false, children: None }),
        }
    }
    entries
}

/// 围栏右键菜单：三个「打开下一级」入口改成带二级菜单的父项（悬停 200ms / 点击 / 右方向键展开），
/// 其余命令与分隔线沿用同一份计划；子项编号仍走既有 `fence_title_mode_choice` 等解释入口。
fn fence_menu_entries(plan: &crate::backend::commands::workspace_menu::MenuPlan, s: &crate::contracts::WorkspaceSnapshot) -> Vec<MenuEntry>
{
    use crate::backend::commands::workspace_menu::FenceMenuOpener;
    let fence_id = plan.fence_id.clone();
    plan_menu_entries_with(&plan.commands, |id| {
        let fence_id = fence_id.as_deref()?;
        match crate::backend::commands::workspace_menu::fence_menu_opener(id)?
        {
            FenceMenuOpener::TitleMode => Some(fence_title_mode_menu_entries(fence_title_mode(s, fence_id))),
            FenceMenuOpener::ButtonMode => Some(fence_button_mode_menu_entries(fence_button_mode(s, fence_id))),
            FenceMenuOpener::Sort => Some(fence_sort_menu_entries(s.fences.iter().find(|fence| fence.id == fence_id).map_or(crate::contracts::FenceSortMode::None, |fence| fence.sort_mode))),
        }
    })
}

/// 收集箱排序/筛选菜单：旧界面同一份菜单（排序单选、显示类型复选、重置筛选）。
/// `Heading` 只作说明不可点；排序用单选标记 ●，筛选用复选 ✓。
fn collect_sort_menu_entries(view: CollectView) -> Vec<MenuEntry> { vec![MenuEntry::radio("collect-sort-name", "按名称排序", view.sort == CollectSort::Name), MenuEntry::radio("collect-sort-time", "按时间排序", view.sort == CollectSort::Time), MenuEntry::Separator, MenuEntry::heading("显示类型"), MenuEntry::checked("collect-filter-text", "文本", view.filters[0]), MenuEntry::checked("collect-filter-image", "图片", view.filters[1]), MenuEntry::checked("collect-filter-media", "媒体", view.filters[2]), MenuEntry::checked("collect-filter-file", "文件", view.filters[3]), MenuEntry::Separator, MenuEntry::item("collect-filter-reset", "重置筛选")] }

/// 收集箱菜单选择：排序（会话内）、单个类型筛选、重置筛选。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CollectMenuChoice
{
    Sort(CollectSort),
    Filter(usize),
    Reset,
}

/// 菜单项编号 → 收集箱选择；非收集箱编号返回 `None`，不当作命令。
fn collect_menu_choice(choice: &str) -> Option<CollectMenuChoice>
{
    match choice
    {
        "collect-sort-name" => Some(CollectMenuChoice::Sort(CollectSort::Name)),
        "collect-sort-time" => Some(CollectMenuChoice::Sort(CollectSort::Time)),
        "collect-filter-text" => Some(CollectMenuChoice::Filter(0)),
        "collect-filter-image" => Some(CollectMenuChoice::Filter(1)),
        "collect-filter-media" => Some(CollectMenuChoice::Filter(2)),
        "collect-filter-file" => Some(CollectMenuChoice::Filter(3)),
        "collect-filter-reset" => Some(CollectMenuChoice::Reset),
        _ => None,
    }
}

/// 选择 → 新视图 + 是否需要写回组件 state：排序只在会话内，筛选/重置写回（旧界面 closeOnSelect:false）。
fn next_collect_view(view: CollectView, choice: CollectMenuChoice) -> (CollectView, bool)
{
    match choice
    {
        CollectMenuChoice::Sort(sort) => (CollectView { sort, ..view }, false),
        CollectMenuChoice::Filter(index) =>
        {
            let mut filters = view.filters;
            filters[index] = !filters[index];
            (CollectView { filters, ..view }, true)
        }
        CollectMenuChoice::Reset => (CollectView { filters: [true; 4], ..view }, true),
    }
}

/// 组件/门户的右键菜单：先公共外观与折叠组（旧 `DesktopTileBase` 的 commonItems），
/// 再按格子类型追加业务项。二级菜单只在这里声明，选择由 `activate_menu_entry` 解释。
/// 纯函数，便于单测逐类核对菜单项而不用起窗口。
fn tile_menu_entries(s: &WorkspaceSnapshot, content: Option<&crate::native_ui::render::content::Content>, hover_expand: &Option<(String, bool)>, instance: &str, removable: bool, weather: Option<&WeatherMenu>) -> Vec<MenuEntry>
{
    use crate::contracts::{TileButtonMode, TileTitleMode};
    let portal = s.folder_portals.iter().find(|portal| portal.id == instance);
    let appearance = s.tile_appearances.get(&format!("component:{instance}"));
    let title_mode = portal.map_or_else(|| appearance.map_or(TileTitleMode::Fixed, |appearance| appearance.title_mode), |portal| portal.appearance.title_mode);
    let button_mode = portal.map_or_else(|| appearance.map_or(TileButtonMode::default(), |appearance| appearance.button_mode), |portal| portal.appearance.button_mode);
    // 折叠显示值读保存的偏好：悬停临时展开只影响呈现，不能把「展开」写成菜单项。
    let collapsed = saved_collapsed(s, hover_expand, instance).unwrap_or(false);
    let item = |id: &str, label: &str, enabled: bool| MenuEntry::Item { id: id.to_string(), label: label.to_string(), enabled, danger: false, checked: None, radio: false, children: None };
    let mut entries = vec![
        MenuEntry::submenu("tile-title-mode", "标题显示方式", vec![MenuEntry::radio("title-mode-fixed", "固定显示", title_mode == TileTitleMode::Fixed), MenuEntry::radio("title-mode-hover", "悬浮隐藏", title_mode == TileTitleMode::Hover)]),
        // 旧基线：悬浮标题下不能改功能选项显示（领域层同样拒绝），置灰并保留该项。
        MenuEntry::Item { id: "tile-button-mode".into(), label: "功能选项显示".into(), enabled: title_mode != TileTitleMode::Hover, danger: false, checked: None, radio: false, children: Some(vec![MenuEntry::radio("button-mode-fixed", "固定显示", button_mode == TileButtonMode::Fixed), MenuEntry::radio("button-mode-hover", "悬停显示", button_mode == TileButtonMode::Hover)]) },
        MenuEntry::checked("tile-auto-expand", "折叠时自动展开", auto_expand_enabled(s, instance)),
        MenuEntry::item("tile-toggle", if collapsed { "展开" } else { "折叠" }),
    ];
    let component = s.components.iter().find(|component| component.instance_id == instance).map(|component| component.component_id.as_str());
    match component
    {
        Some("official.weather") =>
        {
            let (fixed, mode) = content.and_then(|content| content.weather_display_mode(instance)).unwrap_or((false, "summary"));
            let detail = content.and_then(|content| content.weather_detail_url(instance)).is_some();
            entries.push(MenuEntry::Separator);
            entries.push(item("tile-detail", "查看详情", detail));
            if let Some(menu) = weather
            {
                let sources = if menu.sources.is_empty()
                {
                    vec![MenuEntry::heading("列表为空")]
                }
                else
                {
                    menu.sources.iter().map(|(key, name)| MenuEntry::radio(&format!("weather-source-{key}"), name, menu.source.as_deref() == Some(key.as_str()))).collect()
                };
                entries.push(MenuEntry::submenu("tile-weather-source", "切换 API", sources));
                let cities = match menu.source
                {
                    None => vec![MenuEntry::heading("未选择 API")],
                    Some(_) =>
                    {
                        // 旧页面把“添加新城市或地区”放在城市列表第一项，选中后走同一个城市弹层。
                        let mut children = vec![MenuEntry::item("tile-weather-add-city", "添加新城市或地区")];
                        if menu.cities.is_empty()
                        {
                            children.push(MenuEntry::heading("该来源还没有城市"));
                        }
                        else
                        {
                            children.extend(menu.cities.iter().map(|(id, name)| MenuEntry::radio(&format!("weather-city-{id}"), name, menu.city.as_deref() == Some(id.as_str()))));
                        }
                        children
                    }
                };
                entries.push(MenuEntry::submenu("tile-weather-city", "选择城市", cities));
            }
            entries.push(MenuEntry::Item { id: "tile-weather-fixed".into(), label: "固定显示模式".into(), enabled: true, danger: false, checked: Some(fixed), radio: false, children: None });
            entries.push(MenuEntry::submenu("tile-weather-mode", "切换显示模式", [("summary", "摘要"), ("hourly", "小时预报"), ("daily", "7 天预报"), ("full", "完整预报")].into_iter().map(|(id, label)| MenuEntry::radio(&format!("weather-mode-{id}"), label, mode == id)).collect()));
            entries.push(MenuEntry::Separator);
            entries.push(MenuEntry::danger("tile-remove", "移除"));
        }
        Some("official.collect-box") =>
        {
            let view = content.map_or(CollectView::default(), |content| content.collect_view(instance));
            let ready = content.is_some_and(|content| content.collect_ready());
            entries.push(MenuEntry::Separator);
            entries.push(MenuEntry::submenu("tile-collect-layout", "排列", vec![MenuEntry::radio("collect-layout-mixed", "混排", !view.separated), MenuEntry::radio("collect-layout-separated", "分离", view.separated)]));
            entries.push(item("tile-collect-clean", "清理不可用的文件映射", ready));
            entries.push(item("tile-collect-restore", "恢复最近删除", ready));
            entries.push(item("tile-collect-create", "新建收集项", ready));
            entries.push(MenuEntry::Separator);
            entries.push(MenuEntry::danger("tile-remove", "移除格子"));
        }
        Some(_) =>
        {
            // 普通功能格与插件格的移除由清单能力决定；旧页面同一条 `tileRemoveMenuItem`。
            if removable
            {
                entries.push(MenuEntry::Separator);
                entries.push(MenuEntry::danger("tile-remove", "移除"));
            }
        }
        None if portal.is_some() =>
        {
            let selected = content.and_then(|content| content.portal_view(instance)).and_then(|view| view.selected).is_some();
            entries.push(MenuEntry::Separator);
            entries.push(MenuEntry::item("portal-refresh", "刷新目录"));
            entries.push(MenuEntry::item("portal-root", "返回根目录"));
            entries.push(MenuEntry::item("portal-layout", "切换列表/平铺"));
            entries.push(MenuEntry::Separator);
            entries.push(item("portal-copy", "复制选择", selected));
            entries.push(item("portal-cut", "剪切选择", selected));
            entries.push(item("portal-paste", "粘贴到当前目录", true));
            entries.push(MenuEntry::Separator);
            entries.push(MenuEntry::danger("tile-remove", "移除门户"));
        }
        None =>
        {}
    }
    entries
}

/// 围栏「标题显示方式」选择菜单：固定显示 / 悬浮隐藏，当前项打勾（旧基线同一组两项）。
fn fence_title_mode_menu_entries(mode: crate::contracts::TileTitleMode) -> Vec<MenuEntry>
{
    use crate::contracts::TileTitleMode;
    vec![MenuEntry::checked("title-mode-fixed", "固定显示", mode == TileTitleMode::Fixed), MenuEntry::checked("title-mode-hover", "悬浮隐藏", mode == TileTitleMode::Hover)]
}

/// 围栏「功能选项显示」选择菜单：固定显示 / 悬停显示，当前项打勾（旧基线同一组两项）。
fn fence_button_mode_menu_entries(mode: crate::contracts::TileButtonMode) -> Vec<MenuEntry>
{
    use crate::contracts::TileButtonMode;
    vec![MenuEntry::checked("button-mode-fixed", "固定显示", mode == TileButtonMode::Fixed), MenuEntry::checked("button-mode-hover", "悬停显示", mode == TileButtonMode::Hover)]
}

/// 系统拖动阈值：与旧基线一致取 `SM_CXDRAG`/`SM_CYDRAG`（物理像素换算成本屏 DIP）。
/// 桌面项目拖动与格子移动/缩放共用这一条阈值：越过它才升级，单击不会因为抖动写回布局。
fn system_drag_threshold(dpi: DpiScale) -> (f32, f32)
{
    use windows::Win32::UI::HiDpi::GetSystemMetricsForDpi;
    let width = unsafe { GetSystemMetricsForDpi(SM_CXDRAG, dpi.dpi) }.max(1);
    let height = unsafe { GetSystemMetricsForDpi(SM_CYDRAG, dpi.dpi) }.max(1);
    (dpi.px_to_dip(width), dpi.px_to_dip(height))
}

/// 单轴位移是否越过拖动阈值（任一轴过线即升级，与系统拖动判定一致）。
fn pointer_exceeds(start: (f32, f32), point: (f32, f32), threshold: (f32, f32)) -> bool { (point.0 - start.0).abs() >= threshold.0 || (point.1 - start.1).abs() >= threshold.1 }

/// 点击时冻结实例、抓取行和按画面顺序排列的多选集合。
#[derive(Debug, PartialEq)]
struct CollectPress
{
    instance: String,
    name: String,
    names: Vec<String>,
    origin: (f32, f32),
    collapse_on_release: bool,
}

/// 收集行松键就取消，越过 4 DIP 后只交出一次按下时的身份。
fn take_collect_drag(press: &mut Option<CollectPress>, held: bool, point: (f32, f32)) -> Option<CollectPress>
{
    if !held
    {
        *press = None;
        return None;
    }
    if pointer_exceeds(press.as_ref()?.origin, point, (4., 4.)) { press.take() } else { None }
}

/// 拖动中的冻结内容：抓取瞬间复制的那一份绘制列表 + 抓取时的起点边界。
///
/// 放在共享位置而不是手势里：跨屏时目标屏没有 `tile_drag`，却必须画**同一份**内容，
/// 只有起点边界与位移换算不同（同一份 DIP 内容在目标屏按目标 DPI 光栅化）。
struct FrozenDrag
{
    /// 抓取瞬间的格子块（已发布指令的副本）。
    block: super::draw::DrawList,
    /// 抓取时的格子边界（DIP，源屏坐标）：位移换算的基准。
    start: crate::contracts::WorkspaceRect,
}

/// 这块屏上预览（冻结内容 + 落点框）该落在哪个边界。
///
/// 源屏用手势当前边界；跨屏期源屏**不画**（内容已经在目标屏了），目标屏用跨屏落点。
/// 这条是「两屏同时出现同一预览」的唯一判据，桌面和浮岛共用。
fn frozen_bounds(gesture: Option<&TileGesture>, cross: Option<&crate::contracts::WorkspaceRect>) -> Option<crate::contracts::WorkspaceRect>
{
    if let Some(gesture) = gesture
    {
        // 缩放不画冻结内容：内容已经按临时边界实时重排，再叠一份就是双份。
        if matches!(gesture.kind, TileGestureKind::Resize { .. })
        {
            return None;
        }
        return gesture.target_monitor.is_none().then_some(gesture.current);
    }
    cross.copied()
}

/// 手势期源块的去留：移动由冻结帧（跨屏时由目标屏）接手，源块摘掉；
/// 缩放保留源块——内容已按临时边界实时重排，摘掉会让拖边过程只剩空框。
fn hide_source_for_frozen(list: &mut super::draw::DrawList, gesture: Option<&TileGesture>) -> bool
{
    match gesture.filter(|gesture| matches!(gesture.kind, TileGestureKind::Move))
    {
        Some(gesture) => list.without_block(&gesture.id),
        None => false,
    }
}

/// 一批后台重读返回后，要不要把「快保存」的正文贴回去。
///
/// 只贴**快保存发生时正在途的那一批**：更晚的批次代表更新的磁盘事实（可能是外部编辑器改的），
/// 不能被旧正文永久覆盖。`applied` 是这批结果的代号。
fn replay_after_reload<T>(stale: Option<(u64, T)>, applied: Option<u64>) -> Option<T>
{
    let (generation, bodies) = stale?;
    (Some(generation) == applied).then_some(bodies)
}

/// 把一批已采纳的天气事件记进"在途重读期间的最新事件"槽位。
///
/// 按 `(source, city.id)` 合并、按批次代号成组：同批内先采纳的不会被后采纳的覆盖，
/// 批次代号变了就整组作废（更新的重读代表更新的磁盘事实）。
fn remember_weather_batch(slot: &mut Option<(u64, std::collections::HashMap<String, std::sync::Arc<serde_json::Value>>)>, generation: u64, forecasts: &[std::sync::Arc<serde_json::Value>])
{
    let entry = slot.get_or_insert_with(|| (generation, std::collections::HashMap::new()));
    if entry.0 != generation
    {
        *entry = (generation, std::collections::HashMap::new());
    }
    for forecast in forecasts
    {
        entry.1.insert(forecast_binding_key(forecast), std::sync::Arc::clone(forecast));
    }
}

/// 一次进行中的格子手势：起点边界与指针起点决定当前预览边界。
#[derive(Clone, Debug)]
struct TileGesture
{
    id: String,
    kind: TileGestureKind,
    /// 手势起点的**可见**边界：折叠格子是折叠尺寸，拖动数学与预览框都用它。
    start: crate::contracts::WorkspaceRect,
    /// 提交时要写入的宽高：折叠格子保持持久展开尺寸，拖动只平移原点（折叠尺寸不写回展开边界）。
    persist: (f64, f64),
    /// 本次手势的最小外框（围栏与组件各按自己的来源取，互不参与对方的 max）。
    minimum: (f64, f64),
    origin: (f32, f32),
    current: crate::contracts::WorkspaceRect,
    /// 按下时抓取点相对左上角的偏移（DIP）：跨屏时保持这个握持点。
    grab: (f32, f32),
    /// 按下时缓存的显示器事实：跨屏只按这份几何判断，拖动过程不反复枚举。
    monitors: Vec<crate::contracts::DesktopHostMonitor>,
    /// 当前预览所在的显示器；`None` 表示还在源屏。
    target_monitor: Option<String>,
}

/// 按标识在快照里找格子边界（围栏 / 组件 / 门户）。
fn tile_bounds_of(s: &WorkspaceSnapshot, id: &str) -> Option<crate::contracts::WorkspaceRect> { s.fences.iter().find(|fence| fence.id == id).map(|fence| fence.bounds).or_else(|| s.components.iter().find(|component| component.instance_id == id).map(|component| component.bounds)).or_else(|| s.folder_portals.iter().find(|portal| portal.id == id).map(|portal| portal.bounds)) }

/// 指针（屏幕物理像素）所在的显示器工作区；落在所有显示器之外时给 `None`（保守取消）。
fn monitor_at_point(monitors: &[crate::contracts::DesktopHostMonitor], physical: (f64, f64)) -> Option<&crate::contracts::DesktopHostMonitor> { monitors.iter().find(|monitor| physical.0 >= f64::from(monitor.work_x) && physical.0 < f64::from(monitor.work_x) + f64::from(monitor.work_width) && physical.1 >= f64::from(monitor.work_y) && physical.1 < f64::from(monitor.work_y) + f64::from(monitor.work_height)) }

/// 跨屏移动的预览边界：目标屏本地 DIP，保持原逻辑尺寸与握持点，按目标屏工作区钳制并吸附。
/// 复用移动的吸附/钳制算法：把“新位置”当成起点、零位移走一遍即可。
fn cross_monitor_bounds(start: crate::contracts::WorkspaceRect, grab: (f32, f32), pointer: (f32, f32), targets: &[crate::contracts::WorkspaceRect], work: (f32, f32), snap: bool, minimum: (f64, f64)) -> crate::contracts::WorkspaceRect
{
    let rect = crate::contracts::WorkspaceRect { left: f64::from(pointer.0) - f64::from(grab.0), top: f64::from(pointer.1) - f64::from(grab.1), ..start };
    tile_gesture_bounds(rect, (rect.left as f32, rect.top as f32), (rect.left as f32, rect.top as f32), TileGestureKind::Move, targets, work, snap, minimum)
}

/// 释放时真正提交的边界：**缩放**提交手势结果（否则宽高会被持久值盖掉、缩放假装生效）；
/// **移动**只平移原点，宽高回到按下时的持久值（折叠尺寸不写回展开边界）。
fn committed_bounds(kind: TileGestureKind, current: crate::contracts::WorkspaceRect, persist: (f64, f64)) -> crate::contracts::WorkspaceRect
{
    match kind
    {
        TileGestureKind::Resize { .. } => current,
        TileGestureKind::Move => crate::contracts::WorkspaceRect { left: current.left, top: current.top, width: persist.0, height: persist.1 },
    }
}

/// 是否提交：真的离开起点，或已经跨到别的显示器。纯点击不写盘，Esc 取消根本不走这里。
fn gesture_commits(current: crate::contracts::WorkspaceRect, start: crate::contracts::WorkspaceRect, target_monitor: Option<&str>) -> bool { current != start || target_monitor.is_some() }

/// 手势几何使用的单屏事实：工作区物理原点、工作区 DIP 尺寸与 DIP→物理缩放。
/// 原点可为负（左/上方的次屏），边界始终是该屏工作区局部 DIP。
#[derive(Clone, Debug, PartialEq)]
struct GestureScreen
{
    id: String,
    origin: (f64, f64),
    work: (f64, f64),
    scale: f64,
}

impl GestureScreen
{
    /// 从枚举事实构造目标屏（跨屏移动按目标屏 DPI/工作区钳制）。
    fn from_monitor(monitor: &crate::contracts::DesktopHostMonitor) -> Self
    {
        let scale = if monitor.scale_factor.is_finite() && monitor.scale_factor > 0.0
        {
            monitor.scale_factor
        }
        else
        {
            1.0
        };
        Self { id: monitor.id.clone(), origin: (f64::from(monitor.work_x), f64::from(monitor.work_y)), work: (f64::from(monitor.work_width) / scale, f64::from(monitor.work_height) / scale), scale }
    }

    /// 从源屏宿主状态构造（按下时缓存枚举失败也仍能钳制在源屏工作区）。
    fn from_screen(screen: &Screen) -> Self
    {
        let scale = f64::from(screen.dpi.scale()).max(1e-6);
        Self { id: screen.monitor.clone(), origin: (f64::from(screen.work_offset.0), f64::from(screen.work_offset.1)), work: (f64::from(screen.work_dip.width), f64::from(screen.work_dip.height)), scale }
    }
}

/// 一次指针更新后的手势预览：所在屏、是否跨屏移动、该屏局部 DIP 下的合法边界。
#[derive(Clone, Debug, PartialEq)]
struct GestureStep
{
    screen: GestureScreen,
    crossing: bool,
    bounds: crate::contracts::WorkspaceRect,
}

/// 手势指针的纯几何决策（不读窗口/快照，便于单测）：
/// - 缩放永远留在源屏；指针在任务栏、屏缝或所有屏外时不取消，仍按源屏工作区与最小尺寸钳制；
/// - 移动优先取指针所在显示器工作区；无工作区时退回最后有效目标屏（未跨屏则源屏）继续钳位；
/// - 跨屏移动把源屏 DIP 的握持偏移换算成目标屏 DIP（物理偏移不变），避免异 DPI 时抓取点漂移。
fn gesture_pointer_step(gesture: &TileGesture, source: &GestureScreen, physical: (f64, f64), targets: impl Fn(&str) -> Vec<crate::contracts::WorkspaceRect>, snap: bool) -> GestureStep
{
    let hovering = monitor_at_point(&gesture.monitors, physical).map(GestureScreen::from_monitor);
    let screen = match gesture.kind
    {
        TileGestureKind::Resize { .. } => source.clone(),
        TileGestureKind::Move => hovering.or_else(|| gesture.target_monitor.as_deref().and_then(|id| gesture.monitors.iter().find(|monitor| monitor.id == id)).map(GestureScreen::from_monitor)).unwrap_or_else(|| source.clone()),
    };
    let crossing = matches!(gesture.kind, TileGestureKind::Move) && screen.id != source.id;
    let pointer = ((physical.0 - screen.origin.0) / screen.scale, (physical.1 - screen.origin.1) / screen.scale);
    let target_bounds = targets(&screen.id);
    let work = (screen.work.0 as f32, screen.work.1 as f32);
    let bounds = if crossing
    {
        // 握持偏移按下时以源屏 DIP 记录；换算成目标屏 DIP 后，同一物理抓取点才不随 DPI 漂移。
        let ratio = (source.scale / screen.scale) as f32;
        let grab = (gesture.grab.0 * ratio, gesture.grab.1 * ratio);
        cross_monitor_bounds(gesture.start, grab, (pointer.0 as f32, pointer.1 as f32), &target_bounds, work, snap, gesture.minimum)
    }
    else
    {
        tile_gesture_bounds(gesture.start, gesture.origin, (pointer.0 as f32, pointer.1 as f32), gesture.kind, &target_bounds, work, snap, gesture.minimum)
    };
    GestureStep { screen, crossing, bounds }
}

/// 松手提交决定（纯函数）：`None` 表示纯点击/回到起点不提交；`Some((显示器, 边界))` 的显示器总是显式屏——
/// 同屏与缩放用源屏，跨屏移动用最后有效目标屏，不再把 `None` 交给领域层回退成主屏。
fn gesture_release_plan(gesture: &TileGesture, source: &GestureScreen, physical: (f64, f64), targets: impl Fn(&str) -> Vec<crate::contracts::WorkspaceRect>, snap: bool) -> Option<(String, crate::contracts::WorkspaceRect)>
{
    let step = gesture_pointer_step(gesture, source, physical, targets, snap);
    let target = step.crossing.then(|| step.screen.id.clone());
    if !gesture_commits(step.bounds, gesture.start, target.as_deref())
    {
        return None;
    }
    let bounds = committed_bounds(gesture.kind, step.bounds, gesture.persist);
    Some((if step.crossing { step.screen.id } else { source.id.clone() }, bounds))
}

/// Esc 取消进行中的格子手势：按下/拖动状态都清掉且不产生提交；返回是否确有手势被取消。
fn cancel_tile_gesture(press: &mut Option<TileGesture>, drag: &mut Option<TileGesture>) -> bool
{
    let pressed = press.take().is_some();
    let dragging = drag.take().is_some();
    pressed || dragging
}

/// 指针下最终归属的格子手势目标。
struct TileTarget
{
    id: String,
    target: TargetKind,
    kind: TileGestureKind,
    /// 可见矩形：手势数学与预览都用它（折叠格子是折叠尺寸）。
    rect: super::draw::Rect,
    /// 持久边界：提交时的宽高来源。
    bounds: crate::contracts::WorkspaceRect,
}

/// 指针下的最终格子手势目标，按下、hover 与窗口光标共用这一个判定。
///
/// 优先级与旧页面对齐：**控件优先**（标题按钮、收集行、滚动条压过手柄带）；
/// 其次按绘制顺序从高到低，取**没有被更高层显示区盖住**的格子，再看八块手柄或标题带。
/// 手柄带向矩形外探出（所以不要求点在矩形内），但被展开格子/门户/预览覆盖时一律让位。
fn tile_target_at(shared: &Shared, screen: &Screen, point: (f32, f32), control: Option<&(String, String)>) -> Option<TileTarget>
{
    // 门户有自己的按钮/导航/行命中，不在组件 hovered_control 里；必须先于标题与手柄。
    if control.is_some() || screen.hits.hit(point.0, point.1).as_ref().is_some_and(is_fence_track) || shared.portal_header_command(screen, point).is_some() || shared.portal_under(screen, point).is_some()
    {
        return None;
    }
    // 悬停预览是独立输入穿透浮层：显示期间其覆盖区域由预览接管，下层不登记标题拖拽/缩放。
    if preview_covers(shared, screen, point)
    {
        return None;
    }
    let entries = screen.hits.entries();
    let (index, kind) = gesture_at(&entries, point, |id| tile_collapsed(&shared.s, id))?;
    let entry = entries[index];
    Some(TileTarget { id: entry.id.clone(), target: entry.kind, kind, rect: entry.visible()?, bounds: tile_bounds_of(&shared.s, &entry.id)? })
}

/// 指针是否落在悬停预览浮层的显示区域内。
/// 预览窗是 `WS_EX_TRANSPARENT`，系统命中会落到下层；宿主按预览的实际窗口矩形把这块区域接管。
fn preview_covers(shared: &Shared, screen: &Screen, point: (f32, f32)) -> bool
{
    let (x, y) = screen.dpi.dip_point_to_px(point.0, point.1);
    shared.preview.as_ref().is_some_and(|preview| preview.contains_physical(screen.work_offset.0 + x, screen.work_offset.1 + y))
}

thread_local! {
    /// 每个宿主窗口下一次 `WM_SETCURSOR` 用哪支指针：窗口过程只读这一份，不逐消息重算命中。
    static DESIRED_CURSORS: std::cell::RefCell<std::collections::HashMap<isize, DesktopCursor>> = std::cell::RefCell::new(std::collections::HashMap::new());
}

/// 记录窗口的目标指针；窗口过程在 `WM_SETCURSOR` 时取用。
fn set_desired_cursor(hwnd: HWND, cursor: DesktopCursor)
{
    DESIRED_CURSORS.with_borrow_mut(|map| {
        if map.get(&(hwnd.0 as isize)) != Some(&cursor)
        {
            map.insert(hwnd.0 as isize, cursor);
        }
    });
}

/// 窗口过程读的目标指针；没有记录时按普通箭头。
fn desired_cursor(hwnd: HWND) -> DesktopCursor { DESIRED_CURSORS.with_borrow(|map| map.get(&(hwnd.0 as isize)).copied()).unwrap_or(DesktopCursor::Arrow) }

/// 吸附候选：本屏其他格子的当前边界（不含自己）。
fn tile_snap_targets(s: &WorkspaceSnapshot, monitor: &str, id: &str) -> Vec<crate::contracts::WorkspaceRect> { s.fences.iter().filter(|fence| fence.id != id && fence.projection_monitor_id.as_deref().unwrap_or(&fence.monitor_id) == monitor).map(|fence| fence.bounds).chain(s.components.iter().filter(|component| component.instance_id != id && component.projection_monitor_id.as_deref().unwrap_or(&component.monitor_id) == monitor).map(|component| component.bounds)).chain(s.folder_portals.iter().filter(|portal| portal.id != id && portal.monitor_id == monitor).map(|portal| portal.bounds)).collect() }

/// 手势期的最小外框：围栏按内容视口下限（含标题策略），组件取「公共底线 / 清单类型级 / 呈现级」三者最大，
/// 门户没有内容下限，沿用公共底线。围栏下限不参与组件的 `max`，两条路径互不借用。
fn gesture_minimum(shared: &Shared, params: &crate::native_ui::render::ui_params::UiParams, id: &str, kind: TargetKind) -> (f64, f64)
{
    let global = (crate::contracts::TILE_MIN_WIDTH, crate::contracts::TILE_MIN_HEIGHT);
    let appearance = |key: String| shared.s.tile_appearances.get(&key).cloned();
    match kind
    {
        TargetKind::Fence => super::workspace_scene::fence_minimum(appearance(format!("fence:{id}")).as_ref(), &shared.p, params),
        TargetKind::Component =>
        {
            let Some(component) = shared.s.components.iter().find(|component| component.instance_id == id)
            else
            {
                return global;
            };
            let (width, height) = super::workspace_scene::component_minimum(component, appearance(format!("component:{id}")).as_ref(), &shared.p);
            let mut minimum = (global.0.max(width), global.1.max(height));
            // 清单按格子类型声明的最小尺寸：创建校验与这里同一条解释，只在手势开始时查一次。
            if let Some(app) = shared.app.as_ref()
            {
                use tauri::Manager;
                let state = app.state::<crate::backend::features::component_runtime::ComponentRuntimeState>();
                if let Some(declared) = state.manifest_minimum_size(&component.component_id, &component.state)
                {
                    minimum = (minimum.0.max(f64::from(declared.width)), minimum.1.max(f64::from(declared.height)));
                }
            }
            minimum
        }
        _ => global,
    }
}

/// 标题显示方式菜单项编号 → 策略；不是本组编号返回 `None`。
fn fence_title_mode_choice(choice: &str) -> Option<crate::contracts::TileTitleMode>
{
    use crate::contracts::TileTitleMode;
    match choice
    {
        "title-mode-fixed" => Some(TileTitleMode::Fixed),
        "title-mode-hover" => Some(TileTitleMode::Hover),
        _ => None,
    }
}

/// 功能选项显示菜单项编号 → 按钮偏好；不是本组编号返回 `None`。
fn fence_button_mode_choice(choice: &str) -> Option<crate::contracts::TileButtonMode>
{
    use crate::contracts::TileButtonMode;
    match choice
    {
        "button-mode-fixed" => Some(TileButtonMode::Fixed),
        "button-mode-hover" => Some(TileButtonMode::Hover),
        _ => None,
    }
}

/// 围栏二级菜单的选择：三组编号互不重叠，按既有解释器分流到外观表或排序事务。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FenceChildChoice
{
    TitleMode(crate::contracts::TileTitleMode),
    ButtonMode(crate::contracts::TileButtonMode),
    Sort(crate::contracts::FenceSortMode),
}

/// 围栏二级菜单项编号 → 选择；不是任何一组的编号返回 `None`（不当作命令）。
fn fence_child_choice(choice: &str) -> Option<FenceChildChoice> { fence_title_mode_choice(choice).map(FenceChildChoice::TitleMode).or_else(|| fence_button_mode_choice(choice).map(FenceChildChoice::ButtonMode)).or_else(|| fence_sort_choice(choice).map(FenceChildChoice::Sort)) }

/// 组件/门户二级菜单（标题显示方式、功能选项显示、天气显示模式、收集箱排列）的选择。
#[derive(Clone, Debug, PartialEq, Eq)]
enum TileChildChoice
{
    TitleMode(crate::contracts::TileTitleMode),
    ButtonMode(crate::contracts::TileButtonMode),
    WeatherMode(&'static str),
    WeatherSource(String),
    WeatherCity(String),
    WeatherAddCity,
    CollectLayout(bool),
}

/// 天气格子菜单的来源/城市选项：只放权威天气状态里的已配置来源与当前来源城市。
struct WeatherMenu
{
    sources: Vec<(String, String)>,
    cities: Vec<(String, String)>,
    source: Option<String>,
    city: Option<String>,
}

/// 格子二级菜单项编号 → 选择；不是任何一组的编号返回 `None`（不当作命令）。
fn tile_child_choice(choice: &str) -> Option<TileChildChoice>
{
    match choice
    {
        "title-mode-fixed" => Some(TileChildChoice::TitleMode(crate::contracts::TileTitleMode::Fixed)),
        "title-mode-hover" => Some(TileChildChoice::TitleMode(crate::contracts::TileTitleMode::Hover)),
        "button-mode-fixed" => Some(TileChildChoice::ButtonMode(crate::contracts::TileButtonMode::Fixed)),
        "button-mode-hover" => Some(TileChildChoice::ButtonMode(crate::contracts::TileButtonMode::Hover)),
        "weather-mode-summary" => Some(TileChildChoice::WeatherMode("summary")),
        "weather-mode-hourly" => Some(TileChildChoice::WeatherMode("hourly")),
        "weather-mode-daily" => Some(TileChildChoice::WeatherMode("daily")),
        "weather-mode-full" => Some(TileChildChoice::WeatherMode("full")),
        "collect-layout-mixed" => Some(TileChildChoice::CollectLayout(false)),
        "collect-layout-separated" => Some(TileChildChoice::CollectLayout(true)),
        "tile-weather-add-city" => Some(TileChildChoice::WeatherAddCity),
        _ =>
        {
            // 天气来源与城市是权威状态里的标识，菜单项编号直接带标识，不另建映射表。
            if let Some(key) = choice.strip_prefix("weather-source-")
            {
                return Some(TileChildChoice::WeatherSource(key.to_string()));
            }
            choice.strip_prefix("weather-city-").map(|id| TileChildChoice::WeatherCity(id.to_string()))
        }
    }
}

/// 围栏的标题显示方式：读共享外观表，缺省固定显示（与 `TileAppearance` 默认值一致）。
fn fence_title_mode(s: &crate::contracts::WorkspaceSnapshot, fence_id: &str) -> crate::contracts::TileTitleMode { s.tile_appearances.get(&format!("fence:{fence_id}")).map_or(crate::contracts::TileTitleMode::Fixed, |appearance| appearance.title_mode) }

/// 围栏的功能选项显示：读共享外观表，缺省悬停显示（与 `TileAppearance` 默认值一致）。
fn fence_button_mode(s: &crate::contracts::WorkspaceSnapshot, fence_id: &str) -> crate::contracts::TileButtonMode { s.tile_appearances.get(&format!("fence:{fence_id}")).map_or(crate::contracts::TileButtonMode::Hover, |appearance| appearance.button_mode) }

/// 围栏外观命令：标题显示方式与功能选项显示都走同一条 `SetTileAppearance`（目标为围栏）。
fn fence_appearance_command(fence_id: &str, change: crate::contracts::TileAppearanceChange) -> crate::contracts::WorkspaceCommand { crate::contracts::WorkspaceCommand::SetTileAppearance { target: crate::contracts::WorkspaceFocusTarget::Fence { fence_id: fence_id.to_string() }, change } }

/// 松开左键时控件对应的本地动作。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ControlRelease
{
    /// 折叠/展开组件（标题右侧按钮）。
    Collapse,
    /// 新建收集项并打开编辑窗（收集箱标题工具列中间一枚，旧界面 `create` 动作）。
    CollectCreate,
    /// 打开收集箱排序/筛选菜单（收集箱标题工具列第一枚，旧界面 `sortItems` 下拉）。
    CollectSort,
}

/// 生命周期归原宿主所有。关闭或拓扑重建时只取消，不等待正在调用该 HWND 的源 STA。
struct DragPause
{
    lifetime: Arc<DragLifetime>,
    /// 准备线程在后台完成 prepare 后交回的启动动作；只有拥有输入窗口与鼠标捕获的泵线程能执行。
    pending: std::sync::mpsc::Receiver<DragStartAction>,
    /// 泵线程执行完动作或槽被丢弃后关闭，`reap_drag` 据此回收。
    finished: std::sync::mpsc::Receiver<()>,
}
impl Drop for DragPause
{
    fn drop(&mut self) { self.lifetime.cancel(); }
}

/// 拖放启动动作：`DoDragDrop` 的模态循环必须与输入窗口、鼠标捕获同线程，只能回到泵线程执行。
type DragStartAction = Box<dyn FnOnce() + Send>;

/// 准备可以同步等待 Shell STA，但启动必须交给泵线程：交接线程只做 prepare 并把动作投回泵。
fn begin_system_drag<T: Send + 'static>(slot: &mut Option<DragPause>, items: Vec<String>, prepare: impl FnOnce(Vec<String>) -> Option<T> + Send + 'static, start: impl FnOnce(T, Arc<DragLifetime>) + Send + 'static) -> std::io::Result<bool>
{
    if slot.is_some() || items.is_empty()
    {
        return Ok(false);
    }
    let lifetime = Arc::new(DragLifetime::default());
    let worker_lifetime = lifetime.clone();
    let (pending_tx, pending) = std::sync::mpsc::channel::<DragStartAction>();
    let (reply, finished) = std::sync::mpsc::channel();
    thread::Builder::new().name("desktop-tools-drag-handoff".into()).spawn(move || {
        if !worker_lifetime.cancelled()
            && let Some(prepared) = prepare(items)
        {
            // 启动动作交回泵线程执行；本线程等它跑完再报告 finished，保持原有生命周期语义。
            let (done_tx, done) = std::sync::mpsc::channel();
            let start_lifetime = worker_lifetime.clone();
            let action: DragStartAction = Box::new(move || {
                start(prepared, start_lifetime);
                let _ = done_tx.send(());
            });
            match pending_tx.send(action)
            {
                Ok(()) =>
                {
                    wake_pump();
                    let _ = done.recv(); // 槽被丢弃时动作也随之丢弃，这里立即返回。
                }
                // 泵已关闭：只在交接线程做取消收尾（令牌仍要消费），不在这里启动真实拖放。
                Err(std::sync::mpsc::SendError(action)) => action(),
            }
        }
        if reply.send(()).is_ok()
        {
            wake_pump();
        }
    })?;
    *slot = Some(DragPause { lifetime, pending, finished });
    Ok(true)
}

/// 在泵线程取走并执行准备线程交回的拖放启动动作；返回是否真的执行了一次。
///
/// 执行期间本线程被 OLE 模态循环占用，窗口消息由该循环派发，因此鼠标释放能正常送达；
/// 取消仍由 `DragLifetime`（宿主关闭/显式取消）与 OLE 自己的 Escape 判定负责。
fn take_pending_drag_start(slot: &Option<DragPause>) -> Option<DragStartAction>
{
    let (action, cancelled) = match slot.as_ref().map(|drag| (drag.pending.try_recv(), drag.lifetime.cancelled()))
    {
        Some((Ok(action), cancelled)) => (action, cancelled),
        _ => return None,
    };
    crate::log_info!("拖放：输入线程启动系统拖放，已取消={}", u8::from(cancelled));
    Some(action)
}

/// 投递原 HWND 的 COM/窗口消息；自有输入满时背压，不丢松键或取消。返回 true 表示退出。
fn pump_resident_messages() -> bool
{
    let mut message = MSG::default();
    while QUEUE.with_borrow(|queue| queue.len() < 4096) && unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool()
    {
        if message.message == WM_QUIT
        {
            return true;
        }
        unsafe {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
    false
}

/// 完成或工作线程意外退出都只回收本笔，不提交布局，也不复活已消费的输入。
fn reap_drag(slot: &mut Option<DragPause>)
{
    if slot.as_ref().is_some_and(|drag| drag.finished.try_recv() != Err(std::sync::mpsc::TryRecvError::Empty))
    {
        slot.take();
    }
}

/// 调试格的释放归属：只有按下与松开落在**同一实例的同一控件**上才返回该控件名。
///
/// 释放到别处（换了控件、换了实例、没按下过）返回 `None` —— 通知不重复发、退出不误触发。
fn debug_release_control(pressed: Option<&(String, String)>, over: Option<&(String, String)>) -> Option<&'static str>
{
    let (_, control) = pressed?;
    let (over_instance, over_control) = over?;
    let (pressed_instance, _) = pressed?;
    (pressed_instance == over_instance && control == over_control).then_some("debug-release-hit").filter(|_| control.starts_with("debug-")).map(|_| match control.as_str()
    {
        "debug-exit" => "debug-exit",
        _ => "debug-toast",
    })
}

/// 调试格的通知控件 → 要发的通知；不是通知按钮返回 `None`（其它控件照常走 `control_release`）。
///
/// `debug-exit` 是显式退出，**不在真机自动执行**：这里只记一条警告，由用户自己点系统菜单退出。
fn debug_control_request(control: &str) -> Option<Vec<crate::backend::features::notifications::ToastRequest>>
{
    // `debug-exit` 走与菜单/托盘相同的正常退出请求，不 kill 进程、不绕过收尾。
    if control == "debug-exit"
    {
        return None;
    }
    let requests = super::content::debug_notifications(control);
    (!requests.is_empty()).then_some(requests)
}

/// 组件标题按钮的控件编号：音乐、天气与收集箱共用同一条折叠事务；收集箱另有新建。
/// 未识别的控件返回 `None`，音乐播放按钮交给 `MusicRuntime`。
fn control_release(control: &str) -> Option<ControlRelease>
{
    match control
    {
        "music-collapse" | "weather-collapse" | "collect-collapse" => Some(ControlRelease::Collapse),
        "collect-create" => Some(ControlRelease::CollectCreate),
        "collect-sort" => Some(ControlRelease::CollectSort),
        _ => None,
    }
}

/// 焦点对象在新场景里是否还存在（组件、围栏、未归类项目、门户任一）。
fn focus_survives(scene: &WorkspaceSnapshot, id: &str) -> bool { scene.components.iter().any(|component| component.instance_id == id) || scene.fences.iter().any(|fence| fence.id == id) || scene.unclassified_items.iter().any(|item| item.stable_reference == id) || scene.folder_portals.iter().any(|portal| portal.id == id) }

/// 焦点对象所属显示器：组件与围栏优先投影屏，门户与未归类项目用自身归属。
fn object_monitor<'a>(scene: &'a WorkspaceSnapshot, id: &str) -> Option<&'a str>
{
    if let Some(component) = scene.components.iter().find(|component| component.instance_id == id)
    {
        return Some(component.projection_monitor_id.as_deref().unwrap_or(&component.monitor_id));
    }
    if let Some(fence) = scene.fences.iter().find(|fence| fence.id == id)
    {
        return Some(fence.projection_monitor_id.as_deref().unwrap_or(&fence.monitor_id));
    }
    if let Some(portal) = scene.folder_portals.iter().find(|portal| portal.id == id)
    {
        return Some(&portal.monitor_id);
    }
    scene.unclassified_items.iter().find(|item| item.stable_reference == id).map(|item| item.projection_monitor_id.as_deref().unwrap_or(&item.monitor_id))
}

/// 常驻宿主与离屏输入诊断共用状态装配；诊断不接管 Explorer、不创建正式应用。
fn shared_state(s: WorkspaceSnapshot, p: ApplicationPreferences, content: Option<Content>, plugins: std::cell::RefCell<PluginStage>, app: Option<tauri::AppHandle>) -> Shared
{
    let mut music = app.clone().map(MusicRuntime::new);
    // 首份内容与后续重读都挂到同一份外壳状态上，动画不会因为换内容而重启。
    let titles = std::sync::Arc::new(crate::native_ui::render::headers::HeaderCommands::default());
    if let Some(runtime) = &mut music
    {
        runtime.configure(&s, &p);
    }
    Shared {
        music,
        titles: titles.clone(),
        music_epoch: Instant::now(),
        system_animated: system_animations_enabled(),
        system_dark: crate::backend::platform::windows::system_theme::system_dark(),
        s,
        pending_adopt: None,
        focus_request: None,
        hits_request: false,
        cross_preview: None,
        frozen: None,
        drag_pause: None,
        cross_dirty: Vec::new(),
        #[cfg(test)]
        test_workspace: None,
        p,
        session: DesktopSession { content },
        plugins,
        hover: HoverPreview::new(),
        preview: None,
        menu: None,
        menu_dirty: false,
        rename_edit: None,
        rename_generation: 0,
        rename_monitor: None,
        hover_expand: None,
        hover_expand_suppressed: None,
        hover_expand_resettle: false,
        fence_scroll_pending: None,
        fence_scroll_due: None,
        paints: 0,
        focus_changes: 0,
        hover_changes: 0,
        opened: 0,
        reloads: 0,
        app,
    }
}

/// 重读后是否要重发命中区：几何类变化要重建，门户导航则是因为命中区里带着「门户当前目录」。
fn hits_follow_reload(kinds: u8) -> bool
{
    use crate::native_ui::render::content::{RELOAD_COLLECT, RELOAD_PORTAL, RELOAD_SCENE, RELOAD_WEATHER};
    kinds & (RELOAD_SCENE | RELOAD_WEATHER | RELOAD_COLLECT | RELOAD_PORTAL) != 0
}

/// 给门户命中区补上会话当前目录：快照只存绑定根目录，投放端只认命中区里的目标目录，
/// 补不上就一律按「门户当前目录未确认」拒绝投放。
fn fill_portal_targets(regions: &mut [crate::contracts::HitRegion], current: impl Fn(&str) -> Option<String>)
{
    for region in regions.iter_mut()
    {
        // 只有门户组件本身是目录目标：成员行有自己的命中语义，id 与门户撞名也不能被当成目录。
        if region.kind != "component" || region.target_path.is_some()
        {
            continue;
        }
        if let Some(path) = current(&region.id)
        {
            region.target_path = Some(path);
        }
    }
}

/// 门户列表行也发布投放命中区：`target_path` 换成该行对应的子目录，拖到子文件夹行就放进它。
///
/// 只发布目录行：文件行没有可投放的容器，落上去仍按门户当前目录处理。
/// 命中区沿用门户实例与 `component` 种类，投放端解析目标时仍认得这是门户，
/// 只是落盘目录从「当前目录」换成「当前目录 + 行名」。优先级压过门户本体，行才盖得住整块。
fn fill_portal_rows(regions: &mut Vec<crate::contracts::HitRegion>, s: &WorkspaceSnapshot, p: &ApplicationPreferences, screen: &Screen, content: &Content)
{
    for portal in s.folder_portals.iter().filter(|portal| portal.monitor_id == screen.monitor)
    {
        let Some(area) = portal_content_box(s, p, &screen.monitor, screen.desktop, &portal.id)
        else
        {
            continue;
        };
        let Some(view) = content.portal_view(&portal.id)
        else
        {
            continue;
        };
        let Some(current) = content.portal_sessions().current(&portal.id)
        else
        {
            continue;
        };
        // 拿不到门户本体就整块跳过：否则会发一批 rank 0 的行区，比谁都低却仍可能命中空白处。
        let Some(body) = regions.iter().find(|region| region.kind == "component" && region.id == portal.id).map(|region| region.priority)
        else
        {
            continue;
        };
        let layout = super::portal_tile::layout(&view, area, content.portal_scroll(&portal.id), p.font_size as f32);
        let clip = layout.scroll_area; // 绘制裁剪区；行必须裁到它，否则会伸出门户上/下边。
        for row in layout.rows.iter()
        {
            // 布局只丢「整行滚出去」的行，部分可见的行仍带着门外的坐标，必须再裁一次。
            let Some(rect) = super::workspace_scene::intersect(row.rect, clip)
            else
            {
                continue;
            };
            let Some(item) = view.items.get(row.index).filter(|item| item.is_dir)
            else
            {
                continue;
            };
            regions.push(crate::contracts::HitRegion {
                id: portal.id.clone(),
                kind: "component".into(),
                left: f64::from(rect.x),
                top: f64::from(rect.y),
                width: f64::from(rect.width),
                height: f64::from(rect.height),
                // 与门户本体同层：同 rank 时后追加者胜出，正好压过本体、又不抢画在本体之上的格子。
                priority: body,
                target_path: Some(std::path::Path::new(&current).join(&item.name).to_string_lossy().into_owned()),
            });
        }
    }
}

impl Shared
{
    /// 命中区版本：门户当前目录、滚动偏移、门户内容框都算进去。
    ///
    /// 目录决定投放目标目录，滚动与内容框决定目录行的屏幕坐标。三者任一变了，行热区就必须重发，
    /// 否则会拿滑动前的位置当热点——文件被放进看得见的那一行之外。选择、悬停、图标落定不推进版本。
    fn portal_dirs(&self) -> u64
    {
        let Some(content) = self.session.content.as_ref()
        else
        {
            return 0;
        };
        let portals = content.portal_sessions();
        let mut hash = 0xcbf2_9ce4_8422_2325u64; // FNV-1a：只求便宜且对顺序敏感，不做安全用途。
        let mix = |hash: &mut u64, value: u64| *hash = (*hash ^ value).wrapping_mul(0x100_0000_01b3);
        for portal in &self.s.folder_portals
        {
            if let Some(dir) = portals.current(&portal.id)
            {
                for byte in dir.as_bytes()
                {
                    hash = (hash ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3);
                }
                hash = hash.wrapping_mul(0x100_0000_01b3); // 分开门户，避免拼接歧义。
            }
            // 行坐标随滚动偏移和门户内容框变化；窗口缩放、门户移动同样走这里。
            mix(&mut hash, u64::from(content.portal_scroll(&portal.id).to_bits()));
            mix(&mut hash, portal.bounds.left.to_bits());
            mix(&mut hash, portal.bounds.top.to_bits());
            mix(&mut hash, portal.bounds.width.to_bits());
            mix(&mut hash, portal.bounds.height.to_bits());
        }
        hash
    }

    /// 重算命中场景：焦点与插件帧变化后调用，绘制与命中继续同源。
    fn refresh_hits(&self, screen: &mut Screen)
    {
        let params_changed = screen.scene_cache.sync_params(&self.p);
        let focus = screen.session.focus.focused_id();
        let plugins = self.plugins.borrow();
        let tiles = plugins.frames_for(&screen.monitor);
        let font_generation = super::text_metrics::current_generation();
        let changed = !screen.hit_inputs.as_ref().is_some_and(|inputs| inputs.same_as(&self.s, screen.desktop, focus, &self.p, tiles, font_generation));
        if changed || params_changed
        {
            let params = screen.scene_cache.params();
            screen.hits = HitScene::new(scene_hits(&self.s, &self.p, &screen.monitor, screen.desktop, focus, tiles, &params), focus);
        }
        if changed
        {
            screen.hit_inputs = Some(HitInputs::capture(&self.s, screen.desktop, focus, &self.p, tiles, font_generation));
        }
        // 投放几何与命中同源：命中图更新后整体替换，OLE 线程只读这份快照。
        if let Ok(mut scene) = screen.drop_scene.lock()
        {
            scene.monitor_id = screen.monitor.clone();
            scene.work_x = screen.work_offset.0;
            scene.work_y = screen.work_offset.1;
            scene.scale = f64::from(screen.dpi.scale());
            scene.regions = screen.hits.regions();
            // 门户投放目录只在会话里：命中区发布时补上当前目录，否则投放端拿不到目标目录会直接拒绝。
            if let Some(content) = self.session.content.as_ref()
            {
                let portals = content.portal_sessions();
                fill_portal_targets(&mut scene.regions, |id| portals.current(id));
                fill_portal_rows(&mut scene.regions, &self.s, &self.p, screen, content);
            }
            // 记下这一份命中区对应的目录版本：只跟目录有关，选择/悬停/滚动不参与。
            screen.portal_dirs = self.portal_dirs();
            scene.open_fences = self.s.fences.iter().filter(|f| f.projection_monitor_id.as_deref().unwrap_or(&f.monitor_id) == screen.monitor && tile_collapsed(&self.s, &f.id) == Some(false)).map(|f| f.id.clone()).collect();
        }
    }

    /// 指针落在哪个收集箱条目上：返回（实例，行号）；预览与悬停强调都用这一份命中。
    fn collect_row_hit(&self, screen: &Screen, point: (f32, f32)) -> Option<(String, usize)>
    {
        let hit = screen.hits.hit(point.0, point.1)?;
        let component = self.s.components.iter().find(|component| component.instance_id == hit.id && component.component_id == "official.collect-box")?;
        let area = component_content_box(&self.s, &self.p, &screen.monitor, screen.desktop, &component.instance_id)?;
        let content = self.session.content.as_ref()?;
        let (list, _, _) = content.collect_bands(area);
        let row = content.collect_row_at(list, &component.instance_id, point)?;
        Some((component.instance_id.clone(), row))
    }

    /// 指针落在哪个收集箱条目上：只要行号（预览按行号取内容，与绘制同一份布局）。
    fn collect_row_under(&self, screen: &Screen, point: (f32, f32)) -> Option<usize> { self.collect_row_hit(screen, point).map(|(_, row)| row) }

    /// 顶层门户的标题动作与光标共用外壳的命中，不在消息泵里重算按钮盒。
    fn portal_header_command(&self, screen: &Screen, point: (f32, f32)) -> Option<(String, super::workspace_scene::HeaderCommand)>
    {
        let hit = screen.hits.hit(point.0, point.1)?;
        if hit.kind != TargetKind::Portal
        {
            return None;
        }
        let opacity = self.titles.opacity(&hit.id); // 直接读外壳持有的句柄，不经内容转一层。
        let command = super::workspace_scene::portal_header_command_at(&self.s, screen.desktop, &hit.id, point, opacity)?;
        Some((hit.id, command))
    }

    /// 标题按钮和右键菜单共用视图切换与命中刷新。
    fn toggle_portal_view(&mut self, instance: &str)
    {
        if let Some(content) = self.session.content.as_mut()
        {
            content.portals_mut().toggle_view(instance);
        }
        self.hits_request = true;
    }

    /// 指针落在哪个门户的哪个目标：返回门户实例、只读视图、布局与命中。
    fn portal_under(&self, screen: &Screen, point: (f32, f32)) -> Option<(String, super::portal_tile::PortalView, super::portal_tile::PortalLayout, super::portal_tile::PortalHit)>
    {
        let event = PortalPointer { scene: &self.s, prefs: &self.p, monitor: &screen.monitor, desktop: screen.desktop, hits: &screen.hits, point_dip: point };
        event.under(self.session.content.as_ref()?)
    }

    /// 收集箱某一行的预览内容：Markdown 原文或图片路径。
    fn content_preview(&self, index: usize) -> Option<PreviewContent>
    {
        match self.session.content.as_ref()?.collect_preview(index)?
        {
            CollectSource::Markdown(text) => Some(PreviewContent::Markdown(text.clone())),
            CollectSource::Image(path) => Some(PreviewContent::Image(path.clone())),
            CollectSource::NativeVector(path) => Some(PreviewContent::Image(path.clone())),
        }
    }

    /// 翻译当步控件输入用的命中与绘制事实；拖动时无需计算顶层命中。
    fn control_view<'a>(&'a self, screen: &'a Screen, point_dip: (f32, f32), top: Option<&'a Hit>) -> ControlView<'a>
    {
        let music_buttons = top.and_then(|hit| screen.music_motion.get(&hit.id)).and_then(|(_, buttons)| *buttons);
        ControlView { scene: &self.s, prefs: &self.p, monitor: &screen.monitor, desktop: screen.desktop, point_dip, top, music_buttons, titles: Some(&self.titles) }
    }

    /// 悬停与松开仍走旧分派，但与按下共享会话中的控件命中。
    fn control_under(&self, screen: &Screen, point: (f32, f32)) -> Option<(String, String)>
    {
        let content = self.session.content.as_ref()?;
        let top = screen.hits.hit(point.0, point.1);
        self.control_view(screen, point, top.as_ref()).control_under(content, false)
    }

    /// 提交控件输入，按序执行会话命令；当前阶段没有提前消费宿主消息。
    fn control_step(&mut self, screen: &mut Screen, point: (f32, f32), input: ControlInput)
    {
        let top = if matches!(input, ControlInput::Drag) { None } else { screen.hits.hit(point.0, point.1) };
        let music_buttons = top.as_ref().and_then(|hit| screen.music_motion.get(&hit.id)).and_then(|(_, buttons)| *buttons);
        let view = ControlView { scene: &self.s, prefs: &self.p, monitor: &screen.monitor, desktop: screen.desktop, point_dip: point, top: top.as_ref(), music_buttons, titles: Some(&self.titles) };
        let (outcome, commands) = self.session.step(&mut screen.session, &SurfaceEvent::Control { input, view });
        debug_assert_eq!(outcome, StepOutcome::FallThrough);
        self.apply_session_commands(screen, commands);
    }

    /// 按步骤给出的顺序执行窗口和绘制副作用；重复捕获不去重。
    fn apply_session_commands(&mut self, screen: &mut Screen, commands: Vec<Command>)
    {
        for command in commands
        {
            match command
            {
                Command::RebuildHits =>
                {
                    self.focus_changes += 1;
                    self.refresh_hits(screen);
                }
                Command::Invalidate => screen.dirty = true,
                Command::Window(WindowCommand::Announce(text)) => announce_desktop(screen.hwnd, &text),
                Command::Window(WindowCommand::Capture) =>
                {
                    let _ = unsafe { SetCapture(screen.hwnd) };
                }
            }
        }
    }

    /// 菜单项执行：把选择落到 Shell 打开。
    fn apply_menu_choice(&mut self, choice: &str)
    {
        // 先消费计划，再解释编号；没有计划才使用同路由里的命中引用。
        let (plan, reference) = match self.menu.as_mut().map(|menu| &mut menu.target)
        {
            Some(MenuTarget::Workspace { plan, reference }) => (plan.take(), reference.as_deref().unwrap_or_default()),
            _ => (None, ""),
        };
        if let Some(plan) = plan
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

    /// 菜单项被选中：格子菜单与排序菜单只有本地动作，领域菜单交给同一条规则解释。
    fn activate_menu_entry(&mut self, origin: MenuEntryOrigin, choice: &str, painter: &mut Painter, devices: &Devices)
    {
        // 内容菜单选择期间保持所属格子的临时展开；外观命令仍按保存状态执行。
        if !matches!(self.menu_target(), Some(MenuTarget::PortalCrumbs { .. } | MenuTarget::CollectSort(_)))
        {
            self.release_hover_expand();
        }
        // 折叠面包屑菜单：只切该门户实例的当前目录。关闭（Esc / 菜单外按下）不经过这里，不会导航。
        if let Some(MenuTarget::PortalCrumbs { portal, paths }) = self.menu.as_ref().map(|menu| &menu.target)
        {
            match choice.parse::<usize>().ok().and_then(|position| paths.get(position))
            {
                Some(path) =>
                {
                    if let Some(content) = self.session.content.as_mut()
                    {
                        content.portals_mut().to_path(portal, path);
                    }
                }
                None => crate::log_warn!("原生常驻：面包屑菜单项无效，忽略：{choice}"),
            }
            self.close_menu();
            return;
        }
        // 围栏二级菜单（标题显示方式 / 功能选项显示 / 排序方式）：选中后走既有提交入口并关闭整组；
        // 取消（Esc / 点菜单外）不经过这里，不会改偏好。
        if let Some(fence_id) = self.child_menu_fence(origin).map(str::to_owned)
        {
            match fence_child_choice(choice)
            {
                Some(FenceChildChoice::TitleMode(mode)) => self.apply_fence_appearance(&fence_id, crate::contracts::TileAppearanceChange::TitleMode(mode)),
                Some(FenceChildChoice::ButtonMode(mode)) => self.apply_fence_appearance(&fence_id, crate::contracts::TileAppearanceChange::ButtonMode(mode)),
                Some(FenceChildChoice::Sort(mode)) => self.apply_fence_sort(&fence_id, mode),
                None => crate::log_warn!("原生常驻：围栏二级菜单项无效，忽略：{choice}"),
            }
            self.close_menu();
            return;
        }
        if let Some(MenuTarget::CollectItem { name, .. }) = self.menu_target()
        {
            if choice == "collect-remove-item"
                && let Some(app) = self.app.clone()
            {
                let name = name.clone();
                std::thread::spawn(move || {
                    use tauri::Manager as _;
                    if let Err(error) = crate::backend::commands::collect::delete_collect_item(app.clone(), app.state(), name)
                    {
                        crate::log_warn!("收集箱：移除收集项失败：{error}");
                    }
                });
            }
            self.close_menu();
            return;
        }
        // 排序菜单：只有选中项才提交；取消不经过这里（Esc/菜单外点击只 close_menu），不会改状态。
        if let Some(MenuTarget::FenceSort(fence_id)) = self.menu_target()
        {
            let fence_id = fence_id.clone();
            match fence_sort_choice(choice)
            {
                Some(mode) => self.apply_fence_sort(&fence_id, mode),
                None => crate::log_warn!("原生常驻：排序菜单项无效，忽略：{choice}"),
            }
            self.close_menu();
            return;
        }
        // 收集箱排序/筛选：排序选中即关闭；筛选/重置写回后保持打开（旧界面 closeOnSelect:false）。
        if let Some(MenuTarget::CollectSort(instance)) = self.menu_target()
        {
            let instance = instance.clone();
            match collect_menu_choice(choice)
            {
                Some(choice) if self.apply_collect_sort_choice(&instance, choice, painter, devices) =>
                {}
                Some(_) => self.close_menu(),
                None =>
                {
                    crate::log_warn!("原生常驻：收集箱菜单项无效，忽略：{choice}");
                    self.close_menu();
                }
            }
            return;
        }
        // 组件/门户二级菜单（标题显示方式、功能选项显示、天气显示模式、收集箱排列）：
        // 选中即提交并关闭整组，取消（Esc / 点菜单外）不经过这里。
        if let Some(MenuTarget::Tile(instance)) = self.menu_target()
            && let Some(child) = tile_child_choice(choice)
        {
            let instance = instance.clone();
            match child
            {
                TileChildChoice::TitleMode(mode) => self.apply_surface_appearance(&instance, crate::contracts::TileAppearanceChange::TitleMode(mode)),
                TileChildChoice::ButtonMode(mode) => self.apply_surface_appearance(&instance, crate::contracts::TileAppearanceChange::ButtonMode(mode)),
                TileChildChoice::WeatherMode(mode) => self.apply_weather_mode(&instance, mode),
                TileChildChoice::WeatherSource(source) => self.apply_weather_source(&instance, &source),
                TileChildChoice::WeatherCity(city) => self.apply_weather_city(&instance, &city),
                TileChildChoice::WeatherAddCity => self.open_weather_city_picker(&instance),
                TileChildChoice::CollectLayout(separated) => self.apply_collect_layout(&instance, separated),
            }
            self.close_menu();
            return;
        }
        if let Some(MenuTarget::Tile(instance)) = self.menu_target()
        {
            let instance = instance.clone();
            match choice
            {
                "tile-auto-expand" => self.toggle_tile_auto_expand(&instance),
                "tile-toggle" => self.toggle_tile_collapsed(&instance),
                "tile-remove" => self.remove_tile(&instance),
                "tile-weather-fixed" => self.toggle_weather_fixed(&instance),
                "portal-refresh" =>
                {
                    if let Some(content) = self.session.content.as_mut()
                    {
                        content.portals_mut().retry(&instance);
                    }
                    // 目录行集合已换：命中与画面都按新列表重建。
                    self.hits_request = true;
                }
                "portal-root" =>
                {
                    if let Some(content) = self.session.content.as_mut()
                    {
                        content.portals_mut().to_root(&instance);
                    }
                    self.hits_request = true;
                }
                "portal-copy" => self.portal_clipboard(&instance, false),
                "portal-cut" => self.portal_clipboard(&instance, true),
                "portal-paste" =>
                {
                    self.portal_paste(&instance);
                    self.hits_request = true;
                }
                "portal-layout" => self.toggle_portal_view(&instance),
                "tile-collect-clean" =>
                {
                    if let Some(app) = self.app.clone()
                    {
                        std::thread::spawn(move || match crate::backend::commands::collect::clean_unavailable_mappings(&app)
                        {
                            Ok(n) => crate::log_info!("收集箱：已清理 {n} 条不可用文件映射"),
                            Err(error) => crate::log_warn!("收集箱：{error}"),
                        });
                    }
                }
                "tile-collect-restore" => self.restore_latest_collect(),
                "tile-collect-create" =>
                {
                    if let Some(app) = self.app.clone()
                    {
                        let monitor = self.menu.as_ref().and_then(|menu| menu.screen.monitor.clone());
                        std::thread::spawn(move || {
                            let created = crate::backend::commands::collect::execute_create_collect_item(&app, "").and_then(|item| crate::backend::commands::collect::execute_open_collect_editor(app, item.name));
                            match created
                            {
                                Ok(()) => if let Some(monitor) = monitor { request_repaint_screen(&monitor); },
                                Err(error) => crate::log_warn!("原生常驻：新建收集项失败：{error}"),
                            }
                        });
                    }
                }
                "tile-detail" =>
                {
                    if let Some(url) = self.session.content.as_ref().and_then(|content| content.weather_detail_url(&instance).map(str::to_string))
                    {
                        std::thread::spawn(move || {
                            if let Err(error) = crate::backend::platform::windows::open_desktop_items(&[url])
                            {
                                crate::log_warn!("原生常驻：打开天气详情失败：{error}");
                            }
                        });
                    }
                }
                _ =>
                {}
            }
        }
        else
        {
            // 围栏菜单首项「重命名」不是领域命令：打开临时可激活编辑窗（用户显式动作，允许抢焦点）。
            if choice.parse::<u32>().ok() == Some(crate::backend::commands::workspace_menu::RENAME_FENCE)
                && let Some(fence_id) = self.menu_target().and_then(MenuTarget::planned_fence).map(str::to_owned)
            {
                self.start_fence_rename_from_menu(&fence_id);
                self.close_menu();
                return;
            }
            self.apply_menu_choice(choice);
        }
        self.close_menu();
    }

    /// 打开一次重命名编辑窗：只有显式动作（菜单、标题双击、F2）调用，普通悬停与菜单不触碰焦点。
    ///
    /// 编辑窗会激活并把焦点交给系统 EDIT，中文组合交给输入法；同一时刻只保留一扇编辑窗。
    fn open_rename_editor(&mut self, target: RenameTarget, title: &str, rect: Rect, monitor: &str, dpi: DpiScale, offset_px: (i32, i32), font_size: Option<f32>) -> bool
    {
        if let Some(edit) = self.rename_edit.take()
        {
            edit.close();
        }
        self.dismiss_transients();
        let theme = super::theme::resolve(&self.p);
        let accent = super::theme::desktop_accent(&self.p);
        let colors = RenameColors { text: color_ref(theme.palette.resolve_name("--fence-text").unwrap_or(crate::native_ui::render::draw::Color(0xe8eff0ff))), surface: color_ref(theme.palette.resolve_name("--fence-surface").unwrap_or(crate::native_ui::render::draw::Color(0x20262894))), accent: color_ref(accent) };
        self.rename_generation = self.rename_generation.wrapping_add(1);
        self.rename_monitor = Some(monitor.to_string());
        let generation = self.rename_generation;
        let edit_font = rename_editor_font_size(&self.p, font_size);
        let log_target = match &target
        {
            RenameTarget::Fence(fence_id) => format!("围栏={fence_id}"),
            RenameTarget::DesktopItem { id, .. } => format!("项目={id}"),
            RenameTarget::PortalItem(target) => format!("门户={}，项目={}", target.portal_id, target.original_name),
        };
        match RenameEdit::open(target, generation, title, rename_pixels(rect, dpi.scale(), offset_px), dpi.scale(), &self.p.font_family, edit_font, colors)
        {
            Ok(edit) =>
            {
                crate::log_info!("原生常驻：开始重命名，{log_target}");
                self.rename_edit = Some(edit);
                true
            }
            Err(error) =>
            {
                crate::log_warn!("原生常驻：打开重命名编辑窗失败，{log_target}，原因={error}");
                false
            }
        }
    }

    /// 打开围栏标题重命名编辑窗。
    fn start_fence_rename(&mut self, fence_id: &str, monitor: &str, desktop: HostGeometry, dpi: DpiScale, offset_px: (i32, i32)) -> bool
    {
        let params = crate::native_ui::render::ui_params::UiParams::load(&self.p);
        let Some(rect) = super::workspace_scene::fence_title_rect(&self.s, &self.p, desktop, fence_id, &params)
        else
        {
            crate::log_warn!("原生常驻：找不到围栏标题位置，围栏={fence_id}");
            return false;
        };
        let Some(fence) = self.s.fences.iter().find(|fence| fence.id == fence_id)
        else
        {
            return false;
        };
        let title = fence.title.clone();
        self.open_rename_editor(RenameTarget::Fence(fence_id.to_string()), &title, rect, monitor, dpi, offset_px, None)
    }

    /// 打开桌面文件或快捷方式的内联重命名编辑窗，预填当前显示名。
    fn start_desktop_item_rename(&mut self, item_id: &str, title: &str, rect: Rect, monitor: &str, dpi: DpiScale, offset_px: (i32, i32)) -> bool { self.open_rename_editor(RenameTarget::DesktopItem { id: item_id.to_string(), original_name: title.to_string() }, title, rect, monitor, dpi, offset_px, None) }

    /// 打开门户文件或文件夹的内联重命名编辑窗，预填当前名称并使用门户行布局字号。
    fn start_portal_item_rename(&mut self, ticket: crate::backend::commands::folder_portal::PortalRenameTicket, rect: Rect, font_size: f32, monitor: &str, dpi: DpiScale, offset_px: (i32, i32)) -> bool
    {
        let title = ticket.name.clone();
        let target = PortalItemTarget { portal_id: ticket.portal_id, root_path: ticket.root_path, current_path: ticket.current_path, original_name: ticket.name, identity: ticket.identity };
        self.open_rename_editor(RenameTarget::PortalItem(target), &title, rect, monitor, dpi, offset_px, Some(font_size))
    }

    /// 结束一次重命名：围栏提交走既有 `RenameFence`，桌面项目提交走既有 Shell 重命名；取消只销毁窗口。
    ///
    /// 桌面项目的名称只由 Shell 成功后的事件更新；取消、空名或 Shell 失败都不改本地场景，画面保持原名。
    fn finish_rename(&mut self, commit: bool)
    {
        let Some(edit) = self.rename_edit.take()
        else
        {
            return;
        };
        let target = edit.target().clone();
        let text = commit.then(|| edit.text());
        edit.close();
        let log_target = match &target
        {
            RenameTarget::Fence(fence_id) => format!("围栏={fence_id}"),
            RenameTarget::DesktopItem { id, .. } => format!("项目={id}"),
            RenameTarget::PortalItem(target) => format!("门户={}，项目={}", target.portal_id, target.original_name),
        };
        let Some(text) = text
        else
        {
            crate::log_info!("原生常驻：重命名已取消，{log_target}");
            return;
        };
        let Some(app) = self.app.clone()
        else
        {
            crate::log_warn!("原生常驻：诊断入口没有应用上下文，忽略重命名提交");
            return;
        };
        use tauri::Manager;
        match target
        {
            RenameTarget::Fence(fence_id) =>
            {
                let workspace = app.state::<crate::backend::features::workspace::WorkspaceState>();
                match workspace.apply_on_monitor(None, crate::contracts::WorkspaceCommand::RenameFence { fence_id: fence_id.clone(), title: text })
                {
                    Ok(next) =>
                    {
                        // 同一帧换进新快照：标题立刻上屏，不等每秒指纹轮询。
                        self.pending_adopt = Some(next);
                        crate::log_info!("原生常驻：围栏已重命名，围栏={fence_id}");
                    }
                    Err(error) => crate::log_warn!("原生常驻：重命名围栏失败，围栏={fence_id}，原因={}", error.message),
                }
            }
            RenameTarget::DesktopItem { id, original_name } =>
            {
                let Some(new_name) = desktop_rename_name(&original_name, &text)
                else
                {
                    crate::log_info!("原生常驻：桌面项目名称未变化或为空，保持原名，项目={id}");
                    return;
                };
                let new_name = new_name.to_string();
                let monitor = self.rename_monitor.clone();
                // 与删除一样放后台线程：Shell 若弹确认框或慢盘操作，不阻塞常驻桌面输入。
                std::thread::spawn(move || {
                    use tauri::Manager;
                    let state = app.state::<crate::backend::platform::shell::DesktopItemState>();
                    let workspace = app.state::<crate::backend::features::workspace::WorkspaceState>();
                    match crate::backend::commands::desktop_item::execute_rename_desktop_item(&state, &workspace, id.clone(), new_name)
                    {
                        Ok(result) =>
                        {
                            // 不乐观改本地快照：Shell 成功后的变化通知再更新场景，失败时原名自然保留。
                            crate::log_info!("原生常驻：桌面项目重命名已提交，项目={id}，{}", result.message);
                            if let Some(monitor) = monitor { request_repaint_screen(&monitor); }
                        }
                        Err(error) => crate::log_warn!("原生常驻：重命名桌面项目失败，项目={id}，原因={}", error.message),
                    }
                });
            }
            RenameTarget::PortalItem(target) =>
            {
                let trimmed = text.trim();
                if trimmed.is_empty()
                {
                    crate::log_info!("原生常驻：门户项目名称未变化或为空，保持原名，门户={}，项目={}", target.portal_id, target.original_name);
                    return;
                }
                if let Err(reason) = crate::backend::commands::folder_portal::checked_portal_new_name(trimmed)
                {
                    crate::log_warn!("原生常驻：门户项目新名称无效，保持原名，门户={}，项目={}，原因={reason}", target.portal_id, target.original_name);
                    return;
                }
                let Some(new_name) = portal_rename_name(&target.original_name, trimmed)
                else
                {
                    crate::log_info!("原生常驻：门户项目名称未变化或为空，保持原名，门户={}，项目={}", target.portal_id, target.original_name);
                    return;
                };
                // 泵线程只做纯内存过滤；canonicalize 与文件身份比对全部在提交后台线程（见 portal_rename_guard_precheck）。
                let guard = match portal_rename_guard(&self.s, self.session.content.as_ref(), &target)
                {
                    Ok(guard) => guard,
                    Err(reason) =>
                    {
                        crate::log_warn!("原生常驻：门户项目已变化，保持原名，门户={}，项目={}，原因={reason}", target.portal_id, target.original_name);
                        return;
                    }
                };
                let new_name = new_name.to_string();
                let old_name = target.original_name.clone();
                let request = crate::backend::commands::folder_portal::PortalRenameRequest { root_path: target.root_path.clone(), current_path: target.current_path.clone(), name: old_name.clone(), new_name: new_name.clone(), expected: Some(target.identity.clone()) };
                // 与删除一样放后台线程：Shell 若弹确认框或慢盘操作，不阻塞常驻桌面输入。
                std::thread::spawn(move || {
                    use tauri::Manager;
                    if let Err(reason) = portal_rename_guard_precheck(&guard, &target)
                    {
                        crate::log_warn!("原生常驻：门户项目已变化，保持原名，门户={}，项目={}，原因={reason}", target.portal_id, target.original_name);
                        return;
                    }
                    let state = app.state::<crate::backend::platform::shell::DesktopItemState>();
                    let verification_request = request.clone();
                    let portal_id = target.portal_id.clone();
                    let root_path = target.root_path.clone();
                    let current_path = target.current_path.clone();
                    match crate::backend::commands::folder_portal::execute_rename_folder_portal_item(&state, request)
                    {
                        Ok(result) if result.items.iter().any(|item| item.succeeded) =>
                        {
                            // Shell 成功后仍要在后台按结果实际路径/实际名称复核文件身份，不能只信 items.succeeded 或把用户输入当实际名（.lnk/.url 会由 Shell 补后缀）。
                            match crate::backend::commands::folder_portal::confirmed_portal_rename_name(&verification_request, &result)
                            {
                                Ok(actual_name) =>
                                {
                                    crate::log_info!("原生常驻：门户项目重命名已确认，门户={}，{} → {}，{}", portal_id, old_name, actual_name, result.message);
                                    PENDING_PORTAL_RENAMES.lock().unwrap_or_else(|error| error.into_inner()).push(PortalRenameDone { portal_id, root_path, current_path, old_name, new_name: actual_name, confirmed: true });
                                }
                                Err(reason) =>
                                {
                                    // 成功回执缺少可信实际名/路径或身份不符：不乐观改名，保持原名并请求目录重读核对真实状态。
                                    crate::log_warn!("原生常驻：门户项目重命名结果未能核对，保持原名并重读目录，门户={}，项目={}，原因={reason}", portal_id, old_name);
                                    PENDING_PORTAL_RENAMES.lock().unwrap_or_else(|error| error.into_inner()).push(PortalRenameDone { portal_id, root_path, current_path, old_name: old_name.clone(), new_name: old_name, confirmed: false });
                                }
                            }
                            wake_pump();
                        }
                        Ok(result) =>
                        {
                            crate::log_warn!("原生常驻：门户项目重命名未确认，保持原名，门户={}，项目={}，结果={}", portal_id, old_name, result.message);
                            if result.items.is_empty() && !result.aborted
                            {
                                // Shell 没有逐项回执：不改本地行，但请常驻线程按目录事实复核，避免界面沿用旧名。
                                PENDING_PORTAL_RENAMES.lock().unwrap_or_else(|error| error.into_inner()).push(PortalRenameDone { portal_id, root_path, current_path, old_name: old_name.clone(), new_name: old_name, confirmed: false });
                                wake_pump();
                            }
                        }
                        Err(error) => crate::log_warn!("原生常驻：重命名门户项目失败，保持原名，门户={}，项目={}，原因={error}", portal_id, old_name),
                    }
                });
            }
        }
    }

    /// 从菜单动作打开重命名：位置取打开菜单那一屏的工作区与 DPI。
    fn start_fence_rename_from_menu(&mut self, fence_id: &str)
    {
        let Some(MenuScreen { work, dpi, offset_px, monitor }) = self.menu.as_ref().map(|menu| &menu.screen)
        else
        {
            crate::log_warn!("原生常驻：菜单所在屏幕上下文缺失，忽略重命名");
            return;
        };
        let (dpi, offset_px) = (*dpi, *offset_px);
        let pixels = PixelRect::from_xywh(offset_px.0, offset_px.1, dpi.dip_to_px(work.width).max(1), dpi.dip_to_px(work.height).max(1));
        let desktop = HostGeometry::for_work_area(pixels, dpi);
        let monitor = monitor.clone().unwrap_or_default();
        self.start_fence_rename(fence_id, &monitor, desktop, dpi, offset_px);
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

    /// 把停手后的围栏滚动位置提交成一次布局事务（不形成撤销单元）。
    /// 失败只记日志：画面保留本地滚动位置，下一次滚轮会再次尝试。
    fn apply_fence_scroll(&mut self, screen: &mut Screen, id: String, next: f32)
    {
        let Some(fence) = self.s.fences.iter_mut().find(|fence| fence.id == id)
        else
        {
            return;
        };
        if (fence.scroll_top as f32 - next).abs() < 0.01
        {
            return;
        }
        fence.scroll_top = f64::from(next);
        self.refresh_hits(screen);
        screen.dirty = true;
        self.fence_scroll_pending = Some((id, next, screen.monitor.clone()));
        self.fence_scroll_due = Some(Instant::now() + Duration::from_millis(150));
    }

    fn commit_fence_scroll(&mut self, fence_id: &str, scroll_top: f32, monitor_id: &str)
    {
        let Some(app) = self.app.as_ref()
        else
        {
            return;
        };
        use tauri::Manager;
        let command = crate::contracts::WorkspaceCommand::SetFenceScroll { fence_id: fence_id.to_string(), scroll_top: f64::from(scroll_top) };
        match app.state::<crate::backend::features::workspace::WorkspaceState>().apply_on_monitor(Some(monitor_id), command)
        {
            Ok(next) => self.pending_adopt = Some(next),
            Err(error) => crate::log_warn!("原生常驻：围栏滚动保存失败：{}", error.message),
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
        let Some(menu) = self.menu.as_ref()
        else
        {
            return;
        };
        let monitor = menu.screen.monitor.as_deref().and_then(|id| crate::backend::platform::windows::enumerate_desktop_monitors().ok().and_then(|list| list.into_iter().find(|monitor| monitor.id == id)));
        let Some(monitor) = monitor
        else
        {
            crate::log_warn!("原生常驻：菜单所在显示器已失效，忽略动作");
            return;
        };
        match crate::backend::commands::workspace_menu::action_for_choice(plan, command_id, &self.s, &monitor, f64::from(menu.anchor.0), f64::from(menu.anchor.1))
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
                let runtime = app.state::<std::sync::Arc<crate::backend::app::host::DesktopHostRuntime>>();
                match items.refresh().and_then(|snapshot| crate::backend::commands::workspace::reconcile_workspace_environment(&app.state::<crate::backend::features::workspace::WorkspaceState>(), &runtime, &snapshot, true, &[]).map_err(|error| crate::contracts::DesktopItemError::workspace_reconciliation_failed(&error)))
                {
                    Ok(_) => crate::log_info!("原生常驻：桌面项目已刷新并协调，显示器={}", monitor.id),
                    Err(error) => crate::log_warn!("原生常驻：刷新桌面项目失败：{}", error.message),
                }
            }
            Ok(crate::backend::commands::workspace_menu::WorkspaceMenuAction::None) =>
            {}
            Err(error) => crate::log_warn!("原生常驻：菜单动作无效：{}", error.message),
        }
    }

    /// 隐藏预览与悬停计时（点击、右键、失活时共用）。
    /// 更新跨屏预览：切换目标显示器时把旧目标屏也排进重绘，指针所在目标屏每次输入都要重绘。
    fn set_cross_preview(&mut self, next: Option<(String, crate::contracts::WorkspaceRect)>)
    {
        let previous = self.cross_preview.as_ref().map(|(monitor, _)| monitor.clone());
        let current = next.as_ref().map(|(monitor, _)| monitor.clone());
        if let Some(monitor) = previous.filter(|monitor| current.as_deref() != Some(monitor.as_str()))
        {
            self.cross_dirty.push(monitor);
        }
        if let Some(monitor) = current
        {
            self.cross_dirty.push(monitor);
        }
        self.cross_preview = next;
    }

    fn dismiss_transients(&mut self)
    {
        self.hover.hide();
        if let Some(state) = self.preview.as_mut()
        {
            state.hide();
        }
        self.close_menu();
    }

    /// 收起菜单：状态与置顶弹层窗口一起销毁（两者必须同步，留一个就是「菜单关不掉」或残留窗口）。
    fn close_menu(&mut self)
    {
        // 关闭后宿主仍需按真实指针复核临时展开；此标记不能随会话销毁。
        self.hover_expand_resettle = true;
        if let Some(menu) = self.menu.take()
        {
            menu.close();
        }
        self.menu_dirty = false;
    }

    /// 打开自绘菜单：布局状态机与置顶弹层窗口一起建立；布局或建窗失败只记日志，不留半个菜单。
    ///
    /// `pointer` 是右键位置（工作区 DIP）：菜单左上角贴指针展开（旧基线锚点语义）。
    #[allow(clippy::too_many_arguments)]
    fn open_menu(&mut self, entries: Vec<MenuEntry>, target: MenuTarget, pointer: (f32, f32), screen: MenuScreen, painter: &mut Painter, devices: &Devices) -> bool { self.open_menu_with(entries, target, pointer, screen, |rect, dpi, offset, list| MenuPopup::show(rect, dpi, offset, devices, painter, list)) }

    /// 替换旧会话，再尝试建窗；失败时仍保持关闭态和宿主重收敛标记。
    fn open_menu_with(&mut self, entries: Vec<MenuEntry>, target: MenuTarget, pointer: (f32, f32), screen: MenuScreen, mut show: impl FnMut(super::draw::Rect, DpiScale, (i32, i32), super::draw::DrawList) -> Result<MenuPopup>) -> bool
    {
        self.close_menu();
        self.menu = MenuSession::open(entries, target, screen, pointer, &self.p, &mut show);
        self.menu.is_some()
    }

    /// 级联二级菜单的绘制列表（局部坐标）；没有二级菜单时返回 `None`。
    fn child_menu_draw_list(&self) -> Option<super::draw::DrawList>
    {
        let menu = &self.menu.as_ref()?.child.as_ref()?.model;
        let colors = super::theme::resolve_for(&self.p, super::theme::ThemeScope::Interface).menu;
        let params = crate::native_ui::render::ui_params::UiParams::load(&self.p);
        Some(menu.draw_with_params(&MenuStyle::default(), &colors, &params))
    }

    /// 二级菜单内容变化后重画它的置顶弹层。
    fn repaint_child_menu(&mut self, painter: &mut Painter, devices: &Devices)
    {
        let Some(list) = self.child_menu_draw_list()
        else
        {
            return;
        };
        let Some(layer) = self.menu.as_mut().and_then(|menu| menu.child.as_mut())
        else
        {
            return;
        };
        if let Err(error) = layer.popup.submit(painter, devices, list)
        {
            crate::log_warn!("原生常驻：二级菜单重绘失败：{error}");
        }
    }

    /// 悬停级联：父项停满 200ms 后展开二级；移到没有子菜单的项则收起二级（旧基线同一套定时器语义）。
    fn advance_menu_cascade(&mut self, painter: &mut Painter, devices: &Devices) -> bool
    {
        match self.menu.as_mut().and_then(|menu| menu.advance(Instant::now()))
        {
            Some(Cascade::Open(index)) => self.open_child_menu(index, painter, devices),
            Some(Cascade::Close) =>
            {
                self.close_child_menu();
                self.repaint_menu(painter, devices);
                false
            }
            None => false,
        }
    }

    /// 打开某一父项的二级菜单：位置贴在父项行右侧（放不下翻到左侧），弹层规格与一级一致。
    fn open_child_menu(&mut self, index: usize, painter: &mut Painter, devices: &Devices) -> bool
    {
        let opened = self.menu.as_mut().is_some_and(|menu| menu.open_child(index, &self.p, &mut |rect, dpi, offset, list| MenuPopup::show(rect, dpi, offset, devices, painter, list)));
        // 父项底色/箭头状态随展开变化。
        if opened
        {
            self.repaint_menu(painter, devices);
        }
        opened
    }

    /// 收起二级菜单（保留一级与它的悬停/高亮）。
    fn close_child_menu(&mut self)
    {
        if let Some(menu) = self.menu.as_mut()
        {
            menu.close_child();
        }
    }

    /// 二级项的围栏由父计划提供；点击根项或二级已收回时不能走围栏子项分派。
    fn child_menu_fence(&self, origin: MenuEntryOrigin) -> Option<&str>
    {
        if !matches!(origin, MenuEntryOrigin::Child)
        {
            return None;
        }
        let menu = self.menu.as_ref()?;
        menu.child.as_ref()?;
        menu.target.planned_fence()
    }

    /// 只从活动会话借用动作目标。
    fn menu_target(&self) -> Option<&MenuTarget> { self.menu.as_ref().map(|menu| &menu.target) }

    /// 当前菜单所属的格子身份：格子菜单、面包屑菜单、排序菜单与围栏领域菜单都带。
    fn menu_owner(&self) -> Option<&str>
    {
        let target = self.menu_target()?;
        match target
        {
            MenuTarget::Tile(id) | MenuTarget::FenceSort(id) | MenuTarget::CollectSort(id) | MenuTarget::CollectItem { instance: id, .. } | MenuTarget::PortalCrumbs { portal: id, .. } => Some(id),
            MenuTarget::Workspace { .. } => target.planned_fence(),
        }
    }

    /// 还原悬停临时展开（只写内存快照，不写盘、不进布局事务）；返回是否真的改过。
    fn release_hover_expand(&mut self) -> bool { release_hover_expand(&mut self.s, &mut self.hover_expand) }

    /// 当前菜单的绘制列表（局部坐标）；没有菜单时返回 `None`。
    fn menu_draw_list(&self) -> Option<super::draw::DrawList>
    {
        let menu = &self.menu.as_ref()?.root.model;
        let colors = super::theme::resolve_for(&self.p, super::theme::ThemeScope::Interface).menu;
        let params = crate::native_ui::render::ui_params::UiParams::load(&self.p);
        Some(menu.draw_with_params(&MenuStyle::default(), &colors, &params))
    }

    /// 一级/二级菜单行顶焦点条尚未播完的最长剩余时长；没有菜单、没有高亮或关闭动效时为 `None`。
    ///
    /// 一级、二级各自带高亮起点，互不共享槽位；关闭菜单后模型连同起点一起释放，同一行再次高亮会重新展开。
    fn menu_focus_wait(&self, now: Instant) -> Option<Duration>
    {
        let colors = super::theme::resolve_for(&self.p, super::theme::ThemeScope::Interface).menu;
        let session = self.menu.as_ref()?;
        [Some(&session.root.model), session.child.as_ref().map(|layer| &layer.model)].into_iter().flatten().filter_map(|model| model.focus_bar_wait(now, colors.animate, colors.focus_duration_ms)).min()
    }

    /// 菜单内容变化后重画置顶弹层；没有弹层时什么都不做。
    fn repaint_menu(&mut self, painter: &mut Painter, devices: &Devices)
    {
        let Some(list) = self.menu_draw_list()
        else
        {
            return;
        };
        let Some(menu) = self.menu.as_mut()
        else
        {
            return;
        };
        if let Err(error) = menu.root.popup.submit(painter, devices, list)
        {
            crate::log_warn!("原生常驻：菜单重绘失败：{error}");
        }
        self.menu_dirty = false;
    }
}

/// 重建只读取运行中工作区与设置的权威内存快照；内容 I/O 留在后台。
struct ReloadPayload
{
    scene: WorkspaceSnapshot,
    content: Content,
    kinds: u8,
    portal_rename_resolutions: Vec<(String, String, u64)>,
}

/// 后台目录刷新线程的待核对改名裁决（绝不在常驻泵线程调用）：快照已看到最后确认名、目录错误态，或看不到且磁盘真实已无该可呈现对象时，才允许清理对应历史。
/// 普通对象仍在磁盘或链接目标可跟随有效，说明这份快照可能读于确认前（旧 a/b 名），保留待核对链与本地投影；lstat 其它错误保守不裁决。
fn resolve_portal_rename_watches(content: &Content, watches: &[(String, String, String, u64)]) -> Vec<(String, String, u64)>
{
    use super::portal_tile::PortalState;
    use std::collections::BTreeSet;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    let mut resolved = BTreeSet::new();
    for (portal_id, directory, final_name, sequence) in watches
    {
        let Some(view) = content.portal_view(portal_id)
        else
        {
            continue;
        };
        match view.state
        {
            PortalState::Error =>
            {
                // 目录不可访问是权威事实：错误快照不能被 pending 保护吞掉。按当前目录或读失败回落原始绑定根匹配本次待核对链。
                let same_directory = super::portal_session::same_portal_path_text(&view.current, directory);
                let root_fallback = super::portal_session::same_portal_path_text(&view.current, &view.root) && super::portal_session::portal_path_within_text(&view.root, directory);
                if same_directory || root_fallback
                {
                    resolved.insert((portal_id.clone(), directory.clone(), *sequence));
                }
                continue;
            }
            PortalState::Loading =>
            {
                continue; // 读取尚未完成：不裁决，保留保护等下次后台结果。
            }
            PortalState::Ready | PortalState::Empty =>
            {}
        }
        if !super::portal_session::same_portal_path_text(&view.current, directory)
        {
            continue; // 后台读的是别的目录，不能替本次目录作裁决。
        }
        if view.items.iter().any(|item| item.name == *final_name)
        {
            resolved.insert((portal_id.clone(), directory.clone(), *sequence));
            continue;
        }
        let final_path = std::path::Path::new(directory).join(final_name);
        match std::fs::symlink_metadata(&final_path)
        {
            Ok(metadata) =>
            {
                use std::os::windows::fs::MetadataExt;
                if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0
                {
                    continue; // 普通文件/目录仍存在于磁盘而快照没看到：这是改名前的在途旧快照，继续由 pending 链保护。
                }
                // 重解析点（目录 junction/符号链接）：read_snapshot 用 entry.metadata() 跟随目标并用失败项过滤；这里按同一可呈现语义核对。
                match std::fs::metadata(&final_path)
                {
                    Ok(_) => continue, // 目标可达、链接可呈现：是确认前读取的旧快照，保留保护以覆盖慢盘。
                    Err(_) =>
                    {
                        resolved.insert((portal_id.clone(), directory.clone(), *sequence));
                    } // 目标不可达/悬空/无法呈现：fresh 缺最终名是权威目录事实。
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound =>
            {
                resolved.insert((portal_id.clone(), directory.clone(), *sequence));
            } // 最终名真实缺失/被回退：让界面采纳这份目录事实。
            Err(_) =>
            {} // stat 其它错误：保守不清，等下一轮后台刷新。
        }
    }
    resolved.into_iter().collect()
}

fn spawn_reload(tx: std::sync::mpsc::Sender<(u8, Option<ReloadPayload>)>, app: Option<tauri::AppHandle>, scene: WorkspaceSnapshot, preferences: ApplicationPreferences, kinds: u8, portal_targets: Vec<(String, String, String)>, portal_rename_watches: Vec<(String, String, String, u64)>)
{
    std::thread::spawn(move || {
        use tauri::Manager;
        // 单一路径：正常失败与 panic 都回一条回执（带类别位），主线程据此解锁并保留脏位；
        // 不用定时器重开线程，慢盘不会多开线程也不会丢代次。
        let payload = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (scene, content) = if let Some(app) = app
            {
                let directory = app.state::<crate::preferences::SettingsState>().directory().ok()?;
                let scene = app.state::<crate::backend::features::workspace::WorkspaceState>().snapshot().ok()?;
                let images = app.try_state::<crate::backend::platform::shell::DesktopItemState>();
                let content = Content::read_kinds_with_images(&directory, &scene, &preferences, kinds, &portal_targets, images.as_ref().map(|state| &state.images));
                (scene, content)
            }
            else
            {
                let directory = config_dir().ok()?;
                let content = Content::read_kinds_with_portals(&directory, &scene, &preferences, kinds, &portal_targets);
                (scene, content)
            };
            let portal_rename_resolutions = resolve_portal_rename_watches(&content, &portal_rename_watches);
            Some(ReloadPayload { scene, content, kinds, portal_rename_resolutions })
        }))
        .unwrap_or_else(|_| {
            crate::log_warn!("原生常驻：后台重读内容失败（线程内异常）");
            None
        });
        // 失败也把类别带回主线程：失败不丢脏位，也不锁住后续读取。
        if tx.send((kinds, payload)).is_ok()
        {
            wake_pump();
        }
    });
}

impl Shared
{
    /// 切换围栏折叠：走 `WorkspaceState` 的同一布局事务（会持久化并广播快照事件）。
    /// 诊断入口没有应用上下文时只记日志、不改任何状态。
    fn toggle_fence_collapsed(&mut self, fence_id: &str)
    {
        self.release_hover_expand();
        let Some(app) = self.app.as_ref()
        else
        {
            crate::log_warn!("原生常驻：诊断入口没有应用上下文，忽略围栏折叠");
            return;
        };
        let collapsed = self.s.fences.iter().find(|fence| fence.id == fence_id).map(|fence| fence.collapsed).unwrap_or(false);
        let target = next_fold_state(collapsed);
        use tauri::Manager;
        let state = app.state::<crate::backend::features::workspace::WorkspaceState>();
        match state.apply_on_monitor(None, crate::contracts::WorkspaceCommand::SetFenceCollapsed { fence_id: fence_id.to_string(), collapsed: target })
        {
            Ok(next) =>
            {
                // 同一帧内换进新快照：折叠状态要立刻上屏，不能等下一次每秒指纹轮询。
                self.pending_adopt = Some(next);
                crate::log_info!("原生常驻：围栏折叠已切换，围栏={fence_id}，折叠={}", u8::from(target));
            }
            Err(error) => crate::log_warn!("原生常驻：切换围栏折叠失败，围栏={fence_id}，原因={}", error.message),
        }
    }

    /// 围栏排序按钮：在按钮下方弹出下拉菜单，列出三种排序状态并勾选当前项。
    /// 只搭菜单不提交状态；点选菜单项后才走 [`Self::apply_fence_sort`]，取消（Esc/点菜单外）不修改。
    #[allow(clippy::too_many_arguments)]
    fn open_fence_sort_menu(&mut self, fence_id: &str, mode: crate::contracts::FenceSortMode, pointer: (f32, f32), work: super::draw::Rect, dpi: DpiScale, offset_px: (i32, i32), painter: &mut Painter, devices: &Devices) -> bool { self.open_menu(fence_sort_menu_entries(mode), MenuTarget::FenceSort(fence_id.to_string()), pointer, MenuScreen { work, dpi, offset_px, monitor: None }, painter, devices) }

    /// 收集箱排序按钮：在按钮下沿弹出排序/筛选菜单（旧界面命令组第一枚，锚点 = 按钮左下角）。
    /// 只搭菜单不提交；点选后走 [`Self::apply_collect_sort_choice`]，取消（Esc/点菜单外）不改任何状态。
    #[allow(clippy::too_many_arguments)]
    fn open_collect_sort_menu(&mut self, instance: &str, anchor: (f32, f32), work: super::draw::Rect, dpi: DpiScale, offset_px: (i32, i32), painter: &mut Painter, devices: &Devices) -> bool
    {
        let view = self.session.content.as_ref().map_or_else(CollectView::default, |content| content.collect_view(instance));
        self.open_menu(collect_sort_menu_entries(view), MenuTarget::CollectSort(instance.to_string()), anchor, MenuScreen { work, dpi, offset_px, monitor: None }, painter, devices)
    }

    /// 收集箱菜单选中：更新该实例视图；排序选中后关闭，筛选/重置写回组件 state 并保持菜单打开
    /// （旧界面 `closeOnSelect: false`）。返回是否保持打开。
    fn apply_collect_sort_choice(&mut self, instance: &str, choice: CollectMenuChoice, painter: &mut Painter, devices: &Devices) -> bool
    {
        let view = self.session.content.as_ref().map_or_else(CollectView::default, |content| content.collect_view(instance));
        let (next, persist) = next_collect_view(view, choice);
        if let Some(content) = self.session.content.as_mut()
        {
            content.set_collect_view(instance, next);
        }
        if !persist
        {
            return false;
        }
        self.persist_collect_view(instance, next);
        // 复选项不关闭菜单：条数不变时只替换条目并原地重画，弹层几何不动。
        if let Some(menu) = self.menu.as_mut()
        {
            menu.root.model.entries = collect_sort_menu_entries(next);
        }
        self.repaint_menu(painter, devices);
        true
    }

    /// 组件/门户的右键菜单（见同名自由函数）。
    fn tile_menu_entries(&self, instance: &str) -> Vec<MenuEntry>
    {
        let weather = self.weather_menu(instance);
        tile_menu_entries(&self.s, self.session.content.as_ref(), &self.hover_expand, instance, self.component_removable(instance), weather.as_ref())
    }

    /// 组件/门户外观提交：门户写实例外观，组件写共享外观表；目标类型由身份决定，不靠调用方传。
    fn apply_surface_appearance(&mut self, instance: &str, change: crate::contracts::TileAppearanceChange)
    {
        self.release_hover_expand();
        let Some(app) = self.app.as_ref()
        else
        {
            crate::log_warn!("原生常驻：诊断入口没有应用上下文，忽略格子外观");
            return;
        };
        use tauri::Manager;
        let portal = self.s.folder_portals.iter().any(|portal| portal.id == instance);
        let command = if portal
        {
            crate::contracts::WorkspaceCommand::SetFolderPortalAppearance { portal_id: instance.to_string(), change }
        }
        else
        {
            crate::contracts::WorkspaceCommand::SetTileAppearance { target: crate::contracts::WorkspaceFocusTarget::Component { component_id: instance.to_string() }, change }
        };
        let state = app.state::<crate::backend::features::workspace::WorkspaceState>();
        match state.apply_on_monitor(None, command)
        {
            Ok(next) => self.pending_adopt = Some(next),
            Err(error) => crate::log_warn!("原生常驻：提交格子外观失败，格子={instance}，原因={}", error.message),
        }
    }

    /// 该组件清单是否声明允许移除；未注册、读不到清单或不是组件时按不可移除（与旧页面 `manifest?` 一致）。
    fn component_removable(&self, instance: &str) -> bool
    {
        let Some(component) = self.s.components.iter().find(|component| component.instance_id == instance)
        else
        {
            return false;
        };
        let Some(app) = self.app.as_ref()
        else
        {
            return false;
        };
        use tauri::Manager;
        let runtime = app.state::<crate::backend::features::component_runtime::ComponentRuntimeState>();
        runtime.snapshot(&[]).ok().is_some_and(|snapshot| snapshot.manifests.iter().any(|manifest| manifest.id == component.component_id && manifest.removable))
    }

    /// 天气菜单的来源与城市：已配置来源来自天气状态，城市取当前来源那一份；读不到就给空表。
    fn weather_menu(&self, instance: &str) -> Option<WeatherMenu>
    {
        let component = self.s.components.iter().find(|component| component.instance_id == instance && component.component_id == "official.weather")?;
        let source = component.state["weatherSource"].as_str().map(str::to_string);
        let city = component.state["weatherCityId"].as_str().map(str::to_string);
        let Some(app) = self.app.as_ref()
        else
        {
            return Some(WeatherMenu { sources: Vec::new(), cities: Vec::new(), source, city });
        };
        let mut sources = Vec::new();
        let mut cities = Vec::new();
        // 来源列表命令与设置页共用同一份权威结果：不在菜单里另读凭据。
        if let Ok(statuses) = crate::backend::commands::weather::list_weather_sources(app.clone())
        {
            for status in statuses
            {
                let Ok(value) = serde_json::to_value(&status)
                else
                {
                    continue;
                };
                let Some(key) = value["source"].as_str()
                else
                {
                    continue;
                };
                let name = match key
                {
                    "qweather" => "和风天气",
                    "foreca" => "Foreca",
                    _ => continue,
                };
                sources.push((key.to_string(), name.to_string()));
                if source.as_deref() != Some(key)
                {
                    continue;
                }
                for item in value["cities"].as_array().into_iter().flatten()
                {
                    if let (Some(id), Some(name)) = (item["id"].as_str(), item["name"].as_str())
                    {
                        cities.push((id.to_string(), name.to_string()));
                    }
                }
            }
        }
        Some(WeatherMenu { sources, cities, source, city })
    }

    /// 天气绑定写回：来源或城市只改对应字段，另一项保持；来源切换时旧城市必须失效（旧页面同一条规则）。
    fn write_weather_binding(&mut self, instance: &str, source: &str, city: Option<&str>)
    {
        let Some(component) = self.s.components.iter().find(|component| component.instance_id == instance)
        else
        {
            return;
        };
        let state_version = component.state_version;
        let mut state = component.state.clone();
        let Some(object) = state.as_object_mut()
        else
        {
            return;
        };
        object.insert("weatherSource".to_string(), serde_json::json!(source));
        match city
        {
            Some(city) =>
            {
                object.insert("weatherCityId".to_string(), serde_json::json!(city));
            }
            None =>
            {
                object.remove("weatherCityId");
            }
        }
        let Some(app) = self.app.as_ref()
        else
        {
            return;
        };
        use tauri::Manager;
        let workspace = app.state::<crate::backend::features::workspace::WorkspaceState>();
        match workspace.apply_on_monitor(None, crate::contracts::WorkspaceCommand::UpdateComponentState { instance_id: instance.to_string(), state_version, state })
        {
            Ok(next) => self.pending_adopt = Some(next),
            Err(error) => crate::log_warn!("原生常驻：保存天气绑定失败，实例={instance}，原因={}", error.message),
        }
    }

    /// 切换 API：只改来源，旧城市随旧来源失效，下次在「选择城市」里重选。
    fn apply_weather_source(&mut self, instance: &str, source: &str)
    {
        self.release_hover_expand();
        self.write_weather_binding(instance, source, None);
    }

    /// 选择城市：来源保持当前绑定，只换城市标识。
    fn apply_weather_city(&mut self, instance: &str, city: &str)
    {
        self.release_hover_expand();
        let source = self.s.components.iter().find(|component| component.instance_id == instance).and_then(|component| component.state["weatherSource"].as_str().map(str::to_string));
        let Some(source) = source
        else
        {
            return;
        };
        self.write_weather_binding(instance, &source, Some(city));
    }

    /// 天气菜单「添加新城市或地区」：复用同一个 WeatherCity 弹层；实例与来源在 Rust 侧登记，
    /// 结果只按这条登记回写（不信任页面回传的实例/来源）。弹层打开前不写任何格子状态。
    /// 取当前工作区状态执行一次领域调用：测试优先用注入的临时状态，生产走 Tauri 托管状态。
    fn with_workspace<R>(&mut self, action: impl FnOnce(&crate::backend::features::workspace::WorkspaceState) -> R) -> Option<R>
    {
        #[cfg(test)]
        if let Some(state) = self.test_workspace.as_ref()
        {
            return Some(action(state));
        }
        let app = self.app.clone()?;
        use tauri::Manager;
        Some(action(&app.state::<crate::backend::features::workspace::WorkspaceState>()))
    }

    /// 提交一次格子拖拽/缩放的最终边界：围栏、门户与组件各走自己的领域命令。
    /// `monitor` 必须是显式的归属/目标屏（同屏用源屏、跨屏用目标屏），不能传 `None`：领域层会把 `None` 当主屏。
    fn commit_tile_bounds(&mut self, id: &str, bounds: crate::contracts::WorkspaceRect, monitor: &str)
    {
        let command = if self.s.folder_portals.iter().any(|portal| portal.id == id)
        {
            crate::contracts::WorkspaceCommand::UpdateFolderPortalBounds { portal_id: id.to_string(), bounds }
        }
        else if self.s.fences.iter().any(|fence| fence.id == id)
        {
            crate::contracts::WorkspaceCommand::UpdateFenceBounds { fence_id: id.to_string(), bounds }
        }
        else
        {
            crate::contracts::WorkspaceCommand::UpdateComponentBounds { instance_id: id.to_string(), bounds }
        };
        let Some(app) = self.app.as_ref()
        else
        {
            return;
        };
        use tauri::Manager;
        let state = app.state::<crate::backend::features::workspace::WorkspaceState>();
        // 跨屏移动把目标显示器交给同一条领域事务：三类格子都由 `command_monitor_id` 改持久归属。
        match state.apply_on_monitor(Some(monitor), command)
        {
            Ok(next) =>
            {
                self.pending_adopt = Some(next);
                self.focus_request = Some(id.to_string()); // 拖完保持该格子为焦点块（旧页面拖动后仍在前）。
            }
            Err(error) => crate::log_warn!("原生常驻：提交格子边界失败：{}", error.message),
        }
    }

    fn open_weather_city_picker(&mut self, instance: &str)
    {
        let Some(component) = self.s.components.iter().find(|component| component.instance_id == instance)
        else
        {
            return;
        };
        let Some(source) = component.state["weatherSource"].as_str().and_then(|key| serde_json::from_value::<crate::backend::features::weather::Source>(serde_json::json!(key)).ok())
        else
        {
            return;
        };
        let Some(app) = self.app.as_ref()
        else
        {
            crate::log_warn!("原生常驻：诊断入口没有应用上下文，忽略添加天气城市");
            return;
        };
        let Some(monitor) = self.menu.as_ref().and_then(|menu| menu.screen.monitor.clone())
        else
        {
            return;
        };
        let read_preferences = crate::preferences::reader(app);
        if let Err(error) = crate::backend::platform::windows::popup_layer::open_native_weather_city(app, instance, source, &monitor, &read_preferences, crate::backend::commands::weather::commit_native_weather_city)
        {
            crate::log_warn!("原生常驻：打开天气城市弹层失败：{error}");
        }
    }

    /// 天气选档提交的基准屏与本地边界：正常按持久归属；断屏临时投射时按可见投射屏与其边界，
    /// 避免把归属屏与另一块屏的坐标拼在一起。
    fn weather_layout_target(component: &crate::contracts::ComponentInstanceSnapshot) -> (String, crate::contracts::WorkspaceRect)
    {
        match (component.projection_monitor_id.as_deref(), component.projection_bounds)
        {
            (Some(monitor), Some(bounds)) => (monitor.to_string(), bounds),
            _ => (component.monitor_id.clone(), component.bounds),
        }
    }

    /// 从菜单选档时先把格子长到该档最小尺寸，再固定档位：旧页面 `handleMode` 同样先提交边界。
    fn grow_weather_bounds(&mut self, instance: &str, mode: &str, resize: bool) -> bool
    {
        let Some(component) = self.s.components.iter().find(|component| component.instance_id == instance)
        else
        {
            return false;
        };
        // 先取 owned 显示器与本地边界：选档提交必须带显式目标屏，不能交给领域层默认回退主屏。
        let (monitor_id, bounds) = Self::weather_layout_target(component);
        let header = if self.s.tile_appearances.get(&format!("component:{instance}")).is_some_and(|appearance| appearance.title_mode == crate::contracts::TileTitleMode::Hover)
        {
            0.
        }
        else
        {
            28.
        };
        let scale = f64::from(self.p.font_size) / 13.;
        let (width, height) = super::workspace_scene::weather_mode_size(Some(mode));
        let minimum = crate::contracts::WorkspaceRect { left: bounds.left, top: bounds.top, width: (width * scale + 24.).ceil(), height: (height * scale + 24. + header).ceil() };
        // 明确选档（resize）两边都设成该档最小尺寸，允许缩小（旧 `handleMode(resize=true)`）；
        // 其它路径只放大到最小尺寸，不动用户已有的多余空间。
        if !resize && bounds.width >= minimum.width && bounds.height >= minimum.height
        {
            return true;
        }
        let next = if resize
        {
            minimum
        }
        else
        {
            crate::contracts::WorkspaceRect { left: bounds.left, top: bounds.top, width: bounds.width.max(minimum.width), height: bounds.height.max(minimum.height) }
        };
        match self.with_workspace(|workspace| workspace.apply_on_monitor(Some(&monitor_id), crate::contracts::WorkspaceCommand::UpdateComponentBounds { instance_id: instance.to_string(), bounds: next }))
        {
            Some(Ok(next)) =>
            {
                self.pending_adopt = Some(next);
                true
            }
            Some(Err(error)) =>
            {
                crate::log_warn!("原生常驻：调整天气格子尺寸失败，实例={instance}，原因={}", error.message);
                false
            }
            None => false,
        }
    }

    /// 门户当前选中项的（根目录、当前目录、文件名列表）：复制/剪切按它交给系统剪贴板。
    fn portal_selection(&self, instance: &str) -> Option<(String, String, Vec<String>)>
    {
        let view = self.session.content.as_ref()?.portal_view(instance)?;
        let index = view.selected?;
        let name = view.items.get(index)?.name.clone();
        Some((view.root.clone(), view.current.clone(), vec![name]))
    }

    /// 复制/剪切门户选中项；Shell 文件操作与写盘不在桌面消息线程。
    fn portal_clipboard(&mut self, instance: &str, cut: bool)
    {
        let Some((root, current, names)) = self.portal_selection(instance)
        else
        {
            return;
        };
        let Some(app) = self.app.clone()
        else
        {
            return;
        };
        std::thread::spawn(move || {
            use tauri::Manager;
            let items = app.state::<crate::backend::platform::shell::DesktopItemState>();
            match crate::backend::commands::folder_portal::set_folder_portal_clipboard(items, root, current, names, cut)
            {
                Ok(_) => request_reload(),
                Err(error) => crate::log_warn!("原生常驻：门户复制/剪切失败：{error}"),
            }
        });
    }

    /// 粘贴到门户当前目录；完成后重读目录。
    fn portal_paste(&mut self, instance: &str)
    {
        let Some(view) = self.session.content.as_ref().and_then(|content| content.portal_view(instance))
        else
        {
            return;
        };
        let (root, current) = (view.root, view.current);
        let Some(app) = self.app.clone()
        else
        {
            return;
        };
        std::thread::spawn(move || {
            use tauri::Manager;
            let items = app.state::<crate::backend::platform::shell::DesktopItemState>();
            match crate::backend::commands::folder_portal::paste_folder_portal_items(items, root, current)
            {
                Ok(_) => request_reload(),
                Err(error) => crate::log_warn!("原生常驻：门户粘贴失败：{error}"),
            }
        });
    }

    /// 天气显示模式：`fixed` 决定按格子大小自动选档还是锁定所选档，保留来源/城市等其余 state 字段。
    fn write_weather_mode(&mut self, instance: &str, mode: &str, fixed: bool)
    {
        let Some(component) = self.s.components.iter().find(|component| component.instance_id == instance)
        else
        {
            return;
        };
        let state_version = component.state_version;
        let mut state = component.state.clone();
        let Some(object) = state.as_object_mut()
        else
        {
            return;
        };
        object.insert("weatherModeFixed".to_string(), serde_json::json!(fixed));
        object.insert("weatherMode".to_string(), serde_json::json!(mode));
        match self.with_workspace(|workspace| workspace.apply_on_monitor(None, crate::contracts::WorkspaceCommand::UpdateComponentState { instance_id: instance.to_string(), state_version, state }))
        {
            Some(Ok(next)) => self.pending_adopt = Some(next),
            Some(Err(error)) => crate::log_warn!("原生常驻：保存天气显示模式失败，实例={instance}，原因={}", error.message),
            None => crate::log_warn!("原生常驻：诊断入口没有应用上下文，忽略天气显示模式"),
        }
    }

    /// 切换显示模式：保留当前固定档开关，只换档位。
    fn apply_weather_mode(&mut self, instance: &str, mode: &str)
    {
        self.release_hover_expand();
        let fixed = self.session.content.as_ref().and_then(|content| content.weather_display_mode(instance)).is_some_and(|(fixed, _)| fixed);
        // 旧 `handleMode` 的顺序：尺寸先提交成功，再写模式；失败不留下新模式（固定位沿用保存值，
        // 明确选档不会替用户打开固定）。
        if self.grow_weather_bounds(instance, mode, true)
        {
            self.write_weather_mode(instance, mode, fixed);
        }
    }

    /// 固定显示模式开关：打开时锁在当前档位，关闭时回到按尺寸自动选档。
    fn toggle_weather_fixed(&mut self, instance: &str)
    {
        self.release_hover_expand();
        let (fixed, mode) = self.session.content.as_ref().and_then(|content| content.weather_display_mode(instance)).unwrap_or((false, "summary"));
        // 开启固定时只放大到当前档最小尺寸（旧 `resize=false` 分支），关闭固定不改尺寸。
        if !fixed && !self.grow_weather_bounds(instance, mode, false)
        {
            return;
        }
        self.write_weather_mode(instance, mode, !fixed);
    }

    /// 收集箱排列：混排 / 分离写回组件 state 的 `layout`（与筛选同一条 `update-component-state`）。
    fn apply_collect_layout(&mut self, instance: &str, separated: bool)
    {
        let view = self.session.content.as_ref().map_or_else(CollectView::default, |content| content.collect_view(instance));
        let next = CollectView { separated, ..view };
        if let Some(content) = self.session.content.as_mut()
        {
            content.set_collect_view(instance, next);
        }
        self.persist_collect_view(instance, next);
    }

    /// 移除格子：组件走 `RemoveComponent`、门户走 `RemoveFolderPortal`，只移除实例，不动凭据与绑定目录。
    fn remove_tile(&mut self, instance: &str)
    {
        self.release_hover_expand();
        let Some(app) = self.app.as_ref()
        else
        {
            crate::log_warn!("原生常驻：诊断入口没有应用上下文，忽略移除格子");
            return;
        };
        use tauri::Manager;
        let portal = self.s.folder_portals.iter().any(|portal| portal.id == instance);
        let command = if portal
        {
            crate::contracts::WorkspaceCommand::RemoveFolderPortal { portal_id: instance.to_string() }
        }
        else
        {
            crate::contracts::WorkspaceCommand::RemoveComponent { instance_id: instance.to_string() }
        };
        let state = app.state::<crate::backend::features::workspace::WorkspaceState>();
        match state.apply_on_monitor(None, command)
        {
            Ok(next) =>
            {
                self.pending_adopt = Some(next);
                self.focus_request = None;
            }
            Err(error) => crate::log_warn!("原生常驻：移除格子失败，格子={instance}，原因={}", error.message),
        }
    }

    /// 恢复最近删除的收集项；读盘与写盘都不在桌面消息线程。
    fn restore_latest_collect(&mut self)
    {
        let Some(app) = self.app.clone()
        else
        {
            crate::log_warn!("原生常驻：诊断入口没有应用上下文，忽略恢复最近删除");
            return;
        };
        std::thread::spawn(move || {
            use tauri::Manager;
            let settings = app.state::<crate::preferences::SettingsState>();
            match crate::backend::commands::collect::restore_collect_item(app.clone(), settings)
            {
                Ok(Some(item)) => crate::log_info!("原生常驻：已恢复收集项，条目={}", item.name),
                Ok(None) => crate::log_info!("原生常驻：没有可恢复的收集项"),
                Err(error) => crate::log_warn!("原生常驻：恢复最近删除失败：{error}"),
            }
            request_repaint();
        });
    }

    /// 排列/筛选写回组件 state：只合并 `filters`，保留 `layout`、未知字段与其他实例；
    /// 版本取当前快照值，提交走既有 `update-component-state`（不进布局历史）。
    fn persist_collect_view(&mut self, instance: &str, view: CollectView)
    {
        let Some(component) = self.s.components.iter().find(|component| component.instance_id == instance)
        else
        {
            return;
        };
        let state_version = component.state_version;
        let filters = serde_json::json!({ "text": view.filters[0], "image": view.filters[1], "media": view.filters[2], "file": view.filters[3] });
        let layout = if view.separated { "separated" } else { "mixed" };
        let mut state = component.state.clone();
        match state.as_object_mut()
        {
            Some(object) =>
            {
                object.insert("filters".to_string(), filters);
                object.insert("layout".to_string(), serde_json::json!(layout));
            }
            None => state = serde_json::json!({ "layout": layout, "filters": filters }),
        }
        let Some(app) = self.app.clone()
        else
        {
            crate::log_warn!("原生常驻：诊断入口没有应用上下文，忽略收集箱筛选写入");
            return;
        };
        use tauri::Manager;
        let workspace = app.state::<crate::backend::features::workspace::WorkspaceState>();
        match workspace.apply_on_monitor(None, crate::contracts::WorkspaceCommand::UpdateComponentState { instance_id: instance.to_string(), state_version, state })
        {
            Ok(next) => self.pending_adopt = Some(next),
            Err(error) => crate::log_warn!("原生常驻：保存收集箱筛选失败，实例={instance}，原因={}", error.message),
        }
    }

    /// 围栏标题显示方式 / 功能选项显示的提交：同一条 `SetTileAppearance`，由领域层校验（悬浮标题下拒绝改功能选项）。
    fn apply_fence_appearance(&mut self, fence_id: &str, change: crate::contracts::TileAppearanceChange)
    {
        self.release_hover_expand();
        let Some(app) = self.app.as_ref()
        else
        {
            return;
        };
        use tauri::Manager;
        let state = app.state::<crate::backend::features::workspace::WorkspaceState>();
        match state.apply_on_monitor(None, fence_appearance_command(fence_id, change))
        {
            Ok(next) =>
            {
                // 同一帧内换进新快照：标题轨道与按钮显示要立刻上屏。
                self.pending_adopt = Some(next);
                crate::log_info!("原生常驻：围栏外观已提交，围栏={fence_id}");
            }
            Err(error) => crate::log_warn!("原生常驻：提交围栏外观失败，围栏={fence_id}，原因={}", error.message),
        }
    }

    /// 围栏排序提交：选中项走同一条 `SetFenceSort` 布局事务，排序由领域层统一执行。
    fn apply_fence_sort(&mut self, fence_id: &str, mode: crate::contracts::FenceSortMode)
    {
        self.release_hover_expand();
        let Some(app) = self.app.as_ref()
        else
        {
            return;
        };
        use tauri::Manager;
        let state = app.state::<crate::backend::features::workspace::WorkspaceState>();
        match state.apply_on_monitor(None, crate::contracts::WorkspaceCommand::SetFenceSort { fence_id: fence_id.to_string(), sort_mode: mode })
        {
            Ok(next_scene) =>
            {
                // 同一帧内换进新快照：排序结果要立刻上屏，不能等下一次每秒指纹轮询。
                self.pending_adopt = Some(next_scene);
                crate::log_info!("原生常驻：围栏排序已设置，围栏={fence_id}，模式={mode:?}");
            }
            Err(error) => crate::log_warn!("原生常驻：设置围栏排序失败，围栏={fence_id}，原因={}", error.message),
        }
    }

    /// 围栏平铺/列表按钮：两种布局互切。
    fn toggle_fence_layout(&mut self, fence_id: &str)
    {
        self.release_hover_expand();
        let Some(app) = self.app.as_ref()
        else
        {
            return;
        };
        let current = self.s.fences.iter().find(|fence| fence.id == fence_id).map(|fence| fence.layout_mode).unwrap_or(crate::contracts::FenceLayoutMode::Tile);
        let next = match current
        {
            crate::contracts::FenceLayoutMode::Tile => crate::contracts::FenceLayoutMode::List,
            crate::contracts::FenceLayoutMode::List => crate::contracts::FenceLayoutMode::Tile,
        };
        use tauri::Manager;
        let state = app.state::<crate::backend::features::workspace::WorkspaceState>();
        match state.apply_on_monitor(None, crate::contracts::WorkspaceCommand::SetFenceLayout { fence_id: fence_id.to_string(), layout_mode: next })
        {
            Ok(next_scene) =>
            {
                self.pending_adopt = Some(next_scene);
                crate::log_info!("原生常驻：围栏布局已切换，围栏={fence_id}，布局={next:?}");
            }
            Err(error) => crate::log_warn!("原生常驻：切换围栏布局失败，围栏={fence_id}，原因={}", error.message),
        }
    }

    /// 格子菜单的「折叠时自动展开」选中：只写这一个外观字段，走与其它外观相同的布局事务；
    /// 悬停临时展开先还原，命令按保存的折叠偏好执行，不会把临时展开写进外观或磁盘。
    fn toggle_tile_auto_expand(&mut self, instance_id: &str)
    {
        self.release_hover_expand();
        let Some(app) = self.app.as_ref()
        else
        {
            crate::log_warn!("原生常驻：诊断入口没有应用上下文，忽略自动展开开关");
            return;
        };
        let enabled = auto_expand_enabled(&self.s, instance_id);
        let portal = portal_collapsed(&self.s, instance_id).is_some();
        use tauri::Manager;
        let state = app.state::<crate::backend::features::workspace::WorkspaceState>();
        match state.apply_on_monitor(None, tile_auto_expand_command(portal, instance_id, !enabled))
        {
            Ok(next) =>
            {
                self.pending_adopt = Some(next);
                crate::log_info!("原生常驻：折叠时自动展开已切换，格子={instance_id}，启用={}", u8::from(!enabled));
            }
            Err(error) => crate::log_warn!("原生常驻：切换折叠时自动展开失败，格子={instance_id}，原因={}", error.message),
        }
    }

    /// 切换格子折叠（收集箱标题的折叠按钮与格子菜单的「折叠 / 展开」）：与围栏折叠走同一条 `WorkspaceState` 布局事务。
    /// 门户与组件的外观不在同一张表里，命令也必须走各自的入口；诊断入口没有应用上下文时只记日志、不改任何状态。
    fn toggle_tile_collapsed(&mut self, instance_id: &str)
    {
        // 按钮给的是「当前看得见的状态」：悬停临时展开中的格子此刻是展开的，点击必须真的折叠。
        // 折叠时取消临时展开且不还原，并抑制悬停展开直到指针离开，避免点完又自己展开。
        let transiently_expanded = self.hover_expand.as_ref().is_some_and(|(id, _)| id == instance_id);
        if transiently_expanded
        {
            self.hover_expand = None;
        }
        else
        {
            self.release_hover_expand();
        }
        let Some(app) = self.app.as_ref()
        else
        {
            crate::log_warn!("原生常驻：诊断入口没有应用上下文，忽略格子折叠");
            return;
        };
        let portal = portal_collapsed(&self.s, instance_id);
        let persisted = portal.unwrap_or_else(|| self.s.tile_appearances.get(&format!("component:{instance_id}")).is_some_and(|appearance| appearance.collapsed));
        let visible_collapsed = if transiently_expanded { false } else { persisted }; // 可见状态。
        let next_collapsed = !visible_collapsed; // 点击结果：可见展开 → 折叠。
        use tauri::Manager;
        let state = app.state::<crate::backend::features::workspace::WorkspaceState>();
        match state.apply_on_monitor(None, tile_collapse_command(portal.is_some(), instance_id, next_collapsed))
        {
            Ok(next) =>
            {
                // 只有成功展开才把工作区焦点交给这个格子：折叠与提交失败都不改变焦点与置顶。
                if !next_collapsed
                {
                    self.focus_request = Some(instance_id.to_string());
                }
                else
                {
                    // 折叠成功：抑制悬停自动展开，直到指针离开这个格子。
                    self.hover_expand_suppressed = Some(instance_id.to_string());
                }
                self.pending_adopt = Some(next);
                crate::log_info!("原生常驻：格子折叠已切换，格子={instance_id}，折叠={}", u8::from(next_collapsed));
            }
            Err(error) => crate::log_warn!("原生常驻：切换格子折叠失败，格子={instance_id}，原因={}", error.message),
        }
    }
}

/// 门户实例的折叠状态；不是门户返回 `None`，由调用方回落到组件外观表。
fn portal_collapsed(s: &WorkspaceSnapshot, id: &str) -> Option<bool> { s.folder_portals.iter().find(|portal| portal.id == id).map(|portal| portal.appearance.collapsed) }

/// 「折叠时自动展开」开关命令：门户写实例外观，组件写共享外观表；只改这一个外观字段。
fn tile_auto_expand_command(portal: bool, id: &str, enabled: bool) -> crate::contracts::WorkspaceCommand
{
    let change = crate::contracts::TileAppearanceChange::AutoExpand(enabled);
    if portal
    {
        crate::contracts::WorkspaceCommand::SetFolderPortalAppearance { portal_id: id.to_string(), change }
    }
    else
    {
        crate::contracts::WorkspaceCommand::SetTileAppearance { target: crate::contracts::WorkspaceFocusTarget::Component { component_id: id.to_string() }, change }
    }
}

/// 折叠 / 展开命令：门户写实例外观（`SetFolderPortalAppearance`），组件写共享外观表。
///
/// 用错入口时门户标识会被当成组件标识校验，命令以「组件实例不存在」失败，菜单看起来「点了没反应」。
fn tile_collapse_command(portal: bool, id: &str, collapsed: bool) -> crate::contracts::WorkspaceCommand
{
    let change = crate::contracts::TileAppearanceChange::Collapsed(collapsed);
    if portal
    {
        crate::contracts::WorkspaceCommand::SetFolderPortalAppearance { portal_id: id.to_string(), change }
    }
    else
    {
        crate::contracts::WorkspaceCommand::SetTileAppearance { target: crate::contracts::WorkspaceFocusTarget::Component { component_id: id.to_string() }, change }
    }
}

/// 跟随系统时以 Windows 的客户端动画开关为准；不可查询时不强行动画。
fn system_animations_enabled() -> bool
{
    let mut enabled = windows::core::BOOL(0);
    unsafe { SystemParametersInfoW(SPI_GETCLIENTAREAANIMATION, 0, Some(std::ptr::addr_of_mut!(enabled).cast()), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).is_ok() && enabled.as_bool() }
}

/// 内容块各自的脏来源指纹：只有对应功能区变化时才重建那一块。
fn block_keys(shared: &Shared, content: Option<&crate::native_ui::render::content::Content>) -> BlockKeys
{
    let mut keys = BlockKeys::default();
    // 字号角色/字体指纹实际接入块键：设置层的标准字号与 fontOffset、字体代次都混入组件与门户块。
    // 主题层/调参层的差值变化由 SceneCache 的参数指纹整屏清空 blocks/fence_rows，命中同步重算。
    {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        shared.p.font_size.hash(&mut hasher);
        shared.p.font_family.hash(&mut hasher);
        for (key, value) in &shared.p.ui_params
        {
            if crate::native_ui::render::ui_params::is_font_offset_key(key)
            {
                key.hash(&mut hasher);
                value.to_bits().hash(&mut hasher);
            }
        }
        keys.font_generation = super::text_metrics::current_generation().raw();
        keys.font_generation.hash(&mut hasher);
        keys.typography = hasher.finish();
    }
    if let Some(content) = content
    {
        keys.clock = content.clock_key();
        for component in &shared.s.components
        {
            match component.component_id.as_str()
            {
                "official.weather" =>
                {
                    keys.weather.insert(component.instance_id.clone(), content.weather_key(&component.instance_id));
                }
                "official.collect-box" =>
                {
                    keys.collect.insert(component.instance_id.clone(), content.collect_key(&component.instance_id));
                }
                _ =>
                {}
            }
        }
        for portal in &shared.s.folder_portals
        {
            keys.portal.insert(portal.id.clone(), content.portal_key(&portal.id));
        }
    }
    keys
}

fn paint_screen(shared: &Shared, screen: &mut Screen, painter: &mut Painter, devices: &Devices, thumbs: Option<&Thumbs>) -> std::result::Result<bool, super::host::FrameFailure>
{
    let now = Instant::now();
    let now_ms = now.duration_since(shared.music_epoch).as_millis() as u64;
    let animate = if shared.p.follow_system_reduced_motion
    {
        shared.system_animated
    }
    else
    {
        shared.p.interface_animations
    };
    let animations = animate && !crate::backend::platform::windows::refresh_policy::is_paused(&screen.monitor);
    let plugin_active = shared.plugins.borrow_mut().sample_animations(&screen.monitor, now, animate);
    let refresh_music = screen.dirty || screen.music_frame_due.is_some_and(|due| due <= now);
    let mut music_active = false;
    // `--tuning`：记录当前悬停格子，浮层在帧尾读取；未激活时一次原子读即返回。
    if crate::native_ui::render::tuning::enabled()
        && let Some(id) = screen.hovered.as_deref()
        && let Some(frame) = super::workspace_scene::tile_frame(&shared.s, &shared.p, &screen.monitor, screen.desktop, id)
    {
        crate::native_ui::render::tuning::hover(&frame.id, frame.component_id.as_deref(), frame.rect, &screen.monitor);
    }
    let mut list = {
        let plugins = shared.plugins.borrow();
        // 复用音乐块时也保留已发布按钮框和原期限，只有真正重采样才清理离场实例。
        if refresh_music
        {
            screen.music_revision = screen.music_revision.wrapping_add(1);
            for (_, buttons) in screen.music_motion.values_mut()
            {
                *buttons = None;
            }
        }
        let state = &mut screen.music_motion;
        let content = shared.session.content.as_ref();
        let mut sample = |instance: &str, layout: &super::music_tile::MusicLayout, text: super::draw::Color, border: super::draw::Color| {
            let data = content.expect("有音乐内容才会调用呈现采样器");
            if !state.contains_key(instance)
            {
                state.insert(instance.to_string(), Default::default());
            }
            let (motion, last_buttons) = state.get_mut(instance).unwrap();
            let (list, buttons, active) = motion.draw(now_ms, animations, &data.music_song_key, &data.music, layout, text, border, |line, size| painter.measure_caption_width(line, size, 400).ok());
            *last_buttons = Some(buttons);
            music_active |= active;
            (list, buttons)
        };
        let mut keys = block_keys(shared, content);
        keys.music = screen.music_revision;
        keys.fence_scroll_hover.clone_from(&screen.fence_scroll_hover);
        keys.fence_scroll_pressed = screen.fence_scroll_drag.as_ref().map(|(id, _)| id.clone());
        let expanded = shared.hover_expand.as_ref().map(|(id, _)| id.as_str());
        // 手势期（缩放与移动）都把临时边界交给装配：内容按当前矩形重排/跟随位置；
        // 缩放直接呈现这帧实时重排的内容，移动的源块随后由冻结帧接手（跨屏时交给目标屏）。
        let live = screen.tile_drag.as_ref().map(|gesture| (gesture.id.as_str(), gesture.current));
        draw_with_focus_content_thumbs_plugins_selected_cached(&shared.s, &shared.p, &screen.monitor, screen.desktop, screen.session.focus.focused_id(), expanded, content, Some(&shared.titles), thumbs, plugins.frames_for(&screen.monitor), screen.session.selection.ids(), Some(&mut sample), &mut screen.scene_cache, &keys, live, screen.hover_member.as_deref(), &mut screen.motion, now)
    };
    screen.next_frame = now + FRAME_INTERVAL;
    screen.motion_due = screen.motion.next_due(now);
    if plugin_active { screen.request_motion_frame(); }
    if refresh_music || music_active
    {
        screen.music_motion.retain(|_, (_, buttons)| buttons.is_some());
        // 频谱帧间隔取设置里的「刷新帧率」：这里是原生侧唯一的节奏来源，不能写死 16ms，
        // 否则界面上的帧率设置无效，而且比设置的帧率多烧数倍 CPU。
        let spectrum_frame = Duration::from_millis(u64::from(1000 / u32::from(shared.p.music_spectrum_fps.clamp(15, 60))));
        screen.music_next_allowed = now + spectrum_frame;
        screen.music_frame_due = (animations && music_active).then_some(screen.music_next_allowed);
    }
    // 菜单不再画进桌面宿主：它由置顶弹层窗口承载（见 `menu_popup`），否则任何前台窗口都能盖住它。
    // 拖动反馈：目标围栏描边 + 指针旁的状态芯片。
    if let Some((items, (px, py), target)) = screen.drag.as_ref()
    {
        let accent = super::theme::desktop_accent(&shared.p);
        if let Some(fence_id) = target.as_deref()
            && let Some(entry) = screen.hits.entries().into_iter().find(|entry| entry.id == fence_id)
        {
            list.push(super::draw::DrawCommand::StrokeRoundRect { rect: entry.rect, radius: 6., width: 2., color: accent });
        }
        // 拖动预览：单项用它的系统图像（快捷方式也有图标），多项只给计数；
        // 旧页面靠系统拖动图，原生内部拖动没有，这里补上真实图像。
        let mut top = py + 12.;
        if items.len() == 1
            && let Some(image) = thumbs.and_then(|thumbs| thumbs.image(&items[0]))
        {
            let slot = super::draw::Rect::new(px + 12., py + 12., 48., 48.);
            list.push(super::draw::DrawCommand::Image { rect: slot, image: super::draw::ImageRef::new(image) });
            top = slot.bottom() + 4.;
        }
        let label = if items.len() > 1 { format!("拖动 {} 项", items.len()) } else { "拖动".to_string() };
        let chip = super::draw::Rect::new(px + 12., top, 96., 24.);
        list.push(super::draw::DrawCommand::FillRoundRect { rect: chip, radius: 6., color: super::draw::Color::rgba(0x1C, 0x22, 0x24, 0xE6) });
        list.push(super::draw::DrawCommand::Text { rect: super::draw::Rect::new(chip.x + 8., chip.y + 4., chip.width - 16., 16.), text: label, size: 12., weight: 400, color: super::draw::Color::rgba(0xFF, 0xFF, 0xFF, 0xFF), align: super::draw::TextAlign::Start, max_lines: 1 });
    }
    // 格子手势预览：虚线框标出释放后的实际边界，原格子不动（避免内容重排版闪烁）。
    // 冻结内容与源块摘除都读共享槽位：跨屏时目标屏没有 `tile_drag`，也必须画同一份内容。
    let cross = shared.cross_preview.as_ref().filter(|(monitor, _)| *monitor == screen.monitor).map(|(_, bounds)| *bounds);
    let preview_bounds = frozen_bounds(screen.tile_drag.as_ref(), cross.as_ref());
    // 移动交给冻结帧：同屏/跨屏源块都摘掉，只留一份内容（缩放不摘，保留实时重排的块）。
    hide_source_for_frozen(&mut list, screen.tile_drag.as_ref());
    if let Some((frozen, bounds)) = shared.frozen.as_ref().zip(preview_bounds)
    {
        // 冻结帧：把抓取瞬间那一份按位移平移后叠上去。这是「已呈现的指令重放」，
        // 不是像素拷贝：文字按原字符串重新栅格化，图片仍用同一份像素 `Arc`。
        // 同一份 DIP 内容在目标屏按目标 DPI 光栅化，逻辑尺寸与抓取点由 `cross_monitor_bounds` 保持。
        let dx = (bounds.left - frozen.start.left) as f32;
        let dy = (bounds.top - frozen.start.top) as f32;
        list.append(&frozen.block.translated(dx, dy));
    }
    if let Some(bounds) = preview_bounds
    {
        let accent = super::theme::desktop_accent(&shared.p);
        let rect = super::draw::Rect::new(bounds.left as f32, bounds.top as f32, bounds.width as f32, bounds.height as f32);
        list.push(super::draw::DrawCommand::StrokeRoundRect { rect, width: 2., radius: 6., color: accent });
    }
    // 框选矩形：叠在场景之上，随拖动更新。
    if let Some(((sx, sy), (cx, cy), _)) = screen.session.marquee
        && ((cx - sx).abs() >= 4.0 || (cy - sy).abs() >= 4.0)
    {
        let accent = super::theme::desktop_accent(&shared.p);
        let rect = super::draw::Rect::new(sx.min(cx), sy.min(cy), (cx - sx).abs(), (cy - sy).abs());
        list.push(super::draw::DrawCommand::FillRoundRect { rect, radius: 2., color: accent.with_alpha(0.12) });
        list.push(super::draw::DrawCommand::StrokeRoundRect { rect, radius: 2., width: 1., color: accent });
    }
    // `--tuning` 浮层：只画指令、不参与命中；未激活时零成本。
    if crate::native_ui::render::tuning::enabled()
    {
        crate::native_ui::render::tuning::append_overlay(&mut list, screen.desktop, &shared.p, &screen.monitor, &screen.scene_cache.params());
    }
    // 增量：与上一帧比差异包围盒；完全相同时不重绘，变化只画脏区。
    let assembled = now.elapsed();
    let mut regions = 0;
    let mut area = 0.;
    let mut submit = Duration::ZERO;
    let submitted = screen.frames.flush_regions(screen.desktop, list, screen.work_dip, |list, region| {
        let dirty = region.unwrap_or(std::slice::from_ref(&screen.work_dip));
        regions = dirty.len();
        area = dirty.iter().map(|rect| rect.width * rect.height).sum::<f32>();
        let begin = Instant::now();
        let result = screen.host.submit_regions(screen.desktop, painter, devices, list, region);
        submit = begin.elapsed();
        result
    })?;
    if super::layer_trace::enabled()
    {
        super::layer_trace::record("desktop_frame", serde_json::json!({
            "monitor": screen.monitor, "rebuilt": screen.scene_cache.rebuilt,
            "regions": regions, "area_dip2": area, "assemble_us": assembled.as_micros(),
            "submit_us": submit.as_micros(), "submitted": submitted.is_some(),
        }));
    }
    if submitted.is_some()
    {
        screen.paints += 1;
    }
    // 即使两行像素相同，实际记录身份也可能变化。发布本次布局而非依赖像素脏区。
    let content = shared.session.content.as_ref();
    let keys: Vec<_> = shared
        .s
        .components
        .iter()
        .filter(|c| c.component_id == "official.collect-box")
        .filter_map(|c| {
            let id = &c.instance_id;
            let area = component_content_box(&shared.s, &shared.p, &screen.monitor, screen.desktop, id)?;
            Some((id.clone(), content?.collect_bands(area).0, content?.collect_key(id)))
        })
        .collect();
    if keys != screen.collect_drop_keys
    {
        let rows = keys
            .iter()
            .map(|(id, area, _)| {
                let content = content.expect("收集块来自当前内容");
                let visible = content.collect_layout_for(*area, id).into_iter().filter_map(|(i, r)| Some(crate::contracts::HitRegion { id: content.collect_name(i)?.into(), kind: "collect-row".into(), left: r.x.into(), top: r.y.into(), width: r.width.into(), height: r.height.into(), priority: 0, target_path: None })).collect();
                (id.clone(), visible)
            })
            .collect();
        if let Ok(mut scene) = screen.drop_scene.lock()
        {
            scene.collect_rows = rows;
            screen.collect_drop_keys = keys;
        }
    }
    screen.dirty = false;
    Ok(submitted.is_some())
}

/// 鼠标捕获被系统/其它窗口改派时的处置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CaptureAction
{
    /// 手势仍在进行且捕获仍属于本窗口：直接继续，不重复 `SetCapture`。
    Keep,
    /// 手势仍在进行但捕获已被抢走：尝试抢回后再继续。
    Recapture,
    /// 左键已松开或没有未结束的手势：按取消收尾并清空按压态。
    Clean,
}

/// 捕获改派策略：拖动、缩放、框选与滚动条靠鼠标捕获连续收到移动。
///
/// Explorer 桌面与预览窗会在拖动中反复 `SetCapture`，系统因此重复投递 `WM_CAPTURECHANGED`；
/// 左键仍按下且手势未结束时不能当取消，只有松键或已无手势才落位清理。
fn capture_change_action(left_down: bool, tracked: bool, still_ours: bool) -> CaptureAction
{
    if !left_down || !tracked
    {
        return CaptureAction::Clean;
    }
    if still_ours { CaptureAction::Keep } else { CaptureAction::Recapture }
}

/// 正式宿主扩展样式：隐藏创建、不进任务栏、不走重定向位图；不能带 `WS_EX_NOACTIVATE`，
/// 否则系统不会把显式点击的键盘焦点交给该顶层窗口。
fn resident_host_ex_style() -> windows::Win32::UI::WindowsAndMessaging::WINDOW_EX_STYLE { WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP }

/// 当前前台是否属于本桌面宿主的显式键盘会话：真实宿主或仍存在的同线程代理都算，空句柄与外部窗口不算。
fn foreground_belongs_to_host_activation(foreground: HWND, host: HWND, activation_proxy: HWND) -> bool { !foreground.0.is_null() && (foreground == host || (!activation_proxy.0.is_null() && foreground == activation_proxy)) }

/// 显式交接优先把隐藏代理同时作为系统前台与键盘焦点；代理不可用时才回退真实宿主。
fn keyboard_focus_target(hwnd: HWND, activation_proxy: HWND) -> HWND { if activation_proxy.0.is_null() { hwnd } else { activation_proxy } }

/// 显式点击/菜单操作时让隐藏代理同时持有系统前台与键盘焦点。
///
/// 直接 `SetForegroundWindow(host)` 会把透明宿主抬到普通窗口顶部；即使只对已在前台的代理调用 `SetFocus(host)`，
/// 系统也会把真实宿主设为前台并再次抬层（真机轨迹 seq1638 到 seq1639）。因此代理同时承接键盘焦点，再将其窗口过程的键盘消息同步转给宿主，
/// 绝不再激活宿主；代理失效时才回退旧宿主路径，并由调用方重锚或登记待重锚。
fn ensure_host_keyboard_focus(hwnd: HWND, activation_proxy: HWND) -> bool
{
    unsafe {
        let traced = layer_trace::enabled();
        let foreground_before = GetForegroundWindow();
        let proxy_usable = !activation_proxy.0.is_null() && IsWindow(Some(activation_proxy)).as_bool();
        let usable_proxy = if proxy_usable { activation_proxy } else { HWND::default() };
        let focus_target = keyboard_focus_target(hwnd, usable_proxy);
        let belongs_to_our_activation = |value: HWND| foreground_belongs_to_host_activation(value, hwnd, usable_proxy);
        if traced
        {
            layer_trace::record("focus_request", serde_json::json!({ "host": layer_trace::window_info(hwnd), "activation_proxy": layer_trace::window_info(activation_proxy), "focus_target": layer_trace::window_info(focus_target), "foreground": layer_trace::window_info(foreground_before) }));
        }
        let mut set_foreground_attempted = false;
        let mut foreground_allowed = None;
        if foreground_before != focus_target
        {
            set_foreground_attempted = true;
            if !SetForegroundWindow(focus_target).as_bool()
            {
                foreground_allowed = Some(false);
                crate::log_warn!("原生常驻：显式操作请求前台未获系统立即允许，仍读取实际前台复核");
            }
            else
            {
                foreground_allowed = Some(true);
            }
        }
        let set_focus_attempted = GetFocus() != focus_target;
        if set_focus_attempted && let Err(error) = SetFocus(Some(focus_target))
        {
            crate::log_warn!("原生常驻：显式操作请求键盘焦点失败：{error}");
        }
        let foreground = GetForegroundWindow();
        let focused_window = GetFocus();
        let focused = focused_window == focus_target;
        let foreground_matches = foreground == focus_target;
        let foreground_is_our_activation = belongs_to_our_activation(foreground);
        if traced
        {
            layer_trace::record(
                "focus_result",
                serde_json::json!({
                    "host": layer_trace::window_info(hwnd),
                    "foreground": layer_trace::window_info(foreground),
                    "activation_proxy": layer_trace::window_info(activation_proxy),
                    "focus_target": layer_trace::window_info(focus_target),
                    "focus_window": layer_trace::window_info(focused_window),
                    "foreground_match": foreground_matches,
                    "foreground_is_our_activation": foreground_is_our_activation,
                    "foreground_is_proxy": foreground == activation_proxy,
                    "foreground_is_host": foreground == hwnd,
                    "focus_match": focused,
                    "set_foreground_attempted": set_foreground_attempted,
                    "foreground_allowed": foreground_allowed,
                    "set_focus_attempted": set_focus_attempted,
                }),
            );
        }
        if !foreground_matches || !focused
        {
            crate::log_warn!("原生常驻：宿主未取得键盘焦点：foreground_match={foreground_matches}，focus_match={focused}");
            false
        }
        else
        {
            true
        }
    }
}

/// 显式指针交接后若宿主仍在普通带（例如代理不可用回退旧宿主，或其它系统操作改变了层级），重新锚到桌面壳上方、
/// 全部普通工作窗口下方。代理可用时宿主原本就在普通带底部，锚定保持不动。显示桌面临时 Topmost 态或仍抬高的壳由层级管理器协调，
/// 此处不拆组；若暂不锚定或移动后的邻居校验失败，把普通带标为待重锚，由下一轮整组协调纠正而不假定位置正确。
fn focus_host_for_pointer(hwnd: HWND, shell: ShellDesktopState, show_desktop_layer: &mut ShowDesktopLayer) -> bool
{
    let activation_proxy = show_desktop_layer.prepare_focus_proxy(hwnd);
    let focused = ensure_host_keyboard_focus(hwnd, activation_proxy);
    let topmost = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0 != 0;
    if topmost
    {
        show_desktop_layer.trace_snapshot("focus_layer_branch", &[hwnd], shell, serde_json::json!({ "branch": "topmost", "focused": focused }));
        return focused;
    }
    let shell_root = unsafe { GetAncestor(HWND(shell.explorer_host as *mut _), GA_ROOT) };
    let shell_raised = !shell_root.0.is_null() && unsafe { GetWindowLongPtrW(shell_root, GWL_EXSTYLE) } as u32 & WS_EX_TOPMOST.0 != 0;
    if shell_raised
    {
        show_desktop_layer.request_normal_reanchor();
        show_desktop_layer.trace_snapshot("reanchor_requested", &[hwnd], shell, serde_json::json!({ "source": "focus_host_for_pointer", "reason": "shell_raised", "focused": focused }));
        return focused;
    }
    show_desktop_layer.trace_snapshot("reanchor_before", &[hwnd], shell, serde_json::json!({ "source": "focus_host_for_pointer", "focused": focused }));
    let anchored = anchor_layer_above_shell(hwnd, shell);
    if anchored.is_ok()
    {
        show_desktop_layer.trace_snapshot("reanchor_after", &[hwnd], shell, serde_json::json!({ "source": "focus_host_for_pointer", "focused": focused, "ok": true }));
    }
    match anchored
    {
        Ok(()) => focused,
        Err(error) =>
        {
            show_desktop_layer.request_normal_reanchor();
            show_desktop_layer.trace_snapshot("reanchor_failed", &[hwnd], shell, serde_json::json!({ "source": "focus_host_for_pointer", "focused": focused, "error": &error }));
            crate::log_warn!("原生常驻：显式指针取得焦点后恢复普通窗口下方的桌面层级失败：{error}");
            false
        }
    }
}

/// 右键菜单不激活弹层，显式右键先把键盘交给对应宿主并维持普通带，系统菜单随后仍由 Shell 取得自己的前台。
fn focus_context_menu_host(hwnd: HWND, last_foreground: &mut HWND, shell: ShellDesktopState, show_desktop_layer: &mut ShowDesktopLayer)
{
    let _ = focus_host_for_pointer(hwnd, shell, show_desktop_layer);
    *last_foreground = unsafe { GetForegroundWindow() };
}

/// 只用菜单所属屏的真实失焦关闭会话；迟到消息可能已被新一次焦点交接覆盖。
fn menu_host_lost_focus(owner: Option<&str>, source: &str, hwnd: HWND, current_focus: HWND) -> bool { owner.is_none_or(|owner| owner == source) && current_focus != hwnd }

/// 宿主附着在 Explorer 子层，前台查询返回的可能是宿主的根窗而不是 HWND 本身。
fn foreground_matches_desktop_root(foreground: HWND, host_root: HWND) -> bool { !host_root.0.is_null() && foreground == host_root }

/// 某屏收到失活：清焦点、悬停/按下底色与拖动捕获；非所属屏不关闭活动菜单。
fn deactivate(shared: &mut Shared, screen: &mut Screen, close_menu: bool)
{
    // 左键仍按下：拖动/缩放/框选/滚动条归鼠标捕获（按下时 `SetCapture`），焦点被系统收回时要继续，
    // 只在松键（`WM_LBUTTONUP`）收尾；否则按住移动的整条链路会在第一帧静默失效。
    let held = unsafe { GetAsyncKeyState(0x01) } < 0; // 鼠标按键读全局键态：失活时本线程队列可能收不到别处的松键。
    screen.session.focus.set(None);
    if let (Some((instance, _)), Some(content)) = (screen.hovered_control.take(), shared.session.content.as_ref())
    {
        content.set_hover(&instance, None);
    }
    if held
    {
        // 按住左键时失活可能来自「点到了别的应用」：菜单必须跟着关，否则会一直挂着。
        // 拖动/缩放等捕获链路仍继续，等松键再收尾，所以只关菜单、不提前返回清理。
        if close_menu
        {
            shared.close_menu();
        }
        shared.refresh_hits(screen);
        screen.dirty = true;
        return;
    }
    if let (Some((instance, _)), Some(content)) = (screen.session.pressed_control.take(), shared.session.content.as_ref())
    {
        content.set_pressed(&instance, None);
    }
    screen.session.scroll_drag = None;
    screen.fence_scroll_drag = None;
    screen.fence_scroll_hover = None;
    // 拖动与按压随失活一起取消，避免松手事件丢失后卡在拖动态。
    if screen.drag.take().is_some()
    {
        let _ = unsafe { ReleaseCapture() };
    }
    screen.session.press = None;
    screen.tile_press = None;
    screen.tile_drag = None;
    screen.session.marquee = None;
    if close_menu
    {
        shared.dismiss_transients();
    }
    else
    {
        shared.hover.hide();
        if let Some(preview) = shared.preview.as_mut()
        {
            preview.hide();
        }
    }
    let _ = unsafe { ReleaseCapture() };
    shared.refresh_hits(screen);
    screen.dirty = true;
}

/// 把最小可用信息交给读屏：窗口名称更新，UIA 客户端在听时再播报一条通知。
/// 本轮只补「窗口名 + 选择/焦点摘要」，逐格子逐项目的完整 UIA 树不在范围内。
fn announce_desktop(hwnd: HWND, text: &str)
{
    unsafe {
        let _ = SetWindowTextW(hwnd, &HSTRING::from(text));
        if UiaClientsAreListening().as_bool()
            && let Ok(provider) = UiaHostProviderFromHwnd(hwnd)
        {
            let _ = UiaRaiseNotificationEvent(&provider, NotificationKind_Other, NotificationProcessing_CurrentThenMostRecent, &BSTR::from(text), &BSTR::from("desktop-tools.desktop"));
        }
    }
}

/// Delete 键的删除请求：只删当前选择集合；没有选择时不猜焦点格子。
fn delete_request(key: u16, selection: &[String]) -> Option<Vec<String>> { (key == 0x2E && !selection.is_empty()).then(|| selection.to_vec()) }

/// 系统按键规范：只有不带 Alt 的 `Shift+F10` 从 `WM_SYSKEYDOWN` 转成与 `VK_APPS` 相同的 `WM_KEYDOWN`；
/// 单按 F10 或 Alt 组合保持系统原路，不能顺手把它们解释成桌面焦点导航。
fn normalized_system_key_message(msg: u32, key: u16, shift_down: bool, alt_down: bool) -> Option<u32> { (msg == WM_SYSKEYDOWN && key == 0x79 && shift_down && !alt_down).then_some(WM_KEYDOWN) }

/// 键盘语义菜单请求：`VK_APPS` 或 `Shift+F10` 只作用于当前高层焦点桌面项目。
///
/// 菜单锚在焦点项可见矩形的中心；焦点项若已在多选集合里保留整组选择，否则只指向该焦点项。
/// 没有焦点、焦点是容器/组件或按住产生的自动重复都不凭空替别的项目开菜单。返回的目标和点是
/// 后续 Shell 菜单线程的纯输入，可在不创建真实菜单的定向测试里核对。
fn keyboard_context_menu_request(key: u16, lp: isize, shift_down: bool, hits: &HitScene, focused: Option<&str>, selection: &[String]) -> Option<(crate::contracts::WorkspaceContextMenuTarget, (f32, f32))>
{
    if lp & (1 << 30) != 0 || (key != 0x5D && !(key == 0x79 && shift_down))
    {
        return None;
    }
    let focused = focused?;
    let entry = hits.entries().into_iter().find(|entry| entry.id == focused)?;
    if entry.kind != TargetKind::Item
    {
        return None;
    }
    let rect = entry.visible()?;
    let ids = if !selection.is_empty() && selection.iter().any(|id| id == focused)
    {
        selection.to_vec()
    }
    else
    {
        vec![focused.to_string()]
    };
    Some((crate::contracts::WorkspaceContextMenuTarget::Items { item_ids: ids }, (rect.x + rect.width / 2., rect.y + rect.height / 2.)))
}

/// 删除已选顶层项目后，焦点交给原阅读顺序里下一项仍存活的焦点目标（末尾回环）。
/// 焦点在围栏等容器而删除的是其成员时，容器本身仍存活，保持焦点不动。
fn next_focus_after_delete(scene: &HitScene, focused: Option<&str>, deleted: &[String]) -> Option<String>
{
    let focused = focused?;
    if !deleted.iter().any(|id| id == focused)
    {
        return Some(focused.to_string());
    }
    let order = scene.focus_candidates();
    let start = order.iter().position(|entry| entry.id == focused)?;
    for step in 1..=order.len()
    {
        let entry = order[(start + step) % order.len()];
        if !deleted.iter().any(|id| id == &entry.id)
        {
            return Some(entry.id.clone());
        }
    }
    None
}

/// 焦点身份的读屏名称：围栏用标题、门户用根目录名、组件用组件编号，桌面项目用文件名。
fn focus_label(s: &WorkspaceSnapshot, id: &str) -> String
{
    if let Some(fence) = s.fences.iter().find(|fence| fence.id == id)
    {
        return fence.title.clone();
    }
    if let Some(portal) = s.folder_portals.iter().find(|portal| portal.id == id)
    {
        return reference_label(&portal.root_path);
    }
    if let Some(component) = s.components.iter().find(|component| component.instance_id == id)
    {
        return component.component_id.clone();
    }
    reference_label(id)
}

/// Tauri 托管入口：在独立线程运行常驻桌面并接管真实桌面，注入应用句柄供编辑窗与命令层使用。
/// guardian 在退出、失败与崩溃时恢复 Explorer。
pub fn spawn_native_desktop(app: tauri::AppHandle)
{
    std::thread::spawn(move || {
        // `--tuning` 只在 debug 构建生效：先读覆盖文件，再启动常驻循环。
        crate::native_ui::render::tuning::initialize_from_args();
        // 常驻线程只在这里初始化一次 Shell OLE 公寓：Shell PIDL 解析、打开动词与拖放源都需要它；
        // 线程退出前配对释放，拓扑重建仍在同一线程内复用这一份公寓。
        if let Err(error) = crate::backend::platform::windows::initialize_shell_apartment()
        {
            crate::log_warn!("原生桌面：Shell apartment 初始化失败：{error}");
        }
        // 把应用事件接到常驻循环：工作区/插件/设置变化重建场景，应用快照变化只重绘。
        {
            use tauri::Listener;
            // 每个通知只声明它真正改变的内容类别：别的功能块不会跟着重读。
            for (event, kinds) in [
                // 工作区变化可能创建/移除/换绑门户，门户也要重读（深目录由会话状态保留）。
                (crate::contracts::WORKSPACE_SNAPSHOT_CHANGED_EVENT, crate::native_ui::render::content::RELOAD_SCENE | crate::native_ui::render::content::RELOAD_WEATHER | crate::native_ui::render::content::RELOAD_PORTAL),
                (crate::contracts::COMPONENT_RUNTIME_SNAPSHOT_CHANGED_EVENT, crate::native_ui::render::content::RELOAD_SCENE | crate::native_ui::render::content::RELOAD_WEATHER),
                (crate::contracts::PLUGIN_SETTINGS_CHANGED_EVENT, crate::native_ui::render::content::RELOAD_SCENE),
                // 收集项保存/删除只换收集列表，不重读天气与门户目录。
                ("collect-items-changed", crate::native_ui::render::content::RELOAD_COLLECT),
                // 天气**数据**到达不再走这里：权威 payload 由 `weather_forecast` 直接投给两个原生呈现位，
                // 这个广播只保留给其他（非原生）消费者，本机不再二次全量读盘。
                // 配置变化仍要重读：来源/城市绑定变了，天气内容必须按新绑定重建。
                ("weather-configuration-changed", crate::native_ui::render::content::RELOAD_WEATHER | crate::native_ui::render::content::RELOAD_SCENE),
                // 门户目录内容变化只重读门户会话。
                ("folder-portal-changed", crate::native_ui::render::content::RELOAD_PORTAL),
            ]
            {
                let _ = app.listen(event, move |_| request_reload_kinds(kinds));
            }
            // 桌面项目快照变化：事件只当通知，事实取内存里的权威快照（不解析客户端可伪造的载荷），
            // 交给单线程后台准备；绘制泵既不枚举也不解码。场景重载由随后的工作区快照事件按类别触发，
            // 这里不再抢先请求一次全类别内容重读，否则参考事实的旧场景重载会占住在途槽，拖慢新文件上屏。
            start_facts_worker();
            let facts_app = app.clone();
            let _ = app.listen(crate::contracts::DESKTOP_ITEM_SNAPSHOT_CHANGED_EVENT, move |_| {
                use tauri::Manager;
                let Ok(snapshot) = facts_app.state::<crate::backend::platform::shell::DesktopItemState>().snapshot()
                else
                {
                    return;
                };
                FACTS_LATEST.store(snapshot.revision, Ordering::SeqCst);
                *FACTS_QUEUE.lock().unwrap_or_else(|error| error.into_inner()) = Some((snapshot.revision, snapshot.items));
                FACTS_WAKE.notify_one();
            });
            let settings_app = app.clone();
            app.listen("preferences-changed", move |_| {
                use tauri::Manager;
                // 广播是通知，不信任客户端载荷或迟到的旧值；此处只取内存里的已保存偏好，不读盘。
                let mut pending = PENDING_PREFERENCES.lock().unwrap_or_else(|e| e.into_inner());
                if let Ok(p) = settings_app.state::<crate::preferences::SettingsState>().preferences()
                {
                    *pending = Some(p);
                    wake_pump();
                }
            });
            let _ = app.listen(crate::contracts::APPLICATION_SNAPSHOT_CHANGED_EVENT, |_| request_repaint());
            let _ = app.listen("desktop-refresh-policy-changed", |_| wake_pump());
            let _ = app.listen("windows-accent-color-changed", |_| {
                // 系统强调色不写偏好：原生缓存已由 monitor 更新，这里只让场景块和预览窗重新取色。
                ACCENT_CHANGED.store(true, Ordering::SeqCst);
                request_repaint();
            });
        }
        match run_with_retries(3, Duration::from_millis(400), || run_resident_managed(Some(app.clone())))
        {
            Ok(report) => crate::log_info!("原生桌面：运行结束 {}", report),
            Err(error) => crate::log_warn!("原生桌面：运行失败（已重试到上限）：{error}"),
        }
        crate::backend::platform::windows::uninitialize_shell_apartment();
    });
}

/// 诊断入口：不带 Tauri 上下文运行常驻桌面。
pub fn run_resident() -> Result<serde_json::Value>
{
    // 诊断入口同样支持 `--tuning`：手工验证不必走完整 Tauri 启动。
    crate::native_ui::render::tuning::initialize_from_args();
    // 诊断入口自己创建一个线程：与 `spawn_native_desktop` 一样，本线程开一次 Shell OLE 公寓，
    // 运行结束配对释放；拓扑重建复用这同一线程，不在重建循环里重复初始化。
    let _ = crate::backend::platform::windows::initialize_shell_apartment();
    let result = run_resident_managed(None);
    crate::backend::platform::windows::uninitialize_shell_apartment();
    result
}

/// 启动重试：最多 `attempts` 次、每次失败隔 `interval` 再试；任一成功立即返回，全失败给最后一次错误。
///
/// 只用于整组常驻的**启动**（guardian 握手未就绪、附着 Explorer 失败、首帧失败等一次性失败）；
/// 每次失败已由 `run_resident_once` 的 Drop 链回滚窗口/接管/guardian。显示环境变化的重建仍由
/// `run_resident_restarts` 自己的计数收敛，两次循环不叠加，不会变成无限重试。
fn run_with_retries<T>(attempts: u32, interval: Duration, mut run: impl FnMut() -> Result<T>) -> Result<T>
{
    let attempts = attempts.max(1);
    let mut last = None;
    for attempt in 1..=attempts
    {
        match run()
        {
            Ok(value) => return Ok(value),
            Err(error) =>
            {
                crate::log_warn!("原生桌面：启动失败，第 {attempt}/{attempts} 次：{error}");
                last = Some(error);
            }
        }
        if attempt < attempts
        {
            thread::sleep(interval);
        }
    }
    Err(last.expect("至少尝试一次"))
}

/// 外层入口：显示器拓扑/DPI 变化时整组重建（上限 8 次，防止驱动反复抖动时无限重建）。
///
/// Shell OLE 公寓由线程入口（[`spawn_native_desktop`] / [`run_resident`]）初始化并配对释放，
/// 本层及以下只复用同一线程的公寓，避免每次拓扑重建重复 `OleInitialize` 放大引用计数。
fn run_resident_managed(app: Option<tauri::AppHandle>) -> Result<serde_json::Value>
{
    PUMP_THREAD.store(unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }, Ordering::Release);
    let _pump = PumpGuard;
    run_resident_restarts(app)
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
        let report = match run_resident_once(app.clone())
        {
            // 本代守卫已恢复 Explorer 并释放 HWND/设备，再走原有的有限次重建。
            Err(error) if super::presentation::device_loss::device_lost(&error) && restarts < 8 =>
            {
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
    // 正式窗口（含显示器重建）复用启动时已加载的状态；只有独立诊断入口没有应用状态。
    let (s, p) = if let Some(handle) = &app
    {
        use tauri::Manager;
        (handle.state::<crate::backend::features::workspace::WorkspaceState>().snapshot().map_err(|e| Error::new(E_FAIL, e.message))?, handle.state::<crate::preferences::SettingsState>().preferences().map_err(|e| Error::new(E_FAIL, e))?)
    }
    else
    {
        read_scene()?
    };
    // 场景计数：用来区分「桌面图标网格是 Explorer 画的」还是「我们自己把同一批引用画了两次」。
    crate::log_info!("原生常驻：场景 未归类={}，围栏={}，成员合计={}，组件={}，门户={}", s.unclassified_items.len(), s.fences.len(), s.fences.iter().map(|f| f.members.len()).sum::<usize>(), s.components.len(), s.folder_portals.len());
    let monitors = crate::backend::platform::windows::enumerate_desktop_monitors().map_err(|error| Error::new(windows::Win32::Foundation::E_FAIL, error))?;
    if monitors.is_empty()
    {
        return Err(Error::new(windows::Win32::Foundation::E_FAIL, "没有可用显示器"));
    }
    let plugins = std::cell::RefCell::new(PluginStage::load(&s, &p, None));
    let content = config_dir().ok().map(|directory| {
        use tauri::Manager;
        let images = app.as_ref().and_then(|handle| handle.try_state::<crate::backend::platform::shell::DesktopItemState>());
        Content::read_with_images(&directory, &s, &p, images.as_ref().map(|state| &state.images))
    });
    // 真实图标/缩略图：OLE 公寓由外层一次性初始化（拓扑重建不会重复增加引用计数）。
    let mut thumbs = match Thumbs::load_facts()
    {
        // `start` 失败会让所有图标静默退化成通用占位：这里必须留日志，否则现象是「门户全是白纸」而现场零痕迹。
        Ok(facts) => match Thumbs::start(facts)
        {
            Ok(thumbs) => Some(thumbs),
            Err(error) =>
            {
                crate::log_warn!("原生常驻：启动图标提取失败，先画占位：{error}");
                None
            }
        },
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
    painter.apply_theme_font(app.as_ref(), &p)?;
    let mut screens: Vec<Screen> = Vec::with_capacity(monitors.len());
    // 接管守卫声明在 screens 之后：Drop 时先恢复 Explorer，再销毁窗口。
    let mut takeover_guard = NativeTakeover::open(app.clone())?;
    for m in monitors.iter()
    {
        let dpi = DpiScale::new(m.dpi);
        let work = PixelRect::from_xywh(m.work_x, m.work_y, m.work_width as i32, m.work_height as i32);
        let desktop = HostGeometry::for_work_area(work, dpi);
        // 隐藏创建、不进任务栏；不设 WS_EX_NOACTIVATE，用户显式点击桌面项时系统才会激活宿主并派发键盘。
        // 初始显示仍用 SW_SHOWNOACTIVATE，启动、拓扑重建与壁纸刷新本身不抢前台焦点。
        let ex_style = resident_host_ex_style();
        let hwnd = unsafe { CreateWindowExW(ex_style, class, w!("Desktop Tools 原生桌面"), WS_POPUP, work.left, work.top, work.width(), work.height(), None, None, Some(instance), None) }?;
        // 建窗成功即纳入守卫：后续任一步失败都会销毁它，入表后交 Screen 再解除。
        // 独立顶层应用层：不 SetParent 到 Explorer，不改 WS_CHILD；先在隐藏态完成 DirectComposition 绑定，显示后统一锚定 Z 序。
        let pending = PendingWindow(hwnd);
        let host = SurfaceHost::attach(hwnd, desktop, &devices.composition)?;
        let empty_hits = HitScene::new(Vec::new(), None);
        screens.push(Screen {
            hwnd,
            monitor: m.id.clone(),
            desktop,
            dpi,
            session: SurfaceSession::default(),
            hits: empty_hits,
            hit_inputs: None,
            hovered: None,
            work_dip: crate::native_ui::render::draw::Rect::new(0., 0., desktop.dip_size().0, desktop.dip_size().1),
            work_offset: (work.left, work.top),
            music_motion: Default::default(),
            motion: Default::default(),
            motion_due: None,
            music_revision: 0,
            music_frame_due: None,
            music_next_allowed: Instant::now(),
            hovered_control: None,
            portal_hover: None,
            portal_dirs: 0,
            collect_hover: None,
            scene_cache: SceneCache::default(),
            drag: None,
            tile_press: None,
            collect_press: None,
            tile_drag: None,
            hover_zone: None,
            hover_member: None,
            fence_scroll_hover: None,
            fence_scroll_drag: None,
            drop_scene: std::sync::Arc::new(std::sync::Mutex::new(Default::default())),
            collect_drop_keys: Vec::new(),
            drop_scroll_origin: None,
            drop_scroll_due: None,
            drop_dwell: Default::default(),
            drop_feedback: None,
            drop_target: None,
            host,
            paints: 0,
            dirty: true,
            next_frame: Instant::now(),
            resume_pending: false,
            frames: Default::default(),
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
                let draw = screen.host.fence_feedback(&devices, screen.dpi, super::theme::desktop_accent(&p));
                let feedback = std::rc::Rc::new(move |frame| {
                    if let Err(error) = draw(frame)
                    {
                        crate::log_warn!("围栏拖放预览绘制失败：{error}");
                    }
                });
                screen.drop_feedback = Some(feedback.clone());
                match crate::backend::platform::windows::native_drop::install(hwnd, app.clone(), scene, move |frame| feedback(frame))
                {
                    Ok(target) => screen.drop_target = Some(target),
                    Err(error) => crate::log_warn!("原生常驻：注册外部投放失败：{error}"),
                }
            }
        }
    }
    let mut shared = shared_state(s, p, content, plugins, app);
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
    for (_index, screen) in screens.iter_mut().enumerate()
    {
        paint_screen(&shared, screen, &mut painter, &devices, thumbs.as_ref())?;
        shared.paints += 1;
    }
    // 独立应用层显示并复核可见性，随后锚定在 Explorer 桌面壳正上方、普通窗口下方。
    for screen in screens.iter()
    {
        unsafe {
            let _ = ShowWindow(screen.hwnd, SW_SHOWNOACTIVATE);
        }
        if !unsafe { IsWindowVisible(screen.hwnd) }.as_bool()
        {
            return Err(Error::new(E_FAIL, format!("常驻桌面：窗口显示失败，显示器={}", screen.monitor)));
        }
        anchor_layer_above_shell(screen.hwnd, takeover_guard.shell).map_err(|error| Error::new(E_FAIL, format!("常驻桌面：锚定独立应用层失败，显示器={}：{error}", screen.monitor)))?;
    }
    takeover_guard.commit()?;
    // 运行期 Explorer 桌面层拓扑监听：独立应用层不挂进 Shell，只监听桌面壳重建/迁移并重新锚定或整组重建。
    // 系统壁纸、幻灯片和动态壁纸由 Explorer/系统自行更新，本进程不监听、不触发、不重合成壁纸层。
    let _topology_watch = match topology_watch::TopologyWatch::start()
    {
        Ok(watch) => Some(watch),
        Err(error) =>
        {
            crate::log_warn!("原生常驻：启动桌面拓扑监听失败：{error}");
            None
        }
    };
    // 显示桌面（Win+D）层级维护：隐藏哨兵与辅助窗口只服务本进程独立应用层，不注入 Explorer、不碰壁纸。
    let mut show_desktop_layer = ShowDesktopLayer::new().map_err(|error| Error::new(E_FAIL, format!("常驻桌面：初始化显示桌面层级维护失败：{error}")))?;
    let layer_hwnds: Vec<HWND> = screens.iter().map(|screen| screen.hwnd).collect();
    // 首次隐藏桌面图标后重建一次接管可见性；此后只有 Explorer 又显示图标时才再做，壁纸切换完全不触发。
    recompose_desktop_layer(&screens, takeover_guard.shell);
    let start = Instant::now();
    // 前台窗口轮询：本窗口不抢激活，收不到可靠的失活消息；靠前台身份变化清理残留输入态。
    let mut last_foreground = unsafe { GetForegroundWindow() };
    let mut foreground_checked = start;
    let limit = resident_limit();
    let mut preview_anchor = None;
    let mut last_clock = Instant::now();
    // 调参覆盖版本：文件保存或滚轮调整后清逐块缓存并重绘（未激活时恒为 0、不进分支）。
    let mut tuning_revision = crate::native_ui::render::tuning::revision();
    // 指纹计时的临时标记：读取与比较分开计时，才能区分「磁盘卡」和「重建场景卡」。
    // 场景/内容重载走后台线程，桌面线程只取结果，不再被 Shell 枚举或读盘阻塞。
    let (reload_tx, reload_rx) = std::sync::mpsc::channel::<(u8, Option<ReloadPayload>)>();
    let mut reload_in_flight = false;
    let mut reload_pending = false;
    // 每一批后台重读的代号：用来判断"快保存发生时在途的那一批"是否就是刚返回的这批。
    let mut reload_generation: u64 = 0;
    // 当前在途批次的代号；没有在途时为 `None`。
    let mut in_flight_generation: Option<u64> = None;
    // 快保存发生时正在途的那批正文：只有这批结果要贴回，不做永久覆盖（外部编辑仍能生效）。
    let mut stale_replay: Option<(u64, Vec<(String, String)>)> = None;
    // 快天气事件采纳时正在途的重读批次：那批结果返回后要重贴，防止旧投影回填。
    // 在途重读期间按 `(source, city.id)` 累积的**最新**事件，按批次代号成组：
    // 同一批内的多次事件都要重贴，不能后一次覆盖前一次（那样先采纳的那条会倒退）。
    let mut stale_weather: Option<(u64, std::collections::HashMap<String, std::sync::Arc<serde_json::Value>>)> = None;
    // 重载冷却：两次场景重载之间至少隔 2 秒，避免「写盘→指纹变化→重载」自激。
    let mut topology_changed = false;
    // 已处理的 Explorer 桌面层拓扑事件代际；初值 0 保证启动期间到达的拓扑事件也进入一次重新发现。
    let mut handled_topology_generation = 0u64;
    // 已消费的取图代次：从 0 起算，首帧之后才落定的结果仍会触发一次重绘替换占位。
    let mut thumbs_drawn = 0u64;
    // [诊断-卡顿] 心跳读数：区分「消息没进来」「绘制被跳过」「被刷新策略挡住」三种卡住。
    let mut diag_last = Instant::now();
    let mut diag_iters = 0u64;
    let mut diag_msgs = 0u64;
    let mut diag_paints = 0u64;
    let mut last_paints: Vec<_> = screens.iter().map(|screen| screen.paints).collect();
    let mut diag_skipped = 0u64;
    let mut diag_max_msg = 0u128;
    let mut diag_max_msg_kind = 0u32;
    // [诊断-卡顿] 分阶段最慢耗时（绘制 / 场景热重载 / 内容重读 / 指纹）；定位阻塞在谁身上。
    let mut diag_paint_ms = 0u128;
    let mut diag_reload_ms = 0u128;
    let mut diag_content_ms = 0u128;
    // [时序] 后台重读的起点与已采纳待呈现的那一批：通知→读取→采纳→首帧连成一条实测。
    let mut reload_spawned_at: Option<Instant> = None;
    let mut pending_frame: Option<(Instant, u8, Option<Instant>, Option<Instant>)> = None;
    let mut pending_paint_left: usize = 0; // 当前已采纳快照还剩几屏要尝试绘制；全部无可见变化则丢弃该采样。
    let mut next_screen = 0; // 上次服务的下一屏优先，持续活动的首屏不能饿死副屏。
    let exit;
    loop
    {
        let now = Instant::now();
        // 围栏滚动停手 150ms 后再落布局事务：滚轮帧只改本地快照，避免每格都写一遍工作区文件。
        if shared.fence_scroll_due.is_some_and(|due| now >= due)
        {
            shared.fence_scroll_due = None;
            if let Some((fence_id, scroll_top, monitor_id)) = shared.fence_scroll_pending.take()
            {
                shared.commit_fence_scroll(&fence_id, scroll_top, &monitor_id);
            }
        }
        // 后台准备完成后的拖放启动要回到本线程：OLE 模态循环只处理拥有输入窗口与捕获的线程的消息。
        if let Some(action) = take_pending_drag_start(&shared.drag_pause)
        {
            (shared, screens, painter, thumbs) = modal_scroll::run(shared, screens, painter, thumbs, &devices, action)?;
        }
        // 前台换了别的程序：本窗口不抢激活，收不到可靠的失活消息，这里统一清理拖动/框选/悬停/菜单，
        // 否则下一次进来的鼠标移动会被残留的拖动分支吃掉，用户看到的就是「桌面层卡住」。
        if foreground_checked.elapsed() >= Duration::from_millis(250)
        {
            foreground_checked = Instant::now();
            let foreground = unsafe { GetForegroundWindow() };
            if foreground != last_foreground
            {
                last_foreground = foreground;
                // 点击桌面项目时，系统可能报告 Explorer 根窗成为前台；显式交接后前台与键盘焦点也可能是本进程的隐藏代理。
                // 二者仍属于本桌面会话，不能清除刚取得的输入态；切到其它进程前台才清理。
                let activation_proxy = show_desktop_layer.focus_proxy();
                if !screens.iter().any(|screen| foreground_belongs_to_host_activation(foreground, screen.hwnd, activation_proxy) || foreground_matches_desktop_root(foreground, unsafe { GetAncestor(screen.hwnd, GA_ROOT) }))
                {
                    for screen in screens.iter_mut()
                    {
                        deactivate(&mut shared, screen, true);
                    }
                }
            }
        }
        // 菜单打开期间点到的应用「本来就在前台」时前台不会变化，上面那条状态差分就漏掉了。
        // 本窗口不激活、收不到点击，所以这里直接看按键：左键按下且指针不在本进程窗口上就是点在别处。
        // 必须用 `GetAsyncKeyState`（读全局键态）而不是 `GetKeyState`（读本线程队列，收不到别的窗口的点击），
        // 也不能放进 250ms 门——一次点击只有几十毫秒，采样会整片漏掉。
        if shared.menu.is_some() && unsafe { GetAsyncKeyState(0x01) } < 0
        {
            use windows::Win32::Foundation::POINT;
            use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, GetWindowThreadProcessId as WindowThreadProcessId, WindowFromPoint};
            let mut point = POINT::default();
            let on_own = unsafe { GetCursorPos(&mut point) }.is_ok() && {
                let window = unsafe { WindowFromPoint(point) };
                let mut pid = 0u32;
                unsafe { WindowThreadProcessId(window, Some(&mut pid)) };
                pid == std::process::id()
            };
            if !on_own
            {
                shared.close_menu();
                for screen in screens.iter_mut()
                {
                    screen.dirty = true;
                }
            }
        }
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
        // Explorer 桌面层拓扑事件（WinEvent）：按代际重新发现并确认/重新锚定独立应用层/整组重建；不改应用层父级。
        // 实测真实 Win+D 可能在显示桌面迁移中隐藏旧 WorkerW 根且不销毁宿主；此时即使漏掉 WinEvent，也在泵的空闲节拍
        // 以旧根不可见为条件重新发现一次，采纳当前可见真实宿主，绝不让 ShowDesktopLayer 继续用隐藏旧根定位/校验。
        let current_topology_generation = topology_watch::topology_generation();
        let recorded_shell_root = unsafe { GetAncestor(HWND(takeover_guard.shell.explorer_host as *mut _), GA_ROOT) };
        let recorded_shell_visible = !recorded_shell_root.0.is_null() && unsafe { IsWindow(Some(recorded_shell_root)) }.as_bool() && unsafe { IsWindowVisible(recorded_shell_root) }.as_bool();
        if current_topology_generation != handled_topology_generation || !recorded_shell_visible
        {
            handled_topology_generation = current_topology_generation;
            let screens_live = screens.iter().all(|screen| unsafe { IsWindow(Some(screen.hwnd)) }.as_bool());
            match decide_topology(takeover_guard.shell, screens_live, discover_shell_desktop)
            {
                TopologyDecision::Rebuild =>
                {
                    crate::log_warn!("原生常驻：Explorer 桌面层变化后宿主窗口已失效，重建整套常驻窗口");
                    exit = "shell-change";
                    break;
                }
                TopologyDecision::Retry =>
                {
                    // 旧屏仍有效时保持现状；Explorer 随后创建新的桌面窗口会再次推进代际，事件驱动重试，不 sleep/轮询。
                    crate::log_debug!("原生常驻：Explorer 桌面层重建中，暂未发现完整窗口层级，等待下一次桌面窗口事件");
                }
                TopologyDecision::Confirm(next) =>
                {
                    takeover_guard.shell = next;
                    // 先移动本进程自有层，再处理可能阻塞的跨进程列表隐藏；画面层级不再排在一次固定等待之后。
                    show_desktop_layer.trace_snapshot("reanchor_before", &layer_hwnds, next, serde_json::json!({ "source": "topology_confirm" }));
                    let placed = show_desktop_layer.place_current(&layer_hwnds, next);
                    show_desktop_layer.trace_snapshot(if placed.is_ok() { "reanchor_after" } else { "reanchor_failed" }, &layer_hwnds, next, serde_json::json!({ "source": "topology_confirm", "ok": placed.is_ok(), "error": placed.as_ref().err() }));
                    if let Err(error) = placed
                    {
                        crate::log_warn!("原生常驻：Explorer 桌面层拓扑确认后重新锚定独立应用层失败：{error}");
                    }
                    // 同层只确认；若图标又可见只按接管语义压回隐藏。
                    let _ = takeover_guard.reassert_hidden();
                    crate::log_debug!("原生常驻：Explorer 桌面层拓扑已确认无变化，独立应用层已重新锚定");
                }
                TopologyDecision::Reattach(next) =>
                {
                    // 先完成本进程自有宿主的置顶/降层；同一 Explorer 视图迁移时的跨进程列表校验可能等待数百毫秒，
                    // 不能把它放在层级切换之前，否则系统已抬高桌面壳或恢复普通窗口时自有层会短暂被遮挡或悬浮在前台之上。
                    show_desktop_layer.trace_snapshot("reanchor_before", &layer_hwnds, next, serde_json::json!({ "source": "topology_reattach" }));
                    let placed = show_desktop_layer.place_current(&layer_hwnds, next);
                    show_desktop_layer.trace_snapshot(if placed.is_ok() { "reanchor_after" } else { "reanchor_failed" }, &layer_hwnds, next, serde_json::json!({ "source": "topology_reattach", "ok": placed.is_ok(), "error": placed.as_ref().err() }));
                    if let Err(error) = placed
                    {
                        crate::log_warn!("原生常驻：Explorer 桌面层拓扑变化后重新锚定独立应用层失败，转整组重建：{error}");
                        exit = "shell-change";
                        break;
                    }
                    if let Err(error) = takeover_guard.adopt_changed_shell(next)
                    {
                        crate::log_warn!("原生常驻：切换 Explorer 桌面视图失败，转整组重建：{error}");
                        exit = "shell-change";
                        break;
                    }
                    crate::log_info!("原生常驻：Explorer 桌面层拓扑变化，已重新锚定独立应用层（不改父级、不隐藏、不重建）");
                }
            }
        }
        // 输入先按批处理，避免鼠标移动把重绘 flooding 成一帧一步。
        let mut batch = Vec::new();
        QUEUE.with_borrow_mut(|queue| batch.extend(queue.drain(..)));
        let header_now_ms = start.elapsed().as_millis() as u64;
        diag_msgs += batch.len() as u64;
        for (hwnd, msg, wp, lp) in batch
        {
            // [诊断-卡顿] 单条消息处理耗时：卡顿时能直接看出是哪条消息、花了多久。
            let message_started = Instant::now();
            // 重命名编辑窗：只收它自己投递的提交/取消；其它消息（编辑、输入法）由系统 EDIT 自己处理。
            if let Some(edit) = shared.rename_edit.as_ref()
                && edit.owns(hwnd)
            {
                // 结束理由：只有显式 Enter/Esc 才把键盘焦点交回宿主；失焦（点了别的应用）只保存、不反抢焦点。
                let explicit = matches!(msg, RENAME_COMMIT | RENAME_CANCEL);
                let same_generation = edit.generation() == wp as u64;
                let still_foreground = edit.is_foreground();
                let finish = if !same_generation
                {
                    None
                }
                else
                {
                    match msg
                    {
                        RENAME_COMMIT | RENAME_BLUR => Some(true),
                        RENAME_CANCEL => Some(false),
                        _ => None,
                    }
                };
                let finished = match finish
                {
                    Some(commit) =>
                    {
                        shared.finish_rename(commit);
                        true
                    }
                    None => false,
                };
                // 编辑结束把键盘焦点交回发起的那一屏（旧界面编辑框卸载后焦点回正文）；
                // 失焦提交或编辑窗已不在最前时不抢，失败也无害。
                if finished
                    && explicit
                    && still_foreground
                    && let Some(monitor) = shared.rename_monitor.take()
                    && let Some(screen) = screens.iter().find(|screen| screen.monitor == monitor)
                {
                    let _ = focus_host_for_pointer(screen.hwnd, takeover_guard.shell, &mut show_desktop_layer);
                }
                let cost = message_started.elapsed().as_millis();
                if cost > diag_max_msg
                {
                    diag_max_msg = cost;
                    diag_max_msg_kind = msg;
                }
                continue;
            }
            // 二级菜单置顶弹层：与一级同一套状态机，但高亮/点击落在二级层。
            if let Some(layer) = shared.menu.as_ref().and_then(|menu| menu.child.as_ref()).filter(|layer| layer.popup.hwnd == hwnd)
            {
                let local = layer.popup.local_dip(lp);
                match msg
                {
                    WM_MOUSEMOVE =>
                    {
                        // 指针进入二级：取消一级的悬停展开计时（父子层之间转移不结束悬停组，也不收起菜单）。
                        if let Some(menu) = shared.menu.as_mut()
                        {
                            menu.hover_due = None;
                        }
                        if let Some(layer) = shared.menu.as_mut().and_then(|menu| menu.child.as_mut())
                            && let Some(MenuEvent::Highlight(_, _)) = layer.model.hover(local.0, local.1)
                        {
                            shared.menu_dirty = true;
                        }
                    }
                    WM_LBUTTONDOWN =>
                    {
                        if let Some(MenuEvent::Activated(id)) = shared.menu.as_mut().and_then(|menu| menu.child.as_mut()).and_then(|layer| layer.model.click(local.0, local.1))
                        {
                            shared.activate_menu_entry(MenuEntryOrigin::Child, &id, &mut painter, &devices);
                            for screen in screens.iter_mut()
                            {
                                screen.dirty = true;
                            }
                        }
                    }
                    _ =>
                    {}
                }
                let cost = message_started.elapsed().as_millis();
                if cost > diag_max_msg
                {
                    diag_max_msg = cost;
                    diag_max_msg_kind = msg;
                }
                continue;
            }
            // 菜单置顶弹层自己的鼠标消息：客户区坐标是菜单局部像素，换成菜单局部 DIP 再喂状态机。
            if let Some(menu) = shared.menu.as_ref().filter(|menu| menu.root.popup.hwnd == hwnd)
            {
                let local = menu.root.popup.local_dip(lp);
                match msg
                {
                    WM_MOUSEMOVE =>
                    {
                        // 悬停级联：指针停在父项满 200ms 展开二级（旧基线定时器）；移到无子项则 200ms 后收起二级。
                        let hovered = shared.menu.as_mut().and_then(|menu| match menu.root.model.hover(local.0, local.1)
                        {
                            Some(MenuEvent::Highlight(_, index)) => Some(index),
                            _ => None,
                        });
                        if let Some(index) = hovered
                        {
                            shared.menu_dirty = true;
                            // 普通菜单（没有二级、也没有已展开的二级）不需要级联计时。
                            if let Some(menu) = shared.menu.as_mut()
                            {
                                let cascade = menu.child.is_some() || matches!(menu.root.model.entries.get(index), Some(MenuEntry::Item { children: Some(_), .. }));
                                menu.hover_due = cascade.then(|| (index, Instant::now() + Duration::from_millis(200)));
                            }
                        }
                    }
                    WM_LBUTTONDOWN =>
                    {
                        // 有二级菜单的父项：点击只展开二级、不执行命令（旧基线点击父项开子菜单）。
                        let submenu = shared.menu.as_ref().and_then(|menu| menu.root.model.row_at(local.0, local.1)).filter(|index| shared.menu.as_ref().is_some_and(|menu| matches!(menu.root.model.entries.get(*index), Some(MenuEntry::Item { enabled: true, children: Some(_), .. }))));
                        if let Some(index) = submenu
                        {
                            shared.open_child_menu(index, &mut painter, &devices);
                            for screen in screens.iter_mut()
                            {
                                screen.dirty = true;
                            }
                        }
                        else if let Some(MenuEvent::Activated(id)) = shared.menu.as_mut().and_then(|menu| menu.root.model.click(local.0, local.1))
                        {
                            // 点在条目上触发；点在容器内距等空白处什么也不做（旧基线：菜单内的按下不算外部点击）。
                            shared.activate_menu_entry(MenuEntryOrigin::Root, &id, &mut painter, &devices);
                            for screen in screens.iter_mut()
                            {
                                screen.dirty = true;
                            }
                        }
                    }
                    _ =>
                    {}
                }
                // 菜单弹层的消息同样计入「最慢消息」心跳，卡顿时才看得出是哪一个入口。
                let cost = message_started.elapsed().as_millis();
                if cost > diag_max_msg
                {
                    diag_max_msg = cost;
                    diag_max_msg_kind = msg;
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
            if let Some(drag) = shared.drag_pause.as_ref()
            {
                match msg
                {
                    WM_CANCELMODE => drag.lifetime.cancel(),
                    WM_KEYDOWN if wp == 0x1b =>
                    {
                        drag.lifetime.cancel();
                        continue;
                    }
                    WM_LBUTTONUP | WM_LBUTTONDOWN | WM_LBUTTONDBLCLK =>
                    {
                        drag.lifetime.release_before_start();
                        continue;
                    }
                    _ => (),
                }
            }
            if msg == WM_LBUTTONUP
                && let Some(press) = screens[index].collect_press.take()
                && press.collapse_on_release
            {
                let point = client_dip(lp, screens[index].dpi);
                if let Some((instance, row)) = shared.collect_row_hit(&screens[index], point)
                    && instance == press.instance
                    && let Some(c) = shared.session.content.as_mut()
                    && c.available_collect_name(row) == Some(press.name.as_str())
                {
                    c.select_collect(&instance, row, false, false, false);
                    screens[index].dirty = true;
                }
            }
            if matches!(msg, WM_LBUTTONDOWN | WM_LBUTTONDBLCLK | WM_CAPTURECHANGED | WM_CANCELMODE | WM_KILLFOCUS | WM_RBUTTONUP) || (msg == WM_KEYDOWN && wp == 0x1b) || (msg == WM_MOUSEMOVE && wp & 1 == 0)
            {
                screens[index].collect_press = None;
            }
            let dpi = screens[index].dpi;
            let (x, y) = client_dip(lp, dpi);
            match msg
            {
                WM_SETTINGCHANGE =>
                {
                    let enabled = system_animations_enabled();
                    if enabled != shared.system_animated
                    {
                        shared.system_animated = enabled;
                        for screen in &mut screens
                        {
                            screen.dirty = true;
                        }
                    }
                    // 系统深浅色切换（WM_SETTINGCHANGE / ImmersiveColorSet）：重读注册表后按本屏记录值比较，
                    // 避免与浮岛线程抢「是否变化」；只有「跟随系统」需要重建，显式深浅不受影响。
                    let previous_dark = shared.system_dark;
                    crate::backend::platform::windows::system_theme::refresh();
                    shared.system_dark = crate::backend::platform::windows::system_theme::system_dark();
                    if shared.system_dark != previous_dark && shared.p.desktop_appearance.theme == crate::contracts::settings::ApplicationTheme::System
                    {
                        // 主题数据变了：插件舞台重解析，逐块场景缓存整体失效，预览窗同步换色。
                        shared.plugins = std::cell::RefCell::new(PluginStage::load(&shared.s, &shared.p, None));
                        if let Some(preview) = &mut shared.preview
                        {
                            preview.set_theme(&shared.p);
                        }
                        for screen in &mut screens
                        {
                            sync_screen_scene(&mut screen.scene_cache, &mut screen.dirty, &shared.p);
                        }
                        crate::log_info!("原生常驻：桌面按系统深浅色重建，深色={}", shared.system_dark);
                    }
                }
                WM_MOUSELEAVE =>
                {
                    // 输入穿透的预览仍属于原格子的展开范围，判定必须先于清理悬停反馈。
                    let covered_owner = shared.preview.as_ref().filter(|preview| preview.is_over_cursor()).and_then(PreviewState::owner);
                    let menu_owner = shared.hover_expand.as_ref().map(|(id, _)| id.as_str()).filter(|id| shared.menu_owner() == Some(*id)).map(str::to_owned);
                    let (expanded_changed, preview_held) = step_hover_expand(&mut shared.s, &mut shared.hover_expand, &mut shared.hover_expand_suppressed, menu_owner.as_deref(), covered_owner);
                    if preview_held
                    {
                        continue;
                    }
                    shared.titles.pointer(index, None, true, header_now_ms); // 标题轨道归外壳，与内容是否已建无关。
                    screens[index].hovered = None;
                    let screen = &mut screens[index];
                    if screen.hover_member.take().is_some() | screen.fence_scroll_hover.take().is_some() { screen.request_motion_frame(); }
                    // 调参浮层只画在最近悬停所在的屏：离开时补一帧，清掉旧屏上的面板。
                    if crate::native_ui::render::tuning::enabled()
                    {
                        screens[index].dirty = true;
                    }
                    // 指针离开宿主：该格子自己的菜单还开着时保持临时展开（菜单与表面同一悬停范围），
                    // 其余情况立刻还原；菜单销毁后由下一次指针移动收敛。
                    shared.hover.hide();
                    if let Some(state) = &mut shared.preview
                    {
                        state.hide();
                    }
                    let screen = &mut screens[index];
                    // 真正离开宿主：输入反馈一起清掉，否则收集行、控件底色与门户行会留着最后一次高亮。
                    // 菜单与预览共用热区时不清（`continue` 已经在上面挡掉了那种情况）。
                    let mut feedback_cleared = false;
                    if let Some((instance, _)) = screen.collect_hover.take()
                        && let Some(content) = shared.session.content.as_ref()
                    {
                        content.set_collect_hover(&instance, None);
                        feedback_cleared = true;
                    }
                    if let Some((instance, _)) = screen.hovered_control.take()
                        && let Some(content) = shared.session.content.as_ref()
                    {
                        content.set_hover(&instance, None);
                        feedback_cleared = true;
                    }
                    if let Some((portal_id, _)) = screen.portal_hover.take()
                        && let Some(content) = shared.session.content.as_mut()
                    {
                        content.portals_mut().hover(&portal_id, None);
                        feedback_cleared = true;
                    }
                    if feedback_cleared
                    {
                        screen.request_motion_frame();
                    }
                    if expanded_changed
                    {
                        shared.refresh_hits(screen);
                        screen.dirty = true;
                    }
                }
                WM_MOUSEMOVE =>
                {
                    let screen = &mut screens[index];
                    // 悬停预览显示期间，其覆盖区域归预览：只保留预览所属格子的 hover，
                    // 被盖住的其它格子/桌面项目收不到 hover 与标题拖拽。
                    let covered = preview_covers(&shared, screen, (x, y));
                    let hit = screen.hits.hit(x, y);
                    let preview_owner = shared.preview.as_ref().and_then(PreviewState::owner);
                    let suppress = preview_suppresses(covered, hit.as_ref().map(|hit| hit.id.as_str()), preview_owner);
                    if let Some((id, grab)) = screen.fence_scroll_drag.clone()
                    {
                        if let Some((bar, _)) = fence_bar(&shared, screen, &id)
                        {
                            shared.apply_fence_scroll(screen, id, bar.offset(y, grab));
                        }
                        continue;
                    }
                    let over_thumb = hit.as_ref().filter(|_| !suppress).and_then(|hit| {
                        let bar = fence_track_at(&shared, screen, hit)?;
                        bar.thumb.contains(x, y).then(|| hit.id.clone())
                    });
                    if over_thumb != screen.fence_scroll_hover
                    {
                        screen.fence_scroll_hover = over_thumb;
                        screen.request_motion_frame();
                    }
                    let hit = if suppress { None } else { hit };
                    let member = hit.as_ref().and_then(hover_identity);
                    if member != screen.hover_member
                    {
                        screen.hover_member = member;
                        screen.request_motion_frame(); // 成员变更只更新绘制，不重建命中图。
                    }
                    let hovered = hit.map(|hit| hit.id);
                    // 音乐/天气与围栏共用同一条 200ms 标题轨道。
                    let hot = hovered.as_deref().filter(|id| header_hot(&shared.s, &screen.hits, id, y));
                    // 初次进入即绘制悬浮标题的起始帧，后续只有采样值变化才标脏。
                    if hot.is_some_and(|id| !shared.titles.presented(id))
                    {
                        screen.request_motion_frame();
                    }
                    shared.titles.pointer(index, hot, false, header_now_ms);
                    if hovered != screen.hovered
                    {
                        screen.hovered = hovered.clone();
                        shared.hover_changes += 1;
                        // 调参浮层跟随悬停目标切换（只在目标变化时补一帧，不增加平时开销）。
                        if crate::native_ui::render::tuning::enabled()
                        {
                            screen.dirty = true;
                        }
                    }
                    // 折叠格子的悬停临时展开：指针进入格子即展开，换目标或离开时还原；只改内存快照，
                    // 不写盘、不进布局事务（围栏、门户与组件同一条规则，旧界面见 `useDesktopTileExpansion`）。
                    let (expanded_changed, preview_held) = step_hover_expand(&mut shared.s, &mut shared.hover_expand, &mut shared.hover_expand_suppressed, hovered.as_deref(), preview_owner.filter(|_| covered));
                    if expanded_changed
                    {
                        // 自动展开的格子接手工作区焦点：与手动展开同一条焦点/置顶规则。
                        shared.focus_request = shared.hover_expand.as_ref().map(|(id, _)| id.clone());
                        shared.refresh_hits(screen);
                        screen.dirty = true;
                    }
                    // 门户列表悬停：只在行变化时改内容态并重绘；预览盖住时不参与。
                    let next_portal = if suppress
                    {
                        None
                    }
                    else
                    {
                        shared.portal_under(screen, (x, y)).and_then(|(id, _, _, hit)| match hit
                        {
                            super::portal_tile::PortalHit::Row(index) => Some((id, index)),
                            _ => None,
                        })
                    };
                    if next_portal != screen.portal_hover
                    {
                        if let Some(content) = shared.session.content.as_mut()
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
                        screen.request_motion_frame();
                    }
                    // 收集箱行预览：指针停在同一行满 500ms 后显示，移开收起；预览盖住时不参与。
                    // 条目强调表面跟随悬停行（旧界面 `li:hover`）：与预览共用同一条命中，变化才重绘。
                    let hover_row = if suppress { None } else { shared.collect_row_hit(screen, (x, y)) };
                    if hover_row != screen.collect_hover
                    {
                        if let (Some((instance, _)), Some(content)) = (screen.collect_hover.as_ref(), shared.session.content.as_ref())
                        {
                            content.set_collect_hover(instance, None);
                        }
                        if let (Some((instance, row)), Some(content)) = (hover_row.as_ref(), shared.session.content.as_ref())
                        {
                            content.set_collect_hover(instance, Some(*row));
                        }
                        screen.collect_hover = hover_row;
                        screen.request_motion_frame();
                    }
                    let row = screen.collect_hover.as_ref().filter(|(_, row)| shared.session.content.as_ref().and_then(|content| content.collect_preview(*row)).is_some());
                    let target = row.filter(|_| wp & 1 == 0 && shared.menu.is_none() && screen.drag.is_none() && screen.tile_drag.is_none()).and_then(|(id, row)| shared.session.content.as_ref()?.collect_name(*row).map(|name| format!("{id}:{name}")));
                    if !preview_held
                    {
                        if shared.hover.observe(target.as_deref(), header_now_ms) == HoverAction::Hide
                            && let Some(preview) = &mut shared.preview
                        {
                            preview.hide();
                        }
                        preview_anchor = row.map(|(_, row)| (index, *row, (x, y)));
                    }
                    // 格子拖拽/缩放：越过系统拖动阈值即按当前坐标实时预览，释放才提交一次。
                    if let Some(gesture) = screen.tile_press.clone()
                        && (screen.tile_drag.is_some() || pointer_exceeds(gesture.origin, (x, y), system_drag_threshold(screen.dpi)))
                    {
                        if screen.tile_drag.is_none()
                        {
                            // 冻结帧来自上一帧**已成功发布**的那份绘制列表：拿不到这一格的块就不启动预览，
                            // 免得退化成「芯片跟着跑」或「空框」。跨屏时目标屏要画同一份，所以放共享位置。
                            let Some(block) = screen.frames.last().and_then(|list| list.block(&gesture.id))
                            else
                            {
                                screen.tile_press = None;
                                screen.dirty = true;
                                continue;
                            };
                            let _ = unsafe { SetCapture(screen.hwnd) };
                            shared.frozen = Some(FrozenDrag { block, start: gesture.start });
                            screen.tile_drag = Some(gesture.clone());
                        }
                        // 指针换算成屏幕物理像素：客户端 DIP 相对源屏工作区原点（原点可为负）。
                        let source = GestureScreen::from_screen(screen);
                        let physical = (source.origin.0 + f64::from(x) * source.scale, source.origin.1 + f64::from(y) * source.scale);
                        let snap = shared.p.component_snap;
                        // 指针落在任务栏/屏缝/屏外不清手势：缩放继续按源屏钳制，移动按最后有效屏钳制。
                        let step = screen.tile_drag.as_ref().map(|active| gesture_pointer_step(active, &source, physical, |id| tile_snap_targets(&shared.s, id, &active.id), snap));
                        if let Some(step) = step
                        {
                            if let Some(active) = screen.tile_drag.as_mut()
                            {
                                active.current = step.bounds;
                                active.target_monitor = step.crossing.then(|| step.screen.id.clone());
                            }
                            // 只有移动跨到别的屏才由目标屏画冻结预览；缩放/同屏始终在源屏。
                            if step.crossing
                            {
                                shared.set_cross_preview(Some((step.screen.id.clone(), step.bounds)));
                            }
                            else
                            {
                                shared.set_cross_preview(None);
                            }
                        }
                        screen.dirty = true;
                        continue;
                    }
                    // 拖动：越过系统拖动阈值（`SM_CXDRAG`/`SM_CYDRAG`）即升级，拖动中实时更新目标围栏。
                    let collect_name = take_collect_drag(&mut screen.collect_press, wp & 1 != 0, (x, y));
                    let collect_drag = collect_name.is_some();
                    if collect_drag || screen.session.press.is_some()
                    {
                        let press = screen.session.press.as_ref();
                        if collect_drag || screen.drag.is_some() || press.is_some_and(|p| pointer_exceeds(p.origin, (x, y), system_drag_threshold(screen.dpi)))
                        {
                            if screen.drag.is_none()
                            {
                                // 收集拖出与普通文件共用系统图标路径，不再生成独立预览位图。
                                let collect_origin = collect_name.is_some();
                                let (items, positions, grab) = if let Some(CollectPress { instance, names, .. }) = collect_name
                                {
                                    if !shared.session.content.as_ref().is_some_and(|c| c.collect_drag_matches(&instance, &names))
                                    {
                                        continue;
                                    }
                                    (names, None, crate::contracts::WorkspacePoint { left: 0., top: 0. })
                                }
                                else
                                {
                                    let ItemPress { items, positions, grab, .. } = screen.session.press.take().expect("已检查按下快照");
                                    (items, positions, grab)
                                };
                                let owner = screen.hwnd.0 as isize; // 源窗口：启动动作回到泵线程时把鼠标捕获交给它。
                                screen.session.marquee = None;
                                shared.set_cross_preview(None);
                                let _ = unsafe { ReleaseCapture() };
                                if let Some(app) = shared.app.clone()
                                {
                                    use crate::backend::platform::shell::DesktopItemState;
                                    use tauri::Manager;
                                    let source = app.clone();
                                    if let Err(error) = begin_system_drag(
                                        &mut shared.drag_pause,
                                        items,
                                        move |items| {
                                            let result = if collect_origin
                                            {
                                                crate::backend::commands::desktop_item::execute_prepare_collect_drag(&source, items).map(Some)
                                            }
                                            else
                                            {
                                                source.state::<DesktopItemState>().prepare_drag(&items)
                                            };
                                            match result
                                            {
                                                Ok(prepared) => prepared,
                                                Err(error) =>
                                                {
                                                    crate::log_warn!("系统拖放准备失败：{}", error.message);
                                                    None
                                                }
                                            }
                                        },
                                        move |prepared, lifetime| {
                                            let state = app.state::<DesktopItemState>();
                                            // 交接线程只做 prepare；真正的 DoDragDrop 由 `run_pending_drag_start` 回到泵线程执行。
                                            if let Err(error) = crate::backend::commands::desktop_item::start_cancellable_drag_on_caller(&state, prepared.token, grab, positions, lifetime, Some(owner))
                                            {
                                                crate::log_warn!("系统拖放启动失败：{}", error.message);
                                            }
                                        },
                                    )
                                    {
                                        crate::log_warn!("启动拖放交接线程失败：{error}");
                                    }
                                }
                                screen.drag = None;
                                screen.dirty = true;
                                continue;
                            }
                            let target = screen.hits.hit(x, y).filter(|hit| hit.kind == TargetKind::Fence).map(|hit| hit.id);
                            if let Some((items, _, _)) = screen.drag.take()
                            {
                                screen.drag = Some((items, (x, y), target));
                            }
                            // 拖动期间不再参与框选与悬停。
                            screen.session.marquee = None;
                            screen.dirty = true;
                            continue;
                        }
                    }
                    // 框选：按住左键拖动超过 4 DIP 才显示选区。
                    if let Some((start, _current, container)) = screen.session.marquee.clone()
                    {
                        if (x - start.0).abs() >= 4.0 || (y - start.1).abs() >= 4.0
                        {
                            screen.session.marquee = Some((start, (x, y), container));
                            screen.dirty = true;
                        }
                    }
                    // 控件悬停（滚动条、天气翻页）：只改内容态，不动几何；预览盖住时不参与。
                    if screen.session.scroll_drag.is_none()
                    {
                        let next = if suppress { None } else { shared.control_under(screen, (x, y)) };
                        if next != screen.hovered_control
                        {
                            if let (Some((instance, _)), Some(content)) = (screen.hovered_control.take(), shared.session.content.as_ref())
                            {
                                content.set_hover(&instance, None);
                            }
                            if let (Some((instance, control)), Some(content)) = (next.as_ref(), shared.session.content.as_ref())
                            {
                                content.set_hover(instance, Some(control));
                            }
                            screen.hovered_control = next;
                            screen.request_motion_frame();
                        }
                    }
                    // 指针形状：手势进行中用该手势的方向，否则与按下同一条判定（控件优先、手柄带含外侧）。
                    // 窗口过程只读结果，所以这里每次移动都同步一次。
                    let zone = screen.tile_drag.as_ref().map(|gesture| gesture.kind).or_else(|| tile_target_at(&shared, screen, (x, y), screen.hovered_control.as_ref()).map(|target| target.kind));
                    screen.hover_zone = zone;
                    set_desired_cursor(screen.hwnd, cursor_for(zone));
                    // 左键仍按下时才让已抓取的滚动条跟随指针。
                    if screen.session.scroll_drag.is_some() && wp & 0x0001 != 0
                    {
                        shared.control_step(screen, (x, y), ControlInput::Drag);
                    }
                }
                WM_LBUTTONDOWN =>
                {
                    if let Some(content) = &mut shared.session.content
                        && content.music_focus.take().is_some()
                    {
                        screens[index].dirty = true;
                    }
                    // 用户显式点击桌面才允许接管前台与键盘；悬停、自动展开和后台刷新都不调用这里。
                    let _ = focus_host_for_pointer(screens[index].hwnd, takeover_guard.shell, &mut show_desktop_layer);
                    // 记录实际前台读数；若系统尚未交接，不能把旧前台误当成已经采纳本次聚焦。
                    last_foreground = unsafe { GetForegroundWindow() };
                    // 菜单在自己的置顶窗口里：本窗口收到的点击一定是「菜单外点击」，
                    // 先收起菜单再按普通点击继续处理（旧基线：菜单外按下即取消）。
                    if shared.menu.is_some()
                    {
                        shared.close_menu();
                        screens[index].dirty = true;
                    }
                    let screen = &mut screens[index];
                    shared.dismiss_transients();
                    // 按下即捕获指针：命中图外是穿透洞，指针移出格子后仍要收到移动/松开消息（拖动、框选、滚动）。
                    let _ = unsafe { SetCapture(screen.hwnd) };
                    // 门户标题右侧折叠按钮：与组件共用同一枚公共按钮，折叠态仍可点开。
                    // 只改格子层级折叠与焦点，不激活 OS 窗口。
                    if let Some((portal_id, command)) = shared.portal_header_command(screen, (x, y))
                    {
                        match command
                        {
                            super::workspace_scene::HeaderCommand::Collapse => shared.toggle_tile_collapsed(&portal_id),
                            super::workspace_scene::HeaderCommand::SwitchView => shared.toggle_portal_view(&portal_id),
                        }
                        screen.dirty = true;
                        continue;
                    }
                    // 门户内部点击：先按命中目标处理导航、重试或选中行，不再参与桌面选择与拖动。
                    let event = PortalPointer { scene: &shared.s, prefs: &shared.p, monitor: &screen.monitor, desktop: screen.desktop, hits: &screen.hits, point_dip: (x, y) };
                    let (outcome, commands) = shared.session.step_portal_down(&event);
                    for command in commands
                    {
                        match command
                        {
                            PortalCommand::OpenCrumbMenu { portal, anchor, ancestors } =>
                            {
                                let (labels, paths): (Vec<_>, Vec<_>) = ancestors.into_iter().unzip();
                                let entries = labels.iter().enumerate().map(|(position, label)| MenuEntry::item(&position.to_string(), label)).collect();
                                shared.open_menu(entries, MenuTarget::PortalCrumbs { portal, paths }, anchor, screen.menu_screen(), &mut painter, &devices);
                            }
                            PortalCommand::ClearHoverAndInvalidate =>
                            {
                                screen.portal_hover = None;
                                screen.dirty = true;
                            }
                        }
                    }
                    if outcome == StepOutcome::Consumed
                    {
                        continue;
                    }
                    let hit = screen.hits.hit(x, y);
                    if let Some(hit) = hit.as_ref()
                        && let Some(bar) = fence_track_at(&shared, screen, hit)
                    {
                        let on_thumb = bar.thumb.contains(x, y);
                        let grab = if on_thumb { y - bar.thumb.y } else { bar.thumb.height / 2. };
                        let id = hit.id.clone();
                        screen.fence_scroll_drag = Some((id.clone(), grab));
                        if !on_thumb
                        {
                            shared.apply_fence_scroll(screen, id, bar.offset(y, grab));
                        }
                        screen.dirty = true;
                        continue;
                    }
                    // Ctrl 切换加选、Shift 在容器内扩选；两者都不按则单选。
                    // 修饰键用 GetAsyncKeyState 读全局键态：鼠标点击时宿主不一定持有键盘焦点，GetKeyState 读本线程队列会漏掉其它线程接收的 Ctrl/Shift。
                    let additive = unsafe { GetAsyncKeyState(0x11) } < 0;
                    let range = unsafe { GetAsyncKeyState(0x10) } < 0;
                    // 围栏标题单击：三枚按钮共用同一条 24×24 命中几何。折叠/平铺直接下命令；
                    // 排序按钮在按钮下沿弹出下拉菜单（名称升序/名称降序/手动，当前项打勾），不循环。
                    // 标题带空白处与间隙不切换折叠（与旧基线一致：只有按钮切换）；双击文本走重命名入口。
                    if !additive && !range && hit.as_ref().is_some_and(|hit| hit.kind == TargetKind::Fence)
                    {
                        let fence_target = hit.as_ref().map(|hit| hit.id.clone()).and_then(|fence_id| screen.hits.entries().into_iter().find(|entry| entry.id == fence_id).map(|entry| (fence_id, entry.rect, entry.header)));
                        if let Some((fence_id, fence_rect, track)) = fence_target
                            && let Some(click) = dispatch_fence_header_click(&mut shared, &fence_id, fence_rect, track, (x, y))
                        {
                            if click == FenceHeaderClick::Sort
                                && let Some(mode) = shared.s.fences.iter().find(|fence| fence.id == fence_id).map(|fence| fence.sort_mode)
                                && shared.open_fence_sort_menu(&fence_id, mode, fence_sort_menu_anchor(fence_rect, track), screen.work_dip, screen.dpi, screen.work_offset, &mut painter, &devices)
                            {
                                screen.dirty = true;
                            }
                            continue;
                        }
                    }
                    // 判定只借用当前命中图；窗口播报与命中图发布仍由这一层按序执行。
                    let event = SurfaceEvent::Select(SelectEvent { point_dip: (x, y), hit: hit.as_ref(), ctrl: additive, shift: range, now_ms: header_now_ms, hits: &screen.hits });
                    let (outcome, commands) = shared.session.step(&mut screen.session, &event);
                    shared.apply_session_commands(screen, commands);
                    if outcome == StepOutcome::Consumed
                    {
                        continue;
                    }
                    // 焦点命令可能更新层级：用重建后的命中图判定控件按下与滚动条抓取。
                    shared.control_step(screen, (x, y), ControlInput::Down);
                    if screen.session.pressed_control.is_none()
                        && let Some((instance, row)) = shared.collect_row_hit(screen, (x, y))
                        && let Some(content) = shared.session.content.as_mut()
                    {
                        let names = content.select_collect(&instance, row, additive, range, true);
                        if !names.is_empty()
                            && let Some(name) = content.available_collect_name(row)
                        {
                            screen.collect_press = Some(CollectPress { collapse_on_release: !additive && !range && names.len() > 1, instance, name: name.into(), names, origin: (x, y) });
                        }
                        screen.dirty = true;
                        continue;
                    }
                    // 插件声明的动作区：点击即回传动作，宿主用同一实例重渲染出新帧。
                    if let Some(entry) = hit.as_ref()
                        && let HitRegion::Action(declared) = &entry.region
                        && shared.plugins.borrow_mut().dispatch_persist(&entry.id, declared)
                    {
                        shared.refresh_hits(screen);
                        screen.dirty = true;
                    }
                    // 格子手势：控件优先（有按下的控件时不登记）；折叠态整块只有标题带，不缩放。
                    // 八块手柄含向矩形外探出的部分（边外 4 / 角外 5），所以按 z 序逐块试，不要求点在矩形内；
                    // 标题带按下后指针一移动即跟手移动（旧页面同一手势），按下时就捕获指针保证跨命中洞继续收到移动。
                    screen.tile_press = None;
                    // 锁定只认会话锁屏（旧 `desktop-refresh-policy-changed.locked` 的真正来源）：
                    // `is_paused` 还含 pauseOnFocus 与全屏应用的「暂停不必要刷新」，那不是布局锁。
                    if !crate::backend::platform::windows::refresh_policy::foreground_snapshot().locked.eq(&Some(true))
                        && let Some(target) = tile_target_at(&shared, screen, (x, y), screen.session.pressed_control.as_ref())
                    {
                        // 手势数学与预览用可见矩形（折叠格子是折叠尺寸），提交宽高另存持久值：
                        // 折叠尺寸不写入展开边界，拖动只平移原点。
                        let rect = target.rect;
                        let start = crate::contracts::WorkspaceRect { left: f64::from(rect.x), top: f64::from(rect.y), width: f64::from(rect.width), height: f64::from(rect.height) };
                        let params = screen.scene_cache.params();
                        let minimum = gesture_minimum(&shared, &params, &target.id, target.target);
                        // 握持点 = 指针相对左上角；显示器事实按下时取一次，拖动期间不再枚举。
                        screen.tile_press = Some(TileGesture { id: target.id, kind: target.kind, start, persist: (target.bounds.width, target.bounds.height), minimum, origin: (x, y), current: start, grab: (x - rect.x, y - rect.y), monitors: crate::backend::platform::windows::enumerate_desktop_monitors().unwrap_or_default(), target_monitor: None });
                    }
                }
                WM_LBUTTONUP =>
                {
                    let screen = &mut screens[index];
                    if screen.fence_scroll_drag.take().is_some()
                    {
                        let _ = unsafe { ReleaseCapture() };
                        screen.dirty = true;
                        continue;
                    }
                    // 格子手势收尾：有位移才提交一次边界，纯点击只清按压态（不提交）。
                    if let Some(gesture) = screen.tile_drag.take()
                    {
                        let _ = unsafe { ReleaseCapture() };
                        screen.tile_press = None;
                        let source = GestureScreen::from_screen(screen);
                        // 松手按释放坐标重算：最后一条 WM_MOUSEMOVE 可能停在屏内，松手已落在任务栏或屏外。
                        let physical = (source.origin.0 + f64::from(x) * source.scale, source.origin.1 + f64::from(y) * source.scale);
                        let snap = shared.p.component_snap;
                        let plan = gesture_release_plan(&gesture, &source, physical, |id| tile_snap_targets(&shared.s, id, &gesture.id), snap);
                        if let Some((monitor, bounds)) = plan
                        {
                            // 缩放交手势结果、移动只平移原点并回持久宽高；显示器显式给源屏或最后有效目标屏。
                            shared.commit_tile_bounds(&gesture.id, bounds, &monitor);
                        }
                        // 释放时旧目标屏也要重绘一次，把预览框抹掉。
                        shared.set_cross_preview(None);
                        screen.dirty = true;
                        continue;
                    }
                    screen.tile_press = None;
                    if let Some((items, pointer, target)) = screen.drag.take()
                    {
                        let _ = unsafe { ReleaseCapture() };
                        screen.session.press = None;
                        shared.commit_item_drag(&screen.monitor, items, pointer, target);
                        screen.dirty = true;
                        continue;
                    }
                    if let Some(press) = screen.session.press.take()
                        && press.collapse_on_release
                    {
                        let hit = screen.hits.hit(x, y);
                        if hit.as_ref().and_then(open_reference) == press.items.first().map(String::as_str)
                        {
                            screen.dirty |= screen.session.selection.click(&screen.hits, hit.as_ref(), false, false);
                        }
                    }
                    // 框选收尾：按起点容器把选区内的对象加入选择集合。
                    if let Some(((sx, sy), (cx, cy), container)) = screen.session.marquee.take()
                        && ((cx - sx).abs() >= 4.0 || (cy - sy).abs() >= 4.0)
                    {
                        let rect = crate::native_ui::render::draw::Rect::new(sx.min(cx), sy.min(cy), (cx - sx).abs(), (cy - sy).abs());
                        if screen.session.selection.select_in_rect(&screen.hits, rect, container.as_deref())
                        {
                            screen.dirty = true;
                        }
                    }
                    // 滚动条（收集箱 / 天气小时条）按下即开始拖动，松开只结束拖动，没有「松开触发」的翻页按钮。
                    if let Some((instance, control)) = screen.session.pressed_control.as_ref()
                        && shared.control_under(screen, (x, y)).as_ref() == screen.session.pressed_control.as_ref()
                    {
                        if control_release(control) == Some(ControlRelease::Collapse)
                        {
                            // 音乐、天气、收集箱、门户共用同一入口：一次 `SetTileAppearance`/`SetFolderPortalAppearance`
                            // 落到共享外观表，避免音乐走媒体线程、其他组件走主线程造成保存与回传不一致。
                            shared.toggle_tile_collapsed(instance);
                        }
                        else if {
                            let over = shared.control_under(screen, (x, y));
                            debug_release_control(screen.session.pressed_control.as_ref(), over.as_ref())
                        } == Some("debug-exit")
                        {
                            // 用户主动点击退出：复用正式退出请求通道（与菜单/托盘同一入口），
                            // 由应用统一收尾；测试不得在运行实例上触发。
                            if let Some(app) = shared.app.clone()
                            {
                                crate::backend::commands::exit_desktop_tools(app);
                            }
                        }
                        else if let Some(requests) = debug_control_request(control)
                        {
                            // 调试格的通知按钮：逐条走正式通知入口，不伪造成功。
                            if let Some(app) = shared.app.as_ref()
                            {
                                use tauri::Manager;
                                let manager = app.state::<std::sync::Arc<crate::backend::features::notifications::ToastManager>>();
                                for request in requests
                                {
                                    if let Err(error) = manager.publish(app, request)
                                    {
                                        crate::log_warn!("调试格通知失败：{error}");
                                    }
                                }
                            }
                        }
                        else if control_release(control) == Some(ControlRelease::CollectSort)
                        {
                            // 排序按钮在按钮下沿弹出排序/筛选菜单；锚点与绘制同源。
                            if let Some(button) = super::workspace_scene::collect_sort_button(&shared.s, &shared.p, screen.desktop, instance)
                                && shared.open_collect_sort_menu(instance, (button.x, button.bottom()), screen.work_dip, screen.dpi, screen.work_offset, &mut painter, &devices)
                            {
                                screen.dirty = true;
                            }
                        }
                        else if control_release(control) == Some(ControlRelease::CollectCreate)
                        {
                            // 新建要写盘、打开编辑窗要等 Tauri 主线程：放后台线程，避免冻住桌面层消息循环。
                            if let Some(app) = shared.app.clone()
                            {
                                let monitor_id = screen.monitor.clone();
                                std::thread::spawn(move || {
                                    let created = crate::backend::commands::collect::execute_create_collect_item(&app, "").and_then(|item| crate::backend::commands::collect::execute_open_collect_editor(app, item.name));
                                    match created
                                    {
                                        Ok(()) => request_repaint_screen(&monitor_id),
                                        Err(error) => crate::log_warn!("原生常驻：新建收集项失败：{error}"),
                                    }
                                });
                            }
                        }
                        else if let (Some(runtime), Some(content)) = (&mut shared.music, &mut shared.session.content)
                            && runtime.execute(control, content)
                        {
                            screen.dirty = true;
                        }
                    }
                    screen.session.scroll_drag = None;
                    if let (Some((instance, _)), Some(content)) = (screen.session.pressed_control.take(), shared.session.content.as_ref())
                    {
                        content.set_pressed(&instance, None);
                        screen.dirty = true;
                    }
                    let _ = unsafe { ReleaseCapture() };
                }
                WM_MOUSEWHEEL =>
                {
                    let delta = (wp >> 16) as i16;
                    if preview_covers(&shared, &screens[index], (x, y))
                    {
                        if let Some(preview) = &mut shared.preview
                        {
                            preview.wheel(delta, &devices, &mut painter);
                        }
                        continue;
                    }
                    // `--tuning`：Ctrl/Shift+滚轮调整浮层选中的键；未按修饰键时原样落到正式滚动路径。
                    if crate::native_ui::render::tuning::enabled()
                    {
                        let ctrl = unsafe { GetAsyncKeyState(0x11) } < 0;
                        let shift = unsafe { GetAsyncKeyState(0x10) } < 0;
                        if (ctrl || shift)
                            && let Some(hovered) = screens[index].hovered.clone()
                            && let Some(component_id) = shared.s.components.iter().find(|component| component.instance_id == hovered).map(|component| component.component_id.clone())
                        {
                            let params = screens[index].scene_cache.params();
                            if let Some(changed) = crate::native_ui::render::tuning::wheel(&component_id, &shared.p, &params, delta, ctrl, shift)
                            {
                                if changed
                                {
                                    screens[index].dirty = true;
                                }
                                continue;
                            }
                        }
                    }
                    // 围栏内容区：滚轮滚动成员列表（旧页面由内容容器 overflow 滚动）。
                    // 先只改本地快照让画面跟手，停手后再合并成一次布局事务（见循环顶部的 flush）。
                    if let Some((fence_id, next)) = fence_wheel_target(&shared, &screens[index], (x, y), delta)
                    {
                        shared.apply_fence_scroll(&mut screens[index], fence_id, next);
                        continue;
                    }
                    // 门户列表独立滚动：指针在门户内容盒内时只改该门户的滚动偏移。
                    if let Some((portal_id, _, layout, _)) = shared.portal_under(&screens[index], (x, y))
                    {
                        let step = delta as f32 / 120.0 * 3.0 * layout.row_height;
                        if let Some(content) = shared.session.content.as_mut()
                        {
                            let next = (content.portal_scroll(&portal_id) - step).clamp(0.0, layout.scroll_max);
                            content.portals_mut().set_scroll(&portal_id, next);
                        }
                        screens[index].dirty = true;
                        continue;
                    }
                    shared.control_step(&mut screens[index], (x, y), ControlInput::Wheel(delta));
                }
                WM_KILLFOCUS =>
                {
                    let screen = &mut screens[index];
                    let focus = unsafe { GetFocus() };
                    if focus != screen.hwnd
                    {
                        let owner = shared.menu.as_ref().and_then(|menu| menu.screen.monitor.as_deref());
                        let close_menu = menu_host_lost_focus(owner, &screen.monitor, screen.hwnd, focus);
                        deactivate(&mut shared, screen, close_menu);
                    }
                }
                WM_CAPTURECHANGED | WM_CANCELMODE =>
                {
                    // 捕获改派不一定是用户取消：左键仍按下且有未结束的手势时保留手势；
                    // 捕获已不在本窗口才抢回一次，抢不到才按取消收尾。
                    if msg == WM_CAPTURECHANGED
                    {
                        let tracked = screens[index].tile_press.is_some() || screens[index].tile_drag.is_some() || screens[index].session.press.is_some() || screens[index].drag.is_some() || screens[index].session.marquee.is_some() || screens[index].session.scroll_drag.is_some() || screens[index].fence_scroll_drag.is_some();
                        match capture_change_action(unsafe { GetAsyncKeyState(0x01) } < 0, tracked, unsafe { GetCapture() } == screens[index].hwnd)
                        {
                            CaptureAction::Keep => continue,
                            CaptureAction::Recapture =>
                            {
                                let _ = unsafe { SetCapture(screens[index].hwnd) };
                                if unsafe { GetCapture() } == screens[index].hwnd
                                {
                                    continue;
                                }
                                crate::log_warn!("原生常驻：鼠标捕获被系统改派且抢回失败，按取消收尾（msg={msg:#x}）");
                            }
                            CaptureAction::Clean =>
                            {}
                        }
                    }
                    let screen = &mut screens[index];
                    if let Some((items, pointer, target)) = screen.drag.take()
                    {
                        let _ = unsafe { ReleaseCapture() };
                        shared.commit_item_drag(&screen.monitor, items, pointer, target);
                    }
                    screen.session.press = None;
                    screen.tile_press = None;
                    screen.tile_drag = None;
                    shared.set_cross_preview(None);
                    screen.session.marquee = None;
                    screen.session.scroll_drag = None;
                    screen.fence_scroll_drag = None;
                    if let Some((instance, _)) = screen.session.pressed_control.take()
                        && let Some(content) = shared.session.content.as_ref()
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
                    // 系统默认激活已拒绝；所有右键先显式交接宿主键盘，覆盖层与 Shell 菜单都不再依赖默认激活。
                    focus_context_menu_host(screen.hwnd, &mut last_foreground, takeover_guard.shell, &mut show_desktop_layer);
                    let hit = screen.hits.hit(x, y);
                    if let Some((portal, view, _, region)) = shared.portal_under(screen, (x, y))
                        && let Some((row, request)) = portal_row_menu(&portal, &view, region, &screen.monitor, (x, y))
                    {
                        if let Some(content) = shared.session.content.as_mut()
                        {
                            content.portals_mut().select(&portal, Some(row));
                        }
                        screen.dirty = true;
                        if let Some(app) = shared.app.clone()
                        {
                            std::thread::spawn(move || {
                                use tauri::Manager as _;
                                let items = app.state::<crate::backend::platform::shell::DesktopItemState>();
                                let runtime = app.state::<Arc<crate::backend::app::host::DesktopHostRuntime>>();
                                if let Err(error) = crate::backend::commands::folder_portal::execute_show_folder_portal_menu(&items, &runtime, request)
                                {
                                    crate::log_warn!("原生常驻：门户条目菜单失败：{error}");
                                }
                            });
                        }
                        continue;
                    }
                    // 菜单必须使用本次点击后的选择，而不是上一次选中的文件。
                    let target = match hit.as_ref()
                    {
                        Some(hit) if matches!(hit.region, HitRegion::Member(_)) || hit.kind == TargetKind::Item =>
                        {
                            let ctrl = unsafe { GetAsyncKeyState(0x11) } < 0;
                            let shift = unsafe { GetAsyncKeyState(0x10) } < 0;
                            let commands = screen.session.context_select(&screen.hits, hit, ctrl, shift);
                            shared.apply_session_commands(screen, commands);
                            let ids = screen.session.selection.ids();
                            if !open_reference(hit).is_some_and(|id| ids.iter().any(|selected| selected == id))
                            {
                                continue;
                            }
                            crate::contracts::WorkspaceContextMenuTarget::Items { item_ids: ids.to_vec() }
                        }
                        Some(hit) if hit.kind == TargetKind::Fence => crate::contracts::WorkspaceContextMenuTarget::Fence { fence_id: hit.id.clone() },
                        _ => crate::contracts::WorkspaceContextMenuTarget::Background,
                    };
                    let reference = hit.as_ref().and_then(open_reference).map(str::to_string);
                    // 按旧 WebView 的三分法：空白与快捷方式走系统原生菜单（追加产品命令），
                    // 格子（组件/围栏本体）走自绘覆盖菜单。前者由 Shell 执行系统动词，
                    // 后者只有产品命令，用自绘才不会为了几个开关去弹一个系统菜单。
                    let shell_menu = menu_route(hit.as_ref().map(|hit| (&hit.kind, &hit.region))) == MenuRoute::Shell;
                    // 格子（组件 / 门户）用自绘菜单：系统菜单没有这些产品动作。
                    if !shell_menu && let Some(instance) = hit.as_ref().filter(|hit| matches!(hit.kind, TargetKind::Component | TargetKind::Portal)).map(|hit| hit.id.clone())
                    {
                        // 菜单按格子类型逐项还原旧界面：公共外观与折叠组 + 各格子自己的业务项，
                        // 折叠显示值读**保存的**偏好（悬停临时展开只影响呈现），与旧 `DesktopTileBase` 同一组。
                        let row_name = shared.collect_row_under(screen, (x, y)).and_then(|row| shared.session.content.as_ref()?.collect_name(row));
                        let (entries, target) = if let Some(name) = row_name
                        {
                            (vec![MenuEntry::danger("collect-remove-item", "移除收集项")], MenuTarget::CollectItem { instance, name: name.to_owned() })
                        }
                        else
                        {
                            (shared.tile_menu_entries(&instance), MenuTarget::Tile(instance))
                        };
                        if shared.open_menu(entries, target, (x, y), screen.menu_screen(), &mut painter, &devices)
                        {
                            screen.dirty = true;
                            continue;
                        }
                    }
                    if shell_menu && let Some(app) = shared.app.clone()
                    {
                        let monitor_id = screen.monitor.clone();
                        let (client_x, client_y) = (f64::from(x), f64::from(y));
                        std::thread::spawn(move || {
                            use tauri::Manager as _;
                            let items = app.state::<crate::backend::platform::shell::DesktopItemState>();
                            let workspace = app.state::<crate::backend::features::workspace::WorkspaceState>();
                            // 运行时注册的是 Arc<DesktopHostRuntime>（headless 返回 Arc），按值类型取会 panic。
                            let runtime = app.state::<std::sync::Arc<crate::backend::app::host::DesktopHostRuntime>>();
                            match crate::backend::commands::desktop_item::execute_show_workspace_context_menu(&app, &items, &workspace, &runtime, monitor_id.clone(), target, client_x, client_y)
                            {
                                Ok(_) => request_repaint_screen(&monitor_id),
                                Err(error) => crate::log_warn!("原生常驻：打开原生右键菜单失败：{}", error.message),
                            }
                        });
                        continue;
                    }
                    // 诊断路径与领域菜单（围栏、桌面背景）：自绘菜单只列产品命令。
                    // 菜单文案按保存的折叠位算：悬停临时展开写在内存快照里，先在副本上还原再出计划。
                    let mut saved_scene = shared.s.clone();
                    let mut transient = shared.hover_expand.clone();
                    release_hover_expand(&mut saved_scene, &mut transient);
                    match crate::backend::commands::workspace_menu::menu_plan(&saved_scene, target)
                    {
                        Ok(plan) =>
                        {
                            // 分组、勾选与配色全部来自计划；分隔线跳过首项与连续重复，不出现空组或双线。
                            // 围栏计划里的三个选择入口挂二级菜单（悬停/点击/右方向键展开）；其余计划保持单层。
                            let entries = if plan.fence_id.is_some()
                            {
                                fence_menu_entries(&plan, &saved_scene)
                            }
                            else
                            {
                                plan_menu_entries(&plan.commands)
                            };
                            if shared.open_menu(entries, MenuTarget::Workspace { reference, plan: Some(plan) }, (x, y), screen.menu_screen(), &mut painter, &devices)
                            {
                                screen.dirty = true;
                            }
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
                            if let Some(content) = shared.session.content.as_mut()
                            {
                                content.portals_mut().enter(&portal_id, row);
                            }
                            screens[index].dirty = true;
                        }
                        else if let Some(content) = shared.session.content.as_ref()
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
                        && let Some(name) = shared.session.content.as_ref().and_then(|content| content.available_collect_name(row).map(str::to_string))
                        && let Some(app) = shared.app.clone()
                    {
                        // 建 WebView 窗要等 Tauri 主线程；在这里同步调用会把整个桌面层的消息循环冻住。
                        shared.opened += 1;
                        let label = name.clone();
                        let monitor_id = screen.monitor.clone();
                        std::thread::spawn(move || {
                            if let Err(error) = crate::backend::commands::collect::execute_open_collect_item(&app, name)
                            {
                                crate::log_warn!("原生常驻：打开收集项失败，条目={label}，原因={error}");
                            }
                            request_repaint_screen(&monitor_id);
                        });
                        continue;
                    }
                    // 双击围栏标题文本：打开重命名编辑窗（旧界面 h2 双击入口）。
                    // 只认标题文本盒：按钮（折叠/排序/布局）与轨道间隙的双击保持原行为；悬浮标题未呈现时也不接管。
                    if let Some(hit) = screen.hits.hit(x, y)
                        && hit.kind == TargetKind::Fence
                        && hit.region == HitRegion::Header
                        && let Some(title_rect) = super::workspace_scene::fence_title_rect(&shared.s, &shared.p, screen.desktop, &hit.id, &screen.scene_cache.params())
                        && title_rect.contains(x, y)
                        && (fence_title_mode(&shared.s, &hit.id) != crate::contracts::TileTitleMode::Hover || shared.titles.presented(&hit.id))
                    {
                        let (desktop, dpi, offset_px) = (screen.desktop, screen.dpi, screen.work_offset);
                        shared.start_fence_rename(&hit.id.clone(), &screen.monitor, desktop, dpi, offset_px);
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
                    // `--tuning`：数字键选择浮层里的键，Tab 循环切换；只在悬停组件时接管。
                    if crate::native_ui::render::tuning::enabled()
                        && let Some(hovered) = screens[index].hovered.clone()
                        && let Some(component_id) = shared.s.components.iter().find(|component| component.instance_id == hovered).map(|component| component.component_id.clone())
                    {
                        let params = screens[index].scene_cache.params();
                        let forward = unsafe { GetKeyState(0x10) } >= 0;
                        let handled = match wp as u16
                        {
                            0x31..=0x39 => crate::native_ui::render::tuning::select_index(&params, &component_id, (wp as u16 - 0x31) as usize),
                            0x09 => crate::native_ui::render::tuning::cycle_selected(&params, &component_id, forward),
                            _ => false,
                        };
                        if handled
                        {
                            screens[index].dirty = true;
                            continue;
                        }
                    }
                    // `--tuning`：Ctrl+Shift+C 把本帧覆盖偏离写成 `{"ui":{...}}`，写剪贴板并由浮层标注结果。
                    if crate::native_ui::render::tuning::enabled() && wp as u16 == 0x43 && unsafe { GetKeyState(0x11) } < 0 && unsafe { GetKeyState(0x10) } < 0
                    {
                        let params = screens[index].scene_cache.params();
                        let json = crate::native_ui::render::tuning::copy_patch(&params);
                        crate::log_info!("调参补丁：{json}");
                        screens[index].dirty = true;
                        continue;
                    }
                    // Ctrl+A：焦点在收集箱里时按内容全选，否则按焦点范围全选桌面项目。
                    if wp == 0x41 && unsafe { GetKeyState(0x11) } < 0 && shared.menu.is_none()
                    {
                        let focused = screens[index].session.focus.focused_id().map(str::to_string); // 焦点容器身份。
                        if focused.as_deref().is_some_and(|id| shared.session.content.as_mut().is_some_and(|content| content.select_all_collect(id)))
                        {
                            screens[index].dirty = true;
                            continue;
                        }
                        let screen = &mut screens[index];
                        let commands = screen.session.select_all(&screen.hits); // 只读命中图，选择与播报在会话内判定。
                        if commands.is_empty()
                        {
                            continue;
                        }
                        shared.apply_session_commands(screen, commands);
                        continue;
                    }
                    // Esc 取消进行中的格子手势：只清状态不提交（旧页面 pointercancel 同义）。
                    // 输入队列里 `wp` 是原始 `usize`（不是 `WPARAM`），与下方子菜单取键一致按 `u16` 读。
                    if wp as u16 == 0x1B
                    {
                        let screen = &mut screens[index];
                        if cancel_tile_gesture(&mut screen.tile_press, &mut screen.tile_drag)
                        {
                            let _ = unsafe { ReleaseCapture() };
                            shared.set_cross_preview(None);
                            screen.dirty = true;
                            continue;
                        }
                    }
                    if shared.menu.is_some()
                    {
                        // 二级菜单打开时键盘先归二级：← / Esc 收回一级，↑/↓ 在二级内移动，Enter 执行。
                        if shared.menu.as_ref().is_some_and(|menu| menu.child.is_some())
                        {
                            let key = wp as u16;
                            let mut close_child = key == 0x25; // VK_LEFT
                            let mut child_choice = None;
                            let mut child_highlight = false;
                            if !close_child && let Some(layer) = shared.menu.as_mut().and_then(|menu| menu.child.as_mut())
                            {
                                match layer.model.key(key)
                                {
                                    Some(MenuEvent::Activated(id)) => child_choice = Some(id),
                                    Some(MenuEvent::Closed(_)) => close_child = true,
                                    Some(MenuEvent::Highlight(_, _)) => child_highlight = true,
                                    Some(MenuEvent::OpenChild(_)) | None =>
                                    {}
                                }
                            }
                            if let Some(choice) = child_choice
                            {
                                shared.activate_menu_entry(MenuEntryOrigin::Child, &choice, &mut painter, &devices);
                                screens[index].dirty = true;
                            }
                            else if close_child
                            {
                                // 只收二级，一级保持打开（旧基线 ArrowLeft/Escape 逐级关闭）。
                                shared.close_child_menu();
                                shared.repaint_menu(&mut painter, &devices);
                                screens[index].dirty = true;
                            }
                            else if child_highlight
                            {
                                shared.repaint_child_menu(&mut painter, &devices);
                            }
                            continue;
                        }
                        // 菜单在本窗口的键盘轨道上：状态机仍在 Shared，重画落在置顶弹层窗口里。
                        let mut close = false;
                        let mut choice = None;
                        let mut highlight = false;
                        let mut open_child = None;
                        if let Some(menu) = shared.menu.as_mut()
                        {
                            match menu.root.model.key(wp as u16)
                            {
                                Some(MenuEvent::Activated(id)) => choice = Some(id),
                                Some(MenuEvent::Closed(_)) => close = true,
                                Some(MenuEvent::Highlight(_, _)) => highlight = true,
                                Some(MenuEvent::OpenChild(index)) => open_child = Some(index),
                                None =>
                                {}
                            }
                        }
                        if let Some(choice) = choice
                        {
                            shared.activate_menu_entry(MenuEntryOrigin::Root, &choice, &mut painter, &devices);
                            screens[index].dirty = true;
                        }
                        else if close
                        {
                            shared.close_menu();
                            screens[index].dirty = true;
                        }
                        else if let Some(child_index) = open_child
                        {
                            // 右方向键在父项上展开二级（旧基线键盘路径）。
                            shared.open_child_menu(child_index, &mut painter, &devices);
                            screens[index].dirty = true;
                        }
                        else if highlight
                        {
                            shared.repaint_menu(&mut painter, &devices);
                        }
                        continue;
                    }
                    let screen = &mut screens[index];
                    // 键盘消息按本线程队列状态读取修饰键；异步实时键态可能在批量消息处理前已松开，误把 Ctrl/Shift 组合降级。
                    let ctrl = unsafe { GetKeyState(0x11) } < 0;
                    let shift = unsafe { GetKeyState(0x10) } < 0;
                    // 菜单键/Shift+F10：给键盘焦点桌面项目打开与右键同源的 Shell 菜单；不移动用户指针。
                    // 焦点项不在原选择集合里时先把它单选为当前目标，已在多选里则保留整组。
                    let selection = screen.session.selection.ids().to_vec();
                    let focused = screen.session.focus.focused_id().map(str::to_string);
                    if let Some((target, (menu_x, menu_y))) = keyboard_context_menu_request(wp as u16, lp, shift, &screen.hits, focused.as_deref(), &selection)
                    {
                        if !selection.iter().any(|id| Some(id.as_str()) == focused.as_deref())
                            && let Some(id) = focused.clone()
                            && screen.session.selection.click_identity(id, false, |_, _| None)
                        {
                            shared.refresh_hits(screen);
                            announce_desktop(screen.hwnd, &selection_summary(screen.session.selection.ids()));
                        }
                        screen.dirty = true;
                        if let Some(app) = shared.app.clone()
                        {
                            let monitor_id = screen.monitor.clone();
                            std::thread::spawn(move || {
                                use tauri::Manager as _;
                                let items = app.state::<crate::backend::platform::shell::DesktopItemState>();
                                let workspace = app.state::<crate::backend::features::workspace::WorkspaceState>();
                                let runtime = app.state::<std::sync::Arc<crate::backend::app::host::DesktopHostRuntime>>();
                                match crate::backend::commands::desktop_item::execute_show_workspace_context_menu(&app, &items, &workspace, &runtime, monitor_id.clone(), target, f64::from(menu_x), f64::from(menu_y))
                                {
                                    Ok(_) => request_repaint_screen(&monitor_id),
                                    Err(error) => crate::log_warn!("原生常驻：键盘打开原生右键菜单失败：{}", error.message),
                                }
                            });
                        }
                        else
                        {
                            crate::log_warn!("原生常驻：键盘菜单请求缺少正式应用上下文，未打开 Shell 菜单");
                        }
                        continue;
                    }
                    // Ctrl+空格：切换焦点桌面项目的选择状态；焦点在不可选择的容器/组件上时不拦原按键。
                    if wp as u16 == 0x20
                        && ctrl
                        && lp & (1 << 30) == 0
                        && let Some(target) = screen.session.focus.focused_id().map(str::to_string)
                        && screen.hits.entries().into_iter().any(|entry| entry.id == target && entry.kind == TargetKind::Item)
                    {
                        let changed = screen.session.selection.click_identity(target, true, |_, _| None);
                        if changed
                        {
                            shared.refresh_hits(screen);
                            screen.dirty = true;
                            let text = selection_summary(screen.session.selection.ids());
                            announce_desktop(screen.hwnd, &text);
                        }
                        continue;
                    }
                    // Delete：把当前选择集合移入回收站（旧 WebView 的 Del 语义）。删除走 Shell
                    // IFileOperation，放后台线程，桌面消息循环不等文件操作；结果由 Shell 变化协调回传。
                    if let Some(ids) = delete_request(wp as u16, screen.session.selection.ids())
                    {
                        if let Some(app) = shared.app.clone()
                        {
                            let next_focus = next_focus_after_delete(&screen.hits, screen.session.focus.focused_id(), &ids);
                            screen.session.selection.clear();
                            // 焦点项也在删除集合里时立刻交给相邻存活项；不能把已删除对象留成 1px 焦点描边。
                            screen.session.focus.set(next_focus);
                            shared.refresh_hits(screen);
                            screen.dirty = true;
                            announce_desktop(screen.hwnd, &selection_summary(&[]));
                            let monitor_id = screen.monitor.clone();
                            std::thread::spawn(move || {
                                use tauri::Manager;
                                let state = app.state::<crate::backend::platform::shell::DesktopItemState>();
                                let workspace = app.state::<crate::backend::features::workspace::WorkspaceState>();
                                match crate::backend::commands::desktop_item::execute_delete_desktop_items(&state, &workspace, ids, false)
                                {
                                    Ok(result) =>
                                    {
                                        crate::log_info!("原生常驻：已移入回收站，{}", result.message);
                                        request_repaint_screen(&monitor_id);
                                    }
                                    Err(error) => crate::log_warn!("原生常驻：删除失败：{}", error.message),
                                }
                            });
                        }
                        continue;
                    }
                    // F2：只有焦点在围栏上才打开标题重命名编辑窗（旧界面标题 F2 入口）；桌面项目不再响应桌面级 F2。
                    if wp as u16 == 0x71
                        && shared.rename_edit.is_none()
                        && let Some(fence_id) = f2_fence_rename_target(&shared.s, screen.session.focus.focused_id())
                    {
                        let (desktop, dpi, offset_px) = (screen.desktop, screen.dpi, screen.work_offset);
                        shared.start_fence_rename(&fence_id, &screen.monitor, desktop, dpi, offset_px);
                        continue;
                    }
                    let reverse = unsafe { GetKeyState(0x10) } < 0;
                    if let Some(id) = screen.session.focus.focused_id()
                        && shared.s.components.iter().any(|c| c.instance_id == id && c.component_id == "official.music-control")
                        && !shared.s.tile_appearances.get(&format!("component:{id}")).is_some_and(|a| a.collapsed)
                        && let Some(content) = &mut shared.session.content
                    {
                        let current = content.music_focus.as_ref().filter(|(tile, _)| tile == id).map(|(_, i)| *i);
                        if wp as u16 == 0x09
                        {
                            let order = if reverse { [2, 1, 0] } else { [0, 1, 2] };
                            let next = order.into_iter().find(|i| content.music.button_enabled(*i) && current.is_none_or(|old| if reverse { *i < old } else { *i > old }));
                            content.music_focus = next.map(|i| (id.to_string(), i));
                            screen.dirty = true;
                            if next.is_some()
                            {
                                continue;
                            }
                        }
                        else if matches!(wp as u16, 0x0D | 0x20)
                            && let Some(control) = current.and_then(|i| content.music_control(i))
                        {
                            // 只处理首次按下；自动重复不能在命令返回后再次发往播放器。
                            if lp & (1 << 30) == 0
                                && let Some(music) = &mut shared.music
                                && music.execute(&control, content)
                            {
                                screen.dirty = true;
                            }
                            continue;
                        }
                    }
                    if wp as u16 == 0x0D && lp & (1 << 30) == 0
                    {
                        // 回车：焦点是桌面项目时打开它（焦点在围栏上不猜成员）。
                        if let Some(id) = screen.session.focus.focused_id().map(str::to_string)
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
                        && screen.session.focus.apply(action, &screen.hits, None).is_some()
                    {
                        // 方向键与 Windows 基线一致：移动焦点并把选择收束到目标；Ctrl/Shift 分别保留与扩选。
                        if !matches!(action, FocusAction::Next | FocusAction::Previous)
                        {
                            let focused = screen.session.focus.focused_id().map(str::to_string);
                            screen.session.selection.keyboard_focus(&screen.hits, focused.as_deref(), ctrl, reverse);
                        }
                        shared.focus_changes += 1;
                        shared.refresh_hits(screen);
                        screen.dirty = true;
                        // 读屏：键盘焦点移动时报出格子名称（焦点与选择分离，这里只报焦点）。
                        let text = screen.session.focus.focused_id().map(|id| format!("焦点：{}", focus_label(&shared.s, id))).unwrap_or_else(|| "焦点：工作区".into());
                        announce_desktop(screen.hwnd, &text);
                    }
                }
                _ =>
                {}
            }
            let cost = message_started.elapsed().as_millis();
            if cost > diag_max_msg
            {
                diag_max_msg = cost;
                diag_max_msg_kind = msg;
            }
        }
        // Tauri 事件推送：工作区/插件/设置变化重建场景，应用快照变化只重绘。
        // 本地布局事务（折叠、拖动落位、菜单命令）刚提交的新快照：当帧换进绘制场景，
        // 这些入口不经过命令层、没有事件可等，不换就会「点了要等一秒才动」。
        if let Some(next) = shared.pending_adopt.take()
        {
            // 内容层只认快照状态（天气档位/来源/城市、标题模式等）：状态变了就重读内容，
            // 否则菜单动作已经落盘、画面却停在上一次内容，直到别的事件凑巧触发重载。
            let state_changed = shared.s.components.len() != next.components.len() || shared.s.components.iter().any(|old| next.components.iter().find(|new| new.instance_id == old.instance_id).is_none_or(|new| new.state != old.state || new.state_version != old.state_version));
            shared.s = next;
            reapply_hover_expand(&mut shared.s, &mut shared.hover_expand, shared.hover_expand_suppressed.as_deref());
            // 本地滚轮位置可能比刚采纳的快照更新：把还没落盘的滚轮值贴回，避免画面弹回旧位置。
            if let Some((fence_id, scroll_top, _)) = shared.fence_scroll_pending.as_ref()
                && let Some(fence) = shared.s.fences.iter_mut().find(|fence| fence.id == *fence_id)
            {
                fence.scroll_top = f64::from(*scroll_top);
            }
            if let Some(runtime) = &mut shared.music
            {
                runtime.configure(&shared.s, &shared.p);
            }
            for screen in screens.iter_mut()
            {
                shared.refresh_hits(screen);
                screen.dirty = true;
            }
            if state_changed
            {
                // 组件状态只影响天气视图与场景类内容（时钟/收集视图/调试计数）。
                request_reload_kinds(crate::native_ui::render::content::RELOAD_WEATHER | crate::native_ui::render::content::RELOAD_SCENE);
            }
        }
        // 系统右键菜单选中的「重命名」：按项目当前命中几何定位编辑窗，名称仍等 Shell 成功后更新。
        if let Some(item_id) = PENDING_RENAME_ITEM.lock().unwrap_or_else(|error| error.into_inner()).take()
        {
            if shared.rename_edit.is_some()
            {
                crate::log_info!("原生常驻：已有重命名编辑窗，忽略新的重命名请求，项目={item_id}");
            }
            else if let Some(index) = screens.iter().position(|screen| desktop_item_name_rect(&shared.s, &screen.hits, &item_id, &shared.p).is_some())
            {
                let Some(rect) = screens.get(index).and_then(|screen| desktop_item_name_rect(&shared.s, &screen.hits, &item_id, &shared.p))
                else
                {
                    continue;
                };
                let Some(screen) = screens.get(index)
                else
                {
                    continue;
                };
                let title = desktop_item_title(&item_id, thumbs.as_ref());
                let (monitor, dpi, offset_px) = (screen.monitor.clone(), screen.dpi, screen.work_offset);
                shared.start_desktop_item_rename(&item_id, &title, rect, &monitor, dpi, offset_px);
            }
            else
            {
                crate::log_warn!("原生常驻：找不到可重命名的桌面项目，项目={item_id}");
            }
        }
        // 系统右键菜单选中的门户项目「重命名」：票据身份按打开菜单前的基线核验，泵线程不查盘，只按内存会话/滚动/几何定位。
        let verified_portals = std::mem::take(&mut *VERIFIED_PORTAL_RENAMES.lock().unwrap_or_else(|error| error.into_inner()));
        for ticket in verified_portals
        {
            if shared.rename_edit.is_some()
            {
                crate::log_info!("原生常驻：已有重命名编辑窗，忽略新的重命名请求，门户={}，项目={}", ticket.portal_id, ticket.name);
                continue;
            }
            let located = screens.iter().enumerate().find_map(|(index, screen)| {
                let content = shared.session.content.as_ref()?;
                portal_item_name_box(&shared.s, &shared.p, content, &screen.monitor, screen.desktop, &ticket).map(|(rect, font_size)| (index, rect, font_size))
            });
            if let Some((index, rect, font_size)) = located
            {
                if let Some(screen) = screens.get(index)
                {
                    let (monitor, dpi, offset_px) = (screen.monitor.clone(), screen.dpi, screen.work_offset);
                    shared.start_portal_item_rename(ticket, rect, font_size, &monitor, dpi, offset_px);
                }
            }
            else
            {
                crate::log_warn!("原生常驻：找不到可重命名的门户项目（已离开、滚出或门户已变化），门户={}，项目={}", ticket.portal_id, ticket.name);
            }
        }
        if let Some(ticket) = crate::backend::commands::folder_portal::take_portal_rename_request()
        {
            if shared.rename_edit.is_some()
            {
                crate::log_info!("原生常驻：已有重命名编辑窗，忽略新的重命名请求，门户={}，项目={}", ticket.portal_id, ticket.name);
            }
            else
            {
                // 仅用票据携带的菜单前基线做身份比对，必须放在后台线程；不要重新采集并把新对象当基线。
                std::thread::spawn(move || {
                    if portal_ticket_still_current(&ticket)
                    {
                        VERIFIED_PORTAL_RENAMES.lock().unwrap_or_else(|error| error.into_inner()).push(ticket);
                        wake_pump();
                    }
                    else
                    {
                        crate::log_warn!("原生常驻：门户项目已变化，不打开重命名编辑窗，门户={}，项目={}", ticket.portal_id, ticket.name);
                    }
                });
            }
        }
        // 后台 Shell 返回的门户重命名回执：只有确认成功才立即改本地门户行，并请求目录重读核对磁盘事实。
        let completed_portals = std::mem::take(&mut *PENDING_PORTAL_RENAMES.lock().unwrap_or_else(|error| error.into_inner()));
        if !completed_portals.is_empty()
        {
            let mut refresh = false;
            for done in &completed_portals
            {
                if done.confirmed && apply_portal_rename_confirmed(&mut shared, done)
                {
                    crate::log_info!("原生常驻：门户项目已重命名，门户={}，{} → {}", done.portal_id, done.old_name, done.new_name);
                    for screen in screens.iter_mut()
                    {
                        screen.dirty = true;
                    }
                }
                refresh |= shared.session.content.is_some();
            }
            if refresh
            {
                // 与目录事件相同的既有重读路径：不等 60 秒轮询，也不依赖桌面 Shell 通知。
                request_reload_kinds(crate::native_ui::render::content::RELOAD_PORTAL);
            }
        }
        if let Some((revision, facts, folders)) = FACTS_READY.lock().unwrap_or_else(|error| error.into_inner()).take()
            && revision == FACTS_LATEST.load(Ordering::SeqCst)
            && let Some(thumbs) = thumbs.as_mut()
        {
            // 只换内存：新文件立即有真正图标，绘制路径仍只读缓存；过期版本不换。
            thumbs.adopt_prepared(facts, folders);
            for screen in &mut screens
            {
                screen.dirty = true;
            }
        }
        // 调参覆盖变化（文件保存/滚轮调整）：让逐块缓存整体失效，下一帧用新快照重画。
        let next_tuning = crate::native_ui::render::tuning::revision();
        if next_tuning != tuning_revision
        {
            tuning_revision = next_tuning;
            // 调参覆盖会改角色差值：先刷新内容里的字号快照，再按新参数重装各屏。
            if let Some(content) = &mut shared.session.content
            {
                content.apply_display_preferences(&shared.p);
            }
            for screen in screens.iter_mut()
            {
                sync_screen_scene(&mut screen.scene_cache, &mut screen.dirty, &shared.p);
            }
        }
        let (push_reload, push_repaint) = take_pushes();
        let requested = std::mem::take(&mut *SCREEN_REPAINTS.lock().unwrap_or_else(|e| e.into_inner()));
        for screen in &mut screens
        {
            screen.dirty |= requested.contains(&screen.monitor);
        }
        if COLLECT_THUMBS_DIRTY.swap(false, Ordering::SeqCst)
        {
            RELOAD_KINDS.fetch_or(crate::native_ui::render::content::RELOAD_COLLECT, Ordering::SeqCst);
            reload_pending = true;
        }
        reload_pending |= push_reload;
        let next_preferences = PENDING_PREFERENCES.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(next) = next_preferences
        {
            if painter.apply_theme_font(shared.app.as_ref(), &next)?
            {
                for screen in &mut screens
                {
                    screen.frames.invalidate();
                    screen.music_motion.clear();
                }
            }
            reload_pending |= shared.p.folder_portal_enabled != next.folder_portal_enabled;
            let plugins_changed = shared.p.plugin_directory != next.plugin_directory || shared.p.theme_plugin_id != next.theme_plugin_id || shared.p.desktop_appearance != next.desktop_appearance;
            shared.p = next;
            if let Some(content) = &mut shared.session.content
            {
                content.apply_display_preferences(&shared.p);
            }
            if plugins_changed
            {
                shared.plugins = std::cell::RefCell::new(PluginStage::load(&shared.s, &shared.p, None));
            }
            shared.dismiss_transients();
            if let Some(preview) = &mut shared.preview
            {
                preview.set_theme(&shared.p);
            }
            if let Some(runtime) = &mut shared.music
            {
                runtime.configure(&shared.s, &shared.p);
            }
            for screen in &mut screens
            {
                shared.refresh_hits(screen);
                sync_screen_scene(&mut screen.scene_cache, &mut screen.dirty, &shared.p);
            }
        }
        if ACCENT_CHANGED.swap(false, Ordering::SeqCst)
        {
            // 主题缓存键含有效 accent；场景块键不含，必须整屏失效，否则 focus/menu 仍用旧色。
            if let Some(preview) = &mut shared.preview
            {
                preview.set_theme(&shared.p);
            }
            for screen in &mut screens
            {
                sync_screen_scene(&mut screen.scene_cache, &mut screen.dirty, &shared.p);
            }
        }
        // 后台重载结果：接管场景、内容、插件与命中，全部在桌面线程上做廉价替换。
        let finished = reload_rx.try_recv().ok();
        let applied_generation = finished.as_ref().and_then(|_| in_flight_generation.take());
        if let Some((kinds, payload)) = finished
        {
            reload_in_flight = false;
            match payload
            {
                // 读取失败：把这次的类别位放回，下一次通知会连同它一起重读，状态不被锁住。
                None =>
                {
                    RELOAD_KINDS.fetch_or(kinds, Ordering::SeqCst);
                }
                // 只有「比当前更旧」的结果才丢弃：在途期间的新通知会另起一轮，不能因此把这一批永远丢掉
                // （桌面被成片通知刷屏时，旧逻辑会把每一批都判成过期，新文件一直进不了场景）。
                Some(p) if p.scene.revision < shared.s.revision =>
                {
                    RELOAD_KINDS.fetch_or(p.kinds, Ordering::SeqCst);
                    reload_pending = true;
                }
                Some(payload) =>
                {
                    let adopted_at = Instant::now();
                    shared.s = payload.scene;
                    reapply_hover_expand(&mut shared.s, &mut shared.hover_expand, shared.hover_expand_suppressed.as_deref());
                    // 后台重载同样不能盖掉还没落盘的滚轮位置（写盘有 150ms 合并窗口）。
                    if let Some((fence_id, scroll_top, _)) = shared.fence_scroll_pending.as_ref()
                        && let Some(fence) = shared.s.fences.iter_mut().find(|fence| fence.id == *fence_id)
                    {
                        fence.scroll_top = f64::from(*scroll_top);
                    }
                    let mut partial = payload.content;
                    let kinds = payload.kinds;
                    let portal_rename_resolutions = payload.portal_rename_resolutions;
                    if kinds & crate::native_ui::render::content::RELOAD_SCENE != 0 && painter.apply_theme_font(shared.app.as_ref(), &shared.p)?
                    {
                        for screen in &mut screens
                        {
                            screen.frames.invalidate();
                            screen.music_motion.clear();
                            invalidate_screen_scene(&mut screen.scene_cache, &mut screen.dirty);
                        }
                    }
                    // 只刷新收集时不动悬停/预览/插件/命中几何；结构、天气与门户变化才需要收起与重建。
                    if kinds & (crate::native_ui::render::content::RELOAD_SCENE | crate::native_ui::render::content::RELOAD_COLLECT | crate::native_ui::render::content::RELOAD_PORTAL) != 0
                    {
                        shared.hover.hide();
                        if let Some(state) = &mut shared.preview
                        {
                            state.hide();
                        }
                        preview_anchor = None;
                    }
                    // 只合并这次真正重读过的类别：音乐、时钟、收集、门户等未变内容原样保留；
                    // 显示偏好统一套在合并结果上，保留的块也跟着字号/图片宽度变化。
                    match shared.session.content.as_mut()
                    {
                        Some(content) =>
                        {
                            // 后台刷新线程已裁决哪些旧确认名已被这份快照核对（看到最终名，或磁盘最终名真实缺失/回退）；泵线程只按裁决清理纯内存历史。
                            content.portals_mut().resolve_authoritative_renames(&portal_rename_resolutions);
                            content.merge_kinds(&mut partial, payload.kinds);
                            content.apply_display_preferences(&shared.p);
                            // 正式宿主：门户导航与重试只置 Loading 并唤醒后台重读。
                            content.portals_mut().defer_reads(|| request_reload_kinds(crate::native_ui::render::content::RELOAD_PORTAL));
                            // 次序保护：只有「快保存发生时在途的那一批」返回时才贴回已采纳正文，
                            // 这样外部对同一文件的后续编辑仍能在之后的批次里生效，不会被永久覆盖。
                            if let Some(bodies) = replay_after_reload(stale_replay.take(), applied_generation)
                            {
                                for (name, text) in &bodies
                                {
                                    content.apply_collect_saved(name, text);
                                }
                            }
                            // 天气同理：在途那批重读的投影是旧的，返回后把已采纳的事件重贴一次。
                            if let Some(forecasts) = replay_after_reload(stale_weather.take(), applied_generation)
                            {
                                // 同批内按绑定各贴一次：A1、B1 两条都重贴，不会被后一条覆盖。
                                for forecast in forecasts.values()
                                {
                                    content.apply_weather_event(&shared.s, shared.p.font_size, forecast);
                                }
                            }
                        }
                        None =>
                        {
                            partial.apply_display_preferences(&shared.p);
                            partial.portals_mut().defer_reads(|| request_reload_kinds(crate::native_ui::render::content::RELOAD_PORTAL));
                            shared.session.content = Some(partial);
                        }
                    }
                    if let Some(runtime) = &mut shared.music
                    {
                        runtime.configure(&shared.s, &shared.p);
                    }
                    // 插件舞台只随场景类变化（标题/实例/主题）；天气或收集单独刷新不重建插件。
                    if kinds & crate::native_ui::render::content::RELOAD_SCENE != 0
                    {
                        shared.plugins = std::cell::RefCell::new(PluginStage::load(&shared.s, &shared.p, None));
                    }
                    // 卡片高度随天气/收集/场景变化；门户本身尺寸不变，但命中区里带着「门户当前目录」这个投放目标，
                    // 导航到别的子目录后必须重发，否则投放会按上一次发布的旧目录真实移动文件。
                    let hits_changed = hits_follow_reload(kinds);
                    for screen in screens.iter_mut()
                    {
                        if let Some(id) = screen.session.focus.focused_id().map(str::to_string)
                            && !focus_survives(&shared.s, &id)
                        {
                            screen.session.focus.set(None);
                        }
                        if hits_changed
                        {
                            shared.refresh_hits(screen);
                        }
                        screen.dirty = true;
                    }
                    shared.reloads += 1;
                    diag_reload_ms = diag_reload_ms.max(adopted_at.elapsed().as_millis());
                    pending_frame = Some((adopted_at, kinds, take_notice(), reload_spawned_at.take()));
                    pending_paint_left = screens.len(); // 采纳后所有屏都标脏，逐屏尝试绘制直到有可见提交或全部同帧。
                    // Explorer 可能在 Shell 变化后把图标重新显示出来：按事件确认后再压一次。
                    if takeover_guard.reassert_hidden()
                    {
                        recompose_desktop_layer(&screens, takeover_guard.shell);
                    }
                }
            }
        }
        // 菜单刚关掉：按真实指针重新收敛悬停临时展开。指针仍压在这个格子上就保持（刚打开自动展开开关时还会补展开），
        // 指向别处才还原——不要求用户额外移动鼠标，也不是轮询（只在菜单关闭事件后跑一次）。
        if std::mem::take(&mut shared.hover_expand_resettle) && shared.menu.is_none()
        {
            let covered_owner = shared.preview.as_ref().filter(|preview| preview.is_over_cursor()).and_then(PreviewState::owner);
            let target = cursor_target(&screens);
            if step_hover_expand(&mut shared.s, &mut shared.hover_expand, &mut shared.hover_expand_suppressed, target.as_deref(), covered_owner).0
            {
                shared.focus_request = shared.hover_expand.as_ref().map(|(id, _)| id.clone());
                for screen in screens.iter_mut()
                {
                    shared.refresh_hits(screen);
                    screen.dirty = true;
                }
            }
        }
        if !reload_in_flight && std::mem::take(&mut reload_pending)
        {
            reload_in_flight = true;
            reload_generation += 1;
            in_flight_generation = Some(reload_generation);
            reload_spawned_at = Some(Instant::now());
            let portal_targets = shared.session.content.as_ref().map(|content| content.portal_navigation_targets()).unwrap_or_default();
            let portal_rename_watches = shared.session.content.as_mut().map(|content| content.portals_mut().pending_rename_watches()).unwrap_or_default();
            spawn_reload(reload_tx.clone(), shared.app.clone(), shared.s.clone(), shared.p.clone(), take_reload_kinds(), portal_targets, portal_rename_watches);
        }
        // 收集正文即时投影：保存成功的那一份先落到画面，不等广播回来的全量重载。
        // `apply_collect_saved` 返回 false 表示条目不可识别或正文过大——退回一次后台读取，
        // 且这一批不再重试（避免「一次保存反复重读」）。
        let pending_saves = take_collect_saved();
        if !pending_saves.is_empty()
        {
            let mut fallback = false;
            if let Some(content) = shared.session.content.as_mut()
            {
                for (name, text) in &pending_saves
                {
                    fallback |= !content.apply_collect_saved(name, text);
                }
            }
            else
            {
                fallback = true;
            }
            if fallback
            {
                request_reload_kinds(crate::native_ui::render::content::RELOAD_COLLECT);
            }
            else
            {
                // 采纳成功：若此刻已有在途重读，那批结果返回时要把它贴回
                // （只有这一批，避免永久覆盖外部后续编辑）。
                if let Some(generation) = in_flight_generation
                {
                    stale_replay = Some((generation, pending_saves.clone()));
                }
                for screen in screens.iter_mut()
                {
                    screen.dirty = true;
                }
            }
        }
        // 权威天气事件：同一份预报直接贴到内容层，两个呈现位共用一份来源与城市，
        // 不靠广播回来的全量重载，也不读盘。
        let forecasts = take_weather_forecasts();
        if !forecasts.is_empty()
            && let Some(content) = shared.session.content.as_mut()
        {
            // 每个绑定各自生效：不同来源/城市的相邻事件都在这一批里，不会被"只留最新一封"吞掉。
            let applied = forecasts.iter().map(|forecast| content.apply_weather_event(&shared.s, shared.p.font_size, forecast)).fold(false, |any, hit| any | hit);
            if applied
            {
                // 若此刻有在途重读，那批结果里的天气投影是旧的：按绑定累积最新事件，返回后按同一代号成组重贴。
                // 新的批次会重置累积（旧批次的记录作废），所以后续配置变化/错误仍能生效。
                if let Some(generation) = in_flight_generation
                {
                    remember_weather_batch(&mut stale_weather, generation, &forecasts);
                }
                for screen in screens.iter_mut()
                {
                    screen.dirty = true;
                }
            }
        }
        if push_reload || push_repaint
        {
            for screen in screens.iter_mut()
            {
                screen.dirty = true;
            }
        }
        if let (Some(music), Some(content)) = (&mut shared.music, &mut shared.session.content)
            && music.update(content, shared.p.music_spectrum_bars)
        {
            // 频谱只算动画帧：遮挡、暂停或提交变慢时可以跳过，不能把用户操作挤在它后面。
            for screen in &mut screens
            {
                if shared.p.music_enabled && shared.s.components.iter().any(|c| c.component_id == "official.music-control" && c.projection_monitor_id.as_deref().unwrap_or(&c.monitor_id) == screen.monitor && tile_collapsed(&shared.s, &c.instance_id) != Some(true))
                {
                    screen.music_frame_due.get_or_insert(screen.music_next_allowed);
                }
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
        // 时钟按秒刷新：文字变化才重绘，避免每秒空转全量绘制。
        if last_clock.elapsed() >= Duration::from_secs(1)
        {
            last_clock = Instant::now();
            if let Some(content) = shared.session.content.as_ref()
                && content.update_clock(&shared.p)
            {
                // 时钟只改文字、不移动任何命中区域：这里不重建命中图，只标脏重绘，
                // 避免每秒把全屏命中图重算一遍（旧写法每秒对每屏 refresh_hits）。
                for screen in screens.iter_mut()
                {
                    if shared.p.clock_enabled && shared.s.components.iter().any(|c| c.component_id == "official.local-clock" && c.projection_monitor_id.as_deref().unwrap_or(&c.monitor_id) == screen.monitor && tile_collapsed(&shared.s, &c.instance_id) != Some(true))
                    {
                        screen.request_motion_frame();
                    }
                }
            }
        }
        // 预览窗空闲超过 60 秒即销毁（与诊断路径同一判定）。
        if preview_anchor.is_some_and(|(index, _, _)| crate::backend::platform::windows::refresh_policy::is_paused(&screens[index].monitor))
        {
            shared.hover.hide();
            if let Some(state) = &mut shared.preview
            {
                state.hide();
            }
            preview_anchor = None;
        }
        if shared.hover.take_due(start.elapsed().as_millis() as u64)
            && let Some((index, row, pointer)) = preview_anchor
        {
            let screen = &screens[index];
            let row_hit = shared.collect_row_hit(screen, pointer);
            let same = row_hit.as_ref().and_then(|(id, current)| shared.session.content.as_ref()?.collect_name(*current).map(|name| (*current, format!("{id}:{name}"))));
            if same.as_ref().is_some_and(|(n, key)| *n == row && Some(key.as_str()) == shared.hover.target())
                && let Some(card) = shared.content_preview(row)
            {
                let owner = row_hit.map(|(id, _)| id);
                if shared.preview.is_none()
                {
                    shared.preview = Some(PreviewState::new(&shared.p));
                }
                if let Some(state) = &mut shared.preview
                {
                    // 预览覆盖区内只保留它所属格子的 hover；被盖住的其它格子不接输入。
                    if let Err(e) = state.show_owned(owner, &card, screen.work_dip, pointer, screen.dpi, screen.work_offset, &devices, &mut painter)
                    {
                        crate::log_warn!("预览：{e}");
                    }
                }
            }
        }
        if let Some(state) = &mut shared.preview
        {
            let animated = if shared.p.follow_system_reduced_motion
            {
                shared.system_animated
            }
            else
            {
                shared.p.interface_animations
            };
            state.finish_decode(&devices, &mut painter, animated);
            state.advance_animation(Instant::now(), &devices, &mut painter, animated);
        }
        if shared.preview.as_ref().is_some_and(PreviewState::idle_expired)
            && let Some(state) = shared.preview.as_mut()
        {
            state.hide();
            // 若之前的离窗由预览接续，预览到期后再按真实指针复核展开状态。
            shared.hover_expand_resettle = true;
        }
        reap_drag(&mut shared.drag_pause);
        if pump_resident_messages()
        {
            // 独立顶层宿主不再随 Explorer 父窗销毁；只有应用显式关闭会销毁宿主并产生 WM_QUIT。
            // 若宿主确已失效且旧 Shell 也不可发现，则仍按桌面层丢失转整组重建；否则按正常关闭退出。
            let screens_gone = screens.iter().any(|screen| !unsafe { IsWindow(Some(screen.hwnd)) }.as_bool());
            let old_shell_gone = screens_gone && !discover_shell_desktop().is_ok_and(|current| current.explorer_host == takeover_guard.shell.explorer_host && current.def_view == takeover_guard.shell.def_view && current.list_view == takeover_guard.shell.list_view);
            if old_shell_gone
            {
                crate::log_warn!("原生常驻：独立应用层窗口失效且旧 Explorer 桌面壳不可发现，重建整套常驻窗口");
                exit = "shell-change";
            }
            else
            {
                exit = "closed";
            }
            break;
        }
        for screen in &mut screens
        {
            tick_drop_scroll(&mut shared, screen, Instant::now());
        }
        // 折叠/展开（含悬停自动展开）把工作区焦点交给该格子：置顶、描边与更实的背景都跟随焦点，
        // 只改桌面层内部的格子焦点，不激活 OS 窗口，也不把后台抢焦点范围扩大到其它程序。
        if let Some(id) = shared.focus_request.take()
        {
            let monitor = object_monitor(&shared.s, &id).map(str::to_string);
            for screen in screens.iter_mut()
            {
                if monitor.as_deref() != Some(screen.monitor.as_str()) || screen.session.focus.focused_id() == Some(id.as_str())
                {
                    continue;
                }
                screen.session.focus.set(Some(id.clone()));
                shared.focus_changes += 1;
                shared.refresh_hits(screen);
                screen.dirty = true;
            }
        }
        // 只改内容几何的动作（门户列表/平铺、内容会话）要求重建命中图：与绘制重新同源。
        if std::mem::take(&mut shared.hits_request)
        {
            for screen in screens.iter_mut()
            {
                shared.refresh_hits(screen);
                screen.dirty = true;
            }
        }
        // 门户当前目录就是投放目标目录：输入批处理完（导航消息已生效）就按新目录重发命中区，
        // 不等后台目录读取完成，否则界面已显示新目录、拖放仍按上一份合法但过期的目录移动真实文件。
        // 逐屏比较：哪屏发布的是旧目录就只刷哪屏。
        let portal_dirs = shared.portal_dirs();
        for screen in screens.iter_mut()
        {
            if screen.portal_dirs != portal_dirs
            {
                shared.refresh_hits(screen);
                screen.dirty = true;
            }
        }
        // 跨屏预览切换的事件驱动重绘：旧目标屏与新目标屏都在这里补一次脏标记。
        // 旧屏擦除优先：一轮只画一屏，若把它排在轮转顺序后面，旧屏会带着上一个框多留一帧，
        // 看起来就是「两屏同时有预览」。所以这里直接把起点挪到最需要擦掉的那一屏。
        let mut erase_priority = None;
        for monitor in std::mem::take(&mut shared.cross_dirty)
        {
            if let Some(index) = screens.iter().position(|screen| screen.monitor == monitor)
            {
                screens[index].dirty = true;
                erase_priority.get_or_insert(index);
            }
        }
        if let Some(index) = erase_priority
        {
            next_screen = index;
        }
        // 逐屏重绘：共享数据只读，窗口与宿主各自可变。
        // 输入优先：一次迭代最多画一屏，绘制再慢也不会把消息泵饿死（合成提交在窗口被遮挡时会明显变慢）。
        let anim_now = Instant::now();
        let count = screens.len();
        for offset in 0..count
        {
            let index = (next_screen + offset) % count;
            let screen = &mut screens[index];
            let visible = unsafe { IsWindowVisible(screen.hwnd) }.as_bool();
            let paused = crate::backend::platform::windows::refresh_policy::is_paused(&screen.monitor);
            let header = shared.titles.next_due(index, start, screen.next_frame);
            let due = screen.animation_due(header);
            if !visible || paused
            {
                if !screen.resume_pending && due.is_some()
                {
                    diag_skipped += 1;
                    if !screen.dirty
                    {
                        pending_frame = None;
                        pending_paint_left = 0;
                    }
                }
                screen.resume_pending |= due.is_some();
                screen.motion_due = None;
                screen.music_frame_due = None;
            }
            else if std::mem::take(&mut screen.resume_pending)
            {
                screen.motion_due = Some(anim_now);
                screen.music_frame_due = Some(anim_now);
            }
            if frame_due(anim_now, screen.dirty, screen.animation_due(header), visible, paused, screen.next_frame).is_none_or(|due| due > anim_now)
            {
                continue;
            }
            let animate = if shared.p.follow_system_reduced_motion { shared.system_animated } else { shared.p.interface_animations };
            shared.titles.sample(index, start.elapsed().as_millis() as u64, animate);
            let painted_at = Instant::now();
            let painted = match paint_screen(&shared, screen, &mut painter, &devices, thumbs.as_ref())
            {
                Ok(painted) => painted,
                Err(super::host::FrameFailure::Content(error)) =>
                {
                    crate::log_warn!("原生常驻：保留 {} 旧画面，本帧内容无效：{}", screen.monitor, error);
                    screen.dirty = false;
                    screen.motion_due = None;
                    screen.music_frame_due = None;
                    false
                }
                Err(device) => return Err(device.into()),
            };

            let paint_cost = painted_at.elapsed().as_millis();
            // [时序] 一条通知到用户真正看见的完整链路：通知、读取合并、采纳、首帧各一段，缺哪段就查哪段。
            if painted
            {
                pending_paint_left = 0;
                if let Some((adopted, kinds, notice, spawned)) = pending_frame.take()
                {
                    crate::log_info!("[时序] 通知→首帧={:?} 通知→采纳={:?} 读取合并={:?} 采纳→绘制={}ms 本帧绘制={}ms 显示器={} 类别={:#04x}", notice.map(|at| at.elapsed().as_millis()), notice.map(|at| adopted.saturating_duration_since(at).as_millis()), spawned.map(|at| at.elapsed().as_millis()), adopted.elapsed().as_millis(), paint_cost, screen.monitor, kinds);
                }
            }
            else if pending_frame.is_some()
            {
                pending_paint_left = pending_paint_left.saturating_sub(1);
                if pending_paint_left == 0
                {
                    pending_frame = None; // 全部屏尝试后没有任何可见提交：这不是可归因于该通知的首帧，丢弃采样。
                }
            }
            // 合成提交变慢时先把动画帧降频，避免「每帧都卡」把输入拖死。
            if paint_cost > 120
            {
                screen.anim_slow_until = Instant::now() + Duration::from_millis(400);
            }
            diag_paint_ms = diag_paint_ms.max(paint_cost);
            shared.paints += u64::from(painted);
            diag_paints += u64::from(painted);
            next_screen = (index + 1) % count;
            break;
        }
        // 悬停级联：父项停满 200ms 后展开二级（旧基线定时器）；打开后一级父项底色也要重画。
        if shared.advance_menu_cascade(&mut painter, &devices)
        {
            shared.menu_dirty = true;
        }
        // 菜单行顶焦点条展开中：只标脏菜单弹层逐帧重画，不借桌面整屏重绘；播完后的收尾帧也由此落定。
        if shared.menu_focus_wait(Instant::now()).is_some()
        {
            shared.menu_dirty = true;
        }
        // 菜单弹层独立重画：它不占桌面宿主的脏帧，悬停/键盘高亮变化只标 `menu_dirty`。
        if shared.menu_dirty
        {
            shared.repaint_menu(&mut painter, &devices);
            shared.repaint_child_menu(&mut painter, &devices);
        }
        // [诊断-卡顿] 每 3 秒一行：卡住时对比这行读数就能定位是消息、绘制还是暂停策略。
        diag_iters += 1;
        if diag_last.elapsed() >= Duration::from_secs(3)
        {
            let paused: Vec<bool> = screens.iter().map(|screen| crate::backend::platform::windows::refresh_policy::is_paused(&screen.monitor)).collect();
            let dirty: Vec<bool> = screens.iter().map(|screen| screen.dirty).collect();
            let per_screen: Vec<_> = screens.iter().zip(&mut last_paints).map(|(screen, last)| {
                let frames = screen.paints - *last;
                *last = screen.paints;
                (&screen.monitor, frames)
            }).collect();
            let (commits, commit_total, commit_max) = super::host::take_commit_stats();
            crate::log_debug!("[卡顿] 迭代={diag_iters} 消息={diag_msgs} 最慢消息={diag_max_msg}ms(0x{diag_max_msg_kind:X}) 绘制={diag_paints} 逐屏={per_screen:?} 跳过={diag_skipped} 队列={} 脏={dirty:?} 暂停={paused:?} 最慢绘制={diag_paint_ms}ms 提交={commits}次/累计{commit_total}ms/最慢{commit_max}ms 重载={diag_reload_ms}ms 内容={diag_content_ms}ms", QUEUE.with_borrow(|queue| queue.len()));
            diag_last = Instant::now();
            diag_iters = 0;
            diag_msgs = 0;
            diag_paints = 0;
            diag_skipped = 0;
            diag_max_msg = 0;
            diag_max_msg_kind = 0;
            diag_paint_ms = 0;
            diag_reload_ms = 0;
            diag_content_ms = 0;
        }
        // 自有输入队列还有未处理项：窗口过程在上一轮泵消息时可能刚投递输入，
        // 而自有队列不在 MsgWaitForMultipleObjectsEx 的等待条件里，等满 16 ms 才处理就是白等。
        // 先处理队列，再决定要不要等。
        if QUEUE.with_borrow(|queue| !queue.is_empty())
        {
            continue;
        }
        // 有取图来源时等「结果落定」事件或消息，结果到达只标脏重绘，不轮询。
        // 没有动画要跟时拉长等待：输入消息本身会唤醒 MsgWait，不需要靠 16ms 空转保持响应。
        let now = Instant::now();
        // 显示桌面时桌面壳会被系统抬到普通窗口上方：前台事件可提前定向整组，哨兵位置确认实际模式，空闲时按节拍兜底。
        let foreground_hint = topology_watch::take_foreground_hint();
        show_desktop_layer.refresh(&layer_hwnds, takeover_guard.shell, foreground_hint);
        let mut wait_ms = IDLE_PUMP_MS;
        if let Some(left) = shared.hover.remaining_ms(start.elapsed().as_millis() as u64)
        {
            wait_ms = wait_ms.min(left as u32);
        }
        if let Some(remaining) = shared.preview.as_ref().and_then(|state| state.animation_wait_ms(now))
        {
            wait_ms = wait_ms.min(remaining);
        }
        for (index, screen) in screens.iter().enumerate()
        {
            if let Some(due) = screen.drop_dwell.deadline()
            {
                wait_ms = wait_ms.min(due.saturating_duration_since(now).as_millis() as u32);
            }
            if let Some(due) = screen.drop_scroll_due
            {
                wait_ms = wait_ms.min(due.saturating_duration_since(now).as_millis() as u32);
            }
            let header = shared.titles.next_due(index, start, screen.next_frame);
            let visible = unsafe { IsWindowVisible(screen.hwnd) }.as_bool();
            let paused = crate::backend::platform::windows::refresh_policy::is_paused(&screen.monitor);
            if let Some(due) = frame_due(now, screen.dirty, screen.animation_due(header), visible, paused, screen.next_frame)
            {
                // Win32 等待以整毫秒计；向下取整会在帧前最后一毫秒空转。
                let remaining = due.saturating_duration_since(now).as_nanos().div_ceil(1_000_000);
                wait_ms = wait_ms.min(remaining.min(u128::from(u32::MAX)) as u32);
            }
        }
        // 悬停级联有 200ms 期限：等待上限缩到剩余时间，空闲等待不能把展开拖成几百毫秒。
        if let Some((_, due)) = shared.menu.as_ref().and_then(|menu| menu.hover_due)
        {
            let remaining = due.saturating_duration_since(Instant::now()).as_millis().min(u128::from(wait_ms)) as u32;
            wait_ms = wait_ms.min(remaining);
        }
        // 菜单焦点条逐帧展开：等待上限压到一帧（约 16ms），空闲等待不能把 500ms 动画拖成几帧。
        if let Some(remaining) = shared.menu_focus_wait(now)
        {
            wait_ms = wait_ms.min((remaining.as_millis().min(16) as u32).max(1));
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
            unsafe {
                let _ = MsgWaitForMultipleObjectsEx(None, wait_ms, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            },
        }
    }
    shared.drag_pause.take(); // 先取消尚未交付的源，再拆除目标窗口。
    // 退出前把最后一笔围栏滚动落盘：滚轮后 150ms 内退出也不会丢位置。
    if let Some((fence_id, scroll_top, monitor_id)) = shared.fence_scroll_pending.take()
    {
        shared.commit_fence_scroll(&fence_id, scroll_top, &monitor_id);
    }
    let monitor_report: Vec<serde_json::Value> = screens.iter().map(|screen| serde_json::json!({ "id": screen.monitor, "hwnd": screen.hwnd.0 as usize, "size_px": [screen.desktop.surface.width(), screen.desktop.surface.height()], "dpi": screen.dpi.scale() * 96.0, "paints": screen.paints })).collect();
    let elapsed = start.elapsed().as_millis() as u64;
    let takeover_committed = takeover_guard.hidden;
    // 取图读数：hits 表示真实图标/缩略图已用于绘制，不是占位。
    let thumb_stats = thumbs.as_ref().map(|thumbs| {
        let stats = thumbs.stats();
        serde_json::json!({ "hits": stats.hits, "requested": stats.requested, "misses": stats.misses, "settled": stats.settled })
    });
    // 先停监听再恢复 Explorer：退出过程不再接收新的拓扑事件，监听线程的窗口/hook 随 Drop 释放。
    drop(show_desktop_layer);
    drop(_topology_watch);
    // 正常退出恢复 Explorer；Explorer 桌面层重建则先正常停止旧 guardian，再由重建后的实例接管。
    if exit == "shell-change"
    {
        takeover_guard.retire_for_rebuild();
    }
    else
    {
        takeover_guard.restore();
    }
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

/// 右键菜单类型：空白与快捷方式用 Windows 原生菜单，格子与围栏用自绘覆盖菜单。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum MenuRoute
{
    /// 交给 Shell：系统动词由 Explorer 执行，产品命令追加在后面。
    Shell,
    /// 自绘覆盖菜单：只有产品命令，不涉及文件操作。
    Overlay,
}

/// 按命中类型决定菜单归属；没有命中（点到缝隙）等同桌面空白。
fn menu_route(hit: Option<(&TargetKind, &super::input::HitRegion)>) -> MenuRoute
{
    match hit
    {
        // 围栏成员是真实桌面项目，与桌面图标同源：走系统 Shell 菜单，产品命令作为追加项。
        Some((_, super::input::HitRegion::Member(_))) => MenuRoute::Shell,
        Some((TargetKind::Fence | TargetKind::Component | TargetKind::Portal, _)) => MenuRoute::Overlay,
        _ => MenuRoute::Shell,
    }
}

#[cfg(test)]
mod tests
{
    use super::super::input::{blocked_by_higher_display, fence_commands_contain};
    use super::*;
    use crate::native_ui::render::input::display_owner;

    #[test]
    fn desktop_schedule_sleeps_until_work_and_coalesces_content()
    {
        let now = Instant::now();
        for (visible, paused) in [(true, false), (true, true), (false, false)]
        {
            assert_eq!(frame_due(now, false, None, visible, paused, now), None);
            let mut dirty = true;
            let mut frames = 0;
            for _ in 0..10
            {
                if frame_due(now, dirty, None, visible, paused, now) == Some(now)
                {
                    dirty = false;
                    frames += 1;
                }
            }
            assert_eq!(frames, 1);
        }
        assert_eq!(frame_due(now, false, Some(now), false, false, now), None);
    }

    #[test]
    fn desktop_schedule_caps_one_screen_and_skips_paused_frames()
    {
        use super::super::focus_bar::{BarSlot, ScreenMotion};
        let start = Instant::now();
        let mut motion = ScreenMotion::default();
        let mut due = Some(start);
        let mut frames = [0, 0];
        let mut next_frame = start;
        for ms in 0..=550
        {
            let now = start + Duration::from_millis(ms);
            for (screen, paused) in [false, true].into_iter().enumerate()
            {
                let wait = frame_due(now, false, if paused { Some(start) } else { due }, true, paused, next_frame);
                if paused { assert_eq!(wait, None); }
                if wait.is_some_and(|deadline| deadline <= now)
                {
                    frames[screen] += 1;
                    next_frame = now + FRAME_INTERVAL;
                    motion.bar(BarSlot::ItemHover, Some("item"), true, 500., now);
                    due = motion.next_due(now);
                }
            }
        }
        assert_eq!(frames, [31, 0]);
        assert_eq!(due, None);
    }

    #[test]
    fn rapid_hover_targets_share_one_screen_budget()
    {
        use super::super::focus_bar::{BarSlot, ScreenMotion};
        let mut motion = ScreenMotion::default();
        let start = Instant::now();
        let mut next = start;
        let mut frames = 0;
        for ms in 0..3000
        {
            let now = start + Duration::from_millis(ms);
            if frame_due(now, false, Some(now), true, false, next) == Some(now)
            {
                motion.bar(BarSlot::ItemHover, Some(&ms.to_string()), true, 500., now);
                frames += 1;
                next = now + FRAME_INTERVAL;
            }
        }
        assert!((1..=180).contains(&frames));
    }

    #[test]
    fn desktop_schedule_resumes_at_wall_time_without_replaying()
    {
        use super::super::focus_bar::{BarSlot, ScreenMotion};
        let start = Instant::now();
        let mut motion = ScreenMotion::default();
        motion.bar(BarSlot::ItemHover, Some("item"), true, 500., start);
        let next = start + FRAME_INTERVAL;
        assert_eq!(frame_due(start, false, motion.next_due(start), true, false, next), Some(next));
        assert_eq!(frame_due(next, false, Some(next), true, true, next), None);
        let resume = start + Duration::from_millis(700);
        assert_eq!(frame_due(resume, false, Some(resume), true, false, next), Some(resume));
        assert_eq!(motion.bar(BarSlot::ItemHover, Some("item"), true, 500., resume), (1., 1.));
        assert_eq!(motion.next_due(resume), None);
    }

    #[test]
    fn input_queue_keeps_edges_and_release_under_load()
    {
        let hwnd = HWND::default();
        for x in [1, 1, 2, 1]
        {
            enqueue_input(hwnd, WM_MOUSEMOVE, 0, x);
        }
        enqueue_input(hwnd, WM_LBUTTONDOWN, 1, 1);
        for x in 0..4096
        {
            enqueue_input(hwnd, WM_MOUSEMOVE, 1, x);
        }
        for msg in [WM_LBUTTONUP, WM_CANCELMODE, WM_KEYDOWN]
        {
            enqueue_input(hwnd, msg, 0, 0);
        }
        QUEUE.with_borrow_mut(|queue| {
            let events: Vec<_> = queue.drain(..).collect();
            assert_eq!(events.len(), 4103);
            assert_eq!(events[..3].iter().map(|e| e.3).collect::<Vec<_>>(), [1, 2, 1]);
            assert_eq!(events[4100..].iter().map(|e| e.1).collect::<Vec<_>>(), [WM_LBUTTONUP, WM_CANCELMODE, WM_KEYDOWN]);
        });
    }

    /// 三类右键目标各自走对菜单：空白与快捷方式交 Shell，格子与围栏自绘。
    #[test]
    fn context_menu_route_matches_old_webview_split()
    {
        use super::super::portal_tile::{PortalHit, PortalItem, PortalView};
        let view = PortalView { root: "root".into(), current: "sub".into(), items: vec![PortalItem { name: "目录".into(), is_dir: true }, PortalItem { name: "文件".into(), is_dir: false }], selected: Some(0), ..Default::default() };
        for (row, item) in view.items.iter().enumerate()
        {
            let (_, request) = portal_row_menu("门户一", &view, PortalHit::Row(row), "屏二", (8., 12.)).unwrap();
            assert_eq!(request.names, [item.name.clone()]);
            assert_eq!(request.portal_id, "门户一", "菜单请求保留门户身份供 rename 回执定位编辑目标");
            assert_eq!((request.current_path.as_str(), request.monitor_id.as_str(), request.client_x, request.client_y), ("sub", "屏二", 8., 12.));
        }
        assert!(portal_row_menu("门户一", &view, PortalHit::Row(2), "屏二", (0., 0.)).is_none());
        assert_eq!(menu_route(None), MenuRoute::Shell, "点到缝隙等同空白");
        assert_eq!(menu_route(Some((&TargetKind::Background, &super::super::input::HitRegion::Content))), MenuRoute::Shell);
        assert_eq!(menu_route(Some((&TargetKind::Item, &super::super::input::HitRegion::Content))), MenuRoute::Shell, "快捷方式走系统菜单");
        assert_eq!(menu_route(Some((&TargetKind::Fence, &super::super::input::HitRegion::Member("item.a".to_string())))), MenuRoute::Shell, "围栏成员与桌面图标同源，走系统菜单");
        assert_eq!(menu_route(Some((&TargetKind::Fence, &super::super::input::HitRegion::Content))), MenuRoute::Overlay, "围栏本体走自绘菜单");
        assert_eq!(menu_route(Some((&TargetKind::Component, &super::super::input::HitRegion::Content))), MenuRoute::Overlay, "格子走自绘菜单");
        assert_eq!(menu_route(Some((&TargetKind::Portal, &super::super::input::HitRegion::Content))), MenuRoute::Overlay);
    }

    /// 门户与组件的折叠入口分开：状态读各自的外观来源，命令写各自的领域入口。
    ///
    /// 旧 WebView 的门户「折叠 / 展开」是格子菜单项 → `set-folder-portal-appearance`；
    /// 把门户标识交给组件入口会被校验成「组件实例不存在」，菜单点了没反应。
    #[test]
    fn portal_and_component_collapse_use_their_own_entry()
    {
        let snapshot: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 2, "fences": [], "unclassifiedItems": [],
            "components": [{ "instanceId": "c1", "componentId": "official.collect-box", "monitorId": "A", "bounds": {"left":0,"top":0,"width":260,"height":300}, "stateVersion": 1, "state": {} }],
            "folderPortals": [{ "id": "p1", "rootPath": "C:\\资料", "monitorId": "A", "bounds": {"left":0,"top":0,"width":480,"height":360}, "zIndex": 0, "appearance": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": true, "autoExpand": false } }]
        }))
        .expect("折叠场景应可反序列化");
        assert_eq!(portal_collapsed(&snapshot, "p1"), Some(true), "门户折叠状态取实例外观");
        assert_eq!(portal_collapsed(&snapshot, "c1"), None, "组件不是门户");
        assert_eq!(tile_collapse_command(true, "p1", false), crate::contracts::WorkspaceCommand::SetFolderPortalAppearance { portal_id: "p1".to_string(), change: crate::contracts::TileAppearanceChange::Collapsed(false) });
        assert_eq!(tile_collapse_command(false, "c1", true), crate::contracts::WorkspaceCommand::SetTileAppearance { target: crate::contracts::WorkspaceFocusTarget::Component { component_id: "c1".to_string() }, change: crate::contracts::TileAppearanceChange::Collapsed(true) });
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
    fn data_arrival_wakes_an_idle_win32_pump()
    {
        let mut message = MSG::default();
        unsafe {
            let _ = PeekMessageW(&mut message, None, WM_NULL, WM_NULL, PM_NOREMOVE);
        }
        PUMP_THREAD.store(unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }, Ordering::Release);
        let _guard = PumpGuard;
        std::thread::spawn(wake_pump).join().unwrap();
        assert!(unsafe { PeekMessageW(&mut message, Some(HWND(-1isize as *mut _)), 0, 0, PM_REMOVE) }.as_bool());
        assert_eq!(message.message, WM_NULL);
    }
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

    /// 缩略图完成回调同时标脏桌面收集类别并请求浮岛收集卡重读；其它卡不被这次通知触发。
    #[test]
    fn collect_thumbnail_callback_marks_desktop_and_refreshes_island_collect_card_only()
    {
        let _wake_guard = super::super::island_runtime::lock_test_island_wake();
        let _alive = super::super::island_runtime::install_test_island_wake();
        let _ = super::super::island_runtime::take_test_collect_card_refreshes();
        COLLECT_THUMBS_DIRTY.store(false, Ordering::SeqCst);
        collect_thumbnail_changed();
        assert!(COLLECT_THUMBS_DIRTY.swap(false, Ordering::SeqCst), "桌面泵应收到独立的收集缩略图脏位");
        assert!(super::super::island_runtime::take_test_collect_card_refreshes() >= 1, "浮岛应收到收集卡重读请求");
        super::super::island_runtime::clear_test_island_wake();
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

    /// 正式宿主必须允许用户点击把它激活并接收键盘；它仍应是工具窗（不进任务栏）且不建立重定向表面。
    #[test]
    fn resident_host_is_activatable_by_explicit_user_click_without_taskbar_entry()
    {
        let style = resident_host_ex_style();
        assert_eq!((style & WS_EX_NOACTIVATE).0, 0, "WS_EX_NOACTIVATE 会让系统在点击时不激活宿主，WM_KEYDOWN 永远不进消息泵");
        assert_eq!((style & WS_EX_TOOLWINDOW).0, WS_EX_TOOLWINDOW.0);
        assert_eq!((style & WS_EX_NOREDIRECTIONBITMAP).0, WS_EX_NOREDIRECTIONBITMAP.0);
    }

    /// 鼠标激活由常驻循环在确认键盘焦点后显式完成；系统默认激活会把全屏宿主抬到普通窗口上方，必须先拒绝再交接。
    #[test]
    fn resident_host_defers_mouse_activation_to_guarded_focus_handoff()
    {
        let result = unsafe { proc(HWND::default(), WM_MOUSEACTIVATE, WPARAM(0), LPARAM(0)) };
        assert_eq!(result.0, MA_NOACTIVATE as isize, "默认 MA_ACTIVATE 会由系统直接把宿主升到普通窗口顶部；必须先返回 MA_NOACTIVATE，再在泵内确认焦点并恢复桌面层级");
    }

    /// 前台归属把同线程代理当作本应用激活，避免定时清理刚取得的键盘焦点；空句柄、异柄或已无代理时不能误判。
    #[test]
    fn foreground_belongs_to_host_activation_accepts_only_host_or_live_proxy()
    {
        let host = HWND(0x10 as *mut _);
        let proxy = HWND(0x20 as *mut _);
        let foreign = HWND(0x30 as *mut _);
        assert!(foreground_belongs_to_host_activation(host, host, proxy), "真实宿主仍是本应用激活");
        assert!(foreground_belongs_to_host_activation(proxy, host, proxy), "隐藏代理持有系统前台时仍属于本桌面会话");
        assert!(!foreground_belongs_to_host_activation(proxy, host, HWND::default()), "代理不可用或已销毁时不能按代理匹配");
        assert!(!foreground_belongs_to_host_activation(foreign, host, proxy), "外部应用前台不得被当作本应用激活");
        assert!(!foreground_belongs_to_host_activation(HWND::default(), host, proxy), "空前台不得匹配语义");
    }

    /// 显式键盘交接在代理有效时绝不把焦点交给真实宿主，避免 SetFocus(host) 激活并抬升全屏层；代理失效才回退。
    #[test]
    fn keyboard_focus_target_prefers_proxy_and_falls_back_to_host()
    {
        let host = HWND(0x10 as *mut _);
        let proxy = HWND(0x20 as *mut _);
        assert_eq!(keyboard_focus_target(host, proxy), proxy, "有效代理同时承接前台与键盘焦点，真实宿主不再成为焦点窗口");
        assert_eq!(keyboard_focus_target(host, HWND::default()), host, "代理不可用时回退真实宿主，不静默丢弃键盘焦点");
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
    fn fence_header_band_no_longer_toggles_collapse()
    {
        let fence = crate::native_ui::render::input::HitEntry::new("f", TargetKind::Fence, crate::native_ui::render::draw::Rect::new(0., 100., 200., 200.), 0., Vec::new(), 50, 1000, None);
        let item = crate::native_ui::render::input::HitEntry::new("c", TargetKind::Component, crate::native_ui::render::draw::Rect::new(300., 0., 100., 100.), 0., Vec::new(), 60, 1000, None);
        let scene = HitScene::new(vec![fence, item], None);
        let hit = |kind, region, entry| Hit { id: "f".into(), kind, region, entry };
        assert_eq!(is_fence_header_click(&scene, Some(&hit(TargetKind::Fence, HitRegion::Header, 0)), 120.), Some("f"));
        assert_eq!(is_fence_header_click(&scene, Some(&hit(TargetKind::Fence, HitRegion::Content, 0)), 110.), Some("f"), "命中图仍把顶部 28 DIP 归标题（供悬停/命中判定）");
        assert_eq!(is_fence_header_click(&scene, Some(&hit(TargetKind::Fence, HitRegion::Content, 0)), 180.), None, "内容区深处不算");
        assert_eq!(is_fence_header_click(&scene, Some(&hit(TargetKind::Fence, HitRegion::Member("m".into()), 0)), 105.), None);
        assert_eq!(is_fence_header_click(&scene, Some(&hit(TargetKind::Component, HitRegion::Content, 1)), 10.), None);
        assert_eq!(is_fence_header_click(&scene, None, 10.), None);
    }

    /// 热重载后的焦点保留：对象还在就保留，消失就清掉。
    #[test]
    fn focus_survives_only_when_object_still_exists()
    {
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "unclassifiedItems": [],
            "fences": [{ "id": "f", "title": "资料", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 200, "height": 120 }, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 120, "zIndex": 1 }]
        }))
        .unwrap();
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

    /// 围栏标题三枚按钮各分派一条生产命令：折叠/平铺一次单击各下一次，排序只报告命中索引
    /// （由调用方打开下拉菜单，不直接改状态），间隙/标题空白/按钮带外不下命令。
    /// 折叠与展开共用同一条按钮命令，切换语义在 `WorkspaceState` 事务里（已由 workspace 单测覆盖）。
    #[test]
    fn fence_header_buttons_dispatch_one_command_per_click()
    {
        #[derive(Default)]
        struct Spy
        {
            calls: Vec<(String, &'static str)>,
        }
        impl FenceHeaderSink for Spy
        {
            fn fence_collapse(&mut self, fence_id: &str) { self.calls.push((fence_id.to_string(), "collapse")); }
            fn fence_toggle_layout(&mut self, fence_id: &str) { self.calls.push((fence_id.to_string(), "layout")); }
        }
        let rect = crate::native_ui::render::draw::Rect::new(0., 0., 480., 360.);
        let mut spy = Spy::default();
        // 480 宽：工具列 398..474，三枚 24 DIP 按钮中心 462（折叠）、410（排序）、436（平铺）。
        assert_eq!(dispatch_fence_header_click(&mut spy, "f1", rect, 28., (462., 10.)), Some(FenceHeaderClick::Collapse));
        assert_eq!(dispatch_fence_header_click(&mut spy, "f1", rect, 28., (410., 10.)), Some(FenceHeaderClick::Sort), "排序按钮只报告命中，交给调用方开菜单");
        assert_eq!(dispatch_fence_header_click(&mut spy, "f1", rect, 28., (436., 10.)), Some(FenceHeaderClick::Layout));
        assert_eq!(spy.calls, vec![("f1".to_string(), "collapse"), ("f1".to_string(), "layout")], "排序不直接下命令；折叠与平铺各下一条");
        // 间隙（423）、标题空白（200）、按钮带下方（y=40）都不是按钮：不下命令。
        for point in [(423., 10.), (200., 10.), (410., 40.)]
        {
            assert_eq!(dispatch_fence_header_click(&mut spy, "f1", rect, 28., point), None, "非按钮点应返回 None：{point:?}");
        }
        assert_eq!(spy.calls.len(), 2, "非按钮点不得下命令");
        // 再次单击折叠：每次单击独立分派一次（折叠/展开由命令层按当前状态切换）。
        assert_eq!(dispatch_fence_header_click(&mut spy, "f1", rect, 28., (462., 10.)), Some(FenceHeaderClick::Collapse));
        assert_eq!(spy.calls.len(), 3, "重复单击各分派一次，不合并也不漏发");
        // 36 DIP 轨道（如标准字号 18 的围栏）：按钮仍 24×24，纵向居中下移到 y=8..32；旧轨道按钮上沿的 y=6 不再命中。
        assert_eq!(dispatch_fence_header_click(&mut spy, "f1", rect, 36., (462., 6.)), None, "轨道增高后按钮纵向居中");
        assert_eq!(dispatch_fence_header_click(&mut spy, "f1", rect, 36., (462., 20.)), Some(FenceHeaderClick::Collapse));
        assert_eq!(spy.calls.len(), 4, "高轨道按钮中心仍只下一条命令");
    }

    /// 排序下拉：只有「名称升序/名称降序/手动」三项，当前项打勾；菜单编号映射回三种状态，
    /// 锚点取排序按钮下沿（菜单从按钮下方展开，不遮按钮）。
    #[test]
    fn fence_sort_menu_lists_three_modes_and_checks_current()
    {
        use crate::contracts::FenceSortMode;
        let entries = fence_sort_menu_entries(FenceSortMode::NameDescending);
        assert_eq!(entries.len(), 3, "名称升序、名称降序、手动三项");
        let checked = |id: &str| entries.iter().any(|entry| matches!(entry, MenuEntry::Item { id: entry_id, checked: Some(true), .. } if entry_id == id));
        assert!(checked("sort-name-descending"), "当前项打勾");
        assert!(!checked("sort-name-ascending") && !checked("sort-none"), "只有当前项打勾");
        assert_eq!(fence_sort_choice("sort-name-ascending"), Some(FenceSortMode::NameAscending));
        assert_eq!(fence_sort_choice("sort-name-descending"), Some(FenceSortMode::NameDescending));
        assert_eq!(fence_sort_choice("sort-none"), Some(FenceSortMode::None));
        assert_eq!(fence_sort_choice("open"), None, "其它菜单编号不当作排序");
        let anchor = fence_sort_menu_anchor(crate::native_ui::render::draw::Rect::new(0., 0., 480., 360.), 28.);
        assert_eq!((anchor.0, anchor.1), (398., 28.), "排序按钮 x=398、下沿 y=28");
        assert_eq!(fence_sort_menu_anchor(crate::native_ui::render::draw::Rect::new(0., 0., 480., 360.), 36.), (398., 32.), "高轨道时菜单锚点跟随按钮下沿（8+24），不遮按钮");
    }

    /// 围栏外观菜单（标题显示方式 / 功能选项显示）：两组各两项、当前项打勾，编号只在本组里认。
    #[test]
    fn fence_appearance_menus_list_two_modes_and_check_current()
    {
        use crate::contracts::{TileButtonMode, TileTitleMode};
        let title = fence_title_mode_menu_entries(TileTitleMode::Hover);
        let labels: Vec<&str> = title
            .iter()
            .map(|entry| match entry
            {
                MenuEntry::Item { label, .. } | MenuEntry::Heading(label) => label.as_str(),
                MenuEntry::Separator => "-",
            })
            .collect();
        assert_eq!(labels, vec!["固定显示", "悬浮隐藏"], "标题显示方式按旧基线两项");
        let checked = |entries: &[MenuEntry], id: &str| entries.iter().any(|entry| matches!(entry, MenuEntry::Item { id: entry_id, checked: Some(true), .. } if entry_id == id));
        assert!(checked(&title, "title-mode-hover"), "当前项打勾");
        assert!(!checked(&title, "title-mode-fixed"), "只有当前项打勾");
        let button = fence_button_mode_menu_entries(TileButtonMode::Fixed);
        assert!(checked(&button, "button-mode-fixed"));
        assert!(!checked(&button, "button-mode-hover"));
        assert_eq!(fence_title_mode_choice("title-mode-fixed"), Some(TileTitleMode::Fixed));
        assert_eq!(fence_title_mode_choice("title-mode-hover"), Some(TileTitleMode::Hover));
        assert_eq!(fence_button_mode_choice("button-mode-fixed"), Some(TileButtonMode::Fixed));
        assert_eq!(fence_button_mode_choice("button-mode-hover"), Some(TileButtonMode::Hover));
        assert_eq!(fence_title_mode_choice("button-mode-fixed"), None, "两组编号不互相认");
        assert_eq!(fence_button_mode_choice("sort-none"), None, "排序编号不当作外观选择");
    }

    /// 外观命令：标题显示方式与功能选项显示都提交同一条 `SetTileAppearance`，目标必须是围栏而不是组件。
    #[test]
    fn fence_appearance_commands_target_the_fence()
    {
        use crate::contracts::{TileAppearanceChange, TileButtonMode, TileTitleMode, WorkspaceCommand, WorkspaceFocusTarget};
        assert_eq!(fence_appearance_command("f1", TileAppearanceChange::TitleMode(TileTitleMode::Hover)), WorkspaceCommand::SetTileAppearance { target: WorkspaceFocusTarget::Fence { fence_id: "f1".to_string() }, change: TileAppearanceChange::TitleMode(TileTitleMode::Hover) });
        assert_eq!(fence_appearance_command("f1", TileAppearanceChange::ButtonMode(TileButtonMode::Fixed)), WorkspaceCommand::SetTileAppearance { target: WorkspaceFocusTarget::Fence { fence_id: "f1".to_string() }, change: TileAppearanceChange::ButtonMode(TileButtonMode::Fixed) });
    }

    /// 围栏外观读取：没有外观记录时用 `TileAppearance` 默认值（标题固定、按钮悬停），有记录时读记录。
    #[test]
    fn fence_appearance_reads_shared_table_with_defaults()
    {
        use crate::contracts::{TileButtonMode, TileTitleMode};
        let mut scene: crate::contracts::WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "fences": [{ "id": "f", "title": "工作", "monitorId": "A", "projectionMonitorId": null, "projectionBounds": null, "bounds": { "left": 0, "top": 0, "width": 320, "height": 240 }, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 240, "zIndex": 1 }],
            "unclassifiedItems": [], "components": [], "folderPortals": []
        }))
        .expect("围栏场景");
        assert_eq!(fence_title_mode(&scene, "f"), TileTitleMode::Fixed, "缺省固定显示");
        assert_eq!(fence_button_mode(&scene, "f"), TileButtonMode::Hover, "缺省悬停显示");
        scene.tile_appearances.insert("fence:f".into(), serde_json::from_value(serde_json::json!({ "title": null, "titleMode": "hover", "buttonMode": "fixed", "collapsed": false, "autoExpand": true })).expect("外观"));
        assert_eq!(fence_title_mode(&scene, "f"), TileTitleMode::Hover, "读共享外观表");
        assert_eq!(fence_button_mode(&scene, "f"), TileButtonMode::Fixed);
    }

    /// 计划 → 菜单条目：勾选、禁用与危险配色照抄计划；分组线跳过首项与连续重复。
    #[test]
    fn plan_entries_keep_groups_and_skip_duplicate_separators()
    {
        use crate::backend::platform::windows::NativeMenuCommand;
        let command = |id: u32, label: &str, separator_before: bool| NativeMenuCommand { id, label: label.to_string(), enabled: true, checked: None, danger: false, separator_before };
        let entries = plan_menu_entries(&[command(1, "甲", true), command(2, "乙", true), command(3, "丙", false)]);
        assert_eq!(entries.len(), 4, "首项不补分隔线，连续两条只保留一条：{:?}", entries);
        assert!(matches!(entries[1], MenuEntry::Separator));
        assert!(matches!(entries[0], MenuEntry::Item { ref label, .. } if label == "甲"));
        // 空计划不产出菜单条目。
        assert!(plan_menu_entries(&[]).is_empty());
    }

    /// 收集箱排序/筛选菜单：旧条目顺序与标记（单选 ●、复选 ✓）、分组标题不可点且不进键盘候选；
    /// 选择推进里排序只改会话视图，筛选/重置标记为要写回组件 state。
    #[test]
    fn collect_menu_entries_and_choices_follow_the_old_menu()
    {
        let entries = collect_sort_menu_entries(CollectView::default());
        assert!(matches!(entries[0], MenuEntry::Item { ref label, radio: true, checked: Some(false), .. } if label == "按名称排序"), "升序单选在最前：{entries:?}");
        assert!(matches!(entries[1], MenuEntry::Item { ref label, radio: true, checked: Some(true), .. } if label == "按时间排序"), "默认按时间：{entries:?}");
        assert!(matches!(entries[3], MenuEntry::Heading(ref label) if label == "显示类型"), "显示类型是分组标题：{entries:?}");
        assert!(matches!(entries[4], MenuEntry::Item { ref label, checked: Some(true), radio: false, .. } if label == "文本"), "类型筛选是复选 ✓：{entries:?}");
        assert!(matches!(entries[6], MenuEntry::Item { ref label, checked: Some(true), radio: false, .. } if label == "媒体"), "媒体是独立内容类型：{entries:?}");
        assert!(matches!(entries[7], MenuEntry::Item { ref label, checked: Some(true), radio: false, .. } if label == "文件"), "文件筛选不再叫文件映射：{entries:?}");
        // 分组标题不可点、不进键盘候选：键盘从第一项开始。
        let work = super::super::draw::Rect::new(0., 0., 800., 600.);
        let mut menu = crate::native_ui::render::menu::MenuState::open(entries, (10., 10.), &MenuStyle::default(), work).expect("菜单应可布局");
        let heading = menu.layout.rows[3].rect;
        assert_eq!(menu.click(heading.x + 2., heading.y + 2.), None, "分组标题不可点");
        assert_eq!(menu.key(0x28), Some(MenuEvent::Highlight(None, 0)), "键盘从第一项开始，跳过标题");
        // 选择推进：排序会话内，不写回；筛选/重置要写回。
        let view = CollectView::default();
        assert_eq!(next_collect_view(view, collect_menu_choice("collect-sort-name").expect("排序编号")), (CollectView { sort: CollectSort::Name, ..view }, false));
        assert_eq!(next_collect_view(view, collect_menu_choice("collect-filter-image").expect("筛选编号")), (CollectView { filters: [true, false, true, true], ..view }, true));
        assert_eq!(next_collect_view(view, collect_menu_choice("collect-filter-media").expect("媒体筛选编号")), (CollectView { filters: [true, true, false, true], ..view }, true));
        assert_eq!(next_collect_view(view, collect_menu_choice("collect-filter-reset").expect("重置编号")), (CollectView { filters: [true, true, true, true], ..view }, true));
        assert!(collect_menu_choice("tile-toggle").is_none(), "非收集箱编号不当作命令");
    }

    /// 捕获改派策略：拖动中的重复 `WM_CAPTURECHANGED` 不能把手势清掉。
    /// - 左键按下且手势未结束：保留（捕获仍在本窗口时不重复 `SetCapture`，被抢走才抢回）；
    /// - 左键松开或没有手势：按取消收尾，避免松手事件丢失后卡在拖动态。
    #[test]
    fn capture_change_keeps_active_gestures_and_cleans_otherwise()
    {
        assert_eq!(capture_change_action(true, true, true), CaptureAction::Keep, "仍由本窗口捕获：保留手势且不重复 SetCapture");
        assert_eq!(capture_change_action(true, true, false), CaptureAction::Recapture, "捕获被抢走：手势还在时抢回");
        assert_eq!(capture_change_action(false, true, false), CaptureAction::Clean, "左键已松开：取消收尾");
        assert_eq!(capture_change_action(true, false, true), CaptureAction::Clean, "没有未结束手势：取消收尾");
        assert_eq!(capture_change_action(false, false, false), CaptureAction::Clean);
    }

    /// 手势升级与拖动阈值：
    /// - 格子移动/缩放与桌面项目拖动共用系统拖动阈值，越过才升级；不再有 250ms 长按门槛，
    ///   因此拖动一开始就按临时几何实时重排；
    /// - 阈值按单轴判定，任一轴过线即升级。
    #[test]
    fn drag_starts_at_system_threshold_without_hold_time()
    {
        let start = (100., 100.);
        let threshold = (4., 4.);
        let pending = || CollectPress { instance: "c1".into(), name: "收集记录".into(), names: vec!["收集记录".into()], origin: start, collapse_on_release: false };
        let mut press = Some(pending());
        assert_eq!(take_collect_drag(&mut press, true, (103., 101.)), None);
        assert_eq!(take_collect_drag(&mut press, true, (104., 101.)), Some(pending()));
        assert_eq!(take_collect_drag(&mut press, true, (105., 101.)), None);
        press = Some(pending());
        assert_eq!(take_collect_drag(&mut press, false, (110., 101.)), None);
        assert!(press.is_none());
        assert!(!pointer_exceeds(start, (103.9, 103.9), threshold), "未到系统阈值不升级");
        assert!(pointer_exceeds(start, (104.1, 100.), threshold), "横向过线即升级");
        assert!(pointer_exceeds(start, (100., 95.9), threshold), "纵向负向过线同样算");
    }

    /// 围栏标题工具列条带按 `fence_commands_rect` 划出：条带内不登记移动/缩放手势，条带外仍是标题带。
    #[test]
    fn fence_command_strip_is_not_a_gesture_zone()
    {
        use super::super::draw::Rect;
        let rect = Rect::new(100., 100., 400., 300.);
        let commands = super::super::workspace_scene::fence_commands_rect(rect, 28.);
        assert_eq!((commands.x, commands.y, commands.width, commands.height), (418., 104., 76., 24.), "工具列几何");
        assert!(fence_commands_contain(TargetKind::Fence, rect, 28., (450., 110.)), "按钮条带不触发移动");
        assert!(!fence_commands_contain(TargetKind::Fence, rect, 28., (300., 110.)), "标题文本区仍是标题带");
        assert!(!fence_commands_contain(TargetKind::Fence, rect, 28., (450., 140.)), "条带以下仍是内容区");
        assert!(!fence_commands_contain(TargetKind::Component, rect, 28., (450., 110.)), "组件不走围栏工具列");
        // 36 DIP 轨道：工具列下移到 (418,108,76,24)，按钮区跟随同一轨道；条带外的标题仍可移动。
        let high = super::super::workspace_scene::fence_commands_rect(rect, 36.);
        assert_eq!((high.x, high.y, high.width, high.height), (418., 108., 76., 24.), "高轨道工具列居中");
        assert!(fence_commands_contain(TargetKind::Fence, rect, 36., (450., 120.)), "高轨道按钮区不触发移动");
        assert!(!fence_commands_contain(TargetKind::Fence, rect, 36., (450., 106.)), "只按当前轨道而非 28 常量判定");
        // 手势入口也读命中条目的当前轨道：36 DIP 轨道下顶部 0..36 仍是移动带，不落回旧 28 DIP。
        let high_entry = crate::native_ui::render::input::HitEntry::new("fence", TargetKind::Fence, Rect::new(100., 100., 400., 300.), 36., Vec::new(), 50, 1000, None);
        assert_eq!(gesture_at(&[&high_entry], (200., 120.), |_| Some(false)), Some((0, TileGestureKind::Move)), "高轨道的 y=120（顶部 20 DIP）仍是标题移动带");
        assert_eq!(gesture_at(&[&high_entry], (200., 138.), |_| Some(false)), None, "超出当前轨道且在内容内部不登记移动");
    }

    /// 显示区遮挡：上层展开格子的显示矩形盖住下层标题拖拽带时，下层不能再接手势；
    /// 没被盖住的点仍归下层，矩形外的手柄带（无条目显示）也不受遮挡规则影响。
    #[test]
    fn higher_tile_display_blocks_lower_title_gesture()
    {
        use super::super::draw::Rect;
        use crate::native_ui::render::input::HitEntry;
        // 绘制顺序低 → 高：下层围栏的标题带（宽标题区）与上层展开格子的显示区重叠。
        let lower = HitEntry::new("lower", TargetKind::Fence, Rect::new(100., 100., 200., 200.), 28., Vec::new(), 50, 1000, None);
        let upper = HitEntry::new("upper", TargetKind::Component, Rect::new(120., 120., 200., 200.), 28., Vec::new(), 60, 1001, None);
        let entries = vec![&lower, &upper];
        // 指针在上层显示区内、同时落在下层标题带：命中归上层，下层标题拖拽被拦。
        let covered = (150., 130.);
        assert_eq!(HitScene::new(vec![lower.clone(), upper.clone()], None).hit(covered.0, covered.1).map(|hit| hit.id), Some("upper".into()), "命中图按绘制顺序取上层");
        let owner = display_owner(&entries, covered);
        assert_eq!(owner, Some(1), "显示区所有者是上层条目");
        assert!(blocked_by_higher_display(owner, 0), "下层围栏被上层显示区盖住");
        assert!(!blocked_by_higher_display(owner, 1), "上层自己可接手势");
        // 上层没盖住的点：下层仍能接标题带。
        let exposed = (110., 110.);
        let owner = display_owner(&entries, exposed);
        assert_eq!(owner, Some(0), "露出的区域归下层围栏");
        assert!(!blocked_by_higher_display(owner, 0), "没被盖住时下层可拖");
        // 矩形外（手柄带）没有任何显示区：遮挡规则不生效，仍按原手柄判定处理。
        let band = (95., 110.);
        let owner = display_owner(&entries, band);
        assert_eq!(owner, None, "手柄带不在显示矩形内");
        assert!(!blocked_by_higher_display(owner, 0), "手柄带不受显示区遮挡");
        // 空白仍归背景（框选/背景菜单照旧）：背景在最低层，不遮挡任何格子。
        let background = HitEntry::new("workspace-background", TargetKind::Background, Rect::new(0., 0., 800., 600.), 0., Vec::new(), 1, i32::MIN, None);
        let blank = (600., 500.);
        let entries = vec![&background, &lower, &upper];
        assert_eq!(HitScene::new(vec![background.clone(), lower.clone(), upper.clone()], None).hit(blank.0, blank.1).map(|hit| hit.kind), Some(TargetKind::Background), "空白仍命中背景");
        let owner = display_owner(&entries, blank);
        assert_eq!(owner, Some(0), "空白显示区归背景");
        assert!(!blocked_by_higher_display(owner, 1) && !blocked_by_higher_display(owner, 2), "背景不遮挡格子");
    }

    /// 围栏右键菜单的级联（生产路径）：计划里的三个选择入口挂成带二级的父项（子项勾选反映当前状态），
    /// 二级贴一级右沿展开、右侧放不下翻到左侧、顶部对齐父项行并夹在工作区内；三级组编号仍走既有解释入口。
    #[test]
    fn fence_menu_cascade_attaches_children_and_layout_follows_the_old_rules()
    {
        use super::super::draw::Rect;
        use crate::backend::commands::workspace_menu::menu_plan;
        use crate::contracts::{FenceSortMode, TileButtonMode, TileTitleMode, WorkspaceContextMenuTarget};
        let snapshot: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "unclassifiedItems": [], "components": [], "folderPortals": [],
            "fences": [{ "id": "f", "title": "资料", "monitorId": "A", "bounds": { "left": 40, "top": 40, "width": 320, "height": 240 }, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 240, "zIndex": 1 }]
        }))
        .expect("围栏场景应可反序列化");
        let plan = menu_plan(&snapshot, WorkspaceContextMenuTarget::Fence { fence_id: "f".into() }).expect("围栏菜单计划");
        let entries = fence_menu_entries(&plan, &snapshot);
        let children_of = |label: &str| {
            entries.iter().find_map(|entry| match entry
            {
                MenuEntry::Item { label: name, children: Some(children), .. } if name == label => Some(children.clone()),
                _ => None,
            })
        };
        let title = children_of("标题显示方式").expect("标题显示方式应有二级菜单");
        assert!(matches!(&title[0], MenuEntry::Item { label, checked: Some(true), .. } if label == "固定显示"), "默认固定显示打勾：{title:?}");
        let button = children_of("功能选项显示").expect("功能选项显示应有二级菜单");
        assert!(matches!(&button[1], MenuEntry::Item { label, checked: Some(true), .. } if label == "悬停显示"), "默认悬停显示打勾：{button:?}");
        let sort = children_of("排序方式").expect("排序方式应有二级菜单");
        assert!(matches!(&sort[2], MenuEntry::Item { label, checked: Some(true), .. } if label == "手动"), "默认手动打勾：{sort:?}");
        assert!(entries.iter().any(|entry| matches!(entry, MenuEntry::Item { label, children: None, .. } if label == "折叠时自动展开")), "普通命令仍是单项");
        // 二级布局：贴一级右沿（重叠 1 DIP）、顶部对齐父项行。
        let style = MenuStyle::default();
        let work = Rect::new(0., 0., 1920., 1040.);
        let parent = Rect::new(400., 300., 232., 220.);
        let row = super::super::menu::MenuRow { index: 2, rect: Rect::new(4., 60., 224., 28.) };
        let items = vec![MenuEntry::item("a", "固定显示"), MenuEntry::item("b", "悬浮隐藏")];
        let right = super::super::menu::child_layout(parent, &row, &items, &style, work).expect("右侧二级布局");
        assert_eq!(right.rect.x, parent.right() - 1.0, "贴一级右沿重叠 1 DIP：{right:?}");
        assert_eq!(right.rect.y, parent.y + row.rect.y, "顶部对齐父项行：{right:?}");
        // 右侧放不下：翻到一级左侧。
        let narrow = Rect::new(0., 0., parent.right() - 2.0, 1040.);
        let flipped = super::super::menu::child_layout(parent, &row, &items, &style, narrow).expect("左侧二级布局");
        assert!(flipped.rect.x < parent.x, "右侧放不下应从一级左侧展开：{flipped:?}");
        // 底部不够：整体上移夹在工作区内。
        let low = super::super::menu::MenuRow { index: 0, rect: Rect::new(4., 900., 224., 28.) };
        let lifted = super::super::menu::child_layout(parent, &low, &items, &style, work).expect("上移二级布局");
        assert!(lifted.rect.bottom() <= work.bottom(), "二级菜单不得越出工作区底部：{lifted:?}");
        // 分派：三组编号仍映射到既有外观表/排序事务，未知编号不提交。
        assert_eq!(fence_child_choice("title-mode-hover"), Some(FenceChildChoice::TitleMode(TileTitleMode::Hover)));
        assert_eq!(fence_child_choice("button-mode-fixed"), Some(FenceChildChoice::ButtonMode(TileButtonMode::Fixed)));
        assert_eq!(fence_child_choice("sort-name-descending"), Some(FenceChildChoice::Sort(FenceSortMode::NameDescending)));
        assert_eq!(fence_child_choice("tile-toggle"), None, "未知编号不当作命令");
    }

    /// 折叠按钮是切换：展开态点一次收起，收起态点一次展开。
    #[test]
    fn fence_collapse_button_toggles_both_ways()
    {
        assert!(next_fold_state(false), "展开态点折叠应收起");
        assert!(!next_fold_state(true), "收起态点折叠应展开");
    }

    /// 收集箱标题工具列：旧界面三枚按钮（排序、新建、折叠）与绘制同源；新建在首次读取成功前不可命中。
    /// 用临时收集目录与正式 `scene_blocks` 装配验证——不开窗口、不碰个人收集内容、不写任何状态。
    #[test]
    fn collect_header_toolbar_draws_and_hits_the_three_old_slots()
    {
        use crate::native_ui::render::geometry_dump::keys;
        use crate::native_ui::render::workspace_scene::{component_control_at, scene_blocks};
        let dir = std::env::temp_dir().join(format!("desktop-tools-collect-toolbar-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("collect")).unwrap();
        std::fs::write(dir.join("collect").join("a.md"), "# 甲\n\n摘要").unwrap();
        let g = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, 900, 600), DpiScale::new(96));
        let p = ApplicationPreferences { collect_enabled: true, ..Default::default() };
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
            "components": [{ "instanceId": "c1", "componentId": "official.collect-box", "monitorId": "A", "bounds": { "left": 10, "top": 10, "width": 420, "height": 360 }, "stateVersion": 1, "state": {} }],
            "tileAppearances": { "component:c1": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": false, "autoExpand": false } }
        }))
        .expect("收集箱场景应可反序列化");
        let component = scene.components.iter().find(|component| component.instance_id == "c1").expect("组件实例");
        let ready = crate::native_ui::render::content::Content::read(&dir, &scene, &p);
        let block = |content: &crate::native_ui::render::content::Content| {
            let blocks = scene_blocks(&scene, &p, "A", g, Some(content), None, None, None, None, &crate::native_ui::render::ui_params::UiParams::load(&p));
            let block = blocks.into_iter().find(|block| block.id == "c1").expect("应装配出收集箱块");
            block.list.boxes().iter().map(|(key, rect, _)| (key.to_string(), *rect)).collect::<Vec<_>>()
        };
        let boxes = block(&ready);
        let rect_of = |key: &str| boxes.iter().find(|(box_key, _)| box_key == key).map(|(_, rect)| *rect).unwrap_or_else(|| panic!("应画出 {key}：{boxes:?}"));
        let (sort, create, collapse) = (rect_of(keys::FRAME_HEADER_SORT), rect_of(keys::FRAME_HEADER_NEW), rect_of(keys::FRAME_HEADER_COLLAPSE));
        // 视觉顺序取旧界面：排序、新建、折叠（折叠在最后一枚）；三枚按钮共 76 DIP。
        assert!(sort.x < create.x && create.x < collapse.x, "排序/新建/折叠从左到右：{sort:?} {create:?} {collapse:?}");
        assert!((collapse.right() - sort.x - 76.).abs() < 0.01, "工具列共 76 DIP：{sort:?} {collapse:?}");
        let center = |r: crate::native_ui::render::draw::Rect| (r.x + r.width / 2., r.y + r.height / 2.);
        let control = |content: &crate::native_ui::render::content::Content, rect| component_control_at(&scene, &p, g, component, content, None, center(rect));
        assert_eq!(control(&ready, collapse).as_deref(), Some("collect-collapse"), "折叠按钮命中同源");
        assert_eq!(control(&ready, create).as_deref(), Some("collect-create"), "新建按钮命中同源");
        assert_eq!(control(&ready, sort).as_deref(), Some("collect-sort"), "排序按钮命中同源");
        assert_eq!(control_release("collect-create"), Some(ControlRelease::CollectCreate), "松开应提交新建收集项");
        // 首次读取成功前新建不可用（旧界面 `disabled={!toolbar.ready}`），折叠仍可用。
        let pending = crate::native_ui::render::content::Content::default();
        assert_eq!(control(&pending, create), None, "读取未成功前新建不可用");
        assert_eq!(control(&pending, collapse).as_deref(), Some("collect-collapse"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 真实装配：音乐/天气/收集箱标题折叠按钮的绘制盒、命中控件与松开提交判定必须同源。
    /// 复现窗口无关：用正式 `scene_blocks` 画出标题，取 `frame.header.collapse` 盒的中心喂同源命中函数，
    /// 再走松开时的控件解释；任一环不同源都会让按钮「画得出、点不动」。
    #[test]
    fn component_collapse_buttons_draw_hit_and_release_the_same_button()
    {
        use crate::native_ui::render::geometry_dump::keys;
        use crate::native_ui::render::workspace_scene::{component_control_at, music_control_at};
        let g = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, 900, 560), DpiScale::new(96));
        let p = ApplicationPreferences { weather_enabled: true, music_enabled: true, collect_enabled: true, ..Default::default() };
        for (component_id, expected) in [("official.music-control", "music-collapse"), ("official.weather", "weather-collapse"), ("official.collect-box", "collect-collapse")]
        {
            let instance = format!("{component_id}-1");
            let appearance = serde_json::json!({ "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": false, "autoExpand": false });
            let mut appearances = serde_json::Map::new();
            appearances.insert(format!("component:{instance}"), appearance);
            let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
                "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
                "components": [{ "instanceId": instance, "componentId": component_id, "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 360, "height": 240 }, "stateVersion": 1, "state": {} }],
                "tileAppearances": appearances,
            }))
            .expect("组件场景应可反序列化");
            // 指针停在标题带：命令组已呈现（与真实悬停同一条 200ms 轨道），固定标题下按钮才可见可点。
            let content = crate::native_ui::render::content::Content::default();
            let titles = crate::native_ui::render::headers::HeaderCommands::default();
            titles.pin_hover(0, &instance);
            let blocks = crate::native_ui::render::workspace_scene::scene_blocks(&scene, &p, "A", g, Some(&content), Some(&titles), None, None, None, &crate::native_ui::render::ui_params::UiParams::load(&p));
            let block = blocks.iter().find(|block| block.id == instance).expect("应装配出组件块");
            let collapse = block.list.boxes().iter().find(|(key, _, _)| *key == keys::FRAME_HEADER_COLLAPSE).map(|(_, rect, _)| *rect).expect("标题应画折叠按钮");
            let point = (collapse.x + collapse.width / 2., collapse.y + collapse.height / 2.);
            // 命中优先级：按钮所在点必须先归这个组件（标题带不能被下方成员或桌面抢走）。
            let hits = HitScene::new(crate::native_ui::render::workspace_scene::scene_hits(&scene, &p, "A", g, None, None, &crate::native_ui::render::ui_params::UiParams::load(&p)), None);
            let top = hits.hit(point.0, point.1).expect("折叠按钮处应能命中");
            assert_eq!((top.kind, top.id.as_str()), (TargetKind::Component, instance.as_str()), "{component_id} 折叠按钮应命中组件标题带");
            let control = if component_id == "official.music-control"
            {
                music_control_at(&scene, &p, g, &instance, &content, Some(&titles), point, None)
            }
            else
            {
                let component = scene.components.iter().find(|component| component.instance_id == instance).expect("组件实例");
                component_control_at(&scene, &p, g, component, &content, Some(&titles), point)
            };
            assert_eq!(control.as_deref(), Some(expected), "{component_id} 折叠按钮的命中控件应与绘制盒一致");
            assert_eq!(control_release(expected), Some(ControlRelease::Collapse), "{component_id} 松开应提交折叠");
        }
    }

    /// 围栏滚轮只在内容/成员上生效：标题带留给悬停工具列，组件本体不参与围栏滚动。
    #[test]
    fn drag_dwell_opens_after_400_and_restores_only_its_fence()
    {
        let mut s: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({"schemaVersion":1,"revision":2,"unclassifiedItems":[],"fences":[{"id":"f","title":"","bounds":{"left":0,"top":0,"width":240,"height":120},"members":[],"layoutMode":"tile","scrollTop":0,"collapsed":true,"lastExpandedHeight":120,"zIndex":1}]})).unwrap();
        let mut dwell = FenceDwell::default();
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        assert!(!dwell.step(&mut s, Some("f"), None, at(0)));
        assert!(!dwell.step(&mut s, None, None, at(200))); // 离开后重新计时。
        assert!(!dwell.step(&mut s, Some("f"), None, at(300)));
        assert!(!dwell.step(&mut s, Some("f"), None, at(699)));
        assert!(dwell.step(&mut s, Some("f"), None, at(700)));
        assert!(!s.fences[0].collapsed);
        s.revision = 3;
        s.fences[0].collapsed = true; // 落位事件带回持久快照。
        assert!(dwell.step(&mut s, None, Some("f"), at(1000)));
        assert!(!s.fences[0].collapsed); // 松手但仍指向围栏。
        assert!(!dwell.step(&mut s, None, None, at(1200)));
        assert!(!dwell.step(&mut s, None, None, at(1799)));
        assert!(dwell.step(&mut s, None, None, at(1800)));
        assert!(s.fences[0].collapsed);
        assert_eq!(s.revision, 3);
        s.fences[0].collapsed = false;
        assert!(!dwell.step(&mut s, Some("f"), None, at(2400)));
        assert!(!dwell.step(&mut s, None, None, at(3200)));
        assert!(!s.fences[0].collapsed);
    }

    #[test]
    fn fence_wheel_applies_to_content_only()
    {
        assert_eq!(edge_scroll_step(20., 100., 19.), 0.);
        assert_eq!(edge_scroll_step(20., 100., 70.), 0.);
        assert!((edge_scroll_step(20., 100., 20.) + 12.).abs() < 0.001);
        assert!((edge_scroll_step(20., 100., 112.5) - 6.).abs() < 0.001);
        assert_eq!(edge_scroll_step(20., 100., 120.), 0.);
        assert!(fence_wheel_applies(TargetKind::Fence, &HitRegion::Content));
        assert!(fence_wheel_applies(TargetKind::Fence, &HitRegion::Member("item-1".into())));
        assert!(!fence_wheel_applies(TargetKind::Fence, &HitRegion::Header), "标题带不接管滚轮");
        assert!(!fence_wheel_applies(TargetKind::Component, &HitRegion::Content), "组件内容不是围栏滚动");
    }

    /// 围栏滚轮一格 100 DIP（旧页面 120 单位 → 100 px，夹具 `deltaY 240 → scrollTop 240`），两端夹紧。
    #[test]
    fn fence_wheel_step_and_clamp_match_the_old_page()
    {
        assert_eq!(fence_wheel_step(-120), -100.);
        assert_eq!(fence_scroll_after(0., -120, 500.), 100.);
        assert_eq!(fence_scroll_after(100., 120, 500.), 0., "向上滚不能越过顶端");
        assert_eq!(fence_scroll_after(0., 120, 500.), 0., "已在顶端时向下滚不动");
        assert_eq!(fence_scroll_after(480., -120, 500.), 500., "向下滚不能越过底端");
        assert_eq!(fence_scroll_after(0., -120, 0.), 0., "没有滚动余量时不产生位移");
    }

    /// 真实装配：围栏内容区确实有滚动余量，命中落在内容上；标题带不满足滚轮分支的前置条件。
    /// 用正式 `scene_blocks` 的同一份几何算上限，避免另造一套平行公式。
    #[test]
    fn fence_content_has_scroll_range_and_hits_content_region()
    {
        use crate::native_ui::render::workspace_scene::{fence_grid, scene_hits};
        let g = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, 900, 560), DpiScale::new(96));
        let p = ApplicationPreferences::default();
        let members: Vec<String> = (0..40).map(|index| format!("item-{index}")).collect();
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "unclassifiedItems": [], "components": [], "folderPortals": [],
            "fences": [{ "id": "f", "title": "资料", "monitorId": "A", "bounds": { "left": 40, "top": 40, "width": 300, "height": 200 }, "members": members, "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 200, "zIndex": 1 }]
        }))
        .expect("围栏场景应可反序列化");
        let hits = HitScene::new(scene_hits(&scene, &p, "A", g, None, None, &crate::native_ui::render::ui_params::UiParams::load(&p)), None);
        let entry = hits.entries().into_iter().find(|entry| entry.kind == TargetKind::Fence).expect("应命中围栏");
        let content = crate::native_ui::render::draw::Rect::new(entry.rect.x + 2., entry.rect.y + 2. + entry.header, entry.rect.width - 4., entry.rect.height - entry.header - 4.);
        // 命中条目只保留可见成员；滚动上限要按快照里的全部成员算，和围栏绘制读同一份 `f.members`。
        let total = scene.fences.iter().find(|fence| fence.id == entry.id).map(|fence| fence.members.len()).expect("围栏应存在");
        let grid = fence_grid(&p, content.width, crate::contracts::FenceLayoutMode::Tile, total);
        assert!(grid.content_height > content.height + 100., "40 个成员在小围栏里应明显溢出：内容 {} / 可见 {}", grid.content_height, content.height);
        let point = (content.x + 4., content.y + 4.); // 左上内边距：不属于任何成员。
        let hit = hits.hit(point.0, point.1).expect("内容区左上内边距应可命中");
        assert_eq!(hit.kind, TargetKind::Fence);
        assert!(fence_wheel_applies(hit.kind, &hit.region), "内容区落点必须满足滚轮分支的前置条件：{:?}", hit.region);
        let header = hits.hit(entry.rect.x + entry.rect.width / 2., entry.rect.y + entry.header / 2.).expect("标题带应可命中");
        assert!(!fence_wheel_applies(header.kind, &header.region), "标题带落点必须被滚轮分支排除");
    }

    /// 天气选档提交基准：在线副屏按持久归属与本地边界；断屏投射按可见屏与投射边界，不混用坐标。
    #[test]
    fn weather_layout_target_uses_visible_projection_when_owner_is_absent()
    {
        use crate::contracts::{ComponentInstanceSnapshot, WorkspaceRect};
        let base = ComponentInstanceSnapshot { instance_id: "w".into(), component_id: "official.weather".into(), monitor_id: "DISPLAY2".into(), projection_monitor_id: None, projection_bounds: None, bounds: WorkspaceRect { left: 80.0, top: 80.0, width: 200.0, height: 120.0 }, state_version: 1, state: serde_json::json!({}) };
        assert_eq!(Shared::weather_layout_target(&base), ("DISPLAY2".to_string(), base.bounds), "在线副屏按持久归属与本地边界提交");
        let visible = WorkspaceRect { left: 24.0, top: 40.0, width: 200.0, height: 120.0 };
        let projected = ComponentInstanceSnapshot { projection_monitor_id: Some("DISPLAY1".into()), projection_bounds: Some(visible), ..base };
        assert_eq!(Shared::weather_layout_target(&projected), ("DISPLAY1".to_string(), visible), "断屏投射按可见屏与投射边界提交");
    }

    /// 副屏天气格经原生选档：归属仍在 DISPLAY2、边界为副屏局部 DIP 且留在副屏工作区，落盘重读不变。
    #[test]
    fn weather_mode_resize_keeps_secondary_monitor_ownership()
    {
        use crate::contracts::{ComponentCapabilityDeclaration, DesktopHostMonitor, WorkspaceCommand, WorkspaceRect};
        let root = std::env::temp_dir().join(format!("desktop-tools-weather-secondary-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        std::fs::create_dir_all(&root).unwrap();
        let path = root.join("workspace.json");
        let declarations = [ComponentCapabilityDeclaration { component_id: "official.weather".into(), creatable: true, removable: true, max_tiles: 1, tile_types: vec![] }];
        let state = crate::backend::features::workspace::WorkspaceState::load_with_components(path.clone(), &[], &declarations).unwrap();
        let monitors = [DesktopHostMonitor { id: "DISPLAY1".into(), name: "DISPLAY1".into(), primary: true, x: 0, y: 0, width: 1920, height: 1080, work_x: 0, work_y: 0, work_width: 1920, work_height: 1040, scale_factor: 1.0, dpi: 96 }, DesktopHostMonitor { id: "DISPLAY2".into(), name: "DISPLAY2".into(), primary: false, x: -1600, y: 0, width: 1600, height: 900, work_x: -1600, work_y: 0, work_width: 1600, work_height: 900, scale_factor: 1.0, dpi: 96 }];
        state.reconcile_host_monitors(&monitors, &[], &[], &[]).unwrap();
        let created = state.apply_on_monitor(Some("DISPLAY2"), WorkspaceCommand::CreateComponent { component_id: "official.weather".into(), bounds: WorkspaceRect { left: 80.0, top: 80.0, width: 200.0, height: 120.0 }, state: serde_json::json!({ "weatherSource": "qweather", "weatherCityId": "101010100", "weatherModeFixed": false, "weatherMode": "summary" }) }).unwrap();
        let weather_id = created.components[0].instance_id.clone();
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::to_value(state.snapshot().unwrap()).unwrap()).unwrap();
        let p = ApplicationPreferences::default();
        let plugins = std::cell::RefCell::new(PluginStage::load(&scene, &p, None));
        let mut shared = shared_state(scene, p, None, plugins, None);
        shared.test_workspace = Some(state);
        shared.apply_weather_mode(&weather_id, "full");
        let next = shared.test_workspace.as_ref().unwrap().snapshot().unwrap();
        let expected = WorkspaceRect { left: 80.0, top: 80.0, width: 454.0, height: 372.0 };
        let tile = next.components.iter().find(|component| component.instance_id == weather_id).expect("天气格应仍在");
        assert_eq!(next.components.len(), 1, "不得额外生成主屏格子");
        assert_eq!(tile.monitor_id, "DISPLAY2", "副屏天气选档后归属必须仍在副屏");
        assert!(tile.projection_monitor_id.is_none(), "副屏在线不得改成临时投射");
        assert_eq!(tile.bounds, expected, "选 full 档后的边界为副屏局部 DIP，原点不跳主屏");
        assert!(tile.bounds.left >= 0.0 && tile.bounds.top >= 0.0 && tile.bounds.left + tile.bounds.width <= 1600.0 && tile.bounds.top + tile.bounds.height <= 900.0, "边界应留在副屏工作区内");
        assert_eq!(tile.state["weatherMode"], "full", "尺寸提交成功后写模式");
        assert_eq!(tile.state["weatherModeFixed"], false, "明确选档不替用户打开固定");
        drop(shared);
        let persisted = crate::backend::features::workspace::WorkspaceState::load_with_components(path, &[], &declarations).unwrap().snapshot().unwrap();
        let tile = persisted.components.iter().find(|component| component.instance_id == weather_id).expect("重读后天气格应仍在");
        assert_eq!(tile.monitor_id, "DISPLAY2", "落盘重读后仍归副屏");
        assert_eq!(tile.bounds, expected);
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod hover_expand_tests
{
    use super::*;
    use crate::native_ui::render::workspace_scene::scene_blocks;

    /// 一份三类格子共存的快照：f 折叠+自动展开，f2 折叠但没开自动展开，f3 已展开但开了自动展开；
    /// 用两个真实弹层走 WndProc → 输入队列 → 实例选择，验证最终行序和目录内容，而非只查菜单编号。
    #[test]
    fn content_popup_click_changes_visible_rows_and_instance_directory()
    {
        let root = std::env::temp_dir().join(format!("desktop-tools-menu-fixture-{}", std::process::id()));
        // 通过领域创建事务写入清单与正文，不能绕过 collect.json 直接往 collect 目录放文件。
        let a = crate::backend::features::collect::create(&root, "a").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let z = crate::backend::features::collect::create(&root, "z").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        let m = crate::backend::features::collect::create(&root, "m").unwrap();
        for (old, name) in [(a.name, "a.md"), (z.name, "z.md"), (m.name, "m.md")]
        {
            crate::backend::features::collect::rename(&root, &old, name, None).unwrap();
        }
        let deep = root.join("tree").join("a").join("b").join("c");
        std::fs::create_dir_all(&deep).unwrap();
        let mut s = scene();
        s.components[0].component_id = "official.collect-box".into();
        s.folder_portals[0].root_path = root.join("tree").to_string_lossy().into_owned();
        let mut twin = s.folder_portals[0].clone();
        twin.id = "twin".into();
        s.folder_portals.push(twin);
        let p = ApplicationPreferences { folder_portal_enabled: true, ..Default::default() };
        let plugins = std::cell::RefCell::new(PluginStage::load(&s, &p, Some(&root)));
        let content = Content::read(&root, &s, &p);
        let mut shared = shared_state(s, p, Some(content), plugins, None);
        let _com = super::super::host::ComApartment::enter().unwrap();
        let devices = Devices::new().unwrap();
        let mut painter = Painter::new().unwrap();
        let dpi = DpiScale::new(120);
        let work = crate::native_ui::render::draw::Rect::new(0., 0., 800., 500.);
        let click = |s: &mut Shared, p: &mut Painter, y: i32| {
            let popup = &s.menu.as_ref().unwrap().root.popup;
            let xy = (dpi.dip_to_px(y as f32) << 16) | 20;
            unsafe {
                SendMessageW(popup.hwnd, WM_LBUTTONDOWN, None, Some(LPARAM(xy as isize)));
            }
            let event = QUEUE.with_borrow_mut(|q| q.pop_back()).unwrap();
            assert_eq!((event.0, event.1), (popup.hwnd, WM_LBUTTONDOWN));
            let (x, y) = popup.local_dip(event.3);
            let Some(MenuEvent::Activated(id)) = s.menu.as_mut().unwrap().root.model.click(x, y)
            else
            {
                panic!("未选中菜单项")
            };
            s.activate_menu_entry(MenuEntryOrigin::Root, &id, p, &devices);
        };
        let rows = |s: &Shared| {
            let c = s.session.content.as_ref().unwrap();
            c.collect_layout_for(work, "c1").iter().map(|(i, _)| c.collect_name(*i).unwrap().to_owned()).collect::<Vec<_>>()
        };
        assert_eq!(rows(&shared), ["m.md", "z.md", "a.md"]);
        for (y, expected) in [(16, ["a.md", "m.md", "z.md"]), (44, ["m.md", "z.md", "a.md"])]
        {
            assert!(shared.open_collect_sort_menu("c1", (100., 100.), work, dpi, (-12000, -12000), &mut painter, &devices));
            click(&mut shared, &mut painter, y);
            assert_eq!(rows(&shared), expected);
        }
        shared.session.content.as_mut().unwrap().portals_mut().to_path("p1", &deep.canonicalize().unwrap().to_string_lossy());
        let v = shared.session.content.as_ref().unwrap().portal_view("p1").unwrap();
        let layout = crate::native_ui::render::portal_tile::layout(&v, work, 0., 13.);
        let targets = layout.folded_targets(&v.breadcrumb).unwrap();
        let entries = targets.iter().enumerate().map(|(i, (label, _))| MenuEntry::item(&i.to_string(), label)).collect();
        let target = MenuTarget::PortalCrumbs { portal: "p1".into(), paths: targets.into_iter().map(|(_, p)| p).collect() };
        assert!(shared.open_menu(entries, target, (100., 100.), MenuScreen { work, dpi, offset_px: (-12000, -12000), monitor: None }, &mut painter, &devices));
        click(&mut shared, &mut painter, 16);
        let c = shared.session.content.as_ref().unwrap();
        let chosen = c.portal_view("p1").unwrap();
        assert!(chosen.current.ends_with("a") && chosen.items.iter().any(|row| row.name == "b"));
        assert!(c.portal_view("twin").unwrap().current.ends_with("tree"));
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 真实点选验收（离屏菜单窗口 + 临时真实工作区，默认 ignore，定向运行）：
    /// 门户「切换列表/平铺」「返回根目录」点击后内容与命中几何都变化；天气二级「显示模式」
    /// 点击后真实工作区 state/bounds 落盘，重读内容得到对应显示档。
    #[test]
    #[ignore = "需要离屏菜单窗口与临时工作区；定向运行这一条"]
    fn popup_clicks_accept_portal_view_root_and_weather_mode()
    {
        use crate::contracts::{DesktopHostMonitor, WorkspaceCommand, WorkspaceRect};
        use crate::native_ui::render::draw::{Color, DrawList};
        let root = std::env::temp_dir().join(format!("desktop-tools-accept-{}", std::process::id()));
        let tree = root.join("tree");
        std::fs::create_dir_all(tree.join("a").join("b").join("c")).unwrap();
        std::fs::write(tree.join("README.md"), "root").unwrap();
        for name in ["1.md", "2.md", "3.md"]
        {
            std::fs::write(tree.join("a").join(name), name).unwrap();
        }
        // 临时真实工作区：组件与门户都走领域命令创建，菜单写的是同一条领域事务。
        let workspace_path = root.join("workspace.json");
        let declarations = [crate::contracts::ComponentCapabilityDeclaration { component_id: "official.weather".into(), creatable: true, removable: true, max_tiles: 1, tile_types: vec![] }];
        let state = crate::backend::features::workspace::WorkspaceState::load_with_components(workspace_path, &[], &declarations).unwrap();
        let monitors = [DesktopHostMonitor { id: "A".into(), name: "A".into(), primary: true, x: 0, y: 0, width: 1920, height: 1080, work_x: 0, work_y: 0, work_width: 1920, work_height: 1040, scale_factor: 1.0, dpi: 96 }];
        state.reconcile_host_monitors(&monitors, &[], &[], &[]).unwrap();
        let created = state.apply_on_monitor(Some("A"), WorkspaceCommand::CreateComponent { component_id: "official.weather".into(), bounds: WorkspaceRect { left: 600., top: 40., width: 360., height: 280. }, state: serde_json::json!({ "weatherSource": "qweather", "weatherCityId": "101010100", "weatherModeFixed": false, "weatherMode": "summary" }) }).unwrap();
        let weather_id = created.components[0].instance_id.clone();
        let created = state.apply_on_monitor(Some("A"), WorkspaceCommand::CreateFolderPortal { root_path: tree.to_string_lossy().into_owned(), bounds: WorkspaceRect { left: 40., top: 40., width: 260., height: 300. } }).unwrap();
        let portal_id = created.folder_portals[0].id.clone();
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::to_value(state.snapshot().unwrap()).unwrap()).unwrap();
        let p = ApplicationPreferences { folder_portal_enabled: true, ..Default::default() };
        let plugins = std::cell::RefCell::new(PluginStage::load(&scene, &p, Some(&root)));
        let content = Content::read(&root, &scene, &p);
        let mut shared = shared_state(scene, p, Some(content), plugins, None);
        shared.test_workspace = Some(state);
        let _com = super::super::host::ComApartment::enter().unwrap();
        let devices = Devices::new().unwrap();
        let mut painter = Painter::new().unwrap();
        let (work, dpi, offset) = (super::super::draw::Rect::new(0., 0., 800., 500.), DpiScale::new(120), (-12000, -12000));
        // 与置顶弹层里的真实点击同一条路径：父项开二级、叶子项激活。
        let click_row = |shared: &mut Shared, painter: &mut Painter, devices: &Devices, index: usize| {
            let local = shared.menu.as_ref().unwrap().root.model.row_of(index).unwrap().rect;
            let (x, y) = (local.x + 4., local.y + 2.);
            let submenu = shared.menu.as_ref().unwrap().root.model.row_at(x, y).filter(|row| matches!(shared.menu.as_ref().unwrap().root.model.entries.get(*row), Some(MenuEntry::Item { enabled: true, children: Some(_), .. })));
            if let Some(row) = submenu
            {
                shared.open_child_menu(row, painter, devices);
                return;
            }
            let Some(MenuEvent::Activated(id)) = shared.menu.as_mut().unwrap().root.model.click(x, y)
            else
            {
                panic!("点选未命中叶子项")
            };
            shared.activate_menu_entry(MenuEntryOrigin::Root, &id, painter, devices);
        };
        let index_of = |entries: &[MenuEntry], id: &str| entries.iter().position(|entry| matches!(entry, MenuEntry::Item { id: entry_id, .. } if entry_id == id)).unwrap();
        // 门户：列表 → 平铺，内容与命中几何都换一套。
        let entries = tile_menu_entries(&shared.s, shared.session.content.as_ref(), &shared.hover_expand, &portal_id, true, None);
        let layout_index = index_of(&entries, "portal-layout");
        let menu_screen = || MenuScreen { work, dpi, offset_px: offset, monitor: Some("A".into()) };
        assert!(shared.open_menu(entries, MenuTarget::Tile(portal_id.clone()), (100., 100.), menu_screen(), &mut painter, &devices));
        click_row(&mut shared, &mut painter, &devices, layout_index);
        let view = shared.session.content.as_ref().unwrap().portal_view(&portal_id).unwrap();
        assert_eq!(view.view, crate::native_ui::render::portal_tile::PortalViewMode::Tile, "点击后切到平铺");
        assert!(shared.hits_request, "行盒变化后要求重建命中");
        let tile_layout = crate::native_ui::render::portal_tile::layout(&view, work, 0., 13.);
        assert!(tile_layout.rows.len() > 1 && tile_layout.rows[0].rect.width < 200., "平铺行盒按网格排：{:?}", tile_layout.rows[0].rect);
        // 门户：进入深目录后点「返回根目录」，当前目录与行集合回到根。
        let deep = tree.join("a").join("b").join("c").canonicalize().unwrap();
        shared.session.content.as_mut().unwrap().portals_mut().to_path(&portal_id, &deep.to_string_lossy());
        let entries = tile_menu_entries(&shared.s, shared.session.content.as_ref(), &shared.hover_expand, &portal_id, true, None);
        let root_index = index_of(&entries, "portal-root");
        assert!(shared.open_menu(entries, MenuTarget::Tile(portal_id.clone()), (100., 100.), menu_screen(), &mut painter, &devices));
        click_row(&mut shared, &mut painter, &devices, root_index);
        let view = shared.session.content.as_ref().unwrap().portal_view(&portal_id).unwrap();
        assert_eq!(std::path::Path::new(&view.current), tree.canonicalize().unwrap(), "点击后回到根目录");
        assert!(view.items.iter().any(|item| item.name == "a"), "根目录行集合重新出现");
        // 天气：二级「切换显示模式」→「完整预报」，走真实工作区事务再重读内容。
        let menu = WeatherMenu { sources: vec![("qweather".into(), "和风".into())], cities: vec![], source: Some("qweather".into()), city: Some("101010100".into()) };
        let entries = tile_menu_entries(&shared.s, shared.session.content.as_ref(), &shared.hover_expand, &weather_id, true, Some(&menu));
        let mode_index = entries.iter().position(|entry| matches!(entry, MenuEntry::Item { id, .. } if id == "tile-weather-mode")).expect("天气菜单要有显示模式二级");
        assert!(shared.open_menu(entries, MenuTarget::Tile(weather_id.clone()), (100., 100.), menu_screen(), &mut painter, &devices));
        click_row(&mut shared, &mut painter, &devices, mode_index);
        let child = &mut shared.menu.as_mut().unwrap().child.as_mut().expect("点击父项应打开二级").model;
        let full_index = child.entries.iter().position(|entry| matches!(entry, MenuEntry::Item { id, .. } if id == "weather-mode-full")).expect("二级有完整预报");
        let local = child.row_of(full_index).unwrap().rect;
        let Some(MenuEvent::Activated(id)) = child.click(local.x + 4., local.y + 2.)
        else
        {
            panic!("二级点选未命中")
        };
        shared.activate_menu_entry(MenuEntryOrigin::Child, &id, &mut painter, &devices);
        let snapshot = shared.test_workspace.as_ref().unwrap().snapshot().unwrap();
        let weather = snapshot.components.iter().find(|component| component.instance_id == weather_id).expect("天气实例");
        assert_eq!(weather.state["weatherMode"].as_str(), Some("full"), "真实工作区 state 记录显示档");
        // 旧契约：明确选档沿用保存的固定位（这里是自动档），不替用户打开固定。
        assert_eq!(weather.state["weatherModeFixed"].as_bool(), Some(false), "明确选档不强行固定");
        assert_eq!((weather.bounds.width, weather.bounds.height), (454., 372.), "完整预报档把两边设成该档最小尺寸：{:?}", weather.bounds);
        // 重读内容：自动档要按几何实际选中“完整预报”。
        let reloaded = Content::read(&root, &snapshot, &ApplicationPreferences::default());
        // 生产里菜单在画过之后打开：先走一次同一绘制入口，自动档才有实际几何档位。
        let mut probe = DrawList::new();
        reloaded.draw_with_params(&mut probe, "official.weather", &weather_id, super::super::draw::Rect::new(0., 0., 454., 372.), 28., Color::TRANSPARENT, &crate::native_ui::render::ui_params::UiParams::baseline(), &crate::native_ui::render::theme::RowStyle::default(), &mut None);
        assert_eq!(reloaded.weather_display_mode(&weather_id), Some((false, "full")), "重载后按几何显示完整预报");
        // 模拟泵线程采纳这次写入：让后面的菜单读到新的工作区与内容。
        shared.s = snapshot.clone();
        shared.pending_adopt = None;
        shared.session.content = Some(reloaded);
        // 从完整档再选回小时预报：允许缩小，且固定位仍保持自动。
        let entries = tile_menu_entries(&shared.s, shared.session.content.as_ref(), &shared.hover_expand, &weather_id, true, Some(&menu));
        let mode_index = entries.iter().position(|entry| matches!(entry, MenuEntry::Item { id, .. } if id == "tile-weather-mode")).expect("天气菜单要有显示模式二级");
        assert!(shared.open_menu(entries, MenuTarget::Tile(weather_id.clone()), (100., 100.), menu_screen(), &mut painter, &devices));
        click_row(&mut shared, &mut painter, &devices, mode_index);
        let child = &mut shared.menu.as_mut().unwrap().child.as_mut().expect("点击父项应打开二级").model;
        let hourly_index = child.entries.iter().position(|entry| matches!(entry, MenuEntry::Item { id, .. } if id == "weather-mode-hourly")).expect("二级有小时预报");
        let local = child.row_of(hourly_index).unwrap().rect;
        let Some(MenuEvent::Activated(id)) = child.click(local.x + 4., local.y + 2.)
        else
        {
            panic!("二级点选未命中")
        };
        shared.activate_menu_entry(MenuEntryOrigin::Child, &id, &mut painter, &devices);
        let snapshot = shared.test_workspace.as_ref().unwrap().snapshot().unwrap();
        let weather = snapshot.components.iter().find(|component| component.instance_id == weather_id).expect("天气实例");
        assert_eq!(weather.state["weatherMode"].as_str(), Some("hourly"));
        assert_eq!((weather.bounds.width, weather.bounds.height), (404., 172.), "小时预报档把两边缩到该档最小尺寸：{:?}", weather.bounds);
        drop(shared);
        let reloaded = Content::read(&root, &snapshot, &ApplicationPreferences::default());
        let mut probe = DrawList::new();
        reloaded.draw_with_params(&mut probe, "official.weather", &weather_id, super::super::draw::Rect::new(0., 0., 404., 172.), 28., Color::TRANSPARENT, &crate::native_ui::render::ui_params::UiParams::baseline(), &crate::native_ui::render::theme::RowStyle::default(), &mut None);
        assert_eq!(reloaded.weather_display_mode(&weather_id), Some((false, "hourly")), "重载后显示小时预报");
        std::fs::remove_dir_all(root).ok();
    }

    /// 多个通知在合并窗口内累积成一次读取；没有类别时按全量（首次读取）。
    #[test]
    fn reload_kinds_coalesce_into_one_scoped_read()
    {
        use crate::native_ui::render::content::{RELOAD_ALL, RELOAD_COLLECT, RELOAD_WEATHER};
        let _ = take_reload_kinds(); // 并行测试可能留下别的类别位，先清空。
        request_reload_kinds(RELOAD_WEATHER);
        request_reload_kinds(RELOAD_COLLECT);
        assert_eq!(take_reload_kinds(), RELOAD_WEATHER | RELOAD_COLLECT, "窗口内多个通知合并成一次读取");
        assert_eq!(take_reload_kinds(), RELOAD_ALL, "没有类别时按全量");
    }

    #[test]
    fn cached_list_motion_matches_each_sample_without_rebuilding_content()
    {
        use super::super::geometry::{DpiScale, PixelRect};
        use super::super::focus_bar::ScreenMotion;
        let root = std::env::temp_dir().join(format!("desktop-tools-block-motion-{}", std::process::id()));
        let folder = root.join("主题-行条");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("manifest.ini"), "[plugin]\nid = plugin.test-block-motion\nname = 主题-行条\nversion = 1.0.0\nrole = theme\n").unwrap();
        std::fs::write(folder.join("theme.json"), r#"{"appearance":{},"ui":{"decoration.focus.style":"top","decoration.focus.durationMs":500,"decoration.selection.style":"wash"}}"#).unwrap();
        for (kind, id, floating) in [("collect-box", "c1", false), ("portal", "p1", false), ("weather", "c1", false), ("portal", "p1", true), ("weather", "c1", true)]
        {
            let mut snapshot = scene();
            snapshot.fences.clear();
            snapshot.components[0].component_id = if kind == "weather" { "official.weather" } else { "official.collect-box" }.into();
            snapshot.components[0].bounds.height = 300.;
            snapshot.components[0].bounds.width = 360.;
            snapshot.tile_appearances.get_mut("component:c1").unwrap().collapsed = false;
            snapshot.folder_portals[0].appearance.collapsed = false;
            if floating
            {
                snapshot.tile_appearances.get_mut("component:c1").unwrap().title_mode = crate::contracts::TileTitleMode::Hover;
                snapshot.folder_portals[0].appearance.title_mode = crate::contracts::TileTitleMode::Hover;
            }
            let prefs = ApplicationPreferences {
                plugin_directory: root.to_string_lossy().into_owned(),
                theme_plugin_id: Some("plugin.test-block-motion".into()),
                follow_system_reduced_motion: false,
                interface_animations: true,
                folder_portal_enabled: true,
                weather_enabled: true,
                ..Default::default()
            };
            let mut content = super::super::content::geometry_content(kind, "有内容", id).unwrap();
            if kind == "portal" { content.portals_mut().hover(id, Some(1)); }
            if kind == "collect-box" { content.set_collect_hover(id, Some(1)); }
            let shared = shared_state(snapshot, prefs, Some(content), std::cell::RefCell::new(PluginStage::empty()), None);
            let g = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, 960, 840), DpiScale::new(96));
            let mut cache = SceneCache::default();
            let mut motion = ScreenMotion::default();
            let start = Instant::now();
            shared.titles.pointer(0, Some(id), false, 0);
            let mut previous = None;
            let mut reference = ScreenMotion::default();
            for ms in [0, 100, 200, 300, 500, 600, 800]
            {
                if ms == 500 { shared.titles.pointer(0, None, true, ms); }
                shared.titles.sample(0, ms, true);
                let now = start + Duration::from_millis(ms);
                let content = shared.session.content.as_ref();
                let keys = block_keys(&shared, content);
                let draw = |cache: &mut SceneCache, motion: &mut ScreenMotion| {
                    draw_with_focus_content_thumbs_plugins_selected_cached(&shared.s, &shared.p, "A", g, None, None, content, Some(&shared.titles), None, None, &[], None, cache, &keys, None, None, motion, now)
                };
                let list = draw(&mut cache, &mut motion);
                assert!(list.is_balanced());
                assert_eq!(list, draw(&mut SceneCache::default(), &mut reference), "{kind} {ms}ms 缓存命中与重装指令一致");
                if ms > 0
                {
                    assert_eq!(cache.rebuilt, 0, "{kind} {ms}ms 动画只改覆盖指令");
                }
                if ms == 100 || ms == 600 || (ms == 300 && kind != "weather")
                {
                    assert_ne!(previous.as_ref(), Some(&list), "{kind} {ms}ms 仍需画出过渡");
                }
                if !floating && matches!(ms, 600 | 800)
                {
                    // 行条已结束，固定标题淡出只刷新一排图标，包含图标间的空隙。
                    let viewport = Rect::new(0., 0., 960., 840.);
                    let dirty = super::super::draw::dirty_regions(previous.as_ref().unwrap(), &list, viewport);
                    assert_eq!(dirty.len(), 1, "{kind} {ms}ms {dirty:?}");
                    assert_eq!(dirty[0].height, 16.);
                    assert_eq!(dirty[0].width, if kind == "collect-box" { 68. } else { 42. });
                }
                if kind != "weather" && ms == 0 { assert!(motion.next_due(now).is_some(), "{kind}"); }
                previous = Some(list);
            }
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn row_motion_keeps_the_other_screens_content_keys()
    {
        use super::super::focus_bar::{BarSlot, ScreenMotion};
        let mut snapshot = scene();
        snapshot.components[0].component_id = "official.collect-box".into();
        let shared = shared_state(snapshot, ApplicationPreferences::default(), Some(Content::default()), std::cell::RefCell::new(PluginStage::empty()), None);
        let mut a = ScreenMotion::default();
        let before = block_keys(&shared, shared.session.content.as_ref());
        assert!(!before.collect.is_empty() && !before.portal.is_empty());
        let now = Instant::now();
        a.bar(BarSlot::CollectRow("c".into()), Some("1"), true, 500., now);
        assert!(a.next_due(now).is_some());
        shared.titles.pointer(0, Some("c1"), false, 0);
        shared.titles.sample(0, 100, true);
        let after = block_keys(&shared, shared.session.content.as_ref());
        assert_eq!(before.collect, after.collect);
        assert_eq!(before.portal, after.portal);
    }

    /// c1 折叠组件与 p1 折叠门户也开了自动展开。
    fn scene() -> WorkspaceSnapshot
    {
        serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 2,
            "fences": [
                { "id": "f", "title": "围栏", "monitorId": "A", "bounds": {"left":0,"top":0,"width":300,"height":200}, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": true, "autoExpand": true, "lastExpandedHeight": 200, "zIndex": 1 },
                { "id": "f2", "title": "不自动展开", "monitorId": "A", "bounds": {"left":320,"top":0,"width":300,"height":200}, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": true, "autoExpand": false, "lastExpandedHeight": 200, "zIndex": 1 },
                { "id": "f3", "title": "已展开", "monitorId": "A", "bounds": {"left":0,"top":220,"width":300,"height":200}, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "autoExpand": true, "lastExpandedHeight": 200, "zIndex": 1 }
            ],
            "components": [
                { "instanceId": "c1", "componentId": "official.local-clock", "monitorId": "A", "bounds": {"left":320,"top":220,"width":200,"height":120}, "stateVersion": 1, "state": {} }
            ],
            "folderPortals": [
                { "id": "p1", "rootPath": "C:\\资料", "monitorId": "A", "bounds": {"left":0,"top":440,"width":260,"height":300}, "zIndex": 0, "appearance": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": true, "autoExpand": true } }
            ],
            "tileAppearances": {
                "fence:f": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": true, "autoExpand": true },
                "fence:f2": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": true, "autoExpand": false },
                "fence:f3": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": false, "autoExpand": true },
                "component:c1": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": true, "autoExpand": true }
            },
            "unclassifiedItems": []
        }))
        .expect("悬停展开场景应可反序列化")
    }

    /// 即使场景版本、几何与块键都没动，手工失效也让该屏下次绘制重建，而非只提交通常的复用帧。
    #[test]
    fn invalidating_screen_scene_rebuilds_its_cached_blocks_on_next_draw()
    {
        let snapshot = scene();
        let prefs = ApplicationPreferences::default();
        let desktop = HostGeometry::for_work_area(PixelRect::new(0, 0, 1920, 1080), DpiScale::new(96));
        let keys = BlockKeys::default();
        let draw = |cache: &mut SceneCache| draw_with_focus_content_thumbs_plugins_selected_cached(&snapshot, &prefs, "A", desktop, None, None, None, None, None, None, &[], None, cache, &keys, None, None, &mut Default::default(), std::time::Instant::now());
        let mut cache = SceneCache::default();
        draw(&mut cache);
        let warm_blocks = cache.rebuilt;
        assert!(warm_blocks > 0, "夹具必须有可重建的块");
        draw(&mut cache);
        assert_eq!((cache.rebuilt, cache.reused), (0, warm_blocks), "输入不变时复用热缓存");

        let mut dirty = false;
        invalidate_screen_scene(&mut cache, &mut dirty);
        assert!(dirty, "下轮必须安排绘制");
        draw(&mut cache);
        assert_eq!((cache.rebuilt, cache.reused), (warm_blocks, 0), "命中同一组键也必须重建而非复用");
        draw(&mut cache);
        assert_eq!((cache.rebuilt, cache.reused), (0, warm_blocks), "重建后正常复用，不持续整屏失效");
    }

    /// 命中被预览屏蔽也不能清掉其所属收集箱；离开预览后按普通命中收敛。
    #[test]
    fn preview_owner_keeps_collect_expanded_even_without_an_underlying_hit()
    {
        let mut snapshot = scene();
        snapshot.components[0].component_id = "official.collect-box".into();
        let (mut expanded, mut suppressed) = (None, None);
        assert!(advance_hover_expand(&mut snapshot, &mut expanded, &mut suppressed, Some("c1")));
        assert!(preview_suppresses(true, None, Some("c1")), "无下层命中时旧 hover 输入必为空");
        assert_eq!(step_hover_expand(&mut snapshot, &mut expanded, &mut suppressed, None, Some("c1")), (false, true));
        assert_eq!(tile_collapsed(&snapshot, "c1"), Some(false));
        assert_eq!(step_hover_expand(&mut snapshot, &mut expanded, &mut suppressed, Some("c1"), None), (false, false), "离开预览返回原格子仍保持展开");
        assert_eq!(step_hover_expand(&mut snapshot, &mut expanded, &mut suppressed, None, Some("f")), (true, false), "其它预览不能借用原格子的展开");
        assert_eq!(step_hover_expand(&mut snapshot, &mut expanded, &mut suppressed, None, Some("c1")), (false, false), "停留在预览上不会凭空展开");
        assert_eq!(tile_collapsed(&snapshot, "c1"), Some(true));
    }

    /// 走真实悬停展开、绘制装配和命中图：覆盖之前可抓围栏，之后只命中收集箱内容。
    #[test]
    fn hover_expanded_collect_owns_the_covered_resize_point()
    {
        let mut snapshot = scene();
        snapshot.fences.retain(|fence| fence.id == "f3");
        snapshot.folder_portals.clear();
        snapshot.components[0].component_id = "official.collect-box".into();
        snapshot.components[0].bounds = crate::contracts::WorkspaceRect { left: 200., top: 130., width: 420., height: 360. };
        let prefs = ApplicationPreferences { collect_enabled: true, ..Default::default() };
        let desktop = HostGeometry::for_work_area(PixelRect::new(0, 0, 900, 600), DpiScale::new(96));
        let point = (298., 300.);
        let hit_scene = |snapshot: &WorkspaceSnapshot, focus: Option<&str>| HitScene::new(scene_hits(snapshot, &prefs, "A", desktop, focus, None, &crate::native_ui::render::ui_params::UiParams::load(&prefs)), focus);
        let closed_hits = hit_scene(&snapshot, None);
        let closed = closed_hits.rect_of("c1").unwrap();
        assert!(!closed.contains(point.0, point.1));
        let edge = gesture_at(&closed_hits.entries(), point, |id| tile_collapsed(&snapshot, id)).expect("未展开可抓围栏右边");
        assert_eq!(closed_hits.entries()[edge.0].id, "f3");
        assert_eq!(cursor_for(Some(edge.1)), DesktopCursor::SizeEw);

        let (mut expanded, mut suppressed) = (None, None);
        assert!(advance_hover_expand(&mut snapshot, &mut expanded, &mut suppressed, Some("c1")));
        let focus = Some("c1");
        let open_hits = hit_scene(&snapshot, focus);
        let draw = scene_blocks(&snapshot, &prefs, "A", desktop, None, None, None, None, focus, &crate::native_ui::render::ui_params::UiParams::load(&prefs));
        let painted = draw.iter().find(|block| block.id == "c1").unwrap().rect;
        assert!(painted.height > closed.height && painted.contains(point.0, point.1));
        assert_eq!(open_hits.rect_of("c1"), Some(painted), "展开绘制盒与命中盒同源");
        let hit = open_hits.hit(point.0, point.1).expect("展开区仍正常命中");
        assert_eq!((hit.id.as_str(), hit.region), ("c1", HitRegion::Content));
        let gesture = gesture_at(&open_hits.entries(), point, |id| tile_collapsed(&snapshot, id));
        assert_eq!(gesture, None, "下层围栏不可登记缩放");
        assert_eq!(cursor_for(gesture.map(|(_, kind)| kind)), DesktopCursor::Arrow);
    }

    /// 回到 Explorer 根窗的前台变化不能清掉滚动条刚取得的置顶焦点。
    #[test]
    fn collect_track_press_stays_top_when_explorer_is_foreground()
    {
        use crate::native_ui::render::content::geometry_content;
        let mut snapshot = scene();
        snapshot.fences.retain(|fence| fence.id == "f3");
        snapshot.folder_portals.clear();
        snapshot.components[0].component_id = "official.collect-box".into();
        snapshot.components[0].bounds = crate::contracts::WorkspaceRect { left: 40., top: 175., width: 220., height: 230. };
        let (mut expanded, mut suppressed) = (None, None);
        assert!(advance_hover_expand(&mut snapshot, &mut expanded, &mut suppressed, Some("c1")));
        let prefs = ApplicationPreferences { collect_enabled: true, ..Default::default() };
        let desktop = HostGeometry::for_work_area(PixelRect::new(0, 0, 900, 600), DpiScale::new(96));
        let content = geometry_content("collect-box", "展开", "c1").unwrap();
        let area = collect_bands(component_content_box(&snapshot, &prefs, "A", desktop, "c1").unwrap()).0;
        let (track, _) = content.collect_scrollbar(area, "c1").expect("夹具必须溢出");
        let point_dip = (track.x + 2., track.bottom() - 2.);
        let desktop_session = DesktopSession { content: Some(content) };
        let mut surface = SurfaceSession::default();
        surface.focus.set(Some("c1".into()));
        let hits = HitScene::new(scene_hits(&snapshot, &prefs, "A", desktop, Some("c1"), None, &crate::native_ui::render::ui_params::UiParams::load(&prefs)), Some("c1"));
        let hit = hits.hit(point_dip.0, point_dip.1).unwrap();
        assert_eq!(hit.id, "c1");
        for _ in 0..2
        {
            let event = SurfaceEvent::Select(SelectEvent { point_dip, hit: Some(&hit), ctrl: false, shift: false, now_ms: 0, hits: &hits });
            desktop_session.step(&mut surface, &event);
            let view = ControlView { scene: &snapshot, prefs: &prefs, monitor: "A", desktop, point_dip, top: Some(&hit), music_buttons: None, titles: None };
            let (_, commands) = desktop_session.step(&mut surface, &SurfaceEvent::Control { input: ControlInput::Down, view });
            assert!(commands.contains(&Command::Window(WindowCommand::Capture)));
            let root = HWND(2usize as *mut _);
            let parent = HWND(2usize as *mut _);
            assert!(foreground_matches_desktop_root(root, parent), "Explorer 根窗不触发全局失活");
            assert!(!foreground_matches_desktop_root(HWND(3usize as *mut _), parent), "真正切到其它程序仍失活");
            let painted = scene_blocks(&snapshot, &prefs, "A", desktop, None, None, None, None, surface.focus.focused_id(), &crate::native_ui::render::ui_params::UiParams::load(&prefs));
            assert_eq!(painted.last().map(|block| block.id.as_str()), Some("c1"), "按下滚动条不应让自动展开格子掉层");
            surface.scroll_drag = None;
        }
    }

    /// 当前块的绘制高度（格子矩形高；折叠时是收起高度）。
    fn block_height(s: &WorkspaceSnapshot, id: &str) -> f32
    {
        let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 1920, 1080), DpiScale::new(96));
        let p = ApplicationPreferences::default();
        scene_blocks(s, &p, "A", g, None, None, None, None, None, &crate::native_ui::render::ui_params::UiParams::load(&p)).iter().find(|block| block.id == id).map(|block| block.rect.height).unwrap_or_else(|| panic!("应有块 {id}"))
    }

    /// 根因与修复：绘制/命中读外观，只改 `FenceSnapshot::collapsed` 不会让折叠格子展开；
    /// 临时展开必须写进外观（围栏、组件写共享外观表，门户写实例外观），且随时可还原。
    #[test]
    fn transient_expand_changes_the_scene_through_the_appearance()
    {
        let mut s = scene();
        // 折叠：围栏收起高 = 标题轨道 28 + 外壳 4，组件与门户只留 28 的标题轨道。
        assert_eq!(block_height(&s, "f"), 32.);
        assert_eq!(block_height(&s, "c1"), 28.);
        assert_eq!(block_height(&s, "p1"), 28.);
        // 旧实现只改兼容投影字段：外观仍是折叠，画面不变（复现「悬停自动展开未生效」）。
        s.fences[0].collapsed = false;
        assert_eq!(block_height(&s, "f"), 32., "只改 FenceSnapshot::collapsed 不改变呈现");
        s.fences[0].collapsed = true;
        // 正确路径：写绘制真正读的外观，三类格子都展开。
        set_tile_collapsed_transient(&mut s, "f", false);
        assert_eq!(block_height(&s, "f"), 200.);
        set_tile_collapsed_transient(&mut s, "f", true);
        assert_eq!(block_height(&s, "f"), 32.);
        set_tile_collapsed_transient(&mut s, "c1", false);
        assert_eq!(block_height(&s, "c1"), 120.);
        set_tile_collapsed_transient(&mut s, "c1", true);
        set_tile_collapsed_transient(&mut s, "p1", false);
        assert_eq!(block_height(&s, "p1"), 300.);
        set_tile_collapsed_transient(&mut s, "p1", true);
        assert_eq!(block_height(&s, "p1"), 28.);
        // 没有外观条目的旧围栏也能临时展开（回落到兼容投影字段）。
        let mut legacy: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 2,
            "fences": [{ "id": "old", "title": "旧围栏", "monitorId": "A", "bounds": {"left":0,"top":0,"width":300,"height":200}, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": true, "autoExpand": true, "lastExpandedHeight": 200, "zIndex": 1 }],
            "unclassifiedItems": []
        }))
        .expect("旧围栏快照");
        assert_eq!(block_height(&legacy, "old"), 32.);
        set_tile_collapsed_transient(&mut legacy, "old", false);
        assert_eq!(block_height(&legacy, "old"), 200., "只有兼容字段的围栏也展开");
    }

    /// 指针推进：进入展开、同一目标不反复收起再展开、换目标先还原、离开还原；
    /// 没开自动展开或已永久展开的格子不动作；门户按同一规则。
    #[test]
    fn hover_expand_follows_the_pointer_and_restores_the_saved_fold()
    {
        let mut s = scene();
        let mut current: Option<(String, bool)> = None;
        let mut suppressed: Option<String> = None;
        assert!(advance_hover_expand(&mut s, &mut current, &mut suppressed, Some("f")));
        assert_eq!(tile_collapsed(&s, "f"), Some(false), "进入即临时展开");
        assert!(!advance_hover_expand(&mut s, &mut current, &mut suppressed, Some("f")), "同一目标不重复展开");
        assert_eq!(tile_collapsed(&s, "f"), Some(false));
        assert!(advance_hover_expand(&mut s, &mut current, &mut suppressed, Some("c1")));
        assert_eq!(tile_collapsed(&s, "f"), Some(true), "换目标先还原上一个");
        assert_eq!(tile_collapsed(&s, "c1"), Some(false), "组件同样临时展开");
        assert!(advance_hover_expand(&mut s, &mut current, &mut suppressed, None));
        assert_eq!(tile_collapsed(&s, "c1"), Some(true), "离开还原保存的折叠位");
        assert_eq!(current, None);
        assert!(!advance_hover_expand(&mut s, &mut current, &mut suppressed, Some("f2")), "没开自动展开不动作");
        assert!(!advance_hover_expand(&mut s, &mut current, &mut suppressed, Some("f3")), "已展开的格子不动作");
        assert_eq!(tile_collapsed(&s, "f3"), Some(false));
        assert!(advance_hover_expand(&mut s, &mut current, &mut suppressed, Some("p1")));
        assert_eq!(tile_collapsed(&s, "p1"), Some(false), "门户同样临时展开");
        release_hover_expand(&mut s, &mut current);
        assert_eq!(tile_collapsed(&s, "p1"), Some(true));
        // 还原后与开始时完全一致：临时展开只改内存快照，不落下任何用户偏好。
        assert_eq!(s, scene(), "来回一趟不改变快照（含保存的折叠偏好）");
    }

    /// 悬停临时展开中点击折叠：以可见状态判断，落盘折叠、取消临时展开并抑制悬停展开；
    /// 内容刷新（重载后的 reapply）也不会把它重新展开。
    #[test]
    fn collapsing_a_hover_expanded_tile_sticks()
    {
        let mut s = scene();
        let mut current: Option<(String, bool)> = None;
        let mut suppressed: Option<String> = None;
        assert!(advance_hover_expand(&mut s, &mut current, &mut suppressed, Some("f")));
        assert_eq!(tile_collapsed(&s, "f"), Some(false), "悬停时临时展开");
        // 用户点了「折叠」：可见状态是展开 → 结果折叠；临时登记取消且不还原。
        current = None;
        suppressed = Some("f".to_string());
        set_tile_collapsed_transient(&mut s, "f", true);
        assert_eq!(tile_collapsed(&s, "f"), Some(true), "折叠已落到可见状态");
        // 指针仍压在同一格子上：不再自己展开。
        assert!(!advance_hover_expand(&mut s, &mut current, &mut suppressed, Some("f")), "手动折叠后不自动展开");
        // 内容刷新走同一个 reapply：被抑制的格子也不展开。
        current = Some(("f".to_string(), true));
        reapply_hover_expand(&mut s, &mut current, suppressed.as_deref());
        assert_eq!(current, None, "刷新不会把刚折叠的格子展开");
        assert_eq!(tile_collapsed(&s, "f"), Some(true));
        // 指针离开后解除抑制，再回来才允许悬停展开。
        assert!(!advance_hover_expand(&mut s, &mut current, &mut suppressed, None));
        assert_eq!(suppressed, None, "离开后解除抑制");
        assert!(advance_hover_expand(&mut s, &mut current, &mut suppressed, Some("f")));
        assert_eq!(tile_collapsed(&s, "f"), Some(false), "再次进入可以正常临时展开");
    }

    /// 五类入口关闭后都不留路由；有二级时根项仍不能被误认作围栏子项。
    #[test]
    fn close_menu_clears_every_target_and_child_derives_fence_from_parent()
    {
        use super::super::draw::Rect;
        use crate::backend::commands::workspace_menu::menu_plan;
        use crate::contracts::WorkspaceContextMenuTarget;

        let snapshot = scene();
        let plan = menu_plan(&snapshot, WorkspaceContextMenuTarget::Fence { fence_id: "f".into() }).expect("围栏父计划");
        let targets = [(MenuTarget::Tile("c1".into()), Some("c1")), (MenuTarget::FenceSort("f".into()), Some("f")), (MenuTarget::CollectSort("collect".into()), Some("collect")), (MenuTarget::CollectItem { instance: "collect".into(), name: "note.md".into() }, Some("collect")), (MenuTarget::PortalCrumbs { portal: "p1".into(), paths: vec!["C:/资料".into()] }, Some("p1")), (MenuTarget::Workspace { plan: None, reference: Some("file-only".into()) }, None), (MenuTarget::Workspace { plan: Some(plan), reference: Some("same-plan-file".into()) }, Some("f"))];
        let prefs = ApplicationPreferences::default();
        let root = std::env::temp_dir().join(format!("desktop-tools-menu-targets-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let plugins = std::cell::RefCell::new(PluginStage::load(&snapshot, &prefs, Some(&root)));
        let mut shared = shared_state(snapshot, prefs, None, plugins, None);
        std::fs::remove_dir(&root).unwrap();
        let _com = crate::native_ui::render::host::ComApartment::enter().unwrap();
        let devices = Devices::new().unwrap();
        let mut painter = Painter::new().unwrap();
        let screen = || MenuScreen { work: Rect::new(0., 0., 800., 600.), dpi: DpiScale::new(96), offset_px: (-12000, -12000), monitor: Some("A".into()) };
        let entries = || vec![MenuEntry::submenu("one", "一组", vec![MenuEntry::item("1", "选项一")]), MenuEntry::submenu("two", "二组", vec![MenuEntry::item("2", "选项二")])];
        let alive = |hwnd| unsafe { IsWindow(Some(hwnd)).as_bool() };
        for (target, owner) in targets
        {
            assert!(shared.open_menu(entries(), target, (10., 10.), screen(), &mut painter, &devices));
            let root = shared.menu.as_ref().unwrap().root.popup.hwnd;
            assert!(alive(root));
            assert_eq!(shared.menu_owner(), owner);
            if let Some(MenuTarget::Workspace { plan: Some(_), reference }) = shared.menu_target()
            {
                assert_eq!(reference.as_deref(), Some("same-plan-file"));
                assert_eq!(shared.child_menu_fence(MenuEntryOrigin::Child), None);
                assert!(shared.open_child_menu(0, &mut painter, &devices));
                assert_eq!(shared.child_menu_fence(MenuEntryOrigin::Child), Some("f"));
                assert_eq!(shared.child_menu_fence(MenuEntryOrigin::Root), None);
            }
            let child = shared.menu.as_ref().unwrap().child.as_ref().map(|child| child.popup.hwnd);
            shared.close_menu();
            assert!(!alive(root) && child.is_none_or(|hwnd| !alive(hwnd)));
            assert!(shared.menu.is_none(), "关闭后根/子模型、目标与源屏均不可读");
            assert_eq!(shared.menu_owner(), None);
            assert_eq!(shared.child_menu_fence(MenuEntryOrigin::Child), None);
            assert!(shared.hover_expand_resettle, "关闭仍触发悬停重收敛");
            shared.hover_expand_resettle = false;
        }

        // 替换与 Esc 的子层关闭只销毁对应 HWND，不影响原一级。
        assert!(shared.open_menu(entries(), MenuTarget::Tile("c1".into()), (10., 10.), screen(), &mut painter, &devices));
        let root = shared.menu.as_ref().unwrap().root.popup.hwnd;
        assert!(shared.open_child_menu(0, &mut painter, &devices));
        let old_child = shared.menu.as_ref().unwrap().child.as_ref().unwrap().popup.hwnd;
        assert!(shared.open_child_menu(1, &mut painter, &devices));
        let menu = shared.menu.as_ref().unwrap();
        let new_child = menu.child.as_ref().unwrap();
        assert_eq!(menu.root.popup.hwnd, root);
        assert!(alive(root) && !alive(old_child) && alive(new_child.popup.hwnd));
        assert!(matches!(&new_child.model.entries[0], MenuEntry::Item { id, .. } if id == "2"));
        let new_child = new_child.popup.hwnd;
        let layer = shared.menu.as_mut().unwrap().child.as_mut().unwrap();
        assert!(matches!(layer.model.key(0x1B), Some(MenuEvent::Closed(_))), "Esc 先由活动子层解释");
        shared.close_child_menu();
        assert!(shared.menu.as_ref().unwrap().child.is_none() && alive(root) && !alive(new_child));

        // 根窗失败的真实入口先关旧组；故障注入确保新的目标、源屏、锚点没被发布。
        shared.hover_expand_resettle = false;
        shared.menu_dirty = true;
        let mut attempted = false;
        assert!(!shared.open_menu_with(entries(), MenuTarget::Tile("next".into()), (20., 20.), screen(), |_, _, _, _| {
            attempted = true;
            Err(Error::new(E_FAIL, "注入弹层创建失败"))
        }));
        assert!(attempted && !alive(root));
        assert!(shared.menu.is_none() && shared.menu_target().is_none());
        assert!(shared.hover_expand_resettle && !shared.menu_dirty);

        // 用真正的非激活根弹层测方向键与 Enter 产生的动作，不把系统焦点移到测试窗。
        assert!(shared.open_menu(vec![MenuEntry::item("first", "第一项"), MenuEntry::item("second", "第二项")], MenuTarget::Tile("c1".into()), (10., 10.), screen(), &mut painter, &devices));
        let root = shared.menu.as_mut().unwrap();
        let root_hwnd = root.root.popup.hwnd;
        assert!(matches!(root.root.model.key(0x28), Some(MenuEvent::Highlight(_, 0))));
        assert!(matches!(root.root.model.key(0x28), Some(MenuEvent::Highlight(_, 1))));
        assert!(matches!(root.root.model.key(0x26), Some(MenuEvent::Highlight(_, 0))));
        let Some(MenuEvent::Activated(choice)) = root.root.model.key(0x0D)
        else
        {
            panic!("Enter 应执行当前项")
        };
        assert_eq!(choice, "first");
        shared.activate_menu_entry(MenuEntryOrigin::Root, &choice, &mut painter, &devices);
        assert!(shared.menu.is_none() && !alive(root_hwnd));
    }

    /// 模拟离屏宿主间的失焦通知与前台读数，不抢真实桌面的键盘焦点。
    #[test]
    fn context_menu_ignores_late_and_other_screen_focus_loss()
    {
        let host = HWND(1usize as *mut _);
        let other = HWND(2usize as *mut _);
        let explorer_root = HWND(3usize as *mut _);
        assert!(!menu_host_lost_focus(Some("A"), "A", host, host), "焦点已交回时，迟到通知不能关新菜单");
        assert!(!menu_host_lost_focus(Some("A"), "B", other, host), "其它屏失焦不能关新菜单");
        assert!(menu_host_lost_focus(Some("A"), "A", host, other), "菜单所属宿主真实失焦仍要关闭");
        assert!(foreground_matches_desktop_root(explorer_root, explorer_root), "Explorer 根窗是宿主前台");
        assert!(!foreground_matches_desktop_root(other, explorer_root), "其它应用不是桌面前台");
        assert!(!foreground_matches_desktop_root(HWND::default(), HWND::default()), "空句柄不能抵扣失活");
    }

    /// 菜单关闭后按真实指针收敛：指针仍在这个格子上就保持（或补展开），指到别处才还原。
    /// 判定复用同一条状态推进，因此不需要用户再动一次鼠标，也不会无条件收起仍被悬停的格子。
    #[test]
    fn menu_close_resettles_by_the_real_pointer_target()
    {
        // 菜单关闭时指针仍压在展开的格子上：保持，不要求用户再动一次鼠标。
        let mut s = scene();
        let mut current: Option<(String, bool)> = None;
        let mut suppressed: Option<String> = None;
        assert!(advance_hover_expand(&mut s, &mut current, &mut suppressed, Some("f")));
        assert!(!advance_hover_expand(&mut s, &mut current, &mut suppressed, Some("f")), "同一目标保持展开");
        assert_eq!(tile_collapsed(&s, "f"), Some(false));
        // 指针指到别处（或离开所有宿主窗口）才还原。
        assert!(advance_hover_expand(&mut s, &mut current, &mut suppressed, None));
        assert_eq!(tile_collapsed(&s, "f"), Some(true));
        assert_eq!(current, None);
        // 开关刚打开、保存态仍折叠：同一指针位置补展开。
        let mut off = scene();
        off.tile_appearances.get_mut("fence:f").expect("外观").auto_expand = false;
        let mut fresh: Option<(String, bool)> = None;
        let mut suppressed_off: Option<String> = None;
        assert!(!advance_hover_expand(&mut off, &mut fresh, &mut suppressed_off, Some("f")), "开关关闭时不展开");
        off.tile_appearances.get_mut("fence:f").expect("外观").auto_expand = true;
        assert!(advance_hover_expand(&mut off, &mut fresh, &mut suppressed_off, Some("f")), "开关打开后同一位置补展开");
        assert_eq!(tile_collapsed(&off, "f"), Some(false));
        assert_eq!(fresh, Some(("f".to_string(), true)));
    }

    /// 「折叠时自动展开」开关走既有外观命令：门户写实例外观，组件写共享外观表，只改这一个字段。
    #[test]
    fn auto_expand_toggle_uses_the_appearance_transaction()
    {
        assert_eq!(tile_auto_expand_command(true, "p1", true), crate::contracts::WorkspaceCommand::SetFolderPortalAppearance { portal_id: "p1".to_string(), change: crate::contracts::TileAppearanceChange::AutoExpand(true) });
        assert_eq!(tile_auto_expand_command(false, "c1", false), crate::contracts::WorkspaceCommand::SetTileAppearance { target: crate::contracts::WorkspaceFocusTarget::Component { component_id: "c1".to_string() }, change: crate::contracts::TileAppearanceChange::AutoExpand(false) });
        // 开关取值读保存的外观（不读悬停临时展开）。
        let mut s = scene();
        let mut current: Option<(String, bool)> = None;
        let mut suppressed: Option<String> = None;
        advance_hover_expand(&mut s, &mut current, &mut suppressed, Some("c1"));
        assert_eq!(tile_collapsed(&s, "c1"), Some(false), "画面临时展开");
        assert!(auto_expand_enabled(&s, "c1"), "场景里组件开了自动展开");
        assert_eq!(saved_collapsed(&s, &current, "c1"), Some(true), "保存态仍是折叠");
    }

    /// 菜单文案与开关读保存的折叠位：临时展开时仍显示「展开」，
    /// 围栏领域菜单在副本上还原后生成，和动作解释（先还原）用同一个值。
    #[test]
    fn menus_read_the_saved_fold_while_hover_expanded()
    {
        let mut s = scene();
        let mut current: Option<(String, bool)> = None;
        let mut suppressed: Option<String> = None;
        advance_hover_expand(&mut s, &mut current, &mut suppressed, Some("f"));
        assert_eq!(tile_collapsed(&s, "f"), Some(false), "画面临时展开");
        assert_eq!(saved_collapsed(&s, &current, "f"), Some(true), "保存态仍是折叠");
        // 领域菜单按副本上的保存态生成：折叠项文案是「展开」。
        let mut saved = s.clone();
        let mut transient = current.clone();
        release_hover_expand(&mut saved, &mut transient);
        let plan = crate::backend::commands::workspace_menu::menu_plan(&saved, crate::contracts::WorkspaceContextMenuTarget::Fence { fence_id: "f".into() }).expect("围栏菜单计划");
        let toggle = plan.commands.iter().find(|command| command.label == "展开" || command.label == "折叠").expect("围栏菜单应有折叠项");
        assert_eq!(toggle.label, "展开", "悬停临时展开时菜单仍按保存态给动作");
        // 格子菜单（组件 / 门户）用同一个保存值来源。
        assert_eq!(saved_collapsed(&s, &current, "c1"), Some(true));
        assert_eq!(saved_collapsed(&s, &current, "p1"), Some(true));
    }

    /// 快照被整体替换（采纳新快照 / 后台重载）后，临时展开要重新施加到新快照；
    /// 新快照关闭自动展开时丢弃这份状态，而不是继续展开。
    #[test]
    fn reapply_survives_snapshot_replacement_only_when_still_allowed()
    {
        let mut s = scene();
        let mut current: Option<(String, bool)> = None;
        let mut suppressed: Option<String> = None;
        advance_hover_expand(&mut s, &mut current, &mut suppressed, Some("f"));
        let mut next = scene();
        reapply_hover_expand(&mut next, &mut current, suppressed.as_deref());
        assert_eq!(tile_collapsed(&next, "f"), Some(false), "新快照上重新施加临时展开");
        assert_eq!(current, Some(("f".to_string(), true)));
        let mut off = scene();
        off.tile_appearances.get_mut("fence:f").expect("外观").auto_expand = false;
        reapply_hover_expand(&mut off, &mut current, suppressed.as_deref());
        assert_eq!(current, None, "自动展开被关掉后丢弃状态");
        assert_eq!(tile_collapsed(&off, "f"), Some(true), "不再临时展开");
    }
    /// 组件格子菜单逐类还原：公共外观/折叠组 + 天气的业务项（详情、固定档、档位、移除）；
    /// 二级项编号都要能被解释，不能只画出来点不动。
    #[test]
    fn component_tile_menu_lists_appearance_and_weather_commands()
    {
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 3, "fences": [], "unclassifiedItems": [],
            "components": [{ "instanceId": "w1", "componentId": "official.weather", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 360, "height": 280 }, "stateVersion": 1, "state": {} }],
            "tileAppearances": { "component:w1": { "title": null, "titleMode": "fixed", "buttonMode": "fixed", "collapsed": false, "autoExpand": false } },
        }))
        .expect("天气场景应可反序列化");
        let weather = WeatherMenu { sources: vec![("qweather".into(), "和风天气".into()), ("foreca".into(), "Foreca".into())], cities: vec![("101010100".into(), "北京".into())], source: Some("qweather".into()), city: Some("101010100".into()) };
        let entries = tile_menu_entries(&scene, None, &None, "w1", true, Some(&weather));
        let labels: Vec<&str> = entries
            .iter()
            .filter_map(|entry| match entry
            {
                MenuEntry::Item { label, .. } | MenuEntry::Heading(label) => Some(label.as_str()),
                _ => None,
            })
            .collect();
        let cities = entries
            .iter()
            .find_map(|entry| match entry
            {
                MenuEntry::Item { label, children, .. } if label == "选择城市" => children.as_deref(),
                _ => None,
            })
            .expect("城市子菜单");
        assert!(matches!(cities.first(), Some(MenuEntry::Item { label, id, enabled: true, .. }) if label == "添加新城市或地区" && id == "tile-weather-add-city"));
        assert!(!labels.contains(&"打开设置"), "程序设置不属于格子菜单");
        for expected in ["标题显示方式", "功能选项显示", "折叠时自动展开", "折叠", "查看详情", "切换 API", "选择城市", "固定显示模式", "切换显示模式", "移除"]
        {
            assert!(labels.contains(&expected), "天气格子菜单缺少「{expected}」：{labels:?}");
        }
        // 二级项必须能落到具体标识：来源键与城市标识直接进菜单项编号。
        assert!(matches!(tile_child_choice("weather-source-foreca"), Some(TileChildChoice::WeatherSource(key)) if key == "foreca"));
        assert!(matches!(tile_child_choice("weather-city-101010100"), Some(TileChildChoice::WeatherCity(id)) if id == "101010100"));
        assert!(matches!(tile_child_choice("tile-weather-add-city"), Some(TileChildChoice::WeatherAddCity)), "添加新城市要有可执行的二级项");
        // 二级菜单项必须是可解释的选择，不是只显示。
        assert!(labels.contains(&"切换显示模式"));
        assert!(matches!(tile_child_choice("title-mode-fixed"), Some(TileChildChoice::TitleMode(crate::contracts::TileTitleMode::Fixed))));
        assert!(matches!(tile_child_choice("button-mode-hover"), Some(TileChildChoice::ButtonMode(crate::contracts::TileButtonMode::Hover))));
        assert!(matches!(tile_child_choice("weather-mode-daily"), Some(TileChildChoice::WeatherMode("daily"))));
        assert!(matches!(tile_child_choice("collect-layout-separated"), Some(TileChildChoice::CollectLayout(true))));
        assert!(tile_child_choice("tile-toggle").is_none(), "一级命令不能当成二级选择");
    }

    /// 门户菜单：公共折叠组 + 刷新目录 / 返回根目录 / 移除门户。
    #[test]
    fn portal_tile_menu_lists_portal_commands()
    {
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [], "components": [],
            "folderPortals": [{ "id": "p1", "rootPath": "C:\\资料", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 480, "height": 360 }, "zIndex": 1, "appearance": { "title": null, "titleMode": "fixed", "buttonMode": "fixed", "collapsed": false, "autoExpand": false } }],
        }))
        .expect("门户场景应可反序列化");
        let entries = tile_menu_entries(&scene, None, &None, "p1", false, None);
        let labels: Vec<&str> = entries
            .iter()
            .filter_map(|entry| match entry
            {
                MenuEntry::Item { label, .. } | MenuEntry::Heading(label) => Some(label.as_str()),
                _ => None,
            })
            .collect();
        for expected in ["标题显示方式", "功能选项显示", "折叠", "刷新目录", "返回根目录", "复制选择", "剪切选择", "粘贴到当前目录", "移除门户"]
        {
            assert!(labels.contains(&expected), "门户菜单缺少「{expected}」：{labels:?}");
        }
    }

    /// 门户标题的公共折叠按钮：命中盒必须与真实绘制的 `frame.header.collapse` 同源；
    /// 展开态与折叠态都在，悬浮标题没有标题轨道时既不画也不可点。
    #[test]
    fn portal_collapse_button_matches_header_visibility()
    {
        use crate::native_ui::render::geometry_dump::keys;
        use crate::native_ui::render::workspace_scene::scene_blocks;
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [], "components": [],
            "folderPortals": [{ "id": "p1", "rootPath": "C:\\资料", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 480, "height": 360 }, "zIndex": 1, "appearance": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": false, "autoExpand": false } }],
        }))
        .expect("门户场景应可反序列化");
        let g = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, 900, 560), DpiScale::new(96));
        let p = ApplicationPreferences::default();
        let painted = |scene: &WorkspaceSnapshot| {
            let blocks = scene_blocks(scene, &p, "A", g, None, None, None, None, None, &crate::native_ui::render::ui_params::UiParams::load(&p));
            let block = blocks.iter().find(|block| block.id == "p1").expect("应装配出门户块");
            block.list.boxes().iter().find(|(key, _, _)| *key == keys::FRAME_HEADER_COLLAPSE).map(|(_, rect, _)| *rect)
        };
        // 命中与绘制同一枚按钮：以画面输出的矩形为准，不写死常数。
        let drawn = painted(&scene).expect("展开态标题应画折叠按钮");
        use crate::native_ui::render::workspace_scene::{HeaderCommand, portal_header_command_at};
        let at = |scene: &WorkspaceSnapshot, rect: super::super::draw::Rect, opacity| portal_header_command_at(scene, g, "p1", (rect.x + 1., rect.y + 1.), opacity);
        assert_eq!(at(&scene, drawn, 0.), None, "悬停按钮在淡入前不可点");
        assert_eq!(at(&scene, drawn, 0.5), Some(HeaderCommand::Collapse), "命中盒与绘制盒同源");
        let mut fixed = scene.clone();
        fixed.folder_portals[0].appearance.button_mode = crate::contracts::TileButtonMode::Fixed;
        assert_eq!(at(&fixed, drawn, 0.), Some(HeaderCommand::Collapse), "固定按钮不等悬停");
        let mut hover = scene.clone();
        hover.folder_portals[0].appearance.title_mode = crate::contracts::TileTitleMode::Hover;
        assert_eq!(painted(&hover), None, "尚未悬停时不画浮起的标题");
        assert_eq!(at(&hover, drawn, 0.), None, "不画就不可点");
        assert_eq!(at(&hover, drawn, 0.5), Some(HeaderCommand::Collapse));
        let mut collapsed = scene.clone();
        collapsed.folder_portals[0].appearance.collapsed = true;
        let collapsed_drawn = painted(&collapsed).expect("折叠态仍画折叠按钮用来展开");
        assert_eq!(at(&collapsed, collapsed_drawn, 0.5), Some(HeaderCommand::Collapse));
        let blocks = scene_blocks(&scene, &p, "A", g, None, None, None, None, None, &crate::native_ui::render::ui_params::UiParams::load(&p));
        let layout = blocks.iter().find(|block| block.id == "p1").unwrap().list.boxes().iter().find(|(key, _, _)| *key == "portal.layout-toggle").unwrap().1;
        assert_eq!(at(&scene, layout, 0.), None);
        assert_eq!(at(&scene, layout, 0.5), Some(HeaderCommand::SwitchView));
        assert_eq!(drawn.x - layout.right(), 2.);
        assert_eq!(at(&collapsed, layout, 0.5), None);
        // 与组件同一枚按钮几何：贴右内缩 30、标题带内 24×24。
        assert!((drawn.x - (480. - 30.)).abs() < 0.01 && (drawn.width - 24.).abs() < 0.01 && (drawn.y - 4.).abs() < 0.01, "按钮几何：{drawn:?}");
    }

    /// 展开后接管焦点时按对象归属找屏：组件与围栏优先投影屏，门户与未归类项目用自身归属。
    #[test]
    fn expansion_focus_targets_the_object_monitor()
    {
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1,
            "fences": [{ "id": "f1", "title": "围栏", "monitorId": "A", "projectionMonitorId": "B", "bounds": { "left": 0, "top": 0, "width": 320, "height": 240 }, "members": [], "layoutMode": "tile", "scrollTop": 0., "collapsed": true, "autoExpand": true, "lastExpandedHeight": 240., "zIndex": 1 }],
            "unclassifiedItems": [],
            "components": [{ "instanceId": "w1", "componentId": "official.weather", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 360, "height": 280 }, "stateVersion": 1, "state": {} }],
            "folderPortals": [{ "id": "p1", "rootPath": "C:\\资料", "monitorId": "B", "bounds": { "left": 0, "top": 0, "width": 480, "height": 360 }, "zIndex": 1, "appearance": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": false, "autoExpand": false } }],
        }))
        .expect("场景应可反序列化");
        assert_eq!(object_monitor(&scene, "f1"), Some("B"), "围栏按投影屏");
        assert_eq!(object_monitor(&scene, "w1"), Some("A"), "组件按自身归属");
        assert_eq!(object_monitor(&scene, "p1"), Some("B"), "门户按自身归属");
        assert_eq!(object_monitor(&scene, "gone"), None);
    }
}

#[cfg(test)]
mod tile_gesture_tests
{
    use super::*;

    /// 测试里的公共底线；围栏/组件各自的来源下限由 `gesture_minimum` 组成，这里只用全局档。
    const MIN: (f64, f64) = (crate::contracts::TILE_MIN_WIDTH, crate::contracts::TILE_MIN_HEIGHT);

    /// 移动：位移叠加、按 8 DIP 吸附到工作区/其他格子边缘、结果钳进工作区。
    #[test]
    fn tile_move_follows_pointer_and_snaps()
    {
        let start = crate::contracts::WorkspaceRect { left: 100.0, top: 100.0, width: 200.0, height: 150.0 };
        let moved = tile_gesture_bounds(start, (100.0, 100.0), (160.0, 140.0), TileGestureKind::Move, &[], (1280.0, 720.0), true, MIN);
        assert_eq!(moved, crate::contracts::WorkspaceRect { left: 160.0, top: 140.0, width: 200.0, height: 150.0 }, "位移直接叠加");
        // 其他格子的左边在 106：离当前左边 100 只差 6 DIP，吸附到 106。
        let target = crate::contracts::WorkspaceRect { left: 106.0, top: 300.0, width: 100.0, height: 100.0 };
        let snapped = tile_gesture_bounds(start, (100.0, 100.0), (100.0, 100.0), TileGestureKind::Move, &[target], (1280.0, 720.0), true, MIN);
        assert_eq!(snapped.left, 106.0, "8 DIP 内吸附到相邻格子边缘");
        // 往左上远远拖出工作区：钳到 0。
        let clamped = tile_gesture_bounds(start, (100.0, 100.0), (-500.0, -500.0), TileGestureKind::Move, &[], (1280.0, 720.0), true, MIN);
        assert_eq!((clamped.left, clamped.top), (0.0, 0.0), "不能拖出工作区");
    }

    /// 八向缩放：对侧边固定，最小尺寸不低于公共底线，边缘不越出工作区。
    #[test]
    fn tile_resize_keeps_opposite_edge_and_minimum()
    {
        let start = crate::contracts::WorkspaceRect { left: 100.0, top: 100.0, width: 200.0, height: 150.0 };
        let grew = tile_gesture_bounds(start, (100.0, 100.0), (130.0, 120.0), TileGestureKind::Resize { north: false, east: true, south: true, west: false }, &[], (1280.0, 720.0), true, MIN);
        assert_eq!(grew, crate::contracts::WorkspaceRect { left: 100.0, top: 100.0, width: 230.0, height: 170.0 }, "东南向只动右边和下边");
        let shrunk = tile_gesture_bounds(start, (100.0, 100.0), (900.0, 100.0), TileGestureKind::Resize { north: false, east: false, south: false, west: true }, &[], (1280.0, 720.0), true, MIN);
        assert_eq!(shrunk, crate::contracts::WorkspaceRect { left: 220.0, top: 100.0, width: 80.0, height: 150.0 }, "西边向内推到底时保持最小宽度 80、右边不动");
        let flipped = tile_gesture_bounds(start, (100.0, 100.0), (-400.0, -400.0), TileGestureKind::Resize { north: true, east: false, south: false, west: true }, &[], (1280.0, 720.0), true, MIN);
        assert_eq!((flipped.left, flipped.top, flipped.width, flipped.height), (0.0, 0.0, 300.0, 250.0), "西北越界时钳到工作区原点，对侧边不变");
        let squeezed = tile_gesture_bounds(start, (100.0, 100.0), (100.0, 240.0), TileGestureKind::Resize { north: true, east: false, south: false, west: false }, &[], (1280.0, 720.0), true, MIN);
        assert_eq!(squeezed.top, 202.0, "北边推过底边时按最小高度 48 回退");
    }

    /// 缩放吸附：只吸正在动的那条边，对侧边与最小尺寸都不变。
    #[test]
    fn resize_snaps_moving_edge_only()
    {
        let start = crate::contracts::WorkspaceRect { left: 100.0, top: 100.0, width: 200.0, height: 150.0 };
        let target = crate::contracts::WorkspaceRect { left: 304.0, top: 400.0, width: 100.0, height: 100.0 };
        let snapped = tile_gesture_bounds(start, (300.0, 250.0), (303.0, 250.0), TileGestureKind::Resize { north: false, east: true, south: false, west: false }, &[target], (1280.0, 720.0), true, MIN);
        assert_eq!((snapped.left, snapped.width), (100.0, 204.0), "东边吸到 304，左边不动");
        let unsnapped = tile_gesture_bounds(start, (300.0, 250.0), (303.0, 250.0), TileGestureKind::Resize { north: false, east: true, south: false, west: false }, &[target], (1280.0, 720.0), false, MIN);
        assert_eq!(unsnapped.width, 203.0, "吸附偏好关闭时只按位移");
        // 西边吸到 96：右边固定，宽度跟着变，且不小于最小宽度。
        let west_target = crate::contracts::WorkspaceRect { left: 96.0, top: 400.0, width: 10.0, height: 10.0 };
        let west = tile_gesture_bounds(start, (100.0, 250.0), (98.0, 250.0), TileGestureKind::Resize { north: false, east: false, south: false, west: true }, &[west_target], (1280.0, 720.0), true, MIN);
        assert_eq!((west.left, west.width), (96.0, 204.0), "西边吸到 96，右边不动");
    }

    /// 缩放夹到调用方给的下限（围栏视口下限 / 组件内容下限），不是全局 80×48。
    #[test]
    fn resize_clamps_to_the_minimum_the_caller_resolved()
    {
        let start = crate::contracts::WorkspaceRect { left: 100.0, top: 100.0, width: 400.0, height: 380.0 };
        let prefs = ApplicationPreferences::default();
        let fence = crate::native_ui::render::workspace_scene::fence_minimum(None, &prefs, &crate::native_ui::render::ui_params::UiParams::baseline());
        // 从左上角抓，把指针拖到右下很远：西边与北边越过对侧，只能退回各自下限。
        let squeezed = tile_gesture_bounds(start, (100.0, 100.0), (2000.0, 2000.0), TileGestureKind::Resize { north: true, east: false, south: false, west: true }, &[], (1280.0, 720.0), false, fence);
        assert_eq!((squeezed.width, squeezed.height), fence, "拖动只钳到共享一格下限");
        let global = (crate::contracts::TILE_MIN_WIDTH, crate::contracts::TILE_MIN_HEIGHT);
        let loose = tile_gesture_bounds(start, (100.0, 100.0), (2000.0, 2000.0), TileGestureKind::Resize { north: true, east: false, south: false, west: true }, &[], (1280.0, 720.0), false, global);
        assert_eq!((loose.width, loose.height), (80.0, 48.0), "同一手势换全局下限就只夹到 80×48");
    }

    /// 预览归属：目标屏画同一份冻结内容与落点，跨屏期源屏一份都不留（旧屏及时擦除）。
    #[test]
    fn frozen_bounds_only_one_screen_owns_the_preview()
    {
        let start = crate::contracts::WorkspaceRect { left: 100.0, top: 100.0, width: 400.0, height: 300.0 };
        let bounds = |left: f64, top: f64| crate::contracts::WorkspaceRect { left, top, ..start };
        let gesture = |target: Option<&str>| TileGesture { id: "t".into(), kind: TileGestureKind::Move, start, persist: (400.0, 300.0), minimum: (80.0, 48.0), origin: (0.0, 0.0), current: bounds(140.0, 160.0), grab: (10.0, 10.0), monitors: Vec::new(), target_monitor: target.map(str::to_string) };
        // 同屏拖动：源屏画本地边界，目标屏没有落点。
        assert_eq!(frozen_bounds(Some(&gesture(None)), None), Some(bounds(140.0, 160.0)), "源屏画冻结内容与落点框");
        // 跨屏：源屏一律 None，目标屏用跨屏落点（同一份内容，按目标 DPI 光栅化）。
        let crossing = gesture(Some("B"));
        let cross = bounds(300.0, 120.0);
        assert_eq!(frozen_bounds(Some(&crossing), None), None, "跨屏期源屏不能留一份");
        assert_eq!(frozen_bounds(None, Some(&cross)), Some(cross), "目标屏画跨屏落点");
        assert_eq!(frozen_bounds(None, None), None, "没有手势也没有落点：不画");
    }

    /// 拖边时源块必须留在绘制列表里（内容按临时边界重排）；只有移动才摘掉交给冻结帧。
    /// 这条防回归：曾把任意手势的源块都摘掉，缩放过程只剩空框，看不到当前尺寸的布局。
    #[test]
    fn resize_keeps_the_source_block_for_live_reflow_and_move_hands_it_to_the_frozen_frame()
    {
        use crate::native_ui::render::draw::{Color, DrawCommand, DrawList, Rect};
        let start = crate::contracts::WorkspaceRect { left: 100.0, top: 100.0, width: 400.0, height: 300.0 };
        let gesture = |kind| TileGesture { id: "weather".into(), kind, start, persist: (start.width, start.height), minimum: MIN, origin: (0.0, 0.0), current: start, grab: (10.0, 10.0), monitors: Vec::new(), target_monitor: None };
        let mut list = DrawList::new();
        list.push(DrawCommand::FillRoundRect { rect: Rect::new(0., 0., 10., 10.), radius: 0., color: Color::TRANSPARENT });
        list.finish_block("weather");
        let resize = TileGestureKind::Resize { north: false, east: true, south: false, west: false };
        assert!(!hide_source_for_frozen(&mut list, Some(&gesture(resize))), "缩放不摘源块");
        assert!(list.has_block("weather") && list.len() == 1, "缩放保留实时重排的内容");
        assert!(hide_source_for_frozen(&mut list, Some(&gesture(TileGestureKind::Move))), "移动交给冻结帧");
        assert!(!list.has_block("weather") && list.is_empty(), "移动时源块摘掉，避免与冻结帧双份");
        assert!(!hide_source_for_frozen(&mut list, None), "没有手势不动源块");
    }

    /// 释放提交分支：缩放必须交手势结果，移动只平移原点；点一下和没跨屏都不写盘。
    #[test]
    fn commit_takes_current_for_resize_and_persisted_size_for_move()
    {
        let start = crate::contracts::WorkspaceRect { left: 100.0, top: 100.0, width: 400.0, height: 300.0 };
        let resized = crate::contracts::WorkspaceRect { left: 100.0, top: 100.0, width: 500.0, height: 340.0 };
        let east = TileGestureKind::Resize { north: false, east: true, south: false, west: false };
        assert_eq!(committed_bounds(east, resized, (400.0, 300.0)), resized, "缩放提交手势结果，不被持久宽高盖掉");
        // 折叠移动：可见矩形是折叠尺寸，提交只平移原点、宽高回到持久值。
        let folded_start = crate::contracts::WorkspaceRect { left: 100.0, top: 100.0, width: 400.0, height: 28.0 };
        let moved = crate::contracts::WorkspaceRect { left: 260.0, top: 140.0, width: 400.0, height: 28.0 };
        assert_eq!(committed_bounds(TileGestureKind::Move, moved, (400.0, 300.0)), crate::contracts::WorkspaceRect { left: 260.0, top: 140.0, width: 400.0, height: 300.0 }, "折叠尺寸不写回展开边界");
        // 提交门槛：纯点击不写盘（避免只点一下就把折叠尺寸写回去），跨屏必须提交归属。
        assert!(!gesture_commits(folded_start, folded_start, None), "折叠态点一下不提交");
        assert!(!gesture_commits(start, start, None), "原地按下松开不提交");
        assert!(gesture_commits(moved, folded_start, None), "移动过就提交");
        assert!(gesture_commits(resized, start, None), "缩放改变了尺寸就提交");
        assert!(gesture_commits(start, start, Some("B")), "跨屏即使原地也要提交归属");
    }

    /// 跨屏移动：在目标屏保持逻辑尺寸与握持点，按目标屏工作区钳制并吸附。
    #[test]
    fn cross_monitor_bounds_keeps_grab_point_and_size()
    {
        let start = crate::contracts::WorkspaceRect { left: 100.0, top: 100.0, width: 360.0, height: 280.0 };
        let moved = cross_monitor_bounds(start, (20.0, 30.0), (400.0, 300.0), &[], (1280.0, 720.0), true, MIN);
        assert_eq!(moved, crate::contracts::WorkspaceRect { left: 380.0, top: 270.0, width: 360.0, height: 280.0 }, "握持点与逻辑尺寸都不变");
        // 目标屏上其他格子左边在 384：离 380 只差 4 DIP，吸附过去。
        let target = crate::contracts::WorkspaceRect { left: 384.0, top: 600.0, width: 100.0, height: 100.0 };
        let snapped = cross_monitor_bounds(start, (20.0, 30.0), (400.0, 300.0), &[target], (1280.0, 720.0), true, MIN);
        assert_eq!(snapped.left, 384.0, "跨屏同样按 8 DIP 吸附目标屏边缘");
        // 目标屏更小：往右下拖要被钳进目标工作区。
        let clamped = cross_monitor_bounds(start, (20.0, 30.0), (5000.0, 5000.0), &[], (1024.0, 600.0), true, MIN);
        assert_eq!((clamped.left, clamped.top), (664.0, 320.0), "右下越界钳进目标工作区");
        // 吸附偏好关闭：同样的 6 DIP 差距不再吸附，但工作区钳制照旧。
        let unsnapped = cross_monitor_bounds(start, (20.0, 30.0), (400.0, 300.0), &[target], (1280.0, 720.0), false, MIN);
        assert_eq!(unsnapped.left, 380.0, "component_snap 关闭时不吸附");
        let unsnapped_local = tile_gesture_bounds(start, (100.0, 100.0), (100.0, 100.0), TileGestureKind::Move, &[crate::contracts::WorkspaceRect { left: 106.0, top: 300.0, width: 100.0, height: 100.0 }], (1280.0, 720.0), false, MIN);
        assert_eq!(unsnapped_local.left, 100.0, "同屏移动同样不吸附");
    }

    use crate::contracts::{DesktopHostMonitor, WorkspaceRect};

    /// 构造手势单测用的显示器事实（工作区与屏幕同大小，不模拟任务栏）。
    fn test_monitor(id: &str, primary: bool, work_x: i32, work_y: i32, work_width: u32, work_height: u32, dpi: u32) -> DesktopHostMonitor { DesktopHostMonitor { id: id.to_string(), name: id.to_string(), primary, x: work_x, y: work_y, width: work_width, height: work_height, work_x, work_y, work_width, work_height, scale_factor: f64::from(dpi) / 96.0, dpi } }

    /// 构造同屏起点的手势：抓取偏移由按下指针相对格子左上角决定。
    fn test_gesture(kind: TileGestureKind, start: WorkspaceRect, origin: (f32, f32), monitors: Vec<DesktopHostMonitor>, target_monitor: Option<&str>) -> TileGesture { TileGesture { id: "tile".into(), kind, start, persist: (start.width, start.height), minimum: MIN, origin, current: start, grab: (origin.0 - start.left as f32, origin.1 - start.top as f32), monitors, target_monitor: target_monitor.map(str::to_string) } }

    /// 次屏同屏松手：移动与缩放都必须显式提交源屏（次屏），不能再因 target_monitor=None 回退主屏。
    #[test]
    fn secondary_same_screen_release_keeps_secondary_for_move_and_resize()
    {
        let primary = test_monitor("DISPLAY1", true, 0, 0, 1920, 1040, 96);
        let secondary = test_monitor("DISPLAY2", false, 1920, 0, 1600, 900, 96);
        let source = GestureScreen::from_monitor(&secondary);
        let start = WorkspaceRect { left: 100.0, top: 100.0, width: 400.0, height: 300.0 };
        let monitors = vec![primary, secondary];
        let moved = test_gesture(TileGestureKind::Move, start, (120.0, 120.0), monitors.clone(), None);
        let physical = (source.origin.0 + 220.0 * source.scale, source.origin.1 + 180.0 * source.scale);
        let (monitor, bounds) = gesture_release_plan(&moved, &source, physical, |_| Vec::new(), true).expect("次屏内拖动松手应提交");
        assert_eq!(monitor, "DISPLAY2", "次屏同屏移动必须显式提交次屏");
        assert_eq!(bounds, WorkspaceRect { left: 200.0, top: 160.0, width: 400.0, height: 300.0 });
        let east = TileGestureKind::Resize { north: false, east: true, south: false, west: false };
        let resized = test_gesture(east, start, (120.0, 120.0), monitors, None);
        let physical = (source.origin.0 + 220.0 * source.scale, source.origin.1 + 120.0 * source.scale);
        let (monitor, bounds) = gesture_release_plan(&resized, &source, physical, |_| Vec::new(), false).expect("次屏内缩放松手应提交");
        assert_eq!(monitor, "DISPLAY2", "次屏缩放必须仍提交次屏");
        assert_eq!(bounds, WorkspaceRect { left: 100.0, top: 100.0, width: 500.0, height: 300.0 });
    }

    /// 指针进入任务栏（不在任何工作区）不取消缩放：仍按源屏工作区钳制并提交；无枚举事实时回退源屏。
    #[test]
    fn taskbar_outside_work_keeps_resize_and_clamps_to_source()
    {
        let primary = test_monitor("DISPLAY1", true, 0, 0, 1920, 1040, 96);
        let secondary = test_monitor("DISPLAY2", false, 1920, 0, 1600, 900, 96);
        let source = GestureScreen::from_monitor(&secondary);
        let start = WorkspaceRect { left: 100.0, top: 100.0, width: 400.0, height: 300.0 };
        let east_south = TileGestureKind::Resize { north: false, east: true, south: true, west: false };
        let gesture = test_gesture(east_south, start, (120.0, 120.0), vec![primary, secondary], None);
        // 次屏工作区高 900 DIP；指针本地 y=960 已落在任务栏，x 前进 80。
        let physical = (source.origin.0 + 200.0 * source.scale, source.origin.1 + 960.0 * source.scale);
        assert!(monitor_at_point(&gesture.monitors, physical).is_none(), "任务栏不属于工作区");
        let step = gesture_pointer_step(&gesture, &source, physical, |_| Vec::new(), false);
        assert_eq!((step.screen.id.as_str(), step.crossing), ("DISPLAY2", false), "缩放进任务栏仍留在源屏且不跨屏");
        assert_eq!(step.bounds, WorkspaceRect { left: 100.0, top: 100.0, width: 480.0, height: 800.0 }, "东/南边按工作区右/下边钳制");
        let (monitor, bounds) = gesture_release_plan(&gesture, &source, physical, |_| Vec::new(), false).expect("越界松手仍按边界提交");
        assert_eq!(monitor, "DISPLAY2");
        assert_eq!(bounds, step.bounds);
        // 枚举失败导致 monitors 为空时，Resize 也必须回退源屏而不是取消/主屏。
        let no_monitors = test_gesture(east_south, start, (120.0, 120.0), Vec::new(), None);
        let (monitor, _) = gesture_release_plan(&no_monitors, &source, physical, |_| Vec::new(), false).expect("缺枚举事实也按源屏提交");
        assert_eq!(monitor, "DISPLAY2", "target_monitor=None 且无命中回退源屏");
    }

    /// 移动进任务栏/屏外：已跨屏用最后有效目标屏钳制，未跨屏用源屏钳制，不再取消或提交主屏。
    #[test]
    fn move_out_of_work_uses_last_valid_monitor_or_source()
    {
        let primary = test_monitor("DISPLAY1", true, 0, 0, 1920, 1040, 96);
        let secondary = test_monitor("DISPLAY2", false, -1920, 0, 2400, 1440, 144);
        let source = GestureScreen::from_monitor(&primary);
        let target = GestureScreen::from_monitor(&secondary);
        let start = WorkspaceRect { left: 100.0, top: 100.0, width: 400.0, height: 300.0 };
        let monitors = vec![primary, secondary];
        // 已跨到次屏（target_monitor=Some(DISPLAY2)）；次屏工作区高 960 DIP，指针在其下 20 DIP 的任务栏。
        let crossed = test_gesture(TileGestureKind::Move, start, (120.0, 120.0), monitors.clone(), Some("DISPLAY2"));
        let taskbar = (target.origin.0 + 600.0 * target.scale, target.origin.1 + 980.0 * target.scale);
        assert!(monitor_at_point(&crossed.monitors, taskbar).is_none());
        let step = gesture_pointer_step(&crossed, &source, taskbar, |_| Vec::new(), false);
        assert_eq!((step.screen.id.as_str(), step.crossing), ("DISPLAY2", true));
        assert_eq!(step.bounds.top, 660.0, "次屏任务栏钳到目标屏工作区底部");
        assert!(step.bounds.left >= 0.0 && step.bounds.left + step.bounds.width <= 1600.0);
        let (monitor, bounds) = gesture_release_plan(&crossed, &source, taskbar, |_| Vec::new(), false).expect("任务栏松手提交最后有效目标屏");
        assert_eq!(monitor, "DISPLAY2");
        assert_eq!(bounds, step.bounds);
        // 从未跨屏（target_monitor=None）时在源屏任务栏移动：回退源屏工作区钳制。
        let same = test_gesture(TileGestureKind::Move, start, (120.0, 120.0), monitors, None);
        let source_taskbar = (source.origin.0 + 500.0 * source.scale, source.origin.1 + 1040.0 * source.scale);
        assert!(monitor_at_point(&same.monitors, source_taskbar).is_none());
        let (monitor, bounds) = gesture_release_plan(&same, &source, source_taskbar, |_| Vec::new(), false).expect("源屏任务栏移动仍提交源屏");
        assert_eq!(monitor, "DISPLAY1");
        assert_eq!((bounds.left, bounds.top), (480.0, 740.0), "源屏内位移与底部钳制");
        let (monitor, _) = gesture_release_plan(&same, &source, (-5000.0, -5000.0), |_| Vec::new(), false).expect("屏外移动同样回退源屏");
        assert_eq!(monitor, "DISPLAY1", "屏外未跨屏仍提交源屏");
    }

    /// 负原点、异 DPI 的次屏：跨屏命中正常，且握持偏移换算到目标屏 DIP，物理抓取点不漂移。
    #[test]
    fn cross_dpi_move_keeps_physical_grab_offset_on_negative_origin_monitor()
    {
        let primary = test_monitor("DISPLAY1", true, 0, 0, 1920, 1040, 96);
        let secondary = test_monitor("DISPLAY2", false, -1920, 0, 2400, 1440, 144);
        let source = GestureScreen::from_monitor(&primary);
        let start = WorkspaceRect { left: 100.0, top: 100.0, width: 400.0, height: 300.0 };
        let gesture = test_gesture(TileGestureKind::Move, start, (120.0, 130.0), vec![primary, secondary], None);
        // 次屏物理原点 -1920、DPI 144（scale=1.5）；指针在该屏工作区物理 (-1000,500)。
        let physical = (-1000.0, 500.0);
        assert_eq!(monitor_at_point(&gesture.monitors, physical).map(|monitor| monitor.id.as_str()), Some("DISPLAY2"), "负原点次屏应命中");
        let step = gesture_pointer_step(&gesture, &source, physical, |_| Vec::new(), false);
        assert_eq!((step.screen.id.as_str(), step.crossing), ("DISPLAY2", true));
        // 源屏抓取偏移 (20,30) DIP = 物理 (20,30)px；目标屏左/上 = (920-20)/1.5、(500-30)/1.5。
        assert!((step.bounds.left - 600.0).abs() < 1e-3, "异 DPI 跨屏保持物理抓取点：left={}", step.bounds.left);
        assert!((step.bounds.top - 470.0 / 1.5).abs() < 1e-3, "异 DPI 跨屏保持物理抓取点：top={}", step.bounds.top);
        assert_eq!((step.bounds.width, step.bounds.height), (400.0, 300.0), "跨屏保持逻辑尺寸");
    }

    /// 缩放最小尺寸大于工作区、对侧边不足下限、起点越界时，结果仍合法地留在工作区内。
    #[test]
    fn resize_minimum_and_opposite_edge_stay_inside_work_area()
    {
        let start = WorkspaceRect { left: 100.0, top: 100.0, width: 100.0, height: 60.0 };
        let east_south = TileGestureKind::Resize { north: false, east: true, south: true, west: false };
        // 最小外框 300×200 比工作区 160×120 还大：封顶到工作区，不产生负坐标/越界尺寸。
        let huge = tile_gesture_bounds(start, (100.0, 100.0), (500.0, 500.0), east_south, &[], (160.0, 120.0), true, (300.0, 200.0));
        assert_eq!((huge.left, huge.top, huge.width, huge.height), (0.0, 0.0, 160.0, 120.0), "下限大于工作区时封顶到工作区");
        // 西/北动边把指针拖向远处：起点较小时对侧边向工作区内补足下限，不出现负 left/top。
        let west_north = TileGestureKind::Resize { north: true, east: false, south: false, west: true };
        let small = WorkspaceRect { left: 0.0, top: 0.0, width: 40.0, height: 30.0 };
        let expanded = tile_gesture_bounds(small, (10.0, 10.0), (-40.0, -40.0), west_north, &[], (1280.0, 720.0), true, MIN);
        assert_eq!((expanded.left, expanded.top, expanded.width, expanded.height), (0.0, 0.0, 80.0, 48.0), "对侧边向工作区内补足最小尺寸");
        // 东边靠近工作区右端且起点宽度不足下限：对侧边整体左移让出最小宽度；未动的纵向也补足并留在工作区。
        let near_end = WorkspaceRect { left: 900.0, top: 600.0, width: 80.0, height: 60.0 };
        let east = TileGestureKind::Resize { north: false, east: true, south: false, west: false };
        let grown = tile_gesture_bounds(near_end, (980.0, 630.0), (980.0, 630.0), east, &[], (1000.0, 720.0), true, (300.0, 200.0));
        assert_eq!((grown.left, grown.top, grown.width, grown.height), (700.0, 520.0, 300.0, 200.0), "右/下端让位并合法铺满工作区下限");
        assert_eq!((grown.left + grown.width, grown.top + grown.height), (1000.0, 720.0), "结果不越出工作区");
    }

    /// Esc 取消两态且不提交；原地松手（纯点击）也不产生提交计划。
    #[test]
    fn escape_cancels_tile_gesture_and_plain_click_does_not_commit()
    {
        let secondary = test_monitor("DISPLAY2", false, -1600, 0, 1600, 900, 96);
        let source = GestureScreen::from_monitor(&secondary);
        let start = WorkspaceRect { left: 100.0, top: 100.0, width: 400.0, height: 300.0 };
        let gesture = test_gesture(TileGestureKind::Resize { north: false, east: true, south: false, west: false }, start, (500.0, 250.0), vec![secondary], None);
        let mut press = Some(gesture.clone());
        let mut drag = Some(gesture.clone());
        assert!(cancel_tile_gesture(&mut press, &mut drag), "Esc 取消进行中的手势应报告已处理");
        assert!(press.is_none() && drag.is_none(), "Esc 同时清空按下与拖动状态，不保留会话");
        assert!(!cancel_tile_gesture(&mut press, &mut drag), "没有手势时 Esc 不误报");
        let mut press_only = Some(gesture.clone());
        let mut empty_drag = None;
        assert!(cancel_tile_gesture(&mut press_only, &mut empty_drag) && press_only.is_none(), "仅按下阶段也可取消");
        // 纯点击（原地松手且未跨屏）不产生提交计划。
        let release = (source.origin.0 + 500.0 * source.scale, source.origin.1 + 250.0 * source.scale);
        assert_eq!(gesture_release_plan(&gesture, &source, release, |_| Vec::new(), false), None, "纯点击不提交");
    }
}

#[cfg(test)]
#[path = "resident_weather_replay_test.rs"]
mod weather_replay_tests;

#[cfg(test)]
mod portal_drop_target_tests
{
    use super::*;
    use crate::contracts::HitRegion;

    /// 命中区只带门户身份，投放端靠 target_path 认目录；发布时必须把会话当前目录补进门户那一条，
    /// 其余区域（成员、普通组件、围栏）保持空，避免把别的东西当目录目标。
    #[test]
    fn portal_regions_get_the_session_current_directory()
    {
        let region = |id: &str, kind: &str| HitRegion { id: id.into(), kind: kind.into(), left: 0.0, top: 0.0, width: 10.0, height: 10.0, priority: 0, target_path: None };
        let mut regions = vec![region("portal", "component"), region("fence", "fence"), region("item.txt", "desktop-item"), region("music", "component")];
        fill_portal_targets(&mut regions, |id| (id == "portal").then(|| "D:/Project/child".to_string()));
        assert_eq!(regions[0].target_path.as_deref(), Some("D:/Project/child"), "门户补上当前目录");
        assert!(regions[1..].iter().all(|region| region.target_path.is_none()), "其它区域不得被当成目录目标");
    }

    /// 门户导航改的是「投放目标目录」，命中区必须跟着重发；漏掉就会按上一份旧目录移动真实文件。
    #[test]
    fn portal_reload_republishes_hits()
    {
        assert!(hits_follow_reload(crate::native_ui::render::content::RELOAD_PORTAL), "门户重读要重发命中区");
        assert!(hits_follow_reload(crate::native_ui::render::content::RELOAD_SCENE), "场景变化要重发命中区");
        assert!(!hits_follow_reload(0), "无重读不重发");
    }
}

#[cfg(test)]
mod weather_forecast_tests
{
    use super::*;

    /// 一次权威事件：桌面与岛**都**拿到同一份（同一个绑定键），互不吞掉；没有岛时唤醒是空操作。
    /// 这条只验证分发与槽位，不读盘（路径里没有磁盘调用）。
    #[test]
    fn one_forecast_reaches_both_consumers()
    {
        let _wake_guard = super::super::island_runtime::lock_test_island_wake();
        let forecast = serde_json::json!({ "source": "foreca", "city": { "id": "c-1" }, "revision": 3 });
        let key = forecast_binding_key(&forecast);
        // 岛未运行时**不入槽**（不积累）：先断言这一点。
        let _ = take_island_weather_forecasts();
        super::super::island_runtime::clear_test_island_wake();
        weather_forecast(&forecast, true);
        assert!(take_island_weather_forecasts().is_empty(), "没有岛消费者时不积累 payload");
        // 岛在运行时：桌面与岛各拿一份，且是同一份。
        let _alive = super::super::island_runtime::install_test_island_wake();
        weather_forecast(&forecast, true);
        for i in 0..12
        {
            weather_forecast(&serde_json::json!({"source":"foreca","city":{"id":format!("other-{i}")}}), false);
        }
        let desktop = take_weather_forecasts();
        let island = take_island_weather_forecasts();
        super::super::island_runtime::clear_test_island_wake();
        assert_eq!(desktop.len(), 13, "超过8个活动桌面绑定都应保留");
        assert_eq!(island.len(), 1, "岛也拿走一份（不是 0）");
        let matching = desktop.iter().find(|v| forecast_binding_key(v) == key).unwrap();
        assert!(std::sync::Arc::ptr_eq(matching, &island[0]), "无关更新不能顶掉浮岛绑定，且两呈现消费同一 Arc");
        // 取空之后不会重复消费。
        assert!(take_weather_forecasts().is_empty());
        assert!(take_island_weather_forecasts().is_empty());
        assert!(take_island_weather_forecasts().is_empty());
    }

    /// 相邻到达的两个绑定不能被单一"最新一份"槽吞掉：键按 (source, city.id) 区分，
    /// 同键后到覆盖先到，异键共存。
    #[test]
    fn adjacent_forecasts_keep_distinct_bindings()
    {
        let a = serde_json::json!({ "source": "foreca", "city": { "id": "c-1" } });
        let b = serde_json::json!({ "source": "open-meteo", "city": { "id": "c-2" } });
        let a2 = serde_json::json!({ "source": "foreca", "city": { "id": "c-1" }, "revision": 9 });
        assert_ne!(forecast_binding_key(&a), forecast_binding_key(&b), "不同来源/城市必须是不同键");
        assert_eq!(forecast_binding_key(&a), forecast_binding_key(&a2), "同绑定的更新落在同一个键");
        // 同一绑定的城市换了也算新键（不同呈现位各自更新，而不是互相覆盖）。
        let a3 = serde_json::json!({ "source": "foreca", "city": { "id": "c-9" } });
        assert_ne!(forecast_binding_key(&a), forecast_binding_key(&a3));
    }
}

#[cfg(test)]
mod drag_pause_tests
{
    use super::*;

    /// 只在本测试的消息窗口上派发真实 IDropTarget::DragOver；不进入系统鼠标拖放。
    unsafe extern "system" fn probe_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT
    {
        use windows::Win32::System::{
            Ole::{DROPEFFECT_COPY, IDropTarget},
            SystemServices::MODIFIERKEYS_FLAGS,
        };
        if msg == WM_APP + 1
        {
            let target = unsafe { &*(GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const IDropTarget) };
            let mut effect = DROPEFFECT_COPY;
            return LRESULT(unsafe { target.DragOver(MODIFIERKEYS_FLAGS(0), Default::default(), &mut effect) }.is_ok() as isize);
        }
        unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
    }

    /// 回归：准备在交接线程跑（泵仍服务自有窗口消息），启动动作必须回到拥有窗口与捕获的泵线程执行。
    #[test]
    fn prepare_stays_off_pump_and_start_runs_on_the_pump()
    {
        let _serial = crate::backend::platform::windows::drag_test_lock();
        use crate::backend::platform::windows::drop_target::{DropPhase, create_drop_target};
        use windows::Win32::{
            System::{Com::IDataObject, Ole::*, SystemServices::MODIFIERKEYS_FLAGS},
            UI::Shell::{BHID_DataObject, IShellItem, SHCreateItemFromParsingName},
        };
        unsafe { OleInitialize(None) }.unwrap();
        let name = w!("DesktopTools.G2.Barrier");
        let instance = HINSTANCE(unsafe { GetModuleHandleW(None) }.unwrap().0);
        let class = WNDCLASSW { hInstance: instance, lpszClassName: name, lpfnWndProc: Some(probe_proc), ..Default::default() };
        assert_ne!(unsafe { RegisterClassW(&class) }, 0);
        let hwnd = unsafe { CreateWindowExW(Default::default(), name, None, Default::default(), 0, 0, 0, 0, Some(HWND_MESSAGE), None, Some(instance), None) }.unwrap();
        let (ack, received) = std::sync::mpsc::channel();
        let owner = thread::current().id();
        let target = create_drop_target(
            Some(hwnd),
            std::rc::Rc::new(move |phase| {
                if matches!(phase, DropPhase::Over(..))
                {
                    let _ = ack.send(thread::current().id());
                }
                Ok(DROPEFFECT_COPY)
            }),
        );
        unsafe {
            RegisterDragDrop(hwnd, &target).unwrap();
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, (&target as *const IDropTarget) as isize);
        }
        let folder = std::env::current_dir().unwrap(); // 只读工作区目录身份，不读取个人文件。
        let item: IShellItem = unsafe { SHCreateItemFromParsingName(&windows::core::HSTRING::from(folder.as_os_str()), None) }.unwrap();
        let data: IDataObject = unsafe { item.BindToHandler(None, &BHID_DataObject) }.unwrap();
        unsafe { target.DragEnter(&data, MODIFIERKEYS_FLAGS(0), Default::default(), &mut DROPEFFECT_COPY.clone()) }.unwrap();
        // 交接线程准备阶段阻塞并投递一条自有消息，证明泵线程没被准备等待占住。
        let (prepare_entered, prepare_observed) = std::sync::mpsc::channel();
        let (release_prepare, release_gate) = std::sync::mpsc::channel::<()>();
        let address = hwnd.0 as usize;
        let (started, start_result) = std::sync::mpsc::channel();
        let mut slot = None;
        assert!(
            begin_system_drag(
                &mut slot,
                vec!["item".into()],
                move |items| {
                    assert_eq!(items, ["item"]);
                    prepare_entered.send(thread::current().id()).unwrap();
                    unsafe { PostMessageW(Some(HWND(address as *mut _)), WM_APP + 1, WPARAM(0), LPARAM(0)) }.unwrap();
                    release_gate.recv_timeout(Duration::from_secs(5)).unwrap();
                    Some("prepared")
                },
                move |prepared, lifetime| {
                    started.send((thread::current().id(), lifetime.begin(), prepared)).unwrap();
                }
            )
            .unwrap()
        );
        assert!(!begin_system_drag(&mut slot, vec!["other".into()], |_| panic!("不应二次准备"), |_: (), _| unreachable!()).unwrap());
        let prepare_thread = prepare_observed.recv_timeout(Duration::from_secs(2)).unwrap();
        let until = Instant::now() + Duration::from_secs(5);
        let mut served = None;
        while served.is_none()
        {
            assert!(Instant::now() < until, "准备等待期间泵线程未服务自有窗口消息");
            assert!(!pump_resident_messages());
            served = received.recv_timeout(Duration::from_millis(5)).ok();
        }
        assert_ne!(prepare_thread, owner, "准备必须留在交接线程，不能占用泵线程");
        assert_eq!(served, Some(owner), "准备等待期间泵线程仍能服务目标回调");
        release_prepare.send(()).unwrap();
        // 启动动作只能在泵线程（本线程）取走执行；交接线程等它结束后才收尾。
        let until = Instant::now() + Duration::from_secs(5);
        while !take_pending_drag_start(&slot).is_some_and(|action| {
            action();
            true
        })
        {
            assert!(Instant::now() < until, "准备完成后启动动作未交回泵线程");
            assert!(!pump_resident_messages());
            unsafe {
                MsgWaitForMultipleObjectsEx(None, 10, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
            }
        }
        let (start_thread, began, prepared) = start_result.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(start_thread, owner, "DoDragDrop 必须回到拥有窗口与捕获的泵线程");
        assert!(began, "未取消的启动应能占用拖放闸门");
        assert_eq!(prepared, "prepared");
        let until = Instant::now() + Duration::from_secs(2);
        while slot.as_ref().is_some_and(|drag| matches!(drag.finished.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)))
        {
            assert!(Instant::now() < until, "交接线程未在启动动作结束后收尾");
            thread::sleep(Duration::from_millis(5));
        }
        reap_drag(&mut slot);
        assert!(slot.is_none(), "完成的一笔必须回收，不能占住下一次拖放");
        unsafe {
            target.DragLeave().unwrap();
            RevokeDragDrop(hwnd).unwrap();
            DestroyWindow(hwnd).unwrap();
            UnregisterClassW(name, Some(instance)).unwrap();
        }
        drop((target, data, item));
        unsafe { OleUninitialize() };
    }

    /// 原宿主销毁后，迟到准备结果仍要回收；不能派发旧源，也不能占用新宿主的守卫。
    #[test]
    fn closed_host_cannot_start_late_preparation()
    {
        let _serial = crate::backend::platform::windows::drag_test_lock();
        let (release, held) = std::sync::mpsc::channel();
        let (entered, ready) = std::sync::mpsc::channel();
        let (result, done) = std::sync::mpsc::channel();
        let mut slot = None;
        assert!(
            begin_system_drag(
                &mut slot,
                vec!["item".into()],
                move |_| {
                    entered.send(()).unwrap();
                    held.recv_timeout(Duration::from_secs(2)).unwrap();
                    Some(())
                },
                move |(), lifetime| result.send(lifetime.begin()).unwrap()
            )
            .unwrap()
        );
        ready.recv_timeout(Duration::from_secs(2)).unwrap();
        drop(slot.take());
        release.send(()).unwrap();
        assert!(!done.recv_timeout(Duration::from_secs(2)).unwrap());
        let released = DragLifetime::default();
        released.release_before_start();
        assert!(!released.begin());
        let running = DragLifetime::default();
        assert!(running.begin());
        running.release_before_start();
        assert!(!running.cancelled());
        running.cancel();
        assert!(running.cancelled());
    }
}

#[cfg(test)]
mod debug_release_tests
{
    use super::*;

    /// 正式命中 → 按下 → 松开的完整判定：同控件只发一次（替身用"通知条数"计数），释放到别处为 0。
    #[test]
    fn debug_buttons_fire_exactly_once_only_on_matching_release()
    {
        let instance = ("debug".to_string(), "debug-toast-all".to_string());
        // 同实例同控件：归属命中，且发出的通知条数就是"一次点击一次发放"。
        assert_eq!(debug_release_control(Some(&instance), Some(&instance)), Some("debug-toast"));
        assert_eq!(super::super::content::debug_notifications("debug-toast-all").len(), 5, "连发按钮一次放出 5 条，不是 0 也不是 10");
        assert_eq!(super::super::content::debug_notifications("debug-toast-info").len(), 1);
        // 释放到别处：换控件、换实例、没按下过 —— 一律 0 次。
        let elsewhere = ("debug".to_string(), "debug-toast-info".to_string());
        let other_instance = ("other".to_string(), "debug-toast-all".to_string());
        assert_eq!(debug_release_control(Some(&instance), Some(&elsewhere)), None, "换了控件不发");
        assert_eq!(debug_release_control(Some(&instance), Some(&other_instance)), None, "换了实例不发");
        assert_eq!(debug_release_control(Some(&instance), None), None, "释放到空白处不发");
        assert_eq!(debug_release_control(None, Some(&instance)), None, "没按下过不发");
        // 退出按钮走同一条归属判定，且不是通知。
        let exit = ("debug".to_string(), "debug-exit".to_string());
        assert_eq!(debug_release_control(Some(&exit), Some(&exit)), Some("debug-exit"));
        assert!(super::super::content::debug_notifications("debug-exit").is_empty(), "退出按钮不产生通知");
        // 非调试控件不进入这条判定（照旧走 control_release）。
        let other = ("fence".to_string(), "collect-collapse".to_string());
        assert_eq!(debug_release_control(Some(&other), Some(&other)), None);
    }

    /// 回归：真实命中图上围栏与门户的标题带、四边、两角都必须取得到手势。
    /// 遮挡判定只能用「上层的显示矩形」，不能让背景或格子自己把标题/手柄判成被盖住。
    #[test]
    fn fence_and_portal_titles_and_handles_are_grabbable()
    {
        use crate::native_ui::render::input::HitEntry;
        use crate::native_ui::render::workspace_scene::scene_hits;
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "unclassifiedItems": [], "components": [],
            "fences": [{ "id": "f", "title": "资料", "monitorId": "A", "bounds": { "left": 40, "top": 40, "width": 320, "height": 240 }, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 240, "zIndex": 1 }],
            "folderPortals": [{ "id": "p", "rootPath": "C:\\资料", "monitorId": "A", "bounds": { "left": 500, "top": 40, "width": 300, "height": 280 }, "zIndex": 0, "appearance": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": false, "autoExpand": true } }]
        }))
        .expect("围栏与门户场景");
        let p = ApplicationPreferences::default();
        let g = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, 1920, 1080), DpiScale::new(96));
        let hits = scene_hits(&scene, &p, "A", g, None, None, &crate::native_ui::render::ui_params::UiParams::load(&p));
        let entries: Vec<&HitEntry> = hits.iter().collect();
        let gesture = |point: (f32, f32)| gesture_at(&entries, point, |_| Some(false)).map(|(_, kind)| kind);
        for id in ["f", "p"]
        {
            let rect = hits.iter().find(|entry| entry.id == id).map(|entry| entry.rect).expect("格子应有命中条目");
            // 标题带中段（避开右侧 76 DIP 工具列）：按下即移动。
            assert_eq!(gesture((rect.x + 40., rect.y + 14.)), Some(TileGestureKind::Move), "{id} 标题带可拖动");
            let mid_y = rect.y + rect.height / 2.;
            let mid_x = rect.x + rect.width / 2.;
            // 四边：手柄带在矩形内外各半，抓边即单向缩放。
            assert_eq!(gesture((rect.x + 2., mid_y)), Some(TileGestureKind::Resize { north: false, east: false, south: false, west: true }), "{id} 左边");
            assert_eq!(gesture((rect.right() - 2., mid_y)), Some(TileGestureKind::Resize { north: false, east: true, south: false, west: false }), "{id} 右边");
            assert_eq!(gesture((mid_x, rect.y + 2.)), Some(TileGestureKind::Resize { north: true, east: false, south: false, west: false }), "{id} 上边");
            assert_eq!(gesture((mid_x, rect.bottom() - 2.)), Some(TileGestureKind::Resize { north: false, east: false, south: true, west: false }), "{id} 下边");
            // 两角双向缩放。
            assert_eq!(gesture((rect.x + 2., rect.y + 2.)), Some(TileGestureKind::Resize { north: true, east: false, south: false, west: true }), "{id} 左上角");
            assert_eq!(gesture((rect.right() - 2., rect.bottom() - 2.)), Some(TileGestureKind::Resize { north: false, east: true, south: true, west: false }), "{id} 右下角");
            // 内容区不进入手势（成员拖动/选择归桌面项目链路）。
            assert_eq!(gesture((mid_x, mid_y + 40.)), None, "{id} 内容区不登记格子手势");
        }
    }

    /// 上层显示区挡住下层标题和手柄；外探的手柄仍可在未遮挡处抓取。
    #[test]
    fn higher_display_blocks_only_covered_gestures()
    {
        use crate::native_ui::render::input::HitEntry;
        let lower = HitEntry::new("lower", TargetKind::Fence, super::super::draw::Rect::new(100., 100., 200., 200.), 28., Vec::new(), 50, 1000, None);
        // 上层显示区从标题上方开始，压住下层标题带；它自己的标题带在上半部分，不在被压的点上。
        let upper = HitEntry::new("upper", TargetKind::Component, super::super::draw::Rect::new(120., 60., 200., 200.), 28., Vec::new(), 60, 1001, None);
        let entries = vec![&lower, &upper];
        // 下层标题带同时落在上层显示区内：标题拖拽让位（上一轮的遮挡规则保持）。
        assert_eq!(gesture_at(&entries, (200., 110.), |_| Some(false)), None, "被盖住的下层标题不能拖");
        // 手柄的内侧与外探部分都不能在同一上层显示区内透传。
        for point in [(298., 200.), (302., 200.)]
        {
            let zone = gesture_at(&entries, point, |_| Some(false));
            assert_eq!(zone, None, "被盖住的下层缩放不可命中：{point:?}");
            assert_eq!(cursor_for(zone.map(|(_, kind)| kind)), DesktopCursor::Arrow);
        }
        assert_eq!(gesture_at(&entries, (302., 280.), |_| Some(false)), Some((0, TileGestureKind::Resize { north: false, east: true, south: false, west: false })), "露出的外侧手柄仍可缩放");
        // 没被盖住的标题依然可拖。
        assert_eq!(gesture_at(&entries, (110., 110.), |_| Some(false)), Some((0, TileGestureKind::Move)), "露出的标题仍可移动");
    }

    /// 启动失败重试：第 2 次成功只调用 2 次；全失败调用次数等于上限，不多试。
    #[test]
    fn startup_retries_stop_at_first_success_and_are_bounded()
    {
        let mut calls = 0;
        let ok = run_with_retries(3, Duration::ZERO, || {
            calls += 1;
            if calls == 2 { Ok(calls) } else { Err(Error::new(E_FAIL, "接管未就绪")) }
        });
        assert_eq!((ok.expect("第二次应成功"), calls), (2, 2), "第 2 次成功即停止重试");
        let mut calls = 0;
        let failed = run_with_retries(3, Duration::ZERO, || {
            calls += 1;
            Err::<u32, _>(Error::new(E_FAIL, "接管未就绪"))
        });
        assert!(failed.is_err() && calls == 3, "全部失败只试到上限");
        let mut calls = 0;
        assert_eq!(
            run_with_retries(0, Duration::ZERO, || {
                calls += 1;
                Ok::<u32, Error>(7)
            })
            .expect("至少尝试一次"),
            7
        );
        assert_eq!(calls, 1, "上限 0 也至少试一次");
    }

    /// Delete 只删选择集合；没有选择时不猜焦点格子，其它键不删除。
    #[test]
    fn delete_key_deletes_only_the_selection()
    {
        let selection = vec!["C:\\Users\\TIAmo\\Desktop\\a.png".to_string()];
        assert_eq!(delete_request(0x2E, &selection), Some(selection.clone()), "Del 删除选择集合");
        assert_eq!(delete_request(0x2E, &[]), None, "没有选择不删");
        assert_eq!(delete_request(0x2D, &selection), None, "其它键不删除");
    }

    /// 菜单键与 Shift+F10 锚在焦点桌面项目；多选保留整组，单选焦点不拖上别的项，重复/容器不猜菜单。
    #[test]
    fn keyboard_context_menu_routes_only_focused_desktop_item_to_shell()
    {
        use crate::contracts::WorkspaceContextMenuTarget;
        use crate::native_ui::render::input::HitEntry;
        let item = |id: &str, x: f32| HitEntry::new(id, TargetKind::Item, Rect::new(x, 20., 80., 40.), 0., Vec::new(), 70, 1, None);
        let scene = HitScene::new(vec![item("a", 0.), item("b", 100.)], Some("b"));
        let selected = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let group = selected(&["a", "b"]);
        let expected_group = (WorkspaceContextMenuTarget::Items { item_ids: group.clone() }, (140., 40.));
        assert_eq!(keyboard_context_menu_request(0x5D, 0, false, &scene, Some("b"), &group), Some(expected_group.clone()), "菜单键保留包含焦点项的多选整组");
        assert_eq!(keyboard_context_menu_request(0x79, 0, true, &scene, Some("b"), &group), Some(expected_group), "Shift+F10 与菜单键同义");
        let only_focus = selected(&["b"]);
        assert_eq!(keyboard_context_menu_request(0x5D, 0, false, &scene, Some("b"), &selected(&["a"])), Some((WorkspaceContextMenuTarget::Items { item_ids: only_focus.clone() }, (140., 40.))), "焦点不在旧选择里时只以焦点项为菜单目标");
        assert_eq!(keyboard_context_menu_request(0x5D, 0, false, &scene, Some("a"), &[]), Some((WorkspaceContextMenuTarget::Items { item_ids: selected(&["a"]) }, (40., 40.))), "未选择也可为焦点项开菜单");
        assert_eq!(keyboard_context_menu_request(0x5D, 1 << 30, false, &scene, Some("b"), &group), None, "按住自动重复不能反复开菜单");
        assert_eq!(keyboard_context_menu_request(0x79, 0, false, &scene, Some("b"), &group), None, "单按 F10 不冒充 Shift+F10");
        assert_eq!(keyboard_context_menu_request(0x41, 0, false, &scene, Some("b"), &group), None, "无关按键不开菜单");
        assert_eq!(keyboard_context_menu_request(0x5D, 0, false, &scene, None, &[]), None, "没有焦点不猜项目");
        let containers = HitScene::new(vec![HitEntry::new("f", TargetKind::Fence, Rect::new(0., 0., 200., 200.), 28., Vec::new(), 50, 1, None)], Some("f"));
        assert_eq!(keyboard_context_menu_request(0x5D, 0, false, &containers, Some("f"), &[]), None, "容器不误走桌面项目 Shell 菜单");
        assert_eq!(normalized_system_key_message(WM_SYSKEYDOWN, 0x79, true, false), Some(WM_KEYDOWN), "Shift+F10 规范到同一按键处理路径");
        assert_eq!(normalized_system_key_message(WM_SYSKEYDOWN, 0x79, false, false), None, "单按 F10 保留系统行为");
        assert_eq!(normalized_system_key_message(WM_SYSKEYDOWN, 0x79, true, true), None, "Alt+Shift+F10 保持系统原路");
        assert_eq!(normalized_system_key_message(WM_SYSKEYDOWN, 0x41, true, false), None, "非 F10 系统按键不冒充菜单键");
    }

    /// 删除把焦点项也删掉时立即把细焦点描边交给阅读顺序下一项；容器焦点或其成员删除不误换容器。
    #[test]
    fn deleting_focused_item_moves_focus_to_nearest_survivor_not_stale_outline()
    {
        use crate::native_ui::render::input::HitEntry;
        let item = |id: &str, x: f32| HitEntry::new(id, TargetKind::Item, Rect::new(x, 0., 60., 60.), 0., Vec::new(), 70, 1, None);
        let scene = HitScene::new(vec![item("a", 0.), item("b", 100.), item("c", 200.)], None);
        assert_eq!(scene.focus_candidates().iter().map(|entry| entry.id.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        let deleted = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        assert_eq!(next_focus_after_delete(&scene, Some("b"), &deleted(&["b"])), Some("c".into()), "中间项删除后向下交给原顺序下一项");
        assert_eq!(next_focus_after_delete(&scene, Some("b"), &deleted(&["a", "b"])), Some("c".into()), "多选包含焦点时跳过所有已删除项");
        assert_eq!(next_focus_after_delete(&scene, Some("c"), &deleted(&["c"])), Some("a".into()), "末尾项删除后回环到首个存活项");
        assert_eq!(next_focus_after_delete(&scene, Some("a"), &deleted(&["b"])), Some("a".into()), "删除非焦点选项时焦点保持不动");
        assert_eq!(next_focus_after_delete(&scene, Some("a"), &deleted(&["a", "b", "c"])), None, "最后一项删除后清空不能留下幽灵焦点");
        assert_eq!(next_focus_after_delete(&scene, None, &deleted(&["a"])), None, "没有焦点不猜焦点");
        let fence = HitEntry::new("f", TargetKind::Fence, Rect::new(0., 0., 200., 200.), 28., vec![("m".into(), Rect::new(10., 30., 40., 40.))], 50, 1000, None);
        let component = HitEntry::new("plugin", TargetKind::Component, Rect::new(300., 0., 100., 100.), 0., Vec::new(), 60, 1000, None);
        let containers = HitScene::new(vec![fence, component], None);
        assert_eq!(next_focus_after_delete(&containers, Some("f"), &deleted(&["m"])), Some("f".into()), "删围栏成员后围栏焦点本身仍存活");
        assert_eq!(next_focus_after_delete(&containers, Some("plugin"), &deleted(&["plugin"])), Some("f".into()), "组件删除后跳过组件候选，交给下一个存活焦点");
    }

    /// 读屏摘要：数量与前 5 个文件名；空选择报工作区。
    #[test]
    fn accessibility_summary_reports_selection_and_focus_names()
    {
        assert_eq!(selection_summary(&[]), "桌面工作区，未选择");
        let selection: Vec<String> = (0..7).map(|index| format!("C:\\Desktop\\项目{index}.lnk")).collect();
        let summary = selection_summary(&selection);
        assert!(summary.starts_with("已选中 7 项：") && summary.contains("项目0.lnk") && summary.ends_with(" 等 7 项"), "摘要={summary}");
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "unclassifiedItems": [],
            "fences": [{ "id": "f", "title": "资料", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 200, "height": 120 }, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 120, "zIndex": 1 }],
            "folderPortals": [{ "id": "p", "rootPath": "C:\\资料\\文档", "monitorId": "A", "bounds": { "left": 300, "top": 0, "width": 200, "height": 120 }, "zIndex": 1, "appearance": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": false, "autoExpand": true } }]
        }))
        .expect("场景");
        assert_eq!(focus_label(&scene, "f"), "资料", "围栏报标题");
        assert_eq!(focus_label(&scene, "p"), "文档", "门户报根目录名");
        assert_eq!(focus_label(&scene, "C:\\Desktop\\a.png"), "a.png", "桌面项目报文件名");
    }
}

#[cfg(test)]
mod collect_saved_tests
{
    use super::*;

    /// 可控次序：在途旧结果 → 新保存 → 旧结果返回 → 绘制。
    ///
    /// 断言「首次采纳之后每次发布都是新正文」：
    /// - 快保存发生在批次 7 在途时，批次 7 返回必须贴回新正文（那一批读的是旧磁盘）；
    /// - 之后外部又改了文件、批次 8 返回时**不再贴回**，否则外部编辑永远生效不了。
    #[test]
    fn fast_save_survives_only_the_batch_that_was_in_flight()
    {
        let bodies = vec![("笔记.md".to_string(), "新正文".to_string())];
        assert_eq!(replay_after_reload(Some((7, bodies.clone())), Some(7)), Some(bodies.clone()), "在途旧结果返回时必须贴回新正文");
        assert_eq!(replay_after_reload(Some((7, bodies.clone())), Some(8)), None, "更新的批次代表新事实，不能被旧正文盖住");
        assert_eq!(replay_after_reload(Some((7, bodies)), None), None, "结果没对应上在途批次就不贴回");
        assert_eq!(replay_after_reload::<Vec<(String, String)>>(None, Some(8)), None, "没有快保存就没有要贴回的");
    }
}

#[cfg(test)]
mod hit_inputs_tests
{
    use super::*;

    /// 命中图复用只允许在修订、几何、焦点、偏好与插件帧全部相同时；任一项变化都必须重算。
    #[test]
    fn hit_inputs_match_only_when_all_scene_inputs_are_unchanged()
    {
        let geometry = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, 800, 600), DpiScale::new(96));
        let preferences = ApplicationPreferences::default();
        let mut scene = WorkspaceSnapshot::default();
        let generation = crate::native_ui::render::typography::FontGeneration::ZERO;
        let inputs = HitInputs::capture(&scene, geometry, None, &preferences, None, generation);
        assert!(inputs.same_as(&scene, geometry, None, &preferences, None, generation));
        scene.revision = 8;
        assert!(!inputs.same_as(&scene, geometry, None, &preferences, None, generation), "工作区修订变化必须重算");
        let mut transient = inputs.scene.clone();
        transient.tile_appearances.insert("fence:f".into(), crate::contracts::TileAppearance::default());
        assert!(!inputs.same_as(&transient, geometry, None, &preferences, None, generation), "悬停临时展开不递增修订，但命中区仍须重算");
        assert!(!inputs.same_as(&scene, geometry, Some("slot"), &preferences, None, generation), "焦点变化必须重算");
        let mut changed = preferences.clone();
        changed.font_size = changed.font_size.wrapping_add(1);
        assert!(!inputs.same_as(&scene, geometry, None, &changed, None, generation), "偏好变化必须重算");
        let tiles = crate::native_ui::render_tree::PluginTiles::new();
        assert!(!inputs.same_as(&scene, geometry, None, &preferences, Some(&tiles), generation), "插件帧出现必须重算");
        let changed_generation = crate::native_ui::render::typography::FontGeneration::next();
        assert!(!inputs.same_as(&scene, geometry, None, &preferences, None, changed_generation), "实际字体源代次变化必须重算命中");
        let with_tiles = HitInputs::capture(&scene, geometry, None, &preferences, Some(&tiles), generation);
        assert!(with_tiles.same_as(&scene, geometry, None, &preferences, Some(&tiles), generation));
    }
}

#[cfg(test)]
mod rename_entry_tests
{
    use super::super::input::HitEntry;
    use super::*;

    fn rename_test_snapshot() -> WorkspaceSnapshot
    {
        serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "unclassifiedItems": [],
            "fences": [{ "id": "f", "title": "工作", "monitorId": "A", "projectionMonitorId": null,
                "projectionBounds": null, "bounds": { "left": 200, "top": 100, "width": 300, "height": 200 },
                "members": ["fence-member"], "layoutMode": "list", "scrollTop": 0, "collapsed": false,
                "lastExpandedHeight": 200, "zIndex": 1 }]
        }))
        .expect("围栏快照应可反序列化")
    }

    /// 内联编辑窗按实际名称盒定位：未归类项用平铺格，围栏成员用成员格并遵循围栏列表布局。
    #[test]
    fn desktop_item_rename_uses_draw_name_geometry()
    {
        let snapshot = rename_test_snapshot();
        let tile = Rect::new(10., 20., 80., 80.);
        let member = Rect::new(210., 140., 100., 60.);
        let clipped = Rect::new(210., 180., 100., 20.);
        let mut fence_entry = HitEntry::new("f", TargetKind::Fence, Rect::new(200., 100., 300., 200.), 0., vec![("fence-member".to_string(), clipped)], 50, 0, None);
        fence_entry.clipped_member_frames = vec![("fence-member".to_string(), member)];
        let hits = HitScene::new(vec![HitEntry::new("desktop-file", TargetKind::Item, tile, 0., Vec::new(), 70, 0, None), fence_entry], None);
        let p = ApplicationPreferences::default();
        let item_face = super::super::workspace_scene::ItemNameFace::resolve(&p, crate::native_ui::render::typography::Role::DesktopItemName);
        let member_face = super::super::workspace_scene::ItemNameFace::resolve(&p, crate::native_ui::render::typography::Role::FenceMemberName);
        assert_eq!(desktop_item_name_rect(&snapshot, &hits, "desktop-file", &p), Some(item_name_rect(tile, false, &item_face)));
        assert_eq!(desktop_item_name_rect(&snapshot, &hits, "fence-member", &p), Some(item_name_rect(member, true, &member_face)), "部分可见成员取原始绘制框，不用裁剪后的命中框");
        assert_ne!(item_name_rect(member, true, &member_face), item_name_rect(member, false, &member_face), "列表与平铺的名称盒不同");
        assert!(desktop_item_name_rect(&snapshot, &hits, "missing", &p).is_none());
    }

    /// 取消语义在提交前就截住：空名与原值不发 Shell 请求；新名原样交给既有 Shell 重命名。
    #[test]
    fn desktop_rename_commit_filters_empty_and_unchanged_names()
    {
        assert_eq!(desktop_rename_name("旧名.txt", "   "), None);
        assert_eq!(desktop_rename_name("旧名.txt", "旧名.txt"), None);
        assert_eq!(desktop_rename_name("旧名.txt", "新名.txt"), Some("新名.txt"));
    }

    /// F2 只保留围栏标题入口：焦点在围栏上打开标题编辑窗；桌面项目与围栏成员不再由 F2 触发。
    #[test]
    fn f2_only_renames_focused_fence_title()
    {
        let snapshot = rename_test_snapshot();
        assert_eq!(f2_fence_rename_target(&snapshot, Some("f")), Some("f".to_string()), "围栏焦点沿用原有 F2 入口");
        assert_eq!(f2_fence_rename_target(&snapshot, Some("fence-member")), None, "围栏成员不再走桌面项 F2");
        assert_eq!(f2_fence_rename_target(&snapshot, Some("desktop-file")), None, "桌面项目不再响应 F2");
        assert_eq!(f2_fence_rename_target(&snapshot, None), None, "背景焦点不触发 F2");
    }

    /// 系统菜单 rename 动词选中的项目进入常驻编辑队列，由同一常驻循环按名称盒打开编辑窗；不经过 Tauri 事件。
    #[test]
    fn shell_rename_request_queues_single_desktop_item()
    {
        let _ = PENDING_RENAME_ITEM.lock().unwrap_or_else(|error| error.into_inner()).take(); // 清掉可能残留的请求。
        request_desktop_item_rename("desktop-file".to_string());
        assert_eq!(PENDING_RENAME_ITEM.lock().unwrap_or_else(|error| error.into_inner()).take().as_deref(), Some("desktop-file"));
    }
}

#[cfg(test)]
mod wallpaper_topology_tests
{
    use super::*;

    /// 构造只含句柄身份的 Explorer 桌面层快照，用于纯分派单测。
    fn shell(explorer_host: isize, def_view: isize, list_view: isize) -> ShellDesktopState { ShellDesktopState { explorer_host, def_view, list_view, original_items_visible: true } }

    /// 拓扑事件按“宿主已失效立即重建、发现失败等下一代事件、同层确认、换层重附着”分派。
    #[test]
    fn topology_event_confirms_reattaches_retries_or_rebuilds_without_recompose()
    {
        let current = shell(20, 10, 30);
        let same = shell(20, 10, 30);
        assert_eq!(decide_topology(current, true, || Ok(same)), TopologyDecision::Confirm(same), "同一 Explorer 层只确认");
        let new_host = shell(21, 10, 30);
        assert_eq!(decide_topology(current, true, || Ok(new_host)), TopologyDecision::Reattach(new_host), "Explorer 宿主变化必须重新附着");
        let new_view = shell(20, 11, 30);
        assert_eq!(decide_topology(current, true, || Ok(new_view)), TopologyDecision::Reattach(new_view), "DefView 重建必须重新附着");
        let new_list = shell(20, 10, 31);
        assert_eq!(decide_topology(current, true, || Ok(new_list)), TopologyDecision::Reattach(new_list), "桌面项目列表重建必须重新附着");
        assert_eq!(decide_topology(current, true, || Err("Explorer 正在重建".into())), TopologyDecision::Retry, "发现瞬间不完整时等下一次窗口事件，不无限重试");
        assert_eq!(decide_topology(current, false, || panic!("原宿主失效时不应再重新发现或尝试重新附着")), TopologyDecision::Rebuild, "原 HWND 随父级销毁时直接整组重建");
    }
}

#[cfg(test)]
mod portal_rename_tests
{
    use super::*;
    use crate::backend::commands::folder_portal::PortalRenameTicket;
    use crate::native_ui::render::portal_tile::{PortalState, PortalView};

    fn temp_portal(tag: &str) -> (std::path::PathBuf, std::path::PathBuf, std::path::PathBuf)
    {
        let base = std::env::temp_dir().join(format!("desktop-tools-portal-resident-{tag}-{}-{}", std::process::id(), crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        let root = base.join("root");
        let config = base.join("config");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&config).unwrap();
        (base, root, config)
    }

    fn portal_scene(root: &str, collapsed: bool) -> WorkspaceSnapshot
    {
        serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [], "components": [],
            "folderPortals": [{ "id": "p1", "rootPath": root, "monitorId": "A",
                "bounds": { "left": 0, "top": 0, "width": 480, "height": 360 }, "zIndex": 0,
                "appearance": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": collapsed, "autoExpand": false } }]
        }))
        .expect("门户场景应可反序列化")
    }

    fn portal_prefs() -> ApplicationPreferences { ApplicationPreferences { folder_portal_enabled: true, font_size: 13, ..Default::default() } }

    /// 真实目录 junction 夹具（cmd 的 /J 只创建重解析点目录项）。
    fn make_junction(link: &std::path::Path, target: &std::path::Path)
    {
        use std::os::windows::process::CommandExt;
        let output = std::process::Command::new("cmd").arg("/C").raw_arg(format!("mklink /J \"{}\" \"{}\"", link.display(), target.display())).output().expect("应能启动 cmd mklink /J");
        assert!(output.status.success(), "环境应允许创建临时目录 junction：stdout={}，stderr={}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    }

    /// 只删 junction 目录项自身，不递归进入目标目录。
    fn remove_junction(link: &std::path::Path) { std::fs::remove_dir(link).expect("remove_dir 只删除 junction 自身，不进入目标"); }

    fn portal_ticket(view: &PortalView, name: &str) -> PortalRenameTicket
    {
        let identity = crate::backend::platform::shell::PortalItemIdentity::capture(&std::path::Path::new(&view.current).join(name)).expect("测试条目应可采集身份");
        PortalRenameTicket { portal_id: "p1".into(), root_path: view.root.clone(), current_path: view.current.clone(), name: name.into(), identity }
    }

    /// 测试辅助：复现常驻泵线程的纯内存 guard 后，再由提交/后台线程调用查盘的 precheck。
    fn portal_rename_precheck(s: &WorkspaceSnapshot, content: Option<&Content>, target: &PortalItemTarget) -> std::result::Result<(), String>
    {
        let guard = portal_rename_guard(s, content, target)?;
        portal_rename_guard_precheck(&guard, target)
    }

    /// 门户提交前过滤空名/空白/原值（含首尾空白后仍为原名），仅大小写变化允许；编辑窗字号优先跟门户布局字号。
    #[test]
    fn portal_rename_name_and_editor_font_size()
    {
        assert_eq!(portal_rename_name("旧名.txt", ""), None);
        assert_eq!(portal_rename_name("旧名.txt", "   "), None);
        assert_eq!(portal_rename_name("旧名.txt", "旧名.txt"), None);
        assert_eq!(portal_rename_name("旧名.txt", "  旧名.txt  "), None);
        assert_eq!(portal_rename_name("旧名.txt", "  新名.txt  "), Some("新名.txt"), "提交 trimmed 后的新名称");
        assert_eq!(portal_rename_name("case.txt", "CASE.txt"), Some("CASE.txt"), "仅大小写变化合法");
        let checked = crate::backend::commands::folder_portal::checked_portal_new_name;
        assert_eq!(checked("  新名.txt  "), Ok("新名.txt"));
        for invalid in ["", "   ", ".", "..", "坏/名", "坏\\名", "坏:名", "坏*名", "结尾."]
        {
            assert_eq!(checked(invalid), Err("新名称无效"), "非法新名称在常驻层本地拦下，不进 Shell：{invalid:?}");
        }
        let p = portal_prefs();
        assert_eq!(rename_editor_font_size(&p, Some(17.4)), 17.4, "门户行按当前布局字号，保留 DIP 小数不提前圆整");
        assert_eq!(rename_editor_font_size(&p, Some(2.0)), 8.0);
        assert_eq!(rename_editor_font_size(&p, Some(99.0)), 32.0);
        assert_eq!(rename_editor_font_size(&p, None), 13.0, "未覆盖时复用 FenceTitle 角色最终字号（13 基线）");
        // 旧独立 edit 键不再读取；标准字号+显式差值走同一加性模型，结果保留 f32。
        let mut old = p.clone();
        old.ui_params.insert("edit.fence-title.fontSize".into(), 17.0);
        assert_eq!(rename_editor_font_size(&old, None), 13.0, "旧 edit.fence-title.fontSize 不生效");
        let mut styled = p.clone();
        styled.font_size = 14;
        styled.ui_params.insert("fence.title.fontOffset".into(), 4.0);
        assert_eq!(rename_editor_font_size(&styled, None), 18.0, "标准 14 + 固定差值 4 → 18");
        let mut half = p.clone();
        half.ui_params.insert("fence.title.fontOffset".into(), 0.5);
        let size = rename_editor_font_size(&half, None);
        assert_eq!(size, 13.5, "半 DIP 字号保留为 f32");
        assert_eq!(super::super::rename_edit::rename_font_pixel_height(size, 1.5), -20, "物理像素按 13.5×1.5 取整，不先圆成 14 再放大");
        assert_eq!(super::super::rename_edit::rename_font_pixel_height(size, 2.0), -27);
    }

    /// 名称盒只在当前可见门户、正确显示器、同一根/目录/条目且行完整露出时返回；滚动裁切、导航离开、折叠与陈旧请求均放弃。
    #[test]
    fn portal_item_name_box_tracks_visibility_and_current_view()
    {
        let (base, root, config) = temp_portal("namebox");
        std::fs::create_dir(root.join("子目录")).unwrap();
        for index in 0..20
        {
            std::fs::write(root.join(format!("file{index:02}.txt")), b"x").unwrap();
        }
        let s = portal_scene(&root.to_string_lossy(), false);
        let p = portal_prefs();
        let mut content = Content::read(&config, &s, &p);
        let view = content.portal_view("p1").expect("门户会话");
        assert_eq!(view.state, PortalState::Ready);
        assert_eq!(view.items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>()[..3], ["子目录", "file00.txt", "file01.txt"]);
        let g = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, 480, 360), DpiScale::new(96));
        let ticket = portal_ticket(&view, "file00.txt");
        let (rect, font_size) = portal_item_name_box(&s, &p, &content, "A", g, &ticket).expect("当前可见行应有名称盒");
        assert_eq!(font_size, 13.0, "编辑窗字号取门户布局字号");
        let area = crate::native_ui::render::workspace_scene::portal_content_box(&s, &p, "A", g, "p1").expect("门户内容盒");
        let layout = crate::native_ui::render::portal_tile::layout(&view, area, content.portal_scroll("p1"), p.font_size as f32);
        let row = layout.rows.iter().find(|row| row.index == 1).expect("第二行与滚动区相交");
        assert_eq!(rect, row.name, "编辑窗定位到当前布局的名称盒");
        // 144 DPI 与屏幕工作区偏移下的物理像素换算：与 RenameEdit::open 同一 rename_pixels 路径。
        let pixels = rename_pixels(rect, DpiScale::new(144).scale(), (1920, 40));
        let left = 1920 + (rect.x * 1.5).round() as i32;
        let top = 40 + (rect.y * 1.5).round() as i32;
        let width = ((rect.width * 1.5).round() as i32).max(1);
        let height = ((rect.height * 1.5).round() as i32).max(1);
        assert_eq!((pixels.left, pixels.top, pixels.right, pixels.bottom), (left, top, left + width, top + height), "DIP 名称盒按 144 DPI + 屏幕偏移映射为物理像素");

        content.portals_mut().set_scroll("p1", 15.0);
        let clipped = portal_ticket(&view, "子目录");
        assert!(portal_item_name_box(&s, &p, &content, "A", g, &clipped).is_none(), "首行名称被滚动裁切后不打开编辑窗");
        assert!(portal_item_name_box(&s, &p, &content, "A", g, &ticket).is_some(), "仍完整露出的第二行可编辑");
        content.portals_mut().set_scroll("p1", 0.0);

        let sub = std::path::Path::new(&view.root).join("子目录");
        content.portals_mut().to_path("p1", sub.to_str().unwrap());
        assert_ne!(content.portal_view("p1").unwrap().current, view.current);
        assert!(portal_item_name_box(&s, &p, &content, "A", g, &ticket).is_none(), "导航到子目录后原根目录的编辑请求失效");
        content.portals_mut().to_root("p1");
        assert_eq!(content.portal_view("p1").unwrap().current, view.current);
        assert!(portal_item_name_box(&s, &p, &content, "A", g, &ticket).is_some(), "回到原目录后同一可见行恢复定位");

        let mut wrong = ticket.clone();
        wrong.name = "不存在.txt".into();
        assert!(portal_item_name_box(&s, &p, &content, "A", g, &wrong).is_none());
        wrong = ticket.clone();
        wrong.portal_id = "other".into();
        assert!(portal_item_name_box(&s, &p, &content, "A", g, &wrong).is_none());
        wrong = ticket.clone();
        wrong.root_path = r"C:\不存在的根".into();
        assert!(portal_item_name_box(&s, &p, &content, "A", g, &wrong).is_none());
        wrong = ticket.clone();
        wrong.current_path = sub.to_string_lossy().into_owned();
        assert!(portal_item_name_box(&s, &p, &content, "A", g, &wrong).is_none());
        assert!(portal_item_name_box(&s, &p, &content, "B", g, &ticket).is_none(), "别的显示器不定位该门户");
        let mut removed = s.clone();
        removed.folder_portals.clear();
        assert!(portal_item_name_box(&removed, &p, &content, "A", g, &ticket).is_none(), "门户已从工作区移除");
        let collapsed = portal_scene(&root.to_string_lossy(), true);
        assert!(portal_item_name_box(&collapsed, &p, &content, "A", g, &ticket).is_none(), "折叠门户没有内容盒");
        let mut disabled = p.clone();
        disabled.folder_portal_enabled = false;
        assert!(portal_item_name_box(&s, &disabled, &content, "A", g, &ticket).is_none(), "门户功能关闭后不打开编辑窗");
        drop(content);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// 提交前复核覆盖门户移除/换绑根、离开目录、条目离开会话与文件内容变化/删除；只有全部仍匹配才允许调用 Shell。
    #[test]
    fn portal_rename_precheck_rejects_stale_portal_directory_item_or_file()
    {
        let (base, root, config) = temp_portal("precheck");
        std::fs::create_dir(root.join("子目录")).unwrap();
        std::fs::write(root.join("file01.txt"), b"one").unwrap();
        std::fs::write(root.join("file02.txt"), b"two").unwrap();
        let s = portal_scene(&root.to_string_lossy(), false);
        let p = portal_prefs();
        let mut content = Content::read(&config, &s, &p);
        let view = content.portal_view("p1").expect("门户会话");
        let target = |name: &str| PortalItemTarget { portal_id: "p1".into(), root_path: view.root.clone(), current_path: view.current.clone(), original_name: name.into(), identity: crate::backend::platform::shell::PortalItemIdentity::capture(&std::path::Path::new(&view.current).join(name)).unwrap() };
        let good = target("file01.txt");
        assert!(portal_rename_precheck(&s, Some(&content), &good).is_ok(), "同一门户、目录、条目且文件未变可提交");
        let good_guard = portal_rename_guard(&s, Some(&content), &good).expect("泵线程纯内存过滤通过");
        assert!(portal_rename_guard_precheck(&good_guard, &good).is_ok(), "后台提交线程的规范化根与身份复核通过");
        assert!(portal_rename_precheck(&s, None, &good).is_err(), "没有门户会话不能提交");
        let mut other_portal = good.clone();
        other_portal.portal_id = "missing".into();
        assert_eq!(portal_rename_precheck(&s, Some(&content), &other_portal).unwrap_err(), "门户已不存在");
        let mut removed = s.clone();
        removed.folder_portals.clear();
        assert_eq!(portal_rename_precheck(&removed, Some(&content), &good).unwrap_err(), "门户已不存在");
        let mut rebound = s.clone();
        let sub = std::path::Path::new(&view.root).join("子目录");
        rebound.folder_portals[0].root_path = sub.to_string_lossy().into_owned();
        assert_eq!(portal_rename_precheck(&rebound, Some(&content), &good).unwrap_err(), "门户绑定目录已变化");
        let rebound_guard = portal_rename_guard(&rebound, Some(&content), &good).expect("泵线程 guard 只做内存会话检查，不查盘也不 canonicalize 场景根");
        assert_eq!(portal_rename_guard_precheck(&rebound_guard, &good).unwrap_err(), "门户绑定目录已变化", "换绑根的规范化核对在后台线程 precheck 拒绝");
        let mut unreachable = s.clone();
        unreachable.folder_portals[0].root_path = base.join("不可达根").to_string_lossy().into_owned();
        let unreachable_guard = portal_rename_guard(&unreachable, Some(&content), &good).expect("泵线程 guard 纯内存检查不访问不存在的绑定目录，慢盘不会冻消息泵");
        assert_eq!(portal_rename_guard_precheck(&unreachable_guard, &good).unwrap_err(), "绑定目录已不可访问", "绑定目录的查盘 canonicalize 只在提交后台线程执行并可拒绝");
        let mut missing_item = good.clone();
        missing_item.original_name = "不存在.txt".into();
        assert_eq!(portal_rename_precheck(&s, Some(&content), &missing_item).unwrap_err(), "条目已不在当前目录");

        content.portals_mut().to_path("p1", sub.to_str().unwrap());
        assert_eq!(portal_rename_precheck(&s, Some(&content), &good).unwrap_err(), "门户已离开原目录");
        content.portals_mut().to_root("p1");
        assert!(portal_rename_precheck(&s, Some(&content), &good).is_ok(), "回到原目录仍匹配文件身份可提交");
        assert!(content.portals_mut().rename_item("p1", "file01.txt", "别的.txt"));
        assert_eq!(portal_rename_precheck(&s, Some(&content), &good).unwrap_err(), "条目已不在当前目录", "本地会话改名后旧目标失效");
        content.portals_mut().to_root("p1");
        assert!(portal_rename_precheck(&s, Some(&content), &good).is_ok(), "目录重读恢复条目后可提交");

        let second = target("file02.txt");
        std::fs::write(std::path::Path::new(&good.current_path).join("file01.txt"), b"one changed longer").unwrap();
        assert_eq!(portal_rename_precheck(&s, Some(&content), &good).unwrap_err(), "文件已变化或不存在", "编辑期间文件被改写必须保持原名");
        std::fs::remove_file(std::path::Path::new(&second.current_path).join("file02.txt")).unwrap();
        assert_eq!(portal_rename_precheck(&s, Some(&content), &second).unwrap_err(), "文件已变化或不存在", "编辑期间文件被删除必须保持原名");
        drop(content);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Shell 确认回执只更新仍停留在原目录的同一门户行并请求命中重建；未确认、重复回执或已离开目录的同名条目都不受影响。
    #[test]
    fn confirmed_portal_rename_notice_updates_only_matching_current_session()
    {
        let (base, root, config) = temp_portal("apply");
        std::fs::create_dir(root.join("子目录")).unwrap();
        std::fs::write(root.join("子目录").join("a.txt"), b"sub").unwrap();
        for name in ["a.txt", "b.txt", "z.txt"]
        {
            std::fs::write(root.join(name), b"root").unwrap();
        }
        let s = portal_scene(&root.to_string_lossy(), false);
        let p = portal_prefs();
        let content = Content::read(&config, &s, &p);
        let plugins = std::cell::RefCell::new(crate::native_ui::render::workspace_scene::PluginStage::load(&s, &p, None));
        let mut shared = shared_state(s.clone(), p.clone(), Some(content), plugins, None);
        let view = shared.session.content.as_ref().unwrap().portal_view("p1").unwrap();
        assert_eq!(view.items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["子目录", "a.txt", "b.txt", "z.txt"]);
        shared.session.content.as_mut().unwrap().portals_mut().select("p1", Some(3));
        assert!(shared.session.content.as_mut().unwrap().portals_mut().hover("p1", Some(3)));
        let done = PortalRenameDone { portal_id: "p1".into(), root_path: view.root.clone(), current_path: view.current.clone(), old_name: "z.txt".into(), new_name: "0.txt".into(), confirmed: true };
        assert!(!shared.hits_request);
        assert!(apply_portal_rename_confirmed(&mut shared, &done), "确认回执应用本地投影");
        assert!(shared.hits_request, "行顺序变化必须请求重建命中");
        let updated = shared.session.content.as_ref().unwrap().portal_view("p1").unwrap();
        assert_eq!(updated.items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["子目录", "0.txt", "a.txt", "b.txt"]);
        assert_eq!((updated.selected, updated.hover), (Some(1), Some(1)), "选中与悬停跟随被改名行");
        shared.hits_request = false;
        assert!(!apply_portal_rename_confirmed(&mut shared, &done), "旧名已换掉，重复回执不重复应用");
        assert!(!shared.hits_request);
        let unconfirmed = PortalRenameDone { portal_id: "p1".into(), root_path: view.root.clone(), current_path: view.current.clone(), old_name: "a.txt".into(), new_name: "aa.txt".into(), confirmed: false };
        assert!(!apply_portal_rename_confirmed(&mut shared, &unconfirmed), "Shell 未确认时不乐观改名");
        assert!(!shared.hits_request);
        let still = shared.session.content.as_ref().unwrap().portal_view("p1").unwrap();
        assert!(still.items.iter().any(|item| item.name == "a.txt") && !still.items.iter().any(|item| item.name == "aa.txt"));

        let sub = std::path::Path::new(&done.root_path).join("子目录");
        shared.session.content.as_mut().unwrap().portals_mut().to_path("p1", sub.to_str().unwrap());
        let stale = PortalRenameDone { portal_id: "p1".into(), root_path: done.root_path.clone(), current_path: done.current_path.clone(), old_name: "a.txt".into(), new_name: "aa.txt".into(), confirmed: true };
        assert!(!apply_portal_rename_confirmed(&mut shared, &stale), "离开原目录后同名的 a.txt 不能被旧回执误改");
        let sub_view = shared.session.content.as_ref().unwrap().portal_view("p1").unwrap();
        assert_eq!(sub_view.items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["a.txt"]);
        assert!(!shared.hits_request);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// 菜单前基线身份用于常驻校验：同名文件被替换/改写/删除后不能继续打开旧票据的编辑窗；新采集的替代对象身份不能当基线。
    #[test]
    fn portal_ticket_identity_is_menu_baseline_and_rejects_same_name_replacement()
    {
        let (base, root, _config) = temp_portal("baseline");
        let path = root.join("a.txt");
        std::fs::write(&path, b"same content").unwrap();
        let identity = crate::backend::platform::shell::PortalItemIdentity::capture(&path).unwrap();
        let ticket = PortalRenameTicket { portal_id: "p1".into(), root_path: root.to_string_lossy().into_owned(), current_path: root.to_string_lossy().into_owned(), name: "a.txt".into(), identity: identity.clone() };
        assert!(portal_ticket_still_current(&ticket), "同一对象基线仍匹配时可打开编辑窗");
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, b"same content").unwrap();
        let replacement = crate::backend::platform::shell::PortalItemIdentity::capture(&path).unwrap();
        assert_ne!(replacement, identity);
        assert!(replacement.matches(&path), "磁盘当前对象确实存在且可匹配新采集身份");
        assert!(!portal_ticket_still_current(&ticket), "同名同内容替换也必须是新文件身份，旧票据拒绝打开（不能重新采集新对象当基线）");
        std::fs::remove_file(&path).unwrap();
        assert!(!portal_ticket_still_current(&ticket), "基线路径已删除时拒绝打开");
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// 后台目录刷新裁决：在途旧快照不能清待核对链；看到最终名或磁盘真实缺失/回退时泵线程才消费结果并采纳目录事实。
    #[test]
    fn portal_refresh_resolver_accepts_only_authoritative_directory_truth_for_chains()
    {
        use crate::native_ui::render::content::RELOAD_PORTAL;
        let (base, root, config) = temp_portal("refresh");
        std::fs::write(root.join("a.txt"), b"a").unwrap();
        let s = portal_scene(&root.to_string_lossy(), false);
        let p = portal_prefs();
        let mut local = Content::read(&config, &s, &p);
        assert!(local.portals_mut().rename_item("p1", "a.txt", "b.txt"));
        let watches = local.portals_mut().pending_rename_watches();
        assert_eq!(watches.len(), 1);
        // 目录当时为空的一份旧快照（fresh Empty）同样看不到尚未出现的最终名 b；普通文件 b 仍可呈现时不得清保护。
        let parked = base.join("parked-during-empty.txt");
        std::fs::rename(root.join("a.txt"), &parked).unwrap();
        let empty_before = Content::read(&config, &s, &p);
        assert_eq!(empty_before.portal_view("p1").unwrap().state, crate::native_ui::render::portal_tile::PortalState::Empty);
        std::fs::rename(&parked, root.join("a.txt")).unwrap();
        let stale_before = Content::read(&config, &s, &p); // 读于磁盘改名之前，仍是 a。
        std::fs::rename(root.join("a.txt"), root.join("b.txt")).unwrap();
        assert!(resolve_portal_rename_watches(&stale_before, &watches).is_empty(), "磁盘已有最终名 b：旧的 a 快照只是读于确认前的在途结果，不清理保护");
        assert!(resolve_portal_rename_watches(&empty_before, &watches).is_empty(), "旧 Empty 快照缺少仍可正常呈现的普通文件 b：按确认前在途旧快照保留保护");

        let mut stale_before = stale_before;
        local.merge_kinds(&mut stale_before, RELOAD_PORTAL);
        assert_eq!(local.portal_view("p1").unwrap().items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["b.txt"], "旧 a 快照不覆盖已确认 b");
        assert!(!local.portals_mut().pending_rename_watches().is_empty(), "在途旧快照不清 pending 历史");

        let fresh_b = Content::read(&config, &s, &p);
        let resolved = resolve_portal_rename_watches(&fresh_b, &watches);
        assert_eq!(resolved.len(), 1, "新快照看到最终名 b，后台裁决可清理对应历史");
        local.portals_mut().resolve_authoritative_renames(&resolved);
        let mut fresh_b = fresh_b;
        local.merge_kinds(&mut fresh_b, RELOAD_PORTAL);
        assert_eq!(local.portal_view("p1").unwrap().items[0].name, "b.txt");
        assert!(local.portals_mut().pending_rename_watches().is_empty());

        // 连续第二次确认 b→c：延迟的中间 b 快照在磁盘已有 c 后仍不得贴回或清掉 c 的保护。
        assert!(local.portals_mut().rename_item("p1", "b.txt", "c.txt"));
        let watches_c = local.portals_mut().pending_rename_watches();
        assert_eq!(watches_c[0].2, "c.txt");
        let stale_b = Content::read(&config, &s, &p); // 磁盘仍为 b 时读到。
        std::fs::rename(root.join("b.txt"), root.join("c.txt")).unwrap();
        assert!(resolve_portal_rename_watches(&stale_b, &watches_c).is_empty(), "延迟的 b 快照不能清掉 b→c 的更新保护");
        let mut stale_b = stale_b;
        local.merge_kinds(&mut stale_b, RELOAD_PORTAL);
        assert_eq!(local.portal_view("p1").unwrap().items[0].name, "c.txt", "中间旧快照不覆盖更新的 c");
        assert!(!local.portals_mut().pending_rename_watches().is_empty());
        let fresh_c = Content::read(&config, &s, &p);
        let resolved = resolve_portal_rename_watches(&fresh_c, &watches_c);
        assert_eq!(resolved.len(), 1);
        local.portals_mut().resolve_authoritative_renames(&resolved);
        let mut fresh_c = fresh_c;
        local.merge_kinds(&mut fresh_c, RELOAD_PORTAL);
        assert_eq!(local.portal_view("p1").unwrap().items[0].name, "c.txt");
        assert!(local.portals_mut().pending_rename_watches().is_empty());

        // Shell 未实际改名或外部回退：本地确认 c→d、磁盘最终名 d 真实不存在，后台裁决后才能清保护并采纳磁盘上的 c。
        assert!(local.portals_mut().rename_item("p1", "c.txt", "d.txt"));
        let watches_d = local.portals_mut().pending_rename_watches();
        assert_eq!(watches_d[0].2, "d.txt");
        let truth_c = Content::read(&config, &s, &p);
        let resolved = resolve_portal_rename_watches(&truth_c, &watches_d);
        assert_eq!(resolved.len(), 1, "最终名 d 在磁盘缺失：目录事实权威，可清理对应 pending");
        local.portals_mut().resolve_authoritative_renames(&resolved);
        let mut truth_c = truth_c;
        local.merge_kinds(&mut truth_c, RELOAD_PORTAL);
        assert_eq!(local.portal_view("p1").unwrap().items[0].name, "c.txt", "磁盘没有 d 时最终以目录事实为准");
        assert!(local.portals_mut().pending_rename_watches().is_empty());

        // 外部回退到最早名称：新确认 c→e 后磁盘被改回 a，权威重读最终显示 a 并清理 pending。
        assert!(local.portals_mut().rename_item("p1", "c.txt", "e.txt"));
        let watches_e = local.portals_mut().pending_rename_watches();
        std::fs::rename(root.join("c.txt"), root.join("a.txt")).unwrap();
        let fresh_reverted = Content::read(&config, &s, &p);
        let resolved = resolve_portal_rename_watches(&fresh_reverted, &watches_e);
        assert_eq!(resolved.len(), 1);
        local.portals_mut().resolve_authoritative_renames(&resolved);
        let mut fresh_reverted = fresh_reverted;
        local.merge_kinds(&mut fresh_reverted, RELOAD_PORTAL);
        assert_eq!(local.portal_view("p1").unwrap().items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["a.txt"], "外部回退后最终采纳目录事实");
        assert!(local.portals_mut().pending_rename_watches().is_empty());

        // 空目录权威事实：本地确认 a→empty-final.txt，但磁盘上 a 被删除且最终名不存在，fresh Empty 缺最终名时后台裁决清链并采纳 Empty。
        assert!(local.portals_mut().rename_item("p1", "a.txt", "empty-final.txt"));
        let watches_empty = local.portals_mut().pending_rename_watches();
        assert_eq!(watches_empty[0].2, "empty-final.txt");
        std::fs::remove_file(root.join("a.txt")).unwrap();
        let fresh_empty = Content::read(&config, &s, &p);
        let empty_view = fresh_empty.portal_view("p1").unwrap();
        assert_eq!(empty_view.state, crate::native_ui::render::portal_tile::PortalState::Empty);
        assert!(empty_view.items.is_empty());
        let resolved = resolve_portal_rename_watches(&fresh_empty, &watches_empty);
        assert_eq!(resolved.len(), 1, "fresh Empty 且普通最终名在磁盘 NotFound：目录事实权威，清理对应 pending");
        local.portals_mut().resolve_authoritative_renames(&resolved);
        let mut fresh_empty = fresh_empty;
        local.merge_kinds(&mut fresh_empty, RELOAD_PORTAL);
        let view = local.portal_view("p1").unwrap();
        assert_eq!(view.state, crate::native_ui::render::portal_tile::PortalState::Empty, "采纳真实空目录，不保留旧 Ready 行");
        assert!(view.items.is_empty());
        assert_eq!(view.error, None);
        assert!(local.portals_mut().pending_rename_watches().is_empty());
        drop(local);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// 真实 Shell 给 .lnk/.url 补回后缀：成功后以实际名和实际对象身份确认投影、图标事实与旧的 a/b 保护，最后权威重读一致。
    #[test]
    fn confirmed_shortcut_rename_uses_shell_actual_names_and_projects_them()
    {
        use crate::native_ui::render::content::RELOAD_PORTAL;
        let (base, root, config) = temp_portal("shortcuts");
        std::fs::write(root.join("shortcut.lnk"), b"shortcut fixture").unwrap();
        std::fs::write(root.join("site.url"), b"[InternetShortcut]\r\nURL=https://example.invalid/\r\n").unwrap();
        let s = portal_scene(&root.to_string_lossy(), false);
        let p = portal_prefs();
        let mut content = Content::read(&config, &s, &p);
        let view = content.portal_view("p1").unwrap();
        let stale_before = Content::read(&config, &s, &p);
        let _serial = crate::backend::platform::windows::drag_test_lock();
        crate::backend::platform::windows::initialize_shell_apartment().unwrap();
        let owner = crate::backend::platform::windows::ShellMenuOwner::create().unwrap();
        for (old, input, actual) in [("shortcut.lnk", "新快捷", "新快捷.lnk"), ("site.url", "新网址", "新网址.url")]
        {
            let source_path = root.join(old);
            let identity = crate::backend::platform::shell::PortalItemIdentity::capture(&source_path).unwrap();
            let request = crate::backend::commands::folder_portal::PortalRenameRequest { root_path: view.root.clone(), current_path: view.current.clone(), name: old.into(), new_name: input.into(), expected: Some(identity.clone()) };
            let result = crate::backend::platform::windows::rename_desktop_item(&owner, &source_path.to_string_lossy(), input).unwrap();
            assert!(result.items.iter().any(|item| item.succeeded), "真实 Shell 返回成功：{result:?}");
            let confirmed = crate::backend::commands::folder_portal::confirmed_portal_rename_name(&request, &result).expect("实际名与对象身份都应可确认");
            assert_eq!(confirmed, actual, "不得把用户输入（{input}）当成实际新名称；.lnk/.url 由 Shell 补后缀");
            assert!(root.join(actual).is_file(), "实际路径存在：{actual}");
            assert!(!root.join(old).exists(), "旧路径已消失：{old}");
            assert!(identity.matches(&root.join(actual)), "成功结果实际对象仍等于提交前身份");
            assert!(content.portals_mut().rename_item("p1", old, &confirmed), "确认回执按 Shell 实际名称投影本地门户行");
        }
        drop(owner);
        crate::backend::platform::windows::uninitialize_shell_apartment();
        drop(_serial);
        let view = content.portal_view("p1").unwrap();
        let names = view.items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>();
        assert!(names.contains(&"新快捷.lnk") && names.contains(&"新网址.url"), "投影包含带实际后缀的新名：{names:?}");
        assert!(!names.iter().any(|name| *name == "shortcut.lnk" || *name == "site.url"), "旧名不残留：{names:?}");
        assert!(view.icon_facts.iter().any(|fact| fact.path.ends_with("新快捷.lnk")), "快捷方式图标事实路径使用实际名");
        assert!(view.icon_facts.iter().any(|fact| fact.path.ends_with("新网址.url")), "URL 图标事实路径使用实际名");
        let watches = content.portals_mut().pending_rename_watches();
        assert_eq!(watches.len(), 1);
        assert_eq!(watches[0].2, "新网址.url");
        let mut stale_before = stale_before;
        content.merge_kinds(&mut stale_before, RELOAD_PORTAL);
        assert!(content.portal_view("p1").unwrap().items.iter().any(|item| item.name == "新快捷.lnk") && content.portal_view("p1").unwrap().items.iter().any(|item| item.name == "新网址.url"), "改名前的旧快照不得回贴 shortcut.lnk/site.url");
        assert!(!content.portals_mut().pending_rename_watches().is_empty(), "旧快照不清链式保护");
        let fresh = Content::read(&config, &s, &p);
        let resolved = resolve_portal_rename_watches(&fresh, &watches);
        assert_eq!(resolved.len(), 1, "权威快照读到两个最终实际名后允许清理链");
        content.portals_mut().resolve_authoritative_renames(&resolved);
        let mut fresh = fresh;
        content.merge_kinds(&mut fresh, RELOAD_PORTAL);
        let final_view = content.portal_view("p1").unwrap();
        assert!(final_view.items.iter().any(|item| item.name == "新快捷.lnk") && final_view.items.iter().any(|item| item.name == "新网址.url"));
        assert!(content.portals_mut().pending_rename_watches().is_empty());
        drop(content);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// 确认改名后目录读取 Error：后台裁决清 pending，泵采纳 Error（保留重试入口、不保留旧 Ready 行），恢复/回退后的成功快照正常更新。
    #[test]
    fn error_refresh_clears_pending_and_is_adopted_until_directory_recovers()
    {
        use crate::native_ui::render::content::RELOAD_PORTAL;
        let (base, root, config) = temp_portal("error-refresh");
        std::fs::write(root.join("a.txt"), b"a").unwrap();
        let s = portal_scene(&root.to_string_lossy(), false);
        let p = portal_prefs();
        let mut local = Content::read(&config, &s, &p);
        let first = local.portal_view("p1").unwrap();
        assert_eq!(first.state, PortalState::Ready);
        assert_eq!(first.items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["a.txt"]);
        assert!(local.portals_mut().rename_item("p1", "a.txt", "b.txt"));
        let watches = local.portals_mut().pending_rename_watches();
        assert_eq!(watches[0].2, "b.txt");
        std::fs::rename(root.join("a.txt"), root.join("b.txt")).unwrap();

        // 目录整体不可访问（改名后的真实目录临时移走）：按生产导航目标读取，fresh 得到 Error。
        let targets = local.portals_mut().navigation_targets();
        let hidden = base.join("root-hidden");
        std::fs::rename(&root, &hidden).unwrap();
        let fresh_error = Content::read_kinds_with_portals(&config, &s, &p, RELOAD_PORTAL, &targets);
        let error_view = fresh_error.portal_view("p1").unwrap();
        assert_eq!(error_view.state, PortalState::Error);
        assert!(error_view.error.is_some() && error_view.items.is_empty());
        let resolved = resolve_portal_rename_watches(&fresh_error, &watches);
        assert_eq!(resolved.len(), 1, "Error 必须产生可清理该门户/目录 pending 链的裁决");
        local.portals_mut().resolve_authoritative_renames(&resolved);
        let mut fresh_error = fresh_error;
        local.merge_kinds(&mut fresh_error, RELOAD_PORTAL);
        let view = local.portal_view("p1").unwrap();
        assert_eq!(view.state, PortalState::Error, "fresh Error 不得被 pending 保护吞掉");
        assert!(view.items.is_empty(), "采纳 Error 后不保留旧 Ready 行，也不乐观保留已确认的新名 b");
        assert!(view.error.is_some(), "保留错误正文与重试入口");
        assert!(local.portals_mut().pending_rename_watches().is_empty(), "Error 裁决清除对应的 pending 链");

        // 目录恢复可访问：下一次成功快照恢复真实行 b，错误态清除。
        std::fs::rename(&hidden, &root).unwrap();
        let targets = local.portals_mut().navigation_targets();
        let fresh_recovered = Content::read_kinds_with_portals(&config, &s, &p, RELOAD_PORTAL, &targets);
        assert_eq!(fresh_recovered.portal_view("p1").unwrap().state, PortalState::Ready);
        assert!(resolve_portal_rename_watches(&fresh_recovered, &[]).is_empty());
        let mut fresh_recovered = fresh_recovered;
        local.merge_kinds(&mut fresh_recovered, RELOAD_PORTAL);
        let view = local.portal_view("p1").unwrap();
        assert_eq!(view.state, PortalState::Ready);
        assert_eq!(view.items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["b.txt"]);
        assert_eq!(view.error, None);
        assert!(local.portals_mut().pending_rename_watches().is_empty());

        // Error 后真实回退：再次确认 b→c 但磁盘实际改回 a，隐藏目录得 Error，恢复后成功快照采纳真实旧名 a。
        assert!(local.portals_mut().rename_item("p1", "b.txt", "c.txt"));
        let watches_revert = local.portals_mut().pending_rename_watches();
        assert_eq!(watches_revert[0].2, "c.txt");
        std::fs::rename(root.join("b.txt"), root.join("a.txt")).unwrap();
        let targets = local.portals_mut().navigation_targets();
        std::fs::rename(&root, &hidden).unwrap();
        let fresh_error = Content::read_kinds_with_portals(&config, &s, &p, RELOAD_PORTAL, &targets);
        let resolved = resolve_portal_rename_watches(&fresh_error, &watches_revert);
        assert_eq!(resolved.len(), 1, "回退场景的 fresh Error 同样必须清掉 c 的 pending 保护");
        local.portals_mut().resolve_authoritative_renames(&resolved);
        let mut fresh_error = fresh_error;
        local.merge_kinds(&mut fresh_error, RELOAD_PORTAL);
        let view = local.portal_view("p1").unwrap();
        assert_eq!(view.state, PortalState::Error);
        assert!(view.items.is_empty());
        assert!(local.portals_mut().pending_rename_watches().is_empty());
        std::fs::rename(&hidden, &root).unwrap();
        let targets = local.portals_mut().navigation_targets();
        let fresh_fallback = Content::read_kinds_with_portals(&config, &s, &p, RELOAD_PORTAL, &targets);
        assert_eq!(fresh_fallback.portal_view("p1").unwrap().state, PortalState::Ready);
        let mut fresh_fallback = fresh_fallback;
        local.merge_kinds(&mut fresh_fallback, RELOAD_PORTAL);
        let view = local.portal_view("p1").unwrap();
        assert_eq!(view.state, PortalState::Ready, "Error 后下一次成功快照能正常采纳回退后的目录事实");
        assert_eq!(view.items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["a.txt"]);
        assert_eq!(view.error, None);
        assert!(local.portals_mut().pending_rename_watches().is_empty());
        drop(local);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// 确认改名的真实目录 junction：目标可呈现时旧快照仍保留保护；目标删除/悬空后 fresh 缺最终名是权威事实，清 pending 并采纳 Ready/Empty。
    #[test]
    fn dangling_junction_after_confirmed_rename_clears_pending_and_adopts_real_directory()
    {
        use crate::native_ui::render::content::RELOAD_PORTAL;
        for empty in [false, true]
        {
            let (base, root, config) = temp_portal(if empty { "junction-empty" } else { "junction-ready" });
            let target = base.join("target");
            std::fs::create_dir_all(&target).unwrap();
            std::fs::write(target.join("inside.txt"), b"inside").unwrap();
            if !empty
            {
                std::fs::write(root.join("keep.txt"), b"keep").unwrap();
            }
            let link_old = root.join("junction-old");
            let link_new = root.join("junction-new");
            make_junction(&link_old, &target);
            let s = portal_scene(&root.to_string_lossy(), false);
            let p = portal_prefs();
            let mut local = Content::read(&config, &s, &p);
            let view = local.portal_view("p1").unwrap();
            assert_eq!(view.state, PortalState::Ready);
            assert!(view.items.iter().any(|item| item.name == "junction-old" && item.is_dir), "真实 junction 出现在初始目录行中：{:?}", view.items);
            assert!(local.portals_mut().rename_item("p1", "junction-old", "junction-new"));
            let watches = local.portals_mut().pending_rename_watches();
            assert_eq!(watches[0].2, "junction-new");
            let stale_before = Content::read(&config, &s, &p); // 改名之前读到的旧行 junction-old，缺最终名。
            std::fs::rename(&link_old, &link_new).unwrap(); // 只改名 junction 目录项自身。
            assert!(target.join("inside.txt").is_file(), "改 junction 名不动目标内容");
            assert!(resolve_portal_rename_watches(&stale_before, &watches).is_empty(), "目标可达的有效 junction 被 fresh 缺最终名时仍视为确认前旧快照，保留保护");
            let mut stale_before = stale_before;
            local.merge_kinds(&mut stale_before, RELOAD_PORTAL);
            let shown = local.portal_view("p1").unwrap();
            assert!(shown.items.iter().any(|item| item.name == "junction-new"), "旧快照不覆盖本地已确认的 junction-new 投影");
            assert_eq!(local.portals_mut().pending_rename_watches().len(), 1);

            // 删除目标目录：junction-new 成为悬空重解析点；symlink_metadata 仍 Ok，但跟随 metadata 失败，read_snapshot 过滤它。
            std::fs::remove_dir_all(&target).unwrap();
            assert!(std::fs::symlink_metadata(&link_new).is_ok(), "悬空 junction 目录项自身仍在磁盘");
            assert!(std::fs::metadata(&link_new).is_err(), "跟随的 junction 目标已不可达");
            let fresh = Content::read(&config, &s, &p);
            let fresh_view = fresh.portal_view("p1").unwrap();
            let expected_state = if empty { PortalState::Empty } else { PortalState::Ready };
            assert_eq!(fresh_view.state, expected_state, "fresh 真实状态：空目录 Empty，有 keep.txt 时 Ready");
            assert!(!fresh_view.items.iter().any(|item| item.name == "junction-new"), "fresh 权威行集合不含不可呈现的悬空 junction");
            let resolved = resolve_portal_rename_watches(&fresh, &watches);
            assert_eq!(resolved.len(), 1, "重解析点目标不可达/无法呈现：不得仅因链接自身存在而永久判陈旧，必须清对应 pending");
            local.portals_mut().resolve_authoritative_renames(&resolved);
            let mut fresh = fresh;
            local.merge_kinds(&mut fresh, RELOAD_PORTAL);
            let view = local.portal_view("p1").unwrap();
            assert_eq!(view.state, expected_state, "泵采纳 fresh 的真实目录状态，不保留旧投影");
            assert!(!view.items.iter().any(|item| item.name == "junction-new"), "旧 junction 行不残留");
            if empty
            {
                assert!(view.items.is_empty(), "Empty 目录显示空真实行集合");
            }
            else
            {
                assert_eq!(view.items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), ["keep.txt"]);
            }
            assert_eq!(view.error, None);
            assert!(local.portals_mut().pending_rename_watches().is_empty());
            // 清理只删悬空 junction 自身；并用另一个有效 junction 验证 remove_dir 不进入目标。
            remove_junction(&link_new);
            assert!(root.is_dir());
            let cleanup_target = base.join("cleanup-target");
            let cleanup_link = base.join("cleanup-link");
            std::fs::create_dir_all(&cleanup_target).unwrap();
            std::fs::write(cleanup_target.join("keep.txt"), b"keep").unwrap();
            make_junction(&cleanup_link, &cleanup_target);
            remove_junction(&cleanup_link);
            assert_eq!(std::fs::read(cleanup_target.join("keep.txt")).unwrap(), b"keep", "只删 junction 自身，目标目录与内容保持完整");
            std::fs::remove_dir_all(&cleanup_target).unwrap();
            drop(local);
            std::fs::remove_dir_all(&base).unwrap();
        }
    }
}

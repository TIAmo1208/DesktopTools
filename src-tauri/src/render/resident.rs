//! 常驻原生桌面运行器（阶段 5 骨架）。
//!
//! 与诊断入口的区别：窗口铺满主屏工作区、常驻消息循环（默认不自动退出）、不画调试底色。
//! 当前只做「建窗 → 首帧 → 常驻循环」和最小交互（鼠标聚焦、Tab/方向键移动焦点、时钟按秒刷新）；
//! 菜单、预览、浮岛、通知与真实打开/拖动动作在后续轮次接入，`--native-surface-resident` 不进入默认启动路径。
//!
//! 验证用环境变量：`DESKTOP_NATIVE_RESIDENT_MS=<毫秒>` 到期自动退出（缺省常驻，关闭窗口即退出）。

use std::time::{Duration, Instant};

use crate::contracts::settings::ApplicationPreferences;
use crate::contracts::WorkspaceSnapshot;
use windows::{
    Win32::{
        Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM},
        Graphics::Gdi::{ScreenToClient, ValidateRect},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            Input::KeyboardAndMouse::{ReleaseCapture, SetCapture},
            WindowsAndMessaging::*,
        },
    },
    core::{Error, Result, w},
};

use super::{
    content::{CollectSource, Content, WeatherMode, collect_bands, collect_scroll_from_pointer, weather_mode},
    geometry::{DpiScale, HostGeometry, PixelRect},
    host::{Devices, SurfaceHost},
    input::{FocusAction, FocusState, Hit, HitRegion, HitScene, TargetKind},
    menu::{MenuEntry, MenuEvent, MenuState, MenuStyle},
    painter::Painter,
    preview_hover::{HoverAction, HoverPreview},
    preview_window::{PreviewContent, PreviewState},
    workspace_scene::{component_content_box, config_dir, draw_with_focus_content_and_plugins, layout_fingerprint, read_scene, scene_hits, PluginStage},
};

/// 一轮循环最长等待时间：既保证时钟按秒刷新，也让指针移动及时响应。
const PUMP_MS: u32 = 16;

/// 常驻运行的状态：窗口、场景与统计数据。
struct Resident
{
    hwnd: HWND,
    s: WorkspaceSnapshot,
    p: ApplicationPreferences,
    monitor: String,
    desktop: HostGeometry,
    content: Option<Content>,
    plugins: std::cell::RefCell<PluginStage>,
    focus: FocusState,
    hits: HitScene,
    paints: u64,
    focus_changes: u64,
    hover_changes: u64,
    hovered: Option<String>,
    hover: HoverPreview,      // 悬停计时（500ms 后显示预览）。
    preview: Option<PreviewState>, // 预览窗（懒创建）。
    work_dip: super::draw::Rect,   // 工作区 DIP，用于预览定位。
    work_offset: (i32, i32),       // 工作区屏幕原点，预览窗定位用。
    hovered_control: Option<(String, String)>, // 悬停控件：实例 + 控件 id。
    pressed_control: Option<(String, String)>, // 按下控件：松开触发翻页。
    scroll_drag: Option<(String, f32)>,        // 滚动条拖动：实例 + 抓取偏移。
    opened: u64,                    // 双击/回车打开过的项目数（诊断统计）。
    menu: Option<MenuState>,        // 右键菜单：同一窗口内的覆盖层（宿主铺满工作区，不另建弹层）。
    menu_reference: Option<String>, // 菜单作用的项目/成员引用（键盘激活与点击共用）。
    fingerprint: Option<(String, String)>, // 布局与偏好的字节指纹，用于外部修改后的热重载。
    reloads: u64,                   // 热重载次数（诊断统计）。
}

thread_local! {
    /// 窗口过程只记录输入消息，由常驻循环统一处理（状态都归循环，避免跨线程借用）。
    static QUEUE: std::cell::RefCell<std::collections::VecDeque<(u32, usize, isize)>> = const { std::cell::RefCell::new(std::collections::VecDeque::new()) };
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
        WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_LBUTTONDBLCLK | WM_RBUTTONUP | WM_KEYDOWN | WM_KILLFOCUS =>
        {
            QUEUE.with_borrow_mut(|queue| {
                if queue.len() < 4096
                {
                    queue.push_back((msg, wp.0, lp.0));
                }
            });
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
            QUEUE.with_borrow_mut(|queue| {
                if queue.len() < 4096
                {
                    queue.push_back((msg, wp.0, client));
                }
            });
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

/// 指针落在哪个收集箱条目上：返回行号（预览按行号取内容，与绘制同一份布局）。
fn collect_row_under(runtime: &Resident, point: (f32, f32)) -> Option<usize>
{
    let hit = runtime.hits.hit(point.0, point.1)?;
    let component = runtime.s.components.iter().find(|component| component.instance_id == hit.id && component.component_id == "official.collect-box")?;
    let area = component_content_box(&runtime.s, &runtime.p, &runtime.monitor, runtime.desktop, &component.instance_id)?;
    let (list, _, _) = super::content::collect_bands(area);
    runtime.content.as_ref()?.collect_row_at(list, &component.instance_id, point)
}

/// 右键菜单条目：本轮只开放「打开」；重命名/删除/复制等要接命令层（常驻入口还没有 Tauri 上下文）。
fn menu_entries() -> Vec<MenuEntry> { vec![MenuEntry::item("open", "打开")] }

/// 菜单项执行：返回是否已处理。
fn apply_menu_choice(choice: &str, reference: &str, runtime: &mut Resident)
{
    if choice == "open"
    {
        match crate::platform::windows::open_desktop_items(&[reference.to_string()])
        {
            Ok(()) => runtime.opened += 1,
            Err(error) => crate::log_warn!("原生常驻：菜单打开失败，引用={reference}，原因={error}"),
        }
    }
}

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

/// 焦点对象在新场景里是否还存在（组件、围栏、未归类项目、门户任一）。
fn focus_survives(scene: &WorkspaceSnapshot, id: &str) -> bool
{
    scene.components.iter().any(|component| component.instance_id == id)
        || scene.fences.iter().any(|fence| fence.id == id)
        || scene.unclassified_items.iter().any(|item| item.stable_reference == id)
        || scene.folder_portals.iter().any(|portal| portal.id == id)
}

/// 外部修改布局/偏好后重建场景数据：读盘、重装插件、重读内容与命中；失败保持旧状态。
fn reload_scene(runtime: &mut Resident, fingerprint: (String, String))
{
    let Ok((scene, preferences)) = read_scene()
    else
    {
        return;
    };
    runtime.s = scene;
    runtime.p = preferences;
    runtime.content = config_dir().ok().map(|directory| Content::read(&directory, &runtime.s, &runtime.p));
    runtime.plugins = std::cell::RefCell::new(PluginStage::load(&runtime.s, &runtime.p, None));
    // 焦点保留在原 id 上；对象已消失时清掉。
    if let Some(id) = runtime.focus.focused_id().map(str::to_string)
        && !focus_survives(&runtime.s, &id)
    {
        runtime.focus.set(None);
    }
    refresh_hits(runtime);
    runtime.fingerprint = Some(fingerprint);
    runtime.reloads += 1;
}

/// 重算命中场景：焦点与插件帧变化后调用，绘制与命中继续同源。
fn refresh_hits(runtime: &mut Resident)
{
    runtime.hits = HitScene::new(scene_hits(&runtime.s, &runtime.p, &runtime.monitor, runtime.desktop, runtime.focus.focused_id(), runtime.plugins.borrow().frames_for(&runtime.monitor)), runtime.focus.focused_id());
}

/// 指针下的可交互控件（实例 + 控件 id）。
fn control_under(runtime: &Resident, point: (f32, f32)) -> Option<(String, String)>
{
    let content = runtime.content.as_ref()?;
    super::workspace_scene::control_at(&runtime.s, &runtime.p, &runtime.monitor, runtime.desktop, content, point)
}

/// 收集箱某一行的预览内容：Markdown 原文或图片路径。
fn content_preview(runtime: &Resident, index: usize) -> Option<PreviewContent>
{
    match runtime.content.as_ref()?.collect_preview(index)?
    {
        CollectSource::Markdown(text) => Some(PreviewContent::Markdown(text.clone())),
        CollectSource::Image(path) => Some(PreviewContent::Image(path.clone())),
    }
}

/// 客户端坐标 → 工作区 DIP（窗口铺满工作区，客户区原点就是工作区左上角）。
fn client_dip(lp: isize, dpi: DpiScale) -> (f32, f32)
{
    let x = (lp & 0xFFFF) as i16 as i32;
    let y = ((lp >> 16) & 0xFFFF) as i16 as i32;
    (dpi.px_to_dip(x), dpi.px_to_dip(y))
}

/// 常驻运行主屏工作区；返回退出原因与统计（诊断入口用）。
pub fn run_resident() -> Result<serde_json::Value>
{
    let (s, p) = read_scene()?;
    let monitors = crate::platform::windows::enumerate_desktop_monitors().map_err(|error| Error::new(windows::Win32::Foundation::E_FAIL, error))?;
    let m = monitors.iter().find(|m| m.primary).cloned().or_else(|| monitors.into_iter().next()).ok_or_else(|| Error::new(windows::Win32::Foundation::E_FAIL, "没有可用显示器"))?;
    let dpi = DpiScale::new(m.dpi);
    let work = PixelRect::from_xywh(m.work_x, m.work_y, m.work_width as i32, m.work_height as i32);
    let desktop = HostGeometry::for_work_area(work, dpi);
    let plugins = std::cell::RefCell::new(PluginStage::load(&s, &p, None));
    let content = config_dir().ok().map(|directory| Content::read(&directory, &s, &p));
    let hits = HitScene::new(scene_hits(&s, &p, &m.id, desktop, None, plugins.borrow().frames_for(&m.id)), None);
    if hits.focus_candidates().is_empty()
    {
        return Err(Error::new(windows::Win32::Foundation::E_FAIL, "主屏工作区没有可聚焦对象；不接管空桌面"));
    }
    let instance = HINSTANCE(unsafe { GetModuleHandleW(None) }?.0);
    let class = w!("DesktopToolsNativeResident");
    // CS_DBLCLKS：系统才会为同一位置的两连击投递 WM_LBUTTONDBLCLK。
    let wc = WNDCLASSEXW { style: CS_DBLCLKS, cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, hInstance: instance, lpszClassName: class, lpfnWndProc: Some(proc), hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }?, ..Default::default() };
    if unsafe { RegisterClassExW(&wc) } == 0
    {
        return Err(Error::from_win32());
    }
    let devices = Devices::new()?;
    let mut painter = Painter::new()?;
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_APPWINDOW | WS_EX_NOREDIRECTIONBITMAP,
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
    let mut host = SurfaceHost::attach(hwnd, desktop, &devices.composition)?;
    let (work_width_dip, work_height_dip) = desktop.dip_size();
    let mut runtime = Resident { hwnd, s, p, monitor: m.id.clone(), desktop, content, plugins, focus: FocusState::default(), hits, paints: 0, focus_changes: 0, hover_changes: 0, hovered: None, hover: HoverPreview::new(), preview: None, work_dip: super::draw::Rect::new(0., 0., work_width_dip, work_height_dip), work_offset: (work.left, work.top), hovered_control: None, pressed_control: None, scroll_drag: None, opened: 0, menu: None, menu_reference: None, fingerprint: layout_fingerprint().ok(), reloads: 0 };
    let start = Instant::now();
    let limit = resident_limit();
    let mut last_clock = Instant::now();
    let mut dirty = true;
    let exit;
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOW);
    }
    loop
    {
        if let Some(limit) = limit
            && start.elapsed() >= limit
        {
            exit = "limit";
            break;
        }
        // 输入先按批处理，避免鼠标移动把重绘 flooding 成一帧一步。
        let mut batch = Vec::new();
        QUEUE.with_borrow_mut(|queue| batch.extend(queue.drain(..)));
        for (msg, wp, lp) in batch
        {
            match msg
            {
                WM_MOUSEMOVE =>
                {
                    let (x, y) = client_dip(lp, dpi);
                    if let Some(menu) = runtime.menu.as_mut()
                    {
                        if let Some(MenuEvent::Highlight(_, _)) = menu.hover(x, y)
                        {
                            dirty = true;
                        }
                        continue;
                    }
                    let hovered = runtime.hits.hit(x, y).map(|hit| hit.id);
                    if hovered != runtime.hovered
                    {
                        runtime.hovered = hovered;
                        runtime.hover_changes += 1;
                    }
                    // 收集箱行预览：指针停在同一行满 500ms 后显示，移开收起。
                    let row = collect_row_under(&runtime, (x, y));
                    let target = row.map(|index| format!("collect:{index}"));
                    match runtime.hover.update(target.as_deref(), start.elapsed().as_millis() as u64)
                    {
                        HoverAction::Show =>
                        {
                            if let Some(card) = row.and_then(|index| content_preview(&runtime, index))
                            {
                                if runtime.preview.is_none()
                                {
                                    runtime.preview = PreviewState::new(&runtime.p).ok();
                                }
                                if let Some(state) = runtime.preview.as_mut()
                                {
                                    let _ = state.show(&card, runtime.work_dip, (x, y), dpi, runtime.work_offset);
                                }
                            }
                        }
                        HoverAction::Hide =>
                        {
                            // 指针停在预览窗上不算离开（透明窗按屏幕矩形判断）。
                            if !runtime.preview.as_ref().is_some_and(|state| state.is_over_cursor())
                            {
                                if let Some(state) = runtime.preview.as_mut()
                                {
                                    state.hide();
                                }
                            }
                        }
                        HoverAction::Keep => {}
                    }
                    // 控件悬停（滚动条、天气翻页）：只改内容态，不动几何。
                    if runtime.scroll_drag.is_none()
                    {
                        let next = control_under(&runtime, (x, y));
                        if next != runtime.hovered_control
                        {
                            if let (Some((instance, _)), Some(content)) = (runtime.hovered_control.take(), runtime.content.as_ref())
                            {
                                content.set_hover(&instance, None);
                            }
                            if let (Some((instance, control)), Some(content)) = (next.as_ref(), runtime.content.as_ref())
                            {
                                content.set_hover(instance, Some(control));
                            }
                            runtime.hovered_control = next;
                            dirty = true;
                        }
                    }
                    // 滚动条拖动：左键仍按下时按指针位置换算滚动偏移。
                    if let (Some((instance, grab)), Some(content)) = (runtime.scroll_drag.clone(), runtime.content.as_ref())
                        && wp & 0x0001 != 0
                        && let Some(component) = runtime.s.components.iter().find(|component| component.instance_id == instance)
                        && let Some(area) = component_content_box(&runtime.s, &runtime.p, &runtime.monitor, runtime.desktop, &component.instance_id)
                    {
                        let list = collect_bands(area).0;
                        let max = content.collect_scroll_max(list);
                        content.set_collect_scroll(&instance, collect_scroll_from_pointer(list, max, y, grab));
                        dirty = true;
                    }
                }
                WM_LBUTTONDOWN =>
                {
                    let (x, y) = client_dip(lp, dpi);
                    if let Some(menu) = runtime.menu.as_mut()
                    {
                        // 菜单打开时先交给菜单：点条目执行，点菜单外关闭。
                        let mut choice = None;
                        match menu.click(x, y)
                        {
                            Some(MenuEvent::Activated(id)) => choice = Some(id),
                            _ =>
                            {
                                if !menu.contains(x, y)
                                {
                                    runtime.menu = None;
                                    dirty = true;
                                }
                            }
                        }
                        if let Some(choice) = choice
                        {
                            if let Some(reference) = runtime.menu_reference.clone()
                            {
                                apply_menu_choice(&choice, &reference, &mut runtime);
                            }
                            runtime.menu = None;
                            dirty = true;
                        }
                        continue;
                    }
                    // 单击任意位置收起预览与悬停计时（与页面「点击关闭预览」一致）。
                    runtime.hover.hide();
                    if let Some(state) = runtime.preview.as_mut()
                    {
                        state.hide();
                    }
                    let hit = runtime.hits.hit(x, y);
                    if runtime.focus.apply(FocusAction::Click, &runtime.hits, hit.as_ref()).is_some()
                    {
                        runtime.focus_changes += 1;
                        refresh_hits(&mut runtime);
                        dirty = true;
                    }
                    // 控件按下底色与滚动条抓取。
                    if let Some((instance, control)) = control_under(&runtime, (x, y))
                    {
                        if let Some(content) = runtime.content.as_ref()
                        {
                            content.set_pressed(&instance, Some(&control));
                        }
                        runtime.pressed_control = Some((instance.clone(), control.clone()));
                        if control == "scrollbar"
                            && let Some(component) = runtime.s.components.iter().find(|component| component.instance_id == instance)
                            && let Some(area) = component_content_box(&runtime.s, &runtime.p, &runtime.monitor, runtime.desktop, &component.instance_id)
                            && let (Some(content), Some((track, thumb))) = (runtime.content.as_ref(), runtime.content.as_ref().and_then(|content| content.collect_scrollbar(collect_bands(area).0, &instance)))
                        {
                            let list = collect_bands(area).0;
                            if thumb.contains(x, y)
                            {
                                runtime.scroll_drag = Some((instance.clone(), y - thumb.y));
                            }
                            else if track.contains(x, y)
                            {
                                let grab = thumb.height / 2.;
                                let max = content.collect_scroll_max(list);
                                content.set_collect_scroll(&instance, collect_scroll_from_pointer(list, max, y, grab));
                                runtime.scroll_drag = Some((instance.clone(), grab));
                            }
                            let _ = unsafe { SetCapture(runtime.hwnd) };
                        }
                        dirty = true;
                    }
                    // 插件声明的动作区：点击即回传动作，宿主用同一实例重渲染出新帧。
                    if let Some(entry) = hit.as_ref()
                        && let HitRegion::Action(declared) = &entry.region
                        && runtime.plugins.borrow_mut().dispatch_persist(&entry.id, declared)
                    {
                        refresh_hits(&mut runtime);
                        dirty = true;
                    }
                }
                WM_LBUTTONUP =>
                {
                    let (x, y) = client_dip(lp, dpi);
                    // 天气翻页与滚动条：按下与松开在同一控件才生效（翻页），滚动条按下即开始拖动。
                    if let (Some(content), Some((pressed_instance, pressed_control))) = (runtime.content.as_ref(), runtime.pressed_control.clone())
                    {
                        let over = control_under(&runtime, (x, y));
                        let step = super::workspace_scene::release_step(Some((pressed_instance.as_str(), pressed_control.as_str())), over.as_ref().map(|(instance, control)| (instance.as_str(), control.as_str())));
                        if let Some(step) = step
                            && let Some(component) = runtime.s.components.iter().find(|component| component.instance_id == pressed_instance)
                            && let Some(area) = component_content_box(&runtime.s, &runtime.p, &runtime.monitor, runtime.desktop, &component.instance_id)
                        {
                            content.step_weather_page(&pressed_instance, area.width, step);
                            refresh_hits(&mut runtime);
                            dirty = true;
                        }
                    }
                    runtime.scroll_drag = None;
                    if let (Some((instance, _)), Some(content)) = (runtime.pressed_control.take(), runtime.content.as_ref())
                    {
                        content.set_pressed(&instance, None);
                        dirty = true;
                    }
                    let _ = unsafe { ReleaseCapture() };
                }
                WM_MOUSEWHEEL =>
                {
                    let (x, y) = client_dip(lp, dpi);
                    let delta = (wp >> 16) as i16;
                    if let Some(content) = runtime.content.as_ref()
                    {
                        for component in runtime.s.components.iter()
                        {
                            let Some(area) = component_content_box(&runtime.s, &runtime.p, &runtime.monitor, runtime.desktop, &component.instance_id)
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
                                dirty = true;
                                break;
                            }
                            if component.component_id == "official.weather"
                                && matches!(weather_mode(area.width, area.height), WeatherMode::Hourly | WeatherMode::Full)
                            {
                                content.step_weather_page(&component.instance_id, area.width, if delta < 0 { 1 } else { -1 });
                                dirty = true;
                                break;
                            }
                        }
                    }
                }
                WM_KILLFOCUS =>
                {
                    // 失活：清焦点、悬停/按下底色、菜单、预览与拖动捕获，不留悬停态。
                    runtime.focus.set(None);
                    if let (Some((instance, _)), Some(content)) = (runtime.hovered_control.take(), runtime.content.as_ref())
                    {
                        content.set_hover(&instance, None);
                    }
                    if let (Some((instance, _)), Some(content)) = (runtime.pressed_control.take(), runtime.content.as_ref())
                    {
                        content.set_pressed(&instance, None);
                    }
                    runtime.scroll_drag = None;
                    runtime.menu = None;
                    runtime.menu_reference = None;
                    runtime.hover.hide();
                    if let Some(state) = runtime.preview.as_mut()
                    {
                        state.hide();
                    }
                    let _ = unsafe { ReleaseCapture() };
                    refresh_hits(&mut runtime);
                    dirty = true;
                }
                WM_RBUTTONUP =>
                {
                    // 右键：命中项目/成员时在指针处打开覆盖层菜单；点空白或已在菜单外右键则关菜单。
                    let (x, y) = client_dip(lp, dpi);
                    runtime.menu = None;
                    runtime.menu_reference = None;
                    runtime.hover.hide();
                    if let Some(state) = runtime.preview.as_mut()
                    {
                        state.hide();
                    }
                    if let Some(hit) = runtime.hits.hit(x, y)
                        && let Some(reference) = open_reference(&hit).map(str::to_string)
                    {
                        let anchor = super::draw::Rect::new(x, y, 120., 40.);
                        runtime.menu = MenuState::open(menu_entries(), anchor, &MenuStyle::default(), runtime.work_dip).ok();
                        runtime.menu_reference = Some(reference);
                        dirty = true;
                    }
                }
                WM_LBUTTONDBLCLK =>
                {
                    // 双击桌面项目/围栏成员：走与页面一致的 Shell 默认动词打开；失败只记日志，不退出常驻。
                    let (x, y) = client_dip(lp, dpi);
                    if let Some(hit) = runtime.hits.hit(x, y)
                        && let Some(reference) = open_reference(&hit)
                    {
                        match crate::platform::windows::open_desktop_items(&[reference.to_string()])
                        {
                            Ok(()) => runtime.opened += 1,
                            Err(error) => crate::log_warn!("原生常驻：打开项目失败，引用={reference}，原因={error}"),
                        }
                    }
                }
                WM_KEYDOWN =>
                {
                    if let Some(menu) = runtime.menu.as_mut()
                    {
                        let mut close = false;
                        let mut choice = None;
                        match menu.key(wp as u16)
                        {
                            Some(MenuEvent::Activated(id)) => choice = Some(id),
                            Some(MenuEvent::Closed(_)) => close = true,
                            Some(MenuEvent::Highlight(_, _)) => dirty = true,
                            None => {}
                        }
                        if let Some(choice) = choice
                        {
                            // 键盘激活只在打开菜单时记录过引用的一处：用焦点块与菜单条目执行。
                            if let Some(reference) = runtime.menu_reference.clone()
                            {
                                apply_menu_choice(&choice, &reference, &mut runtime);
                            }
                            close = true;
                        }
                        if close
                        {
                            runtime.menu = None;
                            dirty = true;
                        }
                        continue;
                    }
                    let action = match wp as u16
                    {
                        0x09 => Some(FocusAction::Next),
                        0x25 => Some(FocusAction::Left),
                        0x26 => Some(FocusAction::Up),
                        0x27 => Some(FocusAction::Right),
                        0x28 => Some(FocusAction::Down),
                        _ => None,
                    };
                    if wp as u16 == 0x0D
                    {
                        // 回车：焦点是桌面项目时打开它（焦点在围栏上不猜成员）。
                        if let Some(id) = runtime.focus.focused_id().map(str::to_string)
                            && let Some(entry) = runtime.hits.entries().into_iter().find(|entry| entry.id == id && entry.kind == TargetKind::Item)
                        {
                            match crate::platform::windows::open_desktop_items(&[entry.id.clone()])
                            {
                                Ok(()) => runtime.opened += 1,
                                Err(error) => crate::log_warn!("原生常驻：回车打开失败，引用={}，原因={error}", entry.id),
                            }
                        }
                    }
                    if let Some(action) = action
                        && runtime.focus.apply(action, &runtime.hits, None).is_some()
                    {
                        runtime.focus_changes += 1;
                        refresh_hits(&mut runtime);
                        dirty = true;
                    }
                }
                _ => {}
            }
        }
        // 预览窗空闲超过 60 秒即销毁（与诊断路径同一判定）。
        if runtime.preview.as_ref().is_some_and(PreviewState::idle_expired)
        {
            if let Some(state) = runtime.preview.as_mut()
            {
                state.hide();
            }
        }
        // 外部修改布局/偏好：每秒比对字节指纹，变了就重建场景（不动窗口几何）。
        if last_clock.elapsed() >= Duration::from_secs(1)
        {
            if let Ok(fingerprint) = layout_fingerprint()
                && runtime.fingerprint.as_ref() != Some(&fingerprint)
            {
                reload_scene(&mut runtime, fingerprint);
                dirty = true;
                crate::log_info!("原生常驻：场景已热重载，第 {} 次", runtime.reloads);
            }
        }
        // 时钟按秒刷新：文字变化才重绘，避免每秒空转全量绘制。
        if last_clock.elapsed() >= Duration::from_secs(1)
        {
            last_clock = Instant::now();
            if let Some(content) = runtime.content.as_ref()
                && content.update_clock(&runtime.p)
            {
                runtime.hits = HitScene::new(scene_hits(&runtime.s, &runtime.p, &runtime.monitor, runtime.desktop, runtime.focus.focused_id(), runtime.plugins.borrow().frames_for(&runtime.monitor)), runtime.focus.focused_id());
                dirty = true;
            }
        }
        // 泵系统消息：WM_QUIT 由窗口过程在销毁后投递。
        let mut message = MSG::default();
        let mut quit = false;
        while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool()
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
        if dirty
        {
            let mut list = {
                let plugins = runtime.plugins.borrow();
                draw_with_focus_content_and_plugins(&runtime.s, &runtime.p, &runtime.monitor, runtime.desktop, runtime.focus.focused_id(), runtime.content.as_ref(), plugins.frames_for(&runtime.monitor))
            };
            if let Some(menu) = runtime.menu.as_ref()
            {
                let colors = super::theme::resolve(&runtime.p).menu;
                for command in menu.draw(&MenuStyle::default(), &colors).commands()
                {
                    list.push(command.clone());
                }
            }
            let (surface, _) = SurfaceHost::prepare(runtime.desktop, &mut painter, &devices, &list).map_err(Error::from)?;
            host.publish(runtime.desktop, surface, &devices)?;
            runtime.paints += 1;
            dirty = false;
            crate::log_info!("原生常驻：第 {} 帧，焦点={:?}", runtime.paints, runtime.focus.focused_id());
        }
        unsafe {
            let _ = MsgWaitForMultipleObjectsEx(None, PUMP_MS, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
    }
    unsafe {
        if IsWindow(Some(runtime.hwnd)).as_bool()
        {
            let _ = DestroyWindow(runtime.hwnd);
        }
    }
    Ok(serde_json::json!({
        "mode": "resident",
        "monitor": runtime.monitor,
        "hwnd": runtime.hwnd.0 as usize,
        "size_px": [work.width(), work.height()],
        "dpi": m.dpi,
        "exit_reason": exit,
        "duration_ms": start.elapsed().as_millis() as u64,
        "paints": runtime.paints,
        "focus_changes": runtime.focus_changes,
        "hover_changes": runtime.hover_changes,
        "opened": runtime.opened,
        "reloads": runtime.reloads,
        "focused": runtime.focus.focused_id(),
    }))
}

#[cfg(test)]
mod tests
{
    use super::*;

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

    /// 客户端坐标换算按 DPI 缩放到 DIP。
    #[test]
    fn client_point_scales_to_dip()
    {
        let dpi = DpiScale::new(144);
        let (x, y) = client_dip((300isize) | (200isize << 16), dpi);
        assert!((x - 200.0).abs() < 0.001 && (y - 133.33333).abs() < 0.001, "按 DPI 缩放：{x},{y}");
    }
}

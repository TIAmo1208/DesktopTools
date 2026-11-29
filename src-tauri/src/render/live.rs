//! 限定窗口的真实消息诊断；不注册全局钩子，不接管 Explorer，也不注入输入。
use super::{
    draw::{Color, DrawCommand, DrawList, Rect},
    geometry::{DpiScale, HostGeometry, PixelRect},
    host::{ComApartment, DemoWindows, Devices, SurfaceHost},
    input::{FocusAction, FocusState, HitEntry, HitRegion, HitScene, TargetKind, identity_scene},
    painter::Painter,
    content::{CollectSource, Content},
    preview_hover::{HoverAction, HoverPreview},
    preview_window::{PreviewContent, PreviewWindow},
    workspace_scene::{draw_with_focus_content_and_plugins, intersect, layout_fingerprint, read_scene, scene_hits, PluginStage},
};
use crate::contracts::{WorkspaceSnapshot, settings::ApplicationPreferences};
use serde_json::{Value, json};
use std::time::{Duration, Instant};
use windows::{
    Win32::{
        Foundation::{E_FAIL, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        Graphics::Gdi::{ClientToScreen, ScreenToClient, ValidateRect},
        System::LibraryLoader::GetModuleHandleW,
        UI::{
            HiDpi::*,
            Input::KeyboardAndMouse::{GetFocus, GetKeyState, ReleaseCapture, SetCapture, VK_SHIFT},
            WindowsAndMessaging::*,
        },
    },
    core::{Error, Result, w},
};

const LIMIT: Duration = Duration::from_secs(60);
fn fail(s: impl std::fmt::Display) -> Error { Error::new(E_FAIL, s.to_string()) }
/// 无标题栏、无拖动/缩放模态循环的普通可激活窗口；输入在创建线程自己的消息泵中路由。
unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT
{
    if msg == WM_PAINT
    {
        unsafe {
            let _ = ValidateRect(Some(hwnd), None);
        }
        return LRESULT(0);
    }
    if msg == WM_ERASEBKGND
    {
        return LRESULT(1);
    }
    if matches!(msg, WM_SETFOCUS | WM_KILLFOCUS | WM_MOUSEACTIVATE | WM_DPICHANGED | WM_DISPLAYCHANGE | WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEWHEEL | WM_TIMER | WM_KEYDOWN | WM_KEYUP)
    {
        let posted = DISPATCHED.get() == Some((msg, wp.0, lp.0));
        let msg = MSG { hwnd, message: msg, wParam: wp, lParam: lp, time: unsafe { GetMessageTime() } as u32, ..Default::default() };
        RECEIVED.with_borrow_mut(|q| {
            if q.len() < 512
            {
                q.push_back((msg, posted, unsafe { GetForegroundWindow() } == hwnd && unsafe { GetFocus() } == hwnd));
            }
            else
            {
                OVERFLOW.set(true);
            }
        });
        if matches!(msg.message, WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP | WM_MOUSEWHEEL | WM_TIMER | WM_KEYDOWN | WM_KEYUP | WM_DPICHANGED | WM_DISPLAYCHANGE)
        {
            return LRESULT(0);
        }
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}
thread_local! {
static RECEIVED:std::cell::RefCell<std::collections::VecDeque<(MSG,bool,bool)>>=const{std::cell::RefCell::new(std::collections::VecDeque::new())};
static DISPATCHED:std::cell::Cell<Option<(u32,usize,isize)>>=const{std::cell::Cell::new(None)};
static OVERFLOW:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};
}
/// 保留桌面坐标，只有可见部分参与键盘候选；鼠标和绘制分别加/减同一个裁剪起点。
fn clipped(entries: Vec<HitEntry>, crop: Rect, focus: Option<&str>) -> HitScene
{
    HitScene::new(
        entries
            .into_iter()
            .filter_map(|mut e| {
                e.clip = intersect(e.visible()?, crop)?;
                Some(e)
            })
            .collect(),
        focus,
    )
}
struct Scene
{
    s: WorkspaceSnapshot,
    p: ApplicationPreferences,
    id: String,
    desktop: HostGeometry,
    crop: Rect,
    content: Option<Content>, // 内置内容（时钟/收集箱/天气）：绘制、命中与悬停预览读同一份。
    plugins: std::cell::RefCell<PluginStage>, // 插件装配：绘制、命中与动作回传读同一份帧（动作会写回新帧）。
}
impl Scene
{
    fn hits(&self, f: Option<&str>) -> HitScene
    {
        let plugins = self.plugins.borrow();
        clipped(scene_hits(&self.s, &self.p, &self.id, self.desktop, f, plugins.frames_for(&self.id)), self.crop, f)
    }
    fn frame(&self, f: Option<&str>) -> DrawList
    {
        let mut l = DrawList::new();
        let size = Rect::new(0., 0., self.crop.width, self.crop.height);
        // 窗口有自己的底色，明确区别于透明桌面；工作区空白仍可命中。
        l.push(DrawCommand::FillRoundRect { rect: size, radius: 0., color: Color(0x283236ff) });
        let plugins = self.plugins.borrow();
        let contents = draw_with_focus_content_and_plugins(&self.s, &self.p, &self.id, self.desktop, f, self.content.as_ref(), plugins.frames_for(&self.id)).translated(-self.crop.x, -self.crop.y);
        for c in contents.commands()
        {
            l.push(c.clone());
        }
        l
    }
}

/// 松开左键是否触发控件：只有按下与松开在同一实例的同一控件上才触发；翻页按钮给步长。
fn release_step(pressed: Option<(&str, &str)>, over: Option<(&str, &str)>) -> Option<isize>
{
    let (pressed_instance, pressed_control) = pressed?;
    let (over_instance, over_control) = over?;
    if pressed_instance != over_instance || pressed_control != over_control
    {
        return None;
    }
    match over_control
    {
        "page-prev" => Some(-1),
        "page-next" => Some(1),
        _ => None, // 滚动条在按下时就开始拖动，松开不再动作。
    }
}

/// 预览窗空闲存活上限：60 秒（issue #19 的 30–60 秒区间上限；可配尚未数据化）。
const PREVIEW_IDLE: Duration = Duration::from_secs(60);

/// 空闲销毁判定：距显示时刻达到上限即过期（纯函数，便于单测边界）。
fn preview_idle_expired(shown_at: Instant, now: Instant) -> bool { now.duration_since(shown_at) >= PREVIEW_IDLE }

/// 离开检测定时器的 id（200ms 轮询指针是否还在窗口内）。
const TIMER_LEAVE: usize = 1;

/// 指针落在哪个可交互控件上：收集箱滚动条滑块、天气翻页按钮（只返回可用控件）。
fn control_at(scene: &Scene, content: &Content, point: (f32, f32)) -> Option<(String, String)>
{
    for component in scene.s.components.iter()
    {
        let Some(area) = super::workspace_scene::component_content_box(&scene.s, &scene.p, &scene.id, scene.desktop, &component.instance_id)
        else
        {
            continue;
        };
        if !area.contains(point.0, point.1)
        {
            continue;
        }
        if component.component_id == "official.collect-box"
        {
            if let Some((_, thumb)) = content.collect_scrollbar(area, &component.instance_id)
            {
                if thumb.contains(point.0, point.1)
                {
                    return Some((component.instance_id.clone(), "scrollbar".to_string()));
                }
            }
            return None;
        }
        if component.component_id == "official.weather"
        {
            let mode = super::content::weather_mode(area.width, area.height);
            if matches!(mode, super::content::WeatherMode::Hourly | super::content::WeatherMode::Full)
            {
                if let Some(step) = content.weather_hourly_button_at(&component.instance_id, area, point)
                {
                    let control = if step < 0 { "page-prev" } else { "page-next" };
                    return Some((component.instance_id.clone(), control.to_string()));
                }
            }
            return None;
        }
    }
    None
}

/// 悬停预览的运行期状态：独立设备链，避免与主窗口的绘制器互相借用。
struct PreviewState
{
    devices: Devices,
    painter: Painter,
    palette: crate::render_tree::TokenPalette,
    window: Option<PreviewWindow>,
    shown_at: Instant, // 最近一次显示时刻，用于空闲销毁。
}
impl PreviewState
{
    fn new(preferences: &ApplicationPreferences) -> Result<Self>
    {
        Ok(Self { devices: Devices::new()?, painter: Painter::new()?, palette: super::theme::resolve(preferences).palette, window: None, shown_at: Instant::now() })
    }

    /// 显示一张预览卡；已有预览先关，单实例。
    fn show(&mut self, content: &PreviewContent, work: Rect, pointer: (f32, f32), dpi: DpiScale, offset_px: (i32, i32)) -> Result<()>
    {
        self.hide();
        self.window = Some(PreviewWindow::show(content, work, pointer, dpi, offset_px, &self.palette, &self.devices, &mut self.painter)?);
        self.shown_at = Instant::now();
        Ok(())
    }

    /// 指针是否落在预览窗上（透明窗按屏幕矩形判断）。
    fn is_over_cursor(&self) -> bool { self.window.as_ref().map(|window| window.is_over_cursor()).unwrap_or(false) }

    /// 空闲是否超过预览窗存活上限。
    fn idle_expired(&self) -> bool { self.window.is_some() && preview_idle_expired(self.shown_at, Instant::now()) }
    /// 关闭并销毁预览窗。
    fn hide(&mut self)
    {
        if let Some(window) = self.window.take()
        {
            window.close();
        }
    }
}

/// 仅显式验收用：在 HWND 所属 GUI 线程逐个定向投递，不走系统输入流，不调用焦点状态机。
/// 同线程不能在校验和 PostMessage 之间销毁/复用这个窗口；即使前台变化，目标也不是新前台窗。
fn post_probe(hwnd: HWND, hits: &HitScene, crop: Rect, dpi: DpiScale) -> Result<(std::collections::VecDeque<(u32, usize, isize)>, Vec<Value>)>
{
    let (mut header, mut content, mut background) = (None, None, None);
    // 选择可见目标只作坐标校准；最终事件记录必须在 Windows 消息泵接收后重新计算。
    'scan: for y in (2..dpi.dip_to_px(crop.height)).step_by(5)
    {
        for x in (2..dpi.dip_to_px(crop.width)).step_by(5)
        {
            let Some(h) = hits.hit(crop.x + dpi.px_to_dip(x), crop.y + dpi.px_to_dip(y))
            else
            {
                continue;
            };
            let xy = (x, y);
            match h.region.as_str().as_str()
            {
                "header" if header.is_none() => header = Some((h.id, xy)),
                "content" if content.is_none() && header.as_ref().is_some_and(|(id, _)| id == &h.id) => content = Some(xy),
                "background" if background.is_none() => background = Some(xy),
                _ =>
                {}
            }
            if header.is_some() && content.is_some() && background.is_some()
            {
                break 'scan;
            }
        }
    }
    let pts = [header.ok_or_else(|| fail("裁剪视图无标题命中点"))?.1, content.ok_or_else(|| fail("裁剪视图没有同目标内容点"))?, background.ok_or_else(|| fail("裁剪视图无空白点"))?];
    let mut audit = Vec::new();
    let mut sent = std::collections::VecDeque::new();
    let mut count = 0;
    let mut baseline = POINT::default();
    unsafe { GetCursorPos(&mut baseline) }?;
    let mut post = |message, w, l| -> Result<()> {
        let mut pid = 0;
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        if pid != std::process::id() || unsafe { GetForegroundWindow() } != hwnd || unsafe { GetFocus() } != hwnd
        {
            return Err(fail(format!("第 {} 条投递前前台/焦点/所有者校验失败；已投递 {count} 条", count + 1)));
        }
        let fg_before = unsafe { GetForegroundWindow() };
        let mut cursor_before = POINT::default();
        unsafe { GetCursorPos(&mut cursor_before) }?;
        let focus_before = unsafe { GetFocus() };
        if fg_before != hwnd || focus_before != hwnd || cursor_before != baseline
        {
            return Err(fail(format!("第 {} 条投递前前台、焦点或光标变化，中止", count + 1)));
        }
        unsafe { PostMessageW(Some(hwnd), message, WPARAM(w), LPARAM(l)) }?;
        let fg_after = unsafe { GetForegroundWindow() };
        let mut cursor_after = POINT::default();
        unsafe { GetCursorPos(&mut cursor_after) }?;
        let focus_after = unsafe { GetFocus() };
        if fg_after != hwnd || cursor_before != cursor_after || focus_after != hwnd
        {
            return Err(fail(format!("第 {} 条投递后前台/焦点/光标变化，停止", count + 1)));
        }
        audit.push(json!({"post":count+1,"pid":pid,"fg_before":fg_before.0 as usize,"fg_after":fg_after.0 as usize,"focus_before":focus_before.0 as usize,"focus_after":focus_after.0 as usize,"cursor_before":[cursor_before.x,cursor_before.y],"cursor_after":[cursor_after.x,cursor_after.y]}));
        sent.push_back((message, w, l));
        count += 1;
        Ok(())
    };
    post(WM_MOUSEACTIVATE, hwnd.0 as usize, ((WM_LBUTTONDOWN << 16) | HTCLIENT as u32) as isize)?;
    for (x, y) in pts
    {
        let lp = (((y as u32) << 16) | (x as u32 & 0xffff)) as isize;
        post(WM_MOUSEMOVE, 0, lp)?;
        post(WM_LBUTTONDOWN, 1, lp)?;
        post(WM_LBUTTONUP, 0, lp)?;
    }
    for (m, k) in [(WM_KEYDOWN, 9), (WM_KEYUP, 9), (WM_KEYDOWN, 16), (WM_KEYDOWN, 9), (WM_KEYUP, 9), (WM_KEYUP, 16), (WM_KEYDOWN, 38), (WM_KEYUP, 38), (WM_KEYDOWN, 39), (WM_KEYUP, 39), (WM_KEYDOWN, 40), (WM_KEYUP, 40), (WM_KEYDOWN, 37), (WM_KEYUP, 37), (WM_KEYDOWN, 27)]
    {
        post(m, k, 1)?;
    }
    Ok((sent, audit))
}
/// 测试数据在内存构造，三种外壳均交给生产 scene_blocks 排序、绘制与命中。
fn fixture_scene() -> WorkspaceSnapshot
{
    let bounds = |left, top, width, height| json!({"left":left,"top":top,"width":width,"height":height});
    serde_json::from_value(json!({"schemaVersion":1,"revision":0,"unclassifiedItems":[],
       "fences":[{"id":"fixture-fence","title":"测试围栏","monitorId":"fixture","bounds":bounds(40,80,330,180),"members":[],"layoutMode":"tile","scrollTop":0,"collapsed":false,"lastExpandedHeight":180,"zIndex":1}],
       "components":[{"instanceId":"fixture-clock","componentId":"official.local-clock","monitorId":"fixture","bounds":bounds(420,80,260,180),"stateVersion":1,"state":{}}],
       "folderPortals":[{"id":"fixture-portal","rootPath":"测试门户","monitorId":"fixture","bounds":bounds(420,310,260,160),"zIndex":2,"appearance":{"title":"测试门户","titleMode":"fixed","buttonMode":"hover","collapsed":false,"autoExpand":false}}]}))
    .expect("内置消息链路测试场景必须可解码")
}
pub fn run_live(fixture: bool) -> Result<Value>
{
    let _apt = ComApartment::enter()?;
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    // fixture 模式不打开配置目录，前后指纹由进程外验收器单独核对。
    let (before, s, p) = if fixture
    {
        (None, fixture_scene(), ApplicationPreferences { clock_enabled: true, folder_portal_enabled: true, ..Default::default() })
    }
    else
    {
        let before = layout_fingerprint()?;
        let (s, p) = read_scene()?;
        (Some(before), identity_scene(&s), p)
    };
    let m = crate::platform::windows::enumerate_desktop_monitors().map_err(fail)?.into_iter().find(|m| m.primary).ok_or_else(|| fail("无主屏"))?;
    let dpi = DpiScale::new(m.dpi);
    let work = PixelRect::from_xywh(m.work_x, m.work_y, m.work_width as i32, m.work_height as i32);
    let desktop = HostGeometry::for_work_area(work, dpi);
    // 裁剪右上角原布局，而不是把所有持久矩形重新钳制到小窗口。
    let w = dpi.dip_to_px(900.).min(work.width() * 3 / 4);
    let h = dpi.dip_to_px(560.).min(work.height() * 3 / 4);
    if w <= 0 || h <= 0
    {
        return Err(fail("有效工作区不足"));
    }
    let crop = Rect::new(if fixture { 0. } else { dpi.px_to_dip(work.width() - w) }, 0., dpi.px_to_dip(w), dpi.px_to_dip(h));
    // 自包含模式不读配置定位与插件根（README 的验收边界）；持久布局模式才装配真实插件，失败只降级为空帧。
    let plugins = std::cell::RefCell::new(if fixture { PluginStage::empty() } else { PluginStage::load(&s, &p, None) });
    // 内置内容：自包含模式不读盘；持久模式读真实收集箱/天气，绘制与悬停预览共用。
    let content = if fixture { None } else { super::workspace_scene::config_dir().ok().map(|directory| Content::read(&directory, &s, &p)) };
    let mut scene = Scene { s, p, id: if fixture { "fixture".into() } else { m.id.clone() }, desktop: if fixture { HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, w, h), dpi) } else { desktop }, crop, content, plugins };
    let mut focus = FocusState::default();
    let work_dip = Rect::new(0., 0., dpi.px_to_dip(work.width()), dpi.px_to_dip(work.height())); // 全工作区 DIP，用于预览定位。
    // 收集箱内容：行布局与悬停预览都读这一份（不重复读盘）。
    let content = if fixture { None } else { super::workspace_scene::config_dir().ok().map(|directory| Content::read(&directory, &scene.s, &scene.p)) };
    let mut hover = HoverPreview::new();
    let mut preview: Option<PreviewState> = None;
    let mut scroll_drag: Option<(String, f32)> = None; // 收集箱滚动条拖动：实例 + 抓取偏移。
    let mut hovered_control: Option<(String, String)> = None; // 悬停控件：实例 + 控件 id。
    let mut pressed_control: Option<(String, String)> = None; // 按下控件（松开或翻页后清掉）。
    let mut hits = scene.hits(None);
    if hits.focus_candidates().is_empty()
    {
        return Err(fail("当前主屏裁剪区域无持久对象；不借用其他屏布局"));
    }
    let geometry = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, w, h), dpi);
    let instance = HINSTANCE(unsafe { GetModuleHandleW(None) }?.0);
    let class = w!("DesktopToolsNativeInputLive");
    let wc = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, hInstance: instance, lpszClassName: class, lpfnWndProc: Some(proc), hCursor: unsafe { LoadCursorW(None, IDC_ARROW) }?, ..Default::default() };
    if unsafe { RegisterClassExW(&wc) } == 0
    {
        return Err(Error::from_win32());
    }
    let devices = Devices::new()?;
    let mut painter = Painter::new()?;
    let probe = fixture || std::env::args_os().any(|a| a == "--verify-window-messages");
    let hwnd = unsafe {
        CreateWindowExW(
            WS_EX_APPWINDOW | WS_EX_NOREDIRECTIONBITMAP,
            class,
            if probe
            {
                w!("点击此处开始（或按 F8）· 点击窗口获得焦点 · 300 秒超时")
            }
            else
            {
                w!("Desktop Tools · 局部输入验证（Esc 退出）")
            },
            WS_POPUP,
            work.left + (work.width() - w) / 2,
            work.top + (work.height() - h) / 2,
            w,
            h,
            None,
            None,
            Some(instance),
            None,
        )
    }?;
    let start = Instant::now();
    let mut deadline = start + if probe { Duration::from_secs(300) } else { LIMIT };
    let owned = DemoWindows { hwnds: vec![hwnd] };
    let mut host = SurfaceHost::attach(hwnd, geometry, &devices.composition)?;
    let button = Rect::new(10., 10., (crop.width - 20.).max(0.), 38.);
    let mut paint = |f: Option<&str>, waiting: bool| -> Result<()> {
        let mut frame = scene.frame(f);
        if waiting
        {
            let rect = button;
            frame.push(DrawCommand::FillRoundRect { rect, radius: 3., color: Color(0x14252eff) });
            frame.push(DrawCommand::Caption { rect: Rect::new(rect.x + 8., rect.y + 6., (rect.width - 16.).max(0.), 26.), text: "点击此处开始（或按 F8）· 点击窗口获得焦点 · 300 秒超时".into(), size: 16., weight: 600, color: Color(0xffffffff), align: super::draw::TextAlign::Start });
        }
        let (surface, _) = SurfaceHost::prepare(geometry, &mut painter, &devices, &frame).map_err(Error::from)?;
        host.publish(geometry, surface, &devices)
    };
    paint(None, probe)?;
    let _ = unsafe { SetTimer(Some(hwnd), TIMER_LEAVE, 200, None) }; // 离开检测轮询。
    unsafe {
        let _ = ShowWindow(hwnd, if probe { SW_SHOWNOACTIVATE } else { SW_SHOW });
    }
    let mut origin = POINT::default();
    if !unsafe { ClientToScreen(hwnd, &mut origin) }.as_bool()
    {
        return Err(Error::from_win32());
    }
    let mut rect = RECT::default();
    unsafe { GetClientRect(hwnd, &mut rect) }?;
    if rect.right != w || rect.bottom != h || unsafe { GetDpiForWindow(hwnd) } != m.dpi
    {
        return Err(fail("实际窗口几何与裁剪几何不一致"));
    }
    if probe
    {
        eprintln!("待命 pid={} hwnd={} rect={},{},{},{} start_screen={},{},{},{} timeout=300s until={} start_center_hits_hwnd={}", std::process::id(), hwnd.0 as usize, origin.x, origin.y, w, h, origin.x + dpi.dip_to_px(button.x), origin.y + dpi.dip_to_px(button.y), dpi.dip_to_px(button.width), dpi.dip_to_px(button.height), (chrono::Local::now() + chrono::Duration::seconds(300)).to_rfc3339(), unsafe { WindowFromPoint(POINT { x: origin.x + w / 2, y: origin.y + dpi.dip_to_px(button.y + button.height / 2.) }) } == hwnd);
    }
    let (mut posted, mut audit) = (std::collections::VecDeque::new(), Vec::new());
    let mut activated_at = None;
    let mut events = Vec::new();
    let mut dropped = 0usize;
    let mut rejected = 0usize;
    let mut shift = false;
    let reason = 'pump: loop
    {
        let now = Instant::now();
        if now >= deadline
        {
            break if probe && activated_at.is_none() { "未激活" } else { "timeout" };
        }
        if OVERFLOW.get()
        {
            return Err(fail("消息收件队列溢出"));
        }
        let received = RECEIVED.with_borrow_mut(|q| q.pop_front());
        let Some((msg, from_probe, authorized)) = received
        else
        {
            let mut queued = MSG::default();
            if unsafe { PeekMessageW(&mut queued, None, 0, 0, PM_REMOVE) }.as_bool()
            {
                if queued.message == WM_QUIT || !unsafe { IsWindow(Some(hwnd)) }.as_bool()
                {
                    break "closed";
                }
                let tuple = (queued.message, queued.wParam.0, queued.lParam.0);
                let verified = queued.hwnd == hwnd && posted.front() == Some(&tuple);
                if verified
                {
                    posted.pop_front();
                    DISPATCHED.set(Some(tuple));
                }
                unsafe {
                    DispatchMessageW(&queued);
                }
                DISPATCHED.set(None);
            }
            else
            {
                unsafe {
                    let _ = MsgWaitForMultipleObjectsEx(None, (deadline - now).as_millis().min(1000) as u32, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
                }
            }
            continue;
        };
        let source = if from_probe { "posted" } else { "window" };
        if matches!(msg.message, WM_MOUSEACTIVATE | WM_KILLFOCUS | WM_SETFOCUS | WM_DPICHANGED | WM_DISPLAYCHANGE)
        {
            let before = focus.focused_id().map(str::to_owned);
            if msg.message == WM_KILLFOCUS
            {
                shift = false;
                focus.set(None);
                hits = scene.hits(None);
                // 失焦收掉预览与控件态，避免留下悬停/按下底色或继续拖动（拖动时鼠标已捕获，必须释放）。
                hover.hide();
                if let Some(state) = preview.as_mut()
                {
                    state.hide();
                }
                if let (Some((instance, _)), Some(content)) = (pressed_control.take(), scene.content.as_ref())
                {
                    content.set_pressed(&instance, None);
                }
                if let (Some((instance, _)), Some(content)) = (hovered_control.take(), scene.content.as_ref())
                {
                    content.set_hover(&instance, None);
                }
                scroll_drag = None;
                let _ = unsafe { ReleaseCapture() };
                paint(None, probe && activated_at.is_none())?;
            }
            let name = match msg.message
            {
                WM_MOUSEACTIVATE => "WM_MOUSEACTIVATE",
                WM_KILLFOCUS => "WM_KILLFOCUS",
                WM_SETFOCUS => "WM_SETFOCUS",
                WM_DPICHANGED => "WM_DPICHANGED",
                _ => "WM_DISPLAYCHANGE",
            };
            if events.len() < 8000
            {
                events.push(json!({"seq":events.len()+dropped+1,"source":source,"message":name,"at_foreground_focus":authorized,"before":before,"after":focus.focused_id()}));
            }
            else
            {
                dropped += 1;
            }
            if matches!(msg.message, WM_DPICHANGED | WM_DISPLAYCHANGE)
            {
                break "geometry_changed";
            }
            continue;
        }
        let mouse = matches!(msg.message, WM_MOUSEMOVE | WM_LBUTTONDOWN | WM_LBUTTONUP);
        let key = matches!(msg.message, WM_KEYDOWN | WM_KEYUP);
        if !authorized || unsafe { GetForegroundWindow() } != hwnd || unsafe { GetFocus() } != hwnd
        {
            if from_probe
            {
                return Err(fail("探针投递后失去前台，停止"));
            }
            rejected += 1;
            continue;
        }
        if msg.message == WM_MOUSEWHEEL
        {
            // 滚轮坐标是屏幕坐标；换算到工作区 DIP 后按落点分派：收集箱滚动、天气小时条翻页。
            let mut point = POINT { x: msg.lParam.0 as i16 as i32, y: (msg.lParam.0 >> 16) as i16 as i32 };
            if unsafe { ScreenToClient(hwnd, &mut point) }.as_bool()
            {
                let xy = (crop.x + dpi.px_to_dip(point.x), crop.y + dpi.px_to_dip(point.y));
                if let Some(content) = scene.content.as_ref()
                {
                    for component in scene.s.components.iter()
                    {
                        let Some(area) = super::workspace_scene::component_content_box(&scene.s, &scene.p, &scene.id, scene.desktop, &component.instance_id)
                        else
                        {
                            continue;
                        };
                        if !area.contains(xy.0, xy.1)
                        {
                            continue;
                        }
                        if component.component_id == "official.collect-box"
                        {
                            let area = super::content::collect_bands(area).0; // 只滚列表区。
                            let step = (msg.wParam.0 >> 16) as i16 as f32 / 120.0 * 48.0; // 每格 48 DIP。
                            let max = content.collect_scroll_max(area);
                            let next = (content.collect_scroll(&component.instance_id) - step).clamp(0., max);
                            content.set_collect_scroll(&component.instance_id, next);
                            paint(focus.focused_id(), probe && activated_at.is_none())?;
                            break;
                        }
                        if component.component_id == "official.weather"
                        {
                            // 天气小时条：向下下一页、向上上一页；页码在标题右侧显示。
                            let mode = super::content::weather_mode(area.width, area.height);
                            if matches!(mode, super::content::WeatherMode::Hourly | super::content::WeatherMode::Full)
                            {
                                let delta = (msg.wParam.0 >> 16) as i16;
                                let step = if delta < 0 { 1 } else { -1 };
                                content.step_weather_page(&component.instance_id, area.width, step);
                                paint(focus.focused_id(), probe && activated_at.is_none())?;
                            }
                            break;
                        }
                    }
                }
            }
            events.push(json!({ "seq": events.len() + dropped + 1, "source": source, "message": "WM_MOUSEWHEEL", "time": msg.time, "delta": (msg.wParam.0 >> 16) as i16 }));
            continue;
        }
        let px = msg.lParam.0 as i16 as i32;
        let py = (msg.lParam.0 >> 16) as i16 as i32;
        let click = msg.message == WM_LBUTTONDOWN && button.contains(dpi.px_to_dip(px), dpi.px_to_dip(py));
        let f8 = msg.message == WM_KEYDOWN && msg.wParam.0 == 0x77 && msg.lParam.0 & (1 << 30) == 0 && unsafe { GetKeyState(0x77) } < 0;
        if probe && activated_at.is_none() && !from_probe && (click || f8)
        {
            let mut pid = 0;
            unsafe {
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
            }
            if pid != std::process::id()
            {
                return Err(fail("开始信号的窗口所有者不匹配，0 条投递"));
            }
            if click
            {
                let mut pt = POINT { x: px, y: py };
                if !unsafe { ClientToScreen(hwnd, &mut pt) }.as_bool()
                {
                    return Err(Error::from_win32());
                }
                if unsafe { WindowFromPoint(pt) } != hwnd
                {
                    return Err(fail("开始区实际屏幕命中其他窗口，0 条投递"));
                }
            }
            activated_at = Some(start.elapsed().as_millis() as u64);
            deadline = Instant::now() + LIMIT;
            events.push(json!({"seq":events.len()+dropped+1,"message":if click{"WM_LBUTTONDOWN"}else{"WM_KEYDOWN"},"source":"window","vk":f8.then_some(119),"action":if click{"activate_button"}else{"activate_f8"},"client_px":click.then_some([px,py]),"screen_px":click.then_some([px+origin.x,py+origin.y]),"workspace_dip":click.then_some([crop.x+dpi.px_to_dip(px),crop.y+dpi.px_to_dip(py)]),"hit":click.then_some("standby-start"),"before":focus.focused_id(),"after":focus.focused_id(),"foreground":hwnd.0 as usize,"focus":hwnd.0 as usize,"pid":pid,"standby_posts":0}));
            paint(focus.focused_id(), false)?;
            (posted, audit) = post_probe(hwnd, &hits, crop, dpi)?;
            continue;
        }
        if key && !matches!(msg.wParam.0, 9 | 16 | 27 | 37..=40)
        {
            continue;
        }
        let prior = focus.focused_id().map(str::to_owned);
        let mut client = None;
        let mut screen = None;
        let mut workspace = None;
        let mut hit = None;
        if mouse
        {
            let x = msg.lParam.0 as i16 as i32;
            let y = (msg.lParam.0 >> 16) as i16 as i32;
            let mut pt = POINT { x, y };
            if !unsafe { ClientToScreen(hwnd, &mut pt) }.as_bool()
            {
                return Err(Error::from_win32());
            }
            client = Some([x, y]);
            screen = Some([pt.x, pt.y]);
            let xy = [crop.x + dpi.px_to_dip(x), crop.y + dpi.px_to_dip(y)];
            workspace = Some(xy);
            if x >= 0 && y >= 0 && x < w && y < h
            {
                hit = hits.hit(xy[0], xy[1]);
            }
        }

        if msg.message == WM_MOUSEMOVE && scroll_drag.is_none()
        {
            if let (Some(point), Some(content)) = (workspace, scene.content.as_ref())
            {
                let next = control_at(&scene, content, (point[0], point[1]));
                let changed = match (&hovered_control, &next)
                {
                    (Some((instance, control)), Some((next_instance, next_control))) => instance != next_instance || control != next_control,
                    (Some(_), None) | (None, Some(_)) => true,
                    (None, None) => false,
                };
                if changed
                {
                    if let Some((instance, _)) = hovered_control.take()
                    {
                        content.set_hover(&instance, None);
                    }
                    if let Some((instance, control)) = &next
                    {
                        content.set_hover(instance, Some(control));
                    }
                    hovered_control = next;
                    paint(focus.focused_id(), probe && activated_at.is_none())?;
                }
            }
        }
        if msg.message == WM_LBUTTONUP
        {
            // 与页面一致：按下与松开在同一控件上才触发；翻页按钮在松开时生效。
            if let (Some(point), Some(content), Some((pressed_instance, pressed_control))) = (workspace, scene.content.as_ref(), pressed_control.as_ref())
            {
                let over = control_at(&scene, content, (point[0], point[1]));
                let step = release_step(Some((pressed_instance.as_str(), pressed_control.as_str())), over.as_ref().map(|(instance, control)| (instance.as_str(), control.as_str())));
                if let Some(step) = step
                {
                    if let Some(component) = scene.s.components.iter().find(|component| component.instance_id == *pressed_instance)
                    {
                        if let Some(area) = super::workspace_scene::component_content_box(&scene.s, &scene.p, &scene.id, scene.desktop, &component.instance_id)
                        {
                            content.step_weather_page(&component.instance_id, area.width, step);
                            hits = scene.hits(focus.focused_id());
                            paint(focus.focused_id(), probe && activated_at.is_none())?;
                        }
                    }
                }
            }
            scroll_drag = None; // 松开左键结束拖动。
            if let (Some((instance, _)), Some(content)) = (pressed_control.take(), scene.content.as_ref())
            {
                content.set_pressed(&instance, None);
                paint(focus.focused_id(), probe && activated_at.is_none())?;
            }
            let _ = unsafe { ReleaseCapture() };
        }
        if msg.message == WM_MOUSEMOVE
        {
            if let (Some((instance, grab)), Some(point), Some(content)) = (scroll_drag.as_ref(), workspace, scene.content.as_ref())
            {
                if msg.wParam.0 & 0x0001 != 0
                {
                    // 左键仍按下：指针位置 → 滚动偏移（与滑块几何同一换算）。
                    for component in scene.s.components.iter().filter(|component| component.instance_id == *instance)
                    {
                        let Some(area) = super::workspace_scene::component_content_box(&scene.s, &scene.p, &scene.id, scene.desktop, &component.instance_id)
                        else
                        {
                            continue;
                        };
                        let area = super::content::collect_bands(area).0;
                        let max = content.collect_scroll_max(area);
                        content.set_collect_scroll(instance, super::content::collect_scroll_from_pointer(area, max, point[1], *grab));
                        paint(focus.focused_id(), probe && activated_at.is_none())?;
                    }
                }
            }
        }

        if msg.message == WM_TIMER
        {
            // 时钟每秒重算一次：文本变化才重绘（与页面的秒级刷新一致）。
            if let Some(content) = scene.content.as_ref()
            {
                if content.update_clock(&scene.p)
                {
                    paint(focus.focused_id(), probe && activated_at.is_none())?;
                }
            }
            // 这个 windows 绑定没有 TrackMouseEvent：用 200ms 定时器轮询指针是否还在窗口内。
            if let Some(state) = preview.as_mut()
            {
                if state.idle_expired()
                {
                    // 空闲 60 秒销毁预览窗（不改变悬停内容：再停留会重新计时显示）。
                    state.hide();
                    paint(focus.focused_id(), probe && activated_at.is_none())?;
                }
            }
            if scroll_drag.is_none() && (hovered_control.is_some() || preview.is_some())
            {
                let mut cursor = POINT::default();
                let over_main = unsafe { GetCursorPos(&mut cursor) }.is_ok() && (unsafe { WindowFromPoint(cursor) }) == hwnd;
                // 指针停在预览窗上也算没离开：预览是独立窗口，主窗口收不到它的移动消息。
                let over_preview = preview.as_ref().map(|state| state.is_over_cursor()).unwrap_or(false);
                let inside = over_main || over_preview;
                if !inside
                {
                    hover.hide();
                    if let Some(state) = preview.as_mut()
                    {
                        state.hide();
                    }
                    if let (Some((instance, _)), Some(content)) = (hovered_control.take(), scene.content.as_ref())
                    {
                        content.set_hover(&instance, None);
                        paint(focus.focused_id(), probe && activated_at.is_none())?;
                    }
                }
            }
            continue;
        }
        // 悬停预览：指针停在收集箱某一条上满 500ms，显示该条的预览；行几何与绘制同源。
        let mut hover_row = None; // 本次鼠标位置命中的收集项下标。
        let mut hover_target = None; // 计时状态机的目标标识（实例 + 行号）。
        if let (Some(content), Some(point)) = (scene.content.as_ref(), workspace.as_ref())
        {
            let collect_instance = hit
                .as_ref()
                .filter(|hit| hit.kind == TargetKind::Component)
                .and_then(|hit| scene.s.components.iter().find(|component| component.instance_id == hit.id))
                .filter(|component| component.component_id == "official.collect-box");
            if let Some(component) = collect_instance
            {
                if let Some(area) = super::workspace_scene::component_content_box(&scene.s, &scene.p, &scene.id, scene.desktop, &component.instance_id)
                {
                    let (list, _, _) = super::content::collect_bands(area); // 行只在列表区里。
                    hover_row = content.collect_row_at(list, &component.instance_id, (point[0], point[1]));
                }
                hover_target = hover_row.map(|index| format!("collect:{index}"));
            }
        }
        if content.is_some()
        {
            let target = hover_target.as_deref();
            match hover.update(target, msg.time as u64)
            {
                HoverAction::Show =>
                {
                    if let (Some(point), Some(content), Some(index)) = (workspace, scene.content.as_ref(), hover_row)
                    {
                        if preview.is_none()
                        {
                            preview = PreviewState::new(&scene.p).ok();
                        }
                        if let Some(state) = preview.as_mut()
                        {
                            let card = match content.collect_preview(index)
                            {
                                Some(CollectSource::Markdown(text)) => Some(PreviewContent::Markdown(text.clone())),
                                Some(CollectSource::Image(path)) => Some(PreviewContent::Image(path.clone())),
                                None => None,
                            };
                            if let Some(card) = card
                            {
                                if let Err(error) = state.show(&card, work_dip, (point[0], point[1]), dpi, (work.left, work.top))
                                {
                                    events.push(json!({ "seq": events.len() + dropped + 1, "source": "preview", "action": "error", "message": error.message() }));
                                }
                            }
                        }
                    }
                }
                HoverAction::Hide =>
                {
                    if let Some(state) = preview.as_mut()
                    {
                        state.hide();
                    }
                }
                HoverAction::Keep =>
                {}
            }
        }
        let vk = msg.wParam.0;
        let pressed = msg.message == WM_KEYDOWN;
        if key && vk == 0x10
        {
            shift = pressed;
        }
        let action = if msg.message == WM_LBUTTONDOWN
        {
            Some(FocusAction::Click)
        }
        else if pressed
        {
            match vk
            {
                9 => Some(
                    if shift || unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0
                    {
                        FocusAction::Previous
                    }
                    else
                    {
                        FocusAction::Next
                    },
                ),
                37 => Some(FocusAction::Left),
                38 => Some(FocusAction::Up),
                39 => Some(FocusAction::Right),
                40 => Some(FocusAction::Down),
                _ => None,
            }
        }
        else
        {
            None
        };
        if let Some(a) = action
        {
            if focus.apply(a, &hits, hit.as_ref()).is_some()
            {
                hits = scene.hits(focus.focused_id());
                paint(focus.focused_id(), probe && activated_at.is_none())?;
            }
        }
        if msg.message == WM_LBUTTONDOWN
        {
            // 单击任意位置先收起预览（与页面「点击关闭预览」一致）。
            hover.hide();
            if let Some(state) = preview.as_mut()
            {
                state.hide();
            }
            // 记录按下控件（按钮的按下底色），滚动条拖动另走下面的抓取逻辑。
            if let (Some(point), Some(content)) = (workspace, scene.content.as_ref())
            {
                if let Some((instance, control)) = control_at(&scene, content, (point[0], point[1]))
                {
                    content.set_pressed(&instance, Some(&control));
                    pressed_control = Some((instance, control));
                }
            }
            // 收集箱滚动条：点在滑块上开始拖动；点在轨道上直接跳到该位置并继续拖动。
            if let (Some(point), Some(content)) = (workspace, scene.content.as_ref())
            {
                for component in scene.s.components.iter().filter(|component| component.component_id == "official.collect-box")
                {
                    let Some(area) = super::workspace_scene::component_content_box(&scene.s, &scene.p, &scene.id, scene.desktop, &component.instance_id)
                    else
                    {
                        continue;
                    };
                    if !area.contains(point[0], point[1])
                    {
                        continue;
                    }
                    let area = super::content::collect_bands(area).0; // 滚动条只在列表区。
                    if let Some((track, thumb)) = content.collect_scrollbar(area, &component.instance_id)
                    {
                        if thumb.contains(point[0], point[1])
                        {
                            scroll_drag = Some((component.instance_id.clone(), point[1] - thumb.y));
                            let _ = unsafe { SetCapture(hwnd) }; // 拖出窗口也继续收到移动/松开。
                        }
                        else if track.contains(point[0], point[1])
                        {
                            let grab = thumb.height / 2.;
                            let max = content.collect_scroll_max(area);
                            content.set_collect_scroll(&component.instance_id, super::content::collect_scroll_from_pointer(area, max, point[1], grab));
                            scroll_drag = Some((component.instance_id.clone(), grab));
                            let _ = unsafe { SetCapture(hwnd) };
                            paint(focus.focused_id(), probe && activated_at.is_none())?;
                        }
                    }
                    break;
                }
            }
        }
        let mut plugin_action = None; // 本次点击落到插件声明动作区时回传的动作指针。
        if msg.message == WM_LBUTTONDOWN
        {
            if let Some(hit_entry) = hit.as_ref()
            {
                // 命中场景已按几何解析出动作区：这里只把动作标识交回插件并重绘。
                if let HitRegion::Action(declared) = &hit_entry.region
                {
                    if scene.plugins.borrow_mut().dispatch_persist(&hit_entry.id, declared)
                    {
                        plugin_action = Some(declared.clone());
                        hits = scene.hits(focus.focused_id());
                        paint(focus.focused_id(), probe && activated_at.is_none())?;
                    }
                }
            }
        }
        let name = match msg.message
        {
            WM_MOUSEMOVE => "WM_MOUSEMOVE",
            WM_LBUTTONDOWN => "WM_LBUTTONDOWN",
            WM_LBUTTONUP => "WM_LBUTTONUP",
            WM_KEYDOWN => "WM_KEYDOWN",
            _ => "WM_KEYUP",
        };
        let entry = json!({"seq":events.len()+dropped+1,"source":source,"message":name,"vk":key.then_some(vk),"time":msg.time,"screen_px":screen,"client_px":client,"workspace_dip":workspace,"hit":hit.map(|h|json!({"id":h.id,"region":h.region.as_str()})),"action":action.map(|a|a.as_str()),"plugin_action":plugin_action,"before":prior,"after":focus.focused_id()});
        if events.len() < 8000
        {
            events.push(entry);
        }
        else
        {
            dropped += 1;
        }
        if pressed && vk == 27
        {
            hover.hide();
            if let Some(state) = preview.as_mut()
            {
                state.hide();
            }
            break 'pump "esc";
        }
    };
    let _ = unsafe { KillTimer(Some(hwnd), TIMER_LEAVE) };
    drop(host);
    drop(owned);
    let after = if fixture { None } else { Some(layout_fingerprint()?) };
    if after != before || unsafe { IsWindow(Some(hwnd)) }.as_bool()
    {
        return Err(fail("指纹变化或窗口残留"));
    }
    Ok(json!({"activated":activated_at.is_some(),"standby_ms":activated_at.unwrap_or(start.elapsed().as_millis() as u64),"standby_posts":0,"posted_checks":audit,"posted_remaining":posted.len(),"pid":std::process::id(),"hwnd":hwnd.0 as usize,"scene_kind":if fixture{"self_contained"}else{"persisted"},"monitor":m.id,"dpi":m.dpi,"client_screen_origin_px":[origin.x,origin.y],"size_px":[w,h],"crop_workspace_dip":crop,"exit_reason":reason,"rejected_not_foreground":rejected,"events":events,"omitted":dropped,"fingerprint_before":before,"fingerprint_after":after,"residual":false}))
}

#[cfg(test)]
mod tests
{
    use super::super::input::TargetKind;
    use super::*;
    /// 松开左键只在按下与松开同一实例的同一控件上触发；翻页按钮给步长，滚动条不重复触发。
    /// 预览空闲销毁：差 1 秒不过期，满 60 秒过期。
    #[test]
    fn preview_idle_expires_after_sixty_seconds()
    {
        let shown = Instant::now();
        assert!(!preview_idle_expired(shown, shown + Duration::from_secs(59)));
        assert!(preview_idle_expired(shown, shown + Duration::from_secs(60)));
    }

    #[test]
    fn release_triggers_only_when_press_and_release_share_the_control()
    {
        assert_eq!(release_step(Some(("w", "page-next")), Some(("w", "page-next"))), Some(1));
        assert_eq!(release_step(Some(("w", "page-prev")), Some(("w", "page-prev"))), Some(-1));
        assert_eq!(release_step(Some(("w", "page-next")), Some(("w", "page-prev"))), None, "松开时已在另一个按钮上");
        assert_eq!(release_step(Some(("w", "page-next")), Some(("c", "page-next"))), None, "换了实例");
        assert_eq!(release_step(Some(("c", "scrollbar")), Some(("c", "scrollbar"))), None, "滚动条按下即拖动，松开不重复触发");
        assert_eq!(release_step(None, Some(("w", "page-next"))), None, "没按下过");
    }

    #[test]
    fn fixture_routes_three_production_blocks()
    {
        let g = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, 900, 560), DpiScale::new(96));
        let scene = Scene { plugins: std::cell::RefCell::new(PluginStage::empty()), content: None, s: fixture_scene(), p: ApplicationPreferences { clock_enabled: true, folder_portal_enabled: true, ..Default::default() }, id: "fixture".into(), desktop: g, crop: Rect::new(0., 0., 900., 560.) };
        let h = scene.hits(None);
        assert_eq!(h.focus_candidates().len(), 3);
        for (x, y, id, region) in [(42., 82., "fixture-fence", "header"), (42., 120., "fixture-fence", "content"), (2., 2., "workspace-background", "background")]
        {
            let hit = h.hit(x, y).unwrap();
            assert_eq!((hit.id.as_str(), hit.region.as_str().as_str()), (id, region));
        }
        assert!(!scene.frame(None).is_empty());
    }
    #[test]
    fn crop_preserves_workspace_origin_and_removes_offscreen_keyboard_targets()
    {
        let entry = |id, x| HitEntry::new(id, TargetKind::Fence, Rect::new(x, 20., 60., 70.), 28., vec![], 50, 0, None);
        let crop = Rect::new(100., 0., 200., 120.);
        let scene = clipped(vec![entry("outside", 0.), entry("partial", 75.)], crop, None);
        assert_eq!(scene.reading_order(), ["partial"]);
        assert!(scene.hit(99., 25.).is_none());
        assert_eq!(scene.hit(100., 25.).unwrap().region.as_str(), "header");
        assert_eq!(scene.hit(100., 51.).unwrap().region.as_str(), "content");
    }
}

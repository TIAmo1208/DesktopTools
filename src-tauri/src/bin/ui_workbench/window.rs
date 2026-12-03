//! Win32 控件和消息循环；渲染只在输入变化时执行，遮挡重绘复用上一帧。
use super::scene::{COMPONENTS, Image, OVERLAYS, SCALES, Scene, THEMES, env_path, states};
use std::{
    cell::{Cell, RefCell},
    fs,
    mem::size_of,
};
use windows::{
    Win32::{
        Foundation::*,
        Graphics::Gdi::*,
        System::{Com::*, LibraryLoader::GetModuleHandleW},
        UI::{
            Controls::{ICC_BAR_CLASSES, INITCOMMONCONTROLSEX, InitCommonControlsEx, TBM_SETPOS, TBM_SETRANGE, TBS_NOTICKS},
            WindowsAndMessaging::*,
        },
    },
    core::{Error, HSTRING, PCWSTR, Result, w},
};

// commctrl.h 的 TBM_GETPOS 即 WM_USER；当前 windows 元数据未生成这个别名。
const TBM_GETPOS: u32 = WM_USER;
const PANEL: i32 = 268;
const FRAME_TIMER: usize = 1;
const STATUS_TIMER: usize = 2;
const COMPONENT: i32 = 100;
const STATE: i32 = 101;
const THEME: i32 = 102;
const SCALE: i32 = 103;
const ACCENT: i32 = 104;
const TITLE: i32 = 105;
const MASK: i32 = 110;
const STATUS: i32 = 120;

struct Workbench
{
    scene: Scene,
    frame: std::result::Result<Image, String>,
    status: String,
    component: HWND,
    state: HWND,
    theme: HWND,
    scale: HWND,
    accent: HWND,
    title: HWND,
    width: HWND,
    height: HWND,
    checks: Vec<HWND>,
    size_label: HWND,
    diff: HWND,
    save_error: String,
    self_test: bool,
    painted: bool,
}
thread_local! {
    static APP: RefCell<Option<Workbench>> = const { RefCell::new(None) };
    static FRAME_PENDING: Cell<bool> = const { Cell::new(false) };
}

fn send(hwnd: HWND, message: u32, w: usize, l: isize) -> isize { unsafe { SendMessageW(hwnd, message, Some(WPARAM(w)), Some(LPARAM(l))).0 } }
fn text(hwnd: HWND) -> String
{
    let mut buffer = vec![0; unsafe { GetWindowTextLengthW(hwnd) }.max(0) as usize + 1];
    let len = unsafe { GetWindowTextW(hwnd, &mut buffer) };
    String::from_utf16_lossy(&buffer[..len as usize])
}
fn set_text(hwnd: HWND, text: &str) { let _ = unsafe { SetWindowTextW(hwnd, &HSTRING::from(text)) }; }
fn choose(hwnd: HWND, options: &[&str], index: usize)
{
    send(hwnd, CB_RESETCONTENT, 0, 0);
    for option in options
    {
        let s = HSTRING::from(*option);
        send(hwnd, CB_ADDSTRING, 0, s.as_ptr() as isize);
    }
    send(hwnd, CB_SETCURSEL, index, 0);
}
fn index(hwnd: HWND) -> usize { send(hwnd, CB_GETCURSEL, 0, 0).max(0) as usize }

impl Workbench
{
    fn create(hwnd: HWND, instance: HINSTANCE, self_test: bool) -> Result<Self>
    {
        let scene = if self_test { Scene::default() } else { Scene::load() };
        let child = |class: PCWSTR, caption: &str, extra: WINDOW_STYLE, id: i32, x: i32, y: i32, width: i32, height: i32| -> Result<HWND> {
            let control = unsafe { CreateWindowExW(WINDOW_EX_STYLE::default(), class, &HSTRING::from(caption), WS_CHILD | WS_VISIBLE | extra, x, y, width, height, Some(hwnd), Some(HMENU(id as usize as *mut _)), Some(instance), None)? };
            send(control, WM_SETFONT, unsafe { GetStockObject(DEFAULT_GUI_FONT) }.0 as usize, 1);
            Ok(control)
        };
        let label = |caption: &str, x, y, width| child(w!("STATIC"), caption, WINDOW_STYLE::default(), 0, x, y, width, 20);
        label("组件", 16, 15, 96)?;
        let component = child(w!("LISTBOX"), "组件", WS_TABSTOP | WS_BORDER | WINDOW_STYLE(LBS_NOTIFY as u32), COMPONENT, 16, 38, 96, 134)?;
        for (_, name) in COMPONENTS
        {
            let s = HSTRING::from(name);
            send(component, LB_ADDSTRING, 0, s.as_ptr() as isize);
        }
        send(component, LB_SETCURSEL, COMPONENTS.iter().position(|p| p.0 == scene.component).unwrap_or(0), 0);
        label("场景参数", 124, 15, 128)?;
        let combo = |caption, id, y| -> Result<HWND> {
            label(caption, 124, y + 3, 36)?;
            child(w!("COMBOBOX"), "", WS_TABSTOP | WS_VSCROLL | WINDOW_STYLE(CBS_DROPDOWNLIST as u32), id, 162, y, 90, 200)
        };
        let state = combo("状态", STATE, 40)?;
        let options = states(&scene.component);
        choose(state, &options, options.iter().position(|s| *s == scene.state).unwrap_or(0));
        let theme = combo("主题", THEME, 85)?;
        choose(theme, &["深色", "浅色"], THEMES.iter().position(|s| *s == scene.theme).unwrap_or(0));
        let scale = combo("DPI", SCALE, 130)?;
        let scale_labels = SCALES.map(|s| format!("{:.0}%", s * 100.));
        choose(scale, &scale_labels.each_ref().map(|s| s.as_str()), SCALES.iter().position(|s| *s == scene.dpi).unwrap_or(0));
        label("强调色（#RRGGBB，留空使用夹具默认）", 16, 182, 244)?;
        let edit_style = WS_TABSTOP | WS_BORDER | WINDOW_STYLE(ES_AUTOHSCROLL as u32);
        let accent = child(w!("EDIT"), &scene.accent, edit_style, ACCENT, 16, 204, 236, 24)?;
        label("假数据文本（留空使用样本）", 16, 240, 236)?;
        let title = child(w!("EDIT"), &scene.title, edit_style, TITLE, 16, 262, 236, 24)?;
        let size_label = label("", 16, 306, 236)?;
        let slider = |caption, y, max, pos: u32| -> Result<HWND> {
            label(caption, 16, y + 2, 34)?;
            let slider = child(w!("msctls_trackbar32"), caption, WS_TABSTOP | WINDOW_STYLE(TBS_NOTICKS), 0, 53, y, 199, 24)?;
            send(slider, TBM_SETRANGE, 1, (max << 16) | 1isize);
            send(slider, TBM_SETPOS, 1, pos as isize);
            Ok(slider)
        };
        let width = slider("宽", 333, 1920isize, scene.width)?;
        let height = slider("高", 364, 1080isize, scene.height)?;
        label("诊断叠层", 16, 411, 236)?;
        let mut checks = Vec::new();
        for (i, caption) in OVERLAYS.iter().enumerate()
        {
            let check = child(w!("BUTTON"), caption, WS_TABSTOP | WINDOW_STYLE(BS_AUTOCHECKBOX as u32), MASK + i as i32, 16 + (i % 2) as i32 * 115, 434 + (i / 2) as i32 * 28, 123, 24)?;
            send(check, BM_SETCHECK, ((scene.overlays >> i) & 1) as usize, 0);
            checks.push(check);
        }
        let diff = child(w!("EDIT"), "", WS_TABSTOP | WS_VSCROLL | WS_BORDER | WINDOW_STYLE((ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32), STATUS, PANEL, 0, 1, 1)?;
        let _ = unsafe { ShowWindow(diff, SW_HIDE) };
        let mut out = Self { frame: scene.image(), scene, component, state, theme, scale, accent, title, width, height, checks, size_label, diff, status: String::new(), save_error: String::new(), self_test, painted: false };
        out.update_size();
        out.status(hwnd);
        Ok(out)
    }
    fn update_size(&self) { set_text(self.size_label, &format!("画布尺寸：{} × {} DIP", self.scene.width, self.scene.height)); }
    fn capture(&mut self) -> bool
    {
        let mut next = self.scene.clone();
        let Some(&(component, _)) = COMPONENTS.get(send(self.component, LB_GETCURSEL, 0, 0) as usize)
        else
        {
            return false;
        };
        next.component = component.into();
        let options = states(&next.component);
        if next.component != self.scene.component
        {
            choose(self.state, &options, 0);
        }
        next.state = options.get(index(self.state)).copied().unwrap_or_default().into();
        next.theme = THEMES[index(self.theme)].into();
        next.dpi = SCALES[index(self.scale)];
        next.accent = text(self.accent);
        next.title = text(self.title);
        next.width = send(self.width, TBM_GETPOS, 0, 0) as u32;
        next.height = send(self.height, TBM_GETPOS, 0, 0) as u32;
        next.overlays = self.checks.iter().enumerate().fold(0, |mask, (i, &h)| mask | (u8::from(send(h, BM_GETCHECK, 0, 0) == 1) << i));
        if next == self.scene
        {
            return false;
        }
        if !self.self_test
        {
            self.save_error = next.save().err().unwrap_or_default();
        }
        self.scene = next;
        self.update_size();
        true
    }
    fn render(&mut self, hwnd: HWND)
    {
        self.painted = false;
        self.frame = self.scene.image();
        let _ = unsafe { InvalidateRect(Some(hwnd), None, true) };
    }
    fn status(&mut self, hwnd: HWND)
    {
        let status = env_path("DESKTOP_WORKBENCH_STATUS_FILE").and_then(|p| fs::read_to_string(p).ok()).unwrap_or_default();
        let status = status.trim_start_matches('\u{feff}').trim();
        if status == self.status
        {
            return;
        }
        self.status = status.into();
        if !status.is_empty()
        {
            set_text(self.diff, &format!("结构差异\r\n{}", status.replace("\r\n", "\n").replace('\n', "\r\n")));
        }
        self.layout(hwnd);
        let _ = unsafe { ShowWindow(self.diff, if status.is_empty() { SW_HIDE } else { SW_SHOWNA }) };
        let _ = unsafe { InvalidateRect(Some(hwnd), None, true) };
    }
    fn layout(&self, hwnd: HWND)
    {
        let mut area = RECT::default();
        let _ = unsafe { GetClientRect(hwnd, &mut area) };
        let _ = unsafe { MoveWindow(self.diff, PANEL + 16, area.bottom - 128, (area.right - PANEL - 32).max(1), 112, false) };
    }
    fn paint(&mut self, dc: HDC, mut area: RECT)
    {
        area.left = PANEL + 16;
        area.right -= 16;
        area.top = 16;
        area.bottom -= if self.status.is_empty() { 16 } else { 144 };
        unsafe {
            SelectObject(dc, GetStockObject(DEFAULT_GUI_FONT));
            SetBkMode(dc, TRANSPARENT);
        }
        let line = |value: &str, mut bounds: RECT| {
            let mut chars: Vec<u16> = value.encode_utf16().collect();
            unsafe { DrawTextW(dc, &mut chars, &mut bounds, DT_LEFT | DT_WORDBREAK | DT_NOPREFIX) };
        };
        match &self.frame
        {
            Ok(image) =>
            {
                line(&format!("原生预览   /   {} × {} px   {}", image.width, image.height, self.save_error), area);
                area.top += 36;
                let scale = ((area.right - area.left) as f64 / image.width as f64).min((area.bottom - area.top) as f64 / image.height as f64).min(1.);
                if scale <= 0.
                {
                    return;
                }
                let w = (image.width as f64 * scale).round().max(1.) as i32;
                let h = (image.height as f64 * scale).round().max(1.) as i32;
                let mut bitmap = BITMAPINFO::default();
                bitmap.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: image.width, biHeight: -image.height, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() };
                let rows = unsafe { StretchDIBits(dc, area.left + (area.right - area.left - w) / 2, area.top + (area.bottom - area.top - h) / 2, w, h, 0, 0, image.width, image.height, Some(image.bytes.as_ptr().cast()), &bitmap, DIB_RGB_COLORS, SRCCOPY) };
                self.painted = rows != 0 && rows != -1;
            }
            Err(error) => line(&format!("预览失败\n{error}\n{}", self.save_error), area),
        }
    }
}

// Win32 创建、移动、重绘子控件时可能同步重入窗口过程；不要持有指向其状态的裸可变引用。
fn with_app(f: impl FnOnce(&mut Workbench))
{
    APP.with(|slot| {
        if let Ok(mut app) = slot.try_borrow_mut()
        {
            if let Some(workbench) = app.as_mut()
            {
                f(workbench);
            }
        }
    });
}
unsafe extern "system" fn proc(hwnd: HWND, message: u32, wp: WPARAM, lp: LPARAM) -> LRESULT
{
    unsafe {
        match message
        {
            WM_GETMINMAXINFO =>
            {
                let limits = &mut *(lp.0 as *mut MINMAXINFO);
                limits.ptMinTrackSize = POINT { x: 650, y: 580 };
                LRESULT(0)
            }
            WM_COMMAND | WM_HSCROLL =>
            {
                let id = (wp.0 & 0xffff) as i32;
                let event = (wp.0 >> 16) as u32;
                if message == WM_HSCROLL || (id == COMPONENT && event == LBN_SELCHANGE) || ((STATE..=SCALE).contains(&id) && event == CBN_SELCHANGE) || ((ACCENT..=TITLE).contains(&id) && event == EN_CHANGE) || ((MASK..MASK + 5).contains(&id) && event == BN_CLICKED)
                {
                    with_app(|app| {
                        if app.capture() && !FRAME_PENDING.replace(true)
                        {
                            SetTimer(Some(hwnd), FRAME_TIMER, 30, None);
                        }
                    });
                }
                LRESULT(0)
            }
            WM_TIMER if wp.0 == FRAME_TIMER =>
            {
                let _ = KillTimer(Some(hwnd), FRAME_TIMER);
                FRAME_PENDING.set(false);
                with_app(|app| app.render(hwnd));
                LRESULT(0)
            }
            WM_TIMER if wp.0 == STATUS_TIMER =>
            {
                with_app(|app| app.status(hwnd));
                LRESULT(0)
            }
            WM_SIZE =>
            {
                with_app(|app| app.layout(hwnd));
                let _ = InvalidateRect(Some(hwnd), None, true);
                LRESULT(0)
            }
            WM_PAINT =>
            {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(hwnd, &mut ps);
                let mut area = RECT::default();
                let _ = GetClientRect(hwnd, &mut area);
                with_app(|app| app.paint(dc, area));
                let _ = EndPaint(hwnd, &ps);
                LRESULT(0)
            }
            WM_DESTROY =>
            {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(hwnd, message, wp, lp),
        }
    }
}

/// 非 CI 入口：走真实控件通知、相同渲染回调与 WM_PAINT，并核对叠层开关改变像素。
fn exercise(hwnd: HWND) -> Result<()>
{
    let list = unsafe { GetDlgItem(Some(hwnd), COMPONENT)? };
    // 使用天气的完整宽场景，让五个叠层都有可见目标。
    with_app(|app| {
        send(app.width, TBM_SETPOS, 1, 454);
        send(app.height, TBM_SETPOS, 1, 372);
    });
    if send(list, LB_GETCOUNT, 0, 0) != COMPONENTS.len() as isize || send(list, LB_SETCURSEL, 2, 0) != 2
    {
        return Err(Error::new(E_FAIL, "自检：组件列表或列表选择失败"));
    }
    send(hwnd, WM_COMMAND, COMPONENT as usize | ((LBN_SELCHANGE as usize) << 16), list.0 as isize);
    let snapshot = |mask| -> Result<Vec<u8>> {
        send(hwnd, WM_TIMER, FRAME_TIMER, 0);
        unsafe {
            UpdateWindow(hwnd).ok()?;
        }
        APP.with(|slot| {
            let app = slot.borrow();
            let app = app.as_ref().ok_or_else(|| Error::new(E_FAIL, "没有工作台窗口状态"))?;
            let image = app.frame.as_ref().map_err(|s| Error::new(E_FAIL, s))?;
            if !app.painted || app.scene.component != "weather" || app.scene.overlays != mask || image.bytes.len() != image.width as usize * image.height as usize * 4
            {
                return Err(Error::new(E_FAIL, "自检：组件、叠层、帧长度或 GDI 重绘不符"));
            }
            Ok(image.bytes.clone())
        })
    };
    let before = snapshot(0)?;
    for (i, name) in OVERLAYS.iter().enumerate()
    {
        let check = unsafe { GetDlgItem(Some(hwnd), MASK + i as i32)? };
        send(check, BM_CLICK, 0, 0);
        if before == snapshot(1 << i)?
        {
            return Err(Error::new(E_FAIL, format!("自检：开启{name}后像素未改变")));
        }
        send(check, BM_CLICK, 0, 0);
        if before != snapshot(0)?
        {
            return Err(Error::new(E_FAIL, format!("自检：关闭{name}后像素未恢复")));
        }
    }
    Ok(())
}

pub fn run(self_test: bool) -> Result<()>
{
    unsafe {
        CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        let result = run_window(self_test);
        CoUninitialize();
        result
    }
}
unsafe fn run_window(self_test: bool) -> Result<()>
{
    unsafe {
        InitCommonControlsEx(&INITCOMMONCONTROLSEX { dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32, dwICC: ICC_BAR_CLASSES }).ok()?;
        let instance: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = w!("DesktopTools.NativeUiWorkbench");
        let wc = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: instance, lpszClassName: class, hCursor: LoadCursorW(None, IDC_ARROW)?, hbrBackground: GetSysColorBrush(COLOR_BTNFACE), ..Default::default() };
        if RegisterClassW(&wc) == 0
        {
            return Err(Error::from_win32());
        }
        let hwnd = CreateWindowExW(WINDOW_EX_STYLE::default(), class, w!("Desktop Tools · 原生开发工作台"), WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN, CW_USEDEFAULT, CW_USEDEFAULT, 1040, 670, None, None, Some(instance), None)?;
        let app = Workbench::create(hwnd, instance, self_test)?;
        APP.with(|slot| slot.replace(Some(app)));
        if env_path("DESKTOP_WORKBENCH_STATUS_FILE").is_some()
        {
            SetTimer(Some(hwnd), STATUS_TIMER, 500, None);
        }
        let _ = ShowWindow(hwnd, SW_SHOW);
        if self_test
        {
            let checked = exercise(hwnd);
            DestroyWindow(hwnd)?;
            APP.with(|slot| slot.replace(None));
            return checked;
        }
        let mut msg = MSG::default();
        loop
        {
            match GetMessageW(&mut msg, None, 0, 0).0
            {
                -1 => return Err(Error::from_win32()),
                0 => break,
                _ =>
                {}
            }
            if !IsDialogMessageW(hwnd, &msg).as_bool()
            {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        APP.with(|slot| slot.replace(None));
        Ok(())
    }
}

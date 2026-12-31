//! 围栏标题、桌面项目与门户项目重命名：用户显式动作打开的**临时可激活**原生编辑窗。
//!
//! 只有重命名这一个动作会抢焦点（围栏菜单首项、标题双击、F2；桌面项目与门户行经系统 Shell 菜单的 rename 动词进入）；悬停、菜单与其它瞬态弹层
//! 仍使用不激活的置顶窗口（ADR-0040 / ADR-0053）。窗口是 `WS_POPUP + WS_EX_TOOLWINDOW | WS_EX_TOPMOST`，
//! 内嵌系统 `EDIT`：中文输入法组合由系统处理，窗口过程只把「提交 / 取消 / 失焦」交回常驻队列，
//! 提交仍走既有的 `WorkspaceCommand::RenameFence`，这里不保存标题事实。
//!
//! 旧界面语义：普通 Enter 提交、Esc 取消、失焦提交一次；输入法组合中的 Enter/Esc 交给输入法，
//! 不当作提交或取消。空标题允许（领域层把空白 trim 成空串）。

use windows::{
    Win32::{
        Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, WPARAM},
        Graphics::Gdi::{BeginPaint, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET, DeleteObject, EndPaint, FillRect, HBRUSH, HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, PAINTSTRUCT, SetBkColor, SetTextColor},
        System::LibraryLoader::GetModuleHandleW,
        UI::{Input::KeyboardAndMouse::SetFocus, WindowsAndMessaging::*},
    },
    core::{Error, HSTRING, PCWSTR, Result, w},
};

use super::{draw::Rect, geometry::PixelRect};

/// 菜单外自绘编辑器：窗口类名（进程内注册一次）。
const RENAME_CLASS: PCWSTR = w!("DesktopToolsRenameEdit");

/// 编辑窗交给常驻队列的提交消息（`WM_APP` 段，不与系统消息冲突）。
pub(super) const RENAME_COMMIT: u32 = WM_APP + 1;
/// 编辑窗交给常驻队列的取消消息。
pub(super) const RENAME_CANCEL: u32 = WM_APP + 2;
/// 编辑窗失焦（点到了别的窗口/应用）：照旧保存一次，但结束理由不是显式动作，不得把焦点抢回宿主。
pub(super) const RENAME_BLUR: u32 = WM_APP + 3;

/// `EM_SETSEL`：全选编辑框内容。`Win32_UI_Controls` 未启用，这里只用这一个消息号。
const EM_SETSEL: u32 = 0x00B1;

/// 编辑窗配色（COLORREF：`0x00BBGGRR`），由调用方从主题解析。
#[derive(Clone, Copy, Debug)]
pub(super) struct RenameColors
{
    /// 标题文字色。
    pub text: u32,
    /// 编辑框背景色。
    pub surface: u32,
    /// 外框强调色（1 DIP 边框）。
    pub accent: u32,
}

/// 按键语义：交给输入法、提交或取消。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RenameKey
{
    /// 继续编辑（含输入法组合中的 Enter/Esc）。
    Forward,
    /// 普通 Enter：提交。
    Commit,
    /// 普通 Esc：取消。
    Cancel,
}

/// 旧界面语义：输入法组合中的 Enter/Esc 交给输入法；普通 Enter 提交、Esc 取消。
fn rename_key_action(virtual_key: u16, composing: bool) -> RenameKey
{
    match virtual_key
    {
        0x0D if !composing => RenameKey::Commit, // VK_RETURN
        0x1B if !composing => RenameKey::Cancel, // VK_ESCAPE
        _ => RenameKey::Forward,
    }
}

/// 编辑窗样式：`WS_POPUP` 顶层、可激活（**不设** `WS_EX_NOACTIVATE`）、不进任务栏、置顶。
pub(super) fn window_styles() -> (WINDOW_STYLE, WINDOW_EX_STYLE) { (WS_POPUP | WS_CLIPCHILDREN, WS_EX_TOOLWINDOW | WS_EX_TOPMOST) }

/// 编辑窗上下文：输入法组合状态、系统 EDIT 的原窗口过程与 GDI 资源。
struct RenameContext
{
    composing: bool,
    /// 会话代次：常驻队列里迟到的提交/取消消息按它配对，避免窗口句柄被复用后误提交新会话。
    generation: u64,
    previous: WNDPROC,
    font: HFONT,
    theme_font: Option<crate::backend::platform::windows::theme_font::EditFontResource>, // 销毁 HFONT 后释放私有登记。
    accent_brush: HBRUSH,
    surface_brush: HBRUSH,
    colors: RenameColors,
}

/// 读窗口上下文；未设置时给 `None`（窗口正在销毁的迟到消息）。
unsafe fn context_of(hwnd: HWND) -> Option<*mut RenameContext>
{
    let pointer = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut RenameContext;
    (!pointer.is_null()).then_some(pointer)
}

/// 编辑框子类过程：输入法组合状态、Enter/Esc 语义与失焦提交都在这里收口。
unsafe extern "system" fn edit_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT
{
    let parent = unsafe { GetParent(hwnd) }.unwrap_or_default();
    let context = unsafe { context_of(parent) };
    match message
    {
        // 组合开始/结束只改一个标志：组合文本由系统 EDIT 自己画，不在这里取字符。
        WM_IME_STARTCOMPOSITION =>
        {
            if let Some(context) = context
            {
                unsafe { (*context).composing = true };
            }
        }
        WM_IME_ENDCOMPOSITION =>
        {
            if let Some(context) = context
            {
                unsafe { (*context).composing = false };
            }
        }
        WM_KEYDOWN =>
        {
            let composing = context.is_some_and(|context| unsafe { (*context).composing });
            let generation = context.map_or(0, |context| unsafe { (*context).generation });
            match rename_key_action(wparam.0 as u16, composing)
            {
                RenameKey::Commit =>
                {
                    super::resident::enqueue_input(hwnd, RENAME_COMMIT, generation as usize, 0);
                    return LRESULT(0);
                }
                RenameKey::Cancel =>
                {
                    super::resident::enqueue_input(hwnd, RENAME_CANCEL, generation as usize, 0);
                    return LRESULT(0);
                }
                RenameKey::Forward =>
                {}
            }
        }
        // 回车/退格的字符消息不落到单行 EDIT（避免响铃与系统默认动作）。
        WM_CHAR if matches!(wparam.0 as u32, 0x0D | 0x1B) => return LRESULT(0),
        // 失焦按提交处理一次；用单独的消息与显式 Enter 区分，常驻侧因此不会把键盘焦点抢回宿主。
        // 提交后窗口被销毁，重复消息由常驻侧「没有编辑会话」吸收。
        WM_KILLFOCUS =>
        {
            let generation = context.map_or(0, |context| unsafe { (*context).generation });
            super::resident::enqueue_input(hwnd, RENAME_BLUR, generation as usize, 0);
        }
        _ =>
        {}
    }
    let previous = context.map(|context| unsafe { (*context).previous });
    match previous
    {
        Some(previous) =>
        unsafe { CallWindowProcW(previous, hwnd, message, wparam, lparam) },
        None =>
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// 编辑窗过程：边框、编辑框配色与销毁；按键全部交给子类后的 EDIT。
unsafe extern "system" fn rename_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT
{
    match message
    {
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT =>
        {
            let mut paint = PAINTSTRUCT::default();
            let hdc = unsafe { BeginPaint(hwnd, &mut paint) };
            if let Some(context) = unsafe { context_of(hwnd) }
            {
                let mut client = RECT::default();
                if unsafe { GetClientRect(hwnd, &mut client) }.is_ok()
                {
                    unsafe { FillRect(hdc, &client, (*context).accent_brush) };
                }
            }
            let _ = unsafe { EndPaint(hwnd, &mut paint) };
            LRESULT(0)
        }
        // 编辑框文字与背景取窗口主题；边框由父窗口底色露出 1 DIP。
        WM_CTLCOLOREDIT =>
        {
            if let Some(context) = unsafe { context_of(hwnd) }
            {
                let colors = unsafe { (*context).colors };
                let hdc = HDC(wparam.0 as *mut core::ffi::c_void);
                unsafe { SetTextColor(hdc, COLORREF(colors.text)) };
                unsafe { SetBkColor(hdc, COLORREF(colors.surface)) };
                return LRESULT(unsafe { (*context).surface_brush.0 } as isize);
            }
            LRESULT(0)
        }
        WM_CLOSE =>
        {
            // 窗口被系统关闭（Alt+F4 等）按取消收口：先投取消消息，再销毁；不读空标题去提交。
            if let Some(context) = unsafe { context_of(hwnd) }
            {
                let generation = unsafe { (*context).generation };
                super::resident::enqueue_input(hwnd, RENAME_CANCEL, generation as usize, 0);
            }
            let _ = unsafe { DestroyWindow(hwnd) };
            LRESULT(0)
        }
        WM_DESTROY =>
        {
            if let Some(context) = unsafe { context_of(hwnd) }
            {
                unsafe {
                    let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
                    let context = Box::from_raw(context);
                    let _ = DeleteObject(HGDIOBJ(context.font.0));
                    let _ = DeleteObject(HGDIOBJ(context.accent_brush.0));
                    let _ = DeleteObject(HGDIOBJ(context.surface_brush.0));
                }
            }
            LRESULT(0)
        }
        _ =>
        unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

/// 注册窗口类；重复注册（已注册）直接忽略。
fn register_class(instance: windows::Win32::Foundation::HINSTANCE) -> Result<()>
{
    // 编辑窗用文本光标，避免看起来像一块普通面板。
    let cursor = unsafe { LoadCursorW(None, IDC_IBEAM) }.unwrap_or_default();
    let class = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, lpfnWndProc: Some(rename_proc), hInstance: instance, hCursor: cursor, lpszClassName: RENAME_CLASS, ..Default::default() };
    let _ = unsafe { RegisterClassExW(&class) };
    Ok(())
}

/// 把 `Color`（`0xRRGGBBAA`）换成 COLORREF（`0x00BBGGRR`）。
pub(super) fn color_ref(color: crate::native_ui::render::draw::Color) -> u32
{
    let value = color.0;
    ((value >> 24) & 0xFF) | (((value >> 16) & 0xFF) << 8) | (((value >> 8) & 0xFF) << 16)
}

/// 编辑窗字体物理像素高（负值表示字符高度）：先保留 DIP 的半单位/小数，再按 DPI 缩放后取整，
/// 不在 DIP 阶段提前圆成整数；与标题最终字号同源，保证高 DPI 下编辑文字与标题一致。
pub(super) fn rename_font_pixel_height(font_size: f32, scale: f32) -> i32 { -((font_size * scale).round() as i32).max(1) }

/// 门户单项重命名目标：保留门户身份、打开时的目录/名称与文件身份，提交前必须重新核对，防止改到已离开或已被替换的项目。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PortalItemTarget
{
    /// 菜单所属门户实例。
    pub portal_id: String,
    /// 打开编辑窗时的规范化绑定根。
    pub root_path: String,
    /// 打开编辑窗时的当前目录。
    pub current_path: String,
    /// 编辑前的直接子项名称。
    pub original_name: String,
    /// 打开编辑窗时记录的文件身份。
    pub identity: crate::backend::platform::shell::PortalItemIdentity,
}

/// 一次重命名编辑的目标：围栏标题、桌面文件/快捷方式或门户直接子项（保留进入编辑前的显示名用于无变化/失败判定）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum RenameTarget
{
    Fence(String),
    DesktopItem { id: String, original_name: String },
    PortalItem(PortalItemTarget),
}

/// 一次重命名编辑会话：窗口 + 系统 EDIT；提交/取消由常驻循环决定。
pub(super) struct RenameEdit
{
    window: HWND,
    edit: HWND,
    target: RenameTarget,
    /// 会话代次：与编辑窗过程放进队列的提交/取消消息配对。
    generation: u64,
}

impl RenameEdit
{
    /// 在标题位置创建编辑窗并抢焦点（只有用户显式重命名动作会调用）。
    ///
    /// `pixels` 是标题文本盒的屏幕物理像素；`scale` 是该屏 DPI 缩放，用来算 1 DIP 边框与字体像素高。
    #[allow(clippy::too_many_arguments)]
    pub(super) fn open(target: RenameTarget, generation: u64, title: &str, pixels: PixelRect, scale: f32, font_family: &str, font_size: f32, colors: RenameColors) -> Result<Self>
    {
        let edit = Self::create(target, generation, title, pixels, scale, font_family, font_size, colors)?;
        edit.reveal();
        Ok(edit)
    }

    /// 只创建隐藏窗口与系统 EDIT（不显示、不抢焦点）；显示与聚焦留给 [`Self::reveal`]。
    #[allow(clippy::too_many_arguments)]
    fn create(target: RenameTarget, generation: u64, title: &str, pixels: PixelRect, scale: f32, font_family: &str, font_size: f32, colors: RenameColors) -> Result<Self>
    {
        let instance = unsafe { GetModuleHandleW(None) }.map(|value| windows::Win32::Foundation::HINSTANCE(value.0))?;
        register_class(instance)?;
        let (style, ex_style) = window_styles();
        let window = unsafe { CreateWindowExW(ex_style, RENAME_CLASS, w!("重命名"), style, pixels.left, pixels.top, pixels.width(), pixels.height(), None, None, Some(instance), None) }.map_err(|error| Error::new(windows::Win32::Foundation::E_FAIL, format!("创建重命名编辑窗失败：{error}")))?;
        let context = RenameContext { composing: false, generation, previous: None, font: HFONT::default(), theme_font: None, accent_brush: HBRUSH::default(), surface_brush: HBRUSH::default(), colors };
        unsafe { SetWindowLongPtrW(window, GWLP_USERDATA, Box::into_raw(Box::new(context)) as isize) };
        // 1 DIP 边框由父窗口底色露出；子编辑框内缩同样的距离。
        let inset = (scale.round().max(1.) as i32).max(1);
        let edit = match unsafe { CreateWindowExW(WINDOW_EX_STYLE::default(), w!("EDIT"), &HSTRING::from(title), WS_CHILD | WS_VISIBLE | WINDOW_STYLE(ES_AUTOHSCROLL as u32) | WINDOW_STYLE(ES_NOHIDESEL as u32), inset, inset, (pixels.width() - inset * 2).max(1), (pixels.height() - inset * 2).max(1), Some(window), None, Some(instance), None) }
        {
            Ok(edit) => edit,
            Err(error) =>
            {
                let _ = unsafe { DestroyWindow(window) };
                return Err(Error::new(windows::Win32::Foundation::E_FAIL, format!("创建标题编辑框失败：{error}")));
            }
        };
        // 字体：界面字体族 + 正文字号（DIP × 缩放），与标题文字同色。
        let face = HSTRING::from(font_family);
        let height = rename_font_pixel_height(font_size, scale);
        let theme = super::text_metrics::edit_font_source().and_then(|source| {
            source.edit_font().and_then(|(resource,mut log)| {
                log.lfHeight=height; log.lfWidth=0; log.lfQuality=CLEARTYPE_QUALITY;
                let font=unsafe { windows::Win32::Graphics::Gdi::CreateFontIndirectW(&log) };
                if font.is_invalid() { Err(Error::from_win32()) } else { Ok((resource,font)) }
            }).inspect_err(|err|crate::log_warn!("围栏重命名：主题字体加载失败，使用系统字体：{err}")).ok()
        });
        let font = theme.as_ref().map(|(_,font)|*font).unwrap_or_else(||unsafe { CreateFontW(height, 0, 0, 0, 400, 0, 0, 0, DEFAULT_CHARSET, OUT_DEFAULT_PRECIS, CLIP_DEFAULT_PRECIS, CLEARTYPE_QUALITY, 0, &face) });
        let accent_brush = unsafe { CreateSolidBrush(COLORREF(colors.accent)) };
        let surface_brush = unsafe { CreateSolidBrush(COLORREF(colors.surface)) };
        if let Some(context) = unsafe { context_of(window) }
        {
            unsafe {
                (*context).font = font;
                (*context).theme_font = theme.map(|(resource,_)|resource);
                (*context).accent_brush = accent_brush;
                (*context).surface_brush = surface_brush;
            }
        }
        unsafe {
            let previous = SetWindowLongPtrW(edit, GWLP_WNDPROC, edit_proc as *const () as usize as isize);
            if let Some(context) = context_of(window)
            {
                (*context).previous = std::mem::transmute::<isize, WNDPROC>(previous);
            }
            let _ = SendMessageW(edit, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
            let _ = SendMessageW(edit, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        }
        Ok(Self { window, edit, target, generation })
    }

    /// 显示并抢一次前台/键盘焦点：只有用户显式重命名动作会走到这里。
    fn reveal(&self)
    {
        unsafe {
            let _ = ShowWindow(self.window, SW_SHOWNORMAL);
            if !SetForegroundWindow(self.window).as_bool()
            {
                crate::log_warn!("原生常驻：重命名编辑窗未能置前，键盘可能需要再点一下编辑框");
            }
            let _ = BringWindowToTop(self.window);
            let _ = SetFocus(Some(self.edit));
        }
    }

    /// 编辑框当前文本（提交时读取一次）。
    pub(super) fn text(&self) -> String
    {
        let length = unsafe { GetWindowTextLengthW(self.edit) }.max(0) as usize;
        let mut buffer = vec![0u16; length + 1];
        let copied = unsafe { GetWindowTextW(self.edit, &mut buffer) }.max(0) as usize;
        String::from_utf16_lossy(&buffer[..copied.min(buffer.len())])
    }

    /// 这条消息是否来自这次编辑会话（窗口或它的 EDIT 子窗口）。
    pub(super) fn owns(&self, hwnd: HWND) -> bool { hwnd == self.window || hwnd == self.edit }

    /// 这次编辑的目标；提交时据此分派到围栏事务或 Shell 重命名。
    pub(super) fn target(&self) -> &RenameTarget { &self.target }

    /// 这次编辑的会话代次。
    pub(super) fn generation(&self) -> u64 { self.generation }

    /// 编辑窗是否仍是前台窗口：失焦提交（点了别的应用）时不得把键盘焦点抢回宿主。
    pub(super) fn is_foreground(&self) -> bool { unsafe { GetForegroundWindow() == self.window } }

    /// 关掉编辑窗（取消或提交之后；`Drop` 兜底，重复销毁无害）。
    pub(super) fn close(self) { drop(self); }
}

impl Drop for RenameEdit
{
    fn drop(&mut self) { let _ = unsafe { DestroyWindow(self.window) }; }
}

/// 标题编辑窗的像素位置：标题文本盒（工作区局部 DIP）× 该屏缩放 + 工作区原点。
pub(super) fn rename_pixels(rect: Rect, scale: f32, offset_px: (i32, i32)) -> PixelRect { PixelRect::from_xywh(offset_px.0 + (rect.x * scale).round() as i32, offset_px.1 + (rect.y * scale).round() as i32, ((rect.width * scale).round() as i32).max(1), ((rect.height * scale).round() as i32).max(1)) }

#[cfg(test)]
mod tests
{
    use super::*;

    #[test]
    #[ignore = "需要显式提供宋律字体实物"]
    fn rename_edit_selects_real_private_face() -> Result<()> {
        use windows::Win32::Graphics::{DirectWrite::*,Gdi::*};
        use crate::backend::platform::windows::theme_font::PrivateFont;
        let write=unsafe {DWriteCreateFactory(DWRITE_FACTORY_TYPE_ISOLATED)}?;
        let bytes=std::fs::read(std::env::var_os("DESKTOP_TOOLS_FONT_FIXTURE").unwrap()).unwrap();
        let source=std::rc::Rc::new(PrivateFont::load(&write,&bytes)?);
        super::super::text_metrics::adopt_font(&source.family,Some(source.clone()));
        let colors=RenameColors {text:0,surface:0xffffff,accent:0};
        let editor=RenameEdit::create(RenameTarget::Fence("sample".into()),1,"字体",PixelRect::from_xywh(-32000,-32000,160,24),1.,"主题对外别名",14.0,colors)?;
        let mut actual=[0u16;64];
        unsafe {
            let dc=GetDC(Some(editor.edit)); let font=SendMessageW(editor.edit,WM_GETFONT,None,None);
            let previous=SelectObject(dc,HGDIOBJ(font.0 as _));
            let read=GetTextFaceW(dc,Some(&mut actual));
            SelectObject(dc,previous); ReleaseDC(Some(editor.edit),dc);
            assert!(read>0); assert!(!IsWindowVisible(editor.window).as_bool());
        }
        let (_,log)=source.edit_font()?;
        let name=|v:&[u16]|String::from_utf16_lossy(&v[..v.iter().position(|c|*c==0).unwrap_or(v.len())]);
        assert_eq!(name(&actual),name(&log.lfFaceName),"系统实际选择的不是插件字体");
        drop(editor); super::super::text_metrics::adopt_font("Segoe UI",None); Ok(())
    }

    /// 编辑窗语义：输入法组合中的 Enter/Esc 交给输入法，普通 Enter 提交、Esc 取消；
    /// 窗口必须是**可激活**的置顶工具窗（只有用户显式重命名动作才创建它）。
    #[test]
    fn rename_editor_is_activatable_and_ime_safe()
    {
        assert_eq!(rename_key_action(0x0D, true), RenameKey::Forward, "输入法组合中的 Enter 不提交");
        assert_eq!(rename_key_action(0x1B, true), RenameKey::Forward, "输入法组合中的 Esc 不取消");
        assert_eq!(rename_key_action(0x0D, false), RenameKey::Commit, "普通 Enter 提交");
        assert_eq!(rename_key_action(0x1B, false), RenameKey::Cancel, "普通 Esc 取消");
        assert_eq!(rename_key_action(0x41, false), RenameKey::Forward, "其它按键留给编辑框");
        let (_, ex_style) = window_styles();
        assert_eq!(ex_style & WS_EX_NOACTIVATE, WINDOW_EX_STYLE(0), "重命名编辑窗必须可激活（显式动作允许抢焦点）");
        assert_eq!(ex_style & WS_EX_TOPMOST, WS_EX_TOPMOST, "编辑窗置顶，不被前台窗口盖住");
        assert_eq!(ex_style & WS_EX_TOOLWINDOW, WS_EX_TOOLWINDOW, "不进任务栏与 Alt+Tab");
        // 隐藏创建一次（不显示、不抢焦点）：真实走 CreateWindowExW + 系统 EDIT + 字体/画笔资源。
        let colors = RenameColors { text: 0x00F0EFE8, surface: 0x00282620, accent: 0x0090A0D0 };
        let edit = RenameEdit::create(RenameTarget::Fence("fence-test".into()), 7, "旧标题", PixelRect::from_xywh(-32000, -32000, 120, 20), 1.0, "Segoe UI Variable", 13.0, colors).expect("隐藏创建重命名编辑窗");
        assert!(unsafe { IsWindow(Some(edit.window)) }.as_bool(), "编辑窗句柄有效");
        assert!(unsafe { IsWindow(Some(edit.edit)) }.as_bool(), "系统 EDIT 子窗口有效");
        assert!(!unsafe { IsWindowVisible(edit.window) }.as_bool(), "创建阶段不显示窗口，避免抢桌面焦点");
        assert_eq!(edit.text(), "旧标题", "预填当前标题");
        assert_eq!(edit.target(), &RenameTarget::Fence("fence-test".into()));
        assert_eq!(edit.generation(), 7, "会话代次随消息配对");
        assert!(edit.owns(edit.edit) && edit.owns(edit.window) && !edit.owns(HWND::default()));
        assert!(!edit.is_foreground(), "创建阶段不抢前台；失焦提交因此不会把焦点交回宿主");
    }

    /// 系统 Shell 菜单 rename 动词复用同一临时编辑窗：保留桌面项目身份、原名与字号/字体参数接口。
    #[test]
    fn rename_editor_accepts_desktop_item_target_from_shell_menu()
    {
        let colors = RenameColors { text: 0x00F0EFE8, surface: 0x00282620, accent: 0x0090A0D0 };
        let target = RenameTarget::DesktopItem { id: "desktop-file".into(), original_name: "旧名.txt".into() };
        let edit = RenameEdit::create(target.clone(), 11, "旧名.txt", PixelRect::from_xywh(-32000, -32000, 120, 20), 1.0, "Segoe UI Variable", 13.0, colors).expect("系统菜单重命名编辑窗");
        assert_eq!(edit.target(), &target, "保留项目身份与原名供 Shell 提交后过滤");
        assert_eq!(edit.text(), "旧名.txt", "预填 Shell 显示名");
        assert_eq!(edit.generation(), 11);
        assert!(edit.owns(edit.edit) && !unsafe { IsWindowVisible(edit.window) }.as_bool(), "隐藏创建，不抢焦点");
    }

    /// 门户行经系统 Shell 菜单 rename 动词复用同一编辑窗：保留门户身份、打开时目录/原名与文件身份，提交前可复核。
    #[test]
    fn rename_editor_accepts_portal_item_target_with_file_identity()
    {
        let path = std::env::temp_dir().join(format!("desktop-tools-portal-edit-identity-{}-{}.txt", std::process::id(), crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        std::fs::write(&path, b"portal edit").unwrap();
        let identity = crate::backend::platform::shell::PortalItemIdentity::capture(&path).unwrap();
        let colors = RenameColors { text: 0x00F0EFE8, surface: 0x00282620, accent: 0x0090A0D0 };
        let target = RenameTarget::PortalItem(PortalItemTarget { portal_id: "portal-one".into(), root_path: "C:\\资料".into(), current_path: "C:\\资料\\子目录".into(), original_name: "旧名.txt".into(), identity });
        let edit = RenameEdit::create(target.clone(), 13, "旧名.txt", PixelRect::from_xywh(-32000, -32000, 120, 20), 1.5, "Segoe UI Variable", 17.0, colors).expect("门户重命名编辑窗");
        assert_eq!(edit.target(), &target, "门户目标身份完整保留到提交");
        assert_eq!(edit.text(), "旧名.txt", "预填门户行当前名称");
        assert_eq!(edit.generation(), 13);
        assert!(edit.owns(edit.edit) && !unsafe { IsWindowVisible(edit.window) }.as_bool(), "隐藏创建，不抢焦点");
        drop(edit);
        std::fs::remove_file(&path).unwrap();
    }

    /// 编辑窗字号按 DIP（可以是半单位）传递，物理像素在 DPI 换算时才取整；编辑窗与标题矩形同一套像素换算。
    #[test]
    fn rename_font_and_rect_keep_half_dip_until_dpi_scaling()
    {
        assert_eq!(rename_font_pixel_height(13.5, 1.0), -14);
        assert_eq!(rename_font_pixel_height(13.5, 1.5), -20, "13.5×1.5=20.25，先保留半 DIP 再按物理像素取整");
        assert_eq!(rename_font_pixel_height(13.5, 2.0), -27);
        assert_eq!(rename_font_pixel_height(18.0, 1.5), -27, "标准 14 + 差值 4 → 18 DIP");
        assert_eq!(rename_font_pixel_height(0.0, 2.0), -1, "最小一行不消失");
        let rect = crate::native_ui::render::draw::Rect::new(10.25, 6.5, 100.5, 19.5);
        let pixels = rename_pixels(rect, 1.5, (0, 0));
        assert_eq!((pixels.left, pixels.top, pixels.width(), pixels.height()), (15, 10, 151, 29), "标题框保留半 DIP 再按 DPI 取整");
        assert_eq!(super::rename_font_pixel_height(14.0, 1.5), -21, "旧的 u8 圆整会得到 21，半 DIP 路径保留 13.5 的 20");
    }
}

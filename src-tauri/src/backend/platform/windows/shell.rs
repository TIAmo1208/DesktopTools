use std::collections::{HashMap, HashSet};
use std::ffi::c_void;
use std::mem::size_of;
use std::os::windows::fs::MetadataExt;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

static SHELL_DRAG_ACTIVE: AtomicBool = AtomicBool::new(false); // 宿主 UI STA 正在运行源端拖放，环境协调不得跨越本次会话。

/// 判断宿主是否正在运行源端 OLE 拖放。
pub(crate) fn shell_drag_active() -> bool { SHELL_DRAG_ACTIVE.load(Ordering::Acquire) }

use super::desktop_sources::{SYSTEM_ICONS, SourceConfigWatch, visible_icons};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use windows::Win32::Foundation::{DRAGDROP_S_CANCEL, DRAGDROP_S_DROP, DRAGDROP_S_USEDEFAULTCURSORS, GetLastError, HANDLE, HINSTANCE, HWND, LPARAM, LRESULT, S_OK, SetLastError, WIN32_ERROR, WPARAM};
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, HGDIOBJ, SelectObject};
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_FLAGS_AND_ATTRIBUTES};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemAlloc, CoTaskMemFree, DVASPECT_CONTENT, FORMATETC, IDataObject, STGMEDIUM, STGMEDIUM_0, TYMED_HGLOBAL};
use windows::Win32::System::DataExchange::RegisterClipboardFormatW;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_LINK, DROPEFFECT_MOVE, DROPEFFECT_NONE, DoDragDrop, IDropSource, IDropSource_Impl, OleGetClipboard, OleInitialize, OleSetClipboard, OleUninitialize, ReleaseStgMedium};
use windows::Win32::System::SystemServices::{MK_LBUTTON, MODIFIERKEYS_FLAGS};
use windows::Win32::UI::Controls::{IImageList, ILD_TRANSPARENT};
use windows::Win32::UI::Shell::CFSTR_LOGICALPERFORMEDDROPEFFECT;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::IShellFolder;
use windows::Win32::UI::Shell::{
    CFSTR_PREFERREDDROPEFFECT, CMF_CANRENAME, CMF_NORMAL, CMINVOKECOMMANDINFO, CMINVOKECOMMANDINFOEX, CSIDL_DESKTOP, FOF_ALLOWUNDO, FOF_WANTNUKEWARNING, FOFX_ADDUNDORECORD, FOFX_RECYCLEONDELETE, FOLDERID_Desktop, FOLDERID_PublicDesktop, FileOperation, GCS_VERBW, IContextMenu, IContextMenu2, IContextMenu3, IFileOperation, IFileOperationProgressSink, IFileOperationProgressSink_Impl, ILGetSize, IShellItem, SEE_MASK_IDLIST, SEE_MASK_UNICODE, SHCNE_ALLEVENTS, SHCNE_RENAMEFOLDER, SHCNE_RENAMEITEM, SHCNRF_InterruptLevel, SHCNRF_NewDelivery, SHCNRF_ShellLevel, SHCNRF_SOURCE, SHCONTF_FOLDERS, SHCONTF_INCLUDEHIDDEN, SHCONTF_NONFOLDERS, SHChangeNotification_Lock, SHChangeNotification_Unlock, SHChangeNotifyDeregister, SHChangeNotifyEntry, SHChangeNotifyRegister, SHCreateItemFromIDList, SHCreateItemFromParsingName, SHELLEXECUTEINFOW, SHFILEINFOW, SHGFI_PIDL, SHGFI_SYSICONINDEX, SHGFI_USEFILEATTRIBUTES, SHGetDesktopFolder, SHGetFileInfoW, SHGetImageList, SHGetKnownFolderIDList, SHGetNameFromIDList, SHGetSpecialFolderLocation, SHIL_EXTRALARGE, SHParseDisplayName, SIGDN,
    SIGDN_DESKTOPABSOLUTEPARSING, SIGDN_FILESYSPATH, SIGDN_NORMALDISPLAY, SIGDN_PARENTRELATIVEEDITING, ShellExecuteExW,
};
use windows::Win32::UI::Shell::{ILFindLastID, SHBindToParent};
use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};
use windows::Win32::UI::WindowsAndMessaging::{AppendMenuW, CREATESTRUCTW, CreatePopupMenu, CreateWindowExW, DI_NORMAL, DefWindowProcW, DestroyIcon, DestroyMenu, DestroyWindow, DispatchMessageW, DrawIconEx, EndMenu, GWL_EXSTYLE, GWLP_USERDATA, GetForegroundWindow, GetWindowLongPtrW, HICON, HMENU, HWND_NOTOPMOST, HWND_TOPMOST, MF_GRAYED, MF_POPUP, MF_SEPARATOR, MF_STRING, MSG, PostMessageW, PostQuitMessage, RegisterClassW, SW_SHOWNORMAL, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOOWNERZORDER, SWP_NOSIZE, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos, TPM_RETURNCMD, TPM_RIGHTBUTTON, TrackPopupMenu, TranslateMessage, WINDOW_EX_STYLE, WM_ACTIVATEAPP, WM_APP, WM_CANCELMODE, WM_CLOSE, WM_DESTROY, WM_DRAWITEM, WM_INITMENUPOPUP, WM_MEASUREITEM, WM_MENUCHAR, WM_NCCREATE, WM_NULL, WNDCLASSW, WS_EX_TOPMOST, WS_POPUP};
use windows::Win32::UI::WindowsAndMessaging::{MsgWaitForMultipleObjects, PM_REMOVE, PeekMessageW, QS_ALLINPUT, WM_QUIT};
use windows::core::{BOOL, HRESULT, HSTRING, IUnknown, Interface, PCSTR, PCWSTR, PSTR, Ref, implement, w};

use crate::contracts::{DesktopItem, DesktopItemAvailability, ShellOperationItemResult, ShellOperationKind, ShellOperationResult};

/// 持有由 Shell 或 COM 分配的 PIDL。
struct OwnedPidl(*mut ITEMIDLIST);

impl Drop for OwnedPidl
{
    /// 释放 PIDL 使用的 COM 任务内存。
    /// 释放适配器持有的原生资源。
    fn drop(&mut self) { unsafe { CoTaskMemFree(Some(self.0.cast())) }; }
}

/// 收集 IFileOperation 对每个项目回报的真实结果。
#[implement(IFileOperationProgressSink)]
struct FileOperationProgressSink
{
    expected: Option<super::file_proof::FileProof>, // 补偿专用的原始结果证据，Pre 回调再次核对。
    /// 跨 COM 回调与命令返回共享的项目结果集合。
    results: Arc<Mutex<Vec<ShellOperationItemResult>>>,
    /// 按 COM 对象身份保存操作前信息，目录回调交错时不混淆来源。
    pending_sources: Mutex<Vec<(IUnknown, ShellItemMetadata)>>,
}

/// 补偿操作需要的一个 Shell 项目身份、父级和编辑名称。
#[derive(Clone, Default)]
struct ShellItemMetadata
{
    compensation_blocked: Option<String>,            // 在文件改变前确认是否涉及覆盖或目录合并。
    existing_target: Option<Box<ShellItemMetadata>>, // 覆盖前已经存在的精确目标身份，Post 未返回新对象时复用。
    /// 项目自身的桌面绝对稳定引用。
    reference: String,
    /// 项目父级的桌面绝对稳定引用。
    parent_reference: Option<String>,
    /// 项目在父级中的可编辑名称。
    name: Option<String>,
}

/// 补偿目标名：Shell 未给出新名字时取源文件的真实文件名，不取可能被「隐藏扩展名」裁掉的编辑名。
fn compensation_target_name(source_path: &std::path::Path, shell_name: Option<String>) -> Result<String, String>
{
    match shell_name
    {
        Some(name) => Ok(name),
        None => source_path.file_name().map(|name| name.to_string_lossy().into_owned()).ok_or_else(|| "补偿源没有文件名".to_string()),
    }
}

/// 实现 IFileOperationProgressSink 的项目结果采集回调。
#[allow(non_snake_case)]
impl IFileOperationProgressSink_Impl for FileOperationProgressSink_Impl
{
    /// 接受 Shell 操作开始通知，不额外改变执行状态。
    fn StartOperations(&self) -> windows::core::Result<()> { Ok(()) }

    /// 接受 Shell 操作完成通知，具体结果由逐项回调保存。
    fn FinishOperations(&self, _hrresult: HRESULT) -> windows::core::Result<()> { Ok(()) }

    /// 在重命名前保存源项目身份与补偿信息。
    fn PreRenameItem(&self, _dwflags: u32, psiitem: Ref<'_, IShellItem>, _psznewname: &PCWSTR) -> windows::core::Result<()>
    {
        self.check_compensation(&psiitem, None, Some(_psznewname))?;
        self.record_source(psiitem);
        Ok(())
    }

    /// 记录重命名后的项目身份和执行结果。
    fn PostRenameItem(&self, _dwflags: u32, psiitem: Ref<'_, IShellItem>, _psznewname: &PCWSTR, hrrename: HRESULT, psinewlycreated: Ref<'_, IShellItem>) -> windows::core::Result<()>
    {
        self.record(psiitem, psinewlycreated, hrrename, hrrename == S_OK || hrrename == windows::Win32::UI::Shell::COPYENGINE_S_DONT_PROCESS_CHILDREN, _dwflags);
        Ok(())
    }

    /// 在移动前保存源项目身份与补偿信息。
    fn PreMoveItem(&self, dwflags: u32, psiitem: Ref<'_, IShellItem>, destination: Ref<'_, IShellItem>, new_name: &PCWSTR) -> windows::core::Result<()>
    {
        self.check_compensation(&psiitem, destination.as_ref(), Some(new_name))?;
        self.record_transfer_source(psiitem, destination, new_name, dwflags);
        Ok(())
    }

    /// 记录移动后的目标项目和执行结果。
    fn PostMoveItem(&self, _dwflags: u32, psiitem: Ref<'_, IShellItem>, _psidestinationfolder: Ref<'_, IShellItem>, _psznewname: &PCWSTR, hrmove: HRESULT, psinewlycreated: Ref<'_, IShellItem>) -> windows::core::Result<()>
    {
        self.record(psiitem, psinewlycreated, hrmove, hrmove == S_OK, _dwflags);
        Ok(())
    }

    /// 在复制前保存源项目元数据。
    fn PreCopyItem(&self, dwflags: u32, psiitem: Ref<'_, IShellItem>, destination: Ref<'_, IShellItem>, new_name: &PCWSTR) -> windows::core::Result<()>
    {
        self.record_transfer_source(psiitem, destination, new_name, dwflags);
        Ok(())
    }

    /// 记录复制生成的目标项目和执行结果。
    fn PostCopyItem(&self, _dwflags: u32, psiitem: Ref<'_, IShellItem>, _psidestinationfolder: Ref<'_, IShellItem>, _psznewname: &PCWSTR, hrcopy: HRESULT, psinewlycreated: Ref<'_, IShellItem>) -> windows::core::Result<()>
    {
        self.record(psiitem, psinewlycreated, hrcopy, hrcopy == S_OK, _dwflags);
        Ok(())
    }

    /// 在删除前保存源项目身份与补偿信息。
    fn PreDeleteItem(&self, _dwflags: u32, psiitem: Ref<'_, IShellItem>) -> windows::core::Result<()>
    {
        self.check_compensation(&psiitem, None, None)?;
        self.record_source(psiitem);
        Ok(())
    }

    /// 记录删除操作的项目结果和 HRESULT。
    fn PostDeleteItem(&self, _dwflags: u32, psiitem: Ref<'_, IShellItem>, hrdelete: HRESULT, psinewlycreated: Ref<'_, IShellItem>) -> windows::core::Result<()>
    {
        self.record(psiitem, psinewlycreated, hrdelete, hrdelete == S_OK, _dwflags);
        Ok(())
    }

    /// 允许 Shell 创建项目，不附加前置处理。
    fn PreNewItem(&self, _dwflags: u32, _psidestinationfolder: Ref<'_, IShellItem>, _psznewname: &PCWSTR) -> windows::core::Result<()> { Ok(()) }

    /// 记录新建项目及其执行结果。
    fn PostNewItem(&self, _dwflags: u32, psidestinationfolder: Ref<'_, IShellItem>, _psznewname: &PCWSTR, _psztemplatename: &PCWSTR, _dwfileattributes: u32, hrnew: HRESULT, psinewitem: Ref<'_, IShellItem>) -> windows::core::Result<()>
    {
        self.record(psidestinationfolder, psinewitem, hrnew, hrnew == S_OK, _dwflags);
        Ok(())
    }

    /// 接受进度通知，进度展示由 Shell 负责。
    fn UpdateProgress(&self, _iworktotal: u32, _iworksofar: u32) -> windows::core::Result<()> { Ok(()) }

    /// 接受 Shell 计时器重置通知，不维护独立计时器。
    fn ResetTimer(&self) -> windows::core::Result<()> { Ok(()) }

    /// 接受 Shell 计时暂停通知。
    fn PauseTimer(&self) -> windows::core::Result<()> { Ok(()) }

    /// 接受 Shell 计时恢复通知。
    fn ResumeTimer(&self) -> windows::core::Result<()> { Ok(()) }
}

impl FileOperationProgressSink_Impl
{
    /// 补偿不能覆盖新增冲突，也不能删除或移动已经变化的原结果。
    fn check_compensation(&self, source: &Ref<'_, IShellItem>, destination: Option<&IShellItem>, new_name: Option<&PCWSTR>) -> windows::core::Result<()>
    {
        let Some(expected) = &self.expected
        else
        {
            return Ok(());
        };
        let source = source.as_ref().ok_or_else(|| windows::core::Error::from_hresult(windows::Win32::Foundation::E_INVALIDARG))?;
        let path = shell_item_name(source, SIGDN_FILESYSPATH).map_err(|error| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, error))?;
        if !expected.subtree_unchanged(std::path::Path::new(&path))
        {
            return Err(windows::core::Error::new(windows::Win32::Foundation::E_FAIL, "补偿源身份或内容已经变化"));
        }
        if let Some(name) = new_name
        {
            // 未给名字时用源文件的真实文件名：编辑名会随「隐藏已知文件类型的扩展名」丢掉后缀。
            let shell_name = if name.is_null()
            {
                None
            }
            else
            {
                Some(unsafe { name.to_string() }.map_err(|error| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, error.to_string()))?)
            };
            let name = compensation_target_name(std::path::Path::new(&path), shell_name).map_err(|error| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, error))?;
            let parent = if let Some(destination) = destination
            {
                shell_item_name(destination, SIGDN_FILESYSPATH).map(std::path::PathBuf::from)
            }
            else
            {
                std::path::Path::new(&path).parent().map(std::path::Path::to_path_buf).ok_or_else(|| "补偿源没有父目录".to_string())
            }
            .map_err(|error| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, error))?;
            if parent.join(name).try_exists().unwrap_or(true)
            {
                return Err(windows::core::Error::new(windows::Win32::Foundation::E_FAIL, "补偿目标已存在，保留两侧文件"));
            }
        }
        Ok(())
    }

    /// 保留冲突决策前的目标存在性；不能把合并目录当作新建结果回收。
    fn record_transfer_source(&self, source: Ref<'_, IShellItem>, destination: Ref<'_, IShellItem>, new_name: &PCWSTR, flags: u32)
    {
        let identity = source.as_ref().and_then(|source| source.cast::<IUnknown>().ok()); // 当前 Pre 对象的规范身份。
        self.record_source(source);
        if let Ok(mut pending) = self.pending_sources.lock()
            && let Some((_, metadata)) = pending.iter_mut().rev().find(|(candidate, _)| Some(candidate) == identity.as_ref())
        {
            // Shell 在「目标名与来源同名」时会传空串而不是空指针；空串必须回退到源文件名，
            // 否则目标路径会退化成目标目录本身，被读成「目录已存在」而拒绝补偿授权，成功也会被误判成失败。
            let shell_name = if new_name.is_null() { None } else { unsafe { new_name.to_string() }.ok().filter(|name| !name.is_empty()) };
            let name = shell_name.or_else(|| metadata.name.clone()).filter(|name| !name.is_empty());
            let target_path = destination.as_ref().and_then(|folder| shell_item_name(folder, SIGDN_FILESYSPATH).ok()).zip(name).map(|(parent, name)| std::path::Path::new(&parent).join(name)); // Shell 已协商的准确目标路径。
            let existing = target_path.as_ref().map(|path| path.try_exists()); // 查询失败同样不能授权破坏性补偿。
            crate::log_debug!("传输预回调：目标路径={:?}，目标存在读数={:?}，标志={:#x}", target_path.as_deref(), existing.as_ref().map(|value| value.as_ref().copied()), flags);
            metadata.existing_target = target_path.filter(|path| matches!(path.try_exists(), Ok(true))).and_then(|path| unsafe { SHCreateItemFromParsingName(&HSTRING::from(path.to_string_lossy().as_ref()), None) }.ok()).map(|item| Box::new(shell_item_metadata(&item))); // 覆盖成功可能不返回新对象，保留操作前的稳定引用。
            if flags & windows::Win32::UI::Shell::TSF_OVERWRITE_EXIST.0 as u32 != 0 || !matches!(existing, Some(Ok(false)))
            {
                metadata.compensation_blocked = Some("覆盖、目录合并或目标状态不明确，不能自动恢复".into());
            }
        }
    }

    /// 在 IFileOperation 改变项目身份前保存补偿所需元数据。
    fn record_source(&self, source: Ref<'_, IShellItem>)
    {
        let Some(source) = source.as_ref()
        else
        {
            return;
        };
        if let Ok(mut pending) = self.pending_sources.lock()
            && let Ok(identity) = source.cast::<IUnknown>()
        {
            pending.push((identity, shell_item_metadata(source)));
        }
    }

    /// 保存 Shell 回调提供的源引用、结果引用与 HRESULT。
    fn record(&self, source: Ref<'_, IShellItem>, result: Ref<'_, IShellItem>, status: HRESULT, succeeded: bool, flags: u32)
    {
        let identity = source.as_ref().and_then(|source| source.cast::<IUnknown>().ok()); // Post 回调实际来源的 COM 身份。
        let source = self
            .pending_sources
            .lock()
            .ok()
            .and_then(|mut pending| {
                let index = pending.iter().position(|(candidate, _)| Some(candidate) == identity.as_ref())?; // 只消费身份匹配的 Pre 元数据。
                Some(pending.remove(index).1)
            })
            .or_else(|| source.as_ref().map(shell_item_metadata))
            .unwrap_or_default(); // 无匹配时读取实际来源，不猜测队首项目。
        let result = result.as_ref().map(shell_item_metadata).or_else(|| succeeded.then(|| source.existing_target.as_deref().cloned()).flatten()); // 覆盖成功可能沿用既有目标身份。
        let compensation_blocked = if flags & windows::Win32::UI::Shell::TSF_OVERWRITE_EXIST.0 as u32 != 0
        {
            Some("覆盖或目录合并不能自动恢复".into())
        }
        else if flags & windows::Win32::UI::Shell::TSF_RENAME_EXIST.0 as u32 != 0
        {
            None
        }
        else
        {
            source.compensation_blocked
        }; // 保留两者的原生重命名不等同于覆盖原目标。
        if let Ok(mut results) = self.results.lock()
        {
            // 非负 HRESULT 也可能表示跳过、等待或合并决策；完成状态由具体操作回调解释。
            results.push(ShellOperationItemResult { proof: None, compensation_blocked, source_reference: if source.reference.is_empty() { "未知项目".to_string() } else { source.reference }, result_reference: result.as_ref().map(|item| item.reference.clone()), succeeded, result_code: status.0, source_parent_reference: source.parent_reference, source_name: source.name, result_parent_reference: result.as_ref().and_then(|item| item.parent_reference.clone()), result_name: result.and_then(|item| item.name) });
        }
    }
}

use crate::backend::platform::shell::DragLifetime;

/// 使用系统默认光标驱动 OLE 拖放生命周期。
#[implement(IDropSource)]
struct ShellDragSource
{
    lifetime: Arc<DragLifetime>,
    drop_started: Arc<AtomicBool>, // QueryContinueDrag 确认投放后关闭释放丢失检查。
}

/// 仅观察原生按键和捕获，不访问或转移 Shell COM 对象。
fn watch_source_drag_release(source_thread: u32, drop_started: Arc<AtomicBool>, lifetime: Arc<DragLifetime>) -> Result<(Sender<()>, JoinHandle<()>), String>
{
    let (stop, receiver) = mpsc::channel(); // OLE 返回后立即结束检查。
    let worker = thread::Builder::new()
        .name("desktop-tools-drag-release".into())
        .spawn(move || {
            use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON};
            use windows::Win32::UI::WindowsAndMessaging::{GUITHREADINFO, GetGUIThreadInfo, GetWindowThreadProcessId, WM_KEYDOWN};
            let mut released_at = None; // 给 OLE 正常 QueryContinueDrag 留出处理松键的时间。
            while matches!(receiver.recv_timeout(std::time::Duration::from_millis(50)), Err(mpsc::RecvTimeoutError::Timeout))
            {
                if drop_started.load(Ordering::Acquire)
                {
                    continue;
                }
                if !lifetime.cancelled() && unsafe { GetAsyncKeyState(VK_LBUTTON.0 as i32) } < 0
                {
                    released_at = None;
                    continue;
                }
                let released = *released_at.get_or_insert_with(Instant::now);
                if !lifetime.cancelled() && released.elapsed() < Duration::from_millis(250)
                {
                    continue;
                }
                let mut info = GUITHREADINFO { cbSize: size_of::<GUITHREADINFO>() as u32, ..Default::default() }; // 当前源 STA 的 OLE 捕获窗口。
                if unsafe { GetGUIThreadInfo(source_thread, &mut info) }.is_err() || info.hwndCapture.is_invalid()
                {
                    continue;
                }
                if unsafe { GetWindowThreadProcessId(info.hwndCapture, None) } != source_thread || drop_started.load(Ordering::Acquire)
                {
                    continue;
                }
                // 只取消尚未进入 Drop 的失联源；窗口定向消息不会留给后续菜单，不在旧位置补做投放。
                match unsafe { PostMessageW(Some(info.hwndCapture), WM_KEYDOWN, WPARAM(VK_ESCAPE.0 as usize), LPARAM(0)) }
                {
                    Ok(()) =>
                    {
                        crate::log_warn!("拖放：源会话未收到鼠标释放，已请求取消");
                        break;
                    }
                    Err(error) => crate::log_error!("拖放：取消丢失释放消息的源会话失败，错误={error}"),
                }
            }
        })
        .map_err(|error| format!("启动拖放释放检查失败：{error}"))?; // 创建失败不启动无法恢复的 OLE 会话。
    Ok((stop, worker))
}

/// 使用 OLE 传入的按键决定正常释放，检查线程仅补充丢失消息的取消。
impl IDropSource_Impl for ShellDragSource_Impl
{
    /// 根据 Escape 和鼠标按键决定继续、取消或完成 OLE 拖动。
    fn QueryContinueDrag(&self, escape_pressed: BOOL, key_state: MODIFIERKEYS_FLAGS) -> HRESULT
    {
        if escape_pressed.as_bool() || self.lifetime.cancelled()
        {
            return DRAGDROP_S_CANCEL;
        }
        if (key_state & MK_LBUTTON).0 == 0
        {
            self.drop_started.store(true, Ordering::Release);
            return DRAGDROP_S_DROP;
        }
        S_OK
    }

    /// 使用系统默认光标反馈当前拖放效果。
    fn GiveFeedback(&self, _effect: DROPEFFECT) -> HRESULT { DRAGDROP_S_USEDEFAULTCURSORS }
}

/// Shell 原生菜单显示的语义目标。
#[derive(Clone, Debug)]
pub enum NativeMenuTarget
{
    /// 使用当前完整选择集合构建多选 Shell 菜单。
    Items(Vec<String>),
    /// 门户当前目录中的真实文件系统项目，不通过桌面子项枚举。
    FolderItems(Vec<String>),
    /// 使用 Shell 桌面视图构建背景菜单。
    Background,
    /// 只显示 Desktop Tools 产品命令。
    ProductOnly,
}

/// 原生 Shell 菜单返回给调用方的选择结局。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NativeMenuOutcome
{
    /// Desktop Tools 产品命令编号，由调用方按同一份菜单计划解释。
    Product(u32),
    /// 用户选中了 Shell 项目菜单自带的 rename 动词；由宿主打开临时编辑窗承接，不直接交给 Shell 的 InvokeCommand。
    Rename,
}

/// Shell 菜单命令起始编号（QueryContextMenu 的 idCmdFirst）。
const SHELL_COMMAND_FIRST: u32 = 1;
/// Shell 菜单命令结束编号（与产品命令 0x7000 起编号留出间隔）。
const SHELL_COMMAND_LAST: u32 = 0x6fff;

/// 统一撤销时间线提交给新 IFileOperation 的一个补偿动作。
pub enum ShellCompensationAction
{
    /// 将当前项目重命名为指定编辑名称。
    Rename
    {
        /// 当前可解析项目稳定引用。
        reference: String,
        /// 补偿后项目编辑名称。
        new_name: String,
    },
    /// 将当前项目移动回指定父级和名称。
    Move
    {
        /// 当前可解析项目稳定引用。
        reference: String,
        /// 补偿目标父级稳定引用。
        destination_parent_reference: String,
        /// 补偿后项目编辑名称。
        new_name: String,
    },
    /// 将当前项目移入回收站。
    Recycle
    {
        /// 当前可解析项目稳定引用。
        reference: String,
    },
}

/// 追加到原生菜单中的一个 Desktop Tools 产品命令。
pub struct NativeMenuCommand
{
    /// 返回给命令层的稳定命令编号。
    pub id: u32,
    /// 用户可见的中文命令名称。
    pub label: String,
    /// 完整选择集合是否共同支持该命令。
    pub enabled: bool,
    /// 自绘菜单的复选状态（`Some` 在勾选列画 ✓）；Windows 原生菜单不消费此项。
    pub checked: Option<bool>,
    /// 自绘菜单是否按危险命令着色；Windows 原生菜单不消费此项。
    pub danger: bool,
    /// 自绘菜单是否在这一项之前画一条分组分隔线；Windows 原生菜单不消费此项。
    pub separator_before: bool,
}

/// 当前 Shell 菜单需要转发消息的接口版本。
enum MenuMessageHandler
{
    /// 支持返回菜单字符结果的 IContextMenu3。
    ContextMenu3(IContextMenu3),
    /// 支持 owner-drawn 与动态子菜单消息的 IContextMenu2。
    ContextMenu2(IContextMenu2),
}

/// 专用菜单 owner HWND 持有的当前 Shell 菜单接口。
#[derive(Default)]
struct MenuOwnerState
{
    /// TrackPopupMenu 期间接收窗口消息的 Shell 菜单接口。
    handlers: Vec<MenuMessageHandler>,
}

/// 承载 Shell 菜单、owner-drawn 项和原生确认界面的专用 HWND。
pub struct ShellMenuOwner
{
    /// 专用原生 owner 窗口句柄。
    hwnd: HWND,
    /// 窗口过程通过 GWLP_USERDATA 访问的稳定状态地址。
    state: Box<MenuOwnerState>,
}

/// 将 Shell 菜单消息转发到当前 IContextMenu3/2。
unsafe extern "system" fn shell_menu_owner_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT
{
    if (message == WM_ACTIVATEAPP && wparam.0 == 0) || message == WM_CANCELMODE
    {
        let _ = unsafe { EndMenu() }; // 原生菜单失去应用激活时主动结束跟踪。
    }
    if message == WM_NCCREATE
    {
        // CreateWindowExW 提交的专用菜单状态。
        let create = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize) };
    }
    // 当前 owner 窗口关联的专用菜单状态。
    let state = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut MenuOwnerState;
    if !state.is_null() && matches!(message, WM_DRAWITEM | WM_MEASUREITEM | WM_INITMENUPOPUP | WM_MENUCHAR)
    {
        // Shell 菜单处理后返回给窗口消息循环的结果。
        let mut result = LRESULT(0);
        // TrackPopupMenu 期间设置的当前 Shell 菜单接口。
        let handlers = &unsafe { &*state }.handlers;
        let mut handled = false; // 组合菜单需要将动态消息送达每个原生处理器。
        for handler in handlers
        {
            match handler
            {
                MenuMessageHandler::ContextMenu3(menu) =>
                {
                    if unsafe { menu.HandleMenuMsg2(message, wparam, lparam, Some(&mut result)) }.is_ok()
                    {
                        handled = true;
                        if message == WM_MENUCHAR && result.0 != 0
                        {
                            return result;
                        }
                    }
                }
                MenuMessageHandler::ContextMenu2(menu) if unsafe { menu.HandleMenuMsg(message, wparam, lparam) }.is_ok() =>
                {
                    handled = true;
                }
                MenuMessageHandler::ContextMenu2(_) =>
                {}
            }
        }
        if handled
        {
            return result;
        }
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

impl ShellMenuOwner
{
    /// 在 Shell STA 线程创建专用隐藏 owner HWND。
    pub fn create() -> Result<Self, String>
    {
        // 当前进程模块句柄。
        let module = unsafe { GetModuleHandleW(None) }.map_err(|error| format!("获取菜单 owner 模块失败: {error}"))?;
        // 专用 owner 窗口类。
        let class = WNDCLASSW { lpfnWndProc: Some(shell_menu_owner_proc), hInstance: HINSTANCE(module.0), lpszClassName: w!("DesktopToolsShellMenuOwner"), ..Default::default() };
        if unsafe { RegisterClassW(&class) } == 0 && unsafe { GetLastError() } != windows::Win32::Foundation::ERROR_CLASS_ALREADY_EXISTS
        {
            return Err(format!("注册 Shell 菜单 owner 窗口类失败：{}", windows::core::Error::from_win32()));
        }

        // 窗口过程使用的稳定菜单状态。
        let mut state = Box::<MenuOwnerState>::default();
        // 专用隐藏 owner HWND。
        let hwnd = unsafe { CreateWindowExW(WINDOW_EX_STYLE::default(), w!("DesktopToolsShellMenuOwner"), w!(""), WS_POPUP, 0, 0, 0, 0, None, None, Some(HINSTANCE(module.0)), Some((&mut *state as *mut MenuOwnerState).cast())) }.map_err(|error| format!("创建 Shell 菜单 owner HWND 失败: {error}"))?;
        Ok(Self { hwnd, state })
    }

    /// 设置 TrackPopupMenu 期间接收消息的 Shell 菜单接口。
    fn set_context_menu(&mut self, context_menu: &IContextMenu)
    {
        let handler = context_menu.cast::<IContextMenu3>().map(MenuMessageHandler::ContextMenu3).or_else(|_| context_menu.cast::<IContextMenu2>().map(MenuMessageHandler::ContextMenu2)).ok();
        self.state.handlers.extend(handler);
    }

    /// 清除已经关闭的 Shell 菜单接口。
    fn clear_context_menu(&mut self) { self.state.handlers.clear(); }
}

impl Drop for ShellMenuOwner
{
    /// 销毁专用菜单 owner HWND。
    /// 释放适配器持有的原生资源。
    fn drop(&mut self) { let _ = unsafe { DestroyWindow(self.hwnd) }; }
}

/// 原生菜单弹出期间把 owner 临时移入置顶带；Drop 复原，失败只记日志。
///
/// 只改置顶位，不激活、不移动、不改尺寸，也不改 owner 语义（ADR-0007）：
/// 菜单结束后 owner 仍是普通 owner，进度框与确认框不受影响。
pub(crate) struct MenuOwnerTopmost
{
    /// 本次临时置顶的菜单 owner。
    hwnd: HWND,
}

impl MenuOwnerTopmost
{
    /// 进入置顶带；失败不阻断菜单，只留下日志与读回事实。
    pub(crate) fn new(hwnd: HWND) -> Self
    {
        // 置顶请求的系统结果；失败只代表菜单可能被前台窗口遮挡。
        let result = unsafe { SetWindowPos(hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER) };
        if let Err(error) = &result
        {
            crate::log_warn!("Shell：菜单 owner 临时置顶失败，所有者={hwnd:?}，错误={error}");
        }
        else if !menu_owner_topmost(hwnd)
        {
            crate::log_warn!("Shell：菜单 owner 置顶请求已接受但样式未生效，所有者={hwnd:?}"); // 便于真机判断是否退到兜底方案。
        }
        Self { hwnd }
    }
}

impl Drop for MenuOwnerTopmost
{
    /// 菜单结束后立刻移出置顶带，避免同 owner 的进度框与确认框被一并置顶。
    fn drop(&mut self)
    {
        if let Err(error) = unsafe { SetWindowPos(self.hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOOWNERZORDER) }
        {
            crate::log_warn!("Shell：菜单 owner 取消置顶失败，所有者={:?}，错误={error}", self.hwnd);
        }
    }
}

/// 菜单弹出前临时把本线程附加到当前前台线程，借它一次前台切换权；Drop 解除附加。
///
/// 只在 `SetForegroundWindow` 被前台锁拒绝时使用。owner 从未被激活过，切换一旦失败，
/// 菜单既拿不到鼠标捕获（捕获只对前台线程生效），也收不到 `WM_ACTIVATEAPP` 失活通知，
/// 结果就是菜单一直挂着，直到用户点回本进程才被鼠标消息打断。
/// 附加期间两个线程共享输入队列，所以每条返回路径都必须解除——由 Drop 保证。
struct ForegroundBorrow
{
    /// 已附加的 (本线程, 前台线程)；未附加时为 None。
    attached: Option<(u32, u32)>,
}

impl ForegroundBorrow
{
    /// 目标已是前台时什么都不做；否则附加当前前台线程并再切一次。
    fn lend(hwnd: HWND) -> Self
    {
        use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
        unsafe {
            if GetForegroundWindow() == hwnd
            {
                return Self { attached: None };
            }
            use windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId;
            let other = GetWindowThreadProcessId(GetForegroundWindow(), None);
            let current = GetCurrentThreadId();
            if other == 0 || other == current || !AttachThreadInput(current, other, true).as_bool()
            {
                return Self { attached: None };
            }
            let raised = SetForegroundWindow(hwnd).as_bool();
            crate::log_debug!("Shell：借前台线程附加后重试前台，成功={raised}，前台归所有者={}", GetForegroundWindow() == hwnd);
            Self { attached: Some((current, other)) }
        }
    }

    /// 已经抢到前台就立刻解除附加：菜单跟踪期间共享输入队列会把按键送错队列。
    fn release(mut self)
    {
        self.detach();
    }

    /// 解除附加并清空记录；重复调用无副作用。
    fn detach(&mut self)
    {
        if let Some((current, other)) = self.attached.take()
        {
            let _ = unsafe { windows::Win32::System::Threading::AttachThreadInput(current, other, false) };
        }
    }
}

impl Drop for ForegroundBorrow
{
    fn drop(&mut self) { self.detach(); }
}

/// 用指定程序打开一批文件：一次调用把全部路径交给程序，由它自己判断能否处理这些格式。
///
/// 走 Shell 而不是 `CreateProcess`：`.lnk`、`.url`、商店应用与 UAC 提权都靠 Shell 解析。
pub(crate) fn open_with_program(program: &str, files: &[String]) -> Result<(), String>
{
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    if files.is_empty()
    {
        return Ok(());
    }
    // 路径用双引号包住：含空格的文件名才不会被程序当成两个参数。
    let parameters = HSTRING::from(files.iter().map(|file| format!("\"{}\"", file.replace('"', ""))).collect::<Vec<_>>().join(" "));
    let program = HSTRING::from(program);
    let result = unsafe { windows::Win32::UI::Shell::ShellExecuteW(None, windows::core::w!("open"), &program, &parameters, None, SW_SHOWNORMAL) };
    if result.0 as usize <= 32
    {
        // ShellExecuteW 返回的是 HINSTANCE，<= 32 是错误码，不是 HRESULT。
        return Err(format!("ShellExecuteW 返回 {result:?}"));
    }
    Ok(())
}

/// owner 当前是否位于置顶带；仅读扩展样式，不触发任何窗口操作。
pub(crate) fn menu_owner_topmost(hwnd: HWND) -> bool
{
    // 当前扩展样式位。
    let style = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32;
    style & WS_EX_TOPMOST.0 != 0
}

/// Shell 桌面变化通知携带的可选精确重命名事实。
#[derive(Clone, Debug)]
pub enum ShellChangeEvent
{
    /// 需要重新枚举桌面命名空间的普通变化。
    Invalidated,
    /// Shell 通知提供的旧、新稳定引用。
    Renamed
    {
        old_reference: String, new_reference: String
    },
}

/// 持有 Shell 变化通知窗口线程。
pub struct ShellChangeWatcher
{
    /// 接收 SHChangeNotify 消息的隐藏窗口句柄。
    hwnd: isize,
    /// 持续泵送窗口消息的后台线程。
    worker: Option<JoinHandle<()>>,
}

/// Shell 变化通知使用的窗口消息编号。
const SHELL_CHANGE_MESSAGE: u32 = WM_APP + 0x51;

/// Shell 变化通知注册来源。
///
/// 三个来源缺一不可：`SHCNRF_InterruptLevel` 才是文件系统层的新建/删除/重命名；
/// 只挂 `SHCNRF_ShellLevel` 时，直接在桌面目录里新建/删除/重命名文件一条通知都收不到
/// （探针实测 0 条，补上中断级后收到创建、更新、重命名、删除 4 条），
/// 拖到资源管理器后桌面层“慢几秒”就是没有通知、只能等其它刷新触发。
const SHELL_CHANGE_SOURCES: SHCNRF_SOURCE = SHCNRF_SOURCE(SHCNRF_InterruptLevel.0 | SHCNRF_ShellLevel.0 | SHCNRF_NewDelivery.0);

/// 将 SHChangeNotify 消息转换为失效或精确重命名事件。
unsafe extern "system" fn shell_change_window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT
{
    if message == WM_NCCREATE
    {
        // CreateWindowExW 提交的变化事件发送端。
        let create = unsafe { &*(lparam.0 as *const CREATESTRUCTW) };
        unsafe { SetWindowLongPtrW(hwnd, GWLP_USERDATA, create.lpCreateParams as isize) };
    }
    if message == SHELL_CHANGE_MESSAGE
    {
        // 当前变化通知窗口关联的事件发送端。
        let sender = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const Sender<ShellChangeEvent>;
        // Shell 通知锁定后返回的两个绝对 PIDL。
        let mut pidls: *mut *mut ITEMIDLIST = null_mut();
        // Shell 通知事件掩码。
        let mut event = 0;
        // 当前 NewDelivery 通知的共享内存锁。
        let lock = unsafe { SHChangeNotification_Lock(HANDLE(wparam.0 as *mut c_void), lparam.0 as u32, Some(&mut pidls), Some(&mut event)) };
        // 每条通知留一行：能区分“通知没到”与“到了但锁定失败”，是排查桌面层不刷新的第一手证据。
        crate::log_debug!("Shell：收到变化通知，事件=0x{event:08X}，锁定={}", !lock.is_invalid());
        if !lock.is_invalid() && !sender.is_null()
        {
            // 当前通知能够提供的精确变化事实。
            let change = if (event as u32 & (SHCNE_RENAMEITEM.0 | SHCNE_RENAMEFOLDER.0)) != 0 && !pidls.is_null()
            {
                // 重命名前的绝对项目 PIDL。
                let old_pidl = unsafe { *pidls };
                // 重命名后的绝对项目 PIDL。
                let new_pidl = unsafe { *pidls.add(1) };
                match (shell_name(old_pidl, SIGDN_DESKTOPABSOLUTEPARSING), shell_name(new_pidl, SIGDN_DESKTOPABSOLUTEPARSING))
                {
                    (Ok(old_reference), Ok(new_reference)) => ShellChangeEvent::Renamed { old_reference, new_reference },
                    _ => ShellChangeEvent::Invalidated,
                }
            }
            else
            {
                ShellChangeEvent::Invalidated
            };
            let _ = unsafe { &*sender }.send(change);
            let _ = unsafe { SHChangeNotification_Unlock(lock) };
        }
        return LRESULT(0);
    }
    if message == WM_CLOSE
    {
        let _ = unsafe { DestroyWindow(hwnd) };
        return LRESULT(0);
    }
    if message == WM_DESTROY
    {
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// 启动桌面命名空间 SHChangeNotify 监听线程。
///
/// 注册根：桌面命名空间、用户桌面物理目录、公共桌面物理目录；每个根都按 [`SHELL_CHANGE_SOURCES`]
/// 注册（文件系统中断级 + Shell 级 + 共享内存投递），窗口过程把通知转成 [`ShellChangeEvent`]，
/// 协调线程再按 250 ms 合并窗口枚举并发布快照。
///
/// # 手工复现
///
/// 开发版运行中，在桌面新建、重命名、删除文件（可以不经本层，直接用资源管理器或 shell 命令）：
/// 约 0.5 s 内桌面层应更新，日志应出现 `Shell：收到变化通知，事件=0x…` 与
/// `Shell：桌面变化已协调` 各一条。若只有启动时那一条“桌面变化已协调”、后续操作没有这两行，
/// 说明注册来源或消息泵退化（例如只剩 `SHCNRF_ShellLevel`，文件系统变化一条都收不到）。
pub fn start_shell_change_watcher() -> Result<(ShellChangeWatcher, Receiver<ShellChangeEvent>), String>
{
    // 变化事件发送到应用协调线程的通道。
    let (events, receiver) = mpsc::channel();
    // 变化通知窗口启动结果通道。
    let (ready, started) = mpsc::sync_channel(0);
    // 持续泵送 SHChangeNotify 消息的 STA 线程。
    let worker = thread::Builder::new()
        .name("desktop-tools-shell-change".to_string())
        .spawn(move || {
            if let Err(error) = initialize_shell_apartment()
            {
                let _ = ready.send(Err(error));
                return;
            }
            // 当前进程模块句柄。
            let module = match unsafe { GetModuleHandleW(None) }
            {
                Ok(module) => module,
                Err(error) =>
                {
                    uninitialize_shell_apartment();
                    let _ = ready.send(Err(format!("获取 Shell 变化窗口模块失败: {error}")));
                    return;
                }
            };
            // Shell 变化通知窗口类。
            let class = WNDCLASSW { lpfnWndProc: Some(shell_change_window_proc), hInstance: HINSTANCE(module.0), lpszClassName: w!("DesktopToolsShellChangeWatcher"), ..Default::default() };
            if unsafe { RegisterClassW(&class) } == 0
            {
                uninitialize_shell_apartment();
                let _ = ready.send(Err("注册 Shell 变化窗口类失败".to_string()));
                return;
            }
            // 当前窗口过程生命周期内保持稳定的事件发送端。
            let events = Box::new(events);
            // 接收桌面变化消息的隐藏窗口。
            let hwnd = match unsafe { CreateWindowExW(WINDOW_EX_STYLE::default(), w!("DesktopToolsShellChangeWatcher"), w!(""), WS_POPUP, 0, 0, 0, 0, None, None, Some(HINSTANCE(module.0)), Some((&*events as *const Sender<ShellChangeEvent>).cast())) }
            {
                Ok(hwnd) => hwnd,
                Err(error) =>
                {
                    uninitialize_shell_apartment();
                    let _ = ready.send(Err(format!("创建 Shell 变化窗口失败: {error}")));
                    return;
                }
            };
            // 桌面命名空间、用户桌面物理目录和公共桌面物理目录 PIDL。
            let roots = match (unsafe { SHGetSpecialFolderLocation(None, CSIDL_DESKTOP as i32) }, unsafe { SHGetKnownFolderIDList(&FOLDERID_Desktop, 0, None) }, unsafe { SHGetKnownFolderIDList(&FOLDERID_PublicDesktop, 0, None) })
            {
                (Ok(namespace), Ok(user), Ok(public)) => vec![OwnedPidl(namespace), OwnedPidl(user), OwnedPidl(public)],
                (namespace, user, public) =>
                {
                    let _ = unsafe { DestroyWindow(hwnd) };
                    uninitialize_shell_apartment();
                    let _ = ready.send(Err(format!("读取桌面变化根 PIDL 失败，命名空间={namespace:?}，用户桌面={user:?}，公共桌面={public:?}")));
                    return;
                }
            };
            let mut registrations = Vec::new(); // 三个根分别使用 cEntries=1 的 Shell 变化注册标识。
            for root in &roots
            {
                let entry = SHChangeNotifyEntry { pidl: root.0, fRecursive: false.into() }; // 当前根直接子项的变化注册项。
                let registration = unsafe { SHChangeNotifyRegister(hwnd, SHELL_CHANGE_SOURCES, SHCNE_ALLEVENTS.0 as i32, SHELL_CHANGE_MESSAGE, 1, &entry) }; // 当前根独立的 Shell 变化注册标识。
                if registration == 0
                {
                    for registration in registrations
                    {
                        let _ = unsafe { SHChangeNotifyDeregister(registration) };
                    }
                    let _ = unsafe { DestroyWindow(hwnd) };
                    uninitialize_shell_apartment();
                    let _ = ready.send(Err("注册桌面 Shell 变化通知失败".to_string()));
                    return;
                }
                registrations.push(registration);
            }
            let mut config_watches = match SourceConfigWatch::create_all()
            {
                Ok(watches) => watches,
                Err(error) =>
                {
                    for registration in registrations
                    {
                        let _ = unsafe { SHChangeNotifyDeregister(registration) };
                    }
                    let _ = unsafe { DestroyWindow(hwnd) };
                    uninitialize_shell_apartment();
                    let _ = ready.send(Err(error));
                    return;
                }
            }; // 同一 Shell 消息线程持有全部注册表订阅。
            let handles = config_watches.iter().map(|watch| watch.event).collect::<Vec<_>>(); // 等待中的系统通知事件。
            let _ = ready.send(Ok(hwnd.0 as isize));
            crate::log_info!("桌面来源：显示配置与策略监听已启动");

            // Shell 变化线程持续运行的 Windows 消息。
            let mut message = MSG::default();
            'messages: loop
            {
                let result = unsafe { MsgWaitForMultipleObjects(Some(&handles), false, u32::MAX, QS_ALLINPUT) }; // 注册表事件与 Shell 消息共同唤醒。
                if (result.0 as usize) < config_watches.len()
                {
                    crate::log_debug!("桌面来源：收到注册表配置变化通知，订阅索引={}", result.0);
                    if let Err(error) = config_watches[result.0 as usize].rearm()
                    {
                        crate::log_error!("桌面来源：配置监听重新注册失败，错误：{error}");
                        break;
                    }
                    let _ = events.send(ShellChangeEvent::Invalidated);
                }
                else if result.0 as usize != config_watches.len()
                {
                    crate::log_error!("桌面来源：等待配置变化失败，状态：{}", result.0);
                    break;
                }
                while unsafe { PeekMessageW(&mut message, None, 0, 0, PM_REMOVE) }.as_bool()
                {
                    if message.message == WM_QUIT
                    {
                        break 'messages;
                    }
                    unsafe {
                        let _ = TranslateMessage(&message);
                        DispatchMessageW(&message);
                    }
                }
            }
            for registration in registrations
            {
                let _ = unsafe { SHChangeNotifyDeregister(registration) };
            }
            drop(roots);
            drop(events);
            uninitialize_shell_apartment();
        })
        .map_err(|error| format!("启动 Shell 变化通知线程失败: {error}"))?;
    // 已创建的变化通知窗口句柄。
    let hwnd = started.recv().map_err(|error| format!("等待 Shell 变化通知启动失败: {error}"))??;
    Ok((ShellChangeWatcher { hwnd, worker: Some(worker) }, receiver))
}

impl Drop for ShellChangeWatcher
{
    /// 请求变化通知窗口退出并等待线程释放注册。
    /// 释放适配器持有的原生资源。
    fn drop(&mut self)
    {
        let _ = unsafe { PostMessageW(Some(HWND(self.hwnd as *mut c_void)), WM_CLOSE, WPARAM(0), LPARAM(0)) };
        if let Some(worker) = self.worker.take()
        {
            let _ = worker.join();
        }
    }
}

/// 使用 Shell 默认动词打开一个或多个桌面项目。
pub fn open_desktop_items(references: &[String]) -> Result<(), String>
{
    if references.is_empty()
    {
        return Err("桌面项目选择为空".to_string());
    }
    for reference in references
    {
        // 当前稳定引用重新解析得到的绝对 PIDL。
        let pidl = parse_desktop_item_reference(reference)?;
        // 使用 PIDL 调用 Shell 默认打开动词的参数。
        let mut invocation = SHELLEXECUTEINFOW { cbSize: size_of::<SHELLEXECUTEINFOW>() as u32, fMask: SEE_MASK_IDLIST, lpVerb: w!("open"), nShow: SW_SHOWNORMAL.0, lpIDList: pidl.0.cast(), ..Default::default() };
        unsafe { ShellExecuteExW(&mut invocation) }.map_err(|error| format!("Shell 默认打开失败，项目={reference}，错误={error}"))?;
    }
    Ok(())
}

/// 保留 Shell 隐藏的快捷方式后缀，普通文件仍允许显式修改扩展名。
fn shortcut_rename_name(source_path: Option<&str>, new_name: &str) -> String
{
    let extension = source_path.and_then(|path| std::path::Path::new(path).extension()).and_then(|value| value.to_str()); // 真实文件类型。
    match extension
    {
        Some(extension) if extension.eq_ignore_ascii_case("lnk") || extension.eq_ignore_ascii_case("url") =>
        {
            let suffix = format!(".{extension}"); // 保留原始大小写的快捷方式后缀。
            if new_name.to_ascii_lowercase().ends_with(&suffix.to_ascii_lowercase())
            {
                new_name.to_string()
            }
            else
            {
                format!("{new_name}{suffix}")
            }
        }
        _ => new_name.to_string(),
    }
}

/// 使用 IFileOperation 重命名单个桌面项目并返回 Shell 实际结果。
pub fn rename_desktop_item(owner: &ShellMenuOwner, reference: &str, new_name: &str) -> Result<ShellOperationResult, String>
{
    let new_name = new_name.trim(); // 提交给 Shell 的用户可见新名称。
    if new_name.is_empty() || new_name.contains('\0')
    {
        return Err("桌面项目新名称无效".to_string());
    }
    let item = resolve_shell_item(reference)?; // 等待重命名的真实 Shell 项目。
    let operation = create_file_operation(owner, FOF_ALLOWUNDO | FOFX_ADDUNDORECORD)?; // 写入系统撤销记录的原生文件操作。
    let (sink, results) = create_operation_sink(); // 捕获实际重命名结果的进度回调。
    let source_path = shell_item_name(&item, SIGDN_FILESYSPATH).ok(); // 真实文件路径，不依赖隐藏后缀的显示名。
    let shell_name = HSTRING::from(shortcut_rename_name(source_path.as_deref(), new_name)); // 保留快捷方式类型。
    unsafe { operation.RenameItem(&item, &shell_name, &sink) }.map_err(|error| format!("提交 Shell 重命名失败: {error}"))?;
    perform_file_operation(&operation, ShellOperationKind::Rename, true, false, None, results)
}

/// 使用 IFileOperation 将选择集合移入回收站或永久删除。
pub fn delete_desktop_items(owner: &ShellMenuOwner, references: &[String], permanent: bool) -> Result<ShellOperationResult, String>
{
    validate_reference_selection(references)?;
    // 回收站删除写入撤销记录，永久删除保留系统原生警告。
    let flags = if permanent
    {
        FOF_WANTNUKEWARNING
    }
    else
    {
        FOF_ALLOWUNDO | FOFX_ADDUNDORECORD | FOFX_RECYCLEONDELETE
    };
    let operation = create_file_operation(owner, flags)?; // 承载完整删除选择集合的原生操作。
    let (sink, results) = create_operation_sink(); // 捕获每个项目实际删除状态的进度回调。
    for reference in references
    {
        let item = resolve_shell_item(reference)?; // 当前等待删除的真实 Shell 项目。
        unsafe { operation.DeleteItem(&item, &sink) }.map_err(|error| format!("提交 Shell 删除失败，项目={reference}，错误={error}"))?;
    }
    perform_file_operation(&operation, if permanent { ShellOperationKind::PermanentDelete } else { ShellOperationKind::Recycle }, !permanent, permanent, None, results)
}

/// 使用新的 IFileOperation 执行统一时间线的重命名、移动或回收补偿。
pub fn compensate_desktop_items(owner: &ShellMenuOwner, kind: ShellOperationKind, actions: Vec<ShellCompensationAction>, proofs: Vec<super::file_proof::FileProof>) -> Result<ShellOperationResult, String>
{
    if actions.is_empty() || actions.len() != proofs.len()
    {
        return Err("Shell 补偿集合或安全依据无效".into());
    }
    let mut completed_items = Vec::new(); // 每个独立顶层补偿立即加入结果，后续失败不会清空。
    let mut aborted = false;
    let mut operation_error = None;
    for (action, expected) in actions.into_iter().zip(proofs)
    {
        let reference = match &action
        {
            ShellCompensationAction::Rename { reference, .. } | ShellCompensationAction::Move { reference, .. } | ShellCompensationAction::Recycle { reference } => reference.clone(),
        };
        let completed = (|| {
            if !expected.unchanged()
            {
                return Err("文件身份、内容或后代已经变化，保留当前文件".to_string());
            }
            let flags = if matches!(&action, ShellCompensationAction::Recycle { .. })
            {
                FOF_ALLOWUNDO | FOFX_ADDUNDORECORD | FOFX_RECYCLEONDELETE
            }
            else
            {
                FOF_ALLOWUNDO | FOFX_ADDUNDORECORD
            };
            let operation = create_file_operation(owner, flags)?;
            let (sink, results) = create_operation_sink_with_proof(Some(expected.clone())); // Pre 回调再次验证源和目标冲突。
            let cookie = unsafe { operation.Advise(&sink) }.map_err(|error| error.to_string())?;
            let queued = (|| -> Result<(), String> {
                let item = resolve_shell_item(&reference)?;
                match action
                {
                    ShellCompensationAction::Rename { new_name, .. } =>
                    {
                        let source_path = shell_item_name(&item, SIGDN_FILESYSPATH).ok();
                        let name = HSTRING::from(shortcut_rename_name(source_path.as_deref(), &new_name));
                        unsafe { operation.RenameItem(&item, &name, None) }.map_err(|error| error.to_string())
                    }
                    ShellCompensationAction::Move { destination_parent_reference, new_name, .. } =>
                    {
                        let destination = resolve_shell_item(&destination_parent_reference)?;
                        unsafe { operation.MoveItem(&item, &destination, &HSTRING::from(new_name), None) }.map_err(|error| error.to_string())
                    }
                    ShellCompensationAction::Recycle { .. } => unsafe { operation.DeleteItem(&item, None) }.map_err(|error| error.to_string()),
                }
            })();
            if let Err(error) = queued
            {
                let _ = unsafe { operation.Unadvise(cookie) };
                return Err(error);
            }
            let completed = perform_file_operation(&operation, kind, true, false, None, results);
            let _ = unsafe { operation.Unadvise(cookie) };
            completed
        })();
        match completed
        {
            Ok(mut result) =>
            {
                aborted |= result.aborted;
                operation_error = operation_error.or(result.operation_error);
                if !result.items.iter().any(|item| item.source_reference == reference)
                {
                    result.items.push(ShellOperationItemResult { proof: None, compensation_blocked: Some("缺少根补偿完成反馈".into()), source_reference: reference.clone(), result_reference: None, succeeded: false, result_code: windows::Win32::Foundation::E_UNEXPECTED.0, source_parent_reference: None, source_name: None, result_parent_reference: None, result_name: None });
                }
                for item in &mut result.items
                {
                    if !item.succeeded && item.source_reference == reference && expected.unchanged()
                    {
                        item.proof = Some(expected.clone());
                    } // 已明确未变化的失败源才允许用户重试。
                }
                completed_items.extend(result.items);
            }
            Err(error) =>
            {
                operation_error.get_or_insert(windows::Win32::Foundation::E_FAIL.0);
                completed_items.push(ShellOperationItemResult { proof: expected.unchanged().then_some(expected), compensation_blocked: Some(error), source_reference: reference, result_reference: None, succeeded: false, result_code: windows::Win32::Foundation::E_FAIL.0, source_parent_reference: None, source_name: None, result_parent_reference: None, result_name: None });
            }
        }
        if aborted
        {
            break;
        }
    }
    let completion = operation_error.map_or(Ok(()), |code| Err(windows::core::Error::from_hresult(HRESULT(code))));
    Ok(completed_file_operation(kind, true, false, None, completion, Ok(BOOL::from(aborted)), completed_items))
}

/// 将完整 Shell IDataObject 放入系统剪贴板并保留复制或剪切效果。
pub fn set_desktop_item_clipboard(owner: &ShellMenuOwner, references: &[String], cut: bool) -> Result<ShellOperationResult, String>
{
    validate_reference_selection(references)?;
    let data_object = if references.iter().all(|reference| std::path::Path::new(reference).is_absolute())
    {
        filesystem_data_object(references)? // 门户使用绝对文件系统路径，绑定真实 Shell 项目。
    }
    else
    {
        desktop_data_object(owner.hwnd, references)? // 桌面项目继续使用桌面命名空间。
    };
    let effect = if cut { DROPEFFECT_MOVE } else { DROPEFFECT_COPY }; // 系统剪贴板使用的首选投放效果。
    set_drop_effect(&data_object, CFSTR_PREFERREDDROPEFFECT, effect)?;
    unsafe { OleSetClipboard(&data_object) }.map_err(|error| format!("写入系统 Shell 剪贴板失败: {error}"))?;
    // 已成功包含在系统数据对象中的选择项目结果。
    let items = references.iter().map(|reference| ShellOperationItemResult { proof: None, compensation_blocked: None, source_reference: reference.clone(), result_reference: Some(reference.clone()), succeeded: true, result_code: S_OK.0, source_parent_reference: None, source_name: None, result_parent_reference: None, result_name: None }).collect::<Vec<_>>();
    let kind = if cut { ShellOperationKind::Cut } else { ShellOperationKind::Copy }; // 当前系统剪贴板操作类型。
    Ok(ShellOperationResult {
        operation_id: 0,
        completed_at_unix_micros: 0,
        kind,
        aborted: false,
        operation_error: None, // 当前操作没有整体原生错误。
        reversible: false,
        permanent: false,
        effect: Some(drop_effect_name(effect).to_string()),
        message: format!("已{} {} 个项目到系统剪贴板", if cut { "剪切" } else { "复制" }, references.len()),
        items,
    })
}

/// 门户无桌面项目身份时直接使用绝对路径写入剪贴板。
pub fn set_desktop_item_clipboard_for_paths(references: &[String], cut: bool) -> Result<ShellOperationResult, String>
{
    validate_reference_selection(references)?;
    let data_object = filesystem_data_object(references)?;
    let effect = if cut { DROPEFFECT_MOVE } else { DROPEFFECT_COPY };
    set_drop_effect(&data_object, CFSTR_PREFERREDDROPEFFECT, effect)?;
    unsafe { OleSetClipboard(&data_object) }.map_err(|error| format!("写入门户系统剪贴板失败：{error}"))?;
    let kind = if cut { ShellOperationKind::Cut } else { ShellOperationKind::Copy };
    Ok(ShellOperationResult { operation_id: 0, completed_at_unix_micros: 0, kind, aborted: false, operation_error: None, reversible: false, permanent: false, effect: Some(drop_effect_name(effect).to_string()), message: format!("已{} {} 个项目到系统剪贴板", if cut { "剪切" } else { "复制" }, references.len()), items: references.iter().map(|reference| ShellOperationItemResult { proof: None, compensation_blocked: None, source_reference: reference.clone(), result_reference: Some(reference.clone()), succeeded: true, result_code: S_OK.0, source_parent_reference: None, source_name: None, result_parent_reference: None, result_name: None }).collect() })
}

/// 使用系统剪贴板 IDataObject 和 IFileOperation 粘贴到桌面命名空间。
pub fn paste_desktop_items(owner: &ShellMenuOwner) -> Result<ShellOperationResult, String>
{
    let data_object = unsafe { OleGetClipboard() }.map_err(|error| format!("读取系统 Shell 剪贴板失败: {error}"))?; // 当前系统剪贴板完整数据对象。
    let preferred_effect = read_drop_effect(&data_object, CFSTR_PREFERREDDROPEFFECT).unwrap_or(DROPEFFECT_COPY); // 剪切或复制来源声明的首选效果。
    let effect = if (preferred_effect & DROPEFFECT_MOVE).0 != 0 { DROPEFFECT_MOVE } else { DROPEFFECT_COPY }; // 本次粘贴交给 IFileOperation 的真实动作。
    transfer_desktop_data(owner, &data_object, effect, None)
}

/// 使用系统剪贴板粘贴到指定门户目录。
pub fn paste_folder_portal_items(owner: &ShellMenuOwner, directory: &str) -> Result<ShellOperationResult, String>
{
    let data_object = unsafe { OleGetClipboard() }.map_err(|error| format!("读取系统 Shell 剪贴板失败：{error}"))?;
    let preferred = read_drop_effect(&data_object, CFSTR_PREFERREDDROPEFFECT).unwrap_or(DROPEFFECT_COPY);
    let effect = if (preferred & DROPEFFECT_MOVE).0 != 0 { DROPEFFECT_MOVE } else { DROPEFFECT_COPY };
    transfer_data_to_directory(owner, &data_object, effect, Some(directory), None)
}

/// 在 Shell STA 将数据对象复制或移动到当前用户真实桌面，供剪贴板与原生投放共同执行。
pub(crate) fn transfer_desktop_data(owner: &ShellMenuOwner, data_object: &IDataObject, effect: DROPEFFECT, selected: Option<&[String]>) -> Result<ShellOperationResult, String> { transfer_data_to_directory(owner, data_object, effect, None, selected) }

/// 将 IDataObject 交给 IFileOperation，目标为指定文件系统目录。
pub(crate) fn transfer_data_to_directory(owner: &ShellMenuOwner, data_object: &IDataObject, effect: DROPEFFECT, directory: Option<&str>, selected: Option<&[String]>) -> Result<ShellOperationResult, String>
{
    if effect != DROPEFFECT_COPY && effect != DROPEFFECT_MOVE
    {
        return Err("桌面文件传输只接受复制或移动效果".to_string());
    }
    crate::log_debug!("开始传输，线程={}，目标={}，效果={}，选择数量={}", unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }, directory.unwrap_or("<Desktop>"), drop_effect_name(effect), selected.map_or(0, <[String]>::len));
    let destination: IShellItem = if let Some(directory) = directory
    {
        let parsing_path = shell_parsing_path(directory); // Shell 解析接口不接受 Rust canonicalize 产生的 extended-length 前缀。
        unsafe { SHCreateItemFromParsingName(&HSTRING::from(&parsing_path), None) }.map_err(|error| {
            crate::log_error!("创建门户 Shell 目标失败，原路径={}，解析路径={}，HRESULT={:#010x}", directory, parsing_path, error.code().0);
            format!("创建门户 Shell 目标失败: {error}")
        })?
    }
    else
    {
        let desktop_pidl = unsafe { SHGetKnownFolderIDList(&FOLDERID_Desktop, KF_FLAG_DEFAULT.0 as u32, None) }.map(OwnedPidl).map_err(|error| format!("读取用户桌面目标失败: {error}"))?;
        unsafe { SHCreateItemFromIDList(desktop_pidl.0) }.map_err(|error| format!("创建桌面 Shell 目标失败: {error}"))?
    }; // IFileOperation 使用的真实目标目录。
    crate::log_debug!("目标 Shell item 已创建，目标={}", directory.unwrap_or("<Desktop>"));
    let filesystem_sources = super::drop_target::filesystem_drop_items(data_object); // 已存在文件的逐项传输路径；虚拟剪贴板仍交给 Shell 批量接口。
    crate::log_debug!("IDataObject 来源提取完成，数量={}，来源={}", filesystem_sources.as_ref().map_or(0, Vec::len), filesystem_sources.as_ref().map(|sources| sources.join(" | ")).unwrap_or_else(|| "<无法提取文件系统来源>".into()));
    if selected.is_some() && filesystem_sources.is_none()
    {
        return Err("投放数据不包含完整文件系统来源".into());
    }
    if let Some(all_sources) = filesystem_sources
    {
        let sources = selected.unwrap_or(&all_sources); // 混合投放只传输新来源，Ctrl 则由调用方选择整组。
        validate_reference_selection(sources)?;
        if sources.iter().any(|source| !all_sources.contains(source))
        {
            return Err("传输来源不属于本次拖放数据".into());
        }
        let mut completed_items = Vec::new(); // 已实际完成的顶层结果，不会被后续失败抹去。
        let mut aborted = false; // 用户取消停止剩余项目。
        let mut operation_error = None; // 逐项执行期间首个整体错误。
        for reference in sources
        {
            crate::log_debug!("排队逐项传输，来源={reference}，目标={}", directory.unwrap_or("<Desktop>"));
            let before = shell_file_proof(reference).ok(); // 源完整内容只用于判断新结果是否完整，不保存副本。
            let completed = (|| {
                let source = resolve_shell_item(reference)?; // 每个顶层来源独立执行，目录后代仍由 Shell 管理。
                let operation = create_file_operation(owner, FOF_ALLOWUNDO | FOFX_ADDUNDORECORD)?;
                let (sink, results) = create_operation_sink();
                let cookie = unsafe { operation.Advise(&sink) }.map_err(|error| error.to_string())?; // 全局回调收集目录部分完成事实。
                let queued = if effect == DROPEFFECT_MOVE
                {
                    unsafe { operation.MoveItem(&source, &destination, PCWSTR::null(), None) }
                }
                else
                {
                    unsafe { operation.CopyItem(&source, &destination, PCWSTR::null(), None) }
                };
                if let Err(error) = queued
                {
                    let _ = unsafe { operation.Unadvise(cookie) };
                    return Err(error.to_string());
                }
                let completed = perform_file_operation(&operation, ShellOperationKind::Paste, true, false, Some(effect), results);
                let _ = unsafe { operation.Unadvise(cookie) };
                completed
            })();
            let mut item = match completed
            {
                Ok(mut completed) =>
                {
                    aborted |= completed.aborted;
                    operation_error = operation_error.or(completed.operation_error);
                    completed.items.iter().position(|item| &item.source_reference == reference).map(|index| completed.items.remove(index)).unwrap_or(ShellOperationItemResult { proof: None, compensation_blocked: Some("缺少顶层完成回调".into()), source_reference: reference.clone(), result_reference: None, succeeded: false, result_code: windows::Win32::Foundation::E_UNEXPECTED.0, source_parent_reference: None, source_name: None, result_parent_reference: None, result_name: None })
                }
                Err(error) =>
                {
                    operation_error.get_or_insert(windows::Win32::Foundation::E_FAIL.0);
                    ShellOperationItemResult { proof: None, compensation_blocked: Some(error), source_reference: reference.clone(), result_reference: None, succeeded: false, result_code: windows::Win32::Foundation::E_FAIL.0, source_parent_reference: None, source_name: None, result_parent_reference: None, result_name: None }
                }
            }; // 失败仍有明确来源，不把目录后代提升为根结果。
            if item.compensation_blocked.is_none()
            {
                let after = item.proof.take().or_else(|| item.result_reference.as_deref().and_then(|reference| shell_file_proof(reference).ok())); // DONT_PROCESS_CHILDREN 也需要完整结果证据。
                match (before, after)
                {
                    (Some(before), Some(after)) if before.same_contents(&after) =>
                    {
                        if item.result_code == windows::Win32::UI::Shell::COPYENGINE_S_DONT_PROCESS_CHILDREN.0
                        {
                            item.succeeded = true;
                        }
                        if item.succeeded
                        {
                            item.proof = Some(after);
                        }
                    }
                    (Some(_), Some(_)) =>
                    {
                        item.succeeded = false;
                        item.compensation_blocked = Some("结果内容与传输前来源不一致，保留文件并等待核对".into());
                    }
                    _ => item.compensation_blocked = Some("缺少完整来源或结果安全证据".into()),
                }
            }
            crate::log_debug!("逐项传输完成，来源={}，成功={}，HRESULT={:#010x}，结果={}，阻止原因={}", item.source_reference, u8::from(item.succeeded), item.result_code, item.result_reference.as_deref().unwrap_or("<无>"), item.compensation_blocked.as_deref().unwrap_or("<无>"));
            completed_items.push(item);
            if aborted
            {
                break;
            }
        }
        let completion = operation_error.map_or(Ok(()), |code| Err(windows::core::Error::from_hresult(HRESULT(code)))); // 整体错误与已完成部分同时返回。
        let reversible = completed_items.iter().any(|item| item.succeeded && item.proof.is_some());
        return Ok(completed_file_operation(ShellOperationKind::Paste, reversible, false, Some(effect), completion, Ok(BOOL::from(aborted)), completed_items));
    }
    let operation = create_file_operation(owner, FOF_ALLOWUNDO | FOFX_ADDUNDORECORD)?; // 支持系统撤销的粘贴操作。
    let (sink, results) = create_operation_sink(); // 收集粘贴产生的复制或移动实际结果。
    let cookie = unsafe { operation.Advise(&sink) }.map_err(|error| format!("监听 Shell 粘贴结果失败: {error}"))?; // 全局粘贴回调注册标识。
    let objects: IUnknown = data_object.cast().map_err(|error| format!("转换 Shell 剪贴板对象失败: {error}"))?; // IFileOperation 批量接口接收的数据对象。
    // 根据剪贴板首选效果提交移动或复制。
    let queued = if effect == DROPEFFECT_MOVE
    {
        unsafe { operation.MoveItems(&objects, &destination) }
    }
    else
    {
        unsafe { operation.CopyItems(&objects, &destination) }
    };
    if let Err(error) = queued
    {
        let _ = unsafe { operation.Unadvise(cookie) };
        return Err(format!("提交 Shell 粘贴失败: {error}"));
    }
    let result = perform_file_operation(&operation, ShellOperationKind::Paste, true, false, Some(effect), results); // 完成后返回的粘贴实际结果。
    let _ = unsafe { operation.Unadvise(cookie) };
    result
}

/// 在当前 Shell apartment 从已校验文件路径重建数据对象并执行目录传输。
pub(crate) fn transfer_paths_to_directory(owner: &ShellMenuOwner, effect: DROPEFFECT, directory: Option<&str>, references: &[String]) -> Result<ShellOperationResult, String>
{
    let data = filesystem_data_object(references)?;
    transfer_data_to_directory(owner, &data, effect, directory, Some(references))
}

/// 拖放源线程的 OLE 公寓守卫：`DoDragDrop` 要求调用线程先 `OleInitialize`。
///
/// 按引用计数进入/退出：线程已有公寓时 `OleInitialize` 返回 S_FALSE，也要配对一次
/// `OleUninitialize`（与 [`initialize_shell_apartment`] 同一语义），不能在拖放后把别处的公寓清掉。
struct OleApartment
{
    /// 本次 `OleInitialize` 是否成功；失败或已是公寓都不影响返回，由调用方决定是否记录。
    initialized: bool,
}

impl OleApartment
{
    fn enter() -> Self
    {
        Self { initialized: unsafe { OleInitialize(None) }.is_ok() }
    }

    /// 本线程当前是否已具备 OLE 公寓；进入后为假只有初始化失败一种可能。
    fn active(&self) -> bool { self.initialized }
}

impl Drop for OleApartment
{
    fn drop(&mut self)
    {
        if self.initialized
        {
            unsafe { OleUninitialize() };
        }
    }
}

/// 拖放期间的鼠标捕获守卫：把捕获交给输入线程的源窗口，让 OLE 模态循环收到移动与松键。
///
/// 只接管调用线程自己的窗口；`DoDragDrop` 返回后若捕获仍归该窗口就释放，不碰别处的捕获。
struct DragCapture(Option<HWND>);

impl DragCapture
{
    fn acquire(window: Option<isize>) -> Self
    {
        let hwnd = window.map(|raw| HWND(raw as *mut c_void));
        if let Some(hwnd) = hwnd
        {
            unsafe { windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(hwnd) };
        }
        Self(hwnd)
    }
}

impl Drop for DragCapture
{
    fn drop(&mut self)
    {
        if let Some(hwnd) = self.0 && unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() } == hwnd
        {
            let _ = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::ReleaseCapture() };
        }
    }
}

/// 按已校验输入创建拖放数据对象；只能在真正调用 `DoDragDrop` 的线程上调用。
///
/// 桌面子项与收集条目都走同一入口；收集条目只使用普通文件的 48×48 系统图标拖动图。
pub(crate) fn build_prepared_drag_data(prepared: &crate::backend::platform::shell::PreparedShellDrag) -> Result<IDataObject, String>
{
    match &prepared.collect
    {
        // 收集项只取真实文件的系统图标；桌面普通项目的缓存缩略图不参与收集拖出。
        Some((_, text)) => collect_data_object(&prepared.references, text),
        None => drag_data_object(HWND::default(), &prepared.references, prepared.portal_source, prepared.image.as_deref()),
    }
}

/// 收集箱只是内容的来源库：向外拖出只允许复制，不能让外部目标把库内底稿或链接原文件移走。
fn drag_allowed_effects(collect_source: bool) -> DROPEFFECT
{
    if collect_source { DROPEFFECT_COPY } else { DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK }
}

/// 在同一线程创建 Shell 数据对象并启动跨 Desktop Tools、Explorer 和其他程序的 OLE 拖放。
///
/// Shell 拖放数据对象不是敏捷对象：在别的 STA 创建、解析后再登记会被 RPC_E_WRONG_THREAD 拒绝，
/// 所以数据对象、拖动源、会话登记和 `DoDragDrop` 全部在调用线程自己的 OLE 公寓里完成。
/// `owner_window` 非空时先把鼠标捕获交给该窗口：调用线程必须是拥有输入窗口与捕获的原生输入线程。
pub fn start_desktop_item_drag(prepared: crate::backend::platform::shell::PreparedShellDrag, pointer_offset: crate::contracts::WorkspacePoint, source_positions: Option<Vec<crate::contracts::WorkspacePoint>>, lifetime: Arc<DragLifetime>, owner_window: Option<isize>) -> Result<ShellOperationResult, String>
{
    // 桌面接管模式启动时没有 WebView 宿主窗口，tao 只在首次建窗时才 OleInitialize：
    // 本线程可能还没有 OLE 公寓，DoDragDrop 会直接以 CO_E_NOTINITIALIZED 失败。
    let apartment = OleApartment::enter();
    if !apartment.active()
    {
        crate::log_error!("拖放：当前线程 OLE 公寓初始化失败，系统拖放不可用，来源数={}", prepared.references.len());
    }
    let references = &prepared.references;
    let portal_source = prepared.portal_source;
    let collect_names = prepared.collect.as_ref().map(|(names, _)| names.clone()); // 收集条目身份只取自本进程登记。
    let collect_source = collect_names.is_some(); // 收集来源仍与外部文件共用数据对象和系统拖放协商；登记身份只用于拒收本进程收集目标。
    // 阶段日志：准备 → 登记 → DoDragDrop 返回；失败时能直接看出停在哪一步。
    crate::log_info!("拖放：源数据对象准备开始，项目数量={}，收集源={}", references.len(), u8::from(collect_source));
    let data_object = build_prepared_drag_data(&prepared).map_err(|error| {
        crate::log_error!("拖放：源数据对象准备失败：{error}");
        format!("创建系统拖放数据对象失败：{error}")
    })?; // 数据对象必须在当前 OLE 公寓内创建，不能跨线程复用。
    crate::log_info!("拖放：源数据对象准备完成，项目数量={}", references.len());
    let drop_started = Arc::new(AtomicBool::new(false)); // 目标已经开始 Drop 后不得取消真实文件操作。
    let drop_source: IDropSource = ShellDragSource { lifetime: lifetime.clone(), drop_started: Arc::clone(&drop_started) }.into(); // 使用系统默认光标的 OLE 拖动源。
    let allowed = drag_allowed_effects(collect_source); // 桌面/门户项目参与完整协商；收集条目始终复制出，源库保留。
    let mut effect = DROPEFFECT_NONE; // DoDragDrop 返回的最终系统效果。
    let session = super::drop_target::SourceDragGuard::register(&data_object, references, pointer_offset, portal_source, collect_names, source_positions).map_err(|error| {
        // 登记失败多半是跨了公寓：阶段、HRESULT 与来源数一起留下。
        crate::log_error!("拖放：登记系统拖动会话失败，HRESULT={:#010x}，来源数={}，错误={error}", error.code().0, references.len());
        format!("登记系统拖动会话失败：{error}")
    })?; // 原生目标只认可本次完整数据对象。
    crate::log_info!("拖放：系统拖动会话已登记，项目数量={}", references.len());
    let source_thread = unsafe { windows::Win32::System::Threading::GetCurrentThreadId() }; // COM 与 OLE 所属 STA。
    let (stop_release_watch, release_watch) = watch_source_drag_release(source_thread, Arc::clone(&drop_started), lifetime.clone())?; // 松键检查不依赖可能失去消息的源循环。
    // 启动前置条件与占位**只走一处**（`run_source_drag_session`）：闸门先于占位、CAS 抢占、
    // RAII 还原；这里不复制同一套逻辑，避免两处顺序不一致又退回自拒。
    // 先在输入线程把捕获交给源窗口：OLE 模态循环靠本线程捕获收鼠标移动与释放。
    let capture = DragCapture::acquire(owner_window);
    let pressed = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState(windows::Win32::UI::Input::KeyboardAndMouse::VK_LBUTTON.0 as i32) } < 0;
    crate::log_info!("拖放：DoDragDrop 开始，项目数量={}，允许效果={:#010x}，源窗口捕获={}", references.len(), allowed.0, u8::from(capture.0.is_some()));
    let outcome = run_source_drag_session(pressed && lifetime.begin(), references.len(), || unsafe { DoDragDrop(&data_object, &drop_source, allowed, &mut effect) });
    let status = match outcome
    {
        Ok(effect) => effect,
        Err(blocker) =>
        {
            // 异步交接期间已经松开鼠标、已有在途拖放、没有来源，或抢占失败：都不能在新位置补做一次投放。
            crate::log_warn!("拖放：未启动系统拖放（{blocker:?}）");
            DRAGDROP_S_CANCEL
        }
    };
    crate::log_info!("拖放：DoDragDrop 返回，状态={status:?}，系统效果={}，内部布局已提交={}", effect.0, session.layout_committed());
    drop_started.store(true, Ordering::Release);
    let _ = stop_release_watch.send(()); // 不让检查线程延续到下一个用户操作。
    if release_watch.join().is_err()
    {
        crate::log_error!("拖放：释放检查线程异常结束");
    }
    // 占位的还原由 `run_source_drag_session` 的 RAII 守卫负责，这里不再手动清除。
    crate::log_info!("拖放：OLE 源会话结束，状态={status:?}，系统效果={}，内部布局已提交={}", effect.0, session.layout_committed());
    if status.is_err() && !session.layout_committed()
    {
        // DoDragDrop 失败最常见的原因是调用线程没有 OLE 公寓（CO_E_NOTINITIALIZED）；把 HRESULT 记全再返回。
        crate::log_error!("拖放：系统 OLE 源会话失败，HRESULT={:#010x}（{status:?}），来源数={}，目标效果={}", status.0, references.len(), effect.0);
        return Err(format!("系统 OLE 拖放失败: {status:?}"));
    }
    let logical = read_drop_effect(&data_object, CFSTR_LOGICALPERFORMEDDROPEFFECT); // 优化移动的用户可见效果与删除责任分开解释。
    let (aborted, effect) = completed_drag_effect(status, effect, logical); // NONE 可以表示目标已完成优化移动。
    Ok(ShellOperationResult {
        operation_id: 0,
        completed_at_unix_micros: 0,
        kind: ShellOperationKind::Drag,
        aborted: aborted && !session.layout_committed(),
        operation_error: None, // 当前操作没有整体原生错误。
        reversible: false,
        permanent: false,
        effect: Some(drop_effect_name(effect).to_string()),
        items: Vec::new(), // 外部目标只返回整体反馈，不能伪造每项文件成功事实。
        message: if session.layout_committed()
        {
            "项目布局已完成".to_string()
        }
        else if aborted
        {
            "系统拖放已取消".to_string()
        }
        else if effect == DROPEFFECT_NONE
        {
            "目标未接受投放".to_string()
        }
        else if collect_source
        {
            format!("目标报告{}，未提供逐项文件结果", drop_effect_name(effect))
        }
        else
        {
            format!("系统拖放已完成，效果：{}", drop_effect_name(effect))
        },
    })
}

/// 区分用户取消和优化移动；逻辑效果仅用于呈现，不用于删除源文件。
fn completed_drag_effect(status: HRESULT, returned: DROPEFFECT, logical: Option<DROPEFFECT>) -> (bool, DROPEFFECT)
{
    if status == DRAGDROP_S_CANCEL
    {
        return (true, DROPEFFECT_NONE);
    }
    let effect = logical.filter(|effect| *effect == DROPEFFECT_COPY || *effect == DROPEFFECT_MOVE || *effect == DROPEFFECT_LINK).unwrap_or(returned); // 只接受明确单一效果。
    (false, effect)
}

/// 在当前 STA 结合桌面菜单类与真实目录上下文，目录对象保持到命令执行结束。
#[cfg(test)]
fn folder_background_menu(owner: HWND, directory: &str) -> Result<(IShellFolder, IContextMenu, IContextMenu), String>
{
    let pidl = parse_desktop_item_reference(directory)?; // 真实文件系统目录的绝对 PIDL。
    let desktop = unsafe { SHGetDesktopFolder() }.map_err(|error| format!("获取本地 Shell 根失败: {error}"))?; // 本进程 Shell 根。
    let folder: IShellFolder = unsafe { desktop.BindToObject(pidl.0, None) }.map_err(|error| format!("绑定背景菜单目录失败: {error}"))?; // 明确的新建目标。
    use windows::Win32::System::Registry::{HKEY, HKEY_CLASSES_ROOT, KEY_READ, RegCloseKey, RegOpenKeyExW};
    use windows::Win32::UI::Shell::{DEFCONTEXTMENU, SHCreateDefaultContextMenu};
    let menu: IContextMenu = unsafe { folder.CreateViewObject(owner) }.map_err(|error| format!("创建本地目录背景菜单失败: {error}"))?; // 保留粘贴、新建及目录扩展。
    let mut key = HKEY::default(); // 仅追加桌面专属动词，避免重复加载目录扩展。
    unsafe { RegOpenKeyExW(HKEY_CLASSES_ROOT, w!("DesktopBackground"), None, KEY_READ, &mut key) }.ok().map_err(|error| format!("读取桌面菜单注册类失败: {error}"))?;
    let mut definition = DEFCONTEXTMENU { hwnd: owner, pidlFolder: pidl.0, psf: std::mem::ManuallyDrop::new(Some(folder.clone())), cKeys: 1, aKeys: &key, ..Default::default() }; // 菜单接口在本 STA 创建，文件系统目录仍是命令目标。
    let result = unsafe { SHCreateDefaultContextMenu::<IContextMenu>(&definition) }; // Shell 加载本机注册的原生菜单扩展。
    unsafe { std::mem::ManuallyDrop::drop(&mut definition.psf) };
    let _ = unsafe { RegCloseKey(key) };
    let desktop_menu = result.map_err(|error| format!("创建本地桌面背景菜单失败: {error}"))?;
    Ok((folder, menu, desktop_menu))
}

/// 执行原生菜单命令并保留 Unicode 新建目标目录。
fn invoke_menu_command(menu: &IContextMenu, owner: HWND, command_offset: u32, directory: Option<&str>) -> Result<(), String>
{
    let directory = directory.map(HSTRING::from); // 持有到 InvokeCommand 返回的目录字符串。
    let invocation = CMINVOKECOMMANDINFOEX {
        cbSize: size_of::<CMINVOKECOMMANDINFOEX>() as u32,
        fMask: SEE_MASK_UNICODE, // Windows SDK 中 CMIC_MASK_UNICODE 与此标志同值。
        hwnd: owner,
        lpVerb: PCSTR(command_offset as usize as *const u8),
        lpVerbW: PCWSTR(command_offset as usize as *const u16),
        lpDirectoryW: directory.as_ref().map_or(PCWSTR::null(), |value| PCWSTR(value.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    }; // 扩展结构通过兼容首部传给 Shell。
    unsafe { menu.InvokeCommand((&invocation as *const CMINVOKECOMMANDINFOEX).cast::<CMINVOKECOMMANDINFO>()) }.map_err(|error| format!("执行 Shell 菜单命令失败: {error}"))
}

/// 按 WM_CONTEXTMENU 协议打包坐标，保留位于主屏左侧或上方的负坐标。
fn desktop_menu_coordinates(x: i32, y: i32) -> Result<LPARAM, String>
{
    let x = i16::try_from(x).map_err(|_| "桌面菜单横坐标超出 Win32 消息范围")?; // 防止静默截断到其他屏幕。
    let y = i16::try_from(y).map_err(|_| "桌面菜单纵坐标超出 Win32 消息范围")?; // 防止静默截断到其他屏幕。
    Ok(LPARAM((u32::from(x as u16) | (u32::from(y as u16) << 16)) as isize))
}

/// 填充 Shell 项目菜单：调用方声明支持重命名时，Shell 默认菜单才会生成 rename 动词（CMF_CANRENAME）。
fn query_item_context_menu(context_menu: &IContextMenu, menu: HMENU, allow_rename: bool) -> windows::core::Result<()>
{
    // CMF_NORMAL 保留普通操作；桌面项目与门户行由本宿主提供重命名编辑窗，才声明 CMF_CANRENAME。
    let flags = CMF_NORMAL | if allow_rename { CMF_CANRENAME } else { 0 };
    unsafe { context_menu.QueryContextMenu(menu, 0, SHELL_COMMAND_FIRST, SHELL_COMMAND_LAST, flags).ok() }
}

/// 读取 Shell 菜单项的语言无关 canonical 动词；读取失败或没有动词时为空。
fn shell_command_verb(context_menu: &IContextMenu, command_offset: u32) -> Option<String>
{
    // GetCommandString 返回以 0 结尾的 UTF-16 动词；canonical verb 不随系统显示语言改变。
    let mut buffer = [0u16; 128];
    unsafe { context_menu.GetCommandString(command_offset as usize, GCS_VERBW, None, PSTR(buffer.as_mut_ptr().cast()), buffer.len() as u32) }.ok()?;
    let end = buffer.iter().position(|value| *value == 0).unwrap_or(buffer.len());
    Some(String::from_utf16_lossy(&buffer[..end]))
}

/// 选中的 Shell 命令是否为标准 rename 动词：按 canonical verb 识别，不写死动态命令编号。
fn shell_menu_rename_selected(context_menu: &IContextMenu, command_offset: u32) -> bool { shell_command_verb(context_menu, command_offset).is_some_and(|verb| verb.eq_ignore_ascii_case("rename")) }

/// 当前菜单目标是否由本宿主承接 Shell rename 动词：只有桌面项目与门户项目有自己的临时编辑窗。
fn target_handles_shell_rename(target: &NativeMenuTarget) -> bool
{
    matches!(target, NativeMenuTarget::Items(_) | NativeMenuTarget::FolderItems(_))
}

/// 解释 TrackPopupMenu 的返回编号：桌面项或门户行选择 rename 时交还调用方打开编辑窗，其它 Shell 动词仍由 Shell 执行。
fn finish_menu_selection(selected: u32, tracking_error: u32, shell_rename: bool, context_menu: Option<&IContextMenu>, owner: HWND, product_commands: &[NativeMenuCommand]) -> Result<Option<NativeMenuOutcome>, String>
{
    if selected == 0 && tracking_error != 0
    {
        return Err(format!("显示 Shell 菜单失败: 0x{tracking_error:08X}"));
    }
    if (SHELL_COMMAND_FIRST..=SHELL_COMMAND_LAST).contains(&selected)
    {
        // TrackPopupMenu 返回 idCmdFirst + 偏移；InvokeCommand 与 GetCommandString 都吃相对偏移。
        let context_menu = context_menu.expect("Shell 命令只来自 Shell 上下文菜单");
        let offset = selected - SHELL_COMMAND_FIRST;
        if shell_rename && shell_menu_rename_selected(context_menu, offset)
        {
            // Shell 默认 rename 的 InvokeCommand 依赖宿主站点 IFolderView2::DoRename；本进程只有普通菜单 owner。
            crate::log_debug!("Shell：选中系统菜单 rename 动词，命令={selected}，偏移={offset}，交常驻层打开编辑窗");
            return Ok(Some(NativeMenuOutcome::Rename));
        }
        invoke_menu_command(context_menu, owner, offset, None)?;
        return Ok(None);
    }
    Ok(product_commands.iter().find(|command| command.enabled && command.id == selected).map(|command| NativeMenuOutcome::Product(command.id)))
}

/// 桌面背景交给 Explorer；项目和围栏仍使用当前应用的上下文菜单。
pub fn show_native_context_menu(owner: &mut ShellMenuOwner, target: NativeMenuTarget, screen_x: i32, screen_y: i32, product_commands: &[NativeMenuCommand]) -> Result<Option<NativeMenuOutcome>, String>
{
    if matches!(&target, NativeMenuTarget::Background)
    {
        use windows::Win32::UI::WindowsAndMessaging::{AllowSetForegroundWindow, GetWindowThreadProcessId, WM_CONTEXTMENU};
        let desktop = super::desktop_host::discover_shell_desktop()?; // 每次重新发现真实 Explorer 视图，兼容 Explorer 重启。
        let view = HWND(desktop.def_view as *mut c_void); // 由 Explorer 自己处理背景菜单及全部 Shell 动词。
        let coordinates = desktop_menu_coordinates(screen_x, screen_y)?; // WM_CONTEXTMENU 使用有符号 16 位屏幕坐标。
        let mut process_id = 0; // 允许真实菜单所属进程取得前台。
        unsafe { GetWindowThreadProcessId(view, Some(&mut process_id)) };
        if let Err(error) = unsafe { AllowSetForegroundWindow(process_id) }
        {
            crate::log_debug!("Shell：授权 Explorer 菜单前台失败，进程={process_id}，错误={error}");
        }
        unsafe { PostMessageW(Some(view), WM_CONTEXTMENU, WPARAM(view.0 as usize), coordinates) }.map_err(|error| format!("请求 Explorer 桌面背景菜单失败: {error}"))?;
        crate::log_info!("Shell：背景菜单已交给 Explorer，视图={view:?}，位置=({screen_x},{screen_y})");
        return Ok(None); // 只确认消息投递；菜单与命令执行完全由 Explorer 持有。
    }
    // Windows Shell 桌面根目录接口。
    let desktop = unsafe { SHGetDesktopFolder() }.map_err(|error| format!("获取 Shell 桌面命名空间失败: {error}"))?;
    // 桌面项目与门户行都由本宿主承接系统 rename 动词；产品菜单与背景菜单保持原语义。
    let shell_rename = target_handles_shell_rename(&target);
    // 保持项目子 PIDL 生命周期覆盖菜单显示的集合。
    let item_pidls = match &target
    {
        NativeMenuTarget::Items(references) => resolve_desktop_child_pidls(references)?,
        NativeMenuTarget::FolderItems(references) => references.iter().map(|reference| parse_desktop_item_reference(reference)).collect::<Result<Vec<_>, _>>()?,
        NativeMenuTarget::Background | NativeMenuTarget::ProductOnly => Vec::new(),
    };
    // 当前语义目标对应的可选 Shell 上下文菜单。
    let context_menu: Option<IContextMenu> = match target
    {
        NativeMenuTarget::Items(_) =>
        {
            // 传给桌面根目录的相对项目 PIDL 集合。
            let pidl_pointers = item_pidls.iter().map(|pidl| pidl.0.cast_const()).collect::<Vec<_>>();
            Some(unsafe { desktop.GetUIObjectOf(owner.hwnd, &pidl_pointers, None) }.map_err(|error| format!("创建多选 Shell 项目菜单失败: {error}"))?)
        }
        NativeMenuTarget::FolderItems(ref references) =>
        {
            validate_reference_selection(references)?;
            let parent = std::path::Path::new(&references[0]).parent(); // 多选菜单必须属于同一真实目录。
            if parent.is_none() || references.iter().any(|path| std::path::Path::new(path).parent() != parent)
            {
                return Err("门户菜单选择不属于同一目录".to_string());
            }
            let folder: IShellFolder = unsafe { SHBindToParent(item_pidls[0].0, None) }.map_err(|error| format!("绑定门户菜单目录失败：{error}"))?; // 父目录接口与绝对 PIDL 在菜单关闭前保持有效。
            let children = item_pidls.iter().map(|pidl| unsafe { ILFindLastID(pidl.0).cast_const() }).collect::<Vec<_>>(); // 目录内相对子项 PIDL。
            Some(unsafe { folder.GetUIObjectOf(owner.hwnd, &children, None) }.map_err(|error| format!("创建门户原生菜单失败：{error}"))?)
        }
        NativeMenuTarget::Background => unreachable!("背景菜单已交给 Explorer"),
        NativeMenuTarget::ProductOnly => None,
    };
    // 承载 Shell 与 Desktop Tools 命令的原生菜单。
    let menu = unsafe { CreatePopupMenu() }.map_err(|error| format!("创建原生上下文菜单失败: {error}"))?;
    // 填充失败也释放处理器和 HMENU，避免影响后续菜单请求。
    let prepared: Result<(), String> = (|| {
        if let Some(context_menu) = &context_menu
        {
            query_item_context_menu(context_menu, menu, shell_rename).map_err(|error| format!("填充 Shell 上下文菜单失败: {error}"))?;
            owner.set_context_menu(context_menu);
        }

        if !product_commands.is_empty()
        {
            // Desktop Tools 产品命令子菜单。
            let product_menu = unsafe { CreatePopupMenu() }.map_err(|error| format!("创建 Desktop Tools 菜单失败: {error}"))?;
            for command in product_commands
            {
                // 当前产品命令的 UTF-16 用户可见名称。
                let label = HSTRING::from(&command.label);
                // 当前完整选择集合对应的菜单启用状态。
                let flags = if command.enabled { MF_STRING } else { MF_STRING | MF_GRAYED };
                unsafe { AppendMenuW(product_menu, flags, command.id as usize, PCWSTR(label.as_ptr())) }.map_err(|error| format!("添加 Desktop Tools 菜单项失败: {error}"))?;
            }
            if context_menu.is_some()
            {
                unsafe { AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null()) }.map_err(|error| format!("添加菜单分隔线失败: {error}"))?;
            }
            unsafe { AppendMenuW(menu, MF_POPUP, product_menu.0 as usize, w!("Desktop Tools")) }.map_err(|error| format!("添加 Desktop Tools 子菜单失败: {error}"))?;
        }

        Ok(())
    })();
    if let Err(error) = prepared
    {
        owner.clear_context_menu();
        let _ = unsafe { DestroyMenu(menu) };
        return Err(error);
    }

    let foreground_before = unsafe { GetForegroundWindow() }; // 记录前台归属，区分激活失败与用户取消。
    // 菜单跟踪期间的临时置顶；提前返回和错误路径都由 Drop 复位。
    let topmost = MenuOwnerTopmost::new(owner.hwnd);
    let activated = unsafe { SetForegroundWindow(owner.hwnd) }.as_bool(); // 系统可能拒绝前台切换。
    // 被前台锁拒绝时借一次前台线程；一旦抢到前台就立刻解除附加。
    let borrowed = ForegroundBorrow::lend(owner.hwnd);
    // 请求后的真实前台归属；留证「借前台」是否生效。
    let foreground_after_request = unsafe { GetForegroundWindow() };
    let started = std::time::Instant::now(); // 弹出菜单持续时间。
    crate::log_debug!("Shell：开始弹出菜单，位置=({screen_x},{screen_y})，原前台={foreground_before:?}，所有者={:?}，激活={activated}，借前台={}，请求后前台={foreground_after_request:?}，前台归所有者={}，置顶={}", owner.hwnd, borrowed.attached.is_some(), foreground_after_request == owner.hwnd, menu_owner_topmost(owner.hwnd));
    // 已经在前台时不再保留附加：菜单跟踪期间两线程共享输入队列，键盘会进错队列。
    // 只有仍没抢到前台才留到菜单结束，让菜单至少能收到鼠标捕获。
    let borrowed = if foreground_after_request == owner.hwnd
    {
        borrowed.release();
        None
    }
    else
    {
        Some(borrowed)
    };
    unsafe { SetLastError(WIN32_ERROR(0)) };
    // 用户在原生菜单中选择的命令编号。
    let selected = unsafe { TrackPopupMenu(menu, TPM_RETURNCMD | TPM_RIGHTBUTTON, screen_x, screen_y, None, owner.hwnd, None).0 as u32 };
    let tracking_error = unsafe { GetLastError() }; // 必须在其他 Win32 调用前读取。
    // Win32 弹出菜单协议要求向 owner 投递消息，使下次点击能正常激活菜单。
    let _ = unsafe { PostMessageW(Some(owner.hwnd), WM_NULL, WPARAM(0), LPARAM(0)) };
    drop(borrowed); // 菜单已关闭，先解除前台线程附加再退出置顶带。
    drop(topmost); // 菜单已关闭，立即退出置顶带。
    crate::log_debug!("Shell：菜单跟踪结束，命令={selected}，耗时={}ms，错误=0x{:08X}，当前前台={:?}", started.elapsed().as_millis(), tracking_error.0, unsafe { GetForegroundWindow() });
    let result = finish_menu_selection(selected, tracking_error.0, shell_rename, context_menu.as_ref(), owner.hwnd, product_commands); // 动态菜单及消息处理器保持到执行完成；失败也执行清理。
    owner.clear_context_menu();
    let _ = unsafe { DestroyMenu(menu) };
    result
}

/// 从桌面根目录重新解析多选菜单使用的相对子 PIDL。
fn resolve_desktop_child_pidls(references: &[String]) -> Result<Vec<OwnedPidl>, String>
{
    if references.is_empty()
    {
        return Err("桌面项目菜单选择为空".to_string());
    }
    // 当前请求中需要解析的稳定引用集合。
    let requested = references.iter().cloned().collect::<HashSet<_>>();
    if requested.len() != references.len()
    {
        return Err("桌面项目菜单选择包含重复项目".to_string());
    }
    // Windows Shell 桌面根目录接口。
    let desktop = unsafe { SHGetDesktopFolder() }.map_err(|error| format!("获取 Shell 桌面命名空间失败: {error}"))?;
    // Shell 桌面项目枚举器。
    let mut enumerator = None;
    // 同时包含文件夹、普通项目和隐藏项目的枚举标志。
    let flags = (SHCONTF_FOLDERS.0 | SHCONTF_NONFOLDERS.0 | SHCONTF_INCLUDEHIDDEN.0) as u32;
    unsafe { desktop.EnumObjects(HWND::default(), flags, &mut enumerator) }.ok().map_err(|error| format!("创建 Shell 桌面项目枚举器失败: {error}"))?;
    // 已创建的 Shell 桌面项目枚举器。
    let enumerator = enumerator.ok_or_else(|| "Shell 桌面项目枚举器为空".to_string())?;
    // 已按稳定引用解析的相对子 PIDL。
    let mut resolved = HashMap::new();
    loop
    {
        // Shell 为当前项目分配的相对子 PIDL。
        let mut pidl: *mut ITEMIDLIST = null_mut();
        // 当前调用实际返回的项目数量。
        let mut fetched = 0;
        unsafe { enumerator.Next(std::slice::from_mut(&mut pidl), Some(&mut fetched)) }.ok().map_err(|error| format!("读取 Shell 桌面项目失败: {error}"))?;
        if fetched == 0
        {
            break;
        }
        if pidl.is_null()
        {
            continue;
        }
        // 当前相对子 PIDL 对应的稳定引用。
        let reference = shell_name(pidl, SIGDN_DESKTOPABSOLUTEPARSING).unwrap_or_else(|_| encoded_pidl_reference(pidl));
        if requested.contains(&reference)
        {
            resolved.insert(reference, OwnedPidl(pidl));
        }
        else
        {
            unsafe { CoTaskMemFree(Some(pidl.cast())) };
        }
    }
    references.iter().map(|reference| resolved.remove(reference).ok_or_else(|| format!("Shell 桌面项目已无法解析: {reference}"))).collect()
}

/// 校验 Shell 项目选择非空且不包含重复引用。
fn validate_reference_selection(references: &[String]) -> Result<(), String>
{
    if references.is_empty()
    {
        return Err("桌面项目选择为空".to_string());
    }
    let unique = references.iter().collect::<HashSet<_>>(); // 当前请求中唯一的稳定引用集合。
    if unique.len() != references.len()
    {
        return Err("桌面项目选择包含重复项目".to_string());
    }
    Ok(())
}

/// 从桌面根目录创建保留全部 Shell 格式的多选 IDataObject。
pub(crate) fn desktop_data_object(hwnd: HWND, references: &[String]) -> Result<IDataObject, String>
{
    let item_pidls = resolve_desktop_child_pidls(references)?; // 保持到 IDataObject 创建完成的相对子 PIDL 集合。
    let pidl_pointers = item_pidls.iter().map(|pidl| pidl.0.cast_const()).collect::<Vec<_>>(); // 传给桌面 Shell folder 的相对子 PIDL 指针。
    let desktop = unsafe { SHGetDesktopFolder() }.map_err(|error| format!("获取 Shell 桌面命名空间失败: {error}"))?; // IDataObject 所属的桌面根接口。
    unsafe { desktop.GetUIObjectOf(hwnd, &pidl_pointers, None) }.map_err(|error| format!("创建 Shell 多选数据对象失败: {error}"))
}

/// 按来源身份创建完整拖放数据对象；门户路径不经过桌面命名空间解析。
pub(crate) fn drag_data_object(hwnd: HWND, references: &[String], portal_source: bool, cached_image: Option<&super::shell_image::ShellImage>) -> Result<IDataObject, String>
{
    validate_reference_selection(references)?;
    let data_object = if portal_source
    {
        filesystem_data_object(references)
    }
    else
    {
        desktop_data_object(hwnd, references)
    }?; // 数据对象及系统图像在异步准备阶段完成，不延迟 OLE 交接。
    initialize_drag_image(&data_object, references, cached_image);
    Ok(data_object)
}

/// 在附加位图之前允许 Shell 显示目标提供的文字；源端不猜目标路径，也不改协商的文件操作。
fn drag_image_helper() -> windows::core::Result<windows::Win32::UI::Shell::IDragSourceHelper> {
    use windows::Win32::UI::Shell::{CLSID_DragDropHelper, IDragSourceHelper, IDragSourceHelper2, DSH_ALLOWDROPDESCRIPTIONTEXT};
    let helper: IDragSourceHelper = unsafe { CoCreateInstance(&CLSID_DragDropHelper, None, CLSCTX_ALL)? };
    if let Err(error) = helper.cast::<IDragSourceHelper2>().and_then(|v| unsafe { v.SetFlags(DSH_ALLOWDROPDESCRIPTIONTEXT.0 as u32) }) {
        crate::log_debug!("拖放：系统未启用目标描述，保留拖动图：{error}");
    }
    Ok(helper)
}

/// 测试计数：实际调用 `IDragSourceHelper::InitializeFromBitmap` 的次数。
#[cfg(test)]
static DRAG_IMAGE_INITIALIZATIONS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(test)]
static DRAG_IMAGE_INIT_FAILURES: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// 重置拖动图初始化计数，由串行拖放用例调用。
#[cfg(test)]
pub(crate) fn reset_drag_image_initializations()
{
    DRAG_IMAGE_INITIALIZATIONS.store(0, std::sync::atomic::Ordering::Relaxed);
    DRAG_IMAGE_INIT_FAILURES.store(0, std::sync::atomic::Ordering::Relaxed);
}

/// 读取当前进程累计的拖动图初始化次数。
#[cfg(test)]
pub(crate) fn drag_image_initializations() -> usize { DRAG_IMAGE_INITIALIZATIONS.load(std::sync::atomic::Ordering::Relaxed) }

/// 读取当前进程拖动图初始化返回失败的次数。
#[cfg(test)]
pub(crate) fn drag_image_initialization_failures() -> usize { DRAG_IMAGE_INIT_FAILURES.load(std::sync::atomic::Ordering::Relaxed) }

/// 一次源拖放会话的完整生命周期：闸门 → 原子占位 → 调用方给的启动器 → **一定还原**。
///
/// - 闸门要求：单在途、左键仍按住、来源非空；
/// - 占位用 CAS，避免 check→store 竞态；抢不到直接拒绝；
/// - 还原走 RAII，启动器提前返回或 panic 都不会把 `SHELL_DRAG_ACTIVE` 留在 true。
pub(crate) fn run_source_drag_session<T, F>(pressed: bool, sources: usize, launcher: F) -> std::result::Result<T, super::drop_target::DragStartBlocker>
where
    F: FnOnce() -> T,
{
    if let Err(blocker) = super::drop_target::drag_start_gate(shell_drag_active(), pressed, sources)
    {
        return Err(blocker);
    }
    if SHELL_DRAG_ACTIVE.compare_exchange(false, true, Ordering::AcqRel, Ordering::Acquire).is_err()
    {
        return Err(super::drop_target::DragStartBlocker::InFlight);
    }
    /// 会话守卫：离开作用域即清除占位，只有抢到的那一笔才会构造它。
    struct Restore;
    impl Drop for Restore
    {
        fn drop(&mut self) { SHELL_DRAG_ACTIVE.store(false, Ordering::Release); }
    }
    let _restore = Restore;
    Ok(launcher())
}

/// 所有原生来源共用系统持有的拖动图像，页面不绘制跟随图像。
fn initialize_drag_image(data_object: &IDataObject, references: &[String], cached_image: Option<&super::shell_image::ShellImage>)
{
    // 系统持有拖动图像，目标页面只呈现落位与插入提示。
    let drag_image_result = (|| -> Result<(), String> {
        use windows::Win32::UI::Shell::SHDRAGIMAGE;
        let size = windows::Win32::Foundation::SIZE { cx: 48, cy: 48 }; // 现有桌面系统图像尺寸。
        let bitmap = if let Some(image) = cached_image
        {
            image.drag_bitmap()?
        }
        else
        {
            // 未就绪时按路径取系统图标：`IShellItemImageFactory::GetImage` 返回的是预乘位图，
            // 直接交给 `InitializeFromBitmap` 会被再乘一次而几乎全透明，所以统一走 `drag_bitmap`。
            super::shell_image::extract_system_icon(&references[0], 48).ok_or_else(|| format!("读取拖动图像失败：{}", references[0]))?.drag_bitmap()?
        }; // 位图所有权覆盖 helper 初始化并自动释放。
        let initialized = (|| -> windows::core::Result<()> {
            let helper = drag_image_helper()?; // Windows 拖动图像服务。
            // 光标放在拖动图像左下角：图像往右上展开，让出光标右下那块系统徽标
            // （复制/移动/禁止），否则 48×48 图标正压在光标上，用户只看到一个跟着走的方块。
            let image = SHDRAGIMAGE { sizeDragImage: size, ptOffset: windows::Win32::Foundation::POINT { x: 0, y: 48 }, hbmpDragImage: bitmap.0, crColorKey: windows::Win32::Foundation::COLORREF(0xffffffff) }; // 使用位图 Alpha 而不是色键。
            let result = unsafe { helper.InitializeFromBitmap(&image, data_object) };
            #[cfg(test)]
            {
                DRAG_IMAGE_INITIALIZATIONS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                if result.is_err() { DRAG_IMAGE_INIT_FAILURES.fetch_add(1, std::sync::atomic::Ordering::Relaxed); }
            }
            result
        })(); // 成功即把位图交给拖动图管理器；失败才由调用方回收。
        match initialized
        {
            Ok(()) =>
            {
                // 与两处权威实现一致（Gecko nsDragService、Chromium os_exchange_data_provider_win）：
                // 只有 InitializeFromBitmap 失败时才 DeleteObject，成功路径句柄已交给拖动图管理器。
                std::mem::forget(bitmap);
                Ok(())
            }
            Err(error) => Err(format!("初始化系统拖动图像失败：HRESULT={:#010x}，{error}", error.code().0)),
        }
    })();
    if let Err(error) = drag_image_result
    {
        // 失败要把真实 HRESULT 记全：目标数据对象不支持该格式时，靠这条定位是哪种格式没被接受。
        crate::log_warn!("拖放：拖动图像未建立：{error}（目标格式 CFSTR_SHELLIMAGELIST / CFSTR_PNG，48×48 位图，Alpha 语义）");
    }
}

/// 收集拖出只提供实际文件和完整纯文本；目标自行选择表示。
pub(crate) fn collect_data_object(references: &[String], text: &str) -> Result<IDataObject, String>
{
    validate_reference_selection(references)?;
    if references.len() > 1024 || references.iter().any(|path| path.contains('\0') || !std::path::Path::new(path).is_absolute() || !std::path::Path::new(path).exists()) || text.contains('\0')
    {
        return Err("收集拖出路径失效或数据无效".into());
    }
    let data: IDataObject = unsafe { windows::Win32::UI::Shell::SHCreateDataObject(None, None, None) }.map_err(|error| format!("创建收集拖出数据失败：{error}"))?; // 系统容器持有多种格式，避免自建 COM 实现。
    let mut files = vec![0u8; 20]; // DROPFILES 固定头：pFiles、POINT、fNC、fWide。
    files[0..4].copy_from_slice(&20u32.to_le_bytes());
    files[16..20].copy_from_slice(&1u32.to_le_bytes());
    for path in references
    {
        files.extend(path.encode_utf16().chain(std::iter::once(0)).flat_map(u16::to_le_bytes));
    }
    files.extend([0, 0]); // 文件集合以双 NUL 结束。
    put_drag_bytes(&data,15, &files)?; // CF_HDROP 允许不同父目录的实际文件。
    if !text.is_empty()
    {
        let words = text.encode_utf16().chain(std::iter::once(0)).flat_map(u16::to_le_bytes).collect::<Vec<_>>(); // 完整正文不做摘要截断。
        put_drag_bytes(&data,13, &words)?; // CF_UNICODETEXT，与文件表示并存。
    }
    // 收集箱向外拖出声明复制：目标若不能复制应拒绝，不能把收集库底稿或外部链接的原文件移走。
    set_drop_effect(&data, CFSTR_PREFERREDDROPEFFECT, DROPEFFECT_COPY)?;
    initialize_drag_image(&data, references, None);
    Ok(data)
}

/// 从绝对文件系统路径创建可复制/剪切的 Shell 数据对象。
fn filesystem_data_object(references: &[String]) -> Result<IDataObject, String>
{
    let pidls = references.iter().map(|reference| parse_desktop_item_reference(reference)).collect::<Result<Vec<_>, _>>()?; // 绝对 PIDL 生命周期覆盖数据对象创建。
    let parent_path = std::path::Path::new(&references[0]).parent().ok_or("门户项目父目录无效")?;
    if references.iter().any(|reference| std::path::Path::new(reference).parent() != Some(parent_path))
    {
        return Err("门户选择必须来自同一目录".to_string());
    }
    let parent: IShellFolder = unsafe { SHBindToParent(pidls[0].0, None) }.map_err(|error| format!("绑定门户剪贴板目录失败：{error}"))?;
    let children = pidls.iter().map(|pidl| unsafe { ILFindLastID(pidl.0).cast_const() }).collect::<Vec<_>>(); // 同一父目录下的相对子 PIDL。
    unsafe { parent.GetUIObjectOf(HWND::default(), &children, None) }.map_err(|error| format!("创建门户多选数据对象失败：{error}"))
}

/// 将稳定引用解析为 IFileOperation 使用的 IShellItem。
fn resolve_shell_item(reference: &str) -> Result<IShellItem, String>
{
    let pidl = parse_desktop_item_reference(reference)?; // 当前稳定引用重新解析的绝对 PIDL。
    unsafe { SHCreateItemFromIDList(pidl.0) }.map_err(|error| format!("创建 Shell 项目失败，项目={reference}，错误={error}"))
}

/// 创建带 owner HWND 和指定系统行为标志的 IFileOperation。
fn create_file_operation(owner: &ShellMenuOwner, flags: windows::Win32::UI::Shell::FILEOPERATION_FLAGS) -> Result<IFileOperation, String>
{
    let operation: IFileOperation = unsafe { CoCreateInstance(&FileOperation, None, CLSCTX_ALL) }.map_err(|error| format!("创建 IFileOperation 失败: {error}"))?; // 当前用户操作独占的系统文件操作对象。
    unsafe { operation.SetOwnerWindow(owner.hwnd) }.map_err(|error| format!("设置 Shell 操作 owner 失败: {error}"))?;
    unsafe { operation.SetOperationFlags(flags) }.map_err(|error| format!("设置 Shell 操作属性失败: {error}"))?;
    Ok(operation)
}

/// 创建 IFileOperation 进度回调和共享结果集合。
fn create_operation_sink() -> (IFileOperationProgressSink, Arc<Mutex<Vec<ShellOperationItemResult>>>) { create_operation_sink_with_proof(None) }

/// 使用同一结果采集器为补偿操作加入根身份检查。
fn create_operation_sink_with_proof(expected: Option<super::file_proof::FileProof>) -> (IFileOperationProgressSink, Arc<Mutex<Vec<ShellOperationItemResult>>>)
{
    let results = Arc::new(Mutex::new(Vec::new())); // COM 回调与命令返回共享的项目结果集合。
    let sink: IFileOperationProgressSink = FileOperationProgressSink { results: Arc::clone(&results), pending_sources: Mutex::new(Vec::new()), expected }.into(); // 当前 IFileOperation 使用的实际结果采集器。
    (sink, results)
}

/// 执行已经排队的 IFileOperation 并生成统一公开结果。
fn perform_file_operation(operation: &IFileOperation, kind: ShellOperationKind, reversible: bool, permanent: bool, effect: Option<DROPEFFECT>, results: Arc<Mutex<Vec<ShellOperationItemResult>>>) -> Result<ShellOperationResult, String>
{
    let completion = unsafe { operation.PerformOperations() }; // 整体失败不丢弃此前已完成的项目事实。
    let cancellation = unsafe { operation.GetAnyOperationsAborted() }; // 单独读取用户取消状态。
    let mut items = results.lock().map_err(|_| "读取 Shell 项目操作结果失败".to_string())?.clone(); // 每个项目由进度回调确认的实际结果。
    let observed = items.clone(); // 先保留后代失败事实，再移除非顶层回调。
    let complete_parent = |parent: &ShellOperationItemResult| parent.succeeded && !observed.iter().any(|child| child.source_reference != parent.source_reference && !child.succeeded && std::path::Path::new(&child.source_reference).starts_with(&parent.source_reference)); // 部分目录保留实际成功子树供补偿重做。
    items.retain(|item| !observed.iter().any(|parent| complete_parent(parent) && parent.source_reference != item.source_reference && std::path::Path::new(&parent.source_reference).is_absolute() && std::path::Path::new(&item.source_reference).starts_with(&parent.source_reference)));
    for item in &mut items
    {
        let descendant_failed = observed.iter().any(|child| child.source_reference != item.source_reference && !child.succeeded && std::path::Path::new(&child.source_reference).starts_with(&item.source_reference)); // 根成功不能掩盖目录后代的跳过或失败。
        if descendant_failed
        {
            item.succeeded = false;
            item.compensation_blocked = Some("目录仅部分完成，不能自动恢复整个目标".into());
        }
        if let Some(reference) = &item.result_reference
            && item.compensation_blocked.is_none()
        {
            match shell_file_proof(reference)
            {
                Ok(proof) =>
                {
                    if !descendant_failed && item.result_code == windows::Win32::UI::Shell::COPYENGINE_S_DONT_PROCESS_CHILDREN.0 && !std::path::Path::new(&item.source_reference).exists()
                    {
                        item.succeeded = true;
                    }
                    if item.succeeded
                    {
                        item.proof = Some(proof);
                    }
                }
                Err(error) => item.compensation_blocked = Some(format!("无法确认结果安全状态：{error}")),
            }
        }
    }
    let completed_roots = items.iter().filter(|item| item.succeeded).map(|item| item.source_reference.clone()).collect::<Vec<_>>(); // 原子目录移动确认后移除其重复后代。
    items.retain(|item| !completed_roots.iter().any(|parent| parent != &item.source_reference && std::path::Path::new(parent).is_absolute() && std::path::Path::new(&item.source_reference).starts_with(parent)));
    Ok(completed_file_operation(kind, reversible, permanent, effect, completion, cancellation, items))
}

/// Shell 引用先解析为真实路径，再采集文件树的安全补偿依据。
fn shell_file_proof(reference: &str) -> Result<super::file_proof::FileProof, String>
{
    let item = resolve_shell_item(reference)?; // 不将 PIDL 文本当作磁盘路径。
    let path = shell_item_name(&item, SIGDN_FILESYSPATH)?; // 当前真实结果路径。
    super::file_proof::FileProof::capture(std::path::Path::new(&path))
}

/// 汇总原生完成状态与逐项事实，保持部分成功在整体错误后仍可观察。
fn completed_file_operation(kind: ShellOperationKind, reversible: bool, permanent: bool, effect: Option<DROPEFFECT>, completion: windows::core::Result<()>, cancellation: windows::core::Result<BOOL>, items: Vec<ShellOperationItemResult>) -> ShellOperationResult
{
    let operation_error = completion.as_ref().err().or_else(|| cancellation.as_ref().err()).map(|error| error.code().0); // 优先保留执行失败的原生错误码。
    let cancel_code = |code: i32| [windows::Win32::UI::Shell::COPYENGINE_E_USER_CANCELLED.0, windows::Win32::UI::Shell::COPYENGINE_E_CANCELLED.0, windows::Win32::Foundation::E_ABORT.0, HRESULT::from_win32(windows::Win32::Foundation::ERROR_CANCELLED.0).0].contains(&code); // 只有明确取消码或没有其他失败事实的中断才解释为用户取消。
    let aborted = operation_error.is_some_and(cancel_code) || items.iter().any(|item| cancel_code(item.result_code)) || (cancellation.as_ref().is_ok_and(|value| value.as_bool()) && operation_error.is_none() && items.iter().all(|item| item.result_code >= 0)); // 明确取消码不依赖第二次查询；普通文件失败不抑制已有项目布局。
    let succeeded = items.iter().filter(|item| item.succeeded).count(); // Shell 确认成功的项目数量。
    let failed = items.len().saturating_sub(succeeded); // Shell 回报失败的项目数量。
    let operation_name = match kind
    {
        ShellOperationKind::Rename => "重命名",
        ShellOperationKind::Recycle => "移入回收站",
        ShellOperationKind::PermanentDelete => "永久删除",
        ShellOperationKind::Paste => "粘贴",
        ShellOperationKind::Copy | ShellOperationKind::Cut | ShellOperationKind::Drag => "Shell 操作",
    }; // 用户可见的操作名称。
    let message = if let Some(error) = operation_error
    {
        format!("{operation_name}未全部完成：已确认成功 {succeeded} 项，失败 {failed} 项，错误：{error:#010x}")
    }
    else if aborted && succeeded == 0
    {
        format!("{operation_name}已取消")
    }
    else if failed > 0
    {
        format!("{operation_name}完成：成功 {succeeded} 项，失败 {failed} 项")
    }
    else if items.is_empty()
    {
        format!("{operation_name}未收到逐项完成反馈，文件状态待核对")
    }
    else
    {
        format!("{operation_name}完成：{succeeded} 项")
    }; // 按实际成功、失败和取消状态生成的用户说明。
    let reversible = reversible && items.iter().any(|item| item.succeeded && item.proof.is_some()); // Shell 请求撤销记录不等于本应用拥有安全补偿能力。
    ShellOperationResult { operation_id: 0, completed_at_unix_micros: 0, kind, aborted, operation_error, reversible, permanent, effect: effect.map(|value| drop_effect_name(value).to_string()), items, message }
}

/// 读取 IShellItem 的桌面绝对解析名称并释放 Shell 内存。
fn shell_item_reference(item: &IShellItem) -> Result<String, String> { shell_item_name(item, SIGDN_DESKTOPABSOLUTEPARSING) }

/// 将文件系统安全边界使用的 extended-length 路径转换为 Shell 解析路径。
pub(crate) fn shell_parsing_path(path: &str) -> String { path.strip_prefix(r"\\?\UNC\").map_or_else(|| path.strip_prefix(r"\\?\").unwrap_or(path).to_string(), |unc| format!(r"\\{unc}")) }

/// 读取补偿日志需要的项目稳定引用、父级引用和编辑名称。
fn shell_item_metadata(item: &IShellItem) -> ShellItemMetadata
{
    ShellItemMetadata {
        compensation_blocked: None,
        existing_target: None,
        reference: shell_item_reference(item).unwrap_or_default(),
        parent_reference: unsafe { item.GetParent() }.ok().and_then(|parent| shell_item_reference(&parent).ok()),
        name: shell_item_name(item, SIGDN_FILESYSPATH).ok().and_then(|path| std::path::Path::new(&path).file_name().map(|name| name.to_string_lossy().into_owned())).or_else(|| shell_item_name(item, SIGDN_PARENTRELATIVEEDITING).ok()), // 文件系统历史保存完整文件名，虚拟项目沿用 Shell 编辑名。
    }
}

/// 读取 IShellItem 指定语义的名称并释放 Shell 内存。
fn shell_item_name(item: &IShellItem, kind: SIGDN) -> Result<String, String>
{
    let name = unsafe { item.GetDisplayName(kind) }.map_err(|error| format!("读取 Shell 项目名称失败: {error}"))?; // Shell 分配的指定语义名称。
    let reference = unsafe { name.to_string() }.map_err(|error| format!("转换 Shell 项目名称失败: {error}")); // 已转换的 UTF-8 名称。
    unsafe { CoTaskMemFree(Some(name.0.cast())) };
    reference
}

/// 写入系统数据对象；SetData 成功才转移可移动内存所有权。
fn put_drag_bytes(data: &IDataObject, id: u16, bytes: &[u8]) -> Result<(), String> {
    let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, bytes.len()) }.map_err(|error| error.to_string())?; // SetData 成功后交给系统释放。
    let mut medium = STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: memory }, ..Default::default() }; // 失败路径也配对释放。
    let pointer = unsafe { GlobalLock(memory) }.cast::<u8>(); // 写入时唯一有效的内存视图。
    if pointer.is_null()
    {
        unsafe { ReleaseStgMedium(&mut medium) };
        return Err("收集拖出数据内存不可用".into());
    }
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), pointer, bytes.len()) };
    let _ = unsafe { GlobalUnlock(memory) };
    let format = FORMATETC { cfFormat: id, dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32, ..Default::default() }; // Windows HGLOBAL 格式。
    if let Err(error) = unsafe { data.SetData(&format, &medium, true) }
    {
        unsafe { ReleaseStgMedium(&mut medium) };
        return Err(format!("写入收集拖出表示失败：{error}"));
    }
    Ok(())
}

/// 写标准 DROPDESCRIPTION（类型和两个有界 UTF-16 字段）；格式只用于呈现，不提交文件操作。
pub(crate) fn set_drop_description(data: &IDataObject, kind: windows::Win32::UI::Shell::DROPIMAGETYPE, message: &str, insert: &str) -> Result<(), String> {
    let id = unsafe { RegisterClipboardFormatW(windows::Win32::UI::Shell::CFSTR_DROPDESCRIPTION) };
    if id == 0 { return Err("注册拖放描述失败".into()); }
    let mut bytes = Vec::with_capacity(1044);
    bytes.extend(kind.0.to_le_bytes());
    for text in [message,insert] {
        let mut field = [0u16;260];
        let mut n = 0;
        for ch in text.chars().take_while(|ch| *ch != '\0') {
            if n + ch.len_utf16() >= field.len() { break; }
            n += ch.encode_utf16(&mut field[n..]).len();
        }
        bytes.extend(field.into_iter().flat_map(u16::to_le_bytes));
    }
    put_drag_bytes(data,id as u16,&bytes)
}

/// 将复制或剪切首选效果写入 Shell IDataObject。
pub(crate) fn set_drop_effect(data_object: &IDataObject, format_name: PCWSTR, effect: DROPEFFECT) -> Result<(), String>
{
    let format_id = unsafe { RegisterClipboardFormatW(format_name) }; // 指定的 Shell 效果格式。
    if format_id == 0
    {
        return Err("注册 Shell 首选投放效果格式失败".to_string());
    }
    let memory = unsafe { GlobalAlloc(GMEM_MOVEABLE, size_of::<u32>()) }.map_err(|error| format!("分配 Shell 剪贴板效果内存失败: {error}"))?; // IDataObject 接管的可移动全局内存。
    let value = unsafe { GlobalLock(memory) }.cast::<u32>(); // 写入首选效果的 DWORD 地址。
    if value.is_null()
    {
        let mut medium = STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: memory }, ..Default::default() }; // 用于释放失败分配的存储介质。
        unsafe { ReleaseStgMedium(&mut medium) };
        return Err("锁定 Shell 剪贴板效果内存失败".to_string());
    }
    unsafe { value.write(effect.0) };
    let _ = unsafe { GlobalUnlock(memory) };
    let format = FORMATETC { cfFormat: format_id as u16, ptd: null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 }; // Shell 首选投放效果的数据格式描述。
    let mut medium = STGMEDIUM { tymed: TYMED_HGLOBAL.0 as u32, u: STGMEDIUM_0 { hGlobal: memory }, ..Default::default() }; // 将所有权转交给 IDataObject 的效果存储介质。
    if let Err(error) = unsafe { data_object.SetData(&format, &medium, true) }
    {
        unsafe { ReleaseStgMedium(&mut medium) };
        return Err(format!("写入 Shell 首选投放效果失败: {error}"));
    }
    Ok(())
}

/// 目标已真实移动整批来源时，向 OLE 源声明移动由目标负责，避免系统再次删除或移动原路径。
/// 任一效果写入失败都返回 false，由调用方退回更保守的 COPY 回执，不能只凭选择过移动就宣称完成。
pub(crate) fn confirm_target_performed_move(data_object: &IDataObject) -> bool
{
    use windows::Win32::UI::Shell::{CFSTR_LOGICALPERFORMEDDROPEFFECT, CFSTR_PERFORMEDDROPEFFECT};
    if let Err(error) = set_drop_effect(data_object, CFSTR_PERFORMEDDROPEFFECT, DROPEFFECT_NONE)
    {
        crate::log_warn!("收集拖入：写入目标已处理效果失败，保留源文件：{error}");
        return false;
    }
    if let Err(error) = set_drop_effect(data_object, CFSTR_LOGICALPERFORMEDDROPEFFECT, DROPEFFECT_MOVE)
    {
        crate::log_warn!("收集拖入：写入逻辑移动效果失败，保留源文件：{error}");
        return false;
    }
    true
}

/// 从 Shell IDataObject 读取指定效果格式，并验证外部内存大小。
fn read_drop_effect(data_object: &IDataObject, format_name: PCWSTR) -> Option<DROPEFFECT>
{
    let format_id = unsafe { RegisterClipboardFormatW(format_name) }; // 指定投放效果剪贴板格式。
    if format_id == 0
    {
        return None;
    }
    let format = FORMATETC { cfFormat: format_id as u16, ptd: null_mut(), dwAspect: DVASPECT_CONTENT.0, lindex: -1, tymed: TYMED_HGLOBAL.0 as u32 }; // 请求首选投放效果的格式描述。
    let mut medium = unsafe { data_object.GetData(&format) }.ok()?; // IDataObject 返回的效果存储介质。
    if medium.tymed != TYMED_HGLOBAL.0 as u32 || unsafe { GlobalSize(medium.u.hGlobal) } < size_of::<u32>()
    {
        unsafe { ReleaseStgMedium(&mut medium) };
        return None;
    }
    let memory = unsafe { medium.u.hGlobal }; // 存放 DROPEFFECT DWORD 的全局内存。
    let value = unsafe { GlobalLock(memory) }.cast::<u32>(); // 只读首选效果 DWORD 地址。
    let effect = (!value.is_null()).then(|| DROPEFFECT(unsafe { value.read() })); // 已读取的可选系统投放效果。
    if !value.is_null()
    {
        let _ = unsafe { GlobalUnlock(memory) };
    }
    unsafe { ReleaseStgMedium(&mut medium) };
    effect
}

/// 将系统 DROPEFFECT 转换为用户可见的稳定名称。
fn drop_effect_name(effect: DROPEFFECT) -> &'static str
{
    if (effect & DROPEFFECT_MOVE).0 != 0
    {
        "移动"
    }
    else if (effect & DROPEFFECT_COPY).0 != 0
    {
        "复制"
    }
    else if (effect & DROPEFFECT_LINK).0 != 0
    {
        "创建链接"
    }
    else
    {
        "无"
    }
}

/// 初始化专用 Shell 线程的 STA COM apartment。
pub fn initialize_shell_apartment() -> Result<(), String> { unsafe { OleInitialize(None) }.map_err(|error| format!("初始化 Shell STA/OLE 失败: {error}")) }

/// 释放专用 Shell 线程的 COM apartment。
pub fn uninitialize_shell_apartment() { unsafe { OleUninitialize() }; }

/// 仅读取两个真实桌面目录的直接子项及显式开启的五类系统对象。
pub fn enumerate_desktop_items() -> Result<Vec<DesktopItem>, String>
{
    let visible = visible_icons()?; // 先完整校验配置，读取失败不发布部分结果。
    let mut references = Vec::new(); // 可重新解析的真实目录子项及系统对象引用。
    let mut roots = HashSet::new(); // 重定向到相同目录时只读取一次。
    for folder in [FOLDERID_Desktop, FOLDERID_PublicDesktop]
    {
        let raw = unsafe { SHGetKnownFolderPath(&folder, KF_FLAG_DEFAULT, None) }.map_err(|error| format!("读取实际桌面目录失败：{error}"))?; // Known Folder 返回当前重定向路径。
        let path = unsafe { raw.to_string() }.map_err(|error| format!("转换桌面目录路径失败：{error}")); // 在释放 COM 字符串前复制路径。
        unsafe { CoTaskMemFree(Some(raw.0.cast())) };
        let path = path?; // 完整 Unicode 桌面目录。
        if !roots.insert(path.to_lowercase())
        {
            continue;
        }
        let entries = std::fs::read_dir(&path).map_err(|error| format!("读取桌面目录失败，路径：{path}，错误：{error}"))?; // 不递归，不展开快捷方式目标。
        for entry in entries
        {
            let entry = entry.map_err(|error| format!("读取桌面子项失败，路径：{path}，错误：{error}"))?; // 当前实际目录的直接子项。
            let metadata = entry.metadata().map_err(|error| format!("读取桌面子项属性失败，路径：{}，错误：{error}", entry.path().display()))?; // Windows 原始隐藏属性。
            if metadata.file_attributes() & 0x2 != 0
            {
                continue;
            }
            let reference = entry.path().into_os_string().into_string().map_err(|_| "桌面项目路径包含无效 Unicode".to_string())?; // 保持原始文件与快捷方式身份。
            references.push(reference);
        }
    }
    for ((folder, _), enabled) in SYSTEM_ICONS.iter().zip(visible)
    {
        if !enabled
        {
            continue;
        }
        let pidl = OwnedPidl(unsafe { SHGetKnownFolderIDList(folder, 0, None) }.map_err(|error| format!("读取已开启系统图标 PIDL 失败：{error}"))?); // 独立获取系统对象，不枚举桌面根。
        references.push(shell_name(pidl.0, SIGDN_DESKTOPABSOLUTEPARSING).unwrap_or_else(|_| encoded_pidl_reference(pidl.0)));
    }
    // 本次枚举观察到的完整项目集合。
    let mut items = Vec::new();
    let mut identities = HashSet::new(); // 同一稳定身份去重，同名不同路径仍保留。
    for reference in references
    {
        let resolved = parse_desktop_item_reference(&reference); // 元数据解析失败仍保留真实目录项目。
        let stable_reference = resolved.as_ref().ok().and_then(|pidl| shell_name(pidl.0, SIGDN_DESKTOPABSOLUTEPARSING).ok()).unwrap_or(reference); // 复用原来的 Shell 稳定名称。
        if !identities.insert(stable_reference.to_lowercase())
        {
            continue;
        }
        // 从稳定引用重新解析出的 PIDL。
        let resolved_pidl = parse_desktop_item_reference(&stable_reference);
        // 当前项目的系统显示名称读取结果。
        let display_name = match &resolved_pidl
        {
            Ok(resolved) => shell_name(resolved.0, SIGDN_NORMALDISPLAY),
            Err(error) => Err(error.clone()),
        };
        // 当前项目的系统图像读取结果。
        let system_image = resolved_pidl.as_ref().ok().and_then(|resolved| system_image_data_url(resolved.0));
        // 可访问性只看名称是否解析成功（能不能打开）：图标缺失只影响呈现，不把项目标成不可用。
        // 旧界面也是「没有关联图标就用通用图标」，而不是把项目判成不可用。
        let availability = if display_name.is_ok()
        {
            DesktopItemAvailability::Available
        }
        else
        {
            DesktopItemAvailability::Unavailable
        };
        if system_image.is_none()
        {
            crate::log_debug!("桌面项目缺少关联图标，绘制时回退通用图标：{stable_reference}");
        }
        // 元数据失败时仍可呈现并恢复的项目名称。
        let display_name = display_name.unwrap_or_else(|_| stable_reference.clone());

        items.push(DesktopItem { stable_reference, display_name, system_image, availability });
    }

    Ok(items)
}

/// 读取 PIDL 对应的 Shell 名称。
fn shell_name(pidl: *const ITEMIDLIST, kind: SIGDN) -> Result<String, String>
{
    // Shell 分配的名称缓冲区。
    let name_pointer = unsafe { SHGetNameFromIDList(pidl, kind) }.map_err(|error| format!("读取 Shell 项目名称失败: {error}"))?;
    // 已转换的 UTF-8 Shell 名称。
    let name = unsafe { name_pointer.to_string() }.map_err(|error| format!("转换 Shell 项目名称失败: {error}"));
    unsafe { CoTaskMemFree(Some(name_pointer.0.cast())) };
    name
}

/// 将 PIDL 编码为可重新提交给 Shell 的稳定兜底引用。
fn encoded_pidl_reference(pidl: *const ITEMIDLIST) -> String
{
    // Shell PIDL 的完整字节长度。
    let byte_length = unsafe { ILGetSize(Some(pidl)) } as usize;
    // 当前 PIDL 的二进制内容。
    let bytes = unsafe { std::slice::from_raw_parts(pidl.cast::<u8>(), byte_length) };
    format!("pidl:{}", STANDARD.encode(bytes))
}

/// 将稳定引用重新解析为 Shell PIDL。
fn parse_desktop_item_reference(reference: &str) -> Result<OwnedPidl, String>
{
    if let Some(encoded) = reference.strip_prefix("pidl:")
    {
        // 从稳定引用解码并校验的 PIDL 字节。
        let bytes = decode_pidl_bytes(encoded)?;
        // COM 任务分配器提供的 PIDL 内存。
        let pidl = unsafe { CoTaskMemAlloc(bytes.len()) }.cast::<ITEMIDLIST>();
        if pidl.is_null()
        {
            return Err("分配 Shell PIDL 内存失败".to_string());
        }
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), pidl.cast::<u8>(), bytes.len()) };
        return Ok(OwnedPidl(pidl));
    }

    // 传给 Shell 的稳定解析名称。
    let display_name = HSTRING::from(reference);
    // Shell 分配的解析结果 PIDL。
    let mut pidl = null_mut();
    unsafe { SHParseDisplayName(&display_name, None, &mut pidl, 0, None) }.map_err(|error| format!("重新解析 Shell 项目引用失败: {error}"))?;
    if pidl.is_null()
    {
        return Err("Shell 项目引用解析结果为空".to_string());
    }

    Ok(OwnedPidl(pidl))
}

/// 解码并校验序列化 PIDL 的项目边界与终止项。
fn decode_pidl_bytes(encoded: &str) -> Result<Vec<u8>, String>
{
    // Base64 解码后的 PIDL 字节。
    let bytes = STANDARD.decode(encoded).map_err(|error| format!("解码 Shell PIDL 引用失败: {error}"))?;
    // 当前 SHITEMID 的起始偏移。
    let mut offset = 0;

    loop
    {
        if offset + 2 > bytes.len()
        {
            return Err("Shell PIDL 引用缺少终止项".to_string());
        }

        // 当前 SHITEMID 的完整字节长度。
        let item_length = u16::from_le_bytes([bytes[offset], bytes[offset + 1]]) as usize;
        if item_length == 0
        {
            if offset + 2 == bytes.len()
            {
                return Ok(bytes);
            }
            return Err("Shell PIDL 引用包含终止项后的数据".to_string());
        }
        if item_length < 2 || offset + item_length > bytes.len()
        {
            return Err("Shell PIDL 引用包含无效项目长度".to_string());
        }

        offset += item_length;
    }
}

/// 读取 PIDL 对应的 48 像素 Shell 系统图像。
fn system_image_data_url(pidl: *const ITEMIDLIST) -> Option<String>
{
    // Shell 系统图像索引结果。
    let mut file_info = SHFILEINFOW::default();
    // PIDL 查询结果标志。
    let query_result = unsafe { SHGetFileInfoW(windows::core::PCWSTR(pidl.cast::<u16>()), FILE_FLAGS_AND_ATTRIBUTES(0), Some(&mut file_info), size_of::<SHFILEINFOW>() as u32, SHGFI_PIDL | SHGFI_SYSICONINDEX) };
    if query_result == 0
    {
        return None;
    }

    // 与 Explorer 桌面大图标模式一致的 HICON。
    let icon = unsafe { SHGetImageList::<IImageList>(SHIL_EXTRALARGE as i32).ok()?.GetIcon(file_info.iIcon, ILD_TRANSPARENT.0).ok()? };
    // 供浏览器直接呈现的 PNG data URL。
    let encoded = unsafe { icon_data_url(icon) };
    unsafe {
        let _ = DestroyIcon(icon);
    }
    encoded
}

/// 系统通用文件/文件夹图标（与扩展名无关）：关联图标读不到时的兜底。
///
/// 用 `SHGFI_USEFILEATTRIBUTES` 直接问系统要“一个普通文件 / 一个文件夹”的图标，
/// 不依赖真实路径存在，也不会因为某项关联图标损坏而连通用图标一起丢。
pub(crate) fn generic_system_image(directory: bool) -> Option<String>
{
    let mut file_info = SHFILEINFOW::default();
    // 虚拟路径只用于让系统按属性取图标，不会访问磁盘。
    let path = HSTRING::from(if directory { "folder" } else { "file" });
    let attributes = if directory { FILE_ATTRIBUTE_DIRECTORY } else { FILE_ATTRIBUTE_NORMAL };
    let query = unsafe { SHGetFileInfoW(windows::core::PCWSTR(path.as_ptr()), FILE_FLAGS_AND_ATTRIBUTES(attributes.0), Some(&mut file_info), size_of::<SHFILEINFOW>() as u32, SHGFI_USEFILEATTRIBUTES | SHGFI_SYSICONINDEX) };
    if query == 0
    {
        return None;
    }
    let icon = unsafe { SHGetImageList::<IImageList>(SHIL_EXTRALARGE as i32).ok()?.GetIcon(file_info.iIcon, ILD_TRANSPARENT.0).ok()? };
    let encoded = unsafe { icon_data_url(icon) };
    unsafe {
        let _ = DestroyIcon(icon);
    }
    encoded
}

/// 将 Shell HICON 编码为浏览器可直接渲染的 PNG data URL。
unsafe fn icon_data_url(icon: HICON) -> Option<String>
{
    /// Desktop Tools 桌面项目图标边长。
    const ICON_SIZE: i32 = 48;
    // 用于绘制图标的内存设备上下文。
    let device_context = unsafe { CreateCompatibleDC(None) };
    if device_context.is_invalid()
    {
        return None;
    }

    // 自顶向下的 32 位 BGRA DIB 描述。
    let bitmap_info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: ICON_SIZE, biHeight: -ICON_SIZE, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() };
    // DIB 像素内存首地址。
    let mut bits: *mut c_void = null_mut();
    // 承载系统图标的 DIB 句柄。
    let bitmap = unsafe {
        match CreateDIBSection(Some(device_context), &bitmap_info, DIB_RGB_COLORS, &mut bits, None, 0)
        {
            Ok(value) => value,
            Err(_) =>
            {
                let _ = DeleteDC(device_context);
                return None;
            }
        }
    };
    // 设备上下文之前选中的 GDI 对象。
    let previous_bitmap = unsafe { SelectObject(device_context, HGDIOBJ(bitmap.0)) };
    // DIB 像素字节长度。
    let byte_length = (ICON_SIZE * ICON_SIZE * 4) as usize;
    unsafe { std::ptr::write_bytes(bits, 0, byte_length) };
    // 系统图标绘制结果。
    let draw_result = unsafe { DrawIconEx(device_context, 0, 0, icon, ICON_SIZE, ICON_SIZE, 0, None, DI_NORMAL) };
    // 从 DIB 复制出的 BGRA 数据。
    let bgra = unsafe { std::slice::from_raw_parts(bits.cast::<u8>(), byte_length) };
    // 当前图标是否已经携带有效 alpha。
    let has_alpha = bgra.chunks_exact(4).any(|pixel| pixel[3] != 0);
    // PNG 编码器需要的 RGBA 数据。
    let mut rgba = Vec::with_capacity(byte_length);
    for pixel in bgra.chunks_exact(4)
    {
        // 旧式 HICON 缺少 alpha 时按非黑像素补全不透明度。
        let alpha = if has_alpha
        {
            pixel[3]
        }
        else if pixel[0] != 0 || pixel[1] != 0 || pixel[2] != 0
        {
            255
        }
        else
        {
            0
        };
        let mut color = [pixel[2], pixel[1], pixel[0], alpha]; // PNG 使用直通 Alpha 的 RGBA 像素。
        // GDI 绘制结果已预乘 Alpha，编码前还原颜色，避免半透明边缘被重复压暗。
        if has_alpha && alpha > 0 && alpha < 255
        {
            for channel in &mut color[..3]
            {
                *channel = ((u32::from(*channel) * 255 + u32::from(alpha) / 2) / u32::from(alpha)).min(255) as u8;
            }
        }
        rgba.extend_from_slice(&color);
    }

    unsafe {
        SelectObject(device_context, previous_bitmap);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(device_context);
    }
    if draw_result.is_err()
    {
        return None;
    }

    // PNG 文件内容。
    let mut encoded = Vec::new();
    {
        // 48x48 RGBA PNG 编码器。
        let mut encoder = png::Encoder::new(&mut encoded, ICON_SIZE as u32, ICON_SIZE as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        // PNG 数据写入器。
        let mut writer = encoder.write_header().ok()?;
        writer.write_image_data(&rgba).ok()?;
    }

    Some(format!("data:image/png;base64,{}", STANDARD.encode(encoded)))
}

#[cfg(test)]
#[path = "shell.test.rs"]
mod tests;

#[cfg(test)]
#[path = "shell_drag_review_tests.rs"]
mod drag_review_tests;

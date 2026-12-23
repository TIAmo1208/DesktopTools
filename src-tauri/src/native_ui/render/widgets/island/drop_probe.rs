//! 复用官方 OLE 投放目标与收集收入规则。诊断端口只允许本次生成的一个临时文件。
use super::*;
use crate::{
    backend::features::collect::{IncomingContent, ReceiveResult},
    backend::drop_bridge::{IslandDropFact, IslandDropKind, IslandDropPort},
    backend::platform::windows::island_drop,
};
use std::{
    path::PathBuf,
    rc::Rc,
    sync::{Arc, Mutex},
};
use windows::Win32::{
    Foundation::POINTL,
    System::{
        Com::{CoTaskMemFree, IDataObject},
        Ole::{DROPEFFECT, DROPEFFECT_COPY, DROPEFFECT_MOVE, DROPEFFECT_NONE, OleInitialize, OleUninitialize},
        SystemServices::MODIFIERKEYS_FLAGS,
    },
    UI::Shell::{BHID_DataObject, IShellItemArray, SHCreateShellItemArrayFromIDLists, SHParseDisplayName},
};
pub(super) const DROP_CHANGED: u32 = WM_APP + 14;
struct ProbePort
{
    hwnd: isize,
    root: PathBuf,
    source: PathBuf,
    error: Mutex<Option<String>>,
}
impl IslandDropPort for ProbePort
{
    fn collect_accepting(&self) -> bool { true }
    fn collect_default_mode(&self) -> String { "copy".into() }
    fn island_drop_fact(&self, f: IslandDropFact)
    {
        let kind = if !f.active
        {
            0
        }
        else if f.kind == IslandDropKind::Collect
        {
            1
        }
        else
        {
            2
        };
        unsafe {
            let _ = PostMessageW(Some(HWND(self.hwnd as _)), DROP_CHANGED, WPARAM(kind), LPARAM(0));
        }
    }
    fn receive_collect(&self, content: IncomingContent, mode: String, names: Option<Vec<String>>) -> std::result::Result<ReceiveResult, String>
    {
        if mode != "copy" || names.is_some() || !matches!(&content,IncomingContent::Files(paths) if paths.len()==1 && std::path::Path::new(&paths[0])==self.source)
        {
            return Err("诊断端口拒绝注入样本以外的数据".into());
        }
        crate::backend::features::collect::receive(&self.root, None, content, "copy", false)
    }
    fn report_error(&self, e: String)
    {
        if let Ok(mut slot) = self.error.lock()
        {
            *slot = Some(e);
        }
    }
}
/// 注册命中不碰正式 WebView 的单例。关闭窗口前必须先释放返回的 OLE 注册。
fn register(w: &IslandWindow, port: Arc<dyn IslandDropPort>) -> Result<island_drop::IslandDropTargets>
{
    let hwnd = w.hwnd;
    island_drop::register_with_hit_test(
        hwnd,
        port,
        Rc::new(move |x, y| {
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const IslandRuntime;
            let Some(rt) = (unsafe { ptr.as_ref() })
            else
            {
                return false;
            };
            let mut p = POINT { x, y };
            unsafe {
                if !windows::Win32::Graphics::Gdi::ScreenToClient(hwnd, &mut p).as_bool()
                {
                    return false;
                }
            }
            outline_contains(&rt.geometry.outline(), rt.dpi.px_to_dip(p.x), rt.dpi.px_to_dip(p.y))
        }),
    )
    .map_err(|e| Error::new(E_FAIL, e))
}
struct Ole;
impl Drop for Ole
{
    fn drop(&mut self)
    {
        unsafe {
            OleUninitialize();
        }
    }
}
pub(super) fn probe(w: &IslandWindow, dpi: DpiScale, events: &mut Vec<String>) -> Result<()>
{
    use std::fs;
    let err = |e: std::io::Error| Error::new(E_FAIL, e.to_string());
    let root = std::env::temp_dir().join(format!("desktop-tools-island-drop-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()));
    fs::create_dir(&root).map_err(err)?;
    let source = root.join("只读投放样本.txt");
    fs::write(&source, b"copy only").map_err(err)?;
    unsafe {
        OleInitialize(None)?;
    }
    let _ole = Ole;
    w.switch(IslandState::Collapsed, "OLE 收集探针")?;
    let port = Arc::new(ProbePort { hwnd: w.hwnd.0 as isize, root: root.clone(), source: source.clone(), error: Default::default() });
    let targets = register(w, port.clone())?;
    let target = targets.target_for(w.hwnd).ok_or_else(|| Error::new(E_FAIL, "未取得注册的 OLE 目标"))?;
    let mut pidl = std::ptr::null_mut();
    unsafe {
        SHParseDisplayName(&HSTRING::from(source.to_string_lossy().as_ref()), None, &mut pidl, 0, None)?;
    }
    let items = unsafe {
        let result = SHCreateShellItemArrayFromIDLists(&[pidl as *const _]);
        CoTaskMemFree(Some(pidl.cast()));
        result
    }?;
    let items: IShellItemArray = items;
    let data = unsafe { items.BindToHandler::<_, IDataObject>(None, &BHID_DataObject) }?;
    let center = || -> Result<POINTL> {
        let mut win = RECT::default();
        unsafe {
            GetWindowRect(w.hwnd, &mut win)?;
        }
        let (x, y) = card_center_local_point(w.geometry().cards[0], dpi);
        Ok(POINTL { x: win.left + x, y: win.top + y })
    };
    let pt = center()?;
    let mut effect = DROPEFFECT(DROPEFFECT_COPY.0 | DROPEFFECT_MOVE.0);
    unsafe {
        target.DragEnter(&data, MODIFIERKEYS_FLAGS(0), pt, &mut effect)?;
    }
    w.pump_for(8)?;
    if effect != DROPEFFECT_COPY || w.state() != IslandState::Compact
    {
        return Err(Error::new(E_FAIL, "OLE 未进入只复制接收态"));
    }
    let pt = center()?;
    let mut effect = DROPEFFECT_COPY;
    unsafe {
        target.DragOver(MODIFIERKEYS_FLAGS(0), pt, &mut effect)?;
        target.Drop(&data, MODIFIERKEYS_FLAGS(0), pt, &mut effect)?;
    }
    w.pump_for(8)?;
    if effect != DROPEFFECT_COPY || fs::read(&source).map_err(err)? != b"copy only" || crate::backend::features::collect::list(&root).map_err(err)?.len() != 1
    {
        return Err(Error::new(E_FAIL, format!("收集箱未收入副本或源被改动：{:?}", port.error.lock().ok())));
    }
    let mut move_only = DROPEFFECT_MOVE;
    let pt = center()?;
    unsafe {
        target.DragEnter(&data, MODIFIERKEYS_FLAGS(0), pt, &mut move_only)?;
        target.Drop(&data, MODIFIERKEYS_FLAGS(0), pt, &mut move_only)?;
    }
    w.pump_for(8)?;
    if move_only != DROPEFFECT_NONE
    {
        return Err(Error::new(E_FAIL, "只允许移动时应拒绝 Drop"));
    }
    drop(target);
    drop(targets);
    events.push("[drop] 真实注册 IDropTarget，注入 Shell 文件 IDataObject：Enter/Over/Drop=copy，临时收集箱收入1项且源字节不变；move-only 放下返回 none；未访问个人收集箱".into());
    // 仅删除本函数新建且验证过的独占目录，不接受外部路径。
    if root.parent() == Some(std::env::temp_dir().as_path()) && root.file_name().is_some_and(|n| n.to_string_lossy().starts_with("desktop-tools-island-drop-"))
    {
        fs::remove_dir_all(root).map_err(err)?;
    }
    Ok(())
}

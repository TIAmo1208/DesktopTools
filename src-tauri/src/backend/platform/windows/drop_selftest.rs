// 投放自检：不建可见窗口、不接管桌面，验证 OLE 投放的端到端结果。
//
// 做法：隐藏消息窗上注册真实投放目标 → 用真实 `CF_HDROP` 数据对象在临时围栏上走
// `DragEnter` / `DragOver` / `Drop` → 读取效果与成员变化，最后撤销临时围栏并清理素材。
use tauri::Manager;
use windows::Win32::Foundation::POINTL;
use windows::Win32::System::Com::IDataObject;
use windows::Win32::System::Ole::{DROPEFFECT, OleInitialize};
use windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS;
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, HWND_MESSAGE, WINDOW_EX_STYLE};
use windows::core::{HSTRING, w};

/// 临时围栏标题：自检用完立刻撤销。
const TITLE: &str = "投放自检—临时";

/// 运行一次投放自检，返回可序列化的读数。
pub(crate) fn run(app: &tauri::AppHandle) -> Result<serde_json::Value, String>
{
    let _ = unsafe { OleInitialize(None) }; // 已初始化时返回 S_FALSE，不影响后续注册。
    // 自检素材：放在系统临时目录，自检结束删除。
    let source = std::env::temp_dir().join("desktop-tools-drop-selftest.txt");
    std::fs::write(&source, b"drop selftest").map_err(|error| format!("写入自检素材失败：{error}"))?;
    let window = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), Default::default(), 0, 0, 8, 8, Some(HWND_MESSAGE), None, None, None) }.map_err(|error| format!("创建隐藏自检窗口失败：{error}"))?;
    let data = data_object(&source)?;
    // 自检用的显示器：优先主屏。
    let monitors = crate::backend::platform::windows::enumerate_desktop_monitors()?;
    let monitor = monitors.iter().find(|monitor| monitor.primary).or_else(|| monitors.first()).ok_or_else(|| "没有可用显示器".to_string())?;
    let workspace = app.state::<crate::backend::features::workspace::WorkspaceState>();
    let before = workspace.snapshot().map_err(|error| error.message)?;
    // 临时围栏：放在工作区中部，避开既有围栏。
    let bounds = crate::contracts::WorkspaceRect { left: 480.0, top: 320.0, width: 320.0, height: 260.0 };
    let created = workspace.apply_on_monitor(Some(&monitor.id), crate::contracts::WorkspaceCommand::CreateFence { title: TITLE.to_string(), bounds }).map_err(|error| error.message)?;
    let fence = created.fences.iter().rev().find(|candidate| candidate.title == TITLE).map(|candidate| candidate.id.clone()).ok_or_else(|| "临时围栏创建后找不到".to_string())?;
    // 投放几何：与常驻一致，命中图给出 DIP 区域，这里只放临时围栏一块。
    let scene = std::sync::Arc::new(std::sync::Mutex::new(super::native_drop::DropScene { internal: false, open_fences: Default::default(), fence_pointer: None, fence_scroll: None, committed_scroll: None, dragged: Vec::new(), copying: false, collect_rows: Default::default(), monitor_id: monitor.id.clone(), work_x: monitor.work_x, work_y: monitor.work_y, scale: monitor.scale_factor, regions: vec![crate::contracts::HitRegion { id: fence.clone(), kind: "fence".to_string(), left: bounds.left, top: bounds.top, width: bounds.width, height: bounds.height, priority: 50, target_path: None }] }));
    let target = super::native_drop::install(window, app.clone(), scene.clone(), |_| {})?;
    // 指针落在临时围栏中心（屏幕物理像素）。
    let point = POINTL { x: monitor.work_x + ((bounds.left + bounds.width / 2.0) * monitor.scale_factor).round() as i32, y: monitor.work_y + ((bounds.top + bounds.height / 2.0) * monitor.scale_factor).round() as i32 };
    // 自检诊断：数据对象是否被解析成来源、指针是否落在围栏区域。
    let sources = super::drop_target::filesystem_drop_items(&data).map(|items| items.len()).unwrap_or(0);
    let hit = scene.lock().map(|guard| super::native_drop::region_at(&guard.regions, (bounds.left + bounds.width / 2.0) as f64, (bounds.top + bounds.height / 2.0) as f64).map(|region| region.id.clone())).ok().flatten();
    // 模拟同盘拖动来源：允许复制与移动，由我们协商出执行效果。
    let allowed = DROPEFFECT(3);
    let (mut enter, mut over, mut dropped) = (allowed, allowed, allowed);
    unsafe {
        let _ = target.DragEnter(&data, MODIFIERKEYS_FLAGS(0), point, &mut enter);
        let _ = target.DragOver(MODIFIERKEYS_FLAGS(0), point, &mut over);
        let _ = target.Drop(&data, MODIFIERKEYS_FLAGS(0), point, &mut dropped);
        let _ = target.DragLeave();
    }
    let after = workspace.snapshot().map_err(|error| error.message)?;
    let members = after.fences.iter().find(|candidate| candidate.id == fence).map(|candidate| candidate.members.len()).unwrap_or(0);
    // 撤销临时围栏并清理素材：自检收纳的文件由 Shell 协调按实际文件清除。
    let _ = workspace.apply_on_monitor(Some(&monitor.id), crate::contracts::WorkspaceCommand::DissolveFence { fence_id: fence });
    let moved = !source.exists(); // 素材被真正移动 = 文件传输确实执行。
    let _ = std::fs::remove_file(&source);
    // 移动成功后素材落在桌面：自检必须自己收走，不能在用户桌面上留下测试文件。
    let landed = dirs_desktop().map(|desktop| desktop.join("desktop-tools-drop-selftest.txt"));
    let leftover = landed.as_ref().is_some_and(|path| path.exists());
    if let Some(path) = landed.as_ref()
    {
        let _ = std::fs::remove_file(path);
    }
    Ok(serde_json::json!({
        "dragEnter": enter.0,
        "dragOver": over.0,
        "drop": dropped.0,
        "fenceMembersAfter": members,
        "sourceMoved": moved,
        "sources": sources,
        "regionHit": hit,
        "leftoverRemoved": leftover,
        "layoutRevisionBefore": before.revision,
        "layoutRevisionAfter": after.revision,
    }))
}

/// 当前用户的桌面目录：自检清理落到桌面上的素材用。
fn dirs_desktop() -> Option<std::path::PathBuf>
{
    std::env::var_os("USERPROFILE").map(|home| std::path::PathBuf::from(home).join("Desktop"))
}

/// 用真实文件路径构造数据对象：Shell 项目数组 → `BHID_DataObject`，
/// 与资源管理器拖动时提供的数据对象同一来源，`SHCreateShellItemArrayFromDataObject` 才解析得出来。
fn data_object(path: &std::path::Path) -> Result<IDataObject, String>
{
    use windows::Win32::UI::Shell::{BHID_DataObject, IShellItemArray, SHCreateShellItemArrayFromIDLists, SHParseDisplayName};
    let mut pidl: *mut windows::Win32::UI::Shell::Common::ITEMIDLIST = std::ptr::null_mut();
    let name = HSTRING::from(path.to_string_lossy().into_owned());
    unsafe { SHParseDisplayName(&name, None, &mut pidl, 0, None) }.map_err(|error| format!("解析自检素材路径失败：{error}"))?;
    let item = pidl as *const _;
    let items: IShellItemArray = unsafe { SHCreateShellItemArrayFromIDLists(&[item]) }.map_err(|error| format!("构造自检项目数组失败：{error}"))?;
    unsafe { items.BindToHandler::<_, IDataObject>(None, &BHID_DataObject) }.map_err(|error| format!("构造自检数据对象失败：{error}"))
}

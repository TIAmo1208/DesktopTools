use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::command;

/// 在注册表菜单所在 UI 线程选择目录，取消保持当前门户。
pub fn create_from_desktop_menu() -> Result<Option<String>, String>
{
    crate::log_info!("门户：打开系统目录选择器");
    let selected = crate::backend::platform::windows::settings::choose_directory(0, "选择文件夹门户目录")?; // 无外部窗口作为 owner，避免禁用其他程序。
    if let Some(path) = &selected
    {
        crate::log_debug!("门户：目录已选择，等待宿主读取，目录={path}");
    }
    else
    {
        crate::log_info!("门户：已取消目录选择");
    }
    Ok(selected)
}

/// 使用 Windows Shell 打开门户中的真实文件或目录。
#[tauri::command]
pub fn open_folder_portal_path(root_path: String, path: String) -> Result<(), String>
{
    let root = Path::new(&root_path).canonicalize().map_err(|error| format!("无法访问绑定目录：{error}"))?;
    let target = Path::new(&path).canonicalize().map_err(|error| format!("无法访问门户项目：{error}"))?;
    if !target.starts_with(&root)
    {
        return Err("门户项目超出绑定目录范围".to_string());
    }
    crate::backend::platform::windows::settings::open_path(&target)
}

/// 门户删除复用应用的 Shell STA，绝不直接删除文件系统内容。
#[tauri::command]
pub fn delete_folder_portal_items(state: tauri::State<'_, crate::backend::platform::shell::DesktopItemState>, root_path: String, current_path: String, names: Vec<String>) -> Result<crate::contracts::ShellOperationResult, String> { execute_delete_folder_portal_items(&state, root_path, current_path, names) }

/// 将门户当前目录项目写入系统剪贴板。
#[tauri::command]
pub fn set_folder_portal_clipboard(state: tauri::State<'_, crate::backend::platform::shell::DesktopItemState>, root_path: String, current_path: String, names: Vec<String>, cut: bool) -> Result<crate::contracts::ShellOperationResult, String>
{
    let references = checked_item_paths(&root_path, &current_path, &names)?;
    state.set_portal_clipboard(references, cut).map_err(|error| error.message)
}

/// 将系统剪贴板粘贴到门户当前目录。
#[tauri::command]
pub fn paste_folder_portal_items(state: tauri::State<'_, crate::backend::platform::shell::DesktopItemState>, root_path: String, current_path: String) -> Result<crate::contracts::ShellOperationResult, String>
{
    let (_, current) = checked_directory(&root_path, &current_path)?;
    state.paste_portal(shell_display_path(&current)).map_err(|error| error.message)
}

/// 两种命令传输共用完整选择校验与原生操作结果。
pub(crate) fn execute_delete_folder_portal_items(state: &crate::backend::platform::shell::DesktopItemState, root_path: String, current_path: String, names: Vec<String>) -> Result<crate::contracts::ShellOperationResult, String>
{
    let references = checked_item_paths(&root_path, &current_path, &names)?; // 先校验全部目标，再开始任何操作。
    state.recycle_portal_items(references).map_err(|error| error.message)
}

/// 在当前门户目录校验完整选择后准备原生 OLE 数据对象。
#[tauri::command]
pub async fn prepare_folder_portal_drag(state: tauri::State<'_, crate::backend::platform::shell::DesktopItemState>, root_path: String, current_path: String, names: Vec<String>) -> Result<crate::contracts::ShellDragPreparation, String>
{
    let references = checked_item_paths(&root_path, &current_path, &names)?;
    state.prepare_portal_drag(references).map_err(|error| error.message)
}

/// 仅允许当前目录的直接子项；保留链接本身的路径，删除时不跟随链接目标。
pub(crate) fn checked_item_paths(root_path: &str, current_path: &str, names: &[String]) -> Result<Vec<String>, String>
{
    let (_, current) = checked_directory(root_path, current_path)?; // 当前目录已验证在根目录内。
    if names.is_empty()
    {
        return Err("门户选择为空".to_string());
    }
    let mut references = Vec::new(); // 全部校验成功后才交付 Shell。
    for name in names
    {
        if name.is_empty() || name == "." || name == ".." || name.contains(['\\', '/', ':', '\0']) || name.ends_with(['.', ' '])
        {
            return Err("门户项目名称无效".to_string());
        }
        let target = current.join(name); // 保留直接子项身份，不 canonicalize 到链接目标。
        std::fs::symlink_metadata(&target).map_err(|error| format!("无法访问门户项目：{error}"))?;
        references.push(shell_display_path(&target));
    }
    if references.iter().collect::<std::collections::HashSet<_>>().len() != references.len()
    {
        return Err("门户选择包含重复项目".to_string());
    }
    Ok(references)
}

/// 将 Rust 的 extended-length 路径转换为 Shell 解析接受的显示路径。
fn shell_display_path(path: &Path) -> String
{
    let value = path.to_string_lossy();
    value.strip_prefix(r"\\?\UNC\").map_or_else(|| value.strip_prefix(r"\\?\").unwrap_or(&value).to_string(), |unc| format!(r"\\{unc}"))
}

/// 门户重命名参数只允许当前目录中的单个项目；`expected` 是编辑前记录的文件身份，提交前再核对。
#[derive(Clone, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortalRenameRequest
{
    pub root_path: String,    // 绑定根目录。
    pub current_path: String, // 当前目录。
    pub name: String,         // 已选择的直接子项。
    pub new_name: String,     // 明确提交的新名称。
    #[serde(default)]
    pub expected: Option<crate::backend::platform::shell::PortalItemIdentity>, // 打开编辑窗时的文件身份；直接调用入口可缺省。
}

/// Tauri 原位重命名入口。
#[tauri::command]
pub fn rename_folder_portal_item(state: tauri::State<'_, crate::backend::platform::shell::DesktopItemState>, request: PortalRenameRequest) -> Result<crate::contracts::ShellOperationResult, String> { execute_rename_folder_portal_item(&state, request) }

/// 校验名称、冲突与文件身份后交给现有 Shell STA；失败不覆盖现有文件。
pub(crate) fn execute_rename_folder_portal_item(state: &crate::backend::platform::shell::DesktopItemState, request: PortalRenameRequest) -> Result<crate::contracts::ShellOperationResult, String>
{
    let (reference, name, identity) = checked_portal_rename(&request)?;
    state.rename_portal_item(reference, name, identity).map_err(|error| error.message)
}

/// 从 Shell 成功结果提取实际新名称，并在后台提交线程核对实际对象身份仍等于提交前身份。
/// 不能只信 `items.succeeded`：`.lnk`/`.url` 会被 Shell 补后缀，且成功路径可能已被同名替换；缺失可信实际名/路径或身份不符时不得乐观确认。
pub(crate) fn confirmed_portal_rename_name(request: &PortalRenameRequest, result: &crate::contracts::ShellOperationResult) -> Result<String, String>
{
    let expected = request.expected.as_ref().ok_or_else(|| "缺少提交前记录的文件身份，不能确认重命名结果".to_string())?;
    let mut succeeded = result.items.iter().filter(|item| item.succeeded);
    let Some(item) = succeeded.next()
    else
    {
        return Err("Shell 未回报成功的重命名项目".to_string());
    };
    if succeeded.next().is_some()
    {
        return Err("Shell 回报多个成功项目，不能确认唯一改名结果".to_string());
    }
    let (actual_name, actual_path) = match &item.proof
    {
        Some(proof) =>
        {
            // Shell 对结果项目解析出的真实文件系统路径是权威实际路径（由 perform_file_operation 已捕获）。
            let name = proof.path.file_name().and_then(|name| name.to_str()).filter(|name| !name.is_empty()).ok_or_else(|| "Shell 成功结果缺少实际文件路径".to_string())?;
            (name.to_string(), proof.path.clone())
        }
        None =>
        {
            // 重解析点（如目录 junction）不允许自动补偿，proof 为空；result_name 来自 PostRenameItem 结果对象 SIGDN_FILESYSPATH 的文件名。
            let name = item.result_name.clone().filter(|name| !name.is_empty() && !name.contains(['\\', '/']))
                .or_else(|| item.result_reference.as_deref().and_then(|reference| Path::new(reference).file_name()).and_then(|name| name.to_str()).map(str::to_string).filter(|name| !name.is_empty()))
                .ok_or_else(|| "Shell 成功结果缺少实际名称".to_string())?;
            (name.clone(), Path::new(&request.current_path).join(&name))
        }
    };
    let actual = crate::backend::platform::shell::PortalItemIdentity::capture(&actual_path).map_err(|error| format!("无法核对成功后实际对象身份：{error}"))?;
    if actual != *expected
    {
        return Err("Shell 成功结果的实际对象身份与提交前不一致".to_string());
    }
    Ok(actual_name)
}

/// 门户新名称的本地规则：去首尾空白后必须非空、不是 `.`/`..`、不含路径分隔或非法字符、不以点或空格结尾。
pub(crate) fn checked_portal_new_name(text: &str) -> Result<&str, &'static str>
{
    let name = text.trim();
    if name.is_empty() || name == "." || name == ".." || name.contains(['\\', '/', ':', '\0', '<', '>', '"', '|', '?', '*']) || name.ends_with(['.', ' '])
    {
        return Err("新名称无效");
    }
    Ok(name)
}

/// 校验门户重命名请求：直接子项、有效新名称、名称未变/为空不提交、目标不覆盖、文件身份未变。
pub(crate) fn checked_portal_rename(request: &PortalRenameRequest) -> Result<(String, String, crate::backend::platform::shell::PortalItemIdentity), String>
{
    let references = checked_item_paths(&request.root_path, &request.current_path, &[request.name.clone()])?; // 先校验源项目。
    let name = checked_portal_new_name(&request.new_name).map_err(str::to_string)?; // 和公共命名输入保持一致。
    let source = Path::new(&references[0]); // 不跟随目录链接进行改名。
    let original = source.file_name().and_then(|name| name.to_str()).ok_or_else(|| "门户项目名称无效".to_string())?; // checked_item_paths 保证是直接子项名称。
    if name == original
    {
        return Err("名称未变化".to_string()); // 未修改名称不调用 Shell。
    }
    let identity = match &request.expected
    {
        Some(expected) if expected.matches(source) => expected.clone(), // 编辑窗打开后的任何替换、删除或内容改动都保持原名。
        Some(_) => return Err("门户项目已变化，保持原名".to_string()),
        None => crate::backend::platform::shell::PortalItemIdentity::capture(source)?, // 直接入口在提交时记录身份，STA 执行前再核对。
    };
    let target = source.with_file_name(name); // 目标限定在同一目录。
    let target_exists = match std::fs::symlink_metadata(&target)
    {
        Ok(_) => true,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(error) => return Err(format!("无法确认目标名称是否已存在：{error}")),
    };
    if target_exists
    {
        // 仅大小写改名时，目录项可能仍指向源对象；按重解析点自身身份比较，不跟随链接、不要求链接目标可达。
        let same_entry = name.to_lowercase() == original.to_lowercase()
            && crate::backend::platform::shell::PortalItemIdentity::capture(&target).is_ok_and(|found| found == identity);
        if !same_entry
        {
            return Err("名称已存在，请更换名称后重试".to_string());
        }
    }
    Ok((references[0].clone(), name.to_string(), identity))
}

/// 常驻线程待办的门户重命名请求：后台菜单线程写入，泵线程取走后按当前门户布局打开编辑窗。
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct PortalRenameTicket
{
    /// 菜单所属门户实例。
    pub portal_id: String,
    /// 菜单打开时的规范化绑定根。
    pub root_path: String,
    /// 菜单打开时的当前目录。
    pub current_path: String,
    /// 被右键选中并请求重命名的直接子项名称。
    pub name: String,
    /// 打开菜单前、尚未把控制权交给 Shell 菜单循环时记录的目标文件身份；常驻层只核验，不重新采集基线。
    pub identity: crate::backend::platform::shell::PortalItemIdentity,
}

/// 常驻泵线程待处理的门户重命名请求；同一时刻只保留最新一份。
static PENDING_PORTAL_RENAME: std::sync::Mutex<Option<PortalRenameTicket>> = std::sync::Mutex::new(None);

/// 系统菜单选中门户项目 rename 动词后，请求常驻线程定位名称盒并打开编辑窗（后台线程调用，跨线程安全）。
pub(crate) fn request_portal_item_rename(ticket: PortalRenameTicket)
{
    *PENDING_PORTAL_RENAME.lock().unwrap_or_else(|error| error.into_inner()) = Some(ticket);
    crate::native_ui::render::portal_tile::wake_desktop_pump();
}

/// 常驻泵线程取走待处理的门户重命名请求。
pub(crate) fn take_portal_rename_request() -> Option<PortalRenameTicket> { PENDING_PORTAL_RENAME.lock().unwrap_or_else(|error| error.into_inner()).take() }

/// 仅当 Shell 返回 rename 动词、选择恰好为单个直接子项且打开菜单前已记录身份时，才生成常驻线程的编辑请求。
pub(crate) fn portal_menu_rename_ticket(outcome: Option<crate::backend::platform::windows::NativeMenuOutcome>, request: &PortalMenuRequest, identity: Option<crate::backend::platform::shell::PortalItemIdentity>, root_path: &str, current_path: &str) -> Option<PortalRenameTicket>
{
    if outcome != Some(crate::backend::platform::windows::NativeMenuOutcome::Rename) || request.names.len() != 1 || request.portal_id.is_empty() || identity.is_none()
    {
        return None; // 取消、产品命令、多选、缺少门户身份或身份采集失败都不打开编辑窗，也不执行 Shell 默认 rename。
    }
    Some(PortalRenameTicket { portal_id: request.portal_id.clone(), root_path: root_path.to_string(), current_path: current_path.to_string(), name: request.names[0].clone(), identity: identity? })
}

/// 门户原生菜单请求保留目录边界与所属显示器坐标。
#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortalMenuRequest
{
    #[serde(default)]
    pub portal_id: String,    // 门户实例；Tauri 路由可缺省，常驻入口始终填写。
    pub root_path: String,    // 绑定根目录。
    pub current_path: String, // 当前目录。
    pub names: Vec<String>,   // 直接子项名称。
    pub monitor_id: String,   // 坐标所属宿主。
    pub client_x: f64,        // DIP 横坐标。
    pub client_y: f64,        // DIP 纵坐标。
}

/// Tauri 菜单入口与独立宿主共用执行路径。
#[tauri::command]
pub fn show_folder_portal_menu(state: tauri::State<'_, crate::backend::platform::shell::DesktopItemState>, runtime: tauri::State<'_, std::sync::Arc<crate::backend::app::host::DesktopHostRuntime>>, request: PortalMenuRequest) -> Result<(), String> { execute_show_folder_portal_menu(&state, &runtime, request) }

/// 校验完整选择，转换屏幕坐标并在现有 STA 显示系统菜单。
pub(crate) fn execute_show_folder_portal_menu(state: &crate::backend::platform::shell::DesktopItemState, runtime: &crate::backend::app::host::DesktopHostRuntime, request: PortalMenuRequest) -> Result<(), String>
{
    let references = checked_item_paths(&request.root_path, &request.current_path, &request.names)?; // 仅当前目录已存在的直接子项。
    let (canonical_root, canonical_current) = checked_directory(&request.root_path, &request.current_path)?; // 菜单票据使用会话同源的规范化根/当前目录，常驻层定位不再查盘。
    let canonical_root = canonical_root.to_string_lossy().into_owned();
    let canonical_current = canonical_current.to_string_lossy().into_owned();
    // 必须在进入会阻塞的 Shell 菜单循环前记录基线身份：等待菜单点击期间同名路径即使被替换，编辑窗也只能绑定旧对象并随后拒绝。
    let baseline = if request.names.len() == 1 && !request.portal_id.is_empty()
    {
        match crate::backend::platform::shell::PortalItemIdentity::capture(Path::new(&references[0]))
        {
            Ok(identity) => Some(identity),
            Err(error) =>
            {
                // 菜单仍完整可用（打开/剪贴板等），但没有基线身份的 rename 不打开编辑窗，避免对替代对象生效。
                crate::log_warn!("门户：打开菜单前无法记录项目身份，菜单仍可操作但忽略重命名，门户={}，项目={}，原因={error}", request.portal_id, request.names.first().map(String::as_str).unwrap_or("<无>"));
                None
            }
        }
    }
    else
    {
        None
    };
    crate::log_debug!("门户：准备原生菜单，目录={}，项目={}", request.current_path, references.join(" | ")); // 记录失败时的真实 Shell 路径。
    let hosts = runtime.snapshot().map_err(|error| error.message)?; // 菜单坐标取当前宿主事实。
    let monitor = &hosts.hosts.iter().find(|host| host.monitor.id == request.monitor_id).ok_or("门户显示器不存在")?.monitor;
    let x = f64::from(monitor.work_x) + request.client_x * monitor.scale_factor; // Windows 菜单使用物理屏幕坐标。
    let y = f64::from(monitor.work_y) + request.client_y * monitor.scale_factor;
    if !x.is_finite() || !y.is_finite() || x < i32::MIN as f64 || x > i32::MAX as f64 || y < i32::MIN as f64 || y > i32::MAX as f64
    {
        return Err("门户菜单坐标无效".to_string());
    }
    let outcome = state.show_menu(crate::backend::platform::windows::NativeMenuTarget::FolderItems(references), x.round() as i32, y.round() as i32, Vec::new()).map_err(|error| error.message)?;
    match portal_menu_rename_ticket(outcome, &request, baseline, &canonical_root, &canonical_current)
    {
        Some(ticket) =>
        {
            // 菜单线程只投递回执，不直接碰 UI；编辑窗与提交由常驻泵线程打开和核对。
            crate::log_debug!("门户：系统 Shell rename 动词选中，交常驻层打开编辑窗，门户={}，项目={}", ticket.portal_id, ticket.name);
            request_portal_item_rename(ticket);
        }
        None if outcome == Some(crate::backend::platform::windows::NativeMenuOutcome::Rename) =>
        {
            crate::log_warn!("门户：Shell rename 需单选直接子项且打开菜单前已记录项目身份，忽略，门户={}，选择数={}", request.portal_id, request.names.len());
        }
        None =>
        {}
    }
    Ok(())
}

/// 文件夹门户中一个真实文件系统项目的只读快照。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderPortalItem
{
    /// 当前目录中的文件名，不包含父目录。
    pub name: String,
    /// 项目是否为目录。
    pub is_directory: bool,
    /// 文件大小，目录或无法读取时为空。
    pub size: Option<u64>,
    /// 修改时间的 Unix 秒数，无法读取时为空。
    pub modified_unix: Option<u64>,
}

/// 文件夹门户当前目录的只读快照。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FolderPortalSnapshot
{
    /// 门户绑定的导航根目录。
    pub root_path: String,
    /// 门户当前浏览目录。
    pub current_path: String,
    /// 当前目录是否可访问。
    pub accessible: bool,
    /// 当前目录项目，按文件夹优先、名称升序排列。
    pub items: Vec<FolderPortalItem>,
    /// 无法读取目录时的用户可见原因。
    pub error: Option<String>,
}

/// 验证门户路径为绝对目录，并阻止导航越出绑定根目录。
pub(crate) fn checked_directory(root_path: &str, current_path: &str) -> Result<(PathBuf, PathBuf), String>
{
    let root = Path::new(root_path).canonicalize().map_err(|error| format!("无法访问绑定目录：{error}"))?;
    if !root.is_dir()
    {
        return Err("绑定路径不是目录".to_string());
    }
    let current = Path::new(current_path).canonicalize().map_err(|error| format!("无法访问当前目录：{error}"))?;
    if !current.is_dir()
    {
        return Err("当前路径不是目录".to_string());
    }
    if !current.starts_with(&root)
    {
        return Err("当前目录超出绑定目录范围".to_string());
    }
    Ok((root, current))
}

/// 枚举当前门户目录，失败时保留根路径和当前路径供前端显示恢复入口。
///
/// 原生常驻路径（`render::portal_session`）复用同一函数，保证根目录约束、排序与错误文案一致。
pub(crate) fn read_snapshot(root_path: &str, current_path: &str) -> FolderPortalSnapshot
{
    let root_path = root_path.to_string();
    let current_path = current_path.to_string();
    let checked = checked_directory(&root_path, &current_path);
    let Ok((root, current)) = checked
    else
    {
        return FolderPortalSnapshot { root_path, current_path, accessible: false, items: Vec::new(), error: Some("无法访问门户目录".to_string()) };
    };
    let entries = match std::fs::read_dir(&current)
    {
        Ok(entries) => entries,
        Err(error) => return FolderPortalSnapshot { root_path, current_path, accessible: false, items: Vec::new(), error: Some(format!("读取目录失败：{error}")) },
    };
    let mut items = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            // 目录 junction / 符号链接按跟随后的真实目标呈现；悬空或无法呈现的链接不进入目录行，与后台改名裁决的“可呈现”口径一致。
            let metadata = std::fs::metadata(entry.path()).ok()?;
            let name = entry.file_name().to_string_lossy().into_owned();
            let modified_unix = metadata.modified().ok().and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok()).map(|duration| duration.as_secs());
            Some(FolderPortalItem { name, is_directory: metadata.is_dir(), size: metadata.is_file().then_some(metadata.len()), modified_unix })
        })
        .collect::<Vec<_>>();
    items.sort_by_cached_key(|item| (!item.is_directory, item.name.to_lowercase(), item.name.clone()));
    FolderPortalSnapshot { root_path: root.to_string_lossy().into_owned(), current_path: current.to_string_lossy().into_owned(), accessible: true, items, error: None }
}

/// 获取绑定目录和当前目录的文件夹门户快照。
#[command]
pub fn get_folder_portal_snapshot(root_path: String, current_path: Option<String>) -> Result<FolderPortalSnapshot, String>
{
    if root_path.trim().is_empty()
    {
        return Err("绑定目录不能为空".to_string());
    }
    let current = current_path.filter(|path| !path.trim().is_empty()).unwrap_or_else(|| root_path.clone());
    Ok(read_snapshot(&root_path, &current))
}

#[cfg(test)]
#[path = "folder_portal.test.rs"]
mod tests;

#[cfg(test)]
mod portal_rename_tests
{
    use super::*;
    use crate::backend::platform::shell::PortalItemIdentity;
    use crate::backend::platform::windows::NativeMenuOutcome;

    /// 独立的临时门户目录，测试结束由调用方清理。
    fn temp_root(tag: &str) -> std::path::PathBuf
    {
        let root = std::env::temp_dir().join(format!("desktop-tools-portal-rename-{tag}-{}-{}", std::process::id(), crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    fn menu_request(portal_id: &str, names: &[&str]) -> PortalMenuRequest
    {
        PortalMenuRequest { portal_id: portal_id.into(), root_path: r"C:\资料".into(), current_path: r"C:\资料\子目录".into(), names: names.iter().map(|name| (*name).to_string()).collect(), monitor_id: "屏一".into(), client_x: 8., client_y: 12. }
    }

    fn rename_request(root_path: &str, current_path: &str, name: &str, new_name: &str, expected: Option<PortalItemIdentity>) -> PortalRenameRequest
    {
        PortalRenameRequest { root_path: root_path.into(), current_path: current_path.into(), name: name.into(), new_name: new_name.into(), expected }
    }

    /// 用系统命令创建目录 junction；只用于测试独占临时目录，不跟随链接目标操作。
    fn make_junction(link: &Path, target: &Path)
    {
        use std::os::windows::process::CommandExt;
        let output = std::process::Command::new("cmd").arg("/C").raw_arg(format!("mklink /J \"{}\" \"{}\"", link.display(), target.display())).output().expect("应能启动 cmd mklink /J");
        assert!(output.status.success(), "环境应允许创建临时目录 junction：stdout={}，stderr={}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
    }

    /// 不递归目标，只移除 junction 本身。
    fn remove_junction(link: &Path)
    {
        std::fs::remove_dir(link).expect("remove_dir 只删除 junction 目录项，不进入目标");
    }

    /// 只有系统菜单真选了 rename 且是单选门户子项时才生成编辑请求；多选、缺门户身份、产品命令与取消都不打开编辑窗。
    #[test]
    fn portal_menu_rename_outcome_only_opens_editor_for_single_item()
    {
        let root = temp_root("ticket");
        let path = root.join("旧名.txt");
        std::fs::write(&path, b"ticket").unwrap();
        let identity = PortalItemIdentity::capture(&path).unwrap();
        let request = menu_request("门户一", &["旧名.txt"]);
        assert_eq!(portal_menu_rename_ticket(Some(NativeMenuOutcome::Rename), &request, Some(identity.clone()), r"\\?\C:\资料", r"\\?\C:\资料\子目录"), Some(PortalRenameTicket { portal_id: "门户一".into(), root_path: r"\\?\C:\资料".into(), current_path: r"\\?\C:\资料\子目录".into(), name: "旧名.txt".into(), identity: identity.clone() }));
        assert!(portal_menu_rename_ticket(Some(NativeMenuOutcome::Rename), &menu_request("门户一", &["甲.txt", "乙.txt"]), Some(identity.clone()), r"C:\资料", r"C:\资料\子目录").is_none(), "多选 rename 不打开单项编辑窗");
        assert!(portal_menu_rename_ticket(Some(NativeMenuOutcome::Rename), &menu_request("", &["旧名.txt"]), Some(identity.clone()), r"C:\资料", r"C:\资料\子目录").is_none(), "缺少门户身份不能定位编辑目标");
        assert!(portal_menu_rename_ticket(Some(NativeMenuOutcome::Rename), &request, None, r"C:\资料", r"C:\资料\子目录").is_none(), "菜单前无法记录基线身份时不打开 rename 编辑窗（其它菜单操作不受影响）");
        assert!(portal_menu_rename_ticket(Some(NativeMenuOutcome::Product(0x7000)), &request, Some(identity.clone()), r"C:\资料", r"C:\资料\子目录").is_none(), "产品命令仍走原回传");
        assert!(portal_menu_rename_ticket(None, &request, Some(identity), r"C:\资料", r"C:\资料\子目录").is_none(), "取消不产生编辑请求");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// 后台菜单线程投递的编辑请求由常驻泵一次取走，重复取走为空。
    #[test]
    fn portal_rename_request_is_consumed_once()
    {
        let _ = take_portal_rename_request();
        let root = temp_root("queue");
        let path = root.join("旧名.txt");
        std::fs::write(&path, b"queue").unwrap();
        let identity = PortalItemIdentity::capture(&path).unwrap();
        let ticket = PortalRenameTicket { portal_id: "门户一".into(), root_path: r"C:\资料".into(), current_path: r"C:\资料\子目录".into(), name: "旧名.txt".into(), identity };
        request_portal_item_rename(ticket.clone());
        assert_eq!(take_portal_rename_request(), Some(ticket));
        assert_eq!(take_portal_rename_request(), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// 文件身份区分同一对象的原位改动、同名替换与改名：卷/文件 ID 稳定，大小与修改时间变化即失效。
    #[test]
    fn portal_item_identity_detects_content_change_replacement_and_rename()
    {
        let root = temp_root("identity");
        let path = root.join("资料.txt");
        std::fs::write(&path, b"alpha").unwrap();
        let first = PortalItemIdentity::capture(&path).unwrap();
        assert!(first.matches(&path), "刚采集的身份必须匹配当前文件");
        std::fs::write(&path, b"alpha-beta").unwrap(); // 长度变化，原位修改。
        assert!(!first.matches(&path), "原位写入后旧身份不能继续提交重命名");
        let second = PortalItemIdentity::capture(&path).unwrap();
        assert!(second.matches(&path));
        let renamed = root.join("改名后.txt");
        std::fs::rename(&path, &renamed).unwrap(); // 同卷改名不换文件 ID。
        assert!(second.matches(&renamed), "改名本身保留文件身份");
        std::fs::remove_file(&renamed).unwrap();
        std::fs::write(&renamed, b"alpha-beta").unwrap(); // 同名替换：长度相同但文件 ID 不同。
        assert!(!second.matches(&renamed), "同名新文件不能沿用旧文件的编辑请求");
        let folder = root.join("资料夹");
        std::fs::create_dir(&folder).unwrap();
        let directory = PortalItemIdentity::capture(&folder).unwrap();
        assert!(directory.matches(&folder), "目录链接本身也可记录身份");
        std::fs::remove_file(&root.join("不存在.txt")).unwrap_err();
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// 目录 junction 自身可用最小属性权限采集/比对身份（不读内容、不跟随目标）；悬空 junction 的大小写改名按目录项身份放行给 Shell。
    #[test]
    fn portal_identity_and_case_only_rename_handle_directory_junction_without_following_target()
    {
        let root = temp_root("junction");
        let target = root.join("target-dir");
        std::fs::create_dir(&target).unwrap();
        std::fs::write(target.join("inside.txt"), b"target content").unwrap();
        let link = root.join("portal-link");
        make_junction(&link, &target);
        let link_identity = PortalItemIdentity::capture(&link).expect("FILE_READ_ATTRIBUTES + OPEN_REPARSE_POINT 应能取得目录 junction 身份");
        assert!(link_identity.matches(&link), "目录 junction 身份可重复比对");
        assert_ne!(link_identity, PortalItemIdentity::capture(&target).unwrap(), "junction 记录自身重解析点身份，不是目标目录身份");
        assert_eq!(std::fs::read(target.join("inside.txt")).unwrap(), b"target content");

        let link_text = link.file_name().unwrap().to_string_lossy().into_owned();
        let upper_text = link_text.to_uppercase();
        let root_text = root.to_string_lossy().into_owned();
        let (_, case_name, case_identity) = checked_portal_rename(&rename_request(&root_text, &root_text, &link_text, &upper_text, None)).expect("仅大小写改名：目标目录项身份==源身份应允许");
        assert_eq!(case_name, upper_text);
        assert_eq!(case_identity, link_identity, "直接入口 expected=None 先采集源身份，再判目标同名目录项");
        assert_eq!(checked_portal_rename(&rename_request(&root_text, &root_text, &link_text, &upper_text, Some(link_identity.clone()))).unwrap().1, upper_text, "携带 expected 的同一 junction 大小写改名也放行");

        // 悬空 junction：目标不存在时旧实现 canonicalize 跟随目标会误拒；现在只比较重解析点目录项自身身份。
        let dangling = root.join("dangling-link");
        make_junction(&dangling, &root.join("missing-target"));
        let dangling_identity = PortalItemIdentity::capture(&dangling).expect("悬空 junction 本身可采集身份，目标不可达不影响");
        let dangling_text = dangling.file_name().unwrap().to_string_lossy().into_owned();
        let dangling_upper = dangling_text.to_uppercase();
        let (_, dangling_name, _) = checked_portal_rename(&rename_request(&root_text, &root_text, &dangling_text, &dangling_upper, Some(dangling_identity.clone()))).expect("悬空 junction 的仅大小写改名应放行");
        assert_eq!(dangling_name, dangling_upper);
        assert!(dangling_identity.matches(&dangling));

        // 非大小写改名且目标已存在仍拒绝，不因重解析点身份而放行覆盖其它目录项。
        std::fs::write(root.join("taken.txt"), b"taken").unwrap();
        let before = PortalItemIdentity::capture(&root.join("taken.txt")).unwrap();
        std::fs::write(root.join("source.txt"), b"source").unwrap();
        assert_eq!(checked_portal_rename(&rename_request(&root_text, &root_text, "source.txt", "taken.txt", None)).unwrap_err(), "名称已存在，请更换名称后重试");
        assert_eq!(PortalItemIdentity::capture(&root.join("taken.txt")).unwrap(), before, "拒绝时不改动现有目标");

        remove_junction(&dangling);
        remove_junction(&link);
        assert!(target.join("inside.txt").is_file(), "清理 junction 后目标文件原样保留（未递归删除目标）");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// 成功后验不能只看 succeeded：缺实际名/结果路径、缺 expected、或结果实际对象身份与提交前不符都不得确认。
    #[test]
    fn confirmed_portal_rename_name_requires_verified_actual_object_and_name()
    {
        use crate::contracts::{ShellOperationItemResult, ShellOperationKind, ShellOperationResult};
        let root = temp_root("confirm");
        let root_text = root.canonicalize().unwrap().to_string_lossy().into_owned();
        let source = root.join("source.txt");
        let other = root.join("other.txt");
        std::fs::write(&source, b"source").unwrap();
        std::fs::write(&other, b"other object").unwrap();
        let expected = PortalItemIdentity::capture(&source).unwrap();
        let request = rename_request(&root_text, &root_text, "source.txt", "new.txt", Some(expected));
        let result_with = |result_name: Option<&str>| ShellOperationResult {
            operation_id: 0,
            completed_at_unix_micros: 0,
            kind: ShellOperationKind::Rename,
            aborted: false,
            operation_error: None,
            reversible: false,
            permanent: false,
            effect: None,
            items: vec![ShellOperationItemResult { proof: None, compensation_blocked: None, source_reference: format!("{root_text}\\source.txt"), result_reference: None, succeeded: true, result_code: 0, source_parent_reference: None, source_name: Some("source.txt".into()), result_parent_reference: None, result_name: result_name.map(str::to_string) }],
            message: "模拟 succeeded".into(),
        };
        assert!(confirmed_portal_rename_name(&request, &result_with(Some("new.txt"))).unwrap_err().contains("无法核对成功后实际对象身份"), "结果路径不存在/不能解析成对象时不能确认");
        assert_eq!(confirmed_portal_rename_name(&request, &result_with(None)).unwrap_err(), "Shell 成功结果缺少实际名称", "proof 与 result_name 都没有实际名时不能确认");
        assert_eq!(confirmed_portal_rename_name(&request, &result_with(Some("missing.txt"))).unwrap_err().split('：').next().unwrap(), "无法核对成功后实际对象身份", "结果名指向不存在对象时不能确认");
        assert_eq!(confirmed_portal_rename_name(&request, &result_with(Some("other.txt"))).unwrap_err(), "Shell 成功结果的实际对象身份与提交前不一致", "同名 succeeded 但实际路径是另一个对象（ID 不同）必须拒绝确认");

        let mut missing_expected = request.clone();
        missing_expected.expected = None;
        assert_eq!(confirmed_portal_rename_name(&missing_expected, &result_with(Some("source.txt"))).unwrap_err(), "缺少提交前记录的文件身份，不能确认重命名结果");
        let mut failed = result_with(Some("new.txt"));
        failed.items[0].succeeded = false;
        assert_eq!(confirmed_portal_rename_name(&request, &failed).unwrap_err(), "Shell 未回报成功的重命名项目");
        let mut duplicate = result_with(Some("new.txt"));
        let mut second = duplicate.items[0].clone();
        second.succeeded = true;
        duplicate.items.push(second);
        assert_eq!(confirmed_portal_rename_name(&request, &duplicate).unwrap_err(), "Shell 回报多个成功项目，不能确认唯一改名结果");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// 门户重命名校验直接子项、新名称、未变化/冲突与文件身份；任何非法或陈旧请求都不进入 Shell。
    #[test]
    fn checked_portal_rename_validates_name_boundary_conflict_and_identity()
    {
        let root = temp_root("check");
        let sub = root.join("子目录");
        std::fs::create_dir(&sub).unwrap();
        let source = root.join("旧名.txt");
        std::fs::write(&source, b"original").unwrap();
        let folder = root.join("旧文件夹");
        std::fs::create_dir(&folder).unwrap();
        std::fs::create_dir(root.join("已存在")).unwrap();
        let case_file = root.join("case.txt");
        std::fs::write(&case_file, b"case").unwrap();
        let root_text = root.to_string_lossy().into_owned();
        let sub_text = sub.to_string_lossy().into_owned();
        let expected = PortalItemIdentity::capture(&source).unwrap();

        let (reference, name, identity) = checked_portal_rename(&rename_request(&root_text, &root_text, "旧名.txt", "  新名.txt  ", Some(expected.clone()))).unwrap();
        assert!(reference.ends_with("旧名.txt"), "源引用保留原直接子项：{reference}");
        assert_eq!(name, "新名.txt", "新名称按公共输入规则去首尾空白");
        assert_eq!(identity, expected);
        let (_, folder_name, folder_identity) = checked_portal_rename(&rename_request(&root_text, &root_text, "旧文件夹", " 新文件夹 ", None)).unwrap();
        assert_eq!(folder_name, "新文件夹");
        assert!(folder_identity.matches(&folder), "直接入口在提交时记录目录身份");
        let (_, case_name, _) = checked_portal_rename(&rename_request(&root_text, &root_text, "case.txt", "CASE.txt", None)).unwrap();
        assert_eq!(case_name, "CASE.txt", "仅大小写变化允许提交给 Shell");

        assert_eq!(checked_portal_rename(&rename_request(&root_text, &root_text, "旧名.txt", "旧名.txt", None)).unwrap_err(), "名称未变化");
        assert_eq!(checked_portal_rename(&rename_request(&root_text, &root_text, "旧名.txt", "  旧名.txt  ", None)).unwrap_err(), "名称未变化");
        for invalid in ["", "   ", ".", "..", "坏/名", "坏\\名", "坏:名", "坏*名", "结尾."]
        {
            assert_eq!(checked_portal_rename(&rename_request(&root_text, &root_text, "旧名.txt", invalid, None)).unwrap_err(), "新名称无效", "非法新名称：{invalid:?}");
        }
        assert_eq!(checked_portal_rename(&rename_request(&root_text, &root_text, "旧名.txt", "已存在", None)).unwrap_err(), "名称已存在，请更换名称后重试");
        for invalid in ["", ".", "..", "不存在.txt", "子目录\\x.txt", "../旧名.txt", &source.to_string_lossy()]
        {
            assert!(checked_portal_rename(&rename_request(&root_text, &root_text, invalid, "新名.txt", None)).is_err(), "非法源项目：{invalid:?}");
        }
        assert!(checked_portal_rename(&rename_request(&root_text, &sub_text, "旧名.txt", "新名.txt", None)).is_err(), "不能重命名不在当前目录的直接子项");
        assert!(checked_portal_rename(&rename_request(&sub_text, &sub_text, "旧名.txt", "新名.txt", None)).is_err(), "当前目录不能越过绑定根");

        std::fs::write(&source, b"original changed longer").unwrap();
        assert_eq!(checked_portal_rename(&rename_request(&root_text, &root_text, "旧名.txt", "新名.txt", Some(expected))).unwrap_err(), "门户项目已变化，保持原名");
        let replacement = root.join("替换.txt");
        std::fs::write(&replacement, b"same").unwrap();
        let before = PortalItemIdentity::capture(&replacement).unwrap();
        std::fs::remove_file(&replacement).unwrap();
        std::fs::write(&replacement, b"same").unwrap();
        assert_eq!(checked_portal_rename(&rename_request(&root_text, &root_text, "替换.txt", "新替换.txt", Some(before))).unwrap_err(), "门户项目已变化，保持原名");
        std::fs::remove_file(&replacement).unwrap();
        assert!(checked_portal_rename(&rename_request(&root_text, &root_text, "替换.txt", "新替换.txt", None)).is_err(), "已删除的源项目不能提交");
        std::fs::remove_dir_all(&root).unwrap();
    }
}

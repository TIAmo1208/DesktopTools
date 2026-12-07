//! 待办命令面：Tauri 与原生 transport 共用同一份 execute 执行函数；变更成功后广播 `todo-changed`。
//! 默认提醒填充（合同 §2）在命令层做：仅当 dueAt 从无到有且 remindAt 未手填时生效，纯模型不做隐式副作用。

use crate::backend::features::todo::{self, TodoCreateRequest, TodoPrefs, TodoPrefsPatch, TodoSeverity, TodoSnapshot, TodoSubtaskInput, TodoSubtaskUpdateRequest, TodoTask, TodoUpdateRequest};
use std::path::{Path, PathBuf};
use tauri::{AppHandle, Emitter, Manager};

/// 清除已完成任务的返回值：只报告移除数量。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoClearResult
{
    pub removed: usize, // 本次移除的已完成任务数。
}

/// 解析当前配置目录，与收集箱共用同一份偏好事实。
fn config(app: &AppHandle) -> Result<PathBuf, String>
{
    let settings = app.state::<crate::preferences::SettingsState>(); // 当前偏好。
    crate::preferences::resolve_config_directory(&settings.preferences()?.config_directory)
}

/// 广播 todo-changed；payload 只带原因，不带全量任务。
fn changed(app: &AppHandle, reason: &str)
{
    if let Err(error) = app.emit("todo-changed", serde_json::json!({ "reason": reason }))
    {
        crate::log_warn!("待办：变更事件发送失败，原因={reason}，错误={error}");
    }
}

/// 默认提醒填充：dueAt 有值时返回 dueAt - defaultRemindMinutes，否则 None。
fn default_remind_at(config: &Path, due_at: Option<i64>) -> Result<Option<i64>, String>
{
    let Some(due) = due_at
    else
    {
        return Ok(None);
    };
    let prefs = todo::prefs_get(config).map_err(|error| format!("读取待办偏好失败：{error}"))?; // 当前默认提前量。
    Ok(Some(due - prefs.default_remind_minutes as i64 * 60_000))
}

/// 读取全量待办快照；文件不存在时返回默认空集合。
pub(crate) fn execute_todo_get_snapshot(app: &AppHandle) -> Result<TodoSnapshot, String> { todo::snapshot(&config(app)?).map_err(|error| format!("读取待办失败：{error}")) }

/// 创建父任务；remindAt 缺省时按默认提醒规则填充。
pub(crate) fn execute_todo_create(app: &AppHandle, mut request: TodoCreateRequest) -> Result<TodoTask, String>
{
    let config = config(app)?; // 当前配置目录。
    if request.remind_at.is_none()
    {
        request.remind_at = default_remind_at(&config, request.due_at)?; // 仅缺省时填充，用户已提供则不覆盖。
    }
    let task = todo::create(&config, &request).map_err(|error| format!("创建待办失败：{error}"))?;
    crate::log_info!("待办：已创建任务，id={}", task.id);
    changed(app, "created");
    Ok(task)
}

/// 更新父任务：传入的字段才改，时间字段传 null 清空；默认提醒只在 dueAt 从 null 变有值且前后都没有 remindAt 时填充。
pub(crate) fn execute_todo_update(app: &AppHandle, mut request: TodoUpdateRequest) -> Result<TodoTask, String>
{
    let config = config(app)?; // 当前配置目录。
    if let Some(Some(due)) = request.due_at
        && request.remind_at.is_none()
    {
        let snapshot = todo::snapshot(&config).map_err(|error| format!("读取待办失败：{error}"))?; // 判断跃迁需要旧值。
        let old = snapshot.tasks.iter().find(|task| task.id == request.task_id).ok_or_else(|| format!("待办任务不存在，id={}", request.task_id))?;
        if old.due_at.is_none() && old.remind_at.is_none()
        {
            request.remind_at = Some(Some(due - snapshot.prefs.default_remind_minutes as i64 * 60_000)); // 用户手填过提醒则不覆盖。
        }
    }
    let task = todo::update(&config, &request).map_err(|error| format!("更新待办失败：{error}"))?;
    changed(app, "updated");
    Ok(task)
}

/// 删除父任务。
pub(crate) fn execute_todo_remove(app: &AppHandle, task_id: &str) -> Result<(), String>
{
    todo::remove(&config(app)?, task_id).map_err(|error| format!("删除待办失败：{error}"))?;
    crate::log_info!("待办：已删除任务，id={task_id}");
    changed(app, "removed");
    Ok(())
}

/// 完成或取消完成父任务；父子完成态不联动。
pub(crate) fn execute_todo_set_completed(app: &AppHandle, task_id: &str, completed: bool) -> Result<TodoTask, String>
{
    let task = todo::set_completed(&config(app)?, task_id, completed).map_err(|error| format!("更新待办完成态失败：{error}"))?;
    changed(app, "completed");
    Ok(task)
}

/// 清除全部已完成父任务，返回移除数量。
pub(crate) fn execute_todo_clear_completed(app: &AppHandle) -> Result<TodoClearResult, String>
{
    let removed = todo::clear_completed(&config(app)?).map_err(|error| format!("清除已完成待办失败：{error}"))?;
    crate::log_info!("待办：已清除已完成任务，数量={removed}");
    changed(app, "removed");
    Ok(TodoClearResult { removed })
}

/// 在父任务下追加子任务，返回更新后的父任务。
pub(crate) fn execute_todo_subtask_add(app: &AppHandle, task_id: &str, input: TodoSubtaskInput) -> Result<TodoTask, String>
{
    let task = todo::subtask_add(&config(app)?, task_id, &input).map_err(|error| format!("添加子任务失败：{error}"))?;
    changed(app, "subtask");
    Ok(task)
}

/// 更新子任务：传入的字段才改，dueAt 传 null 清空。
pub(crate) fn execute_todo_subtask_update(app: &AppHandle, request: TodoSubtaskUpdateRequest) -> Result<TodoTask, String>
{
    let task = todo::subtask_update(&config(app)?, &request).map_err(|error| format!("更新子任务失败：{error}"))?;
    changed(app, "subtask");
    Ok(task)
}

/// 删除子任务，返回更新后的父任务。
pub(crate) fn execute_todo_subtask_remove(app: &AppHandle, task_id: &str, subtask_id: &str) -> Result<TodoTask, String>
{
    let task = todo::subtask_remove(&config(app)?, task_id, subtask_id).map_err(|error| format!("删除子任务失败：{error}"))?;
    changed(app, "subtask");
    Ok(task)
}

/// 切换子任务完成态，返回更新后的父任务。
pub(crate) fn execute_todo_subtask_toggle(app: &AppHandle, task_id: &str, subtask_id: &str, done: bool) -> Result<TodoTask, String>
{
    let task = todo::subtask_toggle(&config(app)?, task_id, subtask_id, done).map_err(|error| format!("切换子任务完成态失败：{error}"))?;
    changed(app, "subtask");
    Ok(task)
}

/// 读取标签库。
pub(crate) fn execute_todo_tag_list(app: &AppHandle) -> Result<Vec<String>, String> { todo::tag_list(&config(app)?).map_err(|error| format!("读取标签库失败：{error}")) }

/// 追加标签，返回更新后的标签库。
pub(crate) fn execute_todo_tag_add(app: &AppHandle, tag: &str) -> Result<Vec<String>, String>
{
    let tags = todo::tag_add(&config(app)?, tag).map_err(|error| format!("添加标签失败：{error}"))?;
    changed(app, "tags");
    Ok(tags)
}

/// 删除标签并联动清理父子任务上的引用，返回更新后的标签库。
pub(crate) fn execute_todo_tag_remove(app: &AppHandle, tag: &str) -> Result<Vec<String>, String>
{
    let tags = todo::tag_remove(&config(app)?, tag).map_err(|error| format!("删除标签失败：{error}"))?;
    changed(app, "tags");
    Ok(tags)
}

/// 读取待办偏好。
pub(crate) fn execute_todo_prefs_get(app: &AppHandle) -> Result<TodoPrefs, String> { todo::prefs_get(&config(app)?).map_err(|error| format!("读取待办偏好失败：{error}")) }

/// 部分更新待办偏好，返回更新后的偏好。
pub(crate) fn execute_todo_prefs_set(app: &AppHandle, patch: TodoPrefsPatch) -> Result<TodoPrefs, String>
{
    let prefs = todo::prefs_set(&config(app)?, &patch).map_err(|error| format!("保存待办偏好失败：{error}"))?;
    changed(app, "prefs");
    Ok(prefs)
}

/// 打开待办编辑窗；编辑窗由后续阶段实现，当前只保留占位错误。
pub(crate) fn execute_todo_open_editor(task_id: Option<String>) -> Result<(), String>
{
    let _ = task_id; // 缺省为新建，编辑窗实现后启用。
    Err("待办编辑窗尚未实现".into())
}

/// 读取全量待办快照。
#[tauri::command]
pub fn todo_get_snapshot(app: AppHandle) -> Result<TodoSnapshot, String> { execute_todo_get_snapshot(&app) }

/// 创建父任务；remindAt 缺省时按默认提醒规则填充。
#[tauri::command]
pub fn todo_create(app: AppHandle, title: String, content: Option<String>, severity: Option<TodoSeverity>, tags: Option<Vec<String>>, due_at: Option<i64>, remind_at: Option<i64>, subtasks: Option<Vec<TodoSubtaskInput>>) -> Result<TodoTask, String> { execute_todo_create(&app, TodoCreateRequest { title, content, severity, tags, due_at, remind_at, subtasks }) }

/// 更新父任务：request 内传入的字段才改，时间字段传 null 清空。
#[tauri::command]
pub fn todo_update(app: AppHandle, request: TodoUpdateRequest) -> Result<TodoTask, String> { execute_todo_update(&app, request) }

/// 删除父任务。
#[tauri::command]
pub fn todo_remove(app: AppHandle, task_id: String) -> Result<(), String> { execute_todo_remove(&app, &task_id) }

/// 完成父任务。
#[tauri::command]
pub fn todo_complete(app: AppHandle, task_id: String) -> Result<TodoTask, String> { execute_todo_set_completed(&app, &task_id, true) }

/// 取消完成父任务。
#[tauri::command]
pub fn todo_uncomplete(app: AppHandle, task_id: String) -> Result<TodoTask, String> { execute_todo_set_completed(&app, &task_id, false) }

/// 追加子任务，返回更新后的父任务。
#[tauri::command]
pub fn todo_subtask_add(app: AppHandle, task_id: String, title: String, severity: Option<TodoSeverity>, tags: Option<Vec<String>>, due_at: Option<i64>) -> Result<TodoTask, String> { execute_todo_subtask_add(&app, &task_id, TodoSubtaskInput { id: None, title, severity, tags, due_at, done: None }) }

/// 更新子任务：request 内传入的字段才改，dueAt 传 null 清空。
#[tauri::command]
pub fn todo_subtask_update(app: AppHandle, request: TodoSubtaskUpdateRequest) -> Result<TodoTask, String> { execute_todo_subtask_update(&app, request) }

/// 删除子任务，返回更新后的父任务。
#[tauri::command]
pub fn todo_subtask_remove(app: AppHandle, task_id: String, subtask_id: String) -> Result<TodoTask, String> { execute_todo_subtask_remove(&app, &task_id, &subtask_id) }

/// 切换子任务完成态，返回更新后的父任务。
#[tauri::command]
pub fn todo_subtask_toggle(app: AppHandle, task_id: String, subtask_id: String, done: bool) -> Result<TodoTask, String> { execute_todo_subtask_toggle(&app, &task_id, &subtask_id, done) }

/// 清除全部已完成父任务，返回移除数量。
#[tauri::command]
pub fn todo_clear_completed(app: AppHandle) -> Result<TodoClearResult, String> { execute_todo_clear_completed(&app) }

/// 读取标签库。
#[tauri::command]
pub fn todo_tag_list(app: AppHandle) -> Result<Vec<String>, String> { execute_todo_tag_list(&app) }

/// 追加标签，返回更新后的标签库。
#[tauri::command]
pub fn todo_tag_add(app: AppHandle, tag: String) -> Result<Vec<String>, String> { execute_todo_tag_add(&app, &tag) }

/// 删除标签并联动清理引用，返回更新后的标签库。
#[tauri::command]
pub fn todo_tag_remove(app: AppHandle, tag: String) -> Result<Vec<String>, String> { execute_todo_tag_remove(&app, &tag) }

/// 读取待办偏好。
#[tauri::command]
pub fn todo_prefs_get(app: AppHandle) -> Result<TodoPrefs, String> { execute_todo_prefs_get(&app) }

/// 部分更新待办偏好，返回更新后的偏好。
#[tauri::command]
pub fn todo_prefs_set(app: AppHandle, prefs: TodoPrefsPatch) -> Result<TodoPrefs, String> { execute_todo_prefs_set(&app, prefs) }

/// 打开待办编辑窗（占位，编辑窗由后续阶段实现）。
#[tauri::command]
pub fn todo_open_editor(task_id: Option<String>) -> Result<(), String> { execute_todo_open_editor(task_id) }

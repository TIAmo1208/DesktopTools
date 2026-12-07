//! 待办功能领域层：`<配置目录>/todo/tasks.json` 的原子读写、失败关闭校验、CRUD 用例、标签库与偏好维护。
//! 排序、筛选、提醒集合与行投影等纯函数在 `model`，本文件是唯一的磁盘出入口。

pub(crate) mod model;

use chrono::Local;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(test)]
#[path = "mod.test.rs"]
mod tests;

/// 任务优先级；声明顺序即排序顺序，High 在前表示优先级更高。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TodoSeverity
{
    High,
    Medium,
    Low,
}

/// 待办偏好：新建任务的默认提醒提前量、默认优先级与列表收起显示数。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoPrefs
{
    pub default_remind_minutes: u32,    // 默认提醒提前分钟数，0–10080。
    pub default_severity: TodoSeverity, // 新建任务未指定时的优先级。
    pub collapsed_count: u8,            // 列表收起时显示的行数，只允许 3/5/10。
}

impl Default for TodoPrefs
{
    /// 首次创建文件使用的默认偏好。
    fn default() -> Self { Self { default_remind_minutes: 60, default_severity: TodoSeverity::Medium, collapsed_count: 3 } }
}

/// 子任务：只有 done 布尔完成态，时间同样为 epoch 毫秒。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoSubtask
{
    pub id: String,             // 父任务内唯一的子任务标识。
    pub title: String,          // 去首尾空白后的标题。
    pub severity: TodoSeverity, // 优先级。
    pub tags: Vec<String>,      // 标签库引用，最多 4 项。
    pub due_at: Option<i64>,    // 到期时间。
    pub done: bool,             // 是否已完成。
}

/// 父任务：时间与完成态全部为 epoch 毫秒，None 表示未设置。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoTask
{
    pub id: String,                 // 全表唯一的任务标识。
    pub title: String,              // 去首尾空白后的标题。
    pub content: String,            // 纯文本正文，保留换行。
    pub severity: TodoSeverity,     // 优先级。
    pub tags: Vec<String>,          // 标签库引用，最多 8 项。
    pub subtasks: Vec<TodoSubtask>, // 子任务列表，最多 50 项。
    pub due_at: Option<i64>,        // 到期时间。
    pub remind_at: Option<i64>,     // 提醒时间。
    pub completed_at: Option<i64>,  // 完成时间，null 表示未完成。
    pub created_at: i64,            // 创建时间。
    pub updated_at: i64,            // 最近修改时间。
}

/// 对外快照：命令面返回的完整待办数据，不含磁盘版本号。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoSnapshot
{
    pub prefs: TodoPrefs,     // 待办偏好。
    pub tags: Vec<String>,    // 标签库。
    pub tasks: Vec<TodoTask>, // 全部父任务。
}

/// tasks.json 的磁盘结构：快照外加版本号；version 只在首次创建时写 1，不做迁移。
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct TodoFile
{
    version: u32,         // 数据格式版本，当前固定为 1。
    prefs: TodoPrefs,     // 待办偏好。
    tags: Vec<String>,    // 标签库。
    tasks: Vec<TodoTask>, // 全部父任务。
}

impl Default for TodoFile
{
    /// 文件不存在时视为首次创建的空数据集；此时不落盘，直到第一次写入。
    fn default() -> Self { Self { version: 1, prefs: TodoPrefs::default(), tags: Vec::new(), tasks: Vec::new() } }
}

/// 子任务输入：id 缺省时由后端生成，done 缺省为未完成；create 整体替换与 subtask_add 共用。
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoSubtaskInput
{
    pub id: Option<String>,             // 已有子任务回填的标识；缺省生成新 id。
    pub title: String,                  // 子任务标题。
    pub severity: Option<TodoSeverity>, // 缺省用待办偏好的默认优先级。
    pub tags: Option<Vec<String>>,      // 标签库引用，最多 4 项。
    pub due_at: Option<i64>,            // 到期时间。
    pub done: Option<bool>,             // 完成态，缺省未完成。
}

/// 新建任务参数：除 title 外全部可选，remindAt 的默认填充在命令层做。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoCreateRequest
{
    pub title: String,                           // 必填标题，去首尾空白后 1–120 字符。
    pub content: Option<String>,                 // 正文，缺省空串。
    pub severity: Option<TodoSeverity>,          // 缺省用待办偏好的默认优先级。
    pub tags: Option<Vec<String>>,               // 标签库引用，最多 8 项。
    pub due_at: Option<i64>,                     // 到期时间。
    pub remind_at: Option<i64>,                  // 提醒时间。
    pub subtasks: Option<Vec<TodoSubtaskInput>>, // 初始子任务列表。
}

/// 已出现字段的三态解析：null → Some(None) 表示清空，值 → Some(Some(v)) 表示设置。
fn present_option<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Option<i64>>, D::Error> { Option::<i64>::deserialize(deserializer).map(Some) }

/// 更新任务补丁：字段缺席不改，时间字段传 null 清空；标签非法即整体拒绝。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TodoUpdateRequest
{
    pub task_id: String,                // 目标任务标识。
    pub title: Option<String>,          // 新标题。
    pub content: Option<String>,        // 新正文。
    pub severity: Option<TodoSeverity>, // 新优先级。
    pub tags: Option<Vec<String>>,      // 新标签列表（整体替换）。
    #[serde(deserialize_with = "present_option")]
    pub due_at: Option<Option<i64>>, // 到期时间：缺席不改，null 清空。
    #[serde(deserialize_with = "present_option")]
    pub remind_at: Option<Option<i64>>, // 提醒时间：缺席不改，null 清空。
    pub subtasks: Option<Vec<TodoSubtaskInput>>, // 子任务列表（整体替换）。
}

/// 更新子任务补丁：字段缺席不改，dueAt 传 null 清空。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TodoSubtaskUpdateRequest
{
    pub task_id: String,                // 所属父任务标识。
    pub subtask_id: String,             // 目标子任务标识。
    pub title: Option<String>,          // 新标题。
    pub severity: Option<TodoSeverity>, // 新优先级。
    pub tags: Option<Vec<String>>,      // 新标签列表（整体替换）。
    #[serde(deserialize_with = "present_option")]
    pub due_at: Option<Option<i64>>, // 到期时间：缺席不改，null 清空。
}

/// 偏好部分更新：缺席字段保持原值。
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct TodoPrefsPatch
{
    pub default_remind_minutes: Option<u32>,    // 新的默认提醒提前量。
    pub default_severity: Option<TodoSeverity>, // 新的默认优先级。
    pub collapsed_count: Option<u8>,            // 新的收起显示行数。
}

/// 进程级单调序号：同一毫秒内生成的 id 也不重复。
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

// ponytail: 全局写锁串行化本进程所有待办读改写；单用户桌面场景足够，多写者吞吐有需求再细化。
/// 待办读改写事务的串行锁，避免两条命令通道并发丢失更新。
static WRITE_LOCK: Mutex<()> = Mutex::new(());

/// 返回配置目录下共享的 todo 目录。
pub fn directory(config: &Path) -> PathBuf { config.join("todo") }

/// 返回待办数据文件 `<配置目录>/todo/tasks.json` 的路径。
pub fn file_path(config: &Path) -> PathBuf { directory(config).join("tasks.json") }

/// 当前时间的 epoch 毫秒。
fn now_ms() -> i64 { Local::now().timestamp_millis() }

/// 生成形如 `task-<unix_ms>-<seq>` 的单调唯一标识。
fn new_id(now: i64) -> String { format!("task-{now}-{}", NEXT_ID.fetch_add(1, Ordering::Relaxed)) }

/// 构造输入校验错误；说明为中文，技术值由调用方拼接保留原文。
fn invalid(message: impl Into<String>) -> io::Error { io::Error::new(io::ErrorKind::InvalidInput, message.into()) }

/// 构造目标不存在错误。
fn not_found(message: impl Into<String>) -> io::Error { io::Error::new(io::ErrorKind::NotFound, message.into()) }

/// 标题校验：去首尾空白后 1–120 字符，返回规整后的值。
fn checked_title(title: &str) -> io::Result<String>
{
    let trimmed = title.trim(); // 去首尾空白后的标题。
    let count = trimmed.chars().count(); // 按字符数计量，中文按 1 字符。
    if count == 0 || count > 120
    {
        return Err(invalid("标题必须在 1 到 120 字符之间"));
    }
    Ok(trimmed.to_string())
}

/// 正文校验：不超过 4000 字符，允许空串。
fn checked_content(content: &str) -> io::Result<String>
{
    if content.chars().count() > 4000
    {
        return Err(invalid("正文不能超过 4000 字符"));
    }
    Ok(content.to_string())
}

/// 单个标签校验：去首尾空白后 1–16 字符。
fn checked_tag(tag: &str) -> io::Result<String>
{
    let trimmed = tag.trim(); // 去首尾空白后的标签。
    let count = trimmed.chars().count(); // 标签字符数。
    if count == 0 || count > 16
    {
        return Err(invalid("标签必须在 1 到 16 字符之间"));
    }
    Ok(trimmed.to_string())
}

/// 任务或子任务标签列表校验：数量上限、无重复、且每项都必须存在于标签库。
fn checked_tags(tags: &[String], library: &[String], limit: usize) -> io::Result<Vec<String>>
{
    if tags.len() > limit
    {
        return Err(invalid(format!("标签最多 {limit} 项")));
    }
    let mut seen = HashSet::new(); // 本次列表内已出现的标签。
    let mut result = Vec::with_capacity(tags.len()); // 规整后的标签列表。
    for tag in tags
    {
        let value = checked_tag(tag)?;
        if !seen.insert(value.clone())
        {
            return Err(invalid(format!("标签重复：{value}")));
        }
        if !library.iter().any(|item| item == &value)
        {
            return Err(invalid(format!("标签不在标签库中：{value}")));
        }
        result.push(value);
    }
    Ok(result)
}

/// 全量校验：任何一项不满足即返回 Err；读取失败关闭，写入前拒绝落盘。
fn validate(file: &TodoFile) -> io::Result<()>
{
    if file.version != 1
    {
        return Err(invalid(format!("不支持的待办数据版本：{}", file.version)));
    }
    // 偏好范围：提醒提前量与收起行数是封闭集合。
    if file.prefs.default_remind_minutes > 10080
    {
        return Err(invalid("默认提醒提前量必须在 0 到 10080 分钟之间"));
    }
    if !matches!(file.prefs.collapsed_count, 3 | 5 | 10)
    {
        return Err(invalid("收起显示行数只能是 3、5 或 10"));
    }
    // 标签库：≤64 项，每项 1–16 字符，无重复。
    if file.tags.len() > 64
    {
        return Err(invalid("标签库最多 64 项"));
    }
    let mut library = HashSet::new(); // 已出现的标签库条目。
    for tag in &file.tags
    {
        let value = checked_tag(tag)?;
        if value != *tag || !library.insert(tag.clone())
        {
            return Err(invalid(format!("标签库条目无效或重复：{tag}")));
        }
    }
    // 任务表：≤500 项，id 全表唯一，字段与标签引用逐项校验。
    if file.tasks.len() > 500
    {
        return Err(invalid("任务最多 500 项"));
    }
    let mut task_ids = HashSet::new(); // 已出现的任务标识。
    for task in &file.tasks
    {
        if !task_ids.insert(task.id.clone())
        {
            return Err(invalid(format!("任务 id 重复：{}", task.id)));
        }
        checked_title(&task.title)?;
        checked_content(&task.content)?;
        checked_tags(&task.tags, &file.tags, 8)?;
        if task.subtasks.len() > 50
        {
            return Err(invalid(format!("子任务最多 50 项，任务={}", task.id)));
        }
        let mut subtask_ids = HashSet::new(); // 父任务内已出现的子任务标识。
        for subtask in &task.subtasks
        {
            if !subtask_ids.insert(subtask.id.clone())
            {
                return Err(invalid(format!("子任务 id 重复：{}，任务={}", subtask.id, task.id)));
            }
            checked_title(&subtask.title)?;
            checked_tags(&subtask.tags, &file.tags, 4)?;
        }
    }
    Ok(())
}

/// 读取 tasks.json：文件不存在视为首次创建的空数据集（不落盘）；内容非法返回 Err 并保留原文件。
fn load(config: &Path) -> io::Result<TodoFile>
{
    let path = file_path(config); // 当前待办数据文件。
    let bytes = match fs::read(&path)
    {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(TodoFile::default()),
        Err(error) => return Err(error),
    };
    let file: TodoFile = serde_json::from_slice(&bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("待办数据无效：{error}")))?;
    validate(&file)?; // 失败关闭：校验不过不返回数据，也不写回。
    Ok(file)
}

/// 落盘：先写同目录独占临时文件，再原子替换目标；失败清理临时文件，原文件保持完整。
fn save(config: &Path, file: &TodoFile) -> io::Result<()>
{
    use std::io::Write;
    let dir = directory(config); // 待办数据目录。
    fs::create_dir_all(&dir)?;
    let target = file_path(config); // 原子替换目标。
    let temporary = dir.join(format!("tasks.{}.tmp", crate::backend::infrastructure::tools::time::next_timeline_timestamp())); // 同卷独占临时文件。
    let bytes = serde_json::to_vec_pretty(file).map_err(io::Error::other)?; // 序列化后的完整数据。
    let mut handle = fs::OpenOptions::new().write(true).create_new(true).open(&temporary)?; // 失败不截断已有数据。
    let result = handle.write_all(&bytes).and_then(|()| handle.sync_all()); // 完整写入后才允许替换。
    drop(handle);
    let result = result.and_then(|()| crate::backend::platform::windows::replace_file_atomic(temporary.as_os_str(), target.as_os_str())); // 沿用既有原子替换。
    if result.is_err()
    {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// 读改写事务：持锁加载整份数据，变更并整体校验通过后才原子落盘。
fn with_store<R>(config: &Path, modify: impl FnOnce(&mut TodoFile) -> io::Result<R>) -> io::Result<R>
{
    let _guard = WRITE_LOCK.lock().unwrap_or_else(|error| error.into_inner()); // 前一次持锁 panic 不阻断服务。
    let mut file = load(config)?; // 校验失败的损坏文件在这里被拒绝，不会带着坏数据继续写。
    let result = modify(&mut file)?;
    validate(&file)?; // 变更后的整份数据仍须满足全部规则，否则不落盘。
    save(config, &file)?;
    Ok(result)
}

/// 读取当前待办快照；文件不存在时返回默认空集合且不落盘。
pub fn snapshot(config: &Path) -> io::Result<TodoSnapshot>
{
    let file = load(config)?; // 当前磁盘事实。
    Ok(TodoSnapshot { prefs: file.prefs, tags: file.tags, tasks: file.tasks })
}

/// 由输入生成子任务列表：id 缺省补后端序号，标题与标签逐项校验，父任务内 id 唯一。
fn build_subtasks(inputs: &[TodoSubtaskInput], library: &[String], default_severity: TodoSeverity, now: i64) -> io::Result<Vec<TodoSubtask>>
{
    let mut subtasks = Vec::with_capacity(inputs.len()); // 生成后的子任务列表。
    let mut ids = HashSet::new(); // 父任务内已分配的标识。
    for input in inputs
    {
        let id = input.id.clone().map(|id| id.trim().to_string()).filter(|id| !id.is_empty()).unwrap_or_else(|| new_id(now)); // 回填标识优先，缺省生成新 id。
        if !ids.insert(id.clone())
        {
            return Err(invalid(format!("子任务 id 重复：{id}")));
        }
        subtasks.push(TodoSubtask { id, title: checked_title(&input.title)?, severity: input.severity.unwrap_or(default_severity), tags: checked_tags(input.tags.as_deref().unwrap_or(&[]), library, 4)?, due_at: input.due_at, done: input.done.unwrap_or(false) });
    }
    Ok(subtasks)
}

/// 创建父任务：severity 缺省用偏好默认值，数量上限由整份校验兜底。
pub fn create(config: &Path, request: &TodoCreateRequest) -> io::Result<TodoTask>
{
    let now = now_ms(); // 本次创建使用的时间戳。
    with_store(config, |file| {
        let task = TodoTask { id: new_id(now), title: checked_title(&request.title)?, content: checked_content(request.content.as_deref().unwrap_or(""))?, severity: request.severity.unwrap_or(file.prefs.default_severity), tags: checked_tags(request.tags.as_deref().unwrap_or(&[]), &file.tags, 8)?, subtasks: build_subtasks(request.subtasks.as_deref().unwrap_or(&[]), &file.tags, file.prefs.default_severity, now)?, due_at: request.due_at, remind_at: request.remind_at, completed_at: None, created_at: now, updated_at: now }; // 通过全部输入校验的新任务。
        file.tasks.push(task.clone());
        Ok(task)
    })
}

/// 更新父任务：传入的字段才改，未传不改；时间字段传 null 清空；整体校验失败不写入。
pub fn update(config: &Path, request: &TodoUpdateRequest) -> io::Result<TodoTask>
{
    let now = now_ms(); // 本次更新写入的 updatedAt。
    with_store(config, |file| {
        let library = file.tags.clone(); // 先取出标签库，避免与任务的可变借用冲突。
        let default_severity = file.prefs.default_severity; // 子任务整体替换时的默认优先级。
        let task = file.tasks.iter_mut().find(|task| task.id == request.task_id).ok_or_else(|| not_found(format!("待办任务不存在，id={}", request.task_id)))?;
        if let Some(title) = &request.title
        {
            task.title = checked_title(title)?;
        }
        if let Some(content) = &request.content
        {
            task.content = checked_content(content)?;
        }
        if let Some(severity) = request.severity
        {
            task.severity = severity;
        }
        if let Some(tags) = &request.tags
        {
            task.tags = checked_tags(tags, &library, 8)?;
        }
        if let Some(subtasks) = &request.subtasks
        {
            task.subtasks = build_subtasks(subtasks, &library, default_severity, now)?; // 整体替换，回填 id 保留原标识。
        }
        if let Some(due_at) = request.due_at
        {
            task.due_at = due_at; // Some(None) 即清空。
        }
        if let Some(remind_at) = request.remind_at
        {
            task.remind_at = remind_at;
        }
        task.updated_at = now;
        Ok(task.clone())
    })
}

/// 删除父任务；目标不存在返回 Err。
pub fn remove(config: &Path, task_id: &str) -> io::Result<()>
{
    with_store(config, |file| {
        let before = file.tasks.len(); // 删除前的任务数。
        file.tasks.retain(|task| task.id != task_id);
        if file.tasks.len() == before
        {
            return Err(not_found(format!("待办任务不存在，id={task_id}")));
        }
        Ok(())
    })
}

/// 完成或取消完成父任务：完成写 completedAt = now，取消置 null；父子不联动。
pub fn set_completed(config: &Path, task_id: &str, completed: bool) -> io::Result<TodoTask>
{
    let now = now_ms(); // 完成时间或本次修改时间。
    with_store(config, |file| {
        let task = file.tasks.iter_mut().find(|task| task.id == task_id).ok_or_else(|| not_found(format!("待办任务不存在，id={task_id}")))?;
        task.completed_at = completed.then_some(now);
        task.updated_at = now;
        Ok(task.clone())
    })
}

/// 清除全部已完成父任务，返回移除数量；子任务不单独清除。
pub fn clear_completed(config: &Path) -> io::Result<usize>
{
    with_store(config, |file| {
        let before = file.tasks.len(); // 清除前的任务数。
        file.tasks.retain(|task| task.completed_at.is_none());
        Ok(before - file.tasks.len())
    })
}

/// 在父任务下追加一个子任务，返回更新后的父任务。
pub fn subtask_add(config: &Path, task_id: &str, input: &TodoSubtaskInput) -> io::Result<TodoTask>
{
    let now = now_ms(); // 新子任务的 id 时间戳与父任务 updatedAt。
    with_store(config, |file| {
        let library = file.tags.clone(); // 标签库快照。
        let default_severity = file.prefs.default_severity; // 缺省优先级。
        let task = file.tasks.iter_mut().find(|task| task.id == task_id).ok_or_else(|| not_found(format!("待办任务不存在，id={task_id}")))?;
        let mut subtask = build_subtasks(std::slice::from_ref(input), &library, default_severity, now)?; // 复用同一套子任务校验。
        task.subtasks.append(&mut subtask);
        task.updated_at = now;
        Ok(task.clone())
    })
}

/// 更新一个子任务：传入的字段才改，dueAt 传 null 清空；返回更新后的父任务。
pub fn subtask_update(config: &Path, request: &TodoSubtaskUpdateRequest) -> io::Result<TodoTask>
{
    let now = now_ms(); // 本次更新写入的父任务 updatedAt。
    with_store(config, |file| {
        let library = file.tags.clone(); // 标签库快照。
        let task = file.tasks.iter_mut().find(|task| task.id == request.task_id).ok_or_else(|| not_found(format!("待办任务不存在，id={}", request.task_id)))?;
        let subtask = task.subtasks.iter_mut().find(|subtask| subtask.id == request.subtask_id).ok_or_else(|| not_found(format!("子任务不存在，id={}", request.subtask_id)))?;
        if let Some(title) = &request.title
        {
            subtask.title = checked_title(title)?;
        }
        if let Some(severity) = request.severity
        {
            subtask.severity = severity;
        }
        if let Some(tags) = &request.tags
        {
            subtask.tags = checked_tags(tags, &library, 4)?;
        }
        if let Some(due_at) = request.due_at
        {
            subtask.due_at = due_at; // Some(None) 即清空。
        }
        task.updated_at = now;
        Ok(task.clone())
    })
}

/// 删除一个子任务，返回更新后的父任务。
pub fn subtask_remove(config: &Path, task_id: &str, subtask_id: &str) -> io::Result<TodoTask>
{
    let now = now_ms(); // 本次修改写入的父任务 updatedAt。
    with_store(config, |file| {
        let task = file.tasks.iter_mut().find(|task| task.id == task_id).ok_or_else(|| not_found(format!("待办任务不存在，id={task_id}")))?;
        let before = task.subtasks.len(); // 删除前的子任务数。
        task.subtasks.retain(|subtask| subtask.id != subtask_id);
        if task.subtasks.len() == before
        {
            return Err(not_found(format!("子任务不存在，id={subtask_id}")));
        }
        task.updated_at = now;
        Ok(task.clone())
    })
}

/// 切换子任务完成态，返回更新后的父任务；父任务完成态不联动。
pub fn subtask_toggle(config: &Path, task_id: &str, subtask_id: &str, done: bool) -> io::Result<TodoTask>
{
    let now = now_ms(); // 本次修改写入的父任务 updatedAt。
    with_store(config, |file| {
        let task = file.tasks.iter_mut().find(|task| task.id == task_id).ok_or_else(|| not_found(format!("待办任务不存在，id={task_id}")))?;
        let subtask = task.subtasks.iter_mut().find(|subtask| subtask.id == subtask_id).ok_or_else(|| not_found(format!("子任务不存在，id={subtask_id}")))?;
        subtask.done = done;
        task.updated_at = now;
        Ok(task.clone())
    })
}

/// 读取标签库；文件不存在时返回空列表且不落盘。
pub fn tag_list(config: &Path) -> io::Result<Vec<String>> { Ok(load(config)?.tags) }

/// 追加一个标签：去首尾空白后 1–16 字符，重复即拒绝；返回更新后的标签库。
pub fn tag_add(config: &Path, tag: &str) -> io::Result<Vec<String>>
{
    let value = checked_tag(tag)?; // 规整后的标签。
    with_store(config, |file| {
        if file.tags.iter().any(|item| *item == value)
        {
            return Err(invalid(format!("标签已存在：{value}")));
        }
        file.tags.push(value.clone());
        Ok(file.tags.clone())
    })
}

/// 删除一个标签，并同时移除父任务与子任务上的全部引用；返回更新后的标签库。
pub fn tag_remove(config: &Path, tag: &str) -> io::Result<Vec<String>>
{
    with_store(config, |file| {
        let before = file.tags.len(); // 删除前的标签库大小。
        file.tags.retain(|item| item != tag);
        if file.tags.len() == before
        {
            return Err(not_found(format!("标签不存在：{tag}")));
        }
        // 联动清理引用，保证删除后的整份数据仍能通过校验。
        for task in &mut file.tasks
        {
            task.tags.retain(|item| item != tag);
            for subtask in &mut task.subtasks
            {
                subtask.tags.retain(|item| item != tag);
            }
        }
        Ok(file.tags.clone())
    })
}

/// 读取待办偏好；文件不存在时返回默认值且不落盘。
pub fn prefs_get(config: &Path) -> io::Result<TodoPrefs> { Ok(load(config)?.prefs) }

/// 部分更新待办偏好：缺席字段保持原值，越界值由整份校验拒绝；返回更新后的偏好。
pub fn prefs_set(config: &Path, patch: &TodoPrefsPatch) -> io::Result<TodoPrefs>
{
    with_store(config, |file| {
        if let Some(minutes) = patch.default_remind_minutes
        {
            file.prefs.default_remind_minutes = minutes;
        }
        if let Some(severity) = patch.default_severity
        {
            file.prefs.default_severity = severity;
        }
        if let Some(count) = patch.collapsed_count
        {
            file.prefs.collapsed_count = count;
        }
        Ok(file.prefs)
    })
}

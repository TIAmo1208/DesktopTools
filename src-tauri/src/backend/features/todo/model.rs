//! 待办纯模型：排序、筛选、提醒集合、下一次变化时刻与行投影。
//! 全部函数只吃内存结构与 `now: i64`，不碰文件系统与 AppHandle，可独立单测。

use super::{TodoSeverity, TodoSubtask, TodoTask};
use chrono::{Local, NaiveTime, TimeZone};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;

#[cfg(test)]
#[path = "model.test.rs"]
mod tests;

/// 列表筛选口径：completed 只看 completedAt，其余三种只看未完成任务。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TodoFilter
{
    All,
    Today,
    Overdue,
    Completed,
}

impl TodoFilter
{
    /// 从稳定键解析；未知键回落「全部」，不把拼错的值当成筛选。
    pub fn parse(value: &str) -> Self
    {
        match value
        {
            "today" => Self::Today,
            "overdue" => Self::Overdue,
            "completed" => Self::Completed,
            _ => Self::All,
        }
    }

    /// 稳定键：菜单 id 与组件 state 共用同一组字符串。
    pub fn key(self) -> &'static str
    {
        match self
        {
            Self::All => "all",
            Self::Today => "today",
            Self::Overdue => "overdue",
            Self::Completed => "completed",
        }
    }
}

/// 提醒原因；紧急度顺序 overdue > due > reminder > high。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TodoReminderReason
{
    Overdue,
    Due,
    Reminder,
    High,
}

/// 单条提醒：同一父任务最多一条，子任务不单独出条。
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TodoReminder
{
    pub task_id: String,            // 命中的父任务标识。
    pub reason: TodoReminderReason, // 取最紧急的一个原因。
}

/// 行状态：已算好的展示口径，绘制层只读不改。
#[derive(Clone, Debug, PartialEq)]
pub enum TodoStatus
{
    Overdue
    {
        minutes: i64,
    }, // 已逾期分钟数。
    DueToday
    {
        hhmm: String,
    }, // 今天稍后到期，时刻文本。
    Reminder
    {
        hhmm: String,
    }, // 提醒已触发，提醒时刻文本。
    Pending, // 无时间状态。
    Completed
    {
        hhmm: String,
    }, // 已完成；子任务无完成时刻，为空串。
}

/// 列表行：已按合同排好序、已算好状态文案与进度，绘制层只读不改。
#[derive(Clone, Debug, PartialEq)]
pub struct TodoRow
{
    pub task_id: String,                  // 所属父任务标识。
    pub subtask_id: Option<String>,       // 子任务行的标识，父行为 None。
    pub depth: u8,                        // 0 父任务，1 子任务。
    pub title: String,                    // 行标题。
    pub severity: TodoSeverity,           // 行优先级。
    pub tags: Vec<String>,                // 已按显示上限截断的标签。
    pub overflow_tags: usize,             // 被截断的标签数。
    pub done: bool,                       // 父任务看 completedAt，子任务看 done。
    pub status: TodoStatus,               // 已算好的状态。
    pub due_label: Option<String>,        // 到期时间文案，如 "18:00" / "明天 09:00"。
    pub progress: Option<(usize, usize)>, // 父任务的 (已完成子任务数, 子任务总数)；无子任务为 None。
}

/// 毫秒转本地时刻对象；无效时间回退当前时刻。
fn local_datetime(ms: i64) -> chrono::DateTime<Local> { Local.timestamp_millis_opt(ms).earliest().unwrap_or_else(|| Local::now()) }

/// 毫秒格式化为本地 "HH:MM" 文本。
fn hhmm(ms: i64) -> String { local_datetime(ms).format("%H:%M").to_string() }

/// 本地次日零点毫秒；DST 缺失时退回 now + 24h。
pub fn next_local_midnight(now: i64) -> i64
{
    let next_day = local_datetime(now).date_naive().succ_opt().unwrap_or_else(|| local_datetime(now).date_naive()); // 次日日期。
    Local.from_local_datetime(&next_day.and_time(NaiveTime::MIN)).earliest().map(|dt| dt.timestamp_millis()).unwrap_or(now + 86_400_000)
}

/// now 所在本地日历日的 [零点, 次日零点) 毫秒边界。
fn local_day_bounds(now: i64) -> (i64, i64)
{
    let today = local_datetime(now).date_naive(); // 本地今天日期。
    let start = Local.from_local_datetime(&today.and_time(NaiveTime::MIN)).earliest().map(|dt| dt.timestamp_millis()).unwrap_or(now); // 今天零点。
    (start, next_local_midnight(now))
}

/// 逾期口径：父任务或其任一未完成子任务的 dueAt < now；已完成父任务不算。
pub fn is_overdue(task: &TodoTask, now: i64) -> bool { task.completed_at.is_none() && (task.due_at.is_some_and(|due| due < now) || task.subtasks.iter().any(|subtask| !subtask.done && subtask.due_at.is_some_and(|due| due < now))) }

/// 今天口径：父任务或其任一未完成子任务的 dueAt 落在本地日历日内；不等于「有到期时间」。
pub fn is_today(task: &TodoTask, now: i64) -> bool
{
    let (start, end) = local_day_bounds(now); // 本地今天边界。
    let within = |due: Option<i64>| due.is_some_and(|due| due >= start && due < end); // 单日命中判断。
    within(task.due_at) || task.subtasks.iter().any(|subtask| !subtask.done && within(subtask.due_at))
}

/// 筛选口径：all 全量；completed 只看 completedAt；today/overdue 只看未完成任务。
pub fn in_filter(task: &TodoTask, filter: TodoFilter, now: i64) -> bool
{
    match filter
    {
        TodoFilter::All => true,
        TodoFilter::Completed => task.completed_at.is_some(),
        TodoFilter::Today => task.completed_at.is_none() && is_today(task, now),
        TodoFilter::Overdue => is_overdue(task, now), // is_overdue 内部已排除已完成任务。
    }
}

/// dueAt 升序比较，null 排最后。
fn due_order(a: Option<i64>, b: Option<i64>) -> Ordering { a.map_or(Ordering::Greater, |a| b.map_or(Ordering::Less, |b| a.cmp(&b))) }

/// 父任务排序：未完成在前（逾期优先 → severity 高在前 → dueAt 升序 null 最后），已完成按 completedAt 降序。
pub fn compare_tasks(a: &TodoTask, b: &TodoTask, now: i64) -> Ordering
{
    a.completed_at
        .is_some()
        .cmp(&b.completed_at.is_some()) // 未完成组整体在前。
        .then_with(|| b.completed_at.cmp(&a.completed_at)) // 已完成组按完成时间降序。
        .then_with(|| is_overdue(b, now).cmp(&is_overdue(a, now))) // 逾期优先。
        .then_with(|| a.severity.cmp(&b.severity)) // 声明顺序 High<Medium<Low，升序即高优先级在前。
        .then_with(|| due_order(a.due_at, b.due_at))
}

/// 子任务排序：severity 高在前 → dueAt 升序 null 最后；已完成子任务仍显示，不参与分组。
pub fn compare_subtasks(a: &TodoSubtask, b: &TodoSubtask) -> Ordering { a.severity.cmp(&b.severity).then_with(|| due_order(a.due_at, b.due_at)) }

/// 筛选并排序父任务，同时把每个父任务内的子任务列表排好序。
pub fn sorted(tasks: &[TodoTask], filter: TodoFilter, now: i64) -> Vec<TodoTask>
{
    let mut result: Vec<TodoTask> = tasks.iter().filter(|task| in_filter(task, filter, now)).cloned().collect(); // 命中筛选的副本。
    for task in &mut result
    {
        task.subtasks.sort_by(compare_subtasks);
    }
    result.sort_by(|a, b| compare_tasks(a, b, now));
    result
}

/// 提醒集合（浮岛与胶囊计数共用）：未完成父任务命中任一条件出一条，reason 取最紧急者。
pub fn reminders(tasks: &[TodoTask], now: i64) -> Vec<TodoReminder>
{
    tasks
        .iter()
        .filter(|task| task.completed_at.is_none())
        .filter_map(|task| {
            // 父任务与未完成子任务的全部到期时间。
            let dues: Vec<Option<i64>> = std::iter::once(task.due_at).chain(task.subtasks.iter().filter(|subtask| !subtask.done).map(|subtask| subtask.due_at)).collect();
            let overdue = dues.iter().flatten().any(|due| *due < now); // 已有到期时间落在过去。
            let due = !overdue && dues.iter().flatten().any(|due| *due <= now); // 恰好到达到期时刻。
            let reminder = task.remind_at.is_some_and(|remind| remind <= now); // 提醒已触发。
            let high = task.severity == TodoSeverity::High || task.subtasks.iter().any(|subtask| !subtask.done && subtask.severity == TodoSeverity::High); // 高优先级命中。
            let reason = if overdue
            {
                TodoReminderReason::Overdue
            }
            else if due
            {
                TodoReminderReason::Due
            }
            else if reminder
            {
                TodoReminderReason::Reminder
            }
            else if high
            {
                TodoReminderReason::High
            }
            else
            {
                return None;
            };
            Some(TodoReminder { task_id: task.id.clone(), reason })
        })
        .collect()
}

/// 下一次变化时刻：未完成任务的 dueAt、remindAt 与本地次日零点里大于 now 的最小值；无任务时也返回次日零点。
pub fn next_boundary(tasks: &[TodoTask], now: i64) -> Option<i64>
{
    let midnight = next_local_midnight(now); // 兜底的次日零点。
    tasks.iter().filter(|task| task.completed_at.is_none()).flat_map(|task| task.due_at.into_iter().chain(task.remind_at).chain(task.subtasks.iter().filter(|subtask| !subtask.done).flat_map(|subtask| subtask.due_at))).filter(|due| *due > now).min().map(|earliest| earliest.min(midnight)).or(Some(midnight))
}

/// 到期时间文案：今天只显示时刻，明天加「明天」前缀，更远带月日。
fn due_label(due: i64, day_start: i64, day_end: i64) -> String
{
    if due >= day_start && due < day_end
    {
        return hhmm(due);
    }
    if due >= day_end && due < next_local_midnight(day_end)
    {
        return format!("明天 {}", hhmm(due));
    }
    local_datetime(due).format("%m-%d %H:%M").to_string()
}

/// 标签按显示上限截断，返回 (保留列表, 截断数)。
fn clipped_tags(tags: &[String], limit: usize) -> (Vec<String>, usize) { (tags.iter().take(limit).cloned().collect(), tags.len().saturating_sub(limit)) }

/// 父任务或子任务列表中最早的逾期 dueAt，用于逾期分钟数。
fn earliest_overdue_due(task: &TodoTask, now: i64) -> Option<i64> { std::iter::once(task.due_at).chain(task.subtasks.iter().filter(|subtask| !subtask.done).map(|subtask| subtask.due_at)).flatten().filter(|due| *due < now).min() }

/// now 之后、今天之内最早的 dueAt，用于 DueToday 时刻。
fn earliest_due_today(task: &TodoTask, now: i64, day_end: i64) -> Option<i64> { std::iter::once(task.due_at).chain(task.subtasks.iter().filter(|subtask| !subtask.done).map(|subtask| subtask.due_at)).flatten().filter(|due| *due >= now && *due < day_end).min() }

/// 行投影：已筛选排序的行，父行 depth 0、子行 depth 1，状态文案与进度全部算好。
pub fn rows(tasks: &[TodoTask], filter: TodoFilter, now: i64) -> Vec<TodoRow>
{
    let (day_start, day_end) = local_day_bounds(now); // 本地今天边界。
    sorted(tasks, filter, now)
        .iter()
        .flat_map(|task| {
            // 父任务行：状态优先级 Completed > Overdue > DueToday > Reminder > Pending。
            let (tags, overflow_tags) = clipped_tags(&task.tags, 8);
            let done = task.completed_at.is_some();
            let status = if let Some(completed_at) = task.completed_at
            {
                TodoStatus::Completed { hhmm: hhmm(completed_at) }
            }
            else if let Some(due) = earliest_overdue_due(task, now)
            {
                TodoStatus::Overdue { minutes: ((now - due) / 60_000).max(0) }
            }
            else if let Some(due) = earliest_due_today(task, now, day_end)
            {
                TodoStatus::DueToday { hhmm: hhmm(due) }
            }
            else if task.remind_at.is_some_and(|remind| remind <= now)
            {
                TodoStatus::Reminder { hhmm: hhmm(task.remind_at.unwrap_or(now)) }
            }
            else
            {
                TodoStatus::Pending
            };
            let progress = (!task.subtasks.is_empty()).then(|| (task.subtasks.iter().filter(|subtask| subtask.done).count(), task.subtasks.len())); // 无子任务不显示进度。
            let mut result = vec![TodoRow { task_id: task.id.clone(), subtask_id: None, depth: 0, title: task.title.clone(), severity: task.severity, tags, overflow_tags, done, status, due_label: task.due_at.map(|due| due_label(due, day_start, day_end)), progress }];
            // 子任务行：无 remindAt，完成态没有时刻文本。
            for subtask in &task.subtasks
            {
                let (tags, overflow_tags) = clipped_tags(&subtask.tags, 4);
                let status = if subtask.done
                {
                    TodoStatus::Completed { hhmm: String::new() }
                }
                else if subtask.due_at.is_some_and(|due| due < now)
                {
                    TodoStatus::Overdue { minutes: ((now - subtask.due_at.unwrap_or(now)) / 60_000).max(0) }
                }
                else if subtask.due_at.is_some_and(|due| due >= now && due < day_end)
                {
                    TodoStatus::DueToday { hhmm: hhmm(subtask.due_at.unwrap_or(now)) }
                }
                else
                {
                    TodoStatus::Pending
                };
                result.push(TodoRow { task_id: task.id.clone(), subtask_id: Some(subtask.id.clone()), depth: 1, title: subtask.title.clone(), severity: subtask.severity, tags, overflow_tags, done: subtask.done, status, due_label: subtask.due_at.map(|due| due_label(due, day_start, day_end)), progress: None });
            }
            result
        })
        .collect()
}

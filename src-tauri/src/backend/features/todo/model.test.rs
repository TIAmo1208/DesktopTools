//! model.rs 单测：覆盖实现合同 §3 的排序、筛选、提醒集合、next_boundary 与 rows() 行投影。

use super::*;
use chrono::{Local, TimeZone};

/// 相对本地日期的时刻毫秒：offset 0 = 今天，1 = 明天。
fn at(offset_days: i64, hour: u32, minute: u32) -> i64
{
    let date = Local::now().date_naive() + chrono::Duration::days(offset_days); // 目标本地日期。
    Local.from_local_datetime(&date.and_hms_opt(hour, minute, 0).unwrap()).earliest().unwrap().timestamp_millis()
}

/// 构造父任务：默认 medium 优先级、无时间、未完成。
fn task(id: &str) -> TodoTask { TodoTask { id: id.to_string(), title: id.to_string(), content: String::new(), severity: TodoSeverity::Medium, tags: Vec::new(), subtasks: Vec::new(), due_at: None, remind_at: None, completed_at: None, created_at: 0, updated_at: 0 } }

/// 构造子任务：默认 medium 优先级、无到期、未完成。
fn sub(id: &str) -> TodoSubtask { TodoSubtask { id: id.to_string(), title: id.to_string(), severity: TodoSeverity::Medium, tags: Vec::new(), due_at: None, done: false } }

/// 取 id 列表，便于断言顺序。
fn ids(tasks: &[TodoTask]) -> Vec<&str> { tasks.iter().map(|task| task.id.as_str()).collect() }

/// 父任务排序：逾期优先 → severity 降序 → dueAt 升序 null 最后；已完成组按 completedAt 降序排在最后。
#[test]
fn parent_sorting_overdue_first_then_severity_then_due_completed_last()
{
    let now = at(0, 12, 0); // 今天中午。
    let mut overdue_high = task("overdue-high"); // 逾期 + 高优先级。
    overdue_high.due_at = Some(at(0, 9, 0));
    overdue_high.severity = TodoSeverity::High;
    let mut overdue_low = task("overdue-low"); // 逾期 + 低优先级，到期更早。
    overdue_low.due_at = Some(at(0, 8, 0));
    overdue_low.severity = TodoSeverity::Low;
    let mut future_high = task("future-high"); // 未逾期 + 高优先级。
    future_high.due_at = Some(at(1, 9, 0));
    future_high.severity = TodoSeverity::High;
    let mut future_medium_due = task("future-medium-due"); // 未逾期 + 中优先级 + 今天稍后到期。
    future_medium_due.due_at = Some(at(0, 18, 0));
    let future_medium_open = task("future-medium-open"); // 未逾期 + 中优先级 + 无到期（null 最后）。
    let mut done_early = task("done-early"); // 已完成，完成时间较早。
    done_early.completed_at = Some(at(0, 10, 0));
    let mut done_late = task("done-late"); // 已完成，完成时间较晚。
    done_late.completed_at = Some(at(0, 11, 0));
    let mut all = vec![done_early, future_medium_open, overdue_low, done_late, future_medium_due, future_high, overdue_high];
    all.sort_by(|a, b| compare_tasks(a, b, now));
    assert_eq!(ids(&all), ["overdue-high", "overdue-low", "future-high", "future-medium-due", "future-medium-open", "done-late", "done-early"], "逾期组按 severity，未完成组 null due 最后，已完成按 completedAt 降序");
}

/// 子任务排序：severity 降序 → dueAt 升序 null 最后；已完成子任务仍显示且不单独分组。
#[test]
fn subtask_sorting_keeps_completed_visible()
{
    let mut high_open = sub("high-open"); // 高优先级无到期。
    high_open.severity = TodoSeverity::High;
    let mut high_done = sub("high-done"); // 高优先级已完成，到期最晚。
    high_done.severity = TodoSeverity::High;
    high_done.due_at = Some(at(2, 9, 0));
    high_done.done = true;
    let mut low_due = sub("low-due"); // 低优先级但到期最早。
    low_due.severity = TodoSeverity::Low;
    low_due.due_at = Some(at(0, 8, 0));
    let mut medium_due = sub("medium-due"); // 中优先级明天到期。
    medium_due.due_at = Some(at(1, 9, 0));
    let mut all = vec![low_due, medium_due, high_done, high_open];
    all.sort_by(compare_subtasks);
    assert_eq!(all.iter().map(|subtask| subtask.id.as_str()).collect::<Vec<_>>(), ["high-done", "high-open", "medium-due", "low-due"], "severity 降序、同 severity 内 due 升序 null 最后");
    assert!(all.iter().any(|subtask| subtask.done), "已完成子任务仍在列表里");
}

/// 四种筛选口径：completed 只看 completedAt，today/overdue 只看未完成，today 含当天已逾期。
#[test]
fn filters_all_today_overdue_completed()
{
    let now = at(0, 12, 0); // 今天中午。
    let mut due_later_today = task("due-later"); // 今天稍后到期。
    due_later_today.due_at = Some(at(0, 18, 0));
    let mut due_this_morning = task("due-morning"); // 今天已逾期。
    due_this_morning.due_at = Some(at(0, 9, 0));
    let mut due_tomorrow = task("due-tomorrow"); // 明天到期。
    due_tomorrow.due_at = Some(at(1, 9, 0));
    let mut sub_today = task("sub-today"); // 自身无到期，未完成子任务今天到期。
    let mut pending_sub = sub("s1");
    pending_sub.due_at = Some(at(0, 15, 0));
    sub_today.subtasks.push(pending_sub);
    let mut completed = task("completed"); // 已完成，即使 dueAt 在今天也不进 today/overdue。
    completed.completed_at = Some(at(0, 10, 0));
    completed.due_at = Some(at(0, 9, 0));
    let all = vec![due_later_today, due_this_morning, due_tomorrow, sub_today, completed];
    assert_eq!(ids(&sorted(&all, TodoFilter::All, now)), ["due-morning", "due-later", "due-tomorrow", "sub-today", "completed"], "all 含已完成；父任务无 due 时排 null 最后");
    assert_eq!(ids(&sorted(&all, TodoFilter::Today, now)), ["due-morning", "due-later", "sub-today"], "today 命中当天到期（含已逾期）与子任务今天到期");
    assert_eq!(ids(&sorted(&all, TodoFilter::Overdue, now)), ["due-morning"], "overdue 只看未完成且已过期");
    assert_eq!(ids(&sorted(&all, TodoFilter::Completed, now)), ["completed"], "completed 只看 completedAt");
}

/// 提醒集合：四种 reason、同一父任务只出一条且取最紧急者，子任务不单独出条，已完成不参与。
#[test]
fn reminders_reasons_priority_and_dedupe()
{
    let now = at(0, 12, 0); // 今天中午。
    let mut everything = task("overdue-wins"); // high + 提醒已触发 + 已逾期：只出一条 overdue。
    everything.severity = TodoSeverity::High;
    everything.remind_at = Some(at(0, 11, 0));
    everything.due_at = Some(at(0, 10, 0));
    let mut only_reminder = task("reminder"); // 仅提醒已触发。
    only_reminder.remind_at = Some(at(0, 11, 30));
    let mut only_high = task("high"); // 仅高优先级。
    only_high.severity = TodoSeverity::High;
    let mut due_exactly_now = task("due"); // dueAt 恰好等于 now：due 而非 overdue。
    due_exactly_now.due_at = Some(now);
    let mut sub_high = task("sub-high"); // 未完成子任务 high 触发父任务出条。
    let mut high_sub = sub("s-high");
    high_sub.severity = TodoSeverity::High;
    sub_high.subtasks.push(high_sub);
    let mut sub_overdue = task("sub-overdue"); // 未完成子任务已逾期。
    let mut late_sub = sub("s-late");
    late_sub.due_at = Some(at(0, 9, 0));
    sub_overdue.subtasks.push(late_sub);
    let mut done_sub = task("done-sub"); // 已完成子任务的 high 不触发。
    let mut done_high = sub("s-done");
    done_high.severity = TodoSeverity::High;
    done_high.done = true;
    done_sub.subtasks.push(done_high);
    let mut completed = task("completed"); // 已完成父任务即使逾期也不出条。
    completed.completed_at = Some(at(0, 11, 0));
    completed.due_at = Some(at(0, 10, 0));
    let all = vec![everything, only_reminder, only_high, due_exactly_now, sub_high, sub_overdue, done_sub, completed];
    let reminders = reminders(&all, now);
    assert_eq!(reminders, vec![TodoReminder { task_id: "overdue-wins".into(), reason: TodoReminderReason::Overdue }, TodoReminder { task_id: "reminder".into(), reason: TodoReminderReason::Reminder }, TodoReminder { task_id: "high".into(), reason: TodoReminderReason::High }, TodoReminder { task_id: "due".into(), reason: TodoReminderReason::Due }, TodoReminder { task_id: "sub-high".into(), reason: TodoReminderReason::High }, TodoReminder { task_id: "sub-overdue".into(), reason: TodoReminderReason::Overdue },], "同一父任务只出一条、reason 取最紧急者，子任务不单独出条，已完成与仅含 done 子任务的不出条");
    assert_eq!(reminders.iter().filter(|item| item.task_id == "overdue-wins").count(), 1, "同一父任务去重");
}

/// next_boundary：取未完成任务的 dueAt/remindAt 与本地次日零点中大于 now 的最小值。
#[test]
fn next_boundary_picks_smallest_future_instant()
{
    let now = at(0, 12, 0); // 今天中午。
    let midnight = at(1, 0, 0); // 本地次日零点。
    assert_eq!(next_boundary(&[], now), Some(midnight), "无任务时兜底次日零点");
    let mut due_evening = task("due-evening"); // 今天 18:00 到期。
    due_evening.due_at = Some(at(0, 18, 0));
    assert_eq!(next_boundary(&[due_evening], now), Some(at(0, 18, 0)));
    let mut past_only = task("past"); // 只有过去时间：忽略，仍返回零点。
    past_only.due_at = Some(at(0, 9, 0));
    past_only.remind_at = Some(at(0, 8, 0));
    assert_eq!(next_boundary(&[past_only], now), Some(midnight), "过去时间不参与");
    let mut remind_sooner = task("remind"); // 提醒早于到期。
    remind_sooner.due_at = Some(at(0, 18, 0));
    remind_sooner.remind_at = Some(at(0, 15, 0));
    assert_eq!(next_boundary(&[remind_sooner], now), Some(at(0, 15, 0)), "remindAt 参与取最小");
    let mut completed = task("completed"); // 已完成任务的时间不参与。
    completed.completed_at = Some(at(0, 11, 0));
    completed.due_at = Some(at(0, 13, 0));
    assert_eq!(next_boundary(&[completed], now), Some(midnight));
    let mut far_future = task("far"); // 远期到期仍被零点截断。
    far_future.due_at = Some(at(5, 9, 0));
    assert_eq!(next_boundary(&[far_future], now), Some(midnight), "次日零点封顶");
    let mut sub_due = task("sub"); // 未完成子任务的 dueAt 参与。
    let mut pending_sub = sub("s1");
    pending_sub.due_at = Some(at(0, 14, 0));
    sub_due.subtasks.push(pending_sub);
    assert_eq!(next_boundary(&[sub_due.clone()], now), Some(at(0, 14, 0)));
    sub_due.subtasks[0].done = true;
    assert_eq!(next_boundary(&[sub_due], now), Some(midnight), "已完成子任务的时间不参与");
}

/// rows()：状态文案、逾期分钟、进度、due 文案、标签截断，已完成项仍在 All 列表中。
#[test]
fn rows_projection_status_progress_and_labels()
{
    let now = at(0, 12, 0); // 今天中午。
    let mut overdue = task("overdue"); // 逾期 3 小时。
    overdue.due_at = Some(at(0, 9, 0));
    let mut due_today = task("due-today"); // 今天 18:00 到期。
    due_today.due_at = Some(at(0, 18, 0));
    let mut due_tomorrow = task("due-tomorrow"); // 明天 09:00 到期。
    due_tomorrow.due_at = Some(at(1, 9, 0));
    let mut reminded = task("reminded"); // 提醒 11:00 已触发，无到期。
    reminded.remind_at = Some(at(0, 11, 0));
    let mut completed = task("completed"); // 10:30 完成。
    completed.completed_at = Some(at(0, 10, 30));
    let mut parent = task("parent"); // 三个子任务两个完成，未完成子任务已逾期。
    parent.tags = (0..9).map(|index| format!("t{index}")).collect(); // 超过父行 8 项显示上限。
    let mut done_sub = sub("s-done");
    done_sub.done = true;
    let mut done_sub2 = sub("s-done2");
    done_sub2.done = true;
    let mut open_sub = sub("s-open");
    open_sub.due_at = Some(at(0, 9, 30)); // 子任务逾期使父行状态为 Overdue。
    parent.subtasks = vec![done_sub, done_sub2, open_sub];
    let all = vec![overdue, due_today, due_tomorrow, reminded, completed.clone(), parent];
    let projected = rows(&all, TodoFilter::All, now); // 行投影结果。
    let row = |id: &str| projected.iter().find(|row| row.task_id == id && row.depth == 0).unwrap_or_else(|| panic!("缺少父行 {id}")).clone();
    assert_eq!(row("overdue").status, TodoStatus::Overdue { minutes: 180 }, "逾期分钟数按 (now - due) 计算");
    assert_eq!(row("overdue").due_label.as_deref(), Some("09:00"), "今天只显示时刻");
    assert_eq!(row("due-today").status, TodoStatus::DueToday { hhmm: "18:00".into() });
    assert_eq!(row("due-today").due_label.as_deref(), Some("18:00"));
    assert_eq!(row("due-today").progress, None, "无子任务不显示进度");
    assert_eq!(row("due-tomorrow").status, TodoStatus::Pending, "明天到期不是 DueToday");
    assert_eq!(row("due-tomorrow").due_label.as_deref(), Some("明天 09:00"), "明天加前缀");
    assert_eq!(row("reminded").status, TodoStatus::Reminder { hhmm: "11:00".into() });
    assert_eq!(row("completed").status, TodoStatus::Completed { hhmm: "10:30".into() });
    assert_eq!(row("completed").done, true);
    assert!(projected.iter().any(|row| row.task_id == "completed"), "已完成项仍在 All 列表里");
    let parent_row = row("parent");
    assert_eq!(parent_row.progress, Some((2, 3)), "进度为 (已完成子任务数, 总数)");
    assert!(matches!(parent_row.status, TodoStatus::Overdue { minutes } if minutes == 150), "子任务逾期使父行 Overdue");
    assert_eq!(parent_row.tags.len(), 8, "父行标签按 8 项截断");
    assert_eq!(parent_row.overflow_tags, 1);
    let sub_rows: Vec<&TodoRow> = projected.iter().filter(|row| row.task_id == "parent" && row.depth == 1).collect();
    assert_eq!(sub_rows.len(), 3, "已完成子任务仍显示");
    assert_eq!(sub_rows[0].subtask_id.as_deref(), Some("s-open"), "子行按 severity/due 排序，有 due 的在前");
    assert!(matches!(sub_rows[0].status, TodoStatus::Overdue { minutes } if minutes == 150));
    let done_row = sub_rows.iter().find(|row| row.subtask_id.as_deref() == Some("s-done")).unwrap();
    assert_eq!(done_row.status, TodoStatus::Completed { hhmm: String::new() }, "子任务无完成时刻，hhmm 为空串");
    assert_eq!(done_row.done, true);
    assert!(sub_rows.iter().all(|row| row.progress.is_none()), "子行不带进度");
    // Completed 筛选下已完成的父任务照常出行。
    let completed_rows = rows(&[completed], TodoFilter::Completed, now);
    assert_eq!(completed_rows.len(), 1);
    assert_eq!(completed_rows[0].status, TodoStatus::Completed { hhmm: "10:30".into() });
}

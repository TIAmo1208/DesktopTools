//! mod.rs 单测：校验失败关闭、首次创建不落盘、原子写、标签删除联动清理与 update 的 null/缺席语义。

use super::*;

/// 每个测试独占的临时配置目录。
fn temp_config(tag: &str) -> PathBuf
{
    let root = std::env::temp_dir().join(format!("todo-{tag}-{}-{}", std::process::id(), crate::backend::infrastructure::tools::time::next_timeline_timestamp())); // 独占目录避免并行测试互踩。
    fs::create_dir_all(&root).unwrap();
    root
}

/// 新建任务的最小请求：只带标题。
fn create_request(title: &str) -> TodoCreateRequest { TodoCreateRequest { title: title.to_string(), ..Default::default() } }

/// 首次读取返回默认空集合且不落盘，第一次写入才创建文件。
#[test]
fn first_read_returns_defaults_without_touching_disk()
{
    let config = temp_config("first-read"); // 空配置目录。
    let data = snapshot(&config).unwrap(); // 首次读取结果。
    assert_eq!(data, TodoSnapshot { prefs: TodoPrefs::default(), tags: Vec::new(), tasks: Vec::new() });
    assert_eq!(data.prefs, TodoPrefs { default_remind_minutes: 60, default_severity: TodoSeverity::Medium, collapsed_count: 3 }, "默认偏好与合同一致");
    assert!(!file_path(&config).exists(), "读取不得创建 tasks.json");
    assert_eq!(prefs_get(&config).unwrap(), TodoPrefs::default());
    assert!(tag_list(&config).unwrap().is_empty());
    // 第一次写入后文件才出现，且 version 固定为 1。
    let task = create(&config, &create_request("第一条")).unwrap();
    assert!(file_path(&config).is_file());
    let raw: serde_json::Value = serde_json::from_slice(&fs::read(file_path(&config)).unwrap()).unwrap(); // 落盘内容。
    assert_eq!(raw["version"], 1, "version 只在首次创建时写 1");
    assert_eq!(raw["tasks"][0]["id"], serde_json::json!(task.id));
    assert_eq!(snapshot(&config).unwrap().tasks.len(), 1);
    fs::remove_dir_all(&config).unwrap();
}

/// 损坏或违规的文件失败关闭：读取报错、写入被拒、原文件一个字节都不变。
#[test]
fn corrupt_or_invalid_file_is_never_rewritten()
{
    let config = temp_config("corrupt"); // 独占配置目录。
    fs::create_dir_all(directory(&config)).unwrap();
    // 场景一：JSON 语法损坏。
    let corrupt = "{ 不是合法 JSON".to_string(); // 损坏正文。
    fs::write(file_path(&config), &corrupt).unwrap();
    assert!(snapshot(&config).is_err(), "损坏 JSON 读取必须失败");
    assert!(create(&config, &create_request("新任务")).is_err(), "损坏文件上的写入必须失败");
    assert_eq!(fs::read_to_string(file_path(&config)).unwrap(), corrupt, "失败关闭：原文件保留，不写回");
    // 场景二：JSON 合法但违反校验规则（标题超长）。
    let long_title = "长".repeat(121); // 超过 120 字符上限的标题。
    let invalid = serde_json::json!({ "version": 1, "prefs": { "defaultRemindMinutes": 60, "defaultSeverity": "medium", "collapsedCount": 3 }, "tags": [], "tasks": [{ "id": "task-1-1", "title": long_title, "content": "", "severity": "high", "tags": [], "subtasks": [], "dueAt": null, "remindAt": null, "completedAt": null, "createdAt": 0, "updatedAt": 0 }] });
    fs::write(file_path(&config), serde_json::to_vec_pretty(&invalid).unwrap()).unwrap();
    assert!(snapshot(&config).is_err(), "违规数据读取必须失败");
    assert!(tag_add(&config, "工作").is_err(), "违规文件上的写入必须失败");
    assert_eq!(fs::read_to_string(file_path(&config)).unwrap(), serde_json::to_string_pretty(&invalid).unwrap(), "违规文件原样保留");
    // 场景三：未知版本号拒绝。
    let future = r#"{ "version": 2, "prefs": { "defaultRemindMinutes": 60, "defaultSeverity": "medium", "collapsedCount": 3 }, "tags": [], "tasks": [] }"#;
    fs::write(file_path(&config), future).unwrap();
    assert!(snapshot(&config).is_err(), "version 不为 1 时失败关闭");
    fs::remove_dir_all(&config).unwrap();
}

/// 原子写：成功后目录里只有 tasks.json，没有残留临时文件，内容可整体解析。
#[test]
fn writes_are_atomic_and_leave_no_temp_files()
{
    let config = temp_config("atomic"); // 独占配置目录。
    create(&config, &create_request("任务一")).unwrap();
    tag_add(&config, "工作").unwrap();
    let entries: Vec<String> = fs::read_dir(directory(&config)).unwrap().filter_map(Result::ok).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect(); // 目录内容清单。
    assert_eq!(entries, vec!["tasks.json".to_string()], "写入后不得残留 .tmp 文件");
    let raw = fs::read_to_string(file_path(&config)).unwrap(); // 当前落盘正文。
    let parsed: TodoFile = serde_json::from_str(&raw).unwrap();
    assert_eq!(parsed.tasks.len(), 1);
    assert!(validate(&parsed).is_ok());
    fs::remove_dir_all(&config).unwrap();
}

/// 校验拒绝：标签不在库中、重复、超限、子任务 id 重复、空标题都在落盘前被挡下。
#[test]
fn validation_rejects_bad_input_before_write()
{
    let config = temp_config("validation"); // 独占配置目录。
    tag_add(&config, "工作").unwrap();
    // 空标题与超长标题。
    assert!(create(&config, &create_request("   ")).is_err(), "去空白后为空拒绝");
    assert!(create(&config, &TodoCreateRequest { title: "长".repeat(121), ..Default::default() }).is_err(), "超过 120 字符拒绝");
    // 标签规则。
    assert!(create(&config, &TodoCreateRequest { title: "t".into(), tags: Some(vec!["客户".into()]), ..Default::default() }).is_err(), "标签不在库中拒绝");
    assert!(create(&config, &TodoCreateRequest { title: "t".into(), tags: Some(vec!["工作".into(), "工作".into()]), ..Default::default() }).is_err(), "重复标签拒绝");
    assert!(create(&config, &TodoCreateRequest { title: "t".into(), tags: Some(vec!["工作".into()]), ..Default::default() }).is_ok(), "合法标签通过");
    let nine_tags: Vec<String> = (0..9).map(|_| "工作".to_string()).collect(); // 超过父任务 8 项上限。
    assert!(create(&config, &TodoCreateRequest { title: "t".into(), tags: Some(nine_tags), ..Default::default() }).is_err(), "父任务标签超过 8 项拒绝");
    // 子任务 id 重复（显式回填相同 id）。
    let duplicate = TodoCreateRequest { title: "t".into(), subtasks: Some(vec![TodoSubtaskInput { id: Some("s1".into()), title: "a".into(), ..Default::default() }, TodoSubtaskInput { id: Some("s1".into()), title: "b".into(), ..Default::default() }]), ..Default::default() };
    assert!(create(&config, &duplicate).is_err(), "子任务 id 重复拒绝");
    // 标签库重复添加拒绝。
    assert!(tag_add(&config, "工作").is_err(), "重复标签库条目拒绝");
    assert!(tag_add(&config, &"长".repeat(17)).is_err(), "超过 16 字符拒绝");
    // 非法偏好拒绝且原值保留。
    assert!(prefs_set(&config, &TodoPrefsPatch { collapsed_count: Some(4), ..Default::default() }).is_err(), "collapsedCount 只允许 3/5/10");
    assert!(prefs_set(&config, &TodoPrefsPatch { default_remind_minutes: Some(10081), ..Default::default() }).is_err(), "提醒提前量上限 10080");
    assert_eq!(prefs_get(&config).unwrap(), TodoPrefs::default(), "拒绝后偏好保持原值");
    fs::remove_dir_all(&config).unwrap();
}

/// update 语义：传入的字段才改、未传不改；时间字段传 null 清空。
#[test]
fn update_null_clears_and_absent_keeps()
{
    let config = temp_config("update"); // 独占配置目录。
    let due = 1_800_000_000_000i64; // 固定到期时间。
    let remind = due - 3_600_000; // 固定提醒时间。
    let created = create(&config, &TodoCreateRequest { title: "原标题".into(), content: Some("原正文".into()), due_at: Some(due), remind_at: Some(remind), ..Default::default() }).unwrap();
    // 只改标题：其余字段包括两个时间都保持原值。
    let updated = update(&config, &TodoUpdateRequest { task_id: created.id.clone(), title: Some("新标题".into()), ..Default::default() }).unwrap();
    assert_eq!(updated.title, "新标题");
    assert_eq!(updated.content, "原正文", "未传字段不改");
    assert_eq!(updated.due_at, Some(due), "缺席 dueAt 不改");
    assert_eq!(updated.remind_at, Some(remind), "缺席 remindAt 不改");
    assert!(updated.updated_at >= created.updated_at, "updatedAt 前进");
    // 传 null 清空 dueAt，remindAt 缺席保留。
    let cleared = update(&config, &TodoUpdateRequest { task_id: created.id.clone(), due_at: Some(None), ..Default::default() }).unwrap();
    assert_eq!(cleared.due_at, None, "传 null 清空 dueAt");
    assert_eq!(cleared.remind_at, Some(remind), "清空 dueAt 保留 remindAt");
    // 传 null 清空 remindAt。
    let cleared_remind = update(&config, &TodoUpdateRequest { task_id: created.id.clone(), remind_at: Some(None), ..Default::default() }).unwrap();
    assert_eq!(cleared_remind.remind_at, None);
    // 不存在的任务拒绝。
    assert!(update(&config, &TodoUpdateRequest { task_id: "task-missing".into(), title: Some("x".into()), ..Default::default() }).is_err());
    // transport 扁平 JSON 反序列化：null 与缺席可区分。
    let from_null: TodoUpdateRequest = serde_json::from_value(serde_json::json!({ "taskId": "task-x", "dueAt": null })).unwrap();
    assert_eq!(from_null.due_at, Some(None), "显式 null 解析为 Some(None)");
    assert_eq!(from_null.remind_at, None, "缺席解析为 None");
    let from_value: TodoUpdateRequest = serde_json::from_value(serde_json::json!({ "taskId": "task-x", "dueAt": 5 })).unwrap();
    assert_eq!(from_value.due_at, Some(Some(5)));
    fs::remove_dir_all(&config).unwrap();
}

/// 删除标签同时移除父任务与子任务上的全部引用，且删除后的文件仍能通过校验。
#[test]
fn tag_remove_cleans_parent_and_subtask_references()
{
    let config = temp_config("tag-remove"); // 独占配置目录。
    tag_add(&config, "工作").unwrap();
    tag_add(&config, "评审").unwrap();
    let task = create(&config, &TodoCreateRequest { title: "带标签".into(), tags: Some(vec!["工作".into(), "评审".into()]), subtasks: Some(vec![TodoSubtaskInput { title: "子任务".into(), tags: Some(vec!["工作".into()]), ..Default::default() }]), ..Default::default() }).unwrap();
    let tags = tag_remove(&config, "工作").unwrap(); // 删除标签库中的「工作」。
    assert_eq!(tags, vec!["评审".to_string()], "标签库只剩「评审」");
    let data = snapshot(&config).unwrap(); // 重新读取验证联动结果。
    let stored = data.tasks.iter().find(|item| item.id == task.id).unwrap();
    assert_eq!(stored.tags, vec!["评审".to_string()], "父任务引用已清理");
    assert!(stored.subtasks[0].tags.is_empty(), "子任务引用已清理");
    assert!(tag_remove(&config, "不存在").is_err(), "删除不存在的标签报错");
    fs::remove_dir_all(&config).unwrap();
}

/// 完成态与清除：complete 写 completedAt，uncomplete 置 null，clear_completed 只删已完成并返回数量。
#[test]
fn complete_uncomplete_and_clear_completed()
{
    let config = temp_config("complete"); // 独占配置目录。
    let first = create(&config, &create_request("任务一")).unwrap();
    let second = create(&config, &create_request("任务二")).unwrap();
    let completed = set_completed(&config, &first.id, true).unwrap();
    assert!(completed.completed_at.is_some(), "完成写 completedAt");
    let reopened = set_completed(&config, &first.id, false).unwrap();
    assert_eq!(reopened.completed_at, None, "取消完成置 null");
    set_completed(&config, &first.id, true).unwrap();
    set_completed(&config, &second.id, true).unwrap();
    assert_eq!(clear_completed(&config).unwrap(), 2, "返回移除数量");
    assert!(snapshot(&config).unwrap().tasks.is_empty(), "只删除已完成任务");
    // 子任务增删改与切换。
    let parent = create(&config, &create_request("父任务")).unwrap();
    let added = subtask_add(&config, &parent.id, &TodoSubtaskInput { title: "子任务".into(), ..Default::default() }).unwrap();
    assert_eq!(added.subtasks.len(), 1);
    let subtask_id = added.subtasks[0].id.clone(); // 后端生成的子任务标识。
    assert!(subtask_id.starts_with("task-"), "子任务 id 使用同一套生成规则");
    let toggled = subtask_toggle(&config, &parent.id, &subtask_id, true).unwrap();
    assert!(toggled.subtasks[0].done, "切换完成态");
    assert_eq!(toggled.completed_at, None, "父子不联动：子任务完成不改父任务");
    let renamed = subtask_update(&config, &TodoSubtaskUpdateRequest { task_id: parent.id.clone(), subtask_id: subtask_id.clone(), title: Some("新名字".into()), due_at: Some(Some(123)), ..Default::default() }).unwrap();
    assert_eq!(renamed.subtasks[0].title, "新名字");
    assert_eq!(renamed.subtasks[0].due_at, Some(123));
    let cleared_due = subtask_update(&config, &TodoSubtaskUpdateRequest { task_id: parent.id.clone(), subtask_id: subtask_id.clone(), due_at: Some(None), ..Default::default() }).unwrap();
    assert_eq!(cleared_due.subtasks[0].due_at, None, "子任务 dueAt 传 null 清空");
    let removed = subtask_remove(&config, &parent.id, &subtask_id).unwrap();
    assert!(removed.subtasks.is_empty());
    assert!(subtask_remove(&config, &parent.id, &subtask_id).is_err(), "重复删除报错");
    // 任务删除与不存在目标。
    remove(&config, &parent.id).unwrap();
    assert!(remove(&config, &parent.id).is_err(), "删除不存在的任务报错");
    assert!(set_completed(&config, "task-missing", true).is_err());
    fs::remove_dir_all(&config).unwrap();
}

/// id 生成：同一毫秒内连续创建也不重复，且带 task- 前缀。
#[test]
fn generated_ids_are_unique_within_the_same_millisecond()
{
    let config = temp_config("ids"); // 独占配置目录。
    let first = create(&config, &create_request("一")).unwrap();
    let second = create(&config, &create_request("二")).unwrap();
    assert_ne!(first.id, second.id, "同一毫秒也不重复");
    assert!(first.id.starts_with("task-") && first.id.matches('-').count() == 2, "形如 task-<unix_ms>-<seq>");
    fs::remove_dir_all(&config).unwrap();
}

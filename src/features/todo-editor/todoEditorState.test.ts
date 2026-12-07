import assert from "node:assert/strict";
import test from "node:test";
import {
    SUBTASK_LIMIT,
    SUBTASK_TAG_LIMIT,
    TASK_TAG_LIMIT,
    addSubtaskRow,
    draftFromTask,
    fromLocalDateTime,
    isDirty,
    isPointOutside,
    newDraft,
    statusText,
    subtaskChanges,
    subtaskInputs,
    tagText,
    taskInput,
    toLocalDate,
    toLocalTime,
    toggleTag,
    validateDraft,
    type TaskDraft,
} from "./todoEditorState.ts";
import type { TodoTask } from "../../contracts/todo.ts";

/** 生成一份可用的父任务草稿。 */
const draft = (update: Partial<TaskDraft> = {}): TaskDraft => ({
    title: "交付方案评审",
    content: "",
    severity: "medium",
    tags: [],
    subtasks: [],
    dueAt: null,
    remindAt: null,
    completedAt: null,
    ...update,
});

test("日期与时间控件只做本地时区换算，空值表示未设置", () => {
    const at = fromLocalDateTime("2026-09-18", "18:30");
    assert.equal(typeof at, "number");
    const date = new Date(at as number);
    assert.equal(date.getHours(), 18);
    assert.equal(date.getMinutes(), 30);
    assert.equal(toLocalDate(at), "2026-09-18");
    assert.equal(toLocalTime(at), "18:30");
    // 没有日期就没有时间点；有日期缺时间按当天 00:00。
    assert.equal(fromLocalDateTime("", "18:30"), null);
    assert.equal(toLocalDate(null), "");
    assert.equal(toLocalTime(null), "");
    assert.equal(new Date(fromLocalDateTime("2026-09-18", "") as number).getHours(), 0);
});

test("标签上限：父任务 8 项、子任务 4 项，超出只报错不改动", () => {
    let selected: string[] = [];
    for (let index = 0; index < TASK_TAG_LIMIT; index++) {
        const result = toggleTag(selected, `标签${index}`, TASK_TAG_LIMIT);
        assert.equal(result.error, null);
        selected = result.selected;
    }
    const overflow = toggleTag(selected, "第九个", TASK_TAG_LIMIT);
    assert.equal(overflow.error, "最多选择 8 个标签");
    assert.deepEqual(overflow.selected, selected);
    // 已选标签在超限状态下仍可取消。
    assert.equal(toggleTag(selected, "标签0", TASK_TAG_LIMIT).selected.length, TASK_TAG_LIMIT - 1);
    assert.equal(SUBTASK_TAG_LIMIT, 4);
});

test("保存校验：空标题、超长标题、空子任务标题都拒绝提交", () => {
    assert.equal(validateDraft(draft({ title: "   " })), "请填写任务标题");
    assert.equal(validateDraft(draft({ title: "字".repeat(121) })), "任务标题最多 120 个字符");
    assert.equal(validateDraft(draft()), null);
    const row = addSubtaskRow(draft());
    assert.equal(validateDraft(draft({ subtasks: [row] })), "请填写子任务标题");
    assert.equal(validateDraft(draft({ subtasks: [{ ...row, title: "整理评审意见" }] })), null);
    assert.equal(
        validateDraft({ ...draft(), subtasks: Array.from({ length: SUBTASK_LIMIT + 1 }, (_, index) => ({ ...row, key: `k${index}`, title: `行${index}` })) }),
        "最多添加 50 个子任务",
    );
});

test("提交载荷去首尾空白，时间字段原样交回命令以支持 null 清空", () => {
    const at = fromLocalDateTime("2026-09-18", "18:00");
    const input = taskInput(draft({ title: "  评审  ", dueAt: at }));
    assert.equal(input.title, "评审");
    assert.equal(input.dueAt, at);
    assert.equal(input.remindAt, null);
    // 新建时空子任务行不下发。
    assert.deepEqual(subtaskInputs(draft({ subtasks: [addSubtaskRow(draft()), { ...addSubtaskRow(draft()), title: " 整理 ", severity: "high" }] })), [
        { title: "", severity: "medium", tags: [], dueAt: null, done: false },
        { title: "整理", severity: "high", tags: [], dueAt: null, done: false },
    ]);
});

test("子任务差异：改字段、切完成态、新增未落盘行与删除分别归类", () => {
    const task: TodoTask = {
        id: "task-1",
        title: "父",
        content: "",
        severity: "medium",
        tags: [],
        subtasks: [
            { id: "a", title: "甲", severity: "medium", tags: ["工作"], dueAt: null, done: false },
            { id: "b", title: "乙", severity: "low", tags: [], dueAt: 10, done: false },
        ],
        dueAt: null,
        remindAt: null,
        completedAt: null,
        createdAt: 1,
        updatedAt: 1,
    };
    const rows = draftFromTask(task).subtasks;
    rows[0] = { ...rows[0], title: "甲改", done: true, tags: ["客户"] };
    rows.splice(1, 1); // 删除乙。
    const changes = subtaskChanges(task.subtasks, [...rows, addSubtaskRow(draft())]);
    assert.deepEqual(changes.remove, ["b"]);
    assert.deepEqual(changes.update, [{ id: "a", input: { title: "甲改", tags: ["客户"] } }]);
    assert.deepEqual(changes.toggle, [{ id: "a", done: true }]);
    assert.equal(changes.add.length, 1);
    assert.equal(changes.add[0].id, null);
    // 标签顺序不影响判断，不产生空更新。
    const same = subtaskChanges(
        task.subtasks,
        draftFromTask({ ...task, tags: [] }).subtasks.map((row) => (row.id === "a" ? { ...row, tags: ["工作"] } : row)),
    );
    assert.deepEqual(same.update, []);
    assert.deepEqual(same.remove, []);
});

test("新建草稿取偏好默认等级，已有任务按快照还原", () => {
    const blank = newDraft({ defaultRemindMinutes: 60, defaultSeverity: "high", collapsedCount: 3 });
    assert.equal(blank.severity, "high");
    assert.equal(blank.dueAt, null);
    const restored = draftFromTask({
        id: "task-1",
        title: "标题",
        content: "正文",
        severity: "low",
        tags: ["工作"],
        subtasks: [{ id: "a", title: "子", severity: "high", tags: [], dueAt: 5, done: true }],
        dueAt: 100,
        remindAt: 50,
        completedAt: 200,
        createdAt: 1,
        updatedAt: 2,
    });
    assert.equal(restored.remindAt, 50);
    assert.equal(restored.completedAt, 200);
    assert.equal(restored.subtasks[0].done, true);
    assert.equal(restored.subtasks[0].key, "a");
});

test("未保存判断：打开未改动的任务不算脏，子任务差异与父字段改动都算脏", () => {
    const task: TodoTask = {
        id: "task-1",
        title: "父",
        content: "",
        severity: "medium",
        tags: ["工作"],
        subtasks: [{ id: "a", title: "甲", severity: "medium", tags: [], dueAt: null, done: false }],
        dueAt: 100,
        remindAt: 40,
        completedAt: null,
        createdAt: 1,
        updatedAt: 1,
    };
    assert.equal(isDirty(draftFromTask(task), task), false);
    // 只改子任务完成态也要拦关闭，避免静默丢弃。
    const rows = draftFromTask(task).subtasks;
    assert.equal(isDirty({ ...draftFromTask(task), subtasks: [{ ...rows[0], done: true }] }, task), true);
    assert.equal(isDirty({ ...draftFromTask(task), title: "父改" }, task), true);
    assert.equal(isDirty({ ...draftFromTask(task), dueAt: null }, task), true);
    // 新建草稿：空窗直接关闭，填了内容才拦。
    const blank = newDraft({ defaultRemindMinutes: 60, defaultSeverity: "medium", collapsedCount: 3 });
    assert.equal(isDirty(blank, undefined), false);
    assert.equal(isDirty({ ...blank, title: "草稿" }, undefined), true);
});

test("tag text keeps separator between items only", () => {
    // 最后一个标签后不加分隔符，空列表给空串。
    assert.equal(tagText([]), "");
    assert.equal(tagText(["工作"]), "工作");
    assert.equal(tagText(["工作", "客户"]), "工作，客户");
    assert.equal(tagText(["工作", "客户"], ", "), "工作, 客户");
});

test("status text follows dirty and save state", () => {
    // 进行中优先于失败与脏态，其次失败，再按未保存/已保存。
    assert.equal(statusText(true, true, false), "正在保存…");
    assert.equal(statusText(true, false, true), "保存失败");
    assert.equal(statusText(true, false, false), "未保存");
    assert.equal(statusText(false, false, false), "已保存");
});

test("point outside uses the dialog content box", () => {
    // 内容盒内外的判定：边界上的点仍算盒内，盒外才算点遮罩。
    const rect = { left: 100, top: 100, right: 300, bottom: 200 };
    assert.equal(isPointOutside(rect, 150, 150), false);
    assert.equal(isPointOutside(rect, 100, 100), false);
    assert.equal(isPointOutside(rect, 300, 200), false);
    assert.equal(isPointOutside(rect, 99, 150), true);
    assert.equal(isPointOutside(rect, 150, 201), true);
});

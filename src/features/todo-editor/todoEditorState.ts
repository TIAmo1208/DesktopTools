import type { TodoPrefs, TodoSeverity, TodoSubtask, TodoSubtaskInput, TodoTask, TodoTaskInput } from "../../contracts/todo";

/** 任务标题长度上限，与后端校验同一口径。 */
export const TASK_TITLE_MAX = 120;
/** 任务内容长度上限。 */
export const CONTENT_MAX = 4000;
/** 父任务标签数量上限。 */
export const TASK_TAG_LIMIT = 8;
/** 子任务标签数量上限。 */
export const SUBTASK_TAG_LIMIT = 4;
/** 单个父任务的子任务数量上限。 */
export const SUBTASK_LIMIT = 50;

/** 编辑窗中的子任务草稿行：key 是本地列表身份，id 为已落盘子任务标识（新行为 null）。 */
export interface SubtaskDraft {
    key: string;
    id: string | null;
    title: string;
    severity: TodoSeverity;
    tags: string[];
    dueAt: number | null;
    done: boolean;
}

/** 编辑窗中的父任务草稿；时间一律存 epoch 毫秒，控件只在边界换算。 */
export interface TaskDraft {
    title: string;
    content: string;
    severity: TodoSeverity;
    tags: string[];
    subtasks: SubtaskDraft[];
    dueAt: number | null;
    remindAt: number | null;
    completedAt: number | null;
}

/** 保存时子任务需要执行的四类命令组。 */
export interface SubtaskChanges {
    remove: string[];
    add: SubtaskDraft[];
    update: Array<{ id: string; input: TodoSubtaskInput }>;
    toggle: Array<{ id: string; done: boolean }>;
}

/** 两位补零，日期与时间控件都要求定宽。 */
const pad = (value: number) => String(value).padStart(2, "0");

/** epoch 毫秒转本地日期控件的 yyyy-mm-dd；null 渲染为空值。 */
export const toLocalDate = (at: number | null): string => {
    if (at === null) return "";
    const date = new Date(at);
    return `${String(date.getFullYear()).padStart(4, "0")}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
};

/** epoch 毫秒转本地时间控件的 HH:mm；null 渲染为空值。 */
export const toLocalTime = (at: number | null): string => {
    if (at === null) return "";
    const date = new Date(at);
    return `${pad(date.getHours())}:${pad(date.getMinutes())}`;
};

/** 本地日期与时间控件的值换算成 epoch 毫秒；没有日期即未设置，时间缺省按 00:00。 */
export const fromLocalDateTime = (date: string, time: string): number | null => {
    if (!date) return null;
    const [year, month, day] = date.split("-").map(Number);
    const [hours, minutes] = (time || "00:00").split(":").map(Number);
    if (![year, month, day, hours, minutes].every((part) => Number.isFinite(part))) return null;
    const at = new Date(year, month - 1, day, hours, minutes, 0, 0).getTime();
    return Number.isFinite(at) ? at : null;
};

/** 已选标签里增删一项；超过上限时不改动并返回提示。 */
export const toggleTag = (selected: string[], tag: string, limit: number): { selected: string[]; error: string | null } => {
    if (selected.includes(tag)) return { selected: selected.filter((value) => value !== tag), error: null };
    if (selected.length >= limit) return { selected, error: `最多选择 ${limit} 个标签` };
    return { selected: [...selected, tag], error: null };
};

/** 按标签集合生成可比较的身份，顺序不影响结果。 */
const tagKey = (tags: string[]) => [...tags].sort().join("\u0000");

/** 服务端子任务转草稿行。 */
const draftSubtask = (item: TodoSubtask): SubtaskDraft => ({
    key: item.id,
    id: item.id,
    title: item.title,
    severity: item.severity,
    tags: [...item.tags],
    dueAt: item.dueAt,
    done: item.done,
});

/** 已存在的任务转草稿。 */
export const draftFromTask = (task: TodoTask): TaskDraft => ({
    title: task.title,
    content: task.content,
    severity: task.severity,
    tags: [...task.tags],
    subtasks: task.subtasks.map(draftSubtask),
    dueAt: task.dueAt,
    remindAt: task.remindAt,
    completedAt: task.completedAt,
});

/** 首次创建的空草稿，等级取偏好默认值；其他时间留空由用户填写。 */
export const newDraft = (prefs: TodoPrefs): TaskDraft => ({
    title: "",
    content: "",
    severity: prefs.defaultSeverity,
    tags: [],
    subtasks: [],
    dueAt: null,
    remindAt: null,
    completedAt: null,
});

/** 新增一行本地子任务，等级继承父任务；保存时才落盘。 */
export const addSubtaskRow = (draft: TaskDraft): SubtaskDraft => ({
    key: `local-${Date.now()}-${draft.subtasks.length}`,
    id: null,
    title: "",
    severity: draft.severity,
    tags: [],
    dueAt: null,
    done: false,
});

/** 保存前校验；返回第一条问题，null 表示可以提交。 */
export const validateDraft = (draft: TaskDraft): string | null => {
    const title = draft.title.trim();
    if (!title) return "请填写任务标题";
    if ([...title].length > TASK_TITLE_MAX) return `任务标题最多 ${TASK_TITLE_MAX} 个字符`;
    if ([...draft.content].length > CONTENT_MAX) return `任务内容最多 ${CONTENT_MAX} 个字符`;
    if (draft.tags.length > TASK_TAG_LIMIT) return `任务最多选择 ${TASK_TAG_LIMIT} 个标签`;
    if (draft.subtasks.length > SUBTASK_LIMIT) return `最多添加 ${SUBTASK_LIMIT} 个子任务`;
    for (const child of draft.subtasks) {
        const childTitle = child.title.trim();
        if (!childTitle) return "请填写子任务标题";
        if ([...childTitle].length > TASK_TITLE_MAX) return `子任务标题最多 ${TASK_TITLE_MAX} 个字符`;
        if (child.tags.length > SUBTASK_TAG_LIMIT) return `子任务最多选择 ${SUBTASK_TAG_LIMIT} 个标签`;
    }
    return null;
};

/** 草稿的父任务字段，创建与更新共用同一份载荷；保存命令按传入字段改，null 表示清空时间。 */
export const taskInput = (draft: TaskDraft): TodoTaskInput => ({
    title: draft.title.trim(),
    content: draft.content,
    severity: draft.severity,
    tags: [...draft.tags],
    dueAt: draft.dueAt,
    remindAt: draft.remindAt,
});

/** 草稿的子任务载荷，首次创建随父任务一次提交。 */
export const subtaskInputs = (draft: TaskDraft): TodoSubtaskInput[] =>
    draft.subtasks.map((child) => ({ title: child.title.trim(), severity: child.severity, tags: [...child.tags], dueAt: child.dueAt, done: child.done }));

/** 对比磁盘子任务与草稿，得出需要删除、新增、改字段和切完成态的子任务集合。 */
export const subtaskChanges = (baseline: TodoSubtask[], draft: SubtaskDraft[]): SubtaskChanges => {
    const kept = new Set(draft.map((row) => row.id).filter((id): id is string => id !== null));
    const remove = baseline.filter((item) => !kept.has(item.id)).map((item) => item.id);
    const add = draft.filter((row) => row.id === null);
    const update: SubtaskChanges["update"] = [];
    const toggle: SubtaskChanges["toggle"] = [];
    for (const row of draft) {
        if (row.id === null) continue;
        const before = baseline.find((item) => item.id === row.id);
        if (!before) continue;
        const input: TodoSubtaskInput = {};
        if (before.title.trim() !== row.title.trim()) input.title = row.title.trim();
        if (before.severity !== row.severity) input.severity = row.severity;
        if (tagKey(before.tags) !== tagKey(row.tags)) input.tags = [...row.tags];
        if (before.dueAt !== row.dueAt) input.dueAt = row.dueAt;
        if (Object.keys(input).length) update.push({ id: row.id, input });
        if (before.done !== row.done) toggle.push({ id: row.id, done: row.done });
    }
    return { remove, add, update, toggle };
};

/** 标签正文：分隔符只插在标签之间，最后一项不加。 */
export const tagText = (tags: string[], separator = "，"): string => tags.join(separator);

/** 编辑窗右上角状态文案：进行中优先，其次失败，再按未保存与已保存呈现。 */
export const statusText = (dirty: boolean, busy: boolean, failed: boolean): string => {
    if (busy) return "正在保存…";
    if (failed) return "保存失败";
    return dirty ? "未保存" : "已保存";
};

/** 指针是否落在矩形之外；原生 dialog 的遮罩点击同样命中 dialog 本身，只能按坐标判定。 */
export const isPointOutside = (rect: { left: number; top: number; right: number; bottom: number }, x: number, y: number): boolean =>
    x < rect.left || x > rect.right || y < rect.top || y > rect.bottom;

/** 草稿是否还有未落盘的改动；子任务随时保存，靠差异判断而不是编辑痕迹。 */
export const isDirty = (draft: TaskDraft, baseline: TodoTask | undefined): boolean => {
    if (!baseline) {
        // 新建草稿：只有真正填了内容才算改动，打开空窗不应拦关闭。
        return Boolean(
            draft.title.trim() ||
            draft.content ||
            draft.tags.length ||
            draft.subtasks.length ||
            draft.dueAt !== null ||
            draft.remindAt !== null ||
            draft.completedAt !== null,
        );
    }
    if (draft.title.trim() !== baseline.title || draft.content !== baseline.content || draft.severity !== baseline.severity) return true;
    if (tagKey(draft.tags) !== tagKey(baseline.tags)) return true;
    if (draft.dueAt !== baseline.dueAt || draft.remindAt !== baseline.remindAt || draft.completedAt !== baseline.completedAt) return true;
    const changes = subtaskChanges(baseline.subtasks, draft.subtasks);
    return changes.remove.length + changes.add.length + changes.update.length + changes.toggle.length > 0;
};

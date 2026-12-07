/** 待办等级；列表用带辅助名称的色点，编辑器只用文字选项。 */
export type TodoSeverity = "high" | "medium" | "low";

/** 待办全局偏好，三项都参与校验，缺一不可。 */
export interface TodoPrefs {
    defaultRemindMinutes: number; // 到期后自动补的提醒提前量，0–10080 分钟。
    defaultSeverity: TodoSeverity; // 新建草稿的初始等级。
    collapsedCount: number; // 浮岛卡收起时显示的父任务数：3 / 5 / 10。
}

/** 子任务：只有完成布尔值，没有完成时刻。 */
export interface TodoSubtask {
    id: string;
    title: string;
    severity: TodoSeverity;
    tags: string[];
    dueAt: number | null; // epoch 毫秒，null 表示未设置。
    done: boolean;
}

/** 父任务：子任务与父子完成状态互不联动。 */
export interface TodoTask {
    id: string;
    title: string;
    content: string;
    severity: TodoSeverity;
    tags: string[];
    subtasks: TodoSubtask[];
    dueAt: number | null;
    remindAt: number | null;
    completedAt: number | null;
    createdAt: number;
    updatedAt: number;
}

/** 一次读取的完整待办事实：偏好、标签库与全部任务。 */
export interface TodoSnapshot {
    prefs: TodoPrefs;
    tags: string[];
    tasks: TodoTask[];
}

/** 子任务写入字段：命令只在传入时修改。 */
export interface TodoSubtaskInput {
    title?: string;
    severity?: TodoSeverity;
    tags?: string[];
    dueAt?: number | null; // 显式 null 表示清空时间。
    done?: boolean;
}

/** 父任务写入字段：命令只在传入时修改，null 表示清空时间。 */
export interface TodoTaskInput {
    title?: string;
    content?: string;
    severity?: TodoSeverity;
    tags?: string[];
    dueAt?: number | null;
    remindAt?: number | null;
    subtasks?: TodoSubtaskInput[]; // 仅新建时随父任务一起提交。
}

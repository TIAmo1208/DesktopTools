import { invokeRuntime } from "./runtime";
import type { TodoPrefs, TodoSnapshot, TodoSubtaskInput, TodoTask, TodoTaskInput } from "../contracts/todo";

/** 读取偏好、标签库与全部任务。 */
export const getTodoSnapshot = () => invokeRuntime<TodoSnapshot>("todo_get_snapshot");

/** 新建父任务并返回落盘结果；子任务随父任务一起提交。 */
export const createTodo = (input: TodoTaskInput) => invokeRuntime<TodoTask>("todo_create", { ...input });

/** 只修改传入字段；时间字段传 null 表示清空。Tauri 通道要求整体包在 request 里才能区分离席与 null。 */
export const updateTodo = (taskId: string, input: TodoTaskInput) => invokeRuntime<TodoTask>("todo_update", { request: { taskId, ...input } });

/** 删除父任务及其子任务。 */
export const removeTodo = (taskId: string) => invokeRuntime<null>("todo_remove", { taskId });

/** 标记父任务完成，写入完成时刻。 */
export const completeTodo = (taskId: string) => invokeRuntime<TodoTask>("todo_complete", { taskId });

/** 取消父任务完成，清空完成时刻。 */
export const uncompleteTodo = (taskId: string) => invokeRuntime<TodoTask>("todo_uncomplete", { taskId });

/** 追加子任务并返回更新后的父任务。 */
export const addSubtask = (taskId: string, input: TodoSubtaskInput) => invokeRuntime<TodoTask>("todo_subtask_add", { taskId, ...input });

/** 修改子任务传入字段并返回更新后的父任务。同样走 request 包装。 */
export const updateSubtask = (taskId: string, subtaskId: string, input: TodoSubtaskInput) =>
    invokeRuntime<TodoTask>("todo_subtask_update", { request: { taskId, subtaskId, ...input } });

/** 删除子任务并返回更新后的父任务。 */
export const removeSubtask = (taskId: string, subtaskId: string) => invokeRuntime<TodoTask>("todo_subtask_remove", { taskId, subtaskId });

/** 切换子任务完成态并返回更新后的父任务。 */
export const toggleSubtask = (taskId: string, subtaskId: string, done: boolean) => invokeRuntime<TodoTask>("todo_subtask_toggle", { taskId, subtaskId, done });

/** 读取标签库。 */
export const tagList = () => invokeRuntime<string[]>("todo_tag_list");

/** 新建标签并返回最新标签库。 */
export const tagAdd = (tag: string) => invokeRuntime<string[]>("todo_tag_add", { tag });

/** 删除标签并返回最新标签库；后端同时移除父子任务上的引用。 */
export const tagRemove = (tag: string) => invokeRuntime<string[]>("todo_tag_remove", { tag });

/** 读取待办偏好。 */
export const prefsGet = () => invokeRuntime<TodoPrefs>("todo_prefs_get");

/** 提交部分偏好字段并返回完整偏好。 */
export const prefsSet = (prefs: Partial<TodoPrefs>) => invokeRuntime<TodoPrefs>("todo_prefs_set", { prefs });

/** 打开编辑窗；taskId 缺省表示新建草稿。 */
export const openTodoEditor = (taskId?: string) => invokeRuntime<null>("todo_open_editor", taskId ? { taskId } : {});

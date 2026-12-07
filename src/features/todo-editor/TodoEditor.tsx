import { useCallback, useEffect, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { getCurrentWindow } from "@tauri-apps/api/window";
import {
    addSubtask,
    completeTodo,
    createTodo,
    getTodoSnapshot,
    removeSubtask,
    removeTodo,
    tagAdd,
    toggleSubtask,
    uncompleteTodo,
    updateSubtask,
    updateTodo,
} from "../../bridge/todo";
import { settingsErrorMessage } from "../../bridge/settings";
import type { TodoPrefs, TodoSeverity, TodoSnapshot, TodoSubtask, TodoTask } from "../../contracts/todo";
import {
    CONTENT_MAX,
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
    type SubtaskDraft,
    type TaskDraft,
} from "./todoEditorState";
import "./TodoEditor.css";

/** 编辑器用文字选项，不用等级色点。 */
const SEVERITIES: Array<[TodoSeverity, string]> = [
    ["high", "高"],
    ["medium", "中"],
    ["low", "低"],
];

/** 标签选择器目标：父任务或某个子任务行。 */
type TagTarget = { kind: "task" } | { kind: "subtask"; key: string };

/** 按需窗口的待办编辑页；任务身份来自查询参数，缺省为新建草稿。 */
export const TodoEditor = () => {
    const taskId = new URLSearchParams(window.location.search).get("taskId") ?? ""; // 空值表示新建草稿。
    const creating = !taskId; // 新建时不显示删除命令。
    const allowClose = useRef(false); // 保存或明确放弃后才放行原生关闭。
    const saving = useRef(false); // 保存、删除互斥，避免重复提交。
    const pendingCommit = useRef(false); // 写入期间又改了子任务时，结束后补一次提交。
    const remindTouched = useRef(false); // 用户手填提醒后不再跟随到期时间。
    const draftRef = useRef<TaskDraft | undefined>(undefined); // 命令式回调读最新草稿，不依赖渲染期闭包。
    const baselineRef = useRef<TodoTask | undefined>(undefined); // 磁盘上的当前父任务，用于子任务差异与脏判断。
    const titleInput = useRef<HTMLInputElement>(null); // 新建时先聚焦标题。
    const tagTrigger = useRef<HTMLButtonElement | null>(null); // 最近一次打开标签选择器的按钮，关闭后归还焦点。
    const deleteDialog = useRef<HTMLDialogElement>(null); // 删除父任务的二次确认。
    const discardDialog = useRef<HTMLDialogElement>(null); // 有未保存改动时的关闭确认。
    const [phase, setPhase] = useState<"loading" | "error" | "ready">("loading");
    const [loadError, setLoadError] = useState(""); // 读取失败与内容损坏都走错误态，绝不当成新建。
    const [prefs, setPrefs] = useState<TodoPrefs>();
    const [library, setLibrary] = useState<string[]>([]);
    const [baseline, setBaseline] = useState<TodoTask>();
    const [draft, setDraftState] = useState<TaskDraft>();
    const [failure, setFailure] = useState<string>(); // 就地提示保存或子任务失败。
    const [busy, setBusy] = useState(false);
    const [tagTarget, setTagTarget] = useState<TagTarget>(); // 打开标签选择器时才有值。
    const [notice, setNotice] = useState(""); // 标签上限、子任务上限等轻量反馈。

    /** 同时更新渲染状态与命令式引用，异步回调始终看到最新值。 */
    const setDraft = (next: TaskDraft) => {
        draftRef.current = next;
        setDraftState(next);
    };

    /** 以最新引用为基准做一次草稿变换。 */
    const update = (change: (current: TaskDraft) => TaskDraft) => {
        const current = draftRef.current;
        if (current) setDraft(change(current));
    };

    /** 读取快照并把目标任务填进表单；失败保留错误态并可重试。 */
    const load = useCallback(async () => {
        setPhase("loading");
        setLoadError("");
        try {
            const snapshot: TodoSnapshot = await getTodoSnapshot();
            const task = creating ? undefined : snapshot.tasks.find((item) => item.id === taskId);
            if (!creating && !task) throw new Error("该待办已不存在，可能已在别处删除");
            setPrefs(snapshot.prefs);
            setLibrary(snapshot.tags);
            baselineRef.current = task;
            setBaseline(task);
            remindTouched.current = task?.remindAt != null;
            setFailure(undefined);
            setDraft(task ? draftFromTask(task) : newDraft(snapshot.prefs));
            setPhase("ready");
        } catch (error) {
            setLoadError(settingsErrorMessage(error));
            setPhase("error");
        }
    }, [creating, taskId]);

    useEffect(() => {
        void load();
    }, [load]);

    useEffect(() => {
        if (phase === "ready" && creating) titleInput.current?.focus();
    }, [phase, creating]);

    /** 保存成功或明确放弃后放行并销毁按需窗口。 */
    const closeWindow = async () => {
        allowClose.current = true;
        await getCurrentWindow().destroy();
    };

    useEffect(() => {
        let active = true; // 退订前不销毁窗口。
        const stop = getCurrentWindow().onCloseRequested(async (event) => {
            if (allowClose.current) return;
            event.preventDefault();
            if (!active || saving.current) return;
            const current = draftRef.current; // 关闭回调读最新草稿。
            if (!current || !isDirty(current, baselineRef.current)) {
                await closeWindow().catch(() => undefined);
                return;
            }
            if (!discardDialog.current?.open) discardDialog.current?.showModal();
        }); // 只在有未保存改动时拦一次关闭。
        void stop.catch(() => undefined);
        return () => {
            active = false;
            void stop.then((unlisten) => unlisten()).catch(() => undefined);
        };
    }, []);

    /** 修改父任务草稿字段。 */
    const patch = (change: Partial<TaskDraft>) => {
        setFailure(undefined);
        update((current) => ({ ...current, ...change }));
    };

    /** 修改某一行子任务草稿。 */
    const patchRow = (key: string, change: Partial<SubtaskDraft>) => {
        setFailure(undefined);
        update((current) => ({ ...current, subtasks: current.subtasks.map((row) => (row.key === key ? { ...row, ...change } : row)) }));
    };

    /** 用命令返回的父任务刷新本地状态，保留尚未填标题的本地新行。 */
    const applyReturned = (next: TodoTask) => {
        baselineRef.current = next;
        setBaseline(next);
        update((current) => {
            const rows: SubtaskDraft[] = next.subtasks.map((item) => ({
                key: item.id,
                id: item.id,
                title: item.title,
                severity: item.severity,
                tags: [...item.tags],
                dueAt: item.dueAt,
                done: item.done,
            }));
            const pending = current.subtasks.filter((row) => row.id === null && !row.title.trim()); // 空行留给用户继续输入。
            return { ...current, subtasks: [...rows, ...pending] };
        });
    };

    /** 把草稿的子任务差异逐条交给命令，返回最后一次的父任务；新建草稿不落盘。 */
    const applySubtaskChanges = async (base: TodoSubtask[], rows: SubtaskDraft[]): Promise<TodoTask | undefined> => {
        if (!taskId) return undefined;
        const changes = subtaskChanges(base, rows);
        let next: TodoTask | undefined;
        for (const id of changes.remove) next = await removeSubtask(taskId, id);
        for (const { id, input } of changes.update) next = await updateSubtask(taskId, id, input);
        for (const { id, done } of changes.toggle) next = await toggleSubtask(taskId, id, done);
        for (const row of changes.add) {
            if (!row.title.trim()) continue;
            next = await addSubtask(taskId, { title: row.title.trim(), severity: row.severity, tags: row.tags, dueAt: row.dueAt });
        }
        return next;
    };

    /** 立即提交子任务差异；已有任务的子任务操作都走这里，失败就地提示并保留输入。 */
    const commitSubtasks = async () => {
        const current = draftRef.current;
        const base = baselineRef.current;
        if (!current || !base) return;
        if (saving.current) {
            // 写入期间又改了子任务：记下待提交，本次结束后补一次，避免状态显示已保存却仍有差异。
            pendingCommit.current = true;
            return;
        }
        saving.current = true;
        pendingCommit.current = false;
        setBusy(true);
        try {
            const next = await applySubtaskChanges(base.subtasks, current.subtasks);
            if (next) applyReturned(next);
            setFailure(undefined);
        } catch (error) {
            setFailure(`子任务未保存：${settingsErrorMessage(error)}`);
        } finally {
            saving.current = false;
            setBusy(false);
            if (pendingCommit.current) {
                pendingCommit.current = false;
                void commitSubtasks();
            }
        }
    };

    /** 修改子任务后立即落盘；新增行在标题填好后提交。 */
    const changeRow = (key: string, change: Partial<SubtaskDraft>, commit: boolean) => {
        patchRow(key, change);
        if (commit) void commitSubtasks();
    };

    /** 保存父任务字段与子任务差异，成功才关闭窗口。 */
    const handleSave = async () => {
        const current = draftRef.current;
        if (!current || saving.current) return;
        const problem = validateDraft(current);
        if (problem) {
            setFailure(problem);
            return;
        }
        saving.current = true;
        setBusy(true);
        try {
            if (creating) {
                const created = await createTodo({ ...taskInput(current), subtasks: subtaskInputs(current) });
                // 草稿里勾了完成：新建后单独走完成命令，合同里完成态不由创建/更新载荷写入。
                if (current.completedAt !== null) await completeTodo(created.id);
            } else {
                const saved = await updateTodo(taskId, taskInput(current));
                baselineRef.current = saved;
                setBaseline(saved);
                // 完成态由独立命令维护；只在草稿与磁盘不同时发一次。
                const completed = current.completedAt !== null;
                if (completed !== (saved.completedAt !== null)) {
                    const synced = completed ? await completeTodo(taskId) : await uncompleteTodo(taskId);
                    baselineRef.current = synced;
                    setBaseline(synced);
                }
                const next = await applySubtaskChanges(baselineRef.current?.subtasks ?? saved.subtasks, draftRef.current?.subtasks ?? current.subtasks);
                if (next) applyReturned(next);
            }
            setFailure(undefined);
            await closeWindow();
        } catch (error) {
            setFailure(settingsErrorMessage(error));
        } finally {
            saving.current = false;
            setBusy(false);
        }
    };

    /** 删除父任务：二次确认后调用命令并关闭窗口。 */
    const handleDelete = async () => {
        if (saving.current) return;
        saving.current = true;
        setBusy(true);
        try {
            await removeTodo(taskId);
            await closeWindow();
        } catch (error) {
            setFailure(`删除失败：${settingsErrorMessage(error)}`);
        } finally {
            saving.current = false;
            setBusy(false);
        }
    };

    /** 选择或取消一个标签，超过上限时只给提示、不改草稿。 */
    const pickTag = (target: TagTarget, tag: string) => {
        const current = draftRef.current;
        if (!current) return;
        if (target.kind === "task") {
            const result = toggleTag(current.tags, tag, TASK_TAG_LIMIT);
            setNotice(result.error ?? "");
            if (!result.error) patch({ tags: result.selected });
            return;
        }
        const row = current.subtasks.find((item) => item.key === target.key);
        if (!row) return;
        const result = toggleTag(row.tags, tag, SUBTASK_TAG_LIMIT);
        setNotice(result.error ?? "");
        if (!result.error) patchRow(row.key, { tags: result.selected });
    };

    const selectedTags = (target: TagTarget) =>
        target.kind === "task" ? (draft?.tags ?? []) : (draft?.subtasks.find((row) => row.key === target.key)?.tags ?? []);

    /** 标签触发器的无障碍名称：先报已选标签，再说明可继续添加。 */
    const tagButtonName = (tags: string[]) => (tags.length ? `标签：${tagText(tags)}，添加标签` : "添加标签");

    /** 打开标签选择器并记下入口按钮，关闭后把焦点还给它。 */
    const openTagPicker = (target: TagTarget, trigger: HTMLButtonElement | null) => {
        tagTrigger.current = trigger;
        setNotice("");
        setTagTarget(target);
    };

    /** 关闭标签选择器：清提示、提交子任务差异并归还原焦点。 */
    const closeTagPicker = () => {
        const wasSubtask = tagTarget?.kind === "subtask";
        setTagTarget(undefined);
        setNotice("");
        if (wasSubtask && baselineRef.current) void commitSubtasks();
        requestAnimationFrame(() => tagTrigger.current?.focus());
    };

    if (phase === "loading") {
        return (
            <main className="todo-editor todo-editor--status" role="status">
                正在读取待办…
            </main>
        );
    }
    if (phase === "error" || !draft || !prefs) {
        return (
            <main className="todo-editor todo-editor--status">
                <p role="alert" className="todo-editor__failure">
                    暂时无法读取待办：{loadError}
                </p>
                <button type="button" onClick={() => void load()}>
                    重试
                </button>
            </main>
        );
    }

    return (
        <main className="todo-editor" aria-busy={busy}>
            <header className="todo-editor__header">
                <h1 className="todo-editor__title">{creating ? "新建待办" : "编辑待办"}</h1>
                <label className="todo-editor__completion">
                    <input
                        type="checkbox"
                        aria-label="完成待办"
                        checked={draft.completedAt !== null}
                        onChange={(event) => {
                            // 完成时刻由父任务保存命令落盘，这里只改草稿字段。
                            patch({ completedAt: event.currentTarget.checked ? (draft.completedAt ?? Date.now()) : null });
                        }}
                    />
                    <span>完成</span>
                </label>
                <span className="todo-editor__status" role="status" data-error={failure ? "" : undefined}>
                    {statusText(isDirty(draft, baseline), busy, Boolean(failure))}
                </span>
            </header>

            {failure && (
                <p role="alert" className="todo-editor__failure">
                    {failure}
                </p>
            )}
            {notice && (
                <p role="status" className="todo-editor__notice">
                    {notice}
                </p>
            )}

            <div className="todo-editor__body">
                <div className="todo-editor__field">
                    <label htmlFor="todo-title">任务标题 *</label>
                    <input
                        id="todo-title"
                        ref={titleInput}
                        value={draft.title}
                        maxLength={160}
                        onChange={(event) => patch({ title: event.currentTarget.value })}
                    />
                </div>

                <div className="todo-editor__pair">
                    <div className="todo-editor__field">
                        <span className="todo-editor__label" id="todo-severity-label">
                            等级
                        </span>
                        <div className="todo-editor__segments" role="group" aria-labelledby="todo-severity-label">
                            {SEVERITIES.map(([value, label]) => (
                                <button key={value} type="button" aria-pressed={draft.severity === value} onClick={() => patch({ severity: value })}>
                                    {label}
                                </button>
                            ))}
                        </div>
                    </div>
                    <div className="todo-editor__field">
                        <span className="todo-editor__label" id="todo-tags-label">
                            标签
                        </span>
                        <button
                            type="button"
                            className="todo-editor__tags"
                            aria-labelledby="todo-tags-label"
                            aria-label={tagButtonName(draft.tags)}
                            onClick={(event) => openTagPicker({ kind: "task" }, event.currentTarget)}
                        >
                            {/* 空标签时是浅色提示文案；有标签时按逗号列出，并在尾部保留常驻添加入口。 */}
                            {draft.tags.length ? (
                                <>
                                    <span className="todo-editor__tag-text">{tagText(draft.tags)}</span>
                                    <span className="todo-editor__tag-add-hint" aria-hidden="true">
                                        ＋ 标签
                                    </span>
                                </>
                            ) : (
                                <span className="todo-editor__tag-placeholder">添加标签</span>
                            )}
                        </button>
                    </div>
                </div>

                <div className="todo-editor__pair">
                    <div className="todo-editor__field">
                        <label htmlFor="todo-due">到期时间</label>
                        <div className="todo-editor__datetime">
                            <input
                                id="todo-due"
                                type="date"
                                aria-label="到期日期"
                                value={toLocalDate(draft.dueAt)}
                                onChange={(event) => {
                                    const dueAt = fromLocalDateTime(event.currentTarget.value, toLocalTime(draft.dueAt));
                                    // 到期从空变为有值且提醒为空时按偏好补默认提醒；手填过提醒后不再跟随。
                                    const remindAt =
                                        dueAt !== null && draft.remindAt === null && !remindTouched.current
                                            ? dueAt - prefs.defaultRemindMinutes * 60_000
                                            : draft.remindAt;
                                    patch({ dueAt, remindAt });
                                }}
                            />
                            <input
                                type="time"
                                aria-label="到期时刻"
                                value={toLocalTime(draft.dueAt)}
                                onChange={(event) => patch({ dueAt: fromLocalDateTime(toLocalDate(draft.dueAt), event.currentTarget.value) })}
                            />
                        </div>
                    </div>
                    <div className="todo-editor__field">
                        <label htmlFor="todo-remind">提醒时间</label>
                        <div className="todo-editor__datetime">
                            <input
                                id="todo-remind"
                                type="date"
                                aria-label="提醒日期"
                                value={toLocalDate(draft.remindAt)}
                                onChange={(event) => {
                                    remindTouched.current = true;
                                    patch({ remindAt: fromLocalDateTime(event.currentTarget.value, toLocalTime(draft.remindAt)) });
                                }}
                            />
                            <input
                                type="time"
                                aria-label="提醒时刻"
                                value={toLocalTime(draft.remindAt)}
                                onChange={(event) => {
                                    remindTouched.current = true;
                                    patch({ remindAt: fromLocalDateTime(toLocalDate(draft.remindAt), event.currentTarget.value) });
                                }}
                            />
                        </div>
                    </div>
                </div>

                <div className="todo-editor__field">
                    <label htmlFor="todo-content">任务内容</label>
                    <textarea
                        id="todo-content"
                        rows={4}
                        maxLength={CONTENT_MAX}
                        value={draft.content}
                        onChange={(event) => patch({ content: event.currentTarget.value })}
                    />
                </div>

                <section className="todo-editor__subtasks" aria-label="子任务">
                    <div className="todo-editor__subhead">
                        <h2>子任务</h2>
                        <span className="todo-editor__progress">
                            {draft.subtasks.filter((row) => row.done).length} / {draft.subtasks.length} 已完成
                        </span>
                    </div>
                    {draft.subtasks.length > 0 && (
                        <div className="todo-editor__columns" aria-hidden="true">
                            <span>完成</span>
                            <span>优先级</span>
                            <span>标题</span>
                            <span>到期时间</span>
                            <span>标签</span>
                            <span />
                        </div>
                    )}
                    <div className="todo-editor__rows">
                        {draft.subtasks.map((row) => (
                            <div key={row.key} className="todo-editor__row" data-done={row.done ? "true" : undefined}>
                                <input
                                    type="checkbox"
                                    aria-label={`完成子任务 ${row.title || "未命名"}`}
                                    checked={row.done}
                                    onChange={(event) => changeRow(row.key, { done: event.currentTarget.checked }, row.id !== null)}
                                />
                                <select
                                    aria-label="子任务优先级"
                                    value={row.severity}
                                    onChange={(event) => changeRow(row.key, { severity: event.currentTarget.value as TodoSeverity }, row.id !== null)}
                                >
                                    {SEVERITIES.map(([value, label]) => (
                                        <option key={value} value={value}>
                                            {label}
                                        </option>
                                    ))}
                                </select>
                                <input
                                    aria-label="子任务标题"
                                    placeholder="子任务标题"
                                    value={row.title}
                                    onChange={(event) => patchRow(row.key, { title: event.currentTarget.value })}
                                    onBlur={() => {
                                        if (row.id || row.title.trim()) void commitSubtasks();
                                    }}
                                />
                                <div className="todo-editor__datetime">
                                    <input
                                        type="date"
                                        aria-label="子任务到期日期"
                                        value={toLocalDate(row.dueAt)}
                                        onChange={(event) =>
                                            changeRow(row.key, { dueAt: fromLocalDateTime(event.currentTarget.value, toLocalTime(row.dueAt)) }, row.id !== null)
                                        }
                                    />
                                    <input
                                        type="time"
                                        aria-label="子任务到期时刻"
                                        value={toLocalTime(row.dueAt)}
                                        onChange={(event) =>
                                            changeRow(row.key, { dueAt: fromLocalDateTime(toLocalDate(row.dueAt), event.currentTarget.value) }, row.id !== null)
                                        }
                                    />
                                </div>
                                <button
                                    type="button"
                                    className="todo-editor__tags"
                                    aria-label={tagButtonName(row.tags)}
                                    onClick={(event) => openTagPicker({ kind: "subtask", key: row.key }, event.currentTarget)}
                                >
                                    {/* 与父任务同一个呈现规则：有标签时逗号分隔并在尾部保留常驻添加入口。 */}
                                    {row.tags.length ? (
                                        <>
                                            <span className="todo-editor__tag-text">{tagText(row.tags)}</span>
                                            <span className="todo-editor__tag-add-hint" aria-hidden="true">
                                                ＋ 标签
                                            </span>
                                        </>
                                    ) : (
                                        <span className="todo-editor__tag-placeholder">添加标签</span>
                                    )}
                                </button>
                                <button
                                    type="button"
                                    className="todo-editor__row-remove"
                                    data-button="icon"
                                    aria-label={`删除子任务 ${row.title || "未命名"}`}
                                    onClick={() => {
                                        const hadId = row.id !== null;
                                        update((current) => ({ ...current, subtasks: current.subtasks.filter((item) => item.key !== row.key) }));
                                        if (hadId) void commitSubtasks();
                                    }}
                                >
                                    ×
                                </button>
                            </div>
                        ))}
                    </div>
                    <button
                        type="button"
                        className="todo-editor__add-subtask"
                        onClick={() => {
                            if (draft.subtasks.length >= SUBTASK_LIMIT) {
                                setNotice(`最多添加 ${SUBTASK_LIMIT} 个子任务`);
                                return;
                            }
                            update((current) => ({ ...current, subtasks: [...current.subtasks, addSubtaskRow(current)] }));
                        }}
                    >
                        添加子任务
                    </button>
                </section>
            </div>

            <footer className="todo-editor__footer">
                {!creating && (
                    <button type="button" data-button="danger" disabled={busy} onClick={() => deleteDialog.current?.showModal()}>
                        删除待办
                    </button>
                )}
                <span className="todo-editor__spacer" />
                <button type="button" disabled={busy} onClick={() => void handleSave()}>
                    保存
                </button>
            </footer>

            {/* 删除父任务：二次确认，默认焦点在取消。 */}
            <dialog ref={deleteDialog} className="todo-editor__dialog" aria-labelledby="todo-delete-title">
                <h2 id="todo-delete-title">删除待办？</h2>
                <p className="todo-editor__dialog-text">「{draft.title}」和所有子任务将被删除，不能撤销。</p>
                <div className="todo-editor__actions">
                    <button type="button" autoFocus onClick={() => deleteDialog.current?.close()}>
                        取消
                    </button>
                    <button
                        type="button"
                        data-button="danger"
                        onClick={() => {
                            deleteDialog.current?.close();
                            void handleDelete();
                        }}
                    >
                        删除待办
                    </button>
                </div>
            </dialog>

            {/* 有未保存改动时的关闭确认。 */}
            <dialog ref={discardDialog} className="todo-editor__dialog" aria-labelledby="todo-discard-title">
                <h2 id="todo-discard-title">放弃未保存的更改？</h2>
                <p className="todo-editor__dialog-text">未保存的输入将丢失，已经保存的内容不受影响。</p>
                <div className="todo-editor__actions">
                    <button type="button" autoFocus onClick={() => discardDialog.current?.close()}>
                        取消
                    </button>
                    <button
                        type="button"
                        data-button="danger"
                        onClick={() => {
                            discardDialog.current?.close();
                            void closeWindow();
                        }}
                    >
                        放弃并关闭
                    </button>
                </div>
            </dialog>

            {tagTarget && (
                <TagPicker
                    title={tagTarget.kind === "task" ? "选择任务标签" : "选择子任务标签"}
                    library={library}
                    selected={selectedTags(tagTarget)}
                    limit={tagTarget.kind === "task" ? TASK_TAG_LIMIT : SUBTASK_TAG_LIMIT}
                    onToggle={(tag) => pickTag(tagTarget, tag)}
                    onCreate={async (tag) => setLibrary(await tagAdd(tag))}
                    notice={notice}
                    onClose={() => {
                        const wasSubtask = tagTarget.kind === "subtask";
                        setTagTarget(undefined);
                        setNotice("");
                        // 子任务标签在选择结束后随差异提交一次，避免每点一下都发命令。
                        if (wasSubtask && baselineRef.current) void commitSubtasks();
                    }}
                />
            )}
        </main>
    );
};

/** 标签选择器：从标签库多选，可新建；上限由父任务或子任务决定。 */
interface TagPickerProps {
    title: string;
    library: string[];
    selected: string[];
    limit: number;
    onToggle: (tag: string) => void;
    onCreate: (tag: string) => Promise<void>;
    notice: string;
    onClose: () => void;
}

/** 原生 dialog 管理焦点、Esc 与模态命中。 */
const TagPicker = ({ title, library, selected, limit, onToggle, onCreate, notice, onClose }: TagPickerProps) => {
    const dialog = useRef<HTMLDialogElement>(null);
    const input = useRef<HTMLInputElement>(null);
    const [problem, setProblem] = useState("");
    const [adding, setAdding] = useState(false);

    useEffect(() => {
        dialog.current?.showModal();
        input.current?.focus();
    }, []);

    /** 新建标签并立即选中；长度与重复按合同校验。 */
    const handleCreate = async () => {
        if (adding) return;
        const tag = input.current?.value.trim() ?? "";
        if (!tag || [...tag].length > 16) {
            setProblem("标签名称应为 1 至 16 个字符");
            input.current?.focus();
            return;
        }
        if (library.includes(tag)) {
            setProblem("该标签已在上方，可直接选择");
            return;
        }
        setAdding(true);
        try {
            await onCreate(tag);
            onToggle(tag);
            if (input.current) input.current.value = "";
            setProblem("");
        } catch (error) {
            setProblem(settingsErrorMessage(error));
        } finally {
            setAdding(false);
        }
    };

    return (
        <dialog
            ref={dialog}
            className="todo-editor__dialog todo-editor__tag-dialog"
            aria-label={title}
            onClose={onClose}
            // 原生 dialog 的遮罩点击同样命中 dialog 本身，只能按坐标区分：落在内容盒外即视为点遮罩。
            onPointerDown={(event: ReactPointerEvent<HTMLDialogElement>) => {
                if (isPointOutside(event.currentTarget.getBoundingClientRect(), event.clientX, event.clientY)) event.currentTarget.close();
            }}
        >
            <h2>{title}</h2>
            <p className="todo-editor__dialog-text">最多选择 {limit} 个标签。</p>
            <div className="todo-editor__tag-list">
                {library.map((tag) => (
                    <button key={tag} type="button" aria-pressed={selected.includes(tag)} onClick={() => onToggle(tag)}>
                        {tag}
                    </button>
                ))}
            </div>
            <div className="todo-editor__tag-add">
                <input
                    ref={input}
                    aria-label="新标签名称"
                    placeholder="新标签名称"
                    maxLength={32}
                    onKeyDown={(event) => {
                        if (event.key === "Enter" && !event.nativeEvent.isComposing) {
                            event.preventDefault();
                            void handleCreate();
                        }
                    }}
                />
                <button type="button" disabled={adding} onClick={() => void handleCreate()}>
                    添加标签
                </button>
            </div>
            {(problem || notice) && (
                <p role="status" className="todo-editor__notice">
                    {problem || notice}
                </p>
            )}
            <div className="todo-editor__actions">
                <button type="button" onClick={() => dialog.current?.close()}>
                    完成选择
                </button>
            </div>
        </dialog>
    );
};

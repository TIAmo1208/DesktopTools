import { useCallback, useEffect, useRef, useState } from "react";

import applicationIcon from "../../../resources/application.png";
import settingsBackIcon from "../../../resources/settings-back.svg?raw";
import settingsChevronIcon from "../../../resources/settings-chevron-right.svg?raw";
import settingsCloseIcon from "../../../resources/settings-close.svg?raw";
import settingsDiagnosticsIcon from "../../../resources/settings-diagnostics.svg?raw";
import settingsDoubleClickIcon from "../../../resources/settings-double-click.svg?raw";
import settingsFolderOpenIcon from "../../../resources/settings-folder-open.svg?raw";
import settingsGridIcon from "../../../resources/settings-grid.svg?raw";
import settingsHouseIcon from "../../../resources/settings-house.svg?raw";
import settingsInfoIcon from "../../../resources/info.svg?raw";
import settingsIslandIcon from "../../../resources/settings-island.svg?raw";
import settingsLogIcon from "../../../resources/settings-log.svg?raw";
import settingsMaximizeIcon from "../../../resources/settings-maximize.svg?raw";
import settingsMenuIcon from "../../../resources/settings-menu.svg?raw";
import settingsMinimizeIcon from "../../../resources/settings-minimize.svg?raw";
import settingsMonitorIcon from "../../../resources/settings-monitor.svg?raw";
import settingsPaletteIcon from "../../../resources/settings-palette.svg?raw";
import settingsPerformanceIcon from "../../../resources/settings-performance.svg?raw";
import settingsPluginIcon from "../../../resources/settings-plugin.svg?raw";
import settingsPowerIcon from "../../../resources/settings-power.svg?raw";
import settingsRefreshIcon from "../../../resources/settings-refresh.svg?raw";
import settingsWorkspaceIcon from "../../../resources/settings-workspace.svg?raw";
import { getDesktopHostSnapshot } from "../../bridge/desktopHost";
import { getSettings, openLogs, resolvedConfigDirectory, savePreferences, setAutostart, settingsErrorMessage } from "../../bridge/settings";
import { applyWorkspaceCommand, getWorkspaceSnapshot, listenWorkspaceSnapshots } from "../../bridge/workspace";
import type { DesktopHostSnapshot, TakeoverPhase } from "../../contracts/desktopHost";
import type { ApplicationPreferences, SettingsSnapshot } from "../../contracts/settings";
import type { WorkspaceCommand, WorkspaceSnapshot } from "../../contracts/workspace";
import { usePreferences } from "../../app/preferences/PreferencesProvider";
import { AppearanceSettings } from "./appearance/AppearanceSettings";
import { applyThemeSelection } from "./appearance/applyThemeSelection";
import type { ComponentManifest } from "../../contracts/component";
import { GridSettings } from "./grid/GridSettings";
import { FeatureSettings } from "./features/FeatureSettings";
import { IslandSettings } from "./island/IslandSettingsPage";
import { PluginSettingsPage } from "./plugins/PluginSettingsPage";
import { UiParamSettings } from "./ui/UiParamSettings";
import { SettingsSwitch } from "./ui/SettingsSwitch";
import { SettingsInfo } from "./ui/SettingsInfo";
import { invokeRuntime } from "../../bridge/runtime";
import { MessageNotificationHost } from "../notifications/MessageNotificationHost";
import { publishMessage } from "../notifications/messageNotification";
import "./SettingsPage.css";

// 设置页图标统一取 resources 下的 Lucide SVG，不再使用系统图标字体。
const PAGES = [
    { id: "general", label: "常规", icon: settingsHouseIcon },
    { id: "appearance", label: "外观", icon: settingsPaletteIcon },
    { id: "features", label: "功能格子", icon: settingsGridIcon },
    { id: "island", label: "浮岛", icon: settingsIslandIcon },
    { id: "plugins", label: "插件", icon: settingsPluginIcon },
    { id: "params", label: "卡片参数", icon: settingsGridIcon },
    { id: "performance", label: "性能", icon: settingsPerformanceIcon },
    { id: "diagnostics", label: "诊断与维护", icon: settingsDiagnosticsIcon },
    { id: "about", label: "关于", icon: settingsInfoIcon },
] as const;

// 宿主实际阶段对应的用户可见状态。
const PHASE_LABELS: Record<TakeoverPhase, string> = {
    starting: "启动中",
    ready: "已就绪",
    committing: "接管中",
    committed: "运行中",
    failed: "恢复处理中",
    restored: "已恢复系统桌面",
};

/** 设置窗口页面及真实配置操作，不装配桌面工作区交互。 */
export const SettingsPage = () => {
    const {
        preferences: authoritativePreferences,
        failure: preferencesFailure,
        onPreferences,
        reducedMotion,
        animationsEnabled,
    } = usePreferences(); // 当前窗口共用的权威偏好及系统动画限制。
    const [page, setPage] = useState<(typeof PAGES)[number]["id"]>("general"); // 当前设置导航页面。
    const [collapsed, setCollapsed] = useState(false); // 窄侧栏状态。
    const [gridDetail, setGridDetail] = useState<"desktopGrid" | "fenceGrid">(); // 外观下当前打开的网格二级菜单。
    const [snapshot, setSnapshot] = useState<SettingsSnapshot>(); // Windows 启动状态与构建版本。
    const [host, setHost] = useState<DesktopHostSnapshot>(); // 最近读取的实际宿主状态。
    const [workspace, setWorkspace] = useState<WorkspaceSnapshot>(); // 当前工作区映射快照。
    const [busy, setBusy] = useState(false); // 配置变更的控件禁用状态。
    const [commandFailure, setCommandFailure] = useState<{ message: string; retry: () => void }>(); // 页面内错误与就地重试。
    const [directoryDraft, setDirectoryDraft] = useState<string>(); // 尚未保存的配置目录输入。
    const [resolvedDirectory, setResolvedDirectory] = useState<string>(); // 本次启动实际使用的配置目录。
    const [optimistic, setOptimistic] = useState<ApplicationPreferences>(); // 乐观偏好层：控件先反馈用户意图，保存结果落地后清掉。
    const preferences = optimistic ?? authoritativePreferences; // 页面渲染统一走乐观层，权威偏好只在保存收敛后接管。
    const pending = useRef(false); // 阻止同一事件循环中的重复命令。
    const leaveGuard = useRef<((action: () => void) => void) | undefined>(undefined); // 子页未保存草稿的导航保护。
    const requestRevision = useRef(0); // 防止较早的加载结果覆盖更新后的设置。
    const authoritativeRef = useRef(authoritativePreferences); // 最近一次由上下文确认的权威偏好。
    authoritativeRef.current = authoritativePreferences;
    const lastSavedRef = useRef(authoritativePreferences); // 最近一次确认落盘的偏好，含被更新意图超越的中间结果。
    const draftRef = useRef<ApplicationPreferences | undefined>(undefined); // 尚未落盘的最新偏好草稿。
    const draftRevision = useRef(0); // 每次用户偏好意图递增，用来丢弃迟到的保存结果。
    const savingRef = useRef(false); // 偏好串行保存是否正在进行。
    const dirtyRef = useRef(false); // 是否还有比最近一次保存更新的草稿。
    const idleWaitersRef = useRef<(() => void)[]>([]); // 等待偏好保存收敛的重命令。
    const title = PAGES.find((entry) => entry.id === page)!.label; // 当前页面可见标题。

    // 偏好已与权威上下文对齐且没有待保存草稿时，记下最新的落盘结果。
    useEffect(() => {
        if (!savingRef.current && !dirtyRef.current && !draftRef.current) lastSavedRef.current = authoritativePreferences;
    }, [authoritativePreferences]);

    // 卸载时唤醒等待中的命令，避免悬空的 Promise 阻塞窗口销毁。
    useEffect(
        () => () => {
            for (const resolve of idleWaitersRef.current.splice(0)) resolve();
        },
        [],
    );

    /** 使用 WebView2 原生视图过渡切换设置分类，关闭动画时直接更新。 */
    const handlePageChange = (next: (typeof PAGES)[number]["id"]) => {
        if (next === page && gridDetail === undefined) return;
        const update = () => {
            setPage(next);
            setGridDetail(undefined);
        };
        if (leaveGuard.current) {
            leaveGuard.current(update);
            return;
        }
        if (!animationsEnabled) {
            update();
            return;
        }
        document.startViewTransition(update);
    };

    /** 重新读取 Windows 实际启动状态，同时刷新诊断信息。 */
    const handleRefresh = useCallback(async () => {
        if (pending.current) return;
        const revision = ++requestRevision.current; // 本轮读取的有效序号。
        try {
            const next = await getSettings(); // 后端提供的实际配置状态。
            if (revision !== requestRevision.current) return;
            setSnapshot(next);
            onPreferences(next.preferences);
        } catch (error: unknown) {
            if (revision === requestRevision.current) publishMessage({ type: "error", content: settingsErrorMessage(error), source: "settings" });
        }
        try {
            const next = await getDesktopHostSnapshot(); // 后端当前桌面运行状态。
            if (revision !== requestRevision.current) return;
            setHost(next);
        } catch (error: unknown) {
            if (revision === requestRevision.current) publishMessage({ type: "error", content: settingsErrorMessage(error), source: "settings-host" });
        }
    }, [onPreferences]);

    useEffect(() => {
        let active = true;
        const handleSnapshot = (next: WorkspaceSnapshot) => {
            if (active) setWorkspace(next);
        };
        const handleFailure = (error: unknown) => {
            if (active) publishMessage({ type: "error", content: settingsErrorMessage(error), source: "settings-workspace" });
        };
        const subscription = listenWorkspaceSnapshots(handleSnapshot, handleFailure);
        void subscription.catch(handleFailure);
        void getWorkspaceSnapshot().then(handleSnapshot).catch(handleFailure);
        return () => {
            active = false;
            void subscription.then((unlisten) => unlisten()).catch(() => undefined);
        };
    }, []);

    useEffect(() => {
        void handleRefresh();
        /** 托盘恢复设置窗口时重新读取系统配置。 */
        const handleFocus = () => {
            void handleRefresh();
        };
        window.addEventListener("focus", handleFocus);
        return () => {
            requestRevision.current++;
            window.removeEventListener("focus", handleFocus);
        };
    }, [handleRefresh]);

    useEffect(() => {
        let alive = true; // 卸载后忽略迟到结果。
        void resolvedConfigDirectory()
            .then((path) => alive && setResolvedDirectory(path))
            .catch(() => undefined);
        return () => {
            alive = false;
        };
    }, []);

    /** 复制当前配置目录；剪贴板不可用时提示手动复制。 */
    const handleCopyConfigDirectory = () => {
        const path = directoryDraft?.trim() || resolvedDirectory || preferences?.configDirectory || ""; // 草稿优先，其次是本次生效路径。
        const clipboard = navigator.clipboard; // 只有安全上下文才提供。
        const failed = () => publishMessage({ type: "error", content: "复制失败，请手动选择路径", source: "settings" });
        if (!clipboard) {
            failed();
            return;
        }
        void clipboard.writeText(path).then(() => publishMessage({ type: "success", content: "已复制配置目录", source: "settings" }), failed);
    };

    useEffect(() => {
        if (preferencesFailure) publishMessage({ type: "error", content: preferencesFailure, source: "settings-preferences" });
    }, [preferencesFailure]);

    /** 串行执行设置命令，只在后端成功后更新控件。 */
    const handleCommand = async (command: () => Promise<void>) => {
        if (pending.current) return;
        pending.current = true;
        requestRevision.current++;
        setBusy(true);
        try {
            await command();
            setCommandFailure(undefined);
        } catch (error: unknown) {
            const message = settingsErrorMessage(error); // 同一原因同时进页面内错误与外层消息。
            setCommandFailure({ message, retry: () => void handleCommand(command) });
            publishMessage({ type: "error", content: message, source: "settings-command" });
        } finally {
            pending.current = false;
            setBusy(false);
        }
    };

    /** 等待偏好保存收敛；没有待保存草稿时立即完成。 */
    const settlePreferences = useCallback(
        () =>
            new Promise<void>((resolve) => {
                if (!savingRef.current && !dirtyRef.current) resolve();
                else idleWaitersRef.current.push(resolve);
            }),
        [],
    );

    /** 串行保存最新偏好草稿：保存期间继续收集用户意图，只采纳与最新草稿一致的权威结果。 */
    const flushPreferences = useCallback(async () => {
        if (savingRef.current) return;
        savingRef.current = true;
        requestRevision.current++; // 让更早的读取结果失效。
        try {
            while (dirtyRef.current) {
                dirtyRef.current = false;
                const revision = draftRevision.current; // 本次保存对应的草稿序号。
                const candidate = draftRef.current; // 本次要保存的完整偏好。
                const base = authoritativeRef.current; // 后端当前已知的权威偏好。
                if (!candidate || !base) break;
                try {
                    const saved = await savePreferences(candidate);
                    lastSavedRef.current = saved; // 即使被更新意图超越，后端也已经落盘这份结果。
                    if (revision !== draftRevision.current) continue; // 保存期间又有新意图：丢弃迟到结果，继续保存最新草稿。
                    requestRevision.current++;
                    draftRef.current = undefined;
                    setOptimistic(undefined);
                    setCommandFailure(undefined);
                    onPreferences(saved);
                } catch (error: unknown) {
                    requestRevision.current++;
                    const message = settingsErrorMessage(error); // 同一原因同时进页面内错误与外层消息。
                    const failed = candidate; // 失败草稿留给就地重试。
                    draftRef.current = undefined;
                    draftRevision.current++;
                    dirtyRef.current = false;
                    setOptimistic(undefined);
                    const rollback = lastSavedRef.current ?? base; // 回滚到后端最近一次已知落盘结果。
                    lastSavedRef.current = rollback;
                    if (rollback && rollback !== authoritativeRef.current) onPreferences(rollback);
                    setCommandFailure({
                        message,
                        retry: () => {
                            draftRef.current = failed;
                            draftRevision.current++;
                            dirtyRef.current = true;
                            setOptimistic(failed);
                            setCommandFailure(undefined);
                            requestRevision.current++;
                            void flushPreferences();
                        },
                    });
                    publishMessage({ type: "error", content: message, source: "settings-command" });
                    return;
                }
            }
        } finally {
            savingRef.current = false;
            if (!dirtyRef.current) {
                for (const resolve of idleWaitersRef.current.splice(0)) resolve();
            }
        }
    }, [onPreferences]);

    /** 立即把单项修改放进乐观层，再串行保存完整偏好；普通偏好保存不占全局 busy。 */
    const handlePreferences = useCallback(
        (patch: Partial<ApplicationPreferences>) => {
            const base = draftRef.current ?? lastSavedRef.current ?? authoritativeRef.current;
            if (!base) return;
            const next = { ...base, ...patch }; // 浅合并单控补丁，其余字段保持用户最新草稿。
            draftRef.current = next;
            draftRevision.current++;
            dirtyRef.current = true;
            setOptimistic(next);
            setCommandFailure(undefined);
            requestRevision.current++;
            void flushPreferences();
        },
        [flushPreferences],
    );

    /** 主题选择沿用同一 busy、错误提示与权威偏好回写链；先等偏好保存收敛，避免并发写入互相覆盖。 */
    const handleThemeSelection = (manifest: ComponentManifest | null) => {
        void handleCommand(async () => {
            await settlePreferences();
            const base = draftRef.current ?? lastSavedRef.current ?? authoritativeRef.current;
            if (!base) return;
            const saved = await applyThemeSelection(base, manifest, savePreferences);
            lastSavedRef.current = saved;
            onPreferences(saved);
        });
    };

    const handleWorkspaceCommand = async (command: WorkspaceCommand) => {
        const monitorId = host?.hosts[0]?.monitor.id;
        if (!monitorId) {
            publishMessage({ type: "error", content: "桌面宿主尚未就绪", source: "settings-workspace" });
            return;
        }
        try {
            await applyWorkspaceCommand(monitorId, command);
            publishMessage({
                type: "success",
                content:
                    command.type === "remove-folder-portal"
                        ? "文件夹映射已移除"
                        : command.type === "remap-folder-portal"
                          ? "文件夹映射路径已更新"
                          : "文件夹映射已创建",
                source: "settings-workspace",
            });
        } catch (error: unknown) {
            publishMessage({ type: "error", content: settingsErrorMessage(error), source: "settings-workspace" });
        }
    };

    const handleCreateCollectBox = async () => {
        await handleCommand(async () => {
            await invokeRuntime("create_collect_box");
            publishMessage({ type: "success", content: "收集箱已创建", source: "settings-workspace" });
        });
    };

    /** 开启限量为 1 的功能格子：后端写开关并在桌面没有格子时补建一个，成功后重读偏好与工作区。 */
    const handleEnableFeature = async (componentId: string) => {
        try {
            await invokeRuntime("enable_feature", { componentId });
        } catch (error: unknown) {
            publishMessage({ type: "error", content: settingsErrorMessage(error), source: "settings-workspace" });
            return false;
        }
        await handleRefresh();
        return true;
    };

    /** 文件夹映射的添加按钮：选目录后在桌面创建映射格子。 */
    const handleCreateFolderPortal = async () => {
        const rootPath = await chooseFolderPortalDirectory();
        if (!rootPath) return;
        await handleWorkspaceCommand({ type: "create-folder-portal", rootPath, bounds: { left: 24, top: 24, width: 360, height: 280 } });
    };

    /** 功能格子二级标题行的“添加格子到桌面”；复用后端统一创建入口与既有格子开关。 */
    const handleCreateTile = async (componentId: string) => {
        await handleCommand(async () => {
            await invokeRuntime("create_tile_to_desktop", { componentId });
            publishMessage({ type: "success", content: "格子已添加到桌面", source: "settings-workspace" });
        });
    };

    const chooseFolderPortalDirectory = async () => {
        try {
            const selected = await invokeRuntime<unknown>("choose_folder_portal_directory");
            if (selected === null) return null;
            if (typeof selected !== "string" || !selected) throw new Error("选择目录返回数据无效");
            return selected;
        } catch (error: unknown) {
            publishMessage({ type: "error", content: settingsErrorMessage(error), source: "settings-folder-chooser" });
            return null;
        }
    };

    return (
        <div className={`settings${collapsed ? " settings--collapsed" : ""}`}>
            <header
                className="settings__titlebar"
                onMouseDown={(event) => {
                    if (event.button === 0 && event.target instanceof Element && !event.target.closest("button"))
                        void invokeRuntime("control_settings_window", { action: event.detail === 2 ? "maximize" : "drag" }).catch((error) =>
                            publishMessage({ type: "error", content: settingsErrorMessage(error), source: "settings-window" }),
                        );
                }}
            >
                <div className="settings__window-controls">
                    {(
                        [
                            ["minimize", "最小化", settingsMinimizeIcon],
                            ["maximize", "最大化或还原", settingsMaximizeIcon],
                            ["close", "关闭设置", settingsCloseIcon],
                        ] as const
                    ).map(([action, label, icon]) => (
                        <button
                            key={action}
                            type="button"
                            title={label}
                            aria-label={label}
                            onClick={() =>
                                void invokeRuntime("control_settings_window", { action }).catch((error) =>
                                    publishMessage({ type: "error", content: settingsErrorMessage(error), source: "settings-window" }),
                                )
                            }
                        >
                            <span className="settings__window-icon" aria-hidden="true" dangerouslySetInnerHTML={{ __html: icon }} />
                        </button>
                    ))}
                </div>
            </header>
            <aside className="settings__sidebar">
                <div className="settings__brand">
                    <img src={applicationIcon} alt="" width="20" height="20" />
                    <span>Desktop Tools</span>
                </div>
                <button
                    type="button"
                    className="settings__navigation-toggle"
                    title={collapsed ? "展开导航" : "收起导航"}
                    aria-label={collapsed ? "展开导航" : "收起导航"}
                    aria-expanded={!collapsed}
                    onClick={() => setCollapsed(!collapsed)}
                    data-button="secondary"
                >
                    <span className="settings__icon settings__icon--svg" aria-hidden="true" dangerouslySetInnerHTML={{ __html: settingsMenuIcon }} />
                </button>
                <nav className="settings__navigation" aria-label="设置分类">
                    {PAGES.map((entry) => (
                        <button
                            key={entry.id}
                            type="button"
                            className="settings__navigation-item"
                            aria-current={page === entry.id ? "page" : undefined}
                            title={entry.label}
                            aria-label={entry.label}
                            onClick={() => handlePageChange(entry.id)}
                            data-button="row-hit"
                        >
                            <span className="settings__icon settings__icon--svg" aria-hidden="true" dangerouslySetInnerHTML={{ __html: entry.icon }} />
                            <span className="settings__navigation-label">{entry.label}</span>
                        </button>
                    ))}
                </nav>
            </aside>
            <main className="settings__content" aria-labelledby="settings-title" aria-busy={busy}>
                <div className="settings__body">
                    {page === "appearance" && gridDetail ? (
                        <div className="settings__heading">
                            <button
                                className="settings__back"
                                type="button"
                                title="返回外观"
                                aria-label="返回外观"
                                onClick={() => setGridDetail(undefined)}
                                data-button="icon"
                            >
                                <span className="settings__icon settings__icon--svg" aria-hidden="true" dangerouslySetInnerHTML={{ __html: settingsBackIcon }} />
                            </button>
                            <h1 id="settings-title">{gridDetail === "desktopGrid" ? "桌面网格" : "围栏内网格"}</h1>
                        </div>
                    ) : (
                        // 功能格子二级页自己渲染二级标题，外壳标题由 FeatureSettings 的样式按视觉隐藏但保留可访问名。
                        <h1 id="settings-title">{title}</h1>
                    )}
                    {!snapshot && (
                        <p className="settings__status" role="status">
                            正在读取设置…
                        </p>
                    )}
                    {commandFailure && (
                        <div className="settings__error" role="alert">
                            <span>{commandFailure.message}</span>
                            <button className="settings__button" type="button" disabled={busy} onClick={commandFailure.retry} data-button="secondary">
                                重试
                            </button>
                        </div>
                    )}
                    {page === "general" && (
                        <div className="settings__rows settings__groups">
                            <section className="settings__group" aria-labelledby="general-startup-title">
                                <h2 className="settings__group-title" id="general-startup-title">
                                    启动与交互
                                </h2>
                                <div className="settings__row">
                                <span className="settings__icon settings__icon--svg" aria-hidden="true" dangerouslySetInnerHTML={{ __html: settingsPowerIcon }} />
                                <label className="settings__row-title" htmlFor="autostart">
                                    开机自动启动
                                </label>
                                <SettingsSwitch
                                    id="autostart"
                                    label="开机自动启动"
                                    checked={snapshot?.autostart ?? false}
                                    disabled={busy || !snapshot}
                                    onChange={(enabled) => {
                                        void handleCommand(async () => {
                                            const actual = await setAutostart(enabled); // Windows 回读的真实开机启动状态。
                                            setSnapshot((current) => (current ? { ...current, autostart: actual } : current));
                                        });
                                    }}
                                />
                            </div>
                                <div className="settings__row">
                                <span
                                    className="settings__icon settings__icon--svg"
                                    aria-hidden="true"
                                    dangerouslySetInnerHTML={{ __html: settingsDoubleClickIcon }}
                                />
                                <label className="settings__row-title" htmlFor="double-click">
                                    双击打开项目
                                </label>
                                <SettingsSwitch
                                    id="double-click"
                                    label="双击打开项目"
                                    checked={preferences?.doubleClickToOpen ?? true}
                                    disabled={busy || !preferences}
                                    onChange={(checked) => handlePreferences({ doubleClickToOpen: checked })}
                                />
                            </div>
                            </section>
                            <section className="settings__group" aria-labelledby="general-data-title">
                                <h2 className="settings__group-title" id="general-data-title">
                                    数据位置
                                </h2>
                                <form
                                className="settings__row settings__directory"
                                onSubmit={(event) => {
                                    event.preventDefault();
                                    if (!preferences || directoryDraft === undefined) return;
                                    void handleCommand(async () => {
                                        await settlePreferences();
                                        const base = draftRef.current ?? lastSavedRef.current ?? authoritativeRef.current;
                                        if (!base) return;
                                        const saved = await savePreferences({ ...base, configDirectory: directoryDraft.trim() });
                                        lastSavedRef.current = saved;
                                        onPreferences(saved);
                                        setDirectoryDraft(undefined);
                                    });
                                }}
                            >
                                <span className="settings__row-title" title={directoryDraft ?? preferences?.configDirectory}>
                                    配置目录（下次启动生效）
                                    <span className="settings__directory-path">
                                        {directoryDraft ?? preferences?.configDirectory ?? "%APPDATA%\\TIAmo\\DesktopTools"}
                                    </span>
                                </span>
                                <button
                                    type="button"
                                    className="settings__button settings__icon-button"
                                    title="复制配置目录"
                                    aria-label="复制配置目录"
                                    disabled={busy || !preferences}
                                    onClick={handleCopyConfigDirectory}
                                    data-button="icon"
                                >
                                    <span className="settings__directory-icon settings__directory-icon--copy" aria-hidden="true" />
                                </button>
                                <button
                                    type="button"
                                    className="settings__button settings__icon-button"
                                    title="选择配置目录"
                                    aria-label="选择配置目录"
                                    disabled={busy || !preferences}
                                    onClick={() =>
                                        void handleCommand(async () => {
                                            const selected = await invokeRuntime<unknown>("choose_config_directory"); // 原生弹窗选中路径，取消返回 null。
                                            if (selected === null) return;
                                            if (typeof selected !== "string" || !selected) throw new Error("选择目录返回数据无效");
                                            setDirectoryDraft(selected);
                                        })
                                    }
                                    data-button="icon"
                                >
                                    <span className="settings__directory-icon settings__directory-icon--folder" aria-hidden="true" />
                                </button>
                                <button
                                    type="button"
                                    className="settings__button settings__icon-button"
                                    title="恢复默认目录"
                                    aria-label="恢复默认目录"
                                    disabled={busy || !preferences}
                                    onClick={() => setDirectoryDraft("%APPDATA%\\TIAmo\\DesktopTools")}
                                    data-button="icon"
                                >
                                    <span className="settings__directory-icon settings__directory-icon--reset" aria-hidden="true" />
                                </button>
                                <button
                                    type="submit"
                                    className="settings__button"
                                    disabled={busy || !preferences || directoryDraft === undefined || !directoryDraft.trim()}
                                    data-button="secondary"
                                >
                                    保存
                                </button>
                            </form>
                            </section>
                        </div>
                    )}
                    {page === "appearance" && !gridDetail && (
                        <div className="settings__rows settings__groups">
                            <AppearanceSettings
                                preferences={preferences}
                                disabled={busy}
                                onPreferences={handlePreferences}
                                onThemeSelection={handleThemeSelection}
                            />
                            <section className="settings__group" aria-labelledby="appearance-workspace-title">
                                <h2 className="settings__group-title" id="appearance-workspace-title">
                                    桌面工作区
                                </h2>
                                {(
                                    [
                                        ["desktopGrid", "桌面网格"],
                                        ["fenceGrid", "围栏内网格"],
                                    ] as const
                                ).map(([kind, label]) => (
                                    <button
                                        key={kind}
                                        className="settings__row settings__row--link"
                                        type="button"
                                        onClick={() => setGridDetail(kind)}
                                        data-button="row-hit"
                                    >
                                        <span className="settings__row-title">{label}</span>
                                        <span
                                            className="settings__icon settings__icon--svg"
                                            aria-hidden="true"
                                            dangerouslySetInnerHTML={{ __html: settingsChevronIcon }}
                                        />
                                    </button>
                                ))}
                            </section>
                        </div>
                    )}
                    {page === "appearance" && gridDetail && (
                        <GridSettings key={gridDetail} kind={gridDetail} preferences={preferences} disabled={busy} onPreferences={handlePreferences} />
                    )}
                    {page === "features" && (
                        <FeatureSettings
                            preferences={preferences}
                            disabled={busy}
                            debugBuild={snapshot?.debugBuild ?? false}
                            onPreferences={handlePreferences}
                            workspace={workspace}
                            onWorkspaceCommand={handleWorkspaceCommand}
                            onChooseFolder={chooseFolderPortalDirectory}
                            onCreateCollectBox={handleCreateCollectBox}
                            onCreateTile={handleCreateTile}
                            onEnableFeature={handleEnableFeature}
                            onCreateFolderPortal={handleCreateFolderPortal}
                            leaveGuard={leaveGuard}
                        />
                    )}
                    {page === "island" && <IslandSettings preferences={preferences} disabled={busy || !preferences} onPreferences={handlePreferences} />}
                    {page === "plugins" && <PluginSettingsPage preferences={preferences} disabled={busy || !preferences} onPreferences={handlePreferences} />}
                    {page === "params" && <UiParamSettings preferences={preferences} disabled={busy || !preferences} onPreferences={handlePreferences} />}
                    {page === "performance" && (
                        <div className="settings__rows settings__groups">
                            <div className="settings__group" role="group" aria-label="刷新">
                                {(
                                    [
                                        ["pauseOnFullscreen", "有应用全屏、最大化时暂停刷新", "仅暂停被前台窗口完全覆盖的显示器"],
                                        ["pauseOnFocus", "有应用获取焦点时暂停刷新", "其他应用在前台时暂停全部桌面；可见桌面内容也会停止更新"],
                                    ] as const
                                ).map(([key, label, description]) => (
                                    <div className="settings__row" key={key}>
                                        <span className="settings__row-title settings__row-title--inline">
                                            <label htmlFor={key}>{label}</label>
                                            <SettingsInfo label={label} description={description} />
                                        </span>
                                        <SettingsSwitch
                                            id={key}
                                            label={label}
                                            checked={preferences?.[key] ?? false}
                                            disabled={busy || !preferences}
                                            onChange={(checked) => handlePreferences({ [key]: checked })}
                                        />
                                    </div>
                                ))}
                            </div>
                            <div className="settings__group" role="group" aria-label="动画">
                                <p className="settings__status">
                                    只决定布局切换与状态过渡是否播放；圆角、字体、字号和强调色在「外观」里改。
                                </p>
                                <div className="settings__row">
                                    <span className="settings__row-title settings__row-title--inline">
                                        <label htmlFor="follow-system-reduced-motion">跟随系统减少动态效果控制</label>
                                        <SettingsInfo label="跟随系统减少动态效果控制" description="开启时由 Windows 减少动态效果设置控制实际动画。" />
                                    </span>
                                    <SettingsSwitch
                                        id="follow-system-reduced-motion"
                                        label="跟随系统减少动态效果控制"
                                        checked={preferences?.followSystemReducedMotion ?? true}
                                        disabled={busy || !preferences}
                                        onChange={(checked) => handlePreferences({ followSystemReducedMotion: checked })}
                                    />
                                </div>
                                <div className="settings__row">
                                    <span className="settings__row-title settings__row-title--inline">
                                        <label htmlFor="interface-animations">界面动画</label>
                                        <SettingsInfo label="界面动画" description="未跟随系统减少动态效果时，启用布局切换与状态过渡动画" />
                                    </span>
                                    <SettingsSwitch
                                        id="interface-animations"
                                        label="界面动画"
                                        checked={preferences?.interfaceAnimations ?? true}
                                        disabled={busy || !preferences || (preferences?.followSystemReducedMotion ?? true)}
                                        onChange={(checked) => handlePreferences({ interfaceAnimations: checked })}
                                    />
                                </div>
                                {(preferences?.followSystemReducedMotion ?? true) && reducedMotion && (
                                    <p className="settings__status" role="status">
                                        系统已启用减少动态效果，当前动画已关闭
                                    </p>
                                )}
                            </div>
                        </div>
                    )}
                    {page === "diagnostics" && (
                        <div className="settings__rows">
                            <section className="settings__group" aria-labelledby="diagnostics-runtime-title">
                                <h2 className="settings__group-title" id="diagnostics-runtime-title">
                                    运行状态
                                </h2>
                                <div className="settings__row">
                                    <span
                                        className="settings__icon settings__icon--svg"
                                        aria-hidden="true"
                                        dangerouslySetInnerHTML={{ __html: settingsWorkspaceIcon }}
                                    />
                                    <span className="settings__row-title">桌面工作区</span>
                                    <span className="settings__value">{host ? PHASE_LABELS[host.phase] : "未获取"}</span>
                                </div>
                                <div className="settings__row">
                                    <span className="settings__icon settings__icon--svg" aria-hidden="true" dangerouslySetInnerHTML={{ __html: settingsMonitorIcon }} />
                                    <span className="settings__row-title">显示器</span>
                                    <span className="settings__value">{host ? `${host.hosts.length} 台` : "未获取"}</span>
                                </div>
                                {host && host.hosts.length > 0 && (
                                    <ul className="settings__list">
                                        {host.hosts.map((entry) => (
                                            <li className="settings__row" key={entry.monitor.id}>
                                                <span
                                                    className="settings__icon settings__icon--svg"
                                                    aria-hidden="true"
                                                    dangerouslySetInnerHTML={{ __html: settingsMonitorIcon }}
                                                />
                                                <span className="settings__row-title">{entry.monitor.name}</span>
                                                <span className="settings__value">
                                                    {entry.monitor.width} × {entry.monitor.height} · {Math.round(entry.monitor.scaleFactor * 100)}%
                                                </span>
                                            </li>
                                        ))}
                                    </ul>
                                )}
                            </section>
                            <section className="settings__group" aria-labelledby="diagnostics-maintenance-title">
                                <h2 className="settings__group-title" id="diagnostics-maintenance-title">
                                    维护
                                </h2>
                                <div className="settings__row">
                                    <span className="settings__icon settings__icon--svg" aria-hidden="true" dangerouslySetInnerHTML={{ __html: settingsLogIcon }} />
                                    <span className="settings__row-title">应用日志</span>
                                    <button
                                        type="button"
                                        className="settings__button"
                                        disabled={busy}
                                        onClick={() => void handleCommand(openLogs)}
                                        data-button="secondary"
                                    >
                                        <span
                                            className="settings__icon settings__icon--svg"
                                            aria-hidden="true"
                                            dangerouslySetInnerHTML={{ __html: settingsFolderOpenIcon }}
                                        />
                                        打开目录
                                    </button>
                                </div>
                                <button
                                    type="button"
                                    className="settings__button settings__refresh"
                                    disabled={busy}
                                    onClick={() => void handleRefresh()}
                                    data-button="secondary"
                                >
                                    <span className="settings__icon settings__icon--svg" aria-hidden="true" dangerouslySetInnerHTML={{ __html: settingsRefreshIcon }} />
                                    刷新状态
                                </button>
                            </section>
                        </div>
                    )}
                    {page === "about" && (
                        <section className="settings__about" aria-labelledby="about-product-title">
                            <h2 className="settings__group-title" id="about-product-title">
                                产品信息
                            </h2>
                            <img src={applicationIcon} alt="" width="64" height="64" />
                            <p className="settings__about-name">Desktop Tools</p>
                            <dl>
                                <dt>版本</dt>
                                <dd>{snapshot?.version ?? "未获取"}</dd>
                                <dt>平台</dt>
                                <dd>Windows</dd>
                            </dl>
                        </section>
                    )}
                </div>
            </main>
            <MessageNotificationHost />
        </div>
    );
};

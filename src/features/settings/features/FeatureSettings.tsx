import { useEffect, useRef, useState, type RefObject } from "react";
import { prefsGet, prefsSet, tagAdd, tagList, tagRemove } from "../../../bridge/todo";
import type { TodoPrefs } from "../../../contracts/todo";
import { WeatherSettings } from "../weather/WeatherSettings";
import { listAudioOutputDevices, listenAudioDeviceChanges, setAudioDeviceWatch } from "../../../bridge/audio";
import type { AudioOutputDevice } from "../../../contracts/audio";
import { islandAnchorVisible, type ApplicationPreferences } from "../../../contracts/settings";
import type { FolderPortalInstance, WorkspaceCommand, WorkspaceSnapshot } from "../../../contracts/workspace";
import { SettingsSwitch } from "../ui";
import { MusicLyricsRow, MusicSpectrumBarsRow, MusicSpectrumFpsRow, MusicSpectrumRow } from "../ui";
import plusIcon from "../../../../resources/collect-new.svg?raw";
import backIcon from "../../../../resources/weather-back.svg?raw";
import chevronIcon from "../../../../resources/settings-chevron-right.svg?raw";
import "../../tiles/DesktopTileMenu.css";
import "./FeatureSettings.css";

/** 一级列表与二级标题行共用的功能格子开关。componentId 与后端组件清单身份一致；maxTiles 0 表示不限。 */
const FEATURES = [
    { id: "clock", componentId: "official.local-clock", key: "clockEnabled", label: "本地时间", maxTiles: 1 },
    { id: "music", componentId: "official.music-control", key: "musicEnabled", label: "音乐控制", maxTiles: 1 },
    { id: "collect", componentId: "official.collect-box", key: "collectEnabled", label: "收集箱", maxTiles: 0 },
    { id: "todo", componentId: "official.todo", key: "todoEnabled", label: "待办", maxTiles: 0 },
    { id: "folder", componentId: "", key: "folderPortalEnabled", label: "文件夹映射", maxTiles: 0 },
    { id: "weather", componentId: "official.weather", key: "weatherEnabled", label: "天气", maxTiles: 0 },
] as const;

const DEBUG_FEATURE = { id: "debug", componentId: "official.debug-test", key: "debugEnabled", label: "Debug 测试", maxTiles: 1 } as const; // 仅调试构建出现的功能格子。

const addTileIcon = plusIcon.replace("<svg ", '<svg width="18" height="18" '); // 与插件页添加按钮同一个加号图标。

/** 设备列表逐项相同，避免重复通知触发无意义重渲染。 */
const sameAudioDevices = (left: AudioOutputDevice[], right: AudioOutputDevice[]) =>
    left.length === right.length &&
    left.every((device, index) => device.id === right[index].id && device.name === right[index].name && device.isDefault === right[index].isDefault);

/** 功能格子开关的一类条目。componentId 与后端组件清单身份一致；maxTiles 0 表示不限，1 表示开启时自动补建。 */
type FeatureEntry = { readonly id: string; readonly componentId: string; readonly label: string; readonly key: string; readonly maxTiles: number };

/** 功能格子开关与二级配置，隐藏不销毁工作区实例。 */
export const FeatureSettings = ({
    preferences,
    disabled,
    debugBuild,
    onPreferences,
    workspace,
    onWorkspaceCommand,
    onChooseFolder,
    onCreateCollectBox,
    onCreateTile,
    onEnableFeature,
    onCreateFolderPortal,
    leaveGuard,
}: {
    preferences?: ApplicationPreferences; // 已保存的格子偏好。
    disabled: boolean; // 提交中的互斥状态。
    debugBuild: boolean; // Rust 构建提供的调试边界。
    onPreferences: (patch: Partial<ApplicationPreferences>) => void; // 提交用户意图。
    workspace?: WorkspaceSnapshot; // 当前工作区映射快照。
    onWorkspaceCommand: (command: WorkspaceCommand) => Promise<void>; // 提交映射事务。
    onChooseFolder: () => Promise<string | null>; // 打开系统目录选择器。
    onCreateCollectBox: () => Promise<void>; // 调用统一收集箱创建入口。
    onCreateTile: (componentId: string) => Promise<void>; // 调用后端创建格子到桌面。
    onEnableFeature: (componentId: string) => Promise<boolean>; // 开启功能并在需要时补建默认格子；返回是否已开启。
    onCreateFolderPortal: () => Promise<void>; // 选择目录并创建文件夹映射格子。
    leaveGuard: RefObject<((action: () => void) => void) | undefined>; // 天气草稿离开保护。
}) => {
    const [detail, setDetail] = useState<"clock" | "music" | "collect" | "todo" | "folder" | "debug" | "weather">(); // 当前二级菜单。
    const [todoPrefs, setTodoPrefs] = useState<TodoPrefs>(); // 待办偏好，进入待办页时读取。
    const [todoTags, setTodoTags] = useState<string[]>([]); // 待办标签库。
    const [remindMinutes, setRemindMinutes] = useState("60"); // 默认提醒分钟的输入草稿。
    useEffect(() => {
        if (detail !== "todo") return;
        let active = true; // 离开面板后忽略迟到结果。
        void Promise.all([prefsGet(), tagList()])
            .then(([prefs, tags]) => {
                if (!active) return;
                setTodoPrefs(prefs);
                setTodoTags(tags);
                setRemindMinutes(String(prefs.defaultRemindMinutes));
            })
            .catch(() => undefined);
        return () => {
            active = false;
        };
    }, [detail]);
    /** 提交部分待办偏好并回填。 */
    const saveTodoPrefs = async (patch: Partial<TodoPrefs>) => {
        try {
            setTodoPrefs(await prefsSet(patch));
        } catch {
            // 失败保留当前显示，由再次操作重试；不弹窗打断设置流程。
        }
    };
    /** 新建标签：沿用编辑窗同一份标签库。 */
    const addTodoTag = async () => {
        const tag = window.prompt("新标签名称")?.trim();
        if (!tag) return;
        try {
            setTodoTags(await tagAdd(tag));
        } catch {
            // 重名或超限由后端拒绝，保持原列表。
        }
    };
    /** 删除标签：后端同时移除父任务与子任务上的引用。 */
    const removeTodoTag = async (tag: string) => {
        if (!window.confirm(`删除标签「${tag}」？父任务与子任务上的该标签也会一并移除。`)) return;
        try {
            setTodoTags(await tagRemove(tag));
        } catch {
            // 失败保持原列表。
        }
    };
    const [audioDevices, setAudioDevices] = useState<AudioOutputDevice[]>([]); // 进入音乐面板时读取的输出设备。
    const [weatherStatus, setWeatherStatus] = useState<string>(); // 天气页交给统一页头的来源摘要。
    const [weatherBusy, setWeatherBusy] = useState(false); // 天气页是否有正在进行中的动作。
    const [weatherAddKey, setWeatherAddKey] = useState(0); // 页头点击添加时自增，天气页据此只打开一次新增弹窗。
    useEffect(() => {
        if (detail !== "music") return;
        let active = true; // 离开面板后忽略迟到的结果。
        let unlisten: (() => void) | undefined; // 后端设备通知的退订入口。
        const apply = (devices: AudioOutputDevice[]) => setAudioDevices((current) => (sameAudioDevices(current, devices) ? current : devices)); // 后端只在列表变化时投递，这里再挡一层重复渲染。
        void listenAudioDeviceChanges(
            (devices) => {
                if (active) apply(devices);
            },
            () => {},
        ).then((stop) => {
            if (active) unlisten = stop;
            else stop();
        });
        void setAudioDeviceWatch(true).catch(() => {}); // 注册失败时列表停在打开面板时的快照。
        void listAudioOutputDevices()
            .then((devices) => {
                if (active) apply(devices);
            })
            .catch(() => {
                if (active) setAudioDevices((current) => (current.length ? [] : current));
            });
        return () => {
            active = false;
            unlisten?.();
            void setAudioDeviceWatch(false).catch(() => {}); // 面板关闭即释放后端监听线程。
        };
    }, [detail]);
    // 返回一级页后把焦点放回进入二级页的行入口；停留在二级页时不动，入口行已删除时不强制。
    const returnFocusSelector = useRef<string | undefined>(undefined);
    useEffect(() => {
        if (!returnFocusSelector.current || detail) return;
        const target = document.querySelector<HTMLButtonElement>(returnFocusSelector.current);
        returnFocusSelector.current = undefined;
        target?.focus();
    }, [detail]);
    const [selectedPortalId, setSelectedPortalId] = useState<string>(); // 当前单击选中的映射。
    const [portalMenu, setPortalMenu] = useState<{ portalId: string; left: number; top: number; confirm?: boolean }>(); // 当前跟随鼠标的映射菜单；confirm 为移除前的二次确认态。
    const portalMenuRef = useRef<HTMLMenuElement>(null); // 右键菜单外部点击边界。
    const unavailable = disabled || !preferences; // 加载前不允许修改。
    /** 开关：限量为 1 的功能格子开启时走后端补建默认格子，其余仍按普通偏好保存。 */
    const handleEnabled = (checked: boolean, entry: FeatureEntry) => {
        if (!checked || entry.maxTiles !== 1 || !entry.componentId) {
            onPreferences({ [entry.key]: checked } as Partial<ApplicationPreferences>);
            return;
        }
        void onEnableFeature(entry.componentId).catch(() => undefined);
    };
    const [imageWidth, setImageWidth] = useState(String(preferences?.collectImagePreviewWidth ?? 78)); // 输入草稿提交前允许暂时为空。
    useEffect(() => setImageWidth(String(preferences?.collectImagePreviewWidth ?? 78)), [preferences?.collectImagePreviewWidth, disabled]);
    const portals = workspace?.folderPortals ?? []; // 当前已创建的文件夹映射。
    const portalTitle = (portal: FolderPortalInstance) => portal.rootPath.split(/[\\/]/).filter(Boolean).pop() ?? portal.rootPath; // 路径末级作为用户可见标题。
    const remap = async (portalId: string) => {
        const rootPath = await onChooseFolder();
        if (rootPath) await onWorkspaceCommand({ type: "remap-folder-portal", portalId, rootPath });
        setPortalMenu(undefined);
    };
    useEffect(() => {
        if (!portalMenu) return;
        const closeOutside = (event: PointerEvent) => {
            if (event.target instanceof Node && portalMenuRef.current?.contains(event.target)) return;
            setPortalMenu(undefined);
        };
        const closeEscape = (event: KeyboardEvent) => {
            if (event.key === "Escape") setPortalMenu(undefined);
        };
        const closeOnBlur = () => setPortalMenu(undefined);
        document.addEventListener("pointerdown", closeOutside, true);
        document.addEventListener("keydown", closeEscape);
        window.addEventListener("blur", closeOnBlur);
        return () => {
            document.removeEventListener("pointerdown", closeOutside, true);
            document.removeEventListener("keydown", closeEscape);
            window.removeEventListener("blur", closeOnBlur);
        };
    }, [portalMenu]);
    const features = debugBuild ? [...FEATURES, DEBUG_FEATURE] : FEATURES; // 当前构建可见的功能格子。
    const feature = features.find((entry) => entry.id === detail); // 当前二级菜单对应的功能格子开关。
    const enabled = feature ? Boolean(preferences?.[feature.key]) : false; // 当前功能格子的启用状态。
    const addLimit = feature?.maxTiles ?? 0; // 当前功能格子的可添加数量上限；0 表示不限，1 表示开启时自动补建。
    /** 二级页添加按钮：限量 1 的功能格子由开关负责创建；文件夹映射在自己的页面里创建。 */
    const canAdd = feature !== undefined && feature.componentId !== "" && addLimit !== 1;
    // 所有功能格子二级页共用同一个页头：返回、启用说明、命令区，不重复一级页标题。
    const heading = (
        <div className="feature-settings__heading">
            <button
                className="feature-settings__back"
                type="button"
                title="返回功能格子"
                aria-label="返回功能格子"
                onClick={() => (detail === "weather" ? leaveGuard.current?.(() => setDetail(undefined)) : setDetail(undefined))}
                data-button="icon"
            >
                <span aria-hidden="true" dangerouslySetInnerHTML={{ __html: backIcon }} />
            </button>
            <div className="feature-settings__identity">
                <h2 className="feature-settings__detail-title">{feature?.label}</h2>
                <p className="feature-settings__meta">{weatherStatus ?? (enabled ? "已启用" : "已停用")}</p>
            </div>
            <div className="feature-settings__commands">
                {detail === "weather" ? (
                    <button
                        className="settings__button settings__icon-button"
                        type="button"
                        disabled={weatherBusy}
                        title="添加天气来源"
                        aria-label="添加天气来源"
                        onClick={() => setWeatherAddKey((value) => value + 1)}
                        data-button="icon"
                    >
                        <span aria-hidden="true" dangerouslySetInnerHTML={{ __html: addTileIcon }} />
                    </button>
                ) : canAdd && feature ? (
                    <button
                        className="settings__button settings__icon-button"
                        type="button"
                        disabled={unavailable}
                        title="添加格子到桌面"
                        aria-label="添加格子到桌面"
                        onClick={() => void onCreateTile(feature.componentId)}
                        data-button="icon"
                    >
                        <span aria-hidden="true" dangerouslySetInnerHTML={{ __html: addTileIcon }} />
                    </button>
                ) : null}
                {feature ? (
                    <SettingsSwitch label={feature.label} disabled={unavailable} checked={enabled} onChange={(checked) => handleEnabled(checked, feature)} />
                ) : null}
            </div>
        </div>
    );
    if (detail === "weather") {
        return (
            <section className="feature-settings feature-settings--detail">
                {heading}
                <WeatherSettings leaveGuard={leaveGuard} onStatus={setWeatherStatus} onBusy={setWeatherBusy} openAddKey={weatherAddKey} />
            </section>
        );
    }
    return (
        <section className={`feature-settings${detail ? " feature-settings--detail" : ""}`}>
            {detail ? heading : null}
            {!detail ? (
                <>
                    <div className="feature-settings__list settings__group">
                        <h2 className="settings__group-title" id="feature-grid-title">
                            格子
                        </h2>
                        <ul className="feature-settings__items settings__list" aria-labelledby="feature-grid-title">
                        {features.map((entry) => (
                            <li className="feature-settings__row feature-settings__row--link" key={entry.id}>
                                <span className="feature-settings__copy">{entry.label}</span>
                                <SettingsSwitch
                                    label={entry.label}
                                    disabled={unavailable}
                                    checked={Boolean(
                                        preferences?.[
                                            entry.key as
                                                "clockEnabled" | "musicEnabled" | "collectEnabled" | "folderPortalEnabled" | "weatherEnabled" | "debugEnabled"
                                        ],
                                    )}
                                    onChange={(checked) => handleEnabled(checked, entry)}
                                />
                                <span className="feature-settings__chevron" aria-hidden="true" dangerouslySetInnerHTML={{ __html: chevronIcon }} />
                                <button
                                    className="feature-settings__hit"
                                    type="button"
                                    data-button="row-hit"
                                    title={`${entry.label}设置`}
                                    aria-label={`${entry.label}设置`}
                                    onClick={() => {
                                        returnFocusSelector.current = `[aria-label="${entry.label}设置"]`;
                                        setDetail(entry.id as "clock" | "music" | "collect" | "folder" | "weather" | "debug");
                                    }}
                                />
                            </li>
                        ))}
                        </ul>
                    </div>
                </>
            ) : detail === "clock" ? (
                <div className="settings__rows">
                    <label className="feature-settings__row">
                        时间格式
                        <select
                            disabled={unavailable}
                            value={preferences?.clockHour12 ? "12" : "24"}
                            onChange={(event) => onPreferences({ clockHour12: event.currentTarget.value === "12" })}
                        >
                            <option value="24">24 小时制</option>
                            <option value="12">12 小时制</option>
                        </select>
                    </label>
                    <div className="feature-settings__row">
                        <span>显示秒数</span>
                        <SettingsSwitch
                            label="显示秒数"
                            disabled={unavailable}
                            checked={preferences?.clockShowSeconds ?? true}
                            onChange={(checked) => onPreferences({ clockShowSeconds: checked })}
                        />
                    </div>
                </div>
            ) : detail === "music" ? (
                <div className="settings__rows settings__groups">
                    <div className="settings__group" role="group" aria-label="内容显示">
                    <div className="feature-settings__row">
                        <span>显示媒体来源</span>
                        <SettingsSwitch
                            label="显示媒体来源"
                            disabled={unavailable}
                            checked={preferences?.musicShowSource ?? true}
                            onChange={(checked) => onPreferences({ musicShowSource: checked })}
                        />
                    </div>
                        <MusicLyricsRow className="feature-settings__row" preferences={preferences} disabled={unavailable} onPreferences={onPreferences} />
                        <MusicSpectrumRow className="feature-settings__row" preferences={preferences} disabled={unavailable} onPreferences={onPreferences} />
                    </div>
                    <div className="settings__group" role="group" aria-label="上浮岛显示">
                    <div className="feature-settings__row">
                        <span>音乐上浮岛显示</span>
                        <SettingsSwitch
                            id="feature-music-island-anchor"
                            label="音乐上浮岛显示"
                            disabled={unavailable}
                            checked={islandAnchorVisible(preferences, "music")}
                            onChange={(checked) => onPreferences({ islandAnchorVisible: { ...(preferences?.islandAnchorVisible ?? {}), music: checked } })}
                        />
                    </div>
                    </div>
                    <div className="settings__group" role="group" aria-label="频谱采集">
                    <label className="feature-settings__row">
                        <span id="music-spectrum-device-label">频谱采集设备</span>
                        <select
                            aria-labelledby="music-spectrum-device-label"
                            disabled={unavailable || !preferences?.musicSpectrumEnabled}
                            value={preferences?.musicSpectrumDevice ?? ""}
                            onChange={(event) => onPreferences({ musicSpectrumDevice: event.currentTarget.value })}
                        >
                            <option value="">跟随系统默认设备</option>
                            {preferences?.musicSpectrumDevice && !audioDevices.some((device) => device.id === preferences.musicSpectrumDevice) && (
                                <option value={preferences.musicSpectrumDevice}>已保存的设备（当前不可用，将回退系统默认）</option>
                            )}
                            {audioDevices.map((device) => (
                                <option key={device.id} value={device.id}>
                                    {device.name}
                                    {device.isDefault ? "（系统默认）" : ""}
                                </option>
                            ))}
                        </select>
                    </label>
                    <MusicSpectrumBarsRow className="feature-settings__row" preferences={preferences} disabled={unavailable} onPreferences={onPreferences} />
                    <MusicSpectrumFpsRow className="feature-settings__row" preferences={preferences} disabled={unavailable} onPreferences={onPreferences} />
                    </div>
                </div>
            ) : detail === "collect" ? (
                <div className="settings__rows">
                    <p className="feature-settings__hint">多个收集箱格子共享同一批条目。</p>
                    <label className="feature-settings__row">
                        <span>图片文件收入方式</span>
                        <select
                            disabled={unavailable}
                            value={preferences?.collectImageImportMode ?? "copy"}
                            onChange={(event) => onPreferences({ collectImageImportMode: event.currentTarget.value as "copy" | "move" | "link" })}
                        >
                            <option value="copy">复制到资源目录</option>
                            <option value="move">移动到资源目录</option>
                            <option value="link">只保存原路径链接</option>
                        </select>
                    </label>
                    <div className="feature-settings__row">
                        <span>编辑窗退出时自动保存</span>
                        <SettingsSwitch
                            label="编辑窗退出时自动保存"
                            disabled={unavailable}
                            checked={preferences?.collectAutoSaveOnExit ?? false}
                            onChange={(checked) => onPreferences({ collectAutoSaveOnExit: checked })}
                        />
                    </div>
                    <label className="feature-settings__row">
                        <span>图片预览宽度（DIP）</span>
                        <input
                            type="number"
                            min={48}
                            max={156}
                            step={1}
                            disabled={unavailable}
                            value={imageWidth}
                            onChange={(event) => setImageWidth(event.currentTarget.value)}
                            onKeyDown={(event) => {
                                if (event.key === "Enter") event.currentTarget.blur();
                            }}
                            onBlur={() => {
                                const value = Number(imageWidth); // 失焦或 Enter 提交整数，非法输入恢复已保存值。
                                if (Number.isInteger(value) && value >= 48 && value <= 156) {
                                    if (value !== preferences?.collectImagePreviewWidth) onPreferences({ collectImagePreviewWidth: value });
                                } else setImageWidth(String(preferences?.collectImagePreviewWidth ?? 78));
                            }}
                        />
                    </label>
                    <div className="feature-settings__row feature-settings__folder-action">
                        <span className="feature-settings__row-title">
                            添加收集箱
                            <small>在桌面创建新的收集箱格子。</small>
                        </span>
                        <button
                            className="feature-settings__action"
                            type="button"
                            disabled={unavailable}
                            onClick={() => void onCreateCollectBox()}
                            data-button="ghost"
                        >
                            添加
                        </button>
                    </div>
                </div>
            ) : detail === "todo" ? (
                <div className="settings__rows">
                    <p className="feature-settings__hint">新建任务时使用这两个默认值；已建任务不受影响。</p>
                    <label className="feature-settings__row">
                        <span>默认等级</span>
                        <select value={todoPrefs?.defaultSeverity ?? "medium"} disabled={unavailable} onChange={(event) => void saveTodoPrefs({ defaultSeverity: event.currentTarget.value as "high" | "medium" | "low" })}>
                            <option value="high">高</option>
                            <option value="medium">中</option>
                            <option value="low">低</option>
                        </select>
                    </label>
                    <label className="feature-settings__row">
                        <span>默认提醒（分钟）</span>
                        <input
                            type="number"
                            min={0}
                            max={10080}
                            step={1}
                            disabled={unavailable}
                            value={remindMinutes}
                            onChange={(event) => setRemindMinutes(event.currentTarget.value)}
                            onKeyDown={(event) => {
                                if (event.key === "Enter") event.currentTarget.blur();
                            }}
                            onBlur={() => {
                                // 失焦或 Enter 提交整数；非法输入恢复已保存值。
                                const value = Number(remindMinutes);
                                if (Number.isInteger(value) && value >= 0 && value <= 10080) void saveTodoPrefs({ defaultRemindMinutes: value });
                                else setRemindMinutes(String(todoPrefs?.defaultRemindMinutes ?? 60));
                            }}
                        />
                    </label>
                    <label className="feature-settings__row">
                        <span>收起时显示条数</span>
                        <select value={todoPrefs?.collapsedCount ?? 3} disabled={unavailable} onChange={(event) => void saveTodoPrefs({ collapsedCount: Number(event.currentTarget.value) as 3 | 5 | 10 })}>
                            <option value={3}>3</option>
                            <option value={5}>5</option>
                            <option value={10}>10</option>
                        </select>
                    </label>
                    <div className="feature-settings__row">
                        <span className="feature-settings__row-title">
                            标签库
                            <small>删除标签会同时移除父任务与子任务上的该标签引用。</small>
                        </span>
                        <button className="feature-settings__action" type="button" disabled={unavailable} onClick={() => void addTodoTag()} data-button="ghost">
                            新建标签
                        </button>
                    </div>
                    {todoTags.length > 0 && (
                        <div className="feature-settings__row">
                            <span>已保存标签</span>
                            <span className="feature-settings__tag-list">
                                {todoTags.map((tag) => (
                                    <button key={tag} className="feature-settings__action" type="button" disabled={unavailable} onClick={() => void removeTodoTag(tag)} data-button="ghost">
                                        {tag} ×
                                    </button>
                                ))}
                            </span>
                        </div>
                    )}
                    <div className="feature-settings__row feature-settings__folder-action">
                        <span className="feature-settings__row-title">
                            添加待办
                            <small>在桌面创建新的待办格子。</small>
                        </span>
                        <button className="feature-settings__action" type="button" disabled={unavailable} onClick={() => void onCreateTile("official.todo")} data-button="ghost">
                            添加
                        </button>
                    </div>
                </div>
            ) : detail === "folder" ? (
                <div className="settings__rows">
                    <div className="feature-settings__row feature-settings__folder-action">
                        <span className="feature-settings__row-title">
                            新建文件夹映射
                            <small>选择目录并在桌面创建新的独立映射格子。</small>
                        </span>
                        <button
                            className="feature-settings__action"
                            type="button"
                            disabled={unavailable}
                            onClick={() =>
                                void onChooseFolder().then(async (rootPath) => {
                                    if (rootPath)
                                        await onWorkspaceCommand({
                                            type: "create-folder-portal",
                                            rootPath,
                                            bounds: { left: 24, top: 24, width: 360, height: 280 },
                                        });
                                })
                            }
                            data-button="ghost"
                        >
                            新建
                        </button>
                    </div>
                    {portals.length > 0 && <div className="feature-settings__portal-separator" aria-hidden="true" />}
                    {portals.length > 0 && (
                        <div className="feature-settings__portal-table">
                            <div className="feature-settings__portal-header">
                                <span>文件夹映射</span>
                                <span>绑定路径</span>
                            </div>
                            {portals.map((portal) => (
                                <div
                                    className={`feature-settings__portal-row${selectedPortalId === portal.id ? " is-selected" : ""}`}
                                    key={portal.id}
                                    onClick={() => {
                                        setSelectedPortalId(portal.id);
                                        setPortalMenu(undefined);
                                    }}
                                    onContextMenu={(event) => {
                                        event.preventDefault();
                                        setSelectedPortalId(portal.id);
                                        setPortalMenu({
                                            portalId: portal.id,
                                            left: Math.min(event.clientX, window.innerWidth - 210),
                                            top: Math.min(event.clientY, window.innerHeight - 100),
                                        });
                                    }}
                                >
                                    <span>{portalTitle(portal)}</span>
                                    <span title={portal.rootPath}>{portal.rootPath}</span>
                                </div>
                            ))}
                        </div>
                    )}
                    {portalMenu && (
                        <menu
                            ref={portalMenuRef}
                            className="desktop-tile-menu feature-settings__portal-menu"
                            role="menu"
                            style={{ left: portalMenu.left, top: portalMenu.top }}
                            onPointerDown={(event) => event.stopPropagation()}
                        >
                            <li role="none">
                                <button type="button" role="menuitem" onClick={() => void remap(portalMenu.portalId)}>
                                    重新映射路径
                                </button>
                            </li>
                            {portalMenu.confirm ? (
                                <>
                                    <li role="none">
                                        <button
                                            type="button"
                                            role="menuitem"
                                            className="desktop-tile-menu__danger"
                                            onClick={() => {
                                                const portalId = portalMenu.portalId; // 移除前先记下目标，菜单随后关闭。
                                                setPortalMenu(undefined);
                                                void onWorkspaceCommand({ type: "remove-folder-portal", portalId });
                                            }}
                                        >
                                            确认移除
                                        </button>
                                    </li>
                                    <li role="none">
                                        <button type="button" role="menuitem" onClick={() => setPortalMenu({ ...portalMenu, confirm: false })}>
                                            取消
                                        </button>
                                    </li>
                                </>
                            ) : (
                                <li role="none">
                                    <button type="button" role="menuitem" onClick={() => setPortalMenu({ ...portalMenu, confirm: true })}>
                                        移除映射
                                    </button>
                                </li>
                            )}
                        </menu>
                    )}
                </div>
            ) : (
                debugBuild && (
                    <div className="feature-settings__row">
                        <span>显示详细宿主状态</span>
                        <SettingsSwitch
                            label="显示详细宿主状态"
                            disabled={unavailable}
                            checked={preferences?.debugShowDetails ?? true}
                            onChange={(checked) => onPreferences({ debugShowDetails: checked })}
                        />
                    </div>
                )
            )}
        </section>
    );
};

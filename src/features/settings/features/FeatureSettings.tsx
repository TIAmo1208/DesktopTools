import { useEffect, useRef, useState, type RefObject } from "react";
import { WeatherSettings } from "../weather/WeatherSettings";
import { listAudioOutputDevices, listenAudioDeviceChanges, setAudioDeviceWatch } from "../../../bridge/audio";
import type { AudioOutputDevice } from "../../../contracts/audio";
import {
    DEFAULT_COLLECT_COPY_MOVE_LIMIT_BYTES,
    formatCollectCopyMoveLimit,
    islandAnchorVisible,
    parseCollectCopyMoveLimit,
    type ApplicationPreferences,
} from "../../../contracts/settings";
import type { FolderPortalInstance, WorkspaceCommand, WorkspaceSnapshot } from "../../../contracts/workspace";
import { SettingsInfo, SettingsSwitch } from "../ui";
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
    const [detail, setDetail] = useState<"clock" | "music" | "collect" | "folder" | "debug" | "weather">(); // 当前二级菜单。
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
    const [copyMoveLimit, setCopyMoveLimit] = useState(
        formatCollectCopyMoveLimit(preferences?.collectFileCopyMoveLimitBytes ?? DEFAULT_COLLECT_COPY_MOVE_LIMIT_BYTES),
    ); // 大小限制输入草稿；提交后显示为最大整除单位的规范写法。
    useEffect(
        () => setCopyMoveLimit(formatCollectCopyMoveLimit(preferences?.collectFileCopyMoveLimitBytes ?? DEFAULT_COLLECT_COPY_MOVE_LIMIT_BYTES)),
        [preferences?.collectFileCopyMoveLimitBytes, disabled],
    );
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
                    <div className="feature-settings__row">
                        <span className="feature-settings__row-title">
                            <label htmlFor="collect-file-import-mode">文件收入方式</label>
                            <SettingsInfo
                                label="文件收入方式"
                                description="拖动时按住 Ctrl 复制、Shift 移动、Ctrl+Shift 只保存链接；未按修饰键使用这里选择的默认方式。超过大小限制的复制或移动仍会回退为链接。"
                            />
                        </span>
                        <select
                            id="collect-file-import-mode"
                            disabled={unavailable}
                            value={preferences?.collectFileImportMode ?? "copy"}
                            onChange={(event) => onPreferences({ collectFileImportMode: event.currentTarget.value as "copy" | "move" | "link" })}
                        >
                            <option value="copy">复制到资源目录</option>
                            <option value="move">移动到资源目录</option>
                            <option value="link">只保存原路径链接</option>
                        </select>
                    </div>
                    <label className="feature-settings__row">
                        <span className="feature-settings__row-title">
                            文件复制/移动大小限制
                            <small>支持 K/KB、M/MB、G/GB 等（1024 进制），留空或 0 表示不限制</small>
                        </span>
                        <input
                            type="text"
                            className="feature-settings__size-input"
                            inputMode="text"
                            placeholder="不限制"
                            title="例如 2 MB、512 KB、1.5 GB；留空或 0 表示不限制"
                            disabled={unavailable}
                            value={copyMoveLimit}
                            onChange={(event) => setCopyMoveLimit(event.currentTarget.value)}
                            onKeyDown={(event) => {
                                if (event.key === "Enter") event.currentTarget.blur();
                            }}
                            onBlur={() => {
                                const bytes = parseCollectCopyMoveLimit(copyMoveLimit); // 失焦或 Enter 提交；非法输入恢复已保存值。
                                const saved = preferences?.collectFileCopyMoveLimitBytes ?? DEFAULT_COLLECT_COPY_MOVE_LIMIT_BYTES;
                                if (bytes === undefined) {
                                    setCopyMoveLimit(formatCollectCopyMoveLimit(saved));
                                    return;
                                }
                                if (bytes !== saved) onPreferences({ collectFileCopyMoveLimitBytes: bytes });
                                setCopyMoveLimit(formatCollectCopyMoveLimit(bytes));
                            }}
                        />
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

/** 两组外观各自选择的深浅模式。 */
export type ApplicationTheme = "system" | "light" | "dark";

/** 三组外观的控制方式：联动以顶层界面字段为准，分开时三组独立。 */
export type AppearanceMode = "linked" | "separate";

/** 浮岛独立保存的主题与强调色；null 表示旧配置，读取时回落桌面。 */
export interface IslandAppearance {
    theme: ApplicationTheme; // 浮岛深浅模式。
    accentColor: string; // 浮岛自定义强调色。
    useWindowsAccentColor: boolean; // 浮岛是否使用 Windows 强调色。
}

/** 桌面网格独立保存的主题与强调色。 */
export interface DesktopAppearance {
    theme: ApplicationTheme; // 桌面深浅模式。
    accentColor: string; // 桌面自定义强调色。
    useWindowsAccentColor: boolean; // 桌面是否使用 Windows 强调色。
}

/** 独立网格的格子尺寸与空白，单位为 DIP。 */
export interface GridPreferences {
    width: number; // 格子宽度。
    height: number; // 格子高度。
    columnGap: number; // 横向间距。
    rowGap: number; // 纵向间距。
}

export const DEFAULT_DESKTOP_GRID: GridPreferences = { width: 68, height: 90, columnGap: 10, rowGap: 8 }; // 桌面默认步进 78 × 98。
export const DEFAULT_FENCE_GRID: GridPreferences = { width: 68, height: 90, columnGap: 6, rowGap: 8 }; // 围栏平铺默认值。

/** 收集箱图片复制/移动大小限制的默认值（32 MiB），沿用旧图片上限并作为默认映射阈值。 */
export const DEFAULT_COLLECT_COPY_MOVE_LIMIT_BYTES = 32 * 1024 * 1024;

/** 解析「文件复制/移动大小限制」输入：支持 K/KB/KiB/M/MB/MiB/G/GB（1024 进制、大小写不敏感、容忍空格），留空或 0 表示不限制；非法输入返回 undefined。 */
export const parseCollectCopyMoveLimit = (input: string): number | undefined => {
    const text = input.trim();
    if (!text) return 0;
    const match = /^(\d+(?:\.\d+)?)\s*(kib|kb|k|mib|mb|m|gb|g)?$/i.exec(text);
    if (!match) return undefined;
    const unit = (match[2] ?? "").toUpperCase();
    const factor =
        unit === "K" || unit === "KB" || unit === "KIB"
            ? 1024
            : unit === "M" || unit === "MB" || unit === "MIB"
              ? 1024 * 1024
              : unit === "G" || unit === "GB"
                ? 1024 * 1024 * 1024
                : 1;
    const bytes = Number(match[1]) * factor;
    return Number.isSafeInteger(bytes) && bytes >= 0 ? bytes : undefined;
};

/** 将字节数格式化为标准写法：尽可能用最大的整除单位（如 2 MB），0 显示为空表示不限制。 */
export const formatCollectCopyMoveLimit = (bytes: number): string => {
    if (bytes === 0) return "";
    if (!Number.isSafeInteger(bytes) || bytes < 0) return "";
    const units: readonly [number, string][] = [
        [1024 * 1024 * 1024, "GB"],
        [1024 * 1024, "MB"],
        [1024, "KB"],
    ];
    for (const [factor, label] of units) {
        if (bytes >= factor && bytes % factor === 0) return `${bytes / factor} ${label}`;
    }
    return `${bytes} B`;
};

/** 验证网格配置，不接受非有限值、小数或越界尺寸。 */
export const parseGridPreferences = (value: unknown): GridPreferences => {
    if (typeof value !== "object" || value === null) throw new Error("网格配置无效");
    const grid = value as Record<string, unknown>; // 待校验的边界载荷。
    for (const [key, min, max] of [
        ["width", 64, 160],
        ["height", 90, 180],
        ["columnGap", 0, 48],
        ["rowGap", 0, 48],
    ] as const) {
        const field = grid[key]; // 当前网格字段。
        if (typeof field !== "number" || !Number.isInteger(field) || field < min || field > max) throw new Error("网格尺寸或间距超出范围");
    }
    return { width: grid.width as number, height: grid.height as number, columnGap: grid.columnGap as number, rowGap: grid.rowGap as number };
};

// Windows 界面字体选项与后端白名单保持一致。
export const APPLICATION_FONTS = ["Segoe UI Variable", "Segoe UI", "Microsoft YaHei UI", "Microsoft YaHei", "SimSun", "Arial"] as const;

/** 字体族名只做字形名边界校验：内置系统字体和插件自带字体共用这条规则。 */
export const isFontFamilyName = (value: unknown): value is string =>
    typeof value === "string" &&
    value.length > 0 &&
    value.length <= 64 &&
    value.trim() === value &&
    !/[;{}()'"\\]/.test(value) &&
    !/[\u0000-\u001f\u007f-\u009f]/.test(value);

/** 选择主题之前的用户外观快照，不包含系统强调色开关。 */
export interface ThemeBaseline {
    accentColor: string;
    desktopAccentColor: string;
    cornerRadius: number;
    islandRadius: number; // 岛展开卡圆角。
    fontFamily: string;
    fontSize: number;
}

/** 校验完整外观基线，不读取插件目录。 */
export const parseThemeBaseline = (value: unknown): ThemeBaseline => {
    if (typeof value !== "object" || value === null || Array.isArray(value)) throw new Error("主题基线无效");
    const item = value as Record<string, unknown>; // 基线所有字段均必填。
    for (const key of ["accentColor", "desktopAccentColor"]) {
        if (typeof item[key] !== "string" || !/^#[0-9a-f]{6}$/i.test(item[key])) throw new Error("主题基线颜色无效");
    }
    if (typeof item.cornerRadius !== "number" || !Number.isInteger(item.cornerRadius) || item.cornerRadius < 0 || item.cornerRadius > 12)
        throw new Error("主题基线圆角无效");
    const islandRadius = item.islandRadius === undefined ? 12 : item.islandRadius; // 缺失字段使用当前默认值。
    if (typeof islandRadius !== "number" || !Number.isInteger(islandRadius) || islandRadius < 0 || islandRadius > 16) throw new Error("主题基线岛圆角无效");
    if (typeof item.fontSize !== "number" || !Number.isInteger(item.fontSize) || item.fontSize < 12 || item.fontSize > 18) throw new Error("主题基线字号无效");
    if (typeof item.fontFamily !== "string" || !isFontFamilyName(item.fontFamily)) throw new Error("主题基线字体无效");
    return {
        accentColor: item.accentColor as string,
        desktopAccentColor: item.desktopAccentColor as string,
        cornerRadius: item.cornerRadius,
        islandRadius,
        fontFamily: item.fontFamily,
        fontSize: item.fontSize,
    };
};

/** 可单独上浮岛的功能锚点。胶囊与 hover 共用同一枚开关；插件卡改为逐卡控制，这里只剩固定两项。 */
export const ISLAND_ANCHOR_KEYS = ["music", "message"] as const;

/** 旧配置仍可能带 `plugin` 键；解析时接受并原样保留，但不再有开关写它，也不参与生效判定。 */
export const ISLAND_LEGACY_ANCHOR_KEYS = ["music", "message", "plugin"] as const;

/** 上浮岛锚点键。 */
export type IslandAnchorKey = (typeof ISLAND_ANCHOR_KEYS)[number];

/** 音乐锚点默认显示。可单独调整，不连动其它功能。 */
export const ISLAND_ANCHOR_MUSIC_VISIBLE_DEFAULT = true;

/** 消息通知锚点默认显示。可单独调整，不连动其它功能。 */
export const ISLAND_ANCHOR_MESSAGE_VISIBLE_DEFAULT = true;

/** 逐项默认值。缺失键按这里读取，不把默认写回已保存映射。 */
export const ISLAND_ANCHOR_VISIBLE_DEFAULTS: Record<IslandAnchorKey, boolean> = {
    music: ISLAND_ANCHOR_MUSIC_VISIBLE_DEFAULT,
    message: ISLAND_ANCHOR_MESSAGE_VISIBLE_DEFAULT,
};

/** 逐插件卡锚点开关上限；与 Rust `ISLAND_PLUGIN_ANCHOR_LIMIT` 同值。 */
export const ISLAND_PLUGIN_ANCHOR_LIMIT = 64;

/** 插件组件标识：`plugin.` 前缀 + 小写字母、数字、点与连字符，总长不超过 128。 */
export const isPluginComponentId = (value: string): boolean => /^plugin\.[a-z0-9.-]+$/.test(value) && value.length <= 128;

/** 插件是否被宿主停用；忽略大小写，与后端可见实例与能力过滤同一口径。 */
export const pluginDisabledByHost = (pluginId: string, disabledPlugins: readonly string[] = []): boolean =>
    disabledPlugins.some((disabled) => disabled.toLowerCase() === pluginId.toLowerCase());

/** 单张插件卡的锚点是否显示：逐卡映射缺项按显示；旧全局 `plugin` 键不再参与判定。 */
export const islandPluginAnchorVisible = (
    preferences: { islandPluginAnchorVisible?: Record<string, boolean> } | undefined,
    componentId: string,
): boolean => preferences?.islandPluginAnchorVisible?.[componentId] ?? true;

/** 读取某一功能锚点是否在胶囊与 hover 显示；缺偏好、缺映射或缺少该键时用该项默认值。 */
export const islandAnchorVisible = (preferences: { islandAnchorVisible?: Record<string, boolean> } | undefined, key: IslandAnchorKey): boolean =>
    preferences?.islandAnchorVisible?.[key] ?? ISLAND_ANCHOR_VISIBLE_DEFAULTS[key];

/** 已由 Rust 保存的应用偏好。 */
export interface ApplicationPreferences {
    configDirectory: string; // 下次启动使用的配置目录。
    pluginDirectory: string; // 空串由 Rust 解析为可执行文件同级的 plugin 目录。
    theme: ApplicationTheme; // 应用界面与自绘菜单的深浅模式。
    themePluginId: string | null; // 当前主题插件，null 为内置主题。
    themeBaseline: ThemeBaseline | null; // 未应用主题覆盖时的用户原值。
    desktopAppearance: DesktopAppearance; // 独立于界面与菜单的桌面主题。
    appearanceMode: AppearanceMode; // 三组外观联动或分开；缺省 separate。
    islandAppearance: IslandAppearance | null; // 浮岛独立外观；null 表示旧配置，读取时回落桌面。
    doubleClickToOpen: boolean; // 是否通过双击打开桌面项目。
    accentColor: string; // 应用界面与自绘菜单的强调色。
    useWindowsAccentColor: boolean; // 跟随 Windows 强调色，保留自定义颜色。
    cornerRadius: number; // 普通表面圆角。
    fontFamily: string; // 当前选择的界面字体。
    fontSize: number; // 普通界面字号。
    desktopGrid: GridPreferences; // 未归类桌面网格。
    fenceGrid: GridPreferences; // 围栏内网格。
    clockEnabled: boolean; // 时间格子显隐。
    weatherEnabled: boolean; // 天气格子显隐偏好，独立于凭据状态。
    musicEnabled: boolean; // 音乐格子显隐。
    collectEnabled: boolean; // 收集箱格子显隐。
    collectAutoSaveOnExit: boolean; // 编辑窗退出时自动保存。
    collectFileImportMode: "copy" | "move" | "link"; // 文件收入方式：图片、媒体、文档与其他文件共用。
    collectFileCopyMoveLimitBytes: number; // 收集箱文件复制/移动大小限制（字节）；超限改为只保存链接，0 表示不限制。
    collectImagePreviewWidth: number; // 列表图片宽度，单位 DIP。
    musicShowSource: boolean; // 音乐格子显示媒体来源。
    musicLyricsEnabled: boolean; // 音乐格子显示歌词。
    musicSpectrumEnabled: boolean; // 音乐格子显示实时频谱。
    musicSpectrumDevice: string; // 频谱采集设备标识，空字符串表示跟随系统默认。
    musicSpectrumBars: number; // 频谱段数。
    musicSpectrumFps: number; // 频谱刷新帧率。
    clockHour12: boolean; // 十二小时制。
    clockShowSeconds: boolean; // 显示秒数。
    debugEnabled: boolean; // Debug 格子显隐。
    debugShowDetails: boolean; // 显示详细状态。
    componentSnap: boolean; // 功能格子边缘对齐。
    followSystemReducedMotion: boolean; // 是否由 Windows 减少动态效果决定实际动画状态。
    interfaceAnimations: boolean; // 不跟随系统时使用的界面装饰动画偏好。
    folderPortalEnabled: boolean; // 文件夹门户功能入口显隐。
    pauseOnFullscreen: boolean; // 前台全屏或最大化覆盖本屏时暂停刷新。
    pauseOnFocus: boolean; // 外部应用获得焦点时暂停全部桌面刷新。
    islandEnabled: boolean; // 岛总开关。
    islandEdge: "" | "top" | "bottom" | "left" | "right"; // 空串按顶部处理，偏移为 0 时居中。
    islandOffset: number; // 沿贴边方向的有限 DIP 偏移。
    islandHideOnScreenshot: boolean; // 发布版截图时隐藏浮岛。
    islandHideOnFullscreen: boolean; // 前台全屏时隐藏岛。
    islandAnchorVisible: Record<string, boolean>; // 逐功能「上浮岛显示」：固定项只读 music、message；旧 plugin 键仅保留兼容。
    islandPluginAnchorVisible: Record<string, boolean>; // 逐插件卡锚点显示：键为 plugin.<componentId>，缺省显示。
    islandCardOrder: string[]; // 已启用岛卡及展开顺序，最多 32 条；消息通知卡也在同一条链上。
    islandMessageCardVisible: boolean; // 消息通知卡的展开态是否显示，缺省显示。
    islandMessageCardInitialized: boolean; // 消息通知卡是否已完成首次排序插入，缺省未初始化。
    islandWeatherSource: "" | "qweather" | "foreca"; // 浮岛天气卡选择的来源，空串表示尚未选择。
    islandWeatherCityId: string; // 浮岛天气卡选择的城市标识，空串表示尚未选择。
    islandCardCollapsed: Record<string, boolean>; // 处于收起态的岛卡；只在记忆开启的卡片上写入。
    islandCardCollapseMemory: Record<string, boolean>; // 逐卡「记忆收起状态」开关，缺失视为开启。
    islandCardDefaultCollapsed: Record<string, boolean>; // 逐卡「默认收起」开关：没有记忆状态时以此为准，缺省不收起。
    islandCollectCollapsedCount: number; // 收集箱收起时显示的最近条目数。
    islandCollectCollapsedDefault: boolean; // 收集箱默认收起。
    islandRadius: number; // 岛展开卡圆角，独立于界面圆角。
    islandForm: "capsule" | "notch"; // 胶囊离边 6px；刘海贴边并以贴边侧直角衔接。
    disabledPlugins: string[]; // 宿主停用的插件标识，不属于插件自己的设置文件。
    uiParams: Record<string, number>; // 界面参数的设置层：扁平 dotted-key 数值（与主题 ui、本地覆盖同一格式）；优先级 默认值 < 设置值 < 主题值 < 本地参数。
}

/** 设置页读取的真实应用和 Windows 状态。 */
export interface SettingsSnapshot {
    preferences: ApplicationPreferences; // 已保存的用户偏好。
    autostart: boolean; // Windows 中当前程序的启动状态。
    version: string; // 后端构建产生的版本号。
    debugBuild: boolean; // 后端构建决定测试功能可用性。
}

/** 校验后端偏好载荷，拒绝错误类型和未知主题。 */
export const parsePreferences = (value: unknown): ApplicationPreferences => {
    if (typeof value !== "object" || value === null) throw new Error("应用偏好数据无效");
    const candidate = value as Record<string, unknown>; // 等待边界校验的原始偏好。
    const configDirectory = candidate.configDirectory === undefined ? "%APPDATA%\\TIAmo\\DesktopTools" : candidate.configDirectory; // 旧配置使用新的默认目录。
    if (typeof configDirectory !== "string" || !configDirectory.trim()) throw new Error("配置目录无效");
    const pluginDirectory = candidate.pluginDirectory === undefined ? "" : candidate.pluginDirectory; // 空串交给 Rust 解析默认目录。
    if (typeof pluginDirectory !== "string" || (pluginDirectory !== "" && !pluginDirectory.trim())) throw new Error("插件目录无效");
    if (candidate.theme !== "system" && candidate.theme !== "light" && candidate.theme !== "dark") throw new Error("应用主题数据无效");
    if (typeof candidate.doubleClickToOpen !== "boolean") throw new Error("项目打开方式数据无效");
    const accentColor = candidate.accentColor === undefined ? "#2563eb" : candidate.accentColor; // 旧配置缺省时的主题色。
    const useWindowsAccentColor = candidate.useWindowsAccentColor === undefined ? false : candidate.useWindowsAccentColor; // 旧配置继续使用自定义颜色。
    if (typeof useWindowsAccentColor !== "boolean") throw new Error("Windows 主题色开关无效");
    const cornerRadius = candidate.cornerRadius === undefined ? 6 : candidate.cornerRadius; // 旧配置缺省时的圆角。
    const fontFamily = candidate.fontFamily === undefined ? "Segoe UI Variable" : candidate.fontFamily; // 旧配置缺省时的字体。
    const fontSize = candidate.fontSize === undefined ? 13 : candidate.fontSize; // 旧配置缺省时的字号。
    if (typeof accentColor !== "string" || !/^#[0-9a-f]{6}$/i.test(accentColor)) throw new Error("主题色数据无效");
    const desktop =
        candidate.desktopAppearance === undefined ? { theme: "system", accentColor: "#2563eb", useWindowsAccentColor: false } : candidate.desktopAppearance; // 桌面主题缺失时使用固定默认值。
    if (typeof desktop !== "object" || desktop === null) throw new Error("桌面网格主题数据无效");
    const desktopAppearance = desktop as Record<string, unknown>; // 桌面主题的待校验字段。
    if (desktopAppearance.theme !== "system" && desktopAppearance.theme !== "light" && desktopAppearance.theme !== "dark")
        throw new Error("桌面网格深浅模式无效");
    if (typeof desktopAppearance.accentColor !== "string" || !/^#[0-9a-f]{6}$/i.test(desktopAppearance.accentColor)) throw new Error("桌面网格主题色无效");
    if (typeof desktopAppearance.useWindowsAccentColor !== "boolean") throw new Error("桌面网格 Windows 主题色开关无效");
    const appearanceMode = candidate.appearanceMode === undefined ? "separate" : candidate.appearanceMode; // 旧配置默认分开；缺失岛外观时读取回落桌面。
    if (appearanceMode !== "linked" && appearanceMode !== "separate") throw new Error("外观控制模式无效");
    const islandRaw = candidate.islandAppearance ?? null; // null/缺失表示旧配置，不写回也不迁移。
    let islandAppearance: IslandAppearance | null = null;
    if (islandRaw !== null) {
        if (typeof islandRaw !== "object" || Array.isArray(islandRaw)) throw new Error("浮岛主题数据无效");
        const island = islandRaw as Record<string, unknown>;
        if (island.theme !== "system" && island.theme !== "light" && island.theme !== "dark") throw new Error("浮岛深浅模式无效");
        if (typeof island.accentColor !== "string" || !/^#[0-9a-f]{6}$/i.test(island.accentColor)) throw new Error("浮岛主题色无效");
        if (typeof island.useWindowsAccentColor !== "boolean") throw new Error("浮岛 Windows 主题色开关无效");
        islandAppearance = { theme: island.theme, accentColor: island.accentColor, useWindowsAccentColor: island.useWindowsAccentColor };
    }
    if (typeof cornerRadius !== "number" || !Number.isInteger(cornerRadius) || cornerRadius < 0 || cornerRadius > 12) throw new Error("圆角数据无效");
    if (typeof fontSize !== "number" || !Number.isInteger(fontSize) || fontSize < 12 || fontSize > 18) throw new Error("字号数据无效");
    if (typeof fontFamily !== "string" || !isFontFamilyName(fontFamily)) throw new Error("字体数据无效");
    const features = {
        clockEnabled: true,
        weatherEnabled: false,
        musicEnabled: false,
        collectEnabled: true,
        collectAutoSaveOnExit: false,
        musicShowSource: true,
        musicLyricsEnabled: true,
        musicSpectrumEnabled: false,
        clockHour12: false,
        clockShowSeconds: true,
        debugEnabled: true,
        debugShowDetails: true,
        componentSnap: true,
        followSystemReducedMotion: true,
        interfaceAnimations: true,
        folderPortalEnabled: true,
        pauseOnFullscreen: false,
        pauseOnFocus: false,
        islandEnabled: false,
        islandHideOnScreenshot: true,
        islandHideOnFullscreen: true,
    }; // 旧配置默认行为。
    for (const key of Object.keys(features) as (keyof typeof features)[]) {
        if (candidate[key] === undefined) continue;
        if (typeof candidate[key] !== "boolean") throw new Error("功能格子配置无效");
        features[key] = candidate[key];
    }
    if (
        candidate.collectFileImportMode !== undefined &&
        candidate.collectFileImportMode !== "copy" &&
        candidate.collectFileImportMode !== "move" &&
        candidate.collectFileImportMode !== "link"
    )
        throw new Error("文件收入方式无效");
    const collectFileImportMode = (candidate.collectFileImportMode as "copy" | "move" | "link" | undefined) ?? "copy";
    const collectFileCopyMoveLimitBytes =
        candidate.collectFileCopyMoveLimitBytes === undefined
            ? DEFAULT_COLLECT_COPY_MOVE_LIMIT_BYTES
            : candidate.collectFileCopyMoveLimitBytes; // 缺失配置沿用旧图片上限作为默认阈值。
    if (
        typeof collectFileCopyMoveLimitBytes !== "number" ||
        !Number.isSafeInteger(collectFileCopyMoveLimitBytes) ||
        collectFileCopyMoveLimitBytes < 0
    )
        throw new Error("文件复制/移动大小限制必须为非负安全整数（字节）");
    const collectImagePreviewWidth = candidate.collectImagePreviewWidth === undefined ? 78 : candidate.collectImagePreviewWidth; // 缺失配置使用当前默认值。
    if (
        typeof collectImagePreviewWidth !== "number" ||
        !Number.isInteger(collectImagePreviewWidth) ||
        collectImagePreviewWidth < 48 ||
        collectImagePreviewWidth > 156
    )
        throw new Error("图片预览宽度必须为 48 到 156 DIP 的整数");
    const musicSpectrumDevice = candidate.musicSpectrumDevice === undefined ? "" : candidate.musicSpectrumDevice; // 缺失配置跟随系统默认设备。
    if (typeof musicSpectrumDevice !== "string") throw new Error("频谱设备数据无效");
    const musicSpectrumBars = candidate.musicSpectrumBars === undefined ? 32 : candidate.musicSpectrumBars; // 缺失配置使用默认段数。
    if (typeof musicSpectrumBars !== "number" || !Number.isInteger(musicSpectrumBars) || musicSpectrumBars < 16 || musicSpectrumBars > 64)
        throw new Error("频谱段数必须为 16 到 64 的整数");
    const musicSpectrumFps = candidate.musicSpectrumFps === undefined ? 30 : candidate.musicSpectrumFps; // 缺失配置使用默认帧率。
    if (typeof musicSpectrumFps !== "number" || !Number.isInteger(musicSpectrumFps) || musicSpectrumFps < 15 || musicSpectrumFps > 60)
        throw new Error("频谱帧率必须为 15 到 60 的整数");
    const islandEdge = candidate.islandEdge === undefined ? "" : candidate.islandEdge; // 未设置时按顶部，偏移默认 0。
    if (islandEdge !== "" && islandEdge !== "top" && islandEdge !== "bottom" && islandEdge !== "left" && islandEdge !== "right")
        throw new Error("岛贴边方向无效");
    const islandOffset = candidate.islandOffset === undefined ? 0 : candidate.islandOffset; // 未设置时无偏移。
    if (typeof islandOffset !== "number" || !Number.isFinite(islandOffset)) throw new Error("岛偏移必须为有限的 DIP 数值");
    const islandRadius = candidate.islandRadius === undefined ? 12 : candidate.islandRadius; // 展开卡默认圆角。
    if (typeof islandRadius !== "number" || !Number.isInteger(islandRadius) || islandRadius < 0 || islandRadius > 16) throw new Error("岛圆角数据无效");
    const islandForm = candidate.islandForm === undefined ? "capsule" : candidate.islandForm; // 缺失配置使用胶囊形态。
    if (islandForm !== "capsule" && islandForm !== "notch") throw new Error("岛形态数据无效");
    const cards = candidate.islandCardOrder === undefined ? [] : candidate.islandCardOrder; // 与 Rust Vec<String> 边界一致。
    if (!Array.isArray(cards) || cards.some((card) => typeof card !== "string")) throw new Error("岛卡顺序数据无效");
    const islandCardOrder = [
        ...new Set(cards.filter((card: string) => ["official.", "plugin."].some((prefix) => card.startsWith(prefix) && card.length > prefix.length))),
    ].slice(0, 32); // 按首次出现顺序规范化。
    const islandWeatherSource = candidate.islandWeatherSource === undefined ? "" : candidate.islandWeatherSource; // 缺失配置尚未选择来源。
    if (islandWeatherSource !== "" && islandWeatherSource !== "qweather" && islandWeatherSource !== "foreca") throw new Error("浮岛天气来源无效");
    const islandWeatherCityId = candidate.islandWeatherCityId === undefined ? "" : candidate.islandWeatherCityId; // 缺失配置尚未选择城市。
    if (typeof islandWeatherCityId !== "string" || islandWeatherCityId.length > 1024 || /[\u0000-\u001f\u007f-\u009f]/.test(islandWeatherCityId))
        throw new Error("浮岛天气城市标识无效");
    if (islandWeatherCityId && !islandWeatherSource) throw new Error("浮岛天气城市必须同时选择来源");
    const anchorVisible = parseIslandAnchorVisible(candidate.islandAnchorVisible); // 缺字段为空映射；未知键与非布尔值拒绝整份配置。
    const pluginAnchorVisible = parseIslandPluginAnchorVisible(candidate.islandPluginAnchorVisible); // 逐卡锚点显示；与 Rust 同一条键与上限规则。
    const islandCardCollapsed = parseIslandCardFlags(candidate.islandCardCollapsed); // 缺失或非法项按未收起的空表处理。
    const islandMessageCardVisible = candidate.islandMessageCardVisible === undefined ? true : candidate.islandMessageCardVisible; // 消息卡缺省显示。
    if (typeof islandMessageCardVisible !== "boolean") throw new Error("消息通知卡显示开关无效");
    const islandMessageCardInitialized = candidate.islandMessageCardInitialized === undefined ? false : candidate.islandMessageCardInitialized; // 缺省未初始化，避免把旧配置误当用户关闭。
    if (typeof islandMessageCardInitialized !== "boolean") throw new Error("消息通知卡初始化标记无效");
    const islandCardCollapseMemory = parseIslandCardFlags(candidate.islandCardCollapseMemory); // 缺失视为逐卡记忆开启。
    const islandCardDefaultCollapsed = parseIslandCardFlags(candidate.islandCardDefaultCollapsed); // 缺失视为逐卡不默认收起。
    const islandCollectCollapsedCount = candidate.islandCollectCollapsedCount === undefined ? 3 : candidate.islandCollectCollapsedCount; // 收起时默认显示三条。
    if (typeof islandCollectCollapsedCount !== "number" || !Number.isInteger(islandCollectCollapsedCount) || islandCollectCollapsedCount < 1 || islandCollectCollapsedCount > 10)
        throw new Error("收集箱收起条数无效");
    const islandCollectCollapsedDefault = candidate.islandCollectCollapsedDefault === undefined ? true : candidate.islandCollectCollapsedDefault; // 收集箱默认收起。
    if (typeof islandCollectCollapsedDefault !== "boolean") throw new Error("收集箱默认收起开关无效");
    const disabledPlugins = parseDisabledPlugins(candidate.disabledPlugins); // 缺失、非数组和非法条目都按空或丢弃处理。
    const themePluginId = candidate.themePluginId ?? null; // 缺省不选择外部主题，不检查目录存在性。
    if (themePluginId !== null && (typeof themePluginId !== "string" || !themePluginId.trim())) throw new Error("主题插件标识无效");
    const themeBaseline = candidate.themeBaseline == null ? null : parseThemeBaseline(candidate.themeBaseline); // 仅校验保存值。
    return {
        theme: candidate.theme,
        themePluginId,
        themeBaseline,
        desktopAppearance: {
            theme: desktopAppearance.theme,
            accentColor: desktopAppearance.accentColor,
            useWindowsAccentColor: desktopAppearance.useWindowsAccentColor,
        },
        appearanceMode,
        islandAppearance,
        configDirectory,
        pluginDirectory,
        doubleClickToOpen: candidate.doubleClickToOpen,
        accentColor,
        useWindowsAccentColor,
        cornerRadius,
        fontFamily,
        fontSize,
        desktopGrid: parseGridPreferences(candidate.desktopGrid === undefined ? DEFAULT_DESKTOP_GRID : candidate.desktopGrid),
        fenceGrid: parseGridPreferences(candidate.fenceGrid === undefined ? DEFAULT_FENCE_GRID : candidate.fenceGrid),
        ...features,
        collectFileImportMode,
        collectFileCopyMoveLimitBytes,
        collectImagePreviewWidth,
        musicSpectrumDevice,
        musicSpectrumBars,
        musicSpectrumFps,
        islandEdge,
        islandOffset,
        islandRadius,
        islandForm,
        islandCardOrder,
        islandMessageCardVisible,
        islandMessageCardInitialized,
        islandAnchorVisible: anchorVisible,
        islandPluginAnchorVisible: pluginAnchorVisible,
        islandWeatherSource,
        islandWeatherCityId,
        islandCardCollapsed,
        islandCardCollapseMemory,
        islandCardDefaultCollapsed,
        islandCollectCollapsedCount,
        islandCollectCollapsedDefault,
        disabledPlugins,
        uiParams: parseUiParams(candidate.uiParams),
    };
};

/** 当前生效的浮岛外观：联动取顶层界面字段；分开时缺失的旧配置回落桌面。 */
export const resolvedIslandAppearance = (preferences: ApplicationPreferences): IslandAppearance =>
    preferences.appearanceMode === "linked"
        ? { theme: preferences.theme, accentColor: preferences.accentColor, useWindowsAccentColor: preferences.useWindowsAccentColor }
        : (preferences.islandAppearance ?? {
              theme: preferences.desktopAppearance.theme,
              accentColor: preferences.desktopAppearance.accentColor,
              useWindowsAccentColor: preferences.desktopAppearance.useWindowsAccentColor,
          });

/** 当前生效的桌面外观：联动取顶层界面字段；分开时用桌面组。 */
export const resolvedDesktopAppearance = (preferences: ApplicationPreferences): DesktopAppearance =>
    preferences.appearanceMode === "linked"
        ? { theme: preferences.theme, accentColor: preferences.accentColor, useWindowsAccentColor: preferences.useWindowsAccentColor }
        : preferences.desktopAppearance;


/** 设置层界面参数：键与数值校验同 Rust `normalize_ui_params`——字母/数字/点/连字符、有限数值、最多 128 条；非法条目丢弃。 */
export const parseUiParams = (value: unknown): Record<string, number> => {
    if (value === undefined || value === null) return {};
    if (typeof value !== "object" || Array.isArray(value)) throw new Error("界面参数设置层数据无效");
    const params: Record<string, number> = {}; // 通过校验的扁平键值。
    for (const [key, entry] of Object.entries(value as Record<string, unknown>)) {
        if (key.length === 0 || key.length > 128 || !/^[\w.-]+$/.test(key)) continue; // 非法键静默丢弃，不让整份偏好失效。
        if (typeof entry === "number" && Number.isFinite(entry)) params[key] = entry;
    }
    if (Object.keys(params).length > 128) throw new Error("界面参数设置层条目过多");
    return params;
};

/** 锚点显隐只接受 music、message、plugin 的布尔值；未知键与非布尔值拒绝整份配置。缺字段按空映射。 */
const parseIslandAnchorVisible = (value: unknown): Record<string, boolean> => {
    if (value === undefined) return {};
    if (typeof value !== "object" || value === null || Array.isArray(value)) throw new Error("浮岛锚点显隐数据无效");
    const visible: Record<string, boolean> = {}; // 已通过键与布尔校验的显隐。
    for (const [key, flag] of Object.entries(value)) {
        if (!(ISLAND_LEGACY_ANCHOR_KEYS as readonly string[]).includes(key)) throw new Error("浮岛锚点显隐键无效");
        if (typeof flag !== "boolean") throw new Error("浮岛锚点显隐数据无效");
        visible[key] = flag; // 旧 plugin 键原样保留，保存时不丢旧配置。
    }
    return visible;
};

/** 逐插件卡锚点显示：键必须是合法插件标识、值必须是布尔，最多 64 项；非法项拒绝整份配置。 */
const parseIslandPluginAnchorVisible = (value: unknown): Record<string, boolean> => {
    if (value === undefined) return {};
    if (typeof value !== "object" || value === null || Array.isArray(value)) throw new Error("浮岛插件锚点显隐数据无效");
    const entries = Object.entries(value);
    if (entries.length > ISLAND_PLUGIN_ANCHOR_LIMIT) throw new Error("浮岛插件锚点显隐项数超限");
    const visible: Record<string, boolean> = {};
    for (const [key, flag] of entries) {
        if (!isPluginComponentId(key)) throw new Error("浮岛插件锚点显隐键无效");
        if (typeof flag !== "boolean") throw new Error("浮岛插件锚点显隐数据无效");
        visible[key] = flag;
    }
    return visible;
};

/** 岛卡布尔表只保留 official. 或 plugin. 前缀的标识，最多 32 项。 */
const parseIslandCardFlags = (value: unknown): Record<string, boolean> => {
    if (typeof value !== "object" || value === null || Array.isArray(value)) return {};
    const kept: Record<string, boolean> = {}; // 合法岛卡及其开关值。
    for (const [key, flag] of Object.entries(value as Record<string, unknown>)) {
        if (typeof flag !== "boolean" || !["official.", "plugin."].some((prefix) => key.startsWith(prefix) && key.length > prefix.length)) continue;
        if (Object.keys(kept).length >= 32) break;
        kept[key] = flag;
    }
    return kept;
};

/** 停用名单只保留带 plugin. 前缀且前缀后仍有名称的标识，去重后最多 64 条。 */
const parseDisabledPlugins = (value: unknown): string[] => {
    if (!Array.isArray(value)) return [];
    const kept: string[] = []; // 按首次出现顺序保留的合法标识。
    const seen = new Set<string>(); // 已保留的标识。
    for (const item of value) {
        if (typeof item !== "string" || !item.startsWith("plugin.") || item.length <= "plugin.".length || seen.has(item) || kept.length >= 64) continue;
        seen.add(item);
        kept.push(item);
    }
    return kept;
};

/** 解析当前窗口实际使用的动画状态。 */
export const resolveAnimationsEnabled = (preferences: ApplicationPreferences | undefined, reducedMotion: boolean) =>
    (preferences?.followSystemReducedMotion ?? true) ? !reducedMotion : (preferences?.interfaceAnimations ?? true);

/** 校验设置窗口的完整初始状态。 */
export const parseSettingsSnapshot = (value: unknown): SettingsSnapshot => {
    if (typeof value !== "object" || value === null) throw new Error("设置数据无效");
    const candidate = value as Record<string, unknown>; // 等待边界校验的完整设置。
    if (typeof candidate.autostart !== "boolean" || typeof candidate.version !== "string" || !candidate.version) throw new Error("设置状态数据无效");
    if (typeof candidate.debugBuild !== "boolean") throw new Error("构建模式数据无效");
    return {
        preferences: parsePreferences(candidate.preferences),
        autostart: candidate.autostart,
        version: candidate.version,
        debugBuild: candidate.debugBuild,
    };
};

/** 已启用岛卡顺序上限；与 Rust 规范化一致。 */
export const ISLAND_CARD_ORDER_LIMIT = 32;

/** 消息通知卡的宿主身份；与插件卡共用 islandCardOrder 排序链，但不是插件格子。 */
export const ISLAND_MESSAGE_CARD_ID = "official.island-messages";

/** 消息通知卡是否在展开态渲染；缺省显示，与 bell 锚点开关互不影响。 */
export const islandMessageCardEnabled = (preferences: { islandMessageCardVisible?: boolean } | undefined): boolean => preferences?.islandMessageCardVisible !== false;

/** 消息通知卡的默认插入位置：天气之后；无天气时第一个插件卡之前；无插件则末尾。已在顺序里时不重复插。 */
export const insertIslandMessageCard = (order: readonly string[]): string[] => {
    if (order.includes(ISLAND_MESSAGE_CARD_ID)) return [...order];
    if (order.length >= ISLAND_CARD_ORDER_LIMIT) return [...order]; // 满额不插，避免挤掉既有卡。
    const weather = order.indexOf("official.weather");
    if (weather >= 0) return [...order.slice(0, weather + 1), ISLAND_MESSAGE_CARD_ID, ...order.slice(weather + 1)];
    const plugin = order.findIndex((id) => id.startsWith("plugin."));
    if (plugin >= 0) return [...order.slice(0, plugin), ISLAND_MESSAGE_CARD_ID, ...order.slice(plugin)];
    return [...order, ISLAND_MESSAGE_CARD_ID];
};

/** 首次采用的保存补丁：只插一次并置初始化标记；已初始化或没有偏好时不写。 */
export const islandMessageCardInitialization = (
    preferences: Pick<ApplicationPreferences, "islandCardOrder" | "islandMessageCardInitialized"> | undefined,
): { islandCardOrder: string[]; islandMessageCardInitialized: true } | undefined => {
    if (!preferences || preferences.islandMessageCardInitialized) return undefined;
    // 顺序已满且还没有消息槽时不写、不置标记，等腾出位置后重试，避免静默挤掉既有卡。
    if (!preferences.islandCardOrder.includes(ISLAND_MESSAGE_CARD_ID) && preferences.islandCardOrder.length >= ISLAND_CARD_ORDER_LIMIT) return undefined;
    return { islandCardOrder: insertIslandMessageCard(preferences.islandCardOrder), islandMessageCardInitialized: true };
};

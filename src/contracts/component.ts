import type { WorkspaceRect } from "./workspace";
import { isFontFamilyName } from "./settings.ts";
import { TILE_MIN_HEIGHT, TILE_MIN_WIDTH } from "./tile.ts";

/** 组件可以声明并由宿主授权的能力；插件可声明集合，官方组件仍按各自固定能力授权。 */
export type ComponentCapability =
    | "read-host-time"
    | "read-current-media"
    | "probe-service-status"
    | "loopback-channel"
    | "plugin-credential"
    | "plugin-credential-exchange"
    | "publish-island-message"
    | "open-uri";

/** 全部能力名称；清单与实例授权共用同一集合，未知名称在边界被拒绝。 */
export const COMPONENT_CAPABILITIES: readonly ComponentCapability[] = [
    "read-host-time",
    "read-current-media",
    "probe-service-status",
    "loopback-channel",
    "plugin-credential",
    "plugin-credential-exchange",
    "publish-island-message",
    "open-uri",
];

/** 插件呈现角色，缺省为格子。 */
export type ComponentRole = "tile" | "theme";

/** 主题自带的字体，由宿主注册进当前文档的字体集。 */
export interface ThemeFont {
    family: string; // 用户可见的字体族名，也是偏好里保存的值。
    file: string; // 插件根内的字体文件相对路径。
    weight: number; // 字重，100–900。
    style: "normal" | "italic"; // 字形。
}

/** 通过偏好校验的主题外观覆盖，null 表示不覆盖。 */
/** 一套界面调色板令牌：13 个 `--color-*` 的 camelCase 形式。 */
export interface UiTokens {
    background?: string;
    surface?: string;
    subtle?: string;
    border?: string;
    text?: string;
    muted?: string;
    ready?: string;
    active?: string;
    action?: string;
    actionHover?: string;
    actionText?: string;
    error?: string;
    errorSurface?: string;
}

/** 主题界面调色板：浅/深各可只写部分键。 */
export interface ThemeUiTokens {
    light?: UiTokens;
    dark?: UiTokens;
}

export interface ThemeAppearance {
    accentColor: string | null;
    desktopAccentColor: string | null;
    cornerRadius: number | null;
    islandRadius: number | null; // 岛展开卡圆角。
    fontFamily: string | null;
    fontSize: number | null;
}

/** 类型级尺寸，只用于创建默认外框与该实例的有效下限。 */
export interface ComponentTileSize {
    width: number; // 宽度，DIP。
    height: number; // 高度，DIP。
}

/** 插件声明的一种格子类型。键写进实例 state 的 tileType。 */
export interface ComponentTileType {
    key: string; // 作者代码里的稳定标识，也是 state 里保存的值。
    name: string; // 创建菜单里显示的名称。
    defaultSize: ComponentTileSize | null; // 创建时的默认外框，未声明为 null。
    minimumSize: ComponentTileSize | null; // 该类型的有效下限，未声明为 null。
}

export type ThemeUiValue = string | number | boolean | { light?: string | number | boolean; dark?: string | number | boolean };

/** 一个官方组件的版本化清单。 */
export interface ComponentManifest {
    id: string;
    name: string;
    entry: string;
    script: string; // 插件根内的脚本相对路径。官方清单为空串；主题没有入口文件时同样为空串。
    role?: ComponentRole; // 缺省为 tile。
    stylesheet?: string; // 插件根内的主题样式表路径。
    stylesheetCacheKey?: string; // 仅用于主题样式表 URL 缓存失效。
    themeUiTokens?: ThemeUiTokens | null; // 主题声明的界面调色板（浅/深各一套）；非主题为 null。
    themeUi?: Record<string, ThemeUiValue> | null; // 主题声明的扁平 UI 参数；非主题或未声明为 null。
    iconPath: string; // 插件根内的图标相对路径；未声明为空串。
    themeAppearance?: ThemeAppearance | null; // 非主题为 null。
    themeFonts?: ThemeFont[]; // 主题自带的字体，非主题缺省为空。
    requiredCapabilities: ComponentCapability[];
    // 用户是否可从工作区入口创建该组件的新实例。
    creatable: boolean;
    // 用户是否可移除该组件的实例。
    removable: boolean;
    island?: boolean; // 清单是否允许上岛，缺省为 false。
    maxTiles: number; // 可创建的格子上限。0 表示不限。
    tileTypes: ComponentTileType[]; // 插件声明的格子类型，第一项为默认类型。空表示隐式单类型。
    version?: string; // 插件版本。缺省不展示。
    description?: string; // 插件简介。缺省不展示。
    author?: string; // 插件作者。缺省时信息行不拼 @。
    repository?: string; // 仓库地址。只表示有没有，页面不拿它打开。
    updatedAt?: string; // 版本日期（YYYY-MM-DD）。未声明时信息栏不展示该行。
    persistenceVersion: number;
}

/** 工作区持久化的一个组件实例。 */
export interface ComponentInstanceSnapshot {
    instanceId: string;
    componentId: string;
    monitorId: string;
    projectionMonitorId: string | null;
    projectionBounds: WorkspaceRect | null;
    bounds: WorkspaceRect;
    stateVersion: number;
    state: unknown;
}

/** 一个组件实例当前的隔离加载状态。 */
export type ComponentLoadStatus = "ready" | "failed";

/** Component Runtime 发布给前端的一个实例注册结果。 */
export interface ComponentRegistrationSnapshot {
    instanceId: string;
    componentId: string;
    entry: string | null;
    authorizedCapabilities: ComponentCapability[];
    status: ComponentLoadStatus;
    error: string | null;
}

/** 一个未能进入官方组件注册表的清单失败结果。 */
export interface ComponentRegistrationFailure {
    componentId: string;
    message: string;
}

/** Component Runtime 的不可变注册表和实例快照。 */
export interface ComponentRuntimeSnapshot {
    revision: number;
    manifests: ComponentManifest[];
    instances: ComponentRegistrationSnapshot[];
    failures: ComponentRegistrationFailure[];
}

/** 插件 loopback 通道收到数据后的通知种类前缀。 */
export const LOOPBACK_EVENT_PREFIX = "loopback-data:";

/** 宿主定时发布给已授权组件的事件。 */
export interface ComponentHostEvent {
    sequence: number;
    kind: "time-tick" | `loopback-data:${string}`;
    unixMillis: number;
}

/** 服务探活的四档状态，未知不得当成离线。 */
export type ProbeLevel = "ok" | "warn" | "off" | "unknown";

/** 服务探活的结构化结果，时长由前端用 startTime 现算。 */
export interface ProbeServiceStatus {
    level: ProbeLevel;
    startTime: number | null;
    checkedAt: number;
}

/** 一次受能力检查保护的组件宿主调用结果。 */
export interface ComponentCapabilityResult {
    instanceId: string;
    capability: ComponentCapability;
    payload: { unixMillis: number } | ProbeServiceStatus;
}

/** 标识组件清单、实例或宿主事件契约错误。 */
export class ComponentContractError extends Error {
    readonly code = "invalid-component-contract"; // 可稳定检索的契约错误码。

    /** 创建组件公开契约错误。 */
    constructor() {
        super("组件运行时数据无效");
        this.name = "ComponentContractError";
    }
}

/** 判断未知值是否为有限数字。 */
const isFiniteNumber = (value: unknown): value is number => typeof value === "number" && Number.isFinite(value);

/** 持久边界遵守公共底线，临时投射可以适应更小的视口。 */
const parseBounds = (value: unknown, projection = false): WorkspaceRect => {
    if (typeof value !== "object" || value === null) throw new ComponentContractError();
    const candidate = value as Record<string, unknown>; // 等待字段校验的组件边界。
    if (!isFiniteNumber(candidate.left) || !isFiniteNumber(candidate.top)) throw new ComponentContractError();
    if (!isFiniteNumber(candidate.width) || candidate.width <= 0 || !isFiniteNumber(candidate.height) || candidate.height <= 0)
        throw new ComponentContractError();
    if (!projection && (candidate.width < TILE_MIN_WIDTH || candidate.height < TILE_MIN_HEIGHT)) throw new ComponentContractError();
    return { left: candidate.left, top: candidate.top, width: candidate.width, height: candidate.height };
};

/** 校验一个工作区组件实例。 */
export const parseComponentInstanceSnapshot = (value: unknown): ComponentInstanceSnapshot => {
    if (typeof value !== "object" || value === null) throw new ComponentContractError();
    const candidate = value as Record<string, unknown>; // 等待字段校验的组件实例。
    if (typeof candidate.instanceId !== "string" || candidate.instanceId.length === 0) throw new ComponentContractError();
    if (typeof candidate.componentId !== "string" || candidate.componentId.length === 0) throw new ComponentContractError();
    if (typeof candidate.monitorId !== "string") throw new ComponentContractError();
    if (candidate.projectionMonitorId !== null && typeof candidate.projectionMonitorId !== "string") throw new ComponentContractError();
    if (!Number.isSafeInteger(candidate.stateVersion) || (candidate.stateVersion as number) <= 0) throw new ComponentContractError();
    return {
        instanceId: candidate.instanceId,
        componentId: candidate.componentId,
        monitorId: candidate.monitorId,
        projectionMonitorId: candidate.projectionMonitorId as string | null,
        projectionBounds: candidate.projectionBounds === null ? null : parseBounds(candidate.projectionBounds, true),
        bounds: parseBounds(candidate.bounds),
        stateVersion: candidate.stateVersion as number,
        state: candidate.state,
    };
};

/** 校验组件能力名称；新增的通用能力与原有能力共用同一份白名单。 */
const parseCapability = (value: unknown): ComponentCapability => {
    if (typeof value !== "string" || !(COMPONENT_CAPABILITIES as readonly string[]).includes(value)) throw new ComponentContractError();
    return value as ComponentCapability;
};

/** 可缺省的短文本。空串当没写，别的类型拒绝。 */
const parseOptionalText = (value: unknown): string | undefined => {
    if (value === undefined || value === "") return undefined;
    if (typeof value !== "string") throw new ComponentContractError();
    return value;
};

/** 格子上限。缺省和 0 都是不限，负数与非整数拒绝。 */
const parseMaxTiles = (value: unknown): number => {
    if (value === undefined || value === 0) return 0;
    if (!Number.isSafeInteger(value) || (value as number) < 0) throw new ComponentContractError();
    return value as number;
};

/** 校验可缺省的创建或移除声明，缺失按不可用处理。 */
const parseDeclarationFlag = (value: unknown): boolean => {
    if (value === undefined) return false;
    if (typeof value !== "boolean") throw new ComponentContractError();
    return value;
};

/** 校验主题外观覆盖，沿用偏好值域，不把缺省项变成覆盖值。 */
const UI_TOKEN_KEYS = ["background", "surface", "subtle", "border", "text", "muted", "ready", "active", "action", "actionHover", "actionText", "error", "errorSurface"] as const;

/** 解析一套界面令牌：未知键忽略，值必须是字符串；非对象视为非法。 */
const parseUiTokens = (raw: unknown): UiTokens | undefined => {
    if (raw === undefined || raw === null) return undefined;
    if (typeof raw !== "object" || Array.isArray(raw)) throw new ComponentContractError();
    const source = raw as Record<string, unknown>;
    const tokens: UiTokens = {};
    for (const key of UI_TOKEN_KEYS) {
        const value = source[key];
        if (value === undefined || value === null) continue;
        if (typeof value !== "string") throw new ComponentContractError();
        tokens[key] = value;
    }
    return tokens;
};

/** 解析主题界面调色板：非对象返回 null，浅/深各走同一套键解析。 */
const parseThemeUiTokens = (raw: unknown): ThemeUiTokens | null => {
    if (raw === undefined || raw === null) return null;
    if (typeof raw !== "object" || Array.isArray(raw)) throw new ComponentContractError();
    const source = raw as Record<string, unknown>;
    const tokens: ThemeUiTokens = {};
    const light = parseUiTokens(source.light);
    const dark = parseUiTokens(source.dark);
    if (light) tokens.light = light;
    if (dark) tokens.dark = dark;
    return tokens;
};

const parseThemeUiValue = (value: unknown): ThemeUiValue => {
    if (typeof value === "string" || typeof value === "boolean") return value;
    if (typeof value === "number" && Number.isFinite(value)) return value;
    if (typeof value === "object" && value !== null && !Array.isArray(value)) {
        const modes = value as Record<string, unknown>;
        const keys = Object.keys(modes);
        if (keys.length === 0 || !keys.every((mode) => mode === "light" || mode === "dark")) throw new ComponentContractError();
        const resolved: { light?: string | number | boolean; dark?: string | number | boolean } = {};
        for (const mode of ["light", "dark"] as const) {
            const item = modes[mode];
            if (item === undefined) continue;
            if (typeof item === "string" || typeof item === "boolean") resolved[mode] = item;
            else if (typeof item === "number" && Number.isFinite(item)) resolved[mode] = item;
            else throw new ComponentContractError();
        }
        return resolved;
    }
    throw new ComponentContractError();
};

const parseThemeUi = (raw: unknown): Record<string, ThemeUiValue> | null => {
    if (raw === undefined || raw === null) return null;
    if (typeof raw !== "object" || Array.isArray(raw)) throw new ComponentContractError();
    const ui: Record<string, ThemeUiValue> = {};
    for (const [key, value] of Object.entries(raw as Record<string, unknown>)) ui[key] = parseThemeUiValue(value);
    return ui;
};

const parseThemeAppearance = (value: unknown): ThemeAppearance | null => {
    if (value === undefined || value === null) return null;
    if (typeof value !== "object" || Array.isArray(value)) throw new ComponentContractError();
    const item = value as Record<string, unknown>; // 待校验的覆盖字段。
    for (const key of ["accentColor", "desktopAccentColor"]) {
        if (item[key] != null && (typeof item[key] !== "string" || !/^#[0-9a-f]{6}$/i.test(item[key]))) throw new ComponentContractError();
    }
    for (const [key, min, max] of [
        ["cornerRadius", 0, 12],
        ["islandRadius", 0, 16],
        ["fontSize", 12, 18],
    ] as const) {
        const field = item[key]; // 待校验的整数范围。
        if (field != null && (typeof field !== "number" || !Number.isInteger(field) || field < min || field > max)) throw new ComponentContractError();
    }
    if (item.fontFamily != null && !isFontFamilyName(item.fontFamily)) throw new ComponentContractError();
    return {
        accentColor: (item.accentColor ?? null) as string | null,
        desktopAccentColor: (item.desktopAccentColor ?? null) as string | null,
        cornerRadius: (item.cornerRadius ?? null) as number | null,
        islandRadius: (item.islandRadius ?? null) as number | null,
        fontFamily: (item.fontFamily ?? null) as string | null,
        fontSize: (item.fontSize ?? null) as number | null,
    };
};

/** 校验类型级尺寸：宽高都是正数，缺失或非法时返回 null，由宿主退回公共值。 */
const parseTileSize = (value: unknown): ComponentTileSize | null => {
    if (value === undefined || value === null) return null;
    if (typeof value !== "object" || Array.isArray(value)) return null;
    const item = value as Record<string, unknown>; // 待校验的宽高。
    if (!isFiniteNumber(item.width) || item.width <= 0 || !isFiniteNumber(item.height) || item.height <= 0) return null;
    return { width: item.width, height: item.height };
};

/** 校验格子类型：键与显示名都非空，键不重复。缺省为空，表示隐式单类型。 */
const parseTileTypes = (value: unknown): ComponentTileType[] => {
    if (value === undefined || value === null) return [];
    if (!Array.isArray(value)) throw new ComponentContractError();
    const keys = new Set<string>(); // 已出现的键，用于拒绝重复。
    return value.map((tileType): ComponentTileType => {
        if (typeof tileType !== "object" || tileType === null) throw new ComponentContractError();
        const item = tileType as Record<string, unknown>; // 待校验的类型声明。
        if (typeof item.key !== "string" || !item.key || keys.has(item.key)) throw new ComponentContractError();
        if (typeof item.name !== "string" || !item.name) throw new ComponentContractError();
        keys.add(item.key);
        return { key: item.key, name: item.name, defaultSize: parseTileSize(item.defaultSize), minimumSize: parseTileSize(item.minimumSize) };
    });
};

/** 校验主题自带字体：族名走公共规则，文件只认插件根内的字体扩展名。 */
const parseThemeFonts = (value: unknown): ThemeFont[] => {
    if (value === undefined || value === null) return [];
    if (!Array.isArray(value)) throw new ComponentContractError();
    if (value.length > 4) throw new ComponentContractError();
    return value.map((font): ThemeFont => {
        if (typeof font !== "object" || font === null) throw new ComponentContractError();
        const item = font as Record<string, unknown>; // 待校验的字体声明。
        if (!isFontFamilyName(item.family)) throw new ComponentContractError();
        if (typeof item.file !== "string" || item.file.startsWith("/") || item.file.includes("..") || !/\.(woff2|woff|ttf|otf)$/.test(item.file))
            throw new ComponentContractError();
        if (!Number.isInteger(item.weight) || (item.weight as number) < 100 || (item.weight as number) > 900) throw new ComponentContractError();
        if (item.style !== "normal" && item.style !== "italic") throw new ComponentContractError();
        return { family: item.family, file: item.file, weight: item.weight as number, style: item.style };
    });
};

/** 校验组件运行时快照。 */
export const parseComponentRuntimeSnapshot = (value: unknown): ComponentRuntimeSnapshot => {
    if (typeof value !== "object" || value === null) throw new ComponentContractError();
    const candidate = value as Record<string, unknown>; // 等待字段校验的组件运行时快照。
    if (!Number.isSafeInteger(candidate.revision) || (candidate.revision as number) < 0) throw new ComponentContractError();
    if (!Array.isArray(candidate.manifests) || !Array.isArray(candidate.instances) || !Array.isArray(candidate.failures)) throw new ComponentContractError();
    const manifests = candidate.manifests.map((manifest): ComponentManifest => {
        if (typeof manifest !== "object" || manifest === null) throw new ComponentContractError();
        const item = manifest as Record<string, unknown>; // 等待字段校验的官方组件清单。
        if (typeof item.id !== "string" || typeof item.name !== "string" || typeof item.entry !== "string" || typeof item.script !== "string")
            throw new ComponentContractError();
        if (!Array.isArray(item.requiredCapabilities) || !Number.isSafeInteger(item.persistenceVersion) || (item.persistenceVersion as number) <= 0)
            throw new ComponentContractError();
        const role = item.role ?? "tile"; // 缺省保持格子角色。
        if (role !== "tile" && role !== "theme") throw new ComponentContractError();
        const stylesheet = item.stylesheet ?? ""; // 非主题没有样式表。
        if (typeof stylesheet !== "string") throw new ComponentContractError(); // 主题可以没有样式表（纯数据主题）。
        return {
            role,
            stylesheet,
            themeAppearance: parseThemeAppearance(item.themeAppearance),
            themeUiTokens: parseThemeUiTokens(item.themeUiTokens),
            themeUi: parseThemeUi(item.themeUi),
            themeFonts: parseThemeFonts(item.themeFonts),
            id: item.id,
            name: item.name,
            entry: item.entry,
            script: item.script,
            requiredCapabilities: item.requiredCapabilities.map(parseCapability),
            creatable: parseDeclarationFlag(item.creatable),
            removable: parseDeclarationFlag(item.removable),
            island: parseDeclarationFlag(item.island),
            maxTiles: parseMaxTiles(item.maxTiles),
            tileTypes: parseTileTypes(item.tileTypes),
            version: parseOptionalText(item.version),
            stylesheetCacheKey: parseOptionalText(item.stylesheetCacheKey),
            iconPath: parseOptionalText(item.iconPath) ?? "",
            description: parseOptionalText(item.description),
            author: parseOptionalText(item.author),
            repository: parseOptionalText(item.repository),
            updatedAt: parseOptionalText(item.updatedAt),
            persistenceVersion: item.persistenceVersion as number,
        };
    });
    const instances = candidate.instances.map((instance) => {
        if (typeof instance !== "object" || instance === null) throw new ComponentContractError();
        const item = instance as Record<string, unknown>; // 等待字段校验的组件注册结果。
        if (typeof item.instanceId !== "string" || typeof item.componentId !== "string") throw new ComponentContractError();
        if (item.entry !== null && typeof item.entry !== "string") throw new ComponentContractError();
        if (!Array.isArray(item.authorizedCapabilities) || (item.status !== "ready" && item.status !== "failed")) throw new ComponentContractError();
        if (item.error !== null && typeof item.error !== "string") throw new ComponentContractError();
        const status: ComponentLoadStatus = item.status; // 已完成公开协议校验的组件加载状态。
        return {
            instanceId: item.instanceId,
            componentId: item.componentId,
            entry: item.entry as string | null,
            authorizedCapabilities: item.authorizedCapabilities.map(parseCapability),
            status,
            error: item.error as string | null,
        };
    });
    const failures = candidate.failures.map((failure) => {
        if (typeof failure !== "object" || failure === null) throw new ComponentContractError();
        const item = failure as Record<string, unknown>; // 等待字段校验的清单失败结果。
        if (typeof item.componentId !== "string" || typeof item.message !== "string") throw new ComponentContractError();
        return { componentId: item.componentId, message: item.message };
    });
    return { revision: candidate.revision as number, manifests, instances, failures };
};

/** 校验组件宿主事件：时间滴答或某条 loopback 通道的数据通知。 */
export const parseComponentHostEvent = (value: unknown): ComponentHostEvent => {
    if (typeof value !== "object" || value === null) throw new ComponentContractError();
    const candidate = value as Record<string, unknown>; // 等待字段校验的组件宿主事件。
    if (!Number.isSafeInteger(candidate.sequence) || (candidate.sequence as number) <= 0) throw new ComponentContractError();
    if (!Number.isSafeInteger(candidate.unixMillis)) throw new ComponentContractError();
    const kind = candidate.kind; // 事件种类决定后续读取哪个通道。
    if (typeof kind !== "string") throw new ComponentContractError();
    if (kind !== "time-tick" && !(kind.startsWith(LOOPBACK_EVENT_PREFIX) && kind.length > LOOPBACK_EVENT_PREFIX.length)) throw new ComponentContractError();
    return { sequence: candidate.sequence as number, kind: kind as ComponentHostEvent["kind"], unixMillis: candidate.unixMillis as number };
};

/** 按能力校验载荷：探活只接受固定四档，出现其它值时拒绝。 */
export const parseComponentCapabilityResult = (value: unknown): ComponentCapabilityResult => {
    if (typeof value !== "object" || value === null) throw new ComponentContractError();
    const candidate = value as Record<string, unknown>; // 等待字段校验的组件能力结果。
    if (typeof candidate.instanceId !== "string") throw new ComponentContractError();
    const capability = parseCapability(candidate.capability);
    if (typeof candidate.payload !== "object" || candidate.payload === null) throw new ComponentContractError();
    const payload = candidate.payload as Record<string, unknown>; // 当前能力的结构化载荷，字段由能力决定。
    if (capability === "probe-service-status") return { instanceId: candidate.instanceId, capability, payload: parseProbeServiceStatus(payload) };
    if (!Number.isSafeInteger(payload.unixMillis)) throw new ComponentContractError();
    return { instanceId: candidate.instanceId, capability, payload: { unixMillis: payload.unixMillis as number } };
};

/** 校验探活载荷：只有 ok 带启动时间，其它档一律为 null。 */
const parseProbeServiceStatus = (payload: Record<string, unknown>): ProbeServiceStatus => {
    const level = payload.level;
    if (level !== "ok" && level !== "warn" && level !== "off" && level !== "unknown") throw new ComponentContractError();
    if (!Number.isSafeInteger(payload.checkedAt) || (payload.checkedAt as number) <= 0) throw new ComponentContractError();
    if (level === "ok") {
        if (!Number.isSafeInteger(payload.startTime) || (payload.startTime as number) <= 0) throw new ComponentContractError();
        return { level, startTime: payload.startTime as number, checkedAt: payload.checkedAt as number };
    }
    if (payload.startTime !== null) throw new ComponentContractError();
    return { level, startTime: null, checkedAt: payload.checkedAt as number };
};

/** 宿主兑换请求：宿主向本机地址取回一条秘密并直接落槽，插件只拿存储结果。 */
export interface PluginCredentialExchange
{
    url: string; // 仅本机回环地址，由宿主校验。
    body: unknown; // 请求 JSON 正文，可缺省。
    extract: string; // 从响应 JSON 顶层取值的字段名，例如 token。
}

/** 兑换只报告是否已落槽，永不回传秘密。 */
export interface PluginCredentialExchangeResult
{
    stored: boolean; // true 表示已写入实例自己的凭据槽位。
}

/** 校验兑换结果；只有明确存储成功才算成功，未知字段或缺失按契约错误处理。 */
export const parsePluginCredentialExchangeResult = (value: unknown): PluginCredentialExchangeResult => {
    if (typeof value !== "object" || value === null) throw new ComponentContractError();
    const item = value as Record<string, unknown>; // 待校验的兑换结果。
    if (item.stored !== true) throw new ComponentContractError();
    return { stored: true };
};

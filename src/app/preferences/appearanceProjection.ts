import type { ApplicationPreferences } from "../../contracts/settings.ts";
import type { ThemeUiTokens } from "../../contracts/component.ts";
import { interfaceFontStack } from "../../features/settings/appearance/themeFonts.ts";

/** 外观解析只需要偏好中的主题、强调色、圆角、字体与两组网格。 */
export type AppearancePreferences = Pick<
    ApplicationPreferences,
    "theme" | "desktopAppearance" | "accentColor" | "useWindowsAccentColor" | "cornerRadius" | "islandRadius" | "fontFamily" | "fontSize" | "desktopGrid" | "fenceGrid"
>;

/** 解析后的外观：界面与桌面深浅模式，以及写到文档根上的 CSS 自定义属性。 */
export interface AppearanceProjection {
    theme: string; // 界面与自绘菜单的实际深浅模式。
    desktopTheme: string; // 桌面层独立解析的深浅模式。
    variables: Record<string, string>; // 文档根 CSS 自定义属性；偏好未加载时为空。
}

/** 文档根样式的最小形状；测试替身可只实现 setProperty。 */
interface AppearanceStyle {
    setProperty: (name: string, value: string) => void;
    removeProperty?: (name: string) => void;
}

/** 文档根的最小形状；测试用普通对象替换，生产传真实 `Document`。 */
export interface AppearanceRoot {
    documentElement: {
        dataset: { [key: string]: string | undefined };
        style: AppearanceStyle;
    };
}

/** `system` 按当前系统深浅模式展开，显式模式原样返回。 */
const resolveTheme = (theme: string, systemDark: boolean) => (theme === "system" ? (systemDark ? "dark" : "light") : theme);

/** 主题可覆盖的 13 个界面令牌键与对应 CSS 变量名（camelCase → kebab-case）。 */
const UI_TOKEN_VARIABLES: Record<keyof NonNullable<ThemeUiTokens["light"]>, string> = {
    background: "--color-background",
    surface: "--color-surface",
    subtle: "--color-subtle",
    border: "--color-border",
    text: "--color-text",
    muted: "--color-muted",
    ready: "--color-ready",
    active: "--color-active",
    action: "--color-action",
    actionHover: "--color-action-hover",
    actionText: "--color-action-text",
    error: "--color-error",
    errorSurface: "--color-error-surface",
};

/** 主题 ui 值：标量或浅/深两套；颜色多数按模式声明。 */
type ThemeUiValue = string | number | boolean | { light?: string | number | boolean; dark?: string | number | boolean };

/** 主题 `ui` 扁平键 → 页面 CSS 变量；颜色/字体取字符串，尺寸取数值（DIP）。 */
const THEME_UI_VARIABLES: Record<string, string> = {
    "settings.color.background": "--color-background",
    "settings.color.surface": "--color-surface",
    "settings.color.subtle": "--color-subtle",
    "settings.color.border": "--color-border",
    "settings.color.text": "--color-text",
    "settings.color.muted": "--color-muted",
    "settings.color.ready": "--color-ready",
    "settings.color.active": "--color-active",
    "settings.color.action": "--color-action",
    "settings.color.actionHover": "--color-action-hover",
    "settings.color.actionText": "--color-action-text",
    "settings.color.error": "--color-error",
    "settings.color.errorSurface": "--color-error-surface",
    "settings.radius.surface": "--surface-radius",
    "settings.radius.island": "--island-radius",
    "settings.font.family": "--interface-font",
    "settings.font.size": "--interface-font-size",
};

/** 尺寸类键写成 px；字体族走与偏好相同的字体栈；浅/深对象按当前模式取值。 */
const themeUiValue = (name: string, value: ThemeUiValue, dark: boolean): string | null => {
    const scalar = typeof value === "object" && value !== null ? (dark ? value.dark : value.light) : value;
    if (scalar === undefined) return null;
    if (typeof scalar === "number") return Number.isFinite(scalar) ? `${scalar}px` : null;
    if (typeof scalar === "boolean") return null; // 布尔令牌不属于 CSS 变量投影。
    if (!scalar) return null;
    return name === "--interface-font" ? interfaceFontStack(scalar) : scalar;
};

/** 强调色：跟随系统且已读到系统颜色时用系统值，读取失败或未开启时保留自定义颜色。 */
const resolveAccent = (useWindowsAccentColor: boolean, customColor: string, windowsAccentColor: string | undefined) =>
    useWindowsAccentColor ? (windowsAccentColor ?? customColor) : customColor;

/**
 * 解析当前外观：界面与桌面各自解析系统深浅模式，强调色各自决定是否跟随系统。
 * 只做纯计算，不读写 DOM；偏好未加载时只给出系统深浅模式。
 */
export const resolveAppearance = (preferences: AppearancePreferences | undefined, systemDark: boolean, windowsAccentColor: string | undefined, themeUiTokens?: ThemeUiTokens | null, themeUi?: Record<string, ThemeUiValue> | null): AppearanceProjection => {
    const theme = resolveTheme(preferences?.theme ?? "system", systemDark); // 加载期间沿用系统主题。
    const desktopTheme = resolveTheme(preferences?.desktopAppearance.theme ?? "system", systemDark); // 桌面独立解析系统深浅模式。
    if (!preferences) return { theme, desktopTheme, variables: {} };
    const accent = resolveAccent(preferences.useWindowsAccentColor, preferences.accentColor, windowsAccentColor); // 界面强调色。
    const desktop = preferences.desktopAppearance; // 桌面主题保持独立。
    const variables: Record<string, string> = {
        "--color-focus": accent,
        "--color-accent": accent,
        "--interface-accent": accent,
        "--desktop-accent": resolveAccent(desktop.useWindowsAccentColor, desktop.accentColor, windowsAccentColor),
        "--surface-radius": `${preferences.cornerRadius}px`,
        "--island-radius": `${preferences.islandRadius}px`,
        "--interface-font": interfaceFontStack(preferences.fontFamily),
        "--interface-font-size": `${preferences.fontSize}px`,
    };
    for (const [scope, grid] of [
        ["desktop", preferences.desktopGrid],
        ["fence", preferences.fenceGrid],
    ] as const) {
        variables[`--${scope}-grid-width`] = `${grid.width}px`;
        variables[`--${scope}-grid-height`] = `${grid.height}px`;
        variables[`--${scope}-grid-column-gap`] = `${grid.columnGap}px`;
        variables[`--${scope}-grid-row-gap`] = `${grid.rowGap}px`;
    }
    // 主题界面令牌：按解析后的界面深浅模式取一套；内联变量压过样式表默认值。
    const tokens = themeUiTokens?.[theme === "dark" ? "dark" : "light"];
    if (tokens) {
        for (const [key, name] of Object.entries(UI_TOKEN_VARIABLES)) {
            const value = tokens[key as keyof NonNullable<ThemeUiTokens["light"]>];
            if (typeof value === "string" && value) variables[name] = value;
        }
    }
    // 主题 ui 段最后写入：同键优先于 uiTokens 与偏好投影，颜色/字体/半径共用一套变量。
    if (themeUi) {
        for (const [key, name] of Object.entries(THEME_UI_VARIABLES)) {
            const value = themeUi[key];
            if (value === undefined) continue;
            const resolved = themeUiValue(name, value, theme === "dark");
            if (resolved !== null) variables[name] = resolved;
        }
    }
    return { theme, desktopTheme, variables };
};

/** 把解析结果写到文档根：深浅模式用数据集，其余走 CSS 自定义属性。 */
export const applyAppearanceToDocument = (root: AppearanceRoot, projection: AppearanceProjection) => {
    root.documentElement.dataset.theme = projection.theme;
    root.documentElement.dataset.desktopTheme = projection.desktopTheme;
    // 先把界面令牌与主题 ui 投影的变量清回内置值，避免换到未声明主题时残留上一主题的内联值。
    for (const name of new Set([...Object.values(UI_TOKEN_VARIABLES), ...Object.values(THEME_UI_VARIABLES)])) (root.documentElement.style as AppearanceStyle & { removeProperty?: (name: string) => void }).removeProperty?.(name);
    for (const [name, value] of Object.entries(projection.variables)) root.documentElement.style.setProperty(name, value);
};

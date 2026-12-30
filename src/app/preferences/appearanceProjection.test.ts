import assert from "node:assert/strict";
import test from "node:test";

import {
    applyAppearanceToDocument,
    appearanceFingerprint,
    resolveAppearance,
    type AppearanceFingerprintPreferences,
    type AppearancePreferences,
} from "./appearanceProjection.ts";

/** 只带外观字段的偏好，其他字段与应用外观无关。 */
const preferences = (overrides: Partial<AppearancePreferences> = {}): AppearancePreferences => ({
    theme: "system",
    desktopAppearance: { theme: "system", accentColor: "#111111", useWindowsAccentColor: false },
    accentColor: "#22c55e",
    useWindowsAccentColor: false,
    cornerRadius: 8,
    islandRadius: 20,
    fontFamily: "宋律",
    fontSize: 14,
    desktopGrid: { width: 68, height: 90, columnGap: 10, rowGap: 8 },
    fenceGrid: { width: 68, height: 90, columnGap: 6, rowGap: 8 },
    ...overrides,
});

/** 外观指纹输入：在外观字段上补主题清单字段，额外字段用来模拟与外观无关的开关。 */
const fingerprintPreferences = (overrides: Partial<AppearanceFingerprintPreferences> = {}, unrelated: Record<string, unknown> = {}) => ({
    ...preferences(),
    themePluginId: "plugin.theme-blockorange",
    disabledPlugins: ["plugin.theme-blockorange"],
    ...overrides,
    ...unrelated,
});

test("外观指纹只跟随外观字段变化，切换无关布尔项不改变指纹", () => {
    const base = appearanceFingerprint(fingerprintPreferences());
    assert.equal(
        appearanceFingerprint(
            fingerprintPreferences({}, { doubleClickToOpen: true, islandEnabled: true, interfaceAnimations: false, followSystemReducedMotion: false, pauseOnFocus: true }),
        ),
        base,
        "无关布尔项不改变外观指纹",
    );
    // 字段插入顺序不同仍得到同一指纹，避免偏好对象浅拷贝顺序变化引发重投影。
    const reordered: AppearanceFingerprintPreferences = {
        disabledPlugins: ["plugin.theme-blockorange"],
        fenceGrid: { rowGap: 8, columnGap: 6, height: 90, width: 68 },
        desktopGrid: { rowGap: 8, columnGap: 10, height: 90, width: 68 },
        fontSize: 14,
        fontFamily: "宋律",
        islandRadius: 20,
        cornerRadius: 8,
        useWindowsAccentColor: false,
        accentColor: "#22c55e",
        desktopAppearance: { useWindowsAccentColor: false, accentColor: "#111111", theme: "system" },
        themePluginId: "plugin.theme-blockorange",
        theme: "system",
    };
    assert.equal(appearanceFingerprint(reordered), base, "字段插入顺序不影响指纹");
    const changes: Partial<AppearanceFingerprintPreferences>[] = [
        { theme: "dark" },
        { themePluginId: null },
        { disabledPlugins: [] },
        { accentColor: "#123456" },
        { useWindowsAccentColor: true },
        { cornerRadius: 12 },
        { islandRadius: 8 },
        { fontFamily: "Segoe UI" },
        { fontSize: 16 },
        { desktopAppearance: { theme: "light", accentColor: "#111111", useWindowsAccentColor: false } },
        { desktopAppearance: { theme: "system", accentColor: "#222222", useWindowsAccentColor: false } },
        { desktopAppearance: { theme: "system", accentColor: "#111111", useWindowsAccentColor: true } },
        { desktopGrid: { width: 72, height: 90, columnGap: 10, rowGap: 8 } },
        { fenceGrid: { width: 68, height: 90, columnGap: 6, rowGap: 12 } },
    ];
    for (const change of changes) {
        assert.notEqual(appearanceFingerprint(fingerprintPreferences(change)), base, `${JSON.stringify(change)} 应改变外观指纹`);
    }
    assert.notEqual(appearanceFingerprint(undefined), base, "偏好未加载与已加载的指纹不同");
});

test("偏好未加载时只按系统深浅模式给出主题，不写变量", () => {
    assert.deepEqual(resolveAppearance(undefined, true, undefined), { theme: "dark", desktopTheme: "dark", variables: {} });
    assert.deepEqual(resolveAppearance(undefined, false, undefined), { theme: "light", desktopTheme: "light", variables: {} });
});

test("界面与桌面各自解析系统主题", () => {
    const projection = resolveAppearance(preferences({ theme: "light" }), true, undefined);
    assert.equal(projection.theme, "light");
    assert.equal(projection.desktopTheme, "dark");
    assert.equal(
        resolveAppearance(preferences({ desktopAppearance: { theme: "dark", accentColor: "#111111", useWindowsAccentColor: false } }), false, undefined)
            .desktopTheme,
        "dark",
    );
});

test("强调色按界面与桌面各自决定是否跟随系统，读不到系统色时回退自定义色", () => {
    const followed = resolveAppearance(
        preferences({ useWindowsAccentColor: true, desktopAppearance: { theme: "system", accentColor: "#333333", useWindowsAccentColor: true } }),
        false,
        "#0ea5e9",
    );
    assert.equal(followed.variables["--color-accent"], "#0ea5e9");
    assert.equal(followed.variables["--desktop-accent"], "#0ea5e9");
    const missing = resolveAppearance(preferences({ useWindowsAccentColor: true }), false, undefined);
    assert.equal(missing.variables["--color-accent"], "#22c55e");
    const custom = resolveAppearance(preferences(), false, "#0ea5e9");
    assert.equal(custom.variables["--color-accent"], "#22c55e");
    assert.equal(custom.variables["--desktop-accent"], "#111111");
});

test("圆角、字体与两组网格写到对应变量", () => {
    const { variables } = resolveAppearance(preferences(), false, undefined);
    assert.equal(variables["--surface-radius"], "8px");
    assert.equal(variables["--island-radius"], "20px");
    assert.equal(variables["--interface-font-size"], "14px");
    assert.match(variables["--interface-font"], /宋律/);
    assert.equal(variables["--desktop-grid-width"], "68px");
    assert.equal(variables["--desktop-grid-column-gap"], "10px");
    assert.equal(variables["--fence-grid-row-gap"], "8px");
});

test("主题界面令牌按解析后的深浅模式写入变量", () => {
    const tokens = { light: { background: "#f7f5ef", actionHover: "#2f5f70", errorSurface: "#f6e8e4" }, dark: { background: "#10151a", text: "#e8e3d6" } };
    const light = resolveAppearance(preferences({ theme: "light" }), true, undefined, tokens);
    assert.equal(light.variables["--color-background"], "#f7f5ef");
    assert.equal(light.variables["--color-action-hover"], "#2f5f70");
    assert.equal(light.variables["--color-error-surface"], "#f6e8e4");
    assert.equal(light.variables["--color-text"], undefined, "浅色没有声明的键不写");
    const dark = resolveAppearance(preferences({ theme: "dark" }), false, undefined, tokens);
    assert.equal(dark.variables["--color-background"], "#10151a");
    assert.equal(dark.variables["--color-text"], "#e8e3d6");
    assert.equal(resolveAppearance(preferences(), false, undefined, null).variables["--color-background"], undefined, "没有令牌时不写界面令牌");
});

test("主题 ui 段投影颜色/字体/半径，并压过 uiTokens 同键", () => {
    const tokens = { light: { background: "#f7f5ef" } };
    const ui = {
        "settings.color.background": { light: "#101010", dark: "#1a1a1a" },
        "settings.color.text": "#e8e3d6",
        "settings.radius.surface": 3,
        "settings.radius.island": 4,
        "settings.font.family": "宋律",
        "settings.font.size": 12,
        "unknown.key": 1,
    };
    const light = resolveAppearance(preferences({ theme: "light" }), true, undefined, tokens, ui);
    assert.equal(light.variables["--color-background"], "#101010", "ui 段同键压过 uiTokens");
    assert.equal(light.variables["--color-text"], "#e8e3d6");
    assert.equal(light.variables["--surface-radius"], "3px");
    assert.equal(light.variables["--island-radius"], "4px");
    assert.equal(light.variables["--interface-font-size"], "12px");
    assert.match(light.variables["--interface-font"], /宋律/);
    assert.equal(light.variables["unknown.key"], undefined, "未知键不投影");
    const dark = resolveAppearance(preferences({ theme: "dark" }), true, undefined, null, ui);
    assert.equal(dark.variables["--color-background"], "#1a1a1a", "浅/深对象按当前模式取值");
});

test("主题 decoration 投影为根变量与开关数据属性，数值按类型写成 px/ms", () => {
    const ui = {
        "decoration.focus.style": "top",
        "decoration.focus.durationMs": 200,
        "decoration.bevel.style": "bevel",
        "decoration.bevel.size": 8,
        "decoration.ticks.style": "corners",
        "decoration.selection.style": "wash",
        "decoration.material.style": "plate",
        "decoration.typography.tabularNumbers": true,
        "decoration.typography.titleLetterSpacing": 1,
        "decoration.motion.durationMs": 240,
    };
    const { variables } = resolveAppearance(preferences(), false, undefined, null, ui);
    assert.equal(variables["--decoration-focus"], "top");
    assert.equal(variables["--decoration-focus-duration"], "200ms");
    assert.equal(variables["--decoration-bevel"], "bevel");
    assert.equal(variables["--bevel-size"], "8px");
    assert.equal(variables["--decoration-ticks"], "corners");
    assert.equal(variables["--decoration-selection"], "wash");
    assert.equal(variables["--decoration-material"], "plate");
    assert.equal(variables["--decoration-tabular-numbers"], "1");
    assert.equal(variables["--title-letter-spacing"], "1px");
    assert.equal(variables["--interface-transition-duration"], "240ms");
    const root = { documentElement: { dataset: {} as Record<string, string>, style: { setProperty: () => undefined, removeProperty: () => undefined } } };
    applyAppearanceToDocument(root, { theme: "light", desktopTheme: "light", variables });
    assert.equal(root.documentElement.dataset.decorationFocus, "top");
    assert.equal(root.documentElement.dataset.decorationBevel, "bevel");
    assert.equal(root.documentElement.dataset.decorationTicks, "corners");
    assert.equal(root.documentElement.dataset.decorationSelection, "wash");
    assert.equal(root.documentElement.dataset.decorationMaterial, "plate");
    assert.equal(root.documentElement.dataset.decorationTabularNumbers, "1");
    // 换到未声明装饰的主题：数据属性清掉，不残留上一主题的几何。
    applyAppearanceToDocument(root, { theme: "light", desktopTheme: "light", variables: {} });
    assert.equal(root.documentElement.dataset.decorationFocus, undefined);
    assert.equal(root.documentElement.dataset.decorationBevel, undefined);
    assert.equal(root.documentElement.dataset.decorationTabularNumbers, undefined);
});

test("应用外观前先清掉界面令牌与主题 ui 变量的内联值，避免换主题残留", () => {
    const removed: string[] = [];
    const root = {
        documentElement: {
            dataset: {} as Record<string, string>,
            style: {
                setProperty: () => undefined,
                removeProperty: (name: string) => {
                    removed.push(name);
                },
            },
        },
    };
    applyAppearanceToDocument(root, { theme: "light", desktopTheme: "light", variables: {} });
    assert.equal(removed.length, 27, "清掉 13 个界面令牌与 14 个主题 ui 变量：{removed}");
    assert.ok(removed.includes("--color-background") && removed.includes("--color-error-surface"));
    assert.ok(removed.includes("--surface-radius") && removed.includes("--interface-font-size"));
    assert.ok(removed.includes("--decoration-focus") && removed.includes("--bevel-size"));
});

test("把解析结果写到文档根的数据集与样式属性", () => {
    const written: Record<string, string> = {};
    const root = {
        documentElement: {
            dataset: {} as Record<string, string>,
            style: {
                setProperty: (name: string, value: string) => {
                    written[name] = value;
                },
            },
        },
    };
    applyAppearanceToDocument(root, { theme: "dark", desktopTheme: "light", variables: { "--color-accent": "#0ea5e9" } });
    assert.equal(root.documentElement.dataset.theme, "dark");
    assert.equal(root.documentElement.dataset.desktopTheme, "light");
    assert.deepEqual(written, { "--color-accent": "#0ea5e9" });
});

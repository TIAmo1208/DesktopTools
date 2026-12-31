import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import test from "node:test";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";

// 使用现有 Vite 转换 TSX，不引入额外的组件测试工具。
test("settings switches submit independently of submenu navigation", async () => {
    const server = await createServer({ server: { middlewareMode: true }, appType: "custom" }); // 仅加载组件，不启动监听端口。
    try {
        const { SettingsSwitch } = await server.ssrLoadModule("/src/features/settings/ui/SettingsSwitch.tsx"); // 共用开关的真实实现。
        const changes: boolean[] = []; // 记录用户开关意图。
        const props = { label: "本地时间", checked: true, disabled: false, onChange: (checked: boolean) => changes.push(checked) }; // 已启用状态。
        const control = SettingsSwitch(props); // 无内部状态的原生控件树。
        const input = control.props.children[1]; // 独立于导航按钮的输入节点。
        input.props.onChange({ currentTarget: { checked: false } });
        assert.deepEqual(changes, [false]);
        assert.equal(input.props.role, "switch");
        assert.equal(input.props.checked, true);
        assert.equal(SettingsSwitch({ ...props, disabled: true }).props.children[1].props.disabled, true);

        // 共享样式只断默认胶囊、键盘和强制色语义；主题专属几何由插件测试负责。
        const switchCss = readFileSync(new URL("./SettingsSwitch.css", import.meta.url), "utf8"); // 共用开关的实际样式。
        assert.match(switchCss, /\.settings-switch__track\s*\{[^}]*width: 40px;[^}]*height: 22px;[^}]*padding: 4px;[^}]*border-radius: 11px;[^}]*background: var\(--color-surface\);/s);
        assert.match(switchCss, /\.settings-switch__track::after\s*\{[^}]*inset-block-start: 4px;[^}]*inset-inline-start: 4px;[^}]*width: 12px;[^}]*height: 12px;[^}]*border-radius: 50%;/s);
        assert.match(switchCss, /input:checked \+ \.settings-switch__track\s*\{[^}]*background: var\(--color-focus\);/s);
        assert.match(switchCss, /input:checked \+ \.settings-switch__track::after\s*\{[^}]*inset-inline-start: 22px;[^}]*background: var\(--color-surface\);/s);
        assert.match(switchCss, /input:focus-visible \+ \.settings-switch__track\s*\{[^}]*outline: 2px solid var\(--color-focus\);[^}]*outline-offset: 2px;/s);
        assert.match(switchCss, /@media \(forced-colors: active\)/);
        assert.match(switchCss, /input:disabled \+ \.settings-switch__track\s*\{[^}]*background: var\(--color-subtle\);/s); // 禁用轨道不再填成边框色。
        assert.match(switchCss, /input:disabled \+ \.settings-switch__track::after\s*\{[^}]*background: var\(--color-surface\);[^}]*box-shadow: 0 0 0 1px var\(--color-border\);/s); // 禁用滑块与轨道保持可分辨。
        assert.doesNotMatch(switchCss, /clip-path|drop-shadow|width: 16px|height: 18px/);

        // 开关状态过渡只在有效动画开启时按 --switch-transition-duration 生效，动效关闭直接落位。
        assert.match(
            switchCss,
            /\.settings-switch__track,\s*\.settings-switch__track::after\s*\{[^}]*transition-property: border-color, background-color, inset-inline-start, filter;[^}]*transition-duration: var\(--switch-transition-duration, 0ms\);/s,
        );
        // 高对比度下开关不做过渡，且焦点不再与 checked 合并成同一组状态色。
        const forcedColors = switchCss.slice(switchCss.indexOf("@media (forced-colors: active)"));
        assert.match(forcedColors, /transition: none;/);
        assert.match(forcedColors, /input:checked \+ \.settings-switch__track\s*\{[^}]*border-color: Highlight;[^}]*background: Canvas;/s);
        assert.doesNotMatch(forcedColors, /input:checked \+ \.settings-switch__track,\s*\.settings-switch input:focus-visible \+ \.settings-switch__track\s*\{/s);
        assert.match(forcedColors, /input:focus-visible \+ \.settings-switch__track\s*\{[^}]*outline: 2px solid Highlight;/s);

        const variantCss = readFileSync(new URL("../../../styles/global.css", import.meta.url), "utf8"); // 同一 data-button 语义层。
        assert.match(variantCss, /:root\[data-interface-animations="on"\]\s*\{[^}]*--switch-transition-duration: 180ms;/s);
        assert.match(variantCss, /@media \(prefers-reduced-motion: reduce\)\s*\{[^}]*--switch-transition-duration: 0ms;/s);
        assert.match(variantCss, /button\[data-button="danger"\]:not\(:disabled\)[^{]*\{[^}]*var\(--color-error\)[^}]*background: transparent;/s);
        assert.match(variantCss, /button\[data-button="danger"\]:hover:not\(:disabled\)[^{]*\{[^}]*var\(--color-error-surface\)/s);
        assert.match(variantCss, /button\[data-button="danger"\]:disabled\s*\{[^}]*var\(--color-border\)[^}]*var\(--color-subtle\)/s);
        assert.match(variantCss, /button\[data-button="primary"\]:disabled\s*\{[^}]*background: var\(--color-subtle\);[^}]*border-color: var\(--color-border\);[^}]*color: var\(--color-muted\);/s); // 禁用状态按钮不留黄底。
        const confirmCss = readFileSync(new URL("../plugins/PluginSettingsPage.css", import.meta.url), "utf8"); // 安装确认沿用主命令色。
        assert.match(confirmCss, /\[data-button="primary"\]\s*\{[^}]*var\(--color-action\)[^}]*var\(--color-action-text\)/s);
        assert.doesNotMatch(confirmCss, /\.plugin-settings__dialog-actions \.plugin-settings__confirm\s*\{/);

        // 封锁橙主题：设置导航选中项恢复行顶 2px 橙线与从左展开动画；四角 L 角标加 0.5px 橙框只用于 Tab 聚焦的开关。
        const themeCss = readFileSync(new URL("../../../styles/themeDecoration.css", import.meta.url), "utf8"); // 主题装饰的实际样式。
        assert.match(themeCss, /:root\[data-interface-animations="on"\]\s*\{[^}]*--focus-bar-duration: var\(--decoration-focus-duration, 500ms\);/s);
        assert.match(themeCss, /\.settings__navigation-item::before\s*\{[^}]*content: none;/s); // 基础左侧竖条在主题下停用。
        assert.match(
            themeCss,
            /\.settings__navigation-item::after\s*\{[^}]*inset-inline: 0;[^}]*top: 0;[^}]*height: 2px;[^}]*background: var\(--color-focus\);[^}]*opacity: 0;[^}]*transform: scaleX\(0\);[^}]*transform-origin: left center;[^}]*transition:\s*transform var\(--focus-bar-duration\) cubic-bezier\(0\.22, 0\.88, 0\.24, 1\),\s*opacity calc\(var\(--focus-bar-duration\) \* 0\.6\) ease;/s,
        ); // 行顶 2px 橙条从左展开并渐显。
        assert.match(
            themeCss,
            /\.settings__navigation-item\[aria-current="page"\]::after\s*\{\s*opacity: 1;\s*transform: scaleX\(1\);/s,
        ); // 当前页选中项显示整条橙线。
        assert.doesNotMatch(themeCss, /\.settings__navigation-item::after\s*\{[^}]*(linear-gradient|box-shadow)/s); // 导航不再画橙框或四角角标。
        assert.match(themeCss, /\.settings button:not\(\.settings__navigation-item\):focus-visible,\s*:root\[data-decoration-focus="top"\] button\[data-button="danger"\]:focus-visible\s*\{[^}]*outline: 1px solid var\(--color-focus\);/s);
        assert.match(themeCss, /\.settings \.settings__window-controls button:focus-visible\s*\{[^}]*outline: 1px solid var\(--color-focus\);[^}]*outline-offset: -3px;/s);
        assert.match(themeCss, /\.settings-switch input:checked \+ \.settings-switch__track\s*\{[^}]*border-color: var\(--color-focus\);[^}]*background: var\(--color-surface\);/s);
        assert.doesNotMatch(
            themeCss,
            /input:checked \+ \.settings-switch__track,\s*:root\[data-decoration-bevel="bevel"\] \.settings-switch input:focus-visible \+ \.settings-switch__track\s*\{/s,
        ); // 已勾选与键盘焦点不再合并，焦点不会把关闭的滑块拨到右侧。
        assert.doesNotMatch(
            themeCss,
            /input:checked \+ \.settings-switch__track::after,\s*:root\[data-decoration-bevel="bevel"\] \.settings-switch input:focus-visible \+ \.settings-switch__track::after\s*\{/s,
        );
        assert.match(
            themeCss,
            /\.settings-switch input:focus-visible \+ \.settings-switch__track::before\s*\{[^}]*--switch-focus-corner: 6px;[^}]*--switch-focus-weight: 2px;[^}]*inset: -3px;[^}]*box-shadow: inset 0 0 0 0\.5px var\(--color-focus\);[^}]*linear-gradient/s,
        ); // Tab 聚焦的开关：四角短 L 角标加 0.5px 橙框。
        assert.match(themeCss, /\.settings-switch input:focus-visible \+ \.settings-switch__track\s*\{\s*outline: none;\s*\}/s); // 胶囊开关不再用整圈 outline。

        // 切角方案 A：单轴（左上/右下）三档切角，分段选项与菜单命令不切角，紧凑控件统一用半档。
        assert.match(
            themeCss,
            /:root\[data-decoration-bevel="bevel"\] button:not\(\[data-button="row-hit"\], \.settings__segment, \.plugin-settings__tab\),\s*:root\[data-decoration-bevel="bevel"\] input:not\(\[type="checkbox"\], \[type="radio"\]\),\s*:root\[data-decoration-bevel="bevel"\] select,\s*:root\[data-decoration-bevel="bevel"\] textarea\s*\{\s*--bevel-cut: var\(--bevel-size, 8px\);\s*border-start-start-radius: var\(--bevel-cut\);\s*border-start-end-radius: 0;\s*border-end-start-radius: 0;\s*border-end-end-radius: var\(--bevel-cut\);\s*corner-top-left-shape: bevel;\s*corner-top-right-shape: round;\s*corner-bottom-left-shape: round;\s*corner-bottom-right-shape: bevel;\s*\}/s,
        ); // L 档作用于文字命令与文本字段，分段选项被排除。
        const compactTier = themeCss.slice(
            themeCss.indexOf(':root[data-decoration-bevel="bevel"] :is('),
            themeCss.indexOf("--bevel-cut: calc(var(--bevel-size, 8px) / 2);"),
        ); // M 档选择器清单。
        for (const selector of [
            'button[data-button="icon"]',
            ".settings-info",
            ".settings__navigation-toggle",
            ".settings__window-controls button",
            ".appearance-settings__color",
            ".plugin-settings__rail-action",
            ".settings-about__toggle",
            ".popup-confirm__actions button",
        ]) {
            assert.ok(compactTier.includes(selector), `M 档缺少 ${selector}`);
        }
        assert.ok(compactTier.length > 0);
        assert.match(themeCss, /--bevel-cut: calc\(var\(--bevel-size, 8px\) \/ 2\);/);
        // 开关 S 档：轨道与滑块同切左上/右下 3px（8px 的 3/8），不再用 clip-path 只切滑块左上角。
        assert.match(
            themeCss,
            /\.settings-switch__track\s*\{[^}]*--switch-cut: calc\(var\(--bevel-size, 8px\) \* 0\.375\);[^}]*border-start-start-radius: var\(--switch-cut\);[^}]*border-end-end-radius: var\(--switch-cut\);[^}]*corner-top-left-shape: bevel;[^}]*corner-bottom-right-shape: bevel;/s,
        );
        assert.match(
            themeCss,
            /\.settings-switch__track::after\s*\{[^}]*width: 16px;[^}]*height: 18px;[^}]*border-start-start-radius: var\(--switch-cut\);[^}]*corner-bottom-right-shape: bevel;/s,
        );
        assert.match(
            themeCss,
            /input:checked \+ \.settings-switch__track::after\s*\{[^}]*inset-inline-start: 21px;[^}]*background: var\(--color-focus\);/s,
        );
        assert.doesNotMatch(themeCss, /clip-path/); // 主题装饰不再用裁切模拟切角。
        // 分段切换：轨道与选项保持 2px 圆角，轨道细边用内阴影，选中项改为行顶 2px 橙条。
        assert.match(
            themeCss,
            /:root\[data-decoration-focus="top"\] \.settings__segmented\s*\{[^}]*border-radius: 2px;[^}]*background: var\(--color-background\);[^}]*box-shadow: inset 0 0 0 1px var\(--color-border\);/s,
        );
        assert.match(themeCss, /:root\[data-decoration-focus="top"\] \.settings__segment\s*\{[^}]*border-radius: 2px;[^}]*box-shadow: none;/s);
        assert.match(
            themeCss,
            /:root\[data-decoration-focus="top"\] \.settings__segment\.is-active\s*\{[^}]*background: var\(--color-surface\);[^}]*box-shadow: inset 0 2px 0 var\(--color-focus\);/s,
        );
        // 自绘菜单命令（含收集箱图片菜单）保持 2px 圆角不切角；插件双段添加按钮只切外侧两端。
        assert.match(
            themeCss,
            /\.desktop-tile-menu button,\s*:root\[data-decoration-bevel="bevel"\] \.folder-portal__breadcrumb-menu button,\s*:root\[data-decoration-bevel="bevel"\] \.collect-editor__image-menu button\s*\{[^}]*border-radius: 2px;[^}]*corner-shape: round;/s,
        );
        assert.match(
            themeCss,
            /\.plugin-settings__add-main\s*\{[^}]*border-start-start-radius: var\(--bevel-size, 8px\);[^}]*border-end-end-radius: 0;[^}]*corner-top-left-shape: bevel;[^}]*corner-bottom-right-shape: round;/s,
        );
        assert.match(
            themeCss,
            /\.plugin-settings__add-more\s*\{[^}]*border-start-start-radius: 0;[^}]*border-end-end-radius: var\(--bevel-size, 8px\);[^}]*corner-top-left-shape: round;[^}]*corner-bottom-right-shape: bevel;/s,
        );

        const { FeatureSettings } = await server.ssrLoadModule("/src/features/settings/features/FeatureSettings.tsx"); // 二级菜单入口。
        const markup = renderToStaticMarkup(createElement(FeatureSettings, { disabled: false, debugBuild: true, onPreferences: () => {} })); // 未加载配置的禁用入口。
        assert.equal((markup.match(/role="switch"/g) ?? []).length, 6); // 5 个常驻功能加 Debug 测试。
        assert.equal((markup.match(/class="feature-settings__hit"/g) ?? []).length, 6); // 整行命中层是独立按钮。
        assert.equal((markup.match(/data-button="row-hit"/g) ?? []).length, 6); // 结构件带语义标记，主题不参与。
        assert.equal((markup.match(/data-button="switch"/g) ?? []).length, 6);
        assert.doesNotMatch(markup, /<button[^>]*>[^<]*<input/);
        assert.match(markup, /本地时间<\/span><label class="settings-switch">/);
        assert.match(markup, /Debug 测试<\/span><label class="settings-switch">/);

        // 名称与箭头压在命中层之上，必须让指针穿透，否则点名称不进二级页。
        const css = readFileSync(new URL("../features/FeatureSettings.css", import.meta.url), "utf8"); // 一级列表行的真实样式。
        const passthrough = css.split("}").find((rule) => rule.includes("pointer-events: none")) ?? ""; // 带穿透声明的规则块。
        assert.match(passthrough, /__copy/);
        assert.match(passthrough, /__chevron/);
    } finally {
        await server.close();
    }
});

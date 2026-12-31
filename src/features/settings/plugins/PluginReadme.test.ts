import assert from "node:assert/strict"; // 严格断言。
import { readFileSync } from "node:fs"; // 核对组件实现与样式规则。
import test from "node:test";
import React from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { createServer } from "vite";

const server = await createServer({
    server: { middlewareMode: true },
    appType: "custom",
    optimizeDeps: { noDiscovery: true, include: [] }, // 不扫仓库里的 html，避免和开发服务抢依赖优化。
});
const readme = await server.ssrLoadModule("/src/features/settings/plugins/PluginReadme.tsx");
const model = await server.ssrLoadModule("/src/features/settings/plugins/pluginSettingsModel.ts");
const contract = await server.ssrLoadModule("/src/contracts/component.ts");
test.after(async () => {
    await server.close();
});

test("README 只把 http/https/mailto 外链交给系统打开", () => {
    assert.equal(readme.readmeExternalLink("https://example.com/a"), "https://example.com/a");
    assert.equal(readme.readmeExternalLink("mailto:dev@example.com"), "mailto:dev@example.com");
    for (const unsafe of ["javascript:alert(1)", "data:text/html,test", "file:///C:/a.md", "../docs/a.md", "#section", "https://example.com/\n", undefined]) {
        assert.equal(readme.readmeExternalLink(unsafe), null, String(unsafe));
    }
});

test("README 图片只读取插件内相对路径，外链与绝对路径只显示占位", () => {
    assert.equal(readme.readmeLocalImageReference("./bevel-scheme-preview.png"), "./bevel-scheme-preview.png");
    assert.equal(readme.readmeLocalImageReference("assets/预览.png"), "assets/预览.png");
    for (const unsafe of ["https://example.com/a.png", "//example.com/a.png", "/abs.png", "#image", "./a.png?raw=1", "./a.png#top", "", undefined]) {
        assert.equal(readme.readmeLocalImageReference(unsafe), null, String(unsafe));
    }
});

test("README 的首个一级标题只在等于插件名时去掉", () => {
    assert.equal(readme.stripDuplicateReadmeTitle("# 演示插件\n\n正文", "演示插件"), "正文");
    assert.equal(readme.stripDuplicateReadmeTitle("\uFEFF# 演示插件 ##\n\n正文", " 演示插件 "), "正文");
    assert.equal(readme.stripDuplicateReadmeTitle("# 演示插件\n\n# 演示插件\n正文", "演示插件"), "# 演示插件\n正文"); // 只处理开头的一级标题。
    assert.equal(readme.stripDuplicateReadmeTitle("## 小标题\n正文", "演示插件"), "## 小标题\n正文");
});

test("Markdown 渲染禁用原始 HTML，外链可点，相对链接与图片只显示文本", () => {
    const html = renderToStaticMarkup(
        React.createElement(readme.PluginReadme, {
            pluginName: "演示插件",
            markdown: "# 演示插件\n\n正文 **加粗** [官网](https://example.com/a) [仓库](../docs/a.md) [脚本](javascript:alert(1)) ![图标](./icon.svg) ![远程图](https://example.com/a.png)\n\n<script>alert(1)</script>",
        }),
    );
    assert.doesNotMatch(html, /<script/i);
    assert.match(html, /<strong>加粗<\/strong>/);
    assert.match(html, /href="https:\/\/example\.com\/a"/);
    assert.doesNotMatch(html, /javascript:/i);
    assert.match(html, /plugin-readme__relative-link/);
    assert.match(html, /plugin-readme__image-placeholder/);
    assert.match(html, /\[图片：图标\]/);
    assert.match(html, /\[图片：远程图\]/);
    assert.doesNotMatch(html, /<h1[^>]*>演示插件<\/h1>/);
});

test("运行快照与插件行保留可选 updatedAt，缺失不补值", () => {
    const base = { id: "plugin.demo", name: "演示插件", entry: "plugin:slot", script: "Demo/index.js", requiredCapabilities: [], persistenceVersion: 1, author: "作者", version: "1.0.0", description: "简介" };
    const parse = (overrides: Record<string, unknown>) =>
        contract.parseComponentRuntimeSnapshot({ revision: 1, manifests: [{ ...base, ...overrides }], instances: [], failures: [] }).manifests[0];
    assert.equal(parse({ updatedAt: "2026-11-29" }).updatedAt, "2026-11-29");
    assert.equal(parse({}).updatedAt, undefined);
    assert.equal(model.pluginRows([parse({ updatedAt: "2026-11-29" })])[0].updatedAt, "2026-11-29");
    assert.equal(model.pluginRows([parse({})])[0].updatedAt, undefined);
});

test("插件详情页接上分页、信息栏与自适应规则", () => {
    const source = readFileSync(new URL("./PluginSettingsPage.tsx", import.meta.url), "utf8");
    const css = readFileSync(new URL("./PluginSettingsPage.css", import.meta.url), "utf8");
    assert.match(source, /readPluginReadme\(selectedPluginId\)/);
    assert.match(source, /const showsReadmeTab = selectedReadme\.kind === "ready" \|\| selectedReadme\.kind === "error" \|\| \(selectedReadme\.kind === "loading" && selectedReadme\.keepTab\)/);
    assert.match(source, /\{showsReadmeTab \? \(/);
    assert.match(source, /<PluginReadme markdown=\{selectedReadme\.markdown\} pluginName=\{selected\.name\} pluginId=\{selected\.id\} \/>/);
    assert.match(source, /selected\.updatedAt \?/);
    assert.match(source, /role="tablist"/);
    assert.match(source, /role="tab"/);
    assert.match(source, /aria-controls=/);
    assert.match(source, /handleDetailTabKeyDown/);
    assert.match(css, /\.plugin-settings--detail\s*\{[^}]*container-type:\s*inline-size/s);
    assert.match(source, /<div className="plugin-settings__sticky" ref=\{detailStickyRef\}>/);
    assert.match(source, /new ResizeObserver\(update\)/);
    assert.match(css, /\.plugin-settings__sticky\s*\{[^}]*position:\s*sticky;[^}]*inset-block-start:\s*0;[^}]*background:\s*var\(--color-background\);/s);
    assert.match(css, /@container plugin-detail \(min-width:\s*760px\)\s*\{[^}]*\.plugin-settings__detail-grid\s*\{[^}]*grid-template-columns:\s*minmax\(0, 1fr\) 224px/s);
    assert.match(css, /\.plugin-settings__rail\s*\{[^}]*inset-block-start:\s*calc\(var\(--plugin-detail-sticky-height, 0px\) \+ 16px\)/s);
    assert.match(css, /\.plugin-settings__rail\s*\{[^}]*max-height:\s*calc\(100vh - var\(--plugin-detail-sticky-height, 0px\) - 80px\);[^}]*overflow-y:\s*auto;/s);
    assert.match(css, /\.plugin-readme pre\s*\{[^}]*overflow-x:\s*auto/s);
    assert.match(css, /\.plugin-readme__image\s*\{[^}]*max-width:\s*100%;[^}]*height:\s*auto;/s);
});

import { lazy, StrictMode, Suspense } from "react";
import { createRoot } from "react-dom/client";

import { PreferencesProvider } from "./app/preferences/PreferencesProvider";
import { installPluginEventBridge } from "./bridge/runtime";
import { SettingsPage } from "./features/settings/SettingsPage";
import "./styles/global.css";
import "./styles/themeDecoration.css";

// 编辑器及其样式只在按需编辑窗加载，桌面宿主不承担其初始化成本。
const CollectEditor = lazy(() => import("./features/tile-content/collect-box/CollectEditor").then((module) => ({ default: module.CollectEditor })));
// 置顶弹层只在独立弹层窗加载，桌面宿主与设置窗都不装配它。
const PopupLayerPage = lazy(() => import("./features/popup-layer/PopupLayerPage").then((module) => ({ default: module.PopupLayerPage })));

// React 应用挂载节点。
const rootElement = document.getElementById("root");
if (!rootElement) throw new Error("缺少 React 应用挂载节点");
// 页面身份：收集编辑窗与置顶弹层各用独立查询字段，其余一律是设置窗。
const query = new URLSearchParams(window.location.search);
const isCollectEditor = query.get("collect-editor") === "1";
const isPopupLayer = query.get("popup-layer") === "1"; // 置顶弹层窗口：菜单、确认与天气弹窗。
document.documentElement.dataset.collectEditor = String(isCollectEditor);
document.documentElement.dataset.popupLayer = String(isPopupLayer);
document.documentElement.dataset.theme = window.matchMedia("(prefers-color-scheme: dark)").matches ? "dark" : "light";
document.documentElement.dataset.desktopTheme = document.documentElement.dataset.theme;
// 插件脚本只在设置窗运行：补齐文档里的 onPluginEvent 入口，其余页面不挂。
if (!isCollectEditor && !isPopupLayer) installPluginEventBridge();

/**
 * 首帧主题：宿主建窗口时已算好样式表地址，先挂上再渲染，别让用户先看见默认桌面再换皮。
 * 地址与偏好侧装配同一份格式，Provider 之后接管时判定为同一张表，不会重复加载。
 */
const mountFirstFrameTheme = () => {
    const href = query.get("theme-css");
    if (!href) return;
    const link = document.createElement("link");
    link.rel = "stylesheet";
    link.setAttribute("href", href);
    link.setAttribute("data-theme-plugin", "");
    document.head.append(link);
};

mountFirstFrameTheme();

/**
 * 调参覆盖投影：debug 开关启用时宿主把覆盖写成 `ui-css` 查询字段；release 不产生该字段。
 * `!important` 规则压过页面按主题写入的行内变量，保证本地覆盖优先。
 */
const mountUiOverrides = () => {
    const css = query.get("ui-css");
    if (!css) return;
    const style = document.createElement("style");
    style.setAttribute("data-ui-overrides", "");
    style.textContent = css;
    document.head.append(style);
};
mountUiOverrides();

createRoot(rootElement).render(
    <StrictMode>
        <PreferencesProvider>
            {isPopupLayer ? (
                <Suspense fallback={null}>
                    <PopupLayerPage />
                </Suspense>
            ) : isCollectEditor ? (
                <Suspense fallback={<p>正在加载编辑器…</p>}>
                    <CollectEditor />
                </Suspense>
            ) : (
                <SettingsPage />
            )}
        </PreferencesProvider>
    </StrictMode>,
);

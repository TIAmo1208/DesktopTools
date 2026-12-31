import { createContext, useCallback, useContext, useEffect, useRef, useState, type ReactNode } from "react";

import { getComponentRuntimeSnapshot, listenComponentRuntimeSnapshots } from "../../bridge/components";
import { invokeRuntime } from "../../bridge/runtime";
import {
    getPreferences,
    getWindowsAccentColor,
    listenPreferences,
    listenWindowsAccentColor,
    savePreferences,
    settingsErrorMessage,
} from "../../bridge/settings";
import type { ComponentRuntimeSnapshot } from "../../contracts/component";
import { resolveAnimationsEnabled, type ApplicationPreferences } from "../../contracts/settings";
import { publishMessage } from "../../features/notifications/messageNotification";
import { activeThemeScript, activeThemeStylesheet, applyThemeStylesheet, readThemePluginId, startThemeRecovery } from "../../features/settings/appearance/themePlugin";
import { activateThemeScript, stopThemeScript } from "../../features/settings/appearance/themeRuntime";
import { registerThemeFonts } from "../../features/settings/appearance/themeFonts";
import { applyAppearanceToDocument, appearanceFingerprint, resolveAppearance } from "./appearanceProjection";

/** 当前窗口内共享的偏好加载状态。 */
interface PreferencesContextValue {
    preferences?: ApplicationPreferences; // 仅在真实后端加载成功后提供的偏好。
    failure?: string; // 加载或订阅错误说明。
    reducedMotion: boolean; // 当前系统是否要求减少动态效果。
    animationsEnabled: boolean; // 用户偏好与系统限制合并后的有效状态。
    onPreferences: (preferences: ApplicationPreferences) => void; // 接收保存成功的权威偏好。
}

// 每个独立窗口只订阅一次偏好状态。
const PreferencesContext = createContext<PreferencesContextValue>({ onPreferences: () => undefined, reducedMotion: false, animationsEnabled: false });

/** 读取设置窗口或逐屏宿主共用的偏好。 */
export const usePreferences = () => useContext(PreferencesContext);

/** 同步后端偏好和系统主题，不改变透明宿主背景。 */
export const PreferencesProvider = ({ children }: { children: ReactNode }) => {
    const [reducedMotion, setReducedMotion] = useState(() => window.matchMedia("(prefers-reduced-motion: reduce)").matches); // 首次渲染即遵守系统偏好。
    const [preferences, setPreferences] = useState<ApplicationPreferences>(); // 当前窗口收到的权威偏好。
    const [failure, setFailure] = useState<string>(); // 当前偏好加载错误。
    const [windowsAccentColor, setWindowsAccentColor] = useState<string>(); // 系统颜色独立于持久化的自定义颜色。
    const [accentFailure, setAccentFailure] = useState<string>(); // 系统强调色读取或订阅错误。
    const revision = useRef(0); // 当前窗口已接收偏好的顺序，防止启动读取回退已保存值。
    const [runtimeSnapshot, setRuntimeSnapshot] = useState<ComponentRuntimeSnapshot>(); // 本窗口最近一次权威运行时快照。
    const recovery = useRef({ key: "" }); // 同一连续失效只保存一次。
    const animationsEnabled = resolveAnimationsEnabled(preferences, reducedMotion); // 跟随系统与手动动画偏好只由一个入口解析。
    const appearanceKey = appearanceFingerprint(preferences); // 外观相关字段的指纹：无关开关保存不改变它。
    const appliedAppearance = useRef<string | undefined>(undefined); // 最近一次写入文档根的外观指纹。
    useEffect(() => {
        const query = window.matchMedia("(prefers-reduced-motion: reduce)"); // 持续监听系统设置。
        const handleMotion = () => setReducedMotion(query.matches); // 系统改变后立即更新有效状态。
        handleMotion();
        query.addEventListener("change", handleMotion);
        return () => query.removeEventListener("change", handleMotion);
    }, []);
    useEffect(() => {
        document.documentElement.dataset.interfaceAnimations = animationsEnabled ? "on" : "off";
    }, [animationsEnabled]);
    /** 接收命令保存或重试读取成功的偏好。 */
    const handlePreferences = useCallback((next: ApplicationPreferences) => {
        revision.current++;
        setPreferences(next);
        setFailure(undefined);
    }, []);
    useEffect(() => {
        let active = true; // 当前订阅生命周期是否仍有效。
        const initialRevision = revision.current; // 当前启动读取开始前的偏好序号。
        /** 接收当前订阅的已保存偏好。 */
        const handlePreferencesEvent = (next: ApplicationPreferences) => {
            if (!active) return;
            handlePreferences(next);
        };
        /** 在设置页呈现偏好读取错误，桌面保留原有双击行为。 */
        const handleFailure = (error: unknown) => {
            if (active) setFailure(settingsErrorMessage(error));
        };
        const subscription = listenPreferences(handlePreferencesEvent, handleFailure); // Tauri 或原生宿主的单个偏好订阅。
        void subscription
            .then(() => getPreferences())
            .then((next) => {
                if (active && initialRevision === revision.current) handlePreferences(next);
            })
            .catch(handleFailure);
        return () => {
            active = false;
            void subscription.then((unlisten) => unlisten()).catch(() => undefined);
        };
    }, [handlePreferences]);

    useEffect(() => {
        if (!preferences?.useWindowsAccentColor && !preferences?.desktopAppearance.useWindowsAccentColor) return;
        let active = true; // 当前系统颜色订阅是否有效。
        let received = false; // 防止启动读取覆盖较新的系统事件。
        /** 接收系统颜色，不写入自定义颜色配置。 */
        const handleColor = (color: string) => {
            if (!active) return;
            received = true;
            setWindowsAccentColor(color);
            setAccentFailure(undefined);
        };
        /** 呈现系统颜色读取失败，保留最近有效颜色。 */
        const handleError = (error: unknown) => {
            if (active) setAccentFailure(settingsErrorMessage(error));
        };
        const subscription = listenWindowsAccentColor(handleColor, handleError); // 当前窗口独立的系统颜色订阅。
        void subscription
            .then(() => getWindowsAccentColor())
            .then((color) => {
                if (!received) handleColor(color);
            })
            .catch(handleError);
        return () => {
            active = false;
            void subscription.then((unlisten) => unlisten()).catch(() => undefined);
        };
    }, [preferences?.useWindowsAccentColor, preferences?.desktopAppearance.useWindowsAccentColor]);

    const [systemDark, setSystemDark] = useState(() => window.matchMedia("(prefers-color-scheme: dark)").matches); // 当前 Windows 深浅模式。
    useEffect(() => {
        const systemTheme = window.matchMedia("(prefers-color-scheme: dark)"); // 当前 Windows 系统主题媒体查询。
        const handleSystemTheme = () => setSystemDark(systemTheme.matches); // 系统改变后重新解析外观。
        handleSystemTheme();
        systemTheme.addEventListener("change", handleSystemTheme);
        return () => systemTheme.removeEventListener("change", handleSystemTheme);
    }, []);

    useEffect(() => {
        // 当前主题清单里的界面令牌与 ui 段：没有主题或未声明时为空，按解析后的深浅模式套用。
        const themeManifest = preferences?.themePluginId ? runtimeSnapshot?.manifests.find((manifest) => manifest.id === preferences.themePluginId && manifest.role === "theme") : undefined;
        const themeTokens = themeManifest?.themeUiTokens ?? null;
        const themeUi = themeManifest?.themeUi ?? null;
        const manifestKey = themeManifest ? JSON.stringify([themeManifest.id, themeTokens, themeUi]) : ""; // 主题数据稳定时快照刷新不重写文档根。
        const key = `${appearanceKey}\n${systemDark ? "dark" : "light"}\n${windowsAccentColor ?? ""}\n${manifestKey}`;
        if (key === appliedAppearance.current) return; // 指纹相同不重写文档根变量，避免整页样式重算。
        appliedAppearance.current = key;
        const projection = resolveAppearance(preferences, systemDark, windowsAccentColor, themeTokens, themeUi); // 主题与文档变量只在这里解析。
        applyAppearanceToDocument(document, projection);
    }, [appearanceKey, systemDark, windowsAccentColor, runtimeSnapshot]);

    const appearanceSyncKey = `${appearanceKey}\n${animationsEnabled ? "on" : "off"}\n${systemDark ? "dark" : "light"}`; // 原生消息外观同步指纹：含有效动画与系统深浅。
    useEffect(() => {
        if (!preferences) return;
        const projection = resolveAppearance(preferences, systemDark, windowsAccentColor); // 原生消息只消费程序已经解析的界面外观，不另行监听系统颜色。
        void invokeRuntime("sync_message_appearance", {
            preferences,
            dark: projection.theme === "dark",
            animationsEnabled,
        }).catch((error: unknown) => setFailure(settingsErrorMessage(error)));
    }, [appearanceSyncKey]);

    useEffect(() => {
        let active = true; // 卸载后不接收迟到快照。
        const handleSnapshot = (snapshot: ComponentRuntimeSnapshot) => {
            if (active) setRuntimeSnapshot((current) => (!current || snapshot.revision >= current.revision ? snapshot : current));
        };
        const handleFailure = (error: unknown) => {
            if (active) setFailure(settingsErrorMessage(error));
        };
        const subscription = listenComponentRuntimeSnapshots(handleSnapshot, handleFailure); // 先建立订阅，避免错过安装卸载事件。
        void subscription
            .then(() => getComponentRuntimeSnapshot())
            .then(handleSnapshot)
            .catch(handleFailure);
        return () => {
            active = false;
            void subscription.then((unlisten) => unlisten()).catch(() => undefined);
        };
    }, []);

    // 主题自带字体按快照注册进当前文档，停用插件的字体随之撤销；字体列表与正文排版共用这份注册结果。
    useEffect(() => {
        registerThemeFonts(runtimeSnapshot?.manifests, preferences?.disabledPlugins ?? []);
    }, [runtimeSnapshot, preferences?.disabledPlugins]);

    // 样式装配必须位于偏好变量副作用之后，逐屏和设置窗使用相同路径。
    useEffect(() => {
        if (!preferences || (!runtimeSnapshot && readThemePluginId(preferences))) return;
        applyThemeStylesheet(activeThemeStylesheet(runtimeSnapshot, preferences), (message) =>
            publishMessage({ type: "error", content: message, source: "settings-preferences" }),
        );
    }, [Boolean(preferences), preferences?.themePluginId, preferences?.disabledPlugins, runtimeSnapshot]);

    // 主题入口脚本按当前主题激活一次；主题切换、停用和窗口销毁时执行清理函数。
    useEffect(() => {
        void activateThemeScript(activeThemeScript(runtimeSnapshot, preferences));
    }, [Boolean(preferences), preferences?.themePluginId, preferences?.disabledPlugins, runtimeSnapshot]);
    useEffect(() => () => stopThemeScript(), []);

    const recoveryLifetime = useRef(0); // 独立于偏好广播的挂载代次，禁止销毁后更新。
    useEffect(() => {
        recoveryLifetime.current++;
        return () => {
            recoveryLifetime.current++;
            recovery.current.key = "";
        };
    }, []);
    useEffect(() => {
        const initialRevision = revision.current; // 迟到保存响应不能覆盖较新的偏好广播。
        const lifetime = recoveryLifetime.current; // 仅当前挂载能接收成功结果或消息。
        void startThemeRecovery(recovery.current, runtimeSnapshot, preferences, savePreferences)
            .then((result) => {
                if (!result || lifetime !== recoveryLifetime.current) return;
                if (initialRevision === revision.current) handlePreferences(result.preferences);
                publishMessage({ type: "warning", content: result.message, source: "theme-recovery" });
            })
            .catch((error: unknown) => {
                if (lifetime === recoveryLifetime.current) publishMessage({ type: "error", content: settingsErrorMessage(error), source: "theme-recovery" });
            });
    }, [preferences, runtimeSnapshot, handlePreferences]);

    return (
        <PreferencesContext.Provider
            value={{
                preferences,
                reducedMotion,
                animationsEnabled,
                failure: failure ?? (preferences?.useWindowsAccentColor || preferences?.desktopAppearance.useWindowsAccentColor ? accentFailure : undefined),
                onPreferences: handlePreferences,
            }}
        >
            {children}
        </PreferencesContext.Provider>
    );
};

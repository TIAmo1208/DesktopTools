// 真实组件浏览器断言页（相对仓库根）。

// 断言页：页面把结果写进 <pre id="result">，以 PASS 开头为通过、FAIL 开头为失败。
// 系统开启减少动效时页面可自报 SKIP 并列出跳过的动效时序项；运行器把 SKIP 记为跳过，不计失败。
export const 断言页 = [
    "src/features/settings/plugins/pluginDetail.browser.html", // 插件二级页：设置 / 概述、信息栏、自适应布局与 README 安全渲染。
    "src/features/settings/weather/weatherSettings.browser.html", // 天气设置完整交互链路。
    "src/features/settings/island/islandSettings.browser.html", // 浮岛设置：胶囊消息通知开关与插件卡卸载入口。
    "src/features/popup-layer/popupMenu.browser.html", // 弹层菜单左右贴边、宽窄子菜单与窗口盒稳定性。
];

// 真机专用页：判定依赖真实执行环境（WebView2 渲染时序、系统 Shell 等），headless Edge 下不能成立。
// 运行器对这里的页面输出 SKIP（真机专用），不计失败；证据由 L3 真机取证的日志与用户截图覆盖。
export const 真机专用页 = [];

// 检查页：人工核对用的样式/菜单样张，没有 PASS/FAIL 判定，只要求能在浏览器里加载并渲染。
// 渲染判据排除 vite-error-overlay：出现构建或运行错误浮层即判失败，不以浮层元素充当渲染内容。
export const 检查页 = [
    "src/features/settings/plugins/pluginSettings.browser.html", // 插件设置页样式核对。
    "src/features/settings/plugins/pluginTaskMenu.browser.html", // 插件任务菜单各状态样张。
];

# React/WebView 前端目录结构

本页只描述 WebView 界面：设置窗、收集编辑窗与置顶弹层。桌面工作区与浮岛由 Rust 原生渲染持有，归档位置见[原生界面与后端归档规则](../src-tauri/src/README.md)；旧 WebView 桌面树已删除，迁移结论见 ADR-0053。

`src/` 负责 React 页面、交互状态、展示模型和类型化 bridge。领域规则、文件事实和 Windows API 由 Rust/Tauri 后端持有。

## 当前目录

```text
src/
├─ app/
│  └─ preferences/          # 全局偏好 Provider 与外观解析：每窗口一份，跨窗口只同步契约
├─ features/
│  ├─ settings/             # 设置窗外壳与按子域划分的页面、流程和基元
│  │  ├─ appearance/        # 外观、主题、字体与主题插件运行时
│  │  ├─ features/          # 功能格子页
│  │  ├─ grid/              # 网格页
│  │  ├─ island/            # 浮岛设置页、卡片顺序与偏好编辑
│  │  ├─ plugins/           # 插件页、任务菜单与安装任务规则
│  │  ├─ ui/                # 设置基元：简介、开关、卡片参数、关于与音乐设置行
│  │  └─ weather/           # 天气页、城市列表、领域流程与操作闸
│  ├─ popup-layer/          # 置顶弹层页面：自绘菜单、确认框与天气弹窗，先量后显
│  ├─ tile-content/
│  │  └─ collect-box/       # 收集项独立编辑窗与图片/链接处理
│  ├─ tiles/                # 置顶弹层里的自绘菜单组件与列表
│  ├─ weather/              # 城市弹窗与来源选择器：设置窗与置顶弹层共用
│  ├─ notifications/        # 统一消息入口与通知宿主
│  └─ components/           # 插件接缝回归用例（产品渲染在原生侧）
├─ bridge/                  # 原生命令、事件、结果解码与订阅生命周期
├─ contracts/               # 前端 DTO、快照、命令和事件类型
└─ styles/                  # 全局令牌、窗口基础样式与主题变量
```

## 入口与窗口

`main.tsx` 按查询字段装配三种窗口，默认是设置窗：

- 设置窗（无查询字段）：`features/settings/SettingsPage`，外壳负责侧栏、标题栏、内容视图过渡与二级页返回。
- 置顶弹层（`popup-layer=1`）：`features/popup-layer/PopupLayerPage`，菜单、确认框与天气弹窗在同一置顶窗内先量后显。
- 收集编辑窗（`collect-editor=1`）：`features/tile-content/collect-box/CollectEditor`，按需懒加载。

首帧主题由宿主把样式表地址写成 `theme-css` 查询字段，`main.tsx` 挂载前先挂上，避免先看见默认皮肤；debug 调参覆盖写成 `ui-css`，release 不产生该字段。

## 设置窗

`features/settings/plugins/PluginSettingsPage` 是「插件」页。一个插件是插件根下的一个文件夹，入口与版本信息来自 `manifest.ini`；清单未到时不画列表，没有插件时显示尚未安装。每行含条目数、启停开关、卸载按键和进入箭头。停用写入偏好 `disabledPlugins`，不加载该插件入口模块；启用后按清单 `script` 同源 `import()` 加载，取默认导出的 `{ renderTile?, settingsEntries? }`，由宿主按清单 id 绑定。二级页里设置条目直接排在「设置」面板的内容区，由作者导出的 `render` 画进容器；没有 `render` 时显示宿主兜底句。标题行、简介与页签作为吸顶区固定在滚动容器顶部，右侧信息栏按页头实际高度避让。插件根目录存在 `README.md` 时显示「设置 / 概述」文字页签，「概述」由 `PluginReadme` 用 `markdown-to-jsx` 渲染（禁用原始 HTML，相对链接只显示文本，相对图片经 `readPluginReadmeImage` 桥接 `read_plugin_readme_image` 读取插件根内的栅格图片后显示，加载失败或外链只显示占位）；无文档时隐藏「概述」，读取经 `readPluginReadme` 桥接 `read_plugin_readme` 命令。右侧「插件信息」栏显示开发者、插件 ID、版本、可选更新日期（清单 `updatedAt`）与可选仓库入口；容器宽度足够时左右排列，不足时信息栏移到内容下方。右上角「添加到桌面」只在清单允许创建且存在可创建类型时出现。卸载确认后删除插件文件夹，保留配置目录里该插件的设置键，并当场移除其格子与布局；清单写了 `[tiles]` 时按类型给出默认与最小尺寸，数量上限按类型分别计算。状态、订阅与安装/卸载生命周期集中在 `usePluginSettings`，纯行/目录/提示 helper 在 `pluginSettingsModel`。

插件清单的 `iconPath` 由前端清单契约带回，`bridge/pluginAssets` 拼成 `/plugins/<相对路径>` 供设置窗消费。`bridge/pluginCapabilities` 按实例已授权能力裁剪出 `setCredential`、`clearCredential`、`exchangeCredential`、`publishIslandMessage`、`openUri` 与 loopback 三件（`registerLoopbackChannel`、`readLoopbackChannel`、`requestLoopback`），未声明能力时为 `undefined`；`exchangeCredential` 走 `plugin_credential_exchange`，宿主取回秘密后直接落槽，只返回 `{ stored: true }`。

`features/settings/weather/WeatherSettings` 提供来源列表、添加与编辑弹窗、来源右键菜单与城市管理。`SettingsCityList` 是来源展开区与编辑弹窗「城市列表」分组共用的城市列表，删除共用同一确认。凭据草稿输入、私钥导入与显隐、临时城市搜索与分项验证都集中在添加与编辑弹窗内；敏感草稿不进入普通偏好、浏览器存储或事件广播。页面状态与流程集中在 `useWeatherSettings`，组件只做布局与事件绑定；`weatherSettings.browser.html` 用生产组件和替代桥验证交互。

`features/settings/appearance` 持有主题包选择、字体列表与三组外观分域；`features/settings/ui` 是共享基元（简介、开关、卡片参数、关于、音乐设置行），设置子域只经 `settings/ui/index.ts` 引用它们。

## 置顶弹层与共享部件

`PopupLayerPage` 按请求渲染菜单、确认框或天气弹窗；`features/tiles/DesktopTileMenu` 与 `TileMenuList` 提供菜单表面与二级列表，配色令牌由[主题变量契约](../docs/design/主题变量契约.md)规定。

`features/weather/WeatherCityDialog` 是四处城市入口共用的弹窗（添加或编辑时的验证城市、来源右键菜单「添加城市」、来源展开区与编辑弹窗的「添加城市或地区」、天气格子菜单里的「添加新城市或地区」）；搜索、验证与确认只走回调，组件自身不导入桥接层。`WeatherSourcePicker` 是格子侧的「选择 API」轻量弹层。

`features/notifications/MessageNotificationHost` 由设置窗挂载，承接 Rust 投影的消息通知。

`features/tile-content/collect-box/CollectEditor` 管理编辑、保存和关闭清理的调用生命周期；`collectEditorImages.ts` 为 Vditor 图片补充本地显示数据、适配放大预览，并修正图片说明转义与目标地址编码；`collectEditorLinks.ts` 与 `bridge/collect.ts` 把链接交给系统打开，文件校验与回收归后端。

`bridge/desktopHost.ts` 只剩「读原生接管快照」一条命令，供设置页运行状态显示逐屏显示器与接管阶段。

## 依赖方向

```text
React feature -> bridge -> Tauri command/event -> src-tauri/src
```

`features/` 使用 `contracts/` 与 `bridge/`；`bridge/` 使用 `contracts/`。全局偏好 Provider 位于 `app/preferences/`，功能域只经 `usePreferences` 读取，不从设置目录导入。前端与 Rust 的模块依赖由 `scripts/检查架构边界.mjs` 以基线校验，新增违规或失效豁免会让 `test:scripts` 失败。

## 已删除与去向

旧 WebView 桌面树（`features/workspace`、`features/tiles` 的格子外框、`features/tile-content` 的各格子、`features/desktop-items`、`features/components` 的运行时装配、`?desktop-host=1` 页面分支与启动覆盖层）随原生渲染删除；桌面装配、命中、投放与浮岛内容现在由 `src-tauri/src/native_ui/render/` 持有。`scripts/ui-fixtures/` 提供原生绘制回归的场景参数。

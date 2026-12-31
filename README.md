# 🖥️ Desktop Tools

Desktop Tools 是一款 Windows 桌面内容工作区。它把桌面文件、文件夹、围栏、文件夹门户和常用信息组件放在同一张可恢复的桌面上；文件本身仍由 Windows 资源管理器管理。

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="resources/screenshots/readme-hero-dark.webp">
    <img src="resources/screenshots/readme-hero-light.webp" alt="Desktop Tools：把桌面文件，放在顺手的位置" width="100%">
  </picture>
</p>

> 本文界面图与动图使用当前调试版在隔离演示数据下的原生渲染画面与界面合成示意。拖入收集箱动图为隔离演示环境中的真实屏幕录制；悬停、频谱与歌词动图由原生诊断帧合成，用于展示界面状态切换，不是实机录屏。资源占用为当前调试版本机空闲实测，数值随系统、主题和内容变化。图中不包含真实文件、账户、天气凭据或个人信息。

## 使用的技术栈

| 层面                 | 使用的技术                                                               |
| -------------------- | ------------------------------------------------------------------------ |
| 应用外壳             | Tauri 2、Rust、Cargo                                                     |
| 桌面与浮岛界面       | Rust 调用 Windows 原生图形接口：Direct2D、DirectWrite、DirectComposition |
| 设置与收集项编辑界面 | React、TypeScript、Vite、WebView2                                        |
| Windows 集成         | Win32 API、Windows Shell、OLE 拖放、系统媒体控制（SMTC）                 |
| 打包                 | npm、NSIS                                                                |

主要界面由 Windows 原生图形接口绘制；设置与编辑窗口按需使用 WebView2。渲染原理、架构图与流程图见 [原生渲染原理](doc/Document/原生渲染原理.md)。

## ✨ 主要功能

### 桌面工作区与围栏

把桌面项目分组到围栏，支持移动、缩放、折叠、边缘吸附、布局恢复和多显示器。文件夹门户可以浏览绑定目录，并接收真实文件的拖入和拖出；同一张桌面还可摆放天气、本地时间和音乐媒体等原生功能格子。

![Desktop Tools 原生渲染的围栏与文件夹门户：项目资料、本周工作与设计素材](resources/screenshots/feature-fences-portal.webp)

<sub>围栏与文件夹门户：项目资料、本周工作与设计素材分区摆放。</sub>

![Desktop Tools 原生渲染的功能格子：天气、音乐媒体与缩小后的本地时间](resources/screenshots/feature-widgets.webp)

<sub>原生功能格子：天气、音乐媒体与本地时间，按信息密度搭配展示。</sub>

### 收集箱

保存文本、图片、音视频等媒体与其他文件，支持预览、筛选、分组、Markdown 编辑、多选和拖出。受管图片与外部链接图片都会显示缩略图和预览；只有源文件不存在或不可访问时才标记为不可用。

![Desktop Tools 当前原生渲染的收集箱：工作备忘、桌面灵感图片与项目说明文件](resources/screenshots/feature-collect.webp)

<sub>拖进来的文字、图片和文件统一收好，随时预览或拖出。</sub>

### 浮岛

屏幕边缘常驻的原生浮岛，支持胶囊与贴边刘海形态，承载音乐、收集箱、天气与消息摘要，不进入工作区布局或撤销历史。悬停可展开查看与操作；把文件拖到浮岛上会直接加入收集箱，天气卡显示所选来源与城市的预报摘要。

**常驻与悬停展开**

![Desktop Tools 顶部刘海浮岛：光标悬停后展开消息与收集记录](resources/screenshots/feature-island-hover.gif)

<sub>顶部刘海贴边常驻；悬停展开消息与收集记录，移开后回到胶囊。</sub>

**拖入收集箱**

![Desktop Tools 真实拖拽演示：把工作备忘拖到顶部浮岛，松开后提示已收入 1 项](resources/screenshots/feature-island-drop.gif)

<sub>实机录制：把文件拖到浮岛上，浮岛提示“松开加入收集箱”，松开后确认已收入。</sub>

**音乐卡片 · 频谱**

![Desktop Tools 音乐卡片频谱动图：频谱条随示例节拍起伏，下方为局部放大视图](resources/screenshots/feature-island-spectrum.gif)

<sub>展开音乐卡片即可看到起伏的频谱条，局部放大便于看清各频段变化。</sub>

**音乐卡片 · 歌词滚动**

![Desktop Tools 音乐卡片歌词滚动动图：上一句、当前句与下一句逐句上滚](resources/screenshots/feature-island-lyrics.gif)

<sub>歌词逐句向上滚动，当前句放大突出显示。</sub>

### 资源占用

桌面与浮岛由 Rust 调用 Windows 原生图形接口绘制，设置与编辑窗口按需使用 WebView2，关闭后释放。下方为当前调试版在本机空闲状态下的实测（30 秒、500 ms 采样，桌面宿主与守护进程合计）：私有内存约 54.4 MB，其中桌面宿主 51.0 MB；CPU 平均占用 0.07%；设置窗关闭时常驻 WebView2 子进程为 0 个。占用随系统、主题与内容变化，仅作本机参考。

![Desktop Tools 当前调试版原生渲染的空闲资源占用实测：私有内存 54.4 MB、CPU 平均 0.07%、常驻 WebView2 子进程 0 个，附 30 秒私有内存趋势](resources/screenshots/feature-resource.webp)

<sub>当前调试版本机实测，30 秒空闲采样；占用随系统、主题和内容变化。</sub>

### 更多能力

- **功能格子**：本地时间、天气与音乐组件。天气支持多家来源、24 小时和 7 天预报；音乐格子显示播放信息，可选歌词。
- **文件保存与拖出**：复制、移动或只保存原路径链接由「文件收入方式」决定，默认复制/移动上限为 `32 MB`，可在设置页调整（`0` 表示不限制）；超限时不再复制或移动，只保留源路径链接。拖出时使用系统文件图标，由 Windows 目标决定复制、移动或创建快捷方式；拖回 Desktop Tools 的收集箱或浮岛不会再次收入或追加。
- **主题**：更换配色、字体和圆角，也可以按自己的喜好调整。
- **插件扩展**：支持通过本地插件包扩展桌面格子、浮岛卡片与设置页选项。插件以独立文件夹和 `manifest.ini` 清单声明，主题可以作为纯数据插件只提供令牌、外观、装饰与自带字体。
- **Windows 协作**：使用系统缩略图和默认程序打开内容，通过 Windows Shell 重命名、复制、移动和删除；文件与文件夹支持系统右键菜单。原位重命名目前面向单选桌面项或单选门户条目，`F2` 用于重命名焦点所在的围栏标题。

## 🚀 编译流程

### 环境要求

- Windows 10/11 x64
- Node.js 与 npm
- Rust stable 与 Cargo
- WebView2 运行环境
- C++ 构建工具

### 安装依赖并运行开发版

```text
npm install
npm run tauri:dev
```

开发版启动前请先退出已安装的 Desktop Tools，否则会因桌面菜单互斥体被占用而直接退出。

### 构建与打包

```text
npm run tauri:build     # 构建 Windows 应用
npm run tauri:installer # 生成未签名 NSIS 安装包
```

安装包输出在 `build/target/release/bundle/nsis/`，安装时可选择仅当前用户或所有用户。

### 常用检查

```text
npm run typecheck      # 类型检查
npm test               # 前端、组件与 Rust 测试
```

## 📖 使用方式

1. 从桌面背景菜单或设置页添加功能格子，可以添加天气、音乐、时间等组件。
2. 拖动文件或文件夹，可以把内容交给文件夹门户或收集箱。
3. 双击、Enter 或格子菜单可以打开对应内容；布局和组件状态会自动保存，下次启动恢复。

## 🚧 功能边界

- 仅支持 Windows 10/11 x64；截图使用演示数据，多显示器、混合 DPI 和透明桌面合成仍需在 Windows 实机上验证。
- Desktop Tools 负责工作区布局、围栏归属、门户配置和功能格子状态；文件事实与 Shell 恢复仍由 Windows Explorer 负责。
- 删除外部链接条目不会删除源文件；删除受管条目会进入收集箱自己的最近删除备份。删除、恢复或重命名中途失败且未能完全还原时，按错误提示保留仍需使用的路径与恢复包。
- 天气使用你自己的和风天气或 Foreca 账户，不内置共享凭据；网络与供应商配额由你的账户决定。
- 插件是本地扩展，由插件目录发现并按清单加载；第三方插件提供的功能与数据取决于该插件及其配置，宿主不内置其服务或凭据。
- 音乐歌词来自公开歌词源，不读取播放器自带歌词；部分播放器需要在客户端开启系统媒体控制（SMTC），否则音乐格子保持空态。

## 📄 许可

核心应用采用 GPL-3.0-or-later，完整许可见 `resources/许可证/`。界面图标取自 [Lucide](https://lucide.dev/icons/)，主题字体与第三方资源许可随资源一并提供。

项目源码：https://github.com/TIAmo1208/DesktopTools

# Rust 源码归档：原生界面与后端

`native_ui/` 与 `backend/` 已按本页建立，`file_proof.rs` 按 ADR-0041 指定的 `crate::file_proof` 留在源码根。现有路径见[工程目录说明](../README.md)。以下是归档规则。

## 第一层：先分界面与后端

在 **Rust 源码根 `src-tauri/src/`** 分开 `native_ui/` 和 `backend/`。仓库根的 `src/` 继续放 React/WebView 前端；Rust 原生界面不搬进 React 工程，也不为分目录另建 Cargo 包。`main.rs`、`lib.rs` 和 `bin/` 保留进程入口与应用装配；入口调用实现，不承载具体功能。

```text
src-tauri/src/                # 目标；只在有实现时建目录
├─ main.rs、lib.rs、bin/      # 应用、guardian 和开发工具的入口
├─ native_ui/                 # 画什么、怎么排版、输入命中哪里
│  ├─ render/                 # 场景、格子、控件、绘制与渲染专用窗口
│  └─ render_tree/            # 插件界面节点、布局与绘制适配
├─ backend/                   # 执行操作、维护权威状态
│  ├─ app/                    # 生命周期、跨功能用例编排与恢复
│  ├─ commands/               # 面向客户端的命令校验、路由
│  ├─ features/               # 产品功能 → workspace、collect、weather、component_runtime 等
│  ├─ platform/               # 系统能力 → windows、shell 等
│  └─ infrastructure/         # 基础设施 → persistence、preferences、tools 等
└─ contracts/                 # 跨界面的命令、事件与快照；不放业务实现
```

## 第二层：按谁负责决定落点

- **同一功能可有两端，但事实只有一份。** 天气卡片的布局、翻页命中归 `native_ui/render/tiles/`；预报请求、凭据、缓存归 `backend/features/weather/`。绘制专用的 Direct2D/窗口消息循环随原生界面；打开真实文件、处理 Shell 数据对象归后端平台层。混合模块按职责拆，不因使用 Win32 就整包搬到后端。
- **工具不是剩余文件的归宿。** 进程日志、跨功能时钟等按能力放在 `backend/infrastructure/tools/log/`、`time/`；宿主能力探活沿用 `tools/probe` 的职责和授权入口。只有一个功能使用的辅助函数和测试留在该功能旁。独立开发工具保留 `bin/` 入口，不混入产品功能。
- **以具体功能收尾。** 例如收集项的引用解析从 `collect/references.rs` 归到 `backend/features/collect/references.rs`，其余收集功能可按同一归属定位。职责单一时一个文件就够，不为凑层数再套目录。

### 原生表面的发布路径

桌面格子（含插件 `render_tree`）→ 每屏 `resident`；浮岛 → 独立 `IslandWindow`。两者与自绘菜单共用 `render/presentation.rs`：按宿主几何和最后成功的 `DrawList` 决定跳过、局部更新或整面重画。`platform/host.rs` 执行 DComp 提交；稳定卡面可由 `platform/stable_layers.rs` 按卡片身份保留像素。窗口、命中与输入队列仍归原线程。预览单次发布；通知按可见帧去重后交给 `UpdateLayeredWindow`，不构建 DComp 树。设置、收集编辑、Shell 菜单与标准 EDIT 不进入这条绘制路径。

## 搬迁时怎么判定完成

每批先列本批的「旧路径 → 目标路径 → 职责」，再核对调用方、模块声明、二进制入口、夹具和脚本中的路径。沿用[分层决策](../../docs/adr/0041-底层与UI的分层边界.md)：领域不依赖 UI、应用装配或命令路由，平台不编排业务，契约不依赖平台。遇到决策指定的模块路径（如 `crate::file_proof`），先协调路径决策，不以目录整理为由改接口或放宽依赖检查。迁完一批再更新现状目录图、校准现有架构检查并跑受影响测试；未迁部分继续标为目标，不写成现状。

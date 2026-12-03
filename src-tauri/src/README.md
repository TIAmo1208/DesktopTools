# 后端边界

`src-tauri/src/` 负责应用生命周期、桌面宿主编排、工作区规则、Windows Shell 访问、持久化、组件运行时和恢复机制。

`backend/commands/` 是暴露给前端的 Tauri 边界；功能目录负责领域行为；`backend/platform/windows/` 负责 Windows API 适配；`contracts/` 保存序列化命令、事件和快照类型；`backend/infrastructure/tools/log/` 提供进程级异步日志；`bin/guardian.rs` 作为独立恢复进程运行。

### 原生表面的发布路径

桌面格子（含插件 `render_tree`）→ 每屏 `resident`；浮岛 → 独立 `IslandWindow`。两者与自绘菜单共用 `render/presentation.rs`：按宿主几何和最后成功的 `DrawList` 决定跳过、局部更新或整面重画。`platform/host.rs` 执行 DComp 提交；稳定卡面可由 `platform/stable_layers.rs` 按卡片身份保留像素。窗口、命中与输入队列仍归原线程。预览单次发布；通知按可见帧去重后交给 `UpdateLayeredWindow`，不构建 DComp 树。设置、收集编辑、Shell 菜单与标准 EDIT 不进入这条绘制路径。

# Rust/Tauri 目录结构

`src-tauri/` 负责 Tauri 应用装配、Windows 桌面宿主、Shell 操作、工作区领域规则、持久化和前端命令边界。Rust 后端是文件事实、布局事务、原生拖放和 Windows API 结果的权威执行层。

新增、移动或拆分 Rust 模块时，先按[原生界面与后端归档规则](src/README.md)判断目标位置。下图记录现状，不作为继续在同层新增功能的依据。

## 目录职责

```text
src-tauri/
├─ src/
│  ├─ main.rs             # 进程入口
│  ├─ lib.rs              # Tauri 应用装配和命令注册
│  ├─ file_proof.rs        # 补偿证据叶子模块（ADR-0041 指定路径 crate::file_proof）
│  ├─ native_ui/          # 画什么、怎么排版、输入命中哪里
│  │  ├─ render/          # 原生渲染核心：绘制指令、DIP/像素几何、Direct2D 绘制、DirectComposition 宿主
│  │  │  ├─ scene/        # 绘制指令、坐标与工作区场景
│  │  │  ├─ tiles/        # 内置格子内容与门户会话
│  │  │  ├─ widgets/      # 菜单、浮岛、预览与消息表面；common/ 为 surface / label 纯函数部件
│  │  │  ├─ platform/     # Windows 宿主、合成、输入与窗口生命周期
│  │  │  ├─ spec.rs       # 规格表（旧 UI 夹具产物）：布局与动效参数的唯一解析入口
│  │  │  ├─ layout.rs     # 布局求解：taffy 承接 flex/grid 盒模型，参数来自规格表（ADR-0059）
│  │  │  ├─ motion.rs     # 动效编排：keyframe 关键帧序列，曲线由规格表驱动（ADR-0060）
│  │  │  ├─ ui_params.rs   # UI 参数快照：主题 ui 段 + 本地覆盖，内置默认由调用处传入
│  │  │  ├─ tuning.rs      # 开发期调参：--tuning 覆盖读写、热重载、浮层与补丁导出（仅 debug）
│  │  │  └─ diag/         # 无窗口 UI 夹具与不变量、几何导出、规格表对账；可选开发工作台的单帧绘制
│  │  └─ render_tree/     # 插件渲染树：节点契约、布局、QuickJS 宿主、插件格子一帧与绘制命令适配
│  ├─ backend/            # 执行操作、维护权威状态
│  │  ├─ app/             # 生命周期、跨功能用例编排与恢复
│  │  │  ├─ host/         # 兼容宿主运行时：接管阶段、逐屏显示器与 Explorer 桌面状态
│  │  │  └─ recovery/     # guardian、健康状态和异常恢复
│  │  ├─ commands/        # 前端命令边界、按领域路由、参数校验、loopback 通道与用例调度
│  │  ├─ command_bridge.rs # 页面命令处理器类型（平台与命令边界的接缝）
│  │  ├─ drop_bridge.rs    # 拖放用例端口与投放输入（平台与布局事务的接缝）
│  │  ├─ features/        # 产品功能
│  │  │  ├─ workspace/    # 布局、围栏、门户、组件和事务规则
│  │  │  ├─ collect/      # 文本、图片、媒体、其他文件、源路径映射、资源、收入取出与删除恢复
│  │  │  ├─ weather/      # 天气凭据、按来源分派的请求与临时验证会话
│  │  │  ├─ component_runtime/ # 组件清单、能力、类型级尺寸与运行时状态
│  │  │  └─ notifications/ # 系统消息队列、系统通知合并与浮岛投影（原生消息表面在 native_ui/render/widgets/toast/）
│  │  ├─ platform/        # 系统能力
│  │  │  ├─ shell/        # 桌面项目事实、Shell 身份、菜单、剪贴板和拖放
│  │  │  └─ windows/      # Windows API、COM、OLE 和原生适配
│  │  └─ infrastructure/  # 基础设施
│  │     ├─ preferences.rs # 偏好存储、校验、读写端口与配置/插件目录解析
│  │     ├─ persistence/  # 布局快照和备份
│  │     └─ tools/        # 进程日志、时钟与能力探活
│  ├─ contracts/          # Rust DTO、事件和结构化错误
│  └─ bin/guardian.rs     # 独立恢复进程入口
├─ capabilities/          # Tauri 权限声明
├─ components/            # Tauri 组件配置
├─ gen/                   # Tauri 生成文件
├─ icons/                 # 应用图标资源
├─ installer/             # NSIS 重装页模板与安装、卸载生命周期钩子
├─ Cargo.toml             # Rust 依赖和构建配置
├─ tauri.conf.json        # Tauri 应用配置
└─ tauri.installer.conf.json # 双安装模式 NSIS 测试安装包覆盖配置（随包写入安装目录 plugin）

```

## 关键边界

- `native_ui/render/` 是原生渲染路线的内核，不依赖 WebView：`native_ui/render/scene/draw.rs` 只定义绘制指令（不含主题与业务语义），`native_ui/render/scene/geometry.rs` 是可单测的纯逻辑（DIP ↔ 物理像素、命中判定、工作区钳制），`native_ui/render/platform/painter.rs` 把指令落到 Direct2D/DirectWrite（字体族取偏好里的界面字体，主题 `theme.json` 的 `appearance.fontFamily` 经偏好生效；只认系统已安装的字族，主题自带的 woff2 字体退回系统界面字体并记一次日志），`native_ui/render/platform/host.rs` 为每块显示器建一块透明 `WS_POPUP` 宿主（`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP`）并在 `IDCompositionSurface` 上绘制。绘制目标必须与合成表面同源：由同一 DXGI 设备建出 `ID2D1Device`，再 `CreateBitmapFromDxgiSurface`。`desktop-tools.exe --native-surface-demo` 显示 5 秒绘制样例；`--native-surface-workspace` 只读已保存的工作区，逐屏绘制围栏、格子外壳与桌面项目图标/名称，约 8 秒后退出。图标与缩略图走 `native_ui/render/widgets/thumbs.rs`：复用 Shell 图像 STA 与有界缓存，绘制线程只读缓存、未就绪先画占位，结果落定后由宿主等事件重绘；目录、快捷方式与提取失败的项目回退系统图标。该诊断会装配已安装插件：插件根解析 → 会话 → 按组件内容盒渲染帧，失败只记 stderr；插件根可用 `--plugin-dir=<路径>` 显式指定（优先于 `DESKTOP_TOOLS_PLUGIN_DIR` 与偏好，只影响诊断）。声明了清单 `[state]` 段、且本轮工作区确实有实例的插件，装配期会读插件设置、按需读 Windows 凭据并向本机回环端点发 HTTP 取只读状态（失败只记 stderr、不注入）。不接管 Explorer；没有布局文件则明确报错。`--native-surface-content` 在独立的内存投影中显示时钟、按收集项逐行绘制标题与压缩后的摘要（超出内容盒的行不画，暂无滚动）、读取已绑定城市的天气缓存并按内容区尺寸选当天摘要/小时/7 天/完整四种呈现（尺寸门槛按视觉规范；天气图形用圆角矩形近似绘制，太阳射线只画四向、云为三块近似；7 天预报首行标「今天」，完整预报带「小时预报」「7 天预报」两个模块标题；小时与日预报的模块错误原因按页面口径显示（空列表用原因代替通用占位，有数据时列表下补一条原因）；小时只画第一页、不做翻页与动画）；不请求天气、不写偏好。只有单屏、三类目标同属唯一旧屏且局部矩形均完整适配时，诊断才以旧屏作为当前屏别名；不更改正式投影。`--native-content-overflow-example` 只显示合成的省略号样例，不读取真实布局和业务数据。`native_ui/render/platform/input.rs` 是输入判定的纯逻辑（命中、焦点、手势区、按下会话与拖动边界）：`workspace_scene::scene_blocks` 是**唯一排序点**（稳定按 `(z, priority)` 升序，焦点块整体移到末尾、内容与边框一起上移），绘制与命中消费同一个块列表，优先级与前端命中图一致（`workspace-background` 1 / 围栏 50 / 门户 60 / 组件本体 60 / `desktop-item` 70）；命中范围是「绘制矩形 ∩ 视口 ∩ 围栏内容框」，背景可命中但不可聚焦，Tab 与方向键只在非背景候选间移动，焦点只存内存。同一模块还承担手势与按下判定，逐条有单测：`tile_gesture_zone` 复刻旧页面八向手柄（边带 8 厚、角 12×12，向矩形外探 4 / 5 DIP）；`cursor_for` 按手势给指针形状；`select_and_press` 返回选择是否变化与需要拖动的冻结快照；`tile_gesture_bounds` 换算出实际边界（吸附 8 DIP、工作区钳制、缩放保持对侧边）。`--native-surface-input` 用脚本驱动这套逻辑，逐步输出光标、命中对象、区域与焦点迁移；`DESKTOP_NATIVE_INPUT_HOLD_MS` 调整每步保持时长。命中场景把插件帧里的 `ActionHit` 也当作命中区（与绘制共用同一内容盒平移与裁剪），判为 `action:<动作>`；`--native-surface-actions` 把当前布局里插件声明的每个动作区当作一次点击，走真实命中 → `input.events` → 重渲染，输出声明数 / 命中数 / 重渲染数 / 帧变化数；声明的动作区点不中或没有可验证动作时退出码非零。`native_ui/render/widgets/menu.rs` 是桌面层右键菜单的原生弹层（`WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW`，置顶、不抢焦点），度量取视觉规范（宽 232、圆角 6、内距 4、行高 28、图标列 16/24、正文 13），键盘走定向消息、鼠标悬停与点击、Esc/失活/菜单外点击关闭；`--native-surface-menu` 在自包含场景里演示打开、键盘选择、鼠标触发与四种关闭路径。可设置 `DESKTOP_NATIVE_SURFACE_REPORT` 指定诊断 JSON 输出路径。主题数据化（ADR-0053 阶段 4）：桌面围栏消费 `theme.json` 的 `ui` 段（`fence.color.*`/`menu.color.*`/`decoration.*` 键）——表面填充/边框、渐变表面、45° 切角轮廓（两个对角削平、另两角折线近似圆角）、投影（两层近似）、扫描线纹理、标题字重与标题下划线；全屏叠层（扫描线/晕影近似）画在全部内容之上。装饰只影响绘制，命中矩形与无装饰时完全一致。`native_ui/render_tree/` 是插件侧的原生渲染基础：节点契约（含 `action` / `key` / `visible`）、单次布局同时产出绘制与 `ActionHit`、QuickJS 宿主（入口入参含 `events` 与按清单过滤的能力快照）、`tile.rs` 把「已加载插件 + 容器尺寸」渲染成一帧绘制命令与命中区；工作区绘制里插件帧优先于内置内容（内容盒内平移、带裁剪），没有帧才回落到内置内容。它不建窗口、不碰 Direct2D、不改默认启动路径。`native_ui/render/platform/preview_window.rs` 是原生悬停预览窗（ADR-0057）：置顶透明、输入穿透、不抢焦点，内容盒最大 `520 × 420 DIP`，贴指针右下 `16 DIP`、越界翻转并钳回工作区；Markdown 按块排版、图片按 contain 居中，关闭与降级见 ADR。`--native-surface-preview` 在独立窗口画一张 Markdown 样例、`--native-surface-preview-image` 画一张生成的渐变图，约 6 秒后关闭并输出卡片与绘制读数，同时断言打开期间前台窗口不变、扩展样式含输入穿透/不激活/工具窗、窗口可见，关闭后句柄失效（不满足则非零退出；不接宿主悬停，只验证窗口与排版）。`--native-surface-resident` 是常驻原生桌面（当前唯一启动路径）：按每台显示器的工作区各铺一块透明宿主、常驻消息循环（验证时用 `DESKTOP_NATIVE_RESIDENT_MS` 自动退出），首帧绘制工作区、鼠标点击聚焦、Tab/方向键移动焦点、时钟按秒刷新、收集箱条目悬停预览（500ms 延时、60 秒空闲销毁）、控件悬停/按下底色、天气翻页点击与滚轮、收集箱滚动条拖动与滚轮、插件动作区点击回传、失活清理、双击打开桌面项目/围栏成员与回车打开焦点项目、按目标实例分派右键菜单动作、接收已保存的偏好与工作区变化通知后更新对应内容；显示器拓扑/DPI 变化时整组窗口重建（上限 8 次）。启动即接管真实桌面：先与接管型 guardian 握手，每屏隐藏创建窗口并走 `ShellDesktopState::attach_hidden` 附着 Explorer 桌面层，附着后以 `HWND_TOP` 提到同级最上（否则被 `SHELLDLL_DefView` 的桌面背景盖住），同一代场景逐屏首帧成功后隐藏系统图标并回读复核，再 `SW_SHOWNOACTIVATE` 显示；退出、失败与 panic 展开经守卫 `Drop` 恢复，强杀由 guardian 恢复。桌面项目图标/缩略图复用 `native_ui/render/widgets/thumbs.rs` 并在结果落定时唤醒重绘。启动路径不创建 WebView 桌面宿主，只保留一个没有窗口的兼容宿主运行时供布局事务、设置快照与工作区命令使用；逐屏宿主窗口、命中图、渲染器心跳与输入拖动命令已随旧桌面树删除。原生路径订阅应用、工作区与插件事件；收集箱条目和天气数据按各自的变化通知重读，不定时扫描设置文件或重读全部内容；Tauri 托管模式下双击收集项按需打开编辑窗（与页面同一实现）。正式浮岛同样走原生 HWND、DirectComposition 与 Direct2D，不再由 Tauri WebView 窗口承载。
`preview.rs` 与 `preview_markdown.rs` 是原生预览的基础：前者用 `image` crate（image-rs，MIT/Apache-2.0）把 BMP/GIF/JPEG/PNG/WebP 首帧解码成预乘 BGRA（格式白名单、单边 ≤4096、总像素 ≤1600 万、分配上限；动图仍只画首帧，逐帧调度未做）；后者复用已在依赖里的 `pulldown-cmark` 把 Markdown 摊平成可绘制块（标题/段落/列表/代码块/引用/图片占位/分隔线，行内强调摊平为纯文本，嵌套列表摊平成单层）。两者由预览窗与悬停预览使用；动图仍只画首帧，逐帧调度未做（ADR-0057 已列降级）。不加参数仍启动原有正式应用。
- `native_ui/render/platform/session.rs` 唯一持有跨屏共用的 `Content`；逐屏会话保存各自的选择、焦点、项目按压、框选、控件按下与滚动条抓取。`resident.rs` 传入已换算的点击、拖动或滚轮事件及只读命中，按序执行命中重建、标脏、窗口播报和再捕获；内容读盘、预览与解码、窗口和绘图仍在适配器侧。
- 门户内部左键按下由 `native_ui/render/platform/session.rs` 解释：导航和选行复用唯一内容会话，折叠面包屑返回菜单意图，由 `resident.rs` 打开菜单。
- 常驻桌面的 `native_ui/render/platform/menu_session.rs` 持有一级和可选二级菜单，每层绑定模型与弹层，并统一持有目标、源屏、锚点和级联计时。整组关闭先销毁二级，再销毁一级；宿主仍负责 HWND 消息分流、重绘及关闭后的真实指针复核。围栏二级项按事件来源从父计划取目标。
- `--native-surface-input-live` 打开可激活的小窗口：居中，最多 900×560 DIP，裁剪显示主屏持久布局右上部分，不跨屏借用、不隐藏 Explorer。Windows 窗口过程接收输入后，沿用同一组命中和焦点函数；只在本窗口前台且有焦点时处理键鼠。插件帧与工作区诊断走同一份装配：命中的 `action:<动作>` 会把动作交回插件（`input.events`）、按该屏写回新帧并重绘，事件记录里带 `plugin_action`；插件根不可用时只降级为空帧。窗口用与正式工作区同一绘制入口画内置内容（时钟/收集箱/天气），时钟按秒重算、文本变化才重绘，数字用表格数字（等宽）避免走秒抖动，行命中与悬停预览读同一份内容模型；收起态标题轨道按页面取「收起高度 − 4」（收集箱 52），标题内边距 4、字重 650，收起时不画正文；收集箱收起时标题换成最新条目并补一行摘要；收集箱列表行的标题/摘要按页面口径（文本标题取首个 Markdown 标题，摘要用 `pulldown-cmark` 摊平、图片摘要「图片」、文件摘要路径、失效条目带「（不可用）」与「源路径无法访问」），行高按摘要实际行数；收集箱图片条目在列表画「偏好宽 × 2/3」的图像槽缩略图（复用预览首帧解码，失败不占位），收集箱底部按视觉规范保留投放带与状态栏各 24 DIP（列表与滚动条只在列表区，状态栏显示「N 项」或「读取失败」，矮于 72 DIP 的内容盒不切这两条带）；指针在收集箱内容盒内滚轮可滚动列表（每格 48 DIP、到边界钳位），内容超出时在右侧画 4 DIP 覆盖式滑块（页面是系统滚动条）：滑块可拖动（拖动时捕获鼠标）、点轨道直接跳到该位置，滑块悬停/按下会加深；窗口失焦会收起预览、清掉控件悬停/按下态并释放鼠标捕获；指针离开窗口靠 200ms 定时器轮询（这个 windows 绑定没有 TrackMouseEvent），离开后同样收起预览与悬停态；指针停在预览窗上不算离开（预览是独立顶层窗口且输入穿透，按窗口屏幕矩形判断指针位置），预览空闲 60 秒自动销毁；指针在天气小时条（小时档或完整预报）上滚轮可翻页，标题右侧另有 ‹ › 翻页按钮（禁用态次要色，悬停/按下有底色，按下与松开在同一按钮上才算点击），指针停在收集箱某一条上满 `500ms` 时，在指针旁显示该条的预览（图片项直接看图，其余按 Markdown；行几何与绘制同源，行间距不命中），离开、点击、Esc 或失焦关闭；预览是独立浮层窗口（ADR-0057），目前只挂在这个原型窗口上，常驻宿主尚未接入悬停。Esc 或 60 秒超时退出，失焦清空临时焦点，DPI/显示环境变化则停止而不按旧比例继续命中。手工使用不投递任何探针消息。追加 `--verify-window-messages` 先不激活地显示并待命，300 秒内未激活就退出且零投递。只有演示窗口已是前台焦点且收到开始区点击或 F8，才定向 PostMessage 到本窗口；该测试验证消息链路，不是物理键鼠证据。
- `--native-surface-input-fixture` 只在内存构建测试围栏、时钟壳与门户，复用上述窗口消息与生产命中/焦点路径，等待 300 秒内的显式开始信号。此模式不打开持久布局、偏好或配置定位文件；不能作为用户实际布局的呈现证据。
- 常驻桌面在 `native_ui/render/platform/resident.rs` 用 `invalidate_screen_scene` 统一处理系统深浅、调参版本及新偏好触发的逐屏场景失效并标脏；插件、命中、预览、字体资源和唤醒保留各自触发路径。
- `native_ui/render/ui_params.rs` 把主题 `theme.json` 的 `ui` 段与 debug 本地覆盖合成一张只读快照，布局与绘制按 `<componentId>.<element>.<property>` 取值（内置默认由调用处传入）；debug 下记录本场景读到的键，未读、重复与越界键写 WARN。外壳键 `card.radius` / `card.shadow.offsetY` 与 `<component>.title.fontSize/fontWeight` 对任一组件生效；天气、时钟、收集箱、音乐、菜单、预览、通知、浮岛卡片与切态时长、重命名窗已接入绘制/时长类键（行高/间距等布局字段后续阶段接入），插件内容不开放。`native_ui/render/tuning.rs` 是开发期调参工具，不进正式路径：仅 debug 构建在启动参数含 `--tuning` 时启用（release 不编译覆盖与浮层，未激活时零行为变化）。左下浮层按读取记录列出悬停格子的可调键，`Tab` 切换、数字键选择、`Ctrl/Shift+滚轮` 调值，`Ctrl+Shift+C` 把本帧覆盖偏离写成 `{"ui":{...}}` 写入系统剪贴板。覆盖文件固定在 `build/ui-overrides.json`（开发版 exe 上三级定位到仓库根；本地文件随 `build/` 忽略，不提交），`300ms` 内热重载，解析失败保留上一份并在浮层报错。
- `--native-spec-diff` 把夹具规格表（`desktop-tools/specs@1`）与原生几何导出（`desktop-tools/geometry@1`）逐项对账：容差取共享清单（位置 / 尺寸 / 圆角 ±1 DIP，字号 / 字重 / 颜色精确），比较矩形、字号、字重、圆角、不透明度与底色，差异按元素与类别逐条落 `build/reference/规格差异.json`（`--out=` 可改）；`--specs=` / `--geometry=` 指定两侧输入，`--screen=` 只对账指定屏。旧 UI 里 `opacity: 0` 的隐藏元素与被格子外框裁掉的折叠态内容记进 `excluded` 并带理由，不当差异。退出码 0 无差异、1 有差异、2 环境或解析失败；等价入口 `npm run ui:spec-diff`。
- `--ui-fixture=collect-box --size=420x360 --state=展开 --theme=dark --dpi=1.25 --out-json=build/fixtures/collect.json` 在内存中绘制一个场景，只写原生 `DrawList` 的有序 `commands`，不启动桌面、窗口或 GPU。六个参数均必填；`size` 是合成工作区以内的正整数 DIP（最大 `1920x1080`），`dpi` 是缩放倍率（`1` 表示 96 DPI），主题取 `dark` / `light`。音乐、门户、天气、收集箱的状态标识与几何导出一致；围栏仅接受实际注入的「展开」「折叠」。图片指令保留目标矩形和源像素尺寸，不包含像素。参数或输出失败以退出码 2 结束，不回落到应用启动。
- `--native-geometry-dump` 把五类格子（音乐 / 门户 / 天气 / 收集箱 / 围栏）的原生布局导出成 JSON：不开窗、不接管桌面、不读用户数据，夹具自包含；每个元素给 `rect`（DIP，原点为格子外框左上角）、字号、字重、颜色、圆角、透明度与 `present`（`false` 表示原生当前不绘制该元素）。元素键与矩阵来自共享清单 `scripts/几何元素清单.json`，输出与 `docs/design/原生还原契约.md` 同构，供与旧 WebView 基准逐项对账；`--out=<路径>` 落盘，`--screen=` / `--state=` 过滤。可加 `--screenshots=<目录>`，使用同一绘制列表按变体 DPI 绘制到 Direct2D 位图并导出 PNG；这是离屏原生画面，不是 Explorer 桌面截图。
- `--refresh-policy-probe` 反复采样真实前台并打印刷新暂停判定：每行一条 JSON，含外部焦点、最大化、逐屏覆盖、`pausedAll` 与 `pausedHosts`。参数 `--times=`（默认 12）、`--interval-ms=`（默认 500）、`--pause-on-fullscreen=0|1`、`--pause-on-focus=0|1`（默认按开启）。不建窗口、不接管桌面、跑完即退出；「桌面到底有没有在暂停刷新」看不出像素差别，用这行判定核对。
- 常驻音乐格的 `resident_music.rs` 消费媒体会话、时间轴和歌词缓存；按钮释放时按会话身份和能力校验，再把动作交给媒体线程。`music_tile.rs` 的布局同时用于绘制与命中，频谱独占条带，歌词按内容盒高度、宽度和有无同步词决定置底、居右或收起。无会话保留空信息行及三个禁用按钮，不绘制进度轨。
- 常驻门户格由 `portal_tile.rs` 画 28 DIP 导航（上一级 / 根目录 / 折叠面包屑）、最小行高 28 的独立滚动列表与加载 / 空 / 错误三态（错误态带「重试」），`portal_session.rs` 保存每个实例的当前目录、目录快照、滚动与选中并复用命令层 `read_snapshot`；图标仍是旧 CSS 的 folder / file 图形，不是 Shell 图像。`--native-surface-portal` 用临时目录跑导航、滚动与三态断言并输出 JSON，退出码非零表示断言失败。
- `desktop-tools.exe --native-desktop` 是显式的常驻**保护态**：与正式桌面共用单实例与 Explorer 层级附着；guardian 使用专有 `monitor-only` 握手，只等主进程退出或停止事件，绝不改 Explorer 图标可见性。不支持此协议的旧 guardian 会使启动失败，不降级到恢复模式；每屏 HWND 在隐藏状态下发布真实布局首帧。不启动 WebView 桌面、设置、浮岛或其他产品表面。没有 Shell 图像与交互命中时绝不隐藏 Explorer 项目，也不显示不可用外壳；不能作为完整桌面的替代。此进程仅接收 `desktop-tools.exe --desktop-menu exit` 正常退出，不注册产品菜单。检测到显示环境或附着父窗失效时安全停止，不热切换默认配置。

- `backend/features/component_runtime/mod.rs` 读 `manifest.ini` 的 `[plugin]`、`[tiles]` 与 `[tiles.size]` 三节：`[tiles]` 每行 `键 = 显示名`，按序保留、第一节为默认类型，空节、非法键、重复键都让整份清单进 `failures`；`[tiles.size]` 每行 `类型键 = 默认宽x高` 或 `类型键 = 默认宽x高, 最小宽x高`，只对已声明类型生效，未知键、非法尺寸与重复行记 WARN 后忽略，下发为 `tileTypes[].defaultSize` 与 `tileTypes[].minimumSize`。`contracts/component.rs` 的 `tile_type_bucket` 是计数归属的唯一口径：视图按实例 `state.tileType` 分桶，缺失时记到第一节，没有 `[tiles]` 的组件共用一个桶。`backend/features/workspace/mod.rs` 在创建命令上做数量校验与类型级下限校验，`component_runtime::plugin_tile_limit_reached` 按同一口径逐类计数，`maxTiles` 因此是每类各自的上限；`create_plugin_component` 先校验类型是否在清单里，再把类型写进新实例的 `state`，并按该类型的默认尺寸（未声明时用公共默认尺寸、不低于有效下限）算创建边界。
- `backend/commands/weather.rs` 把凭据草稿类命令（临时城市搜索、验证城市、把验证通过的城市写入来源列表、保存与清除）保留给设置窗口，桌面 transport 另提供已保存凭据下的来源列表、某来源城市列表读写、按来源城市搜索与天气读取。`backend/features/weather/source.rs` 定义来源标识与顺序；`backend/features/weather/credentials.rs` 按来源各保存一条 Windows Credential Manager 记录（和风沿用既有应用级记录名，其他来源在其后追加来源标识）；`backend/features/weather/mod.rs` 管理草稿、并发互斥、取消、保存门槛、来源列表与运行期可用状态、存活探测与按来源删除，运行期状态按来源索引：凭据记录名与 `weather-cities-<来源>.json` 城市列表文件按来源派生，配置代次、取消标记与退避记录都以来源为键，磁盘预报缓存仍按配置指纹与城市标识保存；`backend/features/weather/provider.rs` 与 `backend/features/weather/foreca.rs` 分别校验各自凭据、签发 JWT 或使用 Bearer 令牌、按来源校验城市与天气数据。网络任务只在用户操作时创建，禁止重定向，限制超时与响应大小；城市搜索结果和天气验证响应不落盘。天气格子在拖动缩放期间按实时尺寸切换布局，详情入口由前端公共标题栏提供；`backend/features/weather/activity.rs` 按权威布局与偏好推导展开实例与浮岛天气卡的活动目标（旧页面宿主的显式登记并入同一份计划），并通过 `weather-forecast-changed` 通知预报更新。天气格子与收集箱一样由组件清单声明可创建、可移除，创建入口写入绑定标识并在同一链路开启天气功能开关。

- `backend/infrastructure/preferences.rs` 维护配置目录与插件目录。配置目录仍用启动定位目录里的 `config-location.json`。插件目录不迁移：`pluginDirectory` 为空时用可执行文件所在目录下的 `plugin`（安装后即安装目录 `\plugin`），显式路径仍按原有安全边界覆盖；取不到程序目录时报错，不回退到 `%APPDATA%`。运行期内目录冻结，改偏好下次启动再生效，不复制旧目录。插件安装按 `作者@名称` 落盘并原样保留清单标识，同一作者同一标识视为同一插件。
- `installer/` 包含 NSIS 自定义重装页与生命周期钩子。`tauri.installer.conf.json` 把随包插件资源直接写到 `$INSTDIR\plugin`，`hooks.nsh` 不再在安装后复制插件，也不在卸载时按清单清理。真正卸载且非升级时删除 `$INSTDIR\plugin`。

- `backend/commands/` 负责跨边界校验与调度，不持有长期领域状态。`backend/infrastructure/tools/probe.rs` 是插件能力 `probe-service-status` 的唯一探活实现：探测地址与 2 秒超时在宿主内固定，不进入命令入参或插件设置；它新开独立的 HTTP 客户端，不启用 cookie jar，也不带浏览器来源头，把观察结果判成在线、探测被拒、未运行或未知四档，只回传判定时刻与该服务的启动时间，不透传服务端返回原文。该文件不注册成平铺原生命令，只由能力通道按实例授权后调用。
- `backend/commands/loopback.rs` 与 `backend/features/component_runtime/loopback.rs` 是插件能力 `loopback-channel` 的实现：`register_loopback_channel`、`read_loopback_channel`、`request_loopback` 三条命令在 Tauri 与本地 transport 共用同一门禁，按 `instanceId` 校验能力授权。监听只绑本机 IPv4 回环地址，`baseUrl` 只接受 `http://127.0.0.1:<port>` 或 `http://localhost:<port>` 并归一为本机 IPv4；每条通道保留有界的原始请求缓冲（条数、单条上限与保留时长见 ADR-0038），读到即消费；凭据用 `CredReadW` 读取并清零系统缓冲区，出站自动注入、入站用常量时间比较校验，校验失败回 `401` 且不入缓冲，已校验的凭据头在交给插件前移除。缓冲更新复用 `component-host-event`（`kind = loopback-data:<channelId>`），首次读取后才投递；逐屏转发时通道数据通知不依赖时间消费者。实例移除与插件卸载都会释放端口并清缓冲。宿主不解析也缓存任何业务数据，过期判定归插件。
- `backend/features/workspace/` 负责自有布局、围栏归属、门户和组件布局事务，不执行文件操作；偏好写入经 `PreferencesStore` 端口由应用层提交，不直接持有设置状态。各类格子的持久展开边界统一使用工作区契约中的公共尺寸底线，临时投射单独校验；内容可读性和标题占位由前端负责。
- `backend/platform/shell/` 负责 Shell 项目身份、真实文件操作、菜单、剪贴板和 Shell OLE 数据对象。
- `backend/platform/windows/shell.rs` 的 Shell 变化监听在桌面命名空间、用户桌面与公共桌面三个根上注册 `SHCNRF_InterruptLevel | SHCNRF_ShellLevel | SHCNRF_NewDelivery`；只注册 Shell 级收不到文件系统层的新建、删除和重命名。协调线程（`backend/commands/desktop_item.rs`）按 `250 ms` 合并窗口（`merge_change_window`）收集通知后重新枚举并发布快照，桌面增删改约 `0.5 s` 内更新，拖动期间的通知排队到拖动结束或取消后再处理。
- `backend/platform/shell/images.rs` 持有独立图像 STA、去重队列和有界 LRU；`backend/platform/windows/shell_image.rs` 在所属线程提取 Shell 缩略图、转换 PNG 及原生拖动位图。`get_desktop_item_image` 校验当前项目身份后请求图像，Shell 变化使缓存和在途结果失效，原生拖动只读取已完成缓存。
- `backend/app/host/` 保留兼容宿主运行时与历史逐显示器 WebView 桌面实现；正式桌面和正式浮岛都不从这里创建 WebView。`DesktopHostRuntime::headless` 仍为布局事务、设置命令和显示器校验提供兼容边界。
- `backend/platform/windows/` 集中维护 COM、OLE、DPI、窗口消息和 Windows API 适配；页面命令只接收组合根注入的处理器，原生拖放只持有应用层注入的端口，不直接调用应用用例。正式浮岛位于 `native_ui/render/widgets/island/mod.rs`、`native_ui/render/platform/island_runtime.rs` 与 `native_ui/render/widgets/island_sources.rs`：`NativeIslandRuntime` 的独立线程持有 HWND、DirectComposition 表面、OLE guard 与消息泵，`island_sources` 从偏好、组件运行时、Toast、SMTC、天气和收集箱读取同一份权威事实，普通事件触发重投影，频谱帧直接更新当前投影。`backend/platform/windows/island_drop.rs` 把 Shell 投放目标注册到原生浮岛 HWND，只在岛卡顺序含收集箱时接收；收入仍走应用层 `IslandDropPort`。ToastManager 继续持有原生消息队列，浮岛只读投影并把关闭动作交回同一路径。旧 `backend/platform/windows/island.rs`、`backend/commands/island.rs` 与 `desktop-tools-island` 协议属于已退出正式启动路径的 WebView 实现，不得作为当前架构入口或回退开关。插件卡当前仅投影清单名称与可选单行摘要，完整插件树、hover 自绘与动作接入仍是 ADR-0058 的已知降级。`integrity.rs` 在启动时读取本进程完整性级别：低于中完整性时显示原生错误对话框并以退出码 1 结束，不进入 Tauri 初始化，避免低完整性进程附着 Explorer 失败后以 setup panic 结束。
- `native_ui/render/widgets/island/deferred.rs` 是浮岛消息分发后的延迟阶段解释器：依次处理卡片动作、交互阶段与可见帧阶段，向消息泵返回继续本轮或跳到下一轮；动作仍通过现有 `RuntimeAction` 交回业务入口，不另建待办队列。
- `backend/platform/windows/popup_layer.rs` 维护唯一的置顶弹层窗口（透明、无边框、不进任务栏、`always_on_top`）：宿主提交命令表与锚点，页面先量后显并上报尺寸，Rust 换算屏幕物理像素、整体推回工作区后显示；失活按取消收束并还原前台，关闭后空闲 90 秒销毁以释放 WebView2。命令入口 `open_popup_layer` / `dismiss_popup_layer` / `update_popup_layer_payload`，页面入口 `get_popup_layer_request` / `set_popup_layer_frame` / `finish_popup_layer`，结果事件 `popup-layer-result`。决策见 ADR-0040。
- `backend/platform/windows/drop_content.rs` 探测有界源格式、声明业务白名单、协商效果并提取自有数据；`desktop_host.rs` 在既有 OLE 入口按最高命中目标分流。`backend/app/desktop_drop.rs` 复核实例、功能开关与运行时注册，再交给 `backend/features/collect/drop.rs` 或 Shell STA；浮岛投放复用同一收集收入入口，但只校验岛卡顺序，不依赖工作区命中区域；后台不持有原生拖放数据对象。
- `backend/features/collect/drop.rs` 负责一次拖入的格式去重、Markdown 追加及资源收入，正文保存使用既有 Windows 原子替换能力，失败保留已保存正文与可追踪的资源路径。
- `backend/features/collect/items.rs` 管理根目录独立图片文件与源路径映射记录，`CollectKind` 只表示内容类型（文本、图片、媒体、其他文件；音视频按扩展名识别），`CollectStorage` 表示保存方式（Markdown、根目录文件、映射）；映射的 `info.json` 记录源路径与真实内容类型。`backend/features/collect/transfer.rs` 管理复制导出及内部逐项复制、追加，复用 `references.rs` 改写复制资源的 Markdown 引用。独立图片复制到 `collect` 根目录并使用文件名身份，扫描不递归文档资源目录，映射不复制源文件；只有映射目标不存在或不可访问时标为不可用，删除恢复与清理按保存方式处理。编辑窗状态由 `backend/commands/collect.rs` 在两种命令 transport 和 OLE 业务入口通过同一窗口注册锁查询并保护写入，正文追加逐项拒绝编辑中的目标。
- `native_ui/render/tiles/content/collect_box/mod.rs` 的 `collect_row_with_images` / `collect_thumbnail` 以内容类型生成行与预览，并通过 Shell 图像 STA 的 `96` 物理像素有界缓存统一提供桌面与浮岛缩略图；无应用上下文的测试/诊断才回退纯解码。`collect_preview_list` 只构造当前条目的独立圆角底板与内容，`rasterize_collect_preview` 以桌面完整行或浮岛单元格边界离屏光栅化拖出鼠标预览，保留 DPI 与抓取偏移，不读取已发布帧或卡片图层。
- `backend/features/collect/mod.rs` 有界读取收集项引用的本地图片；`backend/commands/collect.rs` 提供图片读取命令，并校验网页、邮件链接后复用 Windows 默认打开能力。
- `backend/features/collect/cleanup.rs` 管理附件归属证据与关闭清理，`backend/features/collect/references.rs` 负责 Markdown 引用解析和改名转换。
- 运行时不再保留 DSH 专属领域：DSH 接入由 `plugin/` 里的插件承载，连接、配对、轮询与提醒都在插件内，见 ADR-0051。插件可声明多个已知能力（`required_capabilities` 去重后非空）；浮岛合成实例 `island.<pluginId>` 与工作区实例共用同一能力校验，也允许注册 loopback 通道。`backend/commands/plugin.rs` 提供 `plugin_credential_set` / `plugin_credential_clear`（只写不读，命名空间 `DesktopTools/plugin/<pluginId>/<slot>`）、`plugin_credential_exchange`（宿主向 `http://127.0.0.1:<port>/<path>` 取回秘密并直接落槽，只回 `{ stored: true }`，禁代理/禁重定向、5 秒超时、响应上限 64 KiB）、`publish_island_message`（真事件 `island-plugin-message`，载荷 `{ source, key, kind, text, unixMillis }`，正文去控制字符、空与超长拒绝）与 `open_uri`（仅 `dsh:` 与 `https:`），五条命令经 `route_plugin` 进入逐屏注入桥。凭据目标按 Windows 不区分大小写的单点分类：只允许本插件命名空间或兼容的 `DesktopTools/astrbot-status`；`credentialPrefix` 只允许 `Bearer `。岛实例的可见与保留集合按「岛开关 + 卡片顺序 + 插件未停用」计算，偏好保存后立即裁剪通道。旧的原生 DSH 命令、事件、`official.dsh` 清单与 `DesktopTools/dsh-bridge` 保留凭据判断均已删除。
- `contracts/` 与前端 `src/contracts/` 对齐跨边界数据形状。

## 数据方向

```text
React feature -> bridge -> commands
  -> workspace / shell / persistence / component_runtime
  -> host / platform/windows
  -> Windows Shell / 原生 HWND 与合成表面 / 按需 WebView2 / 文件系统
  -> contracts + events -> React feature
```

修改 Rust 或 Cargo 配置前，按根目录 `AGENTS.md` 停止开发监听；Cargo 检查、测试和构建必须串行并沿用项目指定工具链与共享构建目录。

`npm run tauri:installer` 先由 `scripts/prepare-licenses.mjs` 整理当前锁定依赖许可，再加载安装包覆盖配置构建与打包。普通开发和纯程序构建不依赖生成的许可文件。安装钩子复用应用桌面菜单命令，不持有业务状态；生命周期与分发边界见 ADR-0024。`installer/installer.nsi` 取自 tauri-bundler 的 NSIS 模板，只改动检测到已安装版本时的选项，升级 `@tauri-apps/cli` 后须重新对比上游模板并回放该修改。

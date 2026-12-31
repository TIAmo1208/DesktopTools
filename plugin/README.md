# 插件总览

Desktop Tools 支持通过本地插件扩展桌面格子、浮岛卡与设置页选项。插件以轻量外壳对象的形式与宿主交互，具有极简的生命周期与配置规范。

## 什么是插件包

每个插件是一个独立的文件夹，结构扁平清晰：
- 插件文件夹必须直接放置于**插件根目录**的第一层子级中（不支持多层嵌套子文件夹）。
- 文件夹内必须包含 UTF-8 编码的清单文件 `manifest.ini`。
- 文件夹内包含入口脚本（例如 `index.js`）及关联的静态样式文件（例如 `style.css`）。主题插件可只用 `theme.json`（纯数据主题：令牌、外观、装饰与自带字体），入口脚本与 `theme.css` 都可缺省；需要主题自带的运行期行为时再提供入口脚本。需要自带字体时把字体文件一起放进该文件夹，在 `theme.json` 的 `fonts` 里声明。
- 可在插件根目录附 `README.md`（UTF-8，最大 512 KiB），设置二级页的「概述」页签会用 Markdown 展示其内容；只认这个文件名，不读取 `说明.md` 或子目录文档，缺失或空文档时不显示「概述」页签。README 可用相对路径引用插件目录内的 PNG/JPEG/WebP/GIF 图片（单张≤4 MiB）作为视觉预览，例如 `![界面预览](./preview.png)`。
- 清单可选 `updatedAt = YYYY-MM-DD` 声明版本日期（零填充的真实公历日期），设置页的插件信息栏显示为「更新日期」；未声明时不显示这一行。
- 文件夹名是清单 `name`，或设置页安装写入的 `作者@名称`。手工放入的插件用 `名称` 即可；同一个作者名加同一个 `id` 才算同一个插件。
- 以 `.` 开头的文件夹不注册，安装用的 `.install-*` 临时目录因此不会被当成插件。
- 主题插件文件夹按 `主题-<主题名>` 命名，以便与格子插件区分，例如 `主题-青笺`。这是仓库与分发约定，宿主不强制前缀；清单 `name` 仍须与文件夹名一致。
- `id` 由作者在清单里声明，安装时原样保留，不重新生成也不改写；内容不在安装阶段校验，格式错误由运行时扫描报出。

## 默认插件根目录与生效目录

- 默认插件路径：可执行文件所在目录下的 `plugin`，即安装目录 `plugin` 子目录。无法定位程序时明确报错，不回退到用户数据目录。
- `pluginDirectory` 可显式覆盖默认目录，仍按既有绝对路径与特殊字符规则校验；修改后下次启动直接采用，运行期不热切换。
- 不读写插件位置指针，不自动复制迁移旧插件，也不提供旧版兼容。
- 开发运行通常使用 `build/target/debug/plugin`，不自动使用仓库 `plugin/`；开发者可显式设置插件目录。

## 安装途径

1. **安装包直接输出**：插件资源随程序写入安装目录的 `plugin`，不再由主程序复制第二份。升级按打包清单覆盖同名文件，保留用户新增插件；真正卸载会删除该目录内全部插件，包括用户自装插件，无独立清理勾选。安装目录外的显式插件目录不被安装器写入或清理，配置目录中的自定义设置继续保留。
2. **设置页手动安装**：在 Desktop Tools 的「设置 → 插件」页面中：
   - 支持通过「选择文件夹」直接安装包含 `manifest.ini` 的插件开发目录。
   - 支持通过「安装压缩包」安装 `.zip` 格式的插件包（清单位于压缩包根目录或仅下一层子目录内）。

## AstrBot 侧插件（随包附带，手动安装）

`AstrBot 状态/astrbot_plugin_desktop_status/` 是给 **AstrBot（Star 插件）** 用的包，不是 Desktop Tools 的格子插件：

- 该目录没有 `manifest.ini`；宿主只扫描插件根下一层含 `manifest.ini` 的文件夹，因此它不会被注册成 Desktop Tools 插件。
- 用户手动把整个 `astrbot_plugin_desktop_status` 文件夹复制到 AstrBot 数据目录下的 `data/plugins/`，重启 AstrBot 即可加载。安装步骤、配置项（`push_url` 默认 `127.0.0.1:8765`、`listen_port` 默认 `8766`、共享 `token`）、对外接口与安全边界见该目录内的 `README.md`。
- 插件在 AstrBot 进程内采集服务、平台、资源、消息、日志与 Token 用量，按快照契约 v2（同目录 `snapshot.schema.json`）推送；拿不到的项一律给 `null`，服务状态分在线、离线、探测被拒、未知四档，判定看 `service.probe.level`。
- 桌面侧由「AstrBot 状态」格子插件经宿主的 `loopback-channel` 能力接收：一条 `mode=listen` 通道绑 `127.0.0.1:8765` 接推送，一条 `mode=request` 通道指向 `http://127.0.0.1:8766` 做拉取兜底与平台启停；双向共用 `X-Status-Token` 头，密钥存放在 Windows 凭据管理器的 `DesktopTools/astrbot-status` 记录里，插件拿不到明文。解析、缓存与过期判定都在插件内，宿主只做传输。推送端口被占用时只走拉取兜底。决策见 `docs/adr/0052-AstrBot状态采集链路.md` 与 `docs/adr/0038-插件loopback通道.md`。
- 安装、取共享 token、在「设置 → 功能格子 → AstrBot 状态」配对以及常见故障排查，见 [AstrBot 状态插件安装与配对](./AstrBot 状态/AstrBot状态插件安装与配对.md)。

## DSH 接入插件（手动安装）

`DSH 接入/` 是桌面侧的浮岛卡插件，同目录下的 `dsh-bridge/`（装在 DSH 里的 Host 桥）是它配套的另一半，两者放在同一插件目录里分发：

- 清单声明 `island = 1`、`creatable = 0`，不占桌面格子；在「设置 → 浮岛」勾选后出现在浮岛。
- 能力：`loopback-channel` 连本机 `127.0.0.1:47832`；`plugin-credential` 把配对令牌写进 `DesktopTools/plugin/plugin.dsh-status/token`（只写不读）；`publish-island-message` 投递岛内提醒；`open-uri` 打开 `dsh:open`。
- 连接、配对、轮询与提醒都在插件内；运行时只提供传输与投递，不再有原生 DSH 领域。决策见 `docs/adr/0051-DSH接入改为插件与通用能力.md`。
- 安装与配对步骤见 [DSH 接入/README.md](./DSH%20接入/README.md)。

## 预设示例索引与开发方向

仓库根目录下的 `plugin/` 目录提供主题插件、功能插件和开发示例。安装包通过 `src-tauri/tauri.installer.conf.json` 显式映射分发 `主题-青笺/`、`主题-宋律/`、`主题-夜之城/`、`主题-封锁橙/`、`AstrBot 状态/`、`docs/` 与 `README.md`；`示例/` 下的五个格子/设置/浮岛示例仅保留在仓库，不进入安装包。运行时只扫描插件根下一层含 `manifest.ini` 的文件夹，不递归扫描 `示例/`，文档目录不注册为插件。

| 示例目录 | 插件 ID | 适用场景 / 开发方向 |
|---|---|---|
| [示例-最小格子](./示例/示例-最小格子) | `plugin.example.minimal` | **纯桌面格子组件**：演示 `renderTile` 挂载静态 DOM、开启定时器及返回注销清理函数。 |
| [示例-设置条目](./示例/示例-设置条目) | `plugin.example.settings` | **纯设置扩展条目**：`creatable=0`，不导出 `renderTile`，仅导出 `settingsEntries` 演示读取与保存插件自定义设置。 |
| [示例-格子与设置](./示例/示例-格子与设置) | `plugin.example.combined` | **复合型插件**：同时具备桌面格子与独立设置页条目。演示设置变更驱动格子重新渲染、多实例限制（`maxTiles=2`）及通过 `import.meta.url` 加载独立样式表 `style.css`。 |
| [示例-多类型格子](./示例/示例-多类型格子) | `plugin.example.multi` | **一插件多格子类型**：清单 `[tiles]` 声明时钟、日期、标签三种类型，创建时先选类型；`renderTile` 按 `context.tileType` 画不同粒度，`maxTiles` 按类型分别计算。 |
| [示例-浮岛卡](./示例/示例-浮岛卡) | `plugin.example.island` | **浮岛卡**：清单 `island = 1`、`creatable = 0`，同一份 `renderTile` 只画一行状态，只用 `--fence-*` 令牌上色。浮岛卡不占 `maxTiles`，展开可拖动排序，外壳尺寸与交互约束见[开发指南](./docs/开发指南.md)「浮岛卡」。 |
| [主题-青笺](./主题-青笺) | `plugin.theme-qingjian` | **主题插件**：`role=theme`，纯数据主题（无入口脚本、无样式表）。界面令牌写 `theme.json` 的 `uiTokens`，围栏/菜单颜色写 `ui` 的 `fence.color.*`/`menu.color.*`（浅/深对象），外观四项写 `appearance`。 |
| [主题-宋律](./主题-宋律) | `plugin.theme-songlv` | **主题插件**：宣纸浅色与夜墨深色两套宋制配色，青绿承担交互强调色、窑铜用于桌面与菜单边框；自带裁剪过的思源宋体（SIL OFL 1.1），安装后进入外观字体列表。 |
| [主题-夜之城](./主题-夜之城) | `plugin.theme-nightcity` | **主题插件**（纯数据）：NC 黄与霓虹青的夜之搭配色；CRT 扫描线、全屏网格叠层、悬停冷光、交互控件 45° 切角与等宽数字都写在 `theme.json` 的 `ui` 段（`decoration.*` 键），不打包字体、没有入口脚本与样式表。原脚本附带的「夜之城时钟」格子已移除。 |
| [主题-封锁橙](./主题-封锁橙) | `plugin.theme-blockade` | **主题插件**（纯数据）：暖灰纸与冷灰墨两套调色板；交互控件三档 45° 切角（分段控件不切角）、行顶焦点条、四角刻线、中性选中、内高光材质、等宽数字、标题字距与单层投影写在 `theme.json` 的 `ui` 段（`decoration.*` 键），设置页几何由宿主固定规则按数据切换，不打包字体、没有入口脚本与样式表。 |
| [AstrBot 状态](./AstrBot%20状态) | `plugin.astrbot-status` | **声明宿主能力的功能插件**：清单只声明 `required_capabilities = loopback-channel`，经宿主的本机 loopback 通道读取 AstrBot 采集插件推送的快照（v2），自己解析、缓存与判过期。格子按功能拆成六个类型（状态、就绪时长、平台连接、资源占用、消息量、运行日志），各自声明默认与最小尺寸，设计见 `docs/design/AstrBot状态格子.md`。 |

## 快速开始

1. 在 `plugin/` 目录下参考上述示例创建一个新文件夹（文件夹名称必须与 `manifest.ini` 中的 `name` 严格一致；经设置页安装时宿主会装到 `作者@名称` 文件夹）。
2. 在该文件夹中创建 `manifest.ini`，声明插件基本元数据（名称、版本、入口脚本、创建上限等）。
3. 编写 `index.js` 入口文件，默认导出一个符合外壳契约的对象：
   ```javascript
   export default {
       renderTile(container, context) {
           container.innerHTML = "<div>你好，桌面插件！</div>";
           return () => {
               // 退出清理逻辑
           };
       },
   };
   ```
4. 将整个插件文件夹放入程序所在目录的 `plugin`（或显式配置的插件目录），或者在「设置 → 插件」中点击安装。

## 调试与生效机制

- **日志排查**：在开发环境下打开控制台或检查应用运行日志，若清单格式不合法、入口缺失或脚本语法错误，宿主会在运行时输出包含插件 ID 的 WARN 或 ERROR 级别的警告日志。
- **生效机制与重启**：
  - 通过设置界面的安装/卸载命令操作后，宿主会立即重新扫描清单并广播运行时快照，列表即时刷新。
  - 若在外部直接手动编辑、修改文件、覆盖脚本或替换样式，模块受同源模块缓存机制影响不会热替换，**必须重启 Desktop Tools 软件后方可生效**。

## 运行约束与安全限制

- **作者受信原则**：插件代码在宿主页面（WebView）内直接执行，与宿主共享执行环境，不包含独立进程、iframe 或沙箱隔离。请仅安装受信作者提供的插件。
- **无沙箱**：插件具有页内 JS 运行权限，但宿主不提供外部恶意代码防护沙箱。
- **CSP 策略**：
  - 宿主严格执行内容安全策略 `script-src 'self'`，**严禁使用 `eval`、`new Function` 或内联脚本 `<script>`**。
  - 宿主执行 `style-src 'self'`（未放开 `unsafe-inline`），**内联 `<style>` 标签与 DOM 元素的内联 `style="..."` 属性均会被 CSP 拦截**。插件样式只能来自独立 `.css` 静态资产或通过 JS CSSOM 属性赋值操作。
- **静态资产路由限制**：宿主本地协议对插件目录提供 `.js`、`.css` 与 `.woff2`/`.woff`/`.ttf`/`.otf` 字体文件的路由，其他类型资源不支持通过 `/plugins/` 协议直接加载（`img-src` 允许 `data:` 图片，但字体 data URL 不可依赖；字体走 `theme.json` 的 `fonts` 声明）。
- **声明宿主能力**：插件在清单中用 `required_capabilities` 声明宿主能力，可用值为 `read-host-time`、`read-current-media`、`probe-service-status`、`loopback-channel`，多个用逗号分隔（未知或重复能力让清单不注册，见[开发指南](./docs/开发指南.md)）；运行时只能按实例调用已声明的能力，插件无法调用未声明的能力。需要读本机 HTTP 数据源时用 `loopback-channel`：宿主只绑 `127.0.0.1`、只收发原始 HTTP、凭据由宿主注入校验，数据解析归插件。

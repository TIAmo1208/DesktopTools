# 夜之城主题说明

本文件只记录「主题-夜之城」专属的当前事实（数据、装饰边界、与令牌的关系、已知差异）。通用契约见 [主题变量契约](../../docs/design/主题变量契约.md)，界面外观规则见 [视觉规范](../../docs/design/视觉规范.md)。

## 形态

纯数据主题：只有 `manifest.ini` 与 `theme.json`，没有入口脚本、没有 `theme.css`。配色看 `uiTokens`（界面 13 项）、`ui` 的 `fence.color.*`/`menu.color.*`（浅/深对象）与 `notification`；外观写 `appearance`。

## 外观配置（`theme.json` 当前值）

- `accentColor: #00c2d9`（界面强调与焦点）、`desktopAccentColor: #fce300`（NC 黄）、`cornerRadius: 0`（结构面直角）、`fontFamily: Microsoft YaHei UI`、`fontSize: 13`。
- `boot.durationMs: 2600`。
- 颜色分工：NC 黄只做主命令填充与桌面焦点；霓虹青只做焦点与装饰描边，不做按钮填充；`#ffb300` 只用于原生 Toast 的警告图标。
- 界面、围栏、菜单、消息四组深浅色各自给值，互相不借用。

## 装饰参数（`ui` 的 `decoration.*`）

| 类别 | 取值 | 意图 |
| --- | --- | --- |
| `texture` | `kind: scanlines`、`color: #000000`、`opacity: 20`、`spacing: 3` | CRT 扫描线（原全屏叠加收敛为围栏表面纹理） |
| `overlay` | `kind: scanlines`、`color: #00f0ff`、`opacity: 5` | 全屏青色网格叠层（扫描线式，画在全部内容之上） |
| `light` | `hoverGlow: #00f0ff`、`intensity: 45` | 冷光（原生画在焦点表面外圈两层） |
| `bevel` | `style: bevel`、`size: 6` | 界面交互控件（文字命令/输入/下拉/文本域整档 `6px`，图标与色块等紧凑控件半档 `3px`，开关轨道与滑块 3/8 档 `2.25px`）左上、右下 45° 切角；分段选项与菜单命令保留小圆角不切角；格子外壳、结构面与围栏始终圆角（原脚本数值项合并为数据值） |
| `typography` | `tabularNumbers: true`、`titleLetterSpacing: 2` | 等宽数字与标题字距 |

装饰只影响绘制，不改变布局与命中；越界或非法值会让整份主题注册失败。

## 原脚本六档开关的映射

| 原开关 | 数据落点 | 原生呈现 |
| --- | --- | --- |
| `scan`（CRT 扫描线） | `texture` + `overlay` | 围栏表面扫描线 + 全屏扫描线叠层 |
| `brandScan`（设置标题扫描） | 无对应数据 | 移除：设置窗仍是 WebView，已无主题样式表 |
| `tileScan`（时钟格子扫描） | 无对应数据 | 移除：原脚本附带的时钟格子已删 |
| `bevel`（45° 切角） | `bevel` | 界面交互控件（文字命令/输入/下拉/文本域整档，图标与色块等紧凑控件半档，开关轨道与滑块 3/8 档）左上、右下切角；分段选项与菜单命令保留小圆角不切角；围栏与原生外壳保持圆角 |
| `glow`（悬停冷光） | `light` | 焦点表面外圈两层冷光 |
| `mono`（等宽数字） | `typography.tabularNumbers` | 时钟读数使用等宽数字 |

## 与令牌的关系

- 围栏与菜单颜色、原生 Toast 用 `notification` 段（`surface #0d1322`、`border #1f2c47`、等宽/字重等与 `theme.json` 一致）。
- 焦点边框取桌面强调色（NC 黄），由宿主从 `--desktop-accent` 派生，不在主题里重复声明。

## 已知差异（相对原样式表与脚本版本）

- 原 `theme.css` 的全屏 `#root::after` 叠层、品牌盒与时钟盒循环亮带、按钮切角、设置界面专属规则已随样式表与脚本删除。
- 原入口脚本附带的**夜之城时钟格子**（`creatable`，NC-TIME 读出与十六进制数据流）随脚本删除，主题不再能创建该类格子；桌面上已有的该类实例会变为不可用，需要用户手动移除或改用内置时间格子。
- 扫描线只作用于围栏表面；`overlay` 按扫描线在全部内容之上绘制；`bevel` 只作用于 WebView 交互控件，围栏与原生外壳保持圆角；`light` 跟随焦点表面（原生桌面没有要发光的悬停按钮）；等宽数字用于时钟读数。
- 原设置窗仍是 WebView，标题品牌盒的循环扫描带随样式表删除，不再呈现。
- 投影/模糊未声明；循环亮带动画不再存在（`motion` 未声明）。

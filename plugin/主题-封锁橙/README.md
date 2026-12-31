# 封锁橙主题说明

本文件只记录「主题-封锁橙」专属的当前事实（数据、装饰边界、与令牌的关系、已知差异）。通用契约见 [主题变量契约](../../docs/design/主题变量契约.md)，界面外观规则见 [视觉规范](../../docs/design/视觉规范.md)。

## 视觉预览

![封锁橙交互控件切角方案预览：文字命令与输入框 8px 切角，紧凑控件 4px，开关轨道与滑块 3px，分段控件与菜单命令不切角](./bevel-scheme-preview.png)

## 形态

纯数据主题：只有 `manifest.ini` 与 `theme.json`，没有入口脚本、没有 `theme.css`。配色看 `uiTokens`（界面 13 项）、`ui` 的 `fence.color.*`（围栏）、`menu.color.*`（自绘菜单）与 `notification`（原生 Toast）；外观四项写 `appearance`。

## 外观配置（`theme.json` 当前值）

- `accentColor: #ff7f00`（界面强调与焦点）、`desktopAccentColor: #ffb03a`（桌面层琥珀焦点）、`cornerRadius: 4`、`fontFamily: Microsoft YaHei UI`、`fontSize: 13`。
- 未声明 `boot.durationMs`，启动覆盖层沿用内置 `900ms`。
- 界面：浅色暖纸（`background #e6e2db`、`surface #fcfbf8`、`action #b25100` 白字达标）、深色冷墨（`background #0d0e10`、`surface #1b1c20`、`action #ff7f00`）。

## 装饰参数（`ui` 的 `decoration.*`）

| 类别 | 取值 | 意图 |
| --- | --- | --- |
| `bevel` | `style: bevel`、`size: 8` | 界面交互控件左上、右下 45° 单轴切角，按控件尺度三档：文字命令与输入/下拉/文本域 `8px`，图标按钮、色块、取色器、窗口按钮等紧凑控件 `4px`，开关轨道与滑块 `3px`；设置行直角，分段控件与菜单命令不切角（保持 `2px` 小圆角）。**格子外壳、结构面与围栏始终圆角，不切角** |
| `focus` | `style: top`、`durationMs: 500` | 行顶 `2 DIP` 焦点条：桌面项、围栏成员、自绘菜单高亮行（一级/二级各自计时）、门户与收集箱行，`500ms` 从左展开、`300ms` 渐显，桌面项与围栏成员的悬停和选中都播；设置导航的悬停、键盘焦点与当前页用行顶 `2px` 橙条（`500ms` 从左展开、`300ms` 渐显，当前页切换时收回重播）；分段控件轨道 `2px` 小圆角、选中项用行顶 `2px` 橙条；四角短 L 角标加 `0.5px` 橙框只用于 Tab 聚焦的开关；关闭动效直接整条/落位 |
| `ticks` | `style: corners` | 围栏/外壳与自绘菜单四角刻线（`18 × 1 DIP`、内缩 `6`） |
| `selection` | `style: wash` | 选中/悬停中性墨色提亮 + `1px` 发丝边（桌面项 8/12/16%、列表行 6/10/14%、设置入口行正文色 `5%`），橙色只留给焦点标记（行顶条、设置导航的行顶橙条、Tab 聚焦开关的四角 L 角标与 `0.5px` 橙框） |
| `material` | `style: plate` | 外壳 `1 DIP` 内高光/内暗边，未声明投影时按深浅回落内置投影 |
| `typography` | `tabularNumbers: true`、`titleLetterSpacing: 1` | 等宽数字与标题字距（WebView 设置页生效；原生时钟与消息时间本就等宽数字） |
| `shadow` | `color: #00000066`、`blur: 26` | 单层投影语言（垂直偏移由全局键 `official.card.shadow.offsetY` 声明为 `10`） |

装饰只影响绘制，不改变布局与命中；越界或非法值会让整份主题注册失败。

## 与令牌的关系

- 琥珀橙只做界面强调、主命令填充与焦点；围栏焦点边框取桌面强调色（契约规则）。
- 状态色：就绪 `#e0a23a`（浅色 `#8a5600`）、通过 `#7dbb42`（浅色 `#3f6b12`）、错误 `#ff3000`（浅色 `#b32400`）。
- 原生 Toast 用 `notification` 段：`surface #16171b`、`border #3a3c42`、`weight medium`、`cornerStyle bevel`、`cornerSize 10`（左上/右下 10 DIP 切角）。

## 已知差异（相对原样式表版本）

- 四角刻线、行顶 `2px` 焦点条、中性选中/悬停、内高光/内暗边、交互控件三档 45° 切角（分段控件不切角）与设置页专属几何/焦点语言已由数据驱动恢复（原生侧由 `decoration.focus/ticks/selection/material` 驱动，WebView 侧由宿主固定规则 [themeDecoration.css](../../src/styles/themeDecoration.css) 按投影属性切换）。
- 投影在原生是按（圆角、模糊半径、主题色）预生成高斯模糊位图的九宫格切片近似，不是浏览器 `box-shadow` 的逐帧高斯；深浅都使用主题声明的 `#00000066`、模糊 `26`（`decoration.shadow` 不分深浅）。`material.style=plate` 下垂直偏移深色 `10`、浅色 `8`（此时 `official.card.shadow.offsetY` 不参与投影偏移）；只有主题未声明 `decoration.shadow` 时，才按深浅回落内置投影：深色 `#00000066`/模糊 `26`/偏移 `10`，浅色 `#1c1a161f`/模糊 `22`/偏移 `8`。
- 自绘菜单高亮行也逐帧展开：一级、二级各自记录高亮起点，由常驻泵只重画菜单弹层（不触发桌面整屏重绘），无高亮不画条，关闭动效或减少动效时首帧即整条；桌面项、围栏成员（悬停与选中）及门户与收集箱行同样逐帧重绘展开。
- 浮岛空态信号环取界面焦点色，先 `240ms` 画环，再以 `2.4s` 周期呼吸（描边不透明度 `70%`–`100%`）并叠加 `28 × 28 DIP` 同色柔和外发光；关闭界面动效或减少动效时静止为整环、无光晕，重新开启动效时若仍为空态则从峰值 `100%` 恢复呼吸，不重新画环。
- 原生标题应用 `titleWeight`，但原生文本指令没有字距字段，`titleLetterSpacing` 只作用于设置页标题；`tabularNumbers` 在设置页全页生效，原生时钟与消息时间本来就是等宽数字。
- 参考皮肤的等高线、扫光与 HUD 读数本主题未声明，不呈现；木纹/纸质纹理、扫描线与全屏叠层本主题未声明，不呈现。

use super::*;
use std::time::{Duration, Instant};

/// 菜单样式：数值取自 `docs/design/视觉规范.md` 与旧基线 `DesktopTileMenu.css`
/// （菜单宽 232、圆角 6、行高 28、内距 4、勾选/图标列 16、列后间距 8、正文 13）。
#[derive(Clone, Copy, Debug)]
pub struct MenuStyle
{
    pub width: f32,
    pub radius: f32,
    pub padding: f32,
    pub item_height: f32,
    pub font_size: f32,
    pub icon_size: f32,
    /// 行左内距（旧基线 `padding-left` 的 9 DIP）。
    pub icon_inset: f32,
    /// 勾选/图标列右边界到行左边的距离 = 左内距 + 图标宽（旧基线 9 + 16 = 25）。
    pub icon_column: f32,
    /// 图标列与文字之间的间距（旧基线 8 DIP）。
    pub icon_gap: f32,
    pub separator_height: f32,
    /// 分组标题行高：旧基线 `.desktop-tile-menu__heading` 的 18 行高 + 4×2 内距。
    pub heading_height: f32,
}

impl Default for MenuStyle
{
    fn default() -> Self { Self { width: 232.0, radius: 6.0, padding: 4.0, item_height: 28.0, font_size: 13.0, icon_size: 16.0, icon_inset: 9.0, icon_column: 25.0, icon_gap: 8.0, separator_height: 9.0, heading_height: 26.0 } }
}

/// 一个菜单条目：项或分组分隔线。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEntry
{
    Item
    {
        id: String,
        label: String,
        enabled: bool,
        danger: bool,
        /// 勾选状态：旧基线的勾选列（`None` 不画标记，`Some` 画 ● 或 ✓）。
        checked: Option<bool>,
        /// 单选标记：旧基线单选画 ●、复选画 ✓。
        radio: bool,
        /// 二级菜单条目：`Some` 时父项右侧画箭头，悬停/点击/右方向键展开（旧基线 `children`）。
        children: Option<Vec<MenuEntry>>,
    },
    /// 分组标题：只作说明，不可点、不进键盘导航（旧基线 `heading: true`）。
    Heading(String),
    Separator,
}

impl MenuEntry
{
    /// 便捷构造：可点击项。
    pub fn item(id: &str, label: &str) -> Self { Self::Item { id: id.to_string(), label: label.to_string(), enabled: true, danger: false, checked: None, radio: false, children: None } }

    /// 便捷构造：危险项（使用 `--color-error`）。
    pub fn danger(id: &str, label: &str) -> Self { Self::Item { id: id.to_string(), label: label.to_string(), enabled: true, danger: true, checked: None, radio: false, children: None } }

    /// 便捷构造：带勾选状态的复选项（旧基线用同一列画 ✓）。
    pub fn checked(id: &str, label: &str, checked: bool) -> Self { Self::Item { id: id.to_string(), label: label.to_string(), enabled: true, danger: false, checked: Some(checked), radio: false, children: None } }

    /// 便捷构造：带勾选状态的单选项（旧基线画 ●）。
    pub fn radio(id: &str, label: &str, checked: bool) -> Self { Self::Item { id: id.to_string(), label: label.to_string(), enabled: true, danger: false, checked: Some(checked), radio: true, children: None } }

    /// 便捷构造：不可交互的分组标题。
    pub fn heading(label: &str) -> Self { Self::Heading(label.to_string()) }

    /// 便捷构造：展开二级菜单的父项（旧基线 `children`）。
    pub fn submenu(id: &str, label: &str, children: Vec<MenuEntry>) -> Self { Self::Item { id: id.to_string(), label: label.to_string(), enabled: true, danger: false, checked: None, radio: false, children: Some(children) } }

    /// 该条目的二级菜单内容；普通项与分隔线给 `None`。
    pub fn children(&self) -> Option<&[MenuEntry]>
    {
        match self
        {
            MenuEntry::Item { children: Some(children), .. } => Some(children.as_slice()),
            _ => None,
        }
    }
}

/// 一行（项或分隔线）在菜单内的相对矩形（菜单局部 DIP）。
#[derive(Clone, Debug, PartialEq)]
pub struct MenuRow
{
    /// 条目下标。
    pub index: usize,
    /// 相对菜单左上角的矩形。
    pub rect: Rect,
}

/// 菜单布局结果。
#[derive(Clone, Debug, PartialEq)]
pub struct MenuLayout
{
    /// 菜单在屏幕上的矩形（工作区局部 DIP，含窗口原点）。
    pub rect: Rect,
    /// 每行相对菜单的矩形。
    pub rows: Vec<MenuRow>,
    /// 是否向左展开（右侧空间不足）。
    pub flipped_x: bool,
    /// 是否向上展开（底部空间不足）。
    pub flipped_y: bool,
    /// 是否被整体推回工作区。
    pub pushed: bool,
    /// 因为工作区放不下而没有绘制的行数（这些行不参与命中与键盘候选）。
    pub hidden_rows: usize,
}

/// 一行的实际高度。
fn row_height(entry: &MenuEntry, style: &MenuStyle) -> f32
{
    match entry
    {
        MenuEntry::Item { .. } => style.item_height,
        MenuEntry::Heading(_) => style.heading_height,
        MenuEntry::Separator => style.separator_height,
    }
}

/// 计算菜单尺寸与位置。
///
/// 锚点就是打开菜单的那一点（旧基线的 `{left: clientX, top: clientY}`）：菜单左上角贴锚点向右下展开，
/// 放不下时整体推回工作区——右侧不够就向左推到右边缘对齐工作区，底部不够就向上推。
/// （不再从锚点矩形的右边 + 2 DIP 展开：那会把菜单画到指针右边 122 DIP，用户看到的就是「不跟鼠标」。）
///
/// 工作区容不下「内距 ×2 + 至少一行」或宽度小于「勾选列 + 文字区 + 内距 ×2」时**拒绝**，
/// 不做负数起点的硬算。高度被工作区截断时，超出的行不绘制、也不进入命中与键盘候选。
pub fn layout(anchor: (f32, f32), entries: &[MenuEntry], style: &MenuStyle, work: Rect) -> std::result::Result<MenuLayout, String>
{
    // 最小可用宽度：勾选列 + 列后间距 + 内距×2 + 至少 80 DIP 文字区；最小高度：内距×2 + 一行。
    let minimum_width = style.icon_column + style.icon_gap + style.padding * 2.0 + 80.0;
    let minimum_height = style.padding * 2.0 + style.item_height;
    if work.width < minimum_width || work.height < minimum_height
    {
        return Err(format!("工作区 {}x{} DIP 太小，放不下一个菜单（至少需要 {minimum_width:.0}x{minimum_height:.0}）", work.width, work.height));
    }
    let width = style.width.min(work.width);
    let full_height: f32 = entries.iter().map(|entry| row_height(entry, style)).sum::<f32>() + style.padding * 2.0;
    let height = full_height.min(work.height);
    // 贴锚点向右下展开，再整体推回工作区（旧基线：右侧/底部不足只做整窗收敛，不改窗口内部布局）。
    let mut x = anchor.0;
    let mut y = anchor.1;
    if x + width > work.right()
    {
        x = work.right() - width;
    }
    if y + height > work.bottom()
    {
        y = work.bottom() - height;
    }
    let unclamped = (x, y);
    x = x.max(work.x).min(work.right() - width);
    y = y.max(work.y).min(work.bottom() - height);
    let pushed = (x, y) != unclamped;
    // 被推回工作区后菜单已经跑到锚点左边/上边：仍记录成「向左/向上展开」，供诊断与主题装饰判断方向。
    let flipped_x = x < anchor.0;
    let flipped_y = y < anchor.1;
    let rect = Rect::new(x, y, width, height);
    // 只排能完整放进菜单高度的行；被截断的行记在 hidden_rows，永不参与命中与键盘候选。
    let available = (height - style.padding * 2.0).max(0.0);
    let mut rows = Vec::new();
    let mut hidden_rows = 0usize;
    let mut cursor = style.padding;
    for (index, entry) in entries.iter().enumerate()
    {
        let item_height = row_height(entry, style);
        if cursor + item_height > style.padding + available
        {
            hidden_rows += 1;
            continue;
        }
        rows.push(MenuRow { index, rect: Rect::new(style.padding, cursor, (width - style.padding * 2.0).max(0.0), item_height) });
        cursor += item_height;
    }
    Ok(MenuLayout { rect, rows, flipped_x, flipped_y, pushed, hidden_rows })
}

/// 二级菜单布局：贴在父项右侧（与一级菜单重叠 1 DIP），右侧放不下翻到左侧；
/// 顶部对齐父项并被工作区夹住（旧基线 `DesktopTileMenu` 的 childPosition 规则）。
pub fn child_layout(parent: Rect, row: &MenuRow, entries: &[MenuEntry], style: &MenuStyle, work: Rect) -> std::result::Result<MenuLayout, String>
{
    let minimum_width = style.icon_column + style.icon_gap + style.padding * 2.0 + 80.0;
    let minimum_height = style.padding * 2.0 + style.item_height;
    if work.width < minimum_width || work.height < minimum_height
    {
        return Err(format!("工作区 {}x{} DIP 太小，放不下二级菜单（至少需要 {minimum_width:.0}x{minimum_height:.0}）", work.width, work.height));
    }
    let width = style.width.min(work.width);
    let height = (entries.iter().map(|entry| row_height(entry, style)).sum::<f32>() + style.padding * 2.0).min(work.height);
    // 右侧贴一级菜单外沿（重叠 1 DIP 避免两窗之间留缝）；放不下就翻到一级菜单左侧。
    let right = parent.right() - 1.0;
    let x = if right + width <= work.right() { right } else { parent.x - width + 1.0 };
    // 顶部对齐父项行，再夹在工作区内（旧基线 Math.min(parent.top, innerHeight - height)）。
    let y = (parent.y + row.rect.y).clamp(work.y, (work.bottom() - height).max(work.y));
    layout((x, y), entries, style, work)
}

/// 菜单交互事件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEvent
{
    /// 高亮变化（旧下标 → 新下标）。
    Highlight(Option<usize>, usize),
    /// 触发某一项。
    Activated(String),
    /// 展开某一父项的二级菜单（旧基线方向键右键）。
    OpenChild(usize),
    /// 关闭（原因）。
    Closed(&'static str),
}

/// 菜单状态机：高亮、按键、鼠标、关闭。
#[derive(Clone, Debug)]
pub struct MenuState
{
    pub entries: Vec<MenuEntry>,
    pub layout: MenuLayout,
    highlight: Option<usize>,
    /// 当前高亮行行顶焦点条的起点：高亮出现/切换时重置，未高亮时为 `None`。
    highlight_since: Option<Instant>,
    /// 当前展开二级菜单的父项下标；`None` 表示没有级联。
    expanded: Option<usize>,
}

impl MenuState
{
    /// 打开菜单：`anchor` 是触发菜单的指针位置（工作区 DIP）。
    ///
    /// 指针打开的菜单**不高亮任何行**（旧基线：指针打开不画选中框，只有悬停/键盘移动才出现高亮），
    /// 因此刚弹出时第一行不会再呈现成被选中。
    pub fn open(entries: Vec<MenuEntry>, anchor: (f32, f32), style: &MenuStyle, work: Rect) -> std::result::Result<Self, String>
    {
        let layout = layout(anchor, &entries, style, work)?;
        Ok(Self { entries, layout, highlight: None, highlight_since: None, expanded: None })
    }

    /// 用已算好的布局打开菜单：二级菜单位置由 `child_layout` 决定，不重新贴锚点。
    pub fn from_layout(entries: Vec<MenuEntry>, layout: MenuLayout) -> Self { Self { entries, layout, highlight: None, highlight_since: None, expanded: None } }

    /// 当前展开二级菜单的父项下标。
    pub fn expanded(&self) -> Option<usize> { self.expanded }

    /// 设置/清除展开的父项（父项底色与箭头状态随之重画）。
    pub fn set_expanded(&mut self, index: Option<usize>) { self.expanded = index; }

    /// 展开父项对应的二级条目。
    pub fn child_entries(&self) -> Option<&[MenuEntry]> { self.entries.get(self.expanded?)?.children() }

    /// 某条目的行矩形（二级菜单贴父项定位用）。
    pub fn row_of(&self, index: usize) -> Option<MenuRow> { self.layout.rows.iter().find(|row| row.index == index).cloned() }

    /// 当前高亮项。
    pub fn highlight(&self) -> Option<usize> { self.highlight }

    /// 当前高亮行焦点条的起点；未高亮时为 `None`（单测用它注入时刻验证展开进度）。
    pub fn highlight_since(&self) -> Option<Instant> { self.highlight_since }

    /// 清除高亮并同步清掉焦点条起点，同一项再次高亮会重新展开。
    pub fn clear_highlight(&mut self)
    {
        self.highlight = None;
        self.highlight_since = None;
    }

    /// 当前高亮行焦点条还没播完时的剩余时长（含 32ms 收尾余量）；无高亮、关闭动效或已播完返回 `None`。
    ///
    /// 常驻泵用它判断是否需要继续逐帧重画菜单弹层，并把空闲等待收紧到一帧。
    pub fn focus_bar_wait(&self, now: Instant, animate: bool, duration_ms: f32) -> Option<Duration>
    {
        let since = self.highlight_since?;
        if !animate || duration_ms <= 0.
        {
            return None;
        }
        let total = Duration::from_secs_f32(duration_ms.max(1.) / 1000.) + Duration::from_millis(32);
        total.checked_sub(now.saturating_duration_since(since)).filter(|remaining| !remaining.is_zero())
    }

    /// 当前高亮项的 id。
    pub fn highlighted_id(&self) -> Option<&str>
    {
        match self.highlight.map(|index| &self.entries[index])
        {
            Some(MenuEntry::Item { id, .. }) => Some(id.as_str()),
            _ => None,
        }
    }

    /// 可聚焦项下标（跳过禁用项与分隔线）。
    fn focusable(&self) -> Vec<usize>
    {
        // 只含**实际绘制出来**的行：工作区装不下的行既不可见，也不能被键盘选中。
        self.layout.rows.iter().map(|row| row.index).filter(|index| matches!(self.entries[*index], MenuEntry::Item { enabled: true, .. })).collect()
    }

    /// 方向键/确认/取消。返回产生的事件（`None` 表示状态没变）。
    pub fn key(&mut self, virtual_key: u16) -> Option<MenuEvent>
    {
        let focusable = self.focusable();
        if focusable.is_empty()
        {
            return None;
        }
        match virtual_key
        {
            0x26 | 0x28 =>
            {
                let position = self.highlight.and_then(|index| focusable.iter().position(|value| *value == index));
                let next = match (virtual_key, position)
                {
                    (0x26, Some(0)) => focusable.len() - 1, // VK_UP 首项回绕到末项。
                    (0x26, Some(value)) => value - 1,
                    (0x26, None) => focusable.len() - 1,
                    (_, Some(value)) => (value + 1) % focusable.len(),
                    (_, None) => 0,
                };
                let before = self.highlight;
                self.highlight = Some(focusable[next]);
                if before != self.highlight
                {
                    self.highlight_since = Some(Instant::now());
                }
                Some(MenuEvent::Highlight(before, focusable[next]))
            }
            0x0D =>
            {
                // Enter：父项先展开二级（旧基线选中父项等同点击展开），普通项才触发命令。
                let index = self.highlight?;
                match &self.entries[index]
                {
                    MenuEntry::Item { enabled: true, children: Some(_), .. } => Some(MenuEvent::OpenChild(index)),
                    MenuEntry::Item { id, enabled: true, .. } => Some(MenuEvent::Activated(id.clone())),
                    _ => None,
                }
            }
            0x27 =>
            {
                // VK_RIGHT：高亮项是父项时展开二级（旧基线方向键右开子菜单，二级不再嵌套）。
                let index = self.highlight?;
                match &self.entries[index]
                {
                    MenuEntry::Item { enabled: true, children: Some(_), .. } => Some(MenuEvent::OpenChild(index)),
                    _ => None,
                }
            }
            0x1B => Some(MenuEvent::Closed("Escape")),
            _ => None,
        }
    }

    /// 鼠标悬停：传入菜单局部 DIP 坐标。
    pub fn hover(&mut self, x: f32, y: f32) -> Option<MenuEvent>
    {
        let index = self.row_at(x, y)?;
        if !matches!(self.entries[index], MenuEntry::Item { enabled: true, .. })
        {
            return None;
        }
        if self.highlight == Some(index)
        {
            return None;
        }
        let before = self.highlight;
        self.highlight = Some(index);
        self.highlight_since = Some(Instant::now());
        Some(MenuEvent::Highlight(before, index))
    }

    /// 鼠标点击：命中有项返回触发事件；点在菜单内空白处返回 `None`；点在菜单外由调用方关闭。
    pub fn click(&mut self, x: f32, y: f32) -> Option<MenuEvent>
    {
        let index = self.row_at(x, y)?;
        match &self.entries[index]
        {
            MenuEntry::Item { id, enabled: true, .. } => Some(MenuEvent::Activated(id.clone())),
            _ => None,
        }
    }

    /// 点命中哪一行（菜单局部 DIP）。
    pub fn row_at(&self, x: f32, y: f32) -> Option<usize> { self.layout.rows.iter().find(|row| row.rect.contains(x, y)).map(|row| row.index) }

    /// 菜单在工作区里的原点与尺寸（绘制列表是局部坐标，调用方按它平移与换算命中）。
    pub fn rect(&self) -> Rect { self.layout.rect }

    /// 菜单局部点是否在菜单内。
    pub fn contains(&self, x: f32, y: f32) -> bool { x >= 0.0 && y >= 0.0 && x < self.layout.rect.width && y < self.layout.rect.height }

    /// 生成绘制列表（菜单局部坐标）。
    pub fn draw(&self, style: &MenuStyle, colors: &crate::native_ui::render::theme::MenuColors) -> DrawList { self.draw_with_params(style, colors, &crate::native_ui::render::ui_params::UiParams::baseline()) }

    /// 带场景参数快照的绘制：行字号与窗口圆角按键取值，行高与命中仍按菜单布局。
    pub fn draw_with_params(&self, style: &MenuStyle, colors: &crate::native_ui::render::theme::MenuColors, params: &crate::native_ui::render::ui_params::UiParams) -> DrawList { self.draw_with_params_at(style, colors, params, Instant::now()) }

    /// 带注入时刻的绘制：行顶焦点条按高亮起点计算展开进度；单测用它验证进度，不依赖真实等待。
    pub fn draw_with_params_at(&self, style: &MenuStyle, colors: &crate::native_ui::render::theme::MenuColors, params: &crate::native_ui::render::ui_params::UiParams, now: Instant) -> DrawList
    {
        let font_size = params.len("menu.row.fontSize", style.font_size, 6., 32.);
        let radius = params.len("menu.window.radius", style.radius, 0., 16.);
        let mut list = DrawList::new();
        let theme = colors;
        // 高亮行的行顶焦点条进度：起点由 hover/方向键写入，展开由常驻泵逐帧重画推进；关闭动效直接整条。
        let bar_progress = self.highlight.filter(|index| matches!(self.entries.get(*index), Some(MenuEntry::Item { enabled: true, .. }))).and_then(|_| self.highlight_since).map(|since| crate::native_ui::render::focus_bar::bar_progress_at(since, now, theme.animate, theme.focus_duration_ms));
        let surface = theme.surface;
        let border = theme.border;
        let text = theme.text;
        let muted = theme.muted;
        let danger = theme.danger;
        let accent = theme.accent;
        let hover = theme.hover;
        let rect = Rect::new(0.0, 0.0, self.layout.rect.width, self.layout.rect.height);
        list.push(DrawCommand::FillRoundRect { rect, radius: radius, color: surface });
        list.push(DrawCommand::StrokeRoundRect { rect: Rect::new(0.5, 0.5, rect.width - 1.0, rect.height - 1.0), radius: (radius - 0.5).max(0.0), width: 1.0, color: border });
        // 四角刻线（decoration.ticks=corners）：中性灰发丝，内缩 6、每角横竖各 18×1。
        if theme.corner_ticks && rect.width > 14.0 && rect.height > 14.0
        {
            let (left, right, top, bottom) = (rect.x + 6.0, rect.right() - 6.0, rect.y + 6.0, rect.bottom() - 6.0);
            let long = 18f32.min(right - left).min(bottom - top);
            for tick in [Rect::new(left, top, long, 1.0), Rect::new(left, top, 1.0, long), Rect::new(right - long, top, long, 1.0), Rect::new(right - 1.0, top, 1.0, long), Rect::new(left, bottom - 1.0, long, 1.0), Rect::new(left, bottom - long, 1.0, long), Rect::new(right - long, bottom - 1.0, long, 1.0), Rect::new(right - 1.0, bottom - long, 1.0, long)]
            {
                list.push(DrawCommand::FillRoundRect { rect: tick, radius: 0.0, color: border });
            }
        }
        for row in &self.layout.rows
        {
            match &self.entries[row.index]
            {
                MenuEntry::Separator =>
                {
                    let y = row.rect.y + row.rect.height / 2.0;
                    // 旧基线分隔线：撑满内容宽、1 DIP、上下各 4 DIP 间距（行高 9 已含间距）。
                    list.push(DrawCommand::FillRoundRect { rect: Rect::new(row.rect.x, y, row.rect.width, 1.0), radius: 0.0, color: border });
                }
                MenuEntry::Heading(label) =>
                {
                    // 分组标题：旧基线 `padding: 4px 9px; opacity: .7`，只作说明。
                    list.push(DrawCommand::Text { rect: Rect::new(row.rect.x + style.icon_inset, row.rect.y + (row.rect.height - font_size * 1.5).max(0.0) / 2.0, (row.rect.width - style.icon_inset * 2.0).max(0.0), font_size * 1.5), text: label.clone(), size: font_size, weight: 400, color: text.with_alpha(0.7), align: TextAlign::Start, max_lines: 1 });
                }
                MenuEntry::Item { label, enabled, danger: is_danger, checked, radio, children, .. } =>
                {
                    // 展开中的父项与悬停项同样上底色（旧基线 `data-expanded="true"` 用菜单悬停色）。
                    let highlighted = self.highlight == Some(row.index) || self.expanded == Some(row.index);
                    if highlighted && *enabled
                    {
                        // 悬停/选中：主题声明的 `--menu-hover` 优先，缺省用强调色 18% 底（主题变量契约）。
                        let wash = hover.unwrap_or(accent.with_alpha(0.18));
                        // 行底色圆角 2 DIP：旧基线 `DesktopTileMenu.css` 的按钮圆角。
                        list.push(DrawCommand::FillRoundRect { rect: row.rect, radius: 2.0, color: wash });
                        // 行顶 2px 焦点条（decoration.focus=top）：只有当前高亮行按进度从左展开，展开中的父项只保留底色。
                        if theme.focus_top
                            && self.highlight == Some(row.index)
                            && let Some(progress) = bar_progress
                            && let Some(bar) = crate::native_ui::render::focus_bar::bar_command(row.rect, theme.focus, progress)
                        {
                            list.push(bar);
                        }
                    }
                    let color = match (*enabled, *is_danger)
                    {
                        (false, _) => muted,
                        (true, true) => danger,
                        (true, false) => text,
                    };
                    // 勾选/图标列：旧基线只在这里画 ●/✓（单选 ●、复选 ✓），没有勾选就不画图标（不画占位方框）。
                    if *checked == Some(true)
                    {
                        list.push(DrawCommand::Text { rect: Rect::new(row.rect.x + style.icon_inset, row.rect.y + (style.item_height - style.icon_size) / 2.0, style.icon_size, style.icon_size), text: if *radio { "●".to_string() } else { "✓".to_string() }, size: font_size, weight: 400, color, align: TextAlign::Center, max_lines: 1 });
                    }
                    // 文字起点 = 行左 + 勾选列 + 列后间距（旧基线 padding-left 33 = 9 + 16 + 8）；
                    // 有二级菜单时右侧留出箭头位（旧基线 padding-right 28）。
                    let label_x = row.rect.x + style.icon_column + style.icon_gap;
                    let right_pad = if children.is_some() { 28.0 } else { 8.0 };
                    list.push(DrawCommand::Text { rect: Rect::new(label_x, row.rect.y + (style.item_height - font_size * 1.5).max(0.0) / 2.0, (row.rect.width - style.icon_column - style.icon_gap - right_pad).max(0.0), style.item_height), text: label.clone(), size: font_size, weight: 400, color, align: TextAlign::Start, max_lines: 1 });
                    if children.is_some()
                    {
                        // 二级菜单箭头：旧基线是 16 DIP chevron-right；这里用同一字形（天气/面包屑同款）近似。
                        list.push(DrawCommand::Text { rect: Rect::new(row.rect.right() - style.icon_inset - style.icon_size, row.rect.y + (style.item_height - style.icon_size) / 2.0, style.icon_size, style.icon_size), text: "›".to_string(), size: font_size, weight: 400, color, align: TextAlign::Center, max_lines: 1 });
                    }
                }
            }
        }
        list
    }
}

/// 菜单（屏幕坐标，物理像素）是否包含某个屏幕点：左闭右开，与命中矩形同一口径。
pub fn menu_contains_screen_point(menu: RECT, x: i32, y: i32) -> bool { x >= menu.left && x < menu.right && y >= menu.top && y < menu.bottom }

/// owner 客户区点 → 屏幕点（纯函数，便于用非零原点做回归）。
pub fn client_to_screen_point(owner_origin: (i32, i32), client: (i32, i32)) -> (i32, i32) { (owner_origin.0 + client.0, owner_origin.1 + client.1) }

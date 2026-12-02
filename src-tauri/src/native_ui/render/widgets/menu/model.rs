use super::*;

/// 菜单样式：数值全部取自 `docs/design/视觉规范.md`（菜单宽 232、圆角 6、行高 28、内距 4、图标 16、正文 13）。
#[derive(Clone, Copy, Debug)]
pub struct MenuStyle
{
    pub width: f32,
    pub radius: f32,
    pub padding: f32,
    pub item_height: f32,
    pub font_size: f32,
    pub icon_size: f32,
    pub icon_column: f32,
    pub separator_height: f32,
}

impl Default for MenuStyle
{
    fn default() -> Self
    {
        Self { width: 232.0, radius: 6.0, padding: 4.0, item_height: 28.0, font_size: 13.0, icon_size: 16.0, icon_column: 24.0, separator_height: 9.0 }
    }
}

/// 一个菜单条目：项或分组分隔线。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEntry
{
    Item { id: String, label: String, enabled: bool, danger: bool },
    Separator,
}

impl MenuEntry
{
    /// 便捷构造：可点击项。
    pub fn item(id: &str, label: &str) -> Self
    {
        Self::Item { id: id.to_string(), label: label.to_string(), enabled: true, danger: false }
    }

    /// 便捷构造：危险项（使用 `--color-error`）。
    pub fn danger(id: &str, label: &str) -> Self
    {
        Self::Item { id: id.to_string(), label: label.to_string(), enabled: true, danger: true }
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
        MenuEntry::Separator => style.separator_height,
    }
}

/// 计算菜单尺寸与位置：贴触发格子的右侧向下展开，放不下就反向，最后整体推回工作区。
///
/// 工作区容不下「内距 ×2 + 至少一行」或宽度小于「图标列 + 内距 ×2 + 最小文字区」时**拒绝**，
/// 不做负数起点的硬算（`work` 太小时 `.max(28)` 这类兜底会把起点推到工作区外）。
/// 高度被工作区截断时，超出的行不绘制、也不进入命中与键盘候选。
pub fn layout(anchor: Rect, entries: &[MenuEntry], style: &MenuStyle, work: Rect) -> std::result::Result<MenuLayout, String>
{
    // 最小可用宽度：图标列 + 内距×2 + 至少 80 DIP 文字区；最小高度：内距×2 + 一行。
    let minimum_width = style.icon_column + style.padding * 2.0 + 80.0;
    let minimum_height = style.padding * 2.0 + style.item_height;
    if work.width < minimum_width || work.height < minimum_height
    {
        return Err(format!("工作区 {}x{} DIP 太小，放不下一个菜单（至少需要 {minimum_width:.0}x{minimum_height:.0}）", work.width, work.height));
    }
    let width = style.width.min(work.width);
    let full_height: f32 = entries.iter().map(|entry| row_height(entry, style)).sum::<f32>() + style.padding * 2.0;
    let height = full_height.min(work.height);
    // 右侧放不下 → 向左展开（贴格子左边），仍放不下再推回工作区。
    let mut flipped_x = false;
    let mut x = anchor.x + anchor.width + 2.0;
    if x + width > work.right()
    {
        x = anchor.x - width - 2.0;
        flipped_x = true;
    }
    // 底部放不下 → 向上展开（贴格子底边）。
    let mut flipped_y = false;
    let mut y = anchor.y;
    if y + height > work.bottom()
    {
        y = anchor.bottom() - height;
        flipped_y = true;
    }
    let unclamped = (x, y);
    x = x.max(work.x).min(work.right() - width);
    y = y.max(work.y).min(work.bottom() - height);
    let pushed = (x, y) != unclamped;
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

/// 菜单交互事件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MenuEvent
{
    /// 高亮变化（旧下标 → 新下标）。
    Highlight(Option<usize>, usize),
    /// 触发某一项。
    Activated(String),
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
}

impl MenuState
{
    /// 打开菜单。
    pub fn open(entries: Vec<MenuEntry>, anchor: Rect, style: &MenuStyle, work: Rect) -> std::result::Result<Self, String>
    {
        let layout = layout(anchor, &entries, style, work)?;
        let state = Self { entries, layout, highlight: None };
        let first = state.focusable().first().copied();
        Ok(Self { highlight: first, ..state })
    }

    /// 当前高亮项。
    pub fn highlight(&self) -> Option<usize>
    {
        self.highlight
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
        self.layout
            .rows
            .iter()
            .map(|row| row.index)
            .filter(|index| matches!(self.entries[*index], MenuEntry::Item { enabled: true, .. }))
            .collect()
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
                Some(MenuEvent::Highlight(before, focusable[next]))
            }
            0x0D =>
            {
                let index = self.highlight?;
                match &self.entries[index]
                {
                    MenuEntry::Item { id, enabled: true, .. } => Some(MenuEvent::Activated(id.clone())),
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
    pub fn row_at(&self, x: f32, y: f32) -> Option<usize>
    {
        self.layout.rows.iter().find(|row| row.rect.contains(x, y)).map(|row| row.index)
    }

    /// 菜单在工作区里的原点与尺寸（绘制列表是局部坐标，调用方按它平移与换算命中）。
    pub fn rect(&self) -> Rect { self.layout.rect }

    /// 菜单局部点是否在菜单内。
    pub fn contains(&self, x: f32, y: f32) -> bool
    {
        x >= 0.0 && y >= 0.0 && x < self.layout.rect.width && y < self.layout.rect.height
    }

    /// 生成绘制列表（菜单局部坐标）。
    pub fn draw(&self, style: &MenuStyle, colors: &crate::native_ui::render::theme::MenuColors) -> DrawList
    {
        let mut list = DrawList::new();
        let theme = colors;
        let surface = theme.surface;
        let border = theme.border;
        let text = theme.text;
        let muted = theme.muted;
        let danger = theme.danger;
        let accent = theme.accent;
        let hover = theme.hover;
        let rect = Rect::new(0.0, 0.0, self.layout.rect.width, self.layout.rect.height);
        list.push(DrawCommand::FillRoundRect { rect, radius: style.radius, color: surface });
        list.push(DrawCommand::StrokeRoundRect { rect: Rect::new(0.5, 0.5, rect.width - 1.0, rect.height - 1.0), radius: (style.radius - 0.5).max(0.0), width: 1.0, color: border });
        for row in &self.layout.rows
        {
            match &self.entries[row.index]
            {
                MenuEntry::Separator =>
                {
                    let y = row.rect.y + row.rect.height / 2.0;
                    list.push(DrawCommand::FillRoundRect { rect: Rect::new(row.rect.x + 4.0, y, (row.rect.width - 8.0).max(0.0), 1.0), radius: 0.0, color: border });
                }
                MenuEntry::Item { label, enabled, danger: is_danger, .. } =>
                {
                    let highlighted = self.highlight == Some(row.index);
                    if highlighted && *enabled
                    {
                        // 选中/悬停：主题声明的 `--menu-hover` 优先，缺省用强调色 18% 底（视觉规范）。
                        let wash = hover.unwrap_or(accent.with_alpha(0.18));
                        list.push(DrawCommand::FillRoundRect { rect: row.rect, radius: 4.0, color: wash });
                    }
                    // 左侧固定图标列：16 DIP 图标 + 24 DIP 列宽（规范取值），图标本体先用占位方块。
                    let icon = Rect::new(row.rect.x + (style.icon_column - style.icon_size) / 2.0, row.rect.y + (style.item_height - style.icon_size) / 2.0, style.icon_size, style.icon_size);
                    list.push(DrawCommand::StrokeRoundRect { rect: icon, radius: 3.0, width: 1.0, color: if *enabled { muted } else { muted.with_alpha(0.38) } });
                    let color = match (*enabled, *is_danger)
                    {
                        (false, _) => muted.with_alpha(0.38),
                        (true, true) => danger,
                        (true, false) => text,
                    };
                    let label_x = row.rect.x + style.icon_column + 4.0;
                    list.push(DrawCommand::Text {
                        rect: Rect::new(label_x, row.rect.y + (style.item_height - style.font_size * 1.5).max(0.0) / 2.0, (row.rect.width - style.icon_column - 8.0).max(0.0), style.item_height),
                        text: label.clone(),
                        size: style.font_size,
                        weight: 400,
                        color,
                        align: TextAlign::Start,
                        max_lines: 1,
                    });
                }
            }
        }
        list
    }
}


/// 菜单（屏幕坐标，物理像素）是否包含某个屏幕点：左闭右开，与命中矩形同一口径。
pub fn menu_contains_screen_point(menu: RECT, x: i32, y: i32) -> bool
{
    x >= menu.left && x < menu.right && y >= menu.top && y < menu.bottom
}

/// owner 客户区点 → 屏幕点（纯函数，便于用非零原点做回归）。
pub fn client_to_screen_point(owner_origin: (i32, i32), client: (i32, i32)) -> (i32, i32)
{
    (owner_origin.0 + client.0, owner_origin.1 + client.1)
}

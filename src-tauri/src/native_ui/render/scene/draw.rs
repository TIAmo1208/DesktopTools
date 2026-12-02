//! 绘制指令模型：桌面宿主、菜单、浮岛、Toast 共用的最小契约。
//!
//! 这一层刻意窄：只描述「画什么」，不含主题令牌、不含业务语义、不做布局。
//! 坐标单位统一为 DIP（96 DPI 下的逻辑像素），由 [`crate::native_ui::render::geometry::DpiScale`] 在绘制时换算。

use serde::{Deserialize, Serialize};

/// 轴对齐矩形（DIP）。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Rect
{
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect
{
    /// 按左上角与尺寸构造。
    pub fn new(x: f32, y: f32, width: f32, height: f32) -> Self { Self { x, y, width, height } }

    /// 右下角坐标。
    pub fn right(&self) -> f32 { self.x + self.width }

    /// 底边坐标。
    pub fn bottom(&self) -> f32 { self.y + self.height }

    /// 是否包含给定点（左闭右开，与 Win32 `PtInRect` 一致）。
    pub fn contains(&self, x: f32, y: f32) -> bool { x >= self.x && x < self.right() && y >= self.y && y < self.bottom() }

    /// 收缩到非负尺寸。
    pub fn normalized(&self) -> Self { Self::new(self.x, self.y, self.width.max(0.0), self.height.max(0.0)) }
}

/// 颜色：`0xRRGGBBAA`（Alpha 在最低字节，便于直接对着设计稿写值）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Color(pub u32);

impl Color
{
    /// 由分量构造，各分量 0–255。
    pub const fn rgba(red: u8, green: u8, blue: u8, alpha: u8) -> Self { Self(((red as u32) << 24) | ((green as u32) << 16) | ((blue as u32) << 8) | alpha as u32) }

    /// 全透明。
    pub const TRANSPARENT: Self = Self(0);

    /// 拆成 `[r, g, b, a]`（各分量 0.0–1.0），供 Direct2D 使用。
    pub fn to_unit(self) -> [f32; 4]
    {
        let red = ((self.0 >> 24) & 0xFF) as f32 / 255.0;
        let green = ((self.0 >> 16) & 0xFF) as f32 / 255.0;
        let blue = ((self.0 >> 8) & 0xFF) as f32 / 255.0;
        let alpha = (self.0 & 0xFF) as f32 / 255.0;
        [red, green, blue, alpha]
    }

    /// 替换透明度（0.0–1.0），保留 RGB。
    pub fn with_alpha(self, alpha: f32) -> Self
    {
        let alpha = (alpha.clamp(0.0, 1.0) * 255.0).round() as u32;
        Self((self.0 & 0xFFFF_FF00) | alpha)
    }
}

/// 文本水平对齐。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TextAlign
{
    Start,
    Center,
    End,
}

/// 单条绘制指令。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum DrawCommand
{
    /// 圆角矩形填充；`radius` 为 0 时退化为直角矩形。
    FillRoundRect
    {
        rect: Rect, radius: f32, color: Color
    },
    /// 线性渐变圆角矩形填充（主题装饰用）；`angle` 为 0–360 度，`0` 表示从左到右。
    FillLinearGradient
    {
        rect: Rect, radius: f32, from: Color, to: Color, angle: f32
    },
    /// 渐变多边形填充（带切角的表面用）；点为绝对坐标、按顺序连线。
    FillPolygonGradient
    {
        points: Vec<(f32, f32)>, from: Color, to: Color, angle: f32
    },
    /// 多边形描边（带切角表面的边框）；点按顺序连线、闭合。
    StrokePolygon
    {
        points: Vec<(f32, f32)>, width: f32, color: Color
    },

    /// 任意多边形填充（主题切角等装饰用）；点为绝对坐标、按顺序连线。
    FillPolygon
    {
        points: Vec<(f32, f32)>, color: Color
    },

    /// 圆角矩形描边；描边以矩形边界为中线（与 Canvas `strokeRect` 一致）。
    StrokeRoundRect
    {
        rect: Rect, radius: f32, width: f32, color: Color
    },
    /// 单段文本按矩形裁剪，不补省略号；`max_lines` 非零时额外裁到前 N 行的实际布局高度。
    Text
    {
        rect: Rect, text: String, size: f32, weight: u16, color: Color, align: TextAlign, max_lines: u16
    },
    /// 单行内容按 DirectWrite 字符边界截断并显示系统省略号，不改变旧 Text 的多行契约。
    Caption
    {
        rect: Rect, text: String, size: f32, weight: u16, color: Color, align: TextAlign
    },
    /// 单行等宽数字文本（时钟）：启用表格数字特性，走秒时字宽不跳。
    TabularCaption
    {
        rect: Rect, text: String, size: f32, weight: u16, color: Color, align: TextAlign
    },
    /// 入栈轴对齐裁剪，必须与 [`DrawCommand::PopClip`] 配对。
    PushClip
    {
        rect: Rect
    },
    /// 出栈裁剪。
    PopClip,
    /// 入栈整体透明度（0.0–1.0），必须与 [`DrawCommand::PopOpacity`] 配对。
    PushOpacity
    {
        opacity: f32
    },
    /// 出栈透明度。
    PopOpacity,
    /// 位图按目标矩形绘制（预乘 Alpha）；比例由调用方用 [`fit_center`] 保证，painter 不拉伸。
    #[serde(skip)]
    Image
    {
        rect: Rect, image: ImageRef
    },
}

/// 一张已解码位图的共享引用：像素是预乘 BGRA，跨线程只读。
///
/// 判等按**同一份像素**（`Arc` 指针）比较，不逐像素比较：帧间重绘只关心「还是不是那张图」，
/// painter 也用同一个身份做位图缓存键。
#[derive(Clone)]
pub struct ImageRef(std::sync::Arc<crate::backend::platform::windows::shell_image::ShellImage>);

impl ImageRef
{
    /// 包装一份 Shell 图像（像素只复制一次，之后共享同一个 `Arc`）。
    pub fn new(image: std::sync::Arc<crate::backend::platform::windows::shell_image::ShellImage>) -> Self { Self(image) }

    /// 像素宽。
    pub fn width(&self) -> u32 { self.0.width.max(0) as u32 }

    /// 像素高。
    pub fn height(&self) -> u32 { self.0.height.max(0) as u32 }

    /// 预乘 BGRA 像素（行优先，行距 = 宽度 × 4）。
    pub fn pixels(&self) -> &[u8] { &self.0.bgra }

    /// 身份：同一份像素共享同一个值，判等与 painter 位图缓存都用它。
    pub fn identity(&self) -> usize { std::sync::Arc::as_ptr(&self.0) as usize }
}

impl PartialEq for ImageRef
{
    fn eq(&self, other: &Self) -> bool { self.identity() == other.identity() }
}

impl std::fmt::Debug for ImageRef
{
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "ImageRef({}x{})", self.width(), self.height()) }
}

/// 在 `cell` 内按源图宽高比等比居中完整显示（不拉伸、不裁切）。
///
/// 规范：「缩略图等比居中，不拉伸或裁切」。源图尺寸无效（0）时返回零矩形，由调用方跳过。
pub fn fit_center(image: (u32, u32), cell: Rect) -> Rect
{
    let (width, height) = (image.0 as f32, image.1 as f32);
    if width <= 0.0 || height <= 0.0 || cell.width <= 0.0 || cell.height <= 0.0
    {
        return Rect::new(cell.x, cell.y, 0.0, 0.0);
    }
    let scale = (cell.width / width).min(cell.height / height);
    let (w, h) = (width * scale, height * scale);
    Rect::new(cell.x + (cell.width - w) / 2.0, cell.y + (cell.height - h) / 2.0, w, h)
}

/// 一帧的绘制指令序列。
///
/// 除绘制指令外还挂两样**只给诊断看**的语义注解（都不参与绘制，也不参与判等）：
/// - `tags`：与 `commands` 同索引的清单键，标出「这条指令画的是哪个元素」；
/// - `boxes`：不产生指令的布局盒（标题轨道、内容视口、单元格等），只有矩形。
///
/// 注解由绘制处（`push_tagged` / `note_box` / `begin_group`）就地写入，导出方直接读取，
/// 因此布局公式只留在绘制代码里一份，不会在导出侧复制一遍。
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DrawList
{
    commands: Vec<DrawCommand>,
    /// 语义标签（键来自共享几何元素清单）；`None` 表示该指令不属于任何清单元素。
    #[serde(skip)]
    tags: Vec<Option<String>>,
    /// 布局盒：不画东西、但确实是某个元素外框的矩形。
    #[serde(skip)]
    boxes: Vec<(String, Rect, f32)>,
    /// 容器继承的文字样式，与子文本实际字号分开记录。
    #[serde(skip)]
    text_styles: Vec<(String, f32, u16, Color)>,
    /// 正在记录的语义分组栈：（键，组内已出现矩形的并集）。
    #[serde(skip)]
    groups: Vec<(String, Option<Rect>)>,
}

impl PartialEq for DrawList
{
    /// 只比较绘制指令：语义注解是诊断附属信息，不影响「两帧是否相同」。
    fn eq(&self, other: &Self) -> bool { self.commands == other.commands }
}

/// 两条绘制列表的差异包围盒（DIP）：完全相同时返回 `Some(None)` 表示无需重绘；
/// 只有带矩形的指令变化时返回变化区的并集；出现栈类指令差异或长度变化时返回整屏。
pub fn dirty_region(previous: &DrawList, next: &DrawList, viewport: Rect) -> (bool, Option<Rect>)
{
    if previous.commands == next.commands
    {
        return (false, None);
    }
    let mut union: Option<Rect> = None;
    let mut merge = |rect: Rect| {
        union = Some(match union
        {
            Some(existing) => Rect::new(existing.x.min(rect.x), existing.y.min(rect.y), existing.right().max(rect.right()) - existing.x.min(rect.x), existing.bottom().max(rect.bottom()) - existing.y.min(rect.y)),
            None => rect,
        });
    };
    for index in 0..previous.commands.len().max(next.commands.len())
    {
        let before = previous.commands.get(index);
        let after = next.commands.get(index);
        if before == after
        {
            continue;
        }
        // 任一侧缺失或差异涉及无矩形指令（压栈/裁剪/透明度）：整屏重绘最稳。
        match (before.and_then(command_rect), after.and_then(command_rect))
        {
            (Some(a), Some(b)) =>
            {
                merge(a);
                merge(b);
            }
            _ => return (true, Some(viewport)),
        }
    }
    (true, union.or(Some(viewport)))
}

/// 指令覆盖的矩形；栈类指令没有几何，返回 `None`。
fn command_rect(command: &DrawCommand) -> Option<Rect>
{
    match command
    {
        DrawCommand::FillRoundRect { rect, .. }
        | DrawCommand::FillLinearGradient { rect, .. }
        | DrawCommand::StrokeRoundRect { rect, .. }
        | DrawCommand::Text { rect, .. }
        | DrawCommand::Caption { rect, .. }
        | DrawCommand::TabularCaption { rect, .. }
        | DrawCommand::Image { rect, .. } => Some(*rect),
        DrawCommand::FillPolygon { points, .. } | DrawCommand::FillPolygonGradient { points, .. } | DrawCommand::StrokePolygon { points, .. } => points_rect(points),
        _ => None,
    }
}

/// 多边形的包围盒。
fn points_rect(points: &[(f32, f32)]) -> Option<Rect>
{
    let mut iter = points.iter();
    let (mut left, mut top, mut right, mut bottom) = match iter.next()
    {
        Some((x, y)) => (*x, *y, *x, *y),
        None => return None,
    };
    for (x, y) in iter
    {
        left = left.min(*x);
        top = top.min(*y);
        right = right.max(*x);
        bottom = bottom.max(*y);
    }
    Some(Rect::new(left, top, right - left, bottom - top))
}

impl DrawList
{
    /// 空序列。
    pub fn new() -> Self { Self::default() }

    /// 追加一条指令（不带语义标签）。
    pub fn push(&mut self, command: DrawCommand) { self.push_inner(None, command); }

    /// 追加一条指令并打上清单键（诊断导出用；绘制结果与 `push` 完全相同）。
    pub fn push_tagged(&mut self, key: &str, command: DrawCommand) { self.push_inner(Some(key), command); }

    /// 滚动文字内部子层：实际降低墨色，但不改变外部文字行自身的 opacity。
    pub fn push_child_opacity(&mut self, opacity: f32) { self.push_tagged(Self::CHILD_OPACITY, DrawCommand::PushOpacity { opacity }); }
    pub(super) const CHILD_OPACITY: &'static str = "@child-opacity";

    /// 记一个不产生指令的布局盒（诊断导出用）。
    pub fn note_box(&mut self, key: &str, rect: Rect) { self.note_rounded_box(key, rect, 0.); }

    /// 容器本身的圆角由调用方的实际按钮样式给出，不含父层的透明度。
    pub fn note_rounded_box(&mut self, key: &str, rect: Rect, radius: f32) { self.boxes.push((key.to_string(), rect, radius)); }

    /// 追加另一个列表的全部指令与语义注解（诊断导出拼装用；绘制结果与逐条 `push` 相同）。
    pub fn append(&mut self, other: &DrawList)
    {
        while self.tags.len() < self.commands.len()
        {
            self.tags.push(None);
        }
        for (index, command) in other.commands.iter().enumerate()
        {
            self.tags.push(other.tag_at(index).map(str::to_string));
            self.commands.push(command.clone());
        }
        self.boxes.extend(other.boxes.iter().cloned());
        self.text_styles.extend(other.text_styles.iter().cloned());
        // 分组栈不跨列表搬运：分组总在同一个绘制函数内闭合。
    }

    /// 开始一个语义分组：组内指令矩形的并集会在 [`DrawList::end_group`] 时记成该键的布局盒。
    ///
    /// 用于「元素由多条指令拼成」的情况（小时格 = 时间 + 图标 + 温度），
    /// 这样外框由真实绘制矩形推出，不复制布局公式。
    pub fn begin_group(&mut self, key: &str) { self.groups.push((key.to_string(), None)); }

    /// 结束最近一个语义分组；组内没有任何带矩形的指令时不记盒。
    pub fn end_group(&mut self)
    {
        let Some((key, union)) = self.groups.pop() else { return };
        if let Some(rect) = union
        {
            self.boxes.push((key, rect, 0.));
        }
    }

    /// 追加一条指令：同步占位标签、累计当前分组的并集。
    fn push_inner(&mut self, tag: Option<&str>, command: DrawCommand)
    {
        // 反序列化出来的列表没有标签，补齐占位保证索引对齐。
        while self.tags.len() < self.commands.len()
        {
            self.tags.push(None);
        }
        if let Some((_, union)) = self.groups.last_mut()
            && let Some(rect) = command_rect(&command)
        {
            *union = Some(match *union
            {
                Some(existing) => Rect::new(existing.x.min(rect.x), existing.y.min(rect.y), existing.right().max(rect.right()) - existing.x.min(rect.x), existing.bottom().max(rect.bottom()) - existing.y.min(rect.y)),
                None => rect,
            });
        }
        self.tags.push(tag.map(str::to_string));
        self.commands.push(command);
    }

    /// 只读访问全部指令。
    pub fn commands(&self) -> &[DrawCommand] { &self.commands }

    /// 第 `index` 条指令的语义标签（没有标签或越界都返回 `None`）。
    pub fn tag_at(&self, index: usize) -> Option<&str> { self.tags.get(index).and_then(|tag| tag.as_deref()) }

    /// 全部布局盒（诊断导出用）。
    pub fn boxes(&self) -> &[(String, Rect, f32)] { &self.boxes }

    /// 标注实际布局容器的继承样式，不生成多余的文字绘制指令。
    pub fn note_text_style(&mut self, key: &str, size: f32, weight: u16, color: Color) { self.text_styles.push((key.into(), size, weight, color)); }
    pub fn text_style(&self, key: &str) -> Option<(f32,u16,Color)> { self.text_styles.iter().find(|s| s.0 == key).map(|s| (s.1,s.2,s.3)) }

    /// 指令数量。
    pub fn len(&self) -> usize { self.commands.len() }

    /// 是否为空。
    pub fn is_empty(&self) -> bool { self.commands.is_empty() }

    /// 栈是否严格配对：用一个记录类型的 LIFO，交叉嵌套（例如 PushClip → PushOpacity → PopClip）
    /// 会被判为不成立。Direct2D 的裁剪与图层必须后进先出，跨类交叉在运行时是非法状态，
    /// 所以校验放在开始 GPU 绘制之前。
    pub fn is_balanced(&self) -> bool { validate_stacks(self.commands.iter()).is_ok() }

    /// 校验失败时的原因（用于错误信息与单测）。
    pub fn validate(&self) -> std::result::Result<(), StackError> { validate_stacks(self.commands.iter()) }

    /// 返回整体平移后的副本：宿主按 `BeginDraw` 的更新偏移把整帧挪回原点时用它。
    pub fn translated(&self, dx: f32, dy: f32) -> Self
    {
        if dx == 0.0 && dy == 0.0
        {
            return self.clone();
        }
        let shift = |rect: &Rect| Rect::new(rect.x + dx, rect.y + dy, rect.width, rect.height);
        let commands = self
            .commands
            .iter()
            .map(|command| match command
            {
                DrawCommand::FillRoundRect { rect, radius, color } => DrawCommand::FillRoundRect { rect: shift(rect), radius: *radius, color: *color },
                DrawCommand::StrokeRoundRect { rect, radius, width, color } => DrawCommand::StrokeRoundRect { rect: shift(rect), radius: *radius, width: *width, color: *color },
                DrawCommand::FillLinearGradient { rect, radius, from, to, angle } => DrawCommand::FillLinearGradient { rect: shift(rect), radius: *radius, from: *from, to: *to, angle: *angle },
                DrawCommand::FillPolygon { points, color } => DrawCommand::FillPolygon { points: points.iter().map(|(x, y)| (x + dx, y + dy)).collect(), color: *color },
                DrawCommand::FillPolygonGradient { points, from, to, angle } => DrawCommand::FillPolygonGradient { points: points.iter().map(|(x, y)| (x + dx, y + dy)).collect(), from: *from, to: *to, angle: *angle },
                DrawCommand::StrokePolygon { points, width, color } => DrawCommand::StrokePolygon { points: points.iter().map(|(x, y)| (x + dx, y + dy)).collect(), width: *width, color: *color },
                DrawCommand::Text { rect, text, size, weight, color, align, max_lines } => DrawCommand::Text { rect: shift(rect), text: text.clone(), size: *size, weight: *weight, color: *color, align: *align, max_lines: *max_lines },
                DrawCommand::Caption { rect, text, size, weight, color, align } => DrawCommand::Caption { rect: shift(rect), text: text.clone(), size: *size, weight: *weight, color: *color, align: *align },
                DrawCommand::TabularCaption { rect, text, size, weight, color, align } => DrawCommand::TabularCaption { rect: shift(rect), text: text.clone(), size: *size, weight: *weight, color: *color, align: *align },
                DrawCommand::PushClip { rect } => DrawCommand::PushClip { rect: shift(rect) },
                DrawCommand::PopClip => DrawCommand::PopClip,
                DrawCommand::PushOpacity { opacity } => DrawCommand::PushOpacity { opacity: *opacity },
                DrawCommand::PopOpacity => DrawCommand::PopOpacity,
                DrawCommand::Image { rect, image } => DrawCommand::Image { rect: shift(rect), image: image.clone() },
            })
            .collect();
        // 语义注解随整体偏移同步平移，导出方拿到的仍是同一套坐标口径。
        let boxes = self.boxes.iter().map(|(key, rect, radius)| (key.clone(), shift(rect), *radius)).collect();
        Self { commands, tags: self.tags.clone(), boxes, text_styles: self.text_styles.clone(), groups: Vec::new() }
    }
}

/// 栈里的一项：裁剪或透明度（顺序敏感，类型必须匹配）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackKind
{
    Clip,
    Opacity,
}

/// 栈校验失败的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StackError
{
    /// 出栈时栈是空的。
    UnmatchedPop(StackKind),
    /// 出栈项与栈顶类型不同（跨类交叉嵌套）。
    Crossed(StackKind, StackKind),
    /// 序列结束时仍有未出栈的项。
    LeftOpen(StackKind),
}

/// 用单一类型化 LIFO 校验指令序列的栈配对。
pub fn validate_stacks<'a>(commands: impl IntoIterator<Item = &'a DrawCommand>) -> std::result::Result<(), StackError>
{
    let mut stack: Vec<StackKind> = Vec::new(); // 单一栈，记录类型与顺序。
    for command in commands
    {
        match command
        {
            DrawCommand::PushClip { .. } => stack.push(StackKind::Clip),
            DrawCommand::PushOpacity { .. } => stack.push(StackKind::Opacity),
            DrawCommand::PopClip | DrawCommand::PopOpacity =>
            {
                let want = if matches!(command, DrawCommand::PopClip) { StackKind::Clip } else { StackKind::Opacity };
                match stack.pop()
                {
                    None => return Err(StackError::UnmatchedPop(want)),
                    Some(top) if top != want => return Err(StackError::Crossed(top, want)),
                    Some(_) =>
                    {}
                }
            }
            _ =>
            {}
        }
    }
    match stack.pop()
    {
        Some(kind) => Err(StackError::LeftOpen(kind)),
        None => Ok(()),
    }
}

#[cfg(test)]
mod stack_tests
{
    //! `render::draw` 栈校验的单测：同序通过、跨类交叉拒绝、未配对拒绝。
    //!
    // 契约与用例放在同一个可审查单元里，不单独开测试文件。

    use super::{Color, DrawCommand, DrawList, Rect, StackError, StackKind, TextAlign, dirty_region};

    /// 造一条裁剪或透明度的最小指令。
    fn clip() -> DrawCommand { DrawCommand::PushClip { rect: Rect::new(0.0, 0.0, 10.0, 10.0) } }

    fn opacity(value: f32) -> DrawCommand { DrawCommand::PushOpacity { opacity: value } }

    /// 同类型嵌套与正确交错（先入后出）必须通过。
    #[test]
    fn well_ordered_stacks_pass()
    {
        let mut nested = DrawList::new();
        nested.push(clip());
        nested.push(clip());
        nested.push(DrawCommand::PopClip);
        nested.push(DrawCommand::PopClip);
        assert!(nested.is_balanced());

        let mut layered = DrawList::new();
        layered.push(opacity(0.5));
        layered.push(clip());
        layered.push(DrawCommand::PopClip);
        layered.push(DrawCommand::PopOpacity);
        assert!(layered.is_balanced());
        assert!(layered.validate().is_ok());
    }

    /// 跨类交叉嵌套必须被拒绝：PushClip → PushOpacity → PopClip → PopOpacity。
    #[test]
    fn crossed_stacks_are_rejected()
    {
        let mut crossed = DrawList::new();
        crossed.push(clip());
        crossed.push(opacity(0.8));
        crossed.push(DrawCommand::PopClip); // 栈顶是 Opacity，却想关 Clip
        crossed.push(DrawCommand::PopOpacity);
        // 两个计数器会双双归零，只有记录类型的 LIFO 能发现交叉。
        assert!(!crossed.is_balanced());
        assert_eq!(crossed.validate(), Err(StackError::Crossed(StackKind::Opacity, StackKind::Clip)));

        let mut crossed_other_way = DrawList::new();
        crossed_other_way.push(opacity(0.5));
        crossed_other_way.push(clip());
        crossed_other_way.push(DrawCommand::PopOpacity);
        assert_eq!(crossed_other_way.validate(), Err(StackError::Crossed(StackKind::Clip, StackKind::Opacity)));
    }

    /// 空栈出栈与未闭合都要报出来，且区分「谁没闭合」。
    #[test]
    fn unmatched_and_left_open_stacks_are_rejected()
    {
        let mut extra_pop = DrawList::new();
        extra_pop.push(DrawCommand::PopOpacity);
        assert_eq!(extra_pop.validate(), Err(StackError::UnmatchedPop(StackKind::Opacity)));

        let mut left_open = DrawList::new();
        left_open.push(clip());
        assert_eq!(left_open.validate(), Err(StackError::LeftOpen(StackKind::Clip)));

        let mut left_open_opacity = DrawList::new();
        left_open_opacity.push(opacity(1.0));
        assert_eq!(left_open_opacity.validate(), Err(StackError::LeftOpen(StackKind::Opacity)));
    }

    /// 平移只改坐标、不改尺寸与顺序，栈校验结果随之保持一致。
    #[test]
    fn translation_keeps_structure_and_geometry_size()
    {
        let mut list = DrawList::new();
        list.push(clip());
        list.push(opacity(0.5));
        list.push(DrawCommand::FillRoundRect { rect: Rect::new(4.0, 6.0, 20.0, 10.0), radius: 2.0, color: Color::rgba(1, 2, 3, 4) });
        list.push(DrawCommand::PopOpacity);
        list.push(DrawCommand::PopClip);

        let moved = list.translated(-12.0, -30.0);
        assert_eq!(moved.len(), list.len());
        assert!(moved.is_balanced());
        match &moved.commands()[2]
        {
            DrawCommand::FillRoundRect { rect, .. } =>
            {
                assert_eq!((rect.x, rect.y), (-8.0, -24.0));
                assert_eq!((rect.width, rect.height), (20.0, 10.0));
            }
            other => panic!("第三条应仍是填充指令，实际 {other:?}"),
        }
        // 零位移不复制结构（返回自身语义等价）。
        assert_eq!(list.translated(0.0, 0.0), list);
    }

    /// 装饰指令随整体平移：渐变矩形与多边形顶点都按同一偏移移动。
    #[test]
    fn translation_moves_decoration_commands()
    {
        let mut list = DrawList::new();
        list.push(DrawCommand::FillLinearGradient { rect: Rect::new(10., 20., 100., 40.), radius: 6., from: Color::rgba(1, 2, 3, 4), to: Color::rgba(5, 6, 7, 8), angle: 45. });
        list.push(DrawCommand::FillPolygon { points: vec![(10., 20.), (30., 20.), (10., 40.)], color: Color::rgba(9, 9, 9, 9) });
        list.push(DrawCommand::FillPolygonGradient { points: vec![(10., 20.), (30., 20.), (10., 40.)], from: Color::rgba(1, 1, 1, 1), to: Color::rgba(2, 2, 2, 2), angle: 90. });
        list.push(DrawCommand::StrokePolygon { points: vec![(10., 20.), (30., 20.), (10., 40.)], width: 1., color: Color::rgba(3, 3, 3, 3) });
        let moved = list.translated(5., -7.);
        assert!(matches!(&moved.commands()[0], DrawCommand::FillLinearGradient { rect, .. } if rect.x == 15. && rect.y == 13. && rect.width == 100. && rect.height == 40.), "渐变矩形平移：{:?}", moved.commands()[0]);
        assert!(matches!(&moved.commands()[1], DrawCommand::FillPolygon { points, .. } if points == &vec![(15., 13.), (35., 13.), (15., 33.)]), "多边形顶点平移：{:?}", moved.commands()[1]);
        assert!(matches!(&moved.commands()[2], DrawCommand::FillPolygonGradient { points, .. } if points == &vec![(15., 13.), (35., 13.), (15., 33.)]), "渐变多边形顶点平移：{:?}", moved.commands()[2]);
        assert!(matches!(&moved.commands()[3], DrawCommand::StrokePolygon { points, width, .. } if points == &vec![(15., 13.), (35., 13.), (15., 33.)] && *width == 1.), "描边多边形顶点平移：{:?}", moved.commands()[3]);
    }

    /// 完全相同的两帧：判为无变化，不重绘。
    #[test]
    fn dirty_region_reports_no_change_for_identical_lists()
    {
        let viewport = Rect::new(0., 0., 100., 100.);
        let mut a = DrawList::new();
        a.push(DrawCommand::FillRoundRect { rect: Rect::new(1., 1., 10., 10.), radius: 2., color: Color(0xff0000ff) });
        let mut b = DrawList::new();
        b.push(DrawCommand::FillRoundRect { rect: Rect::new(1., 1., 10., 10.), radius: 2., color: Color(0xff0000ff) });
        assert_eq!(dirty_region(&a, &b, viewport), (false, None));
    }

    /// 只改一小块文本：脏区就是这两块文字的并集，不是整屏。
    #[test]
    fn dirty_region_bounds_only_the_changed_commands()
    {
        let viewport = Rect::new(0., 0., 200., 200.);
        let before = DrawList::new();
        let mut before = before;
        before.push(DrawCommand::Text { rect: Rect::new(10., 10., 40., 16.), text: "10:00".into(), size: 13., weight: 400, color: Color(0xffffffff), align: TextAlign::Start, max_lines: 1 });
        before.push(DrawCommand::Text { rect: Rect::new(10., 40., 40., 16.), text: "不变".into(), size: 13., weight: 400, color: Color(0xffffffff), align: TextAlign::Start, max_lines: 1 });
        let mut after = DrawList::new();
        after.push(DrawCommand::Text { rect: Rect::new(10., 10., 40., 16.), text: "10:01".into(), size: 13., weight: 400, color: Color(0xffffffff), align: TextAlign::Start, max_lines: 1 });
        after.push(DrawCommand::Text { rect: Rect::new(10., 40., 40., 16.), text: "不变".into(), size: 13., weight: 400, color: Color(0xffffffff), align: TextAlign::Start, max_lines: 1 });
        let (changed, region) = dirty_region(&before, &after, viewport);
        assert!(changed);
        assert_eq!(region, Some(Rect::new(10., 10., 40., 16.)), "只覆盖变化的文本块");
    }

    /// 栈指令变化（裁剪/透明度）无法用矩形表达：退回整屏。
    #[test]
    fn dirty_region_falls_back_to_viewport_for_stack_commands()
    {
        let viewport = Rect::new(0., 0., 200., 200.);
        let mut before = DrawList::new();
        before.push(DrawCommand::PushClip { rect: Rect::new(0., 0., 50., 50.) });
        before.push(DrawCommand::PopClip);
        let mut after = DrawList::new();
        after.push(DrawCommand::PushClip { rect: Rect::new(0., 0., 80., 50.) });
        after.push(DrawCommand::PopClip);
        let (changed, region) = dirty_region(&before, &after, viewport);
        assert!(changed);
        assert_eq!(region, Some(viewport));
    }
}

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
    /// 单行省略正文，按真实字体行框在给定矩形内垂直居中；收起胶囊的所有文字共用该指令。
    CenteredCaption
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
    #[serde(skip_deserializing)]
    Image
    {
        rect: Rect,
        #[serde(serialize_with = "serialize_image_size")]
        image: ImageRef,
    },
    /// 位图的**一块**按目标矩形绘制：`source` 是位图像素里的取用区域（九宫格切片用）。
    ///
    /// 与 [`DrawCommand::Image`] 同一份像素与缓存，只是把源矩形交给 Direct2D 的
    /// `DrawBitmap`，因此可以「角块原样、边块单轴拉伸、中心块双轴拉伸」。
    #[serde(skip_deserializing)]
    ImageSlice
    {
        rect: Rect,
        #[serde(serialize_with = "serialize_image_size")]
        image: ImageRef,
        source: Rect,
    },
}

/// 结构快照只描述位图尺寸，不输出像素、地址或源路径，也不能用于重建位图。
fn serialize_image_size<S: serde::Serializer>(image: &ImageRef, serializer: S) -> Result<S::Ok, S::Error>
{
    use serde::ser::SerializeStruct;
    let mut size = serializer.serialize_struct("ImageSize", 2)?;
    size.serialize_field("width", &image.width())?;
    size.serialize_field("height", &image.height())?;
    size.end()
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
    pub(crate) fn new(image: std::sync::Arc<crate::backend::platform::windows::shell_image::ShellImage>) -> Self { Self(image) }

    /// 像素宽。
    pub fn width(&self) -> u32 { self.0.width.max(0) as u32 }

    /// 像素高。
    pub fn height(&self) -> u32 { self.0.height.max(0) as u32 }

    /// 预乘 BGRA 像素（行优先，行距 = 宽度 × 4）。
    pub fn pixels(&self) -> &[u8] { &self.0.bgra }

    /// 身份：同一份像素共享同一个值，判等与 painter 位图缓存都用它。
    pub(super) fn weak(&self) -> std::sync::Weak<crate::backend::platform::windows::shell_image::ShellImage> { std::sync::Arc::downgrade(&self.0) }
    pub(crate) fn arc(&self) -> std::sync::Arc<crate::backend::platform::windows::shell_image::ShellImage> { self.0.clone() }
    pub fn identity(&self) -> usize { std::sync::Arc::as_ptr(&self.0) as usize }
}

impl PartialEq for ImageRef
{
    fn eq(&self, other: &Self) -> bool { self.identity() == other.identity() }
}

// 同一份像素的相等关系是自反、对称与传递的，因此可以参与需要 `Eq` 的内容结构比较。
impl Eq for ImageRef {}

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
    /// 按稳定功能块分段的指令末尾；全屏装饰位于末块之后。
    #[serde(skip)]
    blocks: Vec<(String, usize)>,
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

/// 两次可见绘制的差异区域。按相同前后缀对齐，列表插入/删除一行不会把后续所有格子算作变化。
/// 栈身份也要匹配：同样的文字切到另一裁剪或透明组时，旧、新两处都必须重画。
pub(super) fn dirty_regions(before: &DrawList, after: &DrawList, viewport: Rect) -> Vec<Rect>
{
    let mut damage = Vec::new();
    if !before.blocks.is_empty() && before.blocks.len() == after.blocks.len() && before.blocks.iter().zip(&after.blocks).all(|(x, y)| x.0 == y.0)
    {
        let (mut a, mut b) = (0, 0);
        for ((_, ae), (_, be)) in before.blocks.iter().zip(&after.blocks)
        {
            command_damage(&before.commands[a..*ae], &after.commands[b..*be], viewport, &mut damage);
            a = *ae;
            b = *be;
        }
        command_damage(&before.commands[a..], &after.commands[b..], viewport, &mut damage);
    }
    else
    {
        command_damage(&before.commands, &after.commands, viewport, &mut damage);
    }
    damage
}
fn command_damage(a: &[DrawCommand], b: &[DrawCommand], viewport: Rect, damage: &mut Vec<Rect>)
{
    let prefix = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    if prefix == a.len() && prefix == b.len()
    {
        return;
    }
    let suffix = a[prefix..].iter().rev().zip(b[prefix..].iter().rev()).take_while(|(x, y)| x == y).count();
    let (ae, be) = (a.len() - suffix, b.len() - suffix);
    let mut left = InkScope::new(viewport);
    let mut right = InkScope::new(viewport);
    let mut visit = |old: Option<(usize, &DrawCommand)>, new: Option<(usize, &DrawCommand)>| {
        let same = old.zip(new).is_some_and(|((_, x), (_, y))| x == y);
        let changed = !same || left.stack != right.stack;
        let key = old.map_or(0, |(i, _)| i as isize + 1);
        if let Some((_, cmd)) = old
        {
            left.step(cmd, key, changed, damage);
        }
        if let Some((i, cmd)) = new
        {
            right.step(cmd, if same { key } else { -(i as isize) - 1 }, changed, damage);
        }
    };
    for i in 0..prefix
    {
        visit(Some((i, &a[i])), Some((i, &b[i])));
    }
    for n in 0..(ae - prefix).max(be - prefix)
    {
        let i = prefix + n;
        visit((i < ae).then(|| (i, &a[i])), (i < be).then(|| (i, &b[i])));
    }
    for n in 0..suffix
    {
        visit(Some((ae + n, &a[ae + n])), Some((be + n, &b[be + n])));
    }
}

struct InkScope
{
    clip: Rect,
    stack: Vec<(isize, Rect)>,
}
impl InkScope
{
    fn new(clip: Rect) -> Self { Self { clip, stack: Vec::new() } }
    fn step(&mut self, cmd: &DrawCommand, key: isize, changed: bool, damage: &mut Vec<Rect>)
    {
        match cmd
        {
            DrawCommand::PushClip { rect } =>
            {
                self.stack.push((key, self.clip));
                self.clip = intersection(self.clip, *rect);
            }
            DrawCommand::PushOpacity { .. } => self.stack.push((key, self.clip)),
            DrawCommand::PopClip | DrawCommand::PopOpacity =>
            {
                if let Some((_, previous)) = self.stack.pop()
                {
                    self.clip = previous
                }
            }
            _ if changed =>
            {
                if let Some(mut r) = command_rect(cmd)
                {
                    if let DrawCommand::StrokeRoundRect { width, .. } | DrawCommand::StrokePolygon { width, .. } = cmd
                    {
                        let m = *width / 2. + 1.;
                        r = Rect::new(r.x - m, r.y - m, r.width + 2. * m, r.height + 2. * m);
                    }
                    let mut r = intersection(r, self.clip);
                    if r.width <= 0. || r.height <= 0.
                    {
                        return;
                    }
                    // 工具列淡入淡出时，用一条窄带更新同排图标，省去逐图标的表面绘制事务。
                    let icon_row = matches!(cmd, DrawCommand::Image { .. }) && self.clip.height <= 2. * r.height;
                    let icon_gap = r.width.min(r.height).min(16.);
                    let mut i = 0;
                    while i < damage.len()
                    {
                        let q = damage[i];
                        let same_row = icon_row && q.y == r.y && q.height == r.height && q.x >= self.clip.x && q.right() <= self.clip.right();
                        let gap = if same_row { icon_gap.max(4.) } else { 4. };
                        if r.x <= q.right() + gap && q.x <= r.right() + gap && r.y <= q.bottom() + 4. && q.y <= r.bottom() + 4.
                        {
                            r = union_rect(r, damage.swap_remove(i));
                            i = 0;
                        }
                        else
                        {
                            i += 1;
                        }
                    }
                    damage.push(r);
                }
            }
            _ => (),
        }
    }
}
fn intersection(a: Rect, b: Rect) -> Rect
{
    let x = a.x.max(b.x);
    let y = a.y.max(b.y);
    Rect::new(x, y, (a.right().min(b.right()) - x).max(0.), (a.bottom().min(b.bottom()) - y).max(0.))
}
pub(super) fn union_rect(a: Rect, b: Rect) -> Rect
{
    let x = a.x.min(b.x);
    let y = a.y.min(b.y);
    Rect::new(x, y, a.right().max(b.right()) - x, a.bottom().max(b.bottom()) - y)
}
pub fn dirty_region(previous: &DrawList, next: &DrawList, viewport: Rect) -> (bool, Option<Rect>)
{
    let region = dirty_regions(previous, next, viewport).into_iter().reduce(union_rect);
    (region.is_some(), region)
}

/// 指令覆盖的矩形；栈类指令没有几何，返回 `None`。
fn command_rect(command: &DrawCommand) -> Option<Rect>
{
    match command
    {
        DrawCommand::FillRoundRect { rect, .. } | DrawCommand::FillLinearGradient { rect, .. } | DrawCommand::StrokeRoundRect { rect, .. } | DrawCommand::Text { rect, .. } | DrawCommand::Caption { rect, .. } | DrawCommand::CenteredCaption { rect, .. } | DrawCommand::TabularCaption { rect, .. } | DrawCommand::Image { rect, .. } | DrawCommand::ImageSlice { rect, .. } => Some(*rect),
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

    /// 装配单个块时回填行条，保留原裁剪栈与指令标签的对应关系。
    pub(super) fn insert_overlay(&mut self, at: usize, command: DrawCommand)
    {
        debug_assert!(self.blocks.is_empty());
        self.tags.resize(self.commands.len(), None);
        self.commands.insert(at, command);
        self.tags.insert(at, None);
    }

    /// 标题命令组的透明层紧贴带语义标签的裁剪指令；只更新该层，不影响文字与内容层。
    pub(super) fn set_header_opacity(&mut self, value: f32)
    {
        if let Some(index) = self.tags.iter().position(|tag| tag.as_deref() == Some(super::geometry_dump::keys::FRAME_HEADER_COMMANDS))
            && let Some(DrawCommand::PushOpacity { opacity }) = self.commands.get_mut(index.saturating_sub(1))
        {
            *opacity = value;
        }
    }

    /// 把一组底层背景指令插到列表最前面（选中/悬停行底必须先于图标与文字绘制）。
    pub fn prepend_background(&mut self, commands: &[DrawCommand])
    {
        let count = commands.len();
        if count == 0
        {
            return;
        }
        while self.tags.len() < self.commands.len()
        {
            self.tags.push(None);
        }
        for (_, end) in &mut self.blocks
        {
            *end += count;
        }
        self.commands.splice(0..0, commands.iter().cloned());
        self.tags.splice(0..0, std::iter::repeat_n(None, count));
    }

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
    pub(super) fn has_block(&self, id: &str) -> bool { self.blocks.iter().any(|(key, _)| key == id) }
    /// 原地更新一张已发布的卡，不为其余卡片复制绘制命令。只用于窗口几何及层级未变的内容更新。
    pub(super) fn replace_block(&mut self, id: &str, mut next: DrawList, viewport: Rect) -> Vec<Rect>
    {
        let index = self.blocks.iter().position(|(key, _)| key == id).expect("已核对旧帧包含该卡");
        let a = if index == 0 { 0 } else { self.blocks[index - 1].1 };
        let b = self.blocks[index].1;
        let mut damage = Vec::new();
        command_damage(&self.commands[a..b], &next.commands, viewport, &mut damage);
        let len = next.commands.len();
        self.commands.splice(a..b, next.commands.drain(..));
        self.tags.splice(a..b, next.tags.drain(..));
        for (_, end) in &mut self.blocks[index..]
        {
            *end = *end - (b - a) + len;
        }
        damage
    }

    pub(super) fn finish_block(&mut self, id: &str) { self.blocks.push((id.to_owned(), self.commands.len())); }

    /// 一个语义块的指令范围 `[起, 止)`；没有这个块返回 `None`。
    fn block_range(&self, id: &str) -> Option<(usize, usize)>
    {
        let index = self.blocks.iter().position(|(key, _)| key == id)?;
        let start = if index == 0 { 0 } else { self.blocks[index - 1].1 };
        Some((start, self.blocks[index].1))
    }

    /// 复制一个语义块，得到可独立平移的绘制列表（拖动冻结帧用）。
    /// 复制的是**已发布的指令**而不是重新排版：文字与图片指令原样保留，图片仍持有像素 `Arc`。
    pub(super) fn block(&self, id: &str) -> Option<Self>
    {
        let (start, end) = self.block_range(id)?;
        let mut list = Self::default();
        list.commands.extend_from_slice(&self.commands[start..end]);
        list.tags.extend(self.tags.get(start..end).map(<[Option<String>]>::to_vec).unwrap_or_default());
        while list.tags.len() < list.commands.len()
        {
            list.tags.push(None);
        }
        list.text_styles = self.text_styles.clone();
        list.finish_block(id);
        Some(list)
    }

    /// 去掉一个语义块，其余指令与块边界同步前移（拖动时隐藏源格子用）；返回是否真的删了。
    pub(super) fn without_block(&mut self, id: &str) -> bool
    {
        let Some((start, end)) = self.block_range(id)
        else
        {
            return false;
        };
        let removed = end - start;
        self.commands.drain(start..end);
        if start < self.tags.len()
        {
            self.tags.drain(start..end.min(self.tags.len()));
        }
        let index = self.blocks.iter().position(|(key, _)| key == id).expect("块范围来自同一次查找");
        self.blocks.remove(index);
        for (_, stop) in &mut self.blocks[index..]
        {
            *stop -= removed;
        }
        true
    }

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
        let Some((key, union)) = self.groups.pop()
        else
        {
            return;
        };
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

    /// 只更新动画帧已经包好的最外层透明度，静态帧和相同采样值均不触发重绘。
    pub(crate) fn set_leading_opacity(&mut self, value: f32) -> bool
    {
        if let Some(DrawCommand::PushOpacity { opacity }) = self.commands.first_mut()
            && *opacity != value
        {
            *opacity = value;
            return true;
        }
        false
    }

    /// 第 `index` 条指令的语义标签（没有标签或越界都返回 `None`）。
    pub fn tag_at(&self, index: usize) -> Option<&str> { self.tags.get(index).and_then(|tag| tag.as_deref()) }

    /// 全部布局盒（诊断导出用）。
    pub fn boxes(&self) -> &[(String, Rect, f32)] { &self.boxes }

    /// 标注实际布局容器的继承样式，不生成多余的文字绘制指令。
    pub fn note_text_style(&mut self, key: &str, size: f32, weight: u16, color: Color) { self.text_styles.push((key.into(), size, weight, color)); }
    pub fn text_style(&self, key: &str) -> Option<(f32, u16, Color)> { self.text_styles.iter().find(|s| s.0 == key).map(|s| (s.1, s.2, s.3)) }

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

    /// 局部提交不重放远处图标与文字。保留裁剪/透明度栈，描边和抗锯齿外扩后再剔除。
    pub(super) fn patch(&self, area: Rect) -> Self
    {
        let mut list = Self::new();
        let mut clip = area;
        let mut stack: Vec<(&DrawCommand, Rect)> = Vec::new();
        let mut emitted = 0;
        for cmd in &self.commands
        {
            match cmd
            {
                DrawCommand::PushClip { rect } =>
                {
                    stack.push((cmd, clip));
                    clip = intersection(clip, *rect);
                    continue;
                }
                DrawCommand::PushOpacity { .. } =>
                {
                    stack.push((cmd, clip));
                    continue;
                }
                DrawCommand::PopClip | DrawCommand::PopOpacity =>
                {
                    if emitted == stack.len() && emitted > 0
                    {
                        list.push(cmd.clone());
                        emitted -= 1;
                    }
                    if let Some((_, parent)) = stack.pop()
                    {
                        clip = parent;
                    }
                    continue;
                }
                _ => (),
            }
            if clip.width <= 0. || clip.height <= 0.
            {
                continue;
            }
            if let Some(r) = command_rect(cmd)
            {
                let margin = match cmd
                {
                    DrawCommand::StrokeRoundRect { width, .. } | DrawCommand::StrokePolygon { width, .. } => width * 0.5 + 2.,
                    _ => 2.,
                };
                if r.right() + margin < clip.x || r.x - margin > clip.right() || r.bottom() + margin < clip.y || r.y - margin > clip.bottom()
                {
                    continue;
                }
            }
            // 遇到首条可见墨迹才创建其裁剪/透明组，空组不进入 D2D。
            for (push, _) in &stack[emitted..]
            {
                list.push((*push).clone());
            }
            emitted = stack.len();
            list.push(cmd.clone());
        }
        list
    }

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
                DrawCommand::CenteredCaption { rect, text, size, weight, color, align } => DrawCommand::CenteredCaption { rect: shift(rect), text: text.clone(), size: *size, weight: *weight, color: *color, align: *align },
                DrawCommand::TabularCaption { rect, text, size, weight, color, align } => DrawCommand::TabularCaption { rect: shift(rect), text: text.clone(), size: *size, weight: *weight, color: *color, align: *align },
                DrawCommand::PushClip { rect } => DrawCommand::PushClip { rect: shift(rect) },
                DrawCommand::PopClip => DrawCommand::PopClip,
                DrawCommand::PushOpacity { opacity } => DrawCommand::PushOpacity { opacity: *opacity },
                DrawCommand::PopOpacity => DrawCommand::PopOpacity,
                DrawCommand::Image { rect, image } => DrawCommand::Image { rect: shift(rect), image: image.clone() },
                // 源矩形是位图像素坐标，不随场景偏移。
                DrawCommand::ImageSlice { rect, image, source } => DrawCommand::ImageSlice { rect: shift(rect), image: image.clone(), source: *source },
            })
            .collect();
        // 语义注解随整体偏移同步平移，导出方拿到的仍是同一套坐标口径。
        let boxes = self.boxes.iter().map(|(key, rect, radius)| (key.clone(), shift(rect), *radius)).collect();
        Self { commands, blocks: self.blocks.clone(), tags: self.tags.clone(), boxes, text_styles: self.text_styles.clone(), groups: Vec::new() }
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

    use super::{Color, DrawCommand, DrawList, Rect, StackError, StackKind, TextAlign, dirty_region, dirty_regions};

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

    #[test]
    fn disjoint_widgets_and_clipped_list_edits_stay_local()
    {
        let viewport = Rect::new(0., 0., 800., 600.);
        let rect = |x| Rect::new(x, 10., 80., 40.);
        let frame = |more: bool| {
            let mut l = DrawList::new();
            for (i, x) in [10., 300., 600.].into_iter().enumerate()
            {
                l.push(DrawCommand::PushClip { rect: rect(x) });
                l.push(DrawCommand::PushOpacity { opacity: if more && i == 2 { 0.8 } else { 1. } });
                l.push(DrawCommand::FillRoundRect { rect: Rect::new(x, 10., 150., 50.), radius: 1., color: Color(0xffffffff) });
                if more && i == 0
                {
                    l.push(DrawCommand::Caption { rect: rect(x), text: "新增".into(), size: 13., weight: 400, color: Color(0xffffffff), align: TextAlign::Start });
                }
                l.push(DrawCommand::PopOpacity);
                l.push(DrawCommand::PopClip);
            }
            l
        };
        // 分开触发的局部变化均不应碰邻居。
        let a = frame(false);
        let mut b = a.clone();
        b.commands.insert(3, DrawCommand::FillRoundRect { rect: rect(10.), radius: 4., color: Color(0xffff00ff) });
        assert_eq!(dirty_regions(&a, &b, viewport), [rect(10.)]);
        let mut c = a.clone();
        c.commands[1] = DrawCommand::PushOpacity { opacity: 0.5 };
        c.commands[11] = DrawCommand::PushOpacity { opacity: 0.5 };
        let mut regions = dirty_regions(&a, &c, viewport);
        regions.sort_by(|a, b| a.x.total_cmp(&b.x));
        assert_eq!(regions, [rect(10.), rect(600.)]);
        assert_eq!(dirty_regions(&b, &a, viewport), [rect(10.)]);
        let widgets = |more: bool| {
            let mut list = DrawList::new();
            for (id, x) in [("collect", 10.), ("portal", 300.), ("weather", 600.)]
            {
                list.push(DrawCommand::PushClip { rect: rect(x) });
                list.push(DrawCommand::FillRoundRect { rect: rect(x), radius: 2., color: Color(0xffffffff) });
                if more && id != "portal"
                {
                    list.push(DrawCommand::Caption { rect: rect(x), text: id.into(), size: 12., weight: 400, color: Color(0xffffffff), align: TextAlign::Start });
                }
                list.push(DrawCommand::PopClip);
                list.finish_block(id);
            }
            list
        };
        let mut split = dirty_regions(&widgets(false), &widgets(true), viewport);
        split.sort_by(|a, b| a.x.total_cmp(&b.x));
        assert_eq!(split, [rect(10.), rect(600.)], "两张卡各增一行也不能连带重画中间门户");
    }

    /// 裁剪组没有内容时，改变其大小不影响已显示像素。
    #[test]
    fn empty_clip_groups_have_no_visible_damage()
    {
        let viewport = Rect::new(0., 0., 200., 200.);
        let mut before = DrawList::new();
        before.push(DrawCommand::PushClip { rect: Rect::new(0., 0., 50., 50.) });
        before.push(DrawCommand::PopClip);
        let mut after = DrawList::new();
        after.push(DrawCommand::PushClip { rect: Rect::new(0., 0., 80., 50.) });
        after.push(DrawCommand::PopClip);
        let (changed, region) = dirty_region(&before, &after, viewport);
        assert!(!changed);
        assert_eq!(region, None);
    }
}

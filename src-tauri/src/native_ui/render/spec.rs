//! 规格表（`desktop-tools/specs@1`）：旧 UI 夹具抽取的绘制规格，是原生布局与动画的只读输入。
//!
//! 边界：
//! - **只读**：只解析、不产生几何、不改绘制；绘制仍走现有 `Layout` 结构体；
//! - **来源**：`build/reference/specs/<屏幕>.json`，由 `node scripts/旧UI夹具.mjs` 写出（不入库）；
//!   当前两屏——围栏只取标题区、收集箱只取折叠态；
//! - **结构**：`semantic[].style` 是 CSSOM 字符串（布局、文字、底色与动效），`validation[].rect` 是
//!   相对格子外框左上角的 DIP 矩形；两者按 `key` + `index` 关联，元素不存在时两值都为 `null`；
//! - **消费方**：`diag::spec_diff` 用它做几何对账；布局（taffy）与动画单元从这里取参数，
//!   不在各自模块里另抄一份常量。

use std::path::{Path, PathBuf};

use serde::Deserialize;

/// 规格表格式标识；读到的 `schema` 不是它就判失败，避免把别的 JSON 当规格表。
pub const SCHEMA: &str = "desktop-tools/specs@1";

/// 一屏一文件的规格表。
#[derive(Clone, Debug, Deserialize)]
pub struct SpecTable
{
    /// 格式标识，必须是 [`SCHEMA`]。
    pub schema: String,
    /// 屏幕标识：`fence` / `collect-box`。
    pub screen: String,
    /// 变体（尺寸 × 状态 × 主题 × DPI）。
    #[serde(default)]
    pub captures: Vec<SpecCapture>,
}

/// 一个变体：样式表与校验矩形按 `key` + `index` 一一对应。
#[derive(Clone, Debug, Deserialize)]
pub struct SpecCapture
{
    /// 变体维度。
    pub variant: SpecVariant,
    /// 元素绘制样式（CSSOM 字符串）。
    #[serde(default)]
    pub semantic: Vec<SemanticEntry>,
    /// 元素矩形（旧 UI 实测，DIP）。
    #[serde(default)]
    pub validation: Vec<ValidationEntry>,
}

impl SpecCapture
{
    /// 取元素矩形：元素在旧 UI 里不存在时为 `None`（`rect` 为 `null`）。
    pub fn rect_of(&self, key: &str, index: u32) -> Option<SpecRect> { self.validation.iter().find(|entry| entry.key == key && entry.index == index).and_then(|entry| entry.rect) }

    /// 取元素样式：元素在旧 UI 里不存在时为 `None`（`style` 为 `null`）。
    pub fn style_of(&self, key: &str, index: u32) -> Option<&SpecStyle> { self.semantic.iter().find(|entry| entry.key == key && entry.index == index).and_then(|entry| entry.style.as_ref()) }
}

/// 变体维度；与几何导出的 `variant` 同构，用来配对两个文件的 capture。
#[derive(Clone, Debug, Deserialize)]
pub struct SpecVariant
{
    /// 尺寸标识（`宽` / `窄` / `完整` / …）。
    pub size: String,
    /// 格子宽（DIP）。
    pub width: f64,
    /// 格子高（DIP）。
    pub height: f64,
    /// 主题：`dark` / `light`。
    pub theme: String,
    /// DPI 缩放（只改光栅）。
    pub dpi: f64,
    /// 状态标识。
    pub state: String,
}

impl SpecVariant
{
    /// 变体标识：两侧按同一串字符串配对，避免各自定义比较顺序。
    pub fn id(&self) -> String { variant_id(&self.size, self.width, self.height, &self.state, &self.theme, self.dpi) }
}

/// 变体标识：尺寸 + 格子宽高 + 状态 + 主题 + DPI，规格表与几何导出共用这一个拼法。
pub fn variant_id(size: &str, width: f64, height: f64, state: &str, theme: &str, dpi: f64) -> String { format!("{size}|{}x{}|{state}|{theme}|{}", number_label(width), number_label(height), number_label(dpi)) }

/// 数值标签：整数不带小数点，其余保留两位小数；只用于配对与报告，不参与几何计算。
pub fn number_label(value: f64) -> String
{
    if (value - value.round()).abs() < 1e-9
    {
        format!("{}", value.round() as i64)
    }
    else
    {
        let text = format!("{value:.2}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    }
}

/// 一个元素的样式条目；元素不存在时 `style` 为 `None`。
#[derive(Clone, Debug, Deserialize)]
pub struct SemanticEntry
{
    /// 清单键。
    pub key: String,
    /// 同名多项的下标（0 起）。
    #[serde(default)]
    pub index: u32,
    /// 绘制样式。
    #[serde(default)]
    pub style: Option<SpecStyle>,
}

/// 一个元素的校验矩形；元素不存在时 `rect` 为 `None`。
#[derive(Clone, Debug, Deserialize)]
pub struct ValidationEntry
{
    /// 清单键。
    pub key: String,
    /// 同名多项的下标（0 起）。
    #[serde(default)]
    pub index: u32,
    /// 元素矩形。
    #[serde(default)]
    pub rect: Option<SpecRect>,
}

/// 元素矩形（DIP，原点为格子外框左上角）。
#[derive(Clone, Copy, Debug, PartialEq, Deserialize)]
pub struct SpecRect
{
    /// 左。
    pub x: f64,
    /// 上。
    pub y: f64,
    /// 宽。
    pub width: f64,
    /// 高。
    pub height: f64,
}

/// 元素绘制样式：原样保留 CSSOM 字符串，解析放在访问器里（单位、简写、复合值都按 CSS 规则处理）。
#[derive(Clone, Debug, Default, Deserialize)]
pub struct SpecStyle
{
    /// `display` 原值。
    pub display: Option<String>,
    /// `flex-direction` 原值。
    #[serde(rename = "flex-direction")]
    pub flex_direction: Option<String>,
    /// `gap` 原值。
    pub gap: Option<String>,
    /// `padding` 原值（CSS 简写，1–4 个长度）。
    pub padding: Option<String>,
    /// `align-items` 原值。
    #[serde(rename = "align-items")]
    pub align_items: Option<String>,
    /// `font-size` 原值（如 `13px`）。
    #[serde(rename = "font-size")]
    pub font_size: Option<String>,
    /// `line-height` 原值（如 `19.5px` 或 `normal`）。
    #[serde(rename = "line-height")]
    pub line_height: Option<String>,
    /// `font-weight` 原值（如 `650`）。
    #[serde(rename = "font-weight")]
    pub font_weight: Option<String>,
    /// `border-radius` 原值（如 `3px`）。
    #[serde(rename = "border-radius")]
    pub border_radius: Option<String>,
    /// `opacity` 原值（如 `0.78`）。
    pub opacity: Option<String>,
    /// `background` 复合值（形如 `rgba(...) none repeat ...`）。
    pub background: Option<String>,
    /// `transition` 复合值（逗号分隔的多段）。
    pub transition: Option<String>,
    /// `animation` 复合值（逗号分隔的多段）。
    pub animation: Option<String>,
    /// `transition-timing-function`（与 `transition` 分段一一对应时优先用它）。
    #[serde(rename = "transition-timing-function")]
    pub transition_timing_function: Option<String>,
    /// `animation-timing-function`（与 `animation` 分段一一对应时优先用它）。
    #[serde(rename = "animation-timing-function")]
    pub animation_timing_function: Option<String>,
}

/// CSS 显示类型：布局按它选 flex / grid / block 分支。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Display
{
    /// `grid`。
    Grid,
    /// `flex`。
    Flex,
    /// `block`。
    Block,
    /// `flow-root`：块级容器，消除外边距折叠。
    FlowRoot,
    /// `none`：不参与布局。
    None,
    /// 其它值原样保留（`inline`、`inline-block` 等暂不消费）。
    Other(String),
}

/// 主轴方向。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FlexDirection
{
    /// `row`。
    Row,
    /// `column`。
    Column,
    /// `row-reverse`。
    RowReverse,
    /// `column-reverse`。
    ColumnReverse,
    /// 其它值原样保留。
    Other(String),
}

/// 交叉轴对齐。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AlignItems
{
    /// `normal`（等同 `stretch` 但不拉伸替换元素）。
    Normal,
    /// `center`。
    Center,
    /// `start` / `flex-start`。
    Start,
    /// `end` / `flex-end`。
    End,
    /// `stretch`。
    Stretch,
    /// `baseline`。
    Baseline,
    /// 其它值原样保留。
    Other(String),
}

/// 四边长度（DIP）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Edges
{
    /// 上。
    pub top: f64,
    /// 右。
    pub right: f64,
    /// 下。
    pub bottom: f64,
    /// 左。
    pub left: f64,
}

/// 动效时间函数。
#[derive(Clone, Debug, PartialEq)]
pub enum TimingFunction
{
    /// `ease`。
    Ease,
    /// `linear`。
    Linear,
    /// `ease-in`。
    EaseIn,
    /// `ease-out`。
    EaseOut,
    /// `ease-in-out`。
    EaseInOut,
    /// `step-start`。
    StepStart,
    /// `step-end`。
    StepEnd,
    /// `cubic-bezier(x1, y1, x2, y2)`。
    CubicBezier([f64; 4]),
    /// `steps(n, jump-term)`。
    Steps
    {
        count: u32, jump: String
    },
    /// 其它值原样保留。
    Other(String),
}

/// 动效的一段：过渡属性（`transition`）或关键帧名（`animation`）＋时长、延迟、曲线。
#[derive(Clone, Debug, PartialEq)]
pub struct MotionSegment
{
    /// `transition` 的属性名，或 `animation` 的关键帧名。
    pub target: String,
    /// 时长（毫秒）。
    pub duration_ms: f64,
    /// 延迟（毫秒）。
    pub delay_ms: f64,
    /// 时间函数。
    pub timing: TimingFunction,
}

impl SpecStyle
{
    /// 字号（PX）。
    pub fn font_size_px(&self) -> Option<f64> { self.font_size.as_deref().and_then(parse_px) }

    /// 字重（400 / 650 这类整数）。
    pub fn font_weight_value(&self) -> Option<u16> { self.font_weight.as_deref().and_then(parse_font_weight) }

    /// 圆角（DIP）：CSS 简写取第一个长度。
    pub fn border_radius_dip(&self) -> Option<f64> { self.border_radius.as_deref().and_then(first_px) }

    /// 不透明度（0–1）。
    pub fn opacity_value(&self) -> Option<f64> { self.opacity.as_deref().and_then(parse_number) }

    /// 底色 `#RRGGBBAA`；透明（alpha 为 0）与解析不了都返回 `None`。
    pub fn background_color(&self) -> Option<String> { self.background.as_deref().and_then(parse_css_color) }

    /// 显示类型；没有 `display` 时按 `block` 处理（CSS 初始值 `inline` 只出现在行内元素上）。
    pub fn display_mode(&self) -> Display
    {
        let value = self.display.as_deref().unwrap_or("block").trim().to_ascii_lowercase();
        match value.as_str()
        {
            "grid" => Display::Grid,
            "flex" => Display::Flex,
            "block" => Display::Block,
            "flow-root" => Display::FlowRoot,
            "none" => Display::None,
            other => Display::Other(other.to_string()),
        }
    }

    /// 主轴方向；没有 `flex-direction` 时返回 `None`（flex 初始值是 `row`，由调用方决定是否兜底）。
    pub fn flex_direction_mode(&self) -> Option<FlexDirection>
    {
        let value = self.flex_direction.as_deref()?.trim().to_ascii_lowercase();
        Some(match value.as_str()
        {
            "row" => FlexDirection::Row,
            "column" => FlexDirection::Column,
            "row-reverse" => FlexDirection::RowReverse,
            "column-reverse" => FlexDirection::ColumnReverse,
            other => FlexDirection::Other(other.to_string()),
        })
    }

    /// 交叉轴对齐；`normal` 与缺省都按 `Normal` 处理。
    pub fn align_items_mode(&self) -> AlignItems
    {
        let value = self.align_items.as_deref().unwrap_or("normal").trim().to_ascii_lowercase();
        match value.as_str()
        {
            "normal" => AlignItems::Normal,
            "center" => AlignItems::Center,
            "start" | "flex-start" => AlignItems::Start,
            "end" | "flex-end" => AlignItems::End,
            "stretch" => AlignItems::Stretch,
            "baseline" => AlignItems::Baseline,
            other => AlignItems::Other(other.to_string()),
        }
    }

    /// 行/列间距（DIP）：`2px` 两轴相同，`6px 2px` 依次是行、列；`normal` 视为 0。
    pub fn gap_dip(&self) -> Option<(f64, f64)>
    {
        let value = self.gap.as_deref()?.trim();
        if value.is_empty() || value.eq_ignore_ascii_case("normal")
        {
            return Some((0.0, 0.0));
        }
        let values: Vec<f64> = value.split_whitespace().filter_map(parse_px).collect();
        match values.as_slice()
        {
            [both] => Some((*both, *both)),
            [row, column] => Some((*row, *column)),
            _ => None,
        }
    }

    /// 内边距（DIP）：按 CSS 简写 1–4 个长度展开成四边。
    pub fn padding_dip(&self) -> Option<Edges>
    {
        let value = self.padding.as_deref()?.trim();
        if value.is_empty()
        {
            return Some(Edges { top: 0.0, right: 0.0, bottom: 0.0, left: 0.0 });
        }
        let values: Vec<f64> = value.split_whitespace().filter_map(parse_px).collect();
        match values.as_slice()
        {
            [all] => Some(Edges { top: *all, right: *all, bottom: *all, left: *all }),
            [vertical, horizontal] => Some(Edges { top: *vertical, right: *horizontal, bottom: *vertical, left: *horizontal }),
            [top, horizontal, bottom] => Some(Edges { top: *top, right: *horizontal, bottom: *bottom, left: *horizontal }),
            [top, right, bottom, left] => Some(Edges { top: *top, right: *right, bottom: *bottom, left: *left }),
            _ => None,
        }
    }

    /// 行高（PX）；`normal` 与解析不了都返回 `None`，由绘制侧按字号兜底。
    pub fn line_height_px(&self) -> Option<f64>
    {
        let value = self.line_height.as_deref()?.trim();
        if value.eq_ignore_ascii_case("normal")
        {
            return None;
        }
        parse_px(value)
    }

    /// `transition` 分段；`all` 这类零时长声明也保留，交调用方判断是否生效。
    pub fn transitions(&self) -> Vec<MotionSegment>
    {
        let values = motion_timing_list(self.transition_timing_function.as_deref());
        parse_motion(self.transition.as_deref(), &values)
    }

    /// `animation` 分段；`none` 表示没有动画。
    pub fn animations(&self) -> Vec<MotionSegment>
    {
        let values = motion_timing_list(self.animation_timing_function.as_deref());
        parse_motion(self.animation.as_deref(), &values).into_iter().filter(|segment| !segment.target.eq_ignore_ascii_case("none")).collect()
    }
}

/// 读取规格表：`path` 可以是单个文件，也可以是只读目录（取其中的 `*.json`，按文件名排序）。
pub fn read_tables(path: &Path) -> Result<Vec<SpecTable>, String>
{
    if path.is_dir()
    {
        let mut files: Vec<PathBuf> = std::fs::read_dir(path).map_err(|error| format!("规格表目录读取失败（{}）：{error}", path.display()))?.filter_map(|entry| entry.ok().map(|entry| entry.path())).filter(|file| file.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("json"))).collect();
        files.sort();
        if files.is_empty()
        {
            return Err(format!("规格表目录里没有 *.json（{}）", path.display()));
        }
        files.iter().map(|file| read_table(file)).collect()
    }
    else
    {
        read_table(path).map(|table| vec![table])
    }
}

/// 读取并校验单个规格表文件。
pub fn read_table(path: &Path) -> Result<SpecTable, String>
{
    let text = std::fs::read_to_string(path).map_err(|error| format!("规格表读取失败（{}）：{error}", path.display()))?;
    let table: SpecTable = serde_json::from_str(&text).map_err(|error| format!("规格表解析失败（{}）：{error}", path.display()))?;
    if table.schema != SCHEMA
    {
        return Err(format!("规格表格式不符（{}）：期望 {SCHEMA}，实际 {}", path.display(), table.schema));
    }
    if table.screen.is_empty()
    {
        return Err(format!("规格表缺少屏幕标识（{}）", path.display()));
    }
    Ok(table)
}

/// `13px` → `13`；不带 `px` 或不是数值返回 `None`。
fn parse_px(value: &str) -> Option<f64>
{
    let trimmed = value.trim();
    trimmed.strip_suffix("px").and_then(parse_number)
}

/// CSS 简写里的第一个长度：`6px 6px 0 0` → `6`。
fn first_px(value: &str) -> Option<f64> { value.split_whitespace().next().and_then(parse_px) }

/// `normal` → 400、`bold` → 700，其余按整数解析。
fn parse_font_weight(value: &str) -> Option<u16>
{
    match value.trim()
    {
        "normal" => Some(400),
        "bold" => Some(700),
        other => other.parse::<f64>().ok().filter(|weight| *weight > 0.0 && *weight <= 1000.0).map(|weight| weight.round() as u16),
    }
}

/// 纯数字字符串 → `f64`。
fn parse_number(value: &str) -> Option<f64> { value.trim().parse::<f64>().ok().filter(|number| number.is_finite()) }

/// CSS 时间 → 毫秒：`0.18s` → 180，`180ms` → 180。
fn parse_time_ms(value: &str) -> Option<f64>
{
    let trimmed = value.trim();
    if let Some(number) = trimmed.strip_suffix("ms").and_then(parse_number)
    {
        return Some(number);
    }
    trimmed.strip_suffix('s').and_then(parse_number).map(|seconds| seconds * 1000.0)
}

/// CSS 颜色 → `#RRGGBBAA`：只认 `rgb()` / `rgba()` / `#RRGGBB` / `#RRGGBBAA`。
///
/// 口径与旧 UI 夹具一致：alpha 为 0 视为透明（返回 `None`），不是「黑色」。
fn parse_css_color(value: &str) -> Option<String>
{
    if let Some(start) = value.find("rgba(").or_else(|| value.find("rgb("))
    {
        let body = &value[start..];
        let inside = body.split_once('(')?.1.split_once(')')?.0;
        let parts: Vec<f64> = inside.split([',', ' ', '/']).filter(|part| !part.is_empty()).filter_map(parse_number).collect();
        if parts.len() < 3
        {
            return None;
        }
        let alpha = parts.get(3).copied().unwrap_or(1.0);
        if alpha <= 0.0
        {
            return None;
        }
        let channel = |number: f64| number.clamp(0.0, 255.0).round() as u8;
        return Some(format!("#{:02x}{:02x}{:02x}{:02x}", channel(parts[0]), channel(parts[1]), channel(parts[2]), channel(alpha * 255.0)));
    }
    let hex_start = value.find('#')?;
    let digits: String = value[hex_start + 1..].chars().take_while(char::is_ascii_hexdigit).collect();
    match digits.len()
    {
        6 => Some(format!("#{}ff", digits.to_ascii_lowercase())),
        8 => Some(format!("#{}", digits.to_ascii_lowercase())),
        _ => None,
    }
}

/// 按顶层逗号切分：括号里的逗号（`cubic-bezier(...)`）不切。
fn split_top_level(value: &str, separator: char) -> Vec<String>
{
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    for character in value.chars()
    {
        match character
        {
            '(' =>
            {
                depth += 1;
                current.push(character);
            }
            ')' =>
            {
                depth = depth.saturating_sub(1);
                current.push(character);
            }
            _ if character == separator && depth == 0 =>
            {
                parts.push(current.trim().to_string());
                current.clear();
            }
            _ => current.push(character),
        }
    }
    parts.push(current.trim().to_string());
    parts.into_iter().filter(|part| !part.is_empty()).collect()
}

/// 按顶层空白切分：括号里的空白（`cubic-bezier(0.2, 0, 0, 1)`）不切。
fn split_whitespace_top_level(value: &str) -> Vec<String>
{
    let mut parts = Vec::new();
    let mut current = String::new();
    let mut depth = 0usize;
    for character in value.chars()
    {
        match character
        {
            '(' =>
            {
                depth += 1;
                current.push(character);
            }
            ')' =>
            {
                depth = depth.saturating_sub(1);
                current.push(character);
            }
            _ if character.is_whitespace() && depth == 0 =>
            {
                if !current.is_empty()
                {
                    parts.push(std::mem::take(&mut current));
                }
            }
            _ => current.push(character),
        }
    }
    if !current.is_empty()
    {
        parts.push(current);
    }
    parts
}

/// 解析单段时间函数；认不出返回 `None`（当作普通词，可能是属性名或关键帧名）。
fn parse_timing_function(value: &str) -> Option<TimingFunction>
{
    let lower = value.trim().to_ascii_lowercase();
    Some(match lower.as_str()
    {
        "ease" => TimingFunction::Ease,
        "linear" => TimingFunction::Linear,
        "ease-in" => TimingFunction::EaseIn,
        "ease-out" => TimingFunction::EaseOut,
        "ease-in-out" => TimingFunction::EaseInOut,
        "step-start" => TimingFunction::StepStart,
        "step-end" => TimingFunction::StepEnd,
        _ =>
        {
            if let Some(inside) = lower.strip_prefix("cubic-bezier(").and_then(|rest| rest.strip_suffix(')'))
            {
                let values: Vec<f64> = inside.split(',').filter_map(parse_number).collect();
                return match values.as_slice()
                {
                    [x1, y1, x2, y2] => Some(TimingFunction::CubicBezier([*x1, *y1, *x2, *y2])),
                    _ => Some(TimingFunction::Other(lower)),
                };
            }
            if let Some(inside) = lower.strip_prefix("steps(").and_then(|rest| rest.strip_suffix(')'))
            {
                let parts: Vec<&str> = inside.split(',').map(str::trim).collect();
                let count = parts.first().and_then(|count| count.parse::<u32>().ok());
                return match count
                {
                    Some(count) => Some(TimingFunction::Steps { count, jump: parts.get(1).copied().unwrap_or("").to_string() }),
                    None => Some(TimingFunction::Other(lower)),
                };
            }
            return None;
        }
    })
}

/// `transition-timing-function` / `animation-timing-function` 的分段列表（与主分段同序）。
fn motion_timing_list(value: Option<&str>) -> Vec<TimingFunction> { value.map(|value| split_top_level(value, ',').iter().filter_map(|segment| parse_timing_function(segment)).collect()).unwrap_or_default() }

/// 解析 `transition` / `animation` 复合值：每段 = 名称 + 时长 + 延迟 + 时间函数。
///
/// CSS 简写里时间函数可以出现在任意位置，所以按 token 分类而不是按位置取；括号内的逗号与空白
/// 由 [`split_top_level`] / [`split_whitespace_top_level`] 保护。`timing_list` 是配套的
/// `*-timing-function` 分段：主分段里没写曲线时按序补上。
fn parse_motion(value: Option<&str>, timing_list: &[TimingFunction]) -> Vec<MotionSegment>
{
    let Some(value) = value
    else
    {
        return Vec::new();
    };
    let segments = split_top_level(value, ',');
    segments
        .iter()
        .enumerate()
        .map(|(index, segment)| {
            let mut target = String::new();
            let mut times = Vec::new();
            let mut timing = None;
            for token in split_whitespace_top_level(segment)
            {
                if let Some(milliseconds) = parse_time_ms(&token)
                {
                    times.push(milliseconds);
                }
                else if let Some(function) = parse_timing_function(&token)
                {
                    timing = Some(function);
                }
                else if target.is_empty()
                {
                    target = token;
                }
            }
            let delay_ms = times.get(1).copied().unwrap_or(0.0);
            let timing = timing.or_else(|| timing_list.get(index).cloned()).unwrap_or(TimingFunction::Ease);
            MotionSegment { target, duration_ms: times.first().copied().unwrap_or(0.0), delay_ms, timing }
        })
        .collect()
}

#[cfg(test)]
#[path = "spec.test.rs"]
mod tests;

//! 规格表对账：把规格表（`desktop-tools/specs@1`）与原生几何导出（`desktop-tools/geometry@1`）逐项比对。
//!
//! 边界：
//! - **只读两份 JSON**：不改绘制、不开窗、不读用户数据；
//! - **口径**：容差与屏幕中文名取自共享清单 `scripts/几何元素清单.json`（单一来源，不在代码里另抄一份）；
//!   位置 / 尺寸 / 圆角 ±容差 DIP，字号 / 字重 / 颜色精确；不透明度按两位小数比较；
//! - **单元**：一个单元 = 一屏规格表（当前两屏：围栏标题区、收集箱折叠态），按 `屏幕 + 变体` 配对；
//! - **退出码**：`0` 无差异、`1` 有差异、`2` 环境或解析失败（与其它取证脚本一致）。

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::spec::{self, SpecCapture, SpecStyle, SpecTable, SpecVariant};

/// 报告格式标识。
const REPORT_SCHEMA: &str = "desktop-tools/spec-diff@1";
/// 几何导出格式标识。
const GEOMETRY_SCHEMA: &str = "desktop-tools/geometry@1";
/// 共享清单：容差与屏幕中文名的唯一来源。
const CONTRACT: &str = include_str!("../../../../../scripts/几何元素清单.json");
/// 默认规格表目录（夹具产物，不入库）。
const DEFAULT_SPECS: &str = "build/reference/specs";
/// 默认几何导出。
const DEFAULT_GEOMETRY: &str = "build/geometry/native.json";
/// 默认差异报告。
const DEFAULT_OUT: &str = "build/reference/规格差异.json";
/// 控制台最多列出的差异条数。
const DEFAULT_LIMIT: usize = 20;
/// 不透明度比较容差：两侧都按两位小数落盘，只吸收四舍五入差。
const OPACITY_TOLERANCE: f64 = 0.01;

/// `--native-spec-diff` 的参数。
#[derive(Clone, Debug, Default)]
pub struct SpecDiffOptions
{
    /// 规格表路径（`--specs=`）：文件或目录；默认 [`DEFAULT_SPECS`]。
    pub specs: Option<PathBuf>,
    /// 几何导出路径（`--geometry=`）；默认 [`DEFAULT_GEOMETRY`]。
    pub geometry: Option<PathBuf>,
    /// 只对账这些屏（`--screen=`，可重复或逗号分隔）。
    pub screens: Vec<String>,
    /// 报告落盘路径（`--out=`）；默认 [`DEFAULT_OUT`]。
    pub out: Option<PathBuf>,
    /// 控制台列出的差异条数（`--limit=`）。
    pub limit: usize,
}

impl SpecDiffOptions
{
    /// 从命令行参数（不含程序名）解析；认不出的参数忽略，不给诊断入口增加严格性。
    pub fn parse<I: IntoIterator<Item = String>>(args: I) -> Self
    {
        let mut options = Self { limit: DEFAULT_LIMIT, ..Self::default() };
        for arg in args
        {
            if let Some(value) = arg.strip_prefix("--specs=")
            {
                options.specs = Some(PathBuf::from(value));
            }
            else if let Some(value) = arg.strip_prefix("--geometry=")
            {
                options.geometry = Some(PathBuf::from(value));
            }
            else if let Some(value) = arg.strip_prefix("--screen=")
            {
                options.screens.extend(value.split(',').map(str::trim).filter(|screen| !screen.is_empty()).map(str::to_string));
            }
            else if let Some(value) = arg.strip_prefix("--out=")
            {
                options.out = Some(PathBuf::from(value));
            }
            else if let Some(value) = arg.strip_prefix("--limit=")
            {
                if let Ok(limit) = value.parse::<usize>()
                {
                    options.limit = limit;
                }
            }
        }
        options
    }
}

/// 差异类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum FindingKind
{
    /// 规格表有该变体，几何导出没有。
    VariantMissing,
    /// 旧 UI 绘制了该元素，原生没有。
    ElementMissing,
    /// 旧 UI 没有该元素，原生画了。
    ElementUnexpected,
    /// 左边界不一致。
    RectX,
    /// 上边界不一致。
    RectY,
    /// 宽不一致。
    RectWidth,
    /// 高不一致。
    RectHeight,
    /// 字号不一致。
    FontSize,
    /// 字重不一致。
    FontWeight,
    /// 圆角不一致。
    BorderRadius,
    /// 不透明度不一致。
    Opacity,
    /// 底色不一致。
    Background,
}

impl FindingKind
{
    /// 报告里的稳定键（按元素与类别聚合时使用）。
    fn slug(self) -> &'static str
    {
        match self
        {
            Self::VariantMissing => "variantMissing",
            Self::ElementMissing => "elementMissing",
            Self::ElementUnexpected => "elementUnexpected",
            Self::RectX => "rectX",
            Self::RectY => "rectY",
            Self::RectWidth => "rectWidth",
            Self::RectHeight => "rectHeight",
            Self::FontSize => "fontSize",
            Self::FontWeight => "fontWeight",
            Self::BorderRadius => "borderRadius",
            Self::Opacity => "opacity",
            Self::Background => "background",
        }
    }

    /// 控制台用的中文说明。
    fn label(self) -> &'static str
    {
        match self
        {
            Self::VariantMissing => "变体缺失",
            Self::ElementMissing => "未绘制",
            Self::ElementUnexpected => "多余元素",
            Self::RectX => "左边界",
            Self::RectY => "上边界",
            Self::RectWidth => "宽",
            Self::RectHeight => "高",
            Self::FontSize => "字号",
            Self::FontWeight => "字重",
            Self::BorderRadius => "圆角",
            Self::Opacity => "不透明度",
            Self::Background => "底色",
        }
    }
}

/// 差异报告：每条差异只报一项，便于按类别聚合出还原清单。
#[derive(Clone, Debug, Serialize)]
pub struct SpecDiffReport
{
    /// 格式标识。
    pub schema: &'static str,
    /// 规格表来源。
    pub specs: String,
    /// 几何导出来源。
    pub geometry: String,
    /// 本次使用的容差（来自共享清单）。
    pub tolerance: Tolerance,
    /// 每个单元的统计。
    pub units: Vec<UnitReport>,
    /// 全部差异。
    pub findings: Vec<Finding>,
    /// 不参与对账的元素（旧 UI 不可见或被格子裁掉），只说明理由，不当差异。
    pub excluded: Vec<ExcludedEntry>,
    /// 合计。
    pub summary: Summary,
}

/// 对账容差：与共享清单「容差」一一对应。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tolerance
{
    /// 位置（DIP）。
    pub position_dip: f64,
    /// 尺寸（DIP）。
    pub size_dip: f64,
    /// 圆角（DIP）。
    pub radius_dip: f64,
    /// 字号（PX）。
    pub font_size_px: f64,
    /// 字重。
    pub font_weight: f64,
    /// 颜色（精确比较，恒为 0）。
    pub color: f64,
}

/// 一个单元的统计。
#[derive(Clone, Debug, Serialize)]
pub struct UnitReport
{
    /// 屏幕标识。
    pub screen: String,
    /// 屏幕中文名（来自共享清单）。
    pub name: String,
    /// 配对到的变体数。
    pub captures: usize,
    /// 比对的元素项数。
    pub checks: usize,
    /// 差异条数。
    pub findings: usize,
    /// 不参与对账的元素数。
    pub excluded: usize,
}

/// 不参与对账的元素：在旧 UI 里不可见或被格子外框裁掉，没有可见目标可比。
#[derive(Clone, Debug, Serialize)]
pub struct ExcludedEntry
{
    /// 屏幕标识。
    pub screen: String,
    /// 变体（尺寸 / 状态 / 主题 / DPI）。
    pub variant: VariantReport,
    /// 元素键。
    pub key: String,
    /// 同名多项的下标。
    pub index: u32,
    /// 排除理由。
    pub reason: &'static str,
}

/// 一条差异。
#[derive(Clone, Debug, Serialize)]
pub struct Finding
{
    /// 屏幕标识。
    pub screen: String,
    /// 变体（尺寸 / 状态 / 主题 / DPI）。
    pub variant: VariantReport,
    /// 元素键。
    pub key: String,
    /// 同名多项的下标。
    pub index: u32,
    /// 差异类别。
    pub kind: String,
    /// 规格表一侧的值（旧 UI 实测）。
    pub expected: Value,
    /// 几何导出一侧的值（原生绘制）。
    pub actual: Value,
}

/// 差异里的变体标识。
#[derive(Clone, Debug, Serialize)]
pub struct VariantReport
{
    /// 尺寸标识。
    pub size: String,
    /// 状态标识。
    pub state: String,
    /// 主题。
    pub theme: String,
    /// DPI 标签。
    pub dpi: String,
}

/// 合计。
#[derive(Clone, Debug, Serialize)]
pub struct Summary
{
    /// 单元数。
    pub units: usize,
    /// 变体数。
    pub captures: usize,
    /// 比对项数。
    pub checks: usize,
    /// 差异条数。
    pub findings: usize,
    /// 不参与对账的元素数。
    pub excluded: usize,
    /// 按类别聚合的差异数。
    #[serde(rename = "byKind")]
    pub by_kind: BTreeMap<String, usize>,
}

/// 几何导出（只读视图）：只取对账用到的字段，不改几何导出的类型。
#[derive(Debug, Deserialize)]
struct GeometryDump
{
    /// 格式标识。
    #[serde(default)]
    schema: String,
    /// 全部 capture。
    #[serde(default)]
    captures: Vec<GeometryCaptureView>,
}

/// 几何导出的一个 capture。
#[derive(Debug, Deserialize)]
struct GeometryCaptureView
{
    /// 屏幕标识。
    screen: String,
    /// 变体维度。
    variant: GeometryVariantView,
    /// 元素条目。
    #[serde(default)]
    elements: Vec<GeometryElementView>,
}

/// 几何导出的变体维度。
#[derive(Debug, Deserialize)]
struct GeometryVariantView
{
    /// 尺寸标识。
    size: String,
    /// 格子宽（DIP）。
    width: f64,
    /// 格子高（DIP）。
    height: f64,
    /// 主题。
    theme: String,
    /// DPI 缩放。
    dpi: f64,
    /// 状态标识。
    state: String,
}

impl GeometryVariantView
{
    /// 变体标识：与规格表同一拼法（`spec::variant_id`）。
    fn id(&self) -> String { spec::variant_id(&self.size, self.width, self.height, &self.state, &self.theme, self.dpi) }
}

/// 几何导出的一个元素。
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct GeometryElementView
{
    /// 清单键。
    key: String,
    /// 同名多项的下标。
    #[serde(default)]
    index: u32,
    /// 原生当前是否绘制。
    #[serde(default)]
    present: bool,
    /// 元素矩形。
    #[serde(default)]
    rect: Option<RectView>,
    /// 字号。
    #[serde(default)]
    font_size: Option<f64>,
    /// 字重。
    #[serde(default)]
    font_weight: Option<u16>,
    /// 底色。
    #[serde(default)]
    background_color: Option<String>,
    /// 圆角。
    #[serde(default)]
    border_radius: Option<f64>,
    /// 不透明度。
    #[serde(default)]
    opacity: Option<f64>,
}

/// 几何导出里的元素矩形。
#[derive(Clone, Copy, Debug, Deserialize)]
struct RectView
{
    /// 左。
    x: f64,
    /// 上。
    y: f64,
    /// 宽。
    width: f64,
    /// 高。
    height: f64,
}

/// 控制台与报告共用的一个单元上下文：屏幕、变体与元素位置。
struct FindingContext<'a>
{
    /// 屏幕标识。
    screen: &'a str,
    /// 变体。
    variant: &'a SpecVariant,
}

impl FindingContext<'_>
{
    /// 追加一条差异。
    fn push(&self, findings: &mut Vec<Finding>, key: &str, index: u32, kind: FindingKind, expected: Value, actual: Value) { findings.push(Finding { screen: self.screen.to_string(), variant: variant_report(self.variant), key: key.to_string(), index, kind: kind.slug().to_string(), expected, actual }); }
}

/// 从共享清单读容差；清单缺项直接判失败，避免静默用错口径。
fn tolerance_from_contract(contract: &Value) -> Result<Tolerance, String>
{
    let tolerance = contract.get("容差").ok_or_else(|| "共享清单缺少「容差」".to_string())?;
    let read = |key: &str| tolerance.get(key).and_then(Value::as_f64).ok_or_else(|| format!("共享清单缺少「容差.{key}」"));
    Ok(Tolerance { position_dip: read("位置DIP")?, size_dip: read("尺寸DIP")?, radius_dip: read("圆角DIP")?, font_size_px: read("字号PX")?, font_weight: read("字重")?, color: read("颜色")? })
}

/// 屏幕中文名；清单里没有就用标识本身。
fn screen_name(contract: &Value, screen: &str) -> String { contract.get("屏幕").and_then(|screens| screens.get(screen)).and_then(|entry| entry.get("名称")).and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| screen.to_string()) }

/// 逐单元对账，产出报告；不写盘、不打印，方便测试直接断言。
pub fn build_report(options: &SpecDiffOptions) -> Result<SpecDiffReport, String>
{
    let contract: Value = serde_json::from_str(CONTRACT).map_err(|error| format!("共享几何元素清单解析失败：{error}"))?;
    let tolerance = tolerance_from_contract(&contract)?;
    let specs_path = options.specs.clone().unwrap_or_else(|| PathBuf::from(DEFAULT_SPECS));
    let geometry_path = options.geometry.clone().unwrap_or_else(|| PathBuf::from(DEFAULT_GEOMETRY));
    let mut tables = spec::read_tables(&specs_path)?;
    if !options.screens.is_empty()
    {
        for screen in &options.screens
        {
            if !tables.iter().any(|table| &table.screen == screen)
            {
                return Err(format!("规格表里没有该屏：{screen}（来源 {}）", specs_path.display()));
            }
        }
        tables.retain(|table| options.screens.contains(&table.screen));
    }
    tables.sort_by(|left, right| left.screen.cmp(&right.screen));
    let geometry_text = std::fs::read_to_string(&geometry_path).map_err(|error| format!("几何导出读取失败（{}）：{error}", geometry_path.display()))?;
    let geometry: GeometryDump = serde_json::from_str(&geometry_text).map_err(|error| format!("几何导出解析失败（{}）：{error}", geometry_path.display()))?;
    if geometry.schema != GEOMETRY_SCHEMA
    {
        return Err(format!("几何导出格式不符（{}）：期望 {GEOMETRY_SCHEMA}，实际 {}", geometry_path.display(), geometry.schema));
    }
    // 按「屏幕 + 变体」建索引：两侧的变体标识是同一口径的字符串。
    let mut index: BTreeMap<(String, String), &GeometryCaptureView> = BTreeMap::new();
    for capture in &geometry.captures
    {
        index.insert((capture.screen.clone(), capture.variant.id()), capture);
    }
    let mut units = Vec::with_capacity(tables.len());
    let mut findings = Vec::new();
    let mut excluded = Vec::new();
    let mut total_checks = 0usize;
    for table in &tables
    {
        let mut unit = UnitReport { screen: table.screen.clone(), name: screen_name(&contract, &table.screen), captures: 0, checks: 0, findings: 0, excluded: 0 };
        for capture in &table.captures
        {
            let before = findings.len();
            let before_excluded = excluded.len();
            let checks = diff_capture(table, capture, index.get(&(table.screen.clone(), capture.variant.id())).copied(), &tolerance, &mut findings, &mut excluded);
            unit.captures += 1;
            unit.checks += checks;
            unit.findings += findings.len() - before;
            unit.excluded += excluded.len() - before_excluded;
        }
        total_checks += unit.checks;
        units.push(unit);
    }
    // 按类别聚合：还原清单要的是「哪一类差多少条」，不是只有总数。
    let mut by_kind: BTreeMap<String, usize> = BTreeMap::new();
    for finding in &findings
    {
        *by_kind.entry(finding.kind.clone()).or_default() += 1;
    }
    let summary = Summary { units: units.len(), captures: units.iter().map(|unit| unit.captures).sum(), checks: total_checks, findings: findings.len(), excluded: excluded.len(), by_kind };
    Ok(SpecDiffReport { schema: REPORT_SCHEMA, specs: specs_path.display().to_string(), geometry: geometry_path.display().to_string(), tolerance, units, findings, excluded, summary })
}

/// 一个变体的对账：元素配对、矩形按容差、样式标量精确；返回比对项数。
///
/// 旧 UI 里不可见（`opacity: 0`）或被格子外框裁掉的元素没有可见目标，记进 `excluded` 而不当差异：
/// 折叠态下内容盒的子元素仍有布局盒，但格子把它们裁掉了，按几何比会得到整片假差异。
fn diff_capture(table: &SpecTable, capture: &SpecCapture, geometry: Option<&GeometryCaptureView>, tolerance: &Tolerance, findings: &mut Vec<Finding>, excluded: &mut Vec<ExcludedEntry>) -> usize
{
    let context = FindingContext { screen: &table.screen, variant: &capture.variant };
    let Some(geometry) = geometry
    else
    {
        // 变体在几何导出里不存在：这不是「元素差一点」，而是整块没画，单独报一条。
        context.push(findings, "", 0, FindingKind::VariantMissing, Value::Null, Value::Null);
        return 0;
    };
    let elements: BTreeMap<(&str, u32), &GeometryElementView> = geometry.elements.iter().map(|element| ((element.key.as_str(), element.index), element)).collect();
    // 被子裁掉与否以规格表里的 `frame` 为准：折叠态的格子外框会比矩阵声明的高度短，
    // 用变体尺寸会把「折叠后仍在框外」的内容也算进来。
    let (tile_width, tile_height) = capture.rect_of("frame", 0).map(|frame| (frame.x + frame.width, frame.y + frame.height)).unwrap_or((capture.variant.width, capture.variant.height));
    let mut checks = 0usize;
    for entry in &capture.semantic
    {
        let expected = capture.rect_of(&entry.key, entry.index);
        if let Some(reason) = exclusion_reason(expected, entry.style.as_ref(), tile_width, tile_height)
        {
            excluded.push(ExcludedEntry { screen: table.screen.clone(), variant: variant_report(&capture.variant), key: entry.key.clone(), index: entry.index, reason });
            continue;
        }
        checks += 1;
        let native = elements.get(&(entry.key.as_str(), entry.index)).filter(|element| element.present);
        let actual = native.and_then(|element| element.rect);
        match (expected, actual)
        {
            // 两侧都不存在：一致。
            (None, None) =>
            {}
            // 旧 UI 没有、原生画了：多余绘制。
            (None, Some(rect)) => context.push(findings, &entry.key, entry.index, FindingKind::ElementUnexpected, Value::Null, rect_value(rect.x, rect.y, rect.width, rect.height)),
            // 旧 UI 有、原生没画：还原清单里最常见的一类。
            (Some(rect), None) => context.push(findings, &entry.key, entry.index, FindingKind::ElementMissing, rect_value(rect.x, rect.y, rect.width, rect.height), Value::Null),
            (Some(rect), Some(actual)) =>
            {
                compare_rect(&context, findings, &entry.key, entry.index, rect, actual, tolerance);
                if let Some(element) = native
                {
                    compare_style(&context, findings, &entry.key, entry.index, entry.style.as_ref(), element, tolerance);
                }
            }
        }
    }
    checks
}

/// 排除理由：没有可见目标的可比元素不参与几何对账。
fn exclusion_reason(rect: Option<spec::SpecRect>, style: Option<&SpecStyle>, tile_width: f64, tile_height: f64) -> Option<&'static str>
{
    let rect = rect?;
    // 旧 UI 用 `opacity: 0` 隐藏（悬停工具列、折叠态视口）：它没有可见目标。
    if style.and_then(SpecStyle::opacity_value) == Some(0.0)
    {
        return Some("旧 UI 不可见（opacity: 0）");
    }
    // 完全落在格子外框之外：被格子自身裁掉，比几何只会得到假差异。
    let inside = rect.x + rect.width > 0.0 && rect.y + rect.height > 0.0 && rect.x < tile_width && rect.y < tile_height;
    (!inside).then_some("超出格子外框（被裁掉）")
}

/// 变体 → 报告字段。
fn variant_report(variant: &SpecVariant) -> VariantReport { VariantReport { size: variant.size.clone(), state: variant.state.clone(), theme: variant.theme.clone(), dpi: spec::number_label(variant.dpi) } }

/// 矩形四边逐项比较：位置与尺寸各用各自容差，超差才报。
fn compare_rect(context: &FindingContext<'_>, findings: &mut Vec<Finding>, key: &str, index: u32, expected: spec::SpecRect, actual: RectView, tolerance: &Tolerance)
{
    let axes = [(FindingKind::RectX, expected.x, actual.x, tolerance.position_dip), (FindingKind::RectY, expected.y, actual.y, tolerance.position_dip), (FindingKind::RectWidth, expected.width, actual.width, tolerance.size_dip), (FindingKind::RectHeight, expected.height, actual.height, tolerance.size_dip)];
    for (kind, expected, actual, allowed) in axes
    {
        if (expected - actual).abs() > allowed
        {
            context.push(findings, key, index, kind, number_value(expected), number_value(actual));
        }
    }
}

/// 样式标量比较：字号 / 字重 / 圆角 / 不透明度 / 底色。
fn compare_style(context: &FindingContext<'_>, findings: &mut Vec<Finding>, key: &str, index: u32, style: Option<&SpecStyle>, element: &GeometryElementView, tolerance: &Tolerance)
{
    let Some(style) = style
    else
    {
        return;
    };
    if let (Some(expected), Some(actual)) = (style.font_size_px(), element.font_size)
        && (expected - actual).abs() > tolerance.font_size_px
    {
        context.push(findings, key, index, FindingKind::FontSize, number_value(expected), number_value(actual));
    }
    if let (Some(expected), Some(actual)) = (style.font_weight_value(), element.font_weight)
        && (f64::from(expected) - f64::from(actual)).abs() > tolerance.font_weight
    {
        context.push(findings, key, index, FindingKind::FontWeight, number_value(f64::from(expected)), number_value(f64::from(actual)));
    }
    if let (Some(expected), Some(actual)) = (style.border_radius_dip(), element.border_radius)
        && (expected - actual).abs() > tolerance.radius_dip
    {
        context.push(findings, key, index, FindingKind::BorderRadius, number_value(expected), number_value(actual));
    }
    if let (Some(expected), Some(actual)) = (style.opacity_value(), element.opacity)
        && (expected - actual).abs() > OPACITY_TOLERANCE
    {
        context.push(findings, key, index, FindingKind::Opacity, number_value(expected), number_value(actual));
    }
    // 底色按清单口径精确比较：规格表透明表示「不画底」，原生有底也算差异。
    if let Some(expected) = style.background_color()
    {
        let actual = element.background_color.clone();
        if actual.as_deref() != Some(expected.as_str())
        {
            context.push(findings, key, index, FindingKind::Background, Value::String(expected), actual.map(Value::String).unwrap_or(Value::Null));
        }
    }
}

/// 矩形 → JSON 数组，控制台与报告共用的紧凑写法。
fn rect_value(x: f64, y: f64, width: f64, height: f64) -> Value { serde_json::json!([round2(x), round2(y), round2(width), round2(height)]) }

/// 数值 → JSON（保留两位小数，避免浮点尾巴）。
fn number_value(value: f64) -> Value { serde_json::json!(round2(value)) }

/// 保留两位小数。
fn round2(value: f64) -> f64 { (value * 100.0).round() / 100.0 }

/// `--native-spec-diff` 入口：对账、写报告、打印摘要；返回进程退出码。
pub fn run_spec_diff(args: Vec<String>) -> Result<i32, String>
{
    let options = SpecDiffOptions::parse(args);
    let report = build_report(&options)?;
    let out = options.out.clone().unwrap_or_else(|| PathBuf::from(DEFAULT_OUT));
    if let Some(parent) = out.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent).map_err(|error| format!("报告目录创建失败（{}）：{error}", parent.display()))?;
    }
    let json = serde_json::to_string_pretty(&report).map_err(|error| format!("对账报告序列化失败：{error}"))?;
    std::fs::write(&out, format!("{json}\n")).map_err(|error| format!("报告写入失败（{}）：{error}", out.display()))?;
    println!("{}", render_summary(&report, options.limit));
    println!("报告：{}", out.display());
    Ok(if report.summary.findings == 0 { 0 } else { 1 })
}

/// 控制台摘要：单元统计、按类别聚合与最多 `limit` 条差异明细。
fn render_summary(report: &SpecDiffReport, limit: usize) -> String
{
    let mut lines = vec![format!("规格表对账：{} 个单元 / {} 个变体 / {} 项检查", report.summary.units, report.summary.captures, report.summary.checks)];
    for unit in &report.units
    {
        lines.push(format!("- {}（{}）：{} 个变体、{} 项检查，差异 {} 条、排除 {} 项", unit.name, unit.screen, unit.captures, unit.checks, unit.findings, unit.excluded));
    }
    lines.push(format!("合计差异：{} 条；排除（旧 UI 不可见或被裁掉）：{} 项", report.summary.findings, report.summary.excluded));
    if !report.summary.by_kind.is_empty()
    {
        let kinds: Vec<String> = report.summary.by_kind.iter().map(|(kind, count)| format!("{kind} {count}")).collect();
        lines.push(format!("按类别：{}", kinds.join("、")));
    }
    for finding in report.findings.iter().take(limit)
    {
        let label = FindingKind::from_slug(&finding.kind).map(FindingKind::label).unwrap_or(finding.kind.as_str());
        let target = if finding.kind == FindingKind::VariantMissing.slug()
        {
            "（整个变体）".to_string()
        }
        else if finding.index == 0
        {
            finding.key.clone()
        }
        else
        {
            format!("{}[{}]", finding.key, finding.index)
        };
        let variant = &finding.variant;
        lines.push(format!("  {} | {} {} {} {} | {} | {} | 期望 {} | 原生 {}", finding.screen, variant.size, variant.state, variant.theme, variant.dpi, target, label, compact(&finding.expected), compact(&finding.actual)));
    }
    if report.findings.len() > limit
    {
        lines.push(format!("  ……其余 {} 条见报告", report.findings.len() - limit));
    }
    lines.join("\n")
}

impl FindingKind
{
    /// 由报告键还原类别（打印时用）。
    fn from_slug(slug: &str) -> Option<Self> { [Self::VariantMissing, Self::ElementMissing, Self::ElementUnexpected, Self::RectX, Self::RectY, Self::RectWidth, Self::RectHeight, Self::FontSize, Self::FontWeight, Self::BorderRadius, Self::Opacity, Self::Background].into_iter().find(|kind| kind.slug() == slug) }
}

/// JSON 值 → 控制台紧凑文本。
fn compact(value: &Value) -> String
{
    match value
    {
        Value::Null => "无".to_string(),
        Value::String(text) => text.clone(),
        other =>
        {
            let text = other.to_string();
            text.trim_start_matches('[').trim_end_matches(']').replace(' ', "")
        }
    }
}

#[cfg(test)]
#[path = "spec_diff.test.rs"]
mod tests;

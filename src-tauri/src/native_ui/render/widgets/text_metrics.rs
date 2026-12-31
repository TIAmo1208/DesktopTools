//! 布局阶段的文本量测：只算布局盒，不参与绘制。
//!
//! 新测量入口与 `Painter` 绑定（`Painter::measure_width` / `typography::TextMeasure`），统一走这里的线程内
//! DirectWrite 文本引擎：字体源、语言（固定 zh-CN）、字重、字号、宽度与换行模式全部进入有界缓存键。
//! 字体代次变化会丢弃整个测量器与缓存；真实布局调用使用返回 `Result` 的入口，失败不再用字符估算冒充尺寸。
//! `caption_width` / `wrapped_height` 是阶段 0 的兼容适配器，仅服务尚未迁移的旧绝对字号调用；失败时仍记录估算兜底。

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use windows::{
    Win32::Graphics::DirectWrite::*,
    core::{Error, HSTRING, Interface, Result, w},
};

use crate::native_ui::render::draw::TextAlign;
use crate::native_ui::render::typography::{FontGeneration, TEXT_LANGUAGE, TextStyle, TextWrap, round_tenth};

/// 文本格式缓存上限（字号档位很少）。
const MAX_FORMATS: usize = 32;
/// 宽度缓存上限：超出整体清空，不做 LRU。
const MAX_WIDTHS: usize = 2048;
/// 换行高度缓存上限：超出整体清空，不做 LRU。
const MAX_HEIGHTS: usize = 2048;

/// 单行宽度缓存键：字体代次、语言、文本、字重、0.1 DIP 字号与换行模式全部参与。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct WidthKey
{
    generation: FontGeneration,
    language: &'static str,
    text: String,
    weight: u16,
    size: u32,
    wrap: TextWrap,
}

/// 换行高度缓存键：在宽度键之外再带给定宽度与最大行数（已包含于 `wrap`）。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct HeightKey
{
    generation: FontGeneration,
    language: &'static str,
    text: String,
    weight: u16,
    size: u32,
    width: u32,
    wrap: TextWrap,
}

/// 文本格式缓存键：代次、语言、字重、字号、换行模式与对齐。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct FormatKey
{
    generation: FontGeneration,
    language: &'static str,
    weight: u16,
    size: u32,
    mode: u8,
    align: u8,
}

/// 线程内测量器；工厂或字体解析失败时进入 `Failed`，之后真实量测入口返回错误，不再伪造尺寸。
enum Slot
{
    Uninit,
    Failed,
    Ready(Metrics),
}

/// 一份与已采纳字体源绑定的量测器。
struct Metrics
{
    write: IDWriteFactory,
    family: String,
    private_font: Option<std::rc::Rc<crate::backend::platform::windows::theme_font::PrivateFont>>,
    generation: FontGeneration,
    formats: HashMap<FormatKey, IDWriteTextFormat>,
    tabular: Option<IDWriteTypography>,
    widths: HashMap<WidthKey, f32>,
    heights: HashMap<HeightKey, f32>,
}

/// 已采纳字体身份：请求族、实际解析族、私有字体对象与源码字节身份一起决定代次。
type PaintedFont = (String, String, Option<std::rc::Rc<crate::backend::platform::windows::theme_font::PrivateFont>>, Option<std::sync::Arc<[u8]>>);

thread_local! {
    static SLOT: RefCell<Slot> = const { RefCell::new(Slot::Uninit) };
    // 各原生表面在线程上独立采纳偏好；不能用一个全局族覆盖尚未采纳新设置的线程。
    static PAINT_FAMILY: RefCell<Option<PaintedFont>> = const { RefCell::new(None) };
    static GENERATION: Cell<FontGeneration> = const { Cell::new(FontGeneration::ZERO) };
}

/// 系统 EDIT 按需借用当前桌面绘制器选中的私有字体，而非再次扫描主题目录。
pub(super) fn edit_font_source() -> Option<std::rc::Rc<crate::backend::platform::windows::theme_font::PrivateFont>> {
    PAINT_FAMILY.with_borrow(|current| current.as_ref()?.2.clone())
}

/// 当前线程测量器采纳的字体代次；宿主用它把字体变化接入命中图失效。
pub(in crate::native_ui::render) fn current_generation() -> FontGeneration { GENERATION.with(Cell::get) }

/// 同线程绘制器发布已解析的有效字族与私有字体源；只有实际字体身份变化时丢弃测量器并换代号。
/// 返回本次采纳后的代次，供绘制器的格式/布局/稳定层缓存失效使用。
pub(super) fn adopt_font(family: &str, font: Option<std::rc::Rc<crate::backend::platform::windows::theme_font::PrivateFont>>) -> FontGeneration
{
    // 旧的直接采纳入口（独立编辑窗取证）没有请求族概念，以传入族作为请求族；绘制器走 `adopt_font_from`。
    adopt_font_from(family, family, font, None)
}

/// 绘制器专用：请求族、实际解析族、私有字体对象与字节身份只要任一项变化就换字体代次，并丢弃旧测量器与缓存。
pub(super) fn adopt_font_from(requested: &str, family: &str, font: Option<std::rc::Rc<crate::backend::platform::windows::theme_font::PrivateFont>>, bytes: Option<std::sync::Arc<[u8]>>) -> FontGeneration
{
    let requested = requested.trim();
    let changed = PAINT_FAMILY.with_borrow(|current| {
        !current.as_ref().is_some_and(|(old_requested, old, source, old_bytes)| {
            old_requested == requested
                && old == family
                && match (source, &font)
                {
                    (Some(a), Some(b)) => std::rc::Rc::ptr_eq(a, b),
                    (None, None) => true,
                    _ => false,
                }
                && match (old_bytes, &bytes)
                {
                    (Some(a), Some(b)) => std::sync::Arc::ptr_eq(a, b),
                    (None, None) => true,
                    _ => false,
                }
        })
    });
    if changed
    {
        GENERATION.with(|generation| generation.set(FontGeneration::next()));
        SLOT.with_borrow_mut(|slot| *slot = Slot::Uninit);
        PAINT_FAMILY.with_borrow_mut(|current| *current = Some((requested.to_owned(), family.to_owned(), font, bytes)));
    }
    current_generation()
}

/// 单行文本的真实固有宽度（DIP）；兼容旧绝对字号调用，失败时才退化为按字符估算。
pub(super) fn caption_width(text: &str, size: f32, weight: u16) -> f32
{
    if text.is_empty()
    {
        return 0.0;
    }
    let size = round_tenth(size);
    let style = TextStyle::caption(size, weight);
    measure_style_width(text, &style, current_generation()).unwrap_or_else(|_| estimate(text, size))
}

/// 文本在给定宽度下按真实排版换行后的自然高度（DIP）；兼容旧调用，失败时才退化为按行数估算。
pub(super) fn wrapped_height(text: &str, size: f32, weight: u16, width: f32) -> f32
{
    if text.is_empty() || width <= 0.0
    {
        return 0.0;
    }
    let size = round_tenth(size);
    let style = TextStyle::wrapped(size, weight, 0);
    measure_style_height(text, &style, width, current_generation()).unwrap_or_else(|_| estimate_height(text, size, width))
}

/// 真实布局入口：单行固有宽度，失败返回 DirectWrite 错误，不用估算冒充真实尺寸。
/// 调用方必须已通过 `Painter`/`TextMeasure` 采纳字体；字体代次不匹配时拒绝用旧字体量测。
pub(in crate::native_ui::render) fn measure_style_width(text: &str, style: &TextStyle, generation: FontGeneration) -> Result<f32>
{
    if text.is_empty()
    {
        return Ok(0.0);
    }
    with_ready_metrics(|metrics| metrics.width(text, style, generation))
}

/// 真实布局入口：给定宽度下的折行高度；失败返回 DirectWrite 错误，不用估算冒充真实尺寸。
pub(in crate::native_ui::render) fn measure_style_height(text: &str, style: &TextStyle, width: f32, generation: FontGeneration) -> Result<f32>
{
    if text.is_empty() || width <= 0.0
    {
        return Ok(0.0);
    }
    with_ready_metrics(|metrics| metrics.height(text, style, width, generation))
}

/// 惰性初始化线程内测量器并透传真实量测结果；初始化失败闭合为错误。
fn with_ready_metrics<T>(measure: impl FnOnce(&mut Metrics) -> Result<T>) -> Result<T>
{
    SLOT.with(|slot| {
        let mut slot = slot.borrow_mut();
        if matches!(*slot, Slot::Uninit)
        {
            *slot = Metrics::new().map_or(Slot::Failed, Slot::Ready);
        }
        match &mut *slot
        {
            Slot::Ready(metrics) => measure(metrics),
            Slot::Failed => Err(Error::new(windows::Win32::Foundation::E_FAIL, "DirectWrite 文本量测器不可用")),
            Slot::Uninit => Err(Error::new(windows::Win32::Foundation::E_FAIL, "DirectWrite 文本量测器尚未初始化")),
        }
    })
}

impl Metrics
{
    /// 建工厂并解析字体族；失败返回 `None`，真实量测入口据此闭合为错误。
    fn new() -> Option<Self>
    {
        let write: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.ok()?;
        let generation = current_generation();
        let (family, private_font) = PAINT_FAMILY.with_borrow(|current| current.as_ref().map(|(_, family, font, _)| (family.clone(), font.clone()))).or_else(|| resolve_family(&write).map(|name| (name, None)))?;
        Some(Self { write, family, private_font, generation, formats: HashMap::new(), tabular: None, widths: HashMap::new(), heights: HashMap::new() })
    }

    /// 字号统一量化到 0.1 DIP 后进入缓存键与格式创建。
    fn size_tenths(style: &TextStyle) -> u32 { (round_tenth(style.size) * 10.0).round() as u32 }

    fn width_key(&self, text: &str, style: &TextStyle) -> WidthKey
    {
        WidthKey { generation: self.generation, language: TEXT_LANGUAGE, text: text.to_owned(), weight: style.weight, size: Self::size_tenths(style), wrap: style.wrap }
    }

    fn height_key(&self, text: &str, style: &TextStyle, width: f32) -> HeightKey
    {
        HeightKey { generation: self.generation, language: TEXT_LANGUAGE, text: text.to_owned(), weight: style.weight, size: Self::size_tenths(style), width: width.to_bits(), wrap: style.wrap }
    }

    /// 校验调用方字体代次与测量器一致，避免把旧字体的布局挂到新代次下。
    fn ensure_generation(&self, generation: FontGeneration) -> Result<()>
    {
        if generation == self.generation { Ok(()) } else { Err(Error::new(windows::Win32::Foundation::E_FAIL, "文本量测的字体代次已过期")) }
    }

    /// 单行固有宽度：命中缓存直接返回；未命中用真实 DirectWrite 布局测量。
    fn width(&mut self, text: &str, style: &TextStyle, generation: FontGeneration) -> Result<f32>
    {
        self.ensure_generation(generation)?;
        let key = self.width_key(text, style);
        if let Some(width) = self.widths.get(&key)
        {
            return Ok(*width);
        }
        let width = self.measure_width(text, style)?;
        if self.widths.len() >= MAX_WIDTHS
        {
            self.widths.clear();
        }
        self.widths.insert(key, width);
        Ok(width)
    }

    /// 给定宽度下折行高度：命中缓存直接返回；未命中用真实 DirectWrite 布局测量。
    fn height(&mut self, text: &str, style: &TextStyle, width: f32, generation: FontGeneration) -> Result<f32>
    {
        self.ensure_generation(generation)?;
        let key = self.height_key(text, style, width);
        if let Some(height) = self.heights.get(&key)
        {
            return Ok(*height);
        }
        let height = self.measure_height(text, style, width)?;
        if self.heights.len() >= MAX_HEIGHTS
        {
            self.heights.clear();
        }
        self.heights.insert(key, height);
        Ok(height)
    }

    /// 真实排版：不限宽布局，取含尾随空白的固有宽度；Caption/Tabular 不折行，Wrap 在此也不会触发折行。
    fn measure_width(&mut self, text: &str, style: &TextStyle) -> Result<f32>
    {
        let format = self.format(style)?;
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let layout = unsafe { self.write.CreateTextLayout(&utf16, &format, f32::MAX, 10_000.0)? };
        self.apply_tabular(&layout, style)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut metrics)? };
        Ok(metrics.widthIncludingTrailingWhitespace)
    }

    /// 真实排版：给宽折行后的高度；Wrap 指定最多行数时只累计前 N 条真实行高。
    fn measure_height(&mut self, text: &str, style: &TextStyle, width: f32) -> Result<f32>
    {
        let format = self.format(style)?;
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let layout = unsafe { self.write.CreateTextLayout(&utf16, &format, width, 100_000.0)? };
        self.apply_tabular(&layout, style)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut metrics)? };
        let max_lines = match style.wrap
        {
            TextWrap::Wrap { max_lines } if max_lines > 0 => max_lines,
            _ => return Ok(metrics.height),
        };
        if metrics.lineCount <= u32::from(max_lines)
        {
            return Ok(metrics.height);
        }
        let mut lines = vec![DWRITE_LINE_METRICS::default(); metrics.lineCount as usize];
        let mut count = 0;
        unsafe { layout.GetLineMetrics(Some(&mut lines), &mut count)? };
        Ok(lines.iter().take(max_lines as usize).map(|line| line.height).sum())
    }

    /// 表格数字样式给布局启用 tnum 特性；其余样式不改布局。
    fn apply_tabular(&mut self, layout: &IDWriteTextLayout, style: &TextStyle) -> Result<()>
    {
        if !matches!(style.wrap, TextWrap::Tabular)
        {
            return Ok(());
        }
        let Ok(layout1) = layout.cast::<IDWriteTextLayout1>() else { return Ok(()) };
        let typography = self.tabular_typography()?;
        unsafe {
            let _ = layout1.SetTypography(&typography, DWRITE_TEXT_RANGE { startPosition: 0, length: u32::MAX });
        }
        Ok(())
    }

    /// 懒创建表格数字排版特性；DirectWrite 只能通过 AddFontFeature 启用 tnum。
    fn tabular_typography(&mut self) -> Result<IDWriteTypography>
    {
        if let Some(typography) = &self.tabular
        {
            return Ok(typography.clone());
        }
        let typography = unsafe { self.write.CreateTypography()? };
        unsafe { typography.AddFontFeature(DWRITE_FONT_FEATURE { nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, parameter: 1 })? };
        self.tabular = Some(typography.clone());
        Ok(typography)
    }

    /// 文本格式对象：按代次、固定 zh-CN、字重、字号×10、模式和对齐缓存，创建值使用同一量化字号。
    fn format(&mut self, style: &TextStyle) -> Result<IDWriteTextFormat>
    {
        let size = Self::size_tenths(style);
        let mode = match style.wrap
        {
            TextWrap::Caption => 0u8,
            TextWrap::Wrap { .. } => 1,
            TextWrap::Tabular => 2,
        };
        let align = match style.align
        {
            TextAlign::Start => 0u8,
            TextAlign::Center => 1,
            TextAlign::End => 2,
        };
        let key = FormatKey { generation: self.generation, language: TEXT_LANGUAGE, weight: style.weight, size, mode, align };
        if let Some(format) = self.formats.get(&key)
        {
            return Ok(format.clone());
        }
        if self.formats.len() >= MAX_FORMATS
        {
            self.formats.clear();
        }
        let size_dip = size as f32 / 10.0;
        let format = unsafe {
            self.write.CreateTextFormat(
                &HSTRING::from(self.family.as_str()),
                self.private_font.as_ref().map(|font| &font.collection),
                DWRITE_FONT_WEIGHT(style.weight as i32),
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                size_dip,
                w!("zh-CN"),
            )?
        };
        if let Some(font) = &self.private_font
        {
            font.apply_fallback(&format)?;
        }
        unsafe {
            match style.wrap
            {
                TextWrap::Caption =>
                {
                    format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                    let sign = self.write.CreateEllipsisTrimmingSign(&format)?;
                    format.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &sign)?;
                }
                TextWrap::Tabular =>
                {
                    format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                }
                TextWrap::Wrap { .. } =>
                {
                    format.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
                }
            }
            format.SetTextAlignment(match style.align
            {
                TextAlign::Start => DWRITE_TEXT_ALIGNMENT_LEADING,
                TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                TextAlign::End => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
        }
        self.formats.insert(key, format.clone());
        Ok(format)
    }
}

/// 在系统字体集合里按页面字体栈顺序找第一个存在的族。
fn resolve_family(write: &IDWriteFactory) -> Option<String>
{
    let mut collection = None;
    unsafe { write.GetSystemFontCollection(&mut collection, false) }.ok()?;
    let collection = collection?;
    // 与绘制器同一解析顺序：先偏好字体，再中文优先回退链；否则量宽与绘制会用不同字体宽出裁字。
    let preferred = crate::native_ui::render::painter::preferred_family();
    for candidate in preferred.iter().map(String::as_str).chain(crate::native_ui::render::painter::UI_FAMILIES)
    {
        let mut index = 0u32;
        let mut exists = windows::core::BOOL(0);
        unsafe { collection.FindFamilyName(&HSTRING::from(candidate), &mut index, &mut exists) }.ok()?;
        if exists.as_bool()
        {
            return Some(candidate.to_string());
        }
    }
    Some("Segoe UI".to_string())
}

/// 兜底宽度：全角字符按 1em，其余按 0.55em；只供兼容适配器在真实量测失败时使用，不进入新布局入口。
fn estimate(text: &str, size: f32) -> f32 { text.chars().map(|character| if is_wide(character) { size } else { size * 0.55 }).sum() }

/// 兜底高度：按宽度估算行数，再乘以浏览器默认行高系数；只供兼容适配器使用。
fn estimate_height(text: &str, size: f32, width: f32) -> f32
{
    let width = width.max(1.0);
    let mut lines = 1.0;
    let mut used = 0.0f32;
    for character in text.chars()
    {
        let advance = if is_wide(character) { size } else { size * 0.55 };
        if used + advance > width
        {
            lines += 1.0;
            used = 0.0;
        }
        used += advance;
    }
    lines * (size * 1.4615).round()
}

/// 是否按全角宽度排的字符（CJK、全角标点与符号）。
fn is_wide(character: char) -> bool { matches!(character as u32, 0x2E80..=0x9FFF | 0xAC00..=0xD7AF | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6) }

#[cfg(test)]
mod tests
{
    use super::*;
    use crate::native_ui::render::painter::Painter;

    /// 用真实绘制器切族；同线程应同时换量宽、换行与高度所用的格式与缓存。
    #[test]
    fn painting_family_change_rekeys_measurements_on_the_same_thread()
    {
        const TEXT: &str = "iiiiiiiiiiiiiiii";
        let mut painter = Painter::with_family(Some("Consolas")).unwrap();
        let mono = caption_width(TEXT, 18., 400);
        assert!((mono - painter.measure_caption_width(TEXT, 18., 400).unwrap()).abs() < 0.1);
        assert!(painter.set_family("Segoe UI").unwrap());
        let proportional = caption_width(TEXT, 18., 400);
        assert!((mono - proportional).abs() > 10., "等宽和比例字族实测应明显不同");
        assert!((proportional - painter.measure_caption_width(TEXT, 18., 400).unwrap()).abs() < 0.1);
        assert!(caption_width(TEXT, 24., 400) > proportional);
        assert!(!painter.set_family("Segoe UI").unwrap());
        SLOT.with_borrow_mut(|slot| {
            let Slot::Ready(metrics) = slot else { panic!("同族不应清缓存") };
            assert_eq!(metrics.family, "Segoe UI");
            assert_eq!((metrics.widths.len(), metrics.formats.len()), (2, 2));
            // 写入哨兵后再测：如果是重新测量而非命中，两项结果都不会等于哨兵。
            let key = |size| WidthKey { generation: current_generation(), language: TEXT_LANGUAGE, text: TEXT.into(), weight: 400, size, wrap: TextWrap::Caption };
            *metrics.widths.get_mut(&key(180)).unwrap() = 101.;
            *metrics.widths.get_mut(&key(240)).unwrap() = 202.;
        });
        assert_eq!((caption_width(TEXT, 18., 400), caption_width(TEXT, 24., 400)), (101., 202.));
        assert!(painter.set_family("Consolas").unwrap());
        assert_eq!(caption_width(TEXT, 18., 400), mono);
    }

    /// 估算器只做兼容兜底：全角按 1em、ASCII 更窄，且换行高度随宽度增大而减少。
    #[test]
    fn estimate_is_monotonic()
    {
        assert_eq!(estimate("", 13.0), 0.0);
        assert!(estimate("中文", 13.0) > estimate("ab", 13.0));
        let narrow = estimate_height("很长的目录名称需要折行", 13.0, 60.0);
        let wide = estimate_height("很长的目录名称需要折行", 13.0, 200.0);
        assert!(narrow > wide, "窄宽度需要更多行：{narrow} vs {wide}");
    }

    /// 给定宽度下真实排版必须折行：窄宽的高度大于宽宽，不再永远按单行计算。
    #[test]
    fn wrapped_height_folds_text_by_width()
    {
        let _apt = crate::native_ui::render::host::ComApartment::enter().ok();
        let narrow = wrapped_height("很长的目录名称需要折行", 13., 400, 60.);
        let wide = wrapped_height("很长的目录名称需要折行", 13., 400, 200.);
        assert!(narrow > wide, "窄宽应折出更多行：{narrow} vs {wide}");
    }

    /// 字号量化到 0.1，避免 12.04 与 12.0 生成两份格式缓存。
    #[test]
    fn size_is_rounded_to_tenth()
    {
        assert_eq!(round_tenth(12.04), 12.0);
        assert_eq!(round_tenth(12.06), 12.1);
    }

    /// 新量测入口失败闭合：字体代次不匹配返回错误，不返回字符估算值。
    #[test]
    fn fallible_measurement_rejects_stale_generation_without_estimating()
    {
        let _apt = crate::native_ui::render::host::ComApartment::enter().ok();
        let mut painter = Painter::with_family(Some("Consolas")).unwrap();
        let style = TextStyle::caption(13.0, 400);
        let mut measure = crate::native_ui::render::typography::TextMeasure::new(&mut painter);
        let actual = measure.width("中文 ab", &style).expect("真实字体可用时应量到宽度");
        assert!(actual > 0.0);
        assert_eq!(actual, caption_width("中文 ab", 13.0, 400), "Caption 新入口与旧兼容适配器必须命中同一真实量测");
        let wrapped_style = TextStyle::wrapped(13.0, 400, 0);
        let wrapped = measure.wrapped_height("很长的目录名称需要折行", &wrapped_style, 60.0).expect("真实折行高度可测");
        assert!(wrapped > 0.0);
        assert_eq!(wrapped, wrapped_height("很长的目录名称需要折行", 13.0, 400, 60.0), "Wrap 新入口与旧兼容适配器同源");
        let stale = FontGeneration::next();
        assert!(measure_style_width("中文 ab", &style, stale).is_err(), "旧代次必须拒绝量测");
        assert!(measure.wrapped_height("很长的目录名称需要折行", &TextStyle::wrapped(13.0, 400, 1), 60.0).unwrap() > 0.0);
        assert_eq!(measure_style_height("很长的目录名称需要折行", &wrapped_style, 0.0, stale).unwrap_or(0.0), 0.0);
    }

    /// 宽度与高度缓存都有上界；达到上限后整体清空再插入，不会无限积累。
    #[test]
    fn measurement_caches_are_bounded()
    {
        let _apt = crate::native_ui::render::host::ComApartment::enter().ok();
        let _painter = Painter::with_family(Some("Consolas")).unwrap();
        let _ = caption_width("seed", 13., 400);
        SLOT.with_borrow_mut(|slot| {
            let Slot::Ready(metrics) = slot else { panic!("真实量测器应已就绪") };
            for i in 0..MAX_WIDTHS
            {
                metrics.widths.insert(WidthKey { generation: current_generation(), language: TEXT_LANGUAGE, text: format!("seed-{i}"), weight: 400, size: 130, wrap: TextWrap::Caption }, 1.);
            }
        });
        let _ = caption_width("after-width-cap", 13., 400);
        SLOT.with_borrow_mut(|slot| {
            let Slot::Ready(metrics) = slot else { panic!("初始缓存满时不应丢弃测量器") };
            assert!(metrics.widths.len() <= MAX_WIDTHS);
            assert!(metrics.formats.len() <= MAX_FORMATS);
            for i in 0..MAX_HEIGHTS
            {
                metrics.heights.insert(HeightKey { generation: current_generation(), language: TEXT_LANGUAGE, text: format!("seed-{i}"), weight: 400, size: 130, width: 60f32.to_bits(), wrap: TextWrap::Wrap { max_lines: 0 } }, 1.);
            }
        });
        let _ = wrapped_height("after-height-cap", 13., 400, 60.);
        SLOT.with_borrow_mut(|slot| {
            let Slot::Ready(metrics) = slot else { panic!("高度缓存满时不应丢弃测量器") };
            assert!(metrics.heights.len() <= MAX_HEIGHTS);
        });
    }

    /// 字体代次身份包含请求族、实际解析族与私有字体字节身份；任一项变化换代，完全一致才复用。
    #[test]
    fn font_generation_tracks_requested_resolved_and_private_byte_identity()
    {
        let first = adopt_font_from("请求族甲", "解析族甲", None, None);
        assert_ne!(first, FontGeneration::ZERO);
        assert_eq!(adopt_font_from("请求族甲", "解析族甲", None, None), first, "四元身份相同保持代次");
        let requested_changed = adopt_font_from("请求族乙", "解析族甲", None, None);
        assert_ne!(requested_changed, first, "请求族变化即使解析族相同也换代");
        let resolved_changed = adopt_font_from("请求族乙", "解析族乙", None, None);
        assert_ne!(resolved_changed, requested_changed, "实际解析族变化换代");
        let bytes: std::sync::Arc<[u8]> = std::sync::Arc::from(&[1u8, 2, 3][..]);
        let bytes_added = adopt_font_from("请求族乙", "解析族乙", None, Some(bytes.clone()));
        assert_ne!(bytes_added, resolved_changed, "私有字体字节身份加入换代");
        assert_eq!(adopt_font_from("请求族乙", "解析族乙", None, Some(bytes)), bytes_added, "同一份私有字体字节保持代次");
        let replaced: std::sync::Arc<[u8]> = std::sync::Arc::from(&[1u8, 2, 3][..]);
        assert_ne!(adopt_font_from("请求族乙", "解析族乙", None, Some(replaced)), bytes_added, "同内容的新私有字体来源也是新身份");
    }
}

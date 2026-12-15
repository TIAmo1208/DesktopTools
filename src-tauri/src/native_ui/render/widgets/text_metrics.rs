//! 布局阶段的文本宽度测量：只算布局盒，不参与绘制。
//!
//! 线程内的 DirectWrite 测量器使用绘制器公布的已解析字体族；未创建绘制器时沿用偏好与系统回退链。
//! 创建失败才按字符类别估算。换族即丢弃旧测量器；同族的宽度缓存按（文本、字号×10、字重）键控且有上界。

use std::cell::RefCell;
use std::collections::HashMap;

use windows::{
    Win32::Graphics::DirectWrite::*,
    core::{HSTRING, w},
};

/// 文本格式缓存上限（字号档位很少）。
const MAX_FORMATS: usize = 16;
/// 宽度缓存上限：超出整体清空，不做 LRU。
const MAX_WIDTHS: usize = 2048;

/// 一条测量结果的键：文本、字重与量化的字号。
type WidthKey = (String, u16, u32);

/// 线程内测量器；创建失败时进入 `Failed`，之后每次都走估算。
enum Slot
{
    Uninit,
    Failed,
    Ready(Metrics),
}

struct Metrics
{
    write: IDWriteFactory,
    family: String,
    formats: HashMap<(u16, u32), IDWriteTextFormat>,
    widths: HashMap<WidthKey, f32>,
    private_font: Option<std::rc::Rc<crate::backend::platform::windows::theme_font::PrivateFont>>,
}

thread_local! {
    static SLOT: RefCell<Slot> = const { RefCell::new(Slot::Uninit) };
    // 各原生表面在线程上独立采纳偏好；不能用一个全局族覆盖尚未采纳新设置的线程。
    static PAINT_FAMILY: RefCell<Option<(String, Option<std::rc::Rc<crate::backend::platform::windows::theme_font::PrivateFont>>)>> = const { RefCell::new(None) };
}

/// 系统 EDIT 按需借用当前桌面绘制器选中的私有字体，而非再次扫描主题目录。
pub(super) fn edit_font_source() -> Option<std::rc::Rc<crate::backend::platform::windows::theme_font::PrivateFont>> {
    PAINT_FAMILY.with_borrow(|current| current.as_ref()?.1.clone())
}

/// 同线程绘制器发布已解析的有效字族；只有族真正变化时丢弃测量结果。
pub(super) fn adopt_font(family: &str, font: Option<std::rc::Rc<crate::backend::platform::windows::theme_font::PrivateFont>>)
{
    PAINT_FAMILY.with_borrow_mut(|current| {
        if !current.as_ref().is_some_and(|(old,source)|old==family && match (source,&font) { (Some(a),Some(b))=>std::rc::Rc::ptr_eq(a,b),(None,None)=>true,_=>false }) {
            SLOT.with_borrow_mut(|slot| *slot = Slot::Uninit);
            *current = Some((family.to_owned(),font));
        }
    });
}

/// 单行文本的实际固有宽度（DIP）；失败或空文本时退化为按字符估算。
pub(super) fn caption_width(text: &str, size: f32, weight: u16) -> f32
{
    if text.is_empty()
    {
        return 0.0;
    }
    let size = round_tenth(size);
    SLOT.with(|slot| {
        let mut slot = slot.borrow_mut();
        if matches!(*slot, Slot::Uninit)
        {
            *slot = Metrics::new().map_or(Slot::Failed, Slot::Ready);
        }
        match &mut *slot
        {
            Slot::Ready(metrics) => metrics.width(text, size, weight),
            _ => estimate(text, size),
        }
    })
}

/// 文本在给定宽度下按真实排版换行后的高度（DIP）；失败时按行数估算。
pub(super) fn wrapped_height(text: &str, size: f32, weight: u16, width: f32) -> f32
{
    if text.is_empty() || width <= 0.0
    {
        return 0.0;
    }
    let size = round_tenth(size);
    SLOT.with(|slot| {
        let mut slot = slot.borrow_mut();
        if matches!(*slot, Slot::Uninit)
        {
            *slot = Metrics::new().map_or(Slot::Failed, Slot::Ready);
        }
        match &mut *slot
        {
            Slot::Ready(metrics) => metrics.height(text, size, weight, width),
            _ => estimate_height(text, size, width),
        }
    })
}

impl Metrics
{
    /// 建工厂并解析字体族；失败时返回 `None`，调用方回落到估算。
    fn new() -> Option<Self>
    {
        let write: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }.ok()?;
        let (family,private_font) = PAINT_FAMILY.with_borrow(Clone::clone).or_else(||resolve_family(&write).map(|name|(name,None)))?;
        Some(Self { write, family, formats: HashMap::new(), widths: HashMap::new(), private_font })
    }

    /// 单行固有宽度：命中缓存直接返回。
    fn width(&mut self, text: &str, size: f32, weight: u16) -> f32
    {
        let key = (text.to_string(), weight, (size * 10.0).round() as u32);
        if let Some(width) = self.widths.get(&key)
        {
            return *width;
        }
        let Ok(width) = self.measure(text, size, weight)
        else
        {
            return estimate(text, size);
        };
        if self.widths.len() >= MAX_WIDTHS
        {
            self.widths.clear();
        }
        self.widths.insert(key, width);
        width
    }

    /// 真实排版：不限宽的单行布局，取含尾随空白的宽度。
    fn measure(&mut self, text: &str, size: f32, weight: u16) -> windows::core::Result<f32>
    {
        let format = self.format(size, weight)?;
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let layout = unsafe { self.write.CreateTextLayout(&utf16, &format, f32::MAX, 10_000.0)? };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut metrics)? };
        Ok(metrics.widthIncludingTrailingWhitespace)
    }

    /// 真实排版：给宽换行后的自然高度（错误正文按内容盒宽度折行）。
    fn height(&mut self, text: &str, size: f32, weight: u16, width: f32) -> f32
    {
        let Ok(format) = self.format(size, weight)
        else
        {
            return estimate_height(text, size, width);
        };
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let layout = match unsafe { self.write.CreateTextLayout(&utf16, &format, width, 10_000.0) }
        {
            Ok(layout) => layout,
            Err(_) => return estimate_height(text, size, width),
        };
        // 测量格式本身是单行（供宽度缓存复用），排版高度必须显式允许按给定宽度折行。
        let _ = unsafe { layout.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP) };
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe {
            if layout.GetMetrics(&mut metrics).is_err()
            {
                return estimate_height(text, size, width);
            }
        }
        metrics.height
    }

    /// 单行、不换行、左对齐的格式对象；按（字重、字号×10）缓存。
    fn format(&mut self, size: f32, weight: u16) -> windows::core::Result<IDWriteTextFormat>
    {
        let key = (weight, (size * 10.0).round() as u32);
        if let Some(format) = self.formats.get(&key)
        {
            return Ok(format.clone());
        }
        if self.formats.len() >= MAX_FORMATS
        {
            self.formats.clear();
        }
        let format = unsafe { self.write.CreateTextFormat(&HSTRING::from(self.family.as_str()), self.private_font.as_ref().map(|f| &f.collection), DWRITE_FONT_WEIGHT(weight as i32), DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("zh-CN"))? };
        if let Some(font)=&self.private_font { font.apply_fallback(&format)?; }
        unsafe {
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
            format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_LEADING)?;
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

/// 兜底宽度：全角字符按 1em，其余按 0.55em；只在测量器不可用时使用。
fn estimate(text: &str, size: f32) -> f32 { text.chars().map(|character| if is_wide(character) { size } else { size * 0.55 }).sum() }

/// 兜底高度：按宽度估算行数，再乘以浏览器默认行高系数。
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

/// 字号保留 0.1，和字体格式缓存的键一致。
fn round_tenth(size: f32) -> f32 { (size * 10.0).round() / 10.0 }

#[cfg(test)]
mod tests
{
    use super::*;

    /// 用真实绘制器切族；同线程应同时换量宽与换行所用的格式。
    #[test]
    fn painting_family_change_rekeys_measurements_on_the_same_thread()
    {
        use crate::native_ui::render::painter::Painter;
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
            *metrics.widths.get_mut(&(TEXT.into(), 400, 180)).unwrap() = 101.;
            *metrics.widths.get_mut(&(TEXT.into(), 400, 240)).unwrap() = 202.;
        });
        assert_eq!((caption_width(TEXT, 18., 400), caption_width(TEXT, 24., 400)), (101., 202.));
        assert!(painter.set_family("Consolas").unwrap());
        assert_eq!(caption_width(TEXT, 18., 400), mono);
    }

    /// 估算器只做兜底：全角按 1em、ASCII 更窄，且换行高度随宽度增大而减少。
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
}

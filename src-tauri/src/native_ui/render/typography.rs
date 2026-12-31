//! 字号模型与文本样式：外观只暴露标准字号，其他角色按固定 DIP 差值跟随。
//!
//! 角色默认值来自 13px 基线时的既有绝对字号：`默认 Δ = 基线字号 - 13`。
//! 显式覆盖 `*.fontOffset` 是相对当前标准字号的固定差值，不是默认 Δ 的增量。
//! 最终字号统一 `round_tenth(standard + offset)` 并夹在角色旧有效范围内，保证标准 12–18 时仍在旧范围。

use std::sync::atomic::{AtomicU64, Ordering};

use super::draw::TextAlign;
use super::painter::Painter;
use super::ui_params::UiParams;
use crate::contracts::settings::ApplicationPreferences;

/// 标准文本字号的设置下限（与设置契约一致）。
pub(crate) const STANDARD_MIN: f32 = 12.;
/// 标准文本字号的设置上限（与设置契约一致）。
pub(crate) const STANDARD_MAX: f32 = 18.;
/// 既有 13px 基线，角色默认差值据此计算。
pub(crate) const BASELINE_STANDARD: f32 = 13.;
/// 所有角色字号共用的语言标记（进入文本缓存键）。
pub(crate) const TEXT_LANGUAGE: &str = "zh-CN";

/// 字体身份代次：由实际解析出的字族与私有字体源一起决定，变化时所有文本缓存必须失效。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct FontGeneration(u64);

impl FontGeneration
{
    /// 尚未采纳绘制字体的初始代次。
    pub(crate) const ZERO: Self = Self(0);

    /// 取得下一个进程内非零代次；仅字体测量入口在实际字体源变化时调用。
    pub(crate) fn next() -> Self { Self(NEXT_GENERATION.fetch_add(1, Ordering::Relaxed).max(1)) }

    /// 原始序值，供布局哈希键使用。
    pub(crate) const fn raw(self) -> u64 { self.0 }
}

/// 进程内字体代次发号器；零保留给“尚未采纳字体”。
static NEXT_GENERATION: AtomicU64 = AtomicU64::new(1);

/// 排版角色：每个角色既有 13px 基线的字号，也有旧设置键允许的最终字号范围。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Role
{
    Standard,
    Secondary,
    Detail,
    CardTitle,
    ReducedCardTitle,
    FenceTitle,
    FenceMemberName,
    DesktopItemName,
    CollectSubtitle,
    CollectRowTitle,
    CollectRowDetail,
    CollectStatus,
    IslandCardTitle,
    IslandPlugin,
    IslandMessage,
    IslandWeatherTempExpanded,
    IslandWeatherTempFolded,
    IslandWeatherCondExpanded,
    IslandWeatherCondFolded,
    IslandWeatherDetailExpanded,
    IslandWeatherDetailFolded,
    IslandWeatherHourFolded,
    IslandWeatherHourExpanded,
    IslandWeatherForecast,
    IslandHoverTitle,
    IslandHoverArtist,
    IslandHoverMeta,
    IslandMusicTitle,
    IslandMusicSource,
    IslandMusicTime,
    IslandLyricCurrent,
    IslandLyricOther,
    IslandCapsuleCount,
    IslandCapsuleTime,
    DesktopWeatherTemp,
    DesktopWeatherCond,
    DesktopWeatherDetail,
    DesktopWeatherHourTime,
    DesktopWeatherHourTemp,
    DesktopWeatherDayDate,
    DesktopWeatherDayTemp,
    DesktopWeatherSource,
    DesktopMusicTitle,
    DesktopMusicArtist,
    DesktopMusicSource,
    PreviewTitle,
    PreviewText,
    PreviewCode,
    MenuRow,
    ToastText,
    PortalCrumb,
    PortalEntry,
}

/// 角色规格：13px 基线的默认绝对字号，以及旧键允许的最终绝对字号范围。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct RoleSpec
{
    pub baseline: f32,
    pub min: f32,
    pub max: f32,
}

impl Role
{
    /// 全部角色，供默认角色表与范围审计逐项验证。
    pub(crate) const ALL: &'static [Role] = &[
        Role::Standard,
        Role::Secondary,
        Role::Detail,
        Role::CardTitle,
        Role::ReducedCardTitle,
        Role::FenceTitle,
        Role::FenceMemberName,
        Role::DesktopItemName,
        Role::CollectSubtitle,
        Role::CollectRowTitle,
        Role::CollectRowDetail,
        Role::CollectStatus,
        Role::IslandCardTitle,
        Role::IslandPlugin,
        Role::IslandMessage,
        Role::IslandWeatherTempExpanded,
        Role::IslandWeatherTempFolded,
        Role::IslandWeatherCondExpanded,
        Role::IslandWeatherCondFolded,
        Role::IslandWeatherDetailExpanded,
        Role::IslandWeatherDetailFolded,
        Role::IslandWeatherHourFolded,
        Role::IslandWeatherHourExpanded,
        Role::IslandWeatherForecast,
        Role::IslandHoverTitle,
        Role::IslandHoverArtist,
        Role::IslandHoverMeta,
        Role::IslandMusicTitle,
        Role::IslandMusicSource,
        Role::IslandMusicTime,
        Role::IslandLyricCurrent,
        Role::IslandLyricOther,
        Role::IslandCapsuleCount,
        Role::IslandCapsuleTime,
        Role::DesktopWeatherTemp,
        Role::DesktopWeatherCond,
        Role::DesktopWeatherDetail,
        Role::DesktopWeatherHourTime,
        Role::DesktopWeatherHourTemp,
        Role::DesktopWeatherDayDate,
        Role::DesktopWeatherDayTemp,
        Role::DesktopWeatherSource,
        Role::DesktopMusicTitle,
        Role::DesktopMusicArtist,
        Role::DesktopMusicSource,
        Role::PreviewTitle,
        Role::PreviewText,
        Role::PreviewCode,
        Role::MenuRow,
        Role::ToastText,
        Role::PortalCrumb,
        Role::PortalEntry,
    ];

    /// 角色的基线字号与旧键有效范围。
    pub(crate) const fn spec(self) -> RoleSpec
    {
        use Role::*;
        match self
        {
            Standard | CardTitle | FenceTitle | CollectStatus | IslandCardTitle | IslandPlugin | IslandHoverTitle | IslandMusicTitle | IslandLyricCurrent | DesktopWeatherDayDate | DesktopMusicTitle | DesktopMusicArtist | PreviewText | MenuRow | PortalEntry => RoleSpec { baseline: 13., min: 6., max: 32. },
            Secondary | FenceMemberName | DesktopItemName | CollectSubtitle | CollectRowTitle | IslandMessage | IslandHoverArtist | IslandMusicSource | IslandLyricOther | IslandCapsuleCount | IslandWeatherHourFolded | DesktopMusicSource | PortalCrumb => RoleSpec { baseline: 12., min: 6., max: 32. },
            Detail | CollectRowDetail | IslandWeatherHourExpanded | IslandWeatherForecast | IslandHoverMeta | IslandMusicTime | IslandCapsuleTime | DesktopWeatherDetail | DesktopWeatherHourTime | DesktopWeatherDayTemp | DesktopWeatherSource => RoleSpec { baseline: 11., min: 6., max: 32. },
            ReducedCardTitle | DesktopWeatherCond | DesktopWeatherHourTemp => RoleSpec { baseline: 10., min: 6., max: 32. },
            IslandWeatherTempExpanded => RoleSpec { baseline: 20., min: 10., max: 48. },
            IslandWeatherTempFolded => RoleSpec { baseline: 18., min: 10., max: 48. },
            IslandWeatherCondExpanded => RoleSpec { baseline: 13., min: 8., max: 28. },
            IslandWeatherCondFolded => RoleSpec { baseline: 12., min: 8., max: 28. },
            IslandWeatherDetailExpanded => RoleSpec { baseline: 11., min: 8., max: 24. },
            IslandWeatherDetailFolded => RoleSpec { baseline: 12., min: 8., max: 24. },
            DesktopWeatherTemp => RoleSpec { baseline: 40., min: 6., max: 64. },
            PreviewTitle => RoleSpec { baseline: 18., min: 10., max: 40. },
            PreviewCode => RoleSpec { baseline: 12., min: 8., max: 32. },
            ToastText => RoleSpec { baseline: 13., min: 8., max: 32. },
        }
    }

    /// 13px 基线的角色绝对字号。
    pub(crate) fn baseline(self) -> f32 { self.spec().baseline }

    /// 未配置覆盖时的默认差值（固定 DIP，不是倍率）。
    pub(crate) fn default_delta(self) -> f32 { self.spec().baseline - BASELINE_STANDARD }

    /// 旧键换算出的显式差值范围：保证标准 12–18 下最终字号都落在旧有效范围。
    pub(crate) fn delta_bounds(self) -> (f32, f32)
    {
        let spec = self.spec();
        (spec.min - STANDARD_MIN, spec.max - STANDARD_MAX)
    }

    /// 角色最终字号范围。
    pub(crate) fn effective_bounds(self) -> (f32, f32)
    {
        let spec = self.spec();
        (spec.min, spec.max)
    }
}

/// 文本排版模式：Caption 单行省略、Text 折行、Tabular 表格数字。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TextWrap
{
    /// 单行不折行，超宽由绘制端省略（NO_WRAP）。
    Caption,
    /// 按宽度折行；`max_lines=0` 表示不限行，否则高度只取前 N 条真实行高。
    Wrap { max_lines: u16 },
    /// 单行不折行并启用等宽表格数字。
    Tabular,
}

/// 文本样式：最终字号、字重、对齐与换行模式；颜色属于具体绘制指令，不进入量测键。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct TextStyle
{
    pub size: f32,
    pub weight: u16,
    pub align: TextAlign,
    pub wrap: TextWrap,
}

impl TextStyle
{
    /// 单行省略样式。
    pub(crate) fn caption(size: f32, weight: u16) -> Self { Self { size, weight, align: TextAlign::Start, wrap: TextWrap::Caption } }

    /// 折行正文样式；`max_lines=0` 为不限行。
    pub(crate) fn wrapped(size: f32, weight: u16, max_lines: u16) -> Self { Self { size, weight, align: TextAlign::Start, wrap: TextWrap::Wrap { max_lines } } }

    /// 等宽表格数字单行样式（时钟等独立用途不经过角色字号）。
    pub(crate) fn tabular(size: f32, weight: u16) -> Self { Self { size, weight, align: TextAlign::Start, wrap: TextWrap::Tabular } }

    /// 换一种对齐方式；不改变字号与换行模式。
    pub(crate) fn with_align(mut self, align: TextAlign) -> Self
    {
        self.align = align;
        self
    }

    /// 是否为单行（Caption 或 Tabular）。
    pub(crate) fn single_line(&self) -> bool { !matches!(self.wrap, TextWrap::Wrap { .. }) }
}

/// 按标准字号解析角色最终字号与文本样式的只读入口。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Typography
{
    standard: f32,
}

impl Typography
{
    /// 从校验后的应用偏好读取标准文本字号。
    pub(crate) fn from_preferences(preferences: &ApplicationPreferences) -> Self { Self::new(preferences.font_size as f32) }

    /// 按标准字号创建；越界输入与设置契约一样夹到 12–18。
    pub(crate) fn new(standard: f32) -> Self
    {
        let standard = if standard.is_finite() { standard.clamp(STANDARD_MIN, STANDARD_MAX) } else { BASELINE_STANDARD };
        Self { standard }
    }

    /// 当前标准文本字号。
    pub(crate) fn standard(&self) -> f32 { self.standard }

    /// 角色默认字号：标准字号 + 角色默认 Δ。
    pub(crate) fn size(&self, role: Role) -> f32 { self.size_at_offset(role, role.default_delta()) }

    /// 角色最终字号：标准字号 + 显式差值，统一保留十分位并夹在角色旧有效范围。
    pub(crate) fn size_at_offset(&self, role: Role, offset: f32) -> f32
    {
        let offset = if offset.is_finite() { offset } else { role.default_delta() };
        let standard = self.resolve_offset(role, offset);
        let (min, max) = role.effective_bounds();
        round_tenth(standard).clamp(min, max)
    }

    /// 显式覆盖存在时使用固定差值，否则使用角色默认 Δ；只解析一层，不相加。
    pub(crate) fn size_with_override(&self, role: Role, offset: Option<f32>) -> f32 { self.size_at_offset(role, offset.unwrap_or_else(|| role.default_delta())) }

    /// 通过 `UiParams` 的覆盖层解析角色最终字号：键缺失回退角色默认 Δ。
    pub(crate) fn size_for_key(&self, params: &UiParams, key: &str, role: Role) -> f32 { self.size_at_offset(role, params.font_offset(key, role)) }

    /// 解析带全局键回退的角色最终字号（如 `official.title.fontOffset`）。
    pub(crate) fn size_for_scoped_key(&self, params: &UiParams, scope: &str, suffix: &str, role: Role) -> f32 { self.size_at_offset(role, params.font_offset_scoped(scope, suffix, role)) }

    /// 生成角色默认样式的文本样式。
    pub(crate) fn style(&self, role: Role, weight: u16, wrap: TextWrap) -> TextStyle { self.style_at_offset(role, role.default_delta(), weight, wrap) }

    /// 生成指定最终字号/差值的文本样式。
    pub(crate) fn style_at_offset(&self, role: Role, offset: f32, weight: u16, wrap: TextWrap) -> TextStyle
    {
        TextStyle { size: self.size_at_offset(role, offset), weight, align: TextAlign::Start, wrap }
    }

    /// 生成带可选显式差值的样式（覆盖缺失用角色默认）。
    pub(crate) fn style_with_override(&self, role: Role, offset: Option<f32>, weight: u16, wrap: TextWrap) -> TextStyle
    {
        TextStyle { size: self.size_with_override(role, offset), weight, align: TextAlign::Start, wrap }
    }

    /// 显式差值的最终字号（浮层诊断复用）：范围由 `UiParams` 的差值上下界换算。
    pub(crate) fn final_size_from_bounds(standard: f32, offset: f32, min_delta: f32, max_delta: f32) -> f32
    {
        let standard = if standard.is_finite() { standard.clamp(STANDARD_MIN, STANDARD_MAX) } else { BASELINE_STANDARD };
        let offset = if offset.is_finite() { offset } else { 0. };
        round_tenth(standard + offset).clamp(min_delta + STANDARD_MIN, max_delta + STANDARD_MAX)
    }

    /// 纯函数：标准字号 + 有限差值；非有限值回退默认差值。
    fn resolve_offset(&self, role: Role, offset: f32) -> f32
    {
        if offset.is_finite()
        {
            self.standard + offset
        }
        else
        {
            self.standard + role.default_delta()
        }
    }

}

/// 字号量化到 0.1 DIP；与文本格式缓存键一致。
pub(crate) fn round_tenth(size: f32) -> f32 { (size * 10.).round() / 10. }

/// 与绘制器绑定的量测入口：先让测量器采纳这份绘制器的实际字族与私有字体，再走同一个 DirectWrite 文本引擎。
/// 错误直接返回，不用字符估算冒充真实布局尺寸；旧 `text_metrics::caption_width` 等兼容函数只服务尚未迁移的绝对字号调用。
pub(crate) struct TextMeasure<'a>
{
    painter: &'a mut Painter,
}

impl<'a> TextMeasure<'a>
{
    /// 借用绘制器作为文本引擎的唯一字体来源。
    pub(crate) fn new(painter: &'a mut Painter) -> Self { Self { painter } }

    /// 单行固有宽度（Caption / Wrap / Tabular 由样式决定）；失败返回 DirectWrite 错误。
    pub(crate) fn width(&mut self, text: &str, style: &TextStyle) -> windows::core::Result<f32> { self.painter.measure_width(text, style) }

    /// 给定宽度下按真实排版折行的自然高度；Wrap 的 `max_lines` 非零时只累计前 N 条真实行高。
    pub(crate) fn wrapped_height(&mut self, text: &str, style: &TextStyle, width: f32) -> windows::core::Result<f32> { self.painter.measure_wrapped_height(text, style, width) }
}

#[cfg(test)]
mod tests
{
    use super::*;

    /// 角色表默认 Δ 与 13px 基线逐一相符，且默认字号与显式差值范围自洽。
    #[test]
    fn role_defaults_match_the_13px_baseline()
    {
        let expected = [
            (Role::Standard, 13.),
            (Role::Secondary, 12.),
            (Role::Detail, 11.),
            (Role::CardTitle, 13.),
            (Role::ReducedCardTitle, 10.),
            (Role::CollectRowTitle, 12.),
            (Role::CollectRowDetail, 11.),
            (Role::IslandWeatherTempExpanded, 20.),
            (Role::IslandWeatherTempFolded, 18.),
            (Role::IslandWeatherCondExpanded, 13.),
            (Role::IslandWeatherCondFolded, 12.),
            (Role::IslandWeatherDetailExpanded, 11.),
            (Role::IslandWeatherDetailFolded, 12.),
            (Role::IslandWeatherHourFolded, 12.),
            (Role::IslandWeatherHourExpanded, 11.),
            (Role::IslandWeatherForecast, 11.),
            (Role::IslandMusicSource, 12.),
            (Role::IslandMusicTime, 11.),
            (Role::IslandLyricCurrent, 13.),
            (Role::IslandLyricOther, 12.),
            (Role::IslandCapsuleCount, 12.),
            (Role::IslandCapsuleTime, 11.),
            (Role::DesktopWeatherTemp, 40.),
            (Role::DesktopWeatherCond, 10.),
            (Role::DesktopWeatherDetail, 11.),
            (Role::DesktopWeatherHourTime, 11.),
            (Role::DesktopWeatherHourTemp, 10.),
            (Role::DesktopWeatherDayDate, 13.),
            (Role::DesktopWeatherDayTemp, 11.),
            (Role::DesktopMusicSource, 12.),
            (Role::PreviewTitle, 18.),
            (Role::PreviewText, 13.),
            (Role::PreviewCode, 12.),
            (Role::MenuRow, 13.),
            (Role::ToastText, 13.),
            (Role::PortalCrumb, 12.),
            (Role::PortalEntry, 13.),
        ];
        for (role, baseline) in expected
        {
            assert_eq!(role.baseline(), baseline, "{role:?}");
            assert_eq!(role.default_delta(), baseline - 13., "{role:?}");
        }
        let typography = Typography::new(13.);
        for &role in Role::ALL
        {
            let (min, max) = role.effective_bounds();
            let (dmin, dmax) = role.delta_bounds();
            assert!((role.default_delta() - (role.baseline() - 13.)).abs() < f32::EPSILON, "{role:?}");
            assert_eq!(typography.size(role), role.baseline(), "{role:?} 13px 基线应保持原字号");
            assert_eq!((dmin + 12., dmax + 18.), (min, max), "{role:?} 差值范围应换回旧绝对范围");
            assert!((dmin..=dmax).contains(&role.default_delta()), "{role:?} 默认差值应在允许范围");
            for standard in 12..=18
            {
                for delta in [dmin, role.default_delta(), dmax]
                {
                    let final_size = Typography::new(standard as f32).size_at_offset(role, delta);
                    assert!((min..=max).contains(&final_size), "{role:?} 标准 {standard} Δ{delta} 越出旧有效范围：{final_size}");
                }
            }
        }
    }

    /// 标准文本从 12 到 18 改变时，所有角色同增同减，差值固定。
    #[test]
    fn standard_size_shifts_every_role_by_the_same_amount()
    {
        for &role in Role::ALL
        {
            let base = Typography::new(13.).size(role);
            for standard in [12., 13., 14., 15., 18.]
            {
                assert_eq!(Typography::new(standard).size(role), base + standard - 13., "{role:?} 标准 {standard}");
            }
        }
    }

    /// 显式 D 是固定差值：不随默认 Δ 相加；标准 14 + 标题显式 +4 = 18，标准 15 + 4 = 19。
    #[test]
    fn explicit_offset_is_fixed_and_never_adds_role_default()
    {
        let title = Role::ReducedCardTitle;
        assert_eq!(title.default_delta(), -3.);
        let typography14 = Typography::new(14.);
        assert_eq!(typography14.size_with_override(title, Some(4.)), 18., "14 + 4 不叠加默认 −3");
        assert_eq!(typography14.size_with_override(title, None), 11., "缺失覆盖回退默认 −3");
        assert_eq!(Typography::new(15.).size_at_offset(title, 4.), 19.);
        assert_eq!(Typography::new(12.).size_at_offset(title, 4.), 16.);
        assert_eq!(Typography::new(13.).size(title), 10., "默认 13 基线不回归");
        assert_eq!(Typography::new(13.).size(Role::PreviewTitle), 18., "预览标题默认 +5");
        assert_eq!(Typography::new(14.).size(Role::PreviewTitle), 19., "预览标题随后标准同移");
    }

    /// 标准字号只能 12–18；异常输入夹回边界，非有限差值回退默认。
    #[test]
    fn typography_clamps_and_rejects_non_finite_offsets()
    {
        assert_eq!(Typography::new(1.).standard(), 12.);
        assert_eq!(Typography::new(99.).standard(), 18.);
        assert_eq!(Typography::new(f32::NAN).standard(), 13.);
        let title = Role::CardTitle;
        assert_eq!(Typography::new(14.).size_at_offset(title, f32::INFINITY), 14.);
        assert_eq!(Typography::new(14.).size_at_offset(title, f32::NAN), 14.);
        // 越界差值由 UiParams 拒绝并诊断；Typography 自身只做边界防守夹紧。
        assert_eq!(Typography::new(18.).size_at_offset(title, 99.), 32.);
        assert_eq!(Typography::new(12.).size_at_offset(Role::PreviewTitle, -99.), 10.);
    }

    /// 文本样式构造保留角色最终字号与模式，量化到 0.1。
    #[test]
    fn styles_carry_final_size_weight_and_wrap_mode()
    {
        let typography = Typography::new(14.);
        let caption = typography.style_at_offset(Role::ReducedCardTitle, 4., 650, TextWrap::Caption);
        assert_eq!(caption, TextStyle { size: 18., weight: 650, align: TextAlign::Start, wrap: TextWrap::Caption });
        assert!(caption.single_line());
        let wrapped = caption.with_align(TextAlign::End);
        assert!(wrapped.single_line());
        assert_eq!(wrapped.align, TextAlign::End);
        let body = TextStyle::wrapped(13.04, 400, 2);
        assert_eq!((body.wrap, body.single_line()), (TextWrap::Wrap { max_lines: 2 }, false));
        assert!(TextStyle::tabular(20., 400).single_line());
        assert_eq!(Typography::new(14.).size_at_offset(Role::CardTitle, 0.06), 14.1);
    }

    /// 字体代次每次字体源变化都递增；零代次留给“尚未采纳”。
    #[test]
    fn font_generation_starts_nonzero_and_is_unique()
    {
        let a = FontGeneration::next();
        let b = FontGeneration::next();
        assert_ne!(a, FontGeneration::ZERO);
        assert_ne!(b, FontGeneration::ZERO);
        assert_ne!(a, b);
        assert_eq!(FontGeneration::ZERO.raw(), 0);
    }

    /// 诊断用的最终字号与角色解析保持同一公式。
    #[test]
    fn final_size_from_bounds_matches_role_resolution()
    {
        for &role in Role::ALL
        {
            let (min_delta, max_delta) = role.delta_bounds();
            for standard in [12., 14., 18.]
            {
                for offset in [min_delta, role.default_delta(), max_delta, 4.]
                {
                    assert_eq!(Typography::final_size_from_bounds(standard, offset, min_delta, max_delta), Typography::new(standard).size_at_offset(role, offset), "{role:?}");
                }
            }
        }
    }
}

//! 原生呈现的主题数据：把偏好外观与主题声明的围栏令牌落成可绘制的颜色表。
//!
//! 原生路径不加载主题样式表（ADR-0053 阶段 4「主题数据化」）：主题把桌面围栏令牌写进
//! `theme.json` 的 `ui` 段（`fence.color.*`/`menu.color.*`/`decoration.*`），这里按当前深浅模式合并到内置值上，并把焦点边框接到桌面强调色
//! （主题变量契约：`--fence-focus-border` 由 `--desktop-accent` 派生）。主题数据只在键或文件指纹变化时重读，
//! 每帧绘制不碰磁盘；读不到就回落到内置值，不编造主题色。

use std::sync::Mutex;

use crate::contracts::settings::{ApplicationPreferences, ApplicationTheme};
use crate::contracts::{FenceItemTextShadow, FenceTokens};
use crate::native_ui::render::draw::Color;
use crate::native_ui::render_tree::{ThemeToken, TokenPalette};

const FALLBACK_ACCENT: Color = Color::rgba(0x25, 0x63, 0xeb, 0xff); // 与偏好默认强调色一致。

/// 一次解析出的原生主题：围栏颜色表、项目名称阴影开关、自绘菜单颜色与 UI 参数。
#[derive(Clone, Debug, PartialEq)]
pub struct NativeTheme
{
    pub palette: TokenPalette,
    pub dark: bool, // 实际深浅：跟随系统时已展开，绘制方不再自己判断偏好。
    pub item_text_shadow: bool,
    pub menu: MenuColors,
    pub decor: NativeDecor,
    /// 主题 `ui` 段里的数值参数（扁平键 → 值）；非数值类型留给后续阶段。
    pub ui: std::collections::BTreeMap<String, f32>,
}

/// 已解析的主题装饰：颜色与数值都过了注册校验，绘制方直接消费；缺省即不装饰。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct NativeDecor
{
    pub fill: Option<Color>,                   // 表面填充色。
    pub border: Option<Color>,                 // 边框色。
    pub title_rule: Option<Color>,             // 标题下细线。
    pub gradient: Option<(Color, Color, f32)>, // 表面渐变（两色 + 角度）。
    pub shadow: Option<(Color, f32)>,          // 投影（颜色、模糊）；垂直偏移由 ui 键 official.card.shadow.offsetY 提供。
    pub texture: Option<(Color, f32)>,         // 扫描线（颜色含不透明度、行距）。
    pub overlay: Option<(Color, bool)>,        // 覆盖层（颜色、是否扫描线）。
    pub light: Option<(Color, f32)>,           // 冷光（颜色、强度 0–1）。
    pub title_weight: Option<u16>,             // 标题字重覆盖。
    pub title_letter_spacing: Option<f32>,     // 标题字距（DIP）。
    pub tabular_numbers: Option<bool>,         // 等宽数字开关。
    pub motion_ms: Option<f32>,                // 装饰过渡时长。
    pub bevel: Option<f32>,                    // 45° 切角尺寸。
    pub blur: Option<f32>,                     // 表面模糊半径（暂只记录）。
    pub focus_top: bool,                       // 行顶 2px 焦点条。
    pub focus_duration_ms: Option<f32>,        // 焦点条展开时长（缺省 500ms）。
    pub corner_ticks: bool,                    // 四角刻线。
    pub selection_wash: bool,                  // 选中/悬停走中性提亮 + 发丝边。
    pub plate_material: bool,                  // 内高光/内暗边 + 深浅两套投影。
}

/// 自绘菜单的一套颜色；主题只声明表面/边框/文字与悬停底色四项，其余沿用内置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MenuColors
{
    pub surface: Color,
    pub border: Color,
    pub text: Color,
    pub muted: Color,
    pub danger: Color,
    pub hover: Option<Color>, // 主题声明的行悬停底色；缺省用强调色 18%。
    pub accent: Color,
    pub focus: Color,       // 行顶焦点条色（`--color-focus`，浅色已压暗）。
    pub focus_top: bool,    // 主题声明 focus.style=top：高亮行改画行顶 2px 焦点条。
    pub corner_ticks: bool, // 主题声明 ticks.style=corners：菜单四角刻线。
    pub animate: bool,      // 有效界面动效开关：高亮行焦点条从左展开；关闭时直接整条。
    pub focus_duration_ms: f32, // 焦点条展开时长（主题 decoration.focus.durationMs，缺省 500ms）。
}

impl MenuColors
{
    /// 内置菜单颜色：深浅默认值 + 强调色，不读主题数据。
    pub(super) fn builtin(dark: bool, accent: Color) -> Self
    {
        if dark
        {
            Self { surface: Color::rgba(0x20, 0x26, 0x28, 0xF2), border: Color::rgba(0xD2, 0xE0, 0xE3, 0x3D), text: Color::rgba(0xE8, 0xEF, 0xF0, 0xFF), muted: Color::rgba(0xA8, 0xB4, 0xB6, 0xFF), danger: Color::rgba(0xF0, 0x8A, 0x80, 0xFF), hover: None, accent, focus: accent, focus_top: false, corner_ticks: false, animate: false, focus_duration_ms: 500. }
        }
        else
        {
            Self { surface: Color::rgba(0xB9, 0xB9, 0xB9, 0xF2), border: Color::rgba(0x37, 0x42, 0x45, 0x2E), text: Color::rgba(0x20, 0x25, 0x26, 0xFF), muted: Color::rgba(0x5C, 0x66, 0x68, 0xFF), danger: Color::rgba(0xA3, 0x21, 0x18, 0xFF), hover: None, accent, focus: accent, focus_top: false, corner_ticks: false, animate: false, focus_duration_ms: 500. }
        }
    }
}

/// 列表行（门户、收集箱）的选中/悬停与行顶焦点条样式：由主题 `decoration.*` 与偏好动效开关解析。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RowStyle
{
    pub focus: Color,     // 行顶 2px 焦点条色（`--fence-focus-border`，浅色已压暗）。
    pub border: Color,    // 中性发丝边框（`--fence-border`）。
    pub ink: Color,       // 中性行底用的文字墨色（`--fence-text`）。
    pub focus_top: bool,  // 行顶焦点条。
    pub wash: bool,       // 选中/悬停用中性提亮 + 发丝边。
    pub animate: bool,    // 有效界面动效开关（偏好与系统动效合并后）。
    pub duration_ms: f32, // 焦点条展开时长。
}

impl Default for RowStyle
{
    /// 内置默认：不带主题装饰，保留旧的行底与边框绘制。
    fn default() -> Self { Self { focus: Color::TRANSPARENT, border: Color::TRANSPARENT, ink: Color::TRANSPARENT, focus_top: false, wash: false, animate: false, duration_ms: 500. } }
}

impl RowStyle
{
    /// 从已解析的桌面主题构造行样式；颜色缺省回落到内置围栏色。
    pub(in crate::native_ui::render) fn from_theme(theme: &NativeTheme, p: &ApplicationPreferences) -> Self { Self { focus: theme.palette.resolve_name("--fence-focus-border").unwrap_or(FALLBACK_ACCENT), border: theme.palette.resolve_name("--fence-border").unwrap_or(Color::rgba(0xd2, 0xe0, 0xe3, 0x61)), ink: theme.palette.resolve_name("--fence-text").unwrap_or(Color::rgba(0xe8, 0xef, 0xf0, 0xff)), focus_top: theme.decor.focus_top, wash: theme.decor.selection_wash, animate: crate::native_ui::render::focus_bar::animations_enabled(p), duration_ms: theme.decor.focus_duration_ms.unwrap_or(500.) } }
}

/// 原生主题的作用域：桌面（含菜单/预览/重命名）与浮岛各自解析，互不借用缓存。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::native_ui::render) enum ThemeScope
{
    Desktop,
    Island,
    Interface,
}

impl ThemeScope
{
    fn index(self) -> usize
    {
        match self
        {
            Self::Desktop => 0,
            Self::Island => 1,
            Self::Interface => 2,
        }
    }
}

/// 一个作用域缓存的解析结果；主题文件指纹变化时重读。
struct CachedTheme
{
    key: String,
    theme: NativeTheme,
    source: Option<(std::path::PathBuf, (u64, u64))>,
}

/// 解析当前偏好对应的桌面主题：读当前主题插件的 `theme.json`，失败回落到内置值。
pub(super) fn resolve(p: &ApplicationPreferences) -> NativeTheme { resolve_for(p, ThemeScope::Desktop) }

/// 按作用域解析主题；linked 时三个作用域都取顶层 interface canonical，separate 时各取各组。
pub(in crate::native_ui::render) fn resolve_for(p: &ApplicationPreferences, scope: ThemeScope) -> NativeTheme
{
    // 「跟随系统」的深浅值随系统切换：把它并进缓存键，系统变化后的下一次解析不读旧主题。
    let system_dark = crate::backend::platform::windows::system_theme::system_dark();
    let (mode, custom_accent, use_windows_accent) = scope_appearance(p, scope);
    let accent = effective_accent(use_windows_accent, &custom_accent);
    let key = format!("{scope:?}|{}|{}|{:?}|{}|{}", p.theme_plugin_id.as_deref().unwrap_or("-"), accent.to_hex_rgb(), mode as u8, p.plugin_directory, system_dark);
    // 三个作用域各一格：桌面每帧解析、浮岛重开与菜单弹出交错时不会互相踢缓存或串色。
    static CACHE: Mutex<[Option<CachedTheme>; 3]> = Mutex::new([None, None, None]);
    let slot = scope.index();
    {
        let cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
        if let Some(cached) = cache[slot].as_ref().filter(|cached| cached.key == key)
        {
            // 主题文件修改后指纹变化，下一次解析重读，不必重启；文件缺失时沿用上次结果。
            let fresh = cached.source.as_ref().is_none_or(|(folder, stamp)| theme_stamp(folder) == Some(*stamp));
            if fresh
            {
                return cached.theme.clone();
            }
        }
    }
    let loaded = active_theme_tokens(p); // 读盘只发生在键或文件指纹变化时。
    let source = loaded.as_ref().and_then(|(_, folder)| theme_stamp(folder).map(|stamp| (folder.clone(), stamp)));
    let theme = theme_from_scope(p, scope, loaded.as_ref().map(|(tokens, _)| tokens), system_dark);
    CACHE.lock().unwrap_or_else(|error| error.into_inner())[slot] = Some(CachedTheme { key, theme: theme.clone(), source });
    theme
}

/// 取一个作用域实际生效的外观；linked 时以顶层界面字段为准，旧浮岛配置回落桌面组。
fn scope_appearance(p: &ApplicationPreferences, scope: ThemeScope) -> (ApplicationTheme, String, bool)
{
    match scope
    {
        ThemeScope::Desktop =>
        {
            let appearance = p.resolved_desktop_appearance();
            (appearance.theme, appearance.accent_color, appearance.use_windows_accent_color)
        }
        ThemeScope::Island =>
        {
            let appearance = p.resolved_island_appearance();
            (appearance.theme, appearance.accent_color, appearance.use_windows_accent_color)
        }
        // 界面与菜单组：菜单、悬浮菜单与设置页共用同一组顶层外观字段。
        ThemeScope::Interface => (p.theme, p.accent_color.clone(), p.use_windows_accent_color),
    }
}

/// 有效强调色：开启 Windows 主题色且系统色已缓存时用系统色，否则保留自定义色。
fn effective_accent(use_windows_accent: bool, custom: &str) -> Color
{
    if use_windows_accent && let Some([red, green, blue]) = crate::backend::platform::windows::system_theme::system_accent()
    {
        return Color::rgba(red, green, blue, 0xff);
    }
    crate::native_ui::render::input::parse_hex_color(custom, FALLBACK_ACCENT)
}

/// 桌面当前有效强调色：桌面 focus、拖拽、预览框、框选、重命名与主题共用同一来源。
pub(in crate::native_ui::render) fn desktop_accent(p: &ApplicationPreferences) -> Color
{
    let appearance = p.resolved_desktop_appearance();
    effective_accent(appearance.use_windows_accent_color, &appearance.accent_color)
}

/// 主题数据文件的内容指纹：修改时间 + 字节数；读不到元数据时返回空。
fn theme_stamp(folder: &std::path::Path) -> Option<(u64, u64)>
{
    let meta = std::fs::metadata(folder.join("theme.json")).ok()?;
    let modified = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_nanos() as u64;
    Some((modified, meta.len()))
}

/// 内置主题（不读盘、不读系统）：测试用，固定按深色系统值保持既有断言。
#[cfg(test)]
pub(super) fn builtin(p: &ApplicationPreferences) -> NativeTheme { theme_from(p, None, true) }

/// 偏好模式落成实际深浅：跟随系统时取系统应用模式值。
fn mode_is_dark(mode: ApplicationTheme, system_dark: bool) -> bool
{
    match mode
    {
        ApplicationTheme::Light => false,
        ApplicationTheme::Dark => true,
        ApplicationTheme::System => system_dark,
    }
}

/// 由偏好与主题令牌构造桌面作用域主题（不读盘，便于单测）。
#[cfg(test)]
fn theme_from(p: &ApplicationPreferences, tokens: Option<&crate::backend::features::component_runtime::ThemeTokenData>, system_dark: bool) -> NativeTheme { theme_from_scope(p, ThemeScope::Desktop, tokens, system_dark) }

/// 由偏好与主题令牌构造指定作用域主题；深浅与强调色都来自该作用域。
fn theme_from_scope(p: &ApplicationPreferences, scope: ThemeScope, tokens: Option<&crate::backend::features::component_runtime::ThemeTokenData>, system_dark: bool) -> NativeTheme
{
    let (mode, custom_accent, use_windows_accent) = scope_appearance(p, scope);
    let dark = mode_is_dark(mode, system_dark);
    let mut palette = if dark { TokenPalette::dark() } else { TokenPalette::light() };
    let accent = effective_accent(use_windows_accent, &custom_accent);
    // 界面强调色：浮岛色表也接收顶层界面强调色（--color-focus / --color-accent），供浮岛内容与圆环使用；
    // 浮岛自身强调色仍派生 --fence-focus-border。
    let interface_accent = match scope
    {
        ThemeScope::Island => effective_accent(p.use_windows_accent_color, &p.accent_color),
        _ => accent,
    };
    // 浅色把强调色压暗（旧 WebView 的 62% 强调色 + 38% 墨色），深色直接用强调色。
    palette.set_name("--color-accent", interface_accent);
    palette.set_name("--color-focus", focus_color(interface_accent, dark));
    palette.set(&token("--fence-focus-border"), focus_color(accent, dark));
    let set = tokens.and_then(|tokens| if dark { tokens.fence.dark.as_ref() } else { tokens.fence.light.as_ref() });
    let mut item_text_shadow = dark; // 浅色内置值不带阴影，深色带。
    if let Some(set) = set
    {
        apply_tokens(&mut palette, set);
        if let Some(shadow) = set.item_text_shadow
        {
            item_text_shadow = shadow == FenceItemTextShadow::Default;
        }
    }
    let mut menu = MenuColors::builtin(dark, accent);
    let menu_set = tokens.and_then(|tokens| if dark { tokens.menu.dark.as_ref() } else { tokens.menu.light.as_ref() });
    if let Some(set) = menu_set
    {
        if let Some(color) = set.surface.as_deref().and_then(parse_rgba)
        {
            menu.surface = color;
        }
        if let Some(color) = set.border.as_deref().and_then(parse_rgba)
        {
            menu.border = color;
        }
        if let Some(color) = set.text.as_deref().and_then(parse_rgba)
        {
            menu.text = color;
        }
        menu.hover = set.hover.as_deref().and_then(parse_rgba);
    }
    let decor = decor_from(tokens.and_then(|tokens| tokens.decoration.as_ref()));
    // 菜单与桌面焦点语言同源：行顶焦点条取界面焦点色，刻线与焦点条样式跟随主题装饰声明。
    menu.focus = palette.resolve_name("--color-focus").unwrap_or(accent);
    menu.focus_top = decor.focus_top;
    menu.corner_ticks = decor.corner_ticks;
    // 菜单高亮行的行顶焦点条与桌面共用展开时长与动效开关（关闭动效/减少动效时直接整条）。
    menu.animate = crate::native_ui::render::focus_bar::animations_enabled(p);
    menu.focus_duration_ms = decor.focus_duration_ms.unwrap_or(500.);
    // 主题 UI 参数先只取数值：颜色/字体等字符串键由 WebView 与装饰解析消费，不在原生参数表里告警。
    let mut ui = std::collections::BTreeMap::new();
    if let Some(tokens) = tokens
    {
        for (key, value) in &tokens.ui
        {
            match value.as_f64()
            {
                Some(number) if number.is_finite() => _ = ui.insert(key.clone(), number as f32),
                _ if key.starts_with("fence.color.") || key.starts_with("fence.itemTextShadow") || key.starts_with("menu.color.") || key.starts_with("decoration.") || key.starts_with("settings.") =>
                {}
                _ => crate::log_warn!("主题 ui：键 {key} 需要数值，当前值 {value} 已忽略"),
            }
        }
    }
    NativeTheme { palette, dark, item_text_shadow, menu, decor, ui }
}

/// 把主题装饰参数解析成绘制用颜色与数值；只做格式之外的默认值与透明度换算。
fn decor_from(decoration: Option<&crate::contracts::ThemeDecoration>) -> NativeDecor
{
    let mut decor = NativeDecor::default();
    let Some(decoration) = decoration
    else
    {
        return decor;
    };
    if let Some(surface) = &decoration.surface
    {
        decor.fill = surface.fill.as_deref().and_then(parse_rgba);
        decor.border = surface.border.as_deref().and_then(parse_rgba);
        decor.title_rule = surface.title_rule.as_deref().and_then(parse_rgba);
    }
    if let Some(gradient) = &decoration.gradient
        && let (Some(from), Some(to)) = (gradient.from.as_deref().and_then(parse_rgba), gradient.to.as_deref().and_then(parse_rgba))
    {
        decor.gradient = Some((from, to, gradient.angle.unwrap_or(0) as f32));
    }
    if let Some(shadow) = &decoration.shadow
        && let Some(color) = shadow.color.as_deref().and_then(parse_rgba)
    {
        decor.shadow = Some((color, shadow.blur.unwrap_or(0) as f32));
    }
    if let Some(texture) = &decoration.texture
        && texture.kind.as_deref() == Some("scanlines")
    {
        let color = texture.color.as_deref().and_then(parse_rgba).unwrap_or(Color::rgba(0, 0, 0, 0x40));
        let alpha = (texture.opacity.unwrap_or(100) as f32 / 100.).clamp(0., 1.) * color.to_unit()[3];
        decor.texture = Some((color.with_alpha(alpha), (texture.spacing.unwrap_or(4) as f32).clamp(1., 12.)));
    }
    if let Some(light) = &decoration.light
        && let Some(color) = light.hover_glow.as_deref().and_then(parse_rgba)
    {
        decor.light = Some((color, (light.intensity.unwrap_or(100) as f32 / 100.).clamp(0., 1.)));
    }
    if let Some(overlay) = &decoration.overlay
        && let Some(kind @ ("scanlines" | "vignette")) = overlay.kind.as_deref()
        && let Some(color) = overlay.color.as_deref().and_then(parse_rgba)
    {
        let alpha = (overlay.opacity.unwrap_or(100) as f32 / 100.).clamp(0., 1.) * color.to_unit()[3];
        decor.overlay = Some((color.with_alpha(alpha), kind == "scanlines"));
    }
    decor.title_weight = decoration.typography.as_ref().and_then(|typography| typography.title_weight);
    decor.title_letter_spacing = decoration.typography.as_ref().and_then(|typography| typography.title_letter_spacing).map(|spacing| spacing as f32);
    decor.tabular_numbers = decoration.typography.as_ref().and_then(|typography| typography.tabular_numbers);
    decor.motion_ms = decoration.motion.as_ref().and_then(|motion| motion.duration_ms).map(|ms| ms as f32);
    decor.bevel = decoration.bevel.as_ref().filter(|bevel| bevel.style.as_deref() == Some("bevel")).and_then(|bevel| bevel.size).map(|size| size as f32);
    decor.blur = decoration.blur.as_ref().and_then(|blur| blur.radius).map(|radius| radius as f32);
    decor.focus_top = decoration.focus.as_ref().is_some_and(|focus| focus.style.as_deref() == Some("top"));
    decor.focus_duration_ms = decoration.focus.as_ref().and_then(|focus| focus.duration_ms).map(|ms| ms as f32);
    decor.corner_ticks = decoration.ticks.as_ref().is_some_and(|ticks| ticks.style.as_deref() == Some("corners"));
    decor.selection_wash = decoration.selection.as_ref().is_some_and(|selection| selection.style.as_deref() == Some("wash"));
    decor.plate_material = decoration.material.as_ref().is_some_and(|material| material.style.as_deref() == Some("plate"));
    decor
}

/// 焦点色（`--fence-focus-border` / `--color-focus` 的浅色派生）：深色直接用强调色，
/// 浅色按旧 WebView 的 `color-mix(in srgb, accent 62%, #16181b)` 压暗，保证纸面对比度。
pub(in crate::native_ui::render) fn focus_color(accent: Color, dark: bool) -> Color
{
    if dark
    {
        return accent;
    }
    let [red, green, blue, alpha] = accent.to_unit();
    let mix = |channel: f32, ink: f32| ((channel * 0.62 + ink * 0.38) * 255.).round().clamp(0., 255.) as u8;
    Color::rgba(mix(red, 0x16 as f32 / 255.), mix(green, 0x18 as f32 / 255.), mix(blue, 0x1b as f32 / 255.), (alpha * 255.).round().clamp(0., 255.) as u8)
}

/// 把一套围栏令牌覆盖到颜色表上；颜色值已由主题注册校验过格式。
fn apply_tokens(palette: &mut TokenPalette, set: &FenceTokens)
{
    for (name, value) in [("--fence-border", &set.border), ("--fence-surface", &set.surface), ("--fence-text", &set.text), ("--fence-active", &set.active), ("--fence-warning", &set.warning), ("--fence-error", &set.error), ("--fence-muted", &set.muted)]
    {
        if let Some(color) = value.as_deref().and_then(parse_rgba)
        {
            palette.set(&token(name), color);
        }
    }
}

/// 解析 `#RRGGBB` 或 `#RRGGBBAA`；非法值返回 None（不猜颜色）。
fn parse_rgba(value: &str) -> Option<Color>
{
    let text = value.trim().strip_prefix('#')?;
    if !matches!(text.len(), 6 | 8) || !text.chars().all(|character| character.is_ascii_hexdigit())
    {
        return None;
    }
    let channel = |range: std::ops::Range<usize>| u8::from_str_radix(&text[range], 16).ok();
    let alpha = if text.len() == 8 { channel(6..8)? } else { 0xFF };
    Some(Color::rgba(channel(0..2)?, channel(2..4)?, channel(4..6)?, alpha))
}

/// 令牌名已在白名单内，解析失败属编程错误，直接取运行时名字。
fn token(name: &str) -> ThemeToken { ThemeToken::parse(name).expect("围栏令牌名在桌面层白名单") }

/// 读当前主题插件的 ui 令牌；没有主题、找不到插件或数据不合法都回落到 `None`。返回文件夹供指纹复核。
fn active_theme_tokens(p: &ApplicationPreferences) -> Option<(crate::backend::features::component_runtime::ThemeTokenData, std::path::PathBuf)>
{
    let plugin_id = p.theme_plugin_id.as_deref()?.trim();
    if plugin_id.is_empty()
    {
        return None;
    }
    let dir = super::workspace_scene::config_dir().ok()?;
    let root = crate::preferences::resolve_plugin_directory(&p.plugin_directory, &dir).ok()?;
    let folder = std::fs::read_dir(root).ok()?.flatten().map(|entry| entry.path()).find(|folder| folder.is_dir() && crate::backend::features::component_runtime::parse_plugin_ini(&std::fs::read_to_string(folder.join("manifest.ini")).unwrap_or_default()).is_ok_and(|values| values.get("id").is_some_and(|id| id.trim() == plugin_id) && values.get("role").is_some_and(|role| role.trim() == "theme")))?;
    match crate::backend::features::component_runtime::read_theme_tokens(&folder)
    {
        Ok(tokens) => Some((tokens, folder)),
        Err(reason) =>
        {
            crate::log_warn!("原生主题：围栏令牌不可用，按内置值绘制，主题={plugin_id}，原因={reason}");
            None
        }
    }
}

#[cfg(test)]
mod tests
{
    use super::*;
    use crate::contracts::ThemeFenceTokens;

    /// 主题 `ui` 只收数值；颜色等其它类型留给后续阶段，当前忽略。
    #[test]
    fn theme_ui_keeps_only_numbers()
    {
        let mut tokens = crate::backend::features::component_runtime::ThemeTokenData::default();
        tokens.ui.insert("official.weather.card.radius".to_string(), serde_json::json!(10.5));
        tokens.ui.insert("official.weather.card.fill".to_string(), serde_json::json!("#112233"));
        let theme = theme_from(&ApplicationPreferences::default(), Some(&tokens), true);
        assert_eq!(theme.ui.get("official.weather.card.radius").copied(), Some(10.5));
        assert!(!theme.ui.contains_key("official.weather.card.fill"), "非数值键当前不进入快照");
    }

    /// 一套浅色令牌覆盖内置值，焦点边框始终跟随桌面强调色。
    #[test]
    fn theme_tokens_override_builtin_palette()
    {
        let p = ApplicationPreferences { desktop_appearance: crate::contracts::settings::DesktopAppearance { theme: ApplicationTheme::Light, accent_color: "#ffb03a".to_string(), ..Default::default() }, ..Default::default() };
        let tokens = ThemeFenceTokens { light: Some(FenceTokens { border: Some("#1c1a14ff".to_string()), surface: Some("#fcfbf8db".to_string()), text: Some("#16181bff".to_string()), active: None, warning: None, error: None, muted: None, item_text_shadow: Some(FenceItemTextShadow::Default) }), dark: None };
        let theme = theme_from(&p, Some(&crate::backend::features::component_runtime::ThemeTokenData { fence: tokens, menu: Default::default(), decoration: None, ui: Default::default() }), false);
        let surface = theme.palette.resolve_name("--fence-surface").expect("应有表面色");
        assert_eq!(surface, Color::rgba(0xfc, 0xfb, 0xf8, 0xdb), "主题表面色应覆盖内置值");
        assert_eq!(theme.palette.resolve_name("--fence-border").expect("应有边框色"), Color::rgba(0x1c, 0x1a, 0x14, 0xff));
        assert_eq!(theme.palette.resolve_name("--fence-focus-border").expect("应有焦点色"), Color::rgba(0xa6, 0x76, 0x2e, 0xff), "浅色焦点边框把桌面强调色向墨色压暗");
        assert_eq!(theme.palette.resolve_name("--color-accent"), Some(Color::rgba(0xff, 0xb0, 0x3a, 0xff)), "强调色原值写入色表");
        assert_eq!(theme.palette.resolve_name("--color-focus"), Some(Color::rgba(0xa6, 0x76, 0x2e, 0xff)), "焦点色与围栏焦点同源");
        assert!(theme.item_text_shadow, "主题显式声明默认阴影");
    }

    /// 没有主题数据时用内置值：浅色不带项目名称阴影。
    #[test]
    fn builtin_theme_has_no_shadow_in_light_mode()
    {
        let light = theme_from(&ApplicationPreferences { desktop_appearance: crate::contracts::settings::DesktopAppearance { theme: ApplicationTheme::Light, ..Default::default() }, ..Default::default() }, None, true);
        assert!(!light.item_text_shadow, "显式浅色不受系统深色影响");
        let dark = theme_from(&ApplicationPreferences { desktop_appearance: crate::contracts::settings::DesktopAppearance { theme: ApplicationTheme::Dark, ..Default::default() }, ..Default::default() }, None, false);
        assert!(dark.item_text_shadow);
    }

    /// 跟随系统时按系统当前深浅取值，不再写死深色。
    #[test]
    fn system_mode_follows_system_darkness()
    {
        let follow = ApplicationPreferences::default(); // 默认偏好即跟随系统。
        assert_eq!(follow.desktop_appearance.theme, ApplicationTheme::System);
        let light = theme_from(&follow, None, false);
        assert_eq!(light.palette.resolve_name("--fence-text"), TokenPalette::light().resolve_name("--fence-text"), "系统浅色时用浅色令牌");
        assert!(!light.item_text_shadow);
        let dark = theme_from(&follow, None, true);
        assert_eq!(dark.palette.resolve_name("--fence-text"), TokenPalette::dark().resolve_name("--fence-text"), "系统深色时用深色令牌");
        assert!(dark.item_text_shadow);
    }

    /// 非法颜色值不猜默认色，原令牌保持内置值。
    #[test]
    fn invalid_color_keeps_builtin_value()
    {
        let builtin = theme_from(&ApplicationPreferences::default(), None, true).palette.resolve_name("--fence-text");
        let tokens = ThemeFenceTokens { light: None, dark: Some(FenceTokens { text: Some("rgb(1 2 3)".to_string()), ..Default::default() }) };
        let theme = theme_from(&ApplicationPreferences::default(), Some(&crate::backend::features::component_runtime::ThemeTokenData { fence: tokens, menu: Default::default(), decoration: None, ui: Default::default() }), true);
        assert_eq!(theme.palette.resolve_name("--fence-text"), builtin);
    }

    /// 主题菜单令牌覆盖内置菜单颜色，悬停底色优先用主题声明。
    #[test]
    fn theme_menu_tokens_override_builtin_menu()
    {
        use crate::contracts::{MenuTokens, ThemeMenuTokens};
        let tokens = crate::backend::features::component_runtime::ThemeTokenData { fence: Default::default(), menu: ThemeMenuTokens { light: None, dark: Some(MenuTokens { border: Some("#ff0000ff".to_string()), surface: Some("#00ff00ff".to_string()), text: None, hover: Some("#0000ff80".to_string()) }) }, decoration: None, ui: Default::default() };
        let themed = theme_from(&ApplicationPreferences::default(), Some(&tokens), true);
        assert_eq!(themed.menu.surface, Color::rgba(0x00, 0xff, 0x00, 0xff));
        assert_eq!(themed.menu.border, Color::rgba(0xff, 0x00, 0x00, 0xff));
        assert_eq!(themed.menu.hover, Some(Color::rgba(0x00, 0x00, 0xff, 0x80)));
        let builtin = theme_from(&ApplicationPreferences::default(), None, true);
        assert_eq!(builtin.menu.hover, None, "没有主题声明时用强调色 18% 的缺省悬停底");
    }

    /// 装饰参数解析：颜色、渐变角度、字重、扫描线透明度、切角与动效都落到 NativeDecor。
    #[test]
    fn decoration_resolves_into_native_decor()
    {
        use crate::contracts::{DecorationBevel, DecorationGradient, DecorationMotion, DecorationSurface, DecorationTexture, DecorationTypography, ThemeDecoration};
        let decoration = ThemeDecoration { surface: Some(DecorationSurface { fill: Some("#11223344".into()), border: Some("#556677".into()), title_rule: Some("#99aabb".into()) }), texture: Some(DecorationTexture { kind: Some("scanlines".into()), color: Some("#000000".into()), opacity: Some(50), spacing: Some(4) }), gradient: Some(DecorationGradient { from: Some("#ff0000".into()), to: Some("#0000ff".into()), angle: Some(90) }), bevel: Some(DecorationBevel { style: Some("bevel".into()), size: Some(8) }), light: Some(crate::contracts::DecorationLight { hover_glow: Some("#00f0ff".into()), intensity: Some(45) }), motion: Some(DecorationMotion { duration_ms: Some(240), easing: Some("ease-out".into()) }), typography: Some(DecorationTypography { title_weight: Some(700), title_letter_spacing: None, tabular_numbers: None }), ..Default::default() };
        let tokens = crate::backend::features::component_runtime::ThemeTokenData { fence: Default::default(), menu: Default::default(), decoration: Some(decoration), ui: Default::default() };
        let theme = theme_from(&ApplicationPreferences::default(), Some(&tokens), true);
        assert_eq!(theme.decor.fill, Some(Color::rgba(0x11, 0x22, 0x33, 0x44)));
        assert_eq!(theme.decor.border, Some(Color::rgba(0x55, 0x66, 0x77, 0xff)));
        assert_eq!(theme.decor.title_rule, Some(Color::rgba(0x99, 0xaa, 0xbb, 0xff)));
        let (from, to, angle) = theme.decor.gradient.expect("应有渐变");
        assert_eq!((from, to, angle), (Color::rgba(0xff, 0, 0, 0xff), Color::rgba(0, 0, 0xff, 0xff), 90.));
        let (texture, spacing) = theme.decor.texture.expect("应有纹理");
        assert_eq!(spacing, 4.);
        assert!((texture.to_unit()[3] - 0.5).abs() < 0.01, "不透明度 50%：{}", texture.to_unit()[3]);
        let (glow, intensity) = theme.decor.light.expect("应有冷光");
        assert_eq!(glow, Color::rgba(0x00, 0xf0, 0xff, 0xff));
        assert!((intensity - 0.45).abs() < 0.01, "冷光强度 45%：{intensity}");
        assert_eq!(theme.decor.title_weight, Some(700));
        assert_eq!(theme.decor.bevel, Some(8.));
        assert_eq!(theme.decor.motion_ms, Some(240.));
    }

    /// 主题文件修改后指纹变化，下一次解析重读，不需要重启。
    #[test]
    fn theme_file_edit_invalidates_cache()
    {
        let root = std::env::temp_dir().join(format!("desktop-tools-theme-stamp-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default()));
        let folder = root.join("主题-指纹");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("manifest.ini"), "[plugin]\nid = plugin.test-stamp\nname = 主题-指纹\nversion = 1.0.0\nrole = theme\n").unwrap();
        let write = |color: &str| std::fs::write(folder.join("theme.json"), format!(r##"{{ "appearance": {{}}, "ui": {{ "fence.color.surface": {{ "light": "{color}", "dark": "{color}" }} }} }}"##)).unwrap();
        write("#010203");
        let p = ApplicationPreferences { theme_plugin_id: Some("plugin.test-stamp".into()), plugin_directory: root.to_string_lossy().into_owned(), ..Default::default() };
        let first = resolve(&p);
        assert_eq!(first.palette.resolve_name("--fence-surface"), Some(Color::rgba(1, 2, 3, 255)));
        std::thread::sleep(std::time::Duration::from_millis(10)); // 保证修改时间与上一次不同。
        write("#040506");
        let second = resolve(&p);
        assert_eq!(second.palette.resolve_name("--fence-surface"), Some(Color::rgba(4, 5, 6, 255)), "改主题文件应让缓存失效");
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 联动时桌面与浮岛解析到同一套顶层界面外观。
    #[test]
    fn linked_scopes_share_the_interface_canonical_appearance()
    {
        let p = ApplicationPreferences { appearance_mode: crate::contracts::settings::AppearanceMode::Linked, theme: ApplicationTheme::Dark, accent_color: "#123456".into(), use_windows_accent_color: false, ..Default::default() };
        let desktop = theme_from_scope(&p, ThemeScope::Desktop, None, false);
        let island = theme_from_scope(&p, ThemeScope::Island, None, false);
        assert!(desktop.dark && island.dark, "联动时两处都取顶层深色");
        assert_eq!(desktop.palette.resolve_name("--fence-focus-border"), Some(Color::rgba(0x12, 0x34, 0x56, 0xff)));
        assert_eq!(island.palette.resolve_name("--fence-focus-border"), Some(Color::rgba(0x12, 0x34, 0x56, 0xff)));
    }

    /// 分开时浮岛用自己的深浅和强调色，桌面不受影响；旧配置的岛外观回落桌面。
    #[test]
    fn separate_island_uses_its_own_appearance_and_legacy_falls_back()
    {
        let p = ApplicationPreferences { appearance_mode: crate::contracts::settings::AppearanceMode::Separate, desktop_appearance: crate::contracts::settings::DesktopAppearance { theme: ApplicationTheme::Dark, accent_color: "#111111".into(), use_windows_accent_color: false }, island_appearance: Some(crate::contracts::settings::IslandAppearance { theme: ApplicationTheme::Light, accent_color: "#abcdef".into(), use_windows_accent_color: false }), ..Default::default() };
        let desktop = theme_from_scope(&p, ThemeScope::Desktop, None, true);
        let island = theme_from_scope(&p, ThemeScope::Island, None, true);
        assert!(desktop.dark && !island.dark, "桌面与浮岛各取自己的深浅");
        assert_eq!(desktop.palette.resolve_name("--fence-focus-border"), Some(Color::rgba(0x11, 0x11, 0x11, 0xff)));
        assert_eq!(island.palette.resolve_name("--fence-focus-border"), Some(Color::rgba(0x72, 0x88, 0x9e, 0xff)), "浮岛浅色焦点边框同样向墨色压暗");
        let legacy = ApplicationPreferences { desktop_appearance: p.desktop_appearance.clone(), ..Default::default() };
        let fallback = theme_from_scope(&legacy, ThemeScope::Island, None, true);
        assert!(fallback.dark, "旧配置岛外观缺失时回落桌面深色");
        assert_eq!(fallback.palette.resolve_name("--fence-focus-border"), Some(Color::rgba(0x11, 0x11, 0x11, 0xff)));
    }

    /// 菜单读「界面与菜单」组：分开模式下桌面网格组另换一套深浅，菜单配色仍取界面组。
    #[test]
    fn menu_colors_follow_the_interface_group_not_the_desktop_grid()
    {
        let mut p = ApplicationPreferences { appearance_mode: crate::contracts::settings::AppearanceMode::Separate, theme: ApplicationTheme::Light, accent_color: "#123456".into(), use_windows_accent_color: false, desktop_appearance: crate::contracts::settings::DesktopAppearance { theme: ApplicationTheme::Dark, accent_color: "#111111".into(), use_windows_accent_color: false }, ..Default::default() };
        let interface = resolve_for(&p, ThemeScope::Interface);
        let desktop = resolve_for(&p, ThemeScope::Desktop);
        assert!(!interface.dark && desktop.dark, "界面组浅色、桌面组深色各自生效");
        assert_ne!(interface.menu.surface, desktop.menu.surface, "菜单配色取界面组，不取桌面网格");
        p.desktop_appearance = crate::contracts::settings::DesktopAppearance { theme: ApplicationTheme::Light, accent_color: "#00ff00".into(), use_windows_accent_color: false };
        let after = resolve_for(&p, ThemeScope::Interface);
        assert_eq!((after.dark, after.menu.surface), (interface.dark, interface.menu.surface), "只改桌面组不影响菜单配色");
    }

    /// Windows 强调色只在开关开启时覆盖自定义色；系统色缓存变化会改变桌面有效色。
    #[test]
    fn windows_accent_changes_desktop_effective_accent_when_enabled()
    {
        let p = ApplicationPreferences { desktop_appearance: crate::contracts::settings::DesktopAppearance { theme: ApplicationTheme::Dark, accent_color: "#111111".into(), use_windows_accent_color: true }, ..Default::default() };
        crate::backend::platform::windows::system_theme::with_system_accent([0x12, 0x34, 0x56], || {
            assert_eq!(desktop_accent(&p).to_hex_rgb(), "#123456");
            let theme = theme_from_scope(&p, ThemeScope::Desktop, None, true);
            assert_eq!(theme.palette.resolve_name("--fence-focus-border"), Some(Color::rgba(0x12, 0x34, 0x56, 0xff)));
        });
        let custom = ApplicationPreferences { desktop_appearance: crate::contracts::settings::DesktopAppearance { use_windows_accent_color: false, ..p.desktop_appearance.clone() }, ..Default::default() };
        assert_eq!(desktop_accent(&custom).to_hex_rgb(), "#111111", "关闭开关保留自定义色");
    }

    /// 两次 scope 交错解析结果稳定：桌面第二次仍返回桌面值，不拿浮岛缓存。
    #[test]
    fn scoped_resolution_does_not_borrow_the_other_scope_cache()
    {
        let p = ApplicationPreferences { appearance_mode: crate::contracts::settings::AppearanceMode::Separate, desktop_appearance: crate::contracts::settings::DesktopAppearance { theme: ApplicationTheme::Dark, accent_color: "#224466".into(), use_windows_accent_color: false }, island_appearance: Some(crate::contracts::settings::IslandAppearance { theme: ApplicationTheme::Light, accent_color: "#aa5500".into(), use_windows_accent_color: false }), ..Default::default() };
        let desktop = resolve_for(&p, ThemeScope::Desktop);
        let island = resolve_for(&p, ThemeScope::Island);
        let desktop_again = resolve_for(&p, ThemeScope::Desktop);
        assert!(desktop.dark && !island.dark);
        assert_eq!(desktop, desktop_again, "桌面第二次解析仍是桌面 scope");
        assert_ne!(desktop.palette.resolve_name("--fence-focus-border"), island.palette.resolve_name("--fence-focus-border"));
    }

    /// 十六进制颜色解析接受 6 位与 8 位，其余一律 None。
    #[test]
    fn parses_six_and_eight_digit_colors()
    {
        assert_eq!(parse_rgba("#112233"), Some(Color::rgba(0x11, 0x22, 0x33, 0xff)));
        assert_eq!(parse_rgba("#11223344"), Some(Color::rgba(0x11, 0x22, 0x33, 0x44)));
        assert_eq!(parse_rgba("#12345"), None);
        assert_eq!(parse_rgba("112233"), None);
    }
}

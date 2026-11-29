//! 原生呈现的主题数据：把偏好外观与主题声明的围栏令牌落成可绘制的颜色表。
//!
//! 原生路径不加载主题样式表（ADR-0053 阶段 4「主题数据化」）：主题把桌面围栏令牌写进
//! `theme.json` 的 `fenceTokens`，这里按当前深浅模式合并到内置值上，并把焦点边框接到桌面强调色
//! （主题变量契约：`--fence-focus-border` 由 `--desktop-accent` 派生）。主题数据只在键变化时重读，
//! 每帧绘制不碰磁盘；读不到就回落到内置值，不编造主题色。

use std::sync::Mutex;

use crate::contracts::settings::{ApplicationPreferences, ApplicationTheme};
use crate::contracts::{FenceItemTextShadow, FenceTokens, ThemeFenceTokens};
use crate::render::draw::Color;
use crate::render_tree::{ThemeToken, TokenPalette};

const FALLBACK_ACCENT: Color = Color::rgba(0x25, 0x63, 0xeb, 0xff); // 与偏好默认强调色一致。

/// 一次解析出的原生主题：围栏颜色表、项目名称阴影开关与自绘菜单颜色。
#[derive(Clone, Debug, PartialEq)]
pub(super) struct NativeTheme
{
    pub palette: TokenPalette,
    pub item_text_shadow: bool,
    pub menu: MenuColors,
}

/// 自绘菜单的一套颜色；主题只声明表面/边框/文字与悬停底色四项，其余沿用内置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct MenuColors
{
    pub surface: Color,
    pub border: Color,
    pub text: Color,
    pub muted: Color,
    pub danger: Color,
    pub hover: Option<Color>, // 主题声明的行悬停底色；缺省用强调色 18%。
    pub accent: Color,
}

impl MenuColors
{
    /// 内置菜单颜色：深浅默认值 + 强调色，不读主题数据。
    pub(super) fn builtin(dark: bool, accent: Color) -> Self
    {
        if dark
        {
            Self { surface: Color::rgba(0x20, 0x26, 0x28, 0xF2), border: Color::rgba(0xD2, 0xE0, 0xE3, 0x3D), text: Color::rgba(0xE8, 0xEF, 0xF0, 0xFF), muted: Color::rgba(0xA8, 0xB4, 0xB6, 0xFF), danger: Color::rgba(0xF0, 0x8A, 0x80, 0xFF), hover: None, accent }
        }
        else
        {
            Self { surface: Color::rgba(0xB9, 0xB9, 0xB9, 0xF2), border: Color::rgba(0x37, 0x42, 0x45, 0x2E), text: Color::rgba(0x20, 0x25, 0x26, 0xFF), muted: Color::rgba(0x5C, 0x66, 0x68, 0xFF), danger: Color::rgba(0xA3, 0x21, 0x18, 0xFF), hover: None, accent }
        }
    }
}

/// 解析当前偏好对应的原生主题：读当前主题插件的 `theme.json`，失败回落到内置值。
pub(super) fn resolve(p: &ApplicationPreferences) -> NativeTheme
{
    let key = format!("{}|{}|{}|{:?}", p.theme_plugin_id.as_deref().unwrap_or("-"), p.desktop_appearance.accent_color, p.desktop_appearance.theme as u8, p.plugin_directory);
    static CACHE: Mutex<Option<(String, NativeTheme)>> = Mutex::new(None);
    {
        let cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
        if let Some((cached_key, theme)) = cache.as_ref().filter(|(cached_key, _)| *cached_key == key)
        {
            return theme.clone();
        }
    }
    let tokens = active_theme_tokens(p); // 读盘只发生在键变化时。
    let theme = theme_from(p, tokens.as_ref());
    *CACHE.lock().unwrap_or_else(|error| error.into_inner()) = Some((key, theme.clone()));
    theme
}

/// 内置主题（不读盘）：测试用（诊断与生产都走 resolve 读主题数据）。
#[cfg(test)]
pub(super) fn builtin(p: &ApplicationPreferences) -> NativeTheme { theme_from(p, None) }

/// 由偏好与主题令牌构造原生主题（不读盘，便于单测）。
fn theme_from(p: &ApplicationPreferences, tokens: Option<&crate::component_runtime::ThemeTokenData>) -> NativeTheme
{
    let mode = p.desktop_appearance.theme;
    let mut palette = match mode
    {
        ApplicationTheme::Light => TokenPalette::light(),
        _ => TokenPalette::dark(),
    };
    // 焦点边框跟随桌面强调色：契约要求它由 `--desktop-accent` 派生，不读主题里的 color-mix 形式。
    let accent = crate::render::input::parse_hex_color(&p.desktop_appearance.accent_color, FALLBACK_ACCENT);
    palette.set(&token("--fence-focus-border"), accent);
    let set = match mode
    {
        ApplicationTheme::Light => tokens.and_then(|tokens| tokens.fence.light.as_ref()),
        _ => tokens.and_then(|tokens| tokens.fence.dark.as_ref()),
    };
    let mut item_text_shadow = mode != ApplicationTheme::Light; // 浅色内置值不带阴影，深色带。
    if let Some(set) = set
    {
        apply_tokens(&mut palette, set);
        if let Some(shadow) = set.item_text_shadow
        {
            item_text_shadow = shadow == FenceItemTextShadow::Default;
        }
    }
    let mut menu = MenuColors::builtin(mode != ApplicationTheme::Light, accent);
    let menu_set = match mode
    {
        ApplicationTheme::Light => tokens.and_then(|tokens| tokens.menu.light.as_ref()),
        _ => tokens.and_then(|tokens| tokens.menu.dark.as_ref()),
    };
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
    NativeTheme { palette, item_text_shadow, menu }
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

/// 读当前主题插件的围栏令牌；没有主题、找不到插件或数据不合法都回落到 `None`。
fn active_theme_tokens(p: &ApplicationPreferences) -> Option<crate::component_runtime::ThemeTokenData>
{
    let plugin_id = p.theme_plugin_id.as_deref()?.trim();
    if plugin_id.is_empty()
    {
        return None;
    }
    let dir = super::workspace_scene::config_dir().ok()?;
    let root = crate::preferences::resolve_plugin_directory(&p.plugin_directory, &dir).ok()?;
    let folder = std::fs::read_dir(root).ok()?.flatten().map(|entry| entry.path()).find(|folder| folder.is_dir() && crate::component_runtime::parse_plugin_ini(&std::fs::read_to_string(folder.join("manifest.ini")).unwrap_or_default()).is_ok_and(|values| values.get("id").is_some_and(|id| id.trim() == plugin_id) && values.get("role").is_some_and(|role| role.trim() == "theme")))?;
    match crate::component_runtime::read_theme_tokens(&folder)
    {
        Ok(tokens) => Some(tokens),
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

    /// 一套浅色令牌覆盖内置值，焦点边框始终跟随桌面强调色。
    #[test]
    fn theme_tokens_override_builtin_palette()
    {
        let p = ApplicationPreferences { desktop_appearance: crate::contracts::settings::DesktopAppearance { theme: ApplicationTheme::Light, accent_color: "#ffb03a".to_string(), ..Default::default() }, ..Default::default() };
        let tokens = ThemeFenceTokens {
            light: Some(FenceTokens { border: Some("#1c1a14ff".to_string()), surface: Some("#fcfbf8db".to_string()), text: Some("#16181bff".to_string()), active: None, warning: None, error: None, muted: None, item_text_shadow: Some(FenceItemTextShadow::Default) }),
            dark: None,
        };
        let theme = theme_from(&p, Some(&crate::component_runtime::ThemeTokenData { fence: tokens, menu: Default::default(), decoration: None }));
        let surface = theme.palette.resolve_name("--fence-surface").expect("应有表面色");
        assert_eq!(surface, Color::rgba(0xfc, 0xfb, 0xf8, 0xdb), "主题表面色应覆盖内置值");
        assert_eq!(theme.palette.resolve_name("--fence-border").expect("应有边框色"), Color::rgba(0x1c, 0x1a, 0x14, 0xff));
        assert_eq!(theme.palette.resolve_name("--fence-focus-border").expect("应有焦点色"), Color::rgba(0xff, 0xb0, 0x3a, 0xff), "焦点边框取桌面强调色");
        assert!(theme.item_text_shadow, "主题显式声明默认阴影");
    }

    /// 没有主题数据时用内置值：浅色不带项目名称阴影。
    #[test]
    fn builtin_theme_has_no_shadow_in_light_mode()
    {
        let light = theme_from(&ApplicationPreferences { desktop_appearance: crate::contracts::settings::DesktopAppearance { theme: ApplicationTheme::Light, ..Default::default() }, ..Default::default() }, None);
        assert!(!light.item_text_shadow);
        let dark = theme_from(&ApplicationPreferences::default(), None);
        assert!(dark.item_text_shadow);
    }

    /// 非法颜色值不猜默认色，原令牌保持内置值。
    #[test]
    fn invalid_color_keeps_builtin_value()
    {
        let builtin = theme_from(&ApplicationPreferences::default(), None).palette.resolve_name("--fence-text");
        let tokens = ThemeFenceTokens { light: None, dark: Some(FenceTokens { text: Some("rgb(1 2 3)".to_string()), ..Default::default() }) };
        let theme = theme_from(&ApplicationPreferences::default(), Some(&crate::component_runtime::ThemeTokenData { fence: tokens, menu: Default::default(), decoration: None }));
        assert_eq!(theme.palette.resolve_name("--fence-text"), builtin);
    }

    /// 主题菜单令牌覆盖内置菜单颜色，悬停底色优先用主题声明。
    #[test]
    fn theme_menu_tokens_override_builtin_menu()
    {
        use crate::contracts::{MenuTokens, ThemeMenuTokens};
        let tokens = crate::component_runtime::ThemeTokenData {
            fence: Default::default(),
            menu: ThemeMenuTokens { light: None, dark: Some(MenuTokens { border: Some("#ff0000ff".to_string()), surface: Some("#00ff00ff".to_string()), text: None, hover: Some("#0000ff80".to_string()) }) },
            decoration: None,
        };
        let themed = theme_from(&ApplicationPreferences::default(), Some(&tokens));
        assert_eq!(themed.menu.surface, Color::rgba(0x00, 0xff, 0x00, 0xff));
        assert_eq!(themed.menu.border, Color::rgba(0xff, 0x00, 0x00, 0xff));
        assert_eq!(themed.menu.hover, Some(Color::rgba(0x00, 0x00, 0xff, 0x80)));
        let builtin = theme_from(&ApplicationPreferences::default(), None);
        assert_eq!(builtin.menu.hover, None, "没有主题声明时用强调色 18% 的缺省悬停底");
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

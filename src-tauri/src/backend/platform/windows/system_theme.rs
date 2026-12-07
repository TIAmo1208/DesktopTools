//! Windows 应用深浅模式：区分「应用模式」与「系统界面模式」两个注册表值。
//!
//! 设置里的「选择颜色」分别写 `AppsUseLightTheme`（应用界面；旧 WebView 基线的
//! `prefers-color-scheme` 就是它）和 `SystemUsesLightTheme`（任务栏/开始菜单等系统界面）。
//! 桌面网格与浮岛属于应用内容，跟随前者；只有前者缺失时才退回后者，再不行按浅色。
//! 读取结果进程内缓存，`WM_SETTINGCHANGE`（ImmersiveColorSet）后由宿主调用 `refresh`。

use std::sync::atomic::{AtomicU8, Ordering};

use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RRF_SUBKEY_WOW6464KEY, RegGetValueW};
use windows::core::HSTRING;

const PERSONALIZE_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"; // 当前用户外观配置。
const APP_MODE_VALUE: &str = "AppsUseLightTheme"; // 应用深浅模式：0 深色、1 浅色。
const SYSTEM_MODE_VALUE: &str = "SystemUsesLightTheme"; // 系统界面深浅模式：不用于应用内容。

const UNKNOWN: u8 = 0; // 尚未读取。
const LIGHT: u8 = 1;
const DARK: u8 = 2;

/// 进程内缓存的系统应用深浅模式。
static SYSTEM_DARK: AtomicU8 = AtomicU8::new(UNKNOWN);

/// 读一个 DWORD 开关；返回 true 表示值非 0（对两个主题值即浅色）。缺失或格式不对返回 None，不猜值。
fn read_switch(name: &str) -> Option<bool>
{
    let mut value = 0_u32;
    let mut size = std::mem::size_of::<u32>() as u32;
    let key = HSTRING::from(PERSONALIZE_KEY);
    let name = HSTRING::from(name);
    let status = unsafe { RegGetValueW(HKEY_CURRENT_USER, &key, &name, RRF_RT_REG_DWORD | RRF_SUBKEY_WOW6464KEY, None, Some((&mut value as *mut u32).cast()), Some(&mut size)) };
    status.ok().ok()?;
    (size == 4).then_some(value != 0)
}

/// 由注册表读取结果换算深色：`AppsUseLightTheme`/`SystemUsesLightTheme` 的 1 是**浅色**。
/// 应用模式优先，缺失时退回系统界面模式；两个都读不到按浅色（Windows 默认）。
fn dark_from_light(apps: Option<bool>, system: Option<bool>) -> bool { !apps.or(system).unwrap_or(true) }

/// 当前系统应用深浅模式（true 深色）；首次调用读注册表并缓存。
pub(crate) fn system_dark() -> bool
{
    let cached = SYSTEM_DARK.load(Ordering::Acquire);
    if cached != UNKNOWN
    {
        return cached == DARK;
    }
    let apps = read_switch(APP_MODE_VALUE);
    let system = read_switch(SYSTEM_MODE_VALUE);
    let dark = dark_from_light(apps, system);
    crate::log_info!("主题：系统深浅模式 AppsUseLightTheme={apps:?}，SystemUsesLightTheme={system:?}，采用深色={dark}");
    SYSTEM_DARK.store(next_state(UNKNOWN, dark).0, Ordering::Release);
    dark
}

/// 重读系统深浅模式；返回是否真的变化（未知状态不算变化，避免首帧后多余重绘）。
pub(crate) fn refresh() -> bool
{
    let dark = dark_from_light(read_switch(APP_MODE_VALUE), read_switch(SYSTEM_MODE_VALUE));
    let (next, changed) = next_state(SYSTEM_DARK.load(Ordering::Acquire), dark);
    SYSTEM_DARK.store(next, Ordering::Release);
    if changed
    {
        crate::log_info!("主题：系统应用深浅模式已切换，深色={dark}");
    }
    changed
}

/// 由读取结果落成缓存值与是否变化；未知状态不算变化。
fn next_state(previous: u8, dark: bool) -> (u8, bool)
{
    let next = if dark { DARK } else { LIGHT };
    (next, previous != UNKNOWN && previous != next)
}

#[cfg(test)]
mod tests
{
    use super::*;

    /// 注册表 1 是浅色：本机浅色系统（两值均为 1）必须解析成浅色，不能反成深色。
    #[test]
    fn registry_one_means_light()
    {
        assert!(!dark_from_light(Some(true), Some(true)), "两值均为 1 是浅色系统");
        assert!(dark_from_light(Some(false), Some(false)), "两值均为 0 是深色系统");
        assert!(dark_from_light(Some(false), Some(true)), "应用模式优先于系统界面模式：应用深色即深色");
        assert!(!dark_from_light(None, Some(true)), "应用模式缺失时退回系统界面模式");
        assert!(!dark_from_light(None, None), "都读不到按浅色，不默认深色");
    }

    /// 未知状态只初始化不报变化；之后只有值真的翻转才算变化。
    #[test]
    fn refresh_reports_only_real_changes()
    {
        assert_eq!(next_state(UNKNOWN, true), (DARK, false), "首次读取不算切换");
        assert_eq!(next_state(DARK, true), (DARK, false));
        assert_eq!(next_state(LIGHT, true), (DARK, true));
        assert_eq!(next_state(DARK, false), (LIGHT, true));
    }
}

//! Windows 应用深浅模式：区分「应用模式」与「系统界面模式」两个注册表值。
//!
//! 设置里的「选择颜色」分别写 `AppsUseLightTheme`（应用界面；旧 WebView 基线的
//! `prefers-color-scheme` 就是它）和 `SystemUsesLightTheme`（任务栏/开始菜单等系统界面）。
//! 桌面网格与浮岛属于应用内容，跟随前者；只有前者缺失时才退回后者，再不行按浅色。
//! 读取结果进程内缓存，`WM_SETTINGCHANGE`（ImmersiveColorSet）后由宿主调用 `refresh`。
//! 系统强调色由 `WindowsAccentMonitor` 在安装和 `ColorValuesChanged` 时写入本模块的缓存，
//! 原生桌面与浮岛从同一缓存取有效强调色，不另建订阅。

use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};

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
/// 进程内缓存的系统强调色（0xRRGGBB）；`u32::MAX` 表示尚未读到。
static SYSTEM_ACCENT: AtomicU32 = AtomicU32::new(u32::MAX);

/// 系统强调色缓存：返回是否真的变化。未知状态第一次写入也算变化，由调用方决定是否广播。
pub(crate) fn set_system_accent(rgb: [u8; 3]) -> bool
{
    let next = u32::from(rgb[0]) << 16 | u32::from(rgb[1]) << 8 | u32::from(rgb[2]);
    SYSTEM_ACCENT.swap(next, Ordering::AcqRel) != next
}

/// 当前系统强调色；尚未读到或读取失败时返回 None，由调用方回退自定义颜色。
pub(crate) fn system_accent() -> Option<[u8; 3]>
{
    let value = SYSTEM_ACCENT.load(Ordering::Acquire);
    (value != u32::MAX).then_some([(value >> 16) as u8, (value >> 8) as u8, value as u8])
}

#[cfg(test)]
static ACCENT_TEST_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// 单测内临时注入系统强调色并串行化读写，结束后恢复原值，避免并行用例互相污染。
#[cfg(test)]
pub(crate) fn with_system_accent<R>(rgb: [u8; 3], run: impl FnOnce() -> R) -> R
{
    let _guard = ACCENT_TEST_LOCK.lock().unwrap_or_else(|error| error.into_inner());
    let previous = SYSTEM_ACCENT.swap(u32::from(rgb[0]) << 16 | u32::from(rgb[1]) << 8 | u32::from(rgb[2]), Ordering::AcqRel);
    let result = run();
    SYSTEM_ACCENT.store(previous, Ordering::Release);
    result
}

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

    /// 强调色缓存按 0xRRGGBB 打包；同一颜色只报告一次变化，恢复后不残留。
    #[test]
    fn accent_cache_packs_and_reports_only_changes()
    {
        with_system_accent([0x12, 0x34, 0x56], || {
            assert_eq!(system_accent(), Some([0x12, 0x34, 0x56]));
            assert!(!set_system_accent([0x12, 0x34, 0x56]), "同色不重复通知");
            assert!(set_system_accent([0x65, 0x43, 0x21]), "换色才通知");
            assert_eq!(system_accent(), Some([0x65, 0x43, 0x21]));
        });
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

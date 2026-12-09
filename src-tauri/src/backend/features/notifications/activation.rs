//! 按 AUMID 启动系统通知的来源应用；只接受通知采集到的稳定身份，不猜显示名或正文链接。
//!
//! 调用线程必须已完成 COM 初始化（浮岛消息泵线程在入口调用 `OleInitialize`，即 STA），
//! 本模块不新建线程、不改变线程的套间模型；激活失败原样返回给调用方记录。

use windows::{
    core::{GUID, HSTRING},
    Win32::{
        System::Com::{CLSCTX_LOCAL_SERVER, CoCreateInstance},
        UI::Shell::{AO_NONE, IApplicationActivationManager},
    },
};

/// `CLSID_ApplicationActivationManager`：Windows SDK 未在本仓的 `windows` crate 里导出，按 SDK 值固定。
const CLSID_APPLICATION_ACTIVATION_MANAGER: GUID = GUID::from_u128(0x45ba127d_10a8_46ea_8ab7_56ea9078943c);

/// 用系统应用激活管理器按 AUMID 启动来源应用。
///
/// AUMID 可能不是可激活的应用身份（例如仅用于分组或已被卸载），此时返回可读错误，
/// 由调用方连同来源显示名记录；错误文案不回带 AUMID，避免身份进入普通日志。
pub(crate) fn activate(aumid: &str) -> Result<(), String>
{
    let aumid = aumid.trim();
    if aumid.is_empty()
    {
        return Err("AUMID 为空，无法启动来源应用".into());
    }
    let manager: IApplicationActivationManager = unsafe { CoCreateInstance(&CLSID_APPLICATION_ACTIVATION_MANAGER, None, CLSCTX_LOCAL_SERVER) }
        .map_err(|error| format!("创建应用激活管理器失败：{error}"))?;
    let app = HSTRING::from(aumid);
    let arguments = HSTRING::new();
    unsafe { manager.ActivateApplication(&app, &arguments, AO_NONE) }.map(|_| ()).map_err(|error| format!("按 AUMID 激活来源应用失败：{error}"))
}

#[cfg(test)]
mod tests
{
    use super::*;

    #[test]
    fn blank_aumid_is_rejected_before_touching_com()
    {
        assert!(activate("").is_err());
        assert!(activate("   ").is_err(), "空白身份不能当成可激活应用");
    }
}

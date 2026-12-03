//! 只对明确要求丢弃设备或绘图目标的 HRESULT 重建设备链。

use windows::{Win32::{Foundation::D2DERR_RECREATE_TARGET, Graphics::Dxgi::{DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_ERROR_DRIVER_INTERNAL_ERROR}}, core::Error};

pub(in crate::native_ui::render) fn device_lost(error: &Error) -> bool
{
    matches!(error.code(), D2DERR_RECREATE_TARGET | DXGI_ERROR_DEVICE_REMOVED | DXGI_ERROR_DEVICE_RESET | DXGI_ERROR_DEVICE_HUNG | DXGI_ERROR_DRIVER_INTERNAL_ERROR)
}

#[cfg(test)]
#[test]
fn only_device_errors_rebuild()
{
    for code in [D2DERR_RECREATE_TARGET, DXGI_ERROR_DEVICE_REMOVED, DXGI_ERROR_DEVICE_RESET, DXGI_ERROR_DEVICE_HUNG, DXGI_ERROR_DRIVER_INTERNAL_ERROR]
    {
        assert!(device_lost(&Error::from_hresult(code)));
    }
    assert!(!device_lost(&Error::from_hresult(windows::Win32::Foundation::E_INVALIDARG)));
}

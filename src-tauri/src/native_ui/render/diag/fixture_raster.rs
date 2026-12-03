//! 夹具的离屏光栅化：同一份 DrawList 交给同一个 Painter 画进不设 HWND 的 D2D 位图。
//!
//! 边界：
//! - 不建窗口、不接管桌面、不碰 DirectComposition 表面；只有设备与会话级 CPU 回读位图；
//! - 像素只用于**同一原生实现的自身回归**，不构成「已还原旧页面」的证据；
//! - 软件驱动（WARP）与硬件驱动走同一条绘制代码，基准图必须注明产生时的驱动类型。

use std::path::Path;

use windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U;

use crate::native_ui::render::{
    draw::DrawList,
    geometry::DpiScale,
    host::Devices,
    painter::Painter,
};

/// 把一帧画到 `width × height`（DIP）的离屏位图并写成 PNG；返回实际像素尺寸。
pub(super) fn save_png(path: &Path, list: &DrawList, dpi: DpiScale, width: f32, height: f32, software: bool) -> Result<(u32, u32), String>
{
    let (width, height, pixels) = render_rgba(list, dpi, width, height, software)?;
    if let Some(parent) = path.parent().filter(|parent| !parent.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent).map_err(|error| format!("离屏图片目录创建失败（{}）：{error}", parent.display()))?;
    }
    image::save_buffer(path, &pixels, width, height, image::ColorType::Rgba8).map_err(|error| format!("离屏图片写入失败（{}）：{error}", path.display()))?;
    Ok((width, height))
}

/// 把一帧画到离屏位图并回读成 RGBA（非预乘）；供夹具与像素级断言共用同一绘制路径。
pub(crate) fn render_rgba(list: &DrawList, dpi: DpiScale, width: f32, height: f32, software: bool) -> Result<(u32, u32, Vec<u8>), String>
{
    let size = D2D_SIZE_U { width: (width * dpi.scale()).round().max(1.) as u32, height: (height * dpi.scale()).round().max(1.) as u32 };
    if u64::from(size.width) * u64::from(size.height) > 33_554_432
    {
        return Err(format!("离屏画布 {0}×{1} 超过 3200 万像素", size.width, size.height));
    }
    let devices = if software { Devices::with_driver(windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP) } else { Devices::new() }.map_err(|error| format!("离屏设备创建失败：{error}"))?;
    let mut painter=Painter::new().map_err(|e|e.to_string())?;
    let mut pixels=painter.read_bgra(&devices,list,dpi,size.width,size.height).map_err(|e|e.to_string())?;
    // 保持诊断导出的现有通道和 alpha 口径；Shell 直接消费预乘 BGRA。
    for pixel in pixels.chunks_exact_mut(4){pixel.swap(0,2);}
    Ok((size.width,size.height,pixels))
}

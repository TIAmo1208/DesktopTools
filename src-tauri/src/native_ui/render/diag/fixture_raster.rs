//! 夹具的离屏光栅化：同一份 DrawList 交给同一个 Painter 画进不设 HWND 的 D2D 位图。
//!
//! 边界：
//! - 不建窗口、不接管桌面、不碰 DirectComposition 表面；只有设备与会话级 CPU 回读位图；
//! - 像素只用于**同一原生实现的自身回归**，不构成「已还原旧页面」的证据；
//! - 软件驱动（WARP）与硬件驱动走同一条绘制代码，基准图必须注明产生时的驱动类型。

use std::path::Path;

use windows::Win32::Graphics::{Direct2D::{Common::*, *}, Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM};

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
    let context = &devices.context;
    let mut painter = Painter::new().map_err(|error| format!("离屏文字设备创建失败：{error}"))?;
    let mut props = D2D1_BITMAP_PROPERTIES1 {
        pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED },
        dpiX: dpi.dpi as f32,
        dpiY: dpi.dpi as f32,
        bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET,
        ..Default::default()
    };
    // 背景透明：夹具画面本身就是格子内容，底色由比较侧决定；这里不掺入主题色。
    let pixels = unsafe {
        let target = context.CreateBitmap(size, None, 0, &props).map_err(|error| format!("离屏位图创建失败：{error}"))?;
        context.SetTarget(&target);
        context.BeginDraw();
        // 无初始数据的位图不保证透明，先清屏再断言卡片之外的像素。
        context.Clear(None);
        let draw = painter.paint(context, list, dpi, None);
        let end = context.EndDraw(None, None);
        context.SetTarget(None);
        draw.map_err(|error| format!("离屏绘制失败：{error}"))?;
        end.map_err(|error| format!("离屏绘制提交失败：{error}"))?;
        props.bitmapOptions = D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
        let staging = context.CreateBitmap(size, None, 0, &props).map_err(|error| format!("离屏回读位图创建失败：{error}"))?;
        staging.CopyFromBitmap(None, &target, None).map_err(|error| format!("离屏位图复制失败：{error}"))?;
        let mapped = staging.Map(D2D1_MAP_OPTIONS_READ).map_err(|error| format!("离屏位图映射失败：{error}"))?;
        let row = size.width as usize * 4;
        let mut out = Vec::with_capacity(row * size.height as usize);
        for y in 0..size.height as usize
        {
            let source = std::slice::from_raw_parts(mapped.bits.add(y * mapped.pitch as usize), row);
            // 预乘 BGRA → 直通 RGBA：PNG 不做 alpha 预乘，比较前不丢透明度信息。
            for pixel in source.chunks_exact(4)
            {
                out.extend_from_slice(&[pixel[2], pixel[1], pixel[0], pixel[3]]);
            }
        }
        staging.Unmap().map_err(|error| format!("离屏位图解映射失败：{error}"))?;
        out
    };
    Ok((size.width, size.height, pixels))
}

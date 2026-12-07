//! 诊断取证：把常驻场景的同一份指令交给真实 D2D/DirectWrite 绘制器，回读显存而不是重画 JSON。
use super::*;
use crate::native_ui::render::{host::{ComApartment, Devices}, painter::Painter};
use windows::Win32::Graphics::{Direct2D::{Common::*, *}, Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM};

/// 按导出变体逐张生成 PNG；外侧画布匹配旧夹具的 40 DIP 留白，不读取参考图像。
pub(super) fn save(dir: &std::path::Path, dump: &GeometryDump) -> Result<(), Box<dyn std::error::Error>>
{
    std::fs::create_dir_all(dir)?;
    let _apartment = ComApartment::enter()?;
    let devices = Devices::new()?;
    let ctx = &devices.context;
    let mut painter = Painter::new()?;
    for capture in &dump.captures
    {
        let v = &capture.variant;
        let prefs = fixture_preferences(&v.theme);
        let geometry = host_geometry(v.dpi);
        let (list, _) = draw_screen(&capture.screen, &v.state, v.width as u32, v.height as u32, &prefs, geometry)?;
        let size = D2D_SIZE_U { width: ((v.width + 80.) * v.dpi).round() as u32, height: ((v.height + 80.) * v.dpi).round() as u32 };
        let mut props = D2D1_BITMAP_PROPERTIES1 { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: geometry.dpi.dpi as f32, dpiY: geometry.dpi.dpi as f32, bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET, ..Default::default() };
        // 两个位图属于同一设备；先结束绘制并解绑，再复制到可映射的暂存位图。
        let pixels = unsafe {
            let bitmap = ctx.CreateBitmap(size, None, 0, &props)?;
            ctx.SetTarget(&bitmap);
            ctx.BeginDraw();
            let bg = if v.theme == "dark" { 18. / 255. } else { 1. };
            ctx.Clear(Some(&D2D1_COLOR_F { r: bg, g: bg, b: bg, a: 1. }));
            let result = painter.paint(ctx, &list.translated(40., 40.), geometry.dpi, None);
            let end = ctx.EndDraw(None, None);
            ctx.SetTarget(None);
            result?;
            end?;
            props.bitmapOptions = D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
            let staging = ctx.CreateBitmap(size, None, 0, &props)?;
            staging.CopyFromBitmap(None, &bitmap, None)?;
            let mapped = staging.Map(D2D1_MAP_OPTIONS_READ)?;
            let mut pixels = Vec::with_capacity(size.width as usize * size.height as usize * 4);
            for y in 0..size.height as usize {
                let row = std::slice::from_raw_parts(mapped.bits.add(y * mapped.pitch as usize), size.width as usize * 4);
                for bgra in row.chunks_exact(4) { pixels.extend_from_slice(&[bgra[2], bgra[1], bgra[0], bgra[3]]); }
            }
            staging.Unmap()?;
            pixels
        };
        let scale = v.dpi.to_string().replace('.', "_");
        let name = format!("{}-{}x{}-{}-dpi{}-{}.png", capture.screen, v.width, v.height, v.theme, scale, v.state);
        image::save_buffer(dir.join(name), &pixels, size.width, size.height, image::ColorType::Rgba8)?;
    }
    Ok(())
}

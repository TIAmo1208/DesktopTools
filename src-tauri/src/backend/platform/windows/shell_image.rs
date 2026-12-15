use std::mem::size_of;
use std::ptr::null_mut;

use base64::{Engine, engine::general_purpose::STANDARD};
use windows::Win32::Foundation::SIZE;
use windows::Win32::Graphics::Gdi::{BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDIBits, GetObjectW, HALFTONE, HGDIOBJ, HBITMAP, SelectObject, SetStretchBltMode};
use windows::Win32::UI::Controls::{ILD_TRANSPARENT, IImageList};
use windows::Win32::UI::Shell::{IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_ICONONLY, SIIGBF_THUMBNAILONLY, SHGFI_SYSICONINDEX, SHGetFileInfoW, SHGetImageList, SHFILEINFOW, SHIL_EXTRALARGE, SHIL_JUMBO, SHIL_LARGE};
use windows::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DestroyIcon, DrawIconEx, HICON};
use windows::core::HSTRING;
use windows::Win32::Storage::FileSystem::FILE_FLAGS_AND_ATTRIBUTES;

/// 跨线程只传递复制后的像素和 PNG，不共享 COM 或 GDI 对象。
pub(crate) struct ShellImage
{
    pub width: i32,       // 实际位图宽度。
    pub height: i32,      // 实际位图高度。
    pub bgra: Vec<u8>,    // 原生拖动使用的预乘 Alpha 像素。
    pub data_url: String, // WebView 使用的直通 Alpha PNG。
}

/// 在创建位图的线程中释放 GDI 所有权。
pub(crate) struct OwnedBitmap(pub HBITMAP);

impl Drop for OwnedBitmap
{
    /// 同时覆盖提取、编码和拖动初始化的错误退出。
    fn drop(&mut self) { let _ = unsafe { DeleteObject(self.0.into()) }; }
}

impl ShellImage
{
    /// 从复制像素重建拖动位图，固定逻辑外框内保持比例居中。
    ///
    /// 输出**直通**（非预乘）BGRA：`InitializeFromBitmap` 自己会做一次 RGB 乘法，
    /// 传预乘像素会被乘两次，整幅图发暗、边缘发虚甚至看不见。
    pub fn drag_bitmap(&self) -> Result<OwnedBitmap, String>
    {
        let info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: 48, biHeight: -48, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() }; // 拖动沿用 48 像素外框。
        let mut bits = null_mut(); // DIB 拥有的可写像素。
        let bitmap = OwnedBitmap(unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) }.map_err(|error| error.to_string())?); // 返回前保持句柄所有权。
        let output = unsafe { std::slice::from_raw_parts_mut(bits.cast::<u8>(), 48 * 48 * 4) }; // 顶向下 BGRA。
        output.fill(0);
        let scale = 48.0 / self.width.max(self.height) as f64; // 保持宽高比，不裁切。
        let width = (self.width as f64 * scale).round().max(1.0) as usize; // 居中目标宽度。
        let height = (self.height as f64 * scale).round().max(1.0) as usize; // 居中目标高度。
        for y in 0..height
        {
            for x in 0..width
            {
                let source = ((y * self.height as usize / height) * self.width as usize + x * self.width as usize / width) * 4; // 最近邻采样，沿用小尺寸系统图像。
                let target = (((48 - height) / 2 + y) * 48 + (48 - width) / 2 + x) * 4; // 不透明像素之外保持透明。
                let (blue, green, red, alpha) = (self.bgra[source], self.bgra[source + 1], self.bgra[source + 2], self.bgra[source + 3]);
                // 半透明像素才需要还原；0 保持全透明，255 本来就不用除。
                let straight = |value: u8| if alpha == 0 || alpha == 255 { value } else { ((u32::from(value) * 255 + u32::from(alpha) / 2) / u32::from(alpha)).min(255) as u8 };
                output[target..target + 4].copy_from_slice(&[straight(blue), straight(green), straight(red), alpha]);
            }
        }
        Ok(bitmap)
    }
}

impl ShellImage
{
    /// 按**图像自身像素尺寸**建拖动位图：不缩放、不居中，并把预乘像素转成直通（非预乘）BGRA。
    ///
    /// 为什么要转：`IDragSourceHelper::InitializeFromBitmap` 文档明确"总是执行 RGB 乘法"，
    /// 传预乘图会被再乘一次、alpha 翻倍（不报错），边缘发虚。所以这里交出去的必须是直通像素。
    pub fn drag_bitmap_sized(&self) -> Result<OwnedBitmap, String>
    {
        // 尺寸或像素长度不一致必须**显式拒绝**：否则截短的图像会被静默零填，拖出显示假图。
        let expected = (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|pixels| pixels.checked_mul(4));
        // 乘积溢出、非正尺寸或长度不符都必须在**创建 DIB 之前**拒绝，不能把截短图像静默零填。
        if self.width <= 0 || self.height <= 0 || expected != Some(self.bgra.len())
        {
            return Err(format!("拖动图像尺寸与像素长度不一致：{}x{} / {} 字节（期望 {:?}）", self.width, self.height, self.bgra.len(), expected));
        }
        let (width, height) = (self.width, self.height);
        let info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: width, biHeight: -height, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() }; // 顶向下 BGRA，尺寸即图像尺寸。
        let mut bits = null_mut();
        // 句柄所有权交给 guard：成功路径由调用方保活到拖放结束，失败路径立即释放。
        let bitmap = OwnedBitmap(unsafe { CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None, 0) }.map_err(|error| error.to_string())?);
        if bits.is_null()
        {
            return Err("拖动位图内存不可用".into());
        }
        let count = (width as usize) * (height as usize) * 4;
        let output = unsafe { std::slice::from_raw_parts_mut(bits.cast::<u8>(), count) };
        output.fill(0);
        let source = &self.bgra[..self.bgra.len().min(count)];
        for (target, pixel) in output.chunks_exact_mut(4).zip(source.chunks_exact(4))
        {
            let alpha = pixel[3];
            // 预乘 → 直通：alpha 为 0 时颜色归零，避免除零；否则按 alpha 还原。
            let straight = |value: u8| if alpha == 0 { 0 } else { ((u16::from(value) * 255 + u16::from(alpha) / 2) / u16::from(alpha)).min(255) as u8 };
            // 只做预乘→直通还原，**通道顺序保持 B,G,R,A**，不得颠倒红蓝。
            target.copy_from_slice(&[straight(pixel[0]), straight(pixel[1]), straight(pixel[2]), alpha]);
        }
        Ok(bitmap)
    }
}

/// 在独立 STA 提取文件内容，不请求 Shell 装饰或快捷方式缩略图。
pub(crate) fn extract_thumbnail(reference: &str, pixels: u32) -> Result<Option<ShellImage>, String>
{
    let path = std::path::Path::new(reference); // 桌面引用保留原始文件身份。
    if !path.is_absolute() || path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("lnk"))
    {
        return Ok(None);
    }
    let metadata = std::fs::metadata(path).map_err(|error| error.to_string())?; // 目录和虚拟对象保留已有系统图标。
    if !metadata.is_file()
    {
        return Ok(None);
    }
    let factory: IShellItemImageFactory = unsafe { SHCreateItemFromParsingName(&HSTRING::from(reference), None) }.map_err(|error| error.to_string())?; // COM 接口不离开所属线程。
    let bitmap = match unsafe { factory.GetImage(SIZE { cx: pixels as i32, cy: pixels as i32 }, SIIGBF_THUMBNAILONLY) }
    {
        Ok(bitmap) => OwnedBitmap(bitmap),
        Err(_) => return Ok(None), // 无处理器或无缩略图是正常的图标回退。
    };
    Ok(Some(bitmap_shell_image(&bitmap, "缩略图")?))
}

/// 读取 Shell 命名空间里的虚拟项图标（例如 `shell:AppsFolder\<AUMID>`）：给没有文件路径的应用用。
///
/// 走 `SIIGBF_ICONONLY` 让系统按目标尺寸直接给图标，不必先解析出 exe，也不用通知自带的小 Logo；
/// 命名空间项不存在或没有图标时返回 `None`，由调用方回落到下一档。
pub(crate) fn extract_store_icon(reference: &str, pixels: u32) -> Option<ShellImage>
{
    let factory: IShellItemImageFactory = unsafe { SHCreateItemFromParsingName(&HSTRING::from(reference), None) }.ok()?;
    let bitmap = OwnedBitmap(unsafe { factory.GetImage(SIZE { cx: pixels as i32, cy: pixels as i32 }, SIIGBF_ICONONLY) }.ok()?);
    bitmap_shell_image(&bitmap, "应用图标").ok()
}

/// HBITMAP → `ShellImage`：读回真实尺寸、取 BGRA、还原直通 Alpha 并编码 PNG。
///
/// 缩略图和应用图标共用这一条读取路径，尺寸上限与失败口径只在这里写一次。
fn bitmap_shell_image(bitmap: &OwnedBitmap, what: &str) -> Result<ShellImage, String>
{
    let mut description = BITMAP::default(); // GetImage 返回的真实尺寸。
    if unsafe { GetObjectW(bitmap.0.into(), size_of::<BITMAP>() as i32, Some((&mut description as *mut BITMAP).cast())) } == 0
    {
        return Err(format!("读取{what}位图描述失败"));
    }
    let width = description.bmWidth; // 不能假设返回正方形。
    let height = description.bmHeight.abs(); // 统一使用顶向下读取。
    if width <= 0 || height <= 0 || width > 1024 || height > 1024
    {
        return Err(format!("系统{what}尺寸超出读取边界"));
    }
    let mut bgra = vec![0; width as usize * height as usize * 4]; // 有界像素副本。
    let mut info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: width, biHeight: -height, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() }; // 标准 BGRA DIB。
    let dc = unsafe { CreateCompatibleDC(None) }; // GetDIBits 的临时设备上下文。
    if dc.is_invalid()
    {
        return Err(format!("创建{what}读取上下文失败"));
    }
    let lines = unsafe { GetDIBits(dc, bitmap.0, 0, height as u32, Some(bgra.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS) }; // 读取全部行。
    let _ = unsafe { DeleteDC(dc) };
    if lines != height
    {
        return Err(format!("系统{what}像素读取不完整"));
    }
    let mut rgba = bgra.clone(); // Shell 内容位图使用直通 Alpha，PNG 仅调整通道顺序。
    for pixel in rgba.chunks_exact_mut(4)
    {
        pixel.swap(0, 2);
    }
    for pixel in bgra.chunks_exact_mut(4)
    {
        let alpha = u32::from(pixel[3]); // 仅原生拖动副本需要预乘，透明像素归零。
        for channel in &mut pixel[..3]
        {
            *channel = ((u32::from(*channel) * alpha + 127) / 255) as u8;
        }
    }
    let mut encoded = Vec::new(); // 编码后的 PNG。
    {
        let mut encoder = png::Encoder::new(&mut encoded, width as u32, height as u32); // 不强制变成 48×48。
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().map_err(|error| error.to_string())?.write_image_data(&rgba).map_err(|error| error.to_string())?;
    }
    Ok(ShellImage { width, height, bgra, data_url: format!("data:image/png;base64,{}", STANDARD.encode(encoded)) })
}

/// 读取一个路径的系统图标（文件关联图标 / 文件夹图标），返回 `pixels` 见方预乘 BGRA 与 PNG。
///
/// `pixels` 是调用方实际要画的边长：按它选系统原生的图像列表，让系统给该尺寸设计好的那张图，
/// 而不是一律取 48 再缩小（48→16 的双线性下采样会把图标糊成一片）。
/// 调用线程需要 Shell COM 公寓（由 `Thumbs` 的收集线程初始化），本函数不新建线程；
/// 路径不存在、没有关联图标或 Shell 查询失败时返回 `None`，由调用方回退通用图标。
pub(crate) fn extract_system_icon(path: &str, pixels: i32) -> Option<ShellImage>
{
    // `SHGetFileInfoW` 不认 `\\?\` 扩展前缀：桌面快照里的路径全带它，直接查会一路返回 0，
    // 门户和围栏于是全部退化成通用文件图标。在这里统一剥前缀，所有调用点一次覆盖。
    let path = HSTRING::from(super::shell::shell_parsing_path(path));
    let mut file_info = SHFILEINFOW::default();
    let query = unsafe { SHGetFileInfoW(&path, FILE_FLAGS_AND_ATTRIBUTES(0), Some(&mut file_info), size_of::<SHFILEINFOW>() as u32, SHGFI_SYSICONINDEX) };
    if query == 0
    {
        return None;
    }
    let icon = unsafe { SHGetImageList::<IImageList>(image_list_for(pixels)).ok()?.GetIcon(file_info.iIcon, ILD_TRANSPARENT.0).ok()? };
    let image = unsafe { icon_shell_image(icon, pixels) };
    unsafe {
        let _ = DestroyIcon(icon);
    }
    image
}

/// `SHIL_SYSSMALL`：系统小图标列表（16 像素）。`SHGetImageList` 不支持旧的 `SHIL_SMALL`，
/// 而 windows 0.62 没有导出这个常量，按 Windows SDK 的值直接写。
const SHIL_SYSTEM_SMALL: i32 = 3;

/// 目标边长对应的系统图像列表：就近取不小于目标的原生尺寸，16 取 16、48 取 48。
///
/// `SHGetImageList` 只支持 LARGE / EXTRALARGE / SYSSMALL / JUMBO；旧的小图标列表
/// （`SHIL_SMALL`）在这条接口上取不到，16 像素要走 `SHIL_SYSSMALL`。
///
/// ponytail: 只按 DIP 边长选，不感知监视器 DPI；150% 缩放下列表图标会由绘制端放大 1.5 倍（与 Explorer 小图标一致）。
fn image_list_for(pixels: i32) -> i32
{
    match pixels
    {
        pixels if pixels >= 256 => SHIL_JUMBO as i32,
        pixels if pixels >= 48 => SHIL_EXTRALARGE as i32,
        pixels if pixels >= 32 => SHIL_LARGE as i32,
        _ => SHIL_SYSTEM_SMALL,
    }
}

/// 把 HICON 画进 48×48 的 32 位 DIB：`ShellImage.bgra` 保持预乘，PNG 用直通 Alpha 供页面/拖动。
unsafe fn icon_shell_image(icon: HICON, size: i32) -> Option<ShellImage>
{
    let device = unsafe { CreateCompatibleDC(None) };
    if device.is_invalid()
    {
        return None;
    }
    let bitmap_info = BITMAPINFO { bmiHeader: BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: size, biHeight: -size, biPlanes: 1, biBitCount: 32, biCompression: BI_RGB.0, ..Default::default() }, ..Default::default() };
    let mut bits: *mut core::ffi::c_void = std::ptr::null_mut();
    let Ok(bitmap) = (unsafe { CreateDIBSection(Some(device), &bitmap_info, DIB_RGB_COLORS, &mut bits, None, 0) })
    else
    {
        let _ = unsafe { DeleteDC(device) };
        return None;
    };
    let previous = unsafe { SelectObject(device, HGDIOBJ(bitmap.0)) };
    let length = (size * size * 4) as usize;
    unsafe { std::ptr::write_bytes(bits, 0, length) };
    // 图像列表尺寸与目标边长不一致时（例如要 24 却只有 32 的列表），走 HALFTONE 重采样，
    // 不用 GDI 默认的 COLORONCOLOR（最近邻，缩小时会直接丢行丢列、边缘发硬）。
    unsafe { SetStretchBltMode(device, HALFTONE) };
    let drawn = unsafe { DrawIconEx(device, 0, 0, icon, size, size, 0, None, DI_NORMAL) };
    let source = unsafe { std::slice::from_raw_parts(bits.cast::<u8>(), length) };
    let has_alpha = source.chunks_exact(4).any(|pixel| pixel[3] != 0);
    let mut bgra = vec![0u8; length];
    let mut rgba = Vec::with_capacity(length);
    for (target, pixel) in bgra.chunks_exact_mut(4).zip(source.chunks_exact(4))
    {
        let alpha = if has_alpha
        {
            pixel[3]
        }
        else if pixel[0] != 0 || pixel[1] != 0 || pixel[2] != 0
        {
            255
        }
        else
        {
            0
        };
        // GDI 绘制结果按预乘 Alpha 处理：编码前还原直通颜色，避免半透明边缘被重复压暗。
        let straight = |value: u8| if has_alpha && alpha > 0 && alpha < 255 { ((u32::from(value) * 255 + u32::from(alpha) / 2) / u32::from(alpha)).min(255) as u8 } else { value };
        let (blue, green, red) = (straight(pixel[0]), straight(pixel[1]), straight(pixel[2]));
        target.copy_from_slice(&[pixel[0], pixel[1], pixel[2], alpha]); // ShellImage 继续存预乘 BGRA。
        rgba.extend_from_slice(&[red, green, blue, alpha]);
    }
    unsafe {
        SelectObject(device, previous);
        let _ = DeleteObject(HGDIOBJ(bitmap.0));
        let _ = DeleteDC(device);
    }
    if drawn.is_err()
    {
        return None;
    }
    let mut encoded = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut encoded, size as u32, size as u32);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().ok()?.write_image_data(&rgba).ok()?;
    }
    Some(ShellImage { width: size, height: size, bgra, data_url: format!("data:image/png;base64,{}", STANDARD.encode(encoded)) })
}

#[cfg(test)]
mod tests
{
    use super::*;

    /// 目标边长选系统图像列表：列表 16 取 SMALL、平铺 48 取 EXTRALARGE，不再一律取 48。
    #[test]
    fn image_list_follows_the_requested_pixel_size()
    {
        assert_eq!(image_list_for(0), SHIL_SYSTEM_SMALL);
        assert_eq!(image_list_for(16), SHIL_SYSTEM_SMALL, "列表槽位 16 DIP 取原生 16 像素图");
        assert_eq!(image_list_for(24), SHIL_SYSTEM_SMALL);
        assert_eq!(image_list_for(32), SHIL_LARGE as i32);
        assert_eq!(image_list_for(48), SHIL_EXTRALARGE as i32, "平铺槽位 48 DIP 取 48 像素图");
        assert_eq!(image_list_for(96), SHIL_EXTRALARGE as i32);
        assert_eq!(image_list_for(256), SHIL_JUMBO as i32);
    }

    /// Shell 命名空间虚拟项能取到图标：浮岛按 AUMID 取应用图标走的就是这条路，不需要文件路径。
    #[test]
    fn store_icon_reads_a_namespace_item()
    {
        crate::backend::platform::windows::initialize_shell_apartment().unwrap();
        let image = extract_store_icon("::{20D04FE0-3AEA-1069-A2D8-08002B30309D}", 64).expect("此电脑应有系统图标");
        assert!(image.width > 0 && image.width == image.height, "图标是正方形：{}x{}", image.width, image.height);
        assert!(image.data_url.starts_with("data:image/png;base64,"));
        assert!(image.bgra.chunks_exact(4).any(|pixel| pixel[3] != 0), "图标应有可见像素");
        crate::backend::platform::windows::uninitialize_shell_apartment();
    }

    /// 用隔离图片验证真实 Shell 提取、透明像素和原生拖动居中，不触碰用户文件。
    #[test]
    fn shell_thumbnail_preserves_aspect_and_drag_padding()
    {
        crate::backend::platform::windows::initialize_shell_apartment().unwrap();
        let path = std::env::temp_dir().join(format!("desktop-tools-thumbnail-{}.png", std::process::id())); // 本测试独占的本地样本。
        {
            let file = std::fs::File::create(&path).unwrap(); // 无缓存的新样本。
            let mut encoder = png::Encoder::new(file, 96, 40); // 宽图可暴露方形拉伸。
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header().unwrap().write_image_data(&[200, 40, 10, 128].repeat(96 * 40)).unwrap();
        }
        let image = extract_thumbnail(path.to_str().unwrap(), 48).unwrap().expect("PNG 应有系统缩略图"); // 正式提取和编码路径。
        let preview = extract_thumbnail(path.to_str().unwrap(), 24).unwrap().expect("小尺寸预览应可读取"); // 读取端按预览大小控制传输及像素副本。
        assert_eq!((preview.width, preview.height), (24, 10));
        assert_eq!(preview.bgra.len(), 24 * 10 * 4);
        std::fs::remove_file(&path).unwrap();
        assert_eq!((image.width, image.height), (48, 20));
        let encoded = STANDARD.decode(image.data_url.strip_prefix("data:image/png;base64,").unwrap()).unwrap(); // 解码正式 PNG 结果。
        let mut reader = png::Decoder::new(std::io::Cursor::new(encoded)).read_info().unwrap(); // 直通 Alpha 检查。
        let mut pixels = vec![0; reader.output_buffer_size()]; // 完整输出。
        reader.next_frame(&mut pixels).unwrap();
        assert!((pixels[0] as i32 - 200).abs() <= 3, "颜色应避免重复预乘：{:?}", &pixels[..4]);
        assert!((pixels[3] as i32 - 128).abs() <= 2, "应保留半透明 Alpha");
        {
            let bitmap = image.drag_bitmap().unwrap(); // 线程内重建的拖动位图。
            let mut description = BITMAP::default(); // DIB 可直接观察其像素。
            assert_ne!(unsafe { GetObjectW(bitmap.0.into(), size_of::<BITMAP>() as i32, Some((&mut description as *mut BITMAP).cast())) }, 0);
            let drag = unsafe { std::slice::from_raw_parts(description.bmBits.cast::<u8>(), 48 * 48 * 4) }; // 48×48 固定外框。
            assert_eq!(drag[3], 0);
            assert_eq!(drag[(24 * 48 + 24) * 4 + 3], image.bgra[3]);
        }
        crate::backend::platform::windows::uninitialize_shell_apartment();
    }
}

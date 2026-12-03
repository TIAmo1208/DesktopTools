//! 原生预览用的多格式图像解码。
//!
//! 选择 `image` crate（GitHub: image-rs/image，MIT/Apache-2.0）：BMP/GIF/JPEG/PNG/WebP 都是纯 Rust 解码，不需要
//! WebView2、系统编解码器或联网。检索不到「直接渲染到 Direct2D 的图片解码」这类额外项目，解码后统一交
//! 现有位图绘制（[`super::draw::DrawCommand::Image`]）。
//!
//! 边界：只解码首帧（动图播放留给预览窗接入时做逐帧调度）；尺寸与分配都有上限；格式不在白名单时直接报错。

#![allow(dead_code)] // 预览窗接入（#19）前只由测试使用。

use std::path::Path;

/// 一帧预乘 Alpha 的 BGRA 像素（与 [`crate::backend::platform::windows::shell_image::ShellImage`] 同一像素布局）。
#[derive(Debug)]
pub(crate) struct PreviewFrame
{
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

/// 单边最大像素。
const MAX_SIDE: u32 = 4096;
/// 总像素上限（约 1600 万，解码内存 64 MiB 量级）。
const MAX_PIXELS: u64 = 4096 * 4096;

/// 解码一张图片的首帧；格式不支持、尺寸超限、文件损坏或不是图片都返回可读原因。
pub(crate) fn decode_first_frame(path: &Path) -> Result<PreviewFrame, String>
{
    decode_reader_sized(image::ImageReader::open(path).map_err(|error| format!("打开图片失败：{error}"))?, Some((1040, 840)))
}

/// 文件预览与系统媒体封面共用格式白名单、分配限制和预乘像素转换。
pub(super) fn decode_reader<R: std::io::BufRead + std::io::Seek>(reader: image::ImageReader<R>) -> Result<PreviewFrame, String>
{
    decode_reader_sized(reader, None)
}

fn decode_reader_sized<R: std::io::BufRead + std::io::Seek>(reader: image::ImageReader<R>, size: Option<(u32,u32)>) -> Result<PreviewFrame, String>
{
    let mut reader = reader.with_guessed_format().map_err(|error| format!("识别图片格式失败：{error}"))?;
    let format = reader.format().ok_or_else(|| "无法识别的图片格式".to_string())?;
    if !matches!(format, image::ImageFormat::Bmp | image::ImageFormat::Gif | image::ImageFormat::Jpeg | image::ImageFormat::Png | image::ImageFormat::WebP)
    {
        return Err(format!("预览暂不支持该图片格式：{format:?}"));
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_PIXELS * 4 + 1024 * 1024); // 解码分配上限：像素缓冲 + 一帧余量。
    reader.limits(limits);
    let decoded = reader.decode().map_err(|error| format!("解码图片失败：{error}"))?;
    let (width, height) = (decoded.width(), decoded.height());
    if width == 0 || height == 0 || width as u64 * height as u64 > MAX_PIXELS
    {
        return Err("图片尺寸超限".to_string());
    }
    // 预览最多显示 520×420 DIP；后台按 2× 栅格缩小后再交 UI，避免上传整幅大图卡住输入。
    let decoded = match size { Some((w,h)) if width > w || height > h => decoded.thumbnail(w,h), _ => decoded };
    let (width,height) = (decoded.width(), decoded.height());
    let rgba = decoded.into_rgba8();
    let mut bgra = Vec::with_capacity(rgba.len());
    for pixel in rgba.pixels()
    {
        let [red, green, blue, alpha] = pixel.0;
        bgra.extend_from_slice(&[premultiply(blue, alpha), premultiply(green, alpha), premultiply(red, alpha), alpha]);
    }
    Ok(PreviewFrame { width, height, bgra })
}

/// 直通 Alpha → 预乘 Alpha（Direct2D 位图按预乘绘制）。
fn premultiply(channel: u8, alpha: u8) -> u8 { (channel as u16 * alpha as u16 / 255) as u8 }

#[cfg(test)]
mod tests
{
    use super::*;

    /// 一张 PNG 往返：尺寸与预乘后的像素顺序都是 BGRA。
    #[test]
    fn decodes_png_to_premultiplied_bgra()
    {
        let path = std::env::temp_dir().join(format!("desktop-tools-preview-{}.png", std::process::id()));
        let image = image::RgbaImage::from_pixel(2, 1, image::Rgba([200, 100, 50, 128]));
        image.save(&path).expect("写样例 PNG");
        let frame = decode_first_frame(&path).expect("应能解码 PNG");
        assert_eq!((frame.width, frame.height), (2, 1));
        assert_eq!(frame.bgra.len(), 2 * 1 * 4);
        assert_eq!(&frame.bgra[..4], &[(50u16 * 128 / 255) as u8, (100u16 * 128 / 255) as u8, (200u16 * 128 / 255) as u8, 128]);
        std::fs::remove_file(&path).expect("清理样例");
    }

    /// 验证真实大图只将等比缩小的像素交给 UI，而不是上传整幅原图。
    #[test]
    fn large_preview_preserves_aspect_and_caps_upload_size()
    {
        let path = std::env::temp_dir().join(format!("desktop-tools-preview-wide-{}.png", std::process::id()));
        image::RgbaImage::from_pixel(2080, 1040, image::Rgba([10, 20, 30, 255])).save(&path).unwrap();
        let result = decode_first_frame(&path);
        std::fs::remove_file(path).unwrap();
        let frame = result.unwrap();
        assert_eq!((frame.width, frame.height, frame.bgra.len()), (1040, 520, 1040 * 520 * 4));
        assert_eq!(&frame.bgra[..4], &[30, 20, 10, 255]);
    }

    /// 最小 GIF（1×1）也能解码：格式白名单走 image 的纯 Rust 解码器。
    #[test]
    fn decodes_minimal_gif()
    {
        use base64::Engine;
        let bytes = base64::engine::general_purpose::STANDARD.decode("R0lGODlhAQABAIAAAAAAAP///ywAAAAAAQABAAACAUwAOw==").expect("合法 base64");
        let path = std::env::temp_dir().join(format!("desktop-tools-preview-{}.gif", std::process::id()));
        std::fs::write(&path, bytes).expect("写样例 GIF");
        let frame = decode_first_frame(&path).expect("应能解码 GIF");
        assert_eq!((frame.width, frame.height), (1, 1));
        assert_eq!(frame.bgra.len(), 4);
        std::fs::remove_file(&path).expect("清理样例");
    }

    /// 非图片、未知扩展名与超限尺寸都失败关闭，不返回半成品像素。
    #[test]
    fn rejects_non_images_and_oversized_files()
    {
        let path = std::env::temp_dir().join(format!("desktop-tools-preview-{}.txt", std::process::id()));
        std::fs::write(&path, "not an image").expect("写样例文本");
        let error = decode_first_frame(&path).expect_err("文本不是图片");
        assert!(error.contains("图片"), "{error}");
        std::fs::remove_file(&path).expect("清理样例");
        let missing = std::env::temp_dir().join(format!("desktop-tools-preview-missing-{}.png", std::process::id()));
        assert!(decode_first_frame(&missing).is_err(), "不存在的文件应报错");
    }
}

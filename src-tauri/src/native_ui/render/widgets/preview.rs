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

/// 单次整幅解码的尺寸与分配预算；非隔行 PNG 流式采样不持有整幅源图，不套用此预算。
#[derive(Clone, Copy)]
struct DecodeBudget
{
    max_side: u32,
    max_pixels: u64,
    max_alloc: u64,
}

/// 悬停预览的整幅解码预算：单边 `32768`、总像素 `128 Mi`、分配上限约 `528 MiB`，覆盖高分辨率插画/照片（真机图片最高 6858×9000）。
const PREVIEW_BUDGET: DecodeBudget = DecodeBudget { max_side: 32768, max_pixels: 128 * 1024 * 1024, max_alloc: (128 * 1024 * 1024) * 4 + 16 * 1024 * 1024 };
/// 收集箱 96px 本地回退与媒体封面的旧预算：整幅单边 `4096`、总像素 `4096²`、分配上限约 `65 MiB`，不让工作线程池或小封面承担预览级内存。
const COMPACT_BUDGET: DecodeBudget = DecodeBudget { max_side: 4096, max_pixels: 4096 * 4096, max_alloc: (4096 * 4096) * 4 + 1024 * 1024 };

/// 解码一张图片的首帧；格式不支持、尺寸超限、文件损坏或不是图片都返回可读原因。
pub(crate) fn decode_first_frame(path: &Path) -> Result<PreviewFrame, String>
{
    decode_preview_sized(path, (1040, 840))
}

/// 悬停预览：目标是最终绘制区的物理像素；普通 PNG 可顺序解压扫描线而不用保留整幅原图。
pub(crate) fn decode_preview_sized(path:&Path, target:(u32,u32))->Result<PreviewFrame,String>
{
    decode_sized_with_budget(path, target, PREVIEW_BUDGET)
}

/// 收集箱 96px 本地回退缩略图：沿用较小整幅预算，大图继续交给 Shell 图像服务。
pub(crate) fn decode_compact_thumbnail_sized(path: &Path, target: (u32, u32)) -> Result<PreviewFrame, String>
{
    decode_sized_with_budget(path, target, COMPACT_BUDGET)
}

/// 按调用方预算解码首帧并采样到目标尺寸。
fn decode_sized_with_budget(path:&Path, target:(u32,u32), budget: DecodeBudget)->Result<PreviewFrame,String>
{
    use std::io::Seek;
    if target.0==0 || target.1==0 {return Err("图片目标尺寸为空".into());}
    let reader=image::ImageReader::open(path).and_then(|r|r.with_guessed_format()).map_err(|e|format!("打开图片失败：{e}"))?;
    if reader.format()!=Some(image::ImageFormat::Png) {return decode_reader_sized(reader,Some(target),budget);}
    let mut input=reader.into_inner();
    let mut decoder=png::Decoder::new_with_limits(&mut input,png::Limits{bytes:64*1024*1024});
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let header=decoder.read_header_info().map_err(|e|format!("读取 PNG 尺寸失败：{e}"))?;
    let (w,h)=(header.width,header.height);
    if w==0 || h==0 {return Err("PNG 尺寸无效".into());}
    // Adam7 跨行拼装，动图首帧还涉及偏移和混合；交给已有的有界首帧解码器。
    let mut rows=decoder.read_info().map_err(|e|format!("读取 PNG 失败：{e}"))?;
    if rows.info().interlaced || rows.info().animation_control.is_some() {drop(rows);input.rewind().map_err(|e|e.to_string())?;return decode_reader_sized(image::ImageReader::with_format(input,image::ImageFormat::Png),Some(target),budget);}
    let (width,height)=target_size(w,h,target);
    let (kind,depth)=rows.output_color_type();
    if depth!=png::BitDepth::Eight {return Err("PNG 位深不受支持".into());}
    let channels=kind.samples(); let mut bgra=Vec::with_capacity((width*height*4) as usize); let mut out_y=0;
    // 采样目标像素中心。压缩格式仍须解压经过的源行，仅转换目标像素，不持有 width×height 的源图。
    #[cfg(test)] let mut row_bytes=0usize;
    for y in 0..h {
        let row=rows.next_row().map_err(|e|format!("PNG 解码失败：{e}"))?.ok_or("PNG 行数不足")?;
        #[cfg(test)] { row_bytes+=row.data().len(); }
        if out_y>=height || sample(out_y,h,height)!=y {continue;}
        for x in 0..width {
            let i=sample(x,w,width) as usize*channels; let p=&row.data()[i..i+channels];
            let (r,g,b,a)=match p { [v]=>(*v,*v,*v,255),[v,a]=>(*v,*v,*v,*a),[r,g,b]=>(*r,*g,*b,255),[r,g,b,a]=>(*r,*g,*b,*a),_=>return Err("PNG 通道数不受支持".into()) };
            bgra.extend_from_slice(&[premultiply(b,a),premultiply(g,a),premultiply(r,a),a]);
        }
        out_y+=1;
    }
    #[cfg(test)] eprintln!("png_scan_rows={h} decoded_pixels={} converted_pixels={} row_bytes={} output_allocation={}",row_bytes/channels,bgra.len()/4,row_bytes/h as usize,bgra.capacity());
    rows.finish().map_err(|e|format!("PNG 结尾无效：{e}"))?;
    Ok(PreviewFrame{width,height,bgra})
}

/// 文件预览与系统媒体封面共用格式白名单、分配限制和预乘像素转换。
pub(super) fn decode_reader<R: std::io::BufRead + std::io::Seek>(reader: image::ImageReader<R>) -> Result<PreviewFrame, String>
{
    decode_reader_sized(reader, None, COMPACT_BUDGET)
}

fn decode_reader_sized<R: std::io::BufRead + std::io::Seek>(reader: image::ImageReader<R>, size: Option<(u32,u32)>, budget: DecodeBudget) -> Result<PreviewFrame, String>
{
    let mut reader = reader.with_guessed_format().map_err(|error| format!("识别图片格式失败：{error}"))?;
    let format = reader.format().ok_or_else(|| "无法识别的图片格式".to_string())?;
    if !matches!(format, image::ImageFormat::Bmp | image::ImageFormat::Gif | image::ImageFormat::Jpeg | image::ImageFormat::Png | image::ImageFormat::WebP)
    {
        return Err(format!("预览暂不支持该图片格式：{format:?}"));
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(budget.max_side);
    limits.max_image_height = Some(budget.max_side);
    limits.max_alloc = Some(budget.max_alloc); // 整帧解码的像素缓冲与解码器工作余量共用当前预算。
    reader.limits(limits);
    let decoded = reader.decode().map_err(|error| format!("解码图片失败：{error}"))?;
    let (width, height) = (decoded.width(), decoded.height());
    if width == 0 || height == 0 || width as u64 * height as u64 > budget.max_pixels
    {
        return Err("图片尺寸超限".to_string());
    }
    // 这些解码器必须输出完整首帧，但不必再次缩放整图并分配中间 RGBA 图。
    use image::GenericImageView;
    let (w,h)=(width,height); let (width,height)=size.map_or((w,h),|t|target_size(w,h,t));
    let mut bgra=Vec::with_capacity((width*height*4) as usize);
    for y in 0..height { for x in 0..width {
        let [r,g,b,a]=decoded.get_pixel(sample(x,w,width),sample(y,h,height)).0;
        bgra.extend_from_slice(&[premultiply(b,a),premultiply(g,a),premultiply(r,a),a]);
    }}
    #[cfg(test)] eprintln!("format={format:?} decoded_pixels={} converted_pixels={} output_allocation={}",w*h,bgra.len()/4,bgra.capacity());
    Ok(PreviewFrame { width, height, bgra })
}

fn target_size(w:u32,h:u32,target:(u32,u32))->(u32,u32) {
    let scale=(target.0 as f64/w as f64).min(target.1 as f64/h as f64).min(1.);
    ((w as f64*scale).round().max(1.) as u32,(h as f64*scale).round().max(1.) as u32)
}
fn sample(i:u32,src:u32,dst:u32)->u32 {((2*i+1)*src)/(2*dst)}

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
        // 只计解码，不包含生成文件；进程峰值另记，不能由输出缓冲推断。
        let started=std::time::Instant::now();
        let result = decode_first_frame(&path);
        eprintln!("preview_png_decode_us={}",started.elapsed().as_micros());
        std::fs::remove_file(path).unwrap();
        let frame = result.unwrap();
        assert_eq!((frame.width, frame.height, frame.bgra.len()), (1040, 520, 1040 * 520 * 4));
        assert_eq!(&frame.bgra[..4], &[30, 20, 10, 255]);
    }

    /// 4600×2587 的非隔行 RGBA PNG 超过旧的 4096 源边长限制，仍按目标上限流式缩成缩略图。
    #[test]
    fn wide_non_interlaced_png_streams_to_target_size()
    {
        let path = std::env::temp_dir().join(format!("desktop-tools-preview-large-{}.png", std::process::id()));
        image::RgbaImage::from_pixel(4600, 2587, image::Rgba([200, 100, 50, 128])).save(&path).unwrap();
        let frame = decode_first_frame(&path);
        std::fs::remove_file(&path).unwrap();
        let frame = frame.unwrap();
        assert_eq!((frame.width, frame.height, frame.bgra.len()), (1040, 585, 1040 * 585 * 4));
        assert_eq!(&frame.bgra[..4], &[25, 50, 100, 128]);
        assert_eq!(&frame.bgra[frame.bgra.len() - 4..], &[25, 50, 100, 128]);
    }

    /// 奇数尺寸、透明通道：不缩放时逐像素一致，缩小时取预览像素中心对应的源像素。
    #[test]
    fn preview_samples_png_at_target_pixel_centers() {
        let path=std::env::temp_dir().join(format!("desktop-tools-preview-sampling-{}.png",std::process::id()));
        image::RgbaImage::from_fn(5,3,|x,y|image::Rgba([x as u8,y as u8,20,255])).save(&path).unwrap();
        let small=decode_preview_sized(&path,(2,2)).unwrap();
        let full=decode_preview_sized(&path,(8,8)).unwrap();
        std::fs::remove_file(path).unwrap();
        assert_eq!((small.width,small.height),(2,1));
        assert_eq!(small.bgra,[20,1,1,255,20,1,3,255]);
        assert_eq!((full.width,full.height),(5,3)); assert_eq!(&full.bgra[56..],&[20,2,4,255]);
    }

    /// 全帧后端也只向 BGRA 转换目标像素；等比小图保持原尺寸和通道。
    #[test]
    fn fallback_formats_sample_target_after_full_decode() {
        for ext in ["bmp","jpg","gif","webp"] {
            let path=std::env::temp_dir().join(format!("desktop-tools-preview-sample-{}.{ext}",std::process::id()));
            let rgb=image::RgbImage::from_pixel(320,160,image::Rgb([40,80,120]));rgb.save(&path).unwrap();
            let start=std::time::Instant::now();let frame=decode_preview_sized(&path,(80,80)).unwrap();
            eprintln!("{ext}_decode_us={}",start.elapsed().as_micros());std::fs::remove_file(path).unwrap();
            assert_eq!((frame.width,frame.height,frame.bgra.len()),(80,40,12800));
            assert!(frame.bgra[0].abs_diff(120)<=3 && frame.bgra[2].abs_diff(40)<=3 && frame.bgra[3]==255);
        }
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

    /// 回归：整幅解码的 JPEG 超过旧的 4096 单边上限（真机大图 5000×2812、5202×9000）仍能采样到预览目标尺寸。
    #[test]
    fn large_jpeg_beyond_old_side_limit_decodes_to_target()
    {
        let path = std::env::temp_dir().join(format!("desktop-tools-preview-large-{}.jpg", std::process::id()));
        let source = image::RgbImage::from_pixel(5000, 320, image::Rgb([50, 160, 220])); // 宽度超过旧上限、像素总量很小以便测试快速生成。
        source.save(&path).expect("写高分辨率 JPEG");
        let frame = decode_preview_sized(&path, (1040, 840)).expect("大 JPEG 应能预览");
        std::fs::remove_file(&path).unwrap();
        assert_eq!((frame.width, frame.height), target_size(5000, 320, (1040, 840)));
        assert_eq!(frame.bgra.len(), (frame.width * frame.height * 4) as usize);
        for pixel in [&frame.bgra[..4], &frame.bgra[frame.bgra.len() - 4..]]
        {
            assert!(pixel[0].abs_diff(220) <= 12 && pixel[1].abs_diff(160) <= 12 && pixel[2].abs_diff(50) <= 12 && pixel[3] == 255, "采样像素 {pixel:?} 应接近源色");
        }
    }

    /// 回归：真实整帧超过旧分配上限的 JPEG（5202×4500 RGB 整帧 70,227,000 字节 > 旧 68,157,440）能整幅解码并采样到预览尺寸。
    #[test]
    fn large_jpeg_beyond_old_allocation_budget_decodes_to_target()
    {
        let path = std::env::temp_dir().join(format!("desktop-tools-preview-large-alloc-{}.jpg", std::process::id()));
        image::RgbImage::from_pixel(5202, 4500, image::Rgb([30, 180, 110])).save(&path).expect("写大分配 JPEG");
        let frame = decode_preview_sized(&path, (1040, 840)).expect("超过旧分配上限的 JPEG 应能预览");
        std::fs::remove_file(&path).unwrap();
        assert_eq!((frame.width, frame.height), target_size(5202, 4500, (1040, 840)));
        assert_eq!(frame.bgra.len(), (frame.width * frame.height * 4) as usize);
        for pixel in [&frame.bgra[..4], &frame.bgra[frame.bgra.len() - 4..]]
        {
            assert!(pixel[0].abs_diff(110) <= 14 && pixel[1].abs_diff(180) <= 14 && pixel[2].abs_diff(30) <= 14 && pixel[3] == 255, "采样像素 {pixel:?} 应接近源色");
        }
    }

    /// 分档边界：悬停预览放宽不抬高收集箱 96px 回退与媒体封面的整幅预算，大图仍按旧上限拒绝给既有调用方。
    #[test]
    fn compact_thumbnail_and_artwork_budgets_keep_old_side_limit()
    {
        let path = std::env::temp_dir().join(format!("desktop-tools-preview-compact-{}.jpg", std::process::id()));
        image::RgbImage::from_pixel(5000, 320, image::Rgb([50, 160, 220])).save(&path).expect("写高分辨率 JPEG");
        let thumbnail_error = decode_compact_thumbnail_sized(&path, (96, 96)).expect_err("96px 回退仍应拒绝超过旧整幅上限的图");
        assert!(thumbnail_error.contains("Image size exceeds limit"), "{thumbnail_error}");
        let bytes = std::fs::read(&path).unwrap();
        let artwork_error = decode_reader(image::ImageReader::new(std::io::Cursor::new(bytes))).expect_err("媒体封面仍应沿用旧整幅预算");
        assert!(artwork_error.contains("Image size exceeds limit"), "{artwork_error}");
        let frame = decode_preview_sized(&path, (1040, 840)).expect("同一文件在悬停预览中应成功");
        assert_eq!((frame.width, frame.height), target_size(5000, 320, (1040, 840)));
        std::fs::remove_file(&path).unwrap();
    }

    /// 回归：整幅解码的分配上限要覆盖真实高像素 JPEG（如 5202×9000 整帧约 140 MB），不能沿用旧的 65 MiB 预算。
    #[test]
    fn large_bitmap_declaration_is_not_rejected_by_old_allocation_budget()
    {
        let path = std::env::temp_dir().join(format!("desktop-tools-preview-large-{}.bmp", std::process::id()));
        let mut bytes = Vec::new(); // 只写 54 字节头：5200×4500 的 24 位整帧需要 70,200,000 字节，已超过旧分配上限。
        bytes.extend_from_slice(b"BM");
        bytes.extend_from_slice(&54u32.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&54u32.to_le_bytes());
        bytes.extend_from_slice(&40u32.to_le_bytes());
        bytes.extend_from_slice(&5200i32.to_le_bytes());
        bytes.extend_from_slice(&4500i32.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&24u16.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 24]); // 压缩、图像大小、分辨率、调色板等字段为零。
        std::fs::write(&path, bytes).unwrap();
        let error = decode_preview_sized(&path, (1040, 840)).expect_err("没有像素数据的 BMP 仍应失败关闭");
        std::fs::remove_file(&path).unwrap();
        assert!(!error.contains("Memory limit exceeded"), "不能先被旧分配上限拒绝：{error}");
        assert!(!error.contains("Image size exceeds limit"), "不能先被旧单边上限拒绝：{error}");
    }
}

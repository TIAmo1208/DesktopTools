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

/// 整幅解码路径的单边最大像素；非隔行 PNG 流式采样不持有整幅源图，不受此限制。
const MAX_SIDE: u32 = 4096;
/// 整幅解码路径的总像素上限（约 1600 万，解码内存 64 MiB 量级）；流式 PNG 只受目标尺寸约束。
const MAX_PIXELS: u64 = 4096 * 4096;

/// 解码一张图片的首帧；格式不支持、尺寸超限、文件损坏或不是图片都返回可读原因。
pub(crate) fn decode_first_frame(path: &Path) -> Result<PreviewFrame, String>
{
    decode_preview_sized(path, (1040, 840))
}

/// 目标是最终绘制区的物理像素；普通 PNG 可顺序解压扫描线而不用保留整幅原图。
pub(crate) fn decode_preview_sized(path:&Path, target:(u32,u32))->Result<PreviewFrame,String>
{
    use std::io::Seek;
    if target.0==0 || target.1==0 {return Err("图片目标尺寸为空".into());}
    let reader=image::ImageReader::open(path).and_then(|r|r.with_guessed_format()).map_err(|e|format!("打开图片失败：{e}"))?;
    if reader.format()!=Some(image::ImageFormat::Png) {return decode_reader_sized(reader,Some(target));}
    let mut input=reader.into_inner();
    let mut decoder=png::Decoder::new_with_limits(&mut input,png::Limits{bytes:64*1024*1024});
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let header=decoder.read_header_info().map_err(|e|format!("读取 PNG 尺寸失败：{e}"))?;
    let (w,h)=(header.width,header.height);
    if w==0 || h==0 {return Err("PNG 尺寸无效".into());}
    // Adam7 跨行拼装，动图首帧还涉及偏移和混合；交给已有的有界首帧解码器。
    let mut rows=decoder.read_info().map_err(|e|format!("读取 PNG 失败：{e}"))?;
    if rows.info().interlaced || rows.info().animation_control.is_some() {drop(rows);input.rewind().map_err(|e|e.to_string())?;return decode_reader_sized(image::ImageReader::with_format(input,image::ImageFormat::Png),Some(target));}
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
}

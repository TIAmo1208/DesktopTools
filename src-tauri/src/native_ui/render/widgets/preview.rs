//! 原生预览用的多格式图像解码。
//!
//! 选择 `image` crate（GitHub: image-rs/image，MIT/Apache-2.0）：BMP/GIF/ICO/JPEG/PNG/WebP 都是纯 Rust 解码，不需要
//! WebView2、系统编解码器或联网。检索不到「直接渲染到 Direct2D 的图片解码」这类额外项目，解码后统一交
//! 现有位图绘制（[`super::draw::DrawCommand::Image`]）。
//! SVG 静态矢量预览由现有 resvg/usvg（`default-features=false`）栅格化，不启用字体与内嵌位图解码。
//!
//! 边界：静态解码与动图首帧回退在这里有界完成；GIF/APNG/动态 WebP 的逐帧调度由 `preview_animation` 和预览窗负责。
//! 尺寸与分配都有上限；格式不在白名单时直接报错。
//! SVG 只由悬停的 `decode_preview_sized` 显式开启，紧凑缩略图与音乐封面等共用入口不开放 SVG。

#![allow(dead_code)] // 预览窗接入（#19）前只由测试使用。

use std::path::Path;

use crate::backend::features::image_formats::{self, ImageKind};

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
/// SVG 原始文件的有界读取上限（4 MiB）；gzip/SVGZ 不在当前入口解压。
const SVG_MAX_BYTES: usize = 4 * 1024 * 1024;
/// SVG 文档节点上限，避免超大 XML 在预览线程占用过多内存与时间。
const SVG_NODES_LIMIT: u32 = 8192;
/// 当前静态 SVG 预览不启用的文本与内嵌位图元素本地名；命中即明确拒绝，不静默缺字或漏图。
const SVG_UNSUPPORTED_ELEMENTS: [&str; 5] = ["text", "tspan", "textPath", "image", "feImage"];

/// 解码一张图片的首帧；格式不支持、尺寸超限、文件损坏或不是图片都返回可读原因。
pub(crate) fn decode_first_frame(path: &Path) -> Result<PreviewFrame, String>
{
    decode_preview_sized(path, (1040, 840))
}

/// 悬停预览：目标是最终绘制区的物理像素；普通 PNG 可顺序解压扫描线而不用保留整幅原图。
pub(crate) fn decode_preview_sized(path:&Path, target:(u32,u32))->Result<PreviewFrame,String>
{
    decode_sized_with_budget(path, target, PREVIEW_BUDGET, true)
}

/// 收集箱 96px 本地回退缩略图：沿用较小整幅预算，不开放 SVG，大图继续交给 Shell 图像服务。
pub(crate) fn decode_compact_thumbnail_sized(path: &Path, target: (u32, u32)) -> Result<PreviewFrame, String>
{
    decode_sized_with_budget(path, target, COMPACT_BUDGET, false)
}

/// 按调用方预算解码首帧并采样到目标尺寸；只有 `allow_svg_static` 为真时才允许受控 SVG 矢量预览。
fn decode_sized_with_budget(path:&Path, target:(u32,u32), budget: DecodeBudget, allow_svg_static: bool)->Result<PreviewFrame,String>
{
    use std::io::{Read, Seek};
    if target.0==0 || target.1==0 {return Err("图片目标尺寸为空".into());}
    if allow_svg_static
    {
        // 先按内容签名做有界探测，不依赖文件后缀；只有 SVG 走受限矢量路径，其余位图沿用原解码器。
        let mut probe=Vec::new();
        std::fs::File::open(path).map_err(|e|format!("打开图片失败：{e}"))?.take((SVG_MAX_BYTES+1) as u64).read_to_end(&mut probe).map_err(|e|format!("读取图片失败：{e}"))?;
        if probe.starts_with(&[0x1f,0x8b])
        {
            return Err("预览暂不支持 gzip/SVGZ 压缩的 SVG".into());
        }
        if matches!(image_formats::sniff(&probe),Some(ImageKind::Svg)) && ImageKind::Svg.spec().native.vector_static
        {
            if probe.len()>SVG_MAX_BYTES {return Err("SVG 文件超过 4 MiB 上限".into());}
            return decode_svg_static(&probe,target,budget);
        }
    }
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

/// 受控静态 SVG 预览：只渲染矢量图形，拒绝 DTD、文本、内嵌位图与任意外部资源。
fn decode_svg_static(bytes:&[u8], target:(u32,u32), budget:DecodeBudget)->Result<PreviewFrame,String>
{
    use resvg::usvg;
    if bytes.len()>SVG_MAX_BYTES {return Err("SVG 文件超过 4 MiB 上限".into());}
    let text=std::str::from_utf8(bytes).map_err(|_|"SVG 不是有效的 UTF-8 文本".to_string())?;
    // 与格式嗅探保持同一容错：跳过 BOM/根元素前的空白，再让 XML 声明位于文本首部。
    // 只裁前导不可见字符，不改动标签、属性、实体或其余任何内容。
    let text=text.trim_start_matches(|c:char| c=='\u{feff}'||c.is_whitespace());
    // 不走 usvg 自带的 from_str/from_data：它固定允许 DTD，且 from_data 遇到 gzip 会无界解压 SVGZ。
    let xml_options=usvg::roxmltree::ParsingOptions{allow_dtd:false,nodes_limit:SVG_NODES_LIMIT};
    let doc=usvg::roxmltree::Document::parse_with_options(text,xml_options).map_err(|error| {
        if matches!(&error,usvg::roxmltree::Error::DtdDetected)
        {
            "SVG 不允许 DOCTYPE/ENTITY 声明".to_string()
        }
        else
        {
            format!("解析 SVG 失败：{error}")
        }
    })?;
    if doc.root_element().tag_name().name()!="svg" {return Err("SVG 根元素必须为 <svg>".into());}
    for node in doc.descendants().filter(|node| node.is_element())
    {
        let name=node.tag_name().name();
        if SVG_UNSUPPORTED_ELEMENTS.contains(&name)
        {
            return Err(format!("SVG 含 <{name}>，当前静态矢量预览不支持文本与内嵌位图"));
        }
    }
    let mut options=usvg::Options::default();
    options.style_sheet=None; // 不注入外部样式表。
    // 显式标注与官方示例同形的闭包签名：兜底阻断 image/feImage 的 data:、本地路径、URL 与嵌套 SVG 解析。
    let resolve_data=Box::new(|_:&str,_:std::sync::Arc<Vec<u8>>,_:&usvg::Options|None);
    let resolve_string=Box::new(|_:&str,_:&usvg::Options|None);
    options.image_href_resolver=usvg::ImageHrefResolver{resolve_data,resolve_string};
    let tree=usvg::Tree::from_xmltree(&doc,&options).map_err(|error|format!("解析 SVG 失败：{error}"))?;
    let width=tree.size().width();
    let height=tree.size().height();
    if !width.is_finite() || !height.is_finite() || width<=0.0 || height<=0.0
    {
        return Err("SVG 尺寸无效".into());
    }
    // 沿用位图等比只缩小不放大；先按预算校验输出尺寸与像素缓冲，再分配 tiny-skia pixmap。
    let scale=(target.0 as f64/width as f64).min(target.1 as f64/height as f64).min(1.0);
    let out_w=(width as f64*scale).round().max(1.0);
    let out_h=(height as f64*scale).round().max(1.0);
    if !out_w.is_finite() || !out_h.is_finite() || out_w<1.0 || out_h<1.0 || out_w>u32::MAX as f64 || out_h>u32::MAX as f64
    {
        return Err("SVG 渲染尺寸无效".into());
    }
    let (out_w,out_h)=(out_w as u32,out_h as u32);
    let pixels=(out_w as u64).checked_mul(out_h as u64).ok_or_else(||"SVG 渲染尺寸超限".to_string())?;
    if out_w>budget.max_side || out_h>budget.max_side || pixels>budget.max_pixels
    {
        return Err("SVG 渲染尺寸超限".into());
    }
    let allocation=pixels.checked_mul(4).ok_or_else(||"SVG 渲染内存超限".to_string())?;
    if allocation>budget.max_alloc {return Err("SVG 渲染内存超限".into());}
    let scale_x=out_w as f32/width;
    let scale_y=out_h as f32/height;
    if !scale_x.is_finite() || !scale_y.is_finite() || scale_x<=0.0 || scale_y<=0.0
    {
        return Err("SVG 渲染比例无效".into());
    }
    let mut pixmap=resvg::tiny_skia::Pixmap::new(out_w,out_h).ok_or_else(||"SVG 渲染缓冲分配失败".to_string())?;
    let transform=resvg::tiny_skia::Transform::from_scale(scale_x,scale_y);
    resvg::render(&tree,transform,&mut pixmap.as_mut());
    // tiny-skia 像素是预乘 RGBA；只交换 R/B 得到既有绘制要求的预乘 BGRA，透明像素保持全零。
    let rgba=pixmap.data();
    let mut bgra=Vec::with_capacity(rgba.len());
    for pixel in rgba.chunks_exact(4) {bgra.extend_from_slice(&[pixel[2],pixel[1],pixel[0],pixel[3]]);}
    Ok(PreviewFrame{width:out_w,height:out_h,bgra})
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
    if !native_raster_supported(format)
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

/// 静态位图解码白名单：只认登记表声明原生可用且 `image` features 已编译的格式，SVG 不经过此函数。
fn native_raster_supported(format: image::ImageFormat) -> bool
{
    let kind=match format
    {
        image::ImageFormat::Bmp=>ImageKind::Bmp,
        image::ImageFormat::Gif=>ImageKind::Gif,
        image::ImageFormat::Ico=>ImageKind::Ico,
        image::ImageFormat::Jpeg=>ImageKind::Jpeg,
        image::ImageFormat::Png=>ImageKind::Png,
        image::ImageFormat::WebP=>ImageKind::Webp,
        _=>return false,
    };
    kind.spec().native.raster_static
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

    /// 新测试独占的临时文件路径：按测试名区分，避免并行用例互相覆盖。
    fn preview_temp(name: &str, extension: &str) -> std::path::PathBuf
    {
        std::env::temp_dir().join(format!("desktop-tools-preview-{name}-{}.{extension}", std::process::id()))
    }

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

    /// 登记表分列入口扩展名、WebView 安全 MIME、原生能力与 Shell 条件，并按内容签名识别格式。
    #[test]
    fn format_registry_separates_capabilities_and_sniffs_content()
    {
        use crate::backend::features::image_formats::{self, ImageKind as Kind};
        for extension in ["png", "jpg", "jpeg", "gif", "bmp", "webp", "ico", "PNG", "JpEg"]
        {
            assert!(image_formats::is_collect_image_extension(extension), "收集分类应包含 {extension}");
        }
        for extension in ["tif", "tiff", "avif", "heic", "svg", "apng", "txt"]
        {
            assert!(!image_formats::is_collect_image_extension(extension), "收集分类不得扩大到 {extension}");
        }
        for kind in [Kind::Png, Kind::Jpeg, Kind::Gif, Kind::Webp, Kind::Bmp, Kind::Ico]
        {
            assert!(kind.spec().native.raster_static, "{kind:?} 应有原生静态位图能力");
            assert!(kind.spec().web_data_mime.is_some(), "{kind:?} 应在 WebView 安全位图集合内");
        }
        for kind in [Kind::Tiff, Kind::Avif, Kind::Heic]
        {
            assert!(!kind.spec().native.raster_static, "{kind:?} 不得声称原生解码");
            assert!(kind.spec().shell_preview, "{kind:?} 保留既有 Shell 缩略图提示");
            assert!(kind.spec().web_data_mime.is_none(), "{kind:?} 不在 WebView data URL 白名单内");
        }
        assert!(Kind::Svg.spec().native.vector_static);
        assert!(!Kind::Svg.spec().native.raster_static);
        assert!(Kind::Svg.spec().web_data_mime.is_none(), "SVG 永远不进入浏览器位图 data URL 白名单");
        assert!(!Kind::Svg.spec().shell_preview);
        assert!(Kind::Png.spec().native.animation && Kind::Gif.spec().native.animation && Kind::Webp.spec().native.animation);
        assert!(!Kind::Tiff.spec().native.animation);

        assert_eq!(image_formats::sniff(b"\x89PNG\r\n\x1a\nrest"), Some(Kind::Png));
        assert_eq!(image_formats::sniff(b"\xff\xd8\xff\xe0rest"), Some(Kind::Jpeg));
        assert_eq!(image_formats::sniff(b"GIF89a"), Some(Kind::Gif));
        assert_eq!(image_formats::sniff(b"RIFF\x10\x00\x00\x00WEBPVP8 "), Some(Kind::Webp));
        assert_eq!(image_formats::sniff(b"BMrest"), Some(Kind::Bmp));
        assert_eq!(image_formats::sniff(b"\0\0\x01\0rest"), Some(Kind::Ico));
        assert_eq!(image_formats::sniff(b"II*\0rest"), Some(Kind::Tiff));
        assert_eq!(image_formats::sniff(b"MM\0*rest"), Some(Kind::Tiff));
        assert_eq!(image_formats::sniff(b"\x00\x00\x00\x18ftypavif\x00\x00\x00\x00mif1miaf"), Some(Kind::Avif));
        assert_eq!(image_formats::sniff(b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00mif1heic"), Some(Kind::Heic));
        let svg = b"\xEF\xBB\xBF \r\n<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- leading comment <svg> decoy -->\n<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 2 2\"></svg>";
        assert_eq!(image_formats::sniff(svg), Some(Kind::Svg), "BOM/空白/XML 声明/注释后仍应按内容识别 SVG");
        assert_eq!(image_formats::sniff(b"<!DOCTYPE svg PUBLIC \"-//W3C//DTD SVG 1.1//EN\" \"http://www.w3.org/Graphics/SVG/1.1/DTD/svg11.dtd\"><svg/>"), Some(Kind::Svg));
        assert_eq!(image_formats::sniff(b"<svg:svg xmlns:svg=\"http://www.w3.org/2000/svg\"/>"), Some(Kind::Svg));
        assert_eq!(image_formats::sniff(b"<svgfoo/>"), None);
        assert_eq!(image_formats::sniff(b"<html><body>not svg</body></html>"), None);
        assert_eq!(image_formats::sniff(b"not an image"), None);

        assert_eq!(image_formats::web_data_mime(b"\x89PNG\r\n\x1a\nrest"), Some("image/png"));
        assert_eq!(image_formats::web_data_mime(b"\0\0\x01\0rest"), Some("image/x-icon"));
        assert_eq!(image_formats::web_data_mime(svg), None, "SVG 不得返回 data URL MIME");
        assert_eq!(image_formats::web_data_mime(b"II*\0rest"), None);
        assert_eq!(image_formats::web_data_mime(b"\x00\x00\x00\x18ftypavif\x00\x00\x00\x00mif1miaf"), None);
        assert_eq!(image_formats::web_data_mime(b"\x00\x00\x00\x18ftypheic\x00\x00\x00\x00mif1heic"), None);
    }

    /// 开启 image 的 ico 特性后，静态整幅白名单按内容把 ICO 解成首帧预乘 BGRA。
    #[test]
    fn decodes_ico_to_premultiplied_bgra()
    {
        use image::ImageEncoder;
        let pixels = [200u8, 100, 50, 128, 10, 20, 30, 255]; // RGBA 半透明 + 不透明两个像素。
        let mut bytes = Vec::new();
        image::codecs::ico::IcoEncoder::new(&mut bytes).write_image(&pixels, 2, 1, image::ExtendedColorType::Rgba8).expect("合成 ICO");
        let path = preview_temp("ico", "ico");
        std::fs::write(&path, bytes).expect("写样例 ICO");
        let frame = decode_first_frame(&path).expect("应能解码 ICO");
        std::fs::remove_file(&path).expect("清理样例");
        assert_eq!((frame.width, frame.height), (2, 1));
        assert_eq!(frame.bgra.len(), 8);
        assert_eq!(&frame.bgra[..4], &[(50u16 * 128 / 255) as u8, (100u16 * 128 / 255) as u8, (200u16 * 128 / 255) as u8, 128]);
        assert_eq!(&frame.bgra[4..], &[30, 20, 10, 255]);
    }

    /// 合成矢量 SVG：BOM/XML 声明/注释仍可解析；半透明像素预乘、透明背景保留，不依赖真实外部图片。
    #[test]
    fn decodes_static_svg_to_premultiplied_bgra_with_transparency()
    {
        let svg = "\u{feff}  <?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- comment -->\n<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"3\" height=\"1\" viewBox=\"0 0 3 1\"><rect x=\"0\" y=\"0\" width=\"1\" height=\"1\" fill=\"#c86432\" fill-opacity=\"0.5019608\"/><rect x=\"1\" y=\"0\" width=\"1\" height=\"1\" fill=\"#0a141e\"/></svg>";
        let path = preview_temp("svg-vector", "svg");
        std::fs::write(&path, svg.as_bytes()).expect("写样例 SVG");
        let frame = decode_preview_sized(&path, (8, 8)).expect("应能解码合成 SVG");
        std::fs::remove_file(&path).expect("清理样例");
        assert_eq!((frame.width, frame.height), (3, 1), "小尺寸矢量沿用只缩小不放大口径");
        assert_eq!(frame.bgra.len(), 12);
        let semi = &frame.bgra[..4];
        assert_eq!(semi[3], 128, "Alpha 应保持 128");
        for (actual, expected) in semi.iter().zip([25u8, 50, 100, 128])
        {
            assert!(actual.abs_diff(expected) <= 2, "预乘 BGRA {semi:?} 应接近 {expected}");
        }
        let opaque = &frame.bgra[4..8];
        assert!(opaque[0].abs_diff(30) <= 1 && opaque[1].abs_diff(20) <= 1 && opaque[2].abs_diff(10) <= 1 && opaque[3] == 255, "{opaque:?}");
        assert_eq!(&frame.bgra[8..], &[0, 0, 0, 0], "透明背景必须保留全零");
    }

    /// SVG 按目标等比缩小；紧凑缩略图、音乐封面等共用位图入口不得开放 SVG。
    #[test]
    fn scales_svg_to_target_without_opening_shared_bitmap_entries()
    {
        let svg = "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"320\" height=\"160\" viewBox=\"0 0 320 160\"><rect width=\"320\" height=\"160\" fill=\"#3366cc\"/></svg>";
        let path = preview_temp("svg-scale", "svg");
        std::fs::write(&path, svg).expect("写缩放样例 SVG");
        let frame = decode_preview_sized(&path, (80, 80)).expect("大矢量应按目标缩小");
        let compact = decode_compact_thumbnail_sized(&path, (80, 80)).expect_err("紧凑回退不得开放 SVG");
        let bytes = std::fs::read(&path).expect("读取缩放样例");
        let artwork = decode_reader(image::ImageReader::new(std::io::Cursor::new(bytes))).expect_err("音乐封面等通用入口不得开放 SVG");
        std::fs::remove_file(&path).expect("清理缩放样例");
        assert_eq!((frame.width, frame.height, frame.bgra.len()), (80, 40, 80 * 40 * 4));
        assert!(compact.contains("图片") || compact.contains("格式"), "{compact}");
        assert!(artwork.contains("图片") || artwork.contains("格式"), "{artwork}");
        for pixel in [&frame.bgra[..4], &frame.bgra[frame.bgra.len() - 4..]]
        {
            assert!(pixel[0].abs_diff(204) <= 2 && pixel[1].abs_diff(102) <= 2 && pixel[2].abs_diff(51) <= 2 && pixel[3] >= 254, "缩放像素 {pixel:?} 应接近源色");
        }
    }

    /// 受控 SVG 拒绝 DTD/实体、文本/内嵌位图、gzip/SVGZ、非法 UTF-8、非 SVG 根、节点数超限与超 4 MiB 输入。
    #[test]
    fn rejects_unsafe_or_unsupported_svg_inputs()
    {
        let path = preview_temp("svg-safety", "svg");
        let mut cases: Vec<(Vec<u8>, &str)> = Vec::new();
        cases.push((b"<?xml version=\"1.0\"?><!DOCTYPE svg [<!ENTITY xxe SYSTEM \"file:///sentinel-not-read.png\">]><svg xmlns=\"http://www.w3.org/2000/svg\" width=\"2\" height=\"2\"><rect width=\"2\" height=\"2\"/></svg>".to_vec(), "DOCTYPE"));
        for name in SVG_UNSUPPORTED_ELEMENTS
        {
            cases.push((format!("<svg xmlns=\"http://www.w3.org/2000/svg\"><{name} href=\"file:///sentinel-not-read.png\"/></svg>").into_bytes(), name));
        }
        cases.push((b"\x1f\x8b\x08\x00SVGZ gzip payload".to_vec(), "gzip"));
        let mut invalid_utf8 = b"<svg xmlns=\"http://www.w3.org/2000/svg\">".to_vec();
        invalid_utf8.push(0xff);
        invalid_utf8.extend_from_slice(b"</svg>");
        cases.push((invalid_utf8, "UTF-8"));
        for (bytes, expected) in &cases
        {
            std::fs::write(&path, bytes.as_slice()).expect("写安全样例");
            let error = decode_preview_sized(&path, (8, 8)).expect_err("危险或不支持的 SVG 必须失败关闭");
            std::fs::remove_file(&path).expect("清理安全样例");
            assert!(error.contains(*expected), "期望错误含 {expected}，实际：{error}");
        }

        // 非 SVG 根不属于 SVG 预览，仍按原图片入口失败关闭。
        std::fs::write(&path, b"<?xml version=\"1.0\"?><html><body/></html>").expect("写非 SVG 样例");
        let error = decode_preview_sized(&path, (8, 8)).expect_err("非 SVG 根应拒绝");
        std::fs::remove_file(&path).expect("清理非 SVG 样例");
        assert!(error.contains("图片") || error.contains("SVG"), "{error}");

        // 原始字节超过 4 MiB：内容识别为 SVG 后，在 XML 解析前拒绝。
        let mut oversized = b"<svg xmlns=\"http://www.w3.org/2000/svg\">".to_vec();
        oversized.resize(SVG_MAX_BYTES + 1, b' ');
        let oversized_path = preview_temp("svg-oversized", "svg");
        std::fs::write(&oversized_path, &oversized).expect("写超大 SVG 样例");
        let error = decode_preview_sized(&oversized_path, (8, 8)).expect_err("超大 SVG 必须拒绝");
        std::fs::remove_file(&oversized_path).expect("清理超大 SVG 样例");
        assert!(error.contains("4 MiB") || error.contains("上限"), "{error}");

        // 节点数超过 8192：在 XML 解析阶段拒绝，不进入栅格化。
        let mut many_nodes = b"<svg xmlns=\"http://www.w3.org/2000/svg\">".to_vec();
        for _ in 0..(SVG_NODES_LIMIT as usize + 8)
        {
            many_nodes.extend_from_slice(b"<g/>");
        }
        many_nodes.extend_from_slice(b"</svg>");
        std::fs::write(&path, &many_nodes).expect("写多节点 SVG 样例");
        let error = decode_preview_sized(&path, (8, 8)).expect_err("节点超限必须拒绝");
        std::fs::remove_file(&path).expect("清理多节点 SVG 样例");
        assert!(error.contains("SVG") || error.contains("解析"), "{error}");
    }
}

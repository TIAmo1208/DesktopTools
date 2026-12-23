//! 图片格式登记表：集中描述扩展名提示、WebView 安全位图 MIME、原生能力与 Shell 缩略图条件。
//!
//! 各列是独立事实，调用方只读取自己需要的列：收集分类不能因为原生支持而扩大，WebView data URL
//! 不能因为文件扩展名像图片而放开，Shell 提示也不代表系统一定能生成缩略图。

/// 登记在表的图片格式分类（APNG 属于 PNG 容器，不单列）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ImageKind
{
    Png,
    Jpeg,
    Gif,
    Webp,
    Bmp,
    Ico,
    Tiff,
    Avif,
    Heic,
    Svg,
}

/// 原生能力分列：静态位图（含动图首帧）、静态矢量栅格化、逐帧动画解码 API。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct NativeSupport
{
    /// 已编译的位图解码器可以解静态图或动图首帧。
    pub raster_static: bool,
    /// 已实现受控的静态 SVG 矢量栅格化。
    pub vector_static: bool,
    /// 已编译的位图解码器具备逐帧动画 API；原生悬停预览已接入 GIF/APNG/动态 WebP 播放。
    #[allow(dead_code)]
    pub animation: bool,
}

/// 单个格式的能力事实；字段为空或为 `false` 时调用方必须失败关闭。
#[derive(Clone, Copy, Debug)]
pub(crate) struct ImageFormatSpec
{
    pub kind: ImageKind,
    /// 小写、不带点，仅作入口提示，不作为安全判定或解码依据。
    pub extensions: &'static [&'static str],
    /// 仅当文件签名属于浏览器安全位图时给出 data URL MIME；SVG 等永不为 `Some`。
    pub web_data_mime: Option<&'static str>,
    pub native: NativeSupport,
    /// 门户等内容缩略图是否适合询问 Shell；只是条件提示，失败仍回退系统图标。
    pub shell_preview: bool,
}

/// 唯一的格式登记表；原生能力与 `Cargo.toml` 的 `image` features 保持同步。
pub(crate) const REGISTRY: &[ImageFormatSpec] = &[
    ImageFormatSpec {
        kind: ImageKind::Png,
        extensions: &["png"],
        web_data_mime: Some("image/png"),
        native: NativeSupport { raster_static: true, vector_static: false, animation: true },
        shell_preview: true,
    },
    ImageFormatSpec {
        kind: ImageKind::Jpeg,
        extensions: &["jpg", "jpeg"],
        web_data_mime: Some("image/jpeg"),
        native: NativeSupport { raster_static: true, vector_static: false, animation: false },
        shell_preview: true,
    },
    ImageFormatSpec {
        kind: ImageKind::Gif,
        extensions: &["gif"],
        web_data_mime: Some("image/gif"),
        native: NativeSupport { raster_static: true, vector_static: false, animation: true },
        shell_preview: true,
    },
    ImageFormatSpec {
        kind: ImageKind::Webp,
        extensions: &["webp"],
        web_data_mime: Some("image/webp"),
        native: NativeSupport { raster_static: true, vector_static: false, animation: true },
        shell_preview: true,
    },
    ImageFormatSpec {
        kind: ImageKind::Bmp,
        extensions: &["bmp"],
        web_data_mime: Some("image/bmp"),
        native: NativeSupport { raster_static: true, vector_static: false, animation: false },
        shell_preview: true,
    },
    ImageFormatSpec {
        kind: ImageKind::Ico,
        extensions: &["ico"],
        web_data_mime: Some("image/x-icon"),
        native: NativeSupport { raster_static: true, vector_static: false, animation: false },
        // 保持既有门户行为：ICO 直接用系统图标，不当作内容缩略图提示。
        shell_preview: false,
    },
    ImageFormatSpec {
        kind: ImageKind::Tiff,
        extensions: &["tif", "tiff"],
        web_data_mime: None,
        native: NativeSupport { raster_static: false, vector_static: false, animation: false },
        shell_preview: true,
    },
    ImageFormatSpec {
        kind: ImageKind::Avif,
        extensions: &["avif"],
        web_data_mime: None,
        native: NativeSupport { raster_static: false, vector_static: false, animation: false },
        shell_preview: true,
    },
    ImageFormatSpec {
        kind: ImageKind::Heic,
        extensions: &["heic"],
        web_data_mime: None,
        native: NativeSupport { raster_static: false, vector_static: false, animation: false },
        shell_preview: true,
    },
    ImageFormatSpec {
        kind: ImageKind::Svg,
        extensions: &["svg"],
        web_data_mime: None,
        native: NativeSupport { raster_static: false, vector_static: true, animation: false },
        shell_preview: false,
    },
];

impl ImageKind
{
    /// 取本格式的登记项；登记表与枚举必须一一对应。
    pub(crate) fn spec(self) -> &'static ImageFormatSpec
    {
        REGISTRY.iter().find(|entry| entry.kind == self).expect("图片格式登记表缺少对应条目")
    }
}

/// 按入口扩展名找登记项；大小写不敏感，允许调用方带前导点，仅作提示不做安全决策。
pub(crate) fn spec_by_extension(extension: &str) -> Option<&'static ImageFormatSpec>
{
    let extension = extension.strip_prefix('.').unwrap_or(extension);
    REGISTRY.iter().find(|entry| entry.extensions.iter().any(|candidate| candidate.eq_ignore_ascii_case(extension)))
}

/// 收集箱当前只把浏览器安全位图的扩展名归为图片，复用 `web_data_mime` 列保持原集合，不自动扩大分类。
pub(crate) fn is_collect_image_extension(extension: &str) -> bool
{
    spec_by_extension(extension).is_some_and(|entry| entry.web_data_mime.is_some())
}

/// 普通文件项中仅原生悬停预览可读的矢量源：不进入收集箱图片分类、图像槽、文档插图或 WebView 数据出口。
pub(crate) fn is_native_vector_preview_extension(extension: &str) -> bool
{
    spec_by_extension(extension).is_some_and(|entry| entry.kind == ImageKind::Svg && entry.native.vector_static)
}

/// 按文件内容签名识别格式；扩展名永远不参与判定。
pub(crate) fn sniff(bytes: &[u8]) -> Option<ImageKind>
{
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n")
    {
        return Some(ImageKind::Png);
    }
    if bytes.starts_with(b"\xff\xd8\xff")
    {
        return Some(ImageKind::Jpeg);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")
    {
        return Some(ImageKind::Gif);
    }
    if bytes.len() >= 12 && bytes.get(..4) == Some(b"RIFF".as_slice()) && bytes.get(8..12) == Some(b"WEBP".as_slice())
    {
        return Some(ImageKind::Webp);
    }
    if bytes.starts_with(b"II*\0") || bytes.starts_with(b"MM\0*")
    {
        return Some(ImageKind::Tiff);
    }
    if bytes.starts_with(b"BM")
    {
        return Some(ImageKind::Bmp);
    }
    if bytes.starts_with(b"\0\0\x01\0")
    {
        return Some(ImageKind::Ico);
    }
    if let Some(kind) = sniff_isobmff(bytes)
    {
        return Some(kind);
    }
    sniff_svg(bytes)
}

/// 只返回浏览器安全位图的 MIME；SVG、TIFF、AVIF、HEIC 等即使签名可识别也返回 `None`。
pub(crate) fn web_data_mime(bytes: &[u8]) -> Option<&'static str>
{
    sniff(bytes).and_then(|kind| kind.spec().web_data_mime)
}

/// 识别 ISO BMFF 的 `ftyp` 品牌：AVIF 优先，HEIC/HEIF 家族归类为 Heic。
fn sniff_isobmff(bytes: &[u8]) -> Option<ImageKind>
{
    if bytes.len() < 16 || bytes.get(4..8) != Some(b"ftyp".as_slice())
    {
        return None;
    }
    let box_size = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let end = if box_size == 0
    {
        bytes.len()
    }
    else if box_size < 16
    {
        return None;
    }
    else
    {
        box_size.min(bytes.len())
    };
    let mut saw_heif = false;
    for (index, brand) in bytes[8..end].chunks_exact(4).enumerate()
    {
        // 8..12 是主品牌，12..16 是次版本号；兼容品牌从 16 开始。
        if index == 1
        {
            continue;
        }
        if brand == b"avif".as_slice() || brand == b"avis".as_slice()
        {
            return Some(ImageKind::Avif);
        }
        if brand == b"heic".as_slice() || brand == b"heix".as_slice() || brand == b"hevc".as_slice() || brand == b"hevx".as_slice() || brand == b"heim".as_slice() || brand == b"heis".as_slice() || brand == b"hevm".as_slice() || brand == b"hevs".as_slice() || brand == b"mif1".as_slice() || brand == b"msf1".as_slice()
        {
            saw_heif = true;
        }
    }
    saw_heif.then_some(ImageKind::Heic)
}

/// 容错识别 SVG 开头：UTF-8 BOM、空白、XML 声明/处理指令、注释和 svg 的 DOCTYPE 之后应是 `<svg>` 根元素。
fn sniff_svg(bytes: &[u8]) -> Option<ImageKind>
{
    let mut rest = if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) { &bytes[3..] } else { bytes };
    loop
    {
        rest = trim_xml_whitespace(rest);
        if rest.starts_with(b"<!--")
        {
            let end = find_bytes(&rest[4..], b"-->")?;
            rest = &rest[4 + end + 3..];
        }
        else if rest.starts_with(b"<?")
        {
            let end = find_bytes(&rest[2..], b"?>")?;
            rest = &rest[2 + end + 2..];
        }
        else if rest.starts_with(b"<!DOCTYPE")
        {
            let after_keyword = trim_xml_whitespace(&rest[b"<!DOCTYPE".len()..]);
            let name_end = after_keyword.iter().position(|byte| byte.is_ascii_whitespace() || matches!(*byte, b'[' | b'>'))?;
            return is_svg_element_name(&after_keyword[..name_end]).then_some(ImageKind::Svg);
        }
        else
        {
            break;
        }
    }
    if rest.first() != Some(&b'<')
    {
        return None;
    }
    let after_lt = &rest[1..];
    let name_end = after_lt.iter().position(|byte| byte.is_ascii_whitespace() || matches!(*byte, b'>' | b'/'))?;
    is_svg_element_name(&after_lt[..name_end]).then_some(ImageKind::Svg)
}

/// XML 规定的前导空白（空格、制表、回车、换行）。
fn trim_xml_whitespace(mut bytes: &[u8]) -> &[u8]
{
    while let Some((first, rest)) = bytes.split_first()
    {
        if matches!(*first, b' ' | b'\t' | b'\r' | b'\n')
        {
            bytes = rest;
        }
        else
        {
            break;
        }
    }
    bytes
}

/// 判断元素名在去掉可选命名空间前缀后，本地名是否恰为 `svg`。
fn is_svg_element_name(name: &[u8]) -> bool
{
    let local = name.iter().rposition(|byte| *byte == b':').map_or(name, |index| &name[index + 1..]);
    local == b"svg".as_slice()
}

/// 有界子串查找，找不到或前缀注释未闭合时返回 `None`。
fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize>
{
    if needle.is_empty() || haystack.len() < needle.len()
    {
        return None;
    }
    haystack.windows(needle.len()).position(|window| window == needle)
}

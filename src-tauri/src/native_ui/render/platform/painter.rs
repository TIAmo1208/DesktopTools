//! 把 [`super::draw::DrawCommand`] 落到 Direct2D / DirectWrite。
//!
//! 约定：
//! - 绘制坐标是 DIP；进入绘制前让 Direct2D 按该显示器 DPI 光栅化（文字才清晰），DIP→物理像素由 D2D 完成；
//! - 文本走系统界面字体（中文优先「Microsoft YaHei UI」，再退雅黑、宋体、Segoe UI）；
//! - 文本契约：`max_lines` 超过时按实际布局前 N 行高度裁剪，不补省略号，
//!   行数测量用 `IDWriteTextLayout::GetLineMetrics` 的实际结果；
//! - 文本格式缓存按 (字重, 字号×10 四舍五入, 对齐) 建键，**创建值也用同一个舍入后的字号**，
//!   缓存条目数有上界，避免任意字号常驻积累；
//! - 任何一步失败都必须把本帧已压入的裁剪/图层弹出去，不能给下一帧留脏状态。

#[path="painter_readback.rs"] mod readback;
use std::collections::HashMap;

use windows::{
    Win32::{
        Foundation::E_FAIL,
        Graphics::{
            Direct2D::{Common::*, *},
            DirectWrite::*,
            Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
        },
    },
    core::{Error, HSTRING, Interface, Result, w},
};

use super::draw::{Color, DrawCommand, DrawList, Rect, TextAlign};
use super::geometry::DpiScale;
use crate::native_ui::render::typography::{FontGeneration, TEXT_LANGUAGE, TextStyle};

/// 字体退回只记一次，避免每个窗口各刷一条。
static FONT_FALLBACK_LOGGED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 偏好里的界面字体（诊断入口装配前写入；空表示回到系统默认）。
static PREFERRED_FAMILY: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// 记录偏好字体；空串清掉偏好，回到系统字体解析。
pub fn set_preferred_family(family: &str)
{
    let family = family.trim();
    *PREFERRED_FAMILY.lock().unwrap_or_else(|error| error.into_inner()) = (!family.is_empty()).then(|| family.to_string());
}

/// 当前偏好字体（设置过且非空）。
pub(crate) fn preferred_family() -> Option<String> { PREFERRED_FAMILY.lock().unwrap_or_else(|error| error.into_inner()).clone() }

/// 文本格式缓存上限：超出就整体清空（字体档位本来就少，不做 LRU）。
const MAX_FORMATS: usize = 32;
/// 位图缓存上限：超出就整体清空（桌面项目数量有限，不做 LRU）。
const MAX_BITMAPS: usize = 512;

/// 单帧绘制器：持有 DirectWrite 工厂与按需缓存。
pub struct Painter
{
    /// 定向取证：绘制阶段交给 DirectWrite 的显式建布局和隐式 DrawText 次数。
    #[cfg(test)]
    pub(super) layout_requests: u64,
    write: IDWriteFactory,                               // 文本工厂，跨帧复用。
    family: String,                                      // 解析后的界面字体族。
    formats: HashMap<(FontGeneration, &'static str, u16, u32, u8), IDWriteTextFormat>, // (字体代次, 语言, 字重, 字号×10, 对齐、模式与垂直对齐) → 文本格式。
    tabular: Option<IDWriteTypography>,                 // 表格数字排版特性（时钟用），懒创建。
    brushes: HashMap<u32, ID2D1SolidColorBrush>,         // 颜色 → 画刷（每帧清空）。
    bitmap_use: u64, // 最近命中顺序，超限只淘汰最久未使用的位图。
    bitmaps: HashMap<usize, (std::sync::Weak<crate::backend::platform::windows::shell_image::ShellImage>, ID2D1Bitmap, usize, u64)>,                // 图像身份 → 位图（跨帧复用，有上界）。
    layers: Vec<Option<ID2D1Layer>>,                     // 本帧实际压入的栈（None 是裁剪）。
    layouts: HashMap<u64, (IDWriteTextLayout, f32)>,     // (字体代次, 语言, 文本, 字号, 字重, 对齐, 宽高, 行数) → 排版与实测可见高（跨帧复用，有上界）。
    font_generation: FontGeneration,                    // 实际字族与私有字体源的身份代次。
    private_font: Option<std::rc::Rc<PrivateFont>>, // 先释放格式与布局，再释放加载器。
    source_bytes: Option<std::sync::Arc<[u8]>>,
    requested: String,
}

use crate::backend::platform::windows::theme_font::PrivateFont;

impl Painter
{
    /// 创建文本工厂；字体族优先用偏好里保存的界面字体，没有才解析系统默认。
    pub fn new() -> Result<Self> { Self::with_family(preferred_family().as_deref()) }

    /// 指定字体族创建；空串或 `None` 时退回系统字体解析（偏好里是主题写入的字体名，主题只改数据）。
    pub fn with_family(family: Option<&str>) -> Result<Self>
    {
        let mut painter=Self::without_text()?;
        painter.set_family(family.unwrap_or(""))?;
        Ok(painter)
    }

    /// 只画围栏提示几何的辅助画笔不采纳字体，不改所属线程的文字测量状态。
    pub(super) fn without_text() -> Result<Self> {
        let write: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };
        Ok(Self { #[cfg(test)] layout_requests: 0, write, family: String::new(), formats: HashMap::new(), brushes: HashMap::new(), bitmap_use: 0, bitmaps: HashMap::new(), layers: Vec::new(), layouts: HashMap::new(), font_generation: FontGeneration::ZERO, tabular: None, private_font: None, source_bytes: None, requested: String::new() })
    }

    pub fn set_family(&mut self, family: &str) -> Result<bool> { self.set_font_source(family,None) }

    /// 当前实际字族与私有字体源的代次；字体代次变化时旧格式/布局缓存不可复用。
    pub(in crate::native_ui::render) fn font_generation(&self) -> FontGeneration { self.font_generation }

    /// 重新向线程内文本引擎采纳这份绘制器的真实字体源；若线程已换到别的绘制器，代次随之更新并清掉旧缓存。
    fn adopt_text_font(&mut self) -> FontGeneration
    {
        // 只画围栏提示几何的辅助画笔没有字体源，不得污染所属线程的文字测量状态。
        if self.family.is_empty()
        {
            return self.font_generation;
        }
        let generation = super::text_metrics::adopt_font_from(&self.requested, &self.family, self.private_font.clone(), self.source_bytes.clone());
        if generation != self.font_generation
        {
            self.formats.clear();
            self.layouts.clear();
            self.tabular = None;
            self.font_generation = generation;
        }
        generation
    }

    /// 供稳定层树比较与失效使用：返回已采纳字体源的当前代次。
    pub(in crate::native_ui::render) fn refresh_font_generation(&mut self) -> FontGeneration { self.adopt_text_font() }

    /// 运行期只读取当前已注册主题的声明；清单重扫或撤下后同名族也会换代。
    pub(super) fn apply_theme_font(&mut self, app: Option<&tauri::AppHandle>, p: &crate::contracts::settings::ApplicationPreferences) -> Result<bool> {
        use tauri::Manager;
        let bytes=app.and_then(|app|app.try_state::<crate::backend::features::component_runtime::ComponentRuntimeState>()).and_then(|rt|rt.active_font(p));
        self.set_font_source(&p.font_family,bytes)
    }

    fn set_font_source(&mut self, requested: &str, bytes: Option<std::sync::Arc<[u8]>>) -> Result<bool> {
        let requested=requested.trim();
        let same_bytes=match (&self.source_bytes,&bytes) { (Some(a),Some(b))=>std::sync::Arc::ptr_eq(a,b),(None,None)=>true,_=>false };
        if !self.family.is_empty() && self.requested==requested && same_bytes {
            self.adopt_text_font(); return Ok(false);
        }
        let private=bytes.as_deref().and_then(|b|match PrivateFont::load(&self.write,b) {
            Ok(font)=>Some(std::rc::Rc::new(font)), Err(e)=>{crate::log_warn!("原生绘制：主题字族 {requested} 加载失败：{e}");None}
        });
        let family=if let Some(font)=&private {font.family.clone()} else if !requested.is_empty() && family_exists(&self.write,requested) {requested.into()} else {
            if !requested.is_empty() && !FONT_FALLBACK_LOGGED.swap(true,std::sync::atomic::Ordering::Relaxed) {crate::log_warn!("原生绘制：找不到字族 {requested}，使用系统界面字体");}
            resolve_ui_family(&self.write)?
        };
        let changed=family!=self.family || !same_bytes;
        if changed {self.formats.clear();self.layouts.clear();self.tabular=None;}
        self.requested=requested.into();self.source_bytes=bytes;self.family=family;self.private_font=private;
        let previous_generation=self.font_generation;
        self.font_generation=super::text_metrics::adopt_font_from(&self.requested,&self.family,self.private_font.clone(),self.source_bytes.clone());
        if self.font_generation!=previous_generation
        {
            // 请求族变化但实际解析族/字节不变时代次也会变化（身份包含请求族），旧缓存必须一起作废。
            self.formats.clear();self.layouts.clear();self.tabular=None;
        }
        Ok(changed)
    }

    /// 测量一段文本在给定宽度下按当前字体排版的自然高度（旧绝对字号调用兼容入口；真实入口见 `measure_wrapped_height`）。
    pub fn measure(&mut self, text: &str, size: f32, weight: u16, width: f32) -> Result<f32>
    {
        if text.is_empty() || width <= 0.0
        {
            return Ok(0.0);
        }
        self.adopt_text_font();
        let style = TextStyle::wrapped(round_tenth(size), weight, 0);
        super::text_metrics::measure_style_height(text, &style, width, self.font_generation)
    }

    /// 以真实字族、字号和字符整形测量单行固有宽度（旧绝对字号调用兼容入口）。
    pub fn measure_caption_width(&mut self, text: &str, size: f32, weight: u16) -> Result<f32>
    {
        if text.is_empty()
        {
            return Ok(0.0);
        }
        self.adopt_text_font();
        let style = TextStyle::caption(round_tenth(size), weight);
        super::text_metrics::measure_style_width(text, &style, self.font_generation)
    }

    /// 与绘制器绑定的统一真实量测：单行固有宽度（Caption / Wrap / Tabular 由 TextStyle 决定），失败闭合为错误。
    pub(in crate::native_ui::render) fn measure_width(&mut self, text: &str, style: &TextStyle) -> Result<f32>
    {
        if text.is_empty()
        {
            return Ok(0.0);
        }
        self.adopt_text_font();
        super::text_metrics::measure_style_width(text, style, self.font_generation)
    }

    /// 与绘制器绑定的统一真实量测：给定宽度下折行高度；Wrap 指定 max_lines 时只累计前 N 条真实行高。
    pub(in crate::native_ui::render) fn measure_wrapped_height(&mut self, text: &str, style: &TextStyle, width: f32) -> Result<f32>
    {
        if text.is_empty() || width <= 0.0
        {
            return Ok(0.0);
        }
        self.adopt_text_font();
        super::text_metrics::measure_style_height(text, style, width, self.font_generation)
    }

    /// 夹具读取与正式指令同格式的布局；不创建绘图设备，也不改动绘制路径。
    pub(in crate::native_ui::render) fn fixture_text_layout(&mut self, text: &str, size: f32, weight: u16, align: TextAlign, rect: Rect, caption: bool, tabular: bool) -> Result<IDWriteTextLayout>
    {
        self.adopt_text_font();
        if tabular
        {
            return self.cached_layout(text, size, weight, align, rect.width, rect.height, u16::MAX, true).map(|(layout, _)| layout);
        }
        let format = self.format_mode(size, weight, align, caption, false)?;
        let utf16: Vec<_> = text.encode_utf16().collect();
        unsafe { self.write.CreateTextLayout(&utf16, &format, rect.width, rect.height) }
    }

    /// 实际使用的字体族（诊断与记录用）。
    pub fn family(&self) -> &str { &self.family }

    /// 当前缓存的文本格式数量（诊断与单测用，验证有上界）。
    pub fn cached_formats(&self) -> usize { self.formats.len() }

    /// 懒创建表格数字排版特性（DirectWrite 没有字面量可用，只能 AddFontFeature）。
    /// 使用实际等宽数字特性测量消息时刻，避免启用 tnum 后数字被裁掉。
    pub(in crate::native_ui::render) fn measure_tabular_width(&mut self, text: &str, size: f32, weight: u16) -> Result<f32> {
        if text.is_empty() { return Ok(0.); }
        self.adopt_text_font();
        let (layout,_) = self.cached_layout(text,size,weight,TextAlign::Start,304.,32.,u16::MAX,true)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut metrics)?; }
        Ok(metrics.widthIncludingTrailingWhitespace)
    }

    fn tabular_typography(&mut self) -> Result<IDWriteTypography>
    {
        if let Some(typography) = &self.tabular
        {
            return Ok(typography.clone());
        }
        let typography = unsafe { self.write.CreateTypography()? };
        unsafe { typography.AddFontFeature(DWRITE_FONT_FEATURE { nameTag: DWRITE_FONT_FEATURE_TAG_TABULAR_FIGURES, parameter: 1 })? };
        self.tabular = Some(typography.clone());
        Ok(typography)
    }

    /// 按指令序列绘制一帧。
    ///
    /// `clip`：把绘制限制在更新区域内（DIP）；调用方负责在这块区域里先擦出底色。
    /// 栈校验在**任何 GPU 调用之前**完成；绘制中出错时本帧的图层与裁剪都会弹出。
    pub fn paint(&mut self, target: &ID2D1RenderTarget, list: &DrawList, dpi: DpiScale, clip: Option<Rect>) -> Result<()>
    {
        self.adopt_text_font();
        // 1) 提前校验：列表本身不成立就不碰设备。
        list.validate().map_err(|error| Error::new(E_FAIL, format!("绘制列表栈未配对：{error:?}")))?;
        let scale = dpi.scale();
        unsafe {
            target.SetDpi(96.0 * scale, 96.0 * scale);
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
        }

        // 2) 必要时压入更新区域裁剪。
        let mut clip_open = false;
        if let Some(rect) = clip
        {
            let d2d = to_d2d(rect);
            unsafe { target.PushAxisAlignedClip(&d2d, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
            clip_open = true;
        }

        // 3) 绘制；失败时仍然要执行第 4 步的收尾。
        let outcome = self.draw(target, list);

        // 4) 统一收尾：图层与裁剪按后进先出弹出，画刷缓存清空。
        while let Some(entry) = self.layers.pop()
        {
            unsafe { if entry.is_some() { target.PopLayer() } else { target.PopAxisAlignedClip() } };
        }
        if clip_open
        {
            unsafe { target.PopAxisAlignedClip() };
        }
        self.brushes.clear();
        outcome
    }

    /// 逐条绘制；错误直接向上抛，收尾由 [`Painter::paint`] 统一负责。
    fn draw(&mut self, target: &ID2D1RenderTarget, list: &DrawList) -> Result<()>
    {
        // 多边形几何必须创建自与 render target 相同的 D2D 工厂，否则 EndDraw 报 0x88990012。
        let factory = unsafe { target.GetFactory()? };
        for command in list.commands()
        {
            match command
            {
                DrawCommand::FillRoundRect { rect, radius, color } =>
                {
                    let brush = self.brush(target, *color)?;
                    let rounded = rounded(rect, *radius);
                    unsafe { target.FillRoundedRectangle(&rounded, &brush) };
                }
                DrawCommand::FillLinearGradient { rect, radius, from, to, angle } =>
                {
                    if rect.width <= 0. || rect.height <= 0.
                    {
                        continue;
                    }
                    let radians = (angle.rem_euclid(360.) as f64).to_radians();
                    let (sin, cos) = (radians.sin() as f32, radians.cos() as f32);
                    let mut start = D2D1_ELLIPSE::default().point;
                    let mut end = D2D1_ELLIPSE::default().point;
                    let cx = rect.x + rect.width / 2.;
                    let cy = rect.y + rect.height / 2.;
                    start.X = cx - rect.width / 2. * cos;
                    start.Y = cy - rect.height / 2. * sin;
                    end.X = cx + rect.width / 2. * cos;
                    end.Y = cy + rect.height / 2. * sin;
                    let from = from.to_unit();
                    let to = to.to_unit();
                    let stops = [D2D1_GRADIENT_STOP { position: 0., color: D2D1_COLOR_F { r: from[0], g: from[1], b: from[2], a: from[3] } }, D2D1_GRADIENT_STOP { position: 1., color: D2D1_COLOR_F { r: to[0], g: to[1], b: to[2], a: to[3] } }];
                    let collection = unsafe { target.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)? };
                    let brush = unsafe { target.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: start, endPoint: end }, None, &collection)? };
                    let rounded = rounded(rect, *radius);
                    unsafe { target.FillRoundedRectangle(&rounded, &brush) };
                }
                DrawCommand::FillPolygon { points, color } =>
                {
                    if points.len() < 3
                    {
                        continue;
                    }
                    let poly = polygon(&factory, points)?;
                    let brush = self.brush(target, *color)?;
                    unsafe { target.FillGeometry(&poly, &brush, None) };
                }
                DrawCommand::FillPolygonGradient { points, from, to, angle } =>
                {
                    if points.len() < 3
                    {
                        continue;
                    }
                    let radians = (angle.rem_euclid(360.) as f64).to_radians();
                    let (sin, cos) = (radians.sin() as f32, radians.cos() as f32);
                    let (min_x, max_x, min_y, max_y) = bounds(points);
                    let mut start = D2D1_ELLIPSE::default().point;
                    let mut end = D2D1_ELLIPSE::default().point;
                    let cx = (min_x + max_x) / 2.;
                    let cy = (min_y + max_y) / 2.;
                    start.X = cx - (max_x - min_x) / 2. * cos;
                    start.Y = cy - (max_y - min_y) / 2. * sin;
                    end.X = cx + (max_x - min_x) / 2. * cos;
                    end.Y = cy + (max_y - min_y) / 2. * sin;
                    let from = from.to_unit();
                    let to = to.to_unit();
                    let stops = [D2D1_GRADIENT_STOP { position: 0., color: D2D1_COLOR_F { r: from[0], g: from[1], b: from[2], a: from[3] } }, D2D1_GRADIENT_STOP { position: 1., color: D2D1_COLOR_F { r: to[0], g: to[1], b: to[2], a: to[3] } }];
                    let collection = unsafe { target.CreateGradientStopCollection(&stops, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP)? };
                    let brush = unsafe { target.CreateLinearGradientBrush(&D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: start, endPoint: end }, None, &collection)? };
                    let poly = polygon(&factory, points)?;
                    unsafe { target.FillGeometry(&poly, &brush, None) };
                }
                DrawCommand::StrokePolygon { points, width, color } =>
                {
                    if points.len() < 3
                    {
                        continue;
                    }
                    let poly = polygon(&factory, points)?;
                    let brush = self.brush(target, *color)?;
                    unsafe { target.DrawGeometry(&poly, &brush, *width, None) };
                }
                DrawCommand::StrokeRoundRect { rect, radius, width, color } =>
                {
                    let brush = self.brush(target, *color)?;
                    let rounded = rounded(rect, *radius);
                    unsafe { target.DrawRoundedRectangle(&rounded, &brush, (*width).max(0.0), None) };
                }
                DrawCommand::Caption { rect, text, size, weight, color, align } =>
                {
                    if rect.width <= 0. || rect.height <= 0.
                    {
                        continue;
                    }
                    let format = self.format_mode(*size, *weight, *align, true, false)?;
                    let brush = self.brush(target, *color)?;
                    let utf16: Vec<_> = text.encode_utf16().collect();
                    unsafe {
                        #[cfg(test)]
                        { self.layout_requests += 1; }
                        target.DrawText(&utf16, &format, &to_d2d(*rect), &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
                    }
                }
                DrawCommand::CenteredCaption { rect, text, size, weight, color, align } =>
                {
                    if rect.width <= 0. || rect.height <= 0.
                    {
                        continue;
                    }
                    // 段落居中只能对齐字体行盒；Arial 等拉丁字族回退到中文字形时，真实墨迹仍会偏低。
                    // 用同一 DirectWrite 排版读出的 overhang（字形墨迹相对布局框的真实外扩量）求墨迹中心，
                    // 再把布局原点竖直平移到整格中心；水平对齐、换行/省略号与缓存格式沿用顶对齐 Caption。
                    let format = self.format_mode(*size, *weight, *align, true, true)?;
                    let brush = self.brush(target, *color)?;
                    let utf16: Vec<_> = text.encode_utf16().collect();
                    let extent = (rect.width, (*size).max(rect.height) * 4.);
                    let layout = unsafe { self.write.CreateTextLayout(&utf16, &format, extent.0, extent.1)? };
                    let overhang = unsafe { layout.GetOverhangMetrics()? };
                    let ink_center = (extent.1 + overhang.bottom - overhang.top) / 2.;
                    let origin_y = rect.y + rect.height / 2. - ink_center;
                    unsafe {
                        #[cfg(test)]
                        { self.layout_requests += 1; }
                        let mut origin = D2D1_ELLIPSE::default().point;
                        origin.X = rect.x;
                        origin.Y = origin_y;
                        target.DrawTextLayout(origin, &layout, &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP);
                    }
                }
                DrawCommand::TabularCaption { rect, text, size, weight, color, align } =>
                {
                    if text.is_empty() || rect.width <= 0.0 || rect.height <= 0.0
                    {
                        continue;
                    }
                    let (layout, _) = self.cached_layout(text, *size, *weight, *align, rect.width, rect.height, u16::MAX, true)?;
                    let brush = self.brush(target, *color)?;
                    // 借用现有 Windows Vector2 类型（D2D1_ELLIPSE.point），不引入新依赖。
                    let mut origin = D2D1_ELLIPSE::default().point;
                    origin.X = rect.x;
                    origin.Y = rect.y;
                    unsafe { target.DrawTextLayout(origin, &layout, &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP) };
                }
                DrawCommand::Text { rect, text, size, weight, color, align, max_lines } =>
                {
                    if text.is_empty() || rect.width <= 0.0 || rect.height <= 0.0
                    {
                        continue;
                    }
                    let (_layout, height) = self.cached_layout(text, *size, *weight, *align, rect.width, rect.height, *max_lines, false)?;
                    let format = self.format(*size, *weight, *align)?;
                    let utf16: Vec<u16> = text.encode_utf16().collect();
                    let brush = self.brush(target, *color)?;
                    let clip = to_d2d(Rect::new(rect.x, rect.y, rect.width, height));
                    unsafe {
                        target.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_ALIASED);
                        #[cfg(test)]
                        { self.layout_requests += 1; }
                        target.DrawText(&utf16, &format, &to_d2d(*rect), &brush, D2D1_DRAW_TEXT_OPTIONS_CLIP, DWRITE_MEASURING_MODE_NATURAL);
                        target.PopAxisAlignedClip();
                    }
                }
                DrawCommand::PushClip { rect } =>
                {
                    let clip = to_d2d(*rect);
                    unsafe { target.PushAxisAlignedClip(&clip, D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
                    self.layers.push(None);
                }
                DrawCommand::PopClip =>
                {
                    unsafe { target.PopAxisAlignedClip() };
                    self.layers.pop();
                }
                DrawCommand::PushOpacity { opacity } =>
                {
                    let layer = unsafe { target.CreateLayer(None)? };
                    let parameters = D2D1_LAYER_PARAMETERS { contentBounds: infinite_bounds(), opacity: opacity.clamp(0.0, 1.0), ..Default::default() };
                    unsafe { target.PushLayer(&parameters, &layer) };
                    self.layers.push(Some(layer));
                }
                DrawCommand::PopOpacity =>
                {
                    unsafe { target.PopLayer() };
                    self.layers.pop();
                }
                DrawCommand::Image { rect, image } =>
                {
                    if rect.width <= 0.0 || rect.height <= 0.0
                    {
                        continue;
                    }
                    let bitmap = self.bitmap(target, image)?;
                    let destination = to_d2d(*rect);
                    unsafe { target.DrawBitmap(&bitmap, Some(&destination), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None) };
                }
                // 位图的一块：源矩形（位图像素）交给 DrawBitmap，同一份位图与缓存，九宫格靠它拉伸。
                DrawCommand::ImageSlice { rect, image, source } =>
                {
                    if rect.width <= 0.0 || rect.height <= 0.0 || source.width <= 0.0 || source.height <= 0.0
                    {
                        continue;
                    }
                    let bitmap = self.bitmap(target, image)?;
                    let destination = to_d2d(*rect);
                    let source = to_d2d(*source);
                    unsafe { target.DrawBitmap(&bitmap, Some(&destination), 1.0, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, Some(&source)) };
                }
            }
        }
        Ok(())
    }

    /// 取（或创建）颜色画刷。
    fn brush(&mut self, target: &ID2D1RenderTarget, color: Color) -> Result<ID2D1SolidColorBrush>
    {
        if let Some(brush) = self.brushes.get(&color.0)
        {
            return Ok(brush.clone());
        }
        let [red, green, blue, alpha] = color.to_unit();
        let brush = unsafe { target.CreateSolidColorBrush(&D2D1_COLOR_F { r: red, g: green, b: blue, a: alpha }, None)? };
        self.brushes.insert(color.0, brush.clone());
        Ok(brush)
    }

    /// 取（或创建）图像位图：按图像身份缓存，像素只上传一次。
    ///
    /// 缓存有上界（超出整体清空，与文本格式同一策略）；像素长度与宽高不符时拒绝，不上传坏数据。
    fn bitmap(&mut self, target: &ID2D1RenderTarget, image: &super::draw::ImageRef) -> Result<ID2D1Bitmap>
    {
        let identity = image.identity();
        self.bitmap_use = self.bitmap_use.wrapping_add(1);
        if let Some((_, bitmap, _, last)) = self.bitmaps.get_mut(&identity)
        {
            *last = self.bitmap_use;
            return Ok(bitmap.clone());
        }
        let expected = image.width() as usize * image.height() as usize * 4;
        if image.width() == 0 || image.height() == 0 || image.pixels().len() != expected
        {
            return Err(Error::new(E_FAIL, format!("图像像素与尺寸不符：{}x{} / {} 字节", image.width(), image.height(), image.pixels().len())));
        }
        let properties = D2D1_BITMAP_PROPERTIES { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: 96.0, dpiY: 96.0 };
        let size = D2D_SIZE_U { width: image.width(), height: image.height() };
        let bitmap = unsafe { target.CreateBitmap(size, Some(image.pixels().as_ptr().cast()), image.width() * 4, &properties) }?;
        // 大封面/预览按像素字节限额，不能与小图标共用单纯的条数上限。
        const BUDGET: usize = 32 * 1024 * 1024;
        self.bitmaps.retain(|_, (owner, _, _, _)| owner.strong_count() != 0);
        if expected <= BUDGET {
            let mut used=self.bitmaps.values().map(|v|v.2).sum::<usize>();
            while self.bitmaps.len() >= MAX_BITMAPS || used > BUDGET - expected {
                let Some(key)=self.bitmaps.iter().min_by_key(|(_,v)|v.3).map(|(key,_)|*key) else { break; };
                if let Some((_,_,bytes,_)) = self.bitmaps.remove(&key) { used -= bytes; }
            }
            self.bitmaps.insert(identity, (image.weak(), bitmap.clone(), expected, self.bitmap_use));
        }
        Ok(bitmap)
    }

    /// 取（或创建）文本格式：键与创建值都用四舍五入到 0.1 DIP 的字号。
    /// 排版缓存：同一段文本在同一字号/字重/对齐/盒宽高/行数下只做一次 DWrite 排版。
    /// 文本、换行与行数上限任一变化都会换 key；条数超过上界时整体清空（简单 LRU）。
    fn cached_layout(&mut self, text: &str, size: f32, weight: u16, align: TextAlign, width: f32, height: f32, max_lines: u16, tabular: bool) -> Result<(IDWriteTextLayout, f32)>
    {
        use std::hash::{Hash, Hasher};
        self.adopt_text_font();
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.font_generation.raw().hash(&mut hasher);
        TEXT_LANGUAGE.hash(&mut hasher);
        text.hash(&mut hasher);
        size.to_bits().hash(&mut hasher);
        weight.hash(&mut hasher);
        (align as u8).hash(&mut hasher);
        width.to_bits().hash(&mut hasher);
        height.to_bits().hash(&mut hasher);
        max_lines.hash(&mut hasher);
        tabular.hash(&mut hasher);
        let key = hasher.finish();
        if let Some((layout, visible)) = self.layouts.get(&key)
        {
            return Ok((layout.clone(), *visible));
        }
        let format = if tabular { self.format_mode(size, weight, align, true, false)? } else { self.format(size, weight, align)? };
        let utf16: Vec<u16> = text.encode_utf16().collect();
        let write = self.write.clone();
        #[cfg(test)]
        { self.layout_requests += 1; }
        let layout = unsafe { write.CreateTextLayout(&utf16, &format, width, height)? };
        if tabular
            && let Ok(layout1) = layout.cast::<IDWriteTextLayout1>()
        {
            let typography = self.tabular_typography()?;
            unsafe {
                let _ = layout1.SetTypography(&typography, DWRITE_TEXT_RANGE { startPosition: 0, length: u32::MAX });
            }
        }
        let visible = visible_height(&layout, height, max_lines)?;
        if self.layouts.len() >= 1024
        {
            self.layouts.clear();
        }
        self.layouts.insert(key, (layout.clone(), visible));
        Ok((layout, visible))
    }

    fn format(&mut self, size: f32, weight: u16, align: TextAlign) -> Result<IDWriteTextFormat> { self.format_mode(size, weight, align, false, false) }
    fn format_mode(&mut self, size: f32, weight: u16, align: TextAlign, caption: bool, centered: bool) -> Result<IDWriteTextFormat>
    {
        self.adopt_text_font();
        let size = round_tenth(size);
        let alignment = match align
        {
            TextAlign::Start => 0u8,
            TextAlign::Center => 1,
            TextAlign::End => 2,
        };
        let key = (self.font_generation, TEXT_LANGUAGE, weight, (size * 10.0).round() as u32, alignment | (u8::from(caption) << 2) | (u8::from(centered) << 3));
        if let Some(format) = self.formats.get(&key)
        {
            return Ok(format.clone());
        }
        if self.formats.len() >= MAX_FORMATS
        {
            self.formats.clear();
        }
        let format = unsafe { self.write.CreateTextFormat(&HSTRING::from(self.family.as_str()), self.private_font.as_ref().map(|f| &f.collection), DWRITE_FONT_WEIGHT(weight as i32), DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_STRETCH_NORMAL, size, w!("zh-CN"))? };
        if let Some(font)=&self.private_font { font.apply_fallback(&format)?; }
        unsafe {
            if caption
            {
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP)?;
                let sign = self.write.CreateEllipsisTrimmingSign(&format)?;
                format.SetTrimming(&DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, ..Default::default() }, &sign)?;
            }
            else
            {
                format.SetWordWrapping(DWRITE_WORD_WRAPPING_WRAP)?;
            }
            format.SetTextAlignment(match align
            {
                TextAlign::Start => DWRITE_TEXT_ALIGNMENT_LEADING,
                TextAlign::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                TextAlign::End => DWRITE_TEXT_ALIGNMENT_TRAILING,
            })?;
            if centered
            {
                format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER)?;
            }
        }
        self.formats.insert(key, format.clone());
        Ok(format)
    }
}

/// 按同一份布局的真实行高裁剪；不限行时只用调用方的高度，不估算字体高度。
fn visible_height(layout: &IDWriteTextLayout, height: f32, limit: u16) -> Result<f32>
{
    if limit == 0
    {
        return Ok(height);
    }
    let mut metrics = DWRITE_TEXT_METRICS::default();
    unsafe {
        layout.GetMetrics(&mut metrics)?;
    }
    if metrics.lineCount <= u32::from(limit)
    {
        return Ok(height);
    }
    let mut lines = vec![DWRITE_LINE_METRICS::default(); metrics.lineCount as usize];
    let mut count = 0;
    unsafe {
        layout.GetLineMetrics(Some(&mut lines), &mut count)?;
    }
    Ok(height.min(lines.iter().take(limit as usize).map(|line| line.height).sum()))
}
/// 字号四舍五入到 0.1 DIP：缓存键与创建值必须一致，否则 12.01 与 12.04 会共用首个格式。
pub fn round_tenth(size: f32) -> f32 { (size * 10.0).round() / 10.0 }

/// DIP 矩形 → Direct2D 矩形。
/// 点序列的包围盒（渐变端点用）。
fn bounds(points: &[(f32, f32)]) -> (f32, f32, f32, f32)
{
    let mut min_x = f32::MAX;
    let mut max_x = f32::MIN;
    let mut min_y = f32::MAX;
    let mut max_y = f32::MIN;
    for (x, y) in points
    {
        min_x = min_x.min(*x);
        max_x = max_x.max(*x);
        min_y = min_y.min(*y);
        max_y = max_y.max(*y);
    }
    (min_x, max_x, min_y, max_y)
}

/// 由点序列建一条闭合多边形几何。
fn polygon(factory: &ID2D1Factory, points: &[(f32, f32)]) -> Result<ID2D1PathGeometry>
{
    let geometry = unsafe { factory.CreatePathGeometry()? };
    let sink = unsafe { geometry.Open()? };
    let mut first = D2D1_ELLIPSE::default().point;
    first.X = points[0].0;
    first.Y = points[0].1;
    unsafe {
        sink.BeginFigure(first, D2D1_FIGURE_BEGIN_FILLED);
        for point in &points[1..]
        {
            let mut next = D2D1_ELLIPSE::default().point;
            next.X = point.0;
            next.Y = point.1;
            sink.AddLine(next);
        }
        sink.EndFigure(D2D1_FIGURE_END_CLOSED);
        sink.Close()?;
    };
    Ok(geometry)
}

fn to_d2d(rect: Rect) -> D2D_RECT_F { D2D_RECT_F { left: rect.x, top: rect.y, right: rect.right(), bottom: rect.bottom() } }

/// 圆角矩形；半径先夹到半宽半高内，避免 Direct2D 拒绝非法半径。
fn rounded(rect: &Rect, radius: f32) -> D2D1_ROUNDED_RECT
{
    let limit = radius.max(0.0).min(rect.width.abs() / 2.0).min(rect.height.abs() / 2.0);
    D2D1_ROUNDED_RECT { rect: to_d2d(*rect), radiusX: limit, radiusY: limit }
}

/// 图层内容边界：不裁剪。
fn infinite_bounds() -> D2D_RECT_F { D2D_RECT_F { left: f32::NEG_INFINITY * 0.5, top: f32::NEG_INFINITY * 0.5, right: f32::INFINITY * 0.5, bottom: f32::INFINITY * 0.5 } }

/// 系统字体集合里是否有这个字族（大小写不敏感由 DWrite 处理）。
fn family_exists(write: &IDWriteFactory, family: &str) -> bool
{
    let mut collection = None;
    if unsafe { write.GetSystemFontCollection(&mut collection, false) }.is_err()
    {
        return false;
    }
    let Some(collection) = collection
    else
    {
        return false;
    };
    let mut index = 0u32;
    let mut exists = windows::core::BOOL(0);
    unsafe { collection.FindFamilyName(&HSTRING::from(family), &mut index, &mut exists) }.is_ok() && exists.as_bool()
}

/// 在系统字体集合里挑一个能显示中文的界面字体。
/// 无偏好字体时的回退链：先中文界面字体，最后才是拉丁界面字体。
/// 布局测量与绘制必须共用这一份顺序，否则「按窄字体量宽、按宽字体绘制」会让末尾字符被裁。
pub(crate) use crate::backend::platform::windows::theme_font::UI_FAMILIES;

fn resolve_ui_family(write: &IDWriteFactory) -> Result<String>
{
    let mut collection = None;
    unsafe { write.GetSystemFontCollection(&mut collection, false)? };
    let collection = collection.ok_or_else(|| Error::new(E_FAIL, "取不到系统字体集合"))?;
    for candidate in UI_FAMILIES
    {
        let mut index = 0u32;
        let mut exists = windows::core::BOOL(0);
        unsafe { collection.FindFamilyName(&HSTRING::from(candidate), &mut index, &mut exists)? };
        if exists.as_bool()
        {
            return Ok(candidate.to_string());
        }
    }
    Ok("Segoe UI".to_string())
}

#[cfg(test)]
mod text_tests
{
    use super::*;
    #[test]
    fn directwrite_clips_at_real_line_boundary_and_bounds_formats() -> Result<()>
    {
        let _apt = super::super::host::ComApartment::enter()?;
        let mut painter = Painter::new()?;
        let format = painter.format(12.04, 400, TextAlign::Start)?;
        assert_eq!(unsafe { format.GetFontSize() }, 12.0);
        let text: Vec<_> = "甲\n乙\n丙".encode_utf16().collect();
        let layout = unsafe { painter.write.CreateTextLayout(&text, &format, 96.0, 160.0)? };
        let one = visible_height(&layout, 160.0, 1)?;
        let two = visible_height(&layout, 160.0, 2)?;
        assert!(one > 0.0 && one < two && two < 160.0);
        assert_eq!(visible_height(&layout, 4.0, 1)?, 4.0);
        for size in 10..80
        {
            painter.format(size as f32, 400, TextAlign::Start)?;
            assert!(painter.cached_formats() <= MAX_FORMATS);
        }
        Ok(())
    }
    #[test]
    fn large_bitmap_churn_releases_stale_surfaces_and_caps_bytes() -> Result<()> {
        use crate::native_ui::render::{draw::ImageRef,host::{ComApartment,Devices}};
        use crate::backend::platform::windows::shell_image::ShellImage;
        let _apt=ComApartment::enter()?; let d=Devices::new()?; let mut p=Painter::new()?;
        let image=||ImageRef::new(std::sync::Arc::new(ShellImage{width:512,height:512,bgra:vec![127;512*512*4],data_url:String::new()}));
        let mut held=Vec::new(); let mut peak=0;
        for _ in 0..40 { let img=image(); p.bitmap(&d.context,&img)?; held.push(img); let used:usize=p.bitmaps.values().map(|v|v.2).sum(); peak=peak.max(used); assert!(used<=32*1024*1024); }
        drop(held); let last=image(); p.bitmap(&d.context,&last)?; assert_eq!(p.bitmaps.len(),1);
        eprintln!("40 个 1 MiB 封面：缓存像素峰值={} MiB，原图释放后下一次插入剩 1 MiB（不含驱动开销）",peak/1024/1024); Ok(())
    }
    /// 偏好字体优先于系统默认；清掉偏好后回到解析结果。
    #[test]
    fn preferred_font_family_wins_over_system_default() -> Result<()>
    {
        let _apt = super::super::host::ComApartment::enter()?;
        set_preferred_family("SimSun");
        assert_eq!(Painter::new()?.family(), "SimSun", "偏好字体应直接用作界面字体");
        set_preferred_family("");
        assert!(!Painter::new()?.family().is_empty(), "清掉偏好后应回落到系统字体解析");
        // 主题自带字体（woff2）装不进 DWrite：偏好指向未知字族时必须退回系统字体，而不是硬用未知名字。
        let fallback = Painter::with_family(Some("绝不存在字族"))?;
        assert_ne!(fallback.family(), "绝不存在字族");
        assert!(!fallback.family().is_empty());
        Ok(())
    }

    /// 字号统一舍入到 0.1 DIP，缓存键与创建值因此不会各自漂移。
    #[test]
    fn font_size_rounds_to_one_tenth()
    {
        assert_eq!(round_tenth(12.01), 12.0);
        assert_eq!(round_tenth(12.04), 12.0);
        assert_eq!(round_tenth(12.06), 12.1);
        assert_eq!(round_tenth(13.0), 13.0);
        assert_eq!(round_tenth(0.04), 0.0);
    }

    /// 同一矩形、字号与文本只改纵向排版模式：真实 DirectWrite 墨迹在居中模式必须围绕整格中心。
    /// 这同时覆盖缓存键（旧顶对齐与居中不能共用格式）、长文省略后的居中与小字号。
    #[test]
    fn directwrite_centered_caption_uses_real_ink_center_not_estimated_line_height() -> Result<()>
    {
        let rect = Rect::new(20.0, 28.0, 220.0, 84.0);
        let ink_center = |centered: bool, size: f32, align: TextAlign, text: &str| -> Result<(f32, f32)> {
            let mut list = DrawList::new();
            if centered
            {
                list.push(DrawCommand::CenteredCaption { rect, text: text.into(), size, weight: 400, color: Color(0xffffffff), align });
            }
            else
            {
                list.push(DrawCommand::Caption { rect, text: text.into(), size, weight: 400, color: Color(0xffffffff), align });
            }
            let (width, height, pixels) = crate::native_ui::render::geometry_dump::ui_fixture::fixture_raster::render_rgba(&list, DpiScale::new(96), 260.0, 140.0, true).map_err(|error| Error::new(E_FAIL, error))?;
            let (mut left, mut top, mut right, mut bottom) = (u32::MAX, u32::MAX, 0u32, 0u32);
            for y in 0..height
            {
                for x in 0..width
                {
                    if pixels[((y * width + x) * 4 + 3) as usize] > 24
                    {
                        left = left.min(x);
                        top = top.min(y);
                        right = right.max(x);
                        bottom = bottom.max(y);
                    }
                }
            }
            assert!(right > left && bottom > top, "真实文字必须有可见墨迹（居中={centered} 字号={size}）");
            Ok(((left + right) as f32 / 2.0, (top + bottom) as f32 / 2.0))
        };
        let target = (rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
        for (size, align, text) in [(13.0, TextAlign::Center, "10:52"), (18.0, TextAlign::Start, "正在播放音乐标题"), (22.0, TextAlign::Center, "99+"), (22.0, TextAlign::Center, "这是一条明显超过整格可用宽度、需要由 DirectWrite 省略号裁剪的通知正文")]
        {
            let old = ink_center(false, size, align, text)?;
            let new = ink_center(true, size, align, text)?;
            assert!((new.1 - target.1).abs() <= 2.5, "居中文字墨迹中心应贴合整格中心 {target:?}，字号 {size} 实际 {new:?}");
            assert!(old.1 < target.1 - 12.0, "旧顶对齐只用于对照，不能偷偷换成居中：字号 {size} 旧墨迹 {old:?}");
            assert!((new.0 - old.0).abs() <= 1.0, "纵向居中不能水平挪动文字：旧 {old:?} 新 {new:?}");
        }
        Ok(())
    }

    /// 实际偏好字族 Arial 显示中文回退字形时，28 DIP 胶囊行格仍须按可见墨迹居中；
    /// 只对齐字体行盒会让字形在真实 surface 里偏低数像素，小格子比大矩形更容易暴露。
    #[test]
    fn centered_caption_uses_fallback_ink_center_inside_real_capsule_row() -> Result<()>
    {
        use crate::native_ui::render::host::{ComApartment, Devices};
        let _apt = ComApartment::enter()?;
        let devices = Devices::with_driver(windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP)?;
        let mut painter = Painter::with_family(Some("Arial"))?;
        assert!(painter.family().starts_with("Arial"), "选中真实 Arial 字族以覆盖中文回退：{}", painter.family());
        let rect = Rect::new(36.0, 20.0, 180.0, 28.0);
        for (size, text, align) in [(13.0, "为何不放 既是过往云烟", TextAlign::Start), (13.0, "10:52", TextAlign::Center), (13.0, "99+", TextAlign::Center)]
        {
            let mut list = DrawList::new();
            list.push(DrawCommand::CenteredCaption { rect, text: text.into(), size, weight: 400, color: Color(0xffffffff), align });
            let pixels = painter.read_bgra(&devices, &list, DpiScale::new(96), 240, 68)?;
            let (mut top, mut bottom) = (u32::MAX, 0u32);
            for y in 0..68
            {
                for x in 0..240
                {
                    if pixels[((y * 240 + x) * 4 + 3) as usize] > 24
                    {
                        top = top.min(y);
                        bottom = bottom.max(y);
                    }
                }
            }
            let target = rect.y + rect.height / 2.;
            let actual = (top + bottom) as f32 / 2.;
            assert!(bottom > top && (actual - target).abs() <= 2.0, "Arial+中文回退/实际胶囊行格文字墨迹未居中：{text:?} top={top} bottom={bottom} 中心={actual} 目标={target}");
        }
        Ok(())
    }
}

#[cfg(test)]
mod family_tests
{
    use super::*;

    #[test]
    #[ignore = "需显式提供本地主题字体文件"]
    fn theme_font_alias_shares_metrics_and_invalidates_same_name_revision() -> Result<()> {
        let _apartment=crate::native_ui::render::host::ComApartment::enter()?;
        let bytes:std::sync::Arc<[u8]>=std::fs::read(std::env::var_os("DESKTOP_TOOLS_FONT_FIXTURE").unwrap()).unwrap().into();
        let mut painter=Painter::with_family(None)?;
        assert!(painter.set_font_source("测试主题别名",Some(bytes.clone()))?);
        let text="宋律 abc 文字";
        assert!((painter.measure_caption_width(text,16.,400)? - super::super::text_metrics::caption_width(text,16.,400)).abs()<0.01);
        let fmt=painter.format(16.,400,TextAlign::Start)?;
        assert_eq!(unsafe{fmt.GetFontCollection()?},painter.private_font.as_ref().unwrap().collection);
        assert!(unsafe{fmt.cast::<IDWriteTextFormat1>()?.GetFontFallback()}.is_ok());
        assert!(!painter.set_font_source("测试主题别名",Some(bytes.clone()))?);
        assert!(painter.set_font_source("测试主题别名",Some(std::sync::Arc::from(bytes.as_ref())))?);
        assert!(painter.formats.is_empty() && painter.layouts.is_empty());
        assert!(painter.set_family("")? && painter.private_font.is_none()); Ok(())
    }

    /// 切换字体族：同族不重设，未知族退回系统字体而不是硬用未知名字。
    #[test]
    fn set_family_switches_and_falls_back() -> Result<()>
    {
        let _apartment = crate::native_ui::render::host::ComApartment::enter()?;
        let mut painter = Painter::with_family(Some("SimSun"))?;
        assert!(!painter.set_family("SimSun")?, "同族不应重设");
        assert!(painter.set_family("绝不存在字族")?, "未知族应退回系统字体");
        assert_ne!(painter.family(), "绝不存在字族");
        Ok(())
    }
}

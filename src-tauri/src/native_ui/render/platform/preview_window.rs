//! 原生悬停预览窗（#19）：Markdown 块与图片首帧的浮层呈现。
//!
//! 形态：独立置顶透明窗口（`WS_POPUP` + `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP`），
//! 不激活宿主、不抢焦点；内容盒最大 `520 × 420 DIP`（视觉规范的图片浮层尺寸），定位默认贴指针右下 `16 DIP`，
//! 越界先翻到另一侧再钳回工作区。
//!
//! 降级（ADR-0057）：可用滚轮阅读、不可选择复制、链接不可点；GIF/APNG/动态 WebP 先显示首帧，再由有界后台流逐帧替换。
//! 诊断：`--native-surface-preview`（Markdown）与 `--native-surface-preview-image`（图片）。

use std::sync::Arc;
use std::time::Instant;

use crate::contracts::settings::ApplicationPreferences;

use super::draw::{Color, DrawCommand, DrawList, Rect, TextAlign, dirty_regions, fit_center};
use super::geometry::{DpiScale, HostGeometry, PixelRect};
use super::host::{ComApartment, Devices, SurfaceHost};
use super::painter::Painter;
use super::preview::{PreviewFrame, decode_preview_sized};
use super::preview_animation::{AnimationFrame, AnimationStream};
use super::preview_hover::HoverPreview;
use super::preview_markdown::{PreviewBlock, blocks};
use windows::{
    Win32::{
        Foundation::{E_FAIL, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM},
        System::LibraryLoader::GetModuleHandleW,
        UI::{HiDpi::*, WindowsAndMessaging::{GetForegroundWindow, GetWindowLongPtrW, IsWindow, IsWindowVisible, GWL_EXSTYLE, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TRANSPARENT, *}},
    },
    core::{Error, Result, w},
};

/// 预览内容盒最大宽度（视觉规范：图片浮层的 `520 × 420 DIP`）。
pub(super) const MAX_WIDTH: f32 = 520.;
/// 预览内容盒最大高度。
pub(super) const MAX_HEIGHT: f32 = 420.;
/// 卡片与指针的距离。
pub(super) const GAP: f32 = 16.;
/// 内容内边距（视觉规范：同类浮层取 16）。
const PADDING: f32 = 16.;

/// 预览里的一段文字或装饰线。
pub(super) enum PreviewItem
{
    Text { rect: Rect, text: String, size: f32, weight: u16, tone: PreviewTone, align: TextAlign },
    Rule { rect: Rect },
    /// 加载态的三点：居中排布，`active` 是当前亮起的那个，减少动效时固定第一点。
    Dots { rect: Rect, active: usize },
}

/// 文字颜色档位；绘制时映射到围栏令牌。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum PreviewTone
{
    Text,
    Muted,
    Title,
    Code,
}

/// 预览内容来源；正式接入时由悬停命中的条目提供。
pub(super) enum PreviewContent
{
    Markdown(String),
    Image(std::path::PathBuf),
}

/// 浮层位置：贴指针右下；右侧/下方越界先翻到另一侧，再钳回工作区；尺寸超出按工作区收窄。
pub(super) fn card_rect(work: Rect, pointer: (f32, f32), width: f32, height: f32) -> Rect
{
    let width = width.min(work.width).max(0.);
    let height = height.min(work.height).max(0.);
    let mut x = pointer.0 + GAP;
    if x + width > work.right()
    {
        x = pointer.0 - GAP - width;
    }
    let mut y = pointer.1 + GAP;
    if y + height > work.bottom()
    {
        y = pointer.1 - GAP - height;
    }
    let x = x.clamp(work.x, (work.right() - width).max(work.x));
    let y = y.clamp(work.y, (work.bottom() - height).max(work.y));
    Rect::new(x, y, width, height)
}

/// 把 Markdown 块排成可绘制项：块间距固定，行高由调用方给的测量函数决定，滚动只改变视口。
/// 测量作参数而不是直接读绘制器：排版可在单测里用假测量验证，绘制器只在窗口里承担真实测量。
/// 标题/正文/代码字号按参数快照取值，行高与窗口大小随排版结果。
pub(super) fn layout_markdown_with(blocks: &[PreviewBlock], width: f32, measure: &mut dyn FnMut(&str, f32, u16, f32) -> f32, params: &crate::native_ui::render::ui_params::UiParams) -> Vec<PreviewItem>
{
    let text_size = params.len("preview.text.fontSize", 13., 8., 32.);
    let code_size = params.len("preview.code.fontSize", 12., 8., 32.);
    let title_size = params.len("preview.title.fontSize", 18., 10., 40.);
    let inner_width = (width - PADDING * 2.).max(1.);
    let mut items = Vec::new();
    let mut y = PADDING; // 相对内容盒。
    for block in blocks
    {
        let (text, size, weight, tone, before, after) = match block
        {
            PreviewBlock::Heading { level, text } =>
            {
                let size = match level
                {
                    1 => title_size,
                    2 => (title_size - 2.).max(10.),
                    _ => (title_size - 4.).max(10.),
                };
                (text.clone(), size, 600, PreviewTone::Title, if *level == 1 { 0. } else { 6. }, 8.)
            }
            PreviewBlock::Paragraph { text } => (text.clone(), text_size, 400, PreviewTone::Text, 0., 8.),
            PreviewBlock::ListItem { marker, text } => (format!("{marker}{text}"), text_size, 400, PreviewTone::Text, 0., 4.),
            PreviewBlock::Code { text } => (text.clone(), code_size, 400, PreviewTone::Code, 0., 8.),
            PreviewBlock::Quote { text } => (text.clone(), code_size, 400, PreviewTone::Muted, 0., 8.),
            PreviewBlock::Image { alt } => (format!("［图片］{alt}"), code_size, 400, PreviewTone::Muted, 0., 8.),
            PreviewBlock::Rule =>
            {
                items.push(PreviewItem::Rule { rect: Rect::new(PADDING, y + 4., inner_width, 1.) });
                y += 9.;
                continue;
            }
        };
        y += before;
        let height = measure(&text, size, weight, inner_width);
        items.push(PreviewItem::Text { rect: Rect::new(PADDING, y, inner_width, height), text, size, weight, tone, align: TextAlign::Start });
        y += height + after;
    }
    items
}

/// 已解码并排好版的预览卡。
pub(super) struct Card
{
    width: f32,
    height: f32,
    markdown: Option<Vec<PreviewItem>>,
    image: Option<Arc<crate::backend::platform::windows::shell_image::ShellImage>>,
}

impl Card {
    fn scroll_limit(&self) -> f32 {
        let bottom = self.markdown.as_ref().and_then(|items| items.last()).map_or(0., |item| match item { PreviewItem::Text {rect,..} | PreviewItem::Rule {rect} | PreviewItem::Dots {rect,..} => rect.bottom() });
        (bottom + PADDING - self.height).max(0.)
    }
}

/// 预览外框与图区尺寸：**都受当前工作区限制**，并用同一个缩放换算成物理像素。
///
/// 小工作区（例如 320×200 DIP）不能按满 `520×420` 去解码：外框、内容盒、解码目标与最终绘制
/// 必须是同一组数，否则解码出来的像素和真正画上去的盒子对不上。
pub(super) fn preview_box(work: Rect, dpi: DpiScale) -> (f32, f32, (u32, u32))
{
    let width = MAX_WIDTH.min(work.width.max(1.));
    let height = MAX_HEIGHT.min(work.height.max(1.));
    let scale = dpi.scale();
    let cell = (((width - PADDING * 2.).max(1.)) * scale, ((height - PADDING * 2.).max(1.)) * scale);
    (width, height, (cell.0.round().max(1.) as u32, cell.1.round().max(1.) as u32))
}

/// 三点动画的当前点：每 250ms 走一格；减少动效时固定在第一个点。
fn loading_phase(animated: bool, elapsed_ms: u128) -> usize {
    if animated { (elapsed_ms / 250 % 3) as usize } else { 0 }
}

/// 加载说明只报真实已知的事实（图片大小）；没有可测进度时不写百分比，避免编造。
fn loading_caption(path: &std::path::Path) -> String {
    match std::fs::metadata(path) {
        Ok(meta) if meta.len() > 0 => format!("正在加载图片 · {}", file_size_label(meta.len())),
        _ => "正在加载图片".to_string(),
    }
}

/// 文件大小的人读口径：MB 保留一位小数，KB 取整。
fn file_size_label(bytes: u64) -> String {
    if bytes >= 1024 * 1024 { format!("{:.1} MB", bytes as f64 / (1024. * 1024.)) } else if bytes >= 1024 { format!("{:.0} KB", bytes as f64 / 1024.) } else { format!("{bytes} B") }
}

/// 加载态三点与说明行的几何：三点居中偏上，说明行在其下方居中。
const LOADING_DOT: f32 = 7.; // 单点直径，与参考图一致。
const LOADING_GAP: f32 = 8.; // 点与点之间的空隙。
const LOADING_TEXT_GAP: f32 = 14.; // 三点底部到说明行的距离。

/// 加载卡片：三点动画居中，说明行在下；减少动效时三点静止在第一点。
fn loading_card(work: Rect, dpi: DpiScale, label: &str, active: usize) -> Card {
    let (width, height, _) = preview_box(work, dpi);
    let content = Rect::new(PADDING, PADDING, (width - 2. * PADDING).max(0.), (height - 2. * PADDING).max(0.));
    let dots_y = content.y + (content.height * 0.42).max(0.); // 参考图里三点略高于中线。
    let label_height = ((content.height - (dots_y - content.y) - LOADING_DOT - LOADING_TEXT_GAP).max(0.)).min(20.);
    let items = vec![
        PreviewItem::Dots { rect: Rect::new(content.x, dots_y, content.width, LOADING_DOT), active },
        PreviewItem::Text { rect: Rect::new(content.x, dots_y + LOADING_DOT + LOADING_TEXT_GAP, content.width, label_height), text: label.into(), size: 13., weight: 400, tone: PreviewTone::Muted, align: TextAlign::Center },
    ];
    Card { width, height, markdown: Some(items), image: None }
}

/// 失败提示与最终图像共用相同的预览外框；失败只给一行居中说明，不画加载态。
fn image_status_card(work: Rect, dpi: DpiScale, label: &str) -> Card {
    let (width, height, _) = preview_box(work, dpi);
    let status = PreviewItem::Text { rect: Rect::new(PADDING, height * 0.45, (width - 2. * PADDING).max(0.), 20.), text: label.into(), size: 14., weight: 400, tone: PreviewTone::Muted, align: TextAlign::Center };
    Card { width, height, markdown: Some(vec![status]), image: None }
}

/// 生成卡片：Markdown 先排版再定高，图片按 contain 放入最大内容盒；字号按参数快照取值。
pub(super) fn build_card_with(content: &PreviewContent, painter: &mut Painter, work: Rect, dpi: DpiScale, params: &crate::native_ui::render::ui_params::UiParams) -> Result<Card>
{
    match content
    {
        PreviewContent::Markdown(text) =>
        {
            let blocks = blocks(text);
            let (width, height_limit, _) = preview_box(work, dpi);

            let mut measure = |text: &str, size: f32, weight: u16, width: f32| painter.measure(text, size, weight, width).unwrap_or(size * 1.5);
            let items = layout_markdown_with(&blocks, width, &mut measure, params);
            let bottom = items
                .iter()
                .map(|item| match item
                {
                    PreviewItem::Text { rect, .. } | PreviewItem::Rule { rect } | PreviewItem::Dots { rect, .. } => rect.bottom(),
                })
                .fold(0f32, f32::max);
            let height = (bottom + PADDING).max(60.).min(height_limit);
            Ok(Card { width, height, markdown: Some(items), image: None })
        }
        PreviewContent::Image(path) =>
        {
            let (width, height, target) = preview_box(work, dpi);
            let frame = decode_preview_sized(path, target).map_err(|error| Error::new(E_FAIL, error))?;
            Ok(Card { width, height, markdown: None, image: Some(Arc::new(shell_image(frame))) })
        }
    }
}

/// 预乘 BGRA 帧 → 绘制用的 Shell 图像（`data_url` 只服务 WebView，这里留空）。
fn shell_image(frame: PreviewFrame) -> crate::backend::platform::windows::shell_image::ShellImage
{
    crate::backend::platform::windows::shell_image::ShellImage { width: frame.width as i32, height: frame.height as i32, bgra: frame.bgra, data_url: String::new() }
}

/// 画一帧预览：表面、边框与内容。
fn draw_card_at(card: &Card, offset: f32, palette: &crate::native_ui::render_tree::TokenPalette) -> DrawList
{
    let surface = preview_surface(palette);
    let border = palette.resolve_name("--fence-border").unwrap_or(Color::rgba(0xD2, 0xE0, 0xE3, 0x3D));
    let text = palette.resolve_name("--fence-text").unwrap_or(Color::rgba(0xE8, 0xEF, 0xF0, 0xFF));
    let muted = palette.resolve_name("--fence-muted").unwrap_or(Color::rgba(0xA8, 0xB4, 0xB6, 0xFF));
    let mut list = DrawList::new();
    let rect = Rect::new(0., 0., card.width, card.height);
    list.push(DrawCommand::FillRoundRect { rect, radius: 8., color: surface });
    list.push(DrawCommand::StrokeRoundRect { rect: Rect::new(0.5, 0.5, card.width - 1., card.height - 1.), radius: 7.5, width: 1., color: border });
    if let Some(image) = &card.image
    {
        // 极端小框：内距扣完可能没有可画面积，此时不画，也不把负尺寸喂给 fit_center。
        let cell = Rect::new(PADDING, PADDING, (card.width - PADDING * 2.).max(0.), (card.height - PADDING * 2.).max(0.));
        if cell.width > 0. && cell.height > 0.
        {
            list.push(DrawCommand::Image { rect: fit_center((image.width.max(0) as u32, image.height.max(0) as u32), cell), image: super::draw::ImageRef::new(image.clone()) });
        }
        return list;
    }
    let clip = Rect::new(PADDING, PADDING, (card.width - 2. * PADDING).max(0.), (card.height - 2. * PADDING).max(0.));
    list.push(DrawCommand::PushClip { rect: clip });
    for item in card.markdown.iter().flatten()
    {
        match item
        {
            PreviewItem::Text { rect, text: label, size, weight, tone, align } =>
            {
                let color = match tone
                {
                    PreviewTone::Muted | PreviewTone::Code => muted,
                    PreviewTone::Text | PreviewTone::Title => text,
                };
                let rect = Rect::new(rect.x, rect.y - offset, rect.width, rect.height);
                if rect.y < clip.bottom() && rect.bottom() > clip.y { list.push(DrawCommand::Text { rect, text: label.clone(), size: *size, weight: *weight, color, align: *align, max_lines: 0 }); }
            }
            PreviewItem::Rule { rect } => if rect.y - offset < clip.bottom() && rect.bottom() - offset > clip.y { list.push(DrawCommand::FillRoundRect { rect: Rect::new(rect.x, rect.y - offset, rect.width, rect.height), radius: 0., color: border }); },
            // 三点整体居中；当前点用正文色，其余压到三成透明度，静止时只有第一点亮。
            PreviewItem::Dots { rect, active } =>
            {
                let span = LOADING_DOT * 3. + LOADING_GAP * 2.;
                let mut x = rect.x + (rect.width - span) / 2.;
                for index in 0..3
                {
                    let color = if index == *active { text } else { text.with_alpha(text.to_unit()[3] * 0.3) };
                    list.push(DrawCommand::FillRoundRect { rect: Rect::new(x, rect.y - offset, LOADING_DOT, LOADING_DOT), radius: LOADING_DOT / 2., color });
                    x += LOADING_DOT + LOADING_GAP;
                }
            }
        }
    }
    list.push(DrawCommand::PopClip);
    list
}

/// 预览浮层表面：在格子表面色上把不透明度抬到 94%，保证正文在壁纸与桌面项目上可读。
///
/// 旧基线只有 60% 半透明表面；这里只改预览浮层，不改主题里格子表面的既有取值，也不新增主题令牌。
fn preview_surface(palette: &crate::native_ui::render_tree::TokenPalette) -> Color
{
    let surface = palette.resolve_name("--fence-surface").unwrap_or(Color::rgba(0x20, 0x26, 0x28, 0xF2));
    surface.with_alpha(surface.to_unit()[3].max(0.94))
}

unsafe extern "system" fn proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT
{
    if message == WM_NCHITTEST { return LRESULT(HTTRANSPARENT as isize); }
    if message == WM_MOUSEACTIVATE { return LRESULT(MA_NOACTIVATE as isize); }
    if message == WM_DPICHANGED
    {
        return LRESULT(0); // 预览不跟随 DPI 变化重排，直接忽略。
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

/// 物理像素矩形是否包含点（左闭右开，与 Win32 命中一致；虚拟桌面坐标可为负）。
pub(super) fn physical_rect_contains(rect: (i32, i32, i32, i32), x: i32, y: i32) -> bool
{
    let (left, top, width, height) = rect;
    x >= left && x < left.saturating_add(width) && y >= top && y < top.saturating_add(height)
}

/// 一张已显示的预览浮层。
pub(super) struct PreviewWindow
{
    hwnd: HWND,
    host: SurfaceHost,
    geometry: HostGeometry,
    /// 窗口物理像素矩形（虚拟桌面坐标）：输入穿透窗的覆盖区由宿主按这块矩形接管。
    physical: (i32, i32, i32, i32),
    scrolling: Option<(Card, f32, f32)>, // 仅长正文保留布局、偏移和滚动上限。
    /// 最近一次成功提交的完整内容：动图换帧只提交与它不同的区域。
    presented: Option<DrawList>,
}

impl PreviewWindow
{
    /// 建窗、附着合成表面并画一帧；窗口不接收焦点。
    pub(super) fn show(content: &PreviewContent, work: Rect, pointer: (f32, f32), dpi: DpiScale, offset_px: (i32, i32), palette: &crate::native_ui::render_tree::TokenPalette, devices: &Devices, painter: &mut Painter, params: &crate::native_ui::render::ui_params::UiParams) -> Result<Self>
    {
        Self::show_card(build_card_with(content, painter, work, dpi, params)?, work, pointer, dpi, offset_px, palette, devices, painter)
    }
    fn show_card(card: Card, work: Rect, pointer: (f32, f32), dpi: DpiScale, offset_px: (i32,i32), palette: &crate::native_ui::render_tree::TokenPalette, devices: &Devices, painter: &mut Painter) -> Result<Self> {
        let rect = card_rect(work, pointer, card.width, card.height);
        let class = w!("DesktopToolsNativePreview");
        let instance = HINSTANCE(unsafe { GetModuleHandleW(None) }?.0);
        let wc = WNDCLASSEXW { cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32, hInstance: instance, lpszClassName: class, lpfnWndProc: Some(proc), ..Default::default() };
        // 重复注册同类名会失败（已经注册过），忽略即可。
        let _ = unsafe { RegisterClassExW(&wc) };
        let width_px = dpi.dip_to_px(rect.width).max(1);
        let height_px = dpi.dip_to_px(rect.height).max(1);
        let x_px = offset_px.0 + dpi.dip_to_px(rect.x);
        let y_px = offset_px.1 + dpi.dip_to_px(rect.y);
        let hwnd = unsafe { CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOPMOST | WS_EX_TRANSPARENT, class, w!("预览"), WS_POPUP, x_px, y_px, width_px, height_px, None, None, Some(instance), None) }?;
        unsafe { SetWindowPos(hwnd, Some(HWND_TOPMOST), x_px, y_px, width_px, height_px, SWP_NOACTIVATE)? };
        let geometry = HostGeometry::for_work_area(PixelRect::from_xywh(x_px, y_px, width_px, height_px), dpi);
        let mut host = SurfaceHost::attach(hwnd, geometry, &devices.composition)?;
        let list = draw_card_at(&card, 0., palette);
        host.submit(geometry, painter, devices, &list, None)?;
        let _ = unsafe { ShowWindow(hwnd, SW_SHOWNOACTIVATE) };
        let limit = card.scroll_limit();
        Ok(Self { hwnd, host, geometry, scrolling: (limit > 0.).then_some((card, 0., limit)), physical: (x_px, y_px, width_px, height_px), presented: Some(list) })
    }

    /// 内容盒的 DIP 视口；差异只在内容盒内计算，透明外框与窗口几何不变。
    fn viewport(&self) -> Rect
    {
        let surface = self.geometry.surface;
        let dpi = self.geometry.dpi;
        Rect::new(0., 0., dpi.px_to_dip(surface.width()), dpi.px_to_dip(surface.height()))
    }

    /// 动图逐帧更新：始终提交完整绘制列表，但只让后端重画变化的图片区域。
    /// 旧基线在新帧成功提交前保持存活，避免连续 Arc<ShellImage> 地址复用命中错误位图。
    fn submit_incremental(&mut self, devices: &Devices, painter: &mut Painter, list: DrawList) -> std::result::Result<(), String>
    {
        let viewport = self.viewport();
        let previous = self.presented.take();
        let regions = previous.as_ref().map(|before| dirty_regions(before, &list, viewport));
        if regions.as_ref().is_some_and(Vec::is_empty)
        {
            self.presented = Some(list);
            return Ok(());
        }
        match self.host.submit_regions(self.geometry, painter, devices, &list, regions.as_deref())
        {
            Ok(_) =>
            {
                self.presented = Some(list);
                Ok(())
            }
            // 出错不恢复基线：下一帧走全幅恢复，不把失败的区域作为增量起点。
            Err(error) => Err(format!("{error:?}")),
        }
    }

    /// 指针（虚拟桌面物理像素）是否落在预览的显示区域内。
    pub(super) fn contains_physical(&self, x: i32, y: i32) -> bool { physical_rect_contains(self.physical, x, y) }

    /// 指针是否落在这张预览窗上（透明窗不参与命中测试，按屏幕矩形判断）。
    pub(super) fn is_over_cursor(&self) -> bool
    {
        let mut cursor = POINT::default();
        let mut rect = RECT::default();
        if unsafe { GetCursorPos(&mut cursor) }.is_err() || unsafe { GetWindowRect(self.hwnd, &mut rect) }.is_err()
        {
            return false;
        }
        cursor.x >= rect.left && cursor.x < rect.right && cursor.y >= rect.top && cursor.y < rect.bottom
    }
    /// 诊断用：窗口句柄（十进制），以及输入穿透/不激活/可见/是否仍存在。
    pub(super) fn diagnostics(&self) -> serde_json::Value
    {
        let style = unsafe { GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE) } as u32;
        serde_json::json!({
            "hwnd": self.hwnd.0 as usize,
            "ex_style": style,
            "input_transparent": style & WS_EX_TRANSPARENT.0 != 0,
            "no_activate": style & WS_EX_NOACTIVATE.0 != 0,
            "tool_window": style & WS_EX_TOOLWINDOW.0 != 0,
            "visible": unsafe { IsWindowVisible(self.hwnd) }.as_bool(),
        })
    }

    /// 关闭并销毁窗口。
    pub(super) fn close(self)
    {
        let _ = unsafe { DestroyWindow(self.hwnd) };
        drop(self.host);
    }
}

/// 诊断：在独立窗口里画一张预览卡（Markdown 或图片），约 6 秒后关闭。
pub fn run_preview(image: bool) -> Result<serde_json::Value>
{
    if image && let Some(path) = std::env::var_os("DESKTOP_NATIVE_PREVIEW_ANIMATION")
    {
        return run_preview_animation_probe(std::path::Path::new(&path));
    }
    let _apartment = ComApartment::enter()?;
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let monitor = crate::backend::platform::windows::enumerate_desktop_monitors().map_err(|message| Error::new(E_FAIL, message))?.into_iter().find(|monitor| monitor.primary).ok_or_else(|| Error::new(E_FAIL, "没有主屏"))?;
    let dpi = DpiScale::new(monitor.dpi);
    let work = Rect::new(0., 0., dpi.px_to_dip(monitor.work_width as i32), dpi.px_to_dip(monitor.work_height as i32));
    let preferences = match super::workspace_scene::read_scene()
    {
        Ok((_, preferences)) => preferences,
        Err(_) => crate::contracts::settings::ApplicationPreferences::default(),
    };
    let palette = super::theme::resolve(&preferences).palette;
    let devices = Devices::new()?;
    let mut painter = Painter::new()?;
    let content = if image
    {
        let path = std::env::temp_dir().join(format!("desktop-tools-preview-window-{}.png", std::process::id()));
        let width = 320u32;
        let height = 200u32;
        let mut pixels = Vec::with_capacity((width * height * 4) as usize);
        for y in 0..height
        {
            for x in 0..width
            {
                pixels.extend_from_slice(&[(x % 256) as u8, (y % 256) as u8, 160, 255]);
            }
        }
        let file = std::fs::File::create(&path).map_err(|error| Error::new(E_FAIL, error.to_string()))?;
        let mut encoder = png::Encoder::new(file, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().map_err(|error| Error::new(E_FAIL, error.to_string()))?.write_image_data(&pixels).map_err(|error| Error::new(E_FAIL, error.to_string()))?;
        PreviewContent::Image(path)
    }
    else
    {
        PreviewContent::Markdown("# 预览标题\n\n正文示例：**强调**摊平、列表与代码块。\n\n- 第一项\n- 第二项\n\n```\nlet a = 1;\n```\n\n> 引用\n\n---\n\n结尾段落。".to_string())
    };
    let pointer = (work.width / 2., work.height / 2.);
    let foreground_before = unsafe { GetForegroundWindow() }; // 显示前的前台窗口（打开预览不得改变它）。
    let window = PreviewWindow::show(&content, work, pointer, dpi, (monitor.work_x, monitor.work_y), &palette, &devices, &mut painter, &crate::native_ui::render::ui_params::UiParams::load(&preferences))?;
    let style = window.diagnostics();
    std::thread::sleep(std::time::Duration::from_millis(200)); // 等显示消息处理完再看前台与可见性。
    let foreground_after = unsafe { GetForegroundWindow() };
    // 从实际提交的表面读取几何，不为诊断再次解码图片或测量文字。
    let surface = window.geometry.surface;
    let rect = Rect::new(dpi.px_to_dip(surface.left - monitor.work_x), dpi.px_to_dip(surface.top - monitor.work_y), dpi.px_to_dip(surface.width()), dpi.px_to_dip(surface.height()));
    std::thread::sleep(std::time::Duration::from_secs(6));
    let foreground_unchanged = foreground_before == foreground_after;
    if !foreground_unchanged || style["input_transparent"] != true || style["no_activate"] != true || style["visible"] != true
    {
        window.close();
        return Err(Error::new(E_FAIL, "预览窗抢焦点、非穿透、非不激活或不可见"));
    }
    let handle = window.diagnostics();
    let report = serde_json::json!({
        "kind": if image { "image" } else { "markdown" },
        "card": { "x": rect.x, "y": rect.y, "width": rect.width, "height": rect.height },
        "blocks": match &content { PreviewContent::Markdown(text) => blocks(text).len(), PreviewContent::Image(_) => 0 },
        "font": painter.family(),
        "foreground_unchanged": foreground_unchanged,
        "style": style,
    });
    window.close();
    // 销毁后句柄必须失效（残留窗口会让下次预览叠层）。
    if unsafe { IsWindow(Some(HWND(handle["hwnd"].as_u64().unwrap_or(0) as _))) }.as_bool()
    {
        return Err(Error::new(E_FAIL, "预览窗销毁后仍存在"));
    }
    if image
    {
        if let PreviewContent::Image(path) = &content
        {
            let _ = std::fs::remove_file(path);
        }
    }
    drop(devices);
    Ok(report)
}

/// 诊断环境变量指定动图时，用正式预览状态机与真实表面验证首帧、换帧、减少动效与隐藏释放。
/// 正式常驻入口不使用本函数；这里只代替鼠标悬停驱动同一个 `PreviewState`。
fn run_preview_animation_probe(path: &std::path::Path) -> Result<serde_json::Value>
{
    let _apartment = ComApartment::enter()?;
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let monitor = crate::backend::platform::windows::enumerate_desktop_monitors().map_err(|message| Error::new(E_FAIL, message))?.into_iter().find(|monitor| monitor.primary).ok_or_else(|| Error::new(E_FAIL, "没有主屏"))?;
    let dpi = DpiScale::new(monitor.dpi);
    let work = Rect::new(0., 0., dpi.px_to_dip(monitor.work_width as i32), dpi.px_to_dip(monitor.work_height as i32));
    let preferences = match super::workspace_scene::read_scene()
    {
        Ok((_, preferences)) => preferences,
        Err(_) => crate::contracts::settings::ApplicationPreferences::default(),
    };
    let devices = Devices::new()?;
    let mut painter = Painter::new()?;
    let pointer = (work.width / 2., work.height / 2.);
    let foreground_before = unsafe { GetForegroundWindow() };
    let mut state = PreviewState::new(&preferences);
    state.show_owned(None, &PreviewContent::Image(path.to_path_buf()), work, pointer, dpi, (monitor.work_x, monitor.work_y), &devices, &mut painter)?;
    let _initial_hwnd = state.window.as_ref().map(|window| window.hwnd).ok_or_else(|| Error::new(E_FAIL, "动图预览未创建窗口"))?;
    let style = state.window.as_ref().map(PreviewWindow::diagnostics).unwrap_or_default();
    let deadline = Instant::now() + std::time::Duration::from_secs(8);
    let mut submitted = 0u32;
    let mut ended = false;
    while Instant::now() < deadline
    {
        let now = Instant::now();
        state.finish_decode(&devices, &mut painter, false);
        state.advance_animation(now, &devices, &mut painter, true);
        if let Some(playback) = &state.animation
        {
            submitted = submitted.max(playback.submitted);
        }
        else
        {
            ended = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(4));
    }
    if !ended || submitted < 2
    {
        state.hide();
        return Err(Error::new(E_FAIL, format!("动图预览未在期限内顺序提交多帧：frames={submitted}, ended={ended}")));
    }
    let foreground_unchanged = foreground_before == unsafe { GetForegroundWindow() };
    // 第二轮只验证减少动效立即丢流而不销毁窗口；之后用正式隐藏入口释放窗口并核对 HWND。
    state.show_owned(None, &PreviewContent::Image(path.to_path_buf()), work, pointer, dpi, (monitor.work_x, monitor.work_y), &devices, &mut painter)?;
    let hwnd = state.window.as_ref().map(|window| window.hwnd).ok_or_else(|| Error::new(E_FAIL, "减少动效验证未重建预览窗口"))?; // 核对隐藏释放的是第二个窗口，不是首轮已销毁的旧 HWND。
    let reduced_deadline = Instant::now() + std::time::Duration::from_secs(3);
    let mut first_submitted = false;
    while Instant::now() < reduced_deadline && !first_submitted
    {
        let now = Instant::now();
        state.finish_decode(&devices, &mut painter, false);
        state.advance_animation(now, &devices, &mut painter, true);
        first_submitted = state.animation.as_ref().is_some_and(|playback| playback.submitted >= 1);
    }
    let window_present = state.window.is_some();
    state.advance_animation(Instant::now(), &devices, &mut painter, false);
    let reduced_keeps_frame = first_submitted && state.animation.is_none() && state.window.is_some();
    state.hide();
    let released = state.window.is_none() && !unsafe { IsWindow(Some(hwnd)) }.as_bool();
    let report = serde_json::json!({
        "kind": "animation",
        "path": path.to_string_lossy(),
        "submitted": submitted,
        "ended": ended,
        "reduced_first_frame": first_submitted,
        "reduced_drops_stream": reduced_keeps_frame,
        "window_present_before_hide": window_present,
        "hide_releases_window": released,
        "foreground_unchanged": foreground_unchanged,
        "style": style,
    });
    drop(devices);
    if reduced_keeps_frame && released && foreground_unchanged { Ok(report) } else { Err(Error::new(E_FAIL, format!("动图预览诊断未满足窗口/减少动效/隐藏条件：{report}"))) }
}

/// 预览窗空闲存活上限：60 秒（issue #19 的 30–60 秒区间上限；可配尚未数据化）。
pub(super) const PREVIEW_IDLE: std::time::Duration = std::time::Duration::from_secs(60);

/// 空闲销毁判定：距显示时刻达到上限即过期（纯函数，便于单测边界）。
pub(super) fn preview_idle_expired(shown_at: Instant, now: Instant) -> bool { now.duration_since(shown_at) >= PREVIEW_IDLE }

/// 动图换帧就绪：首帧立即上屏；后续只在预取到下一帧且不早于该帧延迟到期时提交。
fn animation_frame_ready(shown: bool, due: Option<Instant>, now: Instant) -> bool
{
    !shown || due.is_some_and(|due| now >= due)
}

/// 当前预览的一张动图流与单帧预取槽；解码器和完整源画布始终留在工作线程。
struct AnimationPlayback
{
    /// 开始播放时的预览代次，旧代迟到结果不得提交。
    generation: u64,
    stream: AnimationStream,
    /// 当前图片框所在工作区与 DPI：逐帧绘制沿用同一几何，不重置窗口位置。
    work: Rect,
    dpi: DpiScale,
    /// 最多预取一帧；当前帧已在窗口中显示，因而总缓冲有界。
    next: Option<AnimationFrame>,
    /// 已显示帧到下一帧的最早到期时刻；尚未显示首帧时为 None。
    due: Option<Instant>,
    /// 是否已经用动图流提交过首帧。首帧不等待自己的延迟。
    shown: bool,
    /// 本预览已成功提交的动图帧数；仅用于时序观察和原生诊断，不参与播放判定。
    submitted: u32,
}

/// 动图通道一次非阻塞取帧的四种结果；Error/End 只消费一次，由调用方立即结束本预览流。
enum AnimationIntake
{
    Frame(AnimationFrame),
    Empty,
    End,
    Error(String),
}

/// 从唯一动图流取至多一帧；错误与正常结束分开记录，不让有限循环最后几帧被误报为故障。
fn intake_animation(playback: &AnimationPlayback) -> AnimationIntake
{
    match playback.stream.try_next()
    {
        Ok(Ok(frame)) => AnimationIntake::Frame(frame),
        Ok(Err(error)) => AnimationIntake::Error(error),
        Err(std::sync::mpsc::TryRecvError::Disconnected) => AnimationIntake::End,
        Err(std::sync::mpsc::TryRecvError::Empty) => AnimationIntake::Empty,
    }
}

/// 停止动图流时区分已经显示首帧的错误与静态图探测的正常无流结果。
fn log_animation_stop(error: &str, shown: bool)
{
    if shown
    {
        crate::log_warn!("动图预览停止：{error}");
    }
    else
    {
        // 静态图也会启动探测流；不是动图的正常结果不污染日志，损坏静态图由静态解码给出提示。
        crate::log_debug!("预览：无可用动图流：{error}");
    }
}

/// 预览窗口沿用桌面线程的设备和画笔，不为每次预览额外保留一套图形设备。
pub(super) struct PreviewState
{
    palette: crate::native_ui::render_tree::TokenPalette,
    /// UI 参数快照：预览文字字号随主题/覆盖更新。
    params: crate::native_ui::render::ui_params::UiParams,
    window: Option<PreviewWindow>,
    generation: u64,
    decoding: Option<(u64, std::sync::mpsc::Receiver<std::result::Result<PreviewFrame, String>>)>,
    /// GIF/APNG/动态 WebP 的可取消帧流；隐藏、离开、减少动效或预览销毁时整体释放。
    animation: Option<AnimationPlayback>,
    next_image: Option<std::path::PathBuf>,
    anchor: Option<(Rect,(f32,f32),DpiScale,(i32,i32))>,
    loading_caption: String, // 加载说明；只在文案或三点相位变化时重提交。
    loading_phase: usize, // 三点动画的当前点。
    shown_at: Instant, // 最近一次显示时刻，用于空闲销毁。
    /// [时序] 图片外框出现与解码开始的时刻：区分排队、读取解码与呈现。
    opened_at: Option<Instant>,
    decode_started: Option<Instant>,
    /// 预览所属的格子实例：覆盖区内只保留它的 hover，被它盖住的其它格子不接输入。
    owner: Option<String>,
}
impl PreviewState
{
    pub(super) fn new(preferences: &ApplicationPreferences) -> Self
    {
        Self { palette: super::theme::resolve(preferences).palette, params: crate::native_ui::render::ui_params::UiParams::load(preferences), window: None, generation: 0, decoding: None, animation: None, next_image: None, anchor: None, loading_caption: String::new(), loading_phase: 0, shown_at: Instant::now(), opened_at: None, decode_started: None, owner: None }
    }

    pub(super) fn set_theme(&mut self, preferences: &ApplicationPreferences) { self.palette = super::theme::resolve(preferences).palette; self.params = crate::native_ui::render::ui_params::UiParams::load(preferences); }

    /// 显示一张预览卡；已有预览先关，单实例。
    pub(super) fn show(&mut self, content: &PreviewContent, work: Rect, pointer: (f32, f32), dpi: DpiScale, offset_px: (i32, i32), devices: &Devices, painter: &mut Painter) -> Result<()>
    {
        self.show_owned(None, content, work, pointer, dpi, offset_px, devices, painter)
    }

    /// 旧预览清理和新预览所有者登记属于同一次替换，图片解码也沿用该所有者。
    pub(super) fn show_owned(&mut self, owner: Option<String>, content: &PreviewContent, work: Rect, pointer: (f32, f32), dpi: DpiScale, offset_px: (i32, i32), devices: &Devices, painter: &mut Painter) -> Result<()>
    {
        self.begin_show(owner);
        let opened = Instant::now();
        if let PreviewContent::Image(path) = content {
            self.loading_caption = loading_caption(path);
            self.loading_phase = 0;
            self.window = Some(PreviewWindow::show_card(loading_card(work, dpi, &self.loading_caption, 0), work, pointer, dpi, offset_px, &self.palette, devices, painter)?);
            self.shown_at = Instant::now();
            self.opened_at = Some(opened);
            let (width, height, (target_w, target_h)) = preview_box(work, dpi);
            // [时序] 悬停到外框的可见延迟：窗口创建+首个提示帧，不含悬停停留这一段设计延时。
            crate::log_debug!("[时序] 预览：外框创建={}ms 尺寸={width}x{height} 解码目标={target_w}x{target_h}", opened.elapsed().as_millis());
            // 静态首帧和动图探测并行：线程内识别不是动图时静默结束，静态解码仍是唯一呈现来源。
            match AnimationStream::start(path.clone(), (target_w, target_h))
            {
                Ok(stream) => self.animation = Some(AnimationPlayback { generation: self.generation, stream, work, dpi, next: None, due: None, shown: false, submitted: 0 }),
                Err(error) => crate::log_debug!("预览：不启动动图流：{error}"),
            }
            self.next_image = Some(path.clone());
            self.anchor = Some((work,pointer,dpi,offset_px));
            self.finish_decode(devices,painter,false);
            return Ok(());
        }
        self.window = Some(PreviewWindow::show(content, work, pointer, dpi, offset_px, &self.palette, devices, painter, &self.params)?);
        self.shown_at = Instant::now();
        self.opened_at = None;
        Ok(())
    }

    /// 一次只解一张，排队只留最新目标；移出后旧结果不能再开窗。
    pub(super) fn finish_decode(&mut self, devices: &Devices, painter: &mut Painter, animated: bool) {
        if let Some((generation, rx)) = &self.decoding {
            match rx.try_recv() {
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    if let (Some((work, _, dpi, _)), Some(window)) = (self.anchor, self.window.as_mut()) {
                        let phase = loading_phase(animated, self.shown_at.elapsed().as_millis());
                        if phase != self.loading_phase {
                            self.loading_phase = phase;
                            let card = loading_card(work, dpi, &self.loading_caption, phase);
                            let list = draw_card_at(&card, 0., &self.palette);
                            match window.host.submit(window.geometry, painter, devices, &list, None)
                            {
                                Ok(_) => window.presented = Some(list),
                                Err(error) => crate::log_warn!("图片加载提示重绘失败：{error:?}"),
                            }
                        }
                    }
                    return;
                },
                result if *generation == self.generation => if let (Some((work, _, dpi, _)), Some(window)) = (self.anchor.take(), self.window.as_mut()) {
                    let card = match result.unwrap_or_else(|_| Err("解码任务提前结束".into())) {
                        Ok(frame) => {
                            let (width, height, _) = preview_box(work, dpi);
                            Card { width, height, markdown: None, image: Some(Arc::new(shell_image(frame))) }
                        }
                        Err(error) => { crate::log_warn!("图片预览：{error}"); image_status_card(work, dpi, "图片不可用") }
                    };
                    // 在原窗口提交同尺寸内容，不闪窗、不重新交接指针归属。
                    let list = draw_card_at(&card, 0., &self.palette);
                    match window.host.submit(window.geometry, painter, devices, &list, None)
                    {
                        Ok(_) => window.presented = Some(list),
                        Err(error) => crate::log_warn!("图片预览重绘失败：{error:?}"),
                    }
                    // [时序] 外框→最终图片：读取解码与最后一帧呈现各一段，区分冷热缓存看同一段读数。
                    if let Some(opened) = self.opened_at.take()
                    {
                        let decoded = self.decode_started.take();
                        crate::log_info!(
                            "[时序] 预览：外框→图片={}ms 其中解码={}ms 排队={}ms",
                            opened.elapsed().as_millis(),
                            decoded.map_or(0, |at| at.elapsed().as_millis()),
                            decoded.map_or(0, |at| at.saturating_duration_since(opened).as_millis())
                        );
                    }
                    self.shown_at = Instant::now();
                },
                _ => (),
            }
            self.decoding = None;
        }
        if let Some(path) = self.next_image.take() {
            // 目标尺寸按排队时那个 anchor 的缩放算；没有 anchor 说明预览已收起，不必再解码。
            if let Some(target) = self.anchor.as_ref().map(|(work, _, dpi, _)| preview_box(*work, *dpi).2)
            {
                let (tx, rx) = std::sync::mpsc::channel();
                self.decoding = Some((self.generation, rx));
                self.decode_started = Some(Instant::now());
                std::thread::spawn(move || { let _ = tx.send(decode_preview_sized(&path, target)); super::resident::wake_pump(); });
            }
        }
    }

    /// 推进当前预览的动图：到期最多提交一次，提交后立即把容量 1 通道中的缓冲帧转入预取槽；
    /// 这样 worker 不会被已到达的下一帧卡住而其唤醒又与当前批次合并丢失。减少动效时丢弃流并冻结当前帧；
    /// 尚未显示首帧时仍由并行的静态首帧解码完成收尾。预览隐藏/销毁时流在 `hide` 中释放。
    pub(super) fn advance_animation(&mut self, now: Instant, devices: &Devices, painter: &mut Painter, animated: bool)
    {
        let Some(playback) = self.animation.as_mut() else { return };
        if playback.generation != self.generation
        {
            self.animation = None;
            return;
        }
        if !animated
        {
            self.animation = None;
            return;
        }
        if playback.next.is_none()
        {
            match intake_animation(playback)
            {
                AnimationIntake::Frame(frame) => playback.next = Some(frame),
                AnimationIntake::Error(error) =>
                {
                    log_animation_stop(&error, playback.shown);
                    self.animation = None;
                    return;
                },
                AnimationIntake::End => { self.animation = None; return; },
                AnimationIntake::Empty => {}
            }
        }
        let ready = self.animation.as_ref().is_some_and(|playback| playback.next.is_some() && animation_frame_ready(playback.shown, playback.due, now));
        if !ready
        {
            return;
        }
        let Some(playback) = self.animation.as_mut() else { return };
        let next = playback.next.take().expect("已检查预取帧");
        let work = playback.work;
        let dpi = playback.dpi;
        let mut refill_end = false;
        let mut refill_error = None;
        let Some(window) = self.window.as_mut() else
        {
            self.animation = None;
            return;
        };
        let (width, height, _) = preview_box(work, dpi);
        let card = Card { width, height, markdown: None, image: Some(Arc::new(shell_image(next.frame))) };
        let list = draw_card_at(&card, 0., &self.palette);
        let first = !playback.shown;
        match window.submit_incremental(devices, painter, list)
        {
            Ok(()) =>
            {
                playback.shown = true;
                playback.due = Some(now + std::time::Duration::from_millis(u64::from(next.delay_ms)));
                playback.submitted = playback.submitted.saturating_add(1);
                if first
                {
                    // 动图首帧已落地，静态并行的首帧不再覆盖它；大图只需保留展示中的目标帧。
                    self.decoding = None;
                    self.next_image = None;
                    if let Some(opened) = self.opened_at.take()
                    {
                        crate::log_info!("[时序] 预览：外框→动图首帧={}ms（{}x{}，帧间隔 {}ms）", opened.elapsed().as_millis(), width, height, next.delay_ms);
                    }
                }
                if playback.next.is_none()
                {
                    // 取出预取帧后立刻补取一帧：即使 worker 的唤醒与本轮合并，下一帧也已就绪，泵按动画期限精确等待。
                    match intake_animation(playback)
                    {
                        AnimationIntake::Frame(frame) => playback.next = Some(frame),
                        AnimationIntake::Error(error) => refill_error = Some(error),
                        AnimationIntake::End => refill_end = true,
                        AnimationIntake::Empty => {}
                    }
                }
            }
            Err(error) =>
            {
                self.animation = None;
                crate::log_warn!("动图预览换帧失败：{error}");
            }
        }
        if let Some(error) = refill_error
        {
            log_animation_stop(&error, true);
            self.animation = None;
        }
        else if refill_end
        {
            self.animation = None;
        }
    }

    /// 到下一动图换帧的等待上限；尚无已预取帧时返回 `None`，由 worker 完成事件唤醒。
    pub(super) fn animation_wait_ms(&self, now: Instant) -> Option<u32>
    {
        let playback = self.animation.as_ref()?;
        playback.next.as_ref()?;
        let due = playback.due?;
        let nanos = due.saturating_duration_since(now).as_nanos();
        Some(((nanos.saturating_add(999_999)) / 1_000_000).min(u128::from(u32::MAX)) as u32)
    }

    /// 宿主已确认滚轮位于覆盖区；到首尾仍消费，不改变键盘焦点。
    pub(super) fn wheel(&mut self, delta: i16, devices: &Devices, painter: &mut Painter) {
        self.shown_at = Instant::now();
        let Some(window) = self.window.as_mut() else { return };
        let Some((card, offset, limit)) = window.scrolling.as_mut() else { return };
        let next = (*offset - f32::from(delta) * (48. / 120.)).clamp(0., *limit);
        if next == *offset { return; }
        let list = draw_card_at(card, next, &self.palette);
        match window.host.submit(window.geometry, painter, devices, &list, None) {
            Ok(_) => {
                *offset = next;
                window.presented = Some(list);
            }
            Err(error) => crate::log_warn!("正文预览滚动失败：{error:?}"),
        }
    }

    /// 指针是否落在预览窗上（透明窗按屏幕矩形判断）。
    pub(super) fn is_over_cursor(&self) -> bool { self.window.as_ref().map(|window| window.is_over_cursor()).unwrap_or(false) }
    /// 指针（虚拟桌面物理像素）是否落在预览的显示区域内：宿主据此把这块输入交给预览。
    pub(super) fn contains_physical(&self, x: i32, y: i32) -> bool { self.window.as_ref().is_some_and(|window| window.contains_physical(x, y)) }
    /// 预览所属的格子实例（覆盖区内只保留它的 hover）。
    fn begin_show(&mut self, owner: Option<String>) {
        self.hide();
        self.owner = owner;
    }
    pub(super) fn owner(&self) -> Option<&str> { self.owner.as_deref() }

    /// 空闲是否超过预览窗存活上限。
    pub(super) fn idle_expired(&self) -> bool { self.window.is_some() && preview_idle_expired(self.shown_at, Instant::now()) }
    /// 关闭并销毁预览窗。
    pub(super) fn hide(&mut self)
    {
        self.generation = self.generation.wrapping_add(1); self.next_image = None; self.anchor = None; self.owner = None;
        self.animation = None; self.decoding = None;
        self.opened_at = None; self.decode_started = None;
        if let Some(window) = self.window.take()
        {
            window.close();
        }
    }
}

#[cfg(test)]
#[path = "preview_window_box_test.rs"]
mod box_tests;

#[cfg(test)]
mod preview_box_tests
{
    use super::*;

    /// 工作区充足/受限 × 96/144 四组：外框与图区目标同源，且内距不会把图区扣成负数。
    #[test]
    fn preview_box_is_clamped_by_work_area_and_shared_by_decode_and_draw()
    {
        let near = |a: f32, b: f32| (a - b).abs() < 0.01;
        let wide = Rect::new(0., 0., 1920., 1080.);
        let tight = Rect::new(1200., 0., 320., 200.);
        for (work, dpi, expect) in [
            (wide, DpiScale::new(96), (520., 420., (488u32, 388u32))),
            (wide, DpiScale::new(144), (520., 420., (732u32, 582u32))),
            (tight, DpiScale::new(96), (320., 200., (288u32, 168u32))),
            (tight, DpiScale::new(144), (320., 200., (432u32, 252u32))),
        ]
        {
            let (width, height, target) = preview_box(work, dpi);
            assert!(near(width, expect.0) && near(height, expect.1), "外框受工作区限制：{work:?} {dpi:?} → {width}×{height}");
            assert_eq!(target, expect.2, "解码目标与图区同源");
            // 真正画上去的图区：内距扣完必须非负，且与实际解码目标同一组数。
            let cell_w = (width - PADDING * 2.).max(0.);
            let cell_h = (height - PADDING * 2.).max(0.);
            assert!(cell_w > 0. && cell_h > 0., "内距扣完仍应有正面积：{cell_w}×{cell_h}");
            assert!(near(cell_w * dpi.scale(), target.0 as f32) || near(cell_w * dpi.scale(), 1.), "图区物理宽与解码目标一致");
            assert!(near(cell_h * dpi.scale(), target.1 as f32) || near(cell_h * dpi.scale(), 1.), "图区物理高与解码目标一致");
        }
        // 极小工作区：内距扣完夹到 1 像素，不出现负值或 0 尺寸。
        let (width, height, target) = preview_box(Rect::new(0., 0., 20., 16.), DpiScale::new(96));
        assert!(width > 0. && height > 0.);
        assert!(target.0 >= 1 && target.1 >= 1, "极小工作区也给出可解码的正目标：{target:?}");
    }
}

#[cfg(test)]
mod tests
{
    use super::*;

    /// 图片首帧把解码缓冲交给绘制，不为一次提交另存整图。
    #[test]
    fn preview_moves_decoded_pixels_into_image()
    {
        let frame = PreviewFrame { width: 1, height: 1, bgra: vec![1, 2, 3, 255] };
        let pixels = frame.bgra.as_ptr();
        assert_eq!(shell_image(frame).bgra.as_ptr(), pixels);
    }

    /// 预览空闲销毁：差 1 秒不过期，满 60 秒过期。
    #[test]
    fn preview_idle_expires_after_sixty_seconds()
    {
        let shown = Instant::now();
        assert!(!preview_idle_expired(shown, shown + std::time::Duration::from_secs(59)));
        assert!(preview_idle_expired(shown, shown + std::time::Duration::from_secs(60)));
    }

    /// 动图首帧不等待延迟；后续到点才换帧，提前到期前不能重复提交。等待毫秒数向上取整，过期钳为 0。
    #[test]
    fn animation_deadlines_advance_at_due_time_and_wait_ms_rounds_up()
    {
        let now = Instant::now();
        let later = now + std::time::Duration::from_micros(1_500_100);
        assert!(animation_frame_ready(false, None, now), "首帧立即上屏");
        assert!(!animation_frame_ready(true, Some(later), now), "后续帧必须等自己的延迟");
        assert!(animation_frame_ready(true, Some(later), later), "到期即可换帧");
        assert!(!animation_frame_ready(true, None, now), "尚未显示时不把无期限当成就绪");

        let mut preview = PreviewState::new(&ApplicationPreferences::default());
        let stream = AnimationStream::start(std::env::temp_dir().join(format!("desktop-tools-preview-wait-missing-{}.gif", std::process::id())), (16, 16)).expect("目标合法，后台探测错误走通道");
        preview.animation = Some(AnimationPlayback {
            generation: preview.generation,
            stream,
            work: Rect::new(0., 0., 100., 100.),
            dpi: DpiScale::new(96),
            next: Some(AnimationFrame { frame: PreviewFrame { width: 1, height: 1, bgra: vec![0; 4] }, delay_ms: 20 }),
            due: Some(later),
            shown: true,
            submitted: 1,
        });
        assert_eq!(preview.animation_wait_ms(now), Some(1501), "1500.1ms 的剩余时间必须向上取整为 1501ms，不能向下舍成 1500ms");
        assert_eq!(preview.animation_wait_ms(later + std::time::Duration::from_secs(1)), Some(0), "已过期只立即推进，不产生负数或忙等期限");
        preview.animation.as_mut().unwrap().next = None;
        assert_eq!(preview.animation_wait_ms(now), None, "等待 worker 预取时返回 None，由完成后唤醒泵");
        preview.hide();
        assert!(preview.animation.is_none() && preview.decoding.is_none(), "隐藏立即丢弃流与旧解码接收端，worker 随即退出");
    }

    /// 预览覆盖区按窗口物理矩形判定：左闭右开，兼容主屏左侧的负坐标显示器。
    #[test]
    fn preview_physical_rect_contains_handles_boundaries_and_negative_origin()
    {
        let rect = (-1920, 100, 520, 420);
        assert!(physical_rect_contains(rect, -1920, 100), "左上闭区间");
        assert!(physical_rect_contains(rect, -1401, 519), "右下前一像素");
        assert!(!physical_rect_contains(rect, -1400, 200), "右边界开区间");
        assert!(!physical_rect_contains(rect, -1800, 520), "下边界开区间");
        assert!(!physical_rect_contains(rect, -1921, 100), "左边界外");
    }

    /// 浮层默认贴指针右下；右侧/下方越界翻到另一侧，再钳回工作区。
    #[test]
    fn preview_owner_lives_from_replacement_to_dismissal()
    {
        let mut preview = PreviewState::new(&ApplicationPreferences::default());
        preview.begin_show(Some("first".into()));
        assert_eq!(preview.owner(), Some("first"));
        preview.begin_show(Some("second".into()));
        assert_eq!(preview.owner(), Some("second"), "替换先清旧代再登记新归属");
        preview.hide();
        assert_eq!(preview.owner(), None);
    }

    #[test]
    fn card_rect_flips_and_clamps_inside_work_area()
    {
        let work = Rect::new(0., 0., 1920., 1080.);
        let inside = card_rect(work, (100., 100.), 520., 420.);
        assert_eq!((inside.x, inside.y), (116., 116.), "默认右下偏移 16");
        let right = card_rect(work, (1500., 100.), 520., 420.);
        assert_eq!(right.right(), 1500. - 16., "右侧越界翻到左边");
        let bottom = card_rect(work, (100., 1000.), 520., 420.);
        assert_eq!(bottom.bottom(), 1000. - 16., "下方越界翻到上方");
        let corner = card_rect(work, (1919., 1079.), 520., 420.);
        assert!(corner.x >= work.x && corner.right() <= work.right() + 0.01 && corner.y >= work.y && corner.bottom() <= work.bottom() + 0.01, "角上仍完整落在工作区：{corner:?}");
        let oversized = card_rect(work, (1919., 1079.), 4096., 4096.);
        assert_eq!((oversized.width, oversized.height), (work.width, work.height), "超出工作区按工作区收窄");
    }

    /// 排版按块顺序往下排，规则线单独成条；超出高度的块不再排，文本只在剩余高度内画。
    #[test]
    fn layout_keeps_tail_visible_at_scroll_limit()
    {
        let blocks = vec![
            PreviewBlock::Heading { level: 1, text: "标题".into() },
            PreviewBlock::Paragraph { text: "段落".into() },
            PreviewBlock::Rule,
            PreviewBlock::Paragraph { text: "尾部".into() },
        ];
        let mut measure = |_: &str, size: f32, _weight: u16, _width: f32| size * 1.5; // 假测量：每段一行。
        let items = layout_markdown_with(&blocks, 520., &mut measure, &crate::native_ui::render::ui_params::UiParams::baseline());
        assert_eq!(items.len(), 4, "标题、段落、规则线、尾部段落都排进来");
        let rects: Vec<Rect> = items
            .iter()
            .map(|item| match item
            {
                PreviewItem::Text { rect, .. } | PreviewItem::Rule { rect } | PreviewItem::Dots { rect, .. } => *rect,
            })
            .collect();
        assert_eq!(rects[0].y, 16., "首个块从内边距开始");
        for pair in rects.windows(2)
        {
            assert!(pair[1].y >= pair[0].bottom(), "块按顺序下移：{pair:?}");
        }
        assert_eq!(rects[2].height, 1., "分隔线是 1 DIP 的横线");
        let card = Card { width: 520., height: 60., markdown: Some(items), image: None };
        let palette = super::super::theme::resolve(&Default::default()).palette;
        let tail_visible = |offset| draw_card_at(&card, offset, &palette).commands().iter().any(|cmd| matches!(cmd, DrawCommand::Text { text, .. } if text == "尾部"));
        assert!(!tail_visible(0.));
        assert!(tail_visible(card.scroll_limit()), "滚到末尾须能读到最后一段");
        assert!(rects.iter().all(|rect| rect.bottom() <= 420. - 16. + 0.01 || rect.height < 14.), "块不越出内容盒");
    }
}

// HoverPreview 与窗口共用同一份窗口实现（见 preview_hover.rs）。
#[allow(dead_code)]
fn _shared(_: HoverPreview) {}

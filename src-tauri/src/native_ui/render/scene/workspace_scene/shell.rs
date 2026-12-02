use super::*;
use crate::native_ui::render::common::{LabelStyle, caption_width, label as draw_label};

/// 源矩形是工作区局部 DIP，不加全局显示器偏移；超宽高先缩到工作区，再将边缘移回。
pub(super) fn local_rect(bounds: WorkspaceRect, geometry: HostGeometry, collapsed: Option<f32>) -> Rect
{
    let (w, h) = geometry.dip_size();
    let width = (bounds.width as f32).clamp(0., w);
    let height = collapsed.unwrap_or(bounds.height as f32).clamp(0., h);
    Rect::new((bounds.left as f32).clamp(0., w - width), (bounds.top as f32).clamp(0., h - height), width, height)
}

/// 同一位置上的多个格子按持久层级绘制。组件无持久层级，使用快照顺序。
/// 格子内容盒：外壳内边距 10、标题轨道下 6、底部 6（绘制与插件帧装配共用）。
pub(in crate::native_ui::render) fn content_area(r: Rect, header: f32) -> Rect { Rect::new(r.x + 10., r.y + header + 6., (r.width - 20.).max(0.), (r.height - header - 12.).max(0.)) }

/// 音乐组件像旧 MusicTile 一样在呈现层钳住最小尺寸，不覆盖持久布局。
pub(super) fn component_bounds(c: &crate::contracts::ComponentInstanceSnapshot, a: Option<&TileAppearance>, p: &ApplicationPreferences) -> WorkspaceRect
{
    let mut bounds = c.projection_monitor_id.as_ref().and(c.projection_bounds).unwrap_or(c.bounds);
    if c.component_id == "official.music-control"
    {
        bounds.width = bounds.width.max(192.);
        let fixed = !a.is_some_and(|a| a.title_mode == TileTitleMode::Hover);
        let font = p.font_size as f32;
        let mode = crate::native_ui::render::music_tile::music_kind(bounds.width as f32 - 24., font, None);
        let minimum = crate::native_ui::render::music_tile::music_minimum_content_height(font, p.music_spectrum_enabled, mode == crate::native_ui::render::music_tile::MusicLayoutKind::Compact);
        bounds.height = bounds.height.max(f64::from(minimum + 24. + if fixed { HEADER } else { 0. }));
    }
    if c.component_id == "official.weather"
    {
        // 固定档不能缩到该档以下；自动档仍允许缩回当天摘要。
        let mode = (c.state["weatherModeFixed"].as_bool() == Some(true)).then(|| c.state["weatherMode"].as_str()).flatten();
        let (width, height) = match mode
        {
            Some("full") => (430., 320.),
            Some("daily") => (200., 300.),
            Some("hourly") => (380., 120.),
            _ => (168., 68.),
        };
        let scale = f64::from(p.font_size) / 13.;
        let header = if a.is_some_and(|a| a.title_mode == TileTitleMode::Hover) { 0. } else { f64::from(HEADER) };
        bounds.width = bounds.width.max((width * scale + 24.).ceil());
        bounds.height = bounds.height.max((height * scale + 24. + header).ceil());
    }
    bounds
}

/// 组件实例的内容盒：与 [`scene_blocks`] 用同一套外壳几何，供装配插件帧用。
pub(in crate::native_ui::render) fn component_content_box(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, instance_id: &str) -> Option<Rect>
{
    let c = s.components.iter().find(|c| c.instance_id == instance_id && c.projection_monitor_id.as_deref().unwrap_or(&c.monitor_id) == id)?;
    let a = s.tile_appearances.get(&format!("component:{}", c.instance_id));
    let (r, header) = shell_rects(component_bounds(c, a, p), g, a, a.is_some_and(|a| a.collapsed), if c.component_id == "official.collect-box" { 56. } else { HEADER });
    Some(component_area(&c.component_id, r, header))
}

/// 门户内容盒：与 [`scene_blocks`] 同一套外壳几何；折叠时没有内容。
pub(in crate::native_ui::render) fn portal_content_box(s: &WorkspaceSnapshot, _p: &ApplicationPreferences, id: &str, g: HostGeometry, portal_id: &str) -> Option<Rect>
{
    let portal = s.folder_portals.iter().find(|portal| portal.id == portal_id && portal.monitor_id == id)?;
    if portal.appearance.collapsed
    {
        return None;
    }
    let (r, header) = shell_rects(portal.bounds, g, Some(&portal.appearance), false, HEADER);
    Some(crate::native_ui::render::portal_tile::content_box(r, header))
}

/// 门户绘制颜色：表面文字与强调色都取主题令牌，深浅由桌面主题决定。
pub(super) fn portal_style(p: &ApplicationPreferences) -> crate::native_ui::render::portal_tile::PortalStyle
{
    let theme = crate::native_ui::render::theme::resolve(p);
    crate::native_ui::render::portal_tile::PortalStyle { text: theme.palette.resolve_name("--fence-text").unwrap_or(Color(0xe8eff0ff)), accent: theme.palette.resolve_name("--fence-focus-border").unwrap_or(Color(0x2563ebff)), dark: p.desktop_appearance.theme != crate::contracts::settings::ApplicationTheme::Light }
}

/// 音乐与天气视口在边框与外壳内边距之内再内缩 10；绘制、模式与命中共用此盒。
pub(in crate::native_ui::render) fn component_area(component: &str, r: Rect, header: f32) -> Rect
{
    if matches!(component, "official.music-control" | "official.weather")
    {
        Rect::new(r.x + 12., r.y + header + 12., (r.width - 24.).max(0.), (r.height - header - 24.).max(0.))
    }
    else
    {
        content_area(r, header)
    }
}

/// 音乐标题行预留折叠按钮和间隔，与正文命中使用同一外框。
pub(super) fn collapse_button(r: Rect) -> Rect { Rect::new(r.right() - 30., r.y + 4., 24., 24.) }

/// 标题栏按钮按旧顺序排列：天气详情在最右，折叠在它左侧，相隔 2 DIP。
pub(super) fn header_buttons(r: Rect, has_details: bool) -> (Rect, Option<Rect>)
{
    let last = collapse_button(r);
    if has_details
    {
        (Rect::new(last.x - 26., last.y, last.width, last.height), Some(last))
    }
    else
    {
        (last, None)
    }
}

/// 组件标题与可见性：绘制与命中共用一份规则，避免两处漂移。
pub(super) fn component_view(p: &ApplicationPreferences, component_id: &str) -> Option<(String, bool)>
{
    Some(match component_id
    {
        "official.local-clock" => ("本地时间".to_string(), p.clock_enabled),
        "official.music-control" => ("音乐控制".to_string(), p.music_enabled),
        "official.weather" => ("天气".to_string(), p.weather_enabled),
        "official.collect-box" => ("收集箱".to_string(), p.collect_enabled),
        "official.debug-test" => ("测试".to_string(), cfg!(debug_assertions) && p.debug_enabled),
        other => (other.to_string(), !p.disabled_plugins.iter().any(|v| v == other)),
    })
}

/// 外壳矩形与标题轨道高度：绘制与命中都用它，保证两边算的是同一个盒子。
pub(super) fn shell_rects(bounds: WorkspaceRect, g: HostGeometry, appearance: Option<&TileAppearance>, collapsed: bool, closed_h: f32) -> (Rect, f32)
{
    let r = local_rect(bounds, g, collapsed.then_some(closed_h));
    let header = if collapsed
    {
        // 页面：收起时标题轨道 = 收起高度 - 4（如收集箱 56 → 52），标题与折叠摘要都画在轨道里。
        (r.height - 4.).max(HEADER.min(r.height))
    }
    else if !appearance.is_some_and(|a| a.title_mode == TileTitleMode::Hover)
    {
        HEADER.min(r.height)
    }
    else
    {
        0.
    };
    (r, header)
}

/// 格子外壳绘制（投影、表面、边框、标题轨道与标题文字）：围栏、组件与门户共用一份几何，
/// 绘制与命中都从这里取同一个格子矩形与标题轨道高度。
///
/// 返回值 =（该块的绘制列表，格子矩形，标题轨道高度）。外壳是每屏都一样的那一半，
/// 所以外框、标题轨道、内容视口与标题文本的清单键也在这里打，导出侧不再复制外壳几何。
pub(in crate::native_ui::render) fn shell_tile(p: &ApplicationPreferences, g: HostGeometry, bounds: WorkspaceRect, title: &str, appearance: Option<&TileAppearance>, collapsed: bool, closed_h: f32, subtitle: Option<&str>, commands_width: f32) -> (DrawList, Rect, f32) { shell_with_commands(p, g, bounds, title, appearance, collapsed, closed_h, subtitle, None, None, commands_width) }

/// 只有已接入标题命令的组件预留按钮位；默认透明与悬停显形共享同一绘制对象。
///
/// `commands_width` 是标题工具列占用的宽度（0 表示没有工具列）：标题文本盒按页面同一网格
/// 扣掉「右内边距 4 + 间距 2 + 工具列宽」，门户外壳因此拿到 6,6.5·466×19 的文本盒。
pub(super) fn shell_with_commands(p: &ApplicationPreferences, g: HostGeometry, bounds: WorkspaceRect, title: &str, appearance: Option<&TileAppearance>, collapsed: bool, closed_h: f32, subtitle: Option<&str>, commands_visible: Option<bool>, detail_enabled: Option<bool>, commands_width: f32) -> (DrawList, Rect, f32)
{
    // 原生主题：外壳三色与装饰都取自主题数据（令牌覆盖内置值）。
    let theme = crate::native_ui::render::theme::resolve(p);
    let fill = theme.palette.resolve_name("--fence-surface").unwrap_or(Color(0x20262894));
    let edge = theme.palette.resolve_name("--fence-border").unwrap_or(Color(0xd2e0e361));
    let text = theme.palette.resolve_name("--fence-text").unwrap_or(Color(0xe8eff0ff));
    let radius = p.corner_radius.min(8) as f32;
    let decor = theme.decor.clone(); // 主题装饰：只影响绘制，不参与几何与命中。
    let (r, header) = shell_rects(bounds, g, appearance, collapsed, closed_h);
    let mut l = DrawList::new();
    // 投影：D2D 没有模糊指令，按模糊半径把颜色折成两层偏心垫层（第一版近似）。
    if let Some((color, blur, offset)) = &decor.shadow
    {
        let alpha = (blur / 32.).clamp(0.08, 0.45) * color.to_unit()[3];
        for (index, spread) in [0f32, 2f32].iter().enumerate()
        {
            let shadow = Rect::new(r.x - spread, r.y + offset - spread, r.width + spread * 2., r.height + spread * 2.);
            l.push(DrawCommand::FillRoundRect { rect: shadow, radius: radius + spread, color: color.with_alpha(alpha * if index == 0 { 0.55 } else { 0.3 }) });
        }
    }
    // 表面：声明切角时用多边形轮廓（圆角用折线近似），否则圆角矩形；渐变优先。
    // 这条指令就是清单里的 `frame`：矩形、底色与圆角都取它实际画的值。
    if let Some(bevel) = decor.bevel
    {
        let outline = surface_outline(r, radius, bevel);
        if let Some((from, to, angle)) = &decor.gradient
        {
            l.push_tagged(crate::native_ui::render::geometry_dump::keys::FRAME, DrawCommand::FillPolygonGradient { points: outline, from: *from, to: *to, angle: *angle });
        }
        else
        {
            l.push_tagged(crate::native_ui::render::geometry_dump::keys::FRAME, DrawCommand::FillPolygon { points: outline, color: decor.fill.unwrap_or(fill) });
        }
    }
    else if let Some((from, to, angle)) = &decor.gradient
    {
        l.push_tagged(crate::native_ui::render::geometry_dump::keys::FRAME, DrawCommand::FillLinearGradient { rect: r, radius, from: *from, to: *to, angle: *angle });
    }
    else
    {
        l.push_tagged(crate::native_ui::render::geometry_dump::keys::FRAME, DrawCommand::FillRoundRect { rect: r, radius, color: decor.fill.unwrap_or(fill) });
    }
    // 扫描线纹理：按行距画 1 DIP 细线，最多 64 条（只装饰表面）。
    if let Some((color, spacing)) = &decor.texture
    {
        let step = spacing.max(1.);
        let mut y = r.y + step;
        let mut count = 0;
        while y < r.bottom() && count < 64
        {
            l.push(DrawCommand::FillRoundRect { rect: Rect::new(r.x + 1., y, (r.width - 2.).max(0.), 1.), radius: 0., color: *color });
            y += step;
            count += 1;
        }
    }
    let inner = Rect::new(r.x + 0.5, r.y + 0.5, (r.width - 1.).max(0.), (r.height - 1.).max(0.));
    let border = decor.border.unwrap_or(edge);
    if let Some(bevel) = decor.bevel
    {
        l.push(DrawCommand::StrokePolygon { points: surface_outline(inner, (radius - 0.5).max(0.), bevel), width: 1., color: border });
    }
    else
    {
        l.push(DrawCommand::StrokeRoundRect { rect: inner, radius: (radius - 0.5).max(0.), width: 1., color: border });
    }
    // 标题轨道与内容视口：页面 `.desktop-tile` 的网格轨道（在 border 1 + padding 1 之内，故内缩 2）。
    // 原生没有独立的轨道绘制指令，这里按轨道常量记成布局盒，导出侧直接用，不再算第二遍。
    let inset = Rect::new(r.x + 2., r.y + 2., (r.width - 4.).max(0.), (r.height - 4.).max(0.));
    let track = header.min(inset.height);
    l.note_box(crate::native_ui::render::geometry_dump::keys::FRAME_HEADER, Rect::new(inset.x, inset.y, inset.width, track));
    l.note_box(crate::native_ui::render::geometry_dump::keys::FRAME_VIEWPORT, Rect::new(inset.x, inset.y + track, inset.width, (inset.height - track).max(0.)));
    if header > 0.
    {
        let size = p.font_size as f32;
        let label: String = appearance.and_then(|a| a.title.as_deref()).unwrap_or(title).into();
        // 标题内边距 4 DIP、字重 650（页面 `.desktop-tile-header` padding: 2px 4px、h2 font-weight: 650）。
        if let Some(rule) = decor.title_rule
        {
            // 标题下细线：只装饰标题轨道底部，不改变轨道高度。
            l.push(DrawCommand::FillRoundRect { rect: Rect::new(r.x + 4., r.y + header - 1., (r.width - 8.).max(0.), 1.), radius: 0., color: rule });
        }
        let weight = decor.title_weight.unwrap_or(650);
        match subtitle
        {
            _ if commands_visible.is_some() =>
            {
                draw_component_header(&mut l, r, track, label, size, weight, text, commands_visible == Some(true), collapsed, g.dpi.scale(), detail_enabled);
            }
            Some(subtitle) if collapsed =>
            {
                // 收起态两行：标题 + 折叠摘要，行距 6（页面 `__text[data-has-subtitle]` 的 gap）。
                let line = size * 1.25;
                let sub_line = 12. * 1.2;
                let top = ((header - (line + 6. + sub_line)) / 2.).max(0.);
                let style = LabelStyle { size, weight, color: text, line_height: line, max_lines: 1, ellipsis: false, align: TextAlign::Start };
                draw_label(Rect::new(r.x + 4., r.y + top, (r.width - 8.).max(0.), line), &label, &style, Some(crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_TITLE), &caption_width).emit(&mut l);
                let subtitle_style = LabelStyle { size: 12., weight: 400, color: text.with_alpha(0.78), line_height: sub_line, max_lines: 1, ellipsis: true, align: TextAlign::Start };
                draw_label(Rect::new(r.x + 4., r.y + top + line + 6., (r.width - 8.).max(0.), sub_line), subtitle, &subtitle_style, None, &caption_width).emit(&mut l);
            }
            _ =>
            {
                // 页面同一网格：标题文本盒 = 左内边距 4 起，右侧扣掉「内边距 4 + 间距 2 + 工具列」；
                // 垂直方向按标题行高在 28 轨道里居中（13px → 6.5 起、19 高）。
                let line = (size * 1.4615).round().min(track.max(0.0));
                // 标题行交给布局求解器：标题占剩余宽、工具列固定宽、间距与内边距取页面值。
                let title_rect = if commands_width > 0.
                {
                    let container = crate::native_ui::render::layout::RowInput { width: inset.width, height: track, padding: crate::native_ui::render::spec::Edges { top: 2., right: 4., bottom: 2., left: 4. }, gap: 2., align: crate::native_ui::render::spec::AlignItems::Center };
                    let children = [crate::native_ui::render::layout::RowChild { width: None, height: line }, crate::native_ui::render::layout::RowChild { width: Some(commands_width), height: 24. }];
                    match crate::native_ui::render::layout::flex_row(&container, &children)
                    {
                        Ok(rects) if !rects.is_empty() => Rect::new(inset.x + rects[0].x, inset.y + rects[0].y, rects[0].width, line),
                        _ => default_title_rect(inset, track, line, commands_width),
                    }
                }
                else
                {
                    default_title_rect(inset, track, line, 0.)
                };
                let style = LabelStyle { size, weight, color: text, line_height: line, max_lines: 1, ellipsis: false, align: TextAlign::Start };
                draw_label(title_rect, &label, &style, Some(crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_TITLE), &caption_width).emit(&mut l);
            }
        }
    }
    (l, r, header)
}

/// 标题文本盒的兜底公式：左内边距 4 起、右侧扣「内边距 4 + 间距 2 + 工具列」，垂直按行高居中。
fn default_title_rect(inset: Rect, track: f32, line: f32, commands_width: f32) -> Rect
{
    let x = inset.x + 4.;
    let right = inset.x + inset.width - 4. - if commands_width > 0. { 2. + commands_width } else { 0. };
    let y = inset.y + (track - line).max(0.) / 2.;
    Rect::new(x, y, (right - x).max(0.), line)
}

/// 固定与悬浮标题使用相同文本盒与命令槽；只对命令组整体施加透明度。
pub(super) fn draw_component_header(l: &mut DrawList, r: Rect, track: f32, label: String, size: f32, weight: u16, text: Color, visible: bool, collapsed: bool, scale: f32, detail_enabled: Option<bool>)
{
    let (button, detail) = header_buttons(r, detail_enabled.is_some());
    let height = (size * 1.45).round();
    let style = LabelStyle { size, weight, color: text, line_height: height, max_lines: 1, ellipsis: false, align: TextAlign::Start };
    draw_label(Rect::new(r.x + 6., r.y + 2. + (track - height) / 2., (button.x - r.x - 8.).max(0.), height), &label, &style, Some(crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_TITLE), &caption_width).emit(l);
    l.push(DrawCommand::PushOpacity { opacity: if visible { 1. } else { 0. } });
    let commands = Rect::new(button.x, button.y, if detail.is_some() { 50. } else { 24. }, button.height);
    l.push_tagged("frame.header.commands", DrawCommand::PushClip { rect: commands });
    if let Some(detail) = detail
    {
        let color = if detail_enabled == Some(true) { text } else { text.with_alpha(0.5) };
        l.push(DrawCommand::Image { rect: Rect::new(detail.x + 4., detail.y + 4., 16., 16.), image: crate::native_ui::render::music_tile::detail_icon(color, scale) });
    }
    l.note_rounded_box("frame.header.collapse", button, 3.);
    l.push(DrawCommand::Image { rect: Rect::new(button.x + 4., button.y + 4., 16., 16.), image: crate::native_ui::render::music_tile::collapse_icon(collapsed, text, scale) });
    l.push(DrawCommand::PopClip);
    l.push(DrawCommand::PopOpacity);
}

/// 带切角的表面轮廓：左上与右下各削 45° 切角，另外两角用折线近似圆角（顺时针）。
fn surface_outline(rect: Rect, radius: f32, bevel: f32) -> Vec<(f32, f32)>
{
    let (x0, y0, x1, y1) = (rect.x, rect.y, rect.right(), rect.bottom());
    let r = radius.min(rect.width / 2.).min(rect.height / 2.).max(0.);
    let b = bevel.min(rect.width / 2.).min(rect.height / 2.).max(0.);
    let mut points = Vec::with_capacity(20);
    points.push((x0, y0 + b));
    points.push((x0 + b, y0));
    push_arc(&mut points, x1 - r, y0 + r, r, -std::f32::consts::FRAC_PI_2, 0.);
    points.push((x1, y1 - b));
    points.push((x1 - b, y1));
    push_arc(&mut points, x0 + r, y1 - r, r, std::f32::consts::FRAC_PI_2, std::f32::consts::PI);
    points
}

/// 把一段圆弧拆成折线点（6 段足够贴合 4–8 DIP 圆角）。
fn push_arc(points: &mut Vec<(f32, f32)>, cx: f32, cy: f32, radius: f32, from: f32, to: f32)
{
    const STEPS: usize = 6;
    for step in 0..=STEPS
    {
        let angle = from + (to - from) * step as f32 / STEPS as f32;
        points.push((cx + radius * angle.cos(), cy + radius * angle.sin()));
    }
}

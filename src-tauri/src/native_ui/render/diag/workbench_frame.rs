//! 开发工作台的内存单帧：从正式夹具装配绘制与命中，交同一个 Painter 光栅化。不开窗、不写文件。
use super::*;
use crate::native_ui::render::{
    host::Devices,
    painter::Painter,
    workspace_scene::{self, intersect},
};
use windows::Win32::Graphics::{
    Direct2D::{Common::*, *},
    DirectWrite::*,
    Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM,
};

/// 窗口线程持有 COM 单元；尺寸为 DIP，返回紧排、从上到下的预乘 BGRA 像素。空覆盖值保留夹具默认值。
pub fn workbench_frame(component: &str, state: &str, width: u32, height: u32, theme: &str, dpi: f64, accent: &str, title: &str, overlays: u8) -> Result<Vec<u8>, String>
{
    if !(1..=1920).contains(&width) || !(1..=1080).contains(&height) || !(0.5..=10.).contains(&dpi) || !matches!(theme, "dark" | "light")
    {
        return Err("预览尺寸、DPI 或主题无效".into());
    }
    let size = D2D_SIZE_U { width: (f64::from(width) * dpi).round() as u32, height: (f64::from(height) * dpi).round() as u32 };
    if u64::from(size.width) * u64::from(size.height) > 16_777_216
    {
        return Err("单帧超过 1600 万像素，请缩小尺寸或 DPI".into());
    }
    let contract: Value = serde_json::from_str(CONTRACT).map_err(|e| e.to_string())?;
    let states = screen_states(&contract["矩阵"]["屏幕"][component])?;
    if !states.iter().any(|s| s == state) || component == "fence" && !matches!(state, "展开" | "折叠" | "选中")
    {
        return Err(format!("无正式夹具：{component}/{state}"));
    }
    let mut prefs = fixture_preferences(theme);
    if !accent.is_empty()
    {
        if accent.len() != 7 || !accent.starts_with('#') || !accent.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
        {
            return Err("强调色须为 #RRGGBB".into());
        }
        prefs.desktop_appearance.accent_color = accent.into();
    }
    let geometry = host_geometry(dpi);
    let mut snapshot = fixture_snapshot(component, state, WorkspaceRect { left: 0., top: 0., width: width.into(), height: height.into() });
    let (mut content, titles) = fixture_content(component, state)?;
    if !title.is_empty()
    {
        if let Some(data) = content.as_mut() { data.override_fixture_sample(component, instance_id(component), title); }
        if let Some(portal) = snapshot.folder_portals.first_mut()
        {
            portal.appearance.title = Some(title.into());
        }
        else if let Some(fence) = snapshot.fences.first_mut()
        {
            fence.title = title.into();
            // 成员名称也是合成身份，输入与已有成员同名时交换位置，保留唯一身份与选中语义。
            if let Some(index) = fence.members.iter().position(|member| member == title) { fence.members.swap(0, index); }
            else if let Some(member) = fence.members.first_mut() { *member = title.into(); }
        }
        else
        {
            snapshot.tile_appearances.entry(format!("component:{}", instance_id(component))).or_default().title = Some(title.into());
        }
    }
    let block = workspace_scene::scene_blocks(&snapshot, &prefs, MONITOR, geometry, content.as_ref(), titles.as_ref(), None, None, None, &crate::native_ui::render::ui_params::UiParams::load(&prefs)).pop().ok_or("正式夹具没有产生绘制块")?;
    let mut list = if (component, state) == ("fence", "选中")
    {
        draw_selected_fixture(&snapshot, &prefs, geometry)
    }
    else
    {
        block.list.clone()
    };
    let mut painter = Painter::new().map_err(|e| format!("DirectWrite 初始化失败：{e}"))?;
    let mut overlay = DrawList::new();
    if overlays & (1 | 16) != 0
    {
        let specs = screen_specs(contract["屏幕"].as_object().ok_or("夹具缺少屏幕清单")?, component)?;
        let elements = elements_for(&list, &specs);
        let rect = |r: GeometryRect| Rect::new(r.x as f32, r.y as f32, r.width as f32, r.height as f32);
        if overlays & 1 != 0
        {
            for r in elements.iter().filter_map(|e| e.rect)
            {
                outline(&mut overlay, rect(r), Color(0x36d4ffff));
            }
        }
        if overlays & 16 != 0
        {
            let first = |key: &str| elements.iter().find(|e| e.key == key).and_then(|e| e.rect).map(rect);
            // 标题真实左内距，以及本场景存在的同排相邻控件间距，均按语义几何相减。
            if let (Some(header), Some(title)) = (first(keys::FRAME_HEADER), first(keys::FRAME_HEADER_TITLE))
            {
                ruler(&mut overlay, header.x, title.x, header.bottom() - 2.);
            }
            for (left, right) in [(keys::PORTAL_ITEM_ICON, keys::PORTAL_ITEM_NAME), (keys::MUSIC_ARTWORK, keys::MUSIC_METADATA)]
            {
                if let (Some(a), Some(b)) = (first(left), first(right))
                    && a.y < b.bottom()
                    && b.y < a.bottom()
                {
                    ruler(&mut overlay, a.right(), b.x, a.y.max(b.y) + 2.);
                }
            }
        }
    }
    if overlays & 4 != 0
    {
        for target in fixture_hits::targets(component, &block, content.as_ref(), &prefs, &snapshot, geometry)
        {
            outline(&mut overlay, target.visible, Color(0x51ee83ff));
        }
    }
    if overlays & (2 | 8) != 0
    {
        for cmd in list.commands()
        {
            match cmd
            {
                DrawCommand::PushClip { rect } =>
                {
                    if overlays & 2 != 0
                    {
                        outline(&mut overlay, *rect, Color(0xff8d38ff));
                    }
                    overlay.push(cmd.clone());
                }
                DrawCommand::PopClip => overlay.push(cmd.clone()),
                _ if overlays & 8 != 0 => line_boxes(&mut overlay, &mut painter, cmd).map_err(|e| format!("DirectWrite 行盒度量失败：{e}"))?,
                _ => (),
            }
        }
    }
    list.append(&overlay);
    rasterize(&list, geometry.dpi, size, &mut painter).map_err(|e| format!("D2D 离屏绘制失败：{e}"))
}

/// 标注不参与正式布局、命中或后续标注的度量。
fn outline(list: &mut DrawList, rect: Rect, color: Color)
{
    if rect.width > 0. && rect.height > 0.
    {
        list.push(DrawCommand::StrokeRoundRect { rect, radius: 0., width: 1., color });
    }
}
fn ruler(list: &mut DrawList, left: f32, right: f32, y: f32)
{
    let gap = right - left;
    if gap < 0.
    {
        return;
    }
    let color = Color(0xffe051ff);
    for rect in [Rect::new(left, y, gap, 1.), Rect::new(left, y - 2., 1., 5.), Rect::new(right, y - 2., 1., 5.)]
    {
        list.push(DrawCommand::FillRoundRect { rect, radius: 0., color });
    }
    list.push(DrawCommand::Caption { rect: Rect::new(left, y + 2., 86., 18.), text: format!("{gap:.1} DIP"), size: 11., weight: 650, color, align: crate::native_ui::render::TextAlign::Start });
}

/// 按真实行的 UTF-16 范围从 DWrite 查询排列后的矩形；双向文本的多个片段合并成该行的范围。
fn line_boxes(out: &mut DrawList, painter: &mut Painter, cmd: &DrawCommand) -> windows::core::Result<()>
{
    let (r, text, size, weight, align, limit, caption, tabular) = match cmd
    {
        DrawCommand::Text { rect, text, size, weight, align, max_lines, .. } => (rect, text, size, weight, align, *max_lines, false, false),
        DrawCommand::Caption { rect, text, size, weight, align, .. } | DrawCommand::CenteredCaption { rect, text, size, weight, align, .. } => (rect, text, size, weight, align, 1, true, false),
        DrawCommand::TabularCaption { rect, text, size, weight, align, .. } => (rect, text, size, weight, align, 1, true, true),
        _ => return Ok(()),
    };
    if text.is_empty() || r.width <= 0. || r.height <= 0.
    {
        return Ok(());
    }
    let layout = painter.fixture_text_layout(text, *size, *weight, *align, *r, caption, tabular)?;
    let mut metrics = DWRITE_TEXT_METRICS::default();
    unsafe {
        layout.GetMetrics(&mut metrics)?;
    }
    let mut lines = vec![DWRITE_LINE_METRICS::default(); metrics.lineCount as usize];
    let mut count = 0;
    unsafe {
        layout.GetLineMetrics(Some(&mut lines), &mut count)?;
    }
    let mut start = 0;
    for line in lines.iter().take(count as usize).take(if limit == 0 { usize::MAX } else { usize::from(limit) })
    {
        let length = line.length.saturating_sub(line.newlineLength as u32);
        if length > 0
        {
            let mut boxes = vec![DWRITE_HIT_TEST_METRICS::default(); metrics.maxBidiReorderingDepth.max(1) as usize];
            let mut used = 0;
            let measure = |boxes: &mut [DWRITE_HIT_TEST_METRICS], used: &mut u32| unsafe { layout.HitTestTextRange(start, length, r.x, r.y, Some(boxes), used) };
            let result = measure(&mut boxes, &mut used);
            if result.is_err() && used as usize > boxes.len()
            {
                boxes.resize(used as usize, Default::default());
                measure(&mut boxes, &mut used)?;
            }
            else
            {
                result?;
            }
            let mut bounds: Option<(f32, f32, f32, f32)> = None;
            for m in boxes.iter().take(used as usize)
            {
                let next = (m.left, m.top, m.left + m.width, m.top + m.height);
                bounds = Some(bounds.map_or(next, |(l, t, r, b)| (l.min(next.0), t.min(next.1), r.max(next.2), b.max(next.3))));
            }
            if let Some((l, t, right, b)) = bounds
                && let Some(visible) = intersect(Rect::new(l, t, right - l, b - t), *r)
            {
                outline(out, visible, Color(0xf371edff));
            }
        }
        start += line.length;
    }
    Ok(())
}

#[cfg(test)]
mod tests
{
    use super::*;

    /// 强制换行、右对齐和不等宽的两行一起检查：传入的 240 DIP 文本框绝不能作为任一行的替身。
    #[test]
    fn measured_lines_follow_text_and_alignment()
    {
        let _com = crate::native_ui::render::host::ComApartment::enter().unwrap();
        let mut p = Painter::new().unwrap();
        let mut out = DrawList::new();
        let cmd = DrawCommand::Text { rect: Rect::new(10., 15., 240., 100.), text: "i\nMMMM".into(), size: 16., weight: 400, color: Color(0xffffffff), align: crate::native_ui::render::TextAlign::End, max_lines: 2 };
        line_boxes(&mut out, &mut p, &cmd).unwrap();
        let [DrawCommand::StrokeRoundRect { rect: a, .. }, DrawCommand::StrokeRoundRect { rect: b, .. }] = out.commands()
        else
        {
            panic!("期望恰好两个真实行盒");
        };
        assert!(a.width < b.width && b.width < 240. && a.x > b.x && b.y > a.y);
        assert!((a.right() - b.right()).abs() < 1.);
    }
}

/// 同设备 TARGET → CPU_READ 位图，逐行去掉驱动 pitch；只返回当前帧的预乘像素。
fn rasterize(list: &DrawList, dpi: DpiScale, size: D2D_SIZE_U, painter: &mut Painter) -> windows::core::Result<Vec<u8>>
{
    let devices = Devices::new()?;
    let ctx = &devices.context;
    let mut props = D2D1_BITMAP_PROPERTIES1 { pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED }, dpiX: dpi.dpi as f32, dpiY: dpi.dpi as f32, bitmapOptions: D2D1_BITMAP_OPTIONS_TARGET, ..Default::default() };
    unsafe {
        let bitmap = ctx.CreateBitmap(size, None, 0, &props)?;
        ctx.SetTarget(&bitmap);
        ctx.BeginDraw();
        ctx.Clear(Some(&D2D1_COLOR_F::default()));
        let result = painter.paint(ctx, list, dpi, None);
        let end = ctx.EndDraw(None, None);
        ctx.SetTarget(None);
        result?;
        end?;
        props.bitmapOptions = D2D1_BITMAP_OPTIONS_CPU_READ | D2D1_BITMAP_OPTIONS_CANNOT_DRAW;
        let staging = ctx.CreateBitmap(size, None, 0, &props)?;
        staging.CopyFromBitmap(None, &bitmap, None)?;
        let row = size.width as usize * 4;
        let mut pixels = Vec::with_capacity(row * size.height as usize);
        let mapped = staging.Map(D2D1_MAP_OPTIONS_READ)?;
        for y in 0..size.height as usize
        {
            pixels.extend_from_slice(std::slice::from_raw_parts(mapped.bits.add(y * mapped.pitch as usize), row));
        }
        staging.Unmap()?;
        Ok(pixels)
    }
}

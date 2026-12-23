//! 夹具文字不变量：只读指令自己的文字盒，不把滚动视口裁剪当成标签缺陷。
use crate::native_ui::render::{draw::{DrawCommand, DrawList}, geometry_dump::keys, host::ComApartment, painter::Painter};
use windows::Win32::Graphics::DirectWrite::{DWRITE_LINE_METRICS, DWRITE_TEXT_METRICS};

/// 使用当前界面字体和 DirectWrite 整形，不读窗口、不创建 GPU 资源。
pub(super) fn check_text(list: &DrawList) -> Result<(), String>
{
    let _apt = ComApartment::enter().map_err(|e| format!("文字检查进入 COM 单元失败：{e}"))?;
    let mut painter = Painter::new().map_err(|e| format!("文字检查初始化 DirectWrite 失败：{e}"))?;
    let mut issues = Vec::new();
    for (index, cmd) in list.commands().iter().enumerate()
    {
        let (rect, text, size, weight, align, limit, caption, tabular) = match cmd
        {
            DrawCommand::Text { rect, text, size, weight, align, max_lines, .. } if *max_lines > 0 => (rect, text, size, weight, align, *max_lines, false, false),
            DrawCommand::Caption { rect, text, size, weight, align, .. } | DrawCommand::CenteredCaption { rect, text, size, weight, align, .. } => (rect, text, size, weight, align, 1, true, false),
            DrawCommand::TabularCaption { rect, text, size, weight, align, .. } => (rect, text, size, weight, align, 1, true, true),
            // 普通不限行正文没有标签契约，允许换行或只显示一段。
            _ => continue,
        };
        if text.trim().is_empty() { continue; }
        let tag = list.tag_at(index);
        let key = format!("{}（指令 #{index}，{:?}）", tag.unwrap_or("文字"), text.chars().take(24).collect::<String>());
        if !(rect.width > 0. && rect.height > 0.)
        {
            issues.push(format!("{key} 标签没有可用文字盒：{}×{} DIP", rect.width, rect.height));
            continue;
        }
        let error = |e| format!("{key} DirectWrite 度量失败：{e}");
        let mut layout = painter.fixture_text_layout(text, *size, *weight, *align, *rect, caption, tabular).map_err(error)?;
        let mut metrics = DWRITE_TEXT_METRICS::default();
        unsafe { layout.GetMetrics(&mut metrics) }.map_err(error)?;
        if !caption && metrics.lineCount > u32::from(limit)
        {
            let mut lines = vec![DWRITE_LINE_METRICS::default(); metrics.lineCount as usize];
            let mut count = 0;
            unsafe { layout.GetLineMetrics(Some(&mut lines), &mut count) }.map_err(error)?;
            let visible = &lines[..usize::from(limit)];
            let units: usize = visible.iter().map(|line| line.length as usize).sum();
            // 长度是 UTF-16 码元而非 Rust 字节；隐藏行末尾的省略号不算可见。
            let prefix = String::from_utf16(&text.encode_utf16().take(units).collect::<Vec<_>>()).map_err(|e| format!("{key} 可见行边界无效：{e}"))?;
            if tag == Some(keys::FENCE_ITEM_NAME) && limit == 2 && !prefix.trim_end().ends_with('…')
            {
                issues.push(format!("{key} 实排 {} 行，只显示两行但末行没有省略号", metrics.lineCount));
            }
            // 整行被隐藏不等于裁半字。只检查绘制器实际保留的行，并沿用其裁剪高度。
            let mut clip = *rect;
            clip.height = clip.height.min(visible.iter().map(|line| line.height).sum());
            layout = painter.fixture_text_layout(prefix.trim_end_matches(['\r', '\n']), *size, *weight, *align, clip, false, false).map_err(error)?;
        }
        // 行框留白可以超出；只有实际字形墨迹越过自己的裁剪边界才报错。
        // 容差按字号给出：正常字形的抗锯齿边缘会超出 em 盒 0.5–1 DIP（肉眼不可见），
        // 而「被裁半个字」是几 DIP 以上，用 8% 字号且不小于 1 DIP 区分两者。
        let ink = unsafe { layout.GetOverhangMetrics() }.map_err(error)?;
        let tolerance = (size * 0.08).max(1.0);
        if ink.left.max(ink.right).max(ink.top).max(ink.bottom) > tolerance
        {
            issues.push(format!("{key} 标签裁字：墨迹越出文字盒（左/上/右/下 {:.2}/{:.2}/{:.2}/{:.2} DIP，容差 {tolerance:.2}）", ink.left.max(0.), ink.top.max(0.), ink.right.max(0.), ink.bottom.max(0.)));
        }
    }
    if issues.is_empty() { Ok(()) } else { Err(issues.join("\n")) }
}

#[cfg(test)]
mod tests
{
    use super::*;
    use crate::native_ui::render::draw::{Color, Rect, TextAlign};

    fn sample(key: &str, text: &str, height: f32, limit: u16) -> DrawList
    {
        let mut list = DrawList::default();
        list.push_tagged(key, DrawCommand::Text { rect: Rect::new(0., 0., 200., height), text: text.into(), size: 20., weight: 400, align: TextAlign::Start, color: Color(0xffffffff), max_lines: limit });
        list
    }

    #[test]
    fn reports_ink_clipped_by_label_not_by_scroll_viewport()
    {
        let err = check_text(&sample("test.label", "标签", 8., 1)).unwrap_err();
        assert!(err.contains("test.label") && err.contains("裁字"), "{err}");
        let mut list = DrawList::default();
        list.push(DrawCommand::PushClip { rect: Rect::new(0., 8., 200., 8.) });
        list.append(&sample("test.label", "标签", 80., 1));
        list.push(DrawCommand::PopClip);
        check_text(&list).unwrap();
    }

    #[test]
    fn a_system_trimmed_caption_is_not_a_cut_glyph()
    {
        let mut list = DrawList::default();
        list.push_tagged("test.caption", DrawCommand::Caption { rect: Rect::new(0., 0., 72., 60.), text: "完整标题比文字盒宽得多".into(), size: 20., weight: 400, align: TextAlign::Start, color: Color(0xffffffff) });
        check_text(&list).unwrap();
    }

    #[test]
    fn requires_ellipsis_on_visible_line_only_for_contracted_overflow()
    {
        let name = keys::FENCE_ITEM_NAME;
        let text = "甲\n乙\n丙…";
        let err = check_text(&sample(name, text, 100., 2)).unwrap_err();
        assert!(err.contains(name) && err.contains("末行没有省略号"), "{err}");
        check_text(&sample(name, "甲\n乙", 100., 2)).unwrap();
        check_text(&sample(name, "甲\n乙…\n丙", 100., 2)).unwrap();
        check_text(&sample("preview.body", text, 100., 2)).unwrap();
    }
}

//! 从当前收集项内容生成独立预览并离屏光栅化，不读取已发布帧或卡片图层。
use super::*;
use crate::native_ui::render::content::{CollectRow, collect_cell_preview_list, collect_row_with_thumb, rasterize_collect_preview};
use crate::native_ui::render::draw::ImageRef;

pub(super) fn collect_snapshot(rt: &IslandRuntime, name: &str, press: (f32, f32)) -> Option<(ImageRef, (i32, i32))>
{
    if rt.geometry.state != IslandState::Expanded || rt.motion.is_some()
    {
        return None;
    }
    let (card_index, item_index) = rt.config.cards.iter().enumerate().find_map(|(card_index, card)|
    {
        let cards::Body::Collect { items, .. } = &card.body
        else
        {
            return None;
        };
        items.iter().position(|(item, _)| item.available && item.name == name).map(|item_index| (card_index, item_index))
    })?;
    let card = &rt.config.cards[card_index];
    let card_rect = *rt.geometry.cards.get(card_index)?;
    let body = card.body_box(card_rect);
    let cards::Body::Collect { items, limit } = &card.body
    else
    {
        return None;
    };
    let cell = cards::collect_rects(items, if card.folded { *limit } else { 50 }).get(item_index).copied()?;
    let bounds = Rect::new(body.x + cell.x, body.y + cell.y, cell.width, cell.height);
    let (item, image) = &items[item_index];
    let row = collect_row_with_thumb(item, image.clone());
    let text = rt.theme.palette.resolve_name("--fence-text").unwrap_or(Color::rgba(0xe8, 0xef, 0xf0, 0xff));
    // 输入回调与设备所有者同一 STA，重放发生于两次光栅提交之间。
    rasterize_collect_preview(unsafe { &mut *rt.painter }, unsafe { &*rt.devices }, bounds, press, rt.dpi, |local| {
        collect_cell_preview_list(&row, local, &rt.theme, text, 12., 11.)
    })
}

#[test]
fn independent_collect_preview_ignores_published_pixels_and_keeps_grab_and_dpi()
{
    let _apartment = ComApartment::enter().unwrap();
    let devices = Devices::with_driver(windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_WARP).unwrap();
    let mut painter = Painter::new().unwrap();
    let theme = crate::native_ui::render::theme::NativeTheme { palette: crate::native_ui::render_tree::TokenPalette::dark(), dark: true, item_text_shadow: true, menu: crate::native_ui::render::theme::MenuColors::builtin(true, Color::rgba(0, 0, 0, 255)), decor: Default::default(), ui: Default::default() };
    let row = CollectRow { title: String::new(), summary: String::new(), source: None, image: None };
    let bounds = Rect::new(10., 24., 40., 20.);
    let press = (16., 28.);
    // 已发布表面里的洋红底与蓝块不属于预览输入；预览只含自己的圆角底板和这一条内容。
    let mut published = DrawList::new();
    published.push(DrawCommand::FillRoundRect { rect: Rect::new(0., 0., 320., 200.), radius: 0., color: Color(0xff00ffff) });
    for (dpi, w, h, grab) in [(96, 40, 20, (6, 4)), (144, 60, 30, (9, 6))]
    {
        let dpi = DpiScale::new(dpi);
        let (image, offset) = rasterize_collect_preview(&mut painter, &devices, bounds, press, dpi, |local| {
            collect_cell_preview_list(&row, local, &theme, Color::rgba(0xe8, 0xef, 0xf0, 255), 12., 11.)
        }).unwrap();
        assert_eq!((image.width(), image.height(), offset), (w, h, grab));
        let pixels = image.pixels().to_vec();
        let center = ((h as usize / 2) * w as usize + w as usize / 2) * 4;
        let bgra = &pixels[center..center + 4];
        assert!(bgra[3] > 230, "预览自带近不透明底板：{bgra:?}");
        assert_ne!(bgra, &[255, 0, 255, 255], "不能混入已发布表面的洋红底：{bgra:?}");
        // 返回位图已冻结：改了预览内容再生成，旧像素不变。
        let changed_row = CollectRow { title: "新内容".into(), summary: "新摘要".into(), source: None, image: None };
        let (changed, _) = rasterize_collect_preview(&mut painter, &devices, bounds, press, dpi, |local| {
            collect_cell_preview_list(&changed_row, local, &theme, Color::rgba(0xe8, 0xef, 0xf0, 255), 12., 11.)
        }).unwrap();
        assert_ne!(changed.pixels(), pixels.as_slice());
        assert_eq!(image.pixels(), pixels.as_slice());
        assert!(!published.commands().is_empty());
        eprintln!("independent_collect_preview dpi={} bgra={}x{} offset={offset:?} bytes={}", dpi.dpi, w, h, pixels.len());
    }
    assert!(rasterize_collect_preview(&mut painter, &devices, bounds, (9., 24.), DpiScale::new(96), |local| {
        collect_cell_preview_list(&row, local, &theme, Color::rgba(0xe8, 0xef, 0xf0, 255), 12., 11.)
    }).is_none(), "指针不在条目边界内不生成预览");
}

#[test]
fn image_cell_preview_uses_card_layout_without_right_crop()
{
    let theme = crate::native_ui::render::theme::NativeTheme { palette: crate::native_ui::render_tree::TokenPalette::dark(), dark: true, item_text_shadow: true, menu: crate::native_ui::render::theme::MenuColors::builtin(true, Color::rgba(0, 0, 0, 255)), decor: Default::default(), ui: Default::default() };
    let bounds = Rect::new(4., 6., 72., 48.);
    let source = crate::backend::platform::windows::shell_image::ShellImage { width: 300, height: 200, bgra: vec![128; 300 * 200 * 4], data_url: String::new() };
    let row = CollectRow { title: "照片".into(), summary: "图片".into(), source: Some(crate::native_ui::render::content::CollectSource::Image("照片.png".into())), image: Some(ImageRef::new(std::sync::Arc::new(source))) };
    let list = collect_cell_preview_list(&row, bounds, &theme, Color::rgba(0xe8, 0xef, 0xf0, 255), 12., 11.);
    let (mut backdrop, mut clip, mut target) = (None, None, None);
    for command in list.commands()
    {
        match command
        {
            DrawCommand::FillRoundRect { rect, radius, .. } if *rect == bounds && *radius == 6. => backdrop = Some(*rect),
            DrawCommand::PushClip { rect } => clip = Some(*rect),
            DrawCommand::Image { rect, .. } => target = Some(*rect),
            _ =>
            {}
        }
    }
    let (clip, target) = (clip.expect("图片格必须有裁剪"), target.expect("图片格必须绘制缩略图"));
    assert_eq!(backdrop, Some(bounds), "图片格先画自有圆角底板");
    assert!(clip.x >= bounds.x && clip.right() <= bounds.right() && clip.y >= bounds.y && clip.bottom() <= bounds.bottom(), "裁剪留在单元格边界内：{clip:?}");
    assert!(target.x >= bounds.x && target.right() <= bounds.right() + 0.001 && target.y >= bounds.y && target.bottom() <= bounds.bottom() + 0.001, "3:2 缩略图不得从右侧越界裁切：{target:?}");
    assert!(target.width >= bounds.width - 6. && target.height >= bounds.height - 6., "图片格应铺满底板而不是套用桌面左图槽：{target:?}");
    assert!((target.x + target.width / 2. - (bounds.x + bounds.width / 2.)).abs() < 0.001 && (target.y + target.height / 2. - (bounds.y + bounds.height / 2.)).abs() < 0.001, "单元格内居中");
    let missing = CollectRow { image: None, ..row };
    let placeholder = collect_cell_preview_list(&missing, bounds, &theme, Color::rgba(0xe8, 0xef, 0xf0, 255), 12., 11.);
    assert!(placeholder.commands().iter().any(|command| matches!(command, DrawCommand::Caption { text, rect, align: TextAlign::Center, .. } if text == "暂无缩略图" && rect.right() <= bounds.right())), "缩略图未就绪时在格内显示占位");
    let text_row = CollectRow { title: "标题".into(), summary: "摘要".into(), source: None, image: None };
    let text = collect_cell_preview_list(&text_row, bounds, &theme, Color::rgba(0xe8, 0xef, 0xf0, 255), 12., 11.);
    assert_eq!(text.commands().iter().filter(|command| matches!(command, DrawCommand::Caption { .. })).count(), 2, "整行格保留标题与单行摘要");
    assert!(text.commands().iter().all(|command| !matches!(command, DrawCommand::Image { .. })), "整行格不请求图片");
}

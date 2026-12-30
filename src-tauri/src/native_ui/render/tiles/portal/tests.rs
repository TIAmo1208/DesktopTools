use super::*;

/// 固定测量：全角 1em、ASCII 0.55em，避免单测依赖系统字体。
fn measure(text: &str, size: f32, _weight: u16) -> f32 { text.chars().map(|character| if (character as u32) > 0x2E80 { size } else { size * 0.55 }).sum() }

fn view(state: PortalState, items: usize) -> PortalView
{
    let items = (0..items).map(|index| PortalItem { name: format!("素材文件 {index}.pdf"), is_dir: index % 4 == 0 }).collect::<Vec<_>>();
    let icon_facts = items.iter().map(|item| PortalIconFact { path: format!("C:\\资料\\{}", item.name), modified_unix: Some(item.name.len() as u64) }).collect();
    PortalView { root: "C:\\资料".into(), current: "C:\\资料".into(), breadcrumb: vec![Breadcrumb { label: "资料".into(), path: "C:\\资料".into() }], items, icon_facts, state, error: None, selected: None, hover: None, view: PortalViewMode::List }
}

/// 同一图标槽优先使用 Shell 位图，无位图时仍绘制内置文件夹；文件行保持不变。
#[test]
fn folders_use_shell_icon_without_changing_file_rows_or_geometry()
{
    use crate::native_ui::render::{draw::ImageRef, geometry_dump::keys};
    let view = view(PortalState::Ready, 2);
    let layout = layout_with(&view, Rect::new(0., 0., 300., 280.), 0., 13., measure);
    let style = PortalStyle { text: Color(0xffffffff), accent: Color(0x2266ffff), dark: true, row: Default::default() };
    let image = ImageRef::new(std::sync::Arc::new(crate::backend::platform::windows::shell_image::ShellImage { width: 1, height: 1, bgra: vec![0, 0, 0, 255], data_url: String::new() }));
    let icons = |image: Option<&ImageRef>| {
        let mut list = DrawList::new();
        draw_with_folder_icon(&mut list, &view, &layout, &style, image, "", &mut Default::default(), std::time::Instant::now());
        list.commands().iter().enumerate().filter(|(index, _)| list.tag_at(*index) == Some(keys::PORTAL_ITEM_ICON)).map(|(_, cmd)| cmd.clone()).collect::<Vec<_>>()
    };
    let fallback = icons(None);
    let shell = icons(Some(&image));
    assert!(matches!(fallback[0], DrawCommand::FillRoundRect { rect, .. } if rect == layout.rows[0].icon));
    assert!(matches!(shell[0], DrawCommand::Image { rect, .. } if rect == Rect::new(layout.rows[0].icon.x, layout.rows[0].icon.y - 2., 16., 16.)), "系统文件夹图标按 16 DIP 方形居中");
    assert_eq!(fallback[1], shell[1]);
}

/// 列表与平铺读同一份图标事实：两次绘制传给提供者的路径、类型与修改时间一致，不各造一份。
#[test]
fn list_and_tile_views_read_the_same_icon_facts()
{
    use crate::native_ui::render::draw::ImageRef;
    struct Counting
    {
        calls: std::cell::RefCell<Vec<(String, bool, Option<u64>)>>,
        image: ImageRef,
    }
    impl crate::native_ui::render::thumbs::PortalIconProvider for Counting
    {
        fn item_icon(&self, path: &str, is_dir: bool, modified_unix: Option<u64>, _pixels: i32) -> Option<ImageRef>
        {
            self.calls.borrow_mut().push((path.to_string(), is_dir, modified_unix));
            Some(self.image.clone())
        }
    }
    let style = PortalStyle { text: Color(0xffffffff), accent: Color(0x2266ffff), dark: true, row: Default::default() };
    let image = ImageRef::new(std::sync::Arc::new(crate::backend::platform::windows::shell_image::ShellImage { width: 1, height: 1, bgra: vec![0, 0, 0, 255], data_url: String::new() }));
    let mut seen = Vec::new();
    for mode in [PortalViewMode::List, PortalViewMode::Tile]
    {
        let mut view = view(PortalState::Ready, 6);
        view.view = mode;
        let layout = layout_with(&view, Rect::new(0., 0., 300., 280.), 0., 13., measure);
        let provider = Counting { calls: std::cell::RefCell::new(Vec::new()), image: image.clone() };
        let mut list = DrawList::new();
        draw_with_folder_icon(&mut list, &view, &layout, &style, Some(&provider), "", &mut Default::default(), std::time::Instant::now());
        let calls = provider.calls.into_inner();
        assert!(!calls.is_empty(), "两种视图都应取图标");
        for (path, is_dir, modified) in &calls
        {
            let fact = view.icon_facts.iter().find(|fact| &fact.path == path).expect("图标路径必须来自视图的图标事实");
            assert_eq!(*modified, fact.modified_unix);
            assert!(view.items.iter().any(|item| item.is_dir == *is_dir));
        }
        seen.push(calls);
    }
    for (path, is_dir, modified) in &seen[0]
    {
        assert!(seen[1].iter().any(|call| call.0 == *path && call.1 == *is_dir && call.2 == *modified), "平铺与列表对同一条目使用同一份路径/修改时间");
    }
}

/// 内容盒与导航按旧视口几何：480×360 的格子 → 内容 476×328、导航 3,31·474×28。
#[test]
fn geometry_matches_reference_boxes()
{
    let tile = Rect::new(0.0, 0.0, 480.0, 360.0);
    let content = content_box(tile, 28.0);
    assert_eq!(content, Rect::new(2.0, 30.0, 476.0, 328.0), "门户内容盒 = 内容视口");
    let layout = layout_with(&view(PortalState::Ready, 18), content, 0.0, 13.0, measure);
    assert_eq!(layout.nav, Rect::new(3.0, 31.0, 474.0, 28.0), "导航轨道");
    assert_eq!(layout.back, Rect::new(7.0, 32.5, 30.0, 25.0), "上一级按钮");
    assert_eq!(layout.root, Rect::new(39.0, 32.5, 30.0, 25.0), "根目录按钮");
    assert_eq!(layout.scroll_area, Rect::new(3.0, 59.0, 474.0, 298.0), "独立滚动区");
    assert_eq!(layout.row_height, 29.0, "13px 行高 19 + 内边距 8 + 边框 2");
    let items = layout.items.expect("有内容必须有列表盒");
    assert_eq!(items, Rect::new(11.0, 67.0, 458.0, 522.0), "列表盒（18 × 29）");
    let first = &layout.rows[0];
    assert_eq!(first.rect, Rect::new(11.0, 67.0, 458.0, 29.0), "首行");
    assert_eq!(first.icon, Rect::new(18.0, 77.0, 16.0, 12.0), "首条是目录：文件夹图形 16×12");
    assert_eq!(first.name.x, 42.0, "名称起点 = 行起点 + 1 + 6 + 16 + 8");
    assert_eq!(first.name.height, 19.0, "名称行高");
    assert_eq!(layout.rows[1].icon, Rect::new(18.0, 102.5, 16.0, 16.0), "文件图形 16×16 垂直居中");
}

/// 窄尺寸与旧契约一致：260×300 → 内容 256×268。
#[test]
fn narrow_content_box_matches_reference()
{
    let content = content_box(Rect::new(0.0, 0.0, 260.0, 300.0), 28.0);
    assert_eq!(content, Rect::new(2.0, 30.0, 256.0, 268.0));
    let layout = layout_with(&view(PortalState::Ready, 18), content, 0.0, 13.0, measure);
    assert_eq!(layout.items.expect("列表盒"), Rect::new(11.0, 67.0, 238.0, 522.0));
}

/// 空目录：状态行一行高，列表节点仍在（0 高）且位于状态行下方。
#[test]
fn empty_state_keeps_zero_height_list()
{
    let content = content_box(Rect::new(0.0, 0.0, 480.0, 360.0), 28.0);
    let layout = layout_with(&view(PortalState::Empty, 0), content, 0.0, 13.0, measure);
    let state = layout.state.expect("空目录有状态行");
    assert_eq!(state, Rect::new(19.0, 95.0, 442.0, 19.0));
    assert_eq!(layout.items.map(|items| (items.x, items.y, items.width, items.height)), Some((11.0, 142.0, 458.0, 0.0)));
    assert!(layout.rows.is_empty());
}

/// 加载中与错误：加载只有状态行且没有列表；错误有正文、重试按钮与整块状态盒。
#[test]
fn loading_and_error_are_distinguishable()
{
    let content = content_box(Rect::new(0.0, 0.0, 480.0, 360.0), 28.0);
    let loading = layout_with(&view(PortalState::Loading, 0), content, 0.0, 13.0, measure);
    assert!(loading.items.is_none(), "加载中没有列表");
    assert_eq!(loading.retry, None);
    assert_eq!(loading.state.expect("加载状态行").height, 19.0);
    let mut error_view = view(PortalState::Error, 0);
    error_view.error = Some("拒绝访问".into());
    let error = layout_with(&error_view, content, 0.0, 13.0, measure);
    assert!(error.items.is_none(), "错误态没有列表");
    let state = error.state.expect("错误状态盒");
    assert_eq!((state.x, state.y, state.width, state.height), (19.0, 95.0, 442.0, 57.0), "错误盒高 = 正文 19 + 段距 13 + 按钮 25");
    let retry = error.retry.expect("错误态必须有重试");
    assert_eq!((retry.x, retry.y, retry.height), (19.0, 127.0, 25.0));
    assert!(retry.width >= 38.0, "重试按钮至少容纳两字：{}", retry.width);
}

/// 折叠面包屑：超过三段时显示 首 + … + 末两段；省略号与祖先段都是导航按钮，当前段不可导航。
#[test]
fn breadcrumb_folds_middle_segments()
{
    let content = content_box(Rect::new(0.0, 0.0, 480.0, 360.0), 28.0);
    let mut deep = view(PortalState::Ready, 1);
    deep.breadcrumb = ["资料", "项目", "设计稿", "界面"].into_iter().map(|label| Breadcrumb { label: label.into(), path: format!("C:\\资料\\{label}") }).collect();
    let layout = layout_with(&deep, content, 0.0, 13.0, measure);
    let labels: Vec<&str> = layout.crumbs.iter().map(|node| node.label.as_str()).collect();
    assert_eq!(labels, ["资料", "…", "设计稿", "界面"]);
    // 省略号与祖先段同一套导航按钮几何：文字两侧各 2、按钮 20 高；当前段没有按钮。
    let folded = layout.crumbs[1].button.expect("省略号是可点按钮");
    assert_eq!(folded, layout.folded.expect("布局记录同一按钮盒"));
    assert_eq!(layout.crumbs[1].text.x, folded.x + CRUMB_BUTTON_PADDING);
    // 文字盒带 0.1 的抗裁字余量，右边界按容差比。
    assert!((layout.crumbs[1].text.right() + CRUMB_BUTTON_PADDING - folded.right()).abs() < 0.2);
    assert_eq!(layout.crumbs[1].index, None, "省略号不对应某一段");
    assert_eq!(layout.crumbs[3].button, None, "当前段不可导航");
    assert_eq!(layout.crumbs[2].button.is_some(), true, "祖先段可导航");
    assert_eq!(layout.crumbs[3].index, Some(3));
    // 省略号菜单只列被折叠的祖先层级（由浅到深），路径与该段一致。
    assert_eq!(layout.hidden, vec![1], "资料/项目/设计稿/界面 只折叠「项目」");
    let targets = layout.folded_targets(&deep.breadcrumb).expect("有折叠就有菜单目标");
    assert_eq!(targets, vec![("项目".to_string(), "C:\\资料\\项目".to_string())]);
    let folded_hit = hit(&layout, &deep, (folded.x + 1.0, folded.y + 1.0));
    assert_eq!(folded_hit, Some(PortalHit::Folded), "点省略号打开中间层级菜单");
    let ancestor = layout.crumbs[2].button.expect("祖先按钮");
    let ancestor_hit = hit(&layout, &deep, (ancestor.x + 1.0, ancestor.y + 1.0));
    assert_eq!(ancestor_hit, Some(PortalHit::Crumb(2)));
    // 绘制 → 命中 → 选择：省略号画在按钮内的文字盒里，点它命中 `Folded`，菜单项用该实例的导航动作。
    let style = PortalStyle { text: Color::rgba(0xE8, 0xEF, 0xF0, 0xFF), accent: Color::rgba(0x25, 0x63, 0xEB, 0xFF), dark: true, row: Default::default() };
    let mut list = DrawList::new();
    draw(&mut list, &deep, &layout, &style);
    let painted = list
        .commands()
        .iter()
        .find_map(|command| match command
        {
            DrawCommand::Caption { rect, text, .. } if text == "…" => Some(*rect),
            _ => None,
        })
        .expect("省略号应绘制出来");
    assert_eq!(painted, layout.crumbs[1].text, "绘制盒与命中盒同源");
    assert!(folded.contains(painted.x, painted.y) && folded.contains(painted.right(), painted.bottom()), "省略号墨迹落在按钮内");
}

/// 根目录与不超过三段的路径不出现省略号：没有按钮、没有隐藏层级、命中不会返回 `Folded`。
#[test]
fn short_breadcrumbs_never_offer_hidden_levels()
{
    let content = content_box(Rect::new(0.0, 0.0, 480.0, 360.0), 28.0);
    let root = view(PortalState::Ready, 1);
    let layout = layout_with(&root, content, 0.0, 13.0, measure);
    assert_eq!(layout.folded, None, "根目录没有折叠");
    assert!(layout.hidden.is_empty());
    assert_eq!(layout.folded_targets(&root.breadcrumb), None);
    let mut short = root.clone();
    short.breadcrumb = ["资料", "项目"].into_iter().map(|label| Breadcrumb { label: label.into(), path: format!("C:\\资料\\{label}") }).collect();
    let layout = layout_with(&short, content, 0.0, 13.0, measure);
    assert_eq!(layout.folded, None, "两段路径不折叠");
    assert!(layout.hidden.is_empty());
    assert_eq!(layout.folded_targets(&short.breadcrumb), None);
    // 三段同样不折叠（折叠阈值是「超过三段」）。
    let mut three = root.clone();
    three.breadcrumb = ["资料", "项目", "设计稿"].into_iter().map(|label| Breadcrumb { label: label.into(), path: format!("C:\\资料\\{label}") }).collect();
    let layout = layout_with(&three, content, 0.0, 13.0, measure);
    assert_eq!(layout.folded, None);
    assert_eq!(layout.folded_targets(&three.breadcrumb), None);
    // 面包屑区域右侧的空白不产生命中（不会凭空多出一个隐藏层级动作）。
    let last = layout.crumbs.last().expect("三段都有节点");
    assert_eq!(hit(&layout, &three, (last.text.right() + 2.0, last.text.y + 1.0)), None);
}

/// 滚动：18 行、可视 282 DIP → 可滚动范围 240；偏移钳位到上界；行随偏移上移。
#[test]
fn scroll_range_and_rows_follow_offset()
{
    let content = content_box(Rect::new(0.0, 0.0, 260.0, 300.0), 28.0);
    let layout = layout_with(&view(PortalState::Ready, 18), content, 0.0, 13.0, measure);
    assert_eq!(layout.scroll_max, 522.0 - 222.0, "18×29 − (268−2−28−16)");
    let scrolled = layout_with(&view(PortalState::Ready, 18), content, 87.0, 13.0, measure);
    assert_eq!(scrolled.scroll, 87.0);
    assert_eq!(scrolled.rows[0].index, 2, "滚动后第 0–1 行完全滚出可视区，第 2 行仍与视口相交");
    assert_eq!(scrolled.rows[0].rect.y, 67.0 + 2.0 * 29.0 - 87.0, "行随滚动上移");
    let clamped = layout_with(&view(PortalState::Ready, 18), content, 9999.0, 13.0, measure);
    assert_eq!(clamped.scroll, clamped.scroll_max, "超过上界钳位");
    assert!(clamped.scrollbar.is_some(), "超出可视区必须有滚动条");
}

/// 命中：导航按钮、重试与行；行必须在滚动区内。
#[test]
fn hit_targets_are_separated()
{
    let content = content_box(Rect::new(0.0, 0.0, 480.0, 360.0), 28.0);
    let mut root = view(PortalState::Ready, 3);
    let layout = layout_with(&root, content, 0.0, 13.0, measure);
    assert_eq!(hit(&layout, &root, (layout.back.x + 1.0, layout.back.y + 1.0)), None, "根目录时上一级禁用");
    assert_eq!(hit(&layout, &root, (layout.root.x + 1.0, layout.root.y + 1.0)), Some(PortalHit::Root));
    assert_eq!(hit(&layout, &root, (layout.rows[0].rect.x + 4.0, layout.rows[0].rect.y + 4.0)), Some(PortalHit::Row(0)));
    root.breadcrumb.push(Breadcrumb { label: "子目录".into(), path: "C:\\资料\\子目录".into() });
    let layout = layout_with(&root, content, 0.0, 13.0, measure);
    assert_eq!(hit(&layout, &root, (layout.back.x + 1.0, layout.back.y + 1.0)), Some(PortalHit::Back));
    let mut error_view = view(PortalState::Error, 0);
    error_view.error = Some("拒绝访问".into());
    let error = layout_with(&error_view, content, 0.0, 13.0, measure);
    let retry = error.retry.expect("错误态有重试");
    assert_eq!(hit(&error, &error_view, (retry.x + 2.0, retry.y + 2.0)), Some(PortalHit::Retry));
}

/// 绘制：有内容时打齐内容/导航/列表/行/图标/名称键，不画旧实现不存在的溢出提示。
#[test]
fn draw_tags_contract_elements()
{
    let content = content_box(Rect::new(0.0, 0.0, 480.0, 360.0), 28.0);
    let data = view(PortalState::Ready, 3);
    let layout = layout_with(&data, content, 0.0, 13.0, measure);
    let style = PortalStyle { text: Color::rgba(0xE8, 0xEF, 0xF0, 0xFF), accent: Color::rgba(0x25, 0x63, 0xEB, 0xFF), dark: true, row: Default::default() };
    let mut list = DrawList::new();
    draw(&mut list, &data, &layout, &style);
    for key in [super::super::geometry_dump::keys::PORTAL_CONTENT, super::super::geometry_dump::keys::PORTAL_BREADCRUMB, super::super::geometry_dump::keys::PORTAL_ITEMS, super::super::geometry_dump::keys::PORTAL_ITEM, super::super::geometry_dump::keys::PORTAL_ITEM_ICON, super::super::geometry_dump::keys::PORTAL_ITEM_NAME]
    {
        let tagged = list.boxes().iter().any(|(tag, _, _)| tag == key) || (0..list.len()).any(|index| list.tag_at(index) == Some(key));
        assert!(tagged, "缺少元素键 {key}");
    }
    let texts: Vec<String> = list
        .commands()
        .iter()
        .filter_map(|command| match command
        {
            DrawCommand::Text { text, .. } | DrawCommand::Caption { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect();
    assert!(!texts.iter().any(|text| text.contains("还有")), "旧 UI 没有溢出提示：{texts:?}");
}

/// 平铺视图：按 `.folder-portal--tile` 的 auto-fill 网格（列宽最小 68、间距 8 × 6、图标 48、格高 90）排布，
/// 命中与滚动仍走同一份 `rows`/`scroll_max`。
/// 期望值由内容盒与门户内距推出，不写死某一版视口的绝对数值。
#[test]
fn tile_view_lays_items_in_autofill_grid()
{
    // 视觉规范：列宽最小 68、间距 8 × 6、每格图标 48、格高 90。
    const MIN_COLUMN: f32 = 68.0;
    const GAP_X: f32 = 6.0;
    const GAP_Y: f32 = 8.0;
    const CELL_HEIGHT: f32 = 90.0;
    const ICON: f32 = 48.0;
    /// 从内容盒推出列表盒左/上边与宽度：门户内距 + 导航轨道 + 内容内距。
    fn list_box(content: Rect) -> (f32, f32, f32) { (content.x + PORTAL_PADDING + CONTENT_PADDING, content.y + PORTAL_PADDING + NAV_HEIGHT + CONTENT_PADDING, content.width - (PORTAL_PADDING + CONTENT_PADDING) * 2.0) }
    let mut wide = view(PortalState::Ready, 18);
    wide.view = PortalViewMode::Tile;
    let content = content_box(Rect::new(0.0, 0.0, 480.0, 360.0), 28.0);
    let layout = layout_with(&wide, content, 0.0, 13.0, measure);
    let (list_x, list_y, list_width) = list_box(content);
    let columns = ((list_width + GAP_X) / (MIN_COLUMN + GAP_X)).floor();
    assert_eq!(columns, 6.0, "480 宽门户六列");
    let cell = (list_width - GAP_X * (columns - 1.0)) / columns;
    let first = &layout.rows[0];
    assert_eq!(first.rect, Rect::new(list_x, list_y, cell, CELL_HEIGHT), "首格位置与尺寸");
    assert_eq!(layout.rows[1].rect.x, list_x + cell + GAP_X, "第二个换到第二列");
    assert_eq!(layout.rows[columns as usize].rect, Rect::new(list_x, list_y + CELL_HEIGHT + GAP_Y, cell, CELL_HEIGHT), "第七个换到第二行");
    assert_eq!(first.icon.width, ICON, "平铺图标 48");
    assert_eq!(first.icon.x, list_x + (cell - ICON) / 2.0, "图标在格内水平居中");
    assert_eq!(layout.row_height, CELL_HEIGHT, "平铺命中/滚动按格高");
    let list_height = layout.scroll_area.height - CONTENT_PADDING * 2.0;
    assert_eq!(layout.scroll_max, (3.0 * CELL_HEIGHT + 2.0 * GAP_Y - list_height).max(0.0), "滚动范围按网格总高");
    // 收窄到 260：列数变 3，命中行仍按格盒。
    let content = content_box(Rect::new(0.0, 0.0, 260.0, 300.0), 28.0);
    let narrow = layout_with(&wide, content, 0.0, 13.0, measure);
    let (_, _, narrow_width) = list_box(content);
    let narrow_columns = ((narrow_width + GAP_X) / (MIN_COLUMN + GAP_X)).floor();
    assert_eq!(narrow_columns, 3.0, "窄门户三列");
    assert!((narrow.rows[0].rect.width - (narrow_width - GAP_X * (narrow_columns - 1.0)) / narrow_columns).abs() < 0.01, "窄门户按剩余宽度均分");
    assert_eq!(hit(&narrow, &wide, (narrow.rows[1].rect.x + 1.0, narrow.rows[1].rect.y + 1.0)), Some(PortalHit::Row(1)), "平铺格内命中同一行下标");
}

/// 重命名编辑窗只贴合完整位于滚动视口内的名称盒：滚出或只露半行的名称不返回，避免编辑框飘到列表外。
#[test]
fn visible_name_rect_requires_full_name_inside_scroll_viewport()
{
    let view = view(PortalState::Ready, 18);
    let content = content_box(Rect::new(0.0, 0.0, 480.0, 360.0), 28.0);
    let top = layout_with(&view, content, 0.0, 13.0, measure);
    let first = top.rows.iter().find(|row| row.index == 0).expect("顶部首行可见");
    assert_eq!(visible_name_rect(&top, 0), Some(first.name), "完整可见的首行返回名称盒");
    assert!(visible_name_rect(&top, 17).is_none(), "尚未进入滚动区的行没有名称盒");
    assert!(visible_name_rect(&top, 999).is_none(), "越界行索引没有名称盒");
    let scrolled = layout_with(&view, content, 15.0, 13.0, measure);
    let clipped = scrolled.rows.iter().find(|row| row.index == 0).expect("首行仍与滚动区相交");
    assert!(clipped.name.y < scrolled.scroll_area.y, "滚动 15 后首行只露出部分内容：名称顶边在视口上方");
    assert_eq!(visible_name_rect(&scrolled, 0), None, "名称被视口截断时不提供编辑盒");
    let visible_after = scrolled.rows.iter().find(|row| row.index == 2).expect("第三行在视口内");
    assert_eq!(visible_name_rect(&scrolled, 2), Some(visible_after.name));
}

/// 封锁橙行语言：选中/悬停行底走中性墨色提亮 + 1px 发丝边，橙色只画在行顶 2px 焦点条上。
#[test]
fn wash_rows_use_neutral_fills_and_top_focus_bar()
{
    let mut listed = view(PortalState::Ready, 3);
    listed.selected = Some(0);
    listed.hover = Some(1);
    let layout = layout_with(&listed, Rect::new(0., 0., 300., 280.), 0., 13., measure);
    let ink = Color::rgba(0xf2, 0xf4, 0xf7, 0xff);
    let focus = Color::rgba(0xa6, 0x76, 0x2e, 0xff);
    let border = Color::rgba(0x1c, 0x1a, 0x16, 0x33);
    // animate=false：关闭动效直接画整条，不启动重绘线程，测试不依赖时钟。
    let style = PortalStyle { text: ink, accent: Color(0x2266ffff), dark: false, row: crate::native_ui::render::theme::RowStyle { focus, border, ink, focus_top: true, wash: true, animate: false, duration_ms: 500. } };
    let mut list = DrawList::new();
    draw_with_folder_icon(&mut list, &listed, &layout, &style, None::<&crate::native_ui::render::draw::ImageRef>, "wash", &mut Default::default(), std::time::Instant::now());
    let commands = list.commands();
    let selected_rect = layout.rows.iter().find(|row| row.index == 0).expect("选中行").rect;
    let hovered_rect = layout.rows.iter().find(|row| row.index == 1).expect("悬停行").rect;
    assert!(commands.iter().any(|command| matches!(command, DrawCommand::FillRoundRect { rect, color, .. } if *rect == selected_rect && *color == ink.with_alpha(0.10))), "选中行底为中性墨色 10%：{commands:?}");
    assert!(commands.iter().any(|command| matches!(command, DrawCommand::FillRoundRect { rect, color, .. } if *rect == hovered_rect && *color == ink.with_alpha(0.06))), "悬停行底为中性墨色 6%");
    for rect in [selected_rect, hovered_rect]
    {
        let hair = Rect::new(rect.x + 0.5, rect.y + 0.5, rect.width - 1.0, rect.height - 1.0);
        assert!(commands.iter().any(|command| matches!(command, DrawCommand::StrokeRoundRect { rect: r, color, width, .. } if *r == hair && *width == 1.0 && *color == border)), "行边框回到 1px 中性发丝边：{rect:?}");
        assert!(commands.iter().any(|command| matches!(command, DrawCommand::FillRoundRect { rect: r, radius, color } if *r == Rect::new(rect.x, rect.y, rect.width, 2.0) && *radius == 0.0 && *color == focus)), "行顶 2px 焦点条取界面焦点色：{rect:?}");
    }
    assert!(!commands.iter().any(|command| matches!(command, DrawCommand::FillRoundRect { rect, color, .. } if *rect == selected_rect && *color == style.accent.with_alpha(0.32))), "选中不再铺橙色整底");
    assert!(!commands.iter().any(|command| matches!(command, DrawCommand::FillRoundRect { rect, color, .. } if *rect == hovered_rect && *color == style.accent.with_alpha(0.18))), "悬停不再铺橙色整底");
}

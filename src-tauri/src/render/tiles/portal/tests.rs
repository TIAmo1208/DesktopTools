use super::*;

/// 固定测量：全角 1em、ASCII 0.55em，避免单测依赖系统字体。
fn measure(text: &str, size: f32, _weight: u16) -> f32 { text.chars().map(|character| if (character as u32) > 0x2E80 { size } else { size * 0.55 }).sum() }

fn view(state: PortalState, items: usize) -> PortalView { PortalView { root: "C:\\资料".into(), current: "C:\\资料".into(), breadcrumb: vec![Breadcrumb { label: "资料".into(), path: "C:\\资料".into() }], items: (0..items).map(|index| PortalItem { name: format!("素材文件 {index}.pdf"), is_dir: index % 4 == 0 }).collect(), state, error: None, selected: None, hover: None } }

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

/// 折叠面包屑：超过三段时显示 首 + … + 末两段；当前段不可导航，祖先段可导航。
#[test]
fn breadcrumb_folds_middle_segments()
{
    let content = content_box(Rect::new(0.0, 0.0, 480.0, 360.0), 28.0);
    let mut deep = view(PortalState::Ready, 1);
    deep.breadcrumb = ["资料", "项目", "设计稿", "界面"].into_iter().map(|label| Breadcrumb { label: label.into(), path: format!("C:\\资料\\{label}") }).collect();
    let layout = layout_with(&deep, content, 0.0, 13.0, measure);
    let labels: Vec<&str> = layout.crumbs.iter().map(|node| node.label.as_str()).collect();
    assert_eq!(labels, ["资料", "…", "设计稿", "界面"]);
    assert_eq!(layout.crumbs[1].button, None, "省略号不导航");
    assert_eq!(layout.crumbs[2].button.is_some(), true, "祖先段可导航");
    assert_eq!(layout.crumbs[3].index, Some(3));
    let hit = hit(&layout, &deep, (layout.crumbs[2].button.expect("祖先按钮").x + 1.0, layout.crumbs[2].button.expect("祖先按钮").y + 1.0));
    assert_eq!(hit, Some(PortalHit::Crumb(2)));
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
    let style = PortalStyle { text: Color::rgba(0xE8, 0xEF, 0xF0, 0xFF), accent: Color::rgba(0x25, 0x63, 0xEB, 0xFF), dark: true };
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

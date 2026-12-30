use super::*;
use crate::backend::features::collect::{CollectItem, CollectKind, CollectStorage};
use crate::native_ui::render::draw::ImageRef;

/// SVG 仍是普通文件项：不占图像槽、不进 WebView，但可用时仅给原生悬停提供静态矢量预览源。
#[test]
fn svg_file_row_exposes_only_native_vector_preview()
{
    let item = crate::backend::features::collect::CollectItem { name: "图.svg".into(), kind: CollectKind::File, storage: CollectStorage::Mapping, display_name: "图.SVG".into(), path: Some("C:/docs/图.SVG".into()), content: String::new(), created_unix_ms: 1, pinned: false, available: true };
    let row = collect_row_with_thumb(&item, None);
    assert!(matches!(row.source, Some(CollectSource::NativeVector(ref path)) if path.to_string_lossy().ends_with("图.SVG")));
    assert!(row.image.is_none(), "矢量预览不给列表图像槽");
    assert!(!has_image_slot(&row), "普通文件项不申请缩略图");
    assert!(!crate::backend::features::image_formats::is_collect_image_extension("SVG"), "收集箱/编辑器安全位图分类不得包含 SVG");
    let blocked = crate::backend::features::collect::CollectItem { available: false, ..item };
    assert!(collect_row_with_thumb(&blocked, None).source.is_none(), "不可用 SVG 不创建预览");
}

/// 收起态标题与摘要取创建时间最新的一条（与置顶无关）：最新条目没有正文时摘要为空，不拿列表行的
/// 占位文案（「源路径无法访问」）冒充第二行；文本给正文首行，图片与文件给类型名。
#[test]
fn latest_peek_follows_newest_item_content()
{
    let item = |name: &str, created_unix_ms: i64, content: &str, kind: CollectKind, available: bool| crate::backend::features::collect::CollectItem { name: name.into(), kind, storage: if kind == CollectKind::Text { CollectStorage::Markdown } else { CollectStorage::Mapping }, display_name: name.trim_end_matches(".md").into(), path: None, content: content.into(), created_unix_ms, pinned: false, available };
    let items = vec![item("旧条目.md", 10, "# 旧标题\n\n旧摘要首行", CollectKind::Text, true), item("不可用条目.md", 20, "", CollectKind::Text, false)];
    for candidate in [&items[1], &item("映射", 0, "", CollectKind::File, true)]
    {
        let content = Content { collect: vec![collect_row(candidate)], ..Default::default() };
        assert!(content.collect_preview(0).is_none(), "不可用或非文本/图片行不创建悬停预览");
    }
    assert_eq!(latest_peek(&items), Some(("不可用条目".to_string(), String::new())), "最新一条没有正文就没有摘要");
    assert_eq!(latest_peek(&[]), None, "没有条目给 None");
    // 页面 collectExcerpt 把标题也算正文，摘要首行因此可能和标题相同；这里保持同一口径。
    assert_eq!(latest_peek(&items[..1]), Some(("旧标题".to_string(), "旧标题".to_string())), "文本取 Markdown 标题与正文首行");
    assert_eq!(latest_peek(&[item("桌面截图.png", 1, "", CollectKind::Image, true)]), Some(("桌面截图.png".to_string(), "PNG".to_string())), "收起摘要是真实格式而不是笼统「图片」");
    assert_eq!(latest_peek(&[item("资料映射.lnk", 1, "", CollectKind::File, true)]), Some(("资料映射.lnk".to_string(), "文件".to_string())));
    assert_eq!(latest_peek(&[item("语音备忘.mp3", 1, "", CollectKind::Media, true)]), Some(("语音备忘.mp3".to_string(), "音频".to_string())));
}

/// 收集箱：标题与压缩后的摘要按顺序绘制，超出内容盒的行被高度截断；列表失败与空列表分开显示。
#[test]
fn collect_box_draws_rows_and_separates_failure_from_empty()
{
    let rows = vec![CollectRow { title: "第一条".into(), summary: compact_summary("第一行\n\n第二行"), source: Some(CollectSource::Markdown("第一行正文".into())), image: None }, CollectRow { title: "第二条".into(), summary: "只在够高时出现".into(), source: Some(CollectSource::Markdown("第二段".into())), image: None }];
    let content = Content { clock: String::new().into(), weather: HashMap::new(), collect: rows, collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    // 条目盒按旧 CSS：标题 20 + 摘要 13×1.5×行数 + 内距 12 + 边框 2，行距 6；两条都要完整放下。
    let r = Rect::new(0., 0., 320., 240.);
    let mut list = DrawList::new();
    content.draw(&mut list, "official.collect-box", "id", r, 28., Color::TRANSPARENT);
    let texts: Vec<&str> = list
        .commands()
        .iter()
        .filter_map(|command| match command
        {
            DrawCommand::Caption { text, .. } | DrawCommand::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["第一条", "第一行", "第二行", "第二条", "只在够高时出现", "2 项"], "顺序与摘要压缩按行模型，底部是状态栏");
    // 高度不足时只画放得下的行：标题最小高 20，摘要放不下就不画。
    let mut short = DrawList::new();
    content.draw(&mut short, "official.collect-box", "id", Rect::new(0., 0., 320., 28. + 12. + 14.), 28., Color::TRANSPARENT);
    let short_texts: Vec<&str> = short
        .commands()
        .iter()
        .filter_map(|command| match command
        {
            DrawCommand::Caption { text, .. } | DrawCommand::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(short_texts, vec!["第一条"], "放不下的条目与摘要不画：{short_texts:?}");
    // 列表失败不伪装成空列表；空列表给「暂无收集项」。
    let failed = Content { clock: String::new().into(), weather: HashMap::new(), collect: Vec::new(), collect_meta: Vec::new(), collect_note: Some("收集项暂不可用".into()), collect_image_width: 78., ..Default::default() };
    let mut failure = DrawList::new();
    failed.draw(&mut failure, "official.collect-box", "id", r, 28., Color::TRANSPARENT);
    assert!(failure.commands().iter().any(|command| matches!(command, DrawCommand::Caption { text, .. } if text == "收集项暂不可用")));
    let empty = Content { clock: String::new().into(), weather: HashMap::new(), collect: Vec::new(), collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    let mut blank = DrawList::new();
    empty.draw(&mut blank, "official.collect-box", "id", r, 28., Color::TRANSPARENT);
    assert!(blank.commands().iter().any(|command| matches!(command, DrawCommand::Caption { text, .. } if text == "暂无收集项")));
}

/// 滚动条：内容超出时画一条 4 DIP 滑块（只在列表区，不含底部两条带），滑到末尾贴列表区底部；不超出时不画。
/// 收集箱行的文件名与绘制行同序：双击按行号取到正确的编辑目标。
#[test]
fn collect_names_follow_row_order()
{
    let row = |title: &str| CollectRow { title: title.into(), summary: String::new(), source: Some(CollectSource::Markdown(String::new())), image: None };
    let meta = |name: &str| CollectMeta { available: true, name: name.to_string(), pinned: false, kind: CollectKind::Text };
    let content = Content { clock: String::new().into(), weather: HashMap::new(), collect: vec![row("甲"), row("乙")], collect_meta: vec![meta("a.md"), meta("b.md")], collect_note: None, collect_image_width: 78., ..Default::default() };
    assert_eq!(content.collect_name(0), Some("a.md"));
    assert_eq!(content.collect_name(1), Some("b.md"));
    assert_eq!(content.collect_name(2), None);
}

#[test]
fn collect_scrollbar_appears_only_when_content_overflows()
{
    let rows = (0..10).map(|index| CollectRow { title: format!("第{index}条"), summary: String::new(), source: Some(CollectSource::Markdown(String::new())), image: None }).collect::<Vec<_>>();
    let content = Content { clock: String::new().into(), weather: HashMap::new(), collect: rows, collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    let outer = Rect::new(0., 0., 200., 220.); // 组件外框。
    let content_box = Rect::new(10., 34., 180., 180.); // 内容盒：10 内边距、28 标题、底部 6（外框 220 高）。
    let area = collect_bands(content_box).0; // 列表区：去掉投放带与状态栏各 24。
    assert_eq!(area.height, 132., "列表区 = 内容盒 - 48");
    let bars = |content: &Content| {
        let mut list = DrawList::new();
        content.draw(&mut list, "official.collect-box", "c1", outer, 28., Color::TRANSPARENT);
        list.commands()
            .iter()
            .filter_map(|command| match command
            {
                DrawCommand::FillRoundRect { rect, radius, .. } if (*radius - 2.).abs() < 0.01 => Some(*rect),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let top = bars(&content);
    assert_eq!(top.len(), 1, "可滚动时有一条滑块");
    assert!((top[0].x - (area.right() - 4.)).abs() < 0.01 && (top[0].width - 4.).abs() < 0.01, "滑块贴列表区右侧 4 DIP：{:?}", top[0]);
    assert!((top[0].y - area.y).abs() < 0.01, "未滚动时滑块在顶部：{:?}", top[0]);
    content.set_collect_scroll("c1", content.collect_scroll_max(area, "c1"));
    let bottom = bars(&content);
    assert!((bottom[0].bottom() - area.bottom()).abs() < 0.01, "滚到底时滑块贴列表区底部：{:?}", bottom[0]);
    let single = Content { clock: String::new().into(), weather: HashMap::new(), collect: vec![CollectRow { title: "只有一条".into(), summary: String::new(), source: Some(CollectSource::Markdown(String::new())), image: None }], collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    assert!(bars(&single).is_empty(), "内容不超出时不画滑块");
    // 拖动换算：顶部给 0、底部给满偏移、中间按比例。
    let scroll_max = content.collect_scroll_max(area, "c1");
    let (track, thumb) = content.collect_scrollbar(area, "c1").expect("可滚动时应有滑块");
    assert_eq!(track.height, area.height, "轨道占满列表区高");
    let top = collect_scroll_from_pointer(area, scroll_max, area.y + thumb.height / 2., thumb.height / 2.);
    assert!(top.abs() < 0.01, "拖到顶部为 0：{top}");
    let bottom = collect_scroll_from_pointer(area, scroll_max, area.bottom(), thumb.height / 2.);
    assert!((bottom - scroll_max).abs() < 0.01, "拖到底部为满偏移：{bottom}");
    let middle = collect_scroll_from_pointer(area, scroll_max, area.y + thumb.height / 2. + (area.height - thumb.height) / 2., thumb.height / 2.);
    assert!(middle > 0. && middle < scroll_max, "中间按比例：{middle}");
}
/// 滚动：偏移改变可见行与命中；滚出内容盒的行不再命中，滚动范围到内容总高为止。
#[test]
fn collect_scroll_moves_rows_and_clamps()
{
    let rows = (0..6).map(|index| CollectRow { title: format!("第{index}条"), summary: String::new(), source: Some(CollectSource::Markdown(String::new())), image: None }).collect::<Vec<_>>();
    let content = Content { clock: String::new().into(), weather: HashMap::new(), collect: rows, collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    let area = Rect::new(0., 0., 300., 100.);
    let total = content.collect_total_height("c1");
    // 无摘要的条目：标题 20 + 内距 12 + 边框 2 = 34，行距 6。
    assert_eq!(total, 6. * (34. + 6.), "每条 34 加间距 6");
    assert_eq!(content.collect_scroll_max(area, "c1"), total - 100., "滚动范围 = 内容高 - 内容盒高");
    assert_eq!(content.collect_row_at(area, "c1", (10., 10.)), Some(0), "未滚动时第一条在顶部");
    content.set_collect_scroll("c1", 40.);
    assert_eq!(content.collect_row_at(area, "c1", (10., 10.)), Some(1), "滚一行 40 DIP 后第一条移出、第二条到顶");
    content.set_collect_scroll("c1", 9999.);
    let last = content.collect_layout_for(area, "c1");
    assert!(last.iter().all(|(_, rect)| rect.bottom() <= area.bottom() + 0.01), "行不越出内容盒：{last:?}");
    assert_eq!(content.collect_scroll("c2"), 0., "不同实例互不影响");
}

/// 名称排序走系统默认语言的排序（旧界面 `localeCompare`），不是按字节/码点近似。
///
/// 断言的边界：具体顺序跟随系统默认语言（中文系统「阿」在「白」前，英文系统反之），所以这里**不锁死**任何
/// 依赖语言的顺序；只断言跨语言稳定的结构性质。`CompareStringEx(flags = 0)` 是区分大小写的（`Apple` 判为
/// 大于 `apple`），因此大小写也不作为判据——「确实调用了系统比较」由 `compare_collect_names` 的实现保证，
/// 测试负责的是它接入排序链后不自相矛盾。
#[test]
fn collect_name_sort_stays_consistent_across_locales()
{
    // 判据一：全序自洽。反向比较必须得到相反的序，相等时两边都相等。
    for (left, right) in [("阿.md", "白.md"), ("apple.md", "banana.md"), ("same.md", "same.md")]
    {
        let forward = compare_collect_names(left, right);
        assert_eq!(forward, compare_collect_names(right, left).reverse(), "反向比较应相反：{left} vs {right}");
    }
    // 判据二：小写 ASCII 的相对顺序与语言无关。
    assert_eq!(compare_collect_names("apple.md", "banana.md"), std::cmp::Ordering::Less, "apple < banana");
    // 判据三：汉字顺序跟随系统语言，只记录不断言（中文系统为「阿」在前，英文系统反之）。
    let han_order = compare_collect_names("阿.md", "白.md");
    assert_ne!(han_order, std::cmp::Ordering::Equal, "不同汉字不应被系统比较视为相等");
    // 置顶仍优先、并列保持来源顺序（稳定排序）；这里只验证这两条与码点无关的规则。
    let row = |title: &str| CollectRow { title: title.into(), summary: String::new(), source: Some(CollectSource::Markdown(String::new())), image: None };
    let meta = |name: &str, pinned: bool| CollectMeta { available: true, name: name.into(), pinned, kind: CollectKind::Text };
    let mut content = Content { clock: String::new().into(), weather: HashMap::new(), collect: vec![row("b"), row("a"), row("same1"), row("same2")], collect_meta: vec![meta("b.md", false), meta("a.md", false), meta("same.md", false), meta("same.md", false)], collect_note: None, collect_image_width: 78., ..Default::default() };
    content.set_collect_view("c1", CollectView { sort: CollectSort::Name, ..CollectView::default() });
    let area = Rect::new(0., 0., 300., 400.);
    let order = |content: &Content| content.collect_layout_for(area, "c1").iter().map(|(index, _)| *index).collect::<Vec<_>>();
    // 两条同名 "same.md" 保持来源顺序（稳定排序）；a 在 b 之前（任何语言下都成立）。
    assert_eq!(order(&content), vec![1, 0, 2, 3], "同名保持来源顺序，a 在 b 之前");
    // 置顶仍优先：把「b」置顶后它排到最前，其余规则不变。
    content.collect_meta[0].pinned = true;
    assert_eq!(order(&content), vec![0, 1, 2, 3], "置顶优先，其余仍按系统排序");
}

/// 视图按实例：筛选只影响该实例；名称排序置顶优先；分离布局按 文本 → 图片（媒体/文件见另一测试）分组
/// （旧界面 `orderCollectViewItems` 同口径，排列/筛选来自组件 state，排序只在会话内）。
#[test]
fn collect_view_filters_and_orders_per_instance()
{
    let row = |title: &str| CollectRow { title: title.into(), summary: String::new(), source: Some(CollectSource::Markdown(String::new())), image: None };
    let meta = |name: &str, pinned: bool, kind: CollectKind| CollectMeta { available: true, name: name.into(), pinned, kind };
    let mut content = Content { clock: String::new().into(), weather: HashMap::new(), collect: vec![row("乙图"), row("甲文"), row("丙文")], collect_meta: vec![meta("b.png", false, CollectKind::Image), meta("a.md", false, CollectKind::Text), meta("c.md", true, CollectKind::Text)], collect_note: None, collect_image_width: 78., ..Default::default() };
    let area = Rect::new(0., 0., 300., 400.);
    let order = |content: &Content, instance: &str| content.collect_layout_for(area, instance).iter().map(|(index, _)| *index).collect::<Vec<_>>();
    content.set_collect_view("c1", CollectView::default());
    assert_eq!(content.select_collect("c1", 2, false, false, true), ["c.md"]);
    assert_eq!(content.select_collect("c1", 0, true, false, true), ["b.png", "c.md"], "导出按画面顺序");
    assert_eq!(content.select_collect("c1", 2, false, false, true), ["b.png", "c.md"], "按住已选行保留多选");
    assert_eq!(content.select_collect("c2", 1, false, false, true), ["a.md"]);
    assert_eq!(content.select_collect("c1", 2, false, true, true), ["b.png", "a.md", "c.md"]);
    // 默认：混排、全部显示、沿用后端顺序（时间倒序）。
    assert_eq!(order(&content, "c1"), vec![0, 1, 2]);
    // 隐藏图片类型只作用于该实例。
    content.set_collect_view("c1", CollectView { filters: [true, false, true, true], ..CollectView::default() });
    assert_eq!(order(&content, "c1"), vec![1, 2], "图片被该实例筛掉");
    assert_eq!(order(&content, "c2"), vec![0, 1, 2], "其他实例不受影响");
    assert_eq!(content.collect_visible("c1"), 2);
    assert!(!content.collect_drag_matches("c1", &["b.png".into(), "a.md".into(), "c.md".into()]), "刷新隐藏参与项则取消旧手势");
    assert!(content.collect_drag_matches("c1", &["a.md".into(), "c.md".into()]));
    assert_eq!(content.select_collect("c1", 1, false, false, true), ["a.md", "c.md"], "隐藏项不拖出");
    assert!(content.select_all_collect("c1"));
    assert_eq!(content.collect_selections["c1"].ids(), &["a.md", "c.md"]);
    // 名称排序：置顶优先，再按不区分大小写的文件名。
    content.set_collect_view("c1", CollectView { sort: CollectSort::Name, ..CollectView::default() });
    assert_eq!(order(&content, "c1"), vec![2, 1, 0], "置顶 c.md 在前，其后 a.md、b.png");
    // 分离布局：按 文本 → 图片（媒体/文件见另一测试）分组，组内沿用当前顺序。
    content.set_collect_view("c1", CollectView { separated: true, ..CollectView::default() });
    assert_eq!(order(&content, "c1"), vec![1, 2, 0], "文本组在前、图片组在后");
}

/// 行命中：指针落在某条收集项的可见范围内才给出下标；行几何与绘制同源。
#[test]
fn collect_row_hit_matches_drawn_rows()
{
    let rows = vec![CollectRow { title: "第一条".into(), summary: "摘要一".into(), source: Some(CollectSource::Markdown("正文一".into())), image: None }, CollectRow { title: "第二条".into(), summary: "摘要二".into(), source: Some(CollectSource::Image(std::path::PathBuf::from("C:/tmp/pic.png"))), image: None }];
    let content = Content { clock: String::new().into(), weather: HashMap::new(), collect: rows, collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    let area = Rect::new(10., 40., 300., 200.);
    let layout = content.collect_layout_for(area, "id");
    assert_eq!(layout.len(), 2);
    let first = layout[0].1;
    let second = layout[1].1;
    assert_eq!(content.collect_row_at(area, "id", (first.x + 1., first.y + 1.)), Some(0), "第一条内的点");
    assert_eq!(content.collect_row_at(area, "id", (second.x + 1., second.y + 1.)), Some(1), "第二条内的点");
    assert_eq!(content.collect_row_at(area, "id", (first.x + 1., first.bottom() + 1.)), None, "行间距不属于任何一条");
    assert_eq!(content.collect_row_at(area, "id", (5., 5.)), None, "内容盒外不命中");
    assert!(matches!(content.collect_preview(0), Some(CollectSource::Markdown(text)) if text == "正文一"));
    assert!(matches!(content.collect_preview(1), Some(CollectSource::Image(path)) if path.ends_with("pic.png")));
}

/// 图片条目：列表画 78×52 图像槽（宽取偏好、高 = 宽 × 2/3），缩略图按 contain 居中；行高至少等于槽高。
#[test]
fn image_collect_row_draws_thumbnail_in_slot()
{
    let dir = std::env::temp_dir().join(format!("desktop-tools-collect-thumb-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("pic.png");
    let file = std::fs::File::create(&source).unwrap();
    let mut encoder = png::Encoder::new(file, 96, 40);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().unwrap().write_image_data(&[10, 20, 30, 255].repeat(96 * 40)).unwrap();
    let received = crate::backend::features::collect::receive(&dir, None, crate::backend::features::collect::IncomingContent::Files(vec![source.to_string_lossy().into_owned()]), "copy", false).unwrap();
    assert_eq!(received.processed, 1);
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({ "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [], "components": [] })).unwrap();
    let p = ApplicationPreferences::default();
    let content = Content::read(&dir, &scene, &p);
    assert_eq!(content.collect.len(), 1);
    assert!(content.collect[0].image.is_some(), "图片条目应解码出缩略图");
    let stored = match content.collect[0].source.as_ref().expect("图片预览源")
    {
        CollectSource::Image(path) => path.clone(),
        _ => panic!("应为图片源"),
    };
    let outer = Rect::new(0., 0., 360., 280.);
    let area = Rect::new(10., 34., 340., 234.); // 内容盒（不含底部两条带）。
    let list_area = collect_bands(area).0;
    assert_eq!(content.collect_total_height("c1"), 52. + 12. + 2. + 6., "图片行高 = 图像槽 52 + 内距 12 + 边框 2，加间距 6");
    let mut list = DrawList::new();
    content.draw(&mut list, "official.collect-box", "c1", outer, 28., Color::TRANSPARENT);
    let image = list
        .commands()
        .iter()
        .find_map(|command| match command
        {
            DrawCommand::Image { rect, .. } => Some(*rect),
            _ => None,
        })
        .expect("应画缩略图");
    assert!((image.width - 78.).abs() < 0.01 && (image.height - 32.5).abs() < 0.01, "96×40 等比 78×32.5：{image:?}");
    assert!((image.y - (list_area.y + 1. + (66. - 52.) / 2. + (52. - 32.5) / 2.)).abs() < 0.01, "缩略图在图像槽内竖向居中：{image:?}");
    std::fs::write(&stored, b"broken png").unwrap();
    let failed = Content::read(&dir, &scene, &p);
    assert!(failed.collect[0].image.is_none());
    assert_eq!(failed.collect_total_height("c1"), content.collect_total_height("c1"), "失败后不能塌掉图像槽");
    let mut failed_list = DrawList::new();
    failed.draw(&mut failed_list, "official.collect-box", "c1", outer, 28., Color::TRANSPARENT);
    let failed_texts: Vec<&str> = failed_list
        .commands()
        .iter()
        .filter_map(|cmd| match cmd
        {
            DrawCommand::Caption { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(!failed_texts.contains(&"图片不可用"), "可用但解码失败的图片不能冒充不可用：{failed_texts:?}");
    assert!(failed_texts.contains(&"加载中"), "可用图片未就绪时显示中性加载占位：{failed_texts:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 列表行取页面口径：文本标题取首个 Markdown 标题、图片摘要实际扩展名、文件摘要路径、失效条目带路径和原因。
#[test]
fn collect_rows_follow_page_titles_and_summaries()
{
    let item = |name: &str, kind: crate::backend::features::collect::CollectKind, display: &str, path: Option<&str>, content: &str, available: bool| crate::backend::features::collect::CollectItem { name: name.into(), kind, storage: if kind == CollectKind::Text { CollectStorage::Markdown } else { CollectStorage::Mapping }, display_name: display.into(), path: path.map(str::to_string), content: content.into(), created_unix_ms: 0, pinned: false, available };
    let text_row = collect_row(&item("note.md", crate::backend::features::collect::CollectKind::Text, "note", None, "# 标题\n正文第一行\n正文第二行", true));
    assert_eq!(text_row.title, "标题", "文本标题取首个 Markdown 标题");
    assert_eq!(text_row.summary, "标题\n正文第一行\n正文第二行", "摘要摊平 Markdown、压缩空行后保留三行");
    let image_row = collect_row(&item("img1", crate::backend::features::collect::CollectKind::Image, "风景.png", None, "", true));
    assert_eq!((image_row.title.as_str(), image_row.summary.as_str()), ("风景.png", "PNG"), "图片条目标题用显示名、摘要为真实格式");
    let file_row = collect_row(&item("file1", crate::backend::features::collect::CollectKind::File, "报告.pdf", Some("C:/x/报告.pdf"), "", true));
    assert_eq!(file_row.summary, "C:/x/报告.pdf", "文件摘要显示路径");
    let media_row = collect_row(&item("media1", CollectKind::Media, "语音备忘.mp3", Some("C:/x/语音备忘.mp3"), "", true));
    assert_eq!((media_row.title.as_str(), media_row.summary.as_str()), ("语音备忘.mp3", "音频"), "媒体条目标题用显示名、摘要识别出音频");
    assert!(media_row.source.is_none() && media_row.image.is_none());
    let missing = collect_row(&item("img2", crate::backend::features::collect::CollectKind::Image, "旧图.png", Some("C:/missing.png"), "", false));
    assert_eq!(missing.title, "旧图.png（不可用）");
    assert_eq!(missing.summary, "C:/missing.png\n源路径无法访问");
    assert!(missing.image.is_none() && missing.source.is_none(), "失效条目没有图像槽，只显示路径与原因");
}

/// Markdown 摊平：行内强调/链接只留文字、图片转「[图片：说明]」、代码与列表保留换行（页面 collectExcerpt 口径）。
#[test]
fn collect_excerpt_flattens_markdown_like_the_page()
{
    let source = "# 标题\n正文 **强调** [链接](https://example.com)\n\n```ts\nconst value = 1;\n```\n\n![说明](image.png)\n\n- 第一项\n- 第二项";
    let summary = collect_excerpt(source);
    assert!(summary.contains("正文 强调 链接"), "行内强调与链接摊平成文字：{summary}");
    assert!(summary.contains("const value = 1;"), "代码块内容保留：{summary}");
    assert!(summary.contains("[图片：说明]"), "图片转文字占位：{summary}");
    assert!(summary.contains("第一项\n第二项"), "列表项各占一行：{summary}");
    assert!(!summary.contains("**") && !summary.contains("链接](") && !summary.contains("]("), "不残留 Markdown 语法：{summary}");
}

/// 摘要压缩去掉空行与行首缩进，最多三行。
#[test]
fn long_collect_summary_uses_one_caption_per_reserved_line()
{
    use crate::native_ui::render::geometry_dump::keys;
    let long = "很长的无空格正文".repeat(30);
    let content = Content { collect: vec![CollectRow { title: "标题".into(), summary: format!("{long}\n第二行\n第三行\n不显示"), source: Some(CollectSource::Markdown(long.clone())), image: None }], ..Default::default() };
    let mut list = DrawList::new();
    content.draw(&mut list, "official.collect-box", "id", Rect::new(0., 0., 200., 240.), 28., Color::TRANSPARENT);
    let rows = list.commands().iter().enumerate().filter_map(|(i, command)| (list.tag_at(i) == Some(keys::COLLECT_ITEM_SUMMARY)).then_some(command)).collect::<Vec<_>>();
    assert_eq!(rows.len(), 3);
    let mut bottom = 0.;
    for (command, expected) in rows.into_iter().zip([long.as_str(), "第二行", "第三行"])
    {
        let DrawCommand::Caption { rect, text, .. } = command
        else
        {
            panic!("摘要应由原生单行省略")
        };
        assert_eq!(text, expected);
        assert!(rect.y >= bottom && rect.right() <= 200.);
        bottom = rect.bottom();
    }
}

#[test]
fn collect_summary_keeps_three_non_empty_lines()
{
    assert_eq!(compact_summary("  # 标题\n\n\n正文一\n  正文二  \n正文三\n正文四"), "# 标题\n正文一\n正文二");
    assert_eq!(compact_summary(""), "");
}

/// 真实保存 → 重读内容 → 绘制：同一收集项的新正文替换旧行，不残留旧内容。
///
/// 走真实的磁盘事实：`collect::create`/`save` 写入临时配置目录，`Content::read` 重读，
/// 再用同一条绘制入口产出文本指令（不是静态核对字段）。
#[test]
fn saved_collect_body_reaches_the_drawn_row()
{
    use crate::native_ui::render::content::Content;
    let root = std::env::temp_dir().join(format!("desktop-collect-save-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    std::fs::create_dir_all(&root).unwrap();
    let first = crate::backend::features::collect::create(&root, "第一版正文").expect("创建临时收集项");
    let scene: crate::contracts::WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
        "components": [{ "instanceId": "c1", "componentId": "official.collect-box", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 360, "height": 280 }, "stateVersion": 1, "state": {} }],
    }))
    .expect("收集箱场景");
    let preferences = crate::contracts::settings::ApplicationPreferences::default();
    let drawn = |content: &Content| {
        let mut list = DrawList::new();
        content.draw(&mut list, "official.collect-box", "c1", Rect::new(0., 0., 360., 280.), 28., Color::TRANSPARENT);
        list.commands()
            .iter()
            .filter_map(|command| match command
            {
                DrawCommand::Text { text, .. } | DrawCommand::Caption { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    let mut before = Content::read(&root, &scene, &preferences);
    let before_texts = drawn(&before);
    assert!(before_texts.iter().any(|text| text.contains("第一版正文")), "首次读取应画旧正文：{before_texts:?}");
    // 暂停在「旧读结果尚未合并」的位置：不人为睡眠，不把软件投影冒充桌面帧。
    let kind = crate::native_ui::render::content::RELOAD_COLLECT;
    let mut old_read = Content::read_kinds(&root, &scene, &preferences, kind);
    let started = std::time::Instant::now();
    crate::backend::features::collect::save(&root, &first.name, "第二版正文，保存后应刷新").expect("保存收集项");
    let saved = started.elapsed().as_micros();
    assert!(before.apply_collect_saved(&first.name, "第二版正文，保存后应刷新"));
    assert!(drawn(&before).iter().any(|text| text.contains("第二版正文")));
    let direct = started.elapsed().as_micros();
    before.merge_kinds(&mut old_read, kind);
    assert!(before.apply_collect_saved(&first.name, "第二版正文，保存后应刷新")); // 在途旧结果与保存消息按宿主顺序合并。
    let worker_start = started.elapsed().as_micros();
    let mut fresh = Content::read_kinds(&root, &scene, &preferences, kind);
    let read = started.elapsed().as_micros();
    before.merge_kinds(&mut fresh, kind);
    let adopted = started.elapsed().as_micros();
    let after_texts = drawn(&before);
    eprintln!("collect_fixture_us save={saved} direct_draw={direct} worker_start={worker_start} read_done={read} adopted={adopted} first_draw_list={} (software, no Tauri event or DWM)", started.elapsed().as_micros());
    assert!(after_texts.iter().any(|text| text.contains("第二版正文")), "保存后重读应画新正文：{after_texts:?}");
    assert!(!after_texts.iter().any(|text| text.contains("第一版正文")), "旧正文不应留在同一行：{after_texts:?}");
    std::fs::remove_dir_all(root).ok();
}

/// 事件只重读目标类别：天气刷新不动收集列表，收集刷新只换收集行。
#[test]
fn scoped_reload_preserves_other_content()
{
    use crate::native_ui::render::content::{Content, RELOAD_COLLECT, RELOAD_WEATHER};
    let root = std::env::temp_dir().join(format!("desktop-scoped-reload-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    std::fs::create_dir_all(&root).unwrap();
    let item = crate::backend::features::collect::create(&root, "第一版正文").expect("创建临时收集项");
    let scene: crate::contracts::WorkspaceSnapshot = serde_json::from_value(serde_json::json!({ "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [], "components": [] })).expect("空场景");
    let preferences = crate::contracts::settings::ApplicationPreferences::default();
    let mut content = Content::read(&root, &scene, &preferences);
    assert!(content.collect_name(0).is_some(), "初始内容有收集项");
    // 只重读天气：收集列表原样保留。
    let mut weather_only = Content::read_kinds(&root, &scene, &preferences, RELOAD_WEATHER);
    content.merge_kinds(&mut weather_only, RELOAD_WEATHER);
    assert!(content.collect_name(0).is_some(), "天气刷新不动收集列表");
    content.set_collect_hover("c1", Some(0));
    // 删除后再只重读收集：收集列表跟着变空，其它块不受影响。
    crate::backend::features::collect::delete(&root, &item.name).expect("删除临时收集项");
    let mut collect_only = Content::read_kinds(&root, &scene, &preferences, RELOAD_COLLECT);
    content.merge_kinds(&mut collect_only, RELOAD_COLLECT);
    assert!(content.collect_name(0).is_none(), "收集事件只换收集行");
    assert_eq!(content.collect_hover("c1"), None, "删除/重排不能留下旧行号的悬停");
    std::fs::remove_dir_all(root).ok();
}

/// 真实悬停与滚动后收集块指纹必须变化：逐块缓存不能复用旧列表。
#[test]
fn collect_key_tracks_hover_and_scroll()
{
    let content = Content::default();
    for row in [Some(0), Some(1), None]
    {
        let before = content.collect_key("hover");
        content.set_collect_hover("hover", row);
        assert_ne!(before, content.collect_key("hover"), "换到 {row:?} 必须重建这一行的所在块");
    }
    use crate::native_ui::render::content::{Content, RELOAD_COLLECT};
    let root = std::env::temp_dir().join(format!("desktop-collect-key-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    std::fs::create_dir_all(&root).unwrap();
    crate::backend::features::collect::create(&root, "第一版正文").expect("创建临时收集项");
    let scene: crate::contracts::WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
        "components": [{ "instanceId": "c1", "componentId": "official.collect-box", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 360, "height": 280 }, "stateVersion": 1, "state": {} }],
    }))
    .expect("收集箱场景");
    let preferences = crate::contracts::settings::ApplicationPreferences::default();
    let mut content = Content::read(&root, &scene, &preferences);
    let idle = content.collect_key("c1");
    content.set_hover("c1", Some("sort"));
    let hovered = content.collect_key("c1");
    assert_ne!(idle, hovered, "悬停变化必须换块指纹");
    content.set_collect_scroll("c1", 40.);
    assert_ne!(hovered, content.collect_key("c1"), "滚动后必须换块指纹");
    let before_merge = content.collect_key("c1");
    let mut partial = Content::read_kinds(&root, &scene, &preferences, RELOAD_COLLECT);
    content.merge_kinds(&mut partial, RELOAD_COLLECT);
    assert_ne!(before_merge, content.collect_key("c1"), "收集事件重读后必须换块指纹");
    std::fs::remove_dir_all(root).ok();
}

/// 映射图片与复制/移动图片走同一套内容预览：可用时向图像服务取缩略图并保留图片预览源，
/// 只有映射目标缺失才降级；媒体与普通文件不请求图像服务。
#[test]
fn mapped_image_rows_share_image_preview_and_missing_source_degrades()
{
    let fake = crate::native_ui::render::draw::ImageRef::new(std::sync::Arc::new(crate::backend::platform::windows::shell_image::ShellImage { width: 2, height: 1, bgra: vec![66, 58, 24, 255, 120, 144, 88, 255], data_url: String::new() }));
    let item = |kind: CollectKind, storage: CollectStorage, display_name: &str, path: Option<&str>, available: bool| crate::backend::features::collect::CollectItem { name: if kind == CollectKind::Text { "note.md".into() } else { "item-1".into() }, kind, storage, display_name: display_name.into(), path: path.map(str::to_string), content: String::new(), created_unix_ms: 0, pinned: false, available };
    let mapped = item(CollectKind::Image, CollectStorage::Mapping, "链接图.png", Some("C:/src/链接图.png"), true);
    let mut asked = Vec::new();
    let row = collect_row_with_provider(&mapped, |path| {
        asked.push(path.to_string());
        Some(fake.clone())
    });
    assert_eq!(asked, ["C:/src/链接图.png"], "映射图片按源路径走图像服务");
    assert_eq!((row.title.as_str(), row.summary.as_str()), ("链接图.png", "PNG"));
    assert!(row.image.is_some(), "映射图片保留缩略图");
    assert!(matches!(row.source, Some(CollectSource::Image(ref path)) if path.ends_with("链接图.png")), "映射图片保留悬停图片预览");
    let missing = item(CollectKind::Image, CollectStorage::Mapping, "旧链接图.png", Some("C:/src/旧链接图.png"), false);
    let row = collect_row_with_provider(&missing, |_| panic!("失效映射不应请求图像服务"));
    assert_eq!((row.title.as_str(), row.summary.as_str()), ("旧链接图.png（不可用）", "C:/src/旧链接图.png\n源路径无法访问"));
    assert!(row.image.is_none() && row.source.is_none(), "只有映射目标缺失才降级不可用");
    for kind in [CollectKind::Media, CollectKind::File]
    {
        let other = item(kind, CollectStorage::Mapping, "素材.mp3", Some("C:/src/素材.mp3"), true);
        let row = collect_row_with_provider(&other, |_| panic!("非图片内容不请求缩略图"));
        assert!(row.image.is_none() && row.source.is_none());
    }
}

/// 桌面读取真实映射图片时从内容类型出图与出预览源；源删除后仍保留行但降级不可用。
#[test]
fn mapped_image_content_read_uses_source_as_preview()
{
    let root = std::env::temp_dir().join(format!("desktop-collect-mapped-image-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    let source = root.join("linked-source.png");
    std::fs::create_dir_all(&root).unwrap();
    let file = std::fs::File::create(&source).unwrap();
    let mut encoder = png::Encoder::new(file, 96, 40);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().unwrap().write_image_data(&[10, 20, 30, 255].repeat(96 * 40)).unwrap();
    let received = crate::backend::features::collect::receive(&root, None, crate::backend::features::collect::IncomingContent::Files(vec![source.to_string_lossy().into_owned()]), "link", false).unwrap();
    assert_eq!((received.processed, received.had_move), (1, false));
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({ "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [], "components": [] })).unwrap();
    let p = ApplicationPreferences::default();
    let content = Content::read(&root, &scene, &p);
    assert_eq!(content.collect.len(), 1);
    assert_eq!(content.collect_meta[0].kind, CollectKind::Image, "映射图片读取为图片内容");
    let mapped = &content.collect[0];
    assert_eq!((mapped.title.as_str(), mapped.summary.as_str()), ("linked-source.png", "PNG"));
    assert!(mapped.image.is_some(), "映射图片应出现缩略图而非文件路径行");
    assert!(matches!(mapped.source, Some(CollectSource::Image(ref path)) if path == &source), "图片预览源指向映射源文件");
    std::fs::remove_file(&source).unwrap();
    let gone = Content::read(&root, &scene, &p);
    let row = &gone.collect[0];
    assert_eq!(row.title, "linked-source.png（不可用）");
    assert_eq!(row.summary, format!("{}\n源路径无法访问", source.display()));
    assert!(row.image.is_none() && row.source.is_none(), "只有源缺失时显示不可用");
    std::fs::remove_dir_all(&root).ok();
}

/// 桌面生产读取走 Shell 图像服务：纯解码回退因 4096 宽度上限拒绝的宽图仍能出缩略图（浮岛同源）。
#[test]
fn collect_read_with_shell_images_handles_wide_image_rejected_by_fallback()
{
    let _serial = COLLECT_THUMBS_TEST_SERIAL.lock().unwrap_or_else(|error| error.into_inner());
    let dir = std::env::temp_dir().join(format!("desktop-collect-shell-thumb-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    std::fs::create_dir_all(&dir).unwrap();
    let source = dir.join("wide.jpg");
    image::RgbImage::from_pixel(5000, 8, image::Rgb([10, 20, 30])).save(&source).unwrap();
    crate::backend::features::collect::receive(&dir, None, crate::backend::features::collect::IncomingContent::Files(vec![source.to_string_lossy().into_owned()]), "copy", false).unwrap();
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({ "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [], "components": [] })).unwrap();
    let p = ApplicationPreferences::default();
    let fallback = Content::read(&dir, &scene, &p);
    assert_eq!(fallback.collect.len(), 1);
    assert_eq!(fallback.collect[0].summary, "JPG");
    assert!(fallback.collect[0].source.is_some(), "可用图片保留图像槽");
    assert!(fallback.collect[0].image.is_none(), "无服务的纯解码回退受 4096 宽度上限拒绝，仅用于诊断/测试");
    let runtime = crate::backend::platform::shell::ImageRuntime::start().expect("Shell 图像 STA 应可启动");
    let first = Content::read_with_images(&dir, &scene, &p, Some(&runtime));
    assert_eq!(first.collect.len(), 1);
    assert_eq!(first.collect[0].summary, "JPG", "等待 Shell 时摘要仍是实际格式");
    let path = match first.collect[0].source.as_ref().expect("可用图片保留图像槽")
    {
        CollectSource::Image(path) => path.clone(),
        _ => panic!("应为图片源"),
    };
    let loaded = collect_thumbnail(&runtime, path.to_str().unwrap(), std::time::Instant::now() + std::time::Duration::from_secs(5));
    assert!(loaded.is_some(), "后台 Shell 提取完成后应得到宽图缩略图");
    let content = Content::read_with_images(&dir, &scene, &p, Some(&runtime));
    assert_eq!(content.collect.len(), 1);
    assert!(content.collect[0].image.is_some(), "桌面生产读取必须与浮岛共用 Shell 图像服务出缩略图");
    runtime.shutdown();
    std::fs::remove_dir_all(&dir).ok();
}

/// 四类筛选与分离：媒体是独立内容类型，文件不再叫文件映射；旧 state 缺少 media 时按默认显示。
#[test]
fn collect_view_filters_cover_media_and_file()
{
    let read = CollectView::read(&serde_json::json!({ "layout": "separated", "filters": { "text": true, "image": true, "media": false, "file": true } }));
    assert_eq!((read.separated, read.filters), (true, [true, true, false, true]));
    let old_state = CollectView::read(&serde_json::json!({ "layout": "mixed", "filters": { "text": true, "image": false, "file": false } }));
    assert_eq!((old_state.separated, old_state.filters), (false, [true, false, true, false]), "缺少 media 时按默认显示");
    let row = |title: &str| CollectRow { title: title.into(), summary: String::new(), source: None, image: None };
    let meta = |name: &str, kind: CollectKind| CollectMeta { available: true, name: name.into(), pinned: false, kind };
    let mut content = Content { clock: String::new().into(), weather: HashMap::new(), collect: vec![row("文件"), row("音频"), row("图片"), row("文本")], collect_meta: vec![meta("d.pdf", CollectKind::File), meta("c.mp3", CollectKind::Media), meta("b.png", CollectKind::Image), meta("a.md", CollectKind::Text)], collect_note: None, collect_image_width: 78., ..Default::default() };
    let area = Rect::new(0., 0., 300., 400.);
    let order = |content: &Content| content.collect_layout_for(area, "c1").iter().map(|(index, _)| *index).collect::<Vec<_>>();
    assert_eq!(order(&content), vec![0, 1, 2, 3], "默认混排沿用后端顺序");
    content.set_collect_view("c1", CollectView { separated: true, ..CollectView::default() });
    assert_eq!(order(&content), vec![3, 2, 1, 0], "分离按文本 → 图片 → 媒体 → 文件分组");
    content.set_collect_view("c1", CollectView { filters: [true, true, false, true], ..CollectView::default() });
    assert_eq!(order(&content), vec![0, 2, 3], "隐藏媒体只筛掉媒体内容，不按映射存储方式误伤图片");
}

/// 可用图片尚未出图时只是中性加载占位，摘要按真实扩展名；复制/移动/映射走同一呈现口径。
#[test]
fn available_image_placeholder_and_format_are_storage_independent()
{
    let item = |storage: CollectStorage, display: &str, path: &str, available: bool| CollectItem { name: "photo-item".into(), kind: CollectKind::Image, storage, display_name: display.into(), path: Some(path.into()), content: String::new(), created_unix_ms: 0, pinned: false, available };
    let root = collect_row_with_provider(&item(CollectStorage::RootFile, "照片", r"\\?\C:\collect\照片.PNG", true), |_| None);
    let mapped = collect_row_with_provider(&item(CollectStorage::Mapping, "照片", r"E:\素材\照片.png", true), |_| None);
    assert_eq!(root.summary, "PNG");
    assert_eq!(mapped.summary, "PNG", "实际格式由路径扩展名决定，不区分存储方式");
    for (row, expected) in [(&root, "PNG"), (&mapped, "PNG")]
    {
        assert_eq!(row.summary, expected);
        assert!(row.image.is_none(), "未就绪不应被当作不可用图片");
        assert!(matches!(row.source, Some(CollectSource::Image(_))), "可用图片始终保留图像槽");
    }
    for (name, format) in [("a.jpg", "JPG"), ("b.jpeg", "JPEG"), ("c.gif", "GIF"), ("d.PNG", "PNG")]
    {
        assert_eq!(collect_summary(&item(CollectStorage::Mapping, name, &format!("C:/x/{name}"), true)), format);
    }
    let mut content = Content { collect: vec![root], collect_meta: vec![CollectMeta { name: "photo-item".into(), available: true, pinned: false, kind: CollectKind::Image }], collect_image_width: 78., ..Default::default() };
    content.collect_meta[0].available = true;
    let mut list = DrawList::new();
    content.draw(&mut list, "official.collect-box", "id", Rect::new(0., 0., 360., 240.), 28., Color::TRANSPARENT);
    let texts: Vec<&str> = list
        .commands()
        .iter()
        .filter_map(|command| match command
        {
            DrawCommand::Caption { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(texts.contains(&"加载中"), "未就绪给中性加载占位：{texts:?}");
    assert!(!texts.iter().any(|text| text.contains("不可用")), "可用图片不得出现不可用字样：{texts:?}");
    assert!(texts.contains(&"PNG"), "行摘要显示实际格式");
    assert!(list.commands().iter().all(|command| !matches!(command, DrawCommand::Image { .. })), "未就绪不伪造缩略图");
}

/// 真正缺失的图片行只显示名称 + item.path + 原因，不再画「图片不可用」占位槽。
#[test]
fn missing_image_row_shows_path_and_reason_without_placeholder_slot()
{
    let missing = crate::backend::features::collect::CollectItem { name: "missing-item".into(), kind: CollectKind::Image, storage: CollectStorage::Mapping, display_name: "丢失的截图.jpg".into(), path: Some(r"D:\外部\丢失的截图.jpg".into()), content: String::new(), created_unix_ms: 0, pinned: false, available: false };
    let row = collect_row_with_provider(&missing, |_| panic!("不可用行不得请求缩略图"));
    assert_eq!(row.title, "丢失的截图.jpg（不可用）");
    assert_eq!(row.summary, "D:\\外部\\丢失的截图.jpg\n源路径无法访问");
    assert!(row.image.is_none() && row.source.is_none(), "不可用行不创建图像槽或预览源");
    let content = Content { collect: vec![row], collect_meta: vec![CollectMeta { name: "missing-item".into(), available: false, pinned: false, kind: CollectKind::Image }], collect_image_width: 78., ..Default::default() };
    let mut list = DrawList::new();
    content.draw(&mut list, "official.collect-box", "id", Rect::new(0., 0., 360., 240.), 28., Color::TRANSPARENT);
    let texts: Vec<&str> = list
        .commands()
        .iter()
        .filter_map(|command| match command
        {
            DrawCommand::Caption { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(texts.iter().any(|text| text.contains("丢失的截图.jpg")), "保留名称：{texts:?}");
    assert!(texts.iter().any(|text| text.contains(r"D:\外部\丢失的截图.jpg")), "显示 item.path：{texts:?}");
    assert!(texts.iter().any(|text| text == &"源路径无法访问"), "显示不可用原因：{texts:?}");
    assert!(!texts.iter().any(|text| matches!(*text, "图片不可用" | "加载中" | "暂无缩略图")), "不画图片占位冒充原因：{texts:?}");
    assert!(list.commands().iter().all(|command| !matches!(command, DrawCommand::Image { .. })), "不可用行没有缩略图");
    assert!(!list.commands().iter().any(|command| matches!(command, DrawCommand::FillRoundRect { radius: 4., .. })), "不可用行没有占位图像槽");
}

/// 后台回退/Shell 结果到达会写回统一完成表，下一次收集读取即显示缩略图，不依赖 UI 等待提取。
#[test]
fn asynchronous_thumbnail_completion_refreshes_collect_row()
{
    let _serial = COLLECT_THUMBS_TEST_SERIAL.lock().unwrap_or_else(|error| error.into_inner());
    let root = std::env::temp_dir().join(format!("desktop-collect-async-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    std::fs::create_dir_all(&root).unwrap();
    let source = root.join("async.png");
    image::RgbaImage::from_pixel(300, 100, image::Rgba([20, 80, 160, 255])).save(&source).unwrap();
    crate::backend::features::collect::receive(&root, None, crate::backend::features::collect::IncomingContent::Files(vec![source.to_string_lossy().into_owned()]), "copy", false).unwrap();
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({ "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [], "components": [] })).unwrap();
    let preferences = ApplicationPreferences::default();
    let runtime = crate::backend::platform::shell::ImageRuntime::start().expect("Shell 图像 STA 应可启动");
    let first = Content::read_with_images(&root, &scene, &preferences, Some(&runtime));
    assert_eq!(first.collect.len(), 1);
    let row = &first.collect[0];
    assert_eq!((row.title.as_str(), row.summary.as_str()), ("async.png", "PNG"));
    assert!(matches!(row.source, Some(CollectSource::Image(ref source)) if source.ends_with("async.png")));
    assert!(row.image.is_none(), "读取入口只排队，首行是可用的中性加载占位");
    let stored = match row.source.as_ref().unwrap()
    {
        CollectSource::Image(path) => path.clone(),
        _ => panic!("应为图片源"),
    };
    let loaded = collect_thumbnail(&runtime, stored.to_str().unwrap(), std::time::Instant::now() + std::time::Duration::from_secs(5));
    assert!(loaded.is_some(), "后台结果应进入统一完成表");
    let second = Content::read_with_images(&root, &scene, &preferences, Some(&runtime));
    assert!(second.collect[0].image.is_some(), "完成后重读收集行必须替换加载占位");
    assert_eq!(second.collect[0].summary, "PNG", "出图后仍是实际格式");
    assert_eq!(second.collect[0].title, "async.png");
    runtime.shutdown();
    std::fs::remove_dir_all(&root).ok();
}

/// 封锁橙行语言：收集箱行的选中/悬停走中性墨色行底 + 1px 发丝边，橙色只画在行顶 2px 焦点条上。
#[test]
fn wash_rows_use_neutral_fills_and_top_focus_bar()
{
    let row = |title: &str| CollectRow { title: title.into(), summary: "摘要".into(), source: Some(CollectSource::Markdown("正文".into())), image: None };
    let meta = |name: &str| CollectMeta { available: true, name: name.into(), pinned: false, kind: CollectKind::Text };
    let mut content = Content { clock: String::new().into(), weather: HashMap::new(), collect: vec![row("第一条"), row("第二条")], collect_meta: vec![meta("a.md"), meta("b.md")], collect_note: None, collect_image_width: 78., ..Default::default() };
    content.set_collect_view("c1", CollectView::default());
    assert_eq!(content.select_collect("c1", 0, false, false, true), ["a.md"]);
    content.set_collect_hover("c1", Some(1));
    let r = Rect::new(0., 0., 360., 280.);
    let header = 28.;
    let ink = Color::rgba(0xf2, 0xf4, 0xf7, 0xff);
    let focus = Color::rgba(0xa6, 0x76, 0x2e, 0xff);
    let border = Color::rgba(0x1c, 0x1a, 0x16, 0x33);
    // animate=false：关闭动效直接画整条，不启动重绘线程，测试不依赖时钟。
    let style = crate::native_ui::render::theme::RowStyle { focus, border, ink, focus_top: true, wash: true, animate: false, duration_ms: 500. };
    let mut list = DrawList::new();
    content.draw_with_params(&mut list, "official.collect-box", "c1", r, header, ink, &crate::native_ui::render::ui_params::UiParams::baseline(), &style, &mut Default::default(), std::time::Instant::now());
    let area = Rect::new(r.x + 10., r.y + header + 6., (r.width - 20.).max(0.), (r.height - header - 12.).max(0.));
    let (list_area, _, _) = content.collect_bands(area);
    let rows = content.collect_rows_in(list_area, "c1");
    let selected_rect = rows.iter().find(|(index, _, _)| *index == 0).expect("选中行可见").1;
    let hovered_rect = rows.iter().find(|(index, _, _)| *index == 1).expect("悬停行可见").1;
    let boxed = |rect: Rect| Rect::new(rect.x + 0.5, rect.y + 0.5, (rect.width - 1.).max(0.), (rect.height - 1.).max(0.));
    let commands = list.commands();
    assert!(commands.iter().any(|command| matches!(command, DrawCommand::FillRoundRect { rect, color, .. } if *rect == boxed(selected_rect) && *color == ink.with_alpha(0.10))), "选中行底为中性墨色 10%：{commands:?}");
    assert!(commands.iter().any(|command| matches!(command, DrawCommand::FillRoundRect { rect, color, .. } if *rect == boxed(hovered_rect) && *color == ink.with_alpha(0.06))), "悬停行底为中性墨色 6%");
    assert!(commands.iter().any(|command| matches!(command, DrawCommand::StrokeRoundRect { rect, color, width, .. } if *rect == boxed(selected_rect) && *width == 1.0 && *color == border)), "行边框回到 1px 中性发丝边");
    for rect in [selected_rect, hovered_rect]
    {
        assert!(commands.iter().any(|command| matches!(command, DrawCommand::FillRoundRect { rect: r, radius, color } if *r == Rect::new(rect.x, rect.y, rect.width, 2.0) && *radius == 0.0 && *color == focus)), "行顶 2px 焦点条取界面焦点色：{rect:?}");
    }
    assert!(!commands.iter().any(|command| matches!(command, DrawCommand::FillRoundRect { rect, color, .. } if *rect == boxed(selected_rect) && *color == ink.with_alpha(0.22))), "选中不再是旧的高亮整底");
}

/// 收集箱角色字号（加性模型）：标准字号 12–18 统一平移全部角色，显式 fontOffset 只取代默认 Δ；
/// 卡片标题组件键缺失回退 official.title.fontOffset，行标题/摘要各自独立，越界回退默认 Δ。
#[test]
fn collect_typography_roles_follow_standard_size_and_offsets()
{
    use crate::native_ui::render::typography::Role;
    let near = |actual: f32, expected: f32| (actual - expected).abs() < 0.001;
    let mut content = Content::default();
    let baseline = content.collect_face();
    assert_eq!((baseline.typography.standard(), baseline.header_title, baseline.subtitle, baseline.row_title, baseline.row_detail, baseline.status), (13., 10., 12., 12., 11., 13.), "13px 基线：标题 Δ−3、摘要 Δ−1、行标题 Δ−1、行摘要 Δ−2、状态/折叠摘要 Δ0");
    // 标准 18：所有角色一起平移，Δ 保持默认。
    let mut p = ApplicationPreferences { font_size: 18, ..Default::default() };
    content.apply_display_preferences(&p);
    let face = content.collect_face();
    assert_eq!(face.typography.standard(), 18.);
    assert!(near(face.header_title, 15.) && near(face.subtitle, 17.) && near(face.row_title, 17.) && near(face.row_detail, 16.) && near(face.status, 18.), "{face:?}");
    assert!(near(face.title_offset, -3.) && near(face.row_title_offset, -1.) && near(face.row_detail_offset, -2.));
    // 显式组件差值取代默认 Δ，不是与默认 Δ 相加。
    p.font_size = 13;
    p.ui_params.insert("official.collect-box.title.fontOffset".into(), 2.);
    p.ui_params.insert("official.collect-box.row.title.fontOffset".into(), 4.);
    p.ui_params.insert("official.collect-box.row.detail.fontOffset".into(), -4.);
    content.apply_display_preferences(&p);
    let face = content.collect_face();
    assert!(near(face.header_title, 15.), "13+2（不是 13−3+2）：{face:?}");
    assert!(near(face.row_title, 17.) && near(face.row_detail, 9.) && near(face.status, 13.) && near(face.subtitle, 12.));
    assert!(near(face.title_offset, 2.) && near(face.row_title_offset, 4.) && near(face.row_detail_offset, -4.));
    // 全局键回退：卡片标题用 official.title.fontOffset，行键缺失仍按各自默认 Δ。
    let mut global = ApplicationPreferences { font_size: 13, ..Default::default() };
    global.ui_params.insert("official.title.fontOffset".into(), 4.);
    content.apply_display_preferences(&global);
    let face = content.collect_face();
    assert!(near(face.header_title, 17.), "全局差值取代收集标题默认 Δ−3：{face:?}");
    assert!(near(face.title_offset, 4.));
    assert!(near(face.row_title, 12.) && near(face.row_detail, 11.), "行角色不跟随全局卡片标题键");
    // 组件键压过全局键。
    let mut both = global.clone();
    both.ui_params.insert("official.collect-box.title.fontOffset".into(), 1.);
    content.apply_display_preferences(&both);
    let face = content.collect_face();
    assert!(near(face.header_title, 14.), "组件键优先：13+1：{face:?}");
    let params = crate::native_ui::render::ui_params::UiParams::load(&both);
    let fixture_title = crate::native_ui::render::workspace_scene::title_size_typography("official.collect-box", Role::ReducedCardTitle, &both, &params);
    assert!(near(fixture_title, face.header_title), "夹具标题契约与收集标题角色同源：{fixture_title} vs {}", face.header_title);
    // 越界回退默认；上界 +14 有效。
    let mut out = ApplicationPreferences { font_size: 13, ..Default::default() };
    out.ui_params.insert("official.collect-box.row.title.fontOffset".into(), -20.);
    out.ui_params.insert("official.collect-box.row.detail.fontOffset".into(), 14.);
    out.ui_params.insert("official.collect-box.title.fontOffset".into(), 99.);
    content.apply_display_preferences(&out);
    let face = content.collect_face();
    assert!(near(face.row_title, 12.), "越界 row.title 回退 Δ−1：{face:?}");
    assert!(near(face.row_detail, 27.), "row.detail 上界 Δ+14 直接取代默认 Δ−2：13+14=27：{face:?}");
    assert!(near(face.header_title, 10.) && near(face.title_offset, -3.), "越界卡片标题回退默认 Δ−3：{face:?}");
    assert!(near(face.row_title_offset, -1.) && near(face.row_detail_offset, 14.));
    // 标准字号越小角色越小，但 12 仍由标准角色的 Δ 派生。
    content.apply_display_preferences(&ApplicationPreferences { font_size: 12, ..Default::default() });
    let face = content.collect_face();
    assert!(near(face.header_title, 9.) && near(face.subtitle, 11.) && near(face.row_title, 11.) && near(face.row_detail, 10.) && near(face.status, 12.), "{face:?}");
}

/// 行盒：标题/摘要行高与字号一起增长，摘要最多三行；图片槽固定为宽×2/3，文字再长也不缩放槽。
#[test]
fn collect_row_metrics_follow_typography_and_keep_fixed_slot()
{
    let near = |actual: f32, expected: f32| (actual - expected).abs() < 0.01;
    let text = CollectRow { title: "标题".into(), summary: "一\n二\n三\n四".into(), source: Some(CollectSource::Markdown("正文".into())), image: None };
    let image = CollectRow { title: "图片".into(), summary: "PNG".into(), source: Some(CollectSource::Image(std::path::PathBuf::from("C:/x.png"))), image: None };
    let image_only = CollectRow { title: "只有图".into(), summary: String::new(), source: Some(CollectSource::Image(std::path::PathBuf::from("C:/y.png"))), image: None };
    let rows = vec![text.clone(), image.clone(), image_only.clone()];
    let mut content = Content { collect: rows, collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    let base = content.collect_face();
    assert!(near(base.row_title_line(), 20.) && near(base.row_detail_line(), 19.5), "13px 基线的行高常量原样保留");
    // 基线：文字行 20 + 三行摘要 3×19.5 + 内距 12 + 边框 2；图片行至少容纳 78×52 槽，四行原文只取三行。
    assert!(near(content.collect_total_height("c1"), (20. + 3. * 19.5 + 14.) + 6. + (52. + 14.) + 6. + (52. + 14.) + 6.));
    let outer = Rect::new(0., 0., 360., 360.);
    let mut base_list = DrawList::new();
    content.draw(&mut base_list, "official.collect-box", "c1", outer, 28., Color::TRANSPARENT);
    fn captions(list: &DrawList) -> Vec<(&str, Rect, f32)>
    {
        list.commands()
            .iter()
            .filter_map(|command| match command
            {
                DrawCommand::Caption { rect, text, size, .. } => Some((text.as_str(), *rect, *size)),
                _ => None,
            })
            .collect()
    }
    let base_caps = captions(&base_list);
    let title = base_caps.iter().find(|(text, ..)| *text == "标题").copied().expect("第一行标题");
    assert_eq!(title.2, 12.);
    assert!(near(title.1.height, 20.));
    let summaries = base_caps.iter().filter(|(text, ..)| matches!(*text, "一" | "二" | "三" | "四")).collect::<Vec<_>>();
    assert_eq!(summaries.iter().map(|(text, ..)| *text).collect::<Vec<_>>(), vec!["一", "二", "三"], "最多三行单行 Caption");
    for (index, (_, rect, size)) in summaries.iter().enumerate()
    {
        assert_eq!(*size, 11.);
        assert!(near(rect.height, 19.5) && near(rect.y, title.1.y + 20. + index as f32 * 19.5), "摘要按 19.5 行距排列：{rect:?}");
    }
    // 标准 18 + 显式行差值上界：标题/摘要最终 32，行高与实测同比；图片槽随图片宽度偏好为 120×80，不受字号影响。
    let mut p = ApplicationPreferences { font_size: 18, ..Default::default() };
    p.ui_params.insert("official.collect-box.row.title.fontOffset".into(), 14.);
    p.ui_params.insert("official.collect-box.row.detail.fontOffset".into(), 14.);
    p.collect_image_preview_width = 120;
    content.apply_display_preferences(&p);
    let face = content.collect_face();
    assert_eq!((face.row_title, face.row_detail), (32., 32.));
    let title_h = face.row_title_line();
    let summary_h = face.row_detail_line();
    assert!(title_h > 20. && summary_h > 19.5, "实测行高随字号增长：{title_h}/{summary_h}");
    let slot_h = 120. * 2. / 3.;
    assert!(near(slot_h, 80.));
    let text_height = title_h + 3. * summary_h + 14.;
    let image_height = (title_h + summary_h).max(slot_h) + 14.;
    let image_only_height = title_h.max(slot_h) + 14.;
    assert!(near(content.collect_total_height("c1"), text_height + 6. + image_height + 6. + image_only_height + 6.), "行高 = max(文字块, 固定图片槽) + 内距 12 + 边框 2");
    let mut large = DrawList::new();
    content.draw(&mut large, "official.collect-box", "c1", outer, 28., Color::TRANSPARENT);
    let large_caps = captions(&large);
    let title = large_caps.iter().find(|(text, ..)| *text == "标题").copied().expect("大字号标题");
    assert_eq!(title.2, 32.);
    assert!(near(title.1.height, title_h), "标题行盒取角色实测行高：{title:?}");
    let summaries = large_caps.iter().filter(|(text, ..)| matches!(*text, "一" | "二" | "三" | "四")).collect::<Vec<_>>();
    assert_eq!(summaries.iter().map(|(text, ..)| *text).collect::<Vec<_>>(), vec!["一", "二", "三"]);
    for (index, (_, rect, size)) in summaries.iter().enumerate()
    {
        assert_eq!(*size, 32.);
        assert!(near(rect.height, summary_h) && near(rect.y, title.1.y + title_h + index as f32 * summary_h), "摘要按角色行高排列：{rect:?}");
    }
    // 可用图片未就绪：中性占位仍占 120×80 槽；行高不被字号缩小，也不被文字反向撑大槽。
    let placeholder = large_caps.iter().find(|(text, ..)| *text == "加载中").copied().expect("中性加载占位");
    assert!(near(placeholder.1.width, 120.) && near(placeholder.1.height, 80.), "图片槽固定宽×2/3：{:?}", placeholder.1);
    assert_eq!(placeholder.2, face.row_detail, "占位文字用行摘要角色字号");
    let slot = large
        .commands()
        .iter()
        .find_map(|command| match command
        {
            DrawCommand::FillRoundRect { rect, radius, .. } if (rect.width - 120.).abs() < 0.01 && (rect.height - 80.).abs() < 0.01 => Some(*rect),
            _ => None,
        })
        .expect("槽背景仍为 120×80");
    assert!((slot.width / slot.height - 1.5).abs() < 0.01 && placeholder.1.x == slot.x && placeholder.1.y == slot.y);
    // 无摘要图片行的标题行高（32px 角色约 53.3）仍小于固定槽 80，行高继续由槽决定（不因字号放大而缩小槽）。
    assert!(title_h < slot_h && near(image_only_height, slot_h + 14.), "title_h={title_h} slot={slot_h}");
}

/// 状态栏/投放带：高度取状态角色行高 + 4.5 且不低于 24；18px 标准时增长并压缩列表区；三条带互不重叠，过矮不切带。
#[test]
fn collect_status_and_drop_bands_follow_status_role()
{
    let near = |actual: f32, expected: f32| (actual - expected).abs() < 0.01;
    let mut content = Content::default();
    let area = Rect::new(10., 24., 300., 200.);
    let (list, drop, status) = content.collect_bands(area);
    assert!(near(list.height, 152.) && near(drop.y, 176.) && near(drop.height, 24.) && near(status.y, 200.) && near(status.height, 24.) && near(status.bottom(), area.bottom()), "13px 基线两条带各 24：{list:?}/{drop:?}/{status:?}");
    assert!(near(list.bottom(), drop.y) && near(drop.bottom(), status.y), "列表、投放带、状态栏首尾相接互不重叠");
    let p = ApplicationPreferences { font_size: 18, ..Default::default() };
    content.apply_display_preferences(&p);
    let face = content.collect_face();
    let line = face.status_line();
    let band = face.status_band();
    assert_eq!(face.status, 18.);
    assert!(line > 19.5 && near(band, (line + 4.5).max(24.)) && band > 24., "状态文字 18px 实测行高带动带高增长：line={line}, band={band}");
    let (list, drop, status) = content.collect_bands(area);
    assert!(near(list.height, area.height - 2. * band), "列表区 = 内容盒 − 两条派生带高");
    assert!(near(drop.y, list.bottom()) && near(drop.bottom(), status.y) && near(status.bottom(), area.bottom()));
    assert!(near(drop.height, band) && near(status.height, band) && drop.y > 152., "投放带/状态栏同步增长");
    // 恰好三倍带高才切带；再矮一点点就整体留给列表，不产生互相重叠的带。
    let exact = Rect::new(0., 0., 300., band * 3.);
    let (list_exact, drop_exact, status_exact) = content.collect_bands(exact);
    assert!(near(list_exact.height, band) && near(drop_exact.y, band) && near(status_exact.y, band * 2.));
    let tiny = Rect::new(0., 0., 300., band * 3. - 0.5);
    let (list_tiny, drop_tiny, status_tiny) = content.collect_bands(tiny);
    assert!(near(list_tiny.height, tiny.height) && drop_tiny.height == 0. && status_tiny.height == 0., "过矮内容盒不切带");
    // 状态文案用状态角色字号，盒高 = 整条状态栏；空态/失败行盒按状态行高截断。
    let rows = (0..4).map(|index| CollectRow { title: format!("第{index}条"), summary: "摘要".into(), source: Some(CollectSource::Markdown(String::new())), image: None }).collect::<Vec<_>>();
    let mut listed = Content { collect: rows, collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    listed.apply_display_preferences(&p);
    let outer = Rect::new(0., 0., 340., 260.);
    let mut draw = DrawList::new();
    listed.draw(&mut draw, "official.collect-box", "c1", outer, 28., Color::TRANSPARENT);
    let content_area = Rect::new(outer.x + 10., outer.y + 28. + 6., outer.width - 20., outer.height - 28. - 12.);
    let (_, _, status_bar) = listed.collect_bands(content_area);
    let status_caption = draw
        .commands()
        .iter()
        .find_map(|command| match command
        {
            DrawCommand::Caption { rect, text, size, .. } if text == "4 项" => Some((*rect, *size)),
            _ => None,
        })
        .expect("状态栏文案");
    assert_eq!(status_caption.1, face.status);
    assert!(near(status_caption.0.y, status_bar.y) && near(status_caption.0.height, status_bar.height), "状态 Caption 占整条派生状态栏：{:?} vs {:?}", status_caption.0, status_bar);
    let mut empty = Content::default();
    empty.apply_display_preferences(&p);
    let mut empty_draw = DrawList::new();
    empty.draw(&mut empty_draw, "official.collect-box", "e1", outer, 28., Color::TRANSPARENT);
    let empty_caption = empty_draw
        .commands()
        .iter()
        .find_map(|command| match command
        {
            DrawCommand::Caption { rect, text, size, .. } if text == "暂无收集项" => Some((*rect, *size)),
            _ => None,
        })
        .expect("空态文案");
    assert_eq!(empty_caption.1, face.status);
    assert!(near(empty_caption.0.height, face.status_line()), "空态行盒按状态角色行高：{:?}", empty_caption.0);
}

/// 折叠/展开标题轨道及收起高度按角色派生：标准 18 + 标题差值上界时标题行 47px，两行块不裁切、按钮仍固定 24；
/// 外壳、内容盒与命中同源（component_shell_rects 一并验证）。
#[test]
fn collect_header_track_and_closed_height_follow_title_role()
{
    use crate::native_ui::render::geometry::{DpiScale, HostGeometry, PixelRect};
    let near = |actual: f32, expected: f32| (actual - expected).abs() < 0.01;
    let scene = |collapsed: bool| -> WorkspaceSnapshot {
        serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
            "components": [{ "instanceId": "c1", "componentId": "official.collect-box", "monitorId": "A", "bounds": { "left": 40, "top": 40, "width": 420, "height": 300 }, "stateVersion": 1, "state": {} }],
            "tileAppearances": { "component:c1": { "titleMode": "fixed", "buttonMode": "hover", "collapsed": collapsed, "autoExpand": false } }
        }))
        .unwrap()
    };
    let p = ApplicationPreferences { font_size: 18, ..Default::default() };
    let mut p = p;
    p.ui_params.insert("official.collect-box.title.fontOffset".into(), 14.);
    let geometry = HostGeometry::for_work_area(PixelRect::new(0, 0, 900, 600), DpiScale::new(96));
    let mut content = Content::default();
    content.apply_display_preferences(&p);
    let face = content.collect_face();
    assert_eq!((face.header_title, face.subtitle), (32., 17.));
    assert!(near(face.header_line(), 47.));
    let sub_line = face.subtitle_line();
    assert!(sub_line > 14.4);
    let closed = (47. + 6. + sub_line + 8.).max(56.);
    let expanded = (47.0_f32 + 4.0_f32).max(28.0_f32);
    assert!(near(face.closed_height(), closed) && near(face.expanded_track(), expanded));
    assert!(closed > 56. && expanded > 28., "大字号时卡片收起高与标题轨道只增长：closed={closed}, expanded={expanded}");
    // 展开态：标题轨道 = 标题行 + 4（不低于 28），内容视口随之互挤；卡片外框仍是用户边界。
    let expanded_scene = scene(false);
    let c = &expanded_scene.components[0];
    let a = expanded_scene.tile_appearances.get("component:c1");
    let (r, header) = crate::native_ui::render::workspace_scene::component_shell_rects(c, a, &p, geometry);
    assert!(near(header, expanded) && near(r.height, 300.), "展开轨道跟角色字号：r={r:?} header={header}");
    let area = crate::native_ui::render::workspace_scene::component_content_box(&expanded_scene, &p, "A", geometry, "c1").expect("展开内容盒");
    assert!(near(area.y, r.y + header + 6.) && near(area.height, r.height - header - 12.), "内容盒与轨道同源：{area:?}");
    let layout = crate::native_ui::render::workspace_scene::collect_header_layout(r, header, &face, false);
    assert!(near(layout.title.height, 47.) && near(layout.title.y, r.y + 4.), "标题 47px 在 51px 轨道内垂直居中：{:?}", layout.title);
    for button in [layout.sort, layout.create, layout.collapse]
    {
        assert!(near(button.width, 24.) && near(button.height, 24.) && button.y >= r.y && button.bottom() <= r.y + header, "工具列仍为 24×24 且不越出轨道：{button:?}");
    }
    // 收起态：外框收起到派生高度，轨道 = 高度 − 4；标题 + 摘要两行块完整落位不裁切。
    let collapsed_scene = scene(true);
    let c = &collapsed_scene.components[0];
    let a = collapsed_scene.tile_appearances.get("component:c1");
    let (r, track) = crate::native_ui::render::workspace_scene::component_shell_rects(c, a, &p, geometry);
    assert!(near(r.height, closed) && near(track, closed - 4.) && r.height > 56., "收起高度跟角色块高增长：r={r:?} track={track}");
    let layout = crate::native_ui::render::workspace_scene::collect_header_layout(r, track, &face, true);
    assert!(near(layout.title.height, 47.) && layout.title.y >= r.y + 2., "标题从轨道顶部内距开始：{:?}", layout.title);
    let subtitle = layout.subtitle.expect("有摘要时给第二行");
    assert!(near(subtitle.height, sub_line) && near(subtitle.y, layout.title.y + 47. + 6.), "摘要跟随标题并保持 6 DIP 间距：{subtitle:?}");
    assert!(subtitle.bottom() <= r.y + 2. + track + 0.01, "两行块底边不越出标题轨道：{subtitle:?} vs {}", r.y + 2. + track);
    assert!(layout.collapse.y >= r.y + 2. && layout.collapse.bottom() <= r.y + 2. + track && near(layout.collapse.height, 24.) && near(layout.collapse.right(), r.right() - 6.), "折叠按钮固定 24 并贴右内距：{:?}", layout.collapse);
    // 基线（13px）仍为 56 / 52 / 28，既有契约不受大字号公式影响。
    let baseline = CollectFace::default();
    assert!(near(baseline.closed_height(), 56.) && near(baseline.expanded_track(), 28.) && near(baseline.header_line(), 15.));
}

/// 滚动范围、滚动条、行命中都按当前角色行高重算：大字号下滚动范围变大、滑块仍在同一列表区、行命中只落在真实可见行。
#[test]
fn collect_scroll_range_and_row_hit_follow_row_face()
{
    let near = |actual: f32, expected: f32| (actual - expected).abs() < 0.01;
    let rows = (0..6).map(|index| CollectRow { title: format!("第{index}条"), summary: "第一行\n第二行".into(), source: Some(CollectSource::Markdown(String::new())), image: None }).collect::<Vec<_>>();
    let mut p = ApplicationPreferences { font_size: 18, ..Default::default() };
    p.ui_params.insert("official.collect-box.row.detail.fontOffset".into(), 14.);
    let mut content = Content { collect: rows, collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    let baseline_row = 20. + 2. * 19.5 + 14.;
    content.apply_display_preferences(&p);
    let face = content.collect_face();
    let row_height = (face.row_title_line() + 2. * face.row_detail_line() + 14.).max(0.);
    assert!(row_height > baseline_row + 20., "角色行高增长带动行盒：{row_height} vs {baseline_row}");
    let component_area = Rect::new(10., 34., 320., 180.);
    let (list, drop, status) = content.collect_bands(component_area);
    assert!(list.height > 0. && drop.height > 24. && status.height > 24.);
    let total = content.collect_total_height("c1");
    assert!(near(total, 6. * (row_height + 6.)), "总高 = 6 行（角色行盒 + 6 间距）");
    assert!(near(content.collect_scroll_max(list, "c1"), total - list.height));
    let max = content.collect_scroll_max(list, "c1");
    assert!(max > 0.);
    let (track, _thumb) = content.collect_scrollbar(list, "c1").expect("内容溢出时有滑块");
    assert!(near(track.height, list.height) && near(track.width, 4.), "滚动条仍贴列表区右侧 4 DIP，高度 = 列表区");
    content.set_collect_scroll("c1", max);
    let (_, thumb_end) = content.collect_scrollbar(list, "c1").expect("滚到底仍有滑块");
    assert!(near(content.collect_scroll("c1"), max) && near(thumb_end.bottom(), list.bottom()), "滚到底滑块贴列表区底：{:?}", thumb_end);
    let layout = content.collect_layout_for(list, "c1");
    assert!(!layout.is_empty(), "滚到底仍应看到末尾行");
    for (_, rect) in &layout
    {
        assert!(rect.y >= list.y - 0.01 && rect.bottom() <= list.bottom() + 0.01, "可见行裁在列表区，不侵入投放带/状态栏：{rect:?}");
    }
    let (last_index, last_rect) = layout.last().expect("最后一行可见");
    let hit = (last_rect.x + 2., last_rect.y + last_rect.height.min(4.) / 2.);
    assert_eq!(content.collect_row_at(list, "c1", hit), Some(*last_index), "命中与可见行矩形同源");
    assert_eq!(content.collect_row_at(list, "c1", (drop.x + 2., drop.y + 2.)), None, "投放带不属于任何行");
    assert_eq!(content.collect_row_at(list, "c1", (list.x + 2., list.y - 1.)), None, "列表区上方不命中");
    // 大字号 + 高内容盒：之前放不下的 6 行在足够高的列表区可全部容纳，不滚动。
    let tall = Rect::new(10., 34., 320., total + 2. * face.status_band() + 8.);
    let (tall_list, ..) = content.collect_bands(tall);
    assert!(tall_list.height > total && content.collect_scroll_max(tall_list, "c1") == 0., "足够高时无需滚动");
}

/// 块指纹：标准字号/显式差值/字体代次任一变化都必须换 collect_key，相同快照保持稳定。
#[test]
fn collect_key_tracks_font_roles_and_generation()
{
    let row = CollectRow { title: "标题".into(), summary: String::new(), source: Some(CollectSource::Markdown(String::new())), image: None };
    let mut content = Content { collect: vec![row], collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    let baseline = content.collect_key("c1");
    let mut p = ApplicationPreferences { font_size: 13, ..Default::default() };
    p.ui_params.insert("official.collect-box.row.title.fontOffset".into(), 3.);
    content.apply_display_preferences(&p);
    let key = content.collect_key("c1");
    assert_ne!(key, baseline, "行标题显式差值改变行盒后必须重建块");
    content.apply_display_preferences(&p);
    assert_eq!(content.collect_key("c1"), key, "相同角色快照指纹稳定");
    let mut standard = ApplicationPreferences { font_size: 18, ..Default::default() };
    standard.ui_params.insert("official.collect-box.row.title.fontOffset".into(), 3.);
    content.apply_display_preferences(&standard);
    let key_18 = content.collect_key("c1");
    assert_ne!(key_18, key, "标准字号变化后必须换块指纹");
    standard.ui_params.insert("official.collect-box.row.title.fontOffset".into(), 7.);
    content.apply_display_preferences(&standard);
    assert_ne!(content.collect_key("c1"), key_18, "同标准字号下差值变化也必须换指纹");
    let key_roles = content.collect_key("c1");
    // 字体代次：文本测量器换代后也不能复用旧块。
    let _ = crate::native_ui::render::text_metrics::adopt_font("collect-key-font-a", None);
    let key_generation_a = content.collect_key("c1");
    assert_ne!(key_generation_a, key_roles, "字体代次变化必须换块指纹");
    let _ = crate::native_ui::render::text_metrics::adopt_font("collect-key-font-b", None);
    assert_ne!(content.collect_key("c1"), key_generation_a, "再次换代仍须换指纹");
}

fn fake_shell_result() -> Option<std::sync::Arc<crate::backend::platform::windows::shell_image::ShellImage>> { Some(std::sync::Arc::new(crate::backend::platform::windows::shell_image::ShellImage { width: 2, height: 1, bgra: vec![24, 58, 66, 255, 88, 144, 120, 255], data_url: String::new() })) }

/// 首次失败可重试、首次慢仍等结果、Shell 慢也不阻止本地回退，持续失败返回空且不冒充不可用。
#[test]
fn thumbnail_attempts_retry_first_failure_and_accept_slow_or_fallback()
{
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;
    // 首次 Shell 失败，第二次成功：可用项目保持可用并最终出图。
    let requests = AtomicU32::new(0);
    let retried = settle_collect_thumbnail(
        "retry.png",
        96,
        || {
            let attempt = requests.fetch_add(1, Ordering::SeqCst);
            let (sender, receiver) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = sender.send(if attempt == 0 { None } else { fake_shell_result() });
            });
            Some(receiver)
        },
        |_, _| None,
        || true,
        Duration::from_secs(1),
        Duration::ZERO,
        3,
    );
    assert!(retried.is_some(), "首次失败后重试成功必须能出图");
    assert_eq!(requests.load(Ordering::SeqCst), 2, "失败后重试一次，不永远停在占位");

    // 首次 Shell 慢但在截止后返回成功：慢提取本身不算失败，也不把行降级。
    let slow_requests = AtomicU32::new(0);
    let slow = settle_collect_thumbnail(
        "slow.png",
        96,
        || {
            slow_requests.fetch_add(1, Ordering::SeqCst);
            let (sender, receiver) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(25));
                let _ = sender.send(fake_shell_result());
            });
            Some(receiver)
        },
        |_, _| None,
        || true,
        Duration::from_secs(1),
        Duration::ZERO,
        1,
    );
    assert!(slow.is_some(), "首次慢请求结果到达后仍应出图，不误判不可用");
    assert_eq!(slow_requests.load(Ordering::SeqCst), 1);

    // Shell 长时间不返回时，本地回退先成功即可出图，不被慢 STA 拖住。
    let (shell_sender, shell_receiver) = std::sync::mpsc::channel();
    let mut pending = Some(shell_receiver);
    let shell_request_calls = std::sync::Arc::new(AtomicU32::new(0));
    let shell_request_calls_for = shell_request_calls.clone();
    let fallback_calls = AtomicU32::new(0);
    let fallback_image = ImageRef::new(fake_shell_result().unwrap());
    let fallback = settle_collect_thumbnail(
        "fallback.png",
        96,
        move || {
            shell_request_calls_for.fetch_add(1, Ordering::SeqCst);
            pending.take()
        },
        |_, _| {
            fallback_calls.fetch_add(1, Ordering::SeqCst);
            Some(fallback_image.clone())
        },
        || true,
        Duration::from_secs(1),
        Duration::ZERO,
        1,
    );
    assert!(fallback.is_some(), "回退应先于慢 Shell 给出完整缩略图");
    assert_eq!(fallback_calls.load(Ordering::SeqCst), 1);
    assert_eq!(shell_request_calls.load(Ordering::SeqCst), 0, "回退成功不排 Shell，不留迟到任务覆盖");
    drop(shell_sender); // 释放未完成的 Shell 通道，不让测试线程泄漏。

    // 持续失败：耗尽重试后返回空（保持中性占位），不会写成不可用。
    let failures = AtomicU32::new(0);
    let failed = settle_collect_thumbnail(
        "broken.png",
        96,
        || {
            failures.fetch_add(1, Ordering::SeqCst);
            let (sender, receiver) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let _ = sender.send(None);
            });
            Some(receiver)
        },
        |_, _| None,
        || true,
        Duration::from_secs(1),
        Duration::ZERO,
        2,
    );
    assert!(failed.is_none());
    assert_eq!(failures.load(Ordering::SeqCst), 2, "持续失败只在后台有限重试");
}

/// 本地回退覆盖常见首帧格式，也接受项目根目录的 `\\?\` 扩展路径；输出统一限制在 96px 目标内。
#[test]
fn fallback_thumbnail_decodes_common_formats_and_verbatim_paths()
{
    let root = std::env::temp_dir().join(format!("desktop-collect-fallback-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    std::fs::create_dir_all(&root).unwrap();
    for (name, format) in [("sample.png", "png"), ("sample.jpg", "jpg"), ("sample.gif", "gif")]
    {
        let path = root.join(name);
        if format == "jpg"
        {
            image::RgbImage::from_pixel(240, 120, image::Rgb([30, 70, 150])).save(&path).unwrap();
        }
        else
        {
            image::RgbaImage::from_pixel(240, 120, image::Rgba([30, 70, 150, 255])).save(&path).unwrap();
        }
        let verbatim = std::path::PathBuf::from(format!(r"\\?\{}", path.display()));
        let image = decode_thumbnail_fallback(&verbatim, COLLECT_THUMB_PIXELS);
        assert!(image.is_some(), "{format} 回退应能解码扩展路径");
        let image = image.unwrap();
        assert!(image.width() > 0 && image.width() <= COLLECT_THUMB_PIXELS && image.height() <= COLLECT_THUMB_PIXELS, "{format} 缩略图应在 96px 边界内：{}x{}", image.width(), image.height());
    }
    std::fs::remove_dir_all(&root).ok();
}

/// 同路径改写后，新文件戳的收集行不能命中旧 ready 或旧 Shell 成功缓存，迟到旧结果也不覆盖新图。
#[test]
fn rewritten_image_replaces_old_thumbnail_without_old_stamp_reuse()
{
    use std::time::{Duration, Instant};
    let _serial = COLLECT_THUMBS_TEST_SERIAL.lock().unwrap_or_else(|error| error.into_inner());
    let root = std::env::temp_dir().join(format!("desktop-collect-rewrite-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("mutable.png");
    image::RgbaImage::from_pixel(240, 120, image::Rgba([210, 40, 40, 255])).save(&path).unwrap();
    let runtime = crate::backend::platform::shell::ImageRuntime::start().expect("Shell 图像 STA 应可启动");
    let reference = path.to_string_lossy().into_owned();
    let first = collect_thumbnail(&runtime, &reference, Instant::now() + Duration::from_secs(5)).expect("旧图应先出缩略图");
    assert!(first.width() > first.height(), "旧图是横向缩略图：{}x{}", first.width(), first.height());
    let old_stamp = crate::backend::platform::shell::ImageRuntime::file_stamp(&reference);

    image::RgbaImage::from_pixel(120, 240, image::Rgba([30, 60, 220, 255])).save(&path).unwrap();
    let new_stamp = crate::backend::platform::shell::ImageRuntime::file_stamp(&reference);
    assert_ne!(old_stamp, new_stamp, "改写必须改变 mtime/长度身份");
    assert!(collect_thumbnail_lookup(&runtime, &reference, COLLECT_THUMB_PIXELS).is_none(), "新戳首次读取只能回到中性占位，不得直接命中旧 ready，且不能等待");
    let second = collect_thumbnail(&runtime, &reference, Instant::now() + Duration::from_secs(5)).expect("改写后应重新出竖图缩略图");
    assert!(second.height() > second.width(), "新缩略图应是竖向：{}x{}", second.width(), second.height());
    assert_ne!(first.width(), second.width(), "新结果不是旧宽图");
    let cached = collect_thumbnail_lookup(&runtime, &reference, COLLECT_THUMB_PIXELS).expect("新戳完成后应再次命中就绪缓存");
    assert_eq!((cached.width(), cached.height()), (second.width(), second.height()));
    runtime.shutdown();
    std::fs::remove_dir_all(&root).ok();
}

/// 宽图走真实 Shell 成功缓存后同路径改写：新文件戳不得直接复用旧 Shell 图，必须重新提取新方向内容。
#[test]
fn rewritten_wide_image_does_not_reuse_old_shell_success_cache()
{
    use std::time::{Duration, Instant};
    let _serial = COLLECT_THUMBS_TEST_SERIAL.lock().unwrap_or_else(|error| error.into_inner());
    let root = std::env::temp_dir().join(format!("desktop-collect-shell-rewrite-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("wide-mutable.jpg");
    image::RgbImage::from_pixel(5000, 8, image::Rgb([180, 30, 30])).save(&path).unwrap();
    let runtime = crate::backend::platform::shell::ImageRuntime::start().expect("Shell 图像 STA 应可启动");
    let reference = path.to_string_lossy().into_owned();
    let old_stamp = crate::backend::platform::shell::ImageRuntime::file_stamp(&reference);
    let first = collect_thumbnail(&runtime, &reference, Instant::now() + Duration::from_secs(5)).expect("超宽图应走 Shell 成功出图");
    assert!(first.width() > first.height(), "旧宽图为横向：{}x{}", first.width(), first.height());
    assert!(runtime.cached(&reference).is_some(), "旧戳结果应已进入 Shell 成功缓存");

    image::RgbImage::from_pixel(8, 5000, image::Rgb([30, 60, 180])).save(&path).unwrap();
    assert_ne!(old_stamp, crate::backend::platform::shell::ImageRuntime::file_stamp(&reference), "改写后文件戳变化");
    assert!(collect_thumbnail_lookup(&runtime, &reference, COLLECT_THUMB_PIXELS).is_none(), "新戳不得被旧 Shell 成功缓存冒充命中");
    let second = collect_thumbnail(&runtime, &reference, Instant::now() + Duration::from_secs(5)).expect("改写后的超长图应重新经 Shell 出图");
    assert!(second.height() > second.width(), "新缩略图应为竖向内容：{}x{}", second.width(), second.height());
    assert_ne!(first.width(), second.width());
    runtime.shutdown();
    std::fs::remove_dir_all(&root).ok();
}

/// 恶意大量缺失路径冷启动只排队、不等待；队列/loading/失败冷却/就绪缓存有界，线程固定不增长。
#[test]
fn malicious_missing_thumbnail_paths_stay_bounded_without_per_image_threads()
{
    use std::time::{Duration, Instant};
    let _serial = COLLECT_THUMBS_TEST_SERIAL.lock().unwrap_or_else(|error| error.into_inner());
    let runtime = crate::backend::platform::shell::ImageRuntime::start().expect("Shell 图像 STA 应可启动");
    ensure_collect_thumbnail_workers();
    let spawns = collect_thumbnail_worker_spawns();
    assert_eq!(spawns, COLLECT_THUMB_WORKER_COUNT, "固定并发工作线程数");
    let base = std::env::temp_dir().join(format!("desktop-collect-bounded-missing-{}-{}", std::process::id(), crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    let paths: Vec<String> = (0..(COLLECT_THUMB_QUEUE_LIMIT * 3)).map(|index| base.join(format!("missing-{index}.png")).to_string_lossy().into_owned()).collect();
    let first_key = CollectThumbs::key(&runtime, &paths[0], COLLECT_THUMB_PIXELS);
    assert!(collect_thumbnail_lookup(&runtime, &paths[0], COLLECT_THUMB_PIXELS).is_none(), "冷启动只排任务不等待缺失图");
    {
        let state = COLLECT_THUMBS.state.lock().unwrap();
        assert!(state.loading.contains(&first_key), "首批缺失图进入有限 loading");
        assert!(state.queue.iter().filter(|job| job.key == first_key).count() <= 1, "同一图片只允许一个排队任务");
    }
    let started = Instant::now();
    for path in &paths[1..]
    {
        assert!(collect_thumbnail_lookup(&runtime, path, COLLECT_THUMB_PIXELS).is_none(), "冷启动只排任务不等待缺失图");
    }
    assert!(started.elapsed() < Duration::from_secs(3), "其余 383 条缺失图片冷启动不得阻塞首屏：{:?}", started.elapsed());
    for _ in 0..32
    {
        assert!(collect_thumbnail_lookup(&runtime, &paths[0], COLLECT_THUMB_PIXELS).is_none());
    }
    {
        let state = COLLECT_THUMBS.state.lock().unwrap();
        assert!(state.queue.iter().filter(|job| job.key == first_key).count() <= 1, "重复刷新只合并等待者，不重复排队");
    }
    for _ in 0..3
    {
        for path in &paths
        {
            let _ = collect_thumbnail_lookup(&runtime, path, COLLECT_THUMB_PIXELS);
        }
    }
    assert_eq!(collect_thumbnail_worker_spawns(), spawns, "重复刷新不新建线程");
    {
        let state = COLLECT_THUMBS.state.lock().unwrap();
        assert!(state.loading.len() <= COLLECT_THUMB_QUEUE_LIMIT, "在途/排队 loading 上限：{}", state.loading.len());
        assert!(state.queue.len() <= COLLECT_THUMB_QUEUE_LIMIT, "任务队列上限：{}", state.queue.len());
        assert!(state.failed.len() <= COLLECT_THUMB_FAILED_LIMIT, "失败/背压冷却上限：{}", state.failed.len());
        assert!(state.ready.len() <= COLLECT_THUMB_CACHE_LIMIT, "就绪缓存上限：{}", state.ready.len());
    }
    runtime.shutdown();
    // 串行夹具收尾：等这批被中止运行时的任务退出共享队列，避免占满后续用例的容量。
    let cleanup_deadline = Instant::now() + Duration::from_secs(3);
    let mut state = COLLECT_THUMBS.state.lock().unwrap_or_else(|error| error.into_inner());
    while !state.queue.is_empty() || !state.loading.is_empty()
    {
        let now = Instant::now();
        assert!(now < cleanup_deadline, "恶意缺失路径夹具应在时限内排空：queue={} loading={}", state.queue.len(), state.loading.len());
        let (next, _) = COLLECT_THUMBS.changed.wait_timeout(state, cleanup_deadline.saturating_duration_since(now)).unwrap_or_else(|error| error.into_inner());
        state = next;
    }
}

/// 持续失败进入有界冷却表：下一次刷新不重复入队/起任务，等待直接返回而不是停住调用方。
#[test]
fn failed_thumbnail_cools_down_instead_of_requeueing_every_refresh()
{
    use std::time::{Duration, Instant};
    let _serial = COLLECT_THUMBS_TEST_SERIAL.lock().unwrap_or_else(|error| error.into_inner());
    let runtime = crate::backend::platform::shell::ImageRuntime::start().expect("Shell 图像 STA 应可启动");
    let path = std::env::temp_dir().join(format!("desktop-collect-cooldown-{}-{}.png", std::process::id(), crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    let reference = path.to_string_lossy().into_owned();
    assert!(collect_thumbnail_lookup(&runtime, &reference, COLLECT_THUMB_PIXELS).is_none());
    assert!(collect_thumbnail(&runtime, &reference, Instant::now() + Duration::from_secs(5)).is_none(), "缺失/不支持图片持续失败只保留占位");
    let key = CollectThumbs::key(&runtime, &reference, COLLECT_THUMB_PIXELS);
    {
        let state = COLLECT_THUMBS.state.lock().unwrap();
        assert!(!state.loading.contains(&key), "失败结束必须释放 loading");
        assert!(state.failed.iter().any(|(cached, _)| cached == &key), "失败后进入冷却表");
        assert!(!state.queue.iter().any(|job| job.key == key));
    }
    for _ in 0..64
    {
        assert!(collect_thumbnail_lookup(&runtime, &reference, COLLECT_THUMB_PIXELS).is_none());
    }
    let started = Instant::now();
    assert!(collect_thumbnail(&runtime, &reference, Instant::now() + Duration::from_secs(2)).is_none());
    assert!(started.elapsed() < Duration::from_millis(500), "冷却中的刷新立即返回，不再次等待重试：{:?}", started.elapsed());
    {
        let state = COLLECT_THUMBS.state.lock().unwrap();
        assert!(!state.loading.contains(&key) && !state.queue.iter().any(|job| job.key == key), "重复刷新不得重新入队");
        assert!(state.failed.len() <= COLLECT_THUMB_FAILED_LIMIT);
    }
    runtime.shutdown();
}

/// Shell 单次等待有固定上限、总尝试有限；首次超时释放后，下一次重试仍可接收迟到成功。
#[test]
fn thumbnail_shell_waits_are_bounded_and_late_success_can_arrive_on_retry()
{
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, Instant};
    let requests = AtomicU32::new(0);
    let senders = std::sync::Mutex::new(Vec::new());
    let started = Instant::now();
    let failed = settle_collect_thumbnail(
        "never.png",
        96,
        || {
            requests.fetch_add(1, Ordering::SeqCst);
            let (sender, receiver) = std::sync::mpsc::channel();
            senders.lock().unwrap().push(sender);
            Some(receiver)
        },
        |_, _| None,
        || true,
        Duration::from_millis(25),
        Duration::ZERO,
        3,
    );
    assert!(failed.is_none());
    assert_eq!(requests.load(Ordering::SeqCst), 3, "超时只重试有限次数");
    assert!(started.elapsed() < Duration::from_secs(1), "单次等待上限叠加后仍有界：{:?}", started.elapsed());
    drop(senders);

    let attempts = AtomicU32::new(0);
    let retried = settle_collect_thumbnail(
        "slow-then-ready.png",
        96,
        || {
            let attempt = attempts.fetch_add(1, Ordering::SeqCst);
            let (sender, receiver) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                if attempt == 0
                {
                    std::thread::sleep(Duration::from_millis(60));
                }
                let _ = sender.send(fake_shell_result());
            });
            Some(receiver)
        },
        |_, _| None,
        || true,
        Duration::from_millis(15),
        Duration::ZERO,
        2,
    );
    assert!(retried.is_some(), "第一次超时后重试可拿到迟到成功");
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
}

/// 首次占位后后台异步成功：完成回调只叫醒浮岛对应的收集卡重读（真实工作池→resident→island_runtime）。
#[test]
fn late_thumbnail_completion_requests_island_collect_card_refresh()
{
    use std::time::{Duration, Instant};
    let _serial = COLLECT_THUMBS_TEST_SERIAL.lock().unwrap_or_else(|error| error.into_inner());
    let _wake_guard = crate::native_ui::render::island_runtime::lock_test_island_wake();
    let _alive = crate::native_ui::render::island_runtime::install_test_island_wake();
    let _ = crate::native_ui::render::island_runtime::take_test_collect_card_refreshes();
    let root = std::env::temp_dir().join(format!("desktop-collect-island-late-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    std::fs::create_dir_all(&root).unwrap();
    let path = root.join("late.png");
    image::RgbaImage::from_pixel(240, 120, image::Rgba([40, 120, 200, 255])).save(&path).unwrap();
    let runtime = crate::backend::platform::shell::ImageRuntime::start().expect("Shell 图像 STA 应可启动");
    let reference = path.to_string_lossy().into_owned();
    assert!(collect_thumbnail_lookup(&runtime, &reference, COLLECT_THUMB_PIXELS).is_none(), "浮岛首读只给中性占位");
    let loaded = collect_thumbnail(&runtime, &reference, Instant::now() + Duration::from_secs(5));
    assert!(loaded.is_some(), "迟到后台任务最终写出缩略图");
    assert!(crate::native_ui::render::island_runtime::take_test_collect_card_refreshes() >= 1, "后台成功必须请求浮岛重读官方收集卡");
    crate::native_ui::render::island_runtime::clear_test_island_wake();
    runtime.shutdown();
    std::fs::remove_dir_all(&root).ok();
}

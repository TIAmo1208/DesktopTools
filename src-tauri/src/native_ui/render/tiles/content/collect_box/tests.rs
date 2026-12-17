use super::*;
use crate::backend::features::collect::{CollectKind, CollectStorage};

/// 收起态标题与摘要取创建时间最新的一条（与置顶无关）：最新条目没有正文时摘要为空，不拿列表行的
/// 占位文案（「源路径无法访问」）冒充第二行；文本给正文首行，图片与文件给类型名。
#[test]
fn latest_peek_follows_newest_item_content()
{
    let item = |name: &str, created_unix_ms: i64, content: &str, kind: CollectKind, available: bool| crate::backend::features::collect::CollectItem { name: name.into(), kind, storage: if kind == CollectKind::Text { CollectStorage::Markdown } else { CollectStorage::Mapping }, display_name: name.trim_end_matches(".md").into(), path: None, content: content.into(), created_unix_ms, pinned: false, available };
    let items = vec![
        item("旧条目.md", 10, "# 旧标题\n\n旧摘要首行", CollectKind::Text, true),
        item("不可用条目.md", 20, "", CollectKind::Text, false),
    ];
    for candidate in [&items[1], &item("映射", 0, "", CollectKind::File, true)] {
        let content = Content { collect: vec![collect_row(candidate)], ..Default::default() };
        assert!(content.collect_preview(0).is_none(), "不可用或非文本/图片行不创建悬停预览");
    }
    assert_eq!(latest_peek(&items), Some(("不可用条目".to_string(), String::new())), "最新一条没有正文就没有摘要");
    assert_eq!(latest_peek(&[]), None, "没有条目给 None");
    // 页面 collectExcerpt 把标题也算正文，摘要首行因此可能和标题相同；这里保持同一口径。
    assert_eq!(latest_peek(&items[..1]), Some(("旧标题".to_string(), "旧标题".to_string())), "文本取 Markdown 标题与正文首行");
    assert_eq!(latest_peek(&[item("桌面截图.png", 1, "", CollectKind::Image, true)]), Some(("桌面截图.png".to_string(), "图片".to_string())));
    assert_eq!(latest_peek(&[item("资料映射.lnk", 1, "", CollectKind::File, true)]), Some(("资料映射.lnk".to_string(), "文件".to_string())));
    assert_eq!(latest_peek(&[item("语音备忘.mp3", 1, "", CollectKind::Media, true)]), Some(("语音备忘.mp3".to_string(), "音频".to_string())));
}

/// 收集箱：标题与压缩后的摘要按顺序绘制，超出内容盒的行被高度截断；列表失败与空列表分开显示。
#[test]
fn collect_box_draws_rows_and_separates_failure_from_empty()
{
    let rows = vec![
        CollectRow { title: "第一条".into(), summary: compact_summary("第一行\n\n第二行"), source: Some(CollectSource::Markdown("第一行正文".into())), image: None },
        CollectRow { title: "第二条".into(), summary: "只在够高时出现".into(), source: Some(CollectSource::Markdown("第二段".into())), image: None },
    ];
    let content = Content { clock: String::new().into(), weather: HashMap::new(), collect: rows, collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    // 条目盒按旧 CSS：标题 20 + 摘要 13×1.5×行数 + 内距 12 + 边框 2，行距 6；两条都要完整放下。
    let r = Rect::new(0., 0., 320., 240.);
    let mut list = DrawList::new();
    content.draw(&mut list, "official.collect-box", "id", r, 28., Color::TRANSPARENT);
    let texts: Vec<&str> = list.commands().iter().filter_map(|command| match command {
        DrawCommand::Caption { text, .. } | DrawCommand::Text { text, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert_eq!(texts, vec!["第一条", "第一行", "第二行", "第二条", "只在够高时出现", "2 项"], "顺序与摘要压缩按行模型，底部是状态栏");
    // 高度不足时只画放得下的行：标题最小高 20，摘要放不下就不画。
    let mut short = DrawList::new();
    content.draw(&mut short, "official.collect-box", "id", Rect::new(0., 0., 320., 28. + 12. + 14.), 28., Color::TRANSPARENT);
    let short_texts: Vec<&str> = short.commands().iter().filter_map(|command| match command {
        DrawCommand::Caption { text, .. } | DrawCommand::Text { text, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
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
        list.commands().iter().filter_map(|command| match command {
            DrawCommand::FillRoundRect { rect, radius, .. } if (*radius - 2.).abs() < 0.01 => Some(*rect),
            _ => None,
        }).collect::<Vec<_>>()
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
    for (left, right) in [("阿.md", "白.md"), ("apple.md", "banana.md"), ("same.md", "same.md")] {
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
    let mut content = Content {
        clock: String::new().into(),
        weather: HashMap::new(),
        collect: vec![row("b"), row("a"), row("same1"), row("same2")],
        collect_meta: vec![meta("b.md", false), meta("a.md", false), meta("same.md", false), meta("same.md", false)],
        collect_note: None,
        collect_image_width: 78.,
        ..Default::default()
    };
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
    let mut content = Content {
        clock: String::new().into(),
        weather: HashMap::new(),
        collect: vec![row("乙图"), row("甲文"), row("丙文")],
        collect_meta: vec![meta("b.png", false, CollectKind::Image), meta("a.md", false, CollectKind::Text), meta("c.md", true, CollectKind::Text)],
        collect_note: None,
        collect_image_width: 78.,
        ..Default::default()
    };
    let area = Rect::new(0., 0., 300., 400.);
    let order = |content: &Content, instance: &str| content.collect_layout_for(area, instance).iter().map(|(index, _)| *index).collect::<Vec<_>>();
    content.set_collect_view("c1", CollectView::default());
    assert_eq!(content.select_collect("c1", 2,false,false,true), ["c.md"]);
    assert_eq!(content.select_collect("c1", 0,true,false,true), ["b.png","c.md"], "导出按画面顺序");
    assert_eq!(content.select_collect("c1", 2,false,false,true), ["b.png","c.md"], "按住已选行保留多选");
    assert_eq!(content.select_collect("c2", 1,false,false,true), ["a.md"]);
    assert_eq!(content.select_collect("c1", 2,false,true,true), ["b.png","a.md","c.md"]);
    // 默认：混排、全部显示、沿用后端顺序（时间倒序）。
    assert_eq!(order(&content, "c1"), vec![0, 1, 2]);
    // 隐藏图片类型只作用于该实例。
    content.set_collect_view("c1", CollectView { filters: [true, false, true, true], ..CollectView::default() });
    assert_eq!(order(&content, "c1"), vec![1, 2], "图片被该实例筛掉");
    assert_eq!(order(&content, "c2"), vec![0, 1, 2], "其他实例不受影响");
    assert_eq!(content.collect_visible("c1"), 2);
    assert!(!content.collect_drag_matches("c1", &["b.png".into(), "a.md".into(), "c.md".into()]), "刷新隐藏参与项则取消旧手势");
    assert!(content.collect_drag_matches("c1", &["a.md".into(), "c.md".into()]));
    assert_eq!(content.select_collect("c1", 1,false,false,true), ["a.md","c.md"], "隐藏项不拖出");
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
    let rows = vec![
        CollectRow { title: "第一条".into(), summary: "摘要一".into(), source: Some(CollectSource::Markdown("正文一".into())), image: None },
        CollectRow { title: "第二条".into(), summary: "摘要二".into(), source: Some(CollectSource::Image(std::path::PathBuf::from("C:/tmp/pic.png"))), image: None },
    ];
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
    let collect = dir.join("collect");
    std::fs::create_dir_all(&collect).unwrap();
    let file = std::fs::File::create(collect.join("pic.png")).unwrap();
    let mut encoder = png::Encoder::new(file, 96, 40);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.write_header().unwrap().write_image_data(&[10, 20, 30, 255].repeat(96 * 40)).unwrap();
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({ "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [], "components": [] })).unwrap();
    let p = ApplicationPreferences::default();
    let content = Content::read(&dir, &scene, &p);
    assert_eq!(content.collect.len(), 1);
    assert!(content.collect[0].image.is_some(), "图片条目应解码出缩略图");
    let outer = Rect::new(0., 0., 360., 280.);
    let area = Rect::new(10., 34., 340., 234.); // 内容盒（不含底部两条带）。
    let list_area = collect_bands(area).0;
    assert_eq!(content.collect_total_height("c1"), 52. + 12. + 2. + 6., "图片行高 = 图像槽 52 + 内距 12 + 边框 2，加间距 6");
    let mut list = DrawList::new();
    content.draw(&mut list, "official.collect-box", "c1", outer, 28., Color::TRANSPARENT);
    let image = list.commands().iter().find_map(|command| match command {
        DrawCommand::Image { rect, .. } => Some(*rect),
        _ => None,
    }).expect("应画缩略图");
    assert!((image.width - 78.).abs() < 0.01 && (image.height - 32.5).abs() < 0.01, "96×40 等比 78×32.5：{image:?}");
    assert!((image.y - (list_area.y + 1. + (66. - 52.) / 2. + (52. - 32.5) / 2.)).abs() < 0.01, "缩略图在图像槽内竖向居中：{image:?}");
    std::fs::write(collect.join("pic.png"), b"broken png").unwrap();
    let failed = Content::read(&dir, &scene, &p);
    assert!(failed.collect[0].image.is_none());
    assert_eq!(failed.collect_total_height("c1"), content.collect_total_height("c1"), "失败后不能塌掉图像槽");
    let mut failed_list = DrawList::new();
    failed.draw(&mut failed_list, "official.collect-box", "c1", outer, 28., Color::TRANSPARENT);
    assert!(failed_list.commands().iter().any(|cmd| matches!(cmd, DrawCommand::Caption { text, .. } if text == "图片不可用")));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 列表行取页面口径：文本标题取首个 Markdown 标题、图片摘要「图片」、文件摘要路径、失效条目带「（不可用）」。
#[test]
fn collect_rows_follow_page_titles_and_summaries()
{
    let item = |name: &str, kind: crate::backend::features::collect::CollectKind, display: &str, path: Option<&str>, content: &str, available: bool| crate::backend::features::collect::CollectItem { name: name.into(), kind, storage: if kind == CollectKind::Text { CollectStorage::Markdown } else { CollectStorage::Mapping }, display_name: display.into(), path: path.map(str::to_string), content: content.into(), created_unix_ms: 0, pinned: false, available };
    let text_row = collect_row(&item("note.md", crate::backend::features::collect::CollectKind::Text, "note", None, "# 标题\n正文第一行\n正文第二行", true));
    assert_eq!(text_row.title, "标题", "文本标题取首个 Markdown 标题");
    assert_eq!(text_row.summary, "标题\n正文第一行\n正文第二行", "摘要摊平 Markdown、压缩空行后保留三行");
    let image_row = collect_row(&item("img1", crate::backend::features::collect::CollectKind::Image, "风景.png", None, "", true));
    assert_eq!((image_row.title.as_str(), image_row.summary.as_str()), ("风景.png", "图片"), "图片条目标题用显示名、摘要「图片」");
    let file_row = collect_row(&item("file1", crate::backend::features::collect::CollectKind::File, "报告.pdf", Some("C:/x/报告.pdf"), "", true));
    assert_eq!(file_row.summary, "C:/x/报告.pdf", "文件摘要显示路径");
    let media_row = collect_row(&item("media1", CollectKind::Media, "语音备忘.mp3", Some("C:/x/语音备忘.mp3"), "", true));
    assert_eq!((media_row.title.as_str(), media_row.summary.as_str()), ("语音备忘.mp3", "音频"), "媒体条目标题用显示名、摘要识别出音频");
    assert!(media_row.source.is_none() && media_row.image.is_none());
    let missing = collect_row(&item("img2", crate::backend::features::collect::CollectKind::Image, "旧图.png", Some("C:/missing.png"), "", false));
    assert_eq!(missing.title, "旧图.png（不可用）");
    assert_eq!(missing.summary, "源路径无法访问");
    assert!(missing.image.is_none(), "失效条目不解码缩略图");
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
    for (command, expected) in rows.into_iter().zip([long.as_str(), "第二行", "第三行"]) {
        let DrawCommand::Caption { rect, text, .. } = command else { panic!("摘要应由原生单行省略") };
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
    let kind=crate::native_ui::render::content::RELOAD_COLLECT;
    let mut old_read=Content::read_kinds(&root,&scene,&preferences,kind);
    let started=std::time::Instant::now();
    crate::backend::features::collect::save(&root, &first.name, "第二版正文，保存后应刷新").expect("保存收集项");
    let saved=started.elapsed().as_micros();
    assert!(before.apply_collect_saved(&first.name,"第二版正文，保存后应刷新"));
    assert!(drawn(&before).iter().any(|text|text.contains("第二版正文")));
    let direct=started.elapsed().as_micros();
    before.merge_kinds(&mut old_read,kind);
    assert!(before.apply_collect_saved(&first.name,"第二版正文，保存后应刷新")); // 在途旧结果与保存消息按宿主顺序合并。
    let worker_start=started.elapsed().as_micros();
    let mut fresh=Content::read_kinds(&root,&scene,&preferences,kind);
    let read=started.elapsed().as_micros();
    before.merge_kinds(&mut fresh,kind);
    let adopted=started.elapsed().as_micros();
    let after_texts = drawn(&before);
    eprintln!("collect_fixture_us save={saved} direct_draw={direct} worker_start={worker_start} read_done={read} adopted={adopted} first_draw_list={} (software, no Tauri event or DWM)",started.elapsed().as_micros());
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
    content.set_collect_hover("c1",Some(0));
    // 删除后再只重读收集：收集列表跟着变空，其它块不受影响。
    std::fs::remove_file(crate::backend::features::collect::directory(&root).join(&item.name)).ok();
    let mut collect_only = Content::read_kinds(&root, &scene, &preferences, RELOAD_COLLECT);
    content.merge_kinds(&mut collect_only, RELOAD_COLLECT);
    assert!(content.collect_name(0).is_none(), "收集事件只换收集行");
    assert_eq!(content.collect_hover("c1"),None,"删除/重排不能留下旧行号的悬停");
    std::fs::remove_dir_all(root).ok();
}

/// 真实悬停与滚动后收集块指纹必须变化：逐块缓存不能复用旧列表。
#[test]
fn collect_key_tracks_hover_and_scroll()
{
    let content = Content::default();
    for row in [Some(0), Some(1), None] {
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
    })).expect("收集箱场景");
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
    assert_eq!((row.title.as_str(), row.summary.as_str()), ("链接图.png", "图片"));
    assert!(row.image.is_some(), "映射图片保留缩略图");
    assert!(matches!(row.source, Some(CollectSource::Image(ref path)) if path.ends_with("链接图.png")), "映射图片保留悬停图片预览");
    let missing = item(CollectKind::Image, CollectStorage::Mapping, "旧链接图.png", Some("C:/src/旧链接图.png"), false);
    let row = collect_row_with_provider(&missing, |_| panic!("失效映射不应请求图像服务"));
    assert_eq!((row.title.as_str(), row.summary.as_str()), ("旧链接图.png（不可用）", "源路径无法访问"));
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
    assert_eq!((mapped.title.as_str(), mapped.summary.as_str()), ("linked-source.png", "图片"));
    assert!(mapped.image.is_some(), "映射图片应出现缩略图而非文件路径行");
    assert!(matches!(mapped.source, Some(CollectSource::Image(ref path)) if path == &source), "图片预览源指向映射源文件");
    std::fs::remove_file(&source).unwrap();
    let gone = Content::read(&root, &scene, &p);
    let row = &gone.collect[0];
    assert_eq!((row.title.as_str(), row.summary.as_str()), ("linked-source.png（不可用）", "源路径无法访问"));
    assert!(row.image.is_none() && row.source.is_none(), "只有源缺失时显示不可用");
    std::fs::remove_dir_all(&root).ok();
}

/// 桌面生产读取走 Shell 图像服务：纯解码回退因 4096 宽度上限拒绝的宽图仍能出缩略图（浮岛同源）。
#[test]
fn collect_read_with_shell_images_handles_wide_image_rejected_by_fallback()
{
    let dir = std::env::temp_dir().join(format!("desktop-collect-shell-thumb-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    let collect = dir.join("collect");
    std::fs::create_dir_all(&collect).unwrap();
    image::RgbImage::from_pixel(5000, 8, image::Rgb([10, 20, 30])).save(collect.join("wide.jpg")).unwrap();
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({ "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [], "components": [] })).unwrap();
    let p = ApplicationPreferences::default();
    let fallback = Content::read(&dir, &scene, &p);
    assert_eq!(fallback.collect.len(), 1);
    assert_eq!(fallback.collect[0].summary, "图片");
    assert!(fallback.collect[0].source.is_some(), "可用图片保留图像槽");
    assert!(fallback.collect[0].image.is_none(), "无服务的纯解码回退受 4096 宽度上限拒绝，仅用于诊断/测试");
    let runtime = crate::backend::platform::shell::ImageRuntime::start().expect("Shell 图像 STA 应可启动");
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
    let mut content = Content {
        clock: String::new().into(),
        weather: HashMap::new(),
        collect: vec![row("文件"), row("音频"), row("图片"), row("文本")],
        collect_meta: vec![meta("d.pdf", CollectKind::File), meta("c.mp3", CollectKind::Media), meta("b.png", CollectKind::Image), meta("a.md", CollectKind::Text)],
        collect_note: None,
        collect_image_width: 78.,
        ..Default::default()
    };
    let area = Rect::new(0., 0., 300., 400.);
    let order = |content: &Content| content.collect_layout_for(area, "c1").iter().map(|(index, _)| *index).collect::<Vec<_>>();
    assert_eq!(order(&content), vec![0, 1, 2, 3], "默认混排沿用后端顺序");
    content.set_collect_view("c1", CollectView { separated: true, ..CollectView::default() });
    assert_eq!(order(&content), vec![3, 2, 1, 0], "分离按文本 → 图片 → 媒体 → 文件分组");
    content.set_collect_view("c1", CollectView { filters: [true, true, false, true], ..CollectView::default() });
    assert_eq!(order(&content), vec![0, 2, 3], "隐藏媒体只筛掉媒体内容，不按映射存储方式误伤图片");
}

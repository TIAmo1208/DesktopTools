use super::*;

/// 收集箱：标题与压缩后的摘要按顺序绘制，超出内容盒的行被高度截断；列表失败与空列表分开显示。
#[test]
fn collect_box_draws_rows_and_separates_failure_from_empty()
{
    let rows = vec![
        CollectRow { title: "第一条".into(), summary: compact_summary("第一行\n\n第二行"), source: CollectSource::Markdown("第一行正文".into()), image: None },
        CollectRow { title: "第二条".into(), summary: "只在够高时出现".into(), source: CollectSource::Markdown("第二段".into()), image: None },
    ];
    let content = Content { clock: String::new().into(), weather: HashMap::new(), collect: rows, collect_names: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    let r = Rect::new(0., 0., 320., 200.);
    let mut list = DrawList::new();
    content.draw(&mut list, "official.collect-box", "id", r, 28., Color::TRANSPARENT);
    let texts: Vec<&str> = list.commands().iter().filter_map(|command| match command {
        DrawCommand::Caption { text, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert_eq!(texts, vec!["第一条", "第一行\n第二行", "第二条", "只在够高时出现", "2 项"], "顺序与摘要压缩按行模型，底部是状态栏");
    // 高度不足时只画放得下的行：标题 18 必须完整，摘要至少要有 1 行高度。
    let mut short = DrawList::new();
    content.draw(&mut short, "official.collect-box", "id", Rect::new(0., 0., 320., 28. + 12. + 14.), 28., Color::TRANSPARENT);
    let short_texts: Vec<&str> = short.commands().iter().filter_map(|command| match command {
        DrawCommand::Caption { text, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert_eq!(short_texts, vec!["第一条"], "放不下的条目与摘要不画：{short_texts:?}");
    // 列表失败不伪装成空列表；空列表给「暂无收集项」。
    let failed = Content { clock: String::new().into(), weather: HashMap::new(), collect: Vec::new(), collect_names: Vec::new(), collect_note: Some("收集项暂不可用".into()), collect_image_width: 78., ..Default::default() };
    let mut failure = DrawList::new();
    failed.draw(&mut failure, "official.collect-box", "id", r, 28., Color::TRANSPARENT);
    assert!(failure.commands().iter().any(|command| matches!(command, DrawCommand::Caption { text, .. } if text == "收集项暂不可用")));
    let empty = Content { clock: String::new().into(), weather: HashMap::new(), collect: Vec::new(), collect_names: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    let mut blank = DrawList::new();
    empty.draw(&mut blank, "official.collect-box", "id", r, 28., Color::TRANSPARENT);
    assert!(blank.commands().iter().any(|command| matches!(command, DrawCommand::Caption { text, .. } if text == "暂无收集项")));
}

/// 滚动条：内容超出时画一条 4 DIP 滑块（只在列表区，不含底部两条带），滑到末尾贴列表区底部；不超出时不画。
/// 收集箱行的文件名与绘制行同序：双击按行号取到正确的编辑目标。
#[test]
fn collect_names_follow_row_order()
{
    let row = |title: &str| CollectRow { title: title.into(), summary: String::new(), source: CollectSource::Markdown(String::new()), image: None };
    let content = Content { clock: String::new().into(), weather: HashMap::new(), collect: vec![row("甲"), row("乙")], collect_names: vec!["a.md".into(), "b.md".into()], collect_note: None, collect_image_width: 78., ..Default::default() };
    assert_eq!(content.collect_name(0), Some("a.md"));
    assert_eq!(content.collect_name(1), Some("b.md"));
    assert_eq!(content.collect_name(2), None);
}

#[test]
fn collect_scrollbar_appears_only_when_content_overflows()
{
    let rows = (0..10).map(|index| CollectRow { title: format!("第{index}条"), summary: String::new(), source: CollectSource::Markdown(String::new()), image: None }).collect::<Vec<_>>();
    let content = Content { clock: String::new().into(), weather: HashMap::new(), collect: rows, collect_names: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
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
    content.set_collect_scroll("c1", content.collect_scroll_max(area));
    let bottom = bars(&content);
    assert!((bottom[0].bottom() - area.bottom()).abs() < 0.01, "滚到底时滑块贴列表区底部：{:?}", bottom[0]);
    let single = Content { clock: String::new().into(), weather: HashMap::new(), collect: vec![CollectRow { title: "只有一条".into(), summary: String::new(), source: CollectSource::Markdown(String::new()), image: None }], collect_names: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    assert!(bars(&single).is_empty(), "内容不超出时不画滑块");
    // 拖动换算：顶部给 0、底部给满偏移、中间按比例。
    let scroll_max = content.collect_scroll_max(area);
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
    let rows = (0..6).map(|index| CollectRow { title: format!("第{index}条"), summary: String::new(), source: CollectSource::Markdown(String::new()), image: None }).collect::<Vec<_>>();
    let content = Content { clock: String::new().into(), weather: HashMap::new(), collect: rows, collect_names: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    let area = Rect::new(0., 0., 300., 100.);
    let total = content.collect_total_height(area);
    assert_eq!(total, 6. * (18. + 6.), "每条标题 18 加间距 6");
    assert_eq!(content.collect_scroll_max(area), total - 100., "滚动范围 = 内容高 - 内容盒高");
    assert_eq!(content.collect_row_at(area, "c1", (10., 10.)), Some(0), "未滚动时第一条在顶部");
    content.set_collect_scroll("c1", 26.);
    assert_eq!(content.collect_row_at(area, "c1", (10., 10.)), Some(1), "滚 26 DIP 后第一条移出、第二条到顶");
    content.set_collect_scroll("c1", 9999.);
    let last = content.collect_layout_for(area, "c1");
    assert!(last.iter().all(|(_, rect)| rect.bottom() <= area.bottom() + 0.01), "行不越出内容盒：{last:?}");
    assert_eq!(content.collect_scroll("c2"), 0., "不同实例互不影响");
}

/// 行命中：指针落在某条收集项的可见范围内才给出下标；行几何与绘制同源。
#[test]
fn collect_row_hit_matches_drawn_rows()
{
    let rows = vec![
        CollectRow { title: "第一条".into(), summary: "摘要一".into(), source: CollectSource::Markdown("正文一".into()), image: None },
        CollectRow { title: "第二条".into(), summary: "摘要二".into(), source: CollectSource::Image(std::path::PathBuf::from("C:/tmp/pic.png")), image: None },
    ];
    let content = Content { clock: String::new().into(), weather: HashMap::new(), collect: rows, collect_names: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    let area = Rect::new(10., 40., 300., 200.);
    let layout = content.collect_layout(area);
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
    assert_eq!(content.collect_total_height(list_area), 52. + 6., "图片行高 = 78 × 2/3 = 52，加间距 6");
    let mut list = DrawList::new();
    content.draw(&mut list, "official.collect-box", "c1", outer, 28., Color::TRANSPARENT);
    let image = list.commands().iter().find_map(|command| match command {
        DrawCommand::Image { rect, .. } => Some(*rect),
        _ => None,
    }).expect("应画缩略图");
    assert!((image.width - 78.).abs() < 0.01 && (image.height - 32.5).abs() < 0.01, "96×40 等比 78×32.5：{image:?}");
    assert!((image.y - (list_area.y + (52. - 32.5) / 2.)).abs() < 0.01, "缩略图在槽内竖向居中：{image:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 列表行取页面口径：文本标题取首个 Markdown 标题、图片摘要「图片」、文件摘要路径、失效条目带「（不可用）」。
#[test]
fn collect_rows_follow_page_titles_and_summaries()
{
    let item = |name: &str, kind: crate::backend::features::collect::CollectKind, display: &str, path: Option<&str>, content: &str, available: bool| crate::backend::features::collect::CollectItem { name: name.into(), kind, display_name: display.into(), path: path.map(str::to_string), content: content.into(), created_unix_ms: 0, pinned: false, available };
    let text_row = collect_row(&item("note.md", crate::backend::features::collect::CollectKind::Text, "note", None, "# 标题\n正文第一行\n正文第二行", true));
    assert_eq!(text_row.title, "标题", "文本标题取首个 Markdown 标题");
    assert_eq!(text_row.summary, "标题\n正文第一行\n正文第二行", "摘要摊平 Markdown、压缩空行后保留三行");
    let image_row = collect_row(&item("img1", crate::backend::features::collect::CollectKind::Image, "风景.png", None, "", true));
    assert_eq!((image_row.title.as_str(), image_row.summary.as_str()), ("风景.png", "图片"), "图片条目标题用显示名、摘要「图片」");
    let file_row = collect_row(&item("file1", crate::backend::features::collect::CollectKind::File, "报告.pdf", Some("C:/x/报告.pdf"), "", true));
    assert_eq!(file_row.summary, "C:/x/报告.pdf", "文件摘要显示路径");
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
fn collect_summary_keeps_three_non_empty_lines()
{
    assert_eq!(compact_summary("  # 标题\n\n\n正文一\n  正文二  \n正文三\n正文四"), "# 标题\n正文一\n正文二");
    assert_eq!(compact_summary(""), "");
}

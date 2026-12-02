use super::super::geometry::{DpiScale, PixelRect};
use super::*;

/// 两屏共享同一份布局：只在有效投影屏绘制，输入快照不变，框与标题轨道均使用局部 DIP。
#[test]
fn projected_fence_with_placeholder_uses_source_geometry()
{
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({"schemaVersion":1,"revision":4,"fences":[{"id":"f","title":"资料","monitorId":"A","projectionMonitorId":"B","projectionBounds":{"left":30,"top":40,"width":200,"height":160},"bounds":{"left":0,"top":0,"width":300,"height":200},"members":["a"],"layoutMode":"tile","scrollTop":0,"collapsed":false,"lastExpandedHeight":200,"zIndex":1}],"unclassifiedItems":[]})).unwrap();
    let g = HostGeometry::for_work_area(PixelRect::new(-1200, 0, 0, 900), DpiScale::new(144));
    let p = ApplicationPreferences { corner_radius: 12, ..Default::default() };
    assert!(draw_snapshot(&scene, &p, "A", g).is_empty());
    let list = draw_snapshot(&scene, &p, "B", g);
    assert!(list.is_balanced());
    assert!(matches!(list.commands()[0], DrawCommand::FillRoundRect { rect, radius: 8., .. } if rect == Rect::new(30., 40., 200., 160.)));
    assert!(matches!(list.commands()[1], DrawCommand::StrokeRoundRect { width: 1., .. }));
    assert!(matches!(&list.commands()[2], DrawCommand::Text { text, .. } if text == "资料"));
    assert!(matches!(list.commands()[3], DrawCommand::PushClip { rect } if rect.y == 40. + 2. + 28.));
    // 成员格原点 (40, 78)：图标 48 在单元格内水平居中，上留 8px 内边距 + 1px 边框（页面 .desktop-item 内边距）。
    assert!(matches!(list.commands()[4], DrawCommand::FillRoundRect { rect, .. } if rect == Rect::new(50., 87., 48., 48.)));
}

#[test]
fn clamp_relative_dip_on_negative_origin_monitor()
{
    let g = HostGeometry::for_work_area(PixelRect::new(-1800, 30, 0, 1230), DpiScale::new(144));
    let r = local_rect(WorkspaceRect { left: 1100., top: -20., width: 240., height: 160. }, g, None);
    assert_eq!(r, Rect::new(960., 0., 240., 160.));
}

/// F1：绘制顺序与命中顺序来自同一个块列表；焦点块整体上移后两边一起变。
#[test]
fn draw_and_hit_share_one_block_order()
{
    use super::super::input::HitScene;
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 7,
        "fences": [
            {"id": "low", "title": "低", "monitorId": "A", "bounds": {"left": 0.0, "top": 0.0, "width": 200.0, "height": 200.0}, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 200.0, "zIndex": 1},
            {"id": "high", "title": "高", "monitorId": "A", "bounds": {"left": 50.0, "top": 50.0, "width": 200.0, "height": 200.0}, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 200.0, "zIndex": 2}
        ],
        "unclassifiedItems": []
    })).unwrap();
    let p = ApplicationPreferences::default();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));

    let blocks = scene_blocks(&scene, &p, "A", g, None, None, None, None);
    let block_ids: Vec<&str> = blocks.iter().map(|block| block.id.as_str()).collect();
    assert_eq!(block_ids, vec!["low", "high"]);
    let hits = scene_hits(&scene, &p, "A", g, None, None);
    let hit_ids: Vec<&str> = hits.iter().skip(1).map(|entry| entry.id.as_str()).collect();
    assert_eq!(hit_ids, block_ids, "命中条目顺序必须与绘制顺序一致（除背景外）");
    assert_eq!(HitScene::new(hits, None).hit(100.0, 100.0).unwrap().id, "high");

    // 焦点 low：块整体移到末尾，命中也是 low 最先，重叠区不再点到 high。
    let focused_blocks = scene_blocks(&scene, &p, "A", g, None, None, None, Some("low"));
    assert_eq!(focused_blocks.last().map(|block| block.id.as_str()), Some("low"));
    let focused_hits = scene_hits(&scene, &p, "A", g, Some("low"), None);
    assert_eq!(focused_hits.last().map(|entry| entry.id.as_str()), Some("low"));
    assert_eq!(HitScene::new(focused_hits, Some("low")).hit(100.0, 100.0).unwrap().id, "low", "焦点格置顶后应吃掉重叠区命中");

    // 焦点边框画在焦点块自己的指令末尾：内容与边框同层，一起上移。
    let list = draw_with_focus(&scene, &p, "A", g, Some("low"));
    let last_is_accent = matches!(list.commands().last(), Some(DrawCommand::StrokeRoundRect { width, .. }) if (*width - 1.0).abs() < f32::EPSILON);
    assert!(last_is_accent, "最后一条应是焦点边框描边");
}

/// F2：成员的命中范围是「成员矩形 ∩ 内容框 ∩ 视口」，越出可见区域的片段不参与命中。
#[test]
fn members_are_clipped_to_content_and_viewport()
{
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 8,
        "fences": [
            {"id": "f", "title": "围栏", "monitorId": "A", "bounds": {"left": 40.0, "top": -60.0, "width": 300.0, "height": 200.0}, "members": ["m1", "m2", "m3", "m4", "m5", "m6"], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 200.0, "zIndex": 1}
        ],
        "unclassifiedItems": []
    })).unwrap();
    let p = ApplicationPreferences::default();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let entries = scene_hits(&scene, &p, "A", g, None, None);
    let fence = entries.iter().find(|entry| entry.id == "f").expect("围栏条目");
    assert!(!fence.members.is_empty(), "至少应有可见成员");
    // 内容框按**实际绘制矩形**（已钳进工作区）推出，而不是按快照里的原始 bounds。
    let content = Rect::new(fence.rect.x + 2.0, fence.rect.y + 2.0 + fence.header, (fence.rect.width - 4.0).max(0.0), (fence.rect.height - fence.header - 4.0).max(0.0));
    let viewport = Rect::new(0.0, 0.0, 800.0, 600.0);
    for (id, rect) in &fence.members
    {
        assert!(rect.x >= content.x - 0.01 && rect.right() <= content.right() + 0.01, "成员 {id} 必须裁到内容框：{rect:?}");
        assert!(rect.y >= content.y - 0.01 && rect.bottom() <= content.bottom() + 0.01, "成员 {id} 必须裁到内容框：{rect:?}");
        assert!(rect.y >= viewport.y - 0.01 && rect.bottom() <= viewport.bottom() + 0.01, "成员 {id} 必须裁到视口：{rect:?}");
    }
}

/// 未取到图时先画 48 外框占位，名称 12px 两行并带阴影；列表模式 36 外框、图左文右且不画阴影。
#[test]
fn item_draws_placeholder_then_name_inside_cell()
{
    let tile = Rect::new(100.0, 50.0, 68.0, 90.0);
    let text = Color::rgba(0xE8, 0xEF, 0xF0, 0xFF);
    let mut list = DrawList::new();
    super::draw_item(&mut list, r"C:\Users\TIAmo\Desktop\设计稿.png", tile, false, text, true, None);
    let icon = list.commands().iter().find_map(|command| match command {
        DrawCommand::FillRoundRect { rect, .. } => Some(*rect),
        _ => None,
    }).expect("未就绪应有占位");
    assert_eq!((icon.width, icon.height), (48.0, 48.0), "平铺外框 48×48");
    assert!((icon.x - (tile.x + 10.0)).abs() < 0.001, "占位水平居中：{icon:?}");
    let texts: Vec<_> = list.commands().iter().filter_map(|command| match command {
        DrawCommand::Text { rect, text, size, max_lines, .. } => Some((*rect, text.clone(), *size, *max_lines)),
        _ => None,
    }).collect();
    assert_eq!(texts.len(), 2, "阴影 + 正文");
    assert_eq!(texts[0].1, "设计稿.png", "名称取引用路径末段");
    assert_eq!((texts[1].2, texts[1].3), (12.0, 2), "名称 12px、最多两行");
    assert!((texts[1].0.width - 60.0).abs() < 0.001 && texts[1].0.bottom() <= tile.bottom() + 0.01, "名称左右各留 4 内边距、在单元格内：{:?}", texts[1].0);
    assert!(texts[0].0.y > texts[1].0.y, "阴影在正文下方 1 DIP");
    // 列表模式：36 外框贴左，名称在图标右侧，不画阴影。
    let row = Rect::new(0.0, 0.0, 200.0, 46.0);
    let mut list = DrawList::new();
    super::draw_item(&mut list, r"C:\Users\TIAmo\Desktop\设计稿.png", row, true, text, false, None);
    let icon = list.commands().iter().find_map(|command| match command {
        DrawCommand::FillRoundRect { rect, .. } => Some(*rect),
        _ => None,
    }).expect("列表占位");
    assert_eq!((icon.width, icon.height), (36.0, 36.0), "列表外框 36×36");
    assert!((icon.x - 4.0).abs() < 0.001 && (icon.y - 5.0).abs() < 0.001, "列表图标贴左居中：{icon:?}");
    let name = list.commands().iter().find_map(|command| match command {
        DrawCommand::Text { rect, .. } => Some(*rect),
        _ => None,
    }).expect("列表名称");
    assert!((name.x - (icon.right() + 8.0)).abs() < 0.001, "名称在图标右侧 8 DIP：{name:?}");
    assert_eq!(list.commands().iter().filter(|command| matches!(command, DrawCommand::Text { .. })).count(), 1, "列表不画阴影");
}

/// 装配插件帧用的内容盒与绘制用的内容盒是同一套几何。
#[test]
fn component_content_box_matches_drawn_area()
{
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
        "components": [{ "instanceId": "c1", "componentId": "plugin.demo", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 200.0, "height": 120.0 }, "stateVersion": 1, "state": {} }]
    })).unwrap();
    let p = ApplicationPreferences::default();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let box1 = component_content_box(&scene, &p, "A", g, "c1").expect("应有内容盒");
    assert_eq!(box1, Rect::new(10.0, 34.0, 180.0, 80.0), "内容盒 = 内边距 10 / 标题 28 + 6 / 底部 6");
    assert!(component_content_box(&scene, &p, "B", g, "c1").is_none(), "其它屏不应给出内容盒");
    assert!(component_content_box(&scene, &p, "A", g, "missing").is_none(), "未知实例不应给出内容盒");
}

/// 主题冷光：焦点块外圈按 decoration.light 的冷光色与强度画两层光晕，不影响命中。
#[test]
fn focus_glow_uses_theme_light()
{
    let root = std::env::temp_dir().join(format!("desktop-tools-theme-glow-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default()));
    let folder = root.join("主题-冷光");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("manifest.ini"), "[plugin]\nid = plugin.test-glow\nname = 主题-冷光\nversion = 1.0.0\nrole = theme\n").unwrap();
    std::fs::write(folder.join("theme.json"), r##"{ "appearance": {}, "decoration": { "light": { "hoverGlow": "#00f0ff", "intensity": 50 } } }"##).unwrap();
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "unclassifiedItems": [],
        "fences": [{ "id": "f", "title": "资料", "monitorId": "A", "bounds": { "left": 40, "top": 40, "width": 300, "height": 200 }, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 200, "zIndex": 1 }]
    })).unwrap();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let themed = ApplicationPreferences { theme_plugin_id: Some("plugin.test-glow".into()), plugin_directory: root.to_string_lossy().to_string(), ..Default::default() };
    let list = draw_with_focus_content_and_plugins(&scene, &themed, "A", g, Some("f"), None, None);
    let halos: Vec<_> = list.commands().iter().filter_map(|command| match command {
        DrawCommand::StrokeRoundRect { rect, color, .. } if rect.x < 40. && color.to_unit()[0] < 0.1 && color.to_unit()[1] > 0.8 => Some(*rect),
        _ => None,
    }).collect();
    assert_eq!(halos.len(), 2, "焦点冷光应画两层：{:?}", list.commands());
    assert!(halos[0].width > 300., "冷光应画在块外侧：{:?}", halos[0]);
    // 冷光只影响绘制：命中条目与无主题时一致。
    let plain = ApplicationPreferences::default();
    let themed_hits: Vec<_> = scene_hits(&scene, &themed, "A", g, Some("f"), None).iter().map(|entry| (entry.id.clone(), entry.rect)).collect();
    let plain_hits: Vec<_> = scene_hits(&scene, &plain, "A", g, Some("f"), None).iter().map(|entry| (entry.id.clone(), entry.rect)).collect();
    assert_eq!(plain_hits, themed_hits, "冷光不得改变命中矩形");
    std::fs::remove_dir_all(&root).unwrap();
}

/// 主题装饰：渐变与标题字重进入绘制，但命中矩形与无装饰时完全一致（issue #18 约束）。
#[test]
fn decoration_changes_drawing_but_not_hit_geometry()
{
    let root = std::env::temp_dir().join(format!("desktop-tools-theme-decor-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default()));
    let folder = root.join("主题-测试");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("manifest.ini"), "[plugin]\nid = plugin.test-decor\nname = 主题-测试\nversion = 1.0.0\nrole = theme\n").unwrap();
    std::fs::write(folder.join("theme.json"), r##"{ "appearance": {}, "decoration": { "gradient": { "from": "#101820", "to": "#203040", "angle": 90 }, "typography": { "titleWeight": 700 }, "surface": { "border": "#ff8800" }, "bevel": { "style": "bevel", "size": 8 }, "overlay": { "kind": "scanlines", "color": "#00f0ff", "opacity": 5 } } }"##).unwrap();
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "unclassifiedItems": [],
        "fences": [{ "id": "f", "title": "资料", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 300, "height": 200 }, "members": ["a"], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 200, "zIndex": 1 }]
    })).unwrap();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let plain = ApplicationPreferences::default();
    let themed = ApplicationPreferences { theme_plugin_id: Some("plugin.test-decor".into()), plugin_directory: root.to_string_lossy().to_string(), ..Default::default() };
    let decorated = draw_snapshot(&scene, &themed, "A", g);
    assert!(decorated.commands().iter().any(|command| matches!(command, DrawCommand::FillPolygonGradient { .. })), "声明切角后渐变表面应走多边形指令");
    assert!(decorated.commands().iter().any(|command| matches!(command, DrawCommand::StrokePolygon { .. })), "切角表面的边框应走多边形描边");
    let overlay = decorated.commands().last().expect("应有叠层指令");
    assert!(matches!(overlay, DrawCommand::FillRoundRect { rect, .. } if rect.width == 800. && rect.height == 1.), "叠层扫描线横贯整个工作面：{overlay:?}");
    let title_weight = decorated.commands().iter().find_map(|command| match command {
        DrawCommand::Text { text, weight, .. } if text == "资料" => Some(*weight),
        _ => None,
    });
    assert_eq!(title_weight, Some(700), "标题字重取装饰声明");
    let plain_list = draw_snapshot(&scene, &plain, "A", g);
    assert!(!plain_list.commands().iter().any(|command| matches!(command, DrawCommand::FillLinearGradient { .. })), "无装饰时不发渐变指令");
    // 命中几何与装饰无关：同一份场景的命中条目矩形完全一致。
    let plain_hits: Vec<_> = scene_hits(&scene, &plain, "A", g, None, None).iter().map(|entry| (entry.id.clone(), entry.rect)).collect();
    let themed_hits: Vec<_> = scene_hits(&scene, &themed, "A", g, None, None).iter().map(|entry| (entry.id.clone(), entry.rect)).collect();
    assert_eq!(plain_hits, themed_hits, "装饰不得改变命中矩形");
    std::fs::remove_dir_all(&root).unwrap();
}

/// 输入原型用同一条绘制入口：传入内置内容时会画出时钟文字，不传内容时不画。
#[test]
fn focus_draw_includes_builtin_content_only_when_provided()
{
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
        "components": [{ "instanceId": "c1", "componentId": "official.local-clock", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 220, "height": 120 }, "stateVersion": 1, "state": {} }]
    })).unwrap();
    let p = ApplicationPreferences::default();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let directory = std::env::temp_dir().join(format!("desktop-tools-live-content-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let content = super::super::content::Content::read(&directory, &scene, &p);
    let with = draw_with_focus_content_and_plugins(&scene, &p, "A", g, None, Some(&content), None);
    assert!(with.commands().iter().any(|command| matches!(command, DrawCommand::TabularCaption { .. })), "传入内容时应画时钟文字（等宽数字指令）");
    let without = draw_with_focus_and_plugins(&scene, &p, "A", g, None, None);
    assert!(!without.commands().iter().any(|command| matches!(command, DrawCommand::Caption { .. } | DrawCommand::TabularCaption { .. })), "不传内容时只画外壳");
    std::fs::remove_dir_all(&directory).unwrap();
}

/// 收起态收集箱：标题换成最新条目、下面画摘要首行，正文行不画（页面折叠后内容视口隐藏）。
#[test]
fn collapsed_collect_box_uses_latest_item_peek_and_hides_rows()
{
    let dir = std::env::temp_dir().join(format!("desktop-tools-collapsed-peek-{}", std::process::id()));
    let collect = dir.join("collect");
    std::fs::create_dir_all(&collect).unwrap();
    std::fs::write(collect.join("a.md"), "第一条标题\n\n摘要首行\n摘要第二行").unwrap();
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
        "components": [{ "instanceId": "c1", "componentId": "official.collect-box", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 360, "height": 280 }, "stateVersion": 1, "state": {} }],
        "tileAppearances": { "component:c1": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": true, "autoExpand": false } }
    })).unwrap();
    let p = ApplicationPreferences::default();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let content = super::super::content::Content::read(&dir, &scene, &p);
    let (title, summary) = content.collect_peek().expect("应读到最新一条");
    let list = draw_with_content(&scene, &p, "A", g, Some(&content), None);
    let texts: Vec<String> = list.commands().iter().filter_map(|command| match command {
        DrawCommand::Text { text, .. } | DrawCommand::Caption { text, .. } => Some(text.clone()),
        _ => None,
    }).collect();
    assert!(texts.iter().any(|text| text == title), "收起态标题应换成最新条目 {title}：{texts:?}");
    assert!(texts.iter().any(|text| text == summary), "收起态应画摘要首行 {summary}：{texts:?}");
    assert!(!texts.iter().any(|text| text.contains("摘要第二行")), "收起态不画正文行：{texts:?}");
    assert!(!texts.iter().any(|text| text.contains("项")), "收起态不画列表状态栏：{texts:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

/// 插件格子：已渲染帧按内容盒平移进格子，优先于内置内容。
#[test]
fn plugin_frame_takes_precedence_over_builtin_content()
{
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
        "components": [{ "instanceId": "c1", "componentId": "plugin.demo", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 200.0, "height": 120.0 }, "stateVersion": 1, "state": {} }]
    })).unwrap();
    let p = ApplicationPreferences::default();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let mut tiles = PluginTiles::new();
    let mut draw = DrawList::new();
    draw.push(DrawCommand::Text { rect: Rect::new(0., 0., 60., 20.), text: "插件内容".into(), size: 13., weight: 400, color: Color::TRANSPARENT, align: TextAlign::Start, max_lines: 1 });
    tiles.insert("c1", crate::native_ui::render_tree::tile::TileFrame { draw, actions: Vec::new(), stats: crate::native_ui::render_tree::node::TreeStats::default(), rejection: None });
    let blocks = scene_blocks(&scene, &p, "A", g, None, None, Some(&tiles), None);
    let block = blocks.iter().find(|block| block.id == "c1").expect("应有组件块");
    assert!(block.list.validate().is_ok(), "帧内裁剪栈必须配对");
    let text = block.list.commands().iter().find_map(|command| match command {
        DrawCommand::Text { rect, text, .. } if text == "插件内容" => Some(*rect),
        _ => None,
    }).expect("应平移插件帧内的文本");
    // 内容盒 = 外壳内边距 10、标题轨道 28、上下 6：文本应落在 (10, 34) 起点。
    assert!((text.x - 10.0).abs() < 0.01 && (text.y - 34.0).abs() < 0.01, "帧内容应按内容盒平移：{text:?}");
    assert!(!block.list.commands().iter().any(|command| matches!(command, DrawCommand::Caption { .. })), "有插件帧时不应再画内置内容");
}

/// 插件动作区：与绘制同一内容盒平移，超出内容盒的片段不能被点中。
#[test]
fn plugin_actions_are_hittable_inside_the_content_box()
{
    use super::super::input::HitScene;
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
        "components": [{ "instanceId": "c1", "componentId": "plugin.demo", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 200.0, "height": 120.0 }, "stateVersion": 1, "state": {} }]
    })).unwrap();
    let p = ApplicationPreferences::default();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let mut tiles = PluginTiles::new();
    let actions = vec![
        crate::native_ui::render_tree::layout::ActionHit { action: "refresh".into(), rect: crate::native_ui::render_tree::draw::Rect::new(4.0, 4.0, 40.0, 24.0), path: "$[0]".into() }, // 完全在内容盒内。
        crate::native_ui::render_tree::layout::ActionHit { action: "overflow".into(), rect: crate::native_ui::render_tree::draw::Rect::new(170.0, 70.0, 40.0, 30.0), path: "$[1]".into() }, // 右下超出内容盒。
    ];
    tiles.insert("c1", crate::native_ui::render_tree::tile::TileFrame { draw: DrawList::new(), actions, stats: crate::native_ui::render_tree::node::TreeStats::default(), rejection: None });
    let hits = scene_hits(&scene, &p, "A", g, None, Some(&tiles));
    let hit_scene = HitScene::new(hits, None);
    // 内容盒 = (10, 34, 180, 80)：动作 (4,4) 落到 (14,38)，中心 (34,50)。
    assert_eq!(hit_scene.hit(34.0, 50.0).unwrap().region.as_str(), "action:refresh");
    // 两个片段相接处不能被内容区抢先：动作区仍优先。
    assert_eq!(hit_scene.hit(185.0, 109.0).unwrap().region.as_str(), "action:overflow", "裁剪后剩余部分仍可点");
    // 超出内容盒的右侧部分只剩内容区（内容盒右边界 190、下边界 114）。
    assert_eq!(hit_scene.hit(196.0, 118.0).unwrap().region.as_str(), "content");
}

/// 动作回传：点击动作区后用 `input.events` 重渲染同一实例，插件看到本次动作。
#[test]
fn stage_dispatch_rerenders_with_the_clicked_action()
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-stage-dispatch-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default())); // 本测试独占目录。
    let folder = directory.join("演示");
    std::fs::create_dir_all(folder.join("tile")).unwrap();
    std::fs::write(folder.join("tile/main.js"), "export default function render(input) { const clicked = (input.events || []).map((event) => event.action).join(','); return { type: 'column', gap: 4, children: [{ type: 'text', text: clicked ? ('点了 ' + clicked) : '未点', action: 'refresh', tone: '--fence-text' }] }; }\n").unwrap();
    std::fs::write(folder.join("index.js"), "export default 0;\n").unwrap();
    std::fs::write(folder.join("manifest.ini"), "[plugin]\nid = plugin.demo\nname = 演示\nversion = 1.0.0\n\n[entries]\ntile = tile/main.js\nsettings = index.js\n").unwrap();
    let manifest = std::fs::read_to_string(folder.join("manifest.ini")).unwrap();
    let session = crate::native_ui::render_tree::PluginSession::open(&folder, "manifest.ini", &manifest).expect("会话应打开");
    let mut stage = PluginStage {
        sessions: vec![session],
        palette: crate::native_ui::render_tree::TokenPalette::dark(),
        snapshots: std::collections::HashMap::new(),
        frames: std::collections::HashMap::new(),
        slots: std::collections::HashMap::from([("c1".to_string(), StageSlot { plugin_id: "plugin.demo".into(), capabilities: Vec::new(), monitor_id: "A".into(), bounds: crate::native_ui::render_tree::draw::Rect::new(0.0, 0.0, 180.0, 80.0) })]),
    };
    let frame = stage.dispatch("c1", "refresh").expect("应重渲染出帧");
    let texts: Vec<&str> = frame.draw.commands().iter().filter_map(|command| match command {
        DrawCommand::Text { text, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert!(texts.iter().any(|text| *text == "点了 refresh"), "插件应收到本次动作：{texts:?}");
    assert!(frame.actions.iter().any(|hit| hit.action == "refresh"), "重渲染后仍声明同一动作区");
    // 常驻宿主路径：写回该屏帧后，绘制与命中的下一轮都读新帧。
    stage.frames.insert("A".to_string(), PluginTiles::new());
    assert!(stage.dispatch_persist("c1", "refresh"), "应把重渲染结果写回该屏");
    let stored = stage.frames_for("A").and_then(|tiles| tiles.get("c1")).expect("该屏应存新帧");
    let stored_texts: Vec<&str> = stored.draw.commands().iter().filter_map(|command| match command {
        DrawCommand::Text { text, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert!(stored_texts.iter().any(|text| *text == "点了 refresh"), "写回的帧应是点击后的新帧：{stored_texts:?}");
    assert!(!stage.dispatch_persist("missing", "refresh"), "未知实例不写回");
    std::fs::remove_dir_all(directory).unwrap();
}

/// 端到端：真实插件帧 → 原生命中动作区 → input.events 重渲染成新的一帧。
#[test]
fn click_on_plugin_action_rerenders_the_instance()
{
    use super::super::input::HitScene;
    let directory = std::env::temp_dir().join(format!("desktop-tools-action-chain-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default())); // 本测试独占目录。
    let folder = directory.join("演示");
    std::fs::create_dir_all(folder.join("tile")).unwrap();
    std::fs::write(folder.join("tile/main.js"), "export default function render(input) { const clicked = (input.events || []).map((event) => event.action).join(','); return { type: 'column', gap: 4, children: [{ type: 'text', text: clicked ? ('点了 ' + clicked) : '未点', action: 'refresh', tone: '--fence-text' }] }; }\n").unwrap();
    std::fs::write(folder.join("index.js"), "export default 0;\n").unwrap();
    std::fs::write(folder.join("manifest.ini"), "[plugin]\nid = plugin.demo\nname = 演示\nversion = 1.0.0\n\n[entries]\ntile = tile/main.js\nsettings = index.js\n").unwrap();
    let manifest = std::fs::read_to_string(folder.join("manifest.ini")).unwrap();
    let session = crate::native_ui::render_tree::PluginSession::open(&folder, "manifest.ini", &manifest).expect("会话应打开");
    let stage = PluginStage {
        sessions: vec![session],
        palette: crate::native_ui::render_tree::TokenPalette::dark(),
        snapshots: std::collections::HashMap::new(),
        frames: std::collections::HashMap::new(),
        slots: std::collections::HashMap::from([("c1".to_string(), StageSlot { plugin_id: "plugin.demo".into(), capabilities: Vec::new(), monitor_id: "A".into(), bounds: crate::native_ui::render_tree::draw::Rect::new(10.0, 34.0, 180.0, 80.0) })]),
    };
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
        "components": [{ "instanceId": "c1", "componentId": "plugin.demo", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 200.0, "height": 120.0 }, "stateVersion": 1, "state": {} }]
    })).unwrap();
    let p = ApplicationPreferences::default();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let mut tiles = PluginTiles::new();
    tiles.insert("c1", stage.render_with_events("c1", &[]).expect("首帧应渲染成功"));
    let hits = HitScene::new(scene_hits(&scene, &p, "A", g, None, Some(&tiles)), None);
    let action_rect = tiles.get("c1").expect("应有帧").actions.first().cloned().expect("应声明动作区");
    // 内容盒与 slots 使用同一矩形：命中中心后应判定为动作区，而不是内容区。
    let hit = hits.hit(10.0 + action_rect.rect.x + action_rect.rect.width / 2.0, 34.0 + action_rect.rect.y + action_rect.rect.height / 2.0).expect("应命中插件格子");
    assert_eq!((hit.id.as_str(), hit.region.as_str()), ("c1", "action:refresh".to_string()));
    let clicked = stage.dispatch("c1", "refresh").expect("点击后应重渲染成功");
    let texts: Vec<&str> = clicked.draw.commands().iter().filter_map(|command| match command {
        DrawCommand::Text { text, .. } => Some(text.as_str()),
        _ => None,
    }).collect();
    assert!(texts.iter().any(|text| *text == "点了 refresh"), "重渲染后应看到本次动作：{texts:?}");
    std::fs::remove_dir_all(directory).unwrap();
}

/// 真实缩略图落定后按外框等比绘制，不再画占位。
#[test]
fn item_draws_real_thumbnail_after_it_arrives()
{
    let path = std::env::temp_dir().join(format!("desktop-tools-item-{}.png", std::process::id()));
    {
        let file = std::fs::File::create(&path).expect("创建样本");
        let mut encoder = png::Encoder::new(file, 96, 40); // 宽图：可暴露方形拉伸。
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.write_header().expect("写头").write_image_data(&[0, 90, 200, 255].repeat(96 * 40)).expect("写像素");
    }
    let reference = path.to_str().expect("路径可转 UTF-8");
    let thumbs = Thumbs::start(std::collections::HashMap::new()).expect("图像 STA 应可启动");
    let tile = Rect::new(0.0, 0.0, 68.0, 90.0);
    let mut list = DrawList::new();
    super::draw_item(&mut list, reference, tile, false, Color::TRANSPARENT, false, Some(&thumbs));
    assert!(!list.commands().iter().any(|command| matches!(command, DrawCommand::Image { .. })), "首帧先画占位");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while thumbs.settled() == 0 && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let mut list = DrawList::new();
    super::draw_item(&mut list, reference, tile, false, Color::TRANSPARENT, false, Some(&thumbs));
    let image = list.commands().iter().find_map(|command| match command {
        DrawCommand::Image { rect, .. } => Some(*rect),
        _ => None,
    }).expect("落定后应画真实图像");
    assert!((image.width - 48.0).abs() < 0.001 && (image.height - 20.0).abs() < 0.001, "等比 48×20：{image:?}");
    // 外框 (10, 9, 48, 48)：48×20 的图像水平铺满、竖向居中 ⇒ y = 9 + (48-20)/2。
    assert!((image.x - 10.0).abs() < 0.001 && (image.y - 23.0).abs() < 0.001, "居中于 48 外框：{image:?}");
    drop(thumbs);
    std::fs::remove_file(&path).ok();
}

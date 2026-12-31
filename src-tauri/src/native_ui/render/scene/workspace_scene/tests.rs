use super::super::geometry::{DpiScale, PixelRect};
use super::*;
use crate::native_ui::render::ui_params::UiParams;

/// 旧静态绘制入口的测试别名：统一走完整场景唯一静态入口，所有可选项为空。
fn draw_snapshot(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry) -> DrawList { draw_with_focus_content_thumbs_plugins_selected(s, p, id, g, None, None, None, None, &[], None, &mut Default::default(), std::time::Instant::now()) }

/// 只含设置层字体差值的参数快照：不读主题/覆盖文件，几何与测试可直接断言。
fn ui_params_with(entries: &[(&str, f32)]) -> UiParams
{
    let settings = entries.iter().map(|(key, value)| (key.to_string(), *value)).collect();
    UiParams::build(&settings, &std::collections::BTreeMap::new(), &std::collections::BTreeMap::new())
}

/// 门户与天气共享双槽外框，只交换功能顺序；绘制不得另算按钮矩形。
#[test]
fn portal_header_uses_the_shared_two_button_slots()
{
    use super::shell::Companion;
    use crate::native_ui::render::{geometry_dump::keys, portal_tile::PortalViewMode};
    let r = Rect::new(20., 35., 350., 160.);
    let (left, right) = header_buttons(r, true);
    let mut list = DrawList::new();
    draw_component_header(&mut list, r, 28., "门户".into(), 13., 650, Color(0xffffffff), 0.5, 1., false, 1., Some(Companion::View(PortalViewMode::List)));
    let drawn = |tag: &str| list.boxes().iter().find(|(key, _, _)| *key == tag).map(|(_, rect, _)| *rect);
    assert_eq!(drawn("portal.layout-toggle"), Some(left));
    assert_eq!(drawn(keys::FRAME_HEADER_COLLAPSE), right);
    assert!(list.commands().iter().any(|command| matches!(command, DrawCommand::PushOpacity { opacity } if *opacity == 0.5)));
}

/// 围栏外框恰好容纳单个完整成员；改变单格宽度随之变化，不改变高度策略。
#[test]
fn fence_minimum_fits_one_complete_member()
{
    let fixed = TileAppearance { title: None, title_mode: TileTitleMode::Fixed, button_mode: crate::contracts::TileButtonMode::Fixed, collapsed: false, auto_expand: false };
    let hover = TileAppearance { title_mode: TileTitleMode::Hover, ..fixed.clone() };
    let mut p = ApplicationPreferences::default();
    let params = UiParams::baseline();
    for width in [64, 68, 124]
    {
        p.fence_grid.width = width;
        let (outer, height) = fence_minimum(Some(&fixed), &p, &params);
        assert_eq!(height, 142.);
        let clip = fence_viewport(Rect::new(0., 0., outer as f32, height as f32), 28.);
        let list = fence_grid(&p, clip.width, FenceLayoutMode::List, 2);
        let tile = fence_grid(&p, clip.width, FenceLayoutMode::Tile, 2);
        assert_eq!((list.width, tile.width, tile.columns), (f32::from(width), f32::from(width), 1));
        assert_eq!(fence_minimum(Some(&hover), &p, &params), (outer, 114.), "悬浮标题不占标题轨道");
        assert_eq!(fence_minimum(None, &p, &params), (outer, height));
        assert!(outer >= crate::contracts::TILE_MIN_WIDTH, "持久布局还能接受该宽度");
    }
}

/// 组件呈现级下限与绘制同源：天气固定「完整」档 430×320 内容 + 24 留白 + 28 标题 = 454×372，
/// 与内容侧绘制/命中的实际尺寸一致；没有内容下限的组件返回 (0, 0)，由调用方叠公共底线。
#[test]
fn component_minimum_matches_drawn_weather_size()
{
    let p = ApplicationPreferences::default();
    let fixed = TileAppearance { title: None, title_mode: TileTitleMode::Fixed, button_mode: crate::contracts::TileButtonMode::Fixed, collapsed: false, auto_expand: false };
    let instance = |component: &str, state: serde_json::Value| crate::contracts::ComponentInstanceSnapshot { instance_id: "i".into(), component_id: component.into(), monitor_id: "A".into(), projection_monitor_id: None, projection_bounds: None, bounds: WorkspaceRect { left: 0., top: 0., width: 200., height: 120. }, state_version: 1, state };
    let full = instance("official.weather", serde_json::json!({ "weatherModeFixed": true, "weatherMode": "full" }));
    assert_eq!(component_minimum(&full, Some(&fixed), &p), (454., 372.), "固定完整档与内容侧 454×372 同源");
    let hourly = instance("official.weather", serde_json::json!({ "weatherModeFixed": true, "weatherMode": "hourly" }));
    assert_eq!(component_minimum(&hourly, Some(&fixed), &p), (404., 172.), "固定小时档 380×120");
    let auto = instance("official.weather", serde_json::json!({}));
    assert_eq!(component_minimum(&auto, Some(&fixed), &p), (192., 120.), "自动档允许缩回当天摘要");
    // 抽取前后行为不变：没有内容下限的组件返回 (0, 0)，呈现边界就是持久边界。
    let clock = instance("official.local-clock", serde_json::json!({}));
    assert_eq!(component_minimum(&clock, Some(&fixed), &p), (0., 0.));
    assert_eq!(component_bounds(&clock, Some(&fixed), &p), clock.bounds, "无内容下限时呈现边界等于持久边界");
}

/// 收集箱折叠标题：没有摘要时单行在 52 DIP 轨道里居中；有摘要时「标题 + 间距 6 + 摘要 14.4」两行块整体居中。
/// 来源：旧直达调用把标准字号 13 当成标题字号（19px 行盒），但 13px 基线实际绘制路径一直按收集标题角色 Δ−3（10px→15px 行盒）；
/// 按已确认加性字号模型统一到 Typography 角色快照，这里同步为真实基线的 15/20.5 与 10.3/31.3，不改容差。
#[test]
fn collect_collapsed_header_layout_centres_one_or_two_lines()
{
    let near = |actual: f32, expected: f32| (actual - expected).abs() < 0.01;
    let r = Rect::new(0., 0., 420., 56.);
    let face = crate::native_ui::render::content::CollectFace::default();
    let single = collect_header_layout(r, 52., &face, false);
    assert!(near(single.title.x, 6.) && near(single.title.y, 20.5) && near(single.title.width, 330.) && near(single.title.height, 15.), "{:?}", single.title);
    assert_eq!(single.subtitle, None, "没有摘要就没有第二行");
    // 旧界面工具列三枚按钮：排序在左、新建居中、折叠在最后一枚（契约表 frame.header.collapse 390,16）。
    assert!(near(single.sort.x, 338.) && near(single.sort.y, 16.) && near(single.sort.width, 24.), "{:?}", single.sort);
    assert!(near(single.create.x, 364.) && near(single.create.y, 16.), "{:?}", single.create);
    assert!(near(single.collapse.x, 390.) && near(single.collapse.y, 16.) && near(single.collapse.width, 24.), "{:?}", single.collapse);
    assert!(near(single.collapse.right() - single.sort.x, 76.) && near(single.collapse.right(), 414.), "三枚按钮 + 两个 2 DIP 间距共 76：{:?}", single);
    let double = collect_header_layout(r, 52., &face, true);
    assert!(near(double.title.y, 10.3), "两行块整体居中：{:?}", double.title);
    let subtitle = double.subtitle.expect("有摘要应给第二行");
    assert!(near(subtitle.y, 31.3) && near(subtitle.height, 14.4), "摘要 12px × 1.2：{:?}", subtitle);
    assert!(subtitle.bottom() <= 54., "摘要不越出标题轨道：{:?}", subtitle);
}

/// 标题透明度：固定标题恒不透明（不建层，绘制结果与旧实现一致）；
/// 悬浮浮现时标题自己一对透明度层，值与命令组共用同一条 200ms 轨道。
#[test]
fn header_title_carries_its_own_fade_layer()
{
    let r = Rect::new(10., 20., 300., 28.);
    let text = Color::rgba(0xda, 0xdc, 0xe0, 0xff);
    let mut resting = DrawList::new();
    draw_component_header(&mut resting, r, 28., "标题".into(), 13., 650, text, 0., 1.0, false, 1., None);
    assert!(matches!(resting.commands()[0], DrawCommand::Text { .. }), "固定标题直接画文字，不额外建层：{:?}", &resting.commands()[..2]);
    assert!(resting.is_balanced());
    let mut hover = DrawList::new();
    draw_component_header(&mut hover, r, 28., "标题".into(), 13., 650, text, 0.5, 0.5, false, 1., None);
    assert!(matches!(hover.commands()[0], DrawCommand::PushOpacity { opacity } if (opacity - 0.5).abs() < 1e-6), "浮现路径标题应带自己的透明度层");
    assert!(matches!(hover.commands()[1], DrawCommand::Text { .. }), "透明度层只包标题文字");
    assert!(matches!(hover.commands()[2], DrawCommand::PopOpacity), "标题透明度层应成对闭合");
    assert!(hover.is_balanced());
    // 围栏浮现路径同一口径：标题透明度与命令组各一层。
    let mut fence = DrawList::new();
    draw_fence_header(&mut fence, r, 28., "围栏".into(), 13., 650, text, 0., 0.25, FenceHeaderStyle { collapsed: false, sort: FenceSortMode::None, list_layout: false }, 1.);
    assert!(matches!(fence.commands()[0], DrawCommand::PushOpacity { opacity } if (opacity - 0.25).abs() < 1e-6), "围栏浮现路径标题同口径");
    assert!(matches!(fence.commands()[2], DrawCommand::PopOpacity));
    assert!(fence.is_balanced());
}

/// 悬浮标题只跟随 [`HeaderCommands`] 原始轨道，不受按钮偏好影响：固定按钮时命令组常显 1，
/// 但标题仍按 200ms 轨道淡入淡出（进入/退出中间帧、端点）；固定标题路径则恒不透明且不建层。
#[test]
fn hover_title_takes_the_raw_header_track_not_the_button_preference()
{
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let p = ApplicationPreferences { music_enabled: true, weather_enabled: true, ..Default::default() };
    for button_mode in ["hover", "fixed"]
    {
        // 固定按钮偏好只让命令组常显；标题透明度仍必须等于原始轨道值。
        let button_opacity = |track: f32| if button_mode == "fixed" { 1. } else { track };
        for (target, id) in [("fence", "f1"), ("music", "m1"), ("weather", "w1")]
        {
            let scene = header_scene(target, "hover", button_mode);
            let content = super::super::content::Content::default();
            let titles = crate::native_ui::render::headers::HeaderCommands::default();
            let title_at = |titles: &crate::native_ui::render::headers::HeaderCommands, track: f32, phase: &str| {
                let blocks = scene_blocks(&scene, &p, "A", g, Some(&content), Some(titles), None, None, None, &UiParams::load(&p));
                let block = blocks.iter().find(|block| block.id == id).unwrap_or_else(|| panic!("{target}/{button_mode} 应有块 {id}"));
                // 终态 1 不建层（固定标题的像素基线依赖这一点），中间帧才有一层。
                let depth = if track < 1. { 1 } else { 0 };
                assert_layer(&block.list, keys::FRAME_HEADER_TITLE, (track, depth), &format!("{target}/{button_mode} {phase} 标题透明度"));
                assert_layer(&block.list, keys::FRAME_HEADER_COMMANDS, (button_opacity(track), 1), &format!("{target}/{button_mode} {phase} 命令组不透明度"));
            };
            // 进入：起点 0、中间帧取轨道值。
            titles.pointer(0, Some(id), false, 0);
            titles.sample(0, 0, true);
            title_at(&titles, 0., "进入首帧");
            titles.sample(0, 100, true);
            let mid = titles.opacity(id);
            assert!(mid > 0. && mid < 1., "{target}/{button_mode} 进入中间帧应在 0 与 1 之间：{mid}");
            title_at(&titles, mid, "进入中间帧");
            // 端点 1。
            titles.sample(0, 1000, true);
            title_at(&titles, 1., "进入端点");
            // 退出：中间帧逐步回落，端点后覆盖层消失由 presented 决定。
            titles.pointer(0, None, true, 1000);
            titles.sample(0, 1100, true);
            let out = titles.opacity(id);
            assert!(out > 0. && out < 1., "{target}/{button_mode} 退出中间帧应在 0 与 1 之间：{out}");
            title_at(&titles, out, "退出中间帧");
        }
        // 固定标题：标题恒 1 且不建层（像素与改动前一致），命令组照旧遵守偏好/轨道。
        let scene = header_scene("music", "fixed", button_mode);
        let content = super::super::content::Content::default();
        let titles = crate::native_ui::render::headers::HeaderCommands::default();
        titles.pointer(0, Some("m1"), false, 0);
        titles.sample(0, 100, true);
        let mid = titles.opacity("m1");
        let blocks = scene_blocks(&scene, &p, "A", g, Some(&content), Some(&titles), None, None, None, &UiParams::load(&p));
        let block = blocks.iter().find(|block| block.id == "m1").expect("固定标题音乐块");
        assert_layer(&block.list, keys::FRAME_HEADER_TITLE, (1., 0), &format!("music/{button_mode} 固定标题"));
        assert_layer(&block.list, keys::FRAME_HEADER_COMMANDS, (button_opacity(mid), 1), &format!("music/{button_mode} 固定标题命令组"));
    }
}

/// 标题与命令组两个诊断键取自几何导出，避免测试里另写一份字符串。
use crate::native_ui::render::geometry_dump::keys;

/// 断言某个诊断键首次出现的指令所在累积透明度（栈内求积）与所处层数。
fn assert_layer(list: &DrawList, key: &str, expected: (f32, usize), message: &str)
{
    let mut layers: Vec<f32> = Vec::new();
    for (index, command) in list.commands().iter().enumerate()
    {
        match command
        {
            DrawCommand::PushOpacity { opacity } =>
            {
                layers.push(*opacity);
                continue;
            }
            DrawCommand::PopOpacity =>
            {
                layers.pop();
                continue;
            }
            _ =>
            {}
        }
        if list.tag_at(index) == Some(key)
        {
            let actual = (layers.iter().product::<f32>(), layers.len());
            let same = (actual.0 - expected.0).abs() < 1e-4 && actual.1 == expected.1;
            assert!(same, "{message}：预期透明度 {:?}，实测 {:?}", expected, actual);
            return;
        }
    }
    panic!("{message}：没有找到 {key}");
}

/// 单目标场景：围栏 / 音乐 / 天气各一份，标题与按钮偏好由参数给定。
fn header_scene(target: &str, title_mode: &str, button_mode: &str) -> WorkspaceSnapshot
{
    let appearance = serde_json::json!({ "title": null, "titleMode": title_mode, "buttonMode": button_mode, "collapsed": false, "autoExpand": false });
    let mut value = serde_json::json!({ "schemaVersion": 1, "revision": 1, "fences": [], "components": [], "unclassifiedItems": [] });
    match target
    {
        "fence" =>
        {
            value["fences"] = serde_json::json!([{ "id": "f1", "title": "围栏", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 300, "height": 200 }, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 200, "zIndex": 1 }]);
            value["tileAppearances"] = serde_json::json!({ "fence:f1": appearance });
        }
        "music" =>
        {
            value["components"] = serde_json::json!([{ "instanceId": "m1", "componentId": "official.music-control", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 260, "height": 200 }, "stateVersion": 1, "state": {} }]);
            value["tileAppearances"] = serde_json::json!({ "component:m1": appearance });
        }
        "weather" =>
        {
            value["components"] = serde_json::json!([{ "instanceId": "w1", "componentId": "official.weather", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 240, "height": 160 }, "stateVersion": 1, "state": {} }]);
            value["tileAppearances"] = serde_json::json!({ "component:w1": appearance });
        }
        other => panic!("未知目标 {other}"),
    }
    serde_json::from_value(value).expect("场景应可反序列化")
}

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
    // 标题工具列默认透明：先开透明度层，再裁剪命令组，三枚按钮与图标都在层内。
    assert!(matches!(list.commands()[3], DrawCommand::PushOpacity { opacity } if opacity == 0.));
    assert!(matches!(list.commands()[4], DrawCommand::PushClip { rect } if rect == Rect::new(148., 44., 76., 24.)));
    assert!(matches!(list.commands()[8], DrawCommand::PopClip));
    assert!(matches!(list.commands()[9], DrawCommand::PopOpacity));
    assert!(matches!(list.commands()[10], DrawCommand::PushClip { rect } if rect.y == 40. + 2. + 28.));
    // 成员格原点 (40, 78)：图标 48 在单元格内水平居中，上留 8px 内边距 + 1px 边框（页面 .desktop-item 内边距）。
    assert!(matches!(list.commands()[11], DrawCommand::FillRoundRect { rect, .. } if rect == Rect::new(50., 87., 48., 48.)));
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
    }))
    .unwrap();
    let p = ApplicationPreferences::default();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));

    let blocks = scene_blocks(&scene, &p, "A", g, None, None, None, None, None, &UiParams::load(&p));
    let block_ids: Vec<&str> = blocks.iter().map(|block| block.id.as_str()).collect();
    assert_eq!(block_ids, vec!["low", "high"]);
    let hits = scene_hits(&scene, &p, "A", g, None, None, &UiParams::load(&p));
    let hit_ids: Vec<&str> = hits.iter().skip(1).map(|entry| entry.id.as_str()).collect();
    assert_eq!(hit_ids, block_ids, "命中条目顺序必须与绘制顺序一致（除背景外）");
    assert_eq!(HitScene::new(hits, None).hit(100.0, 100.0).unwrap().id, "high");

    // 焦点 low：块整体移到末尾，命中也是 low 最先，重叠区不再点到 high。
    let focused_blocks = scene_blocks(&scene, &p, "A", g, None, None, None, None, Some("low"), &UiParams::load(&p));
    assert_eq!(focused_blocks.last().map(|block| block.id.as_str()), Some("low"));
    let focused_hits = scene_hits(&scene, &p, "A", g, Some("low"), None, &UiParams::load(&p));
    assert_eq!(focused_hits.last().map(|entry| entry.id.as_str()), Some("low"));
    assert_eq!(HitScene::new(focused_hits, Some("low")).hit(100.0, 100.0).unwrap().id, "low", "焦点格置顶后应吃掉重叠区命中");

    // 焦点边框画在焦点块自己的指令末尾：内容与边框同层，一起上移。
    let list = draw_with_focus_content_thumbs_plugins_selected(&scene, &p, "A", g, Some("low"), None, None, None, &[], None, &mut Default::default(), std::time::Instant::now());
    let last_is_accent = matches!(list.commands().last(), Some(DrawCommand::StrokeRoundRect { width, .. }) if (*width - 1.0).abs() < f32::EPSILON);
    assert!(last_is_accent, "最后一条应是焦点边框描边");
}

/// 未归类桌面项即使 zIndex 很大或获得焦点，也永远在围栏、组件、门户下方；格子获焦仍照常置顶。
#[test]
fn unfiled_desktop_item_stays_below_tiles_when_focused()
{
    use super::super::input::{HitScene, TargetKind};
    let item = "C:\\Users\\TIAmo\\Desktop\\待归类.txt";
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1,
        "fences": [{"id": "f", "title": "围栏", "monitorId": "A", "bounds": {"left": 0.0, "top": 0.0, "width": 300.0, "height": 220.0}, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 220.0, "zIndex": 1}],
        "components": [{"instanceId": "c", "componentId": "official.local-clock", "monitorId": "A", "bounds": {"left": 20.0, "top": 20.0, "width": 220.0, "height": 120.0}, "stateVersion": 1, "state": {}}],
        "folderPortals": [{"id": "p", "rootPath": "C:\\资料", "monitorId": "A", "bounds": {"left": 30.0, "top": 30.0, "width": 300.0, "height": 200.0}, "zIndex": 2, "appearance": {"title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": false, "autoExpand": false}}],
        "unclassifiedItems": [{"stableReference": item, "monitorId": "A", "position": {"left": 40.0, "top": 40.0}, "zIndex": 5000}]
    }))
    .unwrap();
    let p = ApplicationPreferences::default();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let blocks = |focus| scene_blocks(&scene, &p, "A", g, None, None, None, None, focus, &UiParams::load(&p));
    let ids = |focus| blocks(focus).iter().map(|block| block.id.clone()).collect::<Vec<_>>();
    let hit = |focus| {
        let hits = scene_hits(&scene, &p, "A", g, focus, None, &UiParams::load(&p));
        HitScene::new(hits, focus).hit(60.0, 70.0).unwrap()
    };

    // 不获焦也不靠数值碰运气：项 zIndex=5000 高于所有格子，仍先画。
    let plain = blocks(None);
    assert_eq!(plain.first().map(|block| block.id.as_str()), Some(item));
    assert_eq!(plain.first().map(|block| block.layout.kind), Some(TargetKind::Item));
    assert!(plain.iter().skip(1).all(|block| block.layout.kind != TargetKind::Item));
    assert_eq!(hit(None).kind != TargetKind::Item, true, "重叠点应命中上层格子");

    // 项获焦不改变块顺序、不改变重叠点命中，焦点描边仍留在它自己的块内。
    assert_eq!(ids(Some(item)), ids(None));
    let focused_item_hit = hit(Some(item));
    assert_ne!(focused_item_hit.id, item);
    assert_ne!(focused_item_hit.kind, TargetKind::Item);
    let list = draw_with_focus_content_thumbs_plugins_selected(&scene, &p, "A", g, Some(item), None, None, None, &[], None, &mut Default::default(), std::time::Instant::now());
    let outline = list.commands().iter().position(|command| matches!(command, DrawCommand::StrokeRoundRect { width, .. } if (*width - 1.0).abs() < f32::EPSILON)).expect("项获焦仍有描边");
    let tail = &list.commands()[outline + 1..];
    assert!(tail.iter().any(|command| matches!(command, DrawCommand::Text { text, .. } if text == "围栏")), "项描边之后还应继续画上层格子");

    // 格子获焦照旧整体置顶，重叠点命中变为该格子。
    assert_eq!(ids(Some("f")).last().map(String::as_str), Some("f"));
    assert_eq!(hit(Some("f")).id, "f");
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
    }))
    .unwrap();
    let p = ApplicationPreferences::default();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let entries = scene_hits(&scene, &p, "A", g, None, None, &UiParams::load(&p));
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
    let face = ItemNameFace::resolve(&ApplicationPreferences::default(), Role::DesktopItemName);
    let mut list = DrawList::new();
    super::draw_item(&mut list, r"C:\Users\TIAmo\Desktop\设计稿.png", tile, false, text, true, None, &face);
    let icon = list
        .commands()
        .iter()
        .find_map(|command| match command
        {
            DrawCommand::FillRoundRect { rect, .. } => Some(*rect),
            _ => None,
        })
        .expect("未就绪应有占位");
    assert_eq!((icon.width, icon.height), (48.0, 48.0), "平铺外框 48×48");
    assert!((icon.x - (tile.x + 10.0)).abs() < 0.001, "占位水平居中：{icon:?}");
    let texts: Vec<_> = list
        .commands()
        .iter()
        .filter_map(|command| match command
        {
            DrawCommand::Text { rect, text, size, max_lines, .. } => Some((*rect, text.clone(), *size, *max_lines)),
            _ => None,
        })
        .collect();
    assert_eq!(texts.len(), 2, "阴影 + 正文");
    assert_eq!(texts[0].1, "设计稿.png", "名称取引用路径末段");
    assert_eq!((texts[1].2, texts[1].3), (12.0, 2), "名称 12px、最多两行");
    assert!((texts[1].0.width - 60.0).abs() < 0.001 && texts[1].0.bottom() <= tile.bottom() + 0.01, "名称左右各留 4 内边距、在单元格内：{:?}", texts[1].0);
    assert!(texts[0].0.y > texts[1].0.y, "阴影在正文下方 1 DIP");
    // 列表模式：36 外框贴左，名称在图标右侧，不画阴影。
    let row = Rect::new(0.0, 0.0, 200.0, 46.0);
    let mut list = DrawList::new();
    super::draw_item(&mut list, r"C:\Users\TIAmo\Desktop\设计稿.png", row, true, text, false, None, &face);
    let icon = list
        .commands()
        .iter()
        .find_map(|command| match command
        {
            DrawCommand::FillRoundRect { rect, .. } => Some(*rect),
            _ => None,
        })
        .expect("列表占位");
    assert_eq!((icon.width, icon.height), (36.0, 36.0), "列表外框 36×36");
    assert!((icon.x - 4.0).abs() < 0.001 && (icon.y - 5.0).abs() < 0.001, "列表图标贴左居中：{icon:?}");
    let name = list
        .commands()
        .iter()
        .find_map(|command| match command
        {
            DrawCommand::Text { rect, .. } => Some(*rect),
            _ => None,
        })
        .expect("列表名称");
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
    }))
    .unwrap();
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
    std::fs::write(folder.join("theme.json"), r##"{ "appearance": {}, "ui": { "decoration.light.hoverGlow": "#00f0ff", "decoration.light.intensity": 50 } }"##).unwrap();
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "unclassifiedItems": [],
        "fences": [{ "id": "f", "title": "资料", "monitorId": "A", "bounds": { "left": 40, "top": 40, "width": 300, "height": 200 }, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 200, "zIndex": 1 }]
    }))
    .unwrap();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let themed = ApplicationPreferences { theme_plugin_id: Some("plugin.test-glow".into()), plugin_directory: root.to_string_lossy().to_string(), ..Default::default() };
    let list = draw_with_focus_content_thumbs_plugins_selected(&scene, &themed, "A", g, Some("f"), None, None, None, &[], None, &mut Default::default(), std::time::Instant::now());
    let halos: Vec<_> = list
        .commands()
        .iter()
        .filter_map(|command| match command
        {
            DrawCommand::StrokeRoundRect { rect, color, .. } if rect.x < 40. && color.to_unit()[0] < 0.1 && color.to_unit()[1] > 0.8 => Some(*rect),
            _ => None,
        })
        .collect();
    assert_eq!(halos.len(), 2, "焦点冷光应画两层：{:?}", list.commands());
    assert!(halos[0].width > 300., "冷光应画在块外侧：{:?}", halos[0]);
    // 冷光只影响绘制：命中条目与无主题时一致。
    let plain = ApplicationPreferences::default();
    let themed_hits: Vec<_> = scene_hits(&scene, &themed, "A", g, Some("f"), None, &UiParams::load(&themed)).iter().map(|entry| (entry.id.clone(), entry.rect)).collect();
    let plain_hits: Vec<_> = scene_hits(&scene, &plain, "A", g, Some("f"), None, &UiParams::load(&plain)).iter().map(|entry| (entry.id.clone(), entry.rect)).collect();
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
    std::fs::write(folder.join("theme.json"), r##"{ "appearance": {}, "ui": { "decoration.gradient.from": "#101820", "decoration.gradient.to": "#203040", "decoration.gradient.angle": 90, "decoration.typography.titleWeight": 700, "decoration.surface.border": "#ff8800", "decoration.bevel.style": "bevel", "decoration.bevel.size": 8, "decoration.overlay.kind": "scanlines", "decoration.overlay.color": "#00f0ff", "decoration.overlay.opacity": 5 } }"##).unwrap();
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "unclassifiedItems": [],
        "fences": [{ "id": "f", "title": "资料", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 300, "height": 200 }, "members": ["a"], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 200, "zIndex": 1 }]
    }))
    .unwrap();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let plain = ApplicationPreferences::default();
    let themed = ApplicationPreferences { theme_plugin_id: Some("plugin.test-decor".into()), plugin_directory: root.to_string_lossy().to_string(), ..Default::default() };
    let decorated = draw_snapshot(&scene, &themed, "A", g);
    // 45° 切角只给交互控件；格子外壳始终走圆角指令（渐变表面 + 圆角描边），不再因 bevel 声明变成多边形。
    assert!(decorated.commands().iter().any(|command| matches!(command, DrawCommand::FillLinearGradient { .. })), "声明渐变后格子表面应走线性渐变指令");
    assert!(decorated.commands().iter().any(|command| matches!(command, DrawCommand::StrokeRoundRect { .. })), "格子边框始终走圆角描边");
    assert!(!decorated.commands().iter().any(|command| matches!(command, DrawCommand::FillPolygonGradient { .. } | DrawCommand::StrokePolygon { .. })), "bevel 不再作用于格子外壳");
    let overlay = decorated.commands().last().expect("应有叠层指令");
    assert!(matches!(overlay, DrawCommand::FillRoundRect { rect, .. } if rect.width == 800. && rect.height == 1.), "叠层扫描线横贯整个工作面：{overlay:?}");
    let title_weight = decorated.commands().iter().find_map(|command| match command
    {
        DrawCommand::Text { text, weight, .. } if text == "资料" => Some(*weight),
        _ => None,
    });
    assert_eq!(title_weight, Some(700), "标题字重取装饰声明");
    let plain_list = draw_snapshot(&scene, &plain, "A", g);
    assert!(!plain_list.commands().iter().any(|command| matches!(command, DrawCommand::FillLinearGradient { .. })), "无装饰时不发渐变指令");
    // 命中几何与装饰无关：同一份场景的命中条目矩形完全一致。
    let plain_hits: Vec<_> = scene_hits(&scene, &plain, "A", g, None, None, &UiParams::load(&plain)).iter().map(|entry| (entry.id.clone(), entry.rect)).collect();
    let themed_hits: Vec<_> = scene_hits(&scene, &themed, "A", g, None, None, &UiParams::load(&themed)).iter().map(|entry| (entry.id.clone(), entry.rect)).collect();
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
    }))
    .unwrap();
    let p = ApplicationPreferences::default();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let directory = std::env::temp_dir().join(format!("desktop-tools-live-content-{}", std::process::id()));
    std::fs::create_dir_all(&directory).unwrap();
    let content = super::super::content::Content::read(&directory, &scene, &p);
    let with = draw_with_focus_content_thumbs_plugins_selected(&scene, &p, "A", g, None, Some(&content), None, None, &[], None, &mut Default::default(), std::time::Instant::now());
    assert!(with.commands().iter().any(|command| matches!(command, DrawCommand::TabularCaption { .. })), "传入内容时应画时钟文字（等宽数字指令）");
    let without = draw_with_focus_content_thumbs_plugins_selected(&scene, &p, "A", g, None, None, None, None, &[], None, &mut Default::default(), std::time::Instant::now());
    assert!(!without.commands().iter().any(|command| matches!(command, DrawCommand::Caption { .. } | DrawCommand::TabularCaption { .. })), "不传内容时只画外壳");
    std::fs::remove_dir_all(&directory).unwrap();
}

/// 收起态收集箱：标题换成最新条目、下面画摘要首行，正文行不画（页面折叠后内容视口隐藏）。
#[test]
fn collapsed_collect_box_uses_latest_item_peek_and_hides_rows()
{
    let dir = std::env::temp_dir().join(format!("desktop-tools-collapsed-peek-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir); // 清理同 PID 遗留夹具，避免旧清单位于最新条目之后干扰摘要断言。
    std::fs::create_dir_all(&dir).unwrap();
    // 通过领域事务写入 collect.json 与正文，不绕过清单直接向 collect 目录放文件。
    let item = crate::backend::features::collect::create(&dir, "a").unwrap();
    crate::backend::features::collect::save(&dir, &item.name, "第一条标题\n\n摘要首行\n摘要第二行").unwrap();
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
        "components": [{ "instanceId": "c1", "componentId": "official.collect-box", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 360, "height": 280 }, "stateVersion": 1, "state": {} }],
        "tileAppearances": { "component:c1": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": true, "autoExpand": false } }
    }))
    .unwrap();
    let p = ApplicationPreferences::default();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let content = super::super::content::Content::read(&dir, &scene, &p);
    let (title, summary) = content.collect_peek().expect("应读到最新一条");
    let list = draw_with_focus_content_thumbs_plugins_selected(&scene, &p, "A", g, None, Some(&content), None, None, &[], None, &mut Default::default(), std::time::Instant::now());
    let texts: Vec<String> = list
        .commands()
        .iter()
        .filter_map(|command| match command
        {
            DrawCommand::Text { text, .. } | DrawCommand::Caption { text, .. } => Some(text.clone()),
            _ => None,
        })
        .collect();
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
    }))
    .unwrap();
    let p = ApplicationPreferences::default();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let mut tiles = PluginTiles::new();
    let mut draw = DrawList::new();
    draw.push(DrawCommand::Text { rect: Rect::new(0., 0., 60., 20.), text: "插件内容".into(), size: 13., weight: 400, color: Color::TRANSPARENT, align: TextAlign::Start, max_lines: 1 });
    tiles.insert("c1", crate::native_ui::render_tree::tile::TileFrame { draw, actions: Vec::new(), stats: crate::native_ui::render_tree::node::TreeStats::default(), rejection: None, opacity_motion: None });
    let blocks = scene_blocks(&scene, &p, "A", g, None, None, None, Some(&tiles), None, &UiParams::load(&p));
    let block = blocks.iter().find(|block| block.id == "c1").expect("应有组件块");
    assert!(block.list.validate().is_ok(), "帧内裁剪栈必须配对");
    let text = block
        .list
        .commands()
        .iter()
        .find_map(|command| match command
        {
            DrawCommand::Text { rect, text, .. } if text == "插件内容" => Some(*rect),
            _ => None,
        })
        .expect("应平移插件帧内的文本");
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
    }))
    .unwrap();
    let p = ApplicationPreferences::default();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let mut tiles = PluginTiles::new();
    let actions = vec![
        crate::native_ui::render_tree::layout::ActionHit { action: "refresh".into(), rect: crate::native_ui::render_tree::draw::Rect::new(4.0, 4.0, 40.0, 24.0), path: "$[0]".into() },     // 完全在内容盒内。
        crate::native_ui::render_tree::layout::ActionHit { action: "overflow".into(), rect: crate::native_ui::render_tree::draw::Rect::new(170.0, 70.0, 40.0, 30.0), path: "$[1]".into() }, // 右下超出内容盒。
    ];
    tiles.insert("c1", crate::native_ui::render_tree::tile::TileFrame { draw: DrawList::new(), actions, stats: crate::native_ui::render_tree::node::TreeStats::default(), rejection: None, opacity_motion: None });
    let hits = scene_hits(&scene, &p, "A", g, None, Some(&tiles), &UiParams::load(&p));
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
    let mut stage = PluginStage { sessions: vec![session], palette: crate::native_ui::render_tree::TokenPalette::dark(), snapshots: std::collections::HashMap::new(), frames: std::collections::HashMap::new(), slots: std::collections::HashMap::from([("c1".to_string(), StageSlot { plugin_id: "plugin.demo".into(), capabilities: Vec::new(), monitor_id: "A".into(), bounds: crate::native_ui::render_tree::draw::Rect::new(0.0, 0.0, 180.0, 80.0) })]) };
    let frame = stage.dispatch("c1", "refresh").expect("应重渲染出帧");
    let texts: Vec<&str> = frame
        .draw
        .commands()
        .iter()
        .filter_map(|command| match command
        {
            DrawCommand::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert!(texts.iter().any(|text| *text == "点了 refresh"), "插件应收到本次动作：{texts:?}");
    assert!(frame.actions.iter().any(|hit| hit.action == "refresh"), "重渲染后仍声明同一动作区");
    // 常驻宿主路径：写回该屏帧后，绘制与命中的下一轮都读新帧。
    stage.frames.insert("A".to_string(), PluginTiles::new());
    assert!(stage.dispatch_persist("c1", "refresh"), "应把重渲染结果写回该屏");
    let stored = stage.frames_for("A").and_then(|tiles| tiles.get("c1")).expect("该屏应存新帧");
    let stored_texts: Vec<&str> = stored
        .draw
        .commands()
        .iter()
        .filter_map(|command| match command
        {
            DrawCommand::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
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
    let stage = PluginStage { sessions: vec![session], palette: crate::native_ui::render_tree::TokenPalette::dark(), snapshots: std::collections::HashMap::new(), frames: std::collections::HashMap::new(), slots: std::collections::HashMap::from([("c1".to_string(), StageSlot { plugin_id: "plugin.demo".into(), capabilities: Vec::new(), monitor_id: "A".into(), bounds: crate::native_ui::render_tree::draw::Rect::new(10.0, 34.0, 180.0, 80.0) })]) };
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
        "components": [{ "instanceId": "c1", "componentId": "plugin.demo", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 200.0, "height": 120.0 }, "stateVersion": 1, "state": {} }]
    }))
    .unwrap();
    let p = ApplicationPreferences::default();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let mut tiles = PluginTiles::new();
    tiles.insert("c1", stage.render_with_events("c1", &[]).expect("首帧应渲染成功"));
    let hits = HitScene::new(scene_hits(&scene, &p, "A", g, None, Some(&tiles), &UiParams::load(&p)), None);
    let action_rect = tiles.get("c1").expect("应有帧").actions.first().cloned().expect("应声明动作区");
    // 内容盒与 slots 使用同一矩形：命中中心后应判定为动作区，而不是内容区。
    let hit = hits.hit(10.0 + action_rect.rect.x + action_rect.rect.width / 2.0, 34.0 + action_rect.rect.y + action_rect.rect.height / 2.0).expect("应命中插件格子");
    assert_eq!((hit.id.as_str(), hit.region.as_str()), ("c1", "action:refresh".to_string()));
    let clicked = stage.dispatch("c1", "refresh").expect("点击后应重渲染成功");
    let texts: Vec<&str> = clicked
        .draw
        .commands()
        .iter()
        .filter_map(|command| match command
        {
            DrawCommand::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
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
    let face = ItemNameFace::resolve(&ApplicationPreferences::default(), Role::DesktopItemName);
    let mut list = DrawList::new();
    super::draw_item(&mut list, reference, tile, false, Color::TRANSPARENT, false, Some(&thumbs), &face);
    // 已知文件在真实缩略图到达前先画系统通用图标（不是空白占位）。
    assert!(list.commands().iter().any(|command| matches!(command, DrawCommand::Image { .. })), "首帧先画系统图标");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
    while thumbs.settled() == 0 && std::time::Instant::now() < deadline
    {
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let mut list = DrawList::new();
    super::draw_item(&mut list, reference, tile, false, Color::TRANSPARENT, false, Some(&thumbs), &face);
    let image = list
        .commands()
        .iter()
        .find_map(|command| match command
        {
            DrawCommand::Image { rect, .. } => Some(*rect),
            _ => None,
        })
        .expect("落定后应画真实图像");
    assert!((image.width - 48.0).abs() < 0.001 && (image.height - 20.0).abs() < 0.001, "等比 48×20：{image:?}");
    // 外框 (10, 9, 48, 48)：48×20 的图像水平铺满、竖向居中 ⇒ y = 9 + (48-20)/2。
    assert!((image.x - 10.0).abs() < 0.001 && (image.y - 23.0).abs() < 0.001, "居中于 48 外框：{image:?}");
    drop(thumbs);
    std::fs::remove_file(&path).ok();
}

/// 围栏标题工具列按契约贴右：宽 480 时命令组 (398,4,76,24)，折叠/排序/平铺各 24×24、间距 2；
/// 命中与绘制共用同一份按钮几何（不是图标墨迹）。
#[test]
fn fence_commands_sit_inside_the_title_track_with_three_24_dip_buttons()
{
    let wide = Rect::new(0., 0., 480., 360.);
    assert_eq!(fence_commands_rect(wide, 28.), Rect::new(398., 4., 76., 24.));
    let buttons = fence_header_buttons(wide, 28.);
    assert_eq!(buttons, [Rect::new(450., 4., 24., 24.), Rect::new(398., 4., 24., 24.), Rect::new(424., 4., 24., 24.)]);
    assert_eq!(fence_header_button_at(wide, 28., (410., 10.)), Some(1));
    assert_eq!(fence_header_button_at(wide, 28., (436., 10.)), Some(2));
    assert_eq!(fence_header_button_at(wide, 28., (462., 10.)), Some(0));
    assert_eq!(fence_header_button_at(wide, 28., (423., 10.)), None, "间距不是热区");
    assert_eq!(fence_header_button_at(wide, 28., (410., 40.)), None, "标题轨道下不是热区");
    let narrow = Rect::new(0., 0., 300., 260.);
    assert_eq!(fence_commands_rect(narrow, 28.), Rect::new(218., 4., 76., 24.));
    assert_eq!(fence_header_buttons(narrow, 28.)[0].right(), 294.);
}

/// 围栏标题文本右界止于命令组左界再减 2（标题栏 gap），与契约 6,6.5·390×19 一致。
#[test]
fn fence_title_stops_before_the_hover_commands()
{
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({"schemaVersion":1,"revision":4,"fences":[{"id":"f","title":"围栏","monitorId":"A","bounds":{"left":0,"top":0,"width":480,"height":360},"members":[],"layoutMode":"tile","scrollTop":0,"collapsed":false,"lastExpandedHeight":360,"zIndex":1}],"unclassifiedItems":[]})).unwrap();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 1920, 1080), DpiScale::new(96));
    let list = draw_snapshot(&scene, &ApplicationPreferences::default(), "A", g);
    let title = list
        .commands()
        .iter()
        .find_map(|command| match command
        {
            DrawCommand::Text { rect, text, .. } if text == "围栏" => Some(*rect),
            _ => None,
        })
        .expect("围栏标题应绘制");
    assert_eq!(title, Rect::new(6., 6.5, 390., 19.));
    let commands = list
        .commands()
        .iter()
        .find_map(|command| match command
        {
            DrawCommand::PushClip { rect } if *rect == fence_commands_rect(Rect::new(0., 0., 480., 360.), 28.) => Some(*rect),
            _ => None,
        })
        .expect("命令组应按契约矩形裁剪");
    assert_eq!(commands.right(), 474.);
    assert!(list.boxes().iter().any(|(key, rect, radius)| key == "frame.header.collapse" && *rect == Rect::new(450., 4., 24., 24.) && *radius == 3.));
    assert!(list.boxes().iter().any(|(key, rect, _)| key == "frame.header.sort" && *rect == Rect::new(398., 4., 24., 24.)));
    assert!(list.boxes().iter().any(|(key, rect, _)| key == "frame.header.layout" && *rect == Rect::new(424., 4., 24., 24.)));
}

/// 门户标题为共享双槽工具组保留空间，即使当前透明度为零。
#[test]
fn portal_title_reserves_the_shared_command_group()
{
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 3,
        "fences": [], "unclassifiedItems": [],
        "folderPortals": [{ "id": "p", "rootPath": "C:\\资料", "monitorId": "A", "bounds": {"left":0,"top":0,"width":480,"height":360}, "zIndex": 1, "appearance": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": false, "autoExpand": false } }]
    }))
    .expect("门户外壳场景应可反序列化");
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 1920, 1080), DpiScale::new(96));
    let list = draw_snapshot(&scene, &ApplicationPreferences::default(), "A", g);
    let title = list
        .commands()
        .iter()
        .find_map(|command| match command
        {
            DrawCommand::Text { rect, text, .. } if text == "资料" => Some(*rect),
            _ => None,
        })
        .expect("门户标题应绘制");
    let (left, right) = header_buttons(Rect::new(0., 0., 480., 360.), true);
    assert_eq!((title.x, title.y, title.height), (6., 6.5, 19.));
    assert_eq!(left.x - title.right(), 2., "不能让标题伸进新增的第二个按钮槽");
    let group = list
        .commands()
        .iter()
        .enumerate()
        .find_map(|(index, command)| match command
        {
            DrawCommand::PushClip { rect } if list.tag_at(index) == Some(keys::FRAME_HEADER_COMMANDS) => Some(*rect),
            _ => None,
        })
        .expect("门户应有共享标题工具列");
    assert_eq!((group.x, group.right()), (left.x, right.unwrap().right()));
    assert!(list.commands().iter().any(|command| matches!(command, DrawCommand::PushOpacity { opacity } if *opacity == 0.)), "待机仍预留工具组而非显示");
}

/// 门户视图按钮与围栏三按钮、收集箱折叠按钮同一份 24×24 盒、16 DIP 图标与 4 DIP 内距。
///
/// 用户体感「平铺按钮偏大」时先锁定几何来源：门户不单独调按钮盒，差异只可能来自图标墨迹。
#[test]
fn portal_view_button_shares_the_toolbar_geometry()
{
    let r = Rect::new(20., 35., 350., 160.);
    let (view, collapse) = header_buttons(r, true);
    let collapse = collapse.expect("展开门户应有折叠按钮");
    let fence = fence_header_buttons(r, 28.);
    let collect = super::shell::collect_header_buttons(fence_commands_rect(r, 28.));
    for button in [view, collapse, fence[0], fence[1], fence[2], collect[0], collect[1], collect[2]]
    {
        assert_eq!((button.width, button.height), (24., 24.), "公共标题按钮统一 24 DIP 命中盒：{button:?}");
    }
    assert_eq!(collapse, Rect::new(r.right() - 30., r.y + 4., 24., 24.), "折叠按钮贴右内缩 4");
    assert_eq!(view.x, collapse.x - 26., "视图按钮在折叠按钮左侧，间距 2 DIP");
    let icon = |button: Rect| Rect::new(button.x + 4., button.y + 4., 16., 16.);
    assert_eq!(icon(view), Rect::new(view.x + (view.width - 16.) / 2., view.y + (view.height - 16.) / 2., 16., 16.), "图标 16 DIP 居中，四边各留 4");
    // 绘制同样落在 16 DIP 图标位：与围栏工具栏共用同一张 16 DIP 图标，不再用程序化横条顶满按钮。
    let mut list = DrawList::new();
    draw_component_header(&mut list, r, 28., "门户".into(), 13., 650, Color(0xffffffff), 1., 1., false, 1., Some(super::shell::Companion::View(crate::native_ui::render::portal_tile::PortalViewMode::Tile)));
    assert!(list.commands().iter().any(|command| matches!(command, DrawCommand::Image { rect, .. } if *rect == icon(view))), "视图图标与围栏共用 16 DIP 图标位，居中于 24 DIP 按钮");
}

/// 长标题门户：标题盒按实际命令组宽度收窄、止于视图按钮左缘；折叠态没有视图按钮时不额外预留。
#[test]
fn portal_long_title_stops_at_the_actual_command_width()
{
    let title = "这是一个特别长的文件夹门户标题会在按钮前压缩";
    let scene = |collapsed: bool| -> WorkspaceSnapshot {
        serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 3,
            "fences": [], "unclassifiedItems": [],
            "folderPortals": [{ "id": "p", "rootPath": "C:\\资料", "monitorId": "A", "bounds": {"left":0,"top":0,"width":480,"height":360}, "zIndex": 1, "appearance": { "title": title, "titleMode": "fixed", "buttonMode": "hover", "collapsed": collapsed, "autoExpand": false } }]
        }))
        .expect("门户外壳场景应可反序列化")
    };
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 1920, 1080), DpiScale::new(96));
    let draw = |collapsed: bool| draw_snapshot(&scene(collapsed), &ApplicationPreferences::default(), "A", g);
    let title_box = |list: &DrawList| {
        list.commands()
            .iter()
            .find_map(|command| match command
            {
                DrawCommand::Text { rect, text, .. } if text == title => Some(*rect),
                _ => None,
            })
            .expect("长标题应绘制")
    };
    let group = |list: &DrawList| {
        list.commands()
            .iter()
            .enumerate()
            .find_map(|(index, command)| match command
            {
                DrawCommand::PushClip { rect } if list.tag_at(index) == Some(keys::FRAME_HEADER_COMMANDS) => Some(*rect),
                _ => None,
            })
            .expect("门户应有共享标题工具列")
    };
    let expanded = draw(false);
    let (view, _collapse) = header_buttons(Rect::new(0., 0., 480., 360.), true);
    let commands = group(&expanded);
    let box_rect = title_box(&expanded);
    assert!(box_rect.right() <= commands.x, "标题不得压到视图按钮：{} > {}", box_rect.right(), commands.x);
    assert_eq!(commands.x, view.x, "命令组左缘就是视图按钮左缘");
    assert_eq!(commands.width, super::shell::portal_commands_width(false), "共享外壳收到的命令组宽度与实际绘制一致");
    assert!(box_rect.width < commands.x - box_rect.x, "长标题被压到预留宽度内，而不是撑满整条轨道");
    let folded = draw(true);
    let (folded_collapse, view_slot) = header_buttons(Rect::new(0., 0., 480., 28.), false);
    assert!(view_slot.is_none(), "折叠态没有视图按钮");
    let commands = group(&folded);
    assert_eq!(commands.width, super::shell::portal_commands_width(true), "折叠态只按折叠按钮预留");
    assert_eq!(commands.width, folded_collapse.width, "只占一枚按钮，不额外预留视图槽");
    assert_eq!(title_box(&folded).right(), folded_collapse.x - 2., "折叠态标题只让出折叠按钮与 2 DIP 间距");
}

/// 主题投影位图本身：中心不透明度就是主题色 alpha，向外单调衰减，边缘已衰减到看不见。
///
/// 这一条守住「真高斯」而不是叠层近似：位图只有一张，衰减必须连续。
#[test]
fn theme_shadow_bitmap_is_gaussian_and_keeps_theme_alpha()
{
    let color = Color(0x00000066); // 主题 `decoration.shadow` 的 `#00000066`：黑色、alpha 0.4。
    let spec = super::shell::ShadowSpec::new(8., 26.);
    let image = super::shell::shadow_bitmap(spec, color);
    let side = image.width();
    assert_eq!(image.height(), side, "位图是正方形，四角对称");
    let alpha = |x: u32, y: u32| image.pixels()[((y * side + x) * 4 + 3) as usize];
    let centre = alpha(side / 2, side / 2);
    assert!((i32::from(centre) - 102).abs() <= 1, "中心不透明度等于主题 alpha 0.4（102/255）：{centre}");
    assert!(alpha(0, side / 2) <= 4, "位图边缘已经衰减到几乎看不见：{}", alpha(0, side / 2));
    let mut previous = 0;
    for x in 0..=side / 2
    {
        let value = alpha(x, side / 2);
        assert!(value >= previous, "从边框到中心的 alpha 单调不减：x={x} {value} < {previous}");
        previous = value;
    }
    let levels = (0..side).map(|x| alpha(x, side / 2)).collect::<std::collections::BTreeSet<_>>();
    assert!(levels.len() > 8, "边缘是连续衰减而不是几层台阶：{} 级", levels.len());
}

/// 位图按（圆角、模糊半径、颜色）缓存：同参数命中同一张，主题参数变化才重建。
#[test]
fn theme_shadow_bitmap_is_cached_per_theme_parameters()
{
    let color = Color(0x00000066);
    let spec = super::shell::ShadowSpec::new(8., 26.);
    let first = super::shell::shadow_bitmap(spec, color);
    let again = super::shell::shadow_bitmap(spec, color);
    assert_eq!(first.identity(), again.identity(), "同一主题参数位图只生成一次，后续命中缓存");
    let blurrier = super::shell::shadow_bitmap(super::shell::ShadowSpec::new(8., 40.), color);
    assert_ne!(first.identity(), blurrier.identity(), "模糊半径变化要重建位图");
    assert!(blurrier.width() > first.width(), "模糊半径越大位图越大：{} vs {}", blurrier.width(), first.width());
    let rounder = super::shell::shadow_bitmap(super::shell::ShadowSpec::new(8., 26.), Color(0x00000099));
    assert_ne!(first.identity(), rounder.identity(), "颜色（含 alpha）变化要重建位图");
    assert!(super::shell::ShadowSpec::new(8., 40.).inset > spec.inset, "模糊半径进入九宫格切片线");
}

/// 九宫格切片：角块原样、上下边只横向拉伸、左右边只纵向拉伸、中心双轴拉伸，9 块正好铺满外框。
#[test]
fn theme_shadow_nine_slice_stretches_edges_only()
{
    let spec = super::shell::ShadowSpec::new(8., 26.);
    let outer = Rect::new(1., 11., 278., 198.);
    let slices = super::shell::nine_slices(outer, spec.inset, spec.side as f32);
    let covered: f32 = slices.iter().map(|slice| slice.dst.width * slice.dst.height).sum();
    assert!((covered - outer.width * outer.height).abs() < 0.01, "9 块铺满外框且互不重叠");
    for index in [0, 2, 6, 8]
    {
        assert_eq!(slices[index].dst.width, slices[index].src.width, "角块不横向拉伸：{index}");
        assert_eq!(slices[index].dst.height, slices[index].src.height, "角块不纵向拉伸：{index}");
    }
    for index in [1, 7]
    {
        assert_eq!(slices[index].dst.height, slices[index].src.height, "上下边不纵向拉伸：{index}");
        assert!(slices[index].dst.width > slices[index].src.width * 4., "上下边横向拉伸：{index}");
    }
    for index in [3, 5]
    {
        assert_eq!(slices[index].dst.width, slices[index].src.width, "左右边不横向拉伸：{index}");
        assert!(slices[index].dst.height > slices[index].src.height * 4., "左右边纵向拉伸：{index}");
    }
    assert!(slices[4].dst.width > slices[4].src.width * 4. && slices[4].dst.height > slices[4].src.height * 4., "中心双轴拉伸");
    for slice in slices
    {
        assert!(slice.src.x >= 0. && slice.src.y >= 0., "源矩形不越出位图：{:?}", slice.src);
        assert!(slice.src.right() <= spec.side as f32 + 0.01 && slice.src.bottom() <= spec.side as f32 + 0.01, "源矩形不越出位图：{:?}", slice.src);
    }
}

/// 主题投影：模糊位图按九宫格铺在格子边框盒外，整帧先铺投影再画表面，不落进任何格子矩形。
///
/// 位图是共享的同一张（每帧只生成一次）；格子间隙小于投影外扩时，裁剪带会被邻居矩形切成多段，
/// 每段内的切片互不重叠（不会把 alpha 叠浓），也不得压进任何格子的标题带或圆角缺口。
#[test]
fn theme_shadow_precedes_surfaces_and_stays_outside_tile()
{
    let root = std::env::temp_dir().join(format!("desktop-tools-theme-shadow-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default()));
    let folder = root.join("主题-投影");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("manifest.ini"), "[plugin]\nid = plugin.test-shadow\nname = 主题-投影\nversion = 1.0.0\nrole = theme\n").unwrap();
    std::fs::write(folder.join("theme.json"), r##"{ "appearance": {}, "ui": { "decoration.shadow.color": "#00000066", "decoration.shadow.blur": 26, "official.card.shadow.offsetY": 10 } }"##).unwrap();
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
        "components": [
            { "instanceId": "upper", "componentId": "official.local-clock", "monitorId": "A", "bounds": { "left": 40, "top": 40, "width": 200, "height": 120 }, "stateVersion": 1, "state": {} },
            { "instanceId": "lower", "componentId": "official.local-clock", "monitorId": "A", "bounds": { "left": 40, "top": 170, "width": 200, "height": 120 }, "stateVersion": 1, "state": {} }
        ]
    }))
    .unwrap();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let p = ApplicationPreferences { theme_plugin_id: Some("plugin.test-shadow".into()), plugin_directory: root.to_string_lossy().to_string(), ..Default::default() };
    let list = draw_snapshot(&scene, &p, "A", g);
    let commands = list.commands();
    let tiles: Vec<Rect> = scene_hits(&scene, &p, "A", g, None, None, &UiParams::load(&p)).iter().filter(|entry| entry.id == "upper" || entry.id == "lower").map(|entry| entry.rect).collect();
    assert!(list.is_balanced(), "投影的裁剪层成对闭合");
    assert_eq!(tiles.len(), 2, "两块格子都应有命中矩形");
    // 表面（外壳填充/描边）之前只能是投影：裁剪带、切片、成对出栈。
    let first_surface = commands.iter().position(|command| matches!(command, DrawCommand::FillRoundRect { .. } | DrawCommand::FillLinearGradient { .. } | DrawCommand::FillPolygon { .. } | DrawCommand::FillPolygonGradient { .. } | DrawCommand::StrokeRoundRect { .. } | DrawCommand::StrokePolygon { .. })).expect("场景里应有外壳表面");
    assert!(commands[..first_surface].iter().all(|command| matches!(command, DrawCommand::PushClip { .. } | DrawCommand::PopClip | DrawCommand::ImageSlice { .. } | DrawCommand::Image { .. })), "投影前缀里没有别的东西");
    // 逐条裁剪带检查：每段裁剪带都在所有格子矩形之外；切片落在带里、互不重叠（不会把 alpha 叠浓）、不压进格子。
    let overlap = |a: Rect, b: Rect| a.x < b.right() - 0.01 && a.right() > b.x + 0.01 && a.y < b.bottom() - 0.01 && a.bottom() > b.y + 0.01;
    let mut index = 0;
    let mut clips = Vec::new();
    let mut shadow_image: Option<usize> = None;
    let mut slices = 0usize;
    while index < first_surface
    {
        let clip = match &commands[index]
        {
            DrawCommand::PushClip { rect } => *rect,
            other => panic!("投影前缀应当以裁剪带开头：{other:?}"),
        };
        assert!(tiles.iter().all(|tile| !overlap(clip, *tile)), "裁剪带不得进入任何格子的标题带或圆角缺口：{clip:?} vs {tiles:?}");
        let mut pieces = Vec::new();
        index += 1;
        while index < first_surface
        {
            match &commands[index]
            {
                DrawCommand::PopClip => break,
                DrawCommand::PushClip { .. } => panic!("投影裁剪层不得嵌套"),
                DrawCommand::ImageSlice { rect, image, source } =>
                {
                    assert!(rect.x >= clip.x - 0.01 && rect.y >= clip.y - 0.01 && rect.right() <= clip.right() + 0.01 && rect.bottom() <= clip.bottom() + 0.01, "切片越出裁剪带：{rect:?} vs {clip:?}");
                    assert!(tiles.iter().all(|tile| !overlap(*rect, *tile)), "投影切片不得压进格子矩形：{rect:?} vs {tiles:?}");
                    assert_eq!(*shadow_image.get_or_insert(image.identity()), image.identity(), "整帧共用同一张位图，每帧只生成一次");
                    assert!(source.x >= 0. && source.y >= 0. && source.right() <= image.width() as f32 + 0.01 && source.bottom() <= image.height() as f32 + 0.01, "源矩形不越出位图：{source:?}");
                    pieces.push(*rect);
                    slices += 1;
                }
                DrawCommand::Image { .. } =>
                {} // 小格子配大模糊时退化为整张位图，仍由外层裁剪带限制。
                other => panic!("投影前缀里出现了非切片指令：{other:?}"),
            }
            index += 1;
        }
        index += 1; // 跳过 PopClip。
        for (offset, piece) in pieces.iter().enumerate()
        {
            for other in &pieces[offset + 1..]
            {
                assert!(!overlap(*piece, *other), "同一裁剪带内的切片不得重叠（会把投影叠浓）：{piece:?} vs {other:?}");
            }
        }
        clips.push(clip);
    }
    assert_eq!(clips.len(), commands[..first_surface].iter().filter(|command| matches!(command, DrawCommand::PushClip { .. })).count(), "每条裁剪带都成对闭合");
    assert!(slices >= 24, "两块格子各自的九宫格切片都应画出：{slices}");
    assert!(clips.len() > 8, "间隙小于投影外扩时，裁剪带必须被邻居矩形切分：{} 段", clips.len());
    // 用例有效性：两块格子的矩形确实落在对方的投影外扩范围内（否则上面的裁切断言是空的）。
    let upper = *tiles.iter().find(|tile| tile.y < 100.).expect("上方格子");
    let lower = *tiles.iter().find(|tile| tile.y > 100.).expect("下方格子");
    assert!(lower.y - upper.bottom() < 20.4, "下方格子顶部落在上方格子的投影带里");
    std::fs::remove_dir_all(&root).unwrap();
}

/// 用户反馈「阴影半径/模糊太大」：σ 与位图外扩是主题 blur 的 40%，叠满 alpha 与垂直偏移保持主题值。
#[test]
fn theme_shadow_radius_is_forty_percent_of_theme_blur()
{
    let spec = super::shell::ShadowSpec::new(8., 26.);
    assert!((spec.sigma - 26. * 0.4 * 0.5).abs() < 0.01, "σ = 主题 blur × 40% ÷ 2：{}", spec.sigma);
    assert!((spec.pad - 2. * spec.sigma).abs() < 0.01, "位图外扩 = 2σ：{}", spec.pad);
    // 叠满 alpha 仍取主题色；偏移由 shadow_commands 原样落位，不随缩放变化。
    let image = super::shell::shadow_bitmap(spec, Color(0x00000066));
    let side = image.width();
    assert!((i32::from(image.pixels()[((side / 2 * side + side / 2) * 4 + 3) as usize]) - 102).abs() <= 1, "中心不透明度仍是主题 alpha 0.4");
    let moved = super::shell::shadow_commands(Rect::new(0., 0., 100., 80.), 8., Color(0x00000066), 26., 10., &[]);
    let top = moved
        .commands()
        .iter()
        .find_map(|command| match command
        {
            DrawCommand::PushClip { rect } => Some(*rect),
            _ => None,
        })
        .expect("投影有裁剪带");
    assert!((top.y - (-spec.pad - 10.)).abs() < 0.01, "裁剪带按原偏移 10 落位：{top:?}");
}

/// 真机反馈的两处像素问题：圆角/切角外必须是透明壁纸（纹理与邻居投影都不许铺成矩形底），
/// 下方格子的标题带不能被上方投影压暗（半透明表面会透出底下的投影）。
#[test]
fn theme_shadow_and_texture_keep_corners_and_title_band_clean()
{
    let _apartment = crate::native_ui::render::host::ComApartment::enter().expect("需要 COM 线程");
    let root = std::env::temp_dir().join(format!("desktop-tools-theme-corners-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default()));
    let folder = root.join("主题-角");
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("manifest.ini"), "[plugin]\nid = plugin.test-corners\nname = 主题-角\nversion = 1.0.0\nrole = theme\n").unwrap();
    std::fs::write(folder.join("theme.json"), r##"{ "appearance": { "cornerRadius": 8 }, "ui": { "fence.color.surface": { "dark": "#20262894" }, "fence.color.border": { "dark": "#d2e0e361" }, "fence.color.text": { "dark": "#e8eff0ff" }, "decoration.shadow.color": "#00000066", "decoration.shadow.blur": 26, "official.card.shadow.offsetY": 10, "decoration.bevel.style": "bevel", "decoration.bevel.size": 8, "decoration.texture.kind": "scanlines", "decoration.texture.color": "#000000", "decoration.texture.opacity": 20, "decoration.texture.spacing": 3 } }"##).unwrap();
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
        "components": [
            { "instanceId": "upper", "componentId": "official.local-clock", "monitorId": "A", "bounds": { "left": 40, "top": 40, "width": 200, "height": 120 }, "stateVersion": 1, "state": {} },
            { "instanceId": "lower", "componentId": "official.local-clock", "monitorId": "A", "bounds": { "left": 40, "top": 170, "width": 200, "height": 120 }, "stateVersion": 1, "state": {} }
        ]
    }))
    .unwrap();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 400, 400), DpiScale::new(96));
    let p = ApplicationPreferences { theme_plugin_id: Some("plugin.test-corners".into()), plugin_directory: root.to_string_lossy().to_string(), corner_radius: 8, ..Default::default() };
    let list = draw_snapshot(&scene, &p, "A", g);
    let (width, _, pixels) = crate::native_ui::render::geometry_dump::ui_fixture::fixture_raster::render_rgba(&list, g.dpi, 400., 400., true).unwrap();
    let alpha = |x: u32, y: u32| pixels[((y * width + x) * 4 + 3) as usize];
    // 圆角/切角外侧：四角各取几个像素，纹理线和邻居投影都不许出现。
    let mut corner_samples = Vec::new();
    for (x0, y0, x1, y1) in [(40u32, 40u32, 240u32, 160u32), (40, 170, 240, 290)]
    {
        // 半径 8 的圆角比旧的 45° 切角更靠近格子角点：只取圆角弧线外（含抗锯齿余量）的四角 2×2 像素。
        for (x, y) in [(x0, y0), (x0 + 1, y0), (x0, y0 + 1), (x0 + 1, y0 + 1), (x1 - 2, y0), (x1 - 1, y0), (x1 - 2, y0 + 1), (x1 - 1, y0 + 1), (x0, y1 - 2), (x0 + 1, y1 - 2), (x0, y1 - 1), (x0 + 1, y1 - 1), (x1 - 2, y1 - 2), (x1 - 1, y1 - 2), (x1 - 2, y1 - 1), (x1 - 1, y1 - 1)]
        {
            corner_samples.push((x, y, alpha(x, y)));
        }
    }
    for (x, y, value) in corner_samples
    {
        // 允许 ≤8/255 的形状抗锯齿与折线描边斜接余量；纹理矩形底与灰色底会明显高于它。
        assert!(value <= 8, "圆角外必须是透明壁纸：({x},{y}) = {value}");
    }
    // 下方格子的标题带（y=172）与干净表面（y=199）同色：上方投影不再从半透明表面下透出。
    assert_eq!(alpha(140, 172), alpha(140, 199), "下方标题带被投影压暗");
    assert!(alpha(140, 199) > 100, "格子表面应正常画出");
    assert!(alpha(35, 100) > 0 && alpha(100, 165) > 0, "壁纸区域的投影仍在");
    std::fs::remove_dir_all(&root).unwrap();
}

/// 悬浮标题覆盖带按外壳圆角轮廓裁剪：圆角外不铺矩形底色。
#[test]
fn theme_hover_title_band_follows_shell_corners()
{
    let _apartment = crate::native_ui::render::host::ComApartment::enter().expect("需要 COM 线程");
    let band = super::shell::header_band(Rect::new(40., 40., 200., 120.), HEADER, 8., Color(0x202628ff));
    let (width, _, pixels) = crate::native_ui::render::geometry_dump::ui_fixture::fixture_raster::render_rgba(&band, DpiScale::new(96), 400., 400., true).unwrap();
    let alpha = |x: u32, y: u32| pixels[((y * width + x) * 4 + 3) as usize];
    // 标题带从 r+2 起：右上圆角外不许铺矩形底色（旧实现 radius 0 会整块铺满）。
    // 左上角半径 8 的圆弧已覆盖 (42,42) 像素的大部，不再作为「圆角外」样本；用右侧两行验证圆角裁剪。
    for (x, y) in [(238u32, 42u32), (238, 43)]
    {
        assert!(alpha(x, y) <= 8, "标题带圆角外不铺底色：({x},{y}) = {}", alpha(x, y));
    }
    assert_eq!(alpha(43, 43), 255, "圆角内的标题带应铺满");
    assert_eq!(alpha(140, 50), 255, "标题带内部铺满");
}

/// 回归：桌面项目没有标题轨道，命中图不能补默认标题带。
///
/// 补 28 DIP 标题带会让图标上半截命中 `Header`，`Selection::click` 清空选择，Del 也就删不了；
/// 组件/围栏的 `header=0`（悬浮标题）仍保留默认标题带，两类判定互不牵连。
#[test]
fn desktop_item_top_hits_content_and_selects_while_tiles_keep_the_default_header_band()
{
    use crate::native_ui::render::input::{HitRegion, HitScene, Selection, TargetKind};
    let p = ApplicationPreferences::default();
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
    let item = "C:\\Users\\TIAmo\\Desktop\\临时文件.txt";
    let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "fences": [], "components": [], "unclassifiedItems": [
            { "stableReference": item, "monitorId": "A", "position": { "left": 40.0, "top": 40.0 }, "zIndex": 0 }
        ]
    }))
    .unwrap();
    let hits = HitScene::new(scene_hits(&scene, &p, "A", g, None, None, &UiParams::load(&p)), None);
    let entry = hits.entries().into_iter().find(|entry| entry.kind == TargetKind::Item).expect("应命中桌面项目");
    assert_eq!(entry.header, 0., "桌面项目没有标题轨道");
    // 图标上半截（矩形顶部 4 DIP）：修复前会落进补出来的 28 DIP 标题带。
    let top = hits.hit(entry.rect.x + entry.rect.width / 2., entry.rect.y + 4.).expect("图标上沿应可命中");
    assert_eq!(top.kind, TargetKind::Item);
    assert_eq!(top.region, HitRegion::Content, "矩形顶部必须算项目本体，不能是 Header");
    let mut selection = Selection::default();
    assert!(selection.click(&hits, Some(&top), false, false), "点击项目应进入选择集合");
    assert_eq!(selection.ids(), [item.to_string()].as_slice(), "选择集合就是该项目，Del 才能删除");

    // 悬浮标题的围栏 header=0 时仍补默认标题带：标题带内的点仍是 Header。
    let tile: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "unclassifiedItems": [], "components": [],
        "tileAppearances": { "fence:f": { "title": null, "titleMode": "hover", "buttonMode": "hover", "collapsed": false, "autoExpand": false } },
        "fences": [{ "id": "f", "title": "资料", "monitorId": "A", "bounds": { "left": 40.0, "top": 40.0, "width": 300.0, "height": 200.0 }, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 200.0, "zIndex": 1 }]
    }))
    .unwrap();
    let tile_hits = HitScene::new(scene_hits(&tile, &p, "A", g, None, None, &UiParams::load(&p)), None);
    let fence = tile_hits.entries().into_iter().find(|entry| entry.id == "f").expect("应命中围栏");
    assert_eq!(fence.header, HEADER, "悬浮标题围栏仍补默认标题带");
    let band = tile_hits.hit(fence.rect.x + fence.rect.width / 2., fence.rect.y + 4.).expect("标题带应可命中");
    assert_eq!(band.region, HitRegion::Header, "组件/围栏顶部仍是标题动作，不是内容");
}

/// 围栏标题角色：标准字号 12–18 取 `round_tenth(标准 + Δ)`，默认 Δ0；显式差值相对当前标准固定，
/// `fence.title.fontOffset` 优先、缺失回退 `official.title.fontOffset`，只取代默认值不叠加。
#[test]
fn fence_title_role_follows_standard_size_and_scoped_offset()
{
    let mut p = ApplicationPreferences::default();
    let empty = UiParams::baseline();
    for standard in [12u8, 13, 14, 18]
    {
        p.font_size = standard;
        let face = FenceTitleFace::resolve(&p, &empty);
        assert_eq!(face.size, f32::from(standard), "围栏标题默认 Δ0 跟随标准字号：{standard}");
        if standard == 13
        {
            assert_eq!((face.line, face.track), (19., 28.), "13 基线行盒 19、轨道 28 保持不变");
        }
        assert!(face.track >= 28., "轨道不低于 28");
        assert!((face.track - (face.line + 9.).max(28.)).abs() < 0.001, "轨道 = max(28, 行盒 + 基线内距 9)：{face:?}");
    }
    // 显式差值 D=4：标准 14→18、18→22（夹在角色旧范围 6..32 内）、12→16；不是倍率、不与默认 Δ 叠加。
    for (standard, expected) in [(14u8, 18.), (18, 22.), (12, 16.)]
    {
        p.font_size = standard;
        let role_override = ui_params_with(&[("fence.title.fontOffset", 4.)]);
        assert_eq!(FenceTitleFace::resolve(&p, &role_override).size, expected, "标准 {standard} + D4");
        let global_override = ui_params_with(&[("official.title.fontOffset", 4.)]);
        assert_eq!(FenceTitleFace::resolve(&p, &global_override).size, expected, "缺失围栏键时回退 official.title.fontOffset");
    }
    // 围栏键优先于全局；显式差值只取代默认 Δ，不额外加 0。
    p.font_size = 14;
    let scoped = ui_params_with(&[("official.title.fontOffset", 4.), ("fence.title.fontOffset", 2.)]);
    assert_eq!(FenceTitleFace::resolve(&p, &scoped).size, 16., "围栏显式键覆盖全局键");
    // 越界/非有限回退角色默认，不夹紧成另一个字号。
    p.font_size = 14;
    let invalid = ui_params_with(&[("fence.title.fontOffset", 99.)]);
    assert_eq!(FenceTitleFace::resolve(&p, &invalid).size, 14., "越界差值的命中记录回退，不改布局");
    // 标准 18 默认与 D4 都让轨道随行盒变高，标题不裁切。
    p.font_size = 18;
    let large = FenceTitleFace::resolve(&p, &empty);
    assert!(large.line > 19. && large.track > 28., "放大后行盒与轨道真实增大：{large:?}");
    let explicit = FenceTitleFace::resolve(&p, &ui_params_with(&[("fence.title.fontOffset", 4.)]));
    assert!(explicit.track > face18_track(&p, &empty), "显式差值再放大时轨道继续增高");
}

/// 标准 18 的围栏标题角色轨道基准（避免在断言里重复解析）。
fn face18_track(p: &ApplicationPreferences, params: &UiParams) -> f32
{
    let mut p = p.clone();
    p.font_size = 18;
    FenceTitleFace::resolve(&p, params).track
}

/// 围栏标题变大：外壳轨道/收起高度/手势下限/标题盒/按钮纵向居中/成员视口与命中全部同源跟随；
/// 平铺格子仍为用户固定尺寸，不按字号撑大；标准 12 变小轨道不低于 28，文本行盒真实变小并保持居中。
#[test]
fn fence_title_track_reflows_shell_draw_hits_and_gesture_minimum_together()
{
    use crate::native_ui::render::input::{HitRegion, HitScene, TargetKind};
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 1920, 1080), DpiScale::new(96));
    let params = UiParams::baseline();
    let near = |a: f32, b: f32, what: &str| assert!((a - b).abs() < 0.02, "{what}：{a} vs {b}");
    let mut p = ApplicationPreferences::default();
    for (standard, offset) in [(12u8, None), (13, None), (18, None), (14, Some(4f32)), (18, Some(4.))]
    {
        p.font_size = standard;
        let params_scoped = offset.map_or_else(UiParams::baseline, |value| ui_params_with(&[("fence.title.fontOffset", value)]));
        let face = FenceTitleFace::resolve(&p, &params_scoped);
        let mut scene = header_scene("fence", "fixed", "fixed");
        scene.fences[0].bounds = WorkspaceRect { left: 0., top: 0., width: 480., height: 360. };
        scene.fences[0].members = vec!["a".into(), "b".into()];
        let blocks = scene_blocks(&scene, &p, "A", g, None, None, None, None, None, &params_scoped);
        let block = blocks.iter().find(|block| block.id == "f1").expect("围栏块");
        assert_eq!(block.header, face.track, "标准 {standard} 差值 {offset:?}：块标题轨道取角色快照");
        assert_eq!((block.rect.width, block.rect.height), (480., 360.), "外壳持久边界不被字号改变");
        // 绘制标题：字号、实测行盒、垂直居中在轨道内，底边不越过轨道底。
        let (title_rect, title_size) = block
            .list
            .commands()
            .iter()
            .find_map(|command| match command
            {
                DrawCommand::Text { rect, text, size, .. } if text == "围栏" => Some((*rect, *size)),
                _ => None,
            })
            .expect("围栏标题应绘制");
        assert_eq!(title_size, face.size, "标题字号走角色最终字号");
        near(title_rect.height, face.line, "标题行盒取实测值");
        near(title_rect.y, block.rect.y + 2. + (face.track - face.line).max(0.) / 2., "文本在轨道内垂直居中");
        assert!(title_rect.bottom() <= block.rect.y + 2. + face.track + 0.01, "标题不被轨道裁切");
        assert!(title_rect.x >= block.rect.x + 6., "左内边距 4 + 边框 2");
        // 工具列按钮固定 24×24、纵向随轨道居中、x 贴右；命中几何与显示盒同源。
        let buttons = fence_header_buttons(block.rect, face.track);
        for (index, key) in ["frame.header.collapse", "frame.header.sort", "frame.header.layout"].into_iter().enumerate()
        {
            let drawn = block.list.boxes().iter().find(|(tag, _, _)| *tag == key).map(|(_, rect, _)| *rect).expect("绘制按钮盒");
            assert_eq!(drawn, buttons[index], "按钮 {key} 命中与绘制同源");
            assert_eq!((drawn.width, drawn.height), (24., 24.), "按钮尺寸固定 24×24");
            near(drawn.y, block.rect.y + 2. + (face.track - 24.).max(0.) / 2., "按钮垂直居中");
            assert_eq!(fence_header_button_at(block.rect, block.header, (drawn.x + 12., drawn.y + 12.)), Some(index), "按钮中心命中同一枚");
        }
        // 内容视口与成员格子：平铺格子仍是固定 68×90，只有起点随轨道下移。
        let clip = block.content_clip.expect("展开围栏应有内容视口");
        near(clip.y, block.rect.y + 2. + face.track, "内容视口在轨道下方内缩 2");
        let grid = fence_grid(&p, clip.width, FenceLayoutMode::Tile, scene.fences[0].members.len());
        assert_eq!((grid.width, grid.height), (f32::from(p.fence_grid.width), f32::from(p.fence_grid.height)), "平铺格子不随字号增高");
        let member = block.members.iter().find(|(id, _)| id == "a").map(|(_, rect)| *rect).expect("成员 a");
        assert_eq!((member.width, member.height), (grid.width, grid.height));
        near(member.y, clip.y + 8., "成员从内容视口内距 8 起");
        // 命中条目携带同一个标题轨道，成员命中仍是整个格子。
        let hits = HitScene::new(scene_hits(&scene, &p, "A", g, None, None, &params_scoped), None);
        let entry = hits.entries().into_iter().find(|entry| entry.id == "f1").expect("围栏命中条目");
        assert_eq!(entry.header, face.track, "命中标题带与块轨道同源");
        assert_eq!(entry.rect, block.rect);
        let hit_member = entry.members.iter().find(|(id, _)| id == "a").map(|(_, rect)| *rect).expect("成员命中");
        assert!((hit_member.x - member.x).abs() < 0.02 && (hit_member.y - member.y).abs() < 0.02 && (hit_member.width - member.width).abs() < 0.02 && (hit_member.height - member.height).abs() < 0.02, "成员命中仍是格子矩形（视口裁剪只差浮点误差）：{hit_member:?} vs {member:?}");
        let top = hits.hit(member.x + member.width / 2., block.rect.y + face.track - 1.).expect("标题带命中");
        assert_eq!(top.region, HitRegion::Header, "派生轨道下沿仍是 Header");
        let below = hits.hit(member.x + member.width / 2., member.y + member.height / 2.).expect("成员命中");
        assert_eq!(below.kind, TargetKind::Fence);
        // 手势下限与外壳同源：110 内容 + 4 外壳 + 当前轨道；hover 标题不占下限轨道。
        let fixed = TileAppearance { title: None, title_mode: TileTitleMode::Fixed, button_mode: crate::contracts::TileButtonMode::Fixed, collapsed: false, auto_expand: false };
        let (width, height) = fence_minimum(Some(&fixed), &p, &params_scoped);
        assert_eq!(width, f64::from(p.fence_grid.width) + 20., "宽度 68 + 16 内距 + 4 外壳");
        assert_eq!(height, (110. + 4. + f64::from(face.track)).ceil(), "手势下限高度 = 110 + 4 + 角色轨道");
    }
    // 收起态高度与轨道同源：13 基线 32；标准 18 收起后仍多出同一轨道差。
    p.font_size = 13;
    let mut collapsed = header_scene("fence", "fixed", "fixed");
    collapsed.fences[0].collapsed = true;
    collapsed.tile_appearances.clear(); // 无外观覆盖时读围栏自身的 collapsed 字段（固定标题、收起态）。
    let small = scene_blocks(&collapsed, &p, "A", g, None, None, None, None, None, &params)[0].clone();
    assert_eq!((small.rect.height, small.header), (32., 28.), "13 基线收起高度 32、轨道 28");
    p.font_size = 18;
    let face18 = FenceTitleFace::resolve(&p, &params);
    let tall = scene_blocks(&collapsed, &p, "A", g, None, None, None, None, None, &params)[0].clone();
    assert_eq!((tall.rect.height, tall.header), (face18.closed_height(), face18.track), "收起高度 = 轨道 + 4 外壳");
    assert!(tall.rect.height > 32., "标准 18 收起高度随轨道增高");
}

/// 悬浮标题围栏：布局轨道仍为 0（内容与下限 114 不占轨道），但顶部命中带与覆盖标题取当前角色轨道；
/// 标题变大后仍由同一份 `fence_title_rect` 定位重命名编辑窗。
#[test]
fn hover_fence_uses_role_track_for_hit_band_and_rename_box()
{
    use crate::native_ui::render::input::{HitRegion, HitScene};
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 1920, 1080), DpiScale::new(96));
    let mut p = ApplicationPreferences { font_size: 18, ..Default::default() };
    let params = UiParams::baseline();
    let scene = header_scene("fence", "hover", "hover");
    let face = FenceTitleFace::resolve(&p, &params);
    assert!(face.track > 28.);
    let hits = scene_hits(&scene, &p, "A", g, None, None, &params);
    let entry = hits.iter().find(|entry| entry.id == "f1").expect("围栏命中");
    assert_eq!(entry.header, face.track, "悬浮围栏命中标题带取角色轨道");
    let hit = HitScene::new(hits, None);
    let header = hit.hit(10., face.track - 1.).expect("顶部应命中");
    assert_eq!(header.region, HitRegion::Header, "角色轨道内是标题带");
    let content = hit.hit(10., face.track + 1.).expect("轨道下是内容");
    assert_ne!(content.region, HitRegion::Header, "超过角色轨道不再算标题");
    let fixed = TileAppearance { title: None, title_mode: TileTitleMode::Hover, button_mode: crate::contracts::TileButtonMode::Hover, collapsed: false, auto_expand: false };
    assert_eq!(fence_minimum(Some(&fixed), &p, &params).1, 114., "悬浮标题不占手势下限轨道");
    // 未呈现覆盖层时也能给出标题盒供重命名定位；与固定态同一角色行盒与列宽。
    let title = fence_title_rect(&scene, &p, g, "f1", &params).expect("悬浮标题盒");
    assert!((title.height - face.line).abs() < 0.01, "标题盒高取角色行盒");
    assert!((title.right() - (fence_commands_rect(Rect::new(0., 0., 300., 200.), face.track).x - 2.)).abs() < 0.01);
    // 标准 12 变小：轨道仍 28，但行盒真实变小且在轨道内居中（不裁切）。
    p.font_size = 12;
    let small = FenceTitleFace::resolve(&p, &params);
    assert!(small.line < 19. && small.track == 28.);
    let small_box = fence_title_rect(&scene, &p, g, "f1", &params).expect("小字号标题盒");
    assert!(small_box.height < 19. && small_box.y > 2. + 4., "小字号行盒变小、在 28 轨道中垂直居中");
    assert!((small_box.y - (2. + (28. - small.line) / 2.)).abs() < 0.01);
}

/// 成员名/未归类项名称角色：标准 13→12、18→17；固定 68×90 平铺格子内可用 2 行→标准 18 只能容 1 整行；
/// 列表 46 行高固定内标准 18 仍容 2 行；名称盒变短不撑大格子，命中仍是格子矩形。
#[test]
fn member_and_item_names_use_role_size_measured_line_and_clamp_to_fixed_cells()
{
    use crate::native_ui::render::input::{HitRegion, HitScene, TargetKind};
    let p13 = ApplicationPreferences::default();
    let p18 = ApplicationPreferences { font_size: 18, ..p13.clone() };
    let member13 = ItemNameFace::resolve(&p13, Role::FenceMemberName);
    let item13 = ItemNameFace::resolve(&p13, Role::DesktopItemName);
    let member18 = ItemNameFace::resolve(&p18, Role::FenceMemberName);
    let item18 = ItemNameFace::resolve(&p18, Role::DesktopItemName);
    assert_eq!((member13.size, item13.size), (12., 12.), "基线成员名/未归类项 12px");
    assert_eq!((member18.size, item18.size), (17., 17.), "标准 18 → 标准−1 = 17px");
    assert_eq!(member13.line, 14.5, "基线行盒校准 14.5，两整行恰好是旧名称区 29 DIP");
    assert!(member18.line > 19.5 && member18.line < 21.5, "行盒按实测比例随字号伸缩（17px 约 20.4，允许字体度量整像素差异）：{}", member18.line);
    assert!(member18.line > member13.line);
    // 平铺 68×90：图标 48 底 107 + 间距 4 → 名称区 111..140 可用 29；13 基线下 2×14.5=29 容两整行；18 只容 1 行。
    let tile = Rect::new(100., 50., 68., 90.);
    let (name13, lines13) = item_name_layout(tile, false, &member13);
    let (name18, lines18) = item_name_layout(tile, false, &member18);
    assert_eq!((lines13, lines18), (2, 1), "平铺最多两行，剩余高度容不下的整行省略");
    assert_eq!(name13.width, name18.width, "名称宽度仍为格子宽 − 8，与字号无关");
    assert_eq!(name13.width, 60.);
    assert!(name13.bottom() <= tile.bottom() + 0.01 && name18.bottom() <= tile.bottom() + 0.01, "名称盒不越出格子");
    assert_eq!(name13.height, 29., "13 基线名称盒高度与原绘制矩形 29 DIP 逐值一致");
    assert!((name18.height - member18.line).abs() < 0.01, "单行高为实测行盒，不拉满剩余高度");
    assert_eq!((name18.x, name18.y), (name13.x, name13.y), "起点不随字号改变");
    // 列表 46 行高固定：可用高度 46；13/18 均可容两整行，名称盒不撑高行。
    let row = Rect::new(0., 10., 200., 46.);
    let row13 = item_name_layout(row, true, &member13);
    let row18 = item_name_layout(row, true, &member18);
    assert_eq!((row13.1, row18.1), (2, 2), "列表 46 行高内最多两整行");
    assert_eq!((row13.0.x, row18.0.x), (48., 48.), "图标右 8 DIP 起点固定");
    assert_eq!((row13.0.width, row18.0.width), (152., 152.), "列表名称占右侧余宽");
    assert_eq!(row13.0.height, 29.);
    assert!((row18.0.height - 2. * member18.line).abs() < 0.01 && row18.0.bottom() <= row.bottom() + 0.01);
    // 装配：标准 18 的未归类桌面项外盒仍是桌面格子 68×90（不增高），名称 17px、1 行；命中矩形是格子不是文字盒。
    let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 1280, 720), DpiScale::new(96));
    let item = "C:\\Users\\TIAmo\\Desktop\\长名称项目.txt";
    let mut scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
        "schemaVersion": 1, "revision": 1, "fences": [], "components": [], "unclassifiedItems": [
            { "stableReference": item, "monitorId": "A", "position": { "left": 40., "top": 40. }, "zIndex": 0 }
        ]
    }))
    .unwrap();
    scene.unclassified_items[0].position.left = 40.;
    scene.unclassified_items[0].position.top = 40.;
    let blocks = scene_blocks(&scene, &p18, "A", g, None, None, None, None, None, &UiParams::baseline());
    let item_block = blocks.iter().find(|block| block.layout.kind == TargetKind::Item).expect("未归类项块");
    assert_eq!((item_block.rect.x, item_block.rect.y, item_block.rect.width, item_block.rect.height), (40., 40., 68., 90.), "未归类项盒保持用户固定格子尺寸（不增高）");
    let (name_rect, name_size, name_lines) = item_block
        .list
        .commands()
        .iter()
        .filter_map(|command| match command
        {
            DrawCommand::Text { rect, size, max_lines, .. } => Some((*rect, *size, *max_lines)),
            _ => None,
        })
        .last()
        .expect("名称文本");
    assert_eq!((name_size, name_lines), (17., 1), "未归类项名称 17px，平铺可用 1 整行");
    assert!(name_rect.bottom() <= item_block.rect.bottom() + 0.01 && name_rect.width == 60.);
    let hits = scene_hits(&scene, &p18, "A", g, None, None, &UiParams::baseline());
    let item_hit = hits.iter().find(|entry| entry.kind == TargetKind::Item).expect("未归类项命中");
    assert_eq!(item_hit.rect, item_block.rect, "命中仍是格子矩形，不是文字盒");
    let selected = HitScene::new(hits, None).hit(name_rect.x + name_rect.width / 2., name_rect.y + name_rect.height - 1.).expect("名称区仍命中项目");
    assert_eq!((selected.kind, selected.region), (TargetKind::Item, HitRegion::Content), "名称区落在项目内容而非标题");
    // 装配：标准 18 的围栏平铺/列表成员由行缓存按同一名称角色绘制；命中仍是固定格子/46 行高。
    let mut fence_scene = header_scene("fence", "fixed", "fixed");
    fence_scene.fences[0].bounds = WorkspaceRect { left: 0., top: 0., width: 320., height: 290. };
    fence_scene.fences[0].layout_mode = FenceLayoutMode::List;
    fence_scene.fences[0].members = vec!["a".into(), "b".into(), "c".into(), "d".into()];
    let blocks = scene_blocks(&fence_scene, &p18, "A", g, None, None, None, None, None, &UiParams::baseline());
    let fence_block = blocks.iter().find(|block| block.id == "f1").expect("围栏块");
    let grid = fence_grid(&p18, fence_block.content_clip.unwrap().width, FenceLayoutMode::List, 4);
    assert_eq!(grid.height, 46., "列表行高固定 46，不随字号增高");
    let row_a = fence_block.members.iter().find(|(id, _)| id == "a").map(|(_, rect)| *rect).unwrap();
    assert_eq!(row_a.height, 46.);
    let (name18_list, lines18_list) = item_name_layout(row_a, true, &member18);
    assert_eq!(lines18_list, 2, "列表行仍容两行");
    assert!(name18_list.height < row_a.height && name18_list.bottom() <= row_a.bottom() + 0.01, "名称盒不越过 46 行");
    let texts: Vec<_> = fence_block
        .list
        .commands()
        .iter()
        .filter_map(|command| match command
        {
            DrawCommand::Text { text, size, max_lines, .. } if text == "a" => Some((*size, *max_lines)),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec![(17., 2)], "围栏列表成员名称 17px、最多两行");
    let hits = scene_hits(&fence_scene, &p18, "A", g, None, None, &UiParams::baseline());
    let fence_hit = hits.iter().find(|entry| entry.id == "f1").expect("围栏命中");
    assert_eq!(fence_hit.members.iter().find(|(id, _)| id == "a").map(|(_, rect)| *rect), Some(row_a), "围栏命中仍是固定列表格子矩形");
}

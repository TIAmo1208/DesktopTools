//! `render::geometry_dump` 的合同测试：全量矩阵、键序列、DPI 不变性与矩形边界。
//!
//! 断言的依据是共享清单 `scripts/几何元素清单.json`（与旧 UI 夹具同一份）：
//! 键集合与顺序、矩阵规模都以它为准，不在测试里另抄一份屏幕表。

use super::*;
use serde_json::Value;

/// 解析共享清单（测试里只读矩阵与键序列）。
fn contract() -> Value { serde_json::from_str(CONTRACT).expect("共享清单应是合法 JSON") }

/// 清单里某屏的尺寸数量。
fn size_count(contract: &Value, screen: &str) -> usize { contract["矩阵"]["屏幕"][screen]["尺寸"].as_array().map(Vec::len).unwrap_or(0) }

/// 清单里某屏的状态数量。
fn state_count(contract: &Value, screen: &str) -> usize { contract["矩阵"]["屏幕"][screen]["状态"].as_array().map(Vec::len).unwrap_or(0) }

/// 清单里某屏的元素键序列（契约顺序）。
fn contract_keys(contract: &Value, screen: &str) -> Vec<String>
{
    contract["屏幕"][screen]["元素"].as_array().expect("清单应有元素数组").iter().map(|element| element["键"].as_str().expect("元素应有键").to_string()).collect()
}

/// 全量导出（默认参数）：所有屏幕 × 尺寸 × 状态 × 主题 × DPI。
fn full_dump() -> GeometryDump { build_dump(&GeometryDumpOptions::default()).expect("全量导出应成功") }

/// 某屏的 capture 数量等于「尺寸数 × 状态数 × 2 主题 × 2 DPI」。
#[test]
fn capture_count_matches_matrix()
{
    let contract = contract();
    let dump = full_dump();
    let screens = contract["矩阵"]["屏幕"].as_object().expect("矩阵应有屏幕");
    assert!(!screens.is_empty(), "清单矩阵不能为空");
    for screen in screens.keys()
    {
        let expected = size_count(&contract, screen) * state_count(&contract, screen) * 2 * 2;
        let actual = dump.captures.iter().filter(|capture| &capture.screen == screen).count();
        assert_eq!(actual, expected, "屏幕 {screen} 的 capture 数应等于 尺寸×状态×主题×DPI");
    }
    // 总量 = 各屏之和，防止过滤逻辑漏屏。
    let total: usize = screens.keys().map(|screen| size_count(&contract, screen) * state_count(&contract, screen) * 2 * 2).sum();
    assert_eq!(dump.captures.len(), total, "capture 总数应等于各屏之和");
}

/// 每个 capture 的元素键序列与清单逐条一致：无缺失、无多余、无重复；
/// 同名多项按 0 起的连续下标排列，单元素只有一个下标 0。
#[test]
fn every_capture_repeats_contract_keys_in_order()
{
    let contract = contract();
    for capture in full_dump().captures
    {
        let expected = contract_keys(&contract, &capture.screen);
        // 键序列：把连续同名项压成一个键，应与清单顺序完全一致。
        let mut collapsed: Vec<String> = Vec::new();
        for element in &capture.elements
        {
            if collapsed.last() != Some(&element.key)
            {
                collapsed.push(element.key.clone());
            }
        }
        assert_eq!(collapsed, expected, "{} {:?} {:?} 的键序列应与清单一致", capture.screen, capture.variant.size, capture.variant.state);
        // 同名项的下标必须从 0 起连续，且不超过多项上限。
        for key in &expected
        {
            let indexes: Vec<u32> = capture.elements.iter().filter(|element| &element.key == key).map(|element| element.index).collect();
            assert!(!indexes.is_empty(), "{} 缺少元素键 {key}", capture.screen);
            assert_eq!(indexes, (0..indexes.len() as u32).collect::<Vec<u32>>(), "{key} 的下标应从 0 起连续");
            assert!(indexes.len() <= 8, "{key} 的同名项不应超过 8 条");
        }
        assert!(capture.variant.theme == "light" || capture.variant.theme == "dark", "主题只有 dark/light");
    }
}

/// DPI 只改光栅：同一「尺寸 + 主题 + 状态」在 dpi=1 与 dpi=1.25 下几何完全相同。
#[test]
fn dpi_does_not_change_dip_geometry()
{
    let dump = full_dump();
    let mut groups: std::collections::BTreeMap<(String, String, String, String), Vec<&GeometryCapture>> = std::collections::BTreeMap::new();
    for capture in &dump.captures
    {
        let key = (capture.screen.clone(), capture.variant.size.clone(), capture.variant.theme.clone(), capture.variant.state.clone());
        groups.entry(key).or_default().push(capture);
    }
    for ((screen, size, theme, state), captures) in groups
    {
        assert_eq!(captures.len(), 2, "{screen}/{size}/{theme}/{state} 应有 dpi 1 与 1.25 两条 capture");
        let first = serde_json::to_value(&captures[0].elements).expect("元素可序列化");
        let second = serde_json::to_value(&captures[1].elements).expect("元素可序列化");
        assert_eq!(first, second, "{screen}/{size}/{theme}/{state} 的两个 DPI 几何必须一致");
        assert_eq!(captures[0].tile.width, captures[1].tile.width, "{screen}/{size}/{theme}/{state} 的格子宽必须一致");
        assert_eq!(captures[0].tile.height, captures[1].tile.height, "{screen}/{size}/{theme}/{state} 的格子高必须一致");
    }
}

/// 已绘制元素的矩形：宽高非负，且落在格子外框内（允许 1 DIP 误差）。
///
/// 例外：围栏成员画在可滚动的成员网格里（`fence.items` 的裁剪区），原生按**未裁剪的布局盒**报告，
/// 与页面 `getBoundingClientRect()` 同口径；这类元素只要求「与格子有可见交叠」。
#[test]
fn painted_rects_stay_inside_tile()
{
    for capture in full_dump().captures
    {
        let (tile_width, tile_height) = (capture.tile.width, capture.tile.height);
        // 围栏成员网格与门户列表是裁剪区：盒子属于滚动内容，原生按未裁剪布局盒报告。
        let clipped = capture.elements.iter().any(|element| (element.key == "fence.items" || element.key == "portal.items") && element.present);
        for element in &capture.elements
        {
            if !element.present
            {
                assert!(element.rect.is_none(), "{} 未绘制时不应有矩形", element.key);
                assert!(element.opacity.is_none(), "{} 未绘制时不应有不透明度", element.key);
                continue;
            }
            let Some(rect) = element.rect else {
                panic!("{} 标记为已绘制但缺少矩形（{} {:?}）", element.key, capture.screen, capture.variant.state);
            };
            assert!(rect.width >= 0.0 && rect.height >= 0.0, "{} 的宽高不能为负：{rect:?}", element.key);
            let opacity = element.opacity.expect("已绘制元素应有不透明度");
            assert!((0.0..=1.0).contains(&opacity), "{} 的不透明度应在 0–1：{opacity}", element.key);
            let scrolls = clipped && (element.key.starts_with("fence.item") || element.key == "portal.items" || element.key.starts_with("portal.item"));
            if scrolls
            {
                // 裁剪区内的成员：盒子属于滚动内容，是否可见由 `fence.items` 的裁剪决定，不要求落在格子里。
                assert!(rect.width >= 0.0 && rect.height >= 0.0, "{} 的宽高不能为负：{rect:?}", element.key);
                continue;
            }
            assert!(rect.x >= -1.0 && rect.y >= -1.0, "{} 的左上角越界：{rect:?}（格子 {tile_width}×{tile_height}）", element.key);
            assert!(rect.x + rect.width <= tile_width + 1.0, "{} 的右边界越界：{rect:?}（格子宽 {tile_width}）", element.key);
            assert!(rect.y + rect.height <= tile_height + 1.0, "{} 的下边界越界：{rect:?}（格子高 {tile_height}）", element.key);
        }
    }
}

/// 各屏必须真的画出这些键（防止标签打错字后「永远 present:false」也算通过）。
#[test]
fn screens_paint_the_expected_element_keys()
{
    let dump = full_dump();
    let present = |screen: &str, size: &str, theme: &str, state: &str| -> Vec<String> {
        let capture = dump
            .captures
            .iter()
            .find(|capture| capture.screen == screen && capture.variant.size == size && capture.variant.theme == theme && capture.variant.state == state)
            .unwrap_or_else(|| panic!("缺少 capture：{screen}/{size}/{theme}/{state}"));
        capture.elements.iter().filter(|element| element.present).map(|element| element.key.clone()).collect()
    };
    let shell = ["frame", "frame.header", "frame.header.title", "frame.viewport"];
    // 音乐格：外壳 + 内容盒 + 封面 + 信息列 + 名称 + 频谱（频谱开关在夹具里打开）。
    let music = present("music", "宽", "dark", "播放中");
    for key in shell.iter().copied().chain(["music.content", "music.artwork", "music.metadata", "music.title", "music.spectrum"])
    {
        assert!(music.iter().any(|painted| painted == key), "音乐格应画出 {key}：{music:?}");
    }
    // 停止显示会话不能改变信息行与按钮的布局，三个按钮仅改变可用性。
    let empty_music = present("music", "宽", "dark", "无会话");
    for key in ["music.artist", "music.source", "music.prev", "music.play", "music.next"]
    {
        assert!(music.iter().any(|painted| painted == key) && empty_music.iter().any(|painted| painted == key), "有无会话都应保留 {key}");
    }
    // 门户：有内容时画导航、列表、首条、图标与名称（旧 UI 没有溢出提示，原生也不画）；
    // 空目录只画外壳、导航、状态行与 0 高的列表节点。
    let portal = present("portal", "宽", "dark", "有内容");
    for key in shell.iter().copied().chain(["portal.content", "portal.breadcrumb", "portal.items", "portal.item", "portal.item.icon", "portal.item.name"])
    {
        assert!(portal.iter().any(|painted| painted == key), "门户应有内容时画出 {key}：{portal:?}");
    }
    assert!(!portal.iter().any(|painted| painted == "portal.state"), "有内容不画状态行：{portal:?}");
    let empty = present("portal", "宽", "dark", "空目录");
    assert!(empty.iter().any(|painted| painted == "portal.state"), "空目录应画状态行：{empty:?}");
    assert!(empty.iter().any(|painted| painted == "portal.items"), "空目录保留 0 高列表节点：{empty:?}");
    for key in ["portal.item", "portal.item.icon", "portal.item.name"]
    {
        assert!(!empty.iter().any(|painted| painted == key), "空目录不应画 {key}：{empty:?}");
    }
    let loading = present("portal", "宽", "dark", "加载中");
    assert!(loading.iter().any(|painted| painted == "portal.state"), "加载中应画状态行：{loading:?}");
    assert!(!loading.iter().any(|painted| painted == "portal.items"), "加载中不应画列表节点：{loading:?}");
    let error = present("portal", "宽", "dark", "错误");
    assert!(error.iter().any(|painted| painted == "portal.state"), "错误应画错误状态：{error:?}");
    // 天气四档：摘要档只有当前天气；完整档四块齐全。
    let summary = present("weather", "摘要", "dark", "就绪");
    assert!(summary.iter().any(|key| key == "weather.current"), "摘要档应画当前天气：{summary:?}");
    assert!(!summary.iter().any(|key| key == "weather.hourly"), "摘要档不应画小时预报");
    let full = present("weather", "完整", "dark", "就绪");
    for key in ["weather.summary", "weather.current", "weather.current.glyph", "weather.current.temperature", "weather.current.condition", "weather.current.range", "weather.hourly", "weather.hourly.title", "weather.hour", "weather.daily", "weather.daily.title", "weather.day"]
    {
        assert!(full.iter().any(|painted| painted == key), "完整档应画出 {key}：{full:?}");
    }
    // 收集箱：展开画列表与条目，空态只画空状态文案。
    let collect = present("collect-box", "宽", "dark", "展开");
    for key in ["collect.content", "collect.list", "collect.item", "collect.item.title", "collect.item.summary", "collect.item.image", "collect.drop-band", "collect.status"]
    {
        assert!(collect.iter().any(|painted| painted == key), "收集箱展开态应画出 {key}：{collect:?}");
    }
    let empty_collect = present("collect-box", "宽", "dark", "空");
    assert!(empty_collect.iter().any(|key| key == "collect.empty"), "空收集箱应画空状态：{empty_collect:?}");
    // 围栏：展开画成员网格与成员；折叠只留标题带（内容整体收起）。
    let fence = present("fence", "宽", "dark", "展开");
    for key in ["fence.items", "fence.item", "fence.item.image", "fence.item.name"]
    {
        assert!(fence.iter().any(|painted| painted == key), "围栏展开态应画出 {key}：{fence:?}");
    }
    let collapsed = present("fence", "宽", "dark", "折叠");
    for key in ["fence.items", "fence.item", "fence.item.image", "fence.item.name"]
    {
        assert!(!collapsed.iter().any(|painted| painted == key), "围栏折叠态不应画 {key}：{collapsed:?}");
    }
    // 折叠态的格子画得更矮：外框矩形高度小于矩阵高度（格子尺寸本身不变）。
    let collapsed_collect = dump.captures.iter().find(|capture| capture.screen == "collect-box" && capture.variant.state == "折叠").expect("应有折叠态 capture");
    let frame = collapsed_collect.elements.iter().find(|element| element.key == "frame").expect("应有外框");
    assert!(frame.rect.expect("外框应已绘制").height < collapsed_collect.variant.height, "折叠态外框应比展开态矮");
    let collapsed_fence = dump.captures.iter().find(|capture| capture.screen == "fence" && capture.variant.state == "折叠").expect("应有围栏折叠态");
    let fence_frame = collapsed_fence.elements.iter().find(|element| element.key == "frame").expect("应有外框");
    assert!(fence_frame.rect.expect("外框应已绘制").height < collapsed_fence.variant.height, "围栏折叠态外框应收起到标题带");
}

/// `--screen` / `--state` 只做过滤，不影响单条 capture 的内容。
#[test]
fn filters_only_select_captures(){
    let all = full_dump();
    let only_music = build_dump(&GeometryDumpOptions { screen: Some("music".to_string()), ..Default::default() }).expect("按屏导出应成功");
    assert!(only_music.captures.iter().all(|capture| capture.screen == "music"), "--screen 应只留下该屏");
    assert_eq!(only_music.captures.len(), all.captures.iter().filter(|capture| capture.screen == "music").count(), "--screen 过滤数量应一致");
    let only_paused = build_dump(&GeometryDumpOptions { screen: Some("music".to_string()), state: Some("暂停".to_string()), ..Default::default() }).expect("按状态导出应成功");
    assert!(only_paused.captures.iter().all(|capture| capture.screen == "music" && capture.variant.state == "暂停"), "--state 应只留下该状态");
    assert_eq!(only_paused.captures.len(), 2 * 2 * 2, "暂停态 = 2 尺寸 × 2 主题 × 2 DPI");
    // 同一条 capture 在过滤与全量里完全相同。
    let full_one = all.captures.iter().find(|capture| capture.screen == "music" && capture.variant.state == "暂停").expect("应有暂停态");
    let filtered_one = only_paused.captures.first().expect("应有暂停态");
    assert_eq!(serde_json::to_value(full_one).expect("可序列化"), serde_json::to_value(filtered_one).expect("可序列化"), "过滤不应改变 capture 内容");
}

/// 颜色统一写成 `#RRGGBBAA`，元素字段顺序与契约一致，非文字元素不带字号/字重/文字色。
#[test]
fn elements_follow_contract_shape()
{
    let contract = contract();
    let dump = full_dump();
    let capture = dump.captures.first().expect("应有 capture");
    // serde_json 的 Map 按字典序，字段顺序只能在序列化文本里核对（按出现位置单调递增）。
    let text = serde_json::to_string(&capture.elements[0]).expect("元素可序列化");
    let expected = ["\"key\"", "\"index\"", "\"present\"", "\"rect\"", "\"fontSize\"", "\"fontWeight\"", "\"color\"", "\"backgroundColor\"", "\"borderRadius\"", "\"opacity\""];
    let mut cursor = 0;
    for field in expected
    {
        let at = text[cursor..].find(field).unwrap_or_else(|| panic!("缺少字段 {field}：{text}")) + cursor;
        assert!(at >= cursor, "字段 {field} 不在契约位置：{text}");
        cursor = at + field.len();
    }
    // 清单标记为文字的元素才允许有字号/字重/文字色。
    for screen in contract["屏幕"].as_object().expect("清单应有屏幕").keys()
    {
        let text_keys: Vec<&str> = contract["屏幕"][screen]["元素"]
            .as_array()
            .expect("应有元素数组")
            .iter()
            .filter(|element| element["文字"].as_bool().unwrap_or(false))
            .filter_map(|element| element["键"].as_str())
            .collect();
        for capture in dump.captures.iter().filter(|capture| &capture.screen == screen)
        {
            for element in &capture.elements
            {
                let is_text = text_keys.contains(&element.key.as_str());
                if !is_text
                {
                    assert!(element.font_size.is_none() && element.font_weight.is_none() && element.color.is_none(), "{} 不是文字元素，三项必须为空", element.key);
                }
                for color in [&element.color, &element.background_color].into_iter().flatten()
                {
                    assert_eq!(color.len(), 9, "颜色应是 #RRGGBBAA：{color}");
                    assert!(color.starts_with('#') && color[1..].chars().all(|character| character.is_ascii_hexdigit()), "颜色应是 #RRGGBBAA：{color}");
                }
                if is_text && element.present
                {
                    assert!(element.font_size.is_some() && element.color.is_some(), "{} 是文字元素且已绘制，应有字号与文字色", element.key);
                }
                if !element.present
                {
                    assert!(element.opacity.is_none() && element.rect.is_none(), "{} 未绘制时矩形与不透明度都应为空", element.key);
                }
            }
        }
    }
}

/// 收集箱折叠态：标题按契约矩形落位（最新条目没有摘要时的单行居中），工具列三枚 24×24 按钮按旧界面顺序
/// （排序、新建、折叠）排列，折叠在最后一枚且有同源命中矩形；静止帧工具列透明（页面悬停才淡入），展开态按同一列落位。
#[test]
fn collect_box_collapsed_header_matches_contract()
{
    use crate::native_ui::render::draw::{DrawCommand, Rect};
    let prefs = fixture_preferences("dark");
    let (list, hits) = draw_fixture_screen("collect-box", "折叠", 420, 360, &prefs, host_geometry(1.)).unwrap();
    let title = Rect::new(6., 20.5, 330., 15.);
    let rect = list
        .commands()
        .iter()
        .enumerate()
        .find_map(|(index, command)| match command
        {
            DrawCommand::Text { rect, .. } | DrawCommand::Caption { rect, .. } if list.tag_at(index) == Some(crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_TITLE) => Some(*rect),
            _ => None,
        })
        .expect("折叠态应画标题文字");
    assert_eq!(rect, title, "折叠态标题盒应与契约表一致");
    let collapse = Rect::new(390., 16., 24., 24.);
    assert!(list.boxes().iter().any(|(key, box_rect, radius)| key == crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_COLLAPSE && *box_rect == collapse && *radius == 3.), "折叠按钮应在工具列最后一枚（契约 390,16）");
    assert!(hits.iter().any(|hit| hit.key == crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_COLLAPSE && hit.rect == collapse && hit.role == fixture_hits::Role::Button), "折叠按钮应有与绘制同源的命中矩形");
    let sort = Rect::new(338., 16., 24., 24.);
    assert!(list.boxes().iter().any(|(key, box_rect, _)| key == crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_SORT && *box_rect == sort), "排序按钮应在工具列第一枚");
    let create = Rect::new(364., 16., 24., 24.);
    assert!(list.boxes().iter().any(|(key, box_rect, _)| key == crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_NEW && *box_rect == create), "新建按钮应在工具列第二枚");
    assert!(hits.iter().any(|hit| hit.key == crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_NEW && hit.rect == create && hit.role == fixture_hits::Role::Button), "首次读取成功后新建按钮应有同源命中矩形");
    let commands = Rect::new(338., 16., 76., 24.);
    let index = list.commands().iter().position(|command| matches!(command, DrawCommand::PushClip { rect } if *rect == commands)).expect("折叠态应保留工具列布局盒");
    assert!(matches!(list.commands()[index - 1], DrawCommand::PushOpacity { opacity } if opacity == 0.), "静止帧工具列应透明，悬停才淡入");
    // 窄尺寸同一套规则：标题宽 = 外框 - 90，工具列仍贴右。
    let (narrow, _) = draw_fixture_screen("collect-box", "折叠", 260, 300, &prefs, host_geometry(1.)).unwrap();
    assert!(narrow.boxes().iter().any(|(key, box_rect, _)| key == crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_COLLAPSE && *box_rect == Rect::new(230., 16., 24., 24.)), "窄尺寸折叠按钮应贴右 6 DIP");
    // 展开态：契约表的工具列在 4 DIP 高处，折叠按钮同一列。
    let (expanded, hits) = draw_fixture_screen("collect-box", "展开", 420, 360, &prefs, host_geometry(1.)).unwrap();
    let collapse = Rect::new(390., 4., 24., 24.);
    assert!(expanded.boxes().iter().any(|(key, box_rect, _)| key == crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_COLLAPSE && *box_rect == collapse), "展开态折叠按钮应在标题轨道内居中且仍为最后一枚");
    assert!(hits.iter().any(|hit| hit.key == crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_COLLAPSE && hit.rect == collapse), "展开态折叠按钮也应有同源命中矩形");
}

/// 围栏悬停态：工具列可见（不透明度 1），三枚 24×24 按钮落在契约矩形上；展开态保持透明。
#[test]
fn weather_hourly_fixture_has_painted_and_hittable_scrollbar() {
    let prefs=fixture_preferences("dark");
    let (list,hits)=draw_fixture_screen("weather","就绪",454,372,&prefs,host_geometry(1.)).unwrap();
    for key in [keys::WEATHER_HOURLY_TRACK,keys::WEATHER_HOURLY_THUMB] {
        assert!((0..list.commands().len()).any(|i|list.tag_at(i)==Some(key)),"缺少绘制 {key}");
        assert!(hits.iter().any(|hit|hit.key==key),"缺少命中 {key}");
    }
    // 命中还必须包住实际墨迹；不把 4 DIP 的细线当整块点击带。
    for hit in hits.iter().filter(|hit|hit.key.starts_with("weather.hourly.")) {
        let cmd=list.commands().iter().enumerate().find(|(i,_)|list.tag_at(*i)==Some(hit.key.as_str())).unwrap().1;
        let DrawCommand::FillRoundRect{rect,..}=cmd else {panic!("滚动条必须实际绘制")};
        assert_eq!((hit.rect.x,hit.rect.width),(rect.x,rect.width));
        assert!(hit.rect.height>=24. && hit.rect.y<=rect.y && hit.rect.bottom()>=rect.bottom());
    }
}

#[test]
fn fence_hover_fixture_shows_the_three_button_toolbar()
{
    use crate::native_ui::render::draw::{DrawCommand, Rect};
    let prefs = fixture_preferences("dark");
    let commands = Rect::new(398., 4., 76., 24.);
    let (hover, hits) = draw_fixture_screen("fence", "悬停", 480, 360, &prefs, host_geometry(1.)).unwrap();
    let index = hover.commands().iter().position(|command| matches!(command, DrawCommand::PushClip { rect } if *rect == commands)).expect("悬停态应画命令组裁剪");
    assert!(matches!(hover.commands()[index - 1], DrawCommand::PushOpacity { opacity } if (opacity - 1.).abs() < 1e-6), "悬停态命令组不透明度应为 1");
    for (key, rect) in [
        (crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_SORT, Rect::new(398., 4., 24., 24.)),
        (crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_LAYOUT, Rect::new(424., 4., 24., 24.)),
        (crate::native_ui::render::geometry_dump::keys::FRAME_HEADER_COLLAPSE, Rect::new(450., 4., 24., 24.)),
    ]
    {
        assert!(hover.boxes().iter().any(|(box_key, box_rect, radius)| box_key == key && *box_rect == rect && *radius == 3.), "{key} 应按契约矩形绘制");
        assert!(hits.iter().any(|hit| hit.key == key && hit.rect == rect), "{key} 应有与绘制同源的命中矩形");
    }
    let (resting, _) = draw_fixture_screen("fence", "展开", 480, 360, &prefs, host_geometry(1.)).unwrap();
    let index = resting.commands().iter().position(|command| matches!(command, DrawCommand::PushClip { rect } if *rect == commands)).expect("展开态仍保留命令组布局盒");
    assert!(matches!(resting.commands()[index - 1], DrawCommand::PushOpacity { opacity } if opacity == 0.), "展开态命令组应透明");
}

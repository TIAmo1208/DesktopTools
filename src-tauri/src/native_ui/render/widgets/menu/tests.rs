use super::*;
use crate::native_ui::render::draw::Color;
use std::time::{Duration, Instant};

/// 测试用内置菜单颜色（不读主题数据）。
fn menu_colors() -> super::super::theme::MenuColors { super::super::theme::MenuColors::builtin(true, super::super::input::focus_border_color("#2563EB")) }

fn entries() -> Vec<MenuEntry>
{
    vec![MenuEntry::item("detail", "查看详情"), MenuEntry::item("api", "切换 API"), MenuEntry::Separator, MenuEntry::item("pin", "固定显示模式"), MenuEntry::danger("remove", "移除")]
}

/// 布局：行高 28、内距 4、分隔线 9，整体高度与行位置都要对得上；锚点就是菜单左上角。
#[test]
fn layout_uses_spec_metrics()
{
    let style = MenuStyle::default();
    let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    let layout = layout((300.0, 200.0), &entries(), &style, work).expect("常规工作区应通过");
    assert_eq!(layout.rect.width, 232.0, "菜单宽度取规范 232");
    let expected: f32 = 28.0 * 4.0 + 9.0 + 4.0 * 2.0;
    assert_eq!(layout.rect.height, expected);
    assert!(!layout.flipped_x && !layout.flipped_y && !layout.pushed);
    assert_eq!(layout.rows[0].rect.y, 4.0);
    assert_eq!(layout.rows[1].rect.y, 32.0);
    assert_eq!(layout.rows[2].rect.height, 9.0, "分隔线高度按 9 DIP");
    // 旧基线锚点：菜单左上角就是右键的那一点，不再按「格子右侧 + 2 DIP」偏移。
    assert_eq!((layout.rect.x, layout.rect.y), (300.0, 200.0), "菜单贴指针向右下展开");
}

/// 定位：右侧放不下推回工作区右缘、底部放不下推回下缘，两端都超时整体收敛且完整可见。
#[test]
fn layout_flips_and_clamps_into_work_area()
{
    let style = MenuStyle::default();
    let work = Rect::new(0.0, 0.0, 800.0, 600.0);
    let right_edge = layout((600.0, 100.0), &entries(), &style, work).expect("应通过");
    assert!(right_edge.flipped_x, "右侧放不下要标记向左推回");
    assert_eq!(right_edge.rect.right(), work.right(), "右边缘对齐工作区");
    assert!(right_edge.rect.x < 600.0, "菜单被推到指针左侧");
    let bottom = layout((100.0, 500.0), &entries(), &style, work).expect("应通过");
    assert!(bottom.flipped_y);
    assert_eq!(bottom.rect.bottom(), work.bottom(), "底边对齐工作区");
    // 锚点贴近右下角：两个方向都要推回，且完整可见。
    let corner = layout((799.0, 599.0), &entries(), &style, work).expect("应通过");
    assert!(corner.rect.x >= work.x && corner.rect.right() <= work.right());
    assert!(corner.rect.y >= work.y && corner.rect.bottom() <= work.bottom());
    assert!(corner.flipped_x && corner.flipped_y);
}

/// 副屏在主屏左侧时工作区原点是负数：锚点与推回都不能丢符号。
#[test]
fn layout_keeps_negative_work_origin()
{
    let style = MenuStyle::default();
    let work = Rect::new(-1920.0, -200.0, 1920.0, 1040.0);
    let normal = layout((-1500.0, -100.0), &entries(), &style, work).expect("应通过");
    assert_eq!((normal.rect.x, normal.rect.y), (-1500.0, -100.0), "负坐标锚点直接用");
    let pushed = layout((-10.0, -20.0), &entries(), &style, work).expect("应通过");
    assert!(pushed.rect.right() <= work.right() && pushed.rect.bottom() <= work.bottom());
    assert!(pushed.rect.x < -10.0, "右边缘不足时向左推回，仍在负坐标区间");
}

/// F3：guard 同时托管 HWND 与 Box —— 显示阶段故障必须回滚窗口并释放两个运行时。
#[test]
fn open_fault_after_window_creation_reclaims_everything()
{
    let apartment = ComApartment::enter().expect("需要 COM 线程");
    let mut devices = Devices::new().expect("设备");
    let mut painter = Painter::new().expect("画笔");
    let style = MenuStyle::default();
    let work = Rect::new(0.0, 0.0, 1200.0, 800.0);
    let state = MenuState::open(menu_entries(), (10.0, 10.0), &style, work).expect("应能打开");
    let before_runtimes = live_runtimes();
    let before_windows = count_menu_windows();
    let pixel = PixelRect::new(0, 0, 1200, 800);
    let outcome = MenuWindow::open_with_fault(state, style, super::super::theme::MenuColors::builtin(true, Color::rgba(0x25, 0x63, 0xEB, 0xFF)), &mut painter, &mut devices, pixel, DpiScale::new(96), OpenFault::Show).map(|window| {
        let _ = window.close();
    });
    assert!(outcome.is_err(), "注入故障必须返回错误");
    let error = outcome.unwrap_err().to_string();
    assert!(error.contains("注入故障"), "错误应来自显示阶段：{error}");
    assert_eq!(count_menu_windows(), before_windows, "菜单窗口必须被回收，不能残留");
    assert_eq!(live_runtimes(), before_runtimes, "两个运行时 Box 必须被释放，不能泄漏");
    let _ = apartment;
}

/// F1：owner 客户区坐标必须先转屏幕坐标；用**非零原点**证明不是靠 (0,0) 巧合。
#[test]
fn owner_client_point_is_converted_to_screen_before_hit_test()
{
    // 菜单屏幕矩形 x 762..994、y 80..274；owner 原点 (700,0)。
    let menu = RECT { left: 762, top: 80, right: 994, bottom: 274 };
    let owner_origin = (700, 0);
    // owner 本地 x=100 → 屏幕 800 → 落在菜单内，不能判为外部点击。
    let inside = client_to_screen_point(owner_origin, (100, 120));
    assert_eq!(inside, (800, 120));
    assert!(menu_contains_screen_point(menu, inside.0, inside.1), "屏幕 800 落在 762..994，应判为菜单内");
    // owner 本地 x=-30 → 屏幕 670 → 在菜单左侧外部，应关闭。
    let outside = client_to_screen_point(owner_origin, (-30, 120));
    assert_eq!(outside, (670, 120));
    assert!(!menu_contains_screen_point(menu, outside.0, outside.1), "屏幕 670 在菜单外，应判为外部点击");
    // 反例：若错误地拿客户区坐标直接比（不做转换），100 会被判成外部——这正是修复前的行为。
    assert!(!menu_contains_screen_point(menu, 100, 120), "未转换的客户区坐标会被误判为外部（旧缺陷）");
}

/// F1：只有 WA_INACTIVE 才关闭；WA_ACTIVE / WA_CLICKACTIVE 都不关。
#[test]
fn activation_only_closes_on_inactive()
{
    assert!(activation_should_close(WA_INACTIVE), "WA_INACTIVE(0) 必须关闭");
    assert!(!activation_should_close(WA_ACTIVE), "WA_ACTIVE(1) 不得关闭（旧实现在这里误杀）");
    assert!(!activation_should_close(WA_CLICKACTIVE), "WA_CLICKACTIVE(2) 不得关闭");
}

/// F2：工作区太小放不下一个菜单时拒绝打开，不硬算负数起点。
#[test]
fn layout_rejects_tiny_work_area()
{
    let style = MenuStyle::default();
    let anchor = (0.0, 0.0);
    let tiny = layout(anchor, &entries(), &style, Rect::new(0.0, 0.0, 60.0, 40.0));
    assert!(tiny.is_err(), "60x40 的工作区必须拒绝");
    assert!(tiny.unwrap_err().contains("太小"));
    let narrow = layout(anchor, &entries(), &style, Rect::new(0.0, 0.0, 100.0, 600.0));
    assert!(narrow.is_err(), "宽度不足以放下勾选列与文字时必须拒绝");
    assert!(MenuState::open(entries(), anchor, &style, Rect::new(0.0, 0.0, 60.0, 40.0)).is_err(), "状态机也不能在拒绝的布局上打开");
}

/// F2：菜单比工作区高时只排能完整放下的行；未绘出的行不可键盘命中。
#[test]
fn tall_menu_truncates_and_hidden_rows_are_not_reachable()
{
    let style = MenuStyle::default();
    let anchor = (10.0, 10.0);
    let many: Vec<MenuEntry> = (0..30).map(|index| MenuEntry::item(&format!("i{index}"), "项")).collect();
    // 工作区只够两行多一点：内距 4×2 + 28×2 = 64。
    let work = Rect::new(0.0, 0.0, 600.0, 70.0);
    let layout = layout(anchor, &many, &style, work).expect("应能放下至少一行");
    assert_eq!(layout.rect.height, 70.0, "菜单高度被工作区截断");
    assert!(layout.hidden_rows >= 27, "绝大多数行被截断：{}", layout.hidden_rows);
    assert_eq!(layout.rows.len(), 2, "只排得下两行");
    let mut state = MenuState::open(many.clone(), anchor, &style, work).expect("应打开");
    // 键盘只能在两行之间移动，绝不会走到未绘出的行。
    for _ in 0..8
    {
        state.key(0x28);
        let index = state.highlight().expect("应有高亮");
        assert!(layout.rows.iter().any(|row| row.index == index), "高亮行必须实际被绘制");
    }
    // 超窄工作区：拒绝。
    assert!(layout_of(&many, &style, Rect::new(0.0, 0.0, 110.0, 800.0)).is_err());
}

fn layout_of(entries: &[MenuEntry], style: &MenuStyle, work: Rect) -> std::result::Result<MenuLayout, String>
{
    layout((0.0, 0.0), entries, style, work)
}

/// 键盘：方向键在可点击项间移动（跳过分隔线与禁用项）、回车触发、Esc 关闭。
#[test]
fn keyboard_navigation_and_activation()
{
    let style = MenuStyle::default();
    let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    let mut state = MenuState::open(entries(), (0.0, 0.0), &style, work).expect("应打开");
    assert_eq!(state.highlighted_id(), None, "指针打开不预设高亮（旧基线不画选中框）");
    assert_eq!(state.key(0x0D), None, "没有高亮时回车不触发任何命令");
    state.key(0x28);
    assert_eq!(state.highlighted_id(), Some("detail"), "第一次下移落到首项");
    state.key(0x28);
    assert_eq!(state.highlighted_id(), Some("api"));
    state.key(0x28);
    assert_eq!(state.highlighted_id(), Some("pin"), "分隔线不接收焦点");
    state.key(0x26);
    assert_eq!(state.highlighted_id(), Some("api"));
    assert_eq!(state.key(0x0D), Some(MenuEvent::Activated("api".into())));
    assert_eq!(state.key(0x1B), Some(MenuEvent::Closed("Escape")));
}

/// 鼠标：悬停高亮、点击触发、点在行外不触发。
#[test]
fn mouse_hover_and_click()
{
    let style = MenuStyle::default();
    let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    let mut state = MenuState::open(entries(), (0.0, 0.0), &style, work).expect("应打开");
    // 第三行（固定显示模式）中心：4 + 28 + 28 + 9 + 14 = 83。
    assert!(matches!(state.hover(20.0, 83.0), Some(MenuEvent::Highlight(_, 3))));
    assert_eq!(state.highlighted_id(), Some("pin"));
    assert_eq!(state.click(20.0, 83.0), Some(MenuEvent::Activated("pin".into())));
    assert_eq!(state.click(20.0, 5.0), Some(MenuEvent::Activated("detail".into())), "第一行点击直接触发");
    assert_eq!(state.click(500.0, 5.0), None, "菜单外坐标不算命中行");
}

/// 绘制：圆角 6、1 DIP 描边、文字按旧基线起点 37 DIP、行悬停圆角 2、危险项用错误色。
#[test]
fn draw_list_matches_spec_shape()
{
    let style = MenuStyle::default();
    let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    let state = MenuState::open(entries(), (0.0, 0.0), &style, work).expect("应打开");
    let list = state.draw(&style, &super::super::theme::MenuColors::builtin(true, Color::rgba(0xFF, 0xB0, 0x3A, 0xFF)));
    assert!(list.is_balanced());
    match list.commands()[0]
    {
        DrawCommand::FillRoundRect { radius, .. } => assert_eq!(radius, 6.0),
        ref other => panic!("首条应是菜单底，实际 {other:?}"),
    }
    match list.commands()[1]
    {
        DrawCommand::StrokeRoundRect { width, .. } => assert_eq!(width, 1.0),
        ref other => panic!("第二条应是描边，实际 {other:?}"),
    }
    let texts: Vec<&str> = list
        .commands()
        .iter()
        .filter_map(|command| match command
        {
            DrawCommand::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["查看详情", "切换 API", "固定显示模式", "移除"]);
    // 旧基线不画占位图标：除菜单描边外没有任何圆角矩形描边。
    let strokes = list
        .commands()
        .iter()
        .filter(|command| matches!(command, DrawCommand::StrokeRoundRect { .. }))
        .count();
    assert_eq!(strokes, 1, "只有菜单边框，不再给每行画占位图标方块");
    // 文字起点 = 内距 4 + 勾选列 25 + 列后间距 8 = 37；行高 28、字号 13 → 行内顶 4 + 4.25。
    let first_text = list
        .commands()
        .iter()
        .find_map(|command| match command
        {
            DrawCommand::Text { rect, text, size, .. } if text == "查看详情" => Some((*rect, *size)),
            _ => None,
        })
        .expect("应有第一行文字");
    assert_eq!(first_text.0.x, 37.0, "文字起点按旧基线 padding-left 33 + 内距 4");
    assert_eq!(first_text.0.y, 8.25, "行内垂直居中");
    // 悬停行底色圆角 2（旧基线按钮圆角），不是卡片化的大圆角。
    let mut hovered = MenuState::open(entries(), (0.0, 0.0), &style, work).expect("应打开");
    hovered.hover(20.0, 5.0);
    let hover_list = hovered.draw(&style, &super::super::theme::MenuColors::builtin(true, Color::rgba(0xFF, 0xB0, 0x3A, 0xFF)));
    let wash = hover_list
        .commands()
        .iter()
        .find_map(|command| match command
        {
            DrawCommand::FillRoundRect { rect, radius, .. } if rect.height == 28.0 => Some(*radius),
            _ => None,
        })
        .expect("悬停行应有底色");
    assert_eq!(wash, 2.0, "行悬停圆角 2 DIP");
}

/// 勾选项：旧基线在同一列画 ✓，未勾选不画标记；危险项用错误色。
#[test]
fn checked_entry_draws_a_check_mark()
{
    let style = MenuStyle::default();
    let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    let entries = vec![MenuEntry::checked("auto", "折叠时自动展开", true), MenuEntry::checked("off", "未勾选项", false), MenuEntry::danger("remove", "移除")];
    let state = MenuState::open(entries, (0.0, 0.0), &style, work).expect("应打开");
    let colors = menu_colors();
    let list = state.draw(&style, &colors);
    let texts: Vec<&str> = list
        .commands()
        .iter()
        .filter_map(|command| match command
        {
            DrawCommand::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(texts, vec!["✓", "折叠时自动展开", "未勾选项", "移除"], "只有勾选项画 ✓");
    let danger_colored = list.commands().iter().any(|command| matches!(command, DrawCommand::Text { text, color, .. } if text == "移除" && *color == colors.danger));
    assert!(danger_colored, "危险项用错误色");
}

/// 菜单高亮行焦点条：hover 起点后按注入时刻从左侧展开，500ms 到点整条；常驻泵按剩余时长逐帧推进。
#[test]
fn focus_bar_animates_from_highlight_start_and_reaches_full()
{
    let style = MenuStyle::default();
    let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    let mut state = MenuState::open(entries(), (0.0, 0.0), &style, work).expect("应打开");
    let params = crate::native_ui::render::ui_params::UiParams::baseline();
    let mut colors = menu_colors();
    colors.focus_top = true;
    colors.animate = true;
    colors.focus_duration_ms = 500.0;
    colors.focus = Color::rgba(0xFF, 0xB0, 0x3A, 0xFF);
    // 行顶焦点条：高 2、RGB 与焦点色一致（中途只改透明度）。
    let bars = |list: &DrawList, colors: &super::super::theme::MenuColors| -> Vec<(Rect, Color)> {
        list.commands()
            .iter()
            .filter_map(|command| match command
            {
                DrawCommand::FillRoundRect { rect, color, .. } if rect.height == 2.0 && (color.0 & 0xFFFF_FF00) == (colors.focus.0 & 0xFFFF_FF00) => Some((*rect, *color)),
                _ => None,
            })
            .collect()
    };
    // 刚打开还没有高亮：不画条（旧 WebView 一致）。
    assert!(bars(&state.draw_with_params_at(&style, &colors, &params, Instant::now()), &colors).is_empty(), "没有高亮时不画条");
    assert!(matches!(state.hover(20.0, 5.0), Some(MenuEvent::Highlight(_, 0))), "悬停第一行");
    let since = state.highlight_since().expect("高亮应记录起点");
    let row = state.layout.rows.iter().find(|row| row.index == 0).expect("首行").rect;
    // 起点瞬间：进度为 0，不画条。
    assert!(bars(&state.draw_with_params_at(&style, &colors, &params, since), &colors).is_empty(), "起点不画条");
    // 100ms：左侧展开的窄条、透明度渐显。
    let mid = bars(&state.draw_with_params_at(&style, &colors, &params, since + Duration::from_millis(100)), &colors);
    assert_eq!(mid.len(), 1, "中途应有一条行顶焦点条：{mid:?}");
    assert!(mid[0].0.x == row.x && mid[0].0.width > 0.0 && mid[0].0.width < row.width, "中途应是左侧展开的窄条：{:?} vs {row:?}", mid[0].0);
    let alpha = mid[0].1.0 & 0xFF;
    assert!(alpha > 0 && alpha < 0xFF, "中途透明度应渐显：{alpha}");
    // 500ms：整条、恢复原色。
    let full = bars(&state.draw_with_params_at(&style, &colors, &params, since + Duration::from_millis(500)), &colors);
    assert_eq!(full.len(), 1, "到点应有一条整条：{full:?}");
    assert_eq!(full[0].0, Rect::new(row.x, row.y, row.width, 2.0), "到点铺满整行");
    assert_eq!(full[0].1, colors.focus, "到点恢复焦点色原透明度");
    // 常驻泵等待：展开期间有剩余、播完（含收尾余量）后为 None，关闭动效也为 None。
    assert!(state.focus_bar_wait(since + Duration::from_millis(100), true, 500.0).is_some(), "展开期间应继续逐帧重画");
    assert!(state.focus_bar_wait(since + Duration::from_millis(540), true, 500.0).is_none(), "播完收尾后不再重画");
    assert!(state.focus_bar_wait(since, false, 500.0).is_none(), "关闭动效不逐帧重画");
}

/// 关闭动效：高亮行首帧直接整条；切换高亮与清空后重新高亮都会重置起点。
#[test]
fn focus_bar_disabled_motion_is_immediate_and_highlight_changes_restart()
{
    let style = MenuStyle::default();
    let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    let mut state = MenuState::open(entries(), (0.0, 0.0), &style, work).expect("应打开");
    let params = crate::native_ui::render::ui_params::UiParams::baseline();
    let mut colors = menu_colors();
    colors.focus_top = true;
    colors.animate = false;
    colors.focus_duration_ms = 500.0;
    colors.focus = Color::rgba(0xFF, 0xB0, 0x3A, 0xFF);
    state.hover(20.0, 5.0);
    let since = state.highlight_since().expect("高亮应记录起点");
    let list = state.draw_with_params_at(&style, &colors, &params, since);
    let bar = list
        .commands()
        .iter()
        .find_map(|command| match command
        {
            DrawCommand::FillRoundRect { rect, color, .. } if rect.height == 2.0 => Some((*rect, *color)),
            _ => None,
        })
        .expect("关闭动效也要画整条");
    let row = state.layout.rows.iter().find(|row| row.index == 0).expect("首行").rect;
    assert_eq!(bar.0, Rect::new(row.x, row.y, row.width, 2.0), "关闭动效直接整条");
    assert_eq!(bar.1, colors.focus, "关闭动效直接原色");
    // 切到第二行：起点重置。
    state.hover(20.0, 45.0);
    let moved = state.highlight_since().expect("切换高亮应重置起点");
    assert!(moved >= since, "切行应刷新起点");
    // 清空高亮后重新高亮同一行：事件重新产生、起点再次重置（不沿用旧时刻直接整条）。
    state.clear_highlight();
    assert_eq!(state.highlight_since(), None, "清空高亮同时清掉起点");
    assert!(matches!(state.hover(20.0, 45.0), Some(MenuEvent::Highlight(_, 1))), "同一项再次高亮应产生事件");
    let again = state.highlight_since().expect("重新高亮应重新计时");
    assert!(again >= moved, "同一项再次高亮应重置起点");
}

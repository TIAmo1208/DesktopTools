use super::*;

/// 测试用内置菜单颜色（不读主题数据）。
fn menu_colors() -> super::super::theme::MenuColors { super::super::theme::MenuColors::builtin(true, super::super::input::focus_border_color("#2563EB")) }

fn entries() -> Vec<MenuEntry>
{
    vec![MenuEntry::item("detail", "查看详情"), MenuEntry::item("api", "切换 API"), MenuEntry::Separator, MenuEntry::item("pin", "固定显示模式"), MenuEntry::danger("remove", "移除")]
}

/// 布局：行高 28、内距 4、分隔线 9，整体高度与行位置都要对得上。
#[test]
fn layout_uses_spec_metrics()
{
    let style = MenuStyle::default();
    let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    let layout = layout(Rect::new(100.0, 100.0, 360.0, 280.0), &entries(), &style, work).expect("常规工作区应通过");
    assert_eq!(layout.rect.width, 232.0, "菜单宽度取规范 232");
    let expected: f32 = 28.0 * 4.0 + 9.0 + 4.0 * 2.0;
    assert_eq!(layout.rect.height, expected);
    assert!(!layout.flipped_x && !layout.flipped_y && !layout.pushed);
    assert_eq!(layout.rows[0].rect.y, 4.0);
    assert_eq!(layout.rows[1].rect.y, 32.0);
    assert_eq!(layout.rows[2].rect.height, 9.0, "分隔线高度按 9 DIP");
    // 贴格子右侧 2 DIP。
    assert_eq!(layout.rect.x, 100.0 + 360.0 + 2.0);
}

/// 定位：右侧放不下向左翻、底部放不下向上翻、两端都放不下再推回工作区。
#[test]
fn layout_flips_and_clamps_into_work_area()
{
    let style = MenuStyle::default();
    let work = Rect::new(0.0, 0.0, 800.0, 600.0);
    let right_edge = layout(Rect::new(600.0, 100.0, 180.0, 200.0), &entries(), &style, work).expect("应通过");
    assert!(right_edge.flipped_x);
    assert_eq!(right_edge.rect.right(), 600.0 - 2.0, "向左展开贴格子左边");
    let bottom = layout(Rect::new(100.0, 500.0, 200.0, 80.0), &entries(), &style, work).expect("应通过");
    assert!(bottom.flipped_y);
    assert_eq!(bottom.rect.bottom(), 580.0, "向上展开贴格子底边");
    // 格子几乎占满整屏：两个方向都翻不动，必须整体推回工作区且完整可见。
    let huge = layout(Rect::new(10.0, 10.0, 780.0, 580.0), &entries(), &style, work).expect("应通过");
    assert!(huge.rect.x >= work.x && huge.rect.right() <= work.right());
    assert!(huge.rect.y >= work.y && huge.rect.bottom() <= work.bottom());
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
    let state = MenuState::open(menu_entries(), Rect::new(10.0, 10.0, 100.0, 60.0), &style, work).expect("应能打开");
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
    let anchor = Rect::new(0.0, 0.0, 10.0, 10.0);
    let tiny = layout(anchor, &entries(), &style, Rect::new(0.0, 0.0, 60.0, 40.0));
    assert!(tiny.is_err(), "60x40 的工作区必须拒绝");
    assert!(tiny.unwrap_err().contains("太小"));
    let narrow = layout(anchor, &entries(), &style, Rect::new(0.0, 0.0, 100.0, 600.0));
    assert!(narrow.is_err(), "宽度不足以放下图标列与文字时必须拒绝");
    assert!(MenuState::open(entries(), anchor, &style, Rect::new(0.0, 0.0, 60.0, 40.0)).is_err(), "状态机也不能在拒绝的布局上打开");
}

/// F2：菜单比工作区高时只排能完整放下的行；未绘出的行不可键盘命中。
#[test]
fn tall_menu_truncates_and_hidden_rows_are_not_reachable()
{
    let style = MenuStyle::default();
    let anchor = Rect::new(10.0, 10.0, 100.0, 60.0);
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
    layout(Rect::new(0.0, 0.0, 40.0, 40.0), entries, style, work)
}

/// 键盘：方向键在可点击项间移动（跳过分隔线与禁用项）、回车触发、Esc 关闭。
#[test]
fn keyboard_navigation_and_activation()
{
    let style = MenuStyle::default();
    let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    let mut state = MenuState::open(entries(), Rect::new(0.0, 0.0, 100.0, 100.0), &style, work).expect("应打开");
    assert_eq!(state.highlighted_id(), Some("detail"), "打开时高亮第一个可点击项");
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
    let mut state = MenuState::open(entries(), Rect::new(0.0, 0.0, 100.0, 100.0), &style, work).expect("应打开");
    // 第三行（固定显示模式）中心：4 + 28 + 28 + 9 + 14 = 83。
    assert!(matches!(state.hover(20.0, 83.0), Some(MenuEvent::Highlight(_, 3))));
    assert_eq!(state.highlighted_id(), Some("pin"));
    assert_eq!(state.click(20.0, 83.0), Some(MenuEvent::Activated("pin".into())));
    assert_eq!(state.click(20.0, 5.0), Some(MenuEvent::Activated("detail".into())), "第一行点击直接触发");
    assert_eq!(state.click(500.0, 5.0), None, "菜单外坐标不算命中行");
}

/// 绘制：圆角 6、1 DIP 描边、每条可点击项都有图标列与文字，危险项用错误色。
#[test]
fn draw_list_matches_spec_shape()
{
    let style = MenuStyle::default();
    let work = Rect::new(0.0, 0.0, 1920.0, 1080.0);
    let state = MenuState::open(entries(), Rect::new(0.0, 0.0, 100.0, 100.0), &style, work).expect("应打开");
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
    // 图标列：每个可点击项一个 16 DIP 方块描边。
    let icons = list
        .commands()
        .iter()
        .filter(|command| matches!(command, DrawCommand::StrokeRoundRect { width, .. } if (*width - 1.0).abs() < f32::EPSILON))
        .count();
    assert_eq!(icons, 5, "菜单描边 + 4 个图元方块");
}

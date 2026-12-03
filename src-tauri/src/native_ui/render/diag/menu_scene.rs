use super::*;

/// 一次菜单诊断的结果。
#[derive(Clone, Debug, serde::Serialize)]
pub struct MenuReport
{
    pub pid: u32,
    pub monitors: usize,
    pub style_ex: String,
    pub style: String,
    pub foreground_before: i64,
    pub foreground_while_open: i64,
    pub foreground_unchanged_while_open: bool,
    pub layout_cases: Vec<String>,
    pub events: Vec<String>,
    pub activated: Option<String>,
    pub residual_windows: usize,
    pub exit_code: i32,
    pub notes: Vec<String>,
}

/// 打开菜单状态：布局被拒绝（工作区放不下）时把原因转成 windows 错误返回，不建窗。
fn open_state(entries: &[MenuEntry], anchor: (f32, f32), style: &MenuStyle, work: Rect) -> Result<MenuState>
{
    MenuState::open(entries.to_vec(), anchor, style, work).map_err(|reason| Error::new(E_FAIL, reason))
}

/// 自包含场景的三块格子（不读持久布局），返回 (id, 矩形)。
fn fixture_tiles(work: Rect) -> Vec<(String, Rect)>
{
    let tile = |index: usize| Rect::new(work.x + 80.0 + index as f32 * 320.0, work.y + 80.0, 360.0, 280.0);
    vec![("fixture-a".to_string(), tile(0)), ("fixture-b".to_string(), tile(1)), ("fixture-c".to_string(), tile(2))]
}

/// 跑一次菜单诊断：自包含场景 → 点击格子 → 打开菜单 → 键盘/鼠标/失活各路径 → 关闭。
pub fn run_menu() -> Result<MenuReport>
{
    let apartment = ComApartment::enter()?;
    let _ = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
    let monitors = crate::backend::platform::windows::enumerate_desktop_monitors().map_err(|message| Error::new(E_FAIL, message))?;
    let monitor = monitors.first().ok_or_else(|| Error::new(E_FAIL, "没有活动显示器"))?;
    let work_px = PixelRect::new(monitor.work_x, monitor.work_y, monitor.work_x + monitor.work_width as i32, monitor.work_y + monitor.work_height as i32);
    let dpi = DpiScale::new(monitor.dpi);
    let geometry = HostGeometry::for_work_area(work_px, dpi);
    let (dip_width, dip_height) = geometry.dip_size();
    let work = Rect::new(0.0, 0.0, dip_width, dip_height);

    let mut devices = Devices::new()?;
    let mut painter = Painter::new()?;
    let style = MenuStyle::default();
    // 明确固定的**演示调色**：不读偏好也不读布局（诊断期自包含）。
    // 强调色取视觉规范默认令牌 `--color-accent: #2563eb`，其余表面色取围栏令牌的深色默认值。
    // 这不是「与用户主题等价」，正式接入时须换成主题令牌。
    let colors = crate::native_ui::render::theme::MenuColors::builtin(true, crate::native_ui::render::input::focus_border_color("#2563EB"));

    // 定位与越界用例（纯逻辑，逐条记进报告）。
    let tiles = fixture_tiles(work);
    let layout_cases = vec![
        match layout((tiles[0].1.x + 10.0, tiles[0].1.y + 10.0), &menu_entries(), &style, work)
        {
            Ok(case) => format!("贴右侧正常展开：({:.0},{:.0}) {:.0}x{:.0} flip=({},{}) push={} hidden={}", case.rect.x, case.rect.y, case.rect.width, case.rect.height, case.flipped_x, case.flipped_y, case.pushed, case.hidden_rows),
            Err(reason) => format!("拒绝：{reason}"),
        },
        match layout((work.right() - 40.0, work.y + 100.0), &menu_entries(), &style, work)
        {
            Ok(case) => format!("右侧不足向左翻：({:.0},{:.0}) flip=({},{}) right<=work.right {}", case.rect.x, case.rect.y, case.flipped_x, case.flipped_y, case.rect.right() <= work.right()),
            Err(reason) => format!("拒绝：{reason}"),
        },
        match layout((work.x + 100.0, work.bottom() - 60.0), &menu_entries(), &style, work)
        {
            Ok(case) => format!("底部不足向上翻：({:.0},{:.0}) flip=({},{}) bottom<=work.bottom {}", case.rect.x, case.rect.y, case.flipped_x, case.flipped_y, case.rect.bottom() <= work.bottom()),
            Err(reason) => format!("拒绝：{reason}"),
        },
        // 极小工作区：拒绝打开（不硬算负数起点）。
        match layout((tiles[0].1.x + 10.0, tiles[0].1.y + 10.0), &menu_entries(), &style, Rect::new(0.0, 0.0, 60.0, 40.0))
        {
            Ok(case) => format!("极小工作区竟然通过了：{:?}", case.rect),
            Err(reason) => format!("极小工作区拒绝打开：{reason}"),
        },
        // 超长菜单在常规工作区里被截断：记录未绘出的行数。
        match layout((tiles[0].1.x + 10.0, tiles[0].1.y + 10.0), &(0..30).map(|index| MenuEntry::item(&format!("i{index}"), "菜单项")).collect::<Vec<_>>(), &style, work)
        {
            Ok(case) => format!("超长菜单截断：高 {:.0} hidden_rows={}", case.rect.height, case.hidden_rows),
            Err(reason) => format!("拒绝：{reason}"),
        },
    ];

    let mut events: Vec<String> = Vec::new();
    let mut activated: Option<String> = None;
    let foreground_before = unsafe { GetForegroundWindow() }.0 as i64;

    // ① 自包含场景里命中第二块格子（与生产命中函数同一套判定）。
    let entries = {
        let mut scene = crate::native_ui::render::input::HitScene::new(
            tiles
                .iter()
                .enumerate()
                .map(|(index, (id, rect))| crate::native_ui::render::input::HitEntry::new(id.clone(), crate::native_ui::render::input::TargetKind::Item, *rect, 0.0, Vec::new(), 70, index as i32, Some(work)))
                .collect(),
            None,
        );
        let point = (tiles[1].1.x + 10.0, tiles[1].1.y + 10.0);
        match scene.hit(point.0, point.1)
        {
            Some(hit) =>
            {
                events.push(format!("click tile at ({:.0},{:.0}) -> hit {}", point.0, point.1, hit.id));
                hit.id
            }
            None =>
            {
                events.push("click tile -> 未命中".to_string());
                scene = crate::native_ui::render::input::HitScene::new(Vec::new(), None);
                String::new()
            }
        }
    };
    let _ = entries;

    // ② 打开菜单（锚点是右键的那一点，与生产路径一致），记录打开前后的前台窗口。
    let anchor = (tiles[1].1.x + 10.0, tiles[1].1.y + 10.0);
    let mut window = MenuWindow::open(open_state(&menu_entries(), anchor, &style, work)?, style, colors, &mut painter, &mut devices, work_px, dpi)?;
    events.push(format!("menu opened at ({:.0},{:.0}) {:.0}x{:.0}", window.state().layout.rect.x, window.state().layout.rect.y, window.state().layout.rect.width, window.state().layout.rect.height));
    let (ex_style, window_style) = window_styles(window.hwnd);
    let foreground_while_open = unsafe { GetForegroundWindow() }.0 as i64;
    let foreground_unchanged_while_open = foreground_while_open == foreground_before;
    events.push(format!("foreground {foreground_before} -> {foreground_while_open} (unchanged={foreground_unchanged_while_open})"));

    // 泵消息：PostMessage 的按键/鼠标要由本线程的消息循环分发给菜单 WndProc。
    // 消息泵：把投递进来的合成消息交给菜单/owner 的 WndProc（日志里标为「合成」）。

    // ③ 激活语义：WA_ACTIVE 不得关闭；WA_INACTIVE 才关闭。
    unsafe {
        let _ = PostMessageW(Some(window.hwnd), WM_ACTIVATE, WPARAM(WA_ACTIVE as usize), LPARAM(0));
    }
    window.pump();
    events.extend(window.take_events());
    let active_reason = window.close_reason();
    events.push(format!("[script] 合成 WM_ACTIVATE(WA_ACTIVE) -> close_reason={active_reason:?}（应为 None）"));
    // ④ 键盘：下移一格 → 回车触发。先记录按键后是否关闭。
    unsafe {
        let _ = PostMessageW(Some(window.hwnd), WM_KEYDOWN, WPARAM(0x28), LPARAM(0));
    }
    window.pump();
    events.extend(window.take_events());
    events.extend(window.owner_events());
    events.push(format!("after VK_DOWN highlight={}", window.state().highlighted_id().unwrap_or("-")));
    let target = window.state().highlighted_id().map(str::to_string);
    unsafe {
        let _ = PostMessageW(Some(window.hwnd), WM_KEYDOWN, WPARAM(0x0D), LPARAM(0));
    }
    window.pump();
    events.extend(window.take_events());
    events.extend(window.owner_events());
    activated = target.clone();
    events.push(format!("after VK_RETURN activated={target:?} is_window={}", unsafe { IsWindow(Some(window.hwnd)).as_bool() }));
    let _ = window.close();

    // ④ 鼠标悬停 + 点击触发。
    let mut window = MenuWindow::open(open_state(&menu_entries(), anchor, &style, work)?, style, colors, &mut painter, &mut devices, work_px, dpi)?;
    let row = window.state().layout.rows[2].rect;
    let scale = dpi.scale();
    let lparam = (((((row.y + row.height / 2.0) * scale) as i32) << 16) | (((row.x + 30.0) * scale) as i32 & 0xFFFF)) as isize;
    unsafe {
        let _ = PostMessageW(Some(window.hwnd), WM_MOUSEMOVE, WPARAM(0), LPARAM(lparam));
    }
    window.pump();
    events.extend(window.take_events());
    events.extend(window.owner_events());
    events.push(format!("after hover highlight={}", window.state().highlighted_id().unwrap_or("-")));
    unsafe {
        let _ = PostMessageW(Some(window.hwnd), WM_LBUTTONDOWN, WPARAM(0), LPARAM(lparam));
    }
    window.pump();
    events.extend(window.take_events());
    events.extend(window.owner_events());
    let _ = window.close();

    // ⑤ Esc 关闭 + 失活关闭。
    let mut window = MenuWindow::open(open_state(&menu_entries(), anchor, &style, work)?, style, colors, &mut painter, &mut devices, work_px, dpi)?;
    unsafe {
        let _ = PostMessageW(Some(window.hwnd), WM_KEYDOWN, WPARAM(0x1B), LPARAM(0));
    }
    window.pump();
    events.extend(window.take_events());
    events.extend(window.owner_events());
    let _ = window.close();
    let mut window = MenuWindow::open(open_state(&menu_entries(), anchor, &style, work)?, style, colors, &mut painter, &mut devices, work_px, dpi)?;
    unsafe {
        let _ = PostMessageW(Some(window.hwnd), WM_ACTIVATE, WPARAM(0), LPARAM(0));
    }
    window.pump();
    events.extend(window.take_events());
    events.extend(window.owner_events());
    let _ = window.close();

    // ⑤-1 owner 收到菜单矩形外的合成点击 → 关闭（真正的「外部点击」入口）。
    let mut window = MenuWindow::open(open_state(&menu_entries(), anchor, &style, work)?, style, colors, &mut painter, &mut devices, work_px, dpi)?;
    let outside_x = (window.state().layout.rect.x * scale) as i32 + work_px.left - 200;
    let outside_y = (window.state().layout.rect.y * scale) as i32 + work_px.top - 100;
    let owner_param = (((outside_y as i16 as i32) << 16) | (outside_x as i16 as i32 & 0xFFFF)) as isize;
    unsafe {
        let _ = PostMessageW(Some(window.owner), WM_LBUTTONDOWN, WPARAM(0), LPARAM(owner_param));
    }
    window.pump();
    events.extend(window.owner_events());
    events.push(format!("[script] 合成点击发给 owner ({outside_x},{outside_y})（菜单矩形外）-> owner_close_requested={}", window.owner_close_requested()));
    let _ = window.close();

    // ⑤-2 owner 自身失焦 → 关闭。
    let mut window = MenuWindow::open(open_state(&menu_entries(), anchor, &style, work)?, style, colors, &mut painter, &mut devices, work_px, dpi)?;
    unsafe {
        let _ = PostMessageW(Some(window.owner), WM_KILLFOCUS, WPARAM(0), LPARAM(0));
    }
    window.pump();
    events.extend(window.owner_events());
    events.push(format!("[script] 合成 owner WM_KILLFOCUS -> owner_close_requested={}", window.owner_close_requested()));
    let _ = window.close();

    // ⑤-3 非零原点：把 owner 挪到 (700,0)，用两个客户区点证明先 ClientToScreen 再比较。
    let mut window = MenuWindow::open(open_state(&menu_entries(), anchor, &style, work)?, style, colors, &mut painter, &mut devices, work_px, dpi)?;
    unsafe {
        let _ = SetWindowPos(window.owner, None, 700, 0, 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
    }
    window.pump();
    let menu_screen = {
        let mut rect = RECT::default();
        let ok = unsafe { GetWindowRect(window.hwnd, &mut rect) }.is_ok();
        (rect, ok)
    };
    events.push(format!("[script] owner 挪到 (700,0)，菜单屏幕矩形 {}-{}（ok={}）", menu_screen.0.left, menu_screen.0.right, menu_screen.1));
    for (label, client_x) in [("客户区 x=100（屏幕 800，应在菜单内）", 100i32), ("客户区 x=-30（屏幕 670，应在菜单外）", -30i32)]
    {
        let param = (((120i32) << 16) | (client_x as i32 & 0xFFFF)) as isize;
        unsafe {
            let _ = PostMessageW(Some(window.owner), WM_LBUTTONDOWN, WPARAM(0), LPARAM(param));
        }
        window.pump();
        events.extend(window.owner_events());
        events.push(format!("[script] 非零原点 {label} -> owner_close_requested={}", window.owner_close_requested()));
    }
    let _ = window.close();

    // ⑥ 点击落在菜单窗口内、但不在任何条目上：走「菜单内非条目区点击」的关闭分支。
    let mut window = MenuWindow::open(open_state(&menu_entries(), anchor, &style, work)?, style, colors, &mut painter, &mut devices, work_px, dpi)?;
    let lparam = ((((window.state().layout.rect.height - 1.0) * scale) as i32) << 16 | 20) as isize;
    unsafe {
        let _ = PostMessageW(Some(window.hwnd), WM_LBUTTONDOWN, WPARAM(0), LPARAM(lparam));
    }
    window.pump();
    events.extend(window.take_events());
    events.extend(window.owner_events());
    let _ = window.close();

    // ⑦ 失败注入：极小工作区必须在建窗前拒绝，且不留窗口。
    let tiny = PixelRect::new(work_px.left, work_px.top, work_px.left + 60, work_px.top + 40);
    let rejected = match open_state(&menu_entries(), anchor, &style, Rect::new(0.0, 0.0, 10.0, 10.0))
        .and_then(|state| MenuWindow::open(state, style, colors, &mut painter, &mut devices, tiny, dpi))
    {
        Ok(window) =>
        {
            let _ = window.close();
            "竟然打开了（不符合预期）".to_string()
        }
        Err(error) => format!("已拒绝：{error}"),
    };
    events.push(format!("[script] 极小工作区打开注入 -> {rejected}"));

    let residual_windows = count_menu_windows();
    let foreground_after = unsafe { GetForegroundWindow() }.0 as i64;
    events.push(format!("foreground after close {foreground_after} (unchanged={})", foreground_after == foreground_before));
    let _ = apartment;

    Ok(MenuReport {
        pid: std::process::id(),
        monitors: monitors.len(),
        style_ex: format!("0x{ex_style:08X}"),
        style: format!("0x{window_style:08X}"),
        foreground_before,
        foreground_while_open,
        foreground_unchanged_while_open,
        layout_cases,
        events,
        activated,
        residual_windows,
        exit_code: 0,
        notes: vec![
            "诊断期菜单窗口用 WS_EX_NOACTIVATE：键盘靠定向消息投递（与 t44/t45 同源的 PostMessage→WndProc 链路）；ADR-0040 的正式弹层需要键盘，不设该位，两者差异见记录".to_string(),
            "勾选列按旧基线只画 ✓（不画占位图标方块）；resources/ 的菜单图标尚未接入".to_string(),
            "未接真实桌面、未接真实输入路由；多屏/混合 DPI、IME、无障碍未验证".to_string(),
        ],
    })
}

/// 一组示例菜单项（分组、危险项与分隔线各一处，用来验证排版规则）。
pub(super) fn menu_entries() -> Vec<MenuEntry>
{
    vec![
        MenuEntry::item("detail", "查看详情"),
        MenuEntry::item("api", "切换 API"),
        MenuEntry::item("city", "选择城市"),
        MenuEntry::Separator,
        MenuEntry::item("pin", "固定显示模式"),
        MenuEntry::item("mode", "切换显示模式"),
        MenuEntry::Separator,
        MenuEntry::danger("remove", "移除"),
    ]
}

/// 统计本进程仍存活的菜单窗口数量。
pub(super) fn count_menu_windows() -> usize
{
    use std::sync::atomic::{AtomicUsize, Ordering};
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    COUNT.store(0, Ordering::SeqCst);
    unsafe extern "system" fn callback(hwnd: HWND, _lparam: LPARAM) -> windows::core::BOOL
    {
        let mut name = [0u16; 64];
        let length = unsafe { GetClassNameW(hwnd, &mut name) };
        if String::from_utf16_lossy(&name[..length.max(0) as usize]) == "DesktopToolsNativeMenu"
        {
            COUNT.fetch_add(1, Ordering::SeqCst);
        }
        windows::core::BOOL(1)
    }
    unsafe {
        let _ = EnumWindows(Some(callback), LPARAM(0));
    }
    COUNT.load(Ordering::SeqCst)
}

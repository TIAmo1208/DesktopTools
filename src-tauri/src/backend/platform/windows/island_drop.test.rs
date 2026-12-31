use super::*;

/// Enter 的事实、效果来自同一份最新协商；当前不允许时显示 reject，但不能关闭后续 Over/Drop 的接收资格。
#[test]
fn enter_reports_current_negotiated_effect_and_never_leaves_source_without_an_effect()
{
    for effect in [DROPEFFECT_COPY, DROPEFFECT_MOVE, DROPEFFECT_LINK]
    {
        let decision = island_enter_decision(false, true, true, DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK, Some(effect));
        assert_eq!(decision.effect, effect);
        assert_eq!(decision.fact, Some(IslandDropFact { active: true, kind: IslandDropKind::Collect }));
    }
    for choice in [None, Some(DROPEFFECT_NONE)]
    {
        let decision = island_enter_decision(false, true, true, DROPEFFECT_MOVE, choice);
        assert_ne!(decision.effect, DROPEFFECT_NONE, "Enter 必须给 OS 有效效果以继续会话");
        assert_eq!(decision.effect, DROPEFFECT_MOVE);
        assert_eq!(decision.fact, Some(IslandDropFact { active: true, kind: IslandDropKind::Reject }));
    }
    let unsupported = island_enter_decision(false, false, true, DROPEFFECT_MOVE | DROPEFFECT_LINK, None);
    assert_eq!(unsupported.effect, DROPEFFECT_LINK, "不可接收时沿用源允许效果");
    assert_eq!(unsupported.fact, Some(IslandDropFact { active: true, kind: IslandDropKind::Reject }));
}

/// 显示区域之外（展开态透明列）不进入接收路径、不发事实，效果仍非 NONE 以维持 OS 会话。
#[test]
fn outside_display_never_starts_receiving()
{
    for (collectable, allowed) in [(true, DROPEFFECT_COPY), (true, DROPEFFECT_MOVE), (false, DROPEFFECT_LINK)]
    {
        let decision = island_enter_decision(false, collectable, false, allowed, None);
        assert_ne!(decision.effect, DROPEFFECT_NONE, "透明列也要保持 OS 会话：{allowed:?}");
        assert_eq!(decision.fact, None, "透明列不发接收事实");
    }
}

/// reject 的进入效果优先用源允许的复制，其次链接、移动；源没声明任何效果时仍返回复制。
#[test]
fn reject_enter_effect_follows_source_allowed_effects()
{
    assert_eq!(reject_effect(DROPEFFECT_COPY | DROPEFFECT_MOVE), DROPEFFECT_COPY);
    assert_eq!(reject_effect(DROPEFFECT_LINK | DROPEFFECT_MOVE), DROPEFFECT_LINK);
    assert_eq!(reject_effect(DROPEFFECT_MOVE), DROPEFFECT_MOVE);
    assert_eq!(reject_effect(DROPEFFECT_NONE), DROPEFFECT_COPY);
}

/// 右键拖入直接拒绝，不进入接收路径也不发事件。
#[test]
fn right_button_drag_is_rejected_without_fact()
{
    for (collectable, effect) in [(true, DROPEFFECT_COPY), (true, DROPEFFECT_MOVE), (false, DROPEFFECT_LINK)]
    {
        let decision = island_enter_decision(true, collectable, true, DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK, Some(effect));
        assert_eq!(decision.effect, DROPEFFECT_NONE);
        assert_eq!(decision.fact, None);
    }
}

/// 拖动反馈必须与真实落盘方式一致，不能默认移动却显示复制。
#[test]
fn collect_hint_matches_effect()
{
    use windows::Win32::UI::Shell::{DROPIMAGE_COPY, DROPIMAGE_LINK, DROPIMAGE_MOVE};
    assert_eq!(collect_hint(DROPEFFECT_COPY), (DROPIMAGE_COPY, "复制到收集箱"));
    assert_eq!(collect_hint(DROPEFFECT_MOVE), (DROPIMAGE_MOVE, "移动到收集箱"));
    assert_eq!(collect_hint(DROPEFFECT_LINK), (DROPIMAGE_LINK, "链接到收集箱"));
}

/// 离开与放下补发 inactive 并沿用进入类型；右键路径（未进入接收路径）不发事件。
#[test]
fn leave_reports_inactive_only_after_engagement()
{
    assert_eq!(island_leave_decision(Some(IslandDropKind::Collect)), Some(IslandDropFact { active: false, kind: IslandDropKind::Collect }));
    assert_eq!(island_leave_decision(Some(IslandDropKind::Reject)), Some(IslandDropFact { active: false, kind: IslandDropKind::Reject }));
    assert_eq!(island_leave_decision(None), None);
}

/// 事件载荷是带类型事实：active 为布尔，kind 只有 collect 与 reject。
#[test]
fn drop_fact_payload_is_typed()
{
    assert_eq!(serde_json::to_value(IslandDropFact { active: true, kind: IslandDropKind::Collect }).unwrap(), serde_json::json!({ "active": true, "kind": "collect" }));
    assert_eq!(serde_json::to_value(IslandDropFact { active: false, kind: IslandDropKind::Reject }).unwrap(), serde_json::json!({ "active": false, "kind": "reject" }));
    let kinds = serde_json::to_value([IslandDropKind::Collect, IslandDropKind::Reject]).unwrap();
    assert_eq!(kinds, serde_json::json!(["collect", "reject"]));
}

/// 音乐投放本轮不实现：投放目标与端口都没有音乐类型或音乐导入路径。
#[test]
fn music_drop_is_not_implemented()
{
    let target = include_str!("island_drop.rs"); // 核对实际编译源码，不只凭测试意图。
    assert!(!target.contains("Music"));
    assert!(!target.to_lowercase().contains("music"));
    assert!(!include_str!("../../drop_bridge.rs").to_lowercase().contains("music"));
}

/// 回归：真实注册的浮岛目标拒绝收集来源的 Enter/Over/Drop 且不调用收入；外部文件仍按复制收入。
#[test]
fn collect_origin_is_rejected_by_real_island_target()
{
    use crate::backend::drop_bridge::{IslandDropFact, IslandDropPort};
    use crate::backend::features::collect::{IncomingContent, ReceiveResult};
    use std::sync::{Arc, atomic::{AtomicUsize, Ordering}};
    use windows::Win32::Foundation::POINTL;
    use windows::Win32::System::Ole::{OleInitialize, OleUninitialize};
    use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE, WINDOW_EX_STYLE};
    use windows::core::w;
    struct Port
    {
        received: Arc<AtomicUsize>,
        facts: Arc<AtomicUsize>,
    }
    impl IslandDropPort for Port
    {
        fn collect_accepting(&self) -> bool { true }
        fn collect_default_mode(&self) -> String { "copy".into() }
        fn island_drop_fact(&self, _fact: IslandDropFact) { self.facts.fetch_add(1, Ordering::SeqCst); }
        fn receive_collect(&self, content: IncomingContent, mode: String, names: Option<Vec<String>>) -> Result<ReceiveResult, String>
        {
            self.received.fetch_add(1, Ordering::SeqCst);
            assert_eq!(mode, "copy");
            assert!(names.is_none(), "浮岛不得把收集来源交给内部复制");
            match content
            {
                IncomingContent::Files(paths) if paths.len() == 1 => Ok(ReceiveResult { processed: 1, ..Default::default() }),
                _ => Err("unexpected".into()),
            }
        }
        fn report_error(&self, _error: String) {}
    }
    let _serial = crate::backend::platform::windows::drag_test_lock();
    unsafe { OleInitialize(None) }.unwrap();
    let root = std::env::temp_dir().join(format!("desktop-tools-island-origin-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
    std::fs::create_dir_all(&root).unwrap();
    let note = root.join("note.md");
    std::fs::write(&note, "# 正文").unwrap();
    let path = note.to_string_lossy().into_owned();
    let data = crate::backend::platform::windows::collect_data_object(std::slice::from_ref(&path), "正文").expect("收集数据对象应可创建");
    let hwnd = unsafe { CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!(""), Default::default(), 0, 0, 8, 8, Some(HWND_MESSAGE), None, None, None) }.expect("测试消息窗应可创建");
    let received = Arc::new(AtomicUsize::new(0));
    let facts = Arc::new(AtomicUsize::new(0));
    let targets = register_with_hit_test(hwnd, Arc::new(Port { received: Arc::clone(&received), facts: Arc::clone(&facts) }), Rc::new(|_, _| true)).expect("浮岛目标应可注册");
    let target = targets.target_for(hwnd).expect("应取得注册的 IDropTarget");
    let point = POINTL { x: 4, y: 4 };
    let keys = windows::Win32::System::SystemServices::MODIFIERKEYS_FLAGS(0);
    let allowed = DROPEFFECT_COPY | DROPEFFECT_MOVE;
    {
        let _origin = drop_target::SourceDragGuard::register(&data, &["note.md".into()], crate::contracts::WorkspacePoint { left: 0., top: 0. }, false, Some(vec!["note.md".into()]), None).unwrap();
        let mut effect = allowed;
        unsafe { target.DragEnter(&data, keys, point, &mut effect).unwrap() };
        assert_eq!(effect, DROPEFFECT_NONE, "收集来源 Enter 必须拒绝");
        effect = allowed;
        unsafe { target.DragOver(keys, point, &mut effect).unwrap() };
        assert_eq!(effect, DROPEFFECT_NONE, "收集来源 Over 必须拒绝");
        effect = allowed;
        unsafe { target.Drop(&data, keys, point, &mut effect).unwrap() };
        assert_eq!(effect, DROPEFFECT_NONE, "收集来源 Drop 必须拒绝");
        unsafe { target.DragLeave().unwrap() };
        assert_eq!((received.load(Ordering::SeqCst), facts.load(Ordering::SeqCst)), (0, 0), "收集来源不得发事实或调用收入");
    }
    // 无源登记的同格式外部文件仍进入只复制接收态，Drop 只调用一次外部收入。
    let mut effect = allowed;
    unsafe { target.DragEnter(&data, keys, point, &mut effect).unwrap() };
    assert_eq!(effect, DROPEFFECT_COPY, "外部文件仍应被接收");
    effect = allowed;
    unsafe { target.DragOver(keys, point, &mut effect).unwrap() };
    assert_eq!(effect, DROPEFFECT_COPY);
    effect = allowed;
    unsafe { target.Drop(&data, keys, point, &mut effect).unwrap() };
    assert_eq!(effect, DROPEFFECT_COPY, "外部文件 Drop 仍应收入");
    assert_eq!(received.load(Ordering::SeqCst), 1, "外部文件只调用一次收入");
    unsafe { target.DragLeave().unwrap() };
    drop(target);
    drop(targets);
    drop(data);
    unsafe { let _ = DestroyWindow(hwnd); OleUninitialize(); }
    std::fs::remove_file(&note).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
}

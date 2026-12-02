use super::*;

#[test]
fn diagnostic_projection_rejects_ambiguous_or_offscreen_layout()
{
    let bounds = serde_json::json!({"left":0,"top":0,"width":200,"height":90});
    let tiles: Vec<_> = ["official.local-clock", "official.weather", "official.collect-box"].into_iter().map(|id| serde_json::json!({"instanceId":id,"componentId":id,"monitorId":"old","bounds":bounds,"stateVersion":1,"state":{}})).collect();
    let mut scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({"schemaVersion":1,"revision":1,"fences":[],"components":tiles,"unclassifiedItems":[]})).unwrap();
    let m = crate::contracts::DesktopHostMonitor { id: "new".into(), name: "display".into(), primary: true, x: 0, y: 0, width: 300, height: 190, work_x: 0, work_y: 0, work_width: 300, work_height: 190, dpi: 96, scale_factor: 1. };
    let one = std::slice::from_ref(&m);
    assert!(single_screen_projection(&scene, one).is_some());
    assert!(single_screen_projection(&scene, &[m.clone(), m.clone()]).is_none());
    scene.components[0].bounds.left = 250.;
    assert!(single_screen_projection(&scene, one).is_none());
    scene.components[0].bounds.left = 0.;
    scene.components[0].monitor_id = "elsewhere".into();
    assert!(single_screen_projection(&scene, one).is_none());
    scene.components.remove(0);
    assert!(single_screen_projection(&scene, one).is_none());
}
#[test]
fn clock_matches_shared_intl_fixture()
{
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Case
    {
        name: String,
        ms: Option<i64>,
        hour12: bool,
        seconds: bool,
        zone: String,
        expected: String,
    }
    let cases: Vec<Case> = serde_json::from_str(include_str!("../../../../../../src/features/tile-content/clock/clockText.golden.json")).unwrap();
    for c in cases
    {
        let zone = c.zone.parse::<chrono_tz::Tz>().unwrap();
        assert_eq!(clock_text(c.ms, &zone, c.hour12, c.seconds), c.expected, "{}", c.name);
    }
}
/// 时钟：绘制读当前文本（20px、居中、等宽数字指令），刷新接口按偏好重算并在文本变化时回报。
#[test]
fn clock_draws_current_text_and_refreshes()
{
    let content = Content { clock: "10:00".to_string().into(), weather: HashMap::new(), collect: Vec::new(), collect_names: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    let mut list = DrawList::new();
    content.draw(&mut list, "official.local-clock", "id", Rect::new(0., 0., 200., 120.), 28., Color::TRANSPARENT);
    let shown = list.commands().iter().any(|command| matches!(command, DrawCommand::TabularCaption { text, size, .. } if text == "10:00" && (*size - 20.).abs() < 0.01));
    assert!(shown, "应画出当前时钟文本且字号 20：{:?}", list.commands());
    assert!(content.update_clock(&ApplicationPreferences::default()), "真实时间与测试文本不同，刷新应回报变化");
}

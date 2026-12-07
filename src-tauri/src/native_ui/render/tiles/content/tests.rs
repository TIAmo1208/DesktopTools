use super::*;

#[test]
fn debug_tile_draws_visible_workspace_counts()
{
    let data = Content { debug: (11, 2, 3, 4), ..Default::default() };
    let mut list = DrawList::new();
    let area=Rect::new(0.,0.,260.,160.);
    data.draw_debug_host(&mut list,area,"fixture",Color(0xffffffff),"TEST-A",144,true);
    let captions: Vec<_> = list.commands().iter().filter_map(|command| if let DrawCommand::Caption { text, .. } = command { Some(text.as_str()) } else { None }).collect();
    for label in ["TEST-A · DPI 144","原生 Direct2D","未归类项目","2 个","3 个 · 布局修订 11","退出应用"]{assert!(captions.contains(&label));}
    assert_eq!(data.debug_control_at("fixture",area,true,(20.,120.)).as_deref(),Some("debug-toast-info"));
    assert!(data.scroll_debug("fixture",area,true,1000.));assert_eq!(data.debug_control_at("fixture",area,true,(20.,150.)).as_deref(),Some("debug-exit"));
    let notices=debug_notifications("debug-toast-all");assert_eq!(notices.iter().map(|n|n.duration_ms).collect::<Vec<_>>(),[1000,5000,2000,8000,12000]);assert_eq!(notices[4].loading,Some(true));assert!(notices.iter().all(|n|n.dedupe_key.is_none()));
}

/// 音乐滑过上一首/下一首只画对应按钮；过期会话、禁用与移出均不留下高亮。
#[test]
fn music_hover_tracks_only_the_enabled_button_in_the_current_session(){
    let mut content=Content::default();content.music.has_session=true;content.music.enabled=[true,true,false];content.music_session="s".into();
    let rects=[Rect::new(0.,0.,24.,24.),Rect::new(30.,0.,24.,24.),Rect::new(60.,0.,24.,24.)];
    for (control,want) in [(Some("music:previous:s"),Some(rects[0])),(Some("music:play:s"),Some(rects[1])),(Some("music:next:s"),None),(Some("music:play:old"),None),(None,None)] {
        content.set_hover("id",control);let mut list=DrawList::new();content.draw_music_feedback(&mut list,"id",rects,Color(0xffffffff));
        let ink=list.commands().iter().find_map(|cmd|match cmd{DrawCommand::FillRoundRect{rect,..}=>Some(*rect),_=>None}); assert_eq!(ink,want);
    }
}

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
    let content = Content { clock: "10:00".to_string().into(), weather: HashMap::new(), collect: Vec::new(), collect_meta: Vec::new(), collect_note: None, collect_image_width: 78., ..Default::default() };
    let mut list = DrawList::new();
    content.draw(&mut list, "official.local-clock", "id", Rect::new(0., 0., 200., 120.), 28., Color::TRANSPARENT);
    let shown = list.commands().iter().any(|command| matches!(command, DrawCommand::TabularCaption { text, size, .. } if text == "10:00" && (*size - 20.).abs() < 0.01));
    assert!(shown, "应画出当前时钟文本且字号 20：{:?}", list.commands());
    assert!(content.update_clock(&ApplicationPreferences::default()), "真实时间与测试文本不同，刷新应回报变化");
}

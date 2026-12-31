//! 固定绘制事实，比较旧的直接内容操作与会话命令，不执行 Win32 捕获。

use super::*;
use crate::native_ui::render::{
    content::geometry_content,
    geometry::{DpiScale, PixelRect},
    geometry_dump::keys,
    workspace_scene::{scene_blocks, scene_hits},
};
use serde_json::json;

const INSTANCE: &str = "fixture";
const MONITOR: &str = "A";

/// 取真实装配的命中、布局和内容，不读磁盘或创建窗口。
struct Fixture
{
    scene: WorkspaceSnapshot,
    prefs: ApplicationPreferences,
    desktop: HostGeometry,
    hits: HitScene,
}

impl Fixture
{
    fn new(component: &str, width: u32, height: u32) -> Self
    {
        let scene = serde_json::from_value(json!({
            "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
            "components": [{ "instanceId": INSTANCE, "componentId": component, "monitorId": MONITOR,
                "bounds": { "left": 40, "top": 40, "width": width, "height": height }, "stateVersion": 1, "state": {} }],
            "tileAppearances": { "component:fixture": { "titleMode": "fixed", "buttonMode": "hover", "collapsed": false, "autoExpand": false } }
        }))
        .expect("控件样例场景");
        let prefs = ApplicationPreferences { collect_enabled: true, weather_enabled: true, font_size: 13, ..Default::default() };
        let desktop = HostGeometry::for_work_area(PixelRect::from_xywh(0, 0, 900, 600), DpiScale::new(96));
        let hits = HitScene::new(scene_hits(&scene, &prefs, MONITOR, desktop, None, None, &crate::native_ui::render::ui_params::UiParams::load(&prefs)), None);
        Self { scene, prefs, desktop, hits }
    }

    fn content_box(&self) -> Rect { component_content_box(&self.scene, &self.prefs, MONITOR, self.desktop, INSTANCE).expect("组件内容盒") }

    /// 走与常驻宿主相同的事件入口；拖动依靠抓取记录，不依赖当前命中。
    fn step(&self, desktop: &DesktopSession, surface: &mut SurfaceSession, input: ControlInput, point_dip: (f32, f32)) -> Vec<Command>
    {
        let top = if matches!(input, ControlInput::Drag) { None } else { self.hits.hit(point_dip.0, point_dip.1) };
        let view = ControlView { scene: &self.scene, prefs: &self.prefs, monitor: MONITOR, desktop: self.desktop, point_dip, top: top.as_ref(), music_buttons: None, titles: None };
        let (outcome, commands) = desktop.step(surface, &SurfaceEvent::Control { input, view });
        assert_eq!(outcome, StepOutcome::FallThrough);
        commands
    }

    /// 旧路径的控件命中直接走场景布局，而不经过会话。
    fn old_control(&self, content: &Content, point: (f32, f32)) -> Option<String> { component_control_at(&self.scene, &self.prefs, self.desktop, &self.scene.components[0], content, None, point) }
}

fn center(rect: Rect) -> (f32, f32) { (rect.x + rect.width / 2., rect.y + rect.height / 2.) }

#[test]
fn collect_button_thumb_drag_and_wheel_preserve_old_effects()
{
    let fixture = Fixture::new("official.collect-box", 420, 220);
    let new_content = || geometry_content("collect-box", "展开", INSTANCE).unwrap();
    let old = new_content();
    let desktop = DesktopSession { content: Some(new_content()) };
    let content = desktop.content.as_ref().unwrap();
    let mut surface = SurfaceSession::default();
    let mut other_surface = SurfaceSession::default();

    // 以绘制中的折叠盒命中按钮；按下不清悬停、不额外捕获。
    let blocks = scene_blocks(&fixture.scene, &fixture.prefs, MONITOR, fixture.desktop, Some(&old), None, None, None, None, &crate::native_ui::render::ui_params::UiParams::load(&fixture.prefs));
    let button = blocks.iter().find(|block| block.id == INSTANCE).unwrap().list.boxes().iter().find(|(key, _, _)| *key == keys::FRAME_HEADER_COLLAPSE).map(|(_, rect, _)| center(*rect)).unwrap();
    let pressed = fixture.old_control(&old, button).expect("旧折叠命中");
    assert_eq!(pressed, "collect-collapse");
    for content in [&old, content]
    {
        content.set_hover(INSTANCE, Some("collect-sort"));
    }
    old.set_pressed(INSTANCE, Some(&pressed));
    assert_eq!(fixture.step(&desktop, &mut surface, ControlInput::Down, button), [Command::Invalidate]);
    assert_eq!(content.hover_press(INSTANCE), old.hover_press(INSTANCE));
    assert_eq!(surface.pressed_control, Some((INSTANCE.into(), pressed)));
    assert!(surface.scroll_drag.is_none());

    // 旧路径：滑块内按下保留相对偏移，升为拖动后才更新滚动。副作用基线为再捕获，然后标脏。
    let list = collect_bands(fixture.content_box()).0;
    let (_, thumb) = old.collect_scrollbar(list, INSTANCE).expect("样例应溢出");
    let point = center(thumb);
    assert_eq!(fixture.old_control(&old, point).as_deref(), Some("scrollbar"));
    old.set_pressed(INSTANCE, Some("scrollbar"));
    assert_eq!(fixture.step(&desktop, &mut surface, ControlInput::Down, point), [Command::Window(WindowCommand::Capture), Command::Invalidate]);
    let grab = point.1 - thumb.y;
    assert_eq!(surface.scroll_drag, Some((INSTANCE.into(), grab)));
    assert!(other_surface.scroll_drag.is_none());
    assert_eq!(content.hover_press(INSTANCE), old.hover_press(INSTANCE));
    assert_eq!(content.collect_scroll(INSTANCE), 0.);
    let drag_to = (point.0, point.1 + 20.);
    let max = old.collect_scroll_max(list, INSTANCE);
    old.set_collect_scroll(INSTANCE, collect_scroll_from_pointer(list, max, drag_to.1, grab));
    assert_eq!(fixture.step(&desktop, &mut surface, ControlInput::Drag, drag_to), [Command::Invalidate]);
    assert_eq!(content.collect_scroll(INSTANCE), old.collect_scroll(INSTANCE));

    // 另一屏的会话不接管握持点；同一内容的滚动仍以旧的每格 48 DIP 为准。
    let scrolled = old.collect_scroll(INSTANCE);
    old.set_collect_scroll(INSTANCE, (scrolled - 48.).max(0.));
    assert_eq!(fixture.step(&desktop, &mut other_surface, ControlInput::Wheel(120), center(list)), [Command::Invalidate]);
    assert_eq!(content.collect_scroll(INSTANCE), old.collect_scroll(INSTANCE));
    assert_eq!(fixture.step(&desktop, &mut surface, ControlInput::Wheel(120), button), []);
    assert_eq!(content.collect_scroll(INSTANCE), old.collect_scroll(INSTANCE));
}

#[test]
fn weather_thumb_drag_and_wheel_preserve_old_effects()
{
    let fixture = Fixture::new("official.weather", 449, 182);
    let new_content = || geometry_content("weather", "就绪", INSTANCE).unwrap();
    let old = new_content();
    let desktop = DesktopSession { content: Some(new_content()) };
    let content = desktop.content.as_ref().unwrap();
    let mut surface = SurfaceSession::default();
    let area = fixture.content_box();
    let (track, thumb) = old.weather_scrollbar(INSTANCE, area).expect("24 小时应溢出");
    let point = center(thumb);
    assert_eq!(fixture.old_control(&old, point).as_deref(), Some("weather-scrollbar"));
    old.set_pressed(INSTANCE, Some("weather-scrollbar"));
    let grab = weather_bar_grab(track, thumb, point);
    old.set_weather_scroll_fraction(INSTANCE, area, weather_bar_fraction(track, thumb, point.0, grab));
    assert_eq!(fixture.step(&desktop, &mut surface, ControlInput::Down, point), [Command::Window(WindowCommand::Capture), Command::Invalidate]);
    assert_eq!(surface.scroll_drag, Some((INSTANCE.into(), grab)));
    assert_eq!(content.hover_press(INSTANCE), old.hover_press(INSTANCE));
    assert_eq!(content.weather_scrollbar(INSTANCE, area), old.weather_scrollbar(INSTANCE, area));

    let drag_to = (point.0 + 40., point.1);
    old.set_weather_scroll_fraction(INSTANCE, area, weather_bar_fraction(track, thumb, drag_to.0, grab));
    assert_eq!(fixture.step(&desktop, &mut surface, ControlInput::Drag, drag_to), [Command::Invalidate]);
    assert_eq!(content.weather_scrollbar(INSTANCE, area), old.weather_scrollbar(INSTANCE, area));

    // 小时模块内的滚轮直接平移内容，不重新捕获。
    let wheel_point = (point.0, track.y - 1.);
    assert!(area.contains(wheel_point.0, wheel_point.1));
    assert!(old.weather_hourly_contains(INSTANCE, area, wheel_point));
    assert!(old.scroll_weather(INSTANCE, area, 48.));
    assert_eq!(fixture.step(&desktop, &mut surface, ControlInput::Wheel(-120), wheel_point), [Command::Invalidate]);
    assert_eq!(content.weather_scrollbar(INSTANCE, area), old.weather_scrollbar(INSTANCE, area));
}

#[test]
fn weather_track_grab_centers_thumb_before_recapture()
{
    let fixture = Fixture::new("official.weather", 449, 182);
    let desktop = DesktopSession { content: Some(geometry_content("weather", "就绪", INSTANCE).unwrap()) };
    let content = desktop.content.as_ref().unwrap();
    let mut surface = SurfaceSession::default();
    let area = fixture.content_box();
    let (track, thumb) = content.weather_scrollbar(INSTANCE, area).unwrap();
    let point = (track.right() - 1., center(track).1);
    assert!(!thumb.contains(point.0, point.1));
    assert_eq!(fixture.old_control(content, point).as_deref(), Some("weather-scrollbar"));
    assert_eq!(fixture.step(&desktop, &mut surface, ControlInput::Down, point), [Command::Window(WindowCommand::Capture), Command::Invalidate]);
    assert_eq!(surface.scroll_drag, Some((INSTANCE.into(), thumb.width / 2.)));
    let (_, moved) = content.weather_scrollbar(INSTANCE, area).unwrap();
    assert!((moved.right() - track.right()).abs() < 0.01, "空轨道点击先将滑块移到轨道右端");
}

#[test]
fn covered_component_neither_presses_nor_scrolls()
{
    use crate::native_ui::render::input::HitEntry;
    let mut fixture = Fixture::new("official.collect-box", 420, 220);
    let desktop = DesktopSession { content: Some(geometry_content("collect-box", "展开", INSTANCE).unwrap()) };
    let content = desktop.content.as_ref().unwrap();
    let mut surface = SurfaceSession::default();
    let area = fixture.content_box();
    let (_, thumb) = content.collect_scrollbar(collect_bands(area).0, INSTANCE).unwrap();
    let point = center(thumb);
    assert_eq!(fixture.old_control(content, point).as_deref(), Some("scrollbar"));
    let mut entries = scene_hits(&fixture.scene, &fixture.prefs, MONITOR, fixture.desktop, None, None, &crate::native_ui::render::ui_params::UiParams::load(&fixture.prefs));
    entries.push(HitEntry::new("cover", TargetKind::Fence, area, 0., vec![], 50, 100, None));
    fixture.hits = HitScene::new(entries, None);
    assert_eq!(fixture.hits.hit(point.0, point.1).unwrap().id, "cover");
    assert_eq!(fixture.step(&desktop, &mut surface, ControlInput::Down, point), []);
    assert_eq!(fixture.step(&desktop, &mut surface, ControlInput::Wheel(-120), point), []);
    assert!(surface.pressed_control.is_none() && surface.scroll_drag.is_none());
    assert_eq!(content.collect_scroll(INSTANCE), 0.);
    assert_eq!(content.hover_press(INSTANCE), (None, None));
}

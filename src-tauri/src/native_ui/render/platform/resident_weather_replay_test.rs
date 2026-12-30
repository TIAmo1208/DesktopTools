//! 真实天气投影、后台内容合并与图元输出；只替换时间顺序，不读个人缓存。
use super::{remember_weather_batch, replay_after_reload};
use crate::{
    contracts::WorkspaceSnapshot,
    native_ui::render::{
        content::{Content, RELOAD_WEATHER},
        draw::{Color, DrawCommand, DrawList, Rect},
    },
};
use serde_json::{Value, json};
use std::sync::Arc;

fn forecast(city: &str, temp: i32) -> Arc<Value> { Arc::new(json!({"source":"foreca","city":{"id":city,"name":city,"adm1":"","adm2":"","country":"","lat":"0","lon":"0","tz":"UTC","fxLink":""},"current":{"temperature":{"value":temp},"condition":{"text":"晴"}}})) }
fn temperatures(c: &Content, id: &str) -> Vec<String>
{
    let mut l = DrawList::new();
    c.draw_with_params(&mut l, "official.weather", id, Rect::new(0., 0., 454., 372.), 28., Color(0xffffffff), &crate::native_ui::render::ui_params::UiParams::baseline(), &crate::native_ui::render::theme::RowStyle::default(), &mut Default::default(), std::time::Instant::now());
    l.commands()
        .iter()
        .filter_map(|cmd| match cmd
        {
            DrawCommand::Caption { text, .. } if text.ends_with('°') => Some(text.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn desktop_weather_draws_latest_bound_values_across_old_and_new_reload_batches()
{
    let tile = |id: &str, city: &str| json!({"instanceId":id,"componentId":"official.weather","monitorId":"fixture","bounds":{"left":0,"top":0,"width":454,"height":372},"stateVersion":1,"state":{"weatherSource":"foreca","weatherCityId":city}});
    let mut scene: WorkspaceSnapshot = serde_json::from_value(json!({"schemaVersion":1,"revision":1,"fences":[],"unclassifiedItems":[],"components":[tile("left","A"),tile("right","B")]})).unwrap();
    let mut content = Content::default();
    let mut old = Content::default();
    let mut slot = None;
    for v in [forecast("A", 1), forecast("B", 2)]
    {
        old.apply_weather_event(&scene, 13, &v);
        content.apply_weather_event(&scene, 13, &v);
    }
    // 三次独立主循环，不能把它们当成一个 Vec 预先传入。
    for v in [forecast("A", 11), forecast("B", 21), forecast("A", 12)]
    {
        assert!(content.apply_weather_event(&scene, 13, &v));
        remember_weather_batch(&mut slot, 7, std::slice::from_ref(&v));
    }
    content.merge_kinds(&mut old, RELOAD_WEATHER);
    for v in replay_after_reload(slot.take(), Some(7)).unwrap().into_values()
    {
        content.apply_weather_event(&scene, 13, &v);
    }
    assert_eq!(temperatures(&content, "left"), ["12°"]);
    assert_eq!(temperatures(&content, "right"), ["21°"]);
    // R8 新配置结果：A 已没有可用预报，B 有更新。不能重贴 R7 的 A2/B1。
    let mut fresh = Content::default();
    fresh.apply_weather_event(&scene, 13, &forecast("B", 22));
    content.merge_kinds(&mut fresh, RELOAD_WEATHER);
    assert!(replay_after_reload(slot.take(), Some(8)).is_none());
    assert!(temperatures(&content, "left").is_empty());
    assert_eq!(temperatures(&content, "right"), ["22°"]);
    // 当前读批中原先绑定 A，读返回时已经换 B。以采用时 scene 复核，不能按旧快照重贴 A。
    remember_weather_batch(&mut slot, 9, &[forecast("A", 99)]);
    scene.components[0].state["weatherCityId"] = json!("B");
    let mut rebound = Content::default();
    rebound.apply_weather_event(&scene, 13, &forecast("B", 23));
    content.merge_kinds(&mut rebound, RELOAD_WEATHER);
    for v in replay_after_reload(slot.take(), Some(9)).unwrap().into_values()
    {
        assert!(!content.apply_weather_event(&scene, 13, &v));
    }
    assert_eq!(temperatures(&content, "left"), ["23°"]);
    assert_eq!(temperatures(&content, "right"), ["23°"]);
    eprintln!("desktop_weather_draw R7=A12/B21; R8=no-A/B22; rebound=B23/B23 (old A99 rejected)");
}

/// 完整源格几何与可点击的可见交集不是同一框。用生产装配/命中与物理指针验证相对偏移。
#[test]
fn item_drag_offset_uses_full_source_row_even_when_clipped_at_both_dpis()
{
    use crate::native_ui::render::{
        geometry::{DpiScale, HostGeometry, PixelRect},
        input::HitScene,
        workspace_scene::{scene_blocks, scene_hits},
    };
    let scene: WorkspaceSnapshot = serde_json::from_value(json!({"schemaVersion":1,"revision":1,"components":[],"unclassifiedItems":[],"fences":[{"id":"fence","title":"样本","monitorId":"A","bounds":{"left":50,"top":30,"width":320,"height":260},"members":["row","other","filler2","filler3","filler4","filler5","filler6","filler7","filler8","filler9","filler10","filler11"],"layoutMode":"tile","scrollTop":24,"collapsed":false,"lastExpandedHeight":260,"zIndex":1}]})).unwrap();
    let prefs = crate::contracts::settings::ApplicationPreferences::default();
    for dpi in [96, 144]
    {
        let scale = DpiScale::new(dpi);
        let work = PixelRect::from_xywh(1200, 60, 1200, 850);
        let geometry = HostGeometry::for_work_area(work, scale);
        let blocks = scene_blocks(&scene, &prefs, "A", geometry, None, None, None, None, None, &crate::native_ui::render::ui_params::UiParams::load(&prefs));
        let full = blocks.iter().flat_map(|b| &b.members).find(|(id, _)| id == "row").unwrap().1;
        let hits = HitScene::new(scene_hits(&scene, &prefs, "A", geometry, None, None, &crate::native_ui::render::ui_params::UiParams::load(&prefs)), None);
        let visible = hits.entries().into_iter().flat_map(|e| &e.members).find(|(id, _)| id == "row").unwrap().1;
        assert!(visible.y > full.y, "必须是部分裁剪样本：{full:?} {visible:?}");
        assert!(!matches!(hits.hit(visible.x + 10., visible.y - 1.).map(|h| h.region), Some(crate::native_ui::render::input::HitRegion::Member(_))), "保留原框不能扩大被裁掉的命中区域");
        let (px, py) = scale.dip_point_to_px(visible.x + 10., visible.y + 6.);
        assert!(matches!(hits.hit_physical(px+1200,py+60,work,scale).unwrap().region,crate::native_ui::render::input::HitRegion::Member(ref id) if id=="row"));
        let press = (scale.px_to_dip(px), scale.px_to_dip(py));
        let hit = hits.hit(press.0, press.1).unwrap();
        let other = blocks.iter().flat_map(|b| &b.members).find(|(id, _)| id == "other").unwrap().1;
        let mut selection = crate::native_ui::render::input::Selection::default();
        let second = crate::native_ui::render::input::Hit { region: crate::native_ui::render::input::HitRegion::Member("other".into()), ..hit.clone() };
        selection.click(&hits, Some(&second), false, false);
        selection.click(&hits, Some(&hit), true, false);
        let (_, frozen) = crate::native_ui::render::input::select_and_press(&hits, &mut selection, Some(&hit), press, false, false);
        let frozen = frozen.unwrap();
        assert!(frozen.collapse_on_release);
        assert_eq!(frozen.items, ["row", "other"]);
        assert_eq!(frozen.positions.unwrap().iter().map(|p| (p.left, p.top)).collect::<Vec<_>>(), [(f64::from(full.x), f64::from(full.y)), (f64::from(other.x), f64::from(other.y))]);
        let offset = (frozen.grab.left, frozen.grab.top);
        assert_eq!(offset, ((press.0 - full.x) as f64, (press.1 - full.y) as f64), "裁剪不能丢掉上部抓取偏移：dpi={dpi}");
        use crate::contracts::WorkspacePoint;
        let destination = crate::backend::app::desktop_drop::grabbed_position(WorkspacePoint { left: 410., top: 322. }, &WorkspacePoint { left: offset.0, top: offset.1 });
        assert_eq!((destination.left, destination.top), (400., 300.));
        eprintln!("source_dpi={dpi} grab_dip={offset:?} destination_dip=({},{})", destination.left, destination.top);
    }
}

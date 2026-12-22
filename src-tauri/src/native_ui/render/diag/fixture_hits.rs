//! 正式输入目标的单帧清单：绿色叠层取可见矩形，夹具检查同一项的实际尺寸。
use super::*;
use crate::native_ui::render::{content::Content, portal_tile::{self, PortalHit}, workspace_scene::{self, Block, intersect}};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Role { Button, Member, Preview, ScrollThumb, ScrollTrack, Header, Action }

#[derive(Debug)]
pub(super) struct HitTarget
{
    pub key: String,
    pub role: Role,
    pub rect: Rect,    // 成员保留滚动裁剪前的完整布局矩形。
    pub visible: Rect, // 当前帧实际能命中的部分；全遮挡不入表。
}

fn center(r: Rect) -> (f32, f32) { (r.x + r.width / 2., r.y + r.height / 2.) }

pub(super) fn targets(component: &str, b: &Block, content: Option<&Content>, prefs: &ApplicationPreferences, snapshot: &WorkspaceSnapshot, g: HostGeometry) -> Vec<HitTarget>
{
    let mut out = Vec::new();
    let (w, h) = g.dip_size();
    let Some(tile) = intersect(b.rect, Rect::new(0., 0., w, h)) else { return out; };
    let mut add = |key: String, role, rect, clip| {
        if let Some(visible) = intersect(rect, clip).and_then(|r| intersect(r, tile)) {
            out.push(HitTarget { key, role, rect, visible });
        }
    };
    // 围栏标题的有效轨道：固定/收起态由 Block.header 携带；悬浮覆盖标题布局轨道为 0，命中带与按钮仍按角色轨道。
    let fence_track = if component == "fence" && b.header <= 0.
    {
        let params = crate::native_ui::render::ui_params::UiParams::load(prefs);
        workspace_scene::FenceTitleFace::resolve(prefs, &params).track
    }
    else
    {
        b.header
    };
    // scene_hits 也从 Block 读取这些区域；不把背景、整个格子或标题文字墨迹当成按钮。
    add(keys::FRAME_HEADER.into(), Role::Header, Rect::new(b.rect.x, b.rect.y, b.rect.width, if component == "fence" { fence_track } else { b.header }), tile);
    for (id, rect) in &b.members { add(format!("{}[{id}]", keys::FENCE_ITEM), Role::Member, *rect, b.content_clip.unwrap_or(tile)); }
    for (action, rect) in &b.actions { add(format!("action[{action}]"), Role::Action, *rect, tile); }
    // 围栏标题工具列：三枚按钮与绘制取同一份 `fence_header_buttons`，这里再用真实输入判定
    // （指针落在按钮中心能命名到同一枚）确认它们不是图标墨迹。
    if component == "fence"
    {
        let button_keys = [keys::FRAME_HEADER_COLLAPSE, keys::FRAME_HEADER_SORT, keys::FRAME_HEADER_LAYOUT];
        for (index, (key, rect)) in button_keys.into_iter().zip(workspace_scene::fence_header_buttons(b.rect, fence_track)).enumerate()
        {
            if workspace_scene::fence_header_button_at(b.rect, fence_track, center(rect)) == Some(index)
            {
                add(key.into(), Role::Button, rect, tile);
            }
        }
        return out;
    }
    let Some(data) = content else { return out; };
    if component == "portal" {
        if let (Some(area), Some(view)) = (b.content_clip, data.portal_view(&b.id)) {
            let l = portal_tile::layout(&view, area, data.portal_scroll(&b.id), prefs.font_size as f32);
            let mut portal = |key, role, expected, rect, clip| {
                if let Some(r) = intersect(rect, clip).and_then(|r| intersect(r, tile))
                    && portal_tile::hit(&l, &view, center(r)) == Some(expected) {
                    add(key, role, rect, clip);
                }
            };
            portal("portal.back".into(), Role::Button, PortalHit::Back, l.back, area);
            portal("portal.root".into(), Role::Button, PortalHit::Root, l.root, area);
            if let Some(rect) = l.retry { portal("portal.retry".into(), Role::Button, PortalHit::Retry, rect, area); }
            for n in &l.crumbs {
                if let (Some(i), Some(rect)) = (n.index, n.button) { portal(format!("portal.crumb[{i}]"), Role::Button, PortalHit::Crumb(i), rect, area); }
            }
            for row in &l.rows { portal(format!("{}[{}]", keys::PORTAL_ITEM, row.index), Role::Member, PortalHit::Row(row.index), row.rect, l.scroll_area); }
            // 门户滑块不在 PortalHit 中：它是绘制提示，不是可拖柄。
        }
        return out;
    }
    let Some(c) = snapshot.components.iter().find(|c| c.instance_id == b.id) else { return out; };
    let area = workspace_scene::component_area(&c.component_id, b.rect, b.header);
    let control = |r| workspace_scene::component_control_at(snapshot, prefs, g, c, data, None, center(r));
    let collapse = b.list.boxes().iter().find(|(k, _, _)| k == "frame.header.collapse").map(|(_, r, _)| *r);
    match component {
        "music" => {
            let buttons = data.music_layout(&b.id, area, prefs, &crate::native_ui::render::ui_params::UiParams::baseline()).buttons;
            let hit = |r| workspace_scene::music_control_at(snapshot, prefs, g, &b.id, data, None, center(r), Some(buttons));
            if let Some(r) = collapse && hit(r).as_deref() == Some("music-collapse") { add("frame.header.collapse".into(), Role::Button, r, tile); }
            for (i, (key, rect)) in ["music.previous", "music.play-pause", "music.next"].into_iter().zip(buttons).enumerate() {
                if let Some(r) = intersect(rect, area).and_then(|r| intersect(r, tile))
                    && let Some(action) = data.music_control(i) && hit(r).as_ref() == Some(&action) { add(key.into(), Role::Button, rect, area); }
            }
        }
        "weather" => {
            if let Some(r) = collapse && control(r).as_deref() == Some("weather-collapse") { add("frame.header.collapse".into(), Role::Button, r, tile); }
            for (i, cmd) in b.list.commands().iter().enumerate() {
                match (b.list.tag_at(i), cmd) {
                    (Some("frame.header.commands"), DrawCommand::PushClip { rect }) => {
                        // 详情是命令槽最右侧与折叠同尺寸的按钮；再用真实输入判定禁用/隐藏。
                        if let Some(button) = collapse {
                            let r = Rect::new(rect.right() - button.width, rect.y, button.width, rect.height);
                            if control(r).as_deref() == Some("weather-detail") { add("frame.header.detail".into(), Role::Button, r, tile); }
                        }
                    }
                    (Some(key @ (keys::WEATHER_HOURLY_TRACK | keys::WEATHER_HOURLY_THUMB)), DrawCommand::FillRoundRect { .. }) => {
                        if let Some((track,thumb)) = data.weather_scrollbar(&b.id,area) {
                            let (r,role) = if key == keys::WEATHER_HOURLY_TRACK {(track,Role::ScrollTrack)}else{(thumb,Role::ScrollThumb)};
                            if control(r).as_deref() == Some("weather-scrollbar") {add(key.into(),role,r,area);}
                        }
                    }
                    _ => (),
                }
            }
        }
        "collect-box" =>
        {
            // 工具列三枚按钮与绘制同源：排序在最左、新建在中间、折叠在最后一枚；
            // 新建在首次读取成功前不可用（旧界面 `disabled={!toolbar.ready}`），排序的菜单本轮未接线。
            if b.header > 0.
            {
                let face = data.collect_face();
                let layout = workspace_scene::collect_header_layout(b.rect, b.header, &face, false);
                if control(layout.collapse).as_deref() == Some("collect-collapse")
                {
                    add(keys::FRAME_HEADER_COLLAPSE.into(), Role::Button, layout.collapse, tile);
                }
                if data.collect_ready() && control(layout.create).as_deref() == Some("collect-create")
                {
                    add(keys::FRAME_HEADER_NEW.into(), Role::Button, layout.create, tile);
                }
            }
            if snapshot.tile_appearances.get(&format!("component:{}", b.id)).is_some_and(|a| a.collapsed)
            {
                return out;
            }
            let rows = data.collect_bands(area).0;
            // collect_layout_for 本身即裁行。用完整内容高度、未滚动的坐标取得本体，再应用此实例的滚动量。
            let full = Rect::new(rows.x, rows.y, rows.width, data.collect_total_height(&b.id));
            for (i, mut rect) in data.collect_layout_for(full, &b.id) {
                rect.y -= data.collect_scroll(&b.id);
                // 常驻双击必须有 collect_name；无绑定的夹具行仍可悬停预览，但不是点击动作。
                let role = if data.collect_name(i).is_some() { Role::Member } else { Role::Preview };
                add(format!("{}[{i}]", keys::COLLECT_ITEM), role, rect, rows);
            }
            // 常驻按下先过 component_control_at（整内容盒），再按列表区内的柄/轨道抓取或跳转；两级都命中才可操作。
            if let (Some((_, gate)), Some((track, thumb))) = (data.collect_scrollbar(area, &b.id), data.collect_scrollbar(rows, &b.id))
                && control(gate).as_deref() == Some("scrollbar") {
                for (key, role, part) in [
                    ("collect.scrollbar.thumb", Role::ScrollThumb, thumb),
                    ("collect.scrollbar.track.before", Role::ScrollTrack, Rect::new(track.x, track.y, track.width, thumb.y - track.y)),
                    ("collect.scrollbar.track.after", Role::ScrollTrack, Rect::new(track.x, thumb.bottom(), track.width, track.bottom() - thumb.bottom())),
                ] {
                    if let Some(r) = intersect(part, gate) { add(key.into(), role, r, rows); }
                }
            }
        }
        _ => (),
    }
    out
}

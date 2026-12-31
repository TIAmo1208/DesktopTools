use super::*;

/// 指针落在哪个可交互控件上：收集箱滚动条滑块、天气翻页按钮（只返回可用控件）。
/// 诊断与常驻运行器共用；命中几何与绘制都从同一个内容盒算出。
pub(in crate::native_ui::render) fn control_at(s: &WorkspaceSnapshot, p: &ApplicationPreferences, monitor: &str, desktop: HostGeometry, content: &crate::native_ui::render::content::Content, titles: Option<&crate::native_ui::render::headers::HeaderCommands>, point: (f32, f32)) -> Option<(String, String)>
{
    // 诊断窗口共用此入口处理悬停和控件底色；它另有轨道按下处理。
    s.components.iter().filter(|c| c.projection_monitor_id.as_deref().unwrap_or(&c.monitor_id) == monitor).find_map(|c| component_hover_control_at(s, p, desktop, c, content, titles, point).map(|control| (c.instance_id.clone(), control)))
}

/// 常驻只检查最上层命中的实例，覆盖天气的其他格子不能把点击透传给天气。
pub(in crate::native_ui::render) fn component_control_at(s: &WorkspaceSnapshot, p: &ApplicationPreferences, desktop: HostGeometry, component: &crate::contracts::ComponentInstanceSnapshot, content: &crate::native_ui::render::content::Content, titles: Option<&crate::native_ui::render::headers::HeaderCommands>, point: (f32, f32)) -> Option<String>
{
    component_control_at_inner(s, p, desktop, component, content, titles, point, true)
}

/// 常驻悬停仍只强调滑块；按下允许轨道跳转，但不让整条轨道都触发悬停底色。
pub(in crate::native_ui::render) fn component_hover_control_at(s: &WorkspaceSnapshot, p: &ApplicationPreferences, desktop: HostGeometry, component: &crate::contracts::ComponentInstanceSnapshot, content: &crate::native_ui::render::content::Content, titles: Option<&crate::native_ui::render::headers::HeaderCommands>, point: (f32, f32)) -> Option<String>
{
    component_control_at_inner(s, p, desktop, component, content, titles, point, false)
}

fn component_control_at_inner(s: &WorkspaceSnapshot, p: &ApplicationPreferences, desktop: HostGeometry, component: &crate::contracts::ComponentInstanceSnapshot, content: &crate::native_ui::render::content::Content, titles: Option<&crate::native_ui::render::headers::HeaderCommands>, point: (f32, f32), allow_collect_track: bool) -> Option<String>
{
    let instance = &component.instance_id;
    let appearance = s.tile_appearances.get(&format!("component:{instance}"));
    let collapsed = appearance.is_some_and(|a| a.collapsed);
    let (r, header) = component_shell_rects(component, appearance, p, desktop);
    if component.component_id == "official.weather" && p.weather_enabled {
        let hot = titles.is_some_and(|titles| titles.presented(instance));
        if (header > 0. || hot) && point.1 < r.y + 2. + HEADER {
            if hot || appearance.is_some_and(|a| a.button_mode != Default::default()) {
                let (collapse, detail) = header_buttons(r, true);
                if collapse.contains(point.0, point.1) { return Some("weather-collapse".into()); }
                if detail.is_some_and(|r| r.contains(point.0, point.1)) && content.weather_detail_url(instance).is_some() { return Some("weather-detail".into()); }
            }
            return None;
        }
    }
    let area = component_area(&component.component_id, r, header);
    // 收集箱标题工具列：排序 / 新建 / 折叠三枚按钮与绘制同一份工具列几何（排序、新建、折叠的视觉顺序）。
    // 悬停淡入只影响可见性，不改变热区；新建按钮在首次读取成功前不可用（旧界面 `disabled={!toolbar.ready}`）。
    // 排序按钮在按钮下沿弹出排序/筛选菜单（会话内排序 + 写回组件 state 的筛选）。
    if component.component_id == "official.collect-box" && (header > 0. || titles.is_some_and(|titles| titles.presented(instance)))
    {
        let face = content.collect_face();
        let layout = collect_header_layout(r, header, &face, false);
        if layout.collapse.contains(point.0, point.1) { return Some("collect-collapse".into()); }
        if layout.create.contains(point.0, point.1) && content.collect_ready() { return Some("collect-create".into()); }
        if layout.sort.contains(point.0, point.1) { return Some("collect-sort".into()); }
    }
    // 天气小时条要先于内容盒包含判定：细线在外壳底部内边距里，抓取带可能略出内容盒。
    if component.component_id == "official.weather"
    {
        if collapsed { return None; }
        // 小时条是横向滚动面：整条小时模块（不只是底部 4 DIP 细线）都可按住拖动。
        // 细线离外壳底边还有内边距，命中带沿高度补到外壳底边；底部 4 DIP 留给缩放手柄。
        // 画、命中共用 `weather_scrollbar` / `weather_hourly_contains` 的同一份布局。
        if let Some((track, _)) = content.weather_scrollbar(&component.instance_id, area)
        {
            let reach = Rect::new(track.x, track.y, track.width, (r.bottom() - 4. - track.y).max(track.height));
            if content.weather_hourly_contains(&component.instance_id, area, point) || reach.contains(point.0, point.1)
            {
                return Some("weather-scrollbar".to_string());
            }
        }
        return None;
    }
    if collapsed || !area.contains(point.0, point.1) { return None; }
    if component.component_id == "official.collect-box"
    {
        if let Some((track, thumb)) = content.collect_scrollbar(content.collect_bands(area).0, &component.instance_id)
            && (thumb.contains(point.0, point.1) || allow_collect_track && track.contains(point.0, point.1))
        {
            return Some("scrollbar".to_string());
        }
        return None;
    }
    if component.component_id == "official.debug-test"
    {
        // 调试格的按钮命中走内容自己的布局，绘制、滚动上限与命中共用同一份矩形。
        return content.debug_control_at(&component.instance_id, area, p.debug_show_details, point);
    }
    None
}

/// 只在顶层命中确属音乐实例时查询。把会话代次和明确动作编码进按下凭据，换播放器或播放状态时释放不会误控。
pub(in crate::native_ui::render) fn music_control_at(s: &WorkspaceSnapshot, p: &ApplicationPreferences, g: HostGeometry, instance: &str, content: &crate::native_ui::render::content::Content, titles: Option<&crate::native_ui::render::headers::HeaderCommands>, point: (f32, f32), painted: Option<[Rect;3]>) -> Option<String>
{
    let c = s.components.iter().find(|c| c.instance_id == instance && c.component_id == "official.music-control")?;
    let appearance = s.tile_appearances.get(&format!("component:{instance}"));
    let collapsed = appearance.is_some_and(|a| a.collapsed);
    let (r, header) = shell_rects(component_bounds(c, appearance, p), g, appearance, collapsed, HEADER);
    let visible = header > 0. || titles.is_some_and(|titles| titles.presented(instance));
    if visible && collapse_button(r).contains(point.0, point.1) { return Some("music-collapse".into()); }
    if visible && point.1 < r.y + 2. + HEADER { return None; }
    let area = component_area(&c.component_id, r, header);
    if collapsed || !area.contains(point.0, point.1) { return None; }
    // 跨模式时按钮可能正处于平移途中；只命中最后呈现的位置，而不是尚未抵达的目标。
    let i = painted?.iter().position(|button| button.contains(point.0, point.1))?;
    content.music_control(i)
}

/// 命中场景：直接由 [`scene_blocks`] 的**同一个顺序**生成，不再单独排序。
pub(in crate::native_ui::render) fn scene_hits(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, focus: Option<&str>, plugins: Option<&PluginTiles>, params: &crate::native_ui::render::ui_params::UiParams) -> Vec<crate::native_ui::render::input::HitEntry>
{
    use crate::native_ui::render::input::{HitEntry, TargetKind};
    let (width, height) = g.dip_size();
    let viewport = Rect::new(0., 0., width, height);
    let mut entries: Vec<HitEntry> = Vec::new();
    // 背景：整块表面、最低优先级，对应前端 `workspace-background`（priority 1）。
    entries.push(HitEntry::new("workspace-background", TargetKind::Background, viewport, 0., Vec::new(), 1, i32::MIN, Some(viewport)));
    for block in scene_blocks(s, p, id, g, None, None, None, plugins, focus, params)
    {
        // 命中只消费布局半，绘制指令整组丢弃。
        let Block { layout: block, .. } = block;
        // 成员与格子的命中范围都要和可见区域（内容框 / 视口）求交，不用未裁剪矩形。
        let mut clipped_member_frames=Vec::new();
        let members = block
            .members
            .into_iter()
            .filter_map(|(id, rect)| {
                let clip = match block.content_clip { Some(content) => intersect(content, viewport)?, None => viewport };
                intersect(rect, clip).map(|visible| {
                    if visible!=rect {clipped_member_frames.push((id.clone(),rect));}
                    (id,visible)
                })
            })
            .collect();
        // 动作区在生成时已按内容盒裁剪，这里只需再和视口求交。
        let actions = block.actions.into_iter().filter_map(|(action, rect)| intersect(rect, viewport).map(|visible| (action, visible))).collect();
        // 标题轨道隐藏（hover 模式 header=0）时仍要留出一条标题带：命中先归标题，
        // 否则点在即将浮现的标题上会落到下面的成员，看起来像「标题没接住点击」。
        // 围栏悬浮标题带按当前角色字号派生同一轨道；其余未迁移组件/门户仍按公共 HEADER。
        // 桌面项目没有标题轨道：补默认带会让图标上半截命中 Header，点击无法进入选择集合。
        let header = if block.header > 0. {
            block.header
        } else if block.kind == crate::native_ui::render::input::TargetKind::Item {
            0.
        } else if block.kind == crate::native_ui::render::input::TargetKind::Fence {
            super::FenceTitleFace::resolve(p, params).track
        } else {
            crate::native_ui::render::input::HEADER
        };
        let mut entry=HitEntry::new(block.id, block.kind, block.rect, header, members, block.priority, block.z, Some(viewport)).with_actions(actions);
        entry.clipped_member_frames=clipped_member_frames;entries.push(entry);
    }
    entries
}

/// 两个矩形的交集；没有交叠时返回 None。
pub(in crate::native_ui::render) fn intersect(a: Rect, b: Rect) -> Option<Rect>
{
    let left = a.x.max(b.x);
    let top = a.y.max(b.y);
    let right = a.right().min(b.right());
    let bottom = a.bottom().min(b.bottom());
    if right > left && bottom > top { Some(Rect::new(left, top, right - left, bottom - top)) } else { None }
}

use super::*;

pub(in crate::native_ui::render) fn draw_snapshot(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry) -> DrawList { draw_with_content(s, p, id, g, None, None) }
/// 带插件帧的绘制：帧集合由装配方准备，绘制只读。
pub(in crate::native_ui::render) fn draw_snapshot_with_plugins(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, thumbs: Option<&Thumbs>, plugins: Option<&PluginTiles>) -> DrawList { draw_with_content_with_plugins(s, p, id, g, None, thumbs, plugins) }

/// 带取图来源的绘制：真实项目图标/缩略图由 [`Thumbs`] 只读缓存提供，未就绪先画占位。
pub(in crate::native_ui::render) fn draw_snapshot_with(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, thumbs: &Thumbs) -> DrawList { draw_with_content(s, p, id, g, None, Some(thumbs)) }
/// 绘制与命中共用的块：`order` 只在 [`scene_blocks`] 里算一次，绘制顺序与命中优先级都来自它。
pub(in crate::native_ui::render) struct Block
{
    pub id: String,
    pub kind: crate::native_ui::render::input::TargetKind,
    pub rect: Rect,                   // 绘制矩形（未裁剪）。
    pub header: f32,                  // 标题轨道高度，0 表示没有标题轨道。
    pub members: Vec<(String, Rect)>, // 成员绘制矩形（未裁剪）。
    pub actions: Vec<(String, Rect)>, // 插件声明的动作区（已按内容盒平移并裁剪，未裁到视口）。
    pub content_clip: Option<Rect>,   // 围栏内容框；命中用它裁成员。
    pub priority: i32,                // 与前端 `data-hit-priority` 一致的优先级。
    pub z: i32,                       // 与前端计算的 z-index 一致的层级。
    pub list: DrawList,               // 该块的绘制指令。
}

/// 与 `.desktop-tile` 的 `FENCE_Z_INDEX_BASE` 一致的层级基数（围栏与门户都用它）。
const TILE_Z_BASE: i32 = 1000;

/// 生成该显示器上的全部块，并**按绘制顺序**返回（层级低 → 高）。
///
/// 唯一排序点：`(z, priority)` 稳定升序。绘制按这个 Vec 顺序拼指令，命中按它的**逆序**查找，
/// 所以「谁画在上面」与「谁先被点到」永远一致（同层门户在组件之后画 ⇒ 门户先命中）。
/// 焦点块整体移到末尾：内容与边框一起上移，命中也随之最先命中焦点块。
pub(in crate::native_ui::render) fn scene_blocks(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, content: Option<&crate::native_ui::render::content::Content>, thumbs: Option<&Thumbs>, plugins: Option<&PluginTiles>, focus: Option<&str>) -> Vec<Block> { scene_blocks_with_music(s, p, id, g, content, thumbs, plugins, focus, None) }

/// 只有正在呈现的常驻帧提供采样器；诊断与命中重建不能推进动效状态。
pub(in crate::native_ui::render) type MusicPainter<'a> = dyn FnMut(&str, &crate::native_ui::render::music_tile::MusicLayout, Color, Color) -> (DrawList, [Rect; 3]) + 'a;
fn scene_blocks_with_music(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, content: Option<&crate::native_ui::render::content::Content>, thumbs: Option<&Thumbs>, plugins: Option<&PluginTiles>, focus: Option<&str>, mut sample: Option<&mut MusicPainter<'_>>) -> Vec<Block>
{
    use crate::native_ui::render::input::TargetKind;
    // 原生主题：项目名称文字色与阴影取自主题数据（外壳三色、圆角与装饰由 `shell_tile` 自己解析）。
    let theme = crate::native_ui::render::theme::resolve(p);
    let text = theme.palette.resolve_name("--fence-text").unwrap_or(Color(0xe8eff0ff));
    let item_shadow = theme.item_text_shadow;
    let mut blocks: Vec<Block> = Vec::new();
    // 外壳与绘制同源：几何、颜色与标题文字都取自 `shell_tile`。
    let shell = |bounds: WorkspaceRect, title: &str, appearance: Option<&TileAppearance>, collapsed: bool, closed_h: f32, subtitle: Option<&str>, commands_width: f32| -> (DrawList, Rect, f32) { shell_tile(p, g, bounds, title, appearance, collapsed, closed_h, subtitle, commands_width) };
    for item in &s.unclassified_items
    {
        if item.projection_monitor_id.as_deref().unwrap_or(&item.monitor_id) != id
        {
            continue;
        }
        let pt = item.projection_monitor_id.as_ref().and(item.projection_position).unwrap_or(item.position);
        let rect = local_rect(WorkspaceRect { left: pt.left, top: pt.top, width: p.desktop_grid.width.into(), height: p.desktop_grid.height.into() }, g, None);
        let mut l = DrawList::new();
        // 未归类项目直接落在壁纸上：图像 + 带阴影的名称（规范要求阴影保证可读性）。
        draw_item(&mut l, &item.stable_reference, rect, false, text, item_shadow, thumbs);
        // 未归类桌面项在前端是 `desktop-item`，优先级 70（比围栏/门户/组件本体都高）。
        blocks.push(Block { id: item.stable_reference.clone(), kind: TargetKind::Item, rect, header: 0., members: Vec::new(), actions: Vec::new(), content_clip: None, priority: 70, z: item.z_index as i32, list: l });
    }
    for f in &s.fences
    {
        if f.projection_monitor_id.as_deref().unwrap_or(&f.monitor_id) != id
        {
            continue;
        }
        let a = s.tile_appearances.get(&format!("fence:{}", f.id));
        let collapsed = a.map_or(f.collapsed, |a| a.collapsed);
        let (mut l, r, header) = shell(f.projection_monitor_id.as_ref().and(f.projection_bounds).unwrap_or(f.bounds), &f.title, a, collapsed, HEADER + 4., None, 76.0);
        let mut members: Vec<(String, Rect)> = Vec::new();
        let mut content_clip = None;
        if !collapsed && r.height > header + 4.
        {
            let clip = Rect::new(r.x + 2., r.y + 2. + header, (r.width - 4.).max(0.), r.height - header - 4.);
            content_clip = Some(clip);
            // 围栏内容框就是清单里的「成员网格」。
            l.note_box(crate::native_ui::render::geometry_dump::keys::FENCE_ITEMS, clip);
            l.push(DrawCommand::PushClip { rect: clip });
            let grid = p.fence_grid;
            let (w, h, dx, dy) = match f.layout_mode
            {
                FenceLayoutMode::Tile => (grid.width as f32, grid.height as f32, grid.column_gap as f32, grid.row_gap as f32),
                FenceLayoutMode::List => ((clip.width - 16.).max(0.), 46., 0., 4.),
            };
            let columns = (((clip.width - 16. + dx) / (w + dx).max(1.)).floor() as usize).max(1);
            for (i, member) in f.members.iter().enumerate()
            {
                let rect = Rect::new(clip.x + 8. + (i % columns) as f32 * (w + dx), clip.y + 8. + (i / columns) as f32 * (h + dy) - f.scroll_top as f32, w, h);
                if rect.y >= clip.bottom()
                {
                    break;
                }
                if rect.bottom() > clip.y
                {
                    // 围栏成员：平铺图上文下、列表图左文右（规范：平铺 48×48、列表 36×36）。
                    l.note_box(crate::native_ui::render::geometry_dump::keys::FENCE_ITEM, rect);
                    draw_item_keyed(&mut l, member, rect, f.layout_mode == FenceLayoutMode::List, text, false, thumbs, Some((crate::native_ui::render::geometry_dump::keys::FENCE_ITEM_IMAGE, crate::native_ui::render::geometry_dump::keys::FENCE_ITEM_NAME)));
                    members.push((member.clone(), rect));
                }
            }
            l.push(DrawCommand::PopClip);
        }
        // 围栏本体：`1000 + 持久 z`、优先级 50。
        blocks.push(Block { id: f.id.clone(), kind: TargetKind::Fence, rect: r, header, members, actions: Vec::new(), content_clip, priority: 50, z: TILE_Z_BASE + f.z_index as i32, list: l });
    }
    for c in &s.components
    {
        if c.projection_monitor_id.as_deref().unwrap_or(&c.monitor_id) != id
        {
            continue;
        }
        let Some((label, enabled)) = component_view(p, &c.component_id)
        else
        {
            continue;
        };
        if !enabled
        {
            continue;
        }
        let a = s.tile_appearances.get(&format!("component:{}", c.instance_id));
        // 收集箱收起时标题换成最新条目、下面补摘要首行（页面 collapsedTitle/subtitle 同源）。
        let collapsed = a.is_some_and(|a| a.collapsed);
        let peek = if collapsed && c.component_id == "official.collect-box"
        {
            content.and_then(|content| content.collect_peek())
        }
        else
        {
            None
        };
        let weather = c.component_id == "official.weather";
        let city_title = if weather { content.and_then(|data| data.weather_title(&c.instance_id)) } else { None };
        let title_text: &str = city_title.or_else(|| peek.map(|(title, _)| title)).unwrap_or(&label);
        let detail_enabled = weather.then(|| content.and_then(|data| data.weather_detail_url(&c.instance_id)).is_some());
        let subtitle: Option<&str> = peek.map(|(_, summary)| summary);
        let music = c.component_id == "official.music-control";
        let hot_header = content.is_some_and(|data| data.header_commands.presented(&c.instance_id));
        let opacity = if a.is_some_and(|a| a.button_mode != Default::default()) { 1. } else { content.map_or(0., |data| data.header_commands.opacity(&c.instance_id)) };
        let commands_visible = (music || weather).then_some(opacity);
        let (mut l, r, header) = shell_with_commands(
            p,
            g,
            component_bounds(c, a, p),
            title_text,
            a,
            collapsed,
            if c.component_id == "official.collect-box" { 56. } else { HEADER },
            subtitle,
            commands_visible,
            detail_enabled,
            if music
            {
                24.0
            }
            else if c.component_id == "official.collect-box"
            {
                76.0
            }
            else
            {
                50.0
            },
        );
        // 插件格子优先：已经渲染好的帧按内容盒平移进格子；没有帧才回落到内置内容。
        let mut actions: Vec<(String, Rect)> = Vec::new(); // 本次绘制的动作区，与帧同一次布局产出。
        let mut content_clip = None; // 有插件帧时把内容盒当可见区，命中按它裁剪。
        if music
        {
            if !collapsed && let Some(content) = content
            {
                let area = component_area(&c.component_id, r, header);
                let mut layout = content.music_layout(&c.instance_id, area, p);
                layout.pixel_scale = g.dpi.scale();
                l.push(DrawCommand::PushClip { rect: area });
                let border = theme.palette.resolve_name("--fence-border").unwrap_or(text);
                let (frame, buttons) = match sample.as_deref_mut()
                {
                    Some(sample) => sample(&c.instance_id, &layout, text, border),
                    None => (crate::native_ui::render::music_tile::draw_music(&content.music, &layout, text, border), layout.buttons),
                };
                l.append(&frame);
                if let Some((id, index)) = &content.music_focus
                    && id == &c.instance_id
                    && focus == Some(id.as_str())
                    && content.music.button_enabled(*index)
                {
                    let button = buttons[*index];
                    l.push(DrawCommand::StrokeRoundRect { rect: Rect::new(button.x - 2., button.y - 2., button.width + 4., button.height + 4.), radius: 5., width: 2., color: theme.palette.resolve_name("--color-focus").unwrap_or(text) });
                }
                l.push(DrawCommand::PopClip);
            }
        }
        else if let Some(frame) = plugins.and_then(|tiles| tiles.get(&c.instance_id))
        {
            let area = content_area(r, header);
            if area.width > 0. && area.height > 0.
            {
                l.push(DrawCommand::PushClip { rect: area });
                for command in frame.draw.translated(area.x, area.y).commands()
                {
                    l.push(command.clone());
                }
                l.push(DrawCommand::PopClip);
                content_clip = Some(area);
                // 动作区与绘制同一份几何：平移进内容盒后裁到内容盒，和 PushClip 的效果一致。
                actions = frame.actions.iter().filter_map(|hit| intersect(Rect::new(hit.rect.x + area.x, hit.rect.y + area.y, hit.rect.width, hit.rect.height), area).map(|rect| (hit.action.clone(), rect))).collect();
            }
        }
        else if let Some(content) = content.filter(|_| !a.is_some_and(|a| a.collapsed))
        {
            content.draw(&mut l, &c.component_id, &c.instance_id, r, header, text);
        }
        if (music || weather) && header == 0. && hot_header
        {
            l.push(DrawCommand::FillRoundRect { rect: Rect::new(r.x + 2., r.y + 2., (r.width - 4.).max(0.), HEADER), radius: 0., color: theme.palette.resolve_name("--fence-surface").unwrap_or(Color(0x20262894)) });
            draw_component_header(&mut l, r, HEADER, a.and_then(|a| a.title.as_deref()).unwrap_or(title_text).to_string(), p.font_size as f32, theme.decor.title_weight.unwrap_or(650), text, opacity, false, g.dpi.scale(), detail_enabled);
        }
        // 组件本体是 `data-hit-kind="component"`、优先级 60；顶层组件没有自己的 z-index，按 0 计。
        blocks.push(Block { id: c.instance_id.clone(), kind: TargetKind::Component, rect: r, header, members: Vec::new(), actions, content_clip, priority: 60, z: 0, list: l });
    }
    for portal in &s.folder_portals
    {
        if p.folder_portal_enabled && portal.monitor_id == id
        {
            let label = Path::new(&portal.root_path).file_name().and_then(|v| v.to_str()).unwrap_or("文件夹门户");
            let (mut l, r, header) = shell(portal.bounds, label, Some(&portal.appearance), portal.appearance.collapsed, HEADER, None, 0.0);
            // 门户内容自己画导航、列表与三态；折叠时只保留外壳。
            let mut content_clip = None;
            if !portal.appearance.collapsed
            {
                let area = crate::native_ui::render::portal_tile::content_box(r, header);
                if area.width > 0. && area.height > 0.
                {
                    if let Some(content) = content
                        && let Some(view) = content.portal_view(&portal.id)
                    {
                        let layout = crate::native_ui::render::portal_tile::layout(&view, area, content.portal_scroll(&portal.id), p.font_size as f32);
                        crate::native_ui::render::portal_tile::draw(&mut l, &view, &layout, &portal_style(p));
                    }
                    content_clip = Some(area);
                }
            }
            // 门户同样是 `1000 + 持久 z`、优先级 60（与组件同优先级，靠插入顺序决定先后：门户在后）。
            blocks.push(Block { id: portal.id.clone(), kind: TargetKind::Portal, rect: r, header, members: Vec::new(), actions: Vec::new(), content_clip, priority: 60, z: TILE_Z_BASE + portal.z_index as i32, list: l });
        }
    }

    // 唯一的排序点：层级低者先画/后被命中；同层按 priority，再按插入顺序（组件在门户之前）。
    blocks.sort_by_key(|block| (block.z, block.priority));
    if let Some(focus) = focus
    {
        // 焦点块整体上移：内容与边框一起画到最后，命中时也最先被查到。
        if let Some(index) = blocks.iter().position(|block| block.id == focus)
        {
            let focused = blocks.remove(index);
            blocks.push(focused);
        }
    }
    blocks
}

/// 普通绘制（无焦点态）：把块按绘制顺序拼成一条指令列表。
pub(in crate::native_ui::render) fn draw_with_content(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, content: Option<&crate::native_ui::render::content::Content>, thumbs: Option<&Thumbs>) -> DrawList { draw_with_content_with_plugins(s, p, id, g, content, thumbs, None) }

/// 内容 + 图标 + 插件帧三者的公共出口。
pub(in crate::native_ui::render) fn draw_with_content_with_plugins(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, content: Option<&crate::native_ui::render::content::Content>, thumbs: Option<&Thumbs>, plugins: Option<&PluginTiles>) -> DrawList
{
    let mut list = join(scene_blocks(s, p, id, g, content, thumbs, plugins, None));
    append_overlay(&mut list, p, g);
    list
}

/// 全屏装饰叠层：画在全部内容之上、不铺底、不参与布局与命中。
fn append_overlay(list: &mut DrawList, p: &ApplicationPreferences, g: HostGeometry)
{
    let Some((color, scanlines)) = crate::native_ui::render::theme::resolve(p).decor.overlay
    else
    {
        return;
    };
    let (width, height) = g.dip_size();
    if scanlines
    {
        let mut y = 0.;
        let mut count = 0;
        while y < height && count < 400
        {
            list.push(DrawCommand::FillRoundRect { rect: Rect::new(0., y, width, 1.), radius: 0., color });
            y += 3.;
            count += 1;
        }
    }
    else
    {
        // 晕影没有径向渐变指令，用整面低不透明色近似。
        list.push(DrawCommand::FillRoundRect { rect: Rect::new(0., 0., width, height), radius: 0., color });
    }
}

/// 把块的指令按顺序拼起来。
fn join(blocks: Vec<Block>) -> DrawList
{
    let mut list = DrawList::new();
    for block in blocks
    {
        for command in block.list.commands()
        {
            list.push(command.clone());
        }
    }
    list
}

/// 带焦点态的场景：同一个块的列表，焦点块已经整体排到最后（内容 + 边框一起上移）。
pub(in crate::native_ui::render) fn draw_with_focus_and_plugins(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, focus: Option<&str>, plugins: Option<&PluginTiles>) -> DrawList { draw_with_focus_inner(s, p, id, g, focus, None, None, plugins, &[]) }

/// 带焦点、内置内容与插件帧的绘制：输入原型窗口用同一条绘制路径，内容与桌面一致。
pub(in crate::native_ui::render) fn draw_with_focus_content_and_plugins(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, focus: Option<&str>, content: Option<&crate::native_ui::render::content::Content>, plugins: Option<&PluginTiles>) -> DrawList { draw_with_focus_inner(s, p, id, g, focus, content, None, plugins, &[]) }

/// 带焦点、内置内容、真实图标/缩略图与插件帧的绘制：常驻桌面默认路径用这条，避免画出占位图标。
pub(in crate::native_ui::render) fn draw_with_focus_content_thumbs_and_plugins(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, focus: Option<&str>, content: Option<&crate::native_ui::render::content::Content>, thumbs: Option<&Thumbs>, plugins: Option<&PluginTiles>) -> DrawList { draw_with_focus_inner(s, p, id, g, focus, content, thumbs, plugins, &[]) }

/// 带焦点、内容、真实图标、插件帧与选择集合的绘制：常驻桌面用这条，选中项画强调描边。

/// 带焦点的绘制：插件帧可选，焦点外框与无插件时同一套几何。
pub(in crate::native_ui::render) fn draw_with_focus(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, focus: Option<&str>) -> DrawList { draw_with_focus_inner(s, p, id, g, focus, None, None, None, &[]) }

fn draw_with_focus_inner(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, focus: Option<&str>, content: Option<&crate::native_ui::render::content::Content>, thumbs: Option<&Thumbs>, plugins: Option<&PluginTiles>, selected: &[String]) -> DrawList { draw_with_focus_content_thumbs_plugins_selected(s, p, id, g, focus, content, thumbs, plugins, selected, None) }

/// 常驻与静态验证只在是否传入音乐动画采样器上不同，共用其余完整场景组装。
pub(in crate::native_ui::render) fn draw_with_focus_content_thumbs_plugins_selected(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, focus: Option<&str>, content: Option<&crate::native_ui::render::content::Content>, thumbs: Option<&Thumbs>, plugins: Option<&PluginTiles>, selected: &[String], sample: Option<&mut MusicPainter<'_>>) -> DrawList
{
    let mut blocks = scene_blocks_with_music(s, p, id, g, content, thumbs, plugins, focus, sample);
    let accent = crate::native_ui::render::input::focus_border_color(&p.desktop_appearance.accent_color);
    let radius = p.corner_radius.min(8) as f32;
    if let Some(focus) = focus
    {
        if let Some(block) = blocks.iter_mut().rev().find(|block| block.id == focus)
        {
            // 焦点边框画在该块自己的指令末尾：和内容同层，随块一起被抬到最上层。
            let r = block.rect;
            let inner = Rect::new(r.x + 0.5, r.y + 0.5, (r.width - 1.).max(0.), (r.height - 1.).max(0.));
            // 主题冷光（decoration.light）：原生桌面上唯一稳定的「活动表面」是焦点块，冷光跟随焦点描边。
            let glow = crate::native_ui::render::theme::resolve(p).decor.light;
            if let Some((color, intensity)) = glow
            {
                let alpha = (intensity / 100.).clamp(0., 1.);
                for spread in [2.0f32, 1.0f32]
                {
                    let halo = Rect::new(r.x - spread, r.y - spread, r.width + spread * 2., r.height + spread * 2.);
                    block.list.push(DrawCommand::StrokeRoundRect { rect: halo, radius: radius + spread, width: 1., color: color.with_alpha(alpha * if spread > 1. { 0.35 } else { 0.6 }) });
                }
            }
            block.list.push(DrawCommand::StrokeRoundRect { rect: inner, radius: (radius - 0.5).max(0.), width: 1., color: accent });
        }
    }
    // 选择描边：按身份找成员/项目的可见矩形，join 之后叠在内容之上。
    let accent = crate::native_ui::render::input::focus_border_color(&p.desktop_appearance.accent_color);
    let mut outlines: Vec<Rect> = Vec::new();
    if !selected.is_empty()
    {
        for block in blocks.iter()
        {
            if block.kind == crate::native_ui::render::input::TargetKind::Item && selected.iter().any(|id| id == &block.id)
            {
                outlines.push(block.rect);
            }
            for (member, rect) in block.members.iter()
            {
                if selected.iter().any(|id| id == member)
                {
                    outlines.push(*rect);
                }
            }
        }
    }
    let mut list = join(blocks);
    for rect in outlines
    {
        let inset = 1.0;
        list.push(DrawCommand::StrokeRoundRect { rect: Rect::new(rect.x + inset, rect.y + inset, (rect.width - inset * 2.).max(0.), (rect.height - inset * 2.).max(0.)), radius: 4., width: 2., color: accent });
    }
    append_overlay(&mut list, p, g);
    list
}

/// 实际用于焦点边框的颜色（报告与绘制共用同一个值）。
pub(in crate::native_ui::render) fn focus_border_hex(p: &ApplicationPreferences) -> String { crate::native_ui::render::input::focus_border_color(&p.desktop_appearance.accent_color).to_hex_rgb() }

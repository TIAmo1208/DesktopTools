//! 常驻桌面逐屏输入会话：只判定界面态和命令，不执行窗口副作用。

use crate::contracts::{ComponentInstanceSnapshot, WorkspaceSnapshot, settings::ApplicationPreferences};
use crate::native_ui::render::{
    content::{Content, collect_bands, collect_scroll_from_pointer, weather_bar_fraction, weather_bar_grab},
    draw::Rect,
    geometry::HostGeometry,
    input::{FocusAction, FocusState, Hit, HitRegion, HitScene, ItemPress, Selection, TargetKind, select_and_press},
    workspace_scene::{component_content_box, component_control_at, music_control_at},
};

/// 常驻会话组唯一持有跨屏内容；后台读盘结果由适配器写回这一处。
pub(super) struct DesktopSession
{
    pub(super) content: Option<Content>,
}

impl DesktopSession
{
    /// 每步使用同一份跨屏内容，仅更新消息目标屏的界面态。
    pub(super) fn step(&self, surface: &mut SurfaceSession, event: &SurfaceEvent<'_>) -> (StepOutcome, Vec<Command>) { surface.step(event, self.content.as_ref()) }
}

/// 适配器每次交付一个已翻译的判定阶段。
pub(super) enum SurfaceEvent<'a>
{
    Select(SelectEvent<'a>),
    Control
    {
        input: ControlInput,
        view: ControlView<'a>,
    },
}

/// 左键按下的选择阶段，命中和命中图仅在这一步借用。
pub(super) struct SelectEvent<'a>
{
    pub(super) point_dip: (f32, f32),
    pub(super) hit: Option<&'a Hit>,
    pub(super) ctrl: bool,
    pub(super) shift: bool,
    pub(super) now_ms: u64,
    pub(super) hits: &'a HitScene,
}

/// 控件阶段：按下、正在拖动滚动条，或滚轮。
pub(super) enum ControlInput
{
    Down,
    Drag,
    Wheel(i16),
}

/// 当步命中与绘制事实；只借用快照与偏好，不持有窗口或绘图资源。
pub(super) struct ControlView<'a>
{
    pub(super) scene: &'a WorkspaceSnapshot,
    pub(super) prefs: &'a ApplicationPreferences,
    pub(super) monitor: &'a str,
    pub(super) desktop: HostGeometry,
    pub(super) point_dip: (f32, f32),
    pub(super) top: Option<&'a Hit>,
    pub(super) music_buttons: Option<[Rect; 3]>,
}

impl ControlView<'_>
{
    /// 只让最上层组件接收控件输入，保持被盖住的组件不可命中。
    fn top_component(&self) -> Option<&ComponentInstanceSnapshot>
    {
        let top = self.top.filter(|hit| hit.kind == TargetKind::Component)?;
        self.scene.components.iter().find(|component| component.instance_id == top.id)
    }

    /// 命中控件的几何与绘制同源；音乐按钮优先用最后实际绘制的位置。
    pub(super) fn control_under(&self, content: &Content) -> Option<(String, String)>
    {
        let component = self.top_component()?;
        let instance = &component.instance_id;
        let control = if component.component_id == "official.music-control"
        {
            music_control_at(self.scene, self.prefs, self.desktop, instance, content, self.point_dip, self.music_buttons)
        }
        else
        {
            component_control_at(self.scene, self.prefs, self.desktop, component, content, self.point_dip)
        }?;
        Some((instance.clone(), control))
    }

    /// 获取某个实例的当前内容盒；已抓取滚动条可在内容盒外继续拖动。
    fn content_box(&self, instance: &str) -> Option<Rect> { component_content_box(self.scene, self.prefs, self.monitor, self.desktop, instance) }
}

/// 按返回顺序应用于当前屏的适配器命令。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Command
{
    RebuildHits,
    Invalidate,
    Window(WindowCommand),
}

/// 窗口副作用：向辅助技术播报或捕获鼠标。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum WindowCommand
{
    Announce(String),
    Capture,
}

/// 执行命令后是否继续分派当前消息。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum StepOutcome
{
    /// 已消费；当前切片的早退仍由适配器处理，不返回这一结果。
    Consumed,
    FallThrough,
}

/// 框选的起点、当前点和起点容器；无容器表示桌面。
type Marquee = ((f32, f32), (f32, f32), Option<String>);

/// 逐屏选择、焦点、项目按压与框选的唯一所有者；尚未迁移的消息从这里读写同一份状态。
#[derive(Default)]
pub(super) struct SurfaceSession
{
    pub(super) selection: Selection,
    pub(super) focus: FocusState,
    pub(super) press: Option<ItemPress>,
    pub(super) marquee: Option<Marquee>,
    /// 等待松开确认的控件，以及已抓住的滚动条和轴向抓取偏移。
    pub(super) pressed_control: Option<(String, String)>,
    pub(super) scroll_drag: Option<(String, f32)>,
}

impl SurfaceSession
{
    /// 更新本屏状态；调用方必须先执行选择阶段的命令，再用新命中图处理控件。
    fn step(&mut self, event: &SurfaceEvent<'_>, content: Option<&Content>) -> (StepOutcome, Vec<Command>)
    {
        let mut commands = Vec::new();
        match event
        {
            SurfaceEvent::Select(event) => self.select(event, &mut commands),
            SurfaceEvent::Control { input, view } =>
            {
                if let Some(content) = content
                {
                    match *input
                    {
                        ControlInput::Down => self.control_down(view, content, &mut commands),
                        ControlInput::Drag => self.scroll_drag(view, content, &mut commands),
                        ControlInput::Wheel(delta) => Self::wheel(view, content, delta, &mut commands),
                    }
                }
            }
        }
        (StepOutcome::FallThrough, commands)
    }

    /// 选择和焦点仍用左键刚按下时的命中；焦点变化后由适配器重建命中图。
    fn select(&mut self, event: &SelectEvent<'_>, commands: &mut Vec<Command>)
    {
        let SelectEvent { point_dip, hit, ctrl, shift, now_ms: _now_ms, hits } = *event;
        let (changed, press) = select_and_press(hits, &mut self.selection, hit, point_dip, ctrl, shift);
        self.press = press;
        if changed
        {
            commands.push(Command::Invalidate);
            commands.push(Command::Window(WindowCommand::Announce(selection_summary(self.selection.ids()))));
        }

        // 空白或围栏内容准备框选；移动越过阈值才生效。
        self.marquee = match hit
        {
            None => Some((point_dip, point_dip, None)),
            Some(hit) if hit.kind == TargetKind::Background => Some((point_dip, point_dip, None)),
            Some(hit) if hit.kind == TargetKind::Fence && hit.region == HitRegion::Content => Some((point_dip, point_dip, Some(hit.id.clone()))),
            _ => None,
        };
        if self.focus.apply(FocusAction::Click, hits, hit).is_some()
        {
            commands.push(Command::RebuildHits);
            commands.push(Command::Invalidate);
        }
    }

    /// 按下先设底色、保存抓取点，再捕获并标脏；不要合并适配器已做过的初次捕获。
    fn control_down(&mut self, view: &ControlView<'_>, content: &Content, commands: &mut Vec<Command>)
    {
        let Some((instance, control)) = view.control_under(content)
        else
        {
            return;
        };
        let (x, y) = view.point_dip;
        content.set_pressed(&instance, Some(&control));
        self.pressed_control = Some((instance.clone(), control.clone()));
        let scrollbar = match control.as_str()
        {
            "scrollbar" => view.content_box(&instance).is_some_and(|area| {
                let list = collect_bands(area).0;
                let Some((track, thumb)) = content.collect_scrollbar(list, &instance)
                else
                {
                    return false;
                };
                if thumb.contains(x, y)
                {
                    self.scroll_drag = Some((instance.clone(), y - thumb.y));
                }
                else if track.contains(x, y)
                {
                    let grab = thumb.height / 2.;
                    let max = content.collect_scroll_max(list, &instance);
                    content.set_collect_scroll(&instance, collect_scroll_from_pointer(list, max, y, grab));
                    self.scroll_drag = Some((instance.clone(), grab));
                }
                true
            }),
            "weather-scrollbar" => view
                .content_box(&instance)
                .and_then(|area| {
                    let (track, thumb) = content.weather_scrollbar(&instance, area)?;
                    let grab = weather_bar_grab(track, thumb, (x, y));
                    content.set_weather_scroll_fraction(&instance, area, weather_bar_fraction(track, thumb, x, grab));
                    self.scroll_drag = Some((instance.clone(), grab));
                    Some(())
                })
                .is_some(),
            _ => false,
        };
        if scrollbar
        {
            commands.push(Command::Window(WindowCommand::Capture));
        }
        commands.push(Command::Invalidate);
    }

    /// 滚动条已抓取且左键仍按下时跟随指针；收集箱纵向、天气横向。
    fn scroll_drag(&self, view: &ControlView<'_>, content: &Content, commands: &mut Vec<Command>)
    {
        let Some((instance, grab)) = self.scroll_drag.as_ref()
        else
        {
            return;
        };
        let Some(component) = view.scene.components.iter().find(|component| component.instance_id == *instance)
        else
        {
            return;
        };
        let Some(area) = view.content_box(instance)
        else
        {
            return;
        };
        if component.component_id == "official.weather"
        {
            let Some((track, thumb)) = content.weather_scrollbar(instance, area)
            else
            {
                return;
            };
            content.set_weather_scroll_fraction(instance, area, weather_bar_fraction(track, thumb, view.point_dip.0, *grab));
        }
        else
        {
            let list = collect_bands(area).0;
            let max = content.collect_scroll_max(list, instance);
            content.set_collect_scroll(instance, collect_scroll_from_pointer(list, max, view.point_dip.1, *grab));
        }
        commands.push(Command::Invalidate);
    }

    /// 滚轮只交给最上层组件的内容盒；围栏、门户和调参已由适配器优先处理。
    fn wheel(view: &ControlView<'_>, content: &Content, delta: i16, commands: &mut Vec<Command>)
    {
        let Some(component) = view.top_component()
        else
        {
            return;
        };
        let instance = &component.instance_id;
        let Some(area) = view.content_box(instance)
        else
        {
            return;
        };
        if !area.contains(view.point_dip.0, view.point_dip.1)
        {
            return;
        }
        let step = -(delta as f32) / 120.0 * 48.0;
        match component.component_id.as_str()
        {
            "official.collect-box" =>
            {
                let list = collect_bands(area).0;
                let max = content.collect_scroll_max(list, instance);
                let next = (content.collect_scroll(instance) + step).clamp(0., max);
                content.set_collect_scroll(instance, next);
            }
            "official.debug-test" if content.scroll_debug(instance, area, view.prefs.debug_show_details, step) =>
            {}
            "official.weather" if content.weather_hourly_contains(instance, area, view.point_dip) =>
            {
                content.scroll_weather(instance, area, step);
            }
            _ => return,
        }
        commands.push(Command::Invalidate);
    }
}

/// 选择集合的读屏摘要：报数量与前几个名称，长列表不刷屏。
pub(super) fn selection_summary(selection: &[String]) -> String
{
    if selection.is_empty()
    {
        return "桌面工作区，未选择".into();
    }
    let names: Vec<String> = selection.iter().take(5).map(|reference| reference_label(reference)).collect();
    let more = if selection.len() > 5 { format!(" 等 {} 项", selection.len()) } else { String::new() };
    format!("已选中 {} 项：{}{}", selection.len(), names.join("、"), more)
}

/// 项目引用 → 读屏用的显示名：路径取文件名，其它引用（PIDL 等）原样。
pub(super) fn reference_label(reference: &str) -> String { std::path::Path::new(reference).file_name().and_then(|name| name.to_str()).filter(|name| !name.is_empty()).map(str::to_string).unwrap_or_else(|| reference.to_string()) }

#[cfg(test)]
#[path = "session_controls_test.rs"]
mod control_tests;

#[cfg(test)]
mod tests
{
    use super::*;
    use crate::native_ui::render::{draw::Rect, input::HitEntry};

    #[test]
    fn mouse_down_session_matches_resident_decisions()
    {
        // 固定命中图，两条路径共用；框选区域与项目/成员是各自独立的命中。
        let hits = HitScene::new(vec![HitEntry::new("background", TargetKind::Background, Rect::new(0., 0., 300., 200.), 0., vec![], 1, i32::MIN, None), HitEntry::new("item-1", TargetKind::Item, Rect::new(10., 10., 30., 30.), 0., vec![], 70, 0, None), HitEntry::new("item-2", TargetKind::Item, Rect::new(50., 10., 30., 30.), 0., vec![], 70, 0, None), HitEntry::new("fence", TargetKind::Fence, Rect::new(100., 10., 160., 150.), 28., vec![("member-1".into(), Rect::new(110., 50., 20., 20.)), ("member-2".into(), Rect::new(140., 50., 20., 20.)), ("member-3".into(), Rect::new(170., 50., 20., 20.))], 50, 0, None)], None);
        // 连续六步：Ctrl 有已选项目、背景会清空，Shift 有同围栏的选择锚点。
        let clicks = [("点项目", (15., 15.), false, false, HitRegion::Content, &["item-1"][..]), ("Ctrl 加选", (55., 15.), true, false, HitRegion::Content, &["item-1", "item-2"][..]), ("点背景", (5., 5.), false, false, HitRegion::Background, &[][..]), ("点围栏成员", (115., 55.), false, false, HitRegion::Member("member-1".into()), &["member-1"][..]), ("Shift 扩选", (175., 55.), false, true, HitRegion::Member("member-3".into()), &["member-1", "member-2", "member-3"][..]), ("点围栏标题", (115., 15.), false, false, HitRegion::Header, &[][..])];
        let desktop_session = DesktopSession { content: None };
        let mut session = SurfaceSession::default();
        let mut selection = Selection::default();
        let mut focus = FocusState::default();
        for (index, (label, point_dip, ctrl, shift, region, ids)) in clicks.into_iter().enumerate()
        {
            let hit = hits.hit(point_dip.0, point_dip.1).expect(label);
            assert_eq!(hit.region, region, "{label}");
            let event = SurfaceEvent::Select(SelectEvent { point_dip, hit: Some(&hit), ctrl, shift, now_ms: index as u64, hits: &hits });
            let (outcome, commands) = desktop_session.step(&mut session, &event);

            // 旧路径直接调用底层判定；另外钉住命令序，不能把播报移到重建之后。
            let (changed, press) = select_and_press(&hits, &mut selection, Some(&hit), point_dip, ctrl, shift);
            let marquee = (hit.kind == TargetKind::Background).then_some((point_dip, point_dip, None));
            let mut expected = Vec::new();
            if changed
            {
                expected.push(Command::Invalidate);
                expected.push(Command::Window(WindowCommand::Announce(selection_summary(selection.ids()))));
            }
            if focus.apply(FocusAction::Click, &hits, Some(&hit)).is_some()
            {
                expected.push(Command::RebuildHits);
                expected.push(Command::Invalidate);
            }
            assert_eq!(selection.ids(), ids, "{label}：样例选择");
            assert_eq!(session.selection.ids(), selection.ids(), "{label}：选择");
            assert_eq!(session.focus.focused_id(), focus.focused_id(), "{label}：焦点");
            assert_eq!(session.press.is_some(), press.is_some(), "{label}：按压");
            assert_eq!(session.marquee, marquee, "{label}：框选");
            assert_eq!(commands, expected, "{label}：命令顺序与播报文本");
            assert_eq!(outcome, StepOutcome::FallThrough, "{label}：继续分派");
        }
    }
}

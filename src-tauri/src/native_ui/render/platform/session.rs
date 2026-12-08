//! 常驻桌面逐屏输入会话：只判定界面态和命令，不执行窗口副作用。

use crate::native_ui::render::input::{FocusAction, FocusState, Hit, HitRegion, HitScene, ItemPress, Selection, TargetKind, select_and_press};

/// 适配器翻译后的一次左键按下，命中和命中图仅在这一步借用。
pub(super) struct SurfaceEvent<'a>
{
    pub(super) point_dip: (f32, f32),
    pub(super) hit: Option<&'a Hit>,
    pub(super) ctrl: bool,
    pub(super) shift: bool,
    pub(super) now_ms: u64,
    pub(super) hits: &'a HitScene,
}

/// 按返回顺序应用于当前屏的适配器命令。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Command
{
    RebuildHits,
    Invalidate,
    Window(WindowCommand),
}

/// 窗口副作用，当前只需要向辅助技术播报文本。
#[derive(Debug, PartialEq, Eq)]
pub(super) enum WindowCommand
{
    Announce(String),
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
}

impl SurfaceSession
{
    /// 更新当前屏的左键按下状态，不改命中图；适配器先应用命令，再处理控件等后续路径。
    pub(super) fn step(&mut self, event: &SurfaceEvent<'_>) -> (StepOutcome, Vec<Command>)
    {
        let SurfaceEvent { point_dip, hit, ctrl, shift, now_ms: _now_ms, hits } = *event;
        let (changed, press) = select_and_press(hits, &mut self.selection, hit, point_dip, ctrl, shift);
        self.press = press;
        let mut commands = Vec::new();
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
        (StepOutcome::FallThrough, commands)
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
        let mut session = SurfaceSession::default();
        let mut selection = Selection::default();
        let mut focus = FocusState::default();
        for (index, (label, point_dip, ctrl, shift, region, ids)) in clicks.into_iter().enumerate()
        {
            let hit = hits.hit(point_dip.0, point_dip.1).expect(label);
            assert_eq!(hit.region, region, "{label}");
            let event = SurfaceEvent { point_dip, hit: Some(&hit), ctrl, shift, now_ms: index as u64, hits: &hits };
            let (outcome, commands) = session.step(&event);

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

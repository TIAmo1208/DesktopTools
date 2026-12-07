//! 待办格子内容：行布局、绘制、命中与滚动。绘制与命中共用同一份行几何，不做两套推算。
use super::*;
use crate::backend::features::todo::model::{self, TodoFilter, TodoRow, TodoStatus};
use crate::backend::features::todo::{TodoSeverity, TodoTask};

/// 待办列表行的命中区：勾选与正文是两个独立命中面，互不串扰。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TodoHitZone
{
    Checkbox,
    Body,
}

/// 待办格子的一次行布局：完整矩形用于绘制文字，可见矩形用于裁剪与命中。
#[derive(Clone, Debug)]
pub(in crate::native_ui::render) struct TodoRowLayout
{
    pub row: TodoRow,
    pub full: Rect,
    pub visible: Rect,
    /// 勾选命中区（28×28），独立于可视勾选框。
    pub checkbox: Rect,
}

/// 待办内容的状态文案：只描述时间事实，不写「高优先级」这类等级重复。
fn status_text(status: &TodoStatus) -> String
{
    match status
    {
        TodoStatus::Overdue { minutes } => format!("逾期 {}", duration_text(*minutes)),
        TodoStatus::DueToday { hhmm } => format!("今天 {hhmm} 到期"),
        TodoStatus::Reminder { hhmm } => format!("提醒 {hhmm}"),
        TodoStatus::Pending => "待处理".to_string(),
        TodoStatus::Completed { hhmm } if hhmm.is_empty() => "已完成".to_string(),
        TodoStatus::Completed { hhmm } => format!("已完成 {hhmm}"),
    }
}

/// 逾期时长：不足一小时按分钟，超过按小时取整。
fn duration_text(minutes: i64) -> String
{
    if minutes < 60
    {
        format!("{minutes} 分钟")
    }
    else if minutes < 60 * 24
    {
        format!("{} 小时", minutes / 60)
    }
    else
    {
        format!("{} 天", minutes / (60 * 24))
    }
}

/// 等级色：绘制只用圆点承载等级，不重复写文字。
fn severity_color(severity: TodoSeverity, base: Color) -> Color
{
    match severity
    {
        TodoSeverity::High => Color::rgba(0xd9, 0x53, 0x4f, 0xff),   // 高：等级红。
        TodoSeverity::Medium => Color::rgba(0xd8, 0x9b, 0x2f, 0xff), // 中：琥珀。
        TodoSeverity::Low => base.with_alpha(0.55),                  // 低：中性色。
    }
}

/// 按内容盒宽度算一行的高度：窄版子任务两行排列，其余按是否需要标签与状态行决定。
fn row_height(row: &TodoRow, narrow: bool) -> f32
{
    let title_h = 18.;
    let meta_h = 16.;
    if row.depth == 0
    {
        // 父行：标题行 + 标签与状态行；进度摘要另占一行。
        if row.progress.is_some() { title_h + meta_h + meta_h + 12. } else { title_h + meta_h + 12. }
    }
    else if narrow && (!row.tags.is_empty() || row.due_label.is_some() || row.overflow_tags > 0)
    {
        // 窄版子行两行：首行勾选/等级/标题，次行标签与时间。
        title_h + meta_h + 10.
    }
    else
    {
        title_h + 10.
    }
}

/// 一次算出全部可见行：滚动偏移、完整矩形与裁剪后的可见矩形、勾选命中区。
fn layout_rows(rows: &[TodoRow], area: Rect, scroll: f32, narrow: bool) -> Vec<TodoRowLayout>
{
    let mut layout = Vec::new(); // 当前滚动的可见行。
    let mut y = 2f32; // 列表首行上内距。
    for row in rows
    {
        let height = row_height(row, narrow);
        let top = area.y + y - scroll;
        let bottom = top + height;
        if bottom > area.y && top < area.bottom()
        {
            let clipped_top = top.max(area.y);
            let clipped_bottom = bottom.min(area.bottom());
            let full = Rect::new(area.x + 6., top, (area.width - 12.).max(0.), height);
            // 勾选命中区以 16 的可视勾选框为中心，左右各扩 6 得到 28。
            let checkbox = Rect::new(full.x - 6., top + (18. - 16.) / 2., 28., 28.);
            layout.push(TodoRowLayout { row: row.clone(), full, visible: Rect::new(full.x, clipped_top, full.width, clipped_bottom - clipped_top), checkbox });
        }
        y += height + 4.;
    }
    layout
}

/// 列表内容总高：滚动上限的唯一来源，与布局用同一套行高。
fn total_height(rows: &[TodoRow], narrow: bool) -> f32
{
    let mut total = 2f32;
    for row in rows
    {
        total += row_height(row, narrow) + 4.;
    }
    total
}

/// 指针落点换算为滚动偏移：抓取偏移 `grab` 保持按住时的相对位置。
pub(in crate::native_ui::render) fn scroll_from_pointer(area: Rect, scroll_max: f32, pointer_y: f32, grab: f32) -> f32
{
    let total = (area.height + scroll_max).max(1.); // 内容总高 = 内容盒高 + 可滚动范围。
    let thumb_h = (area.height * area.height / total).max(16.).min(area.height);
    let travel = (area.height - thumb_h).max(0.);
    if travel <= 0. || scroll_max <= 0.
    {
        return 0.;
    }
    ((pointer_y - area.y - grab) / travel).clamp(0., 1.) * scroll_max
}

/// 待办格子视图：筛选与「显示已完成」来自组件 state，滚动只在会话内。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TodoView
{
    pub filter: TodoFilter,
}

impl Default for TodoView
{
    fn default() -> Self { Self { filter: TodoFilter::All } }
}

/// 从组件状态解析视图；非法或缺失字段回落「全部」。
pub fn view_from_state(state: &Value) -> TodoView
{
    let filter = match state.get("filter").and_then(Value::as_str)
    {
        Some("today") => TodoFilter::Today,
        Some("overdue") => TodoFilter::Overdue,
        Some("completed") => TodoFilter::Completed,
        _ => TodoFilter::All,
    };
    TodoView { filter }
}

impl Content
{
    /// 待办实例的滚动偏移：会话内保存，不写组件状态。
    pub(in crate::native_ui::render) fn todo_scroll(&self, instance: &str) -> f32 { self.todo_scrolls.borrow().get(instance).copied().unwrap_or(0.) }

    /// 写入待办滚动偏移并钳到当前上限。
    pub(in crate::native_ui::render) fn set_todo_scroll(&self, instance: &str, value: f32) { self.todo_scrolls.borrow_mut().insert(instance.to_string(), value.max(0.)); }

    /// 待办实例当前视图：菜单读取筛选项时用。
    pub(in crate::native_ui::render) fn todo_view(&self, instance: &str) -> Option<TodoView> { self.todo_views.get(instance).copied() }

    /// 某实例的可见行：按实例筛选投影，绘制与命中共用。
    fn todo_rows_for(&self, instance: &str, now: i64) -> Vec<TodoRow>
    {
        let view = self.todo_views.get(instance).copied().unwrap_or_default();
        model::rows(&self.todo_tasks, view.filter, now)
    }

    /// 待办列表的滚动上限。
    pub(in crate::native_ui::render) fn todo_scroll_max(&self, area: Rect, instance: &str, now: i64) -> f32
    {
        let rows = self.todo_rows_for(instance, now);
        let narrow = area.width < 300.;
        (total_height(&rows, narrow) - area.height).max(0.)
    }

    /// 滚动条槽与滑块几何；不足一屏时返回 None。
    pub(in crate::native_ui::render) fn todo_scrollbar(&self, area: Rect, instance: &str, now: i64) -> Option<(Rect, Rect)>
    {
        let scroll_max = self.todo_scroll_max(area, instance, now);
        if scroll_max <= 0.
        {
            return None;
        }
        let total = (area.height + scroll_max).max(1.);
        let thumb_h = (area.height * area.height / total).max(16.).min(area.height);
        let travel = (area.height - thumb_h).max(0.);
        let progress = (self.todo_scroll(instance) / scroll_max).clamp(0., 1.);
        Some((Rect::new(area.right() - 4., area.y, 4., area.height), Rect::new(area.right() - 4., area.y + travel * progress, 4., thumb_h)))
    }

    /// 指针命中的待办行与命中区；落在行间距或列表外返回 None。
    pub(in crate::native_ui::render) fn todo_row_hit(&self, area: Rect, instance: &str, point: (f32, f32), now: i64) -> Option<(String, Option<String>, TodoHitZone)>
    {
        let rows = self.todo_rows_for(instance, now);
        let narrow = area.width < 300.;
        let scroll = self.todo_scroll(instance);
        layout_rows(&rows, area, scroll, narrow).into_iter().find_map(|layout| {
            if !layout.visible.contains(point.0, point.1)
            {
                return None;
            }
            // 勾选区优先于正文，保证点勾选只完成、不开窗。
            let zone = if layout.checkbox.contains(point.0, point.1) { TodoHitZone::Checkbox } else { TodoHitZone::Body };
            Some((layout.row.task_id.clone(), layout.row.subtask_id.clone(), zone))
        })
    }

    /// 待办格子绘制入口：筛选头、行列表、进度与滚动条。
    pub(super) fn draw_todo(&self, list: &mut DrawList, area: Rect, id: &str, color: Color, params: &crate::native_ui::render::ui_params::UiParams, now: i64)
    {
        let title_size = params.len("official.todo.row.title.fontSize", 12., 6., 32.);
        let meta_size = params.len("official.todo.row.meta.fontSize", 11., 6., 32.);
        let check_size = params.len("official.todo.check.size", 16., 10., 28.);
        let narrow = area.width < 300.;

        // 读取失败优先：不把读取失败伪装成空列表。
        if let Some(note) = &self.todo_note
        {
            list.note_box(crate::native_ui::render::geometry_dump::keys::TODO_EMPTY, area);
            list.push(DrawCommand::Caption { rect: Rect::new(area.x, area.y, area.width, 20.), text: note.clone(), size: 13., weight: 400, color, align: TextAlign::Start });
            return;
        }
        let rows = self.todo_rows_for(id, now);
        let scroll = self.todo_scroll(id);

        // 筛选头：窄版只显示当前项，宽版平铺四项。
        let head = Rect::new(area.x, area.y, area.width, 26.);
        let labels = [(TodoFilter::All, "全部"), (TodoFilter::Today, "今天"), (TodoFilter::Overdue, "逾期"), (TodoFilter::Completed, "已完成")];
        let view = self.todo_views.get(id).copied().unwrap_or_default();
        if narrow
        {
            let current = labels.iter().find(|(filter, _)| *filter == view.filter).map(|(_, label)| *label).unwrap_or("全部");
            list.note_box(crate::native_ui::render::geometry_dump::keys::TODO_FILTER, head);
            list.push(DrawCommand::Caption { rect: Rect::new(head.x, head.y + 3., head.width - 16., 20.), text: format!("{current} ▾"), size: 12., weight: 500, color, align: TextAlign::Start });
        }
        else
        {
            let step = head.width / labels.len() as f32;
            list.note_box(crate::native_ui::render::geometry_dump::keys::TODO_FILTER, head);
            for (index, (filter, label)) in labels.into_iter().enumerate()
            {
                let cell = Rect::new(head.x + step * index as f32, head.y, step, 26.);
                let active = filter == view.filter;
                if active
                {
                    // 当前项的强调下划线；不铺底色，避免盖住行内容。
                    list.push(DrawCommand::FillRoundRect { rect: Rect::new(cell.x + 2., cell.y + 22., (cell.width - 4.).max(0.), 2.), radius: 1., color: color.with_alpha(0.9) });
                }
                list.push(DrawCommand::Caption { rect: Rect::new(cell.x, cell.y + 3., cell.width, 20.), text: label.to_string(), size: 12., weight: if active { 600 } else { 400 }, color: if active { color } else { color.with_alpha(0.7) }, align: TextAlign::Center });
            }
        }

        let body = Rect::new(area.x, area.y + 30., area.width, (area.height - 30.).max(0.));
        if body.height <= 0.
        {
            return;
        }
        if rows.is_empty()
        {
            // 空态与筛选无匹配分开：前者给「新建」，后者给「清除筛选」。
            let message = if view.filter == TodoFilter::All { "暂无待办" } else { "无匹配待办" };
            list.note_box(crate::native_ui::render::geometry_dump::keys::TODO_EMPTY, body);
            list.push(DrawCommand::Caption { rect: Rect::new(body.x, body.y + 8., body.width, 20.), text: message.to_string(), size: 13., weight: 400, color: color.with_alpha(0.7), align: TextAlign::Start });
            return;
        }

        list.note_box(crate::native_ui::render::geometry_dump::keys::TODO_LIST, body);
        list.push(DrawCommand::PushClip { rect: body });
        for layout in layout_rows(&rows, body, scroll, narrow)
        {
            let row = &layout.row;
            let rect = layout.full;
            // 已完成行整体降透明度并加删除线。
            if row.done
            {
                list.push(DrawCommand::PushOpacity { opacity: 0.45 });
            }
            if layout.row.depth == 0 && self.hover_press(id).0.is_some_and(|key| key == format!("todo:{}", row.task_id))
            {
                // 悬停行底色：只在指针停在当前行时铺一层浅底。
                list.push(DrawCommand::FillRoundRect { rect: Rect::new(rect.x - 4., rect.y, (rect.width + 8.).max(0.), rect.height - 2.), radius: 3., color: color.with_alpha(0.08) });
            }
            let indent = if row.depth == 0 { 0. } else { 16. };
            // 勾选框：16×16 描边方框，完成后填等级色。
            let check = Rect::new(rect.x + indent, rect.y + 1., check_size, check_size);
            list.push(DrawCommand::StrokeRoundRect { rect: check, radius: 2., width: 1.2, color: color.with_alpha(0.55) });
            if row.done
            {
                list.push(DrawCommand::FillRoundRect { rect: Rect::new(check.x + 2., check.y + 2., check.width - 4., check.height - 4.), radius: 1.5, color: severity_color(row.severity, color) });
            }
            // 等级色点：父 8px、子 6px，只承载等级，不重复写文字。
            let dot_size = if row.depth == 0 { 8. } else { 6. };
            let dot = Rect::new(check.right() + 8., rect.y + 5. + (8. - dot_size) / 2., dot_size, dot_size);
            list.push(DrawCommand::FillRoundRect { rect: dot, radius: dot_size / 2., color: severity_color(row.severity, color) });

            let text_x = dot.right() + 8.;
            let text_w = (rect.right() - text_x).max(0.);
            list.push_tagged(crate::native_ui::render::geometry_dump::keys::TODO_ITEM_TITLE, DrawCommand::Caption { rect: Rect::new(text_x, rect.y + 2., text_w, 18.), text: row.title.clone(), size: title_size, weight: 400, color, align: TextAlign::Start });
            if row.done && text_w > 0.
            {
                // 删除线：文字中线画一条 1px 线，不为此新增 DrawCommand 变体。
                let line = Rect::new(text_x, rect.y + 2. + title_size * 0.62, text_w, 1.);
                list.push(DrawCommand::FillRoundRect { rect: line, radius: 0., color: color.with_alpha(0.6) });
            }

            // 次行：标签徽标 + 状态文案（父行），或标签与到期时间（窄版子行）。
            let meta_y = rect.y + 18.;
            let mut cursor = text_x;
            for tag in &row.tags
            {
                let width = (tag.chars().count() as f32 * meta_size * 0.62 + 10.).min(72.);
                if cursor + width > rect.right() - 60.
                {
                    break;
                }
                list.push(DrawCommand::StrokeRoundRect { rect: Rect::new(cursor, meta_y, width, 14.), radius: 3., width: 1., color: color.with_alpha(0.28) });
                list.push(DrawCommand::Caption { rect: Rect::new(cursor + 4., meta_y, width - 8., 14.), text: tag.clone(), size: meta_size, weight: 400, color: color.with_alpha(0.8), align: TextAlign::Center });
                cursor += width + 4.;
            }
            if row.overflow_tags > 0
            {
                list.push(DrawCommand::Caption { rect: Rect::new(cursor, meta_y, 28., 14.), text: format!("+{}", row.overflow_tags), size: meta_size, weight: 400, color: color.with_alpha(0.7), align: TextAlign::Start });
            }
            let status = status_text(&row.status);
            let status_w = (status.chars().count() as f32 * meta_size * 0.7).min(rect.width * 0.5);
            list.push_tagged(crate::native_ui::render::geometry_dump::keys::TODO_ITEM_STATUS, DrawCommand::Caption { rect: Rect::new(rect.right() - status_w, meta_y, status_w, 14.), text: status, size: meta_size, weight: 400, color: color.with_alpha(0.75), align: TextAlign::End });
            // 父任务的子任务进度摘要。
            if let Some((done, total)) = row.progress
            {
                list.push(DrawCommand::Caption { rect: Rect::new(text_x, meta_y + 16., (rect.right() - text_x).max(0.), 14.), text: format!("子任务 {done}/{total}"), size: meta_size, weight: 400, color: color.with_alpha(0.6), align: TextAlign::Start });
            }
            if row.done
            {
                list.push(DrawCommand::PopOpacity);
            }
        }
        list.push(DrawCommand::PopClip);
        // 覆盖式滚动条：内容超出时画在列表右侧。
        if let Some((_, thumb)) = self.todo_scrollbar(body, id, now)
        {
            let (hover, press) = self.hover_press(id);
            let alpha = if press.as_deref() == Some("todo-scrollbar")
            {
                0.75
            }
            else if hover.as_deref() == Some("todo-scrollbar")
            {
                0.6
            }
            else
            {
                0.45
            };
            list.push(DrawCommand::FillRoundRect { rect: thumb, radius: 2., color: color.with_alpha(alpha) });
        }
    }
}

/// 待办浮岛卡的一行：只读快照，浮岛不持有任务事实。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TodoIslandRow
{
    pub task_id: String,           // 父任务标识（勾选与开窗的稳定身份）。
    pub subtask_id: Option<String>, // 子任务行标识，父行为 None。
    pub depth: u8,                 // 0 父任务，1 子任务。
    pub title: String,             // 行标题。
    pub done: bool,                // 完成态。
    pub status: String,            // 已算好的状态文案。
}

/// 浮岛卡的待办投影：收起时只取前 `limit` 条父任务及它们的子任务。
pub fn island_rows(tasks: &[TodoTask], now: i64, collapsed: bool, limit: usize) -> Vec<TodoIslandRow>
{
    let all = model::rows(tasks, TodoFilter::All, now);
    let mut out = Vec::new(); // 按列表顺序展开的父/子行。
    let mut parents = 0usize; // 已放入的父任务数，收起时用于截断。
    for row in all
    {
        if row.depth == 0
        {
            if collapsed && parents >= limit
            {
                break;
            }
            parents += 1;
        }
        out.push(TodoIslandRow { task_id: row.task_id, subtask_id: row.subtask_id, depth: row.depth, title: row.title, done: row.done, status: status_text(&row.status) });
    }
    out
}

#[cfg(test)]
mod tests
{
    use super::*;

    /// 构造一条父行的最小样本。
    fn row(title: &str, depth: u8, tag_count: usize) -> TodoRow { TodoRow { task_id: "t1".into(), subtask_id: (depth == 1).then(|| "s1".to_string()), depth, title: title.into(), severity: TodoSeverity::Medium, tags: (0..tag_count).map(|i| format!("标签{i}")).collect(), overflow_tags: 0, done: false, status: TodoStatus::Pending, due_label: None, progress: None } }

    #[test]
    fn layout_and_hit_share_same_geometry()
    {
        let rows = vec![row("第一行", 0, 0), row("第二行", 0, 0)];
        let area = Rect::new(0., 0., 320., 200.);
        let layout = layout_rows(&rows, area, 0., false);
        assert_eq!(layout.len(), 2, "两行都应可见");
        // 命中点落在第一行内部时，返回的应是第一行的标识。
        let hit = layout.iter().find(|item| item.visible.contains(100., layout[0].full.y + 4.)).map(|item| item.row.task_id.clone());
        assert_eq!(hit.as_deref(), Some("t1"));
    }

    #[test]
    fn checkbox_hit_area_is_wider_than_visual_box()
    {
        let rows = vec![row("勾选", 0, 0)];
        let area = Rect::new(0., 0., 320., 120.);
        let layout = layout_rows(&rows, area, 0., false);
        let checkbox = layout[0].checkbox;
        // 命中区 28 宽，覆盖可视 16 宽两侧各 6。
        assert!((checkbox.width - 28.).abs() < 0.01);
        assert!(checkbox.contains(checkbox.x + 1., checkbox.y + 1.));
    }

    #[test]
    fn narrow_subtask_adds_a_second_line()
    {
        let wide = row_height(&row("子任务", 1, 0), false);
        let narrow = row_height(&row("子任务", 1, 1), true);
        assert!(narrow > wide, "窄版子行带标签时高出一行");
    }

    #[test]
    fn scroll_pointer_keeps_grab_offset()
    {
        let area = Rect::new(0., 0., 320., 100.);
        // 抓取点在滑块顶部时，指针移到槽底应得最大偏移。
        let max = scroll_from_pointer(area, 200., 100., 0.);
        assert!((max - 200.).abs() < 0.01, "实际={max}");
        assert_eq!(scroll_from_pointer(area, 0., 50., 0.), 0., "不可滚动时偏移恒为 0");
    }

    #[test]
    fn status_text_covers_each_variant()
    {
        assert_eq!(status_text(&TodoStatus::Pending), "待处理");
        assert_eq!(status_text(&TodoStatus::DueToday { hhmm: "18:00".into() }), "今天 18:00 到期");
        assert_eq!(status_text(&TodoStatus::Reminder { hhmm: "17:00".into() }), "提醒 17:00");
        assert_eq!(status_text(&TodoStatus::Overdue { minutes: 90 }), "逾期 1 小时");
        assert_eq!(status_text(&TodoStatus::Completed { hhmm: String::new() }), "已完成");
    }

    #[test]
    fn merge_adopts_todo_content_and_bumps_block_key()
    {
        // 回归：后台重读的待办若不被 merge 采纳，界面就会始终停在旧数据（新建任务不显示）。
        let mut live = Content::default();
        let mut fresh = Content::default();
        fresh.todo_tasks = vec![TodoTask { id: "t1".into(), title: "新建".into(), content: String::new(), severity: TodoSeverity::Medium, tags: Vec::new(), subtasks: Vec::new(), due_at: None, remind_at: None, completed_at: None, created_at: 1, updated_at: 1 }];
        let before = live.todo_key("inst");
        live.merge_kinds(&mut fresh, super::RELOAD_TODO);
        assert_eq!(live.todo_tasks.len(), 1, "重读到的任务必须被采纳");
        assert_ne!(live.todo_key("inst"), before, "采纳后块指纹必须变化，否则块不会重建");
    }

    #[test]
    fn todo_key_reacts_to_filter_and_scroll()
    {
        let mut content = Content::default();
        let base = content.todo_key("inst");
        content.todo_views.insert("inst".into(), TodoView { filter: TodoFilter::Today });
        assert_ne!(content.todo_key("inst"), base, "换筛选必须重建");
        let filtered = content.todo_key("inst");
        content.set_todo_scroll("inst", 48.);
        assert_ne!(content.todo_key("inst"), filtered, "滚动必须重建");
    }
}

//! 诊断首帧的只读内容。读取权威用例，不启动刷新调度，不持有条目正文或凭据。
use super::{
    draw::{Color, DrawCommand, DrawList, Rect, TextAlign},
    host::{DemoReport, run_scene},
    workspace_scene::{config_dir, draw_with_content, read_scene_from},
};
use crate::{
    backend::features::collect,
    contracts::{WorkspaceSnapshot, settings::ApplicationPreferences},
    backend::features::weather::{Source, WeatherState},
};
use chrono::{Local, TimeZone, Timelike};
use serde_json::Value;
use chrono::Datelike;
mod collect_box;
mod weather;
mod fixtures;
#[cfg(test)]
mod tests;

pub(super) use collect_box::{CollectRow, CollectSource, collect_bands, collect_scroll_from_pointer};
pub(super) use weather::{Weather, WeatherDay, WeatherHour, WeatherMode, hourly_paging, weather_hourly_buttons, weather_mode};
pub(super) use fixtures::geometry_content;
use collect_box::collect_row;
use std::{collections::HashMap, path::Path, time::Duration};

/// 适配现有墙钟事件 Utc::now() 的本地文本展示；zh-CN 数字、AM/PM 和秒显示与 LocalClock 相同。
fn clock_text<T: TimeZone>(ms: Option<i64>, zone: &T, hour12: bool, seconds: bool) -> String
{
    let Some(t) = ms.filter(|&ms| ms != 0).and_then(|ms| zone.timestamp_millis_opt(ms).single())
    else
    {
        return "--:--:--".into();
    };
    let prefix = if hour12 { if t.hour() < 12 { "上午" } else { "下午" } } else { "" };
    let h = if hour12 { t.hour12().1 } else { t.hour() };
    let mut out = format!("{prefix}{h:02}:{:02}", t.minute());
    if seconds
    {
        out.push_str(&format!(":{:02}", t.second()));
    }
    out
}

#[derive(Default)]
pub(super) struct Content
{
    pub(super) music: super::music_tile::MusicView,
    pub(super) music_session: String,
    pub(super) music_song_key: String, // 随媒体事件更新，动画帧只借用，不逐帧拼接标题。
    /// 上次实际布局的模式，只属于这个实例，不在两屏之间传递滞回状态。
    music_modes: std::cell::RefCell<HashMap<String, (super::music_tile::MusicLayoutKind, super::music_tile::LyricsPlacement)>>,
    pub(super) music_header: HashMap<String, Option<std::time::Instant>>, // 悬浮标题仅在离开 28 DIP 触发带后延时 200ms 收起。
    pub(super) music_focus: Option<(String, usize)>, // Tab 到达的可用按钮，鼠标按下清除键盘环。
    clock: std::cell::RefCell<String>, // 本地时间文本：输入原型按秒刷新（页面同样走定时器）。
    weather: HashMap<String, Weather>,
    collect: Vec<CollectRow>,
    collect_names: Vec<String>, // 与 collect 同序的文件名，双击打开编辑窗用。
    collect_note: Option<String>,
    collect_image_width: f32, // 列表图片宽度（偏好 collectImagePreviewWidth，高 = 宽 × 2/3）。
    scrolls: std::cell::RefCell<HashMap<String, f32>>, // 实例 → 收集箱滚动偏移（DIP，不持久化）。
    weather_pages: std::cell::RefCell<HashMap<String, usize>>, // 实例 → 小时预报页码（不持久化）。
    hovers: std::cell::RefCell<HashMap<String, String>>, // 实例 → 悬停控件（不持久化）。
    presses: std::cell::RefCell<HashMap<String, String>>, // 实例 → 按下控件（不持久化）。
    /// 文件夹门户目录会话：当前路径、条目、滚动与选中（不持久化）。
    portals: super::portal_session::PortalSessions,
}

impl Content
{
    /// 指针与键盘共用明确动作凭据，状态变化后不能把旧的 pause 当作 play。
    pub(super) fn music_control(&self, i: usize) -> Option<String>
    {
        let action = ["previous", if self.music.playback == "playing" { "pause" } else { "play" }, "next"].get(i).copied()?;
        self.music.button_enabled(i).then(|| format!("music:{action}:{}", self.music_session))
    }

    /// 同一实例的绘制和命中都复用本次布局及宽窄、歌词滞回。
    pub(super) fn music_layout(&self, instance: &str, area: Rect, p: &ApplicationPreferences) -> super::music_tile::MusicLayout
    {
        let mut modes = self.music_modes.borrow_mut();
        let layout = super::music_tile::music_layout(area, &self.music, p.font_size as f32, p.music_spectrum_enabled, p.music_show_source, modes.get(instance).copied());
        modes.insert(instance.to_string(), (layout.kind, layout.placement));
        layout
    }

    /// 周期性重读其它内容时不重置当前媒体、按钮会话或模式。
    pub(super) fn keep_music_from(&mut self, old: &mut Self)
    {
        std::mem::swap(&mut self.music, &mut old.music);
        std::mem::swap(&mut self.music_session, &mut old.music_session);
        std::mem::swap(&mut self.music_song_key, &mut old.music_song_key);
        std::mem::swap(&mut self.music_focus, &mut old.music_focus);
        std::mem::swap(&mut self.music_modes, &mut old.music_modes);
        std::mem::swap(&mut self.music_header, &mut old.music_header);
    }

    /// 继承上一份内容里的门户会话：绑定路径不变则保留当前目录与交互状态并重读目录。
    pub(super) fn keep_portals_from(&mut self, old: &mut Self)
    {
        self.portals.adopt(&mut old.portals);
    }

    /// 某个门户实例的只读视图。
    pub(super) fn portal_view(&self, id: &str) -> Option<super::portal_tile::PortalView> { self.portals.view(id) }

    /// 某个门户实例的可变会话集合（导航、滚动、选中与重试）。
    pub(super) fn portals_mut(&mut self) -> &mut super::portal_session::PortalSessions { &mut self.portals }

    /// 某个门户实例的只读会话集合（条目路径与绑定根目录）。
    pub(super) fn portal_sessions(&self) -> &super::portal_session::PortalSessions { &self.portals }

    /// 某个门户实例的滚动偏移。
    pub(super) fn portal_scroll(&self, id: &str) -> f32 { self.portals.scroll(id) }

    /// 记录某实例的悬停控件；`None` 清掉。
    pub(super) fn set_hover(&self, instance: &str, control: Option<&str>)
    {
        match control
        {
            Some(control) => self.hovers.borrow_mut().insert(instance.to_string(), control.to_string()),
            None => self.hovers.borrow_mut().remove(instance),
        };
    }

    /// 记录某实例的按下控件；`None` 清掉。
    pub(super) fn set_pressed(&self, instance: &str, control: Option<&str>)
    {
        match control
        {
            Some(control) => self.presses.borrow_mut().insert(instance.to_string(), control.to_string()),
            None => self.presses.borrow_mut().remove(instance),
        };
    }

    /// 某实例的悬停/按下控件（绘制用）。
    fn hover_press(&self, instance: &str) -> (Option<String>, Option<String>)
    {
        (self.hovers.borrow().get(instance).cloned(), self.presses.borrow().get(instance).cloned())
    }

    pub(super) fn read(dir: &Path, s: &WorkspaceSnapshot, p: &ApplicationPreferences) -> Self
    {
        let w = WeatherState::new(dir);
        let weather = s.components.iter().filter(|c| c.component_id == "official.weather").map(|c| (c.instance_id.clone(), Weather::read(&w, &c.state, p.font_size))).collect();
        // 列表失败与空列表分开：失败给可读原因，不伪装成「没有收集项」。
        let (collect, collect_names, collect_note) = match collect::list_existing(dir)
        {
            Ok(items) => (items.iter().map(collect_row).collect(), items.iter().map(|item| item.name.clone()).collect(), None),
            Err(_) => (Vec::new(), Vec::new(), Some("收集项暂不可用".to_string())),
        };
        Self { collect_image_width: p.collect_image_preview_width as f32, clock: std::cell::RefCell::new(clock_text(Some(crate::backend::infrastructure::tools::time::host_unix_millis()), &Local, p.clock_hour12, p.clock_show_seconds)), weather, collect, collect_names, collect_note, portals: super::portal_session::PortalSessions::read(&s.folder_portals, p.folder_portal_enabled), ..Default::default() }
    }
    /// 按当前偏好重算本地时间；文本变化返回 true（输入原型在定时器里调用并重绘）。
    pub(super) fn update_clock(&self, p: &ApplicationPreferences) -> bool
    {
        let text = clock_text(Some(crate::backend::infrastructure::tools::time::host_unix_millis()), &Local, p.clock_hour12, p.clock_show_seconds);
        let mut clock = self.clock.borrow_mut();
        if *clock == text
        {
            return false;
        }
        *clock = text;
        true
    }

    /// 每条行框受格子内容内边距与剩余高度双重限制；收集箱按行模型绘制，超出内容盒的行不画（原生暂无滚动）。
    pub(super) fn draw(&self, list: &mut DrawList, component: &str, id: &str, r: Rect, header: f32, color: Color)
    {
        let area = if component == "official.weather" { super::workspace_scene::component_area(component,r,header) } else { Rect::new(r.x + 10., r.y + header + 6., (r.width - 20.).max(0.), (r.height - header - 12.).max(0.)) };
        if area.width <= 0. || area.height <= 0.
        {
            return;
        }
        // 内容盒：收集箱与天气的根节点就是这块内容区（页面 `.official-component__collect` / `.weather-tile__summary`）。
        match component
        {
            "official.collect-box" => list.note_box(super::geometry_dump::keys::COLLECT_CONTENT, area),
            "official.weather" => list.note_box(super::geometry_dump::keys::WEATHER_SUMMARY, area),
            _ =>
            {}
        }
        list.push(DrawCommand::PushClip { rect: area });
        match component
        {
            "official.local-clock" =>
            {
                let clock = self.clock.borrow().clone();
                // 时钟用等宽数字：走秒时字宽不跳（页面 font-variant-numeric: tabular-nums）。
                let y = ((area.height - 30.) / 2.).max(0.);
                let h = (area.height - y).min(20. * 1.5);
                if h > 0.
                {
                    list.push(DrawCommand::TabularCaption { rect: Rect::new(area.x, area.y + y, area.width, h), text: clock, size: 20., weight: 400, color, align: TextAlign::Center });
                }
            }
            "official.collect-box" => self.draw_collect(list, area, id, color),
            "official.weather" => self.draw_weather(list, area, id, color),
            _ => {}
        }
        list.push(DrawCommand::PopClip);
    }
}

/// 真实快照仅在这个显式入口内启用时钟和展开收集箱；样例分支完全不读取真实数据。
pub fn run_content(example: bool) -> windows::core::Result<DemoReport>
{
    if example
    {
        return run_scene(Duration::from_secs(8), |_, _, _, _| {
            let mut l = DrawList::new();
            let r = Rect::new(36., 36., 164., 90.);
            l.push(DrawCommand::FillRoundRect { rect: r, radius: 4., color: Color(0x202628ff) });
            for (y, label) in [(6., "截断样例 · 非真实天气"), (34., "示例市超长中文地点 · District 123456789 · 城市名称超长截断验证")]
            {
                l.push(DrawCommand::Caption { rect: Rect::new(r.x + 10., r.y + y, r.width - 20., 24.), text: label.into(), size: 13., weight: 400, color: Color(0xe8eff0ff), align: TextAlign::Start });
            }
            l
        }, None);
    }
    let dir = config_dir()?;
    let (mut scene, mut preferences) = read_scene_from(&dir)?;
    let content = Content::read(&dir, &scene, &preferences);
    preferences.clock_enabled = true;
    for c in &scene.components
    {
        if c.component_id == "official.collect-box"
        {
            if let Some(a) = scene.tile_appearances.get_mut(&format!("component:{}", c.instance_id))
            {
                a.collapsed = false;
            }
        }
    }
    let monitors = crate::backend::platform::windows::enumerate_desktop_monitors().map_err(|s| windows::core::Error::new(windows::Win32::Foundation::E_FAIL, s))?;
    let remap = single_screen_projection(&scene, &monitors);
    if let Some((old, new)) = &remap
    {
        eprintln!("内容诊断：已重映射 {old} → {new}，仅内存显示，不更改布局");
    }
    run_scene(Duration::from_secs(8), |g, m, _, _| {
        let id = remap.as_ref().filter(|(_, new)| new == &m.id).map_or(m.id.as_str(), |(old, _)| old.as_str());
        draw_with_content(&scene, &preferences, id, g, Some(&content), None)
    }, None)
}

/// 不推断更换显示器的原因；只有三个目标均存在、同属一个旧屏并且边界可原样绘制时才接受别名。
fn single_screen_projection(s: &WorkspaceSnapshot, monitors: &[crate::contracts::DesktopHostMonitor]) -> Option<(String, String)>
{
    let [m] = monitors
    else
    {
        return None;
    };
    if m.dpi == 0
    {
        return None;
    }
    let (w, h) = (m.work_width as f64 * 96. / m.dpi as f64, m.work_height as f64 * 96. / m.dpi as f64);
    let kinds = ["official.local-clock", "official.weather", "official.collect-box"];
    let mut seen = [false; 3];
    let mut old = None;
    for c in &s.components
    {
        let Some(k) = kinds.iter().position(|&id| id == c.component_id)
        else
        {
            continue;
        };
        seen[k] = true;
        let id = c.projection_monitor_id.as_ref().unwrap_or(&c.monitor_id);
        let r = c.projection_monitor_id.as_ref().and(c.projection_bounds).unwrap_or(c.bounds);
        if id.is_empty() || id == &m.id || old.is_some_and(|o| o != id) || !(r.left >= 0. && r.top >= 0. && r.width > 0. && r.height > 0. && r.left + r.width <= w && r.top + r.height <= h)
        {
            return None;
        }
        old = Some(id);
    }
    if !seen.into_iter().all(|b| b)
    {
        return None;
    }
    Some((old?.clone(), m.id.clone()))
}

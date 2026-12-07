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
mod header_commands;
mod debug;
pub(super) use debug::debug_notifications;
mod todo;
mod weather;
pub(crate) use self::weather::weather_glyph;
mod fixtures;
#[cfg(test)]
mod tests;

pub(super) use collect_box::{CollectMeta, CollectRow, CollectSort, CollectSource, CollectView, collect_bands, collect_scroll_from_pointer};
pub(crate) use todo::{TodoHitZone, TodoIslandRow, TodoView, island_rows, view_from_state};
pub(super) use weather::{Weather, WeatherDay, WeatherHour, WeatherMode, weather_bar_fraction, weather_bar_grab, weather_mode};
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

/// 内容读取类别：每个通知只声明它真正改变的那一类。
pub(super) const RELOAD_WEATHER: u8 = 1;
pub(super) const RELOAD_COLLECT: u8 = 2;
pub(super) const RELOAD_PORTAL: u8 = 4;
pub(super) const RELOAD_SCENE: u8 = 8;
/// 待办任务变化只重读待办列表。
pub(super) const RELOAD_TODO: u8 = 16;
pub(super) const RELOAD_ALL: u8 = RELOAD_WEATHER | RELOAD_COLLECT | RELOAD_PORTAL | RELOAD_SCENE | RELOAD_TODO;

#[derive(Default)]
pub(super) struct Content
{
    pub(super) music: super::music_tile::MusicView,
    pub(super) music_session: String,
    pub(super) music_song_key: String, // 随媒体事件更新，动画帧只借用，不逐帧拼接标题。
    /// 上次实际布局的模式，只属于这个实例，不在两屏之间传递滞回状态。
    music_modes: std::cell::RefCell<HashMap<String, (super::music_tile::MusicLayoutKind, super::music_tile::LyricsPlacement)>>,
    pub(super) header_commands: header_commands::HeaderCommands, // 音乐与天气标题共用的透明度与退出态。
    pub(super) music_focus: Option<(String, usize)>, // Tab 到达的可用按钮，鼠标按下清除键盘环。
    clock: std::cell::RefCell<String>, // 本地时间文本：输入原型按秒刷新（页面同样走定时器）。
    /// 测试格子的只读计数：（布局修订、桌面项目数、围栏数、组件数）；旧 `DebugTest` 里原生仍能给出的事实。
    debug: (u64, usize, usize, usize),
    weather: HashMap<String, Weather>,
    collect: Vec<CollectRow>,
    collect_meta: Vec<CollectMeta>, // 与 collect 同序：文件名、置顶与类型（排序、筛选、双击用）。
    /// 实例 → 收集箱视图（会话排序 + 持久排列/筛选）；视图只影响呈现，不改变共享集合。
    collect_views: HashMap<String, CollectView>,
    collect_note: Option<String>,
    /// 收集箱首次读取是否成功（旧界面 `toolbar.ready`）：新建按钮在此前不可用，刷新失败也不回退。
    collect_ready: bool,
    /// 收起态标题与摘要：页面按创建时间最新的一条算，摘要为空表示没有第二行。
    collect_peek: Option<(String, String)>,
    collect_peek_name: Option<String>, // 收起摘要的稳定身份，避免同名标题串改。
    collect_image_width: f32, // 列表图片宽度（偏好 collectImagePreviewWidth，高 = 宽 × 2/3）。
    scrolls: std::cell::RefCell<HashMap<String, f32>>, // 实例 → 收集箱滚动偏移（DIP，不持久化）。
    weather_offsets: std::cell::RefCell<HashMap<String, f32>>, // 实例 → 小时条水平偏移 DIP（不持久化）。
    hovers: std::cell::RefCell<HashMap<String, String>>, // 实例 → 悬停控件（不持久化）。
    collect_hover_rows: std::cell::RefCell<HashMap<String, usize>>, // 实例 → 悬停的收集项行号（不持久化）。
    presses: std::cell::RefCell<HashMap<String, String>>, // 实例 → 按下控件（不持久化）。
    /// 内容类别呈现代号：类别合并（含目录/预报重读）时自增，块缓存据此判断是否需要重建。
    epochs: std::cell::RefCell<HashMap<&'static str, u64>>,
    /// 实例交互代号的增量：悬停/按下/滚动/翻页后对应块必须重建，不每帧哈希全部条目。
    instance_epochs: std::cell::RefCell<HashMap<String, u64>>,
    /// 文件夹门户目录会话：当前路径、条目、滚动与选中（不持久化）。
    portals: super::portal_session::PortalSessions,
    /// 待办任务：权威事实来自配置目录 tasks.json，绘制只读行投影。
    todo_tasks: Vec<crate::backend::features::todo::TodoTask>,
    /// 实例 → 待办视图（持久筛选）；视图只影响呈现，不改变共享任务集合。
    todo_views: HashMap<String, TodoView>,
    todo_note: Option<String>, // 读取失败原因；有值时显示错误态而不是空列表。
    todo_scrolls: std::cell::RefCell<HashMap<String, f32>>, // 实例 → 待办滚动偏移（DIP，不持久化）。
}

impl Content
{
    /// 指针与键盘共用明确动作凭据，状态变化后不能把旧的 pause 当作 play。
    pub(super) fn music_control(&self, i: usize) -> Option<String>
    {
        let action = ["previous", if self.music.playback == "playing" { "pause" } else { "play" }, "next"].get(i).copied()?;
        self.music.button_enabled(i).then(|| format!("music:{action}:{}", self.music_session))
    }

    /// 仅高亮仍可执行且会话身份相同的已呈现按钮；布局动画中也使用已发布矩形。
    pub(super) fn draw_music_feedback(&self,list:&mut DrawList,id:&str,buttons:[Rect;3],color:Color) {
        let (hover,press)=self.hover_press(id);
        if hover.is_none() && press.is_none(){return;}
        for (i,rect) in buttons.into_iter().enumerate(){
            let Some(control)=self.music_control(i) else{continue;};
            let alpha=if press.as_ref()==Some(&control){0.20}else if hover.as_ref()==Some(&control){0.12}else{continue;};
            list.push(DrawCommand::FillRoundRect{rect,radius:3.,color:color.with_alpha(alpha)});
        }
    }

    /// 同一实例的绘制和命中都复用本次布局及宽窄、歌词滞回。
    pub(super) fn music_layout(&self, instance: &str, area: Rect, p: &ApplicationPreferences, params: &crate::native_ui::render::ui_params::UiParams) -> super::music_tile::MusicLayout
    {
        let mut modes = self.music_modes.borrow_mut();
        let mut layout = super::music_tile::music_layout(area, &self.music, p.font_size as f32, p.music_spectrum_enabled, p.music_show_source, modes.get(instance).copied());
        // 曲名/艺人只改绘制字号，标题与艺人行框仍按基础字号排版。
        layout.title_size = params.len("official.music-control.title.fontSize", p.font_size as f32, 6., 32.);
        layout.artist_size = params.len("official.music-control.artist.fontSize", p.font_size as f32, 6., 32.);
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
        std::mem::swap(&mut self.header_commands, &mut old.header_commands);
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
        self.bump_instance(instance);
    }

    /// 记录某实例的按下控件；`None` 清掉。
    pub(super) fn set_pressed(&self, instance: &str, control: Option<&str>)
    {
        match control
        {
            Some(control) => self.presses.borrow_mut().insert(instance.to_string(), control.to_string()),
            None => self.presses.borrow_mut().remove(instance),
        };
        self.bump_instance(instance);
    }

    /// 某实例的悬停/按下控件（绘制用）。
    fn hover_press(&self, instance: &str) -> (Option<String>, Option<String>)
    {
        (self.hovers.borrow().get(instance).cloned(), self.presses.borrow().get(instance).cloned())
    }

    /// 纯呈现偏好只改投影，不重新枚举目录、读取天气或解码缩略图。
    pub(super) fn apply_display_preferences(&mut self, p: &ApplicationPreferences) {
        self.collect_image_width = f32::from(p.collect_image_preview_width);
        for weather in self.weather.values_mut() { weather.font = f32::from(p.font_size); }
        self.update_clock(p);
    }

    /// 内容读取的类别位：通知只重读它自己那一类，别的功能块保留上一次结果。
    pub(super) fn read(dir: &Path, s: &WorkspaceSnapshot, p: &ApplicationPreferences) -> Self { Self::read_kinds(dir, s, p, RELOAD_ALL) }

    /// 按类别重读内容：未请求的类别留空，由 [`Self::merge_kinds`] 合并回原内容。
    pub(super) fn read_kinds(dir: &Path, s: &WorkspaceSnapshot, p: &ApplicationPreferences, kinds: u8) -> Self { Self::read_kinds_with_portals(dir, s, p, kinds, &[]) }

    /// 同 [`Self::read_kinds`]，但门户按给定导航目标读取（实例、根、当前目录），
    /// 目录内容事件后仍读用户所在深目录，而不是回到根列表。
    pub(super) fn read_kinds_with_portals(dir: &Path, s: &WorkspaceSnapshot, p: &ApplicationPreferences, kinds: u8, portal_targets: &[(String, String, String)]) -> Self
    {
        let mut content = Self::default();
        if kinds & RELOAD_SCENE != 0
        {
            content.clock = std::cell::RefCell::new(clock_text(Some(crate::backend::infrastructure::tools::time::host_unix_millis()), &Local, p.clock_hour12, p.clock_show_seconds));
            content.debug = (s.revision, s.unclassified_items.len(), s.fences.len(), s.components.len());
            content.collect_image_width = p.collect_image_preview_width as f32;
            // 每个收集箱实例的排列与筛选来自它自己的组件 state（旧界面 `{layout, filters}`）。
            content.collect_views = s.components.iter().filter(|component| component.component_id == "official.collect-box").map(|component| (component.instance_id.clone(), CollectView::read(&component.state))).collect();
        }
        if kinds & RELOAD_WEATHER != 0
        {
            let w = WeatherState::new(dir);
            content.weather = s.components.iter().filter(|c| c.component_id == "official.weather").map(|c| (c.instance_id.clone(), Weather::read(&w, &c.state, p.font_size))).collect();
        }
        if kinds & RELOAD_COLLECT != 0
        {
            // 列表失败与空列表分开：失败给可读原因，不伪装成「没有收集项」。
            let (rows, meta, note, peek, ready) = match collect::list_existing(dir)
            {
                Ok(items) =>
                {
                    content.collect_peek_name = items.iter().max_by_key(|item|item.created_unix_ms).map(|item|item.name.clone());
                    let meta = items.iter().map(|item| CollectMeta { name: item.name.clone(), pinned: item.pinned, kind: item.kind }).collect();
                    (items.iter().map(collect_row).collect(), meta, None, collect_box::latest_peek(&items), true)
                }
                Err(_) => (Vec::new(), Vec::new(), Some("收集项暂不可用".to_string()), None, false),
            };
            content.collect = rows;
            content.collect_meta = meta;
            content.collect_note = note;
            content.collect_peek = peek;
            content.collect_ready = ready;
        }
        if kinds & RELOAD_PORTAL != 0
        {
            content.portals = super::portal_session::PortalSessions::read_targets(&s.folder_portals, p.folder_portal_enabled, portal_targets);
        }
        if kinds & RELOAD_TODO != 0
        {
            // 待办视图来自各实例的组件 state；任务事实只读一次。
            content.todo_views = s.components.iter().filter(|component| component.component_id == "official.todo").map(|component| (component.instance_id.clone(), view_from_state(&component.state))).collect();
            match crate::backend::features::todo::snapshot(dir)
            {
                Ok(snapshot) => content.todo_tasks = snapshot.tasks,
                Err(error) =>
                {
                    // 读取失败与空列表分开：失败给原因，不伪装成「没有待办」。
                    content.todo_tasks = Vec::new();
                    content.todo_note = Some(format!("待办暂不可用：{error}"));
                }
            }
        }
        content
    }

    /// 某类内容的呈现代号。
    fn epoch(&self, kind: &'static str) -> u64 { self.epochs.borrow().get(kind).copied().unwrap_or(0) }
    /// 内容类别变化：下次取块指纹时自动变化。
    fn bump_kind(&self, kind: &'static str) { *self.epochs.borrow_mut().entry(kind).or_default() += 1; }
    /// 实例交互变化：悬停/按下/滚动/翻页/选中后对应块重建。
    pub(super) fn bump_instance(&self, instance: &str) { *self.instance_epochs.borrow_mut().entry(instance.to_string()).or_default() += 1; }
    /// 某实例的交互代号。
    pub(super) fn instance_epoch(&self, instance: &str) -> u64 { self.instance_epochs.borrow().get(instance).copied().unwrap_or(0) }

    /// 时钟块的内容指纹：只有文本（秒/时制）变化才重建。
    pub(super) fn clock_key(&self) -> u64
    {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.clock.borrow().as_str().hash(&mut hasher);
        hasher.finish()
    }

    /// 音乐块的指纹：每帧都变（进度/歌词/频谱），音乐块因此每帧重建以保存按钮框并续播。
    pub(super) fn music_key(&self) -> u64
    {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        let music = &self.music;
        music.title.hash(&mut hasher);
        music.artist.hash(&mut hasher);
        music.source.hash(&mut hasher);
        music.playback.hash(&mut hasher);
        music.current_lyric.hash(&mut hasher);
        music.muted.hash(&mut hasher);
        music.bands.hash(&mut hasher);
        music.progress.map(f64::to_bits).hash(&mut hasher);
        music.bins.len().hash(&mut hasher);
        music.has_session.hash(&mut hasher);
        for (line, _) in &music.lyrics { line.hash(&mut hasher); }
        music.artwork.as_ref().map(|artwork| (artwork.width(), artwork.height())).hash(&mut hasher);
        hasher.finish()
    }

    /// 天气块指纹：天气类别代次 + 实例交互代次 + 档位/字号；不每帧哈希整包预报。
    pub(super) fn weather_key(&self, instance: &str) -> u64
    {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.epoch("weather").hash(&mut hasher);
        self.instance_epoch(instance).hash(&mut hasher);
        if let Some(weather) = self.weather.get(instance)
        {
            weather.font.to_bits().hash(&mut hasher);
            weather.fixed.map(weather::mode_label).hash(&mut hasher);
            weather::mode_label(weather.last_mode.get()).hash(&mut hasher);
            format!("{:?}", weather.source).hash(&mut hasher);
        }
        hasher.finish()
    }

    /// 收集块指纹：收集类别代次 + 实例交互代次 + 图片宽度与就绪态；不每帧哈希全部条目。
    pub(super) fn collect_key(&self, instance: &str) -> u64
    {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.epoch("collect").hash(&mut hasher);
        self.instance_epoch(instance).hash(&mut hasher);
        self.collect_hover(instance).hash(&mut hasher);
        self.collect_image_width.to_bits().hash(&mut hasher);
        self.collect_ready.hash(&mut hasher);
        // 收起态摘要（peek）参与标题/副标题，变了必须重建。
        self.collect_peek.as_ref().hash(&mut hasher);
        // 视图（排列/筛选）变了才重建。
        format!("{:?}", self.collect_views.get(instance)).hash(&mut hasher);
        hasher.finish()
    }

    /// 待办块指纹：待办类别代次 + 实例交互代次 + 筛选视图 + 失败态 + 滚动偏移；
    /// 不逐帧哈希整份任务列表，任务变化由类别代次体现。
    pub(super) fn todo_key(&self, instance: &str) -> u64
    {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.epoch("todo").hash(&mut hasher);
        self.instance_epoch(instance).hash(&mut hasher);
        format!("{:?}", self.todo_views.get(instance)).hash(&mut hasher);
        self.todo_note.hash(&mut hasher);
        self.todo_scroll(instance).to_bits().hash(&mut hasher);
        hasher.finish()
    }

    /// 门户块指纹：门户类别代次 + 实例交互代次 + 会话内部代数（导航/滚动/选中/视图）。
    pub(super) fn portal_key(&self, instance: &str) -> u64
    {
        use std::hash::{Hash, Hasher};
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        self.epoch("portal").hash(&mut hasher);
        self.instance_epoch(instance).hash(&mut hasher);
        self.portals.generation().hash(&mut hasher);
        hasher.finish()
    }

    /// 门户导航快照：后台读目录时按它读取当前深目录。
    pub(super) fn portal_navigation_targets(&self) -> Vec<(String, String, String)> { self.portals.navigation_targets() }

    /// 把只重读过某些类别的新内容合并进来：目标类别替换，其余功能块（音乐、时钟、收集、门户…）原样保留。
    pub(super) fn merge_kinds(&mut self, partial: &mut Self, kinds: u8)
    {
        if kinds & RELOAD_WEATHER != 0 { self.bump_kind("weather"); }
        if kinds & RELOAD_COLLECT != 0 { self.bump_kind("collect"); }
        if kinds & RELOAD_PORTAL != 0 { self.bump_kind("portal"); }
        if kinds & RELOAD_SCENE != 0
        {
            self.bump_kind("scene");
            self.clock = std::mem::take(&mut partial.clock);
            self.debug = partial.debug;
            self.collect_views = std::mem::take(&mut partial.collect_views);
            self.collect_image_width = partial.collect_image_width;
        }
        if kinds & RELOAD_WEATHER != 0
        {
            self.weather = std::mem::take(&mut partial.weather);
        }
        if kinds & RELOAD_COLLECT != 0
        {
            // 同一可见行若换成另一文件，不把旧 hover 错画到新记录；下次真实指针命中再高亮。
            self.collect_hover_rows.get_mut().retain(|_,i|self.collect_meta.get(*i).zip(partial.collect_meta.get(*i)).is_some_and(|(old,new)|old.name==new.name));
            self.collect = std::mem::take(&mut partial.collect);
            self.collect_meta = std::mem::take(&mut partial.collect_meta);
            self.collect_note = partial.collect_note.take();
            self.collect_ready = partial.collect_ready;
            self.collect_peek = partial.collect_peek.take();
            self.collect_peek_name = partial.collect_peek_name.take();
        }
        if kinds & RELOAD_PORTAL != 0
        {
            // 采纳时复核实例根/当前目录：读取期间换绑或导航过的，保留较新的本地会话；
            // 其余用新读到的目录内容替换并保留滚动、选中、悬停与视图。
            self.portals.adopt_refreshed(std::mem::take(&mut partial.portals));
        }
        if kinds & RELOAD_TODO != 0
        {
            // 待办任务与视图整份采纳；视图（筛选）随场景一起重读，滚动是会话态不覆盖。
            self.bump_kind("todo");
            self.todo_tasks = std::mem::take(&mut partial.todo_tasks);
            self.todo_views = std::mem::take(&mut partial.todo_views);
            self.todo_note = partial.todo_note.take();
        }
    }

    /// 继承上一份内容里的收集箱就绪态与会话排序：首次成功之后即使某次刷新失败，新建按钮仍保持可用；
    /// 排列/筛选每次从权威 state 重读，只把不持久化的排序带过来，实例之间互不影响。
    pub(super) fn keep_collect_from(&mut self, old: &mut Self)
    {
        self.collect_ready |= old.collect_ready;
        for (instance, view) in &old.collect_views
        {
            if let Some(next) = self.collect_views.get_mut(instance)
            {
                next.sort = view.sort;
            }
        }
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
        self.draw_with_params(list, component, id, r, header, color, &crate::native_ui::render::ui_params::UiParams::baseline());
    }

    /// 带场景参数快照的绘制：天气的文字尺寸按元素键取值。
    pub(super) fn draw_with_params(&self, list: &mut DrawList, component: &str, id: &str, r: Rect, header: f32, color: Color, params: &crate::native_ui::render::ui_params::UiParams)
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
                let size = params.len("official.local-clock.time.fontSize", 20., 8., 48.);
                let weight = params.len("official.local-clock.time.fontWeight", 400., 100., 900.) as u16;
                // 时钟用等宽数字：走秒时字宽不跳（页面 font-variant-numeric: tabular-nums）。
                let y = ((area.height - size * 1.5) / 2.).max(0.);
                let h = (area.height - y).min(size * 1.5);
                if h > 0.
                {
                    list.push(DrawCommand::TabularCaption { rect: Rect::new(area.x, area.y + y, area.width, h), text: clock, size, weight, color, align: TextAlign::Center });
                }
            }
            "official.collect-box" => self.draw_collect(list, area, id, color, params),
            "official.todo" => self.draw_todo(list, area, id, color, params, crate::backend::infrastructure::tools::time::host_unix_millis()),
            "official.weather" => self.draw_weather(list, area, id, color, params),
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

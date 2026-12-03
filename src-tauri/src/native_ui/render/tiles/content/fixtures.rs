//! 几何导出的确定性内容，不读取用户数据。
use super::*;

use super::{collect_box::geometry_collect_rows, weather::geometry_weather};

#[cfg(feature = "ui-workbench")]
impl Content
{
    /// 仅覆盖本次预览已有的样本字段；不补会话、文件、预报或收集项。
    pub(in crate::native_ui::render) fn override_fixture_sample(&mut self, screen: &str, instance: &str, sample: &str)
    {
        match screen
        {
            "music" if self.music.has_session => self.music.title = sample.into(),
            "weather" => { if let Some(weather) = self.weather.get_mut(instance) { weather.override_fixture_city(sample); } }
            "collect-box" => { if let Some(row) = self.collect.first_mut() { row.title = sample.into(); } }
            "portal" => {
                if let Some(mut view) = self.portals.view(instance) && let Some(item) = view.items.first_mut() {
                    item.name = sample.into();
                    self.portals = crate::native_ui::render::portal_session::PortalSessions::fixture(instance, &view.root, view.items, view.state, view.error);
                }
            }
            _ => (),
        }
    }
}

#[cfg(all(test, feature = "ui-workbench"))]
#[test]
fn sample_override_replaces_existing_data_without_populating_empty_states()
{
    for (screen, state) in [("portal", "有内容"), ("portal", "空目录"), ("collect-box", "展开"), ("collect-box", "读取错误"), ("weather", "就绪"), ("music", "无会话")]
    {
        let mut data = geometry_content(screen, state, "id").unwrap();
        data.override_fixture_sample(screen, "id", "测试样本");
        match screen {
            "portal" => assert_eq!(data.portal_view("id").unwrap().items.first().map(|r| r.name.as_str()), (state == "有内容").then_some("测试样本")),
            "collect-box" => assert_eq!(data.collect.first().map(|r| r.title.as_str()), (state == "展开").then_some("测试样本")),
            "weather" => assert_eq!(data.weather_title("id"), Some("测试样本")),
            "music" => assert!(!data.music.has_session && data.music.title != "测试样本"),
            _ => unreachable!(),
        }
    }
}

/// 几何导出用的自包含内容夹具：不读用户数据、不启动刷新、不开窗口。
///
/// `screen` 取 `weather` / `collect-box`；`instance` 是快照里的实例标识（天气按实例取数据）。
/// `state` 按共享清单的状态标识区分：读不到数据的状态就真的不造数据（原生相应地什么都不画）。
pub(in crate::native_ui::render) fn geometry_content(screen: &str, state: &str, instance: &str) -> std::result::Result<Content, String>
{
    let mut weather = HashMap::new();
    let mut collect = Vec::new();
    let mut collect_note = None;
    let mut collect_peek = None;
    let mut portals = crate::native_ui::render::portal_session::PortalSessions::default();
    match screen
    {
        "weather" =>
        {
            weather.insert(instance.to_owned(), geometry_weather(state));
        }
        "collect-box" =>
        {
            match state
            {
                // 空：真的没有条目。
                "空" =>
                {}
                // 读取错误：原生只画失败提示行，不画列表。
                "读取错误" =>
                {
                    collect_note = Some("收集项暂不可用".to_string());
                }
                // 展开 / 折叠：折叠态的标题带要用最新一条，所以两种状态都给条目。
                _ =>
                {
                    collect = geometry_collect_rows();
                    // 与旧 UI 夹具同场景：最新一条是内容为空的不可用条目，折叠标题没有摘要（页面不渲染空 `<p>`）。
                    collect_peek = Some(("不可用条目".to_string(), String::new()));
                }
            }
        }
        "music" => {} // 导出器注入与常驻相同的音乐视图，不访问系统会话。
        "portal" =>
        {
            // 与旧 UI 夹具同形：18 条（目录与文件混合）、空目录、加载中、不可访问四种状态。
            let (items, state, error) = match state
            {
                "有内容" =>
                {
                    let items = (0..18).map(|index| crate::native_ui::render::portal_tile::PortalItem { name: if index % 4 == 0 { format!("项目文件夹 {index}") } else { format!("素材文件 {index}.pdf") }, is_dir: index % 4 == 0 }).collect();
                    (items, crate::native_ui::render::portal_tile::PortalState::Ready, None)
                }
                "空目录" => (Vec::new(), crate::native_ui::render::portal_tile::PortalState::Empty, None),
                "加载中" => (Vec::new(), crate::native_ui::render::portal_tile::PortalState::Loading, None),
                _ => (Vec::new(), crate::native_ui::render::portal_tile::PortalState::Error, Some("拒绝访问".to_string())),
            };
            portals = crate::native_ui::render::portal_session::PortalSessions::fixture(instance, "C:\\资料", items, state, error);
        }
        other => return Err(format!("几何导出没有屏幕「{other}」的内容夹具")),
    }
    // 夹具里的「读取错误」表示首次读取失败：新建按钮不可用（旧界面 `toolbar.ready` 仍为假）。
    let collect_ready = collect_note.is_none();
    Ok(Content { clock: "10:00".to_string().into(), weather, collect, collect_meta: Vec::new(), collect_note, collect_ready, collect_peek, collect_image_width: 78., portals, ..Default::default() })
}

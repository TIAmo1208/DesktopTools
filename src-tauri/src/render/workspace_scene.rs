//! 诊断专用的只读布局投影。只恢复并复制现有快照，不执行布局事务、目录迁移或插件内容。
use super::{
    draw::{Color, DrawCommand, DrawList, ImageRef, Rect, TextAlign, fit_center},
    geometry::HostGeometry,
    host::{DemoReport, run_scene},
    thumbs::Thumbs,
};
use crate::render_tree::tile::PluginTiles;
use crate::{
    contracts::{
        FenceLayoutMode, TileAppearance, TileTitleMode, WorkspaceRect, WorkspaceSnapshot,
        settings::{ApplicationPreferences, ApplicationTheme},
    },
    persistence::load_json,
    workspace::WorkspaceState,
};
use std::{
    path::{Path, PathBuf},
    time::Duration,
};
use windows::{
    Win32::Foundation::E_FAIL,
    core::{Error, Result},
};

const HEADER: f32 = 28.;
/// 平铺图像外框（规范：「未归类桌面项目和围栏平铺使用 48×48px 图像外框」）。
const ITEM_TILE_ICON: f32 = 48.;
/// 围栏列表图像外框（规范：「围栏列表使用 36×36px」）。
const ITEM_LIST_ICON: f32 = 36.;
/// 名称字号（规范：「桌面项目名称使用 12px、最多两行」）。
const ITEM_NAME_FONT: f32 = 12.;
/// 名称最多行数（规范：最多两行）。
const ITEM_NAME_LINES: u16 = 2;
/// 图标与名称的间距（自定：规范未规定，取 4 DIP）。
const ITEM_NAME_GAP: f32 = 4.;
/// 平铺图像的顶部留白（自定：规范未规定，取 2 DIP）。
const ITEM_ICON_TOP: f32 = 9.; // 页面的 8px 上内边距 + 1px 边框：图像从格子顶算起的位置。
/// 列表模式下图标左侧留白（自定：规范未规定，取 4 DIP）。
const ITEM_LIST_PAD: f32 = 4.;
/// 列表模式下图标与名称间距（自定：规范未规定，取 8 DIP，与门户图标名称间距一致）。
const ITEM_LIST_GAP: f32 = 8.;
/// 占位圆角（自定：与门户缩略图一致的 4 DIP）。
const ITEM_RADIUS: f32 = 4.;
fn fail(e: impl std::fmt::Display) -> Error { Error::new(E_FAIL, e.to_string()) }
/// 名称文本：引用路径末段。
///
/// 自定回退：系统显示名要一次完整的 Shell 枚举，本阶段只读路径，取不到时用引用原文。
fn item_label(reference: &str) -> String
{
    Path::new(reference).file_name().and_then(|name| name.to_str()).map(str::to_string).unwrap_or_else(|| reference.trim_start_matches(r"\\?\").to_string())
}

/// 一个桌面项目的图标/缩略图 + 名称：平铺图在上、名称在下；列表图在左、名称在右。
///
/// 取图不阻塞：命中缓存画真实图像（等比完整显示，不拉伸），未就绪或没有缩略图时先画通用占位，
/// 结果落定后由宿主重绘。`shadow` 只给壁纸上的未归类项目用（规范要求文字阴影保证可读性）。
pub(super) fn draw_item(list: &mut DrawList, reference: &str, cell: Rect, list_mode: bool, text: Color, shadow: bool, thumbs: Option<&Thumbs>)
{
    let frame = if list_mode { ITEM_LIST_ICON } else { ITEM_TILE_ICON };
    let icon = if list_mode
    {
        Rect::new(cell.x + ITEM_LIST_PAD, cell.y + (cell.height - frame).max(0.) / 2., frame, frame.min(cell.height))
    }
    else
    {
        Rect::new(cell.x + (cell.width - frame).max(0.) / 2., cell.y + ITEM_ICON_TOP, frame.min(cell.width), frame)
    };
    match thumbs.and_then(|thumbs| thumbs.image(reference))
    {
        Some(image) =>
        {
            let target = fit_center((image.width.max(0) as u32, image.height.max(0) as u32), icon);
            if target.width > 0.0 && target.height > 0.0
            {
                list.push(DrawCommand::Image { rect: target, image: ImageRef::new(image) });
            }
        }
        None =>
        {
            list.push(DrawCommand::FillRoundRect { rect: icon, radius: ITEM_RADIUS, color: text.with_alpha(0.10) });
            list.push(DrawCommand::StrokeRoundRect { rect: Rect::new(icon.x + 0.5, icon.y + 0.5, (icon.width - 1.).max(0.), (icon.height - 1.).max(0.)), radius: ITEM_RADIUS, width: 1., color: text.with_alpha(0.28) });
        }
    }
    let name = thumbs.and_then(|thumbs| thumbs.label(reference)).map(str::to_string).unwrap_or_else(|| item_label(reference));
    let name_rect = if list_mode
    {
        Rect::new(icon.right() + ITEM_LIST_GAP, cell.y, (cell.right() - icon.right() - ITEM_LIST_GAP).max(0.), cell.height)
    }
    else
    {
        let top = icon.bottom() + ITEM_NAME_GAP;
        // 名称左右各留 4 DIP 内边距（页面 .desktop-item 的 4px 横内边距）。
        Rect::new(cell.x + 4., top, (cell.width - 8.).max(0.), (ITEM_NAME_FONT * 1.25 * f32::from(ITEM_NAME_LINES)).min((cell.bottom() - top).max(0.)))
    };
    if name_rect.width <= 0.0 || name_rect.height <= 0.0
    {
        return;
    }
    let align = if list_mode { TextAlign::Start } else { TextAlign::Center };
    if shadow
    {
        list.push(DrawCommand::Text { rect: Rect::new(name_rect.x + 0.5, name_rect.y + 1., name_rect.width, name_rect.height), text: name.clone(), size: ITEM_NAME_FONT, weight: 400, color: Color::rgba(0x00, 0x00, 0x00, 0x99), align, max_lines: ITEM_NAME_LINES });
    }
    list.push(DrawCommand::Text { rect: name_rect, text: name, size: ITEM_NAME_FONT, weight: 400, color: text, align, max_lines: ITEM_NAME_LINES });
}
/// 与正式入口读取同一个已生效位置；不使用可能迁移目录的 prepare_config_directory。
pub(super) fn read_scene() -> Result<(WorkspaceSnapshot, ApplicationPreferences)>
{
    let dir = config_dir()?;
    read_scene_from(&dir)
}

pub(super) fn config_dir() -> Result<PathBuf>
{
    let bootstrap = PathBuf::from(std::env::var_os("APPDATA").ok_or_else(|| fail("APPDATA 不可用"))?).join("io.github.tiamo1208.desktop-tools");
    let dir: PathBuf = load_json(&bootstrap.join("config-location.json")).map_err(fail)?.unwrap_or(bootstrap);
    Ok(dir)
}
pub(super) fn read_scene_from(dir: &Path) -> Result<(WorkspaceSnapshot, ApplicationPreferences)>
{
    let path = dir.join("workspace-layout.json");
    if !path.is_file()
    {
        return Err(fail("未找到已保存的工作区，不绘制虚构样例"));
    }
    let scene = WorkspaceState::load_with_components(path, &[], &[]).and_then(|s| s.snapshot()).map_err(|e| fail(e.message))?;
    let settings: ApplicationPreferences = load_json(&dir.join("settings.json")).map_err(fail)?.unwrap_or_default();
    settings.validate().map_err(fail)?;
    Ok((scene, settings))
}

/// 一次装配的插件集合：会话、颜色表、本轮只读状态与逐实例内容盒。
///
/// 装配一次后绘制与命中读同一批帧；点击动作区时用同一实例、同一内容盒重渲染（`input.events`）。
/// 任何一步失败只记日志、跳过该插件：插件目录不存在、清单不合法、会话打开失败、单个实例渲染失败都各自降级。
pub(super) struct PluginStage
{
    sessions: Vec<crate::render_tree::PluginSession>, // 已打开的插件会话。
    palette: crate::render_tree::TokenPalette,        // 本次外观对应的颜色表。
    snapshots: std::collections::HashMap<String, serde_json::Value>, // 插件 id → 本轮 [state] 数据。
    frames: std::collections::HashMap<String, crate::render_tree::PluginTiles>, // 屏 id → 该屏插件帧。
    slots: std::collections::HashMap<String, StageSlot>, // 实例 → 装配信息（动作回传用）。
}

/// 一个待渲染实例的装配信息。
struct StageSlot
{
    plugin_id: String,
    capabilities: Vec<crate::contracts::ComponentCapability>,
    monitor_id: String,
    bounds: crate::render_tree::draw::Rect,
}

impl PluginStage
{
    /// 解析插件根、打开会话、拉一轮状态，并为本轮布局装配好各屏插件帧。
    pub(super) fn load(s: &WorkspaceSnapshot, p: &ApplicationPreferences, explicit: Option<&std::path::Path>) -> Self
    {
        use crate::render_tree::{PluginManifest, PluginSession, TokenPalette};
        let mut stage = Self { sessions: Vec::new(), palette: super::theme::resolve(p).palette, snapshots: std::collections::HashMap::new(), frames: std::collections::HashMap::new(), slots: std::collections::HashMap::new() };
        let Ok(dir) = config_dir()
        else
        {
            return stage;
        };
        // 诊断入口允许显式指定插件根（不改变正式偏好的语义）：命令行参数 > 环境变量 > 偏好。
        let override_root = explicit.filter(|path| path.is_dir()).map(std::path::Path::to_path_buf).or_else(|| std::env::var_os("DESKTOP_TOOLS_PLUGIN_DIR").map(std::path::PathBuf::from).filter(|path| path.is_dir()));
        let Ok(root) = override_root.map(Ok).unwrap_or_else(|| crate::preferences::resolve_plugin_directory(&p.plugin_directory, &dir))
        else
        {
            eprintln!("原生插件装配：插件目录不可用（偏好={:?}，配置目录={}）", p.plugin_directory, dir.display());
            return stage;
        };
        eprintln!("原生插件装配：插件根={}", root.display());
        eprintln!("原生插件装配：场景组件数={}", s.components.len());
        let mut state_sources: std::collections::HashMap<String, (String, crate::render_tree::StateSource)> = std::collections::HashMap::new(); // 插件 id → (作者, [state] 声明)。
        for entry in std::fs::read_dir(&root).into_iter().flatten().flatten()
        {
            let folder = entry.path();
            if !folder.is_dir()
            {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(folder.join("manifest.ini"))
            else
            {
                continue; // 没有清单的目录不是插件。
            };
            // 主题是纯数据插件（可以没有 entry/[entries]）：不参与原生渲染树装配，也不按清单不合法记录。
            if crate::component_runtime::parse_plugin_ini(&text).is_ok_and(|values| values.get("role").is_some_and(|role| role.trim() == "theme"))
            {
                continue;
            }
            let Ok(manifest) = PluginManifest::parse(&text)
            else
            {
                eprintln!("原生插件装配：清单不合法，目录={}", folder.display());
                continue;
            };
            let Some(plugin_id) = manifest.plugin_id.clone()
            else
            {
                eprintln!("原生插件装配：清单缺少 id，目录={}", folder.display());
                continue;
            };
            match PluginSession::open(&folder, "manifest.ini", &text)
            {
                Ok(session) =>
                {
                    // 声明了 [state] 的插件按作者 + 插件 id 定位自己的设置，供下面拉取只读状态。
                    if let (Some(state), Some(plugin_id)) = (manifest.state.clone(), manifest.plugin_id.clone())
                    {
                        state_sources.insert(plugin_id, (manifest.author.clone().unwrap_or_default(), state));
                    }
                    stage.sessions.push(session);
                }
                Err(error) => eprintln!("原生插件装配：会话打开失败，插件={plugin_id}，原因={error}"),
            }
        }
        if stage.sessions.is_empty()
        {
            return stage;
        }
        // 插件自有状态在装配期各拉一次：绘制只读，同一插件不按屏或按实例重复请求。
        stage.snapshots = pull_plugin_state(&state_sources, s, &dir);
        let Ok(monitors) = crate::platform::windows::enumerate_desktop_monitors()
        else
        {
            return stage;
        };
        for monitor in &monitors
        {
            let geometry = monitor_geometry(monitor);
            let mut instances: Vec<crate::render_tree::TileInstance<'_>> = Vec::new(); // 本屏待渲染实例。
            for component in &s.components
            {
                let Some(session) = stage.sessions.iter().find(|session| session.manifest().plugin_id.as_deref() == Some(component.component_id.as_str()))
                else
                {
                    eprintln!("原生插件装配：未找到会话，实例={}，组件={}", component.instance_id, component.component_id);
                    continue; // 内置组件或未安装的插件。
                };
                let Some(bounds) = component_content_box(s, p, &monitor.id, geometry, &component.instance_id)
                else
                {
                    eprintln!("原生插件装配：无内容盒，实例={}，屏={}", component.instance_id, monitor.id);
                    continue;
                };
                let bounds = crate::render_tree::draw::Rect::new(bounds.x, bounds.y, bounds.width, bounds.height);
                // 动作回传按实例找会话与内容盒：同一实例只属于一块屏。
                stage.slots.insert(component.instance_id.clone(), StageSlot { plugin_id: component.component_id.clone(), capabilities: session.manifest().required_capabilities.clone(), monitor_id: monitor.id.clone(), bounds });
                instances.push(crate::render_tree::TileInstance { instance_id: &component.instance_id, tile_type: "tile", session, capabilities: &session.manifest().required_capabilities, plugin_snapshot: stage.snapshots.get(&component.component_id), bounds });
            }
            if instances.is_empty()
            {
                continue;
            }
            let batch = crate::render_tree::render_frames(&instances, &stage.palette);
            for (instance, reason) in &batch.failures
            {
                eprintln!("原生插件装配：实例渲染失败，实例={instance}，原因={reason}");
            }
            if !batch.tiles.is_empty()
            {
                stage.frames.insert(monitor.id.clone(), batch.tiles);
            }
        }
        stage
    }

    /// 空装配：没有插件根的宿主与测试用，绘制与命中的插件帧为空。
    pub(super) fn empty() -> Self
    {
        Self { sessions: Vec::new(), palette: crate::render_tree::TokenPalette::dark(), snapshots: std::collections::HashMap::new(), frames: std::collections::HashMap::new(), slots: std::collections::HashMap::new() }
    }

    /// 常驻宿主用：点击一个动作区后重渲染并写回该屏帧；失败保持旧帧并返回 false。
    pub(super) fn dispatch_persist(&mut self, instance_id: &str, action: &str) -> bool
    {
        let Some(slot) = self.slots.get(instance_id)
        else
        {
            return false;
        };
        let monitor = slot.monitor_id.clone();
        let Some(frame) = self.dispatch(instance_id, action)
        else
        {
            return false;
        };
        match self.frames.get_mut(&monitor)
        {
            Some(tiles) =>
            {
                tiles.insert(instance_id.to_string(), frame);
                true
            }
            None => false,
        }
    }

    /// 全部显示器的插件帧（绘制与命中共用这一份）。
    pub(super) fn frames(&self) -> std::collections::HashMap<String, crate::render_tree::PluginTiles> { self.frames.clone() }

    /// 某屏的插件帧。
    pub(super) fn frames_for(&self, monitor_id: &str) -> Option<&crate::render_tree::PluginTiles> { self.frames.get(monitor_id) }

    /// 点击一个动作区：用 `input.events` 重渲染同一实例；失败只记 stderr 并返回 None。
    pub(super) fn dispatch(&self, instance_id: &str, action: &str) -> Option<crate::render_tree::TileFrame>
    {
        self.render_with_events(instance_id, &[crate::render_tree::host::TileEvent::new(action)])
    }

    /// 用给定事件重渲染一个实例；空事件就是本轮首帧。
    pub(super) fn render_with_events(&self, instance_id: &str, events: &[crate::render_tree::host::TileEvent]) -> Option<crate::render_tree::TileFrame>
    {
        let slot = self.slots.get(instance_id)?;
        let session = self.sessions.iter().find(|session| session.manifest().plugin_id.as_deref() == Some(slot.plugin_id.as_str()))?;
        match crate::render_tree::render_tile_instance(session, &slot.capabilities, self.snapshots.get(&slot.plugin_id), instance_id, "tile", events, slot.bounds, &self.palette)
        {
            Ok(frame) => Some(frame),
            Err(error) =>
            {
                eprintln!("原生插件动作：重渲染失败，实例={instance_id}，动作数={}，原因={error}", events.len());
                None
            }
        }
    }
}

/// 为声明了 `[state]` 的插件各拉一次只读状态：整批共用一份，绘制期不再发请求。
///
/// 只拉本轮工作区真的用到的插件：没有实例的插件不读凭据、不发请求。
/// 未配置、身份不一致、不可达等失败只记 stderr 原因、不注入，插件自己显示等待态（不当成空数据）。
fn pull_plugin_state(sources: &std::collections::HashMap<String, (String, crate::render_tree::StateSource)>, scene: &WorkspaceSnapshot, dir: &Path) -> std::collections::HashMap<String, serde_json::Value>
{
    let mut pulled = std::collections::HashMap::new(); // 插件 id → 本轮状态。
    for (plugin_id, (author, source)) in sources
    {
        if !scene.components.iter().any(|component| component.component_id == *plugin_id)
        {
            continue; // 本轮没有该插件的格子：不读设置、不读凭据。
        }
        let settings = match crate::preferences::read_plugin_settings(dir, author, plugin_id)
        {
            Ok(settings) => settings,
            Err(reason) =>
            {
                eprintln!("原生插件装配：插件设置读取失败，不注入状态，插件={plugin_id}，原因={reason}");
                continue;
            }
        };
        match crate::render_tree::state::pull(source, plugin_id, settings.as_ref())
        {
            Ok(Some(value)) =>
            {
                pulled.insert(plugin_id.clone(), value);
            }
            Ok(None) => eprintln!("原生插件装配：插件没有设置对象，不注入状态，插件={plugin_id}"),
            Err(reason) => eprintln!("原生插件装配：状态拉取失败，插件={plugin_id}，原因={reason}"),
        }
    }
    pulled
}

/// 限时诊断与常驻原生宿主使用同一只读快照投影。
pub fn run_workspace(plugin_dir: Option<&std::path::Path>) -> Result<DemoReport>
{
    let (scene, settings) = read_scene()?;
    // 系统图标与显示名读既有 Shell 枚举结果（列表图标需要 STA）；失败只画占位，不虚构图标。
    let facts = {
        let _apartment = super::host::ComApartment::enter().map_err(fail)?;
        Thumbs::load_facts().map_err(fail)?
    };
    // 取图在既有 Shell 图像 STA 上完成：首帧先画占位，结果落定后由宿主等事件重绘（不轮询）。
    let thumbs = Thumbs::start(facts).map_err(fail)?;
    // 插件帧在进绘制前装配一次；绘制只读，不在帧里重复求值插件。
    let stage = PluginStage::load(&scene, &settings, plugin_dir);
    let frames = stage.frames();
    let plugin_instances: usize = frames.values().map(|tiles| tiles.len()).sum();
    let report = run_scene(
        Duration::from_secs(8),
        |geometry, monitor, _, _| draw_snapshot_with_plugins(&scene, &settings, &monitor.id, geometry, Some(&thumbs), frames.get(&monitor.id)),
        Some(&thumbs),
    );
    eprintln!("原生工作区插件帧：屏数={} 实例数={plugin_instances}", frames.len());
    let stats = thumbs.stats();
    eprintln!("原生工作区取图：命中={} 未命中={} 排队={} 落定={}", stats.hits, stats.misses, stats.requested, stats.settled);
    report
}

/// 动作区诊断：把插件声明的每个动作区当作一次点击，走真实命中 → `input.events` → 重渲染。
///
/// 只回放动作、不打开窗口、不模拟鼠标；用于证明「声明的动作区可被原生命中，点击能改成新的一帧」。
/// 失效即失败关闭：声明的动作区点不中、或重渲染失败都让退出码非零，而不是只写日志。
pub fn run_actions(plugin_dir: Option<&std::path::Path>) -> Result<serde_json::Value>
{
    let (scene, settings) = read_scene()?;
    let stage = PluginStage::load(&scene, &settings, plugin_dir);
    let monitors = crate::platform::windows::enumerate_desktop_monitors().map_err(|error| fail(&error))?;
    let mut declared = 0usize; // 声明过的动作区总数。
    let mut hit = 0usize; // 原生命中判定为动作区的次数。
    let mut rerendered = 0usize; // 成功重渲染的次数。
    let mut changed = 0usize; // 重渲染后绘制指令变化的次数。
    let mut findings: Vec<String> = Vec::new(); // 失败关闭的读数。
    for monitor in &monitors
    {
        let geometry = monitor_geometry(monitor);
        let frames = stage.frames_for(&monitor.id);
        let hits = super::input::HitScene::new(scene_hits(&scene, &settings, &monitor.id, geometry, None, frames), None);
        let Some(tiles) = frames
        else
        {
            continue;
        };
        for entry in hits.entries()
        {
            // 动作区与绘制来自同一次布局：命中场景里的动作矩形就是可点的那些。
            for (action, rect) in entry.actions.clone()
            {
                declared += 1;
                let center = (rect.x + rect.width / 2., rect.y + rect.height / 2.);
                match hits.hit(center.0, center.1).map(|hit| (hit.region, hit.id))
                {
                    Some((super::input::HitRegion::Action(found), instance)) if found == action =>
                    {
                        hit += 1;
                        let Some(previous) = tiles.get(&instance) else
                        {
                            findings.push(format!("动作区命中的实例没有帧：屏={}，实例={instance}，动作={action}", monitor.id));
                            continue;
                        };
                        match stage.dispatch(&instance, &action)
                        {
                            Some(frame) =>
                            {
                                rerendered += 1;
                                if frame.draw.commands() != previous.draw.commands()
                                {
                                    changed += 1;
                                }
                            }
                            None => findings.push(format!("动作重渲染失败：屏={}，实例={instance}，动作={action}", monitor.id)),
                        }
                    }
                    other => findings.push(format!("动作区未被原生命中：屏={}，实例={}，动作={action}，实际={other:?}", monitor.id, entry.id)),
                }
            }
        }
    }
    let report = serde_json::json!({
        "monitors": monitors.len(),
        "declared_actions": declared,
        "hit_actions": hit,
        "rerendered": rerendered,
        "changed_frames": changed,
        "findings": findings,
    });
    println!("{report}");
    if declared == 0
    {
        return Err(fail("当前布局里的插件没有声明动作区，无法验证动作命中"));
    }
    if !report["findings"].as_array().is_some_and(Vec::is_empty)
    {
        return Err(fail("动作区诊断发现未命中的声明动作"));
    }
    Ok(report)
}

/// 显示器工作区几何（与 [`crate::render::host::run_scene`] 同一套换算）。
fn monitor_geometry(monitor: &crate::contracts::DesktopHostMonitor) -> HostGeometry
{
    let work = super::geometry::PixelRect::new(monitor.work_x, monitor.work_y, monitor.work_x + monitor.work_width as i32, monitor.work_y + monitor.work_height as i32);
    HostGeometry::for_work_area(work, super::geometry::DpiScale::new(monitor.dpi))
}

/// 源矩形是工作区局部 DIP，不加全局显示器偏移；超宽高先缩到工作区，再将边缘移回。
fn local_rect(bounds: WorkspaceRect, geometry: HostGeometry, collapsed: Option<f32>) -> Rect
{
    let (w, h) = geometry.dip_size();
    let width = (bounds.width as f32).clamp(0., w);
    let height = collapsed.unwrap_or(bounds.height as f32).clamp(0., h);
    Rect::new((bounds.left as f32).clamp(0., w - width), (bounds.top as f32).clamp(0., h - height), width, height)
}

/// 同一位置上的多个格子按持久层级绘制。组件无持久层级，使用快照顺序。
/// 格子内容盒：外壳内边距 10、标题轨道下 6、底部 6（绘制与插件帧装配共用）。
pub(super) fn content_area(r: Rect, header: f32) -> Rect { Rect::new(r.x + 10., r.y + header + 6., (r.width - 20.).max(0.), (r.height - header - 12.).max(0.)) }

/// 门户内容盒：与 [`scene_blocks`] 同一套外壳几何；折叠时没有内容。
pub(super) fn portal_content_box(s: &WorkspaceSnapshot, _p: &ApplicationPreferences, id: &str, g: HostGeometry, portal_id: &str) -> Option<Rect>
{
    let portal = s.folder_portals.iter().find(|portal| portal.id == portal_id && portal.monitor_id == id)?;
    if portal.appearance.collapsed
    {
        return None;
    }
    let (r, header) = shell_rects(portal.bounds, g, Some(&portal.appearance), false, HEADER);
    Some(super::portal_tile::content_box(r, header))
}

/// 门户绘制颜色：表面文字与强调色都取主题令牌，深浅由桌面主题决定。
fn portal_style(p: &ApplicationPreferences) -> super::portal_tile::PortalStyle
{
    let theme = super::theme::resolve(p);
    super::portal_tile::PortalStyle {
        text: theme.palette.resolve_name("--fence-text").unwrap_or(Color(0xe8eff0ff)),
        accent: theme.palette.resolve_name("--fence-focus-border").unwrap_or(Color(0x2563ebff)),
        dark: p.desktop_appearance.theme != crate::contracts::settings::ApplicationTheme::Light,
    }
}

/// 组件实例的内容盒：与 [`scene_blocks`] 用同一套外壳几何，供装配插件帧用。
pub(super) fn component_content_box(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, instance_id: &str) -> Option<Rect>
{
    let c = s.components.iter().find(|c| c.instance_id == instance_id && c.projection_monitor_id.as_deref().unwrap_or(&c.monitor_id) == id)?;
    let a = s.tile_appearances.get(&format!("component:{}", c.instance_id));
    let (r, header) = shell_rects(c.projection_monitor_id.as_ref().and(c.projection_bounds).unwrap_or(c.bounds), g, a, a.is_some_and(|a| a.collapsed), if c.component_id == "official.collect-box" { 56. } else { HEADER });
    Some(content_area(r, header))
}

/// 组件标题与可见性：绘制与命中共用一份规则，避免两处漂移。
fn component_view(p: &ApplicationPreferences, component_id: &str) -> Option<(String, bool)>
{
    Some(match component_id
    {
        "official.local-clock" => ("本地时间".to_string(), p.clock_enabled),
        "official.music-control" => ("音乐控制".to_string(), p.music_enabled),
        "official.weather" => ("天气".to_string(), p.weather_enabled),
        "official.collect-box" => ("收集箱".to_string(), p.collect_enabled),
        "official.debug-test" => ("测试".to_string(), cfg!(debug_assertions) && p.debug_enabled),
        other => (other.to_string(), !p.disabled_plugins.iter().any(|v| v == other)),
    })
}

/// 外壳矩形与标题轨道高度：绘制与命中都用它，保证两边算的是同一个盒子。
fn shell_rects(bounds: WorkspaceRect, g: HostGeometry, appearance: Option<&TileAppearance>, collapsed: bool, closed_h: f32) -> (Rect, f32)
{
    let r = local_rect(bounds, g, collapsed.then_some(closed_h));
    let header = if collapsed
    {
        // 页面：收起时标题轨道 = 收起高度 - 4（如收集箱 56 → 52），标题与折叠摘要都画在轨道里。
        (r.height - 4.).max(HEADER.min(r.height))
    }
    else if !appearance.is_some_and(|a| a.title_mode == TileTitleMode::Hover)
    {
        HEADER.min(r.height)
    }
    else
    {
        0.
    };
    (r, header)
}

pub(super) fn draw_snapshot(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry) -> DrawList { draw_with_content(s, p, id, g, None, None) }
/// 带插件帧的绘制：帧集合由装配方准备，绘制只读。
pub(super) fn draw_snapshot_with_plugins(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, thumbs: Option<&Thumbs>, plugins: Option<&PluginTiles>) -> DrawList
{
    draw_with_content_with_plugins(s, p, id, g, None, thumbs, plugins)
}

/// 带取图来源的绘制：真实项目图标/缩略图由 [`Thumbs`] 只读缓存提供，未就绪先画占位。
pub(super) fn draw_snapshot_with(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, thumbs: &Thumbs) -> DrawList { draw_with_content(s, p, id, g, None, Some(thumbs)) }
/// 绘制与命中共用的块：`order` 只在 [`scene_blocks`] 里算一次，绘制顺序与命中优先级都来自它。
pub(super) struct Block
{
    pub id: String,
    pub kind: super::input::TargetKind,
    pub rect: Rect,                          // 绘制矩形（未裁剪）。
    pub header: f32,                         // 标题轨道高度，0 表示没有标题轨道。
    pub members: Vec<(String, Rect)>,        // 成员绘制矩形（未裁剪）。
    pub actions: Vec<(String, Rect)>,        // 插件声明的动作区（已按内容盒平移并裁剪，未裁到视口）。
    pub content_clip: Option<Rect>,          // 围栏内容框；命中用它裁成员。
    pub priority: i32,                       // 与前端 `data-hit-priority` 一致的优先级。
    pub z: i32,                              // 与前端计算的 z-index 一致的层级。
    pub list: DrawList,                      // 该块的绘制指令。
}

/// 与 `.desktop-tile` 的 `FENCE_Z_INDEX_BASE` 一致的层级基数（围栏与门户都用它）。
const TILE_Z_BASE: i32 = 1000;

/// 生成该显示器上的全部块，并**按绘制顺序**返回（层级低 → 高）。
///
/// 唯一排序点：`(z, priority)` 稳定升序。绘制按这个 Vec 顺序拼指令，命中按它的**逆序**查找，
/// 所以「谁画在上面」与「谁先被点到」永远一致（同层门户在组件之后画 ⇒ 门户先命中）。
/// 焦点块整体移到末尾：内容与边框一起上移，命中也随之最先命中焦点块。
pub(super) fn scene_blocks(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, content: Option<&super::content::Content>, thumbs: Option<&Thumbs>, plugins: Option<&PluginTiles>, focus: Option<&str>) -> Vec<Block>
{
    use super::input::TargetKind;
    // 原生主题：外壳三色与项目名称阴影都取自主题数据（主题令牌覆盖内置值，焦点色跟随桌面强调色）。
    let theme = super::theme::resolve(p);
    let fill = theme.palette.resolve_name("--fence-surface").unwrap_or(Color(0x20262894));
    let edge = theme.palette.resolve_name("--fence-border").unwrap_or(Color(0xd2e0e361));
    let text = theme.palette.resolve_name("--fence-text").unwrap_or(Color(0xe8eff0ff));
    let item_shadow = theme.item_text_shadow;
    let radius = p.corner_radius.min(8) as f32;
    let decor = theme.decor.clone(); // 主题装饰：只影响绘制，不参与几何与命中。
    let mut blocks: Vec<Block> = Vec::new();
    let shell = |bounds: WorkspaceRect, title: &str, appearance: Option<&TileAppearance>, collapsed: bool, closed_h: f32, subtitle: Option<&str>, portal: bool| -> (DrawList, Rect, f32) {
        let (r, header) = shell_rects(bounds, g, appearance, collapsed, closed_h);
        let mut l = DrawList::new();
        // 投影：D2D 没有模糊指令，按模糊半径把颜色折成两层偏心垫层（第一版近似）。
        if let Some((color, blur, offset)) = &decor.shadow
        {
            let alpha = (blur / 32.).clamp(0.08, 0.45) * color.to_unit()[3];
            for (index, spread) in [0f32, 2f32].iter().enumerate()
            {
                let shadow = Rect::new(r.x - spread, r.y + offset - spread, r.width + spread * 2., r.height + spread * 2.);
                l.push(DrawCommand::FillRoundRect { rect: shadow, radius: radius + spread, color: color.with_alpha(alpha * if index == 0 { 0.55 } else { 0.3 }) });
            }
        }
        // 表面：声明切角时用多边形轮廓（圆角用折线近似），否则圆角矩形；渐变优先。
        if let Some(bevel) = decor.bevel
        {
            let outline = surface_outline(r, radius, bevel);
            if let Some((from, to, angle)) = &decor.gradient
            {
                l.push(DrawCommand::FillPolygonGradient { points: outline, from: *from, to: *to, angle: *angle });
            }
            else
            {
                l.push(DrawCommand::FillPolygon { points: outline, color: decor.fill.unwrap_or(fill) });
            }
        }
        else if let Some((from, to, angle)) = &decor.gradient
        {
            l.push(DrawCommand::FillLinearGradient { rect: r, radius, from: *from, to: *to, angle: *angle });
        }
        else
        {
            l.push(DrawCommand::FillRoundRect { rect: r, radius, color: decor.fill.unwrap_or(fill) });
        }
        // 扫描线纹理：按行距画 1 DIP 细线，最多 64 条（只装饰表面）。
        if let Some((color, spacing)) = &decor.texture
        {
            let step = spacing.max(1.);
            let mut y = r.y + step;
            let mut count = 0;
            while y < r.bottom() && count < 64
            {
                l.push(DrawCommand::FillRoundRect { rect: Rect::new(r.x + 1., y, (r.width - 2.).max(0.), 1.), radius: 0., color: *color });
                y += step;
                count += 1;
            }
        }
        let inner = Rect::new(r.x + 0.5, r.y + 0.5, (r.width - 1.).max(0.), (r.height - 1.).max(0.));
        let border = decor.border.unwrap_or(edge);
        if let Some(bevel) = decor.bevel
        {
            l.push(DrawCommand::StrokePolygon { points: surface_outline(inner, (radius - 0.5).max(0.), bevel), width: 1., color: border });
        }
        else
        {
            l.push(DrawCommand::StrokeRoundRect { rect: inner, radius: (radius - 0.5).max(0.), width: 1., color: border });
        }
        if header > 0.
        {
            let size = p.font_size as f32;
            let label: String = appearance.and_then(|a| a.title.as_deref()).unwrap_or(title).into();
            // 标题内边距 4 DIP、字重 650（页面 `.desktop-tile-header` padding: 2px 4px、h2 font-weight: 650）。
            if let Some(rule) = decor.title_rule
            {
                // 标题下细线：只装饰标题轨道底部，不改变轨道高度。
                l.push(DrawCommand::FillRoundRect { rect: Rect::new(r.x + 4., r.y + header - 1., (r.width - 8.).max(0.), 1.), radius: 0., color: rule });
            }
            let weight = decor.title_weight.unwrap_or(650);
            match subtitle
            {
                Some(subtitle) if collapsed =>
                {
                    // 收起态两行：标题 + 折叠摘要，行距 6（页面 `__text[data-has-subtitle]` 的 gap）。
                    let line = size * 1.25;
                    let sub_line = 12. * 1.2;
                    let top = ((header - (line + 6. + sub_line)) / 2.).max(0.);
                    l.push(DrawCommand::Text { rect: Rect::new(r.x + 4., r.y + top, (r.width - 8.).max(0.), line), text: label, size, weight, color: text, align: TextAlign::Start, max_lines: 1 });
                    l.push(DrawCommand::Caption { rect: Rect::new(r.x + 4., r.y + top + line + 6., (r.width - 8.).max(0.), sub_line), text: subtitle.into(), size: 12., weight: 400, color: text.with_alpha(0.78), align: TextAlign::Start });
                }
                _ if portal =>
                {
                    // 门户标题在内缩 2 DIP 后的标题轨道内居中；不改变其他格子的外壳。
                    let track = header.min((r.height - 4.).max(0.));
                    let line = (size * 1.4615).round().min(track.max(0.));
                    let y = r.y + 2. + (track - line).max(0.) / 2.;
                    l.push(DrawCommand::Text { rect: Rect::new(r.x + 6., y, (r.width - 14.).max(0.), line), text: label, size, weight, color: text, align: TextAlign::Start, max_lines: 1 });
                }
                _ =>
                {
                    let y = (header - size * 1.5).max(0.) / 2.;
                    l.push(DrawCommand::Text { rect: Rect::new(r.x + 4., r.y + y, (r.width - 8.).max(0.), header - y), text: label, size, weight, color: text, align: TextAlign::Start, max_lines: 1 });
                }
            }
        }
        (l, r, header)
    };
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
        let (mut l, r, header) = shell(f.projection_monitor_id.as_ref().and(f.projection_bounds).unwrap_or(f.bounds), &f.title, a, collapsed, HEADER, None, false);
        let mut members: Vec<(String, Rect)> = Vec::new();
        let mut content_clip = None;
        if !collapsed && r.height > header + 4.
        {
            let clip = Rect::new(r.x + 2., r.y + 2. + header, (r.width - 4.).max(0.), r.height - header - 4.);
            content_clip = Some(clip);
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
                    draw_item(&mut l, member, rect, f.layout_mode == FenceLayoutMode::List, text, false, thumbs);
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
        let Some((label, enabled)) = component_view(p, &c.component_id) else { continue };
        if !enabled
        {
            continue;
        }
        let a = s.tile_appearances.get(&format!("component:{}", c.instance_id));
        // 收集箱收起时标题换成最新条目、下面补摘要首行（页面 collapsedTitle/subtitle 同源）。
        let collapsed = a.is_some_and(|a| a.collapsed);
        let peek = if collapsed && c.component_id == "official.collect-box" { content.and_then(|content| content.collect_peek()) } else { None };
        let title_text: &str = peek.map(|(title, _)| title).unwrap_or(&label);
        let subtitle: Option<&str> = peek.map(|(_, summary)| summary);
        let (mut l, r, header) = shell(c.projection_monitor_id.as_ref().and(c.projection_bounds).unwrap_or(c.bounds), title_text, a, collapsed, if c.component_id == "official.collect-box" { 56. } else { HEADER }, subtitle, false);
        // 插件格子优先：已经渲染好的帧按内容盒平移进格子；没有帧才回落到内置内容。
        let mut actions: Vec<(String, Rect)> = Vec::new(); // 本次绘制的动作区，与帧同一次布局产出。
        let mut content_clip = None; // 有插件帧时把内容盒当可见区，命中按它裁剪。
        if let Some(frame) = plugins.and_then(|tiles| tiles.get(&c.instance_id))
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
        // 组件本体是 `data-hit-kind="component"`、优先级 60；顶层组件没有自己的 z-index，按 0 计。
        blocks.push(Block { id: c.instance_id.clone(), kind: TargetKind::Component, rect: r, header, members: Vec::new(), actions, content_clip, priority: 60, z: 0, list: l });
    }
    for portal in &s.folder_portals
    {
        if p.folder_portal_enabled && portal.monitor_id == id
        {
            let label = Path::new(&portal.root_path).file_name().and_then(|v| v.to_str()).unwrap_or("文件夹门户");
            let (mut l, r, header) = shell(portal.bounds, label, Some(&portal.appearance), portal.appearance.collapsed, HEADER, None, true);
            // 门户内容自己画导航、列表与三态；折叠时只保留外壳。
            let mut content_clip = None;
            if !portal.appearance.collapsed
            {
                let area = super::portal_tile::content_box(r, header);
                if area.width > 0. && area.height > 0.
                {
                    if let Some(content) = content
                        && let Some(view) = content.portal_view(&portal.id)
                    {
                        let layout = super::portal_tile::layout(&view, area, content.portal_scroll(&portal.id), p.font_size as f32);
                        super::portal_tile::draw(&mut l, &view, &layout, &portal_style(p));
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
pub(super) fn draw_with_content(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, content: Option<&super::content::Content>, thumbs: Option<&Thumbs>) -> DrawList
{
    draw_with_content_with_plugins(s, p, id, g, content, thumbs, None)
}

/// 内容 + 图标 + 插件帧三者的公共出口。
pub(super) fn draw_with_content_with_plugins(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, content: Option<&super::content::Content>, thumbs: Option<&Thumbs>, plugins: Option<&PluginTiles>) -> DrawList
{
    let mut list = join(scene_blocks(s, p, id, g, content, thumbs, plugins, None));
    append_overlay(&mut list, p, g);
    list
}

/// 带切角的表面轮廓：左上与右下各削 45° 切角，另外两角用折线近似圆角（顺时针）。
fn surface_outline(rect: Rect, radius: f32, bevel: f32) -> Vec<(f32, f32)>
{
    let (x0, y0, x1, y1) = (rect.x, rect.y, rect.right(), rect.bottom());
    let r = radius.min(rect.width / 2.).min(rect.height / 2.).max(0.);
    let b = bevel.min(rect.width / 2.).min(rect.height / 2.).max(0.);
    let mut points = Vec::with_capacity(20);
    points.push((x0, y0 + b));
    points.push((x0 + b, y0));
    push_arc(&mut points, x1 - r, y0 + r, r, -std::f32::consts::FRAC_PI_2, 0.);
    points.push((x1, y1 - b));
    points.push((x1 - b, y1));
    push_arc(&mut points, x0 + r, y1 - r, r, std::f32::consts::FRAC_PI_2, std::f32::consts::PI);
    points
}

/// 把一段圆弧拆成折线点（6 段足够贴合 4–8 DIP 圆角）。
fn push_arc(points: &mut Vec<(f32, f32)>, cx: f32, cy: f32, radius: f32, from: f32, to: f32)
{
    const STEPS: usize = 6;
    for step in 0..=STEPS
    {
        let angle = from + (to - from) * step as f32 / STEPS as f32;
        points.push((cx + radius * angle.cos(), cy + radius * angle.sin()));
    }
}

/// 全屏装饰叠层：画在全部内容之上、不铺底、不参与布局与命中。
fn append_overlay(list: &mut DrawList, p: &ApplicationPreferences, g: HostGeometry)
{
    let Some((color, scanlines)) = super::theme::resolve(p).decor.overlay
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

/// 指针落在哪个可交互控件上：收集箱滚动条滑块、天气翻页按钮（只返回可用控件）。
/// 诊断与常驻运行器共用；命中几何与绘制都从同一个内容盒算出。
pub(super) fn control_at(s: &WorkspaceSnapshot, p: &ApplicationPreferences, monitor: &str, desktop: HostGeometry, content: &super::content::Content, point: (f32, f32)) -> Option<(String, String)>
{
    for component in s.components.iter()
    {
        let Some(area) = component_content_box(s, p, monitor, desktop, &component.instance_id)
        else
        {
            continue;
        };
        if !area.contains(point.0, point.1)
        {
            continue;
        }
        if component.component_id == "official.collect-box"
        {
            if let Some((_, thumb)) = content.collect_scrollbar(area, &component.instance_id)
                && thumb.contains(point.0, point.1)
            {
                return Some((component.instance_id.clone(), "scrollbar".to_string()));
            }
            return None;
        }
        if component.component_id == "official.weather"
        {
            let mode = super::content::weather_mode(area.width, area.height);
            if matches!(mode, super::content::WeatherMode::Hourly | super::content::WeatherMode::Full)
                && let Some(step) = content.weather_hourly_button_at(&component.instance_id, area, point)
            {
                let control = if step < 0 { "page-prev" } else { "page-next" };
                return Some((component.instance_id.clone(), control.to_string()));
            }
            return None;
        }
    }
    None
}

/// 松开左键是否触发控件：只有按下与松开在同一实例的同一控件上才触发；翻页按钮给步长。
pub(super) fn release_step(pressed: Option<(&str, &str)>, over: Option<(&str, &str)>) -> Option<isize>
{
    let (pressed_instance, pressed_control) = pressed?;
    let (over_instance, over_control) = over?;
    if pressed_instance != over_instance || pressed_control != over_control
    {
        return None;
    }
    match over_control
    {
        "page-prev" => Some(-1),
        "page-next" => Some(1),
        _ => None, // 滚动条在按下时就开始拖动，松开不再动作。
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

/// 命中场景：直接由 [`scene_blocks`] 的**同一个顺序**生成，不再单独排序。
pub(super) fn scene_hits(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, focus: Option<&str>, plugins: Option<&PluginTiles>) -> Vec<super::input::HitEntry>
{
    use super::input::{HitEntry, TargetKind};
    let (width, height) = g.dip_size();
    let viewport = Rect::new(0., 0., width, height);
    let mut entries: Vec<HitEntry> = Vec::new();
    // 背景：整块表面、最低优先级，对应前端 `workspace-background`（priority 1）。
    entries.push(HitEntry::new("workspace-background", TargetKind::Background, viewport, 0., Vec::new(), 1, i32::MIN, Some(viewport)));
    for block in scene_blocks(s, p, id, g, None, None, plugins, focus)
    {
        // 成员与格子的命中范围都要和可见区域（内容框 / 视口）求交，不用未裁剪矩形。
        let members = block
            .members
            .into_iter()
            .filter_map(|(id, rect)| {
                let clip = match (block.content_clip, Some(viewport)) {
                    (Some(content), Some(viewport)) => intersect(content, viewport),
                    (None, Some(viewport)) => Some(viewport),
                    _ => None,
                };
                let clip = clip.unwrap_or(viewport);
                intersect(rect, clip).map(|visible| (id, visible))
            })
            .collect();
        // 动作区在生成时已按内容盒裁剪，这里只需再和视口求交。
        let actions = block.actions.into_iter().filter_map(|(action, rect)| intersect(rect, viewport).map(|visible| (action, visible))).collect();
        entries.push(HitEntry::new(block.id, block.kind, block.rect, block.header, members, block.priority, block.z, Some(viewport)).with_actions(actions));
    }
    entries
}

/// 两个矩形的交集；没有交叠时返回 None。
pub(super) fn intersect(a: Rect, b: Rect) -> Option<Rect>
{
    let left = a.x.max(b.x);
    let top = a.y.max(b.y);
    let right = a.right().min(b.right());
    let bottom = a.bottom().min(b.bottom());
    if right > left && bottom > top { Some(Rect::new(left, top, right - left, bottom - top)) } else { None }
}

/// 带焦点态的场景：同一个块的列表，焦点块已经整体排到最后（内容 + 边框一起上移）。
pub(super) fn draw_with_focus_and_plugins(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, focus: Option<&str>, plugins: Option<&PluginTiles>) -> DrawList
{
    draw_with_focus_inner(s, p, id, g, focus, None, None, plugins, &[])
}

/// 带焦点、内置内容与插件帧的绘制：输入原型窗口用同一条绘制路径，内容与桌面一致。
pub(super) fn draw_with_focus_content_and_plugins(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, focus: Option<&str>, content: Option<&super::content::Content>, plugins: Option<&PluginTiles>) -> DrawList
{
    draw_with_focus_inner(s, p, id, g, focus, content, None, plugins, &[])
}

/// 带焦点、内置内容、真实图标/缩略图与插件帧的绘制：常驻桌面默认路径用这条，避免画出占位图标。
pub(super) fn draw_with_focus_content_thumbs_and_plugins(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, focus: Option<&str>, content: Option<&super::content::Content>, thumbs: Option<&Thumbs>, plugins: Option<&PluginTiles>) -> DrawList
{
    draw_with_focus_inner(s, p, id, g, focus, content, thumbs, plugins, &[])
}

/// 带焦点、内容、真实图标、插件帧与选择集合的绘制：常驻桌面用这条，选中项画强调描边。
pub(super) fn draw_with_focus_content_thumbs_plugins_selected(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, focus: Option<&str>, content: Option<&super::content::Content>, thumbs: Option<&Thumbs>, plugins: Option<&PluginTiles>, selected: &[String]) -> DrawList
{
    draw_with_focus_inner(s, p, id, g, focus, content, thumbs, plugins, selected)
}

/// 带焦点的绘制：插件帧可选，焦点外框与无插件时同一套几何。
pub(super) fn draw_with_focus(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, focus: Option<&str>) -> DrawList
{
    draw_with_focus_inner(s, p, id, g, focus, None, None, None, &[])
}

fn draw_with_focus_inner(s: &WorkspaceSnapshot, p: &ApplicationPreferences, id: &str, g: HostGeometry, focus: Option<&str>, content: Option<&super::content::Content>, thumbs: Option<&Thumbs>, plugins: Option<&PluginTiles>, selected: &[String]) -> DrawList
{
    let mut blocks = scene_blocks(s, p, id, g, content, thumbs, plugins, focus);
    let accent = super::input::focus_border_color(&p.desktop_appearance.accent_color);
    let radius = p.corner_radius.min(8) as f32;
    if let Some(focus) = focus
    {
        if let Some(block) = blocks.iter_mut().rev().find(|block| block.id == focus)
        {
            // 焦点边框画在该块自己的指令末尾：和内容同层，随块一起被抬到最上层。
            let r = block.rect;
            let inner = Rect::new(r.x + 0.5, r.y + 0.5, (r.width - 1.).max(0.), (r.height - 1.).max(0.));
            // 主题冷光（decoration.light）：原生桌面上唯一稳定的「活动表面」是焦点块，冷光跟随焦点描边。
            let glow = super::theme::resolve(p).decor.light;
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
    let accent = super::input::focus_border_color(&p.desktop_appearance.accent_color);
    let mut outlines: Vec<Rect> = Vec::new();
    if !selected.is_empty()
    {
        for block in blocks.iter()
        {
            if block.kind == super::input::TargetKind::Item && selected.iter().any(|id| id == &block.id)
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
pub(super) fn focus_border_hex(p: &ApplicationPreferences) -> String
{
    super::input::focus_border_color(&p.desktop_appearance.accent_color).to_hex_rgb()
}

/// 布局与偏好的指纹：只读文件字节做散列，用于证明诊断前后没有写盘。
pub(super) fn layout_fingerprint() -> Result<(String, String)>
{
    use std::hash::{Hash, Hasher};
    let dir = config_dir()?;
    let digest = |path: PathBuf| -> Result<String> {
        let bytes = std::fs::read(&path).map_err(|e| fail(format!("{}：{e}", path.display())))?;
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        bytes.hash(&mut hasher);
        Ok(format!("{:016x}/{}B", hasher.finish(), bytes.len()))
    };
    Ok((digest(dir.join("workspace-layout.json"))?, digest(dir.join("settings.json"))?))
}

#[cfg(test)]
mod tests
{
    use super::super::geometry::{DpiScale, PixelRect};
    use super::*;

    /// 两屏共享同一份布局：只在有效投影屏绘制，输入快照不变，框与标题轨道均使用局部 DIP。
    #[test]
    fn projected_fence_with_placeholder_uses_source_geometry()
    {
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({"schemaVersion":1,"revision":4,"fences":[{"id":"f","title":"资料","monitorId":"A","projectionMonitorId":"B","projectionBounds":{"left":30,"top":40,"width":200,"height":160},"bounds":{"left":0,"top":0,"width":300,"height":200},"members":["a"],"layoutMode":"tile","scrollTop":0,"collapsed":false,"lastExpandedHeight":200,"zIndex":1}],"unclassifiedItems":[]})).unwrap();
        let g = HostGeometry::for_work_area(PixelRect::new(-1200, 0, 0, 900), DpiScale::new(144));
        let p = ApplicationPreferences { corner_radius: 12, ..Default::default() };
        assert!(draw_snapshot(&scene, &p, "A", g).is_empty());
        let list = draw_snapshot(&scene, &p, "B", g);
        assert!(list.is_balanced());
        assert!(matches!(list.commands()[0], DrawCommand::FillRoundRect { rect, radius: 8., .. } if rect == Rect::new(30., 40., 200., 160.)));
        assert!(matches!(list.commands()[1], DrawCommand::StrokeRoundRect { width: 1., .. }));
        assert!(matches!(&list.commands()[2], DrawCommand::Text { text, .. } if text == "资料"));
        assert!(matches!(list.commands()[3], DrawCommand::PushClip { rect } if rect.y == 40. + 2. + 28.));
        // 成员格原点 (40, 78)：图标 48 在单元格内水平居中，上留 8px 内边距 + 1px 边框（页面 .desktop-item 内边距）。
        assert!(matches!(list.commands()[4], DrawCommand::FillRoundRect { rect, .. } if rect == Rect::new(50., 87., 48., 48.)));
    }

    #[test]
    fn clamp_relative_dip_on_negative_origin_monitor()
    {
        let g = HostGeometry::for_work_area(PixelRect::new(-1800, 30, 0, 1230), DpiScale::new(144));
        let r = local_rect(WorkspaceRect { left: 1100., top: -20., width: 240., height: 160. }, g, None);
        assert_eq!(r, Rect::new(960., 0., 240., 160.));
    }

    /// F1：绘制顺序与命中顺序来自同一个块列表；焦点块整体上移后两边一起变。
    #[test]
    fn draw_and_hit_share_one_block_order()
    {
        use super::super::input::HitScene;
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 7,
            "fences": [
                {"id": "low", "title": "低", "monitorId": "A", "bounds": {"left": 0.0, "top": 0.0, "width": 200.0, "height": 200.0}, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 200.0, "zIndex": 1},
                {"id": "high", "title": "高", "monitorId": "A", "bounds": {"left": 50.0, "top": 50.0, "width": 200.0, "height": 200.0}, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 200.0, "zIndex": 2}
            ],
            "unclassifiedItems": []
        })).unwrap();
        let p = ApplicationPreferences::default();
        let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));

        let blocks = scene_blocks(&scene, &p, "A", g, None, None, None, None);
        let block_ids: Vec<&str> = blocks.iter().map(|block| block.id.as_str()).collect();
        assert_eq!(block_ids, vec!["low", "high"]);
        let hits = scene_hits(&scene, &p, "A", g, None, None);
        let hit_ids: Vec<&str> = hits.iter().skip(1).map(|entry| entry.id.as_str()).collect();
        assert_eq!(hit_ids, block_ids, "命中条目顺序必须与绘制顺序一致（除背景外）");
        assert_eq!(HitScene::new(hits, None).hit(100.0, 100.0).unwrap().id, "high");

        // 焦点 low：块整体移到末尾，命中也是 low 最先，重叠区不再点到 high。
        let focused_blocks = scene_blocks(&scene, &p, "A", g, None, None, None, Some("low"));
        assert_eq!(focused_blocks.last().map(|block| block.id.as_str()), Some("low"));
        let focused_hits = scene_hits(&scene, &p, "A", g, Some("low"), None);
        assert_eq!(focused_hits.last().map(|entry| entry.id.as_str()), Some("low"));
        assert_eq!(HitScene::new(focused_hits, Some("low")).hit(100.0, 100.0).unwrap().id, "low", "焦点格置顶后应吃掉重叠区命中");

        // 焦点边框画在焦点块自己的指令末尾：内容与边框同层，一起上移。
        let list = draw_with_focus(&scene, &p, "A", g, Some("low"));
        let last_is_accent = matches!(list.commands().last(), Some(DrawCommand::StrokeRoundRect { width, .. }) if (*width - 1.0).abs() < f32::EPSILON);
        assert!(last_is_accent, "最后一条应是焦点边框描边");
    }

    /// F2：成员的命中范围是「成员矩形 ∩ 内容框 ∩ 视口」，越出可见区域的片段不参与命中。
    #[test]
    fn members_are_clipped_to_content_and_viewport()
    {
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 8,
            "fences": [
                {"id": "f", "title": "围栏", "monitorId": "A", "bounds": {"left": 40.0, "top": -60.0, "width": 300.0, "height": 200.0}, "members": ["m1", "m2", "m3", "m4", "m5", "m6"], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 200.0, "zIndex": 1}
            ],
            "unclassifiedItems": []
        })).unwrap();
        let p = ApplicationPreferences::default();
        let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
        let entries = scene_hits(&scene, &p, "A", g, None, None);
        let fence = entries.iter().find(|entry| entry.id == "f").expect("围栏条目");
        assert!(!fence.members.is_empty(), "至少应有可见成员");
        // 内容框按**实际绘制矩形**（已钳进工作区）推出，而不是按快照里的原始 bounds。
        let content = Rect::new(fence.rect.x + 2.0, fence.rect.y + 2.0 + fence.header, (fence.rect.width - 4.0).max(0.0), (fence.rect.height - fence.header - 4.0).max(0.0));
        let viewport = Rect::new(0.0, 0.0, 800.0, 600.0);
        for (id, rect) in &fence.members
        {
            assert!(rect.x >= content.x - 0.01 && rect.right() <= content.right() + 0.01, "成员 {id} 必须裁到内容框：{rect:?}");
            assert!(rect.y >= content.y - 0.01 && rect.bottom() <= content.bottom() + 0.01, "成员 {id} 必须裁到内容框：{rect:?}");
            assert!(rect.y >= viewport.y - 0.01 && rect.bottom() <= viewport.bottom() + 0.01, "成员 {id} 必须裁到视口：{rect:?}");
        }
    }

    /// 未取到图时先画 48 外框占位，名称 12px 两行并带阴影；列表模式 36 外框、图左文右且不画阴影。
    #[test]
    fn item_draws_placeholder_then_name_inside_cell()
    {
        let tile = Rect::new(100.0, 50.0, 68.0, 90.0);
        let text = Color::rgba(0xE8, 0xEF, 0xF0, 0xFF);
        let mut list = DrawList::new();
        super::draw_item(&mut list, r"C:\Users\TIAmo\Desktop\设计稿.png", tile, false, text, true, None);
        let icon = list.commands().iter().find_map(|command| match command {
            DrawCommand::FillRoundRect { rect, .. } => Some(*rect),
            _ => None,
        }).expect("未就绪应有占位");
        assert_eq!((icon.width, icon.height), (48.0, 48.0), "平铺外框 48×48");
        assert!((icon.x - (tile.x + 10.0)).abs() < 0.001, "占位水平居中：{icon:?}");
        let texts: Vec<_> = list.commands().iter().filter_map(|command| match command {
            DrawCommand::Text { rect, text, size, max_lines, .. } => Some((*rect, text.clone(), *size, *max_lines)),
            _ => None,
        }).collect();
        assert_eq!(texts.len(), 2, "阴影 + 正文");
        assert_eq!(texts[0].1, "设计稿.png", "名称取引用路径末段");
        assert_eq!((texts[1].2, texts[1].3), (12.0, 2), "名称 12px、最多两行");
        assert!((texts[1].0.width - 60.0).abs() < 0.001 && texts[1].0.bottom() <= tile.bottom() + 0.01, "名称左右各留 4 内边距、在单元格内：{:?}", texts[1].0);
        assert!(texts[0].0.y > texts[1].0.y, "阴影在正文下方 1 DIP");
        // 列表模式：36 外框贴左，名称在图标右侧，不画阴影。
        let row = Rect::new(0.0, 0.0, 200.0, 46.0);
        let mut list = DrawList::new();
        super::draw_item(&mut list, r"C:\Users\TIAmo\Desktop\设计稿.png", row, true, text, false, None);
        let icon = list.commands().iter().find_map(|command| match command {
            DrawCommand::FillRoundRect { rect, .. } => Some(*rect),
            _ => None,
        }).expect("列表占位");
        assert_eq!((icon.width, icon.height), (36.0, 36.0), "列表外框 36×36");
        assert!((icon.x - 4.0).abs() < 0.001 && (icon.y - 5.0).abs() < 0.001, "列表图标贴左居中：{icon:?}");
        let name = list.commands().iter().find_map(|command| match command {
            DrawCommand::Text { rect, .. } => Some(*rect),
            _ => None,
        }).expect("列表名称");
        assert!((name.x - (icon.right() + 8.0)).abs() < 0.001, "名称在图标右侧 8 DIP：{name:?}");
        assert_eq!(list.commands().iter().filter(|command| matches!(command, DrawCommand::Text { .. })).count(), 1, "列表不画阴影");
    }

    /// 装配插件帧用的内容盒与绘制用的内容盒是同一套几何。
    #[test]
    fn component_content_box_matches_drawn_area()
    {
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
            "components": [{ "instanceId": "c1", "componentId": "plugin.demo", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 200.0, "height": 120.0 }, "stateVersion": 1, "state": {} }]
        })).unwrap();
        let p = ApplicationPreferences::default();
        let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
        let box1 = component_content_box(&scene, &p, "A", g, "c1").expect("应有内容盒");
        assert_eq!(box1, Rect::new(10.0, 34.0, 180.0, 80.0), "内容盒 = 内边距 10 / 标题 28 + 6 / 底部 6");
        assert!(component_content_box(&scene, &p, "B", g, "c1").is_none(), "其它屏不应给出内容盒");
        assert!(component_content_box(&scene, &p, "A", g, "missing").is_none(), "未知实例不应给出内容盒");
    }

    /// 主题冷光：焦点块外圈按 decoration.light 的冷光色与强度画两层光晕，不影响命中。
    #[test]
    fn focus_glow_uses_theme_light()
    {
        let root = std::env::temp_dir().join(format!("desktop-tools-theme-glow-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default()));
        let folder = root.join("主题-冷光");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("manifest.ini"), "[plugin]\nid = plugin.test-glow\nname = 主题-冷光\nversion = 1.0.0\nrole = theme\n").unwrap();
        std::fs::write(folder.join("theme.json"), r##"{ "appearance": {}, "decoration": { "light": { "hoverGlow": "#00f0ff", "intensity": 50 } } }"##).unwrap();
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "unclassifiedItems": [],
            "fences": [{ "id": "f", "title": "资料", "monitorId": "A", "bounds": { "left": 40, "top": 40, "width": 300, "height": 200 }, "members": [], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 200, "zIndex": 1 }]
        })).unwrap();
        let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
        let themed = ApplicationPreferences { theme_plugin_id: Some("plugin.test-glow".into()), plugin_directory: root.to_string_lossy().to_string(), ..Default::default() };
        let list = draw_with_focus_content_and_plugins(&scene, &themed, "A", g, Some("f"), None, None);
        let halos: Vec<_> = list.commands().iter().filter_map(|command| match command {
            DrawCommand::StrokeRoundRect { rect, color, .. } if rect.x < 40. && color.to_unit()[0] < 0.1 && color.to_unit()[1] > 0.8 => Some(*rect),
            _ => None,
        }).collect();
        assert_eq!(halos.len(), 2, "焦点冷光应画两层：{:?}", list.commands());
        assert!(halos[0].width > 300., "冷光应画在块外侧：{:?}", halos[0]);
        // 冷光只影响绘制：命中条目与无主题时一致。
        let plain = ApplicationPreferences::default();
        let themed_hits: Vec<_> = scene_hits(&scene, &themed, "A", g, Some("f"), None).iter().map(|entry| (entry.id.clone(), entry.rect)).collect();
        let plain_hits: Vec<_> = scene_hits(&scene, &plain, "A", g, Some("f"), None).iter().map(|entry| (entry.id.clone(), entry.rect)).collect();
        assert_eq!(plain_hits, themed_hits, "冷光不得改变命中矩形");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// 主题装饰：渐变与标题字重进入绘制，但命中矩形与无装饰时完全一致（issue #18 约束）。
    #[test]
    fn decoration_changes_drawing_but_not_hit_geometry()
    {
        let root = std::env::temp_dir().join(format!("desktop-tools-theme-decor-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default()));
        let folder = root.join("主题-测试");
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("manifest.ini"), "[plugin]\nid = plugin.test-decor\nname = 主题-测试\nversion = 1.0.0\nrole = theme\n").unwrap();
        std::fs::write(folder.join("theme.json"), r##"{ "appearance": {}, "decoration": { "gradient": { "from": "#101820", "to": "#203040", "angle": 90 }, "typography": { "titleWeight": 700 }, "surface": { "border": "#ff8800" }, "bevel": { "style": "bevel", "size": 8 }, "overlay": { "kind": "scanlines", "color": "#00f0ff", "opacity": 5 } } }"##).unwrap();
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "unclassifiedItems": [],
            "fences": [{ "id": "f", "title": "资料", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 300, "height": 200 }, "members": ["a"], "layoutMode": "tile", "scrollTop": 0, "collapsed": false, "lastExpandedHeight": 200, "zIndex": 1 }]
        })).unwrap();
        let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
        let plain = ApplicationPreferences::default();
        let themed = ApplicationPreferences { theme_plugin_id: Some("plugin.test-decor".into()), plugin_directory: root.to_string_lossy().to_string(), ..Default::default() };
        let decorated = draw_snapshot(&scene, &themed, "A", g);
        assert!(decorated.commands().iter().any(|command| matches!(command, DrawCommand::FillPolygonGradient { .. })), "声明切角后渐变表面应走多边形指令");
        assert!(decorated.commands().iter().any(|command| matches!(command, DrawCommand::StrokePolygon { .. })), "切角表面的边框应走多边形描边");
        let overlay = decorated.commands().last().expect("应有叠层指令");
        assert!(matches!(overlay, DrawCommand::FillRoundRect { rect, .. } if rect.width == 800. && rect.height == 1.), "叠层扫描线横贯整个工作面：{overlay:?}");
        let title_weight = decorated.commands().iter().find_map(|command| match command {
            DrawCommand::Text { text, weight, .. } if text == "资料" => Some(*weight),
            _ => None,
        });
        assert_eq!(title_weight, Some(700), "标题字重取装饰声明");
        let plain_list = draw_snapshot(&scene, &plain, "A", g);
        assert!(!plain_list.commands().iter().any(|command| matches!(command, DrawCommand::FillLinearGradient { .. })), "无装饰时不发渐变指令");
        // 命中几何与装饰无关：同一份场景的命中条目矩形完全一致。
        let plain_hits: Vec<_> = scene_hits(&scene, &plain, "A", g, None, None).iter().map(|entry| (entry.id.clone(), entry.rect)).collect();
        let themed_hits: Vec<_> = scene_hits(&scene, &themed, "A", g, None, None).iter().map(|entry| (entry.id.clone(), entry.rect)).collect();
        assert_eq!(plain_hits, themed_hits, "装饰不得改变命中矩形");
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// 输入原型用同一条绘制入口：传入内置内容时会画出时钟文字，不传内容时不画。
    #[test]
    fn focus_draw_includes_builtin_content_only_when_provided()
    {
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
            "components": [{ "instanceId": "c1", "componentId": "official.local-clock", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 220, "height": 120 }, "stateVersion": 1, "state": {} }]
        })).unwrap();
        let p = ApplicationPreferences::default();
        let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
        let directory = std::env::temp_dir().join(format!("desktop-tools-live-content-{}", std::process::id()));
        std::fs::create_dir_all(&directory).unwrap();
        let content = super::super::content::Content::read(&directory, &scene, &p);
        let with = draw_with_focus_content_and_plugins(&scene, &p, "A", g, None, Some(&content), None);
        assert!(with.commands().iter().any(|command| matches!(command, DrawCommand::TabularCaption { .. })), "传入内容时应画时钟文字（等宽数字指令）");
        let without = draw_with_focus_and_plugins(&scene, &p, "A", g, None, None);
        assert!(!without.commands().iter().any(|command| matches!(command, DrawCommand::Caption { .. } | DrawCommand::TabularCaption { .. })), "不传内容时只画外壳");
        std::fs::remove_dir_all(&directory).unwrap();
    }

    /// 收起态收集箱：标题换成最新条目、下面画摘要首行，正文行不画（页面折叠后内容视口隐藏）。
    #[test]
    fn collapsed_collect_box_uses_latest_item_peek_and_hides_rows()
    {
        let dir = std::env::temp_dir().join(format!("desktop-tools-collapsed-peek-{}", std::process::id()));
        let collect = dir.join("collect");
        std::fs::create_dir_all(&collect).unwrap();
        std::fs::write(collect.join("a.md"), "第一条标题\n\n摘要首行\n摘要第二行").unwrap();
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
            "components": [{ "instanceId": "c1", "componentId": "official.collect-box", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 360, "height": 280 }, "stateVersion": 1, "state": {} }],
            "tileAppearances": { "component:c1": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": true, "autoExpand": false } }
        })).unwrap();
        let p = ApplicationPreferences::default();
        let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
        let content = super::super::content::Content::read(&dir, &scene, &p);
        let (title, summary) = content.collect_peek().expect("应读到最新一条");
        let list = draw_with_content(&scene, &p, "A", g, Some(&content), None);
        let texts: Vec<String> = list.commands().iter().filter_map(|command| match command {
            DrawCommand::Text { text, .. } | DrawCommand::Caption { text, .. } => Some(text.clone()),
            _ => None,
        }).collect();
        assert!(texts.iter().any(|text| text == title), "收起态标题应换成最新条目 {title}：{texts:?}");
        assert!(texts.iter().any(|text| text == summary), "收起态应画摘要首行 {summary}：{texts:?}");
        assert!(!texts.iter().any(|text| text.contains("摘要第二行")), "收起态不画正文行：{texts:?}");
        assert!(!texts.iter().any(|text| text.contains("项")), "收起态不画列表状态栏：{texts:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// 插件格子：已渲染帧按内容盒平移进格子，优先于内置内容。
    #[test]
    fn plugin_frame_takes_precedence_over_builtin_content()
    {
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
            "components": [{ "instanceId": "c1", "componentId": "plugin.demo", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 200.0, "height": 120.0 }, "stateVersion": 1, "state": {} }]
        })).unwrap();
        let p = ApplicationPreferences::default();
        let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
        let mut tiles = PluginTiles::new();
        let mut draw = DrawList::new();
        draw.push(DrawCommand::Text { rect: Rect::new(0., 0., 60., 20.), text: "插件内容".into(), size: 13., weight: 400, color: Color::TRANSPARENT, align: TextAlign::Start, max_lines: 1 });
        tiles.insert("c1", crate::render_tree::tile::TileFrame { draw, actions: Vec::new(), stats: crate::render_tree::node::TreeStats::default(), rejection: None });
        let blocks = scene_blocks(&scene, &p, "A", g, None, None, Some(&tiles), None);
        let block = blocks.iter().find(|block| block.id == "c1").expect("应有组件块");
        assert!(block.list.validate().is_ok(), "帧内裁剪栈必须配对");
        let text = block.list.commands().iter().find_map(|command| match command {
            DrawCommand::Text { rect, text, .. } if text == "插件内容" => Some(*rect),
            _ => None,
        }).expect("应平移插件帧内的文本");
        // 内容盒 = 外壳内边距 10、标题轨道 28、上下 6：文本应落在 (10, 34) 起点。
        assert!((text.x - 10.0).abs() < 0.01 && (text.y - 34.0).abs() < 0.01, "帧内容应按内容盒平移：{text:?}");
        assert!(!block.list.commands().iter().any(|command| matches!(command, DrawCommand::Caption { .. })), "有插件帧时不应再画内置内容");
    }

    /// 插件动作区：与绘制同一内容盒平移，超出内容盒的片段不能被点中。
    #[test]
    fn plugin_actions_are_hittable_inside_the_content_box()
    {
        use super::super::input::HitScene;
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
            "components": [{ "instanceId": "c1", "componentId": "plugin.demo", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 200.0, "height": 120.0 }, "stateVersion": 1, "state": {} }]
        })).unwrap();
        let p = ApplicationPreferences::default();
        let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
        let mut tiles = PluginTiles::new();
        let actions = vec![
            crate::render_tree::layout::ActionHit { action: "refresh".into(), rect: crate::render_tree::draw::Rect::new(4.0, 4.0, 40.0, 24.0), path: "$[0]".into() }, // 完全在内容盒内。
            crate::render_tree::layout::ActionHit { action: "overflow".into(), rect: crate::render_tree::draw::Rect::new(170.0, 70.0, 40.0, 30.0), path: "$[1]".into() }, // 右下超出内容盒。
        ];
        tiles.insert("c1", crate::render_tree::tile::TileFrame { draw: DrawList::new(), actions, stats: crate::render_tree::node::TreeStats::default(), rejection: None });
        let hits = scene_hits(&scene, &p, "A", g, None, Some(&tiles));
        let hit_scene = HitScene::new(hits, None);
        // 内容盒 = (10, 34, 180, 80)：动作 (4,4) 落到 (14,38)，中心 (34,50)。
        assert_eq!(hit_scene.hit(34.0, 50.0).unwrap().region.as_str(), "action:refresh");
        // 两个片段相接处不能被内容区抢先：动作区仍优先。
        assert_eq!(hit_scene.hit(185.0, 109.0).unwrap().region.as_str(), "action:overflow", "裁剪后剩余部分仍可点");
        // 超出内容盒的右侧部分只剩内容区（内容盒右边界 190、下边界 114）。
        assert_eq!(hit_scene.hit(196.0, 118.0).unwrap().region.as_str(), "content");
    }

    /// 动作回传：点击动作区后用 `input.events` 重渲染同一实例，插件看到本次动作。
    #[test]
    fn stage_dispatch_rerenders_with_the_clicked_action()
    {
        let directory = std::env::temp_dir().join(format!("desktop-tools-stage-dispatch-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default())); // 本测试独占目录。
        let folder = directory.join("演示");
        std::fs::create_dir_all(folder.join("tile")).unwrap();
        std::fs::write(folder.join("tile/main.js"), "export default function render(input) { const clicked = (input.events || []).map((event) => event.action).join(','); return { type: 'column', gap: 4, children: [{ type: 'text', text: clicked ? ('点了 ' + clicked) : '未点', action: 'refresh', tone: '--fence-text' }] }; }\n").unwrap();
        std::fs::write(folder.join("index.js"), "export default 0;\n").unwrap();
        std::fs::write(folder.join("manifest.ini"), "[plugin]\nid = plugin.demo\nname = 演示\nversion = 1.0.0\n\n[entries]\ntile = tile/main.js\nsettings = index.js\n").unwrap();
        let manifest = std::fs::read_to_string(folder.join("manifest.ini")).unwrap();
        let session = crate::render_tree::PluginSession::open(&folder, "manifest.ini", &manifest).expect("会话应打开");
        let mut stage = PluginStage {
            sessions: vec![session],
            palette: crate::render_tree::TokenPalette::dark(),
            snapshots: std::collections::HashMap::new(),
            frames: std::collections::HashMap::new(),
            slots: std::collections::HashMap::from([("c1".to_string(), StageSlot { plugin_id: "plugin.demo".into(), capabilities: Vec::new(), monitor_id: "A".into(), bounds: crate::render_tree::draw::Rect::new(0.0, 0.0, 180.0, 80.0) })]),
        };
        let frame = stage.dispatch("c1", "refresh").expect("应重渲染出帧");
        let texts: Vec<&str> = frame.draw.commands().iter().filter_map(|command| match command {
            DrawCommand::Text { text, .. } => Some(text.as_str()),
            _ => None,
        }).collect();
        assert!(texts.iter().any(|text| *text == "点了 refresh"), "插件应收到本次动作：{texts:?}");
        assert!(frame.actions.iter().any(|hit| hit.action == "refresh"), "重渲染后仍声明同一动作区");
        // 常驻宿主路径：写回该屏帧后，绘制与命中的下一轮都读新帧。
        stage.frames.insert("A".to_string(), PluginTiles::new());
        assert!(stage.dispatch_persist("c1", "refresh"), "应把重渲染结果写回该屏");
        let stored = stage.frames_for("A").and_then(|tiles| tiles.get("c1")).expect("该屏应存新帧");
        let stored_texts: Vec<&str> = stored.draw.commands().iter().filter_map(|command| match command {
            DrawCommand::Text { text, .. } => Some(text.as_str()),
            _ => None,
        }).collect();
        assert!(stored_texts.iter().any(|text| *text == "点了 refresh"), "写回的帧应是点击后的新帧：{stored_texts:?}");
        assert!(!stage.dispatch_persist("missing", "refresh"), "未知实例不写回");
        std::fs::remove_dir_all(directory).unwrap();
    }

    /// 端到端：真实插件帧 → 原生命中动作区 → input.events 重渲染成新的一帧。
    #[test]
    fn click_on_plugin_action_rerenders_the_instance()
    {
        use super::super::input::HitScene;
        let directory = std::env::temp_dir().join(format!("desktop-tools-action-chain-{}-{}", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_nanos()).unwrap_or_default())); // 本测试独占目录。
        let folder = directory.join("演示");
        std::fs::create_dir_all(folder.join("tile")).unwrap();
        std::fs::write(folder.join("tile/main.js"), "export default function render(input) { const clicked = (input.events || []).map((event) => event.action).join(','); return { type: 'column', gap: 4, children: [{ type: 'text', text: clicked ? ('点了 ' + clicked) : '未点', action: 'refresh', tone: '--fence-text' }] }; }\n").unwrap();
        std::fs::write(folder.join("index.js"), "export default 0;\n").unwrap();
        std::fs::write(folder.join("manifest.ini"), "[plugin]\nid = plugin.demo\nname = 演示\nversion = 1.0.0\n\n[entries]\ntile = tile/main.js\nsettings = index.js\n").unwrap();
        let manifest = std::fs::read_to_string(folder.join("manifest.ini")).unwrap();
        let session = crate::render_tree::PluginSession::open(&folder, "manifest.ini", &manifest).expect("会话应打开");
        let stage = PluginStage {
            sessions: vec![session],
            palette: crate::render_tree::TokenPalette::dark(),
            snapshots: std::collections::HashMap::new(),
            frames: std::collections::HashMap::new(),
            slots: std::collections::HashMap::from([("c1".to_string(), StageSlot { plugin_id: "plugin.demo".into(), capabilities: Vec::new(), monitor_id: "A".into(), bounds: crate::render_tree::draw::Rect::new(10.0, 34.0, 180.0, 80.0) })]),
        };
        let scene: WorkspaceSnapshot = serde_json::from_value(serde_json::json!({
            "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
            "components": [{ "instanceId": "c1", "componentId": "plugin.demo", "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 200.0, "height": 120.0 }, "stateVersion": 1, "state": {} }]
        })).unwrap();
        let p = ApplicationPreferences::default();
        let g = HostGeometry::for_work_area(PixelRect::new(0, 0, 800, 600), DpiScale::new(96));
        let mut tiles = PluginTiles::new();
        tiles.insert("c1", stage.render_with_events("c1", &[]).expect("首帧应渲染成功"));
        let hits = HitScene::new(scene_hits(&scene, &p, "A", g, None, Some(&tiles)), None);
        let action_rect = tiles.get("c1").expect("应有帧").actions.first().cloned().expect("应声明动作区");
        // 内容盒与 slots 使用同一矩形：命中中心后应判定为动作区，而不是内容区。
        let hit = hits.hit(10.0 + action_rect.rect.x + action_rect.rect.width / 2.0, 34.0 + action_rect.rect.y + action_rect.rect.height / 2.0).expect("应命中插件格子");
        assert_eq!((hit.id.as_str(), hit.region.as_str()), ("c1", "action:refresh".to_string()));
        let clicked = stage.dispatch("c1", "refresh").expect("点击后应重渲染成功");
        let texts: Vec<&str> = clicked.draw.commands().iter().filter_map(|command| match command {
            DrawCommand::Text { text, .. } => Some(text.as_str()),
            _ => None,
        }).collect();
        assert!(texts.iter().any(|text| *text == "点了 refresh"), "重渲染后应看到本次动作：{texts:?}");
        std::fs::remove_dir_all(directory).unwrap();
    }

    /// 真实缩略图落定后按外框等比绘制，不再画占位。
    #[test]
    fn item_draws_real_thumbnail_after_it_arrives()
    {
        let path = std::env::temp_dir().join(format!("desktop-tools-item-{}.png", std::process::id()));
        {
            let file = std::fs::File::create(&path).expect("创建样本");
            let mut encoder = png::Encoder::new(file, 96, 40); // 宽图：可暴露方形拉伸。
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            encoder.write_header().expect("写头").write_image_data(&[0, 90, 200, 255].repeat(96 * 40)).expect("写像素");
        }
        let reference = path.to_str().expect("路径可转 UTF-8");
        let thumbs = Thumbs::start(std::collections::HashMap::new()).expect("图像 STA 应可启动");
        let tile = Rect::new(0.0, 0.0, 68.0, 90.0);
        let mut list = DrawList::new();
        super::draw_item(&mut list, reference, tile, false, Color::TRANSPARENT, false, Some(&thumbs));
        assert!(!list.commands().iter().any(|command| matches!(command, DrawCommand::Image { .. })), "首帧先画占位");
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while thumbs.settled() == 0 && std::time::Instant::now() < deadline
        {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let mut list = DrawList::new();
        super::draw_item(&mut list, reference, tile, false, Color::TRANSPARENT, false, Some(&thumbs));
        let image = list.commands().iter().find_map(|command| match command {
            DrawCommand::Image { rect, .. } => Some(*rect),
            _ => None,
        }).expect("落定后应画真实图像");
        assert!((image.width - 48.0).abs() < 0.001 && (image.height - 20.0).abs() < 0.001, "等比 48×20：{image:?}");
        // 外框 (10, 9, 48, 48)：48×20 的图像水平铺满、竖向居中 ⇒ y = 9 + (48-20)/2。
        assert!((image.x - 10.0).abs() < 0.001 && (image.y - 23.0).abs() < 0.001, "居中于 48 外框：{image:?}");
        drop(thumbs);
        std::fs::remove_file(&path).ok();
    }
}

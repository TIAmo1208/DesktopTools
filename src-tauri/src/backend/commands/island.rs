use crate::{contracts::settings::ApplicationPreferences, native_ui::render::NativeIslandRuntime};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, sync::Arc};
use tauri::{AppHandle, Emitter, Manager};

/// 岛实例与注册投影独立返回，复用现有清单与实例契约，不写工作区。
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IslandSnapshot
{
    instances: Vec<crate::contracts::ComponentInstanceSnapshot>, // 按偏好顺序合成的岛实例。
    runtime: crate::contracts::ComponentRuntimeSnapshot,         // 完整清单与岛实例授权信息。
}

/// 同源原生桥与设置窗口共用的只读岛快照。
pub(crate) fn execute_get_island_snapshot(app: &AppHandle) -> Result<IslandSnapshot, String>
{
    let preferences = app.state::<crate::preferences::SettingsState>().preferences()?; // 与拖动及设置保存共用权威偏好。
    let (instances, runtime) = app.state::<crate::backend::features::component_runtime::ComponentRuntimeState>().island_snapshot(&preferences.island_card_order).map_err(|error| error.message)?;
    Ok(IslandSnapshot { instances, runtime })
}

/// 快照读取不发布事件，清单变化沿用组件事件、顺序变化沿用偏好事件触发重读。
#[tauri::command]
pub(crate) fn get_island_snapshot(app: AppHandle) -> Result<IslandSnapshot, String> { execute_get_island_snapshot(&app) }

/// 岛或工作区的 DIP 矩形；调用方保证坐标有限、尺寸非负。
#[derive(Clone, Copy, Debug, PartialEq, Deserialize, Serialize)]
pub struct IslandRect
{
    pub left: f64,
    pub top: f64,
    pub width: f64,
    pub height: f64,
}

/// 卡片与锚点相对提交窗口盒的局部 DIP 区域。
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct IslandCard
{
    pub rect: IslandRect,
    pub radius: f64,
}

/// 胶囊最多并排 3 枚锚点，多出的折成一枚「＋N」圆；锚点区域上限与页面契约一致。
const ISLAND_ANCHOR_REGION_LIMIT: usize = 4;

/// 一次状态切换的完整几何；window_box 为屏幕绝对 DIP 窗口盒，viewport 为固定页面原点视口。
#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct IslandStateRequest
{
    pub state: String,
    pub window_box: IslandRect,
    pub viewport: IslandRect,
    pub cards: Vec<IslandCard>,
    #[serde(default)]
    pub anchors: Vec<IslandCard>, // 只由常态提交的胶囊锚点行；悬停列表与展开卡片不提交几何。
}

impl IslandStateRequest
{
    /// 旧命令仍拒绝越出主屏工作区或舍入后消失的区域，但不以外来矩形覆盖原生布局。
    fn validate_work_area(&self, area: IslandRect, scale: f64) -> Result<(), String>
    {
        let w = self.window_box;
        if w.width > area.width || w.height > area.height || !window_in_viewport(w, area)
        {
            return Err("岛窗口盒超出主屏工作区".into());
        }
        let px = |v: f64| (v * scale).round();
        if px(w.width) < 1.0 || px(w.height) < 1.0 || self.cards.iter().any(|c| px(c.rect.left + c.rect.width) <= px(c.rect.left) || px(c.rect.top + c.rect.height) <= px(c.rect.top))
        {
            return Err("岛区域不足一个物理像素".into());
        }
        if self.state == "expanded" && !window_in_viewport(self.viewport, area)
        {
            return Err("岛固定视口超出工作区".into());
        }
        Ok(())
    }

    /// IPC 不接受非有限数、无界区域、盒外卡片、非圆形锚点、超出视口的窗口或未知状态。
    pub(crate) fn validate(&self) -> Result<(), String>
    {
        if !matches!(self.state.as_str(), "collapsed" | "hover" | "expanded")
        {
            return Err("未知岛状态".into());
        }
        if !valid_rect(self.window_box) || !valid_rect(self.viewport)
        {
            return Err("岛区域无效".into());
        }
        if self.viewport.width > 16_384.0 || self.viewport.height > 16_384.0
        {
            return Err("岛固定视口过大".into());
        }
        if !window_in_viewport(self.window_box, self.viewport)
        {
            return Err("岛窗口盒超出固定视口".into());
        }
        // 卡片区域数量上限与其他两态共用；常态另有「恰好一个胶囊区域」的门禁。
        // 这里校验的是页面坐标：cards 相对页面提交的窗口盒；展开态在原生判定前按工作区原点重基准。
        if self.cards.is_empty() || self.cards.len() > 128
        {
            return Err("岛卡片数量无效".into());
        }
        for card in &self.cards
        {
            if !valid_rect(card.rect) || card.rect.left < 0.0 || card.rect.top < 0.0 || card.rect.left + card.rect.width > self.window_box.width || card.rect.top + card.rect.height > self.window_box.height || !card.radius.is_finite() || card.radius < 0.0 || card.radius > card.rect.width.min(card.rect.height) / 2.0
            {
                return Err("岛卡片区域或圆角无效".into());
            }
        }
        // 常态是恰好一个胶囊区域：原生拖动中心与窗口夹紧按它计算，锚点行另由 anchors 承载。
        if self.state == "collapsed" && self.cards.len() != 1
        {
            return Err("常态必须恰好一个胶囊区域".into());
        }
        // 锚点行只由常态提交：悬停锚点列表与展开卡片由渲染层绘制，不参与原生几何。
        if !self.anchors.is_empty() && self.state != "collapsed"
        {
            return Err("锚点行只由常态提交".into());
        }
        if self.anchors.len() > ISLAND_ANCHOR_REGION_LIMIT
        {
            return Err("岛锚点数量无效".into());
        }
        for anchor in &self.anchors
        {
            // 锚点只作圆形蒙版：宽高相等、圆角等于半边长，且整体落在窗口盒内。
            if !valid_rect(anchor.rect) || anchor.rect.left < 0.0 || anchor.rect.top < 0.0 || anchor.rect.left + anchor.rect.width > self.window_box.width || anchor.rect.top + anchor.rect.height > self.window_box.height || (anchor.rect.width - anchor.rect.height).abs() > 0.5 || !anchor.radius.is_finite() || (anchor.radius - anchor.rect.width.min(anchor.rect.height) / 2.0).abs() > 0.5
            {
                return Err("岛锚点区域或圆形无效".into());
            }
        }
        Ok(())
    }
}

/// 窗口盒必须落在固定视口内（0.5 DIP 容差），页面坐标才不会因落位/夹紧错位。
fn window_in_viewport(window: IslandRect, viewport: IslandRect) -> bool { window.left >= viewport.left - 0.5 && window.top >= viewport.top - 0.5 && window.left + window.width <= viewport.left + viewport.width + 0.5 && window.top + window.height <= viewport.top + viewport.height + 0.5 }

/// 防止浮点到 Win32 整数转换溢出；实际工作区边界在 UI 线程进一步检查。
fn valid_rect(rect: IslandRect) -> bool { [rect.left, rect.top, rect.width, rect.height].iter().all(|value| value.is_finite() && value.abs() <= 1_000_000.0) && rect.width > 0.0 && rect.height > 0.0 }

/// 拖动释放后的客户区命中与沿边偏移。
#[derive(Debug, Default, PartialEq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct IslandDragResult
{
    pub pointer_inside: bool, // 未确认、取消或超时时保守返回 false。
    pub offset: Option<f64>,  // 本次拖动后的沿边居中偏移；取消、超时或未吸附时为 None。
}

/// 将旧命令的载荷按原契约校验，仅将目标态交给拥有 HWND 的原生运行时。
pub(crate) fn execute_set_island_state(app: &AppHandle, request: IslandStateRequest) -> Result<(), String>
{
    let state = request.validate().and_then(|()| {
        let monitor = crate::backend::platform::windows::enumerate_desktop_monitors()?.into_iter().find(|m| m.primary).ok_or_else(|| "岛缺少主显示器".to_string())?;
        let scale = monitor.scale_factor;
        let area = IslandRect { left: f64::from(monitor.work_x) / scale, top: f64::from(monitor.work_y) / scale, width: f64::from(monitor.work_width) / scale, height: f64::from(monitor.work_height) / scale };
        request.validate_work_area(area, scale)?;
        Ok(request.state.as_str())
    });
    runtime(app)?.set_state(state)
}

/// 运行时未启动或已被释放时不创建替代窗口。
fn runtime(app: &AppHandle) -> Result<Arc<NativeIslandRuntime>, String> { app.try_state::<Arc<NativeIslandRuntime>>().map(|state| state.inner().clone()).ok_or_else(|| "岛未开启".into()) }

/// 在浮岛线程使用实际客户区与 Windows 拖动循环。
pub(crate) fn execute_begin_island_drag(app: &AppHandle) -> Result<IslandDragResult, String> { runtime(app)?.begin_drag() }
pub(crate) fn execute_island_cursor_inside(app: &AppHandle) -> Result<bool, String> { runtime(app)?.cursor_inside() }

/// 只改岛卡的收起偏好，从不写工作区布局。
#[tauri::command]
pub(crate) fn save_island_card_collapsed(app: AppHandle, island_card_collapsed: BTreeMap<String, bool>) -> Result<ApplicationPreferences, String>
{
    let saved = app.state::<crate::preferences::SettingsState>().update(|p| {
        p.island_card_collapsed = crate::contracts::settings::normalize_island_card_flags(island_card_collapsed);
        Ok(())
    })?;
    notify_preferences(&app, &saved);
    Ok(saved)
}

/// 设置和原生卡头共用同一顺序；移除岛实例须及时清理它的通道。
#[tauri::command]
pub(crate) fn save_island_card_order(app: AppHandle, island_card_order: Vec<String>) -> Result<ApplicationPreferences, String>
{
    let saved = app.state::<crate::preferences::SettingsState>().update(|p| {
        p.island_card_order = crate::contracts::settings::normalize_island_card_order(island_card_order);
        Ok(())
    })?;
    if let Err(error) = super::component::prune_loopback_for_visibility(&app.state::<crate::backend::features::component_runtime::ComponentRuntimeState>(), &app.state::<crate::backend::features::workspace::WorkspaceState>(), &app.state::<crate::preferences::SettingsState>())
    {
        crate::log_warn!("岛卡顺序：保存后释放 loopback 通道失败，错误码={}", error.code);
    }
    notify_preferences(&app, &saved);
    Ok(saved)
}

/// 提交成功后广播原有偏好事件，不因发布失败回滚已保存的数据。
fn notify_preferences(app: &AppHandle, saved: &ApplicationPreferences)
{
    if let Err(error) = app.emit("preferences-changed", saved)
    {
        crate::log_warn!("浮岛：偏好事件发布失败：{error}");
    }
}

/// 接收状态名和调用方实测的窗口联合盒及卡片区域，不定义视觉尺寸。
#[tauri::command]
pub(crate) async fn set_island_state(app: AppHandle, request: IslandStateRequest) -> Result<(), String> { tauri::async_runtime::spawn_blocking(move || execute_set_island_state(&app, request)).await.map_err(|error| error.to_string())? }

/// 等待原生窗口返回拖动落点。
#[tauri::command]
pub(crate) async fn begin_island_drag(app: AppHandle) -> Result<IslandDragResult, String> { tauri::async_runtime::spawn_blocking(move || execute_begin_island_drag(&app)).await.map_err(|error| error.to_string())? }

/// 与窗口拖动使用同一物理客户区命中规则。
#[tauri::command]
pub(crate) async fn island_cursor_inside(app: AppHandle) -> Result<bool, String> { tauri::async_runtime::spawn_blocking(move || execute_island_cursor_inside(&app)).await.map_err(|error| error.to_string())? }

#[cfg(test)]
#[path = "island.test.rs"]
mod tests;

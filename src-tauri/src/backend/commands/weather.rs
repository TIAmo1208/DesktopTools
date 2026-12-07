use crate::backend::features::weather::{City, Command, Snapshot, Source, SourceStatus, WeatherState};
use tauri::{Emitter, Manager, WebviewWindow};

/// 两种宿主共用活动登记，限定真实天气实例与其呈现显示器。
#[tauri::command]
pub fn subscribe_weather(app: tauri::AppHandle, instance_id: String, monitor_id: String, source: Source, city_id: String) -> Result<u64, String>
{
    if instance_id == "island.official.weather"
    {
        // 浮岛实例不进入工作区：以已启用岛卡和主屏身份作为等价校验，避免为合成实例伪造布局。
        let preferences = app.state::<crate::preferences::SettingsState>().preferences()?;
        if !preferences.island_card_order.iter().any(|id| id == "official.weather")
        {
            return Err("浮岛天气卡片未启用".into());
        }
        let primary = crate::backend::platform::windows::enumerate_desktop_monitors()?.into_iter().find(|monitor| monitor.primary).ok_or("浮岛天气缺少主显示器")?;
        if primary.id != monitor_id
        {
            return Err("浮岛天气显示器无效".into());
        }
    }
    else
    {
        let workspace = app.state::<crate::backend::features::workspace::WorkspaceState>().snapshot().map_err(|error| error.message)?;
        if !workspace.components.iter().any(|value| value.instance_id == instance_id && value.component_id == "official.weather" && value.projection_monitor_id.as_ref().unwrap_or(&value.monitor_id) == &monitor_id)
        {
            return Err("天气实例或显示器无效".into());
        }
    }
    let city = app.state::<WeatherState>().validated_city(source, &city_id)?; // 格子只提交两个标识，城市对象由该来源列表解析。
    Ok(crate::backend::features::weather::activity::subscribe(source, monitor_id, city))
}

/// 旧订阅清理只作用于对应身份。
#[tauri::command]
pub fn unsubscribe_weather(subscription: u64) { crate::backend::features::weather::activity::unsubscribe(subscription); }

/// 敏感天气用例仅开放给设置窗口，不注册到原生桌面通道。
#[tauri::command]
pub async fn weather_settings(window: WebviewWindow, command: Command) -> Result<Snapshot, String>
{
    if window.label() != "main"
    {
        return Err("天气凭据操作仅适用于设置窗口".into());
    }
    let app = window.app_handle().clone(); // 后台任务只持有应用状态句柄。
    let epoch = app.state::<WeatherState>().window_epoch()?; // 排队期间窗口销毁使命令失效。
    let configuration_changed = matches!(&command, Command::Save { .. } | Command::Remove { .. }); // 仅成功提交配置才通知桌面清理旧快照。
    let worker = app.clone(); // 后台任务与事件广播共享同一应用实例。
    let snapshot = tauri::async_runtime::spawn_blocking(move || worker.state::<WeatherState>().execute(command, epoch)).await.map_err(|_| "天气设置任务失败".to_string())??;
    if configuration_changed
    {
        if let Err(error) = app.emit("weather-configuration-changed", ())
        {
            crate::log_warn!("天气配置已保存，但刷新通知失败：{error}");
        }
    }
    Ok(snapshot)
}

/// 读取已配置来源列表；桌面格子菜单与设置页共用同一份权威结果。
#[tauri::command]
pub fn list_weather_sources(app: tauri::AppHandle) -> Result<Vec<SourceStatus>, String>
{
    let state = app.state::<WeatherState>();
    Ok(state.execute(Command::Status, state.window_epoch()?)?.sources)
}

/// 读取某来源已添加的城市列表。
#[tauri::command]
pub fn get_weather_cities(app: tauri::AppHandle, source: Source) -> Result<Vec<City>, String> { app.state::<WeatherState>().cities(source) }

/// 使用已保存天气凭据搜索某来源的城市，不持久化 GeoAPI 结果。
#[tauri::command]
pub async fn search_weather_cities(app: tauri::AppHandle, source: Source, query: String) -> Result<Vec<City>, String> { tauri::async_runtime::spawn_blocking(move || app.state::<WeatherState>().search_saved(source, query)).await.map_err(|_| "城市搜索失败".to_string())? }

/// 按来源验证候选城市：搜索命中不能证明可用的来源用已保存凭据请求一次当前天气，仍不写入城市列表。
#[tauri::command]
pub async fn validate_weather_city(app: tauri::AppHandle, source: Source, city: City) -> Result<City, String>
{
    let target = city.clone(); // 验证结果原样返回给调用方。
    tauri::async_runtime::spawn_blocking(move || app.state::<WeatherState>().validate_for_source(source, &target)).await.map_err(|_| "城市验证失败".to_string())??;
    Ok(city)
}

/// 把候选城市加入某来源的城市列表；桌面与设置页的“添加城市”共用该入口，信任边界由 Rust 校验。
#[tauri::command]
pub fn add_weather_city(app: tauri::AppHandle, source: Source, city: City) -> Result<Vec<City>, String> { crate::backend::commands::add_weather_city(&app, source, &city) }

/// 按标识从某来源的城市列表移除一项并返回更新后的完整列表；正在使用该城市的格子保留自己的绑定。
#[tauri::command]
pub fn remove_weather_city(app: tauri::AppHandle, source: Source, city_id: String) -> Result<Vec<City>, String> { crate::backend::commands::remove_weather_city(&app, source, &city_id) }

/// 获取格子绑定的来源与城市标识对应的最新预报；城市对象由 Rust 从该来源列表解析。
#[tauri::command]
pub async fn get_weather_forecast(app: tauri::AppHandle, source: Source, city_id: String) -> Result<serde_json::Value, String> { tauri::async_runtime::spawn_blocking(move || app.state::<WeatherState>().forecast_for_city(source, &city_id)).await.map_err(|_| "天气请求失败".to_string())? }

/// 创建绑定来源与城市的天气格子；来源菜单与 Explorer 菜单共用同一创建入口。
#[tauri::command]
pub fn create_weather_tile(app: tauri::AppHandle, source: Source, city_id: String, monitor_id: Option<String>) -> Result<String, String>
{
    let runtime = crate::backend::commands::host_runtime(&app)?; // 未指定显示器时使用主显示器（原生路径下报可读错误）。
    let monitor = match monitor_id
    {
        Some(monitor_id) => monitor_id,
        None => crate::backend::commands::primary_monitor_id(&runtime)?,
    };
    crate::backend::commands::execute_create_weather_tile(&app, Some((source, city_id)), monitor)
}

/// 提交城市前确认目标仍是天气格、且当前来源仍是登记来源：弹层期间被移除或改源的格子不能被旧弹层改回。
fn native_weather_target_is_current(snapshot: &crate::contracts::WorkspaceSnapshot, instance_id: &str, source: Source) -> bool
{
    snapshot.components.iter().any(|component| component.instance_id == instance_id && component.component_id == "official.weather" && component.state["weatherSource"].as_str() == Some(source.key()))
}

/// 将弹层结果提交到登记时的天气格，窗口平台不依赖命令层。
pub(crate) fn commit_native_weather_city(app: &tauri::AppHandle, instance_id: &str, source: Source, city: City)
{
    // 先核验再写城市列表：弹层期间格子可能被移除或改成别的来源，旧弹层不得把它改回去。
    let workspace = app.state::<crate::backend::features::workspace::WorkspaceState>();
    let Ok(snapshot) = workspace.snapshot()
    else
    {
        return;
    };
    if !native_weather_target_is_current(&snapshot, instance_id, source)
    {
        crate::log_warn!("弹层：添加城市的目标格子已移除或来源已变，丢弃结果");
        return;
    }
    if let Err(error) = crate::backend::commands::add_weather_city(app, source, &city)
    {
        crate::log_warn!("弹层：添加城市失败：{error}");
        return;
    }
    let Some(component) = snapshot.components.iter().find(|component| component.instance_id == instance_id)
    else
    {
        return;
    };
    let state_version = component.state_version;
    let mut state = component.state.clone();
    let Some(object) = state.as_object_mut()
    else
    {
        return;
    };
    object.insert("weatherSource".to_string(), serde_json::json!(source.key()));
    object.insert("weatherCityId".to_string(), serde_json::json!(city.id));
    let command = crate::contracts::WorkspaceCommand::UpdateComponentState { instance_id: instance_id.to_owned(), state_version, state };
    match workspace.apply_on_monitor(None, command)
    {
        Ok(next) =>
        {
            let _ = crate::backend::commands::workspace::publish_workspace_snapshot(app, &next);
        }
        Err(error) => crate::log_warn!("弹层：写回天气城市失败：{}", error.message),
    }
}

#[cfg(test)]
mod native_weather_tests {
    use super::*;
    /// 提交前核验：目标必须仍是 official.weather，且当前 weatherSource 等于登记来源。
    #[test]
    fn native_weather_target_must_still_be_the_weather_tile_with_the_same_source()
    {
        let scene = |component_id: &str, source: &str| -> crate::contracts::WorkspaceSnapshot {
            serde_json::from_value(serde_json::json!({
                "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [],
                "components": [{ "instanceId": "w1", "componentId": component_id, "monitorId": "A", "bounds": { "left": 0, "top": 0, "width": 360, "height": 280 }, "stateVersion": 1, "state": { "weatherSource": source } }],
            })).expect("天气场景应可反序列化")
        };
        let source = Source::Qweather;
        assert!(native_weather_target_is_current(&scene("official.weather", "qweather"), "w1", source), "目标与来源都没变：可写");
        assert!(!native_weather_target_is_current(&scene("official.weather", "foreca"), "w1", source), "用户改成别的来源：丢弃旧弹层结果");
        assert!(!native_weather_target_is_current(&scene("official.local-clock", "qweather"), "w1", source), "格子已不是天气格：丢弃");
        let empty: crate::contracts::WorkspaceSnapshot = serde_json::from_value(serde_json::json!({ "schemaVersion": 1, "revision": 1, "fences": [], "unclassifiedItems": [], "components": [] })).unwrap();
        assert!(!native_weather_target_is_current(&empty, "w1", source), "格子已移除：丢弃");
    }
}

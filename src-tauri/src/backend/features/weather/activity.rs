use super::{City, Source, WeatherState};
use std::collections::BTreeMap;
use std::sync::{Condvar, LazyLock, Mutex};
use tauri::{AppHandle, Emitter, Listener, Manager};

/// 一个参与调度的天气位置：旧页面宿主显式登记，原生宿主按权威状态推导。
#[derive(Clone)]
struct Consumer
{
    monitor: String, // 所属原生宿主。
    source: Source,  // 格子自己选择的天气来源。
    city: City,      // 仅保存当前活动实例的位置。
}

/// 所有位置共享一个等待线程；无活动目标时不保留周期唤醒。
#[derive(Default)]
struct Schedule
{
    wake_revision:u64, // 锁外读偏好和活动绑定时发生了变化，必须重算才能等待。
    next_id: u64,                       // 独立订阅身份。
    consumers: BTreeMap<u64, Consumer>, // 多屏消费者共享同一来源同一位置的请求。
    deadlines: BTreeMap<String, i64>,   // 毫秒时间，最大值表示等待配置或活动事件。
}

static SCHEDULE: LazyLock<(Mutex<Schedule>, Condvar)> = LazyLock::new(|| (Mutex::new(Schedule::default()), Condvar::new())); // 复用宿主时间源的条件等待模式。

/// 活动调度按来源与城市识别一次请求，同名城市跨来源互不共享。
fn plan_key(source: Source, city_id: &str) -> String { format!("{}:{}", source.key(), city_id) }

/// 命令层校验真实组件后登记活动位置。
pub(crate) fn subscribe(source: Source, monitor: String, city: City) -> u64
{
    let mut state = SCHEDULE.0.lock().unwrap_or_else(|error| error.into_inner());
    state.next_id += 1;
    let id = state.next_id; // 清理旧身份不会影响新订阅。
    state.consumers.insert(id, Consumer { monitor, source, city });
    SCHEDULE.1.notify_one();
    id
}

/// 解除一个活动实例并释放没有消费者的来源位置计划。
pub(crate) fn unsubscribe(id: u64)
{
    let mut state = SCHEDULE.0.lock().unwrap_or_else(|error| error.into_inner());
    state.consumers.remove(&id);
    let keys = state.consumers.values().map(|value| plan_key(value.source, &value.city.id)).collect::<Vec<_>>();
    state.deadlines.retain(|key, _| keys.contains(key));
    SCHEDULE.1.notify_one();
}

/// 宿主销毁或重载时清理失去页面清理回调的订阅。
#[cfg(test)]
pub(crate) fn clear_monitor(monitor: &str)
{
    let mut state = SCHEDULE.0.lock().unwrap_or_else(|error| error.into_inner());
    state.consumers.retain(|_, value| value.monitor != monitor);
    let keys = state.consumers.values().map(|value| plan_key(value.source, &value.city.id)).collect::<Vec<_>>();
    state.deadlines.retain(|key, _| keys.contains(key));
    SCHEDULE.1.notify_one();
}

/// 配置或宿主状态变化唤醒共享线程，不增加轮询。
fn wake(reset: bool)
{
    let mut state = SCHEDULE.0.lock().unwrap_or_else(|error| error.into_inner());
    state.wake_revision=state.wake_revision.wrapping_add(1);
    if reset
    {
        state.deadlines.clear();
    }
    SCHEDULE.1.notify_one();
}

/// 桌面天气开关关闭时，只要浮岛开关打开且卡片顺序含官方天气卡，活动实例仍需按需刷新。
fn weather_active(preferences: &crate::contracts::settings::ApplicationPreferences) -> bool
{
    preferences.weather_enabled || (preferences.island_enabled && preferences.island_card_order.iter().any(|id| id == "official.weather"))
}

/// 当前应参与调度的绑定：来源、城市标识与呈现显示器；未显示、折叠与未绑定实例不列入。
fn expanded_bindings(snapshot: &crate::contracts::WorkspaceSnapshot, preferences: &crate::contracts::settings::ApplicationPreferences, island_monitor: impl FnOnce() -> String) -> Vec<(Source, String, String)>
{
    // 功能开关关闭时格子不绘制（component_view），折叠围栏成员与折叠格子也不占内容区。
    let hidden = snapshot.fences.iter().filter(|fence| fence.collapsed).flat_map(|fence| fence.members.iter().cloned()).collect::<std::collections::HashSet<_>>();
    let mut bindings = preferences.weather_enabled.then(|| snapshot.components.iter().filter(|component| component.component_id == "official.weather" && !hidden.contains(&component.instance_id) && !snapshot.tile_appearances.get(&component.instance_id).is_some_and(|appearance| appearance.collapsed)).filter_map(|component| {
        let source = serde_json::from_value::<Source>(component.state.get("weatherSource")?.clone()).ok()?; // 未选择来源时不请求。
        let city_id = component.state.get("weatherCityId")?.as_str()?.to_string(); // 未选择城市时不请求。
        Some((source, city_id, component.projection_monitor_id.clone().unwrap_or_else(|| component.monitor_id.clone())))
    }).collect::<Vec<_>>()).unwrap_or_default();
    // 浮岛关闭时卡片不绘制；浮岛卡按主屏判定暂停，与桌面格子互不覆盖。
    if preferences.island_enabled && preferences.island_card_order.iter().any(|id| id == "official.weather") && !preferences.island_weather_source.is_empty() && !preferences.island_weather_city_id.is_empty()
        && let Ok(source) = serde_json::from_value::<Source>(serde_json::Value::String(preferences.island_weather_source.clone()))
    {
        bindings.push((source, preferences.island_weather_city_id.clone(), island_monitor()));
    }
    bindings
}

/// 原生呈现没有页面挂载/卸载回调：活动目标由权威布局与浮岛偏好推导，城市仍按来源列表校验。
fn active_targets(snapshot: &crate::contracts::WorkspaceSnapshot, preferences: &crate::contracts::settings::ApplicationPreferences, weather: &WeatherState, island_monitor: impl FnOnce() -> String) -> Vec<Consumer>
{
    expanded_bindings(snapshot, preferences, island_monitor).into_iter().filter_map(|(source, city_id, monitor)| Some(Consumer { monitor, source, city: weather.validated_city(source, &city_id).ok()? })).collect()
}

/// 浮岛天气卡的主屏身份；枚举失败时退回空串（锁屏与暂停仍按全局判定）。
fn island_monitor() -> String { crate::backend::platform::windows::enumerate_desktop_monitors().ok().and_then(|monitors| monitors.into_iter().find(|monitor| monitor.primary).map(|monitor| monitor.id)).unwrap_or_default() }

/// 网络开始前和返回后都重新判断活动条件：功能仍开启、绑定仍展开，且显示器未暂停。
fn active(read_preferences: &crate::preferences::PreferencesReader, app: &AppHandle, source: Source, city: &str) -> bool
{
    let Some(preferences) = read_preferences().ok().filter(|value| weather_active(value))
    else
    {
        return false;
    };
    // 原生宿主没有卸载回调，网络期间按权威状态复核；旧页面宿主仍走显式登记。
    let bound = app.try_state::<crate::backend::features::workspace::WorkspaceState>().and_then(|workspace| workspace.snapshot().ok()).is_some_and(|snapshot| expanded_bindings(&snapshot, &preferences, String::new).iter().any(|(value, value_city, monitor)| *value == source && value_city == city && !crate::backend::platform::windows::refresh_policy::is_paused(monitor)));
    bound || SCHEDULE.0.lock().unwrap_or_else(|error| error.into_inner()).consumers.values().any(|value| value.source == source && value.city.id == city && !crate::backend::platform::windows::refresh_policy::is_paused(&value.monitor))
}

impl Schedule {
    /// 活动目标按来源+城市去重；无缓存/截止标记的首次目标立即执行。
    fn next_target(&mut self,targets:&[Consumer],now:i64,visible:impl Fn(&str)->bool)->Option<(i64,String,Consumer)> {
        let mut planned=BTreeMap::new();
        for c in targets.iter().chain(self.consumers.values()).filter(|c|visible(&c.monitor)) {planned.entry(plan_key(c.source,&c.city.id)).or_insert_with(||c.clone());}
        self.deadlines.retain(|key,_|planned.contains_key(key));
        planned.into_iter().map(|(key,c)|(self.deadlines.get(&key).copied().unwrap_or(now),key,c)).min_by(|a,b|(a.0,&a.1).cmp(&(b.0,&b.1)))
    }
}

/// 真实 provider 或离线样本走同一个返回边界：晚到结果丢弃，失败只返回错误，不补天气值。
fn fetch_active(target:&Consumer, fetch:impl FnOnce()->Result<serde_json::Value,String>, active:impl FnOnce()->bool)->Option<serde_json::Value> {
    let result=fetch();if !active(){return None;}
    Some(result.unwrap_or_else(|error|{
        crate::log_warn!("天气调度：读取失败，来源={}，城市={}，原因={error}",target.source.key(),target.city.id);
        serde_json::json!({"city":target.city,"moduleErrors":{"current":error,"hourly":error,"daily":error}})
    }))
}

/// 启动一个按截止时间等待的天气更新线程。
pub(crate) fn start(app: AppHandle, read_preferences: crate::preferences::PreferencesReader)
{
    for name in ["weather-configuration-changed", "preferences-changed", "desktop-refresh-policy-changed"]
    {
        app.listen(name, move |_| wake(name == "weather-configuration-changed"));
    }
    // 布局事务会改变活动天气格子集合（新建、移除、折叠、换显示器）：只唤醒重算，不增加轮询。
    app.listen(crate::contracts::WORKSPACE_SNAPSHOT_CHANGED_EVENT, |_| wake(false));
    std::thread::spawn(move || {
        loop
        {
            let revision=SCHEDULE.0.lock().unwrap_or_else(|e|e.into_inner()).wake_revision;
            let preferences = read_preferences().ok(); // 本轮权威偏好；读取失败按未启用处理。
            let enabled = preferences.as_ref().is_some_and(weather_active);
            // 原生呈现没有页面挂载/卸载回调：每轮先按权威状态推导活动目标，再进入等待。
            let targets = match (preferences.as_ref(), app.try_state::<crate::backend::features::workspace::WorkspaceState>())
            {
                (Some(preferences), Some(workspace)) if enabled => workspace.snapshot().ok().map(|snapshot| active_targets(&snapshot, preferences, &app.state::<WeatherState>(), island_monitor)).unwrap_or_default(),
                _ => Vec::new(),
            };
            let mut schedule = SCHEDULE.0.lock().unwrap_or_else(|error| error.into_inner());
            if schedule.wake_revision!=revision {continue;} // 锁外读取期间换城，不能睡在旧目标的截止时间上。
            let now = chrono::Utc::now().timestamp_millis(); // 每轮只为最近的活动来源位置设置一次等待。
            let next=schedule.next_target(&targets,now,|monitor|enabled && !crate::backend::platform::windows::refresh_policy::is_paused(monitor));
            let Some((deadline, key, target)) = next
            else
            {
                drop(SCHEDULE.1.wait(schedule).unwrap_or_else(|error| error.into_inner()));
                continue;
            };
            if deadline > now
            {
                drop(SCHEDULE.1.wait_timeout(schedule, std::time::Duration::from_millis((deadline - now) as u64)).unwrap_or_else(|error| error.into_inner()));
                continue;
            }
            schedule.deadlines.insert(key.clone(), i64::MAX);
            drop(schedule);
            let state = app.state::<WeatherState>();
            let is_active=||active(&read_preferences,&app,target.source,&target.city.id);
            let Some(value)=fetch_active(&target,||state.refresh(target.source,target.city.clone(),is_active),is_active) else {
                SCHEDULE.0.lock().unwrap_or_else(|error|error.into_inner()).deadlines.remove(&key);continue;
            };
            let next = state.next_refresh(target.source, &target.city, &value).unwrap_or_else(|_| Some(chrono::Utc::now().timestamp_millis() + 60_000));
            let mut schedule = SCHEDULE.0.lock().unwrap_or_else(|error| error.into_inner());
            // 配置事件清空的计划不能被旧任务覆盖；新一轮会重新读取当前配置。
            if schedule.deadlines.get(&key) != Some(&i64::MAX)
            {
                continue;
            }
            schedule.deadlines.insert(key, next.unwrap_or(i64::MAX));
            drop(schedule);
            let mut payload = value; // 事件载荷在预报结果上补充来源标识。
            if let Some(object) = payload.as_object_mut()
            {
                object.insert("source".to_string(), serde_json::json!(target.source.key())); // 同名城市跨来源各自更新，前端按来源与城市一起过滤。
            }
            let island_target=read_preferences().ok().is_some_and(|p|p.island_enabled && p.island_card_order.iter().any(|id|id=="official.weather") && p.island_weather_source==target.source.key() && p.island_weather_city_id==target.city.id);
            crate::native_ui::render::weather_forecast(&payload,island_target); // 同一可信结果传给两个原生呈现位。
            if let Err(error) = app.emit("weather-forecast-changed", payload)
            {
                crate::log_warn!("天气调度：更新通知失败，原因={error}");
            }
        }
    });
}

#[cfg(test)]
mod tests
{
    use super::*;

    /// 同名城市样例；来源模块的详情链接规则不参与登记。
    fn city(id: &str) -> City { City { id: id.into(), name: id.into(), adm1: String::new(), adm2: String::new(), country: String::new(), lat: "0".into(), lon: "0".into(), tz: "UTC".into(), fx_link: String::new() } }

    /// 桌面天气开关关闭时，只有浮岛开关打开且卡片顺序含官方天气卡，才仍驱动活动调度。
    #[test]
    fn island_weather_card_keeps_activity_only_when_the_island_is_enabled()
    {
        let mut preferences = crate::contracts::settings::ApplicationPreferences::default();
        assert!(!weather_active(&preferences));
        preferences.island_card_order = vec!["official.weather".into()];
        assert!(!weather_active(&preferences), "岛关闭时卡片不绘制，不得算作活动");
        preferences.island_enabled = true;
        assert!(weather_active(&preferences));
        preferences.island_card_order.clear();
        assert!(!weather_active(&preferences), "岛开启但卡片移除后没有活动实例");
        preferences.weather_enabled = true;
        assert!(weather_active(&preferences));
        preferences.island_enabled = false;
        assert!(weather_active(&preferences), "桌面开关不受岛开关影响");
    }

    /// 两个呈现位只调一次离线供给；A在途切B不发布A，B失败无预报值，已有截止时间不重复调用。
    #[test]
    fn two_surfaces_share_one_fetch_and_reject_a_late_city() {
        use std::cell::Cell;
        let targets=|id:&str| ["desktop","island"].map(|m|Consumer{source:Source::Foreca,city:city(id),monitor:m.into()});
        let mut schedule=Schedule::default();let bindings=Cell::new("A");let calls=Cell::new(0);
        let dir=std::env::temp_dir().join(format!("weather-empty-plan-{}",crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        std::fs::create_dir(&dir).unwrap();let state=WeatherState::for_test(&dir,"weather-empty-plan");
        assert!(state.read_cached_forecast(&city("A"),None).unwrap().is_none());assert!(state.read_cached_forecast(&city("B"),None).unwrap().is_none());
        let (at,key,a)=schedule.next_target(&targets("A"),100,|_|true).unwrap();assert_eq!(at,100);
        schedule.deadlines.insert(key,i64::MAX);
        let response=fetch_active(&a,||{calls.set(calls.get()+1);bindings.set("B");Ok(serde_json::json!({"current":{"temperature":{"value":11}}}))},||bindings.get()==a.city.id);
        assert!(response.is_none());assert_eq!(calls.get(),1);
        let (at,key,b)=schedule.next_target(&targets("B"),101,|_|true).unwrap();assert_eq!(at,101);
        assert!(!schedule.deadlines.contains_key(&plan_key(Source::Foreca,"A")));
        let response=fetch_active(&b,||{calls.set(calls.get()+1);Err("fixture:offline".into())},||bindings.get()==b.city.id).unwrap();
        assert_eq!(calls.get(),2);assert_eq!(response["city"]["id"],"B");assert_eq!(response["moduleErrors"]["current"],"fixture:offline");assert!(response.get("current").is_none() && response.get("hourly").is_none() && response.get("daily").is_none());
        schedule.deadlines.insert(key,200);assert_eq!(schedule.next_target(&targets("B"),102,|_|true).unwrap().0,200);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// 构造带一个天气格子的最小工作区；两层折叠分别控制围栏与格子自身。
    fn snapshot_with_weather(fence_collapsed: bool, tile_collapsed: bool) -> crate::contracts::WorkspaceSnapshot
    {
        serde_json::from_value(serde_json::json!({
            "schemaVersion": 1,
            "revision": 0,
            "unclassifiedItems": [],
            "fences": [{ "id": "fence", "title": "测试", "monitorId": "DISPLAY2", "bounds": { "left": 0, "top": 0, "width": 400, "height": 300 }, "members": ["weather-1"], "layoutMode": "tile", "scrollTop": 0, "collapsed": fence_collapsed, "lastExpandedHeight": 300, "zIndex": 1 }],
            "components": [{ "instanceId": "weather-1", "componentId": "official.weather", "monitorId": "DISPLAY2", "bounds": { "left": 0, "top": 0, "width": 300, "height": 200 }, "stateVersion": 1, "state": { "weatherSource": "foreca", "weatherCityId": "activity-target" } }],
            "tileAppearances": { "weather-1": { "title": null, "titleMode": "fixed", "buttonMode": "hover", "collapsed": tile_collapsed, "autoExpand": false } }
        }))
        .expect("测试工作区必须可解码")
    }

    /// 原生呈现没有页面登记：活动目标必须由权威布局与浮岛偏好推导，隐藏、折叠、关闭与失效实例不请求。
    #[test]
    fn active_targets_follow_authoritative_state()
    {
        let directory = std::env::temp_dir().join(format!("desktop-tools-weather-activity-{}", std::process::id())); // 独立目录，不读写用户数据。
        std::fs::create_dir_all(&directory).unwrap();
        let weather = WeatherState::for_test(&directory, "weather-activity-test"); // 独立记录名，不读写用户凭据。
        weather.save_city(Source::Foreca, city("activity-target")).unwrap();
        let base = crate::contracts::settings::ApplicationPreferences { weather_enabled: true, island_enabled: true, island_card_order: vec!["official.weather".into()], island_weather_source: "foreca".into(), island_weather_city_id: "activity-target".into(), ..Default::default() };
        let target = |preferences: &crate::contracts::settings::ApplicationPreferences| active_targets(&snapshot_with_weather(false, false), preferences, &weather, || "DISPLAY1".into());
        let expanded = target(&base);
        assert_eq!(expanded.len(), 2, "已展开的格子与浮岛卡各算一个目标");
        assert!(expanded.iter().any(|target| target.monitor == "DISPLAY2"), "格子按自己的显示器登记");
        assert!(expanded.iter().any(|target| target.monitor == "DISPLAY1" && target.city.id == "activity-target"), "浮岛卡按主屏登记");
        let island_only = target(&crate::contracts::settings::ApplicationPreferences { weather_enabled: false, ..base.clone() });
        assert_eq!(island_only.len(), 1, "桌面开关关闭时只剩浮岛卡");
        assert_eq!(island_only[0].monitor, "DISPLAY1", "浮岛卡按主屏判定暂停");
        let tile_only = target(&crate::contracts::settings::ApplicationPreferences { island_enabled: false, ..base.clone() });
        assert_eq!(tile_only.len(), 1, "浮岛关闭时卡片不绘制，只剩桌面格子");
        assert_eq!(tile_only[0].monitor, "DISPLAY2");
        assert!(target(&crate::contracts::settings::ApplicationPreferences { weather_enabled: false, island_enabled: false, ..base.clone() }).is_empty(), "两处都关闭时没有活动目标");
        assert_eq!(active_targets(&snapshot_with_weather(true, false), &base, &weather, || "DISPLAY1".into()).len(), 1, "折叠围栏只保留浮岛卡");
        assert_eq!(active_targets(&snapshot_with_weather(false, true), &base, &weather, || "DISPLAY1".into()).len(), 1, "折叠格子只保留浮岛卡");
        let mut unbound = snapshot_with_weather(false, false);
        unbound.components[0].state = serde_json::json!({});
        assert_eq!(active_targets(&unbound, &base, &weather, || "DISPLAY1".into()).len(), 1, "未选择来源或城市时不请求格子");
        let foreign = crate::contracts::settings::ApplicationPreferences { island_weather_city_id: "not-in-list".into(), ..base.clone() };
        assert_eq!(target(&foreign).len(), 1, "城市不在列表时不请求浮岛卡");
        let removed_card = crate::contracts::settings::ApplicationPreferences { weather_enabled: false, island_card_order: Vec::new(), ..base.clone() };
        assert!(target(&removed_card).is_empty(), "卡片移除后没有活动目标");
        let _ = std::fs::remove_dir_all(&directory);
    }

    /// 活动计划是进程级共享状态，两个用例合并执行以免互相清理同一份计划。
    #[test]
    fn subscriptions_clean_up_per_monitor_and_source()
    {
        let first = subscribe(Source::Qweather, "DISPLAY1".into(), city("activity-test-a"));
        let second = subscribe(Source::Qweather, "DISPLAY2".into(), city("activity-test-b"));
        assert_eq!(SCHEDULE.0.lock().unwrap().consumers.len(), 2);
        unsubscribe(first);
        assert_eq!(SCHEDULE.0.lock().unwrap().consumers.len(), 1);
        clear_monitor("DISPLAY2");
        assert!(SCHEDULE.0.lock().unwrap().consumers.is_empty());
        unsubscribe(second);

        let qweather = subscribe(Source::Qweather, "DISPLAY3".into(), city("activity-test-shared"));
        let foreca = subscribe(Source::Foreca, "DISPLAY3".into(), city("activity-test-shared")); // 同名城市跨来源各自登记。
        SCHEDULE.0.lock().unwrap().deadlines.insert(plan_key(Source::Foreca, "activity-test-shared"), i64::MAX);
        unsubscribe(qweather);
        assert!(SCHEDULE.0.lock().unwrap().deadlines.contains_key(&plan_key(Source::Foreca, "activity-test-shared"))); // 解除一家来源不影响另一家的同名城市计划。
        clear_monitor("DISPLAY3");
        assert!(!SCHEDULE.0.lock().unwrap().deadlines.contains_key(&plan_key(Source::Foreca, "activity-test-shared"))); // 显示器清理释放其全部计划。
        unsubscribe(foreca);
    }
}

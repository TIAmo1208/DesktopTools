use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Condvar, LazyLock, Mutex};
use std::thread;
use std::time::Duration;

use chrono::{NaiveDate, Utc};
use serde_json::json;
use tauri::{AppHandle, Emitter, Manager};

use crate::contracts::{COMPONENT_HOST_EVENT, ComponentCapability, ComponentCapabilityDeclaration, ComponentCapabilityResult, ComponentHostEvent, ComponentInstanceSnapshot, ComponentLoadStatus, ComponentManifest, ComponentRegistrationFailure, ComponentRegistrationSnapshot, ComponentRole, ComponentRuntimeError, ComponentRuntimeSnapshot, ComponentTileType, ThemeAppearance, ThemeBoot, ThemeFont, ThemeNotification, TileSize, WorkspaceRect};

pub(crate) mod loopback;

/// 官方插件前端注册表当前支持的入口。
const LOCAL_CLOCK_ENTRY: &str = "official:local-clock";
const MUSIC_ENTRY: &str = "official:music-control";
const PLUGIN_SLOT_ENTRY: &str = "plugin:slot"; // 插件共享的精确入口，不接受任意 URL。

/// 内置官方插件清单来源。
const LOCAL_CLOCK_MANIFEST: &str = include_str!("../../../../components/official.local-clock.json");
const MUSIC_MANIFEST: &str = include_str!("../../../../components/official.music-control.json");
const COLLECT_MANIFEST: &str = include_str!("../../../../components/official.collect-box.json");
const WEATHER_MANIFEST: &str = include_str!("../../../../components/official.weather.json");

static TIME_CONSUMERS: LazyLock<(Mutex<HashMap<u64, String>>, Condvar)> = LazyLock::new(|| (Mutex::new(HashMap::new()), Condvar::new())); // 独立订阅身份映射到原生宿主。
static NEXT_TIME_SUBSCRIPTION: AtomicU64 = AtomicU64::new(1); // 重载后的身份不复用。

/// 持有官方与用户插件清单、活动实例注册结果和能力边界。
pub struct ComponentRuntimeState
{
    /// 启动时解析的插件来源与资产目录。安装和卸载成功后按这个目录重扫。
    plugin_directory: std::path::PathBuf,
    /// 已通过校验的清单、能力声明和隔离失败。重扫时整表替换，不碰实例。
    catalog: Mutex<ComponentCatalog>,
    /// 统一工作区的实例注册结果。
    instances: Mutex<Vec<ComponentRegistrationSnapshot>>,
    /// 注册表或实例集合变化时递增的修订号。
    revision: AtomicU64,
    /// 下一个宿主事件序号。
    next_event_sequence: AtomicU64,
    /// 独立 Windowed WebView2 transport 可读取的最近宿主事件。
    latest_host_event: Mutex<Option<ComponentHostEvent>>,
    /// 插件 loopback 通道注册表。
    loopback: loopback::LoopbackRegistry,
}

/// 一份可整体替换的清单表。官方清单和插件清单放在一起。
struct ComponentCatalog
{
    manifests: HashMap<String, ComponentManifest>,     // 已通过校验的清单。
    declarations: Vec<ComponentCapabilityDeclaration>, // 按身份排序的创建与移除能力。
    failures: Vec<ComponentRegistrationFailure>,       // 单个清单失败，不挡住其余。
    // 仅保留当前选中字体的字节；包括失败结果。重扫清单时与整表一起失效。
    font_cache: Option<(String, Option<std::sync::Arc<[u8]>>)>,
}

/// 提供官方插件注册、实例同步、能力调用和宿主事件。
impl ComponentRuntimeState
{
    /// 加载官方与插件目录清单，单个失败只形成隔离错误。
    pub fn new(plugin_directory: &std::path::Path) -> Self
    {
        let mut sources = vec![("official.local-clock".to_string(), LOCAL_CLOCK_MANIFEST.to_string()), ("official.music-control".to_string(), MUSIC_MANIFEST.to_string()), ("official.collect-box".to_string(), COLLECT_MANIFEST.to_string()), ("official.weather".to_string(), WEATHER_MANIFEST.to_string())]; // 官方先插入，重复身份不会覆盖。
        let mut failures = Vec::new(); // 目录和单个文件错误不阻塞其余清单。
        if cfg!(debug_assertions)
        {
            sources.push(("official.debug-test".to_string(), include_str!("../../../../components/official.debug-test.json").to_string()));
        }
        let plugins = load_plugin_folders(plugin_directory, &mut failures); // 只认一层子目录里的 manifest.ini，根上的旧 json 不读。
        Self::from_manifest_sources(&sources, failures, plugins, plugin_directory)
    }

    /// 协议资产读取与清单扫描使用同一个目录，偏好变更下次启动生效。
    pub fn plugin_directory(&self) -> &std::path::Path { &self.plugin_directory }

    /// 重新读取插件根。只替换清单和失败项，不改工作区，也不清已登记的实例。
    pub fn reload_plugins(&self)
    {
        let fresh = Self::new(&self.plugin_directory); // 官方清单照原样重建，插件文件夹重新扫描。
        *self.catalog.lock().unwrap_or_else(|error| error.into_inner()) = fresh.catalog.into_inner().unwrap_or_else(|error| error.into_inner());
        self.revision.fetch_add(1, Ordering::Relaxed);
    }

    fn catalog(&self) -> std::sync::MutexGuard<'_, ComponentCatalog> { self.catalog.lock().unwrap_or_else(|error| error.into_inner()) }

    /// 绘制线程按偏好取已注册的主题字族。Arc 身份即这一版资产的代次，同名重装不会复用旧字形。
    pub(crate) fn active_font(&self, p: &crate::contracts::settings::ApplicationPreferences) -> Option<std::sync::Arc<[u8]>>
    {
        let mut catalog = self.catalog();
        let path = p.theme_plugin_id.as_ref().filter(|id| !p.disabled_plugins.contains(id)).and_then(|id| catalog.manifests.get(id)).and_then(|m| m.theme_fonts.iter().find(|f| f.family == p.font_family)).map(|f| f.file.clone());
        let Some(path) = path
        else
        {
            catalog.font_cache = None;
            return None;
        };
        if let Some((cached, bytes)) = &catalog.font_cache
            && *cached == path
        {
            return bytes.clone();
        }
        let bytes = match read_font_bytes(&self.plugin_directory, &path)
        {
            Ok(bytes) => Some(std::sync::Arc::<[u8]>::from(bytes)),
            Err(error) =>
            {
                crate::log_warn!("主题字体：无法读取 {path}，回退界面字体：{error}");
                None
            }
        };
        catalog.font_cache = Some((path, bytes.clone()));
        bytes
    }

    /// 实例的清单类型级下限（只读）：清单未声明 `[tiles]` 或所选类型没写最小尺寸时返回 `None`，
    /// 由调用方沿用公共底线。创建校验与手势期夹缩放必须走同一条解释，所以只读当前清单。
    pub(crate) fn manifest_minimum_size(&self, component_id: &str, state: &serde_json::Value) -> Option<TileSize> { minimum_of(self.catalog().manifests.get(component_id), state) }

    /// 返回成功注册清单对应的默认插件实例。
    pub fn default_instances(&self) -> Vec<ComponentInstanceSnapshot>
    {
        let catalog = self.catalog(); // 默认实例只看当前清单里有没有官方插件。
        if !catalog.manifests.contains_key("official.local-clock")
        {
            return Vec::new();
        }
        let mut instances = vec![ComponentInstanceSnapshot { instance_id: "official.local-clock.default".to_string(), component_id: "official.local-clock".to_string(), monitor_id: String::new(), projection_monitor_id: None, projection_bounds: None, bounds: WorkspaceRect { left: 0.0, top: 0.0, width: 220.0, height: 116.0 }, state_version: 1, state: json!({"format": "24-hour"}) }]; // 保持既有时钟实例身份和持久状态。
        if catalog.manifests.contains_key("official.music-control")
        {
            instances.push(ComponentInstanceSnapshot { instance_id: "official.music-control.default".to_string(), component_id: "official.music-control".to_string(), monitor_id: String::new(), projection_monitor_id: None, projection_bounds: None, bounds: WorkspaceRect { left: 0.0, top: 140.0, width: 220.0, height: 150.0 }, state_version: 1, state: json!({}) });
        }
        if catalog.manifests.contains_key("official.collect-box")
        {
            instances.push(ComponentInstanceSnapshot { instance_id: "official.collect-box.default".to_string(), component_id: "official.collect-box".to_string(), monitor_id: String::new(), projection_monitor_id: None, projection_bounds: None, bounds: WorkspaceRect { left: 0.0, top: 300.0, width: 360.0, height: 280.0 }, state_version: 1, state: json!({}) });
        }
        if catalog.manifests.contains_key("official.debug-test")
        {
            instances.push(ComponentInstanceSnapshot { instance_id: "official.debug-test.default".to_string(), component_id: "official.debug-test".to_string(), monitor_id: String::new(), projection_monitor_id: None, projection_bounds: None, bounds: WorkspaceRect { left: 0.0, top: 16.0, width: 420.0, height: 270.0 }, state_version: 1, state: json!({}) });
        }
        instances
    }

    /// 返回全部已注册清单声明的创建与移除能力，供工作区命令校验可操作范围。
    pub fn capability_declarations(&self) -> Vec<ComponentCapabilityDeclaration> { self.catalog().declarations.clone() }

    /// 按卡片顺序产出已注册且允许上岛的合成实例；岛不持有桌面布局，不计入 max_tiles，不调用 enforce_plugin_tile_limit。
    /// 岛注册沿用 registration_snapshot 逐实例校验，不写工作区注册集合；能力调用只使用临时合并视图。
    pub(crate) fn island_instances(&self, card_order: &[String]) -> Vec<ComponentInstanceSnapshot>
    {
        let catalog = self.catalog(); // 仅依据已通过注册校验的清单。
        let mut seen = HashSet::new(); // 重复卡片只保留首次出现位置。
        card_order.iter().filter(|id| seen.insert(id.as_str()) && catalog.manifests.get(id.as_str()).is_some_and(|manifest| manifest.island)).map(|id| island_instance(id.as_str())).collect::<Vec<_>>()
    }

    /// 岛当前可见的合成实例：岛开关打开、卡片在 `islandCardOrder` 里且对应插件未停用。
    ///
    /// 能力授权与通道保留都按这份视图计算；岛关闭、卡片移除或插件停用后实例立即消失，
    /// 不再等下一次组件快照读取。
    pub(crate) fn visible_island_instances(&self, preferences: &crate::contracts::settings::ApplicationPreferences) -> Vec<ComponentInstanceSnapshot>
    {
        if !preferences.island_enabled
        {
            return Vec::new();
        }
        let catalog = self.catalog(); // 只依据已通过注册校验的清单。
        let mut seen = HashSet::new(); // 重复卡片只保留首次出现位置。
        preferences.island_card_order.iter().filter(|id| seen.insert(id.as_str())).filter(|id| !preferences.disabled_plugins.iter().any(|disabled| disabled.eq_ignore_ascii_case(id))).filter(|id| catalog.manifests.get(id.as_str()).is_some_and(|manifest| manifest.island)).map(|id| island_instance(id)).collect()
    }

    /// 按需生成岛注册投影，不修改工作区注册集合或其修订号。
    pub(crate) fn island_snapshot(&self, card_order: &[String]) -> Result<(Vec<ComponentInstanceSnapshot>, ComponentRuntimeSnapshot), ComponentRuntimeError>
    {
        let instances = self.island_instances(card_order); // 岛独立合成，不持有布局。
        let registrations = instances.iter().map(|instance| self.registration_snapshot(instance)).collect(); // 与工作区相同的逐实例授权。
        let catalog = self.catalog();
        let mut manifests = catalog.manifests.values().cloned().collect::<Vec<_>>(); // 设置页也需要未上岛但允许上岛的清单。
        manifests.sort_by(|a, b| a.id.cmp(&b.id));
        Ok((instances, ComponentRuntimeSnapshot { revision: self.revision.load(Ordering::Relaxed), manifests, instances: registrations, failures: catalog.failures.clone() }))
    }

    /// 校验并注册统一工作区的全部插件实例；岛投影不进入该集合。
    pub fn snapshot(&self, instances: &[ComponentInstanceSnapshot]) -> Result<ComponentRuntimeSnapshot, ComponentRuntimeError>
    {
        let registrations = instances.iter().filter(|instance| cfg!(debug_assertions) || instance.component_id != "official.debug-test").map(|instance| self.registration_snapshot(instance)).collect::<Vec<_>>(); // 当前布局中每个实例互相隔离的注册结果。
        let mut current = self.instances.lock().map_err(|_| ComponentRuntimeError::state_unavailable())?; // 等待发布的实例注册集合。
        if *current != registrations
        {
            *current = registrations;
            self.revision.fetch_add(1, Ordering::Relaxed);
        }
        let catalog = self.catalog(); // 发布当前清单，不在这里改工作区。
        let mut manifests = catalog.manifests.values().cloned().collect::<Vec<_>>(); // 稳定排序后发布的清单集合。
        manifests.sort_by(|first, second| first.id.cmp(&second.id));
        let failures = catalog.failures.clone();
        drop(catalog);
        Ok(ComponentRuntimeSnapshot { revision: self.revision.load(Ordering::Relaxed), manifests, instances: current.clone(), failures })
    }

    /// 校验实例声明后执行一个已授权宿主能力。
    pub fn invoke_capability(&self, instances: &[ComponentInstanceSnapshot], instance_id: &str, capability: ComponentCapability) -> Result<ComponentCapabilityResult, ComponentRuntimeError>
    {
        self.authorize_capability_on(instances, instance_id, capability)?; // 纯校验，不为能力读取改写工作区注册集合。
        let payload = match capability
        {
            ComponentCapability::ReadHostTime => json!({
                "unixMillis": Utc::now().timestamp_millis()
            }),
            ComponentCapability::ReadCurrentMedia => crate::backend::platform::windows::music::snapshot().map_err(|message| ComponentRuntimeError { code: "media-read-failed".to_string(), message })?,
            ComponentCapability::ProbeServiceStatus => crate::backend::infrastructure::tools::probe::probe(&json!({ "service": "astrbot" })),
            ComponentCapability::LoopbackChannel => json!({}),          // 通道数据只从三条通道命令交付，能力调用本身没有载荷。
            ComponentCapability::PluginCredential => json!({}),         // 凭据只写不读，能力调用不返回任何明文。
            ComponentCapability::PublishIslandMessage => json!({}),     // 投递结果经事件与消息投影交付。
            ComponentCapability::OpenUri => json!({}),                  // 打开结果只报告成功或结构化错误。
            ComponentCapability::PluginCredentialExchange => json!({}), // 兑换由专用命令完成，秘密不进入能力返回值。
        }; // 当前授权能力的最小结构化结果。
        Ok(ComponentCapabilityResult { instance_id: instance_id.to_string(), capability, payload })
    }

    /// 纯能力校验：在调用方给出的合并视图里找到实例并确认已就绪、已声明能力；不写注册表。
    ///
    /// 工作区实例与浮岛合成实例共用这一条判断，避免岛实例被工作区注册集合覆盖。
    pub fn authorize_capability_on(&self, instances: &[ComponentInstanceSnapshot], instance_id: &str, capability: ComponentCapability) -> Result<ComponentRegistrationSnapshot, ComponentRuntimeError>
    {
        let instance = instances.iter().find(|instance| instance.instance_id == instance_id).ok_or_else(|| ComponentRuntimeError::invalid_instance("插件实例不存在"))?;
        let registration = self.registration_snapshot(instance);
        if registration.status != ComponentLoadStatus::Ready || !registration.authorized_capabilities.contains(&capability)
        {
            return Err(ComponentRuntimeError::capability_denied(capability));
        }
        Ok(registration)
    }

    /// 返回插件 loopback 通道注册表。
    pub(crate) fn loopback(&self) -> &loopback::LoopbackRegistry { &self.loopback }

    /// 生成一条宿主事件并记为最近事件，由命令层负责外发。
    pub(crate) fn publish_host_event(&self, kind: &str) -> ComponentHostEvent
    {
        let event = ComponentHostEvent { sequence: self.next_event_sequence.fetch_add(1, Ordering::Relaxed), kind: kind.to_string(), unix_millis: crate::backend::infrastructure::tools::time::host_unix_millis() };
        if let Ok(mut latest) = self.latest_host_event.lock()
        {
            *latest = Some(event.clone()); // 独立 Windowed transport 轮询也能看到这条事件。
        }
        event
    }

    /// 返回最近一次已发布的插件宿主事件。
    pub fn current_host_event(&self) -> Result<Option<ComponentHostEvent>, ComponentRuntimeError> { Ok(Some(ComponentHostEvent { sequence: self.next_event_sequence.fetch_add(1, Ordering::Relaxed), kind: "time-tick".to_string(), unix_millis: crate::backend::infrastructure::tools::time::host_unix_millis() })) }

    /// 登记已经通过命令层实例与能力校验的时间消费者。
    pub(crate) fn subscribe_time(monitor: String) -> u64
    {
        let id = NEXT_TIME_SUBSCRIPTION.fetch_add(1, Ordering::Relaxed); // 本次订阅身份。
        TIME_CONSUMERS.0.lock().unwrap_or_else(|error| error.into_inner()).insert(id, monitor);
        TIME_CONSUMERS.1.notify_one();
        id
    }

    /// 只解除对应身份，迟到的清理不影响新实例。
    pub(crate) fn unsubscribe_time(id: u64)
    {
        TIME_CONSUMERS.0.lock().unwrap_or_else(|error| error.into_inner()).remove(&id);
        TIME_CONSUMERS.1.notify_one();
    }

    /// 页面重载与宿主销毁清理该屏全部时间消费者。
    #[cfg(test)]
    pub(crate) fn clear_time_monitor(monitor: &str)
    {
        TIME_CONSUMERS.0.lock().unwrap_or_else(|error| error.into_inner()).retain(|_, value| value != monitor);
        TIME_CONSUMERS.1.notify_one();
    }

    /// 原生桥只向仍有活动消费者的宿主交付时间事件。
    #[cfg(test)]
    pub(crate) fn has_time_consumers(monitor: &str) -> bool { TIME_CONSUMERS.0.lock().unwrap_or_else(|error| error.into_inner()).values().any(|value| value == monitor) }

    /// 启动官方插件共享的低频宿主时间事件。
    pub fn start_host_events(app: AppHandle, read_preferences: crate::preferences::PreferencesReader)
    {
        crate::log_info!("插件：宿主事件发布器已启动，间隔=1秒");
        thread::spawn(move || {
            loop
            {
                let mut consumers = TIME_CONSUMERS.0.lock().unwrap_or_else(|error| error.into_inner()); // 空闲时阻塞，不按秒检查。
                while !consumers.values().any(|monitor| !crate::backend::platform::windows::refresh_policy::is_paused(monitor))
                {
                    consumers = TIME_CONSUMERS.1.wait(consumers).unwrap_or_else(|error| error.into_inner());
                }
                let (consumers, elapsed) = TIME_CONSUMERS.1.wait_timeout(consumers, Duration::from_secs(1)).unwrap_or_else(|error| error.into_inner()); // 订阅变化打断周期并重新判定。
                if !elapsed.timed_out() || !consumers.values().any(|monitor| !crate::backend::platform::windows::refresh_policy::is_paused(monitor))
                {
                    continue;
                }
                drop(consumers);
                let Some(state) = app.try_state::<ComponentRuntimeState>()
                else
                {
                    break;
                };
                if !read_preferences().is_ok_and(|preferences| preferences.clock_enabled)
                {
                    continue;
                }
                let event = ComponentHostEvent { sequence: state.next_event_sequence.fetch_add(1, Ordering::Relaxed), kind: "time-tick".to_string(), unix_millis: crate::backend::infrastructure::tools::time::host_unix_millis() }; // 已注册时间能力插件共享的宿主事件。
                let Ok(mut latest_event) = state.latest_host_event.lock()
                else
                {
                    crate::log_error!("插件：宿主事件状态不可用，事件发布器停止");
                    break;
                }; // 供独立 Windowed transport 轮询的最近事件。
                *latest_event = Some(event.clone());
                drop(latest_event);
                if app.emit(COMPONENT_HOST_EVENT, event).is_err()
                {
                    break;
                }
            }
        });
    }

    /// 从一组独立清单来源建立容错官方注册表。
    fn from_manifest_sources(sources: &[(String, String)], mut failures: Vec<ComponentRegistrationFailure>, plugins: Vec<ComponentManifest>, plugin_directory: &std::path::Path) -> Self
    {
        let mut manifests = HashMap::new(); // 已通过校验的插件清单。
        for (fallback_id, source) in sources
        {
            let manifest = serde_json::from_str::<ComponentManifest>(source).map_err(|error| ComponentRuntimeError::invalid_manifest(format!("插件清单 JSON 无效: {error}"))).and_then(|manifest| {
                validate_manifest(&manifest)?;
                Ok(manifest)
            });
            match manifest
            {
                Ok(manifest) if manifests.contains_key(&manifest.id) => failures.push(ComponentRegistrationFailure { component_id: manifest.id, message: "插件清单身份重复".to_string() }),
                Ok(manifest) =>
                {
                    crate::log_info!("插件：清单已注册，身份={}，入口={}，能力={}", manifest.id, manifest.entry, manifest.required_capabilities.len());
                    manifests.insert(manifest.id.clone(), manifest);
                }
                Err(error) =>
                {
                    crate::log_error!("插件：清单加载失败，身份={}，错误={}", fallback_id, error.message);
                    failures.push(ComponentRegistrationFailure { component_id: (*fallback_id).to_string(), message: error.message });
                }
            }
        }
        for manifest in plugins
        {
            if manifests.contains_key(&manifest.id)
            {
                failures.push(ComponentRegistrationFailure { component_id: manifest.id, message: "插件清单身份重复".to_string() });
            }
            else
            {
                crate::log_info!("插件：清单已注册，身份={}，脚本={}", manifest.id, manifest.script);
                manifests.insert(manifest.id.clone(), manifest);
            }
        }
        failures.sort_by(|first, second| first.component_id.cmp(&second.component_id));
        for failure in &failures
        {
            crate::log_warn!("插件：清单注册失败，身份={}，原因={}", failure.component_id, failure.message); // 失败只留日志与消息，不占桌面。
        }
        let declarations = capability_declarations(&manifests); // 跟清单一起替换的能力声明。
        Self { plugin_directory: plugin_directory.to_path_buf(), catalog: Mutex::new(ComponentCatalog { manifests, declarations, failures, font_cache: None }), instances: Mutex::new(Vec::new()), revision: AtomicU64::new(1), next_event_sequence: AtomicU64::new(1), latest_host_event: Mutex::new(None), loopback: loopback::LoopbackRegistry::new() }
    }

    /// 将一个持久实例转换为成功或失败的隔离注册结果。
    fn registration_snapshot(&self, instance: &ComponentInstanceSnapshot) -> ComponentRegistrationSnapshot
    {
        let Some(manifest) = self.catalog().manifests.get(&instance.component_id).cloned()
        else
        {
            return failed_registration(instance, "插件清单不存在");
        };
        if instance.state_version != manifest.persistence_version
        {
            return failed_registration(instance, "插件持久状态版本不兼容");
        }
        ComponentRegistrationSnapshot { instance_id: instance.instance_id.clone(), component_id: instance.component_id.clone(), entry: Some(manifest.entry.clone()), authorized_capabilities: manifest.required_capabilities.clone(), status: ComponentLoadStatus::Ready, error: None }
    }
}

/// 提取已注册清单声明的创建与移除能力，并按插件身份稳定排序。
fn capability_declarations(manifests: &HashMap<String, ComponentManifest>) -> Vec<ComponentCapabilityDeclaration>
{
    let mut declarations = manifests.values().map(|manifest| ComponentCapabilityDeclaration { component_id: manifest.id.clone(), creatable: manifest.creatable, removable: manifest.removable, max_tiles: manifest.max_tiles, tile_types: manifest.tile_types.clone() }).collect::<Vec<_>>(); // 每个成功注册清单对应一项能力声明。
    declarations.sort_by(|first, second| first.component_id.cmp(&second.component_id));
    declarations
}

/// 按插件标识找到插件根下的第一层文件夹。主题没有入口脚本，不能从 script 推导目录。
pub(crate) fn find_plugin_folder(directory: &std::path::Path, plugin_id: &str) -> Result<Option<std::path::PathBuf>, String>
{
    let mut failures = Vec::new(); // 查找单个插件时不把别人的错误变成这次的失败。
    Ok(load_plugin_packages(directory, &mut failures).into_iter().find(|package| package.manifest.id == plugin_id).map(|package| package.folder))
}

/// 一个通过校验的插件包：插件根下的第一层文件夹与它的清单。
struct PluginPackage
{
    folder: std::path::PathBuf,  // 插件根下的实际文件夹，卸载与定位清单都以它为准。
    manifest: ComponentManifest, // 该文件夹通过校验的清单。
}

/// 读取插件根下一层子目录中的 manifest.ini，只保留清单。
fn load_plugin_folders(directory: &std::path::Path, failures: &mut Vec<ComponentRegistrationFailure>) -> Vec<ComponentManifest> { load_plugin_packages(directory, failures).into_iter().map(|package| package.manifest).collect() }

/// 读取插件根下一层子目录中的 manifest.ini。根上的文件直接忽略。
fn load_plugin_packages(directory: &std::path::Path, failures: &mut Vec<ComponentRegistrationFailure>) -> Vec<PluginPackage>
{
    use std::{fs, io::Read, os::windows::fs::MetadataExt};
    let mut folders = Vec::new(); // 按文件夹名稳定排序后再注册。
    match fs::read_dir(directory)
    {
        Ok(entries) =>
        {
            for entry in entries
            {
                match entry
                {
                    Ok(entry) => folders.push(entry.path()),
                    Err(error) => failures.push(ComponentRegistrationFailure { component_id: "plugin.directory".to_string(), message: format!("读取插件目录项失败: {error}") }),
                }
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Vec::new(),
        Err(error) =>
        {
            failures.push(ComponentRegistrationFailure { component_id: "plugin.directory".to_string(), message: format!("读取插件目录失败: {error}") });
            return Vec::new();
        }
    }
    folders.sort();
    let mut plugins = Vec::new(); // 通过校验的插件包。
    for folder in folders
    {
        let folder_name = folder.file_name().and_then(|name| name.to_str()).unwrap_or("").to_string(); // 失败记录用的文件夹名。
        if folder_name.starts_with('.')
        {
            continue; // 安装临时目录与隐藏目录不参与注册。
        }
        let metadata = match fs::symlink_metadata(&folder)
        {
            Ok(metadata) => metadata,
            Err(error) =>
            {
                failures.push(ComponentRegistrationFailure { component_id: folder_name, message: format!("读取插件文件夹失败: {error}") });
                continue;
            }
        };
        if !metadata.is_dir() || metadata.file_attributes() & 0x400 != 0
        {
            continue;
        }
        let manifest_path = folder.join("manifest.ini"); // 每个插件文件夹只认这一个文件。
        if !manifest_path.is_file()
        {
            continue;
        }
        let source = (|| -> std::io::Result<String> {
            let metadata = fs::symlink_metadata(&manifest_path)?; // 不跟随清单链接。
            if !metadata.is_file() || metadata.file_attributes() & 0x400 != 0
            {
                return Err(std::io::Error::other("插件清单不支持链接、重解析点或目录"));
            }
            let mut bytes = Vec::new(); // 最多读取 64 KiB 加一个溢出哨兵字节。
            fs::File::open(&manifest_path)?.take(65537).read_to_end(&mut bytes)?;
            if bytes.len() > 65536
            {
                return Err(std::io::Error::other("插件清单超过 64 KiB"));
            }
            String::from_utf8(bytes).map_err(std::io::Error::other)
        })();
        let manifest = source.map_err(|error| error.to_string()).and_then(|text| plugin_manifest_from_ini(&folder_name, &folder, &text));
        match manifest
        {
            Ok(manifest) => plugins.push(PluginPackage { folder, manifest }),
            Err(error) => failures.push(ComponentRegistrationFailure { component_id: folder_name, message: error }),
        }
    }
    plugins
}

/// 把 manifest.ini 的 [plugin] 节变成运行时清单。ini 的 entry 是脚本相对路径，不是前端分派键。
fn plugin_manifest_from_ini(folder_name: &str, folder: &std::path::Path, text: &str) -> Result<ComponentManifest, String>
{
    let values = parse_plugin_ini(text)?; // [plugin] 节，以及 entry 缺省时 [entries] 的 settings。
    let mut tile_types = parse_plugin_tiles(text)?; // 只读取 [tiles] 节，缺省为空。
    apply_plugin_tile_sizes(&mut tile_types, text); // [tiles.size] 的可选尺寸声明，非法值退回公共尺寸。
    let name = required_ini(&values, "name")?;
    let author_prefix = values.get("author").map(|value| value.trim()).unwrap_or(""); // 与安装落盘使用同一份作者前缀。
    if folder_name != name && folder_name != plugin_folder_name(author_prefix, &name)
    {
        return Err("插件文件夹名与名称不一致".to_string());
    }
    validate_plugin_folder_name(&name)?;
    let version = required_ini(&values, "version")?;
    parse_plugin_version(&version).ok_or_else(|| "插件版本无效".to_string())?;
    let id = required_ini(&values, "id")?;
    if !id.starts_with("plugin.") || id.len() == "plugin.".len() || id.len() > 128 || !id.chars().all(|character| character.is_ascii_lowercase() || character.is_ascii_digit() || matches!(character, '.' | '-'))
    {
        return Err("插件标识无效".to_string());
    }
    let role = match values.get("role").map(String::as_str).unwrap_or("tile")
    {
        "tile" => ComponentRole::Tile,
        "theme" => ComponentRole::Theme,
        _ => return Err("插件角色无效".to_string()),
    }; // 未声明角色继续按格子处理。
    // 主题可以只有数据（没有入口脚本）；其它插件仍必须有 entry（或 [entries] 的 settings）。
    let entry = values.get("entry").map(|value| value.trim().to_string()).filter(|value| !value.is_empty()).unwrap_or_default();
    if entry.is_empty()
    {
        if role != ComponentRole::Theme
        {
            return Err("插件清单缺少 entry；没有 entry 时必须在 [entries] 声明 settings（页面路径加载的 DOM 入口）".to_string());
        }
    }
    else
    {
        confirm_plugin_entry(folder, &entry)?;
    }
    let (stylesheet, stylesheet_cache_key, theme_appearance, theme_fonts, theme_notification, theme_boot, theme_ui_tokens, theme_ui) = if role == ComponentRole::Theme
    {
        // 样式表可缺省：主题数据化后只靠 theme.json 也能成主题。
        let stylesheet = values.get("stylesheet").map(|value| value.trim().to_string()).filter(|value| !value.is_empty());
        let (stylesheet, cache_key) = match stylesheet
        {
            Some(stylesheet) =>
            {
                confirm_plugin_asset(folder, &stylesheet, "css", false)?;
                let cache_key = stylesheet_cache_key(&version, &folder.join(&stylesheet)); // 仅读元数据，不为缓存失效读取整份 CSS。
                (format!("{folder_name}/{stylesheet}"), cache_key)
            }
            None => (String::new(), String::new()),
        };
        let (appearance, fonts, notification, boot, ui_tokens, ui) = read_theme_data(folder, folder_name)?;
        (stylesheet, cache_key, Some(appearance), fonts, notification, boot, ui_tokens, ui)
    }
    else
    {
        (String::new(), String::new(), None, Vec::new(), None, None, None, None)
    };
    let app_version = parse_plugin_version(env!("CARGO_PKG_VERSION")).ok_or_else(|| "程序版本无效".to_string())?; // 与 package_info 使用同一份 Cargo 版本。
    if let Some(minimum) = optional_version(&values, "minAppVersion")?
    {
        if app_version < minimum
        {
            return Err(format!("插件要求的程序版本过高，需要 {}，当前 {}", values["minAppVersion"], env!("CARGO_PKG_VERSION")));
        }
    }
    if let Some(maximum) = optional_version(&values, "maxAppVersion")?
    {
        if app_version > maximum
        {
            return Err(format!("插件不支持当前程序版本，最高 {}，当前 {}", values["maxAppVersion"], env!("CARGO_PKG_VERSION")));
        }
    }
    let script = if entry.is_empty() { String::new() } else { format!("{folder_name}/{}", entry.replace('\\', "/")) }; // 插件根相对路径，用正斜杠交给前端；纯数据主题没有脚本。
    let max_tiles = plugin_max_tiles(&id, values.get("maxTiles").map(String::as_str)); // 缺省和 0 都不限。
    let creatable = plugin_flag(&id, "creatable", values.get("creatable").map(String::as_str), false); // 缺省不能添加到桌面。
    let removable = plugin_flag(&id, "removable", values.get("removable").map(String::as_str), true); // 缺省允许用户移除格子。
    let island = if role == ComponentRole::Theme && values.contains_key("island")
    {
        crate::log_warn!("插件：主题忽略 island 声明，身份={id}");
        false
    }
    else
    {
        plugin_flag(&id, "island", values.get("island").map(String::as_str), false)
    }; // 主题不上岛，普通插件缺省关闭。
    let repository = plugin_repository(&id, values.get("repository").map(String::as_str)); // 非法地址视同未声明。
    let description = plugin_description(values.get("description").map(String::as_str)); // ini 按行切，换行写成 \n。
    let author = values.get("author").map(|value| value.trim().to_string()).unwrap_or_default(); // 缺省没有作者。
    let updated_at = plugin_updated_at(values.get("updatedAt").map(String::as_str))?; // 可选版本日期；缺失不展示。
    let required_capabilities = plugin_capabilities(values.get("required_capabilities").map(String::as_str))?; // 缺省不声明任何能力。
    // 主题与格子共用入口脚本通道；只有入口文件真的不存在时才清空，免得现有无脚本主题收到一份假的加载失败。
    let script = if role == ComponentRole::Theme && !folder.join(&entry).is_file() { String::new() } else { script };
    // 主题默认没有格子；带入口脚本时按清单声明放行，供主题自带的格子使用（同一插件里既能换肤又能添格子）。
    let creatable = creatable && (role == ComponentRole::Tile || !script.is_empty());
    let max_tiles = if role == ComponentRole::Theme && !creatable { 0 } else { max_tiles }; // 不能创建的主题忽略格子上限。
    let icon_path = plugin_icon_path(folder, folder_name, &id, values.get("icon").map(String::as_str)); // 图标失败只清空该字段。
    let manifest = ComponentManifest { id, name, version, entry: PLUGIN_SLOT_ENTRY.to_string(), script, role, stylesheet, stylesheet_cache_key, icon_path, theme_appearance, theme_ui_tokens, theme_ui, theme_notification, theme_boot, theme_fonts, required_capabilities, creatable, removable, island, persistence_version: 1, max_tiles, tile_types, repository, description, author, updated_at };
    validate_manifest(&manifest).map_err(|error| error.message)?;
    Ok(manifest)
}

/// 组合已校验清单版本与稳定文件元数据；元数据不可用时仍返回非空版本。
fn stylesheet_cache_key(version: &str, path: &std::path::Path) -> String
{
    let Ok(metadata) = std::fs::metadata(path)
    else
    {
        return version.to_string();
    };
    let modified = metadata.modified().ok().and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok()).map(|elapsed| elapsed.as_nanos()).unwrap_or(0);
    format!("{version}-{}-{modified}", metadata.len())
}

/// 插件图标大小上限：64 KiB，超出只让图标失效。
const PLUGIN_ICON_LIMIT: u64 = 64 * 1024;

/// 解析可选的插件图标声明，返回相对插件根的路径（`<文件夹>/<图标>.svg`）。
///
/// 只接受单文件名 `<名称>.svg`（字母、数字、下划线、连字符），解析到插件目录内的同目录文件；
/// 路径穿越、链接、非 SVG、缺失、超大或内容不是 `<svg` 根时只让图标失效并记 WARN，不影响插件加载。
/// 快照下发相对路径而不是绝对路径：前端沿用既有 `/plugins/<相对路径>` 资产通道，宿主路径不进入页面。
fn plugin_icon_path(folder: &std::path::Path, folder_name: &str, plugin_id: &str, raw: Option<&str>) -> String
{
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty())
    else
    {
        return String::new();
    };
    let stem = raw.strip_suffix(".svg").unwrap_or_default();
    if stem.is_empty() || stem.len() > 64 || !stem.chars().all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-'))
    {
        crate::log_warn!("插件：图标声明无效，已忽略，插件={plugin_id}，声明={raw}");
        return String::new();
    }
    if confirm_plugin_asset(folder, raw, "svg", false).is_err()
    {
        crate::log_warn!("插件：图标文件不存在或不是受控路径，已忽略，插件={plugin_id}");
        return String::new();
    }
    let path = folder.join(raw);
    let Ok(metadata) = std::fs::metadata(&path)
    else
    {
        crate::log_warn!("插件：图标文件读取失败，已忽略，插件={plugin_id}");
        return String::new();
    };
    if !metadata.is_file() || metadata.len() > PLUGIN_ICON_LIMIT
    {
        crate::log_warn!("插件：图标不是普通文件或超过 64 KiB，已忽略，插件={plugin_id}");
        return String::new();
    }
    let Ok(bytes) = std::fs::read(&path)
    else
    {
        crate::log_warn!("插件：图标文件读取失败，已忽略，插件={plugin_id}");
        return String::new();
    };
    if bytes.len() as u64 > PLUGIN_ICON_LIMIT || !svg_document_prefix(&bytes)
    {
        crate::log_warn!("插件：图标内容不是合法 SVG，已忽略，插件={plugin_id}");
        return String::new();
    }
    format!("{folder_name}/{raw}")
}

/// SVG 内容只做简单前缀检查：可选 UTF-8 BOM、可选 XML 声明与空白之后必须紧跟 `<svg`。
fn svg_document_prefix(bytes: &[u8]) -> bool
{
    let mut start = usize::from(bytes.starts_with(&[0xEF, 0xBB, 0xBF])) * 3;
    let skip_whitespace = |mut index: usize| {
        while matches!(bytes.get(index), Some(b' ' | b'\t' | b'\r' | b'\n'))
        {
            index += 1;
        }
        index
    };
    start = skip_whitespace(start);
    if bytes.get(start..).is_some_and(|rest| rest.starts_with(b"<?xml"))
    {
        let Some(end) = bytes[start..].windows(2).position(|pair| pair == b"?>").map(|offset| start + offset + 2)
        else
        {
            return false;
        };
        start = skip_whitespace(end);
    }
    bytes.get(start..).is_some_and(|rest| rest.starts_with(b"<svg"))
}

/// 解析 ini 的 required_capabilities：逗号分隔的能力名，非法值或重复值让插件加载失败。
pub(crate) fn plugin_capabilities(raw: Option<&str>) -> Result<Vec<ComponentCapability>, String>
{
    let mut capabilities = Vec::new(); // 按声明顺序保留的能力。
    for name in raw.unwrap_or("").split(',').map(str::trim).filter(|name| !name.is_empty())
    {
        let value = serde_json::Value::String(name.to_string()); // 借 JSON 表示解析 kebab-case 能力名，不另打一份名字表。
        let capability = serde_json::from_value::<ComponentCapability>(value).map_err(|_| format!("插件声明了未知能力：{name}"))?;
        if capabilities.contains(&capability)
        {
            return Err(format!("插件重复声明了能力：{name}"));
        }
        capabilities.push(capability);
    }
    Ok(capabilities)
}

/// 只接受 1/0 和 true/false。缺省不记警告；空串和其他值记警告后用缺省。
fn plugin_flag(plugin_id: &str, key: &str, raw: Option<&str>, default: bool) -> bool
{
    let Some(raw) = raw
    else
    {
        return default;
    };
    match raw.trim().to_ascii_lowercase().as_str()
    {
        "1" | "true" => true,
        "0" | "false" => false,
        value =>
        {
            crate::log_warn!("插件：{key} 无效，按缺省处理，插件={plugin_id}，值={value}");
            default
        }
    }
}

/// 现有 ini 不支持跨行，简介里的换行写成 \n，读的时候还原。
fn plugin_description(raw: Option<&str>) -> String { raw.map(str::trim).filter(|value| !value.is_empty()).unwrap_or("").replace("\\n", "\n") }

/// 可选版本日期，只接受零填充的 YYYY-MM-DD 真实公历日期；缺失返回空串。
fn plugin_updated_at(raw: Option<&str>) -> Result<String, String>
{
    let value = raw.map(str::trim).filter(|value| !value.is_empty()).unwrap_or("");
    if value.is_empty()
    {
        return Ok(String::new());
    }
    let padded = value.len() == 10 && value.bytes().enumerate().all(|(index, byte)| if index == 4 || index == 7 { byte == b'-' } else { byte.is_ascii_digit() });
    if !padded || NaiveDate::parse_from_str(value, "%Y-%m-%d").is_err()
    {
        return Err("插件更新日期无效，应为 YYYY-MM-DD".to_string());
    }
    Ok(value.to_string())
}

/// 只保留 http 或 https。空值和非法值都视同未声明。
pub(crate) fn plugin_repository(plugin_id: &str, raw: Option<&str>) -> String
{
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty())
    else
    {
        return String::new();
    };
    let https = raw.len() >= 8 && raw[..8].eq_ignore_ascii_case("https://");
    let http = raw.len() >= 7 && raw[..7].eq_ignore_ascii_case("http://");
    if https || http
    {
        return raw.to_string();
    }
    crate::log_warn!("插件：repository 无效，已忽略，插件={plugin_id}，值={raw}");
    String::new()
}

/// 打开仓库时只使用清单里留下的地址。
pub(crate) fn declared_plugin_repository(repository: &str) -> Result<&str, String>
{
    if repository.is_empty()
    {
        return Err("该插件没有声明仓库".to_string());
    }
    Ok(repository)
}

/// 缺省和 0 表示不限。负数、非数字和放不下的值记警告后按不限，不拒绝清单。
pub(crate) fn plugin_max_tiles(plugin_id: &str, raw: Option<&str>) -> u32
{
    let Some(raw) = raw.map(str::trim).filter(|value| !value.is_empty())
    else
    {
        return 0;
    };
    match raw.parse::<i64>()
    {
        Ok(value) if (1..=i64::from(u32::MAX)).contains(&value) => value as u32,
        Ok(0) => 0,
        _ =>
        {
            crate::log_warn!("插件：maxTiles 无效，按不限处理，插件={plugin_id}，值={raw}");
            0
        }
    }
}

/// 用户可见的数量上限拒绝原因。
pub(crate) fn plugin_tile_limit_message(max_tiles: u32) -> String { format!("已达到该插件的格子上限（{max_tiles} 个）") }

/// 该插件还要新建一个格子时，是否已经达到上限。声明了类型时按实例类型分桶计数，未声明时整份清单共用一个桶。
pub(crate) fn plugin_tile_limit_reached(max_tiles: u32, component_id: &str, tile_types: &[ComponentTileType], state: &serde_json::Value, layout: &crate::contracts::WorkspaceSnapshot) -> bool
{
    if max_tiles == 0
    {
        return false;
    }
    let bucket = crate::contracts::tile_type_bucket(tile_types, state); // 新格子落在哪一个类型桶里。
    let count = layout.components.iter().filter(|component| component.component_id == component_id && crate::contracts::tile_type_bucket(tile_types, &component.state) == bucket).count(); // 所有显示器上的同类型格子。
    count >= max_tiles as usize
}

/// 名称要能直接作为 Windows 文件夹名。
fn validate_plugin_folder_name(name: &str) -> Result<(), String>
{
    if name.is_empty() || name.chars().count() > 80 || name.chars().any(|character| character.is_control() || matches!(character, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
    {
        return Err("插件名称无效".to_string());
    }
    Ok(())
}

/// 安装目标文件夹名：作者@名称。作者为空时只用名称，非法字符与 @ 换成下划线。
pub(crate) fn plugin_folder_name(author: &str, name: &str) -> String
{
    let prefix: String = author.trim().chars().filter(|character| !character.is_control() && !matches!(character, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')).map(|character| if character == '@' { '_' } else { character }).take(40).collect(); // 作者只作为可读前缀，不参与身份。
    let prefix = prefix.trim();
    if prefix.is_empty() { name.to_string() } else { format!("{prefix}@{name}") }
}

/// 入口必须是文件夹内的普通脚本，拒绝绝对路径、父级跳转、链接和重解析点。
fn confirm_plugin_entry(folder: &std::path::Path, entry: &str) -> Result<(), String> { confirm_plugin_asset(folder, entry, "js", true) }

/// 脚本、样式表和主题数据共用路径边界，仅脚本允许缺失。
fn confirm_plugin_asset(folder: &std::path::Path, entry: &str, extension: &str, allow_missing: bool) -> Result<(), String>
{
    use std::os::windows::fs::MetadataExt;
    use std::path::Component;
    let relative = std::path::Path::new(entry); // 不把反斜杠或盘符当成文件夹内路径。
    if entry.is_empty() || entry.contains(['\\', ':', '%', '\0']) || relative.is_absolute() || relative.components().any(|part| !matches!(part, Component::Normal(_))) || relative.extension().and_then(|value| value.to_str()).is_none_or(|value| !value.eq_ignore_ascii_case(extension))
    {
        return Err("插件资产无效".to_string());
    }
    let candidate = folder.join(relative); // 尚未跟随链接的脚本。
    let mut missing = false; // 脚本文件可以先不存在，加载失败交给前端。
    for ancestor in candidate.ancestors().take_while(|ancestor| ancestor.starts_with(folder))
    {
        let metadata = match std::fs::symlink_metadata(ancestor)
        {
            Ok(metadata) => metadata,
            Err(error) if allow_missing && error.kind() == std::io::ErrorKind::NotFound && ancestor == candidate =>
            {
                missing = true;
                continue;
            }
            Err(error) => return Err(format!("读取插件资产失败：{error}")),
        };
        if metadata.file_type().is_symlink() || metadata.file_attributes() & 0x400 != 0
        {
            return Err("插件资产不能是链接或重解析点".to_string());
        }
    }
    if missing
    {
        crate::log_debug!("插件：入口脚本不存在，仍注册清单，入口={entry}");
        return Ok(());
    }
    let root = std::fs::canonicalize(folder).map_err(|error| format!("读取插件资产失败：{error}"))?;
    let path = std::fs::canonicalize(&candidate).map_err(|error| format!("读取插件资产失败：{error}"))?;
    if !path.starts_with(&root) || !path.is_file()
    {
        return Err("插件资产必须位于插件文件夹内".to_string());
    }
    Ok(())
}

/// 与前端 APPLICATION_FONTS 保持相同的系统字体白名单。
const APPLICATION_FONTS: [&str; 6] = ["Segoe UI Variable", "Segoe UI", "Microsoft YaHei UI", "Microsoft YaHei", "SimSun", "Arial"];

/// 单个主题字体文件的上限。
const THEME_FONT_FILE_LIMIT: u64 = crate::backend::platform::windows::theme_font::MAX_FILE;
/// 单个主题可声明的字体数量上限。
const THEME_FONT_COUNT_LIMIT: usize = 4;
/// 允许的主题字体扩展名。
const THEME_FONT_EXTENSIONS: [&str; 4] = ["woff2", "woff", "ttf", "otf"];

/// 字体项缺省字重。
fn default_font_weight() -> u16 { 400 }

/// 字体项缺省字形。
fn default_font_style() -> String { "normal".to_string() }

/// 主题数据里的一条字体声明，校验后转成运行时清单。
#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct ThemeFontDocument
{
    family: String, // 用户可见的字体族名。
    file: String,   // 插件文件夹内的字体文件相对路径。
    #[serde(default = "default_font_weight")]
    weight: u16, // 字重，缺省 400。
    #[serde(default = "default_font_style")]
    style: String, // 字形，缺省 normal。
}

/// 有界读取主题外观与自带字体，所有覆盖值必须满足现有偏好校验。
fn read_theme_data(folder: &std::path::Path, folder_name: &str) -> Result<(ThemeAppearance, Vec<ThemeFont>, Option<ThemeNotification>, Option<ThemeBoot>, Option<crate::contracts::ThemeUiTokens>, Option<serde_json::Value>), String>
{
    use std::io::Read;
    /// 主题数据承载外观覆盖与自带字体，不接受未知顶层字段。
    #[derive(serde::Deserialize)]
    #[serde(deny_unknown_fields)]
    struct ThemeDocument
    {
        appearance: ThemeAppearance, // 外观对象必填，内部各项可以缺省。
        #[serde(default)]
        notification: Option<ThemeNotification>, // 原生消息配色，缺省沿用内置调色板。
        #[serde(default)]
        boot: Option<ThemeBoot>, // 启动覆盖层时长，缺省用内置时长。
        #[serde(default)]
        fonts: Vec<ThemeFontDocument>, // 字体声明，缺省没有自带字体。
        #[serde(default, rename = "uiTokens")]
        ui_tokens: Option<crate::contracts::ThemeUiTokens>, // 界面调色板令牌，缺省沿用内置值。
        #[serde(default)]
        ui: Option<serde_json::Value>, // 扁平 dotted-key 的 UI 参数：原生取数值/颜色/装饰，WebView 取颜色/字体/圆角；缺省沿用内置值。
    }
    confirm_plugin_asset(folder, "theme.json", "json", false)?;
    let mut bytes = Vec::new(); // 64 KiB 加溢出哨兵，与清单读取上限一致。
    std::fs::File::open(folder.join("theme.json")).and_then(|file| file.take(65537).read_to_end(&mut bytes)).map_err(|error| format!("读取主题数据失败：{error}"))?;
    if bytes.len() > 65536
    {
        return Err("主题数据超过 64 KiB".to_string());
    }
    let document: ThemeDocument = serde_json::from_slice(&bytes).map_err(|error| format!("主题数据无效：{error}"))?; // JSON 类型错误也拒绝注册。
    let appearance = document.appearance; // 缺省字段保留 None，序列化为 null。
    if let Some(tokens) = &document.ui_tokens
    {
        validate_ui_tokens(tokens)?;
    }
    if let Some(ui) = &document.ui
    {
        validate_theme_ui_shape(ui)?;
    }
    let fonts = read_theme_fonts(folder, folder_name, document.fonts)?; // 字体文件缺失或越界同样拒绝注册。
    for color in [&appearance.accent_color, &appearance.desktop_accent_color].into_iter().flatten()
    {
        if !is_theme_color(color)
        {
            return Err("主题强调色无效".to_string());
        }
    }
    if appearance.corner_radius.is_some_and(|value| value > 12)
    {
        return Err("主题圆角超出范围".to_string());
    }
    if appearance.island_radius.is_some_and(|value| value > 16)
    {
        return Err("主题岛圆角超出范围".to_string());
    }
    if appearance.font_size.is_some_and(|value| !(12..=18).contains(&value))
    {
        return Err("主题字号超出范围".to_string());
    }
    if appearance.font_family.as_deref().is_some_and(|value| !APPLICATION_FONTS.contains(&value) && !fonts.iter().any(|font| font.family == value))
    {
        return Err("主题字体必须是系统字体或本主题声明的字体".to_string());
    }
    let notification = document.notification; // 缺省整套落回内置调色板。
    if let Some(colors) = &notification
    {
        for (name, color) in [("表面", &colors.surface), ("边框", &colors.border), ("正文", &colors.text), ("次要正文", &colors.muted), ("后层", &colors.subtle), ("成功", &colors.success), ("警告", &colors.warning), ("错误", &colors.error)]
        {
            if let Some(color) = color.as_deref().filter(|value| !is_theme_color(value))
            {
                return Err(format!("主题消息{name}颜色无效：{color}"));
            }
        }
        if colors.weight.as_deref().is_some_and(|weight| !matches!(weight, "normal" | "medium" | "semibold" | "bold"))
        {
            return Err("主题消息字重无效".to_string()); // 只接受四个枚举，避免传进 DirectWrite 无法识别的值。
        }
        if colors.corner_style.as_deref().is_some_and(|style| !matches!(style, "round" | "bevel"))
        {
            return Err("主题消息切角样式无效".to_string());
        }
        if colors.corner_size.is_some_and(|size| !(1..=24).contains(&size))
        {
            return Err("主题消息切角尺寸超出范围".to_string());
        }
    }
    let boot = document.boot; // 缺省用内置时长。
    if let Some(duration) = boot.as_ref().and_then(|boot| boot.duration_ms)
        && duration > 10_000
    {
        return Err("主题启动覆盖层时长超过 10 秒".to_string()); // 上限挡住“永远挡着桌面”的错误配置。
    }
    Ok((appearance, fonts, notification, boot, document.ui_tokens, document.ui))
}

/// 主题配色只接受 `#` 加六位十六进制。
fn is_theme_color(value: &str) -> bool { value.len() == 7 && value.starts_with('#') && value.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit) }

/// 围栏令牌颜色：`#` 加 6 或 8 位十六进制（8 位带透明度）。
fn is_theme_rgba(value: &str) -> bool
{
    let Some(text) = value.strip_prefix('#')
    else
    {
        return false;
    };
    matches!(text.len(), 6 | 8) && text.as_bytes().iter().all(u8::is_ascii_hexdigit)
}

/// 校验主题界面调色板：只认 13 个 `--color-*`，颜色 6/8 位十六进制；未知键由 serde 拒绝。
fn validate_ui_tokens(tokens: &crate::contracts::ThemeUiTokens) -> Result<(), String>
{
    for (mode, set) in [("light", &tokens.light), ("dark", &tokens.dark)]
    {
        let Some(set) = set
        else
        {
            continue;
        };
        for (name, color) in [("background", &set.background), ("surface", &set.surface), ("subtle", &set.subtle), ("border", &set.border), ("text", &set.text), ("muted", &set.muted), ("ready", &set.ready), ("active", &set.active), ("action", &set.action), ("actionHover", &set.action_hover), ("actionText", &set.action_text), ("error", &set.error), ("errorSurface", &set.error_surface)]
        {
            if let Some(color) = color.as_deref().filter(|value| !is_theme_rgba(value))
            {
                return Err(format!("主题界面令牌 {mode}.{name} 无效：{color}"));
            }
        }
    }
    Ok(())
}

/// 校验主题声明的围栏令牌：未知键由 serde 拒绝，颜色格式单独检查，越界让整份主题注册失败。
fn validate_fence_tokens(tokens: &crate::contracts::ThemeFenceTokens) -> Result<(), String>
{
    for (mode, set) in [("light", &tokens.light), ("dark", &tokens.dark)]
    {
        let Some(set) = set
        else
        {
            continue;
        };
        for (name, color) in [("border", &set.border), ("surface", &set.surface), ("text", &set.text), ("active", &set.active), ("warning", &set.warning), ("error", &set.error), ("muted", &set.muted)]
        {
            if let Some(color) = color.as_deref().filter(|value| !is_theme_rgba(value))
            {
                return Err(format!("主题围栏令牌 {mode}.{name} 无效：{color}"));
            }
        }
    }
    Ok(())
}

/// 主题声明的原生令牌：围栏与自绘菜单各一套。
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ThemeTokenData
{
    pub fence: crate::contracts::ThemeFenceTokens,                 // 桌面围栏令牌。
    pub menu: crate::contracts::ThemeMenuTokens,                   // 自绘菜单令牌。
    pub decoration: Option<crate::contracts::ThemeDecoration>,     // 原生装饰参数（十类），缺省不装饰。
    pub ui: std::collections::BTreeMap<String, serde_json::Value>, // UI 参数（扁平键 → 原始值），类型与范围由渲染侧逐键校验。
}

/// 校验主题声明的菜单令牌：只认四个配色键，颜色格式与围栏令牌同一规则。
fn validate_menu_tokens(tokens: &crate::contracts::ThemeMenuTokens) -> Result<(), String>
{
    for (mode, set) in [("light", &tokens.light), ("dark", &tokens.dark)]
    {
        let Some(set) = set
        else
        {
            continue;
        };
        for (name, color) in [("border", &set.border), ("surface", &set.surface), ("text", &set.text), ("hover", &set.hover)]
        {
            if let Some(color) = color.as_deref().filter(|value| !is_theme_rgba(value))
            {
                return Err(format!("主题菜单令牌 {mode}.{name} 无效：{color}"));
            }
        }
    }
    Ok(())
}

/// 校验十类装饰参数：颜色 6/8 位十六进制、枚举有限、数值在区间内；任一非法让整份主题注册失败。
fn validate_decoration(decoration: &crate::contracts::ThemeDecoration) -> Result<(), String>
{
    let color = |name: &str, value: &Option<String>| -> Result<(), String> {
        if let Some(value) = value.as_deref().filter(|value| !is_theme_rgba(value))
        {
            return Err(format!("主题装饰 {name} 颜色无效：{value}"));
        }
        Ok(())
    };
    if let Some(surface) = &decoration.surface
    {
        color("surface.fill", &surface.fill)?;
        color("surface.border", &surface.border)?;
        color("surface.titleRule", &surface.title_rule)?;
    }
    if let Some(texture) = &decoration.texture
    {
        color("texture.color", &texture.color)?;
        if texture.kind.as_deref().is_some_and(|kind| !matches!(kind, "none" | "scanlines"))
        {
            return Err("主题装饰 texture.kind 无效".to_string());
        }
        if texture.opacity.is_some_and(|value| value > 100)
        {
            return Err("主题装饰 texture.opacity 超出范围".to_string());
        }
        if texture.spacing.is_some_and(|value| !(1..=12).contains(&value))
        {
            return Err("主题装饰 texture.spacing 超出范围".to_string());
        }
    }
    if let Some(light) = &decoration.light
    {
        color("light.hoverGlow", &light.hover_glow)?;
        if light.intensity.is_some_and(|value| value > 100)
        {
            return Err("主题装饰 light.intensity 超出范围".to_string());
        }
    }
    if let Some(gradient) = &decoration.gradient
    {
        color("gradient.from", &gradient.from)?;
        color("gradient.to", &gradient.to)?;
        if gradient.angle.is_some_and(|value| value > 360)
        {
            return Err("主题装饰 gradient.angle 超出范围".to_string());
        }
    }
    if let Some(shadow) = &decoration.shadow
    {
        color("shadow.color", &shadow.color)?;
        if shadow.blur.is_some_and(|value| value > 32)
        {
            return Err("主题装饰 shadow.blur 超出范围".to_string());
        }
    }
    if let Some(bevel) = &decoration.bevel
    {
        if bevel.style.as_deref().is_some_and(|style| !matches!(style, "round" | "bevel"))
        {
            return Err("主题装饰 bevel.style 无效".to_string());
        }
        if bevel.size.is_some_and(|value| !(1..=24).contains(&value))
        {
            return Err("主题装饰 bevel.size 超出范围".to_string());
        }
    }
    if let Some(blur) = &decoration.blur
    {
        color("blur.tint", &blur.tint)?;
        if blur.radius.is_some_and(|value| value > 32)
        {
            return Err("主题装饰 blur.radius 超出范围".to_string());
        }
    }
    if let Some(motion) = &decoration.motion
    {
        if motion.duration_ms.is_some_and(|value| value > 1000)
        {
            return Err("主题装饰 motion.durationMs 超出范围".to_string());
        }
        if motion.easing.as_deref().is_some_and(|easing| !matches!(easing, "ease-out" | "ease-in-out" | "linear"))
        {
            return Err("主题装饰 motion.easing 无效".to_string());
        }
    }
    if let Some(typography) = &decoration.typography
    {
        if typography.title_weight.is_some_and(|value| !(100..=900).contains(&value))
        {
            return Err("主题装饰 typography.titleWeight 超出范围".to_string());
        }
        if typography.title_letter_spacing.is_some_and(|value| !(-2..=8).contains(&value))
        {
            return Err("主题装饰 typography.titleLetterSpacing 超出范围".to_string());
        }
    }
    if let Some(overlay) = &decoration.overlay
    {
        color("overlay.color", &overlay.color)?;
        if overlay.kind.as_deref().is_some_and(|kind| !matches!(kind, "none" | "scanlines" | "vignette"))
        {
            return Err("主题装饰 overlay.kind 无效".to_string());
        }
        if overlay.opacity.is_some_and(|value| value > 100)
        {
            return Err("主题装饰 overlay.opacity 超出范围".to_string());
        }
    }
    if let Some(focus) = &decoration.focus
    {
        if focus.style.as_deref().is_some_and(|style| !matches!(style, "top" | "none"))
        {
            return Err("主题装饰 focus.style 无效".to_string());
        }
        if focus.duration_ms.is_some_and(|value| value > 1000)
        {
            return Err("主题装饰 focus.durationMs 超出范围".to_string());
        }
    }
    if let Some(ticks) = &decoration.ticks
        && ticks.style.as_deref().is_some_and(|style| !matches!(style, "corners" | "none"))
    {
        return Err("主题装饰 ticks.style 无效".to_string());
    }
    if let Some(selection) = &decoration.selection
        && selection.style.as_deref().is_some_and(|style| !matches!(style, "wash" | "outline"))
    {
        return Err("主题装饰 selection.style 无效".to_string());
    }
    if let Some(material) = &decoration.material
        && material.style.as_deref().is_some_and(|style| !matches!(style, "plate" | "none"))
    {
        return Err("主题装饰 material.style 无效".to_string());
    }
    Ok(())
}

/// 校验主题 ui 段结构：扁平对象；值可以是数值、字符串，或浅/深两套的标量对象。
fn validate_theme_ui_shape(value: &serde_json::Value) -> Result<(), String>
{
    let object = value.as_object().ok_or_else(|| "主题 ui 必须是对象".to_string())?;
    for (key, value) in object
    {
        let scalar = |value: &serde_json::Value| value.is_number() || value.is_string() || value.is_boolean();
        match value
        {
            serde_json::Value::Number(_) | serde_json::Value::String(_) | serde_json::Value::Bool(_) =>
            {}
            serde_json::Value::Object(modes) if !modes.is_empty() && modes.keys().all(|mode| mode == "light" || mode == "dark") && modes.values().all(scalar) =>
            {}
            _ => return Err(format!("主题 ui 键 {key} 只接受数值、字符串、布尔或浅/深对象")),
        }
    }
    Ok(())
}

/// 取一个扁平 ui 键；浅/深对象按当前模式取标量。
fn ui_mode(ui: &serde_json::Map<String, serde_json::Value>, key: &str, mode: &str) -> Option<serde_json::Value>
{
    match ui.get(key)?
    {
        serde_json::Value::Object(modes) => modes.get(mode).cloned(),
        value => Some(value.clone()),
    }
}

/// 把 `fence.*`/`menu.*`/`decoration.*` 键适配成内部令牌结构；未知键不参与，其它扁平键保留给原生参数。
fn tokens_from_ui(ui: &serde_json::Map<String, serde_json::Value>) -> Result<(crate::contracts::ThemeFenceTokens, crate::contracts::ThemeMenuTokens, Option<crate::contracts::ThemeDecoration>), String>
{
    let mut fence = serde_json::Map::new();
    for mode in ["light", "dark"]
    {
        let mut set = serde_json::Map::new();
        for (field, key) in [("border", "fence.color.border"), ("surface", "fence.color.surface"), ("text", "fence.color.text"), ("active", "fence.color.active"), ("warning", "fence.color.warning"), ("error", "fence.color.error"), ("muted", "fence.color.muted"), ("itemTextShadow", "fence.itemTextShadow")]
        {
            if let Some(value) = ui_mode(ui, key, mode)
            {
                set.insert(field.to_string(), value);
            }
        }
        if !set.is_empty()
        {
            fence.insert(mode.to_string(), serde_json::Value::Object(set));
        }
    }
    let fence: crate::contracts::ThemeFenceTokens = serde_json::from_value(serde_json::Value::Object(fence)).map_err(|error| format!("主题围栏令牌无效：{error}"))?;
    validate_fence_tokens(&fence)?;

    let mut menu = serde_json::Map::new();
    for mode in ["light", "dark"]
    {
        let mut set = serde_json::Map::new();
        for (field, key) in [("border", "menu.color.border"), ("surface", "menu.color.surface"), ("text", "menu.color.text"), ("hover", "menu.color.hover")]
        {
            if let Some(value) = ui_mode(ui, key, mode)
            {
                set.insert(field.to_string(), value);
            }
        }
        if !set.is_empty()
        {
            menu.insert(mode.to_string(), serde_json::Value::Object(set));
        }
    }
    let menu: crate::contracts::ThemeMenuTokens = serde_json::from_value(serde_json::Value::Object(menu)).map_err(|error| format!("主题菜单令牌无效：{error}"))?;
    validate_menu_tokens(&menu)?;

    let mut decor = serde_json::Map::new();
    for (path, key) in [
        ("surface.fill", "decoration.surface.fill"),
        ("surface.border", "decoration.surface.border"),
        ("surface.titleRule", "decoration.surface.titleRule"),
        ("texture.kind", "decoration.texture.kind"),
        ("texture.color", "decoration.texture.color"),
        ("texture.opacity", "decoration.texture.opacity"),
        ("texture.spacing", "decoration.texture.spacing"),
        ("light.hoverGlow", "decoration.light.hoverGlow"),
        ("light.intensity", "decoration.light.intensity"),
        ("gradient.from", "decoration.gradient.from"),
        ("gradient.to", "decoration.gradient.to"),
        ("gradient.angle", "decoration.gradient.angle"),
        ("shadow.color", "decoration.shadow.color"),
        ("shadow.blur", "decoration.shadow.blur"),
        ("bevel.style", "decoration.bevel.style"),
        ("bevel.size", "decoration.bevel.size"),
        ("blur.radius", "decoration.blur.radius"),
        ("blur.tint", "decoration.blur.tint"),
        ("motion.durationMs", "decoration.motion.durationMs"),
        ("motion.easing", "decoration.motion.easing"),
        ("typography.titleWeight", "decoration.typography.titleWeight"),
        ("typography.titleLetterSpacing", "decoration.typography.titleLetterSpacing"),
        ("typography.tabularNumbers", "decoration.typography.tabularNumbers"),
        ("overlay.kind", "decoration.overlay.kind"),
        ("overlay.color", "decoration.overlay.color"),
        ("overlay.opacity", "decoration.overlay.opacity"),
        ("focus.style", "decoration.focus.style"),
        ("focus.durationMs", "decoration.focus.durationMs"),
        ("ticks.style", "decoration.ticks.style"),
        ("selection.style", "decoration.selection.style"),
        ("material.style", "decoration.material.style"),
    ]
    {
        if let Some(value) = ui.get(key)
        {
            let (section, field) = path.split_once('.').expect("装饰路径固定两段");
            let section = decor.entry(section.to_string()).or_insert_with(|| serde_json::Value::Object(serde_json::Map::new()));
            if let serde_json::Value::Object(object) = section
            {
                object.insert(field.to_string(), value.clone());
            }
        }
    }
    let decoration = if decor.is_empty()
    {
        None
    }
    else
    {
        Some(serde_json::from_value(serde_json::Value::Object(decor)).map_err(|error| format!("主题装饰参数无效：{error}"))?)
    };
    if let Some(decoration) = &decoration
    {
        validate_decoration(decoration)?;
    }
    Ok((fence, menu, decoration))
}

/// 读取主题声明的原生令牌：扁平 `ui` 段适配为围栏/菜单/装饰结构；旧段不再读取。文件缺失、超限或值非法都返回原因。
pub(crate) fn read_theme_tokens(folder: &std::path::Path) -> Result<ThemeTokenData, String>
{
    use std::io::Read;
    confirm_plugin_asset(folder, "theme.json", "json", false)?;
    let mut bytes = Vec::new(); // 64 KiB 加溢出哨兵，与注册校验同一上限。
    std::fs::File::open(folder.join("theme.json")).and_then(|file| file.take(65537).read_to_end(&mut bytes)).map_err(|error| format!("读取主题数据失败：{error}"))?;
    if bytes.len() > 65536
    {
        return Err("主题数据超过 64 KiB".to_string());
    }
    let value: serde_json::Value = serde_json::from_slice(&bytes).map_err(|error| format!("主题数据无效：{error}"))?;
    let ui = match value.get("ui")
    {
        Some(value) =>
        {
            validate_theme_ui_shape(value)?;
            value.as_object().cloned().ok_or_else(|| "主题 ui 必须是对象".to_string())?
        }
        None => Default::default(),
    };
    let (fence, menu, decoration) = tokens_from_ui(&ui)?;
    Ok(ThemeTokenData { fence, menu, decoration, ui: ui.into_iter().collect() })
}

/// 每次打开字体都复核插件路径边界；按实际读取量限制内存，文件并发增长也不能绕过上限。
pub(crate) fn read_font_bytes(folder: &std::path::Path, file: &str) -> Result<Vec<u8>, String>
{
    use std::io::Read;
    let extension = std::path::Path::new(file).extension().and_then(|ext| ext.to_str()).unwrap_or("");
    if !THEME_FONT_EXTENSIONS.contains(&extension)
    {
        return Err("主题字体文件类型不支持".into());
    }
    confirm_plugin_asset(folder, file, extension, false)?;
    let source = std::fs::File::open(folder.join(file)).map_err(|e| format!("读取主题字体失败：{e}"))?;
    if source.metadata().map_err(|e| e.to_string())?.len() > THEME_FONT_FILE_LIMIT
    {
        return Err("主题字体文件超过 16 MiB".into());
    }
    let mut bytes = Vec::new();
    source.take(THEME_FONT_FILE_LIMIT + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > THEME_FONT_FILE_LIMIT
    {
        return Err("主题字体文件超过 16 MiB".into());
    }
    Ok(bytes)
}

/// 校验字体声明并转成插件根相对路径。文件必须存在，数量、体积和扩展名都有上限。
fn read_theme_fonts(folder: &std::path::Path, folder_name: &str, declarations: Vec<ThemeFontDocument>) -> Result<Vec<ThemeFont>, String>
{
    if declarations.len() > THEME_FONT_COUNT_LIMIT
    {
        return Err(format!("主题自带字体最多 {THEME_FONT_COUNT_LIMIT} 个"));
    }
    let mut fonts: Vec<ThemeFont> = Vec::new(); // 通过校验的字体项。
    for ThemeFontDocument { family, file, weight, style } in declarations
    {
        if !crate::contracts::settings::is_font_family_name(&family)
        {
            return Err("主题字体族名无效".to_string());
        }
        if fonts.iter().any(|font| font.family == family)
        {
            return Err("主题字体族名重复".to_string());
        }
        if !(100..=900).contains(&weight)
        {
            return Err("主题字体字重超出范围".to_string());
        }
        if !matches!(style.as_str(), "normal" | "italic")
        {
            return Err("主题字体字形无效".to_string());
        }
        let bytes = read_font_bytes(folder, &file)?;
        crate::backend::platform::windows::theme_font::validate(&bytes).map_err(|e| format!("主题字体不可用，字族={family}，文件={file}，错误={e}"))?;
        fonts.push(ThemeFont { family, file: format!("{folder_name}/{file}"), weight, style });
    }
    Ok(fonts)
}

/// 解析三段数字版本。空文本表示没有这条边界。
fn optional_version(values: &HashMap<String, String>, key: &str) -> Result<Option<(u64, u64, u64)>, String>
{
    let Some(value) = values.get(key).map(|value| value.trim()).filter(|value| !value.is_empty())
    else
    {
        return Ok(None);
    };
    parse_plugin_version(value).map(Some).ok_or_else(|| "插件要求的程序版本无效".to_string())
}

/// 只接受 `主.次.修订`。
fn parse_plugin_version(value: &str) -> Option<(u64, u64, u64)>
{
    let mut parts = value.split('.');
    let version = (parts.next()?.parse().ok()?, parts.next()?.parse().ok()?, parts.next()?.parse().ok()?);
    parts.next().is_none().then_some(version)
}

/// 读取必填键。插件自带的 id 若被安装流程改写，这里读到的已是宿主写入的值。
fn required_ini(values: &HashMap<String, String>, key: &str) -> Result<String, String> { values.get(key).map(|value| value.trim().to_string()).filter(|value| !value.is_empty()).ok_or_else(|| format!("插件清单缺少 {key}")) }

/// 只解析 UTF-8 ini 的 [plugin] 节；没有 `entry` 时用 `[entries]` 的 `settings` 兜底。
///
/// 原生渲染树入口（`[entries]` 的 `tile` / `island`）由 [`crate::native_ui::render_tree`] 自己解析，这里只取页面路径要加载的 DOM 入口。
/// 安装检查复用同一份实现，避免「能装不能用」或反过来。其余节不参与本函数的判定（畸形行一律跳过）。
pub(crate) fn parse_plugin_ini(text: &str) -> Result<HashMap<String, String>, String>
{
    let mut section = false; // 当前行是否属于 [plugin]。
    let mut in_entries = false; // 当前行是否属于 [entries]。
    let mut entries_settings: Option<String> = None; // `[entries]` 的 settings；entry 缺省时的页面入口。
    let mut values = HashMap::new(); // [plugin] 节里的键。
    for line in text.trim_start_matches('\u{feff}').lines()
    {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';')
        {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|value| value.strip_suffix(']'))
        {
            section = name.trim().eq_ignore_ascii_case("plugin");
            in_entries = name.trim().eq_ignore_ascii_case("entries");
            continue;
        }
        let Some((key, value)) = line.split_once('=')
        else
        {
            if section
            {
                return Err("插件清单格式无效".to_string()); // 只有 [plugin] 的无等号行会让页面路径失败。
            }
            continue;
        };
        if in_entries
        {
            if key.trim().eq_ignore_ascii_case("settings")
            {
                entries_settings = Some(normalize_ini_value(value)).filter(|value| !value.is_empty());
            }
            continue;
        }
        if !section
        {
            continue;
        }
        values.insert(key.trim().to_string(), value.trim().to_string());
    }
    if values.is_empty()
    {
        return Err("插件清单缺少 [plugin]".to_string());
    }
    // 页面路径只加载一个脚本：清单写了非空 entry 就用它，否则用 [entries] 声明的 DOM 入口。
    let has_entry = values.get("entry").is_some_and(|value| !value.trim().is_empty());
    if !has_entry
    {
        if let Some(entry) = entries_settings
        {
            values.insert("entry".to_string(), entry);
        }
    }
    Ok(values)
}

/// 清单值归一：去掉行内注释与 `./` 前缀，与 `render_tree` 的清单解析同一口径。
fn normalize_ini_value(value: &str) -> String
{
    let trimmed = value.trim();
    let bytes = trimmed.as_bytes();
    let end = (0..bytes.len()).find(|index| matches!(bytes[*index], b';' | b'#') && *index > 0 && matches!(bytes[*index - 1], b' ' | b'\t')).map(|index| index - 1).unwrap_or(trimmed.len());
    let mut relative = trimmed[..end].trim();
    while let Some(rest) = relative.strip_prefix("./")
    {
        relative = rest;
    }
    relative.to_string()
}

/// 读取 [tiles] 节：每行 `键 = 显示名`，顺序保留，第一节为默认类型。没有该节时为空，存在但没有有效行视为清单无效。
fn parse_plugin_tiles(text: &str) -> Result<Vec<ComponentTileType>, String>
{
    let mut in_tiles = false; // 当前行是否属于 [tiles] 节。
    let mut declared = false; // 是否出现过 [tiles] 节标题。
    let mut tile_types: Vec<ComponentTileType> = Vec::new(); // 按清单顺序保留的类型。
    for line in text.trim_start_matches('\u{feff}').lines()
    {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';')
        {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|value| value.strip_suffix(']'))
        {
            in_tiles = name.trim().eq_ignore_ascii_case("tiles");
            declared |= in_tiles;
            continue;
        }
        if !in_tiles
        {
            continue;
        }
        let Some((key, name)) = line.split_once('=')
        else
        {
            return Err("插件清单格式无效".to_string());
        };
        let key = key.trim().to_string(); // 写进 state 的值。
        let name = name.trim().to_string(); // 菜单显示名。
        if key.is_empty() || key.len() > 32 || !key.chars().all(|character| character.is_ascii_lowercase() || character.is_ascii_digit() || matches!(character, '-' | '_'))
        {
            return Err(format!("插件格子类型键无效：{key}"));
        }
        if name.is_empty() || name.chars().count() > 24
        {
            return Err(format!("插件格子类型名称无效：{key}"));
        }
        if tile_types.iter().any(|tile_type| tile_type.key == key)
        {
            return Err(format!("插件重复声明了格子类型：{key}"));
        }
        tile_types.push(ComponentTileType { key, name, default_size: None, minimum_size: None });
    }
    if declared && tile_types.is_empty()
    {
        return Err("插件清单的 [tiles] 没有有效类型".to_string());
    }
    Ok(tile_types)
}

/// 读取 [tiles.size] 节：`类型键 = 默认宽x高, 最小宽x高`，最小可省略。
/// 未知类型、非法尺寸与重复行只记 WARN 并忽略该行，不拒绝整份清单（ADR-0037）。
fn apply_plugin_tile_sizes(tile_types: &mut [ComponentTileType], text: &str)
{
    let mut in_sizes = false; // 当前行是否属于 [tiles.size] 节。
    for line in text.trim_start_matches('\u{feff}').lines()
    {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';')
        {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|value| value.strip_suffix(']'))
        {
            in_sizes = name.trim().eq_ignore_ascii_case("tiles.size");
            continue;
        }
        if !in_sizes
        {
            continue;
        }
        let Some((key, value)) = line.split_once('=')
        else
        {
            crate::log_warn!("插件：格子类型尺寸行无效，已忽略，内容={line}");
            continue;
        };
        let key = key.trim(); // 关联已有的类型键，不在这里新声明类型。
        let Some(tile_type) = tile_types.iter_mut().find(|tile_type| tile_type.key == key)
        else
        {
            crate::log_warn!("插件：格子类型尺寸引用了未声明的类型，已忽略，类型={key}");
            continue;
        };
        if tile_type.default_size.is_some()
        {
            crate::log_warn!("插件：格子类型尺寸重复声明，保留首行，类型={key}");
            continue;
        }
        match parse_tile_size_declaration(value)
        {
            Some((default_size, minimum_size)) =>
            {
                tile_type.default_size = Some(default_size);
                tile_type.minimum_size = minimum_size;
            }
            None => crate::log_warn!("插件：格子类型尺寸无效，已退回公共尺寸，类型={key}，值={value}"),
        }
    }
}

/// 解析 `默认宽x高, 最小宽x高`；最小项可省略，其余语法一律无效。
fn parse_tile_size_declaration(value: &str) -> Option<(TileSize, Option<TileSize>)>
{
    let mut parts = value.split(',').map(str::trim).filter(|part| !part.is_empty());
    let default_size = parse_tile_size(parts.next()?)?;
    let minimum_size = match parts.next()
    {
        Some(part) => Some(parse_tile_size(part)?),
        None => None,
    };
    parts.next().is_none().then_some((default_size, minimum_size))
}

/// 解析单个 `宽x高`，DIP 正整数，上限 10000。
fn parse_tile_size(value: &str) -> Option<TileSize>
{
    let (width, height) = value.split_once(['x', 'X'])?;
    let width: u32 = width.trim().parse().ok()?;
    let height: u32 = height.trim().parse().ok()?;
    ((1..=10000).contains(&width) && (1..=10000).contains(&height)).then_some(TileSize { width, height })
}

/// 按实例 state 的 tileType 选中类型声明；缺省落到第一节，未声明类型时为空。
fn selected_tile_type<'a>(tile_types: &'a [ComponentTileType], state: &serde_json::Value) -> Option<&'a ComponentTileType>
{
    let tile_type = crate::contracts::component_tile_type(state); // 实例保存的类型键。
    if tile_type.is_empty()
    {
        tile_types.first()
    }
    else
    {
        tile_types.iter().find(|declared| declared.key == tile_type)
    }
}

/// 选中类型的默认尺寸；未声明时返回 None，由调用方沿用公共默认尺寸。
pub(crate) fn tile_default_size(tile_types: &[ComponentTileType], state: &serde_json::Value) -> Option<TileSize> { selected_tile_type(tile_types, state).and_then(|tile_type| tile_type.default_size) }

/// 选中类型的有效下限；未声明时返回 None，由调用方沿用公共最小尺寸。
pub(crate) fn tile_minimum_size(tile_types: &[ComponentTileType], state: &serde_json::Value) -> Option<TileSize> { selected_tile_type(tile_types, state).and_then(|tile_type| tile_type.minimum_size) }

/// 清单 → 选中类型的最小尺寸（创建时校验与手势期夹缩放必须同一个解释）。
fn minimum_of(manifest: Option<&ComponentManifest>, state: &serde_json::Value) -> Option<TileSize> { manifest.and_then(|manifest| tile_minimum_size(&manifest.tile_types, state)) }

/// 校验官方插件清单身份、入口、能力和持久化版本。
fn validate_manifest(manifest: &ComponentManifest) -> Result<(), ComponentRuntimeError>
{
    if manifest.id.is_empty() || manifest.id.len() > 128 || !manifest.id.chars().all(|character| character.is_ascii_lowercase() || character.is_ascii_digit() || matches!(character, '.' | '-'))
    {
        return Err(ComponentRuntimeError::invalid_manifest("插件清单身份无效"));
    }
    if manifest.name.trim().is_empty() || manifest.name.chars().count() > 80
    {
        return Err(ComponentRuntimeError::invalid_manifest("插件清单名称无效"));
    }
    let clock_manifest = manifest.id == "official.local-clock" && manifest.entry == LOCAL_CLOCK_ENTRY; // 官方身份与入口必须成对。
    let music_manifest = manifest.id == "official.music-control" && manifest.entry == MUSIC_ENTRY;
    let debug_manifest = cfg!(debug_assertions) && manifest.id == "official.debug-test" && manifest.entry == "official:debug-test"; // 仅 Debug 可注册测试入口。
    let collect_manifest = manifest.id == "official.collect-box" && manifest.entry == "official:collect-box";
    let weather_manifest = manifest.id == "official.weather" && manifest.entry == "official:weather";
    let plugin_slot = manifest.id.starts_with("plugin.") && manifest.entry == PLUGIN_SLOT_ENTRY; // 插件只能进入宿主槽，不能选择 URL 或官方入口。
    if !clock_manifest && !music_manifest && !debug_manifest && !collect_manifest && !weather_manifest && !plugin_slot
    {
        return Err(ComponentRuntimeError::invalid_manifest("插件前端入口不受支持"));
    }
    if manifest.persistence_version == 0
    {
        return Err(ComponentRuntimeError::invalid_manifest("插件持久化版本无效"));
    }
    if (debug_manifest || collect_manifest || weather_manifest) && manifest.required_capabilities.is_empty()
    {
        return Ok(());
    }
    if plugin_slot && manifest.required_capabilities.is_empty()
    {
        return Ok(()); // 未声明能力等同只有界面、没有宿主访问权。
    }
    let capabilities = manifest.required_capabilities.iter().copied().collect::<HashSet<_>>(); // 清单中唯一的能力声明集合。
    if capabilities.len() != manifest.required_capabilities.len() || capabilities.is_empty()
    {
        return Err(ComponentRuntimeError::invalid_manifest("插件能力声明无效"));
    }
    if plugin_slot
    {
        return Ok(()); // 插件可声明任意已授权能力集合；未知能力在清单解析阶段已经失败。
    }
    let expected = if music_manifest
    {
        ComponentCapability::ReadCurrentMedia
    }
    else
    {
        ComponentCapability::ReadHostTime
    }; // 各官方插件只授权自身需要的能力。
    if capabilities != HashSet::from([expected])
    {
        return Err(ComponentRuntimeError::invalid_manifest("插件请求了未授权宿主能力"));
    }
    Ok(())
}

/// 合成一张浮岛实例：不持有布局、不写工作区注册集合。
fn island_instance(component_id: &str) -> ComponentInstanceSnapshot { ComponentInstanceSnapshot { instance_id: format!("island.{component_id}"), component_id: component_id.to_string(), monitor_id: String::new(), projection_monitor_id: None, projection_bounds: None, bounds: WorkspaceRect { left: 0.0, top: 0.0, width: 0.0, height: 0.0 }, state_version: 1, state: json!({}) } }

/// 创建不影响其他实例的插件加载失败快照。
fn failed_registration(instance: &ComponentInstanceSnapshot, message: &str) -> ComponentRegistrationSnapshot { ComponentRegistrationSnapshot { instance_id: instance.instance_id.clone(), component_id: instance.component_id.clone(), entry: None, authorized_capabilities: Vec::new(), status: ComponentLoadStatus::Failed, error: Some(message.to_string()) } }

/// 当前选中的主题清单：未选主题、已停用或清单缺失时为空。
pub(crate) fn active_theme_manifest<'a>(preferences: &crate::contracts::settings::ApplicationPreferences, manifests: &'a [ComponentManifest]) -> Option<&'a ComponentManifest>
{
    let id = preferences.theme_plugin_id.as_deref()?; // 内置主题不需要额外清单。
    if preferences.disabled_plugins.iter().any(|item| item == id)
    {
        return None;
    }
    manifests.iter().find(|manifest| manifest.id == id)
}

#[cfg(test)]
#[path = "mod.test.rs"]
mod tests;

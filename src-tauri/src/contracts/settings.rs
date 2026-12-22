use serde::{Deserialize, Serialize};

/// 格子表面与相邻格子空白分别使用 DIP 表达。
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GridPreferences
{
    pub width: u16,      // 单个格子宽度。
    pub height: u16,     // 单个格子高度。
    pub column_gap: u16, // 列间空白。
    pub row_gap: u16,    // 行间空白。
}

/// 沿用桌面 78 × 98 的网格步进。
impl Default for GridPreferences
{
    /// 创建默认桌面格子尺寸与间距。
    fn default() -> Self { Self { width: 68, height: 90, column_gap: 10, row_gap: 8 } }
}

/// 前后端共用的网格输入范围。
impl GridPreferences
{
    /// 限制尺寸以保证图像、两行名称及安全容量。
    pub fn validate(&self) -> Result<(), String>
    {
        if !(64..=160).contains(&self.width) || !(90..=180).contains(&self.height) || self.column_gap > 48 || self.row_gap > 48
        {
            return Err("网格宽度须为 64–160，高度须为 90–180，间距须为 0–48 DIP".to_string());
        }
        Ok(())
    }
}

/// 界面和桌面分别选择的深浅模式。
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ApplicationTheme
{
    #[default]
    System,
    Light,
    Dark,
}

/// 桌面网格独立保存的主题与强调色。
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DesktopAppearance
{
    pub theme: ApplicationTheme,        // 桌面深浅模式。
    pub accent_color: String,           // 桌面自定义强调色。
    pub use_windows_accent_color: bool, // 桌面是否使用 Windows 强调色。
}

/// 桌面主题缺省时跟随系统，使用默认蓝色且关闭系统强调色。
impl Default for DesktopAppearance
{
    /// 创建独立于界面主题的桌面默认值。
    fn default() -> Self { Self { theme: ApplicationTheme::System, accent_color: "#2563eb".to_string(), use_windows_accent_color: false } }
}

/// 三组外观的控制方式：联动以顶层界面字段为准，分开时三组各自保存。
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum AppearanceMode
{
    #[default]
    Separate,
    Linked,
}

impl AppearanceMode
{
    /// 默认值不落盘：旧配置继续保持没有该字段，直到用户切到联动。
    pub fn is_separate(&self) -> bool { matches!(self, Self::Separate) }
}

/// 浮岛独立保存的主题与强调色；缺失时读取桌面外观，兼容旧配置。
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct IslandAppearance
{
    pub theme: ApplicationTheme,        // 浮岛深浅模式。
    pub accent_color: String,           // 浮岛自定义强调色。
    pub use_windows_accent_color: bool, // 浮岛是否使用 Windows 强调色。
}

impl Default for IslandAppearance
{
    /// 与桌面默认外观一致，避免新建岛外观时出现空颜色。
    fn default() -> Self { Self { theme: ApplicationTheme::System, accent_color: "#2563eb".to_string(), use_windows_accent_color: false } }
}

/// 选择主题前保存的用户外观值，系统强调色开关不参与覆盖。
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ThemeBaseline
{
    pub accent_color: String,         // 界面自定义强调色。
    pub desktop_accent_color: String, // 桌面自定义强调色。
    pub corner_radius: u8,            // 表面圆角。
    #[serde(default = "default_island_radius")]
    pub island_radius: u8, // 岛展开卡圆角。
    pub font_family: String,          // 白名单字体。
    pub font_size: u8,                // 正文字号。
}

/// 原子保存的用户界面与项目打开偏好；含 f64 偏移，故只有 PartialEq。
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ApplicationPreferences
{
    pub config_directory: String,              // 下次启动使用的配置目录，支持 %APPDATA% 前缀。
    pub plugin_directory: String,              // 非空时固定插件目录；空值使用可执行文件同级 plugin。
    pub theme: ApplicationTheme,               // 当前用户选择的应用主题。
    pub theme_plugin_id: Option<String>,       // 当前主题插件，缺省使用内置主题。
    pub theme_baseline: Option<ThemeBaseline>, // 主题覆盖前的用户外观原值。
    pub desktop_appearance: DesktopAppearance, // 桌面独立主题，缺失时使用默认值。
    #[serde(default, skip_serializing_if = "AppearanceMode::is_separate")]
    pub appearance_mode: AppearanceMode, // 三组外观联动或分开；默认分开，默认值不落盘。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub island_appearance: Option<IslandAppearance>, // 浮岛独立外观；None 表示旧配置，读取时回落桌面且不写回。
    pub double_click_to_open: bool,            // 是否要求双击打开桌面项目。
    pub accent_color: String,                  // 应用界面与自绘菜单的十六进制主题色。
    pub use_windows_accent_color: bool,        // 使用 Windows 强调色，保留自定义颜色。
    pub corner_radius: u8,                     // 表面圆角的 DIP 大小。
    pub font_family: String,                   // 用户选择的界面字体族。
    pub font_size: u8,                         // 普通界面文字的 DIP 字号。
    pub desktop_grid: GridPreferences,         // 未归类桌面格子尺寸与间距。
    pub fence_grid: GridPreferences,           // 围栏平铺格子尺寸与间距。
    pub clock_enabled: bool,                   // 本地时间格子显隐，隐藏不删除布局。
    pub weather_enabled: bool,                 // 天气格子显隐偏好，独立于凭据状态。
    pub music_enabled: bool,                   // 音乐控制显隐，默认关闭且保留布局。
    pub collect_enabled: bool,                 // 收集箱格子显隐。
    pub collect_auto_save_on_exit: bool,       // 编辑窗退出时自动保存。
    pub collect_file_import_mode: String,      // 文件收入方式：copy、move 或 link，作用于所有普通文件与文档插图。
    pub collect_file_copy_move_limit_bytes: u64, // 收集箱文件复制/移动大小限制（字节）；超限改为只保存链接，0 表示不限制。
    pub collect_image_preview_width: u16,      // 列表图片宽度，单位 DIP。
    pub music_show_source: bool,               // 音乐控制显示媒体来源。
    pub music_lyrics_enabled: bool,            // 音乐控制显示歌词，默认开启。
    pub music_spectrum_enabled: bool,          // 音乐控制显示实时频谱，默认关闭。
    pub music_spectrum_device: String,         // 频谱采集设备标识，空字符串表示跟随系统默认。
    pub music_spectrum_bars: u8,               // 频谱段数。
    pub music_spectrum_fps: u8,                // 频谱刷新帧率。
    pub clock_hour12: bool,                    // 本地时间使用十二小时制。
    pub clock_show_seconds: bool,              // 本地时间显示秒数。
    pub debug_enabled: bool,                   // Debug 构建中的测试格子显隐。
    pub debug_show_details: bool,              // 测试格子是否显示详细宿主字段。
    pub component_snap: bool,                  // 功能格子拖动与缩放时边缘对齐。
    pub follow_system_reduced_motion: bool,    // 是否由 Windows 减少动态效果决定实际动画状态。
    pub interface_animations: bool,            // 不跟随系统时使用的界面动画偏好。
    pub folder_portal_enabled: bool,           // 文件夹门户功能入口显隐。
    pub pause_on_fullscreen: bool,             // 前台全屏或最大化覆盖本屏时暂停刷新。
    pub pause_on_focus: bool,                  // 外部应用获得焦点时暂停全部桌面刷新。
    pub island_radius: u8,                     // 岛展开卡圆角，独立于界面圆角。
    pub island_form: String,                   // 岛形态：capsule 胶囊（离边 6px）或 notch 刘海。
    pub island_enabled: bool,                  // 岛总开关，关闭时隐藏并保留窗口，退出时释放。
    pub island_edge: String,                   // 岛贴边方向，空字符串按顶部处理，偏移为 0 时居中。
    pub island_offset: f64,                    // 沿贴边方向的偏移，单位 DIP。
    #[serde(default = "default_true")]
    pub island_hide_on_screenshot: bool,       // 发布版截图时隐藏岛。
    pub island_hide_on_fullscreen: bool,       // 前台全屏时隐藏岛。
    #[serde(default, deserialize_with = "deserialize_island_anchor_visible")]
    pub island_anchor_visible: std::collections::BTreeMap<String, bool>, // 逐功能「上浮岛显示」开关：键只允许 music、message、plugin，缺字段按空映射，前端逐项默认显示。
    #[serde(default, deserialize_with = "deserialize_island_plugin_anchor_visible")]
    pub island_plugin_anchor_visible: std::collections::BTreeMap<String, bool>, // 逐插件卡锚点显示：键为 plugin.* 组件标识，缺省显示；映射非空时旧全局 plugin 键不再参与判定。
    #[serde(default = "default_true")]
    pub island_message_card_visible: bool, // 消息通知展开卡是否显示，缺省显示。
    #[serde(default)]
    pub island_message_card_initialized: bool, // 消息卡是否已完成首次排序插入；缺省未初始化，避免把「旧配置没有该项」当成用户关闭。
    #[serde(default, deserialize_with = "deserialize_island_card_order")]
    pub island_card_order: Vec<String>, // 已启用岛卡及其展开态排列顺序。
    #[serde(default)]
    pub island_weather_source: String, // 浮岛天气卡选择的来源，空串表示尚未选择。
    #[serde(default)]
    pub island_weather_city_id: String, // 浮岛天气卡选择的城市标识，空串表示尚未选择。
    #[serde(default, deserialize_with = "deserialize_island_card_collapsed")]
    pub island_card_collapsed: std::collections::BTreeMap<String, bool>, // 当前处于收起态的岛卡；只在记忆开启的卡片上写入。
    #[serde(default, deserialize_with = "deserialize_island_card_collapse_memory")]
    pub island_card_collapse_memory: std::collections::BTreeMap<String, bool>, // 逐卡「记忆收起状态」开关，缺失视为开启。
    #[serde(default, deserialize_with = "deserialize_island_card_default_collapsed")]
    pub island_card_default_collapsed: std::collections::BTreeMap<String, bool>, // 逐卡「默认收起」开关：没有记忆状态时以此为准，缺省不收起。
    #[serde(default = "default_island_collect_collapsed_count")]
    pub island_collect_collapsed_count: u8, // 收集箱收起时显示的最近条目数。
    #[serde(default = "default_true")]
    pub island_collect_collapsed_default: bool, // 收集箱默认收起；没有记忆状态时以此为准。
    #[serde(default, deserialize_with = "deserialize_disabled_plugins")]
    pub disabled_plugins: Vec<String>, // 宿主停用的插件标识，不属于插件自己的设置文件。
    #[serde(default, deserialize_with = "deserialize_ui_params")]
    pub ui_params: std::collections::BTreeMap<String, f32>, // 界面参数的设置层：扁平 dotted-key（与主题 ui 同一格式）；优先级 默认值 < 设置值 < 主题值 < 本地参数。
}

/// 岛展开卡默认圆角，偏好与主题基线共用。
fn default_island_radius() -> u8 { 12 }

/// 收集箱收起时默认显示的最近条目数。
fn default_island_collect_collapsed_count() -> u8 { 3 }

/// 缺省为真的开关字段只用于「记忆收起状态」这类默认开启项。
fn default_true() -> bool { true }

/// 首次启动跟随系统，并沿用现有双击打开行为。
impl Default for ApplicationPreferences
{
    /// 创建首次启动的应用偏好，音乐默认关闭。
    fn default() -> Self
    {
        Self {
            theme: ApplicationTheme::System,
            theme_plugin_id: None,
            theme_baseline: None,
            desktop_appearance: DesktopAppearance::default(),
            appearance_mode: AppearanceMode::Separate,
            island_appearance: None,
            config_directory: r"%APPDATA%\TIAmo\DesktopTools".to_string(),
            plugin_directory: String::new(),
            double_click_to_open: true,
            accent_color: "#2563eb".to_string(),
            use_windows_accent_color: false,
            corner_radius: 6,
            font_family: "Segoe UI Variable".to_string(),
            font_size: 13,
            desktop_grid: GridPreferences::default(),
            fence_grid: GridPreferences { column_gap: 6, ..Default::default() },
            clock_enabled: true,
            weather_enabled: false,
            music_enabled: false,
            collect_enabled: true,
            collect_auto_save_on_exit: false,
            collect_file_import_mode: "copy".to_string(),
            collect_file_copy_move_limit_bytes: 32 * 1024 * 1024,
            collect_image_preview_width: 78,
            music_show_source: true,
            music_lyrics_enabled: true,
            music_spectrum_enabled: false,
            music_spectrum_device: String::new(),
            music_spectrum_bars: 32,
            music_spectrum_fps: 30,
            clock_hour12: false,
            clock_show_seconds: true,
            debug_enabled: true,
            debug_show_details: true,
            component_snap: true,
            follow_system_reduced_motion: true,
            interface_animations: true,
            folder_portal_enabled: true,
            pause_on_fullscreen: false,
            pause_on_focus: false,
            island_radius: default_island_radius(),
            island_form: "capsule".to_string(),
            island_enabled: false,
            island_edge: String::new(),
            island_offset: 0.0,
            island_hide_on_screenshot: true,
            island_hide_on_fullscreen: true,
            island_anchor_visible: std::collections::BTreeMap::new(),
            island_plugin_anchor_visible: std::collections::BTreeMap::new(),
            island_message_card_visible: true,
            island_message_card_initialized: false,
            island_card_order: Vec::new(),
            island_weather_source: String::new(),
            island_weather_city_id: String::new(),
            island_card_collapsed: std::collections::BTreeMap::new(),
            island_card_collapse_memory: std::collections::BTreeMap::new(),
            island_card_default_collapsed: std::collections::BTreeMap::new(),
            island_collect_collapsed_count: default_island_collect_collapsed_count(),
            island_collect_collapsed_default: true,
            disabled_plugins: Vec::new(),
            ui_params: std::collections::BTreeMap::new(),
        }
    }
}

/// 停用名单只保留带 plugin. 前缀的标识，去重后最多 64 条。
pub fn normalize_disabled_plugins(values: impl IntoIterator<Item = String>) -> Vec<String>
{
    let mut kept = Vec::new(); // 按首次出现顺序保留的合法标识。
    let mut seen = std::collections::HashSet::new(); // 已保留的标识。
    let mut dropped = 0u32; // 非法、重复或超出上限的条数。
    for plugin_id in values
    {
        let valid = plugin_id.starts_with("plugin.") && plugin_id.len() > "plugin.".len(); // 空名称不算插件标识。
        if !valid || !seen.insert(plugin_id.clone()) || kept.len() >= 64
        {
            dropped += 1;
            continue;
        }
        kept.push(plugin_id);
    }
    if dropped > 0
    {
        crate::log_warn!("插件停用：已丢弃 {dropped} 条非法、重复或超出上限的标识");
    }
    kept
}

/// 缺失字段走默认空列表；出现的非法条目在反序列化时丢弃。
fn deserialize_disabled_plugins<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(normalize_disabled_plugins(Vec::<String>::deserialize(deserializer)?))
}

/// 设置层界面参数上限：与主题 ui 同一扁平键格式，超出的条目丢弃。
pub const UI_PARAMS_LIMIT: usize = 128;

/// 界面参数键格式：字母（含 camelCase 属性）、数字、点、连字符（与主题 `ui` 段、本地覆盖同一格式）。
fn is_ui_param_key(key: &str) -> bool { !key.is_empty() && key.len() <= 128 && key.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'.' || byte == b'-') }

/// 设置层界面参数：非法键与非有限值丢弃并记日志，最多 [`UI_PARAMS_LIMIT`] 条。
pub fn normalize_ui_params(values: impl IntoIterator<Item = (String, f32)>) -> std::collections::BTreeMap<String, f32>
{
    let mut kept = std::collections::BTreeMap::new();
    let mut dropped = 0u32;
    for (key, value) in values
    {
        if !is_ui_param_key(&key) || !value.is_finite() || kept.len() >= UI_PARAMS_LIMIT
        {
            dropped += 1;
            continue;
        }
        kept.insert(key, value);
    }
    if dropped > 0
    {
        crate::log_warn!("界面参数：设置层已丢弃 {dropped} 条非法或超出上限的条目");
    }
    kept
}

/// 缺失字段按空映射；值只接受数值，非法条目在反序列化时丢弃。
fn deserialize_ui_params<'de, D>(deserializer: D) -> Result<std::collections::BTreeMap<String, f32>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = std::collections::BTreeMap::<String, serde_json::Value>::deserialize(deserializer)?;
    let mut values = Vec::new();
    for (key, value) in raw
    {
        if let serde_json::Value::Number(number) = value
            && let Some(parsed) = number.as_f64()
        {
            values.push((key, parsed as f32));
        }
    }
    Ok(normalize_ui_params(values))
}

/// 岛卡只保留带 official. 或 plugin. 前缀的非空标识，去重后最多 32 条。
pub fn normalize_island_card_order(values: impl IntoIterator<Item = String>) -> Vec<String>
{
    let mut kept = Vec::new(); // 按首次出现顺序保留的合法标识。
    let mut seen = std::collections::HashSet::new(); // 已保留的标识。
    let mut dropped = 0u32; // 非法、重复或超出上限的条数。
    for card_id in values
    {
        let valid = ["official.", "plugin."].iter().any(|prefix| card_id.starts_with(prefix) && card_id.len() > prefix.len()); // 前缀后必须有名称。
        if !valid || !seen.insert(card_id.clone()) || kept.len() >= 32
        {
            dropped += 1;
            continue;
        }
        kept.push(card_id);
    }
    if dropped > 0
    {
        crate::log_warn!("岛卡顺序：已丢弃 {dropped} 条非法、重复或超出上限的标识");
    }
    kept
}

/// 缺失字段走默认空列表；出现的非法岛卡在反序列化时丢弃。
fn deserialize_island_card_order<'de, D>(deserializer: D) -> Result<Vec<String>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(normalize_island_card_order(Vec::<String>::deserialize(deserializer)?))
}

/// 收起态与记忆开关共用同一条岛卡标识边界：official. 或 plugin. 前缀，去重后最多 32 项。
pub fn normalize_island_card_flags(values: impl IntoIterator<Item = (String, bool)>) -> std::collections::BTreeMap<String, bool>
{
    let mut kept = std::collections::BTreeMap::new(); // 只保留合法岛卡标识。
    for (card_id, value) in values
    {
        let valid = ["official.", "plugin."].iter().any(|prefix| card_id.starts_with(prefix) && card_id.len() > prefix.len()); // 前缀后必须有名称。
        if !valid || kept.len() >= 32
        {
            continue;
        }
        kept.insert(card_id, value);
    }
    kept
}

/// 缺失字段走默认空表；出现的非法岛卡在反序列化时丢弃。
fn deserialize_island_card_collapsed<'de, D>(deserializer: D) -> Result<std::collections::BTreeMap<String, bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(normalize_island_card_flags(std::collections::BTreeMap::<String, bool>::deserialize(deserializer)?.into_iter()))
}

/// 记忆开关与收起态共用同一份标识边界。
fn deserialize_island_card_collapse_memory<'de, D>(deserializer: D) -> Result<std::collections::BTreeMap<String, bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    Ok(normalize_island_card_flags(std::collections::BTreeMap::<String, bool>::deserialize(deserializer)?.into_iter()))
}

/// 默认收起：显式 null 或混合非布尔值都逐项丢弃，不整体失败（与前端 parseIslandCardFlags 口径一致，t103）。
fn deserialize_island_card_default_collapsed<'de, D>(deserializer: D) -> Result<std::collections::BTreeMap<String, bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let value = serde_json::Value::deserialize(deserializer).unwrap_or(serde_json::Value::Null); // 任意合法 JSON 都收，非法值下面逐项过滤。
    let mut kept = std::collections::BTreeMap::new();
    if let Some(object) = value.as_object()
    {
        for (key, flag) in object
        {
            if let Some(flag) = flag.as_bool()
            {
                kept.insert(key.clone(), flag);
            } // 非布尔项丢弃，不连累其它卡片。
        }
    }
    Ok(normalize_island_card_flags(kept.into_iter()))
}

/// 浮岛锚点显隐严格校验：键只接受 music、message、plugin，值必须为布尔；未知键与非布尔值直接报错，不静默丢弃。
fn deserialize_island_anchor_visible<'de, D>(deserializer: D) -> Result<std::collections::BTreeMap<String, bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let visible = std::collections::BTreeMap::<String, bool>::deserialize(deserializer)?; // 非布尔值由 serde 原生按布尔边界报错。
    for key in visible.keys()
    {
        if !matches!(key.as_str(), "music" | "message" | "plugin")
        {
            return Err(serde::de::Error::custom(format!("浮岛锚点显隐键无效：{key}")));
        }
    }
    Ok(visible)
}

/// 逐插件锚点开关的数量上限。
pub const ISLAND_PLUGIN_ANCHOR_LIMIT: usize = 64;

/// 逐插件锚点开关：键必须是 `plugin.` 开头的合法组件标识，值必须为布尔，最多 64 项。
///
/// 未注册但格式合法的插件键保留在映射里，由渲染侧按当前清单忽略（不生效），
/// 这样插件临时未加载时不会丢失用户选择；格式非法、非布尔或超过上限都直接报错。
fn deserialize_island_plugin_anchor_visible<'de, D>(deserializer: D) -> Result<std::collections::BTreeMap<String, bool>, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let visible = std::collections::BTreeMap::<String, bool>::deserialize(deserializer)?; // 非布尔值由 serde 原生报错。
    if visible.len() > ISLAND_PLUGIN_ANCHOR_LIMIT
    {
        return Err(serde::de::Error::custom(format!("逐插件锚点开关最多 {ISLAND_PLUGIN_ANCHOR_LIMIT} 项")));
    }
    for component_id in visible.keys()
    {
        if !is_plugin_component_id(component_id)
        {
            return Err(serde::de::Error::custom(format!("逐插件锚点开关键无效：{component_id}")));
        }
    }
    Ok(visible)
}

/// 插件组件标识：`plugin.` 前缀 + 小写字母、数字、点与连字符，总长不超过 128。
pub fn is_plugin_component_id(value: &str) -> bool
{
    let Some(name) = value.strip_prefix("plugin.")
    else
    {
        return false;
    };
    !name.is_empty() && value.len() <= 128 && value.chars().all(|character| character.is_ascii_lowercase() || character.is_ascii_digit() || matches!(character, '.' | '-'))
}

/// 单张插件卡的锚点是否显示。
///
/// 逐卡映射是唯一生效来源：映射里没有该组件时按缺省显示。
/// 旧的全局 `islandAnchorVisible.plugin` 只做旧配置解析兼容，不再参与判定（与前端一致）。
pub fn island_plugin_anchor_visible(preferences: &ApplicationPreferences, component_id: &str) -> bool { preferences.island_plugin_anchor_visible.get(component_id).copied().unwrap_or(true) }

/// 字体族名只做字形名边界校验：内置系统字体和插件自带字体共用这条规则。
pub fn is_font_family_name(value: &str) -> bool { !value.is_empty() && value.len() <= 64 && value.trim() == value && !value.chars().any(|character| character.is_control() || matches!(character, ';' | '{' | '}' | '(' | ')' | '\'' | '"' | '\\')) }

/// 单个主题色的统一边界；当前外观与基线共用。
fn validate_accent(color: &str) -> Result<(), String>
{
    if color.len() != 7 || !color.starts_with('#') || !color.as_bytes()[1..].iter().all(u8::is_ascii_hexdigit)
    {
        return Err("主题色必须为 #RRGGBB 格式".to_string());
    }
    Ok(())
}

/// 当前外观与基线使用相同的颜色、字体和尺寸边界。
fn validate_appearance(accent: &str, desktop_accent: &str, radius: u8, island_radius: u8, font: &str, size: u8) -> Result<(), String>
{
    for color in [accent, desktop_accent]
    {
        validate_accent(color)?;
    }
    if radius > 12
    {
        return Err("圆角必须介于 0 和 12 之间".to_string());
    }
    if island_radius > 16
    {
        return Err("岛圆角必须介于 0 和 16 之间".to_string());
    }
    if !(12..=18).contains(&size)
    {
        return Err("字号必须介于 12 和 18 之间".to_string());
    }
    if !is_font_family_name(font)
    {
        return Err("不支持的界面字体".to_string());
    }
    Ok(())
}

/// 校验配置文件和命令输入共用的外观边界。
impl ApplicationPreferences
{
    /// 当前生效的桌面外观：联动时以顶层界面字段为准，分开时用桌面组。
    pub fn resolved_desktop_appearance(&self) -> DesktopAppearance
    {
        match self.appearance_mode
        {
            AppearanceMode::Linked => DesktopAppearance { theme: self.theme, accent_color: self.accent_color.clone(), use_windows_accent_color: self.use_windows_accent_color },
            AppearanceMode::Separate => self.desktop_appearance.clone(),
        }
    }

    /// 当前生效的浮岛外观：联动取顶层；分开时缺失的旧配置回落桌面组。
    pub fn resolved_island_appearance(&self) -> IslandAppearance
    {
        match self.appearance_mode
        {
            AppearanceMode::Linked => IslandAppearance { theme: self.theme, accent_color: self.accent_color.clone(), use_windows_accent_color: self.use_windows_accent_color },
            AppearanceMode::Separate => self.island_appearance.clone().unwrap_or_else(|| {
                let desktop = &self.desktop_appearance;
                IslandAppearance { theme: desktop.theme, accent_color: desktop.accent_color.clone(), use_windows_accent_color: desktop.use_windows_accent_color }
            }),
        }
    }

    /// 联动时把顶层界面外观写回桌面与浮岛；分开时保留三组原值。先归一化再校验/落盘。
    pub fn normalize_appearance_mode(&mut self)
    {
        if self.appearance_mode != AppearanceMode::Linked
        {
            return;
        }
        self.desktop_appearance = DesktopAppearance { theme: self.theme, accent_color: self.accent_color.clone(), use_windows_accent_color: self.use_windows_accent_color };
        self.island_appearance = Some(IslandAppearance { theme: self.theme, accent_color: self.accent_color.clone(), use_windows_accent_color: self.use_windows_accent_color });
    }

    /// 拒绝无效颜色、越界数值及不能安全应用的字体。
    pub fn validate(&self) -> Result<(), String>
    {
        for (label, value) in [("配置目录", &self.config_directory), ("插件目录", &self.plugin_directory)]
        {
            let directory = value.trim(); // 契约只校验文本，不读取当前用户环境。
            if label == "插件目录" && directory.is_empty()
            {
                continue;
            }
            let suffix = if directory.get(..9).is_some_and(|prefix| prefix.eq_ignore_ascii_case("%APPDATA%"))
            {
                &directory[9..]
            }
            else
            {
                directory
            }; // 只允许约定的变量前缀。
            if directory.is_empty() || suffix.contains(['%', '\0', '*', '?', '"', '<', '>', '|'])
            {
                return Err(format!("{label}不能为空，且不能包含未知变量或特殊字符"));
            }
        }
        if !matches!(self.collect_file_import_mode.as_str(), "copy" | "move" | "link")
        {
            return Err("文件收入方式无效".to_string());
        }
        self.desktop_grid.validate()?;
        if !(48..=156).contains(&self.collect_image_preview_width)
        {
            return Err("图片预览宽度必须为 48 到 156 DIP 的整数".into());
        }
        // 与前端 settings.ts 的 1–10 同一条范围：后端过去接受 0 与 11 以上，前端解析随即抛错、设置页整页失败。
        if !(1..=10).contains(&self.island_collect_collapsed_count)
        {
            return Err("收集箱收起条数必须为 1 到 10 之间的整数".to_string());
        }
        self.fence_grid.validate()?;
        validate_appearance(&self.accent_color, &self.desktop_appearance.accent_color, self.corner_radius, self.island_radius, &self.font_family, self.font_size)?;
        if let Some(island) = &self.island_appearance
        {
            validate_accent(&island.accent_color)?; // 分开时岛色独立校验；联动会被归一化覆盖。
        }
        if self.theme_plugin_id.as_ref().is_some_and(|id| id.trim().is_empty())
        {
            return Err("主题插件标识无效".to_string());
        }
        if let Some(baseline) = &self.theme_baseline
        {
            validate_appearance(&baseline.accent_color, &baseline.desktop_accent_color, baseline.corner_radius, baseline.island_radius, &baseline.font_family, baseline.font_size)?;
        }
        if !matches!(self.island_form.as_str(), "capsule" | "notch")
        {
            return Err("岛形态必须为 capsule 或 notch".to_string());
        }
        if !matches!(self.island_edge.as_str(), "" | "top" | "bottom" | "left" | "right")
        {
            return Err("岛贴边方向必须为空或 top、bottom、left、right".to_string());
        }
        if !self.island_offset.is_finite()
        {
            return Err("岛偏移必须为有限的 DIP 数值".to_string());
        }
        if !matches!(self.island_weather_source.as_str(), "" | "qweather" | "foreca")
        {
            return Err("浮岛天气来源必须为空、qweather 或 foreca".to_string());
        }
        if self.island_weather_city_id.len() > 1024 || self.island_weather_city_id.chars().any(char::is_control)
        {
            return Err("浮岛天气城市标识无效".to_string());
        }
        if !self.island_weather_city_id.is_empty() && self.island_weather_source.is_empty()
        {
            return Err("浮岛天气城市必须同时选择来源".to_string());
        }
        if !(16..=64).contains(&self.music_spectrum_bars)
        {
            return Err("频谱段数必须为 16 到 64 之间的整数".to_string());
        }
        if !(15..=60).contains(&self.music_spectrum_fps)
        {
            return Err("频谱帧率必须为 15 到 60 之间的整数".to_string());
        }
        if self.ui_params.len() > UI_PARAMS_LIMIT
        {
            return Err(format!("界面参数最多 {UI_PARAMS_LIMIT} 条"));
        }
        for (key, value) in &self.ui_params
        {
            if !is_ui_param_key(key)
            {
                return Err(format!("界面参数键无效：{key}"));
            }
            if !value.is_finite()
            {
                return Err(format!("界面参数值必须是有限数值：{key}"));
            }
        }
        Ok(())
    }
}

/// 设置窗口读取的完整权威状态。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SettingsSnapshot
{
    pub preferences: ApplicationPreferences, // 已持久化的用户偏好。
    pub autostart: bool,                     // 当前 Windows 注册项是否启用本程序。
    pub version: String,                     // Cargo 构建产生的应用版本。
    pub debug_build: bool,                   // Rust 构建模式决定测试功能可用性。
}

#[cfg(test)]
mod island_tests
{
    use super::ApplicationPreferences;

    /// 旧配置直接使用岛默认值，camelCase 字段往返不丢失。
    #[test]
    fn island_preferences_defaults_and_roundtrip()
    {
        let defaults: ApplicationPreferences = serde_json::from_str("{}").unwrap(); // 缺少岛字段的旧配置。
        assert_eq!(defaults.island_radius, 12);
        assert_eq!(defaults.island_form, "capsule");
        assert!(!defaults.island_enabled);
        assert_eq!(defaults.island_edge, "");
        assert_eq!(defaults.island_offset, 0.0);
        assert!(defaults.island_hide_on_fullscreen);
        assert!(defaults.island_anchor_visible.is_empty()); // 旧配置缺字段时锚点显隐按空映射读取。
        assert!(defaults.island_card_order.is_empty());
        assert!(defaults.island_weather_source.is_empty());
        assert!(defaults.island_weather_city_id.is_empty());
        assert!(defaults.validate().is_ok());
        let selected = ApplicationPreferences { island_radius: 16, island_form: "notch".into(), island_enabled: true, island_edge: "left".into(), island_offset: -12.5, island_hide_on_fullscreen: false, island_card_order: vec!["official.music".into(), "plugin.clock".into()], island_weather_source: "qweather".into(), island_weather_city_id: "101010100".into(), ..defaults }; // 非默认岛偏好。
        let value = serde_json::to_value(&selected).unwrap(); // 实际持久化字段名。
        assert_eq!(value["islandRadius"], 16);
        assert_eq!(value["islandForm"], "notch");
        assert_eq!(value["islandEnabled"], true);
        assert_eq!(value["islandEdge"], "left");
        assert_eq!(value["islandOffset"], -12.5);
        assert_eq!(value["islandHideOnFullscreen"], false);
        assert_eq!(value["islandCardOrder"], serde_json::json!(["official.music", "plugin.clock"]));
        assert_eq!(value["islandWeatherSource"], "qweather");
        assert_eq!(value["islandWeatherCityId"], "101010100");
        assert_eq!(serde_json::from_value::<ApplicationPreferences>(value).unwrap(), selected);
    }

    /// 消息卡偏好：缺省可见且未初始化，往返保真，非布尔值直接报错。
    #[test]
    fn island_message_card_preferences_default_roundtrip_and_type_boundary()
    {
        let defaults: ApplicationPreferences = serde_json::from_str("{}").unwrap();
        assert!(defaults.island_message_card_visible, "缺省显示消息卡");
        assert!(!defaults.island_message_card_initialized, "缺省未初始化");
        let selected = ApplicationPreferences { island_message_card_visible: false, island_message_card_initialized: true, ..defaults };
        let value = serde_json::to_value(&selected).unwrap();
        assert_eq!(value["islandMessageCardVisible"], false);
        assert_eq!(value["islandMessageCardInitialized"], true);
        assert_eq!(serde_json::from_value::<ApplicationPreferences>(value).unwrap(), selected);
        for broken in [serde_json::json!({ "islandMessageCardVisible": "false" }), serde_json::json!({ "islandMessageCardVisible": 0 }), serde_json::json!({ "islandMessageCardInitialized": "yes" }), serde_json::json!({ "islandMessageCardInitialized": null })]
        {
            assert!(serde_json::from_value::<ApplicationPreferences>(broken.clone()).is_err(), "{broken} 必须拒绝");
        }
    }

    /// 逐插件锚点开关：缺省显示、合法写入往返、未知插件键保留但不生效。
    #[test]
    fn island_plugin_anchor_visible_defaults_and_roundtrip()
    {
        let defaults: ApplicationPreferences = serde_json::from_str("{}").unwrap();
        assert!(defaults.island_plugin_anchor_visible.is_empty(), "旧配置缺字段按空映射读取");
        assert!(super::island_plugin_anchor_visible(&defaults, "plugin.dsh-status"), "缺省显示");
        let selected: ApplicationPreferences = serde_json::from_value(serde_json::json!({ "islandPluginAnchorVisible": { "plugin.dsh-status": false, "plugin.not-installed": true } })).unwrap();
        assert_eq!(selected.island_plugin_anchor_visible, std::collections::BTreeMap::from([("plugin.dsh-status".into(), false), ("plugin.not-installed".into(), true)]));
        assert!(!super::island_plugin_anchor_visible(&selected, "plugin.dsh-status"), "逐卡关闭生效");
        assert!(super::island_plugin_anchor_visible(&selected, "plugin.not-installed"), "未知插件键保留但不改变缺省");
        assert!(super::island_plugin_anchor_visible(&selected, "plugin.other"), "映射里没有的组件按缺省显示");
        let value = serde_json::to_value(&selected).unwrap();
        assert_eq!(value["islandPluginAnchorVisible"], serde_json::json!({ "plugin.dsh-status": false, "plugin.not-installed": true }));
        assert_eq!(serde_json::from_value::<ApplicationPreferences>(value).unwrap(), selected);
    }

    /// 逐插件锚点开关严格校验：非法键、非布尔值与超过 64 项都报错。
    #[test]
    fn island_plugin_anchor_visible_rejects_invalid_entries()
    {
        for key in ["dsh-status", "official.clock", "plugin.", "plugin.DSH", "plugin.a b", &"plugin.".to_string().chars().chain("x".repeat(130).chars()).collect::<String>()]
        {
            let mut map = serde_json::Map::new();
            map.insert(key.to_string(), serde_json::json!(true));
            assert!(serde_json::from_value::<ApplicationPreferences>(serde_json::json!({ "islandPluginAnchorVisible": map })).is_err(), "{key:?} 应被拒绝");
        }
        for bad in [serde_json::json!(1), serde_json::json!("false"), serde_json::json!(null)]
        {
            assert!(serde_json::from_value::<ApplicationPreferences>(serde_json::json!({ "islandPluginAnchorVisible": { "plugin.dsh": bad } })).is_err());
        }
        let within = (0..super::ISLAND_PLUGIN_ANCHOR_LIMIT).map(|index| (format!("plugin.card-{index}"), serde_json::json!(true))).collect::<serde_json::Map<_, _>>();
        assert!(serde_json::from_value::<ApplicationPreferences>(serde_json::json!({ "islandPluginAnchorVisible": within })).is_ok(), "上限内合法");
        let over = (0..=super::ISLAND_PLUGIN_ANCHOR_LIMIT).map(|index| (format!("plugin.card-{index}"), serde_json::json!(true))).collect::<serde_json::Map<_, _>>();
        assert!(serde_json::from_value::<ApplicationPreferences>(serde_json::json!({ "islandPluginAnchorVisible": over })).is_err(), "超过 64 项必须拒绝");
    }

    /// 旧全局 plugin 键只做解析兼容，不再参与判定；逐卡映射是唯一来源（与前端一致）。
    #[test]
    fn legacy_global_plugin_anchor_never_applies()
    {
        let legacy: ApplicationPreferences = serde_json::from_value(serde_json::json!({ "islandAnchorVisible": { "plugin": false } })).unwrap();
        assert!(super::island_plugin_anchor_visible(&legacy, "plugin.dsh-status"), "旧全局键不再隐藏插件锚点");
        assert!(super::island_plugin_anchor_visible(&legacy, "plugin.other"), "缺项按显示");
        let mixed: ApplicationPreferences = serde_json::from_value(serde_json::json!({ "islandAnchorVisible": { "plugin": true }, "islandPluginAnchorVisible": { "plugin.dsh-status": false } })).unwrap();
        assert!(!super::island_plugin_anchor_visible(&mixed, "plugin.dsh-status"), "逐卡映射生效");
        assert!(super::island_plugin_anchor_visible(&mixed, "plugin.other"), "映射里没有的组件按显示");
    }

    /// 锚点显隐严格校验：缺字段与空对象按空映射读取，键只接受约定三值，非布尔值与未知键直接报错。
    #[test]
    fn island_anchor_visible_is_strict_map()
    {
        let legacy: ApplicationPreferences = serde_json::from_str("{}").unwrap(); // 缺字段的旧配置仍可解析。
        assert!(legacy.island_anchor_visible.is_empty());
        let selected: ApplicationPreferences = serde_json::from_value(serde_json::json!({ "islandAnchorVisible": {"music": true, "message": false, "plugin": true} })).unwrap();
        assert_eq!(selected.island_anchor_visible, std::collections::BTreeMap::from([("music".into(), true), ("message".into(), false), ("plugin".into(), true)]));
        let value = serde_json::to_value(&selected).unwrap(); // 序列化字段名与内容按 camelCase 保留。
        assert_eq!(value["islandAnchorVisible"], serde_json::json!({"music": true, "message": false, "plugin": true}));
        assert_eq!(serde_json::from_value::<ApplicationPreferences>(value).unwrap(), selected);
        let empty: ApplicationPreferences = serde_json::from_value(serde_json::json!({ "islandAnchorVisible": {} })).unwrap(); // 空对象与缺字段等价。
        assert!(empty.island_anchor_visible.is_empty());
        for bad_value in [serde_json::json!(null), serde_json::json!(0), serde_json::json!(1), serde_json::json!("true"), serde_json::json!([])]
        {
            let mut broken = serde_json::json!({ "islandAnchorVisible": {"music": true, "message": true, "plugin": true} }); // 每种非布尔值单独验证。
            broken["islandAnchorVisible"]["music"] = bad_value;
            assert!(serde_json::from_value::<ApplicationPreferences>(broken).is_err());
        }
        for unknown_key in ["capsule", "weather", "Music", "music ", ""]
        {
            assert!(serde_json::from_value::<ApplicationPreferences>(serde_json::json!({ "islandAnchorVisible": { unknown_key: true } })).is_err());
        }
        let single: ApplicationPreferences = serde_json::from_value(serde_json::json!({ "islandAnchorVisible": {"message": false} })).unwrap(); // 只校验出现过的键，单键保存同样合法。
        assert_eq!(single.island_anchor_visible, std::collections::BTreeMap::from([("message".into(), false)]));
    }

    /// 方向严格限制为约定值，偏移不能是 NaN 或无穷。
    #[test]
    fn island_preferences_validate_edge_and_offset()
    {
        for radius in [0, 12, 16]
        {
            assert!(ApplicationPreferences { island_radius: radius, ..Default::default() }.validate().is_ok());
        }
        assert!(ApplicationPreferences { island_radius: 17, ..Default::default() }.validate().is_err());
        for invalid in [serde_json::json!(-1), serde_json::json!(1.5), serde_json::json!("12")]
        {
            assert!(serde_json::from_value::<ApplicationPreferences>(serde_json::json!({"islandRadius": invalid})).is_err());
        }
        for edge in ["", "top", "bottom", "left", "right"]
        {
            assert!(ApplicationPreferences { island_edge: edge.into(), ..Default::default() }.validate().is_ok());
        }
        for edge in ["center", "Top", " top", "right "]
        {
            assert!(ApplicationPreferences { island_edge: edge.into(), ..Default::default() }.validate().is_err());
        }
        for offset in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY]
        {
            assert!(ApplicationPreferences { island_offset: offset, ..Default::default() }.validate().is_err());
        }
        for offset in [-100.0, 0.0, 100.0]
        {
            assert!(ApplicationPreferences { island_offset: offset, ..Default::default() }.validate().is_ok());
        }
    }

    /// 岛形态只接受 capsule 与 notch，缺失配置回退胶囊。
    #[test]
    fn island_preferences_validate_form()
    {
        for form in ["capsule", "notch"]
        {
            assert!(ApplicationPreferences { island_form: form.into(), ..Default::default() }.validate().is_ok());
        }
        for form in ["", "Capsule", "notch ", "round"]
        {
            assert!(ApplicationPreferences { island_form: form.into(), ..Default::default() }.validate().is_err());
        }
        let parsed: ApplicationPreferences = serde_json::from_value(serde_json::json!({"islandForm": "round"})).unwrap(); // 字段反序列化不代校验，validate 统一收口。
        assert!(parsed.validate().is_err());
        let selected: ApplicationPreferences = serde_json::from_value(serde_json::json!({"islandForm": "notch"})).unwrap();
        assert_eq!(selected.island_form, "notch");
        assert!(selected.validate().is_ok());
    }

    /// 浮岛天气只接受已接入来源与有界城市标识，城市不能脱离来源单独保存。
    #[test]
    fn island_weather_binding_validates_source_and_city()
    {
        for source in ["", "qweather", "foreca"]
        {
            assert!(ApplicationPreferences { island_weather_source: source.into(), ..Default::default() }.validate().is_ok());
        }
        for source in ["Qweather", "owm", " qweather", "qweather "]
        {
            assert!(ApplicationPreferences { island_weather_source: source.into(), ..Default::default() }.validate().is_err());
        }
        assert!(ApplicationPreferences { island_weather_city_id: "city".into(), ..Default::default() }.validate().is_err()); // 没有来源不能只存城市。
        assert!(ApplicationPreferences { island_weather_source: "qweather".into(), island_weather_city_id: "city".into(), ..Default::default() }.validate().is_ok());
        assert!(ApplicationPreferences { island_weather_source: "qweather".into(), island_weather_city_id: "x".repeat(1025), ..Default::default() }.validate().is_err());
        assert!(ApplicationPreferences { island_weather_source: "qweather".into(), island_weather_city_id: "line\nbreak".into(), ..Default::default() }.validate().is_err());
        let parsed: ApplicationPreferences = serde_json::from_value(serde_json::json!({"islandWeatherSource": "foreca", "islandWeatherCityId": "abc"})).unwrap();
        assert!(parsed.validate().is_ok());
    }

    /// 反序列化去重并丢弃非法项，只保留首次出现的前 32 个岛卡。
    #[test]
    fn island_card_order_normalizes_and_caps()
    {
        let mut cards = vec!["official.music".to_string(), "plugin.clock".into(), "official.music".into(), "".into(), "official.".into(), "plugin.".into(), "other.card".into()]; // 含重复与非法标识。
        cards.extend((0..40).map(|index| format!("plugin.card{index}")));
        let parsed: ApplicationPreferences = serde_json::from_value(serde_json::json!({"islandCardOrder": cards})).unwrap(); // 走实际 deserialize_with 边界。
        let mut expected = vec!["official.music".to_string(), "plugin.clock".into()]; // 首次出现的顺序不变。
        expected.extend((0..30).map(|index| format!("plugin.card{index}")));
        assert_eq!(parsed.island_card_order, expected);
    }
}

#[cfg(test)]
mod music_tests
{
    use super::ApplicationPreferences;

    /// 主题字段缺省为空，基线通过保存值域校验且往返不丢字段。
    #[test]
    fn theme_preferences_roundtrip_and_validation()
    {
        let defaults: ApplicationPreferences = serde_json::from_str("{}").unwrap(); // 旧配置直接使用当前缺省值。
        assert!(defaults.theme_plugin_id.is_none() && defaults.theme_baseline.is_none());
        let mut value = serde_json::to_value(&defaults).unwrap(); // 持久化边界的实际 camelCase 载荷。
        assert!(value["themePluginId"].is_null() && value["themeBaseline"].is_null());
        value["themePluginId"] = serde_json::json!("plugin.missing");
        value["themeBaseline"] = serde_json::json!({"accentColor":"#AABBCC","desktopAccentColor":"#123456","cornerRadius":4,"islandRadius":16,"fontFamily":"Arial","fontSize":14});
        let selected: ApplicationPreferences = serde_json::from_value(value.clone()).unwrap();
        assert!(selected.validate().is_ok());
        assert_eq!(serde_json::to_value(selected).unwrap(), value);
        for (key, invalid) in [("accentColor", serde_json::json!("red")), ("desktopAccentColor", serde_json::json!("#12345g")), ("cornerRadius", serde_json::json!(13)), ("islandRadius", serde_json::json!(17)), ("fontFamily", serde_json::json!("Arial; color:red")), ("fontSize", serde_json::json!(19))]
        {
            let mut invalid_value = value.clone(); // 每个字段单独验证。
            invalid_value["themeBaseline"][key] = invalid;
            assert!(serde_json::from_value::<ApplicationPreferences>(invalid_value).unwrap().validate().is_err());
        }
    }

    /// 默认尺寸和保存边界与前端一致，缺失字段不需要迁移。
    #[test]
    fn collect_image_preview_width_roundtrip()
    {
        let defaults: ApplicationPreferences = serde_json::from_str("{}").unwrap(); // 当前默认偏好。
        assert_eq!(defaults.collect_image_preview_width, 78);
        for width in [48, 78, 156]
        {
            let preferences = ApplicationPreferences { collect_image_preview_width: width, ..defaults.clone() }; // 合法边界。
            assert!(preferences.validate().is_ok());
            let saved = serde_json::to_string(&preferences).unwrap(); // 实际存储表示。
            assert_eq!(serde_json::from_str::<ApplicationPreferences>(&saved).unwrap().collect_image_preview_width, width);
        }
        for width in [0, 47, 157]
        {
            assert!(ApplicationPreferences { collect_image_preview_width: width, ..defaults.clone() }.validate().is_err());
        }
    }

    /// 收集箱收起条数与前端 1–10 同一范围：后端接受的值前端必定能解析。
    #[test]
    fn island_collect_collapsed_count_matches_frontend_range()
    {
        let defaults: ApplicationPreferences = serde_json::from_str("{}").unwrap(); // 当前默认偏好。
        assert_eq!(defaults.island_collect_collapsed_count, 3);
        for count in [1, 3, 10]
        {
            let preferences = ApplicationPreferences { island_collect_collapsed_count: count, ..defaults.clone() }; // 合法边界。
            assert!(preferences.validate().is_ok());
            let saved = serde_json::to_string(&preferences).unwrap(); // 实际存储表示。
            assert_eq!(serde_json::from_str::<ApplicationPreferences>(&saved).unwrap().island_collect_collapsed_count, count);
        }
        for count in [0, 11, 15, u8::MAX]
        {
            assert!(ApplicationPreferences { island_collect_collapsed_count: count, ..defaults.clone() }.validate().is_err());
        }
    }

    /// 老配置默认关闭音乐、默认显示歌词，开关值必须完整通过实际序列化边界。
    #[test]
    fn music_preference_roundtrip()
    {
        let legacy: ApplicationPreferences = serde_json::from_str("{}").unwrap(); // 缺少音乐字段的旧配置。
        assert!(!legacy.music_enabled);
        assert!(legacy.music_lyrics_enabled);
        for enabled in [false, true]
        {
            let mut preferences = legacy.clone(); // 当前待保存偏好。
            preferences.music_enabled = enabled;
            let value = serde_json::to_value(&preferences).unwrap(); // 实际命令与存储的 JSON 字段。
            assert_eq!(value["musicEnabled"], enabled);
            assert_eq!(serde_json::from_value::<ApplicationPreferences>(value).unwrap().music_enabled, enabled);
            let mut lyrics = legacy.clone(); // 显示歌词开关。
            lyrics.music_lyrics_enabled = enabled;
            let value = serde_json::to_value(&lyrics).unwrap();
            assert_eq!(value["musicLyricsEnabled"], enabled);
            assert_eq!(serde_json::from_value::<ApplicationPreferences>(value).unwrap().music_lyrics_enabled, enabled);
        }
    }

    /// 设置层界面参数：扁平键与有限数值保留并往返，非法键与非数值条目丢弃。
    #[test]
    fn ui_params_roundtrip_and_normalize()
    {
        let kept = super::normalize_ui_params([("official.weather.card.radius".to_string(), 3.), ("Bad Key!".to_string(), 1.), ("official.weather.card.offsetY".to_string(), f32::NAN)]);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept["official.weather.card.radius"], 3.);
        let parsed: ApplicationPreferences = serde_json::from_str(r#"{"uiParams":{"official.card.shadow.offsetY":6.5,"menu.row.fontSize":"13"}}"#).expect("合法设置层应可解析");
        assert_eq!(parsed.ui_params["official.card.shadow.offsetY"], 6.5);
        assert!(!parsed.ui_params.contains_key("menu.row.fontSize"), "非数值条目丢弃");
        let value = serde_json::to_value(&parsed).unwrap();
        assert_eq!(serde_json::from_value::<ApplicationPreferences>(value).unwrap().ui_params["official.card.shadow.offsetY"], 6.5, "设置层往返不丢值");
        let dropped = serde_json::from_str::<ApplicationPreferences>(r#"{"uiParams":{"official.card.radius":"3"}}"#).unwrap();
        assert!(dropped.ui_params.is_empty(), "字符串值条目静默丢弃，不让整份偏好失效");
    }

    /// 动画控制缺失时跟随系统，两个开关值分别通过序列化保留。
    #[test]
    fn animation_preference_roundtrip()    {
        let defaults: ApplicationPreferences = serde_json::from_str("{}").unwrap(); // 默认开启装饰动画。
        assert!(defaults.follow_system_reduced_motion);
        assert!(defaults.interface_animations);
        let disabled = ApplicationPreferences { follow_system_reduced_motion: false, interface_animations: false, ..defaults }; // 用户显式改为手动关闭。
        let value = serde_json::to_value(disabled).unwrap(); // 与保存命令相同的 camelCase 字段。
        assert_eq!(value["followSystemReducedMotion"], false);
        assert_eq!(value["interfaceAnimations"], false);
        let restored = serde_json::from_value::<ApplicationPreferences>(value).unwrap();
        assert!(!restored.follow_system_reduced_motion);
        assert!(!restored.interface_animations);
        assert!(serde_json::from_str::<ApplicationPreferences>(r#"{"followSystemReducedMotion":"false"}"#).is_err());
        assert!(serde_json::from_str::<ApplicationPreferences>(r#"{"interfaceAnimations":"false"}"#).is_err());
    }
}

#[cfg(test)]
mod appearance_tests
{
    use super::*;

    /// 新配置默认分开；旧配置没有岛外观时读取回落桌面，不产生迁移写回。
    #[test]
    fn appearance_defaults_separate_and_legacy_island_falls_back_to_desktop()
    {
        let defaults: ApplicationPreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(defaults.appearance_mode, AppearanceMode::Separate);
        assert!(defaults.island_appearance.is_none());
        let legacy = ApplicationPreferences {
            desktop_appearance: DesktopAppearance { theme: ApplicationTheme::Dark, accent_color: "#ffb03a".into(), use_windows_accent_color: true },
            ..defaults
        };
        assert_eq!(legacy.resolved_island_appearance().theme, ApplicationTheme::Dark);
        assert_eq!(legacy.resolved_island_appearance().accent_color, "#ffb03a");
        assert!(legacy.resolved_island_appearance().use_windows_accent_color);
        assert!(legacy.island_appearance.is_none(), "读取回退不写回字段");
        let value = serde_json::to_value(&legacy).unwrap();
        assert!(value.get("appearanceMode").is_none(), "默认 separate 不落盘");
        assert!(value.get("islandAppearance").is_none(), "旧配置不写回岛字段");
    }

    /// 联动以顶层界面字段为 canonical，正规化写回桌面与浮岛；分开保留三组原值。
    #[test]
    fn linked_normalizes_all_groups_and_separate_keeps_them()
    {
        let mut linked = ApplicationPreferences { appearance_mode: AppearanceMode::Linked, theme: ApplicationTheme::Light, accent_color: "#112233".into(), use_windows_accent_color: true, ..Default::default() };
        linked.desktop_appearance = DesktopAppearance { theme: ApplicationTheme::Dark, accent_color: "#445566".into(), use_windows_accent_color: false };
        linked.island_appearance = Some(IslandAppearance { theme: ApplicationTheme::System, accent_color: "#778899".into(), use_windows_accent_color: false });
        linked.normalize_appearance_mode();
        assert_eq!(linked.resolved_desktop_appearance().theme, ApplicationTheme::Light);
        assert_eq!(linked.desktop_appearance.accent_color, "#112233");
        assert!(linked.desktop_appearance.use_windows_accent_color);
        let island = linked.island_appearance.clone().expect("联动应写入岛外观");
        assert_eq!((island.theme, island.accent_color.as_str(), island.use_windows_accent_color), (ApplicationTheme::Light, "#112233", true));
        assert!(linked.validate().is_ok());
        let restored: ApplicationPreferences = serde_json::from_value(serde_json::to_value(&linked).unwrap()).unwrap();
        assert_eq!(restored.desktop_appearance.accent_color, "#112233");
        assert_eq!(restored.resolved_island_appearance().accent_color, "#112233");

        let mut separate = ApplicationPreferences { appearance_mode: AppearanceMode::Separate, theme: ApplicationTheme::Light, accent_color: "#112233".into(), ..Default::default() };
        separate.desktop_appearance = DesktopAppearance { theme: ApplicationTheme::Dark, accent_color: "#445566".into(), use_windows_accent_color: false };
        separate.island_appearance = Some(IslandAppearance { theme: ApplicationTheme::System, accent_color: "#778899".into(), use_windows_accent_color: true });
        separate.normalize_appearance_mode();
        assert_eq!(separate.desktop_appearance.accent_color, "#445566");
        assert_eq!(separate.resolved_island_appearance().accent_color, "#778899");
        assert!(separate.resolved_island_appearance().use_windows_accent_color);
    }

    /// 岛色独立校验；联动时先正规化，被覆盖的脏值不阻止保存。
    #[test]
    fn island_accent_validation_respects_mode()
    {
        let mut linked = ApplicationPreferences { appearance_mode: AppearanceMode::Linked, ..Default::default() };
        linked.island_appearance = Some(IslandAppearance { accent_color: "red".into(), ..Default::default() });
        linked.normalize_appearance_mode();
        assert!(linked.validate().is_ok(), "联动先覆盖岛色");
        let separate = ApplicationPreferences { appearance_mode: AppearanceMode::Separate, island_appearance: Some(IslandAppearance { accent_color: "red".into(), ..Default::default() }), ..Default::default() };
        assert!(separate.validate().is_err(), "分开时岛色必须合法");
    }

    /// 文件收入方式直接替换图片专用字段：camelCase 往返、默认 copy、非法值拒绝保存。
    #[test]
    fn collect_file_import_mode_roundtrip_and_validation()
    {
        let defaults: ApplicationPreferences = serde_json::from_str("{}").unwrap();
        assert_eq!(defaults.collect_file_import_mode, "copy");
        let value = serde_json::to_value(&defaults).unwrap();
        assert_eq!(value["collectFileImportMode"], "copy");
        assert!(value.get("collectImageImportMode").is_none(), "旧字段不再序列化");
        for mode in ["copy", "move", "link"]
        {
            let preferences = ApplicationPreferences { collect_file_import_mode: mode.into(), ..defaults.clone() };
            assert!(preferences.validate().is_ok(), "{mode}");
            assert_eq!(serde_json::to_value(&preferences).unwrap()["collectFileImportMode"], mode);
        }
        for invalid in ["", "delete", "Copy", "link "]
        {
            let preferences = ApplicationPreferences { collect_file_import_mode: invalid.into(), ..defaults.clone() };
            assert_eq!(preferences.validate().unwrap_err(), "文件收入方式无效");
        }
        // 旧键不被读取：缺失新字段回退当前默认值。
        let legacy: ApplicationPreferences = serde_json::from_str(r#"{"collectImageImportMode":"link"}"#).unwrap();
        assert_eq!(legacy.collect_file_import_mode, "copy");
    }
}

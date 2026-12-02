//! 插件清单的 `[entries]` 解析：按显示位声明 `tile` / `island` / `settings`。
//!
//! 对应方案 §3.6：未声明的显示位 = 该插件没有这个显示，不加载对应文件；旧单入口
//! `entry = index.js` 在迁移期仍可识别并记警告；一个文件只能实现一个显示位。路径在解析期
//! 就按「插件根内相对路径」校验（拒绝绝对路径、反斜杠/盘符、`..` 与非脚本扩展名），
//! 越界在真正读文件之前就失败。

use std::fmt;
use std::path::{Component, Path};

use crate::contracts::ComponentCapability;
use crate::native_ui::render_tree::slot::DisplaySlot;

/// 清单解析错误：带行号，便于插件作者定位。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ManifestError
{
    /// 1 起的行号。
    pub line: usize,
    /// 中文原因。
    pub detail: String,
}

impl ManifestError
{
    /// 构造一条行级错误。
    fn new(line: usize, detail: impl Into<String>) -> Self { Self { line, detail: detail.into() } }
}

impl fmt::Display for ManifestError
{
    /// 输出「第 N 行：原因」。
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result { write!(formatter, "第 {} 行：{}", self.line, self.detail) }
}

impl std::error::Error for ManifestError {}

/// 清单兼容警告：由调用方写日志，不静默吞掉。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestWarning
{
    /// 旧单入口清单：`entry = …`，按兼容模式加载。
    LegacyEntry
    {
        entry: String
    },
    /// 同时声明了 `[entries]` 与 `entry`：以 `[entries]` 为准，忽略 `entry`。
    IgnoredLegacyEntry
    {
        entry: String
    },
}

impl fmt::Display for ManifestWarning
{
    /// 输出中文告警。
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result
    {
        match self
        {
            Self::LegacyEntry { entry } => write!(formatter, "插件清单使用旧单入口 entry={entry}，按兼容模式加载；建议迁移到 [entries] 按显示位分文件"),
            Self::IgnoredLegacyEntry { entry } => write!(formatter, "插件清单同时声明了 [entries] 与 entry={entry}，以 [entries] 为准，忽略 entry"),
        }
    }
}

/// 新格式 `[entries]` 的三个显示位声明。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entries
{
    /// 格子入口（渲染树）。
    pub tile: Option<String>,
    /// 浮岛卡入口（渲染树）。
    pub island: Option<String>,
    /// 设置条目入口（DOM，在设置窗里加载）。
    pub settings: Option<String>,
}

impl Entries
{
    /// 取某个显示位的入口文件。
    pub fn get(&self, slot: DisplaySlot) -> Option<&str>
    {
        match slot
        {
            DisplaySlot::Tile => self.tile.as_deref(),
            DisplaySlot::Island => self.island.as_deref(),
            DisplaySlot::Settings => self.settings.as_deref(),
        }
    }

    /// 已声明的显示位，顺序固定为 tile / island / settings。
    pub fn declared(&self) -> Vec<DisplaySlot> { DisplaySlot::ALL.into_iter().filter(|slot| self.get(*slot).is_some()).collect() }

    /// 是否至少声明了一个显示位。
    fn is_empty(&self) -> bool { self.declared().is_empty() }

    /// 写入一个显示位；重复声明由调用方先行判错。
    fn set(&mut self, slot: DisplaySlot, value: String)
    {
        match slot
        {
            DisplaySlot::Tile => self.tile = Some(value),
            DisplaySlot::Island => self.island = Some(value),
            DisplaySlot::Settings => self.settings = Some(value),
        }
    }
}

/// 清单的显示位声明方式。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ManifestMode
{
    /// 新格式：`[entries]` 按显示位分文件。
    Entries(Entries),
    /// 旧格式：单入口 `entry = index.js`，三个显示位都从同一文件加载。
    Legacy
    {
        entry: String
    },
}

/// 与渲染树加载相关的清单元数据。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PluginManifest
{
    /// 插件标识（缺省为空，仅用于日志与错误信息）。
    pub plugin_id: Option<String>,
    /// 清单声明的作者（用于拼插件设置键；缺省为空串）。
    pub author: Option<String>,
    /// 显示位声明方式。
    pub mode: ManifestMode,
    /// 兼容警告，调用方负责写日志。
    pub warnings: Vec<ManifestWarning>,
    /// 清单声明的只读/写入能力（`required_capabilities`），与页面路径同一份解析规则。
    pub required_capabilities: Vec<ComponentCapability>,
    /// `[state]` 声明的只读状态来源；未声明时宿主不注入 `input.snapshot`。
    pub state: Option<StateSource>,
}

impl PluginManifest
{
    /// 解析清单文本。
    pub fn parse(text: &str) -> Result<Self, ManifestError>
    {
        let lines = raw_lines(text)?; // 先切成「节 + 键 + 值 + 行号」。
        let plugin_id = lines.iter().find(|line| line.section == "plugin" && line.key == "id").map(|line| line.value.clone());
        let author = lines.iter().find(|line| line.section == "plugin" && line.key == "author").map(|line| line.value.clone());
        let required_capabilities = match lines.iter().find(|line| line.section == "plugin" && line.key == "required_capabilities")
        {
            Some(line) => crate::backend::features::component_runtime::plugin_capabilities(Some(&line.value)).map_err(|detail| ManifestError::new(line.line, detail))?,
            None => Vec::new(), // 缺省不声明任何能力。
        };
        let legacy = lines.iter().find(|line| line.section == "plugin" && line.key == "entry").cloned();

        // [entries] 节：键必须是三个显示位之一，值必须指向插件根内的脚本。
        let mut entries = Entries::default();
        let mut declared: Vec<(String, DisplaySlot)> = Vec::new(); // 已声明文件，用于「一个文件只能实现一个显示位」。
        for line in lines.iter().filter(|line| line.section == "entries")
        {
            let Some(slot) = DisplaySlot::parse(&line.key)
            else
            {
                return Err(ManifestError::new(line.line, format!("未知的显示位 {}；[entries] 只接受 tile / island / settings", line.key)));
            };
            if entries.get(slot).is_some()
            {
                return Err(ManifestError::new(line.line, format!("显示位 {} 重复声明", slot)));
            }
            if line.value.is_empty()
            {
                return Err(ManifestError::new(line.line, format!("显示位 {} 的入口文件为空", slot)));
            }
            validate_entry_path(slot, &line.value, line.line)?;
            if let Some((file, other)) = declared.iter().find(|(file, _)| file.eq_ignore_ascii_case(&line.value))
            {
                return Err(ManifestError::new(line.line, format!("显示位 {slot} 与 {other} 指向同一文件 {file}；一个文件只能实现一个显示位")));
            }
            declared.push((line.value.clone(), slot));
            entries.set(slot, line.value.clone());
        }

        if !entries.is_empty()
        {
            let state = parse_state(&lines, plugin_id.as_deref(), &required_capabilities)?;
            let mut warnings = Vec::new();
            if let Some(legacy) = &legacy
            {
                warnings.push(ManifestWarning::IgnoredLegacyEntry { entry: legacy.value.clone() });
            }
            return Ok(Self { plugin_id, author, mode: ManifestMode::Entries(entries), warnings, required_capabilities, state });
        }

        // 没有 [entries] 时退回旧单入口；两者都没有则视为清单不完整。
        let Some(legacy) = legacy
        else
        {
            return Err(ManifestError::new(1, "缺少 [entries] 节，也没有旧格式 entry = …"));
        };
        if legacy.value.is_empty()
        {
            return Err(ManifestError::new(legacy.line, "旧格式 entry 为空"));
        }
        validate_entry_path(DisplaySlot::Tile, &legacy.value, legacy.line)?;
        let state = parse_state(&lines, plugin_id.as_deref(), &required_capabilities)?;
        let warning = ManifestWarning::LegacyEntry { entry: legacy.value.clone() };
        Ok(Self { plugin_id, author, mode: ManifestMode::Legacy { entry: legacy.value }, warnings: vec![warning], required_capabilities, state })
    }

    /// 取某个显示位的入口文件；未声明返回 `None`（该插件没有这个显示）。
    pub fn entry_for(&self, slot: DisplaySlot) -> Option<&str>
    {
        match &self.mode
        {
            ManifestMode::Entries(entries) => entries.get(slot),
            ManifestMode::Legacy { entry } => Some(entry), // 旧单入口同时承担三个显示位。
        }
    }

    /// 已声明的显示位。
    pub fn declared_slots(&self) -> Vec<DisplaySlot>
    {
        match &self.mode
        {
            ManifestMode::Entries(entries) => entries.declared(),
            ManifestMode::Legacy { .. } => DisplaySlot::ALL.to_vec(),
        }
    }

    /// 日志用的模式描述。
    pub fn describe_mode(&self) -> String
    {
        match &self.mode
        {
            ManifestMode::Entries(entries) => format!("[entries] 已声明 {}", entries.declared().iter().map(|slot| slot.as_str()).collect::<Vec<_>>().join(", ")),
            ManifestMode::Legacy { entry } => format!("旧单入口 {entry}"),
        }
    }
}

/// `[state]` 声明的只读状态来源：宿主按它取数据，作为 `input.snapshot` 交给插件。
///
/// 只描述「怎么取」：数据形状由插件与装配方约定（ADR-0054）。声明 `[state]` 的插件必须同时声明
/// `loopback-channel` 能力，否则清单解析失败，避免出现「没有能力却拿到数据」的路径。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateSource
{
    /// 取数据的方式：宿主主动请求，或宿主监听本机推送。
    pub mode: StateMode,
    /// 凭据声明；未声明时既不注入也不校验。
    pub credential: Option<StateCredential>,
}

/// `[state]` 的两种取数方式。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StateMode
{
    /// 宿主主动请求：设置里的端点 + 无凭据健康检查 + 携凭据取状态。
    Request
    {
        /// 插件设置里保存端点基址的字段名。
        url_setting: String,
        /// 插件设置与健康响应里都有的身份字段名；两者必须相等才发凭据。
        identity_key: String,
        /// 无凭据的健康检查路径。
        health_path: String,
        /// 携凭据读取状态的路径。
        path: String,
    },
    /// 宿主监听 `127.0.0.1:<端口>`，把最近一条通过校验的推送交给插件。
    Listen
    {
        /// 监听端口。
        port: u16,
    },
}

/// 凭据声明：插件命名空间里的槽（`Authorization: Bearer`），或显式目标 + 头名（原样值）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StateCredential
{
    /// 插件自己的凭据槽；按 `DesktopTools/plugin/<插件 id>/<槽>` 读取，`Authorization: Bearer` 注入/校验。
    Slot(String),
    /// 显式凭据目标与头名；值原样放进头里（例如 AstrBot 的 `X-Status-Token`）。
    Ref
    {
        target: String,
        header: String,
    },
}

/// `[state]` 接受的全部键。
const STATE_KEYS: [&str; 9] = ["mode", "url_setting", "identity_key", "health_path", "path", "credential_slot", "port", "credential_ref", "header"];

/// 解析 `[state]` 节；未声明返回 `None`。
fn parse_state(lines: &[RawLine], plugin_id: Option<&str>, capabilities: &[ComponentCapability]) -> Result<Option<StateSource>, ManifestError>
{
    let declared: Vec<&RawLine> = lines.iter().filter(|line| line.section == "state").collect();
    if declared.is_empty()
    {
        return Ok(None);
    }
    let mut values: std::collections::HashMap<&str, &RawLine> = std::collections::HashMap::new(); // 键 → 原始行。
    for line in &declared
    {
        if !STATE_KEYS.contains(&line.key.as_str())
        {
            return Err(ManifestError::new(line.line, format!("[state] 不认识键 {}；只接受 {}", line.key, STATE_KEYS.join(" / "))));
        }
        if values.insert(line.key.as_str(), line).is_some()
        {
            return Err(ManifestError::new(line.line, format!("[state] 键 {} 重复声明", line.key)));
        }
    }
    let section_line = declared[0].line; // 缺键类错误指向 `[state]` 节本身，便于定位。
    let required = |key: &str| values.get(key).map(|line| (line.value.as_str(), line.line)).ok_or_else(|| ManifestError::new(section_line, format!("[state] 缺少 {key}")));
    let mode_name = values.get("mode").map(|line| (line.value.as_str(), line.line));
    let listen = matches!(mode_name, Some((value, _)) if value.eq_ignore_ascii_case("listen"));
    if let Some((value, line)) = mode_name
    {
        if !value.eq_ignore_ascii_case("request") && !value.eq_ignore_ascii_case("listen")
        {
            return Err(ManifestError::new(line, format!("[state] 的 mode 只接受 request 或 listen：{value}")));
        }
    }
    if listen
    {
        // 监听模式：端口必填，请求模式专用键一律拒绝，避免半套声明被静默忽略。
        for key in ["url_setting", "identity_key", "health_path", "path"]
        {
            if let Some(line) = values.get(key)
            {
                return Err(ManifestError::new(line.line, format!("[state] mode = listen 时不接受 {key}")));
            }
        }
        let (port, port_line) = required("port")?;
        let port = port.parse::<u16>().ok().filter(|port| *port > 0).ok_or_else(|| ManifestError::new(port_line, format!("[state] 的 port 必须是 1–65535：{port}")))?;
        let credential = parse_state_credential(&values, plugin_id, section_line)?;
        return Ok(Some(StateSource { mode: StateMode::Listen { port }, credential }));
    }
    let (url_setting, url_line) = required("url_setting")?;
    let (identity_key, identity_line) = required("identity_key")?;
    let (health_path, health_line) = required("health_path")?;
    let (path, path_line) = required("path")?;
    for key in ["port", "credential_ref", "header"]
    {
        if let Some(line) = values.get(key)
        {
            return Err(ManifestError::new(line.line, format!("[state] 只有 mode = listen 才接受 {key}")));
        }
    }
    for (name, value, line) in [("url_setting", url_setting, url_line), ("identity_key", identity_key, identity_line)]
    {
        if !is_state_key(value)
        {
            return Err(ManifestError::new(line, format!("[state] 的 {name} 不是合法的字段名：{value}")));
        }
    }
    validate_state_path(health_path, health_line, "health_path")?;
    validate_state_path(path, path_line, "path")?;
    let credential = parse_state_credential(&values, plugin_id, section_line)?;
    if !capabilities.contains(&ComponentCapability::LoopbackChannel)
    {
        return Err(ManifestError::new(declared[0].line, "[state] 必须与 required_capabilities = loopback-channel 一同声明"));
    }
    Ok(Some(StateSource { mode: StateMode::Request { url_setting: url_setting.to_string(), identity_key: identity_key.to_string(), health_path: health_path.to_string(), path: path.to_string() }, credential }))
}

/// 解析凭据声明：`credential_slot` 与 `credential_ref` + `header` 二选一，且只允许引用本插件命名空间或保留目标。
fn parse_state_credential(values: &std::collections::HashMap<&str, &RawLine>, plugin_id: Option<&str>, section_line: usize) -> Result<Option<StateCredential>, ManifestError>
{
    let slot = values.get("credential_slot").map(|line| (line.value.as_str(), line.line));
    let target = values.get("credential_ref").map(|line| (line.value.as_str(), line.line));
    let header = values.get("header").map(|line| (line.value.as_str(), line.line));
    match (slot, target)
    {
        (Some(_), Some(_)) => Err(ManifestError::new(section_line, "[state] 的 credential_slot 与 credential_ref 只能声明一个")),
        (Some((slot, line)), None) =>
        {
            if !crate::contracts::valid_credential_slot(slot)
            {
                return Err(ManifestError::new(line, format!("[state] 的 credential_slot 只允许小写字母、数字与连字符（≤32）：{slot}")));
            }
            if plugin_id.is_none()
            {
                return Err(ManifestError::new(section_line, "[state] 声明了 credential_slot，但清单缺少 [plugin] id，无法定位凭据命名空间"));
            }
            if header.is_some()
            {
                return Err(ManifestError::new(header.map(|(_, line)| line).unwrap_or(section_line), "[state] credential_slot 自带 Authorization 头，不能再声明 header"));
            }
            Ok(Some(StateCredential::Slot(slot.to_string())))
        }
        (None, Some((target, line))) =>
        {
            let target = target.trim();
            let allowed = match crate::contracts::classify_credential_target(target)
            {
                crate::contracts::CredentialTarget::Plugin { plugin_id: owner, .. } => plugin_id == Some(owner),
                crate::contracts::CredentialTarget::Legacy => true,
                crate::contracts::CredentialTarget::Reserved => false,
            };
            if !allowed
            {
                return Err(ManifestError::new(line, format!("[state] 的 credential_ref 不在允许范围（本插件命名空间或保留目标）：{target}")));
            }
            let (header, header_line) = header.ok_or_else(|| ManifestError::new(section_line, "[state] 声明了 credential_ref 但没有声明 header"))?;
            if !is_state_header(header)
            {
                return Err(ManifestError::new(header_line, format!("[state] 的 header 不是合法头名：{header}")));
            }
            Ok(Some(StateCredential::Ref { target: target.to_string(), header: header.to_string() }))
        }
        (None, None) =>
        {
            if header.is_some()
            {
                return Err(ManifestError::new(section_line, "[state] 声明了 header 但没有任何凭据目标"));
            }
            Ok(None)
        }
    }
}

/// 头名与 loopback 渠道同一字符集（挡住 CR/LF 注入）。
fn is_state_header(value: &str) -> bool
{
    !value.is_empty() && value.len() <= 64 && value.bytes().all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.' | b'^' | b'_' | b'`' | b'|' | b'~'))
}
/// 状态字段名与插件设置键同一字符集：字母、数字、下划线与连字符。
fn is_state_key(value: &str) -> bool { !value.is_empty() && value.len() <= 64 && value.chars().all(|character| character.is_ascii_alphanumeric() || matches!(character, '_' | '-')) }

/// 状态请求路径：与 loopback 出站请求同一规则（以 / 开头、不拼出别的地址）。
fn validate_state_path(value: &str, line: usize, name: &str) -> Result<(), ManifestError>
{
    if value.is_empty() || value.len() > 2048 || !value.starts_with('/') || value.contains(['\r', '\n', '#']) || value.starts_with("//")
    {
        return Err(ManifestError::new(line, format!("[state] 的 {name} 必须以 / 开头且不含控制字符：{value}")));
    }
    Ok(())
}

/// 清单里的一行有效内容。
#[derive(Clone, Debug)]
struct RawLine
{
    section: String,
    key: String,
    value: String,
    line: usize,
}

/// 把清单切成「节 + 键 + 值」；跳过空行与注释，去掉值后的行内注释。
fn raw_lines(text: &str) -> Result<Vec<RawLine>, ManifestError>
{
    let mut section = String::new(); // 当前节名（小写）。
    let mut lines = Vec::new();
    for (index, raw) in text.trim_start_matches('\u{feff}').lines().enumerate()
    {
        let number = index + 1; // 1 起行号。
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with(';')
        {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|value| value.strip_suffix(']'))
        {
            section = name.trim().to_ascii_lowercase();
            continue;
        }
        let Some((key, value)) = line.split_once('=')
        else
        {
            return Err(ManifestError::new(number, "清单行格式无效，应为 键 = 值"));
        };
        let value = strip_inline_comment(value).trim().to_string(); // 方案 §3.6 的示例在值后写 `; 说明`。
        lines.push(RawLine { section: section.clone(), key: key.trim().to_string(), value, line: number });
    }
    Ok(lines)
}

/// 去掉值后面的行内注释：仅认「空白 + ; 或 #」，避免误伤值里的字符。
fn strip_inline_comment(value: &str) -> &str
{
    let bytes = value.as_bytes();
    for index in 0..bytes.len()
    {
        let is_marker = bytes[index] == b';' || bytes[index] == b'#';
        let preceded_by_space = index > 0 && (bytes[index - 1] == b' ' || bytes[index - 1] == b'\t');
        if is_marker && preceded_by_space
        {
            return &value[..index - 1];
        }
    }
    value
}

/// 校验入口路径：插件根内的相对脚本路径。
fn validate_entry_path(slot: DisplaySlot, value: &str, line: usize) -> Result<(), ManifestError>
{
    let mut relative = value;
    while let Some(rest) = relative.strip_prefix("./")
    {
        relative = rest; // 允许写 ./tiles/main.js，但不允许靠 . / .. 跳出插件根。
    }
    if relative.is_empty() || value.contains(['\\', ':', '%', '\0'])
    {
        return Err(ManifestError::new(line, format!("显示位 {slot} 的入口必须是插件根内、用 / 分隔的相对路径：{value}")));
    }
    let path = Path::new(relative);
    if path.is_absolute() || path.components().any(|part| !matches!(part, Component::Normal(_)))
    {
        return Err(ManifestError::new(line, format!("显示位 {slot} 的入口不能用绝对路径或 .. 越出插件根：{value}")));
    }
    match path.extension().and_then(|extension| extension.to_str()).map(str::to_ascii_lowercase).as_deref()
    {
        Some("js") =>
        {}
        // 页面路径只路由 `.js`；两端同一规则，避免原生能加载、页面装不上的分叉。
        _ => return Err(ManifestError::new(line, format!("显示位 {slot} 的入口必须是 .js 文件：{value}"))),
    }
    Ok(())
}

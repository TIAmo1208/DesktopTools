use super::items::{CollectKind, CollectStorage};
use super::CollectItem;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

/// 数据目录下唯一的权威收集清单文件名。
pub(crate) const MANIFEST_FILE: &str = "collect.json";
/// 当前支持的收集清单结构版本。
pub(crate) const MANIFEST_VERSION: u32 = 1;
/// 删除包所在目录名。
pub(crate) const BACKUP_DIR: &str = "backup";
/// 删除包内保存完整清单条目快照的文件名。
pub(crate) const BACKUP_ENTRY_FILE: &str = "entry.json";

/// 清单记录的收集方式；决定保存方式与删除、清理语义。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum CollectSourceKind
{
    Text,
    Url,
    ImageData,
    Copy,
    Move,
    Link,
}

impl CollectSourceKind
{
    /// 只接受六种明确取值，不猜测其他写法。
    pub(crate) fn parse(value: &str) -> Option<Self>
    {
        match value
        {
            "text" => Some(Self::Text),
            "url" => Some(Self::Url),
            "imageData" => Some(Self::ImageData),
            "copy" => Some(Self::Copy),
            "move" => Some(Self::Move),
            "link" => Some(Self::Link),
            _ => None,
        }
    }

    /// 受管载荷位于 collect 根目录；link 指向外部源路径，不属于收集箱。
    pub(crate) fn is_managed(self) -> bool { !matches!(self, Self::Link) }

    /// 对外 CollectItem 的保存方式由收入方式派生，不单独存盘。
    pub(crate) fn storage(self) -> CollectStorage
    {
        match self
        {
            Self::Text | Self::Url => CollectStorage::Markdown,
            Self::ImageData | Self::Copy | Self::Move => CollectStorage::RootFile,
            Self::Link => CollectStorage::Mapping,
        }
    }
}

/// 来源与收入方式；origin 仅记录历史来源，不参与读取、可用性判断或删除。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CollectSource
{
    pub kind: CollectSourceKind,
    pub origin: Option<String>,
}

/// 清单中的单条收集项；path 一律保存规范化绝对路径。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ManifestItem
{
    pub name: String,
    #[serde(rename = "type")]
    pub kind: CollectKind,
    pub path: String,
    pub source: CollectSource,
    pub created_unix_ms: i64,
    pub pinned: bool,
}

/// collect.json 的完整内容。
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(crate) struct CollectManifest
{
    pub version: u32,
    pub items: Vec<ManifestItem>,
}

impl CollectManifest
{
    /// 缺失清单按空收集箱处理，首次新增时再创建文件。
    pub(crate) fn empty() -> Self { Self { version: MANIFEST_VERSION, items: Vec::new() } }

    /// 按稳定操作身份查找条目位置。
    pub(crate) fn position(&self, name: &str) -> Option<usize> { self.items.iter().position(|item| item.name == name) }

    /// 按稳定操作身份读取条目。
    pub(crate) fn find(&self, name: &str) -> Option<&ManifestItem> { self.items.iter().find(|item| item.name == name) }
}

/// 同一数据目录的清单互斥锁；不同目录不互相阻塞。
static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Weak<Mutex<()>>>>> = OnceLock::new();

/// 取数据目录的锁注册项；用绝对小写路径作键，目录不存在时也保持稳定。
fn directory_lock(config: &Path) -> Arc<Mutex<()>>
{
    let absolute = if config.is_absolute()
    {
        config.to_path_buf()
    }
    else
    {
        std::env::current_dir().map(|cwd| cwd.join(config)).unwrap_or_else(|_| config.to_path_buf())
    }; // 同目录的不同相对写法统一到当前工作目录下的绝对路径。
    let key = PathBuf::from(absolute.to_string_lossy().to_lowercase());
    let registry = LOCKS.get_or_init(|| Mutex::new(HashMap::new()));
    let mut entries = registry.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(existing) = entries.get(&key).and_then(Weak::upgrade)
    {
        return existing;
    }
    let lock = Arc::new(Mutex::new(()));
    entries.insert(key, Arc::downgrade(&lock));
    lock
}

/// 在数据目录清单锁内执行写入操作；锁释放前调用方独占重读、修改与提交窗口。
pub(crate) fn with_manifest_lock<T>(config: &Path, action: impl FnOnce() -> io::Result<T>) -> io::Result<T>
{
    let lock = directory_lock(config);
    let _guard = lock.lock().map_err(|_| io::Error::other("收集清单锁不可用"))?;
    action()
}

/// 清单文件位置；位于当前数据目录根，而非 collect 目录内。
pub(crate) fn manifest_file(config: &Path) -> PathBuf { config.join(MANIFEST_FILE) }

/// 去掉 Windows canonicalize 产生的 verbatim 前缀，得到清单存储用的规范绝对路径。
pub(crate) fn strip_verbatim(path: &Path) -> PathBuf
{
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\")
    {
        PathBuf::from(format!(r"\\{rest}"))
    }
    else if let Some(rest) = text.strip_prefix(r"\\?\")
    {
        PathBuf::from(rest)
    }
    else
    {
        path.to_path_buf()
    }
}

/// 规范化一个已存在路径并去掉 verbatim 前缀。
pub(crate) fn normalize_existing(path: &Path) -> io::Result<PathBuf> { fs::canonicalize(path).map(|value| strip_verbatim(&value)) }

/// 存储用的路径字符串。
pub(crate) fn path_string(path: &Path) -> String { path.to_string_lossy().into_owned() }

/// Windows 路径比较忽略大小写。
pub(crate) fn same_path(left: &Path, right: &Path) -> bool { left.to_string_lossy().eq_ignore_ascii_case(&right.to_string_lossy()) }

/// 校验存储路径是含文件名的规范化绝对路径；不存在不算错误，用于保留暂不可用条目。
fn validate_stored_path(value: &str) -> Result<(), String>
{
    if value.is_empty() || value.trim() != value
    {
        return Err("不能为空或包含首尾空白".into());
    }
    if value.contains('\0')
    {
        return Err("不能包含空字符".into());
    }
    if value.contains('/')
    {
        return Err("必须使用 Windows 反斜杠分隔符".into());
    }
    if value.starts_with(r"\\?\") || value.starts_with(r"\\.\")
    {
        return Err("不能使用设备或 verbatim 前缀".into());
    }
    let path = Path::new(value);
    if !path.is_absolute()
    {
        return Err("必须是绝对路径".into());
    }
    if path.components().any(|part| matches!(part, Component::CurDir | Component::ParentDir))
    {
        return Err("不能包含 . 或 .. 路径段".into());
    }
    if path.file_name().is_none()
    {
        return Err("必须指向一个文件".into());
    }
    Ok(())
}

/// 输入错误统一附带条目位置和可读原因。
fn invalid_item(index: usize, name: Option<&str>, reason: &str) -> String
{
    match name
    {
        Some(name) => format!("条目[{index}]（第 {} 条，name={name:?}）：{reason}", index + 1),
        None => format!("条目[{index}]（第 {} 条）：{reason}", index + 1),
    }
}

/// 解析并严格校验单个清单条目；hand-written JSON 与删除包快照共用同一规则。
fn parse_item_value(value: &serde_json::Value, index: usize) -> Result<ManifestItem, String>
{
    let object = value.as_object().ok_or_else(|| invalid_item(index, None, "条目必须是 JSON 对象"))?;
    let raw_name = object.get("name");
    let name = match raw_name
    {
        None => return Err(invalid_item(index, None, "缺少必填字段 name")),
        Some(serde_json::Value::String(name)) =>
        {
            if name.is_empty() || name.trim() != name
            {
                return Err(invalid_item(index, None, "字段 name 不能为空或包含首尾空白"));
            }
            if name.contains(['/', '\\', '\0'])
            {
                return Err(invalid_item(index, Some(name), "字段 name 不能包含路径分隔符或空字符"));
            }
            name.as_str()
        }
        Some(_) => return Err(invalid_item(index, None, "字段 name 必须是字符串")),
    };
    let kind_text = match object.get("type")
    {
        None => return Err(invalid_item(index, Some(name), "缺少必填字段 type")),
        Some(serde_json::Value::String(value)) => value.as_str(),
        Some(_) => return Err(invalid_item(index, Some(name), "字段 type 必须是字符串")),
    }; // 真实内容类型只接受四个明确取值。
    let kind = match kind_text
    {
        "text" => CollectKind::Text,
        "image" => CollectKind::Image,
        "media" => CollectKind::Media,
        "file" => CollectKind::File,
        other => return Err(invalid_item(index, Some(name), &format!("字段 type 非法：{other:?}（只允许 text、image、media、file）"))),
    };
    let path = match object.get("path")
    {
        None => return Err(invalid_item(index, Some(name), "缺少必填字段 path")),
        Some(serde_json::Value::String(value)) => value.clone(),
        Some(_) => return Err(invalid_item(index, Some(name), "字段 path 必须是字符串")),
    }; // 无论收集箱内还是外部都必须保存完整规范绝对路径。
    if let Err(reason) = validate_stored_path(&path)
    {
        return Err(invalid_item(index, Some(name), &format!("字段 path 非法：{reason}，值={path:?}")));
    }
    let source_value = match object.get("source")
    {
        None => return Err(invalid_item(index, Some(name), "缺少必填字段 source")),
        Some(serde_json::Value::Object(value)) => value,
        Some(_) => return Err(invalid_item(index, Some(name), "字段 source 必须是对象")),
    }; // 来源对象同时保存收入方式与原始来源。
    let source_kind_text = match source_value.get("kind")
    {
        None => return Err(invalid_item(index, Some(name), "缺少必填字段 source.kind")),
        Some(serde_json::Value::String(value)) => value.as_str(),
        Some(_) => return Err(invalid_item(index, Some(name), "字段 source.kind 必须是字符串")),
    };
    let source_kind = CollectSourceKind::parse(source_kind_text).ok_or_else(|| invalid_item(index, Some(name), &format!("字段 source.kind 非法：{source_kind_text:?}（只允许 text、url、imageData、copy、move、link）")))?;
    let origin = match source_value.get("origin")
    {
        None => return Err(invalid_item(index, Some(name), "缺少必填字段 source.origin")),
        Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(value)) => Some(value.clone()),
        Some(_) => return Err(invalid_item(index, Some(name), "字段 source.origin 必须是字符串或 null")),
    };
    let created_unix_ms = match object.get("createdUnixMs")
    {
        None => return Err(invalid_item(index, Some(name), "缺少必填字段 createdUnixMs")),
        Some(value) => value.as_i64().ok_or_else(|| invalid_item(index, Some(name), "字段 createdUnixMs 必须是整数"))?,
    }; // 创建时间用于排序与恢复，不依赖文件系统时间。
    let pinned = match object.get("pinned")
    {
        None => return Err(invalid_item(index, Some(name), "缺少必填字段 pinned")),
        Some(serde_json::Value::Bool(value)) => *value,
        Some(_) => return Err(invalid_item(index, Some(name), "字段 pinned 必须是布尔值")),
    };
    // 类型、来源与命名必须自洽：文本项是 .md 且只能由 text/url 产生；无路径图像数据只能是图片。
    if kind == CollectKind::Text && !name.ends_with(".md")
    {
        return Err(invalid_item(index, Some(name), "文本项的 name 必须以 .md 结尾"));
    }
    if kind == CollectKind::Text && !matches!(source_kind, CollectSourceKind::Text | CollectSourceKind::Url)
    {
        return Err(invalid_item(index, Some(name), "文本项的 source.kind 只能为 text 或 url"));
    }
    if kind != CollectKind::Text && matches!(source_kind, CollectSourceKind::Text | CollectSourceKind::Url)
    {
        return Err(invalid_item(index, Some(name), "非文本项的 source.kind 不能为 text 或 url"));
    }
    if source_kind == CollectSourceKind::ImageData && kind != CollectKind::Image
    {
        return Err(invalid_item(index, Some(name), "imageData 来源的 type 必须为 image"));
    }
    Ok(ManifestItem { name: name.to_string(), kind, path, source: CollectSource { kind: source_kind, origin }, created_unix_ms, pinned })
}

/// 解析整份清单；损坏 JSON、未知版本、字段缺失或非法、重名与相对路径均返回明确原因。
fn parse_manifest(bytes: &[u8], path: &Path) -> io::Result<CollectManifest>
{
    let fail = |reason: String| io::Error::new(io::ErrorKind::InvalidData, format!("收集清单无效，路径={}，原因={reason}", path.display())); // 统一保留文件位置便于定位。
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|error| fail(format!("JSON 解析失败：{error}")))?;
    let object = value.as_object().ok_or_else(|| fail("顶层必须是 JSON 对象".into()))?;
    let version_value = object.get("version").ok_or_else(|| fail("缺少必填字段 version".into()))?; // 版本缺失不猜测格式。
    let version = version_value.as_u64().ok_or_else(|| fail(format!("字段 version 必须是整数，值={version_value}")))?;
    if version != u64::from(MANIFEST_VERSION)
    {
        return Err(fail(format!("不支持的清单版本 {version}，当前仅支持 {MANIFEST_VERSION}")));
    }
    let items_value = object.get("items").ok_or_else(|| fail("缺少必填字段 items".into()))?;
    let items_array = items_value.as_array().ok_or_else(|| fail("字段 items 必须是数组".into()))?;
    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut items = Vec::with_capacity(items_array.len()); // 按原始顺序保留条目，显示顺序在投影时统一排序。
    for (index, value) in items_array.iter().enumerate()
    {
        let item = parse_item_value(value, index).map_err(fail)?;
        let key = item.name.to_lowercase(); // Windows 文件名不区分大小写，同名不同大小写也按重名拒绝。
        if let Some(previous) = seen.insert(key, index)
        {
            return Err(fail(invalid_item(index, Some(&item.name), &format!("name 与条目[{previous}] 重复"))));
        }
        items.push(item);
    }
    Ok(CollectManifest { version: MANIFEST_VERSION, items })
}

/// 读取当前清单；文件缺失返回空清单，损坏或非法时保留原文件并返回原因。
pub(crate) fn load(config: &Path) -> io::Result<CollectManifest>
{
    let path = manifest_file(config);
    match fs::read(&path)
    {
        Ok(bytes) => parse_manifest(&bytes, &path),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(CollectManifest::empty()),
        Err(error) => Err(io::Error::new(error.kind(), format!("读取收集清单失败，路径={}，原因={error}", path.display()))),
    }
}

/// 解析删除包中的完整条目快照；复用清单条目的严格校验。
pub(crate) fn parse_backup_item(bytes: &[u8], package: &Path) -> io::Result<ManifestItem>
{
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|error| io::Error::new(io::ErrorKind::InvalidData, format!("删除包条目快照损坏，路径={}，原因={error}", package.display())))?;
    parse_item_value(&value, 0).map_err(|reason| io::Error::new(io::ErrorKind::InvalidData, format!("删除包条目快照无效，路径={}，原因={reason}", package.display())))
}

/// 用同目录独占临时文件、完整写入并刷盘后原子替换清单；失败保留旧清单。
pub(crate) fn write_manifest(path: &Path, manifest: &CollectManifest) -> io::Result<()>
{
    let parent = path.parent().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "收集清单路径缺少父目录"))?; // 临时文件必须与清单同目录才能原子替换。
    fs::create_dir_all(parent)?;
    let bytes = serde_json::to_vec_pretty(manifest).map_err(io::Error::other)?; // 可读缩进格式，便于用户核对。
    let temporary = parent.join(format!("{MANIFEST_FILE}.{}.tmp", crate::backend::infrastructure::tools::time::next_timeline_timestamp())); // 独占临时文件名避免并发写者互相覆盖。
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temporary)?;
    let written = (|| -> io::Result<()> {
        file.write_all(&bytes)?;
        file.write_all(b"\n")?;
        file.sync_all()
    })(); // 完整写入并刷盘后才允许发布。
    drop(file);
    let result = written.and_then(|()| crate::backend::platform::windows::replace_file_atomic(temporary.as_os_str(), path.as_os_str()));
    if result.is_err()
    {
        let _ = fs::remove_file(&temporary); // 失败清理本次临时文件，旧清单保持完整。
    }
    result
}

/// 提交清单到当前数据目录。
pub(crate) fn commit(config: &Path, manifest: &CollectManifest) -> io::Result<()>
{
    if manifest.version != MANIFEST_VERSION
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "收集清单版本无效"));
    }
    write_manifest(&manifest_file(config), manifest)
}

/// 将清单条目投影为对外的 CollectItem：正文只从文本项 path 读取，available 每次按磁盘事实计算。
pub(crate) fn project_item(item: &ManifestItem) -> CollectItem
{
    let path = Path::new(&item.path);
    let mut content = String::new(); // 只有文本项读取 Markdown 正文，其他类型为空。
    let available = if item.kind == CollectKind::Text
    {
        match fs::read_to_string(path)
        {
            Ok(text) =>
            {
                content = text;
                true
            }
            Err(_) => false,
        }
    }
    else
    {
        fs::metadata(path).is_ok_and(|metadata| metadata.is_file()) && fs::File::open(path).is_ok()
    }; // 非文本项检查存在且可读的实际文件；不把源 origin 当路径。
    let display_name = if item.kind == CollectKind::Text
    {
        item.name.strip_suffix(".md").unwrap_or(&item.name).to_string()
    }
    else
    {
        item.name.clone()
    };
    CollectItem { name: item.name.clone(), kind: item.kind, storage: item.source.kind.storage(), display_name, path: Some(item.path.clone()), content, created_unix_ms: item.created_unix_ms, pinned: item.pinned, available }
}

/// 投影整个清单并按现有规则排序：置顶优先、创建时间倒序、名称次序。
pub(crate) fn list_items(config: &Path) -> io::Result<Vec<CollectItem>>
{
    with_manifest_lock(config, || {
        let manifest = load(config)?;
        let mut items = manifest.items.iter().map(project_item).collect::<Vec<_>>();
        items.sort_by(|left, right| right.pinned.cmp(&left.pinned).then(right.created_unix_ms.cmp(&left.created_unix_ms)).then(left.name.cmp(&right.name)));
        Ok(items)
    })
}

/// 按名称读取单条投影；清单缺失或没有该条目时返回不存在。
pub(crate) fn get_item(config: &Path, name: &str) -> io::Result<CollectItem>
{
    with_manifest_lock(config, || {
        let manifest = load(config)?;
        let item = manifest.find(name).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("收集项不存在：{name}")))?;
        Ok(project_item(item))
    })
}

/// 把位于旧 collect 前缀下的路径改写为新数据目录前缀；不匹配时保留原值。
fn rewrite_collect_prefix(value: &str, old_collect: &str, new_collect: &str) -> Option<String>
{
    let prefix = format!("{old_collect}\\"); // 只匹配旧 collect 根下的载荷，不做全目录任意替换。
    let head = value.get(..prefix.len())?;
    if !head.eq_ignore_ascii_case(&prefix)
    {
        return None;
    }
    Some(format!("{new_collect}{}", value.get(old_collect.len()..)?))
}

/// 迁移时改写单条清单/备份快照：受管条目的 path 与位于旧 collect 的 origin 跟随新目录，外部 link 与 URL 不变。
fn rewrite_migrated_item(item: &mut ManifestItem, old_collect: &str, new_collect: &str)
{
    if !item.source.kind.is_managed()
    {
        return;
    }
    if let Some(path) = rewrite_collect_prefix(&item.path, old_collect, new_collect)
    {
        item.path = path;
    }
    if let Some(origin) = &item.source.origin
        && let Some(rewritten) = rewrite_collect_prefix(origin, old_collect, new_collect)
    {
        item.source.origin = Some(rewritten);
    }
}

/// 数据目录迁移完成后改写目标里的 collect.json 与全部删除包条目快照中的受管旧前缀。
pub(crate) fn rewrite_migration(source_real: &Path, target_real: &Path) -> io::Result<()>
{
    let old_collect = path_string(&normalize_existing(source_real)?.join("collect")); // 迁移源的真实 collect 根。
    let target_root = normalize_existing(target_real)?;
    let new_collect = path_string(&target_root.join("collect")); // 迁移目标的新 collect 根。
    let manifest_path = target_root.join(MANIFEST_FILE);
    match fs::read(&manifest_path)
    {
        Ok(bytes) =>
        {
            let mut manifest = parse_manifest(&bytes, &manifest_path)?;
            for item in &mut manifest.items
            {
                rewrite_migrated_item(item, &old_collect, &new_collect);
            }
            write_manifest(&manifest_path, &manifest)?; // 改写后的清单同样原子替换。
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound =>
        {} // 没有清单时无需创建空文件。
        Err(error) => return Err(io::Error::new(error.kind(), format!("读取迁移收集清单失败，路径={}，原因={error}", manifest_path.display()))),
    }
    let backup_root = target_root.join("collect").join(BACKUP_DIR);
    let entries = match fs::read_dir(&backup_root)
    {
        Ok(entries) => entries.filter_map(Result::ok).collect::<Vec<_>>(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(error),
    }; // 删除包快照同样保存受管 path，恢复后必须仍指向新目录。
    for entry in entries
    {
        let package = entry.path();
        let snapshot = package.join(BACKUP_ENTRY_FILE);
        if !package.is_dir() || !snapshot.is_file()
        {
            continue;
        }
        let bytes = fs::read(&snapshot)?;
        let mut item = parse_backup_item(&bytes, &package)?;
        let before = item.clone();
        rewrite_migrated_item(&mut item, &old_collect, &new_collect);
        if item != before
        {
            let mut bytes = serde_json::to_vec_pretty(&item).map_err(io::Error::other)?;
            bytes.push(b'\n');
            let temporary = package.join(format!("{BACKUP_ENTRY_FILE}.{}.tmp", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
            let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temporary)?;
            let written = file.write_all(&bytes).and_then(|()| file.sync_all());
            drop(file);
            let result = written.and_then(|()| crate::backend::platform::windows::replace_file_atomic(temporary.as_os_str(), snapshot.as_os_str()));
            if result.is_err()
            {
                let _ = fs::remove_file(&temporary);
                result?;
            }
        }
    }
    Ok(())
}

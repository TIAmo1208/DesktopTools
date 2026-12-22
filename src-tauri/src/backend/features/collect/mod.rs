use chrono::Local;
use serde::Serialize;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
pub(crate) mod cleanup;
mod drop;
#[cfg(test)] mod drop_matrix;
mod items;
mod manifest;
mod references;
mod transfer;
pub(crate) use drop::{IncomingContent, receive, receive_with_progress};
pub(crate) use items::{CollectKind, CollectStorage, get_item, media_label};
pub(crate) use transfer::{CollectFailure, PreparedExport, ReceiveResult, prepare_export, receive_items};

/// 收集项共享的显示快照；name 是操作身份，不是外部源路径。`kind` 是内容类型，`storage` 由 list 的 source.kind 派生。
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CollectItem
{
    pub name: String,         // 清单中的稳定操作身份与可见名称基础。
    pub kind: CollectKind,    // 内容类型（文本/图片/媒体/其他文件），决定预览、打开与分组。
    pub storage: CollectStorage, // 保存方式（Markdown/根目录文件/外部链接），由清单 source.kind 派生。
    pub display_name: String, // 用户可读名称：文本去掉 .md，其他类型为 name。
    pub path: Option<String>, // 清单中的规范绝对路径；补全受管文件的完整路径，暂不可用仍保留。
    pub content: String,
    pub created_unix_ms: i64,
    pub pinned: bool,
    pub available: bool,
}

/// 返回配置目录下共享的 collect 目录。
pub fn directory(config: &Path) -> PathBuf { config.join("collect") }

/// 取得已创建且去除 verbatim 前缀的 collect 根目录，写入清单的受管绝对路径均基于它。
pub(super) fn ensured_root(config: &Path) -> io::Result<PathBuf>
{
    let root = directory(config);
    fs::create_dir_all(&root)?;
    manifest::normalize_existing(&root)
}

/// 读取本地图片原始字节，保留 GIF 动画并限制不可信文件的读取体积。
pub fn read_image(config: &Path, name: &str, reference: &str) -> io::Result<String>
{
    use base64::Engine;
    use std::io::Read;
    let root = directory(config); // 相对引用以 Markdown 所在目录为基准。
    let item = get_item(config, name)?; // 文件名或清单身份统一查清单。
    let path = if item.kind != CollectKind::Text
    {
        if item.kind != CollectKind::Image
        {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "收集项不是图片"));
        }
        PathBuf::from(item.path.as_deref().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "图片路径不可用"))?)
    }
    else if reference.starts_with("file:")
    {
        tauri::Url::parse(reference).ok().and_then(|url| url.to_file_path().ok()).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "图片文件 URL 无效"))?
    }
    else
    {
        root.join(reference)
    }; // 绝对路径由 Path::join 保留，支持仅链接模式。
    let mut bytes = Vec::new(); // 有界读取避免文件在检查后增长突破限制。
    fs::File::open(path)?.take(32 * 1024 * 1024 + 1).read_to_end(&mut bytes)?;
    if bytes.len() > 32 * 1024 * 1024
    {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "图片超过 32 MiB"));
    }
    let mime = if bytes.starts_with(b"\x89PNG\r\n\x1a\n")
    {
        "image/png"
    }
    else if bytes.starts_with(b"\xff\xd8\xff")
    {
        "image/jpeg"
    }
    else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")
    {
        "image/gif"
    }
    else if bytes.starts_with(b"BM")
    {
        "image/bmp"
    }
    else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")
    {
        "image/webp"
    }
    else if bytes.starts_with(b"\0\0\x01\0")
    {
        "image/x-icon"
    }
    else
    {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "不支持的图片格式"));
    }; // 不将任意文件作为可执行页面返回。
    Ok(format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(bytes)))
}

/// 读取当前收集项列表；缺失清单按空收集箱处理，首次新增时再创建 collect.json。
pub fn list(config: &Path) -> io::Result<Vec<CollectItem>>
{
    fs::create_dir_all(directory(config))?;
    list_existing(config)
}

/// 只读从 collect.json 投影条目，不做目录扫描、不读取旧 info.json 或 pinned.txt、不按缺失创建清单。
pub(crate) fn list_existing(config: &Path) -> io::Result<Vec<CollectItem>> { manifest::list_items(config) }

/// 创建一个带秒级时间名的空 Markdown 收集项，并在清单追加文本来源条目。
pub fn create(config: &Path, content: &str) -> io::Result<CollectItem>
{
    manifest::with_manifest_lock(config, || create_locked(config, content, manifest::CollectSourceKind::Text, None))
}

/// 新建文本收集项并记录来源（直接文本为 text，HTTP(S) 链接为 url 与原始 URL）。
pub(super) fn create_with_source(config: &Path, content: &str, source_kind: manifest::CollectSourceKind, origin: Option<String>) -> io::Result<CollectItem>
{
    if !matches!(source_kind, manifest::CollectSourceKind::Text | manifest::CollectSourceKind::Url)
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "文本收集项来源无效"));
    }
    manifest::with_manifest_lock(config, || create_locked(config, content, source_kind, origin))
}

/// 锁内创建：先独占写入 Markdown，再提交清单；清单失败时删除本次新建文件。
fn create_locked(config: &Path, content: &str, source_kind: manifest::CollectSourceKind, origin: Option<String>) -> io::Result<CollectItem>
{
    let mut state = manifest::load(config)?;
    let root = ensured_root(config)?;
    let base = Local::now().format("%Y-%m-%d-%H-%M-%S").to_string();
    let root_exists = directory(config);
    let mut index = 1;
    let (name, path) = loop
    {
        let suffix = if index == 1 { String::new() } else { format!("-{index}") };
        let candidate = format!("{base}{suffix}.md");
        let candidate_path = root_exists.join(&candidate);
        if !candidate_path.exists() && !state.items.iter().any(|item| item.name.eq_ignore_ascii_case(&candidate))
        {
            break (candidate, candidate_path);
        }
        index += 1;
    }; // 同时避开磁盘同名文件与清单已用名，不覆盖已有正文。
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
    let written = file.write_all(content.as_bytes()).and_then(|()| file.sync_all());
    drop(file);
    if let Err(error) = written
    {
        return Err(match fs::remove_file(&path)
        {
            Ok(()) => error,
            Err(cleanup_error) => io::Error::new(error.kind(), format!("{error}；回滚新建 Markdown 文件失败，未发布文件保留在 {}，原因={cleanup_error}", path.display())),
        });
    }
    let item = manifest::ManifestItem { name, kind: CollectKind::Text, path: manifest::path_string(&root.join(Path::new(&path).file_name().unwrap_or_default())), source: manifest::CollectSource { kind: source_kind, origin }, created_unix_ms: now_ms(), pinned: false };
    state.items.push(item.clone());
    if let Err(error) = manifest::commit(config, &state)
    {
        return Err(match fs::remove_file(&path)
        {
            Ok(()) => error,
            Err(cleanup_error) => io::Error::new(error.kind(), format!("{error}；清单写入失败且回滚新建 Markdown 文件失败，未发布文件保留在 {}，原因={cleanup_error}", path.display())),
        }); // 清单未发布，回收本次受管 Markdown；回收失败则明确报告保留位置。
    }
    Ok(manifest::project_item(&item))
}

/// 覆盖保存指定文本收集项的 Markdown 正文；不修改清单。
pub fn save(config: &Path, name: &str, content: &str) -> io::Result<()>
{
    manifest::with_manifest_lock(config, || {
        let state = manifest::load(config)?;
        let item = state.find(name).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("收集项不存在：{name}")))?;
        if item.kind != CollectKind::Text
        {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "收集项不是文本"));
        }
        let root = ensured_root(config)?;
        let expected = safe_file(&root, name)?;
        if !manifest::same_path(Path::new(&item.path), &expected)
        {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "文本收集项路径无效"));
        }
        write_markdown_atomic(&expected, content)
    })
}

/// 同卷独占临时文件完整写入并刷盘后原子替换 Markdown 正文。
fn write_markdown_atomic(target: &Path, content: &str) -> io::Result<()>
{
    let temporary = target.with_extension(format!("md.{}.tmp", crate::backend::infrastructure::tools::time::next_timeline_timestamp())); // 同卷独占临时文件。
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temporary)?; // 失败不截断正文。
    let result = file.write_all(content.as_bytes()).and_then(|()| file.sync_all()); // 完整写入后才替换。
    drop(file);
    let result = result.and_then(|()| crate::backend::platform::windows::replace_file_atomic(temporary.as_os_str(), target.as_os_str())); // 沿用既有原子替换。
    if result.is_err()
    {
        let _ = fs::remove_file(&temporary);
    }
    result
}

/// 测试用的不限制大小包装；生产入口按当前偏好传入限制。
#[cfg(test)]
fn import_resource(config: &Path, name: &str, source: &Path, mode: &str) -> io::Result<String>
{
    import_resource_with_limit(config, name, source, mode, 0)
}

/// 带复制/移动大小限制的图片收入：copy/move 超过限制时与 link 一样只返回源文件的绝对路径，不复制也不移动。
pub fn import_resource_with_limit(config: &Path, name: &str, source: &Path, mode: &str, limit_bytes: u64) -> io::Result<String>
{
    let resource_dir = resource_directory(config, name)?; // 先校验所属文本收集项，再执行源文件操作。
    let source = source.canonicalize()?;
    if !source.is_file()
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "图片路径无效"));
    }
    if mode != "copy" && mode != "move" && mode != "link"
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "文件收入方式无效"));
    }
    let over_limit = mode != "link" && limit_bytes > 0 && fs::metadata(&source)?.len() > limit_bytes; // 0 表示不限制；link 本来就不复制移动。
    if mode == "link" || over_limit
    {
        return Ok(manifest::path_string(&manifest::strip_verbatim(&source)));
    }
    fs::create_dir_all(&resource_dir)?;
    let file_name = source.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "图片文件名无效"))?;
    let source_parent = source.parent().and_then(|parent| parent.canonicalize().ok()); // 外部图片的真实父目录。
    let resource_root = resource_dir.canonicalize()?; // 当前条目的真实资源目录。
    if source_parent.as_deref() == Some(resource_root.as_path())
    {
        return Ok(format!("{}/{}", resource_dir.file_name().unwrap().to_string_lossy(), file_name.to_string_lossy()));
    }
    let target = unique_resource_path(&resource_dir, file_name);
    if mode == "copy"
    {
        fs::copy(&source, &target)?;
    }
    else
    {
        crate::backend::platform::windows::move_resource_file(&source, &target)?;
    }
    cleanup::record(&resource_dir, &target);
    Ok(format!("{}/{}", resource_dir.file_name().unwrap().to_string_lossy(), target.file_name().unwrap().to_string_lossy()))
}

/// 渲染后图片引用按文件收入：超限时同样退为指向源文件的绝对路径引用。
pub fn import_rendered_resource_with_limit(config: &Path, name: &str, reference: &str, mode: &str, limit_bytes: u64) -> io::Result<String>
{
    let reference = reference.trim();
    let source = if Path::new(reference).is_absolute()
    {
        PathBuf::from(reference)
    }
    else
    {
        directory(config).join(reference)
    };
    import_resource_with_limit(config, name, &source, mode, limit_bytes)
}

/// 将剪贴板图片字节写入条目的同名资源目录。
pub fn write_resource_bytes(config: &Path, name: &str, file_name: &str, bytes: &[u8]) -> io::Result<String>
{
    let resource_dir = resource_directory(config, name)?; // 剪贴板和文件导入采用同一归属校验。
    let safe_name = Path::new(file_name).file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "图片文件名无效"))?;
    if safe_name.to_string_lossy().contains([':', '\0'])
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "图片文件名无效"));
    }
    fs::create_dir_all(&resource_dir)?;
    let target = unique_resource_path(&resource_dir, safe_name);
    fs::write(&target, bytes)?;
    cleanup::record(&resource_dir, &target);
    Ok(format!("{}/{}", resource_dir.file_name().unwrap().to_string_lossy(), target.file_name().unwrap().to_string_lossy()))
}

/// 资源必须归属清单中现存文本收集项的同名旁侧目录，拒绝路径越界、清单重定向与删除包目录冲突。
fn resource_directory(config: &Path, name: &str) -> io::Result<PathBuf>
{
    let root = directory(config).canonicalize()?; // 当前共享目录的真实路径。
    let state = manifest::with_manifest_lock(config, || manifest::load(config))?; // 资源归属以清单里的文本条目为前提，读取同样经过清单锁。
    let entry = state.find(name).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("收集项不存在：{name}")))?;
    if entry.kind != CollectKind::Text
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "收集项不是文本"));
    }
    let item = safe_file(&root, name)?; // 复用 Markdown 文件名校验。
    let real_item = item.canonicalize()?; // 失效条目不能产生孤立资源。
    if !real_item.is_file() || real_item.parent() != Some(root.as_path())
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "收集项资源归属无效"));
    }
    if !manifest::same_path(&manifest::strip_verbatim(&real_item), Path::new(&entry.path))
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "收集项资源归属无效"));
    } // 清单 path 必须指向同一个受管 Markdown，不能改指外部文件。
    let stem = item.file_stem().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "收集项名称无效"))?; // 只移除末尾的 Markdown 扩展名。
    if stem == "." || stem == ".." || stem.to_string_lossy().eq_ignore_ascii_case("backup")
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "收集项资源目录名称无效"));
    }
    let resource = root.join(stem); // 受限的直接子目录。
    if resource.exists() && (!resource.is_dir() || resource.canonicalize()? != resource)
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "收集项资源目录不能重定向"));
    }
    Ok(resource)
}

fn unique_resource_path(root: &Path, name: &std::ffi::OsStr) -> PathBuf
{
    let stem = Path::new(name).file_stem().and_then(|value| value.to_str()).unwrap_or("image");
    let extension = Path::new(name).extension().and_then(|value| value.to_str()).map(|value| format!(".{value}")).unwrap_or_default();
    let mut index = 1;
    loop
    {
        let suffix = if index == 1 { String::new() } else { format!("-{index}") };
        let path = root.join(format!("{stem}{suffix}{extension}"));
        if !path.exists()
        {
            return path;
        }
        index += 1;
    }
}

/// 文本重命名：移动 `.md` 与同名资源目录、改写引用，成功后再更新清单 name/path，保留创建时间与置顶。
pub fn rename(config: &Path, old: &str, new: &str, draft: Option<&str>) -> io::Result<String>
{
    manifest::with_manifest_lock(config, || rename_locked(config, old, new, draft))
}

/// 锁内重命名；文件或清单任一步失败都回滚本次移动与正文改写。
fn rename_locked(config: &Path, old: &str, new: &str, draft: Option<&str>) -> io::Result<String>
{
    let mut state = manifest::load(config)?;
    let index = state.position(old).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("收集项不存在：{old}")))?;
    if state.items[index].kind != CollectKind::Text
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "仅文本收集项支持重命名"));
    }
    let root = ensured_root(config)?;
    let source = root.join(old);
    if !manifest::same_path(Path::new(&state.items[index].path), &source)
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "文本收集项路径无效"));
    }
    let target_name = sanitize_name(new)?;
    let target = root.join(&target_name);
    if target.exists() || state.items.iter().any(|item| item.name.eq_ignore_ascii_case(&target_name))
    {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "收集项名称已存在"));
    }
    let old_resource_name = source.file_stem().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "原收集项名称无效"))?.to_string_lossy().into_owned();
    let new_resource_name = target.file_stem().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "新收集项名称无效"))?.to_string_lossy().into_owned();
    let resource = root.join(&old_resource_name);
    let target_resource = root.join(&new_resource_name);
    if resource.exists() && target_resource.exists()
    {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "收集项资源目录已存在"));
    }
    let content = fs::read_to_string(&source)?;
    let resource_exists = resource.exists(); // 磁盘内容和草稿只随实际资源目录移动而改写。
    fs::rename(&source, &target)?;
    if resource_exists
    {
        if let Err(error) = fs::rename(&resource, &target_resource)
        {
            let mut failures = Vec::new();
            rollback_rename_or_record(&mut failures, "恢复 Markdown 原名", &target, &source);
            return Err(rollback_failure_error(error, &failures));
        }
        let new_content = references::rename_resources(&content, &old_resource_name, &new_resource_name); // 只修改真实链接目标。
        let temporary = target.with_extension("md.rename.tmp"); // 同卷临时文件，不截断已有正文。
        let written = (|| -> io::Result<()> {
            let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&temporary)?; // 不覆盖其他操作的临时文件。
            let result = (|| -> io::Result<()> {
                file.write_all(new_content.as_bytes())?;
                file.sync_all()
            })(); // 完整写入后才允许替换。
            drop(file);
            let result = result.and_then(|()| crate::backend::platform::windows::replace_file_atomic(temporary.as_os_str(), target.as_os_str())); // 复用现有原子替换能力。
            if result.is_err()
            {
                let _ = fs::remove_file(&temporary);
            }
            result
        })(); // 写入失败时原 Markdown 保持完整。
        if let Err(error) = written
        {
            let mut failures = Vec::new();
            rollback_rename_or_record(&mut failures, "恢复资源目录原名", &target_resource, &resource);
            rollback_rename_or_record(&mut failures, "恢复 Markdown 原名", &target, &source);
            return Err(rollback_failure_error(error, &failures));
        }
    }
    state.items[index].name = target_name.clone();
    state.items[index].path = manifest::path_string(&target);
    if let Err(error) = manifest::commit(config, &state)
    {
        // 清单写入失败时逐项确认恢复资源目录、文件名与原正文；任一失败都如实上报保留位置，不静默吞掉。
        let mut failures = Vec::new();
        if resource_exists
        {
            rollback_rename_or_record(&mut failures, "恢复资源目录原名", &target_resource, &resource);
        }
        let md_restored = match rollback_rename(&target, &source)
        {
            Ok(()) => true,
            Err(rollback_error) =>
            {
                failures.push(format!("恢复 Markdown 原名：{} → {}，原因={rollback_error}，数据仍在 {}", target.display(), source.display(), target.display()));
                false
            }
        };
        // 只有确认 Markdown 已回到旧位置才改回原正文，避免误写回滚失败时被别人占用/新建的原路径。
        if resource_exists && md_restored
        {
            if let Err(rollback_error) = write_markdown_atomic(&source, &content)
            {
                failures.push(format!("恢复原正文失败：路径={}，原因={rollback_error}，数据仍在 {}", source.display(), source.display()));
            }
        }
        return Err(rollback_failure_error(error, &failures));
    }
    Ok(
        if resource_exists
        {
            references::rename_resources(draft.unwrap_or(&content), &old_resource_name, &new_resource_name)
        }
        else
        {
            draft.unwrap_or(&content).to_string()
        },
    )
}

/// 切换置顶状态：只改清单 pinned，不触碰任何载荷文件。
pub fn set_pinned(config: &Path, name: &str, pinned: bool) -> io::Result<()>
{
    manifest::with_manifest_lock(config, || {
        let mut state = manifest::load(config)?;
        let index = state.position(name).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("收集项不存在：{name}")))?;
        if state.items[index].pinned != pinned
        {
            state.items[index].pinned = pinned;
            manifest::commit(config, &state)?;
        }
        Ok(())
    })
}

/// 显式清理只按删除备份流程移除 `source.kind=link` 且当前不可用的条目，绝不动外部源文件。
pub(crate) fn clean_unavailable_mappings(config: &Path) -> io::Result<usize>
{
    manifest::with_manifest_lock(config, || {
        let mut removed = 0;
        loop
        {
            let state = manifest::load(config)?;
            let candidate = state.items.iter().find(|item| item.source.kind == manifest::CollectSourceKind::Link && !manifest::project_item(item).available).map(|item| item.name.clone()); // 清理由清单来源与磁盘事实共同决定。
            let Some(name) = candidate
            else
            {
                break;
            };
            delete_locked(config, &name)?; // 锁内再次确认后按删除流程写备份并移除条目。
            removed += 1;
        }
        Ok(removed)
    })
}

/// 删除条目：先写完整 entry.json 快照，再把受管载荷（文本含同名资源目录）移入 backup 删除包，成功后才提交清单。
pub fn delete(config: &Path, name: &str) -> io::Result<()>
{
    manifest::with_manifest_lock(config, || delete_locked(config, name))
}

/// 回滚失败时保留的删除包标记；带标记的包不参与自动恢复与自动清理，只能由用户按错误路径手动恢复。
const RECOVERY_MARKER_FILE: &str = "recovery.json";

#[cfg(test)]
thread_local! {
    /// 测试线程内注入回滚改名失败次数；生产构建不包含此变量。
    static INJECTED_ROLLBACK_FAILURES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// 回滚专用的改名入口；测试可在线程内注入失败，用于验证真实删除/恢复流程的回滚失败分支。
fn rollback_rename(from: &Path, to: &Path) -> io::Result<()>
{
    #[cfg(test)]
    {
        let fail = INJECTED_ROLLBACK_FAILURES.with(|remaining| {
            let count = remaining.get();
            if count > 0
            {
                remaining.set(count - 1);
                true
            }
            else
            {
                false
            }
        });
        if fail
        {
            return Err(io::Error::other(format!("测试注入：回滚改名失败，{} → {}", from.display(), to.display())));
        }
    }
    fs::rename(from, to)
}

/// 一次回滚改名失败记录：当前文件位置、目标位置与失败原因。
type FailedRollbackMove = (PathBuf, PathBuf, io::Error);

/// 失败回滚的错误汇总：原操作错误保留 kind，回滚失败逐项列出，绝不吞掉。
fn rollback_failure_error(original: io::Error, failures: &[String]) -> io::Error
{
    if failures.is_empty()
    {
        return original;
    }
    io::Error::new(original.kind(), format!("{original}；回滚未完全成功，请勿删除下列保留位置：{}", failures.join("；")))
}

/// 记录单次改名回滚结果；失败时保留源位置说明，成功与否都不影响后续项继续尝试回滚。
fn rollback_rename_or_record(failures: &mut Vec<String>, label: &str, from: &Path, to: &Path)
{
    if let Err(error) = rollback_rename(from, to)
    {
        failures.push(format!("{label}：{} → {}，原因={error}，数据仍在 {}", from.display(), to.display(), from.display()));
    }
}

/// 逐项逆序回滚本次删除移入删除包的载荷；全部尝试一遍，返回未还原项，调用方据此决定能否清理包。
fn rollback_delete_moves(moved: &[(PathBuf, PathBuf)]) -> Vec<FailedRollbackMove>
{
    let mut failures = Vec::new();
    for (from, to) in moved.iter().rev()
    {
        if let Err(error) = rollback_rename(from, to)
        {
            failures.push((from.clone(), to.clone(), error));
        }
    }
    failures
}

/// 把无法完整回滚的删除包标记为人工恢复包：保留全部剩余载荷，恢复标记让自动恢复与自动清理跳过它。
fn quarantine_failed_package(package: &Path, operation: &str, original: &io::Error, failures: &[FailedRollbackMove]) -> io::Result<()>
{
    let details = serde_json::json!(
    {
        "operation": operation,
        "originalError": original.to_string(),
        "package": package.to_string_lossy(),
        "rollbackFailures": failures.iter().map(|(from, to, error)| serde_json::json!({ "from": from.to_string_lossy(), "to": to.to_string_lossy(), "error": error.to_string() })).collect::<Vec<_>>(),
    });
    let bytes = serde_json::to_vec_pretty(&details).map_err(io::Error::other)?;
    let path = package.join(RECOVERY_MARKER_FILE);
    let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&path)?;
    let result = file.write_all(&bytes).and_then(|()| file.sync_all());
    drop(file);
    result
}

/// 回滚失败时返回带包路径、未还原项与标记状态的明确错误；调用方绝不能删除这个包。
fn retained_package_error(original: io::Error, operation: &str, package: &Path, failures: &[FailedRollbackMove], marker_error: Option<&io::Error>) -> io::Error
{
    let details = failures.iter().map(|(from, to, error)| format!("{} → {}，原因={error}", from.display(), to.display())).collect::<Vec<_>>().join("；");
    let mut message = format!("{original}；回滚{operation}有 {} 项未还原，删除包已保留用于恢复，请勿删除：{}；未还原项：{details}", failures.len(), package.display());
    if let Some(error) = marker_error
    {
        message.push_str(&format!("；恢复标记写入失败：{error}"));
    }
    io::Error::new(original.kind(), message)
}

/// 锁内删除；外部 link 只移除清单条目。先写完整快照再移动载荷；失败时逐项确认回滚，仅全部还原才清理删除包。
fn delete_locked(config: &Path, name: &str) -> io::Result<()>
{
    let mut state = manifest::load(config)?;
    let index = state.position(name).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("收集项不存在：{name}")))?;
    let item = state.items[index].clone();
    let root = ensured_root(config)?;
    let backup_root = root.join(manifest::BACKUP_DIR);
    fs::create_dir_all(&backup_root)?;
    let stamp = Local::now().format("%Y-%m-%d-%H-%M-%S").to_string();
    let package = unique_backup_package(&backup_root, &stamp);
    fs::create_dir_all(&package)?;
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new(); // 已移入备份的载荷及其原位置。
    let result: io::Result<()> = (|| {
        let entry_path = package.join(manifest::BACKUP_ENTRY_FILE);
        let mut file = fs::OpenOptions::new().write(true).create_new(true).open(&entry_path)?;
        let written = file.write_all(&serde_json::to_vec_pretty(&item).map_err(io::Error::other)?).and_then(|()| file.sync_all()); // 先保存删除包完整快照，后续任何回滚失败都留下可识别的记录。
        drop(file);
        written?;
        if item.source.kind.is_managed()
        {
            let payload = PathBuf::from(&item.path);
            let expected = root.join(&item.name);
            if !manifest::same_path(&payload, &expected)
            {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "受管收集项路径无效"));
            } // 受管载荷只允许位于 collect 根目录下，按清单完整绝对路径定位。
            if !payload.is_file()
            {
                return Err(io::Error::new(io::ErrorKind::NotFound, "收集项不存在"));
            }
            let package_payload = package.join(&item.name);
            fs::rename(&payload, &package_payload)?;
            moved.push((package_payload, payload));
            if item.kind == CollectKind::Text
            {
                let stem = markdown_stem(name);
                let resource = root.join(&stem);
                if resource.is_dir()
                {
                    let package_resource = package.join(&stem);
                    fs::rename(&resource, &package_resource)?;
                    moved.push((package_resource, resource));
                }
            }
        }
        state.items.remove(index);
        manifest::commit(config, &state)?;
        Ok(())
    })();
    if let Err(error) = result
    {
        let failures = rollback_delete_moves(&moved);
        if failures.is_empty()
        {
            if let Err(cleanup_error) = fs::remove_dir_all(&package)
            {
                crate::log_warn!("收集箱：删除失败后已还原载荷，但清理临时删除包失败，路径={}，原因={cleanup_error}", package.display());
            }
            return Err(error);
        }
        let marker_error = quarantine_failed_package(&package, "删除", &error, &failures).err(); // 任何未还原项都保留整个包，绝不删除唯一副本。
        return Err(retained_package_error(error, "删除", &package, &failures, marker_error.as_ref()));
    }
    if let Err(error) = prune_backups(&backup_root)
    {
        crate::log_warn!("收集箱：清理旧删除包失败，原因={error}");
    }
    Ok(())
}

/// 恢复最近删除的一项：保留 name/type/path/source/createdUnixMs/pinned，冲突拒绝覆盖。
pub fn restore_latest(config: &Path) -> io::Result<Option<CollectItem>>
{
    manifest::with_manifest_lock(config, || restore_latest_locked(config))
}

/// 锁内恢复：受管载荷从最近删除包移回原 path（文本连同资源目录），完成后把快照重新加入清单。
fn restore_latest_locked(config: &Path) -> io::Result<Option<CollectItem>>
{
    let mut state = manifest::load(config)?;
    let root = ensured_root(config)?;
    let backup_root = root.join(manifest::BACKUP_DIR);
    let mut entries = backup_packages(&backup_root)?;
    let Some(entry) = entries.pop()
    else
    {
        return Ok(None);
    };
    let package = entry.path();
    let item = manifest::parse_backup_item(&fs::read(package.join(manifest::BACKUP_ENTRY_FILE))?, &package)?;
    if state.items.iter().any(|existing| existing.name.eq_ignore_ascii_case(&item.name))
    {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "恢复目标已存在"));
    }
    let mut moved: Vec<(PathBuf, PathBuf)> = Vec::new(); // 从包内移回原位置的载荷，清单失败时移回包内。
    let result: io::Result<()> = (|| {
        if item.source.kind.is_managed()
        {
            let target = root.join(&item.name);
            if !manifest::same_path(Path::new(&item.path), &target)
            {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "受管收集项路径无效"));
            }
            if target.exists()
            {
                return Err(io::Error::new(io::ErrorKind::AlreadyExists, "恢复目标已存在"));
            }
            let payload = package.join(&item.name);
            if !payload.is_file()
            {
                return Err(io::Error::new(io::ErrorKind::NotFound, "删除包缺少收集项文件"));
            }
            if item.kind == CollectKind::Text
            {
                let stem = markdown_stem(&item.name);
                let package_resource = package.join(&stem);
                let target_resource = root.join(&stem);
                if target_resource.exists()
                {
                    return Err(io::Error::new(io::ErrorKind::AlreadyExists, "恢复目标已存在"));
                }
                if package_resource.is_dir()
                {
                    fs::rename(&package_resource, &target_resource)?;
                    moved.push((package_resource, target_resource));
                }
            }
            fs::rename(&payload, &target)?;
            moved.push((payload, target));
        }
        state.items.push(item.clone());
        manifest::commit(config, &state)?;
        Ok(())
    })();
    if let Err(error) = result
    {
        let mut failures = Vec::new();
        for (package_path, restored_path) in moved.iter().rev()
        {
            if let Err(rollback_error) = rollback_rename(restored_path, package_path)
            {
                failures.push((restored_path.clone(), package_path.clone(), rollback_error));
            }
        }
        if failures.is_empty()
        {
            return Err(error);
        }
        let marker_error = quarantine_failed_package(&package, "恢复", &error, &failures).err(); // 有载荷未能移回包内时保留包并标记，避免自动清理剩余唯一副本。
        return Err(retained_package_error(error, "恢复", &package, &failures, marker_error.as_ref()));
    }
    if let Err(error) = fs::remove_dir_all(&package)
    {
        crate::log_warn!("收集箱：恢复成功但清理已消费删除包失败，路径={}，原因={error}", package.display());
    }
    Ok(Some(manifest::project_item(&item)))
}

/// 返回 backup 下带合法条目快照的删除包，按删除先后排序（修改时间与名称次序）。
fn backup_packages(backup: &Path) -> io::Result<Vec<fs::DirEntry>>
{
    let mut entries = match fs::read_dir(backup)
    {
        Ok(entries) => entries.filter_map(Result::ok).filter(|entry| entry.path().is_dir() && entry.path().join(manifest::BACKUP_ENTRY_FILE).is_file() && !entry.path().join(RECOVERY_MARKER_FILE).exists()).collect::<Vec<_>>(),
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error),
    }; // 只识别新结构 entry.json 普通删除包；人工恢复包（带 recovery.json）与旧 info.json 均不参与自动恢复和自动清理。
    entries.sort_by_key(|entry| backup_order_key(&entry.file_name().to_string_lossy())); // 按时间戳与同名后缀序号排序，修改时间相同时仍保持删除先后。
    Ok(entries)
}

/// 删除包目录名形如 `YYYY-MM-DD-HH-MM-SS` 或追加 `-2`、`-3` 后缀；返回可比较的先后键。
fn backup_order_key(name: &str) -> (String, u64)
{
    if name.len() > 20
        && let Some(rest) = name.get(19..).and_then(|tail| tail.strip_prefix('-'))
        && let Ok(index) = rest.parse::<u64>()
    {
        return (name[..19].to_string(), index);
    }
    (name.to_string(), 1)
}

/// backup 最多保留十份有效删除包，超出时删除最旧者。
fn prune_backups(backup: &Path) -> io::Result<()>
{
    let mut entries = backup_packages(backup)?;
    while entries.len() > 10
    {
        let entry = entries.remove(0);
        fs::remove_dir_all(entry.path())?;
    }
    Ok(())
}

fn unique_backup_package(root: &Path, stamp: &str) -> PathBuf
{
    let mut next = 1u64; // 同一秒内只追加后续序号，不复用刚被清理的最旧目录名，保证名称先后与删除顺序一致。
    if let Ok(entries) = fs::read_dir(root)
    {
        for entry in entries.flatten()
        {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name == stamp
            {
                next = next.max(2);
            }
            else if let Some(index) = name.strip_prefix(stamp).and_then(|tail| tail.strip_prefix('-')).and_then(|tail| tail.parse::<u64>().ok())
            {
                next = next.max(index.saturating_add(1));
            }
        }
    }
    root.join(if next == 1 { stamp.to_string() } else { format!("{stamp}-{next}") })
}

/// 文本条目名对应的 Markdown 文件主名（同名资源目录名）。
fn markdown_stem(name: &str) -> String { name.strip_suffix(".md").unwrap_or(name).to_string() }

/// 数据目录迁移时改写 collect.json 与备份快照中的受管旧前缀。
pub(crate) fn rewrite_for_migration(source_real: &Path, target_real: &Path) -> io::Result<()> { manifest::rewrite_migration(source_real, target_real) }

fn now_ms() -> i64 { Local::now().timestamp_millis() }
fn sanitize_name(value: &str) -> io::Result<String>
{
    let value = value.trim();
    if value.is_empty() || value.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "收集项文件名无效"));
    }
    Ok(if value.ends_with(".md") { value.to_string() } else { format!("{value}.md") })
}
pub(crate) fn safe_file(root: &Path, name: &str) -> io::Result<PathBuf>
{
    let name = sanitize_name(name)?;
    let path = root.join(&name);
    if path.parent() != Some(root)
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "收集项路径无效"));
    }
    Ok(path)
}

#[cfg(test)]
mod tests
{
    use super::*;
    use std::sync::{Arc, atomic::{AtomicBool, Ordering}};

    /// 只读列表不创建任何文件；collect 目录里的未引用文件既不可见也不会被清理。
    #[test]
    fn readonly_list_never_creates_and_ignores_unreferenced_files()
    {
        let config = std::env::temp_dir().join(format!("collect-readonly-{}", std::process::id()));
        let _ = fs::remove_dir_all(&config);
        let root = directory(&config);
        assert!(list_existing(&config).unwrap().is_empty());
        assert!(!root.exists());
        assert!(!config.join("collect.json").exists());
        fs::create_dir_all(root.join("ordinary")).unwrap();
        fs::write(root.join("ordinary/nested.md"), "nested").unwrap();
        fs::write(root.join("stray.md"), "stray").unwrap();
        fs::write(root.join("stray.png"), b"\x89PNG\r\n\x1a\n").unwrap();
        fs::create_dir_all(root.join("items/item-1")).unwrap();
        fs::write(root.join("items/item-1/info.json"), "{\"kind\":\"file\",\"displayName\":\"旧映射\",\"sourcePath\":\"C:\\\\missing.txt\",\"createdUnixMs\":1}").unwrap();
        fs::write(root.join("pinned.txt"), "stray.md").unwrap();
        assert!(list_existing(&config).unwrap().is_empty(), "collect.json 是唯一入口，未引用文件不显示");
        let created = create(&config, "正文").unwrap();
        let listed = list_existing(&config).unwrap();
        assert_eq!(listed.len(), 1, "未引用文件不因创建新条目而显示");
        assert_eq!(listed[0].name, created.name);
        assert_eq!(listed[0].content, "正文");
        assert!(root.join("stray.md").exists() && root.join("stray.png").exists(), "不自动删除旧文件");
        let manifest: serde_json::Value = serde_json::from_slice(&fs::read(config.join("collect.json")).unwrap()).unwrap();
        assert_eq!(manifest["version"], 1);
        assert_eq!(manifest["items"][0]["name"], created.name.as_str());
        assert_eq!(manifest["items"][0]["type"], "text");
        assert_eq!(manifest["items"][0]["source"]["kind"], "text");
        assert!(manifest["items"][0]["source"]["origin"].is_null());
        assert_eq!(manifest["items"][0]["createdUnixMs"], created.created_unix_ms);
        assert_eq!(manifest["items"][0]["pinned"], false);
        let path = manifest["items"][0]["path"].as_str().unwrap();
        assert_eq!(Path::new(path), root.join(&created.name), "collect 内受管文本也写出完整绝对路径");
        fs::remove_dir_all(config).unwrap();
    }

    /// 缺失清单按空收集箱处理；合法样例投影出既有 CollectItem 字段与派生保存方式。
    #[test]
    fn manifest_projects_existing_shape_and_availability()
    {
        let base = std::env::temp_dir().join(format!("collect-manifest-project-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        let config = base.join("config");
        let root = directory(&config);
        fs::create_dir_all(&root).unwrap();
        let text_path = root.join("想法.md");
        let image_path = root.join("截图.png");
        fs::write(&text_path, "# 想法\n正文").unwrap();
        fs::write(&image_path, b"\x89PNG\r\n\x1a\n").unwrap();
        let missing_path = base.join("已移走.pdf");
        let manifest = serde_json::json!({
            "version": 1,
            "items": [
                { "name": "想法.md", "type": "text", "path": text_path.to_string_lossy(), "source": { "kind": "url", "origin": "https://example.com/" }, "createdUnixMs": 100, "pinned": false },
                { "name": "截图.png", "type": "image", "path": image_path.to_string_lossy(), "source": { "kind": "imageData", "origin": null }, "createdUnixMs": 300, "pinned": true },
                { "name": "已移走.pdf", "type": "file", "path": missing_path.to_string_lossy(), "source": { "kind": "link", "origin": missing_path.to_string_lossy() }, "createdUnixMs": 200, "pinned": false }
            ]
        });
        fs::write(config.join("collect.json"), serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
        let before = fs::read(config.join("collect.json")).unwrap();
        let items = list_existing(&config).unwrap();
        assert_eq!(items.iter().map(|item| item.name.as_str()).collect::<Vec<_>>(), vec!["截图.png", "已移走.pdf", "想法.md"], "置顶优先、创建时间倒序");
        let text = items.iter().find(|item| item.name == "想法.md").unwrap();
        assert_eq!((text.kind, text.storage), (CollectKind::Text, CollectStorage::Markdown));
        assert_eq!(text.display_name, "想法");
        assert_eq!(text.content, "# 想法\n正文");
        assert_eq!(text.path.as_deref(), Some(text_path.to_string_lossy().as_ref()));
        assert!(text.available);
        assert_eq!(text.created_unix_ms, 100);
        let image = items.iter().find(|item| item.name == "截图.png").unwrap();
        assert_eq!((image.kind, image.storage), (CollectKind::Image, CollectStorage::RootFile));
        assert_eq!(image.display_name, "截图.png");
        assert_eq!(image.content, "");
        assert!(image.pinned && image.available);
        let link = items.iter().find(|item| item.name == "已移走.pdf").unwrap();
        assert_eq!((link.kind, link.storage, link.available), (CollectKind::File, CollectStorage::Mapping, false));
        assert_eq!(link.path.as_deref(), Some(missing_path.to_string_lossy().as_ref()), "失效条目保留源路径");
        assert_eq!(fs::read(config.join("collect.json")).unwrap(), before, "读取不可用条目不回写清单");
        // 文本正文临时不可读时保留条目并标 available=false，恢复后重新可用。
        fs::remove_file(&text_path).unwrap();
        let unavailable = get_item(&config, "想法.md").unwrap();
        assert!(!unavailable.available);
        assert_eq!(unavailable.content, "");
        assert!(fs::read(config.join("collect.json")).is_ok_and(|bytes| bytes == before));
        fs::write(&text_path, "恢复").unwrap();
        assert!(get_item(&config, "想法.md").unwrap().available);
        fs::remove_dir_all(base).unwrap();
    }

    /// 损坏 JSON、未知版本、缺字段、重名、非法类型/来源与相对路径均报含位置的错误，不覆盖原文件。
    #[test]
    fn manifest_rejects_invalid_content_without_overwriting()
    {
        let base = std::env::temp_dir().join(format!("collect-manifest-invalid-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        let config = base.join("config");
        fs::create_dir_all(&config).unwrap();
        let manifest_path = config.join("collect.json");
        let abs = base.join("a.txt").to_string_lossy().into_owned();
        let valid_item = serde_json::json!({ "name": "a.txt", "type": "file", "path": abs, "source": { "kind": "link", "origin": abs }, "createdUnixMs": 1, "pinned": false });
        let cases: Vec<(Vec<u8>, &str)> = vec![
            (b"{ not json".to_vec(), "JSON 解析失败"),
            (serde_json::to_vec(&serde_json::json!({ "items": [] })).unwrap(), "缺少必填字段 version"),
            (serde_json::to_vec(&serde_json::json!({ "version": 2, "items": [] })).unwrap(), "不支持的清单版本 2"),
            (serde_json::to_vec(&serde_json::json!({ "version": "1", "items": [] })).unwrap(), "字段 version 必须是整数"),
            (serde_json::to_vec(&serde_json::json!({ "version": 1 })).unwrap(), "缺少必填字段 items"),
            (serde_json::to_vec(&serde_json::json!([1, 2])).unwrap(), "顶层必须是 JSON 对象"),
            (serde_json::to_vec(&serde_json::json!({ "version": 1, "items": [valid_item.clone(), valid_item.clone()] })).unwrap(), "重复"),
            (serde_json::to_vec(&serde_json::json!({ "version": 1, "items": [{ "name": "a.txt", "type": "file", "source": { "kind": "link", "origin": null }, "createdUnixMs": 1, "pinned": false }] })).unwrap(), "条目[0]（第 1 条，name=\"a.txt\"）：缺少必填字段 path"),
            (serde_json::to_vec(&serde_json::json!({ "version": 1, "items": [{ "name": "a.txt", "type": "link", "path": abs, "source": { "kind": "link", "origin": null }, "createdUnixMs": 1, "pinned": false }] })).unwrap(), "条目[0]（第 1 条，name=\"a.txt\"）：字段 type 非法"),
            (serde_json::to_vec(&serde_json::json!({ "version": 1, "items": [{ "name": "a.txt", "type": "file", "path": abs, "source": { "kind": "mapping", "origin": null }, "createdUnixMs": 1, "pinned": false }] })).unwrap(), "条目[0]（第 1 条，name=\"a.txt\"）：字段 source.kind 非法"),
            (serde_json::to_vec(&serde_json::json!({ "version": 1, "items": [{ "name": "a.txt", "type": "file", "path": "relative\\a.txt", "source": { "kind": "link", "origin": null }, "createdUnixMs": 1, "pinned": false }] })).unwrap(), "条目[0]（第 1 条，name=\"a.txt\"）：字段 path 非法：必须是绝对路径"),
            (serde_json::to_vec(&serde_json::json!({ "version": 1, "items": [{ "name": "a.txt", "type": "file", "path": abs, "source": { "kind": "link" }, "createdUnixMs": 1, "pinned": false }] })).unwrap(), "缺少必填字段 source.origin"),
            (serde_json::to_vec(&serde_json::json!({ "version": 1, "items": [{ "name": "note.txt", "type": "text", "path": abs, "source": { "kind": "text", "origin": null }, "createdUnixMs": 1, "pinned": false }] })).unwrap(), "文本项的 name 必须以 .md 结尾"),
            (serde_json::to_vec(&serde_json::json!({ "version": 1, "items": [{ "name": "a.txt", "type": "file", "path": abs, "source": { "kind": "text", "origin": null }, "createdUnixMs": 1, "pinned": false }] })).unwrap(), "非文本项的 source.kind 不能为 text 或 url"),
            (serde_json::to_vec(&serde_json::json!({ "version": 1, "items": [{ "name": "a.txt", "type": "file", "path": abs, "source": { "kind": "imageData", "origin": null }, "createdUnixMs": 1, "pinned": false }] })).unwrap(), "imageData 来源的 type 必须为 image"),
            (serde_json::to_vec(&serde_json::json!({ "version": 1, "items": [valid_item.clone(), { "name": "a.TXT", "type": "file", "path": abs, "source": { "kind": "link", "origin": null }, "createdUnixMs": 2, "pinned": false }] })).unwrap(), "条目[1]（第 2 条，name=\"a.TXT\"）：name 与条目[0] 重复"),
        ];
        for (bytes, expected) in cases
        {
            fs::write(&manifest_path, &bytes).unwrap();
            let error = list_existing(&config).unwrap_err().to_string();
            assert!(error.contains(expected), "期望包含 {expected:?}，实际：{error}");
            assert_eq!(fs::read(&manifest_path).unwrap(), bytes, "读取失败不得覆盖原清单：{expected}");
            assert!(create(&config, "不应创建").is_err());
            assert_eq!(fs::read(&manifest_path).unwrap(), bytes);
            assert_eq!(fs::read_dir(&config).unwrap().filter_map(Result::ok).count(), 1, "失败不留下新建文件");
        }
        let error = get_item(&config, "a.txt").unwrap_err().to_string();
        assert!(error.contains("收集清单无效"), "{error}");
        fs::remove_dir_all(base).unwrap();
    }

    /// 文本读取与资源引用使用新清单；非法归属继续拒绝，合法路径正常返回。
    #[test]
    fn local_images_preserve_references()
    {
        let config = std::env::temp_dir().join(format!("collect-images-{}", std::process::id())); // 独立测试目录。
        let _ = fs::remove_dir_all(&config);
        fs::create_dir_all(directory(&config).join("资源")).unwrap();
        let note = create(&config, "").unwrap();
        let image = directory(&config).join("资源/[deadman] a.png"); // 包含需 URL 编码的文件名。
        fs::write(&image, b"\x89PNG\r\n\x1a\n").unwrap();
        assert!(read_image(&config, &note.name, "资源/[deadman] a.png").unwrap().starts_with("data:image/png;base64,"));
        assert!(read_image(&config, &note.name, image.to_str().unwrap()).is_ok());
        assert!(read_image(&config, &note.name, tauri::Url::from_file_path(&image).unwrap().as_str()).is_ok());
        assert!(read_image(&config, "missing.md", image.to_str().unwrap()).is_err());
        assert!(read_image(&config, "../outside.md", image.to_str().unwrap()).is_err());
        assert!(read_image(&config, &note.name, "note.md").is_err());
        fs::remove_dir_all(config).unwrap();
    }

    /// 两条资源入口都拒绝非法归属，失败不得移动源文件或在 collect 外创建目录。
    #[test]
    fn resources_reject_invalid_item_paths()
    {
        let root = std::env::temp_dir().join(format!("collect-path-validation-{}", std::process::id())); // 本测试独占配置目录。
        let _ = fs::remove_dir_all(&root);
        let item = create(&root, "").unwrap(); // 合法资源归属。
        let source = root.join("source.png"); // 失败后必须保留的源文件。
        fs::write(&source, b"source").unwrap();
        for name in ["../outside.md", "..\\outside.md", "C:\\outside.md", "missing.md"]
        {
            assert!(import_resource(&root, name, &source, "move").is_err());
            assert!(write_resource_bytes(&root, name, "image.png", b"image").is_err());
            assert!(source.is_file());
        }
        fs::write(directory(&root).join("...md"), "").unwrap();
        assert!(write_resource_bytes(&root, "...md", "image.png", b"image").is_err());
        fs::write(directory(&root).join("backup.md"), "").unwrap();
        assert!(write_resource_bytes(&root, "backup.md", "image.png", b"image").is_err());
        assert!(!root.join("outside").exists());
        assert!(write_resource_bytes(&root, &item.name, "image.png:stream", b"image").is_err());
        let resource = write_resource_bytes(&root, &item.name, "image.png", b"image").unwrap(); // 合法入口仍然可用。
        assert_eq!(fs::read(directory(&root).join(resource)).unwrap(), b"image");
        fs::remove_dir_all(root).unwrap();
    }

    /// 收入方式保持源文件语义；目标放在构建目录，便于与系统临时目录跨卷验证。
    #[test]
    fn resource_import_preserves_copy_link_and_move_semantics()
    {
        let source_root = std::env::temp_dir().join(format!("collect-resource-source-{}", std::process::id())); // 只包含本测试创建的图片。
        let target_root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().join("build").join(format!("collect-resource-target-{}", std::process::id())); // 当前构建卷中的独立目标。
        let _ = fs::remove_dir_all(&source_root);
        let _ = fs::remove_dir_all(&target_root);
        fs::create_dir_all(&source_root).unwrap();
        let source = source_root.join("图片.png"); // 带中文名称的原始资源。
        fs::write(&source, b"resource-content").unwrap();
        let item = create(&target_root, "").unwrap(); // 收入资源的文本收集项。
        let linked = import_resource(&target_root, &item.name, &source, "link").unwrap(); // 链接保留原文件。
        assert_eq!(Path::new(&linked), source.canonicalize().map(|p| manifest::strip_verbatim(&p)).unwrap());
        assert!(source.is_file());
        let copied = import_resource(&target_root, &item.name, &source, "copy").unwrap(); // 复制生成首个资源名。
        assert_eq!(fs::read(directory(&target_root).join(&copied)).unwrap(), b"resource-content");
        assert!(source.is_file());
        assert!(import_resource(&target_root, &item.name, &source, "invalid").is_err());
        assert!(source.is_file());
        let moved = import_resource(&target_root, &item.name, &source, "move").unwrap(); // 同名冲突生成新名，不覆盖复制结果。
        assert_ne!(copied, moved);
        assert!(!source.exists());
        assert_eq!(fs::read(directory(&target_root).join(&moved)).unwrap(), b"resource-content");
        assert_eq!(fs::read(directory(&target_root).join(&copied)).unwrap(), b"resource-content");
        let local = directory(&target_root).join(&moved); // 已在目标资源目录中的图片。
        assert_eq!(import_resource(&target_root, &item.name, &local, "move").unwrap(), moved); // 移动命令幂等返回原引用。
        fs::remove_dir_all(source_root).unwrap();
        fs::remove_dir_all(target_root).unwrap();
    }

    /// 外部改名不改变清单身份：旧条目保留并标不可用，未被清单引用的新文件名不显示。
    #[test]
    fn fresh_list_uses_only_manifest_entries()
    {
        let root = std::env::temp_dir().join(format!("desktop-tools-collect-scan-{}", std::process::id())); // 独立目录。
        let _ = fs::remove_dir_all(&root);
        let first = create(&root, "content").unwrap(); // 首次创建写入清单。
        assert_eq!(list(&root).unwrap().len(), 1);
        fs::rename(directory(&root).join(&first.name), directory(&root).join("renamed.md")).unwrap();
        let scanned = list(&root).unwrap(); // 只读清单，不扫描磁盘目录。
        assert_eq!(scanned.len(), 1);
        assert_eq!(scanned[0].name, first.name);
        assert!(!scanned[0].available);
        assert!(!scanned.iter().any(|item| item.name == "renamed.md"));
        assert_eq!(list(&root).unwrap()[0].name, first.name, "不可用状态不回写清单");
        fs::rename(directory(&root).join("renamed.md"), directory(&root).join(&first.name)).unwrap();
        let recovered = list(&root).unwrap(); // 外部恢复同名文件后重新可用。
        assert!(recovered[0].available);
        assert_eq!(recovered[0].content, "content");
        fs::remove_file(directory(&root).join(&first.name)).unwrap();
        assert!(!list(&root).unwrap()[0].available, "条目保留等待用户显式清理");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn creates_conflicting_names_and_limits_backups()
    {
        let root = std::env::temp_dir().join(format!("desktop-tools-collect-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let first = create(&root, "a").unwrap();
        let second = create(&root, "b").unwrap();
        assert_ne!(first.name, second.name);
        let manifest_before = fs::read(root.join("collect.json")).unwrap();
        save(&root, &first.name, "updated").unwrap();
        assert_eq!(fs::read(root.join("collect.json")).unwrap(), manifest_before, "保存正文不改清单");
        set_pinned(&root, &first.name, true).unwrap();
        let resource = root.join("collect").join(first.name.strip_suffix(".md").unwrap());
        fs::create_dir_all(&resource).unwrap();
        fs::write(resource.join("image.png"), b"image").unwrap();
        save(&root, &first.name, &format!("![图片]({}/image.png)", first.name.strip_suffix(".md").unwrap())).unwrap();
        assert!(list(&root).unwrap()[0].pinned);
        let draft = format!("未保存的草稿\n![图片]({}/image.png)", first.name.strip_suffix(".md").unwrap()); // 与磁盘内容不同的编辑器草稿。
        let occupied = directory(&root).join("renamed.md.rename.tmp"); // 模拟无法独占临时目标的写入失败。
        fs::write(&occupied, "已有临时文件").unwrap();
        assert!(rename(&root, &first.name, "renamed.md", Some(&draft)).is_err());
        assert!(resource.join("image.png").is_file());
        assert_eq!(fs::read_to_string(directory(&root).join(&first.name)).unwrap(), format!("![图片]({}/image.png)", first.name.strip_suffix(".md").unwrap()));
        assert_eq!(fs::read_to_string(&occupied).unwrap(), "已有临时文件");
        fs::remove_file(occupied).unwrap();
        let renamed_draft = rename(&root, &first.name, "renamed.md", Some(&draft)).unwrap();
        assert_eq!(renamed_draft, "未保存的草稿\n![图片](<renamed/image.png>)");
        assert!(!root.join("collect").join(&first.name).exists());
        assert!(root.join("collect").join("renamed.md").exists());
        assert!(root.join("collect").join("renamed").is_dir());
        assert_eq!(fs::read_to_string(root.join("collect").join("renamed.md")).unwrap(), "![图片](<renamed/image.png>)");
        let renamed = get_item(&root, "renamed.md").unwrap();
        assert_eq!((renamed.created_unix_ms, renamed.pinned, renamed.storage), (first.created_unix_ms, true, CollectStorage::Markdown));
        assert_eq!(renamed.path.as_deref(), Some(root.join("collect").join("renamed.md").to_string_lossy().as_ref()));
        delete(&root, "renamed.md").unwrap();
        let backup = root.join("collect").join("backup");
        let package = fs::read_dir(&backup).unwrap().filter_map(Result::ok).next().unwrap().path();
        assert!(package.join("renamed.md").is_file());
        assert!(package.join("renamed").join("image.png").is_file());
        let snapshot: serde_json::Value = serde_json::from_slice(&fs::read(package.join("entry.json")).unwrap()).unwrap();
        assert_eq!(snapshot["name"], "renamed.md");
        assert_eq!(snapshot["source"]["kind"], "text");
        assert_eq!(snapshot["createdUnixMs"], first.created_unix_ms);
        assert_eq!(snapshot["pinned"], true);
        assert!(!root.join("collect").join("renamed.md").exists());
        assert!(list(&root).unwrap().iter().all(|item| item.name != "renamed.md"));
        let restored = restore_latest(&root).unwrap().unwrap();
        assert_eq!(restored.name, "renamed.md");
        assert!(restored.pinned);
        assert_eq!(restored.created_unix_ms, first.created_unix_ms);
        assert!(root.join("collect").join("renamed.md").exists());
        let _ = fs::remove_dir_all(root);
    }

    /// 置顶只改 pinned；重命名保留类型来源与创建时间；文本追加/保存不改清单字节。
    #[test]
    fn set_pinned_and_rename_update_only_manifest_fields()
    {
        let root = std::env::temp_dir().join(format!("collect-pinned-rename-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        fs::create_dir_all(&root).unwrap();
        let item = create(&root, "正文").unwrap();
        let before: serde_json::Value = serde_json::from_slice(&fs::read(root.join("collect.json")).unwrap()).unwrap();
        let before_bytes = fs::read(root.join("collect.json")).unwrap();
        super::drop::append_text(&root, &item.name, "追加").unwrap();
        assert_eq!(fs::read(root.join("collect.json")).unwrap(), before_bytes, "文本追加不改清单");
        set_pinned(&root, &item.name, true).unwrap();
        let pinned: serde_json::Value = serde_json::from_slice(&fs::read(root.join("collect.json")).unwrap()).unwrap();
        assert_eq!(pinned["items"][0]["pinned"], true);
        assert_eq!(pinned["items"][0]["createdUnixMs"], before["items"][0]["createdUnixMs"]);
        assert_eq!(pinned["items"][0]["source"], before["items"][0]["source"]);
        assert_eq!(pinned["items"][0]["path"], before["items"][0]["path"]);
        let renamed = rename(&root, &item.name, "新名字", None).unwrap();
        assert_eq!(renamed, "正文\n\n追加");
        let after: serde_json::Value = serde_json::from_slice(&fs::read(root.join("collect.json")).unwrap()).unwrap();
        assert_eq!(after["items"][0]["name"], "新名字.md");
        assert_eq!(after["items"][0]["path"], directory(&root).join("新名字.md").to_string_lossy().as_ref());
        assert_eq!(after["items"][0]["type"], "text");
        assert_eq!(after["items"][0]["source"], before["items"][0]["source"]);
        assert_eq!(after["items"][0]["createdUnixMs"], before["items"][0]["createdUnixMs"]);
        assert_eq!(after["items"][0]["pinned"], true);
        let cross = list(&root).unwrap();
        assert_eq!(cross[0].display_name, "新名字");
        assert_eq!(cross[0].content, "正文\n\n追加");
        fs::remove_dir_all(root).unwrap();
    }

    /// 文本与受管文件删除恢复保留完整快照；外部 link 删除不动源文件；冲突拒绝覆盖。
    #[test]
    fn delete_and_restore_keep_snapshot_and_link_sources()
    {
        let base = std::env::temp_dir().join(format!("collect-delete-restore-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        let config = base.join("config");
        fs::create_dir_all(&base).unwrap();
        let source = base.join("外部.pdf");
        let extra = base.join("外部.docx");
        fs::write(&source, b"pdf").unwrap();
        fs::write(&extra, b"docx").unwrap();
        // 外部 copy 受管文件：删除只移走收集箱副本，不动源文件。
        let received = receive(&config, None, IncomingContent::Files(vec![source.to_string_lossy().into_owned(), extra.to_string_lossy().into_owned()]), "copy", false).unwrap();
        assert_eq!((received.processed, received.had_move), (2, false));
        let listed = list(&config).unwrap();
        let copied = listed.iter().find(|item| item.name == "外部.pdf").unwrap();
        assert_eq!((copied.kind, copied.storage, copied.available), (CollectKind::File, CollectStorage::RootFile, true));
        set_pinned(&config, &copied.name, true).unwrap();
        let copied_created = copied.created_unix_ms;
        delete(&config, &copied.name).unwrap();
        assert!(source.is_file(), "删除受管副本不改外部源文件");
        assert!(!directory(&config).join(&copied.name).exists());
        let restored = restore_latest(&config).unwrap().unwrap();
        assert_eq!((restored.name.as_str(), restored.created_unix_ms, restored.pinned, restored.storage), (copied.name.as_str(), copied_created, true, CollectStorage::RootFile));
        assert_eq!(fs::read(directory(&config).join(&copied.name)).unwrap(), b"pdf");
        // 外部 link 条目：删除与清理只移除清单条目，外部源保留。
        let link = items::create_link(&config, "外部.docx", &extra, CollectKind::File).unwrap();
        delete(&config, &link.name).unwrap();
        assert!(extra.is_file());
        let restored_link = restore_latest(&config).unwrap().unwrap();
        assert_eq!((restored_link.name.as_str(), restored_link.storage, restored_link.available), (link.name.as_str(), CollectStorage::Mapping, true));
        let manifest = manifest::load(&config).unwrap();
        let link_entry = manifest.find(&link.name).unwrap();
        assert_eq!(link_entry.source.kind, manifest::CollectSourceKind::Link);
        assert_eq!(link_entry.source.origin.as_deref(), Some(extra.to_string_lossy().as_ref()));
        // 外部源缺失时 link 仍可按快照恢复并标不可用；删除始终不动外部路径。
        fs::remove_file(&extra).unwrap();
        delete(&config, &link.name).unwrap();
        assert!(!extra.exists(), "外部源缺失后删除 link 仍只移除清单条目");
        let restored_link_unavailable = restore_latest(&config).unwrap().unwrap();
        assert_eq!((restored_link_unavailable.name.as_str(), restored_link_unavailable.storage, restored_link_unavailable.available), (link.name.as_str(), CollectStorage::Mapping, false));
        assert_eq!(manifest::load(&config).unwrap().find(&link.name).unwrap().source.origin.as_deref(), Some(extra.to_string_lossy().as_ref()));
        // 名称冲突时恢复拒绝覆盖现有文件与条目。
        delete(&config, &restored.name).unwrap();
        assert!(source.is_file());
        fs::write(directory(&config).join(&restored.name), b"conflict").unwrap();
        assert_eq!(restore_latest(&config).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(directory(&config).join(&restored.name)).unwrap(), b"conflict");
        fs::remove_dir_all(base).unwrap();
    }

    /// 清单写入失败（只读 collect.json）时回滚新建 Markdown、复制副本与移动源文件，旧清单保持完整。
    #[test]
    fn manifest_write_failure_rolls_back_file_side_effects()
    {
        let base = std::env::temp_dir().join(format!("collect-rollback-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        let config = base.join("config");
        let detect = base.join("external.bin");
        fs::create_dir_all(&base).unwrap();
        fs::write(&detect, b"payload").unwrap();
        let existing = create(&config, "已有正文").unwrap();
        let manifest_path = config.join("collect.json");
        let before = fs::read(&manifest_path).unwrap();
        let mut permissions = fs::metadata(&manifest_path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&manifest_path, permissions.clone()).unwrap();
        let root = directory(&config);
        let before_files = fs::read_dir(&root).unwrap().filter_map(Result::ok).map(|entry| entry.file_name()).collect::<Vec<_>>();
        // 新建文本：失败后不留下孤立新 .md，旧正文仍在。
        assert!(create(&config, "新正文").is_err(), "只读清单写入必须失败");
        let after_create = fs::read_dir(&root).unwrap().filter_map(Result::ok).map(|entry| entry.file_name()).collect::<Vec<_>>();
        assert_eq!(after_create, before_files, "失败的新建文本必须回滚");
        assert_eq!(fs::read(&manifest_path).unwrap(), before);
        // 复制外部文件：失败后删除本次副本，源文件保留。
        let received = receive(&config, None, IncomingContent::Files(vec![detect.to_string_lossy().into_owned()]), "copy", false).unwrap();
        assert_eq!((received.processed, received.failures.len(), received.had_move), (0, 1, false));
        assert_eq!(fs::read_dir(&root).unwrap().filter_map(Result::ok).map(|entry| entry.file_name()).collect::<Vec<_>>(), before_files, "失败的复制必须回滚目标");
        assert_eq!(fs::read(&detect).unwrap(), b"payload");
        // 移动外部文件：失败后把源文件移回原位置，collect 不留下目标。
        let received = receive(&config, None, IncomingContent::Files(vec![detect.to_string_lossy().into_owned()]), "move", false).unwrap();
        assert_eq!((received.processed, received.failures.len(), received.had_move), (0, 1, false));
        assert_eq!(fs::read_dir(&root).unwrap().filter_map(Result::ok).map(|entry| entry.file_name()).collect::<Vec<_>>(), before_files, "失败的移动必须回滚目标");
        assert_eq!(fs::read(&detect).unwrap(), b"payload", "失败后源文件回到原位置且内容不变");
        assert_eq!(fs::read(&manifest_path).unwrap(), before, "失败不改变旧清单");
        assert_eq!(list_existing(&config).unwrap().iter().map(|item| item.name.clone()).collect::<Vec<_>>(), vec![existing.name.clone()]);
        permissions.set_readonly(false);
        fs::set_permissions(&manifest_path, permissions).unwrap();
        fs::remove_dir_all(base).unwrap();
    }

    /// 并发新增都保留；读端在原子替换期间只看到完整合法的旧版或新版清单。
    #[test]
    fn concurrent_adds_keep_all_entries_and_readers_see_complete_manifest()
    {
        let base = std::env::temp_dir().join(format!("collect-concurrent-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        let config = Arc::new(base.join("config"));
        fs::create_dir_all(&base).unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let reader_config = Arc::clone(&config);
        let reader_stop = Arc::clone(&stop);
        let reader = std::thread::spawn(move || {
            let mut observed = Vec::new();
            while !reader_stop.load(Ordering::Relaxed)
            {
                observed.push(list_existing(&reader_config).map(|items| items.len())); // 读端共用清单锁与原子替换，只看到完整 JSON。
            }
            observed
        });
        let workers = (0..4).map(|index| {
            let config = Arc::clone(&config);
            std::thread::spawn(move || create(&config, &format!("并发正文-{index}")).map(|item| item.name))
        }).collect::<Vec<_>>();
        let names = workers.into_iter().map(|worker| worker.join().unwrap().unwrap()).collect::<Vec<_>>();
        stop.store(true, Ordering::Relaxed);
        let observed = reader.join().unwrap();
        assert_eq!(names.len(), 4);
        let unique = names.iter().collect::<std::collections::HashSet<_>>();
        assert_eq!(unique.len(), 4, "并发新增名称不得冲突或丢失：{names:?}");
        assert!(observed.iter().all(Result::is_ok), "原子替换期间读端不得看到半个 JSON：{observed:?}");
        let listed = list_existing(&config).unwrap();
        assert_eq!(listed.len(), 4);
        assert_eq!(listed.iter().filter(|item| item.content.starts_with("并发正文-")).count(), 4);
        let manifest = manifest::load(&config).unwrap();
        assert_eq!(manifest.items.len(), 4);
        fs::remove_dir_all(base).unwrap();
    }

    /// 删除包最多保留十份，最旧的先清理，恢复最近删除时保留快照内容与身份。
    #[test]
    fn backups_keep_at_most_ten_and_restore_latest_snapshot()
    {
        let base = std::env::temp_dir().join(format!("collect-backup-limit-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        let config = base.join("config");
        let mut names = Vec::new();
        for index in 0..12
        {
            names.push(create(&config, &format!("正文-{index}")).unwrap().name);
        }
        for name in &names
        {
            delete(&config, name).unwrap();
        }
        assert!(manifest::load(&config).unwrap().items.is_empty());
        let backup = directory(&config).join("backup");
        let packages = fs::read_dir(&backup).unwrap().filter_map(Result::ok).filter(|entry| entry.path().join("entry.json").is_file()).collect::<Vec<_>>();
        assert_eq!(packages.len(), 10, "最多保留十份删除包");
        let mut snapshots = packages.iter().map(|entry| {
            let value: serde_json::Value = serde_json::from_slice(&fs::read(entry.path().join("entry.json")).unwrap()).unwrap();
            value["name"].as_str().unwrap().to_string()
        }).collect::<Vec<_>>();
        snapshots.sort();
        let mut expected = names[2..].to_vec();
        expected.sort();
        assert_eq!(snapshots, expected, "最旧两份删除包被清理，其余快照保留");
        let restored = restore_latest(&config).unwrap().unwrap();
        assert_eq!(restored.name, names[11]);
        assert_eq!((restored.content.as_str(), restored.storage, restored.pinned), ("正文-11", CollectStorage::Markdown, false));
        assert_eq!(fs::read_dir(&backup).unwrap().filter_map(Result::ok).filter(|entry| entry.path().join("entry.json").is_file()).count(), 9, "恢复后删除包被消费");
        fs::remove_dir_all(base).unwrap();
    }

    /// 恢复重名按 Windows 大小写不敏感拒绝覆盖清单已有条目，删除包留在原处待用户处理。
    #[test]
    fn restore_rejects_case_insensitive_name_conflict()
    {
        let base = std::env::temp_dir().join(format!("collect-restore-conflict-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        let config = base.join("config");
        fs::create_dir_all(&base).unwrap();
        let item = create(&config, "待删除").unwrap();
        let renamed = rename(&config, &item.name, "Case.md", None).unwrap(); // 先得到确定的名称。
        assert_eq!(renamed, "待删除");
        delete(&config, "Case.md").unwrap();
        let external = base.join("case.txt");
        fs::write(&external, "external").unwrap();
        let mut state = manifest::load(&config).unwrap();
        state.items.push(manifest::ManifestItem { name: "case.md".into(), kind: CollectKind::File, path: manifest::path_string(&external), source: manifest::CollectSource { kind: manifest::CollectSourceKind::Link, origin: Some(manifest::path_string(&external)) }, created_unix_ms: 42, pinned: false });
        manifest::commit(&config, &state).unwrap();
        let error = restore_latest(&config).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert!(directory(&config).join("Case.md").exists() == false, "冲突时不移动删除包载荷");
        let remaining = backup_packages(&directory(&config).join("backup")).unwrap();
        assert_eq!(remaining.len(), 1, "冲突失败保留删除包");
        assert_eq!(manifest::load(&config).unwrap().items.len(), 1, "清单仍保持合法");
        fs::remove_dir_all(base).unwrap();
    }

    /// 清单写入失败时删除、重命名与恢复都撤销本次文件动作，恢复失败时删除包仍完整可重试。
    #[test]
    fn manifest_write_failure_rolls_back_delete_rename_and_restore()
    {
        let base = std::env::temp_dir().join(format!("collect-rollback-lifecycle-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        let config = base.join("config");
        fs::create_dir_all(&base).unwrap();
        let first = create(&config, "第一").unwrap();
        let resource = directory(&config).join(first.name.strip_suffix(".md").unwrap());
        fs::create_dir_all(&resource).unwrap();
        fs::write(resource.join("a.png"), b"img").unwrap();
        let second = create(&config, "第二").unwrap();
        set_pinned(&config, &second.name, true).unwrap();
        delete(&config, &second.name).unwrap(); // 预先保留一个删除包，用来验证恢复写入清单失败的回滚。
        let manifest_path = config.join("collect.json");
        let manifest_before = fs::read(&manifest_path).unwrap();
        let backup_root = directory(&config).join("backup");
        let packages_before = backup_packages(&backup_root).unwrap();
        assert_eq!(packages_before.len(), 1);
        let package = packages_before[0].path();
        let mut permissions = fs::metadata(&manifest_path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&manifest_path, permissions.clone()).unwrap();
        // 删除失败：受管文件与资源目录都移回，本次删除包被清理，旧清单不变。
        assert!(delete(&config, &first.name).is_err());
        assert!(directory(&config).join(&first.name).is_file());
        assert!(resource.join("a.png").is_file());
        assert_eq!(backup_packages(&backup_root).unwrap().len(), 1, "失败的删除不留下空删除包");
        assert_eq!(fs::read(&manifest_path).unwrap(), manifest_before);
        // 重命名失败：文件名、资源目录与正文都恢复原状，不留下新名字。
        assert!(rename(&config, &first.name, "新名.md", None).is_err());
        assert!(!directory(&config).join("新名.md").exists());
        assert!(!directory(&config).join("新名").exists());
        assert_eq!(fs::read_to_string(directory(&config).join(&first.name)).unwrap(), "第一");
        assert!(resource.join("a.png").is_file());
        assert_eq!(fs::read(&manifest_path).unwrap(), manifest_before);
        // 恢复失败：载荷移回删除包，目标位置不留下文件，旧清单不变。
        assert!(restore_latest(&config).is_err());
        assert!(!directory(&config).join(&second.name).exists());
        assert!(package.join(&second.name).is_file());
        assert!(package.join("entry.json").is_file());
        assert_eq!(backup_packages(&backup_root).unwrap().len(), 1);
        assert_eq!(list_existing(&config).unwrap().iter().map(|item| item.name.clone()).collect::<Vec<_>>(), vec![first.name.clone()]);
        assert_eq!(fs::read(&manifest_path).unwrap(), manifest_before);
        // 解除只读后，同一个删除包可以成功恢复并保留置顶与正文。
        permissions.set_readonly(false);
        fs::set_permissions(&manifest_path, permissions).unwrap();
        let restored = restore_latest(&config).unwrap().unwrap();
        assert_eq!((restored.name.as_str(), restored.content.as_str(), restored.pinned), (second.name.as_str(), "第二", true));
        assert_eq!(list_existing(&config).unwrap().len(), 2);
        assert!(backup_packages(&backup_root).unwrap().is_empty());
        fs::remove_dir_all(base).unwrap();
    }

    /// 删除写入清单失败且资源目录回滚也失败时，保留整个删除包与唯一副本、旧清单不变，并明确报告可恢复路径。
    #[test]
    fn delete_rollback_failure_keeps_recoverable_package_and_reports_error()
    {
        let base = std::env::temp_dir().join(format!("collect-delete-rollback-failure-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        let config = base.join("config");
        fs::create_dir_all(&base).unwrap();
        let item = create(&config, "正文").unwrap();
        let stem = item.name.strip_suffix(".md").unwrap().to_string();
        let resource = directory(&config).join(&stem);
        fs::create_dir_all(&resource).unwrap();
        fs::write(resource.join("unique.png"), b"unique-image").unwrap();
        let manifest_path = config.join("collect.json");
        let manifest_before = fs::read(&manifest_path).unwrap();
        let mut permissions = fs::metadata(&manifest_path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&manifest_path, permissions.clone()).unwrap();
        INJECTED_ROLLBACK_FAILURES.with(|remaining| remaining.set(1)); // 逆序回滚先尝试资源目录；注入失败后仍继续回滚 Markdown。
        let error = delete(&config, &item.name).unwrap_err();
        INJECTED_ROLLBACK_FAILURES.with(|remaining| remaining.set(0));
        permissions.set_readonly(false);
        fs::set_permissions(&manifest_path, permissions).unwrap();
        let message = error.to_string();
        assert!(message.contains("回滚删除有 1 项未还原"), "{message}");
        assert!(message.contains("删除包已保留用于恢复"), "{message}");
        assert_eq!(fs::read(&manifest_path).unwrap(), manifest_before, "旧清单保持原样");
        assert!(directory(&config).join(&item.name).is_file(), "成功的回滚项确认还原 Markdown");
        assert_eq!(fs::read_to_string(directory(&config).join(&item.name)).unwrap(), "正文");
        assert!(!resource.exists(), "回滚失败的资源目录不在旧位置，唯一副本仍在保留包");
        let backup_root = directory(&config).join("backup");
        let entries = fs::read_dir(&backup_root).unwrap().filter_map(Result::ok).filter(|entry| entry.path().is_dir()).collect::<Vec<_>>();
        assert_eq!(entries.len(), 1, "失败删除包未被清理");
        let package = entries[0].path();
        assert!(message.contains(&package.display().to_string()), "错误报告保留包绝对路径：{message}");
        assert!(package.join("entry.json").is_file(), "删除包保留完整条目快照");
        assert!(package.join(RECOVERY_MARKER_FILE).is_file(), "人工恢复包带标记，避免被自动清理或误当普通删除包恢复");
        let package_resource = package.join(&stem);
        assert_eq!(fs::read(package_resource.join("unique.png")).unwrap(), b"unique-image", "资源目录唯一副本仍在保留包中");
        assert!(backup_packages(&backup_root).unwrap().is_empty(), "带标记包不参与自动恢复与自动清理");
        assert_eq!(manifest::load(&config).unwrap().items.len(), 1, "旧清单仍保留条目");
        assert_eq!(get_item(&config, &item.name).unwrap().content, "正文");
        // 按错误报告所指包路径可以手动移回资源目录，原条目立即恢复完整。
        fs::rename(&package_resource, &resource).unwrap();
        assert_eq!(fs::read(resource.join("unique.png")).unwrap(), b"unique-image");
        assert_eq!(get_item(&config, &item.name).unwrap().content, "正文");
        fs::remove_dir_all(base).unwrap();
    }

    /// 恢复写入清单失败且载荷回滚也失败时，载荷保留在原 path、资源目录保留在标记包中，旧清单不变并明确报错。
    #[test]
    fn restore_rollback_failure_keeps_payload_and_reports_unrestored_move()
    {
        let base = std::env::temp_dir().join(format!("collect-restore-rollback-failure-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        let config = base.join("config");
        fs::create_dir_all(&base).unwrap();
        let item = create(&config, "恢复正文").unwrap();
        let stem = item.name.strip_suffix(".md").unwrap().to_string();
        let resource = directory(&config).join(&stem);
        fs::create_dir_all(&resource).unwrap();
        fs::write(resource.join("unique.png"), b"unique-image").unwrap();
        let manifest_path = config.join("collect.json");
        delete(&config, &item.name).unwrap();
        let manifest_before = fs::read(&manifest_path).unwrap();
        let backup_root = directory(&config).join("backup");
        let package = backup_packages(&backup_root).unwrap()[0].path();
        let mut permissions = fs::metadata(&manifest_path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&manifest_path, permissions.clone()).unwrap();
        INJECTED_ROLLBACK_FAILURES.with(|remaining| remaining.set(1)); // 逆序回滚先尝试 Markdown；失败后继续把资源目录移回包内。
        let error = restore_latest(&config).unwrap_err();
        INJECTED_ROLLBACK_FAILURES.with(|remaining| remaining.set(0));
        permissions.set_readonly(false);
        fs::set_permissions(&manifest_path, permissions).unwrap();
        let message = error.to_string();
        assert!(message.contains("回滚恢复有 1 项未还原"), "{message}");
        assert!(message.contains(&package.display().to_string()), "{message}");
        assert_eq!(fs::read(&manifest_path).unwrap(), manifest_before, "恢复未提交，旧清单不变");
        assert!(manifest::load(&config).unwrap().items.is_empty());
        assert!(directory(&config).join(&item.name).is_file(), "回滚失败的 Markdown 留在原 path，数据未丢");
        assert_eq!(fs::read_to_string(directory(&config).join(&item.name)).unwrap(), "恢复正文");
        assert!(!resource.exists(), "资源目录已成功回滚到包内");
        assert!(package.join("entry.json").is_file());
        assert!(package.join(RECOVERY_MARKER_FILE).is_file(), "部分回滚失败的包被标记为人工恢复包");
        let package_resource = package.join(&stem);
        assert_eq!(fs::read(package_resource.join("unique.png")).unwrap(), b"unique-image", "资源目录唯一副本仍在包中");
        assert!(!package.join(&item.name).exists(), "载荷未回到包内，仍在旧 path 可达");
        assert!(backup_packages(&backup_root).unwrap().is_empty(), "带标记包不参与自动恢复与自动清理");
        // 把包内资源目录移回原位置后，原载荷与资源目录都在旧 path；清单保持恢复前的空清单，便于重新收入或后续恢复。
        fs::rename(&package_resource, &resource).unwrap();
        assert!(directory(&config).join(&item.name).is_file());
        assert_eq!(fs::read(resource.join("unique.png")).unwrap(), b"unique-image");
        fs::remove_dir_all(base).unwrap();
    }

    /// 重命名提交清单失败且资源目录回滚也失败时，旧 Markdown 恢复原正文、资源目录留在新位置并由错误明确指出。
    #[test]
    fn rename_rollback_failure_reports_remaining_resource_directory()
    {
        let base = std::env::temp_dir().join(format!("collect-rename-rollback-failure-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        let config = base.join("config");
        fs::create_dir_all(&base).unwrap();
        let item = create(&config, "原名").unwrap();
        let stem = item.name.strip_suffix(".md").unwrap().to_string();
        let resource = directory(&config).join(&stem);
        fs::create_dir_all(&resource).unwrap();
        fs::write(resource.join("a.png"), b"img").unwrap();
        let manifest_path = config.join("collect.json");
        let manifest_before = fs::read(&manifest_path).unwrap();
        let mut permissions = fs::metadata(&manifest_path).unwrap().permissions();
        permissions.set_readonly(true);
        fs::set_permissions(&manifest_path, permissions.clone()).unwrap();
        INJECTED_ROLLBACK_FAILURES.with(|remaining| remaining.set(1)); // 提交失败后先回滚资源目录；失败后继续恢复 Markdown 与原正文。
        let error = rename(&config, &item.name, "新名.md", None).unwrap_err();
        INJECTED_ROLLBACK_FAILURES.with(|remaining| remaining.set(0));
        permissions.set_readonly(false);
        fs::set_permissions(&manifest_path, permissions).unwrap();
        let message = error.to_string();
        let target = directory(&config).join("新名.md");
        let target_resource = directory(&config).join("新名");
        assert!(message.contains("回滚未完全成功"), "{message}");
        assert!(message.contains(&target_resource.display().to_string()), "错误明确保留位置：{message}");
        assert_eq!(fs::read(&manifest_path).unwrap(), manifest_before, "旧清单仍保持原条目");
        assert!(!target.exists(), "Markdown 回滚成功，不留在新名字");
        assert_eq!(fs::read_to_string(directory(&config).join(&item.name)).unwrap(), "原名", "旧 Markdown 已恢复原标题正文");
        assert!(!resource.exists(), "资源目录回滚失败，不在旧位置");
        assert_eq!(fs::read(target_resource.join("a.png")).unwrap(), b"img", "唯一资源副本留在错误报告所指的新资源目录");
        assert_eq!(get_item(&config, &item.name).unwrap().content, "原名");
        // 按错误报告位置移回资源目录后，原条目与资源立即完整恢复。
        fs::rename(&target_resource, &resource).unwrap();
        assert_eq!(fs::read(resource.join("a.png")).unwrap(), b"img");
        assert_eq!(get_item(&config, &item.name).unwrap().content, "原名");
        fs::remove_dir_all(base).unwrap();
    }
}

use super::manifest::{self, CollectSource, CollectSourceKind, ManifestItem};
use super::CollectItem;
use crate::backend::features::image_formats;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CollectKind
{
    Text,
    Image,
    Media,
    File,
}

/// 收集项的保存方式：只决定身份结构、删除恢复与拖出提供物，不决定内容预览。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum CollectStorage
{
    /// 受管 Markdown 文档，正文由编辑窗直接维护。
    Markdown,
    /// collect 根目录内由复制、移动、图像数据或内部复制产生的受管文件（任意内容类型）。
    RootFile,
    /// 外部源路径的链接条目，不在收集箱内保存载荷；删除只移除清单条目。
    Mapping,
}

/// 按内容扩展名识别真实内容类型；决定分组、预览与打开，不决定收入方式。
pub(crate) fn content_kind(display_name: &str, source_path: &str) -> CollectKind
{
    [display_name, source_path].into_iter().find_map(|name| {
        let path = Path::new(name);
        if is_image_path(path)
        {
            Some(CollectKind::Image)
        }
        else if is_media_path(path)
        {
            Some(CollectKind::Media)
        }
        else
        {
            None
        }
    }).unwrap_or(CollectKind::File)
}

/// 读取指定名称的收集项投影；可用性每次按清单 path 的真实文件事实计算。
pub(crate) fn get_item(config: &Path, name: &str) -> io::Result<CollectItem> { manifest::get_item(config, name) }

/// 在名称末尾追加唯一后缀；第一项保持原名，之后依次 -2、-3，保留扩展名。
fn suffixed_name(requested: &str, index: usize) -> String
{
    let path = Path::new(requested);
    let stem = path.file_stem().and_then(|value| value.to_str()).unwrap_or(requested);
    let extension = path.extension().and_then(|value| value.to_str()).map(|value| format!(".{value}")).unwrap_or_default();
    let suffix = if index == 1 { String::new() } else { format!("-{index}") };
    format!("{stem}{suffix}{extension}")
}

/// 校验用于受管文件名或链接显示名的请求值，不接受路径分隔与控制字符。
fn validate_display_name(display_name: &str) -> io::Result<()>
{
    if display_name.is_empty() || display_name.trim() != display_name || display_name.contains(['/', '\\', '\0'])
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "收集项名称无效"));
    }
    Ok(())
}

/// 为受管文件选择在 collect 根目录与清单中都未被占用的文件名。
fn unique_managed_target(root: &Path, items: &[ManifestItem], requested: &str, start_index: usize) -> (String, PathBuf)
{
    let mut index = start_index.max(1);
    loop
    {
        let name = suffixed_name(requested, index);
        let path = root.join(&name);
        if !path.exists() && !items.iter().any(|item| item.name.eq_ignore_ascii_case(&name))
        {
            return (name, path);
        }
        index += 1;
    }
}

/// 为外部链接条目选择在清单中唯一的名称；不修改外部源文件名。
fn unique_link_name(items: &[ManifestItem], requested: &str) -> String
{
    let mut index = 1;
    loop
    {
        let name = suffixed_name(requested, index);
        if !items.iter().any(|item| item.name.eq_ignore_ascii_case(&name))
        {
            return name;
        }
        index += 1;
    }
}

/// 独占新建或复制目标文件；同目录并发出现的同名文件顺延后缀，绝不覆盖。
fn create_unique_file(root: &Path, items: &[ManifestItem], requested: &str, mut write: impl FnMut(&mut fs::File) -> io::Result<()>) -> io::Result<(String, PathBuf)>
{
    let mut index = 1;
    loop
    {
        let name = suffixed_name(requested, index);
        let path = root.join(&name);
        index += 1;
        if items.iter().any(|item| item.name.eq_ignore_ascii_case(&name))
        {
            continue;
        }
        let mut file = match fs::OpenOptions::new().write(true).create_new(true).open(&path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }; // 独占创建覆盖检查到写入之间的竞态。
        let written = write(&mut file);
        drop(file);
        if let Err(error) = written
        {
            return Err(match fs::remove_file(&path)
            {
                Ok(()) => error,
                Err(cleanup_error) => io::Error::new(error.kind(), format!("{error}；回滚未发布目标文件失败，文件保留在 {}，原因={cleanup_error}", path.display())),
            }); // 写入或刷盘失败不留下半个目标；回收失败明确报告残留位置。
        }
        return Ok((name, path));
    }
}

/// 把没有外部文件路径的图像字节写入 collect 根目录 PNG，清单记录 imageData。
pub(crate) fn create_image(config: &Path, display_name: &str, bytes: &[u8]) -> io::Result<CollectItem>
{
    manifest::with_manifest_lock(config, || {
        let mut state = manifest::load(config)?;
        let root = super::ensured_root(config)?;
        let display = if is_image_path(Path::new(display_name))
        {
            display_name.to_string()
        }
        else
        {
            format!("{display_name}.png")
        }; // 无路径图像已统一转换为 PNG。
        validate_display_name(&display)?;
        let (name, target) = create_unique_file(&root, &state.items, &display, |file| {
            file.write_all(bytes)?;
            file.sync_all()
        })?; // 完整写入并刷盘后才发布条目。
        let item = ManifestItem { name, kind: CollectKind::Image, path: manifest::path_string(&target), source: CollectSource { kind: CollectSourceKind::ImageData, origin: None }, created_unix_ms: super::now_ms(), pinned: false };
        state.items.push(item.clone());
        if let Err(error) = manifest::commit(config, &state)
        {
            return Err(match fs::remove_file(&target)
            {
                Ok(()) => error,
                Err(cleanup_error) => io::Error::new(error.kind(), format!("{error}；清单写入失败且回滚新建图片文件失败，未发布文件保留在 {}，原因={cleanup_error}", target.display())),
            }); // 清单写入失败回滚本次新建的受管文件；回收失败明确报告未发布文件位置。
        }
        Ok(manifest::project_item(&item))
    })
}

/// 按 copy 或 move 将外部文件收入 collect 根目录；仅支持非文本类型并保留扩展名。
pub(crate) fn import_managed(config: &Path, display_name: &str, source: &Path, mode: &str, kind: CollectKind) -> io::Result<CollectItem>
{
    if mode != "copy" && mode != "move"
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "文件收入方式无效"));
    }
    if kind == CollectKind::Text
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "文本项不能作为普通文件收入"));
    }
    validate_display_name(display_name)?;
    manifest::with_manifest_lock(config, || {
        let normalized_source = manifest::normalize_existing(source)?; // 源路径在操作前规范化为绝对路径，并作为历史 origin 保存。
        if !fs::metadata(&normalized_source)?.is_file()
        {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "文件路径无效"));
        }
        let mut state = manifest::load(config)?;
        let root = super::ensured_root(config)?;
        let target = if mode == "copy"
        {
            let (_, path) = create_unique_file(&root, &state.items, display_name, |file| {
                let mut input = fs::File::open(&normalized_source)?;
                io::copy(&mut input, file).map(|_| ()).and_then(|()| file.sync_all()).map_err(io::Error::other)
            })?; // 不读取整份文件到内存，边读边写并独占创建。
            path
        }
        else
        {
            let (_, path) = unique_managed_target(&root, &state.items, display_name, 1);
            crate::backend::platform::windows::move_resource_file(&normalized_source, &path)?; // 跨卷移动沿用现有 Shell 路径语义。
            path
        }; // 本次复制或移动产生的受管目标，清单失败时用于回滚。
        let name = target.file_name().unwrap().to_string_lossy().into_owned();
        let source_kind = if mode == "copy" { CollectSourceKind::Copy } else { CollectSourceKind::Move };
        let item = ManifestItem { name, kind, path: manifest::path_string(&target), source: CollectSource { kind: source_kind, origin: Some(manifest::path_string(&normalized_source)) }, created_unix_ms: super::now_ms(), pinned: false };
        state.items.push(item.clone());
        if let Err(error) = manifest::commit(config, &state)
        {
            // 先完成文件动作再写清单；提交失败时把本次复制或移动回滚，保持源文件与旧清单一致。
            let rollback = if mode == "copy"
            {
                fs::remove_file(&target)
            }
            else
            {
                crate::backend::platform::windows::move_resource_file(&target, &normalized_source)
            };
            if let Err(rollback_error) = rollback
            {
                return Err(io::Error::new(error.kind(), format!("{error}；回滚文件失败：{rollback_error}")));
            }
            return Err(error);
        }
        Ok(manifest::project_item(&item))
    })
}

/// 外部文件按“只保存链接”收入：不复制不移动源文件，清单记录规范化的源绝对路径。
pub(crate) fn create_link(config: &Path, display_name: &str, source: &Path, kind: CollectKind) -> io::Result<CollectItem>
{
    if kind == CollectKind::Text
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "链接项不能是文本"));
    }
    validate_display_name(display_name)?;
    manifest::with_manifest_lock(config, || {
        let normalized = manifest::normalize_existing(source)?; // 链接只保存源路径引用，不复制也不移动。
        if !fs::metadata(&normalized)?.is_file()
        {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "链接源不是文件"));
        }
        let mut state = manifest::load(config)?;
        let name = unique_link_name(&state.items, display_name);
        let path = manifest::path_string(&normalized);
        let item = ManifestItem { name, kind, path: path.clone(), source: CollectSource { kind: CollectSourceKind::Link, origin: Some(path) }, created_unix_ms: super::now_ms(), pinned: false };
        state.items.push(item.clone());
        manifest::commit(config, &state)?;
        Ok(manifest::project_item(&item))
    })
}

/// 内部复制外部链接条目：保留 type、path 与原 source（含 origin），只生成新的清单条目。
pub(crate) fn clone_link(config: &Path, display_name: &str, kind: CollectKind, path: &str, source: &CollectSource) -> io::Result<CollectItem>
{
    if kind == CollectKind::Text || source.kind != CollectSourceKind::Link
    {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "链接收集项无效"));
    }
    validate_display_name(display_name)?;
    manifest::with_manifest_lock(config, || {
        let mut state = manifest::load(config)?;
        let name = unique_link_name(&state.items, display_name);
        let item = ManifestItem { name, kind, path: path.to_string(), source: source.clone(), created_unix_ms: super::now_ms(), pinned: false };
        state.items.push(item.clone());
        manifest::commit(config, &state)?;
        Ok(manifest::project_item(&item))
    })
}

/// 扫描和收入共用当前图片文件白名单。
pub(super) fn is_image_path(path: &Path) -> bool
{
    path.extension().and_then(|value| value.to_str()).is_some_and(|extension| image_formats::is_collect_image_extension(extension))
}

/// 可识别的音视频扩展名；与门户预览共用同一套格式。返回给界面显示的媒体标签。
pub(crate) fn media_label(path: &Path) -> Option<&'static str>
{
    match path.extension().and_then(|value| value.to_str()).unwrap_or("").to_ascii_lowercase().as_str()
    {
        "mp3" | "flac" | "wav" | "m4a" | "aac" | "ogg" | "opus" | "wma" | "mid" | "midi" => Some("音频"),
        "mp4" | "mkv" | "mov" | "avi" | "wmv" | "webm" | "m4v" | "flv" => Some("视频"),
        _ => None,
    }
}

pub(crate) fn is_media_path(path: &Path) -> bool { media_label(path).is_some() }

#[cfg(test)]
mod tests
{
    use super::*;
    use crate::backend::features::collect::manifest::CollectSourceKind;
    use crate::backend::features::collect::{IncomingContent, clean_unavailable_mappings, create, delete, directory, get_item as manifest_get_item, list, prepare_export, read_image, receive, receive_items, restore_latest, set_pinned, write_resource_bytes};
    use std::path::Path;
    use std::fs;

    #[test]
    fn item_identity_rejects_path_escape()
    {
        let root = Path::new("collect-test");
        for name in ["", "../outside.md", "C:\\outside.md", "a/b.md", "missing.md"]
        {
            assert!(manifest_get_item(root, name).is_err(), "不存在的条目不得被解析为任意路径：{name}");
        }
        let _ = directory(root);
    }

    #[test]
    fn deleted_mapping_source_remains_unavailable()
    {
        let root = std::env::temp_dir().join(format!("collect-mapping-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp())); // 本测试独占目录。
        fs::create_dir_all(&root).unwrap();
        let source = root.join("source.txt"); // 模拟外部删除的链接目标。
        fs::write(&source, "content").unwrap();
        let item = create_link(&root, "source.txt", &source, CollectKind::File).unwrap(); // 链接记录保留独立身份。
        assert!(item.available);
        assert_eq!(item.storage, CollectStorage::Mapping);
        fs::remove_file(&source).unwrap();
        let error = crate::backend::platform::windows::settings::open_path(&source).unwrap_err(); // 真实 Shell 错误必须有原因和路径。
        assert!(error.contains("文件不存在或已被删除"), "{error}");
        assert!(error.contains(source.to_str().unwrap()), "{error}");
        let items = list(&root).unwrap(); // 失败后的刷新仍保留条目。
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].name, item.name);
        assert!(!items[0].available);
        fs::write(&source, "restored").unwrap();
        assert!(get_item(&root, &item.name).unwrap().available);
        let missing = create_link(&root, "已丢失.txt", &root.join("missing.txt"), CollectKind::File);
        assert!(missing.is_err(), "链接源在收入时必须可用");
        // 另一条链接的源消失后按删除流程清理，只移除该失效条目并留下可恢复快照。
        let gone_source = root.join("gone.txt");
        fs::write(&gone_source, "gone").unwrap();
        let gone = create_link(&root, "gone.txt", &gone_source, CollectKind::File).unwrap();
        fs::remove_file(&gone_source).unwrap();
        assert!(!get_item(&root, &gone.name).unwrap().available);
        let note = create(&root, "保留正文").unwrap();
        assert_eq!(clean_unavailable_mappings(&root).unwrap(), 1);
        assert!(get_item(&root, &gone.name).is_err());
        assert!(get_item(&root, &item.name).unwrap().available);
        assert!(!directory(&root).join("items").exists());
        assert!(get_item(&root, &note.name).unwrap().available);
        assert_eq!(fs::read(&source).unwrap(), b"restored");
        let restored = restore_latest(&root).unwrap().unwrap();
        assert_eq!(restored.name, gone.name);
        assert_eq!((restored.kind, restored.storage, restored.available), (CollectKind::File, CollectStorage::Mapping, false), "源缺失的链接恢复后仍按磁盘事实标不可用");
        // 单条移除不能把链接源、其他条目或笔记一并清走。
        delete(&root, &item.name).unwrap();
        assert_eq!(fs::read(&source).unwrap(), b"restored");
        assert!(get_item(&root, &note.name).unwrap().available);
        let restored = restore_latest(&root).unwrap().unwrap();
        assert_eq!((restored.name, restored.storage, restored.available), (item.name, CollectStorage::Mapping, true));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn root_images_keep_identity_and_do_not_scan_document_resources()
    {
        let root = std::env::temp_dir().join(format!("collect-root-images-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp())); // 本测试独占目录。
        let bytes = b"\x89PNG\r\n\x1a\n"; // 图片读取的 PNG 签名。
        let note = create(&root, "正文").unwrap(); // 插图仍归属同名文档目录。
        write_resource_bytes(&root, &note.name, "reference.png", bytes).unwrap();
        let image = create_image(&root, "reference.png", bytes).unwrap();
        let second = create_image(&root, "reference.png", bytes).unwrap(); // 同名收入保留两份。
        assert_eq!(image.name, "reference.png");
        assert_eq!(second.name, "reference-2.png");
        assert_eq!(Path::new(image.path.as_ref().unwrap()).parent(), Some(directory(&root).as_path()));
        assert_eq!(image.storage, CollectStorage::RootFile);
        assert_eq!(list(&root).unwrap().len(), 3, "文档资源目录里的文件不是独立条目");
        assert!(read_image(&root, &image.name, "ignored.png").unwrap().starts_with("data:image/png;base64,"));
        assert!(get_item(&root, "../reference.png").is_err());
        set_pinned(&root, &image.name, true).unwrap();
        delete(&root, &image.name).unwrap();
        fs::write(directory(&root).join(&image.name), b"conflict").unwrap();
        assert_eq!(restore_latest(&root).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(directory(&root).join(&image.name)).unwrap(), b"conflict");
        fs::remove_file(directory(&root).join(&image.name)).unwrap();
        let restored = restore_latest(&root).unwrap().unwrap();
        assert_eq!(restored.name, image.name);
        assert_eq!((restored.kind, restored.storage), (CollectKind::Image, CollectStorage::RootFile));
        assert!(restored.pinned);
        assert_eq!(fs::read(restored.path.unwrap()).unwrap(), bytes);
        assert!(directory(&root).join(note.name.trim_end_matches(".md")).join("reference.png").is_file());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn mapped_image_keeps_image_preview_and_mapping_storage()
    {
        let base = std::env::temp_dir().join(format!("collect-mapped-image-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp())); // 本测试独占根。
        fs::create_dir_all(&base).unwrap();
        let config = base.join("config");
        let source = base.join("linked.png");
        fs::write(&source, b"\x89PNG\r\n\x1a\nmapped").unwrap();
        let result = receive(&config, None, IncomingContent::Files(vec![source.to_string_lossy().into_owned()]), "link", false).unwrap();
        assert_eq!((result.processed, result.had_move), (1, false));
        let mapped = list(&config).unwrap().pop().unwrap();
        assert_eq!((mapped.kind, mapped.storage, mapped.available), (CollectKind::Image, CollectStorage::Mapping, true));
        assert_eq!(mapped.name, "linked.png");
        assert_eq!(mapped.path.as_deref(), Some(source.to_string_lossy().as_ref()));
        let manifest: serde_json::Value = serde_json::from_slice(&fs::read(config.join("collect.json")).unwrap()).unwrap();
        assert_eq!(manifest["items"][0]["source"]["kind"], "link");
        assert_eq!(manifest["items"][0]["source"]["origin"], source.to_string_lossy().as_ref());
        // 链接图片按内容预览与读取，不因保存方式是映射而降级成普通文件。
        assert!(read_image(&config, &mapped.name, "ignored.png").unwrap().starts_with("data:image/png;base64,"));
        let export = prepare_export(&config, std::slice::from_ref(&mapped.name)).unwrap();
        assert_eq!(export.paths, vec![source.to_string_lossy().into_owned()]);
        assert!(export.text.is_empty());
        // 内部复制保留链接记录与图片类型，只新增清单引用，不复制源文件字节。
        let copied = receive_items(&config, None, std::slice::from_ref(&mapped.name), false).unwrap();
        assert_eq!((copied.processed, copied.failures.len()), (1, 0));
        let items = list(&config).unwrap();
        assert_eq!(items.len(), 2);
        for item in &items
        {
            assert_eq!((item.kind, item.storage, item.available), (CollectKind::Image, CollectStorage::Mapping, true));
            assert_eq!(item.path.as_deref(), Some(source.to_string_lossy().as_ref()));
        }
        assert!(items.iter().any(|item| item.name == "linked-2.png"));
        // 映射图片仍可附加到文本条目正文；只有目标文件缺失才降级不可用。
        let note = create(&config, "").unwrap();
        let appended = receive_items(&config, Some(&note.name), std::slice::from_ref(&mapped.name), false).unwrap();
        assert_eq!((appended.processed, appended.failures.len()), (1, 0));
        assert!(get_item(&config, &note.name).unwrap().content.contains("linked.png"));
        fs::remove_file(&source).unwrap();
        for item in list(&config).unwrap().iter().filter(|item| item.storage == CollectStorage::Mapping)
        {
            assert_eq!(item.kind, CollectKind::Image);
            assert!(!item.available);
        }
        assert_eq!(clean_unavailable_mappings(&config).unwrap(), 2);
        assert_eq!(list(&config).unwrap().len(), 1);
        assert!(get_item(&config, &note.name).unwrap().available);
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn mapping_kind_follows_media_extension()
    {
        assert_eq!(content_kind("song.mp3", "/missing"), CollectKind::Media);
        assert_eq!(content_kind("clip.MP4", "/missing"), CollectKind::Media);
        assert_eq!(content_kind("扫描件", "/x/photo.webp"), CollectKind::Image);
        assert_eq!(content_kind("报告.pdf", "/x/报告.pdf"), CollectKind::File);
        assert_eq!(media_label(Path::new("voice.opus")), Some("音频"));
        assert_eq!(media_label(Path::new("movie.mkv")), Some("视频"));
        assert_eq!(media_label(Path::new("report.pdf")), None);
    }

    #[test]
    fn created_manifest_entry_keeps_source_kind_and_managed_path()
    {
        let root = std::env::temp_dir().join(format!("collect-managed-entry-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        fs::create_dir_all(&root).unwrap();
        let source = root.join("photo.png");
        fs::write(&source, b"image").unwrap();
        let copied = import_managed(&root.join("config"), "photo.png", &source, "copy", CollectKind::Image).unwrap();
        let manifest = manifest::load(&root.join("config")).unwrap();
        let item = manifest.find(&copied.name).unwrap();
        assert_eq!(item.source.kind, CollectSourceKind::Copy);
        assert_eq!(item.source.origin.as_deref(), Some(source.to_string_lossy().as_ref()));
        assert_eq!(Path::new(&item.path).parent(), Some(directory(&root.join("config")).as_path()));
        assert_eq!(fs::read(&item.path).unwrap(), b"image");
        assert!(source.exists());
        assert!(manifest.items.iter().all(|entry| entry.source.origin.as_deref() != Some(entry.path.as_str())));
        fs::remove_dir_all(root).unwrap();
    }
}

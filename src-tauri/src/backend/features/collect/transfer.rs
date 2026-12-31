use super::manifest;
use super::{CollectItem, CollectKind, CollectStorage, get_item};
use serde::Serialize;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct CollectFailure
{
    pub name: String,
    pub error: String,
}

#[derive(Clone, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ReceiveResult
{
    pub processed: usize,
    pub skipped: usize,
    pub failures: Vec<CollectFailure>,
    pub had_move: bool,
    pub moved: usize,
}

impl ReceiveResult
{
    /// 只有本次拖入的每个来源都真实移入目标，才能向 OLE 源声明移动已由目标完成。
    pub(crate) fn moved_every_source(&self, expected: usize) -> bool
    {
        expected > 0 && self.moved == expected && self.processed == expected && self.skipped == 0 && self.failures.is_empty()
    }
}

#[cfg(test)]
mod receipt_tests
{
    use super::*;

    #[test]
    fn move_receipt_requires_every_source_actually_moved()
    {
        let complete = ReceiveResult { processed: 2, moved: 2, had_move: true, ..Default::default() };
        assert!(complete.moved_every_source(2));
        // 超限回退、链接、跳过或只移动一部分都保留源文件，不能把部分成功写成整批移动完成。
        for result in [
            ReceiveResult { processed: 2, moved: 1, had_move: true, ..Default::default() },
            ReceiveResult { processed: 2, moved: 0, had_move: false, ..Default::default() },
            ReceiveResult { processed: 1, moved: 1, skipped: 1, had_move: true, ..Default::default() },
            ReceiveResult { processed: 2, moved: 2, had_move: true, failures: vec![CollectFailure { name: "坏项".into(), error: "失败".into() }], ..Default::default() },
        ]
        {
            assert!(!result.moved_every_source(2));
        }
        assert!(!complete.moved_every_source(3));
        assert!(!ReceiveResult::default().moved_every_source(0));
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PreparedExport
{
    pub names: Vec<String>,
    pub paths: Vec<String>,
    pub text: String,
    pub result: ReceiveResult,
}

/// 导出/拖出准备：文本交付条目 path 对应的 Markdown 与旁侧资源目录，受管文件与外部链接按条目 path 交付引用。
pub(crate) fn prepare_export(config: &Path, names: &[String]) -> Result<PreparedExport, String>
{
    let mut export = PreparedExport { names: Vec::new(), paths: Vec::new(), text: String::new(), result: ReceiveResult::default() };
    for name in names
    {
        let item = match get_item(config, name)
        {
            Ok(item) if item.available => item,
            Ok(_) =>
            {
                export.result.skipped += 1;
                continue;
            }
            Err(error) =>
            {
                export.result.failures.push(CollectFailure { name: name.clone(), error: error.to_string() });
                continue;
            }
        };
        export.names.push(item.name.clone());
        export.result.processed += 1;
        match item.storage
        {
            CollectStorage::Markdown =>
            {
                let path = PathBuf::from(item.path.as_deref().unwrap_or_default()); // 清单位置就是文本文件实际位置。
                export.paths.push(path.to_string_lossy().into_owned());
                if let (Some(parent), Some(stem)) = (path.parent(), path.file_stem())
                {
                    let resource = parent.join(stem); // 与 Markdown 同主名的旁侧资源目录。
                    if resource.is_dir()
                    {
                        export.paths.push(resource.to_string_lossy().into_owned());
                    }
                }
                if !export.text.is_empty()
                {
                    export.text.push_str("\n\n");
                }
                export.text.push_str(&plain_text(&item.content));
            }
            CollectStorage::RootFile | CollectStorage::Mapping =>
            {
                if let Some(path) = item.path
                {
                    export.paths.push(path);
                }
            }
        }
    }
    if export.names.is_empty() && export.result.failures.is_empty()
    {
        return Err("没有可拖出的收集项".into());
    }
    // 系统接收唯一文件路径；软件内投放仍保留每条记录的身份和顺序。
    let mut seen = std::collections::HashSet::new();
    export.paths.retain(|path| seen.insert(path.clone()));
    Ok(export)
}

/// 内部投放：受管文本与图片按内容复制或追加，外部链接只复制清单条目引用，保持原条目不变。
pub(crate) fn receive_items(config: &Path, target_name: Option<&str>, names: &[String], editing: bool) -> Result<ReceiveResult, String>
{
    let mut result = ReceiveResult::default();
    let target_kind = target_name.map(|name| get_item(config, name).map(|item| item.kind).map_err(|error| error.to_string())).transpose()?; // 目标类型仅判断一次。
    for name in names
    {
        let item = match get_item(config, name)
        {
            Ok(item) if item.available => item,
            Ok(_) =>
            {
                result.skipped += 1;
                continue;
            }
            Err(error) =>
            {
                result.failures.push(CollectFailure { name: name.clone(), error: error.to_string() });
                continue;
            }
        };
        if target_kind.is_some_and(|kind| kind != CollectKind::Text || matches!(item.kind, CollectKind::Media | CollectKind::File))
        {
            result.skipped += 1;
            continue;
        }
        let outcome = match target_name
        {
            Some(_) if editing => Err("收集项正在编辑，请先关闭编辑窗".into()),
            Some(target) if item.kind == CollectKind::Text => copy_text(config, &item, target).and_then(|content| super::drop::append_text(config, target, &content)),
            Some(target) => fs::read(item.path.as_deref().unwrap_or_default()).map_err(|error| error.to_string()).and_then(|bytes| super::drop::append_image(config, target, &item.display_name, &bytes)),
            None => copy_item(config, &item),
        };
        match outcome
        {
            Ok(()) => result.processed += 1,
            Err(error) => result.failures.push(CollectFailure { name: name.clone(), error }),
        }
    }
    Ok(result)
}

/// 内部复制受管副本：文本复制 Markdown 与资源；受管文件复制字节并生成 copy 来源记录；外部链接只复制清单条目引用。
fn copy_item(config: &Path, item: &CollectItem) -> Result<(), String>
{
    match item.storage
    {
        CollectStorage::Markdown =>
        {
            let created = super::create(config, "").map_err(|error| error.to_string())?;
            let content = copy_text(config, item, &created.name)?;
            super::save(config, &created.name, &content).map_err(|error| error.to_string())?;
        }
        CollectStorage::RootFile =>
        {
            let path = item.path.as_deref().ok_or("收集项路径不可用")?; // 受管文件按条目 path 复制字节，不套用外部偏好与大小上限。
            super::items::import_managed(config, &item.display_name, Path::new(path), "copy", item.kind).map_err(|error| error.to_string())?;
        }
        CollectStorage::Mapping =>
        {
            let path = item.path.as_deref().ok_or("收集项路径不可用")?; // 外部链接不复制文件，只新增保留 link/source/path/type 的清单条目。
            let state = manifest::with_manifest_lock(config, || manifest::load(config)).map_err(|error| error.to_string())?;
            let source = state.find(&item.name).map(|entry| entry.source.clone()).ok_or("收集项不存在")?;
            super::items::clone_link(config, &item.display_name, item.kind, path, &source).map_err(|error| error.to_string())?;
        }
    }
    Ok(())
}

/// 复制自有资源到独占子目录，复用 Markdown 链接改写且不覆盖同名文件。
fn copy_text(config: &Path, item: &CollectItem, target: &str) -> Result<String, String>
{
    let source = super::resource_directory(config, &item.name).map_err(|error| error.to_string())?; // 复用资源归属与重定向校验。
    if !source.exists()
    {
        return Ok(item.content.clone());
    }
    let target_root = super::resource_directory(config, target).map_err(|error| error.to_string())?; // 不写到源条目的资源目录。
    fs::create_dir_all(&target_root).map_err(|error| error.to_string())?;
    let copied = target_root.join(format!("copy-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp())); // 每次复制独占目的路径。
    let mut pending = vec![(source.clone(), copied.clone())]; // 先收集源树，避免同项追加遍历新建目录。
    let mut files = Vec::new(); // 拒绝符号链接，不跟随自有目录外的资源。
    let mut directories = Vec::new(); // 收集后再创建目的目录。
    while let Some((from, to)) = pending.pop()
    {
        directories.push(to.clone());
        for entry in fs::read_dir(&from).map_err(|error| error.to_string())?
        {
            let entry = entry.map_err(|error| error.to_string())?;
            if entry.file_name() == ".managed-images.json"
            {
                continue;
            } // 复制文件后重新登记身份，不传播源文件的归属证据。
            let kind = entry.file_type().map_err(|error| error.to_string())?;
            if kind.is_symlink() || entry.path().canonicalize().map_err(|error| error.to_string())? != entry.path()
            {
                return Err("资源目录不能包含重定向".into());
            }
            if kind.is_dir()
            {
                pending.push((entry.path(), to.join(entry.file_name())));
            }
            else if kind.is_file()
            {
                files.push((entry.path(), to.join(entry.file_name())));
            }
        }
    }
    for path in directories
    {
        fs::create_dir(path).map_err(|error| error.to_string())?;
    }
    for (from, to) in files
    {
        fs::copy(from, &to).map_err(|error| error.to_string())?;
        super::cleanup::record(&target_root, &to);
    }
    let old = source.file_name().unwrap().to_string_lossy(); // 只替换源自有目录的链接。
    let new = copied.strip_prefix(super::directory(config).canonicalize().map_err(|error| error.to_string())?).map_err(|error| error.to_string())?.to_string_lossy().replace('\\', "/");
    Ok(super::references::rename_resources(&item.content, &old, &new))
}

fn plain_text(markdown: &str) -> String
{
    use pulldown_cmark::{Event, Parser, Tag, TagEnd};
    let mut text = String::new(); // 完整正文，无列表摘要长度截断。
    let mut links = Vec::new(); // 保留链接地址与嵌套结束次序。
    for event in Parser::new(markdown)
    {
        match event
        {
            Event::Text(value) | Event::Code(value) => text.push_str(&value),
            Event::SoftBreak | Event::HardBreak => text.push('\n'),
            Event::Start(Tag::Item) => text.push_str("- "),
            Event::Start(Tag::Link { dest_url, .. } | Tag::Image { dest_url, .. }) => links.push(dest_url.into_string()),
            Event::End(TagEnd::Link | TagEnd::Image) =>
            {
                if let Some(url) = links.pop()
                {
                    text.push_str(&format!(" ({url})"));
                }
            }
            Event::End(TagEnd::Paragraph | TagEnd::Heading(_) | TagEnd::CodeBlock | TagEnd::List(_)) => text.push_str("\n\n"),
            Event::End(TagEnd::Item) =>
            {
                if !text.ends_with('\n')
                {
                    text.push('\n');
                }
            }
            Event::Rule => text.push_str("\n\n"),
            _ =>
            {}
        }
    }
    text.trim_end().to_string()
}

#[cfg(test)]
mod tests
{
    use super::*;
    use super::super::{directory, list};

    #[test]
    fn copies_keep_sources_resources_and_partial_outcomes()
    {
        let root = std::env::temp_dir().join(format!("collect-transfer-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp())); // 独立磁盘事实，验证实际资源复制。
        let _ = fs::remove_dir_all(&root);
        let text = super::super::create(&root, "# 标题\n\n**正文** [网站](https://example.com)").unwrap();
        let reference = super::super::write_resource_bytes(&root, &text.name, "photo.png", b"image").unwrap();
        super::super::save(&root, &text.name, &format!("{}\n\n![图片](<{reference}>)", text.content)).unwrap();
        let target = super::super::create(&root, "目标\n").unwrap();
        let image = super::super::items::create_image(&root, "photo.png", b"image").unwrap();
        let file_path = root.join("file.txt"); // 外部源文件在删除或复制条目后仍存在。
        fs::write(&file_path, b"file").unwrap();
        let file = super::super::items::create_link(&root, "file.txt", &file_path, CollectKind::File).unwrap();
        let names = vec![text.name.clone(), image.name.clone(), file.name.clone()]; // 文本、图片匹配，文件链接跳过。
        let blocked = receive_items(&root, Some(&target.name), &names, true).unwrap();
        assert_eq!((blocked.processed, blocked.skipped, blocked.failures.len()), (0, 1, 2));
        let result = receive_items(&root, Some(&target.name), &names, false).unwrap();
        assert_eq!((result.processed, result.skipped, result.failures.len()), (2, 1, 0));
        let content = get_item(&root, &target.name).unwrap().content;
        assert!(content.starts_with("目标\n\n# 标题"));
        assert!(!content.contains(&reference));
        assert!(content.contains("/copy-"));
        let copied = receive_items(&root, None, &names, false).unwrap();
        assert_eq!((copied.processed, copied.failures.len()), (3, 0));
        assert!(names.iter().all(|name| get_item(&root, name).unwrap().available));
        let export = prepare_export(&root, &names).unwrap();
        assert!(export.text.contains("标题\n\n正文 网站 (https://example.com)"));
        assert!(!export.text.contains("**"));
        assert_eq!(export.paths.len(), 4, "文本 Markdown、资源目录、受管图片和外部链接各交付实际路径");
        assert_eq!(export.paths[0], text.path.as_deref().unwrap());
        // 两条记录允许引用同一源文件：内部按记录，Windows 按文件交接。
        let alias = super::super::items::create_link(&root, "第二条映射", &file_path, CollectKind::File).unwrap();
        let pair = vec![file.name.clone(), alias.name];
        let aliases = prepare_export(&root, &pair).unwrap();
        assert_eq!(aliases.names, pair);
        assert_eq!(aliases.paths, vec![file_path.to_string_lossy().into_owned()]);
        super::super::delete(&root, &file.name).unwrap();
        assert!(file_path.is_file());
        assert_eq!(super::super::restore_latest(&root).unwrap().unwrap().name, file.name);
        assert_eq!(list(&root).unwrap().iter().filter(|item| item.storage == CollectStorage::Mapping).count(), 3, "原链接、别名与内部复制链接各一条");
        fs::remove_dir_all(root).unwrap();
    }

    /// 受管文档/媒体内部复制按字节生成 copy 新条目，不套外部大小限制；导出与拖出优先使用清单完整路径。
    #[test]
    fn managed_documents_copy_bytes_and_export_item_paths()
    {
        let base = std::env::temp_dir().join(format!("collect-transfer-managed-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp()));
        fs::create_dir_all(&base).unwrap();
        let config = base.join("config");
        let source = base.join("报告.pdf");
        let audio = base.join("track.mp3");
        fs::write(&source, b"pdf-bytes").unwrap();
        fs::write(&audio, b"audio-bytes").unwrap();
        let received = super::super::receive(&config, None, super::super::IncomingContent::Files(vec![source.to_string_lossy().into_owned(), audio.to_string_lossy().into_owned()]), "copy", false).unwrap();
        assert_eq!((received.processed, received.failures.len()), (2, 0));
        let listed = list(&config).unwrap();
        let document = listed.iter().find(|item| item.kind == CollectKind::File).unwrap();
        let media = listed.iter().find(|item| item.kind == CollectKind::Media).unwrap();
        let before = manifest::load(&config).unwrap();
        let result = receive_items(&config, None, &[document.name.clone(), media.name.clone()], false).unwrap();
        assert_eq!((result.processed, result.failures.len()), (2, 0));
        let after = list(&config).unwrap();
        assert_eq!(after.len(), 4, "内部复制各新增一条，原条目保留");
        for original in [document, media]
        {
            assert!(get_item(&config, &original.name).unwrap().available, "原条目保留");
            let duplicate = after.iter().find(|item| item.name == format!("{}-2{}", Path::new(&original.name).file_stem().unwrap().to_string_lossy(), Path::new(&original.name).extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default())).expect("同名副本加 -2 后缀");
            assert_eq!(duplicate.kind, original.kind);
            assert_eq!(duplicate.storage, CollectStorage::RootFile);
            assert_eq!(fs::read(duplicate.path.as_ref().unwrap()).unwrap(), fs::read(original.path.as_ref().unwrap()).unwrap());
            let entry = manifest::load(&config).unwrap().items.into_iter().find(|entry| entry.name == duplicate.name).unwrap();
            assert_eq!(entry.source.kind, manifest::CollectSourceKind::Copy);
            assert_eq!(entry.source.origin.as_deref(), original.path.as_deref(), "受管副本记录原受管路径为来源");
            assert!(!entry.pinned);
            assert_eq!(before.find(&original.name).unwrap().path, original.path.clone().unwrap());
        }
        let export = prepare_export(&config, &[document.name.clone(), media.name.clone()]).unwrap();
        let mut expected = vec![document.path.clone().unwrap(), media.path.clone().unwrap()];
        assert_eq!(export.paths.len(), 2);
        expected.sort();
        let mut actual = export.paths.clone();
        actual.sort();
        assert_eq!(actual, expected, "导出直接使用清单 path，而非拼接 collect/name");
        assert!(export.text.is_empty());
        // 资源目录随文本条目路径导出，重命名后仍以清单 path 为准。
        let note = super::super::create(&config, "正文").unwrap();
        let resource = super::super::write_resource_bytes(&config, &note.name, "pic.png", b"img").unwrap();
        super::super::save(&config, &note.name, &format!("![图片](<{resource}>)")) .unwrap();
        super::super::rename(&config, &note.name, "改名.md", None).unwrap();
        let renamed = get_item(&config, "改名.md").unwrap();
        let export = prepare_export(&config, &[renamed.name.clone()]).unwrap();
        assert_eq!(export.paths, vec![renamed.path.clone().unwrap(), directory(&config).join("改名").to_string_lossy().into_owned()]);
        fs::remove_dir_all(base).unwrap();
    }
}

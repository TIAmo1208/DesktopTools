use super::items::is_image_path;
use super::*;

/// 原生回调已取得所有权的内容，一次拖放仅选择一种表示。
pub(crate) enum IncomingContent
{
    Text(String),
    Link(String),
    Files(Vec<String>),
    Image
    {
        bytes: Vec<u8>,
        dib: bool,
    },
}

/// 串行收入并读取磁盘最新正文，逐项保留处理、跳过和失败结果。
pub(crate) fn receive(config: &Path, target: Option<&str>, content: IncomingContent, mode: &str, editing: bool) -> Result<super::ReceiveResult, String>
{
    receive_with_progress(config, target, content, mode, 0, editing, |_| {})
}

/// 进度以已处理完的路径数计，包括跳过和失败，不将检查过的文件都算作收入成功。
pub(crate) fn receive_with_progress(config: &Path, target: Option<&str>, content: IncomingContent, mode: &str, limit_bytes: u64, editing: bool, mut advanced: impl FnMut(usize)) -> Result<super::ReceiveResult, String>
{
    static RECEIVING: std::sync::Mutex<()> = std::sync::Mutex::new(()); // ponytail: 拖入低频，跨工作区吞吐有需求再拆分锁。
    let _guard = RECEIVING.lock().map_err(|_| "收集收入状态不可用")?;
    let content = match content
    {
        IncomingContent::Text(text) if !text.trim().contains(char::is_whitespace) && tauri::Url::parse(text.trim()).is_ok_and(|url| matches!(url.scheme(), "http" | "https")) => IncomingContent::Link(text.trim().to_string()),
        content => content,
    }; // 自动识别的链接继续经过统一转换，不能落入不可达分支。
    let content = match content
    {
        IncomingContent::Image { bytes, dib } => IncomingContent::Image { bytes: crate::backend::platform::windows::drop_content::image_png(&bytes, dib)?, dib: false },
        IncomingContent::Link(url) =>
        {
            let parsed = tauri::Url::parse(url.trim()).map_err(|_| "拖入链接无效")?;
            if !matches!(parsed.scheme(), "http" | "https")
            {
                return Err("只接收 HTTP(S) 链接".into());
            }
            IncomingContent::Text(format!("[{}](<{}>)", escape_label(url.trim()), parsed.as_str().replace('<', "%3C").replace('>', "%3E")))
        }
        IncomingContent::Files(paths) =>
        {
            if paths.is_empty() || paths.len() > 512
            {
                return Err("拖入文件数量无效".into());
            }
            IncomingContent::Files(paths)
        }
        content => content,
    };
    let mut result = super::ReceiveResult::default();
    let target_kind = target.map(|name| get_item(config, name).map(|item| item.kind).map_err(|error| error.to_string())).transpose()?; // 一次操作只判断一次实际目标类型。
    if target_kind.is_some_and(|kind| kind != CollectKind::Text)
    {
        result.skipped = match &content
        {
            IncomingContent::Files(paths) => paths.len(),
            _ => 1,
        };
        return Ok(result);
    }
    match content
    {
        IncomingContent::Text(text) =>
        {
            let outcome = if target.is_some() && editing
            {
                Err("收集项正在编辑，请先关闭编辑窗".into())
            }
            else if let Some(name) = target
            {
                append_text(config, name, &text)
            }
            else
            {
                super::create(config, &text).map(|_| ()).map_err(|error| error.to_string())
            };
            match outcome
            {
                Ok(()) => result.processed = 1,
                Err(error) => result.failures.push(CollectFailure { name: target.unwrap_or("拖入文本").into(), error }),
            }
        }
        IncomingContent::Image { bytes, .. } =>
        {
            if let Some(name) = target
            {
                if editing
                {
                    result.failures.push(CollectFailure { name: name.into(), error: "收集项正在编辑，请先关闭编辑窗".into() });
                    return Ok(result);
                }
                append_image(config, name, "拖入图片.png", &bytes)?;
            }
            else
            {
                items::create_image(config, "图片", &bytes).map_err(|error| error.to_string())?;
            }
            result.processed = 1;
        }
        IncomingContent::Files(paths) =>
        {
            for (done, source) in paths.into_iter().enumerate()
            {
                if done != 0 { advanced(done); }
                let path = Path::new(&source);
                let display = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
                if path.is_dir()
                {
                    result.skipped += 1;
                    continue;
                }
                if !path.is_file()
                {
                    result.failures.push(CollectFailure { name: source, error: "拖入文件不可用".into() });
                    continue;
                }
                if is_image_path(path)
                {
                    if mode != "copy" && mode != "move" && mode != "link"
                    {
                        result.failures.push(CollectFailure { name: source, error: "图片收入方式无效".into() });
                        continue;
                    }
                    let size = match fs::metadata(path)
                    {
                        Ok(metadata) => metadata.len(),
                        Err(error) => {
                            result.failures.push(CollectFailure { name: source, error: error.to_string() });
                            continue;
                        }
                    };
                    let over_limit = mode != "link" && limit_bytes > 0 && size > limit_bytes; // link 本来就不复制移动；超限改走映射/绝对路径引用。
                    if let Some(target) = target
                    {
                        let outcome = if editing
                        {
                            Err("收集项正在编辑，请先关闭编辑窗".into())
                        }
                        else
                        {
                            import_resource_with_limit(config, target, path, mode, limit_bytes).map_err(|error| error.to_string()).and_then(|reference| {
                                if mode == "move" && !over_limit
                                {
                                    result.had_move = true;
                                }
                                append_text(config, target, &format!("![{}](<{}>)", escape_label(&display), escape_reference(&reference))).map_err(|error| format!("正文保存失败，图片保留在 {reference}：{error}"))
                            })
                        }; // 沿用图片原始格式及复制、移动、链接语义；超限的 copy/move 退为指向源文件的绝对路径引用。
                        match outcome
                        {
                            Ok(()) => result.processed += 1,
                            Err(error) => result.failures.push(super::CollectFailure { name: source, error }),
                        }
                    }
                    else
                    {
                        // 独立图片遵守收入方式：link 与超限的 copy/move 建立指向源文件的映射条目，其余直接复制或移入 collect 根目录。
                        let mapped = mode == "link" || over_limit;
                        let outcome = if mapped
                        {
                            items::create_mapping(config, &display, &source).map(|_| false)
                        }
                        else
                        {
                            items::import_image(config, &display, path, mode).map(|_| mode == "move")
                        };
                        match outcome
                        {
                            Ok(moved) =>
                            {
                                result.processed += 1;
                                result.had_move |= moved;
                            }
                            Err(error) => result.failures.push(super::CollectFailure { name: source, error: error.to_string() }),
                        }
                    }
                }
                else if target.is_some()
                {
                    result.skipped += 1;
                }
                else
                {
                    match items::create_mapping(config, &display, &source)
                    {
                        Ok(_) => result.processed += 1,
                        Err(error) => result.failures.push(super::CollectFailure { name: source, error: error.to_string() }),
                    }
                }
            }
        }
        IncomingContent::Link(_) => unreachable!("链接已经转换为 Markdown"),
    }
    Ok(result)
}

pub(super) fn append_text(config: &Path, name: &str, text: &str) -> Result<(), String>
{
    let path = safe_file(&directory(config), name).map_err(|error| error.to_string())?;
    let mut current = fs::read_to_string(path).map_err(|error| format!("目标收集项不可用：{error}"))?;
    if !current.is_empty()
    {
        if !current.ends_with('\n')
        {
            current.push('\n');
        }
        if !current.ends_with("\n\n")
        {
            current.push('\n');
        }
    }
    current.push_str(text);
    save(config, name, &current).map_err(|error| error.to_string())
}

pub(super) fn append_image(config: &Path, name: &str, display: &str, bytes: &[u8]) -> Result<(), String>
{
    let resource = write_resource_bytes(config, name, display, bytes).map_err(|error| error.to_string())?;
    append_text(config, name, &format!("![图片](<{}>)", escape_reference(&resource))).map_err(|error| format!("正文保存失败，图片已保留在 {resource}：{error}"))
}

fn escape_label(text: &str) -> String { text.replace('\\', "\\\\").replace('[', "\\[").replace(']', "\\]").replace('<', "\\<").replace('>', "\\>").replace(['\r', '\n'], " ") }
fn escape_reference(reference: &str) -> String
{
    let reference = reference.strip_prefix(r"\\?\UNC\").map_or_else(|| reference.strip_prefix(r"\\?\").unwrap_or(reference).to_string(), |unc| format!("//{unc}"));
    reference.replace('\\', "/").replace('<', "%3C").replace('>', "%3E").replace('\r', "%0D").replace('\n', "%0A")
}

#[cfg(test)]
mod tests
{
    use super::*;
    #[test]
    fn labels_and_references_are_escaped()
    {
        assert_eq!(escape_reference(r"\\?\UNC\server\share\图片.png"), "//server/share/图片.png");
        assert_eq!(escape_label("<b>[图片]</b>"), r"\<b\>\[图片\]\</b\>");
    }

    #[test]
    fn income_preserves_partial_results_and_editor_content()
    {
        let root = std::env::temp_dir().join(format!("collect-income-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp())); // 本测试独占目录。
        fs::create_dir_all(&root).unwrap();
        let image = root.join("sample.jpg"); // 验证原格式与移动语义。
        let file = root.join("sample.txt"); // 普通文件只创建映射。
        fs::write(&image, b"image-bytes").unwrap();
        fs::write(&file, b"source").unwrap();
        let result = receive(&root, None, IncomingContent::Text("https://example.com/".into()), "copy", false).unwrap();
        assert_eq!(result.processed, 1);
        let text = list(&root).unwrap().pop().unwrap(); // 链接必须转换而不能 panic。
        assert_eq!(text.content, "[https://example.com/](<https://example.com/>)");
        let paths = vec![root.join("missing.png").to_string_lossy().into_owned(), image.to_string_lossy().into_owned(), file.to_string_lossy().into_owned(), root.to_string_lossy().into_owned()]; // 失效项不阻止后续同类型项。
        let result = receive(&root, None, IncomingContent::Files(paths), "move", false).unwrap();
        assert_eq!((result.processed, result.skipped, result.failures.len(), result.had_move), (2, 1, 1, true));
        assert!(!image.exists()); // 独立图片遵守图片收入方式：移动模式下源文件进入 collect 根目录。
        assert!(file.exists());
        let image_item = list(&root).unwrap().into_iter().find(|item| item.kind == CollectKind::Image).unwrap();
        assert!(image_item.path.as_ref().unwrap().ends_with(".jpg"));
        assert_eq!(Path::new(image_item.path.as_ref().unwrap()).parent(), Some(directory(&root).as_path()));
        let result = receive(&root, Some(&text.name), IncomingContent::Text("不可覆盖".into()), "copy", true).unwrap();
        assert_eq!(result.failures.len(), 1);
        assert_eq!(get_item(&root, &text.name).unwrap().content, text.content);
        fs::write(&image, b"image-bytes").unwrap();
        let result = receive(&root, Some(&text.name), IncomingContent::Files(vec![image.to_string_lossy().into_owned(), file.to_string_lossy().into_owned()]), "copy", true).unwrap();
        assert_eq!((result.processed, result.skipped, result.failures.len()), (0, 1, 1));
        let result = receive(&root, Some(&text.name), IncomingContent::Files(vec![image.to_string_lossy().into_owned()]), "move", false).unwrap();
        assert_eq!((result.processed, result.had_move), (1, true));
        assert!(!image.exists());
        assert!(get_item(&root, &text.name).unwrap().content.contains("sample.jpg"));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn copy_move_limit_maps_images_and_links_into_text()
    {
        let base = std::env::temp_dir().join(format!("collect-limit-{}", crate::backend::infrastructure::tools::time::next_timeline_timestamp())); // 本测试独占根。
        let big = vec![7u8; 16];
        let small = b"img".to_vec();

        // 纯文本不走限制逻辑，不再受固定 1 MiB 拦截。
        let text_root = base.join("text");
        fs::create_dir_all(&text_root).unwrap();
        let text = super::super::create(&text_root, "").unwrap();
        let result = receive_with_progress(&text_root, Some(&text.name), IncomingContent::Text("x".repeat(4096)), "copy", 8, false, |_| {}).unwrap();
        assert_eq!((result.processed, result.failures.len()), (1, 0), "纯文本不受文件复制/移动大小限制");

        // 独立图片 copy 未超限：复制到 collect 根目录、保留源文件；move 未超限：移入根目录并删除源文件。
        let copy_root = base.join("copy");
        fs::create_dir_all(&copy_root).unwrap();
        let copy_source = base.join("small-copy.png");
        fs::write(&copy_source, &small).unwrap();
        let result = receive_with_progress(&copy_root, None, IncomingContent::Files(vec![copy_source.to_string_lossy().into_owned()]), "copy", 1024, false, |_| {}).unwrap();
        assert_eq!((result.processed, result.had_move), (1, false));
        assert!(copy_source.exists());
        let copied = list(&copy_root).unwrap().pop().unwrap();
        assert_eq!(copied.kind, CollectKind::Image);
        assert_eq!(copied.storage, CollectStorage::RootFile);
        assert_eq!(fs::read(copied.path.unwrap()).unwrap(), small);

        let move_root = base.join("move");
        fs::create_dir_all(&move_root).unwrap();
        let move_source = base.join("small-move.png");
        fs::write(&move_source, &small).unwrap();
        let result = receive_with_progress(&move_root, None, IncomingContent::Files(vec![move_source.to_string_lossy().into_owned()]), "move", 1024, false, |_| {}).unwrap();
        assert_eq!((result.processed, result.had_move), (1, true));
        assert!(!move_source.exists(), "移动模式必须移走未超限的独立图片源文件");
        let moved = list(&move_root).unwrap().pop().unwrap();
        assert_eq!(moved.kind, CollectKind::Image);
        assert_eq!(moved.storage, CollectStorage::RootFile);
        assert_eq!(Path::new(moved.path.as_ref().unwrap()).parent(), Some(directory(&move_root).as_path()));
        assert_eq!(fs::read(moved.path.unwrap()).unwrap(), small);

        // 超限的 copy/move 独立图片改走映射：源文件留在原处、不复制；link 同样生成映射条目。
        for (name, mode) in [("big-copy.png", "copy"), ("big-move.png", "move"), ("small-link.png", "link")] {
            let root = base.join(format!("{mode}-{name}"));
            fs::create_dir_all(&root).unwrap();
            let source = base.join(name);
            fs::write(&source, if mode == "link" { &small } else { &big }).unwrap();
            let result = receive_with_progress(&root, None, IncomingContent::Files(vec![source.to_string_lossy().into_owned()]), mode, 8, false, |_| {}).unwrap();
            assert_eq!((result.processed, result.failures.len(), result.had_move), (1, 0, false), "{mode} {name}");
            assert!(source.exists(), "{mode} {name} 源文件必须保留");
            let mapped = list(&root).unwrap().pop().unwrap();
            assert_eq!(mapped.kind, CollectKind::Image, "{mode} {name} 图片映射仍是图片内容");
            assert_eq!(mapped.storage, CollectStorage::Mapping, "{mode} {name} 应生成映射条目");
            assert!(mapped.available);
            assert_eq!(mapped.path.as_deref(), Some(source.to_string_lossy().as_ref()));
            assert_eq!(list(&root).unwrap().len(), 1, "{mode} {name} 不得产生额外图片副本");
        }

        // 拖到已有文本项：copy 未超限才复制进资源目录；超限时正文写指向源文件的绝对路径引用，不复制不移动。
        let note_root = base.join("note");
        fs::create_dir_all(&note_root).unwrap();
        let note = super::super::create(&note_root, "正文").unwrap();
        let small_target = base.join("small-target.png");
        let big_target = base.join("big-target.png");
        fs::write(&small_target, &small).unwrap();
        fs::write(&big_target, &big).unwrap();
        let result = receive_with_progress(&note_root, Some(&note.name), IncomingContent::Files(vec![small_target.to_string_lossy().into_owned()]), "copy", 1024, false, |_| {}).unwrap();
        assert_eq!((result.processed, result.had_move), (1, false));
        assert!(small_target.exists());
        let content = get_item(&note_root, &note.name).unwrap().content;
        assert!(content.contains("small-target.png"), "{content}");
        let note_resources = directory(&note_root).join(Path::new(&note.name).file_stem().unwrap()); // 文档同名资源目录按 Markdown 文件名的词干定位。
        assert!(note_resources.join("small-target.png").is_file(), "未超限 copy 应写入文档资源目录");
        let result = receive_with_progress(&note_root, Some(&note.name), IncomingContent::Files(vec![big_target.to_string_lossy().into_owned()]), "copy", 8, false, |_| {}).unwrap();
        assert_eq!((result.processed, result.had_move), (1, false));
        assert!(big_target.exists());
        let content = get_item(&note_root, &note.name).unwrap().content;
        assert!(content.contains("big-target.png"), "超限应把源文件绝对路径引用写入正文：{content}");
        assert!(!note_resources.join("big-target.png").exists(), "超限 copy 不得写入资源目录");
        fs::remove_dir_all(base).unwrap();
    }
}

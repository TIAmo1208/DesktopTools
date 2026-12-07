//! 原生预览的 Markdown 片段映射。
//!
//! 页面用 markdown-to-jsx 在 WebView 里排版；原生没有 DOM，检索不到成熟的「Markdown → Direct2D」渲染 crate，
//! 因此复用已在依赖里的 `pulldown-cmark`（收集项引用与清理已在用）解析，再由本模块把事件摊平成可绘制的块，
//! 交给现有 DirectWrite 绘制。这样不新增第二套 Markdown 解析器，也不引入浏览器内核。
//!
//! 边界：只做只读预览需要的块级结构；行内强调摊平为纯文本；图片给文字占位（真正的图片由
//! [`super::preview`] 解码后另画）；列表嵌套摊平成单层，不缩进排版。

#![allow(dead_code)] // 预览窗接入（#19）前只由测试使用。

use pulldown_cmark::{CodeBlockKind, Event, HeadingLevel, Parser, Tag, TagEnd};

/// 预览里的一个可绘制块。
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PreviewBlock
{
    /// 标题：级别 1–6 与纯文本。
    Heading { level: u8, text: String },
    /// 段落：纯文本，软换行保留为换行符。
    Paragraph { text: String },
    /// 列表项：行首标记（无序 `- `、有序 `1. `）+ 文本。
    ListItem { marker: String, text: String },
    /// 代码块：保留原始行。
    Code { text: String },
    /// 引用块：纯文本。
    Quote { text: String },
    /// 图片：只给替代文字占位。
    Image { alt: String },
    /// 分隔线。
    Rule,
}

/// 解析一段 Markdown 成预览块；空文档返回空列表。
pub(crate) fn blocks(markdown: &str) -> Vec<PreviewBlock>
{
    #[derive(Clone, Debug)]
    enum Kind
    {
        Heading(u8),
        Paragraph,
        ListItem(String),
        Quote,
        Code,
        Image,
    }
    let heading_level = |level: HeadingLevel| level as u8; // HeadingLevel::H1 = 1。
    let mut blocks = Vec::new();
    let mut current: Option<(Kind, String)> = None;
    let mut ordered: Vec<Option<u64>> = Vec::new(); // 有序列表的计数器；无序列表压 None。
    let flush = |current: &mut Option<(Kind, String)>, blocks: &mut Vec<PreviewBlock>| {
        let Some((kind, text)) = current.take()
        else
        {
            return;
        };
        match kind
        {
            Kind::Heading(level) => blocks.push(PreviewBlock::Heading { level, text: text.trim().to_string() }),
            Kind::Paragraph => blocks.push(PreviewBlock::Paragraph { text: text.trim().to_string() }),
            Kind::ListItem(marker) => blocks.push(PreviewBlock::ListItem { marker, text: text.trim().to_string() }),
            Kind::Quote => blocks.push(PreviewBlock::Quote { text: text.trim().to_string() }),
            Kind::Image => blocks.push(PreviewBlock::Image { alt: text.trim().to_string() }),
            Kind::Code => blocks.push(PreviewBlock::Code { text: text.trim_end().to_string() }),
        }
    };
    for event in Parser::new(markdown)
    {
        match event
        {
            Event::Start(Tag::Heading { level, .. }) => current = Some((Kind::Heading(heading_level(level)), String::new())),
            Event::End(TagEnd::Heading(_)) => flush(&mut current, &mut blocks),
            Event::Start(Tag::Paragraph) =>
            {
                // 列表项内的段落沿用列表项，不再另起一块。
                current.get_or_insert((Kind::Paragraph, String::new()));
            }
            Event::End(TagEnd::Paragraph) => flush(&mut current, &mut blocks),
            Event::Start(Tag::List(start)) => ordered.push(start),
            Event::End(TagEnd::List(_)) =>
            {
                ordered.pop();
            }
            Event::Start(Tag::Item) =>
            {
                let marker = match ordered.last().copied().flatten()
                {
                    Some(number) =>
                    {
                        let next = number;
                        if let Some(last) = ordered.last_mut()
                        {
                            *last = Some(number + 1);
                        }
                        format!("{next}. ")
                    }
                    None => "- ".to_string(),
                };
                current = Some((Kind::ListItem(marker), String::new()));
            }
            Event::End(TagEnd::Item) => flush(&mut current, &mut blocks),
            Event::Start(Tag::BlockQuote(_)) => current = Some((Kind::Quote, String::new())),
            Event::End(TagEnd::BlockQuote(_)) => flush(&mut current, &mut blocks),
            Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(_) | CodeBlockKind::Indented)) => current = Some((Kind::Code, String::new())),
            Event::End(TagEnd::CodeBlock) => flush(&mut current, &mut blocks),
            Event::Start(Tag::Image { .. }) => current = Some((Kind::Image, String::new())),
            Event::End(TagEnd::Image) => flush(&mut current, &mut blocks),
            Event::Text(text) | Event::Code(text) =>
            {
                if let Some((_, buffer)) = current.as_mut()
                {
                    buffer.push_str(&text);
                }
            }
            Event::SoftBreak | Event::HardBreak =>
            {
                if let Some((_, buffer)) = current.as_mut()
                {
                    buffer.push('\n');
                }
            }
            Event::Rule =>
            {
                flush(&mut current, &mut blocks);
                blocks.push(PreviewBlock::Rule);
            }
            _ =>
            {}
        }
    }
    flush(&mut current, &mut blocks);
    blocks.into_iter().filter(|block| !matches!(block, PreviewBlock::Paragraph { text } if text.is_empty())).collect()
}

#[cfg(test)]
mod tests
{
    use super::*;

    /// 标题、段落、强调与软换行：强调摊平成纯文本，换行保留。
    #[test]
    fn flattens_headings_paragraphs_and_emphasis()
    {
        let blocks = blocks("# 标题一\n\n正文 **加粗** 与 *斜体*\n换行");
        assert_eq!(
            blocks,
            vec![PreviewBlock::Heading { level: 1, text: "标题一".into() }, PreviewBlock::Paragraph { text: "正文 加粗 与 斜体\n换行".into() }]
        );
    }

    /// 列表项带标记：无序 `- `，有序从声明起点递增。
    #[test]
    fn renders_list_markers()
    {
        let blocks = blocks("- 第一项\n- 第二项\n\n3. 第三项\n4. 第四项");
        assert_eq!(
            blocks,
            vec![
                PreviewBlock::ListItem { marker: "- ".into(), text: "第一项".into() },
                PreviewBlock::ListItem { marker: "- ".into(), text: "第二项".into() },
                PreviewBlock::ListItem { marker: "3. ".into(), text: "第三项".into() },
                PreviewBlock::ListItem { marker: "4. ".into(), text: "第四项".into() },
            ]
        );
    }

    /// 代码块保留行；图片给占位；引用与分隔线独立成块。
    #[test]
    fn renders_code_image_quote_and_rule()
    {
        let blocks = blocks("```\nlet a = 1;\nlet b = 2;\n```\n\n![说明](x.png)\n\n> 引用\n\n---");
        assert_eq!(
            blocks,
            vec![
                PreviewBlock::Code { text: "let a = 1;\nlet b = 2;".into() },
                PreviewBlock::Image { alt: "说明".into() },
                PreviewBlock::Quote { text: "引用".into() },
                PreviewBlock::Rule,
            ]
        );
    }

    /// 空文档与纯空行不产生块，也不产生空段落。
    #[test]
    fn empty_markdown_has_no_blocks()
    {
        assert!(blocks("").is_empty());
        assert!(blocks("\n\n").is_empty());
    }
}

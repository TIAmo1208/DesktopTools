use super::*;

/// 面包屑：根目录只有根节点，子目录逐级追加；盘符根显示 `C:`。
#[test]
fn breadcrumb_walks_from_root()
{
    let nodes = breadcrumb("C:\\资料", "C:\\资料\\项目\\设计稿");
    let labels: Vec<&str> = nodes.iter().map(|node| node.label.as_str()).collect();
    assert_eq!(labels, ["资料", "项目", "设计稿"]);
    assert_eq!(nodes[2].path, "C:\\资料\\项目\\设计稿");
    assert_eq!(breadcrumb("C:\\", "C:\\").first().map(|node| node.label.as_str()), Some("C:"));
}

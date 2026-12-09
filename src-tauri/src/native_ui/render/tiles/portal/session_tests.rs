use super::*;

/// 进、出门户行都让缓存重建；同一行移动不重复失效。
#[test]
fn hover_transition_advances_portal_cache_key()
{
    let mut sessions = PortalSessions::fixture("p", r"C:\资料", vec![], PortalState::Ready, None);
    let before = sessions.base_generation();
    assert!(sessions.hover("p", Some(0)));
    assert_eq!(sessions.view("p").unwrap().hover, Some(0));
    assert_eq!(sessions.base_generation(), before + 1);
    assert!(!sessions.hover("p", Some(0)));
    assert_eq!(sessions.base_generation(), before + 1);
    assert!(sessions.hover("p", None));
    assert_eq!(sessions.view("p").unwrap().hover, None);
    assert_eq!(sessions.base_generation(), before + 2);
}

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

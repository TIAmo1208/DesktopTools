//! 验证夹具拒绝歧义输入，并保留嵌入位图在实际绘制序列中的位置与尺寸。
use super::*;

fn args() -> Vec<OsString>
{
    ["--ui-fixture=collect-box", "--size=420x360", "--state=展开", "--theme=dark", "--dpi=1.25", "--out-json=夹具.json"].map(OsString::from).to_vec()
}

#[test]
fn fence_hover_is_a_real_fixture_with_visible_commands()
{
    let mut input = args();
    input[0] = "--ui-fixture=fence".into();
    input[1] = "--size=480x360".into();
    input[2] = "--state=悬停".into();
    let mut fixture = Fixture::parse(input).expect("围栏悬停态应有真实绘制来源");
    let list = fixture.draw().expect("悬停态应通过不变量与契约检查");
    let commands = commands_rect(list.commands());
    assert!(commands.is_some(), "悬停态应画命令组");
}

/// 在指令序列里找围栏命令组（76×24）并返回其矩形。
fn commands_rect(commands: &[crate::native_ui::render::draw::DrawCommand]) -> Option<crate::native_ui::render::draw::Rect>
{
    commands.iter().find_map(|command| match command {
        crate::native_ui::render::draw::DrawCommand::PushClip { rect } if rect.width == 76. && rect.height == 24. => Some(*rect),
        _ => None,
    })
}

#[test]
fn malformed_or_unsupported_inputs_never_become_a_default_fixture()
{
    for (index, bad, reason) in [(0, "--ui-fixture", "--名称=值"), (0, "--ui-fixture=unknown", "unknown"), (1, "--size=420x0", "--size"), (2, "--state=暂停", "暂停"), (3, "--theme=system", "--theme"), (4, "--dpi=NaN", "--dpi"), (5, "--out-json=", "--out-json"), (5, "--extra=1", "--extra"), (5, "--theme=light", "重复")]
    {
        let mut input = args();
        input[index] = bad.into();
        let error = Fixture::parse(input).err().expect("错误的夹具输入不能被接受");
        assert!(error.contains(reason), "{bad}: {error}");
    }
    let mut missing = args();
    missing.pop();
    assert!(Fixture::parse(missing).err().unwrap().contains("--out-json"));
}

#[test]
fn fixture_reports_real_four_dip_collect_thumb() {
    let mut f = Fixture::parse(args()).unwrap();
    f.height = 140;
    let error = f.draw().err().expect("实际可拖的 4 DIP 滑块必须被报告");
    assert!(error.contains("collect.scrollbar.thumb") && error.contains("collect.scrollbar.track.after") && error.contains("4×") && error.contains("24×24"), "{error}");
}

#[test]
fn portal_hits_exclude_disabled_buttons_and_decorative_scrollbar_but_keep_partial_members() {
    let _com = ComApartment::enter().unwrap();
    let (_, hits) = draw_fixture_screen("portal", "有内容", 420, 140, &fixture_preferences("dark"), host_geometry(1.)).unwrap();
    assert!(hits.iter().any(|h| h.key == "portal.root"));
    assert!(!hits.iter().any(|h| h.key == "portal.back" || h.key.contains("scrollbar") || h.key == "frame"));
    assert!(hits.iter().any(|h| h.key.starts_with("portal.item[") && h.rect.height >= 24. && h.visible.height < 24.));
    let (_, silent) = draw_fixture_screen("music", "无会话", 480, 360, &fixture_preferences("dark"), host_geometry(1.)).unwrap();
    assert!(!silent.iter().any(|h| h.key.starts_with("music.")));
}

#[test]
fn expanded_collect_fixture_preserves_real_image_command_without_pixel_data()
{
    let mut fixture = Fixture::parse(args()).unwrap();
    let frame = serde_json::to_value(fixture.draw().unwrap()).unwrap();
    let commands = frame["commands"].as_array().unwrap();
    assert_eq!(frame.as_object().unwrap().len(), 1);
    // 标题工具列也画 16 DIP 图标；这里只认列表里的真实缩略图（96×64 源图）。
    let image = commands.iter().find(|op| op["op"] == "image" && op["image"]["width"] == 96).expect("真实展开场景应有图片条目");
    assert_eq!(image["image"], serde_json::json!({"width": 96, "height": 64}));
    assert!(image["rect"]["width"].as_f64().unwrap() > 0.0);
    fixture.state = "空".into();
    let empty = serde_json::to_value(fixture.draw().unwrap()).unwrap();
    assert!(!empty["commands"].as_array().unwrap().iter().any(|op| op["op"] == "image" && op["image"]["width"] == 96));
}

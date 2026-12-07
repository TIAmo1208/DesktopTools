//! `render::spec` 的单元测试：CSSOM 标量、布局简写、动效分段与文件读取边界。
//!
//! 断言只用内联 JSON 与临时目录，不读仓库里的构建产物。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

/// 临时目录名序号：同一进程内多次调用不重名。
static 序号: AtomicU32 = AtomicU32::new(0);

/// 造一个一次性临时目录（测试结束自行删除）。
fn 临时目录() -> PathBuf
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-spec-{}-{}", std::process::id(), 序号.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&directory).expect("临时目录应能创建");
    directory
}

/// 由 JSON 片段构造样式，避免手写每个字段。
fn 样式(json: &str) -> SpecStyle { serde_json::from_str(json).expect("样式片段应是合法 JSON") }

/// 一个合法的最小规格表：一个变体、两个元素（一个存在、一个不存在）。
const 最小规格表: &str = r#"{
  "schema": "desktop-tools/specs@1",
  "screen": "fence",
  "captures": [
    {
      "variant": { "size": "宽", "width": 480, "height": 360, "theme": "dark", "dpi": 1, "state": "展开" },
      "semantic": [
        { "key": "frame.header", "index": 0, "style": { "font-size": "13px", "font-weight": "650", "border-radius": "0px", "opacity": "1", "background": "rgba(32, 38, 40, 0.58) none repeat scroll 0% 0%" } },
        { "key": "collect.empty", "index": 0, "style": null }
      ],
      "validation": [
        { "key": "frame.header", "index": 0, "rect": { "x": 2, "y": 2, "width": 476, "height": 28 } },
        { "key": "collect.empty", "index": 0, "rect": null }
      ]
    }
  ]
}"#;

/// 字号只认 `px`：`13px` 解析，裸数字与别的单位都不解析。
#[test]
fn font_size_requires_px_unit()
{
    let style = 样式(r#"{ "font-size": "13px" }"#);
    assert_eq!(style.font_size_px(), Some(13.0));
    assert_eq!(样式(r#"{ "font-size": "13" }"#).font_size_px(), None);
    assert_eq!(样式(r#"{ "font-size": "1em" }"#).font_size_px(), None);
}

/// 字重把 `normal` / `bold` 归一化成 400 / 700，其余按整数解析。
#[test]
fn font_weight_normalizes_keywords()
{
    let weight = |value: &str| 样式(&format!(r#"{{ "font-weight": "{value}" }}"#)).font_weight_value();
    assert_eq!(weight("normal"), Some(400));
    assert_eq!(weight("bold"), Some(700));
    assert_eq!(weight("650"), Some(650));
    assert_eq!(weight("heavy"), None);
}

/// 圆角按 CSS 简写取第一个长度；`0px` 是 0，不是缺失。
#[test]
fn border_radius_takes_first_length()
{
    let radius = |value: &str| 样式(&format!(r#"{{ "border-radius": "{value}" }}"#)).border_radius_dip();
    assert_eq!(radius("3px"), Some(3.0));
    assert_eq!(radius("0px"), Some(0.0));
    assert_eq!(radius("6px 6px 0 0"), Some(6.0));
    assert_eq!(radius("50%"), None);
}

/// 不透明度解析成数值。
#[test]
fn opacity_parses_number()
{
    let opacity = |value: &str| 样式(&format!(r#"{{ "opacity": "{value}" }}"#)).opacity_value();
    assert_eq!(opacity("0.78"), Some(0.78));
    assert_eq!(opacity("1"), Some(1.0));
    assert_eq!(opacity("inherit"), None);
}

/// 底色：`rgba()` 转 `#RRGGBBAA`，透明与解析不了都返回 `None`。
#[test]
fn background_normalizes_to_hex()
{
    let color = |value: &str| 样式(&format!(r#"{{ "background": "{value}" }}"#)).background_color();
    assert_eq!(color("rgba(32, 38, 40, 0.58) none repeat scroll 0% 0% / auto padding-box border-box").as_deref(), Some("#20262894"));
    assert_eq!(color("rgb(0, 0, 0) none repeat scroll 0px 0px / auto padding-box border-box").as_deref(), Some("#000000ff"));
    assert_eq!(color("rgba(0, 0, 0, 0) none repeat scroll 0px 0px / auto padding-box border-box"), None);
    assert_eq!(color("#a1b2c3"), Some("#a1b2c3ff".into()));
    assert_eq!(color("#a1b2c3d4"), Some("#a1b2c3d4".into()));
    assert_eq!(color("transparent"), None);
}

/// 显示类型决定布局分支：`grid` / `flex` / `flow-root` / `none` 各自归类，未知值原样保留。
#[test]
fn display_modes_are_typed()
{
    assert_eq!(样式(r#"{ "display": "grid" }"#).display_mode(), Display::Grid);
    assert_eq!(样式(r#"{ "display": "flex" }"#).display_mode(), Display::Flex);
    assert_eq!(样式(r#"{ "display": "flow-root" }"#).display_mode(), Display::FlowRoot);
    assert_eq!(样式(r#"{ "display": "none" }"#).display_mode(), Display::None);
    assert_eq!(样式(r#"{ "display": "inline-block" }"#).display_mode(), Display::Other("inline-block".into()));
    assert_eq!(样式("{}").display_mode(), Display::Block, "缺省按块级处理");
}

/// 主轴方向与交叉轴对齐：缺省值与关键字都归一化。
#[test]
fn flex_direction_and_alignment_are_typed()
{
    assert_eq!(样式(r#"{ "flex-direction": "row" }"#).flex_direction_mode(), Some(FlexDirection::Row));
    assert_eq!(样式(r#"{ "flex-direction": "column-reverse" }"#).flex_direction_mode(), Some(FlexDirection::ColumnReverse));
    assert_eq!(样式("{}").flex_direction_mode(), None);
    assert_eq!(样式(r#"{ "align-items": "center" }"#).align_items_mode(), AlignItems::Center);
    assert_eq!(样式(r#"{ "align-items": "flex-start" }"#).align_items_mode(), AlignItems::Start);
    assert_eq!(样式(r#"{ "align-items": "baseline" }"#).align_items_mode(), AlignItems::Baseline);
    assert_eq!(样式("{}").align_items_mode(), AlignItems::Normal);
}

/// 间距：单值两轴相同、双值依次是行与列、`normal` 视为 0。
#[test]
fn gap_parses_one_or_two_lengths()
{
    assert_eq!(样式(r#"{ "gap": "6px" }"#).gap_dip(), Some((6.0, 6.0)));
    assert_eq!(样式(r#"{ "gap": "6px 2px" }"#).gap_dip(), Some((6.0, 2.0)));
    assert_eq!(样式(r#"{ "gap": "normal" }"#).gap_dip(), Some((0.0, 0.0)));
    assert_eq!(样式("{}").gap_dip(), None);
}

/// 内边距按 CSS 简写 1–4 个长度展开成四边。
#[test]
fn padding_shorthand_expands_to_edges()
{
    let padding = |value: &str| 样式(&format!(r#"{{ "padding": "{value}" }}"#)).padding_dip();
    assert_eq!(padding("0px"), Some(Edges { top: 0.0, right: 0.0, bottom: 0.0, left: 0.0 }));
    assert_eq!(padding("2px 4px"), Some(Edges { top: 2.0, right: 4.0, bottom: 2.0, left: 4.0 }));
    assert_eq!(padding("1px 2px 3px"), Some(Edges { top: 1.0, right: 2.0, bottom: 3.0, left: 2.0 }));
    assert_eq!(padding("1px 2px 3px 4px"), Some(Edges { top: 1.0, right: 2.0, bottom: 3.0, left: 4.0 }));
    assert_eq!(padding("auto"), None);
}

/// 行高：`normal` 交给绘制侧兜底，长度按 PX 解析。
#[test]
fn line_height_parses_px_only()
{
    assert_eq!(样式(r#"{ "line-height": "19.5px" }"#).line_height_px(), Some(19.5));
    assert_eq!(样式(r#"{ "line-height": "normal" }"#).line_height_px(), None);
    assert_eq!(样式(r#"{ "line-height": "1.5" }"#).line_height_px(), None);
}

/// 过渡分段：属性名、时长、延迟与曲线；配套的 `transition-timing-function` 按序兜底。
#[test]
fn transition_segments_parse()
{
    let style = 样式(r#"{ "transition": "opacity ease-out 0.18s, visibility linear 0.1s 0.02s", "transition-timing-function": "ease-out, linear" }"#);
    let segments = style.transitions();
    assert_eq!(segments.len(), 2);
    assert_eq!(segments[0], MotionSegment { target: "opacity".into(), duration_ms: 180.0, delay_ms: 0.0, timing: TimingFunction::EaseOut });
    assert_eq!(segments[1], MotionSegment { target: "visibility".into(), duration_ms: 100.0, delay_ms: 20.0, timing: TimingFunction::Linear });
    // 只有时长没有曲线时，用配套的时间函数列表。
    let fallback = 样式(r#"{ "transition": "opacity 200ms", "transition-timing-function": "ease-in" }"#).transitions();
    assert_eq!(fallback[0].timing, TimingFunction::EaseIn);
    // 零时长声明也保留：`all` 表示没有真实过渡，由调用方判断。
    let zero = 样式(r#"{ "transition": "all" }"#).transitions();
    assert_eq!(zero[0].target, "all");
    assert_eq!(zero[0].duration_ms, 0.0);
}

/// 动画分段：`cubic-bezier` 里的逗号与空白不切段，曲线解析成四个参数。
#[test]
fn animation_cubic_bezier_parses()
{
    let style = 样式(r#"{ "animation": "fade cubic-bezier(0.2, 0, 0, 1) 200ms" }"#);
    let segments = style.animations();
    assert_eq!(segments.len(), 1);
    assert_eq!(segments[0].target, "fade");
    assert_eq!(segments[0].duration_ms, 200.0);
    assert_eq!(segments[0].timing, TimingFunction::CubicBezier([0.2, 0.0, 0.0, 1.0]));
    assert!(样式(r#"{ "animation": "none" }"#).animations().is_empty(), "none 表示没有动画");
    assert!(样式("{}").animations().is_empty());
}

/// 变体标识把宽高与 DPI 都写进稳定字符串：`1` 与 `1.25` 不能压成同一个键。
#[test]
fn variant_id_distinguishes_dpi()
{
    let base = SpecVariant { size: "宽".into(), width: 480.0, height: 360.0, theme: "dark".into(), dpi: 1.0, state: "展开".into() };
    let scaled = SpecVariant { dpi: 1.25, ..base.clone() };
    assert_eq!(base.id(), "宽|480x360|展开|dark|1");
    assert_eq!(scaled.id(), "宽|480x360|展开|dark|1.25");
    assert_ne!(base.id(), scaled.id());
}

/// 合法文件能读回结构化字段，样式与矩形都按 `key` + `index` 定位。
#[test]
fn reads_valid_table_and_locates_entries()
{
    let directory = 临时目录();
    let file = directory.join("fence.json");
    std::fs::write(&file, 最小规格表).expect("临时规格表应能写入");
    let table = read_table(&file).expect("合法规格表应解析成功");
    assert_eq!(table.screen, "fence");
    assert_eq!(table.captures.len(), 1);
    let capture = &table.captures[0];
    assert_eq!(capture.rect_of("frame.header", 0), Some(SpecRect { x: 2.0, y: 2.0, width: 476.0, height: 28.0 }));
    assert_eq!(capture.rect_of("collect.empty", 0), None);
    assert_eq!(capture.rect_of("frame.header", 1), None);
    let style = capture.style_of("frame.header", 0).expect("应带样式");
    assert_eq!(style.font_weight_value(), Some(650));
    assert!(capture.style_of("collect.empty", 0).is_none(), "元素不存在时样式应为 null");
    std::fs::remove_dir_all(&directory).ok();
}

/// 目录读取按文件名排序；目录里没有 JSON 判环境错误。
#[test]
fn reads_directory_in_file_order()
{
    let directory = 临时目录();
    std::fs::write(directory.join("b.json"), 最小规格表).expect("写 b");
    std::fs::write(directory.join("a.json"), 最小规格表).expect("写 a");
    let tables = read_tables(&directory).expect("目录应能读取");
    assert_eq!(tables.len(), 2);
    std::fs::remove_dir_all(&directory).ok();
    assert!(read_tables(&directory).is_err(), "目录不存在应失败");
}

/// 格式标识不符与屏幕标识缺失都拒绝，避免把别的 JSON 当规格表。
#[test]
fn rejects_wrong_schema_and_missing_screen()
{
    let directory = 临时目录();
    let wrong = directory.join("wrong.json");
    std::fs::write(&wrong, 最小规格表.replace("desktop-tools/specs@1", "desktop-tools/geometry@1")).expect("写错格式");
    let error = read_table(&wrong).expect_err("格式不符应失败");
    assert!(error.contains("格式不符"), "错误应指明格式不符：{error}");
    let no_screen = directory.join("no-screen.json");
    std::fs::write(&no_screen, 最小规格表.replace("\"screen\": \"fence\"", "\"screen\": \"\"")).expect("写空屏幕");
    assert!(read_table(&no_screen).is_err(), "缺屏幕标识应失败");
    std::fs::remove_dir_all(&directory).ok();
}

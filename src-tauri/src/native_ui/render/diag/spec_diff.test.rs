//! `render::spec_diff` 的单元测试：容差边界、差异分类、变体配对与报告统计。
//!
//! 断言用内联 JSON 构造两侧样本，文件来源的用例写到临时目录，不读仓库里的构建产物。

use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::json;

use super::*;

/// 临时目录名序号：同一进程内多次调用不重名。
static 序号: AtomicU32 = AtomicU32::new(0);

/// 造一个一次性临时目录（测试结束自行删除）。
fn 临时目录() -> PathBuf
{
    let directory = std::env::temp_dir().join(format!("desktop-tools-spec-diff-{}-{}", std::process::id(), 序号.fetch_add(1, Ordering::Relaxed)));
    std::fs::create_dir_all(&directory).expect("临时目录应能创建");
    directory
}

/// 共享清单里声明的容差（唯一口径）。
fn 容差() -> Tolerance
{
    let contract: Value = serde_json::from_str(CONTRACT).expect("共享清单应是合法 JSON");
    tolerance_from_contract(&contract).expect("共享清单应有容差")
}

/// 只用来提供屏幕标识的对账上下文。
fn 屏幕表(screen: &str) -> SpecTable { SpecTable { schema: spec::SCHEMA.to_string(), screen: screen.to_string(), captures: Vec::new() } }

/// 构造一个规格 capture：样式与矩形按 `key` 一一对应。
fn 规格(state: &str, semantic: Value, validation: Value) -> SpecCapture
{
    serde_json::from_value(json!({
        "variant": { "size": "宽", "width": 480.0, "height": 360.0, "theme": "dark", "dpi": 1.0, "state": state },
        "semantic": semantic,
        "validation": validation
    }))
    .expect("规格 capture 应可构造")
}

/// 构造一个几何 capture。
fn 几何(elements: Value) -> GeometryCaptureView
{
    serde_json::from_value(json!({
        "screen": "fence",
        "variant": { "size": "宽", "width": 480.0, "height": 360.0, "theme": "dark", "dpi": 1.0, "state": "展开" },
        "elements": elements
    }))
    .expect("几何 capture 应可构造")
}

/// 一条完整的元素：样式与矩形都齐全。
fn 元素(key: &str, rect: Value, style: Value) -> (Value, Value) { (json!({ "key": key, "index": 0, "style": style }), json!({ "key": key, "index": 0, "rect": rect })) }

/// 跑一次单变体对账，返回比对的项数、差异与被排除的元素。
fn 对账(capture: &SpecCapture, geometry: Option<&GeometryCaptureView>) -> (usize, Vec<Finding>, Vec<ExcludedEntry>)
{
    let mut findings = Vec::new();
    let mut excluded = Vec::new();
    let checks = diff_capture(&屏幕表("fence"), capture, geometry, &容差(), &mut findings, &mut excluded);
    (checks, findings, excluded)
}

/// 容差直接取自共享清单：位置 / 尺寸 / 圆角各 1 DIP，字号 / 字重 / 颜色精确。
#[test]
fn tolerance_comes_from_shared_contract()
{
    let tolerance = 容差();
    assert_eq!(tolerance.position_dip, 1.0);
    assert_eq!(tolerance.size_dip, 1.0);
    assert_eq!(tolerance.radius_dip, 1.0);
    assert_eq!(tolerance.font_size_px, 0.0);
    assert_eq!(tolerance.font_weight, 0.0);
    assert_eq!(tolerance.color, 0.0);
}

/// 完全一致时没有差异；比对项数按元素条目计数。
#[test]
fn identical_element_is_clean()
{
    let (style, rect) = 元素("frame.header", json!({ "x": 2, "y": 2, "width": 476, "height": 28 }), json!({ "font-size": "13px", "font-weight": "650", "border-radius": "0px", "opacity": "1", "background": "rgba(32, 38, 40, 0.58) none repeat" }));
    let capture = 规格("展开", json!([style]), json!([rect]));
    let geometry = 几何(json!([{ "key": "frame.header", "index": 0, "present": true, "rect": { "x": 2, "y": 2, "width": 476, "height": 28 }, "fontSize": 13, "fontWeight": 650, "borderRadius": 0, "opacity": 1, "backgroundColor": "#20262894" }]));
    let (checks, findings, _) = 对账(&capture, Some(&geometry));
    assert_eq!(checks, 1);
    assert!(findings.is_empty(), "不应有差异：{findings:?}");
}

/// 位置与尺寸各自超差才报，且一条差异只描述一项。
#[test]
fn rect_beyond_tolerance_reports_one_finding_per_axis()
{
    let (style, rect) = 元素("frame.header", json!({ "x": 2, "y": 2, "width": 476, "height": 28 }), json!({ "font-size": "13px" }));
    let capture = 规格("展开", json!([style]), json!([rect]));
    let geometry = 几何(json!([{ "key": "frame.header", "index": 0, "present": true, "rect": { "x": 4, "y": 2, "width": 474, "height": 28 }, "fontSize": 13 }]));
    let (_, findings, _) = 对账(&capture, Some(&geometry));
    let kinds: Vec<&str> = findings.iter().map(|finding| finding.kind.as_str()).collect();
    assert_eq!(kinds, vec!["rectX", "rectWidth"], "只报超差的两项");
    assert_eq!(findings[0].expected, json!(2.0));
    assert_eq!(findings[0].actual, json!(4.0));
}

/// ±1 DIP 是容差内，不算差异。
#[test]
fn one_dip_offset_is_within_tolerance()
{
    let (style, rect) = 元素("frame.header", json!({ "x": 2, "y": 2, "width": 476, "height": 28 }), Value::Null);
    let capture = 规格("展开", json!([style]), json!([rect]));
    let geometry = 几何(json!([{ "key": "frame.header", "index": 0, "present": true, "rect": { "x": 3, "y": 3, "width": 475, "height": 27 } }]));
    let (_, findings, _) = 对账(&capture, Some(&geometry));
    assert!(findings.is_empty(), "±1 DIP 不应报差异：{findings:?}");
}

/// 旧 UI 有、原生没画：报「未绘制」，期望里带旧 UI 矩形。
#[test]
fn missing_element_is_reported_once()
{
    let (style, rect) = 元素("frame.header.commands", json!({ "x": 398, "y": 4, "width": 76, "height": 24 }), json!({ "opacity": "1" }));
    let capture = 规格("展开", json!([style]), json!([rect]));
    let geometry = 几何(json!([{ "key": "frame.header.commands", "index": 0, "present": false, "rect": null }]));
    let (_, findings, _) = 对账(&capture, Some(&geometry));
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].kind, "elementMissing");
    assert_eq!(findings[0].expected, json!([398.0, 4.0, 76.0, 24.0]));
    assert_eq!(findings[0].actual, Value::Null);
}

/// 旧 UI 没有、原生画了：报「多余元素」。
#[test]
fn unexpected_element_is_reported()
{
    let (style, rect) = 元素("frame.header.commands", Value::Null, Value::Null);
    let capture = 规格("折叠", json!([style]), json!([rect]));
    let geometry = 几何(json!([{ "key": "frame.header.commands", "index": 0, "present": true, "rect": { "x": 1, "y": 2, "width": 3, "height": 4 } }]));
    let (_, findings, _) = 对账(&capture, Some(&geometry));
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].kind, "elementUnexpected");
    assert_eq!(findings[0].expected, Value::Null);
}

/// 两侧都不存在：一致，不报。
#[test]
fn absent_on_both_sides_is_clean()
{
    let (style, rect) = 元素("collect.empty", Value::Null, Value::Null);
    let capture = 规格("折叠", json!([style]), json!([rect]));
    let geometry = 几何(json!([{ "key": "collect.empty", "index": 0, "present": false, "rect": null }]));
    let (checks, findings, _) = 对账(&capture, Some(&geometry));
    assert_eq!(checks, 1);
    assert!(findings.is_empty(), "两侧都不存在不应报差异：{findings:?}");
}

/// 样式标量逐项精确比较：字号、字重、圆角、不透明度、底色各报一条。
#[test]
fn style_scalars_are_compared()
{
    let (style, rect) = 元素("frame.header", json!({ "x": 0, "y": 0, "width": 10, "height": 10 }), json!({ "font-size": "14px", "font-weight": "400", "border-radius": "5px", "opacity": "0.5", "background": "rgba(32, 38, 40, 0.58) none repeat" }));
    let capture = 规格("展开", json!([style]), json!([rect]));
    let geometry = 几何(json!([{ "key": "frame.header", "index": 0, "present": true, "rect": { "x": 0, "y": 0, "width": 10, "height": 10 }, "fontSize": 13, "fontWeight": 650, "borderRadius": 3, "opacity": 0.78, "backgroundColor": "#000000ff" }]));
    let (_, findings, _) = 对账(&capture, Some(&geometry));
    let kinds: Vec<&str> = findings.iter().map(|finding| finding.kind.as_str()).collect();
    assert_eq!(kinds, vec!["fontSize", "fontWeight", "borderRadius", "opacity", "background"]);
    assert_eq!(findings[4].expected, json!("#20262894"));
    assert_eq!(findings[4].actual, json!("#000000ff"));
}

/// 圆角 ±1 DIP 在容差内。
#[test]
fn radius_within_one_dip_is_clean()
{
    let (style, rect) = 元素("frame.header", json!({ "x": 0, "y": 0, "width": 10, "height": 10 }), json!({ "border-radius": "3.5px" }));
    let capture = 规格("展开", json!([style]), json!([rect]));
    let geometry = 几何(json!([{ "key": "frame.header", "index": 0, "present": true, "rect": { "x": 0, "y": 0, "width": 10, "height": 10 }, "borderRadius": 3 }]));
    let (_, findings, _) = 对账(&capture, Some(&geometry));
    assert!(findings.is_empty(), "0.5 DIP 圆角差应在容差内：{findings:?}");
}

/// 几何导出里没有该变体：报「变体缺失」，且不计比对的元素项。
#[test]
fn missing_variant_is_reported()
{
    let (style, rect) = 元素("frame.header", json!({ "x": 0, "y": 0, "width": 10, "height": 10 }), Value::Null);
    let capture = 规格("展开", json!([style]), json!([rect]));
    let (checks, findings, _) = 对账(&capture, None);
    assert_eq!(checks, 0);
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].kind, "variantMissing");
}

/// 旧 UI 不可见（`opacity: 0`）的元素没有可见目标：排除，不算差异。
#[test]
fn invisible_element_is_excluded()
{
    let (style, rect) = 元素("frame.header.commands", json!({ "x": 398, "y": 4, "width": 76, "height": 24 }), json!({ "opacity": "0" }));
    let capture = 规格("展开", json!([style]), json!([rect]));
    let geometry = 几何(json!([{ "key": "frame.header.commands", "index": 0, "present": false, "rect": null }]));
    let (checks, findings, excluded) = 对账(&capture, Some(&geometry));
    assert_eq!(checks, 0, "不可见元素不计比对项");
    assert!(findings.is_empty(), "不可见元素不应报差异：{findings:?}");
    assert_eq!(excluded.len(), 1);
    assert!(excluded[0].reason.contains("不可见"), "理由应说明不可见：{}", excluded[0].reason);
}

/// 被格子外框裁掉的元素（折叠态内容仍有布局盒）不参与几何对账。
#[test]
fn element_clipped_by_tile_is_excluded()
{
    let (style, rect) = 元素("collect.item", json!({ "x": 13, "y": 374, "width": 394, "height": 92 }), json!({ "opacity": "1" }));
    let capture = 规格("折叠", json!([style]), json!([rect]));
    let geometry = 几何(json!([{ "key": "collect.item", "index": 0, "present": false, "rect": null }]));
    let (checks, findings, excluded) = 对账(&capture, Some(&geometry));
    assert_eq!(checks, 0);
    assert!(findings.is_empty(), "被裁掉的元素不应报「未绘制」：{findings:?}");
    assert_eq!(excluded.len(), 1);
    assert!(excluded[0].reason.contains("超出格子外框"), "理由应说明被裁掉：{}", excluded[0].reason);
}

/// 端到端：从临时目录读规格表与几何导出，报告统计、类别聚合与退出码都按差异数给出。
#[test]
fn report_counts_and_exit_code_follow_findings()
{
    let directory = 临时目录();
    let specs = directory.join("specs");
    std::fs::create_dir_all(&specs).expect("规格目录应能创建");
    let spec = json!({
        "schema": spec::SCHEMA,
        "screen": "fence",
        "captures": [{
            "variant": { "size": "宽", "width": 480.0, "height": 360.0, "theme": "dark", "dpi": 1.0, "state": "展开" },
            "semantic": [{ "key": "frame.header", "index": 0, "style": { "font-size": "13px" } }],
            "validation": [{ "key": "frame.header", "index": 0, "rect": { "x": 2, "y": 2, "width": 476, "height": 28 } }]
        }]
    });
    std::fs::write(specs.join("fence.json"), spec.to_string()).expect("写规格表");
    let geometry_file = directory.join("native.json");
    let geometry = json!({
        "schema": "desktop-tools/geometry@1",
        "source": "native",
        "captures": [{
            "screen": "fence",
            "variant": { "size": "宽", "width": 480.0, "height": 360.0, "theme": "dark", "dpi": 1.0, "state": "展开" },
            "tile": { "width": 480.0, "height": 360.0 },
            "elements": [{ "key": "frame.header", "index": 0, "present": true, "rect": { "x": 4, "y": 2, "width": 474, "height": 28 }, "fontSize": 13 }]
        }]
    });
    std::fs::write(&geometry_file, geometry.to_string()).expect("写几何导出");
    let out = directory.join("out").join("规格差异.json");
    let options = SpecDiffOptions { specs: Some(specs), geometry: Some(geometry_file), screens: vec![], out: Some(out.clone()), limit: 10 };
    let report = build_report(&options).expect("对账应成功");
    assert_eq!(report.summary.units, 1);
    assert_eq!(report.summary.captures, 1);
    assert_eq!(report.summary.checks, 1);
    assert_eq!(report.summary.findings, 2, "左边界与宽各超差一条");
    assert_eq!(report.summary.excluded, 0, "样本里没有被排除的元素");
    assert_eq!(report.summary.by_kind.get("rectX"), Some(&1));
    assert_eq!(report.summary.by_kind.get("rectWidth"), Some(&1));
    assert_eq!(report.units[0].name, "围栏", "屏幕中文名取自共享清单");
    // 有差异时退出码为 1，且报告落盘。
    let code = run_spec_diff(vec![format!("--specs={}", report.specs), format!("--geometry={}", report.geometry), format!("--out={}", out.display())]).expect("对账应成功");
    assert_eq!(code, 1);
    let written = std::fs::read_to_string(&out).expect("报告应落盘");
    assert!(written.contains("desktop-tools/spec-diff@1"), "报告应带格式标识");
    std::fs::remove_dir_all(&directory).ok();
}

/// 请求了规格表里没有的屏：判环境错误，不静默跳过。
#[test]
fn unknown_screen_is_an_error()
{
    let directory = 临时目录();
    let spec = json!({ "schema": spec::SCHEMA, "screen": "fence", "captures": [] });
    std::fs::write(directory.join("fence.json"), spec.to_string()).expect("写规格表");
    let options = SpecDiffOptions { specs: Some(directory.clone()), geometry: Some(directory.join("native.json")), screens: vec!["weather".into()], out: None, limit: 10 };
    let error = build_report(&options).expect_err("未知屏应判错");
    assert!(error.contains("规格表里没有该屏"), "错误应指明缺屏：{error}");
    std::fs::remove_dir_all(&directory).ok();
}

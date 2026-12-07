//! 用局部 SSIM 比较同尺寸的 UI 截图；不缩放、不对齐、不更新基线。

use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use image::{ImageFormat, Rgb, RgbImage, Rgba, RgbaImage};
use serde::Serialize;
use serde_json::{Value, json};

const WINDOW: u32 = 8;
const NOISE: u8 = 2; // 允许各通道最多两个量化级的整块栅格噪声。

/// 每种基线内容单独设门槛，避免背景面积或其他通道稀释局部回归。
#[derive(Serialize)]
struct Region {
    name: &'static str,
    min_ssim: f64,
    max_delta: u8,
    windows: u64,
    failed_windows: u64,
    worst_ssim: f64,
    peak_delta: u8,
}

impl Region {
    fn new(name: &'static str, min_ssim: f64, max_delta: u8) -> Self {
        Self { name, min_ssim, max_delta, windows: 0, failed_windows: 0, worst_ssim: 1.0, peak_delta: 0 }
    }
}

/// 预乘色与覆盖率一起比较：透明黑边仍可见，完全透明的隐藏 RGB 则无关。
fn visible(Rgba([r, g, b, a]): Rgba<u8>) -> [u8; 4] {
    let premultiply = |c: u8| ((u16::from(c) * u16::from(a) + 127) / 255) as u8;
    [premultiply(r), premultiply(g), premultiply(b), a]
}

/// 单通道局部矩；每个窗口至多 64 像素，平方和与交叉积均可用 u32。
#[derive(Default, Clone, Copy)]
struct Moments {
    x: u32,
    y: u32,
    xx: u32,
    yy: u32,
    xy: u32,
}

impl Moments {
    fn add(&mut self, x: u8, y: u8) {
        let (x, y) = (u32::from(x), u32::from(y));
        self.x += x;
        self.y += y;
        self.xx += x * x;
        self.yy += y * y;
        self.xy += x * y;
    }

    fn ssim(self, count: f64) -> f64 {
        // 8 位动态范围，均匀权重总体矩；裁剪的边角窗口按实际像素数计算。
        let (mx, my) = (f64::from(self.x) / count, f64::from(self.y) / count);
        let variance_sum = f64::from(self.xx + self.yy) / count - mx * mx - my * my;
        let covariance = f64::from(self.xy) / count - mx * my;
        const C1: f64 = 6.5025; // (0.01 * 255)^2
        const C2: f64 = 58.5225; // (0.03 * 255)^2
        ((2.0 * mx * my + C1) * (2.0 * covariance + C2) / ((mx * mx + my * my + C1) * (variance_sum + C2))).clamp(-1.0, 1.0)
    }
}

/// 返回状态、可读数值报告和可选的逐像素热区图。红为失败窗口内的差异，黄为容差内差异。
fn compare(base: &RgbaImage, actual: &RgbaImage) -> (bool, Value, Option<RgbImage>) {
    let dims = base.dimensions();
    let mut report = json!({"baseline_size": dims, "actual_size": actual.dimensions()});
    if dims != actual.dimensions() {
        report["status"] = json!("dimension_mismatch");
        return (false, report, None);
    }

    // 平面应稳定；高对比文字/纹理允许少量抗锯齿差别；透明区优先保护轮廓覆盖率。
    let mut regions = [Region::new("flat", 0.990, 8), Region::new("detail", 0.950, 32), Region::new("alpha", 0.975, 16)];
    let mut heat = RgbImage::new(dims.0, dims.1);
    let mut failed_windows = 0_u64;
    for top in (0..dims.1).step_by(WINDOW as usize) {
        for left in (0..dims.0).step_by(WINDOW as usize) {
            let right = dims.0.min(left.saturating_add(WINDOW));
            let bottom = dims.1.min(top.saturating_add(WINDOW));
            let mut moments = [Moments::default(); 4];
            let (mut low, mut high) = ([255_u8; 4], [0_u8; 4]);
            let mut peak = 0;
            for y in top..bottom {
                for x in left..right {
                    let a = visible(*base.get_pixel(x, y));
                    let b = visible(*actual.get_pixel(x, y));
                    let mut delta = 0;
                    for c in 0..4 {
                        low[c] = low[c].min(a[c]);
                        high[c] = high[c].max(a[c]);
                        moments[c].add(a[c], b[c]);
                        delta = delta.max(a[c].abs_diff(b[c]));
                    }
                    peak = peak.max(delta);
                    let intensity = delta.saturating_mul(8);
                    heat.put_pixel(x, y, Rgb([intensity, intensity, 0]));
                }
            }
            // 只从基线决定分区，避免实测缺陷自行放宽阈值。
            let region = if low[3] < 255 { 2 } else if (0..3).any(|c| high[c] - low[c] > 16) { 1 } else { 0 };
            let policy = &mut regions[region];
            let count = f64::from((right - left) * (bottom - top));
            let ssim = moments.into_iter().map(|m| m.ssim(count)).fold(1.0, f64::min);
            policy.windows += 1;
            policy.worst_ssim = policy.worst_ssim.min(ssim);
            policy.peak_delta = policy.peak_delta.max(peak);
            if peak > NOISE && (ssim < policy.min_ssim || peak > policy.max_delta) {
                failed_windows += 1;
                policy.failed_windows += 1;
                for y in top..bottom {
                    for x in left..right {
                        heat.get_pixel_mut(x, y)[1] = 0;
                    }
                }
            }
        }
    }
    let pass = failed_windows == 0;
    report["status"] = json!(if pass { "pass" } else { "regression" });
    report["window_size"] = json!(WINDOW);
    report["noise_floor"] = json!(NOISE);
    report["failed_windows"] = json!(failed_windows);
    report["regions"] = json!(regions);
    (pass, report, Some(heat))
}

fn decode(path: &Path) -> Result<RgbaImage, String> {
    let file = File::open(path).map_err(|e| format!("读取 {}: {e}", path.display()))?;
    image::ImageReader::with_format(BufReader::new(file), ImageFormat::Png).decode().map(|img| img.into_rgba8()).map_err(|e| format!("解码 PNG {}: {e}", path.display()))
}

/// 两个输出都独占新文件，不能因参数顺序出错而覆盖基线或其他证据。
fn output(path: &Path) -> Result<BufWriter<File>, String> {
    File::create_new(path).map(BufWriter::new).map_err(|e| format!("新建 {}: {e}", path.display()))
}

fn run(paths: &[PathBuf]) -> Result<bool, String> {
    let [baseline, actual, heatmap, report] = paths else { return Err("用法: ui-golden-diff <baseline.png> <actual.png> <heatmap.png> <report.json>".into()) };
    if heatmap == report {
        return Err("热区图和数值报告需要不同路径".into());
    }
    let (pass, metrics, heat) = compare(&decode(baseline)?, &decode(actual)?);
    if let Some(heat) = heat {
        let mut out = output(heatmap)?;
        heat.write_to(&mut out, ImageFormat::Png).map_err(|e| format!("编码热区图 {}: {e}", heatmap.display()))?;
        out.flush().map_err(|e| format!("写入热区图 {}: {e}", heatmap.display()))?;
    } else {
        eprintln!("尺寸不等: 基线 {}，实测 {}", metrics["baseline_size"], metrics["actual_size"]);
    }
    let mut out = output(report)?;
    serde_json::to_writer_pretty(&mut out, &metrics).map_err(|e| format!("写入报告 {}: {e}", report.display()))?;
    out.flush().map_err(|e| format!("写入报告 {}: {e}", report.display()))?;
    Ok(pass)
}

fn main() -> ExitCode {
    let paths: Vec<_> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    match run(&paths) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::from(1),
        Err(message) => { eprintln!("{message}"); ExitCode::from(2) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invisible_rgb_and_two_level_raster_noise_are_not_regressions() {
        for (a, b) in [([10, 5, 4, 0], [255, 255, 255, 0]), ([0, 0, 0, 255], [2, 1, 0, 255])] {
            let (pass, report, heat) = compare(&RgbaImage::from_pixel(1, 1, Rgba(a)), &RgbaImage::from_pixel(1, 1, Rgba(b)));
            assert!(pass);
            assert_eq!(report["failed_windows"], 0);
            if a[3] == 0 { assert_eq!(heat.unwrap().get_pixel(0, 0).0, [0; 3]); }
        }
    }

    #[test]
    fn equal_luma_recolor_and_alpha_only_edge_do_not_disappear_in_large_image() {
        for (a, b) in [([255, 0, 0, 255], [0, 76, 0, 255]), ([0, 0, 0, 128], [0, 0, 0, 64])] {
            let base = RgbaImage::from_pixel(97, 81, Rgba(a));
            let mut actual = base.clone();
            actual.put_pixel(96, 80, Rgba(b));
            let (pass, report, heat) = compare(&base, &actual);
            assert!(!pass);
            assert_eq!(report["failed_windows"], 1);
            let heat = heat.unwrap();
            assert_eq!(heat.get_pixel(0, 0).0, [0; 3]);
            assert_eq!(heat.get_pixel(96, 80).0, [255, 0, 0]);
        }
    }

    #[test]
    fn ssim_detects_structure_without_a_peak_delta_failure() {
        // 相同颜色直方图与均值，互换两列弱对比线条；各像素仅差 8。
        let stripes = |swap| RgbaImage::from_fn(8, 8, |x, _| Rgba([if (x % 2 == 0) == swap { 108 } else { 100 }, 0, 0, 255]));
        let (pass, report, _) = compare(&stripes(false), &stripes(true));
        assert!(!pass);
        let flat = &report["regions"][0];
        assert_eq!(flat["peak_delta"], flat["max_delta"]);
        assert!(flat["worst_ssim"].as_f64().unwrap() < 0.31);
    }

    #[test]
    fn detail_tolerates_small_edge_changes_that_flat_surfaces_reject() {
        for (contrast, expected) in [(0, false), (100, true)] {
            let base = RgbaImage::from_fn(8, 8, |x, _| Rgba([100 + if x < 4 { contrast } else { 0 }, 100, 100, 255]));
            let mut actual = base.clone();
            actual.get_pixel_mut(0, 0)[0] += 10;
            assert_eq!(compare(&base, &actual).0, expected);
        }
    }

    #[test]
    fn different_sizes_are_not_resampled_or_reported_as_visual_scores() {
        let (pass, report, heat) = compare(&RgbaImage::new(12, 3), &RgbaImage::new(3, 12));
        assert!(!pass);
        assert!(heat.is_none());
        assert_eq!(report["status"], "dimension_mismatch");
        assert_eq!(report["baseline_size"], json!([12, 3]));
        assert_eq!(report["actual_size"], json!([3, 12]));
    }
}

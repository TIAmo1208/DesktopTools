//! 单场景 DrawList 结构快照：复用几何导出的内存夹具，不进入窗口或桌面接管路径。
//!
//! 默认只构造指令（DirectWrite 仅用于文字度量）；加 `--render-png=` 才会另建离屏 D2D 位图并回读成 PNG，
//! `--warp` 指定软件驱动，供无 GPU 环境产生同一套基准图。
use std::{collections::BTreeMap, ffi::OsString, path::PathBuf};

use super::{CONTRACT, draw_fixture_screen, fixture_preferences, fixture_scope, host_geometry, screen_states};
#[path = "fixture_selection.rs"]
mod fixture_selection;
use crate::native_ui::render::{draw::DrawList, host::ComApartment};

#[path = "fixture_contract.rs"]
mod fixture_contract;
#[path = "fixture_raster.rs"]
pub(crate) mod fixture_raster;
#[path = "fixture_text.rs"]
mod fixture_text;
#[path = "ui_fixture_invariants.rs"]
mod invariants;

/// 已校验的单帧请求；状态标识与旧 UI 几何清单共用，不默默回落到默认状态。
struct Fixture
{
    component: String,
    state: String,
    width: u32,
    height: u32,
    theme: String,
    dpi: f64,
    out: PathBuf,
    /// 可选离屏 PNG：与 JSON 走同一份已验证的绘制列表，只额外做一次光栅化。
    png: Option<PathBuf>,
    /// 显式软件驱动：CI 无 GPU 时也能产生同一套基准图。
    warp: bool,
}

impl Fixture
{
    fn parse(args: impl IntoIterator<Item = OsString>) -> Result<Self, String>
    {
        let mut fields = BTreeMap::new();
        let mut warp = false;
        for arg in args
        {
            let arg = arg.into_string().map_err(|_| "夹具参数不是有效 Unicode".to_owned())?;
            // `--warp` 是开关，不接受值；带等号的形式按参数错误处理，避免静默忽略。
            if arg == "--warp"
            {
                warp = true;
                continue;
            }
            let (key, value) = arg.split_once('=').ok_or_else(|| format!("夹具参数须使用 --名称=值：{arg}"))?;
            if !matches!(key, "--ui-fixture" | "--state" | "--size" | "--theme" | "--dpi" | "--out-json" | "--render-png") { return Err(format!("未知夹具参数：{key}")); }
            if value.trim().is_empty() { return Err(format!("夹具参数不能为空：{key}")); }
            if fields.insert(key.to_owned(), value.to_owned()).is_some() { return Err(format!("夹具参数重复：{key}")); }
        }
        let mut take = |key: &str| fields.remove(key).ok_or_else(|| format!("缺少夹具参数：{key}"));
        let component = take("--ui-fixture")?;
        let state = take("--state")?;
        let theme = take("--theme")?;
        let size = take("--size")?;
        let scale = take("--dpi")?;
        let out = take("--out-json")?.into();
        let png = fields.remove("--render-png").map(PathBuf::from);

        // 合成宿主的工作区固定为 1920×1080 DIP；拒绝超界尺寸，避免误把钳位结果作为请求快照。
        let dimensions = size.split_once('x').and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?)));
        let Some((width @ 1..=1920, height @ 1..=1080)) = dimensions else { return Err(format!("--size={size} 无效；须为正整数 WxH，最大 1920x1080 DIP")); };
        if !matches!(theme.as_str(), "dark" | "light") { return Err(format!("未知 --theme={theme}；可选 dark、light")); }
        let dpi: f64 = scale.parse().map_err(|_| format!("--dpi={scale} 无效；须为缩放倍率"))?;
        if !(0.5..=10.0).contains(&dpi) { return Err(format!("--dpi={scale} 超出原生倍率范围 0.5–10")); }

        let contract: serde_json::Value = serde_json::from_str(CONTRACT).map_err(|error| format!("几何元素清单无效：{error}"))?;
        let matrix = contract["矩阵"]["屏幕"].get(&component).ok_or_else(|| format!("未知夹具组件：{component}"))?;
        let states = screen_states(matrix)?;
        if !states.contains(&state) { return Err(format!("{component} 不支持 --state={state}；可选：{}", states.join("、"))); }
        Ok(Self { component, state, width, height, theme, dpi, out, png, warp })
    }

    /// DirectWrite 只测量文字；不创建 Direct2D/DirectComposition 设备。
    fn draw(&self) -> Result<DrawList, String>
    {
        let _apartment = ComApartment::enter().map_err(|error| format!("夹具进入 COM 单元失败：{error}"))?;
        let prefs = fixture_preferences(&self.theme);
        let (list, hits) = draw_fixture_screen(&self.component, &self.state, self.width, self.height, &prefs, host_geometry(self.dpi))?;
        if self.component == "fence" && self.state == "选中" { fixture_selection::check(&list)?; }
        if list.commands().is_empty() { return Err(format!("组件 {} 未产生绘制指令", self.component)); }
        invariants::validate(&list).map_err(|error| format!("{}/{}：{error}", self.component, self.state))?;
        fixture_contract::check(&list, &prefs, &hits, fixture_scope(&self.component)).map_err(|error| format!("{}/{}：{error}", self.component, self.state))?;
        fixture_text::check_text(&list).map_err(|error| format!("{}/{}：{error}", self.component, self.state))?;
        Ok(list)
    }
}

/// 参数、场景和序列化全部成功才打开输出文件；所有错误都返回给最早的进程分支。
pub fn run_ui_fixture(args: impl IntoIterator<Item = OsString>) -> Result<(), String>
{
    let fixture = Fixture::parse(args)?;
    let list = fixture.draw()?;
    // 先落 JSON 再光栅化：结构快照是本入口的权威产物，PNG 只是同一份列表的像素表达。
    let mut bytes = serde_json::to_vec_pretty(&list).map_err(|error| format!("DrawList 序列化失败：{error}"))?;
    bytes.push(b'\n');
    let path = &fixture.out;
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty())
    {
        std::fs::create_dir_all(parent).map_err(|error| format!("无法创建夹具目录 {}：{error}", parent.display()))?;
    }
    std::fs::write(path, bytes).map_err(|error| format!("无法写入夹具 {}：{error}", path.display()))?;
    if let Some(png) = &fixture.png
    {
        let (width, height) = fixture_raster::save_png(png, &list, host_geometry(fixture.dpi).dpi, fixture.width as f32, fixture.height as f32, fixture.warp)?;
        println!("离屏 PNG：{}（{width}×{height} 像素，{}）", png.display(), if fixture.warp { "WARP" } else { "硬件驱动" });
    }
    Ok(())
}

#[cfg(test)]
#[path = "ui_fixture.test.rs"]
mod tests;

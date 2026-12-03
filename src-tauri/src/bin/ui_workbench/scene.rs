//! 工作台的开发参数与帧格式；不读取正式工作区偏好。
use serde::{Deserialize, Serialize};
use std::{env, fs, path::PathBuf, sync::LazyLock};

pub const COMPONENTS: [(&str, &str); 5] = [("music", "音乐"), ("portal", "文件夹入口"), ("weather", "天气"), ("collect-box", "收集箱"), ("fence", "围栏")];
pub const THEMES: [&str; 2] = ["dark", "light"];
pub const SCALES: [f64; 6] = [1.0, 1.25, 1.5, 1.75, 2.0, 2.5];
pub const OVERLAYS: [&str; 5] = ["绘制矩形", "裁剪区域", "命中区域", "DirectWrite 行盒", "间距"];
static MATRIX: LazyLock<serde_json::Value> = LazyLock::new(|| serde_json::from_str(include_str!("../../../../scripts/几何元素清单.json")).expect("内置几何元素清单必须有效"));

/// 只列生产夹具确实可以注入的状态，不伪造围栏悬停指针。
pub fn states(component: &str) -> Vec<&'static str> { MATRIX["矩阵"]["屏幕"][component]["状态"].as_array().into_iter().flatten().filter_map(|entry| entry["标识"].as_str()).filter(|state| !(component == "fence" && *state == "悬停")).collect() }

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scene
{
    pub component: String,
    pub state: String,
    pub width: u32,
    pub height: u32,
    pub theme: String,
    pub dpi: f64,
    pub accent: String,
    pub title: String,
    pub overlays: u8,
}
impl Default for Scene
{
    fn default() -> Self { Self { component: "music".into(), state: "播放中".into(), width: 420, height: 200, theme: "dark".into(), dpi: 1.0, accent: String::new(), title: String::new(), overlays: 0 } }
}

pub fn env_path(key: &str) -> Option<PathBuf> { env::var_os(key).filter(|p| !p.is_empty()).map(PathBuf::from) }

impl Scene
{
    pub fn load() -> Self { env_path("DESKTOP_WORKBENCH_STATE_FILE").and_then(|p| fs::read(p).ok()).and_then(|b| serde_json::from_slice::<Self>(&b).ok()).filter(|p| COMPONENTS.iter().any(|c| c.0 == p.component) && states(&p.component).contains(&p.state.as_str()) && THEMES.contains(&p.theme.as_str()) && SCALES.contains(&p.dpi) && (1..=1920).contains(&p.width) && (1..=1080).contains(&p.height) && p.overlays <= 31).unwrap_or_default() }
    pub fn save(&self) -> Result<(), String>
    {
        let Some(path) = env_path("DESKTOP_WORKBENCH_STATE_FILE")
        else
        {
            return Ok(());
        };
        // 热重启可能强制终止进程，绝不直接截断上一次保存的参数。
        let mut tmp = path.as_os_str().to_owned();
        tmp.push(format!(".{}.tmp", std::process::id()));
        let bytes = serde_json::to_vec(self).map_err(|e| e.to_string())?;
        fs::write(&tmp, bytes).and_then(|_| fs::rename(&tmp, &path)).map_err(|e| format!("参数未保存：{e}"))
    }
    pub fn image(&self) -> Result<Image, String>
    {
        let mut bytes = desktop_tools_lib::native_ui::render::workbench_frame(&self.component, &self.state, self.width, self.height, &self.theme, self.dpi, &self.accent, &self.title, self.overlays)?;
        let width = (self.width as f64 * self.dpi).round() as usize;
        let height = (self.height as f64 * self.dpi).round() as usize;
        if bytes.len() != width * height * 4
        {
            return Err(format!("帧缓冲长度不匹配：{} 字节，预计 {} × {} × 4", bytes.len(), width, height));
        }
        // GDI 的 RGB DIB 不执行 alpha 合成；仅在透明处叠加棋盘底，不重画任何组件。
        for (row, scanline) in bytes.chunks_exact_mut(width * 4).enumerate()
        {
            for (col, pixel) in scanline.chunks_exact_mut(4).enumerate()
            {
                let bg = if (row / 12 + col / 12) % 2 == 0 { 214 } else { 238 };
                let add = (((255 - pixel[3]) as u16 * bg + 127) / 255) as u8;
                for value in &mut pixel[..3]
                {
                    *value = value.saturating_add(add);
                }
            }
        }
        Ok(Image { width: width as i32, height: height as i32, bytes })
    }
}
pub struct Image
{
    pub width: i32,
    pub height: i32,
    pub bytes: Vec<u8>,
}

#[cfg(test)]
mod tests
{
    use super::*;
    #[test]
    fn selectable_states_exist_in_the_fixture()
    {
        for (component, _) in COMPONENTS
        {
            assert!(!states(component).is_empty(), "{component}");
        }
        assert!(!states("fence").contains(&"悬停"));
        assert!(states("fence").contains(&"选中"));
        let p = Scene { title: "中文\"换行\n".into(), overlays: 31, ..Scene::default() };
        assert_eq!(serde_json::from_slice::<Scene>(&serde_json::to_vec(&p).unwrap()).unwrap(), p);
    }
}

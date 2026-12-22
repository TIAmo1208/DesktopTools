//! UI 参数取值：主题 `ui` 段与本地覆盖合成一张只读快照，布局与绘制按元素键取值。
//!
//! 内置默认由调用处传入（键 + 默认值 + 区间），这里不维护字段表；debug 构建记录本场景
//! 真正读到的键，浮层清单、diff 导出与未读/重复/越界诊断都从记录来，release 不保留记录。
//! 快照按屏保存在场景缓存里（见 `assembly::SceneCache`），克隆共享同一份记录。

use std::collections::BTreeMap;

use crate::contracts::settings::ApplicationPreferences;
use crate::native_ui::render::typography::{FontGeneration, Role};

/// 字号差值键判定：普通 `.fontOffset` 与联体的 `tempFontOffset`/`condFontOffset` 等后缀都算差值项。
pub(in crate::native_ui::render) fn is_font_offset_key(key: &str) -> bool
{
    key.ends_with("fontOffset") || key.ends_with("FontOffset")
}

/// 参数来源：快照里记录设置、主题与覆盖，内置默认由调用处直接给。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Source
{
    /// 设置里保存的界面参数（偏好 `uiParams`）。
    Settings,
    /// 主题 `theme.json` 的 `ui` 段。
    Theme,
    /// debug 构建的本地覆盖文件。
    Override,
}

/// 快照里的一条生效值。
#[derive(Clone, Copy, Debug, PartialEq)]
struct Resolved
{
    value: f32,
    source: Source,
}

/// 一次场景装配的只读参数快照；绘制与命中读同一份，不在帧内再查全局状态。
#[derive(Clone, Debug, Default)]
pub struct UiParams
{
    /// 键 → 生效值；只有数值类型，颜色/字体在后续阶段按需加。
    values: BTreeMap<String, Resolved>,
    /// debug 读取记录：本场景真正读到的键、默认值区间与越界回退。
    #[cfg(debug_assertions)]
    record: std::rc::Rc<std::cell::RefCell<Record>>,
    /// 是否是真实装配快照；`baseline()` 只给不关心取值的几何路径。
    #[cfg(debug_assertions)]
    recorded: bool,
}

impl UiParams
{
    /// 由当前偏好读取主题、设置层与本地覆盖并合成快照；调参没启用时没有覆盖层。
    pub(in crate::native_ui::render) fn load(p: &ApplicationPreferences) -> Self
    {
        let theme = super::theme::resolve(p);
        Self::load_with_theme(p, &theme)
    }

    /// 用调用方已解析的主题合成快照：浮岛必须传 Island scope，避免把桌面 theme.ui 串进来。
    pub(in crate::native_ui::render) fn load_with_theme(p: &ApplicationPreferences, theme: &super::theme::NativeTheme) -> Self
    {
        let overrides = super::tuning::overrides();
        Self::build(&p.ui_params, &theme.ui, &overrides)
    }

    /// 只给不需要参数值的几何路径（命中、几何导出）：不读主题、不碰覆盖文件。
    pub(in crate::native_ui::render) fn baseline() -> Self
    {
        let mut params = Self::build(&BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new());
        #[cfg(debug_assertions)]
        {
            params.recorded = false;
        }
        params
    }

    /// 纯合成：默认值 < 设置值 < 主题值 < 本地覆盖，同键后写入的覆盖先写入的；非有限值直接忽略。
    pub(in crate::native_ui::render) fn build(settings: &BTreeMap<String, f32>, theme: &BTreeMap<String, f32>, overrides: &BTreeMap<String, f32>) -> Self
    {
        let mut values = BTreeMap::new();
        for (layer, source) in [(settings, Source::Settings), (theme, Source::Theme), (overrides, Source::Override)]
        {
            for (key, value) in layer
            {
                if value.is_finite()
                {
                    values.insert(key.clone(), Resolved { value: *value, source });
                }
            }
        }
        Self { values, #[cfg(debug_assertions)] record: Default::default(), #[cfg(debug_assertions)] recorded: true }
    }

    /// 四层来源解析（覆盖 > 主题 > 设置 > 调用处默认）；越界/非有限值回退调用处默认并记诊断，不夹紧。
    fn resolved_value(&self, key: &str, base: f32, min: f32, max: f32) -> (f32, Option<Source>)
    {
        let requested = self.values.get(key).copied();
        match requested
        {
            Some(resolved) if (min..=max).contains(&resolved.value) => (resolved.value, Some(resolved.source)),
            Some(resolved) =>
            {
                // 越界值不夹紧：回退到调用处默认，避免主题写错时悄悄改变产品基线。
                #[cfg(debug_assertions)]
                if self.recorded
                {
                    let mut record = self.record.borrow_mut();
                    _ = record.fallbacks.insert(key.to_string(), (resolved.value, min, max));
                }
                (base, Some(resolved.source))
            }
            None => (base, None),
        }
    }

    /// 长度类取值（DIP）：覆盖 > 主题 > 设置 > 调用处默认；越界值回退默认并记一次诊断。
    pub(in crate::native_ui::render) fn len(&self, key: &str, base: f32, min: f32, max: f32) -> f32
    {
        let (value, source) = self.resolved_value(key, base, min, max);
        #[cfg(debug_assertions)]
        if self.recorded
        {
            self.record_read(key, base, min, max, value, source, true);
        }
        value
    }

    /// 字号差值读取：值与同键不同默认值不误报（浮岛折叠/展开共用键时默认 Δ 本就不同）；越界仍回退默认并诊断。
    fn font_offset_with_default(&self, key: &str, default_delta: f32, min_delta: f32, max_delta: f32) -> f32
    {
        let (value, source) = self.resolved_value(key, default_delta, min_delta, max_delta);
        #[cfg(debug_assertions)]
        if self.recorded
        {
            self.record_read(key, default_delta, min_delta, max_delta, value, source, false);
        }
        value
    }

    /// 按角色默认 Δ 与角色范围读取 `*.fontOffset`：返回相对标准文本的有符号 DIP 差值；缺失回退默认 Δ。
    pub(in crate::native_ui::render) fn font_offset(&self, key: &str, role: Role) -> f32
    {
        let (min_delta, max_delta) = role.delta_bounds();
        self.font_offset_with_default(key, role.default_delta(), min_delta, max_delta)
    }

    /// 组件键优先、缺失回退 `official.<suffix>`（例如 `official.title.fontOffset`）；都不存在时返回角色默认 Δ。
    pub(in crate::native_ui::render) fn font_offset_scoped(&self, scope: &str, suffix: &str, role: Role) -> f32
    {
        let (min_delta, max_delta) = role.delta_bounds();
        self.font_offset_scoped_with_default(scope, suffix, role.default_delta(), min_delta, max_delta)
    }

    /// 共用覆盖键的折叠/展开两形态各自传入默认 Δ；显式配置只读一次，两形态都使用同一固定差值。
    pub(in crate::native_ui::render) fn font_offset_scoped_with_default(&self, scope: &str, suffix: &str, default_delta: f32, min_delta: f32, max_delta: f32) -> f32
    {
        let key = format!("{scope}.{suffix}");
        if self.values.contains_key(&key)
        {
            return self.font_offset_with_default(&key, default_delta, min_delta, max_delta);
        }
        let global = format!("official.{suffix}");
        if self.values.contains_key(&global)
        {
            return self.font_offset_with_default(&global, default_delta, min_delta, max_delta);
        }
        self.font_offset_with_default(&key, default_delta, min_delta, max_delta) // 两侧未配置：仍记录组件键，浮层可调。
    }

    /// 记录一次读取；字号差值与普通长度共用读取/越界记录，但差值不参与同键不同默认值告警。
    #[cfg(debug_assertions)]
    fn record_read(&self, key: &str, base: f32, min: f32, max: f32, value: f32, source: Option<Source>, check_mismatch: bool)
    {
        let mut record = self.record.borrow_mut();
        match record.reads.get(key)
        {
            Some(entry) if check_mismatch && (entry.base - base).abs() > f32::EPSILON => _ = record.mismatched.insert(key.to_string()),
            Some(_) => {}
            None =>
            {
                let entry = ReadEntry { value, base, min, max, source };
                _ = record.reads.insert(key.to_string(), entry);
            }
        }
    }

    /// 组件范围取值（带全局键回退）：`<scope>.<suffix>` 未配置时回退 `official.<suffix>`。
    /// 全局键对全部桌面格子生效：`official.card.radius`、`official.card.shadow.offsetY`、`official.title.*`。
    pub(in crate::native_ui::render) fn len_scoped(&self, scope: &str, suffix: &str, base: f32, min: f32, max: f32) -> f32
    {
        let key = format!("{scope}.{suffix}");
        if self.values.contains_key(&key)
        {
            return self.len(&key, base, min, max);
        }
        let global = format!("official.{suffix}");
        if self.values.contains_key(&global)
        {
            return self.len(&global, base, min, max);
        }
        self.len(&key, base, min, max) // 两侧都未配置：记录到组件键，浮层仍可列出并调整它。
    }

    /// 本场景的诊断：未读键、同一键的不同默认值、越界回退；调用方负责去重后写日志。
    #[cfg(debug_assertions)]
    pub(in crate::native_ui::render) fn report(&self, present: &[&str]) -> Vec<String>
    {
        let record = self.record.borrow();
        let mut messages = Vec::new();
        for key in self.values.keys()
        {
            if record.reads.contains_key(key)
            {
                continue;
            }
            // 只报告当前场景里确实存在的组件；没放该界面的键可以和主题一起保留。
            let shown = is_global_key(key) && !present.is_empty() || present.iter().any(|component| key == component || key.starts_with(&format!("{component}.")));
            if shown
            {
                messages.push(format!("UI 参数：键未被任何面板读取（键名可能有误，或该元素当前未显示）：{key}"));
            }
        }
        // 同一键在两处用了不同默认值：键名或默认值抄错，按第一个默认值绘制时会悄悄变样。
        for key in &record.mismatched
        {
            messages.push(format!("UI 参数：键 {key} 在不同调用处使用了不同的默认值"));
        }
        for (key, (value, min, max)) in &record.fallbacks
        {
            let quantity = if is_font_offset_key(key) { "差值" } else { "值" };
            messages.push(format!("UI 参数：{key} 的{quantity} {value} 越界（{min}–{max}），已按默认值绘制"));
        }
        messages
    }

    /// 本场景某个组件下真正读到的键（浮层清单）；按字典序稳定排列。
    #[cfg(debug_assertions)]
    pub(in crate::native_ui::render) fn reads_for(&self, component: &str) -> Vec<(String, f32, f32, f32, f32)>
    {
        let prefix = format!("{component}.");
        let record = self.record.borrow();
        record.reads.iter().filter(|(key, _)| key.starts_with(&prefix) || is_global_key(key)).map(|(key, entry)| (key.clone(), entry.value, entry.base, entry.min, entry.max)).collect()
    }

    /// 导出覆盖层偏离内置默认的键（只含本帧读到的），供浮层复制验收单。
    #[cfg(debug_assertions)]
    pub(in crate::native_ui::render) fn patch(&self) -> BTreeMap<String, f32>
    {
        let record = self.record.borrow();
        record
            .reads
            .iter()
            .filter(|(_, entry)| entry.source == Some(Source::Override) && (entry.value - entry.base).abs() > f32::EPSILON)
            .map(|(key, entry)| (key.clone(), entry.value))
            .collect()
    }

    /// 合成后的生效值表（主题 + 覆盖）：给没有参数快照的绘制面（浮岛/菜单等）合并进主题数据。
    pub(in crate::native_ui::render) fn merged_ui(&self) -> BTreeMap<String, f32> { self.values.iter().map(|(key, resolved)| (key.clone(), resolved.value)).collect() }
}

/// 一屏参数快照的合成指纹：完整偏好（设置层及场景输入）、实际解析主题、调参版本三者任一变化即重建。
#[derive(Clone, Debug)]
struct Fingerprint
{
    settings: ApplicationPreferences,
    theme: super::theme::NativeTheme,
    tuning: u64,
    font_generation: FontGeneration,
}

/// 每屏一个的 UI 参数快照：吞四层来源与三个指纹，调用方只取只读视图，不再关心何时失效。
#[derive(Clone, Debug, Default)]
pub(in crate::native_ui::render) struct UiParamsCache
{
    fingerprint: Option<Fingerprint>,
    snapshot: Option<UiParams>,
}

impl UiParamsCache
{
    /// 按当前设置、主题与调参版本同步；返回本次是否重建了快照。
    pub(in crate::native_ui::render) fn sync(&mut self, p: &ApplicationPreferences) -> bool
    {
        let theme = super::theme::resolve(p);
        let tuning = super::tuning::revision();
        let font_generation = super::text_metrics::current_generation();
        let changed = self.fingerprint.as_ref().is_none_or(|fingerprint| {
            fingerprint.settings != *p || fingerprint.theme != theme || fingerprint.tuning != tuning || fingerprint.font_generation != font_generation
        });
        if changed
        {
            let snapshot = UiParams::build(&p.ui_params, &theme.ui, &super::tuning::overrides());
            self.fingerprint = Some(Fingerprint { settings: p.clone(), theme, tuning, font_generation });
            self.snapshot = Some(snapshot);
        }
        changed
    }

    /// 克隆共享读取记录的句柄（轻量）；尚未同步时回落为空快照，保持初始化前的只读安全。
    pub(in crate::native_ui::render) fn snapshot(&self) -> UiParams { self.snapshot.clone().unwrap_or_default() }
}

/// 全局键前缀：去掉组件 id 后仍以这些段开头的键对所有桌面格子生效。
fn is_global_key(key: &str) -> bool { key.starts_with("official.card.") || key.starts_with("official.title.") }

/// debug 读取记录：按屏快照存活，键数量有界。
#[cfg(debug_assertions)]
#[derive(Debug, Default)]
struct Record
{
    /// 键 → 首次读取的值、默认值、区间与来源。
    reads: BTreeMap<String, ReadEntry>,
    /// 同一键在不同调用处默认值不一致的键。
    mismatched: std::collections::BTreeSet<String>,
    /// 越界后被回退默认的配置值。
    fallbacks: BTreeMap<String, (f32, f32, f32)>,
}

/// 一次取值读取。
#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug)]
struct ReadEntry
{
    value: f32,
    base: f32,
    min: f32,
    max: f32,
    source: Option<Source>,
}

#[cfg(test)]
mod tests
{
    use super::*;

    /// 构造一张键值表。
    fn map(entries: &[(&str, f32)]) -> BTreeMap<String, f32> { entries.iter().map(|(key, value)| ((*key).to_string(), *value)).collect() }

    /// 优先级：本地覆盖 > 主题 > 调用处默认。
    #[test]
    fn override_beats_theme_and_default()
    {
        let key = "official.weather.card.radius";
        let theme = map(&[(key, 10.)]);
        let overrides = map(&[(key, 12.)]);
        let params = UiParams::build(&BTreeMap::new(), &theme, &overrides);
        assert_eq!(params.len(key, 8., 0., 32.), 12.);
        assert_eq!(params.len(key, 8., 0., 32.), 12.);
        assert_eq!(UiParams::build(&BTreeMap::new(), &theme, &BTreeMap::new()).len(key, 8., 0., 32.), 10.);
        assert_eq!(UiParams::build(&BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new()).len(key, 8., 0., 32.), 8.);
    }

    /// 越界与非法值回退调用处默认，不夹紧。
    #[test]
    fn out_of_range_falls_back_to_default()
    {
        let key = "official.weather.card.radius";
        let params = UiParams::build(&BTreeMap::new(), &map(&[(key, 99.)]), &BTreeMap::new());
        assert_eq!(params.len(key, 8., 0., 32.), 8.);
        let messages = params.report(&["official.weather"]);
        assert!(messages.iter().any(|message| message.contains("越界")), "越界应留下诊断：{messages:?}");
    }

    /// 未读键只对当前场景存在的组件报告；没放该界面的键不报。
    #[test]
    fn unread_keys_only_report_present_components()
    {
        let theme = map(&[("official.weather.card.radius", 9.), ("official.music-control.cover.size", 80.)]);
        let params = UiParams::build(&BTreeMap::new(), &theme, &BTreeMap::new());
        // 只读音乐键：天气键在场但没人读 → 报告；音乐键也没人读，但音乐格不在场 → 不报。
        let _ = params.len("official.music-control.cover.size", 72., 0., 200.);
        let messages = params.report(&["official.weather"]);
        assert_eq!(messages.len(), 1, "只应报告在场的未读键：{messages:?}");
        assert!(messages[0].contains("official.weather.card.radius"), "{messages:?}");
    }

    /// 同一键不同默认值：报告一次，提示核对。
    #[test]
    fn duplicate_key_with_different_defaults_is_reported()
    {
        let key = "official.weather.card.radius";
        let params = UiParams::build(&BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new());
        let _ = params.len(key, 8., 0., 32.);
        let _ = params.len(key, 10., 0., 32.);
        let messages = params.report(&["official.weather"]);
        assert!(messages.iter().any(|message| message.contains("不同的默认值")), "{messages:?}");
    }

    /// 快照不随来源表变化：装配后修改主题/覆盖表不影响已取快照。
    #[test]
    fn snapshot_is_immutable()
    {
        let key = "official.weather.card.radius";
        let mut theme = map(&[(key, 10.)]);
        let mut overrides = map(&[(key, 12.)]);
        let params = UiParams::build(&BTreeMap::new(), &theme, &overrides);
        theme.insert(key.to_string(), 1.);
        overrides.insert(key.to_string(), 2.);
        assert_eq!(params.len(key, 8., 0., 32.), 12.);
    }

    /// 读取记录供浮层清单使用：只返回该组件的键，且带生效值/默认值/区间。
    #[test]
    fn reads_for_returns_recorded_keys()
    {
        let key = "official.weather.hourly.time.fontOffset";
        let params = UiParams::build(&BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new());
        assert_eq!(params.len(key, 12., 8., 24.), 12.);
        let reads = params.reads_for("official.weather");
        assert_eq!(reads.len(), 1);
        assert_eq!(reads[0], (key.to_string(), 12., 12., 8., 24.));
        assert!(params.reads_for("official.music-control").is_empty());
    }

    /// 每屏快照自带指纹：设置或主题变化时内部重建，重复同步不重建且保留读取记录。
    #[test]
    fn cached_snapshot_rebuilds_only_when_fingerprint_changes()
    {
        let key = "official.weather.card.radius";
        let mut cache = UiParamsCache::default();
        let preferences = ApplicationPreferences::default();
        assert!(cache.sync(&preferences));
        assert_eq!(cache.snapshot().len(key, 8., 0., 32.), 8.);
        assert!(!cache.sync(&preferences), "相同指纹重复同步不重建");
        let mut changed = preferences.clone();
        changed.ui_params.insert(key.to_string(), 12.);
        assert!(cache.sync(&changed), "设置层变化应重建");
        assert_eq!(cache.snapshot().len(key, 8., 0., 32.), 12.);
        let mut themed = changed.clone();
        themed.desktop_appearance.theme = crate::contracts::settings::ApplicationTheme::Light;
        assert!(cache.sync(&themed), "主题外观变化应重建");
        assert!(!cache.sync(&themed));
    }

    /// 设置层介于默认值与主题之间：主题压过设置，本地参数压过全部。
    #[test]
    fn settings_layer_sits_between_default_and_theme()
    {
        let key = "official.weather.card.radius";
        assert_eq!(UiParams::build(&map(&[(key, 9.)]), &BTreeMap::new(), &BTreeMap::new()).len(key, 8., 0., 32.), 9.);
        assert_eq!(UiParams::build(&map(&[(key, 9.)]), &map(&[(key, 10.)]), &BTreeMap::new()).len(key, 8., 0., 32.), 10.);
        assert_eq!(UiParams::build(&map(&[(key, 9.)]), &map(&[(key, 10.)]), &map(&[(key, 11.)])).len(key, 8., 0., 32.), 11.);
    }

    /// 全局键 official.card.* / official.title.* 对所有桌面格子生效；组件键压过全局键。
    #[test]
    fn global_card_keys_apply_to_all_tiles()
    {
        let key = "official.card.radius";
        let params = UiParams::build(&map(&[(key, 5.)]), &BTreeMap::new(), &BTreeMap::new());
        assert_eq!(params.len_scoped("official.weather", "card.radius", 8., 0., 32.), 5.);
        assert_eq!(params.len_scoped("official.collect-box", "card.radius", 8., 0., 32.), 5.);
        assert_eq!(params.len_scoped("fence", "card.radius", 8., 0., 32.), 5.);
        let params = UiParams::build(&map(&[(key, 5.), ("official.weather.card.radius", 3.)]), &BTreeMap::new(), &BTreeMap::new());
        assert_eq!(params.len_scoped("official.weather", "card.radius", 8., 0., 32.), 3., "组件键压过全局键");
        assert_eq!(params.len_scoped("fence", "card.radius", 8., 0., 32.), 5., "未配置组件键的格子用全局键");
        assert!(params.reads_for("official.collect-box").iter().any(|(read, ..)| read == key), "全局键进入浮层清单");
    }

    /// 补丁只导出本帧读到、且来源是本地覆盖的偏离值。
    #[test]
    fn patch_keeps_override_deviations_only()
    {
        let key = "official.weather.hourly.time.fontOffset";
        let params = UiParams::build(&BTreeMap::new(), &map(&[(key, 14.)]), &BTreeMap::new());
        assert_eq!(params.len(key, 12., 8., 24.), 14.);
        assert!(params.patch().is_empty(), "主题值不应进入覆盖补丁");
        let params = UiParams::build(&BTreeMap::new(), &BTreeMap::new(), &map(&[(key, 15.)]));
        assert_eq!(params.len(key, 12., 8., 24.), 15.);
        assert_eq!(params.patch().get(key).copied(), Some(15.));
    }

    /// 浮岛用调用方传入的 Island theme.ui 合成，不能再走一次桌面解析。
    #[test]
    fn load_with_theme_uses_the_callers_scope_theme()
    {
        let mut preferences = ApplicationPreferences::default();
        preferences.ui_params.insert("island.test.fontOffset".to_string(), 4.);
        let mut theme = crate::native_ui::render::theme::builtin(&preferences);
        theme.ui.insert("island.test.fontOffset".to_string(), 7.);
        let params = UiParams::load_with_theme(&preferences, &theme);
        assert_eq!(params.len("island.test.fontOffset", 3., 0., 32.), 7., "传入主题压过设置层");
    }

    /// 调参开关关闭时读取不到本地覆盖；默认偏好没有主题，只剩调用处默认。
    #[test]
    fn disabled_tuning_reads_no_overrides()
    {
        assert!(!crate::native_ui::render::tuning::enabled());
        let params = UiParams::load(&ApplicationPreferences::default());
        assert_eq!(params.len("official.weather.card.radius", 8., 0., 32.), 8.);
    }

    /// 字号差值只取四层优先级中的一层，不相加；14 + 显式 +4 = 18，显式 +4 取代角色默认 −1。
    #[test]
    fn font_offset_selects_one_layer_and_composes_with_standard_size()
    {
        use crate::native_ui::render::typography::Typography;
        let key = "island.card.title.fontOffset";
        let role = Role::IslandCardTitle;
        let settings = map(&[(key, 4.)]);
        let theme = map(&[(key, 3.)]);
        let overrides = map(&[(key, 2.)]);
        assert_eq!(UiParams::build(&settings, &theme, &overrides).font_offset(key, role), 2.);
        assert_eq!(UiParams::build(&settings, &theme, &BTreeMap::new()).font_offset(key, role), 3.);
        assert_eq!(UiParams::build(&settings, &BTreeMap::new(), &BTreeMap::new()).font_offset(key, role), 4.);
        assert_eq!(UiParams::build(&BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new()).font_offset(key, role), 0., "缺失回退角色默认 Δ0");
        let settings_only = UiParams::build(&settings, &BTreeMap::new(), &BTreeMap::new());
        assert_eq!(Typography::new(14.).size_for_key(&settings_only, key, role), 18., "14 + 4 = 18，不叠加默认 Δ");
        assert_eq!(Typography::new(15.).size_for_key(&settings_only, key, role), 19.);
        assert_eq!(Typography::new(12.).size_for_key(&settings_only, key, role), 16.);
        let explicit = Role::ReducedCardTitle;
        let key = "official.collect-box.title.fontOffset";
        let settings = UiParams::build(&map(&[(key, 4.)]), &BTreeMap::new(), &BTreeMap::new());
        assert_eq!(Typography::new(13.).size_for_key(&settings, key, explicit), 17., "显式 +4 取代默认 −3，不是 14");
        let default = UiParams::build(&BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new());
        assert_eq!(Typography::new(13.).size_for_key(&default, key, explicit), 10., "显式缺失回退默认 −3");
    }

    /// 字号差值越界不夹紧：回退角色默认并留下带“差值”的诊断；边界值有效。
    #[test]
    fn font_offset_out_of_range_falls_back_and_is_diagnosed()
    {
        let key = "official.title.fontOffset";
        let role = Role::CardTitle;
        let out = UiParams::build(&BTreeMap::new(), &map(&[(key, 15.)]), &BTreeMap::new());
        assert_eq!(out.font_offset(key, role), 0., "超出差值上界 +14 回退默认 Δ0");
        let messages = out.report(&["official.weather"]);
        assert!(messages.iter().any(|message| message.contains(key) && message.contains("差值") && message.contains("越界")), "{messages:?}");
        let out_low = UiParams::build(&BTreeMap::new(), &map(&[(key, -7.)]), &BTreeMap::new());
        assert_eq!(out_low.font_offset(key, role), 0., "低于差值下界 −6 回退默认 Δ0");
        let edge_low = UiParams::build(&BTreeMap::new(), &map(&[(key, -6.)]), &BTreeMap::new());
        let edge_high = UiParams::build(&BTreeMap::new(), &map(&[(key, 14.)]), &BTreeMap::new());
        assert_eq!(edge_low.font_offset(key, role), -6.);
        assert_eq!(edge_high.font_offset(key, role), 14.);
        let typography = crate::native_ui::render::typography::Typography::new(18.);
        assert_eq!(typography.size_for_key(&edge_high, key, role), 32., "上界 +14 在标准 18 时到旧上限 32");
        let typography = crate::native_ui::render::typography::Typography::new(12.);
        assert_eq!(typography.size_for_key(&edge_low, key, role), 6., "下界 −6 在标准 12 时到旧下限 6");
    }

    /// 全局 official.title.fontOffset 取代组件默认 Δ；组件键显式配置时仍按既有规则压过全局键。
    #[test]
    fn font_offset_global_title_replaces_component_default_without_adding()
    {
        use crate::native_ui::render::typography::Typography;
        let global = "official.title.fontOffset";
        let theme_only = UiParams::build(&BTreeMap::new(), &map(&[(global, 4.)]), &BTreeMap::new());
        const SUFFIX: &str = "title.fontOffset";
        assert_eq!(theme_only.font_offset_scoped("official.weather", SUFFIX, Role::ReducedCardTitle), 4.);
        let typography = Typography::new(14.);
        assert_eq!(typography.size_for_scoped_key(&theme_only, "official.weather", SUFFIX, Role::ReducedCardTitle), 18., "全局 +4 取代默认 −3");
        let both = UiParams::build(&map(&[("official.weather.title.fontOffset", 2.)]), &map(&[(global, 4.)]), &BTreeMap::new());
        assert_eq!(both.font_offset_scoped("official.weather", SUFFIX, Role::ReducedCardTitle), 2., "组件键压过全局键");
        let none = UiParams::build(&BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new());
        assert_eq!(none.font_offset_scoped("official.weather", SUFFIX, Role::ReducedCardTitle), -3., "两侧未配置用组件默认 Δ");
        assert_eq!(typography.size_for_scoped_key(&none, "official.weather", SUFFIX, Role::ReducedCardTitle), 11.);
        assert!(theme_only.reads_for("official.weather").iter().any(|(key, ..)| key == global), "全局键进入该组件的读取清单");
    }

    /// 浮岛折叠/展开共用同一个 fontOffset 键时默认 Δ 不同不应误报“同键多默认”；显式值两形态都生效。
    #[test]
    fn shared_font_offset_key_allows_folded_and_expanded_default_deltas()
    {
        use crate::native_ui::render::typography::Typography;
        let key = "island.card.weather.tempFontOffset";
        let params = UiParams::build(&BTreeMap::new(), &BTreeMap::new(), &BTreeMap::new());
        let (min_delta, max_delta) = Role::IslandWeatherTempExpanded.delta_bounds();
        let expanded = params.font_offset_scoped_with_default("island.card.weather", "tempFontOffset", Role::IslandWeatherTempExpanded.default_delta(), min_delta, max_delta);
        let folded = params.font_offset_scoped_with_default("island.card.weather", "tempFontOffset", Role::IslandWeatherTempFolded.default_delta(), min_delta, max_delta);
        assert_eq!((expanded, folded), (7., 5.), "未配置各用各的展开/收起默认 Δ");
        let messages = params.report(&["island.card.weather"]);
        assert!(!messages.iter().any(|message| message.contains("不同的默认值")), "折叠/展开默认 Δ 差异不是重复默认值误报：{messages:?}");
        let configured = UiParams::build(&map(&[(key, 9.)]), &BTreeMap::new(), &BTreeMap::new());
        let expanded = configured.font_offset_scoped_with_default("island.card.weather", "tempFontOffset", Role::IslandWeatherTempExpanded.default_delta(), min_delta, max_delta);
        let folded = configured.font_offset_scoped_with_default("island.card.weather", "tempFontOffset", Role::IslandWeatherTempFolded.default_delta(), min_delta, max_delta);
        assert_eq!((expanded, folded), (9., 9.), "显式 +9 两形态都用标准 +9");
        let typography = Typography::new(14.);
        assert_eq!((typography.size_at_offset(Role::IslandWeatherTempExpanded, expanded), typography.size_at_offset(Role::IslandWeatherTempFolded, folded)), (23., 23.));
        let out_of_range = UiParams::build(&map(&[(key, 31.)]), &BTreeMap::new(), &BTreeMap::new());
        let fallback = out_of_range.font_offset_scoped_with_default("island.card.weather", "tempFontOffset", Role::IslandWeatherTempExpanded.default_delta(), min_delta, max_delta);
        assert_eq!(fallback, 7., "联体键也按差值上界 +30 回退默认 Δ+7");
        let messages = out_of_range.report(&["island.card.weather"]);
        assert!(messages.iter().any(|message| message.contains(key) && message.contains("差值") && message.contains("越界")), "复合 fontOffset 键的诊断也要标差值：{messages:?}");
    }

    /// 字体代次变化也必须让场景参数缓存失效，不能只靠设置/主题/调参指纹。
    #[test]
    fn params_cache_rebuilds_when_font_generation_changes()
    {
        let mut cache = UiParamsCache::default();
        let preferences = ApplicationPreferences::default();
        assert!(cache.sync(&preferences));
        assert!(!cache.sync(&preferences));
        let _ = super::super::text_metrics::adopt_font("ui-params-cache-font-a", None);
        assert!(cache.sync(&preferences), "实际字体源变化后场景参数快照必须重建");
        assert!(!cache.sync(&preferences));
        let _ = super::super::text_metrics::adopt_font("ui-params-cache-font-b", None);
        assert!(cache.sync(&preferences));
    }
}

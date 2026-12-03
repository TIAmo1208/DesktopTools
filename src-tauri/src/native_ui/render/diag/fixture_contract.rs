//! 按已命名角色检查工作区契约。图标墨迹不等于按钮命中区，主题派生色也不等于原色。
use crate::contracts::settings::ApplicationPreferences;
use crate::native_ui::render::{draw::{DrawCommand, DrawList}, geometry_dump::{fixture_hits::{HitTarget, Role}, keys}, theme};

/// 汇总当前帧所有不达标目标；滚动成员按布局盒验收，同时保留屏上可见尺寸。
fn check_targets(hits: &[HitTarget]) -> Result<(), String>
{
    let mut violations = Vec::new();
    for hit in hits {
        if hit.role == Role::Preview { continue; } // 仅悬停，不参与点击验收。
        let rect = if hit.role == Role::Member { hit.rect } else { hit.visible };
        if !(rect.width >= 24. && rect.height >= 24.) {
            violations.push(format!("{} ({:?}) 点击区实测 {}×{} DIP，可见 {}×{} DIP，要求至少 24×24 DIP", hit.key, hit.role, rect.width, rect.height, hit.visible.width, hit.visible.height));
        }
    }
    if violations.is_empty() { Ok(()) } else { Err(violations.join("；")) }
}

pub(super) fn check(list: &DrawList, prefs: &ApplicationPreferences, hits: &[HitTarget]) -> Result<(), String>
{
    let title_color = theme::resolve(prefs).palette.resolve_name("--fence-text").ok_or("主题缺少标题颜色 --fence-text")?;
    let mut frame = None;
    let mut previous_page = None;
    for (i, cmd) in list.commands().iter().enumerate() {
        let Some(key) = list.tag_at(i) else { continue; };
        if key == keys::FRAME { frame = Some(i); }
        if key == keys::FRAME_HEADER_TITLE {
            if frame.is_none() { return Err(format!("{key} 位于第 {} 条指令，底层 frame 尚未绘制", i + 1)); }
            if let DrawCommand::Text { size, color, .. } | DrawCommand::Caption { size, color, .. } = cmd {
                if *size != prefs.font_size as f32 || *color != title_color {
                    return Err(format!("{key} 第 {} 条指令实测字号 {size} DIP、颜色 #{:08X}；期望 {} DIP、--fence-text #{:08X}", i + 1, color.0, prefs.font_size, title_color.0));
                }
            }
        }
        // paint_hours 和 weather_hourly_button_at 都以 weather_hourly_buttons 产生的同一矩形为准。
        if matches!(key, keys::WEATHER_HOURLY_PREV | keys::WEATHER_HOURLY_NEXT) && let DrawCommand::Caption { rect, .. } = cmd {
            if key == keys::WEATHER_HOURLY_PREV { previous_page = Some(rect.right()); }
            else if let Some(right) = previous_page {
                let gap = rect.x - right;
                if (gap - 4.).abs() > 0.01 { return Err(format!("{key} 与前一按钮间距实测 {gap} DIP，要求 4 DIP")); }
            }
        }
    }
    check_targets(hits)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reports_each_small_target_but_not_the_clipped_tail_of_a_full_member() {
        use crate::native_ui::render::draw::Rect;
        let target = |key: &str, role, w, h, vh| HitTarget { key: key.into(), role, rect: Rect::new(0., 0., w, h), visible: Rect::new(0., 0., w, vh) };
        let error = check_targets(&[target("member", Role::Member, 24., 24., 2.), target("collapse", Role::Button, 23., 24., 24.), target("thumb", Role::ScrollThumb, 4., 26., 26.)]).unwrap_err();
        assert!(!error.contains("member") && error.contains("collapse") && error.contains("23×24") && error.contains("thumb") && error.contains("4×26"), "{error}");
    }
}

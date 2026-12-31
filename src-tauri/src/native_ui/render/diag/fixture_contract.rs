//! 按已命名角色检查工作区契约。图标墨迹不等于按钮命中区，主题派生色也不等于原色。
use crate::contracts::settings::ApplicationPreferences;
use crate::native_ui::render::{draw::{DrawCommand, DrawList}, geometry_dump::{fixture_hits::{HitTarget, Role}, keys}, theme};

/// 汇总当前帧所有不达标目标；滚动成员按布局盒验收，同时保留屏上可见尺寸。
fn check_targets(hits: &[HitTarget]) -> Result<(), String>
{
    let mut violations = Vec::new();
    for hit in hits {
        if hit.role == Role::Preview { continue; } // 仅悬停，不参与点击验收。
        use crate::native_ui::render::input::{FENCE_SCROLLBAR_ACTION, VerticalScrollbar};
        if hit.role == Role::Action && hit.key.strip_prefix("action[").and_then(|key| key.strip_suffix(']')) == Some(FENCE_SCROLLBAR_ACTION) {
            if (hit.rect.width - VerticalScrollbar::WIDTH).abs() > 0.01 || hit.rect.height <= 0. {
                violations.push(format!("{} 围栏覆盖滚动轨应为 {} DIP 宽且有正高度", hit.key, VerticalScrollbar::WIDTH));
            }
            continue;
        }
        let rect = if hit.role == Role::Member { hit.rect } else { hit.visible };
        if !(rect.width >= 24. && rect.height >= 24.) {
            violations.push(format!("{} ({:?}) 点击区实测 {}×{} DIP，可见 {}×{} DIP，要求至少 24×24 DIP", hit.key, hit.role, rect.width, rect.height, hit.visible.width, hit.visible.height));
        }
    }
    if violations.is_empty() { Ok(()) } else { Err(violations.join("；")) }
}

pub(super) fn check(list: &DrawList, prefs: &ApplicationPreferences, hits: &[HitTarget], scope: &str) -> Result<(), String>
{
    let title_color = theme::resolve(prefs).palette.resolve_name("--fence-text").ok_or("主题缺少标题颜色 --fence-text")?;
    // 收集箱/围栏标题按 Typography 角色（可被组件/全局 fontOffset 覆盖）与装配同源；其余未迁移作用域暂留默认。
    let expected_title = if matches!(scope, "official.collect-box" | "fence")
    {
        let params = crate::native_ui::render::ui_params::UiParams::load(prefs);
        let role = if scope == "fence" { crate::native_ui::render::typography::Role::FenceTitle } else { crate::native_ui::render::typography::Role::ReducedCardTitle };
        crate::native_ui::render::workspace_scene::title_size_typography(scope, role, prefs, &params)
    }
    else
    {
        crate::native_ui::render::workspace_scene::title_size_base(scope, prefs)
    };
    let mut frame = None;
    let mut weather_bar = [None; 2];
    for (i, cmd) in list.commands().iter().enumerate() {
        let Some(key) = list.tag_at(i) else { continue; };
        if key == keys::FRAME { frame = Some(i); }
        if key == keys::FRAME_HEADER_TITLE {
            if frame.is_none() { return Err(format!("{key} 位于第 {} 条指令，底层 frame 尚未绘制", i + 1)); }
            if let DrawCommand::Text { size, color, .. } | DrawCommand::Caption { size, color, .. } = cmd {
                if *size != expected_title || *color != title_color {
                    return Err(format!("{key} 第 {} 条指令实测字号 {size} DIP、颜色 #{:08X}；期望 {expected_title} DIP、--fence-text #{:08X}", i + 1, color.0, title_color.0));
                }
            }
        }
        if matches!(key, keys::WEATHER_HOURLY_TRACK | keys::WEATHER_HOURLY_THUMB) && let DrawCommand::FillRoundRect { rect, .. } = cmd {
            let hit=hits.iter().find(|hit|hit.key==key).ok_or_else(||format!("{key} 有图形无命中"))?;
            if (rect.x-hit.rect.x).abs()>0.01 || (rect.width-hit.rect.width).abs()>0.01 || rect.y<hit.rect.y || rect.bottom()>hit.rect.bottom() { return Err(format!("{key} 图形与命中区不一致")); }
            weather_bar[usize::from(key == keys::WEATHER_HOURLY_THUMB)] = Some(*rect);
        }
    }
    match weather_bar {
        [Some(track),Some(thumb)] if thumb.x>=track.x-0.01 && thumb.right()<=track.right()+0.01 => (),
        [None,None] => (), // 没有溢出的小时条不画滚动控件。
        _ => return Err("小时条滑块缺失或越出轨道".into()),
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
        assert!(check_targets(&[target("action[fence-scrollbar]", Role::Action, 4., 90., 90.)]).is_ok());
        assert!(check_targets(&[target("action[fence-scrollbar]", Role::Action, 5., 90., 90.)]).is_err());
        assert!(check_targets(&[target("action[other]", Role::Action, 4., 90., 90.)]).is_err());
        let error = check_targets(&[target("member", Role::Member, 24., 24., 2.), target("collapse", Role::Button, 23., 24., 24.), target("thumb", Role::ScrollThumb, 4., 26., 26.)]).unwrap_err();
        assert!(!error.contains("member") && error.contains("collapse") && error.contains("23×24") && error.contains("thumb") && error.contains("4×26"), "{error}");
    }
}

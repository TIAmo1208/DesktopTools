//! 常驻桌面菜单的资源生命周期；消息来源与领域动作仍由宿主解释。

use std::time::Instant;

use super::MenuTarget;
use crate::{
    contracts::settings::ApplicationPreferences,
    native_ui::render::{
        draw::{DrawList, Rect},
        geometry::DpiScale,
        menu::{MenuEntry, MenuState, MenuStyle, child_layout},
        menu_popup::MenuPopup,
        theme,
        ui_params::UiParams,
    },
};

/// 菜单模型和承载它的弹层成对存在；字段顺序让弹层先于模型销毁。
pub(super) struct MenuLayer
{
    pub(super) popup: MenuPopup,
    pub(super) model: MenuState,
}

/// 弹层位置换算与动作使用的源显示器。
pub(super) struct MenuScreen
{
    pub(super) work: Rect,
    pub(super) dpi: DpiScale,
    pub(super) offset_px: (i32, i32),
    pub(super) monitor: Option<String>,
}

type ShowPopup<'a> = dyn FnMut(Rect, DpiScale, (i32, i32), DrawList) -> windows::core::Result<MenuPopup> + 'a;

/// 定时器只决定级联变化，宿主仍按现有顺序重绘与分流。
pub(super) enum Cascade
{
    Open(usize),
    Close,
}

/// 一组一级/二级弹层；字段顺序也保证常驻退出时先销毁 child 再销毁 root。
pub(super) struct MenuSession
{
    pub(super) child: Option<MenuLayer>,
    pub(super) root: MenuLayer,
    pub(super) target: MenuTarget,
    pub(super) screen: MenuScreen,
    pub(super) anchor: (f32, f32),
    pub(super) hover_due: Option<(usize, Instant)>,
}

impl MenuSession
{
    /// 布局和首帧成功才发布一组菜单；失败时目标和所属屏随请求释放。
    pub(super) fn open(entries: Vec<MenuEntry>, target: MenuTarget, screen: MenuScreen, anchor: (f32, f32), prefs: &ApplicationPreferences, show: &mut ShowPopup<'_>) -> Option<Self>
    {
        let style = MenuStyle::default();
        let model = match MenuState::open(entries, anchor, &style, screen.work)
        {
            Ok(model) => model,
            Err(error) =>
            {
                crate::log_warn!("原生常驻：右键菜单布局失败：{error}");
                return None;
            }
        };
        let colors = theme::resolve_for(prefs, theme::ThemeScope::Interface).menu;
        let params = UiParams::load(prefs);
        let list = model.draw_with_params(&style, &colors, &params);
        match show(model.rect(), screen.dpi, screen.offset_px, list)
        {
            Ok(popup) => Some(Self { child: None, root: MenuLayer { popup, model }, target, screen, anchor, hover_due: None }),
            Err(error) =>
            {
                crate::log_warn!("原生常驻：菜单弹层创建失败：{error}");
                None
            }
        }
    }

    /// 父项停满 200ms 才改变级联；已经展开的同一父项不重建。
    pub(super) fn advance(&mut self, now: Instant) -> Option<Cascade>
    {
        let (index, due) = self.hover_due?;
        if now < due
        {
            return None;
        }
        self.hover_due = None;
        if self.root.model.expanded() == Some(index)
        {
            return None;
        }
        Some(
            if self.root.model.entries.get(index).and_then(MenuEntry::children).is_some()
            {
                Cascade::Open(index)
            }
            else
            {
                Cascade::Close
            },
        )
    }

    /// 换父项先销毁旧子层；新子层只有布局与首帧都成功才挂入。
    pub(super) fn open_child(&mut self, index: usize, prefs: &ApplicationPreferences, show: &mut ShowPopup<'_>) -> bool
    {
        self.child = None;
        let root = &self.root.model;
        let Some((row, entries)) = root.row_of(index).zip(root.entries.get(index).and_then(MenuEntry::children))
        else
        {
            return false;
        };
        let entries = entries.to_vec();
        let style = MenuStyle::default();
        let layout = match child_layout(root.rect(), &row, &entries, &style, self.screen.work)
        {
            Ok(layout) => layout,
            Err(error) =>
            {
                crate::log_warn!("原生常驻：二级菜单布局失败：{error}");
                return false;
            }
        };
        let colors = theme::resolve_for(prefs, theme::ThemeScope::Interface).menu;
        let model = MenuState::from_layout(entries, layout);
        let list = model.draw(&style, &colors);
        match show(model.rect(), self.screen.dpi, self.screen.offset_px, list)
        {
            Ok(popup) =>
            {
                self.child = Some(MenuLayer { popup, model });
                self.root.model.set_expanded(Some(index));
                true
            }
            Err(error) =>
            {
                crate::log_warn!("原生常驻：二级菜单弹层创建失败：{error}");
                false
            }
        }
    }

    /// Esc/← 只收二级，保留一级与高亮。
    pub(super) fn close_child(&mut self)
    {
        self.child = None;
        self.hover_due = None;
        self.root.model.set_expanded(None);
    }

    /// 先释放二级，再释放一级；目标、屏幕、锚点和计时一并销毁。
    pub(super) fn close(self) { drop(self); }
}

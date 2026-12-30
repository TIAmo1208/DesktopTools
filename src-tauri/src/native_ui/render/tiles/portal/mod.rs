//! 文件夹门户内容：导航（上一级 / 根目录 / 折叠面包屑）、目录列表与滚动、加载·空·错误状态。
//!
//! 基准是旧 WebView 的 `FolderPortalSurface.tsx` / `FolderPortal.tsx` / `FolderPortal.css`，
//! 逐项数值以 [`docs/design/原生还原契约.md`] 的 `portal.*` 键为准（宽 480×360 内容盒 476×328）：
//! - 内容盒 = 格子内容视口（`.desktop-tile-viewport`：四周内缩 2、标题轨道下 2）；
//! - 门户内边距 1，导航轨道 28；上一级 / 根目录按钮 30×25、图标 16；
//! - 面包屑基准字号 12、节点间距 4、分隔符左右各 4；超过三段的省略号与祖先段同为导航按钮，
//!   点开的层级菜单只列被折叠段，选择后按该实例的导航动作切换；
//! - 滚动内容区内边距 8；列表行高 = 名称行高 + 上下内边距 4×2 + 边框 1×2（13px 时 29），
//!   图标槽 16、名称 13、图标与名称间距 8；
//! - 状态行字号 13、左右外边距 8、上下外边距 28；错误态附「重试」行内动作。
//!
//! 规范未规定、由本实现自定的值标「自定」。条目图标按内容取系统事实：文件夹区分空/非空系统图标，
//! 图片/音视频走 Shell 缩略图，其它文件取路径关联的系统图标；列表与平铺共用同一份缓存。

use super::{
    draw::{Color, DrawCommand, DrawList, Rect, TextAlign},
    text_metrics,
};

#[path = "layout.rs"]
mod geometry;
mod paint;
#[cfg(test)]
mod tests;
pub use geometry::visible_name_rect;
pub use geometry::{CrumbNode, PortalHit, PortalLayout, RowLayout, content_box, hit, layout, layout_with, line_height, row_height};
pub use paint::draw;
pub(in crate::native_ui::render) use paint::draw_with_folder_icon;

/// 唤醒原生桌面常驻消息泵：门户命令线程只写静态队列，编辑窗与刷新仍由常驻线程处理。
pub(crate) fn wake_desktop_pump() { super::resident::wake_pump(); }

/// 导航轨道最低高（`文件夹门户.md`「导航轨道最低 28px」）。
pub const NAV_HEIGHT: f32 = 28.0;
/// 门户内边距（`.folder-portal { padding: 1px }`）。
pub const PORTAL_PADDING: f32 = 1.0;
/// 滚动内容区内边距（`.folder-portal__content { padding: 8px }`）。
pub const CONTENT_PADDING: f32 = 8.0;
/// 导航横向内边距（`.folder-portal__breadcrumb { padding: 2px 4px }`）。
pub const NAV_PADDING_X: f32 = 4.0;
/// 导航按钮尺寸：16 图标 + 左右内边距 6 + 边框 1×2，高 19 行高 + 上下内边距 4 + 边框 2。
pub const NAV_BUTTON_WIDTH: f32 = 30.0;
pub const NAV_BUTTON_HEIGHT: f32 = 25.0;
/// 导航按钮间距（`.folder-portal__breadcrumb { gap: 2px }`）。
pub const NAV_GAP: f32 = 2.0;
/// 面包屑字号（`.folder-portal__breadcrumb ol { font-size: 12px }`）。
pub const CRUMB_FONT: f32 = 12.0;
/// 面包屑行高（浏览器 `normal` 在 12px 下为 17）。
pub const CRUMB_LINE_HEIGHT: f32 = 17.0;
/// 面包屑节点间距（`.folder-portal__breadcrumb ol { padding-left: 4px }`、分隔符左右各 4）。
pub const CRUMB_GAP: f32 = 4.0;
/// 祖先节点按钮的横向内边距（`li button { padding: 0 2px }`）。
pub const CRUMB_BUTTON_PADDING: f32 = 2.0;
/// 列表项图标与名称间距（`.folder-portal__items li { gap: 8px }`）。
pub const ITEM_GAP: f32 = 8.0;
/// 图标槽尺寸（`.folder-portal__icon { width: 16px; height: 16px }`）。
pub const ITEM_ICON: f32 = 16.0;
/// 文件夹图形高（`.folder-portal__icon--folder { height: 12px; margin-top: 3px }`）。
pub const ITEM_FOLDER_HEIGHT: f32 = 12.0;
pub const ITEM_FOLDER_TOP: f32 = 3.0;
/// 列表行内边距（`.folder-portal__items li { padding: 4px 6px }`）。
pub const ITEM_PADDING_X: f32 = 6.0;
pub const ITEM_PADDING_Y: f32 = 4.0;
/// 列表行最小高（`文件夹门户.md`「最小行高 28」）。
pub const ITEM_MIN_HEIGHT: f32 = 28.0;
/// 列表行圆角（`li { border-radius: 3px }`）。
pub const ITEM_RADIUS: f32 = 3.0;
/// 状态行外边距（`.folder-portal__state { margin: 28px 8px }`）。
pub const STATE_MARGIN_Y: f32 = 28.0;
pub const STATE_MARGIN_X: f32 = 8.0;
/// 名称行高系数（浏览器 `normal` 在 13px 下为 19，即 1.4615）。
pub const LINE_HEIGHT_RATIO: f32 = 1.4615;
/// 旧 CSS 的文件夹 / 文件图形底色与描边（不是主题令牌，也不是 Shell 图像）。
const FOLDER_FILL: Color = Color::rgba(0xF5, 0xD6, 0x8A, 0xFF);
const FOLDER_STROKE: Color = Color::rgba(0xE8, 0xBD, 0x62, 0xFF);
const FILE_FILL: Color = Color::rgba(0xF5, 0xF8, 0xF9, 0xFF);
const FILE_STROKE: Color = Color::rgba(0xA7, 0xB5, 0xBB, 0xFF);
/// 接口主题的次要色与错误色（`src/styles/global.css` 的 `--color-muted` / `--color-error`）。
const MUTED_DARK: Color = Color::rgba(0xA9, 0xB2, 0xBB, 0xFF);
const MUTED_LIGHT: Color = Color::rgba(0x68, 0x74, 0x81, 0xFF);
const ERROR_DARK: Color = Color::rgba(0xFD, 0xA2, 0x9B, 0xFF);
const ERROR_LIGHT: Color = Color::rgba(0xB4, 0x23, 0x18, 0xFF);

/// 一次门户读取的状态；错误与空目录必须可区分（旧 UI 的空态与错误态是两条分支）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PortalState
{
    /// 首次读取未返回：只有状态行，没有列表。
    #[default]
    Loading,
    /// 读取完成但没有条目。
    Empty,
    /// 有内容。
    Ready,
    /// 目录不可访问：错误正文 + 重试。
    Error,
}

impl PortalState
{
    /// 单行状态文案；错误态正文单独从 [`PortalView::error`] 取。
    pub fn label(self) -> &'static str
    {
        match self
        {
            Self::Loading => "正在读取目录…",
            Self::Empty => "此文件夹为空",
            Self::Ready | Self::Error => "",
        }
    }
}

/// 一个目录条目的图标事实：绝对路径与修改时间，供系统图标/预览缓存按文件身份取图。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PortalIconFact
{
    /// 条目绝对路径（当前目录 + 名称）。
    pub path: String,
    /// 文件修改时间（秒）；目录内容变化会更新它，作为图标缓存键的一部分。
    pub modified_unix: Option<u64>,
}

/// 一个目录条目（名称 + 是否目录）；排序由目录读取侧保证（目录优先、名称升序）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortalItem
{
    pub name: String,
    pub is_dir: bool,
}

/// 一个面包屑节点：显示名与可导航的绝对路径。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Breadcrumb
{
    pub label: String,
    pub path: String,
}

/// 门户呈现方式：列表（默认）与平铺；只属于会话，不持久化（旧页面同样是本地状态）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PortalViewMode
{
    #[default]
    List,
    Tile,
}

/// 只读的门户视图（会话状态在 [`super::portal_session`]，这里只给绘制与命中共用的一份快照）。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct PortalView
{
    /// 绑定根目录（绝对路径）。
    pub root: String,
    /// 当前浏览目录（绝对路径）。
    pub current: String,
    /// 根 → 当前的面包屑。
    pub breadcrumb: Vec<Breadcrumb>,
    /// 当前目录条目（目录读取侧已排序）。
    pub items: Vec<PortalItem>,
    /// 与 `items` 一一对应的图标事实；列表与平铺都从这里取路径与修改时间。
    pub icon_facts: Vec<PortalIconFact>,
    pub state: PortalState,
    /// 错误正文（仅错误态）。
    pub error: Option<String>,
    /// 当前选中行；不持久化。
    pub selected: Option<usize>,
    /// 当前悬停行；不持久化。
    pub hover: Option<usize>,
    /// 列表 / 平铺；只属于会话，不持久化。
    pub view: PortalViewMode,
}

/// 绘制颜色；调用方从主题与接口主题解析后传入。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PortalStyle
{
    pub text: Color,
    pub accent: Color,
    pub dark: bool,
    /// 列表行的中性选中/发丝边与行顶焦点条（主题 `decoration.*`；默认不启用）。
    pub row: crate::native_ui::render::theme::RowStyle,
}

impl PortalStyle
{
    /// 接口次要色（禁用的「上一级」与分隔符）。
    pub fn muted(&self) -> Color { if self.dark { MUTED_DARK } else { MUTED_LIGHT } }
    /// 错误正文色。
    pub fn error(&self) -> Color { if self.dark { ERROR_DARK } else { ERROR_LIGHT } }
}

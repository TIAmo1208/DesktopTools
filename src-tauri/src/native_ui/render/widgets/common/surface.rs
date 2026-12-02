//! 底色表面：按状态取底色，给出同源命中区。

use crate::native_ui::render::draw::{Color, DrawCommand, Rect};

use super::{Cursor, HitArea, Tagged, WidgetOutput};

/// 表面状态：只决定底色取值，不改变几何。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceState
{
    /// 常态。
    Normal,
    /// 悬停。
    Hover,
    /// 按下。
    Pressed,
}

/// 表面样式：底色与圆角由主题令牌换算后传入。
pub struct SurfaceStyle
{
    /// 常态底色。
    pub fill: Color,
    /// 悬停底色；缺省沿用常态。
    pub hover: Option<Color>,
    /// 按下底色；缺省沿用悬停，再缺省沿用常态。
    pub pressed: Option<Color>,
    /// 圆角（DIP）。
    pub radius: f32,
    /// 描边（线宽 DIP、颜色）；缺省不描边。
    pub border: Option<(f32, Color)>,
    /// 是否参与命中：纯装饰的底带不产生命中区。
    pub interactive: bool,
    /// 命中时的指针提示。
    pub cursor: Cursor,
}

impl SurfaceStyle
{
    /// 只给底色与圆角的最小样式。
    pub fn new(fill: Color, radius: f32) -> Self { Self { fill, hover: None, pressed: None, radius, border: None, interactive: false, cursor: Cursor::Default } }

    /// 让表面可点：产生命中区并给手型光标。
    pub fn interactive(mut self) -> Self
    {
        self.interactive = true;
        self.cursor = Cursor::Hand;
        self
    }

    /// 按状态取底色：按下 > 悬停 > 常态逐级回退。
    fn fill_for(&self, state: SurfaceState) -> Color
    {
        match state
        {
            SurfaceState::Hover => self.hover.unwrap_or(self.fill),
            SurfaceState::Pressed => self.pressed.or(self.hover).unwrap_or(self.fill),
            SurfaceState::Normal => self.fill,
        }
    }
}

/// 画一层底色表面；矩形为空时不产出任何指令与命中区。
pub fn surface(rect: Rect, state: SurfaceState, style: &SurfaceStyle, id: &str) -> WidgetOutput
{
    let rect = rect.normalized();
    let mut commands = Vec::new();
    if rect.width > 0. && rect.height > 0.
    {
        commands.push(Tagged { key: None, command: DrawCommand::FillRoundRect { rect, radius: style.radius.min(rect.width / 2.).min(rect.height / 2.), color: style.fill_for(state) } });
        if let Some((width, color)) = style.border
        {
            commands.push(Tagged { key: None, command: DrawCommand::StrokeRoundRect { rect, radius: style.radius.min(rect.width / 2.).min(rect.height / 2.), width, color } });
        }
    }
    let hits = if style.interactive && !commands.is_empty()
    {
        vec![HitArea { id: id.to_string(), rect, cursor: style.cursor }]
    }
    else
    {
        Vec::new()
    };
    WidgetOutput { commands, hits }
}

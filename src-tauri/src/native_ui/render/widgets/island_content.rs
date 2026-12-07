//! 原生浮岛的胶囊内容层（迁移第 1 步）：锚点、主信息与宽度档位的纯逻辑。
//!
//! 只做「给什么数据、出什么内容」，不建窗口、不绘制、不读偏好、不碰 Win32；绘制与命中留在
//! [`super::island`]，由调用方把本模块的结果翻译成绘制指令。这样迁移期间可以先按纯函数逐条对齐
//! `docs/design/浮岛.md` 的规则并发用例，再接真实窗口。
//!
//! 对齐的条款：
//! - 内容单元：锚点 `28 × 28` 圆形、右侧一行主信息、可选附加项；锚点间距 `12`，胶囊内边距 `8`。
//! - 胶囊最多并排 3 个锚点，第 4 个起折成「＋N」。
//! - 音乐胶囊按播放状态与贴边方向取固定档位（横向播放 `240` / 未播放 `168`，竖向 `176` / `96`），
//!   歌词、换句与滚动都不重设宽度；其余胶囊按内容自然收放，竖向最小 `52`。
//! - 主信息优先级：消息通知 > 音乐（歌词 → 歌名 → 状态） > 空态时钟。
//!   拖放与确认态不在本步范围（需要交互态输入）。

/// 锚点身份：决定图标与语义色。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AnchorKind
{
    /// 消息通知（合并同一枚 bell）。
    Messages,
    /// 音乐（随媒体会话出现与收回）。
    Music,
    /// 插件常驻锚点。
    Plugin(String),
}

/// 一个锚点：身份 + 可选附加项（计数）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Anchor
{
    /// 锚点身份。
    pub kind: AnchorKind,
    /// 附加项：消息计数（`99+` 归一由绘制层处理），音乐与插件为 `None`。
    pub count: Option<u32>,
}

/// 胶囊当前主信息行的来源。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MainLineSource
{
    /// 空态时钟（没有活动锚点时显示 `hh:mm`）。
    Clock,
    /// 音乐：优先歌词，其次歌名。
    Music,
    /// 消息通知的最新正文。
    Messages,
}

/// 主信息行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MainLine
{
    /// 来源，供绘制层选图标与播报文案。
    pub source: MainLineSource,
    /// 单行文本（已按上限截断）。
    pub text: String,
    /// 是否仍在滚动（超长）；本步只记录，不实现滚动。
    pub scrolling: bool,
}

/// 宽度规则：固定档位或按内容自然收放。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum WidthRule
{
    /// 固定档位（音乐胶囊）。
    Fixed(f32),
    /// 自然收放，附带下限（竖向最小 `52`）。
    Natural { min: f32 },
}

/// 音乐输入：只保留决定内容与档位的字段。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MusicInput
{
    /// 是否有活动媒体会话。
    pub session: bool,
    /// 是否正在播放（`false` 为暂停；无会话时忽略）。
    pub playing: bool,
    /// 当前歌词行（有则优先于歌名）。
    pub lyric: Option<String>,
    /// 歌名。
    pub title: Option<String>,
    /// 当前曲目封面（已解码）；只用于锚点与 hover 的图标位，不参与内容与档位计算。
    pub artwork: Option<crate::native_ui::render::draw::ImageRef>,
    /// 锚点圆专用的圆形封面；没有它时锚点回落音符图标。
    pub anchor_artwork: Option<crate::native_ui::render::draw::ImageRef>,
}

/// 消息输入：合并后只留最新正文与计数。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageInput
{
    /// 当前保留的通知条数。
    pub count: u32,
    /// 最新一条正文。
    pub text: Option<String>,
}

/// 胶囊输入：调用方按当前快照填好。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CapsuleInput
{
    /// 当前时间 `hh:mm`（空态用）。
    pub clock: String,
    /// 音乐。
    pub music: MusicInput,
    /// 消息通知。
    pub messages: MessageInput,
    /// 插件常驻锚点（按顺序）。
    pub plugins: Vec<String>,
    /// 锚点插入序：空表示按固定优先级（消息、音乐、插件）排列。
    pub order: Vec<AnchorKind>,
}

/// 胶囊输出。
#[derive(Clone, Debug, PartialEq)]
pub struct CapsuleContent
{
    /// 可见锚点（最多 3 个）。
    pub anchors: Vec<Anchor>,
    /// 折叠进「＋N」的锚点数。
    pub overflow: u32,
    /// 主信息行。
    pub main: MainLine,
    /// 宽度规则。
    pub width: WidthRule,
}

/// 单行文本上限：中文 18 字、英文 36 字符（`docs/design/浮岛.md` 内容设计语言）。
pub const TEXT_LIMIT_CJK: usize = 18;
/// 英文与半角的字符上限。
pub const TEXT_LIMIT_ASCII: usize = 36;

/// 按上限截断单行文本：中文按字计、其余按字符计，超出加省略号。
pub fn truncate_line(text: &str) -> (String, bool)
{
    let trimmed = text.trim();
    if trimmed.is_empty()
    {
        return (String::new(), false);
    }
    // 全角字符（中日韩）与其余字符分别计数：混合文本取两套上限里更紧的那个。
    let mut cjk = 0usize;
    let mut other = 0usize;
    for ch in trimmed.chars()
    {
        if is_wide(ch)
        {
            cjk += 1;
        }
        else
        {
            other += 1;
        }
    }
    if cjk <= TEXT_LIMIT_CJK && other <= TEXT_LIMIT_ASCII
    {
        return (trimmed.to_string(), false);
    }
    // 超出：按比例保留到上限内，优先保证中文预算。
    let mut kept = String::new();
    let mut used_cjk = 0usize;
    let mut used_other = 0usize;
    for ch in trimmed.chars()
    {
        let wide = is_wide(ch);
        if wide
        {
            if used_cjk + 1 > TEXT_LIMIT_CJK
            {
                break;
            }
            used_cjk += 1;
        }
        else
        {
            if used_other + 1 > TEXT_LIMIT_ASCII
            {
                break;
            }
            used_other += 1;
        }
        kept.push(ch);
    }
    kept.push('…');
    (kept, true)
}

/// 是否全角（粗略按常用区间判定，够用于单行截断预算）。
fn is_wide(ch: char) -> bool
{
    matches!(ch as u32,
        0x1100..=0x115F
        | 0x2E80..=0xA4CF
        | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF
        | 0xFE30..=0xFE6F
        | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6
        | 0x20000..=0x3FFFD)
}

/// 音乐胶囊宽度档位（横向/竖向 + 播放中/未播放）。无会话时不设档位。
pub fn music_width(vertical: bool, playing: bool) -> f32
{
    match (vertical, playing)
    {
        (false, true) => 240.0,
        (false, false) => 168.0,
        (true, true) => 176.0,
        (true, false) => 96.0,
    }
}

/// 竖向胶囊最小宽度：内边距 `8 × 2` + 锚点圆 `28` + 间距 `8`。
pub const VERTICAL_MIN_WIDTH: f32 = 52.0;
/// 横向胶囊最小宽度（一个锚点圆加内边距）。
pub const HORIZONTAL_MIN_WIDTH: f32 = 44.0;
/// 胶囊最多并排的锚点数。
pub const MAX_ANCHORS: usize = 3;

/// 当前投影里的锚点，按固定优先级排列（消息、音乐、插件）。
fn present_anchors(input: &CapsuleInput) -> Vec<Anchor>
{
    // 锚点顺序：消息通知在前（抢占前台），音乐其次，插件按输入顺序。
    let mut all: Vec<Anchor> = Vec::new();
    if input.messages.count > 0
    {
        all.push(Anchor { kind: AnchorKind::Messages, count: Some(input.messages.count) });
    }
    if input.music.session
    {
        all.push(Anchor { kind: AnchorKind::Music, count: None });
    }
    for plugin in &input.plugins
    {
        all.push(Anchor { kind: AnchorKind::Plugin(plugin.clone()), count: None });
    }
    all
}

/// 当前投影里的锚点身份。
pub fn present_kinds(input: &CapsuleInput) -> Vec<AnchorKind> { present_anchors(input).into_iter().map(|anchor| anchor.kind).collect() }

/// 锚点插入序：已有项保持相对顺序，新出现的追加到右端，消失的直接移除。
///
/// 对齐旧实现 `islandArrive`：同来源复用原锚点，不同来源按到达顺序追加，
/// 不按功能优先级把新锚点插到最前。
pub fn retain_anchor_order(order: &mut Vec<AnchorKind>, present: &[AnchorKind])
{
    order.retain(|kind| present.contains(kind));
    for kind in present
    {
        if !order.contains(kind)
        {
            order.push(kind.clone());
        }
    }
}

/// 按插入序排列；未登记的项按投影顺序补在后面。
pub fn ordered_anchors(present: &[AnchorKind], order: &[AnchorKind]) -> Vec<AnchorKind>
{
    let mut ordered: Vec<AnchorKind> = order.iter().filter(|kind| present.contains(kind)).cloned().collect();
    let rest: Vec<AnchorKind> = present.iter().filter(|kind| !ordered.contains(kind)).cloned().collect();
    ordered.extend(rest);
    ordered
}

/// 组装胶囊内容。
pub fn capsule(input: &CapsuleInput, vertical: bool) -> CapsuleContent
{
    let mut all = present_anchors(input);
    if !input.order.is_empty()
    {
        // 插入序只重排已有项，不改变各自的计数与身份。
        let present: Vec<AnchorKind> = all.iter().map(|anchor| anchor.kind.clone()).collect();
        all = ordered_anchors(&present, &input.order).into_iter().filter_map(|kind| all.iter().find(|anchor| anchor.kind == kind).cloned()).collect();
    }
    let overflow = all.len().saturating_sub(MAX_ANCHORS) as u32;
    let anchors: Vec<Anchor> = all.iter().take(MAX_ANCHORS).cloned().collect();
    // 主信息：消息通知 > 音乐 > 空态时钟。
    let main = if let Some(text) = input.messages.text.as_deref().map(truncate_line).filter(|(text, _)| !text.is_empty())
    {
        MainLine { source: MainLineSource::Messages, text: text.0, scrolling: text.1 }
    }
    else if input.music.session
    {
        // 音乐长句在固定内容盒内滚动，不能预先截掉后半句。
        let raw = input.music.lyric.as_deref().filter(|text| !text.trim().is_empty()).or(input.music.title.as_deref()).map(str::trim);
        match raw.filter(|text| !text.is_empty())
        {
            Some(text) => MainLine { source: MainLineSource::Music, text: text.to_owned(), scrolling: true },
            None => MainLine { source: MainLineSource::Music, text: if input.music.playing { "正在播放".to_string() } else { "已暂停".to_string() }, scrolling: false },
        }
    }
    else
    {
        MainLine { source: MainLineSource::Clock, text: input.clock.clone(), scrolling: false }
    };
    // 宽度：音乐会话决定固定档位，其余按内容自然收放。
    let width = if input.music.session
    {
        WidthRule::Fixed(music_width(vertical, input.music.playing))
    }
    else
    {
        WidthRule::Natural { min: if vertical { VERTICAL_MIN_WIDTH } else { HORIZONTAL_MIN_WIDTH } }
    };
    CapsuleContent { anchors, overflow, main, width }
}

#[cfg(test)]
mod tests
{
    use super::*;

    /// 没有活动锚点时回到空态时钟，宽度自然收放并有下限。
    #[test]
    fn empty_state_shows_clock()
    {
        let content = capsule(&CapsuleInput { clock: "10:52".into(), ..Default::default() }, false);
        assert!(content.anchors.is_empty());
        assert_eq!(content.main.source, MainLineSource::Clock);
        assert_eq!(content.main.text, "10:52");
        assert_eq!(content.width, WidthRule::Natural { min: HORIZONTAL_MIN_WIDTH });
    }

    /// 音乐胶囊按播放状态与方向取固定档位，且不受歌词长度影响。
    #[test]
    fn music_width_is_fixed_by_state_and_edge()
    {
        let playing = CapsuleInput { music: MusicInput { session: true, playing: true, lyric: Some("歌词".into()), title: Some("歌名".into()), artwork: None, anchor_artwork: None }, ..Default::default() };
        assert_eq!(capsule(&playing, false).width, WidthRule::Fixed(240.0));
        assert_eq!(capsule(&playing, true).width, WidthRule::Fixed(176.0));
        let paused = CapsuleInput { music: MusicInput { session: true, playing: false, lyric: None, title: Some("歌名".into()), artwork: None, anchor_artwork: None }, ..Default::default() };
        assert_eq!(capsule(&paused, false).width, WidthRule::Fixed(168.0));
        assert_eq!(capsule(&paused, true).width, WidthRule::Fixed(96.0));
        // 歌词超长不让宽度变化。
        let long = CapsuleInput { music: MusicInput { session: true, playing: true, lyric: Some("很长的歌词".repeat(20)), title: None, artwork: None, anchor_artwork: None }, ..Default::default() };
        assert_eq!(capsule(&long, false).width, WidthRule::Fixed(240.0));
    }

    /// 主信息优先级：消息通知抢前台，音乐仍保留锚点与播放态。
    #[test]
    fn messages_preempt_main_line_without_dropping_music_anchor()
    {
        let input = CapsuleInput {
            clock: "10:52".into(),
            music: MusicInput { session: true, playing: true, lyric: Some("歌词行".into()), title: Some("歌名".into()), artwork: None, anchor_artwork: None },
            messages: MessageInput { count: 3, text: Some("新通知".into()) },
            ..Default::default()
        };
        let content = capsule(&input, false);
        assert_eq!(content.main.source, MainLineSource::Messages);
        assert_eq!(content.main.text, "新通知");
        assert_eq!(content.anchors.len(), 2);
        assert_eq!(content.anchors[0].kind, AnchorKind::Messages);
        assert_eq!(content.anchors[0].count, Some(3));
        assert_eq!(content.anchors[1].kind, AnchorKind::Music);
        // 宽度仍由音乐会话决定。
        assert_eq!(content.width, WidthRule::Fixed(240.0));
    }

    /// 音乐缺歌词时回落歌名，缺歌名时回落播放状态。
    #[test]
    fn music_falls_back_to_title_then_state()
    {
        let with_title = CapsuleInput { music: MusicInput { session: true, playing: false, title: Some("歌名".into()), ..Default::default() }, ..Default::default() };
        assert_eq!(capsule(&with_title, false).main.text, "歌名");
        let bare = CapsuleInput { music: MusicInput { session: true, playing: true, ..Default::default() }, ..Default::default() };
        assert_eq!(capsule(&bare, false).main.text, "正在播放");
        let paused = CapsuleInput { music: MusicInput { session: true, playing: false, ..Default::default() }, ..Default::default() };
        assert_eq!(capsule(&paused, false).main.text, "已暂停");
    }

    /// 锚点最多并排 3 个，其余折成「＋N」。
    #[test]
    fn anchors_fold_beyond_three()
    {
        let input = CapsuleInput { plugins: vec!["a".into(), "b".into(), "c".into(), "d".into()], ..Default::default() };
        let content = capsule(&input, false);
        assert_eq!(content.anchors.len(), MAX_ANCHORS);
        assert_eq!(content.overflow, 1);
    }

    /// 新锚点追加到右端：已在的锚点保持相对顺序，消失的从插入序移除。
    #[test]
    fn new_anchors_append_to_the_right_end()
    {
        let mut order = Vec::new();
        let with_music = CapsuleInput { music: MusicInput { session: true, ..Default::default() }, ..Default::default() };
        retain_anchor_order(&mut order, &present_kinds(&with_music));
        let both = CapsuleInput { messages: MessageInput { count: 2, text: Some("新消息".into()) }, music: MusicInput { session: true, ..Default::default() }, ..Default::default() };
        retain_anchor_order(&mut order, &present_kinds(&both));
        assert_eq!(order, [AnchorKind::Music, AnchorKind::Messages]);
        let mut ordered = both.clone();
        ordered.order = order.clone();
        assert_eq!(capsule(&ordered, false).anchors.iter().map(|anchor| anchor.kind.clone()).collect::<Vec<_>>(), [AnchorKind::Music, AnchorKind::Messages]);
        // 消息锚点消失后插入序同步收缩，再出现时回到右端。
        retain_anchor_order(&mut order, &present_kinds(&with_music));
        assert_eq!(order, [AnchorKind::Music]);
        retain_anchor_order(&mut order, &present_kinds(&both));
        assert_eq!(order, [AnchorKind::Music, AnchorKind::Messages]);
        // 未提供插入序时仍按固定优先级排列。
        assert_eq!(capsule(&both, false).anchors[0].kind, AnchorKind::Messages);
    }

    /// 单行截断：中文按 18 字、英文按 36 字符，超出加省略号并标记滚动。
    #[test]
    fn truncation_uses_cjk_and_ascii_budgets()
    {
        // 恰好 18 个中文字：不截断。
        let exact: String = "浮岛胶囊主信息行内容".chars().cycle().take(TEXT_LIMIT_CJK).collect();
        assert_eq!(exact.chars().count(), 18);
        assert_eq!(truncate_line(&exact), (exact.clone(), false));
        // 第 19 个字触发截断：保留 18 字加省略号。
        let long = format!("{exact}多");
        let (cut, scrolling) = truncate_line(&long);
        assert!(scrolling);
        assert!(cut.ends_with('…'));
        assert_eq!(cut.chars().count(), TEXT_LIMIT_CJK + 1);
        // 英文按字符计：36 不截断、37 截断。
        let ascii = "a".repeat(TEXT_LIMIT_ASCII);
        assert_eq!(truncate_line(&ascii), (ascii.clone(), false));
        assert!(truncate_line(&"a".repeat(TEXT_LIMIT_ASCII + 1)).1);
        // 空白按空内容处理，不产生省略号。
        assert_eq!(truncate_line("   "), (String::new(), false));
    }
}

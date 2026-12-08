//! 浮岛本地消息与插件摘要的唯一运行期所有者。
//!
//! 原生 Toast 仍由 `ToastManager` 持有；本模块只持有没有其它业务所有者的插件消息与
//! 插件同帧摘要。调用方通过既有事件喂入，不轮询、不落盘；变化时只唤醒可见浮岛重绘。

use std::{collections::{HashMap, VecDeque}, sync::Arc};

use crate::contracts::{IslandMessageKind, IslandPluginMessage};

pub(crate) const CONTENT_MS: u64 = 5_000;
pub(crate) const ANCHOR_MS: u64 = 30_000;
const MESSAGE_LIMIT: usize = 64;
const SUMMARY_LIMIT: usize = 40;

/// 插件消息在统一消息锚点里的视觉语义。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NoticeTone
{
    Info,
    Waiting,
    Done,
    Error,
}

/// 一条可与 Toast 投影合并的本地消息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PluginNotice
{
    pub key: String,
    /// 本轮消息的稳定动作身份；同 key 被替换后旧按压不能打开新的目标。
    pub action_id: u64,
    pub component_id: String,
    pub text: String,
    pub received_at_ms: u64,
    pub tone: NoticeTone,
    pub uri: Option<String>,
    pub content_visible: bool,
}

impl PluginNotice
{
    pub(super) fn expires_at(&self) -> Option<u64>
    {
        (!matches!(self.tone, NoticeTone::Waiting | NoticeTone::Error)).then(|| self.received_at_ms.saturating_add(CONTENT_MS.max(ANCHOR_MS)))
    }
}

/// 插件显式摘要：`Hidden` 与从未投递必须区分，避免错误回落清单名。
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum PluginSummaryState
{
    Hidden,
    Visible
    {
        text: String,
        status: Option<String>,
        uri: Option<String>,
    },
}

/// 本地消息与摘要的单一所有者。`wake` 只要求可见窗口重绘，不执行 HWND 操作。
pub(crate) struct IslandMessages
{
    notices: VecDeque<PluginNotice>,
    next_action_id: u64,
    summaries: HashMap<String, PluginSummaryState>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

impl IslandMessages
{
    pub fn new(wake: impl Fn() + Send + Sync + 'static) -> Self { Self { notices: VecDeque::new(), next_action_id: 0, summaries: HashMap::new(), wake: Arc::new(wake) } }

    /// 只在浮岛真实可运行时接收；隐藏、锁屏、全屏隐藏期间直接丢弃，不在恢复时补播。
    pub fn receive(&mut self, message: IslandPluginMessage, visible: bool) -> Result<bool, String>
    {
        if !visible
        {
            return Ok(false);
        }
        let source = single_line(&message.source, 128).ok_or("插件消息来源无效")?;
        if !valid_plugin_id(&source)
        {
            return Err("插件消息来源无效".into());
        }
        let local_key = single_line(&message.key, 128).ok_or("插件消息身份无效")?;
        let text = single_line(&message.text, 200).ok_or("插件消息正文无效")?;
        let received_at_ms = u64::try_from(message.unix_millis).map_err(|_| "插件消息时间无效")?;
        let uri = message.uri.as_deref().map(safe_uri).transpose()?;
        let key = format!("plugin:{source}:{local_key}");
        let tone = match message.kind
        {
            IslandMessageKind::Info => NoticeTone::Info,
            IslandMessageKind::Waiting => NoticeTone::Waiting,
            IslandMessageKind::Done => NoticeTone::Done,
            IslandMessageKind::Error => NoticeTone::Error,
        };
        let old = self.notices.iter().find(|notice| notice.key == key);
        let mut next = PluginNotice { key: key.clone(), action_id: old.map_or(0, |notice| notice.action_id), component_id: source, text, received_at_ms, tone, uri, content_visible: true };
        if old == Some(&next) { return Ok(false); }
        self.next_action_id += 1;
        next.action_id = self.next_action_id;
        self.notices.retain(|notice| notice.key != key);
        self.notices.push_back(next);
        while self.notices.len() > MESSAGE_LIMIT
        {
            self.notices.pop_front();
        }
        (self.wake)();
        Ok(true)
    }

    /// 常态清理过期项；hover/展开阅读期间只更新正文期，不抽走已显示条目。
    pub fn view(&mut self, now_ms: u64, reading: bool) -> Vec<PluginNotice>
    {
        if !reading
        {
            self.notices.retain(|notice| notice.expires_at().is_none_or(|deadline| now_ms < deadline));
        }
        let mut notices = self.notices.iter().cloned().collect::<Vec<_>>();
        notices.sort_by_key(|notice| std::cmp::Reverse((notice.received_at_ms, notice.key.clone())));
        for notice in &mut notices
        {
            notice.content_visible = now_ms < notice.received_at_ms.saturating_add(CONTENT_MS);
        }
        notices
    }

    /// 常态下一次需要重绘的时刻：正文收起或普通条目到期，取最近一项。
    pub fn next_deadline(&self, now_ms: u64, reading: bool) -> Option<u64>
    {
        if reading
        {
            return None;
        }
        self.notices
            .iter()
            .flat_map(|notice| [Some(notice.received_at_ms.saturating_add(CONTENT_MS)), notice.expires_at()])
            .flatten()
            .filter(|deadline| *deadline > now_ms)
            .min()
    }

    /// 关闭只移除插件本地条目，不调用 Toast 或系统通知中心。
    pub fn dismiss(&mut self, key: &str) -> bool
    {
        let before = self.notices.len();
        self.notices.retain(|notice| notice.key != key);
        let changed = self.notices.len() != before;
        if changed
        {
            (self.wake)();
        }
        changed
    }

    /// 导航前再次返回已校验 URI；不存在、已关闭或只读条目均不给动作目标。
    pub fn navigation(&self, key: &str) -> Option<(&str, &str)>
    {
        self.notices.iter().find(|notice| notice.key == key).and_then(|notice| notice.uri.as_deref().map(|uri| (notice.component_id.as_str(), uri)))
    }

    /// 更新插件同帧摘要。`None` 表示显式隐藏；从未调用的插件不进入此表并回落清单名。
    pub fn summary(&mut self, component_id: &str, text: Option<&str>, status: Option<&str>, uri: Option<&str>) -> Result<bool, String>
    {
        let component_id = single_line(component_id, 128).filter(|id| valid_plugin_id(id)).ok_or("插件摘要来源无效")?;
        let normalized = text.map(normalize_line);
        let next = match normalized.as_deref()
        {
            None | Some("") => PluginSummaryState::Hidden,
            Some(text) if text.chars().count() <= SUMMARY_LIMIT => PluginSummaryState::Visible {
                text: text.to_string(),
                status: status.and_then(|value| single_line(value, 32)),
                uri: uri.map(safe_uri).transpose()?,
            },
            Some(_) => return Err("插件摘要正文无效".into()),
        };
        if self.summaries.get(&component_id) == Some(&next)
        {
            return Ok(false);
        }
        self.summaries.insert(component_id, next);
        (self.wake)();
        Ok(true)
    }

    pub fn summary_for(&self, component_id: &str) -> Option<&PluginSummaryState> { self.summaries.get(component_id) }

    /// 当前可见摘要身份；投影刷新后用于清掉已停用或卸载的插件。
    pub fn summary_ids(&self) -> impl Iterator<Item = &str> { self.summaries.keys().map(String::as_str) }

    /// 卡片停用/卸载时移除摘要；恢复后由插件重新发布现状，不复用旧摘要。
    pub fn retain_summaries<'a>(&mut self, visible: impl IntoIterator<Item = &'a str>) -> bool
    {
        let visible = visible.into_iter().collect::<std::collections::HashSet<_>>();
        let before = self.summaries.len();
        self.summaries.retain(|id, _| visible.contains(id.as_str()));
        let changed = before != self.summaries.len();
        if changed
        {
            (self.wake)();
        }
        changed
    }

    /// 浮岛整体隐藏时摘要和本地消息都卸载，恢复只接受新的插件现状与投递。
    pub fn clear_hidden(&mut self) -> bool
    {
        let changed = !self.notices.is_empty() || !self.summaries.is_empty();
        self.notices.clear();
        self.summaries.clear();
        if changed
        {
            (self.wake)();
        }
        changed
    }
}

fn normalize_line(value: &str) -> String
{
    value
        .chars()
        .map(|character| if character.is_control() { ' ' } else { character })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn single_line(value: &str, limit: usize) -> Option<String>
{
    let text = normalize_line(value);
    (!text.is_empty() && text.chars().count() <= limit).then_some(text)
}

fn valid_plugin_id(value: &str) -> bool
{
    value.len() > "plugin.".len() && value.starts_with("plugin.") && value.chars().all(|character| character.is_ascii_alphanumeric() || matches!(character, '.' | '-'))
}

fn safe_uri(value: &str) -> Result<String, String>
{
    let value = value.trim();
    if value.is_empty() || value.chars().count() > 512 || value.chars().any(char::is_control)
    {
        return Err("插件消息导航地址无效".into());
    }
    let scheme = value.split_once(':').map(|part| part.0).unwrap_or_default();
    if !scheme.eq_ignore_ascii_case("dsh") && !scheme.eq_ignore_ascii_case("https")
    {
        return Err("插件消息导航地址无效".into());
    }
    Ok(value.to_string())
}

#[cfg(test)]
mod tests
{
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn message(source: &str, key: &str, kind: IslandMessageKind, text: &str, at: i64, uri: Option<&str>) -> IslandPluginMessage
    {
        IslandPluginMessage { source: source.into(), key: key.into(), kind, text: text.into(), unix_millis: at, uri: uri.map(str::to_string) }
    }

    #[test]
    fn deduplicates_by_source_and_key_but_keeps_cross_plugin_keys()
    {
        let wakes = Arc::new(AtomicUsize::new(0));
        let count = wakes.clone();
        let mut store = IslandMessages::new(move || { count.fetch_add(1, Ordering::Relaxed); });
        store.receive(message("plugin.a", "same", IslandMessageKind::Waiting, "旧", 100, None), true).unwrap();
        store.receive(message("plugin.b", "same", IslandMessageKind::Info, "另一插件", 200, None), true).unwrap();
        store.receive(message("plugin.a", "same", IslandMessageKind::Done, "新", 300, None), true).unwrap();
        let view = store.view(301, false);
        assert_eq!(view.len(), 2);
        assert_eq!(view[0].text, "新");
        assert_eq!(view[1].component_id, "plugin.b");
        assert_eq!(wakes.load(Ordering::Relaxed), 3);
    }

    #[test]
    fn hidden_policy_discards_without_replay_and_clear_removes_summaries()
    {
        let mut store = IslandMessages::new(|| {});
        assert!(!store.receive(message("plugin.a", "k", IslandMessageKind::Info, "隐藏到达", 1, None), false).unwrap());
        assert!(store.view(1, false).is_empty());
        store.summary("plugin.a", Some("已连接"), None, None).unwrap();
        assert!(store.clear_hidden());
        assert!(store.summary_for("plugin.a").is_none());
    }

    #[test]
    fn deadlines_keep_waiting_and_error_but_reading_holds_normal_items()
    {
        let mut store = IslandMessages::new(|| {});
        store.receive(message("plugin.a", "done", IslandMessageKind::Done, "完成", 1_000, None), true).unwrap();
        store.receive(message("plugin.a", "wait", IslandMessageKind::Waiting, "待确认", 1_000, None), true).unwrap();
        assert_eq!(store.next_deadline(1_000, false), Some(1_000 + CONTENT_MS));
        assert_eq!(store.view(1_000 + ANCHOR_MS + 1, true).len(), 2, "阅读时不抽走");
        let view = store.view(1_000 + ANCHOR_MS + 1, false);
        assert_eq!(view.len(), 1);
        assert_eq!(view[0].tone, NoticeTone::Waiting);
        assert!(!view[0].content_visible);
    }

    #[test]
    fn dismiss_uri_and_input_validation_fail_closed()
    {
        let mut store = IslandMessages::new(|| {});
        store.receive(message("plugin.a", "k", IslandMessageKind::Info, "正文\n一行", 1, Some("dsh://open")), true).unwrap();
        assert_eq!(store.navigation("plugin:plugin.a:k"), Some(("plugin.a", "dsh://open")));
        assert!(store.dismiss("plugin:plugin.a:k"));
        assert!(store.navigation("plugin:plugin.a:k").is_none());
        for uri in ["file:///secret", "http://example.com", "dsh:/\u{0085}bad"]
        {
            assert!(store.receive(message("plugin.a", "bad", IslandMessageKind::Info, "x", 1, Some(uri)), true).is_err());
        }
        assert!(store.receive(message("official.bad", "k", IslandMessageKind::Info, "x", 1, None), true).is_err());
        assert!(store.receive(message("plugin.a", "k", IslandMessageKind::Info, &"x".repeat(201), 1, None), true).is_err());
    }

    #[test]
    fn summary_distinguishes_hidden_from_fallback_and_prunes_disabled_plugins()
    {
        let mut store = IslandMessages::new(|| {});
        assert!(store.summary_for("plugin.a").is_none(), "从未调用时由投影回落清单名");
        store.summary("plugin.a", Some(" \n\u{0007} "), None, None).unwrap();
        assert_eq!(store.summary_for("plugin.a"), Some(&PluginSummaryState::Hidden));
        store.summary("plugin.b", Some(" 已连接\n 3 项待决 "), Some("pending"), Some("https://example.com")).unwrap();
        assert!(matches!(store.summary_for("plugin.b"), Some(PluginSummaryState::Visible { text, .. }) if text == "已连接 3 项待决"));
        assert!(store.retain_summaries(["plugin.b"]));
        assert!(store.summary_for("plugin.a").is_none());
    }
}

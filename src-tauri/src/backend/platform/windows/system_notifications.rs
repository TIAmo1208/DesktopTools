//! 系统通知监听：读取当前用户的现代 Toast 通知，映射为消息通道的只读条目。
//! 只做读取与身份归一，不写系统通知中心；权限、轮询与合并由应用层驱动。
use windows::Foundation::DateTime;
use windows::Storage::Streams::{DataReader, RandomAccessStreamReference};
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};

/// 一条系统通知的只读投影；字段与消息通道的只读条目一一对应。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemNotification
{
    pub key: String,              // 应用身份与系统通知 Id 组成的稳定身份。
    pub source: String,           // 应用显示名。
    pub content: String,          // 标题与正文合并后的文本。
    pub received_at_ms: u64,      // 系统通知创建时刻的墙钟毫秒。
    pub icon_url: Option<String>, // 来源应用图标数据 URL（优先应用自己的高分辨率图标，其次通知自带 Logo）。
}

/// 读取当前通知中心里的 Toast 通知；调用方只在已授权时使用。
pub fn read() -> Result<Vec<SystemNotification>, String>
{
    let listener = UserNotificationListener::Current().map_err(|error| error.to_string())?;
    let operation = listener.GetNotificationsAsync(NotificationKinds::Toast).map_err(|error| error.to_string())?;
    let notifications = wait(&operation)?;
    let mut result = Vec::new(); // 逐条容错：单条读取失败不影响其余通知。
    for notification in notifications
    {
        if let Some(mapped) = map_notification(&notification)
        {
            result.push(mapped);
        }
    }
    Ok(result)
}

/// 请求通知监听授权；未授权或拒绝返回 false，不当作错误反复重试。
pub fn request_access() -> Result<bool, String>
{
    let listener = UserNotificationListener::Current().map_err(|error| error.to_string())?;
    if let Ok(UserNotificationListenerAccessStatus::Allowed) = listener.GetAccessStatus()
    {
        return Ok(true);
    }
    let operation = listener.RequestAccessAsync().map_err(|error| error.to_string())?;
    let status = wait(&operation)?;
    Ok(status == UserNotificationListenerAccessStatus::Allowed)
}

/// 等待 WinRT 异步操作完成；调用方是专用监听线程，阻塞不影响界面。
fn wait<T>(operation: &windows_future::IAsyncOperation<T>) -> Result<T, String>
where
    T: windows::core::RuntimeType,
{
    operation.get().map_err(|error| error.to_string())
}

/// 映射单条系统通知；缺应用名、缺文本或身份无效的条目直接跳过。
fn map_notification(notification: &UserNotification) -> Option<SystemNotification>
{
    let id = notification.Id().ok()?;
    let app = notification.AppInfo().ok()?;
    // AUMID 只用于稳定身份与「启动来源应用」；读取失败或空串都视为不可激活。
    let app_user_model_id = app.AppUserModelId().ok().and_then(|value| app_identity(&value.to_string()));
    let display = app.DisplayInfo().ok()?;
    let source = display.DisplayName().map(|value| value.to_string()).unwrap_or_default();
    if source.trim().is_empty()
    {
        return None;
    }
    let content = read_text(notification)?;
    let received_at_ms = notification.CreationTime().ok().map(datetime_to_unix_ms).unwrap_or_else(now_ms);
    let logo = display.GetLogo(windows::Foundation::Size { Width: 64.0, Height: 64.0 }).ok();
    // 优先问来源应用自己要图标；通知自带的 Logo 是应用嵌在通知里的小图，降到回落。
    let icon_url = app_user_model_id.as_deref().and_then(app_icon_url).or_else(|| logo.as_ref().and_then(read_logo));
    // 身份格式由本模块定义：`AUMID#通知Id`；投影侧用 `aumid_from_key` 取回，不另存一份。
    let key = format!("{}#{id}", app_user_model_id.as_deref().unwrap_or_default());
    // [#74] 图标回退诊断：图标位显示铃铛时，要先分清是没拿到 Logo 流、签名不在白名单，还是解码失败。
    // 探针身份用「AUMID | 来源 | Id」：空 AUMID 时通知 key 只剩 `#<id>`，不同应用的同号通知会撞在一起，
    // 拿来去重就会漏探；这个身份只给探针用，不进通知 key 的契约。
    // 通知中心每秒轮询，同一条缺图标的通知只探一次；DEBUG 级才落盘。
    if icon_url.is_none()
        && probe_wanted()
        && probe_once(&format!("{}|{}|{}", app_user_model_id.as_deref().unwrap_or_default(), source, id))
    {
        let probe = logo.as_ref().map_or_else(|| "无 Logo 引用".to_string(), probe_logo);
        crate::log_debug!("系统通知：图标缺失 源={source} 探测={probe}");
    }
    Some(SystemNotification { key, source, content, received_at_ms, icon_url })
}

/// 诊断开关是否打开：探针只在 `DESKTOP_TOOLS_LOG_DEBUG` 打开时才有意义，
/// 否则读 Logo 流这笔 I/O 只是白花（探出来的东西没人能看见）。
fn probe_wanted() -> bool
{
    static WANTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *WANTED.get_or_init(|| std::env::var_os("DESKTOP_TOOLS_LOG_DEBUG").is_some())
}

/// 这条通知身份是否第一次被探测：轮询每秒调用一次，同一来源不必反复开流。
fn probe_once(key: &str) -> bool
{
    static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
    let mut seen = SEEN.lock().unwrap_or_else(|error| error.into_inner());
    if seen.iter().any(|stored| stored == key)
    {
        return false;
    }
    // 满了整批清空再记：通知中心一次最多几十条，淘汰单条会让超出的那批每轮都重探。
    if seen.len() >= 64
    {
        seen.clear();
    }
    seen.push(key.to_string());
    true
}

/// AUMID 归一：去掉首尾空白，空串视为没有身份，不拿显示名补位。
fn app_identity(value: &str) -> Option<String>
{
    let value = value.trim();
    (!value.is_empty()).then(|| value.to_string())
}

/// 从稳定身份 `AUMID#通知Id` 取回来源 AUMID。
///
/// AUMID 自身允许含 `#`，所以只按最后一个 `#` 分界，并要求后缀是数字通知 Id；
/// 空 AUMID 或不是本模块写出的 key 都返回 `None`，不回退显示名或正文。
pub(crate) fn aumid_from_key(key: &str) -> Option<&str>
{
    let (aumid, id) = key.rsplit_once('#')?;
    (!aumid.is_empty() && id.parse::<u32>().is_ok()).then_some(aumid)
}

/// 标题与正文都来自 ToastGeneric 的文本元素；按显示顺序用分隔点串成一行。
fn read_text(notification: &UserNotification) -> Option<String>
{
    let visual = notification.Notification().ok()?.Visual().ok()?;
    let binding = visual.GetBinding(&KnownNotificationBindings::ToastGeneric().ok()?).ok()?;
    let texts = binding.GetTextElements().ok()?;
    let mut parts = Vec::new();
    for text in texts
    {
        let value = text.Text().map(|value| value.to_string()).unwrap_or_default();
        if !value.trim().is_empty()
        {
            parts.push(value);
        }
    }
    if parts.is_empty()
    {
        return None;
    }
    Some(parts.join(" · "))
}

/// 来源应用自己的图标（数据 URL）：按 AUMID 到 Shell 的 `shell:AppsFolder` 命名空间取 64 像素版本。
///
/// 通知自带的 `Logo` 是应用嵌在通知里的小图（常见 16–32 像素），放大到图标位必然发虚；
/// 改问应用本身，拿到原生 64 像素的图标再送去遮罩才有意义。解析不到返回 `None`，由调用方回落 Logo。
fn app_icon_url(app_user_model_id: &str) -> Option<String>
{
    // 通知中心每 2 秒轮询一次：同一 AUMID 只解析一次，命中过与失败过都记下来。
    static CACHE: std::sync::Mutex<Vec<(String, Option<String>)>> = std::sync::Mutex::new(Vec::new());
    let mut cache = CACHE.lock().unwrap_or_else(|error| error.into_inner());
    if let Some((_, icon)) = cache.iter().find(|(stored, _)| stored == app_user_model_id)
    {
        return icon.clone();
    }
    // 虚拟项不需要文件系统路径，问 Shell 要应用清单里那张图标；64 像素正好对上圆形羽化的上限。
    let icon = crate::backend::platform::windows::shell_image::extract_store_icon(&format!("shell:AppsFolder\\{app_user_model_id}"), 64).map(|image| image.data_url);
    if cache.len() >= 32
    {
        cache.clear(); // 满了整批丢弃重来：常见同时只有几个来源应用。
    }
    cache.push((app_user_model_id.to_string(), icon.clone()));
    icon
}

/// 应用 Logo 转数据 URL；尺寸与格式不合格时退回没有 Logo 的条目。
fn read_logo(reference: &RandomAccessStreamReference) -> Option<String>
{
    let stream = wait(&reference.OpenReadAsync().ok()?).ok()?;
    let size = stream.Size().ok()?;
    if size == 0 || size > 512 * 1024
    {
        return None;
    }
    let reader = DataReader::CreateDataReader(&stream).ok()?;
    wait(&reader.LoadAsync(size as u32).ok()?).ok()?;
    let mut bytes = vec![0; size as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    let mime = artwork_mime(&bytes)?;
    Some(format!("data:{mime};base64,{}", base64::Engine::encode(&base64::engine::general_purpose::STANDARD, bytes)))
}

/// 图标缺失时的诊断探针：读流大小与前 8 字节签名，判断是没拿到 Logo、格式不认识还是解码失败。
fn probe_logo(reference: &RandomAccessStreamReference) -> String
{
    let Some(stream) = reference.OpenReadAsync().ok().and_then(|operation| wait(&operation).ok()) else { return "打开失败".into() };
    let size = stream.Size().unwrap_or(0);
    let Ok(reader) = DataReader::CreateDataReader(&stream) else { return format!("大小={size} 读取器失败") };
    let head = size.min(8) as u32;
    let load = if head == 0 { None } else { reader.LoadAsync(head).ok() };
    if !matches!(&load, Some(operation) if wait(operation).is_ok())
    {
        return format!("大小={size} 空或读取失败");
    }
    let mut bytes = vec![0u8; head as usize];
    if reader.ReadBytes(&mut bytes).is_err()
    {
        return format!("大小={size} 读取失败");
    }
    format!("大小={size} 签名={}", bytes.iter().map(|byte| format!("{byte:02X}")).collect::<String>())
}

/// 只接受已支持的栅格图片签名，避免把未知字节塞进页面。
fn artwork_mime(bytes: &[u8]) -> Option<&'static str>
{
    if bytes.starts_with(&[0xff, 0xd8, 0xff])
    {
        Some("image/jpeg")
    }
    else if bytes.starts_with(b"\x89PNG\r\n\x1a\n")
    {
        Some("image/png")
    }
    else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a")
    {
        Some("image/gif")
    }
    else if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP")
    {
        Some("image/webp")
    }
    else if bytes.starts_with(b"BM")
    {
        Some("image/bmp")
    }
    else
    {
        None
    }
}

/// WinRT DateTime 以 1601 起的 100ns 为单位，换算成 Unix 毫秒。
fn datetime_to_unix_ms(value: DateTime) -> u64
{
    let ticks = value.UniversalTime as i128;
    const EPOCH_DIFFERENCE_TICKS: i128 = 116_444_736_000_000_000; // 1601-01-01 到 1970-01-01。
    let milliseconds = (ticks - EPOCH_DIFFERENCE_TICKS) / 10_000;
    u64::try_from(milliseconds.max(0)).unwrap_or(0)
}

/// 创建时刻缺失时的回落：用当前墙钟。
fn now_ms() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis() as u64 }

#[cfg(test)]
mod tests
{
    use super::*;

    /// 只有真实 AUMID 才进入来源身份；空串不能回退成显示名。
    #[test]
    fn app_identity_keeps_only_a_real_aumid()
    {
        assert_eq!(app_identity(" Microsoft.WindowsCalculator_8wekyb3d8bbwe!App "), Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".into()));
        assert_eq!(app_identity(""), None);
        assert_eq!(app_identity("   "), None);
    }

    /// 稳定 key 能原样取回 AUMID：AUMID 自身含 `#` 也不截断，空身份与非法后缀都拒绝。
    #[test]
    fn stable_key_round_trips_the_aumid()
    {
        assert_eq!(aumid_from_key("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App#42"), Some("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"));
        assert_eq!(aumid_from_key("App#Vendor#42"), Some("App#Vendor"));
        assert_eq!(aumid_from_key("#42"), None, "空 AUMID 不能当成身份");
        assert_eq!(aumid_from_key("Microsoft.X!App#not-a-number"), None);
        assert_eq!(aumid_from_key("没有分隔符"), None);
    }

    /// 认不出的 AUMID 不能编造图标：解析失败返回 `None`，调用方才回落到通知自带 Logo。
    #[test]
    fn unknown_aumid_has_no_app_icon()
    {
        assert_eq!(app_icon_url("desktop-tools.invalid!None"), None);
        assert_eq!(app_icon_url("desktop-tools.invalid!None"), None, "失败结果同样缓存，不反复问 Shell");
    }

}

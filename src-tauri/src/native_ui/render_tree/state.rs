//! `[state]`：宿主按清单声明取插件的只读状态，作为 `input.snapshot` 注入。
//!
//! 两种取数方式（ADR-0054）：`request` 由宿主主动请求（设置取端点 → 无凭据健康检查核对身份 → 携凭据取状态）；
//! `listen` 由宿主监听本机端口，把最近一条通过校验的推送交给插件（AstrBot 的推送链路）。
//! 任一步失败都不注入（插件侧仍是 `undefined` 的等待态），原因交回调用方记日志。
//! 传输规则复用 loopback 的同一份出站实现（禁代理、禁重定向、限超时与响应大小），不另写一套。

use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;

use crate::backend::features::component_runtime::loopback::{ChannelCredential, normalize_base_url, outbound_request, read_credential};
use crate::contracts::{LoopbackResponse, PLUGIN_CREDENTIAL_NAMESPACE};
use crate::native_ui::render_tree::manifest::{StateCredential, StateMode, StateSource};

/// 推送请求头与请求体的读取上限：与 loopback 入站缓冲同一量级。
const HEADER_LIMIT: usize = 16 * 1024;
const BODY_LIMIT: usize = 1024 * 1024;
/// 单条入站连接的超时。
const CONNECTION_TIMEOUT: Duration = Duration::from_secs(5);

/// 按清单声明取一轮只读状态。
///
/// - 插件没有设置对象且是 `request` 方式：返回 `None`（未配置不算错误）。
/// - `listen` 方式没有收到过推送：返回 `None`（还没有数据）。
/// - 端点或身份字段缺失、身份不一致、非 2xx、非 JSON 对象、端口占用、凭据缺失：返回带原因的错误。
pub fn pull(source: &StateSource, plugin_id: &str, settings: Option<&Value>) -> Result<Option<Value>, String> { pull_with(source, plugin_id, settings, &|target| read_credential(target).map_err(|error| error.message)) }

/// 实际实现：凭据读取作参数，单测据此注入而不碰真实凭据存储。
pub(super) fn pull_with(source: &StateSource, plugin_id: &str, settings: Option<&Value>, read_secret: &dyn Fn(&str) -> Result<String, String>) -> Result<Option<Value>, String>
{
    match &source.mode
    {
        StateMode::Request { url_setting, identity_key, health_path, path } => pull_request(source, plugin_id, settings, read_secret, url_setting, identity_key, health_path, path),
        StateMode::Listen { port } => pull_listen(source, plugin_id, read_secret, *port),
    }
}

/// 主动请求方式：设置取端点与身份 → 健康检查核对 → 携凭据取状态。
fn pull_request(source: &StateSource, plugin_id: &str, settings: Option<&Value>, read_secret: &dyn Fn(&str) -> Result<String, String>, url_setting: &str, identity_key: &str, health_path: &str, path: &str) -> Result<Option<Value>, String>
{
    let Some(settings) = settings
    else
    {
        return Ok(None);
    };
    let base_url = settings.get(url_setting).and_then(Value::as_str).map(str::trim).filter(|value| !value.is_empty()).ok_or_else(|| format!("插件设置缺少 {url_setting}"))?;
    let base_url = normalize_base_url(base_url).map_err(|error| error.message)?;
    let expected_identity = settings.get(identity_key).and_then(Value::as_str).map(str::trim).filter(|value| !value.is_empty()).ok_or_else(|| format!("插件设置缺少 {identity_key}"))?;
    // 先做无凭据健康检查再取凭据：同端口换了桥时身份对不上，令牌不出宿主。
    let health = outbound_request(&base_url, None, "GET", health_path, None).map_err(|error| error.message)?;
    let health = read_json_body(health)?;
    if health.get("ok").and_then(Value::as_bool) == Some(false)
    {
        return Err("健康检查报告未就绪，未发送凭据".to_string());
    }
    if health.get(identity_key).and_then(Value::as_str) != Some(expected_identity)
    {
        return Err(format!("桥身份不一致（{identity_key}），未发送凭据"));
    }
    let credential = match outbound_credential(source, plugin_id, read_secret)?
    {
        Some(credential) => Some(credential),
        None => None,
    };
    let response = outbound_request(&base_url, credential.as_ref(), "GET", path, None).map_err(|error| error.message)?;
    let value = read_json_body(response)?;
    ensure_object(&value)?;
    Ok(Some(value))
}

/// 出站凭据：插槽走 `Authorization: Bearer`，显式目标用声明的头名原样放值。
fn outbound_credential(source: &StateSource, plugin_id: &str, read_secret: &dyn Fn(&str) -> Result<String, String>) -> Result<Option<ChannelCredential>, String>
{
    match &source.credential
    {
        None => Ok(None),
        Some(StateCredential::Slot(slot)) =>
        {
            let target = format!("{PLUGIN_CREDENTIAL_NAMESPACE}{plugin_id}/{slot}");
            let secret = read_secret(&target)?;
            Ok(Some(ChannelCredential { header_name: "Authorization".to_string(), prefix: Some("Bearer ".to_string()), secret: zeroize::Zeroizing::new(secret) }))
        }
        Some(StateCredential::Ref { target, header }) =>
        {
            let secret = read_secret(target)?;
            Ok(Some(ChannelCredential { header_name: header.clone(), prefix: None, secret: zeroize::Zeroizing::new(secret) }))
        }
    }
}

/// 监听方式：确保本机端口在监听，取最近一条通过校验的推送。
fn pull_listen(source: &StateSource, plugin_id: &str, read_secret: &dyn Fn(&str) -> Result<String, String>, port: u16) -> Result<Option<Value>, String>
{
    let token = inbound_token(source, plugin_id, read_secret)?;
    let key = format!("{plugin_id}|{port}|{:?}", source.credential);
    let buffer = {
        let mut listeners = LISTENERS.lock().unwrap_or_else(|error| error.into_inner());
        match listeners.iter().find(|(cached, _)| *cached == key)
        {
            Some((_, buffer)) => Arc::clone(buffer),
            None =>
            {
                let buffer = start_listener(port, token)?;
                listeners.push((key, Arc::clone(&buffer)));
                buffer
            }
        }
    };
    Ok(buffer.latest.lock().unwrap_or_else(|error| error.into_inner()).clone())
}

/// 入站校验用的期望头与值；没有凭据声明时为空。
struct InboundToken
{
    header: String,
    expected: String,
}

/// 组装入站校验的期望值：插槽是 `Bearer <秘密>`，显式目标是秘密原文。
fn inbound_token(source: &StateSource, plugin_id: &str, read_secret: &dyn Fn(&str) -> Result<String, String>) -> Result<Option<InboundToken>, String>
{
    match &source.credential
    {
        None => Ok(None),
        Some(StateCredential::Slot(slot)) =>
        {
            let target = format!("{PLUGIN_CREDENTIAL_NAMESPACE}{plugin_id}/{slot}");
            Ok(Some(InboundToken { header: "Authorization".to_string(), expected: format!("Bearer {}", read_secret(&target)?) }))
        }
        Some(StateCredential::Ref { target, header }) => Ok(Some(InboundToken { header: header.clone(), expected: read_secret(target)? })),
    }
}

/// 已启动的监听器：键是「插件 + 端口 + 凭据形态」，值是最近一条通过校验的推送。
/// 条目很少（每个声明 listen 的插件一条），用 Vec 保持常量初始化。
static LISTENERS: Mutex<Vec<(String, Arc<ListenBuffer>)>> = Mutex::new(Vec::new());

/// 一个监听器共享的最近状态。
struct ListenBuffer
{
    latest: Mutex<Option<Value>>,
}

/// 绑定端口并起监听线程；端口被占用直接失败（不抢占、不改用别的端口）。
fn start_listener(port: u16, token: Option<InboundToken>) -> Result<Arc<ListenBuffer>, String>
{
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).map_err(|_| format!("本机端口 {port} 已被占用，无法接收状态推送"))?;
    let buffer = Arc::new(ListenBuffer { latest: Mutex::new(None) });
    let sink = Arc::clone(&buffer);
    let checking = token.is_some();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten()
        {
            accept_push(stream, &sink, token.as_ref());
        }
    });
    crate::log_info!("原生状态：开始监听本机推送，端口={port}，校验={checking}");
    Ok(buffer)
}

/// 读一条推送：只认带 JSON 对象的请求；声明了凭据时头值必须匹配，否则丢弃并记原因。
fn accept_push(mut stream: TcpStream, buffer: &ListenBuffer, token: Option<&InboundToken>)
{
    let _ = stream.set_read_timeout(Some(CONNECTION_TIMEOUT));
    let Ok(raw) = read_http(&mut stream)
    else
    {
        return;
    };
    if let Some(token) = token
    {
        let provided = raw.headers.iter().find(|(name, _)| name.eq_ignore_ascii_case(&token.header)).map(|(_, value)| value.as_str()).unwrap_or_default();
        if !crate::backend::features::component_runtime::loopback::constant_time_eq(provided.as_bytes(), token.expected.as_bytes())
        {
            crate::log_warn!("原生状态：推送校验失败，已丢弃");
            return;
        }
    }
    let Ok(value) = serde_json::from_str::<Value>(&raw.body)
    else
    {
        crate::log_warn!("原生状态：推送不是合法 JSON，已丢弃");
        return;
    };
    if !value.is_object()
    {
        crate::log_warn!("原生状态：推送不是 JSON 对象，已丢弃");
        return;
    }
    *buffer.latest.lock().unwrap_or_else(|error| error.into_inner()) = Some(value);
}

/// 一条最小 HTTP 请求：头（小写名）与请求体。
struct RawRequest
{
    headers: Vec<(String, String)>,
    body: String,
}

/// 读请求头 + Content-Length 限定的请求体；超限或格式不对返回原因。
fn read_http(stream: &mut TcpStream) -> Result<RawRequest, String>
{
    let mut buffer = Vec::new();
    let mut chunk = [0u8; 4096];
    let header_end = loop
    {
        let read = stream.read(&mut chunk).map_err(|_| "读取推送失败".to_string())?;
        if read == 0
        {
            return Err("推送连接提前结束".to_string());
        }
        buffer.extend_from_slice(&chunk[..read]);
        if buffer.len() > HEADER_LIMIT + BODY_LIMIT
        {
            return Err("推送超过大小上限".to_string());
        }
        if let Some(index) = buffer.windows(4).position(|window| window == b"\r\n\r\n")
        {
            break index;
        }
        if buffer.len() > HEADER_LIMIT
        {
            return Err("推送请求头超过上限".to_string());
        }
    };
    let head = String::from_utf8_lossy(&buffer[..header_end]).into_owned();
    let mut headers = Vec::new();
    for line in head.lines().skip(1)
    {
        if let Some((name, value)) = line.split_once(':')
        {
            headers.push((name.trim().to_ascii_lowercase(), value.trim().to_string()));
        }
    }
    let length = headers.iter().find(|(name, _)| name == "content-length").and_then(|(_, value)| value.parse::<usize>().ok()).unwrap_or(0);
    if length > BODY_LIMIT
    {
        return Err("推送请求体超过上限".to_string());
    }
    let mut body = buffer[header_end + 4..].to_vec();
    while body.len() < length
    {
        let read = stream.read(&mut chunk).map_err(|_| "读取推送失败".to_string())?;
        if read == 0
        {
            return Err("推送请求体不完整".to_string());
        }
        body.extend_from_slice(&chunk[..read]);
    }
    body.truncate(length);
    let _ = stream.write_all(b"HTTP/1.1 204 No Content\r\ncontent-length: 0\r\nconnection: close\r\n\r\n");
    Ok(RawRequest { headers, body: String::from_utf8_lossy(&body).into_owned() })
}

/// 状态必须是 JSON 对象。
fn ensure_object(value: &Value) -> Result<(), String>
{
    if value.is_object()
    {
        return Ok(());
    }
    Err("状态响应不是 JSON 对象".to_string())
}

/// 校验 2xx 并把响应体解析成 JSON；状态码或格式不对都返回可读原因。
fn read_json_body(response: LoopbackResponse) -> Result<Value, String>
{
    if !(200..300).contains(&response.status)
    {
        return Err(format!("请求返回状态码 {}", response.status));
    }
    serde_json::from_str(&response.body).map_err(|_| "响应体不是合法 JSON".to_string())
}

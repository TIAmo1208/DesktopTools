//! `[state]`：宿主按清单声明拉取插件的只读状态，作为 `input.snapshot` 注入。
//!
//! 顺序固定：插件设置里取端点与已绑定的身份 → 无凭据健康检查核对身份 → 携凭据取状态。
//! 任一步失败都不注入（插件侧仍是 `undefined` 的等待态），原因交回调用方记日志。
//! 传输规则复用 loopback 的同一份出站实现（禁代理、禁重定向、限超时与响应大小），不另写一套。

use serde_json::Value;

use crate::component_runtime::loopback::{ChannelCredential, normalize_base_url, outbound_request, read_credential};
use crate::contracts::{LoopbackResponse, PLUGIN_CREDENTIAL_NAMESPACE};
use crate::render_tree::manifest::StateSource;

/// 按清单声明拉取一轮只读状态。
///
/// - 插件没有设置对象：返回 `None`（未配置不算错误，插件自己显示未配置态）。
/// - 端点或身份字段缺失、身份不一致、非 2xx、非 JSON 对象：返回带原因的错误，调用方只记日志、不注入。
pub fn pull(source: &StateSource, plugin_id: &str, settings: Option<&Value>) -> Result<Option<Value>, String> { pull_with(source, plugin_id, settings, &|target| read_credential(target).map_err(|error| error.message)) }

/// 实际实现：凭据读取作参数，单测据此注入而不碰真实凭据存储。
pub(super) fn pull_with(source: &StateSource, plugin_id: &str, settings: Option<&Value>, read_secret: &dyn Fn(&str) -> Result<String, String>) -> Result<Option<Value>, String>
{
    let Some(settings) = settings
    else
    {
        return Ok(None);
    };
    let base_url = settings.get(&source.url_setting).and_then(Value::as_str).map(str::trim).filter(|value| !value.is_empty()).ok_or_else(|| format!("插件设置缺少 {}", source.url_setting))?;
    let base_url = normalize_base_url(base_url).map_err(|error| error.message)?;
    let expected_identity = settings.get(&source.identity_key).and_then(Value::as_str).map(str::trim).filter(|value| !value.is_empty()).ok_or_else(|| format!("插件设置缺少 {}", source.identity_key))?;
    // 先做无凭据健康检查再取凭据：同端口换了桥时身份对不上，令牌不出宿主。
    let health = outbound_request(&base_url, None, "GET", &source.health_path, None).map_err(|error| error.message)?;
    let health = read_json_body(health)?;
    if health.get("ok").and_then(Value::as_bool) == Some(false)
    {
        return Err("健康检查报告未就绪，未发送凭据".to_string()); // 对端自己说没准备好时不发凭据。
    }
    if health.get(&source.identity_key).and_then(Value::as_str) != Some(expected_identity)
    {
        return Err(format!("桥身份不一致（{}），未发送凭据", source.identity_key));
    }
    let credential = match &source.credential_slot
    {
        Some(slot) =>
        {
            let target = format!("{PLUGIN_CREDENTIAL_NAMESPACE}{plugin_id}/{slot}");
            let secret = read_secret(&target)?;
            Some(ChannelCredential { header_name: "Authorization".to_string(), prefix: Some("Bearer ".to_string()), secret: zeroize::Zeroizing::new(secret) })
        }
        None => None,
    };
    let response = outbound_request(&base_url, credential.as_ref(), "GET", &source.path, None).map_err(|error| error.message)?;
    let value = read_json_body(response)?;
    if !value.is_object()
    {
        return Err("状态响应不是 JSON 对象".to_string()); // 数组与标量不是状态，不交给插件冒充数据。
    }
    Ok(Some(value))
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

//! `render_tree::state` 单测：按 `[state]` 拉取只读状态、身份核对与失败关闭。

use std::io::{Read, Write};
use std::sync::{Arc, Mutex};

use super::manifest::StateSource;

/// 一个假服务收到的请求文本，按连接顺序记录。
type Requests = Arc<Mutex<Vec<String>>>;

/// 起一个按顺序返回固定响应的本机服务；返回基址与请求记录句柄。
fn serve(responses: Vec<(u16, &'static str)>) -> (String, Requests)
{
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("应能绑定本机端口");
    let port = listener.local_addr().expect("应能取到实际端口").port();
    let captured: Requests = Arc::new(Mutex::new(Vec::new()));
    let sink = Arc::clone(&captured);
    std::thread::spawn(move || {
        for (status, body) in responses
        {
            let Ok((mut stream, _)) = listener.accept()
            else
            {
                return;
            };
            let mut buffer = [0u8; 4096]; // 只读请求头，GET 没有请求体。
            let read = stream.read(&mut buffer).unwrap_or(0);
            sink.lock().unwrap_or_else(|error| error.into_inner()).push(String::from_utf8_lossy(&buffer[..read]).into_owned());
            let response = format!("HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (format!("http://127.0.0.1:{port}"), captured)
}

/// 一份声明了请求方式的 `[state]`；`credential_slot` 传 `None` 时不带凭据。
fn source(credential_slot: Option<&str>) -> StateSource
{
    StateSource {
        mode: crate::native_ui::render_tree::manifest::StateMode::Request { url_setting: "baseUrl".to_string(), identity_key: "bridgeId".to_string(), health_path: "/health".to_string(), path: "/snapshot".to_string() },
        credential: credential_slot.map(|slot| crate::native_ui::render_tree::manifest::StateCredential::Slot(slot.to_string())),
    }
}

/// 一份监听方式的 `[state]`：端口 + 保留凭据目标 + 头名。
fn listen_source(port: u16, credential: bool) -> StateSource
{
    StateSource {
        mode: crate::native_ui::render_tree::manifest::StateMode::Listen { port },
        credential: credential.then(|| crate::native_ui::render_tree::manifest::StateCredential::Ref { target: crate::contracts::LEGACY_CREDENTIAL_TARGET.to_string(), header: "X-Status-Token".to_string() }),
    }
}

/// 取一个当前空闲的本机端口（先绑定再释放，测试里紧接着由监听器绑定）。
fn free_port() -> u16
{
    std::net::TcpListener::bind(("127.0.0.1", 0)).expect("应能取空闲端口").local_addr().expect("应能取端口").port()
}

/// 向本机端口发一条 JSON 推送；带可选头。
fn push(port: u16, header: Option<(&str, &str)>, body: &str)
{
    use std::io::Write;
    // 监听线程刚起时端口可能还没绑定：重试到 2 秒，避免把启动竞态当成失败。
    let mut attempt = 0;
    let mut stream = loop
    {
        match std::net::TcpStream::connect(("127.0.0.1", port))
        {
            Ok(stream) => break stream,
            Err(error) if attempt < 100 =>
            {
                attempt += 1;
                std::thread::sleep(std::time::Duration::from_millis(20));
                if attempt == 100 { panic!("应能连接监听端口：{error}") }
            }
            Err(error) => panic!("应能连接监听端口：{error}"),
        }
    };
    let mut request = format!("POST /push HTTP/1.1\r\nhost: 127.0.0.1\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n", body.len());
    if let Some((name, value)) = header
    {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    request.push_str("\r\n");
    request.push_str(body);
    stream.write_all(request.as_bytes()).expect("应能发送推送");
    let mut sink = String::new();
    use std::io::Read;
    let _ = stream.read_to_string(&mut sink);
}

/// 记录被请求过的凭据目标；返回固定秘密。
fn secret_reader(targets: Arc<Mutex<Vec<String>>>) -> impl Fn(&str) -> Result<String, String>
{
    move |target: &str| {
        targets.lock().unwrap_or_else(|error| error.into_inner()).push(target.to_string());
        Ok("tok".to_string())
    }
}

/// 健康检查与状态请求都成功时原样返回状态体。
#[test]
fn pulls_state_after_identity_check()
{
    let (base, requests) = serve(vec![(200, r#"{"ok":true,"bridgeId":"b1"}"#), (200, r#"{"stale":false,"pending":[{"id":"a"}]}"#)]);
    let settings = serde_json::json!({ "baseUrl": base, "bridgeId": "b1" });
    let targets = Arc::new(Mutex::new(Vec::new()));
    let value = super::state::pull_with(&source(Some("token")), "plugin.demo", Some(&settings), &secret_reader(Arc::clone(&targets))).expect("应拉取成功").expect("应有状态");
    assert_eq!(value["pending"].as_array().expect("待决应是数组").len(), 1);
    // 凭据只按本插件命名空间读取，且只出现在状态请求里；健康检查必须无凭据。
    assert_eq!(*targets.lock().unwrap(), vec!["DesktopTools/plugin/plugin.demo/token".to_string()]);
    let requests = requests.lock().unwrap();
    assert_eq!(requests.len(), 2, "应只有健康检查与状态两次请求");
    assert!(!requests[0].to_ascii_lowercase().contains("authorization"), "健康检查不能带凭据：{}", requests[0]);
    assert!(requests[1].contains("authorization: Bearer tok"), "状态请求应带 Bearer：{}", requests[1]);
}

/// 没有设置对象不算错误：未配置时宿主不注入，由插件显示未配置态。
#[test]
fn missing_settings_means_nothing_to_inject() { assert_eq!(super::state::pull(&source(None), "plugin.demo", None).expect("未配置不应报错"), None); }

/// 身份对不上时不发凭据：先核对健康响应里的身份，再决定是否读凭据。
#[test]
fn identity_mismatch_stops_before_credential()
{
    let (base, _) = serve(vec![(200, r#"{"ok":true,"bridgeId":"other"}"#)]);
    let settings = serde_json::json!({ "baseUrl": base, "bridgeId": "b1" });
    let targets = Arc::new(Mutex::new(Vec::new()));
    let error = super::state::pull_with(&source(Some("token")), "plugin.demo", Some(&settings), &secret_reader(Arc::clone(&targets))).expect_err("身份不一致应失败");
    assert!(error.contains("身份不一致"), "原因应可读：{error}");
    assert!(targets.lock().unwrap().is_empty(), "身份对不上时不能读凭据");
}

/// 对端自报未就绪（`ok=false`）时不发凭据。
#[test]
fn health_not_ready_stops_before_credential()
{
    let (base, _) = serve(vec![(200, r#"{"ok":false,"bridgeId":"b1"}"#)]);
    let settings = serde_json::json!({ "baseUrl": base, "bridgeId": "b1" });
    let targets = Arc::new(Mutex::new(Vec::new()));
    let error = super::state::pull_with(&source(Some("token")), "plugin.demo", Some(&settings), &secret_reader(Arc::clone(&targets))).expect_err("未就绪应失败");
    assert!(error.contains("未就绪"), "原因应可读：{error}");
    assert!(targets.lock().unwrap().is_empty(), "未就绪时不能读凭据");
}

/// 健康检查非 2xx 时失败关闭。
#[test]
fn health_failure_is_closed()
{
    let (base, _) = serve(vec![(500, r#"{"ok":false}"#)]);
    let settings = serde_json::json!({ "baseUrl": base, "bridgeId": "b1" });
    let error = super::state::pull(&source(None), "plugin.demo", Some(&settings)).expect_err("非 2xx 应失败");
    assert!(error.contains("状态码 500"), "原因应带状态码：{error}");
}

/// 状态响应不是 JSON 时失败关闭，不交出半个快照。
#[test]
fn non_json_body_is_closed()
{
    let (base, _) = serve(vec![(200, r#"{"ok":true,"bridgeId":"b1"}"#), (200, "not json")]);
    let settings = serde_json::json!({ "baseUrl": base, "bridgeId": "b1" });
    let error = super::state::pull(&source(None), "plugin.demo", Some(&settings)).expect_err("非 JSON 应失败");
    assert!(error.contains("JSON"), "原因应可读：{error}");
}

/// 状态体不是对象（数组、标量）时失败关闭，不把它当状态交给插件。
#[test]
fn non_object_body_is_closed()
{
    let (base, _) = serve(vec![(200, r#"{"ok":true,"bridgeId":"b1"}"#), (200, "[1,2]")]);
    let settings = serde_json::json!({ "baseUrl": base, "bridgeId": "b1" });
    let error = super::state::pull(&source(None), "plugin.demo", Some(&settings)).expect_err("非对象应失败");
    assert!(error.contains("JSON 对象"), "原因应可读：{error}");
}

/// 设置缺端点或身份字段时失败关闭，不去请求默认地址。
#[test]
fn missing_settings_fields_are_closed()
{
    let no_url = serde_json::json!({ "bridgeId": "b1" });
    assert!(super::state::pull(&source(None), "plugin.demo", Some(&no_url)).is_err(), "缺端点应失败");
    let no_identity = serde_json::json!({ "baseUrl": "http://127.0.0.1:1" });
    assert!(super::state::pull(&source(None), "plugin.demo", Some(&no_identity)).is_err(), "缺身份应失败");
}

/// 非本机端点一律拒绝：状态拉取只走回环地址。
#[test]
fn non_loopback_endpoint_is_rejected()
{
    let settings = serde_json::json!({ "baseUrl": "http://192.168.1.10:47832", "bridgeId": "b1" });
    let error = super::state::pull(&source(None), "plugin.demo", Some(&settings)).expect_err("外部地址应拒绝");
    assert!(error.contains("127.0.0.1"), "原因应说明只允许本机：{error}");
}

/// 轮询读取监听状态（监听线程是异步的），最多等 2 秒。
fn poll_listen(source: &StateSource, reader: &dyn Fn(&str) -> Result<String, String>) -> Result<Option<serde_json::Value>, String>
{
    for _ in 0..100
    {
        let value = super::state::pull_with(source, "plugin.demo", None, reader)?;
        if value.is_some()
        {
            return Ok(value);
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    super::state::pull_with(source, "plugin.demo", None, reader)
}

/// 监听模式：端口收到合法推送后原样注入；没有推送时返回 None。
#[test]
fn listen_mode_injects_the_latest_push()
{
    let port = free_port();
    let targets = Arc::new(Mutex::new(Vec::new()));
    let reader = secret_reader(Arc::clone(&targets));
    let source = listen_source(port, true);
    assert_eq!(super::state::pull_with(&source, "plugin.demo", None, &reader).expect("首次读取应成功"), None, "还没有推送");
    push(port, Some(("X-Status-Token", "tok")), r#"{"stale":false,"service":{"probe":{"level":"ok"}}}"#);
    let value = poll_listen(&source, &reader).expect("应读到推送").expect("应有状态");
    assert_eq!(value["service"]["probe"]["level"], "ok");
    assert_eq!(targets.lock().unwrap().iter().filter(|target| *target == crate::contracts::LEGACY_CREDENTIAL_TARGET).count(), 2, "首次拉取与监听注入各读一次原始秘密，且只读这一个目标");
}

/// 校验失败与非 JSON 的推送被丢弃，不覆盖已有状态。
#[test]
fn listen_mode_drops_untrusted_pushes()
{
    let port = free_port();
    let targets = Arc::new(Mutex::new(Vec::new()));
    let reader = secret_reader(Arc::clone(&targets));
    let source = listen_source(port, true);
    assert_eq!(super::state::pull_with(&source, "plugin.demo", None, &reader).expect("首次读取应成功"), None, "先拉起监听线程");
    push(port, Some(("X-Status-Token", "wrong")), r#"{"leaked":true}"#);
    push(port, Some(("X-Status-Token", "tok")), "not json");
    assert_eq!(super::state::pull_with(&source, "plugin.demo", None, &reader).expect("读取应成功"), None, "两条都应被丢弃");
    push(port, Some(("X-Status-Token", "tok")), r#"{"ok":true}"#);
    let value = poll_listen(&source, &reader).expect("应读到推送").expect("应有状态");
    assert_eq!(value["ok"], true);
}

/// 没有凭据声明时只校验 JSON 形态。
#[test]
fn listen_mode_without_credential_accepts_json_only()
{
    let port = free_port();
    let targets = Arc::new(Mutex::new(Vec::new()));
    let reader = secret_reader(Arc::clone(&targets));
    let source = listen_source(port, false);
    assert_eq!(super::state::pull_with(&source, "plugin.demo", None, &reader).expect("首次读取应成功"), None, "先拉起监听线程");
    push(port, None, r#"{"a":1}"#);
    let value = poll_listen(&source, &reader).expect("应读到推送").expect("应有状态");
    assert_eq!(value["a"], 1);
}

/// 端口被占用时失败关闭，不注入。
#[test]
fn listen_mode_fails_when_port_is_taken()
{
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("应能占用端口");
    let port = listener.local_addr().expect("应能取端口").port();
    let targets = Arc::new(Mutex::new(Vec::new()));
    let reader = secret_reader(Arc::clone(&targets));
    let source = listen_source(port, false);
    assert!(super::state::pull_with(&source, "plugin.demo", None, &reader).is_err(), "端口占用应报错");
}

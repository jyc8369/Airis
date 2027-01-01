//! 가짜 starter로 HTTP 층을 시험한다. 진짜 CLI와 네트워크는 쓰지 않는다.
//! 토큰은 없다. 접근은 상대 주소(루프백, Tailscale)와 브라우저 요청 검사로 막는다.
use std::net::{IpAddr, SocketAddr};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use airis_relay::adapter::{Command, Done, Event, Handle};
use airis_relay::api::{Config, MAX_BODY, MAX_DOWNLOADS, MAX_STREAMS, router};
use airis_relay::models::Sources;
use airis_relay::push::{Endpoints, Push};
use airis_relay::sessions::{Engine, Manager, Options, Starter};
use axum::Router;
use axum::body::{Body, BodyDataStream, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request, StatusCode};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep, timeout};
use tower::ServiceExt;

/// 기본 Host 헤더에 덧붙인 헤더 목록.
fn with<'a>(extra: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let mut all = vec![("host", BIND)];
    all.extend_from_slice(extra);
    all
}

/// 서버가 묶은 주소. 실제로 열지는 않고, Host 검사에 쓴다.
const BIND: &str = "127.0.0.1:18788";
const WAIT: Duration = Duration::from_secs(5);

fn temp() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("a-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 받은 말을 그대로 답하는 어댑터.
fn echo() -> Starter {
    Arc::new(|_, _| {
        Box::pin(async {
            let (commands, mut command_rx) = mpsc::unbounded_channel();
            let (tx, events) = mpsc::unbounded_channel();
            tokio::spawn(async move {
                while let Some(command) = command_rx.recv().await {
                    match command {
                        Command::Send(text) => {
                            let _ = tx.send(Event::Session("secret-session".into()));
                            let _ = tx.send(Event::TurnStarted);
                            let _ = tx.send(Event::Text(text.clone()));
                            let _ = tx.send(Event::Done(Box::new(Done { ok: true, text, ..Done::default() })));
                        }
                        Command::Compact => {
                            let _ = tx.send(Event::TurnStarted);
                            let _ = tx.send(Event::Compacted);
                            let _ = tx.send(Event::Done(Box::new(Done { ok: true, ..Done::default() })));
                        }
                        _ => break,
                    }
                }
            });
            Ok(Handle { commands, events })
        })
    })
}

struct Rig {
    router: Router,
    manager: Manager,
    stop: watch::Sender<bool>,
    dir: PathBuf,
}

fn rig() -> Rig {
    let dir = temp();
    let manager = Manager::open(Options::new(dir.join("state"), "/tmp"), echo()).unwrap();
    let (stop, stopped) = watch::channel(false);
    let mut models = Sources::new(&dir);
    models.claude_bin = dir.join("claude");
    models.grok_bin = dir.join("grok");
    models.codex_bin = dir.join("codex");
    models.usage_timeout = Duration::from_secs(2);
    models.codex_cache = dir.join("models_cache.json");
    models.timeout = Duration::from_secs(2);
    let router = router(Config {
        manager: manager.clone(),
        bind: BIND.parse().unwrap(),
        apk: dir.join("airis.apk"),
        updates: dir.join("updates"),
        vault: dir.join("vault"),
        stop: stopped,
        models,
        push: Push::open(&dir.join("push"), None, None, Endpoints::default()).unwrap(),
    });
    Rig { router, manager, stop, dir }
}

impl Rig {
    /// 실제 클라이언트처럼 보낸다. Host는 묶은 주소이고, 본문이 있으면 JSON과 Content-Length를 단다.
    /// `auth`는 옛 클라이언트가 보내는 Authorization이며 무시되어야 한다.
    async fn raw(
        &self,
        method: &str,
        path: &str,
        auth: Option<&str>,
        ip: impl Into<IpAddr>,
        body: &str,
    ) -> (StatusCode, HeaderMap, Body) {
        let mut headers = vec![("host", BIND)];
        if let Some(auth) = auth {
            headers.push(("authorization", auth));
        }
        let length = body.len().to_string();
        if !body.is_empty() {
            headers.push(("content-type", "application/json"));
            headers.push(("content-length", &length));
        }
        self.send(method, path, &headers, ip, body).await
    }

    /// 헤더를 그대로 보낸다. 브라우저 흉내나 Host가 없는 요청을 만들 때 쓴다.
    async fn send(
        &self,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        ip: impl Into<IpAddr>,
        body: &str,
    ) -> (StatusCode, HeaderMap, Body) {
        let mut request = Request::builder().method(method).uri(path);
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let mut request = request.body(Body::from(body.to_string())).unwrap();
        request.extensions_mut().insert(ConnectInfo(SocketAddr::new(ip.into(), 1000)));
        let response = self.router.clone().oneshot(request).await.unwrap();
        (response.status(), response.headers().clone(), response.into_body())
    }

    async fn call(&self, method: &str, path: &str, body: &str) -> (StatusCode, Value) {
        let (status, _, out) = self.raw(method, path, None, [127, 0, 0, 1], body).await;
        let bytes = to_bytes(out, 4 << 20).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn stream(&self, path: &str) -> (StatusCode, BodyDataStream) {
        let (status, _, out) = self.raw("GET", path, None, [127, 0, 0, 1], "").await;
        let mut stream = out.into_data_stream();
        // 대화 이벤트 흐름은 열자마자 한 줄을 보낸다(iOS가 연결이 열린 것을 알 수 있어야 한다).
        if status == StatusCode::OK && path.starts_with("/v1/events") {
            assert_eq!(chunk(&mut stream).await, ": connected\n\n");
        }
        (status, stream)
    }

    /// 본문이 그대로인 요청(파일 올리기). 길이와 종류를 헤더로 단다.
    async fn bytes(
        &self,
        method: &str,
        path: &str,
        content_type: Option<&str>,
        headers: &[(&str, &str)],
        body: Vec<u8>,
    ) -> (StatusCode, HeaderMap, Vec<u8>) {
        let mut request = Request::builder().method(method).uri(path).header("host", BIND);
        if !body.is_empty() {
            request = request.header("content-length", body.len().to_string());
        }
        if let Some(content_type) = content_type {
            request = request.header("content-type", content_type);
        }
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        let mut request = request.body(Body::from(body)).unwrap();
        request.extensions_mut().insert(ConnectInfo(SocketAddr::new([127, 0, 0, 1].into(), 1000)));
        let response = self.router.clone().oneshot(request).await.unwrap();
        let (status, headers) = (response.status(), response.headers().clone());
        let bytes = to_bytes(response.into_body(), 64 << 20).await.unwrap().to_vec();
        (status, headers, bytes)
    }

    async fn create(&self) -> u64 {
        let (status, value) = self.call("POST", "/v1/conversations", r#"{"engine":"claude"}"#).await;
        assert_eq!(status, StatusCode::OK, "{value}");
        value["id"].as_u64().unwrap()
    }
}

async fn chunk(stream: &mut BodyDataStream) -> String {
    let chunk = timeout(WAIT, stream.next()).await.expect("no event").expect("ended").unwrap();
    String::from_utf8(chunk.to_vec()).unwrap()
}

async fn event(stream: &mut BodyDataStream) -> Value {
    let text = chunk(stream).await;
    serde_json::from_str(text.strip_prefix("data: ").expect(&text).trim()).unwrap()
}

#[tokio::test]
async fn no_token_and_old_authorization_is_ignored() {
    let rig = rig();
    // 옛 클라이언트의 Authorization은 맞든 틀리든 무시한다. 헤더가 없어도 된다.
    for auth in [None, Some("Bearer wrong"), Some("Bearer abcdefghijklmnopqrstuvwxyz234567"), Some("Basic eHg=")] {
        let (status, headers, _) = rig.raw("GET", "/v1/conversations", auth, [127, 0, 0, 2], "").await;
        assert_eq!(status, StatusCode::OK, "{auth:?}");
        assert!(headers.keys().all(|k| !k.as_str().starts_with("access-control")));
        assert_eq!(rig.raw("GET", "/v1/status", auth, [127, 0, 0, 2], "").await.0, StatusCode::OK);
    }
    let (status, _, body) = rig.raw("GET", "/v1/health", None, [127, 0, 0, 2], "").await;
    assert_eq!(status, StatusCode::OK);
    let health: Value = serde_json::from_slice(&to_bytes(body, 1000).await.unwrap()).unwrap();
    assert_eq!(health["ok"], true);
}

#[tokio::test]
async fn peer_must_be_loopback_or_tailscale_on_every_route() {
    let rig = rig();
    let paths = ["/v1/health", "/apk", "/v1/conversations", "/v1/events", "/v1/models", "/v1/usage", "/v1/status", "/v1/status/events", "/nope"];
    let refused: [IpAddr; 5] =
        ["10.0.0.2".parse().unwrap(), "192.168.1.5".parse().unwrap(), "8.8.8.8".parse().unwrap(), "100.128.0.1".parse().unwrap(), "::ffff:10.0.0.2".parse().unwrap()];
    for ip in refused {
        for path in paths {
            let (status, ..) = rig.raw("GET", path, None, ip, "").await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{ip} {path}");
        }
    }
    // 루프백과 Tailscale(IPv4, IPv6, IPv4가 씌워진 IPv6)은 받는다.
    let allowed: [IpAddr; 5] = [
        "127.0.0.1".parse().unwrap(),
        "::1".parse().unwrap(),
        "100.64.0.9".parse().unwrap(),
        "fd7a:115c:a1e0::9".parse().unwrap(),
        "::ffff:100.100.1.1".parse().unwrap(),
    ];
    for ip in allowed {
        let (status, ..) = rig.raw("GET", "/v1/health", None, ip, "").await;
        assert_eq!(status, StatusCode::OK, "{ip}");
        let (status, ..) = rig.raw("GET", "/nope", None, ip, "").await;
        assert_eq!(status, StatusCode::NOT_FOUND, "{ip}");
    }
}

#[tokio::test]
async fn browser_requests_are_refused() {
    let rig = rig();
    let ip = [127, 0, 0, 1];
    // 교차 출처 요청과 페이지에서 나온 요청.
    for extra in [
        vec![("origin", "https://evil.example")],
        vec![("origin", "null")],
        vec![("sec-fetch-site", "cross-site")],
        vec![("sec-fetch-site", "same-origin")],
        vec![("sec-fetch-site", "same-site")],
        vec![("origin", "http://127.0.0.1:18788"), ("sec-fetch-site", "same-origin")],
    ] {
        for path in ["/v1/health", "/apk", "/v1/conversations"] {
            let (status, ..) = rig.send("GET", path, &with(&extra), ip, "").await;
            assert_eq!(status, StatusCode::FORBIDDEN, "{extra:?} {path}");
        }
    }
    // Host가 묶은 주소가 아니면(DNS 재결합 포함) 거절한다.
    for bad_host in [Some("evil.example:18788"), Some("127.0.0.1"), Some("127.0.0.1:80"), Some("127.0.0.2:18788"), None] {
        let headers: Vec<(&str, &str)> = bad_host.map(|h| ("host", h)).into_iter().collect();
        let (status, ..) = rig.send("GET", "/v1/conversations", &headers, ip, "").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{bad_host:?}");
    }
    // 본문이 있는데 JSON이 아니면 415. 헤더가 없어도 마찬가지다.
    let body = r#"{"engine":"claude"}"#;
    let len = body.len().to_string();
    for content_type in [Some("text/plain"), Some("application/x-www-form-urlencoded"), None] {
        let mut extra = vec![("content-length", len.as_str())];
        if let Some(t) = content_type {
            extra.push(("content-type", t));
        }
        let (status, ..) = rig.send("POST", "/v1/conversations", &with(&extra), ip, body).await;
        assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE, "{content_type:?}");
    }
    // Transfer-Encoding으로 온 본문도 같다.
    let (status, ..) = rig.send("POST", "/v1/conversations", &with(&[("transfer-encoding", "chunked"), ("content-type", "text/plain")]), ip, body).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    // 같은 헤더가 두 번 오면 거절한다.
    let (status, ..) = rig.send("GET", "/v1/conversations", &[("host", BIND), ("host", BIND)], ip, "").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // 브라우저 흉내라도 Origin이 없고 Sec-Fetch-Site가 none이면 된다.
    let (status, ..) = rig.send("GET", "/v1/conversations", &with(&[("sec-fetch-site", "none")]), ip, "").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn normal_requests_pass_the_browser_checks() {
    let rig = rig();
    let ip = [127, 0, 0, 1];
    let id = rig.create().await;
    // 앱이 보내는 모양: JSON 본문(charset 붙은 것도), 빈 본문의 POST, 빈 JSON 본문의 POST, 본문 없는 DELETE.
    let json_charset = [("host", BIND), ("content-type", "application/json; charset=utf-8")];
    let body = r#"{"text":"안녕"}"#;
    let length = body.len().to_string();
    let mut with_length = json_charset.to_vec();
    with_length.push(("content-length", length.as_str()));
    let (status, _, out) = rig.send("POST", &format!("/v1/conversations/{id}/messages"), &with_length, ip, body).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&to_bytes(out, 1 << 20).await.unwrap()));
    // OkHttp는 빈 본문에도 application/json을 붙이고 Content-Length: 0을 보낸다.
    let zero = [("host", BIND), ("content-type", "application/json"), ("content-length", "0")];
    let (status, ..) = rig.send("POST", &format!("/v1/conversations/{id}/interrupt"), &zero, ip, "").await;
    assert_eq!(status, StatusCode::OK);
    // 본문 없는 POST(Content-Type 없음)도 된다.
    let (status, ..) = rig.send("POST", &format!("/v1/conversations/{id}/interrupt"), &[("host", BIND)], ip, "").await;
    assert_eq!(status, StatusCode::OK);
    // 휴대폰 브라우저에서 주소를 직접 친 APK 내려받기.
    let (status, ..) = rig.send("GET", "/apk", &[("host", BIND), ("sec-fetch-site", "none")], ip, "").await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, ..) = rig.send("DELETE", &format!("/v1/conversations/{id}"), &[("host", BIND)], ip, "").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn conversation_and_events() {
    let rig = rig();
    let (status, mut stream) = rig.stream("/v1/events").await;
    assert_eq!(status, StatusCode::OK);
    let id = rig.create().await;
    let path = format!("/v1/conversations/{id}");
    let (status, _) = rig.call("POST", &format!("{path}/messages"), r#"{"text":"안녕"}"#).await;
    assert_eq!(status, StatusCode::OK);

    let mut kinds = Vec::new();
    let done = loop {
        let e = event(&mut stream).await;
        assert_eq!(e["id"], id);
        assert!(!e.to_string().contains("secret-session"));
        kinds.push(e["type"].as_str().unwrap().to_string());
        if e["type"] == "done" {
            break e;
        }
    };
    assert_eq!(done["done"]["text"], "안녕");
    assert_eq!(done["done"]["error"], Value::Null);
    for kind in ["changed", "message", "turn_started", "text"] {
        assert!(kinds.iter().any(|k| k == kind), "{kinds:?}");
    }

    let (_, history) = rig.call("GET", &path, "").await;
    assert_eq!(history["entries"].as_array().unwrap().len(), 2);
    assert_eq!(history["info"]["title"], "안녕");
    assert!(history["cursor"].as_u64().unwrap() >= done["n"].as_u64().unwrap());
    let (_, later) = rig.call("GET", &format!("{path}?after=1"), "").await;
    assert_eq!(later["entries"][0]["role"], "assistant");

    let (status, info) = rig.call("POST", &format!("{path}/engine"), r#"{"engine":"codex"}"#).await;
    assert_eq!((status, info["engine"].as_str()), (StatusCode::OK, Some("codex")));
    assert_eq!(rig.call("POST", &format!("{path}/interrupt"), "").await.0, StatusCode::OK);
    assert_eq!(rig.call("DELETE", &path, "").await.0, StatusCode::OK);
    let (status, error) = rig.call("GET", &path, "").await;
    assert_eq!((status, error["error"].as_str()), (StatusCode::NOT_FOUND, Some("not_found")));
}

#[tokio::test]
async fn errors() {
    let rig = rig();
    let id = rig.create().await;
    let messages = format!("/v1/conversations/{id}/messages");
    for (method, path, body, status) in [
        ("POST", messages.as_str(), "{", StatusCode::BAD_REQUEST),
        ("POST", messages.as_str(), r#"{"text":" "}"#, StatusCode::BAD_REQUEST),
        ("POST", "/v1/conversations", r#"{"engine":"other"}"#, StatusCode::BAD_REQUEST),
        ("GET", "/v1/conversations/abc", "", StatusCode::NOT_FOUND),
        ("GET", "/v1/events?ping=x", "", StatusCode::BAD_REQUEST),
        ("POST", "/v1/conversations/7/interrupt", "", StatusCode::NOT_FOUND),
    ] {
        let (got, value) = rig.call(method, path, body).await;
        assert_eq!(got, status, "{method} {path} {value}");
        assert!(value["message"].is_string());
    }
    let big = json!({"text": "a".repeat(MAX_BODY)}).to_string();
    assert_eq!(rig.call("POST", &messages, &big).await.0, StatusCode::PAYLOAD_TOO_LARGE);
    rig.manager.shutdown().await;
    let (status, error) = rig.call("GET", "/v1/conversations", "").await;
    assert_eq!((status, error["error"].as_str()), (StatusCode::SERVICE_UNAVAILABLE, Some("closed")));
}

#[tokio::test(start_paused = true)]
async fn ping_interval() {
    let rig = rig();
    for (path, seconds) in
        [("/v1/events", 60), ("/v1/events?ping=300", 300), ("/v1/events?ping=1", 20), ("/v1/events?ping=9999", 600)]
    {
        let (_, mut stream) = rig.stream(path).await;
        let start = Instant::now();
        let text = timeout(Duration::from_secs(700), stream.next()).await.unwrap().unwrap().unwrap();
        assert_eq!(&text[..], b": ping\n\n");
        assert_eq!(start.elapsed().as_secs(), seconds, "{path}");
    }
}

#[tokio::test]
async fn stream_eviction_lag_and_stop() {
    let rig = rig();
    let mut streams = Vec::new();
    for _ in 0..MAX_STREAMS {
        let (status, stream) = rig.stream("/v1/events").await;
        assert_eq!(status, StatusCode::OK);
        streams.push(stream);
    }
    // 아홉 번째는 가장 오래된 것만 끝낸다.
    let (status, mut slow) = rig.stream("/v1/events").await;
    assert_eq!(status, StatusCode::OK);
    assert!(timeout(WAIT, streams[0].next()).await.expect("oldest not ended").is_none());
    assert!(timeout(Duration::from_millis(100), streams[1].next()).await.is_err());
    // 끝난 흐름의 자리는 다시 비므로, 하나를 닫고 새로 열면 아무것도 밀려나지 않는다.
    drop(streams.pop());
    let _another = rig.stream("/v1/events").await;
    assert!(timeout(Duration::from_millis(100), streams[1].next()).await.is_err());

    // 읽지 않는 동안 알림이 넘쳐도 관리자는 멈추지 않는다.
    timeout(Duration::from_secs(120), async {
        for _ in 0..1100 {
            rig.manager.create(Engine::Claude, None, None, None).await.unwrap();
        }
    })
    .await
    .unwrap();
    assert_eq!(event(&mut slow).await["type"], "reset");
    rig.create().await;
    assert_eq!(event(&mut slow).await["type"], "changed");

    rig.stop.send(true).unwrap();
    assert!(timeout(WAIT, slow.next()).await.expect("stream not ended").is_none());
}

#[tokio::test]
async fn apk() {
    let rig = rig();
    assert_eq!(rig.raw("GET", "/apk", None, [127, 0, 0, 3], "").await.0, StatusCode::NOT_FOUND);
    let content = vec![7u8; 200_000];
    std::fs::write(rig.dir.join("airis.apk"), &content).unwrap();
    let (status, headers, body) = rig.raw("GET", "/apk", None, [127, 0, 0, 3], "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-length"], "200000");
    assert_eq!(to_bytes(body, 1 << 20).await.unwrap(), content);

    let mut open = Vec::new();
    for _ in 0..MAX_DOWNLOADS {
        let (status, _, body) = rig.raw("GET", "/apk", None, [127, 0, 0, 3], "").await;
        assert_eq!(status, StatusCode::OK);
        open.push(body);
    }
    assert_eq!(rig.raw("GET", "/apk", None, [127, 0, 0, 3], "").await.0, StatusCode::TOO_MANY_REQUESTS);
    drop(open);
    assert_eq!(rig.raw("GET", "/apk", None, [127, 0, 0, 3], "").await.0, StatusCode::OK);

    // 링크와 폴더는 내지 않는다.
    let apk = rig.dir.join("airis.apk");
    std::fs::rename(&apk, rig.dir.join("real")).unwrap();
    std::os::unix::fs::symlink(rig.dir.join("real"), &apk).unwrap();
    assert_eq!(rig.raw("GET", "/apk", None, [127, 0, 0, 3], "").await.0, StatusCode::NOT_FOUND);
    std::fs::remove_file(&apk).unwrap();
    std::fs::create_dir(&apk).unwrap();
    assert_eq!(rig.raw("GET", "/apk", None, [127, 0, 0, 3], "").await.0, StatusCode::NOT_FOUND);
}

fn script(path: PathBuf, body: &str) {
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test]
async fn models() {
    let rig = rig();
    let (status, ..) = rig.raw("GET", "/v1/models", None, [10, 0, 0, 5], "").await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    script(rig.dir.join("claude"), "echo run >> claude-runs\necho '  --effort <level>   Effort level\n      (low, high)'");
    let reply = json!({"jsonrpc": "2.0", "id": 1, "result": {"_meta": {"modelState": {"availableModels": [
        {"modelId": "g2", "name": "G Two", "_meta": {"reasoningEfforts": [{"id": "low"}, {"id": "max"}]}},
        {"modelId": "g1"},
    ]}}}});
    // 답한 뒤에도 끝나지 않는 CLI. 딸린 프로세스까지 정리해야 한다.
    script(
        rig.dir.join("grok"),
        &format!("read line\necho noise\necho '{reply}'\nsleep 60 & echo $! > grok-child\nwait"),
    );
    let cache = json!({"models": [
        {"slug": "b", "display_name": "B", "visibility": "list", "priority": 2, "supported_reasoning_levels": []},
        {"slug": "hidden", "display_name": "H", "visibility": "hide", "priority": 0},
        {"slug": "a", "display_name": "A", "visibility": "list", "priority": 1,
         "supported_reasoning_levels": [{"effort": "low", "description": "x"}], "other": {}},
    ]});
    std::fs::write(rig.dir.join("models_cache.json"), cache.to_string()).unwrap();

    let (status, got) = rig.call("GET", "/v1/models", "").await;
    assert_eq!(status, StatusCode::OK);
    let claude: Vec<&str> = got["claude"].as_array().unwrap().iter().map(|m| m["id"].as_str().unwrap()).collect();
    assert_eq!(claude, ["fable", "opus", "sonnet", "haiku"]);
    assert_eq!(got["claude"][1], json!({"id": "opus", "label": "Opus", "efforts": ["low", "high"]}));
    assert_eq!(
        got["codex"],
        json!([{"id": "a", "label": "A", "efforts": ["low"]}, {"id": "b", "label": "B", "efforts": []}])
    );
    assert_eq!(
        got["grok"],
        json!([{"id": "g2", "label": "G Two", "efforts": ["low", "max"]}, {"id": "g1", "label": "g1", "efforts": []}])
    );
    // 기억해 둔 것을 다시 준다.
    assert_eq!(rig.call("GET", "/v1/models", "").await.1, got);
    assert_eq!(std::fs::read_to_string(rig.dir.join("claude-runs")).unwrap(), "run\n");
    if let Ok(pid) = std::fs::read_to_string(rig.dir.join("grok-child")) {
        tokio::time::sleep(Duration::from_millis(200)).await;
        let stat = std::fs::read_to_string(format!("/proc/{}/stat", pid.trim())).unwrap_or_default();
        assert!(stat.is_empty() || stat.contains(") Z "), "{stat}");
    }
}

#[tokio::test]
async fn usage_route() {
    let rig = rig();
    let (status, ..) = rig.raw("GET", "/v1/usage", None, [10, 0, 0, 5], "").await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    script(rig.dir.join("claude"), "exit 1");
    script(rig.dir.join("codex"), "exec sleep 60");
    script(rig.dir.join("grok"), r#"echo '{"status":"ok","plan":null,"period":"weekly","usedPercent":150}'"#);
    let (status, headers, body) = rig.raw("GET", "/v1/usage?refresh=1", None, [127, 0, 0, 1], "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["cache-control"], "no-store");
    let got: Value = serde_json::from_slice(&to_bytes(body, 1 << 16).await.unwrap()).unwrap();
    assert!(got["time"].as_u64().is_some());
    let providers = got["providers"].as_array().unwrap();
    let engines: Vec<&str> = providers.iter().map(|p| p["engine"].as_str().unwrap()).collect();
    assert_eq!(engines, ["claude", "codex", "grok"]);
    assert_eq!((providers[0]["ok"].clone(), providers[0]["limits"].clone()), (json!(false), json!([])));
    assert_eq!((providers[1]["ok"].clone(), providers[1]["error"].clone()), (json!(false), json!("시간 초과되었습니다.")));
    assert_eq!(providers[2]["ok"], true);
    assert_eq!(providers[2]["limits"][0]["used_percent"], 100.0);
    assert_eq!(providers[2]["limits"][0]["resets_at"], Value::Null);
}

#[tokio::test]
async fn models_unknown() {
    let rig = rig();
    // claude는 없고, grok은 답하지 않고, codex 파일은 깨졌다.
    script(rig.dir.join("grok"), "exec sleep 60");
    std::fs::write(rig.dir.join("models_cache.json"), "{").unwrap();
    let (status, got) = rig.call("GET", "/v1/models", "").await;
    assert_eq!((status, got), (StatusCode::OK, json!({"claude": [], "codex": [], "grok": []})));
}

#[tokio::test]
async fn health_reports_the_api_contract_version() {
    let rig = rig();
    let (status, value) = rig.call("GET", "/v1/health", "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!((value["ok"].as_bool(), value["api"].as_str()), (Some(true), Some("0.1")));
    assert_eq!(value["version"], env!("CARGO_PKG_VERSION"));
}

#[tokio::test]
async fn rename_archive_and_compact() {
    let rig = rig();
    let id = rig.create().await;
    let path = format!("/v1/conversations/{id}");
    let (status, value) = rig.call("PATCH", &path, r#"{"title":"  새 제목 "}"#).await;
    assert_eq!((status, value["title"].as_str(), value["archived"].as_bool()), (StatusCode::OK, Some("새 제목"), Some(false)));
    let (status, value) = rig.call("PATCH", &path, r#"{"archived":true}"#).await;
    assert_eq!((status, value["title"].as_str(), value["archived"].as_bool()), (StatusCode::OK, Some("새 제목"), Some(true)));
    assert_eq!(rig.call("PATCH", &path, "{}").await.0, StatusCode::BAD_REQUEST);
    assert_eq!(rig.call("PATCH", &path, r#"{"title":" "}"#).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(rig.call("PATCH", "/v1/conversations/9", r#"{"archived":false}"#).await.0, StatusCode::NOT_FOUND);
    let (_, list) = rig.call("GET", "/v1/conversations", "").await;
    assert_eq!(list[0]["archived"], true);
    assert_eq!(list[0]["context"], Value::Null);
    assert_eq!(list[0]["agents"], json!([]));

    let (status, _) = rig.call("POST", &format!("{path}/compact"), "").await;
    assert_eq!(status, StatusCode::OK);
    let mut compacted = false;
    for _ in 0..300 {
        let (_, history) = rig.call("GET", &path, "").await;
        if history["entries"].as_array().unwrap().iter().any(|e| e["text"] == "대화를 압축했습니다.") {
            compacted = true;
            break;
        }
        sleep(Duration::from_millis(10)).await;
    }
    assert!(compacted, "압축 뒤의 답이 오지 않았습니다");

    let (_, codex) = rig.call("POST", "/v1/conversations", r#"{"engine":"codex"}"#).await;
    let (status, error) = rig.call("POST", &format!("/v1/conversations/{}/compact", codex["id"]), "").await;
    assert_eq!((status, error["error"].as_str()), (StatusCode::BAD_REQUEST, Some("unsupported")));
    assert_eq!(rig.call("POST", "/v1/conversations/9/compact", "").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn attachments_upload_download_and_send() {
    let rig = rig();
    let octet = Some("application/octet-stream");
    let upload = "/v1/attachments?name=%EB%A9%94%EB%AA%A8.txt";
    let (status, _, body) = rig.bytes("POST", upload, octet, &[], b"hello".to_vec()).await;
    assert_eq!(status, StatusCode::OK);
    let saved: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!((saved["name"].as_str(), saved["size"].as_u64()), (Some("메모.txt"), Some(5)));
    let id = saved["id"].as_str().unwrap().to_string();

    let (status, headers, body) = rig.bytes("GET", &format!("/v1/attachments/{id}"), None, &[], Vec::new()).await;
    assert_eq!((status, body.as_slice()), (StatusCode::OK, &b"hello"[..]));
    assert_eq!(headers["content-type"], "application/octet-stream");
    assert_eq!(headers["content-disposition"], "attachment; filename*=UTF-8''%EB%A9%94%EB%AA%A8.txt");
    assert_eq!(headers["cache-control"], "no-store");
    // 경로를 흉내 낸 번호와 없는 번호는 찾지 못한다.
    for path in ["/v1/attachments/%2E%2E%2Fx".to_string(), format!("/v1/attachments/{}", "0".repeat(32))] {
        let (status, _, body) = rig.bytes("GET", &path, None, &[], Vec::new()).await;
        let error: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!((status, error["error"].as_str()), (StatusCode::NOT_FOUND, Some("not_found")), "{path}");
    }

    // 이름에 경로가 있어도 저장 위치는 번호 폴더 안이다.
    let (_, _, body) = rig.bytes("POST", "/v1/attachments?name=..%2F..%2Fetc%2Fpasswd", octet, &[], b"x".to_vec()).await;
    let tricky: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(tricky["name"], "../../etc/passwd");
    let folder = rig.dir.join("state/attachments").join(tricky["id"].as_str().unwrap());
    assert_eq!(std::fs::read_to_string(folder.join("name")).unwrap(), "../../etc/passwd");
    let stored: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(stored.len(), 2, "{stored:?}");

    // 본문 종류, 빈 파일, 크기 한도.
    let (status, _, _) = rig.bytes("POST", upload, Some("application/json"), &[], b"{}".to_vec()).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let (status, _, _) = rig.bytes("POST", upload, None, &[], b"x".to_vec()).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    let (status, _, body) = rig.bytes("POST", upload, octet, &[], Vec::new()).await;
    assert_eq!((status, serde_json::from_slice::<Value>(&body).unwrap()["error"].as_str()), (StatusCode::BAD_REQUEST, Some("invalid")));
    let limit = 20 * 1024 * 1024;
    let (status, _, _) = rig.bytes("POST", upload, octet, &[], vec![7; limit]).await;
    assert_eq!(status, StatusCode::OK);
    let (status, _, body) = rig.bytes("POST", upload, octet, &[], vec![7; limit + 1]).await;
    assert_eq!((status, serde_json::from_slice::<Value>(&body).unwrap()["error"].as_str()), (StatusCode::PAYLOAD_TOO_LARGE, Some("too_large")));

    // 브라우저에서 온 요청과 다른 주소에서 온 요청은 막는다.
    let (status, _, _) = rig.bytes("POST", upload, octet, &[("origin", "https://evil.example")], b"x".to_vec()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = rig.bytes("GET", &format!("/v1/attachments/{id}"), None, &[("sec-fetch-site", "cross-site")], Vec::new()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = rig.send("POST", upload, &[("host", BIND), ("content-type", "application/octet-stream"), ("content-length", "1")], [8, 8, 8, 8], "x").await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // 보낼 때 번호로 붙인다. 기록에는 이름과 크기가 남고, CLI에는 경로가 간다.
    let conversation = rig.create().await;
    let path = format!("/v1/conversations/{conversation}");
    let messages = format!("{path}/messages");
    let (status, _) = rig.call("POST", &messages, &json!({"text": "", "attachments": [id]}).to_string()).await;
    assert_eq!(status, StatusCode::OK);
    let missing = json!({"text": "x", "attachments": ["0".repeat(32)]}).to_string();
    assert_eq!(rig.call("POST", &messages, &missing).await.0, StatusCode::BAD_REQUEST);
    let many = json!({"text": "x", "attachments": vec![id.clone(); 11]}).to_string();
    assert_eq!(rig.call("POST", &messages, &many).await.0, StatusCode::BAD_REQUEST);
    let mut answered = None;
    for _ in 0..300 {
        let (_, history) = rig.call("GET", &path, "").await;
        let entries = history["entries"].as_array().unwrap();
        if entries.len() >= 2 {
            answered = Some(history);
            break;
        }
        sleep(Duration::from_millis(10)).await;
    }
    let history = answered.expect("no answer");
    let user = &history["entries"][0];
    assert_eq!(user["attachments"], json!([{"id": id, "name": "메모.txt", "size": 5}]));
    assert!(history["entries"][1]["text"].as_str().unwrap().contains("(5 bytes): "), "{history}");
}

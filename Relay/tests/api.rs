//! Exercises the HTTP layer with a fake starter. Does not use the real CLI or the network.
//! No token. Access is guarded by relative addresses (loopback, Tailscale) and browser-request checks.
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
use airis_relay::work::{WorkKind, WorkUpdate, clip};
use axum::Router;
use axum::body::{Body, BodyDataStream, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request, StatusCode};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, sleep, timeout};
use tower::ServiceExt;

/// Extra headers added to the default Host header.
fn with<'a>(extra: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
    let mut all = vec![("host", BIND)];
    all.extend_from_slice(extra);
    all
}

/// The address the server is bound to. It is not actually opened; it is used for the Host check.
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

/// An adapter that echoes back the text it receives.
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
    rig_with(echo())
}

fn rig_with(starter: Starter) -> Rig {
    let dir = temp();
    let manager = Manager::open(Options::new(dir.join("state"), "/tmp"), starter).unwrap();
    let (stop, stopped) = watch::channel(false);
    let mut models = Sources::new(&dir);
    models.claude_bin = dir.join("claude");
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
        delegate: dir.join("delegate.sock"),
        stop: stopped,
        models,
        push: Push::open(&dir.join("push"), None, None, Endpoints::default()).unwrap(),
    });
    Rig { router, manager, stop, dir }
}

impl Rig {
    /// Sends like a real client. Host is the bound address, and if there is a body, adds JSON and Content-Length.
    /// `auth` is the Authorization sent by old clients; it must be ignored.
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

    /// Sends the headers as given. Used to build requests that imitate a browser or have no Host.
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
        // The conversation event stream sends one line right after opening (iOS must be able to tell the connection is open).
        if status == StatusCode::OK && path.starts_with("/v1/events") {
            assert_eq!(chunk(&mut stream).await, ": connected\n\n");
        }
        (status, stream)
    }

    /// A request with a raw body (file upload). Length and type are set in the headers.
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
    // An old client's Authorization is ignored whether it is correct or not. The header may be absent.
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
    // Loopback and Tailscale (IPv4, IPv6, and IPv4-mapped IPv6) are accepted.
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
    // Cross-origin requests and requests coming from a page.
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
    // Rejects requests whose Host is not the bound address (including DNS rebinding).
    for bad_host in [Some("evil.example:18788"), Some("127.0.0.1"), Some("127.0.0.1:80"), Some("127.0.0.2:18788"), None] {
        let headers: Vec<(&str, &str)> = bad_host.map(|h| ("host", h)).into_iter().collect();
        let (status, ..) = rig.send("GET", "/v1/conversations", &headers, ip, "").await;
        assert_eq!(status, StatusCode::FORBIDDEN, "{bad_host:?}");
    }
    // A non-JSON body gets 415. Same when the header is absent.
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
    // Same for a body sent with Transfer-Encoding.
    let (status, ..) = rig.send("POST", "/v1/conversations", &with(&[("transfer-encoding", "chunked"), ("content-type", "text/plain")]), ip, body).await;
    assert_eq!(status, StatusCode::UNSUPPORTED_MEDIA_TYPE);
    // Rejects the same header sent twice.
    let (status, ..) = rig.send("GET", "/v1/conversations", &[("host", BIND), ("host", BIND)], ip, "").await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    // Even a browser-like request is fine if it has no Origin and Sec-Fetch-Site is none.
    let (status, ..) = rig.send("GET", "/v1/conversations", &with(&[("sec-fetch-site", "none")]), ip, "").await;
    assert_eq!(status, StatusCode::OK);
}

#[tokio::test]
async fn normal_requests_pass_the_browser_checks() {
    let rig = rig();
    let ip = [127, 0, 0, 1];
    let id = rig.create().await;
    // Shapes the app sends: a JSON body (including with charset), a POST with an empty body, a POST with an empty JSON body, and a DELETE without a body.
    let json_charset = [("host", BIND), ("content-type", "application/json; charset=utf-8")];
    let body = r#"{"text":"안녕"}"#;
    let length = body.len().to_string();
    let mut with_length = json_charset.to_vec();
    with_length.push(("content-length", length.as_str()));
    let (status, _, out) = rig.send("POST", &format!("/v1/conversations/{id}/messages"), &with_length, ip, body).await;
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&to_bytes(out, 1 << 20).await.unwrap()));
    // OkHttp adds application/json even to an empty body and sends Content-Length: 0.
    let zero = [("host", BIND), ("content-type", "application/json"), ("content-length", "0")];
    let (status, ..) = rig.send("POST", &format!("/v1/conversations/{id}/interrupt"), &zero, ip, "").await;
    assert_eq!(status, StatusCode::OK);
    // A POST without a body (no Content-Type) is also accepted.
    let (status, ..) = rig.send("POST", &format!("/v1/conversations/{id}/interrupt"), &[("host", BIND)], ip, "").await;
    assert_eq!(status, StatusCode::OK);
    // Downloading the APK by typing the address directly into a phone browser.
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
    let engine = format!("/v1/conversations/{id}/engine");
    for (method, path, body, status) in [
        ("POST", messages.as_str(), "{", StatusCode::BAD_REQUEST),
        ("POST", messages.as_str(), r#"{"text":" "}"#, StatusCode::BAD_REQUEST),
        ("POST", "/v1/conversations", r#"{"engine":"other"}"#, StatusCode::BAD_REQUEST),
        // The removed engine is rejected like any unknown one, on create and on switch.
        ("POST", "/v1/conversations", r#"{"engine":"grok"}"#, StatusCode::BAD_REQUEST),
        ("POST", engine.as_str(), r#"{"engine":"grok"}"#, StatusCode::BAD_REQUEST),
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
    // On the ninth, only the oldest one is ended.
    let (status, mut slow) = rig.stream("/v1/events").await;
    assert_eq!(status, StatusCode::OK);
    assert!(timeout(WAIT, streams[0].next()).await.expect("oldest not ended").is_none());
    assert!(timeout(Duration::from_millis(100), streams[1].next()).await.is_err());
    // A finished stream frees its slot, so closing one and opening a new one pushes nothing out.
    drop(streams.pop());
    let _another = rig.stream("/v1/events").await;
    assert!(timeout(Duration::from_millis(100), streams[1].next()).await.is_err());

    // Even if notifications pile up while nobody reads them, the manager does not stop.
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

    // Links and folders are not emitted.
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
    // Returns what was remembered.
    assert_eq!(rig.call("GET", "/v1/models", "").await.1, got);
    assert_eq!(std::fs::read_to_string(rig.dir.join("claude-runs")).unwrap(), "run\n");
}

#[tokio::test]
async fn usage_route() {
    let rig = rig();
    let (status, ..) = rig.raw("GET", "/v1/usage", None, [10, 0, 0, 5], "").await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    script(rig.dir.join("claude"), "exit 1");
    script(rig.dir.join("codex"), "exec sleep 60");
    let (status, headers, body) = rig.raw("GET", "/v1/usage?refresh=1", None, [127, 0, 0, 1], "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["cache-control"], "no-store");
    let got: Value = serde_json::from_slice(&to_bytes(body, 1 << 16).await.unwrap()).unwrap();
    assert!(got["time"].as_u64().is_some());
    let providers = got["providers"].as_array().unwrap();
    let engines: Vec<&str> = providers.iter().map(|p| p["engine"].as_str().unwrap()).collect();
    assert_eq!(engines, ["claude", "codex"]);
    assert_eq!((providers[0]["ok"].clone(), providers[0]["limits"].clone()), (json!(false), json!([])));
    assert_eq!((providers[1]["ok"].clone(), providers[1]["error"].clone()), (json!(false), json!("Timed out.")));
}

#[tokio::test]
async fn models_unknown() {
    let rig = rig();
    // claude is missing and the codex file is broken.
    std::fs::write(rig.dir.join("models_cache.json"), "{").unwrap();
    let (status, got) = rig.call("GET", "/v1/models", "").await;
    assert_eq!((status, got), (StatusCode::OK, json!({"claude": [], "codex": []})));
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
        if history["entries"].as_array().unwrap().iter().any(|e| e["text"] == "Conversation compacted.") {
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
    // A number imitating a path and a nonexistent number are not found.
    for path in ["/v1/attachments/%2E%2E%2Fx".to_string(), format!("/v1/attachments/{}", "0".repeat(32))] {
        let (status, _, body) = rig.bytes("GET", &path, None, &[], Vec::new()).await;
        let error: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!((status, error["error"].as_str()), (StatusCode::NOT_FOUND, Some("not_found")), "{path}");
    }

    // Even if the name contains a path, it is stored inside the number's folder.
    let (_, _, body) = rig.bytes("POST", "/v1/attachments?name=..%2F..%2Fetc%2Fpasswd", octet, &[], b"x".to_vec()).await;
    let tricky: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(tricky["name"], "../../etc/passwd");
    let folder = rig.dir.join("state/attachments").join(tricky["id"].as_str().unwrap());
    assert_eq!(std::fs::read_to_string(folder.join("name")).unwrap(), "../../etc/passwd");
    let stored: Vec<_> = std::fs::read_dir(&folder).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(stored.len(), 2, "{stored:?}");

    // Body type, empty file, size limit.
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

    // Requests from a browser and requests from other addresses are blocked.
    let (status, _, _) = rig.bytes("POST", upload, octet, &[("origin", "https://evil.example")], b"x".to_vec()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = rig.bytes("GET", &format!("/v1/attachments/{id}"), None, &[("sec-fetch-site", "cross-site")], Vec::new()).await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    let (status, _, _) = rig.send("POST", upload, &[("host", BIND), ("content-type", "application/octet-stream"), ("content-length", "1")], [8, 8, 8, 8], "x").await;
    assert_eq!(status, StatusCode::FORBIDDEN);

    // Attached by number when sending. The history keeps the name and size; the CLI gets the path.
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

/// An adapter whose reply has one command: it starts, then gets its result.
fn working() -> Starter {
    Arc::new(|_, _| {
        Box::pin(async {
            let (commands, mut command_rx) = mpsc::unbounded_channel();
            let (tx, events) = mpsc::unbounded_channel();
            tokio::spawn(async move {
                while let Some(command) = command_rx.recv().await {
                    let Command::Send(_) = command else { break };
                    let _ = tx.send(Event::TurnStarted);
                    let mut start = WorkUpdate::new(0, WorkKind::Command, "Say hi");
                    start.detail.command = Some(clip("echo hi", 8192, 0));
                    let _ = tx.send(Event::Work(Box::new(start)));
                    let mut end = WorkUpdate::new(0, WorkKind::Command, "Say hi");
                    end.ok = Some(true);
                    end.detail.output = Some(clip("hi\n", 16384, 16384));
                    let _ = tx.send(Event::Work(Box::new(end)));
                    let _ = tx.send(Event::Done(Box::new(Done { ok: true, text: "ok".into(), ..Done::default() })));
                }
            });
            Ok(Handle { commands, events })
        })
    })
}

#[tokio::test]
async fn work_is_streamed_as_summaries_and_detail_is_a_route() {
    let rig = rig_with(working());
    let (status, mut stream) = rig.stream("/v1/events").await;
    assert_eq!(status, StatusCode::OK);
    let id = rig.create().await;
    let path = format!("/v1/conversations/{id}");
    let (status, _) = rig.call("POST", &format!("{path}/messages"), r#"{"text":"go"}"#).await;
    assert_eq!(status, StatusCode::OK);

    let mut works = Vec::new();
    loop {
        let e = event(&mut stream).await;
        if e["type"] == "work" {
            works.push(e.clone());
        }
        if e["type"] == "done" {
            break;
        }
    }
    assert_eq!(works.len(), 2, "{works:?}");
    assert_eq!((works[0]["index"].as_u64(), works[0]["item"]["kind"].as_str()), (Some(0), Some("command")));
    assert!(works[0]["item"].get("ok").is_none());
    assert_eq!(works[1]["item"]["ok"], true);
    // Live events carry the summary only.
    assert!(works[1]["item"].get("output").is_none() && works[0]["item"].get("command").is_none());
    let item = works[0]["item"]["id"].as_str().unwrap().to_string();

    let (_, history) = rig.call("GET", &path, "").await;
    let reply = history["entries"].as_array().unwrap().last().unwrap().clone();
    assert_eq!((reply["work"][0]["id"].as_str(), reply["work"][0]["ok"].as_bool()), (Some(item.as_str()), Some(true)));

    let (status, headers, body) = rig.bytes("GET", &format!("{path}/work/{item}"), None, &[], Vec::new()).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["cache-control"], "no-store");
    let detail: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!((detail["command"]["text"].as_str(), detail["output"]["text"].as_str()), (Some("echo hi"), Some("hi\n")));
    let (status, error) = rig.call("GET", &format!("{path}/work/{}", "0".repeat(32)), "").await;
    assert_eq!((status, error["error"].as_str()), (StatusCode::NOT_FOUND, Some("not_found")));
    let (status, error) = rig.call("GET", &format!("/v1/conversations/999/work/{item}"), "").await;
    assert_eq!((status, error["error"].as_str()), (StatusCode::NOT_FOUND, Some("not_found")));
}


/// An adapter whose turn does not end by itself: it stops only when interrupted.
fn hanging() -> Starter {
    Arc::new(|_, _| {
        Box::pin(async {
            let (commands, mut command_rx) = mpsc::unbounded_channel();
            let (tx, events) = mpsc::unbounded_channel();
            tokio::spawn(async move {
                while let Some(command) = command_rx.recv().await {
                    match command {
                        Command::Send(_) => {
                            let _ = tx.send(Event::TurnStarted);
                        }
                        Command::Interrupt => {
                            let _ = tx.send(Event::Done(Box::new(Done { stopped: true, ..Done::default() })));
                        }
                        _ => break,
                    }
                }
            });
            Ok(Handle { commands, events })
        })
    })
}

/// The conversation's info as the server now sees it, once `until` holds.
async fn info_when(rig: &Rig, path: &str, until: impl Fn(&Value) -> bool) -> Value {
    timeout(WAIT, async {
        loop {
            let (_, body) = rig.call("GET", path, "").await;
            if until(&body["info"]) {
                return body["info"].clone();
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("state not reached")
}

#[tokio::test]
async fn held_messages_over_http() {
    let rig = rig_with(hanging());
    let id = rig.create().await;
    let path = format!("/v1/conversations/{id}");
    let messages = format!("{path}/messages");
    let (status, body) = rig.call("POST", &messages, r#"{"text":"go"}"#).await;
    assert_eq!((status, body), (StatusCode::OK, json!({"ok": true})));

    // Held: the response names it, and the conversation lists it.
    let (status, body) = rig.call("POST", &messages, r#"{"text":"later","queue":true}"#).await;
    assert_eq!(status, StatusCode::OK);
    let first = body["queued"].as_str().unwrap().to_string();
    assert_eq!((body["ok"].clone(), first.len()), (json!(true), 32));
    let (_, body) = rig.call("POST", &messages, r#"{"text":"next","queue":true}"#).await;
    let second = body["queued"].as_str().unwrap().to_string();
    let info = info_when(&rig, &path, |i| i["queued"].as_array().is_some_and(|q| q.len() == 2)).await;
    assert_eq!((info["queued"][0]["id"].clone(), info["queued"][0]["text"].clone()), (json!(first), json!("later")));
    assert!(info["queued"][0]["created"].is_u64() && info["queued"][0]["attachments"].is_array());
    assert!(info.get("queue_paused").is_none(), "{info}");
    let (_, history) = rig.call("GET", &path, "").await;
    assert!(history["entries"].as_array().unwrap().iter().all(|e| e["text"] != "later"));

    // Unknown message or conversation: 404.
    let unknown = format!("{path}/queue/{}", "0".repeat(32));
    assert_eq!(rig.call("DELETE", &unknown, "").await.0, StatusCode::NOT_FOUND);
    assert_eq!(rig.call("POST", &format!("{path}/queue/nope/send"), "").await.0, StatusCode::NOT_FOUND);
    assert_eq!(rig.call("DELETE", &format!("/v1/conversations/999/queue/{first}"), "").await.0, StatusCode::NOT_FOUND);

    // Remove one.
    let (status, body) = rig.call("DELETE", &format!("{path}/queue/{first}"), "").await;
    assert_eq!((status, body), (StatusCode::OK, json!({"ok": true})));

    // Interrupt keeps the held message and pauses the queue.
    assert_eq!(rig.call("POST", &format!("{path}/interrupt"), "").await.0, StatusCode::OK);
    let paused = info_when(&rig, &path, |i| i["queue_paused"] == json!(true)).await;
    assert_eq!(paused["queued"][0]["id"], json!(second));

    // Sending one now resumes the queue and sends it at once.
    let (status, body) = rig.call("POST", &format!("{path}/queue/{second}/send"), "").await;
    assert_eq!((status, body), (StatusCode::OK, json!({"ok": true})));
    let resumed = info_when(&rig, &path, |i| i.get("queued").is_none()).await;
    assert!(resumed.get("queue_paused").is_none());
    assert_eq!(resumed["state"], "running");

    // Twenty are held while the turn runs; the 21st is refused.
    for i in 0..20 {
        let (status, body) = rig.call("POST", &messages, &json!({"text": format!("m{i}"), "queue": true}).to_string()).await;
        assert_eq!(status, StatusCode::OK, "{body}");
    }
    let (status, body) = rig.call("POST", &messages, r#"{"text":"21st","queue":true}"#).await;
    assert_eq!((status, body["error"].as_str()), (StatusCode::TOO_MANY_REQUESTS, Some("full")));
}

#[tokio::test]
async fn delegate_notice_endpoint_checks_state_and_deduplicates() {
    let r = rig();
    let id = r.manager.create(Engine::Codex, None, Some("custom".into()), None).await.unwrap().id;
    let path = format!("/v1/conversations/{id}/delegate-notices");
    let notice = json!({"job_id":"job-1","task_id":"task","state":"succeeded"});
    assert_eq!(r.call("POST", &path, &notice.to_string()).await.0, StatusCode::OK);
    assert_eq!(r.call("POST", &path, &notice.to_string()).await.0, StatusCode::OK);
    let mut invalid = notice.clone();
    invalid["state"] = json!("cancelled");
    assert_eq!(r.call("POST", &path, &invalid.to_string()).await.0, StatusCode::BAD_REQUEST);
    let snapshot = r.manager.history(id, 0).await.unwrap();
    assert_eq!(snapshot.info.model.as_deref(), Some("custom"));
    assert_eq!(snapshot.entries.iter().filter(|e| e.role == airis_relay::sessions::Role::User).count(), 1);
    assert!(snapshot.entries[0].text.contains("승인이 아닙니다"));
}

#[tokio::test]
async fn schedule_endpoints_validate_list_and_cancel() {
    let r = rig();
    let id = r.manager.create(Engine::Claude, None, None, None).await.unwrap().id;
    let path = format!("/v1/conversations/{id}/schedules");
    for input in [json!({"delay_seconds":1,"text":"early"}),
        json!({"delay_seconds":60,"at":123,"text":"ambiguous"}), json!({"delay_seconds":60,"text":""})] {
        assert_eq!(r.call("POST", &path, &input.to_string()).await.0, StatusCode::BAD_REQUEST);
    }
    let (status, _) = r.call("POST", &path, &json!({"delay_seconds":60,"text":"check"}).to_string()).await;
    assert_eq!(status, StatusCode::OK);
    let items = r.manager.schedule_list(id).await.unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(r.call("GET", &path, "").await.0, StatusCode::OK);
    assert_eq!(r.call("DELETE", &format!("{path}/{}", items[0].id), "").await.0, StatusCode::OK);
    assert!(r.manager.schedule_list(id).await.unwrap().is_empty());
}

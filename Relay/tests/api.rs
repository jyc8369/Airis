//! 가짜 starter로 HTTP 층을 시험한다. 진짜 CLI와 네트워크는 쓰지 않는다.
use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use airis_relay::adapter::{Command, Done, Event, Handle};
use airis_relay::api::{Config, MAX_BODY, MAX_DOWNLOADS, MAX_STREAMS, load_token, router};
use airis_relay::models::Sources;
use airis_relay::sessions::{Engine, Manager, Options, Starter};
use axum::Router;
use axum::body::{Body, BodyDataStream, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request, StatusCode};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tokio::time::{Instant, timeout};
use tower::ServiceExt;

const TOKEN: &str = "abcdefghijklmnopqrstuvwxyz234567";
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
                while let Some(Command::Send(text)) = command_rx.recv().await {
                    let _ = tx.send(Event::Session("secret-session".into()));
                    let _ = tx.send(Event::TurnStarted);
                    let _ = tx.send(Event::Text(text.clone()));
                    let _ = tx.send(Event::Done(Box::new(Done { ok: true, text, ..Done::default() })));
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
    models.codex_cache = dir.join("models_cache.json");
    models.timeout = Duration::from_secs(2);
    let router = router(Config {
        manager: manager.clone(),
        token: TOKEN.into(),
        status_token: "status-token-status-token-x".into(),
        apk: dir.join("airis.apk"),
        stop: stopped,
        models,
    });
    Rig { router, manager, stop, dir }
}

impl Rig {
    async fn raw(
        &self,
        method: &str,
        path: &str,
        auth: Option<&str>,
        ip: [u8; 4],
        body: impl Into<Body>,
    ) -> (StatusCode, HeaderMap, Body) {
        let mut request = Request::builder().method(method).uri(path);
        if let Some(auth) = auth {
            request = request.header("authorization", auth);
        }
        let mut request = request.body(body.into()).unwrap();
        request.extensions_mut().insert(ConnectInfo(SocketAddr::from((ip, 1000))));
        let response = self.router.clone().oneshot(request).await.unwrap();
        (response.status(), response.headers().clone(), response.into_body())
    }

    async fn call(&self, method: &str, path: &str, body: &str) -> (StatusCode, Value) {
        let auth = format!("Bearer {TOKEN}");
        let (status, _, out) = self.raw(method, path, Some(&auth), [10, 0, 0, 1], body.to_string()).await;
        let bytes = to_bytes(out, 4 << 20).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn stream(&self, path: &str) -> (StatusCode, BodyDataStream) {
        let auth = format!("Bearer {TOKEN}");
        let (status, _, out) = self.raw("GET", path, Some(&auth), [10, 0, 0, 1], "").await;
        (status, out.into_data_stream())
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
async fn auth() {
    let rig = rig();
    for auth in [None, Some("Bearer wrong"), Some(TOKEN), Some("Bearer abcdefghijklmnopqrstuvwxyz23456")] {
        for path in ["/v1/conversations", "/v1/events", "/v1/conversations/1"] {
            let (status, headers, _) = rig.raw("GET", path, auth, [10, 0, 0, 2], "").await;
            assert_ne!(status, StatusCode::OK);
            assert!(headers.keys().all(|k| !k.as_str().starts_with("access-control")));
        }
    }
    // 위에서 아홉 번 틀렸다(헤더 없는 것은 빼고). 열 번 넘게 틀리면 429지만, 맞는 토큰은 늘 받는다.
    let (status, ..) = rig.raw("GET", "/v1/conversations", Some("Bearer wrong"), [10, 0, 0, 2], "").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    let (status, ..) = rig.raw("GET", "/v1/conversations", Some("Bearer wrong"), [10, 0, 0, 2], "").await;
    assert_eq!(status, StatusCode::TOO_MANY_REQUESTS);
    let good = format!("Bearer {TOKEN}");
    let (status, ..) = rig.raw("GET", "/v1/conversations", Some(&good), [10, 0, 0, 2], "").await;
    assert_eq!(status, StatusCode::OK);
    // 헤더 없는 요청은 세지 않는다.
    for _ in 0..30 {
        let (status, ..) = rig.raw("GET", "/v1/conversations", None, [10, 0, 0, 4], "").await;
        assert_eq!(status, StatusCode::UNAUTHORIZED);
    }
    let (status, ..) = rig.raw("GET", "/v1/conversations", Some("Bearer wrong"), [10, 0, 0, 4], "").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);
    assert_eq!(rig.call("GET", "/v1/conversations", "").await, (StatusCode::OK, json!([])));
    let (status, _, body) = rig.raw("GET", "/v1/health", None, [10, 0, 0, 2], "").await;
    assert_eq!(status, StatusCode::OK);
    let health: Value = serde_json::from_slice(&to_bytes(body, 1000).await.unwrap()).unwrap();
    assert_eq!(health["ok"], true);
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
    assert_eq!(rig.raw("GET", "/apk", None, [10, 0, 0, 3], "").await.0, StatusCode::NOT_FOUND);
    let content = vec![7u8; 200_000];
    std::fs::write(rig.dir.join("airis.apk"), &content).unwrap();
    let (status, headers, body) = rig.raw("GET", "/apk", None, [10, 0, 0, 3], "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-length"], "200000");
    assert_eq!(to_bytes(body, 1 << 20).await.unwrap(), content);

    let mut open = Vec::new();
    for _ in 0..MAX_DOWNLOADS {
        let (status, _, body) = rig.raw("GET", "/apk", None, [10, 0, 0, 3], "").await;
        assert_eq!(status, StatusCode::OK);
        open.push(body);
    }
    assert_eq!(rig.raw("GET", "/apk", None, [10, 0, 0, 3], "").await.0, StatusCode::TOO_MANY_REQUESTS);
    drop(open);
    assert_eq!(rig.raw("GET", "/apk", None, [10, 0, 0, 3], "").await.0, StatusCode::OK);

    // 링크와 폴더는 내지 않는다.
    let apk = rig.dir.join("airis.apk");
    std::fs::rename(&apk, rig.dir.join("real")).unwrap();
    std::os::unix::fs::symlink(rig.dir.join("real"), &apk).unwrap();
    assert_eq!(rig.raw("GET", "/apk", None, [10, 0, 0, 3], "").await.0, StatusCode::NOT_FOUND);
    std::fs::remove_file(&apk).unwrap();
    std::fs::create_dir(&apk).unwrap();
    assert_eq!(rig.raw("GET", "/apk", None, [10, 0, 0, 3], "").await.0, StatusCode::NOT_FOUND);
}

fn script(path: PathBuf, body: &str) {
    std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

#[tokio::test]
async fn models() {
    let rig = rig();
    let (status, ..) = rig.raw("GET", "/v1/models", None, [10, 0, 0, 5], "").await;
    assert_eq!(status, StatusCode::UNAUTHORIZED);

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
async fn models_unknown() {
    let rig = rig();
    // claude는 없고, grok은 답하지 않고, codex 파일은 깨졌다.
    script(rig.dir.join("grok"), "exec sleep 60");
    std::fs::write(rig.dir.join("models_cache.json"), "{").unwrap();
    let (status, got) = rig.call("GET", "/v1/models", "").await;
    assert_eq!((status, got), (StatusCode::OK, json!({"claude": [], "codex": [], "grok": []})));
}

#[test]
fn token_file() {
    let dir = temp().join("etc");
    let path = dir.join("token");
    let token = load_token(&path).unwrap();
    assert_eq!(token.len(), 32);
    assert!(token.bytes().all(|b| b.is_ascii_lowercase() || (b'2'..=b'7').contains(&b)));
    let mode = |p: &PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!((mode(&dir), mode(&path)), (0o700, 0o600));
    assert_eq!(load_token(&path).unwrap(), token);
    std::fs::write(&path, "\n").unwrap();
    assert!(load_token(&path).is_err());
}

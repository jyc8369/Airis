//! 상태 API를 가짜 starter로 시험한다. 토큰이 나뉘어 있는지, 상태 전이가 흐름으로 가는지, 흐름 수 한도.
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use airis_relay::adapter::{Command, Done, Event, Handle};
use airis_relay::api::{Config, router};
use airis_relay::models::Sources;
use airis_relay::sessions::{Manager, Options, Starter};
use axum::Router;
use axum::body::{Body, BodyDataStream, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request, StatusCode};
use futures_util::StreamExt;
use serde_json::Value;
use tokio::sync::{Notify, mpsc, watch};
use tokio::time::timeout;
use tower::ServiceExt;

const TOKEN: &str = "abcdefghijklmnopqrstuvwxyz234567";
const STATUS: &str = "status-token-status-token-x";
const WAIT: Duration = Duration::from_secs(5);

fn temp() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("s-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// 말을 받으면 시작만 알리고, `release`가 올 때까지 끝내지 않는 어댑터.
fn hold(release: Arc<Notify>) -> Starter {
    Arc::new(move |_, _| {
        let release = release.clone();
        Box::pin(async move {
            let (commands, mut command_rx) = mpsc::unbounded_channel();
            let (tx, events) = mpsc::unbounded_channel();
            tokio::spawn(async move {
                while let Some(Command::Send(text)) = command_rx.recv().await {
                    let _ = tx.send(Event::TurnStarted);
                    release.notified().await;
                    let _ = tx.send(Event::Done(Box::new(Done { ok: true, text, ..Done::default() })));
                }
            });
            Ok(Handle { commands, events })
        })
    })
}

struct Rig {
    router: Router,
    release: Arc<Notify>,
    _stop: watch::Sender<bool>,
}

fn rig() -> Rig {
    let dir = temp();
    let release = Arc::new(Notify::new());
    let manager = Manager::open(Options::new(dir.join("state"), "/tmp"), hold(release.clone())).unwrap();
    let (stop, stopped) = watch::channel(false);
    let router = router(Config {
        manager,
        token: TOKEN.into(),
        status_token: STATUS.into(),
        apk: dir.join("airis.apk"),
        stop: stopped,
        models: Sources::new(&dir),
    });
    Rig { router, release, _stop: stop }
}

fn ip(last: u8) -> SocketAddr {
    SocketAddr::from(([10, 0, 0, last], 1000))
}

impl Rig {
    async fn raw(&self, method: &str, path: &str, auth: Option<&str>, from: u8, body: &str) -> (StatusCode, HeaderMap, Body) {
        let mut request = Request::builder().method(method).uri(path);
        if let Some(auth) = auth {
            request = request.header("authorization", auth);
        }
        let mut request = request.body(Body::from(body.to_string())).unwrap();
        request.extensions_mut().insert(ConnectInfo(ip(from)));
        let response = self.router.clone().oneshot(request).await.unwrap();
        (response.status(), response.headers().clone(), response.into_body())
    }

    async fn main_call(&self, method: &str, path: &str, body: &str) -> (StatusCode, Value) {
        let auth = format!("Bearer {TOKEN}");
        let (status, _, out) = self.raw(method, path, Some(&auth), 30, body).await;
        let bytes = to_bytes(out, 4 << 20).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn status_get(&self) -> Value {
        let auth = format!("Bearer {STATUS}");
        let (status, _, out) = self.raw("GET", "/v1/status", Some(&auth), 31, "").await;
        assert_eq!(status, StatusCode::OK);
        serde_json::from_slice(&to_bytes(out, 1 << 20).await.unwrap()).unwrap()
    }

    async fn status_stream(&self, from: u8) -> BodyDataStream {
        let auth = format!("Bearer {STATUS}");
        let (status, headers, out) = self.raw("GET", "/v1/status/events", Some(&auth), from, "").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers["cache-control"], "no-store");
        out.into_data_stream()
    }

    async fn create_and_send(&self) {
        let (status, value) = self.main_call("POST", "/v1/conversations", r#"{"engine":"claude"}"#).await;
        assert_eq!(status, StatusCode::OK, "{value}");
        let id = value["id"].as_u64().unwrap();
        let (status, value) =
            self.main_call("POST", &format!("/v1/conversations/{id}/messages"), r#"{"text":"hi"}"#).await;
        assert_eq!(status, StatusCode::OK, "{value}");
    }
}

/// 다음 `data:` 줄을 읽는다. 끝났으면 `None`.
async fn next_status(stream: &mut BodyDataStream, buf: &mut String) -> Option<Value> {
    loop {
        if let Some(end) = buf.find("\n\n") {
            let block = buf[..end].to_string();
            buf.drain(..end + 2);
            if let Some(data) = block.lines().find_map(|l| l.strip_prefix("data: ")) {
                return Some(serde_json::from_str(data).unwrap());
            }
            continue;
        }
        let chunk = timeout(WAIT, stream.next()).await.expect("no event")?.unwrap();
        buf.push_str(std::str::from_utf8(&chunk).unwrap());
    }
}

/// 조건에 맞는 상태가 올 때까지 읽는다.
async fn until(stream: &mut BodyDataStream, buf: &mut String, state: &str) -> Value {
    loop {
        let value = next_status(stream, buf).await.expect("ended");
        if value["state"] == state {
            return value;
        }
    }
}

#[tokio::test]
async fn tokens_are_separate() {
    let rig = rig();
    let main = format!("Bearer {TOKEN}");
    let status = format!("Bearer {STATUS}");

    let (code, headers, out) = rig.raw("GET", "/v1/status", Some(&status), 40, "").await;
    assert_eq!(code, StatusCode::OK);
    assert_eq!(headers["cache-control"], "no-store");
    let body: Value = serde_json::from_slice(&to_bytes(out, 1 << 20).await.unwrap()).unwrap();
    assert_eq!(body["version"], 1);
    assert_eq!(body["state"], "idle");
    assert_eq!(body["sources"][0]["name"], "app");
    assert_eq!(body["sources"][0]["active"], 0);

    // 상태 경로는 접속 토큰을 받지 않는다.
    for path in ["/v1/status", "/v1/status/events"] {
        let (code, ..) = rig.raw("GET", path, Some(&main), 41, "").await;
        assert_eq!(code, StatusCode::UNAUTHORIZED, "{path}");
        let (code, ..) = rig.raw("GET", path, None, 41, "").await;
        assert_eq!(code, StatusCode::UNAUTHORIZED, "{path}");
    }
    // 나머지 경로는 상태 토큰을 받지 않는다.
    for path in ["/v1/conversations", "/v1/conversations/1", "/v1/events", "/v1/models"] {
        let (code, ..) = rig.raw("GET", path, Some(&status), 42, "").await;
        assert_eq!(code, StatusCode::UNAUTHORIZED, "{path}");
    }
    // 접속 토큰은 여전히 나머지 경로에서 통한다.
    let (code, ..) = rig.raw("GET", "/v1/conversations", Some(&main), 42, "").await;
    assert_eq!(code, StatusCode::OK);
}

#[tokio::test]
async fn wrong_tokens_are_rate_limited_on_status() {
    let rig = rig();
    for _ in 0..10 {
        let (code, ..) = rig.raw("GET", "/v1/status", Some("Bearer wrong"), 50, "").await;
        assert_eq!(code, StatusCode::UNAUTHORIZED);
    }
    let (code, ..) = rig.raw("GET", "/v1/status", Some("Bearer wrong"), 50, "").await;
    assert_eq!(code, StatusCode::TOO_MANY_REQUESTS);
    // 맞는 상태 토큰은 늘 받는다.
    let (code, ..) = rig.raw("GET", "/v1/status", Some(&format!("Bearer {STATUS}")), 50, "").await;
    assert_eq!(code, StatusCode::OK);
}

#[tokio::test]
async fn idle_working_idle_is_pushed() {
    let rig = rig();
    let mut stream = rig.status_stream(60).await;
    let mut buf = String::new();

    let first = next_status(&mut stream, &mut buf).await.unwrap();
    assert_eq!(first["state"], "idle");
    assert_eq!(first["sources"][0]["active"], 0);
    let idle_since = first["since"].as_u64().unwrap();

    rig.create_and_send().await;
    let working = until(&mut stream, &mut buf, "working").await;
    assert_eq!(working["sources"][0]["state"], "working");
    assert_eq!(working["sources"][0]["active"], 1);
    assert!(working["since"].as_u64().unwrap() >= idle_since);
    assert_eq!(rig.status_get().await["state"], "working");

    rig.release.notify_one();
    let idle = until(&mut stream, &mut buf, "idle").await;
    assert_eq!(idle["sources"][0]["active"], 0);
    assert!(idle["since"].as_u64().unwrap() >= working["since"].as_u64().unwrap());
    assert_eq!(rig.status_get().await["state"], "idle");
}

#[tokio::test]
async fn status_streams_are_limited_to_four() {
    let rig = rig();
    let mut streams = Vec::new();
    for from in 61..65 {
        let mut stream = rig.status_stream(from).await;
        let mut buf = String::new();
        assert_eq!(next_status(&mut stream, &mut buf).await.unwrap()["state"], "idle");
        streams.push((stream, buf));
    }
    // 다섯째가 열리면 가장 오래된 흐름이 끝난다.
    let mut fifth = rig.status_stream(65).await;
    let mut fifth_buf = String::new();
    assert_eq!(next_status(&mut fifth, &mut fifth_buf).await.unwrap()["state"], "idle");

    let (oldest, _) = &mut streams[0];
    let ended = timeout(WAIT, oldest.next()).await.expect("oldest stream stayed open");
    assert!(ended.is_none());

    // 남은 흐름은 아직 살아 있고 변화를 받는다.
    rig.create_and_send().await;
    until(&mut fifth, &mut fifth_buf, "working").await;
    rig.release.notify_one();
    until(&mut fifth, &mut fifth_buf, "idle").await;
}

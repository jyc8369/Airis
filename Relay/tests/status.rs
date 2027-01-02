//! Tests the status API with a fake starter: whether state changes flow through, and the stream count limit.
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use airis_relay::adapter::{Command, Done, Event, Handle};
use airis_relay::api::{Config, router};
use airis_relay::models::Sources;
use airis_relay::push::{Endpoints, Push};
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

const BIND: &str = "127.0.0.1:18788";
const WAIT: Duration = Duration::from_secs(5);

fn temp() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("s-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// An adapter that, on receiving a message, only reports a start and does not finish until `release` arrives.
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
        bind: BIND.parse().unwrap(),
        apk: dir.join("airis.apk"),
        updates: dir.join("updates"),
        vault: dir.join("vault"),
        delegate: dir.join("delegate.sock"),
        stop: stopped,
        models: Sources::new(&dir),
        push: Push::open(&dir.join("push"), None, None, Endpoints::default()).unwrap(),
    });
    Rig { router, release, _stop: stop }
}

fn ip(last: u8) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, last], 1000))
}

impl Rig {
    async fn raw(&self, method: &str, path: &str, auth: Option<&str>, from: u8, body: &str) -> (StatusCode, HeaderMap, Body) {
        let mut request = Request::builder().method(method).uri(path).header("host", BIND);
        if let Some(auth) = auth {
            request = request.header("authorization", auth);
        }
        if !body.is_empty() {
            request = request.header("content-type", "application/json");
        }
        let mut request = request.body(Body::from(body.to_string())).unwrap();
        request.extensions_mut().insert(ConnectInfo(ip(from)));
        let response = self.router.clone().oneshot(request).await.unwrap();
        (response.status(), response.headers().clone(), response.into_body())
    }

    async fn main_call(&self, method: &str, path: &str, body: &str) -> (StatusCode, Value) {
        let (status, _, out) = self.raw(method, path, None, 30, body).await;
        let bytes = to_bytes(out, 4 << 20).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn status_get(&self) -> Value {
        let (status, _, out) = self.raw("GET", "/v1/status", None, 31, "").await;
        assert_eq!(status, StatusCode::OK);
        serde_json::from_slice(&to_bytes(out, 1 << 20).await.unwrap()).unwrap()
    }

    async fn status_stream(&self, from: u8) -> BodyDataStream {
        let (status, headers, out) = self.raw("GET", "/v1/status/events", None, from, "").await;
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

/// Reads the next `data:` line. `None` if finished.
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

/// Reads until a status matching the condition arrives.
async fn until(stream: &mut BodyDataStream, buf: &mut String, state: &str) -> Value {
    loop {
        let value = next_status(stream, buf).await.expect("ended");
        if value["state"] == state {
            return value;
        }
    }
}

#[tokio::test]
async fn status_needs_no_token_and_ignores_old_authorization() {
    let rig = rig();
    for auth in [None, Some("Bearer wrong"), Some("Bearer abcdefghijklmnopqrstuvwxyz234567")] {
        let (code, headers, out) = rig.raw("GET", "/v1/status", auth, 40, "").await;
        assert_eq!(code, StatusCode::OK, "{auth:?}");
        assert_eq!(headers["cache-control"], "no-store");
        let body: Value = serde_json::from_slice(&to_bytes(out, 1 << 20).await.unwrap()).unwrap();
        assert_eq!(body["version"], 1);
        assert_eq!(body["state"], "idle");
        assert_eq!(body["sources"][0]["name"], "app");
        assert_eq!(body["sources"][0]["active"], 0);
    }
    // The status stream flow is the same.
    let (code, ..) = rig.raw("GET", "/v1/status/events", Some("Bearer wrong"), 41, "").await;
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
    // When a fifth opens, the oldest stream is ended.
    let mut fifth = rig.status_stream(65).await;
    let mut fifth_buf = String::new();
    assert_eq!(next_status(&mut fifth, &mut fifth_buf).await.unwrap()["state"], "idle");

    let (oldest, _) = &mut streams[0];
    let ended = timeout(WAIT, oldest.next()).await.expect("oldest stream stayed open");
    assert!(ended.is_none());

    // The remaining streams are still alive and receive changes.
    rig.create_and_send().await;
    until(&mut fifth, &mut fifth_buf, "working").await;
    rig.release.notify_one();
    until(&mut fifth, &mut fifth_buf, "idle").await;
}

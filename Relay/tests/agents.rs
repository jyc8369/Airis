//! `GET /v1/agents` and the `delegate` status source, against a fake delegate daemon on a real Unix socket.
//! The fake answers `list_agents` with a canned reply. It can also answer with an error, with garbage, or stay silent.
use std::io::{BufRead, BufReader, Write};
use std::net::SocketAddr;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use airis_relay::adapter::{AgentUpdate, Command, Done, Event, Handle};
use airis_relay::api::{Config, router};
use airis_relay::models::Sources;
use airis_relay::push::{Endpoints, Push};
use airis_relay::sessions::{Manager, Options, Starter};
use axum::Router;
use axum::body::{Body, BodyDataStream, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request, StatusCode};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc, watch};
use tokio::time::timeout;
use tower::ServiceExt;

const BIND: &str = "127.0.0.1:18788";
const WAIT: Duration = Duration::from_secs(8);
const HOUR: i64 = 60 * 60 * 1000;

fn now() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_millis(),
    )
    .unwrap()
}

/// A short folder for the socket (Unix socket paths are limited to about 100 bytes).
fn temp() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = PathBuf::from("/tmp").join(format!(
        "airis-agents-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[derive(Clone)]
enum Answer {
    /// `{"ok":true,"result":...}`
    Result(Value),
    /// `{"ok":false,"error":...}`
    Refused,
    /// A line that is not JSON.
    Garbage,
    /// Reads the request and never answers.
    Silent,
}

#[derive(Clone)]
struct Daemon {
    answer: Arc<Mutex<Answer>>,
    calls: Arc<AtomicUsize>,
    requests: Arc<Mutex<Vec<Value>>>,
}

impl Daemon {
    fn set(&self, answer: Answer) {
        *self.answer.lock().unwrap() = answer;
    }

    fn calls(&self) -> usize {
        self.calls.load(Ordering::SeqCst)
    }
}

/// Starts a fake daemon on `socket`. It answers each connection in turn.
fn daemon(socket: &Path, answer: Answer) -> Daemon {
    let _ = std::fs::remove_file(socket);
    let listener = UnixListener::bind(socket).unwrap();
    let d = Daemon {
        answer: Arc::new(Mutex::new(answer)),
        calls: Arc::default(),
        requests: Arc::default(),
    };
    let served = d.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            let mut line = String::new();
            let Ok(reader) = stream.try_clone() else {
                continue;
            };
            if BufReader::new(reader).read_line(&mut line).is_err() {
                continue;
            }
            served.calls.fetch_add(1, Ordering::SeqCst);
            served
                .requests
                .lock()
                .unwrap()
                .push(serde_json::from_str(&line).unwrap_or(Value::Null));
            let answer = served.answer.lock().unwrap().clone();
            let _ = match answer {
                Answer::Result(result) => {
                    writeln!(stream, "{}", json!({"ok": true, "result": result}))
                }
                Answer::Refused => writeln!(stream, "{}", json!({"ok": false, "error": "refused"})),
                Answer::Garbage => writeln!(stream, "this is not json"),
                Answer::Silent => {
                    std::thread::sleep(Duration::from_secs(3));
                    Ok(())
                }
            };
        }
    });
    d
}

/// A starter that never gets a message (the app has no conversations).
fn idle() -> Starter {
    Arc::new(|_, _| {
        Box::pin(async {
            let (commands, mut command_rx) = mpsc::unbounded_channel();
            let (_tx, events) = mpsc::unbounded_channel();
            tokio::spawn(async move { while command_rx.recv().await.is_some() {} });
            Ok(Handle { commands, events })
        })
    })
}

/// Its turn ends at once, but it leaves a background sub-agent running until `release` is notified.
fn background(release: Arc<Notify>) -> Starter {
    Arc::new(move |_, _| {
        let release = release.clone();
        Box::pin(async move {
            let (commands, mut command_rx) = mpsc::unbounded_channel();
            let (tx, events) = mpsc::unbounded_channel();
            tokio::spawn(async move {
                while let Some(Command::Send(text)) = command_rx.recv().await {
                    let _ = tx.send(Event::TurnStarted);
                    let _ = tx.send(Event::Agent(AgentUpdate::Started {
                        id: "bg1".into(),
                        title: "background work".into(),
                        parent: None,
                        model: None,
                    }));
                    let _ = tx.send(Event::Agent(AgentUpdate::Detached { id: "bg1".into() }));
                    let _ = tx.send(Event::Done(Box::new(Done {
                        ok: true,
                        text,
                        ..Done::default()
                    })));
                    release.notified().await;
                    let _ = tx.send(Event::Agent(AgentUpdate::Ended {
                        id: "bg1".into(),
                        ok: true,
                    }));
                }
            });
            Ok(Handle { commands, events })
        })
    })
}

struct Rig {
    router: Router,
    daemon: Daemon,
    _stop: watch::Sender<bool>,
}

/// A relay whose daemon socket is `socket`. `answer` is what the fake daemon says at first (`None` for no daemon at all).
fn rig(starter: Starter, answer: Option<Answer>) -> Rig {
    let dir = temp();
    let socket = dir.join("delegate.sock");
    let daemon = daemon(&socket, answer.unwrap_or(Answer::Refused));
    let manager = Manager::open(Options::new(dir.join("state"), "/tmp"), starter).unwrap();
    let (stop, stopped) = watch::channel(false);
    let router = router(Config {
        manager,
        bind: BIND.parse().unwrap(),
        apk: dir.join("airis.apk"),
        updates: dir.join("updates"),
        vault: dir.join("vault"),
        delegate: socket,
        stop: stopped,
        models: Sources::new(&dir),
        push: Push::open(&dir.join("push"), None, None, Endpoints::default()).unwrap(),
    });
    Rig {
        router,
        daemon,
        _stop: stop,
    }
}

/// A rig with no daemon socket at all.
fn rig_without_daemon() -> Rig {
    let dir = temp();
    let socket = dir.join("delegate.sock");
    let manager = Manager::open(Options::new(dir.join("state"), "/tmp"), idle()).unwrap();
    let (stop, stopped) = watch::channel(false);
    let router = router(Config {
        manager,
        bind: BIND.parse().unwrap(),
        apk: dir.join("airis.apk"),
        updates: dir.join("updates"),
        vault: dir.join("vault"),
        delegate: socket,
        stop: stopped,
        models: Sources::new(&dir),
        push: Push::open(&dir.join("push"), None, None, Endpoints::default()).unwrap(),
    });
    let daemon = Daemon {
        answer: Arc::new(Mutex::new(Answer::Refused)),
        calls: Arc::default(),
        requests: Arc::default(),
    };
    Rig {
        router,
        daemon,
        _stop: stop,
    }
}

fn ip(last: u8) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, last], 1000))
}

async fn raw(
    router: &Router,
    method: &str,
    path: &str,
    from: SocketAddr,
) -> (StatusCode, HeaderMap, Body) {
    let request = Request::builder()
        .method(method)
        .uri(path)
        .header("host", BIND);
    let mut request = request.body(Body::empty()).unwrap();
    request.extensions_mut().insert(ConnectInfo(from));
    let response = router.clone().oneshot(request).await.unwrap();
    (
        response.status(),
        response.headers().clone(),
        response.into_body(),
    )
}

async fn get(router: &Router, path: &str) -> (StatusCode, HeaderMap, Value) {
    let (status, headers, body) = raw(router, "GET", path, ip(30)).await;
    let bytes = to_bytes(body, 4 << 20).await.unwrap();
    (
        status,
        headers,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

async fn agents(router: &Router) -> Value {
    let (status, headers, body) = get(router, "/v1/agents").await;
    assert_eq!(status, StatusCode::OK, "{body}");
    assert_eq!(headers["cache-control"], "no-store");
    body
}

async fn status(router: &Router) -> Value {
    let (status, headers, body) = get(router, "/v1/status").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["cache-control"], "no-store");
    body
}

/// Source by name, or `None` if it is left out.
fn source<'a>(status: &'a Value, name: &str) -> Option<&'a Value> {
    status["sources"]
        .as_array()?
        .iter()
        .find(|s| s["name"] == name)
}

/// One daemon job with all the fields the daemon sends. The text fields hold markers that must never reach the app.
fn job(id: &str, agent: &str, state: &str, updated: i64) -> Value {
    json!({
        "job_id": id,
        "task_id": format!("task-{id}"),
        "role": "implement",
        "state": state,
        "generation": 1,
        "attempt_id": "SECRET-ATTEMPT",
        "max_attempts": 3,
        "require_changes": false,
        "verify_command": "SECRET-VERIFY-COMMAND",
        "expect_files": null,
        "depends_on": ["dep-1"],
        "cancel_requested": false,
        "pid": 4242,
        "log_path": "/srv/SECRET-LOG-PATH.log",
        "summary": "SECRET-SUMMARY",
        "final_message": "SECRET-FINAL-MESSAGE",
        "error": "SECRET-ERROR",
        "instructions": "SECRET-INSTRUCTIONS",
        "created_ms": updated - 1000,
        "updated_ms": updated,
        "agent": agent,
        "model": "opus",
        "effort": "high",
        "limit": null,
        "delegate_command": "SECRET-COMMAND",
        "depth": 2,
        "verified": false,
        "workdir": "/root/work/SECRET-ROOT/Relay",
    })
}

fn reply(jobs: Vec<Value>) -> Answer {
    Answer::Result(json!({"agents": jobs, "total": jobs.len()}))
}

#[tokio::test]
async fn lists_only_allowed_fields_and_the_right_jobs() {
    let t = now();
    let rig = rig(
        idle(),
        Some(reply(vec![
            job("run", "claude", "running", t - 10 * HOUR),
            job("queue", "codex", "queued", t - 50 * HOUR),
            job("held", "claude", "held", t - 50 * HOUR),
            job("recent", "codex", "succeeded", t - HOUR),
            job("old", "claude", "succeeded", t - 25 * HOUR),
            job("failed-old", "codex", "failed", t - 48 * HOUR),
            job("other", "gemini", "running", t - HOUR),
            job("weird", "codex", "mystery", t - HOUR),
        ])),
    );
    let body = agents(&rig.router).await;
    assert_eq!(body["available"], true);
    let jobs = body["jobs"].as_array().unwrap();
    // Newest first by `updated`. Active jobs are listed even when old. Other agents and unknown states are left out.
    let ids: Vec<&str> = jobs.iter().map(|j| j["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vec!["recent", "run", "held", "queue"]);

    let first = &jobs[1];
    let keys: Vec<&str> = first
        .as_object()
        .unwrap()
        .keys()
        .map(String::as_str)
        .collect();
    let mut keys = keys;
    keys.sort_unstable();
    assert_eq!(
        keys,
        vec![
            "agent",
            "created",
            "depends_on",
            "depth",
            "id",
            "model",
            "state",
            "task_id",
            "updated",
            "workdir"
        ]
    );
    assert_eq!(first["task_id"], "task-run");
    assert_eq!(first["agent"], "claude");
    assert_eq!(first["model"], "opus");
    assert_eq!(first["state"], "running");
    assert_eq!(first["depends_on"], json!(["dep-1"]));
    assert_eq!(first["depth"], 2);
    assert_eq!(first["created"], t - 10 * HOUR - 1000);
    assert_eq!(first["updated"], t - 10 * HOUR);
    // Only the last two components of the folder.
    assert_eq!(first["workdir"], "SECRET-ROOT/Relay");

    let text = body.to_string();
    for secret in [
        "SECRET-ATTEMPT",
        "SECRET-VERIFY",
        "SECRET-LOG",
        "SECRET-SUMMARY",
        "SECRET-FINAL",
        "SECRET-ERROR",
        "SECRET-INSTRUCTIONS",
        "SECRET-COMMAND",
        "/root/work",
    ] {
        assert!(!text.contains(secret), "leaked {secret}: {text}");
    }

    // The daemon is asked for the list, with no filter that would hide active jobs.
    let asked = rig.daemon.requests.lock().unwrap().clone();
    assert_eq!(asked[0]["method"], "list_agents");
    assert_eq!(asked[0]["params"]["limit"], 500);
}

#[tokio::test]
async fn at_most_200_jobs_newest_first() {
    let t = now();
    let jobs: Vec<Value> = (0..250)
        .map(|i| job(&format!("j{i:03}"), "codex", "succeeded", t - i * 1000))
        .collect();
    let rig = rig(idle(), Some(reply(jobs)));
    let body = agents(&rig.router).await;
    let listed = body["jobs"].as_array().unwrap();
    assert_eq!(listed.len(), 200);
    assert_eq!(listed[0]["id"], "j000");
    assert_eq!(listed[199]["id"], "j199");
}

#[tokio::test]
async fn missing_refused_garbage_and_silent_daemon_all_say_unavailable() {
    // No socket file at all.
    let rig_none = rig_without_daemon();
    assert_eq!(
        agents(&rig_none.router).await,
        json!({"available": false, "jobs": []})
    );

    // The daemon answers with ok:false.
    let rig_refused = rig(idle(), Some(Answer::Refused));
    assert_eq!(
        agents(&rig_refused.router).await,
        json!({"available": false, "jobs": []})
    );

    // A reply that is not JSON.
    let rig_garbage = rig(idle(), Some(Answer::Garbage));
    assert_eq!(
        agents(&rig_garbage.router).await,
        json!({"available": false, "jobs": []})
    );

    // A reply with no `agents` list.
    let rig_shape = rig(idle(), Some(Answer::Result(json!({"nope": true}))));
    assert_eq!(
        agents(&rig_shape.router).await,
        json!({"available": false, "jobs": []})
    );

    // A daemon that never answers: gives up after 2 s.
    let rig_silent = rig(idle(), Some(Answer::Silent));
    let started = std::time::Instant::now();
    assert_eq!(
        agents(&rig_silent.router).await,
        json!({"available": false, "jobs": []})
    );
    let took = started.elapsed();
    assert!(
        took >= Duration::from_millis(1900) && took < Duration::from_millis(2900),
        "took {took:?}"
    );
}

#[tokio::test]
async fn replies_are_reused_for_two_seconds() {
    let rig = rig(
        idle(),
        Some(reply(vec![job("a", "codex", "running", now())])),
    );
    let first = agents(&rig.router).await;
    let second = agents(&rig.router).await;
    let third = agents(&rig.router).await;
    assert_eq!(first, second);
    assert_eq!(second, third);
    assert_eq!(rig.daemon.calls(), 1);

    tokio::time::sleep(Duration::from_millis(2100)).await;
    agents(&rig.router).await;
    assert_eq!(rig.daemon.calls(), 2);
}

#[tokio::test]
async fn agents_is_read_only_and_keeps_the_address_rules() {
    let rig = rig(idle(), Some(reply(vec![])));
    // POST is not a route.
    let (status, ..) = raw(&rig.router, "POST", "/v1/agents", ip(30)).await;
    assert_ne!(status, StatusCode::OK);
    // A request from outside loopback and Tailscale is refused.
    let (status, ..) = raw(
        &rig.router,
        "GET",
        "/v1/agents",
        SocketAddr::from(([203, 0, 113, 5], 1000)),
    )
    .await;
    assert_eq!(status, StatusCode::FORBIDDEN);
    assert_eq!(rig.daemon.calls(), 0);
}

#[tokio::test]
async fn status_counts_running_delegate_jobs_only() {
    let t = now();
    let rig = rig(
        idle(),
        Some(reply(vec![
            job("r1", "claude", "running", t),
            job("r2", "codex", "running", t),
            job("q1", "codex", "queued", t),
            job("h1", "claude", "held", t),
            job("done", "codex", "succeeded", t),
        ])),
    );
    let body = status(&rig.router).await;
    assert_eq!(body["state"], "working");
    assert_eq!(source(&body, "app").unwrap()["active"], 0);
    let delegate = source(&body, "delegate").expect("delegate source");
    assert_eq!(delegate["state"], "working");
    assert_eq!(delegate["active"], 2);
    // The list is not affected by the count, and the count is not affected by the list.
    assert_eq!(
        agents(&rig.router).await["jobs"].as_array().unwrap().len(),
        5
    );
}

#[tokio::test]
async fn status_is_idle_with_no_running_job_and_omitted_without_socket() {
    let t = now();
    let rig = rig(idle(), Some(reply(vec![job("q1", "codex", "queued", t)])));
    let body = status(&rig.router).await;
    assert_eq!(body["state"], "idle");
    let delegate = source(&body, "delegate").expect("delegate source");
    assert_eq!(
        delegate,
        &json!({"name": "delegate", "state": "idle", "active": 0})
    );

    let none = rig_without_daemon();
    let body = status(&none.router).await;
    assert_eq!(body["state"], "idle");
    assert!(source(&body, "delegate").is_none());
    assert_eq!(body["sources"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn status_is_unknown_when_the_daemon_does_not_answer() {
    let rig = rig(idle(), Some(Answer::Garbage));
    let body = status(&rig.router).await;
    let delegate = source(&body, "delegate").expect("delegate source");
    assert_eq!(
        delegate,
        &json!({"name": "delegate", "state": "unknown", "active": 0})
    );
    assert_eq!(body["state"], "unknown");
}

#[tokio::test]
async fn an_app_background_sub_agent_counts_once_and_apart_from_delegate_jobs() {
    let t = now();
    let release = Arc::new(Notify::new());
    let rig = rig(background(release.clone()), Some(reply(vec![])));

    // Start a turn. It ends, but the sub-agent stays in the background.
    let (status_code, value) =
        post(&rig.router, "/v1/conversations", r#"{"engine":"claude"}"#).await;
    assert_eq!(status_code, StatusCode::OK, "{value}");
    let id = value["id"].as_u64().unwrap();
    let (status_code, value) = post(
        &rig.router,
        &format!("/v1/conversations/{id}/messages"),
        r#"{"text":"hi"}"#,
    )
    .await;
    assert_eq!(status_code, StatusCode::OK, "{value}");

    // The app source counts the background sub-agent (the turn is over).
    let settled = wait_for(&rig.router, |s| {
        source(s, "app").is_some_and(|a| a["active"] == 1)
    })
    .await;
    assert_eq!(settled["state"], "working");
    assert_eq!(
        source(&settled, "delegate").unwrap(),
        &json!({"name": "delegate", "state": "idle", "active": 0})
    );

    // Delegate jobs add their own count. The app count stays at 1, not 3.
    rig.daemon.set(reply(vec![
        job("r1", "claude", "running", t),
        job("r2", "codex", "running", t),
    ]));
    tokio::time::sleep(Duration::from_millis(2100)).await;
    let both = status(&rig.router).await;
    assert_eq!(source(&both, "app").unwrap()["active"], 1);
    assert_eq!(source(&both, "delegate").unwrap()["active"], 2);
    assert_eq!(both["state"], "working");

    // The sub-agent ends. The app source goes idle; the delegate source still counts 2.
    release.notify_one();
    let after = wait_for(&rig.router, |s| {
        source(s, "app").is_some_and(|a| a["active"] == 0)
    })
    .await;
    assert_eq!(after["state"], "working");
    assert_eq!(source(&after, "delegate").unwrap()["active"], 2);

    // Both finished: idle.
    rig.daemon.set(reply(vec![]));
    tokio::time::sleep(Duration::from_millis(2100)).await;
    let done = status(&rig.router).await;
    assert_eq!(done["state"], "idle");
}

/// Polls `/v1/status` until `check` is true.
async fn wait_for(router: &Router, check: impl Fn(&Value) -> bool) -> Value {
    for _ in 0..50 {
        let body = status(router).await;
        if check(&body) {
            return body;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("status never matched: {}", status(router).await);
}

async fn post(router: &Router, path: &str, body: &str) -> (StatusCode, Value) {
    let mut request = Request::builder()
        .method("POST")
        .uri(path)
        .header("host", BIND)
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    request.extensions_mut().insert(ConnectInfo(ip(30)));
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1 << 20).await.unwrap();
    (
        status,
        serde_json::from_slice(&bytes).unwrap_or(Value::Null),
    )
}

/// Reads the next status event, skipping the text. `None` if the stream ended.
async fn next_event(stream: &mut BodyDataStream, buf: &mut String) -> Option<Value> {
    loop {
        if let Some(end) = buf.find("\n\n") {
            let block = buf[..end].to_string();
            buf.drain(..end + 2);
            if let Some(data) = block.lines().find_map(|l| l.strip_prefix("data: ")) {
                return Some(serde_json::from_str(data).unwrap());
            }
            continue;
        }
        let chunk = timeout(WAIT, stream.next())
            .await
            .expect("no status event in time")?
            .unwrap();
        buf.push_str(std::str::from_utf8(&chunk).unwrap());
    }
}

#[tokio::test]
async fn status_events_notice_a_delegate_change_without_any_app_change() {
    let t = now();
    let rig = rig(idle(), Some(reply(vec![])));
    let (status_code, headers, body) = raw(&rig.router, "GET", "/v1/status/events", ip(60)).await;
    assert_eq!(status_code, StatusCode::OK);
    assert_eq!(headers["cache-control"], "no-store");
    let mut stream = body.into_data_stream();
    let mut buf = String::new();

    let first = next_event(&mut stream, &mut buf).await.unwrap();
    assert_eq!(first["state"], "idle");
    assert_eq!(source(&first, "delegate").unwrap()["active"], 0);

    // A job starts in the daemon. Nothing happens in the app. The stream must still send `working` on its own.
    rig.daemon
        .set(reply(vec![job("r1", "claude", "running", t)]));
    let working = loop {
        let value = next_event(&mut stream, &mut buf).await.expect("ended");
        if value["state"] == "working" {
            break value;
        }
    };
    assert_eq!(
        source(&working, "delegate").unwrap(),
        &json!({"name": "delegate", "state": "working", "active": 1})
    );
    assert!(source(&working, "app").is_some());
}

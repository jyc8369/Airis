//! Tests push notifications against fake FCM, APNs, and token endpoints. Does not talk to the real Google or Apple.
//! The keys are one-off keys made with `openssl` fresh on every test run.
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airis_relay::adapter::{Command as Cmd, Done, Event, Failure, Handle};
use airis_relay::api::{Config, router};
use airis_relay::models::Sources;
use airis_relay::push::{Device, Endpoints, Platform, Push};
use airis_relay::sessions::{Ended, Engine, Finished, Manager, Options, Starter, State};
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD};
use ring::rand::SystemRandom;
use ring::signature::{self, EcdsaKeyPair, KeyPair, RsaKeyPair, UnparsedPublicKey};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch};
use tower::ServiceExt;

const BIND: &str = "127.0.0.1:18788";
const WAIT: Duration = Duration::from_secs(5);

fn temp() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("p-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn fcm_token(n: usize) -> String {
    format!("f{n:0>39}")
}

fn apns_token(n: u8) -> String {
    format!("{n:02x}").repeat(32)
}

// ---- Fake server -----------------------------------------------------------------

#[derive(Clone, Debug)]
struct Seen {
    path: String,
    headers: Vec<(String, String)>,
    body: String,
}

impl Seen {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k == name).map(|(_, v)| v.as_str())
    }
}

type Log = Arc<Mutex<Vec<Seen>>>;

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack.windows(needle.len()).position(|w| w == needle)
}

async fn read_request(socket: &mut TcpStream) -> Option<Seen> {
    let mut buf = Vec::new();
    let head_end = loop {
        if let Some(pos) = find(&buf, b"\r\n\r\n") {
            break pos;
        }
        let mut chunk = [0u8; 4096];
        let n = socket.read(&mut chunk).await.ok()?;
        if n == 0 {
            return None;
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.split("\r\n");
    let mut parts = lines.next()?.split(' ');
    parts.next()?;
    let path = parts.next()?.to_string();
    let headers: Vec<(String, String)> = lines
        .filter_map(|l| l.split_once(':'))
        .map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string()))
        .collect();
    let length: usize = headers.iter().find(|(k, _)| k == "content-length").and_then(|(_, v)| v.parse().ok()).unwrap_or(0);
    let mut body = buf[head_end + 4..].to_vec();
    while body.len() < length {
        let mut chunk = [0u8; 4096];
        let n = socket.read(&mut chunk).await.ok()?;
        if n == 0 {
            break;
        }
        body.extend_from_slice(&chunk[..n]);
    }
    Some(Seen { path, headers, body: String::from_utf8_lossy(&body).to_string() })
}

/// A fake HTTP/1.1 server that answers each request with the status and body chosen by `answer`. Returns its address and a log of the requests it received.
async fn fake(answer: impl Fn(&Seen) -> (u16, String) + Send + Sync + 'static) -> (String, Log) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let log: Log = Arc::default();
    let (answer, shared) = (Arc::new(answer), log.clone());
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let (answer, shared) = (answer.clone(), shared.clone());
            tokio::spawn(async move {
                let Some(seen) = read_request(&mut socket).await else {
                    return;
                };
                let (status, body) = answer(&seen);
                shared.lock().unwrap().push(seen);
                let head = format!(
                    "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                    body.len()
                );
                let _ = socket.write_all(head.as_bytes()).await;
                let _ = socket.write_all(body.as_bytes()).await;
                let _ = socket.shutdown().await;
            });
        }
    });
    (base, log)
}

fn count(log: &Log, path_part: &str) -> usize {
    log.lock().unwrap().iter().filter(|s| s.path.contains(path_part)).count()
}

/// Waits until `n` matching requests have piled up.
async fn wait_for(log: &Log, path_part: &str, n: usize) {
    let start = tokio::time::Instant::now();
    while count(log, path_part) < n {
        assert!(start.elapsed() < WAIT, "{n}개 요청을 기다렸지만 {}개뿐", count(log, path_part));
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

// ---- Keys and config files --------------------------------------------------------------

fn openssl(args: &[&str]) {
    let status = Command::new("openssl").args(args).stderr(Stdio::null()).status().expect("openssl 실행");
    assert!(status.success(), "openssl {args:?}");
}

/// Makes one-off RSA (FCM) and P-256 (APNs) keys as PEM. Returns (RSA PEM, EC PEM path).
fn keys(dir: &Path) -> (String, PathBuf) {
    let rsa = dir.join("rsa.pem");
    let ec = dir.join("apns.p8");
    openssl(&["genpkey", "-algorithm", "RSA", "-pkeyopt", "rsa_keygen_bits:2048", "-out", rsa.to_str().unwrap()]);
    openssl(&[
        "genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256", "-out", ec.to_str().unwrap(),
    ]);
    (std::fs::read_to_string(rsa).unwrap(), ec)
}

fn der(pem: &str) -> Vec<u8> {
    let body: String = pem.lines().filter(|l| !l.starts_with("-----")).collect();
    STANDARD.decode(body).unwrap()
}

fn write(path: &Path, text: &str) -> PathBuf {
    std::fs::write(path, text).unwrap();
    path.to_path_buf()
}

fn fcm_file(dir: &Path, rsa_pem: &str, token_uri: &str) -> PathBuf {
    let text = json!({
        "project_id": "demo-project",
        "client_email": "relay@demo.iam.test",
        "private_key": rsa_pem,
        "token_uri": token_uri,
    });
    write(&dir.join("fcm.json"), &text.to_string())
}

fn apns_file(dir: &Path, key: &Path) -> PathBuf {
    let text = json!({
        "key_file": key, "key_id": "KEYID12345", "team_id": "TEAMID1234", "topic": "com.example.airis",
    });
    write(&dir.join("apns.json"), &text.to_string())
}

fn endpoints(fcm: &str, production: &str, sandbox: &str) -> Endpoints {
    Endpoints { fcm: fcm.into(), apns_production: production.into(), apns_sandbox: sandbox.into() }
}

/// Reads the device list (tokens and platforms) left in the file.
fn stored(dir: &Path) -> Vec<(String, String)> {
    let value: Value = serde_json::from_slice(&std::fs::read(dir.join("push.devices")).unwrap()).unwrap();
    value
        .as_array()
        .unwrap()
        .iter()
        .map(|d| (d["platform"].as_str().unwrap().to_string(), d["token"].as_str().unwrap().to_string()))
        .collect()
}

fn device(platform: &str, token: &str, sandbox: bool) -> Device {
    Device::parse(platform, token, sandbox).unwrap()
}

/// Reports a turn that ended without a reply text (so the body is the engine's fallback line).
fn finish(push: &Push, conversation: u64, engine: Engine, ok: bool) {
    push.finished(Ended { conversation, engine, ok, title: String::new(), reply: String::new(), error: None });
}

// ---- Adapter and conversation manager ---------------------------------------------------------

/// `hang` waits forever, `fail` fails when started, and anything else succeeds.
fn scripted() -> Starter {
    Arc::new(|_, _| {
        Box::pin(async {
            let (commands, mut command_rx) = mpsc::unbounded_channel();
            let (tx, events) = mpsc::unbounded_channel();
            tokio::spawn(async move {
                while let Some(command) = command_rx.recv().await {
                    let Cmd::Send(text) = command else {
                        continue;
                    };
                    let _ = tx.send(Event::TurnStarted);
                    if text == "hang" {
                        loop {
                            match command_rx.recv().await {
                                Some(Cmd::Interrupt) => break,
                                Some(_) => {}
                                None => return,
                            }
                        }
                        let _ = tx.send(Event::Done(Box::new(Done { stopped: true, ..Done::default() })));
                    } else if text.starts_with("fail") {
                        let done = Done { error: Some(Failure::Failed), ..Done::default() };
                        let _ = tx.send(Event::Done(Box::new(done)));
                    } else {
                        let _ = tx.send(Event::Done(Box::new(Done { ok: true, text, ..Done::default() })));
                    }
                }
            });
            Ok(Handle { commands, events })
        })
    })
}

/// A manager that calls the push sender when a turn ends. Each test has one state folder.
fn manager(dir: &Path, push: &Push) -> Manager {
    let mut options = Options::new(dir.join("state"), dir);
    let notifier = push.clone();
    options.finished = Some(Finished(Arc::new(move |ended| notifier.finished(ended))));
    Manager::open(options, scripted()).unwrap()
}

async fn wait_idle(manager: &Manager, id: u64) {
    let start = tokio::time::Instant::now();
    loop {
        let snapshot = manager.history(id, 0).await.unwrap();
        if snapshot.info.state == State::Idle {
            return;
        }
        assert!(start.elapsed() < WAIT, "대화가 쉬지 않습니다");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Sends a message to a new conversation and waits until the turn ends.
async fn turn(manager: &Manager, text: &str) -> u64 {
    let info = manager.create(Engine::Claude, None, None, None).await.unwrap();
    manager.send(info.id, text).await.unwrap();
    wait_idle(manager, info.id).await;
    info.id
}

fn app(dir: &Path, push: Push) -> (Router, Manager) {
    let manager = manager(dir, &push);
    let (_stop, stopped) = watch::channel(false);
    let mut models = Sources::new(dir);
    models.claude_bin = dir.join("claude");
    models.codex_bin = dir.join("codex");
    let config = Config {
        manager: manager.clone(),
        bind: BIND.parse().unwrap(),
        apk: dir.join("airis.apk"),
        updates: dir.join("updates"),
        vault: dir.join("vault"),
        delegate: dir.join("delegate.sock"),
        stop: stopped,
        models,
        push,
    };
    (router(config), manager)
}

async fn call(router: &Router, method: &str, path: &str, body: &str) -> (StatusCode, Value) {
    let length = body.len().to_string();
    let mut request = Request::builder().method(method).uri(path).header("host", BIND);
    if !body.is_empty() {
        request = request.header("content-type", "application/json").header("content-length", length);
    }
    let mut request = request.body(Body::from(body.to_string())).unwrap();
    request.extensions_mut().insert(ConnectInfo(SocketAddr::new(IpAddr::from([127, 0, 0, 1]), 1000)));
    let response = router.clone().oneshot(request).await.unwrap();
    let status = response.status();
    let bytes = to_bytes(response.into_body(), 1024 * 1024).await.unwrap();
    (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
}

/// Waits until the condition becomes true.
async fn eventually(what: &str, mut check: impl FnMut() -> bool) {
    let start = tokio::time::Instant::now();
    while !check() {
        assert!(start.elapsed() < WAIT, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Public key used to verify signatures. RSA is a PKCS#1 public key; EC is in point notation.
fn rsa_public(pem: &str) -> Vec<u8> {
    RsaKeyPair::from_pkcs8(&der(pem)).unwrap().public().as_ref().to_vec()
}

fn ec_public(path: &Path) -> Vec<u8> {
    let bytes = der(&std::fs::read_to_string(path).unwrap());
    let pair = EcdsaKeyPair::from_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING, &bytes, &SystemRandom::new()).unwrap();
    pair.public_key().as_ref().to_vec()
}

/// Splits the JWT into its three parts, verifies the signature, and returns the header and the content.
fn check_jwt(token: &str, alg: &str, public: &[u8], algorithm: &'static dyn signature::VerificationAlgorithm) -> (Value, Value) {
    let parts: Vec<&str> = token.split('.').collect();
    assert_eq!(parts.len(), 3);
    let header: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[0]).unwrap()).unwrap();
    assert_eq!(header["alg"], alg);
    let claims: Value = serde_json::from_slice(&URL_SAFE_NO_PAD.decode(parts[1]).unwrap()).unwrap();
    let input = format!("{}.{}", parts[0], parts[1]);
    let sig = URL_SAFE_NO_PAD.decode(parts[2]).unwrap();
    UnparsedPublicKey::new(algorithm, public).verify(input.as_bytes(), &sig).expect("JWT 서명 검증");
    (header, claims)
}

// ---- Tests ---------------------------------------------------------------------------

#[tokio::test]
async fn register_delete_and_limits() {
    let dir = temp();
    let push = Push::open(&dir.join("push"), None, None, Endpoints::default()).unwrap();
    let (router, _manager) = app(&dir, push);

    // With no config, both are shown as off.
    let (status, body) = call(&router, "GET", "/v1/push", "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"fcm": false, "apns": false}));

    let token = apns_token(0xab);
    let register = json!({"platform": "apns", "token": token.to_uppercase(), "sandbox": true}).to_string();
    assert_eq!(call(&router, "POST", "/v1/push/devices", &register).await, (StatusCode::OK, json!({"ok": true})));
    // The same device counts as one.
    assert_eq!(call(&router, "POST", "/v1/push/devices", &register).await.0, StatusCode::OK);
    assert_eq!(stored(&dir.join("push")), vec![("apns".into(), token.clone())]);

    // A bad value returns 400.
    for bad in [
        json!({"platform": "web", "token": token}),
        json!({"platform": "apns", "token": "abcd"}),
        json!({"platform": "fcm", "token": "short"}),
        json!({"platform": "fcm", "token": "bad/char/token/with/slashes/and/more/xx"}),
        json!({"platform": "fcm"}),
    ] {
        let (status, body) = call(&router, "POST", "/v1/push/devices", &bad.to_string()).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        assert_eq!(body["error"], "invalid");
    }

    // Delete. Deleting a device that does not exist still returns ok.
    let remove = json!({"platform": "apns", "token": token}).to_string();
    assert_eq!(call(&router, "DELETE", "/v1/push/devices", &remove).await.1, json!({"ok": true}));
    assert_eq!(call(&router, "DELETE", "/v1/push/devices", &remove).await.1, json!({"ok": true}));
    assert!(stored(&dir.join("push")).is_empty());

    // Beyond twenty, the oldest are dropped first.
    for n in 0..22 {
        let body = json!({"platform": "fcm", "token": fcm_token(n)}).to_string();
        assert_eq!(call(&router, "POST", "/v1/push/devices", &body).await.0, StatusCode::OK);
    }
    let kept = stored(&dir.join("push"));
    assert_eq!(kept.len(), 20);
    assert_eq!(kept.first().unwrap().1, fcm_token(2));
    assert_eq!(kept.last().unwrap().1, fcm_token(21));

    // The file is 0600.
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(dir.join("push/push.devices")).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);

    // The list remains after reopening.
    let reopened = Push::open(&dir.join("push"), None, None, Endpoints::default()).unwrap();
    reopened.unregister(Platform::Fcm, &fcm_token(21)).unwrap();
    assert_eq!(stored(&dir.join("push")).len(), 19);
}

#[tokio::test]
async fn browser_requests_are_refused_on_push_routes() {
    let dir = temp();
    let push = Push::open(&dir.join("push"), None, None, Endpoints::default()).unwrap();
    let (router, _manager) = app(&dir, push);
    let mut request = Request::builder()
        .method("POST")
        .uri("/v1/push/devices")
        .header("host", BIND)
        .header("origin", "https://example.invalid")
        .header("content-type", "application/json")
        .body(Body::from(json!({"platform": "fcm", "token": fcm_token(1)}).to_string()))
        .unwrap();
    request.extensions_mut().insert(ConnectInfo(SocketAddr::new(IpAddr::from([127, 0, 0, 1]), 1000)));
    let response = router.clone().oneshot(request).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn fcm_sends_on_done_and_on_failure_without_the_text() {
    let dir = temp();
    let (rsa, _) = keys(&dir);
    let (base, log) = fake(|seen| {
        if seen.path == "/token" {
            (200, json!({"access_token": "fake-access", "expires_in": 3600}).to_string())
        } else {
            (200, json!({"name": "projects/demo-project/messages/1"}).to_string())
        }
    })
    .await;
    let config = fcm_file(&dir, &rsa, &format!("{base}/token"));
    let push = Push::open(&dir.join("push"), Some(&config), None, endpoints(&base, &base, &base)).unwrap();
    assert_eq!(push.configured(), (true, false));
    push.register(device("fcm", &fcm_token(1), false)).unwrap();
    let manager = manager(&dir, &push);

    // The reply repeats a secret-looking line, which must not reach the notification.
    turn(&manager, "비밀 본문\ntoken=secret-text-123").await;
    wait_for(&log, "messages:send", 1).await;
    turn(&manager, "fail please").await;
    wait_for(&log, "messages:send", 2).await;

    let seen = log.lock().unwrap().clone();
    // The access token is requested only once.
    assert_eq!(seen.iter().filter(|s| s.path == "/token").count(), 1);
    let sends: Vec<&Seen> = seen.iter().filter(|s| s.path.ends_with("messages:send")).collect();
    assert_eq!(sends[0].path, "/v1/projects/demo-project/messages:send");
    assert_eq!(sends[0].header("authorization"), Some("Bearer fake-access"));
    let first: Value = serde_json::from_str(&sends[0].body).unwrap();
    assert_eq!(first["message"]["token"], fcm_token(1));
    assert!(first["message"].get("notification").is_none());
    assert_eq!(first["message"]["android"]["priority"], "high");
    assert_eq!(first["message"]["data"]["title"], "비밀 본문");
    assert_eq!(first["message"]["data"]["body"], "비밀 본문");
    assert!(first["message"]["data"]["conversation"].is_string());
    assert!(first["message"]["android"]["collapse_key"].as_str().unwrap().starts_with("conversation-"));
    assert!(!sends[0].body.contains("secret-text"), "본문이 알림에 들어갔습니다");
    let second: Value = serde_json::from_str(&sends[1].body).unwrap();
    assert_eq!(second["message"]["data"]["body"], "Claude work failed: The CLI failed to run.");

    // The access token request is signed with RS256, and the signature matches the public key.
    let request = seen.iter().find(|s| s.path == "/token").unwrap();
    let assertion = request.body.split("assertion=").nth(1).unwrap();
    let (_, claims) = check_jwt(assertion, "RS256", &rsa_public(&rsa), &signature::RSA_PKCS1_2048_8192_SHA256);
    assert_eq!(claims["iss"], "relay@demo.iam.test");
    assert_eq!(claims["aud"], format!("{base}/token"));
    assert_eq!(claims["scope"], "https://www.googleapis.com/auth/firebase.messaging");
}

#[tokio::test]
async fn notification_has_a_plain_title_and_a_short_preview() {
    let dir = temp();
    let (rsa, _) = keys(&dir);
    let (base, log) = fake(|seen| {
        if seen.path == "/token" {
            (200, json!({"access_token": "t", "expires_in": 3600}).to_string())
        } else {
            (200, "{}".into())
        }
    })
    .await;
    let config = fcm_file(&dir, &rsa, &format!("{base}/token"));
    let push = Push::open(&dir.join("push"), Some(&config), None, endpoints(&base, &base, &base)).unwrap();
    push.register(device("fcm", &fcm_token(1), false)).unwrap();
    let manager = manager(&dir, &push);

    // The scripted adapter answers with the same text, so the reply is the message itself.
    turn(&manager, "# 배포 **계획**\n\n- 서버 `v2` 적용\n\n| 항목 | 값 |\n|---|---|\n| 상태 | 완료 |").await;
    wait_for(&log, "messages:send", 1).await;
    turn(&manager, &"가".repeat(200)).await;
    wait_for(&log, "messages:send", 2).await;

    let seen = log.lock().unwrap().clone();
    let sends: Vec<Value> = seen
        .iter()
        .filter(|s| s.path.ends_with("messages:send"))
        .map(|s| serde_json::from_str(&s.body).unwrap())
        .collect();
    let bodies: Vec<String> = sends.iter().map(|v| v["message"]["data"]["body"].as_str().unwrap().to_string()).collect();
    let titles: Vec<String> = sends.iter().map(|v| v["message"]["data"]["title"].as_str().unwrap().to_string()).collect();
    let plain = "배포 계획 서버 v2 적용 항목 값 상태 완료".to_string();
    assert!(bodies.contains(&plain), "본문이 다릅니다: {bodies:?}");
    assert!(titles.contains(&"배포 계획".to_string()), "제목이 다릅니다: {titles:?}");
    let long = bodies.iter().find(|b| b.starts_with("가")).expect("긴 답의 알림이 없습니다");
    assert_eq!(long.chars().count(), 150);
    assert!(long.ends_with('…'));
    assert!(sends.iter().all(|v| v["message"]["data"]["title"].as_str().unwrap().chars().count() <= 60));
}

#[tokio::test]
async fn user_stop_sends_nothing_but_later_turns_do() {
    let dir = temp();
    let (rsa, _) = keys(&dir);
    let (base, log) = fake(|seen| {
        if seen.path == "/token" {
            (200, json!({"access_token": "t", "expires_in": 3600}).to_string())
        } else {
            (200, "{}".into())
        }
    })
    .await;
    let config = fcm_file(&dir, &rsa, &format!("{base}/token"));
    let push = Push::open(&dir.join("push"), Some(&config), None, endpoints(&base, &base, &base)).unwrap();
    push.register(device("fcm", &fcm_token(1), false)).unwrap();
    let manager = manager(&dir, &push);

    let info = manager.create(Engine::Claude, None, None, None).await.unwrap();
    manager.send(info.id, "hang").await.unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    manager.interrupt(info.id).await.unwrap();
    wait_idle(&manager, info.id).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(count(&log, "messages:send"), 0, "멈춘 턴은 알리지 않습니다");

    turn(&manager, "ok").await;
    wait_for(&log, "messages:send", 1).await;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(count(&log, "messages:send"), 1);
}

#[tokio::test]
async fn apns_uses_the_sandbox_host_per_device_and_drops_rejected_tokens() {
    let dir = temp();
    let (_, ec) = keys(&dir);
    let (production, prod_log) = fake(|seen| {
        if seen.path.ends_with(&apns_token(0xef)) {
            (410, json!({"reason": "Unregistered"}).to_string())
        } else if seen.path.ends_with(&apns_token(0xbb)) {
            (400, json!({"reason": "BadDeviceToken"}).to_string())
        } else {
            (200, "{}".into())
        }
    })
    .await;
    let (sandbox, sandbox_log) = fake(|_| (200, "{}".into())).await;
    let config = apns_file(&dir, &ec);
    let push = Push::open(&dir.join("push"), None, Some(&config), endpoints("http://127.0.0.1:9", &production, &sandbox)).unwrap();
    assert_eq!(push.configured(), (false, true));
    for (token, sandboxed) in [(apns_token(0xaa), false), (apns_token(0xcc), true), (apns_token(0xef), false), (apns_token(0xbb), false)] {
        push.register(device("apns", &token, sandboxed)).unwrap();
    }

    finish(&push, 9, Engine::Codex, true);
    wait_for(&prod_log, "/3/device/", 3).await;
    wait_for(&sandbox_log, "/3/device/", 1).await;
    assert_eq!(count(&sandbox_log, &apns_token(0xcc)), 1);
    assert_eq!(count(&prod_log, &apns_token(0xcc)), 0);
    // The two rejected devices are removed from the list.
    let dir_push = dir.join("push");
    eventually("거절된 토큰이 남았습니다", || {
        stored(&dir_push) == vec![("apns".to_string(), apns_token(0xaa)), ("apns".to_string(), apns_token(0xcc))]
    })
    .await;

    let seen = prod_log.lock().unwrap().clone();
    let good = seen.iter().find(|s| s.path.ends_with(&apns_token(0xaa))).unwrap();
    assert_eq!(good.header("apns-topic"), Some("com.example.airis"));
    assert_eq!(good.header("apns-push-type"), Some("alert"));
    assert_eq!(good.header("apns-collapse-id"), Some("conversation-9"));
    let bearer = good.header("authorization").unwrap().strip_prefix("bearer ").unwrap().to_string();
    let (header, claims) = check_jwt(&bearer, "ES256", &ec_public(&ec), &signature::ECDSA_P256_SHA256_FIXED);
    assert_eq!(header["kid"], "KEYID12345");
    assert_eq!(claims["iss"], "TEAMID1234");
    let payload: Value = serde_json::from_str(&good.body).unwrap();
    assert_eq!(payload["aps"]["alert"]["title"], "Airis");
    assert_eq!(payload["aps"]["alert"]["body"], "Codex finished its work");
    assert_eq!(payload["conversation"], "9");

    // The provider token is reused as-is for 20 minutes.
    let again: Vec<String> = seen.iter().filter_map(|s| s.header("authorization").map(str::to_string)).collect();
    assert!(again.len() >= 2 && again.iter().all(|a| *a == again[0]));
}

#[tokio::test]
async fn fcm_drops_unregistered_tokens_only() {
    let dir = temp();
    let (rsa, _) = keys(&dir);
    let (base, log) = fake(|seen| {
        if seen.path == "/token" {
            (200, json!({"access_token": "t", "expires_in": 3600}).to_string())
        } else if seen.body.contains(&fcm_token(2)) {
            (404, json!({"error": {"details": [{"errorCode": "UNREGISTERED"}]}}).to_string())
        } else if seen.body.contains(&fcm_token(3)) {
            (500, json!({"error": {"status": "INTERNAL"}}).to_string())
        } else {
            (200, "{}".into())
        }
    })
    .await;
    let config = fcm_file(&dir, &rsa, &format!("{base}/token"));
    let push = Push::open(&dir.join("push"), Some(&config), None, endpoints(&base, &base, &base)).unwrap();
    for n in 1..=3 {
        push.register(device("fcm", &fcm_token(n), false)).unwrap();
    }
    finish(&push, 4, Engine::Codex, true);
    wait_for(&log, "messages:send", 3).await;
    let dir_push = dir.join("push");
    eventually("UNREGISTERED 토큰이 남았습니다", || {
        stored(&dir_push) == vec![("fcm".to_string(), fcm_token(1)), ("fcm".to_string(), fcm_token(3))]
    })
    .await;
}

#[tokio::test]
async fn unreachable_provider_does_not_hold_the_turn() {
    let dir = temp();
    let (rsa, _) = keys(&dir);
    // Closed port: an address that was opened briefly and then closed.
    let closed = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        format!("http://{}", listener.local_addr().unwrap())
    };
    let config = fcm_file(&dir, &rsa, &format!("{closed}/token"));
    let push = Push::open(&dir.join("push"), Some(&config), None, endpoints(&closed, &closed, &closed)).unwrap();
    push.register(device("fcm", &fcm_token(1), false)).unwrap();
    let manager = manager(&dir, &push);
    let started = tokio::time::Instant::now();
    turn(&manager, "hello").await;
    assert!(started.elapsed() < Duration::from_secs(2), "턴이 발송을 기다렸습니다");
}

#[tokio::test]
async fn everything_stays_off_without_config_files() {
    let dir = temp();
    // No file, a bad file, or no key file: all open with push off.
    let broken = write(&dir.join("broken.json"), "{not json");
    let (rsa, _) = keys(&dir);
    let missing_key = apns_file(&dir, &dir.join("missing.p8"));
    let push = Push::open(
        &dir.join("push"),
        Some(&dir.join("absent.json")),
        Some(&missing_key),
        Endpoints::default(),
    )
    .unwrap();
    assert_eq!(push.configured(), (false, false));
    let push = Push::open(&dir.join("push2"), Some(&broken), None, Endpoints::default()).unwrap();
    assert_eq!(push.configured(), (false, false));
    let _ = rsa;

    // Even with devices registered, if there is nowhere to send, nothing happens and the turn still completes normally.
    push.register(device("fcm", &fcm_token(1), false)).unwrap();
    finish(&push, 1, Engine::Claude, true);
    let (router, _manager) = app(&dir, push);
    let (status, body) = call(&router, "GET", "/v1/push", "").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(body, json!({"fcm": false, "apns": false}));
    assert_eq!(stored(&dir.join("push2")).len(), 1);
}

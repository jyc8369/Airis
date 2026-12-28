//! 대화 관리자를 HTTP로 내는 층. 약속은 `API.md`에 있다.
//!
//! 이 서버에 말을 보낼 수 있으면 서버 전체 권한의 agent를 부릴 수 있다. 그래서 health와 APK 말고는
//! 모두 토큰이 있어야 하고, CORS 헤더는 내지 않는다.

use std::collections::{HashMap, VecDeque};
use std::convert::Infallible;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes};
use axum::extract::rejection::BytesRejection;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path as UrlPath, RawQuery, Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::stream;
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{Semaphore, oneshot, watch};

use crate::adapter::{Done, Event};
use crate::models::{Models, Sources};
use crate::sessions::{Engine, Error, Manager, Notice, Update};

pub const MAX_BODY: usize = 256 * 1024;
pub const MAX_STREAMS: usize = 8;
pub const MAX_DOWNLOADS: usize = 4;
/// 이벤트 흐름의 ping 간격(초). 휴대폰은 배터리를 아끼려고 길게 잡는다.
const PING_DEFAULT: u64 = 60;
const PING_RANGE: (u64, u64) = (20, 600);
/// 틀린 토큰에 대한 답은 이만큼 늦춘다.
const AUTH_DELAY: Duration = Duration::from_millis(500);
/// 한 주소가 `AUTH_WINDOW` 안에 이만큼 틀리면 그동안 틀린 토큰에는 429를 낸다. 맞는 토큰은 늘 받는다.
const AUTH_TRIES: u32 = 10;
const AUTH_WINDOW: Duration = Duration::from_secs(60);
const AUTH_ADDRESSES: usize = 1024;
const MIN_TOKEN: usize = 16;

pub struct Config {
    pub manager: Manager,
    pub token: String,
    pub apk: PathBuf,
    /// `true`가 되면 열린 이벤트 흐름을 끝낸다.
    pub stop: watch::Receiver<bool>,
    /// `/v1/models`가 묻는 곳.
    pub models: Sources,
}

struct App {
    manager: Manager,
    token: String,
    apk: PathBuf,
    stop: watch::Receiver<bool>,
    models: Models,
    streams: Mutex<Streams>,
    downloads: Arc<Semaphore>,
    failures: Mutex<HashMap<IpAddr, (u32, Instant)>>,
}

/// 열린 이벤트 흐름. 앞이 가장 오래된 것이고, 보내는 쪽을 버리면 그 흐름이 끝난다.
#[derive(Default)]
struct Streams {
    last: u64,
    open: VecDeque<(u64, oneshot::Sender<()>)>,
}

/// 흐름이 끝나면 자리를 비운다.
struct Slot(Arc<App>, u64);

impl Drop for Slot {
    fn drop(&mut self) {
        lock(&self.0.streams).open.retain(|(id, _)| *id != self.1);
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

type Shared = State<Arc<App>>;

pub fn router(config: Config) -> Router {
    let app = Arc::new(App {
        manager: config.manager,
        token: config.token,
        apk: config.apk,
        stop: config.stop,
        models: Models::new(config.models),
        streams: Mutex::default(),
        downloads: Arc::new(Semaphore::new(MAX_DOWNLOADS)),
        failures: Mutex::default(),
    });
    let private = Router::new()
        .route("/v1/conversations", get(list).post(create))
        .route("/v1/conversations/{id}", get(history).delete(remove))
        .route("/v1/conversations/{id}/messages", post(send))
        .route("/v1/conversations/{id}/interrupt", post(interrupt))
        .route("/v1/conversations/{id}/engine", post(switch))
        .route("/v1/events", get(events))
        .route("/v1/models", get(models))
        .route_layer(middleware::from_fn_with_state(app.clone(), authorize));
    Router::new()
        .route("/v1/health", get(health))
        .route("/apk", get(apk))
        .merge(private)
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(app)
}

/// 토큰을 읽는다. 파일이 없으면 만든다(폴더 0700, 파일 0600, `[a-z2-7]` 32자).
pub fn load_token(path: &Path) -> io::Result<String> {
    match fs::read_to_string(path) {
        Ok(text) => {
            let token = text.trim();
            if token.len() < MIN_TOKEN {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "토큰 파일의 값이 너무 짧습니다"));
            }
            if fs::metadata(path)?.permissions().mode() & 0o077 != 0 {
                eprintln!("주의: 토큰 파일을 다른 사용자가 읽을 수 있습니다: {}", path.display());
            }
            Ok(token.to_string())
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => create_token(path),
        Err(e) => Err(e),
    }
}

fn create_token(path: &Path) -> io::Result<String> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    let mut random = [0u8; 32];
    fs::File::open("/dev/urandom")?.read_exact(&mut random)?;
    // 256은 32의 배수이므로 치우치지 않는다.
    let token: String =
        random.iter().map(|b| char::from(b"abcdefghijklmnopqrstuvwxyz234567"[usize::from(b & 31)])).collect();
    // 반만 쓴 파일이 남지 않도록 옆에 쓰고 옮긴다.
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    writeln!(file, "{token}")?;
    file.sync_all()?;
    fs::rename(&tmp, path)?;
    Ok(token)
}

/// 걸리는 시간이 어디서 틀렸는지에 달라지지 않는 비교.
fn same(given: &[u8], expected: &[u8]) -> bool {
    let mut diff = given.len() ^ expected.len();
    for (i, byte) in expected.iter().enumerate() {
        diff |= usize::from(byte ^ given.get(i).copied().unwrap_or(0));
    }
    std::hint::black_box(diff) == 0
}

async fn authorize(State(app): Shared, request: Request, next: Next) -> Response {
    let denied = || problem(StatusCode::UNAUTHORIZED, "unauthorized", "인증이 필요합니다.");
    // 헤더가 없는 것은 추측이 아니므로 세지 않는다.
    let Some(given) = request.headers().get(header::AUTHORIZATION) else {
        return denied();
    };
    if given.as_bytes().strip_prefix(b"Bearer ").is_some_and(|g| same(g, app.token.as_bytes())) {
        return next.run(request).await;
    }
    let ip = request
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map_or(IpAddr::from([0, 0, 0, 0]), |c| c.0.ip());
    let limited = {
        let mut failures = lock(&app.failures);
        let now = Instant::now();
        failures.retain(|_, (_, since)| now.duration_since(*since) < AUTH_WINDOW);
        if failures.len() < AUTH_ADDRESSES || failures.contains_key(&ip) {
            let count = &mut failures.entry(ip).or_insert((0, now)).0;
            *count = count.saturating_add(1);
            *count > AUTH_TRIES
        } else {
            true
        }
    };
    tokio::time::sleep(AUTH_DELAY).await;
    if limited {
        problem(StatusCode::TOO_MANY_REQUESTS, "full", "인증에 여러 번 실패했습니다. 잠시 뒤에 다시 하세요.")
    } else {
        denied()
    }
}

fn problem(status: StatusCode, code: &str, message: &str) -> Response {
    (status, Json(json!({"error": code, "message": message}))).into_response()
}

struct Failed(Response);

impl IntoResponse for Failed {
    fn into_response(self) -> Response {
        self.0
    }
}

impl From<Error> for Failed {
    fn from(e: Error) -> Self {
        let (status, code) = match e {
            Error::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            Error::Busy => (StatusCode::CONFLICT, "busy"),
            Error::Invalid => (StatusCode::BAD_REQUEST, "invalid"),
            Error::Full => (StatusCode::TOO_MANY_REQUESTS, "full"),
            Error::Storage => (StatusCode::INTERNAL_SERVER_ERROR, "storage"),
            Error::Closed => (StatusCode::SERVICE_UNAVAILABLE, "closed"),
        };
        Failed(problem(status, code, &e.to_string()))
    }
}

type Answer<T = Value> = Result<Json<T>, Failed>;

fn id(text: &str) -> Result<u64, Failed> {
    text.parse().map_err(|_| Error::NotFound.into())
}

fn body<T: DeserializeOwned>(body: Result<Bytes, BytesRejection>) -> Result<T, Failed> {
    let bytes = body.map_err(|e| Failed(problem(e.status(), "invalid", &Error::Invalid.to_string())))?;
    serde_json::from_slice(&bytes).map_err(|_| Error::Invalid.into())
}

/// 쿼리의 숫자 하나. 없으면 `None`, 숫자가 아니면 `Invalid`.
fn number(query: Option<&str>, name: &str) -> Result<Option<u64>, Failed> {
    query
        .and_then(|q| q.split('&').find_map(|p| p.strip_prefix(name)?.strip_prefix('=')))
        .map(|v| v.parse().map_err(|_| Error::Invalid.into()))
        .transpose()
}

fn ok() -> Json<Value> {
    Json(json!({"ok": true}))
}

#[derive(Deserialize)]
struct Settings {
    engine: Engine,
    title: Option<String>,
    model: Option<String>,
    effort: Option<String>,
}

#[derive(Deserialize)]
struct Message {
    text: String,
}

async fn health() -> Json<Value> {
    Json(json!({"ok": true, "version": env!("CARGO_PKG_VERSION")}))
}

async fn models(State(app): Shared) -> Json<Value> {
    Json(json!(*app.models.get().await))
}

async fn list(State(app): Shared) -> Answer {
    Ok(Json(json!(app.manager.list().await?)))
}

async fn create(State(app): Shared, raw: Result<Bytes, BytesRejection>) -> Answer {
    let s: Settings = body(raw)?;
    Ok(Json(json!(app.manager.create(s.engine, s.title, s.model, s.effort).await?)))
}

async fn history(State(app): Shared, UrlPath(raw): UrlPath<String>, RawQuery(query): RawQuery) -> Answer {
    let after = number(query.as_deref(), "after")?.unwrap_or(0);
    let s = app.manager.history(id(&raw)?, after).await?;
    Ok(Json(json!({
        "info": s.info, "entries": s.entries, "partial": s.partial, "status": s.status, "cursor": s.cursor,
    })))
}

async fn send(State(app): Shared, UrlPath(raw): UrlPath<String>, message: Result<Bytes, BytesRejection>) -> Answer {
    let m: Message = body(message)?;
    app.manager.send(id(&raw)?, m.text).await?;
    Ok(ok())
}

async fn interrupt(State(app): Shared, UrlPath(raw): UrlPath<String>) -> Answer {
    app.manager.interrupt(id(&raw)?).await?;
    Ok(ok())
}

async fn switch(State(app): Shared, UrlPath(raw): UrlPath<String>, settings: Result<Bytes, BytesRejection>) -> Answer {
    let s: Settings = body(settings)?;
    Ok(Json(json!(app.manager.switch(id(&raw)?, s.engine, s.model, s.effort).await?)))
}

async fn remove(State(app): Shared, UrlPath(raw): UrlPath<String>) -> Answer {
    app.manager.delete(id(&raw)?).await?;
    Ok(ok())
}

fn done_json(d: &Done) -> Value {
    json!({
        "ok": d.ok, "text": d.text, "stopped": d.stopped, "error": d.error.map(|f| f.message()),
        "model": d.model, "effort": d.effort, "thinking": d.thinking, "context": d.context,
    })
}

/// 밖에 내지 않는 알림(CLI의 대화 번호)은 None.
fn notice_json(notice: &Notice) -> Option<Value> {
    let (kind, extra) = match &notice.update {
        Update::Event(Event::Session(_)) => return None,
        Update::Event(Event::TurnStarted) => ("turn_started", None),
        Update::Event(Event::Text(t)) => ("text", Some(("text", json!(t)))),
        Update::Event(Event::Status(t)) => ("status", Some(("text", json!(t)))),
        Update::Event(Event::Done(d)) => ("done", Some(("done", done_json(d)))),
        Update::Changed(info) => ("changed", Some(("info", json!(info)))),
        Update::Message(entry) => ("message", Some(("entry", json!(entry)))),
        Update::Deleted => ("deleted", None),
    };
    let mut value = json!({"n": notice.n, "id": notice.id, "type": kind});
    if let Some((name, field)) = extra {
        value[name] = field;
    }
    Some(value)
}

/// 관리자는 알림을 기다려 주지 않는다. 느린 클라이언트는 `reset`을 받고 새 알림부터 다시 받는다.
async fn events(State(app): Shared, RawQuery(query): RawQuery) -> Result<Response, Failed> {
    let ping = number(query.as_deref(), "ping")?.unwrap_or(PING_DEFAULT).clamp(PING_RANGE.0, PING_RANGE.1);
    let notices = app.manager.subscribe()?;
    // 자리가 없으면 가장 오래된 흐름을 끝낸다. 사라진 연결이 새 연결을 막지 않게 한다.
    let (slot, evicted) = {
        let mut streams = lock(&app.streams);
        while streams.open.len() >= MAX_STREAMS {
            streams.open.pop_front();
        }
        streams.last += 1;
        let (sender, evicted) = oneshot::channel();
        let id = streams.last;
        streams.open.push_back((id, sender));
        (Slot(app.clone(), id), evicted)
    };
    let state = (notices, app.stop.clone(), evicted, slot);
    let events = stream::unfold(state, |(mut notices, mut stop, mut evicted, slot)| async move {
        loop {
            let value = tokio::select! {
                biased;
                _ = stop.wait_for(|stop| *stop) => return None,
                _ = &mut evicted => return None,
                received = notices.recv() => match received {
                    Ok(notice) => match notice_json(&notice) {
                        Some(value) => value,
                        None => continue,
                    },
                    Err(RecvError::Lagged(_)) => {
                        notices = notices.resubscribe();
                        json!({"n": 0, "id": 0, "type": "reset"})
                    }
                    Err(RecvError::Closed) => return None,
                },
            };
            let event = SseEvent::default().data(value.to_string());
            return Some((Ok::<_, Infallible>(event), (notices, stop, evicted, slot)));
        }
    });
    let keep_alive = KeepAlive::new().interval(Duration::from_secs(ping)).text("ping");
    Ok(Sse::new(events).keep_alive(keep_alive).into_response())
}

async fn apk(State(app): Shared) -> Response {
    let missing = || problem(StatusCode::NOT_FOUND, "not_found", "파일이 없습니다.");
    let Ok(permit) = app.downloads.clone().try_acquire_owned() else {
        return problem(StatusCode::TOO_MANY_REQUESTS, "full", "내려받는 연결이 너무 많습니다.");
    };
    // 링크는 따라가지 않는다. `O_NONBLOCK`은 FIFO를 열다 멈추지 않게 한다.
    let opened = tokio::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&app.apk)
        .await;
    let Ok(file) = opened else {
        return missing();
    };
    // 크기는 연 파일에서 읽는다. 그 사이에 파일이 바뀌어도 맞는다.
    let Ok(meta) = file.metadata().await else {
        return missing();
    };
    if !meta.is_file() {
        return missing();
    }
    let chunks = stream::try_unfold((file.take(meta.len()), permit), |(mut file, permit)| async move {
        let mut chunk = vec![0; 64 * 1024];
        let n = file.read(&mut chunk).await?;
        chunk.truncate(n);
        Ok::<_, io::Error>((n > 0).then(|| (Bytes::from(chunk), (file, permit))))
    });
    let mut response = Body::from_stream(chunks).into_response();
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/vnd.android.package-archive"));
    headers.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment; filename=\"airis.apk\""));
    headers.insert(header::CONTENT_LENGTH, HeaderValue::from(meta.len()));
    response
}

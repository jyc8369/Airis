//! 대화 관리자를 HTTP로 내는 층. 약속은 `API.md`에 있다.
//!
//! 토큰은 없다. 이 서버에 말을 보낼 수 있으면 서버 전체 권한의 agent를 부릴 수 있으므로, 접근은
//! 주소로 막는다(`access`). 모든 경로가 상대 주소와 브라우저 요청 검사를 먼저 거친다. CORS 헤더는 내지 않는다.

use std::collections::VecDeque;
use std::convert::Infallible;
use std::io;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::{Body, Bytes, to_bytes};
use axum::extract::rejection::BytesRejection;
use axum::extract::{ConnectInfo, DefaultBodyLimit, Path as UrlPath, RawQuery, Request, State};
use axum::http::{HeaderValue, Method, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use futures_util::{StreamExt, stream};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use tokio::io::AsyncReadExt;
use tokio::sync::broadcast::error::RecvError;
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot, watch};

use crate::access::{self, Refusal};
use crate::adapter::{Done, Event};
use crate::attachments::MAX_BYTES as MAX_UPLOAD;
use crate::docs;
use crate::models::{Models, Sources};
use crate::push::{self, Platform, Push};
use crate::updates;
use crate::sessions::{Engine, Error, Manager, Notice, Update};
use crate::usage::Usage;

/// 앱과 서버가 맞춰 보는 API 계약 버전(A.B). 패키지 버전과 따로 바뀐다. `API.md`에 적힌 것과 같아야 한다.
pub const API_VERSION: &str = "0.1";
pub const MAX_BODY: usize = 256 * 1024;
pub const MAX_STREAMS: usize = 8;
pub const MAX_DOWNLOADS: usize = 4;
pub const MAX_STATUS_STREAMS: usize = 4;
/// 이벤트 흐름의 ping 간격(초). 휴대폰은 배터리를 아끼려고 길게 잡는다.
const PING_DEFAULT: u64 = 60;
const PING_RANGE: (u64, u64) = (20, 600);
/// 상태 흐름의 ping 간격(초). 계약대로 고정이다.
const STATUS_PING: Duration = Duration::from_secs(60);

pub struct Config {
    pub manager: Manager,
    /// 서버가 묶은 주소. Host 헤더 검사에 쓴다.
    pub bind: SocketAddr,
    pub apk: PathBuf,
    /// 업데이트 게시 폴더(`AIRIS_UPDATES_DIR`). 없으면 업데이트 목록은 빈 객체다.
    pub updates: PathBuf,
    /// 문서 볼트 폴더(`AIRIS_VAULT`). 없으면 문서 목록은 빈 목록이다.
    pub vault: PathBuf,
    /// `true`가 되면 열린 이벤트 흐름을 끝낸다.
    pub stop: watch::Receiver<bool>,
    /// `/v1/models`가 묻는 곳.
    pub models: Sources,
    /// 푸시 기기 목록과 발송. 설정이 없으면 꺼진 채로 둔다.
    pub push: Push,
}

struct App {
    manager: Manager,
    bind: SocketAddr,
    apk: PathBuf,
    updates: PathBuf,
    vault: PathBuf,
    stop: watch::Receiver<bool>,
    models: Models,
    usage: Usage,
    push: Push,
    streams: Arc<Mutex<Streams>>,
    status_streams: Arc<Mutex<Streams>>,
    clock: Arc<Mutex<Clock>>,
    downloads: Arc<Semaphore>,
}

/// 열린 이벤트 흐름. 앞이 가장 오래된 것이고, 보내는 쪽을 버리면 그 흐름이 끝난다.
#[derive(Default)]
struct Streams {
    last: u64,
    open: VecDeque<(u64, oneshot::Sender<()>)>,
}

/// 흐름이 끝나면 자리를 비운다.
struct Slot(Arc<Mutex<Streams>>, u64);

impl Drop for Slot {
    fn drop(&mut self) {
        lock(&self.0).open.retain(|(id, _)| *id != self.1);
    }
}

/// 자리를 잡는다. 자리가 없으면 가장 오래된 흐름을 끝낸다. 사라진 연결이 새 연결을 막지 않게 한다.
fn admit(streams: &Arc<Mutex<Streams>>, max: usize) -> (Slot, oneshot::Receiver<()>) {
    let mut streams_now = lock(streams);
    while streams_now.open.len() >= max {
        streams_now.open.pop_front();
    }
    streams_now.last += 1;
    let (sender, evicted) = oneshot::channel();
    let id = streams_now.last;
    streams_now.open.push_back((id, sender));
    (Slot(streams.clone(), id), evicted)
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

type Shared = State<Arc<App>>;

pub fn router(config: Config) -> Router {
    let clock = Arc::new(Mutex::new(Clock { state: "idle", since: now_ms() }));
    // 상태가 바뀐 때를 놓치지 않도록, 보는 이가 없어도 알림마다 시계를 맞춘다.
    if let Ok(mut notices) = config.manager.subscribe() {
        let (manager, clock) = (config.manager.clone(), clock.clone());
        tokio::spawn(async move {
            loop {
                match notices.recv().await {
                    Err(RecvError::Closed) => break,
                    Ok(notice) if !changed(&notice.update) => {}
                    _ => {
                        read(&manager, &clock).await;
                    }
                }
            }
        });
    }
    let usage_state = Usage::new(config.models.clone());
    let app = Arc::new(App {
        manager: config.manager,
        bind: config.bind,
        apk: config.apk,
        updates: config.updates,
        vault: config.vault,
        stop: config.stop,
        models: Models::new(config.models),
        usage: usage_state,
        push: config.push,
        streams: Arc::default(),
        status_streams: Arc::default(),
        clock,
        downloads: Arc::new(Semaphore::new(MAX_DOWNLOADS)),
    });
    // 빈 곳(fallback)도 검사를 받도록 layer는 경로와 fallback을 다 단 뒤에 건다.
    Router::new()
        .route("/v1/health", get(health))
        .route("/apk", get(apk))
        .route("/v1/updates", get(updates_list))
        .route("/v1/updates/{platform}", get(update_file))
        .route("/v1/docs", get(docs_list))
        .route("/v1/docs/file", get(docs_file))
        .route("/v1/conversations", get(list).post(create))
        .route("/v1/conversations/{id}", get(history).patch(rename).delete(remove))
        .route("/v1/conversations/{id}/messages", post(send))
        .route("/v1/conversations/{id}/interrupt", post(interrupt))
        .route("/v1/conversations/{id}/engine", post(switch))
        .route("/v1/conversations/{id}/compact", post(compact))
        .route("/v1/conversations/{id}/fork", post(fork))
        .route("/v1/conversations/{id}/btw", post(btw))
        .route("/v1/attachments", post(upload))
        .route("/v1/attachments/{id}", get(download))
        .route("/v1/events", get(events))
        .route("/v1/models", get(models))
        .route("/v1/usage", get(usage))
        .route("/v1/status", get(status_now))
        .route("/v1/status/events", get(status_events))
        .route("/v1/push", get(push_status))
        .route("/v1/push/devices", post(push_register).delete(push_unregister))
        .fallback(missing)
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(middleware::from_fn_with_state(app.clone(), guard))
        .with_state(app)
}

/// 토큰을 쓰지 않으므로 모든 경로가 먼저 이 검사를 받는다. 연결한 상대가 루프백이나 Tailscale 주소가
/// 아니면 403, 브라우저에서 온 것 같거나 Host가 묶은 주소와 다르면 403, 본문이 JSON이 아니면 415.
async fn guard(State(app): Shared, request: Request, next: Next) -> Response {
    let peer = request.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
    if !peer.is_some_and(access::allowed_address) {
        return problem(StatusCode::FORBIDDEN, "forbidden", "이 주소에서 온 요청은 받지 않습니다.");
    }
    let binary = request.method() == Method::POST && request.uri().path() == "/v1/attachments";
    match access::browser_refusal(request.headers(), app.bind, binary) {
        None => next.run(request).await,
        Some(Refusal::Media) => {
            problem(StatusCode::UNSUPPORTED_MEDIA_TYPE, "unsupported_media", "본문은 application/json이어야 합니다.")
        }
        Some(Refusal::Octet) => problem(
            StatusCode::UNSUPPORTED_MEDIA_TYPE,
            "unsupported_media",
            "파일 본문은 application/octet-stream이어야 합니다.",
        ),
        Some(Refusal::Origin | Refusal::FetchSite) => {
            problem(StatusCode::FORBIDDEN, "forbidden", "브라우저에서 온 요청은 받지 않습니다.")
        }
        Some(Refusal::Host) => {
            problem(StatusCode::FORBIDDEN, "forbidden", "Host 주소가 서버의 주소와 다릅니다.")
        }
    }
}

async fn missing() -> Response {
    problem(StatusCode::NOT_FOUND, "not_found", "없는 주소입니다.")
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
            Error::Unsupported => (StatusCode::BAD_REQUEST, "unsupported"),
            Error::TooLarge => (StatusCode::PAYLOAD_TOO_LARGE, "too_large"),
            Error::TooMany | Error::MissingFile => (StatusCode::BAD_REQUEST, "invalid"),
            Error::Unforkable | Error::Unasked => (StatusCode::BAD_REQUEST, "unsupported"),
            Error::Engine(_) => (StatusCode::BAD_GATEWAY, "engine"),
            Error::Timeout => (StatusCode::GATEWAY_TIMEOUT, "timeout"),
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
    #[serde(default)]
    text: String,
    /// `POST /v1/attachments`가 준 번호들.
    #[serde(default)]
    attachments: Vec<String>,
}

#[derive(Deserialize)]
struct Fork {
    title: Option<String>,
}

#[derive(Deserialize)]
struct Aside {
    #[serde(default)]
    text: String,
    /// 앞선 곁질문과 답. 없으면 빈 목록이다.
    #[serde(default)]
    history: Vec<Exchange>,
}

#[derive(Deserialize)]
struct Exchange {
    #[serde(default)]
    question: String,
    #[serde(default)]
    answer: String,
}

/// 제목과 보관 여부. 없는 것은 그대로 둔다.
#[derive(Deserialize)]
struct Patch {
    title: Option<String>,
    archived: Option<bool>,
}

async fn health() -> Json<Value> {
    Json(json!({"ok": true, "version": env!("CARGO_PKG_VERSION"), "api": API_VERSION}))
}

async fn models(State(app): Shared) -> Json<Value> {
    Json(json!(*app.models.get().await))
}

/// 세 CLI의 남은 한도. 60초 기억하며, `refresh=1`은 10초보다 오래된 답만 새로 만든다.
async fn usage(State(app): Shared, RawQuery(query): RawQuery) -> Response {
    let refresh = query.as_deref().is_some_and(|q| q.split('&').any(|p| p == "refresh=1"));
    no_store(Json(app.usage.get(refresh).await.json()).into_response())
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
    app.manager.send_with_files(id(&raw)?, m.text, m.attachments).await?;
    Ok(ok())
}

async fn rename(State(app): Shared, UrlPath(raw): UrlPath<String>, patch: Result<Bytes, BytesRejection>) -> Answer {
    let p: Patch = body(patch)?;
    if p.title.is_none() && p.archived.is_none() {
        return Err(Error::Invalid.into());
    }
    Ok(Json(json!(app.manager.update(id(&raw)?, p.title, p.archived).await?)))
}

/// 분기해 새 대화를 만든다. 새 대화는 `201`이다.
async fn fork(State(app): Shared, UrlPath(raw): UrlPath<String>, settings: Result<Bytes, BytesRejection>) -> Result<Response, Failed> {
    let f: Fork = body(settings)?;
    let info = app.manager.fork(id(&raw)?, f.title).await?;
    Ok((StatusCode::CREATED, Json(json!(info))).into_response())
}

/// 곁질문 하나에 답한다. 기록은 바뀌지 않는다.
async fn btw(State(app): Shared, UrlPath(raw): UrlPath<String>, settings: Result<Bytes, BytesRejection>) -> Answer {
    let a: Aside = body(settings)?;
    let history = a.history.into_iter().map(|e| (e.question, e.answer)).collect();
    let answer = app.manager.btw_with_history(id(&raw)?, a.text, history).await?;
    Ok(Json(json!({"answer": answer})))
}

async fn compact(State(app): Shared, UrlPath(raw): UrlPath<String>) -> Answer {
    app.manager.compact(id(&raw)?).await?;
    Ok(ok())
}

/// 본문이 파일 그대로다(`application/octet-stream`). 이름은 쿼리 `name`으로 받는다.
async fn upload(State(app): Shared, RawQuery(query): RawQuery, request: Request) -> Answer {
    let name = query_value(query.as_deref(), "name").unwrap_or_else(|| "file".into());
    // 파일 크기 한도는 여기서 건다. 밖의 본문 한도(256KiB)는 이 주소에 적용하지 않는다.
    let data = to_bytes(request.into_body(), MAX_UPLOAD).await.map_err(|_| Failed::from(Error::TooLarge))?;
    Ok(Json(json!(app.manager.upload(&name, Vec::from(data)).await?)))
}

/// 올린 파일을 내려받는다. 이름은 헤더에 UTF-8로 적는다.
async fn download(State(app): Shared, UrlPath(raw): UrlPath<String>) -> Response {
    match app.manager.attachment(raw).await {
        Ok((file, bytes)) => {
            let disposition = format!("attachment; filename*=UTF-8''{}", percent_encode(&file.name));
            let mut response = bytes.into_response();
            let headers = response.headers_mut();
            headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
            if let Ok(value) = HeaderValue::from_str(&disposition) {
                headers.insert(header::CONTENT_DISPOSITION, value);
            }
            no_store(response)
        }
        Err(Error::MissingFile) => problem(StatusCode::NOT_FOUND, "not_found", "파일이 없습니다."),
        Err(e) => Failed::from(e).into_response(),
    }
}

/// 쿼리의 값 하나. `%XX`만 풀고 `+`는 그대로 둔다. 잘못된 `%`는 그대로 둔다.
fn query_value(query: Option<&str>, name: &str) -> Option<String> {
    let value = query?.split('&').find_map(|p| p.strip_prefix(name)?.strip_prefix('='))?;
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = bytes.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok());
        match (bytes[i], hex.and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(byte)) => {
                out.push(byte);
                i += 3;
            }
            _ => {
                out.push(bytes[i]);
                i += 1;
            }
        }
    }
    let decoded = String::from_utf8_lossy(&out).into_owned();
    (!decoded.is_empty()).then_some(decoded)
}

/// `filename*=UTF-8''` 값. 영숫자와 `-._~`만 그대로 둔다.
fn percent_encode(name: &str) -> String {
    name.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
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
        "model": d.model, "effort": d.effort, "thinking": d.thinking, "context": d.context, "window": d.window,
    })
}

/// 밖에 내지 않는 알림(CLI의 대화 번호)은 None.
fn notice_json(notice: &Notice) -> Option<Value> {
    let (kind, extra) = match &notice.update {
        Update::Event(Event::Session(_) | Event::Compacted | Event::Agent(_)) => return None,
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
    let (slot, evicted) = admit(&app.streams, MAX_STREAMS);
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
    // 연결하자마자 한 줄을 보낸다. iOS는 본문의 첫 바이트가 올 때까지 연결이 열린 것을 알려 주지 않는다.
    let hello = stream::once(async { Ok::<_, Infallible>(SseEvent::default().comment("connected")) });
    Ok(Sse::new(hello.chain(events)).keep_alive(keep_alive).into_response())
}

/// 상태 창이 읽는 값. 대화 제목이나 내용은 없다.
#[derive(Clone, PartialEq)]
struct Source {
    name: &'static str,
    state: &'static str,
    active: usize,
}

#[derive(Clone, PartialEq)]
struct Status {
    state: &'static str,
    since: u64,
    sources: Vec<Source>,
}

impl Status {
    fn json(&self) -> Value {
        let sources: Vec<Value> = self
            .sources
            .iter()
            .map(|s| json!({"name": s.name, "state": s.state, "active": s.active}))
            .collect();
        json!({"version": 1, "state": self.state, "since": self.since, "time": now_ms(), "sources": sources})
    }
}

/// 전체 상태가 마지막으로 바뀐 때. 서버를 켠 때부터 센다.
struct Clock {
    state: &'static str,
    since: u64,
}

fn now_ms() -> u64 {
    u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis())).unwrap_or(u64::MAX)
}

/// 상태나 흐름 수가 바뀔 수 있는 알림인가. 글이 오가는 알림은 상태를 바꾸지 않는다.
fn changed(update: &Update) -> bool {
    matches!(update, Update::Changed(_) | Update::Deleted)
}

async fn read(manager: &Manager, clock: &Mutex<Clock>) -> Status {
    let source = match manager.busy().await {
        Ok(active) => Source { name: "app", state: if active > 0 { "working" } else { "idle" }, active },
        Err(_) => Source { name: "app", state: "unknown", active: 0 },
    };
    let sources = vec![source];
    let state = if sources.iter().any(|s| s.state == "working") {
        "working"
    } else if sources.iter().any(|s| s.state == "unknown") {
        "unknown"
    } else {
        "idle"
    };
    let mut now = lock(clock);
    if now.state != state {
        now.state = state;
        now.since = now_ms();
    }
    Status { state, since: now.since, sources }
}

fn no_store(mut response: Response) -> Response {
    response.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    response
}

async fn status_now(State(app): Shared) -> Response {
    let status = read(&app.manager, &app.clock).await;
    no_store(Json(status.json()).into_response())
}

/// 연결하면 지금 상태를 보내고, 상태나 흐름 수가 바뀔 때마다 전체를 다시 보낸다.
async fn status_events(State(app): Shared) -> Result<Response, Failed> {
    let notices = app.manager.subscribe()?;
    let (slot, evicted) = admit(&app.status_streams, MAX_STATUS_STREAMS);
    let state = (app.clone(), notices, app.stop.clone(), evicted, slot, None::<Status>);
    let events = stream::unfold(state, |(app, mut notices, mut stop, mut evicted, slot, mut sent)| async move {
        loop {
            let now = read(&app.manager, &app.clock).await;
            if sent.as_ref() != Some(&now) {
                let event = SseEvent::default().data(now.json().to_string());
                sent = Some(now);
                return Some((Ok::<_, Infallible>(event), (app, notices, stop, evicted, slot, sent)));
            }
            loop {
                tokio::select! {
                    biased;
                    _ = stop.wait_for(|stop| *stop) => return None,
                    _ = &mut evicted => return None,
                    received = notices.recv() => match received {
                        Err(RecvError::Closed) => return None,
                        Err(RecvError::Lagged(_)) => break,
                        Ok(notice) if changed(&notice.update) => break,
                        Ok(_) => {}
                    },
                }
            }
        }
    });
    let keep_alive = KeepAlive::new().interval(STATUS_PING).text("ping");
    Ok(no_store(Sse::new(events).keep_alive(keep_alive).into_response()))
}

/// 푸시 기기 한 대. `sandbox`는 APNs에만 뜻이 있다.
#[derive(Deserialize)]
struct Device {
    platform: String,
    token: String,
    #[serde(default)]
    sandbox: bool,
}

/// 어느 보내는 곳이 켜졌는지만 알린다. 토큰이나 설정 값은 주지 않는다.
async fn push_status(State(app): Shared) -> Json<Value> {
    let (fcm, apns) = app.push.configured();
    Json(json!({"fcm": fcm, "apns": apns}))
}

/// 같은 기기를 다시 등록하면 한 대로 친다. 기기는 최대 20대다.
async fn push_register(State(app): Shared, raw: Result<Bytes, BytesRejection>) -> Answer {
    let d: Device = body(raw)?;
    let device = push::Device::parse(&d.platform, &d.token, d.sandbox).ok_or(Error::Invalid)?;
    app.push.register(device).map_err(|_| Error::Storage)?;
    Ok(ok())
}

/// 없는 기기를 지워도 `ok`다.
async fn push_unregister(State(app): Shared, raw: Result<Bytes, BytesRejection>) -> Answer {
    let d: Device = body(raw)?;
    let device = push::Device::parse(&d.platform, &d.token, false).ok_or(Error::Invalid)?;
    let platform: Platform = device.platform;
    app.push.unregister(platform, &device.token).map_err(|_| Error::Storage)?;
    Ok(ok())
}

/// 볼트 문서 목록. 볼트가 없으면 빈 목록이다.
async fn docs_list(State(app): Shared) -> Response {
    let vault = app.vault.clone();
    match tokio::task::spawn_blocking(move || docs::manifest(&vault)).await {
        Ok(Ok(manifest)) => no_store(Json(json!(manifest)).into_response()),
        _ => Failed::from(Error::Storage).into_response(),
    }
}

/// 목록에 든 종류의 파일 하나. 받을 수 없는 경로와 없는 파일은 모두 404다.
async fn docs_file(State(app): Shared, RawQuery(query): RawQuery) -> Response {
    let missing = || problem(StatusCode::NOT_FOUND, "not_found", "없는 문서입니다.");
    let Some(raw) = query_value(query.as_deref(), "path") else {
        return missing();
    };
    let vault = app.vault.clone();
    match tokio::task::spawn_blocking(move || docs::read(&vault, &raw)).await {
        Ok(Ok(Some((bytes, kind)))) => {
            let mut response = bytes.into_response();
            response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
            no_store(response)
        }
        Ok(Ok(None)) => missing(),
        _ => Failed::from(Error::Storage).into_response(),
    }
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
    let mut response = stream_file(file, meta.len(), permit);
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/vnd.android.package-archive"));
    headers.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment; filename=\"airis.apk\""));
    response
}

/// 파일을 조각으로 흘려 보낸다. 길이는 `len`만큼이고, 응답이 끝나거나 버려질 때 `permit`이 풀린다.
fn stream_file(file: tokio::fs::File, len: u64, permit: OwnedSemaphorePermit) -> Response {
    let chunks = stream::try_unfold((file.take(len), permit), |(mut file, permit)| async move {
        let mut chunk = vec![0; 64 * 1024];
        let n = file.read(&mut chunk).await?;
        chunk.truncate(n);
        Ok::<_, io::Error>((n > 0).then(|| (Bytes::from(chunk), (file, permit))))
    });
    let mut response = Body::from_stream(chunks).into_response();
    response.headers_mut().insert(header::CONTENT_LENGTH, HeaderValue::from(len));
    response
}

/// 업데이트 목록. 게시된 것이 없으면 빈 객체다. 내용이 자주 바뀌므로 저장하지 않는다.
async fn updates_list(State(app): Shared) -> Response {
    let dir = app.updates.clone();
    match tokio::task::spawn_blocking(move || updates::published(&dir)).await {
        Ok(Ok(map)) => no_store(Json(Value::Object(map)).into_response()),
        _ => Failed::from(Error::Storage).into_response(),
    }
}

/// 플랫폼의 업데이트 파일 하나. 목록에 없는 플랫폼, 없는 파일, 크기가 다른 파일은 모두 404다.
async fn update_file(State(app): Shared, UrlPath(platform): UrlPath<String>) -> Response {
    let missing = || problem(StatusCode::NOT_FOUND, "not_found", "파일이 없습니다.");
    let Some(name) = updates::file_name(&platform) else {
        return missing();
    };
    let dir = app.updates.clone();
    let listed = match tokio::task::spawn_blocking({
        let platform = platform.clone();
        move || updates::published(&dir).map(|map| map.get(&platform).and_then(|e| e["size"].as_u64()))
    })
    .await
    {
        Ok(Ok(Some(size))) => size,
        Ok(Ok(None)) => return missing(),
        _ => return Failed::from(Error::Storage).into_response(),
    };
    let Ok(permit) = app.downloads.clone().try_acquire_owned() else {
        return problem(StatusCode::TOO_MANY_REQUESTS, "full", "내려받는 연결이 너무 많습니다.");
    };
    let path = app.updates.join(name);
    let opened = tokio::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
        .await;
    let Ok(file) = opened else {
        return missing();
    };
    // 목록을 읽은 뒤 파일이 바뀌었으면(게시 중) 없는 것으로 본다.
    let Ok(meta) = file.metadata().await else {
        return missing();
    };
    if !meta.is_file() || meta.len() != listed {
        return missing();
    }
    let mut response = stream_file(file, listed, permit);
    response.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    no_store(response)
}

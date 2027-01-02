//! Whiteboards. Each board is one `<id>.json` file in `boards/` under the relay state folder. The contract is the "Boards" section of
//! `API.md`; the limits there are enforced here.
//!
//! Writes are atomic (a temporary file, then rename, then fsync of the folder). Files are mode 600. A deleted board moves to
//! `boards/.trash/`. Each write is checked against the `rev` the client read (optimistic concurrency), and every change is announced on the
//! event stream (`Boards::subscribe`).
//!
//! A mutex serializes all reads and writes, so the rev check, the board count, and the write happen together. Files are small, so the
//! work is done directly on the request task.

use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use axum::body::to_bytes;
use axum::extract::{FromRef, Path as UrlPath, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use ring::rand::{SecureRandom, SystemRandom};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use tokio::sync::broadcast;

/// Boards kept in `boards/` (not counting the trash).
pub const MAX_BOARDS: usize = 200;
/// Elements per board.
pub const MAX_ELEMENTS: usize = 2000;
/// Size of one board file.
pub const MAX_BOARD_BYTES: usize = 1024 * 1024;
/// Points of a `path`.
pub const MAX_POINTS: usize = 2000;
/// Largest body a board route reads. A full board plus its envelope fits well inside this.
const MAX_REQUEST: usize = 2 * 1024 * 1024;
const TITLE_MAX: usize = 200;
const TEXT_MAX: usize = 4000;
const ELEMENT_ID_MAX: usize = 64;
const COORD_MAX: f64 = 1_000_000.0;
const DEFAULT_TITLE: &str = "Untitled board";
const TRASH: &str = ".trash";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Rect,
    Ellipse,
    Line,
    Arrow,
    Path,
    Text,
    Note,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Color {
    Default,
    Red,
    Orange,
    Yellow,
    Green,
    Blue,
    Purple,
}

/// One drawing element. Unknown fields are refused. Which fields are required depends on `kind` (see `validate_element`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Element {
    pub id: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub w: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub h: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points: Option<Vec<[f64; 2]>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<Color>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Board {
    pub id: String,
    pub title: String,
    pub rev: u64,
    pub created: u64,
    pub updated: u64,
    pub elements: Vec<Element>,
}

/// What the event stream sends for a change: `{"type":"board","id":0,"board":"<id>","rev":<n>,"deleted"?:true}`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Change {
    pub id: String,
    pub rev: u64,
    pub deleted: bool,
}

impl Change {
    pub fn json(&self) -> Value {
        let mut value = json!({"type": "board", "id": 0, "board": self.id, "rev": self.rev});
        if self.deleted {
            value["deleted"] = json!(true);
        }
        value
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    Invalid(String),
    NotFound,
    Conflict,
    TooLarge(String),
    Full,
    Storage,
}

impl Error {
    fn status(&self) -> (StatusCode, &'static str) {
        match self {
            Error::Invalid(_) => (StatusCode::BAD_REQUEST, "invalid"),
            Error::NotFound => (StatusCode::NOT_FOUND, "not_found"),
            Error::Conflict => (StatusCode::CONFLICT, "conflict"),
            Error::TooLarge(_) => (StatusCode::PAYLOAD_TOO_LARGE, "too_large"),
            Error::Full => (StatusCode::TOO_MANY_REQUESTS, "full"),
            Error::Storage => (StatusCode::INTERNAL_SERVER_ERROR, "storage"),
        }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::Invalid(message) | Error::TooLarge(message) => f.write_str(message),
            Error::NotFound => f.write_str("No such board."),
            Error::Conflict => f.write_str("The board changed since the rev you sent. Read it again and retry."),
            Error::Full => write!(f, "The relay already holds {MAX_BOARDS} boards. Remove one first."),
            Error::Storage => f.write_str("The board file could not be read or written."),
        }
    }
}

impl IntoResponse for Error {
    fn into_response(self) -> Response {
        let (status, code) = self.status();
        (status, Json(json!({"error": code, "message": self.to_string()}))).into_response()
    }
}

fn invalid(message: impl Into<String>) -> Error {
    Error::Invalid(message.into())
}

/// The board store. Cheap to clone; all clones share the lock and the event channel.
#[derive(Clone)]
pub struct Boards(Arc<Inner>);

struct Inner {
    dir: PathBuf,
    lock: Mutex<()>,
    changes: broadcast::Sender<Change>,
}

impl Boards {
    /// Nothing is touched on disk until the first request needs it.
    pub fn new(dir: impl Into<PathBuf>) -> Boards {
        let (changes, _) = broadcast::channel(256);
        Boards(Arc::new(Inner { dir: dir.into(), lock: Mutex::new(()), changes }))
    }

    /// Changes from now on. A receiver that falls behind gets `Lagged`.
    pub fn subscribe(&self) -> broadcast::Receiver<Change> {
        self.0.changes.subscribe()
    }

    fn lock(&self) -> MutexGuard<'_, ()> {
        self.0.lock.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn path(&self, id: &str) -> PathBuf {
        self.0.dir.join(format!("{id}.json"))
    }

    /// Every readable board, newest first. Unreadable files are skipped and logged.
    pub fn list(&self) -> Result<Vec<Board>, Error> {
        let _guard = self.lock();
        let mut boards = Vec::new();
        for id in self.ids()? {
            match read_file(&self.path(&id)) {
                Ok(board) => boards.push(board),
                Err(_) => eprintln!("보드 파일 {id}.json을 읽을 수 없어 목록에서 뺐습니다."),
            }
        }
        boards.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.id.cmp(&b.id)));
        Ok(boards)
    }

    pub fn get(&self, id: &str) -> Result<Board, Error> {
        let _guard = self.lock();
        self.read(id)
    }

    fn read(&self, id: &str) -> Result<Board, Error> {
        if !is_id(id) {
            return Err(Error::NotFound);
        }
        read_file(&self.path(id))
    }

    /// The ids of the board files in `boards/`. Folders, hidden files and other names are not boards.
    fn ids(&self) -> Result<Vec<String>, Error> {
        let entries = match fs::read_dir(&self.0.dir) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => {
                eprintln!("보드 폴더 {}를 열 수 없습니다: {e}", self.0.dir.display());
                return Err(Error::Storage);
            }
        };
        let mut ids = Vec::new();
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(id) = name.to_str().and_then(|n| n.strip_suffix(".json")) else { continue };
            if is_id(id) && entry.file_type().is_ok_and(|t| t.is_file()) {
                ids.push(id.to_string());
            }
        }
        Ok(ids)
    }

    /// A new board at rev 1. A missing title is "Untitled board".
    pub fn create(&self, title: Option<&str>) -> Result<Board, Error> {
        let title = match title {
            Some(title) => clean_title(title)?,
            None => DEFAULT_TITLE.to_string(),
        };
        let _guard = self.lock();
        if self.ids()?.len() >= MAX_BOARDS {
            return Err(Error::Full);
        }
        let now = now_ms();
        let board = Board { id: new_id()?, title, rev: 1, created: now, updated: now, elements: Vec::new() };
        self.store(&board)?;
        self.notify(&board.id, board.rev, false);
        Ok(board)
    }

    /// Replaces the title and/or the whole element list, if `rev` is the board's current rev. The rev then goes up by one.
    pub fn update(&self, id: &str, rev: u64, title: Option<&str>, elements: Option<Vec<Element>>) -> Result<Board, Error> {
        let title = title.map(clean_title).transpose()?;
        let _guard = self.lock();
        let mut board = self.read(id)?;
        if board.rev != rev {
            return Err(Error::Conflict);
        }
        if let Some(title) = title {
            board.title = title;
        }
        if let Some(elements) = elements {
            validate_elements(&elements)?;
            board.elements = elements;
        }
        board.rev += 1;
        board.updated = now_ms();
        self.store(&board)?;
        self.notify(&board.id, board.rev, false);
        Ok(board)
    }

    /// Moves the board file to `boards/.trash/`. It is no longer listed or readable.
    pub fn delete(&self, id: &str) -> Result<(), Error> {
        if !is_id(id) {
            return Err(Error::NotFound);
        }
        let _guard = self.lock();
        let path = self.path(id);
        // A file that cannot be parsed can still be moved away, so its rev is only used for the event.
        let rev = match read_file(&path) {
            Ok(board) => board.rev,
            Err(Error::NotFound) => return Err(Error::NotFound),
            Err(_) => 0,
        };
        let trash = self.0.dir.join(TRASH);
        ensure_dir(&trash)?;
        let target = trash.join(format!("{id}-{}.json", now_ms()));
        fs::rename(&path, &target).map_err(|e| {
            eprintln!("보드 {id}를 휴지통으로 옮길 수 없습니다: {e}");
            Error::Storage
        })?;
        sync_dir(&self.0.dir);
        self.notify(id, rev, true);
        Ok(())
    }

    fn store(&self, board: &Board) -> Result<(), Error> {
        let bytes = serde_json::to_vec(board).map_err(|_| Error::Storage)?;
        if bytes.len() > MAX_BOARD_BYTES {
            return Err(Error::TooLarge(format!("A board may be at most {MAX_BOARD_BYTES} bytes as a file.")));
        }
        ensure_dir(&self.0.dir)?;
        write_atomic(&self.0.dir, &format!("{}.json", board.id), &bytes)
    }

    fn notify(&self, id: &str, rev: u64, deleted: bool) {
        // No receiver is not an error; the event stream subscribes only while someone is connected.
        let _ = self.0.changes.send(Change { id: id.to_string(), rev, deleted });
    }
}

fn read_file(path: &Path) -> Result<Board, Error> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(Error::NotFound),
        Err(e) => {
            eprintln!("보드 파일 {}를 읽을 수 없습니다: {e}", path.display());
            return Err(Error::Storage);
        }
    };
    serde_json::from_slice(&bytes).map_err(|e| {
        eprintln!("보드 파일 {}의 내용이 잘못됐습니다: {e}", path.display());
        Error::Storage
    })
}

pub(crate) fn ensure_dir(dir: &Path) -> Result<(), Error> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(dir).map_err(|e| {
        eprintln!("보드 폴더 {}를 만들 수 없습니다: {e}", dir.display());
        Error::Storage
    })
}

/// Writes through a temporary file in the same folder, so a reader never sees a half-written board.
pub(crate) fn write_atomic(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), Error> {
    let temp = dir.join(format!(".{name}.{}.tmp", random_hex(8)?));
    let result = write_temp(&temp, &dir.join(name), bytes);
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result.map_err(|e| {
        eprintln!("보드 파일 {name}을 쓸 수 없습니다: {e}");
        Error::Storage
    })?;
    sync_dir(dir);
    Ok(())
}

fn write_temp(temp: &Path, target: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    fs::rename(temp, target)
}

/// Makes a rename durable. Best effort: a failure here is logged, the write itself has already happened.
fn sync_dir(dir: &Path) {
    if let Err(e) = File::open(dir).and_then(|d| d.sync_all()) {
        eprintln!("보드 폴더 {}를 동기화하지 못했습니다: {e}", dir.display());
    }
}

pub(crate) fn now_ms() -> u64 {
    u64::try_from(SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis())).unwrap_or(u64::MAX)
}

fn random_hex(bytes: usize) -> Result<String, Error> {
    let mut buf = vec![0u8; bytes];
    SystemRandom::new().fill(&mut buf).map_err(|_| Error::Storage)?;
    Ok(buf.iter().map(|b| format!("{b:02x}")).collect())
}

fn new_id() -> Result<String, Error> {
    random_hex(16)
}

/// A board id is 32 lowercase hex characters.
fn is_id(id: &str) -> bool {
    id.len() == 32 && id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Trims the title. It must be 1 to 200 characters with no control characters.
fn clean_title(raw: &str) -> Result<String, Error> {
    let title = raw.trim();
    if title.is_empty() || title.chars().count() > TITLE_MAX || title.chars().any(char::is_control) {
        return Err(invalid(format!("title must be 1 to {TITLE_MAX} characters with no control characters")));
    }
    Ok(title.to_string())
}

fn valid_element_id(id: &str) -> bool {
    (1..=ELEMENT_ID_MAX).contains(&id.chars().count()) && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

fn in_range(value: f64) -> bool {
    value.is_finite() && value.abs() <= COORD_MAX
}

/// Checks every element and the element count, and that ids are unique.
pub fn validate_elements(elements: &[Element]) -> Result<(), Error> {
    if elements.len() > MAX_ELEMENTS {
        return Err(Error::TooLarge(format!("A board may hold at most {MAX_ELEMENTS} elements.")));
    }
    let mut seen = HashSet::new();
    for element in elements {
        validate_element(element)?;
        if !seen.insert(element.id.as_str()) {
            return Err(invalid(format!("duplicate element id \"{}\"", element.id)));
        }
    }
    Ok(())
}

/// Rules by type. `rect`, `ellipse`, `text` and `note` take `x`, `y`, `w`, `h` and no points. `line` and `arrow` take exactly 2 points.
/// `path` takes 2 to 2000 points. Only the boxed types take `text`, at most 4000 characters.
fn validate_element(e: &Element) -> Result<(), Error> {
    if !valid_element_id(&e.id) {
        return Err(invalid(format!("element id \"{}\" must be 1 to {ELEMENT_ID_MAX} letters, digits, _ or -", e.id)));
    }
    let name = &e.id;
    let boxed = matches!(e.kind, Kind::Rect | Kind::Ellipse | Kind::Text | Kind::Note);
    if boxed {
        if e.points.is_some() {
            return Err(invalid(format!("{name}: points are only for line, arrow and path")));
        }
        for (field, value) in [("x", e.x), ("y", e.y), ("w", e.w), ("h", e.h)] {
            match value {
                Some(v) if in_range(v) => {}
                _ => {
                    return Err(invalid(format!(
                        "{name}: {field} is required for this type and must be a number from -1000000 to 1000000"
                    )));
                }
            }
        }
    } else {
        if [e.x, e.y, e.w, e.h].iter().any(Option::is_some) {
            return Err(invalid(format!("{name}: x, y, w and h are only for rect, ellipse, text and note")));
        }
        let points = e.points.as_deref().ok_or_else(|| invalid(format!("{name}: points are required for this type")))?;
        let count_ok = match e.kind {
            Kind::Path => (2..=MAX_POINTS).contains(&points.len()),
            _ => points.len() == 2,
        };
        if !count_ok {
            let rule = if e.kind == Kind::Path { "2 to 2000 points" } else { "exactly 2 points" };
            return Err(invalid(format!("{name}: this type takes {rule}")));
        }
        if points.iter().flatten().any(|v| !in_range(*v)) {
            return Err(invalid(format!("{name}: points must be numbers from -1000000 to 1000000")));
        }
    }
    if let Some(text) = &e.text {
        if !boxed {
            return Err(invalid(format!("{name}: text is only for rect, ellipse, text and note")));
        }
        if text.chars().count() > TEXT_MAX {
            return Err(invalid(format!("{name}: text may be at most {TEXT_MAX} characters")));
        }
    }
    Ok(())
}

/// Summary of one board for the list.
fn summary(board: &Board) -> Value {
    json!({"id": board.id, "title": board.title, "rev": board.rev, "updated": board.updated})
}

/// Body as a JSON object. An empty body is `None`. Any other body must be a JSON object.
async fn read_body(request: Request) -> Result<Option<Map<String, Value>>, Error> {
    let bytes = to_bytes(request.into_body(), MAX_REQUEST)
        .await
        .map_err(|_| Error::TooLarge(format!("The request body may be at most {MAX_REQUEST} bytes.")))?;
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return Ok(None);
    }
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(map)) => Ok(Some(map)),
        _ => Err(invalid("The body must be a JSON object.")),
    }
}

/// The board routes. Merged into the relay router, so the access checks in `api` apply to them too. The state must give `Boards`.
pub fn router<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    Boards: FromRef<S>,
{
    Router::new()
        .route("/v1/boards", get(list_boards).post(create_board))
        .route("/v1/boards/{id}", get(get_board).put(put_board).delete(delete_board))
}

async fn list_boards(State(boards): State<Boards>) -> Result<Response, Error> {
    let list: Vec<Value> = boards.list()?.iter().map(summary).collect();
    Ok(Json(list).into_response())
}

async fn create_board(State(boards): State<Boards>, request: Request) -> Result<Response, Error> {
    let body = read_body(request).await?;
    let title = match body.as_ref().and_then(|m| m.get("title")) {
        None | Some(Value::Null) => None,
        Some(Value::String(title)) => Some(title.as_str()),
        Some(_) => return Err(invalid("title must be a string")),
    };
    let board = boards.create(title)?;
    Ok((StatusCode::CREATED, Json(board)).into_response())
}

async fn get_board(State(boards): State<Boards>, UrlPath(id): UrlPath<String>) -> Result<Response, Error> {
    Ok(Json(boards.get(&id)?).into_response())
}

async fn put_board(State(boards): State<Boards>, UrlPath(id): UrlPath<String>, request: Request) -> Result<Response, Error> {
    let Some(mut body) = read_body(request).await? else {
        return Err(invalid("The body must be a JSON object with rev."));
    };
    let rev = body.get("rev").and_then(Value::as_u64).ok_or_else(|| invalid("rev must be the rev you read, as an integer"))?;
    let title = match body.remove("title") {
        None | Some(Value::Null) => None,
        Some(Value::String(title)) => Some(title),
        Some(_) => return Err(invalid("title must be a string")),
    };
    let elements = match body.remove("elements") {
        None | Some(Value::Null) => None,
        Some(value) => Some(serde_json::from_value::<Vec<Element>>(value).map_err(|e| invalid(format!("elements: {e}")))?),
    };
    if title.is_none() && elements.is_none() {
        return Err(invalid("Send title, elements, or both."));
    }
    Ok(Json(boards.update(&id, rev, title.as_deref(), elements)?).into_response())
}

async fn delete_board(State(boards): State<Boards>, UrlPath(id): UrlPath<String>) -> Result<Response, Error> {
    boards.delete(&id)?;
    Ok(Json(json!({"ok": true})).into_response())
}

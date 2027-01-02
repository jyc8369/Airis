//! Persisted script-fed dashboards. No agent or subprocess is involved.
use axum::{
    Json, Router,
    extract::{FromRef, Path, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::get,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    sync::{Arc, Mutex},
};

const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_DASHBOARDS: usize = 32;
const MAX_BLOCKS: usize = 64;
const MAX_POINTS: usize = 300;

#[derive(Clone, Copy, Deserialize, Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Kind {
    Number,
    Progress,
    Line,
    Table,
    Text,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Layout {
    title: String,
    kind: Kind,
    x: u32,
    y: u32,
    w: u32,
    h: u32,
    stale_after_ms: u64,
}

#[derive(Clone, Deserialize, Serialize)]
struct Block {
    #[serde(flatten)]
    layout: Layout,
    value: Value,
    updated_at: Option<u64>,
    error: Option<String>,
}

#[derive(Clone, Deserialize, Serialize)]
struct Dashboard {
    title: String,
    rev: u64,
    blocks: BTreeMap<String, Block>,
}

type Data = BTreeMap<String, Dashboard>;
type Result<T> = std::result::Result<T, Error>;
struct Error(StatusCode, &'static str);
impl IntoResponse for Error {
    fn into_response(self) -> Response {
        (self.0, Json(json!({"error": self.1, "message": self.1}))).into_response()
    }
}
fn invalid() -> Error {
    Error(StatusCode::BAD_REQUEST, "invalid dashboard input")
}
fn missing() -> Error {
    Error(StatusCode::NOT_FOUND, "dashboard or block not found")
}
fn storage() -> Error {
    Error(
        StatusCode::INTERNAL_SERVER_ERROR,
        "dashboard storage failed",
    )
}
fn full() -> Error {
    Error(StatusCode::PAYLOAD_TOO_LARGE, "dashboard limit exceeded")
}

#[derive(Clone)]
pub struct Dashboards {
    dir: PathBuf,
    data: Arc<Mutex<Option<Data>>>,
}
impl Dashboards {
    pub fn new(dir: PathBuf) -> Self {
        Self {
            dir,
            data: Arc::new(Mutex::new(None)),
        }
    }

    fn access<T>(&self, write: bool, f: impl FnOnce(&mut Data) -> Result<T>) -> Result<T> {
        let mut guard = self.data.lock().map_err(|_| storage())?;
        if guard.is_none() {
            let data = match fs::read(self.dir.join("data.json")) {
                Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| storage())?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Data::new(),
                Err(_) => return Err(storage()),
            };
            *guard = Some(data);
        }
        let data = guard.as_mut().unwrap();
        if !write {
            return f(data);
        }
        let mut next = data.clone();
        let result = f(&mut next)?;
        let bytes = serde_json::to_vec(&next).map_err(|_| storage())?;
        if bytes.len() > MAX_BYTES {
            return Err(full());
        }
        crate::board::ensure_dir(&self.dir).map_err(|_| storage())?;
        crate::board::write_atomic(&self.dir, "data.json", &bytes).map_err(|_| storage())?;
        *data = next;
        Ok(result)
    }
}

fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}
fn title_ok(title: &str) -> bool {
    !title.trim().is_empty() && title.len() <= 200
}
fn layout_ok(l: &Layout) -> bool {
    title_ok(&l.title)
        && l.w > 0
        && l.h > 0
        && l.x < 12
        && l.w <= 12 - l.x
        && l.y < 256
        && l.h <= 256 - l.y
        && (1000..=86_400_000).contains(&l.stale_after_ms)
}
fn value_ok(kind: Kind, v: &Value) -> bool {
    match kind {
        Kind::Number | Kind::Line => v.as_f64().is_some_and(f64::is_finite),
        Kind::Progress => v.as_f64().is_some_and(|n| (0.0..=100.0).contains(&n)),
        Kind::Text => v.as_str().is_some_and(|s| s.len() <= 4000),
        Kind::Table => v.as_array().is_some_and(|rows| {
            rows.len() <= 100
                && rows.iter().all(|r| {
                    r.as_array().is_some_and(|cells| {
                        cells.len() <= 12
                            && cells.iter().all(|c| {
                                c.is_null()
                                    || c.is_boolean()
                                    || c.is_number()
                                    || c.as_str().is_some_and(|s| s.len() <= 256)
                            })
                    })
                })
        }),
    }
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Title {
    title: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    value: Option<Value>,
    error: Option<String>,
}

pub fn router<S: Clone + Send + Sync + 'static>() -> Router<S>
where
    Dashboards: FromRef<S>,
{
    Router::new()
        .route("/v1/dashboards", get(list))
        .route("/v1/dashboards/{id}", get(read).put(create).delete(remove))
        .route(
            "/v1/dashboards/{id}/blocks/{block}",
            axum::routing::put(layout).delete(remove_block),
        )
        .route(
            "/v1/dashboards/{id}/blocks/{block}/value",
            axum::routing::post(update),
        )
}
async fn list(State(store): State<Dashboards>) -> Result<Json<Value>> {
    store.access(false, |data| {
        Ok(Json(json!(
            data.iter()
                .map(|(id, d)| json!({"id": id, "title": d.title, "rev": d.rev}))
                .collect::<Vec<_>>()
        )))
    })
}
async fn read(State(store): State<Dashboards>, Path(id): Path<String>) -> Result<Json<Value>> {
    store.access(false, |data| {
        let d = data.get(&id).ok_or_else(missing)?;
        let mut value = json!(d);
        value["id"] = json!(id);
        let now = crate::board::now_ms();
        for (id, b) in &d.blocks {
            value["blocks"][id]["stale"] = json!(
                b.updated_at
                    .is_none_or(|t| now.saturating_sub(t) >= b.layout.stale_after_ms)
            );
        }
        Ok(Json(value))
    })
}
async fn create(
    State(store): State<Dashboards>,
    Path(id): Path<String>,
    Json(body): Json<Title>,
) -> Result<StatusCode> {
    if !id_ok(&id) || !title_ok(&body.title) {
        return Err(invalid());
    }
    store.access(true, |data| {
        if !data.contains_key(&id) && data.len() >= MAX_DASHBOARDS {
            return Err(full());
        }
        let d = data.entry(id).or_insert_with(|| Dashboard {
            title: String::new(),
            rev: 0,
            blocks: BTreeMap::new(),
        });
        d.title = body.title;
        d.rev += 1;
        Ok(StatusCode::NO_CONTENT)
    })
}
async fn remove(State(store): State<Dashboards>, Path(id): Path<String>) -> Result<StatusCode> {
    store.access(true, |data| {
        data.remove(&id).ok_or_else(missing)?;
        Ok(StatusCode::NO_CONTENT)
    })
}
async fn layout(
    State(store): State<Dashboards>,
    Path((id, block)): Path<(String, String)>,
    Json(body): Json<Layout>,
) -> Result<StatusCode> {
    if !id_ok(&block) || !layout_ok(&body) {
        return Err(invalid());
    }
    store.access(true, |data| {
        let d = data.get_mut(&id).ok_or_else(missing)?;
        if !d.blocks.contains_key(&block) && d.blocks.len() >= MAX_BLOCKS {
            return Err(full());
        }
        let b = d.blocks.entry(block).or_insert_with(|| Block {
            layout: body.clone(),
            value: Value::Null,
            updated_at: None,
            error: None,
        });
        if b.layout.kind != body.kind {
            return Err(Error(StatusCode::CONFLICT, "block kind cannot change"));
        }
        b.layout = body;
        d.rev += 1;
        Ok(StatusCode::NO_CONTENT)
    })
}
async fn remove_block(
    State(store): State<Dashboards>,
    Path((id, block)): Path<(String, String)>,
) -> Result<StatusCode> {
    store.access(true, |data| {
        let d = data.get_mut(&id).ok_or_else(missing)?;
        d.blocks.remove(&block).ok_or_else(missing)?;
        d.rev += 1;
        Ok(StatusCode::NO_CONTENT)
    })
}
async fn update(
    State(store): State<Dashboards>,
    Path((id, block)): Path<(String, String)>,
    Json(body): Json<Update>,
) -> Result<StatusCode> {
    if body.value.is_some() == body.error.is_some() {
        return Err(invalid());
    }
    store.access(true, |data| {
        let d = data.get_mut(&id).ok_or_else(missing)?;
        let b = d.blocks.get_mut(&block).ok_or_else(missing)?;
        if let Some(error) = body.error {
            if error.trim().is_empty() || error.len() > 1000 {
                return Err(invalid());
            }
            b.error = Some(error);
        } else if let Some(v) = body.value {
            if !value_ok(b.layout.kind, &v) {
                return Err(invalid());
            }
            let now = crate::board::now_ms();
            if b.layout.kind == Kind::Line {
                if !b.value.is_array() {
                    b.value = json!([]);
                }
                let series = b.value.as_array_mut().unwrap();
                if series.len() >= MAX_POINTS {
                    series.remove(0);
                }
                series.push(json!([now, v]));
            } else {
                b.value = v;
            }
            b.error = None;
            b.updated_at = Some(now);
        }
        d.rev += 1;
        Ok(StatusCode::NO_CONTENT)
    })
}

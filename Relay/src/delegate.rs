//! Read-only view of the delegate daemon (`list_agents` over its Unix socket). Used by `GET /v1/agents` and by the `delegate` status source.
//!
//! Only the fields in `Row` are kept. Prompts, instructions, commands, logs, summaries, messages and error text are dropped when the reply is read,
//! so they cannot reach a response. Any failure (missing socket, no reply in 2 s, bad JSON) is reported as `Failed`.
//! Results are remembered for 2 s, and overlapping requests share one call to the daemon.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};
use tokio::sync::Mutex;

/// The daemon's default socket path (`delegate serve --dir .airis/delegate`). `AIRIS_DELEGATE_SOCKET` overrides it.
pub const DEFAULT_SOCKET: &str = ".airis/delegate/delegate.sock";
/// Longest wait for a whole call, and for each read and write on the socket.
const TIMEOUT: Duration = Duration::from_secs(2);
/// How long a result is reused.
const CACHE: Duration = Duration::from_secs(2);
/// How many jobs to ask the daemon for. It always includes every queued, running and held job.
const ASK: u64 = 500;
/// Largest reply accepted, in bytes.
const MAX_REPLY: u64 = 8 << 20;
/// Jobs that are not active are listed only if they were updated this recently.
const RECENT_MS: i64 = 24 * 60 * 60 * 1000;
/// Most jobs listed.
pub const MAX_JOBS: usize = 200;

/// One job as the app may see it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub id: String,
    pub task_id: String,
    pub agent: &'static str,
    pub model: Option<String>,
    pub state: &'static str,
    pub workdir: Option<String>,
    pub depends_on: Vec<String>,
    pub depth: u64,
    pub created: i64,
    pub updated: i64,
}

impl Row {
    pub fn json(&self) -> Value {
        json!({
            "id": self.id,
            "task_id": self.task_id,
            "agent": self.agent,
            "model": self.model,
            "state": self.state,
            "workdir": self.workdir,
            "depends_on": self.depends_on,
            "depth": self.depth,
            "created": self.created,
            "updated": self.updated,
        })
    }
}

/// What one successful read of the daemon holds.
#[derive(Clone, Debug, PartialEq)]
pub struct Snapshot {
    /// Listed jobs, newest first (see `parse`). Only `claude` and `codex` jobs.
    pub rows: Vec<Row>,
    /// Jobs in state `running`, from every agent name. Queued and held jobs do not count.
    pub running: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Reading {
    /// There is no socket file. The status source is left out.
    Missing,
    /// The socket exists but the daemon did not give a usable reply.
    Failed,
    Read(Snapshot),
}

#[derive(Clone)]
pub struct Delegate {
    socket: Arc<PathBuf>,
    cache: Arc<Mutex<Option<(Instant, Reading)>>>,
}

impl Delegate {
    pub fn new(socket: PathBuf) -> Self {
        Delegate {
            socket: Arc::new(socket),
            cache: Arc::default(),
        }
    }

    /// The daemon's current state, reused for up to 2 s.
    pub async fn read(&self) -> Reading {
        let mut cache = self.cache.lock().await;
        if let Some((at, reading)) = cache.as_ref() {
            if at.elapsed() < CACHE {
                return reading.clone();
            }
        }
        let socket = self.socket.clone();
        let reading = match tokio::time::timeout(
            TIMEOUT,
            tokio::task::spawn_blocking(move || read_socket(&socket)),
        )
        .await
        {
            Ok(Ok(reading)) => reading,
            _ => Reading::Failed,
        };
        *cache = Some((Instant::now(), reading.clone()));
        reading
    }
}

/// Blocking read of the socket. Run on a blocking thread.
fn read_socket(socket: &Path) -> Reading {
    if std::fs::symlink_metadata(socket).is_err() {
        return Reading::Missing;
    }
    match call(socket).and_then(|result| parse(&result, now_ms())) {
        Some(snapshot) => Reading::Read(snapshot),
        None => Reading::Failed,
    }
}

/// Sends `list_agents` and returns its `result`. `None` if the reply is not `ok` or cannot be read in time.
fn call(socket: &Path) -> Option<Value> {
    let mut stream = UnixStream::connect(socket).ok()?;
    stream.set_read_timeout(Some(TIMEOUT)).ok()?;
    stream.set_write_timeout(Some(TIMEOUT)).ok()?;
    let request = json!({"method": "list_agents", "params": {"limit": ASK}});
    writeln!(stream, "{request}").ok()?;
    let mut line = String::new();
    BufReader::new(Read::take(&stream, MAX_REPLY))
        .read_line(&mut line)
        .ok()?;
    let reply: Value = serde_json::from_str(&line).ok()?;
    if reply["ok"] != json!(true) {
        return None;
    }
    Some(reply["result"].clone())
}

/// Picks the allowed fields out of the reply. `None` if the reply has no `agents` list.
/// Jobs with an unknown state, or an agent name other than claude or codex, are left out.
pub fn parse(result: &Value, now: i64) -> Option<Snapshot> {
    let jobs = result["agents"].as_array()?;
    let running = jobs
        .iter()
        .filter(|job| job["state"] == json!("running"))
        .count();
    let mut rows: Vec<Row> = jobs.iter().filter_map(|job| row(job)).collect();
    rows.retain(|row| {
        matches!(row.state, "queued" | "running" | "held") || row.updated >= now - RECENT_MS
    });
    rows.sort_by(|a, b| b.updated.cmp(&a.updated).then_with(|| a.id.cmp(&b.id)));
    rows.truncate(MAX_JOBS);
    Some(Snapshot { rows, running })
}

fn row(job: &Value) -> Option<Row> {
    let agent = match job["agent"].as_str()? {
        "claude" => "claude",
        "codex" => "codex",
        _ => return None,
    };
    let state = match job["state"].as_str()? {
        "queued" => "queued",
        "running" => "running",
        "held" => "held",
        "succeeded" => "succeeded",
        "failed" => "failed",
        "cancelled" => "cancelled",
        "blocked" => "blocked",
        "dropped" => "dropped",
        _ => return None,
    };
    let depends_on = job["depends_on"].as_array().map(|ids| {
        ids.iter()
            .filter_map(|id| id.as_str().map(String::from))
            .collect()
    });
    Some(Row {
        id: job["job_id"].as_str()?.to_string(),
        task_id: job["task_id"].as_str()?.to_string(),
        agent,
        model: job["model"].as_str().map(String::from),
        state,
        workdir: job["workdir"].as_str().map(short_path),
        depends_on: depends_on.unwrap_or_default(),
        depth: job["depth"].as_u64().unwrap_or(0),
        created: job["created_ms"].as_i64().unwrap_or(0),
        updated: job["updated_ms"].as_i64().unwrap_or(0),
    })
}

/// The last two components of a path, for example `/root/work/Relay` → `work/Relay`.
fn short_path(path: &str) -> String {
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    parts[parts.len().saturating_sub(2)..].join("/")
}

fn now_ms() -> i64 {
    i64::try_from(
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_millis()),
    )
    .unwrap_or(i64::MAX)
}

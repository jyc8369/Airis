//! List of selectable models and effort levels. Asks each CLI and remembers the answer briefly. Does not go through the conversation manager.
//! An engine whose list cannot be determined gets an empty list.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tokio::time::{Instant, timeout};

use crate::proc;

const KEEP: Duration = Duration::from_secs(10 * 60);
/// If an engine is missing, it is asked again soon.
const KEEP_PARTIAL: Duration = Duration::from_secs(30);
/// Byte limit for reading files and CLI output.
const MAX_OUTPUT: u64 = 8 * 1024 * 1024;
const MAX_MODELS: usize = 200;

/// Order is the order the engine lists them first.
const CLAUDE: [(&str, &str); 4] = [("fable", "Fable"), ("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku")];

#[derive(Debug, Clone, Serialize)]
pub struct Model {
    pub id: String,
    pub label: String,
    pub efforts: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct Catalog {
    pub claude: Vec<Model>,
    pub codex: Vec<Model>,
    pub grok: Vec<Model>,
}

#[derive(Debug, Clone)]
pub struct Sources {
    pub claude_bin: PathBuf,
    pub grok_bin: PathBuf,
    /// The Codex executable used for usage lookup. The model list reads `codex_cache`, so it does not start the CLI.
    pub codex_bin: PathBuf,
    /// The model list Codex has cached.
    pub codex_cache: PathBuf,
    /// The folder the CLI runs in.
    pub cwd: PathBuf,
    /// Time to wait for one CLI.
    pub timeout: Duration,
    /// Time to wait for one CLI in usage lookup (`/v1/usage`).
    pub usage_timeout: Duration,
}

impl Sources {
    pub fn new(cwd: impl Into<PathBuf>) -> Self {
        Sources {
            claude_bin: "claude".into(),
            grok_bin: "grok".into(),
            codex_bin: "codex".into(),
            codex_cache: crate::proc::home().join(".codex/models_cache.json"),
            cwd: cwd.into(),
            timeout: Duration::from_secs(20),
            usage_timeout: Duration::from_secs(25),
        }
    }
}

pub struct Models {
    sources: Sources,
    cache: Mutex<Option<(Instant, Arc<Catalog>)>>,
}

impl Models {
    pub fn new(sources: Sources) -> Self {
        Models { sources, cache: Mutex::default() }
    }

    /// Even when called at the same time, the CLI runs only once.
    pub async fn get(&self) -> Arc<Catalog> {
        let mut cache = self.cache.lock().await;
        if let Some((until, catalog)) = cache.as_ref()
            && Instant::now() < *until
        {
            return catalog.clone();
        }
        let s = &self.sources;
        let (claude, codex, grok) = tokio::join!(
            timeout(s.timeout, claude(s)),
            timeout(s.timeout, codex(&s.codex_cache)),
            timeout(s.timeout, grok(s)),
        );
        let [claude, codex, grok] = [claude, codex, grok].map(|r| {
            let mut models = r.ok().flatten().unwrap_or_default();
            models.truncate(MAX_MODELS);
            models
        });
        let complete = !claude.is_empty() && !codex.is_empty() && !grok.is_empty();
        let catalog = Arc::new(Catalog { claude, codex, grok });
        *cache = Some((Instant::now() + if complete { KEEP } else { KEEP_PARTIAL }, catalog.clone()));
        catalog
    }
}

/// Starts the process. If the returned `Reaper` is dropped, its children are killed too (including on timeout).
fn spawn(bin: &Path, args: &[&str], cwd: &Path) -> Option<(proc::Reaper, Child)> {
    let marker = proc::new_marker();
    let mut command = Command::new(bin);
    command.args(args).current_dir(cwd);
    proc::prepare(&mut command, &marker);
    command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    let child = command.spawn().ok()?;
    let reaper = proc::Reaper::new(child.id()? as i32, &marker);
    Some((reaper, child))
}

/// The part inside the parentheses of `--effort <level> ... (low, medium, high)`.
fn help_efforts(help: &str) -> Vec<String> {
    let inside = || {
        let rest = &help[help.find("--effort <")?..];
        let rest = &rest[rest.find('(')? + 1..];
        Some(&rest[..rest.find(')')?])
    };
    let words: Vec<String> = inside().unwrap_or_default().split(',').map(|w| w.trim().to_string()).collect();
    let plain = |w: &String| !w.is_empty() && w.len() <= 20 && w.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if words.iter().all(plain) { words } else { Vec::new() }
}

/// Aliases are fixed; whether the CLI runs and its effort levels are checked with `--help`.
async fn claude(s: &Sources) -> Option<Vec<Model>> {
    let (_reaper, mut child) = spawn(&s.claude_bin, &["--help"], &s.cwd)?;
    drop(child.stdin.take());
    let mut help = Vec::new();
    child.stdout.take()?.take(MAX_OUTPUT).read_to_end(&mut help).await.ok()?;
    if !child.wait().await.ok()?.success() {
        return None;
    }
    let efforts = help_efforts(&String::from_utf8_lossy(&help));
    let model = |(id, label): (&str, &str)| Model { id: id.into(), label: label.into(), efforts: efforts.clone() };
    Some(CLAUDE.into_iter().map(model).collect())
}

/// Reads only the fields it needs and discards the rest.
#[derive(Deserialize)]
struct CodexCache {
    models: Vec<CodexModel>,
}

#[derive(Deserialize)]
struct CodexModel {
    slug: String,
    display_name: Option<String>,
    visibility: Option<String>,
    priority: Option<i64>,
    #[serde(default)]
    supported_reasoning_levels: Vec<CodexLevel>,
}

#[derive(Deserialize)]
struct CodexLevel {
    effort: String,
}

async fn codex(path: &Path) -> Option<Vec<Model>> {
    // If it is not a regular file, even opening it can block, so it is checked first.
    if !tokio::fs::metadata(path).await.ok()?.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    tokio::fs::File::open(path).await.ok()?.take(MAX_OUTPUT).read_to_end(&mut bytes).await.ok()?;
    let mut cache: CodexCache = serde_json::from_slice(&bytes).ok()?;
    cache.models.retain(|m| m.visibility.as_deref() == Some("list"));
    cache.models.sort_by_key(|m| m.priority.unwrap_or(i64::MAX));
    let model = |m: CodexModel| Model {
        label: m.display_name.unwrap_or_else(|| m.slug.clone()),
        id: m.slug,
        efforts: m.supported_reasoning_levels.into_iter().map(|l| l.effort).collect(),
    };
    Some(cache.models.into_iter().map(model).collect())
}

/// The ACP `initialize` reply includes the models and each model's effort levels. No conversation is created.
async fn grok(s: &Sources) -> Option<Vec<Model>> {
    let (_reaper, mut child) = spawn(&s.grok_bin, &["agent", "--no-leader", "stdio"], &s.cwd)?;
    let request = json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"protocolVersion": 1, "clientCapabilities": {}}});
    let mut input = child.stdin.take()?;
    input.write_all(format!("{request}\n").as_bytes()).await.ok()?;
    let mut lines = BufReader::new(child.stdout.take()?.take(MAX_OUTPUT)).split(b'\n');
    while let Some(line) = lines.next_segment().await.ok()? {
        let Ok(reply) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        if reply["id"] != 1 || reply.get("method").is_some() {
            continue;
        }
        return grok_models(&reply["result"]["_meta"]["modelState"]);
    }
    None
}

fn grok_models(state: &Value) -> Option<Vec<Model>> {
    let model = |m: &Value| {
        let id = m["modelId"].as_str()?.to_string();
        let efforts = m["_meta"]["reasoningEfforts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|e| e["id"].as_str().map(str::to_string))
            .collect();
        Some(Model { label: m["name"].as_str().map_or_else(|| id.clone(), str::to_string), id, efforts })
    };
    Some(state["availableModels"].as_array()?.iter().filter_map(model).collect())
}

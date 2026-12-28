//! 고를 수 있는 모델과 강도의 목록. 각 CLI에 물어 잠시 기억한다. 대화 관리자를 거치지 않는다.
//! 알아내지 못한 엔진은 빈 목록이다.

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
/// 빠진 엔진이 있으면 곧 다시 묻는다.
const KEEP_PARTIAL: Duration = Duration::from_secs(30);
/// 파일과 CLI 출력에서 읽는 바이트 한도.
const MAX_OUTPUT: u64 = 8 * 1024 * 1024;
const MAX_MODELS: usize = 200;

/// 순서는 엔진이 앞세우는 차례다.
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
    /// 사용량 조회가 쓰는 Codex 실행 파일. 모델 목록은 `codex_cache`를 읽으므로 CLI를 켜지 않는다.
    pub codex_bin: PathBuf,
    /// Codex가 받아 둔 모델 목록.
    pub codex_cache: PathBuf,
    /// CLI를 돌리는 폴더.
    pub cwd: PathBuf,
    /// CLI 하나를 기다리는 시간.
    pub timeout: Duration,
    /// 사용량 조회(`/v1/usage`)에서 CLI 하나를 기다리는 시간.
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

    /// 동시에 불러도 CLI는 한 번만 돌린다.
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

/// 프로세스를 켠다. 돌려준 `Reaper`를 버리면 딸린 것까지 죽는다(시간 초과 포함).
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

/// `--effort <level> ... (low, medium, high)`의 괄호 안.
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

/// 별칭은 정해져 있고, CLI가 도는지와 강도는 `--help`로 본다.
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

/// 적은 필드만 읽고 나머지는 버린다.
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
    // 일반 파일이 아니면 여는 것부터 멈출 수 있다.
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

/// ACP `initialize`의 답에 모델과 모델마다의 강도가 있다. 대화는 만들지 않는다.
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

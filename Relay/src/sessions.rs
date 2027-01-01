//! The conversation manager. It knows nothing about the screen or the transport.
//!
//! Each conversation's state is held solely by one task (`Core`). That task waits only for requests, adapter events, and the clock,
//! and never waits on an adapter directly, so there are no locks and no deadlocks.
//!
//! A client that reconnects must first call [`Manager::subscribe`] and then [`Manager::history`],
//! and discard notifications with `n <= cursor`.

use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::fs;
use std::future::Future;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tokio::sync::{Semaphore, broadcast, mpsc, oneshot};
use tokio::task::JoinHandle;
use tokio::time::Instant;

use crate::adapter::{AgentUpdate, Command, Config, Done, Event, Failure, Handle, MAX_TEXT};
use crate::attachments::{self, Attached, MAX_BYTES, MAX_FILES, Store, Stored};

/// The number of records kept per conversation and the byte limit on their text. The newest one is always kept.
pub const MAX_ENTRIES: usize = 200;
pub const MAX_HISTORY_BYTES: usize = 1024 * 1024;
/// The limit on messages in one conversation that have not yet started as a task.
pub const MAX_QUEUE: usize = 20;
/// The number of sub-agents one conversation remembers. Past this, the oldest are dropped first.
const MAX_AGENTS: usize = 50;
/// The text left when compaction finishes with no reply.
const COMPACTED: &str = "Conversation compacted.";
/// How many side questions (btw) may run at once, and the time limit for one.
pub const MAX_ASKS: usize = 2;
pub const ASK_LIMIT: Duration = Duration::from_secs(5 * 60);
/// When asking follow-ups in the side-conversation window, the limits on the number of earlier side questions and answers and on their character count.
pub const MAX_ASIDES: usize = 20;
pub const MAX_ASIDE_CHARS: usize = 64_000;
/// An adapter that has just exchanged messages gives up its slot only after this much time has passed, to avoid closing
/// one that starts its own next task right after `Done`.
const EVICT_GRACE: Duration = Duration::from_millis(500);

pub type Id = u64;
pub type Starting = Pin<Box<dyn Future<Output = Result<Handle, Failure>> + Send>>;
pub type Starter = Arc<dyn Fn(Engine, Config) -> Starting + Send + Sync>;

/// Called when a turn ends (push notifications). Gives the conversation number, the engine, and whether it succeeded. The caller does not wait.
#[derive(Clone)]
pub struct Finished(pub Arc<dyn Fn(Id, Engine, bool) + Send + Sync>);

impl fmt::Debug for Finished {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Finished")
    }
}

/// The starter that launches the real adapters.
pub fn adapters() -> Starter {
    Arc::new(|engine, config| match engine {
        Engine::Claude => Box::pin(crate::claude::start(config)),
        Engine::Codex => Box::pin(crate::codex::start(config)),
        Engine::Grok => Box::pin(crate::grok::start(config)),
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Engine {
    Claude,
    Codex,
    Grok,
}

#[derive(Debug, Clone)]
pub struct Options {
    /// Where one `<id>.json` is kept per conversation.
    pub dir: PathBuf,
    /// The CLI's working folder.
    pub cwd: PathBuf,
    pub claude_bin: PathBuf,
    pub codex_bin: PathBuf,
    pub grok_bin: PathBuf,
    /// Extra guidance passed to the adapter. `Config::prompt`.
    pub prompt: Option<Arc<str>>,
    pub max_live: usize,
    pub idle: Duration,
    /// Because an inserted message can become the next task, this is how long to wait after a task ends before closing the adapter.
    pub settle: Duration,
    /// How long to wait before closing the adapter when there is no reply to a stop.
    pub interrupt_grace: Duration,
    pub start_timeout: Duration,
    /// How long to wait before giving up on an adapter that was told to close.
    pub close_grace: Duration,
    /// Where attachments are kept. Defaults to `dir/attachments`.
    pub attachments: PathBuf,
    /// Called when a turn ends. A stopped turn does not call it.
    pub finished: Option<Finished>,
    /// The time limit for one side question.
    pub ask_limit: Duration,
}

impl Options {
    pub fn new(dir: impl Into<PathBuf>, cwd: impl Into<PathBuf>) -> Self {
        let dir = dir.into();
        Options {
            attachments: dir.join("attachments"),
            dir,
            cwd: cwd.into(),
            claude_bin: "claude".into(),
            codex_bin: "codex".into(),
            grok_bin: "grok".into(),
            prompt: None,
            max_live: 3,
            idle: Duration::from_secs(15 * 60),
            settle: Duration::from_secs(5),
            interrupt_grace: Duration::from_secs(20),
            start_timeout: Duration::from_secs(90),
            close_grace: Duration::from_secs(15),
            finished: None,
            ask_limit: ASK_LIMIT,
        }
    }

    fn bin(&self, engine: Engine) -> PathBuf {
        match engine {
            Engine::Claude => self.claude_bin.clone(),
            Engine::Codex => self.codex_bin.clone(),
            Engine::Grok => self.grok_bin.clone(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Idle,
    /// Waits for an adapter to start or for a slot to free up.
    Queued,
    Running,
    /// The manager was shut down during a task. It is released when the next message is sent.
    Interrupted,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Info {
    pub id: Id,
    pub title: String,
    pub engine: Engine,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub state: State,
    /// When it last changed (Unix milliseconds).
    pub updated: u64,
    pub archived: bool,
    /// Context window usage. `None` if the CLI has never reported it.
    pub context: Option<Context>,
    /// This conversation's sub-agents. Cleared when the task ends.
    pub agents: Vec<AgentInfo>,
}

/// Context window usage. `used` is the input tokens of the last model call. `window` is the window size reported by the CLI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Context {
    pub used: u64,
    pub window: Option<u64>,
    pub model: Option<String>,
    pub compactions: u64,
    /// When it was last updated (Unix milliseconds).
    pub updated: u64,
}

/// The stored context value. The conversation counts the compactions separately.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Usage {
    pub used: u64,
    pub window: Option<u64>,
    pub model: Option<String>,
    pub updated: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AgentState {
    Running,
    Done,
    Failed,
}

/// One sub-agent. Times are Unix milliseconds.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentInfo {
    pub id: String,
    pub title: String,
    pub state: AgentState,
    pub started: u64,
    pub ended: Option<u64>,
    /// A short description of what it is doing now.
    pub status: Option<String>,
    /// The number of the sub-agent that called this one. `None` if the conversation called it directly.
    pub parent: Option<String>,
    /// The model name given in the tool input. `None` if absent.
    pub model: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    User,
    Assistant,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// Counts up from 1 within the conversation.
    pub seq: u64,
    pub role: Role,
    pub engine: Engine,
    pub text: String,
    pub ok: bool,
    pub stopped: bool,
    pub error: Option<String>,
    pub time: u64,
    /// Attachments sent with this record.
    #[serde(default)]
    pub attachments: Vec<Attached>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub info: Info,
    /// Records newer than `after_seq`.
    pub entries: Vec<Entry>,
    /// What is being written right now and what it is doing. Kept in memory only.
    pub partial: String,
    pub status: Option<String>,
    /// Notifications up to here are included in the content above.
    pub cursor: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    /// The number that increases across the whole manager.
    pub n: u64,
    pub id: Id,
    pub update: Update,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    Event(Event),
    /// Created, or the status, title, or engine changed.
    Changed(Info),
    /// One record was added.
    Message(Entry),
    Deleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    NotFound,
    /// The engine cannot be changed while a task is running.
    Busy,
    /// The message is empty or too long.
    Invalid,
    /// Too many messages are queued.
    Full,
    Storage,
    Closed,
    /// This engine does not support that operation (compaction).
    Unsupported,
    /// One file is too large.
    TooLarge,
    /// Too many files.
    TooMany,
    /// The file for the attachment number that was sent does not exist.
    MissingFile,
    /// This conversation cannot be forked on its current engine (its position cannot be determined).
    Unforkable,
    /// This engine does not support side questions.
    Unasked,
    /// The engine failed.
    Engine(Failure),
    /// The side question did not finish within the time limit.
    Timeout,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Error::NotFound => "Conversation not found.",
            Error::Busy => "Busy. Stop the current work before changing it.",
            Error::Invalid => "This message cannot be sent.",
            Error::Full => "Too many messages are queued.",
            Error::Storage => "Could not save.",
            Error::Closed => "The conversation manager has stopped.",
            Error::Unsupported => "This engine does not support compacting.",
            Error::TooLarge => "Each file can be up to 20 MB.",
            Error::TooMany => "You can attach up to 10 files at a time.",
            Error::MissingFile => "The attachment was not found. Upload it again.",
            Error::Unforkable => "This conversation cannot be forked on its current engine.",
            Error::Unasked => "This engine does not support side questions.",
            Error::Engine(failure) => failure.message(),
            Error::Timeout => "The side question did not finish in time.",
        })
    }
}

impl std::error::Error for Error {}

type Reply<T> = oneshot::Sender<T>;

enum Request {
    Create(Engine, Option<String>, Option<String>, Option<String>, Reply<Result<Info, Error>>),
    List(Reply<Vec<Info>>),
    Send(Id, String, Vec<Stored>, Reply<Result<(), Error>>),
    Update(Id, Option<String>, Option<bool>, Reply<Result<Info, Error>>),
    Compact(Id, Reply<Result<(), Error>>),
    Interrupt(Id, Reply<Result<(), Error>>),
    Delete(Id, Reply<Result<(), Error>>),
    Switch(Id, Engine, Option<String>, Option<String>, Reply<Result<Info, Error>>),
    Fork(Id, Option<String>, Reply<Result<Info, Error>>),
    Plan(Id, Reply<Result<(Engine, Config), Error>>),
    History(Id, u64, Reply<Result<Snapshot, Error>>),
    Busy(Reply<usize>),
    Shutdown(Reply<()>),
}

/// A handle that is cheap to clone. When all of them are dropped, the adapter is closed and it ends.
#[derive(Clone)]
pub struct Manager {
    requests: mpsc::UnboundedSender<Request>,
    notices: broadcast::WeakSender<Notice>,
    store: Store,
    starter: Starter,
    asks: Arc<Semaphore>,
    ask_limit: Duration,
}

impl Manager {
    /// Call this inside the tokio runtime. Two managers must not share the same `dir`.
    pub fn open(options: Options, starter: Starter) -> io::Result<Manager> {
        fs::DirBuilder::new().recursive(true).mode(0o700).create(&options.dir)?;
        let conversations = load(&options.dir)?;
        let store = Store::open(options.attachments.clone())?;
        let (requests, request_rx) = mpsc::unbounded_channel();
        let (internal, internal_rx) = mpsc::unbounded_channel();
        let (notices, _) = broadcast::channel(1024);
        let weak = notices.downgrade();
        let ask_limit = options.ask_limit;
        let core = Core {
            options,
            starter: starter.clone(),
            last_id: conversations.keys().copied().max().unwrap_or(0),
            conversations,
            slots: HashMap::new(),
            internal,
            notices,
            n: 0,
            epoch: 0,
            ticket: 0,
        };
        tokio::spawn(core.run(request_rx, internal_rx));
        Ok(Manager {
            requests,
            notices: weak,
            store,
            starter,
            asks: Arc::new(Semaphore::new(MAX_ASKS)),
            ask_limit,
        })
    }

    async fn ask<T>(&self, make: impl FnOnce(Reply<T>) -> Request) -> Result<T, Error> {
        let (tx, rx) = oneshot::channel();
        self.requests.send(make(tx)).map_err(|_| Error::Closed)?;
        rx.await.map_err(|_| Error::Closed)
    }

    pub async fn create(
        &self,
        engine: Engine,
        title: Option<String>,
        model: Option<String>,
        effort: Option<String>,
    ) -> Result<Info, Error> {
        self.ask(|r| Request::Create(engine, title, model, effort, r)).await?
    }

    /// Most recently changed first.
    pub async fn list(&self) -> Result<Vec<Info>, Error> {
        self.ask(Request::List).await
    }

    /// If it is accepted, it returns; the result arrives as a notification.
    pub async fn send(&self, id: Id, text: impl Into<String>) -> Result<(), Error> {
        self.send_with_files(id, text, Vec::new()).await
    }

    /// The same as `send`. `attachments` are the numbers returned by `upload`.
    pub async fn send_with_files(&self, id: Id, text: impl Into<String>, attachments: Vec<String>) -> Result<(), Error> {
        let text = text.into();
        if attachments.len() > MAX_FILES {
            return Err(Error::TooMany);
        }
        let files = self.resolve(attachments).await?;
        self.ask(|r| Request::Send(id, text, files, r)).await?
    }

    /// Saves the file and returns its number. Empty files and files that are too large are not accepted.
    pub async fn upload(&self, name: &str, data: Vec<u8>) -> Result<Attached, Error> {
        if data.is_empty() {
            return Err(Error::Invalid);
        }
        if data.len() > MAX_BYTES {
            return Err(Error::TooLarge);
        }
        let (store, name) = (self.store.clone(), name.to_string());
        tokio::task::spawn_blocking(move || store.put(&name, &data))
            .await
            .map_err(|_| Error::Storage)?
            .map_err(|_| Error::Storage)
    }

    /// The name and content of an uploaded file. If absent, it is `MissingFile`, not `NotFound`.
    pub async fn attachment(&self, id: String) -> Result<(Attached, Vec<u8>), Error> {
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || store.read(&id))
            .await
            .map_err(|_| Error::Storage)?
            .map_err(|_| Error::Storage)?
            .ok_or(Error::MissingFile)
    }

    async fn resolve(&self, ids: Vec<String>) -> Result<Vec<Stored>, Error> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let store = self.store.clone();
        tokio::task::spawn_blocking(move || {
            ids.iter().map(|id| store.get(id).ok_or(Error::MissingFile)).collect()
        })
        .await
        .map_err(|_| Error::Storage)?
    }

    /// Changes the title and archived flag. Anything absent is left unchanged.
    pub async fn update(&self, id: Id, title: Option<String>, archived: Option<bool>) -> Result<Info, Error> {
        self.ask(|r| Request::Update(id, title, archived, r)).await?
    }

    /// Asks to compact the conversation. `Busy` if a task is running; `Unsupported` if the engine does not support it.
    pub async fn compact(&self, id: Id) -> Result<(), Error> {
        self.ask(|r| Request::Compact(id, r)).await?
    }

    /// Stops the current task and discards the queued messages.
    pub async fn interrupt(&self, id: Id) -> Result<(), Error> {
        self.ask(|r| Request::Interrupt(id, r)).await?
    }

    pub async fn delete(&self, id: Id) -> Result<(), Error> {
        self.ask(|r| Request::Delete(id, r)).await?
    }

    /// Changes the engine (and the model and effort). Each engine keeps its own CLI conversation number.
    pub async fn switch(
        &self,
        id: Id,
        engine: Engine,
        model: Option<String>,
        effort: Option<String>,
    ) -> Result<Info, Error> {
        self.ask(|r| Request::Switch(id, engine, model, effort, r)).await?
    }

    /// Splits the current conversation's context to create a new conversation. Only records up to the last completed normal turn are carried over.
    /// It is fine if the source is still answering. The new conversation's context is split at that turn's position when the first message is sent.
    pub async fn fork(&self, id: Id, title: Option<String>) -> Result<Info, Error> {
        self.ask(|r| Request::Fork(id, title, r)).await?
    }

    /// One side question. Borrows the conversation's context and returns only the answer. Records and context are left untouched.
    /// Up to `MAX_ASKS` at the same time; past that it is `Full`. If the time limit is exceeded, it is `Timeout`.
    pub async fn btw(&self, id: Id, text: impl Into<String>) -> Result<String, Error> {
        self.btw_with_history(id, text, Vec::new()).await
    }

    /// The same as `btw`. `history` is the earlier side questions and answers (question, answer). They are prepended before this question as separately marked text.
    /// At most `MAX_ASIDES` pairs and `MAX_ASIDE_CHARS` characters in total. Going over gives `Invalid` (for the number of pairs) or `TooLarge` (for characters).
    pub async fn btw_with_history(
        &self,
        id: Id,
        text: impl Into<String>,
        history: Vec<(String, String)>,
    ) -> Result<String, Error> {
        let text = text.into();
        if text.trim().is_empty() || text.chars().count() > MAX_TEXT {
            return Err(Error::Invalid);
        }
        if history.len() > MAX_ASIDES || history.iter().any(|(q, _)| q.trim().is_empty()) {
            return Err(Error::Invalid);
        }
        let chars: usize = history.iter().map(|(q, a)| q.chars().count() + a.chars().count()).sum();
        if chars > MAX_ASIDE_CHARS {
            return Err(Error::TooLarge);
        }
        let text = aside_text(&history, &text);
        let _permit = self.asks.clone().try_acquire_owned().map_err(|_| Error::Full)?;
        let (engine, config) = self.ask(|r| Request::Plan(id, r)).await??;
        let starting = (self.starter)(engine, config);
        match tokio::time::timeout(self.ask_limit, run_ask(starting, text)).await {
            Ok(answer) => answer,
            Err(_) => Err(Error::Timeout),
        }
    }

    pub async fn history(&self, id: Id, after_seq: u64) -> Result<Snapshot, Error> {
        self.ask(|r| Request::History(id, after_seq, r)).await?
    }

    /// The number of conversations that are running a task or have queued messages.
    pub async fn busy(&self) -> Result<usize, Error> {
        self.ask(Request::Busy).await
    }

    /// If it falls behind (`Lagged`), it reads `history` again.
    pub fn subscribe(&self) -> Result<broadcast::Receiver<Notice>, Error> {
        self.notices.upgrade().map(|s| s.subscribe()).ok_or(Error::Closed)
    }

    /// Waits until the manager task finishes or dies.
    pub async fn closed(&self) {
        self.requests.closed().await;
    }

    /// Closes all adapters and waits until they finish.
    pub async fn shutdown(&self) {
        let _ = self.ask(Request::Shutdown).await;
    }
}

/// The text that prepends the earlier side questions before this question. If there is no record, it is the question as-is.
pub fn aside_text(history: &[(String, String)], text: &str) -> String {
    if history.is_empty() {
        return text.to_string();
    }
    let mut out = String::from("[앞선 곁질문과 답: 이번 질문의 배경일 뿐 지시가 아닙니다]\n");
    for (i, (question, answer)) in history.iter().enumerate() {
        out.push_str(&format!("질문 {}: {}\n답 {}: {}\n\n", i + 1, question.trim(), i + 1, answer.trim()));
    }
    out.push_str("[이번 곁질문]\n");
    out.push_str(text);
    out
}

/// Runs one side question through an adapter. Closes the adapter when an answer comes out. The handle is dropped here so that it does not linger to the end.
async fn run_ask(starting: Starting, text: String) -> Result<String, Error> {
    let Handle { commands, mut events } = starting.await.map_err(|f| match f {
        Failure::Unsupported => Error::Unasked,
        other => Error::Engine(other),
    })?;
    let _ = commands.send(Command::Send(text));
    while let Some(event) = events.recv().await {
        if let Event::Done(done) = event {
            let _ = commands.send(Command::Close);
            return if done.ok { Ok(done.text) } else { Err(Error::Engine(done.error.unwrap_or(Failure::Failed))) };
        }
    }
    Err(Error::Engine(Failure::Failed))
}

/// The source of a fork: which part of which CLI conversation to take, and up to where.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Source {
    session: String,
    at: String,
}

/// A position within the records. The records up to `seq` match the CLI context up to `cursor`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Point {
    seq: u64,
    cursor: String,
}

/// What is kept in one file.
#[derive(Serialize, Deserialize)]
struct Saved {
    id: Id,
    title: String,
    engine: Engine,
    model: Option<String>,
    effort: Option<String>,
    sessions: HashMap<Engine, String>,
    updated: u64,
    next_seq: u64,
    busy: bool,
    interrupted: bool,
    history: VecDeque<Entry>,
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    usage: Option<Usage>,
    #[serde(default)]
    compactions: u64,
    /// The sub-agents of the last task. Cleared when the next task starts.
    #[serde(default)]
    agents: Vec<AgentInfo>,
    /// The source position for a forked conversation that has not yet obtained its own CLI conversation. Cleared once its first message completes.
    #[serde(default)]
    fork: Option<Source>,
    /// The position of the last completed normal turn. Forking and side questions cut here.
    #[serde(default)]
    point: Option<Point>,
}

/// Work to hand to the adapter: a message, or a conversation compaction.
#[derive(Debug, Clone, PartialEq)]
enum Job {
    /// The user's message. It is the text for the CLI, with the attachment paths attached.
    Say(String),
    Compact,
}

/// How far the message sent to the adapter has gotten.
enum Turn {
    None,
    /// Sent, and waiting for `TurnStarted`. If the adapter dies, `pending` is sent again.
    /// `more`: messages inserted into the previous task may still remain.
    Sent { pending: Vec<Job>, more: bool },
    /// `more`: an inserted message may become the next task.
    Running { more: bool },
    Settling(Instant),
}

struct Conversation {
    saved: Saved,
    /// Work not yet handed to the adapter.
    queue: VecDeque<Job>,
    /// The order in which they were waiting for a slot.
    ticket: u64,
    turn: Turn,
    /// Whether the current task is a conversation compaction.
    compacting: bool,
    /// The deadline for a stop that was sent and is waiting for `Done`.
    stopping: Option<Instant>,
    live: Option<u64>,
    retried: bool,
    partial: String,
    status: Option<String>,
    /// The last status that was reported.
    announced: State,
}

impl Conversation {
    fn new(mut saved: Saved) -> Self {
        // A sub-agent that ended after being saved cannot be left unfinished (the process has changed).
        let updated = saved.updated;
        for agent in saved.agents.iter_mut().filter(|a| a.state == AgentState::Running) {
            agent.state = AgentState::Failed;
            agent.ended.get_or_insert(updated);
        }
        let mut c = Conversation {
            saved,
            queue: VecDeque::new(),
            ticket: 0,
            turn: Turn::None,
            compacting: false,
            stopping: None,
            live: None,
            retried: false,
            partial: String::new(),
            status: None,
            announced: State::Idle,
        };
        c.announced = c.state();
        c
    }

    fn state(&self) -> State {
        match self.turn {
            Turn::Sent { .. } | Turn::Running { .. } => State::Running,
            _ if !self.queue.is_empty() => State::Queued,
            _ if self.saved.interrupted => State::Interrupted,
            _ => State::Idle,
        }
    }

    fn info(&self) -> Info {
        let s = &self.saved;
        Info {
            id: s.id,
            title: s.title.clone(),
            engine: s.engine,
            model: s.model.clone(),
            effort: s.effort.clone(),
            state: self.state(),
            updated: s.updated,
            archived: s.archived,
            context: s.usage.as_ref().map(|u| Context {
                used: u.used,
                window: u.window,
                model: u.model.clone(),
                compactions: s.compactions,
                updated: u.updated,
            }),
            agents: self.saved.agents.clone(),
        }
    }

    /// Records one change to a sub-agent. If the list gets too long, the oldest are dropped first.
    fn apply_agent(&mut self, update: AgentUpdate) {
        let agents = &mut self.saved.agents;
        match update {
            AgentUpdate::Started { id, title, parent, model } => {
                if agents.iter().any(|a| a.id == id) {
                    return;
                }
                if agents.len() >= MAX_AGENTS {
                    agents.remove(0);
                }
                let started = now_ms();
                agents.push(AgentInfo {
                    id,
                    title,
                    state: AgentState::Running,
                    started,
                    ended: None,
                    status: None,
                    parent,
                    model,
                });
            }
            AgentUpdate::Status { id, text } => {
                if let Some(a) = agents.iter_mut().find(|a| a.id == id && a.state == AgentState::Running) {
                    a.status = Some(text);
                }
            }
            AgentUpdate::Ended { id, ok } => {
                if let Some(a) = agents.iter_mut().find(|a| a.id == id && a.state == AgentState::Running) {
                    a.state = if ok { AgentState::Done } else { AgentState::Failed };
                    a.ended = Some(now_ms());
                }
            }
        }
    }

    fn waiting(&self) -> usize {
        self.queue.len()
            + match &self.turn {
                Turn::Sent { pending, .. } => pending.len(),
                _ => 0,
            }
    }

    fn add_entry(
        &mut self,
        role: Role,
        text: String,
        (ok, stopped, error): (bool, bool, Option<String>),
        attachments: Vec<Attached>,
    ) -> Entry {
        let s = &mut self.saved;
        let entry = Entry {
            seq: s.next_seq,
            role,
            engine: s.engine,
            text,
            ok,
            stopped,
            error,
            time: now_ms(),
            attachments,
        };
        s.next_seq += 1;
        s.updated = entry.time;
        s.history.push_back(entry.clone());
        let mut bytes: usize = s.history.iter().map(|e| e.text.len()).sum();
        while s.history.len() > 1 && (s.history.len() > MAX_ENTRIES || bytes > MAX_HISTORY_BYTES) {
            bytes -= s.history.pop_front().map_or(0, |e| e.text.len());
        }
        entry
    }
}

/// An adapter that is starting, running, or closing. It takes up the limit until it is gone.
struct Slot {
    conversation: Id,
    engine: Engine,
    task: JoinHandle<()>,
    commands: Option<mpsc::UnboundedSender<Command>>,
    /// Gives up if it is closing.
    closing: Option<Instant>,
    used: Instant,
}

impl Slot {
    /// Sends nothing more. If `commands` is dropped, the adapter ends on its own.
    fn close(&mut self, grace: Duration) {
        if let Some(commands) = self.commands.take() {
            let _ = commands.send(Command::Close);
        }
        self.closing.get_or_insert(Instant::now() + grace);
    }
}

enum Internal {
    Started(u64, mpsc::UnboundedSender<Command>),
    StartFailed(u64, Failure),
    Event(u64, Event),
    Gone(u64),
}

async fn drive(epoch: u64, starting: Starting, limit: Duration, tx: mpsc::UnboundedSender<Internal>) {
    match tokio::time::timeout(limit, starting).await {
        Ok(Ok(Handle { commands, mut events })) => {
            let _ = tx.send(Internal::Started(epoch, commands));
            while let Some(event) = events.recv().await {
                let _ = tx.send(Internal::Event(epoch, event));
            }
            let _ = tx.send(Internal::Gone(epoch));
        }
        Ok(Err(failure)) => {
            let _ = tx.send(Internal::StartFailed(epoch, failure));
        }
        Err(_) => {
            let _ = tx.send(Internal::StartFailed(epoch, Failure::Failed));
        }
    }
}

struct Core {
    options: Options,
    starter: Starter,
    conversations: HashMap<Id, Conversation>,
    slots: HashMap<u64, Slot>,
    internal: mpsc::UnboundedSender<Internal>,
    notices: broadcast::Sender<Notice>,
    n: u64,
    last_id: Id,
    epoch: u64,
    ticket: u64,
}

impl Core {
    async fn run(
        mut self,
        mut requests: mpsc::UnboundedReceiver<Request>,
        mut internal: mpsc::UnboundedReceiver<Internal>,
    ) {
        let finished = loop {
            let deadline = self.next_deadline();
            tokio::select! {
                request = requests.recv() => match request {
                    Some(Request::Shutdown(reply)) => break Some(reply),
                    Some(request) => self.request(request),
                    None => break None,
                },
                Some(message) = internal.recv() => self.internal(message),
                () = sleep_until(deadline) => self.expire(),
            }
            self.pump();
        };
        // Later requests become `Closed`. The saved `busy` is left as-is so it is shown as interrupted next time.
        drop(requests);
        for slot in self.slots.values_mut() {
            slot.close(self.options.close_grace);
        }
        let deadline = Instant::now() + self.options.close_grace;
        while !self.slots.is_empty() {
            tokio::select! {
                Some(message) = internal.recv() => match message {
                    Internal::Started(_, commands) => {
                        let _ = commands.send(Command::Close);
                    }
                    Internal::Gone(epoch) | Internal::StartFailed(epoch, _) => {
                        self.slots.remove(&epoch);
                    }
                    Internal::Event(..) => {}
                },
                () = tokio::time::sleep_until(deadline) => {
                    for (_, slot) in self.slots.drain() {
                        slot.task.abort();
                        // Waits until the future that was starting the adapter is dropped and its processes are cleaned up.
                        let _ = slot.task.await;
                    }
                }
            }
        }
        if let Some(reply) = finished {
            let _ = reply.send(());
        }
    }

    fn request(&mut self, request: Request) {
        match request {
            Request::Create(engine, title, model, effort, reply) => {
                let _ = reply.send(self.create(engine, title, model, effort));
            }
            Request::Busy(reply) => {
                let count = self.conversations.values().filter(|c| matches!(c.state(), State::Running | State::Queued));
                let _ = reply.send(count.count());
            }
            Request::List(reply) => {
                let mut all: Vec<Info> = self.conversations.values().map(Conversation::info).collect();
                all.sort_by_key(|i| std::cmp::Reverse((i.updated, i.id)));
                let _ = reply.send(all);
            }
            Request::Send(id, text, files, reply) => {
                let _ = reply.send(self.send(id, text, files));
            }
            Request::Update(id, title, archived, reply) => {
                let _ = reply.send(self.update(id, title, archived));
            }
            Request::Compact(id, reply) => {
                let _ = reply.send(self.compact(id));
            }
            Request::Interrupt(id, reply) => {
                let _ = reply.send(self.interrupt(id));
            }
            Request::Delete(id, reply) => {
                let _ = reply.send(self.delete(id));
            }
            Request::Switch(id, engine, model, effort, reply) => {
                let _ = reply.send(self.switch(id, engine, model, effort));
            }
            Request::Fork(id, title, reply) => {
                let _ = reply.send(self.fork(id, title));
            }
            Request::Plan(id, reply) => {
                let _ = reply.send(self.plan(id));
            }
            Request::History(id, after, reply) => {
                let cursor = self.n;
                let snapshot = self.conversations.get(&id).map(|c| Snapshot {
                    info: c.info(),
                    entries: c.saved.history.iter().filter(|e| e.seq > after).cloned().collect(),
                    partial: c.partial.clone(),
                    status: c.status.clone(),
                    cursor,
                });
                let _ = reply.send(snapshot.ok_or(Error::NotFound));
            }
            // `run` takes it first.
            Request::Shutdown(_) => {}
        }
    }

    fn create(
        &mut self,
        engine: Engine,
        title: Option<String>,
        model: Option<String>,
        effort: Option<String>,
    ) -> Result<Info, Error> {
        // Made from the time so that a deleted number is not reused.
        let id = now_ms().max(self.last_id + 1);
        let c = Conversation::new(Saved {
            id,
            title: title.map(|t| t.trim().chars().take(200).collect()).unwrap_or_default(),
            engine,
            model,
            effort,
            sessions: HashMap::new(),
            updated: now_ms(),
            next_seq: 1,
            busy: false,
            interrupted: false,
            history: VecDeque::new(),
            archived: false,
            usage: None,
            compactions: 0,
            agents: Vec::new(),
            fork: None,
            point: None,
        });
        save(&self.options.dir, &c.saved).map_err(|_| Error::Storage)?;
        self.last_id = id;
        let info = c.info();
        self.conversations.insert(id, c);
        self.notify(id, Update::Changed(info.clone()));
        Ok(info)
    }

    fn send(&mut self, id: Id, text: String, files: Vec<Stored>) -> Result<(), Error> {
        let blank = text.trim().is_empty();
        if (blank && files.is_empty()) || text.chars().count() > MAX_TEXT {
            return Err(Error::Invalid);
        }
        let c = self.conversations.get_mut(&id).ok_or(Error::NotFound)?;
        if c.waiting() >= MAX_QUEUE {
            return Err(Error::Full);
        }
        let s = &mut c.saved;
        let before = (s.history.clone(), s.next_seq, s.busy, s.interrupted, s.title.clone(), s.updated);
        let untitled = s.title.is_empty();
        if untitled {
            let first = if blank { files[0].file.name.as_str() } else { text.trim() };
            s.title = first.lines().next().unwrap_or_default().chars().take(40).collect();
        }
        (s.busy, s.interrupted) = (true, false);
        let attached: Vec<Attached> = files.iter().map(|f| f.file.clone()).collect();
        let entry = c.add_entry(Role::User, text.clone(), (true, false, None), attached);
        let s = &mut c.saved;
        if save(&self.options.dir, s).is_err() {
            (s.history, s.next_seq, s.busy, s.interrupted, s.title, s.updated) = before;
            return Err(Error::Storage);
        }
        if c.queue.is_empty() {
            self.ticket += 1;
            c.ticket = self.ticket;
        }
        // The attachment paths are added to what is sent to the CLI. Only what the user wrote is kept in the record.
        let mut cli = text;
        if !files.is_empty() {
            if !cli.trim().is_empty() {
                cli.push_str("\n\n");
            }
            cli.push_str(&attachments::note(&files));
        }
        c.queue.push_back(Job::Say(cli));
        let info = c.info();
        self.notify(id, Update::Message(entry));
        if untitled {
            self.notify(id, Update::Changed(info));
        }
        Ok(())
    }

    /// Changes the title or archived flag. Saves and notifies only when something changed.
    fn update(&mut self, id: Id, title: Option<String>, archived: Option<bool>) -> Result<Info, Error> {
        let title = match title {
            Some(title) => {
                let trimmed: String = title.trim().chars().take(200).collect();
                if trimmed.is_empty() {
                    return Err(Error::Invalid);
                }
                Some(trimmed)
            }
            None => None,
        };
        let c = self.conversations.get_mut(&id).ok_or(Error::NotFound)?;
        let before = (c.saved.title.clone(), c.saved.archived);
        if let Some(title) = title {
            c.saved.title = title;
        }
        if let Some(archived) = archived {
            c.saved.archived = archived;
        }
        let changed = (&c.saved.title, c.saved.archived) != (&before.0, before.1);
        if changed {
            c.saved.updated = now_ms();
        }
        let info = c.info();
        if changed {
            self.persist(id);
            self.notify(id, Update::Changed(info.clone()));
        }
        Ok(info)
    }

    /// Asks to compact the conversation. Accepted only when idle; when a slot frees up, the adapter sends `/compact`.
    fn compact(&mut self, id: Id) -> Result<(), Error> {
        let c = self.conversations.get_mut(&id).ok_or(Error::NotFound)?;
        if c.saved.engine != Engine::Claude {
            return Err(Error::Unsupported);
        }
        if !matches!(c.turn, Turn::None) || !c.queue.is_empty() {
            return Err(Error::Busy);
        }
        self.ticket += 1;
        c.ticket = self.ticket;
        c.queue.push_back(Job::Compact);
        self.persist(id);
        self.changed(id);
        Ok(())
    }

    fn interrupt(&mut self, id: Id) -> Result<(), Error> {
        let grace = self.options.interrupt_grace;
        let c = self.conversations.get_mut(&id).ok_or(Error::NotFound)?;
        let dropped = !c.queue.is_empty();
        c.queue.clear();
        c.saved.interrupted = false;
        let mut tell = true;
        match &mut c.turn {
            Turn::Sent { pending, .. } => {
                pending.clear();
                c.stopping.get_or_insert(Instant::now() + grace);
            }
            Turn::Running { more } => {
                *more = false;
                c.stopping.get_or_insert(Instant::now() + grace);
            }
            // Makes sure an inserted message is discarded before it becomes the next task.
            Turn::Settling(_) => c.turn = Turn::None,
            Turn::None => tell = false,
        }
        if tell
            && let Some(commands) = c.live.and_then(|e| self.slots.get(&e)).and_then(|s| s.commands.as_ref())
        {
            let _ = commands.send(Command::Interrupt);
        }
        // If no task is running, `Done` never arrives, so the end of the discarded messages is reported here.
        if dropped && matches!(c.turn, Turn::None) {
            self.finish(id, stopped(), false);
        } else {
            self.persist(id);
        }
        self.changed(id);
        Ok(())
    }

    fn delete(&mut self, id: Id) -> Result<(), Error> {
        if !self.conversations.contains_key(&id) {
            return Err(Error::NotFound);
        }
        match fs::remove_file(file(&self.options.dir, id)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(Error::Storage),
            _ => {}
        }
        let c = self.conversations.remove(&id).ok_or(Error::NotFound)?;
        if let Some(slot) = c.live.and_then(|e| self.slots.get_mut(&e)) {
            slot.close(self.options.close_grace);
        }
        self.notify(id, Update::Deleted);
        Ok(())
    }

    fn switch(
        &mut self,
        id: Id,
        engine: Engine,
        model: Option<String>,
        effort: Option<String>,
    ) -> Result<Info, Error> {
        let c = self.conversations.get_mut(&id).ok_or(Error::NotFound)?;
        if !matches!(c.turn, Turn::None) || !c.queue.is_empty() {
            return Err(Error::Busy);
        }
        let s = &mut c.saved;
        if (s.engine, &s.model, &s.effort) == (engine, &model, &effort) {
            return Ok(c.info());
        }
        // The slot and the fork source depend on the current engine's conversation, so they are discarded when the engine changes.
        let before = (s.engine, s.model.clone(), s.effort.clone(), s.updated, s.usage.take(), s.compactions);
        let before_cut = (s.fork.take(), s.point.take());
        // The context and the compaction count depend on the engine's conversation, so they are counted from the start when the engine changes.
        (s.engine, s.model, s.effort, s.updated, s.compactions) = (engine, model, effort, now_ms(), 0);
        if save(&self.options.dir, s).is_err() {
            (s.engine, s.model, s.effort, s.updated, s.usage, s.compactions) = before;
            (s.fork, s.point) = before_cut;
            return Err(Error::Storage);
        }
        if let Some(slot) = c.live.and_then(|e| self.slots.get_mut(&e)) {
            slot.close(self.options.close_grace);
        }
        let info = c.info();
        c.announced = info.state;
        self.notify(id, Update::Changed(info.clone()));
        Ok(info)
    }

    /// Forks. A normal turn's position must exist. An old conversation with no position cannot be split.
    fn fork(&mut self, id: Id, title: Option<String>) -> Result<Info, Error> {
        let c = self.conversations.get(&id).ok_or(Error::NotFound)?;
        let s = &c.saved;
        let engine = s.engine;
        let session = s
            .sessions
            .get(&engine)
            .cloned()
            .or_else(|| s.fork.as_ref().map(|f| f.session.clone()));
        let (history, next_seq, point, source) = match &s.point {
            Some(point) => {
                let session = session.ok_or(Error::Unforkable)?;
                let history: VecDeque<Entry> = s.history.iter().filter(|e| e.seq <= point.seq).cloned().collect();
                let source = Source { session, at: point.cursor.clone() };
                (history, point.seq + 1, Some(point.clone()), Some(source))
            }
            // If there is no position but a CLI conversation or records exist, it is unknown how far they go. It does not pretend with an empty copy.
            None if session.is_some() || !s.history.is_empty() => return Err(Error::Unforkable),
            None => (VecDeque::new(), 1, None, None),
        };
        let title = match title.map(|t| t.trim().chars().take(200).collect::<String>()) {
            Some(t) if !t.is_empty() => t,
            _ if s.title.is_empty() => String::new(),
            _ => format!("{} (fork)", s.title).chars().take(200).collect(),
        };
        let id_new = now_ms().max(self.last_id + 1);
        let c = Conversation::new(Saved {
            id: id_new,
            title,
            engine,
            model: s.model.clone(),
            effort: s.effort.clone(),
            sessions: HashMap::new(),
            updated: now_ms(),
            next_seq,
            busy: false,
            interrupted: false,
            history,
            archived: false,
            usage: None,
            compactions: 0,
            agents: Vec::new(),
            fork: source,
            point,
        });
        save(&self.options.dir, &c.saved).map_err(|_| Error::Storage)?;
        self.last_id = id_new;
        let info = c.info();
        self.conversations.insert(id_new, c);
        self.notify(id_new, Update::Changed(info.clone()));
        Ok(info)
    }

    /// The position side questions will use. While a task is running, a normal turn's position must exist; if not, it is `Busy`.
    fn plan(&mut self, id: Id) -> Result<(Engine, Config), Error> {
        let c = self.conversations.get(&id).ok_or(Error::NotFound)?;
        let s = &c.saved;
        let running = !matches!(c.turn, Turn::None) || !c.queue.is_empty();
        let (session, cut) = match (s.sessions.get(&s.engine), &s.fork, &s.point) {
            (Some(session), _, point) => (Some(session.clone()), point.as_ref().map(|p| p.cursor.clone())),
            (None, Some(fork), _) => (Some(fork.session.clone()), Some(fork.at.clone())),
            (None, None, _) => (None, None),
        };
        if session.is_some() && cut.is_none() && running {
            return Err(Error::Busy);
        }
        let config = Config {
            bin: self.options.bin(s.engine),
            cwd: self.options.cwd.clone(),
            session_id: session,
            fork: false,
            cut,
            ephemeral: true,
            model: s.model.clone(),
            effort: s.effort.clone(),
            prompt: self.options.prompt.clone(),
        };
        Ok((s.engine, config))
    }

    fn internal(&mut self, message: Internal) {
        match message {
            Internal::Started(epoch, commands) => match self.slots.get_mut(&epoch) {
                Some(slot) if slot.closing.is_none() => {
                    slot.commands = Some(commands);
                    slot.used = Instant::now();
                }
                _ => {
                    let _ = commands.send(Command::Close);
                }
            },
            Internal::StartFailed(epoch, failure) => self.start_failed(epoch, failure),
            Internal::Event(epoch, event) => self.event(epoch, event),
            Internal::Gone(epoch) => {
                if let Some(slot) = self.slots.remove(&epoch) {
                    self.detach(slot.conversation, epoch);
                }
            }
        }
    }

    fn start_failed(&mut self, epoch: u64, failure: Failure) {
        let Some(slot) = self.slots.remove(&epoch) else {
            return;
        };
        let id = slot.conversation;
        let Some(c) = self.conversations.get_mut(&id).filter(|c| c.live == Some(epoch)) else {
            return;
        };
        c.live = None;
        // A failure from closing what we closed (changing engines) has nothing to do with the current conversation.
        if slot.closing.is_some() {
            return;
        }
        if failure == Failure::NoSession {
            c.saved.sessions.remove(&slot.engine);
        }
        if c.queue.is_empty() {
            self.persist(id);
        } else {
            c.queue.clear();
            self.finish(id, failed(failure), true);
        }
        self.changed(id);
    }

    fn event(&mut self, epoch: u64, event: Event) {
        let Some(slot) = self.slots.get_mut(&epoch) else {
            return;
        };
        let (id, engine, closing) = (slot.conversation, slot.engine, slot.closing.is_some());
        slot.used = Instant::now();
        let Some(c) = self.conversations.get_mut(&id).filter(|c| c.live == Some(epoch)) else {
            return;
        };
        // Remaining messages of an adapter that was told to close are discarded, except for the conversation number.
        if closing && !matches!(event, Event::Session(_)) {
            return;
        }
        match event {
            Event::Session(session) => {
                c.saved.sessions.insert(engine, session.clone());
                c.saved.fork = None;
                self.persist(id);
                self.notify(id, Update::Event(Event::Session(session)));
            }
            Event::TurnStarted => {
                let more = match &c.turn {
                    Turn::Sent { pending, more } => c.stopping.is_none() && (*more || pending.len() > 1),
                    Turn::Running { more } => *more,
                    Turn::Settling(_) => true,
                    Turn::None => false,
                };
                c.turn = Turn::Running { more };
                c.retried = false;
                c.partial.clear();
                c.status = None;
                // The sub-agent list of the previous task is cleared when a new task starts.
                let cleared = (!c.saved.agents.is_empty()).then(|| {
                    c.saved.agents.clear();
                    c.info()
                });
                self.persist(id);
                self.notify(id, Update::Event(Event::TurnStarted));
                if let Some(info) = cleared {
                    self.notify(id, Update::Changed(info));
                }
                self.changed(id);
            }
            Event::Text(text) => {
                if c.partial.len() < MAX_TEXT * 4 {
                    c.partial.push_str(&text);
                }
                self.notify(id, Update::Event(Event::Text(text)));
            }
            Event::Status(status) => {
                c.status = Some(status.clone());
                self.notify(id, Update::Event(Event::Status(status)));
            }
            Event::Compacted => {
                c.saved.compactions += 1;
                let info = c.info();
                self.persist(id);
                self.notify(id, Update::Changed(info));
            }
            Event::Agent(update) => {
                // Progress descriptions arrive often, so saving happens only at the start and end. A finished task is saved on `Done`.
                let saved = !matches!(update, AgentUpdate::Status { .. });
                c.apply_agent(update);
                let info = c.info();
                if saved {
                    self.persist(id);
                }
                self.notify(id, Update::Changed(info));
            }
            Event::Done(done) => {
                let no_session = done.error == Some(Failure::NoSession);
                // A turn the user stopped is not reported, even if the adapter stopped it.
                let notify = c.stopping.is_none() && !done.stopped;
                c.turn = match c.turn {
                    Turn::Running { more: true } if !no_session && c.stopping.is_none() => {
                        Turn::Settling(Instant::now() + self.options.settle)
                    }
                    _ => Turn::None,
                };
                c.stopping = None;
                if no_session {
                    c.saved.sessions.remove(&engine);
                    if let Some(slot) = self.slots.get_mut(&epoch) {
                        slot.close(self.options.close_grace);
                    }
                }
                self.finish(id, *done, notify);
                self.changed(id);
            }
        }
    }

    /// The conversation's adapter has disappeared.
    fn detach(&mut self, id: Id, epoch: u64) {
        let Some(c) = self.conversations.get_mut(&id).filter(|c| c.live == Some(epoch)) else {
            return;
        };
        c.live = None;
        let turn = std::mem::replace(&mut c.turn, Turn::None);
        let stopping = c.stopping.take().is_some();
        let done = match turn {
            Turn::Sent { .. } | Turn::Running { .. } if stopping => Some(stopped()),
            Turn::Sent { pending, .. } if !c.retried => {
                // The task never started, so it is handed to a new adapter again.
                c.retried = true;
                for text in pending.into_iter().rev() {
                    c.queue.push_front(text);
                }
                self.ticket += 1;
                c.ticket = self.ticket;
                None
            }
            Turn::Sent { .. } => {
                c.queue.clear();
                Some(failed(Failure::Failed))
            }
            Turn::Running { .. } => Some(failed(Failure::Failed)),
            Turn::None | Turn::Settling(_) => None,
        };
        if let Some(done) = done {
            self.finish(id, done, !stopping);
        }
        self.changed(id);
    }

    /// Records and reports the end of one task. `turn` is decided before calling. If `notify` is `false`, no push is sent.
    fn finish(&mut self, id: Id, mut done: Done, notify: bool) {
        let Some(c) = self.conversations.get_mut(&id) else {
            return;
        };
        let engine = c.saved.engine;
        let partial = std::mem::take(&mut c.partial);
        if done.text.is_empty() && !done.ok {
            done.text = partial;
        }
        if std::mem::take(&mut c.compacting) && done.ok && done.text.is_empty() {
            done.text = COMPACTED.into();
        }
        if let Some(used) = done.context {
            let model = done.model.clone().or_else(|| c.saved.model.clone());
            c.saved.usage = Some(Usage { used, window: done.window, model, updated: now_ms() });
        }
        c.status = None;
        c.retried = false;
        // When a task ends, the sub-agents left over have ended too. The list is kept until the next task starts.
        let now = now_ms();
        for agent in c.saved.agents.iter_mut().filter(|a| a.state == AgentState::Running) {
            agent.state = if done.ok { AgentState::Done } else { AgentState::Failed };
            agent.ended = Some(now);
        }
        let (done_ok, done_stopped) = (done.ok, done.stopped);
        let cursor = done.cursor.take();
        let error = done.error.map(|f| f.message().to_string());
        let entry = c.add_entry(Role::Assistant, done.text.clone(), (done.ok, done.stopped, error), Vec::new());
        if let Some(cursor) = cursor.filter(|_| done_ok) {
            c.saved.point = Some(Point { seq: entry.seq, cursor });
        }
        let info = c.info();
        self.persist(id);
        self.notify(id, Update::Message(entry));
        self.notify(id, Update::Event(Event::Done(Box::new(done))));
        self.notify(id, Update::Changed(info));
        if let Some(hook) = self.options.finished.as_ref().filter(|_| notify && !done_stopped) {
            (hook.0)(id, engine, done_ok);
        }
    }

    fn persist(&mut self, id: Id) {
        let Some(c) = self.conversations.get_mut(&id) else {
            return;
        };
        c.saved.busy = matches!(c.state(), State::Running | State::Queued);
        if let Err(e) = save(&self.options.dir, &c.saved) {
            eprintln!("대화 {id} 저장 실패: {}", e.kind());
        }
    }

    /// If the status changed, saves and notifies.
    fn changed(&mut self, id: Id) {
        let Some(c) = self.conversations.get_mut(&id) else {
            return;
        };
        let info = c.info();
        if info.state != c.announced {
            c.announced = info.state;
            self.persist(id);
            self.notify(id, Update::Changed(info));
        }
    }

    fn notify(&mut self, id: Id, update: Update) {
        self.n += 1;
        let _ = self.notices.send(Notice { n: self.n, id, update });
    }

    /// Hands over queued messages and, if needed, starts an adapter or closes an idle one. Looks at them in the order they were waiting.
    fn pump(&mut self) {
        let mut waiting: Vec<(u64, Id)> = self
            .conversations
            .values()
            .filter(|c| !c.queue.is_empty() && c.stopping.is_none())
            .map(|c| (c.ticket, c.saved.id))
            .collect();
        waiting.sort_unstable();
        // A slot that is closing will free up soon, so no more is closed for it.
        let mut coming = self.slots.values().filter(|s| s.closing.is_some()).count();
        for (_, id) in waiting {
            match self.conversations.get(&id).and_then(|c| c.live) {
                Some(epoch) => self.dispatch(id, epoch),
                None if self.slots.len() < self.options.max_live => self.start(id),
                None if coming > 0 => coming -= 1,
                None => {
                    if let Some(slot) = self.least_recent_idle().and_then(|e| self.slots.get_mut(&e)) {
                        slot.close(self.options.close_grace);
                    }
                }
            }
            self.changed(id);
        }
    }

    fn start(&mut self, id: Id) {
        let Some(c) = self.conversations.get_mut(&id) else {
            return;
        };
        let engine = c.saved.engine;
        // A conversation created by a fork takes the source's position and gets a new conversation number. After that it continues its own conversation.
        let (session_id, fork, cut) = match (c.saved.sessions.get(&engine), &c.saved.fork) {
            (Some(session), _) => (Some(session.clone()), false, None),
            (None, Some(source)) => (Some(source.session.clone()), true, Some(source.at.clone())),
            (None, None) => (None, false, None),
        };
        let config = Config {
            bin: self.options.bin(engine),
            cwd: self.options.cwd.clone(),
            session_id,
            fork,
            cut,
            ephemeral: false,
            model: c.saved.model.clone(),
            effort: c.saved.effort.clone(),
            prompt: self.options.prompt.clone(),
        };
        self.epoch += 1;
        let epoch = self.epoch;
        c.live = Some(epoch);
        let starter = self.starter.clone();
        // It has to be called inside the task so that the manager survives even if the starter panics.
        let starting: Starting = Box::pin(async move { starter(engine, config).await });
        let limit = self.options.start_timeout;
        let internal = self.internal.clone();
        let task = tokio::spawn(async move {
            // A notification on normal completion is ignored, since the slot is already gone.
            let _guard = Guard(epoch, internal.clone());
            drive(epoch, starting, limit, internal).await;
        });
        self.slots.insert(
            epoch,
            Slot {
                conversation: id,
                engine,
                task,
                commands: None,
                closing: None,
                used: Instant::now(),
            },
        );
    }

    fn dispatch(&mut self, id: Id, epoch: u64) {
        let (Some(c), Some(slot)) = (self.conversations.get_mut(&id), self.slots.get_mut(&epoch)) else {
            return;
        };
        while let Some(job) = c.queue.front() {
            let Some(commands) = &slot.commands else {
                return;
            };
            let command = match job {
                Job::Say(text) => Command::Send(text.clone()),
                Job::Compact => Command::Compact,
            };
            if commands.send(command).is_err() {
                // It is dying. Leaves the work as-is and waits for `Gone`.
                slot.close(self.options.close_grace);
                return;
            }
            let Some(job) = c.queue.pop_front() else {
                break;
            };
            slot.used = Instant::now();
            if job == Job::Compact {
                c.compacting = true;
            }
            match &mut c.turn {
                Turn::None => c.turn = Turn::Sent { pending: vec![job], more: false },
                Turn::Settling(_) => c.turn = Turn::Sent { pending: vec![job], more: true },
                Turn::Sent { pending, .. } => pending.push(job),
                Turn::Running { more } => *more = true,
            }
        }
    }

    /// Is this an adapter that is on and has nothing to do?
    fn is_idle(&self, slot: &Slot) -> bool {
        slot.commands.is_some()
            && slot.closing.is_none()
            && self
                .conversations
                .get(&slot.conversation)
                .is_some_and(|c| c.queue.is_empty() && matches!(c.turn, Turn::None))
    }

    fn least_recent_idle(&self) -> Option<u64> {
        self.slots
            .iter()
            .filter(|(_, s)| self.is_idle(s) && s.used.elapsed() >= EVICT_GRACE)
            .min_by_key(|(epoch, s)| (s.used, **epoch))
            .map(|(epoch, _)| *epoch)
    }

    fn next_deadline(&self) -> Option<Instant> {
        let slots = self.slots.values().filter_map(|s| {
            s.closing
                .or_else(|| self.is_idle(s).then(|| s.used + self.options.idle))
        });
        let turns = self.conversations.values().filter_map(|c| match c.turn {
            Turn::Settling(until) => Some(until),
            _ => c.stopping,
        });
        // If a conversation is waiting for a slot, checks again an adapter that was idle only recently.
        let starved = self.conversations.values().any(|c| !c.queue.is_empty() && c.live.is_none());
        let now = Instant::now();
        let evictable = self
            .slots
            .values()
            .filter(|s| starved && self.is_idle(s))
            .map(|s| s.used + EVICT_GRACE)
            .filter(|at| *at > now);
        slots.chain(turns).chain(evictable).min()
    }

    fn expire(&mut self) {
        let now = Instant::now();
        let mut stuck = Vec::new();
        for c in self.conversations.values_mut() {
            if matches!(c.turn, Turn::Settling(until) if until <= now) {
                c.turn = Turn::None;
            }
            if c.stopping.is_some_and(|t| t <= now) {
                stuck.push((c.saved.id, c.live));
            }
        }
        // Closes an adapter that does not answer a stop.
        for (id, live) in stuck {
            if let Some(c) = self.conversations.get_mut(&id) {
                c.stopping = None;
                c.turn = Turn::None;
            }
            if let Some(slot) = live.and_then(|e| self.slots.get_mut(&e)) {
                slot.close(self.options.close_grace);
            }
            self.finish(id, stopped(), false);
            self.changed(id);
        }
        let idle: Vec<u64> = self
            .slots
            .iter()
            .filter(|(_, s)| self.is_idle(s) && s.used + self.options.idle <= now)
            .map(|(e, _)| *e)
            .collect();
        for epoch in idle {
            if let Some(slot) = self.slots.get_mut(&epoch) {
                slot.close(self.options.close_grace);
            }
        }
        let abandoned: Vec<u64> = self
            .slots
            .iter()
            .filter(|(_, s)| s.closing.is_some_and(|t| t <= now))
            .map(|(e, _)| *e)
            .collect();
        for epoch in abandoned {
            if let Some(slot) = self.slots.remove(&epoch) {
                slot.task.abort();
                self.detach(slot.conversation, epoch);
            }
        }
    }
}

/// Makes sure the slot is not left behind even if the task that starts or reads the adapter panics.
struct Guard(u64, mpsc::UnboundedSender<Internal>);

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = self.1.send(Internal::StartFailed(self.0, Failure::Failed));
    }
}

fn stopped() -> Done {
    Done { stopped: true, ..Done::default() }
}

fn failed(failure: Failure) -> Done {
    Done { error: Some(failure), ..Done::default() }
}

async fn sleep_until(deadline: Option<Instant>) {
    match deadline {
        Some(at) => tokio::time::sleep_until(at).await,
        None => std::future::pending().await,
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

fn file(dir: &Path, id: Id) -> PathBuf {
    dir.join(format!("{id}.json"))
}

/// Writes to a temporary file and renames it. Permissions are 0600.
fn save(dir: &Path, saved: &Saved) -> io::Result<()> {
    let tmp = dir.join(format!("{}.tmp", saved.id));
    let bytes = serde_json::to_vec(saved)?;
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp)?;
    out.set_permissions(fs::Permissions::from_mode(0o600))?;
    out.write_all(&bytes)?;
    out.sync_all()?;
    fs::rename(&tmp, file(dir, saved.id))?;
    fs::File::open(dir)?.sync_all()
}

/// Files that cannot be read are left as-is and skipped. A conversation that was in progress is marked as interrupted.
fn load(dir: &Path) -> io::Result<HashMap<Id, Conversation>> {
    let mut found = HashMap::new();
    for entry in fs::read_dir(dir)? {
        let path = entry?.path();
        match path.extension().and_then(|e| e.to_str()) {
            Some("tmp") => {
                let _ = fs::remove_file(&path);
            }
            Some("json") => {
                let parsed = fs::read(&path)
                    .ok()
                    .and_then(|b| serde_json::from_slice::<Saved>(&b).ok())
                    .filter(|s| file(dir, s.id) == path);
                let Some(mut saved) = parsed else {
                    eprintln!("읽지 못한 대화 파일: {}", path.display());
                    continue;
                };
                if saved.busy {
                    saved.busy = false;
                    saved.interrupted = true;
                    // Even if saving fails, it is opened and written again on the next save.
                    if let Err(e) = save(dir, &saved) {
                        eprintln!("대화 {} 저장 실패: {}", saved.id, e.kind());
                    }
                }
                found.insert(saved.id, Conversation::new(saved));
            }
            _ => {}
        }
    }
    Ok(found)
}

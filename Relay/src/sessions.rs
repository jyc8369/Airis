//! 대화 관리자. 화면과 전송 방식은 모른다.
//!
//! 상태는 작업 하나(`Core`)가 혼자 갖는다. 그 작업은 요청, 어댑터 이벤트, 시계만 기다리고
//! 어댑터를 직접 기다리지 않으므로 잠금도 교착도 없다.
//!
//! 다시 붙는 클라이언트는 먼저 [`Manager::subscribe`]하고 [`Manager::history`]를 부른 뒤,
//! `n <= cursor`인 알림을 버린다.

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

/// 대화 하나에 남기는 기록의 수와 본문 바이트 한도. 가장 새 것 하나는 늘 남긴다.
pub const MAX_ENTRIES: usize = 200;
pub const MAX_HISTORY_BYTES: usize = 1024 * 1024;
/// 대화 하나에서 아직 작업이 시작되지 않은 말의 한도.
pub const MAX_QUEUE: usize = 20;
/// 대화 하나가 기억하는 하위 에이전트의 수. 넘으면 가장 오래된 것부터 버린다.
const MAX_AGENTS: usize = 50;
/// 압축이 끝났을 때 답이 없으면 남기는 글.
const COMPACTED: &str = "대화를 압축했습니다.";
/// 곁질문(btw)이 동시에 도는 수와 한 번의 제한 시간.
pub const MAX_ASKS: usize = 2;
pub const ASK_LIMIT: Duration = Duration::from_secs(5 * 60);
/// 곁대화 창에서 이어 묻을 때 앞선 곁질문과 답의 수와 글자 수 한도.
pub const MAX_ASIDES: usize = 20;
pub const MAX_ASIDE_CHARS: usize = 64_000;
/// 방금 말이 오간 어댑터는 이만큼 지나야 자리를 내준다. `Done` 바로 뒤에 스스로 다음 작업을
/// 시작하는 것을 닫지 않기 위해서다.
const EVICT_GRACE: Duration = Duration::from_millis(500);

pub type Id = u64;
pub type Starting = Pin<Box<dyn Future<Output = Result<Handle, Failure>> + Send>>;
pub type Starter = Arc<dyn Fn(Engine, Config) -> Starting + Send + Sync>;

/// 턴이 끝났을 때 부르는 곳(푸시 알림). 대화 번호, 엔진, 성공 여부를 준다. 부르는 쪽은 기다리지 않는다.
#[derive(Clone)]
pub struct Finished(pub Arc<dyn Fn(Id, Engine, bool) + Send + Sync>);

impl fmt::Debug for Finished {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Finished")
    }
}

/// 진짜 어댑터를 켜는 starter.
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
    /// 대화마다 `<id>.json` 하나를 두는 곳.
    pub dir: PathBuf,
    /// CLI의 작업 폴더.
    pub cwd: PathBuf,
    pub claude_bin: PathBuf,
    pub codex_bin: PathBuf,
    pub grok_bin: PathBuf,
    /// 어댑터에 넘기는 추가 안내. `Config::prompt`.
    pub prompt: Option<Arc<str>>,
    pub max_live: usize,
    pub idle: Duration,
    /// 끼워 넣은 말이 다음 작업이 될 수 있어, 작업이 끝난 뒤 어댑터를 닫지 않고 기다리는 시간.
    pub settle: Duration,
    /// 멈춤에 답이 없으면 어댑터를 닫기까지의 시간.
    pub interrupt_grace: Duration,
    pub start_timeout: Duration,
    /// 닫으라고 한 어댑터를 포기하기까지의 시간.
    pub close_grace: Duration,
    /// 첨부 파일을 두는 곳. 기본은 `dir/attachments`.
    pub attachments: PathBuf,
    /// 턴이 끝났을 때 부른다. 멈춘 턴은 부르지 않는다.
    pub finished: Option<Finished>,
    /// 곁질문 한 번의 제한 시간.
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
    /// 어댑터가 켜지거나 자리가 나기를 기다린다.
    Queued,
    Running,
    /// 작업 중에 관리자가 꺼졌다. 다음에 보내면 풀린다.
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
    /// 마지막으로 바뀐 때 (유닉스 밀리초).
    pub updated: u64,
    pub archived: bool,
    /// 컨텍스트 창 사용. CLI가 한 번도 알려 주지 않았으면 None.
    pub context: Option<Context>,
    /// 이 대화의 하위 에이전트. 작업이 끝나면 비운다.
    pub agents: Vec<AgentInfo>,
}

/// 컨텍스트 창 사용. `used`는 마지막 모델 호출의 입력 토큰이다. `window`는 CLI가 알려 준 창 크기다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Context {
    pub used: u64,
    pub window: Option<u64>,
    pub model: Option<String>,
    pub compactions: u64,
    /// 마지막으로 갱신한 때 (유닉스 밀리초).
    pub updated: u64,
}

/// 저장되는 컨텍스트 값. 압축 횟수는 대화가 따로 센다.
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

/// 하위 에이전트 하나. 시간은 유닉스 밀리초다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AgentInfo {
    pub id: String,
    pub title: String,
    pub state: AgentState,
    pub started: u64,
    pub ended: Option<u64>,
    /// 지금 하는 일의 짧은 설명.
    pub status: Option<String>,
    /// 이 에이전트를 부른 하위 에이전트의 번호. 대화가 직접 불렀으면 None.
    pub parent: Option<String>,
    /// 도구 입력에 준 모델 이름. 없으면 None.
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
    /// 대화 안에서 1부터 늘어난다.
    pub seq: u64,
    pub role: Role,
    pub engine: Engine,
    pub text: String,
    pub ok: bool,
    pub stopped: bool,
    pub error: Option<String>,
    pub time: u64,
    /// 이 기록과 함께 보낸 첨부 파일.
    #[serde(default)]
    pub attachments: Vec<Attached>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    pub info: Info,
    /// `after_seq`보다 새 기록.
    pub entries: Vec<Entry>,
    /// 지금 쓰고 있는 답과 하는 일. 메모리에만 있다.
    pub partial: String,
    pub status: Option<String>,
    /// 여기까지의 알림은 위 내용에 들어 있다.
    pub cursor: u64,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    /// 관리자 전체에서 늘어나는 번호.
    pub n: u64,
    pub id: Id,
    pub update: Update,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    Event(Event),
    /// 만들어졌거나 상태, 제목, 엔진이 바뀌었다.
    Changed(Info),
    /// 기록이 하나 늘었다.
    Message(Entry),
    Deleted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    NotFound,
    /// 작업 중에는 엔진을 바꾸지 못한다.
    Busy,
    /// 빈 말이거나 너무 길다.
    Invalid,
    /// 밀린 말이 너무 많다.
    Full,
    Storage,
    Closed,
    /// 이 엔진은 그 일을 지원하지 않는다(압축).
    Unsupported,
    /// 파일 하나가 너무 크다.
    TooLarge,
    /// 파일이 너무 많다.
    TooMany,
    /// 보낸 첨부 번호의 파일이 없다.
    MissingFile,
    /// 이 대화는 지금 엔진에서 분기할 수 없다(자리를 정할 수 없다).
    Unforkable,
    /// 이 엔진은 곁질문을 지원하지 않는다.
    Unasked,
    /// 엔진이 실패했다.
    Engine(Failure),
    /// 곁질문이 제한 시간 안에 끝나지 않았다.
    Timeout,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Error::NotFound => "대화를 찾을 수 없습니다.",
            Error::Busy => "작업 중입니다. 멈춘 뒤에 바꾸세요.",
            Error::Invalid => "보낼 수 없는 내용입니다.",
            Error::Full => "밀린 말이 너무 많습니다.",
            Error::Storage => "저장하지 못했습니다.",
            Error::Closed => "대화 관리자가 꺼졌습니다.",
            Error::Unsupported => "이 엔진은 압축을 지원하지 않습니다.",
            Error::TooLarge => "파일 하나는 20MB까지만 보낼 수 있습니다.",
            Error::TooMany => "파일은 한 번에 10개까지 붙일 수 있습니다.",
            Error::MissingFile => "첨부 파일을 찾을 수 없습니다. 다시 올려 주세요.",
            Error::Unforkable => "이 대화는 지금 엔진에서 분기할 수 없습니다.",
            Error::Unasked => "이 엔진은 곁질문을 지원하지 않습니다.",
            Error::Engine(failure) => failure.message(),
            Error::Timeout => "곁질문이 제한 시간 안에 끝나지 않았습니다.",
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

/// 값싸게 복제하는 손잡이. 모두 버려지면 어댑터를 닫고 끝난다.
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
    /// tokio 런타임 안에서 부른다. 같은 `dir`을 두 관리자가 함께 쓰면 안 된다.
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

    /// 최근에 바뀐 것부터.
    pub async fn list(&self) -> Result<Vec<Info>, Error> {
        self.ask(Request::List).await
    }

    /// 받아 두면 돌아온다. 결과는 알림으로 온다.
    pub async fn send(&self, id: Id, text: impl Into<String>) -> Result<(), Error> {
        self.send_with_files(id, text, Vec::new()).await
    }

    /// `send`와 같다. `attachments`는 `upload`가 준 번호다.
    pub async fn send_with_files(&self, id: Id, text: impl Into<String>, attachments: Vec<String>) -> Result<(), Error> {
        let text = text.into();
        if attachments.len() > MAX_FILES {
            return Err(Error::TooMany);
        }
        let files = self.resolve(attachments).await?;
        self.ask(|r| Request::Send(id, text, files, r)).await?
    }

    /// 파일을 저장하고 번호를 준다. 빈 파일과 너무 큰 파일은 받지 않는다.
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

    /// 올린 파일의 이름과 내용. 없으면 `NotFound`가 아니라 `MissingFile`이다.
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

    /// 제목과 보관 여부를 바꾼다. 없는 것은 그대로 둔다.
    pub async fn update(&self, id: Id, title: Option<String>, archived: Option<bool>) -> Result<Info, Error> {
        self.ask(|r| Request::Update(id, title, archived, r)).await?
    }

    /// 대화를 줄이라고 한다. 작업 중이면 `Busy`, 엔진이 지원하지 않으면 `Unsupported`.
    pub async fn compact(&self, id: Id) -> Result<(), Error> {
        self.ask(|r| Request::Compact(id, r)).await?
    }

    /// 지금 작업을 멈추고 밀린 말을 버린다.
    pub async fn interrupt(&self, id: Id) -> Result<(), Error> {
        self.ask(|r| Request::Interrupt(id, r)).await?
    }

    pub async fn delete(&self, id: Id) -> Result<(), Error> {
        self.ask(|r| Request::Delete(id, r)).await?
    }

    /// 엔진(과 모델, 강도)을 바꾼다. CLI의 대화 번호는 엔진마다 따로 남는다.
    pub async fn switch(
        &self,
        id: Id,
        engine: Engine,
        model: Option<String>,
        effort: Option<String>,
    ) -> Result<Info, Error> {
        self.ask(|r| Request::Switch(id, engine, model, effort, r)).await?
    }

    /// 지금 대화의 문맥을 나눠 새 대화를 만든다. 기록은 마지막으로 끝난 정상 턴까지만 옮긴다.
    /// 원본이 답하는 중이어도 된다. 새 대화의 문맥은 첫 말을 보낼 때 그 턴 자리에서 나눈다.
    pub async fn fork(&self, id: Id, title: Option<String>) -> Result<Info, Error> {
        self.ask(|r| Request::Fork(id, title, r)).await?
    }

    /// 곁질문 하나. 대화의 문맥을 빌려 답만 돌려준다. 기록과 문맥은 건드리지 않는다.
    /// 동시에 `MAX_ASKS`개까지이고, 넘으면 `Full`이다. 제한 시간이 넘으면 `Timeout`이다.
    pub async fn btw(&self, id: Id, text: impl Into<String>) -> Result<String, Error> {
        self.btw_with_history(id, text, Vec::new()).await
    }

    /// `btw`와 같다. `history`는 앞선 곁질문과 답(질문, 답)이다. 이번 질문 앞에 구분된 글로 붙는다.
    /// 최대 `MAX_ASIDES`쌍, 전체 `MAX_ASIDE_CHARS`글자. 넘으면 `Invalid`(쌍 수)나 `TooLarge`(글자 수)다.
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

    /// 작업 중이거나 밀린 말이 있는 대화의 수.
    pub async fn busy(&self) -> Result<usize, Error> {
        self.ask(Request::Busy).await
    }

    /// 뒤처지면(`Lagged`) `history`를 다시 읽는다.
    pub fn subscribe(&self) -> Result<broadcast::Receiver<Notice>, Error> {
        self.notices.upgrade().map(|s| s.subscribe()).ok_or(Error::Closed)
    }

    /// 관리자 작업이 끝나거나 죽을 때까지 기다린다.
    pub async fn closed(&self) {
        self.requests.closed().await;
    }

    /// 어댑터를 모두 닫고 끝날 때까지 기다린다.
    pub async fn shutdown(&self) {
        let _ = self.ask(Request::Shutdown).await;
    }
}

/// 앞선 곁질문을 이번 질문 앞에 붙인 글. 기록이 없으면 질문 그대로다.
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

/// 곁질문 하나를 어댑터로 돌린다. 답이 나오면 어댑터를 닫는다. 끝까지 남지 않도록 핸들은 여기서 버린다.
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

/// 분기의 원본. 어느 CLI 대화의 어디까지를 가져갈지.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Source {
    session: String,
    at: String,
}

/// 기록 안의 자리. `seq`까지의 기록이 `cursor`까지의 CLI 문맥과 맞는다.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Point {
    seq: u64,
    cursor: String,
}

/// 파일 하나에 남는 것.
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
    /// 마지막 작업의 하위 에이전트. 다음 작업이 시작될 때 비운다.
    #[serde(default)]
    agents: Vec<AgentInfo>,
    /// 분기로 만든 대화가 아직 CLI 대화를 얻지 못했을 때의 원본 자리. 첫 말이 끝나면 지운다.
    #[serde(default)]
    fork: Option<Source>,
    /// 마지막으로 끝난 정상 턴의 자리. 분기와 곁질문이 여기서 자른다.
    #[serde(default)]
    point: Option<Point>,
}

/// 어댑터에 넘길 일. 말이거나 대화 줄이기다.
#[derive(Debug, Clone, PartialEq)]
enum Job {
    /// 사용자의 말. 첨부 경로가 붙은 CLI용 글이다.
    Say(String),
    Compact,
}

/// 어댑터에 넘긴 말이 어디까지 갔는가.
enum Turn {
    None,
    /// 보냈고 `TurnStarted`를 기다린다. 어댑터가 죽으면 `pending`을 다시 보낸다.
    /// `more`: 앞 작업에 끼워 넣은 말이 남아 있을 수 있다.
    Sent { pending: Vec<Job>, more: bool },
    /// `more`: 끼워 넣은 말이 다음 작업이 될 수 있다.
    Running { more: bool },
    Settling(Instant),
}

struct Conversation {
    saved: Saved,
    /// 아직 어댑터에 넘기지 않은 일.
    queue: VecDeque<Job>,
    /// 자리를 기다린 순서.
    ticket: u64,
    turn: Turn,
    /// 지금 작업이 대화 줄이기(압축)인가.
    compacting: bool,
    /// 멈춤을 보냈고 `Done`을 기다리는 기한.
    stopping: Option<Instant>,
    live: Option<u64>,
    retried: bool,
    partial: String,
    status: Option<String>,
    /// 마지막으로 알린 상태.
    announced: State,
}

impl Conversation {
    fn new(mut saved: Saved) -> Self {
        // 저장된 뒤에 끝난 하위 에이전트는 끝나지 않은 채로 남을 수 없다(프로세스가 바뀌었다).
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

    /// 하위 에이전트 하나의 변화를 적는다. 목록이 너무 길면 가장 오래된 것부터 버린다.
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

/// 켜지는 중이거나 켜져 있거나 닫히는 중인 어댑터. 사라질 때까지 한도를 차지한다.
struct Slot {
    conversation: Id,
    engine: Engine,
    task: JoinHandle<()>,
    commands: Option<mpsc::UnboundedSender<Command>>,
    /// 닫는 중이면 포기할 때.
    closing: Option<Instant>,
    used: Instant,
}

impl Slot {
    /// 더 보내지 않는다. `commands`를 버리면 어댑터는 스스로 끝난다.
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
        // 이후의 요청은 `Closed`가 된다. 저장된 `busy`는 그대로 두어 다음에 끊김으로 표시한다.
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
                        // 켜던 future가 버려져 프로세스가 정리될 때까지 기다린다.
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
            // `run`이 먼저 가져간다.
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
        // 지운 번호를 다시 쓰지 않도록 시각에서 만든다.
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
        // CLI에는 첨부 파일의 경로를 붙여 보낸다. 기록에는 사용자가 쓴 글만 남긴다.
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

    /// 제목이나 보관 여부를 바꾼다. 바뀐 것이 있을 때만 저장하고 알린다.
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

    /// 대화를 줄이라고 한다. 쉬고 있을 때만 받고, 자리가 나면 어댑터가 `/compact`를 보낸다.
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
            // 끼워 넣은 말이 다음 작업이 되기 전에 버리게 한다.
            Turn::Settling(_) => c.turn = Turn::None,
            Turn::None => tell = false,
        }
        if tell
            && let Some(commands) = c.live.and_then(|e| self.slots.get(&e)).and_then(|s| s.commands.as_ref())
        {
            let _ = commands.send(Command::Interrupt);
        }
        // 도는 작업이 없으면 `Done`이 오지 않으므로 버린 말의 끝을 여기서 알린다.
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
        // 자리와 분기 원본은 지금 엔진의 대화에 딸리므로 엔진을 바꾸면 버린다.
        let before = (s.engine, s.model.clone(), s.effort.clone(), s.updated, s.usage.take(), s.compactions);
        let before_cut = (s.fork.take(), s.point.take());
        // 컨텍스트와 압축 횟수는 엔진의 대화에 딸리므로 엔진을 바꾸면 처음부터 센다.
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

    /// 분기한다. 정상 턴의 자리가 있어야 한다. 자리가 없는 오래된 대화는 나눌 수 없다.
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
            // 자리가 없는데 CLI 대화나 기록이 있으면 어디까지인지 모른다. 빈 사본으로 속이지 않는다.
            None if session.is_some() || !s.history.is_empty() => return Err(Error::Unforkable),
            None => (VecDeque::new(), 1, None, None),
        };
        let title = match title.map(|t| t.trim().chars().take(200).collect::<String>()) {
            Some(t) if !t.is_empty() => t,
            _ if s.title.is_empty() => String::new(),
            _ => format!("{} (분기)", s.title).chars().take(200).collect(),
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

    /// 곁질문이 쓸 자리. 도는 중에는 정상 턴의 자리가 있어야 하고, 없으면 `Busy`다.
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
        // 우리가 닫은 것(엔진 바꿈)의 실패는 지금 대화와 상관없다.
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
        // 닫기로 한 어댑터의 남은 말은 대화 번호 말고는 버린다.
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
                // 지난 작업의 하위 에이전트 목록은 새 작업이 시작될 때 비운다.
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
                // 진행 설명은 자주 오므로 저장은 시작과 끝에서만 한다. 끝난 작업은 `Done`에서 저장한다.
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
                // 사용자가 멈춘 턴은 어댑터가 멈춘 것이라고 해도 알리지 않는다.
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

    /// 대화의 어댑터가 사라졌다.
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
                // 작업이 시작되지 않았으므로 새 어댑터에 다시 넘긴다.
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

    /// 작업 하나의 끝을 기록하고 알린다. `turn`은 부르기 전에 정해 둔다. `notify`가 `false`면 푸시를 보내지 않는다.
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
        // 작업이 끝나면 남은 하위 에이전트도 끝난 것이다. 목록은 다음 작업이 시작될 때까지 남긴다.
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

    /// 상태가 바뀌었으면 저장하고 알린다.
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

    /// 밀린 말을 넘기고, 필요하면 어댑터를 켜거나 쉬는 것을 닫는다. 기다린 순서대로 본다.
    fn pump(&mut self) {
        let mut waiting: Vec<(u64, Id)> = self
            .conversations
            .values()
            .filter(|c| !c.queue.is_empty() && c.stopping.is_none())
            .map(|c| (c.ticket, c.saved.id))
            .collect();
        waiting.sort_unstable();
        // 닫히는 중인 자리는 곧 비므로 그만큼은 더 닫지 않는다.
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
        // 분기로 만든 대화는 원본의 자리까지 받아 새 대화 번호를 받는다. 그 뒤로는 자기 대화를 잇는다.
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
        // 작업 안에서 불러야 starter가 panic해도 관리자가 산다.
        let starting: Starting = Box::pin(async move { starter(engine, config).await });
        let limit = self.options.start_timeout;
        let internal = self.internal.clone();
        let task = tokio::spawn(async move {
            // 정상으로 끝났을 때의 알림은 자리가 이미 없어 무시된다.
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
                // 죽는 중이다. 일은 남겨 두고 `Gone`을 기다린다.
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

    /// 켜져 있고 아무 일도 없는 어댑터인가.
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
        // 자리를 기다리는 대화가 있으면 쉰 지 얼마 안 된 어댑터를 그때 다시 본다.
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
        // 멈춤에 답하지 않는 어댑터는 닫는다.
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

/// 어댑터를 켜거나 읽는 작업이 panic해도 자리가 남지 않게 한다.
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

/// 임시 파일에 쓰고 이름을 바꾼다. 권한은 0600.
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

/// 읽지 못하는 파일은 그대로 두고 건너뛴다. 작업 중이던 대화는 끊김으로 표시한다.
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
                    // 저장하지 못해도 열고, 다음 저장 때 다시 쓴다.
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

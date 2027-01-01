//! codex 어댑터. `codex app-server`와 stdio의 JSON-RPC 줄로 주고받는다.
use std::collections::{HashMap, HashSet, VecDeque};
use std::io::{BufRead, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Child;
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until};

use crate::adapter::{Command, Config, Done, Event, Failure, Handle, MAX_LINE, MAX_TEXT, preamble};
use crate::proc;

/// 끼워 넣은 말이 처리되기 전에 멈췄을 때 다음 작업 앞에 붙인다. codex는 그 말을 대화에 남긴다.
const CANCELLED: &str =
    "[안내] 방금 중단하기 전에 덧붙인 말은 취소되었습니다. 다시 요청하지 않으면 하지 마세요.\n\n";

/// 시작(초기화, 대화 열기)을 기다리는 시간.
const START_TIMEOUT: Duration = Duration::from_secs(60);
/// 멈춤이 끝나기를 기다리는 시간. 넘으면 프로세스를 끈다.
const STOP_TIMEOUT: Duration = Duration::from_secs(15);
/// 멈춤 요청이 먹지 않았을 때 다시 보내는 간격.
const STOP_RETRY: Duration = Duration::from_secs(2);
/// CLI가 끝난 뒤 남은 출력을 기다리는 시간.
const DRAIN: Duration = Duration::from_secs(2);
const MAX_STDERR: usize = 16 * 1024;
const MAX_SCAN: u64 = 64 * 1024 * 1024;

type Stderr = Arc<Mutex<Vec<u8>>>;

pub async fn start(config: Config) -> Result<Handle, Failure> {
    // 곁질문은 도구를 끌 방법이 없어 지원하지 않는다. 분기는 턴 번호가 있어야 그 자리에서 자를 수 있다.
    if config.ephemeral || (config.cut.is_some() && !config.fork) || (config.fork && config.cut.is_none()) {
        return Err(Failure::Unsupported);
    }
    let marker = proc::new_marker();
    let mut command = tokio::process::Command::new(&config.bin);
    command
        .arg("app-server")
        .current_dir(&config.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    proc::prepare(&mut command, &marker);
    let mut child = command.spawn().map_err(|_| Failure::Failed)?;
    let group = child.id().ok_or(Failure::Failed)? as i32;
    let mut reaper = proc::Reaper::new(group, &marker);
    let (Some(mut stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(Failure::Failed);
    };

    // 쓰기를 따로 돌려, 출력이 밀려도 읽기가 멈추지 않게 한다.
    let (input, mut to_write) = mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        while let Some(line) = to_write.recv().await {
            if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                break;
            }
        }
    });
    let (line_tx, lines) = mpsc::channel(256);
    tokio::spawn(read_lines(stdout, line_tx));
    let tail: Stderr = Arc::default();
    tokio::spawn(read_stderr(stderr, tail.clone()));

    let (events_tx, events) = mpsc::unbounded_channel();
    let (commands, commands_rx) = mpsc::unbounded_channel();
    let mut session = Session {
        config,
        input,
        events: events_tx,
        stderr: tail,
        next_id: 0,
        thread: String::new(),
        rollout: None,
        model: None,
        effort: None,
        fresh: false,
        turn: None,
        steers: HashMap::new(),
        unread: HashSet::new(),
        cancelled: false,
        queued: VecDeque::new(),
        stopped_last: false,
        ignored: None,
        total: None,
    };
    let mut lines = lines;
    let opened = match tokio::time::timeout(START_TIMEOUT, session.open(&mut lines)).await {
        Ok(result) => result,
        Err(_) => Err(Failure::Failed),
    };
    if let Err(failure) = opened {
        proc::kill_all(group, &marker).await;
        reaper.disarm();
        let _ = child.wait().await;
        return Err(failure);
    }
    tokio::spawn(session.run(child, reaper, lines, commands_rx));
    Ok(Handle { commands, events })
}

/// 줄로 나눠 JSON 객체만 넘긴다. `MAX_LINE`을 넘는 줄은 통째로 버린다.
async fn read_lines(out: impl AsyncRead + Unpin, send: mpsc::Sender<Value>) {
    let mut reader = BufReader::new(out);
    let mut line = Vec::new();
    let mut skipping = false;
    while let Ok(chunk) = reader.fill_buf().await {
        if chunk.is_empty() {
            break;
        }
        let end = chunk.iter().position(|b| *b == b'\n');
        let part = &chunk[..end.unwrap_or(chunk.len())];
        if !skipping {
            if line.len() + part.len() > MAX_LINE {
                line = Vec::new();
                skipping = true;
            } else {
                line.extend_from_slice(part);
            }
        }
        let used = end.map_or(chunk.len(), |i| i + 1);
        reader.consume(used);
        if end.is_some() {
            if !skipping
                && let Ok(value @ Value::Object(_)) = serde_json::from_slice::<Value>(&line)
                && send.send(value).await.is_err()
            {
                break;
            }
            line.clear();
            skipping = false;
        }
    }
}

async fn read_stderr(mut err: impl AsyncRead + Unpin, tail: Stderr) {
    let mut chunk = [0u8; 4096];
    while let Ok(n @ 1..) = err.read(&mut chunk).await {
        if let Ok(mut tail) = tail.lock() {
            tail.extend_from_slice(&chunk[..n]);
            let excess = tail.len().saturating_sub(MAX_STDERR);
            tail.drain(..excess);
        }
    }
}

/// 진행 중인 작업.
#[derive(Default)]
struct Turn {
    /// 서버가 알려 주기 전에는 None.
    id: Option<String>,
    start_request: Option<u64>,
    /// 번호를 알기 전에 온 말.
    waiting: Vec<String>,
    /// `Interrupt`를 받은 뒤의 마감 시각.
    deadline: Option<Instant>,
    retry: Option<Instant>,
    /// 작업이 끝났고 남은 명령 정리의 답을 기다린다.
    cleaning: Option<(u64, Box<Done>)>,
    streamed: String,
    streamed_chars: usize,
    item: Option<String>,
    last_message: Option<String>,
    status: &'static str,
    errors: String,
    info: Option<Failure>,
    model: Option<String>,
    thinking: Option<u64>,
    context: Option<u64>,
    /// `thread/tokenUsage/updated`가 알려 준 컨텍스트 창 크기.
    window: Option<u64>,
    /// 작업을 시작할 때의 세션 파일 크기.
    offset: u64,
    /// 멈춘 뒤 처음 시작한 작업. 남은 말의 작업이 섞여 올 수 있다.
    guard: bool,
    /// `guard`일 때 시작 답보다 먼저 알려진 작업 번호.
    early: Vec<String>,
}

struct Session {
    config: Config,
    input: mpsc::UnboundedSender<String>,
    events: mpsc::UnboundedSender<Event>,
    stderr: Stderr,
    next_id: u64,
    thread: String,
    rollout: Option<PathBuf>,
    /// 서버가 알려 준 모델과 추론 수준.
    model: Option<String>,
    effort: Option<String>,
    /// 새 대화라 첫 작업에 안내문을 붙여야 한다.
    fresh: bool,
    turn: Option<Turn>,
    /// 답을 기다리는 끼워 넣기.
    steers: HashMap<u64, String>,
    /// 끼워 넣었지만 아직 작업에 들어가지 않은 말의 번호.
    unread: HashSet<String>,
    /// 다음 작업에 취소 안내를 붙여야 한다.
    cancelled: bool,
    /// 다음 작업이 될 말.
    queued: VecDeque<String>,
    stopped_last: bool,
    /// 멈춘 뒤 서버가 스스로 시작해 바로 끈 작업.
    ignored: Option<String>,
    /// 마지막으로 본 누적 토큰. 같은 알림을 두 번 더하지 않는다.
    total: Option<u64>,
}

fn word(value: &Value) -> Option<String> {
    value.as_str().filter(|s| !s.is_empty()).map(str::to_owned)
}

fn text_input(texts: &[String]) -> Value {
    texts
        .iter()
        .map(|t| json!({"type": "text", "text": t}))
        .collect()
}

impl Session {
    fn write(&self, message: Value) {
        let _ = self.input.send(format!("{message}\n"));
    }

    fn request(&mut self, method: &str, params: Value) -> u64 {
        self.next_id += 1;
        self.write(json!({"id": self.next_id, "method": method, "params": params}));
        self.next_id
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    /// 시작 중의 요청 하나. 그 사이의 알림은 버린다.
    async fn call(
        &mut self,
        lines: &mut mpsc::Receiver<Value>,
        method: &str,
        params: Value,
    ) -> Result<Value, Failure> {
        let id = self.request(method, params);
        while let Some(message) = lines.recv().await {
            if message["method"].is_string() {
                if !message["id"].is_null() {
                    self.answer(&message);
                }
            } else if message["id"].as_u64() == Some(id) {
                return match message.get("error") {
                    Some(error) => Err(self.classify_start(&error.to_string())),
                    None => Ok(message["result"].clone()),
                };
            }
        }
        // 프로세스가 끝났다. stderr가 마저 읽히기를 잠깐 기다린다.
        tokio::time::sleep(Duration::from_millis(100)).await;
        Err(self.classify_start(""))
    }

    fn classify_start(&self, said: &str) -> Failure {
        let stderr = self.stderr_text();
        let resuming = self.config.session_id.is_some();
        if resuming && (no_session(said) || no_session(&stderr)) {
            return Failure::NoSession;
        }
        classify(said)
            .or_else(|| classify(&stderr))
            .unwrap_or(Failure::Failed)
    }

    fn stderr_text(&self) -> String {
        self.stderr
            .lock()
            .map(|tail| String::from_utf8_lossy(&tail).into_owned())
            .unwrap_or_default()
    }

    async fn open(&mut self, lines: &mut mpsc::Receiver<Value>) -> Result<(), Failure> {
        let client = json!({"name": env!("CARGO_PKG_NAME"), "version": env!("CARGO_PKG_VERSION")});
        let params = json!({"clientInfo": client, "capabilities": {"experimentalApi": true}});
        self.call(lines, "initialize", params).await?;
        self.write(json!({"method": "initialized"}));

        let mut params = json!({
            "approvalPolicy": "never",
            "sandbox": "danger-full-access",
            "cwd": self.config.cwd,
        });
        if let Some(model) = &self.config.model {
            params["model"] = json!(model);
        }
        let method = match &self.config.session_id {
            Some(id) => {
                params["threadId"] = json!(id);
                // 지난 작업들은 받지 않는다. 긴 대화면 답 한 줄이 한도를 넘는다.
                params["excludeTurns"] = json!(true);
                match &self.config.cut {
                    // 분기: 원본은 그대로 두고, 이 턴까지만 담은 새 대화를 만든다.
                    Some(turn) if self.config.fork => {
                        params["lastTurnId"] = json!(turn);
                        "thread/fork"
                    }
                    _ => "thread/resume",
                }
            }
            None => "thread/start",
        };
        let result = self.call(lines, method, params).await?;
        self.thread = word(&result["thread"]["id"]).ok_or(Failure::Failed)?;
        self.rollout = word(&result["thread"]["path"]).map(PathBuf::from);
        self.model = word(&result["model"]);
        // 이번에 수준을 따로 정하면 대화의 이전 값은 맞지 않는다.
        if self.config.effort.is_none() {
            self.effort = word(&result["reasoningEffort"]);
        }
        self.fresh = self.config.session_id.is_none();
        self.emit(Event::Session(self.thread.clone()));
        Ok(())
    }

    async fn run(
        mut self,
        child: Child,
        reaper: proc::Reaper,
        mut lines: mpsc::Receiver<Value>,
        mut commands: mpsc::UnboundedReceiver<Command>,
    ) {
        // 선언한 반대 순서로 버려지므로 reaper가 child보다 먼저다.
        let mut child = child;
        let mut reaper = reaper;
        let mut exited: Option<Instant> = None;
        let closed = loop {
            let turn = self.turn.as_ref();
            let timer = [
                turn.and_then(|t| t.deadline),
                turn.and_then(|t| t.retry),
                exited,
            ]
            .into_iter()
            .flatten()
            .min();
            tokio::select! {
                biased;
                command = commands.recv() => match command {
                    Some(Command::Send(text)) => self.send(text),
                    Some(Command::Interrupt) => self.interrupt(),
                    // 관리자는 codex에 압축을 보내지 않는다. 자동 압축은 `contextCompaction` 항목으로 알린다.
                    Some(Command::Compact) => {}
                    Some(Command::Close) | None => break true,
                },
                message = lines.recv() => match message {
                    Some(message) => self.receive(message).await,
                    None => break false,
                },
                _ = child.wait(), if exited.is_none() => exited = Some(Instant::now() + DRAIN),
                _ = sleep_until(timer.unwrap_or_else(Instant::now)), if timer.is_some() => {
                    let now = Instant::now();
                    if exited.is_some_and(|at| at <= now) {
                        break false;
                    }
                    let Some(turn) = &self.turn else { continue };
                    if turn.deadline.is_some_and(|at| at <= now) {
                        break false;
                    }
                    if turn.retry.is_some_and(|at| at <= now) {
                        self.send_interrupt();
                    }
                }
            }
        };

        // 죽은 까닭을 가릴 stderr를 마저 읽을 틈을 준다.
        if !closed {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        proc::kill_all(reaper.group, &reaper.marker).await;
        reaper.disarm();
        let _ = child.wait().await;
        if let Some(mut turn) = self.turn.take() {
            let stopped = closed || turn.deadline.is_some();
            let done = match turn.cleaning.take() {
                Some((_, done)) => *done,
                None => {
                    let error = (!stopped).then(|| {
                        classify(&turn.errors)
                            .or_else(|| classify(&self.stderr_text()))
                            .unwrap_or(Failure::Failed)
                    });
                    self.done(&mut turn, false, stopped, error).await
                }
            };
            self.emit(Event::Done(Box::new(done)));
        }
    }

    fn send(&mut self, text: String) {
        match &mut self.turn {
            None => self.start_turn(vec![text]),
            // 멈추는 중이거나 앞서 밀린 말이 있으면 다음 작업이다.
            Some(turn) if turn.deadline.is_some() || !self.queued.is_empty() => {
                self.queued.push_back(text)
            }
            Some(turn) => match turn.id.clone() {
                Some(id) => self.steer(&id, text),
                None => turn.waiting.push(text),
            },
        }
    }

    fn steer(&mut self, turn_id: &str, text: String) {
        let client_id = format!("steer-{}", self.next_id + 1);
        let params = json!({
            "threadId": self.thread,
            "expectedTurnId": turn_id,
            "input": text_input(std::slice::from_ref(&text)),
            "clientUserMessageId": client_id,
        });
        self.unread.insert(client_id);
        let id = self.request("turn/steer", params);
        self.steers.insert(id, text);
    }

    fn new_turn(&self) -> Turn {
        Turn {
            model: self.model.clone(),
            offset: self
                .rollout
                .as_ref()
                .and_then(|p| std::fs::metadata(p).ok())
                .map_or(0, |m| m.len()),
            ..Turn::default()
        }
    }

    fn start_turn(&mut self, mut texts: Vec<String>) {
        if self.fresh
            && let Some(first) = texts.first_mut()
        {
            first.insert_str(0, &preamble(self.config.prompt.as_deref()));
        }
        if std::mem::take(&mut self.cancelled)
            && let Some(first) = texts.first_mut()
        {
            first.insert_str(0, CANCELLED);
        }
        self.unread.clear();
        let mut params = json!({"threadId": self.thread, "input": text_input(&texts)});
        if let Some(model) = &self.config.model {
            params["model"] = json!(model);
        }
        if let Some(effort) = &self.config.effort {
            params["effort"] = json!(effort);
        }
        let mut turn = self.new_turn();
        turn.guard = std::mem::take(&mut self.stopped_last);
        self.emit(Event::TurnStarted);
        turn.start_request = Some(self.request("turn/start", params));
        self.turn = Some(turn);
    }

    /// 멈춘 뒤에는 그 전에 보낸 어떤 말도 실행되지 않아야 한다.
    fn interrupt(&mut self) {
        self.queued.clear();
        self.steers.clear();
        self.cancelled |= !self.unread.is_empty();
        self.unread.clear();
        let Some(turn) = &mut self.turn else {
            // 아직 알려지지 않은 남은 말의 작업이 시작되면 끈다.
            self.stopped_last = true;
            return;
        };
        turn.waiting.clear();
        if turn.deadline.is_none() {
            turn.deadline = Some(Instant::now() + STOP_TIMEOUT);
            self.send_interrupt();
        }
    }

    /// 작업 번호를 아직 모르면 알게 될 때 보낸다.
    fn send_interrupt(&mut self) {
        let Some(turn) = &mut self.turn else { return };
        turn.retry = None;
        if turn.cleaning.is_some() {
            return;
        }
        let Some(id) = turn.id.clone() else { return };
        turn.retry = Some(Instant::now() + STOP_RETRY);
        let params = json!({"threadId": self.thread, "turnId": id});
        self.request("turn/interrupt", params);
    }

    fn learned_turn(&mut self, id: String) {
        let Some(turn) = &mut self.turn else { return };
        if turn.id.is_some() {
            return;
        }
        turn.id = Some(id.clone());
        self.fresh = false;
        if turn.deadline.is_some() {
            self.send_interrupt();
            return;
        }
        for text in std::mem::take(&mut turn.waiting) {
            self.steer(&id, text);
        }
    }

    /// 남은 말로 서버가 스스로 시작한 작업을 끄고 그 명령을 정리한다. 정리 요청의 번호를 돌려준다.
    fn suppress(&mut self, turn_id: String) -> u64 {
        let params = json!({"threadId": self.thread, "turnId": turn_id});
        self.request("turn/interrupt", params);
        self.ignored = Some(turn_id);
        self.request("thread/backgroundTerminals/clean", json!({"threadId": self.thread}))
    }

    fn turn_started(&mut self, id: String) {
        let Some(turn) = &mut self.turn else {
            if self.stopped_last {
                self.suppress(id);
            } else {
                let mut turn = self.new_turn();
                turn.id = Some(id);
                self.emit(Event::TurnStarted);
                self.turn = Some(turn);
            }
            return;
        };
        let foreign = turn.id.as_ref().is_some_and(|ours| *ours != id);
        if turn.cleaning.is_some() {
            if foreign {
                // 새로 보낸 정리가 끝난 뒤에 Done을 낸다.
                let clean = self.suppress(id);
                if let Some((wanted, _)) = self.turn.as_mut().and_then(|t| t.cleaning.as_mut()) {
                    *wanted = clean;
                }
            }
        } else if turn.guard && turn.id.is_none() && turn.start_request.is_some() {
            // 내 작업인지 시작 답을 보고 가린다.
            turn.early.push(id);
        } else if foreign && (turn.guard || turn.deadline.is_some()) {
            self.suppress(id);
        } else {
            self.learned_turn(id);
        }
    }

    async fn receive(&mut self, message: Value) {
        let id = message["id"].as_u64();
        match message["method"].as_str() {
            Some(method) if message["id"].is_null() => {
                self.notification(method, &message["params"]).await
            }
            Some(_) => self.answer(&message),
            None => {
                if let Some(id) = id {
                    self.response(id, &message).await;
                }
            }
        }
    }

    async fn response(&mut self, id: u64, message: &Value) {
        let error = message.get("error");
        if let Some(text) = self.steers.remove(&id) {
            // 그사이 작업이 끝났거나 끼워 넣을 수 없는 작업이면 다음 작업으로 돌린다.
            if error.is_some() {
                self.unread.remove(&format!("steer-{id}"));
                self.queued.push_back(text);
                self.next_turn();
            }
            return;
        }
        let Some(turn) = &mut self.turn else { return };
        if turn
            .cleaning
            .as_ref()
            .is_some_and(|(wanted, _)| *wanted == id)
        {
            if let Some((_, done)) = turn.cleaning.take() {
                self.finish(*done, true);
            }
            return;
        }
        if turn.start_request != Some(id) {
            return;
        }
        turn.start_request = None;
        let early = std::mem::take(&mut turn.early);
        match error {
            None => {
                if let Some(id) = word(&message["result"]["turn"]["id"]) {
                    self.learned_turn(id.clone());
                    for other in early.into_iter().filter(|e| *e != id) {
                        self.suppress(other);
                    }
                }
            }
            Some(error) => {
                for other in early {
                    self.suppress(other);
                }
                let said = error.to_string();
                let failure = if no_session(&said) {
                    Failure::NoSession
                } else {
                    classify(&said).unwrap_or(Failure::Failed)
                };
                let Some(mut turn) = self.turn.take() else {
                    return;
                };
                let stopped = turn.deadline.is_some();
                turn.waiting
                    .drain(..)
                    .for_each(|t| self.queued.push_back(t));
                let done = self.done(&mut turn, false, stopped, Some(failure)).await;
                self.finish(done, stopped);
            }
        }
    }

    async fn notification(&mut self, method: &str, params: &Value) {
        // 하위 에이전트의 대화에서 온 알림은 보지 않는다.
        if params["threadId"]
            .as_str()
            .is_some_and(|id| id != self.thread)
        {
            return;
        }
        match method {
            "thread/settings/updated" => {
                let settings = &params["threadSettings"];
                self.model = word(&settings["model"]).or(self.model.take());
                self.effort = word(&settings["effort"]).or(self.effort.take());
                return;
            }
            "turn/started" => {
                if let Some(id) = word(&params["turn"]["id"]) {
                    self.turn_started(id);
                }
                return;
            }
            _ => {}
        }
        let turn_id = params["turnId"].as_str().or(params["turn"]["id"].as_str());
        if turn_id.is_some() && turn_id == self.ignored.as_deref() {
            return;
        }
        let Some(turn) = &mut self.turn else { return };
        if turn.cleaning.is_some() || turn_id.is_some_and(|id| turn.id.as_deref() != Some(id)) {
            return;
        }
        match method {
            "item/started" => {
                if let Some(client_id) = params["item"]["clientId"].as_str() {
                    self.unread.remove(client_id);
                }
                let status = match params["item"]["type"].as_str().unwrap_or("") {
                    "userMessage" | "hookPrompt" | "functionCallOutput" => return,
                    "agentMessage" => "답변 쓰는 중",
                    "reasoning" => "생각 중",
                    "plan" => "계획 정리하는 중",
                    "commandExecution" => "명령 실행 중",
                    "fileChange" => "파일 고치는 중",
                    "mcpToolCall" | "dynamicToolCall" => "도구 사용 중",
                    "collabAgentToolCall" | "subAgentActivity" => "하위 작업 맡기는 중",
                    "webSearch" => "웹 찾아보는 중",
                    "contextCompaction" => "대화 정리하는 중",
                    _ => "작업 중",
                };
                if turn.status != status {
                    turn.status = status;
                    self.emit(Event::Status(status.into()));
                }
            }
            "item/agentMessage/delta" => {
                if let (Some(item), Some(delta)) =
                    (params["itemId"].as_str(), params["delta"].as_str())
                    && let Some(piece) = stream(turn, item, delta)
                {
                    self.emit(Event::Text(piece));
                }
            }
            "item/completed" => {
                let item = &params["item"];
                if item["type"] == "contextCompaction" {
                    // `turn`이 self.turn을 빌리고 있어 `emit` 대신 채널에 직접 보낸다.
                    let _ = self.events.send(Event::Compacted);
                }
                if item["type"] == "agentMessage"
                    && let Some(text) = item["text"].as_str()
                {
                    let text: String = text.chars().take(MAX_TEXT).collect();
                    let id = item["id"].as_str().unwrap_or("");
                    // 조각 없이 온 답도 흘려보낸다.
                    let piece = (turn.item.as_deref() != Some(id))
                        .then(|| stream(turn, id, &text))
                        .flatten();
                    turn.last_message = Some(text);
                    if let Some(piece) = piece {
                        self.emit(Event::Text(piece));
                    }
                }
            }
            "thread/tokenUsage/updated" => {
                let usage = &params["tokenUsage"];
                let total = usage["total"]["totalTokens"].as_u64();
                if total.is_some() && total == self.total {
                    return;
                }
                self.total = total;
                turn.context = usage["last"]["inputTokens"].as_u64().or(turn.context);
                turn.window = usage["modelContextWindow"].as_u64().or(turn.window);
                if let Some(n) = usage["last"]["reasoningOutputTokens"].as_u64() {
                    turn.thinking = Some(turn.thinking.unwrap_or(0).saturating_add(n));
                }
            }
            "model/rerouted" => turn.model = word(&params["toModel"]).or(turn.model.take()),
            "error" => note_error(turn, &params["error"]),
            "turn/completed" => {
                let status = params["turn"]["status"].as_str().unwrap_or("");
                note_error(turn, &params["turn"]["error"]);
                let ok = status == "completed";
                let interrupting = turn.deadline.is_some();
                let stopped = !ok && (interrupting || status == "interrupted");
                let error = (!ok && !stopped).then(|| {
                    turn.info
                        .or_else(|| classify(&turn.errors))
                        .unwrap_or(Failure::Failed)
                });
                let Some(mut turn) = self.turn.take() else {
                    return;
                };
                let done = self.done(&mut turn, ok, stopped, error).await;
                if interrupting {
                    // interrupt는 돌고 있는 명령을 죽이지 않는다. 정리가 끝난 뒤에 Done을 낸다.
                    let params = json!({"threadId": self.thread});
                    let id = self.request("thread/backgroundTerminals/clean", params);
                    turn.cleaning = Some((id, Box::new(done)));
                    turn.retry = None;
                    self.turn = Some(turn);
                } else {
                    self.finish(done, false);
                }
            }
            _ => {}
        }
    }

    async fn done(&self, turn: &mut Turn, ok: bool, stopped: bool, error: Option<Failure>) -> Done {
        let mut model = turn.model.clone();
        let mut effort = self.effort.clone();
        if let (Some(path), Some(id)) = (self.rollout.clone(), turn.id.clone()) {
            let offset = turn.offset;
            let found = tokio::task::spawn_blocking(move || turn_context(&path, offset, &id));
            if let Ok(Some((m, e))) = found.await {
                model = m.or(model);
                effort = e;
            }
        }
        let text = match (&turn.last_message, ok) {
            (Some(message), true) => message.clone(),
            _ => std::mem::take(&mut turn.streamed),
        };
        Done {
            ok,
            text,
            stopped,
            error,
            model,
            effort,
            thinking: turn.thinking,
            context: turn.context,
            window: turn.window,
            cursor: turn.id.clone().filter(|_| ok),
        }
    }

    /// `halted`: 멈추는 중에 끝났다. 정상으로 끝났어도 남은 말이 저절로 시작될 수 있다.
    fn finish(&mut self, done: Done, halted: bool) {
        self.turn = None;
        self.stopped_last = done.stopped || halted;
        self.emit(Event::Done(Box::new(done)));
        self.next_turn();
    }

    fn next_turn(&mut self) {
        if self.turn.is_none() && !self.queued.is_empty() {
            let texts = self.queued.drain(..).collect();
            self.start_turn(texts);
        }
    }

    /// 서버가 보낸 요청. 전체 권한으로 돌리므로 승인은 하고, 사람에게 물을 것은 거절한다.
    fn answer(&self, message: &Value) {
        let params = &message["params"];
        let result = match message["method"].as_str().unwrap_or("") {
            "item/commandExecution/requestApproval" | "item/fileChange/requestApproval" => {
                json!({"decision": "accept"})
            }
            "execCommandApproval" | "applyPatchApproval" => json!({"decision": "approved"}),
            "item/permissions/requestApproval" => json!({"permissions": params["permissions"]}),
            "item/tool/requestUserInput" => json!({"answers": {}}),
            "mcpServer/elicitation/request" => json!({"action": "decline"}),
            "item/tool/call" => json!({"success": false, "contentItems": []}),
            _ => {
                let error = json!({"code": -32601, "message": "unsupported"});
                self.write(json!({"id": message["id"], "error": error}));
                return;
            }
        };
        self.write(json!({"id": message["id"], "result": result}));
    }
}

/// 답의 조각을 모으고 내보낼 것을 돌려준다. 다른 말이 시작되면 빈 줄로 나눈다.
fn stream(turn: &mut Turn, item: &str, delta: &str) -> Option<String> {
    let mut piece = String::new();
    if turn.item.as_deref() != Some(item) {
        if !turn.streamed.is_empty() {
            piece.push_str("\n\n");
        }
        turn.item = Some(item.to_owned());
    }
    piece.push_str(delta);
    let piece: String = piece.chars().take(MAX_TEXT - turn.streamed_chars).collect();
    turn.streamed_chars += piece.chars().count();
    turn.streamed.push_str(&piece);
    (!piece.is_empty()).then_some(piece)
}

fn note_error(turn: &mut Turn, error: &Value) {
    if let Some(message) = error["message"].as_str() {
        turn.errors.extend(message.chars().take(4000));
        turn.errors.push('\n');
        if turn.errors.len() > 16_000 {
            turn.errors = message.chars().take(4000).collect();
        }
    }
    let info = &error["codexErrorInfo"];
    let status = info
        .as_object()
        .and_then(|o| o.values().next())
        .and_then(|v| v["httpStatusCode"].as_u64());
    let found = match info.as_str() {
        Some("unauthorized") => Some(Failure::Login),
        Some(kind) if kind.ends_with("LimitExceeded") || kind == "sessionBudgetExceeded" => {
            Some(Failure::Limit)
        }
        _ => match status {
            Some(401) => Some(Failure::Login),
            Some(429) => Some(Failure::Limit),
            _ => None,
        },
    };
    turn.info = found.or(turn.info);
}

/// 이번 작업의 turn_context에 적힌 (모델, 추론 수준).
fn turn_context(
    path: &Path,
    offset: u64,
    turn_id: &str,
) -> Option<(Option<String>, Option<String>)> {
    let mut file = std::fs::File::open(path).ok()?;
    let size = file.metadata().ok()?.len();
    let start = offset.min(size).max(size.saturating_sub(MAX_SCAN));
    file.seek(SeekFrom::Start(start)).ok()?;
    let mut reader = std::io::BufReader::new(file.take(MAX_SCAN));
    let mut line = Vec::new();
    let mut found = None;
    loop {
        line.clear();
        let n = reader
            .by_ref()
            .take(MAX_LINE as u64)
            .read_until(b'\n', &mut line);
        if !matches!(n, Ok(1..)) {
            return found;
        }
        // 긴 줄의 뒷부분이나 깨진 줄은 JSON이 아니라 저절로 걸러진다.
        let Ok(record) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let payload = &record["payload"];
        if record["type"] == "turn_context" && payload["turn_id"] == turn_id {
            found = Some((word(&payload["model"]), word(&payload["effort"])));
        }
    }
}

/// 이어 갈 대화가 없을 때 CLI가 내는 문구.
fn no_session(said: &str) -> bool {
    let said = said.to_lowercase();
    [
        "no conversation found",
        "session not found",
        "no rollout found",
        "no session found",
        "thread not found",
        "invalid thread id",
    ]
    .iter()
    .any(|mark| said.contains(mark))
}

/// 로그인이나 한도 문제인지 가린다.
fn classify(said: &str) -> Option<Failure> {
    let said = said.to_lowercase();
    let has = |marks: &[&str]| marks.iter().any(|m| said.contains(m));
    let code = |n: &str| {
        said.split(|c: char| !(c.is_alphanumeric() || c == '_'))
            .any(|w| w == n)
    };
    let login = [
        "not logged in",
        "not logged-in",
        "not loggedin",
        "not signed in",
        "not signed-in",
        "please login",
        "please log in",
        "please run login",
        "please run /login",
        "codex login",
        "/login",
        "unauthorized",
        "authentication failed",
        "authentication error",
        "authentication required",
        "authentication_failed",
        "authentication_error",
        "invalid api key",
        "token expired",
        "token has expired",
        "session expired",
        "session has expired",
    ];
    if has(&login) || code("401") {
        return Some(Failure::Login);
    }
    let limit = [
        "usage limit",
        "usage_limit",
        "usage-limit",
        "rate limit",
        "rate_limit",
        "rate-limit",
        "session limit",
        "weekly limit",
        "limit reached",
        "too many requests",
        "quota",
        "out of credits",
        "credit balance",
    ];
    let hit = said.match_indices("hit your").any(|(at, mark)| {
        said[at + mark.len()..]
            .chars()
            .take(35)
            .collect::<String>()
            .contains("limit")
    });
    (has(&limit) || hit || code("429")).then_some(Failure::Limit)
}

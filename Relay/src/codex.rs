//! The codex adapter. Exchanges JSON-RPC lines over stdio with `codex app-server`.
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
use crate::work::{self, WorkKind, WorkUpdate};

/// Prepended to the next task when it stopped before an inserted message was processed. codex keeps that message in the conversation.
const CANCELLED: &str =
    "[안내] 방금 중단하기 전에 덧붙인 말은 취소되었습니다. 다시 요청하지 않으면 하지 마세요.\n\n";

/// The time to wait for the start (initialization, opening the conversation).
const START_TIMEOUT: Duration = Duration::from_secs(60);
/// The time to wait for a stop to finish. If exceeded, the process is killed.
const STOP_TIMEOUT: Duration = Duration::from_secs(15);
/// The interval for resending the stop request when it did not take effect.
const STOP_RETRY: Duration = Duration::from_secs(2);
/// The time to wait for the remaining output after the CLI ends.
const DRAIN: Duration = Duration::from_secs(2);
const MAX_STDERR: usize = 16 * 1024;
const MAX_SCAN: u64 = 64 * 1024 * 1024;

type Stderr = Arc<Mutex<Vec<u8>>>;

pub async fn start(config: Config) -> Result<Handle, Failure> {
    // Side questions are not supported because there is no way to turn off tools. A fork needs a turn number so that it can cut at that position.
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
    if let Some(send) = &config.send {
        send.environment(&mut command);
        // Codex's MCP subprocesses use an explicit environment allowlist.
        for (key, value) in [
            ("AIRIS_CONVERSATION_ID", send.conversation_id.to_string()),
            ("AIRIS_RELAY_URL", send.url.clone()),
        ] {
            command.arg("-c").arg(format!("mcp_servers.delegate.env.{key}={}", serde_json::to_string(&value).unwrap()));
        }
    }
    let mut child = command.spawn().map_err(|_| Failure::Failed)?;
    let group = child.id().ok_or(Failure::Failed)? as i32;
    let mut reaper = proc::Reaper::new(group, &marker);
    let (Some(mut stdin), Some(stdout), Some(stderr)) =
        (child.stdin.take(), child.stdout.take(), child.stderr.take())
    else {
        return Err(Failure::Failed);
    };

    // Runs writing separately, so that reading does not stop even if output backs up.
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

/// Splits into lines and passes on only JSON objects. Lines over `MAX_LINE` are discarded in full.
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

/// A task in progress.
#[derive(Default)]
struct Turn {
    /// None until the server reports it.
    id: Option<String>,
    start_request: Option<u64>,
    /// A message that arrived before the number was known.
    waiting: Vec<String>,
    /// The deadline after receiving `Interrupt`.
    deadline: Option<Instant>,
    retry: Option<Instant>,
    /// The task has ended and waits for the reply to the cleanup of leftover commands.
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
    /// The context window size reported by `thread/tokenUsage/updated`.
    window: Option<u64>,
    /// The size of the session file when the task started.
    offset: u64,
    /// The first task started after stopping. Messages from the remaining messages' tasks may arrive mixed in.
    guard: bool,
    /// When `guard` is set, a task number known before the start reply.
    early: Vec<String>,
    /// Work items that have started and not yet completed, by item id.
    work_open: HashMap<String, WorkUpdate>,
    /// The number of work items in this task (the next item's index).
    work_count: u64,
}

struct Session {
    config: Config,
    input: mpsc::UnboundedSender<String>,
    events: mpsc::UnboundedSender<Event>,
    stderr: Stderr,
    next_id: u64,
    thread: String,
    rollout: Option<PathBuf>,
    /// The model and reasoning level reported by the server.
    model: Option<String>,
    effort: Option<String>,
    /// Since this is a new conversation, the guidance must be attached to the first task.
    fresh: bool,
    turn: Option<Turn>,
    /// An insertion waiting for a reply.
    steers: HashMap<u64, String>,
    /// The number of a message that was inserted but has not yet entered a task.
    unread: HashSet<String>,
    /// A cancellation notice must be attached to the next task.
    cancelled: bool,
    /// A message that will become the next task.
    queued: VecDeque<String>,
    stopped_last: bool,
    /// A task the server started on its own after stopping, which was stopped right away.
    ignored: Option<String>,
    /// The last cumulative tokens seen. The same notification is not added twice.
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

    /// One request during startup. Notifications in between are discarded.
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
        // The process has ended. Waits briefly for stderr to finish being read.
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
                // Past tasks are not loaded. In a long conversation one line of the answer would exceed the limit.
                params["excludeTurns"] = json!(true);
                match &self.config.cut {
                    // Fork: the source is left as-is, and a new conversation is created containing only up to this turn.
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
        // If the level is set separately this time, the conversation's previous value no longer matches.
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
        // Dropped in the reverse order of declaration, so the reaper comes before the child.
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
                    // The manager does not send compaction to codex. Automatic compaction is reported as a `contextCompaction` item.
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

        // Gives time to finish reading the stderr that would explain the death.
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
            // If stopping or earlier-queued messages exist, this is the next task.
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
        if !self.fresh && self.config.send.is_some() && let Some(first) = texts.first_mut() {
            first.insert_str(0, &format!("{}\n\n", crate::adapter::SEND_GUIDANCE));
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

    /// After stopping, no message sent before it may run.
    fn interrupt(&mut self) {
        self.queued.clear();
        self.steers.clear();
        self.cancelled |= !self.unread.is_empty();
        self.unread.clear();
        let Some(turn) = &mut self.turn else {
            // If the task of a remaining message that is not yet known starts, kills it.
            self.stopped_last = true;
            return;
        };
        turn.waiting.clear();
        if turn.deadline.is_none() {
            turn.deadline = Some(Instant::now() + STOP_TIMEOUT);
            self.send_interrupt();
        }
    }

    /// If the task number is not yet known, it is sent when it becomes known.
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

    /// Kills the task the server started on its own with the remaining messages and cleans up its commands. Returns the number of the cleanup request.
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
                // Emits Done after the newly sent cleanup has finished.
                let clean = self.suppress(id);
                if let Some((wanted, _)) = self.turn.as_mut().and_then(|t| t.cleaning.as_mut()) {
                    *wanted = clean;
                }
            }
        } else if turn.guard && turn.id.is_none() && turn.start_request.is_some() {
            // Determines whether a task is ours by looking at the start reply.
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
            // If the task has ended in the meantime, or it is a task that cannot take insertions, it is handed to the next task.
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
        // Notifications from a sub-agent's conversation are ignored.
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
                if let Some(update) = codex_call(turn.work_count, &params["item"]) {
                    turn.work_count += 1;
                    let _ = self.events.send(Event::Work(Box::new(update.clone())));
                    if let Some(id) = params["item"]["id"].as_str() {
                        turn.work_open.insert(id.to_string(), update);
                    }
                }
                let status = match params["item"]["type"].as_str().unwrap_or("") {
                    "userMessage" | "hookPrompt" | "functionCallOutput" => return,
                    "agentMessage" => "Writing reply",
                    "reasoning" => "Thinking",
                    "plan" => "Planning",
                    "commandExecution" => "Running command",
                    "fileChange" => "Editing files",
                    "mcpToolCall" | "dynamicToolCall" => "Using a tool",
                    "collabAgentToolCall" | "subAgentActivity" => "Delegating subtask",
                    "webSearch" => "Searching the web",
                    "contextCompaction" => "Compacting conversation",
                    _ => "Working",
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
                if item["type"] == "fileChange" {
                    for update in codex_changes(turn.work_count, item) {
                        turn.work_count += 1;
                        let _ = self.events.send(Event::Work(Box::new(update)));
                    }
                } else if let Some(id) = item["id"].as_str()
                    && let Some(mut update) = turn.work_open.remove(id).or_else(|| {
                        let update = codex_call(turn.work_count, item)?;
                        turn.work_count += 1;
                        Some(update)
                    })
                {
                    codex_finish(&mut update, item);
                    let _ = self.events.send(Event::Work(Box::new(update)));
                }
                if item["type"] == "contextCompaction" {
                    // `turn` is borrowing self.turn, so it sends directly to the channel instead of `emit`.
                    let _ = self.events.send(Event::Compacted);
                }
                if item["type"] == "agentMessage"
                    && let Some(text) = item["text"].as_str()
                {
                    let text: String = text.chars().take(MAX_TEXT).collect();
                    let id = item["id"].as_str().unwrap_or("");
                    // Even an answer that arrives without fragments is passed on.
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
                    // interrupt does not kill a running command. Emits Done after the cleanup has finished.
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
        // Every message of the turn is the reply, not only the last one: what was said before a tool call stays.
        let text = match (&turn.last_message, ok) {
            (Some(message), true) if turn.streamed.is_empty() => message.clone(),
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

    /// `halted`: ended while stopping. Even if it ended normally, remaining messages may start on their own.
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

    /// A request sent by the server. It runs with full permissions, so it approves, and rejects anything that would need to ask a person.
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

/// The work item for a tool-like item when it starts. Messages and reasoning are not work items.
fn codex_call(index: u64, item: &Value) -> Option<WorkUpdate> {
    match item["type"].as_str()? {
        "commandExecution" => {
            let command = work::unwrap_shell(&word(&item["command"]).unwrap_or_default());
            let mut update = WorkUpdate::new(index, WorkKind::Command, &command);
            update.hidden = work::hidden_command(&command);
            update.detail.command = Some(work::clip(&command, work::COMMAND_BYTES, 0));
            Some(update)
        }
        "mcpToolCall" => {
            let title = match (word(&item["server"]), word(&item["tool"])) {
                (Some(server), Some(tool)) => format!("{server}: {tool}"),
                (_, tool) => tool.unwrap_or_else(|| "MCP tool".into()),
            };
            Some(WorkUpdate::new(index, WorkKind::Mcp, &title))
        }
        "dynamicToolCall" => Some(WorkUpdate::new(index, WorkKind::Other, &word(&item["tool"]).unwrap_or_else(|| "Tool".into()))),
        "collabAgentToolCall" => {
            let title = word(&item["tool"]).map_or_else(|| "Subagent".into(), |tool| format!("Subagent: {tool}"));
            Some(WorkUpdate::new(index, WorkKind::Agent, &title))
        }
        "webSearch" => {
            let title = word(&item["query"]).map_or_else(|| "Search the web".into(), |q| format!("Search: {q}"));
            Some(WorkUpdate::new(index, WorkKind::Web, &title))
        }
        _ => None,
    }
}

/// Fills in the result of a work item when it completes. `ok` is known from the status, or from the exit code.
fn codex_finish(update: &mut WorkUpdate, item: &Value) {
    update.ok = match item["status"].as_str() {
        Some("completed") => Some(true),
        Some("failed" | "declined") => Some(false),
        _ => item["exitCode"].as_i64().map(|code| code == 0),
    };
    let output = match update.kind {
        WorkKind::Command => word(&item["aggregatedOutput"]),
        WorkKind::Mcp | WorkKind::Other => match &item["result"] {
            Value::Null => None,
            Value::String(text) => Some(text.clone()),
            value => Some(if value.is_array() { work::result_text(value) } else { value.to_string() }),
        },
        _ => None,
    };
    if let Some(output) = output.filter(|o| !o.is_empty()) {
        update.detail.output = Some(work::clip(&output, work::OUTPUT_HEAD, work::OUTPUT_TAIL));
    }
}

/// One work item per changed file of a `fileChange` item, with the diff Codex reports for it.
fn codex_changes(first: u64, item: &Value) -> Vec<WorkUpdate> {
    let ok = match item["status"].as_str() {
        Some("completed") => Some(true),
        Some("failed" | "declined") => Some(false),
        _ => None,
    };
    let mut updates = Vec::new();
    for (k, change) in item["changes"].as_array().into_iter().flatten().enumerate() {
        let path = word(&change["path"]).unwrap_or_default();
        let mut update = WorkUpdate::new(first + k as u64, WorkKind::Edit, &path).at_path(&path);
        let (diff, added, removed) = work::unified_diff(change["diff"].as_str().unwrap_or(""));
        update.ok = ok;
        update.added = Some(added);
        update.removed = Some(removed);
        update.detail.diff = Some(diff);
        updates.push(update);
    }
    updates
}

/// Collects fragments of the answer and returns what to emit. Splits with an empty line when another message starts.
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

/// The (model, reasoning level) written in this task's turn_context.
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
        // The tail of a long line or a broken line is filtered out automatically because it is not JSON.
        let Ok(record) = serde_json::from_slice::<Value>(&line) else {
            continue;
        };
        let payload = &record["payload"];
        if record["type"] == "turn_context" && payload["turn_id"] == turn_id {
            found = Some((word(&payload["model"]), word(&payload["effort"])));
        }
    }
}

/// The phrase the CLI emits when there is no conversation to continue.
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

/// Determines whether it is a login or limit problem.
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

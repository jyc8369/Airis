//! The claude adapter. Keeps `claude -p` running in stream-json mode and feeds in one message per line.
//!
//! Each message sent gets a uuid. Since the CLI reports via `command_lifecycle` when it picked up that message,
//! it can tell whether the message was inserted into the current task or becomes the next task. When stopping, `cancel_queued` is used to
//! also discard messages it has not yet picked up.
use crate::adapter::{AgentUpdate, Command, Config, Done, Event, Failure, Handle, MAX_LINE, MAX_TEXT};
use crate::proc;
use crate::work::{self, WorkKind, WorkUpdate};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Child;
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until, timeout};

/// If it does not finish within this time after being asked to stop, the process is killed.
const INTERRUPT_GRACE: Duration = Duration::from_secs(5);
/// The time to wait for the CLI to finish on its own when closed while idle.
const CLOSE_GRACE: Duration = Duration::from_secs(2);
/// The time to wait for the remaining output after the CLI ends.
const DRAIN_GRACE: Duration = Duration::from_secs(2);
const MAX_STDERR: usize = 16 * 1024;
/// The session file is read only this much from the end.
const MAX_SCAN: u64 = 64 * 1024 * 1024;

pub async fn start(config: Config) -> Result<Handle, Failure> {
    if config.session_id.as_deref().is_some_and(|id| !valid_id(id)) {
        return Err(Failure::NoSession);
    }
    if config.cut.as_deref().is_some_and(|c| !valid_id(c)) || (config.fork && config.session_id.is_none()) {
        return Err(Failure::Failed);
    }
    let mut cmd = tokio::process::Command::new(&config.bin);
    cmd.args([
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
    ])
    .args(["--permission-mode", "bypassPermissions"]);
    for (flag, value) in [
        ("--resume", &config.session_id),
        ("--model", &config.model),
        ("--effort", &config.effort),
        ("--resume-session-at", &config.cut),
    ] {
        if let Some(value) = value {
            cmd.args([flag, value]);
        }
    }
    if config.fork {
        // Takes over the source but receives a new conversation number. `--resume-session-at` takes it only up to that position.
        cmd.arg("--fork-session");
    }
    if config.ephemeral {
        // Side question: no tools, no MCP servers, no skills, and it writes no session file.
        cmd.args([
            "--no-session-persistence",
            "--tools",
            "",
            "--strict-mcp-config",
            "--disable-slash-commands",
        ]);
    }
    if let Some(prompt) = &config.prompt {
        cmd.args(["--append-system-prompt", prompt]);
    }
    let marker = proc::new_marker();
    proc::prepare(&mut cmd, &marker);
    if let Some(send) = &config.send {
        send.environment(&mut cmd);
    }
    cmd.current_dir(&config.cwd)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|_| Failure::Failed)?;
    let (Some(mut stdin), Some(stdout), Some(stderr), Some(pid)) = (
        child.stdin.take(),
        child.stdout.take(),
        child.stderr.take(),
        child.id(),
    ) else {
        return Err(Failure::Failed);
    };

    let (input, mut input_rx) = mpsc::unbounded_channel::<String>();
    tokio::spawn(async move {
        while let Some(line) = input_rx.recv().await {
            if stdin.write_all(line.as_bytes()).await.is_err() || stdin.flush().await.is_err() {
                break;
            }
        }
    });
    let (line_tx, lines) = mpsc::channel(64);
    tokio::spawn(read_lines(stdout, line_tx));
    let stderr = tokio::spawn(read_tail(stderr));

    let (commands, command_rx) = mpsc::unbounded_channel();
    let (events, event_rx) = mpsc::unbounded_channel();
    let effort_from = config
        .session_id
        .as_deref()
        .filter(|_| !config.fork && !config.ephemeral)
        .and_then(|id| session_file(&config.cwd, id))
        .and_then(|path| std::fs::metadata(&path).ok().map(|m| (path, m.len())));
    let reaper = proc::Reaper::new(pid as i32, &marker);
    let adapter = Adapter {
        resumed: config.session_id.is_some(),
        session: config.session_id,
        cwd: config.cwd,
        events,
        input: Some(input),
        turn: None,
        pending: HashSet::new(),
        agents: HashSet::new(),
        known: HashSet::new(),
        background: HashSet::new(),
        detached: HashSet::new(),
        tasks: HashMap::new(),
        open_work: HashMap::new(),
        work_seen: HashSet::new(),
        work_count: 0,
        lifecycle: false,
        stopping: None,
        held: Vec::new(),
        failed_start: None,
        succeeded: false,
        model: None,
        effort_from,
        requests: 0,
        cursor: None,
    };
    tokio::spawn(adapter.run(child, reaper, command_rx, lines, stderr));
    Ok(Handle {
        commands,
        events: event_rx,
    })
}

/// A task in progress.
#[derive(Default)]
struct Turn {
    /// Saw the CLI start this task.
    live: bool,
    text: String,
    chars: usize,
    status: &'static str,
    context: Option<u64>,
    /// CLI text used only to mask a failure.
    errors: String,
}

struct Stopping {
    request: String,
    answered: bool,
    deadline: Instant,
}

/// What to do with the process.
enum Next {
    Go,
    /// Kill it immediately.
    Kill,
}

struct Adapter {
    resumed: bool,
    session: Option<String>,
    cwd: PathBuf,
    events: mpsc::UnboundedSender<Event>,
    input: Option<mpsc::UnboundedSender<String>>,
    turn: Option<Turn>,
    /// The uuid of a message that was sent but that the CLI has not yet picked up.
    pending: HashSet<String>,
    /// Tool call numbers of sub-agents that have not yet ended.
    agents: HashSet<String>,
    /// All sub-agents started in this task. Used to tell whether a nested call has the correct parent.
    known: HashSet<String>,
    /// Sub-agents whose tool result only says they were launched. A task notification ends them.
    background: HashSet<String>,
    /// Background sub-agents and the ones they called. They outlive the turn.
    detached: HashSet<String>,
    /// CLI task number to (sub-agent number, title). A resumed agent keeps its task number but gets a new tool number.
    tasks: HashMap<String, (String, String)>,
    /// Top-level tool calls of this task that have not yet had a result. Their result is filled in when it arrives.
    open_work: HashMap<String, WorkUpdate>,
    /// Tool call numbers already recorded in this task, so a repeated block is not recorded twice.
    work_seen: HashSet<String>,
    /// The number of work items in this task (the next item's index).
    work_count: u64,
    /// The CLI emits `command_lifecycle`.
    lifecycle: bool,
    stopping: Option<Stopping>,
    /// Messages that arrived while stopping. Sent after everything has stopped.
    held: Vec<String>,
    /// A start failure the CLI reported before any message was received. Reported as the answer to the first message.
    failed_start: Option<Failure>,
    /// There was a successful task. If it later dies while idle, the reason is not masked by the old stderr.
    succeeded: bool,
    model: Option<String>,
    /// (Session file, size before this task.)
    effort_from: Option<(PathBuf, u64)>,
    requests: u64,
    /// The number of the last top-level assistant message in this task. If it ends normally, it becomes `Done::cursor`.
    cursor: Option<String>,
}

impl Adapter {
    async fn run(
        mut self,
        child: Child,
        reaper: proc::Reaper,
        mut commands: mpsc::UnboundedReceiver<Command>,
        mut lines: mpsc::Receiver<Vec<u8>>,
        stderr: tokio::task::JoinHandle<String>,
    ) {
        // Dropped in the reverse order of declaration, so the reaper comes before the child.
        let mut child = child;
        let mut reaper = reaper;
        let mut closing = false;
        let next = loop {
            let deadline = self.stopping.as_ref().map(|s| s.deadline);
            let next = tokio::select! {
                command = commands.recv() => match command {
                    Some(Command::Send(text)) => self.send(text),
                    Some(Command::Interrupt) => self.interrupt(),
                    Some(Command::Compact) => self.compact(),
                    Some(Command::Close) | None => {
                        closing = true;
                        Next::Kill
                    }
                },
                line = lines.recv() => match line {
                    Some(line) => self.line(&line),
                    None => break Next::Go,
                },
                _ = child.wait() => {
                    // Does not wait to the end, since a background command may be holding the output.
                    let _ = timeout(DRAIN_GRACE, async {
                        while let Some(line) = lines.recv().await {
                            self.line(&line);
                        }
                    })
                    .await;
                    break Next::Go;
                }
                _ = sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => Next::Kill,
            };
            if matches!(next, Next::Kill) {
                break next;
            }
        };

        if closing && self.turn.is_none() {
            self.input = None;
            let _ = timeout(CLOSE_GRACE, async {
                tokio::select! {
                    _ = child.wait() => {}
                    _ = async { while lines.recv().await.is_some() {} } => {}
                }
            })
            .await;
        }
        lines.close();
        proc::kill_all(reaper.group, &reaper.marker).await;
        reaper.disarm();
        let _ = timeout(DRAIN_GRACE, child.wait()).await;
        let stderr = timeout(DRAIN_GRACE, stderr)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();

        // If it ended because the start failed before a message was received, waits for the first message and reports the reason.
        if matches!(next, Next::Go) && !closing && !self.succeeded && self.turn.is_none() {
            let failure = self.failed_start.or_else(|| {
                let failure = self.classify("", &stderr);
                (failure != Failure::Failed).then_some(failure)
            });
            if let Some(failure) = failure {
                while let Some(command) = commands.recv().await {
                    match command {
                        // Compaction is also a task, so it must end with `Done`. Therefore it is handled the same way as a message.
                        Command::Send(_) | Command::Compact => {
                            self.open_turn();
                            self.failed_start = Some(failure);
                            break;
                        }
                        Command::Interrupt => {}
                        Command::Close => break,
                    }
                }
            }
        }
        if let Some(turn) = self.turn.take() {
            let stopped = self.stopping.is_some();
            let error = (!stopped && !closing).then(|| {
                self.failed_start
                    .unwrap_or_else(|| self.classify(&turn.errors, &stderr))
            });
            self.emit(Event::Done(Box::new(Done {
                stopped,
                error,
                text: turn.text,
                model: self.model.clone(),
                context: turn.context,
                ..Done::default()
            })));
        }
    }

    fn emit(&self, event: Event) {
        let _ = self.events.send(event);
    }

    fn open_turn(&mut self) {
        self.open_work.clear();
        self.work_seen.clear();
        self.work_count = 0;
        self.turn = Some(Turn::default());
        self.emit(Event::TurnStarted);
    }

    fn write(&self, value: Value) {
        if let Some(input) = &self.input {
            let _ = input.send(format!("{value}\n"));
        }
    }

    fn send(&mut self, text: String) -> Next {
        if let Some(failure) = self.failed_start {
            self.open_turn();
            self.failed_start = Some(failure);
            return Next::Kill;
        }
        if self.stopping.is_some() {
            self.held.push(text);
            return Next::Go;
        }
        if self.turn.is_none() {
            self.open_turn();
        }
        let id = new_uuid();
        self.write(
            json!({"type": "user", "uuid": id, "message": {"role": "user", "content": text}}),
        );
        self.pending.insert(id);
        Next::Go
    }

    fn interrupt(&mut self) -> Next {
        self.held.clear();
        if self.turn.is_none() || self.stopping.is_some() {
            return Next::Go;
        }
        self.requests += 1;
        let request = format!("airis-interrupt-{}-{}", std::process::id(), self.requests);
        self.write(json!({"type": "control_request", "request_id": request,
            "request": {"subtype": "interrupt", "cancel_queued": true}}));
        self.stopping = Some(Stopping {
            request,
            answered: false,
            deadline: Instant::now() + INTERRUPT_GRACE,
        });
        Next::Go
    }

    /// Once stopping has finished, sends the messages that arrived in the meantime.
    fn settle(&mut self) -> Next {
        if self.turn.is_some() || !self.stopping.as_ref().is_some_and(|s| s.answered) {
            return Next::Go;
        }
        self.stopping = None;
        for text in std::mem::take(&mut self.held) {
            if matches!(self.send(text), Next::Kill) {
                return Next::Kill;
            }
        }
        Next::Go
    }

    fn line(&mut self, raw: &[u8]) -> Next {
        let Ok(line) = serde_json::from_slice::<Value>(raw) else {
            return Next::Go;
        };
        let kind = line["type"].as_str().unwrap_or("");
        // The conversation number on a start-failure line is not used.
        if kind == "result" && line["startup_failure_reason"].is_string() {
            return self.startup_failure(&line);
        }
        if let Some(id) = line["session_id"].as_str()
            && valid_id(id)
            && self.session.as_deref() != Some(id)
        {
            self.session = Some(id.to_string());
            self.emit(Event::Session(id.to_string()));
        }
        match kind {
            "system" if line["subtype"] == "init" => {
                if let Some(model) = word(&line["model"]) {
                    self.model = Some(model);
                }
                // When background work finishes, a task the CLI starts on its own also counts as a task.
                if self.turn.is_none() {
                    self.open_turn();
                }
                if let Some(turn) = &mut self.turn {
                    turn.live = true;
                }
                self.status("Starting");
            }
            "command_lifecycle" => self.lifecycle(&line),
            "assistant" => self.assistant(&line),
            "user" => self.user(&line),
            "system" if line["subtype"] == "compact_boundary" => self.emit(Event::Compacted),
            "system" if line["subtype"] == "task_started" => self.task_started(&line),
            "system" if line["subtype"] == "task_updated" && line["patch"]["is_backgrounded"] == true => {
                if let Some((id, _)) = line["task_id"].as_str().and_then(|t| self.tasks.get(t)) {
                    self.detach(id.clone(), true);
                }
            }
            "system" if line["subtype"] == "task_notification" => {
                if let Some((id, _)) = line["task_id"].as_str().and_then(|t| self.tasks.get(t))
                    && self.background.contains(id)
                {
                    self.end_detached(id.clone(), line["status"] == "completed");
                }
            }
            "system" if line["subtype"] == "background_tasks_changed" => self.background_tasks(&line["tasks"]),
            "control_response" => return self.control_response(&line["response"]),
            "result" => return self.result(&line),
            _ => {}
        }
        Next::Go
    }

    fn startup_failure(&mut self, line: &Value) -> Next {
        let failure = if line["startup_failure_reason"] == "resume_target_not_found" {
            Failure::NoSession
        } else {
            self.classify(&error_words(line), "")
        };
        self.failed_start = Some(failure);
        self.pending.clear();
        if self.turn.is_some() {
            Next::Kill
        } else {
            Next::Go
        }
    }

    fn lifecycle(&mut self, line: &Value) {
        self.lifecycle = true;
        let id = line["command_uuid"].as_str().unwrap_or("");
        let state = line["state"].as_str().unwrap_or("");
        if state == "queued" || !self.pending.remove(id) {
            return;
        }
        let Some(turn) = &mut self.turn else {
            return;
        };
        if state == "started" || state == "completed" {
            turn.live = true;
        } else if !turn.live && self.pending.is_empty() && self.stopping.is_none() {
            // Discarded without running. No result will arrive.
            self.turn = None;
            self.emit(Event::Done(Box::new(Done {
                error: Some(Failure::Failed),
                ..Done::default()
            })));
        }
    }

    /// Compacts the conversation. Sends `/compact` to the CLI as a message; the end is reported with `Done` like a normal task.
    fn compact(&mut self) -> Next {
        let next = self.send("/compact".into());
        if matches!(next, Next::Go) {
            self.status("Compacting context");
        }
        next
    }

    fn status(&mut self, status: &'static str) {
        if let Some(turn) = &mut self.turn
            && turn.status != status
        {
            turn.status = status;
            self.emit(Event::Status(status.into()));
        }
    }

    fn assistant(&mut self, line: &Value) {
        if line["parent_tool_use_id"].is_null()
            && let Some(uuid) = line["uuid"].as_str().filter(|u| valid_id(u))
        {
            self.cursor = Some(uuid.to_string());
        }
        // A sub-agent's messages are not the answer. Its tool use is progress for that task, and Task/Agent calls inside it are
        // sub-tasks that task called (nested). Messages arrive with the tool number of the direct caller (parent_tool_use_id).
        if !line["parent_tool_use_id"].is_null() {
            let Some(parent) = line["parent_tool_use_id"].as_str().filter(|p| self.known.contains(*p)) else {
                return;
            };
            let parent = parent.to_string();
            for block in line["message"]["content"].as_array().into_iter().flatten() {
                if block["type"] != "tool_use" {
                    continue;
                }
                let name = block["name"].as_str().unwrap_or("");
                if is_agent_tool(name) {
                    self.start_agent(block, Some(parent.clone()));
                }
                let text = tool_status(name).to_string();
                self.emit(Event::Agent(AgentUpdate::Status { id: parent.clone(), text }));
            }
            return;
        }
        let message = &line["message"];
        let model = word(&message["model"]);
        let Some(turn) = &mut self.turn else {
            return;
        };
        if line["error"].is_string() || model.as_deref().is_some_and(|m| m.starts_with('<')) {
            // Notices the CLI generated are not the answer.
            note(&mut turn.errors, line["error"].as_str());
            for block in message["content"].as_array().into_iter().flatten() {
                note(&mut turn.errors, block["text"].as_str());
            }
            return;
        }
        if model.is_some() {
            self.model = model;
        }
        // The usage in the result is the sum of all calls, so the conversation size is taken from the usage of the last answer.
        if let Some(context) = input_tokens(&message["usage"]) {
            turn.context = Some(context);
        }
        for block in message["content"].as_array().into_iter().flatten() {
            match block["type"].as_str() {
                Some("tool_use") => {
                    let name = block["name"].as_str().unwrap_or("");
                    if is_agent_tool(name) {
                        self.start_agent(block, None);
                    }
                    self.start_work(block);
                    self.status(tool_status(name));
                }
                Some("thinking") => self.status("Thinking"),
                Some("text") => {
                    self.status("Writing reply");
                    self.text(block["text"].as_str().unwrap_or(""));
                }
                _ => {}
            }
        }
    }

    /// Records one top-level tool call as a work item. Calls made inside a sub-agent belong to that sub-agent, so they are not recorded here.
    fn start_work(&mut self, block: &Value) {
        let Some(id) = block["id"].as_str().filter(|id| !id.is_empty()) else {
            return;
        };
        if !self.work_seen.insert(id.into()) {
            return;
        }
        let update = work_call(self.work_count, block["name"].as_str().unwrap_or(""), &block["input"]);
        self.work_count += 1;
        self.open_work.insert(id.into(), update.clone());
        self.emit(Event::Work(Box::new(update)));
    }

    /// Reports the start of one sub-agent. The number is the tool call number; the title is the description given by the CLI.
    fn start_agent(&mut self, block: &Value, parent: Option<String>) {
        let Some(id) = block["id"].as_str().filter(|id| !id.is_empty()) else {
            return;
        };
        let input = &block["input"];
        let title = word(&input["description"])
            .or_else(|| word(&input["subagent_type"]))
            .unwrap_or_else(|| "Subtask".into());
        let model = word(&input["model"]);
        self.agents.insert(id.into());
        self.known.insert(id.into());
        let detached = parent.as_ref().is_some_and(|p| self.detached.contains(p));
        self.emit(Event::Agent(AgentUpdate::Started {
            id: id.into(),
            title,
            parent,
            model,
        }));
        if detached {
            self.detach(id.into(), false);
        }
    }

    /// Marks a sub-agent as outliving the turn. `background`: its tool result is not its end.
    fn detach(&mut self, id: String, background: bool) {
        if background {
            self.background.insert(id.clone());
        }
        self.detached.insert(id.clone());
        self.emit(Event::Agent(AgentUpdate::Detached { id }));
    }

    fn end_detached(&mut self, id: String, ok: bool) {
        if self.agents.remove(&id) {
            self.emit(Event::Agent(AgentUpdate::Ended { id, ok }));
        }
    }

    /// A sub-agent task started, or a finished one was resumed.
    fn task_started(&mut self, line: &Value) {
        let (Some(task), Some(tool)) = (line["task_id"].as_str(), line["tool_use_id"].as_str()) else {
            return;
        };
        if line["task_type"] != "local_agent" {
            return;
        }
        let backgrounded = line["is_backgrounded"] == true;
        let (id, title) = match self.tasks.get(task) {
            Some(known) => known.clone(),
            None => {
                let title = word(&line["description"]).unwrap_or_else(|| "Subtask".into());
                // A tool number not seen yet is an agent from an earlier process being resumed.
                if !self.known.contains(tool) && !backgrounded {
                    return;
                }
                (tool.to_string(), title)
            }
        };
        let resumed = self.tasks.insert(task.into(), (id.clone(), title.clone())).is_some();
        if resumed || !self.known.contains(&id) {
            self.agents.insert(id.clone());
            self.known.insert(id.clone());
            self.emit(Event::Agent(AgentUpdate::Started {
                id: id.clone(),
                title,
                parent: None,
                model: None,
            }));
        }
        if backgrounded {
            self.detach(id, true);
        }
    }

    /// The CLI's full list of background tasks. Ends agents whose notification did not come.
    fn background_tasks(&mut self, tasks: &Value) {
        let Some(tasks) = tasks.as_array() else {
            return;
        };
        let listed: HashSet<&str> = tasks.iter().filter_map(|t| t["task_id"].as_str()).collect();
        let mut gone: Vec<String> = self
            .tasks
            .iter()
            .filter(|(task, (id, _))| !listed.contains(task.as_str()) && self.background.contains(id))
            .map(|(_, (id, _))| id.clone())
            .collect();
        // With nothing left in the background, nothing they called can still be running.
        if tasks.is_empty() {
            gone.extend(self.detached.iter().cloned());
        }
        for id in gone {
            self.end_detached(id, false);
        }
    }

    /// Tool results. Ends sub-agents (by tool call number), and fills in the result of a recorded work item.
    fn user(&mut self, line: &Value) {
        for block in line["message"]["content"].as_array().into_iter().flatten() {
            if block["type"] != "tool_result" {
                continue;
            }
            let Some(id) = block["tool_use_id"].as_str() else {
                continue;
            };
            let ok = block["is_error"] != Value::Bool(true);
            if let Some(mut update) = self.open_work.remove(id) {
                update.ok = Some(ok);
                let output = work::result_text(&block["content"]);
                match update.kind {
                    WorkKind::Agent => update.detail.report = Some(work::report(&output)),
                    WorkKind::Edit => {}
                    _ => update.detail.output = Some(work::clip(&output, work::OUTPUT_HEAD, work::OUTPUT_TAIL)),
                }
                self.emit(Event::Work(Box::new(update)));
            }
            // Reported only when a sub-agent's tool call has ended (nested ones are the same by number).
            if !self.background.contains(id) && self.agents.remove(id) {
                self.emit(Event::Agent(AgentUpdate::Ended { id: id.into(), ok }));
            }
        }
    }

    fn text(&mut self, text: &str) {
        let Some(turn) = &mut self.turn else {
            return;
        };
        if text.is_empty() || turn.chars >= MAX_TEXT {
            return;
        }
        let gap = if turn.text.is_empty() { "" } else { "\n\n" };
        let piece: String = gap
            .chars()
            .chain(text.chars())
            .take(MAX_TEXT - turn.chars)
            .collect();
        turn.chars += piece.chars().count();
        turn.text.push_str(&piece);
        self.emit(Event::Text(piece));
    }

    fn control_response(&mut self, response: &Value) -> Next {
        let Some(stopping) = &mut self.stopping else {
            return Next::Go;
        };
        if response["request_id"].as_str() != Some(&stopping.request) {
            return Next::Go;
        }
        // If messages that could not be discarded remain, they would run as the next task, so the process is killed.
        let left = response["response"]["still_queued"]
            .as_array()
            .is_some_and(|q| !q.is_empty());
        if response["subtype"] != "success" || left {
            return Next::Kill;
        }
        stopping.answered = true;
        self.pending.clear();
        // A task discarded before the CLI started it will produce no result.
        if self.turn.as_ref().is_some_and(|t| !t.live) {
            self.turn = None;
            self.emit(Event::Done(Box::new(Done {
                stopped: true,
                ..Done::default()
            })));
        }
        self.settle()
    }

    fn result(&mut self, line: &Value) -> Next {
        let Some(mut turn) = self.turn.take() else {
            return Next::Go;
        };
        let ok = line["is_error"] == Value::Bool(false) && line["subtype"] == "success";
        // Resuming a session with a pending background notice makes the CLI report an empty result for it first.
        // That is not the answer to the message just sent, so the task stays open.
        if ok
            && line["origin"]["kind"] == "task-notification"
            && line["num_turns"] == 0
            && line["result"].as_str().unwrap_or("").is_empty()
            && turn.text.is_empty()
        {
            self.turn = Some(turn);
            return Next::Go;
        }
        self.succeeded |= ok;
        self.known.retain(|id| self.detached.contains(id));
        let stopped = !ok && self.stopping.is_some();
        let answer: String = line["result"]
            .as_str()
            .unwrap_or("")
            .chars()
            .take(MAX_TEXT)
            .collect();
        let error = (!ok && !stopped).then(|| {
            note(&mut turn.errors, Some(&error_words(line)));
            self.classify(&turn.errors, "")
        });
        // The CLI's `result` holds only the last message. What was said before a tool call is part of the reply too,
        // so the streamed text (every message of the task) is what is kept. `result` is used when nothing was streamed.
        let text = if turn.text.is_empty() && ok { answer } else { turn.text };
        let effort = self.effort();
        let window = context_window(&line["modelUsage"], self.model.as_deref());
        let cursor = self.cursor.take().filter(|_| ok);
        self.agents.retain(|id| self.detached.contains(id));
        self.emit(Event::Done(Box::new(Done {
            ok,
            text,
            stopped,
            error,
            model: self.model.clone(),
            effort,
            thinking: line["usage"]["output_tokens_details"]["thinking_tokens"].as_u64(),
            context: turn.context,
            window,
            cursor,
        })));
        if !self.lifecycle {
            self.pending.clear();
        }
        if self.stopping.is_some() {
            return self.settle();
        }
        // Messages that could not be inserted are run by the CLI afterward as the next task.
        if !self.pending.is_empty() {
            self.open_turn();
        }
        Next::Go
    }

    fn classify(&self, errors: &str, stderr: &str) -> Failure {
        let (errors, stderr) = (errors.to_lowercase(), stderr.to_lowercase());
        if self.resumed
            && NO_SESSION
                .iter()
                .any(|mark| errors.contains(mark) || stderr.contains(mark))
        {
            return Failure::NoSession;
        }
        for said in [&errors, &stderr] {
            if is_login(said) {
                return Failure::Login;
            }
            if is_limit(said) {
                return Failure::Limit;
            }
        }
        Failure::Failed
    }

    /// The reasoning level is not in the output, so only the line written for this task in the session file is checked.
    fn effort(&mut self) -> Option<String> {
        let path = session_file(&self.cwd, self.session.as_deref()?)?;
        let start = match &self.effort_from {
            Some((old, size)) if *old == path => *size,
            _ => 0,
        };
        let mut file = std::fs::File::open(&path).ok()?;
        let size = file.metadata().ok()?.len();
        let from = start.max(size.saturating_sub(MAX_SCAN));
        self.effort_from = Some((path, size));
        // Reads from one byte before, and discards the first fragment (which is mid-line or empty).
        file.seek(SeekFrom::Start(from.saturating_sub(1))).ok()?;
        let mut bytes = Vec::new();
        file.take(size.saturating_sub(from) + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        bytes
            .split(|b| *b == b'\n')
            .skip(usize::from(from > 0))
            .filter(|line| line.len() <= MAX_LINE && line.windows(8).any(|w| w == b"\"effort\""))
            .filter_map(|line| serde_json::from_slice::<Value>(line).ok())
            .filter(|record| record["isSidechain"] != Value::Bool(true))
            .filter_map(|record| word(&record["effort"]))
            .last()
    }
}

/// Splits the output into lines and sends them. Lines over MAX_LINE are discarded in full.
async fn read_lines(mut from: impl AsyncRead + Unpin, to: mpsc::Sender<Vec<u8>>) {
    let mut chunk = vec![0; 64 * 1024];
    let mut line = Vec::new();
    let mut skipping = false;
    loop {
        let read = match from.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(read) => read,
        };
        for part in chunk[..read].split_inclusive(|b| *b == b'\n') {
            let (body, ends) = match part.strip_suffix(b"\n") {
                Some(body) => (body, true),
                None => (part, false),
            };
            if !skipping {
                line.extend_from_slice(body);
                if line.len() > MAX_LINE {
                    line = Vec::new();
                    skipping = true;
                }
            }
            if ends {
                if !skipping && to.send(std::mem::take(&mut line)).await.is_err() {
                    return;
                }
                skipping = false;
            }
        }
    }
    if !skipping && !line.is_empty() {
        let _ = to.send(line).await;
    }
}

/// stderr keeps only the tail needed to mask errors.
async fn read_tail(mut from: impl AsyncRead + Unpin) -> String {
    let mut chunk = [0; 4096];
    let mut tail: Vec<u8> = Vec::new();
    while let Ok(read @ 1..) = from.read(&mut chunk).await {
        tail.extend_from_slice(&chunk[..read]);
        let excess = tail.len().saturating_sub(MAX_STDERR);
        tail.drain(..excess);
    }
    String::from_utf8_lossy(&tail).into_owned()
}

fn valid_id(id: &str) -> bool {
    id.len() <= 200
        && id.starts_with(|c: char| c.is_ascii_alphanumeric())
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

fn session_file(cwd: &Path, id: &str) -> Option<PathBuf> {
    if !valid_id(id) {
        return None;
    }
    let base = std::env::var_os("AIRIS_CLAUDE_SESSIONS")
        .map_or_else(|| proc::home().join(".claude/projects"), PathBuf::from);
    let slug: String = std::fs::canonicalize(cwd)
        .ok()?
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let path = base.join(slug).join(format!("{id}.jsonl"));
    path.is_file().then_some(path)
}

fn new_uuid() -> String {
    let mut b = [0u8; 16];
    if std::fs::File::open("/dev/urandom")
        .and_then(|mut f| f.read_exact(&mut b))
        .is_err()
    {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        b = nanos.to_le_bytes();
    }
    b[6] = (b[6] & 0x0f) | 0x40;
    b[8] = (b[8] & 0x3f) | 0x80;
    let hex = format!("{:032x}", u128::from_be_bytes(b));
    format!(
        "{}-{}-{}-{}-{}",
        &hex[..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..]
    )
}

fn word(value: &Value) -> Option<String> {
    value.as_str().filter(|s| !s.is_empty()).map(str::to_string)
}

/// Input tokens including those read from the cache and those newly created.
/// The context window size for this model from `result`'s modelUsage. If the model is not found, used only when there is one entry.
fn context_window(usage: &Value, model: Option<&str>) -> Option<u64> {
    let models = usage.as_object()?;
    let entry = match model.and_then(|m| models.get(m)) {
        Some(entry) => entry,
        None if models.len() == 1 => models.values().next()?,
        None => return None,
    };
    entry["contextWindow"].as_u64().filter(|w| *w > 0)
}

fn input_tokens(usage: &Value) -> Option<u64> {
    let input = usage["input_tokens"].as_u64()?;
    let cached: u64 = ["cache_creation_input_tokens", "cache_read_input_tokens"]
        .iter()
        .filter_map(|key| usage[*key].as_u64())
        .sum();
    Some(input + cached).filter(|total| *total > 0)
}

fn note(errors: &mut String, message: Option<&str>) {
    if let Some(message) = message
        && errors.len() < 8000
    {
        errors.push('\n');
        errors.extend(message.chars().take(4000));
    }
}

fn error_words(line: &Value) -> String {
    let mut words = String::new();
    note(&mut words, line["result"].as_str());
    note(&mut words, line["subtype"].as_str());
    for error in line["errors"].as_array().into_iter().flatten() {
        note(&mut words, error.as_str());
    }
    words
}

const NO_SESSION: [&str; 4] = [
    "no conversation found",
    "session not found",
    "no rollout found",
    "no session found",
];

/// `said` is lowercase.
fn is_login(said: &str) -> bool {
    const MARKS: [&str; 22] = [
        "not logged in",
        "not logged-in",
        "not loggedin",
        "not signed in",
        "not signed-in",
        "please log in",
        "please login",
        "please /login",
        "please run /login",
        "claude login",
        "unauthorized",
        "authentication failed",
        "authentication_failed",
        "authentication error",
        "authentication_error",
        "authentication required",
        "authentication_required",
        "invalid api key",
        "token has expired",
        "token expired",
        "session has expired",
        "session expired",
    ];
    MARKS.iter().any(|mark| said.contains(mark))
        || has_word(said, "/login")
        || has_word(said, "401")
}

/// `said` is lowercase.
fn is_limit(said: &str) -> bool {
    const MARKS: [&str; 16] = [
        "usage limit",
        "usage_limit",
        "usage-limit",
        "usagelimit",
        "rate limit",
        "rate_limit",
        "rate-limit",
        "ratelimit",
        "session limit",
        "weekly limit",
        "limit reached",
        "too many requests",
        "quota",
        "out of credits",
        "credit balance",
        "billing_error",
    ];
    MARKS.iter().any(|mark| said.contains(mark))
        || has_word(said, "429")
        || said.match_indices("hit your ").any(|(at, found)| {
            let rest: String = said[at + found.len()..].chars().take(36).collect();
            rest.lines()
                .next()
                .is_some_and(|line| line.contains(" limit"))
        })
}

/// After `word` (and before it too, unless it starts with `/`) there is a place where no letter or digit is attached.
fn has_word(said: &str, word: &str) -> bool {
    let part = |c: char| c.is_alphanumeric() || c == '_';
    said.match_indices(word).any(|(at, _)| {
        let before = word.starts_with('/') || !said[..at].chars().next_back().is_some_and(part);
        before && !said[at + word.len()..].chars().next().is_some_and(part)
    })
}

/// The tool that calls a sub-agent.
fn is_agent_tool(name: &str) -> bool {
    matches!(name, "Task" | "Agent")
}

/// The work item for one top-level tool call. The title is the file path, the command's description, or the tool name.
fn work_call(index: u64, name: &str, input: &Value) -> WorkUpdate {
    let field = |key: &str| word(&input[key]);
    match name {
        "Bash" | "BashOutput" | "PowerShell" => {
            let command = field("command").unwrap_or_default();
            let description = field("description");
            let mut update = WorkUpdate::new(index, WorkKind::Command, description.as_deref().unwrap_or(&command));
            update.description = description.as_deref().map(work::line);
            update.hidden = work::hidden_command(&command);
            update.detail.command = Some(work::clip(&work::unwrap_shell(&command), work::COMMAND_BYTES, 0));
            update
        }
        "Read" | "Ls" | "Glob" | "Grep" => {
            let path = field("file_path").or_else(|| field("path"));
            let update = WorkUpdate::new(index, WorkKind::Read, path.as_deref().unwrap_or(name));
            match &path {
                Some(path) => update.at_path(path),
                None => update,
            }
        }
        "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => {
            let path = field("file_path").or_else(|| field("notebook_path")).unwrap_or_default();
            let mut update = WorkUpdate::new(index, WorkKind::Edit, &path).at_path(&path);
            let pairs: Vec<(String, String)> = match name {
                "Edit" => vec![(field("old_string").unwrap_or_default(), field("new_string").unwrap_or_default())],
                "MultiEdit" => input["edits"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|e| (word(&e["old_string"]).unwrap_or_default(), word(&e["new_string"]).unwrap_or_default()))
                    .collect(),
                _ => vec![(String::new(), field("content").or_else(|| field("new_source")).unwrap_or_default())],
            };
            let (mut added, mut removed, mut lines) = (0, 0, Vec::new());
            for (old, new) in pairs {
                let (diff, a, r) = work::diff_texts(&old, &new);
                (added, removed) = (added + a, removed + r);
                lines.extend(diff.lines);
            }
            update.added = Some(added);
            update.removed = Some(removed);
            update.detail.diff = Some(work::Diff { lines, truncated: false });
            update
        }
        "Task" | "Agent" => {
            let title = field("description").or_else(|| field("subagent_type")).unwrap_or_else(|| "Subtask".into());
            WorkUpdate::new(index, WorkKind::Agent, &title)
        }
        "WebFetch" => WorkUpdate::new(index, WorkKind::Web, "Fetch a web page"),
        "WebSearch" => WorkUpdate::new(index, WorkKind::Web, "Search the web"),
        _ => match name.strip_prefix("mcp__").and_then(|rest| rest.split_once("__")) {
            Some((server, tool)) => WorkUpdate::new(index, WorkKind::Mcp, &format!("{server}: {tool}")),
            None => WorkUpdate::new(index, WorkKind::Other, if name.is_empty() { "Tool" } else { name }),
        },
    }
}

fn tool_status(name: &str) -> &'static str {
    match name.to_lowercase().as_str() {
        "bash" | "bashoutput" | "powershell" => "Running command",
        "edit" | "write" | "multiedit" | "notebookedit" => "Editing files",
        "read" | "ls" => "Reading files",
        "glob" | "grep" => "Searching files",
        "webfetch" | "websearch" => "Searching the web",
        "task" | "agent" => "Delegating subtask",
        _ => "Using a tool",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failure_words() {
        for said in [
            "not logged in · please run /login",
            "api error: 401 {}",
            "authentication_failed",
        ] {
            assert!(is_login(said), "{said}");
        }
        for said in [
            "you've hit your five-hour limit",
            "error 429:",
            "credit balance is too low",
            "rate_limit",
        ] {
            assert!(is_limit(said), "{said}");
        }
        assert!(!is_login("port 4010 /loginpage") && !is_limit("line 14290"));
    }

    #[test]
    fn uuid_shape() {
        let id = new_uuid();
        assert_eq!((id.len(), &id[14..15]), (36, "4"));
        assert!(valid_id(&id) && !valid_id("../x") && !valid_id("-x"));
    }
}

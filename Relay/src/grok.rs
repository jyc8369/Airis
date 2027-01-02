//! The grok adapter. Keeps `grok agent stdio` (ACP, one JSON-RPC message per line) running and converses through it.
//!
//! Messages sent during a task are inserted with `_x.ai/interject`. Until the task ends or is cancelled, grok does not process
//! the messages it has not handled and runs them itself as a new task (`remote-turn-…`), and there is no way to delete them. So when stopping a task
//! that had an insertion, it cancels the task, kills the process, and reopens the same conversation.
use crate::adapter::{Command, Config, Done, Event, Failure, Handle, MAX_LINE, MAX_TEXT, preamble};
use crate::proc;
use crate::work::{self, WorkKind, WorkUpdate};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Child;
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until, timeout};

/// The time to wait for the whole start (initialization, opening the conversation). Must be shorter than the manager's start limit.
const SETUP: Duration = Duration::from_secs(60);
/// The time to wait for a task to end after sending a cancel. If exceeded, the process is killed.
const STOP: Duration = Duration::from_secs(5);
const MAX_STDERR: usize = 16 * 1024;
const REMOTE: &str = "remote-turn-";

pub async fn start(config: Config) -> Result<Handle, Failure> {
    // grok cannot determine a fork position, and side questions cannot be kept from leaving records, so it does not support them.
    if config.fork || config.cut.is_some() || config.ephemeral {
        return Err(Failure::Unsupported);
    }
    let (agent, session) = Agent::launch(&config, config.session_id.as_deref()).await?;
    let (commands, command_rx) = mpsc::unbounded_channel();
    let (events, event_rx) = mpsc::unbounded_channel();
    let _ = events.send(Event::Session(session.clone()));
    let relay = Relay {
        preamble: config.session_id.is_none(),
        config,
        session,
        events,
        turn: None,
        deferred: None,
        backlog: Vec::new(),
        interjects: HashSet::new(),
        finished: HashSet::new(),
        dirty: false,
        effort: None,
    };
    tokio::spawn(relay.run(agent, command_rx));
    Ok(Handle { commands, events: event_rx })
}

/// One running CLI process.
struct Agent {
    /// Placed first so that it is dropped before `child`.
    reaper: proc::Reaper,
    child: Child,
    input: mpsc::UnboundedSender<Vec<u8>>,
    output: mpsc::Receiver<Value>,
    stderr: Arc<Mutex<Vec<u8>>>,
    next_id: u64,
}

impl Agent {
    /// Starts the process and either opens a new conversation (when there is no `session`) or continues one.
    async fn launch(config: &Config, session: Option<&str>) -> Result<(Agent, String), Failure> {
        let marker = proc::new_marker();
        let mut cmd = tokio::process::Command::new(&config.bin);
        cmd.args(["agent", "--always-approve", "--no-leader"]);
        if let Some(model) = &config.model {
            cmd.args(["-m", model]);
        }
        if let Some(effort) = &config.effort {
            cmd.args(["--reasoning-effort", effort]);
        }
        cmd.arg("stdio").current_dir(&config.cwd);
        proc::prepare(&mut cmd, &marker);
        cmd.stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = cmd.spawn().map_err(|_| Failure::Failed)?;
        let group = child.id().ok_or(Failure::Failed)? as i32;
        let reaper = proc::Reaper::new(group, &marker);
        let (Some(mut stdin), Some(stdout), Some(mut errors)) =
            (child.stdin.take(), child.stdout.take(), child.stderr.take())
        else {
            return Err(Failure::Failed);
        };

        // Runs writing on its own so that relaying does not stop even if the CLI does not read its input.
        let (input, mut pending) = mpsc::unbounded_channel::<Vec<u8>>();
        tokio::spawn(async move {
            while let Some(line) = pending.recv().await {
                if stdin.write_all(&line).await.is_err() || stdin.flush().await.is_err() {
                    break;
                }
            }
        });
        let (lines, output) = mpsc::channel(256);
        tokio::spawn(async move {
            let mut reader = BufReader::new(stdout);
            while let Some(line) = read_line(&mut reader).await {
                if let Ok(value) = serde_json::from_slice::<Value>(&line)
                    && lines.send(value).await.is_err()
                {
                    break;
                }
            }
        });
        let stderr = Arc::new(Mutex::new(Vec::new()));
        let tail = stderr.clone();
        tokio::spawn(async move {
            let mut chunk = [0u8; 4096];
            while let Ok(n @ 1..) = errors.read(&mut chunk).await {
                let Ok(mut tail) = tail.lock() else { break };
                tail.extend_from_slice(&chunk[..n]);
                let extra = tail.len().saturating_sub(MAX_STDERR);
                tail.drain(..extra);
            }
        });

        let mut agent = Agent { reaper, child, input, output, stderr, next_id: 0 };
        let opened = timeout(SETUP, agent.open(config, session)).await;
        match opened.unwrap_or(Err(Failure::Failed)) {
            Ok(session) => Ok((agent, session)),
            Err(failure) => {
                agent.kill().await;
                Err(failure)
            }
        }
    }

    async fn open(&mut self, config: &Config, session: Option<&str>) -> Result<String, Failure> {
        self.call("initialize", json!({"protocolVersion": 1, "clientCapabilities": {}})).await?;
        let cwd = config.cwd.to_string_lossy();
        match session {
            Some(id) => {
                // Updates from an older conversation arrive again, but since no task is running they are all discarded.
                self.call("session/load", json!({"sessionId": id, "cwd": cwd, "mcpServers": []}))
                    .await?;
                Ok(id.to_string())
            }
            None => {
                let result = self.call("session/new", json!({"cwd": cwd, "mcpServers": []})).await?;
                result["sessionId"].as_str().map(str::to_string).ok_or(Failure::Failed)
            }
        }
    }

    async fn call(&mut self, method: &str, params: Value) -> Result<Value, Failure> {
        let id = self.request(method, params);
        let answer = async {
            while let Some(mut message) = self.output.recv().await {
                if message.get("method").is_some() {
                    self.answer(&message);
                } else if message["id"].as_u64() == Some(id) {
                    return Some(message["error"].take()).filter(|e| !e.is_null()).map_or_else(
                        || Ok(message["result"].take()),
                        |error| Err(error.to_string()),
                    );
                }
            }
            Err(String::new())
        }
        .await;
        match answer {
            Ok(result) => Ok(result),
            Err(error) => {
                // Collects the remaining messages left as it dies.
                tokio::time::sleep(Duration::from_millis(50)).await;
                let lower = error.to_lowercase();
                let missing = ["fs_not_found", "path not found", "session not found", "no session found"];
                if method == "session/load" && missing.iter().any(|m| lower.contains(m)) {
                    Err(Failure::NoSession)
                } else {
                    Err(classify(&[&error, &self.stderr_text()]))
                }
            }
        }
    }

    fn send(&self, mut message: Value) {
        message["jsonrpc"] = json!("2.0");
        let mut line = message.to_string().into_bytes();
        line.push(b'\n');
        let _ = self.input.send(line);
    }

    fn request(&mut self, method: &str, params: Value) -> u64 {
        self.next_id += 1;
        self.send(json!({"id": self.next_id, "method": method, "params": params}));
        self.next_id
    }

    /// Answers requests the CLI sends. Permission requests are allowed. Notifications (no id) are passed over.
    fn answer(&self, message: &Value) {
        let Some(id) = message.get("id") else { return };
        if message["method"] == "session/request_permission" {
            let options = message["params"]["options"].as_array();
            let pick = |kind: &str| {
                options.into_iter().flatten().find(|o| o["kind"] == kind).map(|o| &o["optionId"])
            };
            if let Some(option) = pick("allow_once").or_else(|| pick("allow_always")) {
                self.send(json!({"id": id, "result": {"outcome": {"outcome": "selected", "optionId": option}}}));
                return;
            }
        }
        self.send(json!({"id": id, "error": {"code": -32601, "message": "Method not found"}}));
    }

    fn stderr_text(&self) -> String {
        self.stderr.lock().map(|s| String::from_utf8_lossy(&s).into_owned()).unwrap_or_default()
    }

    async fn kill(&mut self) {
        proc::kill_all(self.reaper.group, &self.reaper.marker).await;
        self.reaper.disarm();
        let _ = timeout(Duration::from_secs(2), self.child.wait()).await;
    }
}

/// Reads one line. Lines longer than `MAX_LINE` are discarded in full. None at the end.
async fn read_line<R: AsyncBufRead + Unpin>(reader: &mut R) -> Option<Vec<u8>> {
    let mut line = Vec::new();
    let mut skipping = false;
    loop {
        let chunk = reader.fill_buf().await.ok()?;
        if chunk.is_empty() {
            return None;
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
            if !skipping {
                return Some(line);
            }
            skipping = false;
        }
    }
}

#[derive(Default)]
struct Turn {
    /// The number of the `session/prompt` we sent. None if the CLI started the task on its own.
    prompt: Option<u64>,
    /// The number of a task the CLI started on its own.
    remote: Option<String>,
    text: String,
    length: usize,
    /// Tools were used, so an empty line is inserted before the next message.
    boundary: bool,
    status: &'static str,
    interjected: bool,
    /// A cancel was sent, and we wait for it to end until this time.
    stopping: Option<Instant>,
    /// Work items that have started and not yet completed, by tool call id.
    work_open: HashMap<String, WorkUpdate>,
    /// The number of work items in this task (the next item's index).
    work_count: u64,
}

struct Relay {
    config: Config,
    session: String,
    events: mpsc::UnboundedSender<Event>,
    turn: Option<Turn>,
    /// Our task that was deferred behind remaining messages whose task ran first.
    deferred: Option<Turn>,
    /// A message that could not be inserted and will be sent as the next task.
    backlog: Vec<String>,
    /// `_x.ai/interject` waiting for a reply: (number, message).
    interjects: HashSet<(u64, String)>,
    /// A finished remote task.
    finished: HashSet<String>,
    /// Unprocessed inserted messages may still remain inside the CLI.
    dirty: bool,
    preamble: bool,
    effort: Option<String>,
}

/// The reason the task ended.
enum End {
    Ok,
    Stopped,
    Failed(Failure),
}

impl Relay {
    async fn run(mut self, mut agent: Agent, mut commands: mpsc::UnboundedReceiver<Command>) {
        let mut queue: VecDeque<Value> = VecDeque::new();
        loop {
            let deadline = self.turn.as_ref().and_then(|t| t.stopping);
            let message = if let Some(message) = queue.pop_front() {
                Some(message)
            } else {
                tokio::select! {
                    command = commands.recv() => {
                        match command {
                            Some(Command::Send(text)) => self.on_send(&mut agent, text),
                            Some(Command::Interrupt) => {
                                if self.on_interrupt(&agent)
                                    && !self.restart(&mut agent, &Value::Null).await
                                {
                                    return;
                                }
                            }
                            // The manager does not send compaction to grok (it is not supported).
                            Some(Command::Compact) => {}
                            Some(Command::Close) | None => {
                                agent.kill().await;
                                self.deferred = None;
                                self.finish(End::Stopped, &Value::Null);
                                return;
                            }
                        }
                        continue;
                    }
                    message = agent.output.recv() => message,
                    _ = agent.child.wait() => {
                        while let Ok(Some(message)) = timeout(Duration::from_millis(500), agent.output.recv()).await {
                            queue.push_back(message);
                        }
                        for message in queue.drain(..) {
                            self.on_message(&agent, &message);
                        }
                        None
                    }
                    _ = sleep_until(deadline.unwrap_or_else(Instant::now)), if deadline.is_some() => {
                        if !self.restart(&mut agent, &Value::Null).await {
                            return;
                        }
                        continue;
                    }
                }
            };
            let Some(message) = message else {
                // The process died.
                agent.kill().await;
                let failure = classify(&[&agent.stderr_text()]);
                self.finish(End::Failed(failure), &Value::Null);
                // If there was a deferred task, it is ended too.
                self.finish(End::Failed(failure), &Value::Null);
                return;
            };
            if let Some(meta) = self.on_message(&agent, &message) {
                // The stopping task has ended.
                let cancelled = meta["stopReason"].as_str().is_none_or(|r| r == "cancelled");
                if self.dirty || !cancelled {
                    queue.clear();
                    if !self.restart(&mut agent, &meta).await {
                        return;
                    }
                } else {
                    self.finish(End::Stopped, &meta);
                    self.next_turn(&mut agent);
                }
            } else if self.turn.is_none() {
                self.next_turn(&mut agent);
            }
        }
    }

    /// Kills the process and reopens the same conversation. Sends `Done` for the stopped task. Returns false on failure.
    async fn restart(&mut self, agent: &mut Agent, meta: &Value) -> bool {
        agent.kill().await;
        self.dirty = false;
        self.interjects.clear();
        self.finish(End::Stopped, meta);
        match Agent::launch(&self.config, Some(&self.session)).await {
            Ok((fresh, _)) => {
                *agent = fresh;
                self.next_turn(agent);
                true
            }
            Err(failure) => {
                // Reports the failure so that a waiting message does not silently disappear.
                if !self.backlog.is_empty() {
                    self.begin(Turn::default());
                    self.finish(End::Failed(failure), &Value::Null);
                }
                false
            }
        }
    }

    fn begin(&mut self, turn: Turn) {
        self.turn = Some(turn);
        let _ = self.events.send(Event::TurnStarted);
    }

    fn prompt(&mut self, agent: &mut Agent, mut text: String) {
        if std::mem::take(&mut self.preamble) {
            text.insert_str(0, &preamble(self.config.prompt.as_deref()));
        }
        let params = json!({"sessionId": self.session, "prompt": [{"type": "text", "text": text}]});
        let id = agent.request("session/prompt", params);
        self.begin(Turn { prompt: Some(id), ..Turn::default() });
    }

    fn next_turn(&mut self, agent: &mut Agent) {
        if self.turn.is_none() && !self.backlog.is_empty() {
            let text = std::mem::take(&mut self.backlog).join("\n\n");
            self.prompt(agent, text);
        }
    }

    fn on_send(&mut self, agent: &mut Agent, text: String) {
        match &mut self.turn {
            None => self.prompt(agent, text),
            Some(turn) if turn.stopping.is_some() => self.backlog.push(text),
            Some(turn) => {
                if let Some(ours) = &mut self.deferred {
                    ours.interjected = true;
                }
                turn.interjected = true;
                self.dirty = true;
                let id = agent.request("_x.ai/interject", json!({"sessionId": self.session, "text": text}));
                self.interjects.insert((id, text));
            }
        }
    }

    /// True if idle but inserted messages may remain in the CLI; they would run unless it is restarted right away.
    fn on_interrupt(&mut self, agent: &Agent) -> bool {
        self.backlog.clear();
        self.interjects.clear();
        self.deferred = None;
        let Some(turn) = &mut self.turn else {
            return self.dirty;
        };
        if turn.stopping.is_none() {
            turn.stopping = Some(Instant::now() + STOP);
            agent.send(json!({"method": "session/cancel", "params": {"sessionId": self.session}}));
        }
        false
    }

    /// Handles one message from the CLI. If a task that was being stopped has ended, returns its result information.
    fn on_message(&mut self, agent: &Agent, message: &Value) -> Option<Value> {
        let Some(method) = message["method"].as_str() else {
            return self.on_response(agent, message);
        };
        if message.get("id").is_some() {
            agent.answer(message);
            return None;
        }
        let params = &message["params"];
        let method = method.trim_start_matches('_');
        if method == "x.ai/sessions/changed" {
            for entry in params["upserted"].as_array().into_iter().flatten() {
                if entry["sessionId"] == self.session.as_str()
                    && let Some(effort) = entry["reasoningEffort"].as_str()
                {
                    self.effort = Some(effort.to_string());
                }
            }
            return None;
        }
        if params["sessionId"] != self.session.as_str() {
            return None;
        }
        let update = &params["update"];
        match method {
            "x.ai/queue/changed" => self.remote(params["runningPromptId"].as_str()),
            "session/update" => {
                let id = params["_meta"]["promptId"].as_str();
                self.remote(id);
                let id = id.unwrap_or_default();
                // When a message from our deferred task begins to arrive, the previous task is considered finished.
                if self.deferred.is_some() && !id.is_empty() && !id.starts_with(REMOTE) {
                    self.finish(End::Ok, &Value::Null);
                }
                // Messages from other remote tasks are not mixed into the current answer.
                let turn = self.turn.as_ref();
                if !id.starts_with(REMOTE) || turn.is_some_and(|t| t.remote.as_deref() == Some(id)) {
                    self.on_update(update);
                }
            }
            "x.ai/session_notification" if update["sessionUpdate"] == "turn_completed" => {
                let turn = self.turn.as_ref()?;
                let id = update["prompt_id"].as_str().unwrap_or_default();
                let reason = update["stop_reason"].as_str().unwrap_or_default();
                if id.starts_with(REMOTE) {
                    self.finished.insert(id.to_string());
                }
                // If messages remain, kills the process as soon as the cancellation is seen.
                if turn.stopping.is_some() && self.dirty && reason == "cancelled" {
                    return Some(json!({"stopReason": reason, "usage": update["usage"]}));
                }
                if turn.prompt.is_none() && turn.remote.as_deref() == Some(id) {
                    let meta = json!({"stopReason": reason, "usage": update["usage"]});
                    if turn.stopping.is_some() {
                        return Some(meta);
                    }
                    let end = self.outcome(agent, reason);
                    self.finish(end, &meta);
                }
            }
            _ => {}
        }
        None
    }

    /// Notices a task the CLI started on its own.
    fn remote(&mut self, id: Option<&str>) {
        let Some(id) = id.filter(|id| id.starts_with(REMOTE) && !self.finished.contains(*id)) else {
            return;
        };
        let remote = Turn { remote: Some(id.to_string()), ..Turn::default() };
        match &self.turn {
            None => self.begin(remote),
            // A remaining message runs before the one just sent. The reported task is used for that answer, and our task is deferred to next.
            Some(turn)
                if turn.prompt.is_some()
                    && turn.stopping.is_none()
                    && turn.length == 0
                    && turn.status.is_empty() =>
            {
                self.dirty = true;
                self.deferred = self.turn.replace(remote);
            }
            Some(_) => {}
        }
    }

    fn on_response(&mut self, agent: &Agent, message: &Value) -> Option<Value> {
        let id = message["id"].as_u64()?;
        let error = message.get("error").filter(|e| !e.is_null());
        if let Some(sent) = self.interjects.iter().find(|(i, _)| *i == id).cloned() {
            self.interjects.remove(&sent);
            if error.is_some() {
                self.backlog.push(sent.1);
            }
            return None;
        }
        if self.deferred.as_ref().is_some_and(|t| t.prompt == Some(id)) {
            self.finish(End::Ok, &Value::Null);
        }
        let turn = self.turn.as_ref()?;
        if turn.prompt != Some(id) {
            return None;
        }
        let meta = match error {
            Some(_) => json!({"stopReason": "error"}),
            None => {
                let mut meta = message["result"]["_meta"].clone();
                if !meta.is_object() {
                    meta = json!({});
                }
                meta["stopReason"] = message["result"]["stopReason"].clone();
                meta
            }
        };
        if turn.stopping.is_some() {
            return Some(meta);
        }
        let end = match error {
            Some(error) => End::Failed(classify(&[&error.to_string(), &agent.stderr_text()])),
            None => self.outcome(agent, meta["stopReason"].as_str().unwrap_or_default()),
        };
        // All messages inserted ahead of this task have been processed, in order.
        if matches!(end, End::Ok) && !turn.interjected {
            self.dirty = false;
        }
        self.finish(end, &meta);
        None
    }

    fn outcome(&self, agent: &Agent, reason: &str) -> End {
        match reason {
            "end_turn" | "max_tokens" | "refusal" => End::Ok,
            _ => End::Failed(classify(&[reason, &agent.stderr_text()])),
        }
    }

    fn on_update(&mut self, update: &Value) {
        let Some(turn) = &mut self.turn else { return };
        if update["sessionUpdate"] == "tool_call" {
            if let Some(item) = grok_call(turn.work_count, update) {
                turn.work_count += 1;
                let _ = self.events.send(Event::Work(Box::new(item.clone())));
                if let Some(id) = update["toolCallId"].as_str() {
                    turn.work_open.insert(id.to_string(), item);
                }
            }
        } else if update["sessionUpdate"] == "tool_call_update" {
            // Only a finished call gives its result. Earlier updates carry progress.
            let finished = matches!(update["status"].as_str(), Some("completed" | "failed"));
            if let Some(id) = update["toolCallId"].as_str()
                && finished
                && let Some(mut item) = turn.work_open.remove(id)
            {
                grok_finish(&mut item, update);
                let _ = self.events.send(Event::Work(Box::new(item)));
            }
            return;
        }
        let (status, piece) = match update["sessionUpdate"].as_str().unwrap_or_default() {
            "agent_message_chunk" => ("Writing reply", update["content"]["text"].as_str()),
            "agent_thought_chunk" => ("Thinking", None),
            "plan" => ("Planning", None),
            "tool_call" => {
                turn.boundary = true;
                let kind = update["kind"]
                    .as_str()
                    .or_else(|| update["_meta"]["x.ai/tool"]["kind"].as_str());
                (tool_status(kind.unwrap_or_default()), None)
            }
            _ => return,
        };
        if turn.status != status {
            turn.status = status;
            let _ = self.events.send(Event::Status(status.to_string()));
        }
        let Some(piece) = piece.filter(|p| !p.is_empty()) else { return };
        let gap = if std::mem::take(&mut turn.boundary) && !turn.text.is_empty() { "\n\n" } else { "" };
        let added: String = gap.chars().chain(piece.chars()).take(MAX_TEXT - turn.length).collect();
        if !added.is_empty() {
            turn.length += added.chars().count();
            turn.text.push_str(&added);
            let _ = self.events.send(Event::Text(added));
        }
    }

    /// Sends `Done` for the current task. `meta` contains only values the CLI actually returned.
    fn finish(&mut self, end: End, meta: &Value) {
        let Some(turn) = self.turn.take() else { return };
        if let Some(id) = turn.remote {
            self.finished.insert(id);
        }
        let usage = if meta["usage"].is_object() { &meta["usage"] } else { meta };
        let (ok, stopped, error) = match end {
            End::Ok => (true, false, None),
            End::Stopped => (false, true, None),
            End::Failed(failure) => (false, false, Some(failure)),
        };
        let _ = self.events.send(Event::Done(Box::new(Done {
            ok,
            stopped,
            error,
            text: turn.text,
            model: meta["modelId"].as_str().map(str::to_string),
            effort: self.effort.clone(),
            thinking: usage["reasoningTokens"].as_u64(),
            // Tokens are the sum of all calls, so the input of the last call can only be known for a task that called it once.
            context: usage["inputTokens"].as_u64().filter(|_| usage["modelCalls"] == 1),
            // grok ACP does not report the context window size.
            window: None,
            cursor: None,
        })));
        if let Some(next) = self.deferred.take() {
            self.begin(next);
        }
    }
}

/// The work item for a tool call when it starts. Thinking is not a work item.
fn grok_call(index: u64, update: &Value) -> Option<WorkUpdate> {
    let kind = update["kind"]
        .as_str()
        .or_else(|| update["_meta"]["x.ai/tool"]["kind"].as_str())
        .unwrap_or_default();
    let raw = &update["rawInput"];
    let label = update["_meta"]["x.ai/tool"]["label"].as_str().or_else(|| update["title"].as_str()).unwrap_or("Tool");
    let path = [&raw["file_path"], &raw["path"], &raw["target_file"], &raw["target_directory"]]
        .iter()
        .find_map(|v| v.as_str().filter(|s| !s.is_empty()).map(str::to_string))
        .or_else(|| update["locations"][0]["path"].as_str().map(str::to_string));
    match kind {
        "execute" => {
            let command = work::unwrap_shell(raw["command"].as_str().unwrap_or_default());
            let description = raw["description"].as_str().filter(|d| !d.is_empty());
            let mut item = WorkUpdate::new(index, WorkKind::Command, description.unwrap_or(&command));
            item.description = description.map(work::line);
            item.hidden = work::hidden_command(&command);
            item.detail.command = Some(work::clip(&command, work::COMMAND_BYTES, 0));
            Some(item)
        }
        "read" | "search" | "list" => {
            let item = WorkUpdate::new(index, WorkKind::Read, path.as_deref().unwrap_or(label));
            Some(match &path {
                Some(path) => item.at_path(path),
                None => item,
            })
        }
        "edit" | "delete" | "move" => {
            let path = path.unwrap_or_default();
            let mut item = WorkUpdate::new(index, WorkKind::Edit, &path).at_path(&path);
            if let (Some(old), Some(new)) = (raw["old_string"].as_str(), raw["new_string"].as_str()) {
                let (diff, added, removed) = work::diff_texts(old, new);
                (item.added, item.removed, item.detail.diff) = (Some(added), Some(removed), Some(diff));
            }
            Some(item)
        }
        "fetch" => Some(WorkUpdate::new(index, WorkKind::Web, label)),
        "think" => None,
        _ => Some(WorkUpdate::new(index, WorkKind::Other, label)),
    }
}

/// Fills in a finished call: its result text, or the diff the CLI reports for an edit.
fn grok_finish(item: &mut WorkUpdate, update: &Value) {
    item.ok = Some(update["status"] == "completed");
    let blocks = update["content"].as_array().into_iter().flatten();
    let mut text = String::new();
    for block in blocks {
        match block["type"].as_str() {
            Some("diff") if item.kind == WorkKind::Edit => {
                let (diff, added, removed) = work::diff_texts(
                    block["oldText"].as_str().unwrap_or_default(),
                    block["newText"].as_str().unwrap_or_default(),
                );
                (item.added, item.removed, item.detail.diff) = (Some(added), Some(removed), Some(diff));
            }
            Some("content") => text.push_str(block["content"]["text"].as_str().unwrap_or_default()),
            _ => {}
        }
    }
    if item.kind != WorkKind::Edit && !text.is_empty() {
        item.detail.output = Some(work::clip(&text, work::OUTPUT_HEAD, work::OUTPUT_TAIL));
    }
}

fn tool_status(kind: &str) -> &'static str {
    match kind {
        "execute" => "Running command",
        "edit" | "delete" | "move" => "Editing files",
        "read" => "Reading files",
        "search" => "Searching files",
        "fetch" => "Searching the web",
        "think" => "Thinking",
        _ => "Using a tool",
    }
}

fn classify(sources: &[&str]) -> Failure {
    const LOGIN: [&str; 14] = [
        "not logged in", "not signed in", "please log in", "please login", "/login", "grok login",
        "unauthorized", "authentication failed", "authentication error", "authentication required",
        "authentication_error", "invalid api key", "token has expired", "session has expired",
    ];
    const LIMIT: [&str; 10] = [
        "usage limit", "usage_limit", "rate limit", "rate_limit", "limit reached", "too many requests",
        "quota", "out of credits", "credit balance", "hit your limit",
    ];
    for source in sources {
        let lower = source.to_lowercase();
        let has = |code: &str| lower.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == code);
        if LOGIN.iter().any(|m| lower.contains(m)) || has("401") {
            return Failure::Login;
        }
        if LIMIT.iter().any(|m| lower.contains(m)) || has("429") {
            return Failure::Limit;
        }
    }
    Failure::Failed
}

//! grok 어댑터. `grok agent stdio`(ACP, 한 줄에 JSON-RPC 하나)를 켜 둔 채 대화한다.
//!
//! 작업 중에 보낸 말은 `_x.ai/interject`로 끼워 넣는다. grok은 작업이 끝나거나 취소될 때까지 처리하지
//! 못한 말을 스스로 새 작업(`remote-turn-…`)으로 돌리고, 그것을 지우는 방법은 없다. 그래서 끼워 넣은 적이
//! 있는 작업을 멈출 때는 취소한 뒤 프로세스를 끄고 같은 대화를 다시 연다.
use crate::adapter::{Command, Config, Done, Event, Failure, Handle, MAX_LINE, MAX_TEXT, preamble};
use crate::proc;
use serde_json::{Value, json};
use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Child;
use tokio::sync::mpsc;
use tokio::time::{Instant, sleep_until, timeout};

/// 시작(초기화, 대화 열기) 전체를 기다리는 시간. 관리자의 시작 제한보다 짧아야 한다.
const SETUP: Duration = Duration::from_secs(60);
/// 취소를 보낸 뒤 작업이 끝나기를 기다리는 시간. 넘으면 프로세스를 끈다.
const STOP: Duration = Duration::from_secs(5);
const MAX_STDERR: usize = 16 * 1024;
const REMOTE: &str = "remote-turn-";

pub async fn start(config: Config) -> Result<Handle, Failure> {
    // grok은 분기 자리를 정할 수 없고 곁질문도 기록을 남기지 않게 할 수 없어 지원하지 않는다.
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

/// 켜져 있는 CLI 프로세스 하나.
struct Agent {
    /// `child`보다 먼저 버려지게 맨 앞에 둔다.
    reaper: proc::Reaper,
    child: Child,
    input: mpsc::UnboundedSender<Vec<u8>>,
    output: mpsc::Receiver<Value>,
    stderr: Arc<Mutex<Vec<u8>>>,
    next_id: u64,
}

impl Agent {
    /// 프로세스를 켜고 대화를 새로 열거나(`session`이 없을 때) 이어 연다.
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

        // 쓰기를 따로 돌려 CLI가 입력을 읽지 않아도 중계가 멈추지 않게 한다.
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
                // 예전 대화의 update가 다시 오지만 작업 중이 아니므로 모두 버린다.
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
                // 죽으면서 남긴 말을 마저 받는다.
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

    /// CLI가 보낸 요청에 답한다. 권한 요청은 허락한다. 알림(id 없음)은 지나간다.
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

/// 한 줄을 읽는다. `MAX_LINE`을 넘는 줄은 통째로 버린다. 끝이면 None.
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
    /// 우리가 보낸 `session/prompt`의 번호. CLI가 스스로 시작한 작업이면 None.
    prompt: Option<u64>,
    /// CLI가 스스로 시작한 작업의 번호.
    remote: Option<String>,
    text: String,
    length: usize,
    /// 도구를 썼으므로 다음 말 앞에 빈 줄을 넣는다.
    boundary: bool,
    status: &'static str,
    interjected: bool,
    /// 취소를 보냈고 이 시각까지 끝나기를 기다린다.
    stopping: Option<Instant>,
}

struct Relay {
    config: Config,
    session: String,
    events: mpsc::UnboundedSender<Event>,
    turn: Option<Turn>,
    /// 남은 말의 작업이 먼저 돌아 뒤로 미룬 우리 작업.
    deferred: Option<Turn>,
    /// 끼워 넣지 못해 다음 작업으로 보낼 말.
    backlog: Vec<String>,
    /// 답을 기다리는 `_x.ai/interject`: (번호, 말).
    interjects: HashSet<(u64, String)>,
    /// 끝난 remote 작업.
    finished: HashSet<String>,
    /// 처리되지 않은 끼워 넣은 말이 CLI 안에 남아 있을 수 있다.
    dirty: bool,
    preamble: bool,
    effort: Option<String>,
}

/// 작업이 끝난 까닭.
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
                            // 관리자는 grok에 압축을 보내지 않는다(지원하지 않는다).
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
                // 프로세스가 죽었다.
                agent.kill().await;
                let failure = classify(&[&agent.stderr_text()]);
                self.finish(End::Failed(failure), &Value::Null);
                // 미뤄 둔 작업이 있었으면 그것도 끝낸다.
                self.finish(End::Failed(failure), &Value::Null);
                return;
            };
            if let Some(meta) = self.on_message(&agent, &message) {
                // 멈추는 작업이 끝났다.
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

    /// 프로세스를 끄고 같은 대화를 다시 연다. 멈춘 작업의 `Done`을 보낸다. 실패하면 false.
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
                // 기다리던 말이 사라지지 않게 실패를 알린다.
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

    /// 쉬는 중인데 끼워 넣은 말이 CLI에 남아 있을 수 있으면 true. 바로 다시 켜야 그 말이 돌지 않는다.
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

    /// CLI의 메시지 하나를 처리한다. 멈추는 중인 작업이 끝났으면 그 결과 정보를 돌려준다.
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
                // 미뤄 둔 우리 작업의 말이 오기 시작하면 앞 작업은 끝난 것이다.
                if self.deferred.is_some() && !id.is_empty() && !id.starts_with(REMOTE) {
                    self.finish(End::Ok, &Value::Null);
                }
                // 다른 remote 작업의 말은 지금 답에 섞지 않는다.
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
                // 남은 말이 있으면 취소된 것이 보이는 즉시 끈다.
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

    /// CLI가 스스로 시작한 작업을 알아챈다.
    fn remote(&mut self, id: Option<&str>) {
        let Some(id) = id.filter(|id| id.starts_with(REMOTE) && !self.finished.contains(*id)) else {
            return;
        };
        let remote = Turn { remote: Some(id.to_string()), ..Turn::default() };
        match &self.turn {
            None => self.begin(remote),
            // 방금 보낸 말보다 남은 말이 먼저 돈다. 알린 작업은 그 답에 쓰고 우리 작업은 다음으로 미룬다.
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
        // 이 작업 앞에 끼워 넣은 말은 순서상 모두 처리됐다.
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
        let (status, piece) = match update["sessionUpdate"].as_str().unwrap_or_default() {
            "agent_message_chunk" => ("답변 쓰는 중", update["content"]["text"].as_str()),
            "agent_thought_chunk" => ("생각 중", None),
            "plan" => ("계획 정리하는 중", None),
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

    /// 지금 작업의 `Done`을 보낸다. `meta`에는 CLI가 실제로 돌려준 값만 있다.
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
            // 토큰은 모든 호출의 합이라 한 번만 부른 작업에서만 마지막 호출의 입력을 알 수 있다.
            context: usage["inputTokens"].as_u64().filter(|_| usage["modelCalls"] == 1),
            // grok ACP는 컨텍스트 창 크기를 알려 주지 않는다.
            window: None,
            cursor: None,
        })));
        if let Some(next) = self.deferred.take() {
            self.begin(next);
        }
    }
}

fn tool_status(kind: &str) -> &'static str {
    match kind {
        "execute" => "명령 실행 중",
        "edit" | "delete" | "move" => "파일 고치는 중",
        "read" => "파일 읽는 중",
        "search" => "파일 찾는 중",
        "fetch" => "웹 찾아보는 중",
        "think" => "생각 중",
        _ => "도구 사용 중",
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

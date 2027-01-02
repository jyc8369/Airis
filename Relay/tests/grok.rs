//! Checks the grok adapter with a fake agent. The content of the message decides what the fake does.
use airis_relay::adapter::{Command, Config, Done, Event, Failure, Handle};
use airis_relay::grok;
use airis_relay::work::{WorkKind, WorkUpdate};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;

const FAKE: &str = r#"#!/usr/bin/env python3
import json, os, sys, subprocess, threading, time
log = open("log", "a")
def out(m):
    m["jsonrpc"] = "2.0"
    print(json.dumps(m), flush=True)
def note(method, **params):
    params.setdefault("sessionId", "s1")
    out({"method": method, "params": params})
def update(event, pid="p", **extra):
    note("session/update", update=dict(sessionUpdate=event, **extra), _meta={"promptId": pid})
def say(text, pid="p"):
    update("agent_message_chunk", pid, content={"type": "text", "text": text})
def done(i, reason="end_turn", calls=1):
    out({"id": i, "result": {"stopReason": reason, "_meta": {"modelId": "m1", "inputTokens": 100,
         "reasoningTokens": 7, "usage": {"inputTokens": 100, "reasoningTokens": 7, "modelCalls": calls}}}})
log.write("args " + " ".join(sys.argv[1:]) + "\n")
running, pending, child, leftover = None, [], None, False
if os.path.exists("hang"):
    orphan = subprocess.Popen(["sleep", "60"], start_new_session=True)
    open("pids", "w").write("%d %d" % (os.getpid(), orphan.pid))
    time.sleep(60)
def remote(pid, text):
    note("_x.ai/queue/changed", runningPromptId=pid)
    say(text, pid)
    note("_x.ai/session_notification", update={"sessionUpdate": "turn_completed",
         "prompt_id": pid, "stop_reason": "end_turn"})
for line in sys.stdin:
    m = json.loads(line)
    method, i, p = m.get("method"), m.get("id"), m.get("params", {})
    log.write(json.dumps(m, ensure_ascii=False) + "\n"); log.flush()
    if method == "initialize":
        out({"id": i, "result": {}})
    elif method == "session/new":
        out({"id": i, "result": {"sessionId": "s1"}})
    elif method == "session/load":
        if p["sessionId"] != "s1":
            out({"id": i, "error": {"code": -32603, "message": "Path not found.", "data": {"code": "FS_NOT_FOUND"}}})
            continue
        say("OLD")
        out({"id": i, "result": {}})
    elif method == "session/prompt":
        text = p["prompt"][0]["text"].split("[요청]\n")[-1]
        note("_x.ai/sessions/changed", upserted=[{"sessionId": "s1", "reasoningEffort": "high"}])
        if leftover:
            leftover = False
            remote("remote-turn-2", "LEFTOVER")
        if text == "die":
            say("half"); sys.exit(1)
        if text == "limit":
            out({"id": i, "error": {"code": -32603, "message": "429 Too Many Requests"}})
        elif text == "work":
            update("tool_call", kind="execute", toolCallId="t1", title="run", rawInput={"command": "echo hi", "description": "Say hi"})
            update("tool_call_update", status="in_progress", toolCallId="t1", kind="execute", content=[{"type": "content", "content": {"type": "text", "text": "partial"}}])
            update("tool_call_update", status="completed", toolCallId="t1", kind="execute", content=[{"type": "content", "content": {"type": "text", "text": "hi\n"}}])
            update("tool_call", kind="edit", toolCallId="t2", title="edit", rawInput={"file_path": "/w/f.txt", "old_string": "alpha", "new_string": "beta"})
            update("tool_call_update", status="failed", toolCallId="t2", kind="edit", content=[{"type": "diff", "path": "/w/f.txt", "oldText": "alpha", "newText": "beta"}])
            update("tool_call", kind="fetch", toolCallId="t3", title="fetch")
            update("tool_call_update", status="completed", toolCallId="t3", kind="fetch", content=[{"type": "content", "content": {"type": "text", "text": "page"}}])
            say("done"); done(i)
        elif text.startswith("hold"):
            running = i
            child = subprocess.Popen(["sleep", "60"], start_new_session=True)
            log.write("child %d\n" % child.pid); log.flush()
            update("tool_call", kind="execute")
        elif text == "permit":
            running = i
            out({"id": "perm", "method": "session/request_permission", "params": {"options": [
                {"optionId": "no", "kind": "reject_once"}, {"optionId": "yes", "kind": "allow_once"}]}})
        else:
            say("re:" + text); update("tool_call", kind="read"); say("end"); done(i)
    elif method == "_x.ai/interject":
        if p["text"] == "refuse":
            out({"id": i, "error": {"code": -32601, "message": "Method not found"}})
            say("first"); done(running); running = None
            continue
        out({"id": i, "result": {"result": {"status": "queued"}}})
        if p["text"] == "silent":
            done(running); running = None
            threading.Timer(0.5, remote, ("remote-turn-3", "LEAKED silent")).start()
        elif p["text"] == "behind":
            done(running); running = None; leftover = True
        elif p["text"] == "now":
            say("got now"); done(running, calls=2); running = None
        elif p["text"] == "late":
            done(running); running = None
            note("_x.ai/queue/changed", runningPromptId="remote-turn-1")
            say("late reply", "remote-turn-1")
            note("_x.ai/session_notification", update={"sessionUpdate": "turn_completed",
                 "prompt_id": "remote-turn-1", "stop_reason": "end_turn"})
        else:
            pending.append(p["text"])
    elif method == "session/cancel":
        if running is not None:
            child.kill(); child.wait()
            note("_x.ai/session_notification", update={"sessionUpdate": "turn_completed",
                 "prompt_id": "p", "stop_reason": "cancelled"})
            done(running, "cancelled"); running = None
            for text in pending:
                note("_x.ai/queue/changed", runningPromptId="remote-turn-9")
                say("LEAKED " + text, "remote-turn-9")
    elif method is None:
        say("permission " + m["result"]["outcome"]["optionId"]); done(running); running = None
"#;

fn fake() -> PathBuf {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let path = scratch("bin").join("fake-grok");
        std::fs::write(&path, FAKE).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    })
    .clone()
}

fn scratch(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("grok-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn config(name: &str, session: Option<&str>) -> Config {
    Config {
        bin: fake(),
        cwd: scratch(name),
        session_id: session.map(str::to_string),
        fork: false,
        cut: None,
        ephemeral: false,
        model: Some("m1".into()),
        effort: Some("high".into()),
        prompt: None,
    }
}

fn log(config: &Config) -> String {
    std::fs::read_to_string(config.cwd.join("log")).unwrap()
}

async fn next(handle: &mut Handle) -> Option<Event> {
    tokio::time::timeout(Duration::from_secs(20), handle.events.recv()).await.expect("event timeout")
}

async fn until_done(handle: &mut Handle) -> Done {
    loop {
        if let Event::Done(done) = next(handle).await.expect("events closed") {
            return *done;
        }
    }
}

#[allow(clippy::ok_expect)] // Handle has no Debug.
async fn open(config: &Config) -> Handle {
    let mut handle = grok::start(config.clone()).await.ok().expect("start");
    assert_eq!(next(&mut handle).await, Some(Event::Session("s1".into())));
    handle
}

fn send(handle: &Handle, text: &str) {
    handle.commands.send(Command::Send(text.into())).unwrap();
}

async fn until_tool(handle: &mut Handle) {
    while next(handle).await.expect("events closed") != Event::Status("Running command".into()) {}
}

/// Closing also shuts down the commands the fake started.
async fn close(mut handle: Handle) {
    drop(handle.commands);
    while handle.events.recv().await.is_some() {}
}

fn child_alive(config: &Config) -> bool {
    let log = log(config);
    let pid = log.lines().find_map(|l| l.strip_prefix("child ")).unwrap();
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z"))
}

#[tokio::test]
async fn turn_streams_and_reports() {
    let config = config("turn", None);
    let mut handle = open(&config).await;
    send(&handle, "hi");
    assert_eq!(next(&mut handle).await, Some(Event::TurnStarted));
    let mut text = String::new();
    let done = loop {
        match next(&mut handle).await.unwrap() {
            Event::Text(piece) => text.push_str(&piece),
            Event::Done(done) => break *done,
            _ => {}
        }
    };
    assert!(done.ok);
    assert_eq!(done.text, "re:hi\n\nend");
    assert_eq!(text, done.text);
    assert_eq!(done.model.as_deref(), Some("m1"));
    assert_eq!(done.effort.as_deref(), Some("high"));
    assert_eq!((done.thinking, done.context), (Some(7), Some(100)));
    send(&handle, "again");
    until_done(&mut handle).await;
    let log = log(&config);
    assert!(log.contains("args agent --always-approve --no-leader -m m1 --reasoning-effort high stdio"));
    assert_eq!(log.matches("[안내]").count(), 1);
    handle.commands.send(Command::Close).unwrap();
    assert_eq!(next(&mut handle).await, None);
}

#[tokio::test]
async fn resume_ignores_replay_and_skips_preamble() {
    let config = config("resume", Some("s1"));
    let mut handle = open(&config).await;
    send(&handle, "hi");
    assert_eq!(until_done(&mut handle).await.text, "re:hi\n\nend");
    assert!(!log(&config).contains("[안내]"));
}

#[tokio::test]
async fn unknown_session() {
    let failure = grok::start(config("unknown", Some("nope"))).await.err();
    assert_eq!(failure, Some(Failure::NoSession));
}

#[tokio::test]
async fn interject_joins_running_turn() {
    let config = config("join", None);
    let mut handle = open(&config).await;
    send(&handle, "hold");
    until_tool(&mut handle).await;
    send(&handle, "now");
    let done = until_done(&mut handle).await;
    assert_eq!(done.text, "got now");
    assert_eq!(done.context, None);
    close(handle).await;
    assert!(!child_alive(&config));
}

#[tokio::test]
async fn unconsumed_interject_becomes_next_turn() {
    let config = config("late", None);
    let mut handle = open(&config).await;
    send(&handle, "hold");
    until_tool(&mut handle).await;
    send(&handle, "late");
    assert!(until_done(&mut handle).await.ok);
    assert_eq!(next(&mut handle).await, Some(Event::TurnStarted));
    let done = until_done(&mut handle).await;
    assert!(done.ok);
    assert_eq!(done.text, "late reply");
    close(handle).await;
    assert!(!child_alive(&config));
}

#[tokio::test]
async fn refused_interject_is_queued() {
    let config = config("refuse", None);
    let mut handle = open(&config).await;
    send(&handle, "hold");
    until_tool(&mut handle).await;
    send(&handle, "refuse");
    assert_eq!(until_done(&mut handle).await.text, "first");
    assert_eq!(until_done(&mut handle).await.text, "re:refuse\n\nend");
    close(handle).await;
    assert!(!child_alive(&config));
}

#[tokio::test]
async fn interrupt_keeps_process() {
    let config = config("stop", None);
    let mut handle = open(&config).await;
    handle.commands.send(Command::Interrupt).unwrap();
    send(&handle, "hold");
    until_tool(&mut handle).await;
    handle.commands.send(Command::Interrupt).unwrap();
    let done = until_done(&mut handle).await;
    assert!(done.stopped && !done.ok && done.error.is_none());
    assert!(!child_alive(&config));
    send(&handle, "after");
    assert!(until_done(&mut handle).await.ok);
    assert!(!log(&config).contains("session/load"));
}

#[tokio::test]
async fn interrupt_drops_interjected_text() {
    let config = config("drop", None);
    let mut handle = open(&config).await;
    send(&handle, "hold");
    until_tool(&mut handle).await;
    send(&handle, "keep me out");
    handle.commands.send(Command::Interrupt).unwrap();
    send(&handle, "after");
    let done = until_done(&mut handle).await;
    assert!(done.stopped);
    assert!(!done.text.contains("LEAKED"));
    assert!(!child_alive(&config));
    assert_eq!(next(&mut handle).await, Some(Event::TurnStarted));
    let done = until_done(&mut handle).await;
    assert!(done.ok);
    assert_eq!(done.text, "re:after\n\nend");
    assert!(log(&config).contains("session/load"));
}

#[tokio::test]
async fn permission_is_allowed() {
    let config = config("permit", None);
    let mut handle = open(&config).await;
    send(&handle, "permit");
    assert_eq!(until_done(&mut handle).await.text, "permission yes");
}

#[tokio::test]
async fn errors_and_death() {
    let config = config("errors", None);
    let mut handle = open(&config).await;
    send(&handle, "limit");
    assert_eq!(until_done(&mut handle).await.error, Some(Failure::Limit));
    send(&handle, "die");
    let done = until_done(&mut handle).await;
    assert!(!done.ok);
    assert_eq!(done.text, "half");
    assert_eq!(next(&mut handle).await, None);
}

#[tokio::test]
async fn close_kills_commands() {
    let config = config("close", None);
    let mut handle = open(&config).await;
    send(&handle, "hold");
    until_tool(&mut handle).await;
    drop(handle.commands);
    while handle.events.recv().await.is_some() {}
    assert!(!child_alive(&config));
}

/// If it stops after the work ends but before the remaining message starts, that message does not run.
#[tokio::test]
async fn idle_interrupt_drops_leftover_text() {
    let config = config("idle-stop", None);
    let mut handle = open(&config).await;
    send(&handle, "hold");
    until_tool(&mut handle).await;
    send(&handle, "silent");
    assert!(until_done(&mut handle).await.ok);
    handle.commands.send(Command::Interrupt).unwrap();
    let extra = tokio::time::timeout(Duration::from_secs(2), handle.events.recv()).await;
    assert!(extra.is_err(), "{extra:?}");
    send(&handle, "after");
    assert_eq!(until_done(&mut handle).await.text, "re:after\n\nend");
    assert!(log(&config).contains("session/load"));
    close(handle).await;
}

#[tokio::test]
async fn leftover_answer_is_not_mixed_with_next_message() {
    let config = config("behind", None);
    let mut handle = open(&config).await;
    send(&handle, "hold");
    until_tool(&mut handle).await;
    send(&handle, "behind");
    assert!(until_done(&mut handle).await.ok);
    send(&handle, "next");
    assert_eq!(next(&mut handle).await, Some(Event::TurnStarted));
    assert_eq!(until_done(&mut handle).await.text, "LEFTOVER");
    assert_eq!(next(&mut handle).await, Some(Event::TurnStarted));
    assert_eq!(until_done(&mut handle).await.text, "re:next\n\nend");
    close(handle).await;
}

fn running_pids(dir: &std::path::Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("pids"))
        .unwrap()
        .split(' ')
        .filter(|pid| std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z")))
        .map(str::to_string)
        .collect()
}

#[tokio::test]
async fn abandoned_start_kills_everything() {
    let config = config("hang", None);
    std::fs::write(config.cwd.join("hang"), "").unwrap();
    let started = tokio::time::timeout(Duration::from_secs(2), grok::start(config.clone())).await;
    assert!(started.is_err());
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(running_pids(&config.cwd), Vec::<String>::new());
}

#[tokio::test]
async fn tool_calls_report_work_when_they_finish() {
    let config = config("work", None);
    let mut h = open(&config).await;
    send(&h, "work");
    let mut seen = Vec::new();
    let done = loop {
        match next(&mut h).await.expect("events closed") {
            Event::Done(done) => break *done,
            event => seen.push(event),
        }
    };
    assert_eq!(done.text, "done");
    let all: Vec<WorkUpdate> = seen
        .iter()
        .filter_map(|e| match e {
            Event::Work(w) => Some((**w).clone()),
            _ => None,
        })
        .collect();
    // Each call is sent when it starts and again when it finishes. The in-progress update is not a result.
    assert_eq!(all.len(), 6, "{all:?}");
    let at = |i: u64| all.iter().filter(|w| w.index == i).cloned().collect::<Vec<_>>();
    let run = at(0);
    assert_eq!((run[0].kind, run[0].title.as_str(), run[0].ok), (WorkKind::Command, "Say hi", None));
    assert_eq!(run[1].ok, Some(true));
    assert_eq!(run[1].detail.output.as_ref().unwrap().text, "hi\n");
    let edit = at(1);
    assert_eq!((edit[1].kind, edit[1].path.as_deref(), edit[1].ok), (WorkKind::Edit, Some("/w/f.txt"), Some(false)));
    assert_eq!((edit[1].added, edit[1].removed), (Some(1), Some(1)));
    let fetch = at(2);
    assert_eq!((fetch[0].kind, fetch[1].ok), (WorkKind::Web, Some(true)));
    assert_eq!(fetch[1].detail.output.as_ref().unwrap().text, "page");
    close(h).await;
}

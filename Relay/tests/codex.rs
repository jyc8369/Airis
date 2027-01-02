//! Tests the codex adapter with a fake app-server.
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use airis_relay::adapter::{Command, Config, Done, Event, Failure, Handle};
use airis_relay::codex::start;
use airis_relay::work::{WorkKind, WorkUpdate};
use serde_json::Value;

const FAKE: &str = r#"#!/usr/bin/env python3
import json, os, subprocess, sys, threading, time
lock = threading.Lock()

def send(o):
    with lock:
        sys.stdout.write(json.dumps(o) + "\n")
        sys.stdout.flush()

def note(method, **params):
    params.setdefault("threadId", "th-1")
    send({"method": method, "params": params})

turn = None
count = 0
child = None
leftover = None

if os.path.exists("hang"):
    orphan = subprocess.Popen(["sleep", "60"], start_new_session=True)
    open("pids", "w").write("%d %d" % (os.getpid(), orphan.pid))
    time.sleep(60)

def auto_turn():
    note("turn/started", turn={"id": "turn-left", "status": "inProgress", "items": []})

def finish(status, error=None):
    global turn
    note("turn/completed", turn={"id": turn, "status": status, "items": [], "error": error})
    turn = None

def say(text, item="m1"):
    note("item/agentMessage/delta", turnId=turn, itemId=item, delta=text)
    note("item/completed", turnId=turn, item={"type": "agentMessage", "id": item, "text": text})

for line in sys.stdin:
    m = json.loads(line)
    with open("log.jsonl", "a") as f:
        f.write(line)
    method, rid, p = m.get("method"), m.get("id"), m.get("params", {})
    if method == "initialize":
        send({"id": rid, "result": {}})
    elif method in ("thread/start", "thread/resume"):
        if p.get("threadId") == "gone":
            send({"id": rid, "error": {"code": -32600, "message": "no rollout found for thread id gone"}})
            continue
        send({"id": rid, "result": {"model": "fake-model", "reasoningEffort": "low",
              "thread": {"id": "th-1", "path": os.path.abspath("rollout.jsonl")}}})
    elif method == "turn/start":
        count += 1
        turn = "turn-%d" % count
        text = " ".join(i["text"] for i in p["input"])
        with open("rollout.jsonl", "a") as f:
            f.write(json.dumps({"type": "turn_context", "payload": {"turn_id": turn,
                    "model": "rolled-model", "effort": p.get("effort", "high")}}) + "\n")
        if leftover == "before-reply":
            leftover = None
            auto_turn()
        send({"id": rid, "result": {"turn": {"id": turn, "status": "inProgress", "items": []}}})
        note("turn/started", turn={"id": turn, "status": "inProgress", "items": []})
        if "DIE" in text:
            sys.stderr.write("rate limit reached\n")
            sys.exit(1)
        elif "FAIL" in text:
            finish("failed", {"message": "x", "codexErrorInfo": "usageLimitExceeded"})
        elif "ASK" in text:
            send({"id": "srv-1", "method": "item/commandExecution/requestApproval",
                  "params": {"threadId": "th-1", "turnId": turn}})
        elif "WORK" in text:
            cmd = "/bin/bash -lc 'echo hi && export API_TOKEN=secret123'"
            note("item/started", turnId=turn, item={"type": "commandExecution", "id": "c1", "command": cmd, "status": "inProgress", "aggregatedOutput": None, "exitCode": None})
            note("item/completed", turnId=turn, item={"type": "commandExecution", "id": "c1", "command": cmd, "status": "completed", "aggregatedOutput": "hi\n", "exitCode": 0})
            note("item/completed", turnId=turn, item={"type": "fileChange", "id": "f1", "status": "completed",
                 "changes": [{"path": "/w/f.txt", "kind": {"type": "update"}, "diff": "@@ -1 +1 @@\n-alpha\n+beta\n"}]})
            note("item/started", turnId=turn, item={"type": "mcpToolCall", "id": "mcp-1", "server": "github", "tool": "create_issue", "status": "inProgress"})
            note("item/completed", turnId=turn, item={"type": "mcpToolCall", "id": "mcp-1", "server": "github", "tool": "create_issue", "status": "failed", "error": "boom"})
            say("done")
            finish("completed")
        elif "HOLD" in text:
            child = subprocess.Popen(["sleep", "60"], start_new_session=True)
            with open("child.pid", "w") as f:
                f.write(str(child.pid))
            note("item/started", turnId=turn, item={"type": "commandExecution", "id": "c1"})
        else:
            note("item/agentMessage/delta", threadId="other", turnId="o", itemId="x", delta="NOISE")
            note("item/started", turnId=turn, item={"type": "reasoning", "id": "r"})
            usage = {"total": {"totalTokens": 50}, "last": {"inputTokens": 40, "reasoningOutputTokens": 7},
                     "modelContextWindow": 200000}
            note("thread/tokenUsage/updated", turnId=turn, tokenUsage=usage)
            note("thread/tokenUsage/updated", turnId=turn, tokenUsage=usage)
            note("item/completed", turnId=turn, item={"type": "contextCompaction", "id": "cc"})
            say("answer %d" % count)
            finish("completed")
    elif method == "turn/steer":
        text = p["input"][0]["text"]
        if "LEFT" in text:
            send({"id": rid, "result": {"turnId": turn}})
            if "STOPPING" in text:
                leftover = "on-interrupt"
                note("item/started", turnId=turn, item={"type": "fileChange", "id": "f"})
            else:
                finish("completed")
                if "NEXT" in text:
                    leftover = "before-reply"
                else:
                    threading.Timer(0.3, auto_turn).start()
        elif "SLOWERR" in text:
            finish("completed")
            threading.Timer(0.3, send, ({"id": rid, "error": {"code": -32600, "message": "no active turn to steer"}},)).start()
        elif "KEEP" in text:
            send({"id": rid, "result": {"turnId": turn}})
            note("item/started", turnId=turn, item={"type": "fileChange", "id": "f"})
        elif "LATE" in text:
            finish("completed")
            send({"id": rid, "error": {"code": -32600, "message": "no active turn to steer"}})
        else:
            send({"id": rid, "result": {"turnId": turn}})
            say("steered " + text)
            finish("completed")
    elif method == "turn/interrupt":
        send({"id": rid, "result": {}})
        if turn and p["turnId"] == turn and leftover == "on-interrupt":
            leftover = None
            finish("completed")
            auto_turn()
        elif turn and p["turnId"] == turn:
            finish("interrupted")
    elif method == "thread/backgroundTerminals/clean":
        if child:
            child.kill()
            child.wait()
            child = None
        send({"id": rid, "result": {}})
    elif rid == "srv-1":
        say("decision " + m["result"]["decision"])
        finish("completed")
"#;

fn fake() -> &'static Path {
    static PATH: OnceLock<PathBuf> = OnceLock::new();
    PATH.get_or_init(|| {
        let path = temp_dir().join("fake-codex");
        std::fs::write(&path, FAKE).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    })
}

fn temp_dir() -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "codex-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn config(dir: &Path) -> Config {
    Config {
        bin: fake().into(),
        cwd: dir.into(),
        ..Config::default()
    }
}

async fn next(h: &mut Handle) -> Option<Event> {
    tokio::time::timeout(Duration::from_secs(20), h.events.recv())
        .await
        .expect("no event")
}

/// Events up to Done.
async fn turn(h: &mut Handle) -> (Vec<Event>, Done) {
    let mut seen = Vec::new();
    loop {
        match next(h).await.expect("closed") {
            Event::Done(done) => return (seen, *done),
            event => seen.push(event),
        }
    }
}

fn send(h: &Handle, text: &str) {
    h.commands.send(Command::Send(text.into())).unwrap();
}

async fn until_running(h: &mut Handle) {
    while !matches!(next(h).await, Some(Event::Status(_))) {}
}

/// Waits for close and cleanup to finish. Simply ending would shut the runtime down first.
async fn close(mut h: Handle) {
    h.commands.send(Command::Close).unwrap();
    while next(&mut h).await.is_some() {}
}

fn log(dir: &Path, method: &str) -> Vec<Value> {
    std::fs::read_to_string(dir.join("log.jsonl"))
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .filter(|m| m["method"] == method)
        .collect()
}

fn alive(dir: &Path) -> bool {
    let pid = std::fs::read_to_string(dir.join("child.pid")).unwrap();
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .is_ok_and(|s| !s.rsplit_once(") ").unwrap().1.starts_with('Z'))
}

#[tokio::test]
async fn new_thread_turns() {
    let dir = temp_dir();
    let mut h = start(config(&dir)).await.unwrap();
    assert_eq!(next(&mut h).await, Some(Event::Session("th-1".into())));
    send(&h, "hello");
    let (events, done) = turn(&mut h).await;
    assert_eq!(events[0], Event::TurnStarted);
    assert!(events.contains(&Event::Text("answer 1".into())));
    assert!(events.contains(&Event::Status("Thinking".into())));
    // Automatic compaction arrives as a `contextCompaction` item.
    assert!(events.contains(&Event::Compacted), "{events:?}");
    assert_eq!(
        done,
        Done {
            ok: true,
            text: "answer 1".into(),
            model: Some("rolled-model".into()),
            effort: Some("high".into()),
            thinking: Some(7),
            context: Some(40),
            window: Some(200000),
            cursor: Some("turn-1".into()),
            ..Done::default()
        }
    );
    send(&h, "again");
    assert_eq!(turn(&mut h).await.1.text, "answer 2");

    let starts = log(&dir, "turn/start");
    let first = starts[0]["params"]["input"][0]["text"].as_str().unwrap();
    assert!(first.starts_with("[안내] 소유자가 개인 앱으로") && first.ends_with("[요청]\nhello"));
    assert_eq!(starts[1]["params"]["input"][0]["text"], "again");
    let params = &log(&dir, "thread/start")[0]["params"];
    assert_eq!(params["approvalPolicy"], "never");
    assert_eq!(params["sandbox"], "danger-full-access");
    assert_eq!(log(&dir, "initialized").len(), 1);

    h.commands.send(Command::Close).unwrap();
    assert_eq!(next(&mut h).await, None);
}

#[tokio::test]
async fn resume_without_preamble_and_missing_session() {
    let dir = temp_dir();
    let mut c = config(&dir);
    c.session_id = Some("th-1".into());
    c.effort = Some("medium".into());
    let mut h = start(c.clone()).await.unwrap();
    next(&mut h).await;
    send(&h, "hi");
    assert_eq!(turn(&mut h).await.1.effort, Some("medium".into()));
    assert_eq!(
        log(&dir, "turn/start")[0]["params"]["input"][0]["text"],
        "hi"
    );
    assert_eq!(log(&dir, "thread/resume")[0]["params"]["threadId"], "th-1");

    c.session_id = Some("gone".into());
    assert_eq!(start(c).await.err(), Some(Failure::NoSession));
}

#[tokio::test]
async fn steer_and_late_steer() {
    let dir = temp_dir();
    let mut h = start(config(&dir)).await.unwrap();
    next(&mut h).await;
    send(&h, "HOLD");
    // A message sent before the number is known is inserted as well.
    send(&h, "more");
    let (_, done) = turn(&mut h).await;
    assert_eq!(done.text, "steered more");
    assert_eq!(
        log(&dir, "turn/steer")[0]["params"]["expectedTurnId"],
        "turn-1"
    );

    send(&h, "HOLD");
    until_running(&mut h).await;
    send(&h, "LATE");
    assert!(turn(&mut h).await.1.ok);
    let (events, done) = turn(&mut h).await;
    assert_eq!(events[0], Event::TurnStarted);
    assert!(done.ok);
    assert_eq!(
        log(&dir, "turn/start")[2]["params"]["input"][0]["text"],
        "LATE"
    );
    close(h).await;
}

#[tokio::test]
async fn interrupt_kills_commands_and_keeps_thread() {
    let dir = temp_dir();
    let mut h = start(config(&dir)).await.unwrap();
    next(&mut h).await;
    h.commands.send(Command::Interrupt).unwrap(); // Does nothing while idle.
    send(&h, "HOLD");
    until_running(&mut h).await;
    assert!(alive(&dir));
    h.commands.send(Command::Interrupt).unwrap();
    let (_, done) = turn(&mut h).await;
    assert!(done.stopped && !done.ok && done.error.is_none());
    assert!(!alive(&dir));
    assert_eq!(log(&dir, "turn/interrupt").len(), 1);
    send(&h, "next");
    assert!(turn(&mut h).await.1.ok);

    // Even if it stops before the number is known, it stops, and the inserted message is discarded.
    send(&h, "HOLD");
    send(&h, "dropped");
    h.commands.send(Command::Interrupt).unwrap();
    assert!(turn(&mut h).await.1.stopped);
    assert!(log(&dir, "turn/steer").is_empty());
    send(&h, "last");
    assert!(turn(&mut h).await.1.ok);
}

#[tokio::test]
async fn unread_steer_is_cancelled_in_next_turn() {
    let dir = temp_dir();
    let mut h = start(config(&dir)).await.unwrap();
    next(&mut h).await;
    send(&h, "HOLD");
    until_running(&mut h).await;
    send(&h, "KEEP");
    until_running(&mut h).await;
    h.commands.send(Command::Interrupt).unwrap();
    assert!(turn(&mut h).await.1.stopped);
    send(&h, "after");
    assert!(turn(&mut h).await.1.ok);
    send(&h, "later");
    assert!(turn(&mut h).await.1.ok);
    let starts = log(&dir, "turn/start");
    let text = |n: usize| {
        starts[n]["params"]["input"][0]["text"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    assert!(text(1).contains("취소되었습니다") && text(1).ends_with("after"));
    assert_eq!(text(2), "later");
}

#[tokio::test]
async fn failures_and_server_requests() {
    let dir = temp_dir();
    let mut h = start(config(&dir)).await.unwrap();
    next(&mut h).await;
    send(&h, "FAIL");
    assert_eq!(turn(&mut h).await.1.error, Some(Failure::Limit));
    send(&h, "ASK");
    assert_eq!(turn(&mut h).await.1.text, "decision accept");
    send(&h, "DIE");
    let (_, done) = turn(&mut h).await;
    assert!(!done.ok && !done.stopped);
    assert_eq!(done.error, Some(Failure::Limit));
    assert_eq!(next(&mut h).await, None);
}

#[tokio::test]
async fn close_kills_everything() {
    let dir = temp_dir();
    let mut h = start(config(&dir)).await.unwrap();
    next(&mut h).await;
    send(&h, "HOLD");
    until_running(&mut h).await;
    let Handle {
        commands,
        mut events,
    } = h;
    drop(commands);
    let mut done = None;
    while let Some(event) = events.recv().await {
        if let Event::Done(d) = event {
            done = Some(d);
        }
    }
    assert!(done.unwrap().stopped);
    assert!(!alive(&dir));
}

/// Inserts `steer` into a HOLD task and waits until that task ends.
async fn finished_with(dir: &Path, steer: &str) -> Handle {
    let mut h = start(config(dir)).await.unwrap();
    next(&mut h).await;
    send(&h, "HOLD");
    until_running(&mut h).await;
    send(&h, steer);
    assert!(turn(&mut h).await.1.ok);
    h
}

async fn silent(h: &mut Handle) {
    let extra = tokio::time::timeout(Duration::from_secs(1), h.events.recv()).await;
    assert!(extra.is_err(), "{extra:?}");
}

fn interrupted(dir: &Path, id: &str) -> bool {
    log(dir, "turn/interrupt").iter().any(|m| m["params"]["turnId"] == id)
}

#[tokio::test]
async fn idle_interrupt_suppresses_leftover_turn() {
    let dir = temp_dir();
    let mut h = finished_with(&dir, "LEFT").await;
    h.commands.send(Command::Interrupt).unwrap();
    silent(&mut h).await;
    assert!(interrupted(&dir, "turn-left"));
    close(h).await;
}

#[tokio::test]
async fn idle_interrupt_drops_late_steer_error() {
    let dir = temp_dir();
    let mut h = finished_with(&dir, "SLOWERR").await;
    h.commands.send(Command::Interrupt).unwrap();
    silent(&mut h).await;
    assert_eq!(log(&dir, "turn/start").len(), 1);
    close(h).await;
}

#[tokio::test]
async fn completion_during_stop_suppresses_leftover_turn() {
    let dir = temp_dir();
    let mut h = start(config(&dir)).await.unwrap();
    next(&mut h).await;
    send(&h, "HOLD");
    until_running(&mut h).await;
    send(&h, "LEFT STOPPING");
    until_running(&mut h).await;
    h.commands.send(Command::Interrupt).unwrap();
    turn(&mut h).await;
    silent(&mut h).await;
    assert!(interrupted(&dir, "turn-left"));
    send(&h, "after");
    assert_eq!(turn(&mut h).await.1.text, "answer 2");
    close(h).await;
}

#[tokio::test]
async fn leftover_announced_before_next_turn_is_suppressed() {
    let dir = temp_dir();
    let mut h = finished_with(&dir, "LEFT NEXT").await;
    h.commands.send(Command::Interrupt).unwrap();
    send(&h, "after");
    let done = turn(&mut h).await.1;
    assert!(done.ok);
    assert_eq!(done.text, "answer 2");
    // Even if a stop request was sent, the fake CLI may not have written yet.
    tokio::time::timeout(Duration::from_secs(5), async {
        while !interrupted(&dir, "turn-left") {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("turn-left not interrupted");
    close(h).await;
}

#[tokio::test]
async fn abandoned_start_kills_everything() {
    let dir = temp_dir();
    std::fs::write(dir.join("hang"), "").unwrap();
    let started = tokio::time::timeout(Duration::from_secs(2), start(config(&dir))).await;
    assert!(started.is_err());
    tokio::time::sleep(Duration::from_millis(300)).await;
    let pids = std::fs::read_to_string(dir.join("pids")).unwrap();
    for pid in pids.split(' ') {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"));
        assert!(!stat.is_ok_and(|s| !s.contains(") Z")), "{pid} alive");
    }
}

#[tokio::test]
async fn work_items_follow_their_results() {
    let dir = temp_dir();
    let mut h = start(config(&dir)).await.unwrap();
    send(&h, "WORK");
    let (seen, done) = turn(&mut h).await;
    assert_eq!(done.text, "done");
    let all: Vec<WorkUpdate> = seen
        .iter()
        .filter_map(|e| match e {
            Event::Work(w) => Some((**w).clone()),
            _ => None,
        })
        .collect();
    // Command (index 0), file change (index 1, one row per file), MCP call (index 2). Starts and results share an index.
    assert_eq!(all.len(), 5, "{all:?}");
    let command: Vec<_> = all.iter().filter(|w| w.index == 0).collect();
    assert_eq!((command[0].kind, command[0].ok), (WorkKind::Command, None));
    assert_eq!(command[1].ok, Some(true));
    assert_eq!(command[1].detail.command.as_ref().unwrap().text, "echo hi && export API_TOKEN=***");
    assert_eq!(command[1].detail.output.as_ref().unwrap().text, "hi\n");
    let edit = all.iter().find(|w| w.index == 1).unwrap();
    assert_eq!((edit.kind, edit.path.as_deref(), edit.ok), (WorkKind::Edit, Some("/w/f.txt"), Some(true)));
    assert_eq!((edit.added, edit.removed), (Some(1), Some(1)));
    let mcp: Vec<_> = all.iter().filter(|w| w.index == 2).collect();
    assert_eq!((mcp[0].kind, mcp[0].title.as_str()), (WorkKind::Mcp, "github: create_issue"));
    assert_eq!(mcp[1].ok, Some(false));
    close(h).await;
}


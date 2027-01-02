//! Tests the claude adapter with a fake CLI. For the real CLI tests, use `cargo test --test claude -- --ignored`.
use airis_relay::adapter::{AgentUpdate, Command, Config, Done, Event, Failure, Handle};
use airis_relay::claude;
use airis_relay::work::{WorkKind, WorkUpdate};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;
use tokio::time::timeout;

const FAKE: &str = r#"#!/usr/bin/env python3
import json, os, subprocess, sys, time
def out(o):
    print(json.dumps(o), flush=True)
args = sys.argv[1:]
open('args', 'w').write(' '.join(args))
sid = args[args.index('--resume') + 1] if '--resume' in args else 'sess-1'
if sid == 'gone':
    out({'type': 'result', 'subtype': 'error_during_execution', 'is_error': True, 'session_id': 'bogus',
         'startup_failure_reason': 'resume_target_not_found', 'errors': ['No conversation found']})
    sys.exit(1)
def life(u, s):
    out({'type': 'command_lifecycle', 'command_uuid': u, 'state': s, 'session_id': sid})
def init():
    out({'type': 'system', 'subtype': 'init', 'model': 'fake-init', 'session_id': sid})
def say(*blocks, **more):
    out(dict({'type': 'assistant', 'parent_tool_use_id': None, 'session_id': sid, 'message': {
        'model': 'fake-model', 'content': list(blocks),
        'usage': {'input_tokens': 1, 'cache_creation_input_tokens': 20, 'cache_read_input_tokens': 300}}}, **more))
def text(t):
    say({'type': 'text', 'text': t})
def result(t='', sub='success', err=False, think=7):
    out({'type': 'result', 'subtype': sub, 'is_error': err, 'result': t, 'session_id': sid,
         'usage': {'output_tokens_details': {'thinking_tokens': think}}})
current, queued, mode = None, [], ''
for raw in sys.stdin:
    m = json.loads(raw)
    if m['type'] == 'control_request':
        rid = m['request_id']
        assert m['request'] == {'subtype': 'interrupt', 'cancel_queued': True}
        if mode == 'mute':
            continue
        if mode == 'old':
            out({'type': 'control_response', 'response': {'subtype': 'success', 'request_id': rid,
                 'response': {'still_queued': queued}}})
            continue
        for u in queued:
            life(u, 'cancelled')
        out({'type': 'control_response', 'response': {'subtype': 'success', 'request_id': rid,
             'response': {'still_queued': [], 'cancelled': queued}}})
        queued = []
        if current:
            time.sleep(0.2)
            result(sub='error_during_execution', err=True, think=0)
            life(current, 'cancelled')
            current = None
        continue
    u, t = m['uuid'], m['message']['content']
    life(u, 'queued')
    if current is None:
        if t == 'unstarted':
            queued.append(u)
            continue
        if t == 'die':
            life(u, 'started'); init()
            sys.stderr.write('API Error: usage limit reached\n')
            sys.exit(1)
        current, mode = u, t
        life(u, 'started'); init()
        if t == 'stale':
            sys.stderr.write('API Error: usage limit reached\n')
            text('ok'); result('ok'); life(u, 'completed')
            time.sleep(0.3)
            sys.exit(1)
        if t in ('hold', 'mute', 'old'):
            say({'type': 'tool_use', 'name': 'Bash', 'input': {'command': 'secret'}})
            p = subprocess.Popen(['sleep', '60'], start_new_session=True)
            open('pid', 'w').write(str(p.pid))
            continue
        if t == 'login':
            say({'type': 'text', 'text': 'Not logged in · Please run /login'}, error='authentication_failed')
            result('Not logged in · Please run /login', err=True)
        elif t == 'agents':
            say({'type': 'tool_use', 'id': 'toolu_a', 'name': 'Task', 'input': {'description': '자료 조사', 'subagent_type': 'general'}})
            say({'type': 'tool_use', 'id': 'toolu_r', 'name': 'Read', 'input': {}}, parent_tool_use_id='toolu_a')
            out({'type': 'user', 'session_id': sid, 'parent_tool_use_id': 'toolu_a', 'message': {'role': 'user', 'content': [{'type': 'tool_result', 'tool_use_id': 'toolu_r', 'content': 'x'}]}})
            out({'type': 'user', 'session_id': sid, 'message': {'role': 'user', 'content': [{'type': 'tool_result', 'tool_use_id': 'toolu_a', 'content': 'done'}]}})
            text('ok')
            out({'type': 'result', 'subtype': 'success', 'is_error': False, 'result': 'ok', 'session_id': sid, 'usage': {}, 'modelUsage': {'fake-model': {'contextWindow': 200000}}})
        elif t == 'work':
            text('Before.')
            say({'type': 'tool_use', 'id': 'toolu_b1', 'name': 'Bash', 'input': {'command': 'echo hi && export API_TOKEN=secret123', 'description': 'Say hi'}})
            out({'type': 'user', 'session_id': sid, 'message': {'role': 'user', 'content': [{'type': 'tool_result', 'tool_use_id': 'toolu_b1', 'content': 'hi\n', 'is_error': False}]}})
            say({'type': 'tool_use', 'id': 'toolu_e1', 'name': 'Edit', 'input': {'file_path': '/w/f.txt', 'old_string': 'alpha', 'new_string': 'beta'}})
            out({'type': 'user', 'session_id': sid, 'message': {'role': 'user', 'content': [{'type': 'tool_result', 'tool_use_id': 'toolu_e1', 'content': 'no match', 'is_error': True}]}})
            say({'type': 'tool_use', 'id': 'toolu_r1', 'name': 'Read', 'input': {'file_path': '/w/.env'}})
            out({'type': 'user', 'session_id': sid, 'message': {'role': 'user', 'content': [{'type': 'tool_result', 'tool_use_id': 'toolu_r1', 'content': 'SECRET=1', 'is_error': False}]}})
            say({'type': 'tool_use', 'id': 'toolu_m1', 'name': 'mcp__github__create_issue', 'input': {'title': 'x'}})
            out({'type': 'user', 'session_id': sid, 'message': {'role': 'user', 'content': [{'type': 'tool_result', 'tool_use_id': 'toolu_m1', 'content': [{'type': 'text', 'text': 'ok'}], 'is_error': False}]}})
            say({'type': 'tool_use', 'id': 'toolu_a1', 'name': 'Agent', 'input': {'description': 'Check tests', 'subagent_type': 'general'}})
            out({'type': 'user', 'session_id': sid, 'message': {'role': 'user', 'content': [{'type': 'tool_result', 'tool_use_id': 'toolu_a1', 'content': [{'type': 'text', 'text': '  <tools-used-before-summary>Read</tools-used-before-summary>\n[Subagent hand-back] frame\n  The report follows:\n  Done\nagentId: x'}], 'is_error': False}]}})
            text('After.')
            result('After.')
        elif t == 'nested':
            say({'type': 'tool_use', 'id': 'toolu_p', 'name': 'Task', 'input': {'description': '바깥 작업', 'model': 'haiku'}})
            say({'type': 'tool_use', 'id': 'toolu_c', 'name': 'Agent', 'input': {'description': '안쪽 작업', 'model': 'sonnet'}}, parent_tool_use_id='toolu_p')
            say({'type': 'tool_use', 'id': 'toolu_r', 'name': 'Read', 'input': {}}, parent_tool_use_id='toolu_c')
            out({'type': 'user', 'session_id': sid, 'parent_tool_use_id': 'toolu_c', 'message': {'role': 'user', 'content': [{'type': 'tool_result', 'tool_use_id': 'toolu_r', 'content': 'x'}]}})
            out({'type': 'user', 'session_id': sid, 'parent_tool_use_id': 'toolu_p', 'message': {'role': 'user', 'content': [{'type': 'tool_result', 'tool_use_id': 'toolu_c', 'is_error': True, 'content': 'boom'}]}})
            out({'type': 'user', 'session_id': sid, 'message': {'role': 'user', 'content': [{'type': 'tool_result', 'tool_use_id': 'toolu_p', 'content': 'done'}]}})
            text('ok')
            result('ok')
        elif t == 'background':
            # The order the real CLI (2.1.358) writes a background agent in, and then its resume.
            def sys_(sub, **k):
                out(dict({'type': 'system', 'subtype': sub, 'session_id': sid}, **k))
            def launch(tool, name, inp):
                init()
                say({'type': 'tool_use', 'id': tool, 'name': name, 'input': inp})
                sys_('background_tasks_changed', tasks=[{'task_id': 'k1'}])
                sys_('task_started', task_id='k1', tool_use_id=tool, task_type='local_agent', is_backgrounded=True, description='background work')
                out({'type': 'user', 'session_id': sid, 'message': {'role': 'user', 'content': [{'type': 'tool_result', 'tool_use_id': tool, 'content': 'launched'}]}})
                text('ok'); result('ok')
            def finish(tool):
                say({'type': 'tool_use', 'id': 'toolu_r', 'name': 'Read', 'input': {}}, parent_tool_use_id='toolu_bg')
                sys_('task_notification', task_id='k1', tool_use_id=tool, status='completed')
                sys_('background_tasks_changed', tasks=[])
                init(); text('report'); result('report')
            launch('toolu_bg', 'Agent', {'description': 'background work'})
            finish('toolu_bg')
            launch('toolu_send', 'SendMessage', {'to': 'k1'})
            finish('toolu_send')
        elif t == 'replay':
            out({'type': 'result', 'subtype': 'success', 'is_error': False, 'result': '', 'num_turns': 0, 'origin': {'kind': 'task-notification'}, 'session_id': sid, 'usage': {}})
            time.sleep(0.1); init(); text('real'); result('real')
        elif t == 'twice':
            text('first part'); say({'type': 'tool_use', 'id': 'toolu_t', 'name': 'Bash', 'input': {'command': 'true'}})
            out({'type': 'user', 'session_id': sid, 'message': {'role': 'user', 'content': [{'type': 'tool_result', 'tool_use_id': 'toolu_t', 'content': ''}]}})
            text('last part'); result('last part')
        elif t == '/compact':
            out({'type': 'system', 'subtype': 'compact_boundary', 'session_id': sid, 'compact_metadata': {'trigger': 'manual', 'pre_tokens': 900}})
            result('')
        elif t == 'effort':
            path = open('session_path').read()
            open(path, 'a').write(json.dumps({'type': 'assistant', 'effort': 'xhigh'}) + '\n')
            text('ok'); result('ok')
        else:
            sys.stdout.write('x' * (9 * 1024 * 1024) + '\nnot json\n')
            say({'type': 'thinking'})
            text('echo ' + t); result('echo ' + t)
        life(u, 'completed')
        current = None
    elif t == 'absorb':
        life(u, 'started'); text('first'); text('both'); result('both')
        life(u, 'completed'); life(current, 'completed')
        current = None
    elif t == 'late':
        text('one'); result('one'); life(current, 'completed')
        life(u, 'started'); init(); text('two'); result('two'); life(u, 'completed')
        current = None
    else:
        queued.append(u)
"#;

static ROOT: LazyLock<PathBuf> = LazyLock::new(|| {
    let root = std::env::temp_dir().join(format!("airis-claude-test-{}", std::process::id()));
    std::fs::create_dir_all(root.join("sessions")).unwrap();
    let bin = root.join("fake");
    std::fs::write(&bin, FAKE).unwrap();
    std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
    // SAFETY: changed once, before the adapter starts; other threads wait for this initialization.
    unsafe { std::env::set_var("AIRIS_CLAUDE_SESSIONS", root.join("sessions")) };
    root
});

fn dir(name: &str) -> PathBuf {
    let dir = ROOT.join(name);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

async fn fake(cwd: &Path, session: Option<&str>) -> Handle {
    let config = Config {
        bin: ROOT.join("fake"),
        cwd: cwd.into(),
        session_id: session.map(Into::into),
        ..Config::default()
    };
    // If another test is using the fake CLI, exec may fail briefly (ETXTBSY).
    for _ in 0..50 {
        if let Ok(handle) = claude::start(config.clone()).await {
            return handle;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("start");
}

fn send(handle: &Handle, text: &str) {
    handle.commands.send(Command::Send(text.into())).unwrap();
}

async fn next(handle: &mut Handle) -> Option<Event> {
    timeout(Duration::from_secs(90), handle.events.recv())
        .await
        .expect("event timeout")
}

/// Events up to the next `Done`.
async fn turn(handle: &mut Handle) -> (Vec<Event>, Done) {
    let mut seen = Vec::new();
    loop {
        match next(handle).await.expect("closed") {
            Event::Done(done) => return (seen, *done),
            event => seen.push(event),
        }
    }
}

async fn until_status(handle: &mut Handle, status: &str) {
    while next(handle).await.expect("closed") != Event::Status(status.into()) {}
}

/// Waits for the adapter to also collect and end the commands it ran.
async fn close(mut handle: Handle) {
    handle.commands.send(Command::Close).unwrap();
    while next(&mut handle).await.is_some() {}
}

fn starts(events: &[Event]) -> usize {
    events.iter().filter(|e| **e == Event::TurnStarted).count()
}

async fn child_pid(cwd: &Path) -> i32 {
    for _ in 0..200 {
        if let Some(pid) = std::fs::read_to_string(cwd.join("pid"))
            .ok()
            .and_then(|s| s.parse().ok())
        {
            return pid;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("no pid");
}

fn alive(pid: i32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|s| !s.contains(") Z"))
}

#[tokio::test]
async fn turns_report_what_was_seen() {
    let cwd = dir("basic");
    let config = Config {
        bin: ROOT.join("fake"),
        cwd: cwd.clone(),
        model: Some("m".into()),
        effort: Some("low".into()),
        ..Config::default()
    };
    drop(fake(&dir("basic-warmup"), None).await); // Use a different folder so that late-written args do not overwrite the ones below.
    let mut h = claude::start(config).await.unwrap();
    send(&h, "a");
    let (seen, done) = turn(&mut h).await;
    assert_eq!(seen[0], Event::TurnStarted);
    assert!(seen.contains(&Event::Session("sess-1".into())));
    assert!(seen.contains(&Event::Text("echo a".into())));
    assert!(done.ok && !done.stopped && done.error.is_none());
    assert_eq!(done.text, "echo a");
    assert_eq!(done.model.as_deref(), Some("fake-model"));
    assert_eq!(
        (done.thinking, done.context, done.effort),
        (Some(7), Some(321), None)
    );
    send(&h, "b");
    let (seen, done) = turn(&mut h).await;
    assert_eq!((starts(&seen), done.text.as_str()), (1, "echo b"));
    let args = std::fs::read_to_string(cwd.join("args")).unwrap();
    assert!(
        args.ends_with("--permission-mode bypassPermissions --model m --effort low"),
        "{args}"
    );
    h.commands.send(Command::Close).unwrap();
    assert_eq!(next(&mut h).await, None);
}

#[tokio::test]
async fn message_during_tool_joins_the_turn() {
    let mut h = fake(&dir("absorb"), None).await;
    send(&h, "hold");
    until_status(&mut h, "Running command").await;
    send(&h, "absorb");
    let (seen, done) = turn(&mut h).await;
    assert_eq!((starts(&seen), done.text.as_str()), (0, "first\n\nboth"));
    assert!(seen.contains(&Event::Text("\n\nboth".into())));
    send(&h, "c");
    let (seen, done) = turn(&mut h).await;
    assert_eq!((starts(&seen), done.text.as_str()), (1, "echo c"));
    close(h).await;
}

#[tokio::test]
async fn message_during_final_text_is_a_second_turn() {
    let mut h = fake(&dir("late"), None).await;
    send(&h, "hold");
    send(&h, "late");
    let (first, done) = turn(&mut h).await;
    assert_eq!((starts(&first), done.text.as_str()), (1, "one"));
    let (second, done) = turn(&mut h).await;
    assert_eq!((starts(&second), done.text.as_str()), (1, "two"));
    send(&h, "d");
    assert_eq!(starts(&turn(&mut h).await.0), 1);
    close(h).await;
}

#[tokio::test]
async fn interrupt_drops_queued_and_keeps_the_process() {
    let mut h = fake(&dir("interrupt"), None).await;
    h.commands.send(Command::Interrupt).unwrap();
    send(&h, "hold");
    until_status(&mut h, "Running command").await;
    send(&h, "queued");
    h.commands.send(Command::Interrupt).unwrap();
    // Messages sent while stopped become new tasks after it has stopped.
    send(&h, "after");
    let (_, done) = turn(&mut h).await;
    assert!(done.stopped && !done.ok && done.error.is_none());
    let (seen, done) = turn(&mut h).await;
    assert_eq!((starts(&seen), done.text.as_str()), (1, "echo after"));
    close(h).await;
}

#[tokio::test]
async fn interrupt_before_the_cli_starts_the_message() {
    let mut h = fake(&dir("unstarted"), None).await;
    send(&h, "unstarted");
    h.commands.send(Command::Interrupt).unwrap();
    let (_, done) = turn(&mut h).await;
    assert!(done.stopped);
    send(&h, "e");
    assert_eq!(turn(&mut h).await.1.text, "echo e");
}

async fn interrupt_kills(name: &str) {
    let cwd = dir(name);
    let mut h = fake(&cwd, None).await;
    send(&h, name);
    until_status(&mut h, "Running command").await;
    let pid = child_pid(&cwd).await;
    send(&h, "queued");
    h.commands.send(Command::Interrupt).unwrap();
    let (seen, done) = turn(&mut h).await;
    assert!(done.stopped && starts(&seen) == 0);
    assert_eq!(next(&mut h).await, None);
    assert!(!alive(pid));
}

#[tokio::test]
async fn unanswered_interrupt_kills_everything() {
    interrupt_kills("mute").await;
}

#[tokio::test]
async fn uncancellable_queue_kills_everything() {
    interrupt_kills("old").await;
}

#[tokio::test]
async fn close_and_drop_kill_commands() {
    for (name, close) in [("close", true), ("dropped", false)] {
        let cwd = dir(name);
        let mut h = fake(&cwd, None).await;
        send(&h, "hold");
        let pid = child_pid(&cwd).await;
        if close {
            h.commands.send(Command::Close).unwrap();
        } else {
            let (commands, _) = tokio::sync::mpsc::unbounded_channel();
            drop(std::mem::replace(&mut h.commands, commands));
        }
        let (_, done) = turn(&mut h).await;
        assert!(!done.ok && !done.stopped);
        assert_eq!(next(&mut h).await, None);
        assert!(!alive(pid));
    }
}

#[tokio::test]
async fn failures_are_classified() {
    let mut h = fake(&dir("die"), None).await;
    send(&h, "die");
    let (_, done) = turn(&mut h).await;
    assert_eq!((done.ok, done.error), (false, Some(Failure::Limit)));
    assert_eq!(next(&mut h).await, None);

    let mut h = fake(&dir("login"), None).await;
    send(&h, "login");
    let (seen, done) = turn(&mut h).await;
    assert_eq!(done.error, Some(Failure::Login));
    assert!(!seen.iter().any(|e| matches!(e, Event::Text(_))));

    // A start failure is reported even if the message is sent late.
    for wait in [0, 800] {
        let mut h = fake(&dir("gone"), Some("gone")).await;
        tokio::time::sleep(Duration::from_millis(wait)).await;
        send(&h, "a");
        let (seen, done) = turn(&mut h).await;
        assert_eq!(seen, vec![Event::TurnStarted]);
        assert_eq!(done.error, Some(Failure::NoSession));
        assert_eq!(next(&mut h).await, None);
    }
}

#[tokio::test]
async fn effort_comes_only_from_lines_of_this_run() {
    let cwd = dir("effort");
    let slug: String = std::fs::canonicalize(&cwd)
        .unwrap()
        .to_string_lossy()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let folder = ROOT.join("sessions").join(slug);
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("sess-9.jsonl");
    std::fs::write(&path, "{\"effort\":\"old\"}\n").unwrap();
    std::fs::write(cwd.join("session_path"), path.to_str().unwrap()).unwrap();
    let mut h = fake(&cwd, Some("sess-9")).await;
    send(&h, "a");
    assert_eq!(turn(&mut h).await.1.effort, None);
    send(&h, "effort");
    assert_eq!(turn(&mut h).await.1.effort.as_deref(), Some("xhigh"));
    send(&h, "b");
    assert_eq!(turn(&mut h).await.1.effort, None);
}

fn sleeps() -> Vec<String> {
    std::fs::read_dir("/proc")
        .unwrap()
        .flatten()
        .filter_map(|e| std::fs::read(e.path().join("cmdline")).ok())
        .map(|c| String::from_utf8_lossy(&c).replace('\0', " "))
        .filter(|c| c.starts_with("sleep 20 ") || c.starts_with("sleep 21 "))
        .collect()
}

#[tokio::test]
#[ignore = "진짜 claude를 부른다"]
async fn real_cli() {
    let cwd = std::env::temp_dir().join("airis-claude-real");
    std::fs::create_dir_all(&cwd).unwrap();
    let config = Config {
        bin: airis_relay::proc::home().join(".local/bin/claude"),
        cwd,
        model: Some("sonnet".into()),
        effort: Some("low".into()),
        ..Config::default()
    };
    let mut h = claude::start(config.clone()).await.unwrap();
    send(&h, "Reply with just OK.");
    let (seen, done) = turn(&mut h).await;
    println!("1 {done:?}");
    assert!(done.ok);
    let session = seen.iter().find_map(|e| match e {
        Event::Session(id) => Some(id.clone()),
        _ => None,
    });

    send(
        &h,
        "Run `sleep 20` with the Bash tool in the foreground, then reply DONE.",
    );
    until_status(&mut h, "Running command").await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    send(&h, "Also include the word PINEAPPLE in your final reply.");
    let (seen, done) = turn(&mut h).await;
    println!("steer starts={} {done:?}", starts(&seen));
    assert!(done.ok && starts(&seen) == 0 && done.text.contains("PINEAPPLE"));

    send(
        &h,
        "Run `sleep 20` with the Bash tool in the foreground, then reply DONE.",
    );
    until_status(&mut h, "Running command").await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    send(&h, "After that run `sleep 21` with the Bash tool.");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert!(!sleeps().is_empty());
    h.commands.send(Command::Interrupt).unwrap();
    let (seen, done) = turn(&mut h).await;
    println!("interrupt starts={} {done:?}", starts(&seen));
    assert!(done.stopped && starts(&seen) == 0);
    let extra = timeout(Duration::from_secs(8), h.events.recv()).await;
    assert!(extra.is_err(), "queued message ran: {extra:?}");
    assert!(sleeps().is_empty(), "{:?}", sleeps());

    send(&h, "Reply with just OK.");
    let (_, done) = turn(&mut h).await;
    println!("after {done:?}");
    assert!(done.ok);

    send(&h, "Write the numbers from 1 to 200, one per line.");
    until_status(&mut h, "Starting").await;
    tokio::time::sleep(Duration::from_millis(1500)).await;
    send(&h, "Now reply with just SECOND.");
    let (_, first) = turn(&mut h).await;
    println!(
        "late first {} chars, context {:?}",
        first.text.len(),
        first.context
    );
    if !first.text.contains("SECOND") {
        let (seen, second) = turn(&mut h).await;
        println!("late second starts={} {second:?}", starts(&seen));
        assert!(starts(&seen) == 1 && second.ok);
    }
    h.commands.send(Command::Close).unwrap();
    assert_eq!(next(&mut h).await, None);

    let mut h = claude::start(Config {
        session_id: session,
        ..config.clone()
    })
    .await
    .unwrap();
    send(&h, "Reply with just OK.");
    let (_, done) = turn(&mut h).await;
    println!("resumed {done:?}");
    assert!(done.ok);
    h.commands.send(Command::Close).unwrap();

    let missing = Some("00000000-0000-4000-8000-000000000000".to_string());
    let mut h = claude::start(Config {
        session_id: missing,
        ..config
    })
    .await
    .unwrap();
    send(&h, "Reply with just OK.");
    let (_, done) = turn(&mut h).await;
    println!("missing {done:?}");
    assert_eq!(done.error, Some(Failure::NoSession));
}

/// If it dies after a success and a rest, it only closes, without masking it with the old stderr.
#[tokio::test]
async fn idle_death_after_success_just_closes() {
    let mut h = fake(&dir("stale"), None).await;
    send(&h, "stale");
    assert!(turn(&mut h).await.1.ok);
    assert_eq!(next(&mut h).await, None);
    assert!(h.commands.send(Command::Send("x".into())).is_err());
}

#[tokio::test]
async fn extra_prompt_is_appended_to_the_system_prompt() {
    let cwd = dir("prompt");
    let config = Config {
        bin: ROOT.join("fake"),
        cwd: cwd.clone(),
        prompt: Some("extra-guide".into()),
        ..Config::default()
    };
    drop(fake(&dir("prompt-warmup"), None).await);
    let mut h = claude::start(config).await.unwrap();
    send(&h, "a");
    let (_, done) = turn(&mut h).await;
    assert_eq!(done.text, "echo a");
    let args = std::fs::read_to_string(cwd.join("args")).unwrap();
    assert!(args.ends_with("--append-system-prompt extra-guide"), "{args}");
}

#[tokio::test]
async fn subagents_window_and_compaction_are_reported() {
    let cwd = dir("agents");
    let mut h = fake(&cwd, None).await;
    send(&h, "agents");
    let (seen, done) = turn(&mut h).await;
    let started = Event::Agent(AgentUpdate::Started { id: "toolu_a".into(), title: "자료 조사".into(), parent: None, model: None });
    assert!(seen.contains(&started), "{seen:?}");
    // Tool use inside a sub-agent is progress for that agent. That text is not an answer.
    let status = Event::Agent(AgentUpdate::Status { id: "toolu_a".into(), text: "Reading files".into() });
    assert!(seen.contains(&status), "{seen:?}");
    let ended = Event::Agent(AgentUpdate::Ended { id: "toolu_a".into(), ok: true });
    assert!(seen.contains(&ended), "{seen:?}");
    assert_eq!(done.text, "ok");
    assert_eq!(done.window, Some(200000));
    // The result for the same tool number is not reported twice.
    assert_eq!(seen.iter().filter(|e| matches!(e, Event::Agent(AgentUpdate::Ended { .. }))).count(), 1);

    send(&h, "nested");
    let (seen, done) = turn(&mut h).await;
    let agent = |id: &str, title: &str, parent: Option<&str>, model: Option<&str>| {
        Event::Agent(AgentUpdate::Started {
            id: id.into(),
            title: title.into(),
            parent: parent.map(Into::into),
            model: model.map(Into::into),
        })
    };
    let outer = agent("toolu_p", "바깥 작업", None, Some("haiku"));
    let inner = agent("toolu_c", "안쪽 작업", Some("toolu_p"), Some("sonnet"));
    let at = |i: &Event| seen.iter().position(|e| e == i).unwrap_or_else(|| panic!("missing {i:?} in {seen:?}"));
    // The inner task starts after the outer one starts, and its call becomes progress for the outer task.
    assert!(at(&outer) < at(&inner));
    let read = Event::Agent(AgentUpdate::Status { id: "toolu_c".into(), text: "Reading files".into() });
    assert!(at(&inner) < at(&read));
    // The inner task ends in failure, and the outer task still succeeds.
    let inner_failed = Event::Agent(AgentUpdate::Ended { id: "toolu_c".into(), ok: false });
    let outer_done = Event::Agent(AgentUpdate::Ended { id: "toolu_p".into(), ok: true });
    assert!(at(&read) < at(&inner_failed) && at(&inner_failed) < at(&outer_done), "{seen:?}");
    assert_eq!(done.text, "ok");
    // Nested calls are told apart by the number the CLI gives; an end with the same number is reported only once.
    assert_eq!(seen.iter().filter(|e| matches!(e, Event::Agent(AgentUpdate::Ended { .. }))).count(), 2);

    send(&h, "plain");
    let (_, plain) = turn(&mut h).await;
    assert_eq!(plain.window, None, "modelUsage가 없으면 창 크기를 모른다");

    h.commands.send(Command::Compact).unwrap();
    let (seen, done) = turn(&mut h).await;
    assert!(seen.contains(&Event::Compacted), "{seen:?}");
    assert!(done.ok && done.error.is_none() && done.text.is_empty(), "{done:?}");
    close(h).await;
}

#[tokio::test]
async fn failed_start_answers_a_queued_compaction() {
    let cwd = dir("compact-fail");
    let mut h = fake(&cwd, Some("gone")).await;
    h.commands.send(Command::Compact).unwrap();
    let (_, done) = turn(&mut h).await;
    assert_eq!(done.error, Some(Failure::NoSession));
}

fn works(seen: &[Event]) -> Vec<WorkUpdate> {
    seen.iter()
        .filter_map(|e| match e {
            Event::Work(w) => Some((**w).clone()),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn work_items_are_reported_with_their_results() {
    let mut h = fake(&dir("work"), None).await;
    send(&h, "work");
    let (seen, done) = turn(&mut h).await;
    assert_eq!(done.text, "Before.\n\nAfter.");
    // Each call is sent twice: when it starts, and again with its result (same index).
    let all = works(&seen);
    assert_eq!(all.len(), 10, "{all:?}");
    let at = |i: u64| all.iter().filter(|w| w.index == i).cloned().collect::<Vec<_>>();

    let bash = at(0);
    assert_eq!((bash[0].kind, bash[0].title.as_str(), bash[0].ok), (WorkKind::Command, "Say hi", None));
    assert_eq!(bash[0].description.as_deref(), Some("Say hi"));
    assert_eq!(bash[1].ok, Some(true));
    let command = bash[1].detail.command.as_ref().unwrap();
    assert_eq!(command.text, "echo hi && export API_TOKEN=***", "the token is masked");
    assert_eq!(bash[1].detail.output.as_ref().unwrap().text, "hi\n");

    let edit = at(1);
    assert_eq!((edit[1].kind, edit[1].path.as_deref(), edit[1].ok), (WorkKind::Edit, Some("/w/f.txt"), Some(false)));
    assert_eq!((edit[1].added, edit[1].removed), (Some(1), Some(1)));
    let lines = &edit[1].detail.diff.as_ref().unwrap().lines;
    assert_eq!((lines[0].op, lines[0].text.as_str()), ('-', "alpha"));
    assert_eq!((lines[1].op, lines[1].text.as_str()), ('+', "beta"));

    // A secret file is marked hidden here. The sessions layer keeps only its title.
    let read = at(2);
    assert!(read[0].hidden && read[1].hidden && read[1].ok == Some(true), "{read:?}");

    let mcp = at(3);
    assert_eq!((mcp[0].kind, mcp[0].title.as_str()), (WorkKind::Mcp, "github: create_issue"));
    assert_eq!(mcp[1].detail.output.as_ref().unwrap().text, "ok");

    let agent = at(4);
    assert_eq!((agent[0].kind, agent[0].title.as_str(), agent[0].ok), (WorkKind::Agent, "Check tests", None));
    assert_eq!(agent[1].ok, Some(true));
    assert_eq!(agent[1].detail.report.as_ref().unwrap().text, "Done");
    close(h).await;
}

#[tokio::test]
async fn calls_inside_a_subagent_are_not_recorded_in_the_reply() {
    let mut h = fake(&dir("nested-work"), None).await;
    send(&h, "nested");
    let (seen, _) = turn(&mut h).await;
    // Only the top-level Task call is a work item (start and end). The nested Agent and Read belong to that sub-agent.
    let all = works(&seen);
    assert_eq!(all.len(), 2, "{all:?}");
    assert!(all.iter().all(|w| w.index == 0 && w.kind == WorkKind::Agent && w.title == "바깥 작업"));
    close(h).await;
}


#[tokio::test]
async fn a_background_agent_ends_by_its_notification_not_by_its_launch() {
    let mut h = fake(&dir("background"), None).await;
    send(&h, "background");
    let mut seen = Vec::new();
    for _ in 0..4 {
        let (events, _) = turn(&mut h).await;
        seen.push(events.into_iter().filter_map(|e| match e {
            Event::Agent(AgentUpdate::Started { id, .. }) => Some(format!("start {id}")),
            Event::Agent(AgentUpdate::Detached { id }) => Some(format!("detach {id}")),
            Event::Agent(AgentUpdate::Ended { id, ok }) => Some(format!("end {id} {ok}")),
            _ => None,
        }).collect::<Vec<_>>());
    }
    // Launch turn: still running. Report turn: ended. The resume keeps the first number.
    assert_eq!(seen[0], ["start toolu_bg", "detach toolu_bg"]);
    assert_eq!(seen[1], ["end toolu_bg true"]);
    assert_eq!(seen[2], ["start toolu_bg", "detach toolu_bg"]);
    assert_eq!(seen[3], ["end toolu_bg true"]);
    close(h).await;
}

#[tokio::test]
async fn a_replayed_task_notice_is_not_the_answer() {
    let mut handle = fake(&dir("replay"), None).await;
    send(&handle, "replay");
    let (_, done) = turn(&mut handle).await;
    assert_eq!(done.text, "real");
}

#[tokio::test]
async fn text_before_a_tool_call_stays_in_the_reply() {
    let mut handle = fake(&dir("twice"), None).await;
    send(&handle, "twice");
    let (_, done) = turn(&mut handle).await;
    assert_eq!(done.text, "first part\n\nlast part");
}

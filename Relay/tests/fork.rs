//! Tests fork and side questions (btw) with a fake engine. Does not start the real CLI.
//!
//! The fake engine imitates a CLI conversation. For each conversation number it holds a list of (turn marker, message) pairs, and the answer echoes the messages in context as-is.
//! So by reading an answer, you can tell which messages were in context.
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airis_relay::adapter::{Command, Config, Done, Event, Failure, Handle};
use airis_relay::sessions::*;
use tokio::sync::{Notify, mpsc};
use tokio::time::{sleep, timeout};

const WAIT: Duration = Duration::from_secs(5);

/// The fake CLI world. `sessions` maps a conversation number to a list of (turn marker, message).
#[derive(Default)]
struct World {
    sessions: HashMap<String, Vec<(String, String)>>,
    next: u64,
    /// Delays the answer of a normal turn until this signal arrives.
    hold: Option<Arc<Notify>>,
    /// Delays the answer of a side question until this signal arrives.
    ask_hold: Option<Arc<Notify>>,
    /// The settings received at startup.
    starts: Vec<Config>,
    /// The text actually sent as a side question.
    asked: Vec<String>,
}

type Shared = Arc<Mutex<World>>;

/// Messages up to `cut`. All of them if there is no `cut`.
fn prefix(world: &World, base: &str, cut: Option<&str>) -> Vec<String> {
    let all = world.sessions.get(base).cloned().unwrap_or_default();
    let end = match cut {
        None => all.len(),
        Some(c) => all.iter().position(|(t, _)| t == c).map_or(0, |i| i + 1),
    };
    all[..end].iter().map(|(_, text)| text.clone()).collect()
}

fn starter(world: Shared) -> Starter {
    Arc::new(move |engine, config| {
        let world = world.clone();
        Box::pin(async move {
            world.lock().unwrap().starts.push(config.clone());
            // Grok does not support fork or side questions (same as the real adapter).
            if engine == Engine::Grok && (config.fork || config.cut.is_some() || config.ephemeral) {
                return Err(Failure::Unsupported);
            }
            let (commands, mut command_rx) = mpsc::unbounded_channel();
            let (events_tx, events) = mpsc::unbounded_channel();
            // Decides which conversation number it attaches to. A fork moves the source, up to its position at fork time, to a new number.
            let session = {
                let mut w = world.lock().unwrap();
                if config.ephemeral {
                    config.session_id.clone().unwrap_or_default()
                } else if config.fork {
                    w.next += 1;
                    let id = format!("s{}", w.next);
                    let copied = prefix(&w, config.session_id.as_deref().unwrap_or(""), config.cut.as_deref());
                    let base = config.session_id.clone().unwrap_or_default();
                    let entries = w.sessions.get(&base).cloned().unwrap_or_default();
                    let end = copied.len();
                    w.sessions.insert(id.clone(), entries[..end].to_vec());
                    id
                } else {
                    match config.session_id.clone() {
                        Some(id) => id,
                        None => {
                            w.next += 1;
                            let id = format!("s{}", w.next);
                            w.sessions.insert(id.clone(), Vec::new());
                            id
                        }
                    }
                }
            };
            if !config.ephemeral {
                let _ = events_tx.send(Event::Session(session.clone()));
            }
            let ephemeral = config.ephemeral;
            let claude_like = engine != Engine::Grok;
            tokio::spawn(async move {
                while let Some(command) = command_rx.recv().await {
                    match command {
                        Command::Send(text) => {
                            let _ = events_tx.send(Event::TurnStarted);
                            let hold = {
                                let w = world.lock().unwrap();
                                if ephemeral { w.ask_hold.clone() } else { w.hold.clone() }
                            };
                            if let Some(hold) = hold {
                                hold.notified().await;
                            }
                            let (answer, cursor) = {
                                let mut w = world.lock().unwrap();
                                let context = match ephemeral {
                                    true => prefix(&w, &session, config.cut.as_deref()),
                                    false => prefix(&w, &session, None),
                                };
                                let answer = format!("ctx={}", context.join(","));
                                if ephemeral {
                                    w.asked.push(text.clone());
                                    (answer, None)
                                } else {
                                    w.next += 1;
                                    let cursor = format!("c{}", w.next);
                                    w.sessions.entry(session.clone()).or_default().push((cursor.clone(), text));
                                    (answer, claude_like.then_some(cursor))
                                }
                            };
                            let _ = events_tx.send(Event::Done(Box::new(Done {
                                ok: true,
                                text: answer,
                                cursor,
                                ..Done::default()
                            })));
                        }
                        Command::Close => break,
                        _ => {}
                    }
                }
            });
            Ok(Handle { commands, events })
        })
    })
}

struct Rig {
    manager: Manager,
    world: Shared,
}

fn temp() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("f-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn rig_with(tune: impl FnOnce(&mut Options)) -> Rig {
    let world: Shared = Arc::default();
    let mut options = Options::new(temp(), "/tmp");
    options.settle = Duration::from_millis(100);
    tune(&mut options);
    let manager = Manager::open(options, starter(world.clone())).unwrap();
    Rig { manager, world }
}

fn rig() -> Rig {
    rig_with(|_| {})
}

/// Sends a message, waits until the answer finishes, and returns the answer's text.
async fn say(m: &Manager, id: Id, text: &str) -> String {
    let after = m.history(id, 0).await.unwrap().entries.last().map_or(0, |e| e.seq);
    m.send(id, text).await.unwrap();
    wait_answer(m, id, after).await
}

async fn wait_answer(m: &Manager, id: Id, after: u64) -> String {
    timeout(WAIT, async {
        loop {
            let snap = m.history(id, after).await.unwrap();
            if let (Some(entry), State::Idle) = (snap.entries.iter().rev().find(|e| e.role == Role::Assistant), snap.info.state) {
                return entry.text.clone();
            }
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("no answer")
}

async fn wait_idle(m: &Manager, id: Id) {
    timeout(WAIT, async {
        while m.history(id, 0).await.unwrap().info.state != State::Idle {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("not idle");
}

async fn claude(m: &Manager) -> Id {
    m.create(Engine::Claude, None, None, None).await.unwrap().id
}

#[tokio::test]
async fn fork_is_pinned_to_the_turn_when_it_starts() {
    let r = rig();
    let m = &r.manager;
    let a = claude(m).await;
    assert_eq!(say(m, a, "one").await, "ctx=");
    assert_eq!(say(m, a, "two").await, "ctx=one");
    let f = m.fork(a, None).await.unwrap().id;
    // Messages added to the source after forking must not enter the fork's context.
    assert_eq!(say(m, a, "three").await, "ctx=one,two");
    assert_eq!(say(m, f, "hello").await, "ctx=one,two");
    assert_eq!(say(m, a, "four").await, "ctx=one,two,three");
    let starts = r.world.lock().unwrap().starts.clone();
    let fork_start = starts.iter().find(|c| c.fork).expect("no fork start");
    assert!(fork_start.cut.is_some());
    assert!(!fork_start.ephemeral);
}

#[tokio::test]
async fn fork_keeps_working_after_the_original_is_deleted() {
    let r = rig();
    let m = &r.manager;
    let a = claude(m).await;
    say(m, a, "one").await;
    let f = m.fork(a, Some("분기".into())).await.unwrap();
    assert_eq!(f.title, "분기");
    m.delete(a).await.unwrap();
    assert_eq!(say(m, f.id, "x").await, "ctx=one");
}

#[tokio::test]
async fn running_original_forks_at_the_last_finished_turn() {
    let r = rig();
    let m = &r.manager;
    let a = claude(m).await;
    say(m, a, "one").await;
    let hold = Arc::new(Notify::new());
    r.world.lock().unwrap().hold = Some(hold.clone());
    m.send(a, "two").await.unwrap();
    let f = m.fork(a, None).await.unwrap();
    let snap = m.history(f.id, 0).await.unwrap();
    // Only up to the finished turn (one): one user message and one answer.
    assert_eq!(snap.entries.len(), 2);
    assert!(snap.entries.iter().all(|e| e.text != "two"));
    r.world.lock().unwrap().hold = None;
    hold.notify_one();
    wait_idle(m, a).await;
    assert_eq!(say(m, f.id, "x").await, "ctx=one");
    // Subsequent numbers start after the forked position.
    let seqs: Vec<u64> = m.history(f.id, 0).await.unwrap().entries.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, vec![1, 2, 3, 4]);
}

#[tokio::test]
async fn fork_of_a_fork_before_any_message_keeps_the_same_cut() {
    let r = rig();
    let m = &r.manager;
    let a = claude(m).await;
    say(m, a, "one").await;
    say(m, a, "two").await;
    let f = m.fork(a, None).await.unwrap().id;
    let g = m.fork(f, None).await.unwrap().id;
    say(m, a, "three").await;
    assert_eq!(say(m, g, "x").await, "ctx=one,two");
}

#[tokio::test]
async fn fork_without_any_turn_starts_empty() {
    let r = rig();
    let m = &r.manager;
    let a = claude(m).await;
    let f = m.fork(a, None).await.unwrap().id;
    assert_eq!(say(m, f, "x").await, "ctx=");
    let starts = r.world.lock().unwrap().starts.clone();
    assert!(starts.iter().all(|c| !c.fork));
}

#[tokio::test]
async fn btw_answers_from_the_context_and_changes_nothing() {
    let r = rig();
    let m = &r.manager;
    let a = claude(m).await;
    say(m, a, "one").await;
    say(m, a, "two").await;
    let before = m.history(a, 0).await.unwrap();
    assert_eq!(m.btw(a, "side?").await.unwrap(), "ctx=one,two");
    let after = m.history(a, 0).await.unwrap();
    assert_eq!(before.entries, after.entries);
    assert_eq!(before.info.state, after.info.state);
    // After a side question, the main conversation continues unchanged.
    assert_eq!(say(m, a, "three").await, "ctx=one,two");
    let starts = r.world.lock().unwrap().starts.clone();
    assert!(starts.iter().any(|c| c.ephemeral && c.cut.is_some() && !c.fork));
}

#[tokio::test]
async fn btw_answers_while_the_original_is_running() {
    let r = rig();
    let m = &r.manager;
    let a = claude(m).await;
    say(m, a, "one").await;
    let hold = Arc::new(Notify::new());
    r.world.lock().unwrap().hold = Some(hold.clone());
    m.send(a, "two").await.unwrap();
    assert_eq!(m.btw(a, "side?").await.unwrap(), "ctx=one");
    assert_eq!(m.history(a, 0).await.unwrap().info.state, State::Running);
    r.world.lock().unwrap().hold = None;
    hold.notify_one();
    wait_idle(m, a).await;
    assert_eq!(m.history(a, 0).await.unwrap().entries.len(), 4);
}

#[tokio::test]
async fn btw_allows_two_at_once() {
    let r = rig();
    let m = &r.manager;
    let a = claude(m).await;
    say(m, a, "one").await;
    let gate = Arc::new(Notify::new());
    r.world.lock().unwrap().ask_hold = Some(gate.clone());
    let mut tasks = Vec::new();
    for _ in 0..2 {
        let (m, id) = (m.clone(), a);
        tasks.push(tokio::spawn(async move { m.btw(id, "q").await }));
    }
    timeout(WAIT, async {
        while r.world.lock().unwrap().starts.iter().filter(|c| c.ephemeral).count() < 2 {
            sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(m.btw(a, "third").await, Err(Error::Full));
    gate.notify_one();
    gate.notify_one();
    for task in tasks {
        assert_eq!(task.await.unwrap().unwrap(), "ctx=one");
    }
    r.world.lock().unwrap().ask_hold = None;
    assert!(m.btw(a, "fourth").await.is_ok());
}

#[tokio::test]
async fn btw_gives_up_after_the_limit() {
    let r = rig_with(|o| o.ask_limit = Duration::from_millis(150));
    let m = &r.manager;
    let a = claude(m).await;
    say(m, a, "one").await;
    r.world.lock().unwrap().ask_hold = Some(Arc::new(Notify::new()));
    assert_eq!(m.btw(a, "slow").await, Err(Error::Timeout));
}

#[tokio::test]
async fn unsupported_engines_refuse_fork_and_btw() {
    let r = rig();
    let m = &r.manager;
    let g = m.create(Engine::Grok, None, None, None).await.unwrap().id;
    say(m, g, "one").await;
    assert_eq!(m.fork(g, None).await.err(), Some(Error::Unforkable));
    assert_eq!(m.btw(g, "q").await, Err(Error::Unasked));
}

#[tokio::test]
async fn switching_engine_drops_the_fork_point() {
    let r = rig();
    let m = &r.manager;
    let a = claude(m).await;
    say(m, a, "one").await;
    m.switch(a, Engine::Codex, None, None).await.unwrap();
    assert_eq!(m.fork(a, None).await.err(), Some(Error::Unforkable));
}

#[tokio::test]
async fn blank_questions_and_unknown_ids() {
    let r = rig();
    let m = &r.manager;
    let a = claude(m).await;
    assert_eq!(m.btw(a, "   ").await, Err(Error::Invalid));
    assert_eq!(m.btw(9999, "q").await, Err(Error::NotFound));
    assert_eq!(m.fork(9999, None).await.err(), Some(Error::NotFound));
}

fn pairs(n: usize) -> Vec<(String, String)> {
    (1..=n).map(|i| (format!("q{i}"), format!("a{i}"))).collect()
}

#[tokio::test]
async fn btw_history_goes_before_the_question_with_markers() {
    let r = rig();
    let m = &r.manager;
    let a = claude(m).await;
    say(m, a, "one").await;
    let before = m.history(a, 0).await.unwrap().entries;
    let answer = m.btw_with_history(a, "now", pairs(2)).await.unwrap();
    assert_eq!(answer, "ctx=one");
    let asked = r.world.lock().unwrap().asked.last().unwrap().clone();
    let (q1, a1, q2, a2) = (asked.find("질문 1: q1").unwrap(), asked.find("답 1: a1").unwrap(), asked.find("질문 2: q2").unwrap(), asked.find("답 2: a2").unwrap());
    let now = asked.find("[이번 곁질문]\nnow").unwrap();
    assert!(q1 < a1 && a1 < q2 && q2 < a2 && a2 < now, "{asked}");
    assert_eq!(m.history(a, 0).await.unwrap().entries, before);
}

#[tokio::test]
async fn btw_without_history_sends_only_the_question() {
    let r = rig();
    let m = &r.manager;
    let a = claude(m).await;
    say(m, a, "one").await;
    m.btw(a, "plain").await.unwrap();
    assert_eq!(r.world.lock().unwrap().asked.last().unwrap(), "plain");
}

#[tokio::test]
async fn btw_history_limits_and_blanks() {
    let r = rig();
    let m = &r.manager;
    let a = claude(m).await;
    assert_eq!(m.btw_with_history(a, "x", pairs(MAX_ASIDES + 1)).await, Err(Error::Invalid));
    assert!(m.btw_with_history(a, "x", pairs(MAX_ASIDES)).await.is_ok());
    let long = vec![("q".to_string(), "가".repeat(MAX_ASIDE_CHARS))];
    assert_eq!(m.btw_with_history(a, "x", long).await, Err(Error::TooLarge));
    let blank = vec![("  ".to_string(), "a".to_string())];
    assert_eq!(m.btw_with_history(a, "x", blank).await, Err(Error::Invalid));
    assert_eq!(m.btw_with_history(a, "  ", pairs(1)).await, Err(Error::Invalid));
}

//! Tests the conversation manager with a fake starter. Does not start the real CLI.
use std::collections::VecDeque;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airis_relay::adapter::{AgentUpdate, Command, Config, Done, Event, Failure, Handle};
use airis_relay::attachments::MAX_BYTES;
use airis_relay::work::{WorkKind, WorkUpdate, clip};
use airis_relay::sessions::*;
use tokio::sync::{broadcast, mpsc};
use tokio::time::{sleep, timeout};

const WAIT: Duration = Duration::from_secs(5);
const QUIET: Duration = Duration::from_millis(150);

struct Fake {
    engine: Engine,
    config: Config,
    commands: mpsc::UnboundedReceiver<Command>,
    events: mpsc::UnboundedSender<Event>,
}

impl Fake {
    async fn command(&mut self) -> Command {
        timeout(WAIT, self.commands.recv()).await.expect("no command").expect("commands dropped")
    }

    async fn sent(&mut self) -> String {
        match self.command().await {
            Command::Send(text) => text,
            other => panic!("expected Send, got {other:?}"),
        }
    }

    async fn closed(&mut self) {
        match timeout(WAIT, self.commands.recv()).await.expect("not closed") {
            Some(Command::Close) | None => {}
            Some(other) => panic!("expected Close, got {other:?}"),
        }
    }

    async fn quiet(&mut self) {
        if let Ok(c) = timeout(QUIET, self.commands.recv()).await {
            panic!("unexpected {c:?}");
        }
    }

    fn emit(&self, event: Event) {
        self.events.send(event).expect("manager stopped listening");
    }

    fn done(&self, text: &str) {
        self.emit(Event::Done(Box::new(Done { ok: true, text: text.into(), ..Done::default() })));
    }

    fn turn(&self, text: &str) {
        self.emit(Event::TurnStarted);
        self.done(text);
    }
}

struct Rig {
    manager: Manager,
    started: mpsc::UnboundedReceiver<Fake>,
    notices: broadcast::Receiver<Notice>,
    failures: Arc<Mutex<VecDeque<Failure>>>,
    dir: PathBuf,
}

fn temp() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("s-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

fn rig_at(dir: PathBuf, tune: impl FnOnce(&mut Options)) -> Rig {
    let (tx, started) = mpsc::unbounded_channel();
    let failures: Arc<Mutex<VecDeque<Failure>>> = Arc::default();
    let queue = failures.clone();
    let starter: Starter = Arc::new(move |engine, config| {
        let failure = queue.lock().unwrap().pop_front();
        let tx = tx.clone();
        Box::pin(async move {
            if let Some(f) = failure {
                return Err(f);
            }
            let (commands, command_rx) = mpsc::unbounded_channel();
            let (event_tx, events) = mpsc::unbounded_channel();
            let _ = tx.send(Fake { engine, config, commands: command_rx, events: event_tx });
            Ok(Handle { commands, events })
        })
    });
    let mut options = Options::new(&dir, "/tmp");
    options.settle = Duration::from_millis(300);
    tune(&mut options);
    let manager = Manager::open(options, starter).unwrap();
    let notices = manager.subscribe().unwrap();
    Rig { manager, started, notices, failures, dir }
}

fn rig() -> Rig {
    rig_at(temp(), |_| {})
}

impl Rig {
    async fn new_conversation(&self) -> Id {
        self.manager.create(Engine::Claude, None, None, None).await.unwrap().id
    }

    async fn fake(&mut self) -> Fake {
        timeout(WAIT, self.started.recv()).await.expect("no start").unwrap()
    }

    async fn no_start(&mut self) {
        if timeout(QUIET, self.started.recv()).await.is_ok() {
            panic!("unexpected start");
        }
    }

    async fn done(&mut self, id: Id) -> Done {
        loop {
            let n = timeout(WAIT, self.notices.recv()).await.expect("no Done").unwrap();
            if let (true, Update::Event(Event::Done(d))) = (n.id == id, n.update) {
                return *d;
            }
        }
    }

    async fn state(&self, id: Id) -> State {
        self.manager.history(id, 0).await.unwrap().info.state
    }

    async fn wait_state(&self, id: Id, state: State) {
        timeout(WAIT, async {
            while self.state(id).await != state {
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("state not reached");
    }

    /// Creates a new conversation and returns an adapter that is running its work.
    async fn running(&mut self) -> (Id, Fake) {
        let id = self.new_conversation().await;
        self.manager.send(id, "go").await.unwrap();
        let mut fake = self.fake().await;
        fake.sent().await;
        fake.emit(Event::TurnStarted);
        (id, fake)
    }
}

#[tokio::test]
async fn turn_history_partial_and_files() {
    let mut r = rig();
    let id = r
        .manager
        .create(Engine::Codex, None, Some("m".into()), Some("high".into()))
        .await
        .unwrap()
        .id;
    r.manager.send(id, "안녕\n둘째 줄").await.unwrap();
    let mut f = r.fake().await;
    assert_eq!(f.engine, Engine::Codex);
    assert_eq!((f.config.model.as_deref(), f.config.effort.as_deref()), (Some("m"), Some("high")));
    assert_eq!(f.config.session_id, None);
    assert_eq!(f.sent().await, "안녕\n둘째 줄");
    f.emit(Event::Session("abc".into()));
    f.emit(Event::TurnStarted);
    f.emit(Event::Text("반".into()));
    f.emit(Event::Status("Thinking".into()));
    sleep(QUIET).await;
    let snap = r.manager.history(id, 0).await.unwrap();
    assert_eq!((snap.partial.as_str(), snap.status.as_deref()), ("반", Some("Thinking")));
    assert_eq!(snap.info.state, State::Running);
    assert_eq!(snap.info.title, "안녕");
    assert!(snap.cursor > 0);
    f.done("반가워요");
    assert!(r.done(id).await.ok);
    let snap = r.manager.history(id, 1).await.unwrap();
    assert_eq!(snap.entries.len(), 1);
    assert_eq!((snap.entries[0].seq, snap.entries[0].text.as_str()), (2, "반가워요"));
    assert_eq!((snap.partial.as_str(), snap.info.state), ("", State::Idle));
    let files: Vec<_> = std::fs::read_dir(&r.dir).unwrap().map(|e| e.unwrap().path()).collect();
    assert_eq!(files.len(), 1);
    assert_eq!(std::fs::metadata(&files[0]).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(r.manager.send(id, "  ").await, Err(Error::Invalid));
    assert_eq!(r.manager.send(1, "x").await, Err(Error::NotFound));
}

#[tokio::test]
async fn history_is_bounded() {
    let mut r = rig();
    let id = r.new_conversation().await;
    r.manager.send(id, "0").await.unwrap();
    let mut f = r.fake().await;
    for i in 0..MAX_ENTRIES {
        if i > 0 {
            r.manager.send(id, i.to_string()).await.unwrap();
        }
        f.sent().await;
        f.turn("a");
        r.done(id).await;
    }
    let entries = r.manager.history(id, 0).await.unwrap().entries;
    assert_eq!(entries.len(), MAX_ENTRIES);
    assert_eq!(entries.last().unwrap().seq, 2 * MAX_ENTRIES as u64);
}

#[tokio::test]
async fn death_before_turn_started_resends_exactly_once() {
    let mut r = rig();
    let id = r.new_conversation().await;
    r.manager.send(id, "one").await.unwrap();
    let mut f = r.fake().await;
    f.emit(Event::Session("s1".into()));
    assert_eq!(f.sent().await, "one");
    r.manager.send(id, "two").await.unwrap();
    assert_eq!(f.sent().await, "two");
    drop(f);
    let mut f = r.fake().await;
    assert_eq!(f.config.session_id.as_deref(), Some("s1"));
    assert_eq!(f.sent().await, "one");
    assert_eq!(f.sent().await, "two");
    f.quiet().await;
    // If it dies before starting a second time too, it gives up.
    drop(f);
    assert_eq!(r.done(id).await.error, Some(Failure::Failed));
    r.no_start().await;
    assert_eq!(r.state(id).await, State::Idle);
    r.manager.send(id, "three").await.unwrap();
    assert_eq!(r.fake().await.sent().await, "three");
}

#[tokio::test]
async fn dead_command_channel_keeps_the_message() {
    let mut r = rig();
    let (id, mut f) = r.running().await;
    f.done("ok");
    r.done(id).await;
    f.commands.close();
    r.manager.send(id, "next").await.unwrap();
    drop(f);
    let mut f = r.fake().await;
    assert_eq!(f.sent().await, "next");
    f.quiet().await;
}

#[tokio::test]
async fn death_during_turn_does_not_resend() {
    let mut r = rig();
    let (id, f) = r.running().await;
    f.emit(Event::Text("half".into()));
    f.emit(Event::Done(Box::new(Done { error: Some(Failure::Failed), ..Done::default() })));
    drop(f);
    let done = r.done(id).await;
    assert_eq!((done.ok, done.text.as_str()), (false, "half"));
    r.no_start().await;
    // Even if it dies without Done, an end is produced for it.
    r.manager.send(id, "again").await.unwrap();
    let mut f = r.fake().await;
    f.sent().await;
    f.emit(Event::TurnStarted);
    drop(f);
    assert_eq!(r.done(id).await.error, Some(Failure::Failed));
    r.no_start().await;
}

#[tokio::test]
async fn fourth_closes_least_recently_used_idle() {
    let mut r = rig();
    let mut all = Vec::new();
    for _ in 0..3 {
        let (id, f) = r.running().await;
        f.done("ok");
        r.done(id).await;
        all.push((id, f));
        sleep(Duration::from_millis(20)).await;
    }
    // Rewriting the first makes the second the oldest.
    r.manager.send(all[0].0, "touch").await.unwrap();
    all[0].1.sent().await;
    all[0].1.turn("ok");
    r.done(all[0].0).await;
    let fourth = r.new_conversation().await;
    r.manager.send(fourth, "new").await.unwrap();
    all[1].1.closed().await;
    r.no_start().await; // There is no room until it closes.
    assert_eq!(r.state(fourth).await, State::Queued);
    all[0].1.quiet().await;
    all[2].1.quiet().await;
    drop(all.remove(1));
    assert_eq!(r.fake().await.sent().await, "new");
}

#[tokio::test]
async fn queued_until_a_busy_one_frees_and_interrupt_drops_queue() {
    let mut r = rig();
    let mut busy = Vec::new();
    for _ in 0..3 {
        busy.push(r.running().await);
    }
    let fourth = r.new_conversation().await;
    let fifth = r.new_conversation().await;
    r.manager.send(fourth, "a").await.unwrap();
    r.manager.send(fifth, "dropped").await.unwrap();
    r.no_start().await;
    assert_eq!(r.state(fourth).await, State::Queued);
    r.manager.interrupt(fifth).await.unwrap();
    assert!(r.done(fifth).await.stopped);
    assert_eq!(r.state(fifth).await, State::Idle);
    let (id, mut f) = busy.remove(0);
    f.done("ok");
    r.done(id).await;
    f.closed().await;
    drop(f);
    let mut a = r.fake().await;
    assert_eq!(a.sent().await, "a");
    r.no_start().await;
}

#[tokio::test]
async fn idle_close_then_resume() {
    let mut r = rig_at(temp(), |o| o.idle = Duration::from_millis(200));
    let (id, mut f) = r.running().await;
    f.emit(Event::Session("keep".into()));
    f.done("ok");
    r.done(id).await;
    f.closed().await;
    r.manager.send(id, "back").await.unwrap(); // A message that arrives while it is closing.
    r.no_start().await;
    drop(f);
    let mut f = r.fake().await;
    assert_eq!(f.config.session_id.as_deref(), Some("keep"));
    assert_eq!(f.sent().await, "back");
}

#[tokio::test]
async fn adapter_that_never_closes_is_abandoned() {
    let mut r = rig_at(temp(), |o| {
        o.idle = Duration::from_millis(100);
        o.close_grace = Duration::from_millis(100);
    });
    let (id, mut f) = r.running().await;
    f.done("ok");
    r.done(id).await;
    f.closed().await;
    r.manager.send(id, "back").await.unwrap();
    assert_eq!(r.fake().await.sent().await, "back");
}

#[tokio::test]
async fn no_session_clears_saved_id() {
    let mut r = rig();
    let (id, mut f) = r.running().await;
    f.emit(Event::Session("gone".into()));
    f.emit(Event::Done(Box::new(Done { error: Some(Failure::NoSession), ..Done::default() })));
    r.done(id).await;
    f.closed().await;
    drop(f);
    r.manager.send(id, "x").await.unwrap();
    let f = r.fake().await;
    assert_eq!(f.config.session_id, None);
    f.emit(Event::Session("stale".into()));
    f.turn("ok");
    r.done(id).await;
    drop(f);
    sleep(QUIET).await;
    // Deletes it even if start fails with NoSession.
    r.failures.lock().unwrap().push_back(Failure::NoSession);
    r.manager.send(id, "y").await.unwrap();
    assert_eq!(r.done(id).await.error, Some(Failure::NoSession));
    r.no_start().await;
    r.manager.send(id, "z").await.unwrap();
    assert_eq!(r.fake().await.config.session_id, None);
}

#[tokio::test]
async fn interrupt_holds_later_sends_until_done() {
    let mut r = rig();
    let (id, mut f) = r.running().await;
    r.manager.send(id, "steer").await.unwrap();
    assert_eq!(f.sent().await, "steer");
    r.manager.interrupt(id).await.unwrap();
    assert!(matches!(f.command().await, Command::Interrupt));
    r.manager.send(id, "after").await.unwrap();
    f.quiet().await;
    f.emit(Event::Done(Box::new(Done { stopped: true, ..Done::default() })));
    assert!(r.done(id).await.stopped);
    assert_eq!(f.sent().await, "after");
}

#[tokio::test]
async fn unanswered_interrupt_closes_and_does_not_resend() {
    let mut r = rig_at(temp(), |o| o.interrupt_grace = Duration::from_millis(100));
    let id = r.new_conversation().await;
    r.manager.send(id, "x").await.unwrap();
    let mut f = r.fake().await;
    f.sent().await;
    r.manager.interrupt(id).await.unwrap();
    assert!(matches!(f.command().await, Command::Interrupt));
    assert!(r.done(id).await.stopped);
    f.closed().await;
    drop(f);
    r.no_start().await;
    assert_eq!(r.state(id).await, State::Idle);
}

#[tokio::test]
async fn steered_message_protects_adapter_until_settled() {
    let mut r = rig_at(temp(), |o| o.max_live = 1);
    let (id, mut f) = r.running().await;
    r.manager.send(id, "steer").await.unwrap();
    f.sent().await;
    let other = r.new_conversation().await;
    r.manager.send(other, "wait").await.unwrap();
    f.done("first");
    r.done(id).await;
    f.quiet().await; // An inserted message can become the next task.
    f.turn("second");
    r.done(id).await;
    f.closed().await;
    drop(f);
    assert_eq!(r.fake().await.sent().await, "wait");
}

#[tokio::test]
async fn switch_keeps_a_session_per_engine() {
    let mut r = rig();
    let (id, mut f) = r.running().await;
    f.emit(Event::Session("claude-1".into()));
    assert_eq!(r.manager.switch(id, Engine::Codex, None, None).await.err(), Some(Error::Busy));
    f.done("ok");
    r.done(id).await;
    r.manager.switch(id, Engine::Codex, None, None).await.unwrap();
    f.closed().await;
    drop(f);
    r.manager.send(id, "g").await.unwrap();
    let mut g = r.fake().await;
    assert_eq!((g.engine, g.config.session_id.clone()), (Engine::Codex, None));
    g.sent().await;
    g.emit(Event::Session("codex-1".into()));
    g.turn("ok");
    r.done(id).await;
    r.manager.switch(id, Engine::Claude, None, None).await.unwrap();
    g.closed().await;
    drop(g);
    r.manager.send(id, "c").await.unwrap();
    assert_eq!(r.fake().await.config.session_id.as_deref(), Some("claude-1"));
}

#[tokio::test]
async fn delete_busy_conversation() {
    let mut r = rig();
    let (id, mut f) = r.running().await;
    r.manager.delete(id).await.unwrap();
    f.closed().await;
    assert!(r.manager.list().await.unwrap().is_empty());
    assert_eq!(std::fs::read_dir(&r.dir).unwrap().count(), 0);
    assert_eq!(r.manager.delete(id).await, Err(Error::NotFound));
    // Events during closing are discarded.
    f.done("late");
}

#[tokio::test]
async fn start_failure_reports_and_drops() {
    let mut r = rig();
    let id = r.new_conversation().await;
    r.failures.lock().unwrap().push_back(Failure::Login);
    r.manager.send(id, "x").await.unwrap();
    assert_eq!(r.done(id).await.error, Some(Failure::Login));
    r.no_start().await;
    assert_eq!(r.state(id).await, State::Idle);
}

#[tokio::test]
async fn panicking_starter_does_not_leak_a_slot() {
    let mut options = Options::new(temp(), "/tmp");
    options.max_live = 1;
    let manager = Manager::open(options, Arc::new(|_, _| panic!("starter"))).unwrap();
    let mut notices = manager.subscribe().unwrap();
    for _ in 0..2 {
        let id = manager.create(Engine::Claude, None, None, None).await.unwrap().id;
        manager.send(id, "x").await.unwrap();
        timeout(WAIT, async {
            loop {
                if let Update::Event(Event::Done(d)) = notices.recv().await.unwrap().update {
                    assert_eq!(d.error, Some(Failure::Failed));
                    break;
                }
            }
        })
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn restart_marks_busy_interrupted() {
    let mut r = rig();
    let (done, f) = r.running().await;
    f.emit(Event::Session("s".into()));
    f.done("ok");
    r.done(done).await;
    let (busy, mut g) = r.running().await;
    let manager = r.manager.clone();
    let stop = tokio::spawn(async move { manager.shutdown().await });
    g.closed().await;
    drop((f, g));
    timeout(WAIT, stop).await.unwrap().unwrap();
    assert_eq!(r.manager.list().await, Err(Error::Closed));

    let mut r = rig_at(r.dir.clone(), |_| {});
    r.wait_state(busy, State::Interrupted).await;
    assert_eq!(r.state(done).await, State::Idle);
    r.manager.send(done, "more").await.unwrap();
    assert_eq!(r.fake().await.config.session_id.as_deref(), Some("s"));
    r.manager.send(busy, "resume").await.unwrap();
    r.wait_state(busy, State::Running).await;
}

#[tokio::test]
async fn dropping_every_handle_closes_adapters() {
    let mut r = rig();
    let (_, mut f) = r.running().await;
    drop(r.manager);
    f.closed().await;
}

#[tokio::test]
async fn failed_resave_while_loading_is_not_fatal() {
    let mut r = rig();
    let (id, _f) = r.running().await;
    sleep(QUIET).await;
    r.manager.shutdown().await;
    // If a folder is in the place of the temp file, it cannot be saved again.
    std::fs::create_dir(r.dir.join(format!("{id}.tmp"))).unwrap();
    let again = rig_at(r.dir.clone(), |_| {});
    assert_eq!(again.state(id).await, State::Interrupted);
}

#[tokio::test]
async fn turn_right_after_done_is_not_evicted() {
    let mut r = rig_at(temp(), |o| o.max_live = 1);
    let (a, mut f) = r.running().await;
    let b = r.new_conversation().await;
    r.manager.send(b, "wait").await.unwrap();
    f.done("one");
    sleep(Duration::from_millis(50)).await;
    f.emit(Event::TurnStarted);
    f.quiet().await;
    assert_eq!(r.state(a).await, State::Running);
    f.done("two");
    f.closed().await;
    drop(f);
    assert_eq!(r.fake().await.sent().await, "wait");
}

impl Rig {
    /// Waits until the history's `info` fills in the condition.
    async fn info_until(&self, id: Id, ok: impl Fn(&Info) -> bool) -> Info {
        timeout(WAIT, async {
            loop {
                let info = self.manager.history(id, 0).await.unwrap().info;
                if ok(&info) {
                    return info;
                }
                sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("condition not reached")
    }
}

#[tokio::test]
async fn compaction_is_a_turn_that_counts_and_reports_the_window() {
    let mut r = rig();
    let id = r.new_conversation().await;
    r.manager.compact(id).await.unwrap();
    let mut f = r.fake().await;
    assert!(matches!(f.command().await, Command::Compact));
    f.emit(Event::TurnStarted);
    f.emit(Event::Compacted);
    f.emit(Event::Done(Box::new(Done {
        ok: true,
        context: Some(4000),
        window: Some(200000),
        model: Some("m".into()),
        ..Done::default()
    })));
    let done = r.done(id).await;
    assert_eq!(done.text, "Conversation compacted.");
    let snap = r.manager.history(id, 0).await.unwrap();
    assert_eq!(snap.entries.last().unwrap().text, "Conversation compacted.");
    let c = snap.info.context.unwrap();
    assert_eq!((c.used, c.window, c.compactions, c.model.as_deref()), (4000, Some(200000), 1, Some("m")));
}

#[tokio::test]
async fn compaction_is_refused_while_busy_and_for_other_engines() {
    let mut r = rig();
    let codex = r.manager.create(Engine::Codex, None, None, None).await.unwrap().id;
    assert_eq!(r.manager.compact(codex).await, Err(Error::Unsupported));
    assert_eq!(r.manager.compact(1).await, Err(Error::NotFound));
    let id = r.new_conversation().await;
    r.manager.send(id, "x").await.unwrap();
    let mut f = r.fake().await;
    assert_eq!(f.sent().await, "x");
    assert_eq!(r.manager.compact(id).await, Err(Error::Busy));
    f.turn("ok");
    r.done(id).await;
    r.manager.compact(id).await.unwrap();
    assert!(matches!(f.command().await, Command::Compact));
}

#[tokio::test]
async fn subagents_are_kept_after_the_turn_and_reset_by_the_next() {
    let mut r = rig();
    let (id, mut f) = r.running().await;
    f.emit(Event::Agent(AgentUpdate::Started { id: "t1".into(), title: "조사".into(), parent: None, model: Some("haiku".into()) }));
    f.emit(Event::Agent(AgentUpdate::Started { id: "t2".into(), title: "안쪽".into(), parent: Some("t1".into()), model: None }));
    f.emit(Event::Agent(AgentUpdate::Status { id: "t2".into(), text: "Reading".into() }));
    let info = r.info_until(id, |i| i.agents.get(1).is_some_and(|a| a.status.is_some())).await;
    let (outer, inner) = (&info.agents[0], &info.agents[1]);
    assert_eq!((outer.title.as_str(), outer.state, outer.parent.as_deref(), outer.model.as_deref()), ("조사", AgentState::Running, None, Some("haiku")));
    assert_eq!((inner.state, inner.parent.as_deref(), inner.status.as_deref()), (AgentState::Running, Some("t1"), Some("Reading")));
    f.emit(Event::Agent(AgentUpdate::Ended { id: "t2".into(), ok: false }));
    r.info_until(id, |i| i.agents.get(1).is_some_and(|a| a.state == AgentState::Failed)).await;
    // Even when the work ends, the list remains and all remaining agents end (done if the work succeeded).
    f.done("끝");
    r.done(id).await;
    let info = r.manager.history(id, 0).await.unwrap().info;
    let states: Vec<_> = info.agents.iter().map(|a| (a.id.as_str(), a.state)).collect();
    assert_eq!(states, [("t1", AgentState::Done), ("t2", AgentState::Failed)]);
    assert!(info.agents.iter().all(|a| a.ended.is_some()), "{info:?}");
    assert_eq!(info.agents[1].parent.as_deref(), Some("t1"));

    // When the next task starts, the previous list is cleared.
    r.manager.send(id, "다음").await.unwrap();
    assert_eq!(f.sent().await, "다음");
    f.emit(Event::TurnStarted);
    r.info_until(id, |i| i.agents.is_empty()).await;
    f.done("끝2");
    r.done(id).await;
    assert!(r.manager.history(id, 0).await.unwrap().info.agents.is_empty());
}

#[tokio::test]
async fn running_subagents_end_with_a_failed_turn() {
    let mut r = rig();
    let (id, f) = r.running().await;
    f.emit(Event::Agent(AgentUpdate::Started { id: "t1".into(), title: "조사".into(), parent: None, model: None }));
    r.info_until(id, |i| i.agents.len() == 1).await;
    f.emit(Event::Done(Box::new(Done { ok: false, error: Some(Failure::Failed), ..Done::default() })));
    r.done(id).await;
    let info = r.manager.history(id, 0).await.unwrap().info;
    assert_eq!((info.agents[0].state, info.agents[0].ended.is_some()), (AgentState::Failed, true));
}

#[tokio::test]
async fn background_agents_keep_the_conversation_busy_after_the_turn() {
    let mut r = rig_at(temp(), |o| o.idle = Duration::from_millis(100));
    let (id, mut f) = r.running().await;
    let start = || Event::Agent(AgentUpdate::Started { id: "b".into(), title: "조사".into(), parent: None, model: None });
    f.emit(start());
    f.emit(Event::Agent(AgentUpdate::Detached { id: "b".into() }));
    f.done("launched");
    r.done(id).await;
    assert_eq!(r.state(id).await, State::Idle);
    assert_eq!(r.manager.busy().await.unwrap(), 1);
    // The adapter is not closed as idle while the agent runs.
    sleep(Duration::from_millis(300)).await;
    f.quiet().await;
    // The turn the CLI starts on its own keeps the running agent.
    f.emit(Event::TurnStarted);
    f.done("still waiting");
    r.done(id).await;
    assert_eq!(r.manager.history(id, 0).await.unwrap().info.agents[0].state, AgentState::Running);
    // A working conversation counts itself and each of its running sub-agents.
    f.emit(Event::TurnStarted);
    f.emit(Event::Agent(AgentUpdate::Started { id: "c".into(), title: "둘째".into(), parent: None, model: None }));
    r.info_until(id, |i| i.agents.len() == 2).await;
    assert_eq!(r.manager.busy().await.unwrap(), 3);
    f.done("둘째 끝");
    r.done(id).await;
    assert_eq!(r.manager.busy().await.unwrap(), 1);
    f.emit(Event::Agent(AgentUpdate::Ended { id: "b".into(), ok: true }));
    r.info_until(id, |i| i.agents[0].state == AgentState::Done).await;
    assert_eq!(r.manager.busy().await.unwrap(), 0);
    // A resumed agent runs again, and dies with its process.
    f.emit(start());
    r.info_until(id, |i| i.agents[0].state == AgentState::Running).await;
    assert_eq!(r.manager.busy().await.unwrap(), 1);
    drop(f);
    r.info_until(id, |i| i.agents[0].state == AgentState::Failed).await;
    assert_eq!(r.manager.busy().await.unwrap(), 0);
}

#[tokio::test]
async fn names_archive_and_usage_survive_a_restart() {
    let mut r = rig();
    let id = r.new_conversation().await;
    let renamed = r.manager.update(id, Some("  새 이름  ".into()), None).await.unwrap();
    assert_eq!((renamed.title.as_str(), renamed.archived), ("새 이름", false));
    assert_eq!(r.manager.update(id, Some("   ".into()), None).await, Err(Error::Invalid));
    assert_eq!(r.manager.update(9, None, Some(true)).await, Err(Error::NotFound));
    assert!(r.manager.update(id, None, Some(true)).await.unwrap().archived);
    r.manager.send(id, "x").await.unwrap();
    let mut f = r.fake().await;
    f.sent().await;
    f.emit(Event::TurnStarted);
    f.emit(Event::Done(Box::new(Done { ok: true, text: "ok".into(), context: Some(77), ..Done::default() })));
    r.done(id).await;
    let manager = r.manager.clone();
    let stop = tokio::spawn(async move { manager.shutdown().await });
    f.closed().await;
    drop(f);
    timeout(WAIT, stop).await.unwrap().unwrap();

    let r = rig_at(r.dir.clone(), |_| {});
    let info = r.manager.history(id, 0).await.unwrap().info;
    assert_eq!((info.title.as_str(), info.archived), ("새 이름", true));
    let c = info.context.unwrap();
    assert_eq!((c.used, c.window, c.compactions), (77, None, 0));
}

#[tokio::test]
async fn attachments_are_stored_and_given_to_the_cli_by_path() {
    let mut r = rig();
    let file = r.manager.upload("메모.txt", b"hello".to_vec()).await.unwrap();
    assert_eq!((file.name.as_str(), file.size), ("메모.txt", 5));
    assert_eq!(r.manager.attachment(file.id.clone()).await.unwrap(), (file.clone(), b"hello".to_vec()));
    assert_eq!(r.manager.attachment("../etc".into()).await, Err(Error::MissingFile));
    assert_eq!(r.manager.upload("x", Vec::new()).await, Err(Error::Invalid));
    assert_eq!(r.manager.upload("x", vec![0; MAX_BYTES + 1]).await, Err(Error::TooLarge));

    let id = r.new_conversation().await;
    assert_eq!(r.manager.send_with_files(id, "x", vec!["f".repeat(32)]).await, Err(Error::MissingFile));
    assert_eq!(r.manager.send_with_files(id, "x", vec![file.id.clone(); 11]).await, Err(Error::TooMany));
    assert_eq!(r.manager.send_with_files(id, " ", Vec::new()).await, Err(Error::Invalid));

    r.manager.send_with_files(id, "", vec![file.id.clone()]).await.unwrap();
    let mut f = r.fake().await;
    let sent = f.sent().await;
    assert!(sent.starts_with("[첨부 파일]"), "{sent}");
    let path = sent.split("): ").nth(1).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), b"hello");
    let snap = r.manager.history(id, 0).await.unwrap();
    assert_eq!((snap.entries[0].text.as_str(), &snap.entries[0].attachments), ("", &vec![file.clone()]));
    assert_eq!(snap.info.title, "메모.txt");
}

fn work(index: u64, kind: WorkKind, title: &str) -> WorkUpdate {
    WorkUpdate::new(index, kind, title)
}

/// The next work notice of one conversation.
async fn next_work(r: &mut Rig, id: Id) -> (u64, WorkItem) {
    loop {
        let n = timeout(WAIT, r.notices.recv()).await.expect("no work notice").unwrap();
        if let (true, Update::Work { index, item }) = (n.id == id, n.update) {
            return (index, item);
        }
    }
}

#[tokio::test]
async fn work_is_sent_live_as_summaries_and_kept_with_the_reply() {
    let mut r = rig();
    let (id, f) = r.running().await;
    f.emit(Event::Text("앞".into()));
    let mut command = work(0, WorkKind::Command, "Say hi");
    command.description = Some("Say hi".into());
    command.detail.command = Some(clip("echo hi", 8192, 0));
    f.emit(Event::Work(Box::new(command)));
    let (index, first) = next_work(&mut r, id).await;
    assert_eq!((index, first.kind, first.text_offset, first.ok), (0, WorkKind::Command, 1, None));
    assert_eq!(first.id.len(), 32);
    f.emit(Event::Text("뒤".into()));
    // The result of the same item: same index and id, now with `ok`.
    let mut result = work(0, WorkKind::Command, "Say hi");
    result.ok = Some(true);
    result.detail.output = Some(clip("hi\n", 16384, 16384));
    f.emit(Event::Work(Box::new(result)));
    let (index, again) = next_work(&mut r, id).await;
    assert_eq!((index, again.id.as_str(), again.ok, again.at), (0, first.id.as_str(), Some(true), first.at));
    // A secret file keeps only its title and path.
    let mut env = work(1, WorkKind::Read, "/w/.env").at_path("/w/.env");
    env.detail.output = Some(clip("SECRET=1", 16384, 16384));
    env.added = Some(3);
    f.emit(Event::Work(Box::new(env)));
    let (_, hidden) = next_work(&mut r, id).await;
    assert!(hidden.hidden && hidden.added.is_none() && hidden.text_offset == 2);

    f.done("done");
    assert!(r.done(id).await.ok);
    let snap = r.manager.history(id, 0).await.unwrap();
    let entry = snap.entries.last().unwrap();
    assert_eq!((entry.work.len(), entry.work_dropped), (2, 0));
    assert_eq!(entry.work[0].id, first.id);
    let json = serde_json::to_value(entry).unwrap();
    assert_eq!((json["work"][0]["kind"].as_str(), json["work"][0]["text_offset"].as_u64()), (Some("command"), Some(1)));
    assert_eq!(json["work"][1]["hidden"], true);
    assert!(json["work"][1].get("added").is_none() && json["work"][0].get("path").is_none());
    // Before the reply, the user's record has no `work` key at all.
    let user = serde_json::to_value(&snap.entries[0]).unwrap();
    assert!(user.get("work").is_none() && user.get("work_dropped").is_none());

    let detail = r.manager.work(id, first.id.clone()).await.unwrap();
    assert_eq!((detail["command"]["text"].as_str(), detail["output"]["text"].as_str()), (Some("echo hi"), Some("hi\n")));
    assert_eq!(detail["output"]["truncated"], false);
    assert_eq!(r.manager.work(id, hidden.id.clone()).await, Err(Error::NotFound));
    assert!(!r.dir.join("work").join(id.to_string()).join(format!("{}.json", hidden.id)).exists());
    assert_eq!(r.manager.work(id, "../../etc".into()).await, Err(Error::NotFound));
    assert_eq!(r.manager.work(99, first.id.clone()).await, Err(Error::NotFound));
}

#[tokio::test]
async fn one_reply_keeps_the_latest_200_work_items() {
    let mut r = rig();
    let (id, f) = r.running().await;
    for i in 0..205u64 {
        f.emit(Event::Work(Box::new(work(i, WorkKind::Other, &format!("tool {i}")))));
    }
    f.done("done");
    r.done(id).await;
    let entry = r.manager.history(id, 0).await.unwrap().entries.pop().unwrap();
    assert_eq!((entry.work.len(), entry.work_dropped), (MAX_WORK, 5));
    assert_eq!(entry.work[0].title, "tool 5");
    assert_eq!(entry.work.last().unwrap().title, "tool 204");
}

#[tokio::test]
async fn old_details_are_dropped_to_keep_the_budget_and_deleting_removes_all() {
    let mut r = rig_at(temp(), |o| o.work_budget = 4000);
    let (id, f) = r.running().await;
    let mut items = Vec::new();
    for i in 0..4u64 {
        let mut update = work(i, WorkKind::Command, "big");
        update.detail.output = Some(clip(&"x".repeat(1000), 16384, 16384));
        f.emit(Event::Work(Box::new(update)));
        items.push(next_work(&mut r, id).await.1.id);
    }
    f.done("done");
    r.done(id).await;
    // The oldest detail goes first; the newest ones are kept.
    assert_eq!(r.manager.work(id, items[0].clone()).await, Err(Error::NotFound));
    assert!(r.manager.work(id, items[3].clone()).await.is_ok());
    assert!(r.dir.join("work").join(id.to_string()).join(format!("{}.json", items[1])).exists());

    r.manager.delete(id).await.unwrap();
    assert!(!r.dir.join("work").join(id.to_string()).exists());
}

#[tokio::test]
async fn a_saved_conversation_without_work_still_loads() {
    let dir = temp();
    std::fs::create_dir_all(&dir).unwrap();
    let entry = r#"{"seq":1,"role":"assistant","engine":"claude","text":"old","ok":true,"stopped":false,"error":null,"time":5}"#;
    let saved = format!(
        r#"{{"id":7,"title":"old","engine":"claude","model":null,"effort":null,"sessions":{{}},"updated":5,"next_seq":2,"busy":false,"interrupted":false,"history":[{entry}]}}"#
    );
    std::fs::write(dir.join("7.json"), saved).unwrap();
    let r = rig_at(dir, |_| {});
    let snap = r.manager.history(7, 0).await.unwrap();
    assert_eq!((snap.entries[0].text.as_str(), snap.entries[0].work.len()), ("old", 0));
}


/// A conversation file as an older relay wrote it, written by hand so that it can hold the removed `grok` engine.
fn saved_file(id: u64, engine: &str, sessions: serde_json::Value, history: serde_json::Value) -> String {
    serde_json::json!({
        "id": id, "title": "t", "engine": engine, "model": null, "effort": null, "sessions": sessions,
        "updated": 1, "next_seq": 3, "busy": true, "interrupted": false, "history": history,
    })
    .to_string()
}

fn entry(seq: u64, role: &str, engine: &str, text: &str) -> serde_json::Value {
    serde_json::json!({"seq": seq, "role": role, "engine": engine, "text": text, "ok": true, "stopped": false,
        "error": null, "time": 1})
}

#[tokio::test]
async fn grok_files_are_left_alone_and_other_conversations_load() {
    let dir = temp();
    std::fs::create_dir_all(&dir).unwrap();
    // Ids are Unix milliseconds, so this one is in the future and a new conversation would get a smaller number if the
    // skipped files were not counted.
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64;
    let (grok, grok_tmp, mixed) = (now + 3_600_000, now + 3_600_001, 42u64);
    let grok_file = dir.join(format!("{grok}.json"));
    let grok_tmp_file = dir.join(format!("{grok_tmp}.tmp"));
    let mixed_file = dir.join(format!("{mixed}.json"));
    std::fs::write(&grok_file, saved_file(grok, "grok", serde_json::json!({"grok": "g-1"}), serde_json::json!([entry(1, "user", "grok", "hi")]))).unwrap();
    std::fs::write(&grok_tmp_file, saved_file(grok_tmp, "grok", serde_json::json!({}), serde_json::json!([]))).unwrap();
    // Claude conversation that was switched from grok: its session for grok and its old grok message must not stop it loading.
    let history = serde_json::json!([entry(1, "user", "claude", "a"), entry(2, "assistant", "grok", "old grok answer")]);
    std::fs::write(&mixed_file, saved_file(mixed, "claude", serde_json::json!({"claude": "c-1", "grok": "g-1"}), history)).unwrap();
    // A leftover of an interrupted save that is not grok is still removed, as before.
    std::fs::write(dir.join("7.tmp"), "not json").unwrap();
    let grok_before = std::fs::read(&grok_file).unwrap();
    let tmp_before = std::fs::read(&grok_tmp_file).unwrap();

    let mut r = rig_at(dir.clone(), |_| {});
    assert_eq!(r.manager.list().await.unwrap().iter().map(|i| i.id).collect::<Vec<_>>(), [mixed]);
    assert_eq!(r.manager.history(grok, 0).await.err(), Some(Error::NotFound));
    let snapshot = r.manager.history(mixed, 0).await.unwrap();
    assert_eq!(snapshot.info.engine, Engine::Claude);
    assert_eq!(
        snapshot.entries.iter().map(|e| (e.engine, e.text.as_str())).collect::<Vec<_>>(),
        [(Engine::Claude, "a"), (Engine::Claude, "old grok answer")]
    );
    assert!(!dir.join("7.tmp").exists());

    // The mixed conversation keeps its own session. Its new work saves it, and a new conversation takes a number past the grok ones.
    r.manager.send(mixed, "next").await.unwrap();
    assert_eq!(r.fake().await.config.session_id.as_deref(), Some("c-1"));
    let new = r.new_conversation().await;
    assert!(new > grok_tmp, "{new} reuses a number of a skipped grok file");
    r.manager.delete(new).await.unwrap();
    r.manager.shutdown().await;
    assert!(!dir.join(format!("{new}.json")).exists());

    // After a restart, the grok files are still there and unchanged, and still not loaded.
    let r = rig_at(dir.clone(), |_| {});
    assert_eq!(r.manager.list().await.unwrap().iter().map(|i| i.id).collect::<Vec<_>>(), [mixed]);
    assert_eq!(std::fs::read(&grok_file).unwrap(), grok_before);
    assert_eq!(std::fs::read(&grok_tmp_file).unwrap(), tmp_before);
    assert!(std::fs::read_to_string(&mixed_file).unwrap().contains("\"engine\":\"claude\""));
}

/// Waits until a user message with this text is announced for the conversation.
async fn user_message(r: &mut Rig, id: Id, text: &str) -> Entry {
    timeout(WAIT, async {
        loop {
            let n = r.notices.recv().await.unwrap();
            if let (true, Update::Message(e)) = (n.id == id, n.update)
                && e.role == Role::User
                && e.text == text
            {
                return e;
            }
        }
    })
    .await
    .expect("no message")
}

async fn held(r: &Rig, id: Id) -> Vec<String> {
    r.manager.history(id, 0).await.unwrap().info.queued.iter().map(|q| q.text.clone()).collect()
}

#[tokio::test]
async fn held_message_waits_for_the_running_turn_then_becomes_a_normal_message() {
    let mut r = rig();
    let (id, mut f) = r.running().await;
    let qid = r.manager.send_message(id, "later".into(), Vec::new(), true).await.unwrap().expect("held");
    let snap = r.manager.history(id, 0).await.unwrap();
    assert_eq!((snap.info.queued.len(), snap.info.queued[0].id.as_str()), (1, qid.as_str()));
    assert_eq!(snap.info.queued[0].text, "later");
    assert!(snap.info.queued[0].created > 0);
    assert!(snap.entries.iter().all(|e| e.text != "later"), "held text is not in the history");
    // The running turn is the state; held messages also count as working (see the status test).
    assert_eq!(snap.info.state, State::Running);
    assert!(!snap.info.queue_paused);
    assert_eq!(r.manager.busy().await.unwrap(), 1);

    f.quiet().await; // Not handed to the CLI while the turn runs.
    f.done("first");
    r.done(id).await;
    assert_eq!(f.sent().await, "later");
    user_message(&mut r, id, "later").await;
    assert!(held(&r, id).await.is_empty());
    f.turn("second");
    r.done(id).await;
    f.quiet().await;
}

#[tokio::test]
async fn held_messages_count_as_working_for_status() {
    let mut r = rig();
    let (id, mut f) = r.running().await;
    r.manager.send_message(id, "a".into(), Vec::new(), true).await.unwrap().unwrap();
    // When the first turn ends, the held message starts at once, so the conversation is running again and counts as busy.
    assert_eq!(r.manager.busy().await.unwrap(), 1);
    f.emit(Event::Done(Box::new(Done { ok: true, text: "1".into(), ..Done::default() })));
    r.done(id).await;
    assert_eq!(f.sent().await, "a");
    f.quiet().await;
    assert_eq!(r.state(id).await, State::Running);
    f.done("2");
    r.done(id).await;
    assert_eq!(r.manager.busy().await.unwrap(), 0);
}

#[tokio::test]
async fn held_messages_run_one_turn_each_in_order() {
    let mut r = rig();
    let (id, mut f) = r.running().await;
    r.manager.send_message(id, "a".into(), Vec::new(), true).await.unwrap().unwrap();
    r.manager.send_message(id, "b".into(), Vec::new(), true).await.unwrap().unwrap();
    f.done("1");
    r.done(id).await;
    assert_eq!(f.sent().await, "a");
    f.quiet().await; // `b` waits for the turn of `a`.
    f.turn("2");
    r.done(id).await;
    assert_eq!(f.sent().await, "b");
    f.turn("3");
    r.done(id).await;
    f.quiet().await;
    assert_eq!(r.state(id).await, State::Idle);
}

#[tokio::test]
async fn plain_message_joins_the_held_line_so_order_is_kept() {
    let mut r = rig();
    let (id, mut f) = r.running().await;
    assert!(r.manager.send_message(id, "a".into(), Vec::new(), true).await.unwrap().is_some());
    // No `queue` flag, but something is held: it is held too and does not steer the running turn.
    assert!(r.manager.send_message(id, "b".into(), Vec::new(), false).await.unwrap().is_some());
    assert_eq!(held(&r, id).await, ["a", "b"]);
    f.quiet().await;
    f.done("1");
    r.done(id).await;
    assert_eq!(f.sent().await, "a");
}

#[tokio::test]
async fn queue_flag_on_an_idle_conversation_is_a_normal_send() {
    let mut r = rig();
    let id = r.new_conversation().await;
    assert_eq!(r.manager.send_message(id, "now".into(), Vec::new(), true).await.unwrap(), None);
    let mut f = r.fake().await;
    assert_eq!(f.sent().await, "now");
    assert!(held(&r, id).await.is_empty());
}

#[tokio::test]
async fn plain_message_still_steers_the_running_turn_when_nothing_is_held() {
    let mut r = rig();
    let (id, mut f) = r.running().await;
    assert_eq!(r.manager.send_message(id, "steer".into(), Vec::new(), false).await.unwrap(), None);
    assert_eq!(f.sent().await, "steer");
}

#[tokio::test]
async fn interrupt_keeps_held_messages_and_pauses_until_a_new_message() {
    let mut r = rig();
    let (id, mut f) = r.running().await;
    r.manager.send_message(id, "kept".into(), Vec::new(), true).await.unwrap().unwrap();
    r.manager.interrupt(id).await.unwrap();
    assert!(matches!(f.command().await, Command::Interrupt));
    f.emit(Event::Done(Box::new(Done { stopped: true, ..Done::default() })));
    assert!(r.done(id).await.stopped);
    let info = r.manager.history(id, 0).await.unwrap().info;
    assert_eq!((info.queued.len(), info.queue_paused, info.state), (1, true, State::Idle));
    f.quiet().await; // Paused: nothing is sent.
    assert_eq!(r.manager.busy().await.unwrap(), 0);

    // Any new message resumes the queue. The held one goes first.
    assert!(r.manager.send_message(id, "new".into(), Vec::new(), false).await.unwrap().is_some());
    assert_eq!(f.sent().await, "kept");
    assert!(!r.manager.history(id, 0).await.unwrap().info.queue_paused);
    f.turn("k");
    r.done(id).await;
    assert_eq!(f.sent().await, "new");
}

#[tokio::test]
async fn send_now_resumes_the_queue_and_goes_into_the_running_turn() {
    let mut r = rig();
    let (id, mut f) = r.running().await;
    let qid = r.manager.send_message(id, "x".into(), Vec::new(), true).await.unwrap().unwrap();
    r.manager.queue_action(id, qid.clone(), true).await.unwrap();
    assert_eq!(f.sent().await, "x");
    assert!(r.manager.history(id, 0).await.unwrap().info.queued.is_empty());
    assert_eq!(r.manager.queue_action(id, qid, true).await, Err(Error::NotFound));
}

#[tokio::test]
async fn send_now_resumes_a_paused_queue() {
    let mut r = rig();
    let (id, mut f) = r.running().await;
    r.manager.send_message(id, "a".into(), Vec::new(), true).await.unwrap().unwrap();
    let second = r.manager.send_message(id, "b".into(), Vec::new(), true).await.unwrap().unwrap();
    r.manager.interrupt(id).await.unwrap();
    assert!(matches!(f.command().await, Command::Interrupt));
    f.emit(Event::Done(Box::new(Done { stopped: true, ..Done::default() })));
    r.done(id).await;
    assert!(r.manager.history(id, 0).await.unwrap().info.queue_paused);
    // `b` is sent now, so the queue resumes, and `a` stays held behind it.
    r.manager.queue_action(id, second, true).await.unwrap();
    assert_eq!(f.sent().await, "b");
    assert_eq!(held(&r, id).await, ["a"]);
    assert!(!r.manager.history(id, 0).await.unwrap().info.queue_paused);
    f.done("b");
    r.done(id).await;
    assert_eq!(f.sent().await, "a");
}

#[tokio::test]
async fn delete_removes_one_held_message() {
    let mut r = rig();
    let (id, mut f) = r.running().await;
    let a = r.manager.send_message(id, "a".into(), Vec::new(), true).await.unwrap().unwrap();
    r.manager.send_message(id, "b".into(), Vec::new(), true).await.unwrap().unwrap();
    r.manager.queue_action(id, a.clone(), false).await.unwrap();
    assert_eq!(held(&r, id).await, ["b"]);
    assert_eq!(r.manager.queue_action(id, a, false).await, Err(Error::NotFound));
    assert_eq!(r.manager.queue_action(9, "x".repeat(32), false).await, Err(Error::NotFound));
    f.done("1");
    r.done(id).await;
    assert_eq!(f.sent().await, "b");
}

#[tokio::test]
async fn at_most_twenty_held_messages() {
    let mut r = rig();
    let (id, _f) = r.running().await;
    for i in 0..MAX_QUEUE {
        r.manager.send_message(id, format!("m{i}"), Vec::new(), true).await.unwrap().unwrap();
    }
    assert_eq!(held(&r, id).await.len(), 20);
    assert_eq!(r.manager.send_message(id, "21st".into(), Vec::new(), true).await, Err(Error::Full));
    assert_eq!(r.manager.send_message(id, "21st".into(), Vec::new(), false).await, Err(Error::Full));
    assert_eq!(held(&r, id).await.len(), 20);
}

#[tokio::test]
async fn failed_turn_pauses_the_queue() {
    let mut r = rig();
    let (id, mut f) = r.running().await;
    r.manager.send_message(id, "a".into(), Vec::new(), true).await.unwrap().unwrap();
    f.emit(Event::Done(Box::new(Done { ok: false, error: Some(Failure::Failed), ..Done::default() })));
    let done = r.done(id).await;
    assert!(!done.ok);
    let info = r.manager.history(id, 0).await.unwrap().info;
    assert_eq!((info.queue_paused, info.queued.len()), (true, 1));
    f.quiet().await;
    r.manager.send(id, "new").await.unwrap();
    assert_eq!(f.sent().await, "a");
}

#[tokio::test]
async fn push_waits_until_the_queue_drains_or_pauses() {
    let (tx, mut ended) = mpsc::unbounded_channel();
    let mut r = rig_at(temp(), move |o| {
        o.finished = Some(Finished(Arc::new(move |e: Ended| {
            let _ = tx.send(e);
        })));
    });
    let (id, mut f) = r.running().await;
    r.manager.send_message(id, "a".into(), Vec::new(), true).await.unwrap().unwrap();
    f.done("first");
    r.done(id).await;
    assert!(timeout(QUIET, ended.recv()).await.is_err(), "no push while a held message runs");
    assert_eq!(f.sent().await, "a");
    f.done("second");
    r.done(id).await;
    assert_eq!(timeout(WAIT, ended.recv()).await.unwrap().unwrap().reply, "second");
}

#[tokio::test]
async fn compact_and_switch_are_refused_while_messages_are_held() {
    let mut r = rig();
    let (id, mut f) = r.running().await;
    r.manager.send_message(id, "a".into(), Vec::new(), true).await.unwrap().unwrap();
    r.manager.interrupt(id).await.unwrap();
    assert!(matches!(f.command().await, Command::Interrupt));
    f.emit(Event::Done(Box::new(Done { stopped: true, ..Done::default() })));
    r.done(id).await;
    // The turn is over and the queue is paused, yet the held message keeps both refused.
    assert_eq!(r.state(id).await, State::Idle);
    assert_eq!(r.manager.compact(id).await, Err(Error::Busy));
    assert_eq!(r.manager.switch(id, Engine::Codex, None, None).await, Err(Error::Busy));
    // Once the message is gone, they are allowed again.
    let qid = r.manager.history(id, 0).await.unwrap().info.queued[0].id.clone();
    r.manager.queue_action(id, qid, false).await.unwrap();
    assert!(r.manager.compact(id).await.is_ok());
}

#[tokio::test]
async fn held_attachments_stay_valid_until_delivery() {
    let mut r = rig();
    let file = r.manager.upload("메모.txt", b"hello".to_vec()).await.unwrap();
    let (id, mut f) = r.running().await;
    r.manager.send_message(id, String::new(), vec![file.id.clone()], true).await.unwrap().unwrap();
    f.done("1");
    r.done(id).await;
    let sent = f.sent().await;
    assert!(sent.starts_with("[첨부 파일]"), "{sent}");
    let path = sent.split("): ").nth(1).unwrap();
    assert_eq!(std::fs::read(path).unwrap(), b"hello");
    let delivered = user_message(&mut r, id, "").await;
    assert_eq!(delivered.attachments, vec![file]);
}

#[tokio::test]
async fn deleting_the_conversation_drops_held_messages() {
    let mut r = rig();
    let (id, _f) = r.running().await;
    r.manager.send_message(id, "a".into(), Vec::new(), true).await.unwrap().unwrap();
    r.manager.delete(id).await.unwrap();
    assert_eq!(r.manager.history(id, 0).await.err(), Some(Error::NotFound));
    assert!(!r.dir.join(format!("{id}.json")).exists());
}

#[tokio::test]
async fn held_messages_survive_a_restart_and_the_queue_starts_paused() {
    let mut r = rig();
    let (id, f) = r.running().await;
    r.manager.send_message(id, "kept".into(), Vec::new(), true).await.unwrap().unwrap();
    let manager = r.manager.clone();
    let stop = tokio::spawn(async move { manager.shutdown().await });
    let mut f = f;
    f.closed().await;
    drop(f);
    timeout(WAIT, stop).await.unwrap().unwrap();

    let mut r = rig_at(r.dir.clone(), |_| {});
    let info = r.manager.history(id, 0).await.unwrap().info;
    assert_eq!((info.queued.len(), info.queue_paused), (1, true));
    assert_ne!(info.state, State::Queued);
    r.no_start().await;
    assert!(r.manager.send_message(id, "new".into(), Vec::new(), false).await.unwrap().is_some());
    let mut f = r.fake().await;
    assert_eq!(f.sent().await, "kept");
    user_message(&mut r, id, "kept").await;
}

#[tokio::test]
async fn held_message_waits_out_the_settle_window_after_a_steered_turn() {
    // A long settle window, so that the checks below run well inside it.
    let mut r = rig_at(temp(), |o| o.settle = Duration::from_secs(2));
    let (id, mut f) = r.running().await;
    // A plain message steers the running turn, so the turn is still settling when it ends.
    r.manager.send_message(id, "steer".into(), Vec::new(), false).await.unwrap();
    assert_eq!(f.sent().await, "steer");
    r.manager.send_message(id, "held".into(), Vec::new(), true).await.unwrap().unwrap();
    f.done("1");
    r.done(id).await;
    assert_eq!(r.state(id).await, State::Queued);
    // Nothing is sent during the settle window; then the held message starts its own turn.
    f.quiet().await;
    assert_eq!(f.sent().await, "held");
    user_message(&mut r, id, "held").await;
}

#[tokio::test]
async fn agent_files_follow_the_active_reply_for_both_engines() {
    let mut r = rig_at(temp(), |o| o.relay_url = Some("http://127.0.0.1:12345".into()));
    let mut previous: Option<String> = None;
    for engine in [Engine::Claude, Engine::Codex] {
        let id = r.manager.create(engine, None, None, None).await.unwrap().id;
        r.manager.send(id, "send a file").await.unwrap();
        let mut f = r.fake().await;
        f.sent().await;
        let token = f.config.send.as_ref().unwrap().token.clone();
        if let Some(old) = previous.replace(token.clone()) {
            assert_ne!(old, token);
            assert!(r.manager.agent_file(old, "other".into(), vec![1]).await.is_err());
        }
        assert!(r.manager.agent_file("wrong".into(), "x".into(), vec![1]).await.is_err());
        assert!(r.manager.agent_file(token.clone(), "empty".into(), vec![]).await.is_err());
        assert!(r.manager.agent_file(token.clone(), "large".into(), vec![0; MAX_BYTES + 1]).await.is_err());
        f.emit(Event::TurnStarted);
        let mut files = Vec::new();
        for _ in 0..10 {
            files.push(r.manager.agent_file(token.clone(), "picture.png".into(), vec![1, 2]).await.unwrap());
        }
        assert!(matches!(r.manager.agent_file(token.clone(), "extra".into(), vec![1]).await, Err(Error::TooMany)));
        f.emit(Event::Done(Box::new(Done {
            ok: engine == Engine::Claude,
            stopped: engine == Engine::Codex,
            ..Done::default()
        })));
        r.done(id).await;
        let snap = r.manager.history(id, 0).await.unwrap();
        assert_eq!(snap.entries.last().unwrap().attachments, files);
        assert_eq!(snap.entries.last().unwrap().text, "");
        assert_eq!(r.manager.attachment(files[0].id.clone()).await.unwrap().1, vec![1, 2]);
        assert!(matches!(r.manager.agent_file(token.clone(), "late".into(), vec![1]).await, Err(Error::Busy)));
        r.manager.send(id, "next turn").await.unwrap();
        f.sent().await;
        f.emit(Event::TurnStarted);
        let failed = r.manager.agent_file(token, "failed.txt".into(), vec![3]).await.unwrap();
        f.emit(Event::Done(Box::new(Done { error: Some(Failure::Failed), ..Done::default() })));
        r.done(id).await;
        assert_eq!(r.manager.history(id, 0).await.unwrap().entries.last().unwrap().attachments, vec![failed]);
    }
}

#[tokio::test]
async fn delegate_notice_waits_and_deduplicates_across_restart() {
    let mut r = rig();
    let (id, mut f) = r.running().await;
    let other = r.new_conversation().await;
    r.manager.delegate_notice(id, "job-1".into(), "automatic notice".into()).await.unwrap();
    r.manager.delegate_notice(id, "job-1".into(), "automatic notice".into()).await.unwrap();
    assert_eq!(r.manager.history(id, 0).await.unwrap().info.queued.len(), 1);
    assert!(r.manager.history(other, 0).await.unwrap().info.queued.is_empty());
    f.quiet().await;
    f.done("done");
    assert_eq!(f.sent().await, "automatic notice");
    f.turn("acknowledged");
    r.wait_state(id, State::Idle).await;
    let manager = r.manager.clone();
    let stop = tokio::spawn(async move { manager.shutdown().await });
    f.closed().await;
    stop.await.unwrap();
    let mut r = rig_at(r.dir.clone(), |_| {});
    r.manager.delegate_notice(id, "job-1".into(), "automatic notice".into()).await.unwrap();
    r.no_start().await;
}

#[tokio::test]
async fn schedules_survive_downtime_and_wait_for_busy_conversation() {
    let mut r = rig();
    let id = r.new_conversation().await;
    let delay = || ScheduleWhen::Delay(MIN_SCHEDULE_DELAY_MS);
    let first = r.manager.schedule_add(id, delay(), "check swap".into()).await.unwrap();
    let cancelled = r.manager.schedule_add(id, delay(), "cancel me".into()).await.unwrap();
    r.manager.schedule_cancel(id, cancelled.id).await.unwrap();
    assert_eq!(r.manager.schedule_list(id).await.unwrap(), vec![first.clone()]);
    r.manager.shutdown().await;
    sleep(Duration::from_millis(MIN_SCHEDULE_DELAY_MS + 100)).await;
    r = rig_at(r.dir.clone(), |_| {});
    let mut f = r.fake().await;
    let text = f.sent().await;
    assert!(text.contains("승인이 아닙니다"));
    assert!(text.ends_with("check swap"));
    assert!(r.manager.schedule_list(id).await.unwrap().is_empty());
    f.emit(Event::TurnStarted);
    let second = r.manager.schedule_add(id, delay(), "follow up".into()).await.unwrap();
    sleep(Duration::from_millis(MIN_SCHEDULE_DELAY_MS + 1100)).await;
    assert_eq!(r.manager.schedule_list(id).await.unwrap(), vec![second.clone()]);
    assert_eq!(r.manager.history(id, 0).await.unwrap().info.queued[0].id, second.id);
    f.quiet().await;
    f.done("done");
    assert!(f.sent().await.ends_with("follow up"));
    f.turn("finished");
    r.wait_state(id, State::Idle).await;
    for _ in 0..3 {
        r.manager.schedule_add(id, delay(), "more".into()).await.unwrap();
    }
    assert_eq!(r.manager.schedule_add(id, delay(), "too many".into()).await, Err(Error::Full));
    let manager = r.manager.clone();
    let stop = tokio::spawn(async move { manager.shutdown().await });
    f.closed().await;
    stop.await.unwrap();
    r = rig_at(r.dir.clone(), |_| {});
    assert_eq!(r.manager.schedule_add(id, delay(), "too many".into()).await, Err(Error::Full));
    r.manager.send(id, "owner spoke").await.unwrap();
    let mut f = r.fake().await;
    assert_eq!(f.sent().await, "owner spoke");
    assert!(r.manager.schedule_add(id, delay(), "allowed again".into()).await.is_ok());
    assert_eq!(r.manager.history(id, 0).await.unwrap().entries.iter()
        .filter(|e| e.text.ends_with("check swap")).count(), 1);
}

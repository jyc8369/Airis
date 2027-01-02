//! 가짜 starter로 대화 관리자를 시험한다. 진짜 CLI는 켜지 않는다.
use std::collections::VecDeque;
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use airis_relay::adapter::{AgentUpdate, Command, Config, Done, Event, Failure, Handle};
use airis_relay::attachments::MAX_BYTES;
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

    /// 새 대화를 만들어 작업을 돌리고 있는 어댑터를 돌려준다.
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
    f.emit(Event::Status("생각 중".into()));
    sleep(QUIET).await;
    let snap = r.manager.history(id, 0).await.unwrap();
    assert_eq!((snap.partial.as_str(), snap.status.as_deref()), ("반", Some("생각 중")));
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
    // 두 번째에도 시작 전에 죽으면 포기한다.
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
    // Done 없이 죽어도 끝을 만들어 준다.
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
    // 첫째를 다시 써서 둘째가 가장 오래된 것이 된다.
    r.manager.send(all[0].0, "touch").await.unwrap();
    all[0].1.sent().await;
    all[0].1.turn("ok");
    r.done(all[0].0).await;
    let fourth = r.new_conversation().await;
    r.manager.send(fourth, "new").await.unwrap();
    all[1].1.closed().await;
    r.no_start().await; // 닫힐 때까지는 자리가 없다.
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
    r.manager.send(id, "back").await.unwrap(); // 닫히는 중에 온 말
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
    // start가 NoSession으로 실패해도 지운다.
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
    f.quiet().await; // 끼워 넣은 말이 다음 작업이 될 수 있다.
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
    assert_eq!(r.manager.switch(id, Engine::Grok, None, None).await.err(), Some(Error::Busy));
    f.done("ok");
    r.done(id).await;
    r.manager.switch(id, Engine::Grok, None, None).await.unwrap();
    f.closed().await;
    drop(f);
    r.manager.send(id, "g").await.unwrap();
    let mut g = r.fake().await;
    assert_eq!((g.engine, g.config.session_id.clone()), (Engine::Grok, None));
    g.sent().await;
    g.emit(Event::Session("grok-1".into()));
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
    // 닫히는 동안의 이벤트는 버린다.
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
    // 임시 파일 자리에 폴더가 있으면 다시 저장할 수 없다.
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
    /// 이력의 `info`가 조건을 채울 때까지 기다린다.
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
    assert_eq!(done.text, "대화를 압축했습니다.");
    let snap = r.manager.history(id, 0).await.unwrap();
    assert_eq!(snap.entries.last().unwrap().text, "대화를 압축했습니다.");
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
    f.emit(Event::Agent(AgentUpdate::Status { id: "t2".into(), text: "읽는 중".into() }));
    let info = r.info_until(id, |i| i.agents.get(1).is_some_and(|a| a.status.is_some())).await;
    let (outer, inner) = (&info.agents[0], &info.agents[1]);
    assert_eq!((outer.title.as_str(), outer.state, outer.parent.as_deref(), outer.model.as_deref()), ("조사", AgentState::Running, None, Some("haiku")));
    assert_eq!((inner.state, inner.parent.as_deref(), inner.status.as_deref()), (AgentState::Running, Some("t1"), Some("읽는 중")));
    f.emit(Event::Agent(AgentUpdate::Ended { id: "t2".into(), ok: false }));
    r.info_until(id, |i| i.agents.get(1).is_some_and(|a| a.state == AgentState::Failed)).await;
    // 작업이 끝나도 목록은 남고, 남은 에이전트는 모두 끝난다(성공한 작업이면 done).
    f.done("끝");
    r.done(id).await;
    let info = r.manager.history(id, 0).await.unwrap().info;
    let states: Vec<_> = info.agents.iter().map(|a| (a.id.as_str(), a.state)).collect();
    assert_eq!(states, [("t1", AgentState::Done), ("t2", AgentState::Failed)]);
    assert!(info.agents.iter().all(|a| a.ended.is_some()), "{info:?}");
    assert_eq!(info.agents[1].parent.as_deref(), Some("t1"));

    // 다음 작업이 시작되면 지난 목록은 비운다.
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

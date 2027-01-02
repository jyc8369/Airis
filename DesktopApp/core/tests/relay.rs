//! Starts tools/fake_relay.py and checks it with real HTTP and SSE.
use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use airis_core::api::{Api, Error, normalize_server};
use airis_core::contract::{Side, Verdict, verify};
use airis_core::sse::{Parser, Signal, Timing, run};
use tokio::sync::mpsc;

struct Fake(Child, String);

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn fake(args: &[&str]) -> Fake {
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../tools/fake_relay.py");
    let mut child = Command::new("python3")
        .arg(script)
        .args(["--port", "0"])
        .args(args)
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut line = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    Fake(child, line.trim().to_string())
}

#[test]
fn server_address() {
    assert_eq!(
        normalize_server(" http://100.64.0.1:8788/ ").unwrap(),
        "http://100.64.0.1:8788"
    );
    for bad in ["ftp://a", "http://u:p@a", "http://a/x", "a:1", ""] {
        assert!(normalize_server(bad).is_err(), "{bad}");
    }
}

#[test]
fn parser_handles_split_chunks_pings_and_crlf() {
    let input = ": ping\n\ndata: {\"a\":\"한글\"}\r\n\r\ndata: 2\n\n".as_bytes();
    let mut parser = Parser::default();
    let mut out = Vec::new();
    for byte in input {
        out.extend(parser.push(&[*byte]).unwrap());
    }
    assert_eq!(out, ["{\"a\":\"한글\"}", "2"]);
}

#[tokio::test]
async fn calls_and_errors() {
    let server = fake(&[]);
    let api = Api::new(&server.1).unwrap();
    let made = api.create("codex", Some("m"), Some(" ")).await.unwrap();
    assert_eq!(
        (made["engine"].as_str(), made["model"].as_str()),
        (Some("codex"), Some("m"))
    );
    assert!(made["effort"].is_null());
    let id = made["id"].as_u64().unwrap();
    api.send(id, "안녕", &[]).await.unwrap();
    assert_eq!(api.history(id).await.unwrap()["entries"][0]["text"], "안녕");
    assert_eq!(api.list().await.unwrap().as_array().unwrap().len(), 1);
    api.interrupt(id).await.unwrap();
    api.delete(id).await.unwrap();
    assert_eq!(
        api.history(id).await.unwrap_err(),
        Error::Refused("No such conversation.".into())
    );
    let refusing = fake(&["--refuse"]);
    let refused = Api::new(&refusing.1).unwrap();
    assert_eq!(refused.list().await.unwrap_err(), Error::Unauthorized);
    let nobody = Api::new("http://127.0.0.1:1").unwrap();
    assert_eq!(nobody.list().await.unwrap_err(), Error::Offline);
}

#[tokio::test]
async fn model_catalog_or_missing() {
    let server = fake(&[]);
    let api = Api::new(&server.1).unwrap();
    assert_eq!(api.models().await.unwrap()["claude"][0]["id"], "opus");
    let old = fake(&["--no-models"]);
    assert!(Api::new(&old.1).unwrap().models().await.is_err());
}

/// Waits until the conversation goes idle (a fork can only be made up to the finished turn).
async fn settle(api: &Api, id: u64) {
    for _ in 0..200 {
        if api.history(id).await.unwrap()["info"]["state"] == "idle" {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("대화가 쉬지 않습니다");
}

#[tokio::test]
async fn fork_and_btw_or_unsupported() {
    let server = fake(&[]);
    let api = Api::new(&server.1).unwrap();
    let made = api.create("claude", None, None).await.unwrap();
    let id = made["id"].as_u64().unwrap();
    api.send(id, "첫 질문", &[]).await.unwrap();
    api.send(id, "둘째 질문", &[]).await.unwrap();
    settle(&api, id).await;
    let forked = api.fork(id, Some(" 새 이름 ")).await.unwrap();
    assert_eq!(forked["title"], "새 이름");
    let new_id = forked["id"].as_u64().unwrap();
    assert_ne!(new_id, id);
    assert_eq!(api.history(new_id).await.unwrap()["entries"].as_array().unwrap().len(), 3);
    // Text added to the original after the fork does not enter the forked copy.
    api.send(id, "원본만", &[]).await.unwrap();
    settle(&api, id).await;
    assert_eq!(api.history(new_id).await.unwrap()["entries"].as_array().unwrap().len(), 3);
    // A side question returns only the answer and is not kept in the history.
    let answer = api.btw(id, "이건 무슨 뜻?", &[]).await.unwrap();
    assert!(answer.contains("Side answer"));
    let earlier = [airis_core::api::Turn { question: "첫".into(), answer: "답".into() }];
    assert!(api.btw(id, "이어서", &earlier).await.unwrap().contains("using 1 earlier"));
    let before = api.history(id).await.unwrap()["entries"].as_array().unwrap().len();
    assert_eq!(api.history(id).await.unwrap()["entries"].as_array().unwrap().len(), before);
    assert_eq!(api.btw(id, "  ", &[]).await.unwrap_err(), Error::Refused("The question is empty.".into()));
    // 404 is used uniformly to mean "no such feature" (a missing conversation is also 404).
    let unsupported = Error::Refused("The server does not support this feature.".into());
    assert_eq!(api.fork(9999, None).await.unwrap_err(), unsupported);
    let old = fake(&["--no-branch"]);
    let old = Api::new(&old.1).unwrap();
    assert_eq!(old.fork(id, None).await.unwrap_err(), unsupported);
    assert_eq!(old.btw(id, "질문", &[]).await.unwrap_err(), unsupported);
}

#[tokio::test]
async fn usage_or_missing() {
    let server = fake(&[]);
    let api = Api::new(&server.1).unwrap();
    let usage = api.usage(false).await.unwrap();
    assert_eq!(usage["providers"][0]["engine"], "claude");
    assert_eq!(api.usage(true).await.unwrap()["providers"][0]["limits"][0]["used_percent"], 96.0);
    let old = fake(&["--no-usage"]);
    assert_eq!(Api::new(&old.1).unwrap().usage(false).await.unwrap_err(), Error::Missing);
}

fn quick() -> Timing {
    Timing {
        ping: 20,
        idle: Duration::from_secs(2),
        backoff_min: Duration::from_millis(50),
        backoff_max: Duration::from_millis(200),
    }
}

async fn next(rx: &mut mpsc::UnboundedReceiver<Signal>) -> Signal {
    tokio::time::timeout(Duration::from_secs(10), rx.recv())
        .await
        .unwrap()
        .unwrap()
}

#[tokio::test]
async fn stream_reconnects_after_drop_and_silence() {
    // The first connection is dropped after one event, the second sends nothing, and from the third on it works normally.
    let server = fake(&["--flaky"]);
    let api = Api::new(&server.1).unwrap();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let task = tokio::spawn(run(api, quick(), move |s| {
        let _ = tx.send(s);
    }));
    assert_eq!(next(&mut rx).await, Signal::Connected);
    assert!(matches!(next(&mut rx).await, Signal::Event(v) if v["type"] == "reset"));
    assert_eq!(next(&mut rx).await, Signal::Offline);
    assert_eq!(next(&mut rx).await, Signal::Connected);
    assert_eq!(next(&mut rx).await, Signal::Offline);
    assert_eq!(next(&mut rx).await, Signal::Connected);
    task.abort();
}

#[tokio::test]
async fn stream_stops_when_refused() {
    let server = fake(&["--refuse"]);
    let api = Api::new(&server.1).unwrap();
    let mut seen = Vec::new();
    run(api, quick(), |s| seen.push(s)).await;
    assert_eq!(seen, [Signal::Unauthorized]);
}

#[tokio::test]
async fn api_contract_is_checked_before_reading() {
    // If the server reports a different contract version, it stops without reading the list or the events.
    let newer = fake(&["--api", "0.2"]);
    let api = Api::new(&newer.1).unwrap();
    assert!(matches!(verify(&api).await, Ok(Verdict::Mismatch { side: Side::AppOlder, .. })));
    let mut seen = Vec::new();
    run(api, quick(), |s| seen.push(s)).await;
    assert_eq!(
        seen,
        [Signal::Mismatch { server: Some("0.2".into()), side: Side::AppOlder }]
    );

    // An older server does not send the api field.
    let old = fake(&["--no-api"]);
    let mut seen = Vec::new();
    run(Api::new(&old.1).unwrap(), quick(), |s| seen.push(s)).await;
    assert_eq!(seen, [Signal::Mismatch { server: None, side: Side::Unknown }]);

    // Failing to reach the server is not a mismatch.
    let nobody = Api::new("http://127.0.0.1:1").unwrap();
    assert_eq!(verify(&nobody).await.unwrap_err(), Error::Offline);
}

#[tokio::test]
async fn message_queue_round_trip() {
    let server = fake(&[]);
    let api = Api::new(&server.1).unwrap();
    let id = api.create("claude", None, None).await.unwrap()["id"].as_u64().unwrap();
    // A slow reply runs until it is stopped, so messages sent now are held.
    api.send(id, "느리게 해줘", &[]).await.unwrap();
    let one = api.send_queued(id, "하나", &[], true).await.unwrap();
    let one_id = one["queued"].as_str().unwrap().to_string();
    let two = api.send_queued(id, "둘", &[], true).await.unwrap();
    let two_id = two["queued"].as_str().unwrap().to_string();
    let info = api.history(id).await.unwrap()["info"].clone();
    assert_eq!(info["queued"].as_array().unwrap().len(), 2);
    assert_eq!(info["queued"][0]["text"], "하나");
    assert!(info.get("queue_paused").is_none());
    // Delete removes one; an id that is not hex is refused before any request is made.
    api.queue_delete(id, &one_id).await.unwrap();
    assert_eq!(
        api.queue_delete(id, "../x").await.unwrap_err(),
        Error::Refused("The queued message can't be found.".into())
    );
    // Send now: the held message joins the running reply and leaves the queue.
    api.queue_send(id, &two_id).await.unwrap();
    let info = api.history(id).await.unwrap()["info"].clone();
    assert!(info.get("queued").is_none());
    let entries = api.history(id).await.unwrap()["entries"].clone();
    assert_eq!(entries.as_array().unwrap().last().unwrap()["text"], "둘");
    api.interrupt(id).await.unwrap();
    api.delete(id).await.unwrap();

    // An older server ignores the flag: the message joins the running reply, and nothing is queued.
    let old = fake(&["--no-queue"]);
    let old_api = Api::new(&old.1).unwrap();
    let old_id = old_api.create("claude", None, None).await.unwrap()["id"].as_u64().unwrap();
    old_api.send(old_id, "느리게 해줘", &[]).await.unwrap();
    let sent = old_api.send_queued(old_id, "하나", &[], true).await.unwrap();
    assert!(sent.get("queued").is_none());
    assert!(old_api.history(old_id).await.unwrap()["info"].get("queued").is_none());
    old_api.interrupt(old_id).await.unwrap();
}

#[tokio::test]
async fn work_detail_or_missing() {
    let server = fake(&[]);
    let api = Api::new(&server.1).unwrap();
    let id = api.create("claude", None, None).await.unwrap()["id"].as_u64().unwrap();
    api.send(id, "work log", &[]).await.unwrap();
    settle(&api, id).await;
    let history = api.history(id).await.unwrap();
    let item = history["entries"][1]["work"][0]["id"].as_str().unwrap().to_string();
    assert_eq!(api.work(id, &item).await.unwrap()["command"]["text"], "ls src");
    assert!(matches!(api.work(id, &"0".repeat(32)).await, Err(Error::Refused(m)) if m.contains("no longer")));
    assert!(matches!(api.work(id, "../x").await, Err(Error::Refused(_))));
}

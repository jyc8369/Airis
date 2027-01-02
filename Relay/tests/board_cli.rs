//! The `airis-board` binary, run against a real relay listening on a loopback port (in this process, on its own thread), and against a
//! scripted fake server for the 409 retry. No network beyond 127.0.0.1.
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;

use airis_relay::api::{Config, router};
use airis_relay::models::Sources;
use airis_relay::push::{Endpoints, Push};
use airis_relay::sessions::{Manager, Options, Starter};
use serde_json::{Value, json};
use tokio::sync::watch;

fn temp() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "board-cli-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn silent() -> Starter {
    Arc::new(|_, _| Box::pin(std::future::pending()))
}

/// Starts a relay on a free loopback port. Returns its URL.
fn relay() -> String {
    let (tx, rx) = std::sync::mpsc::channel();
    thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread().enable_all().build().unwrap();
        runtime.block_on(async move {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let addr = listener.local_addr().unwrap();
            let dir = temp();
            let manager = Manager::open(Options::new(dir.join("state"), "/tmp"), silent()).unwrap();
            let (_stop, stopped) = watch::channel(false);
            let app = router(Config {
                manager,
                bind: addr,
                apk: dir.join("airis.apk"),
                updates: dir.join("updates"),
                vault: dir.join("vault"),
                stop: stopped,
                delegate: dir.join("delegate.sock"),
                models: Sources::new(&dir),
                push: Push::open(&dir.join("push"), None, None, Endpoints::default()).unwrap(),
            });
            tx.send(addr).unwrap();
            axum::serve(listener, app.into_make_service_with_connect_info::<SocketAddr>()).await.unwrap();
        });
    });
    format!("http://{}", rx.recv().unwrap())
}

struct Output {
    code: i32,
    stdout: String,
    stderr: String,
}

/// Runs the binary with `args`. `url` is passed with `--url` when given; otherwise the environment decides.
fn cli(url: Option<&str>, env_url: Option<&str>, args: &[&str], stdin: &str) -> Output {
    let mut command = Command::new(env!("CARGO_BIN_EXE_airis-board"));
    command.env_remove("AIRIS_RELAY_URL");
    if let Some(env_url) = env_url {
        command.env("AIRIS_RELAY_URL", env_url);
    }
    if let Some(url) = url {
        command.arg("--url").arg(url);
    }
    command.args(args).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = command.spawn().unwrap();
    child.stdin.take().unwrap().write_all(stdin.as_bytes()).unwrap();
    let out = child.wait_with_output().unwrap();
    Output {
        code: out.status.code().unwrap_or(-1),
        stdout: String::from_utf8(out.stdout).unwrap(),
        stderr: String::from_utf8(out.stderr).unwrap(),
    }
}

/// Runs the binary with the URL given by `--url`.
fn run(url: &str, args: &[&str], stdin: &str) -> Output {
    cli(Some(url), None, args, stdin)
}

fn new_board(url: &str, title: &str) -> String {
    let out = run(url, &["new", title], "");
    assert_eq!(out.code, 0, "{}", out.stderr);
    let id = out.stdout.trim().to_string();
    assert_eq!(id.len(), 32, "{id}");
    id
}

fn board(url: &str, id: &str) -> Value {
    let out = run(url, &["get", id], "");
    assert_eq!(out.code, 0, "{}", out.stderr);
    serde_json::from_str(&out.stdout).unwrap()
}

#[test]
fn help_explains_the_format_without_a_relay() {
    let out = cli(None, None, &["--help"], "");
    assert_eq!(out.code, 0);
    assert!(out.stdout.contains("Element format"), "{}", out.stdout);
    assert!(out.stdout.contains(r#""type":"rect""#), "the example is there: {}", out.stdout);
    assert!(out.stdout.contains("AIRIS_RELAY_URL"));
    assert!(out.stdout.contains("points"));
    // `-h` works the same way, and help wins over a missing command.
    assert_eq!(cli(None, None, &["-h"], "").stdout, out.stdout);
}

#[test]
fn usage_errors_exit_2_and_need_no_network() {
    let no_url = cli(None, None, &["list"], "");
    assert_eq!(no_url.code, 2);
    assert!(no_url.stderr.contains("AIRIS_RELAY_URL"), "{}", no_url.stderr);
    assert_eq!(run("ftp://example.invalid", &["list"], "").code, 2);
    assert_eq!(run("http://127.0.0.1:1", &["frobnicate"], "").code, 2);
    assert_eq!(run("http://127.0.0.1:1", &["get"], "").code, 2, "get needs an id");
    assert_eq!(run("http://127.0.0.1:1", &["remove", "abc"], "").code, 2, "remove needs element ids");
    assert_eq!(cli(None, None, &[], "").code, 2, "no command");
    assert_eq!(cli(Some("http://127.0.0.1:1"), None, &["list", "--bogus"], "").code, 2);
}

#[test]
fn unreachable_relay_is_a_failure_with_a_message() {
    // Nothing listens on port 1 of loopback.
    let out = run("http://127.0.0.1:1", &["list"], "");
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("could not reach the relay"), "{}", out.stderr);
}

#[test]
fn new_list_get_and_the_environment_variable() {
    let url = relay();
    let id = new_board(&url, "Sprint   plan");
    let out = cli(None, Some(&url), &["list"], "");
    assert_eq!(out.code, 0, "{}", out.stderr);
    let line = out.stdout.lines().find(|l| l.starts_with(&id)).unwrap_or_else(|| panic!("{}", out.stdout));
    let fields: Vec<&str> = line.split('\t').collect();
    assert_eq!(fields.len(), 4, "{line}");
    assert_eq!((fields[1], fields[3]), ("1", "Sprint   plan"));

    let got = board(&url, &id);
    assert_eq!(got["id"], id);
    assert_eq!(got["title"], "Sprint   plan");
    assert_eq!(got["elements"], json!([]));
}

#[test]
fn add_replaces_by_id_and_refuses_bad_elements_without_writing() {
    let url = relay();
    let id = new_board(&url, "Draw");
    let first = r#"[{"id":"box1","type":"rect","x":40,"y":40,"w":200,"h":100,"text":"Start","color":"blue"},
                    {"id":"arr1","type":"arrow","points":[[240,90],[300,90]],"color":"red"}]"#;
    let out = run(&url, &["add", &id], first);
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.stdout.trim(), "added 2 element(s); board rev 2, 2 elements");

    // Same id: replaced in place, not duplicated. A single object on stdin works too.
    let out = run(&url, &["add", &id], r#"{"id":"box1","type":"note","x":0,"y":0,"w":50,"h":50,"text":"moved"}"#);
    assert_eq!(out.code, 0, "{}", out.stderr);
    let got = board(&url, &id);
    let elements = got["elements"].as_array().unwrap();
    assert_eq!(elements.len(), 2);
    assert_eq!(elements[0]["type"], "note");
    assert_eq!(elements[0]["text"], "moved");
    assert_eq!(elements[1]["id"], "arr1", "order is kept");
    assert_eq!(got["rev"], 3);

    // An invalid element: the relay refuses it, the CLI exits 1, nothing changes.
    let out = run(&url, &["add", &id], r#"[{"id":"bad","type":"line","points":[[0,0]]}]"#);
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("bad_request") || out.stderr.contains("400"), "{}", out.stderr);
    assert!(out.stderr.contains("exactly 2 points"), "{}", out.stderr);
    assert_eq!(board(&url, &id)["rev"], 3);

    // Not JSON, and an empty array, are refused before any request.
    assert_eq!(run(&url, &["add", &id], "nope").code, 1);
    assert_eq!(run(&url, &["add", &id], "[]").code, 1);
}

#[test]
fn remove_takes_out_listed_elements_and_unknown_ids_change_nothing() {
    let url = relay();
    let id = new_board(&url, "Remove");
    let out = run(
        &url,
        &["add", &id],
        r#"[{"id":"a","type":"rect","x":0,"y":0,"w":1,"h":1},{"id":"b","type":"rect","x":0,"y":0,"w":1,"h":1},{"id":"c","type":"path","points":[[0,0],[1,1]]}]"#,
    );
    assert_eq!(out.code, 0, "{}", out.stderr);

    let out = run(&url, &["remove", &id, "a", "missing"], "");
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("missing"), "{}", out.stderr);
    assert_eq!(board(&url, &id)["elements"].as_array().unwrap().len(), 3, "nothing removed");

    let out = run(&url, &["remove", &id, "a", "c"], "");
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.stdout.trim(), "removed 2 element(s); board rev 3, 1 elements");
    let left: Vec<String> =
        board(&url, &id)["elements"].as_array().unwrap().iter().map(|e| e["id"].as_str().unwrap().to_string()).collect();
    assert_eq!(left, vec!["b"]);
}

#[test]
fn a_missing_board_is_reported() {
    let url = relay();
    let id = "0123456789abcdef0123456789abcdef";
    let out = run(&url, &["get", id], "");
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("not_found"), "{}", out.stderr);
    assert_eq!(run(&url, &["add", id], r#"{"id":"a","type":"note","x":0,"y":0,"w":1,"h":1}"#).code, 1);
}

/// Reads one HTTP request (headers and a Content-Length body). Returns the request line and the body.
fn read_request(stream: &mut std::net::TcpStream) -> (String, String) {
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        stream.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    let head = String::from_utf8(head).unwrap();
    let length: usize = head
        .lines()
        .find_map(|l| l.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse().unwrap()))
        .unwrap_or(0);
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body).unwrap();
    (head.lines().next().unwrap().to_string(), String::from_utf8(body).unwrap())
}

/// A server that answers the given steps in order, one request each, and returns what it was sent.
fn scripted(steps: Vec<(u16, Value)>) -> (String, thread::JoinHandle<Vec<(String, String)>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let mut seen = Vec::new();
        for (status, body) in steps {
            let (mut stream, _) = listener.accept().unwrap();
            seen.push(read_request(&mut stream));
            let text = body.to_string();
            let reason = if status == 200 { "OK" } else { "Conflict" };
            let response = format!(
                "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                text.len()
            );
            stream.write_all(response.as_bytes()).unwrap();
        }
        seen
    });
    (url, handle)
}

#[test]
fn add_retries_after_a_409_with_the_new_rev() {
    let id = "0123456789abcdef0123456789abcdef";
    let board =
        |rev: u64, elements: Value| json!({"id": id, "title": "T", "rev": rev, "created": 1, "updated": 1, "elements": elements});
    let element = json!({"id": "n1", "type": "note", "x": 0, "y": 0, "w": 10, "h": 10, "text": "hi"});
    let (url, server) = scripted(vec![
        (200, board(1, json!([]))),
        (409, json!({"error": "conflict", "message": "The board changed."})),
        (200, board(2, json!([{"id": "other", "type": "note", "x": 0, "y": 0, "w": 1, "h": 1}]))),
        (200, board(3, json!([{"id": "other", "type": "note", "x": 0, "y": 0, "w": 1, "h": 1}, element.clone()]))),
    ]);
    let out = run(&url, &["add", id], &element.to_string());
    let seen = server.join().unwrap();
    assert_eq!(out.code, 0, "{}", out.stderr);
    assert_eq!(out.stdout.trim(), "added 1 element(s); board rev 3, 2 elements");

    let methods: Vec<&str> = seen.iter().map(|(line, _)| line.split(' ').next().unwrap()).collect();
    assert_eq!(methods, vec!["GET", "PUT", "GET", "PUT"]);
    assert!(seen[0].0.starts_with(&format!("GET /v1/boards/{id} ")), "{}", seen[0].0);
    let first_put: Value = serde_json::from_str(&seen[1].1).unwrap();
    let second_put: Value = serde_json::from_str(&seen[3].1).unwrap();
    assert_eq!(first_put["rev"], 1);
    assert_eq!(second_put["rev"], 2, "the retry uses the rev it read last");
    assert_eq!(second_put["elements"].as_array().unwrap().len(), 2);
    assert_eq!(second_put["elements"][1], element);
}

#[test]
fn a_board_that_keeps_changing_is_given_up_on() {
    let id = "0123456789abcdef0123456789abcdef";
    let board = |rev: u64| json!({"id": id, "title": "T", "rev": rev, "created": 1, "updated": 1, "elements": []});
    let mut steps = Vec::new();
    for rev in 1..=5 {
        steps.push((200, board(rev)));
        steps.push((409, json!({"error": "conflict", "message": "changed"})));
    }
    let (url, server) = scripted(steps);
    let out = run(&url, &["add", id], r#"{"id":"n","type":"note","x":0,"y":0,"w":1,"h":1}"#);
    let seen = server.join().unwrap();
    assert_eq!(out.code, 1);
    assert!(out.stderr.contains("conflict"), "{}", out.stderr);
    assert_eq!(seen.len(), 10, "five tries, each a read and a write");
}

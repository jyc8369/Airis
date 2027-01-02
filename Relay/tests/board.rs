//! Whiteboard routes over HTTP, through the full router (access checks included). No CLI or network; the store is in a temporary folder.
use std::net::{IpAddr, SocketAddr};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use airis_relay::api::{Config, router};
use airis_relay::models::Sources;
use airis_relay::push::{Endpoints, Push};
use airis_relay::sessions::{Manager, Options, Starter};
use axum::Router;
use axum::body::{Body, BodyDataStream, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{Request, StatusCode};
use futures_util::StreamExt;
use serde_json::{Value, json};
use tokio::sync::watch;
use tokio::time::timeout;
use tower::ServiceExt;

const BIND: &str = "127.0.0.1:19001";
const LOCAL: [u8; 4] = [127, 0, 0, 1];
const WAIT: Duration = Duration::from_secs(10);

fn temp() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!(
        "board-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A starter that never starts. The board routes do not use conversations.
fn silent() -> Starter {
    Arc::new(|_, _| Box::pin(std::future::pending()))
}

struct Rig {
    router: Router,
    dir: PathBuf,
    _stop: watch::Sender<bool>,
}

fn rig() -> Rig {
    let dir = temp();
    let manager = Manager::open(Options::new(dir.join("state"), "/tmp"), silent()).unwrap();
    let (stop, stopped) = watch::channel(false);
    let router = router(Config {
        manager,
        bind: BIND.parse().unwrap(),
        apk: dir.join("airis.apk"),
        updates: dir.join("updates"),
        vault: dir.join("vault"),
        stop: stopped,
        delegate: dir.join("delegate.sock"),
        models: Sources::new(&dir),
        push: Push::open(&dir.join("push"), None, None, Endpoints::default()).unwrap(),
    });
    Rig { router, dir: dir.join("state").join("boards"), _stop: stop }
}

/// A request as a client sends it: the bound Host, a JSON body when there is one, and the given peer address.
fn request(method: &str, path: &str, ip: [u8; 4], extra: &[(&str, &str)], body: &str) -> Request<Body> {
    let mut builder = Request::builder().method(method).uri(path).header("host", BIND);
    if !body.is_empty() {
        builder = builder.header("content-type", "application/json").header("content-length", body.len().to_string());
    }
    for (name, value) in extra {
        builder = builder.header(*name, *value);
    }
    let mut request = builder.body(Body::from(body.to_string())).unwrap();
    request.extensions_mut().insert(ConnectInfo(SocketAddr::new(IpAddr::from(ip), 1000)));
    request
}

impl Rig {
    async fn raw(&self, method: &str, path: &str, body: &str) -> (StatusCode, Value) {
        let response = self.router.clone().oneshot(request(method, path, LOCAL, &[], body)).await.unwrap();
        let status = response.status();
        let bytes = to_bytes(response.into_body(), 8 << 20).await.unwrap();
        (status, serde_json::from_slice(&bytes).unwrap_or(Value::Null))
    }

    async fn call(&self, method: &str, path: &str, body: Value) -> (StatusCode, Value) {
        self.raw(method, path, &body.to_string()).await
    }

    async fn create(&self, title: &str) -> Value {
        let (status, board) = self.call("POST", "/v1/boards", json!({"title": title})).await;
        assert_eq!(status, StatusCode::CREATED, "{board}");
        board
    }

    fn files(&self) -> Vec<String> {
        let mut names: Vec<String> =
            std::fs::read_dir(&self.dir).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
        names.sort();
        names
    }
}

fn rect(id: &str) -> Value {
    // Floats, because coordinates are stored as numbers with a fraction, and `json!` compares `10` and `10.0` as different.
    json!({"id": id, "type": "rect", "x": 0.0, "y": 0.0, "w": 10.0, "h": 10.0})
}

/// Error code and status of a refused request. The code must match `error`.
fn assert_error(status: StatusCode, body: &Value, expected: StatusCode, code: &str) {
    assert_eq!(status, expected, "{body}");
    assert_eq!(body["error"], code, "{body}");
    assert!(body["message"].is_string(), "{body}");
}

async fn chunk(stream: &mut BodyDataStream) -> String {
    let chunk = timeout(WAIT, stream.next()).await.expect("no event").expect("ended").unwrap();
    String::from_utf8(chunk.to_vec()).unwrap()
}

async fn event(stream: &mut BodyDataStream) -> Value {
    let text = chunk(stream).await;
    serde_json::from_str(text.strip_prefix("data: ").expect(&text).trim()).unwrap()
}

#[tokio::test]
async fn create_read_update_delete_round_trip() {
    let rig = rig();
    let board = rig.create("  Plan  ").await;
    let id = board["id"].as_str().unwrap().to_string();
    assert_eq!(id.len(), 32);
    assert!(id.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)));
    assert_eq!(board["title"], "Plan", "title is trimmed");
    assert_eq!(board["rev"], 1);
    assert_eq!(board["elements"], json!([]));
    assert_eq!(board["created"], board["updated"]);

    // No body: the default title.
    let (status, untitled) = rig.raw("POST", "/v1/boards", "").await;
    assert_eq!(status, StatusCode::CREATED);
    assert_eq!(untitled["title"], "Untitled board");

    let (status, list) = rig.call("GET", "/v1/boards", json!(null)).await;
    assert_eq!(status, StatusCode::OK);
    let list = list.as_array().unwrap();
    assert_eq!(list.len(), 2);
    assert!(list.iter().all(|b| b.as_object().unwrap().keys().all(|k| ["id", "title", "rev", "updated"].contains(&k.as_str()))));
    let updated: Vec<u64> = list.iter().map(|b| b["updated"].as_u64().unwrap()).collect();
    assert!(updated.windows(2).all(|w| w[0] >= w[1]), "newest first");

    let (status, got) = rig.call("GET", &format!("/v1/boards/{id}"), json!(null)).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(got, board);

    let (status, put) =
        rig.call("PUT", &format!("/v1/boards/{id}"), json!({"rev": 1, "title": "Renamed", "elements": [rect("r1")]})).await;
    assert_eq!(status, StatusCode::OK, "{put}");
    assert_eq!(put["rev"], 2);
    assert_eq!(put["title"], "Renamed");
    assert_eq!(put["elements"], json!([rect("r1")]));
    assert_eq!(put["created"], board["created"]);

    // Title absent: kept. Elements absent: kept.
    let (status, put) = rig.call("PUT", &format!("/v1/boards/{id}"), json!({"rev": 2, "elements": []})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!((put["rev"].as_u64(), put["title"].as_str()), (Some(3), Some("Renamed")));
    assert_eq!(put["elements"], json!([]));
    let (status, put) = rig.call("PUT", &format!("/v1/boards/{id}"), json!({"rev": 3, "title": "Again"})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!((put["rev"].as_u64(), put["title"].as_str()), (Some(4), Some("Again")));

    let (status, deleted) = rig.call("DELETE", &format!("/v1/boards/{id}"), json!(null)).await;
    assert_eq!((status, deleted), (StatusCode::OK, json!({"ok": true})));
    let (status, body) = rig.call("GET", &format!("/v1/boards/{id}"), json!(null)).await;
    assert_error(status, &body, StatusCode::NOT_FOUND, "not_found");
    let (status, body) = rig.call("DELETE", &format!("/v1/boards/{id}"), json!(null)).await;
    assert_error(status, &body, StatusCode::NOT_FOUND, "not_found");

    // The deleted file is in the trash, not in the list.
    let (_, list) = rig.call("GET", "/v1/boards", json!(null)).await;
    assert_eq!(list.as_array().unwrap().len(), 1);
    let trashed: Vec<String> =
        std::fs::read_dir(rig.dir.join(".trash")).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
    assert_eq!(trashed.len(), 1);
    assert!(trashed[0].starts_with(&format!("{id}-")) && trashed[0].ends_with(".json"), "{trashed:?}");
}

#[tokio::test]
async fn unknown_or_malformed_ids_are_not_found() {
    let rig = rig();
    for id in ["0123", "ABCDEF0123456789ABCDEF0123456789", "../../etc/passwd", "0123456789abcdef0123456789abcdeg"] {
        let (status, body) = rig.call("GET", &format!("/v1/boards/{id}"), json!(null)).await;
        assert_error(status, &body, StatusCode::NOT_FOUND, "not_found");
        let (status, body) = rig.call("PUT", &format!("/v1/boards/{id}"), json!({"rev": 1, "title": "x"})).await;
        assert_error(status, &body, StatusCode::NOT_FOUND, "not_found");
        let (status, body) = rig.call("DELETE", &format!("/v1/boards/{id}"), json!(null)).await;
        assert_error(status, &body, StatusCode::NOT_FOUND, "not_found");
    }
}

#[tokio::test]
async fn files_are_private_and_nothing_temporary_is_left() {
    let rig = rig();
    let board = rig.create("Private").await;
    let id = board["id"].as_str().unwrap();
    let file = rig.dir.join(format!("{id}.json"));
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    assert_eq!(std::fs::metadata(&rig.dir).unwrap().permissions().mode() & 0o777, 0o700);
    let (status, _) = rig.call("PUT", &format!("/v1/boards/{id}"), json!({"rev": 1, "elements": [rect("a")]})).await;
    assert_eq!(status, StatusCode::OK);
    // Only the board file remains: no temporary files from the atomic write.
    assert_eq!(rig.files(), vec![format!("{id}.json")]);
    let written: Value = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    assert_eq!(written["rev"], 2);
    assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600, "mode after rewrite");
}

#[tokio::test]
async fn title_limits() {
    let rig = rig();
    let (status, board) = rig.call("POST", "/v1/boards", json!({"title": "t".repeat(200)})).await;
    assert_eq!(status, StatusCode::CREATED, "{board}");
    for title in ["t".repeat(201), "   ".to_string(), "bad\u{7}title".to_string(), String::new()] {
        let (status, body) = rig.call("POST", "/v1/boards", json!({"title": title})).await;
        assert_error(status, &body, StatusCode::BAD_REQUEST, "invalid");
    }
    let (status, body) = rig.call("POST", "/v1/boards", json!({"title": 5})).await;
    assert_error(status, &body, StatusCode::BAD_REQUEST, "invalid");
    // The same rules on rename.
    let id = board["id"].as_str().unwrap();
    let (status, body) = rig.call("PUT", &format!("/v1/boards/{id}"), json!({"rev": 1, "title": "x".repeat(201)})).await;
    assert_error(status, &body, StatusCode::BAD_REQUEST, "invalid");
}

#[tokio::test]
async fn element_count_and_id_limits() {
    let rig = rig();
    let board = rig.create("Limits").await;
    let id = board["id"].as_str().unwrap();
    let path = format!("/v1/boards/{id}");

    let full: Vec<Value> = (0..2000).map(|i| rect(&format!("e{i}"))).collect();
    let (status, body) = rig.call("PUT", &path, json!({"rev": 1, "elements": full})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let (status, body) = rig.call("PUT", &path, json!({"rev": 2, "elements": []})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    let too_many: Vec<Value> = (0..2001).map(|i| rect(&format!("e{i}"))).collect();
    let (status, body) = rig.call("PUT", &path, json!({"rev": 3, "elements": too_many})).await;
    assert_error(status, &body, StatusCode::PAYLOAD_TOO_LARGE, "too_large");

    let max_id = "a".repeat(64);
    let (status, body) = rig.call("PUT", &path, json!({"rev": 3, "elements": [rect(&max_id)]})).await;
    assert_eq!(status, StatusCode::OK, "{body}");
    for id in ["a".repeat(65), String::new(), "has space".to_string(), "dot.id".to_string(), "é".to_string()] {
        let (status, body) = rig.call("PUT", &path, json!({"rev": 4, "elements": [rect(&id)]})).await;
        assert_error(status, &body, StatusCode::BAD_REQUEST, "invalid");
    }
    let (status, body) = rig.call("PUT", &path, json!({"rev": 4, "elements": [rect("same"), rect("same")]})).await;
    assert_error(status, &body, StatusCode::BAD_REQUEST, "invalid");
}

#[tokio::test]
async fn element_field_rules_by_type() {
    let rig = rig();
    let board = rig.create("Fields").await;
    let id = board["id"].as_str().unwrap();
    let path = format!("/v1/boards/{id}");
    let mut rev = 1;

    let valid = [
        json!({"id": "c", "type": "rect", "x": 1e6, "y": -1e6, "w": 0, "h": 5.5, "color": "purple"}),
        json!({"id": "t", "type": "text", "x": 0, "y": 0, "w": 100, "h": 20, "text": "x".repeat(4000)}),
        json!({"id": "n", "type": "note", "x": 0, "y": 0, "w": 100, "h": 20}),
        json!({"id": "e", "type": "ellipse", "x": 0, "y": 0, "w": 9, "h": 9, "text": "label"}),
        json!({"id": "l", "type": "line", "points": [[0, 0], [10, 10]]}),
        json!({"id": "a", "type": "arrow", "points": [[0, 0], [1e6, -1e6]], "color": "red"}),
        json!({"id": "p", "type": "path", "points": [[0, 0], [1, 1]]}),
    ];
    for element in valid {
        rev = put_elements(&rig, &path, rev, json!([element.clone()]), StatusCode::OK).await;
    }
    let path_2000: Vec<Value> = (0..2000).map(|i| json!([i % 100, i % 50])).collect();
    put_elements(&rig, &path, rev, json!([{"id": "p", "type": "path", "points": path_2000}]), StatusCode::OK).await;
    let rev = current_rev(&rig, &path).await;

    let refused = [
        json!({"id": "x", "type": "rect", "x": 1e6 + 1.0, "y": 0, "w": 1, "h": 1}),
        json!({"id": "x", "type": "rect", "x": 0, "y": 0, "w": 1}),
        json!({"id": "x", "type": "rect", "x": "0", "y": 0, "w": 1, "h": 1}),
        json!({"id": "x", "type": "rect", "x": 0, "y": 0, "w": 1, "h": 1, "points": [[0, 0], [1, 1]]}),
        json!({"id": "x", "type": "rect", "x": 0, "y": 0, "w": 1, "h": 1, "text": "y".repeat(4001)}),
        json!({"id": "x", "type": "line", "points": [[0, 0]]}),
        json!({"id": "x", "type": "line", "points": [[0, 0], [1, 1], [2, 2]]}),
        json!({"id": "x", "type": "line", "x": 0, "points": [[0, 0], [1, 1]]}),
        json!({"id": "x", "type": "line", "points": [[0, 0], [1, 1]], "text": "no"}),
        json!({"id": "x", "type": "line"}),
        json!({"id": "x", "type": "path", "points": [[0, 0]]}),
        json!({"id": "x", "type": "path", "points": [[0, 0], [1e6 + 1.0, 0]]}),
        json!({"id": "x", "type": "path", "points": [[0, 0, 0], [1, 1]]}),
        json!({"id": "x", "type": "circle", "x": 0, "y": 0, "w": 1, "h": 1}),
        json!({"id": "x", "type": "rect", "x": 0, "y": 0, "w": 1, "h": 1, "color": "pink"}),
        json!({"id": "x", "type": "rect", "x": 0, "y": 0, "w": 1, "h": 1, "fill": "red"}),
    ];
    for element in refused {
        put_elements(&rig, &path, rev, json!([element.clone()]), StatusCode::BAD_REQUEST).await;
    }
}

/// Sends a PUT with the given elements and returns the rev the server now reports.
async fn put_elements(rig: &Rig, path: &str, rev: u64, elements: Value, expected: StatusCode) -> u64 {
    let (status, body) = rig.call("PUT", path, json!({"rev": rev, "elements": elements})).await;
    assert_eq!(status, expected, "{body}");
    if expected == StatusCode::OK { body["rev"].as_u64().unwrap() } else { rev }
}

async fn current_rev(rig: &Rig, path: &str) -> u64 {
    let (_, body) = rig.call("GET", path, json!(null)).await;
    body["rev"].as_u64().unwrap()
}

#[tokio::test]
async fn size_and_count_limits() {
    let rig = rig();
    let board = rig.create("Big").await;
    let path = format!("/v1/boards/{}", board["id"].as_str().unwrap());

    // 200 notes with 4000 characters each come to about 816 KB: inside the 1 MiB file limit, and the body is bigger than the
    // general 256 KiB JSON limit, which the board routes do not apply.
    let notes = |n: usize| -> Vec<Value> {
        (0..n)
            .map(|i| json!({"id": format!("n{i}"), "type": "note", "x": 0, "y": 0, "w": 1, "h": 1, "text": "a".repeat(4000)}))
            .collect()
    };
    let (status, body) = rig.call("PUT", &path, json!({"rev": 1, "elements": notes(200)})).await;
    assert_eq!(status, StatusCode::OK, "{}", body.to_string().chars().take(200).collect::<String>());
    // 300 such notes are about 1.2 MB as a file.
    let (status, body) = rig.call("PUT", &path, json!({"rev": 2, "elements": notes(300)})).await;
    assert_error(status, &body, StatusCode::PAYLOAD_TOO_LARGE, "too_large");
    let (_, body) = rig.call("GET", &path, json!(null)).await;
    assert_eq!(body["rev"], 2, "a refused write changes nothing");

    // A body over 2 MiB is refused as too large.
    let huge = format!(
        r#"{{"rev":2,"elements":[{{"id":"h","type":"note","x":0,"y":0,"w":1,"h":1,"text":"{}"}}]}}"#,
        "x".repeat(2_200_000)
    );
    let (status, body) = rig.raw("PUT", &path, &huge).await;
    assert_error(status, &body, StatusCode::PAYLOAD_TOO_LARGE, "too_large");
}

#[tokio::test]
async fn at_most_200_boards() {
    let rig = rig();
    for i in 0..200 {
        rig.create(&format!("b{i}")).await;
    }
    let (status, body) = rig.call("POST", "/v1/boards", json!({"title": "one too many"})).await;
    assert_error(status, &body, StatusCode::TOO_MANY_REQUESTS, "full");
    // Deleting one makes room again (the trash does not count).
    let (_, list) = rig.call("GET", "/v1/boards", json!(null)).await;
    let id = list[0]["id"].as_str().unwrap().to_string();
    assert_eq!(rig.call("DELETE", &format!("/v1/boards/{id}"), json!(null)).await.0, StatusCode::OK);
    assert_eq!(rig.call("POST", "/v1/boards", json!({"title": "fits"})).await.0, StatusCode::CREATED);
}

#[tokio::test]
async fn stale_rev_conflicts_and_changes_nothing() {
    let rig = rig();
    let board = rig.create("Race").await;
    let id = board["id"].as_str().unwrap();
    let path = format!("/v1/boards/{id}");

    // Two writers both read rev 1. The first one wins.
    let (status, first) = rig.call("PUT", &path, json!({"rev": 1, "elements": [rect("mine")]})).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(first["rev"], 2);
    let (status, body) = rig.call("PUT", &path, json!({"rev": 1, "elements": [rect("theirs")]})).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(body["error"], "conflict", "{body}");
    let (_, now) = rig.call("GET", &path, json!(null)).await;
    assert_eq!(now["rev"], 2);
    assert_eq!(now["elements"], json!([rect("mine")]));

    // A rev from the future is also stale, and so is 0.
    for rev in [0, 3] {
        let (status, body) = rig.call("PUT", &path, json!({"rev": rev, "title": "x"})).await;
        assert_error(status, &body, StatusCode::CONFLICT, "conflict");
    }
}

#[tokio::test]
async fn put_body_rules() {
    let rig = rig();
    let board = rig.create("Body").await;
    let id = board["id"].as_str().unwrap();
    let path = format!("/v1/boards/{id}");
    let refused = [
        json!({"title": "no rev"}),
        json!({"rev": "1", "title": "string rev"}),
        json!({"rev": -1, "title": "negative"}),
        json!({"rev": 1}),
        json!({"rev": 1, "title": null, "elements": null}),
        json!({"rev": 1, "elements": "nope"}),
        json!({"rev": 1, "elements": [{"id": "a"}]}),
        json!({"rev": 1, "title": 7}),
    ];
    for body in refused {
        let (status, got) = rig.call("PUT", &path, body.clone()).await;
        assert_error(status, &got, StatusCode::BAD_REQUEST, "invalid");
    }
    let (status, got) = rig.raw("PUT", &path, "[1,2]").await;
    assert_error(status, &got, StatusCode::BAD_REQUEST, "invalid");
    let (status, got) = rig.raw("PUT", &path, "{not json").await;
    assert_error(status, &got, StatusCode::BAD_REQUEST, "invalid");
    // A body that is not JSON at all gets the relay's 415.
    let response = rig
        .router
        .clone()
        .oneshot(request("PUT", &path, LOCAL, &[("content-type", "text/plain")], r#"{"rev":1,"title":"x"}"#))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::UNSUPPORTED_MEDIA_TYPE);
    // Nothing above changed the board.
    assert_eq!(current_rev(&rig, &path).await, 1);
}

#[tokio::test]
async fn events_announce_every_change() {
    let rig = rig();
    let response = rig.router.clone().oneshot(request("GET", "/v1/events?ping=20", LOCAL, &[], "")).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let mut stream = response.into_body().into_data_stream();
    assert_eq!(chunk(&mut stream).await, ": connected\n\n");

    let board = rig.create("Events").await;
    let id = board["id"].as_str().unwrap().to_string();
    let created = event(&mut stream).await;
    assert_eq!(created, json!({"type": "board", "id": 0, "board": id, "rev": 1}));

    // A refused write is not announced; the next accepted one is, with the new rev.
    let path = format!("/v1/boards/{id}");
    assert_eq!(rig.call("PUT", &path, json!({"rev": 7, "title": "stale"})).await.0, StatusCode::CONFLICT);
    assert_eq!(rig.call("PUT", &path, json!({"rev": 1, "title": "Renamed"})).await.0, StatusCode::OK);
    assert_eq!(event(&mut stream).await, json!({"type": "board", "id": 0, "board": id, "rev": 2}));

    assert_eq!(rig.call("DELETE", &path, json!(null)).await.0, StatusCode::OK);
    assert_eq!(event(&mut stream).await, json!({"type": "board", "id": 0, "board": id, "rev": 2, "deleted": true}));
}

#[tokio::test]
async fn access_rules_apply_to_board_routes() {
    let rig = rig();
    // A peer that is not loopback or Tailscale.
    let response = rig.router.clone().oneshot(request("GET", "/v1/boards", [10, 0, 0, 2], &[], "")).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response = rig
        .router
        .clone()
        .oneshot(request("POST", "/v1/boards", LOCAL, &[("origin", "https://evil.example")], r#"{"title":"x"}"#))
        .await
        .unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    let response =
        rig.router.clone().oneshot(request("GET", "/v1/boards", LOCAL, &[("sec-fetch-site", "cross-site")], "")).await.unwrap();
    assert_eq!(response.status(), StatusCode::FORBIDDEN);
    // Nothing was created by the refused request.
    assert!(!rig.dir.exists() || rig.files().is_empty());
    // A Tailscale peer is allowed.
    let response = rig.router.clone().oneshot(request("GET", "/v1/boards", [100, 64, 0, 9], &[], "")).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
}

#[tokio::test]
async fn dashboard_script_updates_and_layout() {
    let rig = rig();
    let root = "/v1/dashboards/download";
    let block = "/v1/dashboards/download/blocks/percent";
    let value = format!("{block}/value");
    assert_eq!(rig.call("PUT", root, json!({"title":"Download"})).await.0, StatusCode::NO_CONTENT);
    let mut layout = json!({"title":"Percent","kind":"progress","x":0,"y":0,"w":6,"h":2,"stale_after_ms":1000});
    assert_eq!(rig.call("PUT", block, layout.clone()).await.0, StatusCode::NO_CONTENT);
    let (_, initial) = rig.raw("GET", root, "").await;
    assert_eq!(initial["blocks"]["percent"]["stale"], true);
    assert_eq!(rig.call("POST", &value, json!({"value":101})).await.0, StatusCode::BAD_REQUEST);
    assert_eq!(rig.call("POST", &value, json!({"value":42})).await.0, StatusCode::NO_CONTENT);
    layout["x"] = json!(6);
    assert_eq!(rig.call("PUT", block, layout).await.0, StatusCode::NO_CONTENT);
    assert_eq!(rig.call("POST", &value, json!({"error":"network"})).await.0, StatusCode::NO_CONTENT);
    let (_, saved) = rig.raw("GET", root, "").await;
    assert_eq!(saved["blocks"]["percent"]["value"], 42);
    assert_eq!(saved["blocks"]["percent"]["x"], 6);
    assert_eq!(saved["blocks"]["percent"]["error"], "network");
    assert!(saved["blocks"]["percent"]["updated_at"].is_number());
    assert_eq!(rig.call("POST", &value, json!({"value":100})).await.0, StatusCode::NO_CONTENT);
    let (_, recovered) = rig.raw("GET", root, "").await;
    assert!(recovered["blocks"]["percent"]["error"].is_null());
    assert!(recovered["rev"].as_u64() > saved["rev"].as_u64());
    let (_, list) = rig.raw("GET", "/v1/dashboards", "").await;
    assert_eq!(list[0]["rev"], recovered["rev"]);

    let persisted = rig.dir.parent().unwrap().join("dashboards");
    let fresh = airis_relay::dashboard::Dashboards::new(persisted);
    let app = airis_relay::dashboard::router().with_state(fresh);
    let response = app.oneshot(Request::builder().uri(root).body(Body::empty()).unwrap()).await.unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let stored: Value = serde_json::from_slice(&to_bytes(response.into_body(), 1024 * 1024).await.unwrap()).unwrap();
    assert_eq!(stored["blocks"]["percent"]["value"], 100);
    assert_eq!(stored["rev"], recovered["rev"]);
    assert_eq!(rig.raw("DELETE", root, "").await.0, StatusCode::NO_CONTENT);
    assert_eq!(rig.raw("GET", root, "").await.0, StatusCode::NOT_FOUND);
}

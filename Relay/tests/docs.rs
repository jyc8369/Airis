//! Tests the vault document endpoints (`/v1/docs`, `/v1/docs/file`). Uses only a temporary vault folder and never touches the real vault.
use std::net::{IpAddr, SocketAddr};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use airis_relay::adapter::{Command, Done, Event, Handle};
use airis_relay::api::{Config, router};
use airis_relay::models::Sources;
use airis_relay::push::{Endpoints, Push};
use airis_relay::sessions::{Manager, Options, Starter};
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request, StatusCode};
use ring::digest::{Context, SHA256};
use serde_json::Value;
use tokio::sync::{mpsc, watch};
use tower::ServiceExt;

const BIND: &str = "127.0.0.1:18788";
const LOOPBACK: [u8; 4] = [127, 0, 0, 1];

fn temp() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("docs-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// Conversations are not tested here, so this adapter does nothing.
fn idle() -> Starter {
    Arc::new(|_, _| {
        Box::pin(async {
            let (commands, mut command_rx) = mpsc::unbounded_channel();
            let (_tx, events) = mpsc::unbounded_channel();
            tokio::spawn(async move {
                while let Some(command) = command_rx.recv().await {
                    if let Command::Send(_) = command {
                        let _ = Event::Done(Box::new(Done::default()));
                    }
                }
            });
            Ok(Handle { commands, events })
        })
    })
}

/// Sets the vault folder path and creates the server. The vault folder may be left uncreated.
fn rig(dir: &Path, vault: PathBuf) -> Router {
    let manager = Manager::open(Options::new(dir.join("state"), "/tmp"), idle()).unwrap();
    let (_stop, stopped) = watch::channel(false);
    let mut models = Sources::new(dir);
    models.claude_bin = dir.join("claude");
    models.codex_bin = dir.join("codex");
    models.usage_timeout = Duration::from_secs(2);
    models.codex_cache = dir.join("models_cache.json");
    models.timeout = Duration::from_secs(2);
    router(Config {
        manager,
        bind: BIND.parse().unwrap(),
        apk: dir.join("airis.apk"),
        updates: dir.join("updates"),
        vault,
        delegate: dir.join("delegate.sock"),
        stop: stopped,
        models,
        push: Push::open(&dir.join("push"), None, None, Endpoints::default()).unwrap(),
    })
}

/// One request. By default, a GET from loopback that passes the Host check.
async fn send(router: &Router, path: &str, ip: IpAddr, headers: &[(&str, &str)]) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut request = Request::builder().method("GET").uri(path).header("host", BIND);
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let mut request = request.body(Body::empty()).unwrap();
    request.extensions_mut().insert(ConnectInfo(SocketAddr::new(ip, 1000)));
    let response = router.clone().oneshot(request).await.unwrap();
    let (status, headers) = (response.status(), response.headers().clone());
    let bytes = to_bytes(response.into_body(), 64 << 20).await.unwrap().to_vec();
    (status, headers, bytes)
}

async fn get(router: &Router, path: &str) -> (StatusCode, HeaderMap, Vec<u8>) {
    send(router, path, LOOPBACK.into(), &[]).await
}

/// Percent-encodes path segments. Also turns `/` into `%2F` (for clients that encode the whole query value).
fn encode(path: &str) -> String {
    path.bytes()
        .map(|b| match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

fn file_url(path: &str) -> String {
    format!("/v1/docs/file?path={}", encode(path))
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut context = Context::new(&SHA256);
    context.update(bytes);
    context.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn json(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

fn error_code(bytes: &[u8]) -> Option<String> {
    json(bytes)["error"].as_str().map(str::to_string)
}

/// A secret file outside the vault. It must not be reachable through a link or `..`.
fn outside(dir: &Path) -> PathBuf {
    let outside = dir.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("secret.md"), "SECRET").unwrap();
    std::fs::write(dir.join("top-secret.md"), "SECRET").unwrap();
    outside
}

/// Test vault. Creates both the files that should be listed and the ones that should be left out.
fn vault(dir: &Path) -> PathBuf {
    let vault = dir.join("vault");
    let write = |rel: &str, bytes: &[u8]| {
        let path = vault.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    };
    write("00 Home/Airis.md", "# Airis\n[[한글 노트]]".as_bytes());
    write("00 Home/한글 노트.md", "본문 한글".as_bytes());
    write("그림/사진.png", &[0x89, b'P', b'N', b'G', 1, 2, 3]);
    write("airis-graph.json", br##"{"default":"#123456"}"##);
    write("a.txt", b"not listed");
    write("sub/airis-graph.json", b"{}");
    write("sub/+plus.md", b"plus");
    write(".obsidian/app.json", b"{}");
    write(".hidden.md", b"hidden");
    write("notes/.draft.md", b"hidden");
    let outside = outside(dir);
    symlink(outside.join("secret.md"), vault.join("link.md")).unwrap();
    symlink(&outside, vault.join("linkdir")).unwrap();
    vault
}

#[tokio::test]
async fn list_contains_only_the_listed_files() {
    let dir = temp();
    let vault = vault(&dir);
    let router = rig(&dir, vault.clone());
    let (status, headers, body) = get(&router, "/v1/docs").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["cache-control"], "no-store");
    let value = json(&body);
    let files = value["files"].as_array().unwrap();
    let paths: Vec<&str> = files.iter().map(|f| f["path"].as_str().unwrap()).collect();
    assert_eq!(
        paths,
        ["00 Home/Airis.md", "00 Home/한글 노트.md", "airis-graph.json", "sub/+plus.md", "그림/사진.png"]
    );
    let mut revision = Context::new(&SHA256);
    for file in files {
        let rel = file["path"].as_str().unwrap();
        let bytes = std::fs::read(vault.join(rel)).unwrap();
        assert_eq!(file["hash"], sha256_hex(&bytes), "{rel}");
        assert_eq!(file["size"], bytes.len(), "{rel}");
        assert!(file["modified"].as_u64().unwrap() > 0, "{rel}");
        revision.update(format!("{rel}\n{}\n", sha256_hex(&bytes)).as_bytes());
    }
    let expected: String = revision.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect();
    assert_eq!(value["revision"], expected);

    // When a file changes, its revision changes too.
    std::fs::write(vault.join("airis-graph.json"), b"{}").unwrap();
    let (_, _, again) = get(&router, "/v1/docs").await;
    assert_ne!(json(&again)["revision"], value["revision"]);
}

#[tokio::test]
async fn korean_and_encoded_paths_are_served() {
    let dir = temp();
    let router = rig(&dir, vault(&dir));
    let (status, headers, body) = get(&router, &file_url("00 Home/한글 노트.md")).await;
    assert_eq!((status, body.as_slice()), (StatusCode::OK, "본문 한글".as_bytes()));
    assert_eq!(headers["content-type"], "text/markdown; charset=utf-8");
    // Sending the slash as %2F refers to the same file.
    let (status, _, body) = get(&router, "/v1/docs/file?path=00%20Home%2FAiris.md").await;
    assert_eq!((status, body.as_slice()), (StatusCode::OK, "# Airis\n[[한글 노트]]".as_bytes()));
    // A '+' in the query is a literal character, not a space.
    let (status, _, body) = get(&router, "/v1/docs/file?path=sub/+plus.md").await;
    assert_eq!((status, body.as_slice()), (StatusCode::OK, &b"plus"[..]));
    let (status, headers, body) = get(&router, &file_url("그림/사진.png")).await;
    assert_eq!((status, headers["content-type"].to_str().unwrap(), body.len()), (StatusCode::OK, "image/png", 7));
    let (status, headers, _) = get(&router, &file_url("airis-graph.json")).await;
    assert_eq!((status, headers["content-type"].to_str().unwrap()), (StatusCode::OK, "application/json"));
}

#[tokio::test]
async fn unsafe_and_hidden_paths_are_not_found() {
    let dir = temp();
    let router = rig(&dir, vault(&dir));
    // A path sent as literal characters (goes through encode).
    let literal = [
        "../top-secret.md",
        "00 Home/../../top-secret.md",
        "/etc/passwd",
        "/root/Airis/Airis-Vault/00 Home/Airis.md",
        ".obsidian/app.json",
        ".hidden.md",
        "notes/.draft.md",
        "link.md",
        "linkdir/secret.md",
        "a.txt",
        "sub/airis-graph.json",
        "00 Home/missing.md",
        "",
        "00 Home/",
        "00 Home//Airis.md",
    ];
    // An already percent-encoded path. Must be rejected even after `%2E` decodes to `.`.
    let encoded = [
        "%2E%2E/top-secret.md",
        "00%20Home/%2E%2E/%2E%2E/top-secret.md",
        "%2Fetc%2Fpasswd",
        "%2Eobsidian%2Fapp.json",
        "linkdir%2Fsecret.md",
    ];
    let urls: Vec<String> = literal
        .iter()
        .map(|p| file_url(p))
        .chain(encoded.iter().map(|p| format!("/v1/docs/file?path={p}")))
        .collect();
    for url in &urls {
        let (status, _, body) = get(&router, url).await;
        assert_eq!((status, error_code(&body).as_deref()), (StatusCode::NOT_FOUND, Some("not_found")), "{url}");
        assert!(!body.windows(6).any(|w| w == b"SECRET"), "{url}");
    }
    // A missing or empty path value is also 404.
    assert_eq!(get(&router, "/v1/docs/file").await.0, StatusCode::NOT_FOUND);
    assert_eq!(get(&router, "/v1/docs/file?path=").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn missing_vault_lists_nothing() {
    let dir = temp();
    let router = rig(&dir, dir.join("no-such-vault"));
    let (status, _, body) = get(&router, "/v1/docs").await;
    assert_eq!(status, StatusCode::OK);
    let value = json(&body);
    assert_eq!(value["files"], serde_json::json!([]));
    assert_eq!(value["revision"], sha256_hex(&[]));
    assert_eq!(get(&router, &file_url("a.md")).await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn same_access_rules_apply_to_docs() {
    let dir = temp();
    let router = rig(&dir, vault(&dir));
    for path in ["/v1/docs", &file_url("00 Home/Airis.md")] {
        // A request from another address.
        assert_eq!(send(&router, path, [8, 8, 8, 8].into(), &[]).await.0, StatusCode::FORBIDDEN, "{path}");
        // A request sent by a browser.
        let origin = [("origin", "https://evil.example")];
        assert_eq!(send(&router, path, LOOPBACK.into(), &origin).await.0, StatusCode::FORBIDDEN, "{path}");
        let cross = [("sec-fetch-site", "cross-site")];
        assert_eq!(send(&router, path, LOOPBACK.into(), &cross).await.0, StatusCode::FORBIDDEN, "{path}");
        // Host differs from the bound address (DNS rebinding).
        let host = [("host", "evil.example:18788")];
        let request = Request::builder().method("GET").uri(path).header("host", "evil.example:18788");
        let mut request = request.body(Body::empty()).unwrap();
        request.extensions_mut().insert(ConnectInfo(SocketAddr::new(LOOPBACK.into(), 1000)));
        let response = router.clone().oneshot(request).await.unwrap();
        assert_eq!(response.status(), StatusCode::FORBIDDEN, "{path} {host:?}");
        // Requests from a Tailscale address are accepted. The old Authorization header is ignored.
        let tailscale: IpAddr = [100, 64, 0, 9].into();
        let auth = [("authorization", "Bearer old")];
        assert_eq!(send(&router, path, tailscale, &auth).await.0, StatusCode::OK, "{path}");
    }
}

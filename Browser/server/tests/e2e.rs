//! End-to-end tests: the real `airis-browser` server on a loopback port, the real
//! `airis-browser-host` binary as a child process, and a fake extension that speaks
//! Native Messaging on the host's stdin/stdout. The update-rejection tests use a fake
//! server instead, because the real server always builds a valid package.

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use base64::Engine;
use futures_util::{SinkExt, StreamExt};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

type Responder = Arc<dyn Fn(&str, &Value) -> Result<Value, (String, String)> + Send + Sync>;

/// A workspace binary in the profile directory (`target/debug`). The cargo tmp dir is `target/tmp`.
fn sibling_bin(name: &str) -> PathBuf {
    let target = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .parent()
        .expect("target dir")
        .to_path_buf();
    let profile = std::env::current_exe()
        .expect("test exe path")
        .ancestors()
        .find(|p| p.parent() == Some(target.as_path()))
        .expect("profile dir")
        .to_path_buf();
    let path = profile.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    assert!(path.exists(), "{} is missing; run `cargo test` from the workspace root", path.display());
    path
}

/// A fresh per-test directory under the cargo tmp dir.
fn test_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create test dir");
    dir
}

fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").expect("free port");
    listener.local_addr().expect("addr").port()
}

fn wait_until(timeout: Duration, mut check: impl FnMut() -> bool) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if check() {
            return true;
        }
        thread::sleep(Duration::from_millis(50));
    }
    false
}

struct Proc(Child);

impl Drop for Proc {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Server {
    port: u16,
    proc: Proc,
}

fn start_server(dir: &Path, port: u16, extension_dir: &Path) -> Server {
    let log = fs::File::create(dir.join(format!("server-{port}.log"))).expect("log file");
    let child = Command::new(env!("CARGO_BIN_EXE_airis-browser"))
        .env("AIRIS_BROWSER_BIND", format!("127.0.0.1:{port}"))
        .env("AIRIS_BROWSER_EXTENSION_DIR", extension_dir)
        .env_remove("AIRIS_BROWSER_HOST_IPS")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .expect("start server");
    let mut server = Server { port, proc: Proc(child) };
    let up = wait_until(Duration::from_secs(20), || http(port, "GET", "/health", &[], None).0 == 200);
    assert!(up, "server did not come up on {port}");
    server.port = port;
    server
}

/// Minimal HTTP/1.1 client over a raw socket. Returns (status, headers, body).
fn http(port: u16, method: &str, path: &str, headers: &[(&str, &str)], body: Option<&str>) -> (u16, Vec<(String, String)>, String) {
    let Ok(mut stream) = TcpStream::connect(("127.0.0.1", port)) else {
        return (0, Vec::new(), String::new());
    };
    stream.set_read_timeout(Some(Duration::from_secs(60))).expect("timeout");
    let mut request = format!("{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n");
    if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("connection")) {
        request.push_str("Connection: close\r\n");
    }
    for (k, v) in headers {
        request.push_str(&format!("{k}: {v}\r\n"));
    }
    if let Some(body) = body {
        request.push_str("Content-Type: application/json\r\n");
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    request.push_str("\r\n");
    if let Some(body) = body {
        request.push_str(body);
    }
    stream.write_all(request.as_bytes()).expect("write");
    // Read the head, then exactly Content-Length bytes (or to close when there is none).
    let mut raw = Vec::new();
    let mut chunk = [0u8; 4096];
    let (head_end, content_length) = loop {
        if let Some(pos) = raw.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&raw[..pos]).to_string();
            let length = head
                .lines()
                .find_map(|l| l.split_once(':').filter(|(k, _)| k.trim().eq_ignore_ascii_case("content-length")))
                .and_then(|(_, v)| v.trim().parse::<usize>().ok());
            break (pos + 4, length);
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break (raw.len(), None),
            Ok(n) => raw.extend_from_slice(&chunk[..n]),
        }
    };
    if let Some(length) = content_length {
        while raw.len() < head_end + length {
            match stream.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => raw.extend_from_slice(&chunk[..n]),
            }
        }
    } else {
        let _ = stream.read_to_end(&mut raw);
    }
    let raw = String::from_utf8_lossy(&raw).to_string();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((raw.as_str(), ""));
    let mut lines = head.lines();
    let status: u16 = lines.next().and_then(|l| l.split(' ').nth(1)).and_then(|s| s.parse().ok()).unwrap_or(0);
    let headers = lines
        .filter_map(|l| l.split_once(':').map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())))
        .collect();
    (status, headers, body.to_string())
}

fn health(port: u16) -> Value {
    let (status, _, body) = http(port, "GET", "/health", &[], None);
    assert_eq!(status, 200);
    serde_json::from_str(&body).expect("health json")
}

/// One JSON-RPC call to `/mcp`. Returns the parsed JSON-RPC response.
fn rpc(port: u16, session: &str, id: u64, method: &str, params: Value) -> Value {
    let body = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }).to_string();
    let (status, _, text) = http(port, "POST", "/mcp", &[("Mcp-Session-Id", session)], Some(&body));
    assert_eq!(status, 200, "{method}: {text}");
    serde_json::from_str(&text).expect("rpc json")
}

fn initialize(port: u16) -> String {
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2025-06-18" } }).to_string();
    let (status, headers, text) = http(port, "POST", "/mcp", &[], Some(&body));
    assert_eq!(status, 200, "{text}");
    headers
        .iter()
        .find(|(k, _)| k == "mcp-session-id")
        .map(|(_, v)| v.clone())
        .expect("Mcp-Session-Id header")
}

/// Call a tool and return the MCP result object.
fn tool(port: u16, session: &str, name: &str, arguments: Value) -> Value {
    let response = rpc(port, session, 10, "tools/call", json!({ "name": name, "arguments": arguments }));
    assert!(response.get("error").is_none(), "{response}");
    response["result"].clone()
}

fn text_of(result: &Value) -> String {
    result["content"][0]["text"].as_str().unwrap_or_default().to_string()
}

/// A host process driven as a fake extension over Native Messaging.
struct Ext {
    _proc: Proc,
    stdin: Arc<Mutex<ChildStdin>>,
    events: Receiver<Value>,
}

fn write_frame(out: &mut impl Write, value: &Value) {
    let body = value.to_string();
    out.write_all(&(body.len() as u32).to_le_bytes()).expect("frame header");
    out.write_all(body.as_bytes()).expect("frame body");
    out.flush().expect("flush");
}

fn start_host(dir: &Path, server_url: &str, extension_dir: &Path, responder: Option<Responder>) -> Ext {
    let config = dir.join(format!("host-{}.json", std::process::id()));
    fs::write(
        &config,
        json!({ "server": server_url, "extension_dir": extension_dir }).to_string(),
    )
    .expect("host config");
    let log = fs::File::create(dir.join("host.log")).expect("host log");
    let mut child = Command::new(sibling_bin("airis-browser-host"))
        .env("AIRIS_BROWSER_HOST_CONFIG", &config)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(log)
        .spawn()
        .expect("start host");
    let stdin = Arc::new(Mutex::new(child.stdin.take().expect("host stdin")));
    let mut stdout = child.stdout.take().expect("host stdout");
    let (tx, events) = mpsc::channel::<Value>();
    let reply_stdin = Arc::clone(&stdin);
    thread::spawn(move || {
        loop {
            let mut header = [0u8; 4];
            if stdout.read_exact(&mut header).is_err() {
                break;
            }
            let mut body = vec![0u8; u32::from_le_bytes(header) as usize];
            if stdout.read_exact(&mut body).is_err() {
                break;
            }
            let value: Value = serde_json::from_slice(&body).expect("host frame is JSON");
            if value.get("type").and_then(Value::as_str) == Some("request")
                && let Some(responder) = &responder
            {
                let id = value["id"].clone();
                let method = value["method"].as_str().unwrap_or_default().to_string();
                let reply = match responder(&method, &value["params"]) {
                    Ok(result) => json!({ "type": "response", "id": id, "result": result }),
                    Err((code, message)) => {
                        json!({ "type": "response", "id": id, "error": { "code": code, "message": message } })
                    }
                };
                if let Ok(mut out) = reply_stdin.lock() {
                    write_frame(&mut *out, &reply);
                }
            }
            let _ = tx.send(value);
        }
    });
    let ext = Ext { _proc: Proc(child), stdin, events };
    ext.send(&json!({ "type": "hello", "protocol": "0.1", "extension_version": "0.1.0" }));
    ext
}

impl Ext {
    fn send(&self, value: &Value) {
        let mut out = self.stdin.lock().expect("stdin lock");
        write_frame(&mut *out, value);
    }

    /// Collect events from the host until `pred` matches one, or the timeout passes.
    fn wait_event(&self, timeout: Duration, pred: impl Fn(&Value) -> bool) -> Option<Value> {
        let deadline = Instant::now() + timeout;
        while let Some(left) = deadline.checked_duration_since(Instant::now()) {
            match self.events.recv_timeout(left) {
                Ok(v) if pred(&v) => return Some(v),
                Ok(_) => {}
                Err(_) => return None,
            }
        }
        None
    }
}

fn server_connected(port: u16) -> bool {
    health(port)["connected"] == json!(true)
}

fn responder(f: impl Fn(&str, &Value) -> Result<Value, (String, String)> + Send + Sync + 'static) -> Responder {
    Arc::new(f)
}

fn extension_files(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        for entry in fs::read_dir(dir).expect("read dir") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                walk(base, &path, out);
            } else {
                let rel = path.strip_prefix(base).expect("prefix").to_string_lossy().replace('\\', "/");
                out.push((rel, fs::read(&path).expect("read file")));
            }
        }
    }
    let mut out = Vec::new();
    if dir.exists() {
        walk(dir, dir, &mut out);
    }
    out.sort();
    out
}

fn file(path: &str, data: &[u8]) -> Value {
    json!({
        "path": path,
        "sha256": hex(&Sha256::digest(data)),
        "data": base64::engine::general_purpose::STANDARD.encode(data),
    })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[test]
fn mcp_initialize_and_tools_list() {
    let dir = test_dir("mcp_init");
    let port = free_port();
    let _server = start_server(&dir, port, &dir);
    let session = initialize(port);
    assert!(!session.is_empty());

    let body = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }).to_string();
    let (status, _, _) = http(port, "POST", "/mcp", &[("Mcp-Session-Id", &session)], Some(&body));
    assert_eq!(status, 202);

    let listed = rpc(port, &session, 2, "tools/list", json!({}));
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|t| t["name"].as_str())
        .collect();
    for expected in ["status", "tabs", "navigate", "read", "screenshot", "update"] {
        assert!(names.contains(&expected), "missing {expected} in {names:?}");
    }

    let (status, _, _) = http(port, "POST", "/mcp", &[], Some(&json!({"jsonrpc":"2.0","id":3,"method":"ping"}).to_string()));
    assert_eq!(status, 400, "calls without a session are refused");
}

#[test]
fn not_connected_without_host() {
    let dir = test_dir("not_connected");
    let port = free_port();
    let _server = start_server(&dir, port, &dir);
    let session = initialize(port);

    let status = tool(port, &session, "status", json!({}));
    assert_eq!(status["isError"], json!(false));
    assert!(text_of(&status).contains("\"connected\":false"), "{}", text_of(&status));

    let result = tool(port, &session, "tabs", json!({ "action": "list" }));
    assert_eq!(result["isError"], json!(true));
    assert!(text_of(&result).starts_with("NOT_CONNECTED: "), "{}", text_of(&result));

    let bad = tool(port, &session, "navigate", json!({}));
    assert!(text_of(&bad).starts_with("BAD_REQUEST: "), "{}", text_of(&bad));
}

#[test]
fn forwarded_request_and_response() {
    let dir = test_dir("forward");
    let port = free_port();
    let _server = start_server(&dir, port, &dir);
    let ext = start_host(
        &dir,
        &format!("ws://127.0.0.1:{port}/host"),
        &dir,
        Some(responder(|method, params| match method {
            "tabs" => Ok(json!({ "tabs": [{ "id": 7, "window_id": 1, "active": true, "title": "T", "url": params["url"] }] })),
            _ => Err(("BAD_REQUEST".into(), "unexpected".into())),
        })),
    );
    assert!(wait_until(Duration::from_secs(20), || server_connected(port)), "host did not connect");

    let session = initialize(port);
    let status = tool(port, &session, "status", json!({}));
    let status: Value = serde_json::from_str(&text_of(&status)).expect("status json");
    assert_eq!(status["connected"], json!(true));
    assert_eq!(status["protocol"], json!("0.1"));
    assert_eq!(status["extension_version"], json!("0.1.0"));

    let result = tool(port, &session, "tabs", json!({ "action": "list" }));
    assert_eq!(result["isError"], json!(false), "{result}");
    let body: Value = serde_json::from_str(&text_of(&result)).expect("tabs json");
    assert_eq!(body["tabs"][0]["id"], json!(7));

    let request = ext
        .wait_event(Duration::from_secs(5), |v| v.get("type") == Some(&json!("request")))
        .expect("request reached the extension");
    assert_eq!(request["method"], json!("tabs"));
    assert_eq!(request["params"], json!({ "action": "list" }));
    assert_eq!(request["agent"], json!(session));
}

#[test]
fn screenshot_returns_image_content() {
    let dir = test_dir("screenshot");
    let port = free_port();
    let _server = start_server(&dir, port, &dir);
    let _ext = start_host(
        &dir,
        &format!("ws://127.0.0.1:{port}/host"),
        &dir,
        Some(responder(|method, _| match method {
            "screenshot" => Ok(json!({ "data": "iVBORw0KGgo=", "mime": "image/png" })),
            _ => Err(("INTERNAL".into(), "unexpected".into())),
        })),
    );
    assert!(wait_until(Duration::from_secs(20), || server_connected(port)));
    let session = initialize(port);
    let result = tool(port, &session, "screenshot", json!({ "tab_id": 7 }));
    assert_eq!(result["isError"], json!(false), "{result}");
    assert_eq!(result["content"][0]["type"], json!("image"));
    assert_eq!(result["content"][0]["mimeType"], json!("image/png"));
    assert_eq!(result["content"][0]["data"], json!("iVBORw0KGgo="));
}

#[test]
fn origin_header_is_refused() {
    let dir = test_dir("origin");
    let port = free_port();
    let _server = start_server(&dir, port, &dir);
    let body = json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }).to_string();
    let (status, _, _) = http(port, "POST", "/mcp", &[("Origin", "https://evil.example")], Some(&body));
    assert_eq!(status, 403);
    let (status, _, _) = http(port, "GET", "/health", &[("Origin", "https://evil.example")], None);
    assert_eq!(status, 403);
    let upgrade = [
        ("Origin", "https://evil.example"),
        ("Connection", "Upgrade"),
        ("Upgrade", "websocket"),
        ("Sec-WebSocket-Version", "13"),
        ("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ=="),
    ];
    let (status, _, _) = http(port, "GET", "/host", &upgrade, None);
    assert_eq!(status, 403);
}

/// Run a fake server that accepts one host, reads its hello, sends `update` with `package`,
/// and returns the response frame. Extension frames seen afterwards are collected too.
fn fake_update(dir: &Path, package: Value) -> (Value, Vec<Value>) {
    let runtime = tokio::runtime::Runtime::new().expect("runtime");
    let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
    let port = listener.local_addr().expect("addr").port();
    listener.set_nonblocking(true).expect("nonblocking");
    let listener = runtime.block_on(async { tokio::net::TcpListener::from_std(listener).expect("tokio listener") });
    let inst = dir.join("inst");
    let ext = start_host(dir, &format!("ws://127.0.0.1:{port}/host"), &inst, None);
    let response = runtime.block_on(async {
        let (stream, _) = listener.accept().await.expect("accept host");
        let mut ws = tokio_tungstenite::accept_async(stream).await.expect("ws handshake");
        let hello = ws.next().await.expect("hello").expect("frame");
        let hello: Value = serde_json::from_str(hello.to_text().expect("text")).expect("json");
        assert_eq!(hello["type"], json!("hello"));
        let request = json!({ "type": "request", "id": 99, "agent": "fake", "method": "update", "params": { "package": package } });
        ws.send(tokio_tungstenite::tungstenite::Message::Text(request.to_string().into())).await.expect("send");
        let reply = ws.next().await.expect("reply").expect("frame");
        let reply: Value = serde_json::from_str(reply.to_text().expect("text")).expect("json");
        reply
    });
    let mut seen = Vec::new();
    while let Some(v) = ext.wait_event(Duration::from_millis(800), |_| true) {
        seen.push(v);
    }
    (response, seen)
}

#[test]
fn update_good_package_replaces_files_and_reloads() {
    let dir = test_dir("update_good");
    let src = dir.join("src");
    fs::create_dir_all(src.join("sub")).expect("src");
    fs::write(src.join("manifest.json"), r#"{"manifest_version":3,"version":"0.2.0"}"#).expect("manifest");
    fs::write(src.join("background.js"), "console.log('new');").expect("bg");
    fs::write(src.join("sub/x.js"), "export {};").expect("sub");

    let inst = dir.join("inst");
    fs::create_dir_all(&inst).expect("inst");
    fs::write(inst.join("manifest.json"), r#"{"manifest_version":3,"version":"0.1.0"}"#).expect("old manifest");
    fs::write(inst.join("background.js"), "console.log('old');").expect("old bg");
    fs::write(inst.join("stale.js"), "stale").expect("stale");
    let before = extension_files(&inst);

    let port = free_port();
    let _server = start_server(&dir, port, &src);
    let ext = start_host(&dir, &format!("ws://127.0.0.1:{port}/host"), &inst, None);
    assert!(wait_until(Duration::from_secs(20), || server_connected(port)));
    let session = initialize(port);

    let result = tool(port, &session, "update", json!({}));
    assert_eq!(result["isError"], json!(false), "{result}");
    assert_eq!(text_of(&result), json!({ "version": "0.2.0" }).to_string());

    let reload = ext.wait_event(Duration::from_secs(5), |v| v.get("type") == Some(&json!("reload")));
    assert!(reload.is_some(), "extension got a reload frame");

    let after = extension_files(&inst);
    let names: Vec<&str> = after.iter().map(|(n, _)| n.as_str()).collect();
    assert_eq!(names, ["background.js", "manifest.json", "sub/x.js"]);
    assert_eq!(fs::read_to_string(inst.join("background.js")).expect("bg"), "console.log('new');");
    assert_eq!(extension_files(&dir.join("inst.prev")), before, "previous folder kept as .prev");
}

#[test]
fn update_bad_hash_changes_nothing() {
    let dir = test_dir("update_bad_hash");
    let inst = dir.join("inst");
    fs::create_dir_all(&inst).expect("inst");
    fs::write(inst.join("manifest.json"), r#"{"version":"0.1.0"}"#).expect("manifest");
    fs::write(inst.join("background.js"), "old").expect("bg");
    let before = extension_files(&inst);

    let good = b"new";
    let mut bad = file("background.js", good);
    bad["sha256"] = json!("0".repeat(64));
    let package = json!({
        "version": "0.2.0",
        "files": [file("manifest.json", br#"{"version":"0.2.0"}"#), bad],
    });
    let (response, _) = fake_update(&dir, package);
    assert_eq!(response["error"]["code"], json!("UPDATE_FAILED"), "{response}");
    assert_eq!(extension_files(&inst), before);
    assert!(!dir.join("inst.prev").exists(), "nothing backed up before verification");
}

#[test]
fn update_dotdot_path_changes_nothing() {
    let dir = test_dir("update_dotdot");
    let inst = dir.join("inst");
    fs::create_dir_all(&inst).expect("inst");
    fs::write(inst.join("manifest.json"), r#"{"version":"0.1.0"}"#).expect("manifest");
    let before = extension_files(&inst);

    let package = json!({
        "version": "0.2.0",
        "files": [
            file("manifest.json", br#"{"version":"0.2.0"}"#),
            file("../escaped.js", b"pwned"),
        ],
    });
    let (response, _) = fake_update(&dir, package);
    assert_eq!(response["error"]["code"], json!("UPDATE_FAILED"), "{response}");
    assert_eq!(extension_files(&inst), before);
    assert!(!dir.join("escaped.js").exists());
    assert!(!dir.join("inst.prev").exists());
}

#[test]
fn host_reconnects_after_server_restart() {
    let dir = test_dir("reconnect");
    let port = free_port();
    let extension_dir = dir.join("inst");
    fs::create_dir_all(&extension_dir).expect("inst");
    let mut server = start_server(&dir, port, &dir);
    let ext = start_host(
        &dir,
        &format!("ws://127.0.0.1:{port}/host"),
        &extension_dir,
        Some(responder(|_, _| Ok(json!({ "tabs": [] })))),
    );
    assert!(wait_until(Duration::from_secs(20), || server_connected(port)));

    // Kill the server. The host must tell the extension and then come back on its own.
    let _ = server.proc.0.kill();
    let _ = server.proc.0.wait();
    assert!(
        ext.wait_event(Duration::from_secs(10), |v| v.get("type") == Some(&json!("server")) && v["connected"] == json!(false))
            .is_some(),
        "extension was told the server went away"
    );

    server = start_server(&dir, port, &dir);
    assert!(wait_until(Duration::from_secs(30), || server_connected(port)), "host reconnected");
    let session = initialize(port);
    let result = tool(port, &session, "tabs", json!({ "action": "list" }));
    assert_eq!(result["isError"], json!(false), "{result}");
    assert!(ext.wait_event(Duration::from_secs(5), |v| v.get("type") == Some(&json!("request"))).is_some());
    drop(server);
}

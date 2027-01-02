//! Tests the connection limit and shutdown over a real loopback connection. Does not start the CLI.
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use airis_relay::api::{Config, router};
use airis_relay::models::Sources;
use airis_relay::push::{Endpoints, Push};
use airis_relay::serve::{Limits, run, serve};
use airis_relay::sessions::{Manager, Options, Starter};
use axum::Router;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{oneshot, watch};
use tokio::time::{Instant, sleep, timeout};

const HEADER: Duration = Duration::from_millis(400);
const WAIT: Duration = Duration::from_secs(5);

/// Host must match the address the server is bound to.
fn health(address: SocketAddr) -> String {
    format!("GET /v1/health HTTP/1.1\r\nhost: {address}\r\n\r\n")
}

struct Rig {
    listener: TcpListener,
    address: SocketAddr,
    router: Router,
    manager: Manager,
    stop: watch::Sender<bool>,
}

async fn rig() -> Rig {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("v-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
    let _ = std::fs::remove_dir_all(&dir);
    let starter: Starter = Arc::new(|_, _| Box::pin(std::future::pending()));
    let manager = Manager::open(Options::new(&dir, "/tmp"), starter).unwrap();
    let (stop, stopped) = watch::channel(false);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let router = router(Config {
        manager: manager.clone(),
        bind: address,
        apk: dir.join("airis.apk"),
        updates: dir.join("updates"),
        vault: dir.join("vault"),
        delegate: dir.join("delegate.sock"),
        stop: stopped,
        models: Sources::new(&dir),
        push: Push::open(&dir.join("push"), None, None, Endpoints::default()).unwrap(),
    });
    Rig { listener, address, router, manager, stop }
}

async fn start(connections: usize) -> (SocketAddr, watch::Sender<bool>, tokio::task::JoinHandle<()>) {
    let r = rig().await;
    let limits = Limits { connections, header: HEADER };
    let task = tokio::spawn(serve(r.listener, r.router, limits, r.stop.subscribe()));
    (r.address, r.stop, task)
}

async fn send(address: SocketAddr, text: &str) -> TcpStream {
    let mut stream = TcpStream::connect(address).await.unwrap();
    stream.write_all(text.as_bytes()).await.unwrap();
    stream
}

async fn read(stream: &mut TcpStream) -> String {
    let mut buffer = [0; 4096];
    let n = timeout(WAIT, stream.read(&mut buffer)).await.expect("no data").unwrap_or(0);
    String::from_utf8_lossy(&buffer[..n]).into_owned()
}

/// Reads until the server closes the connection.
async fn closed(stream: &mut TcpStream) -> String {
    let mut all = Vec::new();
    let _ = timeout(WAIT, stream.read_to_end(&mut all)).await.expect("not closed");
    String::from_utf8_lossy(&all).into_owned()
}

#[tokio::test]
async fn unfinished_and_idle_connections_are_closed() {
    let (address, _stop, _) = start(16).await;
    for part in ["", "GET /v1/health HTTP/1.1\r\nhos"] {
        closed(&mut send(address, part).await).await;
    }
    // A keep-alive connection that idles after receiving a response.
    let mut idle = send(address, &health(address)).await;
    assert!(read(&mut idle).await.starts_with("HTTP/1.1 200"));
    closed(&mut idle).await;
    // A connection that is rejected because Host does not match, and that sends a body only partway.
    let half = "POST /v1/conversations HTTP/1.1\r\nhost: x\r\ncontent-length: 100\r\n\r\n{";
    assert!(closed(&mut send(address, half).await).await.starts_with("HTTP/1.1 403"));
}

#[tokio::test]
async fn full_server_recovers() {
    let (address, _stop, _) = start(2).await;
    let _silent = [send(address, "").await, send(address, "").await];
    sleep(Duration::from_millis(50)).await;
    let began = Instant::now();
    let mut third = send(address, &health(address)).await;
    assert!(read(&mut third).await.starts_with("HTTP/1.1 200"));
    assert!(began.elapsed() >= HEADER / 2, "over the connection limit");
}

#[tokio::test]
async fn event_stream_outlives_header_timeout_and_stop_ends_everything() {
    let (address, stop, task) = start(16).await;
    let request = format!("GET /v1/events HTTP/1.1\r\nhost: {address}\r\n\r\n");
    let mut events = send(address, &request).await;
    assert!(read(&mut events).await.starts_with("HTTP/1.1 200"));
    assert!(timeout(HEADER * 3, events.read(&mut [0; 16])).await.is_err(), "stream was closed");
    let mut silent = send(address, "").await;
    sleep(Duration::from_millis(50)).await;
    stop.send(true).unwrap();
    closed(&mut events).await;
    closed(&mut silent).await;
    timeout(WAIT, task).await.expect("server still running").unwrap();
    assert!(TcpStream::connect(address).await.is_err());
}

#[tokio::test]
async fn run_ends_cleanly_on_signal() {
    let r = rig().await;
    let (signal, signalled) = oneshot::channel::<()>();
    let task = tokio::spawn(run(r.listener, r.router, r.manager, r.stop, async {
        let _ = signalled.await;
    }));
    let request = format!("GET /v1/events HTTP/1.1\r\nhost: {}\r\n\r\n", r.address);
    let mut events = send(r.address, &request).await;
    assert!(read(&mut events).await.starts_with("HTTP/1.1 200"));
    signal.send(()).unwrap();
    assert_eq!(timeout(WAIT, task).await.unwrap().unwrap(), Ok(()));
    closed(&mut events).await;
}

#[tokio::test]
async fn run_fails_when_the_manager_ends() {
    let r = rig().await;
    let manager = r.manager.clone();
    let task = tokio::spawn(run(r.listener, r.router, r.manager, r.stop, std::future::pending()));
    manager.shutdown().await;
    assert!(timeout(WAIT, task).await.unwrap().unwrap().is_err());
}

//! Accepting connections. A connection that has not sent a request must not block the server, so the time spent waiting for headers and the
//! connection count are set directly (`axum::serve` has no timer).

use std::future::Future;
use std::net::SocketAddr;
use std::os::fd::{AsRawFd, RawFd};
use std::sync::Arc;
use std::time::Duration;

use axum::extract::ConnectInfo;
use axum::{Extension, Router};
use hyper::server::conn::http1;
use hyper_util::rt::{TokioIo, TokioTimer};
use hyper_util::service::TowerToHyperService;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Semaphore, watch};
use tokio::task::JoinSet;

use crate::sessions::Manager;

/// How long to wait for remaining requests when shutting down.
const DRAIN: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// Connections opened at the same time. Past this, no new ones are accepted until a slot frees up.
    pub connections: usize,
    /// Time allowed for all request headers to arrive. A connection that sits idle without a next request is also closed after this long.
    pub header: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { connections: 256, header: Duration::from_secs(30) }
    }
}

fn set(fd: RawFd, level: libc::c_int, name: libc::c_int, value: libc::c_int) {
    // SAFETY: passes one integer of the right size for the open socket.
    let result = unsafe {
        libc::setsockopt(fd, level, name, (&raw const value).cast(), size_of_val(&value) as libc::socklen_t)
    };
    if result != 0 {
        eprintln!("소켓 설정 실패: {}", std::io::Error::last_os_error());
    }
}

/// Keeps the connection of a peer that has disappeared (a phone) from lingering.
fn tune(stream: &TcpStream) {
    let fd = stream.as_raw_fd();
    set(fd, libc::SOL_SOCKET, libc::SO_KEEPALIVE, 1);
    set(fd, libc::IPPROTO_TCP, libc::TCP_KEEPIDLE, 60);
    set(fd, libc::IPPROTO_TCP, libc::TCP_KEEPINTVL, 20);
    set(fd, libc::IPPROTO_TCP, libc::TCP_KEEPCNT, 3);
    // Closes the connection if the sent data is not received within this long (milliseconds).
    set(fd, libc::IPPROTO_TCP, libc::TCP_USER_TIMEOUT, 120_000);
}

/// Keeps accepting until `stop` becomes `true`, then returns once the open connections have ended.
/// Dropping this future cuts off all remaining connections too.
pub async fn serve(listener: TcpListener, router: Router, limits: Limits, mut stop: watch::Receiver<bool>) {
    let slots = Arc::new(Semaphore::new(limits.connections));
    let mut connections = JoinSet::new();
    loop {
        let accept = async {
            let permit = slots.clone().acquire_owned().await;
            (listener.accept().await, permit)
        };
        let (accepted, permit) = tokio::select! {
            _ = stop.wait_for(|stop| *stop) => break,
            Some(_) = connections.join_next() => continue,
            accepted = accept => accepted,
        };
        let (stream, address) = match accepted {
            Ok(accepted) => accepted,
            Err(e) => {
                eprintln!("연결 받기 실패: {e}");
                tokio::time::sleep(Duration::from_millis(200)).await;
                continue;
            }
        };
        tune(&stream);
        let service = TowerToHyperService::new(router.clone().layer(Extension(ConnectInfo::<SocketAddr>(address))));
        let mut stop = stop.clone();
        connections.spawn(async move {
            let _permit = permit;
            let connection = http1::Builder::new()
                .timer(TokioTimer::new())
                .header_read_timeout(limits.header)
                .serve_connection(TokioIo::new(stream), service);
            let mut connection = std::pin::pin!(connection);
            // A peer disconnecting or being slow is not something to report.
            tokio::select! {
                _ = connection.as_mut() => return,
                _ = stop.wait_for(|stop| *stop) => connection.as_mut().graceful_shutdown(),
            }
            let _ = connection.await;
        });
    }
    drop(listener);
    while connections.join_next().await.is_some() {}
}

/// Runs until the signal arrives, then shuts down the manager. If the manager or server stops without a signal, returns `Err`.
pub async fn run(
    listener: TcpListener,
    router: Router,
    manager: Manager,
    stop: watch::Sender<bool>,
    signal: impl Future<Output = ()>,
) -> Result<(), String> {
    let mut server = tokio::spawn(serve(listener, router, Limits::default(), stop.subscribe()));
    let failed = tokio::select! {
        biased;
        () = signal => None,
        () = manager.closed() => Some("대화 관리자가 멈췄습니다.".to_string()),
        result = &mut server => Some(format!("서버가 멈췄습니다: {result:?}")),
    };
    let _ = stop.send(true);
    manager.shutdown().await;
    // Drops requests that never finish.
    if !server.is_finished() && tokio::time::timeout(DRAIN, &mut server).await.is_err() {
        server.abort();
    }
    failed.map_or(Ok(()), Err)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn accepted_sockets_keep_alive() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let _client = TcpStream::connect(listener.local_addr().unwrap()).await.unwrap();
        let (stream, _) = listener.accept().await.unwrap();
        tune(&stream);
        let mut value: libc::c_int = 0;
        let mut size = size_of_val(&value) as libc::socklen_t;
        // SAFETY: reads one integer from the open socket.
        let result = unsafe {
            libc::getsockopt(
                stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_KEEPALIVE,
                (&raw mut value).cast(),
                &raw mut size,
            )
        };
        assert_eq!((result, value), (0, 1));
    }
}

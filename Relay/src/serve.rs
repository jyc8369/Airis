//! 연결 받기. 토큰을 보내기 전의 연결이 서버를 막지 못해야 하므로, 헤더를 기다리는 시간과
//! 연결 수를 직접 정한다(`axum::serve`에는 타이머가 없다).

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

/// 끌 때 남은 요청을 기다리는 시간.
const DRAIN: Duration = Duration::from_secs(3);

#[derive(Debug, Clone, Copy)]
pub struct Limits {
    /// 동시에 여는 연결. 넘으면 자리가 날 때까지 받지 않는다.
    pub connections: usize,
    /// 요청 헤더가 다 올 때까지의 시간. 다음 요청 없이 쉬는 연결도 이만큼 지나면 닫는다.
    pub header: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { connections: 256, header: Duration::from_secs(30) }
    }
}

fn set(fd: RawFd, level: libc::c_int, name: libc::c_int, value: libc::c_int) {
    // SAFETY: 열린 소켓에 크기가 맞는 정수 하나를 넘긴다.
    let result = unsafe {
        libc::setsockopt(fd, level, name, (&raw const value).cast(), size_of_val(&value) as libc::socklen_t)
    };
    if result != 0 {
        eprintln!("소켓 설정 실패: {}", std::io::Error::last_os_error());
    }
}

/// 사라진 상대(휴대폰)의 연결이 남지 않게 한다.
fn tune(stream: &TcpStream) {
    let fd = stream.as_raw_fd();
    set(fd, libc::SOL_SOCKET, libc::SO_KEEPALIVE, 1);
    set(fd, libc::IPPROTO_TCP, libc::TCP_KEEPIDLE, 60);
    set(fd, libc::IPPROTO_TCP, libc::TCP_KEEPINTVL, 20);
    set(fd, libc::IPPROTO_TCP, libc::TCP_KEEPCNT, 3);
    // 보낸 것을 이만큼 받지 않으면 끊는다(밀리초).
    set(fd, libc::IPPROTO_TCP, libc::TCP_USER_TIMEOUT, 120_000);
}

/// `stop`이 `true`가 될 때까지 받고, 그 뒤 열린 연결이 끝나면 돌아온다.
/// 이 future를 버리면 남은 연결도 모두 끊긴다.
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
            // 상대가 끊거나 늦은 것은 알릴 일이 아니다.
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

/// 신호가 올 때까지 돌리고 관리자를 끈다. 신호 없이 관리자나 서버가 멈추면 `Err`.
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
    // 끝나지 않는 요청은 버린다.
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
        // SAFETY: 열린 소켓에서 정수 하나를 읽는다.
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

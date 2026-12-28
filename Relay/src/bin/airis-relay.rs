//! 중계 서버. 설정은 환경 변수로 바꾼다(README).
use std::env;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use airis_relay::api::{self, Config};
use airis_relay::models::Sources;
use airis_relay::serve;
use airis_relay::sessions::{Manager, Options, adapters};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::watch;

fn var(name: &str, default: &str) -> String {
    env::var(name).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| default.into())
}

/// `AIRIS_RELAY_PROMPT_FILE`이 있으면 그 내용을 읽는다. 정했는데 못 읽으면 켜지 않는다.
fn load_prompt() -> Result<Option<Arc<str>>, String> {
    let Some(path) = env::var_os("AIRIS_RELAY_PROMPT_FILE").filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let text = std::fs::read_to_string(&path).map_err(|e| {
        format!("AIRIS_RELAY_PROMPT_FILE에 정한 파일을 읽을 수 없습니다: {}: {e}", PathBuf::from(&path).display())
    })?;
    Ok(Some(text.trim_end()).filter(|t| !t.is_empty()).map(Arc::from))
}

/// Tailscale 주소는 늦게 생길 수 있으므로 될 때까지 다시 한다.
async fn bind(address: SocketAddr) -> TcpListener {
    let mut wait = Duration::from_secs(1);
    loop {
        match TcpListener::bind(address).await {
            Ok(listener) => return listener,
            Err(e) => eprintln!("{address} 열기 실패: {e}. {}초 뒤에 다시 합니다.", wait.as_secs()),
        }
        tokio::time::sleep(wait).await;
        wait = (wait * 2).min(Duration::from_secs(15));
    }
}

async fn run() -> Result<(), String> {
    let address = var("AIRIS_RELAY_BIND", "127.0.0.1:8788");
    let address: SocketAddr = address.parse().map_err(|_| format!("AIRIS_RELAY_BIND가 잘못됐습니다: {address}"))?;
    if address.ip().is_unspecified() {
        return Err("모든 주소에는 열지 않습니다. AIRIS_RELAY_BIND에 주소를 정하세요.".into());
    }
    let prompt = load_prompt()?;
    let token_file = PathBuf::from(var("AIRIS_RELAY_TOKEN_FILE", "/etc/airis-relay/token"));
    let token = api::load_token(&token_file).map_err(|e| format!("토큰 파일 {}: {e}", token_file.display()))?;
    let status_file = PathBuf::from(var("AIRIS_RELAY_STATUS_TOKEN_FILE", "/etc/airis-relay/status-token"));
    let status_token =
        api::load_token(&status_file).map_err(|e| format!("상태 토큰 파일 {}: {e}", status_file.display()))?;
    if status_token == token {
        return Err("상태 토큰 파일과 접속 토큰 파일의 값이 같습니다. 따로 두세요.".into());
    }

    let fail = |e: std::io::Error| format!("신호를 받을 수 없습니다: {e}");
    let mut terminate = signal(SignalKind::terminate()).map_err(fail)?;
    let mut interrupt = signal(SignalKind::interrupt()).map_err(fail)?;
    let mut signalled = std::pin::pin!(async move {
        tokio::select! {
            _ = terminate.recv() => {}
            _ = interrupt.recv() => {}
        }
    });

    let listener = tokio::select! {
        listener = bind(address) => listener,
        () = &mut signalled => return Ok(()),
    };

    // 주소를 잡은 뒤에 연다. 같은 폴더를 두 관리자가 쓰면 안 된다.
    let state = var("AIRIS_RELAY_STATE", "/var/lib/airis-relay");
    let cwd = match var("AIRIS_RELAY_CWD", "") {
        cwd if cwd.is_empty() => env::current_dir().map_err(|e| format!("현재 폴더를 알 수 없습니다: {e}"))?,
        cwd => cwd.into(),
    };
    let mut options = Options::new(&state, &cwd);
    options.prompt = prompt;
    let manager = Manager::open(options, adapters()).map_err(|e| format!("상태 폴더 {state}: {e}"))?;
    let (stop, stopped) = watch::channel(false);
    let router = api::router(Config {
        manager: manager.clone(),
        token,
        status_token,
        apk: var("AIRIS_RELAY_APK", "/var/lib/airis-relay/airis.apk").into(),
        stop: stopped,
        models: Sources::new(cwd),
    });
    eprintln!("airis-relay {address}에서 받습니다.");
    serve::run(listener, router, manager, stop, signalled).await
}

#[tokio::main]
async fn main() -> ExitCode {
    match run().await {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

//! The relay server. Settings are changed with environment variables (see README).
use std::env;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use airis_relay::access;
use airis_relay::api::{self, Config};
use airis_relay::delegate;
use airis_relay::models::Sources;
use airis_relay::serve;
use airis_relay::push::{Endpoints, Push};
use airis_relay::sessions::{Finished, Manager, Options, adapters};
use tokio::net::TcpListener;
use tokio::signal::unix::{SignalKind, signal};
use tokio::sync::watch;

fn var(name: &str, default: &str) -> String {
    env::var(name).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| default.into())
}

/// If `AIRIS_RELAY_PROMPT_FILE` is set, reads its contents. If it is set but cannot be read, does not start.
fn load_prompt() -> Result<Option<Arc<str>>, String> {
    let Some(path) = env::var_os("AIRIS_RELAY_PROMPT_FILE").filter(|v| !v.is_empty()) else {
        return Ok(None);
    };
    let text = std::fs::read_to_string(&path).map_err(|e| {
        format!("AIRIS_RELAY_PROMPT_FILE에 정한 파일을 읽을 수 없습니다: {}: {e}", PathBuf::from(&path).display())
    })?;
    Ok(Some(text.trim_end()).filter(|t| !t.is_empty()).map(Arc::from))
}

/// The path to the push config file. If the variable is not set, the default path is used; if it is empty, push is turned off.
fn push_file(name: &str, default: &str) -> Option<PathBuf> {
    match env::var_os(name) {
        Some(v) if v.is_empty() => None,
        Some(v) => Some(v.into()),
        None => Some(default.into()),
    }
}

/// A Tailscale address may appear late, so it retries until it succeeds.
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
    access::check_bind(address)?;
    let prompt = load_prompt()?;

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

    // Opens after the address is claimed. Two managers must not use the same folder.
    let state = var("AIRIS_RELAY_STATE", "/var/lib/airis-relay");
    let cwd = match var("AIRIS_RELAY_CWD", "") {
        cwd if cwd.is_empty() => env::current_dir().map_err(|e| format!("현재 폴더를 알 수 없습니다: {e}"))?,
        cwd => cwd.into(),
    };
    let fcm = push_file("AIRIS_RELAY_FCM_FILE", "/etc/airis-relay/push/fcm-service-account.json");
    let apns = push_file("AIRIS_RELAY_APNS_FILE", "/etc/airis-relay/push/apns.json");
    let push = Push::open(Path::new(&state), fcm.as_deref(), apns.as_deref(), Endpoints::default())
        .map_err(|e| format!("푸시 기기 목록을 열 수 없습니다: {state}: {e}"))?;
    let mut options = Options::new(&state, &cwd);
    options.prompt = prompt;
    options.relay_url = Some(format!("http://{}", listener.local_addr().map_err(|e| e.to_string())?));
    let notifier = push.clone();
    options.finished = Some(Finished(Arc::new(move |ended| notifier.finished(ended))));
    let manager = Manager::open(options, adapters()).map_err(|e| format!("상태 폴더 {state}: {e}"))?;
    let (stop, stopped) = watch::channel(false);
    let router = api::router(Config {
        manager: manager.clone(),
        bind: address,
        apk: var("AIRIS_RELAY_APK", "/var/lib/airis-relay/airis.apk").into(),
        updates: var("AIRIS_UPDATES_DIR", "/root/Airis/Relay/dist/updates").into(),
        vault: var("AIRIS_VAULT", "/root/Airis/Airis-Vault").into(),
        delegate: var("AIRIS_DELEGATE_SOCKET", delegate::DEFAULT_SOCKET).into(),
        stop: stopped,
        models: Sources::new(cwd),
        push,
    });
    eprintln!("airis-relay {address}에서 받습니다. 인증은 없고, 이 주소에 닿는 Tailscale 기기는 서버를 전부 조종할 수 있습니다.");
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

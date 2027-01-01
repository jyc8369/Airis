//! airis-browser: the MCP endpoint for the agent and the WebSocket endpoint for the host.

mod access;
mod app;
mod hub;
mod mcp;
mod package;

use std::collections::HashSet;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Mutex;

use app::AppState;

struct Config {
    bind: SocketAddr,
    host_ips: Vec<IpAddr>,
    extension_dir: Option<PathBuf>,
}

fn config_from_env() -> Result<Config, String> {
    let bind_text = std::env::var("AIRIS_BROWSER_BIND").unwrap_or_else(|_| "127.0.0.1:8790".into());
    let bind: SocketAddr = bind_text
        .trim()
        .parse()
        .map_err(|e| format!("AIRIS_BROWSER_BIND is not a socket address ({bind_text}): {e}"))?;
    access::check_bind(bind)?;
    let mut host_ips = Vec::new();
    if let Ok(list) = std::env::var("AIRIS_BROWSER_HOST_IPS") {
        for item in list.split(',').map(str::trim).filter(|s| !s.is_empty()) {
            host_ips.push(
                item.parse::<IpAddr>()
                    .map_err(|e| format!("AIRIS_BROWSER_HOST_IPS has a bad address ({item}): {e}"))?,
            );
        }
    }
    let extension_dir = std::env::var_os("AIRIS_BROWSER_EXTENSION_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    Ok(Config { bind, host_ips, extension_dir })
}

#[tokio::main]
async fn main() {
    let config = match config_from_env() {
        Ok(config) => config,
        Err(message) => {
            eprintln!("airis-browser: {message}");
            std::process::exit(2);
        }
    };
    let listener = match tokio::net::TcpListener::bind(config.bind).await {
        Ok(listener) => listener,
        Err(e) => {
            eprintln!("airis-browser: cannot bind {}: {e}", config.bind);
            std::process::exit(1);
        }
    };
    eprintln!("airis-browser {} listening on {}", env!("CARGO_PKG_VERSION"), config.bind);
    let state = std::sync::Arc::new(AppState {
        bind: config.bind,
        host_ips: config.host_ips,
        extension_dir: config.extension_dir,
        hub: hub::Hub::default(),
        sessions: Mutex::new(HashSet::new()),
    });
    let router = app::router(state);
    let service = router.into_make_service_with_connect_info::<SocketAddr>();
    if let Err(e) = axum::serve(listener, service).await {
        eprintln!("airis-browser: server stopped: {e}");
        std::process::exit(1);
    }
}

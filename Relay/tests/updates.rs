//! Tests the update endpoints (`/v1/updates`, `/v1/updates/{platform}`). Uses only a temporary folder.
use std::net::{IpAddr, SocketAddr};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use airis_relay::adapter::{Command, Done, Event, Handle};
use airis_relay::api::{Config, MAX_DOWNLOADS, router};
use airis_relay::models::Sources;
use airis_relay::push::{Endpoints, Push};
use airis_relay::sessions::{Manager, Options, Starter};
use axum::Router;
use axum::body::{Body, to_bytes};
use axum::extract::ConnectInfo;
use axum::http::{HeaderMap, Request, StatusCode};
use ring::digest::{Context, SHA256};
use serde_json::{Value, json};
use tokio::sync::{mpsc, watch};
use tower::ServiceExt;

const BIND: &str = "127.0.0.1:18788";
const LOOPBACK: [u8; 4] = [127, 0, 0, 1];

fn temp() -> PathBuf {
    static N: AtomicU32 = AtomicU32::new(0);
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("updates-{}-{}", std::process::id(), N.fetch_add(1, Ordering::Relaxed)));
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

fn rig(dir: &Path) -> Router {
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
        vault: dir.join("vault"),
        delegate: dir.join("delegate.sock"),
        stop: stopped,
        models,
        push: Push::open(&dir.join("push"), None, None, Endpoints::default()).unwrap(),
    })
}

/// One request. By default, a GET from loopback.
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

fn sha256_hex(bytes: &[u8]) -> String {
    let mut context = Context::new(&SHA256);
    context.update(bytes);
    context.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn json(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).unwrap()
}

/// Creates the publish folder and `manifest.json`. The file contents are the given bytes.
fn publish(dir: &Path, platform: &str, file: &str, bytes: &[u8], extra: Value) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(file), bytes).unwrap();
    let mut manifest = match std::fs::read(dir.join("manifest.json")) {
        Ok(old) => json(&old),
        Err(_) => json!({}),
    };
    let mut entry = json!({"version": "0.1.2", "size": bytes.len(), "sha256": sha256_hex(bytes)});
    for (k, v) in extra.as_object().unwrap() {
        entry[k] = v.clone();
    }
    manifest[platform] = entry;
    std::fs::write(dir.join("manifest.json"), manifest.to_string()).unwrap();
}

#[tokio::test]
async fn nothing_published_lists_nothing() {
    let dir = temp();
    let router = rig(&dir);
    let (status, headers, body) = get(&router, "/v1/updates").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(json(&body), json!({}));
    assert_eq!(headers["cache-control"], "no-store");
    assert_eq!(get(&router, "/v1/updates/android").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn list_has_only_complete_platforms_with_code_for_android() {
    let dir = temp();
    let router = rig(&dir);
    let apk = vec![7u8; 1000];
    publish(&dir.join("updates"), "android", "android.apk", &apk, json!({"code": 6, "extra": "drop me"}));
    // Drops the windows entry when its file is missing, the macos entry when its size differs, and the android entry without a code.
    let manifest_path = dir.join("updates/manifest.json");
    let mut manifest = json(&std::fs::read(&manifest_path).unwrap());
    manifest["windows"] = json!({"version": "0.1.2", "size": 500, "sha256": "aa"});
    manifest["macos"] = json!({"version": "0.1.2", "size": 10, "sha256": "bb"});
    std::fs::write(dir.join("updates/macos.dmg"), vec![1u8; 11]).unwrap();
    std::fs::write(&manifest_path, manifest.to_string()).unwrap();

    let (status, _, body) = get(&router, "/v1/updates").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(
        json(&body),
        json!({"android": {"version": "0.1.2", "code": 6, "size": 1000, "sha256": sha256_hex(&apk)}})
    );

    // An android entry without a code is not in the list.
    let mut manifest = json(&std::fs::read(&manifest_path).unwrap());
    manifest["android"].as_object_mut().unwrap().remove("code");
    std::fs::write(&manifest_path, manifest.to_string()).unwrap();
    assert_eq!(json(&get(&router, "/v1/updates").await.2), json!({}));
}

#[tokio::test]
async fn download_streams_the_file_with_length_and_type() {
    let dir = temp();
    let router = rig(&dir);
    let big = (0..3 * 1024 * 1024).map(|i| (i % 251) as u8).collect::<Vec<u8>>();
    publish(&dir.join("updates"), "android", "android.apk", &big, json!({"code": 6}));
    publish(&dir.join("updates"), "windows", "windows.exe", b"MZ-test", json!({}));

    let (status, headers, body) = get(&router, "/v1/updates/android").await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "application/octet-stream");
    assert_eq!(headers["content-length"], big.len().to_string());
    assert_eq!(body, big);

    assert_eq!(get(&router, "/v1/updates/windows").await.2, b"MZ-test");
}

#[tokio::test]
async fn unlisted_platforms_and_bad_names_are_not_found() {
    let dir = temp();
    let router = rig(&dir);
    publish(&dir.join("updates"), "android", "android.apk", b"apk", json!({"code": 6}));
    for path in ["/v1/updates/windows", "/v1/updates/macos", "/v1/updates/linux", "/v1/updates/android.apk", "/v1/updates/..%2Fandroid"] {
        assert_eq!(get(&router, path).await.0, StatusCode::NOT_FOUND, "{path}");
    }
}

#[tokio::test]
async fn size_mismatch_hides_the_platform() {
    let dir = temp();
    let router = rig(&dir);
    publish(&dir.join("updates"), "android", "android.apk", b"0123456789", json!({"code": 6}));
    // As during publishing, if only the file changes, that platform is treated as absent.
    std::fs::write(dir.join("updates/android.apk"), b"01234").unwrap();
    assert_eq!(json(&get(&router, "/v1/updates").await.2), json!({}));
    assert_eq!(get(&router, "/v1/updates/android").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn links_and_folders_are_not_served() {
    let dir = temp();
    let router = rig(&dir);
    publish(&dir.join("updates"), "android", "android.apk", b"apk-bytes", json!({"code": 6}));
    let real = dir.join("updates/real.apk");
    std::fs::rename(dir.join("updates/android.apk"), &real).unwrap();
    symlink(&real, dir.join("updates/android.apk")).unwrap();
    assert_eq!(get(&router, "/v1/updates/android").await.0, StatusCode::NOT_FOUND);
    assert_eq!(json(&get(&router, "/v1/updates").await.2), json!({}));

    std::fs::remove_file(dir.join("updates/android.apk")).unwrap();
    std::fs::create_dir(dir.join("updates/android.apk")).unwrap();
    assert_eq!(get(&router, "/v1/updates/android").await.0, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn bad_manifests_list_nothing() {
    let dir = temp();
    let router = rig(&dir);
    std::fs::create_dir_all(dir.join("updates")).unwrap();
    std::fs::write(dir.join("updates/android.apk"), b"apk").unwrap();
    for text in ["not json", "[1,2]", "{\"android\": 3}", "{\"android\": {\"version\": 1}}"] {
        std::fs::write(dir.join("updates/manifest.json"), text).unwrap();
        assert_eq!(json(&get(&router, "/v1/updates").await.2), json!({}), "{text}");
    }
    let huge = format!("{{\"pad\": \"{}\"}}", "x".repeat(70 * 1024));
    std::fs::write(dir.join("updates/manifest.json"), huge).unwrap();
    assert_eq!(json(&get(&router, "/v1/updates").await.2), json!({}));
}

#[tokio::test]
async fn same_access_rules_apply() {
    let dir = temp();
    let router = rig(&dir);
    publish(&dir.join("updates"), "android", "android.apk", b"apk", json!({"code": 6}));
    let public: IpAddr = [203, 0, 113, 5].into();
    for path in ["/v1/updates", "/v1/updates/android"] {
        assert_eq!(send(&router, path, public, &[]).await.0, StatusCode::FORBIDDEN, "{path}");
        let browser = [("origin", "http://evil.example"), ("host", BIND)];
        assert_eq!(send(&router, path, LOOPBACK.into(), &browser).await.0, StatusCode::FORBIDDEN, "{path}");
    }
    let tailscale: IpAddr = [100, 64, 0, 9].into();
    assert_eq!(send(&router, "/v1/updates/android", tailscale, &[]).await.0, StatusCode::OK);
}

#[tokio::test]
async fn downloads_share_the_limit_with_apk() {
    let dir = temp();
    let manager_dir = dir.clone();
    let router = rig(&manager_dir);
    publish(&dir.join("updates"), "android", "android.apk", &vec![3u8; 200_000], json!({"code": 6}));
    let mut open = Vec::new();
    for _ in 0..MAX_DOWNLOADS {
        let response = router
            .clone()
            .oneshot({
                let mut r = Request::builder().method("GET").uri("/v1/updates/android").header("host", BIND).body(Body::empty()).unwrap();
                r.extensions_mut().insert(ConnectInfo(SocketAddr::new(LOOPBACK.into(), 1000)));
                r
            })
            .await
            .unwrap();
        assert_eq!(response.status(), StatusCode::OK);
        open.push(response);
    }
    assert_eq!(get(&router, "/v1/updates/android").await.0, StatusCode::TOO_MANY_REQUESTS);
    drop(open);
    assert_eq!(get(&router, "/v1/updates/android").await.0, StatusCode::OK);
}

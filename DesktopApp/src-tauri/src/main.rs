#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::HashMap;
use std::sync::Mutex;

use airis_core::api::{Api, DEFAULT_SERVER, Error, normalize_server};
use airis_core::contract::{self, Verdict};
use airis_core::{md, sse, usage};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::{AppHandle, Emitter, Manager, State, Url, WebviewUrl, WebviewWindowBuilder};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;

#[cfg(windows)]
const ID: &str = "dev.airis.desktop";

#[derive(Default)]
struct Relay {
    api: Mutex<Option<Api>>,
    stream: Mutex<Option<tauri::async_runtime::JoinHandle<()>>>,
    /// API 계약 버전이 맞지 않는 서버에 묻지 않도록 막는 표. 다시 확인이 맞으면 내린다.
    blocked: Mutex<bool>,
}

const BLOCKED: &str = "서버와 API 버전이 맞지 않아 사용할 수 없습니다.";

#[derive(Serialize, Deserialize)]
struct Config {
    server: String,
}

#[derive(Serialize)]
struct Settings {
    server: String,
}

fn config_path(app: &AppHandle) -> Result<std::path::PathBuf, String> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|_| "설정 폴더를 찾을 수 없습니다.")?;
    Ok(dir.join("config.json"))
}

fn load_server(app: &AppHandle) -> String {
    config_path(app)
        .ok()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<Config>(&b).ok())
        .and_then(|c| normalize_server(&c.server).ok())
        .unwrap_or_else(|| DEFAULT_SERVER.to_string())
}

/// 화면의 요청용. API 버전이 맞지 않는 서버에는 아무것도 보내지 않는다.
fn api(app: &AppHandle) -> Result<Api, String> {
    if *app.state::<Relay>().blocked.lock().unwrap() {
        return Err(BLOCKED.into());
    }
    build_api(app)
}

/// 다시 확인하는 쪽이 쓴다. 막힌 상태에서도 서버를 찾아가야 하기 때문이다.
fn build_api(app: &AppHandle) -> Result<Api, String> {
    let relay = app.state::<Relay>();
    let mut cached = relay.api.lock().unwrap();
    if let Some(api) = cached.as_ref() {
        return Ok(api.clone());
    }
    let server = load_server(app);
    if server.is_empty() {
        return Err("설정에서 서버 주소를 입력해 주세요.".into());
    }
    let api = Api::new(&server).map_err(|e| e.to_string())?;
    *cached = Some(api.clone());
    Ok(api)
}

#[tauri::command]
async fn get_settings(app: AppHandle) -> Settings {
    Settings { server: load_server(&app) }
}

#[tauri::command]
async fn save_settings(app: AppHandle, server: String) -> Result<(), String> {
    let server = normalize_server(&server).map_err(|e| e.to_string())?;
    Api::new(&server).map_err(|e| e.to_string())?;
    let path = config_path(&app)?;
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
        std::fs::write(&path, serde_json::to_vec(&Config { server })?)
    };
    write().map_err(|_| "설정을 저장하지 못했습니다.")?;
    *app.state::<Relay>().api.lock().unwrap() = None;
    // 주소가 바뀌었으니 다시 확인하기 전까지 옛 판정을 믿지 않는다.
    *app.state::<Relay>().blocked.lock().unwrap() = false;
    Ok(())
}

/// 이벤트 스트림을 (다시) 시작한다. `epoch`로 화면이 옛 스트림의 알림을 가려낸다.
#[tauri::command]
async fn connect(app: AppHandle, relay: State<'_, Relay>, epoch: u64) -> Result<(), String> {
    let mut stream = relay.stream.lock().unwrap();
    if let Some(old) = stream.take() {
        old.abort();
    }
    let api = build_api(&app)?;
    let handle = app.clone();
    *stream = Some(tauri::async_runtime::spawn(async move {
        let mut titles: HashMap<u64, String> = HashMap::new();
        // 목록은 API 버전을 확인한 뒤에만 읽는다.
        if matches!(contract::verify(&api).await, Ok(Verdict::Match)) {
            if let Ok(Value::Array(list)) = api.list().await {
                for info in &list {
                    remember(&mut titles, info);
                }
            }
        }
        sse::run(api, sse::Timing::default(), move |signal| {
            let payload = match signal {
                sse::Signal::Connected => {
                    *handle.state::<Relay>().blocked.lock().unwrap() = false;
                    json!({"epoch": epoch, "state": "connected"})
                }
                sse::Signal::Offline => json!({"epoch": epoch, "state": "offline"}),
                sse::Signal::Unauthorized => json!({"epoch": epoch, "state": "unauthorized"}),
                sse::Signal::Mismatch { server, side } => {
                    *handle.state::<Relay>().blocked.lock().unwrap() = true;
                    json!({
                        "epoch": epoch,
                        "state": "mismatch",
                        "server": server,
                        "side": side,
                        "app": contract::API_VERSION,
                    })
                }
                sse::Signal::Event(event) => {
                    match event["type"].as_str() {
                        Some("changed") => remember(&mut titles, &event["info"]),
                        Some("done") => notify(&handle, &titles, &event),
                        _ => {}
                    }
                    json!({"epoch": epoch, "event": event})
                }
            };
            let _ = handle.emit_to("main", "relay", payload);
        })
        .await;
    }));
    Ok(())
}

fn remember(titles: &mut HashMap<u64, String>, info: &Value) {
    if let (Some(id), Some(title)) = (info["id"].as_u64(), info["title"].as_str()) {
        titles.insert(id, title.to_string());
    }
}

fn notify(app: &AppHandle, titles: &HashMap<u64, String>, event: &Value) {
    let done = &event["done"];
    if done["stopped"] == true {
        return;
    }
    let focused = app
        .get_webview_window("main")
        .is_some_and(|w| w.is_focused().unwrap_or(false) && !w.is_minimized().unwrap_or(false));
    if focused {
        return;
    }
    let title = event["id"]
        .as_u64()
        .and_then(|id| titles.get(&id))
        .filter(|t| !t.is_empty())
        .map_or("Airis", String::as_str);
    let text = if done["ok"] == true {
        done["text"].as_str().unwrap_or("")
    } else {
        done["error"].as_str().unwrap_or("작업에 실패했습니다.")
    };
    let body: String = text.chars().take(120).collect();
    let body = if body.trim().is_empty() {
        "답이 끝났습니다.".to_string()
    } else {
        body
    };
    let _ = app.notification().builder().title(title).body(body).show();
}

fn text(result: Result<Value, Error>) -> Result<Value, String> {
    result.map_err(|e| e.to_string())
}

#[tauri::command]
async fn list_conversations(app: AppHandle) -> Result<Value, String> {
    text(api(&app)?.list().await)
}

#[tauri::command]
async fn list_models(app: AppHandle) -> Result<Value, String> {
    text(api(&app)?.models().await)
}

#[tauri::command]
async fn create_conversation(
    app: AppHandle,
    engine: String,
    model: Option<String>,
    effort: Option<String>,
) -> Result<Value, String> {
    text(
        api(&app)?
            .create(&engine, model.as_deref(), effort.as_deref())
            .await,
    )
}

#[tauri::command]
async fn get_conversation(app: AppHandle, id: u64) -> Result<Value, String> {
    text(api(&app)?.history(id).await)
}

#[tauri::command]
async fn send_message(app: AppHandle, id: u64, message: String) -> Result<Value, String> {
    text(api(&app)?.send(id, &message).await)
}

#[tauri::command]
async fn interrupt(app: AppHandle, id: u64) -> Result<Value, String> {
    text(api(&app)?.interrupt(id).await)
}

#[tauri::command]
async fn switch_engine(
    app: AppHandle,
    id: u64,
    engine: String,
    model: Option<String>,
    effort: Option<String>,
) -> Result<Value, String> {
    text(
        api(&app)?
            .switch(id, &engine, model.as_deref(), effort.as_deref())
            .await,
    )
}

#[tauri::command]
async fn delete_conversation(app: AppHandle, id: u64) -> Result<Value, String> {
    text(api(&app)?.delete(id).await)
}

/// 구독 사용량. 화면에 바로 그릴 결과로 돌려준다.
#[tauri::command]
async fn usage(app: AppHandle, refresh: bool) -> Result<usage::View, String> {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64);
    let result = api(&app)?.usage(refresh).await;
    Ok(usage::view(result, now))
}

#[tauri::command]
async fn markdown(source: String) -> Vec<md::Node> {
    md::parse(&source)
}

#[tauri::command]
async fn open_link(app: AppHandle, url: String) -> Result<(), String> {
    let parsed = Url::parse(&url).map_err(|_| "열 수 없는 주소입니다.")?;
    if !matches!(parsed.scheme(), "http" | "https" | "mailto") {
        return Err("열 수 없는 주소입니다.".into());
    }
    app.opener()
        .open_url(parsed.as_str(), None::<&str>)
        .map_err(|_| "주소를 열지 못했습니다.".to_string())
}

/// 설치하지 않은 exe도 알림이 뜨도록 알림에 쓰는 앱 ID를 현재 사용자에 등록한다.
#[cfg(windows)]
fn register_notification_id() {
    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    if let Ok((key, _)) = hkcu.create_subkey(format!(r"Software\Classes\AppUserModelId\{ID}")) {
        let _ = key.set_value("DisplayName", &"Airis");
    }
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_opener::init())
        .manage(Relay::default())
        .setup(|app| {
            #[cfg(windows)]
            register_notification_id();
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Airis")
                .inner_size(1100.0, 760.0)
                .min_inner_size(640.0, 440.0)
                .theme(Some(tauri::Theme::Dark))
                .background_color(tauri::window::Color(10, 10, 11, 255))
                // 앱 화면 밖으로는 이동하지 않는다.
                .on_navigation(|url| url.scheme() == "tauri" || url.host_str() == Some("tauri.localhost"))
                .build()?;
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_settings,
            save_settings,
            connect,
            list_conversations,
            list_models,
            create_conversation,
            get_conversation,
            send_message,
            interrupt,
            switch_engine,
            delete_conversation,
            usage,
            markdown,
            open_link,
        ])
        .run(tauri::generate_context!())
        .expect("Airis를 시작할 수 없습니다");
}

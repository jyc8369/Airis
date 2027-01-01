#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::HashMap;
use std::sync::Mutex;

use std::path::{Path, PathBuf};

use airis_core::api::{Api, DEFAULT_SERVER, Error, Turn, normalize_server};
use airis_core::attachments;
use airis_core::contract::{self, Verdict};
use airis_core::{md, sse, usage};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tauri::ipc::{InvokeBody, Request, Response};
use tauri::{AppHandle, DragDropEvent, Emitter, Manager, State, Url, WebviewUrl, WebviewWindowBuilder, WindowEvent};
use tauri_plugin_notification::NotificationExt;
use tauri_plugin_opener::OpenerExt;

mod browser;
mod docs;
mod update;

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
pub(crate) fn api(app: &AppHandle) -> Result<Api, String> {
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
    let server_saved = server.clone();
    let write = || -> std::io::Result<()> {
        std::fs::create_dir_all(path.parent().unwrap_or(&path))?;
        std::fs::write(&path, serde_json::to_vec(&Config { server })?)
    };
    write().map_err(|_| "설정을 저장하지 못했습니다.")?;
    browser::sync(&app, &server_saved);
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
async fn send_message(
    app: AppHandle,
    id: u64,
    message: String,
    attachments: Option<Vec<String>>,
) -> Result<Value, String> {
    text(api(&app)?.send(id, &message, &attachments.unwrap_or_default()).await)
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
async fn rename_conversation(app: AppHandle, id: u64, title: String) -> Result<Value, String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("이름을 입력해 주세요.".into());
    }
    text(api(&app)?.update(id, Some(title), None).await)
}

#[tauri::command]
async fn set_archived(app: AppHandle, id: u64, archived: bool) -> Result<Value, String> {
    text(api(&app)?.update(id, None, Some(archived)).await)
}

#[tauri::command]
async fn compact_conversation(app: AppHandle, id: u64) -> Result<Value, String> {
    text(api(&app)?.compact(id).await)
}

/// 분기. 새 대화 JSON을 돌려준다. 첫 메시지는 화면이 따로 보낸다.
#[tauri::command]
async fn fork_conversation(app: AppHandle, id: u64, title: Option<String>) -> Result<Value, String> {
    text(api(&app)?.fork(id, title.as_deref()).await)
}

/// 곁질문. 답 글만 돌려주고, 대화 기록에는 남기지 않는다.
#[tauri::command]
async fn ask_btw(app: AppHandle, id: u64, text: String, history: Vec<Turn>) -> Result<String, String> {
    let question = text.trim();
    if question.is_empty() {
        return Err("질문을 입력해 주세요.".into());
    }
    api(&app)?.btw(id, question, &history).await.map_err(|e| e.to_string())
}

/// 올린 결과 한 개. 실패한 파일은 `error`만 채운다.
#[derive(Serialize)]
struct Uploaded {
    name: String,
    size: u64,
    id: Option<String>,
    error: Option<String>,
}

fn failed(name: String, size: u64, message: String) -> Uploaded {
    Uploaded { name, size, id: None, error: Some(message) }
}

/// 끌어다 놓은 파일 경로를 읽어 올린다. 폴더와 한도를 넘는 파일은 올리지 않는다.
#[tauri::command]
async fn upload_paths(app: AppHandle, paths: Vec<String>) -> Result<Vec<Uploaded>, String> {
    if let Some(message) = attachments::count_problem(paths.len()) {
        return Err(message);
    }
    let api = api(&app)?;
    let mut out = Vec::with_capacity(paths.len());
    for raw in paths {
        let path = PathBuf::from(&raw);
        let name = path.file_name().map_or_else(|| "파일".to_string(), |n| n.to_string_lossy().into_owned());
        let meta = match std::fs::metadata(&path) {
            Ok(meta) if meta.is_file() => meta,
            _ => {
                out.push(failed(name, 0, "파일만 보낼 수 있습니다.".into()));
                continue;
            }
        };
        let size = meta.len();
        if let Some(message) = attachments::size_problem(size) {
            out.push(failed(name, size, message));
            continue;
        }
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(_) => {
                out.push(failed(name, size, "파일을 읽지 못했습니다.".into()));
                continue;
            }
        };
        out.push(match api.upload(&name, bytes).await {
            Ok(value) => Uploaded {
                name,
                size,
                id: value["id"].as_str().map(str::to_string),
                error: None,
            },
            Err(e) => failed(name, size, e.to_string()),
        });
    }
    Ok(out)
}

/// 파일 선택 창이 준 내용을 올린다. 이름은 `x-file-name` 헤더에 퍼센트 인코딩으로 온다.
#[tauri::command]
async fn upload_bytes(app: AppHandle, request: Request<'_>) -> Result<Uploaded, String> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("파일 내용을 읽지 못했습니다.".into());
    };
    let raw = request
        .headers()
        .get("x-file-name")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("");
    let name = attachments::sanitize_name(&attachments::percent_decode(raw).unwrap_or_default());
    let size = bytes.len() as u64;
    if let Some(message) = attachments::size_problem(size) {
        return Ok(failed(name, size, message));
    }
    let value = api(&app)?.upload(&name, bytes.clone()).await.map_err(|e| e.to_string())?;
    Ok(Uploaded {
        name,
        size,
        id: value["id"].as_str().map(str::to_string),
        error: None,
    })
}

/// 첨부 내용을 화면에 보일 이미지용으로 돌려준다(JSON이 아닌 원본 바이트).
#[tauri::command]
async fn attachment_bytes(app: AppHandle, id: String) -> Result<Response, String> {
    let bytes = api(&app)?.download(&id).await.map_err(|e| e.to_string())?;
    Ok(Response::new(bytes))
}

/// 받은 파일의 저장 폴더: 내 다운로드 폴더 아래 Airis.
fn save_dir(app: &AppHandle) -> Result<PathBuf, String> {
    // 리눅스처럼 다운로드 폴더 설정이 없으면 홈 아래 Downloads를 쓴다.
    let downloads = app
        .path()
        .download_dir()
        .or_else(|_| app.path().home_dir().map(|h| h.join("Downloads")))
        .map_err(|_| "다운로드 폴더를 찾을 수 없습니다.")?;
    Ok(downloads.join("Airis"))
}

#[derive(Serialize)]
struct Saved {
    path: String,
    openable: bool,
}

/// 첨부를 받아 다운로드 폴더에 새 파일로 저장한다. 이름은 다듬고, 덮어쓰지 않는다.
#[tauri::command]
async fn save_attachment(app: AppHandle, id: String, name: String) -> Result<Saved, String> {
    let bytes = api(&app)?.download(&id).await.map_err(|e| e.to_string())?;
    let dir = save_dir(&app)?;
    std::fs::create_dir_all(&dir).map_err(|_| "저장 폴더를 만들지 못했습니다.")?;
    let file = attachments::sanitize_name(&name);
    let path = attachments::unique_path(&dir, &file);
    attachments::write_new(&path, &bytes).map_err(|_| "파일을 저장하지 못했습니다.")?;
    Ok(Saved {
        path: path.to_string_lossy().into_owned(),
        openable: attachments::is_openable(&file),
    })
}

/// 저장 폴더 안의 파일만 연다(또는 폴더에서 보여 준다). 안전한 확장자가 아니면 열지 않는다.
#[tauri::command]
async fn open_saved(app: AppHandle, path: String, reveal: bool) -> Result<(), String> {
    let root = save_dir(&app)?
        .canonicalize()
        .map_err(|_| "저장 폴더를 찾을 수 없습니다.")?;
    let target = Path::new(&path)
        .canonicalize()
        .map_err(|_| "파일을 찾을 수 없습니다.")?;
    if !target.starts_with(&root) || !target.is_file() {
        return Err("저장 폴더의 파일만 열 수 있습니다.".into());
    }
    let name = target.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
    if reveal {
        app.opener()
            .reveal_item_in_dir(&target)
            .map_err(|_| "폴더를 열지 못했습니다.".to_string())
    } else if attachments::is_openable(&name) {
        app.opener()
            .open_path(target.to_string_lossy(), None::<&str>)
            .map_err(|_| "파일을 열지 못했습니다.".to_string())
    } else {
        Err("이 종류의 파일은 앱에서 열지 않습니다. 폴더에서 확인해 주세요.".into())
    }
}

/// 업데이트 상태 (설정 화면과 띠가 읽는다).
#[tauri::command]
async fn update_status(app: AppHandle) -> update::Status {
    update::current(&app)
}

/// 업데이트 확인. `force`가 아니면 마지막 확인 뒤 한 시간이 지났을 때만 서버에 묻는다.
#[tauri::command]
async fn check_update(app: AppHandle, force: bool) -> update::Status {
    update::check(app.clone(), force, false).await
}

/// 받아 둔 새 버전으로 바꾸고 다시 시작한다.
#[tauri::command]
async fn apply_update(app: AppHandle) -> Result<(), String> {
    update::apply_now(&app).await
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
        .manage(update::Updates::default())
        // 파일을 창 위에 끌어다 놓으면 화면에 알린다. 실제 읽기는 Rust가 한다.
        .on_window_event(|window, event| {
            if let WindowEvent::DragDrop(drop) = event {
                match drop {
                    DragDropEvent::Drop { paths, .. } => {
                        let _ = window.emit("drop-state", false);
                        let list: Vec<String> = paths.iter().map(|p| p.to_string_lossy().into_owned()).collect();
                        let _ = window.emit("files-dropped", list);
                    }
                    DragDropEvent::Leave => {
                        let _ = window.emit("drop-state", false);
                    }
                    _ => {
                        let _ = window.emit("drop-state", true);
                    }
                }
            }
        })
        .setup(|app| {
            #[cfg(windows)]
            register_notification_id();
            let server = load_server(app.handle());
            browser::sync(app.handle(), &server);
            // 시작 때 업데이트를 확인한다(Windows, macOS). 실패해도 앱은 계속 뜬다.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                update::startup(&handle);
                let _ = update::check(handle.clone(), true, true).await;
            });
            WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Airis")
                .inner_size(1100.0, 760.0)
                .min_inner_size(640.0, 440.0)
                .theme(Some(tauri::Theme::Dark))
                .background_color(tauri::window::Color(25, 25, 25, 255))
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
            rename_conversation,
            set_archived,
            compact_conversation,
            fork_conversation,
            ask_btw,
            upload_paths,
            upload_bytes,
            attachment_bytes,
            save_attachment,
            open_saved,
            update_status,
            check_update,
            apply_update,
            docs::docs_status,
            docs::docs_sync,
            docs::docs_list,
            docs::docs_note,
            docs::docs_resolve,
            docs::docs_image,
            docs::docs_graph,
        ])
        .run(tauri::generate_context!())
        .expect("Airis를 시작할 수 없습니다");
}

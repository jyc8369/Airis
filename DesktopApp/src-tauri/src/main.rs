#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::collections::HashMap;
use std::sync::Mutex;

use std::path::{Path, PathBuf};

use airis_core::api::{Api, DEFAULT_SERVER, Error, Turn, normalize_server};
use airis_core::attachments;
use airis_core::contract::{self, Verdict};
use airis_core::{agents, dashboard, md, sse, usage};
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
    /// Table that blocks asking the user when the server's API contract version does not match. Lowered once a recheck matches.
    blocked: Mutex<bool>,
}

const BLOCKED: &str = "The server and app API versions do not match, so this app cannot be used.";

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
        .map_err(|_| "Can't find the settings folder.")?;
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

/// For requests from the screen. Nothing is sent to a server whose API version does not match.
pub(crate) fn api(app: &AppHandle) -> Result<Api, String> {
    if *app.state::<Relay>().blocked.lock().unwrap() {
        return Err(BLOCKED.into());
    }
    build_api(app)
}

/// Used by the recheck path, since it must still reach the server while blocked.
fn build_api(app: &AppHandle) -> Result<Api, String> {
    let relay = app.state::<Relay>();
    let mut cached = relay.api.lock().unwrap();
    if let Some(api) = cached.as_ref() {
        return Ok(api.clone());
    }
    let server = load_server(app);
    if server.is_empty() {
        return Err("Enter the server address in Settings.".into());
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
    write().map_err(|_| "Couldn't save settings.")?;
    browser::sync(&app, &server_saved);
    *app.state::<Relay>().api.lock().unwrap() = None;
    // The address changed, so do not trust the old verdict until it is checked again.
    *app.state::<Relay>().blocked.lock().unwrap() = false;
    Ok(())
}

/// Starts (or restarts) the event stream. `epoch` lets the screen ignore notifications from the old stream.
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
        // The list is read only after the API version has been checked.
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
        done["error"].as_str().unwrap_or("The task failed.")
    };
    let body: String = text.chars().take(120).collect();
    let body = if body.trim().is_empty() {
        "The answer is ready.".to_string()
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
async fn work_detail(app: AppHandle, id: u64, item: String) -> Result<Value, String> {
    text(api(&app)?.work(id, &item).await)
}

#[tauri::command]
async fn send_message(
    app: AppHandle,
    id: u64,
    message: String,
    attachments: Option<Vec<String>>,
    queue: Option<bool>,
) -> Result<Value, String> {
    text(
        api(&app)?
            .send_queued(id, &message, &attachments.unwrap_or_default(), queue.unwrap_or(false))
            .await,
    )
}

/// Removes one held message from the conversation's queue.
#[tauri::command]
async fn delete_queued(app: AppHandle, id: u64, qid: String) -> Result<Value, String> {
    text(api(&app)?.queue_delete(id, &qid).await)
}

/// Sends one held message now (into the running reply if one runs) and resumes a paused queue.
#[tauri::command]
async fn send_queued(app: AppHandle, id: u64, qid: String) -> Result<Value, String> {
    text(api(&app)?.queue_send(id, &qid).await)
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

/// Delegate jobs for the Agents tab. Returns the result the board draws directly.
#[tauri::command]
async fn agent_jobs(app: AppHandle) -> Result<agents::View, String> {
    let result = api(&app)?.agents().await;
    Ok(agents::view(result))
}

/// Dashboard tab: the summaries, one dashboard, and the owner's arranging and deleting of blocks.
#[tauri::command]
async fn dashboards(app: AppHandle) -> Result<dashboard::View, String> {
    Ok(dashboard::view(api(&app)?.dashboards().await))
}

#[tauri::command]
async fn dashboard_get(app: AppHandle, id: String) -> Result<dashboard::View, String> {
    Ok(dashboard::view(api(&app)?.dashboard(&id).await))
}

#[tauri::command]
async fn dashboard_layout(app: AppHandle, id: String, block: String, layout: dashboard::Layout) -> Result<(), String> {
    api(&app)?.dashboard_layout(&id, &block, &layout).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn dashboard_delete_block(app: AppHandle, id: String, block: String) -> Result<(), String> {
    api(&app)?.dashboard_delete_block(&id, &block).await.map_err(|e| e.to_string())
}

/// Subscription usage. Returns the result the screen draws directly.
#[tauri::command]
async fn usage(app: AppHandle, refresh: bool) -> Result<usage::View, String> {
    let result = api(&app)?.usage(refresh).await;
    Ok(usage::view(result))
}

#[tauri::command]
async fn rename_conversation(app: AppHandle, id: u64, title: String) -> Result<Value, String> {
    let title = title.trim();
    if title.is_empty() {
        return Err("Enter a name.".into());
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

/// Fork. Returns the new conversation JSON. The first message is sent separately by the screen.
#[tauri::command]
async fn fork_conversation(app: AppHandle, id: u64, title: Option<String>) -> Result<Value, String> {
    text(api(&app)?.fork(id, title.as_deref()).await)
}

/// Side question. Returns only the answer text and does not keep it in the conversation history.
#[tauri::command]
async fn ask_btw(app: AppHandle, id: u64, text: String, history: Vec<Turn>) -> Result<String, String> {
    let question = text.trim();
    if question.is_empty() {
        return Err("Enter a question.".into());
    }
    api(&app)?.btw(id, question, &history).await.map_err(|e| e.to_string())
}

/// One uploaded result. A failed file fills in only `error`.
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

/// Reads the file paths that were dropped in and uploads them. Folders and files over the limit are not uploaded.
#[tauri::command]
async fn upload_paths(app: AppHandle, paths: Vec<String>) -> Result<Vec<Uploaded>, String> {
    if let Some(message) = attachments::count_problem(paths.len()) {
        return Err(message);
    }
    let api = api(&app)?;
    let mut out = Vec::with_capacity(paths.len());
    for raw in paths {
        let path = PathBuf::from(&raw);
        let name = path.file_name().map_or_else(|| "file".to_string(), |n| n.to_string_lossy().into_owned());
        let meta = match std::fs::metadata(&path) {
            Ok(meta) if meta.is_file() => meta,
            _ => {
                out.push(failed(name, 0, "Only files can be sent.".into()));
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
                out.push(failed(name, size, "Couldn't read the file.".into()));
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

/// Uploads the content given by the file picker. The name comes in the `x-file-name` header, percent-encoded.
#[tauri::command]
async fn upload_bytes(app: AppHandle, request: Request<'_>) -> Result<Uploaded, String> {
    let InvokeBody::Raw(bytes) = request.body() else {
        return Err("Couldn't read the file contents.".into());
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

/// Returns attachment content for showing as an image on screen (the original bytes, not JSON).
#[tauri::command]
async fn attachment_bytes(app: AppHandle, id: String) -> Result<Response, String> {
    let bytes = api(&app)?.download(&id).await.map_err(|e| e.to_string())?;
    Ok(Response::new(bytes))
}

/// Save folder for received files: Airis under the user's Downloads folder.
fn save_dir(app: &AppHandle) -> Result<PathBuf, String> {
    // On Linux and similar systems with no Downloads setting, use Downloads under the home folder.
    let downloads = app
        .path()
        .download_dir()
        .or_else(|_| app.path().home_dir().map(|h| h.join("Downloads")))
        .map_err(|_| "Can't find the Downloads folder.")?;
    Ok(downloads.join("Airis"))
}

#[derive(Serialize)]
struct Saved {
    path: String,
    openable: bool,
}

/// Saves an attachment as a new file in the Downloads folder. The name is cleaned up, and existing files are not overwritten.
#[tauri::command]
async fn save_attachment(app: AppHandle, id: String, name: String) -> Result<Saved, String> {
    let bytes = api(&app)?.download(&id).await.map_err(|e| e.to_string())?;
    let dir = save_dir(&app)?;
    std::fs::create_dir_all(&dir).map_err(|_| "Couldn't create the save folder.")?;
    let file = attachments::sanitize_name(&name);
    let path = attachments::unique_path(&dir, &file);
    attachments::write_new(&path, &bytes).map_err(|_| "Couldn't save the file.")?;
    Ok(Saved {
        path: path.to_string_lossy().into_owned(),
        openable: attachments::is_openable(&file),
    })
}

/// Only opens (or shows in its folder) files inside the save folder. Files without a safe extension are not opened.
#[tauri::command]
async fn open_saved(app: AppHandle, path: String, reveal: bool) -> Result<(), String> {
    let root = save_dir(&app)?
        .canonicalize()
        .map_err(|_| "Can't find the save folder.")?;
    let target = Path::new(&path)
        .canonicalize()
        .map_err(|_| "File not found.")?;
    if !target.starts_with(&root) || !target.is_file() {
        return Err("Only files in the save folder can be opened.".into());
    }
    let name = target.file_name().map_or(String::new(), |n| n.to_string_lossy().into_owned());
    if reveal {
        app.opener()
            .reveal_item_in_dir(&target)
            .map_err(|_| "Couldn't open the folder.".to_string())
    } else if attachments::is_openable(&name) {
        app.opener()
            .open_path(target.to_string_lossy(), None::<&str>)
            .map_err(|_| "Couldn't open the file.".to_string())
    } else {
        Err("The app does not open this kind of file. Check it in the folder.".into())
    }
}

/// Update state (read by the settings screen and the banner).
#[tauri::command]
async fn update_status(app: AppHandle) -> update::Status {
    update::current(&app)
}

/// Update check. Unless `force` is set, it asks the server only when an hour has passed since the last check.
#[tauri::command]
async fn check_update(app: AppHandle, force: bool) -> update::Status {
    update::check(app.clone(), force, false).await
}

/// Switches to the new version that was downloaded and restarts.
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
    let parsed = Url::parse(&url).map_err(|_| "This address can't be opened.")?;
    if !matches!(parsed.scheme(), "http" | "https" | "mailto") {
        return Err("This address can't be opened.".into());
    }
    app.opener()
        .open_url(parsed.as_str(), None::<&str>)
        .map_err(|_| "Couldn't open the address.".to_string())
}

/// Which title bar the screen draws: "windows" (a bar in the screen with the window buttons), "macos" (a bar in the screen,
/// the native traffic lights stay on the left), or "native" (the OS title bar). Debug builds on other systems can imitate the
/// first two with AIRIS_TITLEBAR (the e2e test uses it).
fn titlebar_kind() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(debug_assertions) {
        match std::env::var("AIRIS_TITLEBAR").as_deref() {
            Ok("windows") => "windows",
            Ok("macos") => "macos",
            _ => "native",
        }
    } else {
        "native"
    }
}

/// The screen asks once at startup. "native" means it draws no bar.
#[tauri::command]
async fn titlebar() -> &'static str {
    titlebar_kind()
}

/// `maximized` picks the restore icon. `fullscreen` is for macOS, where the traffic lights are hidden and need no left padding.
#[derive(Serialize, Clone)]
struct WindowState {
    maximized: bool,
    fullscreen: bool,
}

impl WindowState {
    fn of(window: &tauri::Window) -> Self {
        Self {
            maximized: window.is_maximized().unwrap_or(false),
            fullscreen: window.is_fullscreen().unwrap_or(false),
        }
    }
}

#[tauri::command]
async fn window_state(window: tauri::Window) -> WindowState {
    WindowState::of(&window)
}

/// Title bar buttons. Each acts on the window that sent the request.
#[tauri::command]
async fn window_minimize(window: tauri::Window) -> Result<(), String> {
    window
        .minimize()
        .map_err(|_| "Couldn't minimize the window.".to_string())
}

#[tauri::command]
async fn window_toggle_maximize(window: tauri::Window) -> Result<(), String> {
    let maximized = window
        .is_maximized()
        .map_err(|_| "Couldn't change the window size.".to_string())?;
    let result = if maximized {
        window.unmaximize()
    } else {
        window.maximize()
    };
    result.map_err(|_| "Couldn't change the window size.".to_string())
}

/// Same as the OS close button: the close request runs as usual, so closing behaves the same.
#[tauri::command]
async fn window_close(window: tauri::Window) -> Result<(), String> {
    window
        .close()
        .map_err(|_| "Couldn't close the window.".to_string())
}

/// Registers the app ID used for notifications under the current user, so notifications show even for an exe that is not installed.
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
        // When a file is dropped on the window, show it on screen. The actual reading is done by Rust.
        .on_window_event(|window, event| {
            // The maximize button's icon and the macOS padding follow the window size (also for Win+arrow and double-click).
            if let WindowEvent::Resized(_) = event {
                let _ = window.emit("window-state", WindowState::of(window));
            }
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
            // Checks for updates at startup (Windows, macOS). The app keeps running even if this fails.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                update::startup(&handle);
                let _ = update::check(handle.clone(), true, true).await;
            });
            let kind = titlebar_kind();
            let mut window = WebviewWindowBuilder::new(app, "main", WebviewUrl::App("index.html".into()))
                .title("Airis")
                .inner_size(1100.0, 760.0)
                .min_inner_size(640.0, 440.0)
                .theme(Some(tauri::Theme::Dark))
                .background_color(tauri::window::Color(25, 25, 25, 255))
                // Never moves the app outside the screen.
                .on_navigation(|url| url.scheme() == "tauri" || url.host_str() == Some("tauri.localhost"))
                // The shadow stays on. For an undecorated window, tao keeps it and the window can still be resized from its edges.
                .shadow(true);
            // The screen draws the bar on Windows. On macOS the native traffic lights stay, so the window keeps its decorations.
            if kind == "windows" || (kind == "macos" && !cfg!(target_os = "macos")) {
                window = window.decorations(false);
            }
            #[cfg(target_os = "macos")]
            {
                if kind == "macos" {
                    window = window
                        .title_bar_style(tauri::TitleBarStyle::Overlay)
                        .hidden_title(true);
                }
            }
            window.build()?;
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
            work_detail,
            send_message,
            delete_queued,
            send_queued,
            interrupt,
            switch_engine,
            delete_conversation,
            usage,
            agent_jobs,
            dashboards,
            dashboard_get,
            dashboard_layout,
            dashboard_delete_block,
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
            titlebar,
            window_state,
            window_minimize,
            window_toggle_maximize,
            window_close,
            docs::docs_status,
            docs::docs_sync,
            docs::docs_list,
            docs::docs_note,
            docs::docs_resolve,
            docs::docs_image,
            docs::docs_graph,
        ])
        .run(tauri::generate_context!())
        .expect("Can't start Airis");
}

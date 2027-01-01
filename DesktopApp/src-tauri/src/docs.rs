//! 문서 화면의 명령. 볼트 복사본은 앱 데이터 폴더의 `docs`에 둔다. 동기화는 받은 것을 모두 임시 자리에 둔 뒤
//! 한꺼번에 옮기므로, 중간에 실패해도 옛 저장본이 그대로 읽힌다.
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use airis_core::api::Error as ApiError;
use airis_core::docs::{self as d, Block, DocGraph, Entry, Listing, Shortcuts, State, Store};
use serde::Serialize;
use tauri::ipc::Response;
use tauri::{AppHandle, Manager};

use crate::api;

/// 그림 한 개의 상한. 넘으면 받지 않는다.
const MAX_IMAGE_BYTES: u64 = 32 * 1024 * 1024;

/// 동기화는 한 번에 하나만 돈다.
static SYNCING: AtomicBool = AtomicBool::new(false);

fn store(app: &AppHandle) -> Result<Store, String> {
    let dir = app
        .path()
        .app_data_dir()
        .map_err(|_| "앱 데이터 폴더를 찾을 수 없습니다.".to_string())?;
    Ok(Store::new(dir.join("docs")))
}

fn now() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn api_message(e: ApiError) -> String {
    match e {
        ApiError::Missing => "서버가 문서 기능을 지원하지 않습니다.".to_string(),
        other => other.to_string(),
    }
}

fn saved(store: &Store) -> State {
    store.load_state().unwrap_or_default()
}

#[derive(Serialize)]
pub struct SyncReport {
    downloaded: usize,
    unchanged: usize,
    removed: usize,
    skipped: usize,
    synced_at: i64,
}

/// 서버 목록과 맞춘다. 실패하면 저장본은 그대로 남는다.
#[tauri::command]
pub async fn docs_sync(app: AppHandle) -> Result<SyncReport, String> {
    if SYNCING.swap(true, Ordering::SeqCst) {
        return Err("문서를 이미 받는 중입니다.".into());
    }
    let result = sync(&app).await;
    SYNCING.store(false, Ordering::SeqCst);
    result
}

async fn sync(app: &AppHandle) -> Result<SyncReport, String> {
    let store = store(app)?;
    let api = api(app)?;
    let manifest = api.docs_manifest().await.map_err(api_message)?;
    let previous = saved(&store);
    let plan = d::plan_sync(&previous.files, &manifest.files, |p| store.has(p));

    // 1단계: 받아서 임시 자리에 둔다. 하나라도 실패하면 아무것도 바꾸지 않는다.
    let mut staged = Vec::with_capacity(plan.fetch.len());
    for (i, entry) in plan.fetch.iter().enumerate() {
        let bytes = match api.docs_file(&entry.path).await {
            Ok(bytes) => bytes,
            Err(e) => {
                store.remove_staging();
                return Err(api_message(e));
            }
        };
        if d::sha256_hex(&bytes) != entry.hash {
            store.remove_staging();
            return Err(format!("받은 파일이 목록과 다릅니다: {}", entry.path));
        }
        staged.push(store.stage(i, &bytes).map_err(|_| "임시 파일을 쓰지 못했습니다.".to_string())?);
    }

    // 2단계: 옮긴다. 이름 바꾸기라 각 파일은 옛 것이거나 새 것이다.
    for (entry, path) in plan.fetch.iter().zip(&staged) {
        store
            .commit(path, &entry.path)
            .map_err(|_| "문서를 저장하지 못했습니다.".to_string())?;
    }
    for path in &plan.remove {
        store.delete(path).map_err(|_| "지운 문서를 정리하지 못했습니다.".to_string())?;
    }
    let synced_at = now();
    store
        .save_state(&State { synced_at, revision: manifest.revision.clone(), files: plan.safe.clone() })
        .map_err(|_| "문서 목록을 저장하지 못했습니다.".to_string())?;
    store.remove_staging();
    Ok(SyncReport {
        downloaded: plan.fetch.len(),
        unchanged: plan.unchanged,
        removed: plan.remove.len(),
        skipped: plan.skipped,
        synced_at,
    })
}

#[derive(Serialize)]
pub struct Status {
    synced_at: i64,
    revision: String,
    files: usize,
}

/// 저장본의 상태. 받은 적이 없으면 0과 빈 값이다.
#[tauri::command]
pub fn docs_status(app: AppHandle) -> Result<Status, String> {
    let state = saved(&store(&app)?);
    Ok(Status { synced_at: state.synced_at, revision: state.revision, files: state.files.len() })
}

#[derive(Serialize)]
pub struct ListView {
    listing: Listing,
    shortcuts: Option<Shortcuts>,
}

/// 폴더 하나의 목록. 볼트 루트에서는 바로가기도 함께 준다.
#[tauri::command]
pub fn docs_list(app: AppHandle, folder: String) -> Result<ListView, String> {
    let state = saved(&store(&app)?);
    if !folder.is_empty() && !d::is_safe(&format!("{folder}/x.md")) {
        return Err("폴더 경로가 올바르지 않습니다.".into());
    }
    Ok(ListView {
        listing: d::list_folder(&state.files, &folder),
        shortcuts: folder.is_empty().then(|| d::shortcuts(&state.files)),
    })
}

#[derive(Serialize)]
pub struct NoteView {
    path: String,
    title: String,
    blocks: Vec<Block>,
}

/// 노트 하나를 본문 조각으로. 머리말은 숨긴다.
#[tauri::command]
pub fn docs_note(app: AppHandle, path: String) -> Result<NoteView, String> {
    let store = store(&app)?;
    let state = saved(&store);
    let entry = state
        .files
        .iter()
        .find(|e| e.path == path && d::is_note(&e.path))
        .ok_or("문서를 찾을 수 없습니다.")?;
    let bytes = store.read(&entry.path).map_err(|_| "문서를 읽을 수 없습니다.".to_string())?;
    let text = String::from_utf8_lossy(&bytes);
    let (_, body) = d::split_frontmatter(&text);
    Ok(NoteView { path: entry.path.clone(), title: d::stem(&entry.path).to_string(), blocks: d::parse_body(&body) })
}

/// 위키링크 대상 이름을 노트 경로로 푼다. 없으면 null.
#[tauri::command]
pub fn docs_resolve(app: AppHandle, target: String) -> Result<Option<String>, String> {
    let state = saved(&store(&app)?);
    Ok(d::find_note(&target, &state.files).map(|e| e.path.clone()))
}

/// 그림 파일의 바이트. 종류는 이름의 확장자로 정한다(화면이 Blob으로 만든다).
#[tauri::command]
pub fn docs_image(app: AppHandle, name: String) -> Result<Response, String> {
    let store = store(&app)?;
    let state = saved(&store);
    let entry: &Entry = d::find_image(&name, &state.files).ok_or("그림을 찾을 수 없습니다.")?;
    let path = store.root().join(&entry.path);
    let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    if size > MAX_IMAGE_BYTES {
        return Err("그림이 너무 큽니다.".into());
    }
    let bytes = store.read(&entry.path).map_err(|_| "그림을 읽을 수 없습니다.".to_string())?;
    Ok(Response::new(bytes))
}

/// 그래프. 노트 본문과 airis-graph.json을 저장본에서 읽는다.
#[tauri::command]
pub fn docs_graph(app: AppHandle) -> Result<DocGraph, String> {
    let store = store(&app)?;
    let state = saved(&store);
    let mut notes = Vec::new();
    for entry in state.files.iter().filter(|e| d::is_note(&e.path)) {
        let text = store
            .read(&entry.path)
            .map(|b| String::from_utf8_lossy(&b).into_owned())
            .unwrap_or_default();
        notes.push((entry.path.clone(), text));
    }
    let config = state
        .files
        .iter()
        .any(|e| e.path == d::GRAPH_FILE)
        .then(|| store.read(d::GRAPH_FILE).ok().map(|b| String::from_utf8_lossy(&b).into_owned()))
        .flatten();
    let cfg = d::parse_graph_config(config.as_deref());
    Ok(d::build_graph(&notes, &cfg))
}

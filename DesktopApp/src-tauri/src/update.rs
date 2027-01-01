//! 데스크톱 자동 업데이트 (Windows, macOS). 판단·검증·교체 순서는 airis_core::update 에 있고,
//! 여기서는 받기와 운영체제 호출만 한다. 실패해도 앱은 계속 쓸 수 있어야 하므로 오류는 띠와 설정 화면에만 보인다.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
#[cfg(any(windows, target_os = "macos"))]
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use airis_core::update::{self, Attempts, Manifest};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// 앞으로 돌아올 때의 확인 간격. 이보다 자주 묻지 않는다.
const RECHECK: Duration = Duration::from_secs(60 * 60);

#[derive(Default)]
pub struct Updates(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    busy: bool,
    last_check: Option<Instant>,
    /// 서버가 알린 새 버전.
    version: Option<String>,
    /// 받아 검증해 둔 새 파일(Windows exe, macOS app).
    staged: Option<PathBuf>,
    /// none · downloading · ready · manual · failed
    phase: &'static str,
    /// 사람에게 보일 말 (수동 설치 안내, 받기 실패, 교체 오류).
    message: Option<String>,
}

/// 화면에 보이는 상태. `state` 값은 ui/app.js 가 읽는다.
#[derive(Serialize, Clone, Debug)]
pub struct Status {
    current: &'static str,
    version: Option<String>,
    state: &'static str,
    message: Option<String>,
}

fn status(inner: &Inner) -> Status {
    let phase = if inner.phase.is_empty() { "none" } else { inner.phase };
    Status {
        current: CURRENT,
        version: inner.version.clone(),
        state: phase,
        message: inner.message.clone(),
    }
}

fn publish(app: &AppHandle, status: &Status) {
    let _ = app.emit_to("main", "update", status.clone());
}

fn set_phase(app: &AppHandle, phase: &'static str, message: Option<String>) -> Status {
    let state = app.state::<Updates>();
    let mut inner = state.0.lock().unwrap();
    inner.phase = phase;
    inner.message = message;
    let s = status(&inner);
    drop(inner);
    publish(app, &s);
    s
}

/// 받기 실패의 두 갈래: 자동으로 바꿀 수 없음(안내만) / 실패.
#[derive(Debug)]
pub enum Failure {
    Manual(String),
    Failed(String),
}

fn manual_message(what: &str) -> String {
    format!("{what} 새 버전을 직접 설치해 주세요.")
}

fn io_failure(e: io::Error, what: &str) -> Failure {
    if e.kind() == io::ErrorKind::PermissionDenied {
        Failure::Manual(manual_message("실행 파일 폴더에 쓸 수 없어 자동으로 바꾸지 못했습니다."))
    } else {
        Failure::Failed(format!("{what}: {e}"))
    }
}

/// 이 실행 파일이 받을 플랫폼 키. 개발 빌드(리눅스 시험)는 AIRIS_UPDATE_PLATFORM=windows 로 흉내 낸다.
fn platform_key() -> Option<&'static str> {
    if cfg!(windows) {
        return Some("windows");
    }
    if cfg!(target_os = "macos") {
        return Some("macos");
    }
    if cfg!(debug_assertions) && std::env::var("AIRIS_UPDATE_PLATFORM").as_deref() == Ok("windows") {
        return Some("windows");
    }
    None
}

#[cfg(not(windows))]
fn updates_dir(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|d| d.join("updates"))
        .map_err(|_| "설정 폴더를 찾을 수 없습니다.".to_string())
}

fn attempts_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|d| d.join("update-attempts.json"))
        .map_err(|_| "설정 폴더를 찾을 수 없습니다.".to_string())
}

fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let part = path.with_extension("part");
    fs::write(&part, bytes)?;
    let _ = fs::remove_file(path);
    fs::rename(&part, path)
}

#[cfg(target_os = "macos")]
fn run(command: &mut Command) -> Result<String, String> {
    let out = command.output().map_err(|e| e.to_string())?;
    let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    if out.status.success() { Ok(text) } else { Err(text) }
}

// ---- Windows ----

#[cfg(windows)]
fn install_dir() -> Result<PathBuf, String> {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(Path::to_path_buf))
        .ok_or_else(|| "실행 파일 폴더를 찾을 수 없습니다.".to_string())
}

/// 교체할 exe와 같은 폴더에 새 파일을 둔다(이름 바꾸기는 같은 폴더 안에서만 된다).
#[cfg(windows)]
fn stage(_app: &AppHandle, bytes: &[u8]) -> Result<PathBuf, Failure> {
    let path = install_dir().map_err(Failure::Failed)?.join("Airis.new.exe");
    write_new(&path, bytes).map_err(|e| io_failure(e, "새 파일을 쓰지 못했습니다."))?;
    Ok(path)
}

/// 네트워크 드라이브에서 실행 중이면 바꾸지 않는다(이름 바꾸기가 실패할 수 있고, 바뀌는 것은 서버의 파일이다).
#[cfg(windows)]
fn manual_reason() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    on_network(&exe).then(|| {
        manual_message("네트워크 드라이브에서 실행 중이라 자동으로 바꾸지 않습니다. Airis.exe를 PC의 폴더로 복사해 실행하세요.")
    })
}

#[cfg(windows)]
fn on_network(path: &Path) -> bool {
    const DRIVE_REMOTE: u32 = 4;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    let text = path.to_string_lossy();
    let text = text.strip_prefix(r"\\?\").unwrap_or(&text);
    if text.starts_with(r"UNC\") || text.starts_with(r"\\") {
        return true;
    }
    let mut chars = text.chars();
    let (Some(letter), Some(':')) = (chars.next(), chars.next()) else {
        return false;
    };
    let root: Vec<u16> = format!("{letter}:\\").encode_utf16().chain([0]).collect();
    // SAFETY: NUL로 끝나는 UTF-16 문자열을 넘긴다.
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_REMOTE }
}

#[cfg(windows)]
fn leftovers() {
    if let Ok(dir) = install_dir() {
        let _ = fs::remove_file(dir.join("Airis.old.exe"));
    }
}

/// 실행 파일을 바꾸고 새 것을 띄운다. 띄우지 못하면 되돌린다.
#[cfg(windows)]
fn apply(staged: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;

    let exe = std::env::current_exe().map_err(|_| "실행 파일 위치를 알 수 없습니다.".to_string())?;
    let backup = install_dir()?.join("Airis.old.exe");
    let _ = fs::remove_file(&backup);
    update::swap(&exe, staged, &backup).map_err(|e| format!("실행 파일을 바꾸지 못했습니다: {e}"))?;
    // 지금 프로세스가 끝난 뒤에 새 것을 띄운다(단일 실행 창이 옛 프로세스를 보지 않도록 잠깐 기다린다).
    let line = format!("/C ping -n 3 127.0.0.1 >nul & start \"\" \"{}\"", exe.display());
    let launched = Command::new("cmd").raw_arg(line).creation_flags(NO_WINDOW).spawn();
    if launched.is_err() {
        let _ = update::reverse(&exe, staged, &backup);
        return Err("새 버전을 실행하지 못해 되돌렸습니다.".into());
    }
    Ok(())
}

// ---- macOS ----

#[cfg(target_os = "macos")]
fn bundle_path() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|_| "실행 위치를 알 수 없습니다.".to_string())?;
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
        .ok_or_else(|| "앱 묶음 위치를 찾을 수 없습니다.".to_string())
}

/// /Applications 밖(읽기 전용 dmg 등)에서 실행 중이면 바꾸지 않고 알린다.
#[cfg(target_os = "macos")]
fn manual_reason() -> Option<String> {
    match bundle_path() {
        Ok(b) if b.parent() == Some(Path::new("/Applications")) => None,
        _ => Some(manual_message("Airis를 /Applications에서 실행할 때만 자동으로 바꿉니다.")),
    }
}

#[cfg(target_os = "macos")]
fn team_of(path: &Path) -> Result<Option<String>, Failure> {
    let text = run(Command::new("codesign").args(["-dv", "--verbose=4"]).arg(path))
        .map_err(|_| Failure::Failed("서명 정보를 읽지 못했습니다.".into()))?;
    Ok(update::team_id(&text))
}

/// dmg를 붙여 Airis.app을 꺼내고, 서명과 Team ID 를 확인한 뒤 옆에 숨김 이름으로 둔다.
#[cfg(target_os = "macos")]
fn copy_from_dmg(dmg: &Path, mnt: &Path, bundle: &Path, staged: &Path) -> Result<(), Failure> {
    fs::create_dir_all(mnt).map_err(|e| Failure::Failed(e.to_string()))?;
    run(Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"])
        .arg(mnt)
        .arg(dmg))
    .map_err(|_| Failure::Failed("설치 파일을 열지 못했습니다.".into()))?;
    let copied = (|| -> Result<(), Failure> {
        let _ = fs::remove_dir_all(staged);
        run(Command::new("ditto").arg(mnt.join("Airis.app")).arg(staged))
            .map_err(|e| io_failure(io::Error::other(e), "복사하지 못했습니다."))?;
        run(Command::new("codesign").args(["--verify", "--deep", "--strict"]).arg(staged))
            .map_err(|_| Failure::Failed("새 앱의 서명이 맞지 않습니다.".into()))?;
        let (current, new) = (team_of(bundle)?, team_of(staged)?);
        if !update::same_team(current.as_deref(), new.as_deref()) {
            return Err(Failure::Failed("새 앱의 서명 팀이 지금 앱과 달라 바꾸지 않았습니다.".into()));
        }
        Ok(())
    })();
    let _ = run(Command::new("hdiutil").args(["detach", "-quiet"]).arg(mnt));
    let _ = fs::remove_dir_all(mnt);
    if copied.is_err() {
        let _ = fs::remove_dir_all(staged);
    }
    copied
}

#[cfg(target_os = "macos")]
fn stage(app: &AppHandle, bytes: &[u8]) -> Result<PathBuf, Failure> {
    let bundle = bundle_path().map_err(Failure::Manual)?;
    let parent = bundle.parent().ok_or_else(|| Failure::Manual(manual_message("설치 폴더를 찾지 못했습니다.")))?;
    let work = updates_dir(app).map_err(Failure::Failed)?;
    fs::create_dir_all(&work).map_err(|e| Failure::Failed(e.to_string()))?;
    let dmg = work.join("update.dmg");
    write_new(&dmg, bytes).map_err(|e| Failure::Failed(format!("설치 파일을 쓰지 못했습니다: {e}")))?;
    let staged = parent.join(".Airis-update.app");
    let result = copy_from_dmg(&dmg, &work.join("mount"), &bundle, &staged);
    let _ = fs::remove_file(&dmg);
    result.map(|_| staged)
}

#[cfg(target_os = "macos")]
fn leftovers() {
    if let Ok(bundle) = bundle_path() {
        if let Some(parent) = bundle.parent() {
            let _ = fs::remove_dir_all(parent.join(".Airis-old.app"));
            let _ = fs::remove_dir_all(parent.join(".Airis-update.app"));
        }
    }
}

#[cfg(target_os = "macos")]
fn apply(staged: &Path) -> Result<(), String> {
    let bundle = bundle_path()?;
    let backup = bundle.parent().ok_or("설치 폴더를 찾지 못했습니다.")?.join(".Airis-old.app");
    let _ = fs::remove_dir_all(&backup);
    update::swap(&bundle, staged, &backup).map_err(|e| format!("앱을 바꾸지 못했습니다: {e}"))?;
    let launched = Command::new("/bin/sh")
        .arg("-c")
        .arg("sleep 2; open -n \"$0\"")
        .arg(&bundle)
        .spawn();
    if launched.is_err() {
        let _ = update::reverse(&bundle, staged, &backup);
        return Err("새 버전을 실행하지 못해 되돌렸습니다.".into());
    }
    Ok(())
}

// ---- 그 밖의 운영체제 (개발 시험용: 실제 교체는 하지 않는다) ----

#[cfg(not(any(windows, target_os = "macos")))]
fn stage(app: &AppHandle, bytes: &[u8]) -> Result<PathBuf, Failure> {
    let dir = updates_dir(app).map_err(Failure::Failed)?;
    fs::create_dir_all(&dir).map_err(|e| io_failure(e, "폴더를 만들지 못했습니다."))?;
    let path = dir.join("Airis.new.exe");
    write_new(&path, bytes).map_err(|e| io_failure(e, "새 파일을 쓰지 못했습니다."))?;
    Ok(path)
}

#[cfg(not(any(windows, target_os = "macos")))]
fn manual_reason() -> Option<String> {
    None
}

#[cfg(not(any(windows, target_os = "macos")))]
fn leftovers() {}

#[cfg(not(any(windows, target_os = "macos")))]
fn apply(_staged: &Path) -> Result<(), String> {
    Err("이 운영체제에서는 자동으로 바꾸지 않습니다.".into())
}

// ---- 흐름 ----

/// 시작할 때 한 번: 옛 파일을 지우고, 같은 버전을 여러 번 시도했는지 정리한다.
pub fn startup(app: &AppHandle) {
    leftovers();
    if let Ok(path) = attempts_path(app) {
        if Attempts::parse(&fs::read_to_string(&path).unwrap_or_default()).version == CURRENT {
            // 이 버전으로 살아났다: 시도 기록을 지운다.
            let _ = fs::remove_file(&path);
        }
    }
}

/// 현재 상태만 돌려준다.
pub fn current(app: &AppHandle) -> Status {
    let state = app.state::<Updates>();
    let inner = state.0.lock().unwrap();
    status(&inner)
}

/// 서버에 묻고 새 버전이 있으면 받아 검증해 둔다.
/// `force`가 아니면 마지막 확인 뒤 한 시간이 지나야 묻는다. `startup`이면 받은 뒤 바로 바꾸고 다시 띄운다.
pub async fn check(app: AppHandle, force: bool, startup: bool) -> Status {
    let Some(key) = platform_key() else {
        return current(&app);
    };
    {
        let state = app.state::<Updates>();
        let mut inner = state.0.lock().unwrap();
        if inner.busy || (!force && inner.last_check.is_some_and(|t| t.elapsed() < RECHECK)) {
            return status(&inner);
        }
        inner.busy = true;
        inner.last_check = Some(Instant::now());
    }
    refresh(&app, key).await;
    let result = current(&app);
    {
        let state = app.state::<Updates>();
        state.0.lock().unwrap().busy = false;
    }
    publish(&app, &result);
    if startup && result.state == "ready" {
        let _ = apply_now(&app).await;
        return current(&app);
    }
    result
}

async fn refresh(app: &AppHandle, key: &'static str) {
    let Ok(api) = crate::api(app) else { return };
    let Ok(Some(value)) = api.updates().await else { return };
    let Some(manifest) = Manifest::from_value(&value) else { return };
    let Some(entry) = update::offered(CURRENT, manifest.entry(key)).cloned() else {
        // 새 버전이 없다: 이전에 알린 것도 내린다.
        let state = app.state::<Updates>();
        let mut inner = state.0.lock().unwrap();
        *inner = Inner { busy: inner.busy, last_check: inner.last_check, ..Inner::default() };
        let s = status(&inner);
        drop(inner);
        publish(app, &s);
        return;
    };
    {
        let state = app.state::<Updates>();
        let inner = state.0.lock().unwrap();
        let same = inner.version.as_deref() == Some(entry.version.as_str());
        if same && matches!(inner.phase, "ready" | "manual") && inner.staged.as_ref().is_some_and(|p| p.exists()) {
            return;
        }
    }
    if let Some(reason) = manual_reason() {
        let s = {
            let state = app.state::<Updates>();
            let mut inner = state.0.lock().unwrap();
            inner.version = Some(entry.version.clone());
            inner.staged = None;
            inner.phase = "manual";
            inner.message = Some(reason);
            status(&inner)
        };
        publish(app, &s);
        return;
    }
    {
        let state = app.state::<Updates>();
        let mut inner = state.0.lock().unwrap();
        inner.version = Some(entry.version.clone());
        inner.staged = None;
        inner.phase = "downloading";
        inner.message = None;
        let s = status(&inner);
        drop(inner);
        publish(app, &s);
    }
    let outcome = download(app, key, &entry).await;
    let state = app.state::<Updates>();
    let mut inner = state.0.lock().unwrap();
    match outcome {
        Ok(path) => {
            inner.staged = Some(path);
            inner.phase = "ready";
            inner.message = None;
        }
        Err(Failure::Manual(m)) => {
            inner.phase = "manual";
            inner.message = Some(m);
        }
        Err(Failure::Failed(m)) => {
            inner.phase = "failed";
            inner.message = Some(m);
        }
    }
    let s = status(&inner);
    drop(inner);
    publish(app, &s);
}

async fn download(app: &AppHandle, key: &str, entry: &airis_core::update::Entry) -> Result<PathBuf, Failure> {
    let api = crate::api(app).map_err(Failure::Failed)?;
    let bytes = api
        .update_file(key)
        .await
        .map_err(|e| Failure::Failed(e.to_string()))?;
    update::check_bytes(&bytes, entry).map_err(Failure::Failed)?;
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || stage(&handle, &bytes))
        .await
        .map_err(|_| Failure::Failed("업데이트 준비가 중단되었습니다.".into()))?
}

/// 받아 둔 새 버전으로 바꾸고 다시 띄운다. 성공하면 이 프로세스는 끝난다.
pub async fn apply_now(app: &AppHandle) -> Result<(), String> {
    let (version, staged) = {
        let state = app.state::<Updates>();
        let inner = state.0.lock().unwrap();
        (inner.version.clone(), inner.staged.clone())
    };
    let (Some(version), Some(staged)) = (version, staged) else {
        return Err("준비된 업데이트가 없습니다.".into());
    };
    let path = attempts_path(app)?;
    let mut attempts = Attempts::parse(&fs::read_to_string(&path).unwrap_or_default());
    if !attempts.may_try(&version) {
        let m = "같은 업데이트를 여러 번 시도했지만 실패해 멈췄습니다. 새 버전을 직접 설치해 주세요.".to_string();
        set_phase(app, "ready", Some(m.clone()));
        return Err(m);
    }
    attempts.record(&version);
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    let _ = fs::write(&path, attempts.to_text());
    match apply(&staged) {
        Ok(()) => {
            app.exit(0);
            Ok(())
        }
        Err(m) => {
            set_phase(app, "ready", Some(m.clone()));
            Err(m)
        }
    }
}

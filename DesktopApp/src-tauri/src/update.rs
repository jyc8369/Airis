//! Desktop auto-update (Windows, macOS). The order of decision, verification and replacement is in airis_core::update,
//! and this file only does the downloading and OS calls. The app must keep working even if this fails, so errors show only in the banner and the settings screen.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
#[cfg(any(windows, target_os = "macos"))]
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use airis_core::github::{self, GitHub};
use airis_core::update::{self, Attempts, Chosen};
use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager};

const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// Interval for rechecking when coming back to the front. Does not ask more often than this.
const RECHECK: Duration = Duration::from_secs(60 * 60);

#[derive(Default)]
pub struct Updates(Mutex<Inner>);

#[derive(Default)]
struct Inner {
    busy: bool,
    last_check: Option<Instant>,
    /// New version announced by the server.
    version: Option<String>,
    /// New file downloaded and verified in advance (Windows exe, macOS app).
    staged: Option<PathBuf>,
    /// none · downloading · ready · manual · failed
    phase: &'static str,
    /// Message to show the user (manual install guidance, download failure, replacement error).
    message: Option<String>,
}

/// State shown on screen. The `state` value is read by ui/app.js.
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

/// The two kinds of download failure: cannot be replaced automatically (guidance only) / failure.
#[derive(Debug)]
pub enum Failure {
    Manual(String),
    Failed(String),
}

fn manual_message(what: &str) -> String {
    format!("{what} Please install the new version yourself.")
}

fn io_failure(e: io::Error, what: &str) -> Failure {
    if e.kind() == io::ErrorKind::PermissionDenied {
        Failure::Manual(manual_message("Couldn't update automatically because the app folder is not writable."))
    } else {
        Failure::Failed(format!("{what}: {e}"))
    }
}

/// The platform key this executable downloads. Development builds (the Linux test) imitate it with AIRIS_UPDATE_PLATFORM=windows.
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
        .map_err(|_| "Can't find the settings folder.".to_string())
}

fn attempts_path(app: &AppHandle) -> Result<PathBuf, String> {
    app.path()
        .app_config_dir()
        .map(|d| d.join("update-attempts.json"))
        .map_err(|_| "Can't find the settings folder.".to_string())
}

/// Where releases are read from. Release builds always use GitHub. Debug builds can point AIRIS_RELEASES_API at a test server (the e2e uses tools/fake_relay.py).
fn github_base() -> (String, Option<String>) {
    #[cfg(debug_assertions)]
    {
        if let Ok(base) = std::env::var("AIRIS_RELEASES_API") {
            let base = base.trim().to_string();
            if !base.is_empty() {
                return (base.clone(), Some(base));
            }
        }
    }
    (update::GITHUB_API.to_string(), None)
}

fn github_client() -> Result<GitHub, github::Error> {
    let (base, local) = github_base();
    GitHub::new(&base, local)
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
        .ok_or_else(|| "Can't find the app folder.".to_string())
}

/// Puts the new file in the same folder as the exe being replaced (renaming only works within one folder).
#[cfg(windows)]
fn stage(_app: &AppHandle, bytes: &[u8]) -> Result<PathBuf, Failure> {
    let path = install_dir().map_err(Failure::Failed)?.join("Airis.new.exe");
    write_new(&path, bytes).map_err(|e| io_failure(e, "Couldn't write the new file."))?;
    Ok(path)
}

/// Does not replace while running from a network drive (the rename can fail, and what changes is the server's file).
#[cfg(windows)]
fn manual_reason() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    on_network(&exe).then(|| {
        manual_message("Running from a network drive, so the app does not update automatically. Copy Airis.exe to a folder on this PC and run it there.")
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
    // SAFETY: passes a NUL-terminated UTF-16 string.
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_REMOTE }
}

#[cfg(windows)]
fn leftovers() {
    if let Ok(dir) = install_dir() {
        let _ = fs::remove_file(dir.join("Airis.old.exe"));
    }
}

/// Replaces the executable and starts the new one. If it cannot start, it rolls back.
#[cfg(windows)]
fn apply(staged: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const NO_WINDOW: u32 = 0x0800_0000;

    let exe = std::env::current_exe().map_err(|_| "Can't find where the app is.".to_string())?;
    let backup = install_dir()?.join("Airis.old.exe");
    let _ = fs::remove_file(&backup);
    update::swap(&exe, staged, &backup).map_err(|e| format!("Couldn't replace the app file: {e}"))?;
    // Starts the new one after the current process ends (waits a moment so the single-instance window does not see the old process).
    let line = format!("/C ping -n 3 127.0.0.1 >nul & start \"\" \"{}\"", exe.display());
    let launched = Command::new("cmd").raw_arg(line).creation_flags(NO_WINDOW).spawn();
    if launched.is_err() {
        let _ = update::reverse(&exe, staged, &backup);
        return Err("The new version didn't start, so it was rolled back.".into());
    }
    Ok(())
}

// ---- macOS ----

#[cfg(target_os = "macos")]
fn bundle_path() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|_| "Can't find where the app is.".to_string())?;
    exe.ancestors()
        .find(|p| p.extension().is_some_and(|e| e == "app"))
        .map(Path::to_path_buf)
        .ok_or_else(|| "Can't find the app bundle.".to_string())
}

/// If running outside /Applications (such as a read-only dmg), does not replace and only notifies.
#[cfg(target_os = "macos")]
fn manual_reason() -> Option<String> {
    match bundle_path() {
        Ok(b) if b.parent() == Some(Path::new("/Applications")) => None,
        _ => Some(manual_message("Airis updates automatically only when it runs from /Applications.")),
    }
}

#[cfg(target_os = "macos")]
fn team_of(path: &Path) -> Result<Option<String>, Failure> {
    let text = run(Command::new("codesign").args(["-dv", "--verbose=4"]).arg(path))
        .map_err(|_| Failure::Failed("Couldn't read the signature information.".into()))?;
    Ok(update::team_id(&text))
}

/// Mounts the dmg, takes out Airis.app, checks the signature and Team ID, and places it next to it under a hidden name.
#[cfg(target_os = "macos")]
fn copy_from_dmg(dmg: &Path, mnt: &Path, bundle: &Path, staged: &Path) -> Result<(), Failure> {
    fs::create_dir_all(mnt).map_err(|e| Failure::Failed(e.to_string()))?;
    run(Command::new("hdiutil")
        .args(["attach", "-nobrowse", "-readonly", "-noautoopen", "-mountpoint"])
        .arg(mnt)
        .arg(dmg))
    .map_err(|_| Failure::Failed("Couldn't open the installer.".into()))?;
    let copied = (|| -> Result<(), Failure> {
        let _ = fs::remove_dir_all(staged);
        run(Command::new("ditto").arg(mnt.join("Airis.app")).arg(staged))
            .map_err(|e| io_failure(io::Error::other(e), "Couldn't copy the file."))?;
        run(Command::new("codesign").args(["--verify", "--deep", "--strict"]).arg(staged))
            .map_err(|_| Failure::Failed("The new app's signature does not match.".into()))?;
        let (current, new) = (team_of(bundle)?, team_of(staged)?);
        if !update::same_team(current.as_deref(), new.as_deref()) {
            return Err(Failure::Failed("The new app's signing team differs from this app, so it was not replaced.".into()));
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
    let parent = bundle.parent().ok_or_else(|| Failure::Manual(manual_message("Couldn't find the install folder.")))?;
    let work = updates_dir(app).map_err(Failure::Failed)?;
    fs::create_dir_all(&work).map_err(|e| Failure::Failed(e.to_string()))?;
    let dmg = work.join("update.dmg");
    write_new(&dmg, bytes).map_err(|e| Failure::Failed(format!("Couldn't write the installer: {e}")))?;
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
    let backup = bundle.parent().ok_or("Couldn't find the install folder.")?.join(".Airis-old.app");
    let _ = fs::remove_dir_all(&backup);
    update::swap(&bundle, staged, &backup).map_err(|e| format!("Couldn't replace the app: {e}"))?;
    let launched = Command::new("/bin/sh")
        .arg("-c")
        .arg("sleep 2; open -n \"$0\"")
        .arg(&bundle)
        .spawn();
    if launched.is_err() {
        let _ = update::reverse(&bundle, staged, &backup);
        return Err("The new version didn't start, so it was rolled back.".into());
    }
    Ok(())
}

// ---- Other OS (development test only: no real replacement) ----

#[cfg(not(any(windows, target_os = "macos")))]
fn stage(app: &AppHandle, bytes: &[u8]) -> Result<PathBuf, Failure> {
    let dir = updates_dir(app).map_err(Failure::Failed)?;
    fs::create_dir_all(&dir).map_err(|e| io_failure(e, "Couldn't create the folder."))?;
    let path = dir.join("Airis.new.exe");
    write_new(&path, bytes).map_err(|e| io_failure(e, "Couldn't write the new file."))?;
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
    Err("This operating system does not update automatically.".into())
}

// ---- Flow ----

/// Once at startup: deletes old files and cleans up the record of whether the same version was tried many times.
pub fn startup(app: &AppHandle) {
    leftovers();
    if let Ok(path) = attempts_path(app) {
        if Attempts::parse(&fs::read_to_string(&path).unwrap_or_default()).version == CURRENT {
            // This version came back alive: clears the attempt record.
            let _ = fs::remove_file(&path);
        }
    }
}

/// Returns only the current state.
pub fn current(app: &AppHandle) -> Status {
    let state = app.state::<Updates>();
    let inner = state.0.lock().unwrap();
    status(&inner)
}

/// Asks the server and, if there is a new version, downloads it and verifies it.
/// Unless `force` is set, it asks only after an hour has passed since the last check. With `startup`, it replaces and restarts right after downloading.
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
    let Ok(github) = github_client() else { return };
    // Offline, rate limit and no releases are quiet: the app keeps working as before.
    let Ok(releases) = github.releases().await else { return };
    let Some(chosen) = update::choose(&releases, key, CURRENT) else {
        // No new version: also withdraws the one announced earlier.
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
        let same = inner.version.as_deref() == Some(chosen.version.as_str());
        if same && matches!(inner.phase, "ready" | "manual") && inner.staged.as_ref().is_some_and(|p| p.exists()) {
            return;
        }
    }
    if let Some(reason) = manual_reason() {
        let s = {
            let state = app.state::<Updates>();
            let mut inner = state.0.lock().unwrap();
            inner.version = Some(chosen.version.clone());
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
        inner.version = Some(chosen.version.clone());
        inner.staged = None;
        inner.phase = "downloading";
        inner.message = None;
        let s = status(&inner);
        drop(inner);
        publish(app, &s);
    }
    let outcome = download(app, &github, &chosen).await;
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

/// Reads the checksum list and the platform file from the release. The file is used only if it matches the listed checksum and size.
async fn download(app: &AppHandle, github: &GitHub, chosen: &Chosen) -> Result<PathBuf, Failure> {
    let sums = github
        .download(&chosen.sums.browser_download_url, update::MAX_SUMS_BYTES)
        .await
        .map_err(|e| Failure::Failed(e.to_string()))?;
    let entry = update::entry_for(chosen, &String::from_utf8_lossy(&sums)).map_err(Failure::Failed)?;
    let bytes = github
        .download(&chosen.file.browser_download_url, update::MAX_BYTES)
        .await
        .map_err(|e| Failure::Failed(e.to_string()))?;
    update::check_bytes(&bytes, &entry).map_err(Failure::Failed)?;
    let handle = app.clone();
    tauri::async_runtime::spawn_blocking(move || stage(&handle, &bytes))
        .await
        .map_err(|_| Failure::Failed("Update preparation was interrupted.".into()))?
}

/// Replaces with the downloaded new version and starts it again. On success this process ends.
pub async fn apply_now(app: &AppHandle) -> Result<(), String> {
    let (version, staged) = {
        let state = app.state::<Updates>();
        let inner = state.0.lock().unwrap();
        (inner.version.clone(), inner.staged.clone())
    };
    let (Some(version), Some(staged)) = (version, staged) else {
        return Err("No update is ready.".into());
    };
    let path = attempts_path(app)?;
    let mut attempts = Attempts::parse(&fs::read_to_string(&path).unwrap_or_default());
    if !attempts.may_try(&version) {
        let m = "The same update failed several times, so it was stopped. Please install the new version yourself.".to_string();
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

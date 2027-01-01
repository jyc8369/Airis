//! Chrome connection preparation. Works only on Windows (at app start and when the server address is saved).
//! The paths and JSON live in `airis-core::browser_setup`; this file only handles copying the host file and the registry.
//! The extension files are not bundled in the app. Chrome reads the extension directly from the SMB shared folder.
#![cfg_attr(not(windows), allow(dead_code))]

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use airis_core::browser_setup as bs;
use tauri::AppHandle;
#[cfg(windows)]
use tauri::Manager;

/// Extension ID. Read from the repository file at build time.
const EXTENSION_ID_FILE: &str = include_str!("../../../Browser/extension-id.txt");

/// Table made by build.rs: the host exe.
mod embedded {
    include!(concat!(env!("OUT_DIR"), "/embedded.rs"));
}

/// Also written to `setup.log` so it remains in release builds with no console.
fn log(dir: &Path, message: &str) {
    eprintln!("{message}");
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(dir.join("setup.log")) {
        let _ = writeln!(file, "{message}");
    }
}

/// Written only when the content differs. If it cannot be written, only the record is kept and it moves on.
fn write_if_changed(path: &Path, wanted: &[u8], dir: &Path) {
    let current = fs::read(path).ok();
    if !bs::needs_write(wanted, current.as_deref()) {
        return;
    }
    if let Err(e) = fs::write(path, wanted) {
        log(dir, &format!("Couldn't write {}: {e}", path.display()));
    }
}

/// Puts the host exe bundled in the app at the install location. If the content is the same, leaves it alone; if Chrome has it locked, keeps the previous file.
fn install_host(bundled: Option<&[u8]>, dst: &Path, dir: &Path) {
    let Some(wanted) = bundled else {
        return log(dir, "This build does not include the host (airis-browser-host.exe).");
    };
    let current = fs::read(dst).ok();
    if !bs::needs_write(wanted, current.as_deref()) {
        return;
    }
    if let Err(e) = fs::write(dst, wanted) {
        log(dir, &format!("Couldn't replace the host, keeping the previous file: {e}"));
    }
}

/// Matches the host files and, if there is a server address, writes the host settings.
fn install(dir: &Path, host: Option<&[u8]>, server: &str) {
    if let Err(e) = fs::create_dir_all(dir) {
        return log(dir, &format!("Couldn't create the settings folder: {e}"));
    }
    install_host(host, &dir.join(bs::HOST_EXE), dir);
    if server.trim().is_empty() {
        return;
    }
    match bs::host_ws_url(server) {
        Ok(ws) => {
            let text = bs::host_config_json(&ws);
            write_if_changed(&dir.join(bs::HOST_CONFIG), text.as_bytes(), dir);
        }
        Err(e) => log(dir, &e),
    }
}

/// Called at app start and when the server address is saved. Even if it fails, the app keeps running.
#[cfg(windows)]
pub fn sync(app: &AppHandle, server: &str) {
    let Ok(local) = app.path().local_data_dir() else {
        return;
    };
    let dir = bs::browser_dir(&local);
    install(&dir, embedded::HOST_EXE, server);
    match bs::extension_id(EXTENSION_ID_FILE) {
        Ok(id) => {
            let manifest = dir.join(bs::NATIVE_MANIFEST);
            let text = bs::native_manifest_json(&dir.join(bs::HOST_EXE), &id);
            write_if_changed(&manifest, text.as_bytes(), &dir);
            if let Err(e) = register(&manifest) {
                log(&dir, &format!("Couldn't register with Chrome: {e}"));
            }
        }
        Err(e) => log(&dir, &e),
    }
}

#[cfg(not(windows))]
pub fn sync(_app: &AppHandle, _server: &str) {}

/// Registers the Chrome native messaging host for the current user.
#[cfg(windows)]
fn register(manifest: &Path) -> Result<(), String> {
    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    let key_path = format!(r"Software\Google\Chrome\NativeMessagingHosts\{}", bs::HOST_NAME);
    let (key, _) = hkcu.create_subkey(key_path).map_err(|e| e.to_string())?;
    key.set_value("", &manifest.to_string_lossy().into_owned())
        .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// Temporary folder written separately for each test. Deleted at the end.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("airis-browser-test-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).unwrap();
            Scratch(path)
        }
        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn host_is_replaced_only_when_content_differs() {
        let s = Scratch::new("host");
        let dir = s.path().join("browser");
        install(&dir, Some(b"old-host"), "");
        assert_eq!(fs::read(dir.join(bs::HOST_EXE)).unwrap(), b"old-host");
        install(&dir, Some(b"new-host"), "");
        assert_eq!(fs::read(dir.join(bs::HOST_EXE)).unwrap(), b"new-host");
    }

    #[test]
    fn writes_host_config_for_the_server_host() {
        let s = Scratch::new("config");
        let dir = s.path().join("browser");
        install(&dir, None, "http://100.64.0.1:8788");
        let text = fs::read_to_string(dir.join(bs::HOST_CONFIG)).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value, serde_json::json!({ "server": "ws://100.64.0.1:8790/host" }));
    }

    #[test]
    fn no_extension_folder_is_created() {
        let s = Scratch::new("no-ext");
        let dir = s.path().join("browser");
        install(&dir, Some(b"host-bytes"), "http://100.64.0.1:8788");
        assert!(!dir.join("extension").exists());
        assert!(dir.join(bs::HOST_CONFIG).exists());
    }

    #[test]
    fn missing_host_is_logged_not_fatal() {
        let s = Scratch::new("nothing");
        let dir = s.path().join("browser");
        install(&dir, None, "http://100.64.0.1:8788");
        assert!(!dir.join(bs::HOST_EXE).exists());
        let log = fs::read_to_string(dir.join("setup.log")).unwrap();
        assert!(log.contains("does not include the host (airis-browser-host.exe)"));
    }

    #[test]
    fn embedded_extension_id_is_valid() {
        assert_eq!(bs::extension_id(EXTENSION_ID_FILE).unwrap(), "cndlboohoopocclmgndhlnghgjojkgfd");
    }
}

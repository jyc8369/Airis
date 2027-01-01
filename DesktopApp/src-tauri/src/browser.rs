//! Chrome 연결 준비. Windows에서만 동작한다(앱 시작과 서버 주소 저장 때).
//! 경로·JSON은 `airis-core::browser_setup`에 있고, 여기는 호스트 파일 복사와 레지스트리만 다룬다.
//! 확장 파일은 앱에 담지 않는다. Chrome은 SMB 공유 폴더의 확장을 직접 읽는다.
#![cfg_attr(not(windows), allow(dead_code))]

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::Path;

use airis_core::browser_setup as bs;
use tauri::AppHandle;
#[cfg(windows)]
use tauri::Manager;

/// 확장 ID. 빌드할 때 저장소의 파일에서 읽는다.
const EXTENSION_ID_FILE: &str = include_str!("../../../Browser/extension-id.txt");

/// build.rs가 만든 표: 호스트 exe.
mod embedded {
    include!(concat!(env!("OUT_DIR"), "/embedded.rs"));
}

/// 콘솔이 없는 릴리스 빌드에서도 남도록 `setup.log`에도 적는다.
fn log(dir: &Path, message: &str) {
    eprintln!("{message}");
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(dir.join("setup.log")) {
        let _ = writeln!(file, "{message}");
    }
}

/// 내용이 다를 때만 쓴다. 쓰지 못하면 기록만 하고 넘어간다.
fn write_if_changed(path: &Path, wanted: &[u8], dir: &Path) {
    let current = fs::read(path).ok();
    if !bs::needs_write(wanted, current.as_deref()) {
        return;
    }
    if let Err(e) = fs::write(path, wanted) {
        log(dir, &format!("{} 을(를) 쓰지 못했습니다: {e}", path.display()));
    }
}

/// 앱 안에 든 호스트 exe를 설치 위치에 쓴다. 내용이 같으면 건드리지 않고, Chrome이 잠가 두면 이전 파일을 둔다.
fn install_host(bundled: Option<&[u8]>, dst: &Path, dir: &Path) {
    let Some(wanted) = bundled else {
        return log(dir, "이 빌드에는 호스트(airis-browser-host.exe)가 들어 있지 않습니다.");
    };
    let current = fs::read(dst).ok();
    if !bs::needs_write(wanted, current.as_deref()) {
        return;
    }
    if let Err(e) = fs::write(dst, wanted) {
        log(dir, &format!("호스트를 교체하지 못해 이전 파일을 유지합니다: {e}"));
    }
}

/// 호스트 파일을 맞추고, 서버 주소가 있으면 호스트 설정을 쓴다.
fn install(dir: &Path, host: Option<&[u8]>, server: &str) {
    if let Err(e) = fs::create_dir_all(dir) {
        return log(dir, &format!("설정 폴더를 만들지 못했습니다: {e}"));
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

/// 앱 시작과 서버 주소 저장 때 부른다. 실패해도 앱은 계속 뜬다.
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
                log(&dir, &format!("Chrome 등록을 하지 못했습니다: {e}"));
            }
        }
        Err(e) => log(&dir, &e),
    }
}

#[cfg(not(windows))]
pub fn sync(_app: &AppHandle, _server: &str) {}

/// 현재 사용자의 Chrome 네이티브 메시징 호스트 등록.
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

    /// 테스트마다 따로 쓰는 임시 폴더. 끝에 지운다.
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
        assert!(log.contains("호스트(airis-browser-host.exe)가 들어 있지 않습니다"));
    }

    #[test]
    fn embedded_extension_id_is_valid() {
        assert_eq!(bs::extension_id(EXTENSION_ID_FILE).unwrap(), "cndlboohoopocclmgndhlnghgjojkgfd");
    }
}

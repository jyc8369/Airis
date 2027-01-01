//! Chrome 연결 준비. Windows에서만 동작한다(앱 시작과 서버 주소 저장 때).
//! 경로·JSON·버전 판단은 `airis-core::browser_setup`에 있고, 여기는 파일 복사와 레지스트리만 다룬다.
#![cfg_attr(not(windows), allow(dead_code))]

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use airis_core::browser_setup as bs;
use tauri::AppHandle;
#[cfg(windows)]
use tauri::Manager;

/// 확장 ID. 빌드할 때 저장소의 파일에서 읽는다.
const EXTENSION_ID_FILE: &str = include_str!("../../../Browser/extension-id.txt");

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

/// 번들 호스트 exe를 설치 위치에 복사한다. Chrome이 잠가 두면 이전 파일을 그대로 둔다.
fn install_host(bundled: &Path, dst: &Path, dir: &Path) {
    let wanted = match fs::read(bundled) {
        Ok(bytes) => bytes,
        Err(e) => return log(dir, &format!("번들 호스트를 읽지 못했습니다: {e}")),
    };
    let current = fs::read(dst).ok();
    if !bs::needs_write(&wanted, current.as_deref()) {
        return;
    }
    if let Err(e) = fs::write(dst, &wanted) {
        log(dir, &format!("호스트를 교체하지 못해 이전 파일을 유지합니다: {e}"));
    }
}

/// 번들 확장을 설치 위치에 복사한다. 설치본이 없거나 번들이 더 새로울 때만 한다. 내리지 않는다.
fn install_extension(bundled: &Path, dst: &Path, dir: &Path) {
    let Ok(bundled_manifest) = fs::read_to_string(bundled.join("manifest.json")) else {
        return log(dir, "번들 확장의 manifest.json을 읽지 못했습니다.");
    };
    let Some(version) = bs::manifest_version(&bundled_manifest) else {
        return log(dir, "번들 확장의 버전을 읽지 못했습니다.");
    };
    let installed = fs::read_to_string(dst.join("manifest.json"))
        .ok()
        .and_then(|m| bs::manifest_version(&m));
    if dst.exists() && !bs::is_newer(&version, installed.as_deref()) {
        return;
    }
    if let Err(e) = copy_dir(bundled, dst) {
        log(dir, &format!("확장을 복사하지 못했습니다: {e}"));
    }
}

fn copy_dir(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// 호스트 파일과 확장 폴더를 맞추고, 서버 주소가 있으면 호스트 설정을 쓴다.
fn install(dir: &Path, bundled: &Path, server: &str) {
    if let Err(e) = fs::create_dir_all(dir) {
        return log(dir, &format!("설정 폴더를 만들지 못했습니다: {e}"));
    }
    install_host(&bundled.join(bs::HOST_EXE), &dir.join(bs::HOST_EXE), dir);
    install_extension(&bundled.join(bs::EXTENSION_DIR), &dir.join(bs::EXTENSION_DIR), dir);
    if server.trim().is_empty() {
        return;
    }
    match bs::host_ws_url(server) {
        Ok(ws) => {
            let text = bs::host_config_json(&ws, &dir.join(bs::EXTENSION_DIR));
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
    let Ok(resources) = app.path().resource_dir() else {
        return;
    };
    let dir = bs::browser_dir(&local);
    install(&dir, &resources.join("browser"), server);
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

/// 설정 화면이 보여 줄 확장 폴더. Windows가 아니면 없다.
#[cfg(windows)]
pub fn extension_dir(app: &AppHandle) -> Option<PathBuf> {
    let local = app.path().local_data_dir().ok()?;
    Some(bs::browser_dir(&local).join(bs::EXTENSION_DIR))
}

#[cfg(not(windows))]
pub fn extension_dir(_app: &AppHandle) -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "cndlboohoopocclmgndhlnghgjojkgfd";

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

    fn bundle(root: &Path, version: &str) {
        fs::create_dir_all(root.join("extension/popup")).unwrap();
        fs::write(root.join("extension/manifest.json"), format!(r#"{{"version":"{version}"}}"#)).unwrap();
        fs::write(root.join("extension/background.js"), format!("// {version}")).unwrap();
        fs::write(root.join("extension/popup/popup.js"), "p").unwrap();
        fs::write(root.join(bs::HOST_EXE), b"host-bytes").unwrap();
    }

    #[test]
    fn copies_extension_when_missing() {
        let s = Scratch::new("missing");
        let bundled = s.path().join("res");
        bundle(&bundled, "0.1.0");
        let dir = s.path().join("Airis/browser");
        install(&dir, &bundled, "");
        assert_eq!(fs::read_to_string(dir.join("extension/manifest.json")).unwrap(), r#"{"version":"0.1.0"}"#);
        assert!(dir.join("extension/popup/popup.js").exists());
        assert_eq!(fs::read(dir.join(bs::HOST_EXE)).unwrap(), b"host-bytes");
        // 서버 주소가 없으면 호스트 설정은 쓰지 않는다.
        assert!(!dir.join(bs::HOST_CONFIG).exists());
    }

    #[test]
    fn never_downgrades_an_installed_extension() {
        let s = Scratch::new("downgrade");
        let bundled = s.path().join("res");
        bundle(&bundled, "0.1.0");
        let dir = s.path().join("browser");
        fs::create_dir_all(dir.join("extension")).unwrap();
        fs::write(dir.join("extension/manifest.json"), r#"{"version":"0.2.0"}"#).unwrap();
        fs::write(dir.join("extension/background.js"), "// server update").unwrap();
        install(&dir, &bundled, "");
        assert_eq!(fs::read_to_string(dir.join("extension/background.js")).unwrap(), "// server update");
    }

    #[test]
    fn replaces_extension_when_bundle_is_newer() {
        let s = Scratch::new("newer");
        let bundled = s.path().join("res");
        bundle(&bundled, "0.1.10");
        let dir = s.path().join("browser");
        fs::create_dir_all(dir.join("extension")).unwrap();
        fs::write(dir.join("extension/manifest.json"), r#"{"version":"0.1.9"}"#).unwrap();
        install(&dir, &bundled, "");
        assert_eq!(fs::read_to_string(dir.join("extension/background.js")).unwrap(), "// 0.1.10");
    }

    #[test]
    fn host_is_replaced_only_when_content_differs() {
        let s = Scratch::new("host");
        let bundled = s.path().join("res");
        bundle(&bundled, "0.1.0");
        let dir = s.path().join("browser");
        install(&dir, &bundled, "");
        fs::write(bundled.join(bs::HOST_EXE), b"new-host").unwrap();
        install(&dir, &bundled, "");
        assert_eq!(fs::read(dir.join(bs::HOST_EXE)).unwrap(), b"new-host");
    }

    #[test]
    fn writes_host_config_for_the_server_host() {
        let s = Scratch::new("config");
        let bundled = s.path().join("res");
        bundle(&bundled, "0.1.0");
        let dir = s.path().join("browser");
        install(&dir, &bundled, "http://100.64.0.1:8788");
        let text = fs::read_to_string(dir.join(bs::HOST_CONFIG)).unwrap();
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["server"], "ws://100.64.0.1:8790/host");
        assert_eq!(value["extension_dir"], dir.join("extension").to_string_lossy().as_ref());
    }

    #[test]
    fn a_missing_bundle_is_logged_not_fatal() {
        let s = Scratch::new("nobundle");
        let dir = s.path().join("browser");
        install(&dir, &s.path().join("absent"), "http://100.64.0.1:8788");
        assert!(!dir.join("extension").exists());
        let log = fs::read_to_string(dir.join("setup.log")).unwrap();
        assert!(log.contains("번들 호스트를 읽지 못했습니다"));
    }

    #[test]
    fn embedded_extension_id_is_valid() {
        assert_eq!(bs::extension_id(EXTENSION_ID_FILE).unwrap(), ID);
    }
}

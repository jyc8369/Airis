//! Chrome 연결 설정 중 플랫폼과 무관한 부분: 경로, 설정 JSON, 매니페스트 JSON, 버전 비교.
//! 파일 복사와 레지스트리 쓰기는 앱 쪽(src-tauri)이 한다.

use std::path::{Path, PathBuf};

use reqwest::Url;
use serde_json::json;

/// 네이티브 메시징 호스트 이름. 확장과 레지스트리 키가 같이 쓴다.
pub const HOST_NAME: &str = "app.airis.browser";
pub const HOST_EXE: &str = "airis-browser-host.exe";
pub const HOST_CONFIG: &str = "airis-browser-host.json";
pub const NATIVE_MANIFEST: &str = "app.airis.browser.json";
/// 브라우저 도구 서버(airis-browser)의 호스트 연결 포트. 릴레이 서버와 같은 호스트에 있다.
pub const BROWSER_PORT: u16 = 8790;

/// `%LOCALAPPDATA%\Airis\browser`.
pub fn browser_dir(local_data: &Path) -> PathBuf {
    local_data.join("Airis").join("browser")
}

/// 확장 ID 파일을 읽는다. 앞뒤 공백을 떼고 Chrome 형식(a~p 32자)인지 확인한다.
pub fn extension_id(file: &str) -> Result<String, String> {
    let id = file.trim();
    let valid = id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b));
    if valid { Ok(id.to_string()) } else { Err("확장 ID 형식이 맞지 않습니다.".into()) }
}

/// 릴레이 서버 주소(`http://100.64.0.1:8788`)에서 브라우저 호스트 주소(`ws://100.64.0.1:8790/host`)를 만든다.
pub fn host_ws_url(server: &str) -> Result<String, String> {
    let url = Url::parse(server.trim()).map_err(|_| "서버 주소를 해석하지 못했습니다.".to_string())?;
    let host = url.host_str().filter(|h| !h.is_empty()).ok_or("서버 주소에 호스트가 없습니다.")?;
    Ok(format!("ws://{host}:{BROWSER_PORT}/host"))
}

/// 호스트가 읽는 `airis-browser-host.json`. 확장 폴더는 적지 않는다(확장은 공유 폴더에서 직접 읽는다).
pub fn host_config_json(ws_url: &str) -> String {
    json!({ "server": ws_url }).to_string()
}

/// Chrome 네이티브 메시징 매니페스트. 이 확장만 호스트를 부를 수 있다.
pub fn native_manifest_json(host_exe: &Path, extension_id: &str) -> String {
    json!({
        "name": HOST_NAME,
        "description": "Airis browser tool host",
        "path": host_exe.to_string_lossy(),
        "type": "stdio",
        "allowed_origins": [format!("chrome-extension://{extension_id}/")],
    })
    .to_string()
}

/// 파일 내용이 다를 때만 쓴다. 현재 내용이 없으면 쓴다.
pub fn needs_write(wanted: &[u8], current: Option<&[u8]>) -> bool {
    current != Some(wanted)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_id_is_trimmed_and_checked() {
        let id = "cndlboohoopocclmgndhlnghgjojkgfd";
        assert_eq!(extension_id(&format!("{id}\n")).unwrap(), id);
        assert!(extension_id("abc").is_err());
        assert!(extension_id(&"z".repeat(32)).is_err());
    }

    #[test]
    fn host_url_uses_server_host_and_browser_port() {
        assert_eq!(host_ws_url("http://100.64.0.1:8788").unwrap(), "ws://100.64.0.1:8790/host");
        assert_eq!(host_ws_url("https://relay.example.ts.net").unwrap(), "ws://relay.example.ts.net:8790/host");
        assert_eq!(host_ws_url("http://[fd7a:115c:a1e0::1]:8788").unwrap(), "ws://[fd7a:115c:a1e0::1]:8790/host");
        assert!(host_ws_url("").is_err());
    }

    #[test]
    fn host_config_has_only_the_server() {
        let text = host_config_json("ws://100.64.0.1:8790/host");
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value, json!({ "server": "ws://100.64.0.1:8790/host" }));
    }

    #[test]
    fn native_manifest_allows_only_the_extension() {
        let text = native_manifest_json(Path::new(r"C:\a\airis-browser-host.exe"), "cndlboohoopocclmgndhlnghgjojkgfd");
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert_eq!(value["name"], "app.airis.browser");
        assert_eq!(value["type"], "stdio");
        assert_eq!(value["path"], r"C:\a\airis-browser-host.exe");
        assert_eq!(value["allowed_origins"], json!(["chrome-extension://cndlboohoopocclmgndhlnghgjojkgfd/"]));
    }

    #[test]
    fn browser_dir_sits_under_airis() {
        let dir = browser_dir(Path::new("/local"));
        assert_eq!(dir, Path::new("/local/Airis/browser"));
    }

    #[test]
    fn write_only_when_content_differs() {
        assert!(needs_write(b"abc", None));
        assert!(needs_write(b"abc", Some(b"abd")));
        assert!(!needs_write(b"abc", Some(b"abc")));
    }
}

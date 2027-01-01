//! The platform-independent parts of Chrome connection setup: paths, setup JSON, manifest JSON, version comparison.
//! File copying and registry writes are done by the app side (src-tauri).

use std::path::{Path, PathBuf};

use reqwest::Url;
use serde_json::json;

/// Native messaging host name. The extension and the registry key share it.
pub const HOST_NAME: &str = "app.airis.browser";
pub const HOST_EXE: &str = "airis-browser-host.exe";
pub const HOST_CONFIG: &str = "airis-browser-host.json";
pub const NATIVE_MANIFEST: &str = "app.airis.browser.json";
/// Host connection port of the browser tool server (airis-browser). It is on the same host as the relay server.
pub const BROWSER_PORT: u16 = 8790;

/// `%LOCALAPPDATA%\Airis\browser`.
pub fn browser_dir(local_data: &Path) -> PathBuf {
    local_data.join("Airis").join("browser")
}

/// Reads the extension ID file. Trims surrounding spaces and checks the Chrome format (32 characters, a to p).
pub fn extension_id(file: &str) -> Result<String, String> {
    let id = file.trim();
    let valid = id.len() == 32 && id.bytes().all(|b| (b'a'..=b'p').contains(&b));
    if valid { Ok(id.to_string()) } else { Err("The extension ID format is not valid.".into()) }
}

/// Builds the browser host address (`ws://100.64.0.1:8790/host`) from the relay server address (`http://100.64.0.1:8788`).
pub fn host_ws_url(server: &str) -> Result<String, String> {
    let url = Url::parse(server.trim()).map_err(|_| "Couldn't parse the server address.".to_string())?;
    let host = url.host_str().filter(|h| !h.is_empty()).ok_or("The server address has no host.")?;
    Ok(format!("ws://{host}:{BROWSER_PORT}/host"))
}

/// `airis-browser-host.json`, which the host reads. It does not list the extension folder (the extension is read directly from the shared folder).
pub fn host_config_json(ws_url: &str) -> String {
    json!({ "server": ws_url }).to_string()
}

/// Chrome native messaging manifest. Only this extension may call the host.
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

/// Writes only when the content differs. If there is no current content, it writes.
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

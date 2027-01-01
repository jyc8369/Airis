//! 앱 업데이트 목록과 파일 제공. 약속은 `API.md`의 "업데이트" 절에 있다.
//!
//! 서버는 읽기만 한다. 게시는 `tools/publish_update.py`가 맡고, `manifest.json`을 원자적으로 바꾼다.
//! 목록에는 형식이 맞고 파일 크기가 `manifest`와 같은 플랫폼만 든다(게시 중인 것은 없는 것으로 본다).

use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde_json::{Map, Value, json};

/// 업데이트가 있을 수 있는 플랫폼과 파일 이름.
pub const PLATFORMS: [(&str, &str); 3] = [("android", "android.apk"), ("windows", "windows.exe"), ("macos", "macos.dmg")];
pub const MANIFEST: &str = "manifest.json";
/// 목록 파일의 최대 크기. 넘으면 읽지 않은 것으로 본다.
const MANIFEST_LIMIT: u64 = 64 * 1024;

/// 플랫폼 이름이 받을 수 있는 것인가에 따라 파일 이름을 준다.
pub fn file_name(platform: &str) -> Option<&'static str> {
    PLATFORMS.iter().find(|(name, _)| *name == platform).map(|(_, file)| *file)
}

/// 게시된 목록(`{"android":{...},...}`). 없거나 읽을 수 없으면 빈 객체다.
/// 각 항목은 `version`, `size`, `sha256`이고 android는 `code`가 더 있다. 파일 크기가 다르면 뺀다.
pub fn published(dir: &Path) -> io::Result<Map<String, Value>> {
    let Some(manifest) = read_manifest(dir)? else {
        return Ok(Map::new());
    };
    let mut out = Map::new();
    for (platform, file) in PLATFORMS {
        let Some(entry) = manifest.get(platform).and_then(Value::as_object) else {
            continue;
        };
        let (Some(version), Some(size), Some(sha256)) = (
            entry.get("version").and_then(Value::as_str),
            entry.get("size").and_then(Value::as_u64),
            entry.get("sha256").and_then(Value::as_str),
        ) else {
            continue;
        };
        let mut item = json!({"version": version, "size": size, "sha256": sha256});
        if platform == "android" {
            match entry.get("code").and_then(Value::as_u64) {
                Some(code) => item["code"] = json!(code),
                None => continue,
            }
        }
        if file_size(&dir.join(file)) != Some(size) {
            continue;
        }
        out.insert(platform.to_string(), item);
    }
    Ok(out)
}

/// 목록에 있는 플랫폼의 파일 크기. 없거나 일반 파일이 아니면 `None`.
pub fn file_size(path: &Path) -> Option<u64> {
    let file = open_nofollow(path).ok()?;
    let meta = file.metadata().ok()?;
    meta.is_file().then(|| meta.len())
}

/// 링크를 따라가지 않고 연다. `O_NONBLOCK`은 FIFO를 열다 멈추지 않게 한다.
pub fn open_nofollow(path: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)
}

/// `manifest.json`을 읽는다. 없으면 `None`, 너무 크거나 JSON 객체가 아니면 `None`이다.
fn read_manifest(dir: &Path) -> io::Result<Option<Map<String, Value>>> {
    let file = match open_nofollow(&dir.join(MANIFEST)) {
        Ok(file) => file,
        Err(e) if missing(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > MANIFEST_LIMIT {
        return Ok(None);
    }
    let mut bytes = Vec::new();
    file.take(MANIFEST_LIMIT + 1).read_to_end(&mut bytes)?;
    Ok(match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(map)) => Some(map),
        _ => None,
    })
}

/// 없는 것으로 볼 오류인가(없음, 링크, 폴더가 아님).
fn missing(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound || matches!(e.raw_os_error(), Some(libc::ELOOP | libc::ENOTDIR))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_platforms_only() {
        assert_eq!(file_name("android"), Some("android.apk"));
        assert_eq!(file_name("windows"), Some("windows.exe"));
        assert_eq!(file_name("macos"), Some("macos.dmg"));
        assert_eq!(file_name("linux"), None);
        assert_eq!(file_name("../android"), None);
    }
}

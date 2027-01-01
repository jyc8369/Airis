//! Serves the app update list and files. The contract is in the "Updates" section of `API.md`.
//!
//! The server only reads. Publishing is handled by `tools/publish_update.py`, which replaces `manifest.json` atomically.
//! The list includes only platforms whose entry is well formed and whose file size matches `manifest` (a platform being published is treated as absent).

use std::fs;
use std::io::{self, Read};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use serde_json::{Map, Value, json};

/// The platforms that may have updates, and their file names.
pub const PLATFORMS: [(&str, &str); 3] = [("android", "android.apk"), ("windows", "windows.exe"), ("macos", "macos.dmg")];
pub const MANIFEST: &str = "manifest.json";
/// Maximum size of the list file. If it is larger, it is treated as not read.
const MANIFEST_LIMIT: u64 = 64 * 1024;

/// Gives the file name depending on whether the platform name is one that is accepted.
pub fn file_name(platform: &str) -> Option<&'static str> {
    PLATFORMS.iter().find(|(name, _)| *name == platform).map(|(_, file)| *file)
}

/// The published list (`{"android":{...},...}`). If it is absent or cannot be read, an empty object.
/// Each entry has `version`, `size`, and `sha256`, and android has a `code` in addition. Entries whose file size differs are dropped.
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

/// The file size for a platform in the list. `None` if it is missing or not a regular file.
pub fn file_size(path: &Path) -> Option<u64> {
    let file = open_nofollow(path).ok()?;
    let meta = file.metadata().ok()?;
    meta.is_file().then(|| meta.len())
}

/// Opens without following links. `O_NONBLOCK` keeps opening a FIFO from hanging.
pub fn open_nofollow(path: &Path) -> io::Result<fs::File> {
    fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path)
}

/// Reads `manifest.json`. `None` if it is absent, too large, or not a JSON object.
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

/// Is this an error that should be treated as missing (not found, a link, or not a folder)?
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

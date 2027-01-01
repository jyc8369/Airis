//! Order of decision, verification and replacement for auto-update (spec: GET /v1/updates). The screen and OS calls are handled by src-tauri.
use std::cmp::Ordering;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::contract::compare;

/// The largest file that can be downloaded. Larger files are not downloaded.
pub const MAX_BYTES: u64 = 512 * 1024 * 1024;
/// If the same version has been tried this many times, no more tries (prevents a loop that continues after restarts).
pub const MAX_TRIES: u32 = 2;

/// One platform item announced by the server.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
pub struct Entry {
    pub version: String,
    /// Android versionCode. Desktop has none.
    #[serde(default)]
    pub code: Option<u64>,
    pub size: u64,
    pub sha256: String,
}

/// Reply of GET /v1/updates. Platforms that are not published have no key.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Manifest {
    #[serde(default)]
    pub android: Option<Entry>,
    #[serde(default)]
    pub windows: Option<Entry>,
    #[serde(default)]
    pub macos: Option<Entry>,
}

impl Manifest {
    /// Reads the server reply (JSON value). If the shape is wrong, None (treated as no update).
    pub fn from_value(value: &serde_json::Value) -> Option<Manifest> {
        serde_json::from_value(value.clone()).ok()
    }

    pub fn entry(&self, key: &str) -> Option<&Entry> {
        match key {
            "android" => self.android.as_ref(),
            "windows" => self.windows.as_ref(),
            "macos" => self.macos.as_ref(),
            _ => None,
        }
    }
}

/// Desktop decision: a new version only when the server version is greater than the current one in an A.B.C comparison. Never downgrades.
pub fn newer_desktop(current: &str, offered: &str) -> bool {
    compare(offered, current) == Some(Ordering::Greater)
}

/// Android decision: only when the server code is greater than the installed versionCode.
pub fn newer_code(installed: u64, offered: u64) -> bool {
    offered > installed
}

/// Among the items the server gives, returns only those newer than the current version.
pub fn offered<'a>(current: &str, entry: Option<&'a Entry>) -> Option<&'a Entry> {
    entry.filter(|e| newer_desktop(current, &e.version))
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Downloaded content is used only if it matches the item's size and sha256.
pub fn check_bytes(bytes: &[u8], entry: &Entry) -> Result<(), String> {
    if bytes.len() as u64 != entry.size {
        return Err("The downloaded file size does not match the server's information.".into());
    }
    if sha256_hex(bytes) != entry.sha256.trim().to_ascii_lowercase() {
        return Err("The downloaded file failed verification.".into());
    }
    Ok(())
}

/// Finds the TeamIdentifier value in the output of `codesign -dv --verbose=4` (standard error).
pub fn team_id(codesign_output: &str) -> Option<String> {
    codesign_output
        .lines()
        .find_map(|line| line.trim().strip_prefix("TeamIdentifier="))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Replaces only when the new app's Team ID matches the current app's. Both must be known.
pub fn same_team(current: Option<&str>, new: Option<&str>) -> bool {
    matches!((current, new), (Some(a), Some(b)) if a == b)
}

/// How many times the same version was tried. Kept in a file so the count continues after restarts.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
pub struct Attempts {
    pub version: String,
    pub tries: u32,
}

impl Attempts {
    pub fn may_try(&self, version: &str) -> bool {
        self.version != version || self.tries < MAX_TRIES
    }

    pub fn record(&mut self, version: &str) {
        if self.version == version {
            self.tries += 1;
        } else {
            self.version = version.to_string();
            self.tries = 1;
        }
    }

    /// If it cannot be read, it is treated as an empty record.
    pub fn parse(text: &str) -> Attempts {
        serde_json::from_str(text).unwrap_or_default()
    }

    pub fn to_text(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// Replace: moves `target` to `backup` and places `staged` where `target` was.
/// If the second step fails, puts `target` back in place.
pub fn swap(target: &Path, staged: &Path, backup: &Path) -> io::Result<()> {
    std::fs::rename(target, backup)?;
    if let Err(e) = std::fs::rename(staged, target) {
        let _ = std::fs::rename(backup, target);
        return Err(e);
    }
    Ok(())
}

/// Rolls back if the run after replacement fails: the new one goes back to `staged`, the old one to `target`.
pub fn reverse(target: &Path, staged: &Path, backup: &Path) -> io::Result<()> {
    std::fs::rename(target, staged)?;
    if let Err(e) = std::fs::rename(backup, target) {
        let _ = std::fs::rename(staged, target);
        return Err(e);
    }
    Ok(())
}

//! Order of decision, verification and replacement for desktop auto-update. The source is GitHub Releases (not the relay).
//! The screen and OS calls are handled by src-tauri; the HTTP calls are in `github`.
use std::cmp::Ordering;
use std::io;
use std::path::Path;

use reqwest::Url;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::contract::compare;

/// The largest file that can be downloaded. Larger files are not downloaded.
pub const MAX_BYTES: u64 = 512 * 1024 * 1024;
/// Upper limit for the SHA256SUMS file (a few hundred bytes in practice).
pub const MAX_SUMS_BYTES: u64 = 1024 * 1024;
/// If the same version has been tried this many times, no more tries (prevents a loop that continues after restarts).
pub const MAX_TRIES: u32 = 2;
/// GitHub API base. Release builds always use this address.
pub const GITHUB_API: &str = "https://api.github.com";
/// Path of the release list for this repository.
pub const RELEASES_PATH: &str = "/repos/jyc8369/Airis/releases?per_page=50";
/// Name of the checksum file made by .github/workflows/release.yml.
pub const SUMS_NAME: &str = "SHA256SUMS.txt";

/// One file attached to a release (GitHub's asset object; only the fields used here).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Asset {
    pub name: String,
    pub size: u64,
    pub browser_download_url: String,
}

/// One release (GitHub's release object; only the fields used here).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<Asset>,
}

/// The release chosen for this platform, with the two assets needed to install it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chosen {
    pub version: String,
    pub file: Asset,
    pub sums: Asset,
}

/// What is needed to verify one downloaded file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Entry {
    pub version: String,
    pub size: u64,
    pub sha256: String,
}

/// Desktop decision: a new version only when the offered version is greater than the current one in an A.B.C comparison. Never downgrades.
pub fn newer_desktop(current: &str, offered: &str) -> bool {
    compare(offered, current) == Some(Ordering::Greater)
}

/// Reads the release list reply. An item that does not fit is skipped, so one odd release does not hide the others.
pub fn parse_releases(value: &Value) -> Vec<Release> {
    value
        .as_array()
        .map(|items| items.iter().filter_map(|item| serde_json::from_value(item.clone()).ok()).collect())
        .unwrap_or_default()
}

/// Exactly A.B.C with numbers only.
fn is_version(text: &str) -> bool {
    let parts: Vec<&str> = text.split('.').collect();
    parts.len() == 3 && parts.iter().all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
}

/// Version for this platform from a tag: `<platform>-vA.B.C`, or the all-bundle tag `vA.B.C`. None for other tags.
pub fn tag_version(tag: &str, platform: &str) -> Option<String> {
    let text = tag
        .strip_prefix(&format!("{platform}-v"))
        .or_else(|| tag.strip_prefix('v'))?;
    is_version(text).then(|| text.to_string())
}

/// The platform's file suffix in the release: `airis-<tag>-<suffix>`.
pub fn platform_suffix(platform: &str) -> Option<&'static str> {
    match platform {
        "windows" => Some("windows-x64.exe"),
        "macos" => Some("macos-universal.dmg"),
        _ => None,
    }
}

/// Picks the newest non-draft, non-prerelease release that is newer than `current` and has both the platform file
/// and the checksum file. Releases missing either are skipped. Ties keep the one listed first (newest).
pub fn choose(releases: &[Release], platform: &str, current: &str) -> Option<Chosen> {
    let suffix = platform_suffix(platform)?;
    let mut best: Option<Chosen> = None;
    for release in releases.iter().filter(|r| !r.draft && !r.prerelease) {
        let Some(version) = tag_version(&release.tag_name, platform) else { continue };
        if !newer_desktop(current, &version) {
            continue;
        }
        let file_name = format!("airis-{}-{suffix}", release.tag_name);
        let Some(file) = release.assets.iter().find(|a| a.name == file_name) else { continue };
        let Some(sums) = release.assets.iter().find(|a| a.name == SUMS_NAME) else { continue };
        let is_newer = match &best {
            None => true,
            Some(b) => compare(&version, &b.version) == Some(Ordering::Greater),
        };
        if is_newer {
            best = Some(Chosen { version, file: file.clone(), sums: sums.clone() });
        }
    }
    best
}

/// Finds the sha256 for `file` in sha256sum output (`<hex>  <name>` or `<hex> *<name>`). None if missing or malformed.
pub fn sums_lookup(text: &str, file: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let (hash, rest) = line.trim_end().split_once(' ')?;
        let name = rest.strip_prefix(' ').or_else(|| rest.strip_prefix('*'))?;
        let ok = name == file && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
        ok.then(|| hash.to_ascii_lowercase())
    })
}

/// Builds the entry to verify the chosen file against, using the checksum list. Err when the list has no line for it.
pub fn entry_for(chosen: &Chosen, sums_text: &str) -> Result<Entry, String> {
    let sha256 = sums_lookup(sums_text, &chosen.file.name)
        .ok_or_else(|| "The release does not list a checksum for this file.".to_string())?;
    Ok(Entry { version: chosen.version.clone(), size: chosen.file.size, sha256 })
}

/// Download addresses are used only over https from github.com or *.githubusercontent.com.
/// `local` is the address of the debug-only test server (AIRIS_RELEASES_API); its origin is also allowed. Release builds pass None.
pub fn download_allowed(url: &str, local: Option<&str>) -> bool {
    let Ok(parsed) = Url::parse(url) else { return false };
    if parsed.scheme() == "https" && parsed.username().is_empty() && parsed.password().is_none() {
        if let Some(host) = parsed.host_str() {
            if host == "github.com" || host.ends_with(".githubusercontent.com") {
                return true;
            }
        }
    }
    match local.and_then(|l| Url::parse(l).ok()) {
        Some(base) => parsed.origin() == base.origin(),
        None => false,
    }
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Downloaded content is used only if it matches the file's size and sha256.
pub fn check_bytes(bytes: &[u8], entry: &Entry) -> Result<(), String> {
    if bytes.len() as u64 != entry.size {
        return Err("The downloaded file size does not match the release information.".into());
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

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn asset(name: &str) -> Asset {
        Asset { name: name.into(), size: 10, browser_download_url: format!("https://github.com/x/{name}") }
    }

    fn release(tag: &str, draft: bool, prerelease: bool, files: &[&str]) -> Release {
        Release {
            tag_name: tag.into(),
            draft,
            prerelease,
            assets: files.iter().map(|f| asset(f)).collect(),
        }
    }

    /// A complete release for `tag`: windows file, macos file and the checksum list.
    fn complete(tag: &str) -> Release {
        let win = format!("airis-{tag}-windows-x64.exe");
        let mac = format!("airis-{tag}-macos-universal.dmg");
        release(tag, false, false, &[&win, &mac, SUMS_NAME])
    }

    #[test]
    fn tag_versions_per_platform() {
        assert_eq!(tag_version("windows-v0.1.13", "windows").as_deref(), Some("0.1.13"));
        assert_eq!(tag_version("macos-v0.1.13", "windows"), None, "other platform's tag");
        assert_eq!(tag_version("v0.2.0", "windows").as_deref(), Some("0.2.0"), "all-bundle tag");
        assert_eq!(tag_version("v0.2", "windows"), None, "two numbers only");
        assert_eq!(tag_version("windows-v0.1.x", "windows"), None);
        assert_eq!(tag_version("server-v0.2.1", "windows"), None);
        assert_eq!(tag_version("v1..2", "windows"), None);
    }

    #[test]
    fn release_list_skips_broken_items() {
        let value = json!([
            {"tag_name": "windows-v0.1.13", "draft": false, "prerelease": false, "assets": []},
            {"draft": false},
            "not an object",
            {"tag_name": "v0.2.0"}
        ]);
        let list = parse_releases(&value);
        assert_eq!(list.len(), 2, "items without a tag are skipped");
        assert!(!list[1].draft && list[1].assets.is_empty(), "missing fields take their defaults");
        assert!(parse_releases(&json!({"message": "Not Found"})).is_empty(), "not a list");
    }

    #[test]
    fn choose_takes_the_newest_complete_release() {
        let list = vec![complete("windows-v0.1.14"), complete("windows-v0.1.13"), complete("v0.1.15")];
        let got = choose(&list, "windows", "0.1.12").unwrap();
        assert_eq!(got.version, "0.1.15", "the all-bundle tag counts too");
        assert_eq!(got.file.name, "airis-v0.1.15-windows-x64.exe");
        assert_eq!(got.sums.name, SUMS_NAME);
    }

    #[test]
    fn choose_never_downgrades_or_repeats() {
        let list = vec![complete("windows-v0.1.12")];
        assert_eq!(choose(&list, "windows", "0.1.12"), None, "same version");
        assert_eq!(choose(&list, "windows", "0.1.13"), None, "older version");
        assert_eq!(choose(&[complete("windows-v0.1.13")], "windows", "0.1.9").unwrap().version, "0.1.13");
    }

    #[test]
    fn choose_ignores_drafts_and_prereleases() {
        let draft = release("windows-v0.2.0", true, false, &["airis-windows-v0.2.0-windows-x64.exe", SUMS_NAME]);
        let pre = release("windows-v0.3.0", false, true, &["airis-windows-v0.3.0-windows-x64.exe", SUMS_NAME]);
        assert_eq!(choose(&[draft, pre], "windows", "0.1.12"), None);
    }

    #[test]
    fn choose_needs_the_platform_file_and_the_checksums() {
        let no_sums = release("windows-v0.1.13", false, false, &["airis-windows-v0.1.13-windows-x64.exe"]);
        let no_file = release("windows-v0.1.13", false, false, &[SUMS_NAME, "airis-windows-v0.1.13-macos-universal.dmg"]);
        let wrong_tag_file = release("windows-v0.1.13", false, false, &["airis-windows-v0.1.12-windows-x64.exe", SUMS_NAME]);
        assert_eq!(choose(&[no_sums, no_file, wrong_tag_file], "windows", "0.1.12"), None);
    }

    #[test]
    fn choose_picks_the_platform_file() {
        let got = choose(&[complete("macos-v0.1.13")], "macos", "0.1.12").unwrap();
        assert_eq!(got.file.name, "airis-macos-v0.1.13-macos-universal.dmg");
        assert_eq!(choose(&[complete("macos-v0.1.13")], "linux", "0.1.12"), None, "no file for this platform");
    }

    #[test]
    fn sums_lookup_reads_both_formats() {
        let text = format!("{}  airis-x.exe\n{} *airis-y.dmg\nshort  airis-z.exe\n", "A".repeat(64), "b".repeat(64));
        assert_eq!(sums_lookup(&text, "airis-x.exe"), Some("a".repeat(64)), "lower-cased");
        assert_eq!(sums_lookup(&text, "airis-y.dmg"), Some("b".repeat(64)), "binary-mode star");
        assert_eq!(sums_lookup(&text, "airis-z.exe"), None, "malformed hash");
        assert_eq!(sums_lookup(&text, "missing.exe"), None);
        assert_eq!(sums_lookup("", "airis-x.exe"), None);
    }

    #[test]
    fn entry_for_uses_the_listed_checksum() {
        let chosen = choose(&[complete("windows-v0.1.13")], "windows", "0.1.12").unwrap();
        let hash = "c".repeat(64);
        let entry = entry_for(&chosen, &format!("{hash}  airis-windows-v0.1.13-windows-x64.exe\n")).unwrap();
        assert_eq!(entry, Entry { version: "0.1.13".into(), size: 10, sha256: hash });
        assert!(entry_for(&chosen, "").is_err(), "no checksum means no install");
    }

    #[test]
    fn verify_checks_size_and_hash() {
        let good = b"airis binary".to_vec();
        let e = Entry { version: "0.1.13".into(), size: good.len() as u64, sha256: sha256_hex(&good) };
        assert!(check_bytes(&good, &e).is_ok());
        assert!(check_bytes(&good[..5], &e).is_err(), "size differs");
        let mut bad = good.clone();
        bad[0] ^= 1;
        assert!(check_bytes(&bad, &e).is_err(), "content differs");
        let upper = Entry { sha256: e.sha256.to_ascii_uppercase(), ..e.clone() };
        assert!(check_bytes(&good, &upper).is_ok(), "case of the checksum does not matter");
    }

    #[test]
    fn download_only_from_github_over_https() {
        assert!(download_allowed("https://github.com/jyc8369/Airis/releases/download/x/a.exe", None));
        assert!(download_allowed("https://objects.githubusercontent.com/github-production/a.exe", None));
        assert!(download_allowed("https://release-assets.githubusercontent.com/a", None));
        assert!(!download_allowed("http://github.com/a.exe", None), "plain http is refused");
        assert!(!download_allowed("https://evil.example.com/a.exe", None));
        assert!(!download_allowed("https://github.com.evil.example/a.exe", None));
        assert!(!download_allowed("https://user@github.com/a.exe", None), "credentials are refused");
        assert!(!download_allowed("not a url", None));
        assert!(!download_allowed("https://api.github.com/repos", None), "the API host is not a download host");
    }

    #[test]
    fn local_test_origin_is_allowed_only_when_given() {
        let local = Some("http://127.0.0.1:8788");
        assert!(download_allowed("http://127.0.0.1:8788/downloads/a.exe", local));
        assert!(!download_allowed("http://127.0.0.1:9999/a.exe", local), "another port");
        assert!(!download_allowed("http://example.com/a.exe", local));
        assert!(!download_allowed("http://127.0.0.1:8788/a.exe", None), "not allowed without the test address");
    }
}

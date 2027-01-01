//! The `update` request: verify the whole package first, then back up the folder to `<dir>.prev`,
//! write the files in place, and restore from `.prev` if anything fails.

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use base64::Engine;
use serde_json::Value;
use sha2::{Digest, Sha256};

struct Entry {
    rel: String,
    data: Vec<u8>,
}

/// Install a package into `dir`. Returns the installed version.
pub fn install(dir: &Path, package: &Value) -> Result<String, String> {
    // Nothing on disk is touched until every check has passed.
    let (version, entries) = verify(package)?;
    let name = dir
        .file_name()
        .ok_or("extension_dir has no folder name")?
        .to_string_lossy()
        .into_owned();
    let prev = dir.with_file_name(format!("{name}.prev"));

    fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    if prev.exists() {
        fs::remove_dir_all(&prev).map_err(|e| format!("cannot clear {}: {e}", prev.display()))?;
    }
    fs::create_dir_all(&prev).map_err(|e| format!("cannot create {}: {e}", prev.display()))?;
    if let Err(e) = copy_into(dir, &prev) {
        let _ = fs::remove_dir_all(&prev);
        return Err(format!("backup failed: {e}"));
    }

    match apply(dir, &entries) {
        Ok(()) => Ok(version),
        Err(e) => {
            let restored = restore(dir, &prev);
            Err(match restored {
                Ok(()) => format!("{e}; previous files restored"),
                Err(r) => format!("{e}; restore also failed: {r}"),
            })
        }
    }
}

/// Check the package and decode it. Returns `(version, files)`.
fn verify(package: &Value) -> Result<(String, Vec<Entry>), String> {
    let version = package
        .get("version")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .ok_or("package has no version")?
        .to_string();
    let files = package
        .get("files")
        .and_then(Value::as_array)
        .filter(|f| !f.is_empty())
        .ok_or("package has no files")?;
    let mut seen = HashSet::new();
    let mut entries = Vec::with_capacity(files.len());
    for file in files {
        let path = file.get("path").and_then(Value::as_str).ok_or("file has no path")?;
        let sha = file.get("sha256").and_then(Value::as_str).ok_or("file has no sha256")?;
        let data = file.get("data").and_then(Value::as_str).ok_or("file has no data")?;
        valid_path(path)?;
        if !seen.insert(path.to_string()) {
            return Err(format!("duplicate path {path}"));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(data)
            .map_err(|e| format!("bad base64 for {path}: {e}"))?;
        if !hex(&Sha256::digest(&bytes)).eq_ignore_ascii_case(sha) {
            return Err(format!("sha256 mismatch for {path}"));
        }
        entries.push(Entry { rel: path.to_string(), data: bytes });
    }
    let manifest = entries
        .iter()
        .find(|e| e.rel == "manifest.json")
        .ok_or("package has no manifest.json")?;
    let manifest: Value = serde_json::from_slice(&manifest.data).map_err(|e| format!("manifest.json is not JSON: {e}"))?;
    if manifest.get("version").and_then(Value::as_str) != Some(version.as_str()) {
        return Err("manifest.json version does not match the package version".to_string());
    }
    Ok((version, entries))
}

/// Accept only plain relative paths: no absolute, no `..`, no backslash, no drive letter.
pub fn valid_path(path: &str) -> Result<(), String> {
    let bad = || Err(format!("unsafe path in package: {path:?}"));
    if path.is_empty() || path.len() > 512 || path.starts_with('/') {
        return bad();
    }
    if path.contains('\\') || path.contains(':') || path.contains('\0') {
        return bad();
    }
    for part in path.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return bad();
        }
    }
    Ok(())
}

fn apply(dir: &Path, entries: &[Entry]) -> Result<(), String> {
    let keep: HashSet<&str> = entries.iter().map(|e| e.rel.as_str()).collect();
    prune(dir, "", &keep).map_err(|e| format!("cannot remove old files: {e}"))?;
    for entry in entries {
        let target = join(dir, &entry.rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        fs::write(&target, &entry.data).map_err(|e| format!("cannot write {}: {e}", target.display()))?;
    }
    Ok(())
}

/// Delete files under `dir` whose relative path is not in `keep`, then empty folders.
fn prune(dir: &Path, rel: &str, keep: &HashSet<&str>) -> io::Result<()> {
    let here = if rel.is_empty() { dir.to_path_buf() } else { join(dir, rel) };
    for entry in fs::read_dir(&here)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let child_rel = if rel.is_empty() { name } else { format!("{rel}/{name}") };
        let file_type = entry.file_type()?;
        if file_type.is_dir() {
            prune(dir, &child_rel, keep)?;
            if fs::read_dir(entry.path())?.next().is_none() {
                fs::remove_dir(entry.path())?;
            }
        } else if !keep.contains(child_rel.as_str()) {
            fs::remove_file(entry.path())?;
        }
    }
    Ok(())
}

/// Copy the contents of `src` into `dst` (both must exist).
fn copy_into(src: &Path, dst: &Path) -> io::Result<()> {
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let target = dst.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            fs::create_dir_all(&target)?;
            copy_into(&entry.path(), &target)?;
        } else if entry.file_type()?.is_file() {
            fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

/// Make `dir` hold exactly the contents of `prev`. The folder itself stays (Chrome holds it).
fn restore(dir: &Path, prev: &Path) -> Result<(), String> {
    for entry in fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let result = if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        result.map_err(|e| format!("cannot remove {}: {e}", path.display()))?;
    }
    copy_into(prev, dir).map_err(|e| e.to_string())
}

fn join(dir: &Path, rel: &str) -> PathBuf {
    let mut path = dir.to_path_buf();
    for part in rel.split('/') {
        path.push(part);
    }
    path
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::valid_path;

    #[test]
    fn only_plain_relative_paths_pass() {
        for ok in ["manifest.json", "sub/x.js", "a/b/c.png"] {
            assert!(valid_path(ok).is_ok(), "{ok}");
        }
        for bad in ["", "/abs.js", "../up.js", "a/../b.js", "a\\b.js", "C:x.js", "a//b.js", "./x.js", "a/", "x\0y"] {
            assert!(valid_path(bad).is_err(), "{bad:?}");
        }
    }
}

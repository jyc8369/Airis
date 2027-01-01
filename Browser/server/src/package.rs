//! Builds the `update` package from `AIRIS_BROWSER_EXTENSION_DIR`.

use std::fs;
use std::path::{Path, PathBuf};

use base64::Engine;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Read every regular file under `dir` into a package: `{version, files:[{path, sha256, data}]}`.
/// `version` comes from `manifest.json`. Paths use `/` and are sorted.
pub fn build(dir: &Path) -> Result<Value, String> {
    let manifest_text = fs::read_to_string(dir.join("manifest.json"))
        .map_err(|e| format!("cannot read manifest.json in {}: {e}", dir.display()))?;
    let manifest: Value = serde_json::from_str(&manifest_text).map_err(|e| format!("manifest.json is not JSON: {e}"))?;
    let version = manifest
        .get("version")
        .and_then(Value::as_str)
        .filter(|v| !v.is_empty())
        .ok_or("manifest.json has no version")?
        .to_string();

    let mut found: Vec<(String, PathBuf)> = Vec::new();
    collect(dir, "", &mut found)?;
    found.sort();
    let mut files = Vec::with_capacity(found.len());
    for (rel, path) in found {
        let data = fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        files.push(json!({
            "path": rel,
            "sha256": hex(&Sha256::digest(&data)),
            "data": base64::engine::general_purpose::STANDARD.encode(&data),
        }));
    }
    Ok(json!({ "version": version, "files": files }))
}

fn collect(dir: &Path, prefix: &str, out: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let file_type = entry.file_type().map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
        if file_type.is_dir() {
            collect(&entry.path(), &rel, out)?;
        } else if file_type.is_file() {
            out.push((rel, entry.path()));
        }
    }
    Ok(())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

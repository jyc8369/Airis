//! Send local files as attachments to the current assistant reply.
use airis_relay::attachments::{MAX_BYTES, MAX_FILES};
use std::fs;
use std::io::{ErrorKind, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

fn forbidden(path: &Path, roots: &[PathBuf]) -> bool {
    roots.iter().any(|root| path.starts_with(root))
        || path
            .strip_prefix("/etc")
            .ok()
            .and_then(|p| p.iter().next())
            .is_some_and(|part| part.to_string_lossy().starts_with("airis"))
}

fn read_file(path: &Path, roots: &[PathBuf]) -> std::io::Result<Vec<u8>> {
    let invalid = || {
        std::io::Error::new(
            ErrorKind::InvalidInput,
            "restricted path or non-regular file",
        )
    };
    if forbidden(&std::path::absolute(path)?, roots) {
        return Err(invalid());
    }
    let canonical = path.canonicalize()?;
    if forbidden(&canonical, roots) || !fs::symlink_metadata(path)?.is_file() {
        return Err(invalid());
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(&canonical)?;
    let opened = fs::read_link(format!("/proc/self/fd/{}", file.as_raw_fd()))?;
    if forbidden(&opened, roots) || !file.metadata()?.is_file() {
        return Err(invalid());
    }
    let mut data = Vec::new();
    file.take(MAX_BYTES as u64 + 1).read_to_end(&mut data)?;
    if data.is_empty() || data.len() > MAX_BYTES {
        return Err(std::io::Error::new(
            ErrorKind::InvalidInput,
            "file must be between 1 byte and 20 MB",
        ));
    }
    Ok(data)
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let paths: Vec<_> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if paths.is_empty() || paths == [PathBuf::from("--help")] {
        println!("Usage: airis-send <path>... (up to 10 files, 20 MB each)");
        return Ok(());
    }
    if paths.len() > MAX_FILES {
        return Err("too many files".into());
    }
    let url = std::env::var("AIRIS_RELAY_URL")?;
    let token = std::env::var("AIRIS_SEND_TOKEN")?;
    let mut roots = Vec::new();
    for key in ["AIRIS_SEND_STATE", "AIRIS_SEND_ATTACHMENTS"] {
        let path = PathBuf::from(std::env::var_os(key).ok_or("missing relay directory")?);
        roots.push(std::path::absolute(&path)?);
        if let Ok(canonical) = path.canonicalize() {
            roots.push(canonical);
        }
    }
    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(std::time::Duration::from_secs(60))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    for path in paths {
        let data = read_file(&path, &roots)?;
        let name = path
            .file_name()
            .ok_or("missing filename")?
            .to_string_lossy();
        let encoded: String = name.bytes().map(|byte| format!("%{byte:02X}")).collect();
        let response = client
            .post(format!(
                "{}/v1/agent-attachments?name={encoded}",
                url.trim_end_matches('/')
            ))
            .header("x-airis-send-token", &token)
            .header("content-type", "application/octet-stream")
            .body(data)
            .send()
            .await?
            .error_for_status()?;
        let file: airis_relay::attachments::Attached = response.json().await?;
        println!("Sent {}", file.name);
    }
    Ok(())
}

#[tokio::main]
async fn main() -> std::process::ExitCode {
    match run().await {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("airis-send: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}

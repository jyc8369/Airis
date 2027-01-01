use std::fs;
use std::path::{Path, PathBuf};

/// 저장소 안의 브라우저 도구 산출물. 앱 exe 안에 넣는다.
const HOST_EXE_REL: &str = "../../Browser/target/release/airis-browser-host.exe";
const EXTENSION_REL: &str = "../../Browser/extension";

fn main() {
    tauri_build::build();

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let windows = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    let release = std::env::var("PROFILE").is_ok_and(|p| p == "release");

    let host = manifest_dir.join(HOST_EXE_REL);
    let extension = manifest_dir.join(EXTENSION_REL);

    // 호스트 exe나 확장 파일이 바뀌면 앱을 다시 묶는다.
    println!("cargo:rerun-if-changed={}", host.display());
    println!("cargo:rerun-if-changed={}", extension.display());
    println!("cargo:rerun-if-changed=build.rs");

    let host_exists = windows && host.is_file();
    if windows && release && !host_exists {
        panic!(
            "Windows 릴리스 빌드에는 airis-browser-host.exe가 필요합니다. \
             먼저 `cd Browser && cargo build --release -p airis-browser-host`를 실행하세요. \
             찾은 경로: {}",
            host.display()
        );
    }

    // Windows가 아니면 아무것도 넣지 않는다(macOS 빌드 내용은 그대로 둔다).
    let mut files = Vec::new();
    if windows && extension.is_dir() {
        collect(&extension, &extension, &mut files);
    }
    files.sort();

    let mut code = String::from("// 자동 생성(build.rs). 직접 고치지 마세요.\n");
    if host_exists {
        code.push_str(&format!(
            "pub static HOST_EXE: Option<&[u8]> = Some(include_bytes!({:?}));\n",
            host.display().to_string()
        ));
    } else {
        code.push_str("pub static HOST_EXE: Option<&[u8]> = None;\n");
    }
    code.push_str("pub static EXTENSION: &[(&str, &[u8])] = &[\n");
    for (rel, abs) in &files {
        println!("cargo:rerun-if-changed={}", abs.display());
        code.push_str(&format!(
            "    ({:?}, include_bytes!({:?})),\n",
            rel,
            abs.display().to_string()
        ));
    }
    code.push_str("];\n");
    fs::write(out_dir.join("embedded.rs"), code).unwrap();
}

/// 확장 폴더 아래 모든 파일을 `(슬래시 경로, 절대 경로)`로 모은다.
fn collect(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) {
    println!("cargo:rerun-if-changed={}", dir.display());
    for entry in fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect(root, &path, out);
        } else {
            let rel = path.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/");
            out.push((rel, path));
        }
    }
}

use std::fs;
use std::path::PathBuf;

/// Browser tool build output in the repository (host exe). Put inside the app exe. The extension is not included.
const HOST_EXE_REL: &str = "../../Browser/target/release/airis-browser-host.exe";

fn main() {
    tauri_build::build();

    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let windows = std::env::var("CARGO_CFG_TARGET_OS").is_ok_and(|os| os == "windows");
    let release = std::env::var("PROFILE").is_ok_and(|p| p == "release");

    let host = manifest_dir.join(HOST_EXE_REL);

    // Rebundles the app when the host exe changes.
    println!("cargo:rerun-if-changed={}", host.display());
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

    let mut code = String::from("// 자동 생성(build.rs). 직접 고치지 마세요.\n");
    if host_exists {
        code.push_str(&format!(
            "pub static HOST_EXE: Option<&[u8]> = Some(include_bytes!({:?}));\n",
            host.display().to_string()
        ));
    } else {
        code.push_str("pub static HOST_EXE: Option<&[u8]> = None;\n");
    }
    fs::write(out_dir.join("embedded.rs"), code).unwrap();
}

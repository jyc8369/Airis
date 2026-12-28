# Airis 데스크톱 앱

릴레이(`Relay/API.md`)에 붙는 채팅 앱입니다. Tauri 2(Rust)이며 Windows와 macOS가 같은 코드를 씁니다.

## 구성

| 경로 | 내용 |
|---|---|
| `core/` | 릴레이 HTTP 호출, SSE 다시 연결, 마크다운 해석. 화면 없이 시험합니다 |
| `src-tauri/` | 창, 토큰 보관, 알림, 화면이 부르는 명령 |
| `ui/` | HTML/CSS/JS. 빌드 도구 없이 그대로 앱에 담깁니다 |
| `tools/` | 가짜 릴레이, 아이콘 생성, 리눅스 전체 시험 |

- 모든 HTTP 요청은 Rust가 합니다. 웹 화면은 저장된 토큰을 읽을 수 없습니다.
- 토큰은 Windows 자격 증명 관리자 / macOS 키체인에 서버 주소별로 저장합니다. 주소를 바꾸면 다시 입력합니다.
- 서버 주소는 앱 설정 폴더의 `config.json`에 둡니다. 기본값은 없습니다.

## 사용

처음 실행하면 설정 창에서 릴레이 서버 주소(예: `http://100.64.0.1:8788`, 서버의 Tailscale IP)와 토큰을 입력합니다. Tailscale이 켜져 있어야 합니다.

| 키 | 동작 |
|---|---|
| Enter / Shift+Enter | 보내기(작업 중이면 그 작업에 덧붙임) / 줄 바꿈 |
| Ctrl+N (macOS ⌘N) | 새 대화 |
| Esc 또는 Ctrl+. (⌘.) | 중지 |

창이 앞에 있지 않을 때 작업이 끝나면 운영체제 알림이 뜹니다.

## 시험

```sh
cargo test -p airis-core
node --test tests/state.test.js
# 리눅스 전체 시험 (webkit2gtk-driver, xvfb, gnome-keyring 필요. 잠금을 푼 키링이 있는 세션에서)
cargo build -p airis && xvfb-run -a python3 tools/e2e.py /tmp/shots
```

## Windows 빌드 (Debian에서 교차 빌드)

```sh
sudo apt install clang lld llvm
rustup target add x86_64-pc-windows-msvc
cargo install --locked cargo-xwin
export PATH="/usr/lib/llvm-19/bin:$PATH" XWIN_ACCEPT_LICENSE=1   # Microsoft CRT/SDK 라이선스에 동의
cargo xwin build --release -p airis --target x86_64-pc-windows-msvc
cp target/x86_64-pc-windows-msvc/release/Airis.exe dist/
```

`Airis.exe` 한 파일로 실행됩니다. Windows 11에 있는 WebView2를 씁니다. `RUSTFLAGS`에 `+crt-static`을 넣지 마세요(tauri-build가 이미 vcruntime을 정적으로 넣으며, 함께 쓰면 링크가 실패합니다).

## macOS 빌드 (Mac에서)

아직 빌드하거나 실행해 보지 않았습니다.

1. Xcode 명령줄 도구를 설치합니다: `xcode-select --install`
2. Rust를 설치합니다: `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh` (끝나면 새 터미널)
3. Tauri CLI를 설치합니다: `cargo install tauri-cli --version "^2" --locked`
4. 이 저장소를 Mac으로 가져옵니다(`dist/`, `target/`은 필요 없습니다).
5. 저장소 폴더에서 빌드합니다:
   ```sh
   cd DesktopApp/src-tauri
   cargo tauri build --bundles app,dmg
   ```
   Intel과 Apple Silicon 겸용은 `rustup target add x86_64-apple-darwin aarch64-apple-darwin` 뒤에 `--target universal-apple-darwin`을 붙입니다.
6. 결과는 `target/release/bundle/macos/Airis.app`과 `target/release/bundle/dmg/`에 있습니다(겸용은 `target/universal-apple-darwin/release/bundle/`).
7. `Airis.app`을 응용 프로그램 폴더로 옮겨 실행합니다. 서명하지 않은 앱이므로 다른 Mac에 복사하면 `xattr -dr com.apple.quarantine /Applications/Airis.app`이 필요할 수 있습니다.
8. 첫 실행에서 알림을 허용하고, 키체인 접근을 물으면 "항상 허용"을 누릅니다. 다시 빌드하면 서명이 달라져 또 물을 수 있습니다.

확인할 것: 한글 입력 중 Enter가 한 번만 보내는지, ⌘N과 ⌘. 단축키, 알림, 키체인 저장.

알림은 `.app` 번들로 실행해야 제대로 뜹니다(`cargo tauri dev`나 맨 실행 파일은 다를 수 있습니다).

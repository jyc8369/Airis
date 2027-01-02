# Airis desktop app

A chat app that connects to the relay (`Relay/API.md`). Built with Tauri 2 (Rust); Windows and macOS share the same code.

## Layout

| Path | Contents |
|---|---|
| `core/` | Relay HTTP calls, SSE reconnection, Markdown parsing. Tested without a screen |
| `src-tauri/` | Window, server address storage, notifications, commands the screen calls |
| `ui/` | HTML/CSS/JS. Goes into the app as-is, with no build tool |
| `tools/` | Fake relay, icon generation, full Linux test run |

- All HTTP requests are made by Rust.
- No authentication token is used. Access is limited by the Tailscale address. Having only the server address is enough to connect.
- The server address is stored in `config.json` in the app's settings folder. There is no default value.
- Tokens stored in the OS credential store (Windows Credential Manager, macOS Keychain) by 0.1.x are not deleted by the app. They are no longer used, so you may delete them directly from the OS credential store.

## Usage

On first launch, enter the relay server address in the settings window (for example `http://100.64.0.1:8788`, the server's Tailscale IP). Tailscale must be running.

| Key | Action |
|---|---|
| Enter / Shift+Enter | Send / new line. While a reply runs, Enter queues the message to send after it (the queue panel above the input) |
| Ctrl+Enter (⌘Enter) | While a reply runs, steer: send the message into that reply now, not queued |
| Ctrl+N (macOS ⌘N) | New conversation |
| Esc or Ctrl+. (⌘.) | Stop |
| `Ctrl+\` (⌘`\`) | Open or close the document pane |

When a task finishes while the window is not in front, an OS notification appears.

## Work log

A reply shows what the agent did between its text parts (`work` in `Relay/API.md`): grouped rows such as "Ran 3 commands", one row per edited file with its line counts, and "Report from subagent". A row opens to the command and output, a numbered diff, or the report; the detail is read from the relay only when opened. Hidden items (files that look like secrets) show their name only. Everything is drawn as untrusted text.

## Dashboard tab

The fourth top tab draws the dashboards the relay serves (`/v1/dashboards`, see `Relay/API.md`): number, progress, line chart, table and text blocks on a grid of 12 columns. Agents create dashboards and blocks; the owner drags a block by its header to move it, drags its corner to resize it (or uses the arrow keys and Shift+arrows on a focused block), and deletes it with ✕ after a confirmation. The relay is asked every 2 seconds while the tab is on screen. Blocks show when they are stale, failed or still without data, and when the server is unreachable the last data stays with editing off. Block content is untrusted and is only ever drawn as plain text; charts are drawn by the app itself, with no library.

## Tests

```sh
cargo test -p airis-core
node --test tests/*.test.js
# Dashboard tab in the real window against the real relay on a throwaway port (needs webkit2gtk-driver and xvfb)
(cd ../Relay && cargo build) && cargo build -p airis && xvfb-run -a python3 tools/e2e_dashboard.py /tmp/shots-dashboard
# Full Linux test run (needs webkit2gtk-driver, xvfb and openbox; openbox is the window manager for the title bar maximize check)
cargo build -p airis && xvfb-run -a python3 tools/e2e.py /tmp/shots
```

## Windows build (cross-compiled on Debian)

```sh
sudo apt install clang lld llvm
rustup target add x86_64-pc-windows-msvc
cargo install --locked cargo-xwin
export PATH="/usr/lib/llvm-19/bin:$PATH" XWIN_ACCEPT_LICENSE=1   # Accept the Microsoft CRT/SDK license
cargo xwin build --release -p airis --target x86_64-pc-windows-msvc
cp target/x86_64-pc-windows-msvc/release/Airis.exe dist/
```

It runs as a single `Airis.exe` file. It uses WebView2, which is present on Windows 11. Do not put `+crt-static` in `RUSTFLAGS` (tauri-build already links vcruntime statically, and using both together makes linking fail).

## macOS build (on a Mac)

Not yet built or run.

1. Install the Xcode command line tools: `xcode-select --install`
2. Install Rust: `curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh` (open a new terminal when it finishes)
3. Install the Tauri CLI: `cargo install tauri-cli --version "^2" --locked`
4. Bring this repository to the Mac (`dist/` and `target/` are not needed).
5. Build from the repository folder:
   ```sh
   cd DesktopApp/src-tauri
   cargo tauri build --bundles app,dmg
   ```
   For a universal build for Intel and Apple Silicon, run `rustup target add x86_64-apple-darwin aarch64-apple-darwin`, then add `--target universal-apple-darwin`.
6. The results are in `target/release/bundle/macos/Airis.app` and `target/release/bundle/dmg/` (for a universal build, in `target/universal-apple-darwin/release/bundle/`).
7. Move `Airis.app` to the Applications folder and run it. The app is not signed, so if you copy it to another Mac, `xattr -dr com.apple.quarantine /Applications/Airis.app` may be required.
8. Allow notifications on first launch.

To check: that pressing Enter during Korean IME input sends only once, the ⌘N and ⌘. shortcuts, and notifications.

Notifications only display correctly when the app runs as an `.app` bundle (`cargo tauri dev` or a bare executable may behave differently).

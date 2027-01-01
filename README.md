# Airis

A personal app for talking to the AI coding CLIs (Claude Code, Codex, Grok) running on your own server, from your phone or PC. The docs are in English.

## ⚠️ Read before use

- The server runs the AI **without confirmation prompts and with full permissions** (Claude `bypassPermissions`, Codex `danger-full-access`, Grok `--always-approve`). Anyone who can send a message to the server can operate it however they like.
- Use it only on an isolated computer (a dedicated VM or container) that you can afford to lose.
- Open the server only on its [Tailscale](https://tailscale.com) address. Do not expose it directly to the internet. There is no token; access is limited by address. **Any device on the Tailscale network can fully control the server, so restrict device access with Tailscale ACLs.**
- Installing, logging in to, paying for, and following the terms of each AI CLI is your responsibility.
- This is a personal project and comes with no warranty.

## Layout

| Folder | Contents | Status |
|---|---|---|
| [`Relay/`](Relay/README.md) | Server (Rust, Linux) | In use |
| `AndroidApp/` | Android app (Kotlin, Compose) | Installed on a device; in daily testing |
| [`DesktopApp/`](DesktopApp/README.md) | Windows and macOS app (Rust, Tauri) | Windows: in use. macOS: built and notarized in CI; not yet tested on a Mac |
| [`iOSApp/`](iOSApp/README.md) | iOS app (SwiftUI) | Distributed through TestFlight |

## Getting started

1. Install and log in to the AI CLIs you want to use on the server.
2. Install the server as described in [`Relay/README.md`](Relay/README.md), and set `AIRIS_RELAY_BIND` to the server's Tailscale IP.
3. Build and install the app, then enter the server address (`http://<Tailscale IP>:8788`).

Android build (requires a JDK and the Android SDK):

```sh
cd AndroidApp
./gradlew :app:assembleDebug
```

## Versions and releases

Versions are `A.B.C`. There are five groups: server, Android, iOS, macOS, and Windows.

| Part | When to bump | Scope |
|---|---|---|
| `A.B` | New features, or when the agreement with the server changes | All groups together. `B` goes up to 100; when it would exceed 100, bump `A` |
| `C` | Bug fixes in one group only | That group only. No size limit |

1. Bump the version of the affected group: server `Relay/Cargo.toml`; Android `versionName` and `versionCode`; iOS `MARKETING_VERSION`; desktop `tauri.macos.conf.json` / `tauri.windows.conf.json`.
2. Push the tag. For all groups, use the form `v0.2.0`; for one group only, use the form `ios-v0.2.1`.
3. Check the draft that appears under GitHub Releases, then press **Publish**. iOS is uploaded to TestFlight.

## License

[MIT](LICENSE)

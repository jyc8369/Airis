# Airis

내 서버에 설치한 AI CLI(Claude Code, Codex, Grok)를 휴대폰과 PC 앱에서 부르는 개인용 에이전트 앱입니다.

A personal app for talking to the AI coding CLIs (Claude Code, Codex, Grok) running on your own server, from your phone or PC. Docs are in Korean.

## ⚠️ 쓰기 전에 꼭 읽으세요

- 서버는 AI를 **확인 질문 없이 전체 권한으로** 실행합니다(Claude `bypassPermissions`, Codex `danger-full-access`, Grok `--always-approve`). 서버에 말을 보낼 수 있는 사람은 그 서버를 마음대로 조작할 수 있습니다.
- 잃어도 괜찮게 격리한 컴퓨터(전용 VM이나 컨테이너)에서만 쓰세요.
- 서버는 [Tailscale](https://tailscale.com) 주소에만 여세요. 인터넷에 직접 열지 마세요. 토큰은 없고, 접근은 주소로 막습니다. **Tailscale 망에 있는 기기는 누구나 서버를 완전히 조종할 수 있으니** 기기 접근은 Tailscale ACL로 제한하세요.
- 각 AI CLI의 설치, 로그인, 요금, 이용약관은 사용자의 책임입니다.
- 개인용으로 만든 것이며 보증이 없습니다.

## 구성

| 폴더 | 내용 | 상태 |
|---|---|---|
| [`Relay/`](Relay/README.md) | 서버 (Rust, Linux) | 사용 중 |
| `AndroidApp/` | Android 앱 (Kotlin, Compose) | 기기에 설치해 시험 중 |
| [`DesktopApp/`](DesktopApp/README.md) | Windows, macOS 앱 (Rust, Tauri) | Windows는 빌드만 됨, macOS는 빌드한 적 없음 |
| [`iOSApp/`](iOSApp/README.md) | iOS 앱 (SwiftUI) | 시뮬레이터에서 확인, 실제 기기 시험 전 |

## 시작하기

1. 서버에 쓰고 싶은 AI CLI를 설치하고 로그인합니다.
2. [`Relay/README.md`](Relay/README.md)대로 서버를 설치하고, `AIRIS_RELAY_BIND`에 서버의 Tailscale IP를 정합니다.
3. 앱을 빌드해 설치하고, 서버 주소(`http://<Tailscale IP>:8788`)를 입력합니다.

Android 빌드(JDK와 Android SDK 필요):

```sh
cd AndroidApp
./gradlew :app:assembleDebug
```

## 버전과 릴리즈

버전은 `A.B.C`입니다. 묶음은 서버, Android, iOS, macOS, Windows 다섯입니다.

| 자리 | 언제 올리나 | 범위 |
|---|---|---|
| `A.B` | 새 기능, 서버와의 약속이 바뀔 때 | 모두 함께. `B`는 100까지이고, 넘으면 `A`를 올립니다 |
| `C` | 한 묶음만의 버그 수정 | 그 묶음만. 크기 제한이 없습니다 |

1. 해당 묶음의 버전을 올립니다. 서버 `Relay/Cargo.toml`, Android `versionName`과 `versionCode`, iOS `MARKETING_VERSION`, 데스크톱 `tauri.macos.conf.json` / `tauri.windows.conf.json`.
2. 태그를 올립니다. 모두는 `v0.2.0`, 한 묶음만은 `ios-v0.2.1` 형식입니다.
3. GitHub의 Releases에 생긴 초안을 확인하고 **Publish**를 누릅니다. iOS는 TestFlight에 올라갑니다.

## 라이선스

[MIT](LICENSE)

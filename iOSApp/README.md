# Airis iOS

Airis 릴레이([Relay/API.md](../Relay/API.md))에 붙는 iPhone 앱이다. 대화 목록, 새 대화(엔진·모델·추론 강도 선택), 대화 삭제, 스트리밍 답변, 작업 중 덧붙이기, 멈춤, 엔진 바꾸기를 한다.

- iOS 27 이상, iPhone 세로 화면 (Xcode 26만 있는 Mac에서 시험하려면 xcodebuild에 IPHONEOS_DEPLOYMENT_TARGET=26.0 을 덧붙인다)
- 외부 라이브러리 없음

## 빌드

1. 서명 설정을 만든다. `Local.xcconfig`는 git에 올라가지 않는다.

   ```sh
   cp Config/Local.xcconfig.example Config/Local.xcconfig
   # DEVELOPMENT_TEAM 값을 자신의 팀 ID로 바꾼다
   ```

2. `Airis.xcodeproj`를 Xcode 16 이상에서 열고 `Airis` 스킴을 기기에서 실행한다. 팀 ID를 Xcode 화면에서 고르면 프로젝트 파일에 기록되므로, 위 파일로 정한다.

시뮬레이터는 서명 설정 없이 빌드된다.

## 연결

앱을 처음 열면 설정 화면이 나온다. 서버 주소(예: `http://100.64.0.1:8788`)를 넣고 "연결 시험" 후 "저장하고 연결"을 누른다. 휴대전화의 Tailscale이 켜져 있어야 한다. 인증 토큰은 쓰지 않는다. 접근은 Tailscale 주소로만 막는다.

- `http`는 Tailscale 주소(`100.64.0.0/10`, IP로 적은 것)에만 쓸 수 있고 그 밖에는 `https`가 필요하다. 앱 코드(`ServerAddress`)와 ATS 설정(`Config/Info.plist`) 양쪽에서 막는다.
- 서버가 다른 주소로 돌려보내는 응답(redirect)은 따라가지 않고, 시스템 프록시를 쓰지 않는다.
- 서버 주소만 기기에 저장한다(UserDefaults). 1.1 이전 빌드가 키체인에 둔 토큰은 앱이 첫 실행 때 지운다.

## 알림: 오지 않을 수 있다

푸시 알림(APNs)을 쓰지 않는다. 알림은 앱이 스스로 확인했을 때만 만드는 로컬 알림이다.

| 상황 | 알림 |
|---|---|
| 앱을 보고 있음 | 만들지 않는다 |
| 앱을 벗어난 직후, 작업이 잠깐(보통 30초 안팎) 안에 끝남 | 온다 |
| 그보다 오래 걸리는 작업 | iOS가 백그라운드 새로 고침을 허락할 때에만, 늦게 온다. 몇 분에서 몇 시간 뒤일 수도, 아예 안 올 수도 있다 |
| 앱 전환 화면에서 앱을 밀어 종료함 | 오지 않는다 |
| 설정에서 "백그라운드 앱 새로 고침"이 꺼짐, 저전력 모드 | 30초 안팎을 넘긴 작업은 오지 않는다 |
| 알림 권한을 거절함 | 오지 않는다 |
| 그 사이 Tailscale이 끊김, 다른 기기에서 시작해 앱이 모르는 작업 | 오지 않는다 |

앱을 다시 열면 언제나 서버에서 최신 상태를 다시 읽는다. 확실한 알림이 필요하면 APNs와 서버 변경이 필요하다.

## 구조

| 경로 | 내용 |
|---|---|
| `AirisCore/` | Swift 패키지: 주소 규칙, API 클라이언트, SSE 해석, 모델, 화면 상태 계산, 마크다운 해석 |
| `Airis/` | SwiftUI 앱 |
| `AirisUITests/` | 시뮬레이터 화면 시험 |
| `tools/fake_relay.py` | 시험용 가짜 서버 |
| `Config/` | 빌드 설정과 Info.plist |

## 시험

```sh
cd AirisCore && swift test
```

화면 시험은 가짜 서버를 Tailscale 주소(http가 허용되는 유일한 범위)에 띄우고 돌린다. 서버 값이 없으면 건너뛴다.

```sh
python3 tools/fake_relay.py --host 100.64.0.1 --port 8796

TEST_RUNNER_AIRIS_TEST_SERVER=http://100.64.0.1:8796 \
  xcodebuild -project Airis.xcodeproj -scheme Airis \
  -destination 'platform=iOS Simulator,name=<시뮬레이터 이름>' test
```

DEBUG 빌드는 실행 환경 변수 `AIRIS_TEST_SERVER`를 주면 그 주소로 바로 연결한다(저장하지 않는다). Release 빌드에는 없다.

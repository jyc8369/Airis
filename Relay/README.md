# Airis Relay

AI CLI(Claude, Codex, Grok)를 켜 둔 채 대화하는 중계. 핵심 라이브러리와 HTTP 서버가 있다. 핵심은 화면, 네트워크, 알림을 다루지 않는다.

## 모듈

| 파일 | 하는 일 |
|---|---|
| `src/adapter.rs` | 어댑터의 공통 약속. `start(Config) -> Handle`, 명령(`Send`, `Interrupt`, `Close`)과 이벤트 |
| `src/claude.rs` | Claude Code CLI 어댑터 |
| `src/codex.rs` | Codex CLI 어댑터 |
| `src/grok.rs` | Grok CLI 어댑터 |
| `src/proc.rs` | CLI 프로세스의 환경 설정과 딸린 프로세스까지의 정리 |
| `src/sessions.rs` | 대화 관리자 |
| `src/api.rs` | HTTP API (약속은 `API.md`, 상태 `/v1/status*`는 상태 토큰으로만 받음) |
| `src/bin/airis-relay.rs` | 서버 |

## 대화 관리자

`Manager::open(Options::new(dir, cwd), adapters())`로 연다. 만들기, 목록, 보내기, 멈춤, 삭제, 엔진 바꾸기, 구독, 지난 기록을 낸다. 시험은 `adapters()` 대신 가짜 starter를 넣는다.

- 어댑터는 3개까지. 넷째는 가장 오래 쉰 것을 닫고 켜며, 모두 작업 중이면 기다린다. 15분 쉬면 닫는다.
- 닫히거나 죽은 어댑터는 다음에 보낼 때 저장한 CLI 대화 번호로 다시 켠다. 번호는 엔진마다 따로 남는다.
- 작업이 시작되기 전에 어댑터가 죽으면 한 번만 다시 보낸다. 시작된 작업은 다시 보내지 않는다.
- 대화마다 `<dir>/<id>.json`(0600)에 보낸 말과 최종 답을 남긴다(200개, 1MB까지). 쓰는 중인 답은 메모리에만 있다.
- 꺼질 때 작업 중이던 대화는 다시 열면 `Interrupted`가 된다. 밀린 말은 다시 보내지 않는다.
- 다시 붙는 클라이언트는 `subscribe` 뒤에 `history`를 부르고, `n <= cursor`인 알림을 버린다. `Lagged`면 `history`를 다시 읽는다.

## 서버

```
cargo build --release
install -m 755 target/release/airis-relay /usr/local/bin/
cp units/airis-relay.service /etc/systemd/system/
systemctl edit airis-relay   # 이 컴퓨터에만 맞는 설정
systemctl daemon-reload && systemctl enable --now airis-relay
```

유닛 파일은 고치지 말고, 컴퓨터마다 다른 설정은 systemd drop-in(`systemctl edit`이 만드는 `/etc/systemd/system/airis-relay.service.d/override.conf`)에 둡니다. 기본 주소 `127.0.0.1`은 이 컴퓨터에서만 접속되므로, 앱에서 접속하려면 `AIRIS_RELAY_BIND`에 이 컴퓨터의 Tailscale IP(`tailscale ip -4`)를 정합니다. 아래의 `100.64.0.1`은 예시입니다.

```ini
[Service]
Environment=AIRIS_RELAY_BIND=100.64.0.1:8788
Environment=AIRIS_RELAY_CWD=/srv/project
Environment=AIRIS_RELAY_PROMPT_FILE=/etc/airis-relay/prompt.txt
```

유닛은 root 사용자를 기준으로 합니다. 다른 사용자로 돌리려면 drop-in에서 `User=`, `WorkingDirectory=`, `HOME`, `PATH`도 바꿉니다. CLI 설정과 로그인 정보는 `$HOME` 아래에서 찾습니다(`$HOME`이 없으면 `/root`).

이 서버에 말을 보낼 수 있으면 서버 전체 권한의 agent를 부릴 수 있다. Tailscale 주소에만 열고, 토큰은 남에게 주지 않는다. 토큰 파일이 없으면 처음 켤 때 만든다. 바꾸려면 파일을 지우고 다시 켠다.

| 환경 변수 | 기본값 |
|---|---|
| `AIRIS_RELAY_BIND` | `127.0.0.1:8788` (`0.0.0.0`은 거절) |
| `AIRIS_RELAY_TOKEN_FILE` | `/etc/airis-relay/token` |
| `AIRIS_RELAY_STATUS_TOKEN_FILE` | `/etc/airis-relay/status-token` (상태 경로 전용, 접속 토큰과 달라야 함) |
| `AIRIS_RELAY_STATE` | `/var/lib/airis-relay` (대화 기록) |
| `AIRIS_RELAY_CWD` | 서버의 현재 폴더 (CLI의 작업 폴더) |
| `AIRIS_RELAY_APK` | `/var/lib/airis-relay/airis.apk` (`GET /apk`, 인증 없음) |
| `AIRIS_RELAY_PROMPT_FILE` | 없음 (아래 "추가 안내") |

### 추가 안내

`AIRIS_RELAY_PROMPT_FILE`에 글 파일을 정하면 그 내용을 AI에게 안내로 전달합니다. Codex와 Grok은 새 대화의 첫 말 앞에 붙는 기본 안내문 안에 넣고, Claude는 `--append-system-prompt`로 넘깁니다. 정하지 않으면 Codex와 Grok에는 기본 안내문만 가고 Claude에는 아무것도 덧붙이지 않습니다. 파일은 서버를 켤 때 한 번 읽으며, 정한 파일을 읽을 수 없으면 서버가 켜지지 않습니다.

## 앱에 넣을 때

- SIGTERM을 받으면 `Manager::shutdown()`을 부르고 끝날 때까지 기다린 뒤 종료한다. 부르지 않으면 CLI와 그 명령이 남을 수 있다.
- 어댑터를 닫으면 agent가 돌린 프로세스도 모두 끈다(환경의 `AIRIS_RUN_ID` 표시로 찾으며, 데몬도 포함한다. 의도한 동작이다). 오래 돌아야 하는 서비스는 agent가 직접 띄우지 말고 systemd로 시작한다.

## 시험

```
cargo test
```

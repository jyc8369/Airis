# Airis Relay

AI CLI(Claude, Codex, Grok)를 켜 둔 채 대화하는 중계. 핵심 라이브러리와 HTTP 서버가 있다. 핵심(어댑터, 대화 관리자)은 화면, 네트워크, 알림을 다루지 않는다. 알림은 대화 관리자가 턴의 끝에서 부르는 훅으로만 이어진다.

## 모듈

| 파일 | 하는 일 |
|---|---|
| `src/adapter.rs` | 어댑터의 공통 약속. `start(Config) -> Handle`, 명령(`Send`, `Interrupt`, `Close`)과 이벤트 |
| `src/claude.rs` | Claude Code CLI 어댑터 |
| `src/codex.rs` | Codex CLI 어댑터 |
| `src/grok.rs` | Grok CLI 어댑터 |
| `src/usage.rs` | 사용량 조회(`GET /v1/usage`). 세 CLI에 한도만 묻고 60초 기억 |
| `src/attachments.rs` | 첨부 파일 저장(`POST`/`GET /v1/attachments`). 번호 폴더마다 파일 하나, 경로는 번호로만 만든다 |
| `src/proc.rs` | CLI 프로세스의 환경 설정과 딸린 프로세스까지의 정리 |
| `src/sessions.rs` | 대화 관리자 |
| `src/push.rs` | 푸시 알림: 기기 목록(`push.devices`), FCM과 APNs 발송, 설정 파일 읽기. 턴이 끝나면 `sessions`의 훅이 부른다 |
| `src/access.rs` | 접근 규칙: 묶을 주소와 상대 주소 검사(루프백, Tailscale), 브라우저 요청 거절 |
| `src/api.rs` | HTTP API (약속은 `API.md`, 모든 경로가 `access`를 먼저 거침) |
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

유닛 파일은 고치지 말고, 컴퓨터마다 다른 설정은 systemd drop-in(`systemctl edit`이 만드는 `/etc/systemd/system/airis-relay.service.d/override.conf`)에 둡니다. 기본 주소 `127.0.0.1`은 이 컴퓨터에서만 접속되므로, 앱에서 접속하려면 `AIRIS_RELAY_BIND`에 이 컴퓨터의 Tailscale IP(`tailscale ip -4`)를 정합니다. 아래의 `100.64.0.1`은 예시입니다. 앱의 주소에도 같은 포트를 적어야 합니다(Host 검사).

```ini
[Service]
Environment=AIRIS_RELAY_BIND=100.64.0.1:8788
Environment=AIRIS_RELAY_CWD=/srv/project
Environment=AIRIS_RELAY_PROMPT_FILE=/etc/airis-relay/prompt.txt
```

유닛은 root 사용자를 기준으로 합니다. 다른 사용자로 돌리려면 drop-in에서 `User=`, `WorkingDirectory=`, `HOME`, `PATH`도 바꿉니다. CLI 설정과 로그인 정보는 `$HOME` 아래에서 찾습니다(`$HOME`이 없으면 `/root`).

**경고: 토큰이 없습니다. Tailscale 망에 있는 기기는 누구나 이 서버를 완전히 조종할 수 있습니다.** 이 서버에서 서버 전체 권한의 agent를 부릴 수 있습니다. 접속을 나눌 필요가 있으면 Tailscale ACL로 기기를 제한하세요.

접근은 주소로 막습니다.

- `AIRIS_RELAY_BIND`는 루프백(`127.0.0.1`, `::1`), Tailscale IPv4(`100.64.0.0/10`), Tailscale IPv6(`fd7a:115c:a1e0::/48`)만 받습니다. `0.0.0.0`, `::`, LAN, 공인 주소는 서버가 켜지지 않고 이유를 말합니다.
- 모든 경로(`/apk`, `/v1/health` 포함)는 연결한 상대가 루프백이나 Tailscale 주소여야 합니다.
- 모든 경로는 브라우저 요청을 거절합니다. `Origin`이 있거나 `Sec-Fetch-Site`가 `none`이 아니면 403, `Host`가 묶은 주소와 다르면 403(DNS 재결합 방어), 본문이 `application/json`이 아니면 415입니다. 휴대폰 브라우저에 `/apk` 주소를 직접 치는 것은 됩니다.
- 옛 클라이언트가 보내는 `Authorization` 헤더는 무시합니다.

| 환경 변수 | 기본값 |
|---|---|
| `AIRIS_RELAY_BIND` | `127.0.0.1:8788` (루프백이나 Tailscale 주소만, 그 밖은 시작 거절) |
| `AIRIS_RELAY_STATE` | `/var/lib/airis-relay` (대화 기록) |
| `AIRIS_RELAY_CWD` | 서버의 현재 폴더 (CLI의 작업 폴더) |
| `AIRIS_VAULT` | `/root/Airis/Airis-Vault` (`GET /v1/docs`, 읽기 전용) |
| `AIRIS_RELAY_APK` | `/var/lib/airis-relay/airis.apk` (`GET /apk`, 주소 검사만) |
| `AIRIS_UPDATES_DIR` | `/root/Airis/Relay/dist/updates` (`GET /v1/updates`, 앱 업데이트 파일. 게시는 `tools/publish_update.py`) |
| `AIRIS_RELAY_PROMPT_FILE` | 없음 (아래 "추가 안내") |
| `AIRIS_RELAY_FCM_FILE` | `/etc/airis-relay/push/fcm-service-account.json` (빈 값이면 끔) |
| `AIRIS_RELAY_APNS_FILE` | `/etc/airis-relay/push/apns.json` (빈 값이면 끔) |

### 추가 안내

`AIRIS_RELAY_PROMPT_FILE`에 글 파일을 정하면 그 내용을 AI에게 안내로 전달합니다. Codex와 Grok은 새 대화의 첫 말 앞에 붙는 기본 안내문 안에 넣고, Claude는 `--append-system-prompt`로 넘깁니다. 정하지 않으면 Codex와 Grok에는 기본 안내문만 가고 Claude에는 아무것도 덧붙이지 않습니다. 파일은 서버를 켤 때 한 번 읽으며, 정한 파일을 읽을 수 없으면 서버가 켜지지 않습니다.

### 푸시 알림

대화의 턴이 끝나면(성공이나 실패) 앱에 등록된 기기로 알림을 보냅니다. 소유자가 멈춘 턴은 보내지 않습니다. 설정 파일 두 개를 만들면 켜지고, 없으면 그 쪽은 꺼진 채 서버는 그대로 돕니다. 파일이 있는데 잘못됐으면 시작 로그에 경고를 내고 그 쪽만 끕니다. 켜졌는지는 `GET /v1/push`로 봅니다.

설정 파일을 두는 곳은 `/etc/airis-relay/push/`입니다. 디렉터리는 `mkdir -p`로 만들고, 파일은 모두 `chmod 600`으로 둡니다. 비밀 키 값은 채팅이나 저장소에 올리지 마세요.

**Android(FCM)**: Firebase 콘솔에서 앱이 쓰는 프로젝트를 엽니다. 프로젝트 설정 → 서비스 계정 → 새 비공개 키 생성으로 받은 JSON 파일을 `/etc/airis-relay/push/fcm-service-account.json`으로 둡니다. 파일 안의 `project_id`, `client_email`, `private_key`를 서버가 씁니다. 다른 값은 없어도 됩니다.

**iOS(APNs)**: Apple Developer의 Certificates, Identifiers & Profiles → Keys에서 키를 만들고 "Apple Push Notifications service (APNs)"를 켭니다. 받은 `.p8` 파일은 한 번만 받을 수 있으니 `/etc/airis-relay/push/apns.p8`에 둡니다. 키 화면의 Key ID, 회원 정보의 Team ID, 앱의 번들 ID를 아래 `/etc/airis-relay/push/apns.json`에 적습니다.

```json
{
  "key_file": "/etc/airis-relay/push/apns.p8",
  "key_id": "<Key ID 10자리>",
  "team_id": "<Team ID 10자리>",
  "topic": "<앱의 번들 ID>"
}
```

- `topic`은 필수입니다. 앱 번들 ID와 같아야 합니다.
- 개발용 빌드(Xcode에서 직접 설치)의 기기 토큰은 샌드박스 서버에서 받으므로 등록할 때 `"sandbox": true`를 보냅니다.
- 발송 주소는 시험에서만 바꿀 수 있고, 실서버에서는 Google과 Apple의 실제 주소를 씁니다.
- 기기 토큰은 앱이 `POST /v1/push/devices`로 보냅니다. 기기는 최대 20대입니다.

설정을 바꾼 뒤에는 서버를 다시 켜야 합니다(설정은 시작할 때 한 번 읽습니다).

## 앱에 넣을 때

- SIGTERM을 받으면 `Manager::shutdown()`을 부르고 끝날 때까지 기다린 뒤 종료한다. 부르지 않으면 CLI와 그 명령이 남을 수 있다.
- 어댑터를 닫으면 agent가 돌린 프로세스도 모두 끈다(환경의 `AIRIS_RUN_ID` 표시로 찾으며, 데몬도 포함한다. 의도한 동작이다). 오래 돌아야 하는 서비스는 agent가 직접 띄우지 말고 systemd로 시작한다.

## 시험

```
cargo test
```

`tests/push.rs`는 시험할 때마다 `openssl`로 일회용 RSA와 P-256 키를 만들고, 가짜 FCM, APNs, 토큰 서버를 루프백에 띄웁니다. 진짜 Google, Apple과는 통신하지 않습니다.

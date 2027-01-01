# Relay HTTP API (v1)

Base: `http://100.64.0.1:8788` (Tailscale only). `100.64.0.1`은 예시이며, 서버의 `AIRIS_RELAY_BIND`에 그 컴퓨터의 Tailscale IP를 정합니다(기본값은 `127.0.0.1:8788`).

No token. Access is decided by network address and by the request's headers, on every route:
- The peer must be loopback (`127.0.0.0/8`, `::1`) or Tailscale (`100.64.0.0/10`, `fd7a:115c:a1e0::/48`); otherwise 403 `forbidden`.
- A request with an `Origin` header, or with `Sec-Fetch-Site` other than `none`, gets 403 `forbidden`.
- `Host` must be the bound address (`100.64.0.1:8788`; only the bare address when the port is 80); otherwise 403 `forbidden`.
- A request with a body must be `Content-Type: application/json`; otherwise 415 `unsupported_media`. An empty POST needs no body or type.
- An `Authorization` header is ignored.

- The one exception is `POST /v1/attachments`, whose body is the file itself and must be `Content-Type: application/octet-stream`. Every other route takes JSON.

Anyone who can reach the server's address on the tailnet has full control of the server. JSON bodies are at most 256 KiB. A file upload is at most 20 MiB (the only larger body).
Errors: `{"error":"<code>","message":"<Korean, from sessions::Error Display>"}` with
not_found 404, busy 409, invalid 400, unsupported 400, too_large 413, full 429, storage 500, closed 503, engine 502, timeout 504; plus forbidden 403 and unsupported_media 415 from the checks above.

## Types
- Conversation: `{"id":1,"title":"...","engine":"claude|codex|grok","model":null,"effort":null,"state":"idle|queued|running|interrupted","updated":<unix ms>,"archived":false,"context":null,"agents":[]}`
- Context: `{"used":<tokens>,"window":<tokens|null>,"model":null,"compactions":0,"updated":<unix ms>}` (`context`, see 컨텍스트)
- Agent: `{"id":"...","title":"...","state":"running|done|failed","started":<unix ms>,"ended":<unix ms|null>,"status":null,"parent":null,"model":null}` (`agents`, see 하위 에이전트)
- Entry: `{"seq":1,"role":"user|assistant","engine":"claude","text":"...","ok":true,"stopped":false,"error":null,"time":<unix ms>,"attachments":[]}`, where each attachment is `{"id":"<32 hex>","name":"...","size":<bytes>}`
- Done: `{"ok":true,"text":"...","stopped":false,"error":null|"<Korean>","model":null,"effort":null,"thinking":null,"context":null,"window":null}`

## Routes
| Method, path | Body | Response |
|---|---|---|
| GET /v1/health | | `{"ok":true,"version":"<crate version>","api":"0.1"}`. `api` is the API contract version (a constant) |
| GET /v1/models | | `Models` (below) |
| GET /v1/conversations | | `[Conversation]` (newest first) |
| POST /v1/conversations | `{"engine":"claude","title"?,"model"?,"effort"?}` | Conversation |
| GET /v1/conversations/{id}?after=<seq> | | `{"info":Conversation,"entries":[Entry],"partial":"","status":null,"cursor":<n>}` |
| PATCH /v1/conversations/{id} | `{"title"?,"archived"?}` (at least one; a blank title is 400) | Conversation (as the server now sees it) |
| POST /v1/conversations/{id}/messages | `{"text"?:"...","attachments"?:["<id>",...]}` (text or attachments required) | `{"ok":true}` (sending while running adds to the running turn) |
| POST /v1/conversations/{id}/compact | | `{"ok":true}`. 409 while working; 400 `unsupported` for codex and grok |
| POST /v1/conversations/{id}/fork | `{"title"?:"..."}` (`{}` if none) | 201 Conversation (the new one). 400 `unsupported` when the engine cannot split here (see 분기와 곁질문). Never 409 for claude and codex |
| POST /v1/conversations/{id}/btw | `{"text":"...","history"?:[{"question":"...","answer":"..."}]}` | `{"answer":"..."}`. Side question, see 분기와 곁질문. `history` up to 20 pairs (400 `invalid` beyond, or a blank question), 64,000 characters in all (413 `too_large` beyond); 409 `busy` when there is no finished turn to ask from while it is working; 429 `full` when two are already running; 400 `unsupported` for codex and grok; 504 `timeout` after 5 minutes (502 `engine` when the CLI fails) |
| POST /v1/attachments?name=<percent-encoded> | raw file bytes, `Content-Type: application/octet-stream` | `{"id":"<32 hex>","name":"...","size":<bytes>}` |
| GET /v1/attachments/{id} | | the file, `application/octet-stream`, `Content-Disposition: attachment; filename*=UTF-8''<name>`, 404 if unknown |
| POST /v1/conversations/{id}/interrupt | | `{"ok":true}` |
| POST /v1/conversations/{id}/engine | `{"engine":"codex","model"?,"effort"?}` | Conversation |
| DELETE /v1/conversations/{id} | | `{"ok":true}` |
| GET /v1/events?ping=<seconds> | | Server-Sent Events, all conversations |
| GET /v1/usage?refresh=1 | | `{"time","providers":[...]}`, 사용량 (아래) |
| GET /v1/push | | `{"fcm":bool,"apns":bool}`: 어느 보내는 곳이 설정되어 켜졌는지. 토큰이나 설정 값은 없다. 푸시 알림 (아래) |
| POST /v1/push/devices | `{"platform":"fcm"\|"apns","token":"...","sandbox"?:bool}` (`sandbox`는 apns만 뜻이 있다) | `{"ok":true}`. 같은 기기는 다시 등록해도 한 대다 |
| DELETE /v1/push/devices | `{"platform","token"}` | `{"ok":true}`. 없는 기기를 지워도 `ok` |
| GET /v1/docs | | `{"revision":"<sha256 hex>","files":[{"path","hash","size","modified"}]}`, 문서 (아래) |
| GET /v1/docs/file?path=<percent-encoded> | | 파일 바이트(종류는 확장자에 따름), 문서 (아래) |
| GET /v1/updates | | 게시된 업데이트 목록 `{"android"?,"windows"?,"macos"?}`, 업데이트 (아래) |
| GET /v1/updates/{android\|windows\|macos} | | 업데이트 파일 바이트(`application/octet-stream`), 없으면 404, 업데이트 (아래) |

## 첨부 파일

1. `POST /v1/attachments?name=<이름>`에 파일 내용을 그대로 보낸다. 응답의 `id`를 받는다.
2. 메시지를 보낼 때 `attachments`에 그 `id`들을 넣는다. 한 메시지에 10개까지, 파일 하나는 20MB까지다.
   번호가 없으면 400 `invalid`. 11개 이상이면 400 `invalid`.
3. 기록(`Entry.attachments`)에는 이름과 크기가 남는다. 내려받기는 `GET /v1/attachments/{id}`다.

서버는 파일을 `<상태 폴더>/attachments/<번호>/`에 둔다. 번호는 무작위 16바이트의 16진수이고, 이름은 `name`이라는
파일에 글자 그대로 적는다. 저장 파일은 `data`, 또는 이름 끝의 짧은 영숫자 확장자를 붙인 `data.pdf`처럼 된다. 사용자가 준
이름은 경로에 쓰지 않으므로 `../`가 있어도 폴더 밖으로 나가지 않는다. 권한은 0600이다.

CLI에는 파일을 직접 넣지 않고, 메시지 끝에 경로 목록을 붙여 보낸다. 세 CLI 모두 같은 사용자로 파일 읽기 도구를
쓸 수 있어 이미지와 PDF도 그 도구로 열린다.

```
[첨부 파일] 아래 경로의 파일을 읽을 수 있습니다.
- 메모.txt (5 bytes): /var/lib/airis-relay/attachments/<번호>/data.txt
```

## 컨텍스트와 하위 에이전트

- `context`는 CLI가 알려 준 값만 담는다. `used`는 마지막 모델 호출의 입력 토큰(캐시 포함)이다. `window`는
  Claude가 `result`의 `modelUsage`로, Codex가 `modelContextWindow`로 알려 주면 채운다. grok은 창 크기를 알려 주지 않아
  늘 `null`이다. 한 번도 값을 받지 못한 대화는 `context`가 `null`이다.
- `compactions`는 CLI가 대화를 줄인 횟수다. 요청으로 줄였든 자동으로 줄였든 센다(Claude의 `compact_boundary`,
  Codex의 `contextCompaction` 항목). 엔진을 바꾸면 0부터 센다.
- `context.parts`(구성 비율)는 없다. CLI가 항목별 토큰을 출력으로 알려 주지 않기 때문이다.
- `agents`는 마지막 작업의 하위 에이전트 목록이다. Claude의 `Task`(또는 `Agent`) 도구 호출에서 만든다. 제목은 CLI가 준
  `description`이고, 진행 설명은 그 에이전트 안의 도구 사용에서 만든다.
  - `parent`: 이 에이전트를 부른 하위 에이전트의 `id`다. 대화가 직접 불렀으면 `null`이다. 하위 에이전트 안의 `Task`/`Agent`
    호출은 CLI 출력에서 그 에이전트의 `parent_tool_use_id`를 달고 오므로, 그 번호를 `parent`로 쓴다. 깊이는 제한하지 않는다.
  - `model`: 도구 입력의 `model`(예: `"haiku"`)이다. 입력에 없으면 `null`이다.
  - 결과가 오면 `done`(또는 `failed`)이 된다. 결과가 `is_error`이면 `failed`다. 작업이 끝나면 아직 도는 에이전트도
    모두 끝낸다(작업이 성공했으면 `done`, 아니면 `failed`, `ended`는 그 시각).
  - 작업이 끝나도 목록은 남긴다. 다음 작업이 시작될 때 비운다. 저장된 대화를 다시 열면 끝나지 않은 것은 `failed`가 된다.
  - 목록은 최근 50개까지 기억한다.
  - Codex와 grok의 하위 에이전트는 CLI 출력에서 확인하지 못해 없다(`[]`).

## 분기와 곁질문

`POST /v1/conversations/{id}/fork`는 지금 대화를 나눠 새 대화를 만든다. 새 대화의 기록은 마지막으로 끝난 정상 턴까지만 옮기고,
새 대화의 CLI 문맥도 그 자리에서 나눈다. 원본이 답하는 중이어도 되며, 진행 중인 턴은 들어가지 않는다. 분기 뒤 원본에 생긴 말은
분기본에 들어가지 않고, 원본을 지워도 분기본은 동작한다. 새 대화의 제목은 `title`이 있으면 그것이고, 없으면 `원제목 (분기)`다.
분기본의 CLI 대화는 첫 말을 보낼 때 만들어진다. 그때까지 원본의 자리는 대화 안에 남는다.
- Claude: 마지막 정상 턴의 최상위 어시스턴트 메시지 번호(`uuid`)에서 자른다(`--resume --fork-session --resume-session-at`).
- Codex: 마지막 정상 턴 번호(`lastTurnId`)에서 자른다(`thread/fork`).
- Grok: 자리를 정할 수 없어 400 `unsupported`다. 자리가 없는 대화도 CLI 대화가 있으면 400이다. 엔진을 바꾼 뒤에는 자리가 지워져서 기록이 있으면 400이다.
- 아직 말이 없던 대화의 분기는 빈 대화다.

`POST /v1/conversations/{id}/btw`는 곁질문 하나에 답한다. 대화의 문맥을 빌려 답만 돌려준다.
기록, 상태, CLI 대화 번호를 바꾸지 않는다. 원본이 답하는 중이어도 되며, 그때는 마지막으로 끝난 턴까지의 문맥만 쓴다.
Claude에서만 동작한다: 도구, MCP 서버, 스킬을 모두 끄고 세션 파일을 쓰지 않는다. Codex는 도구를 끌 수 없어, grok은 기록을 남기지 않게 할 수 없어 400 `unsupported`다.
`history`에 앞선 곁질문과 답을 주면, 이번 질문 앞에 `[앞선 곁질문과 답 ...]` 표시와 `질문 N:`, `답 N:` 순서로 붙여 보낸다. 이번 질문은 `[이번 곁질문]` 뒤에 온다. 이 목록도 저장하지 않는다.
동시에 2개까지다(넘으면 429 `full`). 한 번의 제한 시간은 5분이다(504 `timeout`). 답은 저장하지 않는다.

## 압축

`POST /v1/conversations/{id}/compact`는 Claude에서만 동작한다. 쉬고 있을 때 `/compact`를 CLI에 보내고, 그 작업의 답을 기록한다.
답이 비어 있으면 `대화를 압축했습니다.`로 기록한다. 작업 중이거나 밀린 말이 있으면 409 `busy`다. Codex와 grok은 400 `unsupported`다.
Codex는 자동 압축만 `compactions`에 센다.

## Models
`{"claude":[{"id":"opus","label":"Opus","efforts":["low","medium","high","xhigh","max"]}],"codex":[...],"grok":[...]}`

Pick `model` and `effort` from these lists; `null`/omitted means the engine's default (기본값).
The order is the engine's preference. An empty model array means "unknown": offer only 기본값. An
empty `efforts` means that model takes no effort setting. Cached for about 10 minutes (30 s when an
engine was unknown); the first call can take a few seconds.

## Events
Each SSE message is one `data:` line of JSON: `{"n":<global seq>,"id":<conversation id>,"type":...}`.
| type | extra fields |
|---|---|
| turn_started | |
| text | `text` (append) |
| status | `text` (short Korean activity) |
| done | `done`: Done |
| changed | `info`: Conversation (압축, 하위 에이전트, 이름과 보관 상태가 바뀌면 이 알림이 온다) |
| message | `entry`: Entry |
| deleted | |
| reset | the client lagged behind; reload lists and the open conversation (`n` and `id` are 0) |

Limits: at most 8 event streams; opening a ninth ends the oldest one (reconnect with backoff).
A body over 256 KiB gets 413 `invalid`. At most 4 `/apk` downloads at once (429 `full`). A connection
that sends no complete request header for 30 s is closed, including an idle keep-alive one.

Also served: `GET /apk` (the Android app file, 404 if absent). Typing `http://100.64.0.1:8788/apk` in a phone browser works, since it sends no `Origin` and `Sec-Fetch-Site: none`.

On connect, `/v1/events` first sends the comment `: connected` (iOS reports the stream as open only after the first byte).

A comment line `: ping` is sent every `ping` seconds (query parameter, default 60, clamped to
20..600; a longer interval saves battery on mobile clients). Clients reconnect with backoff, reload the open
conversation, and ignore events whose `n` is not above its `cursor` for that conversation.

Order when (re)loading: open `/v1/events` first, wait for the 200 response, then load the list and
the conversation, so nothing falls between them (buffer events until the history arrives).
`n` and `cursor` start again from 0 when the server restarts: after every reload replace the stored
cursor with the new one, even if it is smaller; never keep the maximum.

## 사용량 (읽기 전용)

Claude, Codex, Grok CLI에 남은 한도만 묻는다. 모델은 부르지 않는다. 항상 세 제공자를 `claude`, `codex`, `grok` 순서로 준다.

```
{"time":<unix ms>,"providers":[
 {"engine":"claude","ok":true,"error":null,"plan":null,"fetched":<unix ms>,
  "limits":[{"name":"5시간","used_percent":94.0,"resets_at":<unix ms|null>},{"name":"주간","used_percent":23.0,"resets_at":...}]},
 {"engine":"codex", ...},
 {"engine":"grok","ok":true,"error":null,"plan":"Premium","fetched":...,"limits":[{"name":"주간","used_percent":61.3,"resets_at":...}]}
]}
```

- 실패하면 `ok:false`, `error`는 짧은 한국어 문장, `limits`는 `[]`다. CLI의 원문, 경로, 계정 정보는 응답에도 로그에도 싣지 않는다.
- `used_percent`는 0..100. 이름은 짧은 한국어이며 범위가 있으면 `주간 · Opus`처럼 뒤에 붙는다.
- 제공자 하나는 25초를 넘기면 끝낸다. 하나가 실패해도 나머지는 그대로 답한다.
- 답은 60초 기억한다. `refresh=1`은 마지막 조회 뒤 10초가 지났을 때만 다시 묻는다. 겹친 요청은 한 번의 조회를 함께 받는다.
- 응답은 `Cache-Control: no-store`다.

```
curl http://100.64.0.1:8788/v1/usage
```

## 상태 (읽기 전용)

다른 프로그램이 Airis가 작업 중인지 보는 용도다. 토큰은 없고, 위 "No token" 규칙(주소와 헤더 검사)만 따른다.

| Method, path | Response |
|---|---|
| GET /v1/status | `{"version":1,"state":"idle\|working\|unknown","since":<unix ms>,"time":<unix ms>,"sources":[{"name":"app","state":"idle\|working\|unknown","active":<n>}]}` |
| GET /v1/status/events | Server-Sent Events. 연결하면 지금 상태를, 상태나 흐름 수가 바뀔 때마다 전체를 보낸다 |

- `app`: 작업 중이거나 밀린 말이 있는 대화가 하나라도 있으면 `working`. `active`는 그런 대화의 수다. 관리자가 응답하지 않으면 `unknown`.
- `state`: 하나라도 `working`이면 `working`, 아니고 `unknown`이 있으면 `unknown`, 모두 `idle`이면 `idle`.
- `since`: 전체 `state`가 마지막으로 바뀐 때. 서버를 켠 때부터 센다.
- 제목이나 내용은 없다. 응답은 `Cache-Control: no-store`다.
- `: ping`은 60초마다 온다. 흐름은 동시에 4개까지이며, 다섯째가 열리면 가장 오래된 흐름을 닫는다.

```
curl http://100.64.0.1:8788/v1/status
```

## 푸시 알림

대화의 턴이 끝나면 등록된 기기에 알림을 보냅니다. 성공과 실패 모두 보내며, 소유자가 멈춘 턴은 보내지 않습니다. 보내기는 턴을 기다리게 하지 않고, 실패해도 턴은 그대로 끝납니다.

- 기기는 최대 20대입니다. 넘으면 가장 오래 등록된 것부터 버립니다. 토큰 모양이 맞지 않으면 400 `invalid`입니다.
  - `fcm`: 32~4096자, 영숫자와 `:`, `_`, `-`.
  - `apns`: 16진수 64자리(대소문자 무관, 저장은 소문자). `sandbox: true`면 Apple 샌드박스로 보냅니다.
- 기기 목록은 상태 폴더의 `push.devices`에 0600으로 저장합니다. 서버가 거절한 토큰(FCM `UNREGISTERED`, APNs 410과 `BadDeviceToken`)은 자동으로 지웁니다.
- 설정 파일은 환경 변수로 정합니다(`README.md`). 설정이 없는 쪽은 꺼진 채 서버는 정상으로 돕니다. `GET /v1/push`로 켜졌는지 확인합니다.

알림 내용(Google과 Apple을 거칩니다). 대화 제목이나 글은 넣지 않습니다.

- 제목 `Airis`, 본문 `Claude 작업이 끝났습니다` / `Codex 작업이 실패했습니다` 같은 식(엔진 이름은 `Claude`, `Codex`, `Grok`).
- FCM 데이터: `{"conversation":"<대화 번호, 문자열>"}`. 대화마다 한 알림으로 묶입니다(`collapse_key` `conversation-<번호>`).
- APNs: `aps.alert`에 같은 제목과 본문, 최상위 키 `conversation`에 같은 번호. `apns-collapse-id`는 `conversation-<번호>`입니다.

```
curl -X POST http://100.64.0.1:8788/v1/push/devices -H 'Content-Type: application/json' \
  -d '{"platform":"fcm","token":"<앱이 받은 토큰>"}'
```

## 문서 (읽기 전용)

앱이 Obsidian 볼트(`AIRIS_VAULT`, 기본 `/root/Airis/Airis-Vault`)를 읽기 전용으로 받아 보는 용도다. 위 "No token" 규칙을 그대로 따른다. 볼트를 바꾸지 않는다.

- `GET /v1/docs`: `path` 순으로 정렬한 목록. `path`는 볼트 기준 상대 경로이고 `/`로 나눈다. `hash`는 파일 내용의 sha256 hex, `size`는 바이트, `modified`는 unix 초다.
  `revision`은 `files`의 각 항목을 `path`, `\n`, `hash`, `\n` 순으로 이은 것의 sha256 hex다. 폴더가 없으면 `files`는 빈 배열이고 `revision`은 빈 입력의 sha256이다.
  들어가는 것: 확장자가 `.md`, `.png`, `.jpg`, `.jpeg`, `.gif`, `.webp`인 파일(대소문자 무시)과 볼트 루트의 `airis-graph.json`. 빠지는 것: `.`으로 시작하는 파일과 폴더, 심볼릭 링크, 그 밖의 파일.
- `GET /v1/docs/file?path=<percent-encoded>`: 목록에 들어갈 수 있는 파일의 바이트만 준다. `Content-Type`은 확장자로 정하고(`.md`는 `text/markdown; charset=utf-8`, `.json`은 `application/json`), `Cache-Control: no-store`다.
  `..`, 빈 조각, 절대 경로, 숨김 조각, 심볼릭 링크(경로 중간이나 끝), 볼트 밖, 목록에 들어갈 수 없는 종류, 없는 파일, `path` 없음은 모두 404 `not_found`다. `+`는 공백이 아니라 글자 그대로다. `%2F`는 `/`와 같다.
- 파일을 읽는 동안 링크가 생기거나 폴더를 읽을 수 없으면 500 `storage`다.

```
curl 'http://100.64.0.1:8788/v1/docs'
curl -G 'http://100.64.0.1:8788/v1/docs/file' --data-urlencode 'path=00 Home/Airis.md'
```

## 업데이트 (읽기 전용)

앱이 새 버전을 받는 곳이다. 배포는 이 서버가 맡는다(GitHub Releases는 쓰지 않는다). iOS는 TestFlight가 맡으므로 없다. 위 "No token" 규칙을 그대로 따른다.

- `GET /v1/updates`: 게시된 플랫폼만 키로 든다. 게시된 것이 없으면 `{}`다.
  `{"android":{"version":"0.1.2","code":6,"size":123,"sha256":"<hex>"},"windows":{"version":"0.1.2","size":123,"sha256":"<hex>"},"macos":{...}}`
  `version`은 `A.B.C`이고, `code`(versionCode)는 android에만 있다. `size`는 바이트, `sha256`은 파일 내용의 sha256 hex다.
  플랫폼은 `manifest.json`에 항목이 있고 파일 크기가 그 `size`와 같을 때만 든다. 게시 중이거나 파일이 맞지 않으면 그 플랫폼은 없는 것으로 본다.
- `GET /v1/updates/{android|windows|macos}`: 파일 바이트를 흘려 보낸다. `Content-Type`은 `application/octet-stream`이고 `Content-Length`가 붙는다. 목록에 없는 플랫폼, 알 수 없는 이름, 없는 파일, 크기가 다른 파일은 404다. 내려받기 동시 수는 `/apk`와 합쳐 4개로 제한하며, 넘으면 429 `full`이다.
- 게시 폴더는 `AIRIS_UPDATES_DIR`(기본 `/root/Airis/Relay/dist/updates`)이다. 안에 `manifest.json`과 `android.apk`, `windows.exe`, `macos.dmg`가 있다. 서버는 읽기만 하고, 게시는 `tools/publish_update.py`가 한다.
- 게시: `python3 tools/publish_update.py <android|windows|macos> <파일> <버전> [--code N] [--dir 폴더] [--apk 파일]`. 파일은 임시 이름으로 복사한 뒤 이름을 바꾸고, `manifest.json`은 원자적으로 바꾼다. android는 `--code`가 필수이고, 같은 파일을 폴더의 상위 폴더 `airis.apk`(`/apk` 주소용)에도 둔다.
- 서버 코드 버전 0.1.2에서 생겼다. `/v1/health`의 `api`는 `0.1`로 그대로다.

```
curl 'http://100.64.0.1:8788/v1/updates'
curl -o airis.apk 'http://100.64.0.1:8788/v1/updates/android'
```

# Relay HTTP API (v1)

Base: `http://100.64.0.1:8788` (Tailscale only). `100.64.0.1`은 예시이며, 서버의 `AIRIS_RELAY_BIND`에 그 컴퓨터의 Tailscale IP를 정합니다(기본값은 `127.0.0.1:8788`).

Every route except `/v1/health` needs
`Authorization: Bearer <token>`; otherwise 401. Bodies are JSON (max 256 KiB).
Errors: `{"error":"<code>","message":"<Korean, from sessions::Error Display>"}` with
not_found 404, busy 409, invalid 400, full 429, storage 500, closed 503.

## Types
- Conversation: `{"id":1,"title":"...","engine":"claude|codex|grok","model":null,"effort":null,"state":"idle|queued|running|interrupted","updated":<unix ms>}`
- Entry: `{"seq":1,"role":"user|assistant","engine":"claude","text":"...","ok":true,"stopped":false,"error":null,"time":<unix ms>}`
- Done: `{"ok":true,"text":"...","stopped":false,"error":null|"<Korean>","model":null,"effort":null,"thinking":null,"context":null}`

## Routes
| Method, path | Body | Response |
|---|---|---|
| GET /v1/health | | `{"ok":true,"version":"..."}` |
| GET /v1/models | | `Models` (below) |
| GET /v1/conversations | | `[Conversation]` (newest first) |
| POST /v1/conversations | `{"engine":"claude","title"?,"model"?,"effort"?}` | Conversation |
| GET /v1/conversations/{id}?after=<seq> | | `{"info":Conversation,"entries":[Entry],"partial":"","status":null,"cursor":<n>}` |
| POST /v1/conversations/{id}/messages | `{"text":"..."}` | `{"ok":true}` (sending while running adds to the running turn) |
| POST /v1/conversations/{id}/interrupt | | `{"ok":true}` |
| POST /v1/conversations/{id}/engine | `{"engine":"codex","model"?,"effort"?}` | Conversation |
| DELETE /v1/conversations/{id} | | `{"ok":true}` |
| GET /v1/events?ping=<seconds> | | Server-Sent Events, all conversations |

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
| changed | `info`: Conversation |
| message | `entry`: Entry |
| deleted | |
| reset | the client lagged behind; reload lists and the open conversation (`n` and `id` are 0) |

Limits: at most 8 event streams; opening a ninth ends the oldest one (reconnect with backoff).
A correct token is always accepted. After 10 wrong tokens within a minute an address gets 429
`full` instead of 401 for wrong ones (requests without `Authorization` are not counted). A body
over 256 KiB gets 413 `invalid`. At most 4 `/apk` downloads at once (429 `full`). A connection
that sends no complete request header for 30 s is closed, including an idle keep-alive one.

Also served without auth: `GET /apk` (the Android app file, 404 if absent).

A comment line `: ping` is sent every `ping` seconds (query parameter, default 60, clamped to
20..600; a longer interval saves battery on mobile clients). Clients reconnect with backoff, reload the open
conversation, and ignore events whose `n` is not above its `cursor` for that conversation.

Order when (re)loading: open `/v1/events` first, wait for the 200 response, then load the list and
the conversation, so nothing falls between them (buffer events until the history arrives).
`n` and `cursor` start again from 0 when the server restarts: after every reload replace the stored
cursor with the new one, even if it is smaller; never keep the maximum.

## 상태 (읽기 전용)

다른 프로그램이 Airis가 작업 중인지 보는 용도다. 인증은 상태 토큰(`AIRIS_RELAY_STATUS_TOKEN_FILE`, 기본값 `/etc/airis-relay/status-token`)으로만 한다. 이 경로에서 접속 토큰은 401, 상태 토큰은 위 경로 말고는 모두 401이다. 틀린 토큰은 같은 제한(1분에 10번)을 받는다.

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
curl -H "Authorization: Bearer <상태 토큰>" http://100.64.0.1:8788/v1/status
```

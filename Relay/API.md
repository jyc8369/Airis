# Relay HTTP API (v1)

Base: `http://100.64.0.1:8788` (Tailscale only). `100.64.0.1`은 예시이며, 서버의 `AIRIS_RELAY_BIND`에 그 컴퓨터의 Tailscale IP를 정합니다(기본값은 `127.0.0.1:8788`).

No token. Access is decided by network address and by the request's headers, on every route:
- The peer must be loopback (`127.0.0.0/8`, `::1`) or Tailscale (`100.64.0.0/10`, `fd7a:115c:a1e0::/48`); otherwise 403 `forbidden`.
- A request with an `Origin` header, or with `Sec-Fetch-Site` other than `none`, gets 403 `forbidden`.
- `Host` must be the bound address (`100.64.0.1:8788`; only the bare address when the port is 80); otherwise 403 `forbidden`.
- A request with a body must be `Content-Type: application/json`; otherwise 415 `unsupported_media`. An empty POST needs no body or type.
- An `Authorization` header is ignored.

Anyone who can reach the server's address on the tailnet has full control of the server. Bodies are JSON (max 256 KiB).
Errors: `{"error":"<code>","message":"<Korean, from sessions::Error Display>"}` with
not_found 404, busy 409, invalid 400, full 429, storage 500, closed 503; plus forbidden 403 and unsupported_media 415 from the checks above.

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
| GET /v1/usage?refresh=1 | | `{"time","providers":[...]}`, 사용량 (아래) |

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

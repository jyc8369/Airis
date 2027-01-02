# Relay HTTP API (v1)

Base: `http://100.64.0.1:8788` (Tailscale only). `100.64.0.1` is an example; set `AIRIS_RELAY_BIND` on the server to that computer's Tailscale IP (the default is `127.0.0.1:8788`).

Client access is decided by network address and by the request's headers, on every route. Agent attachment uploads also require an adapter-scoped token:
- The peer must be loopback (`127.0.0.0/8`, `::1`) or Tailscale (`100.64.0.0/10`, `fd7a:115c:a1e0::/48`); otherwise 403 `forbidden`.
- A request with an `Origin` header, or with `Sec-Fetch-Site` other than `none`, gets 403 `forbidden`.
- `Host` must be the bound address (`100.64.0.1:8788`; only the bare address when the port is 80); otherwise 403 `forbidden`.
- A request with a body must be `Content-Type: application/json`; otherwise 415 `unsupported_media`. An empty POST needs no body or type.
- An `Authorization` header is ignored.

- The exceptions are `POST /v1/attachments` and `POST /v1/agent-attachments`, whose bodies are the files themselves and must be `Content-Type: application/octet-stream`. Every other route takes JSON.

Anyone who can reach the server's address on the tailnet has full control of the server. JSON bodies are at most 256 KiB. A file upload is at most 20 MiB (the only larger body).
Errors: `{"error":"<code>","message":"<English, from sessions::Error Display>"}` with
not_found 404, busy 409, invalid 400, unsupported 400, too_large 413, full 429, storage 500, closed 503, engine 502, timeout 504; plus forbidden 403 and unsupported_media 415 from the checks above.

## Types
- Conversation: `{"id":1,"title":"...","engine":"claude|codex","model":null,"effort":null,"state":"idle|queued|running|interrupted","updated":<unix ms>,"archived":false,"context":null,"agents":[],"queued"?:[Held],"queue_paused"?:true}` (`queued` and `queue_paused` are absent when nothing is held or the queue is not paused; see Message queue)
- Held: `{"id":"<32 hex>","text":"...","attachments":[<attachment>],"created":<unix ms>}` (a message waiting in the queue, see Message queue)
- Context: `{"used":<tokens>,"window":<tokens|null>,"model":null,"compactions":0,"updated":<unix ms>}` (`context`, see Context and subagents)
- Agent: `{"id":"...","title":"...","state":"running|done|failed","started":<unix ms>,"ended":<unix ms|null>,"status":null,"parent":null,"model":null}` (`agents`, see Context and subagents)
- Entry: `{"seq":1,"role":"user|assistant","engine":"claude","text":"...","ok":true,"stopped":false,"error":null,"time":<unix ms>,"attachments":[],"work":[WorkItem],"work_dropped":<n>}`, where each attachment is `{"id":"<32 hex>","name":"...","size":<bytes>}`. `work` and `work_dropped` are present only on assistant entries that did something (see Work log); otherwise both are absent.
- WorkItem: `{"id":"<32 hex>","kind":"command|read|edit|agent|mcp|web|other","title":"...","description"?:"...","at":<unix ms>,"ok"?:true|false,"text_offset":<n>,"path"?:"...","added"?:<n>,"removed"?:<n>,"hidden":false}` (see Work log)
- Done: `{"ok":true,"text":"...","stopped":false,"error":null|"<English>","model":null,"effort":null,"thinking":null,"context":null,"window":null}`

## Routes
| Method, path | Body | Response |
|---|---|---|
| GET /v1/health | | `{"ok":true,"version":"<crate version>","api":"0.1"}`. `api` is the API contract version (a constant) |
| GET /v1/models | | `Models` (below) |
| GET /v1/conversations | | `[Conversation]` (newest first) |
| POST /v1/conversations | `{"engine":"claude","title"?,"model"?,"effort"?}` | Conversation |
| GET /v1/conversations/{id}?after=<seq> | | `{"info":Conversation,"entries":[Entry],"partial":"","status":null,"cursor":<n>}` |
| PATCH /v1/conversations/{id} | `{"title"?,"archived"?}` (at least one; a blank title is 400) | Conversation (as the server now sees it) |
| POST /v1/conversations/{id}/messages | `{"text"?:"...","attachments"?:["<id>",...],"queue"?:bool}` (text or attachments required) | `{"ok":true}` when sent at once. `{"ok":true,"queued":"<id>"}` when held (`queue: true`, or any message while some are already held). Without `queue`, a message sent while a turn runs adds to that turn. 429 `full` beyond 20 held. See Message queue |
| DELETE /v1/conversations/{id}/queue/{qid} | | `{"ok":true}`. Removes one held message. 404 `not_found` for an unknown conversation or message |
| POST /v1/conversations/{id}/queue/{qid}/send | | `{"ok":true}`. Sends a held message now (into the running turn if one runs) and resumes a paused queue. 404 `not_found` as above |
| GET /v1/conversations/{id}/work/{item} | | Detail of one work item, see Work log. `Cache-Control: no-store`. 404 `not_found` for an unknown conversation or item, a hidden item, or detail dropped to keep the budget |
| POST /v1/conversations/{id}/compact | | `{"ok":true}`. 409 while working, while messages are queued, or while messages are held; 400 `unsupported` for codex |
| POST /v1/conversations/{id}/fork | `{"title"?:"..."}` (`{}` if none) | 201 Conversation (the new one). 400 `unsupported` when the engine cannot split here (see Forks and side questions). Never 409 for claude and codex |
| POST /v1/conversations/{id}/btw | `{"text":"...","history"?:[{"question":"...","answer":"..."}]}` | `{"answer":"..."}`. Side question, see Forks and side questions. `history` up to 20 pairs (400 `invalid` beyond, or a blank question), 64,000 characters in all (413 `too_large` beyond); 409 `busy` when there is no finished turn to ask from while it is working; 429 `full` when two are already running; 400 `unsupported` for codex; 504 `timeout` after 5 minutes (502 `engine` when the CLI fails) |
| POST /v1/attachments?name=<percent-encoded> | raw file bytes, `Content-Type: application/octet-stream` | `{"id":"<32 hex>","name":"...","size":<bytes>}` |
| POST /v1/agent-attachments?name=<percent-encoded> | raw file bytes, `Content-Type: application/octet-stream`, `X-Airis-Send-Token` | attachment metadata for the active assistant turn (see Attachments) |
| GET /v1/attachments/{id} | | the file, `application/octet-stream`, `Content-Disposition: attachment; filename*=UTF-8''<name>`, 404 if unknown |
| POST /v1/conversations/{id}/interrupt | | `{"ok":true}`. Stops the running turn. Held messages are kept and the queue pauses (see Message queue) |
| POST /v1/conversations/{id}/engine | `{"engine":"codex","model"?,"effort"?}` | Conversation. 409 `busy` while working, while messages are queued, or while messages are held |
| DELETE /v1/conversations/{id} | | `{"ok":true}` |
| GET /v1/events?ping=<seconds> | | Server-Sent Events, all conversations |
| GET /v1/usage?refresh=1 | | `{"time","providers":[...]}`, Usage (below) |
| GET /v1/push | | `{"fcm":bool,"apns":bool}`: which sending targets are configured and on. No tokens or config values. Push notifications (below) |
| POST /v1/push/devices | `{"platform":"fcm"\|"apns","token":"...","sandbox"?:bool}` (`sandbox` only matters for apns) | `{"ok":true}`. Registering the same device again still counts as one device |
| DELETE /v1/push/devices | `{"platform","token"}` | `{"ok":true}`. Deleting a device that is not registered also returns `ok` |
| GET /v1/docs | | `{"revision":"<sha256 hex>","files":[{"path","hash","size","modified"}]}`, Docs (below) |
| GET /v1/docs/file?path=<percent-encoded> | | File bytes (type depends on extension), Docs (below) |
| GET /v1/agents | | `{"available":bool,"jobs":[DelegateJob]}`, Delegate jobs (below). `Cache-Control: no-store` |
| GET /v1/updates | | List of published updates `{"android"?,"windows"?,"macos"?}`, Updates (below) |
| GET /v1/updates/{android\|windows\|macos} | | Update file bytes (`application/octet-stream`); 404 if absent. Updates (below) |

## Attachments

1. Send the file contents as-is to `POST /v1/attachments?name=<name>`. Take the `id` from the response.
2. When sending a message, put those `id`s in `attachments`. Up to 10 per message; each file up to 20 MB.
   A missing id gives 400 `invalid`. 11 or more gives 400 `invalid`.
3. The entry (`Entry.attachments`) keeps the name and size. Download with `GET /v1/attachments/{id}`.

Assistant entries also carry `attachments`, with the same metadata and download route. They arrive in the normal `message` event and history when the assistant turn ends, including empty-text, stopped and failed replies.

Agents can run `airis-send <path>...` during a turn. The relay supplies `AIRIS_RELAY_URL` and an adapter-scoped `AIRIS_SEND_TOKEN` to both Claude and Codex. The command accepts regular local files only, excluding the relay state and attachment directories and paths under `/etc/airis*`. Each file is sent as raw bytes with `Content-Type: application/octet-stream` to `POST /v1/agent-attachments?name=<percent-encoded>`, with the `X-Airis-Send-Token` header. The normal relay address and Host checks apply. The response is the attachment metadata. The token identifies the conversation automatically and is valid for that adapter's active turn only. A turn accepts at most 10 files in total, each from 1 byte to 20 MB. Invalid tokens and excess counts give 400; inactive turns give 409; oversized files give 413. Successfully sent files are retained even if a later file or the turn fails.

The server stores files in `<state folder>/attachments/<number>/`. The number is 16 random bytes in hex, and the name is written literally in a file called `name`. The stored file is named `data`, or `data.pdf` style when the name ends in a short alphanumeric extension. The name the user gave is never used in a path, so `../` cannot lead outside the folder. Permissions are 0600.

Files are not passed to the CLI directly. Instead, a list of paths is appended to the end of the message. All three CLIs can use the same user's file-reading tool, so images and PDFs are opened with that tool.

```
[첨부 파일] 아래 경로의 파일을 읽을 수 있습니다.
- 메모.txt (5 bytes): /var/lib/airis-relay/attachments/<number>/data.txt
```

The server appends this block to the message for the CLI. It is model-only text, in Korean, and is never shown to the user: it says "You can read the files at the paths below." The sample filename `메모.txt` is a user-content example.

## Context and subagents

- `context` holds only values the CLI reported. `used` is the input tokens of the last model call (including cache). `window` is filled when Claude reports it in `modelUsage` of `result` or Codex reports it as `modelContextWindow`. A conversation that has never received a value has `context` set to `null`.
- `compactions` is the number of times the CLI shortened the conversation. It counts both requested and automatic shortening (Claude's `compact_boundary`, Codex's `contextCompaction` item). Changing the engine resets the count to 0.
- `context.parts` (breakdown ratios) does not exist, because the CLI does not report per-item tokens in its output.
- `agents` is the list of subagents from the last task, plus background ones still running from earlier tasks. It is built from Claude's `Task` (or `Agent`) tool calls. The title is the `description` the CLI gives, and the progress text comes from tool use inside that agent.
  - `parent`: the `id` of the subagent that called this agent. `null` if the conversation called it directly. Calls to `Task`/`Agent` inside a subagent arrive in the CLI output tagged with that agent's `parent_tool_use_id`, so that number is used as `parent`. Depth is not limited.
  - `model`: the `model` from the tool input (for example `"haiku"`). `null` if the input has no model.
  - When a result arrives, the agent becomes `done` (or `failed`). If the result is `is_error`, it is `failed`. When the task ends, any agent still running is also ended (`done` if the task succeeded, otherwise `failed`; `ended` is that time), except a background one: Claude runs it on after the reply, and it ends when the CLI reports that it did (or `failed` if the CLI process goes away). While one runs, the CLI is not closed as idle.
  - The list is kept after the task ends. It is cleared when the next task starts. When a saved conversation is reopened, any agent that had not ended becomes `failed`.
  - The list remembers up to the last 50 agents.
  - Codex subagents are not visible in the CLI output, so the list is always empty (`[]`).

## Work log

What the agent did during a reply: commands run, files read or edited, sub-agents, MCP and web calls, and other tools. The apps can use it to draw lines such as "Ran 3 commands" or "Report from subagent X". It is additive: the entry's `text` is unchanged, and old clients ignore `work`.

**Items.** A WorkItem is one unit, in the order it happened. `kind`:
- `command`: a shell command. `title` is the CLI's one-line description if it gave one, otherwise the command itself (shell wrappers such as `/bin/bash -lc '...'` are removed).
- `read`: reading or searching files. `path` is the file (or the tool name if there is no path).
- `edit`: a file change. `title` and `path` are the file path. `added` and `removed` are the number of lines. One item per changed file.
- `agent`: a sub-agent (Claude's `Agent`/`Task` tool). `title` is its description. Its final report is in the detail (`report`).
- `mcp`: an MCP tool. `title` is `server: tool`.
- `web`: a web fetch or search.
- `other`: any other tool, with the tool name as `title`.

`title` is one line, at most 120 characters, and redacted. `ok` is `true` or `false` when the result is known, and absent while the item runs or when the CLI does not report a result. `text_offset` is the number of characters of the reply's `text` that came before the item, so the apps can interleave the text and the items (text segments and items in order). Characters are counted as in the `text` events.

**Limits.** At most 200 items per reply. When there are more, the oldest are dropped and `work_dropped` in the entry says how many. Live `work` events are not capped, so a long reply can send more than 200 of them; the entry is the final list.

**Detail.** The large parts are read with `GET /v1/conversations/{id}/work/{item}` (`id` from the WorkItem):

```json
{"id":"...","kind":"command","title":"Say hi","path":null,"hidden":false,
 "command":{"text":"echo hi","truncated":false},
 "output":{"text":"hi\n","truncated":false},
 "diff":null,
 "report":null}
```
- `command`: the command line, up to 8 KB (head kept, `truncated` set when cut).
- `output`: the result text, up to 32 KB: the first 16 KB and the last 16 KB, joined by a line `...` when cut.
- `diff`: `{"lines":[{"op":"+"|"-"|" ","old":<line or null>,"new":<line or null>,"text":"..."}],"truncated":false}` for edits. `+` is added (has `new`), `-` removed (has `old`), space is context (both). A new file is all `+`. Up to 64 KB of line text.
- `report`: a sub-agent's final report (Markdown text), up to 32 KB. The CLI's hand-back frame and usage lines are removed.
- A part that does not apply is `null`. `path` is the file, if any.

A detail is written when the item starts (the command) and again when the result arrives (output, diff, report). It is available while the reply runs.

**Hidden items.** A file that looks like a secret is `hidden: true`: `.env`, `.env.*`, `*.pem`, `*.key`, `id_rsa*`, `id_ed25519*`, `.netrc`, `auth.json`, `credentials*`, `account.json`, `hosts.json`, and anything under `/etc/airis`. A command that names such a file is hidden too. A hidden item keeps its `title`, `path`, `ok`, and `text_offset`. It has no `added`/`removed` and no detail (the detail route returns 404).

**Redaction.** Every title, command, output, diff line, and report passes through the same redaction before it is kept: `key=value` and `--password value` when the key names a password, token, secret, API key, access key, private key, or credential; `Authorization:` headers (the value and the scheme, such as `Bearer`); token shapes such as `ghp_…`, `github_pat_…`, `glpat-…`, `xox…`, `AKIA…`, `AIza…`, `sk-…` and JWTs; and private key blocks (replaced by `[private key removed]`). This is pattern matching. It can miss a secret that has none of these shapes.

**Storage.** Detail is kept outside the conversation file, in `<state folder>/work/<conversation number>/<item id>.json` (0600). Each conversation keeps at most about 8 MB of detail. When a reply ends and that is exceeded, the detail of the oldest items is deleted first (their summaries stay, and the detail route returns 404). Files no entry refers to are deleted then too. Deleting the conversation deletes its folder.

**While a reply runs.** Its items arrive only as `work` events. `GET /v1/conversations/{id}` includes them in the reply's entry once the reply ends. Reloading the conversation during a reply does not show items that already started; they appear in the entry when it ends.

**What each CLI reports.** Checked against the installed CLIs with one small prompt each (Claude 2.1.358 via stream-json, Codex via `app-server`), unless marked otherwise.

| Kind | Claude | Codex |
|---|---|---|
| command (command, output, result) | yes (`Bash`, confirmed) | yes (`commandExecution`: command, aggregated output, exit code, status; confirmed) |
| read | yes (`Read`, `Ls`, `Glob`, `Grep`; output is the file text; confirmed `Read`) | no separate item: reads run as commands and appear under `command` |
| edit (path, counts, diff) | yes (`Edit`, `Write`, `MultiEdit`, `NotebookEdit`; from the old/new text; confirmed `Edit`) | yes (`fileChange`: one item per file, diff from the CLI; confirmed) |
| agent (title, report) | yes (`Agent`, the CLI's name for `Task`; report from the result, confirmed) | not confirmed (`collabAgentToolCall`, title from its tool name; no report) |
| mcp | yes (`mcp__server__tool`; result text; not confirmed with a real MCP server) | yes (`mcpToolCall`; result or error text; not confirmed) |
| web | yes (`WebFetch`, `WebSearch`; title only, no output stored; not confirmed) | yes (`webSearch`; title `Search: <query>`; not confirmed) |
| other | yes (any other tool, by name) | yes (`dynamicToolCall`; not confirmed) |

Claude's sub-agents: calls made inside a sub-agent are not work items of the reply; they belong to that sub-agent (see `agents`). Only the top-level `Agent` call is an item.

## Message queue

A message can be held until the running turn ends. Clients that do not send `queue` see no change.

**Holding.** A message is held when `"queue": true` is sent and the conversation is not free (a turn is running or settling, or something is waiting to go to the CLI). A plain message is also held when messages are already held, so that the order is kept; it joins the end of the line. Otherwise a plain message is sent as before: while a turn runs, it is added to that turn.
- A held message is not in `entries`, is not sent to the CLI, and is listed in the conversation's `queued`, in order.
- The response is `{"ok":true,"queued":"<id>"}`. A message sent at once gets `{"ok":true}`.
- `queue: true` on an idle conversation with nothing held is a normal send.

**Delivery.** Held messages run one per turn, in order. The next one is delivered when the previous turn has ended (after the settle time, if the turn had steered messages) and the queue is not paused. Delivery makes it a normal user entry, announced with a `message` event, starts a new turn, and removes it from `queued`. Its attachments are given to the CLI the same way as for any message.

**Pausing.** The queue pauses (`queue_paused: true`) when:
- the user interrupts. The held messages stay;
- a turn fails (not a stop). The same applies when the CLI cannot start for a held message;
- the server restarts. A queue saved with held messages is loaded paused.

While paused, nothing is delivered. The conversation is idle, not `queued`.
It resumes when the user sends any new message (the held ones go first, then the new one) or calls `POST /v1/conversations/{id}/queue/{qid}/send` (which sends that message now, into the running turn if one runs).

**Removing.** `DELETE /v1/conversations/{id}/queue/{qid}` removes one held message. Deleting the conversation drops all its held messages. Their attachment files are not deleted.

**Limits.** At most 20 held messages per conversation. A 21st gets 429 `full`. The limit is on held messages only. Messages that have been delivered are not counted.

**Saving.** Held messages (with their text, attachments, and creation time) are saved with the conversation, so they survive a restart. A file saved before this version has none and loads as before.

**Status and push.** A held message that is not paused makes the conversation `queued` while no turn runs, and counts as working in `GET /v1/status`. A turn that ends while messages are still held to run sends no push notification. The push is sent when the queue drains (its last turn ends) or when a turn fails.

**Other operations.**
- Compaction and changing the engine are refused with 409 `busy` while messages are held, the same as while a turn or queued work is running. The held messages are not lost. Remove them or send them first.
- Forking copies only the conversation's history and CLI position, so held messages are not in the fork.
- Side questions (`btw`) do not read or change the queue.

## Forks and side questions

`POST /v1/conversations/{id}/fork` splits the current conversation and creates a new one. The new conversation's history is copied only up to the last completed normal turn, and the new conversation's CLI context is split at that same point. This works even while the original is answering; a turn still in progress is not included. Messages added to the original after the fork are not included in the fork, and the fork keeps working even if the original is deleted. The new conversation's title is `title` if one was given; otherwise it is `<original title> (fork)`, .
The fork's CLI conversation is created when its first message is sent. Until then, the original's position stays in the conversation.
- Claude: cut at the `uuid` of the last normal turn's top-level assistant message (`--resume --fork-session --resume-session-at`).
- Codex: cut at the last normal turn ID (`lastTurnId`) (`thread/fork`).
- Forking a conversation that has no messages yet produces an empty conversation.

`POST /v1/conversations/{id}/btw` answers one side question. It borrows the conversation's context and returns only the answer.
It does not change the history, state, or CLI conversation number. It can be used while the original is answering; in that case, only the context up to the last completed turn is used.
It works only with Claude: all tools, MCP servers, and skills are turned off, and no session file is written. Codex cannot turn off its tools, so it returns 400 `unsupported`.
If `history` contains earlier side questions and answers, they are sent before this question, marked `[앞선 곁질문과 답 ...]`, in the order `질문 N:` and `답 N:`. This question comes after `[이번 곁질문]`. These wrappers are model-only text, in Korean, and are never shown to the user. This list is not stored either.
At most 2 can run at once (429 `full` beyond that). The time limit for one is 5 minutes (504 `timeout`). The answer is not stored.

## Compaction

`POST /v1/conversations/{id}/compact` works only with Claude. When the conversation is idle, it sends `/compact` to the CLI and records that turn's answer.
If the answer is empty, it records `Conversation compacted.`. While working, or when messages are queued or held (see Message queue), it returns 409 `busy`. Codex returns 400 `unsupported`.
Only automatic compaction by Codex is counted in `compactions`.

## Models
`{"claude":[{"id":"opus","label":"Opus","efforts":["low","medium","high","xhigh","max"]}],"codex":[...]}`

Pick `model` and `effort` from these lists; `null`/omitted means the engine's default (`default`).
The order is the engine's preference. An empty model array means "unknown": offer only the default. An
empty `efforts` means that model takes no effort setting. Cached for about 10 minutes (30 s when an
engine was unknown); the first call can take a few seconds.

## Events
Each SSE message is one `data:` line of JSON: `{"n":<global seq>,"id":<conversation id>,"type":...}`.
| type | extra fields |
|---|---|
| turn_started | |
| text | `text` (append) |
| status | `text` (short activity description in English) |
| done | `done`: Done |
| changed | `info`: Conversation (sent when compaction, subagents, name, archive status, or the held messages or their pause change) |
| work | `index`: number (the item's position in the reply, from 0), `item`: WorkItem (the summary only). Sent when the item starts and again, with the same `index` and `id`, when its result arrives (`ok`, and `path`/`added`/`removed` may then be filled in) |
| message | `entry`: Entry |
| deleted | |
| reset | the client lagged behind; reload lists and the open conversation (`n` and `id` are 0) |

Clients ignore unknown `type` values (the current Airis apps do). The `work` event is new; no existing event changed.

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

## Usage (read-only)

Asks only for the remaining limits from the Claude and Codex CLIs. No model is called. The two providers are always returned in the order `claude`, `codex`.

```
{"time":<unix ms>,"providers":[
 {"engine":"claude","ok":true,"error":null,"plan":null,"fetched":<unix ms>,"stale":false,
  "limits":[{"name":"5-hour","used_percent":94.0,"resets_at":<unix ms|null>},{"name":"Weekly","used_percent":23.0,"resets_at":...}]},
 {"engine":"codex", ...}
]}
```

- On failure, `ok:false`, `error` is a short English sentence, and `limits` is `[]`. The raw CLI output, paths, and account information are neither included in the response nor written to logs.
- When the Claude CLI returns no structured limits, they are read from the text of the same `/usage` run, with the same names.
- When a lookup fails, the last successful limits are returned for up to 1 hour with `ok:true`, `stale:true`, `fetched` set to when they were received, and `plan` ending in `stale, as of <server local time>`. Limits whose reset time has passed are left out.
- `error` is `Sign-in is required.` only when the CLI says it is signed out; old limits are then discarded. Other failures without a recent value say `Usage information is temporarily unavailable.` (or the more specific sentence, such as `Timed out.`).
- `used_percent` is 0..100. Names are short English labels; when there is a scope, it is appended like `Weekly · Opus` ("weekly · Opus").
- If one provider takes longer than 25 seconds, it is cut off. If one fails, the others are still returned as usual.
- The answer is remembered for 60 seconds. `refresh=1` asks again only if 10 seconds have passed since the last lookup. Overlapping requests share one lookup.
- The response has `Cache-Control: no-store`.

```
curl http://100.64.0.1:8788/v1/usage
```

## Status (read-only)

For other programs to see whether Airis is working. There is no token; only the "No token" rules above (address and header checks) apply.

| Method, path | Response |
|---|---|
| GET /v1/status | `{"version":1,"state":"idle\|working\|unknown","since":<unix ms>,"time":<unix ms>,"sources":[{"name":"app","state":"idle\|working\|unknown","active":<n>},{"name":"delegate","state":"idle\|working\|unknown","active":<n>}]}`. The `delegate` source is left out when there is no daemon socket |
| GET /v1/status/events | Server-Sent Events. On connect, sends the current state; sends the whole state again whenever the state or the number of streams changes. While a stream is open, the delegate daemon is read again every 5 seconds, so a delegate change is sent without any app change |

- `app`: `working` if at least one conversation is working, has queued messages (including held messages that are not paused, see Message queue), or has a sub-agent still running in the background after its turn ended (its conversation `state` is then `idle`). `active` is the number of agents at work: one for each conversation that is working or has queued messages, plus every sub-agent still running (nested ones too). A finished turn with two background sub-agents counts 2; a working turn with two counts 3. `unknown` if the manager does not respond.
- `delegate`: the delegate daemon's running jobs (the daemon's `list_agents`, see Delegate jobs). `active` is the number of jobs in state `running`, from every agent name. Queued and held jobs do not count. `working` when `active` is above 0, otherwise `idle`. `unknown` if the socket exists but the daemon does not answer in 2 seconds or answers with something unreadable. If there is no socket file, the source is left out.
  A delegate job is counted only here, and an app sub-agent only in `app`; the two are separate sources, so nothing is counted twice.
- `state`: `working` if any source is `working`; otherwise `unknown` if any source is `unknown`; otherwise `idle` when all are `idle`.
- `since`: when the overall `state` last changed. Counted from when the server started.
- `since` for `delegate` is when the server first saw the change. Without an open stream, the daemon is read only when a request comes in, so `since` can be later than the job's real start.
- No titles or contents are included. The response has `Cache-Control: no-store`.
- `: ping` arrives every 60 seconds. Up to 4 streams can be open at once; opening a fifth closes the oldest.

```
curl http://100.64.0.1:8788/v1/status
```

## Delegate jobs (read-only)

For the app to list the delegate daemon's jobs (Claude and Codex jobs run through `delegate`). The "No token" rules above apply as written. Nothing is changed.

- The daemon socket is `AIRIS_DELEGATE_SOCKET`. Default: `.airis/delegate/delegate.sock`, the daemon's own default, relative to the server's working folder.
- `GET /v1/agents` returns `{"available":bool,"jobs":[DelegateJob]}`.
  - `DelegateJob`: `{"id":"<job id>","task_id":"...","agent":"claude|codex","model":"...|null","state":"queued|running|held|succeeded|failed|cancelled|blocked|dropped","workdir":"...|null","depends_on":["<job id>",...],"depth":<n>,"created":<unix ms>,"updated":<unix ms>}`.
  - Listed: every `queued`, `running` and `held` job, plus jobs whose `updated` is within the last 24 hours. Newest `updated` first, at most 200. Jobs whose `agent` is not `claude` or `codex` are left out.
  - `workdir` is only the last two components of the job's folder (for example `work/Relay`). If the daemon does not send the folder, it is `null`.
  - Never included: prompts, instructions, commands, verification commands, logs, summaries, final messages, and error text. Only the fields above are sent.
  - `available` is `false`, with `"jobs":[]`, when the socket file is missing, the daemon does not answer within 2 seconds, or its answer cannot be read.
- The daemon's answer is reused for 2 seconds.
- `Cache-Control: no-store`. Only `GET` is a route; other methods are refused.

```
curl http://100.64.0.1:8788/v1/agents
```

## Push notifications

When a conversation's turn ends, a notification is sent to the registered devices. Both success and failure send one; a turn the owner stopped does not. A turn that ends while held messages are still to run sends none; the notification comes when the queue drains or the turn fails (see Message queue). Sending does not make the turn wait, and a failed send does not change how the turn ends.

- Up to 20 devices. When exceeded, the longest-registered one is dropped first. If the token shape is wrong, 400 `invalid`.
  - `fcm`: 32 to 4096 characters, letters and digits plus `:`, `_`, `-`.
  - `apns`: 64 hex digits (case-insensitive; stored in lowercase). With `sandbox: true`, it is sent to the Apple sandbox.
- The device list is saved as `push.devices` in the state folder, with 0600 permissions. Tokens the server is told are invalid (FCM `UNREGISTERED`, APNs 410 and `BadDeviceToken`) are removed automatically.
- Config files are set by environment variables (see `README.md`). A target without config stays off, and the server runs normally. Check whether it is on with `GET /v1/push`.

Notification content. The title and a reply preview pass through Apple and Google and show on the lock screen.

- Title: the conversation title as one line, at most 60 characters (`…` when cut). Markup is stripped and it is redacted. If there is no title, it is `Airis`.
- Body on success: the start of the final reply as plain text, at most 150 characters (`…` when cut). Headings, emphasis, code marks, quote marks, list markers, table pipes, and link addresses are removed, and whitespace is collapsed. Redaction runs first, and a private key block or a fenced code block or line that looks like a secret is dropped. If nothing is left, the body is `Claude finished its work` (the engine name is `Claude`, `Codex`, or `Grok`).
- Body on failure: `Claude work failed: <short error message>`, or `Claude work failed` when there is no message. The error message is one of the fixed messages from the server (such as `The CLI failed to run.`), redacted.
- Limits are in characters, so Korean text stays under the 4 KB APNs limit.
- FCM data: `{"title":…, "body":…, "conversation":"<conversation number, as a string>"}`. Notifications are grouped into one per conversation (`collapse_key` `conversation-<number>`).
- APNs: the same title and body in `aps.alert`, and the same number in the top-level key `conversation`. `apns-collapse-id` is `conversation-<number>`.
```
curl -X POST http://100.64.0.1:8788/v1/push/devices -H 'Content-Type: application/json' \
  -d '{"platform":"fcm","token":"<token the app received>"}'
```

## Docs (read-only)

For the app to read the Obsidian vault (`AIRIS_VAULT`, default `/root/Airis/Airis-Vault`) in read-only mode. The "No token" rules above apply as written. The vault is not changed.

- `GET /v1/docs`: a list sorted by `path`. `path` is relative to the vault root and is separated by `/`. `hash` is the sha256 hex of the file contents, `size` is in bytes, and `modified` is in Unix seconds.
  `revision` is the sha256 hex of each `files` entry's `path`, `\n`, `hash`, `\n` concatenated in order. If the folder does not exist, `files` is an empty array and `revision` is the sha256 of empty input.
  Included: files whose extension is `.md`, `.png`, `.jpg`, `.jpeg`, `.gif`, or `.webp` (case-insensitive), and `airis-graph.json` at the vault root. Excluded: files and folders starting with `.`, symbolic links, and other files.
- `GET /v1/docs/file?path=<percent-encoded>`: returns only the bytes of a file that can be in the list. `Content-Type` is chosen by extension (`.md` is `text/markdown; charset=utf-8`, `.json` is `application/json`), and the response has `Cache-Control: no-store`.
  `..`, empty segments, absolute paths, hidden segments, symbolic links (in the middle or at the end of the path), anything outside the vault, file types not allowed in the list, missing files, and a missing `path` all return 404 `not_found`. `+` is literal, not a space. `%2F` is the same as `/`.
- If a link is created while a file is being read, or a folder cannot be read, it returns 500 `storage`.

```
curl 'http://100.64.0.1:8788/v1/docs'
curl -G 'http://100.64.0.1:8788/v1/docs/file' --data-urlencode 'path=00 Home/Airis.md'
```

## Updates (read-only)

Where the app gets new versions. Distribution is handled by this server (GitHub Releases is not used). iOS is not included because TestFlight handles it. The "No token" rules above apply as written.

- `GET /v1/updates`: only published platforms appear as keys. If nothing is published, it returns `{}`.
  `{"android":{"version":"0.1.2","code":6,"size":123,"sha256":"<hex>"},"windows":{"version":"0.1.2","size":123,"sha256":"<hex>"},"macos":{...}}`
  `version` is `A.B.C`. `code` (versionCode) is present only for android. `size` is in bytes, and `sha256` is the sha256 hex of the file contents.
  A platform appears only if `manifest.json` has an entry for it and the file size matches that `size`. A platform being published, or with a file that does not match, is treated as absent.
- `GET /v1/updates/{android|windows|macos}`: streams the file bytes. `Content-Type` is `application/octet-stream` and `Content-Length` is set. A platform not in the list, an unknown name, a missing file, or a file with a different size returns 404. The number of simultaneous downloads is limited to 4 combined with `/apk`; beyond that, 429 `full`.
- The publish folder is `AIRIS_UPDATES_DIR` (default `/root/Airis/Relay/dist/updates`). It contains `manifest.json`, `android.apk`, `windows.exe`, and `macos.dmg`. The server only reads; publishing is done by `tools/publish_update.py`.
- Publishing: `python3 tools/publish_update.py <android|windows|macos> <file> <version> [--code N] [--dir folder] [--apk file]`. The file is copied under a temporary name and then renamed, and `manifest.json` is replaced atomically. For android, `--code` is required, and the same file is also placed at `airis.apk` in the parent of the folder (for the `/apk` address).
- Created in server code version 0.1.2. The `api` in `/v1/health` stays `0.1`.

```
curl 'http://100.64.0.1:8788/v1/updates'
curl -o airis.apk 'http://100.64.0.1:8788/v1/updates/android'
```

## Boards

A whiteboard is a list of drawing elements, kept one JSON file per board under `boards/` in the relay state folder (mode 600; the folder is mode 700). Writes are atomic. A deleted board moves to `boards/.trash/` and is no longer listed or readable. The "No token" rules above apply as written.

Board: `{"id":"<32 lowercase hex>","title":"...","rev":<int>,"created":<unix ms>,"updated":<unix ms>,"elements":[Element]}`. `rev` starts at 1 and goes up by one on every write.
Element: `{"id":"<1-64 chars of A-Z a-z 0-9 _ ->","type":"rect|ellipse|line|arrow|path|text|note","x","y","w","h","points","text","color"}`. Unknown fields are refused. Which fields a type takes:
- `rect`, `ellipse`, `text`, `note`: `x`, `y`, `w`, `h` required (numbers). `text` optional (a label, or the content of a text or note). No `points`.
- `line`, `arrow`: `points` required, exactly 2 `[x,y]` pairs. No `x`, `y`, `w`, `h`, `text`.
- `path`: `points` required, 2 to 2000 `[x,y]` pairs. No `x`, `y`, `w`, `h`, `text`.
- `color` optional: `default|red|orange|yellow|green|blue|purple`.
- Coordinates are finite numbers with `|value| <= 1000000`, in absolute board coordinates. Element ids are unique within a board. Array order is the drawing order.

Limits: 200 boards (the trash does not count; beyond that 429 `full`), 2000 elements per board, 1 MiB per board file (413 `too_large` beyond), title 1 to 200 characters with no control characters (surrounding spaces are trimmed), `text` 4000 characters. A board request body may be up to 2 MiB; larger is 413 `too_large`. Board routes do not use the 256 KiB JSON limit above. Invalid fields are 400 `invalid`.

| Method, path | Body | Response |
|---|---|---|
| GET /v1/boards | | `[{"id","title","rev","updated"}]`, newest first |
| POST /v1/boards | `{"title"?}` (an empty body is fine) | 201 Board. Without a title, `Untitled board` |
| GET /v1/boards/{id} | | Board. 404 `not_found` for an unknown or malformed id |
| PUT /v1/boards/{id} | `{"rev":<the rev you read>,"title"?,"elements"?}` (at least one of `title` and `elements`) | Board with rev+1. `elements` replaces the whole list. 409 `conflict` when `rev` is not the current rev; nothing is written |
| DELETE /v1/boards/{id} | | `{"ok":true}` |

Errors use the usual shape, `{"error":"<code>","message":"..."}`: 400 `invalid`, 404 `not_found`, 409 `conflict`, 413 `too_large`, 429 `full`, 500 `storage`.

Events: `/v1/events` also sends a board line on every accepted write, including delete: `{"type":"board","id":0,"board":"<id>","rev":<int>}`, plus `"deleted":true` on delete. `id` is always 0 for boards. Conversation events are unchanged.

```
curl -X POST 'http://100.64.0.1:PORT/v1/boards' -H 'Content-Type: application/json' -d '{"title":"Plan"}'
curl -X PUT 'http://100.64.0.1:PORT/v1/boards/<id>' -H 'Content-Type: application/json' -d '{"rev":1,"elements":[{"id":"a","type":"rect","x":0,"y":0,"w":120,"h":60,"text":"Hi"}]}'
```

The `airis-board` command (`src/bin/airis-board.rs`) does these calls for agents: `airis-board --url <relay> list | get <id> | new <title> | add <id> < elements.json | remove <id> <element-id>...`. Run `airis-board --help` for the element format and an example. `add` replaces an element with the same id and appends the rest. `add` and `remove` read the board, write it with the rev they read, and on 409 start again (up to 5 tries). The URL comes from `--url` or `AIRIS_RELAY_URL`.

### Delegate completion notices

Adapters receive the stable numeric `AIRIS_CONVERSATION_ID` alongside
`AIRIS_RELAY_URL`. The delegate daemon posts JSON to
`POST /v1/conversations/{id}/delegate-notices` with `job_id`, `task_id`,
`state` (succeeded, failed or held), and optional `error`.
The normal relay access rules apply, and the sender must be on the relay host. A successful response is `{"ok":true}`.
The job ID is remembered in the conversation's persistent state to make
retries idempotent. Notices wait for the current turn to finish, then start a
normal turn with the conversation's engine and model. Their visible text
explicitly identifies them as automatic notices and says they are not owner
instructions or approval. Pending notices may run even when owner messages
are paused. No job output is included.

## Dashboards

All routes use the normal relay address and JSON access checks. No AI call occurs.
IDs (dashboard and block) are client-selected, 1–64 ASCII letters, digits, underscores or hyphens.
Times are Unix milliseconds.

- `GET /v1/dashboards` returns an array of `{"id":"download","title":"Download","rev":3}` summaries.
  Poll every 2–5 seconds; fetch a dashboard when its revision or presence changes.
- `PUT /v1/dashboards/{id}` with `{"title":"Download"}` creates or renames a dashboard.
- `GET /v1/dashboards/{id}` returns `{"id":"download","title":"Download","rev":3,"blocks":{...}}`.
  Blocks are keyed by block ID. Each contains the layout fields below plus `value`,
  `updated_at` (last successful data update, null initially), `error` (string or null), and `stale` (boolean).
  Compute stale locally between polls using current time minus updated_at >= stale_after_ms, or when updated_at is null.
- `DELETE /v1/dashboards/{id}` deletes the dashboard.
- `PUT /v1/dashboards/{id}/blocks/{block}` creates or arranges a block.
  Layout example: `{"title":"Downloaded","kind":"progress","x":0,"y":0,"w":6,"h":2,"stale_after_ms":15000}`.
  Grid is 12 columns by 256 rows, zero-based, positive sizes within bounds. Overlap is allowed.
  Layout changes preserve values and status; changing kind requires deleting and recreating the block.
- `DELETE /v1/dashboards/{id}/blocks/{block}` deletes a block.
- `POST /v1/dashboards/{id}/blocks/{block}/value` accepts exactly one of `{"value":...}` or `{"error":"message"}`.
  A successful update clears the error and stamps updated_at. Failure preserves the last successful value/time.
  Initially value is null. Render the error independently of stale state.

Kinds and value formats:

| kind | push value | stored value |
| --- | --- | --- |
| number | finite JSON number | number |
| progress | number 0–100 | percent |
| line | finite JSON number | latest 300 `[timestamp_ms,number]` pairs |
| table | array of up to 100 rows of up to 12 scalar cells | same array |
| text | string up to 4000 UTF-8 bytes | string |

Table strings may be up to 256 bytes, titles 200 bytes, errors 1000 bytes, and
stale_after_ms must be 1000–86400000. Limits are 32 dashboards, 64 blocks each,
256 KiB request and 8 MiB total persisted JSON. Writes are serialized and atomically persisted.
Successful mutations return 204 and increment rev (deletion removes the item).
Missing resources return 404, invalid input 400/422, kind conflict 409, capacity 413.

### Script updates

Set `AIRIS_RELAY_URL` to the relay address (in agent sessions it is already set).
```sh
airis-dash new download 'Download'
echo '{"title":"Percent","kind":"progress","x":0,"y":0,"w":6,"h":2,"stale_after_ms":15000}' | airis-dash block download percent
echo 42.5 | airis-dash push download percent
airis-dash fail download percent 'Connection lost'
```

Create speed (line) and error count (number) blocks in the same way. A script
can call push repeatedly as the job advances, and fail when it encounters an
error. To keep a long-running script alive independently of an agent, start
it on the host, for example:
```sh
systemd-run --unit=download-monitor --collect --setenv="AIRIS_RELAY_URL=$AIRIS_RELAY_URL" /absolute/path/to/monitor.sh
```
The agent supplies the script and starts it. Relay receives only JSON data;
it never executes dashboard commands or stores source scripts.

### One-shot scheduled agent runs

From a Relay agent's shell:

```sh
airis-schedule add --in 60 'Check whether the relay swap succeeded and fix it if needed.'
airis-schedule add --at 1800000000 'Check the result at this Unix timestamp.'
airis-schedule list
airis-schedule cancel 'schedule:<id>'
```

The CLI uses `AIRIS_RELAY_URL` and `AIRIS_CONVERSATION_ID`. The scheduled
prompt returns to the same conversation and carries a prominent label identifying
it as the earlier agent's request, with no owner approval implied.

Host-local REST routes (same address and Host checks as delegate notices):

- `POST /v1/conversations/{id}/schedules` accepts
  `{"delay_seconds":60,"text":"check swap"}` or
  `{"at":1800000000000,"text":"check swap"}` (Unix milliseconds).
  Returns `{"id":"schedule:…","at":1800000000000,"text":"check swap"}`.
- `GET /v1/conversations/{id}/schedules` returns an array of those objects,
  including due runs that are still waiting for the conversation.
- `DELETE /v1/conversations/{id}/schedules/{sid}` cancels a pending run.
  Returns `{"ok":true}`; already submitted or unknown IDs return 404.

The minimum delay is 5 seconds. A conversation can have at most five pending
runs and at most five pending plus submitted scheduled runs since its last
owner message. Exceeding this budget returns 429, and an invalid time or prompt
returns 400. Delegate notices and scheduled prompts cannot reset the budget.

Schedules live in the conversation's atomic state file. Overdue runs enter the
persistent message queue on startup, in due-time order; they wait for a busy
conversation and can run through a paused owner queue. The queue entry and
schedule are removed in the same atomic save that records its submission.
Like normal turns, an interrupted CLI execution can be reported as interrupted.
External actions inside a prompt need their own idempotency if interrupted.

For a relay replacement, allow enough delay for swap.sh's idle wait and health
checks. Its rollback reinstalls the previous relay binary and does not restore
the state backup over the current conversation files. Both the replacement and
rollback binary must support schedules for missed runs to be fired on startup.
For the initial installation, schedule recovery becomes available after the
first successful upgrade. Keep the existing state directory through swaps.

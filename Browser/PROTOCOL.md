# Airis browser tool: wire contract (protocol "0.1")

Flow: agent --MCP/HTTP--> airis-browser (server, ct100) <--WebSocket-- airis-browser-host (Windows/Linux) <--Chrome Native Messaging--> extension --chrome.debugger--> tabs

Design rule from the owner: the agent has full control of every tab. No approval prompts, no site blocklist, no confirmation before actions, no password masking, no "share tab" step.

## Server `airis-browser`
Env:
- `AIRIS_BROWSER_BIND` (default `127.0.0.1:8790`); only loopback or Tailscale (100.64.0.0/10, fd7a:115c:a1e0::/48) addresses, otherwise refuse to start.
- `AIRIS_BROWSER_HOST_IPS` comma-separated peer IPs allowed on `/host` (loopback always allowed).
- `AIRIS_BROWSER_EXTENSION_DIR` folder holding the current extension (source of the `update` package; the host does not write it).

Any request carrying an `Origin` header is refused (403).
- `GET /health` -> `{"ok":true,"protocol":"0.1","connected":bool,"extension_version":string|null}`
- `GET /host` WebSocket upgrade (host connects here). One host at a time; a newer one replaces the older. Server sends WS ping every 20 s.
- `POST /mcp` MCP Streamable HTTP, plain JSON responses (no SSE): `initialize` (issue `Mcp-Session-Id`), `notifications/initialized` (202), `ping`, `tools/list`, `tools/call`. Peer must be loopback or the bind IP itself.

## Server <-> host (WebSocket text frames, JSON)
- host -> server, first frame: `{"type":"hello","protocol":"0.1","host_version":"0.1.0","extension_version":"0.1.0"}`
- server -> host: `{"type":"request","id":1,"agent":"<mcp session id>","method":"<tool name>","params":{}}`
- host -> server: `{"type":"response","id":1,"result":{}}` or `{"type":"response","id":1,"error":{"code":"...","message":"..."}}`

If the host's protocol differs from the server's, only `status` and `update` work; other tools fail with `PROTOCOL_MISMATCH`.
Request timeout 45 s -> `TIMEOUT`. No host -> `NOT_CONNECTED`. Host drop fails all pending requests with `NOT_CONNECTED`.

## Host <-> extension (Native Messaging: 4-byte little-endian length + UTF-8 JSON on stdin/stdout)
Native host name: `app.airis.browser`.
- extension -> host on connect: `{"type":"hello","protocol":"0.1","extension_version":"<manifest version>"}`. The host connects to the server only after this and forwards it as its own hello.
- host -> extension: the `request` frame unchanged. Extension answers with the `response` frame.
- host -> extension: `{"type":"server","connected":true|false}` and `{"type":"reload"}` (extension calls `chrome.runtime.reload()`).
- host -> extension messages must stay under 1 MB. stdout carries only protocol frames; logs go to stderr.
- Host exits when stdin closes. It reconnects to the server with backoff (1 s up to 30 s).

Host config: JSON file `airis-browser-host.json` next to the executable, path overridable with env `AIRIS_BROWSER_HOST_CONFIG`:
`{"server":"ws://<server-tailscale-ip>:8790/host"}`. Older configs that still have `extension_dir` load fine; the field is ignored.
Chrome passes the caller origin as argv[1]; the host ignores extra arguments.

## Tools (stage 1)
`tab_id` is optional everywhere: default is the active tab of the last focused window. Any tool may use any tab.
- `status` `{}` -> `{connected, protocol, host_version, extension_version}` (answered by the server, works without a host)
- `tabs` `{action:"list"|"open"|"close"|"activate", tab_id?, url?}` -> list: `{tabs:[{id,window_id,active,title,url}]}`; open: `{tab_id}`; others: `{}`
- `navigate` `{tab_id?, url?, action?:"back"|"forward"|"reload"}` (exactly one of url/action) -> `{tab_id,url,title}` after load
- `read` `{tab_id?}` -> `{tab_id,url,title,text,elements:[{ref,role,name,value?}],truncated}`; `ref` is the backendDOMNodeId as string; cap text+elements around 200k characters
- `screenshot` `{tab_id?}` -> extension returns `{data:"<base64 png>",mime:"image/png"}`; server turns it into MCP image content
- `darkmode` `{tab_id?, action:"on"|"off"|"status", scope?:"site"|"all"}` (default scope "all") -> `{enabled, site, site_excluded}`. `all` is the global switch; `site` adds/removes the tab's hostname from the excluded list.
- `screenshot` also takes `light?: boolean`: turn dark mode off in that tab only, wait for repaint, capture, turn it back on.
- `update` `{}` -> `{version}` (handled by the host, never forwarded to the extension). The host writes no files: the extension loads from its shared folder, so the host only sends `reload` and answers with the package's version.

For `update` the server puts the package into params: `{"package":{"version":"<manifest version>","files":[...]}}`.
Host: if `package.version` is a non-empty string, reply `{"version":<package.version>}` and then send `{"type":"reload"}` to the extension. Otherwise reply `UPDATE_FAILED`. The files in the package are not written anywhere.

## Error codes
`NOT_CONNECTED`, `TIMEOUT`, `PROTOCOL_MISMATCH`, `NO_TAB`, `BLOCKED_PAGE` (chrome://, web store: Chrome refuses the debugger), `DIALOG_OPEN`, `TAB_TAKEN`, `STALE_REF`, `STOPPED`, `UPDATE_FAILED`, `BAD_REQUEST`, `INTERNAL`.
Tool failures are MCP results with `isError: true` and text `CODE: message`.

## Tools (stage 2)
Input goes through `chrome.debugger` `Input.*` so events are trusted. Works on background tabs too. `ref` comes from the last `read` of that tab; a ref that no longer resolves (or belongs to a previous document) is `STALE_REF`. The element is scrolled into view before use.
- `click` `{tab_id?, ref? | x?, y?, button?:"left"|"right"|"middle", count?:1|2}` (exactly one of ref or x+y; x,y are CSS pixels of the viewport) -> `{tab_id,url,title,dialog_open?:true}`
- `type` `{tab_id?, ref?, text, clear?:boolean, submit?:boolean}`: focuses `ref` if given, `clear` replaces the current value, `submit` presses Enter afterwards. Any Unicode, Korean included. Newlines in text are inserted as newlines. -> `{tab_id,url,title}`
- `key` `{tab_id?, key}`: one key or chord such as "Enter", "Tab", "Escape", "Backspace", "ArrowDown", "PageDown", "Control+a", "Shift+Tab" -> `{tab_id,url,title}`
- `scroll` `{tab_id?, ref? , direction?:"up"|"down"|"left"|"right", amount?}`: with only `ref`, scroll it into view; with direction, scroll by `amount` CSS pixels (default 600) at `ref` or the viewport centre -> `{tab_id,scroll_x,scroll_y}`
- `select` `{tab_id?, ref, value}`: native `<select>`, value matches option value or visible label; fires input and change -> `{value,label}`; no match is `BAD_REQUEST`
- `wait` `{tab_id?, text? , gone?, ms?, timeout_ms?}` (exactly one of text, gone, ms): wait until visible page text contains `text`, no longer contains `gone`, or `ms` passed. timeout default 10000, max 30000 -> `TIMEOUT` -> `{tab_id}`
A click or key that opens a JavaScript dialog must still return (with `dialog_open:true`), never hang. Handling dialogs is stage 3; until then the agent can only close the tab.
A click that opens a new tab does not change which tab the caller is using; `tabs list` shows it.

## Stop button
The popup has a "중지" (Stop) button: abort every running command (they fail with `STOPPED`), detach the debugger from all tabs. The next command works normally.

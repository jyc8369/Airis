# Airis Relay

A relay that keeps AI CLIs (Claude, Codex) running so you can talk to them. It has a core library and an HTTP server. The core (adapters, conversation manager) does not handle screens, networking, or notifications. Notifications connect only through a hook that the conversation manager calls at the end of a turn.

## Modules

| File | What it does |
|---|---|
| `src/adapter.rs` | Common contract for adapters. `start(Config) -> Handle`, commands (`Send`, `Interrupt`, `Close`), and events |
| `src/claude.rs` | Claude Code CLI adapter |
| `src/codex.rs` | Codex CLI adapter |
| `src/usage.rs` | Usage lookup (`GET /v1/usage`). Asks the two CLIs only for limits and remembers them for 60 seconds |
| `src/attachments.rs` | Attachment storage (`POST`/`GET /v1/attachments`). One file per numbered folder; paths are built from the number only |
| `src/proc.rs` | Environment setup for CLI processes, and cleanup down to their child processes |
| `src/sessions.rs` | Conversation manager |
| `src/push.rs` | Push notifications: device list (`push.devices`), FCM and APNs sending, reading the config files. When a turn ends, the hook in `sessions` calls it |
| `src/access.rs` | Access rules: checks on the bind address and the peer address (loopback, Tailscale), rejection of browser requests |
| `src/api.rs` | HTTP API (the contract is in `API.md`; every route passes `access` first) |
| `src/bin/airis-relay.rs` | Server |
| `src/board.rs` | Whiteboards (`/v1/boards`): one JSON file per board under `boards/` in the state folder, validation and limits, atomic writes, trash, board events |
| `src/bin/airis-board.rs` | `airis-board` CLI for agents: list, get, new, add and remove elements over HTTP (`--help` explains the format) |

## Conversation manager

Open it with `Manager::open(Options::new(dir, cwd), adapters())`. It provides create, list, send, stop, delete, change engine, subscribe, and past history. For tests, put a fake starter in place of `adapters()`.

- Up to 3 adapters. A fourth closes and starts the one that has been idle the longest; if all are working, it waits. An adapter idle for 15 minutes is closed.
- An adapter that was closed or died is restarted on the next send, using the saved CLI conversation number. The number is kept separately for each engine.
- If an adapter dies before a turn has started, the message is sent again once. A turn that has already started is not sent again.
- For each conversation, the messages sent and the final answers are saved in `<dir>/<id>.json` (0600) (up to 200 entries, 1MB). An answer still being written exists only in memory.
- A conversation that was working when the server stopped becomes `Interrupted` when reopened. Queued messages are not sent again.
- Grok was removed as an engine. A conversation saved with engine `grok` is not loaded, and its file (`<dir>/<id>.json`, with any leftover `<id>.tmp`) is left untouched, so it can be moved out by hand. Its number is still never reused. A conversation on another engine that still holds grok data loads as usual; its grok session is dropped and its old grok messages are shown with the conversation's engine.
- A reconnecting client calls `history` after `subscribe`, and discards notifications where `n <= cursor`. On `Lagged`, it reads `history` again.

## Server

```
cargo build --release
install -m 755 target/release/airis-relay target/release/airis-send target/release/airis-schedule /usr/local/bin/
cp units/airis-relay.service /etc/systemd/system/
systemctl edit airis-relay   # settings specific to this computer
systemctl daemon-reload && systemctl enable --now airis-relay
```

Do not edit the unit file. Put settings that differ per computer in a systemd drop-in (the `/etc/systemd/system/airis-relay.service.d/override.conf` file that `systemctl edit` creates). The default address `127.0.0.1` can be reached only from this computer, so to connect from the app, set `AIRIS_RELAY_BIND` to this computer's Tailscale IP (`tailscale ip -4`). `100.64.0.1` below is an example. The same port must also appear in the app's address (Host check).

```ini
[Service]
Environment=AIRIS_RELAY_BIND=100.64.0.1:8788
Environment=AIRIS_RELAY_CWD=/srv/project
Environment=AIRIS_RELAY_PROMPT_FILE=/etc/airis-relay/prompt.txt
```

The unit assumes the root user. To run as a different user, also change `User=`, `WorkingDirectory=`, `HOME`, and `PATH` in the drop-in. CLI settings and login information are looked up under `$HOME` (if `$HOME` is not set, `/root`).

**Warning: there is no token. Any device on the Tailscale network can fully control this server.** Anyone using this server can run an agent with full server permissions. If you need to share access, restrict devices with Tailscale ACLs.

Access is limited by address.

- `AIRIS_RELAY_BIND` accepts only loopback (`127.0.0.1`, `::1`), Tailscale IPv4 (`100.64.0.0/10`), and Tailscale IPv6 (`fd7a:115c:a1e0::/48`). For `0.0.0.0`, `::`, LAN, or public addresses, the server does not start and states the reason.
- Every route (including `/apk` and `/v1/health`) requires the connecting peer to be a loopback or Tailscale address.
- Every route rejects browser requests. A request with an `Origin` header, or with `Sec-Fetch-Site` other than `none`, gets 403; a `Host` different from the bound address gets 403 (DNS rebinding defense); a body that is not `application/json` gets 415. Typing the `/apk` address directly into a phone browser works.
- The `Authorization` header sent by old clients is ignored.

| Environment variable | Default |
|---|---|
| `AIRIS_RELAY_BIND` | `127.0.0.1:8788` (loopback or Tailscale address only; anything else refuses to start) |
| `AIRIS_RELAY_STATE` | `/var/lib/airis-relay` (conversation history) |
| `AIRIS_RELAY_CWD` | The server's current folder (the CLI's working folder) |
| `AIRIS_VAULT` | `/root/Airis/Airis-Vault` (`GET /v1/docs`, read-only) |
| `AIRIS_DELEGATE_SOCKET` | `.airis/delegate/delegate.sock` (the delegate daemon's socket, read by `GET /v1/agents` and the `delegate` status source; read-only) |
| `AIRIS_RELAY_APK` | `/var/lib/airis-relay/airis.apk` (`GET /apk`, address check only) |
| `AIRIS_UPDATES_DIR` | `/root/Airis/Relay/dist/updates` (`GET /v1/updates`, app update files. Publishing uses `tools/publish_update.py`) |
| `AIRIS_RELAY_PROMPT_FILE` | None (see "Extra instructions" below) |
| `AIRIS_RELAY_FCM_FILE` | `/etc/airis-relay/push/fcm-service-account.json` (empty value disables it) |
| `AIRIS_RELAY_APNS_FILE` | `/etc/airis-relay/push/apns.json` (empty value disables it) |

### Extra instructions

If you set `AIRIS_RELAY_PROMPT_FILE` to a text file, its contents are passed to the AI as instructions. For Codex, they go inside the default instruction text that is prepended to the first message of a new conversation; for Claude, they are passed with `--append-system-prompt`. If nothing is set, Codex gets only the default instruction text, and nothing is added for Claude. The file is read once when the server starts; if the file you set cannot be read, the server does not start.

### Push notifications

When a conversation's turn ends (on success or failure), a notification is sent to the devices registered in the app. A turn that the owner stopped does not send one. Creating the two config files turns notifications on; if a file is missing, that side stays off and the server runs normally. If a file exists but is invalid, the server logs a warning at startup and turns off only that side. To check whether it is on, use `GET /v1/push`.

The config files go in `/etc/airis-relay/push/`. Create the directory with `mkdir -p`, and set every file to `chmod 600`. Never post secret key values in chat or in the repository.

**Android (FCM)**: In the Firebase console, open the project the app uses. Go to Project settings → Service accounts → Generate new private key, and save the JSON file you receive as `/etc/airis-relay/push/fcm-service-account.json`. The server uses `project_id`, `client_email`, and `private_key` from that file. Other values are not needed.

**iOS (APNs)**: In Apple Developer, under Certificates, Identifiers & Profiles → Keys, create a key and enable "Apple Push Notifications service (APNs)". The `.p8` file can be downloaded only once, so save it as `/etc/airis-relay/push/apns.p8`. Enter the Key ID from the key page, the Team ID from the membership page, and the app's bundle ID in `/etc/airis-relay/push/apns.json` as shown below.

```json
{
  "key_file": "/etc/airis-relay/push/apns.p8",
  "key_id": "<Key ID, 10 characters>",
  "team_id": "<Team ID, 10 characters>",
  "topic": "<app bundle ID>"
}
```

- `topic` is required. It must match the app's bundle ID.
- Device tokens from a development build (installed directly from Xcode) come from the sandbox server, so when registering them, send `"sandbox": true`.
- The sending addresses can be changed only in tests; on the real server, the actual Google and Apple addresses are used.
- The app sends device tokens with `POST /v1/push/devices`. Up to 20 devices are allowed.

After changing the settings, restart the server (settings are read once at startup).

## Notes for embedding in an app

- On SIGTERM, call `Manager::shutdown()` and wait for it to finish before exiting. If you do not call it, the CLI and its commands may be left running.
- Closing an adapter also stops every process the agent started (found via the `AIRIS_RUN_ID` marker in the environment, including daemons; this is intended behavior). A service that must keep running long should be started with systemd, not directly by the agent.

## Tests

```
cargo test
```

Each time it runs, `tests/push.rs` uses `openssl` to create one-off RSA and P-256 keys, and starts fake FCM, APNs, and token servers on loopback. It does not communicate with the real Google or Apple.

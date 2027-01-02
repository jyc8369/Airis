#!/usr/bin/env python3
"""Fake relay for testing. It only imitates the shape of Relay/API.md.

If the message contains the trigger word (the Korean word for "slow"), it keeps writing the reply until stopped (up to 60 seconds).
"""
import argparse, copy, hashlib, json, os, pathlib, queue, secrets, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import unquote

lock = threading.RLock()
convs, streams = {}, []
files = {}  # attachment number -> {"name", "data"}
counter = {"n": 0, "id": 100, "events": 0}

REPLY = """## Answer

**Bold** and `code` <img src=x onerror=alert(1)>

```sh
echo "<hi>"
```

| Item | Value |
|---|--:|
| One | 1 |

### Details

| Alpha | Bravo | Charlie | Delta | Echo | Foxtrot | Golf |
|---|---|---|---|---|---|---|
| abcdefghijklmnopqrstuvwxyzabcdefghijklmnop | abcdefghijklmnopqrstuvwxyzabcdefghijklmnop | abcdefghijklmnopqrstuvwxyzabcdefghijklmnop | abcdefghijklmnopqrstuvwxyzabcdefghijklmnop | abcdefghijklmnopqrstuvwxyzabcdefghijklmnop | abcdefghijklmnopqrstuvwxyzabcdefghijklmnop | abcdefghijklmnopqrstuvwxyzabcdefghijklmnop |

[Link](https://example.com)
"""

# Fake GitHub releases for the desktop update test. The app reads them from AIRIS_RELEASES_API (debug builds only).
# The draft and the prerelease have higher versions, so a client that ignores them would pick them wrongly.
SUMS_NAME = "SHA256SUMS.txt"
RELEASE_TAGS = [("windows-v9.9.9", False, False), ("macos-v9.9.9", False, False),
                ("v99.0.0", True, False), ("windows-v9.9.10", False, True)]
RELEASE_FILES = {}  # tag -> {file name: bytes}, SHA256SUMS included
for tag, _, _ in RELEASE_TAGS:
    files = {f"airis-{tag}-windows-x64.exe": b"AIRIS-FAKE-EXE\n" * 64,
             f"airis-{tag}-macos-universal.dmg": b"AIRIS-FAKE-DMG\n" * 64}
    files[SUMS_NAME] = "".join(f"{hashlib.sha256(d).hexdigest()}  {n}\n" for n, d in files.items()).encode()
    RELEASE_FILES[tag] = files


def releases_body(host):
    """Same shape as GET /repos/{owner}/{repo}/releases. Download addresses point back at this server."""
    out = []
    for tag, draft, prerelease in RELEASE_TAGS:
        assets = [{"name": n, "size": len(d), "browser_download_url": f"http://{host}/downloads/{tag}/{n}"}
                  for n, d in RELEASE_FILES[tag].items()]
        out.append({"tag_name": tag, "draft": draft, "prerelease": prerelease, "assets": assets})
    return out


def usage_body(refresh):
    now = now_ms()
    return {"time": now, "providers": [
        {"engine": "claude", "ok": True, "error": None, "plan": None, "fetched": now,
         "limits": [{"name": "5-hour", "used_percent": 96.0 if refresh else 94.0, "resets_at": now + 12120000},
                    {"name": "Weekly", "used_percent": 23.0, "resets_at": now + 5 * 86400000}]},
        {"engine": "codex", "ok": False, "error": "Login required.", "plan": None, "fetched": now, "limits": []},
    ]}


def now_ms():
    return int(time.time() * 1000)


# GET /v1/agents (Relay/API.md, Delegate jobs). Times are relative to now. "tabs-board" finishes six seconds after the app
# activates jobs, so the 3-second refresh can be seen. AGENT_HITS counts the asks (the e2e test reads them).
AGENT_HITS = {"n": 0, "first": None, "active": False, "delay": 0.0}


def agents_body():
    t = now_ms()
    if AGENT_HITS["first"] is None:
        AGENT_HITS["first"] = t
    started = AGENT_HITS["first"]
    done_at = started + 6000
    finished = t > done_at

    def job(jid, task, agent, model, state, workdir, deps, depth, created_ago, updated_ago=None, updated=None):
        return {"id": jid, "task_id": task, "agent": agent, "model": model, "state": state, "workdir": workdir,
                "depends_on": deps, "depth": depth, "created": started - created_ago,
                "updated": updated if updated is not None else started - updated_ago}

    jobs = [
        job("3f1c9a0e", "api-contract", "claude", "opus", "running", "work/Relay", [], 0, 150000, 90000),
        job("9b2d4e71", "parse-tests", "codex", None, "queued", "work/Relay", ["3f1c9a0e"], 1, 60000, 60000),
        job("5a7c0d3f", "review-docs", "claude", "haiku", "held", "work/Relay", [], 1, 40000, 40000),
        job("c41e8b20", "lint", "claude", None, "succeeded", "work/Relay", [], 0, 600000, 300000),
        job("d07f3a95", "flaky-sync", "codex", "gpt", "failed", "work/Relay", [], 0, 900000, 700000),
        job("e8a2c619", "tabs-board", "claude", "opus", "succeeded" if finished else "running", "work/Airis", [], 0,
            30000, updated=done_at if finished else started - 20000),
        job("f3b9d047", "release-notes", "claude", None, "blocked", "work/Airis", ["e8a2c619"], 2, 20000, 20000),
        job("a6c1e5d8", "old-cancel", "claude", None, "cancelled", "work/Airis", [], 0, 1000000, 990000),
        job("b2f4a7e0", "misc-check", "codex", None, "dropped", None, [], 0, 500000, 480000),
    ]
    if not AGENT_HITS["active"]:
        for item in jobs:
            if item["state"] in ("running", "queued"):
                item["state"] = "succeeded"
    return {"available": True, "jobs": jobs}


MODELS = {
    "claude": [{"id": "opus", "label": "Opus", "description": "The strongest model", "efforts": ["low", "high", "max"]},
               {"id": "haiku", "label": "Haiku", "efforts": []}],
    "codex": [{"id": "gpt", "label": "GPT", "efforts": ["medium"]}],
}


def now():
    return int(time.time() * 1000)


btw_active = {"n": 0}  # number of side questions running. Over 2 returns 429 full


def branch(cid, action, body):
    """POST /v1/conversations/{id}/fork and /btw. Returns (status, answer)."""
    with lock:
        c = convs.get(cid)
        if not c:
            return 404, {"error": "not_found", "message": "No such conversation."}
        if action == "fork":
            entries = list(c["entries"])
            if c["info"]["state"] == "running":
                # Splits off the replies that have finished, leaving out the one still running.
                last = max((i for i, e in enumerate(entries) if e["role"] == "assistant"), default=None)
                if last is None:
                    return 409, {"error": "busy", "message": "Nothing to fork until an answer has finished."}
                entries = entries[: last + 1]
            counter["id"] += 1
            nid = counter["id"]
            title = str(body.get("title") or "").strip() or ((c["info"]["title"] + " (fork)") if c["info"]["title"] else "")
            info = copy.deepcopy(c["info"])
            info.update(id=nid, title=title, state="idle", updated=now(), archived=False, agents=[])
            info.pop("queued", None)
            info.pop("queue_paused", None)
            convs[nid] = {"info": info, "entries": copy.deepcopy(entries), "partial": "", "status": None,
                          "stop": threading.Event(), "compactions": c.get("compactions", 0), "held": [], "paused": False}
            notify(nid, "changed", info=dict(info))
            return 201, info
        text = str(body.get("text") or "").strip()
        if not text:
            return 400, {"error": "invalid", "message": "The question is empty."}
        history = body.get("history", [])
        if not isinstance(history, list) or not all(
                isinstance(h, dict) and isinstance(h.get("question"), str) and isinstance(h.get("answer"), str) for h in history):
            return 400, {"error": "invalid", "message": "The earlier Q&A has the wrong shape."}
        if btw_active["n"] >= 2:
            return 429, {"error": "full", "message": "Too many side questions. Try again in a moment."}
        btw_active["n"] += 1
        seen = len(c["entries"])
    try:
        time.sleep(0.5)  # a short pause so the screen can be seen while waiting for the reply
        answer = (f"**Side answer**: about `{text[:30]}`. Answered using {len(history)} earlier Q&A.\n\n"
                  f"- Answered after seeing {seen} messages so far.\n- This answer is not saved to the conversation.")
        return 200, {"answer": answer}
    finally:
        with lock:
            btw_active["n"] -= 1


def notify(cid, kind, **extra):
    with lock:
        counter["n"] += 1
        event = {"n": counter["n"], "id": cid, "type": kind, **extra}
        for q in streams:
            q.put(event)


def add(c, role, text, stopped=False, attachments=None, work=None):
    entry = {"seq": len(c["entries"]) + 1, "role": role, "engine": c["info"]["engine"], "text": text,
             "ok": True, "stopped": stopped, "error": None, "time": now(), "attachments": attachments or []}
    if work:
        entry["work"] = work
    c["entries"].append(entry)
    c["info"]["updated"] = entry["time"]
    notify(c["info"]["id"], "message", entry=entry)


def queue_info(c):
    """Sets queued and queue_paused on the info the way the server does: absent when nothing is held, and queue_paused only
    while paused. Nothing held means not paused. The caller sends the change event."""
    info = c["info"]
    info.pop("queued", None)
    info.pop("queue_paused", None)
    if not c["held"]:
        c["paused"] = False
        return
    info["queued"] = copy.deepcopy(c["held"])
    if c["paused"]:
        info["queue_paused"] = True


def notify_changed(cid):
    notify(cid, "changed", info=copy.deepcopy(convs[cid]["info"]))


def begin(cid, text, infos):
    """Adds a user message and starts its turn. The caller holds the lock."""
    c = convs[cid]
    add(c, "user", text, attachments=infos)
    c["info"]["state"] = "running"
    c["stop"] = threading.Event()
    notify_changed(cid)
    threading.Thread(target=turn, args=(cid,), daemon=True).start()


def deliver_next(cid):
    """Starts the first held message when the queue is not paused and no turn runs. The caller holds the lock."""
    c = convs[cid]
    if c["held"] and not c["paused"] and c["info"]["state"] != "running":
        held = c["held"].pop(0)
        queue_info(c)
        begin(cid, held["text"], held["attachments"])


def queue_route(cid, path, method):
    """DELETE /v1/conversations/{id}/queue/{qid} and POST .../queue/{qid}/send. Returns (status, value). The caller holds the lock."""
    c = convs[cid]
    held = next((h for h in c["held"] if h["id"] == path[4]), None)
    if held is None:
        return 404, {"error": "not_found", "message": "No such queued message."}
    if method == "DELETE" and len(path) == 5:
        c["held"].remove(held)
        queue_info(c)
        notify_changed(cid)
        return 200, {"ok": True}
    if method == "POST" and len(path) == 6 and path[5] == "send":
        c["held"].remove(held)
        c["paused"] = False
        queue_info(c)
        if c["info"]["state"] == "running":
            add(c, "user", held["text"], attachments=held["attachments"])
            notify_changed(cid)
        else:
            begin(cid, held["text"], held["attachments"])
        return 200, {"ok": True}
    return 404, {"error": "not_found", "message": "No such route."}


def work_turn(cid, slow):
    """The trigger "work log": text with work items between it (Relay/API.md, Work log), and their detail."""
    c = convs[cid]
    c["details"] = c.get("details", {})
    items = []

    def say(piece):
        with lock:
            c["partial"] += piece
            notify(cid, "text", text=piece)

    def work(kind, title, ok=True, detail=None, **extra):
        item = {"id": secrets.token_hex(16), "kind": kind, "title": title, "at": now(), "text_offset": len(c["partial"]),
                "hidden": False, **extra}
        with lock:
            notify(cid, "work", index=len(items), item=dict(item))
            item["ok"] = ok
            if not item["hidden"]:
                c["details"][item["id"]] = {"id": item["id"], "kind": kind, "title": title, "path": item.get("path"),
                                            "hidden": False, "command": None, "output": None, "diff": None,
                                            "report": None, **(detail or {})}
            notify(cid, "work", index=len(items), item=dict(item))
            items.append(item)

    def clip(text, truncated=False):
        return {"text": text, "truncated": truncated}

    say("I will look at the code first 🙂.")
    work("command", "List the sources", detail={"command": clip("ls src"), "output": clip("main.rs\n<img src=x onerror=alert(1)>\n")})
    work("command", "Run the tests", ok=False, detail={"command": clip("cargo test"), "output": clip("error: 1 test failed\n", True)})
    work("command", "git status", detail={"command": clip("git status"), "output": clip("clean\n")})
    if slow:
        c["stop"].wait(6)
    say("\n\nNow the **edit**.")
    lines = [{"op": " ", "old": 1, "new": 1, "text": "fn main() {"}, {"op": "-", "old": 2, "new": None, "text": "    old();"},
             {"op": "+", "old": None, "new": 2, "text": "    new(\"<b>\");"}]
    work("edit", "src/main.rs", path="src/main.rs", added=70, removed=2, detail={"diff": {"lines": lines, "truncated": False}})
    work("edit", "/work/.env", path="/work/.env", hidden=True)
    work("agent", "Review the change", detail={"report": clip("## Findings\n\nAll **good**. <script>alert(1)</script>")})
    work("read", "Read", path="src/lib.rs", detail={"output": clip("pub fn new() {}\n")})
    work("read", "Read", path="src/api.rs", detail={"output": clip("pub struct Api;\n")})
    say("\n\nDone with the work.")
    with lock:
        text = c["partial"]
        c["partial"], c["status"] = "", None
        add(c, "assistant", text, work=items)
        notify(cid, "done", done={"ok": True, "text": text, "stopped": False, "error": None,
                                  "model": "fake-model", "effort": "high", "thinking": None, "context": 12345})
        c["info"]["state"] = "idle"
        notify(cid, "changed", info=dict(c["info"]))


def turn(cid):
    c = convs[cid]
    info = c["info"]
    notify(cid, "turn_started")
    info["state"] = "running"
    notify(cid, "changed", info=dict(info))
    c["status"] = "Thinking"
    notify(cid, "status", text="Thinking")
    last = c["entries"][-1]["text"] if c["entries"] else ""
    if last.startswith("work log"):
        return work_turn(cid, last.endswith("slow"))
    agents = "에이전트" in last and info["engine"] == "claude"
    if agents:
        # A tree: a1 -> a3 -> a4 (three levels), a2 at the top, and a5 whose parent is unknown (it goes under the conversation)
        info["agents"] = [
            {"id": "a1", "title": "Research", "state": "running", "started": now(), "ended": None, "status": "Reading 3 docs", "parent": None, "model": None},
            {"id": "a2", "title": "Write tests", "state": "running", "started": now(), "ended": None, "status": "Finding related docs", "parent": None, "model": None},
            {"id": "a3", "title": "Read docs", "state": "running", "started": now(), "ended": None, "status": None, "parent": "a1", "model": "haiku"},
            {"id": "a4", "title": "Summarise the docs", "state": "running", "started": now(), "ended": None, "status": "Writing notes", "parent": "a3", "model": None},
            {"id": "a5", "title": "Lint", "state": "running", "started": now(), "ended": None, "status": None, "parent": "gone", "model": None},
        ]
        notify(cid, "changed", info=dict(info))
        c["stop"].wait(3)  # so the subagent keeps working for 3 seconds
    slow = any("느리게" in e["text"] for e in c["entries"][-1:])
    if slow:
        c["stop"].wait(1.5)  # so the e2e test can look at the list while the reply runs, before any work event
    # A work item that starts and then finishes before the text. The apps ignore work events for now.
    item = {"id": secrets.token_hex(16), "kind": "command", "title": "Say hi", "at": now(), "text_offset": 0, "hidden": False}
    notify(cid, "work", index=0, item=dict(item))
    notify(cid, "work", index=0, item={**item, "ok": True})
    pieces = ["more "] * 600 if slow else [REPLY[i:i + 7] for i in range(0, len(REPLY), 7)]
    if last == "reply with files only":
        pieces = []
    for piece in pieces:
        if c["stop"].wait(0.1 if slow else 0.01):
            break
        with lock:
            c["partial"] += piece
            notify(cid, "text", text=piece)
    with lock:
        stopped = c["stop"].is_set()
        text = c["partial"]
        c["partial"], c["status"] = "", None
        attachments = []
        if last in ("reply with files", "reply with files only"):
            # An 8x8 PNG and a text file, stored at the normal download route.
            png = bytes.fromhex("89504e470d0a1a0a0000000d49484452000000080000000808020000004b6d29dc"
                                "0000001149444154789c63f8efe28215310c2d090060c261c1faab96c90000000049454e44ae426082")
            for name, data in [("reply.png", png), ("reply.txt", b"Assistant attachment")]:
                fid = secrets.token_hex(16)
                files[fid] = {"name": name, "data": data}
                attachments.append({"id": fid, "name": name, "size": len(data)})
        add(c, "assistant", text, stopped, attachments)
        notify(cid, "done", done={"ok": True, "text": text, "stopped": stopped, "error": None,
                                  "model": "fake-model", "effort": "high", "thinking": None, "context": 12345})
        if info["engine"] == "claude":
            info["context"] = {"used": 84000, "window": 200000, "model": "fake-model", "compactions": c.get("compactions", 0), "updated": now()}
        else:
            info["context"] = {"used": 5000, "window": None, "model": None, "compactions": 0, "updated": now()}
        for agent in info.get("agents", []):
            # The last step stays on a finished agent (the real server does the same): the app must show "Done", not the step.
            agent.update(state="done", ended=now())
        info["state"] = "idle"
        notify(cid, "changed", info=dict(info))
        deliver_next(cid)


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, status, value):
        data = json.dumps(value, ensure_ascii=False).encode()
        self.send_response(status)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def body(self):
        length = int(self.headers.get("Content-Length") or 0)
        return json.loads(self.rfile.read(length) or b"{}")

    def handle_any(self):
        path = self.path.split("?")[0].strip("/").split("/")
        length = int(self.headers.get("Content-Length") or 0)
        raw = self.rfile.read(length) if length else b""
        is_json = self.headers.get("Content-Type", "").startswith("application/json")
        body = json.loads(raw or b"{}") if is_json else {}
        if path == ["v1", "attachments"] and self.command == "POST":
            if self.headers.get("Content-Type") != "application/octet-stream":
                return self.reply(415, {"error": "unsupported_media", "message": "Unsupported file type."})
            if len(raw) > 20 * 1024 * 1024:
                return self.reply(413, {"error": "too_large", "message": "The file is larger than 20 MB."})
            name = unquote(self.path.split("name=", 1)[1]) if "name=" in self.path else "data"
            fid = secrets.token_hex(16)
            with lock:
                files[fid] = {"name": name, "data": raw}
            return self.reply(200, {"id": fid, "name": name, "size": len(raw)})
        if len(path) == 3 and path[:2] == ["v1", "attachments"] and self.command == "GET":
            with lock:
                f = files.get(path[2])
            if not f:
                return self.reply(404, {"error": "not_found", "message": "File not found."})
            from urllib.parse import quote
            self.send_response(200)
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Length", str(len(f["data"])))
            self.send_header("Content-Disposition", "attachment; filename*=UTF-8''" + quote(f["name"]))
            self.end_headers()
            self.wfile.write(f["data"])
            return
        if args.refuse:
            return self.reply(401, {"error": "unauthorized", "message": "Refused"})
        if path == ["v1", "health"]:
            body = {"ok": True, "version": "0.1.0"}
            if not args.no_api:
                body["api"] = args.api
            return self.reply(200, body)
        if path == ["v1", "events"]:
            return self.events()
        if path == ["repos", "jyc8369", "Airis", "releases"] and self.command == "GET":
            # --no-updates imitates a repository with no releases yet.
            return self.reply(200, [] if args.no_updates else releases_body(self.headers.get("Host", "")))
        if len(path) == 3 and path[0] == "downloads" and self.command == "GET":
            data = RELEASE_FILES.get(path[1], {}).get(path[2])
            if data is None:
                return self.reply(404, {"error": "not_found", "message": "Not found."})
            self.send_response(200)
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            return
        if path == ["v1", "docs"] and self.command == "GET":
            entries, _ = vault_index()
            revision = hashlib.sha256("".join(f"{e['path']}\n{e['hash']}\n" for e in entries).encode()).hexdigest()
            return self.reply(200, {"revision": revision, "files": entries})
        if path == ["v1", "docs", "file"] and self.command == "GET":
            rel = unquote(self.path.split("path=", 1)[1]) if "path=" in self.path else ""
            target = vault_index()[1].get(rel)
            if target is None:
                return self.reply(404, {"error": "not_found", "message": "Not found."})
            data = target.read_bytes()
            self.send_response(200)
            self.send_header("Content-Type", DOC_TYPES.get(target.suffix.lower(), "application/octet-stream"))
            self.send_header("Content-Length", str(len(data)))
            self.send_header("Cache-Control", "no-store")
            self.end_headers()
            self.wfile.write(data)
            return
        if path == ["v1", "usage"]:
            if args.no_usage:
                return self.reply(404, {"error": "not_found", "message": "Not found."})
            return self.reply(200, usage_body("refresh=1" in self.path))
        if path == ["__fake", "agents-active"] and self.command == "POST":
            AGENT_HITS["active"] = "off" not in self.path
            AGENT_HITS["first"] = now_ms()
            return self.reply(200, {"active": AGENT_HITS["active"]})
        if path == ["__fake", "agents-delay"] and self.command == "POST":
            AGENT_HITS["delay"] = float(self.path.split("s=", 1)[1]) if "s=" in self.path else 0.0
            return self.reply(200, {})
        if path == ["__fake", "agents-hits"] and self.command == "GET":
            return self.reply(200, {"count": AGENT_HITS["n"]})
        if path == ["v1", "agents"] and self.command == "GET":
            if args.no_agents:
                return self.reply(404, {"error": "not_found", "message": "Not found."})
            with lock:
                AGENT_HITS["n"] += 1
            answer = agents_body()
            time.sleep(AGENT_HITS["delay"])
            if args.agents_down:
                return self.reply(200, {"available": False, "jobs": []})
            return self.reply(200, answer)
        if path == ["v1", "models"]:
            if args.no_models:
                return self.reply(404, {"error": "not_found", "message": "Not found."})
            return self.reply(200, MODELS)
        if path == ["v1", "conversations"]:
            with lock:
                if self.command == "GET":
                    infos = [c["info"] for c in convs.values()]
                    return self.reply(200, sorted(infos, key=lambda i: -i["updated"]))
                counter["id"] += 1
                cid = counter["id"]
                info = {"id": cid, "title": body.get("title") or "", "engine": body["engine"],
                        "model": body.get("model"), "effort": body.get("effort"), "state": "idle", "updated": now(),
                        "archived": False, "context": None, "agents": []}
                convs[cid] = {"info": info, "entries": [], "partial": "", "status": None, "stop": threading.Event(),
                              "held": [], "paused": False}
                notify(cid, "changed", info=dict(info))
                return self.reply(200, info)
        if len(path) == 4 and path[:2] == ["v1", "conversations"] and path[3] in ("fork", "btw") and self.command == "POST":
            if args.no_branch:
                return self.reply(404, {"error": "not_found", "message": "Not found."})
            status, value = branch(int(path[2]), path[3], body)
            return self.reply(status, value)
        cid = int(path[2])
        if len(path) == 5 and path[3] == "work" and self.command == "GET":
            with lock:
                detail = convs.get(cid, {}).get("details", {}).get(path[4])
            if detail is None:
                return self.reply(404, {"error": "not_found", "message": "Not found."})
            return self.reply(200, detail)
        with lock:
            c = convs.get(cid)
            if not c:
                return self.reply(404, {"error": "not_found", "message": "No such conversation."})
            action = path[3] if len(path) > 3 else None
            if action == "queue":
                if args.no_queue:
                    return self.reply(404, {"error": "not_found", "message": "Not found."})
                status, value = queue_route(cid, path, self.command)
                return self.reply(status, value)
            if self.command == "DELETE":
                c["stop"].set()
                del convs[cid]
                notify(cid, "deleted")
            elif self.command == "GET":
                return self.reply(200, {"info": c["info"], "entries": c["entries"], "partial": c["partial"],
                                        "status": c["status"], "cursor": counter["n"]})
            elif self.command == "PATCH":
                if "title" in body:
                    if not str(body["title"]).strip():
                        return self.reply(400, {"error": "invalid", "message": "The name is empty."})
                    c["info"]["title"] = str(body["title"]).strip()
                if "archived" in body:
                    c["info"]["archived"] = bool(body["archived"])
                notify(cid, "changed", info=dict(c["info"]))
                return self.reply(200, c["info"])
            elif action == "compact":
                if c["info"]["state"] in ("running", "queued"):
                    return self.reply(409, {"error": "busy", "message": "Can't compact while a task is running."})
                if c["info"]["engine"] != "claude":
                    return self.reply(400, {"error": "unsupported", "message": "This engine does not support compacting."})
                c["compactions"] = c.get("compactions", 0) + 1
                add(c, "assistant", "Conversation compacted.")
                ctx = c["info"].get("context") or {"used": 0, "window": 200000, "model": None, "updated": now()}
                c["info"]["context"] = {**ctx, "compactions": c["compactions"], "used": 20000, "updated": now()}
                notify(cid, "changed", info=dict(c["info"]))
                return self.reply(200, {"ok": True})
            elif action == "messages":
                running = c["info"]["state"] == "running"
                attached = body.get("attachments") or []
                if len(attached) > 10:
                    return self.reply(400, {"error": "invalid", "message": "Up to 10 attachments."})
                if not body.get("text") and not attached:
                    return self.reply(400, {"error": "invalid", "message": "Text or an attachment is required."})
                infos = []
                for fid in attached:
                    f = files.get(fid)
                    if not f:
                        return self.reply(400, {"error": "invalid", "message": "No such attachment number."})
                    infos.append({"id": fid, "name": f["name"], "size": len(f["data"])})
                text = body.get("text") or ""
                if not c["info"]["title"]:
                    c["info"]["title"] = (text.strip().splitlines() or [infos[0]["name"]])[0][:40]
                if not args.no_queue:
                    if c["paused"]:
                        c["paused"] = False  # any new message resumes a paused queue (the held ones go first)
                    if c["held"] or (running and body.get("queue")):
                        if len(c["held"]) >= 20:
                            return self.reply(429, {"error": "full", "message": "Too many messages are waiting."})
                        held = {"id": secrets.token_hex(16), "text": text, "attachments": infos, "created": now()}
                        c["held"].append(held)
                        queue_info(c)
                        notify_changed(cid)
                        deliver_next(cid)
                        return self.reply(200, {"ok": True, "queued": held["id"]})
                if running:
                    add(c, "user", text, attachments=infos)
                else:
                    begin(cid, text, infos)
            elif action == "interrupt":
                c["stop"].set()
                if c["held"] and not args.no_queue:
                    c["paused"] = True
                    queue_info(c)
                    notify_changed(cid)
            elif action == "engine":
                c["info"].update(engine=body["engine"], model=body.get("model"), effort=body.get("effort"))
                notify(cid, "changed", info=dict(c["info"]))
                return self.reply(200, c["info"])
        return self.reply(200, {"ok": True})

    def events(self):
        with lock:
            counter["events"] += 1
            nth = counter["events"]
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        if args.flaky and nth == 1:
            self.wfile.write(b'data: {"n":0,"id":0,"type":"reset"}\n\n')
            return
        if args.flaky and nth == 2:
            time.sleep(5)
            return
        q = queue.Queue()
        with lock:
            streams.append(q)
        try:
            while True:
                try:
                    line = "data: " + json.dumps(q.get(timeout=1), ensure_ascii=False) + "\n\n"
                except queue.Empty:
                    line = ": ping\n\n"
                self.wfile.write(line.encode())
                self.wfile.flush()
        except OSError:
            pass
        finally:
            with lock:
                streams.remove(q)

    do_GET = do_POST = do_DELETE = do_PATCH = handle_any


# Docs: the vault list is read on every request (same rule as the "Documents" section of Relay/API.md).
VAULT = os.environ.get("AIRIS_FAKE_VAULT") or str(pathlib.Path(__file__).resolve().parent / "docs_fixture")
DOC_TYPES = {".md": "text/markdown; charset=utf-8", ".json": "application/json", ".png": "image/png",
             ".jpg": "image/jpeg", ".jpeg": "image/jpeg", ".gif": "image/gif", ".webp": "image/webp"}


def vault_index():
    root = pathlib.Path(VAULT)
    files = {}
    if root.is_dir():
        for p in root.rglob("*"):
            parts = p.relative_to(root).parts
            if any(part.startswith(".") for part in parts) or p.is_symlink() or not p.is_file():
                continue
            rel = "/".join(parts)
            if rel == "airis-graph.json" or p.suffix.lower() in DOC_TYPES and p.suffix.lower() != ".json":
                files[rel] = p
    entries = [
        {"path": rel, "hash": hashlib.sha256(files[rel].read_bytes()).hexdigest(),
         "size": files[rel].stat().st_size, "modified": int(files[rel].stat().st_mtime)}
        for rel in sorted(files)
    ]
    return entries, files


parser = argparse.ArgumentParser()
parser.add_argument("--port", type=int, default=8788)
parser.add_argument("--flaky", action="store_true")
parser.add_argument("--refuse", action="store_true")
parser.add_argument("--no-models", action="store_true")
parser.add_argument("--no-usage", action="store_true")
# Answers the release list with no releases. By default, releases 9.9.9 for windows and macos are served.
parser.add_argument("--no-updates", action="store_true")
# API contract version. `--api 0.2` imitates a mismatch; `--no-api` imitates an old server (no field).
parser.add_argument("--api", default="0.1")
parser.add_argument("--no-api", action="store_true")
# Answers the fork and side-question paths with 404 (imitates an old server).
parser.add_argument("--no-branch", action="store_true")
# Ignores the message queue: no queue flag, no queued or queue_paused, and the queue routes answer 404 (imitates an older server).
parser.add_argument("--no-queue", action="store_true")
# /v1/agents answers 404 (an older server), or says the delegate daemon is not answering (available false).
parser.add_argument("--no-agents", action="store_true")
parser.add_argument("--agents-down", action="store_true")
args = parser.parse_args()
server = ThreadingHTTPServer(("127.0.0.1", args.port), Handler)
server.daemon_threads = True
print(f"http://127.0.0.1:{server.server_address[1]}", flush=True)
server.serve_forever()

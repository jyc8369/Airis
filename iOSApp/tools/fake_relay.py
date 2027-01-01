#!/usr/bin/env python3
"""Fake relay for testing. It imitates only the shape of Relay/API.md.

Copy of DesktopApp/tools/fake_relay.py with --host, /v1/health, and engine error replies added. For iOS UI tests.
If a message contains "느리게" (slow), the reply keeps streaming until stopped (up to 60 seconds). If it contains "한도" (limit), a usage-limit error is returned.
--seed adds three conversations for screenshots (context 42%, an archived conversation, etc.).
"""
import argparse, base64, json, queue, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import unquote, urlsplit, parse_qs

lock = threading.RLock()
convs, streams = {}, []
files = {}
counter = {"n": 0, "id": 100, "events": 0, "file": 0}
WINDOW = 200000
# Real files for the screenshots: a 160x100 PNG and a one-page PDF.
SAMPLE_PNG = base64.b64decode("iVBORw0KGgoAAAANSUhEUgAAAKAAAABkCAIAAACO1KzYAAABD0lEQVR42u3cMQ0AIAxFwQpDCZpQgjBEMNVDhw7NJew/ebc2xD6v/P5d5We3ZzeEBiw0YKEBAwZsF7BdwHYBAxYasNCAhQZsF7BdwHYBAxYasNCAhQYMuBVYrNm7gAELDVhowIAB2wVsF7BdwICFBiw0YKEB2wVsF7BdwICFBiw0YKEBA+4FFstVpdCAhQYMGLBdwHYB2wUMWGjAQgMWGrBdwHYB2wUMWGjAQgMWGjBgwHb9k2XXVaVdwICFBiw0YKEB2wVsF7BdwICFBiw0YKEB2wVsF7BdwICFBiw0YKH9kwXJVaVdwHYB2wUMWGjAQgMWGrBdwHYB2wUMWGjAQgMWGjBgwHYB2wUMWOjRuwmEycWvAKQhbgAAAABJRU5ErkJggg==")
SAMPLE_PDF = base64.b64decode("JVBERi0xLjQKMSAwIG9iago8PCAvVHlwZSAvQ2F0YWxvZyAvUGFnZXMgMiAwIFIgPj4KZW5kb2JqCjIgMCBvYmoKPDwgL1R5cGUgL1BhZ2VzIC9LaWRzIFszIDAgUl0gL0NvdW50IDEgPj4KZW5kb2JqCjMgMCBvYmoKPDwgL1R5cGUgL1BhZ2UgL1BhcmVudCAyIDAgUiAvTWVkaWFCb3ggWzAgMCAzMDAgMTYwXSAvQ29udGVudHMgNCAwIFIgL1Jlc291cmNlcyA8PCAvRm9udCA8PCAvRjEgNSAwIFIgPj4gPj4gPj4KZW5kb2JqCjQgMCBvYmoKPDwgL0xlbmd0aCA0MyA+PgpzdHJlYW0KQlQgL0YxIDI0IFRmIDQwIDkwIFRkIChBaXJpcyBtaW51dGVzKSBUaiBFVAplbmRzdHJlYW0KZW5kb2JqCjUgMCBvYmoKPDwgL1R5cGUgL0ZvbnQgL1N1YnR5cGUgL1R5cGUxIC9CYXNlRm9udCAvSGVsdmV0aWNhID4+CmVuZG9iagp4cmVmCjAgNgowMDAwMDAwMDAwIDY1NTM1IGYgCjAwMDAwMDAwMDkgMDAwMDAgbiAKMDAwMDAwMDA1OCAwMDAwMCBuIAowMDAwMDAwMTE1IDAwMDAwIG4gCjAwMDAwMDAyNDEgMDAwMDAgbiAKMDAwMDAwMDMzNCAwMDAwMCBuIAp0cmFpbGVyCjw8IC9TaXplIDYgL1Jvb3QgMSAwIFIgPj4Kc3RhcnR4cmVmCjQwNAolJUVPRgo=")

REPLY = """## 답

**굵게** 와 `code` <img src=x onerror=alert(1)>

```sh
echo "<hi>"
```

| 항목 | 값 |
|---|--:|
| 하나 | 1 |

[링크](https://example.com)
"""

MODELS = {
    "claude": [{"id": "opus", "label": "Opus", "efforts": ["low", "high", "max"]},
               {"id": "haiku", "label": "Haiku", "efforts": []}],
    "codex": [{"id": "gpt", "label": "GPT", "efforts": ["medium"]}],
    "grok": [{"id": "grok-x", "label": "Grok X", "efforts": ["low", "high"]}],
}


def usage_body(refresh):
    t = int(time.time() * 1000)
    return {"time": t, "providers": [
        {"engine": "claude", "ok": True, "error": None, "plan": None, "fetched": t,
         "limits": [{"name": "5-hour", "used_percent": 96.0 if refresh else 94.0, "resets_at": t + 12120000},
                    {"name": "Weekly", "used_percent": 23.0, "resets_at": t + 5 * 86400000}]},
        {"engine": "codex", "ok": False, "error": "Sign-in required.", "plan": None, "fetched": t, "limits": []},
        {"engine": "grok", "ok": True, "error": None, "plan": "Premium", "fetched": t,
         "limits": [{"name": "Weekly", "used_percent": 61.3, "resets_at": t + 2 * 86400000}]},
    ]}


def now():
    return int(time.time() * 1000)


def notify(cid, kind, **extra):
    with lock:
        counter["n"] += 1
        event = {"n": counter["n"], "id": cid, "type": kind, **extra}
        for q in streams:
            q.put(event)


def add(c, role, text, stopped=False, attachments=None):
    entry = {"seq": len(c["entries"]) + 1, "role": role, "engine": c["info"]["engine"], "text": text,
             "ok": True, "stopped": stopped, "error": None, "time": now(), "attachments": attachments or []}
    c["entries"].append(entry)
    c["info"]["updated"] = entry["time"]
    notify(c["info"]["id"], "message", entry=entry)


def context_of(c):
    ctx = c["info"].get("context") or {}
    return ctx


def set_context(c, used, parts=None):
    old = context_of(c)
    c["info"]["context"] = {
        "used": used, "window": WINDOW, "model": c["info"].get("model"),
        "compactions": old.get("compactions", 0), "updated": now(),
        "parts": parts or [{"name": "대화", "tokens": used * 6 // 10},
                           {"name": "파일", "tokens": used * 3 // 10},
                           {"name": "시스템", "tokens": used - used * 9 // 10}],
    }


def turn(cid):
    c = convs[cid]
    info = c["info"]
    notify(cid, "turn_started")
    info["state"] = "running"
    notify(cid, "changed", info=dict(info))
    c["status"] = "Thinking"
    notify(cid, "status", text="Thinking")
    if "한도" in c["entries"][-1]["text"]:
        with lock:
            add(c, "assistant", "")
            c["entries"][-1].update(ok=False, error="Usage limit reached.")
            notify(cid, "message", entry=c["entries"][-1])
            notify(cid, "done", done={"ok": False, "text": "", "stopped": False, "error": "Usage limit reached.",
                                      "model": None, "effort": None, "thinking": None, "context": None})
            info["state"] = "idle"
            c["status"] = None
            notify(cid, "changed", info=dict(info))
        return
    slow = any("느리게" in e["text"] for e in c["entries"][-1:])
    pieces = ["계속 "] * 600 if slow else [REPLY[i:i + 7] for i in range(0, len(REPLY), 7)]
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
        add(c, "assistant", text, stopped)
        set_context(c, 12345 + 1000 * len(c["entries"]))
        notify(cid, "done", done={"ok": True, "text": text, "stopped": stopped, "error": None,
                                  "model": "fake-model", "effort": "high", "thinking": None, "context": 12345})
        info["state"] = "idle"
        notify(cid, "changed", info=dict(info))


def compact(cid):
    c = convs[cid]
    info = c["info"]
    notify(cid, "turn_started")
    info["state"] = "running"
    notify(cid, "changed", info=dict(info))
    c["status"] = "Compacting context"
    notify(cid, "status", text="Compacting context")
    time.sleep(1.5)
    with lock:
        ctx = context_of(c)
        used = max((ctx.get("used") or 0) // 3, 1000)
        set_context(c, used)
        info["context"]["compactions"] = ctx.get("compactions", 0) + 1
        c["status"] = None
        add(c, "assistant", "Compacted the conversation to shorten the context.")
        notify(cid, "done", done={"ok": True, "text": "", "stopped": False, "error": None,
                                  "model": None, "effort": None, "thinking": None, "context": used})
        info["state"] = "idle"
        notify(cid, "changed", info=dict(info))


def seed_file(name, data):
    """Stores a sample file and returns the attachment as a message names it."""
    with lock:
        counter["file"] += 1
        fid = "f%d" % counter["file"]
        files[fid] = {"name": name, "size": len(data), "data": data}
    return {"id": fid, "name": name, "size": len(data)}


AGENT_STATUSES = ["Reading 3 docs", "Finding related docs", "Summarizing"]


def tick_agents(cid):
    """Changes the status text of running agents now and then, announcing each change."""
    n = 0
    while True:
        time.sleep(4)
        with lock:
            c = convs.get(cid)
            if not c:
                return
            n += 1
            for i, agent in enumerate(c["info"].get("agents", [])):
                if agent["state"] == "running":
                    agent["status"] = AGENT_STATUSES[(n + i) % len(AGENT_STATUSES)]
            notify(cid, "changed", info=dict(c["info"]))


def seed_agents(cid):
    """A nested tree: "자료 조사" (fixture title) has two children, one of them has a failed child and a grandchild.
    One agent names a parent that is not in the list and one has no model, like an older server."""
    t = now()
    convs[cid]["info"]["agents"] = [
        {"id": "a1", "title": "자료 조사", "state": "running", "started": t - 95000, "ended": None,
         "status": AGENT_STATUSES[0], "parent": None, "model": "haiku"},
        {"id": "a2", "title": "서버 기능 만들기", "state": "running", "started": t - 160000, "ended": None,
         "status": "Fixing files", "parent": "a1", "model": "sonnet"},
        {"id": "a3", "title": "용어 정리", "state": "done", "started": t - 300000, "ended": t - 200000,
         "status": None, "parent": None, "model": "haiku"},
        {"id": "a4", "title": "빌드 확인", "state": "failed", "started": t - 260000, "ended": t - 230000,
         "status": "2 compile errors", "parent": "a2", "model": None},
        {"id": "a5", "title": "시험 실행", "state": "running", "started": t - 40000, "ended": None,
         "status": "Running cargo test", "parent": "a4", "model": "haiku"},
        {"id": "a6", "title": "고아 작업", "state": "done", "started": t - 120000, "ended": t - 100000,
         "status": None, "parent": "없는 에이전트", "model": None},
    ]
    threading.Thread(target=tick_agents, args=(cid,), daemon=True).start()


def seed():
    """Conversations for the screenshots: a 42% context, a 75% one, an archived one at 95%."""
    specs = [
        ("디자인 리뷰", "claude", "opus", 84000, 1, 0, False, [
            ("user", "README 정리해 줘", []),
            ("assistant", "## 정리\n\n- 화면 구성은 **그대로** 둡니다.\n- 색은 `Style.swift`를 따릅니다.", []),
            ("user", "이 캡처와 회의록도 같이 봐 줘", [seed_file("캡처 2026-12-27.png", SAMPLE_PNG),
                                              seed_file("회의록.pdf", SAMPLE_PDF)]),
        ]),
        ("버그 조사", "codex", "gpt", 150000, 0, 0, False, [
            ("user", "목록이 가끔 비는 이유를 찾아 줘", []),
        ]),
        ("지난 주 정리", "grok", "grok-x", 190000, 2, 0, True, [
            ("user", "지난 주 메모를 정리해 줘", []),
        ]),
    ]
    for title, engine, model, used, compactions, _, archived, messages in specs:
        counter["id"] += 1
        cid = counter["id"]
        info = {"id": cid, "title": title, "engine": engine, "model": model, "effort": None,
                "state": "idle", "updated": now() - cid * 60000, "archived": archived}
        convs[cid] = {"info": info, "entries": [], "partial": "", "status": None, "stop": threading.Event()}
        for role, text, atts in messages:
            add(convs[cid], role, text, attachments=atts)
        set_context(convs[cid], used)
        info["context"]["compactions"] = compactions
        info["context"]["model"] = model
    seed_agents(101)


# APNs devices the app registered: (token, sandbox) pairs.
pushed_devices = set()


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

    def raw(self):
        length = int(self.headers.get("Content-Length") or 0)
        return self.rfile.read(length)

    def body(self):
        return json.loads(self.raw() or b"{}")

    def handle_any(self):
        parts = urlsplit(self.path)
        path = parts.path.strip("/").split("/")
        query = parse_qs(parts.query)
        if path == ["v1", "attachments"] and self.command == "POST":
            # Binary body: must not be parsed as JSON.
            data = self.raw()
            name = query.get("name", ["file"])[0]
            with lock:
                counter["file"] += 1
                fid = "f%d" % counter["file"]
                files[fid] = {"name": name, "size": len(data), "data": data}
            return self.reply(200, {"id": fid, "name": name, "size": len(data)})
        if path[:2] == ["v1", "attachments"] and len(path) == 3 and self.command == "GET":
            with lock:
                f = files.get(path[2])
            if not f:
                return self.reply(404, {"error": "not_found", "message": "No such file."})
            self.send_response(200)
            self.send_header("Content-Type", "application/octet-stream")
            self.send_header("Content-Length", str(len(f["data"])))
            self.end_headers()
            self.wfile.write(f["data"])
            return
        body = self.body()
        if path == ["v1", "health"]:
            health = {"ok": True, "version": "fake"}
            if not args.no_api:
                health["api"] = args.api
            return self.reply(200, health)
        if path == ["v1", "events"]:
            return self.events()
        if path == ["v1", "push"] and self.command == "GET":
            if args.no_push:
                return self.reply(404, {"error": "not_found", "message": "Not found."})
            return self.reply(200, {"fcm": False, "apns": True})
        if path == ["v1", "push", "devices"] and self.command in ("POST", "DELETE"):
            if args.no_push:
                return self.reply(404, {"error": "not_found", "message": "Not found."})
            # Same body for both: platform, token, sandbox. Kept so a test can see what the app registered.
            if body.get("platform") != "apns" or not body.get("token") or not isinstance(body.get("sandbox"), bool):
                return self.reply(400, {"error": "bad_request", "message": "Invalid device info."})
            with lock:
                key = (body["token"], body["sandbox"])
                if self.command == "POST":
                    pushed_devices.add(key)
                else:
                    pushed_devices.discard(key)
            return self.reply(200, {"ok": True})
        if path == ["v1", "usage"]:
            if args.no_usage:
                return self.reply(404, {"error": "not_found", "message": "Not found."})
            return self.reply(200, usage_body("refresh=1" in self.path))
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
                        "model": body.get("model"), "effort": body.get("effort"), "state": "idle",
                        "updated": now(), "archived": False}
                convs[cid] = {"info": info, "entries": [], "partial": "", "status": None, "stop": threading.Event()}
                notify(cid, "changed", info=dict(info))
                return self.reply(200, info)
        cid = int(path[2])
        with lock:
            c = convs.get(cid)
            if not c:
                return self.reply(404, {"error": "not_found", "message": "No such conversation."})
            action = path[3] if len(path) > 3 else None
            if self.command == "DELETE":
                c["stop"].set()
                del convs[cid]
                notify(cid, "deleted")
            elif self.command == "PATCH" and action is None:
                if "title" in body and body["title"] is not None:
                    c["info"]["title"] = body["title"]
                if "archived" in body and body["archived"] is not None:
                    c["info"]["archived"] = bool(body["archived"])
                notify(cid, "changed", info=dict(c["info"]))
                return self.reply(200, c["info"])
            elif self.command == "GET":
                return self.reply(200, {"info": c["info"], "entries": c["entries"], "partial": c["partial"],
                                        "status": c["status"], "cursor": counter["n"]})
            elif action == "messages":
                running = c["info"]["state"] == "running"
                text = body.get("text", "")
                atts = [{"id": f, "name": files[f]["name"], "size": files[f]["size"]}
                        for f in body.get("attachments", []) if f in files]
                if not c["info"]["title"]:
                    first = (text or (atts[0]["name"] if atts else "New chat")).strip().splitlines()
                    c["info"]["title"] = (first[0] if first else "New chat")[:40]
                add(c, "user", text, attachments=atts)
                if not running:
                    c["info"]["state"] = "running"
                    c["stop"] = threading.Event()
                    notify(cid, "changed", info=dict(c["info"]))
                    threading.Thread(target=turn, args=(cid,), daemon=True).start()
            elif action == "compact":
                if c["info"]["state"] == "running":
                    return self.reply(409, {"error": "busy", "message": "Cannot compact while a task is running."})
                threading.Thread(target=compact, args=(cid,), daemon=True).start()
            elif action == "interrupt":
                c["stop"].set()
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


parser = argparse.ArgumentParser()
parser.add_argument("--host", default="127.0.0.1")
parser.add_argument("--port", type=int, default=8788)
parser.add_argument("--flaky", action="store_true")
parser.add_argument("--no-models", action="store_true")
parser.add_argument("--no-usage", action="store_true")
# --no-push: a server without /v1/push, like an old one.
parser.add_argument("--no-push", action="store_true")
# API contract version. --api 0.2 simulates a mismatch; --no-api simulates an old server (no fields).
parser.add_argument("--api", default="0.1")
parser.add_argument("--no-api", action="store_true")
parser.add_argument("--seed", action="store_true", help="Seed conversations for screenshots")
args = parser.parse_args()
if args.seed:
    seed()
server = ThreadingHTTPServer((args.host, args.port), Handler)
server.daemon_threads = True
print(f"http://{args.host}:{server.server_address[1]}", flush=True)
server.serve_forever()

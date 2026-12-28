#!/usr/bin/env python3
"""시험용 가짜 릴레이. Relay/API.md의 모양만 흉내 낸다.

DesktopApp/tools/fake_relay.py에 --host, /v1/health, 엔진 오류 답을 더한 것. iOS UI 시험용이다.
메시지에 "느리게"가 있으면 멈출 때까지(최대 60초) 답을 이어 쓰고, "한도"가 있으면 한도 오류를 돌려준다.
"""
import argparse, json, queue, threading, time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

lock = threading.RLock()
convs, streams = {}, []
counter = {"n": 0, "id": 100, "events": 0}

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
         "limits": [{"name": "5시간", "used_percent": 96.0 if refresh else 94.0, "resets_at": t + 12120000},
                    {"name": "주간", "used_percent": 23.0, "resets_at": t + 5 * 86400000}]},
        {"engine": "codex", "ok": False, "error": "로그인이 필요합니다.", "plan": None, "fetched": t, "limits": []},
        {"engine": "grok", "ok": True, "error": None, "plan": "Premium", "fetched": t,
         "limits": [{"name": "주간", "used_percent": 61.3, "resets_at": t + 2 * 86400000}]},
    ]}


def now():
    return int(time.time() * 1000)


def notify(cid, kind, **extra):
    with lock:
        counter["n"] += 1
        event = {"n": counter["n"], "id": cid, "type": kind, **extra}
        for q in streams:
            q.put(event)


def add(c, role, text, stopped=False):
    entry = {"seq": len(c["entries"]) + 1, "role": role, "engine": c["info"]["engine"], "text": text,
             "ok": True, "stopped": stopped, "error": None, "time": now()}
    c["entries"].append(entry)
    c["info"]["updated"] = entry["time"]
    notify(c["info"]["id"], "message", entry=entry)


def turn(cid):
    c = convs[cid]
    info = c["info"]
    notify(cid, "turn_started")
    info["state"] = "running"
    notify(cid, "changed", info=dict(info))
    c["status"] = "생각 중"
    notify(cid, "status", text="생각 중")
    if "한도" in c["entries"][-1]["text"]:
        with lock:
            add(c, "assistant", "")
            c["entries"][-1].update(ok=False, error="사용 한도에 도달했습니다.")
            notify(cid, "message", entry=c["entries"][-1])
            notify(cid, "done", done={"ok": False, "text": "", "stopped": False, "error": "사용 한도에 도달했습니다.",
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
        notify(cid, "done", done={"ok": True, "text": text, "stopped": stopped, "error": None,
                                  "model": "fake-model", "effort": "high", "thinking": None, "context": 12345})
        info["state"] = "idle"
        notify(cid, "changed", info=dict(info))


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
        body = self.body()
        if path == ["v1", "health"]:
            return self.reply(200, {"ok": True, "version": "fake"})
        if path == ["v1", "events"]:
            return self.events()
        if path == ["v1", "usage"]:
            if args.no_usage:
                return self.reply(404, {"error": "not_found", "message": "없습니다."})
            return self.reply(200, usage_body("refresh=1" in self.path))
        if path == ["v1", "models"]:
            if args.no_models:
                return self.reply(404, {"error": "not_found", "message": "없습니다."})
            return self.reply(200, MODELS)
        if path == ["v1", "conversations"]:
            with lock:
                if self.command == "GET":
                    infos = [c["info"] for c in convs.values()]
                    return self.reply(200, sorted(infos, key=lambda i: -i["updated"]))
                counter["id"] += 1
                cid = counter["id"]
                info = {"id": cid, "title": body.get("title") or "", "engine": body["engine"],
                        "model": body.get("model"), "effort": body.get("effort"), "state": "idle", "updated": now()}
                convs[cid] = {"info": info, "entries": [], "partial": "", "status": None, "stop": threading.Event()}
                notify(cid, "changed", info=dict(info))
                return self.reply(200, info)
        cid = int(path[2])
        with lock:
            c = convs.get(cid)
            if not c:
                return self.reply(404, {"error": "not_found", "message": "대화가 없습니다."})
            action = path[3] if len(path) > 3 else None
            if self.command == "DELETE":
                c["stop"].set()
                del convs[cid]
                notify(cid, "deleted")
            elif self.command == "GET":
                return self.reply(200, {"info": c["info"], "entries": c["entries"], "partial": c["partial"],
                                        "status": c["status"], "cursor": counter["n"]})
            elif action == "messages":
                running = c["info"]["state"] == "running"
                if not c["info"]["title"]:
                    c["info"]["title"] = body["text"].strip().splitlines()[0][:40]
                add(c, "user", body["text"])
                if not running:
                    c["info"]["state"] = "running"
                    c["stop"] = threading.Event()
                    notify(cid, "changed", info=dict(c["info"]))
                    threading.Thread(target=turn, args=(cid,), daemon=True).start()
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

    do_GET = do_POST = do_DELETE = handle_any


parser = argparse.ArgumentParser()
parser.add_argument("--host", default="127.0.0.1")
parser.add_argument("--port", type=int, default=8788)
parser.add_argument("--flaky", action="store_true")
parser.add_argument("--no-models", action="store_true")
parser.add_argument("--no-usage", action="store_true")
args = parser.parse_args()
server = ThreadingHTTPServer((args.host, args.port), Handler)
server.daemon_threads = True
print(f"http://{args.host}:{server.server_address[1]}", flush=True)
server.serve_forever()

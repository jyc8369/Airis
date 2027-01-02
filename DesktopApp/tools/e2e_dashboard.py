#!/usr/bin/env python3
"""The Dashboard tab in the real app window, against the real relay on a throwaway port and folder (not a fake).

    (cd ../Relay && cargo build) && cargo build -p airis && xvfb-run -a python3 tools/e2e_dashboard.py [screenshot folder]
"""
import base64, json, os, pathlib, socket, subprocess, sys, tempfile, time, urllib.error, urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
APP = pathlib.Path(os.environ.get("AIRIS_APP") or ROOT / "target" / "debug" / "Airis")
RELAY = pathlib.Path(os.environ.get("AIRIS_RELAY_BIN") or ROOT.parent / "Relay" / "target" / "debug" / "airis-relay")
SHOTS = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else tempfile.mkdtemp())
SHOTS.mkdir(parents=True, exist_ok=True)
work = pathlib.Path(tempfile.mkdtemp())


def free_port():
    while True:
        with socket.socket() as s:
            s.bind(("127.0.0.1", 0))
            port = s.getsockname()[1]
        if port != 8788:  # the live relay's port is never used
            return port


def request(url, method="GET", body=None, timeout=60):
    req = urllib.request.Request(url, method=method, data=None if body is None else json.dumps(body).encode(),
                                 headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=timeout) as r:
        data = r.read()
        return json.loads(data) if data else None


port = free_port()
server = f"http://127.0.0.1:{port}"
# Nothing of this session's or the host's relay settings is inherited; push is off and every folder is temporary.
relay_env = {"PATH": "/usr/bin:/bin", "HOME": str(work), "AIRIS_RELAY_BIND": f"127.0.0.1:{port}",
             "AIRIS_RELAY_STATE": str(work / "state"), "AIRIS_RELAY_CWD": str(work), "AIRIS_VAULT": str(work / "vault"),
             "AIRIS_UPDATES_DIR": str(work / "updates"), "AIRIS_RELAY_APK": str(work / "none.apk"),
             "AIRIS_DELEGATE_SOCKET": str(work / "none.sock"), "AIRIS_RELAY_FCM_FILE": "", "AIRIS_RELAY_APNS_FILE": ""}


def start_relay():
    proc = subprocess.Popen([str(RELAY)], env=relay_env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    for _ in range(100):
        if proc.poll() is not None:
            raise SystemExit("FAIL the relay exited")
        try:
            request(server + "/v1/dashboards", timeout=2)
            return proc
        except urllib.error.URLError:
            time.sleep(.1)
    proc.kill()
    raise SystemExit("FAIL the relay did not start")


def api(method, path, body=None):
    return request(server + "/v1/dashboards" + path, method, body)


def block(board, ident, title, kind, x, y, w, h, stale=600000, value=None):
    api("PUT", f"/{board}/blocks/{ident}", {"title": title, "kind": kind, "x": x, "y": y, "w": w, "h": h, "stale_after_ms": stale})
    if value is not None:
        push(board, ident, value)


def push(board, ident, value):
    api("POST", f"/{board}/blocks/{ident}/value", {"value": value})


def stored(ident, board="a-build"):
    b = api("GET", "/" + board)["blocks"].get(ident)
    return b and (b["x"], b["y"], b["w"], b["h"])


app_home = work / "app"
(app_home / "config/dev.airis.desktop").mkdir(parents=True)
(app_home / "config/dev.airis.desktop/config.json").write_text(json.dumps({"server": server}))
env = {**{k: v for k, v in os.environ.items() if not k.startswith("AIRIS_")}, "HOME": str(app_home),
       "XDG_CONFIG_HOME": str(app_home / "config"), "XDG_DATA_HOME": str(app_home / "data"),
       "TAURI_WEBVIEW_AUTOMATION": "true", "TAURI_AUTOMATION": "true", "AIRIS_RELEASES_API": server}
driver_port = free_port()
DRIVER = f"http://127.0.0.1:{driver_port}"
sid = None


def wd(method, path, body=None):
    return request(DRIVER + path, method, body)["value"]


def js(script, *args):
    return wd("POST", f"/session/{sid}/execute/sync", {"script": script, "args": list(args)})


def check(ok, what):
    if not ok:
        shot("failed")
        raise SystemExit(f"FAIL {what}: {js('return document.body.innerText')!r}")
    print("ok  ", what)


def until(test, what, seconds=20):
    end = time.time() + seconds
    while time.time() < end and not test():
        time.sleep(.2)
    check(test(), what)


def wait(expression, what, seconds=20):
    until(lambda: js("try { return !!(" + expression + ") } catch (e) { return false }"), what, seconds)


def shot(name):
    time.sleep(.6)
    (SHOTS / f"{name}.png").write_bytes(base64.b64decode(wd("GET", f"/session/{sid}/screenshot")))


def of(ident, selector=None):
    base = f"document.querySelector('.dash-block[data-id=\"{ident}\"]')"
    return base if selector is None else f"{base}.querySelector('{selector}')"


def centre(ident, selector):
    return js(f"const r = {of(ident, selector)}.getBoundingClientRect(); return [Math.round(r.left + Math.min(r.width / 2, 30)), Math.round(r.top + r.height / 2)];")


def drag(start, dx, dy):
    """A real mouse drag (WebDriver actions), so pointer events and capture are exercised."""
    x, y = start
    move = lambda px, py: {"type": "pointerMove", "duration": 100, "x": round(px), "y": round(py), "origin": "viewport"}
    wd("POST", f"/session/{sid}/actions", {"actions": [{"type": "pointer", "id": "mouse", "parameters": {"pointerType": "mouse"}, "actions": [
        move(x, y), {"type": "pointerDown", "button": 0}, move(x + dx / 2, y + dy / 2), move(x + dx, y + dy), {"type": "pointerUp", "button": 0}]}]})


HOSTILE = "<img src=x onerror=window.__pwned=1><script>window.__pwned=2</script> **not bold**"
relay = start_relay()
driver = subprocess.Popen(["WebKitWebDriver", f"--port={driver_port}"], env=env, stdout=subprocess.DEVNULL)
try:
    time.sleep(1)
    sid = wd("POST", "/session", {"capabilities": {"alwaysMatch": {
        "webkitgtk:browserOptions": {"binary": str(APP), "args": ["--automation"]}}}})["sessionId"]
    wd("POST", f"/session/{sid}/window/rect", {"width": 1180, "height": 800})
    wait("document.getElementById('conn').textContent.includes('Connected')", "connected to the real relay")
    js("document.getElementById('tab-dashboard').click()")
    wait("document.documentElement.dataset.tab === 'dashboard' && !document.getElementById('dashboard-screen').hidden"
         " && document.getElementById('main').offsetParent === null", "the Dashboard tab replaces the chat")
    wait("document.getElementById('dash-empty').textContent.includes('No dashboards yet')", "empty state")

    api("PUT", "/a-build", {"title": "Download job"})
    api("PUT", "/b-other", {"title": "Server <b>health</b>"})
    block("a-build", "files", "Files done", "number", 0, 0, 3, 1, value=1284)
    block("a-build", "percent", "Downloaded", "progress", 3, 0, 5, 1, value=42.5)
    block("a-build", "old", "Heartbeat", "number", 8, 0, 4, 1, stale=1000, value=7)
    block("a-build", "speed", "Speed (MB/s)", "line", 0, 1, 7, 3)
    for v in [12, 18, 15, 22, 27, 21, 30, 26, 33, 31]:
        push("a-build", "speed", v)
        time.sleep(.03)
    block("a-build", "queue", "Queue", "table", 7, 1, 5, 3, value=[["channel-a", 12, True], ["channel-b", 3, False], ["<i>x</i>", None, 1.5]])
    block("a-build", "log", HOSTILE, "text", 0, 4, 7, 2, value=HOSTILE + "\nsecond line")
    block("a-build", "errors", "Errors", "number", 7, 4, 3, 2, value=2)
    api("POST", "/a-build/blocks/errors/value", {"error": "Connection lost <b>now</b>"})
    block("a-build", "never", "Not started", "progress", 10, 4, 2, 2)
    block("b-other", "cpu", "CPU", "progress", 0, 0, 6, 1, value=12)

    wait("document.querySelectorAll('#dash-list .dash-chip').length === 2 && document.querySelectorAll('.dash-block').length === 8",
         "two dashboards listed, eight blocks of the first drawn")
    wait(f"{of('files', '.dash-number')}.textContent === '1,284' && {of('percent', '.dash-percent')}.textContent === '42.5%'"
         f" && {of('percent', '[role=progressbar]')}.getAttribute('aria-valuenow') === '42.5'", "number and progress values")
    wait(f"{of('speed', 'svg path')}.getAttribute('d').split('L').length === 10 && {of('speed', '.dash-latest b')}.textContent === '31'", "line chart with ten samples")
    wait(f"{of('queue', 'table')}.rows.length === 3 && {of('queue', 'table')}.rows[2].cells[0].textContent === '<i>x</i>'", "table rows, markup shown as text")
    wait(f"{of('log', '.dash-text')}.textContent.startsWith('<img src=x') && window.__pwned === undefined"
         " && !document.querySelector('#dashboard-screen img, #dashboard-screen script, #dashboard-screen b:not(.dash-latest b), #dashboard-screen i')",
         "hostile text is shown as text and nothing runs")
    wait(f"{of('old')}.dataset.state === 'stale' && {of('old', '.dash-badge')}.textContent.includes('Stale')", "stale block marked")
    wait(f"{of('errors')}.dataset.state === 'failed' && {of('errors', '.dash-foot')}.textContent.includes('Connection lost <b>now</b>')"
         f" && {of('errors', '.dash-number')}.textContent === '2'", "failed block shows the error and keeps the last value")
    wait(f"{of('never', '.dash-badge')}.textContent.includes('No data')", "a block with no data says so")
    wait(f"{of('files')}.dataset.state === 'ok' && {of('files', '.dash-foot')}.hidden", "a fresh block carries no warning")
    push("a-build", "files", 1300)
    wait(f"{of('files', '.dash-number')}.textContent === '1,300'", "a pushed value appears by itself", 8)
    check(js("return document.documentElement.scrollWidth <= innerWidth"), "the page does not scroll sideways")
    shot("dashboard")

    column = js("return (document.getElementById('dash-grid').getBoundingClientRect().width + 10) / 12")
    drag(centre("log", ".dash-title"), column * 2, 90)
    until(lambda: stored("log") == (2, 5, 7, 2), "dragging the header moves the block on the relay")
    check(api("GET", "/a-build")["blocks"]["log"]["value"].startswith("<img"), "moving keeps the value")
    wait(f"{of('log')}.style.gridColumn.replace(/ /g, '') === '3/span7'", "the screen shows the new place")
    drag(centre("log", ".dash-resize"), -column * 3, 90)
    until(lambda: stored("log") == (2, 5, 4, 3), "dragging the corner resizes the block")
    grab = centre("files", ".dash-title")
    drag(grab, 5 - grab[0], 5 - grab[1])  # to the window's corner, far outside the grid
    time.sleep(1)
    check(stored("files") == (0, 0, 3, 1), "a block cannot be dragged out of the grid")
    js(f"const n = {of('errors')}; n.focus();"
       "for (const [key, shiftKey] of [['ArrowDown', false], ['ArrowDown', false], ['ArrowRight', true]])"
       " n.dispatchEvent(new KeyboardEvent('keydown', { key, shiftKey, bubbles: true }))")
    until(lambda: stored("errors") == (7, 6, 4, 2), "arrow keys move and Shift+arrows resize")
    wait(f"document.activeElement === {of('errors')}", "the block keeps the focus")

    js(f"{of('never', '.dash-delete')}.click()")
    wait("document.getElementById('confirm-dialog').open && document.getElementById('confirm-text').textContent.includes('Not started')", "delete asks first")
    js("document.getElementById('confirm-cancel').click()")
    check(stored("never") is not None, "cancel keeps the block")
    js(f"{of('never', '.dash-delete')}.click(); document.getElementById('confirm-ok').click()")
    until(lambda: stored("never") is None, "the block is deleted on the relay")
    wait(f"!{of('never')}", "and leaves the screen")

    js("document.querySelectorAll('#dash-list .dash-chip')[1].click()")
    wait("document.querySelectorAll('.dash-block').length === 1 && document.querySelector('.dash-block').dataset.id === 'cpu'"
         " && document.querySelector('#dash-list [aria-pressed=true]').textContent === 'Server <b>health</b>'", "the second dashboard")
    api("DELETE", "/b-other")
    wait("document.querySelectorAll('#dash-list .dash-chip').length === 1 && document.querySelectorAll('.dash-block').length === 7",
         "a dashboard an agent deletes disappears", 10)

    wd("POST", f"/session/{sid}/window/rect", {"width": 640, "height": 520})
    wait("(s => s.scrollWidth > s.clientWidth && document.documentElement.scrollWidth <= innerWidth)(document.getElementById('dash-scroll'))",
         "narrow window: the grid scrolls inside its own area")
    shot("dashboard-narrow")
    wd("POST", f"/session/{sid}/window/rect", {"width": 1180, "height": 800})

    relay.kill()
    relay.wait()
    wait("document.getElementById('dash-note').textContent.includes('Offline') && document.getElementById('dash-grid').classList.contains('offline')"
         " && document.querySelectorAll('.dash-block').length === 7 && document.querySelector('.dash-delete').disabled", "offline: last data kept, editing off", 20)
    shot("dashboard-offline")
    relay = start_relay()
    wait("document.getElementById('dash-note').hidden && !document.getElementById('dash-grid').classList.contains('offline')", "back online", 30)
    js("document.getElementById('tab-chat').click()")
    wait("document.getElementById('dashboard-screen').hidden && document.getElementById('main').offsetParent !== null", "back to Chat")
    print("screenshots:", SHOTS)
finally:
    if sid:
        try:
            wd("DELETE", f"/session/{sid}")
        except Exception:
            pass
    driver.kill()
    relay.kill()

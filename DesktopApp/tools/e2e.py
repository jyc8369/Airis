#!/usr/bin/env python3
"""Runs the real app window on Linux and checks the whole flow against a fake relay (uses WebKitWebDriver).

    cargo build -p airis && xvfb-run -a python3 tools/e2e.py [screenshot folder]
"""
import base64, json, os, pathlib, shutil, socket, subprocess, sys, tempfile, time, urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
APP = pathlib.Path(os.environ.get("AIRIS_APP") or ROOT / "target" / "debug" / "Airis")  # AIRIS_APP: a binary built elsewhere
SHOTS = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else tempfile.mkdtemp())
DRIVER = None
home = tempfile.mkdtemp()
# AIRIS_UPDATE_PLATFORM: on the Linux test, imitates the desktop update path (download, banner) as windows.
env = {**os.environ, "HOME": home, "XDG_CONFIG_HOME": home + "/config", "XDG_DATA_HOME": home + "/data",
       "TAURI_WEBVIEW_AUTOMATION": "true", "TAURI_AUTOMATION": "true", "AIRIS_UPDATE_PLATFORM": "windows"}


def wd(method, path, body=None):
    req = urllib.request.Request(DRIVER + path, method=method,
                                 data=None if body is None else json.dumps(body).encode(),
                                 headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=60) as r:
        return json.load(r)["value"]


def start_driver(driver_env):
    global DRIVER
    with socket.socket() as sock:
        sock.bind(("127.0.0.1", 0))
        port = sock.getsockname()[1]
    DRIVER = f"http://127.0.0.1:{port}"
    proc = subprocess.Popen(["WebKitWebDriver", f"--port={port}"], env=driver_env,
                            stdout=subprocess.DEVNULL)
    try:
        for _ in range(100):
            if proc.poll() is not None:
                raise RuntimeError("WebKitWebDriver exited before listening")
            try:
                wd("GET", "/status")
                return proc
            except urllib.error.URLError:
                time.sleep(.1)
        raise RuntimeError("WebKitWebDriver did not start")
    except BaseException:
        proc.kill()
        proc.wait()
        raise


def js(script, *a):
    return wd("POST", f"/session/{sid}/execute/sync", {"script": script, "args": list(a)})


def wait(script, what, seconds=20):
    end = time.time() + seconds
    while time.time() < end:
        # A script that throws (an element not drawn yet) is "not yet", not a failure: it is tried again until the time is up.
        if js("try { return !!(" + script + ") } catch (e) { return false }"):
            print("ok  ", what)
            return
        time.sleep(.2)
    shot("failed")
    raise SystemExit(f"FAIL {what}: {js('return document.body.innerText')!r}")


def shot(name):
    time.sleep(.6)  # Shoots only after the whole screen is drawn (prevents the previous screen from remaining)
    (SHOTS / f"{name}.png").write_bytes(base64.b64decode(wd("GET", f"/session/{sid}/screenshot")))


def delegate_active(on):
    with urllib.request.urlopen(urllib.request.Request(server + "/__fake/agents-active" + ("" if on else "?off"), method="POST"), timeout=10):
        pass


def say(text):
    js("const i=document.getElementById('input'); i.value=arguments[0];"
       "i.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',keyCode:13,bubbles:true,cancelable:true}))", text)


def menu_click(text):
    js("[...document.querySelectorAll('#menu button')].find(b => b.textContent === arguments[0]).click()", text)


# Selects text in the last finished reply, from the first text to the end of the last one (the text may span several
# elements, as bold and code do), then sends the mouseup a mouse selection would send.
SELECT_REPLY = """
const body = [...document.querySelectorAll('#entries .md.assistant[data-seq]')].pop();
const nodes = [];
const walker = document.createTreeWalker(body, NodeFilter.SHOW_TEXT);
for (let n = walker.nextNode(); n; n = walker.nextNode()) nodes.push(n);
const a = nodes.findIndex(n => n.data.includes(arguments[0]));
const b = nodes.findIndex((n, i) => i >= a && n.data.includes(arguments[1]));
const startOff = nodes[a].data.indexOf(arguments[0]);
const endOff = (a === b && arguments[1] === arguments[0]) ? startOff + arguments[0].length
  : nodes[b].data.indexOf(arguments[1]) + arguments[1].length;
const range = document.createRange();
range.setStart(nodes[a], startOff);
range.setEnd(nodes[b], endOff);
const sel = window.getSelection();
sel.removeAllRanges();
sel.addRange(range);
document.dispatchEvent(new MouseEvent('mouseup', { bubbles: true }));
return sel.toString();
"""


def select_reply(first, last=None):
    return js(SELECT_REPLY, first, last or first)


# Right-click on the current selection (where a mouse right-click on selected text sends it). Returns the labels of the app's menu.
CONTEXT_AT_SELECTION = """
const sel = window.getSelection();
const node = sel.anchorNode.nodeType === 1 ? sel.anchorNode : sel.anchorNode.parentElement;
const e = new MouseEvent('contextmenu', { bubbles: true, cancelable: true, clientX: 120, clientY: 160 });
node.dispatchEvent(e);
return e.defaultPrevented;
"""
MENU_LABELS = "!document.getElementById('menu').hidden && [...document.querySelectorAll('#menu button')].map(b => b.textContent).join('|') === 'Copy|Add to chat'"


def png_bytes():
    import struct, zlib
    raw = b"".join(b"\x00" + b"\xff\x44\x44" * 8 for _ in range(8))

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 8, 8, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


UPLOAD = ("const dt = new DataTransfer();"
          "for (const [n, arr] of arguments[0]) dt.items.add(new File([new Uint8Array(arr)], n));"
          "const i = document.getElementById('file-input'); i.files = dt.files;"
          "i.dispatchEvent(new Event('change'))")


def key(code, **extra):
    js("document.dispatchEvent(new KeyboardEvent('keydown',{bubbles:true,cancelable:true,...arguments[0]}))",
       {"code": code, **extra})


def wait_app_exit(seconds=20):
    """After a session is deleted the app may still be closing. A new app started meanwhile hands over to the old
    one (single instance) and exits at once, so the new session never appears. Waits until the app process is gone."""
    end = time.time() + seconds
    while time.time() < end:
        if subprocess.run(["pgrep", "-f", str(APP)], capture_output=True).returncode != 0:
            return
        time.sleep(.2)
    raise SystemExit("FAIL: the app is still running after its session was deleted")


# Checks every elbow against its parent card (real layout): x at the parent's trunk (16px right of the parent's
# left edge, or 8px left when the parent sits at the capped indent), the first child starts at the parent's bottom edge,
# the horizontal runs into the child card, and the elbow ends at the child's vertical centre.
AGENT_ELBOWS = """(() => {
  const body = document.getElementById('agents-body');
  const rows = [...body.querySelectorAll('.agent-row[data-id]')];
  if (rows.length !== 5) return false;
  const firstOf = {};
  for (const r of rows) if (!(r.dataset.parent in firstOf)) firstOf[r.dataset.parent] = r;
  const near = (a, b) => Math.abs(a - b) < 1.5;
  return rows.every(row => {
    const parentRow = row.dataset.parent === '' ? null : body.querySelector('.agent-row[data-id="' + CSS.escape(row.dataset.parent) + '"]');
    const pc = (parentRow ? parentRow.querySelector('.agent-card') : body.querySelector('.agent-card[data-root]')).getBoundingClientRect();
    const card = row.querySelector('.agent-card').getBoundingClientRect();
    const elbow = row.querySelector('.elbow').getBoundingClientRect();
    const h = row.querySelector('.tl-h').getBoundingClientRect();
    const parentLevel = Number(row.dataset.level) - 1;
    const wantX = parentLevel >= 3 ? -8 : 16;
    const startOk = row === firstOf[row.dataset.parent] ? near(elbow.top, pc.bottom) : elbow.top >= pc.bottom - 1.5;
    return near(elbow.left - pc.left, wantX) && startOk && near(elbow.bottom, card.top + card.height / 2)
      && near(h.right, card.left);
  });
})()"""


def titlebar_check(kind, height):
    """Runs the app in its own WebDriver session with the title bar imitation AIRIS_TITLEBAR=kind, and checks the bar.
    Windows: the window buttons work (needs the openbox window manager, started by the caller). macOS: no buttons."""
    global DRIVER, sid
    home2 = tempfile.mkdtemp()
    os.makedirs(home2 + "/config/dev.airis.desktop")  # the app's settings folder on Linux
    with open(home2 + "/config/dev.airis.desktop/config.json", "w") as f:
        json.dump({"server": server}, f)
    env2 = {**env, "HOME": home2, "XDG_CONFIG_HOME": home2 + "/config", "XDG_DATA_HOME": home2 + "/data", "AIRIS_TITLEBAR": kind}
    drv = start_driver(env2)
    try:
        time.sleep(1)
        sid = wd("POST", "/session", {"capabilities": {"alwaysMatch": {
            "webkitgtk:browserOptions": {"binary": str(APP), "args": ["--automation"]}}}})["sessionId"]
        wait("document.getElementById('conn').textContent.includes('Connected')", f"{kind}: connected with the saved server")
        wait(f"document.documentElement.dataset.titlebar === '{kind}' && !document.getElementById('titlebar').hidden", f"{kind}: custom title bar shown")
        wait(f"Math.abs(document.getElementById('titlebar').getBoundingClientRect().height - {height}) < 0.5", f"{kind}: bar is {height}px tall")
        wait("document.querySelector('#titlebar .tb-title').textContent === 'Airis' && document.querySelector('#titlebar .tb-icon').naturalWidth === 32",
             f"{kind}: bar shows the icon and the name")
        wait("(app => Math.abs(app.getBoundingClientRect().top - document.getElementById('titlebar').getBoundingClientRect().bottom) < 0.5"
             " && Math.abs(app.getBoundingClientRect().bottom - innerHeight) < 0.5)(document.getElementById('app'))",
             f"{kind}: content fills the window below the bar")
        wait("document.documentElement.scrollHeight <= innerHeight && document.documentElement.scrollWidth <= innerWidth", f"{kind}: no overflow")
        wait("(t => parseFloat(getComputedStyle(t).paddingLeft) === (document.documentElement.dataset.titlebar === 'macos' ? 78 : 12))(document.querySelector('#titlebar .tb-title'))",
             f"{kind}: name starts after the traffic lights (macOS) or at 12px")
        if kind == "windows":
            wait("!document.getElementById('tb-controls').hidden && document.querySelectorAll('#tb-controls .tb-btn').length === 3"
                 " && [...document.querySelectorAll('#tb-controls .tb-btn')].every(b => Math.abs(b.getBoundingClientRect().width - 46) < 0.5)",
                 "windows: three buttons, 46px wide")
            wait("Math.abs(document.getElementById('tb-close').getBoundingClientRect().right - innerWidth) < 1", "windows: buttons at the right edge")
            shot("titlebar-windows")
            js("document.getElementById('tb-max').click()")
            wait("document.documentElement.classList.contains('maximized') && document.getElementById('tb-max').getAttribute('aria-label') === 'Restore'",
                 "windows: maximize button shows the restore icon", 20)
            wait("Math.abs(innerWidth - window.screen.availWidth) < 2", "windows: window covers the screen", 20)
            shot("titlebar-windows-maximized")
            js("document.getElementById('tb-max').click()")
            wait("!document.documentElement.classList.contains('maximized') && document.getElementById('tb-max').getAttribute('aria-label') === 'Maximize'",
                 "windows: restore brings the maximize icon back", 20)
        else:
            wait("document.getElementById('tb-controls').hidden", "macos: no window buttons (native traffic lights)")
            shot("titlebar-macos")
        # The conversation pane overlays on a narrow window and starts under the bar, not over it
        js("document.getElementById('docs-toggle').click()")
        wait("!document.getElementById('docs-pane').hidden", f"{kind}: docs pane opens")
        wd("POST", f"/session/{sid}/window/rect", {"width": 700, "height": 760})
        wait("getComputedStyle(document.getElementById('docs-pane')).position === 'fixed'"
             " && Math.abs(document.getElementById('docs-pane').getBoundingClientRect().top - document.getElementById('titlebar').getBoundingClientRect().bottom) < 0.5",
             f"{kind}: narrow overlay starts under the bar")
        shot(f"titlebar-{kind}-narrow")
        wd("POST", f"/session/{sid}/window/rect", {"width": 1100, "height": 760})
        wait("getComputedStyle(document.getElementById('docs-pane')).position === 'relative'", f"{kind}: wide window: side by side again")
        js("document.getElementById('docs-toggle').click()")
        # A dialog covers the bar; closing the dialog gives the bar back
        js("document.getElementById('open-settings').click()")
        wait("document.getElementById('settings').open", f"{kind}: settings open")
        js("document.getElementById('settings-cancel').click()")
        wait("!document.getElementById('settings').open", f"{kind}: dialog closed, bar usable again")
        if kind == "windows":
            try:
                js("document.getElementById('tb-close').click()")
            except urllib.error.HTTPError:
                pass  # the window can close before the script call is answered; the check below decides
            end = time.time() + 20
            while time.time() < end:
                try:
                    wd("GET", f"/session/{sid}/window/handles")
                except Exception:
                    break  # the session is gone with the window
                time.sleep(.3)
            else:
                raise SystemExit("FAIL windows: the close button did not close the window")
            print("ok   windows: close button closes the window")
            sid = None
            wait_app_exit()
    finally:
        if sid:
            try:
                wd("DELETE", f"/session/{sid}")
            except Exception:
                pass
            sid = None
            wait_app_exit()
        drv.kill()
        drv.wait()


# The fake relay serves a copy of the docs fixture, so a step can change a file in the vault (the live refresh check).
# Relays started later (after a kill) inherit this variable.
VAULT = tempfile.mkdtemp()
shutil.copytree(ROOT / "tools/docs_fixture", VAULT, dirs_exist_ok=True)
os.environ["AIRIS_FAKE_VAULT"] = VAULT
relay = subprocess.Popen([sys.executable, str(ROOT / "tools/fake_relay.py"), "--port", "0"],
                         stdout=subprocess.PIPE, text=True)
server = relay.stdout.readline().strip()
# Debug build: the update check reads releases from the fake relay (GitHub-shaped) instead of api.github.com.
env["AIRIS_RELEASES_API"] = server
driver = start_driver(env)
sid = None
try:
    time.sleep(1)
    session = wd("POST", "/session", {"capabilities": {"alwaysMatch": {
        "webkitgtk:browserOptions": {"binary": str(APP), "args": ["--automation"]}}}})
    sid = session["sessionId"]
    wait("document.getElementById('settings') && document.getElementById('settings').open", "first run opens Settings")
    wait("document.getElementById('server').value === '' && document.getElementById('server').placeholder === 'http://100.64.0.1:8788'"
         " && !document.getElementById('settings-error').hidden", "server address is empty and asked for")
    js("document.getElementById('server').value=arguments[0];"
       "document.getElementById('settings-form').requestSubmit()", server)
    wait("document.getElementById('conn').textContent.includes('Connected')", "connected after save")
    # Linux keeps the OS title bar (the custom bar is only for Windows and macOS, or the AIRIS_TITLEBAR imitation below)
    # The app's bar stays on Linux but shows only the tabs (no name, no window buttons)
    wait("!document.getElementById('titlebar').hidden && document.documentElement.dataset.titlebar === 'native'"
         " && getComputedStyle(document.querySelector('#titlebar .tb-title')).display === 'none'"
         " && document.getElementById('tb-controls').hidden && document.querySelectorAll('#tabs [role=tab]').length === 4"
         " && document.getElementById('tab-chat').getAttribute('aria-selected') === 'true'", "Linux: OS title bar kept, bar shows only the tabs, Chat selected")
    shot("tabs-native")
    # Update: downloads and verifies the new version 9.9.9; the restart button is in Settings. On Linux the files are not actually replaced, so a notice appears.
    wait("document.getElementById('update-current').textContent === '0.1.30'", "Settings shows current version 0.1.30")
    wait("document.getElementById('open-settings').classList.contains('has-update')", "a dot on the Settings button")
    js("document.getElementById('open-settings').click()")
    wait("document.getElementById('settings').open && !document.getElementById('update-apply').hidden && document.getElementById('update-apply').textContent === 'Restart to update to 9.9.9'", "Settings: restart button for the new version")
    shot("update")
    js("document.getElementById('update-apply').click()")
    wait("document.getElementById('update-text').textContent.includes('This operating system does not update automatically.')", "failed restart is explained in Settings")
    js("document.getElementById('settings-cancel').click()")

    say("첫 질문")
    wait("document.querySelector('#entries .md table') && document.querySelector('#entries .md pre code')", "table and code block")
    wait("document.querySelector('#entries').textContent.includes('<img src=x onerror=alert(1)>') && !document.querySelector('#entries img')", "raw HTML is shown as text")
    wait("document.getElementById('ctx-meter').dataset.tip === 'Context 42% used' && !document.getElementById('ctx-meter').hidden", "context meter below the input (tooltip 42%)")
    wait("(r => r.width === 24 && r.height === 10)(document.getElementById('ctx-meter').getBoundingClientRect())", "meter size 24x10")
    wait("(f => Math.abs(f.getBoundingClientRect().width / document.getElementById('ctx-meter').getBoundingClientRect().width - 0.42) < 0.03)(document.querySelector('#ctx-meter .fill'))", "meter fill width 42%")
    wait("document.querySelector('#sessions .name').textContent === '첫 질문'", "list title")
    # Readability: 24px between entries, 1.55 line height in replies, 24px above a heading that is not the first child
    wait("(es => es.length > 1 && es.slice(1).every((e, i) => e.getBoundingClientRect().top - es[i].getBoundingClientRect().bottom >= 23.5))([...document.querySelectorAll('#entries > .entry')])", "at least 24px between entries")
    wait("Math.abs(parseFloat(getComputedStyle(document.querySelector('#entries .md p')).lineHeight) - 21.7) < 0.2", "reply body line-height 1.55")
    wait("getComputedStyle(document.querySelector('#entries .md h2')).marginTop === '0px' && getComputedStyle(document.querySelector('#entries .md h3')).marginTop === '24px'", "heading: no space above the first child, 24px above the others")
    # Tables: no header fill, no vertical rules; the narrow table spans the text column; the wide one scrolls
    wait("(t => getComputedStyle(t.querySelector('th')).backgroundColor === 'rgba(0, 0, 0, 0)' && getComputedStyle(t.querySelector('td')).borderLeftWidth === '0px')(document.querySelector('#entries .md .table-wrap table'))", "table: no header fill, no vertical rules")
    wait("(w => Math.abs(w.querySelector('table').getBoundingClientRect().width - w.clientWidth) < 2)(document.querySelector('#entries .md .table-wrap'))", "narrow table spans the text width")
    wait("(w => w.scrollWidth > w.clientWidth + 10)(document.querySelectorAll('#entries .md .table-wrap')[1])", "wide table scrolls sideways")
    # Copy row under the finished reply: Copy and the time, copies the raw markdown, Copied for a moment
    wait("document.querySelectorAll('#entries .reply-footer').length === 1 && document.querySelector('#entries .reply-footer .copy-reply').textContent === 'Copy'", "reply has a Copy row")
    wait("/\\d:\\d\\d/.test(document.querySelector('#entries .reply-footer .reply-time').textContent)", "copy row shows the reply time")
    wait("!document.querySelector('#entries .user').parentElement.querySelector('.reply-footer')", "user messages have no copy row")
    js("window.__copied = null; navigator.clipboard.writeText = t => { window.__copied = t; return Promise.resolve(); };"
       "document.querySelector('#entries .reply-footer .copy-reply').click()")
    wait("window.__copied && window.__copied.startsWith('## Answer') && window.__copied.includes('|---|--:|') && window.__copied.includes('```sh')", "Copy puts the raw markdown on the clipboard")
    wait("document.querySelector('#entries .reply-footer .copy-reply').textContent === 'Copied'", "button shows Copied")
    shot("chat")

    say("느리게 해줘")
    wait("document.getElementById('send').classList.contains('stop') && !document.getElementById('streaming').hidden", "running: stop button, streaming answer")
    wait("!document.getElementById('streaming').querySelector('.reply-footer') && document.querySelectorAll('#entries .reply-footer').length === 1", "streaming reply has no copy row")
    wait("document.querySelector('#sessions h2').textContent === 'In progress'", "In progress group")
    # Elapsed timer in the status row, and the running state with its time in the list
    wait(r"/^Running \d+s$/.test(document.getElementById('status-time').textContent)", "running timer shows Running Ns")
    wait(r"/^Claude · Running \d+s$/.test(document.querySelector('#sessions .session.running .sub').textContent)", "list row shows Running Ns")
    # A work event is not drawn: a list row drawn before the work events is still the same node after the answer streams
    js("document.querySelector('#sessions .session').dataset.mark = 'kept'")
    wait("document.getElementById('streaming').textContent.length > 0", "streamed text arrives after the work events")
    wait("document.querySelector('#sessions .session').dataset.mark === 'kept'", "work events do not redraw the list")
    js("const i=document.getElementById('input'); i.value='/'; i.dispatchEvent(new Event('input'))")
    wait("!document.getElementById('slash-menu').hidden && document.getElementById('slash-options').textContent === '/btw/fork'", "running Claude excludes compact")
    js("document.getElementById('input').dispatchEvent(new KeyboardEvent('keydown',{key:'Escape',bubbles:true,cancelable:true}))")
    wait("document.getElementById('slash-menu').hidden && document.querySelector('#sessions .session.running')", "Escape closes commands without stopping the reply")
    say("이것도")
    wait("document.querySelectorAll('#queue-rows .queue-row').length === 1 && document.querySelector('#queue-rows .queue-text').textContent === '이것도' && document.getElementById('input').value===''", "Enter while running queues the message above the composer")
    shot("running")
    # With text in the composer, Send is shown and Stop stays beside it; with nothing typed Stop is the send button
    js("const i = document.getElementById('input'); i.value = '두 번째 생각'; i.dispatchEvent(new Event('input'))")
    wait("document.getElementById('send').getAttribute('aria-label') === 'Send' && !document.getElementById('send').classList.contains('stop') && !document.getElementById('stop').hidden", "running with text: Send and Stop both shown")
    shot("running-send")
    js("document.getElementById('stop').click()")
    wait("document.getElementById('entries').textContent.includes('Stopped') && document.getElementById('stop').hidden", "the Stop button stops the reply")
    # Stop paused the queue, so the held message waits until Resume
    wait("!document.getElementById('queue-head').hidden && document.getElementById('queue-status').textContent === 'Queue paused · 1 waiting'", "the stopped reply pauses the queue with the message held")
    delegate_active(True)
    wait("!document.getElementById('delegate-jobs').hidden", "Chat: delegate line appears with a paused message queue")
    js("document.getElementById('delegate-line').click()")
    wait("!document.getElementById('delegate-detail').hidden && document.getElementById('delegate-detail').getBoundingClientRect().bottom <= document.getElementById('queue').getBoundingClientRect().top", "Chat: delegate details and queue do not overlap")
    shot("chat-delegate-queue")
    delegate_active(False)
    wait("document.getElementById('delegate-jobs').hidden", "Chat: inactive delegate line leaves queue visible")
    js("document.getElementById('queue-resume').click()")
    wait("document.getElementById('queue').hidden && [...document.querySelectorAll('.user')].some(u => u.textContent === '이것도')", "Resume sends the held message")
    js("const i = document.getElementById('input'); i.value = ''; i.dispatchEvent(new Event('input'))")
    wait("document.getElementById('send').getAttribute('aria-label') === 'Send' && !document.getElementById('send').classList.contains('stop')", "after the reply stops, the button is Send again")
    wait("[...document.querySelectorAll('#sessions .sub')].some(x => x.textContent === 'Claude · Just now')", "an idle conversation shows the time since its update")

    key("KeyN", key="ㅜ", ctrlKey=True)
    wait("document.getElementById('title').textContent === 'New chat' && !document.querySelector('.user')", "Ctrl+N (Korean keyboard layout)")
    # New conversation with no info: empty bar; pressing it shows a notice
    wait("document.getElementById('ctx-meter').dataset.tip === 'No information yet' && document.querySelector('#ctx-meter .fill').getBoundingClientRect().width < 1", "new chat: empty meter")
    js("document.getElementById('ctx-meter').click()")
    wait("!document.getElementById('context-pop').hidden && document.getElementById('context-body').textContent.includes('No information yet')", "new chat: pressing shows no information")
    key("Escape", key="Escape")
    wait("document.getElementById('context-pop').hidden && document.activeElement.id === 'ctx-meter'", "Esc closes and returns focus to the meter")
    # Model picker: chip → list. Model and effort apply as soon as they are pressed; the engine column only changes the list
    pick = "[...document.querySelectorAll('#engine-menu {} button')].find(b => b.textContent.includes(arguments[0])).click()"
    names = "[...document.querySelectorAll('#model-list .mname')].map(x=>x.textContent).join()"
    efforts = "[...document.querySelectorAll('#effort-list button')].map(b=>b.textContent).join()"
    js("document.getElementById('engine-chip').click()")
    wait(names + " === 'Default,Opus,Haiku'", "model is picked from the list")
    wait("document.querySelector('#model-list .mdesc').textContent === 'The strongest model'", "server-sent description is shown")
    wait(efforts + " === 'Default'", "effort is Default only when the model is Default")
    js(pick.format("#model-list"), "Opus")
    wait("[document.getElementById('engine-name').textContent, document.getElementById('effort-name').textContent].join(' · ')" + " === 'Opus · Default' && !document.getElementById('engine-menu').hidden", "pressing a model applies it at once and keeps the window open")
    wait(efforts + " === 'Default,low,high,max' && document.querySelector('#model-list .on .mname').textContent === 'Opus'",
         "effort list follows the model; current model is marked")
    shot("picker-dark")
    # Light theme: instead of the OS setting, copies the light variables from style.css onto the root as they are
    js("""for (const sh of document.styleSheets) for (const r of sh.cssRules)
            if (r.media && r.media.mediaText.includes('light')) for (const rule of r.cssRules)
              if (rule.selectorText === ':root') for (const p of rule.style)
                document.documentElement.style.setProperty(p, rule.style.getPropertyValue(p));""")
    shot("picker-light")
    js("document.documentElement.removeAttribute('style')")
    js(pick.format("#effort-list"), "max")
    wait("!document.getElementById('engine-menu').hidden && [document.getElementById('engine-name').textContent, document.getElementById('effort-name').textContent].join(' · ') === 'Opus · max'", "pressing an effort applies it at once and keeps the window open")
    key("Escape", key="Escape")
    wait("document.getElementById('engine-menu').hidden", "closed with Esc")
    js("document.getElementById('engine-chip').click()")
    wait("!document.getElementById('engine-menu').hidden && document.activeElement.closest('#engine-menu')", "pressing the chip opens the window and moves focus inside")
    key("Escape", key="Escape")
    wait("document.getElementById('engine-menu').hidden && document.activeElement.id === 'engine-chip'", "Esc closes and returns focus to the chip")
    # Smallest window (640x440, min_inner_size in src-tauri): the model and detail windows are not cut off outside the window
    win = wd("GET", f"/session/{sid}/window/rect")
    wd("POST", f"/session/{sid}/window/rect", {"width": 640, "height": 440})
    inside = "(r => r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight && r.width > 0 && r.height > 0)"
    js("document.getElementById('engine-chip').click()")
    wait(inside + "(document.getElementById('engine-menu').getBoundingClientRect())", "small window: model window fits inside")
    shot("picker-narrow")
    key("Escape", key="Escape")
    wait("document.getElementById('engine-menu').hidden", "closed after the small-window check")
    js("document.getElementById('ctx-meter').click()")
    wait(inside + "(document.getElementById('context-pop').getBoundingClientRect())", "small window: details window fits inside")
    shot("context-narrow")
    key("Escape", key="Escape")
    wait("document.getElementById('context-pop').hidden", "closed the small-window details")
    wd("POST", f"/session/{sid}/window/rect", {"width": win["width"], "height": win["height"]})
    js("document.getElementById('engine-chip').click()")
    js(pick.format(".seg"), "Codex")
    wait(names + " === 'Default,GPT' && document.querySelectorAll('#effort-list button:disabled').length === 1"
         " && [document.getElementById('engine-name').textContent, document.getElementById('effort-name').textContent].join(' · ') === 'Opus · max'", "engine column only changes the list (not applied)")
    js(pick.format("#model-list"), "GPT")
    wait("[document.getElementById('engine-name').textContent, document.getElementById('effort-name').textContent].join(' · ')" + " === 'GPT · Default'", "picking a model changes the engine, and effort is Default")
    wait("!document.getElementById('engine-menu').hidden", "window stays open when the engine changes")
    js(pick.format("#effort-list"), "medium")
    wait("[document.getElementById('engine-name').textContent, document.getElementById('effort-name').textContent].join(' · ')" + " === 'GPT · medium'", "selected value applied")
    key("Escape", key="Escape")
    wait("document.getElementById('engine-menu').hidden", "closed with Esc after selecting")
    say("코덱스에게")
    wait("document.querySelector('#sessions .dot.codex') && document.querySelectorAll('#sessions .session').length === 2", "Codex conversation created")
    wait("document.querySelector('#entries .md h2')", "Codex answer")
    js("[...document.querySelectorAll('#sessions .open')].find(b=>b.textContent.includes('첫 질문')).click()")
    wait("document.querySelectorAll('.user').length === 3", "reopens the previous conversation")
    # 0.2: usage line above the conversation, context ring and details, sub-agents
    wait("document.querySelectorAll('#usage-line .ul-item').length === 2", "usage line above the conversation")
    wait("[...document.querySelectorAll('#usage-line .ul-fill')].every(f => f.getBoundingClientRect().width > 1 && f.getBoundingClientRect().height > 1)", "usage line bars are filled")
    wait("document.getElementById('ctx-meter').dataset.tip === 'Context 42% used'", "context meter 42%")
    # When the model window is open, pressing the indicator closes the model window, and only one detail window opens
    js("document.getElementById('engine-chip').click()")
    wait("!document.getElementById('engine-menu').hidden", "open model window")
    js("document.getElementById('ctx-meter').click()")
    wait("document.getElementById('engine-menu').hidden && !document.getElementById('context-pop').hidden", "only one window opens at a time")
    wait("document.getElementById('context-body').textContent.includes('116,000 tokens left')"
         " && document.getElementById('context-body').textContent.includes('Compactions')", "context details")
    shot("context")
    # Clicking outside closes it
    js("document.body.dispatchEvent(new MouseEvent('mousedown', {bubbles: true}))")
    wait("document.getElementById('context-pop').hidden && document.getElementById('ctx-meter').getAttribute('aria-expanded') === 'false'", "closed by clicking outside")
    js("document.getElementById('ctx-meter').click()")
    wait("!document.getElementById('context-pop').hidden", "reopen the meter")
    key("Escape", key="Escape")
    wait("document.getElementById('context-pop').hidden && document.activeElement.id === 'ctx-meter'", "Esc closes and returns focus to the meter")
    say("에이전트 돌려")
    wait("document.getElementById('agents-line').textContent.includes('5 sub-agents running')", "subagent line")
    wait("(sub => sub.startsWith('Claude · Running ') && sub.endsWith(' · 5 sub-agents'))(document.querySelector('#sessions .session.running .sub').textContent)",
         "list row shows the running time and 5 sub-agents")
    js("document.getElementById('agents-line').click()")
    wait("document.getElementById('agents-dialog').open && document.getElementById('agents-title').textContent === 'Sub-agents'", "subagent dialog opens")
    wait("document.querySelectorAll('#agents-body .agent-card').length === 6"
         " && document.querySelector('#agents-body [data-id=a4]').dataset.level === '3'"
         " && document.querySelector('#agents-body [data-id=a5]').dataset.parent === ''"
         " && document.getElementById('agents-chips').textContent.includes('Running 5')", "subagent tree: 3 levels, orphan under the root")
    # Each elbow starts at its own parent's trunk, and ends in its card. Checked on the real layout.
    wait(AGENT_ELBOWS, "every elbow starts at its parent card, nested levels included")
    wait("document.querySelector('#agents-body [data-id=a3] .chip').textContent === 'haiku'", "model chip")
    wait("getComputedStyle(document.getElementById('agents-body')).overflowY === 'auto'"
         " && document.getElementById('agents-body').scrollWidth <= document.getElementById('agents-body').clientWidth"
         " && (r => r.left >= 0 && r.right <= innerWidth && r.bottom <= innerHeight)(document.getElementById('agents-dialog').getBoundingClientRect())",
         "dialog fits the window, the list scrolls")
    # A click on a card opens its detail: delegated by, model, elapsed, children
    js("document.querySelector('#agents-body .agent-card[data-id=a3]').click()")
    wait(r"""!document.getElementById('agent-detail').hidden && document.getElementById('agent-detail-title').textContent === 'Read docs'
         && [...document.querySelectorAll('#agent-detail-body dt')].map(d => d.textContent).join() === 'State,Delegated by,Model,Elapsed,Delegated below'
         && /^Running\|Research\|haiku\|\d+s\|1 \(Summarise the docs\)$/.test([...document.querySelectorAll('#agent-detail-body dd')].map(d => d.textContent).join('|'))""",
         "click a card: detail shows delegated by, model, elapsed and children")
    shot("agent-detail")
    # Esc closes the detail only; focus goes back to its card and the dialog stays open
    wd("POST", f"/session/{sid}/actions", {"actions": [{"type": "key", "id": "kb", "actions": [
        {"type": "keyDown", "value": "\ue00c"}, {"type": "keyUp", "value": "\ue00c"}]}]})
    wait("document.getElementById('agent-detail').hidden && document.getElementById('agents-dialog').open && document.activeElement.dataset.id === 'a3'",
         "Esc closes only the detail, focus returns to its card")
    # The list is drawn again every second; the focused card keeps the focus
    js("document.querySelector('#agents-body .agent-card[data-id=a1]').focus()")
    time.sleep(1.5)
    wait("document.activeElement.dataset.id === 'a1'", "focus stays on a card while the list is redrawn")
    # Enter on a focused card opens its detail, and focus moves into it
    wd("POST", f"/session/{sid}/actions", {"actions": [{"type": "key", "id": "kb", "actions": [
        {"type": "keyDown", "value": "\ue007"}, {"type": "keyUp", "value": "\ue007"}]}]})
    wait("!document.getElementById('agent-detail').hidden && document.getElementById('agent-detail-title').textContent === 'Research' && document.activeElement.id === 'agent-detail-title'",
         "Enter on a card opens its detail and moves focus into it")
    time.sleep(1.5)
    wait("!document.getElementById('agent-detail').hidden && document.activeElement.id === 'agent-detail-title'", "the open detail keeps its focus while the list is redrawn")
    js("document.getElementById('agent-detail-close').click()")
    wait("document.getElementById('agent-detail').hidden && document.activeElement.dataset.id === 'a1'", "the close button hides the detail and returns focus to its card")
    shot("agents")
    js("document.getElementById('agents-close').click()")
    wait("!document.getElementById('agents-dialog').open", "close button closes the dialog")
    wait("document.getElementById('agents-line').textContent.includes('5 sub-agents') && !document.getElementById('agents-line').textContent.includes('running')", "subagents finished")
    js("document.getElementById('agents-line').click()")
    wait("document.getElementById('agents-chips').textContent.includes('Done 5') && !document.getElementById('agents-chips').textContent.includes('Failed')", "finished chips: Done 5, no Failed")
    # A real key press (WebDriver Actions): the browser closes a <dialog> on Esc only for trusted key events
    wd("POST", f"/session/{sid}/actions", {"actions": [{"type": "key", "id": "kb", "actions": [
        {"type": "keyDown", "value": "\ue00c"}, {"type": "keyUp", "value": "\ue00c"}]}]})
    wait("!document.getElementById('agents-dialog').open", "Esc closes the subagent dialog")

    # Attachments: upload, limit, send, large view, download
    js(UPLOAD, [["사진.png", list(png_bytes())], ["보고서.txt", list(b"hello")]])
    wait("document.querySelectorAll('.file-chip .fsize').length === 2 && document.querySelector('.file-chip img')", "two attachments uploaded", 30)
    js("const i=document.getElementById('input'); i.value='/'; i.dispatchEvent(new Event('input'))")
    wait("document.getElementById('slash-menu').hidden", "attachments hide command suggestions")
    js(UPLOAD, [[f"f{i}.txt", [65]] for i in range(9)])
    wait("document.getElementById('error').textContent.includes('10 files')", "more than 10 at once is blocked")
    js("document.getElementById('error').hidden = true")
    say("첨부 보낸다")
    wait("[...document.querySelectorAll('#entries .attach-card .fname')].map(e => e.textContent).join() === '보고서.txt'"
         " && document.querySelectorAll('#entries .msg-image img').length === 1 && document.getElementById('files').hidden",
         "sent: the image is inline, the other file keeps its card")
    wait("(img => img.naturalWidth === 8 && img.src.startsWith('blob:'))(document.querySelector('#entries .msg-image img'))", "inline thumbnail is loaded", 30)
    shot("attachments")
    js("document.querySelector('#entries .msg-image').click()")
    wait("document.getElementById('quicklook').open && document.getElementById('quicklook-img').getAttribute('src').startsWith('blob:')"
         " && document.getElementById('quicklook-img').naturalWidth === 8", "image in large view", 30)
    js("document.getElementById('quicklook-in').click()")
    wait("document.getElementById('quicklook-img').style.transform.includes('scale(1.25)')", "chat quicklook: zoom in")
    js("document.getElementById('quicklook-fit').click()")
    wait("document.getElementById('quicklook-img').style.transform.includes('scale(1)')", "chat quicklook: fit")
    shot("quicklook")
    js("document.getElementById('quicklook-close').click()")
    js("[...document.querySelectorAll('.attach-card')].find(b => b.textContent.includes('보고서.txt')).click()")
    import os, glob
    target = os.path.join(home, "Downloads", "Airis", "보고서.txt")
    end = time.time() + 30
    while time.time() < end and not os.path.exists(target):
        time.sleep(.3)
    if not os.path.exists(target):
        shot("failed-download")
        raise SystemExit("FAIL received file is not in the save folder: " + target)
    print("ok   received file saved to the Airis Downloads folder")

    attachment_conv = js("return document.querySelector('#sessions .active').dataset.id")
    js("document.getElementById('new-chat').click()")
    js("[...document.querySelectorAll('#sessions .session')].find(n => n.dataset.id === arguments[0]).querySelector('.open').click()", attachment_conv)
    wait("document.querySelector('#entries .msg-image img').naturalWidth === 8 && document.querySelector('#entries .attach-card .fname').textContent === '보고서.txt'", "sent attachments remain after reopening")

    # Assistant attachments arrive as finished message events, even without reply text.
    wait("!document.getElementById('send').classList.contains('stop')", "ready for assistant files")
    reply_files = "#entries .assistant-entry .msg-files"
    say("reply with files")
    wait(f"document.querySelector('{reply_files} img').naturalWidth === 8"
         f" && document.querySelector('{reply_files} .fname').textContent === 'reply.txt'"
         " && document.querySelector('#entries .entry:last-child .reply-footer')"
         " && !document.getElementById('send').classList.contains('stop')", "assistant text and files arrive live")
    js(f"document.querySelector('{reply_files} .msg-image').click()")
    wait("document.getElementById('quicklook').open && document.getElementById('quicklook-img').naturalWidth === 8",
         "assistant image opens in large view")
    js("document.getElementById('quicklook-close').click()")
    js(f"document.querySelector('{reply_files} .attach-card').click()")
    target = pathlib.Path(home) / "Downloads" / "Airis" / "reply.txt"
    end = time.time() + 30
    while time.time() < end and not target.exists():
        time.sleep(.3)
    assert target.read_bytes() == b"Assistant attachment", "assistant file download"
    say("reply with files only")
    wait(f"document.querySelectorAll('{reply_files}').length === 2"
         " && document.querySelector('#entries .entry:last-child .msg-image img').naturalWidth === 8"
         " && document.querySelector('#entries .entry:last-child .fname').textContent === 'reply.txt'"
         " && !document.querySelector('#entries .entry:last-child .reply-footer')"
         " && !document.getElementById('send').classList.contains('stop')", "assistant file-only reply arrives live")
    js("document.getElementById('new-chat').click()")
    js("[...document.querySelectorAll('#sessions .session')].find(n => n.dataset.id === arguments[0]).querySelector('.open').click()", attachment_conv)
    wait(f"document.querySelectorAll('{reply_files}').length === 2"
         f" && [...document.querySelectorAll('{reply_files} img')].every(img => img.naturalWidth === 8)"
         f" && [...document.querySelectorAll('{reply_files} .fname')].every(n => n.textContent === 'reply.txt')",
         "assistant attachments remain after reopening")

    # Ctrl+V: an image attaches; a clipboard that also holds text pastes as text
    paste = ("const dt=new DataTransfer(); dt.items.add(new File([new Uint8Array(arguments[0])],'image.png',{type:'image/png'}));"
             "if(arguments[1]) dt.items.add('글','text/plain');"
             "document.getElementById('input').dispatchEvent(new ClipboardEvent('paste',{clipboardData:dt,bubbles:true,cancelable:true}))")
    js(paste, list(png_bytes()), True)
    wait("document.querySelectorAll('.file-chip').length === 0", "text with a picture is not attached")
    js(paste, list(png_bytes()), False)
    wait("document.querySelectorAll('.file-chip .fsize').length === 1 && document.querySelector('.file-chip img')", "pasted image attached", 30)
    js("document.querySelector('.file-chip button').click()")
    wait("document.querySelectorAll('.file-chip').length === 0", "pasted attachment removed")

    # The webview's own right-click menu and reload shortcuts are off, except where text is typed
    menu_blocked = ("const e=new MouseEvent('contextmenu',{bubbles:true,cancelable:true});"
                    "document.querySelector(arguments[0]).dispatchEvent(e); return e.defaultPrevented")
    assert js(menu_blocked, "#sidebar") and js(menu_blocked, "#entries"), "FAIL empty area shows the webview menu"
    assert not js(menu_blocked, "#input"), "FAIL the composer lost its edit menu"
    assert js("const e=new KeyboardEvent('keydown',{key:'r',code:'KeyR',ctrlKey:true,bubbles:true,cancelable:true});"
              "document.body.dispatchEvent(e); return e.defaultPrevented"), "FAIL Ctrl+R reloads"
    print("ok   no webview menu on empty areas, no reload shortcut")

    # Archive, rename, compact
    js("document.getElementById('chat-more').click()")
    menu_click("Archive")
    wait("document.querySelector('#sessions .fold') && document.querySelector('#sessions .fold').textContent.includes('Archive · 1')", "archive section")
    js("document.getElementById('chat-more').click()")
    menu_click("Rename")
    js("const i = document.getElementById('rename-input'); i.value = '새 이름'; document.getElementById('rename-form').requestSubmit()")
    wait("document.getElementById('title').textContent === '새 이름'", "rename")
    js("const i=document.getElementById('input'); i.value='/co'; i.dispatchEvent(new Event('input'))")
    wait("!document.getElementById('slash-menu').hidden && document.getElementById('slash-options').textContent === '/compact'", "Claude compact autocomplete")
    js("document.querySelector('#slash-options button').click()")
    wait("document.getElementById('input').value === '/compact ' && document.getElementById('slash-menu').hidden", "click completes compact")
    say("/compact ")
    wait("document.getElementById('notice').hidden === false && document.getElementById('notice-text').textContent.includes('Compaction')"
         " && document.getElementById('entries').textContent.includes('Conversation compacted.')", "compact context")
    shot("chat-menu-after")

    # Delete (confirmation dialog)
    js("document.getElementById('chat-more').click()")
    menu_click("Delete")
    wait("document.getElementById('confirm-dialog').open", "delete confirmation dialog")
    js("document.getElementById('confirm-ok').click()")
    wait("document.querySelectorAll('#sessions .session').length === 1", "delete")

    # "/" commands: list, /btw side-question card, /fork (history and the original stay as they are)
    def type_text(t):
        js("const i=document.getElementById('input'); i.value=arguments[0];"
           "i.dispatchEvent(new Event('input',{bubbles:true}))", t)

    def press(name, code):
        js("document.getElementById('input').dispatchEvent(new KeyboardEvent('keydown',"
           "{key:arguments[0],keyCode:arguments[1],bubbles:true,cancelable:true}))", name, code)

    js("document.getElementById('new-chat').click()")
    type_text("/btw 새 대화에서")
    press("Enter", 13)
    wait("document.getElementById('error').textContent.includes('Start a conversation first.') && document.getElementById('input').value === '/btw 새 대화에서'", "/btw in a new chat shows a hint, text is kept")
    type_text("")
    say("분기 원본")
    wait("document.querySelector('#entries .md h2') && !document.getElementById('send').classList.contains('stop')", "fork source conversation and answer")
    type_text("/")
    wait("!document.getElementById('slash-menu').hidden && document.querySelector('.slash-heading').textContent === 'Commands'"
         " && [...document.querySelectorAll('#slash-options button')].slice(0,2).map(b=>b.textContent).join() === '/btw,/fork'", "typing / shows command names")
    shot("slash-commands")
    press("ArrowDown", 40)
    wait("document.querySelector('#slash-options [aria-selected=true]').textContent === '/fork'", "Down selects fork")
    press("ArrowUp", 38)
    press("Tab", 9)
    wait("document.getElementById('input').value === '/btw ' && document.getElementById('slash-menu').hidden", "Up and Tab complete btw")
    type_text("/f")
    press("Enter", 13)
    wait("document.getElementById('input').value === '/fork ' && document.getElementById('slash-menu').hidden", "Enter completes a prefix")
    type_text("/b")
    js("document.getElementById('input').dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',isComposing:true,keyCode:229,bubbles:true}))")
    wait("document.getElementById('input').value === '/b' && !document.getElementById('slash-menu').hidden", "IME Enter leaves completion alone")
    press("Escape", 27)
    wait("document.getElementById('slash-menu').hidden && document.getElementById('input').value === '/b'", "Escape dismisses completion")
    type_text("/btw\n")
    wait("document.getElementById('slash-menu').hidden", "newline hides commands")
    type_text("/btw 이건 무슨 뜻?")
    press("Enter", 13)
    wait("!document.getElementById('side').hidden && document.querySelector('#side-list .side-q').textContent === '이건 무슨 뜻?'", "question in the side chat pane")
    wait("document.getElementById('side-list').textContent.includes('not saved to the conversation') && document.querySelector('#side-list strong')", "side answer is rendered as Markdown")
    wait("document.querySelectorAll('.user').length === 1 && document.getElementById('input').value === ''", "side chat is not saved to the conversation")
    wait("[...document.querySelectorAll('#side-tabs .side-tab-name')].map(x=>x.textContent).join() === '이건 무슨 뜻?'", "tab title is the first question")
    wait("getComputedStyle(document.getElementById('side')).position === 'relative' && document.getElementById('side').getBoundingClientRect().width > 300"
         " && document.getElementById('side').getBoundingClientRect().left > document.getElementById('main').getBoundingClientRect().left", "wide window: pane sits side by side to the right of the conversation")
    shot("btw")
    # Follow-up question: sends the earlier Q&A of the same tab along (fake_relay writes the number of earlier items into the answer)
    js("const i=document.getElementById('side-input'); i.value='이어서 물어요'; i.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',keyCode:13,bubbles:true,cancelable:true}))")
    wait("document.getElementById('side-list').textContent.includes('using 1 earlier Q&A')", "follow-up: sends 1 earlier Q&A")
    shot("btw-followup")
    # Tabs: + opens a new side conversation, closing a tab (the next tab becomes the selected one)
    js("document.getElementById('side-new').click()")
    wait("[...document.querySelectorAll('#side-tabs .side-tab-name')].map(x=>x.textContent).join() === '이건 무슨 뜻?,New side chat'", "+ opens a new side chat tab")
    js("[...document.querySelectorAll('#side-tabs .side-tab')].find(t => t.classList.contains('on')).querySelector('.side-tab-x').click()")
    wait("document.querySelectorAll('#side-tabs .side-tab').length === 1 && document.getElementById('side-list').textContent.includes('이어서 물어요')", "closing a tab selects the remaining tab")
    # Narrow window: the panel overlays the main conversation and fits inside the window
    wd("POST", f"/session/{sid}/window/rect", {"width": 700, "height": 760})
    wait("getComputedStyle(document.getElementById('side')).position === 'fixed' && document.getElementById('side').getBoundingClientRect().right <= innerWidth", "narrow window: pane overlays the conversation")
    shot("btw-narrow")
    wd("POST", f"/session/{sid}/window/rect", {"width": win["width"], "height": win["height"]})
    wait("getComputedStyle(document.getElementById('side')).position === 'relative'", "back to a wide window: side by side")
    # Typing only "/btw" opens an empty side conversation; in a new conversation the panel only shows guidance
    type_text("/btw ")
    press("Enter", 13)
    wait("[...document.querySelectorAll('#side-tabs .side-tab-name')].map(x=>x.textContent).includes('New side chat')", "typing only /btw opens an empty side chat")
    js("document.getElementById('new-chat').click()")
    wait("document.getElementById('side-list').textContent.includes('Start a conversation first.') && document.getElementById('side-input').disabled", "new chat: pane shows only the hint")
    js("[...document.querySelectorAll('#sessions .open')].find(b => b.textContent.includes('코덱스에게')).click()")
    wait("document.querySelectorAll('#side-tabs .side-tab').length === 0", "switching to another conversation shows only its tabs (none)")
    js("[...document.querySelectorAll('#sessions .open')].find(b => b.textContent.includes('분기 원본') && !b.textContent.includes('(fork)')).click()")
    wait("[...document.querySelectorAll('#side-tabs .side-tab-name')].map(x=>x.textContent).join() === '이건 무슨 뜻?,New side chat'", "back to the original keeps its tabs")
    js("[...document.querySelectorAll('#side-tabs .side-tab')].find(t => t.textContent.includes('이건')).click()")
    wait("document.getElementById('side-list').textContent.includes('이어서 물어요')", "selected tab's Q&A is shown")
    js("document.getElementById('side-close').click()")
    wait("document.getElementById('side').hidden", "close side chat pane")
    type_text("/fork 분기 첫 메시지")
    press("Enter", 13)
    wait("document.getElementById('title').textContent === '분기 원본 (fork)' && [...document.querySelectorAll('.user')].map(u=>u.textContent).join() .includes('분기 첫 메시지')"
         " && document.querySelectorAll('.user').length === 2", "fork: moves to the new conversation and sends the first message")
    wait("!document.getElementById('send').classList.contains('stop') && document.querySelectorAll('#entries .md').length >= 2", "answer in the forked conversation")
    shot("forked")
    # Adding a message to the original does not carry over into the fork
    js("[...document.querySelectorAll('#sessions .open')].find(b => b.textContent.includes('분기 원본') && !b.textContent.includes('(fork)')).click()")
    wait("document.getElementById('title').textContent === '분기 원본' && document.querySelectorAll('.user').length === 1", "원본 대화 열기")
    say("원본만")
    wait("!document.getElementById('send').classList.contains('stop') && document.getElementById('entries').textContent.includes('원본만')", "원본에 글 추가")
    js("[...document.querySelectorAll('#sessions .open')].find(b => b.textContent.includes('(fork)')).click()")
    wait("document.getElementById('title').textContent === '분기 원본 (fork)' && !document.getElementById('entries').textContent.includes('원본만')", "the fork has no messages added after the original")
    # Fork from the conversation menu
    js("document.getElementById('chat-more').click()")
    menu_click("Fork")
    wait("document.getElementById('title').textContent === '분기 원본 (fork) (fork)' && document.querySelectorAll('.user').length === 2", "fork from the conversation menu")
    print("ok   side questions and fork checked")

    # Quotes: select text in a finished reply, Add to chat (comment box, marker, chip), Esc keeps a quote without a comment,
    # tab and conversation switches keep the highlights, Ask in side chat puts a blockquote in its input, sending
    # composes the quotes and draws them as quotes in the bubble. A new conversation keeps the other flows clean.
    js("document.getElementById('new-chat').click()")
    say("인용 대상")
    wait("document.querySelectorAll('#entries .md.assistant[data-seq]').length === 1 && document.querySelector('#entries .reply-footer')", "quotes: a finished reply to quote")
    select_reply("Bold", "code")
    wait("!document.getElementById('quote-bar').hidden && (r => r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight && r.width > 0)(document.getElementById('quote-bar').getBoundingClientRect())", "a selection in a reply shows the bar inside the window")
    shot("quote-bar")
    # The bar goes on Esc, when the selection clears, on scroll; it never appears for a user message
    key("Escape", key="Escape")
    wait("document.getElementById('quote-bar').hidden", "Esc hides the quote bar")
    select_reply("Bold", "code")
    wait("!document.getElementById('quote-bar').hidden", "the bar comes back for a new selection")
    js("window.getSelection().removeAllRanges()")
    wait("document.getElementById('quote-bar').hidden", "a cleared selection hides the bar")
    select_reply("Bold", "code")
    wait("!document.getElementById('quote-bar').hidden", "the bar is shown again")
    js("document.getElementById('scroll').dispatchEvent(new Event('scroll'))")
    wait("document.getElementById('quote-bar').hidden", "scrolling hides the bar")
    js("const n = document.querySelector('#entries .user'); const r = document.createRange(); r.selectNodeContents(n); const s = window.getSelection(); s.removeAllRanges(); s.addRange(r); document.dispatchEvent(new MouseEvent('mouseup', {bubbles: true}));")
    wait("document.getElementById('quote-bar').hidden && !document.querySelector('#quotes').textContent.includes('인용 대상')", "a user message cannot be quoted")
    select_reply("Bold", "code")
    wait("!document.getElementById('quote-bar').hidden", "the bar is shown for the reply again")
    js("document.getElementById('quote-add').click()")
    wait("!document.getElementById('quote-box').hidden && document.activeElement.id === 'quote-input' && document.querySelectorAll('#entries mark.quote-hl').length >= 2 && document.querySelector('#entries .quote-marker').dataset.n === '1'", "Add to chat: highlight, marker 1, and the comment box is open")
    wait("document.getElementById('quote-bar').hidden && (r => r.left >= 0 && r.right <= innerWidth && r.bottom <= innerHeight)(document.getElementById('quote-box').getBoundingClientRect())", "the box opens inside the window and the bar is gone")
    js("const i = document.getElementById('quote-input'); i.value = 'dddd'; i.dispatchEvent(new Event('input', {bubbles: true}))")
    shot("quote-comment")
    js("document.getElementById('quote-input').dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', keyCode: 13, bubbles: true, cancelable: true}))")
    wait("document.getElementById('quote-box').hidden && document.querySelector('#quotes .quote-chip .quote-comment').textContent === 'dddd' && document.querySelector('#quotes .quote-excerpt').textContent === '\u201cBold and code\u201d'", "Enter saves the comment; the chip shows it in bold over the quote")
    select_reply("Details")
    js("document.getElementById('quote-add').click()")
    wait("!document.getElementById('quote-box').hidden && document.querySelectorAll('#quotes .quote-chip').length === 2 && document.querySelector('#entries .quote-marker[data-n=\"2\"]')", "a second quote gets marker 2")
    js("const i = document.getElementById('quote-input'); i.value = 'typed but dropped'; i.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true, cancelable: true}))")
    wait("document.getElementById('quote-box').hidden && document.querySelectorAll('#quotes .quote-chip .quote-comment').length === 1 && document.querySelectorAll('#quotes .quote-chip').length === 2", "Esc keeps the second quote without a comment")
    # Clicking marker 2 reopens its box; Cancel keeps it as it was
    js("document.querySelector('#entries .quote-marker[data-n=\"2\"]').click()")
    wait("!document.getElementById('quote-box').hidden && document.getElementById('quote-input').value === ''", "clicking a marker reopens its box")
    js("document.getElementById('quote-cancel').click()")
    wait("document.getElementById('quote-box').hidden && document.querySelectorAll('#quotes .quote-chip').length === 2", "Cancel keeps both quotes")
    # The trash button in the box removes the quote and its highlight; the one left keeps its comment and number
    js("document.querySelector('#entries .quote-marker[data-n=\"2\"]').click()")
    js("document.getElementById('quote-delete').click()")
    wait("document.getElementById('quote-box').hidden && document.querySelectorAll('#quotes .quote-chip').length === 1 && document.querySelector('#quotes .quote-comment').textContent === 'dddd' && ![...document.querySelectorAll('#entries mark.quote-hl')].some(m => m.textContent === 'Details')", "the trash button removes the quote and its highlight")
    select_reply("Details")
    js("document.getElementById('quote-add').click()")
    js("document.getElementById('quote-input').dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true, cancelable: true}))")
    wait("document.querySelectorAll('#quotes .quote-chip').length === 2 && document.getElementById('quote-box').hidden", "the quote is added again without a comment")
    # The highlights and the chips survive a tab switch and a conversation switch (the transcript is drawn again)
    js("document.getElementById('tab-docs').click()")
    js("document.getElementById('tab-chat').click()")
    wait("document.querySelectorAll('#quotes .quote-chip').length === 2 && document.querySelectorAll('#entries mark.quote-hl').length >= 2", "switching Docs and back keeps the quotes")
    js("document.getElementById('new-chat').click()")
    js("[...document.querySelectorAll('#sessions .open')].find(b => b.textContent.includes('인용 대상')).click()")
    wait("document.querySelectorAll('#quotes .quote-chip').length === 2 && [...document.querySelectorAll('#entries mark.quote-hl')].some(m => m.textContent === 'Details') && document.querySelector('#entries .quote-marker[data-n=\"2\"]')", "coming back to the conversation re-draws the highlights and markers")
    # Ask in side chat: the quote goes into the side chat input as a blockquote (cursor after it); nothing is sent
    select_reply("Bold", "code")
    js("document.getElementById('quote-ask').click()")
    wait("!document.getElementById('side').hidden && document.getElementById('side-input').value === '> Bold and code\\n\\n' && document.activeElement.id === 'side-input' && document.querySelectorAll('#side-list .side-q').length === 0", "Ask in side chat: a blockquote in the side input, not sent")
    shot("quote-side")
    js("document.getElementById('side-input').value = ''; document.getElementById('side-close').click()")
    # The remove button drops a quote; the marker of the one left is renumbered
    js("[...document.querySelectorAll('#quotes .quote-chip .quote-x')][1].click()")
    wait("document.querySelectorAll('#quotes .quote-chip').length === 1 && document.querySelector('#entries .quote-marker').dataset.n === '1'", "remove button drops the quote; the marker stays 1")
    select_reply("Details")
    js("document.getElementById('quote-add').click()")
    js("document.getElementById('quote-cancel').click()")
    wait("document.querySelectorAll('#quotes .quote-chip').length === 2 && document.getElementById('quote-box').hidden", "a quote is added and cancelled")
    # The same from the selection's own menu (right-click): Add to chat highlights it and opens the comment box, like the quote bar
    select_reply("Details")
    js(CONTEXT_AT_SELECTION)
    wait(MENU_LABELS, "right-click on a reply's selection: the app's menu with Copy and Add to chat")
    menu_click("Add to chat")
    wait("!document.getElementById('quote-box').hidden && document.querySelectorAll('#quotes .quote-chip').length === 3 && document.querySelector('#entries .quote-marker[data-n=\"3\"]')", "menu Add to chat: highlight, marker and comment box")
    js("document.getElementById('quote-cancel').click()")
    js("[...document.querySelectorAll('#quotes .quote-x')].at(-1).click()")
    wait("document.querySelectorAll('#quotes .quote-chip').length === 2", "the quote from the menu is removed again")
    # A slash command takes no quotes: they stay pending and are not put into the command
    say("/btw 인용 질문")
    wait("document.getElementById('side-list').textContent.includes('Side answer') && document.querySelectorAll('#quotes .quote-chip').length === 2 && document.getElementById('input').value === ''", "/btw keeps the pending quotes pending")
    js("document.getElementById('side-close').click()")
    # Eight chips in the smallest window: the composer stays on screen and the chip row scrolls
    for _ in range(6):
        select_reply("Details")
        js("document.getElementById('quote-add').click()")
        js("document.getElementById('quote-cancel').click()")
    wait("document.querySelectorAll('#quotes .quote-chip').length === 8", "eight quotes pending")
    qwin = wd("GET", f"/session/{sid}/window/rect")
    wd("POST", f"/session/{sid}/window/rect", {"width": 640, "height": 440})
    wait("(r => r.bottom <= innerHeight && r.top >= 0)(document.getElementById('composer').getBoundingClientRect()) && document.getElementById('input').getBoundingClientRect().bottom <= innerHeight"
         " && document.getElementById('quotes').getBoundingClientRect().height <= 90 && document.getElementById('quotes').scrollHeight > document.getElementById('quotes').clientHeight",
         "640x440 with eight chips: the composer fits and the chips scroll")
    shot("quote-chips-narrow")
    wd("POST", f"/session/{sid}/window/rect", {"width": qwin["width"], "height": qwin["height"]})
    # Over the relay's limit (200,000 characters) the message is not sent: the error says so and the text stays
    js("const i = document.getElementById('input'); i.value = 'a'.repeat(200001); i.dispatchEvent(new Event('input', {bubbles: true}))")
    js("document.getElementById('input').dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', keyCode: 13, bubbles: true, cancelable: true}))")
    wait("document.getElementById('error').textContent.includes('too long') && document.getElementById('error').textContent.includes('limit is 200,000') && document.getElementById('input').value.length === 200001 && document.querySelectorAll('#quotes .quote-chip').length === 8", "too long: a clear error, nothing sent, quotes kept")
    js("const i = document.getElementById('input'); i.value = ''; i.dispatchEvent(new Event('input', {bubbles: true}))")
    # Send: the quotes go first as blockquotes (with their comments), then the typed text; the bubble draws them as quotes
    say("이것도 봐 줘")
    wait("document.getElementById('quotes').hidden && document.getElementById('input').value === ''", "sending clears the quotes")
    wait("[...document.querySelectorAll('#entries .user')].some(u => u.querySelectorAll('.user-quote').length === 8 && u.querySelector('.user-quote').textContent === 'Bold and code' && u.textContent.includes('dddd') && u.textContent.includes('이것도 봐 줘'))",
         "the sent bubble draws the quotes as quote blocks, comment and typed text included")
    shot("quote-sent")
    wait("[...document.querySelectorAll('#entries .md.assistant[data-seq]')].pop().textContent.includes('Details')", "the last reply is drawn")
    select_reply("Details")
    js("document.getElementById('quote-add').click()")
    js("document.getElementById('quote-input').dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true, cancelable: true}))")
    wait("document.querySelectorAll('#quotes .quote-chip').length === 1", "one quote pending again")
    js("document.getElementById('send').click()")
    wait("document.getElementById('quotes').hidden && [...document.querySelectorAll('#entries .user')].some(u => u.querySelectorAll('.user-quote').length === 1 && u.textContent === 'Details')", "sending only quotes is allowed")
    # Back in the fork the later Docs and tab checks were written for (its draft is typed there)
    js("[...document.querySelectorAll('#sessions .open')].find(b => b.textContent.includes('(fork) (fork)')).click()")
    wait("document.getElementById('title').textContent === '분기 원본 (fork) (fork)' && document.getElementById('input').value === ''", "back in the fork conversation")
    print("ok   quotes checked")

    # Message queue: while a reply runs, Enter holds a message above the composer and Ctrl+Enter steers it into the reply now.
    # Held messages keep their order. Steer sends one now, Edit takes one back into the composer, Stop pauses the queue.
    js("document.getElementById('new-chat').click()")
    wait("document.getElementById('title').textContent === 'New chat'", "queue: new chat")
    say("느리게 큐")
    wait("document.getElementById('input').value === ''", "the send is done")
    wait("document.getElementById('send').classList.contains('stop') && document.querySelector('#sessions .session.running')", "queue: a slow reply runs")
    js("const i = document.getElementById('input'); i.value = '조종 글'; i.dispatchEvent(new KeyboardEvent('keydown', {key: 'Enter', ctrlKey: true, keyCode: 13, bubbles: true, cancelable: true}))")
    wait("document.getElementById('input').value === ''", "the send is done")
    wait("[...document.querySelectorAll('#entries .user')].some(u => u.textContent === '조종 글') && document.getElementById('queue').hidden", "Ctrl+Enter steers: the text joins the running reply at once, nothing is queued")
    say("큐 하나")
    wait("document.getElementById('input').value === ''", "the send is done")
    wait("document.querySelectorAll('#queue-rows .queue-row').length === 1 && document.querySelector('#queue-rows .queue-text').textContent === '큐 하나' && !document.getElementById('queue').hidden", "Enter queues the message above the composer")
    wait("![...document.querySelectorAll('#entries .user')].some(u => u.textContent === '큐 하나')", "a queued message is not in the chat yet")
    say("큐 둘")
    wait("document.getElementById('input').value === ''", "the send is done")
    wait("document.querySelectorAll('#queue-rows .queue-row').length === 2", "a second message queues behind the first")
    # An attachment-only message: its row shows the file name
    js(UPLOAD, [["메모.txt", list(b"memo")], ["queue.png", list(png_bytes())]])
    wait("document.querySelectorAll('.file-chip .fsize').length === 2", "queue: attachment uploaded", 30)
    say("")
    wait("document.getElementById('input').value === ''", "the send is done")
    wait("document.querySelectorAll('#queue-rows .queue-row').length === 3 && document.querySelectorAll('#queue-rows .queue-text')[2].textContent === '메모.txt, queue.png' && document.querySelectorAll('.file-chip').length === 0", "an attachment-only message queues, and its row shows the file name")
    queue_files = "document.querySelector('#queue-rows .msg-image img').naturalWidth === 8 && document.querySelector('#queue-rows .attach-card .fname').textContent === '메모.txt'"
    wait(queue_files, "queued image and file card")
    queue_conv = js("return document.querySelector('#sessions .active').dataset.id")
    js("document.getElementById('new-chat').click()")
    js("[...document.querySelectorAll('#sessions .session')].find(n => n.dataset.id === arguments[0]).querySelector('.open').click()", queue_conv)
    wait(queue_files, "queued attachments remain after reopening")
    for n, word in enumerate(["큐 셋", "큐 넷", "큐 다섯"]):
        say(word)
        wait("document.getElementById('input').value === ''", "the send is done")
        wait(f"document.querySelectorAll('#queue-rows .queue-row').length === {4 + n}", f"queued {word}")
    wait("[...document.querySelectorAll('#queue-rows .queue-text')].map(x => x.textContent).join('|') === '큐 하나|큐 둘|메모.txt, queue.png|큐 셋|큐 넷|큐 다섯'", "rows keep the order they were sent in")
    # Many rows scroll inside the panel (at most 30% of the window height); at 640x440 the composer still fits
    wait("document.getElementById('queue-rows').clientHeight <= innerHeight * 0.3 + 1", "the rows take at most 30% of the window height")
    wait("(() => { const rows = [...document.querySelectorAll('#queue-rows .queue-row')];"
         " const files = rows[2].querySelector('.msg-files').getBoundingClientRect();"
         " return files.bottom <= rows[2].getBoundingClientRect().bottom && files.bottom <= rows[3].getBoundingClientRect().top; })()",
         "queued attachments fit their row without overlapping the next row")
    shot("queue")
    wd("POST", f"/session/{sid}/window/rect", {"width": 640, "height": 440})
    wait("(r => r.bottom <= innerHeight && r.top >= 0)(document.getElementById('composer').getBoundingClientRect()) && document.getElementById('input').getBoundingClientRect().bottom <= innerHeight"
         " && document.getElementById('queue-rows').scrollHeight > document.getElementById('queue-rows').clientHeight", "640x440 with six waiting: the composer fits and the rows scroll")
    shot("queue-narrow")
    wd("POST", f"/session/{sid}/window/rect", {"width": qwin["width"], "height": qwin["height"]})
    # Steer: the second row goes into the running reply now and leaves the queue
    js("document.querySelectorAll('#queue-rows .queue-row')[1].querySelector('.queue-steer').click()")
    wait("[...document.querySelectorAll('#entries .user')].some(u => u.textContent === '큐 둘') && document.querySelectorAll('#queue-rows .queue-row').length === 5", "Steer sends that message into the running reply now")
    # Trash: the first row is removed
    js("document.querySelectorAll('#queue-rows .queue-row')[0].querySelector('[aria-label=\"Delete queued message\"]').click()")
    wait("document.querySelectorAll('#queue-rows .queue-row').length === 4 && ![...document.querySelectorAll('#queue-rows .queue-text')].some(x => x.textContent === '큐 하나')", "the trash button removes one message")
    # Edit on the attachment row: it leaves the queue, and its text and file come back into the composer
    wait("(() => { if (document.getElementById('menu').hidden) document.querySelectorAll('#queue-rows .queue-row')[0].querySelector('.queue-more').click();"
         " return !document.getElementById('menu').hidden && [...document.querySelectorAll('#menu button')].map(b => b.textContent).join('|') === 'Edit|Copy'; })()",
         "the row menu offers Edit and Copy")
    menu_click("Edit")
    wait("document.querySelectorAll('#queue-rows .queue-row').length === 3 && document.querySelectorAll('.file-chip .fname')[0].textContent === '메모.txt' && document.getElementById('input').value === ''", "Edit takes the message out of the queue; its file goes back into the composer")
    js("window.__copied = null; navigator.clipboard.writeText = t => { window.__copied = t; return Promise.resolve(); }")
    js("document.querySelectorAll('#queue-rows .queue-row')[1].querySelector('.queue-more').click()")
    menu_click("Copy")
    wait("window.__copied === '큐 넷'", "Copy puts the message text on the clipboard")
    say("큐 첨부")
    wait("document.querySelectorAll('#queue-rows .queue-row').length === 4 && document.querySelectorAll('.file-chip').length === 0", "edited files are queued again")
    # Stop pauses the queue: the header says so and Resume sends the first message
    js("document.getElementById('send').click()")
    wait("document.getElementById('entries').textContent.includes('Stopped')", "Stop ends the reply")
    wait("!document.getElementById('queue-head').hidden && document.getElementById('queue-status').textContent === 'Queue paused · 4 waiting' && document.getElementById('queue-resume').textContent === 'Resume'", "a stopped reply pauses the queue; the header says so")
    shot("queue-paused")
    js("document.getElementById('queue-resume').click()")
    wait("document.getElementById('queue').hidden && ['큐 셋', '큐 넷', '큐 다섯'].every(t => [...document.querySelectorAll('#entries .user')].some(u => u.textContent === t))", "Resume sends the messages one after another until the queue is empty", 60)
    wait("document.querySelector('#entries .msg-image img').naturalWidth === 8 && document.querySelector('#entries .attach-card .fname').textContent === '메모.txt'", "queued attachments appear when sent")
    js("document.getElementById('new-chat').click()")
    js("[...document.querySelectorAll('#sessions .session')].find(n => n.dataset.id === arguments[0]).querySelector('.open').click()", queue_conv)
    wait("document.querySelector('#entries .msg-image img').naturalWidth === 8 && document.querySelector('#entries .attach-card .fname').textContent === '메모.txt'", "sent queued attachments remain after reopening")
    print("ok   queue checked")
    # Back in the fork the later Docs and tab checks were written for (its draft is typed there)
    js("[...document.querySelectorAll('#sessions .open')].find(b => b.textContent.includes('(fork) (fork)')).click()")
    wait("document.getElementById('title').textContent === '분기 원본 (fork) (fork)' && document.getElementById('input').value === ''", "back in the fork conversation after the queue checks")

    # Documents: sidebar tree, tabs in the right pane, wikilinks, graph, alternation with the side conversation,
    # usage screen, narrow window (fake_relay's vault copy)
    def tree(text, mods=None):
        # Folder contents are read asynchronously, so wait until the row is drawn before pressing it.
        # mods: a modifier object for a click (e.g. "{ctrlKey: true}"); a double click is sent as two clicks.
        found = f"[...document.querySelectorAll('#docs-tree .docs-node')].find(b=>b.querySelector('.docs-node-name').textContent==={json.dumps(text)})"
        end = time.time() + 20
        while time.time() < end and not js(f"return !!({found})"):
            time.sleep(.2)
        if mods:
            js(f"{found}.dispatchEvent(new MouseEvent('click', {{bubbles: true, cancelable: true, ...{mods}}}))")
        else:
            js(f"{found}.click()")

    def tree_enter(text, ctrl=False):
        found = f"[...document.querySelectorAll('#docs-tree .docs-node')].find(b=>b.querySelector('.docs-node-name').textContent==={json.dumps(text)})"
        end = time.time() + 20
        while time.time() < end and not js(f"return !!({found})"):
            time.sleep(.2)
        js(f"{found}.focus(); {found}.dispatchEvent(new KeyboardEvent('keydown', {{key: 'Enter', ctrlKey: {str(ctrl).lower()}, bubbles: true, cancelable: true}}))")
    pane_shown = "!document.getElementById('docs-pane').hidden"
    title = "(document.querySelector('#docs-note .docs-title') || {}).textContent"
    js("document.getElementById('docs-toggle').click()")
    wait(pane_shown + " && document.getElementById('docs-status').textContent.includes('Synced just now')", "docs pane open: status shown after fetching")
    wait("[...document.querySelectorAll('#docs-tree .docs-node-name')].map(x=>x.textContent).join().includes('In progress')"
         " && [...document.querySelectorAll('#docs-tree .docs-node-name')].some(x=>x.textContent==='10 System')", "tree: shortcuts and folders")
    shot("docs-home")
    tree("00 Home")
    tree("Airis")
    wait(f"{title} === 'Airis' && document.querySelectorAll('#docs-tabs .side-tab').length === 1", "open a note from the tree: one tab")
    wait("document.querySelector('#docs-note .docs-table table') && document.querySelector('#docs-note pre')", "doc: table and code block")
    wait("!document.getElementById('docs-note').textContent.includes('node_size') && !document.getElementById('docs-note').textContent.includes('parent:')", "doc: front matter hidden")
    wait("document.querySelector('#docs-note .docs-image img') && document.querySelector('#docs-note .docs-image img').src.startsWith('blob:')", "doc: image")
    doc_image = "document.querySelector('#docs-note .docs-image-open')"
    wait(doc_image + " && !" + doc_image + ".disabled", "document image button ready")
    js(doc_image + ".focus()")
    wd("POST", f"/session/{sid}/actions", {"actions": [{"type": "key", "id": "kb", "actions": [
        {"type": "keyDown", "value": "\ue007"}, {"type": "keyUp", "value": "\ue007"}]}]})
    wait("document.getElementById('quicklook').open && document.getElementById('quicklook-save').hidden", "side doc image opens with keyboard, no download")
    wait("document.getElementById('quicklook').getBoundingClientRect().top >= document.getElementById('titlebar').getBoundingClientRect().bottom", "quicklook below title bar")
    wd("POST", f"/session/{sid}/actions", {"actions": [{"type": "key", "id": "kb", "actions": [
        {"type": "keyDown", "value": "\ue00c"}, {"type": "keyUp", "value": "\ue00c"}]}]})
    wait("!document.getElementById('quicklook').open && document.activeElement === " + doc_image, "Escape restores document image focus")
    js("document.getElementById('tab-docs').click()")
    wait(doc_image + " && !" + doc_image + ".disabled", "full Docs image ready")
    js(doc_image + ".click()")
    wait("document.getElementById('quicklook').open", "full Docs image opens")
    js("document.getElementById('quicklook-backdrop').click()")
    wait("!document.getElementById('quicklook').open && document.activeElement === " + doc_image, "backdrop restores focus")
    js("document.getElementById('tab-chat').click()")
    wait(pane_shown + " && " + title + " === 'Airis'", "return to side docs")
    wait("document.querySelector('#docs-tree .docs-node.on .docs-node-name').textContent === 'Airis'", "tree: open note marked")
    js("[...document.querySelectorAll('#docs-note a.wiki')].find(a=>a.textContent==='없는 문서').click()")
    wait("document.getElementById('docs-msg').textContent.includes('find doc')", "doc: missing wikilink shows a message")
    js("[...document.querySelectorAll('#docs-note a.wiki')].find(a=>a.textContent==='보류 문서').click()")
    wait(f"{title} === '보류' && document.querySelectorAll('#docs-tabs .side-tab').length === 1", "doc: wikilink navigates in the current tab")
    wait("document.querySelector('#docs-note').textContent.includes('<img src=x onerror=alert(1)>') && document.querySelectorAll('#docs-note img').length === 0", "doc: HTML shown as text")
    js("document.getElementById('docs-back').click()")
    wait(f"{title} === 'Airis'", "doc: back")
    # Second tab from another folder; a note that is already open selects its tab
    tree("10 System")
    # The first note opened from the tree is the preview tab; a double click on it keeps it, so the next note gets its own tab
    js("document.querySelector('#docs-tabs .side-tab.preview').dispatchEvent(new MouseEvent('dblclick', {bubbles: true}))")
    wait("!document.querySelector('#docs-tabs .side-tab.preview')", "double click on the preview tab pins it")
    tree("진입점")
    wait(f"{title} === '진입점' && document.querySelectorAll('#docs-tabs .side-tab').length === 2", "second tab")
    wait("JSON.parse(localStorage.getItem('airis.docs')).folders.includes('10 System')", "tree: expanded state saved")
    tree("Airis")
    wait(f"{title} === 'Airis' && document.querySelectorAll('#docs-tabs .side-tab').length === 2", "an already open doc selects its tab")
    shot("docs-tabs")
    js("document.getElementById('docs-graph-btn').click()")
    wait("!document.getElementById('docs-graph-wrap').hidden && document.getElementById('docs-canvas').width > 0", "doc: graph drawn")
    shot("docs-graph")
    # After opening the graph, resizing the window must make the canvas follow the new size.
    fits = ("Math.abs(document.getElementById('docs-canvas').getBoundingClientRect().width"
            " - document.getElementById('docs-graph-wrap').getBoundingClientRect().width) < 2"
            " && Math.abs(document.getElementById('docs-canvas').getBoundingClientRect().height"
            " - document.getElementById('docs-graph-wrap').getBoundingClientRect().height) < 2")
    wd("POST", f"/session/{sid}/window/rect", {"width": 1500, "height": 950})
    wait(fits, "doc: graph grows with a larger window")
    shot("docs-graph-wide")
    wd("POST", f"/session/{sid}/window/rect", {"width": 1100, "height": 760})
    wait(fits, "doc: graph shrinks with a smaller window")
    js("document.getElementById('docs-graph-btn').click()")
    wait(f"{title} === 'Airis' && document.getElementById('docs-graph-wrap').hidden", "back to the doc from the graph")
    # Closing a tab selects the next one; + brings the tree forward
    js("[...document.querySelectorAll('#docs-tabs .side-tab')].find(t=>t.textContent.includes('진입점')).querySelector('.side-tab-x').click()")
    wait("document.querySelectorAll('#docs-tabs .side-tab').length === 1 && document.querySelector('#docs-tabs .side-tab.on').textContent.includes('Airis')", "close tab: selects the remaining tab")
    js("document.getElementById('docs-new').click()")
    wait("document.activeElement && document.activeElement.id === 'docs-tree' && !document.getElementById('docs-picker').hidden && document.getElementById('docs-note').hidden", "+ in the Chat tab: the tree shows in the pane and takes focus")
    shot("pane-picker")
    # Esc returns from the picker to the open doc; the pane stays open
    js("document.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true, cancelable: true}))")
    wait(f"{title} === 'Airis' && document.getElementById('docs-picker').hidden && !document.getElementById('docs-note').hidden && !document.getElementById('docs-pane').hidden", "Esc: the open doc comes back and the pane stays open")
    wait("!document.querySelector('#sidebar #docs-section') && document.querySelector('#docs-picker #docs-section') && document.getElementById('docs-fold').disabled", "Chat tab: the tree is in the pane, not the sidebar; the fold is not offered")
    # Preview tabs: a single click shows a note in the preview tab (italic) and replaces it; a double click keeps it
    tree("보류")
    wait("document.querySelectorAll('#docs-tabs .side-tab').length === 2 && document.querySelector('#docs-tabs .side-tab.preview .side-tab-name').textContent === '보류'", "a single click shows the note in the preview tab")
    wait("getComputedStyle(document.querySelector('#docs-tabs .side-tab.preview .side-tab-name')).fontStyle === 'italic'", "the preview tab's title is italic")
    tree("진입점")
    wait("document.querySelectorAll('#docs-tabs .side-tab').length === 2 && document.querySelector('#docs-tabs .side-tab.preview .side-tab-name').textContent === '진입점'", "another single click replaces the preview tab's note")
    js("document.querySelector('#docs-tabs .side-tab.preview').dispatchEvent(new MouseEvent('dblclick', {bubbles: true}))")
    wait("!document.querySelector('#docs-tabs .side-tab.preview')", "double click on the preview tab keeps it")
    tree("40 Roadmap")
    tree("계획", "{ctrlKey: true}")
    wait("!document.querySelector('#docs-tabs .side-tab.preview') && [...document.querySelectorAll('#docs-tabs .side-tab')].some(t => t.textContent.includes('계획'))", "Ctrl+click keeps the note in a pinned tab")
    tree_enter("도형")
    wait("document.querySelector('#docs-tabs .side-tab.preview .side-tab-name').textContent === '도형'", "Enter opens the note in the preview tab")
    tree_enter("보류", ctrl=True)
    wait("[...document.querySelectorAll('#docs-tabs .side-tab')].some(t => t.textContent.includes('보류') && !t.classList.contains('preview')) && document.querySelector('#docs-tabs .side-tab.preview .side-tab-name').textContent === '도형'", "Ctrl+Enter keeps the note in a pinned tab; the preview tab stays")
    wait("JSON.parse(localStorage.getItem('airis.docs')).tabs.some(t => t.preview === true && t.path.endsWith('도형.md'))", "the preview tab is saved")
    # Mermaid: the diagram library loads only when a document with a diagram is shown; then the flowchart is drawn as an svg
    tree("도형")
    wait("document.querySelector('#docs-note .docs-diagram-view.drawn svg') && document.querySelector('#docs-note .docs-diagram-view.drawn svg').textContent.includes('오케스트레이터')", "mermaid: the flowchart with Korean labels is drawn as an svg under the real CSP", 40)
    wait("document.querySelector('#docs-note .docs-diagram-view.bad') && [...document.querySelectorAll('#docs-note .docs-diagram-source')].some(d => d.open)", "mermaid: a broken diagram shows its message and its code", 40)
    wait("[...document.querySelectorAll('#docs-note .docs-diagram-source pre')].some(p => p.textContent.includes('flowchart TD'))", "mermaid: the source stays copyable")
    wait("(v => v.getBoundingClientRect().width > 0 && document.querySelector('#docs-note .docs-diagram-view.drawn svg').getBoundingClientRect().width <= v.getBoundingClientRect().width + 1)(document.querySelector('#docs-note .docs-diagram-view.drawn'))", "mermaid: the svg fits the text column")
    shot("docs-mermaid")
    # Selected text in a document: the app's own menu (Copy, Add to chat), and the selection is kept
    select_doc = """
const p = [...document.querySelectorAll('#docs-note p')].find(x => x.textContent.includes(arguments[0]));
const range = document.createRange(); range.selectNodeContents(p);
const sel = window.getSelection(); sel.removeAllRanges(); sel.addRange(range);
"""
    js(select_doc, "흐름도는 그림으로 보인다.")
    js(CONTEXT_AT_SELECTION)
    wait(MENU_LABELS, "right-click on selected text in a document: the app's menu with Copy and Add to chat")
    js("window.__copied = null; navigator.clipboard.writeText = (t) => { window.__copied = t; return Promise.resolve(); }")
    menu_click("Copy")
    wait("window.__copied === '흐름도는 그림으로 보인다.' && window.getSelection().toString() === '흐름도는 그림으로 보인다.'", "Copy puts the selected text on the clipboard and keeps the selection")
    js(select_doc, "흐름도는 그림으로 보인다.")
    js(CONTEXT_AT_SELECTION)
    menu_click("Add to chat")
    wait("document.querySelector('#quotes .quote-source') && document.querySelector('#quotes .quote-source').textContent === '\u2014 도형' && document.getElementById('docs-msg').textContent === 'Added to chat' && !document.getElementById('docs-msg').classList.contains('bad')", "Add to chat in a document: a quote chip with the document's title, confirmed in the pane bar")
    js(select_doc, "흐름도는 그림으로 보인다.")
    js(CONTEXT_AT_SELECTION)
    js("document.dispatchEvent(new KeyboardEvent('keydown', {key: 'Escape', bubbles: true, cancelable: true}))")
    wait("document.getElementById('menu').hidden", "the menu closes with Esc")
    js(select_doc, "흐름도는 그림으로 보인다.")
    js(CONTEXT_AT_SELECTION)
    js("document.getElementById('scroll').dispatchEvent(new Event('scroll'))")
    wait("document.getElementById('menu').hidden", "the menu closes on scroll")
    js(select_doc, "흐름도는 그림으로 보인다.")
    js(CONTEXT_AT_SELECTION)
    js("document.body.dispatchEvent(new MouseEvent('mousedown', {bubbles: true}))")
    wait("document.getElementById('menu').hidden", "the menu closes on an outside press")
    js("[...document.querySelectorAll('#quotes .quote-x')].forEach(x => x.click())")
    # Back to the one tab the steps below expect: the extra tabs of the preview checks are closed
    js("[...document.querySelectorAll('#docs-tabs .side-tab')].filter(t => !t.textContent.includes('Airis')).forEach(t => t.querySelector('.side-tab-x').click())")
    wait("document.querySelectorAll('#docs-tabs .side-tab').length === 1 && document.querySelector('#docs-tabs .side-tab').textContent.includes('Airis')", "preview checks: only the Airis tab is left")
    js("document.getElementById('docs-pane-close').click()")
    wait("document.getElementById('docs-pane').hidden && !document.getElementById('scroll').hidden", "close: conversation view stays")
    js("document.getElementById('docs-toggle').click()")
    wait(pane_shown + " && document.querySelectorAll('#docs-tabs .side-tab').length === 1", "reopening keeps the tabs")
    # The side conversation and the document pane share the right-hand place
    js("document.getElementById('side-new').click()")
    wait("!document.getElementById('side').hidden && document.getElementById('docs-pane').hidden", "opening side chat hides the docs pane")
    key("Backslash", ctrlKey=True)
    wait(pane_shown + " && document.getElementById('side').hidden", "Ctrl+\\ opens the docs pane and hides side chat")
    shot("docs-ctrl")
    key("Backslash", ctrlKey=True)
    wait("document.getElementById('docs-pane').hidden && !document.getElementById('side').hidden", "Ctrl+\\ again: side chat returns")
    js("document.getElementById('side-close').click()")
    wait("document.getElementById('side').hidden", "close side chat pane")
    js("document.getElementById('docs-toggle').click()")
    wait(pane_shown, "reopen docs pane")
    # Usage screen hides the document pane
    js("document.getElementById('open-usage').click()")
    wait("document.getElementById('docs-pane').hidden && !document.getElementById('usage').hidden", "usage screen hides the docs pane")
    js("document.getElementById('open-usage').click()")
    wait(pane_shown + " && document.querySelectorAll('#docs-tabs .side-tab').length === 1", "back from usage: docs pane shows again")
    # Usage: each reset line shows the clock time (the date when it is not today) and the time left, and counts down
    js("document.getElementById('open-usage').click()")
    reset_re = "/^Resets (\\d\\d:\\d\\d|[A-Z][a-z]{2} \\d+ at \\d\\d:\\d\\d) \u00B7 in (<1m|\\d+m|\\d+h \\d+m|\\d+d( \\d+h)?)$/"
    wait(f"[...document.querySelectorAll('#usage-body .usage-reset')].length === 2 &&[...document.querySelectorAll('#usage-body .usage-reset')].every(x => {reset_re}.test(x.textContent))",
         "usage: each reset line has the clock time and the time left")
    wait("[...document.querySelectorAll('#usage-body .usage-label span:first-child')].map(x => x.textContent).join('|').includes('5-hour')", "usage: limit names in English")
    shot("usage-resets")
    js("[...document.querySelectorAll('#usage-body .usage-reset[data-resets-at]')].forEach(x => x.dataset.resetsAt = String(Date.now() + 3600000))")
    wait("[...document.querySelectorAll('#usage-body .usage-reset')].some(x => /in (1h 0m|59m)$/.test(x.textContent))",
         "usage: the time left counts down while the screen is open", 25)
    js("document.getElementById('open-usage').click()")
    wait("document.getElementById('usage').hidden", "usage: closes again")
    # Narrow window: the pane overlays the conversation and can be closed
    wd("POST", f"/session/{sid}/window/rect", {"width": 800, "height": 760})
    wait("getComputedStyle(document.getElementById('docs-pane')).position === 'fixed' && document.getElementById('docs-pane').getBoundingClientRect().right <= innerWidth", "narrow window: docs pane overlays the chat")
    shot("docs-narrow")
    js("document.getElementById('docs-pane-close').click()")
    wait("document.getElementById('docs-pane').hidden", "narrow window: docs pane can be closed")
    wd("POST", f"/session/{sid}/window/rect", {"width": 1100, "height": 760})
    wait("getComputedStyle(document.getElementById('docs-pane')).position === 'relative'", "back to a wide window: side by side")
    js("document.getElementById('docs-toggle').click()")
    wait(pane_shown, "reopen docs pane")

    # Top tabs: Chat (the default) and Docs. Switching keeps the chat state and the docs pane's own state.
    tab_state = "[document.getElementById('tab-chat'), document.getElementById('tab-docs'), document.getElementById('tab-agents'), document.getElementById('tab-dashboard')].map(b => b.getAttribute('aria-selected')).join()"
    wait(tab_state + " === 'true,false,false,false' && document.documentElement.dataset.tab === 'chat' && document.getElementById('tab-chat').tabIndex === 0"
         " && document.getElementById('tab-docs').tabIndex === -1", "tabs: Chat is selected by default, and Tab reaches it")
    js("const i = document.getElementById('input'); i.value = '보내지 않은 글'; i.dispatchEvent(new Event('input', {bubbles: true}))")
    js(UPLOAD, [["메모.txt", list(b"memo")]])
    wait("document.querySelectorAll('.file-chip .fsize').length === 1 && document.querySelector('.file-chip .fname').textContent === '메모.txt'",
         "tabs: a draft attachment is waiting in the compose box", 30)
    # Arrow keys move between the tabs and select the one reached
    js("document.getElementById('tab-chat').focus(); document.getElementById('tab-chat').dispatchEvent(new KeyboardEvent('keydown', {key: 'ArrowRight', bubbles: true, cancelable: true}))")
    wait("document.documentElement.dataset.tab === 'docs' && document.activeElement.id === 'tab-docs'", "tabs: ArrowRight selects Docs and moves focus")
    js("document.getElementById('tab-docs').dispatchEvent(new KeyboardEvent('keydown', {key: 'ArrowLeft', bubbles: true, cancelable: true}))")
    wait("document.documentElement.dataset.tab === 'chat' && document.activeElement.id === 'tab-chat'", "tabs: ArrowLeft goes back to Chat")
    # The chat-side docs pane is closed first: opening documents in Docs must not reopen it
    js("document.getElementById('docs-pane-close').click()")
    wait("document.getElementById('docs-pane').hidden && JSON.parse(localStorage.getItem('airis.docs')).open === false", "tabs: chat-side docs pane closed")
    js("document.getElementById('tab-docs').click()")
    wait("document.documentElement.dataset.tab === 'docs' && " + tab_state + " === 'false,true,false,false'", "tabs: Docs shows the documents")
    wait("document.getElementById('main').offsetParent === null && document.getElementById('new-chat').offsetParent === null"
         " && document.getElementById('sessions').offsetParent === null && document.getElementById('side').hidden", "tabs: conversation, list and side chat are not shown")
    wait("(p => Math.abs(p.getBoundingClientRect().right - innerWidth) < 1 && Math.abs(p.getBoundingClientRect().left - document.getElementById('sidebar').getBoundingClientRect().right) < 1"
         " && getComputedStyle(p).position === 'relative')(document.getElementById('docs-pane'))", "tabs: document pane fills the window beside the tree")
    wait("document.getElementById('docs-section').getBoundingClientRect().height > innerHeight * 0.6 && getComputedStyle(document.getElementById('docs-pane-close')).display === 'none'",
         "tabs: tree takes the sidebar height; the pane's Close is not offered")
    tree("Airis")
    wait(f"{title} === 'Airis' && !document.getElementById('docs-note').hidden", "tabs: a doc opens from the tree in Docs")
    wait("JSON.parse(localStorage.getItem('airis.docs')).open === false", "tabs: opening a doc in Docs does not open the chat-side pane")
    wd("POST", f"/session/{sid}/window/rect", {"width": 1500, "height": 950})
    wait("innerWidth >= 1400 && Math.abs(document.getElementById('sidebar').getBoundingClientRect().width - innerWidth * 0.2) < 1",
         "wide Docs: tree takes 20% of the window")
    shot("tab-docs")
    js("[...document.querySelectorAll('#docs-note a.wiki')].find(a=>a.textContent==='보류 문서').click()")
    wait(f"{title} === '보류' && document.querySelector('#docs-tabs .side-tab.preview')", "tabs: a wikilink from a pinned tab opens the note in the preview tab")
    js("[...document.querySelectorAll('#docs-tabs .side-tab')].find(t => t.textContent.includes('Airis')).click()")
    wait(f"{title} === 'Airis'", "tabs: the pinned tab is unchanged and selectable")
    js("document.getElementById('docs-graph-btn').click()")
    wait("!document.getElementById('docs-graph-wrap').hidden && document.getElementById('docs-canvas').width > 0"
         " && document.getElementById('docs-graph-wrap').getBoundingClientRect().width > 600", "tabs: graph opens in Docs")
    js("document.getElementById('docs-graph-btn').click()")
    wait(f"{title} === 'Airis' && document.getElementById('docs-graph-wrap').hidden", "tabs: back from the graph")
    # Chat keys and paste do nothing in Docs: no attachment appears, Ctrl+\ does not hide the pane
    js(paste, list(png_bytes()), False)
    time.sleep(1)
    wait("document.querySelectorAll('.file-chip').length === 1", "tabs: a pasted picture is not attached in Docs")
    key("Backslash", ctrlKey=True)
    wait("document.documentElement.dataset.tab === 'docs' && !document.getElementById('docs-pane').hidden && JSON.parse(localStorage.getItem('airis.docs')).open === false",
         "tabs: Ctrl+\\ does nothing in Docs")
    # Back in Chat: the draft and the attachment are kept, the scroll position too, and the closed pane stays closed
    js("document.getElementById('tab-chat').click()")
    wait(tab_state + " === 'true,false,false,false' && document.getElementById('input').value === '보내지 않은 글' && document.querySelectorAll('.file-chip .fsize').length === 1"
         " && document.getElementById('docs-pane').hidden", "tabs: Chat keeps the draft text and the attachment")
    wait("Math.abs(document.getElementById('sidebar').getBoundingClientRect().width - 250) < 1", "wide Chat: sidebar keeps its original width")
    wd("POST", f"/session/{sid}/window/rect", {"width": 1100, "height": 760})
    shot("tab-chat")
    js("window.__pad = document.createElement('div'); __pad.style.height = '3000px'; document.getElementById('chat').append(__pad);"
       "document.getElementById('scroll').scrollTop = 400")
    wait("document.getElementById('scroll').scrollTop === 400", "tabs: the conversation can scroll")
    js("document.getElementById('tab-docs').click()")
    js("document.getElementById('tab-chat').click()")
    wait("document.getElementById('scroll').scrollTop === 400", "tabs: Chat keeps its scroll position")
    js("__pad.remove()")
    # Reopening the chat-side pane from Chat, then Usage from Docs (brings Chat back and shows usage)
    js("document.getElementById('docs-toggle').click()")
    wait(pane_shown + " && JSON.parse(localStorage.getItem('airis.docs')).open === true", "chat-side docs pane opens again")
    js("document.getElementById('tab-docs').click()")
    wait("document.documentElement.dataset.tab === 'docs' && " + pane_shown, "Docs shows the pane with the chat-side pane open too")
    js("document.getElementById('open-usage').click()")
    wait("document.documentElement.dataset.tab === 'chat' && !document.getElementById('usage').hidden && document.getElementById('docs-pane').hidden",
         "tabs: Usage from Docs brings Chat back and shows the usage screen")
    js("document.getElementById('open-usage').click()")
    wait("document.getElementById('usage').hidden && !document.getElementById('scroll').hidden && " + pane_shown, "tabs: Usage closes again, the pane is back")
    # Closing every doc tab shows the placeholder; a doc is opened again from the tree
    js("document.getElementById('tab-docs').click()")
    js("[...document.querySelectorAll('#docs-tabs .side-tab-x')].forEach(x => x.click())")
    wait("document.getElementById('docs-placeholder').textContent === 'Pick a doc.' && !document.getElementById('docs-placeholder').hidden", "tabs: no doc open shows 'Pick a doc.'")
    shot("tab-docs-empty")
    tree("Airis")
    wait(f"{title} === 'Airis'", "tabs: a doc opens again")
    # Narrow window (the smallest size): the Docs tab stays usable
    wd("POST", f"/session/{sid}/window/rect", {"width": 640, "height": 440})
    wait("(p => { const r = p.getBoundingClientRect(); return r.left >= 249 && r.right <= innerWidth + 0.5 && r.width >= 300; })(document.getElementById('docs-pane'))",
         "narrow 640: Docs pane fits beside the tree", 20)
    wait("(n => { const r = n.getBoundingClientRect(); return r.width >= 300 && r.right <= innerWidth + 0.5 && r.bottom <= innerHeight + 0.5; })(document.getElementById('docs-note'))",
         "narrow 640: the note is readable")
    wait("document.getElementById('docs-tree').getBoundingClientRect().width >= 200 && document.getElementById('docs-graph-btn').getBoundingClientRect().right <= innerWidth",
         "narrow 640: tree and Graph button fit")
    wait("Math.abs(document.getElementById('sidebar').getBoundingClientRect().width - 250) < 1", "narrow Docs: tree keeps its 250px minimum")
    shot("tab-docs-narrow")
    wd("POST", f"/session/{sid}/window/rect", {"width": win["width"], "height": win["height"]})
    # Ctrl+N from Docs: Chat comes back with a new chat; the draft of the other conversation is still there
    js("document.getElementById('tab-docs').click()")
    key("KeyN", key="ㅜ", ctrlKey=True)
    wait(tab_state + " === 'true,false,false,false' && document.getElementById('title').textContent === 'New chat' && document.getElementById('input').value === ''",
         "tabs: Ctrl+N from Docs brings Chat back to a new chat")
    js("[...document.querySelectorAll('#sessions .open')].find(b => b.textContent.includes('(fork) (fork)')).click()")
    wait("document.getElementById('input').value === '보내지 않은 글' && document.querySelectorAll('.file-chip .fsize').length === 1",
         "tabs: the draft of the other conversation comes back")
    # A reply that is running keeps running in Docs: Esc and Ctrl+. are ignored there, and Esc in Chat stops it
    js("document.getElementById('new-chat').click()")
    say("느리게 해줘")
    wait("document.getElementById('send').classList.contains('stop')", "tabs: a reply is running")
    js("document.getElementById('tab-docs').click()")
    key("Escape", key="Escape")
    key("Period", ctrlKey=True)
    time.sleep(1)
    js("document.getElementById('tab-chat').click()")
    wait("document.getElementById('send').classList.contains('stop')", "tabs: Esc and Ctrl+. in Docs did not stop the reply")
    key("Escape", key="Escape")
    wait("document.getElementById('entries').textContent.includes('Stopped') && !document.getElementById('send').classList.contains('stop')", "tabs: Esc in Chat stops it")
    # Restart: the tab last shown is remembered (a new app process with the same settings and storage)
    def restart():
        global sid
        wd("DELETE", f"/session/{sid}")
        wait_app_exit()
        sid = wd("POST", "/session", {"capabilities": {"alwaysMatch": {
            "webkitgtk:browserOptions": {"binary": str(APP), "args": ["--automation"]}}}})["sessionId"]
        wait("document.getElementById('conn').textContent.includes('Connected')", "restarted: connected", 30)
    js("document.getElementById('tab-docs').click()")
    restart()
    wait("document.documentElement.dataset.tab === 'docs' && " + tab_state + " === 'false,true,false,false'", "restart: the Docs tab is remembered")
    js("document.getElementById('tab-chat').click()")
    restart()
    wait("document.documentElement.dataset.tab === 'chat' && " + tab_state + " === 'true,false,false,false'", "restart: the Chat tab is remembered")
    # The pane was open before the restart, so it is still open (pressing Docs would close it)
    wait(pane_shown + " && JSON.parse(localStorage.getItem('airis.docs')).open === true", "restart: chat-side docs pane still open")
    shot("tab-chat-docs-pane")

    relay.kill(); relay.wait()
    wait("document.getElementById('conn').textContent.includes('Reconnecting')", "shown when the server dies")
    js("document.getElementById('docs-refresh').click()")
    wait("document.getElementById('docs-status').textContent.includes('Offline, showing saved docs')"
         " && [...document.querySelectorAll('#docs-tree .docs-node-name')].some(x=>x.textContent==='10 System')"
         " && document.querySelectorAll('#docs-tabs .side-tab').length === 1", "doc: saved copy shown when disconnected")
    shot("docs-offline")
    relay = subprocess.Popen([sys.executable, str(ROOT / "tools/fake_relay.py"), "--port", server.rsplit(":", 1)[1]],
                             stdout=subprocess.PIPE, text=True)
    relay.stdout.readline()
    wait("document.getElementById('conn').textContent.includes('Connected') && !document.querySelector('#sessions .session')", "reconnected and the list reloaded", 45)
    js("document.getElementById('docs-refresh').click()")
    wait("document.getElementById('docs-status').textContent.includes('Synced just now')", "fetched again after reconnecting")
    csp = js("try { eval('1'); return 'eval-allowed' } catch (e) { return 'blocked' }")
    print("CSP eval:", csp)
    # Live refresh: with the docs pane open and the window in front, the app picks up an edit in the vault by itself
    # (quiet syncs every 5 s). Only the changed file is downloaded: the saved copy of an unchanged file keeps its time.
    # Nothing is redrawn while text is selected in a doc; the redraw comes once the selection is gone.
    def check(ok, what):
        if not ok:
            shot("failed")
            raise SystemExit(f"FAIL {what}")
        print("ok  ", what)

    saved_docs = os.path.join(home, "data", "dev.airis.desktop", "docs")
    def saved_mtime(rel):
        return os.stat(os.path.join(saved_docs, *rel.split("/"))).st_mtime_ns

    def edit_vault(rel, text):
        with open(os.path.join(VAULT, *rel.split("/")), "a", encoding="utf-8") as f:
            f.write(text)

    airis = "00 Home/Airis.md"
    other = "10 System/진행 중/작업.md"  # not edited: must not be downloaded again
    js("[...document.querySelectorAll('#docs-tabs .side-tab')].find(t => t.textContent.includes('Airis')).click()")
    wait(f"{title} === 'Airis' && !document.getElementById('docs-note').hidden && {pane_shown}", "live: the Airis note is open in the pane")
    other_before = saved_mtime(other)
    edit_vault(airis, "\n\n" + "\n\n".join(f"여러 줄 {i}" for i in range(1, 41)) + "\n\n실시간 갱신 하나\n")
    wait("document.getElementById('docs-note').textContent.includes('실시간 갱신 하나')", "live: an edit in the vault shows without a click", 15)
    check(saved_mtime(other) == other_before, "live: a file that did not change is not downloaded again")
    with open(os.path.join(saved_docs, *airis.split("/")), encoding="utf-8") as f:
        check("실시간 갱신 하나" in f.read(), "live: the saved copy has the changed file")
    # The note keeps its scroll position, the tab and the expanded folder
    scrollable = js("const n = document.getElementById('docs-note'); return n.scrollHeight > n.clientHeight + 300")
    check(scrollable, "live: the note is long enough to scroll")
    js("document.getElementById('docs-note').scrollTop = 200")
    edit_vault(airis, "\n\n실시간 갱신 둘\n")
    # Text selected in the note (the title): the redraw waits for the selection to go
    js("const r = document.createRange(); r.selectNodeContents(document.querySelector('#docs-note .docs-title')); const s = getSelection(); s.removeAllRanges(); s.addRange(r)")
    time.sleep(12)
    check(js("return !document.getElementById('docs-note').textContent.includes('실시간 갱신 둘') && getSelection().toString() === 'Airis'"),
          "live: no redraw while text is selected in the doc")
    check(js("return document.getElementById('docs-note').scrollTop === 200"), "live: the scroll position is kept while waiting")
    js("getSelection().removeAllRanges()")
    wait("document.getElementById('docs-note').textContent.includes('실시간 갱신 둘')", "live: the waiting change is drawn once the selection is gone", 15)
    check(js("return document.getElementById('docs-note').scrollTop === 200"), "live: the scroll position is kept after the redraw")
    check(js("return document.querySelectorAll('#docs-tabs .side-tab').length === 1 && document.querySelector('#docs-tabs .side-tab').textContent.includes('Airis')"),
          "live: the tabs are kept")
    check(js("const r = [...document.querySelectorAll('#docs-tree .docs-node')].find(b => b.querySelector('.docs-node-name').textContent === '10 System'); return !!r && r.getAttribute('aria-expanded') === 'true'"),
          "live: the expanded folder is kept")
    check(saved_mtime(other) == other_before, "live: the unchanged file is still not downloaded again")
    print("ok   live refresh checked")
    # ---- Agents tab: the board of delegate jobs (by folder) and of conversations' sub-agents. Asks the relay every 3 s while on screen.
    def hits():
        with urllib.request.urlopen(server + "/__fake/agents-hits", timeout=10) as r:
            return json.load(r)["count"]

    CARD = "const card = n => [...document.querySelectorAll('#agents-projects .ag-card')].find(c => c.querySelector('.ag-name').textContent === n);"
    LEADS = "[...document.querySelectorAll('#agents-projects .ag-lead .ag-name')].map(n => n.textContent)"
    # A conversation with sub-agents. A finished sub-agent shows Done in the Sub-agents dialog, not the step it last reported.
    js("document.getElementById('new-chat').click()")
    say("에이전트 돌려")
    wait("document.getElementById('agents-line').textContent.includes('sub-agents running')", "agents: a conversation with sub-agents runs")
    wait("!document.getElementById('agents-line').hidden && document.getElementById('agents-line').textContent.includes('5 sub-agents') && !document.getElementById('agents-line').textContent.includes('running')", "agents: the sub-agents finish")
    js("document.getElementById('agents-line').click()")
    wait("document.querySelector('#agents-body [data-id=a4] .sub').textContent.startsWith('Done · ')"
         " && document.querySelector('#agents-body [data-id=a1] .sub').textContent.startsWith('Done · ')", "sub-agents dialog: a finished agent shows Done, not its last step")
    js("document.getElementById('agents-close').click()")
    wait("!document.getElementById('agents-dialog').open", "agents: dialog closed")
    wait("document.getElementById('delegate-jobs').hidden", "Chat has no delegate line while inactive")
    delegate_active(True)
    wait("!document.getElementById('delegate-jobs').hidden && document.getElementById('delegate-line').textContent.includes('agents running · 1 queued')", "Chat: delegate jobs appear live")
    js("document.getElementById('delegate-line').click()")
    wait("!document.getElementById('delegate-detail').hidden && document.getElementById('delegate-rows').textContent.includes('parse-testscodex · Queued') && document.getElementById('delegate-rows').textContent.includes('api-contractclaude · Running')", "Chat: delegate details show global jobs")
    shot("chat-delegate-jobs")
    js("const i = document.getElementById('input'); i.value = '/'; i.dispatchEvent(new Event('input', { bubbles: true }));")
    wait("!document.getElementById('slash-menu').hidden && document.getElementById('delegate-detail').getBoundingClientRect().bottom <= document.getElementById('slash-menu').getBoundingClientRect().top", "Chat: slash autocomplete does not overlap delegate details")
    js("const i = document.getElementById('input'); i.value = ''; i.dispatchEvent(new Event('input', { bubbles: true }));")
    delegate_active(False)
    wait("document.getElementById('delegate-jobs').hidden", "Chat: line disappears without changing tabs")
    delegate_active(True)
    wait("!document.getElementById('delegate-jobs').hidden", "Chat: new active jobs appear")
    js("document.getElementById('delegate-line').click(); document.getElementById('delegate-open').click()")
    wait("document.documentElement.dataset.tab === 'agents' && document.getElementById('tab-agents').getAttribute('aria-selected') === 'true'"
         " && !document.getElementById('agents-screen').hidden && getComputedStyle(document.getElementById('main')).display === 'none'", "Agents: the tab shows the board and hides the chat")
    wait(LEADS + ".length === 4 && ['work/Relay', 'work/Airis', 'No folder', '에이전트 돌려'].every(n => " + LEADS + ".includes(n))",
         "board: a column per project (two folders, no folder, the conversation)")
    wait("(r => r.dataset.tone === 'running' && r.querySelector('.ag-name').textContent === 'Airis agents' && r.querySelector('.ag-task').textContent.startsWith('4 projects · '))"
         "(document.querySelector('#agents-root .ag-card'))", "board: the root card summarises the projects")
    wait("(() => { " + CARD + " return [['api-contract', 'rgb(59, 130, 246)'], ['lint', 'rgb(34, 197, 94)'], ['flaky-sync', 'rgb(239, 68, 68)'], ['parse-tests', 'rgb(107, 114, 128)']]"
         ".every(([n, v]) => card(n) && getComputedStyle(card(n), '::before').backgroundColor === v); })()", "board: stripes are blue, green, red and grey by state")
    wait("(() => { " + CARD + " const s = n => card(n) && card(n).querySelector('.ag-state').textContent;"
         " return /^Running · \\d\\d:\\d\\d$/.test(s('api-contract')) && /^Queued · /.test(s('parse-tests')) && /^Held · /.test(s('review-docs'))"
         " && /^Failed · /.test(s('flaky-sync')) && /^Done · /.test(s('lint')) && /^Blocked · /.test(s('release-notes'))"
         " && /^Cancelled · /.test(s('old-cancel')) && /^Dropped · /.test(s('misc-check')); })()", "board: every state has its word and mm:ss")
    wait("(() => { " + CARD + " return card('parse-tests').querySelector('.ag-task').textContent === 'After 3f1c9a0e · Depth 1'"
         " && card('release-notes').parentElement.style.paddingLeft === '28px' && card('lint').parentElement.style.paddingLeft === '0px'"
         " && card('api-contract').querySelector('.ag-task').textContent === 'No dependencies'; })()", "board: dependencies as text, depth indents the card")
    wait("getComputedStyle(document.querySelector('#agents-projects .ag-workers')).gridTemplateColumns.split(' ').length === 2", "board: workers are in two columns")
    wait("(() => { " + CARD + " return card('Read docs').parentElement.style.paddingLeft === '14px' && card('Summarise the docs').parentElement.style.paddingLeft === '28px'"
         " && card('Summarise the docs').querySelector('.ag-task').textContent === 'Delegated by Read docs'"
         " && card('Research').querySelector('.ag-state').textContent.startsWith('Done · ') && card('Lint').querySelector('.ag-task').textContent === 'Delegated by 에이전트 돌려'; })()",
         "board: a conversation's sub-agents are indented by depth, and a finished one shows no old step")
    # One elbow per project, each from the root card's bottom centre to its lead card's top centre (measured on the drawn board)
    wait("(() => { const o = document.getElementById('agents-board').getBoundingClientRect(); const rr = document.querySelector('#agents-root .ag-card').getBoundingClientRect();"
         " const fx = rr.left - o.left + rr.width / 2, fy = rr.bottom - o.top; const leads = [...document.querySelectorAll('#agents-projects .ag-lead')];"
         " const paths = [...document.querySelectorAll('#agents-lines path')];"
         " return paths.length === leads.length && leads.every((l, i) => { const r = l.getBoundingClientRect(); const x = r.left - o.left + r.width / 2, y = r.top - o.top;"
         " const n = paths[i].getAttribute('d').match(/-?[0-9.]+/g).map(Number); const end = n.length === 5 ? [n[3], n[4]] : [n[0], n[2]];"
         " return Math.abs(n[0] - fx) < 1 && Math.abs(n[1] - fy) < 1 && Math.abs(end[0] - x) < 1 && Math.abs(end[1] - y) < 1; }); })()",
         "board: one elbow line per project, from the root card to its lead")
    wait("(c => { const r = c.getBoundingClientRect(); const el = document.getElementById('agents-scroll'); const s = el.getBoundingClientRect(); return Math.abs((r.left + r.width / 2) - (s.left + el.clientWidth / 2)) < 2; })"
         "(document.querySelector('#agents-root .ag-card'))", "board: the root card is centred on the visible board")
    shot("agents-board")
    # The board refreshes by itself: tabs-board finishes six seconds after the first ask, and nothing else changes it
    wait("(() => { " + CARD + " return card('tabs-board') && card('tabs-board').dataset.tone === 'done' && card('tabs-board').querySelector('.ag-state').textContent.startsWith('Done · '); })()",
         "board: refreshes by itself (tabs-board finishes)", 30)
    # The clock of a running job moves every second
    clock = "[...document.querySelectorAll('#agents-projects .ag-card .ag-state')].find(s => s.textContent.startsWith('Running')).textContent"
    first = js("return " + clock)
    time.sleep(2.2)
    second = js("return " + clock)
    check(first.startswith("Running · ") and first != second, "board: the clock counts while the board is on screen")
    # Asks the relay every 3 s while the tab is on screen, and not at all while another tab is
    n0 = hits()
    time.sleep(4)
    check(hits() > n0, "board: asks the relay while on screen")
    js("document.getElementById('tab-chat').click()")
    wait("document.documentElement.dataset.tab === 'chat' && getComputedStyle(document.getElementById('main')).display !== 'none'", "Chat: the board is left")
    time.sleep(0.5)
    n2 = hits()
    time.sleep(4.5)
    check(hits() > n2, "Chat: continues asking for delegate jobs")
    js("document.getElementById('tab-agents').click()")
    wait("document.documentElement.dataset.tab === 'agents'", "Agents: back on the board")
    n4 = hits()
    time.sleep(4)
    check(hits() > n4, "board: asks again when the tab comes back")
    # The usage button brings Chat back from this tab, as it does from Docs
    js("document.getElementById('open-usage').click()")
    wait("document.documentElement.dataset.tab === 'chat' && !document.getElementById('usage').hidden && document.getElementById('tab-chat').getAttribute('aria-selected') === 'true'",
         "Agents: Usage brings Chat back and shows the usage screen")
    js("document.getElementById('open-usage').click()")  # the Usage button closes its screen again
    wait("document.documentElement.dataset.tab === 'chat' && document.getElementById('usage').hidden", "Agents: Usage closes again from Chat")
    js("document.getElementById('tab-agents').click()")
    wait("document.documentElement.dataset.tab === 'agents'", "Agents: selected for the narrow check")
    # Smallest window: the board scrolls sideways inside its own area, and the page itself does not scroll
    awin = wd("GET", f"/session/{sid}/window/rect")
    wd("POST", f"/session/{sid}/window/rect", {"width": 640, "height": 440})
    wait("(() => { const s = document.getElementById('agents-scroll'); return s.scrollWidth > s.clientWidth && document.documentElement.scrollWidth <= innerWidth"
         " && s.getBoundingClientRect().height > 200; })()", "narrow window: the board scrolls sideways, the page does not", 10)
    shot("agents-narrow")
    # Scrolled sideways, the root card stays on screen (it is stuck to the left edge of the visible board)
    wait("(() => { const s = document.getElementById('agents-scroll'); s.scrollLeft = 300; const r = document.querySelector('#agents-root .ag-card').getBoundingClientRect();"
         " const b = s.getBoundingClientRect(); return s.scrollLeft > 0 && r.left >= b.left && r.right <= b.right; })()", "narrow window: the root card stays on screen when the board scrolls")
    js("document.getElementById('agents-scroll').scrollLeft = 0")
    wd("POST", f"/session/{sid}/window/rect", {"width": awin["width"], "height": awin["height"]})
    js("document.getElementById('tab-chat').click()")
    wait("document.documentElement.dataset.tab === 'chat'", "Agents: back to Chat")
    print("ok   agents tab checked")

    # ---- Work log: rows between the text parts, live and after the reply, detail read on demand ----
    def heads(where):
        return js("return [...document.querySelectorAll(arguments[0] + ' .work-head')].map(h => h.textContent)", where)

    def press(where, label):
        js("[...document.querySelectorAll(arguments[0] + ' .work-head')].find(h => h.querySelector('.work-label').textContent === arguments[1]).click()",
           where, label)

    ENTRY = "#entries > .entry:last-child"
    delegate_active(False)
    wait("document.getElementById('delegate-jobs').hidden", "work log: no delegate line in the way")
    wwin = wd("GET", f"/session/{sid}/window/rect")
    wd("POST", f"/session/{sid}/window/rect", {"width": 820, "height": 1100})
    js("document.getElementById('new-chat').click()")
    say("work log slow")
    wait("document.querySelector('#streaming .work-head') && document.querySelector('#streaming .work-label').textContent === 'Ran 3 commands'"
         " && !document.getElementById('streaming').hidden", "work log: rows show while the reply runs")
    press("#streaming", "Ran 3 commands")
    press("#streaming", "List the sources")
    wait("document.querySelector('#streaming .work-text') && document.querySelector('#streaming .work-diff') === null"
         " && document.querySelector('#streaming').textContent.includes('ls src')", "work log: a running reply's command opens")
    wait("document.querySelector('#entries .work-label') && document.querySelector('#streaming').hidden", "work log: the finished reply keeps its rows", 30)
    wait("document.querySelector('#entries').textContent.includes('ls src')", "work log: opened rows stay open when the reply finishes")
    want = ["Ran 3 commandsfailed⌄", "main.rs+70\u22122›", ".envhidden", "Report from subagent · Review the change›", "Read 2 files›"]
    got = heads(ENTRY)
    check([g for g in got if g in want] == want, f"work log: grouped rows in order {got}")
    check(js("return [...document.querySelector(arguments[0] + ' .md.assistant').children].map(n => n.className).join()", ENTRY) == "seg,work,seg,work,seg",
          "work log: rows sit between the text parts")
    check(js("return [...document.querySelectorAll('#entries .seg')].map(s => s.textContent.trim()).join('|')")
          == "I will look at the code first 🙂.|Now the edit.|Done with the work.", "work log: text is cut at the right characters")
    check(js("return !document.querySelector('#entries .work img') && document.querySelector('#entries .work').textContent.includes('<img src=x')"),
          "work log: output is plain text")
    press(ENTRY, "main.rs")
    wait("document.querySelectorAll('#entries .diff-line').length === 3 && document.querySelector('#entries .diff-line.add .diff-text').textContent.includes('<b>')"
         " && !document.querySelector('#entries .work-diff b') && document.querySelector('#entries .diff-line.del .diff-no').textContent === '2'",
         "work log: numbered diff, as plain text")
    press(ENTRY, "Report from subagent · Review the change")
    wait("document.querySelector('#entries .work-report h2') && !document.querySelector('#entries .work-report script')", "work log: sub-agent report")
    check(js("return [...document.querySelectorAll('#entries .work-head')].find(h => h.textContent.startsWith('.env')).tagName") == "DIV",
          "work log: a hidden file cannot be opened")
    js("const t = document.getElementById('docs-toggle'); if (t.getAttribute('aria-pressed') === 'true') t.click(); document.getElementById('scroll').scrollTop = 0")
    shot("work-log")
    # Selecting reply text across work rows quotes only the reply's text
    select_reply("look at the code", "Now the")
    check(js("return !document.getElementById('quote-bar').hidden"), "work log: a selection across rows can be quoted")
    js("window.getSelection().removeAllRanges(); document.dispatchEvent(new MouseEvent('mouseup', { bubbles: true }))")
    press(ENTRY, "main.rs")
    wait("document.querySelector('#entries .work-diff').closest('.work-body').hidden", "work log: a row closes again")
    # Switching away and back redraws from the history: rows are there, collapsed state is kept
    js("document.getElementById('new-chat').click()")
    js("[...document.querySelectorAll('#sessions .open')].find(b => b.textContent.includes('work log slow')).click()")
    wait("document.querySelector('#entries .work-label') && document.querySelector('#entries .work-report h2')", "work log: rows and open report survive a conversation switch")
    wd("POST", f"/session/{sid}/window/rect", {"width": wwin["width"], "height": wwin["height"]})
    print("ok   work log checked")

    # ---- Changing the server address: the delegate line must not show the previous server's jobs ----
    other_relay = subprocess.Popen([sys.executable, str(ROOT / "tools/fake_relay.py"), "--port", "0"], stdout=subprocess.PIPE, text=True)
    other = other_relay.stdout.readline().strip()

    def fake_post(base, path):
        urllib.request.urlopen(urllib.request.Request(base + path, method="POST"), timeout=10).close()

    def use_server(address):
        js("document.getElementById('open-settings').click()")
        wait("document.getElementById('settings').open", "settings open")
        js("document.getElementById('server').value=arguments[0]; document.getElementById('settings-form').requestSubmit()", address)
        wait("!document.getElementById('settings').open", "server address saved")

    try:
        delegate_active(True)
        wait("!document.getElementById('delegate-jobs').hidden", "server change: the first server's jobs show")
        # A slow answer of the first server is still out when the address changes
        fake_post(server, "/__fake/agents-delay?s=4")
        n = hits()
        end = time.time() + 10
        while hits() == n and time.time() < end:
            time.sleep(.1)
        use_server(other)
        # Watches every change of the line from now on, so a brief flash is caught
        js("window.__seen = false; const box = document.getElementById('delegate-jobs'); window.__check = () => { if (!box.hidden) window.__seen = true; };"
           "window.__check(); window.__timer = setInterval(window.__check, 50)")
        time.sleep(6)
        check(js("clearInterval(window.__timer); return !window.__seen"), "server change: the previous server's jobs never come back")
        fake_post(server, "/__fake/agents-delay?s=0")
        use_server(server)
        wait("document.getElementById('conn').textContent.includes('Connected')", "server change: back on the first server")
        delegate_active(False)
    finally:
        other_relay.kill()
        other_relay.wait()

    # Older server (no queue): Enter while a reply runs adds the text to that reply as before, and no queue panel appears
    relay.kill(); relay.wait()
    relay = subprocess.Popen([sys.executable, str(ROOT / "tools/fake_relay.py"), "--port", server.rsplit(":", 1)[1], "--no-queue"],
                             stdout=subprocess.PIPE, text=True)
    relay.stdout.readline()
    wait("document.getElementById('conn').textContent.includes('Connected')", "older server: reconnected", 45)
    js("document.getElementById('new-chat').click()")
    say("느리게 옛것")
    wait("document.getElementById('send').classList.contains('stop')", "older server: a slow reply runs")
    say("옛 서버 글")
    wait("[...document.querySelectorAll('#entries .user')].some(u => u.textContent === '옛 서버 글') && document.getElementById('queue').hidden", "older server: Enter adds to the running reply and shows no queue")
    js("document.getElementById('send').click()")
    wait("document.getElementById('entries').textContent.includes('Stopped')", "older server: the reply stops")
    print("ok   older server checked")
    # Older server (no agents route), then a daemon that does not answer: the board says so and keeps the conversations' sub-agents
    cases = [("--no-agents", "does not list delegate jobs", "older server", "'에이전트 돌려'"),
             ("--agents-down", "daemon is not answering", "silent daemon", "''")]
    for flags, note, what, leads_text in cases:
        relay.kill(); relay.wait()
        relay = subprocess.Popen([sys.executable, str(ROOT / "tools/fake_relay.py"), "--port", server.rsplit(":", 1)[1], flags],
                                 stdout=subprocess.PIPE, text=True)
        relay.stdout.readline()
        wait("document.getElementById('conn').textContent.includes('Connected')", what + ": reconnected", 45)
        js("document.getElementById('new-chat').click()")
        if flags == "--no-agents":
            say("에이전트 돌려")
            wait("!document.getElementById('agents-line').hidden && document.getElementById('agents-line').textContent.includes('5 sub-agents') && !document.getElementById('agents-line').textContent.includes('running')",
                 "older server: the sub-agents finish")
        js("document.getElementById('tab-agents').click()")
        wait("!document.getElementById('agents-note').hidden && document.getElementById('agents-note').textContent.includes(" + json.dumps(note) + ")"
             " && " + LEADS + ".join() === " + leads_text,
             what + ": the board says what is missing" + (", and shows the conversation's sub-agents" if flags == "--no-agents" else ""))
        if flags == "--no-agents":
            shot("agents-older")
        js("document.getElementById('tab-chat').click()")
        wait("document.documentElement.dataset.tab === 'chat'", what + ": back to Chat")
    print("ok   agents: older server and a silent daemon checked")
    # Custom title bar: Windows and macOS variants, each in its own window. The window manager is needed for maximize.
    wd("DELETE", f"/session/{sid}")
    sid = None
    wait_app_exit()
    driver.kill()
    driver.wait()
    if not shutil.which("openbox"):
        raise SystemExit("FAIL needs the openbox window manager (apt install openbox) for the maximize check")
    wm = subprocess.Popen(["openbox"], env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
    time.sleep(1)
    try:
        titlebar_check("windows", 32)
        titlebar_check("macos", 38)
    finally:
        wm.kill()
        wm.wait()
    print("screenshots:", SHOTS)
finally:
    if sid:
        try:
            wd("DELETE", f"/session/{sid}")
        except Exception:
            pass
    driver.kill()
    relay.kill()

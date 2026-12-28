#!/usr/bin/env python3
"""리눅스에서 실제 앱 창을 띄워 가짜 릴레이로 끝까지 확인한다 (WebKitWebDriver 사용).

    cargo build -p airis && xvfb-run -a python3 tools/e2e.py [스크린샷 폴더]
"""
import base64, json, os, pathlib, subprocess, sys, tempfile, time, urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
APP = ROOT / "target" / "debug" / "Airis"
SHOTS = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else tempfile.mkdtemp())
DRIVER = "http://127.0.0.1:4555"
home = tempfile.mkdtemp()
env = {**os.environ, "HOME": home, "XDG_CONFIG_HOME": home + "/config", "XDG_DATA_HOME": home + "/data",
       "TAURI_WEBVIEW_AUTOMATION": "true", "TAURI_AUTOMATION": "true"}


def wd(method, path, body=None):
    req = urllib.request.Request(DRIVER + path, method=method,
                                 data=None if body is None else json.dumps(body).encode(),
                                 headers={"Content-Type": "application/json"})
    with urllib.request.urlopen(req, timeout=60) as r:
        return json.load(r)["value"]


def js(script, *a):
    return wd("POST", f"/session/{sid}/execute/sync", {"script": script, "args": list(a)})


def wait(script, what, seconds=20):
    end = time.time() + seconds
    while time.time() < end:
        if js("return !!(" + script + ")"):
            print("ok  ", what)
            return
        time.sleep(.2)
    shot("failed")
    raise SystemExit(f"FAIL {what}: {js('return document.body.innerText')!r}")


def shot(name):
    (SHOTS / f"{name}.png").write_bytes(base64.b64decode(wd("GET", f"/session/{sid}/screenshot")))


def say(text):
    js("const i=document.getElementById('input'); i.value=arguments[0];"
       "i.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',keyCode:13,bubbles:true,cancelable:true}))", text)


def key(code, **extra):
    js("document.dispatchEvent(new KeyboardEvent('keydown',{bubbles:true,cancelable:true,...arguments[0]}))",
       {"code": code, **extra})


relay = subprocess.Popen([sys.executable, str(ROOT / "tools/fake_relay.py"), "--port", "0", "--token", "e2e-token"],
                         stdout=subprocess.PIPE, text=True)
server = relay.stdout.readline().strip()
driver = subprocess.Popen(["WebKitWebDriver", "--port=4555"], env=env,
                          stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
sid = None
try:
    time.sleep(1)
    session = wd("POST", "/session", {"capabilities": {"alwaysMatch": {
        "webkitgtk:browserOptions": {"binary": str(APP), "args": ["--automation"]}}}})
    sid = session["sessionId"]
    wait("document.getElementById('settings') && document.getElementById('settings').open", "첫 실행은 설정 창")
    wait("document.getElementById('server').value === '' && document.getElementById('server').placeholder === 'http://100.64.0.1:8788'"
         " && !document.getElementById('settings-error').hidden", "서버 주소는 비어 있고 입력을 요청함")
    js("document.getElementById('server').value=arguments[0]; document.getElementById('token').value='e2e-token';"
       "document.getElementById('settings-form').requestSubmit()", server)
    wait("document.getElementById('conn').textContent.includes('연결됨')", "저장 후 연결")
    assert js("return document.getElementById('token').value") == "", "token left in DOM"

    say("첫 질문")
    wait("document.querySelector('#entries .md table') && document.querySelector('#entries .md pre code')", "표와 코드 블록")
    wait("document.querySelector('#entries').textContent.includes('<img src=x onerror=alert(1)>') && !document.querySelector('#entries img')", "원문 HTML은 글자로")
    wait("document.getElementById('meta').textContent.includes('컨텍스트 12.3k')", "바닥 줄의 모델/추론/컨텍스트")
    wait("document.querySelector('#sessions .name').textContent === '첫 질문'", "목록 제목")
    shot("chat")

    say("느리게 해줘")
    wait("document.getElementById('send').classList.contains('stop') && !document.getElementById('streaming').hidden", "작업 중: 중지 버튼, 흘러오는 답")
    wait("document.querySelector('#sessions h2').textContent === '진행 중'", "진행 중 묶음")
    say("이것도")
    wait("[...document.querySelectorAll('.user')].some(u=>u.textContent==='이것도') && document.getElementById('input').value===''", "작업 중에 Enter로 덧붙임")
    shot("running")
    key("Escape", key="Escape")
    wait("document.getElementById('entries').textContent.includes('중지됨') && !document.getElementById('send').classList.contains('stop')", "Esc로 중지")

    key("KeyN", key="ㅜ", ctrlKey=True)
    wait("document.getElementById('title').textContent === '새 대화' && !document.querySelector('.user')", "Ctrl+N (한글 자판)")
    pick = ("const s=document.getElementById(arguments[0]); s.value=arguments[1];"
            "s.dispatchEvent(new Event('change',{bubbles:true}))")
    options = "[...document.querySelectorAll('#{} option')].map(o=>o.textContent).join()"
    js("document.getElementById('engine-chip').click()")
    wait(options.format("model") + " === '기본값,Opus,Haiku'", "모델은 목록에서 고름")
    wait(options.format("effort") + " === '기본값'", "모델이 기본값이면 추론도 기본값만")
    js(pick, "model", "opus")
    wait(options.format("effort") + " === '기본값,low,high,max'", "추론 목록은 모델을 따름")
    js(pick, "effort", "max")
    js("document.querySelector('input[value=grok]').click()")
    wait(options.format("model") + " === '기본값,Grok X' && document.getElementById('model').value === ''"
         " && document.getElementById('effort').value === ''", "엔진을 바꾸면 초기화")
    js(pick, "model", "grok-x")
    js(pick, "effort", "high")
    shot("menu")
    js("document.getElementById('engine-menu').requestSubmit()")
    wait("document.getElementById('meta').textContent === 'grok-x · 추론 high'", "고른 값 적용")
    say("그록에게")
    wait("document.querySelector('#sessions .dot.grok') && document.querySelectorAll('#sessions .session').length === 2", "Grok 대화 생성")
    wait("document.querySelector('#entries .md h2')", "Grok 답")
    js("[...document.querySelectorAll('#sessions .open')].find(b=>b.textContent.includes('첫 질문')).click()")
    wait("document.querySelectorAll('.user').length === 3", "이전 대화 다시 열기")
    js("document.querySelector('.session.active .del').click()")
    js("document.querySelector('.session.active .del').click()")
    wait("document.querySelectorAll('#sessions .session').length === 1", "두 번 눌러 삭제")

    relay.kill(); relay.wait()
    wait("document.getElementById('conn').textContent.includes('다시 연결')", "서버가 죽으면 표시")
    relay = subprocess.Popen([sys.executable, str(ROOT / "tools/fake_relay.py"), "--port", server.rsplit(":", 1)[1],
                              "--token", "e2e-token"], stdout=subprocess.PIPE, text=True)
    relay.stdout.readline()
    wait("document.getElementById('conn').textContent.includes('연결됨') && !document.querySelector('#sessions .session')", "다시 연결하고 목록을 새로 읽음", 45)
    csp = js("try { eval('1'); return 'eval-allowed' } catch (e) { return 'blocked' }")
    print("CSP eval:", csp)
    print("token in config:", any("e2e-token" in p.read_text(errors="ignore")
                                  for p in pathlib.Path(home, "config").rglob("*") if p.is_file()))
    print("screenshots:", SHOTS)
finally:
    if sid:
        try:
            wd("DELETE", f"/session/{sid}")
        except Exception:
            pass
    driver.kill()
    relay.kill()

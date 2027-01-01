#!/usr/bin/env python3
"""Runs the real app window on Linux and checks the whole flow against a fake relay (uses WebKitWebDriver).

    cargo build -p airis && xvfb-run -a python3 tools/e2e.py [screenshot folder]
"""
import base64, json, os, pathlib, subprocess, sys, tempfile, time, urllib.request

ROOT = pathlib.Path(__file__).resolve().parent.parent
APP = pathlib.Path(os.environ.get("AIRIS_APP") or ROOT / "target" / "debug" / "Airis")  # AIRIS_APP: a binary built elsewhere
SHOTS = pathlib.Path(sys.argv[1] if len(sys.argv) > 1 else tempfile.mkdtemp())
DRIVER = "http://127.0.0.1:4555"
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
    time.sleep(.6)  # Shoots only after the whole screen is drawn (prevents the previous screen from remaining)
    (SHOTS / f"{name}.png").write_bytes(base64.b64decode(wd("GET", f"/session/{sid}/screenshot")))


def say(text):
    js("const i=document.getElementById('input'); i.value=arguments[0];"
       "i.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',keyCode:13,bubbles:true,cancelable:true}))", text)


def menu_click(text):
    js("[...document.querySelectorAll('#menu button')].find(b => b.textContent === arguments[0]).click()", text)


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


relay = subprocess.Popen([sys.executable, str(ROOT / "tools/fake_relay.py"), "--port", "0"],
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
    js("document.getElementById('server').value=arguments[0];"
       "document.getElementById('settings-form').requestSubmit()", server)
    wait("document.getElementById('conn').textContent.includes('연결됨')", "저장 후 연결")
    # Update banner: downloads and verifies the new version 9.9.9 and shows the "restart" button. On Linux the files are not actually replaced, so a notice appears.
    wait("document.getElementById('update-current').textContent === '0.1.11'", "설정용 현재 버전 0.1.11")
    wait("!document.getElementById('update-band').hidden && document.getElementById('update-apply').textContent === '새 버전 9.9.9로 다시 시작'", "업데이트 띠: 새 버전 다시 시작 단추")
    js("document.getElementById('update-apply').click()")
    wait("document.getElementById('update-band-text').textContent.includes('이 운영체제에서는 자동으로 바꾸지 않습니다')", "다시 시작 실패는 띠에 안내")
    shot("update")

    say("첫 질문")
    wait("document.querySelector('#entries .md table') && document.querySelector('#entries .md pre code')", "표와 코드 블록")
    wait("document.querySelector('#entries').textContent.includes('<img src=x onerror=alert(1)>') && !document.querySelector('#entries img')", "원문 HTML은 글자로")
    wait("document.getElementById('ctx-meter').dataset.tip === '컨텍스트 42% 사용' && !document.getElementById('ctx-meter').hidden", "입력창 아래 컨텍스트 표시기 (툴팁 42%)")
    wait("(r => r.width === 24 && r.height === 10)(document.getElementById('ctx-meter').getBoundingClientRect())", "표시기 크기 24x10")
    wait("(f => Math.abs(f.getBoundingClientRect().width / document.getElementById('ctx-meter').getBoundingClientRect().width - 0.42) < 0.03)(document.querySelector('#ctx-meter .fill'))", "표시기 채움 폭 42%")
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
    # New conversation with no info: empty bar; pressing it shows a notice
    wait("document.getElementById('ctx-meter').dataset.tip === '아직 정보가 없습니다' && document.querySelector('#ctx-meter .fill').getBoundingClientRect().width < 1", "새 대화: 빈 표시기")
    js("document.getElementById('ctx-meter').click()")
    wait("!document.getElementById('context-pop').hidden && document.getElementById('context-body').textContent.includes('아직 정보가 없습니다')", "새 대화: 누르면 정보 없음 안내")
    key("Escape", key="Escape")
    wait("document.getElementById('context-pop').hidden && document.activeElement.id === 'ctx-meter'", "Esc로 닫고 표시기로 돌아감")
    # Model picker: chip → list. Model and effort apply as soon as they are pressed; the engine column only changes the list
    pick = "[...document.querySelectorAll('#engine-menu {} button')].find(b => b.textContent.includes(arguments[0])).click()"
    names = "[...document.querySelectorAll('#model-list .mname')].map(x=>x.textContent).join()"
    efforts = "[...document.querySelectorAll('#effort-list button')].map(b=>b.textContent).join()"
    js("document.getElementById('engine-chip').click()")
    wait(names + " === '기본값,Opus,Haiku'", "모델은 목록에서 고름")
    wait("document.querySelector('#model-list .mdesc').textContent === '가장 강한 모델'", "서버가 준 설명 표시")
    wait(efforts + " === '기본값'", "모델이 기본값이면 추론도 기본값만")
    js(pick.format("#model-list"), "Opus")
    wait("[document.getElementById('engine-name').textContent, document.getElementById('effort-name').textContent].join(' · ')" + " === 'Opus · 기본' && !document.getElementById('engine-menu').hidden", "모델을 누르면 바로 적용되고 창은 열려 있음")
    wait(efforts + " === '기본값,low,high,max' && document.querySelector('#model-list .on .mname').textContent === 'Opus'",
         "추론 목록은 모델을 따름, 현재 모델 표시")
    shot("picker-dark")
    # Light theme: instead of the OS setting, copies the light variables from style.css onto the root as they are
    js("""for (const sh of document.styleSheets) for (const r of sh.cssRules)
            if (r.media && r.media.mediaText.includes('light')) for (const rule of r.cssRules)
              if (rule.selectorText === ':root') for (const p of rule.style)
                document.documentElement.style.setProperty(p, rule.style.getPropertyValue(p));""")
    shot("picker-light")
    js("document.documentElement.removeAttribute('style')")
    js(pick.format("#effort-list"), "max")
    wait("!document.getElementById('engine-menu').hidden && [document.getElementById('engine-name').textContent, document.getElementById('effort-name').textContent].join(' · ') === 'Opus · max'", "추론을 누르면 바로 적용되고 창은 열려 있음")
    key("Escape", key="Escape")
    wait("document.getElementById('engine-menu').hidden", "Esc로 닫음")
    js("document.getElementById('engine-chip').click()")
    wait("!document.getElementById('engine-menu').hidden && document.activeElement.closest('#engine-menu')", "칩을 누르면 창이 열리고 포커스가 안으로")
    key("Escape", key="Escape")
    wait("document.getElementById('engine-menu').hidden && document.activeElement.id === 'engine-chip'", "Esc로 닫고 칩으로 돌아감")
    # Smallest window (640x440, min_inner_size in src-tauri): the model and detail windows are not cut off outside the window
    win = wd("GET", f"/session/{sid}/window/rect")
    wd("POST", f"/session/{sid}/window/rect", {"width": 640, "height": 440})
    inside = "(r => r.left >= 0 && r.top >= 0 && r.right <= innerWidth && r.bottom <= innerHeight && r.width > 0 && r.height > 0)"
    js("document.getElementById('engine-chip').click()")
    wait(inside + "(document.getElementById('engine-menu').getBoundingClientRect())", "작은 창: 모델 창이 안에 들어옴")
    shot("picker-narrow")
    key("Escape", key="Escape")
    wait("document.getElementById('engine-menu').hidden", "작은 창 확인 뒤 닫음")
    js("document.getElementById('ctx-meter').click()")
    wait(inside + "(document.getElementById('context-pop').getBoundingClientRect())", "작은 창: 상세 창이 안에 들어옴")
    shot("context-narrow")
    key("Escape", key="Escape")
    wait("document.getElementById('context-pop').hidden", "작은 창 상세 닫음")
    wd("POST", f"/session/{sid}/window/rect", {"width": win["width"], "height": win["height"]})
    js("document.getElementById('engine-chip').click()")
    js(pick.format(".seg"), "Grok")
    wait(names + " === '기본값,Grok X' && document.querySelectorAll('#effort-list button:disabled').length === 1"
         " && [document.getElementById('engine-name').textContent, document.getElementById('effort-name').textContent].join(' · ') === 'Opus · max'", "엔진 칸은 목록만 바꾼다 (적용 안 됨)")
    js(pick.format("#model-list"), "Grok X")
    wait("[document.getElementById('engine-name').textContent, document.getElementById('effort-name').textContent].join(' · ')" + " === 'Grok X · 기본'", "모델을 고르면 엔진이 바뀌고 추론은 기본값")
    wait("!document.getElementById('engine-menu').hidden", "엔진이 바뀌어도 창은 열려 있음")
    js(pick.format("#effort-list"), "high")
    wait("[document.getElementById('engine-name').textContent, document.getElementById('effort-name').textContent].join(' · ')" + " === 'Grok X · high'", "고른 값 적용")
    key("Escape", key="Escape")
    wait("document.getElementById('engine-menu').hidden", "고른 뒤 Esc로 닫음")
    say("그록에게")
    wait("document.querySelector('#sessions .dot.grok') && document.querySelectorAll('#sessions .session').length === 2", "Grok 대화 생성")
    wait("document.querySelector('#entries .md h2')", "Grok 답")
    js("[...document.querySelectorAll('#sessions .open')].find(b=>b.textContent.includes('첫 질문')).click()")
    wait("document.querySelectorAll('.user').length === 3", "이전 대화 다시 열기")
    # 0.2: usage line above the conversation, context ring and details, sub-agents
    wait("document.querySelectorAll('#usage-line .ul-item').length === 3", "대화 화면 위 사용량 줄")
    wait("[...document.querySelectorAll('#usage-line .ul-fill')].every(f => f.getBoundingClientRect().width > 1 && f.getBoundingClientRect().height > 1)", "사용량 줄의 막대가 채워짐")
    wait("document.getElementById('ctx-meter').dataset.tip === '컨텍스트 42% 사용'", "컨텍스트 표시기 42%")
    # When the model window is open, pressing the indicator closes the model window, and only one detail window opens
    js("document.getElementById('engine-chip').click()")
    wait("!document.getElementById('engine-menu').hidden", "모델 창 열기")
    js("document.getElementById('ctx-meter').click()")
    wait("document.getElementById('engine-menu').hidden && !document.getElementById('context-pop').hidden", "한 번에 하나만 열림")
    wait("document.getElementById('context-body').textContent.includes('남은 토큰 116,000')"
         " && document.getElementById('context-body').textContent.includes('압축 횟수')", "컨텍스트 상세")
    shot("context")
    # Clicking outside closes it
    js("document.body.dispatchEvent(new MouseEvent('mousedown', {bubbles: true}))")
    wait("document.getElementById('context-pop').hidden && document.getElementById('ctx-meter').getAttribute('aria-expanded') === 'false'", "바깥 클릭으로 닫힘")
    js("document.getElementById('ctx-meter').click()")
    wait("!document.getElementById('context-pop').hidden", "표시기를 다시 열기")
    key("Escape", key="Escape")
    wait("document.getElementById('context-pop').hidden && document.activeElement.id === 'ctx-meter'", "Esc로 닫고 표시기로 돌아감")
    say("에이전트 돌려")
    wait("document.getElementById('agents-line').textContent.includes('하위 에이전트 2개 작업 중')", "하위 에이전트 줄")
    js("document.getElementById('agents-line').click()")
    wait("document.getElementById('agents-body').textContent.includes('자료 조사')"
         " && document.getElementById('agents-body').textContent.includes('작업 중')", "하위 에이전트 패널")
    shot("agents")
    js("document.getElementById('agents-close').click()")
    wait("document.getElementById('agents-line').textContent.includes('하위 에이전트 2개') && !document.getElementById('agents-line').textContent.includes('작업 중')", "에이전트 끝남")

    # Attachments: upload, limit, send, large view, download
    js(UPLOAD, [["사진.png", list(png_bytes())], ["보고서.txt", list(b"hello")]])
    wait("document.querySelectorAll('.file-chip .fsize').length === 2 && document.querySelector('.file-chip img')", "첨부 두 개가 올라감", 30)
    js(UPLOAD, [[f"f{i}.txt", [65]] for i in range(9)])
    wait("document.getElementById('error').textContent.includes('10개')", "한 번에 10개 넘으면 막음")
    js("document.getElementById('error').hidden = true")
    say("첨부 보낸다")
    wait("[...document.querySelectorAll('.attach-card .fname')].map(e => e.textContent).join() === '사진.png,보고서.txt'"
         " && document.getElementById('files').hidden", "첨부와 함께 보냄")
    shot("attachments")
    js("[...document.querySelectorAll('.attach-card')].find(b => b.textContent.includes('사진.png')).click()")
    wait("document.getElementById('quicklook').open && document.getElementById('quicklook-img').getAttribute('src').startsWith('blob:')"
         " && document.getElementById('quicklook-img').naturalWidth === 8", "큰 보기로 이미지", 30)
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
        raise SystemExit("FAIL 받은 파일이 저장 폴더에 없음: " + target)
    print("ok   받은 파일이 다운로드 폴더 Airis에 저장됨")

    # Archive, rename, compact
    js("document.getElementById('chat-more').click()")
    menu_click("아카이브")
    wait("document.querySelector('#sessions .fold') && document.querySelector('#sessions .fold').textContent.includes('아카이브 · 1')", "아카이브 구역")
    js("document.getElementById('chat-more').click()")
    menu_click("이름 바꾸기")
    js("const i = document.getElementById('rename-input'); i.value = '새 이름'; document.getElementById('rename-form').requestSubmit()")
    wait("document.getElementById('title').textContent === '새 이름'", "이름 바꾸기")
    js("document.getElementById('chat-more').click()")
    menu_click("컨텍스트 압축")
    wait("document.getElementById('notice').hidden === false && document.getElementById('notice-text').textContent.includes('압축')"
         " && document.getElementById('entries').textContent.includes('대화를 압축했습니다')", "컨텍스트 압축")
    shot("chat-menu-after")

    # Delete (confirmation dialog)
    js("document.getElementById('chat-more').click()")
    menu_click("삭제")
    wait("document.getElementById('confirm-dialog').open", "삭제 확인 창")
    js("document.getElementById('confirm-ok').click()")
    wait("document.querySelectorAll('#sessions .session').length === 1", "삭제")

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
    wait("document.getElementById('error').textContent.includes('대화를 먼저 시작하세요') && document.getElementById('input').value === '/btw 새 대화에서'", "새 대화에서 /btw는 안내, 글은 그대로")
    type_text("")
    say("분기 원본")
    wait("document.querySelector('#entries .md h2') && !document.getElementById('send').classList.contains('stop')", "분기 원본 대화와 답")
    type_text("/")
    wait("!document.getElementById('slash-menu')", "/ 를 쳐도 안내 목록이 없음")
    type_text("/btw 이건 무슨 뜻?")
    press("Enter", 13)
    wait("!document.getElementById('side').hidden && document.querySelector('#side-list .side-q').textContent === '이건 무슨 뜻?'", "곁대화 칸에 질문")
    wait("document.getElementById('side-list').textContent.includes('기록에 남지 않습니다') && document.querySelector('#side-list strong')", "곁답이 마크다운으로 그려짐")
    wait("document.querySelectorAll('.user').length === 1 && document.getElementById('input').value === ''", "곁대화는 기록에 남지 않음")
    wait("[...document.querySelectorAll('#side-tabs .side-tab-name')].map(x=>x.textContent).join() === '이건 무슨 뜻?'", "탭 제목은 첫 질문")
    wait("getComputedStyle(document.getElementById('side')).position === 'relative' && document.getElementById('side').getBoundingClientRect().width > 300"
         " && document.getElementById('side').getBoundingClientRect().left > document.getElementById('main').getBoundingClientRect().left", "넓은 창: 칸이 본 대화 오른쪽에 나란히")
    shot("btw")
    # Follow-up question: sends the earlier Q&A of the same tab along (fake_relay writes the number of earlier items into the answer)
    js("const i=document.getElementById('side-input'); i.value='이어서 물어요'; i.dispatchEvent(new KeyboardEvent('keydown',{key:'Enter',keyCode:13,bubbles:true,cancelable:true}))")
    wait("document.getElementById('side-list').textContent.includes('앞선 1개 문답을 이어 답했습니다')", "이어 묻기: 앞선 문답 1개를 보냄")
    shot("btw-followup")
    # Tabs: + opens a new side conversation, closing a tab (the next tab becomes the selected one)
    js("document.getElementById('side-new').click()")
    wait("[...document.querySelectorAll('#side-tabs .side-tab-name')].map(x=>x.textContent).join() === '이건 무슨 뜻?,새 곁대화'", "+ 로 새 곁대화 탭")
    js("[...document.querySelectorAll('#side-tabs .side-tab')].find(t => t.classList.contains('on')).querySelector('.side-tab-x').click()")
    wait("document.querySelectorAll('#side-tabs .side-tab').length === 1 && document.getElementById('side-list').textContent.includes('이어서 물어요')", "탭을 닫으면 남은 탭을 고름")
    # Narrow window: the panel overlays the main conversation and fits inside the window
    wd("POST", f"/session/{sid}/window/rect", {"width": 700, "height": 760})
    wait("getComputedStyle(document.getElementById('side')).position === 'fixed' && document.getElementById('side').getBoundingClientRect().right <= innerWidth", "좁은 창: 칸이 위에 덮임")
    shot("btw-narrow")
    wd("POST", f"/session/{sid}/window/rect", {"width": win["width"], "height": win["height"]})
    wait("getComputedStyle(document.getElementById('side')).position === 'relative'", "넓은 창으로 돌아오면 나란히")
    # Typing only "/btw" opens an empty side conversation; in a new conversation the panel only shows guidance
    type_text("/btw ")
    press("Enter", 13)
    wait("[...document.querySelectorAll('#side-tabs .side-tab-name')].map(x=>x.textContent).includes('새 곁대화')", "/btw 만 치면 빈 곁대화")
    js("document.getElementById('new-chat').click()")
    wait("document.getElementById('side-list').textContent.includes('대화를 먼저 시작하세요') && document.getElementById('side-input').disabled", "새 대화: 칸은 안내만")
    js("[...document.querySelectorAll('#sessions .open')].find(b => b.textContent.includes('그록에게')).click()")
    wait("document.querySelectorAll('#side-tabs .side-tab').length === 0", "다른 대화로 옮기면 그 대화의 탭만 (없음)")
    js("[...document.querySelectorAll('#sessions .open')].find(b => b.textContent.includes('분기 원본') && !b.textContent.includes('(분기)')).click()")
    wait("[...document.querySelectorAll('#side-tabs .side-tab-name')].map(x=>x.textContent).join() === '이건 무슨 뜻?,새 곁대화'", "원본으로 돌아오면 그 탭들이 그대로")
    js("[...document.querySelectorAll('#side-tabs .side-tab')].find(t => t.textContent.includes('이건')).click()")
    wait("document.getElementById('side-list').textContent.includes('이어서 물어요')", "고른 탭의 문답이 보임")
    js("document.getElementById('side-close').click()")
    wait("document.getElementById('side').hidden", "곁대화 칸 닫기")
    type_text("/fork 분기 첫 메시지")
    press("Enter", 13)
    wait("document.getElementById('title').textContent === '분기 원본 (분기)' && [...document.querySelectorAll('.user')].map(u=>u.textContent).join() .includes('분기 첫 메시지')"
         " && document.querySelectorAll('.user').length === 2", "분기: 새 대화로 옮겨 가고 첫 메시지를 보냄")
    wait("!document.getElementById('send').classList.contains('stop') && document.querySelectorAll('#entries .md').length >= 2", "분기한 대화의 답")
    shot("forked")
    # Adding a message to the original does not carry over into the fork
    js("[...document.querySelectorAll('#sessions .open')].find(b => b.textContent.includes('분기 원본') && !b.textContent.includes('(분기)')).click()")
    wait("document.getElementById('title').textContent === '분기 원본' && document.querySelectorAll('.user').length === 1", "원본 대화 열기")
    say("원본만")
    wait("!document.getElementById('send').classList.contains('stop') && document.getElementById('entries').textContent.includes('원본만')", "원본에 글 추가")
    js("[...document.querySelectorAll('#sessions .open')].find(b => b.textContent.includes('(분기)')).click()")
    wait("document.getElementById('title').textContent === '분기 원본 (분기)' && !document.getElementById('entries').textContent.includes('원본만')", "분기본에는 원본 이후 글이 없음")
    # Fork from the conversation menu
    js("document.getElementById('chat-more').click()")
    menu_click("분기")
    wait("document.getElementById('title').textContent === '분기 원본 (분기) (분기)' && document.querySelectorAll('.user').length === 2", "대화 메뉴의 분기")
    print("ok   곁질문과 분기 확인 끝")

    # Documents: sidebar tree, tabs in the right pane, wikilinks, graph, alternation with the side conversation,
    # usage screen, narrow window (fake_relay's vault copy)
    def tree(text):
        # Folder contents are read asynchronously, so wait until the row is drawn before pressing it
        found = f"[...document.querySelectorAll('#docs-tree .docs-node')].find(b=>b.querySelector('.docs-node-name').textContent==={json.dumps(text)})"
        end = time.time() + 20
        while time.time() < end and not js(f"return !!({found})"):
            time.sleep(.2)
        js(f"{found}.click()")
    pane_shown = "!document.getElementById('docs-pane').hidden"
    title = "(document.querySelector('#docs-note .docs-title') || {}).textContent"
    js("document.getElementById('docs-toggle').click()")
    wait(pane_shown + " && document.getElementById('docs-status').textContent.includes('방금 받음')", "문서 칸 열기: 받고 나서 상태 표시")
    wait("[...document.querySelectorAll('#docs-tree .docs-node-name')].map(x=>x.textContent).join().includes('진행 중')"
         " && [...document.querySelectorAll('#docs-tree .docs-node-name')].some(x=>x.textContent==='10 System')", "트리: 바로가기와 폴더")
    shot("docs-home")
    tree("00 Home")
    tree("Airis")
    wait(f"{title} === 'Airis' && document.querySelectorAll('#docs-tabs .side-tab').length === 1", "트리에서 노트 열기: 탭 하나")
    wait("document.querySelector('#docs-note .docs-table table') && document.querySelector('#docs-note pre')", "문서: 표와 코드 블록")
    wait("!document.getElementById('docs-note').textContent.includes('node_size') && !document.getElementById('docs-note').textContent.includes('parent:')", "문서: 머리말 숨김")
    wait("document.querySelector('#docs-note .docs-image img') && document.querySelector('#docs-note .docs-image img').src.startsWith('blob:')", "문서: 그림")
    wait("document.querySelector('#docs-tree .docs-node.on .docs-node-name').textContent === 'Airis'", "트리: 열린 노트 표시")
    js("[...document.querySelectorAll('#docs-note a.wiki')].find(a=>a.textContent==='없는 문서').click()")
    wait("document.getElementById('docs-msg').textContent.includes('찾을 수 없습니다')", "문서: 없는 위키링크는 알림")
    js("[...document.querySelectorAll('#docs-note a.wiki')].find(a=>a.textContent==='보류 문서').click()")
    wait(f"{title} === '보류' && document.querySelectorAll('#docs-tabs .side-tab').length === 1", "문서: 위키링크는 현재 탭에서 이동")
    wait("document.querySelector('#docs-note').textContent.includes('<img src=x onerror=alert(1)>') && document.querySelectorAll('#docs-note img').length === 0", "문서: HTML은 글자로")
    js("document.getElementById('docs-back').click()")
    wait(f"{title} === 'Airis'", "문서: 뒤로 가기")
    # Second tab from another folder; a note that is already open selects its tab
    tree("10 System")
    tree("진입점")
    wait(f"{title} === '진입점' && document.querySelectorAll('#docs-tabs .side-tab').length === 2", "두 번째 탭")
    wait("JSON.parse(localStorage.getItem('airis.docs')).folders.includes('10 System')", "트리: 펼침 상태를 저장")
    tree("Airis")
    wait(f"{title} === 'Airis' && document.querySelectorAll('#docs-tabs .side-tab').length === 2", "이미 열린 문서는 그 탭을 고름")
    shot("docs-tabs")
    js("document.getElementById('docs-graph-btn').click()")
    wait("!document.getElementById('docs-graph-wrap').hidden && document.getElementById('docs-canvas').width > 0", "문서: 그래프 그리기")
    shot("docs-graph")
    # After opening the graph, resizing the window must make the canvas follow the new size.
    fits = ("Math.abs(document.getElementById('docs-canvas').getBoundingClientRect().width"
            " - document.getElementById('docs-graph-wrap').getBoundingClientRect().width) < 2"
            " && Math.abs(document.getElementById('docs-canvas').getBoundingClientRect().height"
            " - document.getElementById('docs-graph-wrap').getBoundingClientRect().height) < 2")
    wd("POST", f"/session/{sid}/window/rect", {"width": 1500, "height": 950})
    wait(fits, "문서: 창을 키우면 그래프도 커짐")
    shot("docs-graph-wide")
    wd("POST", f"/session/{sid}/window/rect", {"width": 1100, "height": 760})
    wait(fits, "문서: 창을 줄이면 그래프도 작아짐")
    js("document.getElementById('docs-graph-btn').click()")
    wait(f"{title} === 'Airis' && document.getElementById('docs-graph-wrap').hidden", "그래프에서 문서로 돌아옴")
    # Closing a tab selects the next one; + brings the tree forward
    js("[...document.querySelectorAll('#docs-tabs .side-tab')].find(t=>t.textContent.includes('진입점')).querySelector('.side-tab-x').click()")
    wait("document.querySelectorAll('#docs-tabs .side-tab').length === 1 && document.querySelector('#docs-tabs .side-tab.on').textContent.includes('Airis')", "탭 닫기: 남은 탭을 고름")
    js("document.getElementById('docs-new').click()")
    wait("document.activeElement && document.activeElement.id === 'docs-tree'", "＋: 트리로 포커스")
    # Folding the section hides the tree; the pane's close keeps the tabs
    js("document.getElementById('docs-fold').click()")
    wait("document.getElementById('docs-section').classList.contains('collapsed')", "구역 접기")
    js("document.getElementById('docs-fold').click()")
    wait("!document.getElementById('docs-section').classList.contains('collapsed')", "구역 펴기")
    js("document.getElementById('docs-pane-close').click()")
    wait("document.getElementById('docs-pane').hidden && !document.getElementById('scroll').hidden", "닫기: 대화 화면은 그대로")
    js("document.getElementById('docs-toggle').click()")
    wait(pane_shown + " && document.querySelectorAll('#docs-tabs .side-tab').length === 1", "다시 열면 탭이 남아 있음")
    # The side conversation and the document pane share the right-hand place
    js("document.getElementById('side-new').click()")
    wait("!document.getElementById('side').hidden && document.getElementById('docs-pane').hidden", "곁대화를 열면 문서 칸이 가려짐")
    key("Backslash", ctrlKey=True)
    wait(pane_shown + " && document.getElementById('side').hidden", "Ctrl+\\ 로 문서 칸을 열면 곁대화가 가려짐")
    shot("docs-ctrl")
    key("Backslash", ctrlKey=True)
    wait("document.getElementById('docs-pane').hidden && !document.getElementById('side').hidden", "Ctrl+\\ 다시: 곁대화가 나옴")
    js("document.getElementById('side-close').click()")
    wait("document.getElementById('side').hidden", "곁대화 칸 닫기")
    js("document.getElementById('docs-toggle').click()")
    wait(pane_shown, "문서 칸 다시 열기")
    # Usage screen hides the document pane
    js("document.getElementById('open-usage').click()")
    wait("document.getElementById('docs-pane').hidden && !document.getElementById('usage').hidden", "사용량 화면에서는 문서 칸을 숨김")
    js("document.getElementById('open-usage').click()")
    wait(pane_shown + " && document.querySelectorAll('#docs-tabs .side-tab').length === 1", "사용량에서 돌아오면 문서 칸이 다시 보임")
    # Narrow window: the pane overlays the conversation and can be closed
    wd("POST", f"/session/{sid}/window/rect", {"width": 800, "height": 760})
    wait("getComputedStyle(document.getElementById('docs-pane')).position === 'fixed' && document.getElementById('docs-pane').getBoundingClientRect().right <= innerWidth", "좁은 창: 문서 칸이 채팅 위에 덮임")
    shot("docs-narrow")
    js("document.getElementById('docs-pane-close').click()")
    wait("document.getElementById('docs-pane').hidden", "좁은 창: 문서 칸을 닫을 수 있음")
    wd("POST", f"/session/{sid}/window/rect", {"width": 1100, "height": 760})
    wait("getComputedStyle(document.getElementById('docs-pane')).position === 'relative'", "넓은 창으로 돌아오면 나란히")
    js("document.getElementById('docs-toggle').click()")
    wait(pane_shown, "문서 칸 다시 열기")

    relay.kill(); relay.wait()
    wait("document.getElementById('conn').textContent.includes('다시 연결')", "서버가 죽으면 표시")
    js("document.getElementById('docs-refresh').click()")
    wait("document.getElementById('docs-status').textContent.includes('연결 안 됨, 저장된 문서를 보는 중')"
         " && [...document.querySelectorAll('#docs-tree .docs-node-name')].some(x=>x.textContent==='10 System')"
         " && document.querySelectorAll('#docs-tabs .side-tab').length === 1", "문서: 연결이 끊기면 저장본을 보임")
    shot("docs-offline")
    relay = subprocess.Popen([sys.executable, str(ROOT / "tools/fake_relay.py"), "--port", server.rsplit(":", 1)[1]],
                             stdout=subprocess.PIPE, text=True)
    relay.stdout.readline()
    wait("document.getElementById('conn').textContent.includes('연결됨') && !document.querySelector('#sessions .session')", "다시 연결하고 목록을 새로 읽음", 45)
    js("document.getElementById('docs-refresh').click()")
    wait("document.getElementById('docs-status').textContent.includes('방금 받음')", "다시 연결하면 새로 받음")
    csp = js("try { eval('1'); return 'eval-allowed' } catch (e) { return 'blocked' }")
    print("CSP eval:", csp)
    print("screenshots:", SHOTS)
finally:
    if sid:
        try:
            wd("DELETE", f"/session/{sid}")
        except Exception:
            pass
    driver.kill()
    relay.kill()

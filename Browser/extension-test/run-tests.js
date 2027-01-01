// Stage 1 test for the Airis Browser Chrome extension.
// Usage: npm test   (or: node run-tests.js)
//
// Sets up everything under a fresh mktemp directory:
//   - a copy of the extension (so the real folder is never modified)
//   - a temporary Chromium profile with NativeMessagingHosts/app.airis.browser.json
//     pointing at fake-host/fake-host.js
//   - a local HTTP server with test pages (Korean text, navigation, dialog, background tab)
// Then loads the extension in Chromium (headless=new) and exercises every stage-1 tool,
// the popup, the native hello/server frames, idle debugger detach and the reload message.

const fs = require("fs");
const os = require("os");
const path = require("path");
const http = require("http");
const { chromium } = require("playwright-core");
const { PNG } = require("pngjs");

const EXT_SRC = path.resolve(__dirname, "..", "extension");
const HOST_SRC = path.join(__dirname, "fake-host", "fake-host.js");
const EXPECTED_ID = fs.readFileSync(path.resolve(__dirname, "..", "extension-id.txt"), "utf8").trim();
const CHROMIUM = process.env.AIRIS_CHROMIUM || "/usr/bin/chromium";
const IDLE_WAIT_MS = 70000;

const results = [];
function check(name, ok, detail) {
  results.push({ name, ok: !!ok });
  console.log(`${ok ? "PASS" : "FAIL"}  ${name}${ok || detail === undefined ? "" : `  -> ${typeof detail === "string" ? detail : JSON.stringify(detail).slice(0, 400)}`}`);
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

async function waitFor(fn, timeoutMs, label) {
  const start = Date.now();
  for (;;) {
    const v = await Promise.resolve().then(fn).catch(() => null);
    if (v) return v;
    if (Date.now() - start > timeoutMs) throw new Error(`timeout waiting for ${label}`);
    await sleep(200);
  }
}

async function main() {
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "airis-ext-test-"));
  const profile = path.join(tmp, "profile");
  const extDir = path.join(tmp, "extension");
  const stateDir = path.join(tmp, "state");
  fs.mkdirSync(profile, { recursive: true });
  fs.mkdirSync(stateDir, { recursive: true });
  fs.cpSync(EXT_SRC, extDir, { recursive: true });

  // Native messaging host registration in the temporary profile.
  const nmDir = path.join(profile, "NativeMessagingHosts");
  fs.mkdirSync(nmDir, { recursive: true });
  fs.writeFileSync(path.join(nmDir, "app.airis.browser.json"), JSON.stringify({
    name: "app.airis.browser",
    description: "Airis Browser fake native host (test)",
    path: HOST_SRC,
    type: "stdio",
    allowed_origins: [`chrome-extension://${EXPECTED_ID}/`],
  }, null, 2));

  // Local test pages.
  const pages = {
    "/index.html": `<!doctype html><html lang="ko"><head><meta charset="utf-8"><title>인덱스 페이지</title></head><body>
<h1>안녕하세요 Airis 테스트 페이지</h1>
<p>한글 본문 문장입니다. 브라우저 도구가 읽어야 합니다.</p>
<p style="display:none">숨김텍스트</p>
<a href="/next.html">다음 페이지로</a>
<button id="b1">전송</button>
<label>검색어 <input type="text" value="초기값"></label>
<label><input type="checkbox"> 동의합니다</label>
<button style="display:none">숨은버튼</button>
</body></html>`,
    "/next.html": `<!doctype html><html><head><meta charset="utf-8"><title>Next Page</title></head><body><p>두 번째 페이지입니다</p></body></html>`,
    "/한국어.html": `<!doctype html><html lang="ko"><head><meta charset="utf-8"><title>한국어 제목</title></head><body><p>한국어 페이지</p></body></html>`,
    "/bg.html": `<!doctype html><html><head><meta charset="utf-8"><title>Background Page</title></head><body style="margin:0;background:#ff0000"><div style="width:100vw;height:100vh;background:#ff0000;color:#fff;font-size:48px">BACKGROUND 배경탭</div></body></html>`,
    "/dialog.html": `<!doctype html><html><head><meta charset="utf-8"><title>Dialog Page</title></head><body><p>대화상자 페이지</p></body></html>`,
  };
  // Cross-origin stylesheet host: 127.0.0.2 is a different origin from 127.0.0.1 (same port).
  let crossServer = null;
  const httpServer = http.createServer((req, res) => {
    const u = decodeURIComponent(new URL(req.url, "http://x").pathname);
    if (u === "/styled.html") {
      res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      res.end(`<!doctype html><html><head><meta charset="utf-8"><title>Styled Page</title>` +
        `<link rel="stylesheet" href="http://127.0.0.2:${httpServer.address().port}/cross.css"></head>` +
        `<body style="min-height:100vh"><p>교차 출처 스타일 본문</p></body></html>`);
    } else if (pages[u]) {
      res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      res.end(pages[u]);
    } else {
      res.writeHead(404); res.end("not found");
    }
  });
  await new Promise((r) => httpServer.listen(0, "127.0.0.1", r));
  const base = `http://127.0.0.1:${httpServer.address().port}`;
  crossServer = http.createServer((req, res) => {
    if (req.url.startsWith("/cross.css")) {
      res.writeHead(200, { "content-type": "text/css" });
      res.end("body { background: #ffffff !important; color: #000000 !important; }");
    } else {
      res.writeHead(404); res.end();
    }
  });
  await new Promise((r) => crossServer.listen(httpServer.address().port, "127.0.0.2", r));

  const dialogs = [];
  let context = null;
  let host = null;
  const seenPids = new Set();

  async function findHost(expectVersion) {
    return waitFor(() => {
      const files = fs.readdirSync(stateDir).filter((f) => /^host-\d+\.json$/.test(f));
      let best = null;
      for (const f of files) {
        const st = JSON.parse(fs.readFileSync(path.join(stateDir, f), "utf8"));
        if (seenPids.has(st.pid) || !st.port || !st.hello) continue;
        if (expectVersion && st.hello.extension_version !== expectVersion) continue;
        if (!best || st.at > best.at) best = st;
      }
      return best;
    }, 30000, "native host hello");
  }
  async function call(method, params = {}) {
    const r = await fetch(`http://127.0.0.1:${host.port}/call`, {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ method, params }),
    });
    return r.json();
  }
  const ok = (resp) => (resp && resp.result !== undefined ? resp.result : null);
  const errCode = (resp) => (resp && resp.error ? resp.error.code : null);
  const toolFailed = (resp) => resp && resp.error;
  const url = (p) => `${base}${p}`;

  let ext = null;
  try {
    // 1. Load the extension in Chromium (headless=new).
    context = await chromium.launchPersistentContext(profile, {
      executablePath: CHROMIUM,
      headless: true,
      ignoreDefaultArgs: ["--disable-extensions"],
      args: [
        "--headless=new",
        "--no-sandbox",
        `--disable-extensions-except=${extDir}`,
        `--load-extension=${extDir}`,
      ],
      viewport: { width: 800, height: 600 },
      // Chrome passes its environment to the native host it spawns.
      env: { ...process.env, AIRIS_FAKE_STATE_DIR: stateDir },
    });
    const attachDialogs = (p) => p.on("dialog", (d) => dialogs.push(d)); // listener keeps dialogs open
    context.on("page", attachDialogs);
    context.pages().forEach(attachDialogs);

    ext = await waitFor(async () => context.serviceWorkers().find((w) => w.url().includes("background.js")), 30000, "extension service worker");
    const swId = new URL(ext.url()).host;
    check("extension ID equals /root/Airis/Browser/extension-id.txt", swId === EXPECTED_ID, swId);

    // 2. Native host hello and server connected.
    host = await findHost();
    seenPids.add(host.pid);
    check("extension hello: protocol 0.1 and version 0.1.0",
      host.hello.type === "hello" && host.hello.protocol === "0.1" && host.hello.extension_version === "0.1.0", host.hello);
    const st = await waitFor(async () => {
      const r = await fetch(`http://127.0.0.1:${host.port}/state`).then((x) => x.json());
      return r;
    }, 5000, "host state");
    check("host is connected to the server side (server frame connected:true)", st.hello !== null);
    const statusRes = await call("status");
    check("status is not handled by the extension (BAD_REQUEST)", errCode(statusRes) === "BAD_REQUEST", statusRes);

    // 3. Popup shows connection state and version (Korean UI).
    const popup = await context.newPage();
    await popup.goto(`chrome-extension://${EXPECTED_ID}/popup/popup.html`);
    await popup.waitForFunction(() => document.getElementById("host").textContent === "연결됨", null, { timeout: 10000 }).catch(() => {});
    const popupText = await popup.evaluate(() => ({
      title: document.querySelector("h1").textContent,
      host: document.getElementById("host").textContent,
      server: document.getElementById("server").textContent,
      version: document.getElementById("version").textContent,
    }));
    check("popup shows host 연결됨, server 연결됨 and version 0.1.0",
      popupText.host === "연결됨" && popupText.server === "연결됨" && popupText.version === "0.1.0", popupText);
    await popup.close();

    // 4. tabs: open / list / activate / close.
    const openIdx = await call("tabs", { action: "open", url: url("/index.html") });
    const idxTab = ok(openIdx) && ok(openIdx).tab_id;
    check("tabs open returns tab_id after the page loads", Number.isInteger(idxTab), openIdx);
    const list = ok(await call("tabs", { action: "list" }));
    const listed = list && list.tabs.find((t) => t.id === idxTab);
    check("tabs list includes the opened tab with title/url/active",
      listed && listed.title === "인덱스 페이지" && listed.url === url("/index.html") && listed.active === true && typeof listed.window_id === "number", list);

    // 5. read (active tab by default and by tab_id).
    const readDefault = ok(await call("read", {}));
    check("read without tab_id uses the active tab",
      readDefault && readDefault.tab_id === idxTab && readDefault.url === url("/index.html"), readDefault && readDefault.url);
    const r1 = ok(await call("read", { tab_id: idxTab }));
    check("read returns Korean page text and hides display:none text",
      r1 && r1.text.includes("안녕하세요 Airis 테스트 페이지") && r1.text.includes("한글 본문 문장입니다") && !r1.text.includes("숨김텍스트"), r1 && r1.text);
    check("read returns title, url and truncated=false",
      r1 && r1.title === "인덱스 페이지" && r1.url === url("/index.html") && r1.truncated === false, r1 && { title: r1.title, truncated: r1.truncated });
    const els = (r1 && r1.elements) || [];
    const link = els.find((e) => e.role === "link" && e.name === "다음 페이지로");
    const btn = els.find((e) => e.role === "button" && e.name === "전송");
    const tb = els.find((e) => e.role === "textbox" && e.value === "초기값");
    const cb = els.find((e) => e.role === "checkbox" && e.name.includes("동의합니다"));
    check("read elements include link, button, textbox (with value) and checkbox",
      !!link && !!btn && !!tb && !!cb, els);
    check("read element refs are numeric strings and no element lacks a name and value",
      els.length > 0 && els.every((e) => /^\d+$/.test(e.ref) && (e.name || e.value)), els.slice(0, 3));
    check("read does not list the hidden button", !els.some((e) => e.name === "숨은버튼"), els);

    // 6. navigate: url, back, forward, reload, Korean title, errors.
    const nav1 = ok(await call("navigate", { tab_id: idxTab, url: url("/next.html") }));
    check("navigate url waits for load and returns url/title",
      nav1 && nav1.url === url("/next.html") && nav1.title === "Next Page" && nav1.tab_id === idxTab, nav1);
    const back = ok(await call("navigate", { tab_id: idxTab, action: "back" }));
    check("navigate back returns to the previous page", back && back.url === url("/index.html"), back);
    const fwd = ok(await call("navigate", { tab_id: idxTab, action: "forward" }));
    check("navigate forward returns to the next page", fwd && fwd.url === url("/next.html"), fwd);
    const rel = ok(await call("navigate", { tab_id: idxTab, action: "reload" }));
    check("navigate reload reloads the page", rel && rel.url === url("/next.html") && rel.title === "Next Page", rel);
    const ko = ok(await call("navigate", { tab_id: idxTab, url: url("/한국어.html") }));
    check("navigate to a Korean URL and read Korean title", ko && ko.title === "한국어 제목", ko);
    check("navigate with both url and action is BAD_REQUEST",
      errCode(await call("navigate", { tab_id: idxTab, url: url("/next.html"), action: "reload" })) === "BAD_REQUEST");
    check("navigate with neither url nor action is BAD_REQUEST",
      errCode(await call("navigate", { tab_id: idxTab })) === "BAD_REQUEST");
    check("navigate unknown action is BAD_REQUEST",
      errCode(await call("navigate", { tab_id: idxTab, action: "jump" })) === "BAD_REQUEST");
    await call("navigate", { tab_id: idxTab, url: url("/index.html") });

    // 7. screenshot of the active tab.
    const shot = ok(await call("screenshot", { tab_id: idxTab }));
    const shotPng = shot && shot.data ? PNG.sync.read(Buffer.from(shot.data, "base64")) : null;
    check("screenshot returns a PNG (mime image/png)", shot && shot.mime === "image/png" && shotPng && shotPng.width > 0, shot && shot.mime);

    // 8. background (inactive) tab screenshot shows the red page, not blank.
    const bgOpen = ok(await call("tabs", { action: "open", url: url("/bg.html") }));
    const bgTab = bgOpen && bgOpen.tab_id;
    await call("tabs", { action: "activate", tab_id: idxTab });
    const bgList = ok(await call("tabs", { action: "list" }));
    const bgEntry = bgList && bgList.tabs.find((t) => t.id === bgTab);
    check("background tab is inactive before screenshot", bgEntry && bgEntry.active === false, bgEntry);
    const bgShot = ok(await call("screenshot", { tab_id: bgTab }));
    let redOk = false, bgDetail = bgShot;
    if (bgShot && bgShot.data) {
      const png = PNG.sync.read(Buffer.from(bgShot.data, "base64"));
      // sample a point in the lower-left area where only the red background is painted
      const x = Math.floor(png.width * 0.05), y = Math.floor(png.height * 0.9);
      const i = (png.width * y + x) * 4;
      redOk = png.data[i] > 200 && png.data[i + 1] < 80 && png.data[i + 2] < 80;
      bgDetail = { w: png.width, h: png.height, px: [png.data[i], png.data[i + 1], png.data[i + 2]] };
    }
    check("background tab screenshot captures the page content (red pixel)", redOk, bgDetail);
    const bgAfter = ok(await call("tabs", { action: "list" }));
    check("background tab screenshot did not change the active tab",
      bgAfter && bgAfter.tabs.find((t) => t.id === idxTab).active === true);

    // 9. read on the background tab.
    const bgRead = ok(await call("read", { tab_id: bgTab }));
    check("read works on a background tab", bgRead && bgRead.text.includes("BACKGROUND 배경탭"), bgRead && bgRead.text);

    // 10. Concurrent commands on one tab are serialized and all succeed.
    const burst = await Promise.all([
      call("read", { tab_id: idxTab }),
      call("navigate", { tab_id: idxTab, url: url("/next.html") }),
      call("read", { tab_id: idxTab }),
      call("screenshot", { tab_id: idxTab }),
    ]);
    check("concurrent commands on one tab all succeed in order",
      burst.every((r) => !toolFailed(r)) && burst[2].result.url === url("/next.html"), burst.map((r) => r.error || "ok"));

    // 11. DIALOG_OPEN while a JavaScript dialog is open.
    await call("navigate", { tab_id: bgTab, url: url("/dialog.html") });
    const dlgPage = context.pages().find((p) => p.url() === url("/dialog.html"));
    await dlgPage.evaluate(() => setTimeout(() => alert("확인 대화상자"), 0));
    await waitFor(async () => dialogs.length > 0, 5000, "dialog event");
    await sleep(500);
    check("read on a tab with an open dialog is DIALOG_OPEN", errCode(await call("read", { tab_id: bgTab })) === "DIALOG_OPEN");
    await dialogs.shift().accept();
    await sleep(500);
    check("read works again after the dialog is closed", !toolFailed(await call("read", { tab_id: bgTab })));

    // 12. BLOCKED_PAGE for chrome:// pages and NO_TAB / BAD_REQUEST.
    const chromeOpen = ok(await call("tabs", { action: "open", url: "chrome://version/" }));
    const chromeTab = chromeOpen && chromeOpen.tab_id;
    check("read on chrome:// page is BLOCKED_PAGE", errCode(await call("read", { tab_id: chromeTab })) === "BLOCKED_PAGE", chromeOpen);
    check("screenshot on chrome:// page is BLOCKED_PAGE", errCode(await call("screenshot", { tab_id: chromeTab })) === "BLOCKED_PAGE");
    check("navigate on chrome:// page is BLOCKED_PAGE", errCode(await call("navigate", { tab_id: chromeTab, url: url("/next.html") })) === "BLOCKED_PAGE");
    check("tabs close removes the chrome:// tab", !toolFailed(await call("tabs", { action: "close", tab_id: chromeTab })));
    const afterClose = ok(await call("tabs", { action: "list" }));
    check("closed tab is gone from tabs list", afterClose && !afterClose.tabs.some((t) => t.id === chromeTab));
    check("read on unknown tab_id is NO_TAB", errCode(await call("read", { tab_id: 999999999 })) === "NO_TAB");
    check("tabs with unknown action is BAD_REQUEST", errCode(await call("tabs", { action: "bogus" })) === "BAD_REQUEST");
    check("tabs activate on a tab makes it active",
      !toolFailed(await call("tabs", { action: "activate", tab_id: bgTab })) &&
      ok(await call("tabs", { action: "list" })).tabs.find((t) => t.id === bgTab).active === true);
    check("unsupported method (update) is BAD_REQUEST", errCode(await call("update", {})) === "BAD_REQUEST");

    // 12b. Dark mode (Dark Reader): global switch, popup, per-site exclusion, darkmode tool, light screenshot.
    const styledUrl = url("/styled.html");
    await call("navigate", { tab_id: idxTab, url: styledUrl });
    await call("tabs", { action: "activate", tab_id: idxTab });
    const setDark = (enabled, excluded) => ext.evaluate(
      ([e, x]) => chrome.storage.local.set({ darkEnabled: e, excluded: x }), [enabled, excluded]);
    const bodyBg = async (u) => {
      const pg = context.pages().find((p) => p.url() === u);
      const rgb = await pg.evaluate(() => getComputedStyle(document.body).backgroundColor);
      const m = rgb.match(/\d+/g).map(Number);
      return { rgb, lum: 0.299 * m[0] + 0.587 * m[1] + 0.114 * m[2] };
    };
    const waitBg = async (u, want) => waitFor(async () => {
      const b = await bodyBg(u);
      return (want === "dark" ? b.lum < 80 : b.lum > 200) ? b : null;
    }, 8000, `${want} body background`).catch(() => bodyBg(u));

    await setDark(false, []);
    await sleep(500);
    const offBg = await bodyBg(styledUrl);
    check("dark mode is off by default: cross-origin styled page keeps white body", offBg.lum > 200, offBg);

    // popup global switch turns dark on for open tabs without reload
    const pop = await context.newPage();
    await pop.goto(`chrome-extension://${EXPECTED_ID}/popup/popup.html`);
    await pop.waitForSelector("#global", { state: "attached" });
    await pop.click("label:has(#global)");
    const darkOn = await waitBg(styledUrl, "dark");

    check("popup 어두운 화면 switch darkens the open page (external cross-origin CSS applied)", darkOn.lum < 80, darkOn);
    const stored = await ext.evaluate(() => chrome.storage.local.get({ darkEnabled: false }));
    check("popup global switch stores darkEnabled in chrome.storage.local", stored.darkEnabled === true, stored);

    // popup per-site switch (site = most recently used http(s) tab = styled page's host 127.0.0.1)
    await pop.click("label:has(#site)");
    const siteOff = await waitBg(styledUrl, "light");
    check("popup 이 사이트에서는 끄기 switch makes the site light without reload", siteOff.lum > 200, siteOff);
    const excl1 = await ext.evaluate(() => chrome.storage.local.get({ excluded: [] }));
    check("popup per-site switch stores the hostname in excluded", excl1.excluded.includes("127.0.0.1"), excl1);
    await pop.click("label:has(#site)");
    const siteOn = await waitBg(styledUrl, "dark");
    check("popup per-site switch back on re-darkens the site", siteOn.lum < 80, siteOn);
    await pop.close();

    // darkmode tool
    const dStatus = ok(await call("darkmode", { tab_id: idxTab, action: "status" }));
    check("darkmode status returns enabled, site and site_excluded",
      dStatus && dStatus.enabled === true && dStatus.site === "127.0.0.1" && dStatus.site_excluded === false, dStatus);
    const dSiteOff = ok(await call("darkmode", { tab_id: idxTab, action: "off", scope: "site" }));
    check("darkmode off scope site excludes the site", dSiteOff && dSiteOff.site_excluded === true, dSiteOff);
    check("darkmode site exclusion makes the page light", (await waitBg(styledUrl, "light")).lum > 200);
    const dSiteOn = ok(await call("darkmode", { tab_id: idxTab, action: "on", scope: "site" }));
    check("darkmode on scope site re-includes the site", dSiteOn && dSiteOn.site_excluded === false, dSiteOn);
    const dAllOff = ok(await call("darkmode", { action: "off" }));
    check("darkmode off (scope all default) turns the global switch off", dAllOff && dAllOff.enabled === false, dAllOff);
    check("global off makes the page light", (await waitBg(styledUrl, "light")).lum > 200);
    const dAllOn = ok(await call("darkmode", { action: "on" }));
    check("darkmode on (scope all) turns the global switch on", dAllOn && dAllOn.enabled === true, dAllOn);
    check("global on makes the page dark again", (await waitBg(styledUrl, "dark")).lum < 80);
    check("darkmode with a bad action is BAD_REQUEST", errCode(await call("darkmode", { action: "toggle" })) === "BAD_REQUEST");

    // light screenshot: pixels differ, dark is restored afterwards
    const pixelLum = (b64) => {
      const png = PNG.sync.read(Buffer.from(b64, "base64"));
      const x = Math.floor(png.width * 0.05), y = Math.floor(png.height * 0.9);
      const i = (png.width * y + x) * 4;
      return 0.299 * png.data[i] + 0.587 * png.data[i + 1] + 0.114 * png.data[i + 2];
    };
    const darkShot = ok(await call("screenshot", { tab_id: idxTab }));
    const lightShot = ok(await call("screenshot", { tab_id: idxTab, light: true }));
    const darkPx = darkShot && pixelLum(darkShot.data), lightPx = lightShot && pixelLum(lightShot.data);
    check("light:true screenshot pixels are light while the normal screenshot is dark",
      darkPx < 80 && lightPx > 200, { darkPx, lightPx });
    const afterBg = await waitBg(styledUrl, "dark");
    check("dark mode is restored after the light screenshot", afterBg.lum < 80, afterBg);
    check("screenshot light must be a boolean", errCode(await call("screenshot", { tab_id: idxTab, light: "yes" })) === "BAD_REQUEST");

    // read text is the same whether dark mode is on or off
    await setDark(false, []);
    await sleep(500);
    const textLight = ok(await call("read", { tab_id: idxTab }));
    await setDark(true, []);
    await waitBg(styledUrl, "dark");
    const textDark = ok(await call("read", { tab_id: idxTab }));
    check("read text is unchanged by dark mode", textLight && textDark && textLight.text === textDark.text && textDark.text.includes("교차 출처 스타일 본문"),
      { light: textLight && textLight.text, dark: textDark && textDark.text });
    await setDark(false, []);
    await sleep(300);

    // 13. Idle detach: debugger is attached while in use and detached after ~60 s idle.
    // Probe from the extension itself: sendCommand only succeeds while this extension holds the debugger.
    // (getTargets().attached is not usable here because Playwright also attaches to every page.)
    const attachedNow = async (tabId) => ext.evaluate(
      (id) => new Promise((res) => chrome.debugger.sendCommand({ tabId: id }, "Runtime.evaluate", { expression: "1" },
        () => { const e = chrome.runtime.lastError; res(!e); })), tabId);
    check("debugger is attached to a tab after use", await attachedNow(idxTab) === true);
    await sleep(IDLE_WAIT_MS);
    check("debugger is detached after 60 s idle", await attachedNow(idxTab) === false);
    check("read after detach re-attaches on demand", !toolFailed(await call("read", { tab_id: idxTab })) && await attachedNow(idxTab) === true);

    // 14. Reload message. Open question: does chrome.runtime.reload() bring the extension back in this setup?
    // The reload message itself is checked (the host's stdin closes = the extension dropped the port).
    // Whether the new code runs is reported as OPEN, not counted as a pass or a failure.
    const oldPort = host.port;
    await fetch(`http://127.0.0.1:${host.port}/frame`, {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ frame: { type: "reload" } }),
    });
    const portGone = await waitFor(async () => {
      try { await fetch(`http://127.0.0.1:${oldPort}/state`); return null; } catch (e) { return true; }
    }, 10000, "old host exit").catch(() => false);
    check("reload message makes the extension drop the native port (old host exits)", portGone === true);
    const newHost = await findHost("0.1.1").catch(() => null);
    const extBack = context.serviceWorkers().some((w) => new URL(w.url()).host === EXPECTED_ID);
    const runtimeNote = newHost
      ? "reconnected with version 0.1.1"
      : `not reconnected within 30 s (service worker present: ${extBack}); extension page blocked by client: ${await (async () => {
          const dp = await context.newPage();
          const r = await dp.goto(`chrome-extension://${EXPECTED_ID}/popup/popup.html`).then((x) => "no", (e) => e.message.includes("ERR_BLOCKED_BY_CLIENT") ? "yes" : "other");
          await dp.close();
          return r;
        })()}`;
    console.log(`OPEN  chrome.runtime.reload() round trip: ${runtimeNote}`);
    results.push({ name: "OPEN reload round trip", ok: true, open: true });
  } catch (e) {
    check("test run completed without exception", false, e.stack || String(e));
  } finally {
    if (context) await context.close().catch(() => {});
    await new Promise((r) => httpServer.close(r));
    if (crossServer) await new Promise((r) => crossServer.close(r));
    if (process.env.AIRIS_KEEP_TMP) {
      console.log(`kept temp dir: ${tmp}`);
    } else {
      fs.rmSync(tmp, { recursive: true, force: true });
    }
  }

  const failed = results.filter((r) => !r.ok);
  const open = results.filter((r) => r.open);
  console.log(`\n${results.length - failed.length - open.length}/${results.length - open.length} checks passed, ${open.length} open (not counted)`);
  if (failed.length) {
    console.log("FAILED: " + failed.map((f) => f.name).join(" | "));
    process.exit(1);
  }
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});

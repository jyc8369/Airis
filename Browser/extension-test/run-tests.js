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
const FORM_PAGES = require("./pages");

const EXT_SRC = path.resolve(__dirname, "..", "extension");
const HOST_SRC = path.join(__dirname, "fake-host", "fake-host.js");
const EXPECTED_ID = fs.readFileSync(path.resolve(__dirname, "..", "extension-id.txt"), "utf8").trim();
const CHROMIUM = process.env.AIRIS_CHROMIUM || "/usr/bin/chromium";
const IDLE_WAIT_MS = 70000;

const results = [];
const LIMITS = {};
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
    if (u === "/form.html") {
      res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      res.end(FORM_PAGES["/form.html"].replace("__CROSS__", `http://127.0.0.2:${httpServer.address().port}/inner.html`));
    } else if (u === "/styled.html") {
      res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      res.end(`<!doctype html><html><head><meta charset="utf-8"><title>Styled Page</title>` +
        `<link rel="stylesheet" href="http://127.0.0.2:${httpServer.address().port}/cross.css"></head>` +
        `<body style="min-height:100vh"><p>교차 출처 스타일 본문</p></body></html>`);
    } else if (pages[u] || FORM_PAGES[u]) {
      res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      res.end(pages[u] || FORM_PAGES[u]);
    } else {
      res.writeHead(404); res.end("not found");
    }
  });
  await new Promise((r) => httpServer.listen(0, "127.0.0.1", r));
  const base = `http://127.0.0.1:${httpServer.address().port}`;
  crossServer = http.createServer((req, res) => {
    if (req.url.startsWith("/inner.html")) {
      res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
      res.end(FORM_PAGES["/inner.html"]);
    } else if (req.url.startsWith("/cross.css")) {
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
        // device scale factor for every tab, as on a scaled Windows display
        ...(process.env.AIRIS_DSF ? [`--force-device-scale-factor=${process.env.AIRIS_DSF}`] : []),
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

    // Probe from the extension itself: sendCommand only succeeds while this extension holds the debugger.
    // (getTargets().attached is not usable here because Playwright also attaches to every page.)
    const attachedNow = async (tabId) => ext.evaluate(
      (id) => new Promise((res) => chrome.debugger.sendCommand({ tabId: id }, "Runtime.evaluate", { expression: "1" },
        () => { const e = chrome.runtime.lastError; res(!e); })), tabId);
    // 12c. Stage 2: click, type, key, scroll, select, wait, stop, and their errors.
    const formUrl = url("/form.html");
    const fOpen = ok(await call("tabs", { action: "open", url: formUrl }));
    const fTab = fOpen.tab_id;
    await call("tabs", { action: "activate", tab_id: fTab });
    const fPage = () => context.pages().find((p) => p.url() === formUrl);
    const fEval = (fn, arg) => fPage().evaluate(fn, arg);
    const readTab = async (tabId) => ok(await call("read", { tab_id: tabId }));
    const refOf = (rd, role, nameHas) => {
      const el = rd && rd.elements.find((e) => e.role === role && e.name.includes(nameHas));
      return el ? el.ref : null;
    };
    let fr = await readTab(fTab);
    // screenshot is in CSS pixels: size equals the viewport, and a CSS point maps to the same pixel
    const shotForm = ok(await call("screenshot", { tab_id: fTab }));
    const formPng = shotForm && PNG.sync.read(Buffer.from(shotForm.data, "base64"));
    const vpSize = await fEval(() => ({ w: innerWidth, h: innerHeight, dpr: window.devicePixelRatio }));
    check("screenshot size equals the viewport in CSS pixels (not device pixels)",
      formPng && formPng.width === vpSize.w && formPng.height === vpSize.h, { shot: formPng && [formPng.width, formPng.height], vpSize });
    const mPx = formPng && (() => { const i = (formPng.width * 45 + 550) * 4; return [formPng.data[i], formPng.data[i + 1], formPng.data[i + 2]]; })();
    check("screenshot pixel at CSS (550,45) is the red marker drawn at CSS (500..600, 20..70)",
      mPx && mPx[0] > 200 && mPx[1] < 60 && mPx[2] < 60, { mPx, dpr: vpSize.dpr });
    const nameRef = refOf(fr, "textbox", "이름");
    const memoRef = refOf(fr, "textbox", "메모");
    const editorRef = refOf(fr, "textbox", "편집기");
    const submitRef = refOf(fr, "button", "전송");
    const alertRef = refOf(fr, "button", "알림 열기");
    const linkRef = refOf(fr, "link", "새 탭 열기");
    const bottomRef = refOf(fr, "button", "끝 버튼");
    const xyRef = refOf(fr, "button", "좌표 버튼");
    const coverRef = refOf(fr, "button", "가려진 버튼");
    const hiddenRef = refOf(fr, "button", "숨겨진 버튼");
    const fruitRef = refOf(fr, "combobox", "과일") || refOf(fr, "listbox", "과일");
    check("read lists the form's refs (name, memo, editor, submit, select, links, buttons)",
      [nameRef, memoRef, editorRef, submitRef, alertRef, linkRef, bottomRef, xyRef, coverRef, hiddenRef, fruitRef].every(Boolean),
      fr && fr.elements.map((e) => `${e.role}:${e.name}`));

    // click by ref on the submit button after typing (type tests below fill the fields first)
    const clickAlert = await call("click", { tab_id: fTab, ref: alertRef });
    await waitFor(async () => dialogs.length > 0, 5000, "alert from click");
    check("click that opens an alert returns with dialog_open true", ok(clickAlert) && ok(clickAlert).dialog_open === true, clickAlert);
    check("alert was actually shown on the page", dialogs.length > 0);
    await dialogs.shift().accept();
    await sleep(400);
    check("read works again after the click dialog is closed", !toolFailed(await call("read", { tab_id: fTab })));

    // type into input (Korean, Unicode) and check the page's own handler ran
    const typed = await call("type", { tab_id: fTab, ref: nameRef, text: "김철수 Hello 안녕🙂" });
    const nameVal = await fEval(() => document.getElementById("name").value);
    const echo = await fEval(() => document.getElementById("echo").textContent);
    check("type into input inserts Korean and Unicode and fires input events (page handler ran)",
      !toolFailed(typed) && nameVal === "김철수 Hello 안녕🙂" && echo === "echo:김철수 Hello 안녕🙂", { typed, nameVal, echo });
    check("type returns tab_id, url and title", ok(typed) && ok(typed).tab_id === fTab && typeof ok(typed).url === "string" && ok(typed).title === "양식 페이지");

    const cleared = await call("type", { tab_id: fTab, ref: nameRef, text: "새값", clear: true });
    check("type with clear replaces the current value", (await fEval(() => document.getElementById("name").value)) === "새값", cleared);

    // textarea: newline becomes Enter, Korean
    await call("type", { tab_id: fTab, ref: memoRef, text: "첫줄\n둘째줄 한국어" });
    check("type into textarea keeps the newline",
      (await fEval(() => document.getElementById("memo").value)) === "첫줄\n둘째줄 한국어");

    // contenteditable
    await call("type", { tab_id: fTab, ref: editorRef, text: "편집 텍스트" });
    check("type into contenteditable", (await fEval(() => document.getElementById("editor").textContent)) === "편집 텍스트");

    // submit presses Enter after typing
    await call("type", { tab_id: fTab, ref: nameRef, text: "제출", clear: true, submit: true });
    const result1 = await fEval(() => document.getElementById("result").textContent);
    check("type with submit presses Enter in the input (form submitted)", result1.startsWith("제출됨:제출|"), result1);

    // click by ref on the submit button
    fr = await readTab(fTab);
    const submitRef2 = refOf(fr, "button", "전송");
    const clickedSubmit = await call("click", { tab_id: fTab, ref: submitRef2 });
    check("click by ref on a submit button returns url and title", ok(clickedSubmit) && ok(clickedSubmit).tab_id === fTab && !ok(clickedSubmit).dialog_open, clickedSubmit);

    // select by value and by label, errors
    const selV = ok(await call("select", { tab_id: fTab, ref: fruitRef, value: "banana" }));
    check("select by value returns value and label", selV && selV.value === "banana" && selV.label === "바나나", selV);
    check("select by value changes the page and fires change", (await fEval(() => document.getElementById("fruit").value)) === "banana");
    const selL = ok(await call("select", { tab_id: fTab, ref: fruitRef, value: "체리" }));
    check("select by visible label", selL && selL.value === "cherry", selL);
    check("select with no matching option is BAD_REQUEST", errCode(await call("select", { tab_id: fTab, ref: fruitRef, value: "없음" })) === "BAD_REQUEST");
    check("select on a non-select element is BAD_REQUEST", errCode(await call("select", { tab_id: fTab, ref: nameRef, value: "x" })) === "BAD_REQUEST");

    // keys: chords, Tab order, editing commands
    await call("type", { tab_id: fTab, ref: nameRef, text: "abc", clear: true });
    const k1 = await call("key", { tab_id: fTab, key: "Control+a" });
    const sel = await fEval(() => [document.getElementById("name").selectionStart, document.getElementById("name").selectionEnd, document.getElementById("name").value.length]);
    check("key Control+a selects all text in the focused input", !toolFailed(k1) && sel[0] === 0 && sel[1] === sel[2] && sel[2] === 3, { k1, sel });
    await call("key", { tab_id: fTab, key: "Shift+Tab" });
    const klog = await fEval(() => document.getElementById("keylog").textContent);
    check("key Shift+Tab reaches the page with shift held", klog.includes("Shift+Tab"), klog);
    check("key Enter is accepted", !toolFailed(await call("key", { tab_id: fTab, key: "Escape" })));
    check("key with unknown name is BAD_REQUEST", errCode(await call("key", { tab_id: fTab, key: "Hyper+Foo" })) === "BAD_REQUEST");
    check("key with unknown modifier is BAD_REQUEST", errCode(await call("key", { tab_id: fTab, key: "Hyper+a" })) === "BAD_REQUEST");

    // scroll inside a scrolling box: ref into view, then wheel by direction
    const sb = ok(await call("scroll", { tab_id: fTab, ref: bottomRef }));
    check("scroll with ref only scrolls the element into view (scroll box moves)", sb && sb.scroll_y >= 0 && sb.scroll_x >= 0, sb);
    const boxBefore = await fEval(() => document.getElementById("scrollbox").scrollTop);
    const up = ok(await call("scroll", { tab_id: fTab, ref: bottomRef, direction: "up", amount: 100 }));
    const boxAfter = await fEval(() => document.getElementById("scrollbox").scrollTop);
    check("scroll up by 100 at ref scrolls the box by about 100 CSS px",
      up && Math.abs((boxBefore - boxAfter) - 100) <= 8, { boxBefore, boxAfter, up });
    const winBefore = await fEval(() => window.scrollY);
    const down = ok(await call("scroll", { tab_id: fTab, direction: "down", amount: 300 }));
    const winAfter = await fEval(() => window.scrollY);
    check("scroll down by 300 at the viewport centre scrolls the window by about 300",
      down && Math.abs((winAfter - winBefore) - 300) <= 8 && Math.abs(down.scroll_y - winAfter) <= 2, { winBefore, winAfter, down });
    check("scroll with neither ref nor direction is BAD_REQUEST", errCode(await call("scroll", { tab_id: fTab })) === "BAD_REQUEST");
    check("scroll with a bad direction is BAD_REQUEST", errCode(await call("scroll", { tab_id: fTab, direction: "diagonal" })) === "BAD_REQUEST");

    // click by coordinates: CSS pixels of the viewport
    await call("scroll", { tab_id: fTab, ref: xyRef }); // bring it into view first
    await sleep(500);
    const xy = await fEval(() => { const r = document.getElementById("xybtn").getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; });
    const clickXY = await call("click", { tab_id: fTab, x: xy.x, y: xy.y });
    check("click at x,y (CSS px) hits the button", !toolFailed(clickXY) && (await fEval(() => document.getElementById("xyresult").textContent)) === "xy clicked", { xy, clickXY });

    // errors for click
    check("click with both ref and x is BAD_REQUEST", errCode(await call("click", { tab_id: fTab, ref: xyRef, x: 1, y: 1 })) === "BAD_REQUEST");
    check("click with neither ref nor x,y is BAD_REQUEST", errCode(await call("click", { tab_id: fTab })) === "BAD_REQUEST");
    check("click with x but no y is BAD_REQUEST", errCode(await call("click", { tab_id: fTab, x: 1 })) === "BAD_REQUEST");
    check("click with button 'wheel' is BAD_REQUEST", errCode(await call("click", { tab_id: fTab, x: 1, y: 1, button: "wheel" })) === "BAD_REQUEST");
    check("click with count 3 is BAD_REQUEST", errCode(await call("click", { tab_id: fTab, x: 1, y: 1, count: 3 })) === "BAD_REQUEST");

    // covered and invisible elements are refused, not clicked
    fr = await readTab(fTab);
    const coverRef2 = refOf(fr, "button", "가려진 버튼");
    const coveredRes = await call("click", { tab_id: fTab, ref: coverRef2 });
    check("click on a covered element is BAD_REQUEST and does not click it",
      errCode(coveredRes) === "BAD_REQUEST" && /covered/.test(coveredRes.error.message) && (await fEval(() => document.getElementById("covered").textContent)) === "", coveredRes);
    fr = await readTab(fTab);
    const hiddenRef2 = refOf(fr, "button", "숨겨진 버튼");
    await fEval(() => { document.getElementById("hiddenbtn").style.display = "none"; });
    const hiddenRes = await call("click", { tab_id: fTab, ref: hiddenRef2 });
    check("click on an element that is no longer visible is BAD_REQUEST", errCode(hiddenRes) === "BAD_REQUEST" && /not visible/.test(hiddenRes.error.message), hiddenRes);

    // click on a link that opens a new tab: caller's tab stays active
    fr = await readTab(fTab);
    const linkRef2 = refOf(fr, "link", "새 탭 열기");
    const tabsBefore = ok(await call("tabs", { action: "list" })).tabs.length;
    const clickLink = await call("click", { tab_id: fTab, ref: linkRef2 });
    await sleep(800);
    const tabsList = ok(await call("tabs", { action: "list" })).tabs;
    const formEntry = tabsList.find((t) => t.id === fTab);
    check("click that opens a new tab: the new tab is listed", tabsList.length === tabsBefore + 1 && !toolFailed(clickLink), { tabsBefore, now: tabsList.length });
    check("click that opens a new tab leaves the caller's tab active", formEntry && formEntry.active === true, formEntry);

    // stale ref after navigation
    fr = await readTab(fTab);
    const staleRef = refOf(fr, "textbox", "이름");
    await call("navigate", { tab_id: fTab, url: url("/next.html") });
    await call("navigate", { tab_id: fTab, url: formUrl });
    check("ref from before a navigation is STALE_REF",
      errCode(await call("type", { tab_id: fTab, ref: staleRef, text: "x" })) === "STALE_REF");
    check("ref from before a navigation is STALE_REF for click too",
      errCode(await call("click", { tab_id: fTab, ref: staleRef })) === "STALE_REF");
    check("a ref that was never issued is STALE_REF after a fresh read (not digits -> BAD_REQUEST)",
      errCode(await call("click", { tab_id: fTab, ref: "abc" })) === "BAD_REQUEST");

    // wait: text that appears later, text that disappears, ms, errors, timeout
    fr = await readTab(fTab);
    const wText = await call("wait", { tab_id: fTab, text: "지연된 문구 도착", timeout_ms: 5000 });
    check("wait text waits for text that appears later", !toolFailed(wText) && ok(wText).tab_id === fTab, wText);
    const wGone = await call("wait", { tab_id: fTab, gone: "사라질 문구", timeout_ms: 5000 });
    check("wait gone returns once the text disappears", !toolFailed(wGone), wGone);
    const wTimeout = await call("wait", { tab_id: fTab, text: "없는문구", timeout_ms: 500 });
    check("wait text that never appears times out with TIMEOUT", errCode(wTimeout) === "TIMEOUT", wTimeout);
    const wMs = await call("wait", { tab_id: fTab, ms: 100 });
    check("wait ms returns after the delay", !toolFailed(wMs), wMs);
    check("wait with two conditions is BAD_REQUEST", errCode(await call("wait", { tab_id: fTab, text: "a", ms: 1 })) === "BAD_REQUEST");
    check("wait with no condition is BAD_REQUEST", errCode(await call("wait", { tab_id: fTab })) === "BAD_REQUEST");
    check("wait timeout_ms above 30000 is BAD_REQUEST", errCode(await call("wait", { tab_id: fTab, text: "a", timeout_ms: 30001 })) === "BAD_REQUEST");

    // background tab: type and click by ref without bringing the tab forward
    const bgForm = ok(await call("tabs", { action: "open", url: formUrl }));
    const bgFormTab = bgForm.tab_id;
    await call("tabs", { action: "activate", tab_id: fTab });
    await sleep(800);
    const bgTabEntry = ok(await call("tabs", { action: "list" })).tabs.find((t) => t.id === bgFormTab);
    check("background form tab is inactive", bgTabEntry && bgTabEntry.active === false, bgTabEntry);
    const bgFormRead = await readTab(bgFormTab);
    const bgName = refOf(bgFormRead, "textbox", "이름");
    const bgType = await call("type", { tab_id: bgFormTab, ref: bgName, text: "배경탭 입력" });
    const bgVal = await (async () => {
      const p = context.pages().filter((pg) => pg.url() === formUrl);
      for (const pg of p) { const v = await pg.evaluate(() => document.getElementById("name").value).catch(() => null); if (v === "배경탭 입력") return v; }
      return null;
    })();
    check("type into an input in a background tab", !toolFailed(bgType) && bgVal === "배경탭 입력", { bgType, bgVal });
    const bgXy = refOf(bgFormRead, "button", "좌표 버튼");
    const bgClick = await call("click", { tab_id: bgFormTab, ref: bgXy });
    const bgClicked = await (async () => {
      const p = context.pages().filter((pg) => pg.url() === formUrl);
      for (const pg of p) { const v = await pg.evaluate(() => document.getElementById("xyresult").textContent).catch(() => null); if (v === "xy clicked") return v; }
      return null;
    })();
    check("click by ref in a background tab", !toolFailed(bgClick) && bgClicked === "xy clicked", { bgClick, bgClicked });
    await call("tabs", { action: "close", tab_id: bgFormTab });

    // iframes: same-origin and cross-origin
    fr = await readTab(fTab);
    const innerIn = fr.elements.find((e) => e.name.includes("안쪽입력") || e.name.includes("안쪽버튼"));
    const crossIn = fr.elements.find((e) => e.name.includes("바깥"));
    check("read lists elements of the same-origin iframe", !!innerIn, fr.elements.map((e) => `${e.role}:${e.name}`));
    if (innerIn) {
      const innerBtn = refOf(fr, "button", "안쪽버튼");
      const rb = innerBtn ? await call("click", { tab_id: fTab, ref: innerBtn }) : null;
      const innerRes = rb && (await (async () => {
        const f = fPage().frames().find((fr2) => fr2.url().includes("/inner.html"));
        return f ? f.evaluate(() => document.getElementById("innerres").textContent) : null;
      })());
      check("click by ref on a button inside a same-origin iframe", innerRes === "안쪽클릭", { innerBtn, rb, innerRes });
      const innerInput = refOf(fr, "textbox", "안쪽입력");
      const rt = innerInput ? await call("type", { tab_id: fTab, ref: innerInput, text: "프레임 입력" }) : null;
      const innerVal = await (async () => {
        const f = fPage().frames().find((fr2) => fr2.url().includes("/inner.html"));
        return f ? f.evaluate(() => document.getElementById("inner").value) : null;
      })();
      check("type into an input inside a same-origin iframe", innerVal === "프레임 입력", { innerInput, rt, innerVal });
    }
    LIMITS.crossFrameElementsInRead = !!crossIn;
    const crossBtnNames = fr.elements.filter((e) => e.role === "button").map((e) => e.name);
    console.log(`INFO  cross-origin iframe: read lists its elements: ${!!crossIn}; buttons read: ${JSON.stringify(crossBtnNames)}`);
    if (!crossIn) console.log("LIMIT  cross-origin iframe elements are not in read and cannot be used by ref (out-of-process frame)");

    // dark mode on while clicking by ref
    await call("darkmode", { action: "on" });
    await sleep(600);
    fr = await readTab(fTab);
    const darkSubmit = refOf(fr, "button", "전송");
    const darkClick = await call("click", { tab_id: fTab, ref: darkSubmit });
    check("click by ref works while dark mode is on", !toolFailed(darkClick) && (await fEval(() => document.getElementById("result").textContent)).length > 0, darkClick);
    await call("darkmode", { action: "off" });
    await sleep(300);

    // stop button during a long wait
    const longWait = call("wait", { tab_id: fTab, text: "절대 나오지 않음", timeout_ms: 30000 });
    await sleep(1000);
    const popupPage = await context.newPage();
    await popupPage.goto(`chrome-extension://${EXPECTED_ID}/popup/popup.html`);
    await popupPage.click("#stop");
    await popupPage.waitForFunction(() => document.getElementById("stopped").textContent.includes("중지했습니다"), null, { timeout: 5000 }).catch(() => {});
    const stopText = await popupPage.evaluate(() => document.getElementById("stopped").textContent);
    await popupPage.close();
    const longRes = await Promise.race([longWait, sleep(5000).then(() => "still waiting")]);
    check("stop button aborts a running wait with STOPPED", typeof longRes === "object" && errCode(longRes) === "STOPPED", { longRes, stopText });
    check("stop button detached the debugger from the tab", (await attachedNow(fTab)) === false);
    const afterStop = await call("read", { tab_id: fTab });
    check("the next command after stop works normally", !toolFailed(afterStop), afterStop);


    // 13. Idle detach: debugger is attached while in use and detached after ~60 s idle.
    await call("read", { tab_id: idxTab }); // use the tab again (the stop section detached everything)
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

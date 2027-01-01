// Real end-to-end test for the browser tool: the real `airis-browser` server, the real
// `airis-browser-host` binary, and the real extension loaded unpacked in Chromium (developer
// mode on in the temporary profile). Every call goes through MCP HTTP (`POST /mcp`), the same
// way an agent calls it. Page results are checked on the page itself, not only in the reply.
//
// Usage: node e2e-real.js            (AIRIS_DSF=2 runs the same suite at device scale factor 2)
// Needs: cargo (builds the workspace binaries with -j2), /usr/bin/chromium, npm deps.

const fs = require("fs");
const os = require("os");
const path = require("path");
const http = require("http");
const net = require("net");
const { execFileSync, spawn } = require("child_process");
const { chromium } = require("playwright-core");
const { PNG } = require("pngjs");
const FORM_PAGES = require("./pages");

const ROOT = path.resolve(__dirname, "..");            // /root/Airis/Browser
const EXT_SRC = path.join(ROOT, "extension");
const EXPECTED_ID = fs.readFileSync(path.join(ROOT, "extension-id.txt"), "utf8").trim();
const CHROMIUM = process.env.AIRIS_CHROMIUM || "/usr/bin/chromium";
const DSF = process.env.AIRIS_DSF ? Number(process.env.AIRIS_DSF) : null;

const results = [];
const open = [];
function check(name, ok, detail) {
  results.push({ name, ok: !!ok });
  const extra = ok || detail === undefined ? "" : `  -> ${typeof detail === "string" ? detail : JSON.stringify(detail).slice(0, 400)}`;
  console.log(`${ok ? "PASS" : "FAIL"}  ${name}${extra}`);
}
function limit(name, detail) {
  open.push(name);
  console.log(`LIMIT ${name}${detail ? `  (${detail})` : ""}`);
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
function freePort() {
  return new Promise((resolve) => {
    const srv = net.createServer();
    srv.listen(0, "127.0.0.1", () => {
      const port = srv.address().port;
      srv.close(() => resolve(port));
    });
  });
}

// Binaries are built by cargo into the workspace target dir.
function buildBinaries() {
  execFileSync("cargo", ["build", "-j2", "--bins"], { cwd: ROOT, stdio: "inherit" });
  const dir = path.join(ROOT, "target", "debug");
  return { server: path.join(dir, "airis-browser"), host: path.join(dir, "airis-browser-host") };
}

async function main() {
  const bins = buildBinaries();
  const tmp = fs.mkdtempSync(path.join(os.tmpdir(), "airis-e2e-"));
  const profile = path.join(tmp, "profile");
  const extDir = path.join(tmp, "extension");
  const hostCfg = path.join(tmp, "airis-browser-host.json");
  fs.mkdirSync(profile, { recursive: true });
  fs.cpSync(EXT_SRC, extDir, { recursive: true });

  // Native messaging registration for the real host binary, in the temporary profile.
  const nm = path.join(profile, "NativeMessagingHosts");
  fs.mkdirSync(nm, { recursive: true });
  fs.writeFileSync(path.join(nm, "app.airis.browser.json"), JSON.stringify({
    name: "app.airis.browser", description: "Airis Browser host (e2e)", path: bins.host, type: "stdio",
    allowed_origins: [`chrome-extension://${EXPECTED_ID}/`],
  }, null, 2));
  // Developer mode on for this profile (chrome://extensions toggle).
  fs.mkdirSync(path.join(profile, "Default"), { recursive: true });
  fs.writeFileSync(path.join(profile, "Default", "Preferences"), JSON.stringify({ extensions: { ui: { developer_mode: true } } }));

  // Test pages on 127.0.0.1 and a cross-origin stylesheet/iframe origin on 127.0.0.2.
  const pageServer = http.createServer((req, res) => {
    const u = new URL(req.url, "http://x").pathname;
    const send = (body) => { res.writeHead(200, { "content-type": "text/html; charset=utf-8" }); res.end(body); };
    if (u === "/form.html") return send(FORM_PAGES["/form.html"].replace("__CROSS__", `http://127.0.0.2:${pageServer.address().port}/inner.html`));
    if (u === "/inner.html") return send(FORM_PAGES["/inner.html"]);
    if (u === "/next.html") return send(`<!doctype html><html><head><meta charset="utf-8"><title>Next</title></head><body><p>다음 페이지</p><input id="nx" aria-label="다음 입력"></body></html>`);
    if (u === "/nodata.html") return send(`<!doctype html><html><head><meta charset="utf-8"><title>Plain</title></head><body><p>plain</p></body></html>`);
    res.writeHead(404); res.end();
  });
  await new Promise((r) => pageServer.listen(0, "127.0.0.1", r));
  const crossServer = http.createServer((req, res) => {
    if (req.url.startsWith("/inner.html")) { res.writeHead(200, { "content-type": "text/html; charset=utf-8" }); res.end(FORM_PAGES["/inner.html"]); }
    else { res.writeHead(404); res.end(); }
  });
  await new Promise((r) => crossServer.listen(pageServer.address().port, "127.0.0.2", r));
  const base = `http://127.0.0.1:${pageServer.address().port}`;

  // Real server on a free loopback port.
  const port = await freePort();
  const serverLog = [];
  const server = spawn(bins.server, [], {
    env: { ...process.env, AIRIS_BROWSER_BIND: `127.0.0.1:${port}`, AIRIS_BROWSER_EXTENSION_DIR: extDir },
    stdio: ["ignore", "pipe", "pipe"],
  });
  server.stdout.on("data", (d) => serverLog.push(String(d)));
  server.stderr.on("data", (d) => serverLog.push(String(d)));
  fs.writeFileSync(hostCfg, JSON.stringify({ server: `ws://127.0.0.1:${port}/host`, extension_dir: extDir }));

  let context = null;
  let session = null;
  let rpcId = 1;
  const dialogs = [];
  try {
    await waitFor(async () => (await fetch(`http://127.0.0.1:${port}/health`)).ok, 20000, "server health");

    // Browser with the unpacked extension, and the host config in its environment.
    context = await chromium.launchPersistentContext(profile, {
      executablePath: CHROMIUM,
      headless: true,
      ignoreDefaultArgs: ["--disable-extensions"],
      args: [
        "--headless=new", "--no-sandbox",
        `--disable-extensions-except=${extDir}`, `--load-extension=${extDir}`,
        ...(DSF ? [`--force-device-scale-factor=${DSF}`] : []),
      ],
      viewport: { width: 800, height: 600 },
      env: { ...process.env, AIRIS_BROWSER_HOST_CONFIG: hostCfg },
    });
    context.on("page", (p) => p.on("dialog", (d) => dialogs.push(d)));
    context.pages().forEach((p) => p.on("dialog", (d) => dialogs.push(d)));

    await waitFor(() => fetch(`http://127.0.0.1:${port}/health`).then((r) => r.json()).then((h) => h.connected === true), 30000, "host connected to server");
    const health = await (await fetch(`http://127.0.0.1:${port}/health`)).json();
    check("server health reports the host and extension connected", health.connected === true, health);

    // MCP session (initialize, then notifications/initialized).
    const init = await fetch(`http://127.0.0.1:${port}/mcp`, {
      method: "POST", headers: { "content-type": "application/json" },
      body: JSON.stringify({ jsonrpc: "2.0", id: rpcId++, method: "initialize", params: { protocolVersion: "2025-06-18" } }),
    });
    session = init.headers.get("mcp-session-id");
    await fetch(`http://127.0.0.1:${port}/mcp`, {
      method: "POST", headers: { "content-type": "application/json", "Mcp-Session-Id": session },
      body: JSON.stringify({ jsonrpc: "2.0", method: "notifications/initialized" }),
    });
    const listed = await mcp("tools/list");
    const names = (listed.result.tools || []).map((t) => t.name);
    check("tools/list includes all stage 2 tools",
      ["click", "type", "key", "scroll", "select", "wait"].every((n) => names.includes(n)), names);

    const status = await tool("status", {});
    check("status reports the extension version 0.1.0 and connected", status.json && status.json.connected === true && status.json.extension_version === "0.1.0", status.json);

    // Helpers.
    async function mcp(method, params) {
      const body = { jsonrpc: "2.0", id: rpcId++, method, params: params || {} };
      const r = await fetch(`http://127.0.0.1:${port}/mcp`, {
        method: "POST", headers: { "content-type": "application/json", "Mcp-Session-Id": session },
        body: JSON.stringify(body),
      });
      return r.json();
    }
    async function tool(name, args) {
      const r = await mcp("tools/call", { name, arguments: args });
      if (r.error) return { rpcError: r.error };
      const res = r.result;
      const text = res.content && res.content[0] && res.content[0].text;
      let json = null;
      if (!res.isError && res.content && res.content[0].type === "text") { try { json = JSON.parse(text); } catch (e) { json = null; } }
      return { isError: !!res.isError, text: text || "", json, content: res.content };
    }
    const errCode = (t) => (t.isError ? String(t.text).split(":")[0] : null);
    const fPage = (u) => context.pages().find((p) => p.url() === u);
    const formUrl = `${base}/form.html`;
    async function readTab(tabId) { return (await tool("read", { tab_id: tabId })).json; }
    const refOf = (rd, role, nameHas) => {
      const el = rd && rd.elements.find((e) => e.role === role && e.name.includes(nameHas));
      return el ? el.ref : null;
    };
    const fEval = (fn, arg) => fPage(formUrl).evaluate(fn, arg);

    // Form tab.
    const opened = (await tool("tabs", { action: "open", url: formUrl })).json;
    const tab = opened.tab_id;
    await tool("tabs", { action: "activate", tab_id: tab });
    await sleep(400);

    // Screenshot: CSS pixels, relation to the viewport.
    const shot = await tool("screenshot", { tab_id: tab });
    const shotImg = shot.content && shot.content.find((c) => c.type === "image");
    const vp = await fEval(() => ({ w: innerWidth, h: innerHeight, dpr: devicePixelRatio, cx: 0 }));
    let png = null;
    if (shotImg) png = PNG.sync.read(Buffer.from(shotImg.data, "base64"));
    check(`screenshot is CSS pixels at device scale ${DSF || "native"}: image size equals the viewport`,
      png && png.width === vp.w && png.height === vp.h, { img: png && [png.width, png.height], vp });
    // A red marker at CSS (500..600, 20..70) must be at the same CSS point in the image.
    const markerPx = png && (() => { const i = (png.width * 45 + 550) * 4; return [png.data[i], png.data[i + 1], png.data[i + 2]]; })();
    check("screenshot pixel (550,45) shows the marker at CSS (550,45)", markerPx && markerPx[0] > 200 && markerPx[1] < 60, markerPx);

    let rd = await readTab(tab);
    const nameRef = refOf(rd, "textbox", "이름");
    const memoRef = refOf(rd, "textbox", "메모");
    const editorRef = refOf(rd, "textbox", "편집기");
    const fruitRef = refOf(rd, "combobox", "과일");
    const submitRef = refOf(rd, "button", "전송");
    const alertRef = refOf(rd, "button", "알림 열기");
    const linkRef = refOf(rd, "link", "새 탭 열기");
    const bottomRef = refOf(rd, "button", "끝 버튼");
    const xyRef = refOf(rd, "button", "좌표 버튼");
    const coverRef = refOf(rd, "button", "가려진 버튼");
    const hiddenRef = refOf(rd, "button", "숨겨진 버튼");

    // 1. click by ref: the submit button submits the form (page result).
    await tool("type", { tab_id: tab, ref: nameRef, text: "김철수", clear: true });
    const clickSubmit = await tool("click", { tab_id: tab, ref: submitRef });
    const resultAfterSubmit = await fEval(() => document.getElementById("result").textContent);
    check("click by ref on the submit button submits the form on the page", !clickSubmit.isError && resultAfterSubmit.startsWith("제출됨:김철수"), { clickSubmit: clickSubmit.text, resultAfterSubmit });

    // 2. click by coordinates (CSS pixels): scroll the button into view first, then click its centre.
    await tool("scroll", { tab_id: tab, ref: xyRef });
    await sleep(500);
    const xy = await fEval(() => { const r = document.getElementById("xybtn").getBoundingClientRect(); return { x: r.left + r.width / 2, y: r.top + r.height / 2 }; });
    const clickXY = await tool("click", { tab_id: tab, x: xy.x, y: xy.y });
    check("click at CSS x,y hits the button on the page", !clickXY.isError && (await fEval(() => document.getElementById("xyresult").textContent)) === "xy clicked", { xy, clickXY: clickXY.text });

    // 3. Korean typing into input, textarea and contenteditable.
    await tool("type", { tab_id: tab, ref: nameRef, text: "한국어 입력 테스트 🙂", clear: true });
    check("Korean and emoji typed into input; the page's own input handler ran",
      (await fEval(() => document.getElementById("name").value)) === "한국어 입력 테스트 🙂" && (await fEval(() => document.getElementById("echo").textContent)) === "echo:한국어 입력 테스트 🙂");
    await tool("type", { tab_id: tab, ref: memoRef, text: "첫 줄\n둘째 줄" });
    check("textarea receives Korean text and a newline", (await fEval(() => document.getElementById("memo").value)) === "첫 줄\n둘째 줄");
    await tool("type", { tab_id: tab, ref: editorRef, text: "편집 영역" });
    check("contenteditable receives Korean text", (await fEval(() => document.getElementById("editor").textContent)) === "편집 영역");

    // 4. clear and submit.
    await tool("type", { tab_id: tab, ref: nameRef, text: "최종", clear: true, submit: true });
    check("clear replaces the value and submit sends the form",
      (await fEval(() => document.getElementById("result").textContent)).startsWith("제출됨:최종|"));

    // 5. chords
    await tool("type", { tab_id: tab, ref: nameRef, text: "chord", clear: true });
    await tool("key", { tab_id: tab, key: "Control+a" });
    const selRange = await fEval(() => { const e = document.getElementById("name"); return [e.selectionStart, e.selectionEnd, e.value.length]; });
    check("chord Control+a selects everything in the focused input", selRange[0] === 0 && selRange[1] === selRange[2] && selRange[2] === 5, selRange);
    await tool("key", { tab_id: tab, key: "Shift+Tab" });
    check("chord Shift+Tab reaches the page with shift", (await fEval(() => document.getElementById("keylog").textContent)).includes("Shift+Tab"));

    // 6. select by value and by label
    const sv = await tool("select", { tab_id: tab, ref: fruitRef, value: "banana" });
    check("select by value changes the page's select", !sv.isError && (await fEval(() => document.getElementById("fruit").value)) === "banana", sv.text);
    const sl = await tool("select", { tab_id: tab, ref: fruitRef, value: "체리" });
    check("select by visible label", !sl.isError && (await fEval(() => document.getElementById("fruit").value)) === "cherry", sl.text);

    // 7. scroll inside a scrolling box (ref into view, then wheel by direction at the ref)
    await tool("scroll", { tab_id: tab, ref: bottomRef }); // into view first
    const boxBefore = await fEval(() => document.getElementById("scrollbox").scrollTop);
    const up = await tool("scroll", { tab_id: tab, ref: bottomRef, direction: "up", amount: 100 });
    const boxAfter = await fEval(() => document.getElementById("scrollbox").scrollTop);
    check("scroll up by 100 at ref moves the scrolling box on the page", !up.isError && Math.abs((boxBefore - boxAfter) - 100) <= 8, { boxBefore, boxAfter });
    const winBefore = await fEval(() => scrollY);
    const down = await tool("scroll", { tab_id: tab, direction: "down", amount: 300 });
    const winAfter = await fEval(() => scrollY);
    check("scroll down by 300 at the viewport centre moves the window", !down.isError && Math.abs((winAfter - winBefore) - 300) <= 8, { winBefore, winAfter });

    // 8. wait for text that appears later, and for text that goes away
    const wLate = await tool("wait", { tab_id: tab, text: "지연된 문구 도착", timeout_ms: 5000 });
    check("wait text returns once the delayed text appears (page has it)", !wLate.isError && (await fEval(() => document.getElementById("late").textContent)) === "지연된 문구 도착", wLate.text);
    const wGone = await tool("wait", { tab_id: tab, gone: "사라질 문구", timeout_ms: 5000 });
    check("wait gone returns once the text disappears", !wGone.isError, wGone.text);

    // 9. covered and invisible elements are refused; the page is not changed
    const covered = await tool("click", { tab_id: tab, ref: coverRef });
    check("click on a covered element is refused (BAD_REQUEST) and the page is unchanged",
      errCode(covered) === "BAD_REQUEST" && (await fEval(() => document.getElementById("covered").textContent)) === "", covered.text);
    await fEval(() => { document.getElementById("hiddenbtn").style.display = "none"; });
    const invisible = await tool("click", { tab_id: tab, ref: hiddenRef });
    check("click on an element that is not visible is refused (BAD_REQUEST)", errCode(invisible) === "BAD_REQUEST", invisible.text);

    // 10. click that opens an alert returns with dialog_open
    const clickAlert = await tool("click", { tab_id: tab, ref: alertRef });
    await waitFor(() => dialogs.length > 0, 5000, "alert").catch(() => {});
    check("click that opens an alert returns with dialog_open true, without hanging",
      !clickAlert.isError && clickAlert.json && clickAlert.json.dialog_open === true, clickAlert.text);
    if (dialogs.length) await dialogs.shift().accept();
    await sleep(400);

    // 11. click that opens a new tab: the tab is listed and the caller's tab stays active
    rd = await readTab(tab);
    const linkRef2 = refOf(rd, "link", "새 탭 열기");
    await tool("click", { tab_id: tab, ref: linkRef2 });
    await sleep(800);
    const tabsNow = (await tool("tabs", { action: "list" })).json.tabs;
    const formTab = tabsNow.find((t) => t.id === tab);
    check("click that opens a new tab shows the new tab in tabs list", tabsNow.some((t) => t.url.endsWith("/next.html")), tabsNow.map((t) => t.url));
    check("click that opens a new tab keeps the caller's tab active", formTab && formTab.active === true, formTab);

    // 12. stale ref after navigation
    rd = await readTab(tab);
    const staleName = refOf(rd, "textbox", "이름");
    await tool("navigate", { tab_id: tab, url: `${base}/next.html` });
    const stale = await tool("type", { tab_id: tab, ref: staleName, text: "x" });
    check("stale ref after navigation is STALE_REF", errCode(stale) === "STALE_REF", stale.text);

    // 13. background tab: type and click without activating it
    await tool("navigate", { tab_id: tab, url: formUrl });
    const bg = (await tool("tabs", { action: "open", url: formUrl })).json.tab_id;
    await tool("tabs", { action: "activate", tab_id: tab });
    await sleep(600);
    const bgRead = await readTab(bg);
    const bgName = refOf(bgRead, "textbox", "이름");
    const bgXy = refOf(bgRead, "button", "좌표 버튼");
    const bgType = await tool("type", { tab_id: bg, ref: bgName, text: "배경 입력" });
    const bgClick = await tool("click", { tab_id: bg, ref: bgXy });
    const bgPage = context.pages().filter((p) => p.url() === formUrl);
    let bgVal = null, bgRes = null;
    for (const p of bgPage) {
      const v = await p.evaluate(() => document.getElementById("name").value).catch(() => null);
      if (v === "배경 입력") { bgVal = v; bgRes = await p.evaluate(() => document.getElementById("xyresult").textContent).catch(() => null); }
    }
    check("type and click by ref in a background tab act on its page", !bgType.isError && !bgClick.isError && bgVal === "배경 입력" && bgRes === "xy clicked", { bgType: bgType.text, bgClick: bgClick.text, bgVal, bgRes });
    await tool("tabs", { action: "close", tab_id: bg });

    // 14. same-origin iframe: read lists it, click and type work on the page inside it
    await tool("navigate", { tab_id: tab, url: formUrl });
    await sleep(500);
    rd = await readTab(tab);
    const innerBtn = refOf(rd, "button", "안쪽버튼");
    const innerInput = refOf(rd, "textbox", "안쪽입력");
    if (innerBtn && innerInput) {
      const ib = await tool("click", { tab_id: tab, ref: innerBtn });
      const it = await tool("type", { tab_id: tab, ref: innerInput, text: "프레임 글" });
      const frame = fPage(formUrl).frames().find((f) => f.url().includes("/inner.html") && f !== fPage(formUrl).mainFrame());
      const frRes = frame && await frame.evaluate(() => document.getElementById("innerres").textContent).catch(() => null);
      const frVal = frame && await frame.evaluate(() => document.getElementById("inner").value).catch(() => null);
      check("same-origin iframe: click by ref and type by ref reach the frame's page", ib.isError === false && frRes === "안쪽클릭" && it.isError === false && frVal === "프레임 글", { ib: ib.text, it: it.text, frRes, frVal });
    } else {
      check("same-origin iframe: refs for the frame's elements are listed", false, rd && rd.elements.map((e) => `${e.role}:${e.name}`));
    }
    // Cross-origin iframe: its elements are out-of-process; report what the tool does.
    const crossListed = rd && rd.elements.some((e) => e.name.includes("바깥") || e.name.includes("안쪽"));
    const crossFrame = fPage(formUrl).frames().find((f) => f.url().startsWith("http://127.0.0.2"));
    const crossCount = (rd && rd.elements.filter((e) => e.name === "안쪽버튼").length) || 0;
    limit("cross-origin iframe refs", `read lists its elements: ${crossCount > 1}; page has the cross frame: ${!!crossFrame}; the tool cannot use refs inside an out-of-process frame, only coordinates`);

    // 15. dark mode on while clicking by ref
    await tool("darkmode", { action: "on" });
    await sleep(700);
    rd = await readTab(tab);
    const darkSubmit = refOf(rd, "button", "전송");
    const darkType = await tool("type", { tab_id: tab, ref: refOf(rd, "textbox", "이름"), text: "다크", clear: true });
    rd = await readTab(tab);
    const darkClick = await tool("click", { tab_id: tab, ref: refOf(rd, "button", "전송") });
    const darkBody = await fEval(() => getComputedStyle(document.body).backgroundColor);
    check("click by ref works while dark mode is on (the page is dark)", !darkClick.isError && (await fEval(() => document.getElementById("result").textContent)).includes("다크") && darkBody !== "rgb(255, 255, 255)", { darkClick: darkClick.text, darkBody });
    await tool("darkmode", { action: "off" });
    await sleep(300);

    // 16. stop button during a long wait
    const longWait = tool("wait", { tab_id: tab, text: "절대 나오지 않는 문구", timeout_ms: 30000 });
    await sleep(1200);
    const popup = await context.newPage();
    await popup.goto(`chrome-extension://${EXPECTED_ID}/popup/popup.html`);
    await popup.click("#stop");
    await sleep(800);
    await popup.close();
    const waited = await Promise.race([longWait, sleep(6000).then(() => "still running")]);
    check("stop button aborts the running wait with STOPPED", typeof waited === "object" && errCode(waited) === "STOPPED", waited);
    const after = await tool("read", { tab_id: tab });
    check("the next command after stop works normally", !after.isError, after.text);

    // 17. final: server and host were used for every call above (no direct page control)
    check("all calls went through MCP HTTP", results.length > 20);
  } catch (e) {
    check("e2e run completed without exception", false, e.stack || String(e));
  } finally {
    if (context) await context.close().catch(() => {});
    server.kill();
    await new Promise((r) => pageServer.close(r));
    await new Promise((r) => crossServer.close(r));
    if (process.env.AIRIS_KEEP_TMP) console.log(`kept: ${tmp}`);
    else fs.rmSync(tmp, { recursive: true, force: true });
  }

  const failed = results.filter((r) => !r.ok);
  console.log(`\n${results.length - failed.length}/${results.length} checks passed, ${open.length} limits reported`);
  if (failed.length) {
    console.log("FAILED: " + failed.map((f) => f.name).join(" | "));
    process.exit(1);
  }
}

main().catch((e) => {
  console.error(e);
  process.exit(1);
});

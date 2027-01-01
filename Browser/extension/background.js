// Airis Browser extension (protocol "0.1"), stages 1 and 2.
// Talks to the native host "app.airis.browser" over Native Messaging. Tools run through
// chrome.debugger (attached on demand, detached after 60 s idle). Input goes through Input.* so
// events are trusted and work on background tabs (focus emulation is enabled per attached tab).

const PROTOCOL = "0.1";
const HOST_NAME = "app.airis.browser";
const VERSION = chrome.runtime.getManifest().version;
const IDLE_MS = 60000;            // detach the debugger after this much idle time
const NAV_TIMEOUT_MS = 30000;     // wait for a page load
const HISTORY_SAME_DOC_MS = 3000; // history navigation: give up waiting for a load event after this
const TEXT_BUDGET = 200000;       // text + elements cap (characters)
const DEFAULT_WAIT_MS = 10000;
const MAX_WAIT_MS = 30000;
const DEFAULT_SCROLL = 600;
const BLOCKED_URL = /^(chrome|chrome-extension|chrome-search|chrome-untrusted|devtools|edge|about|view-source):/i;
const WEB_STORE = /^https?:\/\/(chrome\.google\.com\/webstore|chromewebstore\.google\.com)/i;
const INTERACTIVE_ROLES = new Set([
  "button", "link", "textbox", "searchbox", "checkbox", "radio", "combobox", "listbox",
  "menuitem", "menuitemcheckbox", "menuitemradio", "option", "switch", "slider",
  "spinbutton", "tab", "treeitem",
]);

// ---------------------------------------------------------------- errors

class ToolError extends Error {
  constructor(code, message) {
    super(message || code);
    this.code = code;
  }
}
const bad = (m) => new ToolError("BAD_REQUEST", m);

// ---------------------------------------------------------------- native host link

let port = null;
let serverConnected = false;
let reconnectTimer = null;
let backoff = 1000;

function connect() {
  if (port) return;
  clearTimeout(reconnectTimer);
  reconnectTimer = null;
  let p;
  try {
    p = chrome.runtime.connectNative(HOST_NAME);
  } catch (e) {
    console.warn("connectNative failed", e);
    scheduleReconnect();
    return;
  }
  port = p;
  p.onMessage.addListener(onHostMessage);
  p.onDisconnect.addListener(() => {
    const err = chrome.runtime.lastError;
    console.warn("native host disconnected:", err ? err.message : "(no reason)");
    if (port === p) port = null;
    serverConnected = false;
    scheduleReconnect();
  });
  try {
    p.postMessage({ type: "hello", protocol: PROTOCOL, extension_version: VERSION });
  } catch (e) {
    console.warn("hello failed", e);
  }
}

function scheduleReconnect() {
  if (reconnectTimer) return;
  reconnectTimer = setTimeout(connect, backoff);
  backoff = Math.min(backoff * 2, 30000);
}

function send(frame) {
  if (!port) return false;
  try {
    port.postMessage(frame);
    return true;
  } catch (e) {
    console.warn("postMessage failed", e);
    return false;
  }
}

function onHostMessage(msg) {
  backoff = 1000;
  if (!msg || typeof msg !== "object") return;
  if (msg.type === "request") {
    handleRequest(msg);
  } else if (msg.type === "server") {
    serverConnected = !!msg.connected;
  } else if (msg.type === "reload") {
    chrome.runtime.reload();
  }
}

// ---------------------------------------------------------------- request context and stop

// Every request gets a context. The stop button aborts all live contexts: their pending
// CDP calls reject with STOPPED, and commands that have not started yet fail before running.
const liveContexts = new Set();

function makeContext() {
  const ctx = { stopped: false, abort: null, stopP: null };
  ctx.stopP = new Promise((_, reject) => {
    ctx.abort = () => {
      ctx.stopped = true;
      reject(new ToolError("STOPPED", "stopped by the user"));
    };
  });
  ctx.stopP.catch(() => {});
  liveContexts.add(ctx);
  return ctx;
}

function guard(ctx, p) {
  if (ctx.stopped) throw new ToolError("STOPPED", "stopped by the user");
  p.catch(() => {});
  return Promise.race([p, ctx.stopP]);
}

function sleep(ctx, ms) {
  return guard(ctx, new Promise((r) => setTimeout(r, ms)));
}

async function handleRequest(req) {
  const id = req.id;
  const ctx = makeContext();
  try {
    const result = await dispatch(req.method, req.params || {}, ctx);
    send({ type: "response", id, result: result || {} });
  } catch (e) {
    const code = e instanceof ToolError ? e.code : "INTERNAL";
    if (!(e instanceof ToolError)) console.error("request", req.method, "failed:", e);
    send({ type: "response", id, error: { code, message: String((e && e.message) || code) } });
  } finally {
    liveContexts.delete(ctx);
  }
}

// Stop button: abort every running command and detach the debugger from every tab.
function stopAll() {
  const n = liveContexts.size;
  for (const ctx of Array.from(liveContexts)) ctx.abort();
  liveContexts.clear();
  tabQueues.clear();
  for (const tabId of Array.from(sessions.keys())) detach(tabId);
  return n;
}

async function dispatch(method, params, ctx) {
  if (typeof params !== "object" || params === null || Array.isArray(params)) {
    throw bad("params must be an object");
  }
  switch (method) {
    case "tabs": return toolTabs(params);
    case "navigate": return toolNavigate(params, ctx);
    case "read": return toolRead(params, ctx);
    case "screenshot": return toolScreenshot(params, ctx);
    case "darkmode": return toolDarkmode(params);
    case "click": return toolClick(params, ctx);
    case "type": return toolType(params, ctx);
    case "key": return toolKey(params, ctx);
    case "scroll": return toolScroll(params, ctx);
    case "select": return toolSelect(params, ctx);
    case "wait": return toolWait(params, ctx);
    default:
      throw bad(`unsupported method: ${method}`);
  }
}

// ---------------------------------------------------------------- tab helpers

function parseTabId(value) {
  if (value === undefined || value === null) return null;
  if (!Number.isInteger(value) || value < 0) throw bad("tab_id must be an integer");
  return value;
}

// Default tab: the active tab of the last focused window.
async function resolveTab(params) {
  const id = parseTabId(params.tab_id);
  if (id !== null) {
    try {
      return await chrome.tabs.get(id);
    } catch (e) {
      throw new ToolError("NO_TAB", `no tab with id ${id}`);
    }
  }
  let [tab] = await chrome.tabs.query({ active: true, lastFocusedWindow: true });
  if (!tab) [tab] = await chrome.tabs.query({ active: true });
  if (!tab) throw new ToolError("NO_TAB", "no active tab");
  return tab;
}

function waitTabComplete(tabId, timeoutMs) {
  return new Promise((resolve) => {
    let done = false;
    const finish = () => {
      if (done) return;
      done = true;
      chrome.tabs.onUpdated.removeListener(listener);
      clearTimeout(timer);
      resolve();
    };
    const listener = (id, info) => {
      if (id === tabId && info.status === "complete") finish();
    };
    const timer = setTimeout(finish, timeoutMs);
    chrome.tabs.onUpdated.addListener(listener);
    chrome.tabs.get(tabId).then((t) => { if (t.status === "complete") finish(); }, finish);
  });
}

// ---------------------------------------------------------------- debugger sessions

const sessions = new Map();  // tabId -> { lastUsed, dialogOpen, loadWaiters, dialogWaiters, docGen, readDocGen, idleTimer }
const tabQueues = new Map(); // tabId -> promise tail (one command at a time per tab)

function dbgRaw(tabId, method, params) {
  return new Promise((resolve, reject) => {
    chrome.debugger.sendCommand({ tabId }, method, params || {}, (res) => {
      const err = chrome.runtime.lastError;
      if (err) {
        const msg = err.message || String(err);
        if (/No tab with given id|Target closed|Cannot find context|Inspected target navigated|Debugger is not attached/i.test(msg)) {
          reject(new ToolError("NO_TAB", msg));
        } else {
          reject(new ToolError("INTERNAL", `${method}: ${msg}`));
        }
        return;
      }
      resolve(res || {});
    });
  });
}

function dbgSend(ctx, tabId, method, params) {
  return guard(ctx, dbgRaw(tabId, method, params));
}

function touch(tabId) {
  const s = sessions.get(tabId);
  if (!s) return;
  s.lastUsed = Date.now();
  clearTimeout(s.idleTimer);
  s.idleTimer = setTimeout(() => idleCheck(tabId), IDLE_MS);
}

function idleCheck(tabId) {
  const s = sessions.get(tabId);
  if (!s) return;
  if (tabQueues.has(tabId)) {
    clearTimeout(s.idleTimer);
    s.idleTimer = setTimeout(() => idleCheck(tabId), IDLE_MS);
    return;
  }
  const remaining = IDLE_MS - (Date.now() - s.lastUsed);
  if (remaining > 0) {
    clearTimeout(s.idleTimer);
    s.idleTimer = setTimeout(() => idleCheck(tabId), remaining);
    return;
  }
  detach(tabId);
}

function detach(tabId) {
  const s = sessions.get(tabId);
  if (s) clearTimeout(s.idleTimer);
  sessions.delete(tabId);
  chrome.debugger.detach({ tabId }, () => { void chrome.runtime.lastError; });
}

// Attach on demand (idempotent). Throws BLOCKED_PAGE / TAB_TAKEN / NO_TAB / DIALOG_OPEN.
async function ensureSession(ctx, tab) {
  const url = tab.url || "";
  if (BLOCKED_URL.test(url) || WEB_STORE.test(url)) {
    throw new ToolError("BLOCKED_PAGE", `debugger cannot attach to this page: ${url}`);
  }
  if (!sessions.has(tab.id)) {
    try {
      await new Promise((resolve, reject) => {
        chrome.debugger.attach({ tabId: tab.id }, "1.3", () => {
          const err = chrome.runtime.lastError;
          if (err) reject(err); else resolve();
        });
      });
    } catch (err) {
      const msg = (err && err.message) || String(err);
      if (/Cannot access|chrome:\/\/|not allowed|Cannot attach/i.test(msg)) {
        throw new ToolError("BLOCKED_PAGE", msg);
      }
      if (/already attached/i.test(msg)) throw new ToolError("TAB_TAKEN", msg);
      if (/No tab with given id/i.test(msg)) throw new ToolError("NO_TAB", msg);
      throw new ToolError("INTERNAL", `attach: ${msg}`);
    }
    sessions.set(tab.id, {
      lastUsed: Date.now(), dialogOpen: false, loadWaiters: new Set(), dialogWaiters: new Set(),
      docGen: 0, readDocGen: null, idleTimer: null,
    });
    touch(tab.id);
    await dbgRaw(tab.id, "Page.enable");
    await dbgRaw(tab.id, "DOM.enable").catch(() => {});
    await dbgRaw(tab.id, "Accessibility.enable").catch(() => {});
    // Pages in background tabs behave as focused, so input and focus work there too.
    await dbgRaw(tab.id, "Emulation.setFocusEmulationEnabled", { enabled: true }).catch(() => {});
  }
  const s = sessions.get(tab.id);
  if (!s) throw new ToolError("INTERNAL", "debugger session lost");
  if (s.dialogOpen) throw new ToolError("DIALOG_OPEN", "a JavaScript dialog is open on this tab");
  return s;
}

chrome.debugger.onEvent.addListener((source, method, eventParams) => {
  const s = sessions.get(source.tabId);
  if (!s) return;
  if (method === "Page.loadEventFired") {
    for (const w of Array.from(s.loadWaiters)) w();
  } else if (method === "Page.frameNavigated") {
    if (eventParams && eventParams.frame && !eventParams.frame.parentId) s.docGen++;
  } else if (method === "Page.javascriptDialogOpening") {
    s.dialogOpen = true;
    for (const w of Array.from(s.dialogWaiters)) w("dialog");
  } else if (method === "Page.javascriptDialogClosed") {
    s.dialogOpen = false;
  }
});

chrome.debugger.onDetach.addListener((source) => {
  const s = sessions.get(source.tabId);
  if (s) clearTimeout(s.idleTimer);
  sessions.delete(source.tabId);
});

chrome.tabs.onRemoved.addListener((tabId) => {
  const s = sessions.get(tabId);
  if (s) clearTimeout(s.idleTimer);
  sessions.delete(tabId);
});

// Serializes every per-tab command: one command at a time per tab.
function withTab(ctx, tabId, fn) {
  const prev = tabQueues.get(tabId) || Promise.resolve();
  const run = prev.then(() => {
    if (ctx.stopped) throw new ToolError("STOPPED", "stopped by the user");
    return fn();
  });
  const tail = run.then(() => {}, () => {});
  tabQueues.set(tabId, tail);
  tail.then(() => {
    if (tabQueues.get(tabId) === tail) tabQueues.delete(tabId);
    touch(tabId);
  });
  return run;
}

// Resolves when the next Page.loadEventFired arrives or after timeoutMs (resolves false).
function waitForLoad(tabId, timeoutMs) {
  const s = sessions.get(tabId);
  return new Promise((resolve) => {
    if (!s) return resolve(false);
    const waiter = () => { clearTimeout(timer); s.loadWaiters.delete(waiter); resolve(true); };
    const timer = setTimeout(() => { s.loadWaiters.delete(waiter); resolve(false); }, timeoutMs);
    s.loadWaiters.add(waiter);
  });
}

// Resolves with "dialog" if a JavaScript dialog opens while p is pending, else with "ok".
function raceDialog(ctx, s, p) {
  let wake;
  const dialog = new Promise((r) => { wake = r; });
  s.dialogWaiters.add(wake);
  const done = guard(ctx, p).then(() => "ok");
  return Promise.race([done, dialog]).finally(() => s.dialogWaiters.delete(wake));
}

async function viewportMetrics(ctx, tabId) {
  const lm = await dbgSend(ctx, tabId, "Page.getLayoutMetrics");
  const vv = lm.cssVisualViewport || {};
  return {
    pageX: vv.pageX || 0, pageY: vv.pageY || 0,
    width: vv.clientWidth || 0, height: vv.clientHeight || 0,
  };
}

// ---------------------------------------------------------------- stage 1 tools

async function toolTabs(params) {
  const action = params.action;
  if (action === "list") {
    const tabs = await chrome.tabs.query({});
    return {
      tabs: tabs.map((t) => ({
        id: t.id, window_id: t.windowId, active: !!t.active, title: t.title || "", url: t.url || "",
      })),
    };
  }
  if (action === "open") {
    if (params.url !== undefined && typeof params.url !== "string") throw bad("url must be a string");
    const tab = await chrome.tabs.create({ url: params.url || "about:blank", active: true });
    if (params.url) await waitTabComplete(tab.id, NAV_TIMEOUT_MS);
    return { tab_id: tab.id };
  }
  if (action === "close") {
    const tab = await resolveTab(params);
    try {
      await chrome.tabs.remove(tab.id);
    } catch (e) {
      throw new ToolError("NO_TAB", `cannot close tab ${tab.id}`);
    }
    return {};
  }
  if (action === "activate") {
    const tab = await resolveTab(params);
    await chrome.tabs.update(tab.id, { active: true });
    await chrome.windows.update(tab.windowId, { focused: true });
    return {};
  }
  throw bad(`unknown tabs action: ${action}`);
}

async function toolNavigate(params, ctx) {
  const hasUrl = params.url !== undefined;
  const hasAction = params.action !== undefined;
  if (hasUrl === hasAction) throw bad("exactly one of url or action is required");
  if (hasUrl && typeof params.url !== "string") throw bad("url must be a string");
  if (hasUrl) {
    try { new URL(params.url); } catch (e) { throw bad("url is not a valid URL"); }
  }
  if (hasAction && !["back", "forward", "reload"].includes(params.action)) {
    throw bad(`unknown navigate action: ${params.action}`);
  }
  const tab0 = await resolveTab(params);
  return withTab(ctx, tab0.id, async () => {
    const tab = await chrome.tabs.get(tab0.id).catch(() => { throw new ToolError("NO_TAB", "tab closed"); });
    await ensureSession(ctx, tab);
    if (hasUrl) {
      const loaded = waitForLoad(tab.id, NAV_TIMEOUT_MS);
      const res = await dbgSend(ctx, tab.id, "Page.navigate", { url: params.url });
      if (res.errorText) throw new ToolError("INTERNAL", `navigate failed: ${res.errorText}`);
      if (res.loaderId) await guard(ctx, loaded); // same-document navigation fires no load event
    } else if (params.action === "reload") {
      const loaded = waitForLoad(tab.id, NAV_TIMEOUT_MS);
      await dbgSend(ctx, tab.id, "Page.reload", {});
      await guard(ctx, loaded);
    } else {
      const h = await dbgSend(ctx, tab.id, "Page.getNavigationHistory");
      const idx = h.currentIndex + (params.action === "back" ? -1 : 1);
      if (idx < 0 || idx >= h.entries.length) throw bad(`no ${params.action} history entry`);
      const loaded = waitForLoad(tab.id, HISTORY_SAME_DOC_MS);
      await dbgSend(ctx, tab.id, "Page.navigateToHistoryEntry", { entryId: h.entries[idx].id });
      await guard(ctx, loaded);
    }
    const after = await chrome.tabs.get(tab.id);
    return { tab_id: tab.id, url: after.url || "", title: after.title || "" };
  });
}

async function toolRead(params, ctx) {
  const tab0 = await resolveTab(params);
  return withTab(ctx, tab0.id, async () => {
    const tab = await chrome.tabs.get(tab0.id).catch(() => { throw new ToolError("NO_TAB", "tab closed"); });
    const s = await ensureSession(ctx, tab);

    const ax = await dbgSend(ctx, tab.id, "Accessibility.getFullAXTree", {});
    const nodes = Array.isArray(ax.nodes) ? ax.nodes.slice() : [];
    // Same-origin child frames are in the page's DOM, so their AX trees come by frameId.
    // Cross-origin (out-of-process) frames are not in this target; they are not listed.
    // A frame that is still loading (or was replaced) comes back as "not found" placeholder
    // nodes: the frame tree is read again and the frames are tried again, a few times.
    for (let attempt = 0; attempt < 4; attempt++) {
      const frameNodes = [];
      let pending = false;
      let ids = [];
      try {
        const tree = await dbgSend(ctx, tab.id, "Page.getFrameTree");
        const collect = (node) => {
          for (const c of node.childFrames || []) {
            ids.push(c.frame.id);
            collect(c);
          }
        };
        collect(tree.frameTree);
      } catch (e) {
        if (e.code === "STOPPED") throw e;
      }
      for (const frameId of ids) {
        try {
          const sub = await dbgSend(ctx, tab.id, "Accessibility.getFullAXTree", { frameId });
          if ((sub.nodes || []).some((n) => n.name && n.name.value === "not found")) {
            pending = true;
            continue;
          }
          for (const n of sub.nodes || []) frameNodes.push(n);
        } catch (e) {
          if (e.code === "STOPPED") throw e;
          pending = true;
        }
      }
      for (const n of frameNodes) nodes.push(n);
      if (!pending) break;
      await sleep(ctx, 250);
    }
    s.readDocGen = s.docGen; // refs from this read are valid for this document only

    // Page text: non-ignored, non-empty StaticText nodes, in tree order.
    const parts = [];
    for (const n of nodes) {
      if (n.ignored) continue;
      if (!n.role || n.role.value !== "StaticText") continue;
      const name = n.name && n.name.value ? String(n.name.value).trim() : "";
      if (name) parts.push(name);
    }

    let budget = TEXT_BUDGET;
    let truncated = false;
    let text = parts.join("\n");
    if (text.length > budget) {
      text = text.slice(0, budget);
      truncated = true;
    }
    budget -= text.length;

    // Interactive elements: non-ignored, interactive role, with a name or value.
    const elements = [];
    for (const n of nodes) {
      if (n.ignored || n.backendDOMNodeId === undefined) continue;
      const role = n.role && n.role.value;
      if (!INTERACTIVE_ROLES.has(role)) continue;
      const name = n.name && n.name.value != null ? String(n.name.value) : "";
      const hasValue = n.value && n.value.value !== undefined && n.value.value !== null && String(n.value.value) !== "";
      if (!name && !hasValue) continue;
      const el = { ref: String(n.backendDOMNodeId), role, name };
      if (hasValue) el.value = String(n.value.value);
      const size = el.ref.length + el.role.length + el.name.length + (el.value ? el.value.length : 0) + 20;
      if (size > budget) {
        truncated = true;
        break;
      }
      budget -= size;
      elements.push(el);
    }

    const current = await chrome.tabs.get(tab.id).catch(() => tab);
    return {
      tab_id: tab.id,
      url: current.url || "",
      title: current.title || "",
      text,
      elements,
      truncated,
    };
  });
}

// Screenshot in CSS pixels: the image is the visible viewport at 1 image pixel per CSS pixel,
// so pixel (px, py) is viewport CSS coordinate (px, py), the same space as click x, y.
// The capture is at device pixels; it is scaled down to the CSS viewport size here, which does
// not depend on the reported device pixel ratio.
async function toolScreenshot(params, ctx) {
  if (params.light !== undefined && typeof params.light !== "boolean") throw bad("light must be a boolean");
  const light = params.light === true;
  const tab0 = await resolveTab(params);
  return withTab(ctx, tab0.id, async () => {
    const tab = await chrome.tabs.get(tab0.id).catch(() => { throw new ToolError("NO_TAB", "tab closed"); });
    await ensureSession(ctx, tab);
    const capture = async () => {
      const vp = await viewportMetrics(ctx, tab.id);
      const res = await dbgSend(ctx, tab.id, "Page.captureScreenshot", { format: "png" });
      if (!res.data) throw new ToolError("INTERNAL", "empty screenshot");
      if (!vp.width || !vp.height) return { data: res.data, mime: "image/png" };
      return { data: await scaleToCss(res.data, vp.width, vp.height), mime: "image/png" };
    };
    if (!light) return capture();
    // light: dark mode off in this tab only; always restored, even when the capture fails.
    await setDarkPaused(tab.id, true);
    try {
      return await capture();
    } finally {
      await setDarkPaused(tab.id, false);
    }
  });
}

// PNG (base64, device pixels) -> PNG (base64) of width x height image pixels.
async function scaleToCss(b64, width, height) {
  const bin = atob(b64);
  const bytes = new Uint8Array(bin.length);
  for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
  const bitmap = await createImageBitmap(new Blob([bytes], { type: "image/png" }));
  if (bitmap.width === width && bitmap.height === height) return b64;
  const canvas = new OffscreenCanvas(width, height);
  const c2d = canvas.getContext("2d");
  c2d.imageSmoothingEnabled = true;
  c2d.imageSmoothingQuality = "high";
  c2d.drawImage(bitmap, 0, 0, width, height);
  bitmap.close();
  const out = new Uint8Array(await (await canvas.convertToBlob({ type: "image/png" })).arrayBuffer());
  let str = "";
  for (let i = 0; i < out.length; i += 0x8000) str += String.fromCharCode.apply(null, out.subarray(i, i + 0x8000));
  return btoa(str);
}

// Sends pause/resume to the tab's content scripts. A tab without the content script is fine.
async function setDarkPaused(tabId, paused) {
  try {
    await chrome.tabs.sendMessage(tabId, { type: paused ? "airis-dark-pause" : "airis-dark-resume" });
  } catch (e) {
    if (paused) console.warn("dark pause not delivered:", e && e.message);
  }
}

// ---------------------------------------------------------------- dark mode state

async function getDarkState() {
  const r = await chrome.storage.local.get({ darkEnabled: false, excluded: [] });
  return { enabled: !!r.darkEnabled, excluded: Array.isArray(r.excluded) ? r.excluded : [] };
}

function siteOf(url) {
  try {
    const u = new URL(url);
    return /^https?:$/.test(u.protocol) ? u.hostname : null;
  } catch (e) {
    return null;
  }
}

// darkmode {tab_id?, action:"on"|"off"|"status", scope?:"site"|"all"} -> {enabled, site, site_excluded}
async function toolDarkmode(params) {
  const action = params.action;
  if (!["on", "off", "status"].includes(action)) throw bad(`unknown darkmode action: ${action}`);
  const scope = params.scope === undefined ? "all" : params.scope;
  if (!["site", "all"].includes(scope)) throw bad(`unknown darkmode scope: ${scope}`);

  let site = null;
  try {
    const tab = await resolveTab(params);
    site = siteOf(tab.url || "");
  } catch (e) {
    // no tab is fine for the global switch; an explicit tab_id or site scope needs one
    if (params.tab_id !== undefined || scope === "site") throw e;
  }

  const state = await getDarkState();
  let { enabled, excluded } = state;
  if (action !== "status") {
    if (scope === "all") {
      enabled = action === "on";
    } else {
      if (!site) throw bad("site scope needs a tab on an http(s) page");
      excluded = excluded.filter((h) => h !== site);
      if (action === "off") excluded.push(site);
    }
    await chrome.storage.local.set({ darkEnabled: enabled, excluded });
  }
  return { enabled, site, site_excluded: site ? excluded.includes(site) : false };
}

// ---------------------------------------------------------------- stage 2: refs and geometry

// A ref is the backendDOMNodeId from the last read of this tab. It is stale when the page
// navigated since that read, or when the node no longer exists.
async function resolveRef(ctx, tab, s, ref) {
  if (typeof ref !== "string" || !/^\d+$/.test(ref)) throw bad("ref must be a string of digits from read");
  const backendNodeId = Number(ref);
  if (s.readDocGen !== s.docGen) throw new ToolError("STALE_REF", "the page changed since the last read; read again");
  let r;
  try {
    r = await dbgSend(ctx, tab.id, "DOM.resolveNode", { backendNodeId });
  } catch (e) {
    if (e.code === "STOPPED") throw e;
    throw new ToolError("STALE_REF", "ref no longer exists; read again");
  }
  if (!r.object || !r.object.objectId) throw new ToolError("STALE_REF", "ref no longer exists; read again");
  return { backendNodeId, objectId: r.object.objectId };
}

// Scrolls the element into view and returns its visible centre in CSS pixels of the viewport.
async function centreOf(ctx, tab, el) {
  try {
    await dbgSend(ctx, tab.id, "DOM.scrollIntoViewIfNeeded", { backendNodeId: el.backendNodeId });
  } catch (e) {
    if (e.code === "STOPPED") throw e;
    // no layout (display:none, detached): decided below
  }
  let bm;
  try {
    bm = await dbgSend(ctx, tab.id, "DOM.getBoxModel", { backendNodeId: el.backendNodeId });
  } catch (e) {
    if (e.code === "STOPPED") throw e;
    try {
      await dbgSend(ctx, tab.id, "DOM.resolveNode", { backendNodeId: el.backendNodeId });
    } catch (e2) {
      if (e2.code === "STOPPED") throw e2;
      throw new ToolError("STALE_REF", "ref no longer exists; read again");
    }
    throw bad("element is not visible");
  }
  const q = bm.model.content;
  if (!q || bm.model.width <= 0 || bm.model.height <= 0) throw bad("element is not visible");
  return { x: (q[0] + q[2] + q[4] + q[6]) / 4, y: (q[1] + q[3] + q[5] + q[7]) / 4 };
}

// Checks the element is rendered and not covered at its centre. Returns "ok", or an error text.
async function hitState(ctx, tab, el) {
  const r = await dbgSend(ctx, tab.id, "Runtime.callFunctionOn", {
    objectId: el.objectId,
    functionDeclaration: `function () {
      const cs = getComputedStyle(this);
      if (cs.visibility === "hidden" || cs.display === "none") return { state: "invisible" };
      const r = this.getBoundingClientRect();
      const hit = this.ownerDocument.elementFromPoint(r.left + r.width / 2, r.top + r.height / 2);
      if (!hit || (hit !== this && !this.contains(hit))) {
        return { state: "covered", by: hit ? hit.tagName.toLowerCase() : "nothing" };
      }
      return { state: "ok" };
    }`,
    returnByValue: true,
  });
  return (r.result && r.result.value) || { state: "ok" };
}

// Key tables for Input.dispatchKeyEvent.
const KEY_NAMES = {
  Enter: { key: "Enter", code: "Enter", vk: 13, text: "\r" },
  Tab: { key: "Tab", code: "Tab", vk: 9 },
  Escape: { key: "Escape", code: "Escape", vk: 27 },
  Backspace: { key: "Backspace", code: "Backspace", vk: 8 },
  Delete: { key: "Delete", code: "Delete", vk: 46 },
  ArrowUp: { key: "ArrowUp", code: "ArrowUp", vk: 38 },
  ArrowDown: { key: "ArrowDown", code: "ArrowDown", vk: 40 },
  ArrowLeft: { key: "ArrowLeft", code: "ArrowLeft", vk: 37 },
  ArrowRight: { key: "ArrowRight", code: "ArrowRight", vk: 39 },
  PageUp: { key: "PageUp", code: "PageUp", vk: 33 },
  PageDown: { key: "PageDown", code: "PageDown", vk: 34 },
  Home: { key: "Home", code: "Home", vk: 36 },
  End: { key: "End", code: "End", vk: 35 },
  Space: { key: " ", code: "Space", vk: 32, text: " " },
};
const MODIFIER_BITS = { Alt: 1, Control: 2, Ctrl: 2, Meta: 4, Command: 4, Shift: 8 };
const EDIT_COMMANDS = { a: "selectAll", c: "copy", v: "paste", x: "cut", z: "undo", y: "redo" };

function parseChord(chord) {
  if (typeof chord !== "string" || chord.length === 0) throw bad("key must be a key name or chord");
  const parts = chord.split("+");
  const name = parts.pop();
  let modifiers = 0;
  for (const m of parts) {
    if (!(m in MODIFIER_BITS)) throw bad(`unknown modifier: ${m}`);
    modifiers |= MODIFIER_BITS[m];
  }
  let def = KEY_NAMES[name];
  if (!def && name.length === 1) {
    const ch = name;
    if (/[a-zA-Z]/.test(ch)) {
      const upper = ch.toUpperCase();
      const shifted = (modifiers & 8) !== 0;
      def = { key: shifted ? upper : ch.toLowerCase(), code: `Key${upper}`, vk: upper.charCodeAt(0), text: shifted ? upper : ch.toLowerCase() };
    } else if (/[0-9]/.test(ch)) {
      def = { key: ch, code: `Digit${ch}`, vk: ch.charCodeAt(0), text: ch };
    } else {
      def = { key: ch, code: "", vk: ch.charCodeAt(0), text: ch };
    }
  }
  if (!def) throw bad(`unknown key: ${name}`);
  const editing = (modifiers & 6) !== 0 && name.length === 1 ? EDIT_COMMANDS[name.toLowerCase()] : undefined;
  if (modifiers & 6) def = { ...def, text: undefined };
  return { ...def, modifiers, editing };
}

async function pressKey(ctx, tabId, chord) {
  const k = parseChord(chord);
  const base = { modifiers: k.modifiers, key: k.key, code: k.code, windowsVirtualKeyCode: k.vk, nativeVirtualKeyCode: k.vk };
  const down = { ...base, type: k.text ? "keyDown" : "rawKeyDown", text: k.text, unmodifiedText: k.text };
  if (k.editing) down.commands = [k.editing];
  await dbgSend(ctx, tabId, "Input.dispatchKeyEvent", down);
  await dbgSend(ctx, tabId, "Input.dispatchKeyEvent", { ...base, type: "keyUp" });
}

// Inserts text (Unicode) into the focused element. Newlines are sent as Enter key presses.
async function typeText(ctx, tabId, text) {
  const lines = text.replace(/\r\n?/g, "\n").split("\n");
  for (let i = 0; i < lines.length; i++) {
    if (i > 0) await pressKey(ctx, tabId, "Enter");
    if (lines[i].length > 0) await dbgSend(ctx, tabId, "Input.insertText", { text: lines[i] });
  }
}

// ---------------------------------------------------------------- stage 2 tools

const MOUSE_BUTTONS = { left: 1, right: 2, middle: 4 };

async function toolClick(params, ctx) {
  const hasRef = params.ref !== undefined && params.ref !== null;
  const hasXY = params.x !== undefined || params.y !== undefined;
  if (hasRef === hasXY) throw bad("give exactly one of ref or x and y");
  if (hasXY && (!Number.isFinite(params.x) || !Number.isFinite(params.y))) throw bad("x and y must be numbers");
  const button = params.button === undefined ? "left" : params.button;
  if (!(button in MOUSE_BUTTONS)) throw bad("button must be left, right or middle");
  const count = params.count === undefined ? 1 : params.count;
  if (count !== 1 && count !== 2) throw bad("count must be 1 or 2");

  const tab0 = await resolveTab(params);
  return withTab(ctx, tab0.id, async () => {
    const tab = await chrome.tabs.get(tab0.id).catch(() => { throw new ToolError("NO_TAB", "tab closed"); });
    const s = await ensureSession(ctx, tab);
    let x, y;
    if (hasRef) {
      const el = await resolveRef(ctx, tab, s, params.ref);
      const c = await centreOf(ctx, tab, el); // scrolls into view first
      const state = await hitState(ctx, tab, el);
      if (state.state === "invisible") throw bad("element is not visible");
      if (state.state === "covered") throw bad(`element is covered by <${state.by}>`);
      x = c.x; y = c.y;
    } else {
      x = params.x; y = params.y;
    }
    const result = await clickAt(ctx, tab, s, x, y, button, count);
    return dialogAware(tab, result);
  });
}

// Dispatches a click. A click that opens a JavaScript dialog returns early with dialogOpen.
// A click that opens a new tab keeps the caller's tab active.
async function clickAt(ctx, tab, s, x, y, button, count) {
  const wasActive = !!tab.active;
  const opened = [];
  const onCreated = (t) => { if (t.openerTabId === tab.id) opened.push(t.id); };
  chrome.tabs.onCreated.addListener(onCreated);
  try {
    const steps = [{ type: "mouseMoved", x, y, button: "none", buttons: 0 }];
    for (let i = 1; i <= count; i++) {
      steps.push({ type: "mousePressed", x, y, button, buttons: MOUSE_BUTTONS[button], clickCount: i });
      steps.push({ type: "mouseReleased", x, y, button, buttons: 0, clickCount: i });
    }
    for (const step of steps) {
      const r = await raceDialog(ctx, s, dbgRaw(tab.id, "Input.dispatchMouseEvent", step));
      if (r === "dialog") return { dialog: true };
    }
    return { dialog: false };
  } finally {
    await new Promise((r) => setTimeout(r, 250));
    chrome.tabs.onCreated.removeListener(onCreated);
    if (opened.length && wasActive) await chrome.tabs.update(tab.id, { active: true }).catch(() => {});
  }
}

async function dialogAware(tab, result) {
  const current = await chrome.tabs.get(tab.id).catch(() => tab);
  const out = { tab_id: tab.id, url: current.url || "", title: current.title || "" };
  if (result && result.dialog) out.dialog_open = true;
  return out;
}

async function toolType(params, ctx) {
  if (typeof params.text !== "string") throw bad("text must be a string");
  if (params.clear !== undefined && typeof params.clear !== "boolean") throw bad("clear must be a boolean");
  if (params.submit !== undefined && typeof params.submit !== "boolean") throw bad("submit must be a boolean");
  const tab0 = await resolveTab(params);
  return withTab(ctx, tab0.id, async () => {
    const tab = await chrome.tabs.get(tab0.id).catch(() => { throw new ToolError("NO_TAB", "tab closed"); });
    const s = await ensureSession(ctx, tab);
    if (params.ref !== undefined && params.ref !== null) {
      const el = await resolveRef(ctx, tab, s, params.ref);
      const c = await centreOf(ctx, tab, el);
      try {
        await dbgSend(ctx, tab.id, "DOM.focus", { backendNodeId: el.backendNodeId });
      } catch (e) {
        if (e.code === "STOPPED") throw e;
        // not focusable by DOM.focus: a click on it focuses it like a user would
        await clickAt(ctx, tab, s, c.x, c.y, "left", 1);
      }
    }
    let result = null;
    if (params.clear) {
      await pressKey(ctx, tab.id, "Control+a");
      await pressKey(ctx, tab.id, "Backspace");
    }
    const inserted = raceDialog(ctx, s, typeText(ctx, tab.id, params.text));
    const r1 = await inserted;
    if (r1 === "dialog") return dialogAware(tab, { dialog: true });
    if (params.submit) {
      const r2 = await raceDialog(ctx, s, pressKey(ctx, tab.id, "Enter"));
      if (r2 === "dialog") result = { dialog: true };
    }
    return dialogAware(tab, result);
  });
}

async function toolKey(params, ctx) {
  if (typeof params.key !== "string") throw bad("key must be a string");
  parseChord(params.key); // validates before touching the tab
  const tab0 = await resolveTab(params);
  return withTab(ctx, tab0.id, async () => {
    const tab = await chrome.tabs.get(tab0.id).catch(() => { throw new ToolError("NO_TAB", "tab closed"); });
    const s = await ensureSession(ctx, tab);
    const r = await raceDialog(ctx, s, pressKey(ctx, tab.id, params.key));
    return dialogAware(tab, { dialog: r === "dialog" });
  });
}

// Reads the scroll position of the element's nearest scrollable ancestor, or of the window.
async function scrollPosition(ctx, tabId, objectId) {
  const fn = `function () {
    let el = this;
    while (el && el !== document.documentElement) {
      if (el.scrollHeight > el.clientHeight + 1 || el.scrollWidth > el.clientWidth + 1) break;
      el = el.parentElement;
    }
    const box = el && el !== document.documentElement ? el : null;
    return box ? { x: box.scrollLeft, y: box.scrollTop } : { x: window.scrollX, y: window.scrollY };
  }`;
  const fnNoRef = "function () { return { x: window.scrollX, y: window.scrollY }; }";
  const r = objectId
    ? await dbgSend(ctx, tabId, "Runtime.callFunctionOn", { objectId, functionDeclaration: fn, returnByValue: true })
    : await dbgSend(ctx, tabId, "Runtime.callFunctionOn", { objectId: await windowObjectId(ctx, tabId), functionDeclaration: fnNoRef, returnByValue: true });
  return (r.result && r.result.value) || { x: 0, y: 0 };
}

async function windowObjectId(ctx, tabId) {
  const r = await dbgSend(ctx, tabId, "Runtime.evaluate", { expression: "window", returnByValue: false });
  if (!r.result || !r.result.objectId) throw new ToolError("INTERNAL", "no window object");
  return r.result.objectId;
}

async function toolScroll(params, ctx) {
  const dirs = { up: [0, -1], down: [0, 1], left: [-1, 0], right: [1, 0] };
  if (params.direction !== undefined && !(params.direction in dirs)) throw bad("direction must be up, down, left or right");
  if (params.amount !== undefined && (!Number.isFinite(params.amount) || params.amount < 0)) throw bad("amount must be a number of CSS pixels");
  const hasRef = params.ref !== undefined && params.ref !== null;
  if (!hasRef && params.direction === undefined) throw bad("scroll needs ref or direction");
  const tab0 = await resolveTab(params);
  return withTab(ctx, tab0.id, async () => {
    const tab = await chrome.tabs.get(tab0.id).catch(() => { throw new ToolError("NO_TAB", "tab closed"); });
    const s = await ensureSession(ctx, tab);
    let el = null;
    if (hasRef) {
      el = await resolveRef(ctx, tab, s, params.ref);
      await centreOf(ctx, tab, el); // scrolls into view
    }
    if (params.direction !== undefined) {
      let x, y;
      if (el) {
        const c = await centreOf(ctx, tab, el);
        x = c.x; y = c.y;
      } else {
        const vp = await viewportMetrics(ctx, tab.id);
        x = vp.width / 2; y = vp.height / 2;
      }
      const amount = params.amount === undefined ? DEFAULT_SCROLL : params.amount;
      const [dx, dy] = dirs[params.direction];
      // the pointer must be over the target first, or wheel routing uses the old position
      await dbgSend(ctx, tab.id, "Input.dispatchMouseEvent", { type: "mouseMoved", x, y, button: "none", buttons: 0 });
      await dbgSend(ctx, tab.id, "Input.dispatchMouseEvent", {
        type: "mouseWheel", x, y, deltaX: dx * amount, deltaY: dy * amount, button: "none", buttons: 0,
      });
      // smooth scrolling: wait until the position has been still for 500 ms (at most 3 s)
      let last = null;
      let still = 0;
      await sleep(ctx, 100);
      for (let i = 0; i < 30 && still < 5; i++) {
        const p = await scrollPosition(ctx, tab.id, el && el.objectId);
        if (last && p.x === last.x && p.y === last.y) still++; else still = 0;
        last = p;
        await sleep(ctx, 100);
      }
    }
    const pos = await scrollPosition(ctx, tab.id, el && el.objectId);
    return { tab_id: tab.id, scroll_x: pos.x, scroll_y: pos.y };
  });
}

async function toolSelect(params, ctx) {
  if (params.ref === undefined || params.ref === null) throw bad("ref is required");
  if (typeof params.value !== "string") throw bad("value must be a string");
  const tab0 = await resolveTab(params);
  return withTab(ctx, tab0.id, async () => {
    const tab = await chrome.tabs.get(tab0.id).catch(() => { throw new ToolError("NO_TAB", "tab closed"); });
    const s = await ensureSession(ctx, tab);
    const el = await resolveRef(ctx, tab, s, params.ref);
    const r = await dbgSend(ctx, tab.id, "Runtime.callFunctionOn", {
      objectId: el.objectId,
      arguments: [{ value: params.value }],
      functionDeclaration: `function (v) {
        if (this.tagName !== "SELECT") return { error: "not-select" };
        const opts = Array.from(this.options);
        let idx = opts.findIndex((o) => o.value === v);
        if (idx < 0) idx = opts.findIndex((o) => (o.label || o.textContent || "").trim() === v);
        if (idx < 0) return { error: "no-match" };
        this.selectedIndex = idx;
        this.dispatchEvent(new Event("input", { bubbles: true }));
        this.dispatchEvent(new Event("change", { bubbles: true }));
        const o = opts[idx];
        return { value: o.value, label: (o.label || o.textContent || "").trim() };
      }`,
      returnByValue: true,
    });
    const v = r.result && r.result.value;
    if (!v || v.error === "not-select") throw bad("ref is not a <select> element");
    if (v.error === "no-match") throw bad(`no option with value or label ${params.value}`);
    return { tab_id: tab.id, value: v.value, label: v.label };
  });
}

async function visibleText(ctx, tabId) {
  const r = await dbgSend(ctx, tabId, "Runtime.evaluate", {
    expression: "document.body ? document.body.innerText : ''",
    returnByValue: true,
  });
  return (r.result && r.result.value) || "";
}

async function toolWait(params, ctx) {
  const given = ["text", "gone", "ms"].filter((k) => params[k] !== undefined && params[k] !== null);
  if (given.length !== 1) throw bad("give exactly one of text, gone or ms");
  const timeout = params.timeout_ms === undefined ? DEFAULT_WAIT_MS : params.timeout_ms;
  if (!Number.isInteger(timeout) || timeout <= 0 || timeout > MAX_WAIT_MS) throw bad(`timeout_ms must be 1 to ${MAX_WAIT_MS}`);
  if (given[0] !== "ms" && typeof params[given[0]] !== "string") throw bad(`${given[0]} must be a string`);
  if (given[0] === "ms" && (!Number.isInteger(params.ms) || params.ms < 0 || params.ms > MAX_WAIT_MS)) {
    throw bad(`ms must be 0 to ${MAX_WAIT_MS}`);
  }
  const tab0 = await resolveTab(params);
  return withTab(ctx, tab0.id, async () => {
    const tab = await chrome.tabs.get(tab0.id).catch(() => { throw new ToolError("NO_TAB", "tab closed"); });
    const s = await ensureSession(ctx, tab);
    if (given[0] === "ms") {
      await sleep(ctx, params.ms);
      return { tab_id: tab.id };
    }
    const deadline = Date.now() + timeout;
    for (;;) {
      if (s.dialogOpen) throw new ToolError("DIALOG_OPEN", "a JavaScript dialog is open on this tab");
      const t = await visibleText(ctx, tab.id);
      if (given[0] === "text" ? t.includes(params.text) : !t.includes(params.gone)) return { tab_id: tab.id };
      if (Date.now() >= deadline) {
        throw new ToolError("TIMEOUT", `${given[0] === "text" ? "text not found" : "text still present"} within ${timeout} ms`);
      }
      await sleep(ctx, 200);
    }
  });
}

// ---------------------------------------------------------------- popup status and wiring

chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  if (msg && msg.type === "airis-status") {
    sendResponse({ hostConnected: !!port, serverConnected, version: VERSION });
    return false;
  }
  if (msg && msg.type === "airis-stop") {
    sendResponse({ ok: true, stopped: stopAll() });
    return false;
  }
  if (msg && msg.type === "airis-fetch") {
    // Cross-origin stylesheet fetch for Dark Reader (host_permissions <all_urls>).
    let u;
    try { u = new URL(msg.url); } catch (e) { sendResponse({ ok: false, error: "bad url" }); return false; }
    if (!/^https?:$/.test(u.protocol)) { sendResponse({ ok: false, error: "scheme" }); return false; }
    fetch(u.href, { credentials: "omit" })
      .then((r) => (r.ok ? r.text() : Promise.reject(new Error(`HTTP ${r.status}`))))
      .then((text) => sendResponse({ ok: true, text }))
      .catch((e) => sendResponse({ ok: false, error: String(e && e.message) }));
    return true;
  }
  return false;
});

chrome.alarms.create("airis-backstop", { periodInMinutes: 0.5 });
chrome.alarms.onAlarm.addListener((alarm) => {
  if (alarm.name === "airis-backstop") {
    if (!port) connect();
    for (const tabId of Array.from(sessions.keys())) idleCheck(tabId);
  }
});

chrome.runtime.onInstalled.addListener(connect);
chrome.runtime.onStartup.addListener(connect);
connect();

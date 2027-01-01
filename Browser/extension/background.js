// Airis Browser extension, stage 1 (protocol "0.1").
// Talks to the native host "app.airis.browser" over Native Messaging and
// runs the tab tools (tabs, navigate, read, screenshot) through chrome.debugger.

const PROTOCOL = "0.1";
const HOST_NAME = "app.airis.browser";
const VERSION = chrome.runtime.getManifest().version;
const IDLE_MS = 60000;          // detach the debugger after this much idle time
const NAV_TIMEOUT_MS = 30000;   // wait for a page load
const HISTORY_SAME_DOC_MS = 3000; // history navigation: give up waiting for a load event after this
const TEXT_BUDGET = 200000;     // text + elements cap (characters)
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

async function handleRequest(req) {
  const id = req.id;
  try {
    const result = await dispatch(req.method, req.params || {});
    send({ type: "response", id, result: result || {} });
  } catch (e) {
    const code = e instanceof ToolError ? e.code : "INTERNAL";
    if (!(e instanceof ToolError)) console.error("request", req.method, "failed:", e);
    send({ type: "response", id, error: { code, message: String((e && e.message) || code) } });
  }
}

async function dispatch(method, params) {
  if (typeof params !== "object" || params === null || Array.isArray(params)) {
    throw new ToolError("BAD_REQUEST", "params must be an object");
  }
  switch (method) {
    case "tabs": return toolTabs(params);
    case "navigate": return toolNavigate(params);
    case "read": return toolRead(params);
    case "screenshot": return toolScreenshot(params);
    case "darkmode": return toolDarkmode(params);
    default:
      throw new ToolError("BAD_REQUEST", `unsupported method: ${method}`);
  }
}

// ---------------------------------------------------------------- tab helpers

function parseTabId(value) {
  if (value === undefined || value === null) return null;
  if (!Number.isInteger(value) || value < 0) throw new ToolError("BAD_REQUEST", "tab_id must be an integer");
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

const sessions = new Map(); // tabId -> { lastUsed, dialogOpen, loadWaiters:Set, idleTimer }
const tabQueues = new Map(); // tabId -> promise tail (serializes commands per tab)

function dbgSend(tabId, method, params) {
  return new Promise((resolve, reject) => {
    chrome.debugger.sendCommand({ tabId }, method, params || {}, (res) => {
      const err = chrome.runtime.lastError;
      if (err) {
        const msg = err.message || String(err);
        if (/No tab with given id|Target closed|Cannot find context|Inspected target navigated/i.test(msg)) {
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
  if (!s) return;
  clearTimeout(s.idleTimer);
  sessions.delete(tabId);
  chrome.debugger.detach({ tabId }, () => { void chrome.runtime.lastError; });
}

// Attach on demand (idempotent). Throws BLOCKED_PAGE / TAB_TAKEN / NO_TAB.
async function ensureSession(tab) {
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
    sessions.set(tab.id, { lastUsed: Date.now(), dialogOpen: false, loadWaiters: new Set(), idleTimer: null });
    touch(tab.id);
    await dbgSend(tab.id, "Page.enable");
    await dbgSend(tab.id, "Accessibility.enable").catch(() => {});
  }
  const s = sessions.get(tab.id);
  if (s.dialogOpen) throw new ToolError("DIALOG_OPEN", "a JavaScript dialog is open on this tab");
  return s;
}

chrome.debugger.onEvent.addListener((source, method, eventParams) => {
  const s = sessions.get(source.tabId);
  if (!s) return;
  if (method === "Page.loadEventFired") {
    for (const w of Array.from(s.loadWaiters)) w();
  } else if (method === "Page.javascriptDialogOpening") {
    s.dialogOpen = true;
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
function withTab(tabId, fn) {
  const prev = tabQueues.get(tabId) || Promise.resolve();
  const run = prev.then(fn);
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

// ---------------------------------------------------------------- tools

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
    if (params.url !== undefined && typeof params.url !== "string") {
      throw new ToolError("BAD_REQUEST", "url must be a string");
    }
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
  throw new ToolError("BAD_REQUEST", `unknown tabs action: ${action}`);
}

async function toolNavigate(params) {
  const hasUrl = params.url !== undefined;
  const hasAction = params.action !== undefined;
  if (hasUrl === hasAction) throw new ToolError("BAD_REQUEST", "exactly one of url or action is required");
  if (hasUrl && typeof params.url !== "string") throw new ToolError("BAD_REQUEST", "url must be a string");
  if (hasUrl) {
    try { new URL(params.url); } catch (e) { throw new ToolError("BAD_REQUEST", "url is not a valid URL"); }
  }
  if (hasAction && !["back", "forward", "reload"].includes(params.action)) {
    throw new ToolError("BAD_REQUEST", `unknown navigate action: ${params.action}`);
  }
  const tab0 = await resolveTab(params);
  return withTab(tab0.id, async () => {
    const tab = await chrome.tabs.get(tab0.id).catch(() => { throw new ToolError("NO_TAB", "tab closed"); });
    await ensureSession(tab);
    if (hasUrl) {
      const loaded = waitForLoad(tab.id, NAV_TIMEOUT_MS);
      const res = await dbgSend(tab.id, "Page.navigate", { url: params.url });
      if (res.errorText) throw new ToolError("INTERNAL", `navigate failed: ${res.errorText}`);
      if (res.loaderId) await loaded; // same-document navigation fires no load event
    } else if (params.action === "reload") {
      const loaded = waitForLoad(tab.id, NAV_TIMEOUT_MS);
      await dbgSend(tab.id, "Page.reload", {});
      await loaded;
    } else {
      const h = await dbgSend(tab.id, "Page.getNavigationHistory");
      const idx = h.currentIndex + (params.action === "back" ? -1 : 1);
      if (idx < 0 || idx >= h.entries.length) {
        throw new ToolError("BAD_REQUEST", `no ${params.action} history entry`);
      }
      const loaded = waitForLoad(tab.id, HISTORY_SAME_DOC_MS);
      await dbgSend(tab.id, "Page.navigateToHistoryEntry", { entryId: h.entries[idx].id });
      await loaded;
    }
    const after = await chrome.tabs.get(tab.id);
    return { tab_id: tab.id, url: after.url || "", title: after.title || "" };
  });
}

async function toolRead(params) {
  const tab0 = await resolveTab(params);
  return withTab(tab0.id, async () => {
    const tab = await chrome.tabs.get(tab0.id).catch(() => { throw new ToolError("NO_TAB", "tab closed"); });
    await ensureSession(tab);

    const ax = await dbgSend(tab.id, "Accessibility.getFullAXTree", {});
    const nodes = Array.isArray(ax.nodes) ? ax.nodes : [];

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

async function toolScreenshot(params) {
  if (params.light !== undefined && typeof params.light !== "boolean") {
    throw new ToolError("BAD_REQUEST", "light must be a boolean");
  }
  const light = params.light === true;
  const tab0 = await resolveTab(params);
  return withTab(tab0.id, async () => {
    const tab = await chrome.tabs.get(tab0.id).catch(() => { throw new ToolError("NO_TAB", "tab closed"); });
    await ensureSession(tab);
    if (!light) {
      const res = await dbgSend(tab.id, "Page.captureScreenshot", { format: "png" });
      if (!res.data) throw new ToolError("INTERNAL", "empty screenshot");
      return { data: res.data, mime: "image/png" };
    }
    // light: dark mode off in this tab only; always restored, even when the capture fails.
    await setDarkPaused(tab.id, true);
    try {
      const res = await dbgSend(tab.id, "Page.captureScreenshot", { format: "png" });
      if (!res.data) throw new ToolError("INTERNAL", "empty screenshot");
      return { data: res.data, mime: "image/png" };
    } finally {
      await setDarkPaused(tab.id, false);
    }
  });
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
  if (!["on", "off", "status"].includes(action)) throw new ToolError("BAD_REQUEST", `unknown darkmode action: ${action}`);
  const scope = params.scope === undefined ? "all" : params.scope;
  if (!["site", "all"].includes(scope)) throw new ToolError("BAD_REQUEST", `unknown darkmode scope: ${scope}`);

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
      if (!site) throw new ToolError("BAD_REQUEST", "site scope needs a tab on an http(s) page");
      excluded = excluded.filter((h) => h !== site);
      if (action === "off") excluded.push(site);
    }
    await chrome.storage.local.set({ darkEnabled: enabled, excluded });
  }
  return { enabled, site, site_excluded: site ? excluded.includes(site) : false };
}

// ---------------------------------------------------------------- popup status + wiring

chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
  if (msg && msg.type === "airis-status") {
    sendResponse({ hostConnected: !!port, serverConnected, version: VERSION });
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

// 팝업: 연결 상태, 버전, 어두운 화면 스위치, 사이트별 끄기 스위치.
const HTTP = /^https?:$/;

function setState(id, ok, onText, offText) {
  const el = document.getElementById(id);
  el.textContent = ok ? onText : offText;
  el.className = ok ? "ok" : "ng";
}

function refreshStatus() {
  chrome.runtime.sendMessage({ type: "airis-status" }, (res) => {
    if (chrome.runtime.lastError || !res) {
      setState("host", false, "", "확인 불가");
      setState("server", false, "", "확인 불가");
      return;
    }
    setState("host", res.hostConnected, "연결됨", "끊김");
    setState("server", res.serverConnected, "연결됨", "끊김");
    document.getElementById("version").textContent = res.version;
  });
}

// The page the user was last on: the most recently accessed http(s) tab in this window.
// When this popup is opened as a tab, it is skipped because it is not http(s).
async function currentSite() {
  const tabs = await chrome.tabs.query({ currentWindow: true });
  const web = tabs
    .filter((t) => { try { return HTTP.test(new URL(t.url || "").protocol); } catch (e) { return false; } })
    .sort((a, b) => (b.lastAccessed || 0) - (a.lastAccessed || 0));
  return web.length ? new URL(web[0].url).hostname : null;
}

async function refreshDark() {
  const site = await currentSite();
  const s = await chrome.storage.local.get({ darkEnabled: false, excluded: [] });
  const excluded = Array.isArray(s.excluded) ? s.excluded : [];
  const global = document.getElementById("global");
  const siteBox = document.getElementById("site");
  global.checked = !!s.darkEnabled;
  siteBox.checked = !!site && excluded.includes(site);
  siteBox.disabled = !site;
  document.getElementById("sitehint").textContent = site ? site : "http(s) 페이지에서만 사용할 수 있습니다";
}

document.getElementById("global").addEventListener("change", async (e) => {
  await chrome.storage.local.set({ darkEnabled: e.target.checked });
});

document.getElementById("site").addEventListener("change", async (e) => {
  const site = await currentSite();
  if (!site) return;
  const s = await chrome.storage.local.get({ excluded: [] });
  const excluded = (Array.isArray(s.excluded) ? s.excluded : []).filter((h) => h !== site);
  if (e.target.checked) excluded.push(site);
  await chrome.storage.local.set({ excluded });
});

// 중지: abort every running command (they fail with STOPPED) and detach the debugger from all tabs.
document.getElementById("stop").addEventListener("click", () => {
  chrome.runtime.sendMessage({ type: "airis-stop" }, (res) => {
    const msg = chrome.runtime.lastError || !res ? "중지하지 못했습니다" : `중지했습니다 (진행 중이던 명령 ${res.stopped}개)`;
    document.getElementById("stopped").textContent = msg;
  });
});

refreshStatus();
refreshDark();
setInterval(refreshStatus, 1000);
chrome.storage.onChanged.addListener(() => refreshDark());

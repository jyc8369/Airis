// Dark mode content script (all frames, document_start).
// Applies the vendored Dark Reader (vendor/darkreader.js) when the global switch is on
// and this hostname is not excluded. Cross-origin CSS is fetched through the service worker:
// Dark Reader's cross-origin CSS path uses DarkReader.Plugins.fetch, and its generic fetcher
// (setFetchMethod) gets the same relay.
(() => {
  const PAUSE_MS = 150; // time for the page to repaint after a switch

  let enabled = false;
  let excluded = [];
  let paused = false;
  let applied = false;
  const host = location.hostname;

  // Callback form: vendor/darkreader.js wraps chrome.runtime.sendMessage and returns undefined,
  // so the promise form cannot be used here.
  function relay(url) {
    return new Promise((resolve, reject) => {
      chrome.runtime.sendMessage({ type: "airis-fetch", url }, (r) => {
        const err = chrome.runtime.lastError;
        if (err) return reject(new Error(err.message));
        if (!r || !r.ok) return reject(new Error((r && r.error) || "fetch failed"));
        resolve(r.text);
      });
    });
  }

  DarkReader.setFetchMethod((url) => relay(url).then((text) => new Response(text)));
  DarkReader.Plugins = DarkReader.Plugins || {};
  DarkReader.Plugins.fetch = (request) => relay(request.url);

  function wanted() {
    return !paused && enabled && !excluded.includes(host);
  }

  function sync() {
    if (wanted()) {
      if (!applied) {
        DarkReader.enable({});
        applied = true;
      }
    } else if (applied) {
      DarkReader.disable();
      applied = false;
    }
  }

  chrome.storage.local.get({ darkEnabled: false, excluded: [] }).then((s) => {
    enabled = !!s.darkEnabled;
    excluded = Array.isArray(s.excluded) ? s.excluded : [];
    sync();
  });

  chrome.storage.onChanged.addListener((changes, area) => {
    if (area !== "local") return;
    if (changes.darkEnabled) enabled = !!changes.darkEnabled.newValue;
    if (changes.excluded) excluded = Array.isArray(changes.excluded.newValue) ? changes.excluded.newValue : [];
    sync();
  });

  // Used by the screenshot tool with light:true.
  chrome.runtime.onMessage.addListener((msg, _sender, sendResponse) => {
    if (!msg || (msg.type !== "airis-dark-pause" && msg.type !== "airis-dark-resume")) return false;
    paused = msg.type === "airis-dark-pause";
    sync();
    setTimeout(() => sendResponse({ ok: true, applied }), PAUSE_MS);
    return true;
  });
})();

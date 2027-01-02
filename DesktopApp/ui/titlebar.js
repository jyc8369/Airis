// Title bar for every platform: the name, the Chat, Docs, Agents and Dashboard tabs (app.js wires them), and on Windows the window buttons.
// Rust decides the kind (titlebar_kind in src-tauri/src/main.rs). "native" keeps the OS title bar and this bar shows only the tabs.
(() => {
  "use strict";
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const root = document.documentElement;
  const bar = document.getElementById("titlebar");
  const controls = document.getElementById("tb-controls");
  const maxButton = document.getElementById("tb-max");

  // The restore icon shows while maximized. Fullscreen (macOS) hides the traffic lights, so the left padding goes.
  function applyState(state) {
    root.classList.toggle("maximized", state.maximized);
    root.classList.toggle("fullscreen", state.fullscreen);
    const label = state.maximized ? "Restore" : "Maximize";
    maxButton.setAttribute("aria-label", label);
    maxButton.title = label;
  }

  function run(command) {
    invoke(command).catch((e) => console.error(e));
  }

  // Listens before asking for the state, so a change in between is not missed.
  listen("window-state", ({ payload }) => applyState(payload));
  document.getElementById("tb-min").addEventListener("click", () => run("window_minimize"));
  maxButton.addEventListener("click", () => run("window_toggle_maximize"));
  document.getElementById("tb-close").addEventListener("click", () => run("window_close"));

  // Shows the bar. Only the window buttons depend on the kind. If the kind cannot be read, the bar still shows the tabs.
  function show(kind) {
    root.dataset.titlebar = kind;
    controls.hidden = kind !== "windows";
    bar.hidden = false;
    if (kind !== "native") invoke("window_state").then(applyState).catch((e) => console.error(e));
  }

  invoke("titlebar")
    .then(show)
    .catch((e) => {
      console.error(e);
      show("native");
    });
})();

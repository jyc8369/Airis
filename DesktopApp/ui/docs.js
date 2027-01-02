// Documents: a read-only view of the vault copy. The sidebar tree and the right-hand pane (tabs, note, graph) live here.
// The list and sync are done by core (Rust); this file only draws and handles presses.
// Bodies are not built as HTML strings; nodes are drawn with createElement and textContent.
(function (root) {
  "use strict";

  const { invoke } = window.__TAURI__.core;
  const A = root.Airis;
  const G = root.AirisGraph;
  const $ = (id) => document.getElementById(id);
  const ALLOWED = new Set(["p", "h1", "h2", "h3", "h4", "h5", "h6", "blockquote", "pre", "ol", "ul", "li",
    "em", "strong", "del", "a", "table", "tr", "th", "td", "code", "br", "hr"]);
  const MIME = { png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp" };
  const STORE_KEY = "airis.docs";
  const GROUPS = [["in_progress", "In progress"], ["plans", "Plans"], ["hold", "On hold"]];
  const MAC = navigator.platform.startsWith("Mac");

  const saved = A.parseDocsSaved(readStored());
  let paneOpen = saved.open; // the user's choice: the pane is open (the side conversation may cover it)
  let paneWidth = saved.width;
  let dtabs = A.docTabsFrom(saved); // { tabs: [{ id, path, back }], active }
  let visible = false; // whether the pane is on screen (app.js decides through rightSlot)
  let full = false; // the Docs tab: the pane fills the window beside the tree. Opening docs here does not change paneOpen.
  let noteKeep = null; // { path, top }: the note's scroll position when the pane was hidden, kept for the same note
  let view = "note"; // what the pane shows: "note" or "graph"
  let picking = false; // the Chat tab's pane shows the tree although a doc is open ("+" was pressed)
  let sectionOpen = saved.sectionOpen;
  const expanded = new Set(saved.folders); // expanded folder paths in the tree
  const groupsOpen = new Set(saved.groups); // expanded shortcut groups
  const views = new Map(); // folder path -> { listing, shortcuts } or { error }; "" is the vault root
  const pending = new Set(); // folders being fetched
  let syncedAt = 0;
  let lastError = "";
  let failures = 0; // failed syncs in a row; after one, the next quiet sync waits longer (state.js docsLiveDelay)
  let running = false; // a sync is going: the timer is not armed meanwhile
  let stale = false; // the saved copy changed but the screen is not redrawn yet (the user was selecting or commenting)
  let timer = 0; // the timer of the next quiet sync
  let paintTicket = 0; // late note or graph responses are discarded
  let graphState = null; // { graph, specs, plans, view, canvas, ctx, w, h, dpr, drag, raf, ... }

  $("docs-toggle-kbd").textContent = MAC ? "⌘\\" : "Ctrl+\\";

  function readStored() {
    try {
      return localStorage.getItem(STORE_KEY);
    } catch (e) {
      return null; // Without storage, the state lasts for this run only
    }
  }

  function save() {
    const data = {
      open: paneOpen,
      width: paneWidth,
      ...A.docTabsSaved(dtabs),
      sectionOpen,
      folders: [...expanded],
      groups: [...groupsOpen],
    };
    try {
      localStorage.setItem(STORE_KEY, JSON.stringify(data));
    } catch (e) {
      // Even if saving fails, the state is kept for the rest of this run.
    }
  }

  function el(tag, cls, text) {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  function when(ts) {
    if (!ts) return "";
    const d = new Date(ts * 1000);
    const p = (n) => String(n).padStart(2, "0");
    return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
  }

  function errorText(e) {
    return typeof e === "string" ? e : (e && e.message) || String(e);
  }

  function stem(path) {
    return path.split("/").pop().replace(/\.md$/i, "");
  }

  function newId() {
    return "t" + Date.now().toString(36) + Math.random().toString(36).slice(2, 7);
  }

  function activeTab() {
    return dtabs.tabs.find((t) => t.id === dtabs.active) || null;
  }

  // ---- Visibility (app.js decides the place; this file tells it about the user's changes) ----

  function isOpen() {
    return paneOpen;
  }

  function applyWidth() {
    const w = A.clampDocsWidth(paneWidth || A.defaultDocsWidth(innerWidth), innerWidth);
    $("docs-pane").style.width = w + "px";
  }

  // Called by app.js whenever the right-hand place is laid out. Draws the pane only when it appears, so an unrelated
  // layout pass does not reload the note (and its scroll position). Callers that change the pane redraw it themselves.
  function setVisible(show) {
    const changed = show !== visible;
    if (!show) picking = false;
    if (changed && !show) {
      // Hiding the pane resets its scroll position, so it is remembered for the same note.
      noteKeep = { path: $("docs-note").dataset.path || "", top: $("docs-note").scrollTop };
    }
    visible = show;
    $("docs-pane").hidden = !show;
    $("docs-toggle").classList.toggle("on", paneOpen);
    $("docs-toggle").setAttribute("aria-pressed", String(paneOpen));
    if (!show) {
      if (changed) stopGraph();
      armTimer();
      return;
    }
    if (!changed) return;
    applyWidth();
    renderPane();
    wake();
  }

  function notify() {
    document.dispatchEvent(new CustomEvent("docs-change", { detail: { open: paneOpen } }));
  }

  // Switches between the Docs tab (full) and the chat screen. Leaving the Docs tab does not change the pane's own state.
  function setFull(on) {
    full = on;
    placeSection();
    if (visible) renderPane();
    if (on) wake();
  }

  // The tree is one node that moves: the sidebar in the Docs tab, the pane's picker in the Chat tab.
  function placeSection() {
    const section = $("docs-section");
    if (full) {
      const side = $("sidebar");
      if (section.parentNode !== side) side.insertBefore(section, $("side-foot"));
    } else if (section.parentNode !== $("docs-picker")) {
      $("docs-picker").append(section);
    }
  }

  // Shows the pane in front of the side conversation. Opening it downloads again.
  function reveal() {
    if (full) return; // in the Docs tab the pane is always on screen
    const was = paneOpen;
    paneOpen = true;
    save();
    notify();
    if (!was) wake();
  }

  function hidePane() {
    if (full || !paneOpen) return;
    paneOpen = false;
    save();
    notify();
  }

  // A pane that is on screen is closed; a pane that is open but covered by the side conversation is brought forward.
  // In the Docs tab there is nothing to toggle.
  function toggle() {
    if (full) return;
    if (paneOpen && visible) hidePane();
    else reveal();
  }

  // Shows a short message in the bar of the pane (app.js uses it for errors while the Docs tab is shown).
  function flash(text) {
    setMsg(text);
  }

  // Shows a short confirmation in the bar of the pane (not an error).
  function confirm(text) {
    setMsg(text, true);
  }

  // Esc in the Chat tab: leaves the tree picker when a doc is open, so the pane shows the doc again. Returns whether it did.
  function leavePicker() {
    if (full || !visible || !picking || !activeTab()) return false;
    picking = false;
    renderPane();
    return true;
  }

  // ---- Tabs ----

  // A single press shows the note in the preview tab; a double press, Ctrl/Cmd or a middle press pins it (see state.js).
  function openPath(path, pin) {
    A.docTabOpen(dtabs, path, newId(), pin ? "pin" : "preview");
    view = "note";
    picking = false;
    save();
    reveal();
    if (visible) renderPane();
  }

  // A press on a tree row: a double click (detail 2) or Ctrl/Cmd pins the note.
  function openFromEvent(path, e) {
    openPath(path, !!e && (e.ctrlKey || e.metaKey || e.detail >= 2));
  }

  function pinTab(id) {
    if (!A.docTabPin(dtabs, id)) return;
    save();
    renderPane();
  }

  function selectTab(id) {
    dtabs.active = id;
    view = "note";
    save();
    renderPane();
  }

  function closeTab(id) {
    A.docTabClose(dtabs, id);
    save();
    renderPane();
  }

  // A wikilink moves the current tab when it is the preview tab (Back returns to the note it showed before).
  // From a pinned tab it opens the note in the preview tab, so pinned tabs are not changed by a click.
  function navigate(path) {
    const t = activeTab();
    if (!t || !t.preview) return openPath(path, false);
    A.docTabNavigate(dtabs, t.id, path);
    save();
    renderPane();
  }

  function goBack() {
    const t = activeTab();
    if (!t || !A.docTabBack(dtabs, t.id)) return;
    save();
    renderPane();
  }

  function renderTabs() {
    const bar = $("docs-tabs");
    bar.replaceChildren();
    for (const t of dtabs.tabs) {
      const on = t.id === dtabs.active;
      const name = stem(t.path);
      const tab = el("div", "side-tab docs-tab" + (on ? " on" : "") + (t.preview ? " preview" : ""));
      tab.setAttribute("role", "tab");
      tab.setAttribute("aria-selected", String(on));
      tab.title = t.preview ? t.path + " (preview: double-click to keep it open)" : t.path;
      tab.append(el("span", "side-tab-name", name));
      const x = el("button", "side-tab-x", "✕");
      x.type = "button";
      x.setAttribute("aria-label", `Close ${name} tab`);
      x.addEventListener("click", (e) => {
        e.stopPropagation();
        closeTab(t.id);
      });
      tab.append(x);
      tab.addEventListener("click", () => selectTab(t.id));
      tab.addEventListener("dblclick", () => pinTab(t.id));
      bar.append(tab);
    }
  }

  function renderCrumb(path) {
    const crumb = $("docs-crumb");
    crumb.replaceChildren();
    if (!path) return;
    const parts = path.replace(/\.md$/i, "").split("/");
    parts.forEach((p, i) => {
      if (i) crumb.append(el("span", "docs-crumb-sep", "/"));
      crumb.append(el(i === parts.length - 1 ? "b" : "span", "", p));
    });
  }

  // Errors are drawn in red; a confirmation (ok = true) is not.
  function setMsg(text, ok) {
    const line = $("docs-msg");
    line.textContent = text || "";
    line.classList.toggle("bad", !!text && !ok);
  }

  function showPlaceholder(text) {
    $("docs-note").hidden = true;
    $("docs-graph-wrap").hidden = true;
    const box = $("docs-placeholder");
    box.textContent = text;
    box.hidden = false;
  }

  // Draws the pane from the state: tabs, crumb, back, and one of the note, the graph, the tree picker or the placeholder.
  function renderPane() {
    if (!visible) return;
    renderTabs();
    renderTree();
    const t = activeTab();
    const inGraph = view === "graph";
    const picker = A.docsPickerShown({ full, graph: inGraph, picking, hasDoc: !!t });
    $("docs-picker").hidden = !picker;
    $("docs-graph-btn").textContent = inGraph ? "Docs" : "Graph";
    $("docs-back").hidden = inGraph || !t || !t.back.length;
    if (inGraph) {
      renderCrumb("");
      $("docs-placeholder").hidden = true;
      $("docs-note").hidden = true;
      showGraph();
      return;
    }
    stopGraph();
    $("docs-graph-wrap").hidden = true;
    if (picker) {
      // The note is hidden, not removed: its scroll position is kept for the same note.
      if (!$("docs-note").hidden) noteKeep = { path: $("docs-note").dataset.path || "", top: $("docs-note").scrollTop };
      $("docs-note").hidden = true;
      $("docs-placeholder").hidden = true;
      renderCrumb(t ? t.path : "");
      return;
    }
    if (!t) {
      renderCrumb("");
      return showPlaceholder("Pick a doc.");
    }
    $("docs-placeholder").hidden = true;
    loadNote(t.path);
  }

  // ---- Sidebar: status, section, tree ----

  function renderStatus(busy) {
    const line = $("docs-status");
    line.className = "docs-status";
    let text;
    if (busy) {
      text = busy;
    } else if (lastError) {
      line.classList.add("bad");
      const reason = /does not support|지원하지 않습니다/.test(lastError) ? lastError : "Offline, showing saved docs";
      text = reason + (syncedAt ? ` · last synced ${when(syncedAt)}` : "") +
        (reason === lastError ? "" : ` (${lastError})`);
    } else {
      text = syncedAt ? `Synced just now · ${when(syncedAt)}` : "Not synced yet";
    }
    line.textContent = text;
    line.title = text;
  }

  function applySection() {
    $("docs-section").classList.toggle("collapsed", !sectionOpen);
    $("docs-fold").setAttribute("aria-expanded", String(sectionOpen));
    $("docs-fold-caret").textContent = sectionOpen ? "⌄" : "›";
  }

  function setSection(open) {
    sectionOpen = open;
    applySection();
    save();
    if (open) wake();
  }

  async function fetchListing(folder) {
    if (pending.has(folder)) return;
    pending.add(folder);
    try {
      views.set(folder, await invoke("docs_list", { folder }));
    } catch (e) {
      views.set(folder, { error: errorText(e) });
    } finally {
      pending.delete(folder);
    }
  }

  function ensureListing(folder) {
    if (views.has(folder) || pending.has(folder)) return;
    fetchListing(folder).then(renderTree);
  }

  function nodeRow(o) {
    const b = el("button", "docs-node" + (o.selected ? " on" : ""));
    b.type = "button";
    b.style.paddingLeft = `${8 + o.depth * 14}px`;
    if (o.title) b.title = o.title;
    if (o.expanded !== undefined) b.setAttribute("aria-expanded", String(o.expanded));
    b.append(el("span", "docs-caret", o.caret || ""), el("span", "docs-node-name", o.label));
    if (o.count !== undefined) b.append(el("span", "docs-node-count", o.count));
    b.disabled = !!o.disabled;
    b.addEventListener("click", o.onClick);
    return b;
  }

  function noteRow(path, depth) {
    const t = activeTab();
    const row = nodeRow({
      label: stem(path), depth, title: path, selected: !!t && t.path === path,
      onClick: (e) => openFromEvent(path, e),
    });
    row.dataset.path = path;
    row.addEventListener("auxclick", (e) => {
      if (e.button !== 1) return;
      e.preventDefault(); // a middle click pins the note
      openPath(path, true);
    });
    return row;
  }

  function info(text, depth) {
    const p = el("p", "docs-empty", text);
    p.style.paddingLeft = `${8 + depth * 14}px`;
    return p;
  }

  function renderTree() {
    const tree = $("docs-tree");
    tree.replaceChildren();
    const rootView = views.get("");
    if (!rootView) {
      tree.append(info("Loading…", 0));
      ensureListing("");
      return;
    }
    if (rootView.error) {
      tree.append(info(rootView.error, 0));
      return;
    }
    const s = rootView.shortcuts;
    const current = activeTab();
    for (const [key, label] of GROUPS) {
      if (key === "hold") {
        tree.append(nodeRow({
          label, depth: 0, count: s.hold ? "1" : "0", disabled: !s.hold,
          title: s.hold ? s.hold.path : "",
          selected: !!s.hold && !!current && current.path === s.hold.path,
          onClick: (e) => s.hold && openFromEvent(s.hold.path, e),
        }));
        continue;
      }
      const notes = s[key] || [];
      const open = groupsOpen.has(key);
      tree.append(nodeRow({
        label, depth: 0, count: String(notes.length), caret: open ? "⌄" : "›", expanded: open,
        onClick: () => toggleGroup(key),
      }));
      if (open) {
        for (const n of notes) tree.append(noteRow(n.path, 1));
        if (!notes.length) tree.append(info("No notes.", 1));
      }
    }
    tree.append(el("div", "docs-sep"));
    renderListing(tree, "", 0);
    if (!rootView.listing.folders.length && !rootView.listing.notes.length) {
      tree.append(info("No docs received yet.", 0));
    }
  }

  // Draws the subfolders and notes of one folder. Expanded folders that are not read yet are read now.
  function renderListing(container, folder, depth) {
    const v = views.get(folder);
    if (!v || v.error) return;
    for (const f of v.listing.folders) {
      const open = expanded.has(f.path);
      container.append(nodeRow({
        label: f.name, depth, count: String(f.count), caret: open ? "⌄" : "›", expanded: open,
        title: f.path, onClick: () => toggleFolder(f.path),
      }));
      if (!open) continue;
      const child = views.get(f.path);
      if (child && child.error) container.append(info(child.error, depth + 1));
      else if (child) renderListing(container, f.path, depth + 1);
      else {
        container.append(info("Loading…", depth + 1));
        ensureListing(f.path);
      }
    }
    for (const n of v.listing.notes) container.append(noteRow(n.path, depth));
  }

  function toggleFolder(path) {
    if (expanded.has(path)) expanded.delete(path);
    else {
      expanded.add(path);
      ensureListing(path);
    }
    save();
    renderTree();
  }

  function toggleGroup(key) {
    if (groupsOpen.has(key)) groupsOpen.delete(key);
    else groupsOpen.add(key);
    save();
    renderTree();
  }

  // ---- Download ----

  // Only one sync runs at a time; a request made meanwhile is run once more after it (state.js createSyncGate).
  // A loud sync shows "Fetching…" and disables the refresh button. A quiet one (the timer, focus, a turn ending) does
  // neither, and changes the screen only if the saved copy changed.
  const gate = A.createSyncGate(runSync);
  function sync(loud) {
    return gate.request(!!loud);
  }

  // The first time, or when a view is opened, the docs are fetched loudly so the progress shows; later quietly.
  function wake() {
    return sync(!syncedAt);
  }

  function onScreen() {
    return visible && !document.hidden;
  }

  // Quiet sync every 5 s (30 s after a failure) while the docs are on screen. The timer is not armed while a sync runs;
  // the end of the sync arms it again.
  function armTimer() {
    if (!onScreen()) {
      clearTimeout(timer);
      timer = 0;
      return;
    }
    if (timer || running) return;
    timer = setTimeout(() => {
      timer = 0;
      if (onScreen()) sync(false);
    }, A.docsLiveDelay(failures));
  }

  // Focus, coming back to the front, and a turn ending: sync at once while the docs are on screen.
  function refresh() {
    if (onScreen()) sync(false);
    else armTimer();
  }

  // Whether a redraw would interrupt the user: text selected in the docs, the menu open, or the comment box open.
  function busyNow() {
    const sel = window.getSelection();
    let selecting = false;
    if (sel && sel.rangeCount && !sel.isCollapsed) {
      const at = sel.anchorNode;
      const base = at && (at.nodeType === Node.ELEMENT_NODE ? at : at.parentElement);
      selecting = !!(base && base.closest && base.closest("#docs-pane, #docs-section"));
    }
    return $("quicklook").open || A.docsBusy({ selection: selecting, menuOpen: !$("menu").hidden, boxOpen: !$("quote-box").hidden });
  }

  async function runSync(loud) {
    running = true;
    clearTimeout(timer);
    timer = 0;
    if (loud) {
      renderStatus("Fetching…");
      $("docs-refresh").disabled = true;
    }
    let report = null;
    try {
      report = await invoke("docs_sync");
      syncedAt = report.synced_at;
      lastError = "";
      failures = 0;
    } catch (e) {
      lastError = errorText(e);
      failures += 1;
    }
    if (loud) $("docs-refresh").disabled = false;
    try {
      if (report && report.changed) stale = true;
      const plan = A.docsRedraw({ want: stale || loud, busy: busyNow() });
      stale = plan.stale;
      renderStatus();
      if (plan.draw) await redraw();
    } finally {
      running = false;
      armTimer();
    }
  }

  // Reads the root and the expanded folders again, then the open tab. The tree and the note keep their scroll, expanded
  // folders and tabs. If the user becomes busy while the folders are read, the change waits for the next sync.
  async function redraw() {
    await Promise.all(["", ...expanded].map((f) => fetchListing(f)));
    if (busyNow()) {
      stale = true;
      return;
    }
    stale = false;
    renderStatus();
    renderTree();
    // The graph is not redrawn in place: that would reset its zoom and position. It is drawn again when it is opened.
    if (visible && view !== "graph") renderPane();
  }

  // ---- Right: note ----

  async function loadNote(path) {
    const mine = ++paintTicket;
    renderCrumb(path);
    let note;
    try {
      note = await invoke("docs_note", { path });
    } catch (e) {
      if (mine !== paintTicket) return;
      return showPlaceholder(errorText(e));
    }
    if (mine !== paintTicket || !visible) return;
    setMsg("");
    renderNote(note);
  }

  // A note that is drawn again keeps its scroll position; another note starts at the top.
  function renderNote(note) {
    const box = $("docs-note");
    const sameNote = box.dataset.path === note.path;
    const top = noteKeep && noteKeep.path === note.path ? noteKeep.top : sameNote ? box.scrollTop : 0;
    noteKeep = null;
    box.replaceChildren();
    box.dataset.path = note.path;
    box.hidden = false;
    $("docs-graph-wrap").hidden = true;
    box.append(el("h1", "docs-title", note.title));
    box.append(el("div", "docs-path", note.path));
    for (const block of note.blocks) {
      if (block.k === "img") box.append(imageBlock(block));
      else for (const n of block.n) box.append(renderNode(n));
    }
    if (!note.blocks.length) box.append(el("p", "docs-empty", "No content."));
    box.scrollTop = top;
    root.AirisDiagrams.drawAll(box); // the diagrams module loads only when this note has one
  }

  // Draws one branch of the tree into the DOM. Tags that are not allowed are kept only as plain text.
  function renderNode(n) {
    if (typeof n === "string") return document.createTextNode(n);
    if (n.t === "pre" && n.a === "mermaid") return diagramBlock(n);
    if (!ALLOWED.has(n.t)) {
      const span = document.createDocumentFragment();
      for (const c of n.c || []) span.append(renderNode(c));
      return span;
    }
    const node = document.createElement(n.t);
    if (n.t === "a") linkInto(node, n.a || "");
    if (n.t === "ol" && n.a) node.start = parseInt(n.a, 10) || 1;
    if ((n.t === "td" || n.t === "th") && n.a) node.className = "align-" + n.a;
    if (n.t === "pre" && n.a) node.dataset.lang = n.a;
    for (const c of n.c || []) node.append(renderNode(c));
    if (n.t === "table") {
      const wrap = el("div", "docs-table");
      wrap.append(node);
      return wrap;
    }
    return node;
  }

  // The text of a node without its markup (the source of a diagram).
  function plainText(n) {
    if (typeof n === "string") return n;
    return (n.c || []).map(plainText).join("");
  }

  // A mermaid block: a figure that the diagrams module draws. Its source stays in a details element, so it can be copied.
  function diagramBlock(n) {
    const text = plainText(n);
    const box = el("figure", "docs-diagram");
    box.dataset.src = text;
    const source = el("details", "docs-diagram-source");
    const pre = el("pre", "", text);
    pre.dataset.lang = "mermaid";
    source.append(el("summary", "", "Source"), pre);
    box.append(el("div", "docs-diagram-view", "Drawing diagram\u2026"), source);
    return box;
  }

  function linkInto(node, href) {
    if (href.startsWith("wiki:")) {
      node.className = "wiki";
      node.href = "#";
      let target = href.slice(5);
      try { target = decodeURIComponent(target); } catch { /* keep as is */ }
      node.addEventListener("click", (e) => { e.preventDefault(); openTarget(target); });
      return;
    }
    if (/^(https?:|mailto:)/i.test(href)) {
      node.className = "ext";
      node.addEventListener("click", (e) => {
        e.preventDefault();
        invoke("open_link", { url: href }).catch((err) => setMsg(errorText(err)));
      });
    }
  }

  async function openTarget(target) {
    try {
      const path = await invoke("docs_resolve", { target });
      if (!path) return setMsg(`Can't find doc ‘${target}’.`);
      navigate(path);
    } catch (e) {
      setMsg(errorText(e));
    }
  }

  function imageBlock(block) {
    const fig = el("figure", "docs-image");
    const img = el("img");
    img.alt = block.name;
    if (block.w) img.style.width = `${block.w}px`;
    const button = el("button", "docs-image-open");
    button.type = "button";
    button.disabled = true;
    button.setAttribute("aria-label", `View larger: ${block.name}`);
    button.append(img);
    fig.append(button);
    img.addEventListener("load", () => { button.disabled = false; });
    button.addEventListener("click", () => root.AirisQuicklook({ name: block.name, url: img.src, origin: button }));
    const ext = block.name.split(".").pop().toLowerCase();
    invoke("docs_image", { name: block.name })
      .then((buf) => {
        img.src = URL.createObjectURL(new Blob([buf], { type: MIME[ext] || "application/octet-stream" }));
      })
      .catch(() => fig.append(el("div", "docs-missing", `Image not found: ${block.name}`)));
    return fig;
  }

  // ---- Right: graph ----

  async function showGraph() {
    const mine = ++paintTicket;
    let graph;
    try {
      graph = await invoke("docs_graph");
    } catch (e) {
      if (mine !== paintTicket) return;
      return setMsg(errorText(e));
    }
    if (mine !== paintTicket || !visible || view !== "graph") return;
    $("docs-note").hidden = true;
    $("docs-placeholder").hidden = true;
    $("docs-graph-wrap").hidden = false;
    startGraph(graph);
  }

  function startGraph(graph) {
    const canvas = $("docs-canvas");
    const wrap = $("docs-graph-wrap");
    const rect = wrap.getBoundingClientRect();
    const w = Math.max(200, rect.width);
    const h = Math.max(200, rect.height);
    const dpr = window.devicePixelRatio || 1;
    canvas.width = Math.round(w * dpr);
    canvas.height = Math.round(h * dpr);
    canvas.style.width = `${w}px`;
    canvas.style.height = `${h}px`;
    const stretched = G.stretchToAspect(graph, h / w);
    const specs = G.labelSpecs(stretched);
    const plans = G.planLabels(specs);
    const fit = G.fitLabeledView(stretched, specs, plans, w, h);
    graphState = {
      graph: stretched, specs, plans, canvas, ctx: canvas.getContext("2d"), w, h, dpr,
      view: { scale: fit.scale, panX: w / 2 - fit.centreX, panY: h / 2 - fit.centreY },
      selected: -1, drag: null, raf: 0, empty: !graph.nodes.length, source: graph,
    };
    // When the pane size changes, redraw at the new size. The canvas stays fixed at the size it was created with.
    if (!canvas.dataset.bound && typeof ResizeObserver !== "undefined") {
      new ResizeObserver(() => {
        if (!graphState || !visible || view !== "graph") return;
        const r = wrap.getBoundingClientRect();
        if (r.width < 1 || r.height < 1) return;
        if (Math.abs(Math.max(200, r.width) - graphState.w) < 1 && Math.abs(Math.max(200, r.height) - graphState.h) < 1) return;
        const source = graphState.source;
        cancelAnimationFrame(graphState.raf);
        startGraph(source);
      }).observe(wrap);
    }
    if (!canvas.dataset.bound) {
      canvas.dataset.bound = "1";
      canvas.addEventListener("pointerdown", onDown);
      canvas.addEventListener("pointermove", onMove);
      canvas.addEventListener("pointerup", onUp);
      canvas.addEventListener("pointercancel", () => { if (graphState) graphState.drag = null; });
      canvas.addEventListener("wheel", onWheel, { passive: false });
    }
    scheduleDraw();
  }

  function stopGraph() {
    if (graphState) cancelAnimationFrame(graphState.raf);
    graphState = null;
  }

  function pointIn(e) {
    const r = graphState.canvas.getBoundingClientRect();
    return [e.clientX - r.left, e.clientY - r.top];
  }

  function onDown(e) {
    if (!graphState) return;
    const [x, y] = pointIn(e);
    graphState.drag = { x, y, moved: false };
    graphState.canvas.setPointerCapture(e.pointerId);
  }

  function onMove(e) {
    const g = graphState;
    if (!g) return;
    const [x, y] = pointIn(e);
    if (!g.drag) {
      const hit = G.hitLabel(g.specs, g.plans, g.view, x, y) >= 0 || G.hitNode(g.graph, g.view, x, y) >= 0;
      g.canvas.style.cursor = hit ? "pointer" : "grab";
      return;
    }
    const dx = x - g.drag.x;
    const dy = y - g.drag.y;
    if (!g.drag.moved && Math.hypot(dx, dy) < 4) return;
    g.drag.moved = true;
    g.view = { ...g.view, panX: g.view.panX + dx, panY: g.view.panY + dy };
    g.drag.x = x;
    g.drag.y = y;
    g.canvas.style.cursor = "grabbing";
    scheduleDraw();
  }

  function onUp(e) {
    const g = graphState;
    if (!g || !g.drag) return;
    const moved = g.drag.moved;
    g.drag = null;
    if (moved) return;
    const [x, y] = pointIn(e);
    const li = G.hitLabel(g.specs, g.plans, g.view, x, y);
    // A name opens the note in a tab; the pane then shows the note.
    if (li >= 0) return openPath(g.graph.nodes[li].path);
    g.selected = G.hitNode(g.graph, g.view, x, y);
    scheduleDraw();
  }

  function onWheel(e) {
    if (!graphState) return;
    e.preventDefault();
    const [x, y] = pointIn(e);
    const g = graphState;
    g.view = G.zoomAt(g.view, x, y, g.view.scale * Math.exp(-e.deltaY * 0.0015));
    scheduleDraw();
  }

  function scheduleDraw() {
    if (!graphState || graphState.raf) return;
    graphState.raf = requestAnimationFrame(() => {
      if (!graphState) return;
      graphState.raf = 0;
      draw(graphState);
    });
  }

  function draw(g) {
    const { ctx, view: v, dpr, graph, specs, plans } = g;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, g.w, g.h);
    if (g.empty || !graph.nodes.length) {
      ctx.fillStyle = "#8b8b93";
      ctx.font = "13px sans-serif";
      ctx.textAlign = "center";
      ctx.fillText("No notes to draw.", g.w / 2, g.h / 2);
      return;
    }
    ctx.lineWidth = 1;
    ctx.strokeStyle = "rgba(232,232,234,0.22)";
    ctx.beginPath();
    for (const e of graph.edges) {
      const [ax, ay] = G.nodeScreen(graph.nodes[e.from], v);
      const [bx, by] = G.nodeScreen(graph.nodes[e.to], v);
      ctx.moveTo(ax, ay);
      ctx.lineTo(bx, by);
    }
    ctx.stroke();
    graph.nodes.forEach((n, i) => {
      const [sx, sy] = G.nodeScreen(n, v);
      ctx.beginPath();
      ctx.arc(sx, sy, n.radius, 0, Math.PI * 2);
      ctx.fillStyle = n.color;
      ctx.fill();
      if (i === g.selected) {
        ctx.lineWidth = 2;
        ctx.strokeStyle = "#ffffff";
        ctx.stroke();
        ctx.lineWidth = 1;
      }
    });
    ctx.font = "11px -apple-system, 'Segoe UI', 'Apple SD Gothic Neo', 'Malgun Gothic', sans-serif";
    ctx.textAlign = "center";
    ctx.textBaseline = "middle";
    specs.forEach((spec, i) => {
      if (plans[i].zoom > v.scale && i !== g.selected) return;
      const [cx, cy] = G.labelCentre(spec, plans[i].placement, v.scale);
      const x = cx + v.panX;
      const y = cy + v.panY;
      const w = spec.width;
      const h = G.LABEL_HEIGHT + 6;
      ctx.fillStyle = i === g.selected ? "#f4f4f5" : "rgba(42,42,42,0.92)";
      roundRect(ctx, x - w / 2, y - h / 2, w, h, 6);
      ctx.fill();
      ctx.fillStyle = i === g.selected ? "#111113" : "#e8e8ea";
      ctx.fillText(spec.text, x, y + 0.5);
    });
  }

  function roundRect(ctx, x, y, w, h, r) {
    ctx.beginPath();
    ctx.moveTo(x + r, y);
    ctx.arcTo(x + w, y, x + w, y + h, r);
    ctx.arcTo(x + w, y + h, x, y + h, r);
    ctx.arcTo(x, y + h, x, y, r);
    ctx.arcTo(x, y, x + w, y, r);
    ctx.closePath();
  }

  // ---- Presses ----

  $("docs-toggle").addEventListener("click", toggle);
  $("docs-pane-close").addEventListener("click", hidePane);
  $("docs-back").addEventListener("click", goBack);
  $("docs-refresh").addEventListener("click", () => sync(true));
  $("docs-fold").addEventListener("click", () => setSection(!sectionOpen));
  $("docs-graph-btn").addEventListener("click", () => {
    view = view === "graph" ? "note" : "graph";
    renderPane();
  });
  // ＋ brings the tree forward. In the Chat tab the tree replaces the note in the pane; in the Docs tab it is the sidebar,
  // which is opened if it is folded and then focused.
  $("docs-new").addEventListener("click", () => {
    const tree = $("docs-tree");
    if (!full) {
      picking = true;
      view = "note";
      renderPane();
      wake();
    } else if (!sectionOpen) setSection(true);
    tree.focus({ preventScroll: true });
    tree.scrollIntoView({ block: "nearest" });
  });
  // Enter on a tree row opens the note as the preview; Ctrl/Cmd+Enter pins it. The row's own click is not sent then.
  $("docs-tree").addEventListener("keydown", (e) => {
    if (e.key !== "Enter") return;
    const row = e.target.closest ? e.target.closest(".docs-node[data-path]") : null;
    if (!row) return;
    e.preventDefault();
    openPath(row.dataset.path, e.ctrlKey || e.metaKey);
  });
  $("docs-split").addEventListener("pointerdown", (e) => {
    e.preventDefault();
    const move = (ev) => {
      paneWidth = A.clampDocsWidth(innerWidth - ev.clientX, innerWidth);
      $("docs-pane").style.width = paneWidth + "px";
    };
    const up = () => {
      document.removeEventListener("pointermove", move);
      document.removeEventListener("pointerup", up);
      save();
    };
    document.addEventListener("pointermove", move);
    document.addEventListener("pointerup", up);
  });
  window.addEventListener("resize", () => {
    if (visible) applyWidth();
  });

  // Coming back to the front, or the window getting focus, syncs at once while the docs are on screen.
  document.addEventListener("visibilitychange", () => refresh());
  window.addEventListener("focus", () => refresh());

  // Start: the saved copy is read right away; a download runs only if the tree or the pane is open.
  applySection();
  renderStatus();
  fetchListing("").then(renderTree);
  if (sectionOpen || paneOpen) sync(true);

  root.AirisDocs = {
    isOpen,
    setVisible,
    setFull,
    toggle,
    flash,
    confirm,
    leavePicker,
    // A conversation's turn ended (app.js): a quiet sync now, if the docs are on screen.
    refresh,
    _internal: { linkInto, renderNode, when, errorText },
  };
  if (typeof module !== "undefined") module.exports = root.AirisDocs;
})(typeof window !== "undefined" ? window : globalThis);

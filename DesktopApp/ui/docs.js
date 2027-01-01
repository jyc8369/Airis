// Docs screen: a read-only view of the vault copy. The list and sync are done by core (Rust); this file only handles drawing and presses.
// Bodies are not built as HTML strings; the tree (Node) is drawn with createElement and textContent.
(function (root) {
  "use strict";

  const { invoke } = window.__TAURI__.core;
  const G = root.AirisGraph;
  const $ = (id) => document.getElementById(id);
  const ALLOWED = new Set(["p", "h1", "h2", "h3", "h4", "h5", "h6", "blockquote", "pre", "ol", "ul", "li",
    "em", "strong", "del", "a", "table", "tr", "th", "td", "code", "br", "hr"]);
  const MIME = { png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp" };
  const WIDE = window.matchMedia("(min-width: 700px)");

  let open = false;
  let folder = "";
  let syncedAt = 0;
  let lastError = "";
  let syncing = false;
  let stack = []; // Navigation history of the right-hand view: { kind: "note", path } | { kind: "graph" }
  let shown = null; // What is currently drawn on the right
  let graphState = null; // { graph, specs, plans, view, selected, canvas, ctx, dirty, drag }
  let ticket = 0; // Late responses are discarded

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

  // ---- Screen switching ----

  function enter() {
    if (open) return;
    open = true;
    document.dispatchEvent(new CustomEvent("docs-open"));
    $("docs").hidden = false;
    $("docs-open").classList.add("on");
    $("title").textContent = "문서";
    renderStatus();
  }

  function close() {
    if (!open) return;
    open = false;
    ticket += 1;
    $("docs").hidden = true;
    $("docs-open").classList.remove("on");
    stopGraph();
    stack = [];
    shown = null;
    document.dispatchEvent(new CustomEvent("docs-close"));
  }

  async function show() {
    enter();
    await refreshList();
    renderRight(null);
    sync();
  }

  // ---- Download ----

  async function sync() {
    if (syncing) return;
    syncing = true;
    $("docs-refresh").disabled = true;
    renderStatus("받는 중…");
    try {
      const report = await invoke("docs_sync");
      syncedAt = report.synced_at;
      lastError = "";
    } catch (e) {
      lastError = errorText(e);
    } finally {
      syncing = false;
      $("docs-refresh").disabled = false;
    }
    await refreshList();
    renderStatus();
    if (shown && shown.kind === "note") openNote(shown.path, false);
  }

  function renderStatus(busy) {
    const line = $("docs-status");
    line.className = "";
    if (busy) {
      line.textContent = busy;
    } else if (lastError) {
      line.classList.add("bad");
      const reason = lastError.includes("지원하지 않습니다") ? lastError : "연결 안 됨, 저장된 문서를 보는 중";
      line.textContent = reason + (syncedAt ? ` · 마지막으로 받은 시각 ${when(syncedAt)}` : "") +
        (reason === lastError ? "" : ` (${lastError})`);
    } else {
      line.textContent = syncedAt ? `방금 받음 · ${when(syncedAt)}` : "아직 받지 않았습니다";
    }
  }

  // ---- Left: shortcuts, folders, notes ----

  async function refreshList() {
    const mine = ++ticket;
    let view;
    try {
      view = await invoke("docs_list", { folder });
    } catch (e) {
      if (mine !== ticket) return;
      $("docs-list").replaceChildren(el("p", "docs-empty", errorText(e)));
      return;
    }
    if (mine !== ticket || !open) return;
    renderCrumb();
    const list = $("docs-list");
    list.replaceChildren();
    if (view.shortcuts) renderShortcuts(list, view.shortcuts);
    if (view.listing.folders.length) {
      list.append(el("div", "docs-section", "폴더"));
      const box = el("div", "docs-rows");
      for (const f of view.listing.folders) box.append(row(f.name, `${f.count}`, () => {
        folder = f.path;
        refreshList();
      }, true));
      list.append(box);
    }
    if (view.listing.notes.length) {
      list.append(el("div", "docs-section", folder ? "노트" : "루트 노트"));
      const box = el("div", "docs-rows");
      for (const n of view.listing.notes) box.append(row(n.path.split("/").pop().replace(/\.md$/i, ""), "", () => openNote(n.path, true)));
      list.append(box);
    }
    if (!view.listing.folders.length && !view.listing.notes.length && !view.shortcuts) {
      list.append(el("p", "docs-empty", "아직 받은 문서가 없습니다."));
    }
  }

  function row(label, count, onClick, chevron) {
    const b = el("button", "docs-row");
    b.type = "button";
    b.append(el("span", "docs-row-name", label));
    if (count) b.append(el("span", "docs-row-count", count));
    if (chevron) b.append(el("span", "docs-row-chev", "›"));
    b.addEventListener("click", onClick);
    return b;
  }

  function renderShortcuts(list, s) {
    const cards = el("div", "docs-cards");
    const card = (label, notes, dot) => {
      const b = el("button", "docs-card");
      b.type = "button";
      b.append(el("span", "docs-card-title", label), el("span", "docs-card-count", `${notes.length}개`));
      b.prepend(el("span", "dot " + dot));
      b.addEventListener("click", () => showNoteList(label, notes));
      return b;
    };
    cards.append(card("진행 중", s.in_progress, "claude"));
    cards.append(card("계획", s.plans, "grok"));
    const hold = el("button", "docs-card");
    hold.type = "button";
    hold.append(el("span", "docs-card-title", "보류"), el("span", "docs-card-count", s.hold ? "1개" : "0개"));
    hold.disabled = !s.hold;
    if (s.hold) hold.addEventListener("click", () => openNote(s.hold.path, true));
    cards.append(hold);
    list.append(cards);
  }

  function showNoteList(label, notes) {
    const list = $("docs-list");
    list.replaceChildren();
    list.append(el("button", "docs-back-link", "‹ 폴더로"));
    list.firstChild.addEventListener("click", () => refreshList());
    list.append(el("div", "docs-section", `${label} (${notes.length})`));
    const box = el("div", "docs-rows");
    for (const n of notes) box.append(row(n.path.replace(/\.md$/i, ""), "", () => openNote(n.path, true)));
    if (!notes.length) box.append(el("p", "docs-empty", "노트가 없습니다."));
    list.append(box);
  }

  function renderCrumb() {
    const crumb = $("docs-crumb");
    crumb.replaceChildren();
    const home = el("button", "docs-crumb-item", "볼트");
    home.type = "button";
    home.addEventListener("click", () => { folder = ""; refreshList(); });
    crumb.append(home);
    const parts = folder ? folder.split("/") : [];
    let acc = "";
    parts.forEach((p) => {
      acc = acc ? `${acc}/${p}` : p;
      const target = acc;
      crumb.append(el("span", "docs-crumb-sep", "/"));
      const b = el("button", "docs-crumb-item", p);
      b.type = "button";
      b.addEventListener("click", () => { folder = target; refreshList(); });
      crumb.append(b);
    });
  }

  // ---- Right: body, graph ----

  function renderRight(kind) {
    const narrowMain = !WIDE.matches;
    $("docs-body").classList.toggle("show-main", !!kind && narrowMain);
    $("docs-back").hidden = !kind;
    $("docs-placeholder").hidden = !!kind;
    $("docs-note").hidden = !kind || kind.kind !== "note";
    $("docs-graph-wrap").hidden = !kind || kind.kind !== "graph";
    if (!kind || kind.kind !== "graph") stopGraph();
    shown = kind;
  }

  function goBack() {
    stack.pop();
    const prev = stack[stack.length - 1] || null;
    if (!prev) return renderRight(null);
    if (prev.kind === "note") return openNote(prev.path, false);
    return openGraph(false);
  }

  async function openNote(path, push) {
    const mine = ++ticket;
    let view;
    try {
      view = await invoke("docs_note", { path });
    } catch (e) {
      showDocError(errorText(e));
      return;
    }
    if (mine !== ticket || !open) return;
    if (push) stack.push({ kind: "note", path });
    else if (stack.length && stack[stack.length - 1].kind !== "note") stack.push({ kind: "note", path });
    renderNote(view);
    renderRight({ kind: "note", path });
  }

  function showDocError(message) {
    const line = $("docs-status");
    line.className = "bad";
    line.textContent = message;
  }

  function renderNote(view) {
    const box = $("docs-note");
    box.replaceChildren();
    box.scrollTop = 0;
    box.append(el("h1", "docs-title", view.title));
    box.append(el("div", "docs-path", view.path));
    for (const block of view.blocks) {
      if (block.k === "img") box.append(imageBlock(block));
      else for (const n of block.n) box.append(renderNode(n));
    }
    if (!view.blocks.length) box.append(el("p", "docs-empty", "내용이 없습니다."));
  }

  // Draws one branch of the tree into the DOM. Tags that are not allowed are kept only as plain text.
  function renderNode(n) {
    if (typeof n === "string") return document.createTextNode(n);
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
        invoke("open_link", { url: href }).catch((err) => showDocError(errorText(err)));
      });
    }
  }

  async function openTarget(target) {
    try {
      const path = await invoke("docs_resolve", { target });
      if (!path) return showDocError(`‘${target}’ 문서를 찾을 수 없습니다.`);
      openNote(path, true);
    } catch (e) {
      showDocError(errorText(e));
    }
  }

  const IMAGE_MIME = MIME;
  function imageBlock(block) {
    const fig = el("figure", "docs-image");
    const img = el("img");
    img.alt = block.name;
    if (block.w) img.style.width = `${block.w}px`;
    fig.append(img);
    const ext = block.name.split(".").pop().toLowerCase();
    invoke("docs_image", { name: block.name })
      .then((buf) => {
        img.src = URL.createObjectURL(new Blob([buf], { type: IMAGE_MIME[ext] || "application/octet-stream" }));
      })
      .catch(() => fig.append(el("div", "docs-missing", `그림을 찾을 수 없습니다: ${block.name}`)));
    return fig;
  }

  // ---- Graph ----

  async function openGraph(push) {
    const mine = ++ticket;
    let graph;
    try {
      graph = await invoke("docs_graph");
    } catch (e) {
      showDocError(errorText(e));
      return;
    }
    if (mine !== ticket || !open) return;
    if (push) stack.push({ kind: "graph" });
    renderRight({ kind: "graph" });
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
      selected: -1, dirty: true, drag: null, raf: 0,
    };
    if (!graph.nodes.length) {
      graphState.empty = true;
    }
    // When the window size changes (maximize, etc.), redraws at the new size. The canvas stays fixed at the size it was created with.
    graphState.source = graph;
    if (!canvas.dataset.bound && typeof ResizeObserver !== "undefined") {
      new ResizeObserver(() => {
        if (!graphState) return;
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
    if (li >= 0) return openNote(g.graph.nodes[li].path, true);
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
    const { ctx, view, dpr, graph, specs, plans } = g;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.clearRect(0, 0, g.w, g.h);
    if (g.empty || !graph.nodes.length) {
      ctx.fillStyle = "#8b8b93";
      ctx.font = "13px sans-serif";
      ctx.textAlign = "center";
      ctx.fillText("그릴 노트가 없습니다.", g.w / 2, g.h / 2);
      return;
    }
    ctx.lineWidth = 1;
    ctx.strokeStyle = "rgba(232,232,234,0.22)";
    ctx.beginPath();
    for (const e of graph.edges) {
      const [ax, ay] = G.nodeScreen(graph.nodes[e.from], view);
      const [bx, by] = G.nodeScreen(graph.nodes[e.to], view);
      ctx.moveTo(ax, ay);
      ctx.lineTo(bx, by);
    }
    ctx.stroke();
    graph.nodes.forEach((n, i) => {
      const [sx, sy] = G.nodeScreen(n, view);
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
      if (plans[i].zoom > view.scale && i !== g.selected) return;
      const [cx, cy] = G.labelCentre(spec, plans[i].placement, view.scale);
      const x = cx + view.panX;
      const y = cy + view.panY;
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

  $("docs-open").addEventListener("click", () => (open ? close() : show()));
  $("docs-back").addEventListener("click", () => goBack());
  $("docs-refresh").addEventListener("click", () => sync());
  $("docs-graph-btn").addEventListener("click", () => openGraph(true));
  // Moving to a conversation closes the docs screen.
  $("sidebar").addEventListener("click", (e) => {
    if (open && e.target.closest("#new-chat, #sessions button")) close();
  }, true);

  // Coming back to the front re-downloads only while the docs screen is open.
  document.addEventListener("visibilitychange", () => {
    if (!document.hidden && open) sync();
  });
  WIDE.addEventListener("change", () => renderRight(shown));

  root.AirisDocs = {
    isOpen: () => open,
    close,
    show,
    _internal: { linkInto, renderNode, when, errorText },
  };
  if (typeof module !== "undefined") module.exports = root.AirisDocs;
})(typeof window !== "undefined" ? window : globalThis);

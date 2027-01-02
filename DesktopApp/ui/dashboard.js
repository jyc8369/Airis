// The Dashboard tab: asks the relay while the tab is on screen, draws the blocks, and lets the owner move, resize and
// delete them (agents create them). Block content is untrusted: nodes are made with createElement and textContent only.
(function (root) {
  "use strict";
  const { invoke } = window.__TAURI__.core;
  const M = root.AirisDashboardModel;
  const $ = (id) => document.getElementById(id);
  const SVG = "http://www.w3.org/2000/svg";
  const KEY = "airis.dashboard"; // the dashboard last chosen
  const GAP = 10; // matches .dash-grid in style.css
  const ROW = 80;

  let host = null; // { confirm(text, label, action), ready() }
  let shown = false;
  let timer = null;
  let wanted = null;
  let list = null; // summaries, null before the first answer
  let board = null; // the selected dashboard
  let last = null; // { id, rev, at } of the last good read
  let problem = null; // { text, bad, offline }: why the screen may be out of date
  let actionError = null; // { text, until }: a move or delete that did not work
  let busy = false; // a poll is running
  let asked = 0; // when the last poll started
  let generation = 0; // answers asked for before a change (of server, dashboard or layout) are dropped
  let drag = null; // { id, mode, from, to, pointer, x, y, scrollX, scrollY }
  const pending = new Map(); // "dashboard/block" -> { rect, timer } not yet saved
  const nodes = new Map(); // block id -> parts of its element

  try {
    wanted = localStorage.getItem(KEY);
  } catch (e) {
    // Without storage, the first dashboard is shown
  }

  function el(tag, cls, text) {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  async function poll() {
    if (busy || !host.ready()) return;
    busy = true;
    asked = Date.now();
    const mine = generation;
    try {
      await read(mine);
    } catch (e) {
      if (mine === generation) problem = { text: String(e), bad: true, offline: true };
    }
    busy = false;
    render();
  }

  function fail(view) {
    const offline = view.status === "offline";
    problem = {
      text: offline ? "Offline: can't reach the server. Showing the last data." : view.message || "Can't read the dashboards.",
      bad: true, offline: true,
    };
  }

  async function read(mine) {
    const answer = await invoke("dashboards");
    if (mine !== generation) return;
    if (answer.status === "missing") {
      list = [];
      board = last = null;
      problem = { text: "This server has no dashboards. Update the server.", bad: false, offline: false };
      return;
    }
    if (answer.status !== "ready") return fail(answer);
    const summaries = M.summaries(answer.data);
    if (!summaries) return fail({ status: "error" });
    list = summaries;
    const chosen = M.pick(list, wanted);
    if (!chosen) {
      board = last = null;
      problem = null;
      return;
    }
    if (board && board.id !== chosen.id) board = last = null;
    if (M.fetchDue(last, chosen, Date.now())) {
      const full = await invoke("dashboard_get", { id: chosen.id });
      if (mine !== generation) return;
      if (full.status === "missing") {
        board = last = null; // deleted between the two requests; the next list says so
        return;
      }
      if (full.status !== "ready") return fail(full);
      const next = M.board(full.data);
      if (!next) return fail({ status: "error" });
      board = next;
      last = { id: chosen.id, rev: chosen.rev, at: Date.now() };
    }
    problem = null;
  }

  // Forces the next poll to read the dashboard again and drops answers already on their way.
  function invalidate() {
    generation += 1;
    last = null;
    busy = false;
  }

  function select(id) {
    if (board && board.id === id) return;
    cancelDrag();
    wanted = id;
    try {
      localStorage.setItem(KEY, id);
    } catch (e) {
      // Without storage, the choice lasts for this run
    }
    board = null;
    invalidate();
    render();
    poll();
  }

  function renderList() {
    const box = $("dash-list");
    box.hidden = !list || !list.length;
    const chosen = list && M.pick(list, wanted);
    const signature = JSON.stringify([list, chosen && chosen.id]);
    if (box.dataset.signature === signature) return; // keeps keyboard focus between polls
    box.dataset.signature = signature;
    const focused = box.contains(document.activeElement) ? document.activeElement.dataset.id : null;
    box.replaceChildren(...(list || []).map((d) => {
      const b = el("button", "dash-chip", d.title);
      b.type = "button";
      b.dataset.id = d.id;
      b.title = d.title;
      b.setAttribute("aria-pressed", String(!!chosen && d.id === chosen.id));
      b.addEventListener("click", () => select(d.id));
      return b;
    }));
    if (focused) [...box.children].find((b) => b.dataset.id === focused)?.focus();
  }

  function rectOf(b) {
    if (drag && drag.id === b.id) return drag.to;
    return pending.get(board.id + "/" + b.id)?.rect || b;
  }

  function place(node, r) {
    node.style.gridColumn = `${r.x + 1} / span ${r.w}`;
    node.style.gridRow = `${r.y + 1} / span ${r.h}`;
  }

  function create(id) {
    const node = el("article", "dash-block");
    node.dataset.id = id;
    node.tabIndex = 0;
    const head = el("div", "dash-head");
    const title = el("span", "dash-title");
    const badge = el("span", "dash-badge");
    const remove = el("button", "dash-delete", "✕");
    remove.type = "button";
    remove.addEventListener("click", () => askDelete(id));
    head.append(title, badge, remove);
    const body = el("div", "dash-body");
    const foot = el("div", "dash-foot");
    const grip = el("div", "dash-resize");
    grip.setAttribute("aria-hidden", "true");
    node.append(head, body, foot, grip);
    head.addEventListener("pointerdown", (e) => {
      if (e.target !== remove) startDrag(e, id, "move");
    });
    grip.addEventListener("pointerdown", (e) => startDrag(e, id, "resize"));
    node.addEventListener("keydown", (e) => {
      if (e.target === node) arrow(e, id);
    });
    return { node, title, badge, remove, body, foot, signature: "" };
  }

  function drawValue(body, b) {
    const none = () => el("span", "dash-none", "—");
    if (!M.KINDS.includes(b.kind)) return body.replaceChildren(el("span", "dash-none", "This app can't show this block. Update the app."));
    if (b.kind === "number") return body.replaceChildren(el("div", "dash-number", M.number(b.value)));
    if (b.kind === "progress") {
      if (typeof b.value !== "number") return body.replaceChildren(none());
      const percent = Math.min(100, Math.max(0, b.value));
      const track = el("div", "dash-track");
      const fill = el("div", "dash-fill");
      fill.style.width = percent + "%";
      track.setAttribute("role", "progressbar");
      track.setAttribute("aria-label", b.title);
      track.setAttribute("aria-valuemin", "0");
      track.setAttribute("aria-valuemax", "100");
      track.setAttribute("aria-valuenow", String(percent));
      track.append(fill);
      return body.replaceChildren(el("div", "dash-percent", M.number(percent) + "%"), track);
    }
    if (b.kind === "text") {
      return body.replaceChildren(typeof b.value === "string" ? el("p", "dash-text", b.value) : none());
    }
    if (b.kind === "table") {
      if (!Array.isArray(b.value) || !b.value.length) return body.replaceChildren(none());
      const table = el("table", "dash-table");
      for (const row of b.value.slice(0, 100)) {
        const tr = table.insertRow();
        for (const value of (Array.isArray(row) ? row : []).slice(0, 12)) {
          const td = tr.insertCell();
          td.textContent = M.cell(value);
          if (typeof value === "number") td.className = "num";
        }
      }
      return body.replaceChildren(table);
    }
    return drawChart(body, b);
  }

  function drawChart(body, b) {
    const c = M.chart(b.value);
    if (!c) return body.replaceChildren(el("span", "dash-none", "—"));
    const wrap = el("div", "dash-chart");
    const top = el("div", "dash-latest");
    const latest = el("b", "", M.number(c.latest));
    const range = el("span", "", `min ${M.number(c.min)} · max ${M.number(c.max)}`);
    top.append(latest, range);
    const plot = el("div", "dash-plot");
    const svg = document.createElementNS(SVG, "svg");
    svg.setAttribute("viewBox", "0 0 100 100");
    svg.setAttribute("preserveAspectRatio", "none");
    svg.setAttribute("role", "img");
    svg.setAttribute("aria-label", `${b.title}: latest ${M.number(c.latest)}, min ${M.number(c.min)}, max ${M.number(c.max)}`);
    const path = document.createElementNS(SVG, "path");
    path.setAttribute("d", c.path);
    svg.append(path);
    const cross = el("div", "dash-cross");
    const dot = el("div", "dash-dot");
    // The dot marks the latest point; under the pointer it follows the nearest one and the top line reads it out.
    const point = (m, hover) => {
      dot.style.left = cross.style.left = m.x + "%";
      dot.style.top = m.y + "%";
      cross.hidden = !hover;
      latest.textContent = M.number(m.v);
      range.textContent = hover ? new Date(m.t).toLocaleTimeString() : `min ${M.number(c.min)} · max ${M.number(c.max)}`;
    };
    plot.append(svg, cross, dot);
    plot.addEventListener("pointermove", (e) => {
      const box = plot.getBoundingClientRect();
      point(M.nearest(c.marks, ((e.clientX - box.left) / box.width) * 100), true);
    });
    plot.addEventListener("pointerleave", () => point(c.marks[c.marks.length - 1], false));
    point(c.marks[c.marks.length - 1], false);
    wrap.append(top, plot);
    body.replaceChildren(wrap);
  }

  function renderGrid() {
    const grid = $("dash-grid");
    const offline = !!problem?.offline;
    grid.classList.toggle("offline", offline);
    const blocks = board ? board.blocks : [];
    const seen = new Set();
    const now = Date.now();
    blocks.forEach((b, index) => {
      const key = board.id + "/" + b.id;
      seen.add(key);
      let parts = nodes.get(key);
      if (!parts) nodes.set(key, (parts = create(b.id)));
      // Moved only when out of place: moving a node drops its focus and its pointer capture.
      if (grid.children[index] !== parts.node && !drag) {
        const focused = parts.node.contains(document.activeElement) ? document.activeElement : null;
        grid.insertBefore(parts.node, grid.children[index] || null);
        focused?.focus({ preventScroll: true });
      } else if (!parts.node.isConnected) grid.append(parts.node);
      place(parts.node, rectOf(b));
      const words = M.notice(b, now);
      parts.title.textContent = parts.title.title = b.title;
      parts.node.setAttribute("aria-label", `${b.title} block. Arrow keys move, Shift and arrow keys resize.`);
      parts.remove.setAttribute("aria-label", "Delete block " + b.title);
      parts.remove.title = "Delete block";
      parts.remove.disabled = offline;
      parts.node.dataset.state = M.status(b, now).state;
      parts.node.dataset.kind = b.kind;
      parts.badge.textContent = words.badge;
      parts.foot.textContent = parts.foot.title = words.line;
      parts.foot.hidden = !words.line;
      const signature = JSON.stringify([b.kind, b.title, b.value]);
      if (parts.signature !== signature) {
        parts.signature = signature;
        drawValue(parts.body, b); // redrawn only for new data, so scrolling and text selection stay put
      }
    });
    for (const [key, parts] of nodes) {
      if (seen.has(key)) continue;
      parts.node.remove();
      nodes.delete(key);
    }
    if (drag && (!board || !blocks.some((b) => b.id === drag.id))) cancelDrag();
  }

  function render() {
    renderList();
    const note = $("dash-note");
    if (actionError && Date.now() > actionError.until) actionError = null;
    const said = actionError || problem;
    note.hidden = !said;
    note.textContent = said ? said.text : "";
    note.classList.toggle("bad", !!said && said.bad !== false);
    let empty = "";
    if (list === null) empty = problem ? "" : "Loading…";
    else if (!list.length) empty = problem ? "" : "No dashboards yet. Ask an agent to make one.";
    else if (board && !board.blocks.length) empty = "This dashboard has no blocks yet.";
    else if (!board) empty = problem ? "" : "Loading…";
    $("dash-empty").textContent = empty;
    $("dash-empty").hidden = !empty;
    renderGrid();
  }

  // ---- Arranging ----
  const editable = () => board && !problem?.offline;

  function startDrag(e, id, mode) {
    if (e.button !== 0 || drag || !editable()) return;
    const b = board.blocks.find((x) => x.id === id);
    if (!b) return;
    e.preventDefault();
    const parts = nodes.get(board.id + "/" + id);
    const r = rectOf(b);
    const from = { x: r.x, y: r.y, w: r.w, h: r.h };
    const scroll = $("dash-scroll");
    drag = { id, mode, from, to: from, pointer: e.pointerId, x: e.clientX, y: e.clientY, scrollX: scroll.scrollLeft, scrollY: scroll.scrollTop };
    parts.node.classList.add("dragging");
    parts.node.focus();
  }

  function dragMove(e) {
    if (!drag || e.pointerId !== drag.pointer) return;
    const scroll = $("dash-scroll");
    const column = ($("dash-grid").getBoundingClientRect().width + GAP) / 12;
    const dx = Math.round((e.clientX - drag.x + scroll.scrollLeft - drag.scrollX) / column);
    const dy = Math.round((e.clientY - drag.y + scroll.scrollTop - drag.scrollY) / (ROW + GAP));
    drag.to = (drag.mode === "move" ? M.move : M.resize)(drag.from, dx, dy);
    const parts = nodes.get(board.id + "/" + drag.id);
    if (parts) place(parts.node, drag.to);
  }

  function endDrag(keep) {
    if (!drag) return;
    const done = drag;
    drag = null;
    const parts = board && nodes.get(board.id + "/" + done.id);
    if (parts) parts.node.classList.remove("dragging");
    if (keep && !M.sameRect(done.from, done.to)) arrange(done.id, done.to, 0);
    render();
  }
  const cancelDrag = () => endDrag(false);

  function arrow(e, id) {
    const step = { ArrowLeft: [-1, 0], ArrowRight: [1, 0], ArrowUp: [0, -1], ArrowDown: [0, 1] }[e.key];
    if (!step || e.ctrlKey || e.metaKey || e.altKey || !editable()) return;
    e.preventDefault();
    const b = board.blocks.find((x) => x.id === id);
    if (!b) return;
    const from = rectOf(b);
    const to = (e.shiftKey ? M.resize : M.move)(from, step[0], step[1]);
    if (!M.sameRect(from, to)) arrange(id, to, 400); // repeated presses are saved once
    render();
  }

  function arrange(id, rect, delay) {
    const dashboard = board.id;
    const key = dashboard + "/" + id;
    clearTimeout(pending.get(key)?.timer);
    // The layout is taken now, so switching to another dashboard before the save does not lose the change.
    const entry = { rect, layout: M.layout(board.blocks.find((x) => x.id === id), rect), timer: null };
    pending.set(key, entry);
    entry.timer = setTimeout(() => save(dashboard, id, entry), delay);
  }

  async function save(dashboard, id, entry) {
    const key = dashboard + "/" + id;
    // A block that is known to be gone is not recreated.
    if (board?.id === dashboard && !board.blocks.some((x) => x.id === id)) return void pending.delete(key);
    try {
      await invoke("dashboard_layout", { id: dashboard, block: id, layout: entry.layout });
      if (board?.id === dashboard) Object.assign(board.blocks.find((x) => x.id === id) || {}, entry.rect);
    } catch (e) {
      actionError = { text: "Couldn't save the layout: " + e, until: Date.now() + 8000 };
    }
    if (pending.get(key) === entry) pending.delete(key);
    invalidate();
    render();
    poll();
  }

  function askDelete(id) {
    const dashboard = board?.id;
    const b = board?.blocks.find((x) => x.id === id);
    if (!b || !editable()) return;
    host.confirm(`Delete the block “${b.title}”? Its data is lost.`, "Delete", async () => {
      const key = dashboard + "/" + id;
      clearTimeout(pending.get(key)?.timer);
      pending.delete(key);
      try {
        await invoke("dashboard_delete_block", { id: dashboard, block: id });
        if (board?.id === dashboard) board.blocks = board.blocks.filter((x) => x.id !== id);
      } catch (e) {
        actionError = { text: "Couldn't delete the block: " + e, until: Date.now() + 8000 };
      }
      invalidate();
      render();
      poll();
    });
  }

  // ---- Wiring ----
  function tick() {
    if (Date.now() - asked >= M.POLL_MS) poll();
    render(); // ages and staleness move on between polls
  }

  function show(on) {
    if (!host || on === shown) return;
    shown = on;
    clearInterval(timer);
    if (!on) {
      cancelDrag();
      return;
    }
    timer = setInterval(tick, 1000);
    render();
    poll();
  }

  // Another server: nothing from the old one stays.
  function reset() {
    for (const entry of pending.values()) clearTimeout(entry.timer);
    pending.clear();
    cancelDrag();
    list = board = problem = actionError = null;
    invalidate();
    asked = 0;
    if (host) render();
  }

  function init(options) {
    host = options;
    window.addEventListener("pointermove", dragMove);
    window.addEventListener("pointerup", (e) => {
      if (drag && e.pointerId === drag.pointer) endDrag(true);
    });
    window.addEventListener("pointercancel", cancelDrag);
    window.addEventListener("keydown", (e) => {
      if (e.key !== "Escape" || !drag) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      cancelDrag();
    }, true);
  }

  root.AirisDashboard = { init, show, reset };
})(window);

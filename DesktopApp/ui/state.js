// Screen state. It does not touch the DOM, so it is tested with node.
(function (root) {
  "use strict";

  // A conversation is busy while a reply runs or messages wait for it.
  const isBusy = (c) => c.state === "running" || c.state === "queued";

  function createStore() {
    const convs = new Map();
    const deleted = new Set();
    const meta = new Map(); // id -> model, effort, context seen in the last job
    const work = new Map(); // id -> Map(index -> item) of the reply that is running; the entry carries them once it ends
    const since = new Map(); // id -> time (ms) the conversation was first seen busy; drives the running timer
    let open = null; // { id, loading, buffer, entries, partial, status, cursor }

    // Remembers when a conversation became busy, and forgets it when it is idle again.
    function track(info) {
      if (isBusy(info)) {
        if (!since.has(info.id)) since.set(info.id, Date.now());
      } else since.delete(info.id);
    }

    function putInfo(info) {
      if (deleted.has(info.id)) return;
      const old = convs.get(info.id);
      // A stale list that arrives late does not overwrite new information.
      if (!old || info.updated >= old.updated) {
        convs.set(info.id, info);
        track(info);
      }
    }

    function setList(list) {
      const ids = new Set(list.map((i) => i.id));
      for (const id of convs.keys()) {
        if (!ids.has(id)) {
          convs.delete(id);
          since.delete(id);
        }
      }
      for (const info of list) {
        convs.set(info.id, info);
        track(info);
      }
      for (const id of deleted) {
        convs.delete(id);
        since.delete(id);
      }
    }

    // Starts (re)reading the open conversation. Notifications that arrive during the read are collected.
    function beginLoad(id) {
      if (!open || open.id !== id) {
        open = { id, entries: [], partial: "", status: null, cursor: 0 };
      }
      open.loading = true;
      open.buffer = [];
      return open.buffer; // this read's table
    }

    function finishLoad(ticket, snapshot) {
      if (!open || open.buffer !== ticket) return false; // a newer read exists
      const buffered = open.buffer;
      open.loading = false;
      open.buffer = null;
      // A finished reply's items are in its entry.
      if (snapshot && snapshot.info.state !== "running") work.delete(open.id);
      if (snapshot) {
        putInfo(snapshot.info);
        open.entries = snapshot.entries.slice();
        open.partial = snapshot.partial || "";
        open.status = snapshot.status || null;
        open.cursor = snapshot.cursor;
      }
      for (const ev of buffered) applyOpen(ev);
      return true;
    }

    function applyOpen(ev) {
      if (ev.n <= open.cursor) return;
      switch (ev.type) {
        case "turn_started": open.partial = ""; open.status = null; break;
        case "text": open.partial += ev.text; break;
        case "status": open.status = ev.text; break;
        case "message":
          if (!open.entries.some((e) => e.seq === ev.entry.seq)) open.entries.push(ev.entry);
          if (ev.entry.role === "assistant") { open.partial = ""; open.status = null; }
          break;
        case "done": open.partial = ""; open.status = null; break;
      }
    }

    function applyWork(ev) {
      if (ev.type === "work") {
        if (!ev.item || !Number.isInteger(ev.index)) return;
        if (!work.has(ev.id)) work.set(ev.id, new Map());
        work.get(ev.id).set(ev.index, ev.item);
      } else if (ev.type === "turn_started" || ev.type === "done" || ev.type === "deleted"
        || (ev.type === "message" && ev.entry.role === "assistant")) work.delete(ev.id);
    }

    function apply(ev) {
      applyWork(ev);
      if (ev.type === "changed") putInfo(ev.info);
      else if (ev.type === "deleted") {
        deleted.add(ev.id);
        convs.delete(ev.id);
        since.delete(ev.id);
        if (open && open.id === ev.id) open = null;
      } else if (ev.type === "done") {
        const d = ev.done;
        const old = meta.get(ev.id) || {};
        meta.set(ev.id, { model: d.model || old.model, effort: d.effort || old.effort, context: d.context ?? old.context });
      }
      if (open && open.id === ev.id) {
        if (open.loading) open.buffer.push(ev);
        else applyOpen(ev);
      }
    }

    return {
      convs, meta, apply, setList, putInfo, beginLoad, finishLoad,
      // The running reply's work items, in order.
      liveWork(id) {
        return [...(work.get(id) || [])].sort((a, b) => a[0] - b[0]).map(([, item]) => item);
      },
      // Events were missed (reconnect), so the collected items may belong to an older reply.
      forgetWork() { work.clear(); },
      get open() { return open; },
      close() { open = null; },
      reset() { convs.clear(); deleted.clear(); meta.clear(); since.clear(); work.clear(); open = null; },
      // When the conversation was first seen busy (ms), or null when it is idle.
      runningSince(id) {
        return since.has(id) ? since.get(id) : null;
      },
      // When settings change, the old confirmed values are not shown until the next action.
      forgetMeta(id) { meta.delete(id); },
      isRunning(id) {
        const c = convs.get(id);
        return !!c && (c.state === "running" || c.state === "queued");
      },
      // Archived conversations show only in the archive section. A running one stays in the running section even if archived.
      grouped() {
        const all = [...convs.values()].sort((a, b) => b.updated - a.updated || b.id - a.id);
        return {
          running: all.filter(isBusy),
          recent: all.filter((c) => !isBusy(c) && !c.archived),
          archived: all.filter((c) => !isBusy(c) && c.archived),
        };
      },
    };
  }

  // Enter during Hangul IME composition only commits the character; it does not send.
  // Even if isComposing is false, keyCode 229 means the key was handled by the input method.
  function isSendKey(e) {
    return e.key === "Enter" && !e.shiftKey && !e.isComposing && e.keyCode !== 229;
  }

  // Model and effort choices. The first option is always the default (nothing is sent),
  // and a value not in the list is treated as not chosen. Effort levels follow the chosen model.
  function choices(catalog, engine, model, effort) {
    const list = catalog && Array.isArray(catalog[engine]) ? catalog[engine] : [];
    const picked = list.find((m) => m.id === model);
    const efforts = (picked && picked.efforts) || [];
    const base = { value: "", label: "Default" };
    return {
      models: [base, ...list.map((m) => ({ value: m.id, label: m.label || m.id, description: m.description || "" }))],
      efforts: [base, ...efforts.map((e) => ({ value: e, label: e }))],
      model: picked ? picked.id : "",
      effort: efforts.includes(effort) ? effort : "",
    };
  }

  // Message to show when the API contract version does not match. info is the value the server sent (server is null if absent).
  function apiBlockText(info) {
    const server = info.server || "unknown";
    const hint = {
      server_older: "Update the server.",
      app_older: "Update the app.",
    }[info.side] || (info.server ? "" : "This may be an older server.");
    return [
      "The app and server API versions do not match, so this app cannot be used.",
      "",
      `App API version: ${info.app}`,
      `Server API version: ${server}`,
      "",
      hint,
    ].join("\n").trimEnd();
  }

  // Context usage: 70% and above is caution, 90% and above is danger. Without a window size, none (null).
  function contextPercent(context) {
    if (!context || !context.window || context.window <= 0) return null;
    return Math.min(100, Math.max(0, (context.used / context.window) * 100));
  }

  function contextLevel(percent) {
    if (percent == null) return "normal";
    if (percent >= 95) return "danger";
    if (percent >= 80) return "warn";
    return "normal";
  }

  // Lines shown in the context details. Only values the server gave are added; a missing value makes no line.
  function contextRows(info, meta) {
    const c = info && info.context;
    if (!c) return [];
    const rows = [];
    const add = (label, value) => { if (value !== undefined && value !== null && value !== "") rows.push([label, value]); };
    add("Tokens used", fmtNumber(c.used));
    if (c.window) {
      add("Context window", fmtNumber(c.window));
      add("Tokens left", fmtNumber(Math.max(c.window - c.used, 0)));
    }
    add("Engine", ENGINE_LABEL[info.engine] || info.engine);
    add("Model", (meta && meta.model) || c.model || info.model || "Default model");
    add("Compactions", c.compactions != null ? String(c.compactions) : null);
    if (c.updated) add("Last updated", fmtDateTime(c.updated));
    return rows;
  }

  const ENGINE_LABEL = { claude: "Claude", codex: "Codex" };

  function fmtNumber(n) {
    return Number(n).toLocaleString("en-US");
  }

  function fmtDateTime(ms) {
    const d = new Date(ms);
    const p = (x) => String(x).padStart(2, "0");
    const h = d.getHours();
    const ampm = h < 12 ? "AM" : "PM";
    const h12 = h % 12 === 0 ? 12 : h % 12;
    return `${d.toLocaleDateString("en-US", { year: "numeric", month: "short", day: "numeric" })} ${h12}:${p(d.getMinutes())} ${ampm}`;
  }

  // Elapsed time as text: "42s", "4m 48s"; one hour or more: "1h 2m". Negative or missing values count as 0.
  function formatDuration(seconds) {
    const total = Math.max(Math.floor(Number(seconds) || 0), 0);
    const h = Math.floor(total / 3600);
    const m = Math.floor((total % 3600) / 60);
    const s = total % 60;
    if (h > 0) return m > 0 ? `${h}h ${m}m` : `${h}h`;
    if (m > 0) return `${m}m ${s}s`;
    return `${s}s`;
  }

  // Sub-agent time: "4m 48s". No start time gives "" (nothing to show).
  function agentElapsed(agent, now) {
    if (!Number.isFinite(agent.started)) return "";
    const end = agent.ended == null ? now : agent.ended;
    return formatDuration((end - agent.started) / 1000);
  }

  // Timer of a running reply: "Running 42s". Without a start time the timer is not shown ("").
  function runningText(since, now) {
    if (since == null) return "";
    return `Running ${formatDuration((now - since) / 1000)}`;
  }

  // Time since an idle conversation was last updated: "Just now", "5 min ago", "2 h ago", "3 d ago", then a date.
  function relativeTime(ms, now) {
    const minutes = Math.floor(Math.max(now - ms, 0) / 60000);
    if (minutes < 1) return "Just now";
    if (minutes < 60) return `${minutes} min ago`;
    const hours = Math.floor(minutes / 60);
    if (hours < 24) return `${hours} h ago`;
    const days = Math.floor(hours / 24);
    if (days < 7) return `${days} d ago`;
    return new Date(ms).toLocaleDateString("en-US", { month: "short", day: "numeric" });
  }

  // One line per conversation in the list, as on the phone apps: "Claude · Running 42s · 2 sub-agents".
  // Busy conversations show the time since they started (since, in ms); idle ones show the relative update time.
  function sessionLine(c, now, since) {
    const parts = [ENGINE_LABEL[c.engine] || c.engine];
    if (c.state === "running" || c.state === "queued") {
      const label = c.state === "running" ? "Running" : "Queued";
      const elapsed = since == null ? "" : ` ${formatDuration((now - since) / 1000)}`;
      parts.push(label + elapsed);
    } else if (c.state === "interrupted") {
      parts.push("Interrupted");
    } else {
      parts.push(relativeTime(c.updated, now));
    }
    const agents = runningAgentCount(c);
    if (agents > 0) parts.push(`${agents} sub-agents`);
    return parts.join(" · ");
  }

  const AGENT_LABEL = { running: "Running", done: "Done", failed: "Failed" };

  function agentStateLabel(state) {
    return AGENT_LABEL[state] || "Done";
  }

  // Sub-agent line in the list: the number working.
  function runningAgentCount(info) {
    return ((info && info.agents) || []).filter((a) => a.state === "running").length;
  }

  // The line above the composer (same wording as the phone apps). Empty list gives null: the line stays hidden.
  function agentsLineText(list) {
    const total = (list || []).length;
    if (!total) return null;
    const running = runningAgentCount({ agents: list });
    return running > 0 ? `${running} sub-agents running` : `${total} sub-agents`;
  }

  // ---- Sub-agent tree (same rules and geometry as AgentTree.kt and Agents.swift) ----
  const AGENT_MAX_INDENT = 3; // deeper cards keep the last indent column
  const AGENT_STEP = 28; // px between indent columns
  const AGENT_TRUNK_INSET = 16; // a trunk sits this far right of its parent card's left edge
  const AGENT_CAPPED_TRUNK = 8; // when the column is capped, the trunk sits this far left of the cards

  // Indent column for a node at `level` (0 = the main conversation, 1 = its child, ...).
  function agentColumn(level) {
    return Math.min(Math.max(level, 0), AGENT_MAX_INDENT);
  }

  // Left edge of a card at `level`, in px from the tree's left edge.
  function agentCardLeft(level) {
    return agentColumn(level) * AGENT_STEP;
  }

  // x of the vertical trunk that a node at `level` draws for its children, in px.
  function agentTrunk(level) {
    const column = agentColumn(level);
    return column < AGENT_MAX_INDENT ? column * AGENT_STEP + AGENT_TRUNK_INSET : column * AGENT_STEP - AGENT_CAPPED_TRUNK;
  }

  // Arranges the sub-agents as a tree under the main conversation. Malformed lists never throw or loop:
  // an agent whose parent is missing, is itself, or whose parent chain never reaches the root (a cycle)
  // goes directly under the root. A repeated id keeps its first occurrence.
  // Each row: { agent, id, level (1 = child of the root), column, parentId (null = under the root),
  //   isFirst, isLast, guides: [{ owner (level of the trunk), running }] }.
  // `guides` are the vertical lines that run past this row: one per ancestor branch that has siblings below.
  function buildAgentTree(agents) {
    const seen = new Set();
    const unique = [];
    for (const agent of agents || []) {
      if (!agent || typeof agent !== "object" || seen.has(agent.id)) continue;
      seen.add(agent.id);
      unique.push(agent);
    }
    const byId = new Map(unique.map((agent) => [agent.id, agent]));

    // The parent this agent really has: a known id other than itself, or null.
    const knownParent = (agent) => {
      const parent = agent.parent;
      return parent != null && parent !== agent.id && byId.has(parent) ? parent : null;
    };

    // Keep a parent only when walking up from the agent reaches the root without repeating an id.
    const parentOf = new Map();
    for (const agent of unique) {
      const first = knownParent(agent);
      if (first == null) continue;
      const visited = new Set([agent.id]);
      let current = first;
      let reaches = true;
      while (current != null) {
        const node = byId.get(current);
        if (!node || visited.has(current)) {
          reaches = false;
          break;
        }
        visited.add(current);
        current = knownParent(node);
      }
      if (reaches) parentOf.set(agent.id, first);
    }

    const childIds = new Map();
    const rootIds = [];
    for (const agent of unique) {
      const parent = parentOf.get(agent.id);
      if (parent == null) {
        rootIds.push(agent.id);
      } else {
        if (!childIds.has(parent)) childIds.set(parent, []);
        childIds.get(parent).push(agent.id);
      }
    }

    // Depth-first, parents before children, without recursion.
    const stack = [];
    const push = (ids, level, guides) => {
      for (let i = ids.length - 1; i >= 0; i--) {
        stack.push({ id: ids[i], level, guides, isFirst: i === 0, isLast: i === ids.length - 1 });
      }
    };
    const rows = [];
    push(rootIds, 1, []);
    while (stack.length) {
      const frame = stack.pop();
      const agent = byId.get(frame.id);
      rows.push({
        agent, id: frame.id, level: frame.level, column: agentColumn(frame.level),
        parentId: parentOf.get(frame.id) ?? null, isFirst: frame.isFirst, isLast: frame.isLast, guides: frame.guides,
      });
      const kids = childIds.get(frame.id);
      if (kids && kids.length) {
        // The branch line continues past this subtree only when this agent has siblings below it.
        const guides = frame.isLast ? frame.guides
          : frame.guides.concat([{ owner: frame.level - 1, running: agent.state === "running" }]);
        push(kids, frame.level + 1, guides);
      }
    }

    const count = (state) => rows.filter((row) => row.agent.state === state).length;
    return { rows, total: rows.length, running: count("running"), done: count("done"), failed: count("failed") };
  }

  // Attachment rules (same values as the server): 10 per message, 20MB per file.
  const MAX_ATTACHMENTS = 10;
  const MAX_ATTACHMENT_BYTES = 20 * 1024 * 1024;

  function attachmentProblem(count, sizes) {
    if (count > MAX_ATTACHMENTS) return `You can attach up to ${MAX_ATTACHMENTS} files at a time.`;
    if (sizes.some((b) => b > MAX_ATTACHMENT_BYTES)) return "Each file must be 20 MB or smaller.";
    return null;
  }

  function attachmentKind(name) {
    const ext = extOf(name);
    if (["png", "jpg", "jpeg", "gif", "webp", "heic", "heif"].includes(ext)) return "image";
    if (ext === "pdf") return "pdf";
    return "other";
  }

  function extOf(name) {
    const base = String(name || "").split(/[\\/]/).pop();
    const i = base.lastIndexOf(".");
    return i > 0 && i < base.length - 1 ? base.slice(i + 1).toLowerCase() : "";
  }

  // Extension letters shown on the card. "file" if there is none.
  function attachmentExtension(name) {
    const ext = extOf(name);
    return ext ? ext.toUpperCase() : "FILE";
  }

  function formatBytes(n) {
    if (n < 1024) return `${n} B`;
    if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)}KB`;
    return `${(n / 1024 / 1024).toFixed(1)}MB`;
  }

  // "/" commands in the input box. Only names in the list are commands; any other "/..." is plain text.
  const COMMANDS = ["btw", "fork"];

  function slashMatches(text, canCompact, hasFiles) {
    if (hasFiles || !/^\/[a-z]*$/.test(text) || /\s/.test(text)) return [];
    const names = canCompact ? [...COMMANDS, "compact"] : COMMANDS;
    return names.filter((name) => name.startsWith(text.slice(1)));
  }

  // If the text is "/name" or "/name content", returns { name, arg }; otherwise null.
  function parseSlash(text, canCompact = false) {
    const m = /^\/([a-z]+)(?:\s([\s\S]*))?$/.exec(text);
    if (!m || !(COMMANDS.includes(m[1]) || (canCompact && m[1] === "compact" && !(m[2] || "").trim()))) return null;
    return { name: m[1], arg: (m[2] || "").trim() };
  }

  // Side conversation panel (memory only). Keeps a tab list and the selected tab for each original conversation id.
  function createSide() {
    const byConv = new Map();
    let seq = 0;
    function of(convId) {
      if (!byConv.has(convId)) byConv.set(convId, { tabs: [], active: null });
      return byConv.get(convId);
    }
    function tabsFor(convId) {
      return of(convId).tabs;
    }
    function activeTab(convId) {
      const s = of(convId);
      return s.tabs.find((t) => t.id === s.active) || null;
    }
    function newTab(convId) {
      const s = of(convId);
      const tab = { id: ++seq, turns: [] };
      s.tabs.push(tab);
      s.active = tab.id;
      return tab;
    }
    function select(convId, tabId) {
      of(convId).active = tabId;
    }
    // After a tab is closed, selects the next tab (or the previous one if there is none).
    function closeTab(convId, tabId) {
      const s = of(convId);
      const i = s.tabs.findIndex((t) => t.id === tabId);
      if (i < 0) return;
      s.tabs.splice(i, 1);
      if (s.active === tabId) {
        const next = s.tabs[i] || s.tabs[i - 1];
        s.active = next ? next.id : null;
      }
    }
    // Earlier Q&A to send with a follow-up question (only the finished answers).
    function history(tab) {
      return tab.turns.filter((t) => !t.pending && !t.error).map((t) => ({ question: t.question, answer: t.answer }));
    }
    function ask(tab, question) {
      const turn = { question, answer: null, error: null, pending: true };
      tab.turns.push(turn);
      return turn;
    }
    function settle(turn, answer, error) {
      turn.pending = false;
      if (error) turn.error = error;
      else turn.answer = answer;
    }
    function title(tab) {
      const first = tab.turns[0];
      if (!first) return "New side chat";
      const text = first.question.replace(/\s+/g, " ").trim();
      return text.length > 16 ? text.slice(0, 16) + "…" : text;
    }
    return { tabsFor, activeTab, newTab, select, closeTab, history, ask, settle, title };
  }

  // Width of the side panel: up to the main conversation column (sidebar 250px) minus the main conversation's minimum width (360px).
  const SIDE_MIN = 320;
  const SIDE_NARROW = 900; // in a window narrower than this, the panel overlays the main conversation
  function clampSideWidth(px, windowWidth) {
    const max = Math.max(SIDE_MIN, windowWidth - 250 - 360);
    return Math.round(Math.max(SIDE_MIN, Math.min(px, max)));
  }
  function defaultSideWidth(windowWidth) {
    return clampSideWidth(Math.floor((windowWidth - 250) / 2), windowWidth);
  }

  // Document pane width: at least 320px, and the main conversation keeps at least 420px (sidebar 250px).
  const DOCS_MIN = 320;
  const CHAT_MIN = 420;
  function clampDocsWidth(px, windowWidth) {
    const max = Math.max(DOCS_MIN, windowWidth - 250 - CHAT_MIN);
    return Math.round(Math.max(DOCS_MIN, Math.min(px, max)));
  }
  function defaultDocsWidth(windowWidth) {
    return clampDocsWidth(Math.floor((windowWidth - 250) * 0.5), windowWidth);
  }

  // Usage limits. The reset line always gives the clock time (with the date when it is not today, local time) and the time left.
  // `at` and `now` are epoch milliseconds. Returns "" when the server gave no reset time.
  const MONTH_NAMES = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
  function usageResetText(at, now) {
    if (!Number.isFinite(at)) return "";
    const left = at - now;
    if (left <= 0) return "Resetting\u2026";
    const d = new Date(at);
    const n = new Date(now);
    const p = (x) => String(x).padStart(2, "0");
    const clock = `${p(d.getHours())}:${p(d.getMinutes())}`;
    const today = d.getFullYear() === n.getFullYear() && d.getMonth() === n.getMonth() && d.getDate() === n.getDate();
    const when = today ? clock
      : `${MONTH_NAMES[d.getMonth()]} ${d.getDate()}${d.getFullYear() === n.getFullYear() ? "" : ", " + d.getFullYear()} at ${clock}`;
    return `Resets ${when} \u00B7 in ${usageRemaining(left)}`;
  }

  // Time left as "<1m", "45m", "1h 29m", "6d 12h" (the largest two units).
  function usageRemaining(ms) {
    const mins = Math.floor(ms / 60000);
    if (mins < 1) return "<1m";
    const days = Math.floor(mins / 1440);
    const hours = Math.floor((mins % 1440) / 60);
    if (days) return hours ? `${days}d ${hours}h` : `${days}d`;
    if (hours) return `${hours}h ${mins % 60}m`;
    return `${mins}m`;
  }

  // The server's Korean limit names, shown in English. Any suffix (such as " \u00B7 Opus") is kept.
  const LIMIT_NAMES = [["5시간", "5-hour"], ["주간", "Weekly"]];
  function limitName(name) {
    for (const [ko, en] of LIMIT_NAMES) {
      if (name.startsWith(ko)) return en + name.slice(ko.length);
    }
    return name;
  }

  // The top tabs: Chat (the default), Docs, Agents and Dashboard. A missing or unknown saved value means Chat.
  const VIEWS = ["chat", "docs", "agents", "dashboard"];
  function parseView(text) {
    return VIEWS.includes(text) ? text : "chat";
  }

  // The document pane and the side conversation share the right-hand place. Both can be open; the one opened last is shown.
  // The usage screen hides both. Returns which of the two is on screen.
  // In the Docs tab (full) the document pane fills the place to the right of the tree, and the side conversation is hidden.
  // The usage screen and the pane's own open state do not apply there.
  function rightSlot({ usage, docs, side, top, full }) {
    if (full) return { docs: true, side: false };
    if (usage) return { docs: false, side: false };
    const showDocs = !!docs && (top === "docs" || !side);
    return { docs: showDocs, side: !!side && !showDocs };
  }

  // Whether the tree picker shows in the document pane: in the Chat tab, when no document is open or "+" was pressed,
  // unless the graph is on screen. The Docs tab has its own tree in the sidebar, so the pane never shows the picker there.
  function docsPickerShown({ full, graph, picking, hasDoc }) {
    return !full && !graph && (!!picking || !hasDoc);
  }

  // Live refresh of the docs. While they are on screen, a quiet sync runs every 5 s; after a failed sync the wait is 30 s.
  const DOCS_LIVE_MS = 5000;
  const DOCS_BACKOFF_MS = 30000;
  function docsLiveDelay(failures) {
    return failures > 0 ? DOCS_BACKOFF_MS : DOCS_LIVE_MS;
  }

  // Whether the docs are drawn again after a sync. `want`: the saved copy changed, the user asked, or a change is still
  // waiting. A redraw waits while the user is busy (see docsBusy); the change then stays waiting (`stale`).
  function docsRedraw({ want, busy }) {
    return { draw: !!want && !busy, stale: !!want && !!busy };
  }

  // Whether the user is doing something that a redraw would break: text selected in the docs, the menu open, or the comment box open.
  function docsBusy({ selection, menuOpen, boxOpen }) {
    return !!(selection || menuOpen || boxOpen);
  }

  // Makes sure `run(loud)` never goes on twice at once. A request that comes in while a run goes is not lost: one more run
  // follows it, however many requests came in meanwhile. That later run is loud if any of the requests was loud.
  // `run` reports its own errors; a throw does not stop the gate. request() returns the promise of the run that is going.
  function createSyncGate(run) {
    let job = null;
    let queued = null; // null: nothing waits; otherwise whether the waiting request is loud
    const go = async (loud) => {
      try {
        await run(loud);
      } catch (e) {
        // The run is over either way
      }
      if (queued === null) {
        job = null;
        return;
      }
      const next = queued;
      queued = null;
      return go(next);
    };
    return {
      request(loud) {
        if (job) {
          queued = queued === true || !!loud;
          return job;
        }
        job = go(!!loud);
        return job;
      },
      busy: () => job !== null,
    };
  }

  // Document tabs (memory model). A tab shows one note path and keeps its own back history of paths.
  // A tab is either pinned or the one preview tab (like an editor's): a single click shows a doc in the preview tab,
  // replacing what it showed; a double click, Ctrl/Cmd+click or a middle click pins it.
  // `saved` is the persisted form { tabs: [{ id, path, preview }], active }; bad entries are dropped. A saved tab without
  // the flag (written before preview tabs) loads as pinned. At most one tab is a preview.
  function docTabsFrom(saved) {
    const s = { tabs: [], active: null };
    const list = saved && Array.isArray(saved.tabs) ? saved.tabs : [];
    for (const t of list) {
      if (!t || typeof t.id !== "string" || typeof t.path !== "string" || !t.path) continue;
      if (s.tabs.some((x) => x.id === t.id)) continue;
      s.tabs.push({ id: t.id, path: t.path, back: [], preview: t.preview === true });
    }
    let seen = false;
    for (const t of s.tabs) {
      if (t.preview && seen) t.preview = false;
      seen = seen || t.preview;
    }
    const wanted = saved && s.tabs.find((t) => t.id === saved.active);
    s.active = wanted ? wanted.id : s.tabs.length ? s.tabs[0].id : null;
    return s;
  }
  function docTabsSaved(s) {
    return { tabs: s.tabs.map((t) => ({ id: t.id, path: t.path, preview: t.preview === true })), active: s.active };
  }
  // Selects the tab that already shows `path` (a pin mode pins it), or shows `path` in the preview tab (replacing what
  // it showed), or adds a tab with `newId`. mode: "pin" (the default) or "preview".
  function docTabOpen(s, path, newId, mode) {
    const pin = mode !== "preview";
    const found = s.tabs.find((t) => t.path === path);
    if (found) {
      s.active = found.id;
      if (pin) found.preview = false;
      return found;
    }
    const prev = !pin && s.tabs.find((t) => t.preview);
    if (prev) {
      prev.path = path;
      prev.back = [];
      s.active = prev.id;
      return prev;
    }
    const tab = { id: newId, path, back: [], preview: !pin };
    s.tabs.push(tab);
    s.active = newId;
    return tab;
  }
  // Pins a tab (a double click on a preview tab). Returns whether the tab was there.
  function docTabPin(s, id) {
    const tab = s.tabs.find((t) => t.id === id);
    if (tab) tab.preview = false;
    return !!tab;
  }
  // After a tab is closed, selects the next tab (or the previous one if there is none).
  function docTabClose(s, id) {
    const i = s.tabs.findIndex((t) => t.id === id);
    if (i < 0) return;
    s.tabs.splice(i, 1);
    if (s.active === id) {
      const next = s.tabs[i] || s.tabs[i - 1];
      s.active = next ? next.id : null;
    }
  }
  // A wikilink moves the same tab; the previous note goes on its back history.
  function docTabNavigate(s, id, path) {
    const tab = s.tabs.find((t) => t.id === id);
    if (!tab || tab.path === path) return;
    tab.back.push(tab.path);
    tab.path = path;
  }
  function docTabBack(s, id) {
    const tab = s.tabs.find((t) => t.id === id);
    if (!tab || !tab.back.length) return false;
    tab.path = tab.back.pop();
    return true;
  }
  // Parses the saved document pane state. Anything unreadable gives the defaults.
  function parseDocsSaved(text) {
    let v = null;
    try {
      v = text ? JSON.parse(text) : null;
    } catch (e) {
      v = null;
    }
    const o = v && typeof v === "object" ? v : {};
    const strings = (list) => (Array.isArray(list) ? list.filter((x) => typeof x === "string") : []);
    return {
      open: o.open === true,
      width: Number.isFinite(o.width) ? o.width : 0,
      tabs: Array.isArray(o.tabs) ? o.tabs : [],
      active: typeof o.active === "string" ? o.active : null,
      sectionOpen: o.sectionOpen !== false,
      folders: strings(o.folders),
      groups: strings(o.groups),
    };
  }

  // ---- Quotes: text selected in a finished reply, with an optional comment. They stay pending until the message is sent. ----
  // A quote is { id, seq, start, quote, comment, source }: `seq` is the reply's entry number, `start` the offset of the quote in the
  // reply's text, `quote` the selected text and `comment` the note ("" when there is none). `source` is the title of the
  // document the text came from ("" otherwise); a quote from a document or from elsewhere has no seq and no highlight.
  // Its number is its place in the list (1, 2, ...), so the numbers stay in order when one is removed.
  const MAX_MESSAGE_CHARS = 200000; // the relay's limit for one message, counted in characters (code points)
  const MAX_BODY_BYTES = 256 * 1024; // the relay's limit for the whole request body

  // Adds a quote to the end of the list and returns it. Ids are not reused while the list lives.
  function quoteAdd(list, info) {
    const id = list.reduce((max, q) => Math.max(max, q.id), 0) + 1;
    const item = { id, seq: info.seq == null ? null : info.seq, start: info.start == null ? -1 : info.start, quote: info.quote, comment: "", source: info.source || "" };
    list.push(item);
    return item;
  }

  function quoteFind(list, id) {
    return list.find((q) => q.id === id) || null;
  }

  // Removes a quote from the list (in place). Returns whether it was there.
  function quoteRemove(list, id) {
    const i = list.findIndex((q) => q.id === id);
    if (i >= 0) list.splice(i, 1);
    return i >= 0;
  }

  // The number shown on the marker and the chip order: 1 for the first quote. 0 when the id is not in the list.
  function quoteNumber(list, id) {
    const i = list.findIndex((q) => q.id === id);
    return i + 1;
  }

  // Saves the comment, trimmed. An empty comment means the quote has none.
  function quoteSetComment(list, id, comment) {
    const q = quoteFind(list, id);
    if (q) q.comment = String(comment || "").trim();
    return q;
  }

  // A markdown blockquote of the text: every line starts with "> " (a blank line gets a bare ">").
  function quoteBlock(text) {
    return String(text || "").replace(/\r\n?/g, "\n").trim().split("\n").map((line) => (line ? "> " + line : ">")).join("\n");
  }

  // The text of a quote inside its blockquote: the selection, then "— <document title>" on its own line when it came from a document.
  function quoteBody(q) {
    return q.source ? q.quote + "\n\n\u2014 " + q.source : q.quote;
  }

  // The message as sent: each quote as a blockquote followed by its comment (when it has one), in number order,
  // then the typed message. With no quotes the typed text is returned unchanged.
  function composeMessage(list, typed) {
    const text = String(typed || "");
    if (!list.length) return text;
    const parts = list.map((q) => (q.comment ? quoteBlock(quoteBody(q)) + "\n\n" + q.comment : quoteBlock(quoteBody(q))));
    const rest = text.trim();
    if (rest) parts.push(rest);
    return parts.join("\n\n");
  }

  // Why a message cannot be sent, as text for the user; null when it fits. The body holds the text and the attachment ids.
  function messageProblem(text, attachments) {
    const chars = [...text].length;
    if (chars > MAX_MESSAGE_CHARS) {
      return `The message is too long (${fmtNumber(chars)} characters; the limit is ${fmtNumber(MAX_MESSAGE_CHARS)}). Shorten it or remove some quotes.`;
    }
    const bytes = new TextEncoder().encode(JSON.stringify({ text, attachments: attachments || [] })).length;
    if (bytes > MAX_BODY_BYTES) return "The message is too large to send. Shorten it or remove some quotes.";
    return null;
  }

  // Splits a message into quote blocks (lines starting with ">") and plain text, for the chat bubble.
  // Plain text keeps its own lines; blank lines next to a quote are dropped. A message without quotes stays as one text part.
  function splitQuotes(text) {
    const segments = [];
    for (const line of String(text || "").split("\n")) {
      const quoted = line.startsWith(">");
      const last = segments[segments.length - 1];
      if (last && last.quote === quoted) last.lines.push(line);
      else segments.push({ quote: quoted, lines: [line] });
    }
    return segments.map((seg, i) => {
      if (seg.quote) return { quote: true, text: seg.lines.map((l) => l.replace(/^> ?/, "")).join("\n") };
      const lines = seg.lines.slice();
      if (i > 0 && lines.length && lines[0] === "") lines.shift();
      if (i < segments.length - 1 && lines.length && lines[lines.length - 1] === "") lines.pop();
      return { quote: false, text: lines.join("\n") };
    }).filter((seg) => seg.text !== "");
  }

  // Where the quote is in the reply's text: at its saved offset when the text still matches there, otherwise its first
  // match. -1 when the text no longer has it (the quote stays in the list without a highlight).
  function quoteLocate(text, quote, start) {
    if (!quote) return -1;
    if (text.substr(start, quote.length) === quote) return start;
    return text.indexOf(quote);
  }

  // One line of the quote for a chip: whitespace is collapsed and long text is cut with an ellipsis.
  function quoteExcerpt(quote, max) {
    const limit = max || 160;
    const one = String(quote || "").replace(/\s+/g, " ").trim();
    return one.length > limit ? one.slice(0, limit) + "…" : one;
  }

  // Position of a box (size { w, h }) next to an anchor rect inside the window: above the anchor, or below when there is
  // no room above. Horizontally centred on the anchor and kept inside the window with a margin.
  function placeAt(anchor, size, view) {
    const margin = 8;
    const gap = 8;
    const w = Math.min(size.w, view.w - 2 * margin);
    const cx = anchor.left + anchor.width / 2;
    let top = anchor.top - size.h - gap;
    if (top < margin) top = anchor.top + anchor.height + gap;
    top = Math.max(margin, Math.min(top, view.h - size.h - margin));
    const left = Math.max(margin, Math.min(cx - w / 2, view.w - w - margin));
    return { left: Math.round(left), top: Math.round(top), maxWidth: Math.round(w) };
  }

  // ---- Message queue: messages held while a reply runs (Relay/API.md, "Message queue"). An older server sends no
  // `queued`, so every function here gives "nothing held" for it. ----

  // Rows for the panel, in the server's order. `label` is one line: the text, then the file names.
  function queueRows(info) {
    const list = info && Array.isArray(info.queued) ? info.queued : [];
    return list.map((held) => {
      const text = String(held.text || "").replace(/\s+/g, " ").trim();
      const names = (held.attachments || []).map((a) => a.name);
      return { id: held.id, held, text, names, label: [text, names.join(", ")].filter(Boolean).join(" \u00b7 ") };
    });
  }

  // The panel says "paused" only while messages are held and the queue is paused (the server omits both otherwise).
  function queuePaused(info) {
    return !!(info && info.queue_paused && queueRows(info).length);
  }

  // Which messages wait in the queue: while a reply runs, Enter (and the Send button) queue a message, and Ctrl/Cmd+Enter
  // steers, which sends it into the running reply now. When nothing runs, nothing is queued.
  function sendQueues(running, e) {
    return !!running && !(e && (e.ctrlKey || e.metaKey));
  }

  // The text for the composer after Edit: the queued text goes before whatever is typed already. Blank parts are dropped.
  function queueEditText(typed, queued) {
    return [queued, typed].filter((s) => s && s.trim()).join("\n\n");
  }

  // Attachments of a held message as composer chips. They already have ids on the server, so nothing is uploaded again.
  function queueEditFiles(attachments) {
    return (attachments || []).map((a) => ({ name: a.name, size: a.size, id: a.id, error: null, uploading: false, url: null }));
  }

  // What Copy puts on the clipboard: the text, or the file names when the message has no text.
  function queueCopyText(held) {
    const text = String(held.text || "");
    return text.trim() ? text : (held.attachments || []).map((a) => a.name).join("\n");
  }

  // ---- Agents tab: the board of delegate jobs (grouped by folder) and of conversations' sub-agents. No DOM here. ----
  // Card tones: running (blue), done (green), failed (red), queued (grey). Orange stays reserved for the approval-waiting state.
  const BOARD_REFRESH_MS = 3000; // the board asks the relay this often while it is on screen
  const BOARD_INDENT_MAX = 3; // deeper workers keep the last indent step
  const JOB_TONE = new Map([
    ["running", ["running", "Running"]],
    ["succeeded", ["done", "Done"]],
    ["failed", ["failed", "Failed"]],
    ["queued", ["queued", "Queued"]],
    ["held", ["queued", "Held"]],
    ["blocked", ["queued", "Blocked"]],
    ["cancelled", ["queued", "Cancelled"]],
    ["dropped", ["queued", "Dropped"]],
  ]);
  const AGENT_TONE = new Map([["running", ["running", "Running"]], ["done", ["done", "Done"]], ["failed", ["failed", "Failed"]]]);
  const TONE_LABEL = { running: "Running", failed: "Failed", queued: "Queued", done: "Done" };
  // A project takes the busiest tone of its workers: running, then failed, then queued, then done.
  const TONE_RANK = { running: 3, failed: 2, queued: 1, done: 0 };

  // Whether the board asks the relay now. It asks at most once per BOARD_REFRESH_MS and never while a request is out.
  function boardFetchDue(last, now, inFlight) {
    return !inFlight && now - last >= BOARD_REFRESH_MS;
  }

  // The board is refreshed only while its tab is selected and the window is visible.
  function boardShown(tab, hidden) {
    return tab === "agents" && !hidden;
  }

  function delegatePollingShown(tab, hidden) {
    return !hidden && (tab === "chat" || tab === "agents");
  }

  function activeDelegateJobs(view, now) {
    const jobs = view?.status === "ready" && Array.isArray(view.jobs) ? view.jobs : [];
    const active = jobs.filter(job => job && (job.state === "running" || job.state === "queued"));
    const running = active.filter(job => job.state === "running").length;
    const queued = active.length - running;
    const summary = [running && plural(running, "agent") + " running", queued && queued + " queued"].filter(Boolean).join(" · ");
    return { summary, rows: active.map(job => {
      const worker = jobWorker(job, now);
      return { name: worker.name, agent: job.agent, state: worker.stateLine };
    }) };
  }

  // Elapsed clock "mm:ss". Minutes are not capped (125:03). Negative or missing values count as 0.
  function agentClock(ms) {
    const total = Math.max(Math.floor((Number(ms) || 0) / 1000), 0);
    const pad = (n) => String(n).padStart(2, "0");
    return `${pad(Math.floor(total / 60))}:${pad(total % 60)}`;
  }

  function plural(n, word) {
    return `${n} ${word}${n === 1 ? "" : "s"}`;
  }

  // The busiest tone of a list of tones, or null for an empty list.
  function rollUpTone(tones) {
    let best = null;
    for (const tone of tones) if (best === null || TONE_RANK[tone] > TONE_RANK[best]) best = tone;
    return best;
  }

  // Time on a job: running since it last changed, queued or held since it was created, finished: how long it took.
  function jobSpanMs(job, now) {
    const created = Number.isFinite(job.created) ? job.created : 0;
    const updated = Number.isFinite(job.updated) && job.updated > 0 ? job.updated : created;
    if (job.state === "running") return Math.max(now - updated, 0);
    if (job.state === "queued" || job.state === "held" || job.state === "blocked") return Math.max(now - created, 0);
    return Math.max(updated - created, 0);
  }

  function jobWorker(job, now) {
    const [tone, label] = JOB_TONE.get(job.state) || ["queued", "Unknown"];
    const deps = Array.isArray(job.depends_on) ? job.depends_on.filter((d) => typeof d === "string") : [];
    const depth = Number.isFinite(job.depth) ? Math.max(Math.floor(job.depth), 0) : 0;
    const task = [deps.length ? `After ${deps.map((d) => d.slice(0, 8)).join(", ")}` : "No dependencies", depth ? `Depth ${depth}` : null];
    return {
      kind: "worker",
      caption: (ENGINE_LABEL[job.agent] || String(job.agent)) + (job.model ? ` · ${job.model}` : ""),
      name: job.task_id || job.id,
      task: task.filter(Boolean).join(" · "),
      tone,
      stateLine: `${label} · ${agentClock(jobSpanMs(job, now))}`,
      level: Math.min(depth, BOARD_INDENT_MAX),
      started: Number.isFinite(job.created) ? job.created : 0,
      latest: Number.isFinite(job.updated) ? job.updated : 0,
    };
  }

  // A worker of a conversation. Its task line is the current step while it runs, otherwise the parent it was delegated by.
  function agentWorker(row, lead, parentTitle, now) {
    const a = row.agent;
    const [tone, label] = AGENT_TONE.get(a.state) || AGENT_TONE.get("done");
    const started = Number.isFinite(a.started) ? a.started : now;
    const end = a.ended != null && Number.isFinite(a.ended) ? a.ended : now;
    const step = a.state === "running" && typeof a.status === "string" ? a.status.trim() : "";
    return {
      kind: "worker",
      caption: a.model ? `Sub-agent · ${a.model}` : "Sub-agent",
      name: a.title || "Unnamed",
      task: step || `Delegated by ${parentTitle || lead}`,
      tone,
      stateLine: `${label} · ${agentClock(Math.max(end - started, 0))}`,
      level: Math.min(Math.max(row.level - 1, 0), BOARD_INDENT_MAX),
      started,
      latest: a.ended != null && Number.isFinite(a.ended) ? a.ended : started,
    };
  }

  // A project: its lead card (folder or conversation) and its workers. The lead's clock runs from the first start:
  // to now while anything is still live, otherwise to the last change.
  function makeProject(key, lead, workers, now) {
    const tone = rollUpTone(workers.map((w) => w.tone));
    const running = workers.filter((w) => w.tone === "running").length;
    const live = workers.some((w) => w.tone === "running" || w.tone === "queued");
    const started = Math.min(...workers.map((w) => w.started));
    const latest = Math.max(...workers.map((w) => w.latest));
    const end = live ? now : latest;
    return {
      key,
      running,
      latest,
      lead: {
        kind: "lead",
        caption: lead.caption,
        name: lead.name,
        task: [plural(workers.length, "worker"), running ? `${running} running` : null].filter(Boolean).join(" · "),
        tone,
        stateLine: `${TONE_LABEL[tone]} · ${agentClock(Math.max(end - started, 0))}`,
        level: 0,
      },
      workers: workers.map(({ started: _s, latest: _l, ...w }) => w),
    };
  }

  // The board model. `jobs` are delegate jobs, `conversations` the store's conversations (archived ones are left out).
  // Returns { root, projects } where each card is { kind, caption, name, task, tone, stateLine, level }.
  function agentBoard({ jobs, conversations, now }) {
    const folders = new Map();
    const seen = new Set();
    for (const job of Array.isArray(jobs) ? jobs : []) {
      if (!job || typeof job.id !== "string" || seen.has(job.id)) continue;
      seen.add(job.id);
      const folder = typeof job.workdir === "string" ? job.workdir : "";
      if (!folders.has(folder)) folders.set(folder, []);
      folders.get(folder).push(job);
    }
    const projects = [];
    for (const [folder, list] of folders) {
      list.sort((a, b) => (a.created || 0) - (b.created || 0));
      const workers = list.map((job) => jobWorker(job, now));
      projects.push(makeProject(`folder:${folder}`, { caption: "Folder", name: folder || "No folder" }, workers, now));
    }
    for (const c of Array.isArray(conversations) ? conversations : []) {
      if (!c || c.archived || !Array.isArray(c.agents) || !c.agents.length) continue;
      const leadName = c.title || "Untitled chat";
      const rows = buildAgentTree(c.agents).rows;
      const titles = new Map(rows.map((r) => [r.id, r.agent.title || "Unnamed"]));
      const workers = rows.map((row) => agentWorker(row, leadName, row.parentId == null ? null : titles.get(row.parentId), now));
      if (!workers.length) continue; // only malformed entries: nothing to draw
      projects.push(makeProject(`conversation:${c.id}`, { caption: "Conversation", name: leadName }, workers, now));
    }
    projects.sort((a, b) => (b.running > 0) - (a.running > 0) || b.latest - a.latest);

    const all = projects.flatMap((p) => p.workers);
    const tones = all.map((w) => w.tone);
    const tone = rollUpTone(tones);
    const count = (t) => tones.filter((x) => x === t).length;
    const summary = [plural(projects.length, "project"), plural(all.length, "worker")];
    for (const t of ["running", "failed", "queued", "done"]) if (count(t)) summary.push(`${count(t)} ${TONE_LABEL[t].toLowerCase()}`);
    return {
      root: {
        kind: "root",
        caption: "Overview",
        name: "Airis agents",
        task: summary.join(" · "),
        tone: tone || "queued",
        stateLine: tone ? TONE_LABEL[tone] : "Idle",
        level: 0,
      },
      projects: projects.map(({ key, lead, workers }) => ({ key, lead, workers })),
    };
  }

  // The line above the board when something is missing. Null when the board is complete or still loading.
  function agentBoardNote(status, message) {
    const rest = "Only conversation sub-agents are shown.";
    if (status === "old") return `This server does not list delegate jobs. ${rest}`;
    if (status === "unavailable") return `The delegate daemon is not answering. ${rest}`;
    if (status === "offline") return `Can't reach the server for delegate jobs. ${rest}`;
    if (status === "error") return message ? `Delegate jobs are not available: ${message}` : "Delegate jobs are not available.";
    return null;
  }

  // Path data for an elbow line from a card's bottom centre (from) down to another card's top centre (to).
  function elbowPath(from, to) {
    if (Math.abs(from.x - to.x) < 0.5) return `M${from.x} ${from.y} V${to.y}`;
    const mid = (from.y + to.y) / 2;
    return `M${from.x} ${from.y} V${mid} H${to.x} V${to.y}`;
  }

  // The line under a sub-agent's title in the Sub-agents dialog. A finished or failed agent shows its state, never its last step.
  function agentStatusText(agent) {
    if (agent.state === "running" && typeof agent.status === "string" && agent.status.trim()) return agent.status;
    return agentStateLabel(agent.state);
  }

  root.Airis = {
    createStore, isSendKey, choices, apiBlockText, parseSlash, slashMatches,
    quoteAdd, quoteFind, quoteRemove, quoteNumber, quoteSetComment, quoteBlock, quoteBody, composeMessage, messageProblem,
    docsPickerShown, docsLiveDelay, docsRedraw, docsBusy, createSyncGate, usageResetText, usageRemaining, limitName,
    splitQuotes, quoteLocate, quoteExcerpt, placeAt, MAX_MESSAGE_CHARS,
    createSide, clampSideWidth, defaultSideWidth, SIDE_NARROW,
    clampDocsWidth, defaultDocsWidth, rightSlot, parseView,
    docTabsFrom, docTabsSaved, docTabOpen, docTabPin, docTabClose, docTabNavigate, docTabBack, parseDocsSaved,
    contextPercent, contextLevel, contextRows, formatDuration, agentElapsed, runningText, relativeTime, sessionLine,
    agentStateLabel, runningAgentCount, agentsLineText,
    buildAgentTree, agentColumn, agentCardLeft, agentTrunk,
    agentBoard, agentBoardNote, agentClock, agentStatusText, elbowPath, boardFetchDue, boardShown, delegatePollingShown, activeDelegateJobs, BOARD_REFRESH_MS,
    attachmentProblem, attachmentKind, attachmentExtension, formatBytes, MAX_ATTACHMENTS, MAX_ATTACHMENT_BYTES,
    queueRows, queuePaused, sendQueues, queueEditText, queueEditFiles, queueCopyText,
  };
  if (typeof module !== "undefined") module.exports = root.Airis;
})(typeof window !== "undefined" ? window : globalThis);

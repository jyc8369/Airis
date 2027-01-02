"use strict";
(function () {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const store = Airis.createStore();
  const $ = (id) => document.getElementById(id);
  const ENGINES = { claude: "Claude", codex: "Codex" };
  const STATES = {
    connected: "● Connected",
    offline: "○ Reconnecting…",
    unauthorized: "○ Server refused",
    mismatch: "○ API version mismatch",
    none: "○ Setup needed",
  };
  const MIME = { png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp" };
  const NS = "http://www.w3.org/2000/svg";
  const mac = navigator.platform.startsWith("Mac");

  let epoch = 0;
  let connected = false;
  let draft = { engine: "claude", model: "", effort: "" }; // settings for a new conversation
  const drafts = new Map(); // text being written and attachments per conversation { text, files }
  let files = []; // attachments in the current compose box { name, size, id, error, uploading, url }
  let quotes = []; // pending quotes of the current conversation (see Airis.quoteAdd)
  let quoteOpen = null; // id of the quote whose comment box is open
  let quoteSel = null; // the selection the floating quote bar was shown for
  let catalog = {}; // model list per engine (/v1/models)
  let tab = "claude"; // engine being viewed in the model picker (only pressing it does not apply it)
  let sending = false;
  let usageOpen = false; // whether the usage screen is open
  let rightTop = "docs"; // which right-hand panel (document pane or side conversation) was opened last; it is shown when both are open
  let usageTicket = 0; // late usage responses are discarded
  let usageProviders = null; // usage line above the conversation screen
  let blocked = null; // value the server sent when the API contract version does not match
  let hasServer = false; // whether a server address is set
  let archiveOpen = false; // whether the archive section is expanded
  let menuOwner = null; // the button that opened the menu
  let renameId = null;
  let confirmAction = null;
  let agentsTimer = null;
  let quick = null; // large view { owned, url, savable, id, name }
  let noticePath = null;
  let noticeTimer = null;
  let agentPicked = null; // id of the sub-agent whose detail is open in the tree dialog
  const thumbUrls = new Map(); // attachment id -> promise of a blob URL for its inline thumbnail (kept while the window is open)
  const side = Airis.createSide(); // side conversation tabs (memory only)
  let sideOpen = false; // whether the side conversation panel is open
  const SIDE_KEY = "airis.sideWidth";
  const VIEW_KEY = "airis.view"; // the tab last shown: "chat", "docs", "agents" or "dashboard"
  const root = document.documentElement;
  let mainTab = "chat"; // the top tab on screen: Chat (conversation, side chat, usage), Docs, Agents (the board) or Dashboard
  let chatScroll = 0; // conversation scroll position while the Docs tab is shown (the hidden screen loses it)

  function el(tag, cls, text) {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  // Errors are shown in the conversation. In the Docs tab they also go to the bar of the document pane, so they are not lost.
  function showError(message) {
    $("error").textContent = message || "";
    $("error").hidden = !message;
    if (message && mainTab === "docs") AirisDocs.flash(String(message));
  }

  // Notices come from chat actions (compaction, saved files), so the Chat tab is brought back to show them.
  function showNotice(text, path, openable) {
    if (mainTab !== "chat") setTab("chat");
    noticePath = path || null;
    $("notice-text").textContent = text;
    $("notice-open").hidden = !(path && openable);
    $("notice-reveal").hidden = !path;
    $("notice").hidden = false;
    clearTimeout(noticeTimer);
    noticeTimer = setTimeout(() => ($("notice").hidden = true), 12000);
  }

  function dialogOpen() {
    return !!document.querySelector("dialog[open]");
  }

  // ---- Markdown: draws only the tree that Rust built ----
  const TAGS = new Set("p h1 h2 h3 h4 h5 h6 blockquote pre code ul ol li em strong del a br hr table tr th td".split(" "));

  function build(node) {
    if (typeof node === "string") return document.createTextNode(node);
    if (!TAGS.has(node.t)) return document.createTextNode("");
    if (node.t === "pre") return codeBlock(node);
    const out = document.createElement(node.t);
    if (node.t === "a") {
      out.href = node.a;
      out.title = node.a;
    } else if (node.t === "ol") out.start = Number(node.a);
    else if (node.a === "center" || node.a === "right") out.className = node.a;
    for (const child of node.c) out.appendChild(build(child));
    if (node.t === "table") {
      // The wrapper scrolls sideways when a wide table is wider than the text column.
      const wrap = document.createElement("div");
      wrap.className = "table-wrap";
      wrap.append(out);
      return wrap;
    }
    return out;
  }

  function codeBlock(node) {
    const source = node.c.join("");
    const pre = el("pre");
    const bar = el("div", "bar");
    const copy = el("button", "", "Copy");
    copy.type = "button";
    copy.addEventListener("click", () => navigator.clipboard.writeText(source).then(() => (copy.textContent = "Copied")));
    bar.append(el("span", "", node.a || ""), copy);
    pre.append(bar, el("code", "", source));
    return pre;
  }

  async function renderMarkdown(target, source) {
    const ticket = (target.ticket = (target.ticket || 0) + 1);
    const nodes = await invoke("markdown", { source });
    if (target.ticket !== ticket) return;
    const bottom = atBottom();
    target.replaceChildren(...nodes.map(build));
    const reply = target.closest("[data-seq]"); // the whole reply, or one text part of it
    if (reply && reply.classList.contains("assistant")) paintQuotes(reply); // its quotes are drawn again
    if (bottom) toBottom();
  }

  document.addEventListener("click", (e) => {
    const link = e.target.closest("a");
    if (!link) return;
    e.preventDefault();
    invoke("open_link", { url: link.getAttribute("href") }).catch(showError);
  });
  document.addEventListener("auxclick", (e) => e.target.closest("a") && e.preventDefault());

  // ---- Menu (right click, ⋯) ----
  function openMenu(x, y, items, owner) {
    const menu = $("menu");
    menu.replaceChildren(
      ...items.map((item) => {
        if (item.separator) return el("hr");
        const button = el("button", item.danger ? "danger" : "", item.label);
        button.type = "button";
        button.setAttribute("role", "menuitem");
        button.disabled = !!item.disabled;
        button.addEventListener("click", () => {
          closeMenu();
          item.run();
        });
        return button;
      }),
    );
    menu.hidden = false;
    const box = menu.getBoundingClientRect();
    menu.style.left = Math.max(8, Math.min(x, innerWidth - box.width - 8)) + "px";
    menu.style.top = Math.max(8, Math.min(y, innerHeight - box.height - 8)) + "px";
    menuOwner = owner || null;
    if (menuOwner) menuOwner.setAttribute("aria-expanded", "true");
  }

  function closeMenu() {
    $("menu").hidden = true;
    if (menuOwner) menuOwner.setAttribute("aria-expanded", "false");
    menuOwner = null;
  }

  function toggleMenu(button, items) {
    if (menuOwner === button && !$("menu").hidden) return closeMenu();
    const r = button.getBoundingClientRect();
    openMenu(r.right - 190, r.bottom + 4, items, button);
  }

  document.addEventListener("mousedown", (e) => {
    if (!e.target.closest("#menu, .more, #engine-menu, #engine-chip")) {
      if (!$("menu").hidden) closeMenu();
    }
    // Items can be redrawn right after a press, so instead of e.target it looks at the path at the moment of the press.
    if (!e.composedPath().some((n) => n.id === "engine-menu" || n.id === "engine-chip")) closePicker();
    if (!e.target.closest("#context-pop, #ctx-meter")) closeContext();
  });
  window.addEventListener("resize", closeMenu);
  // Any scroll closes the menu (the conversation, the docs tree and note, the side chat).
  document.addEventListener("scroll", () => closeMenu(), true);
  // A press on a menu item keeps the text selection, so Copy and Add to chat still see it.
  $("menu").addEventListener("mousedown", (e) => e.preventDefault());

  function conversationItems(c) {
    return [
      { label: "Rename", run: () => askRename(c.id) },
      { label: "Fork", run: () => fork(c.id, "") },
      { label: c.archived ? "Unarchive" : "Archive", run: () => setArchived(c.id, !c.archived) },
      { separator: true },
      { label: "Delete", danger: true, run: () => askDelete(c.id) },
    ];
  }

  function chatItems(c) {
    const items = [{ label: "Rename", run: () => askRename(c.id) }, { label: "Fork", run: () => fork(c.id, "") }];
    if (c.engine === "claude") {
      items.push({ label: "Compact context", disabled: store.isRunning(c.id), run: () => compact(c.id) });
    }
    items.push(
      { label: c.archived ? "Unarchive" : "Archive", run: () => setArchived(c.id, !c.archived) },
      { separator: true },
      { label: "Delete", danger: true, run: () => askDelete(c.id) },
    );
    return items;
  }

  // ---- Drawing ----
  const scroll = $("scroll");
  const atBottom = () => scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight < 40;
  const toBottom = () => (scroll.scrollTop = scroll.scrollHeight);

  const drawn = new Map(); // seq -> element
  let drawnId = null;

  // Attachment list from the server. Images show inline; other files (and images the server can't send again) keep the card.
  // Message text is inserted only with textContent.
  function attachmentList(list) {
    const box = el("div", "msg-files");
    for (const a of list) {
      box.append(a.id && Airis.attachmentKind(a.name) === "image" ? imageThumb(a) : attachmentCard(a));
    }
    return box;
  }

  function attachmentCard(a) {
    const card = el("button", "attach-card");
    card.type = "button";
    const meta = el("span", "meta");
    meta.append(el("span", "fname", a.name || "File"), el("span", "fsize", Airis.formatBytes(a.size || 0)));
    card.append(el("span", "ext-tile", Airis.attachmentExtension(a.name)), meta);
    if (!a.id) {
      card.disabled = true;
      card.title = "This server can't send the file again.";
    } else if (Airis.attachmentKind(a.name) === "image") {
      card.title = "View larger";
      card.addEventListener("click", (e) => quicklookServer(a, e.currentTarget));
    } else {
      card.title = "Download and open";
      card.addEventListener("click", () => saveAndOpen(a));
    }
    return card;
  }

  // The thumbnail is fetched once per attachment. Click opens the large view. A picture that cannot be shown keeps the file card.
  function imageThumb(a) {
    const button = el("button", "msg-image");
    button.type = "button";
    button.title = "View larger";
    button.setAttribute("aria-label", `View larger: ${a.name || "image"}`);
    const img = el("img");
    img.alt = a.name || "";
    button.append(img);
    button.addEventListener("click", (e) => quicklookServer(a, e.currentTarget));
    const fallback = () => button.replaceWith(attachmentCard(a));
    img.addEventListener("error", fallback); // a format this window can't show
    loadThumb(a).then((url) => (img.src = url), fallback);
    return button;
  }

  function loadThumb(a) {
    if (!thumbUrls.has(a.id)) {
      const ext = (String(a.name || "").split(".").pop() || "").toLowerCase();
      const pending = invoke("attachment_bytes", { id: a.id }).then((bytes) => URL.createObjectURL(new Blob([bytes], { type: MIME[ext] || "" })));
      pending.catch(() => thumbUrls.delete(a.id)); // a later draw may try again
      thumbUrls.set(a.id, pending);
    }
    return thumbUrls.get(a.id);
  }

  // Row under a finished reply: Copy puts the raw markdown on the clipboard. The time is shown because entries carry one (unix ms).
  function replyFooter(entry) {
    const row = el("div", "row reply-footer");
    const copy = el("button", "copy-reply", "Copy");
    copy.type = "button";
    copy.addEventListener("click", () => {
      navigator.clipboard.writeText(entry.text).then(() => {
        copy.textContent = "Copied";
        setTimeout(() => (copy.textContent = "Copy"), 1500);
      }, () => showError("Couldn't copy the reply."));
    });
    row.append(copy);
    if (typeof entry.time === "number" && entry.time > 0) {
      const when = new Date(entry.time).toLocaleString("en-US", { month: "short", day: "numeric", hour: "numeric", minute: "2-digit" });
      row.append(el("span", "reply-time", when));
    }
    return row;
  }

  function entryNode(entry) {
    const wrap = el("div", "entry");
    if (entry.role === "user") {
      if (entry.text) wrap.append(userBubble(entry.text));
      if (entry.attachments && entry.attachments.length) wrap.append(attachmentList(entry.attachments));
      return wrap;
    }
    wrap.classList.add("assistant-entry");
    const body = el("div", "md assistant");
    // Quotes are found again in this reply's text (see paintQuotes); the conversation keeps them apart.
    body.dataset.seq = String(entry.seq);
    body.dataset.conv = String(store.open ? store.open.id : 0);
    wrap.append(body);
    if (entry.work && entry.work.length) {
      AirisWork.renderReply(body, entry.text, entry.work, { live: false, conv: Number(body.dataset.conv), dropped: entry.work_dropped });
    } else renderMarkdown(body, entry.text);
    if (entry.attachments && entry.attachments.length) wrap.append(attachmentList(entry.attachments));
    if (entry.stopped) wrap.append(el("div", "row", "■ Stopped"));
    if (!entry.ok && !entry.stopped) wrap.append(el("div", "row bad", "✕ " + (entry.error || "The task failed.")));
    if (entry.text) wrap.append(replyFooter(entry));
    return wrap;
  }

  function renderChat() {
    const open = store.open;
    const bottom = atBottom();
    const id = open ? open.id : null;
    if (id !== drawnId) {
      drawn.clear();
      $("entries").replaceChildren();
      $("streaming").replaceChildren();
      drawnId = id;
    }
    const entries = open ? open.entries : [];
    const keys = new Set(entries.map((e) => e.seq));
    for (const [seq, node] of drawn) {
      if (!keys.has(seq)) {
        node.remove();
        drawn.delete(seq);
      }
    }
    for (const entry of entries) {
      let node = drawn.get(entry.seq);
      // If the server restarts, a different message can come under the same number.
      if (node && node.time !== entry.time) {
        node.remove();
        node = null;
      }
      if (!node) {
        node = entryNode(entry);
        node.time = entry.time;
        drawn.set(entry.seq, node);
        const after = [...$("entries").children].find((n) => n.seq > entry.seq);
        node.seq = entry.seq;
        $("entries").insertBefore(node, after || null);
      }
    }
    streamLater();
    const running = !!open && store.isRunning(open.id);
    const working = !!open && store.liveWork(open.id).length > 0;
    const status = open && (open.status || (running && !open.partial && !working ? "Preparing" : null));
    $("status").hidden = !status && !running;
    $("status-text").textContent = status || "";
    $("status-time").textContent = running ? Airis.runningText(store.runningSince(open.id), Date.now()) : "";
    $("empty").hidden = !!open && (entries.length > 0 || !!open.partial || working || open.loading);
    if (bottom) toBottom();
  }

  // Streamed replies are redrawn only once every 100ms.
  let streamTimer = null;
  function streamLater() {
    if (streamTimer) return;
    streamTimer = setTimeout(() => {
      streamTimer = null;
      const target = $("streaming");
      const open = store.open;
      const source = open ? open.partial : "";
      const items = open ? store.liveWork(open.id) : [];
      target.hidden = !source && !items.length;
      const bottom = atBottom();
      // A conversation switch starts over; otherwise unchanged parts keep their nodes.
      if (target.conv !== (open && open.id)) {
        target.replaceChildren();
        target.conv = open && open.id;
      }
      AirisWork.renderReply(target, source, items, { live: true, conv: open ? open.id : 0 });
      if (bottom) toBottom();
    }, 100);
  }

  function sessionRow(c, group) {
    const classes = ["session"];
    if (store.open && store.open.id === c.id) classes.push("active");
    if (group === "running") classes.push("running");
    if (c.archived) classes.push("archived");
    const row = el("div", classes.join(" "));
    row.dataset.id = String(c.id);
    const title = c.title || "New chat";
    const openButton = el("button", "open");
    openButton.type = "button";
    openButton.title = (ENGINES[c.engine] || c.engine) + " · " + title + (c.state === "interrupted" ? " (interrupted)" : "");
    const text = el("span", "text");
    text.append(
      el("span", "name", (c.state === "interrupted" ? "⚠ " : "") + title),
      el("span", "sub", Airis.sessionLine(c, Date.now(), store.runningSince(c.id))),
    );
    openButton.append(el("span", "dot " + c.engine), text);
    openButton.addEventListener("click", () => openConversation(c.id));
    const more = el("button", "more", "⋯");
    more.type = "button";
    more.setAttribute("aria-label", "Conversation menu");
    more.setAttribute("aria-haspopup", "menu");
    more.setAttribute("aria-expanded", "false");
    more.addEventListener("click", (e) => {
      e.stopPropagation();
      toggleMenu(more, conversationItems(c));
    });
    row.addEventListener("contextmenu", (e) => {
      e.preventDefault();
      openMenu(e.clientX, e.clientY, conversationItems(c), null);
    });
    row.append(openButton, more);
    return row;
  }

  function renderSidebar() {
    const { running, recent, archived } = store.grouped();
    const nav = $("sessions");
    nav.replaceChildren();
    if (running.length) {
      nav.append(el("h2", "", "In progress"));
      for (const c of running) nav.append(sessionRow(c, "running"));
    }
    if (recent.length) {
      nav.append(el("h2", "", "Recent"));
      for (const c of recent) nav.append(sessionRow(c, "recent"));
    }
    if (archived.length) {
      const fold = el("button", "fold");
      fold.type = "button";
      fold.setAttribute("aria-expanded", String(archiveOpen));
      fold.append(el("span", "", archiveOpen ? "⌄" : "›"), el("span", "", "Archive · "), el("b", "", String(archived.length)));
      fold.addEventListener("click", () => {
        archiveOpen = !archiveOpen;
        renderSidebar();
      });
      nav.append(fold);
      if (archiveOpen) for (const c of archived) nav.append(sessionRow(c, "archived"));
    }
  }

  function current() {
    return store.open ? store.convs.get(store.open.id) : null;
  }

  // ---- Context indicator (blue bar below the input) ----
  function renderMeter() {
    const c = current();
    const ctx = c && c.context;
    const pct = ctx ? Airis.contextPercent(ctx) : null;
    const meter = $("ctx-meter");
    meter.hidden = usageOpen;
    meter.className = "ctx-meter " + Airis.contextLevel(pct);
    meter.querySelector(".fill").style.width = (pct || 0).toFixed(1) + "%";
    const tip = pct != null
      ? `Context ${Math.round(pct)}% used`
      : ctx ? "Context usage (no percentage)" : "No information yet";
    meter.dataset.tip = tip;
    meter.setAttribute("aria-label", tip);
  }

  function closeContext(refocus) {
    const pop = $("context-pop");
    if (pop.hidden) return;
    pop.hidden = true;
    $("ctx-meter").setAttribute("aria-expanded", "false");
    if (refocus) $("ctx-meter").focus();
  }

  function openContext() {
    closePicker();
    const c = current();
    const ctx = c && c.context;
    const body = $("context-body");
    body.replaceChildren();
    const compactButton = $("context-compact");
    if (!ctx) {
      body.append(el("div", "ctx-note", "No information yet."));
      compactButton.hidden = true;
    } else {
      const pct = Airis.contextPercent(ctx);
      const level = Airis.contextLevel(pct);
      const hero = el("div", "ctx-hero");
      const big = el("div", "big");
      if (pct == null) {
        big.append(el("strong", "", ctx.used.toLocaleString("en-US")), el("span", "sub", "tokens used"));
      } else {
        big.append(el("strong", "", Math.round(pct) + "%"), el("span", "sub", `${ctx.used.toLocaleString("en-US")} used / ${ctx.window.toLocaleString("en-US")} total`));
      }
      hero.append(big);
      if (pct != null) {
        const track = el("div", "ctx-track");
        const fill = el("div", "ctx-fill" + (level === "normal" ? "" : " " + level));
        fill.style.width = pct + "%";
        track.append(fill);
        hero.append(track, el("div", "sub", `${Math.max(ctx.window - ctx.used, 0).toLocaleString("en-US")} tokens left`));
      } else {
        hero.append(el("div", "ctx-note", "This engine does not report its context window, so there is no percentage."));
      }
      body.append(hero);
      const list = el("div", "ctx-list");
      for (const [label, value] of Airis.contextRows(c, store.meta.get(c.id) || {})) {
        const row = el("div", "ctx-row");
        row.append(el("span", "", label), el("span", "", value));
        list.append(row);
      }
      body.append(list);
      compactButton.hidden = c.engine !== "claude";
      compactButton.disabled = store.isRunning(c.id);
      compactButton.title = compactButton.disabled ? "You can compact after the task finishes." : "";
    }
    $("context-pop").hidden = false;
    $("ctx-meter").setAttribute("aria-expanded", "true");
  }

  function toggleContext() {
    if ($("context-pop").hidden) openContext();
    else closeContext(true);
  }

  function renderControls() {
    const c = current();
    const engine = c ? c.engine : draft.engine;
    const running = !!c && store.isRunning(c.id);
    if (!usageOpen) $("title").textContent = c ? c.title || "New chat" : "New chat";
    renderSend();
    const known = (c && store.meta.get(c.id)) || {};
    const modelId = known.model || (c ? c.model : draft.model) || "";
    const effortId = known.effort || (c ? c.effort : draft.effort) || "";
    const shown = Airis.choices(catalog, engine, modelId, effortId);
    const model = modelId ? (shown.models.find((m) => m.value === modelId) || {}).label || modelId : "Default model";
    $("engine-dot").className = "dot " + engine;
    $("engine-name").textContent = model;
    $("effort-name").textContent = effortId || "Default";
    $("engine-chip").title = `${ENGINES[engine] || engine} · ${model} · Effort ${effortId || "Default"}`;
    renderMeter();
    $("chat-more").hidden = !c || usageOpen;
    $("docs-toggle").hidden = usageOpen;
    renderAgentsLine();
    renderUsageLine();
  }

  // The send button. Running with nothing to send it stops (white ■), as before. Running with text or files it sends,
  // and the message waits for the running reply (as Enter does); a separate Stop button then stays beside it.
  function hasComposerContent() {
    return $("input").value.trim() !== "" || files.length > 0 || quotes.length > 0;
  }

  let slashIndex = 0;
  let slashText = "";
  let slashDismissed = false;

  function canCompact() {
    const c = current();
    return !!c && c.engine === "claude" && !store.isRunning(c.id);
  }

  function renderSlash() {
    const text = $("input").value;
    if (text !== slashText) {
      slashText = text;
      slashIndex = 0;
      slashDismissed = false;
    }
    const matches = Airis.slashMatches(text, canCompact(), files.length);
    $("slash-menu").hidden = slashDismissed || !matches.length;
    slashIndex = Math.min(slashIndex, Math.max(0, matches.length - 1));
    $("slash-options").replaceChildren(...matches.map((name, index) => {
      const button = el("button", "", "/" + name);
      button.type = "button";
      button.tabIndex = -1;
      button.setAttribute("role", "option");
      button.setAttribute("aria-selected", String(index === slashIndex));
      button.addEventListener("mousedown", (e) => e.preventDefault());
      button.addEventListener("click", () => completeSlash(name));
      return button;
    }));
  }

  function completeSlash(name) {
    const input = $("input");
    input.value = "/" + name + " ";
    input.focus();
    input.setSelectionRange(input.value.length, input.value.length);
    grow();
    renderSend();
  }

  function renderSend() {
    renderSlash();
    const c = current();
    const running = !!c && store.isRunning(c.id);
    const stopNow = running && !hasComposerContent();
    $("send").textContent = stopNow ? "■" : "↑";
    $("send").classList.toggle("stop", stopNow);
    $("send").setAttribute("aria-label", stopNow ? "Stop" : "Send");
    $("send").title = stopNow ? "Stop (Esc)" : running ? "Queue after the running reply (Enter) · Steer now (Ctrl+Enter)" : "Send (Enter)";
    $("stop").hidden = !(running && hasComposerContent());
  }

  // ---- Sub-agent line and panel ----
  function renderAgentsLine() {
    const c = current();
    const agents = c && !usageOpen ? c.agents || [] : [];
    const line = $("agents-line");
    line.hidden = !agents.length;
    if (!agents.length) return;
    const working = Airis.runningAgentCount(c);
    line.classList.toggle("working", working > 0);
    const left = el("span", "l");
    left.append(el("span", "ac-dot"), el("span", "", Airis.agentsLineText(agents)));
    line.replaceChildren(left, el("span", "", "›"));
  }

  // The tree dialog. Geometry comes from state.js (px); every row draws its own connectors inside its own box,
  // so each elbow starts at its parent's trunk. Cards are TREE_PAD apart vertically, and the elbows sit in that gap.
  const TREE_PAD = 6;
  const STATE_CLASS = { running: "s-running", failed: "s-failed" };

  function agentChip(text, dot) {
    const chip = el("span", "achip");
    if (dot) chip.append(el("span", "dot-s " + dot));
    chip.append(text);
    return chip;
  }

  function renderAgentChips(tree) {
    const chips = $("agents-chips");
    chips.hidden = !tree.total;
    chips.replaceChildren(
      agentChip(`All ${tree.total}`, null),
      agentChip(`Running ${tree.running}`, "s-running"),
      agentChip(`Done ${tree.done}`, "s-done"),
    );
    if (tree.failed > 0) chips.append(agentChip(`Failed ${tree.failed}`, "s-failed"));
  }

  // One connector piece. `css` holds CSS lengths for left, top, height or width.
  function treeLine(kind, css, on) {
    const line = el("span", "tl tl-" + kind + (on ? " on" : ""));
    Object.assign(line.style, css);
    return line;
  }

  // The main conversation at the top of the tree. It has no connectors of its own.
  function agentRootRow(c, tree) {
    const row = el("div", "agent-row agent-root-row");
    const card = el("div", "agent-card root" + (tree.running > 0 ? " running" : ""));
    card.dataset.root = "1";
    const top = el("div", "top");
    top.append(el("span", "dot-s s-root"), el("span", "title", `${ENGINES[c.engine] || c.engine} (main chat)`));
    card.append(top);
    if (c.title) card.append(el("div", "sub", c.title));
    row.append(card);
    return row;
  }

  function agentRowEl(row, now) {
    const { agent } = row;
    const on = agent.state === "running";
    const box = el("div", "agent-row");
    box.dataset.id = row.id;
    box.dataset.level = String(row.level);
    box.dataset.parent = row.parentId == null ? "" : row.parentId;
    box.style.paddingLeft = Airis.agentCardLeft(row.level) + "px";

    // Ancestor branches that run past this row (they have siblings below).
    for (const g of row.guides) {
      box.append(treeLine("v", { left: Airis.agentTrunk(g.owner) + "px", top: "0", height: "100%" }, g.running));
    }
    // This row's elbow: down from the parent's trunk to the card's vertical centre, then right into the card.
    // The first child starts at the parent card's bottom edge, which is TREE_PAD above this row.
    const trunk = Airis.agentTrunk(row.level - 1);
    const left = Airis.agentCardLeft(row.level) - trunk;
    const elbow = treeLine("v", {
      left: trunk + "px",
      top: row.isFirst ? -TREE_PAD + "px" : "0",
      height: row.isFirst ? `calc(50% + ${TREE_PAD}px)` : "50%",
    }, on);
    elbow.classList.add("elbow");
    box.append(elbow);
    box.append(treeLine("h", { left: trunk + "px", top: "50%", width: left + "px" }, on));
    if (!row.isLast) box.append(treeLine("v", { left: trunk + "px", top: "50%", height: "50%" }, on));

    // A card is a button for the keyboard: Enter or Space opens its detail.
    const card = el("div", "agent-card" + (on ? " running" : ""));
    card.dataset.id = row.id;
    card.tabIndex = 0;
    card.setAttribute("role", "button");
    const top = el("div", "top");
    top.append(el("span", "dot-s " + (STATE_CLASS[agent.state] || "s-done")), el("span", "title", agent.title || "Unnamed"));
    if (agent.model) top.append(el("span", "chip", agent.model));
    const status = Airis.agentStatusText(agent);
    card.append(top, el("div", "sub", [status, Airis.agentElapsed(agent, now)].filter(Boolean).join(" · ")));
    card.addEventListener("click", () => openAgentDetail(row.id));
    card.addEventListener("keydown", (e) => {
      if (e.key !== "Enter" && e.key !== " ") return;
      e.preventDefault();
      openAgentDetail(row.id);
    });
    box.append(card);
    return box;
  }

  function renderAgentsDialog() {
    const c = current();
    const body = $("agents-body");
    const tree = Airis.buildAgentTree(c ? c.agents : []);
    renderAgentChips(tree);
    // The list is redrawn every second. A card that had the keyboard focus gets it back.
    const focused = body.contains(document.activeElement) ? document.activeElement.dataset.id : undefined;
    body.replaceChildren();
    if (!tree.total) {
      body.append(el("div", "state-line", "No sub-agents."));
    } else {
      const now = Date.now();
      body.append(agentRootRow(c, tree));
      for (const row of tree.rows) body.append(agentRowEl(row, now));
    }
    if (focused) focusAgentCard(focused);
    if (agentPicked != null) renderAgentDetail(tree);
  }

  function focusAgentCard(id) {
    const card = $("agents-body").querySelector(`.agent-card[data-id="${CSS.escape(id)}"]`);
    if (card) card.focus();
  }

  // ---- Sub-agent detail: opened from a card, shown over the lower part of the tree dialog ----
  // Enter or Space on a card opens it. Esc closes the detail first (the dialog stays open), then the dialog.
  function openAgentDetail(id) {
    agentPicked = id;
    renderAgentDetail();
    $("agent-detail").hidden = false;
    $("agent-detail-title").focus();
  }

  function closeAgentDetail(refocus) {
    if (agentPicked == null) return;
    const id = agentPicked;
    agentPicked = null;
    $("agent-detail").hidden = true;
    if (refocus) focusAgentCard(id);
  }

  // Redrawn with the list, so the elapsed time and state stay current. The title and close button stay in place.
  function renderAgentDetail(tree) {
    const c = current();
    const list = tree || Airis.buildAgentTree(c ? c.agents : []);
    const row = list.rows.find((r) => r.id === agentPicked);
    if (!row) return closeAgentDetail(false); // the agent is no longer in the list
    const { agent } = row;
    const rootEngine = c ? c.engine : "claude";
    const rootName = `${ENGINES[rootEngine] || rootEngine} (main chat)`;
    const parent = row.parentId == null ? null : list.rows.find((r) => r.id === row.parentId);
    const children = list.rows.filter((r) => r.parentId === agent.id).map((r) => r.agent.title || "Unnamed");
    const fields = [["State", Airis.agentStateLabel(agent.state)], ["Delegated by", parent ? parent.agent.title || "Unnamed" : rootName]];
    if (agent.model) fields.push(["Model", agent.model]);
    if (agent.state === "running" && agent.status && agent.status.trim()) fields.push(["Current step", agent.status]);
    const elapsed = Airis.agentElapsed(agent, Date.now());
    if (elapsed) fields.push(["Elapsed", elapsed]);
    if (children.length) fields.push(["Delegated below", `${children.length} (${children.join(", ")})`]);
    $("agent-detail-title").textContent = agent.title || "Unnamed";
    const body = $("agent-detail-body");
    body.replaceChildren(
      ...fields.map(([label, value]) => {
        const item = el("div", "kv");
        item.append(el("dt", "", label), el("dd", "", value));
        return item;
      }),
    );
  }

  function openAgents() {
    renderAgentsDialog();
    if (!$("agents-dialog").open) $("agents-dialog").showModal();
    clearInterval(agentsTimer);
    agentsTimer = setInterval(renderAgentsDialog, 1000);
  }

  // ---- Agents tab: the board (a root card, one column per project, its workers). The jobs are asked for every 3 s
  // while Chat or Agents is on screen; the clocks are redrawn every second.
  const BOARD_INDENT = 14; // px per worker level
  let boardView = null; // last answer of agent_jobs: { status, message, jobs }
  let boardFetched = 0; // when the last request started (ms)
  let boardInFlight = false;
  let boardTimer = null;
  let boardGeneration = 0; // changes with the server; answers of the previous one are dropped

  function resetBoard() {
    boardGeneration += 1;
    boardView = null;
    boardFetched = 0;
    boardInFlight = false;
    renderBoard();
    renderDelegateJobs();
  }

  function boardOnScreen() {
    return Airis.boardShown(mainTab, document.hidden);
  }

  function startBoard() {
    if (boardTimer !== null || !Airis.delegatePollingShown(mainTab, document.hidden)) return;
    boardTimer = setInterval(boardTick, 1000);
    boardTick();
  }

  function stopBoard() {
    clearInterval(boardTimer);
    boardTimer = null;
  }

  function boardTick() {
    if (!Airis.delegatePollingShown(mainTab, document.hidden)) return stopBoard();
    if (hasServer && Airis.boardFetchDue(boardFetched, Date.now(), boardInFlight)) loadBoard();
    renderBoard();
    renderDelegateJobs();
  }

  async function loadBoard() {
    boardInFlight = true;
    boardFetched = Date.now();
    const generation = boardGeneration;
    let view;
    try {
      view = await invoke("agent_jobs");
    } catch (e) {
      view = { status: "error", message: String(e), jobs: [] };
    }
    if (generation !== boardGeneration) return;
    boardView = view;
    boardInFlight = false;
    renderBoard();
    renderDelegateJobs();
  }

  function renderDelegateJobs() {
    const model = Airis.activeDelegateJobs(boardView, Date.now());
    const line = $("delegate-line");
    const detail = $("delegate-detail");
    $("delegate-jobs").hidden = !model.summary;
    if (!model.summary) detail.hidden = true;
    line.setAttribute("aria-expanded", String(!detail.hidden));
    const left = el("span", "l");
    left.append(el("span", "ac-dot"), el("span", "", model.summary));
    line.replaceChildren(left, el("span", "", detail.hidden ? "›" : "⌄"));
    const rows = model.rows.map(job => {
      const row = el("div", "delegate-row");
      const title = el("span", "", job.name);
      title.title = job.name;
      row.append(title, el("span", "", job.agent + " · " + job.state));
      return row;
    });
    $("delegate-rows").replaceChildren(...rows);
  }

  $("delegate-line").addEventListener("click", () => {
    $("delegate-detail").hidden = !$("delegate-detail").hidden;
    renderDelegateJobs();
  });
  $("delegate-open").addEventListener("click", () => setTab("agents"));

  // One card. The tone (data-tone) colours its stripe in style.css.
  function boardCard(card) {
    const node = el("article", "ag-card " + card.kind);
    node.dataset.tone = card.tone;
    node.dataset.kind = card.kind;
    node.append(el("div", "ag-caption", card.caption), el("div", "ag-name", card.name));
    if (card.task) node.append(el("div", "ag-task", card.task));
    node.append(el("div", "ag-state", card.stateLine));
    return node;
  }

  // A project: its lead card, a short stem, and the workers in two columns (indented by their level).
  function projectColumn(project) {
    const col = el("section", "ag-col");
    col.dataset.key = project.key;
    const lead = boardCard(project.lead);
    lead.classList.add("ag-lead");
    col.append(lead);
    if (!project.workers.length) return col;
    const grid = el("div", "ag-workers");
    col.append(el("div", "ag-stem"), grid);
    for (const w of project.workers) {
      const cell = el("div", "ag-cell");
      cell.style.paddingLeft = w.level * BOARD_INDENT + "px";
      cell.append(boardCard(w));
      grid.append(cell);
    }
    return col;
  }

  function renderBoard() {
    if (!boardOnScreen()) return;
    const view = boardView || { status: "loading", jobs: [] };
    const model = Airis.agentBoard({ jobs: view.jobs, conversations: [...store.convs.values()], now: Date.now() });
    const note = Airis.agentBoardNote(view.status, view.message);
    $("agents-note").textContent = note || "";
    $("agents-note").hidden = !note;
    $("agents-root").style.width = $("agents-scroll").clientWidth + "px";
    $("agents-root").replaceChildren(boardCard(model.root));
    const columns = model.projects.map(projectColumn);
    if (!columns.length) columns.push(el("div", "ag-empty", "No agents are running or finished recently."));
    $("agents-projects").replaceChildren(...columns);
    drawBoardLines();
  }

  // Elbow lines from the root card to each lead card. They are measured on the drawn board, so they follow the layout and the scrolling.
  function drawBoardLines() {
    const board = $("agents-board");
    const svg = $("agents-lines");
    const rootCard = $("agents-root").querySelector(".ag-card");
    svg.replaceChildren();
    if (!rootCard) return;
    const origin = board.getBoundingClientRect();
    const at = (node) => {
      const r = node.getBoundingClientRect();
      return { x: r.left - origin.left + r.width / 2, top: r.top - origin.top, bottom: r.bottom - origin.top };
    };
    const from = at(rootCard);
    for (const lead of $("agents-projects").querySelectorAll(".ag-lead")) {
      const to = at(lead);
      const line = document.createElementNS(NS, "path");
      line.setAttribute("d", Airis.elbowPath({ x: from.x, y: from.bottom }, { x: to.x, y: to.top }));
      svg.append(line);
    }
    svg.setAttribute("width", board.scrollWidth);
    svg.setAttribute("height", board.scrollHeight);
    svg.setAttribute("viewBox", `0 0 ${board.scrollWidth} ${board.scrollHeight}`);
  }

  window.addEventListener("resize", () => {
    if (boardOnScreen()) renderBoard();
  });
  // The lines start at the root card, which moves with the sideways scroll only while it is sticky: they are drawn again.
  $("agents-scroll").addEventListener("scroll", () => {
    if (boardOnScreen()) drawBoardLines();
  });

  // ---- Usage line (above the conversation) ----
  const USAGE_LABEL = { claude: "Claude", codex: "Codex" };

  async function loadUsageLine() {
    try {
      const view = await invoke("usage", { refresh: false });
      usageProviders = view.status === "ready" && view.providers.length ? view.providers : null;
    } catch {
      usageProviders = null;
    }
    renderUsageLine();
  }

  function renderUsageLine() {
    const line = $("usage-line");
    const show = !usageOpen && !!usageProviders;
    line.hidden = !show;
    if (!show) return;
    line.replaceChildren();
    for (const p of usageProviders) {
      const item = el("span", "ul-item " + p.engine);
      item.append(el("span", "", USAGE_LABEL[p.engine] || p.name));
      const first = p.ok && p.limits.length ? p.limits[0] : null;
      if (first) {
        const bar = el("span", "ul-bar");
        const fill = el("span", "ul-fill" + (first.level === "normal" ? "" : " " + first.level));
        fill.style.width = first.percent + "%";
        bar.append(fill);
        item.append(bar, el("span", "ul-val", String(Math.round(first.percent))));
      } else {
        item.append(el("span", "ul-val", "–"));
      }
      line.append(item);
    }
    line.append(el("span", "ul-chev", "›"));
  }

  function render() {
    renderSidebar();
    renderChat();
    renderQueue();
    renderControls();
  }

  // Once a second: the running timer and the times in the list change in place, so the focus and open menus stay put.
  function tickLive() {
    const now = Date.now();
    for (const row of $("sessions").querySelectorAll(".session[data-id]")) {
      const c = store.convs.get(Number(row.dataset.id));
      if (c) row.querySelector(".sub").textContent = Airis.sessionLine(c, now, store.runningSince(c.id));
    }
    const c = current();
    if (c && store.isRunning(c.id)) $("status-time").textContent = Airis.runningText(store.runningSince(c.id), now);
  }
  setInterval(tickLive, 1000);

  // ---- Actions ----
  let created = 0; // number of conversations created on this screen

  async function refreshList() {
    const at = epoch;
    const before = created;
    try {
      const list = await invoke("list_conversations");
      if (at !== epoch) return;
      if (before !== created) return refreshList();
      store.setList(list);
      // Conversations deleted on another device while disconnected are closed.
      if (store.open && !list.some((c) => c.id === store.open.id)) store.close();
      render();
    } catch (e) {
      showError(e);
    }
  }

  async function load(id) {
    const ticket = store.beginLoad(id);
    render();
    try {
      const snapshot = await invoke("get_conversation", { id });
      if (store.finishLoad(ticket, snapshot)) {
        render();
      }
    } catch (e) {
      if (store.finishLoad(ticket, null)) {
        render();
        showError(e);
      }
    }
  }

  // Keeps the draft text and attachments of the compose box separate per conversation.
  function switchDraft(toId) {
    slashDismissed = false;
    slashIndex = 0;
    closeQuoteBox(true);
    hideQuoteBar();
    drafts.set(store.open ? store.open.id : 0, { text: $("input").value, files, quotes });
    const next = drafts.get(toId) || { text: "", files: [], quotes: [] };
    files = next.files;
    quotes = next.quotes;
    $("input").value = next.text;
    grow();
    renderFiles();
    renderQuotes();
  }

  async function openConversation(id) {
    showError("");
    leaveUsage();
    closePicker();
    switchDraft(id);
    await load(id);
    renderSide();
    toBottom();
    $("input").focus();
  }

  function newChat() {
    setTab("chat");
    showError("");
    leaveUsage();
    closePicker();
    switchDraft(0);
    const c = current();
    if (c) draft = { engine: c.engine, model: c.model || "", effort: c.effort || "" };
    store.close();
    render();
    renderSide();
    $("input").focus();
  }

  // opts: the modifier keys of the Enter that sent it ({ ctrlKey, metaKey }). Ctrl/Cmd+Enter while a reply runs steers it into
  // that reply now instead of queueing it. The Send button passes nothing.
  async function submit(opts = {}) {
    if (sending) return;
    const message = $("input").value;
    const slash = files.length ? null : Airis.parseSlash(message, canCompact());
    if (slash) return runSlash(slash, message);
    if (files.some((f) => f.uploading)) return showError("Send after all files finish uploading.");
    if (files.some((f) => f.error)) return showError("Remove the files that failed to upload, then send.");
    // Pending quotes go first, each as a blockquote with its comment; the typed text follows. Slash commands never get here.
    const text = Airis.composeMessage(quotes, message);
    if (!text.trim() && !files.length) return;
    const bucket = files; // even if the conversation changes during sending, removes from this attachment list
    const sent = files.filter((f) => f.id);
    const problem = Airis.messageProblem(text, sent.map((f) => f.id));
    if (problem) return showError(problem); // nothing is cleared: the draft and the quotes stay
    const sentIds = new Set(quotes.map((q) => q.id));
    sending = true;
    showError("");
    try {
      let id = store.open && store.open.id;
      if (!id) {
        const info = await invoke("create_conversation", { engine: draft.engine, model: draft.model || null, effort: draft.effort || null });
        created += 1;
        store.putInfo(info);
        id = info.id;
        await load(id);
      }
      // While a reply runs, Enter queues the message for after it; Ctrl/Cmd+Enter steers (no queue flag). Idle: a normal send.
      const queue = Airis.sendQueues(store.isRunning(id), opts);
      await invoke("send_message", { id, message: text, attachments: sent.map((f) => f.id), queue });
      dropQuotes(id, sentIds);
      for (const f of sent) {
        const i = bucket.indexOf(f);
        if (i >= 0) bucket.splice(i, 1);
        if (f.url) URL.revokeObjectURL(f.url);
      }
      // Text typed while sending is kept.
      if (store.open && store.open.id === id) {
        const now = $("input").value;
        $("input").value = now.startsWith(message) ? now.slice(message.length) : now;
        grow();
        toBottom();
      } else if (drafts.get(id) && drafts.get(id).text === message) drafts.delete(id);
      drafts.delete(0);
      renderFiles();
      if (!connected) await load(id);
    } catch (e) {
      showError(e);
    } finally {
      sending = false;
    }
  }

  // ---- Message queue panel: held messages above the composer (Relay/API.md, "Message queue"). Rows follow the server's
  // `queued` order and are redrawn on every change event. A row keeps its DOM node while it stays, so a menu that is open
  // is not cut off by the redraw. ----
  const SVG_NS = "http://www.w3.org/2000/svg";
  function queueIcon(paths, size) {
    const svg = document.createElementNS(SVG_NS, "svg");
    svg.setAttribute("viewBox", "0 0 16 16");
    svg.setAttribute("width", size || 16);
    svg.setAttribute("height", size || 16);
    svg.setAttribute("aria-hidden", "true");
    svg.setAttribute("fill", "none");
    svg.setAttribute("stroke", "currentColor");
    svg.setAttribute("stroke-width", "1.4");
    svg.setAttribute("stroke-linecap", "round");
    svg.setAttribute("stroke-linejoin", "round");
    for (const d of paths) {
      const path = document.createElementNS(SVG_NS, "path");
      path.setAttribute("d", d);
      svg.append(path);
    }
    return svg;
  }

  const queueNodes = new Map(); // held message id -> its row node
  function queueRowNode(convId, row) {
    let node = queueNodes.get(row.id);
    if (node) {
      node.querySelector(".queue-text").textContent = row.label;
      node.querySelector(".queue-text").title = row.label;
      return node;
    }
    node = el("div", "queue-row");
    node.dataset.id = row.id;
    node.setAttribute("role", "listitem");
    const text = el("span", "queue-text", row.label);
    text.title = row.label;
    const steer = el("button", "queue-steer", "Steer");
    steer.type = "button";
    steer.title = "Send now into the running reply";
    steer.prepend(queueIcon(["M4 3v5a2.5 2.5 0 0 0 2.5 2.5H13", "M10.5 8.5 13 11l-2.5 2.5"], 14));
    steer.addEventListener("click", () => queueAct(convId, row.id, "send"));
    const del = el("button", "queue-icon-btn");
    del.type = "button";
    del.title = "Delete";
    del.setAttribute("aria-label", "Delete queued message");
    del.append(queueIcon(["M3 4.5h10", "M6.5 4.5V3h3v1.5", "M4.5 4.5l.6 8.5h5.8l.6-8.5"], 14));
    del.addEventListener("click", () => queueAct(convId, row.id, "delete"));
    const more = el("button", "more queue-more", "⋯"); // "more": a press on it does not close its own menu
    more.type = "button";
    more.setAttribute("aria-label", "Queued message menu");
    more.setAttribute("aria-haspopup", "menu");
    more.setAttribute("aria-expanded", "false");
    more.addEventListener("click", (e) => {
      e.stopPropagation();
      toggleMenu(more, [
        { label: "Edit", run: () => queueEdit(convId, row.id) },
        { label: "Copy", run: () => queueCopy(convId, row.id) },
      ]);
    });
    node.append(queueIcon(["M2.5 4h6.5", "M2.5 8h6.5", "M2.5 12h3.5", "M11.5 9.5v3h2.5"], 16), text, steer, del, more);
    if (row.held.attachments && row.held.attachments.length) node.append(attachmentList(row.held.attachments));
    queueNodes.set(row.id, node);
    return node;
  }

  // The held message as the server holds it now (a redraw may have passed), or null when it has gone.
  function heldMessage(convId, qid) {
    const c = store.convs.get(convId);
    return c && Array.isArray(c.queued) ? c.queued.find((h) => h.id === qid) || null : null;
  }

  function renderQueue() {
    const c = current();
    const info = c && !usageOpen ? c : null;
    const rows = Airis.queueRows(info);
    const paused = Airis.queuePaused(info);
    $("queue").hidden = rows.length === 0;
    $("queue-head").hidden = !paused;
    $("queue-status").textContent = `Queue paused · ${rows.length} waiting`;
    const nodes = rows.map((row) => queueRowNode(info.id, row));
    const live = new Set(rows.map((row) => row.id));
    for (const [id, node] of queueNodes) {
      if (!live.has(id)) {
        node.remove();
        queueNodes.delete(id);
      }
    }
    const box = $("queue-rows");
    // Moving a node out of its place drops the focus on it, so the list is rebuilt only when the order changes.
    if (box.children.length !== nodes.length || nodes.some((node, i) => box.children[i] !== node)) box.replaceChildren(...nodes);
  }

  // Steer (send now) or Delete one held message. The panel redraws from the server's change event.
  async function queueAct(convId, qid, action) {
    showError("");
    try {
      if (action === "send") await invoke("send_queued", { id: convId, qid });
      else await invoke("delete_queued", { id: convId, qid });
    } catch (e) {
      showError(e);
      refreshList(); // the message may have been sent already
    }
  }

  // Resume: sends the first held message, which resumes a paused queue.
  async function queueResume(convId) {
    const c = store.convs.get(convId);
    const first = c && Array.isArray(c.queued) && c.queued[0];
    if (!first) return;
    await queueAct(convId, first.id, "send");
  }

  // Edit: takes the message out of the queue and puts its text and files back in the composer of its conversation.
  async function queueEdit(convId, qid) {
    const held = heldMessage(convId, qid);
    if (!held) return refreshList();
    const open = store.open && store.open.id === convId;
    const draft = open ? null : drafts.get(convId) || { text: "", files: [], quotes: [] };
    const count = (open ? files : draft.files).length + (held.attachments || []).length;
    const problem = Airis.attachmentProblem(count, []);
    if (problem) return showError(problem); // nothing is taken out of the queue
    showError("");
    try {
      await invoke("delete_queued", { id: convId, qid });
    } catch (e) {
      showError(e);
      return refreshList();
    }
    if (open) {
      $("input").value = Airis.queueEditText($("input").value, held.text);
      files.push(...Airis.queueEditFiles(held.attachments));
      grow();
      renderFiles();
      $("input").focus();
    } else {
      draft.text = Airis.queueEditText(draft.text, held.text);
      draft.files.push(...Airis.queueEditFiles(held.attachments));
      drafts.set(convId, draft);
    }
    render();
  }

  async function queueCopy(convId, qid) {
    const held = heldMessage(convId, qid);
    if (!held) return refreshList();
    try {
      await navigator.clipboard.writeText(Airis.queueCopyText(held));
    } catch (e) {
      showError("Couldn't copy.");
    }
  }

  $("queue-resume").addEventListener("click", () => {
    const c = current();
    if (c) queueResume(c.id);
  });

  // ---- "/" commands: /btw, /fork ----

  // ---- Quotes: select text in one finished reply, then Add to chat or Ask in side chat. A quote is pending until the
  // message is sent: it is highlighted in the reply with a numbered marker, and listed as a chip above the composer. ----
  const quoteBar = $("quote-bar");

  // The body of the finished reply that holds the node, or null. Streaming text and user messages do not count.
  function replyBody(node) {
    const base = node.nodeType === Node.ELEMENT_NODE ? node : node.parentElement;
    const body = base && base.closest(".md.assistant[data-seq]");
    return body && body.closest("#entries") ? body : null;
  }

  // Work rows between the text parts are not the reply's text, so quotes skip them.
  function inWork(node) {
    return !!(node.nodeType === Node.ELEMENT_NODE ? node : node.parentElement)?.closest(".work, .work-note");
  }

  function proseText(range) {
    const copy = range.cloneContents();
    for (const work of copy.querySelectorAll(".work, .work-note")) work.remove();
    return copy.textContent;
  }

  function proseNodes(body) {
    return document.createTreeWalker(body, NodeFilter.SHOW_TEXT, (n) => (inWork(n) ? NodeFilter.FILTER_REJECT : NodeFilter.FILTER_ACCEPT));
  }

  // The current selection as a quote, when it lies inside one finished reply and is not blank; otherwise null.
  // `start` is the offset of the quote in the reply's text as drawn (the same text paintQuotes searches).
  function selectionQuote() {
    if (mainTab !== "chat" || usageOpen || dialogOpen()) return null;
    const sel = window.getSelection();
    if (!sel || sel.rangeCount === 0 || sel.isCollapsed) return null;
    const range = sel.getRangeAt(0);
    const body = replyBody(range.startContainer);
    if (!body || body !== replyBody(range.endContainer)) return null;
    if (inWork(range.startContainer) || inWork(range.endContainer)) return null;
    const raw = proseText(range);
    const quote = raw.trim();
    if (!quote) return null;
    const before = document.createRange();
    before.setStart(body, 0);
    before.setEnd(range.startContainer, range.startOffset);
    return {
      seq: Number(body.dataset.seq),
      conv: Number(body.dataset.conv),
      start: proseText(before).length + (raw.length - raw.trimStart().length),
      quote,
      rect: range.getBoundingClientRect(),
    };
  }

  function hideQuoteBar() {
    quoteBar.hidden = true;
    quoteSel = null;
  }

  // Shows the bar above the selection (inside the window), or hides it when there is no quotable selection.
  function showQuoteBar() {
    if (quoteOpen !== null || dialogOpen()) return hideQuoteBar();
    const q = selectionQuote();
    quoteSel = q;
    if (!q) return hideQuoteBar();
    quoteBar.hidden = false;
    const r = q.rect;
    const pos = Airis.placeAt(
      { left: r.left, top: r.top, width: r.width, height: r.height },
      { w: quoteBar.offsetWidth, h: quoteBar.offsetHeight },
      { w: innerWidth, h: innerHeight },
    );
    quoteBar.style.left = pos.left + "px";
    quoteBar.style.top = pos.top + "px";
  }

  // Adds the selection as a pending quote, then opens its comment box at the new marker.
  function addQuote(q) {
    if (!store.open || q.conv !== store.open.id) return showError("Select the text again.");
    const item = Airis.quoteAdd(quotes, q);
    paintAll();
    renderQuotes();
    const marker = document.querySelector(`.quote-marker[data-id="${item.id}"]`);
    openQuoteBox(item.id, marker);
  }

  // Puts the quoted text into the side chat input as a blockquote, with the cursor after it. Nothing is sent.
  function askInSide(quote) {
    const id = store.open && store.open.id;
    if (!id) return showError("Start a conversation first.");
    openSide();
    if (!side.activeTab(id)) side.newTab(id);
    renderSide();
    const input = $("side-input");
    const base = input.value;
    const gap = base === "" || base.endsWith("\n\n") ? "" : base.endsWith("\n") ? "\n" : "\n\n";
    input.value = base + gap + Airis.quoteBlock(quote) + "\n\n";
    input.focus();
    input.setSelectionRange(input.value.length, input.value.length);
    autoSize(input);
  }

  // Grows a text box with its text, up to its CSS max-height.
  function autoSize(field) {
    field.style.height = "auto";
    field.style.height = field.scrollHeight + "px";
  }

  // Redraws the highlights and markers of every reply on screen from the pending quotes. Numbers follow the list.
  function paintAll() {
    for (const body of document.querySelectorAll("#entries .md.assistant[data-seq]")) paintQuotes(body);
  }

  // Draws the quotes of one reply. A quote whose text can no longer be found keeps its chip but gets no highlight.
  function paintQuotes(body) {
    clearMarks(body);
    const open = store.open;
    if (!open || Number(body.dataset.conv) !== open.id) return;
    const seq = Number(body.dataset.seq);
    let text = "";
    const walker = proseNodes(body);
    while (walker.nextNode()) text += walker.currentNode.data;
    quotes.forEach((q, i) => {
      if (q.seq !== seq) return;
      const at = Airis.quoteLocate(text, q.quote, q.start);
      if (at >= 0) highlight(body, at, at + q.quote.length, q.id, i + 1);
    });
  }

  // Removes the highlights and markers of a reply. The text itself is unchanged, so offsets stay valid.
  function clearMarks(body) {
    for (const marker of body.querySelectorAll(".quote-marker")) marker.remove();
    for (const mark of body.querySelectorAll("mark.quote-hl")) mark.replaceWith(...mark.childNodes);
    body.normalize();
  }

  // Wraps the text from offset `from` to `to` (counted in the body's text) in highlight marks, and puts the numbered
  // marker after the last one. Only text nodes are split, so links, code and bold text keep their structure.
  function highlight(body, from, to, id, number) {
    const pieces = [];
    const walker = proseNodes(body);
    let pos = 0;
    for (let node = walker.nextNode(); node && pos < to; node = walker.nextNode()) {
      const end = pos + node.data.length;
      const a = Math.max(from, pos);
      const b = Math.min(to, end);
      if (a < b) pieces.push({ node, from: a - pos, to: b - pos });
      pos = end;
    }
    let last = null;
    // From the last piece back, so that splitting a text node does not move the pieces before it.
    for (let i = pieces.length - 1; i >= 0; i--) {
      const piece = pieces[i];
      let text = piece.node;
      if (piece.to < text.data.length) text.splitText(piece.to);
      if (piece.from > 0) text = text.splitText(piece.from);
      const mark = document.createElement("mark");
      mark.className = "quote-hl";
      mark.dataset.id = String(id);
      text.before(mark);
      mark.append(text);
      if (!last) last = mark;
    }
    if (!last) return;
    const marker = el("span", "quote-marker");
    marker.dataset.id = String(id);
    marker.dataset.n = String(number);
    marker.setAttribute("role", "button");
    marker.setAttribute("tabindex", "0");
    marker.setAttribute("aria-label", `Quote ${number}: edit comment`);
    last.after(marker);
  }

  // Chips above the composer: one per pending quote, with its comment in bold and the quoted text dim.
  function renderQuotes() {
    const box = $("quotes");
    box.replaceChildren();
    box.hidden = quotes.length === 0;
    for (const q of quotes) {
      const chip = el("div", "quote-chip");
      chip.tabIndex = 0;
      chip.title = "Edit comment";
      const text = el("span", "quote-chip-text");
      if (q.comment) text.append(el("span", "quote-comment", q.comment));
      text.append(el("span", "quote-excerpt", "\u201C" + Airis.quoteExcerpt(q.quote) + "\u201D"));
      if (q.source) text.append(el("span", "quote-source", "\u2014 " + q.source));
      const x = el("button", "quote-x", "✕");
      x.type = "button";
      x.setAttribute("aria-label", "Remove quote");
      x.addEventListener("click", (e) => {
        e.stopPropagation();
        removeQuote(q.id);
      });
      chip.append(text, x);
      chip.addEventListener("click", () => openQuoteBox(q.id, chip));
      chip.addEventListener("keydown", (e) => {
        if (e.key === "Enter" && e.target === chip) {
          e.preventDefault();
          openQuoteBox(q.id, chip);
        }
      });
      box.append(chip);
    }
    renderSend();
  }

  // A sent message. Its quote blocks (lines starting with ">") are drawn as quotes, the rest as plain text.
  function userBubble(text) {
    const bubble = el("div", "user");
    for (const part of Airis.splitQuotes(text)) {
      bubble.append(part.quote ? el("blockquote", "user-quote", part.text) : el("div", "user-text", part.text));
    }
    return bubble;
  }

  function removeQuote(id) {
    if (quoteOpen === id) closeQuoteBox(false);
    Airis.quoteRemove(quotes, id);
    paintAll();
    renderQuotes();
  }

  // After a send, the quotes that were sent leave the pending list of the conversation they went to.
  function dropQuotes(id, ids) {
    if (store.open && store.open.id === id) {
      quotes = quotes.filter((q) => !ids.has(q.id));
      paintAll();
      renderQuotes();
    } else if (drafts.has(id)) {
      const draft = drafts.get(id);
      draft.quotes = draft.quotes.filter((q) => !ids.has(q.id));
    }
  }

  // Opens the comment box of a quote next to its anchor (the marker or the chip). Cancel and Esc keep the comment as it was.
  function openQuoteBox(id, anchor) {
    const q = Airis.quoteFind(quotes, id);
    if (!q) return;
    if (quoteOpen !== null && quoteOpen !== id) closeQuoteBox(true);
    hideQuoteBar();
    quoteOpen = id;
    const input = $("quote-input");
    input.value = q.comment;
    const box = $("quote-box");
    box.hidden = false;
    autoSize(input);
    const rect = (anchor || $("composer")).getBoundingClientRect();
    const pos = Airis.placeAt(
      { left: rect.left, top: rect.top, width: rect.width, height: rect.height },
      { w: box.offsetWidth, h: box.offsetHeight },
      { w: innerWidth, h: innerHeight },
    );
    box.style.left = pos.left + "px";
    box.style.top = pos.top + "px";
    box.style.maxWidth = pos.maxWidth + "px";
    input.focus();
    input.setSelectionRange(input.value.length, input.value.length);
  }

  // Closes the comment box. With save, the typed comment becomes the quote's comment; without, it is dropped.
  function closeQuoteBox(save) {
    if (quoteOpen === null) return;
    if (save) Airis.quoteSetComment(quotes, quoteOpen, $("quote-input").value);
    quoteOpen = null;
    $("quote-box").hidden = true;
    renderQuotes();
  }

  // ---- Side panel: on the right, side by side with the main conversation (question and answer per tab) ----
  function sideWidth() {
    let saved = 0;
    try {
      saved = Number(localStorage.getItem(SIDE_KEY)) || 0;
    } catch (e) {
      saved = 0;
    }
    return saved || Airis.defaultSideWidth(innerWidth);
  }

  function applySideWidth(px) {
    const w = Airis.clampSideWidth(px, innerWidth);
    $("side").style.width = w + "px";
    return w;
  }

  function sideConv() {
    return store.open ? store.open.id : null;
  }

  // Lays out the right-hand place: the document pane and the side conversation share it (see Airis.rightSlot).
  function renderSide() {
    const slot = Airis.rightSlot({ usage: usageOpen, docs: AirisDocs.isOpen(), side: sideOpen, top: rightTop, full: mainTab === "docs" });
    AirisDocs.setVisible(slot.docs);
    $("side").hidden = !slot.side;
    if (!slot.side) return;
    applySideWidth(sideWidth());
    const id = sideConv();
    const tabs = $("side-tabs");
    const list = $("side-list");
    tabs.replaceChildren();
    list.replaceChildren();
    $("side-input").disabled = !id;
    if (!id) {
      list.append(el("p", "side-hint", "Start a conversation first."));
      return;
    }
    const active = side.activeTab(id);
    for (const tab of side.tabsFor(id)) {
      const on = tab === active;
      const b = el("div", "side-tab" + (on ? " on" : ""));
      b.setAttribute("role", "tab");
      b.setAttribute("tabindex", "0");
      b.setAttribute("aria-selected", on ? "true" : "false");
      b.append(el("span", "side-tab-name", side.title(tab)));
      const x = el("span", "side-tab-x", "✕");
      x.setAttribute("role", "button");
      x.setAttribute("aria-label", "Close side chat");
      x.addEventListener("click", (e) => {
        e.stopPropagation();
        side.closeTab(id, tab.id);
        renderSide();
      });
      b.append(x);
      b.addEventListener("click", () => {
        side.select(id, tab.id);
        renderSide();
      });
      tabs.append(b);
    }
    if (!active) list.append(el("p", "side-hint", "Open a new side chat or type a question below."));
    for (const turn of active ? active.turns : []) {
      const answer = el("div", "side-a md");
      list.append(el("div", "side-q", turn.question), answer);
      if (turn.pending) answer.append(el("p", "side-wait", "Waiting for an answer…"));
      else if (turn.error) answer.append(el("p", "bad", turn.error));
      else renderMarkdown(answer, turn.answer);
    }
    list.scrollTop = list.scrollHeight;
  }

  function openSide() {
    sideOpen = true;
    rightTop = "side";
    renderSide();
  }

  // ---- Top tabs. All screens stay in the DOM, so switching keeps the draft, the attachments, the open
  // conversation and the document tabs. Only the screen is hidden (html[data-tab] in style.css). Nothing of the pane
  // state (sideOpen, the docs pane's open state) changes when switching.
  const TAB_BUTTONS = { chat: "tab-chat", docs: "tab-docs", agents: "tab-agents", dashboard: "tab-dashboard" };

  function renderTabs() {
    for (const [name, id] of Object.entries(TAB_BUTTONS)) {
      const on = name === mainTab;
      $(id).setAttribute("aria-selected", String(on));
      $(id).tabIndex = on ? 0 : -1; // roving tab stop: Tab reaches the selected tab, the arrow keys move between them
    }
  }

  // Applies the tab. Leaving Chat closes its pop-ups and remembers the scroll position; returning to it restores both.
  function applyTab(next) {
    if (mainTab === "chat" && next !== "chat") {
      chatScroll = scroll.scrollTop;
      closePicker();
      closeContext();
      closeMenu();
      hideQuoteBar();
      closeQuoteBox(true);
    }
    closeMenu();
    mainTab = next;
    root.dataset.tab = next;
    $("agents-screen").hidden = next !== "agents";
    $("dashboard-screen").hidden = next !== "dashboard";
    AirisDashboard.show(next === "dashboard" && !document.hidden);
    if (Airis.delegatePollingShown(next, document.hidden)) {
      startBoard();
      renderBoard();
      renderDelegateJobs();
    } else stopBoard();
    try {
      localStorage.setItem(VIEW_KEY, next);
    } catch (e) {
      // Without storage, the tab is chosen again at the next start
    }
    AirisDocs.setFull(next === "docs");
    renderTabs();
    renderSide();
    if (next === "chat") {
      scroll.scrollTop = chatScroll;
      if (!usageOpen) $("input").focus();
    }
  }

  function setTab(name) {
    if (name !== mainTab) applyTab(name);
  }

  function savedTab() {
    try {
      return Airis.parseView(localStorage.getItem(VIEW_KEY));
    } catch (e) {
      return "chat";
    }
  }

  $("tab-chat").addEventListener("click", () => setTab("chat"));
  $("tab-docs").addEventListener("click", () => setTab("docs"));
  $("tab-agents").addEventListener("click", () => setTab("agents"));
  $("tab-dashboard").addEventListener("click", () => setTab("dashboard"));
  // Arrow keys, Home and End move between the tabs and select the one reached (as in the ARIA tabs pattern).
  $("tabs").addEventListener("keydown", (e) => {
    const names = Object.keys(TAB_BUTTONS);
    const at = names.indexOf(mainTab);
    const to = { ArrowRight: at + 1, ArrowLeft: at - 1, Home: 0, End: names.length - 1 }[e.key];
    if (to === undefined) return;
    e.preventDefault();
    const name = names[(to + names.length) % names.length];
    setTab(name);
    $(TAB_BUTTONS[name]).focus();
  });

  // Sends the earlier Q&A of the same tab along to continue the question. The panel is redrawn even before the answer arrives.
  async function askSide(question) {
    const id = sideConv();
    if (!id) return showError("Start a conversation first.");
    openSide();
    const tab = side.activeTab(id) || side.newTab(id);
    const history = side.history(tab);
    const turn = side.ask(tab, question);
    renderSide();
    try {
      const answer = await invoke("ask_btw", { id, text: question, history });
      side.settle(turn, answer, null);
    } catch (e) {
      side.settle(turn, null, String(e));
    }
    renderSide();
  }

  // After forking, moves to the new conversation. If there is a first message, sends it. Returns false on failure.
  async function fork(id, first) {
    showError("");
    try {
      const info = await invoke("fork_conversation", { id, title: null });
      store.putInfo(info);
      await openConversation(info.id);
      if (first) {
        $("input").value = first;
        grow();
        await submit();
      }
      return true;
    } catch (e) {
      showError(e);
      return false;
    }
  }

  async function runSlash(slash, typed) {
    if (slash.name === "compact") {
      $("input").value = "";
      grow();
      renderSend();
      return compact(current().id);
    }
    if (slash.name === "btw") {
      if (!store.open) return showError("Start a conversation first.");
      $("input").value = "";
      grow();
      renderSend();
      if (!slash.arg) {
        // Typing only "/btw" opens an empty side conversation
        openSide();
        side.newTab(store.open.id);
        renderSide();
        return $("side-input").focus();
      }
      return askSide(slash.arg);
    }
    if (!store.open) return showError("Start a conversation first.");
    $("input").value = "";
    grow();
    renderSend();
    if (!(await fork(store.open.id, slash.arg))) {
      $("input").value = typed;
      grow();
      renderSend();
    }
  }

  async function stop() {
    const c = current();
    if (!c || !store.isRunning(c.id)) return;
    try {
      await invoke("interrupt", { id: c.id });
    } catch (e) {
      showError(e);
    }
  }

  // ---- Rename, archive, compact, delete ----
  function askRename(id) {
    const c = store.convs.get(id);
    renameId = id;
    $("rename-input").value = c ? c.title || "" : "";
    $("rename-error").hidden = true;
    $("rename-dialog").showModal();
    $("rename-input").focus();
  }

  $("rename-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    const title = $("rename-input").value.trim();
    if (!title) {
      $("rename-error").textContent = "Enter a name.";
      $("rename-error").hidden = false;
      return;
    }
    try {
      const info = await invoke("rename_conversation", { id: renameId, title });
      store.putInfo(info);
      $("rename-dialog").close();
      render();
    } catch (err) {
      $("rename-error").textContent = String(err);
      $("rename-error").hidden = false;
    }
  });
  $("rename-cancel").addEventListener("click", () => $("rename-dialog").close());

  async function setArchived(id, archived) {
    showError("");
    try {
      const info = await invoke("set_archived", { id, archived });
      store.putInfo(info);
      render();
    } catch (e) {
      showError(e);
    }
  }

  async function compact(id) {
    showError("");
    try {
      await invoke("compact_conversation", { id });
      showNotice("Compaction requested.");
    } catch (e) {
      showError(e);
    }
  }

  function confirmDialog(text, label, action) {
    $("confirm-text").textContent = text;
    $("confirm-ok").textContent = label;
    confirmAction = action;
    $("confirm-dialog").showModal();
  }

  $("confirm-ok").addEventListener("click", async () => {
    const action = confirmAction;
    confirmAction = null;
    $("confirm-dialog").close();
    if (action) await action();
  });
  $("confirm-cancel").addEventListener("click", () => $("confirm-dialog").close());

  function askDelete(id) {
    confirmDialog("Delete this conversation? This can't be undone.", "Delete", () => remove(id));
  }

  async function remove(id) {
    try {
      await invoke("delete_conversation", { id });
      store.apply({ n: Number.MAX_SAFE_INTEGER, id, type: "deleted" });
      drafts.delete(id);
      render();
    } catch (e) {
      showError(e);
    }
  }

  async function connect() {
    epoch += 1;
    connected = false;
    try {
      await invoke("connect", { epoch });
      return true;
    } catch (e) {
      $("conn").textContent = STATES.none;
      showError(e);
      return false;
    }
  }

  // ---- API contract version: a window that blocks when it does not match. It disappears when the recheck matches ----
  function showApiBlock() {
    if (!blocked || $("settings").open) return;
    $("api-block-text").textContent = Airis.apiBlockText(blocked);
    if (!$("api-block").open) $("api-block").showModal();
  }

  function hideApiBlock() {
    blocked = null;
    if ($("api-block").open) $("api-block").close();
  }

  $("api-block").addEventListener("cancel", (e) => e.preventDefault()); // Esc does not close it either
  $("api-block-retry").addEventListener("click", () => connect());
  // Esc is blocked here, and a modal dialog also blocks the title bar's buttons, so this is the way to close the window.
  $("api-block-close").addEventListener("click", () => invoke("window_close").catch(showError));
  $("api-block-settings").addEventListener("click", () => {
    $("api-block").close();
    openSettings();
  });
  // If the settings window is closed while the server still does not match, the blocking window is shown again.
  $("settings").addEventListener("close", showApiBlock);

  function onRelay({ payload }) {
    if (payload.epoch !== epoch) return;
    if (payload.state) {
      connected = payload.state === "connected";
      $("conn").textContent = STATES[payload.state];
      if (payload.state === "mismatch") {
        blocked = payload;
        showApiBlock();
        return;
      }
      if (connected) {
        hideApiBlock();
        showError("");
        store.forgetWork();
        if (store.open) load(store.open.id);
        refreshList();
        loadModels();
        loadUsageLine();
      } else if (payload.state === "unauthorized") openSettings("The server refused the request. Check the server address.");
      return;
    }
    const ev = payload.event;
    if (ev.type === "reset") {
      store.forgetWork();
      if (store.open) load(store.open.id);
      refreshList();
      return;
    }
    store.apply(ev);
    if (ev.type === "done") {
      loadUsageLine();
      AirisDocs.refresh(); // an agent may have edited the vault during the turn
    }
    // Text fragments and work items redraw only part of the screen.
    if (ev.type === "text" || ev.type === "work") {
      if (store.open && store.open.id === ev.id) renderChat();
    } else render();
  }

  // ---- Attachments ----
  function basename(path) {
    return String(path).split(/[\\/]/).pop() || "File";
  }

  function renderFiles() {
    const box = $("files");
    box.replaceChildren();
    box.hidden = files.length === 0;
    renderSend();
    for (const f of files) {
      const chip = el("div", "file-chip" + (f.error ? " bad" : ""));
      if (f.url) {
        const img = el("img", "thumb");
        img.src = f.url;
        img.alt = "";
        chip.append(img);
      } else {
        chip.append(el("span", "ext-tile", Airis.attachmentExtension(f.name)));
      }
      const meta = el("span", "meta");
      meta.append(el("span", "fname", f.name));
      if (f.error) meta.append(el("span", "fstate bad", f.error));
      else if (f.uploading) meta.append(el("span", "fstate", "Uploading…"));
      else meta.append(el("span", "fsize", Airis.formatBytes(f.size)));
      const x = el("button", "x", "✕");
      x.type = "button";
      x.setAttribute("aria-label", `Remove ${f.name}`);
      x.addEventListener("click", () => removeFile(f));
      chip.append(meta, x);
      box.append(chip);
    }
  }

  function removeFile(f) {
    const i = files.indexOf(f);
    if (i >= 0) files.splice(i, 1);
    if (f.url) URL.revokeObjectURL(f.url);
    renderFiles();
  }

  function applyResult(item, result) {
    item.uploading = false;
    if (result.error) {
      item.error = result.error;
      return;
    }
    item.id = result.id || null;
    item.name = result.name || item.name;
    item.size = result.size || item.size;
    if (!item.id) item.error = "Couldn't upload.";
  }

  // Uploads files that come in through the file picker or drag-and-drop. The chip shows the status while it uploads.
  function reserve(count) {
    const problem = Airis.attachmentProblem(files.length + count, []);
    if (problem) showError(problem);
    return !problem;
  }

  async function addFromPicker(list) {
    const picked = [...list];
    if (!picked.length || !reserve(picked.length)) return;
    showError("");
    const jobs = picked.map((file) => {
      const item = { name: file.name, size: file.size, id: null, error: null, uploading: true, url: null };
      if (file.size > Airis.MAX_ATTACHMENT_BYTES) {
        item.uploading = false;
        item.error = "Each file must be 20 MB or smaller.";
      } else if (Airis.attachmentKind(file.name) === "image") {
        item.url = URL.createObjectURL(file);
      }
      files.push(item);
      return { item, file };
    });
    renderFiles();
    for (const { item, file } of jobs) {
      if (!item.uploading) continue;
      try {
        const bytes = new Uint8Array(await file.arrayBuffer());
        const result = await invoke("upload_bytes", bytes, { headers: { "x-file-name": encodeURIComponent(file.name) } });
        applyResult(item, result);
      } catch (e) {
        item.uploading = false;
        item.error = String(e);
      }
      renderFiles();
    }
  }

  // The webview's own menu (Back, Refresh, Print...) does not belong in the app. Fields keep the native edit menu.
  // Selected text gets the app's own menu (Copy, Add to chat); an empty area shows no menu. The app's own menus
  // call preventDefault themselves before this runs, so those are left alone.
  document.addEventListener("contextmenu", (e) => {
    if (e.defaultPrevented) return;
    const at = e.target;
    const typing = at.closest && at.closest("textarea, input:not([type=file]):not([type=checkbox]):not([type=radio])");
    if (typing) return;
    e.preventDefault();
    const selection = window.getSelection();
    const onSelection = selection && !selection.isCollapsed && selection.containsNode(at, true) && at !== document.body;
    if (onSelection && selection.toString().trim()) openSelectionMenu(e.clientX, e.clientY);
  });

  // The menu of selected text outside a field. Copy puts the text on the clipboard; Add to chat quotes it into the composer.
  function openSelectionMenu(x, y) {
    const text = window.getSelection().toString();
    openMenu(x, y, [
      { label: "Copy", run: () => copyText(text) },
      { label: "Add to chat", run: () => addSelectionToChat() },
    ], null);
  }

  function copyText(text) {
    Promise.resolve()
      .then(() => navigator.clipboard.writeText(text))
      .catch(() => showError("Couldn't copy the text."));
  }

  // Quotes the current selection into the composer of the current conversation (or the new chat). A selection in a finished
  // reply is highlighted like the quote bar's "Add to chat"; a selection in a document carries the document's title; any
  // other selection (a user message, the side chat) is quoted as it is.
  function addSelectionToChat() {
    const reply = selectionQuote();
    if (reply) return addQuote(reply);
    const sel = window.getSelection();
    const quote = sel.toString().trim();
    if (!quote) return;
    const at = sel.anchorNode;
    const node = at && (at.nodeType === Node.ELEMENT_NODE ? at : at.parentElement);
    const note = node && node.closest("#docs-note");
    const title = note && note.querySelector(".docs-title") ? note.querySelector(".docs-title").textContent : "";
    Airis.quoteAdd(quotes, { quote, source: title });
    renderQuotes();
    paintAll();
    if (note) AirisDocs.confirm("Added to chat");
  }
  // Reload and print are webview shortcuts as well; a reload would drop drafts.
  document.addEventListener("keydown", (e) => {
    if (e.key === "F5" || ((e.ctrlKey || e.metaKey) && (e.code === "KeyR" || e.code === "KeyP"))) e.preventDefault();
  });

  // Ctrl+V of an image or a copied file attaches it. Text wins when the clipboard holds both (Office copies add a picture).
  document.addEventListener("paste", (e) => {
    const data = e.clipboardData;
    const pasted = data ? [...data.files] : [];
    if (!pasted.length || data.types.includes("text/plain")) return;
    const field = e.target.closest ? e.target.closest("input, textarea") : null;
    // In the Docs tab nothing is attached, so the paste is left alone
    if (mainTab !== "chat" || usageOpen || $("composer").offsetParent === null || document.querySelector("dialog[open]")) return;
    if (field && field !== $("input")) return;
    e.preventDefault();
    addFromPicker(pasted);
  });

  // Files dropped on the window attach to the conversation only; in the Docs tab they are ignored.
  async function addPaths(paths) {
    if (mainTab !== "chat" || usageOpen || !paths.length || !reserve(paths.length)) return;
    showError("");
    const items = paths.map((p) => ({ name: basename(p), size: 0, id: null, error: null, uploading: true, url: null }));
    files.push(...items);
    renderFiles();
    try {
      const results = await invoke("upload_paths", { paths });
      items.forEach((item, i) => applyResult(item, results[i] || { error: "Couldn't upload." }));
    } catch (e) {
      for (const item of items) {
        item.uploading = false;
        item.error = String(e);
      }
    }
    renderFiles();
  }

  // Received attachments: images open in the large view; the rest are saved to the save folder, and only safe ones are opened.
  async function quicklookServer(a, origin) {
    showError("");
    try {
      const bytes = await invoke("attachment_bytes", { id: a.id });
      const ext = Airis.attachmentKind(a.name) === "image" ? (a.name.split(".").pop() || "").toLowerCase() : "";
      const url = URL.createObjectURL(new Blob([bytes], { type: MIME[ext] || "" }));
      showQuicklook({ name: a.name, url, owned: true, id: a.id, origin });
    } catch (e) {
      showError(String(e));
    }
  }

  const frame = $("quicklook-frame");
  const picture = $("quicklook-img");
  const dialog = $("quicklook");
  const Z = window.AirisZoom;
  let position, fitting, drag;
  const viewport = () => ({ w: frame.clientWidth, h: frame.clientHeight });
  const dimensions = () => ({ w: picture.naturalWidth, h: picture.naturalHeight });
  function paintQuicklook() {
    if (!position || !picture.naturalWidth || !dialog.open) return;
    const view = viewport(), image = dimensions();
    position = fitting ? { scale: Z.fitScale(view, image), x: 0, y: 0 } : Z.constrain(view, image, position);
    picture.style.transform = `translate(${position.x}px, ${position.y}px) scale(${position.scale})`;
    $("quicklook-fit").textContent = fitting ? "100%" : "Fit";
  }
  function zoomQuicklook(factor, anchor) {
    if (!position) return;
    fitting = false;
    position = Z.zoom(viewport(), dimensions(), position, position.scale * factor, anchor);
    paintQuicklook();
  }
  function showQuicklook({ name, url, owned, id, origin }) {
    if (quick && quick.owned) URL.revokeObjectURL(quick.url);
    quick = { name, url, owned, id, origin: origin || document.activeElement };
    position = null;
    fitting = true;
    drag = null;
    picture.style.transform = "scale(0)";
    $("quicklook-title").textContent = name;
    $("quicklook-save").hidden = !id;
    if (!dialog.open) {
      $("quicklook-backdrop").hidden = false;
      $("app").inert = true;
      $("tabs").inert = true;
      dialog.show();
      $("quicklook-close").focus();
    }
    picture.src = url;
    if (picture.complete && picture.naturalWidth) resetQuicklook();
  }
  window.AirisQuicklook = showQuicklook;
  function resetQuicklook() {
    position = { scale: 1, x: 0, y: 0 };
    paintQuicklook();
  }
  picture.addEventListener("load", resetQuicklook);
  new ResizeObserver(paintQuicklook).observe(frame);
  $("quicklook-in").addEventListener("click", () => zoomQuicklook(1.25));
  $("quicklook-out").addEventListener("click", () => zoomQuicklook(0.8));
  $("quicklook-fit").addEventListener("click", () => {
    fitting = !fitting;
    resetQuicklook();
  });
  frame.addEventListener("wheel", (e) => {
    e.preventDefault();
    const rect = frame.getBoundingClientRect();
    const delta = e.deltaY * (e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? rect.height : 1);
    zoomQuicklook(Math.exp(-delta * 0.002), { x: e.clientX - rect.left - rect.width / 2, y: e.clientY - rect.top - rect.height / 2 });
  }, { passive: false });
  frame.addEventListener("pointerdown", (e) => {
    if (!position || e.button !== 0) return;
    frame.setPointerCapture(e.pointerId);
    drag = { id: e.pointerId, x: e.clientX, y: e.clientY };
  });
  frame.addEventListener("pointermove", (e) => {
    if (!drag || drag.id !== e.pointerId) return;
    position.x += e.clientX - drag.x;
    position.y += e.clientY - drag.y;
    drag.x = e.clientX;
    drag.y = e.clientY;
    paintQuicklook();
  });
  frame.addEventListener("lostpointercapture", () => { drag = null; });
  $("quicklook-backdrop").addEventListener("click", () => dialog.close());
  document.addEventListener("keydown", (e) => {
    if (!dialog.open || e.key !== "Escape") return;
    e.preventDefault();
    e.stopImmediatePropagation();
    dialog.close();
  }, true);
  dialog.addEventListener("close", () => {
    $("quicklook-backdrop").hidden = true;
    $("app").inert = false;
    $("tabs").inert = false;
    picture.removeAttribute("src");
    if (quick && quick.owned) URL.revokeObjectURL(quick.url);
    if (quick && quick.origin && quick.origin.isConnected) quick.origin.focus();
    quick = null;
    position = null;
    drag = null;
  });
  $("quicklook-close").addEventListener("click", () => dialog.close());
  $("quicklook-save").addEventListener("click", async () => {
    if (!quick || !quick.id) return;
    try {
      const saved = await invoke("save_attachment", { id: quick.id, name: quick.name });
      showNotice(`Saved: ${basename(saved.path)}`, saved.path, saved.openable);
    } catch (e) {
      showError(String(e));
    }
  });

  async function saveAndOpen(a) {
    showError("");
    try {
      const saved = await invoke("save_attachment", { id: a.id, name: a.name });
      if (saved.openable) {
        await invoke("open_saved", { path: saved.path, reveal: false });
        showNotice(`Downloaded and opened: ${basename(saved.path)}`, saved.path, true);
      } else {
        showNotice("Downloaded. The app does not open this kind of file.", saved.path, false);
      }
    } catch (e) {
      showError(String(e));
    }
  }

  $("notice-close").addEventListener("click", () => ($("notice").hidden = true));
  $("notice-open").addEventListener("click", () => {
    if (noticePath) invoke("open_saved", { path: noticePath, reveal: false }).catch((e) => showError(String(e)));
  });
  $("notice-reveal").addEventListener("click", () => {
    if (noticePath) invoke("open_saved", { path: noticePath, reveal: true }).catch((e) => showError(String(e)));
  });

  $("attach").addEventListener("click", () => $("file-input").click());
  $("file-input").addEventListener("change", (e) => addFromPicker(e.target.files).finally(() => (e.target.value = "")));
  listen("drop-state", ({ payload }) => {
    $("composer").classList.toggle("dropping", !!payload);
    $("drop-hint").hidden = !payload;
  });
  listen("files-dropped", ({ payload }) => addPaths(payload));

  // ---- Input ----
  function grow() {
    const input = $("input");
    input.style.height = "auto";
    input.style.height = Math.min(input.scrollHeight, 200) + "px";
  }
  $("input").addEventListener("input", () => {
    grow();
    renderSend();
  });
  $("input").addEventListener("keydown", (e) => {
    if (e.isComposing || e.keyCode === 229) return;
    renderSlash();
    if (!$("slash-menu").hidden && !e.ctrlKey && !e.metaKey && !e.altKey && !e.shiftKey) {
      const matches = Airis.slashMatches($("input").value, canCompact(), files.length);
      if (e.key === "Escape") {
        slashDismissed = true;
        renderSlash();
        e.preventDefault();
        e.stopPropagation();
        return;
      }
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        slashIndex = (slashIndex + (e.key === "ArrowDown" ? 1 : -1) + matches.length) % matches.length;
        renderSlash();
        e.preventDefault();
        return;
      }
      if (e.key === "Enter" || e.key === "Tab") {
        e.preventDefault();
        completeSlash(matches[slashIndex]);
        return;
      }
    }
    if (Airis.isSendKey(e)) {
      e.preventDefault();
      submit({ ctrlKey: e.ctrlKey, metaKey: e.metaKey });
    }
  });
  $("send").addEventListener("click", () => {
    const c = current();
    if (c && store.isRunning(c.id) && !hasComposerContent()) stop();
    else submit();
  });
  $("stop").addEventListener("click", () => stop());
  $("new-chat").addEventListener("click", newChat);
  $("side-new").addEventListener("click", () => {
    const id = sideConv();
    if (!id) return showError("Start a conversation first.");
    openSide();
    side.newTab(id);
    renderSide();
    $("side-input").focus();
  });
  $("side-close").addEventListener("click", () => {
    sideOpen = false;
    renderSide();
  });
  $("side-input").addEventListener("keydown", (e) => {
    if (!Airis.isSendKey(e)) return;
    e.preventDefault();
    const text = $("side-input").value.trim();
    if (!text) return;
    $("side-input").value = "";
    askSide(text);
  });
  $("side-split").addEventListener("pointerdown", (e) => {
    e.preventDefault();
    const move = (ev) => applySideWidth(innerWidth - ev.clientX);
    const up = () => {
      document.removeEventListener("pointermove", move);
      document.removeEventListener("pointerup", up);
      try {
        localStorage.setItem(SIDE_KEY, String(parseInt($("side").style.width, 10)));
      } catch (err) {
        // Even if saving fails, the width is kept for the rest of this run.
      }
    };
    document.addEventListener("pointermove", move);
    document.addEventListener("pointerup", up);
  });
  window.addEventListener("resize", () => {
    if (!$("side").hidden) applySideWidth(sideWidth());
  });
  if (mac) $("new-kbd").textContent = "⌘ N";

  $("ctx-meter").addEventListener("click", toggleContext);
  $("chat-more").addEventListener("click", (e) => {
    const c = current();
    if (c) toggleMenu(e.currentTarget, chatItems(c));
  });
  $("agents-line").addEventListener("click", openAgents);
  $("agents-close").addEventListener("click", () => $("agents-dialog").close());
  $("agents-dialog").addEventListener("close", () => {
    clearInterval(agentsTimer);
    agentsTimer = null;
    closeAgentDetail(false);
  });
  // Esc with a detail open closes only the detail.
  $("agents-dialog").addEventListener("cancel", (e) => {
    if (agentPicked == null) return;
    e.preventDefault();
    closeAgentDetail(true);
  });
  $("agent-detail-close").addEventListener("click", () => closeAgentDetail(true));
  $("context-compact").addEventListener("click", () => {
    const c = current();
    closeContext();
    if (c) compact(c.id);
  });
  $("usage-line").addEventListener("click", () => openUsage());

  document.addEventListener("keydown", (e) => {
    if (e.isComposing || e.keyCode === 229) return;
    if (e.key === "Escape" && !quoteBar.hidden) {
      hideQuoteBar(); // Esc closes the quote bar first; it does not stop a running reply
      return;
    }
    if (e.key === "Escape" && !$("menu").hidden) {
      closeMenu();
      return;
    }
    const mod = mac ? e.metaKey : e.ctrlKey;
    // Even with a Hangul keyboard layout, look at the key position (code) rather than the character.
    // Chat keys: in the Docs tab, stopping a reply and the docs pane toggle are ignored (the running reply is not stopped by accident).
    if (mod && e.code === "KeyN") {
      e.preventDefault();
      if (!dialogOpen()) newChat(); // brings the Chat tab back
    } else if (mod && e.code === "Period") {
      e.preventDefault();
      if (!dialogOpen() && mainTab === "chat") stop();
    } else if (mod && e.code === "Backslash") {
      e.preventDefault();
      if (!usageOpen && !dialogOpen() && mainTab === "chat") AirisDocs.toggle();
    } else if (e.key === "Escape" && !dialogOpen()) {
      if (!$("engine-menu").hidden) closePicker(true);
      else if (!$("context-pop").hidden) closeContext(true);
      else if (AirisDocs.leavePicker()) {
        // Esc returns from the tree picker to the open doc; the pane stays open
      } else if (mainTab === "chat") stop();
    }
  });

  // ---- Quotes: listeners ----
  quoteBar.addEventListener("mousedown", (e) => e.preventDefault()); // a press on the bar keeps the selection
  $("quote-add").addEventListener("click", () => {
    const q = quoteSel;
    hideQuoteBar();
    window.getSelection().removeAllRanges();
    if (q) addQuote(q);
  });
  $("quote-ask").addEventListener("click", () => {
    const q = quoteSel;
    hideQuoteBar();
    window.getSelection().removeAllRanges();
    if (q) askInSide(q.quote);
  });
  // The bar appears when a selection ends (mouse or keyboard) and goes when the selection is no longer quotable.
  document.addEventListener("mouseup", (e) => {
    if (!e.target.closest || !e.target.closest("#quote-bar, #quote-box")) showQuoteBar();
  });
  document.addEventListener("keyup", () => showQuoteBar());
  document.addEventListener("selectionchange", () => {
    if (!quoteBar.hidden && !selectionQuote()) hideQuoteBar();
  });
  $("scroll").addEventListener("scroll", hideQuoteBar);
  window.addEventListener("resize", hideQuoteBar);
  // A press outside the comment box saves what was typed. Chips and markers open their own box.
  document.addEventListener("pointerdown", (e) => {
    if (quoteOpen !== null && !(e.target.closest && e.target.closest("#quote-box, .quote-marker, .quote-chip"))) closeQuoteBox(true);
  });
  $("entries").addEventListener("click", (e) => {
    const marker = e.target.closest(".quote-marker");
    if (marker) openQuoteBox(Number(marker.dataset.id), marker);
  });
  $("entries").addEventListener("keydown", (e) => {
    const marker = e.target.closest && e.target.closest(".quote-marker");
    if (marker && (e.key === "Enter" || e.key === " ")) {
      e.preventDefault();
      openQuoteBox(Number(marker.dataset.id), marker);
    }
  });
  $("quote-input").addEventListener("input", () => autoSize($("quote-input")));
  $("quote-input").addEventListener("keydown", (e) => {
    if (Airis.isSendKey(e)) {
      e.preventDefault();
      closeQuoteBox(true);
      $("input").focus();
    } else if (e.key === "Escape") {
      e.preventDefault();
      e.stopPropagation(); // Esc closes the box only; it does not stop a running reply
      closeQuoteBox(false);
      $("input").focus();
    }
  });
  $("quote-save").addEventListener("click", () => {
    closeQuoteBox(true);
    $("input").focus();
  });
  $("quote-cancel").addEventListener("click", () => {
    closeQuoteBox(false);
    $("input").focus();
  });
  $("quote-delete").addEventListener("click", () => {
    if (quoteOpen !== null) removeQuote(quoteOpen);
    $("input").focus();
  });

  // ---- Model picker ----
  // The engine column only changes the list. Pressing a model or effort applies it immediately; the engine changes only when a model is picked.
  function currentSel() {
    const c = current();
    return c ? { engine: c.engine, model: c.model || "", effort: c.effort || "" } : { ...draft };
  }

  function renderPicker() {
    const cur = currentSel();
    const same = tab === cur.engine; // only show the current value when the engine being viewed is the current engine
    const c = Airis.choices(catalog, tab, same ? cur.model : "", same ? cur.effort : "");
    for (const b of $("engine-menu").querySelectorAll("[data-engine]")) {
      b.setAttribute("aria-pressed", String(b.dataset.engine === tab));
    }
    const list = catalog[tab] || [];
    $("model-list").replaceChildren(...c.models.map((m) => {
      const on = same && m.value === c.model;
      const supports = (list.find((x) => x.id === m.value) || {}).efforts || [];
      const effort = same && supports.includes(cur.effort) ? cur.effort : "";
      const b = el("button", "item model" + (on ? " on" : ""));
      b.type = "button";
      b.setAttribute("aria-pressed", String(on));
      const text = el("span", "mtext", "");
      text.append(el("span", "mname", m.label));
      if (m.description) text.append(el("span", "mdesc", m.description));
      b.append(text, el("span", "tick", on ? "✓" : ""));
      b.addEventListener("click", () => applyPick({ engine: tab, model: m.value, effort }));
      return b;
    }));
    $("effort-list").replaceChildren(...c.efforts.map((e) => {
      const on = same && e.value === c.effort;
      const b = el("button", "item" + (on ? " on" : ""), e.label);
      b.type = "button";
      b.disabled = !same;
      b.setAttribute("aria-pressed", String(on));
      b.addEventListener("click", () => applyPick({ engine: cur.engine, model: cur.model, effort: e.value }));
      return b;
    }));
  }

  function openPicker() {
    showError("");
    closeContext();
    tab = currentSel().engine;
    renderPicker();
    $("engine-menu").hidden = false;
    $("engine-chip").setAttribute("aria-expanded", "true");
    // The list is redrawn when it arrives, so focus is placed after it is received.
    loadModels().then(() => {
      if ($("engine-menu").hidden) return;
      const first = $("engine-menu").querySelector(".model.on") || $("engine-menu").querySelector(".model");
      if (first) first.focus();
    });
  }

  function closePicker(refocus) {
    if ($("engine-menu").hidden) return;
    $("engine-menu").hidden = true;
    $("engine-chip").setAttribute("aria-expanded", "false");
    if (refocus) $("engine-chip").focus();
  }

  // Stays open after a pick (to keep choosing model and effort). Closes when clicking outside or pressing Esc.
  async function applyPick(next) {
    showError("");
    const cur = currentSel();
    if (next.engine === cur.engine && next.model === cur.model && next.effort === cur.effort) return;
    const c = current();
    if (!c) {
      draft = next;
      renderControls();
      redrawPicker();
      return;
    }
    $("engine-menu").inert = true; // prevents pressing an old option again while this changes
    try {
      const info = await invoke("switch_engine", { id: c.id, engine: next.engine, model: next.model || null, effort: next.effort || null });
      store.forgetMeta(c.id);
      store.putInfo(info);
      render();
    } catch (err) {
      showError(err);
    } finally {
      $("engine-menu").inert = false;
    }
    redrawPicker();
  }

  function redrawPicker() {
    if ($("engine-menu").hidden) return;
    renderPicker();
    const on = $("engine-menu").querySelector(".model.on") || $("engine-menu").querySelector(".model");
    if (on) on.focus();
  }

  async function loadModels() {
    const at = epoch;
    let next;
    try {
      next = await invoke("list_models");
    } catch {
      next = {}; // server with no list: defaults only
    }
    if (at !== epoch) return;
    catalog = next || {};
    if (!$("engine-menu").hidden) renderPicker();
  }

  $("engine-chip").addEventListener("click", () => {
    if ($("engine-menu").hidden) openPicker();
    else closePicker(true);
  });
  $("engine-menu").addEventListener("click", (e) => {
    const seg = e.target.closest("[data-engine]");
    if (!seg) return;
    tab = seg.dataset.engine;
    renderPicker();
  });
  // Moves with the arrow keys and picks with Enter (the button's default action).
  $("engine-menu").addEventListener("keydown", (e) => {
    const step = { ArrowDown: 1, ArrowRight: 1, ArrowUp: -1, ArrowLeft: -1 }[e.key];
    if (!step) return;
    const items = [...$("engine-menu").querySelectorAll("button:not(:disabled)")];
    if (!items.length) return;
    e.preventDefault();
    const at = items.indexOf(document.activeElement);
    const n = items.length;
    items[at < 0 ? (step > 0 ? 0 : n - 1) : (at + step + n) % n].focus();
  });

  // ---- Usage screen ----
  function usageCard(provider) {
    const card = el("article", "usage-card " + provider.engine);
    const head = el("div", "usage-head");
    head.append(el("span", "dot"), el("span", "", USAGE_LABEL[provider.engine] || provider.name));
    if (provider.plan) head.append(el("span", "plan", provider.plan));
    card.append(head);
    if (!provider.ok) {
      card.append(el("div", "bad", provider.error || "Couldn't load usage."));
      return card;
    }
    if (!provider.limits.length) card.append(el("div", "usage-reset", "No limits to show."));
    for (const limit of provider.limits) {
      const row = el("div", "usage-limit");
      const label = el("div", "usage-label");
      label.append(el("span", "", Airis.limitName(limit.name)), el("span", "pct", limit.percent_text));
      const track = el("div", "usage-track");
      const fill = el("div", "usage-fill" + (limit.level === "normal" ? "" : " " + limit.level));
      fill.style.width = limit.percent + "%";
      fill.setAttribute("role", "meter");
      fill.setAttribute("aria-valuemin", "0");
      fill.setAttribute("aria-valuemax", "100");
      fill.setAttribute("aria-valuenow", String(Math.round(limit.percent)));
      track.append(fill);
      row.append(label, track);
      if (limit.resets_at != null) {
        // The time left is drawn now and again while the screen is open (see refreshResets)
        const reset = el("div", "usage-reset", Airis.usageResetText(limit.resets_at, Date.now()));
        reset.dataset.resetsAt = String(limit.resets_at);
        row.append(reset);
      }
      card.append(row);
    }
    return card;
  }

  // The reset lines count down while the usage screen is open. Nothing is asked from the server for it.
  let resetTimer = null;
  function refreshResets() {
    const now = Date.now();
    for (const line of document.querySelectorAll("#usage-body .usage-reset[data-resets-at]")) {
      line.textContent = Airis.usageResetText(Number(line.dataset.resetsAt), now);
    }
  }

  function renderUsage(view) {
    const body = $("usage-body");
    body.replaceChildren();
    if (view.status === "ready") {
      if (!view.providers.length) body.append(el("div", "state", "No usage information."));
      for (const p of view.providers) body.append(usageCard(p));
      return;
    }
    const text = {
      old: "This server has no usage feature. Update the server.",
      offline: "Can't reach the server. Check the connection, then press Refresh.",
      error: "Couldn't load usage.",
    }[view.status];
    body.append(el("div", "state bad", view.message || text));
  }

  async function loadUsage(refresh) {
    const ticket = (usageTicket += 1);
    const body = $("usage-body");
    const button = $("usage-refresh");
    button.disabled = true;
    $("usage-time").textContent = "Loading…";
    if (!body.childElementCount) body.replaceChildren(el("div", "state", "Loading…"));
    try {
      const view = await invoke("usage", { refresh });
      if (ticket !== usageTicket || !usageOpen) return;
      renderUsage(view);
      $("usage-time").textContent = "Checked just now";
    } catch (e) {
      if (ticket !== usageTicket || !usageOpen) return;
      body.replaceChildren(el("div", "state bad", String(e)));
      $("usage-time").textContent = "";
    } finally {
      if (ticket === usageTicket) button.disabled = false;
    }
  }

  function openUsage() {
    showError("");
    usageOpen = true;
    clearInterval(resetTimer);
    resetTimer = setInterval(refreshResets, 15000);
    renderSide();
    closePicker();
    closeMenu();
    $("scroll").hidden = true;
    $("bottom").hidden = true;
    $("usage").hidden = false;
    $("title").textContent = "Usage";
    renderControls();
    loadUsage(false);
  }

  function leaveUsage() {
    if (!usageOpen) return;
    usageOpen = false;
    clearInterval(resetTimer);
    resetTimer = null;
    renderSide();
    usageTicket += 1;
    $("usage").hidden = true;
    $("scroll").hidden = false;
    $("bottom").hidden = false;
    renderControls();
  }

  // The usage screen belongs to Chat: from another tab it brings Chat back and shows the screen (it does not close a screen left open).
  $("open-usage").addEventListener("click", () => {
    if (mainTab !== "chat") {
      setTab("chat");
      if (!usageOpen) openUsage();
      return;
    }
    if (usageOpen) leaveUsage();
    else openUsage();
  });

  // The document pane and the side conversation share the right-hand place. docs.js notifies when the user opens or closes the pane.
  document.addEventListener("docs-change", ({ detail }) => {
    if (detail.open) rightTop = "docs";
    renderSide();
    renderControls();
  });
  $("usage-refresh").addEventListener("click", () => loadUsage(true));
  // Reloads only when the app comes back to the front. It does not ask periodically.
  // Rechecks the API version and the connection every time the app comes back to the front.
  document.addEventListener("visibilitychange", () => {
    // The Agents board asks the relay only while the window is in front.
    if (document.hidden) stopBoard();
    else startBoard();
    AirisDashboard.show(mainTab === "dashboard" && !document.hidden);
    if (document.hidden) return;
    if (hasServer) connect();
    if (usageOpen) loadUsage(false);
    // Asks the server at most once an hour (per spec).
    checkUpdate(false);
  });

  // ---- Auto-update (Windows, macOS): settings screen ----
  const UPDATE_TEXT = {
    none: "You have the latest version.",
    downloading: "Downloading the new version.",
    ready: "The new version is ready. Restart to apply it.",
    manual: "This can't be updated automatically.",
    failed: "Couldn't download the update.",
  };
  function renderUpdate(u) {
    if (!u) return;
    $("update-current").textContent = u.current;
    const text = u.message || UPDATE_TEXT[u.state] || "";
    $("update-text").textContent = text;
    const ready = u.state === "ready";
    const apply = $("update-apply");
    apply.hidden = !ready;
    if (ready) apply.textContent = `Restart to update to ${u.version}`;
    // A dot on the Settings button says there is something to do there.
    $("open-settings").classList.toggle("has-update", ready);
  }
  async function checkUpdate(force) {
    try {
      renderUpdate(await invoke("check_update", { force }));
    } catch {
      // Even if the update check fails, the app keeps working as before.
    }
  }
  listen("update", ({ payload }) => renderUpdate(payload));
  $("update-check").addEventListener("click", () => checkUpdate(true));
  $("update-apply").addEventListener("click", async () => {
    try {
      await invoke("apply_update");
    } catch {
      // The reason for a failure is left in the state's message by the replacement side.
      renderUpdate(await invoke("update_status").catch(() => null));
    }
  });

  // ---- Settings ----
  async function openSettings(message) {
    const s = await invoke("get_settings");
    $("server").value = s.server;
    $("settings-error").textContent = message || "";
    $("settings-error").hidden = !message;
    renderUpdate(await invoke("update_status").catch(() => null));
    if (!$("settings").open) $("settings").showModal();
  }
  $("open-settings").addEventListener("click", () => openSettings());
  $("settings-cancel").addEventListener("click", () => $("settings").close());
  $("settings-form").addEventListener("submit", async (e) => {
    e.preventDefault();
    try {
      await invoke("save_settings", { server: $("server").value });
    } catch (err) {
      $("settings-error").textContent = err;
      $("settings-error").hidden = false;
      return;
    }
    // A new address must be checked again, so the old verdict is discarded.
    blocked = null;
    hasServer = true;
    $("settings").close();
    store.reset();
    AirisDashboard.reset();
    AirisWork.reset();
    resetBoard();
    drafts.clear();
    files = [];
    catalog = {};
    showError("");
    render();
    connect();
    // Also checks for updates right away on the new server (at first setup there was no server for the startup check).
    checkUpdate(true);
  });

  async function start() {
    AirisWork.init(renderMarkdown);
    await listen("relay", onRelay);
    AirisDashboard.init({ confirm: confirmDialog, ready: () => hasServer });
    applyTab(savedTab());
    render();
    renderSide();
    const s = await invoke("get_settings");
    hasServer = !!s.server;
    invoke("update_status").then(renderUpdate, () => {});
    if (s.server) await connect();
    else {
      $("conn").textContent = STATES.none;
      openSettings(s.server ? "" : "Enter the server address.");
    }
    $("input").focus();
  }
  start().catch(showError);
})();

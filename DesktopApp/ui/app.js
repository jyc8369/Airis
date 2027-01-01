"use strict";
(function () {
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const store = Airis.createStore();
  const $ = (id) => document.getElementById(id);
  const ENGINES = { claude: "Claude", codex: "Codex", grok: "Grok" };
  const STATES = {
    connected: "● 연결됨",
    offline: "○ 다시 연결 중…",
    unauthorized: "○ 서버가 거부함",
    mismatch: "○ API 버전 불일치",
    none: "○ 설정 필요",
  };
  const MIME = { png: "image/png", jpg: "image/jpeg", jpeg: "image/jpeg", gif: "image/gif", webp: "image/webp" };
  const NS = "http://www.w3.org/2000/svg";
  const mac = navigator.platform.startsWith("Mac");

  let epoch = 0;
  let connected = false;
  let draft = { engine: "claude", model: "", effort: "" }; // 새 대화의 설정
  const drafts = new Map(); // 대화별 작성 중인 글과 첨부 { text, files }
  let files = []; // 지금 작성 칸의 첨부 { name, size, id, error, uploading, url }
  let catalog = {}; // 엔진별 모델 목록 (/v1/models)
  let tab = "claude"; // 모델 선택 창에서 보고 있는 엔진 (누르기만 해서는 적용되지 않는다)
  let sending = false;
  let usageOpen = false; // 사용량 화면이 떠 있는지
  let docsOpen = false; // 문서 화면이 떠 있는지 (docs.js가 알린다)
  let usageTicket = 0; // 늦게 온 사용량 응답은 버린다
  let usageProviders = null; // 대화 화면 위의 사용량 줄
  let blocked = null; // API 계약 버전이 맞지 않을 때 서버가 보낸 값
  let hasServer = false; // 서버 주소가 정해져 있는지
  let archiveOpen = false; // 아카이브 구역을 펼쳤는지
  let menuOwner = null; // 메뉴를 연 버튼
  let renameId = null;
  let confirmAction = null;
  let agentsTimer = null;
  let quick = null; // 큰 보기 { owned, url, savable, id, name }
  let noticePath = null;
  let noticeTimer = null;
  let slashItems = []; // 입력창 "/" 목록에 보이는 명령
  let slashIndex = 0;
  const side = Airis.createSide(); // 곁대화 탭 (메모리만)
  let sideOpen = false; // 곁대화 칸을 열었는지
  const SIDE_KEY = "airis.sideWidth";

  function el(tag, cls, text) {
    const node = document.createElement(tag);
    if (cls) node.className = cls;
    if (text !== undefined) node.textContent = text;
    return node;
  }

  function showError(message) {
    $("error").textContent = message || "";
    $("error").hidden = !message;
  }

  function showNotice(text, path, openable) {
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

  // ---- 마크다운: Rust가 만든 나무만 그린다 ----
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
    return out;
  }

  function codeBlock(node) {
    const source = node.c.join("");
    const pre = el("pre");
    const bar = el("div", "bar");
    const copy = el("button", "", "복사");
    copy.type = "button";
    copy.addEventListener("click", () => navigator.clipboard.writeText(source).then(() => (copy.textContent = "복사됨")));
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
    if (bottom) toBottom();
  }

  document.addEventListener("click", (e) => {
    const link = e.target.closest("a");
    if (!link) return;
    e.preventDefault();
    invoke("open_link", { url: link.getAttribute("href") }).catch(showError);
  });
  document.addEventListener("auxclick", (e) => e.target.closest("a") && e.preventDefault());

  // ---- 메뉴 (오른쪽 클릭, ⋯) ----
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
    // 항목은 누르는 즉시 다시 그려질 수 있어 e.target 대신 누른 순간의 경로를 본다.
    if (!e.composedPath().some((n) => n.id === "engine-menu" || n.id === "engine-chip")) closePicker();
    if (!e.target.closest("#context-pop, #ctx-meter")) closeContext();
    if (!e.target.closest("#slash-menu, #input")) closeSlash();
  });
  window.addEventListener("resize", closeMenu);
  $("scroll").addEventListener("scroll", () => closeMenu());

  function conversationItems(c) {
    return [
      { label: "이름 바꾸기", run: () => askRename(c.id) },
      { label: "분기", run: () => fork(c.id, "") },
      { label: c.archived ? "아카이브 해제" : "아카이브", run: () => setArchived(c.id, !c.archived) },
      { separator: true },
      { label: "삭제", danger: true, run: () => askDelete(c.id) },
    ];
  }

  function chatItems(c) {
    const items = [{ label: "이름 바꾸기", run: () => askRename(c.id) }, { label: "분기", run: () => fork(c.id, "") }];
    if (c.engine === "claude") {
      items.push({ label: "컨텍스트 압축", disabled: store.isRunning(c.id), run: () => compact(c.id) });
    }
    items.push(
      { label: c.archived ? "아카이브 해제" : "아카이브", run: () => setArchived(c.id, !c.archived) },
      { separator: true },
      { label: "삭제", danger: true, run: () => askDelete(c.id) },
    );
    return items;
  }

  // ---- 그리기 ----
  const scroll = $("scroll");
  const atBottom = () => scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight < 40;
  const toBottom = () => (scroll.scrollTop = scroll.scrollHeight);

  const drawn = new Map(); // seq -> 요소
  let drawnId = null;

  // 서버가 준 첨부 목록. 글 내용은 textContent로만 넣는다.
  function attachmentList(list) {
    const box = el("div", "msg-files");
    for (const a of list) {
      const card = el("button", "attach-card");
      card.type = "button";
      const meta = el("span", "meta");
      meta.append(el("span", "fname", a.name || "파일"), el("span", "fsize", Airis.formatBytes(a.size || 0)));
      card.append(el("span", "ext-tile", Airis.attachmentExtension(a.name)), meta);
      if (!a.id) {
        card.disabled = true;
        card.title = "이 서버는 파일을 다시 받을 수 없습니다.";
      } else if (Airis.attachmentKind(a.name) === "image") {
        card.title = "크게 보기";
        card.addEventListener("click", () => quicklookServer(a));
      } else {
        card.title = "받아서 열기";
        card.addEventListener("click", () => saveAndOpen(a));
      }
      box.append(card);
    }
    return box;
  }

  function entryNode(entry) {
    const wrap = el("div", "entry");
    if (entry.role === "user") {
      if (entry.text) wrap.append(el("div", "user", entry.text));
      if (entry.attachments && entry.attachments.length) wrap.append(attachmentList(entry.attachments));
      return wrap;
    }
    const body = el("div", "md assistant");
    wrap.append(body);
    renderMarkdown(body, entry.text);
    if (entry.stopped) wrap.append(el("div", "row", "■ 중지됨"));
    if (!entry.ok && !entry.stopped) wrap.append(el("div", "row bad", "✕ " + (entry.error || "작업에 실패했습니다.")));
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
      $("streaming").source = "";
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
      // 서버가 다시 시작하면 같은 번호에 다른 글이 올 수 있다.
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
    const status = open && (open.status || (running && !open.partial ? "준비 중" : null));
    $("status").hidden = !status;
    $("status-text").textContent = status || "";
    $("empty").hidden = !!open && (entries.length > 0 || !!open.partial || open.loading);
    if (bottom) toBottom();
  }

  // 흘러오는 답은 100ms에 한 번만 다시 그린다.
  let streamTimer = null;
  function streamLater() {
    if (streamTimer) return;
    streamTimer = setTimeout(() => {
      streamTimer = null;
      const target = $("streaming");
      const source = store.open ? store.open.partial : "";
      target.hidden = !source;
      if (target.source === source) return;
      target.source = source;
      if (source) renderMarkdown(target, source);
      else {
        target.ticket = (target.ticket || 0) + 1;
        target.replaceChildren();
      }
    }, 100);
  }

  function sessionRow(c, group) {
    const classes = ["session"];
    if (store.open && store.open.id === c.id) classes.push("active");
    if (group === "running") classes.push("running");
    if (c.archived) classes.push("archived");
    const row = el("div", classes.join(" "));
    const title = c.title || "새 대화";
    const openButton = el("button", "open");
    openButton.type = "button";
    openButton.title = ENGINES[c.engine] + " · " + title + (c.state === "interrupted" ? " (중단됨)" : "");
    openButton.append(el("span", "dot " + c.engine), el("span", "name", (c.state === "interrupted" ? "⚠ " : "") + title));
    openButton.addEventListener("click", () => openConversation(c.id));
    const more = el("button", "more", "⋯");
    more.type = "button";
    more.setAttribute("aria-label", "대화 메뉴");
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
      nav.append(el("h2", "", "진행 중"));
      for (const c of running) nav.append(sessionRow(c, "running"));
    }
    if (recent.length) {
      nav.append(el("h2", "", "최근"));
      for (const c of recent) nav.append(sessionRow(c, "recent"));
    }
    if (archived.length) {
      const fold = el("button", "fold");
      fold.type = "button";
      fold.setAttribute("aria-expanded", String(archiveOpen));
      fold.append(el("span", "", archiveOpen ? "⌄" : "›"), el("span", "", "아카이브 · "), el("b", "", String(archived.length)));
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

  // ---- 컨텍스트 표시기 (입력창 아래 파란 막대) ----
  function renderMeter() {
    const c = current();
    const ctx = c && c.context;
    const pct = ctx ? Airis.contextPercent(ctx) : null;
    const meter = $("ctx-meter");
    meter.hidden = usageOpen || docsOpen;
    meter.className = "ctx-meter " + Airis.contextLevel(pct);
    meter.firstElementChild.style.width = (pct || 0).toFixed(1) + "%";
    const tip = pct != null
      ? `컨텍스트 ${Math.round(pct)}% 사용`
      : ctx ? "컨텍스트 사용량 (비율 없음)" : "아직 정보가 없습니다";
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
      body.append(el("div", "ctx-note", "아직 정보가 없습니다."));
      compactButton.hidden = true;
    } else {
      const pct = Airis.contextPercent(ctx);
      const level = Airis.contextLevel(pct);
      const hero = el("div", "ctx-hero");
      const big = el("div", "big");
      if (pct == null) {
        big.append(el("strong", "", ctx.used.toLocaleString("en-US")), el("span", "sub", "토큰 사용 중"));
      } else {
        big.append(el("strong", "", Math.round(pct) + "%"), el("span", "sub", `사용 ${ctx.used.toLocaleString("en-US")} / 전체 ${ctx.window.toLocaleString("en-US")}`));
      }
      hero.append(big);
      if (pct != null) {
        const track = el("div", "ctx-track");
        const fill = el("div", "ctx-fill" + (level === "normal" ? "" : " " + level));
        fill.style.width = pct + "%";
        track.append(fill);
        hero.append(track, el("div", "sub", `남은 토큰 ${Math.max(ctx.window - ctx.used, 0).toLocaleString("en-US")}`));
      } else {
        hero.append(el("div", "ctx-note", "이 엔진은 창 크기를 알려 주지 않아 비율은 없습니다."));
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
      compactButton.title = compactButton.disabled ? "작업이 끝난 뒤에 압축할 수 있습니다." : "";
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
    if (!usageOpen && !docsOpen) $("title").textContent = c ? c.title || "새 대화" : "새 대화";
    $("send").textContent = running ? "■" : "↑";
    $("send").classList.toggle("stop", running);
    $("send").setAttribute("aria-label", running ? "중지" : "보내기");
    $("send").title = running ? "중지 (Esc)" : "보내기 (Enter)";
    const known = (c && store.meta.get(c.id)) || {};
    const modelId = known.model || (c ? c.model : draft.model) || "";
    const effortId = known.effort || (c ? c.effort : draft.effort) || "";
    const shown = Airis.choices(catalog, engine, modelId, effortId);
    const model = modelId ? (shown.models.find((m) => m.value === modelId) || {}).label || modelId : "기본 모델";
    $("engine-dot").className = "dot " + engine;
    $("engine-name").textContent = model;
    $("effort-name").textContent = effortId || "기본";
    $("engine-chip").title = `${ENGINES[engine]} · ${model} · 추론 ${effortId || "기본"}`;
    renderMeter();
    $("chat-more").hidden = !c || usageOpen || docsOpen;
    renderAgentsLine();
    renderUsageLine();
  }

  // ---- 하위 에이전트 줄과 패널 ----
  function renderAgentsLine() {
    const c = current();
    const agents = c && !usageOpen && !docsOpen ? c.agents || [] : [];
    const line = $("agents-line");
    line.hidden = !agents.length;
    if (!agents.length) return;
    const working = Airis.runningAgentCount(c);
    line.classList.toggle("working", working > 0);
    const left = el("span", "l");
    left.append(el("span", "ac-dot"), el("span", "", working > 0 ? `하위 에이전트 ${working}개 작업 중` : `하위 에이전트 ${agents.length}개`));
    line.replaceChildren(left, el("span", "", "›"));
  }

  function renderAgentsDialog() {
    const c = current();
    const body = $("agents-body");
    body.replaceChildren();
    const list = (c && c.agents) || [];
    if (!list.length) {
      body.append(el("div", "state-line", "하위 에이전트가 없습니다."));
      return;
    }
    const now = Date.now();
    for (const a of list) {
      const card = el("div", "agent-card");
      const top = el("div", "top");
      top.append(el("span", "title", a.title || "하위 에이전트"), el("span", "chip " + a.state, Airis.agentStateLabel(a.state)));
      const sub = el("div", "sub", [Airis.agentElapsed(a, now), a.status].filter(Boolean).join(" · "));
      card.append(top, sub);
      body.append(card);
    }
  }

  function openAgents() {
    renderAgentsDialog();
    if (!$("agents-dialog").open) $("agents-dialog").showModal();
    clearInterval(agentsTimer);
    agentsTimer = setInterval(renderAgentsDialog, 1000);
  }

  // ---- 사용량 줄 (대화 화면 위) ----
  const USAGE_LABEL = { claude: "Claude", codex: "Codex", grok: "Grok" };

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
    const show = !usageOpen && !docsOpen && !!usageProviders;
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
    renderControls();
  }

  // ---- 동작 ----
  let created = 0; // 이 화면에서 만든 대화 수

  async function refreshList() {
    const at = epoch;
    const before = created;
    try {
      const list = await invoke("list_conversations");
      if (at !== epoch) return;
      if (before !== created) return refreshList();
      store.setList(list);
      // 끊긴 사이에 다른 기기에서 지운 대화는 닫는다.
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

  // 작성 칸의 글과 첨부를 대화별로 나눠 둔다.
  function switchDraft(toId) {
    drafts.set(store.open ? store.open.id : 0, { text: $("input").value, files });
    const next = drafts.get(toId) || { text: "", files: [] };
    files = next.files;
    $("input").value = next.text;
    grow();
    renderFiles();
    closeSlash();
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

  async function submit() {
    if (sending) return;
    const message = $("input").value;
    const slash = Airis.parseSlash(message);
    if (slash) return runSlash(slash, message);
    if (files.some((f) => f.uploading)) return showError("파일을 다 올린 뒤에 보내 주세요.");
    if (files.some((f) => f.error)) return showError("올리지 못한 파일을 빼고 보내 주세요.");
    if (!message.trim() && !files.length) return;
    sending = true;
    showError("");
    const bucket = files; // 보내는 동안 대화를 바꿔도 이 첨부 목록에서 뺀다
    const sent = files.filter((f) => f.id);
    try {
      let id = store.open && store.open.id;
      if (!id) {
        const info = await invoke("create_conversation", { engine: draft.engine, model: draft.model || null, effort: draft.effort || null });
        created += 1;
        store.putInfo(info);
        id = info.id;
        await load(id);
      }
      await invoke("send_message", { id, message, attachments: sent.map((f) => f.id) });
      for (const f of sent) {
        const i = bucket.indexOf(f);
        if (i >= 0) bucket.splice(i, 1);
        if (f.url) URL.revokeObjectURL(f.url);
      }
      // 보내는 동안 더 쓴 글은 남긴다.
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

  // ---- "/" 명령: /btw 곁질문, /fork 분기 ----
  function closeSlash() {
    $("slash-menu").hidden = true;
    slashItems = [];
  }

  function renderSlash() {
    slashItems = Airis.slashMatches($("input").value);
    if (!slashItems.length) return closeSlash();
    slashIndex = Math.min(slashIndex, slashItems.length - 1);
    $("slash-menu").replaceChildren(
      ...slashItems.map((c, i) => {
        const b = el("button", "slash-item" + (i === slashIndex ? " on" : ""));
        b.type = "button";
        b.setAttribute("role", "option");
        b.setAttribute("aria-selected", i === slashIndex ? "true" : "false");
        b.append(el("span", "slash-name", "/" + c.name), el("span", "slash-label", c.label), el("span", "slash-hint", c.hint));
        b.addEventListener("click", () => pickSlash(c));
        return b;
      }),
    );
    $("slash-menu").hidden = false;
  }

  // 고른 명령은 "/이름 " 으로 넣는다. 내용을 적고 Enter를 누르면 실행된다.
  function pickSlash(c) {
    $("input").value = "/" + c.name + " ";
    grow();
    closeSlash();
    $("input").focus();
  }

  // ---- 곁대화 칸: 오른쪽에 본 대화와 나란히 (탭마다 질문과 답) ----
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

  function renderSide() {
    const show = sideOpen && !usageOpen && !docsOpen;
    $("side").hidden = !show;
    if (!show) return;
    applySideWidth(sideWidth());
    const id = sideConv();
    const tabs = $("side-tabs");
    const list = $("side-list");
    tabs.replaceChildren();
    list.replaceChildren();
    $("side-input").disabled = !id;
    if (!id) {
      list.append(el("p", "side-hint", "대화를 먼저 시작하세요."));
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
      x.setAttribute("aria-label", "곁대화 닫기");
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
    if (!active) list.append(el("p", "side-hint", "새 곁대화를 열거나 아래에 질문을 적으세요."));
    for (const turn of active ? active.turns : []) {
      const answer = el("div", "side-a md");
      list.append(el("div", "side-q", turn.question), answer);
      if (turn.pending) answer.append(el("p", "side-wait", "답을 기다리는 중…"));
      else if (turn.error) answer.append(el("p", "bad", turn.error));
      else renderMarkdown(answer, turn.answer);
    }
    list.scrollTop = list.scrollHeight;
  }

  function openSide() {
    sideOpen = true;
    renderSide();
  }

  // 같은 탭의 앞선 문답을 함께 보내 이어 묻는다. 답이 오기 전에도 칸은 다시 그려진다.
  async function askSide(question) {
    const id = sideConv();
    if (!id) return showError("대화를 먼저 시작하세요.");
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

  // 분기한 뒤 새 대화로 옮겨 간다. 첫 메시지가 있으면 보낸다. 실패하면 false.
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
    if (slash.name === "btw") {
      if (!store.open) return showError("대화를 먼저 시작하세요.");
      $("input").value = "";
      grow();
      closeSlash();
      if (!slash.arg) {
        // "/btw" 만 치면 빈 곁대화를 연다
        openSide();
        side.newTab(store.open.id);
        renderSide();
        return $("side-input").focus();
      }
      return askSide(slash.arg);
    }
    if (!store.open) return showError("대화를 먼저 시작하세요.");
    $("input").value = "";
    grow();
    closeSlash();
    if (!(await fork(store.open.id, slash.arg))) {
      $("input").value = typed;
      grow();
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

  // ---- 이름 바꾸기, 보관, 압축, 삭제 ----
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
      $("rename-error").textContent = "이름을 입력해 주세요.";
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
      showNotice("컨텍스트 압축을 요청했습니다.");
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
    confirmDialog("이 대화를 삭제할까요? 되돌릴 수 없습니다.", "삭제", () => remove(id));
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

  // ---- API 계약 버전: 맞지 않으면 막는 창. 다시 확인이 맞으면 사라진다 ----
  function showApiBlock() {
    if (!blocked || $("settings").open) return;
    $("api-block-text").textContent = Airis.apiBlockText(blocked);
    if (!$("api-block").open) $("api-block").showModal();
  }

  function hideApiBlock() {
    blocked = null;
    if ($("api-block").open) $("api-block").close();
  }

  $("api-block").addEventListener("cancel", (e) => e.preventDefault()); // Esc로도 닫히지 않는다
  $("api-block-retry").addEventListener("click", () => connect());
  $("api-block-settings").addEventListener("click", () => {
    $("api-block").close();
    openSettings();
  });
  // 설정 창을 닫으면 아직 맞지 않는 서버라면 막는 창을 다시 띄운다.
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
        if (store.open) load(store.open.id);
        refreshList();
        loadModels();
        loadUsageLine();
      } else if (payload.state === "unauthorized") openSettings("서버가 요청을 거부했습니다. 서버 주소를 확인해 주세요.");
      return;
    }
    const ev = payload.event;
    if (ev.type === "reset") {
      if (store.open) load(store.open.id);
      refreshList();
      return;
    }
    store.apply(ev);
    if (ev.type === "done") loadUsageLine();
    // 글 조각은 화면 일부만 다시 그린다.
    if (ev.type === "text") {
      if (store.open && store.open.id === ev.id) renderChat();
    } else render();
  }

  // ---- 첨부 ----
  function basename(path) {
    return String(path).split(/[\\/]/).pop() || "파일";
  }

  function renderFiles() {
    const box = $("files");
    box.replaceChildren();
    box.hidden = files.length === 0;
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
      else if (f.uploading) meta.append(el("span", "fstate", "올리는 중…"));
      else meta.append(el("span", "fsize", Airis.formatBytes(f.size)));
      const x = el("button", "x", "✕");
      x.type = "button";
      x.setAttribute("aria-label", `${f.name} 빼기`);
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
    if (!item.id) item.error = "올리지 못했습니다.";
  }

  // 파일 선택 창이나 끌어놓기로 들어온 파일을 올린다. 올리는 동안 칩에 상태가 보인다.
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
        item.error = "파일 하나는 20MB까지만 보낼 수 있습니다.";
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

  async function addPaths(paths) {
    if (usageOpen || !paths.length || !reserve(paths.length)) return;
    showError("");
    const items = paths.map((p) => ({ name: basename(p), size: 0, id: null, error: null, uploading: true, url: null }));
    files.push(...items);
    renderFiles();
    try {
      const results = await invoke("upload_paths", { paths });
      items.forEach((item, i) => applyResult(item, results[i] || { error: "올리지 못했습니다." }));
    } catch (e) {
      for (const item of items) {
        item.uploading = false;
        item.error = String(e);
      }
    }
    renderFiles();
  }

  // 받은 첨부: 이미지는 큰 보기, 나머지는 저장 폴더에 받아 안전한 것만 연다.
  async function quicklookServer(a) {
    showError("");
    try {
      const bytes = await invoke("attachment_bytes", { id: a.id });
      const ext = Airis.attachmentKind(a.name) === "image" ? (a.name.split(".").pop() || "").toLowerCase() : "";
      const url = URL.createObjectURL(new Blob([bytes], { type: MIME[ext] || "" }));
      showQuicklook({ name: a.name, url, owned: true, id: a.id });
    } catch (e) {
      showError(String(e));
    }
  }

  function showQuicklook({ name, url, owned, id }) {
    if (quick && quick.owned) URL.revokeObjectURL(quick.url);
    quick = { name, url, owned, id };
    $("quicklook-title").textContent = name;
    $("quicklook-img").src = url;
    $("quicklook-save").hidden = !id;
    if (!$("quicklook").open) $("quicklook").showModal();
  }

  function closeQuicklook() {
    if ($("quicklook").open) $("quicklook").close();
  }

  $("quicklook").addEventListener("close", () => {
    $("quicklook-img").removeAttribute("src");
    if (quick && quick.owned) URL.revokeObjectURL(quick.url);
    quick = null;
  });
  $("quicklook-close").addEventListener("click", closeQuicklook);
  $("quicklook-save").addEventListener("click", async () => {
    if (!quick || !quick.id) return;
    try {
      const saved = await invoke("save_attachment", { id: quick.id, name: quick.name });
      showNotice(`저장했습니다: ${basename(saved.path)}`, saved.path, saved.openable);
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
        showNotice(`받아서 열었습니다: ${basename(saved.path)}`, saved.path, true);
      } else {
        showNotice("받았습니다. 이 종류의 파일은 앱에서 열지 않습니다.", saved.path, false);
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

  // ---- 입력 ----
  function grow() {
    const input = $("input");
    input.style.height = "auto";
    input.style.height = Math.min(input.scrollHeight, 200) + "px";
  }
  $("input").addEventListener("input", () => {
    grow();
    slashIndex = 0;
    renderSlash();
  });
  $("input").addEventListener("keydown", (e) => {
    const n = slashItems.length;
    if (n && !$("slash-menu").hidden && !e.isComposing && e.keyCode !== 229) {
      if (e.key === "ArrowDown" || e.key === "ArrowUp") {
        e.preventDefault();
        slashIndex = (slashIndex + (e.key === "ArrowDown" ? 1 : n - 1)) % n;
        return renderSlash();
      }
      if (Airis.isSendKey(e)) {
        e.preventDefault();
        return pickSlash(slashItems[slashIndex]);
      }
    }
    if (Airis.isSendKey(e)) {
      e.preventDefault();
      submit();
    }
  });
  $("send").addEventListener("click", () => {
    const c = current();
    if (c && store.isRunning(c.id)) stop();
    else submit();
  });
  $("new-chat").addEventListener("click", newChat);
  $("side-new").addEventListener("click", () => {
    const id = sideConv();
    if (!id) return showError("대화를 먼저 시작하세요.");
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
        // 저장이 안 돼도 너비는 이번 실행 동안 유지된다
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
  });
  $("context-compact").addEventListener("click", () => {
    const c = current();
    closeContext();
    if (c) compact(c.id);
  });
  $("usage-line").addEventListener("click", () => openUsage());

  document.addEventListener("keydown", (e) => {
    if (e.isComposing || e.keyCode === 229) return;
    if (e.key === "Escape" && !$("menu").hidden) {
      closeMenu();
      return;
    }
    if (e.key === "Escape" && !$("slash-menu").hidden) {
      closeSlash();
      return;
    }
    const mod = mac ? e.metaKey : e.ctrlKey;
    // 한글 자판에서도 되도록 글자가 아니라 자리(code)로 본다.
    if (mod && e.code === "KeyN") {
      e.preventDefault();
      if (!dialogOpen()) newChat();
    } else if (mod && e.code === "Period") {
      e.preventDefault();
      if (!dialogOpen()) stop();
    } else if (e.key === "Escape" && !dialogOpen()) {
      if (!$("engine-menu").hidden) closePicker(true);
      else if (!$("context-pop").hidden) closeContext(true);
      else stop();
    }
  });

  // ---- 모델 선택 창 ----
  // 엔진 칸은 목록만 바꾼다. 모델이나 추론을 누르면 바로 적용하고, 엔진은 모델을 고를 때만 바뀐다.
  function currentSel() {
    const c = current();
    return c ? { engine: c.engine, model: c.model || "", effort: c.effort || "" } : { ...draft };
  }

  function renderPicker() {
    const cur = currentSel();
    const same = tab === cur.engine; // 보고 있는 엔진이 지금 엔진일 때만 현재 값을 표시한다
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
    // 목록이 새로 오면 항목을 다시 그리므로, 받은 뒤에 포커스를 둔다.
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

  // 고른 뒤에도 창을 열어 둔다(모델과 추론을 이어서 고른다). 바깥을 누르거나 Esc 로 닫는다.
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
    $("engine-menu").inert = true; // 바뀌는 동안 옛 선택지로 다시 누르지 않게 한다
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
      next = {}; // 목록이 없는 서버: 기본값만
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
  // 방향키로 옮기고, Enter(버튼의 기본 동작)로 고른다.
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

  // ---- 사용량 화면 ----
  function usageCard(provider) {
    const card = el("article", "usage-card " + provider.engine);
    const head = el("div", "usage-head");
    head.append(el("span", "dot"), el("span", "", USAGE_LABEL[provider.engine] || provider.name));
    if (provider.plan) head.append(el("span", "plan", provider.plan));
    card.append(head);
    if (!provider.ok) {
      card.append(el("div", "bad", provider.error || "사용량을 가져오지 못했습니다."));
      return card;
    }
    if (!provider.limits.length) card.append(el("div", "usage-reset", "표시할 한도가 없습니다."));
    for (const limit of provider.limits) {
      const row = el("div", "usage-limit");
      const label = el("div", "usage-label");
      label.append(el("span", "", limit.name), el("span", "pct", limit.percent_text));
      const track = el("div", "usage-track");
      const fill = el("div", "usage-fill" + (limit.level === "normal" ? "" : " " + limit.level));
      fill.style.width = limit.percent + "%";
      fill.setAttribute("role", "meter");
      fill.setAttribute("aria-valuemin", "0");
      fill.setAttribute("aria-valuemax", "100");
      fill.setAttribute("aria-valuenow", String(Math.round(limit.percent)));
      track.append(fill);
      row.append(label, track);
      if (limit.reset) row.append(el("div", "usage-reset", limit.reset));
      card.append(row);
    }
    return card;
  }

  function renderUsage(view) {
    const body = $("usage-body");
    body.replaceChildren();
    if (view.status === "ready") {
      if (!view.providers.length) body.append(el("div", "state", "사용량 정보가 없습니다."));
      for (const p of view.providers) body.append(usageCard(p));
      return;
    }
    const text = {
      old: "이 서버는 사용량 기능이 없습니다. 서버를 업데이트해 주세요.",
      offline: "서버에 연결할 수 없습니다. 연결을 확인한 뒤 새로고침을 눌러 주세요.",
      error: "사용량을 가져오지 못했습니다.",
    }[view.status];
    body.append(el("div", "state bad", view.message || text));
  }

  async function loadUsage(refresh) {
    const ticket = (usageTicket += 1);
    const body = $("usage-body");
    const button = $("usage-refresh");
    button.disabled = true;
    $("usage-time").textContent = "불러오는 중…";
    if (!body.childElementCount) body.replaceChildren(el("div", "state", "불러오는 중…"));
    try {
      const view = await invoke("usage", { refresh });
      if (ticket !== usageTicket || !usageOpen) return;
      renderUsage(view);
      $("usage-time").textContent = "방금 확인";
    } catch (e) {
      if (ticket !== usageTicket || !usageOpen) return;
      body.replaceChildren(el("div", "state bad", String(e)));
      $("usage-time").textContent = "";
    } finally {
      if (ticket === usageTicket) button.disabled = false;
    }
  }

  function openUsage() {
    if (window.AirisDocs && AirisDocs.isOpen()) AirisDocs.close();
    showError("");
    usageOpen = true;
    renderSide();
    closePicker();
    closeMenu();
    $("scroll").hidden = true;
    $("bottom").hidden = true;
    $("usage").hidden = false;
    $("title").textContent = "사용량";
    renderControls();
    loadUsage(false);
  }

  function leaveUsage() {
    if (!usageOpen) return;
    usageOpen = false;
    renderSide();
    usageTicket += 1;
    $("usage").hidden = true;
    $("scroll").hidden = false;
    $("bottom").hidden = false;
    renderControls();
  }

  $("open-usage").addEventListener("click", () => (usageOpen ? leaveUsage() : openUsage()));

  // 문서 화면이 뜨면 대화 화면을 가리고, 닫히면 되돌린다(docs.js가 알린다).
  document.addEventListener("docs-open", () => {
    docsOpen = true;
    renderSide();
    $("scroll").hidden = true;
    $("bottom").hidden = true;
    $("usage").hidden = true;
    renderControls();
    renderUsageLine();
  });
  document.addEventListener("docs-close", () => {
    docsOpen = false;
    renderSide();
    $("scroll").hidden = false;
    $("bottom").hidden = false;
    renderControls();
    renderUsageLine();
  });
  $("usage-refresh").addEventListener("click", () => loadUsage(true));
  // 앱이 다시 앞으로 올 때만 새로 읽는다. 주기적으로 묻지 않는다.
  // 앞으로 돌아올 때마다 API 버전과 연결을 다시 확인한다.
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) return;
    if (hasServer) connect();
    if (usageOpen) loadUsage(false);
    // 1시간에 한 번 이하로만 서버에 묻는다(명세).
    checkUpdate(false);
  });

  // ---- 자동 업데이트 (Windows, macOS): 띠와 설정 화면 ----
  const UPDATE_TEXT = {
    none: "최신 버전을 쓰고 있습니다.",
    downloading: "새 버전을 받는 중입니다.",
    ready: "새 버전을 준비했습니다. 다시 시작하면 바뀝니다.",
    manual: "자동으로 바꿀 수 없습니다.",
    failed: "업데이트를 받지 못했습니다.",
  };
  function renderUpdate(u) {
    if (!u) return;
    $("update-current").textContent = u.current;
    const text = u.message || UPDATE_TEXT[u.state] || "";
    $("update-text").textContent = text;
    const show = u.state === "downloading" || u.state === "ready" || u.state === "manual";
    $("update-band").hidden = !show;
    const apply = $("update-apply");
    apply.hidden = u.state !== "ready";
    if (u.state === "ready") {
      apply.textContent = `새 버전 ${u.version}로 다시 시작`;
      $("update-band-text").textContent = u.message || "";
    } else if (show) {
      $("update-band-text").textContent = u.state === "downloading"
        ? `새 버전 ${u.version} 받는 중`
        : `새 버전 ${u.version}: ${u.message || ""}`;
    }
  }
  async function checkUpdate(force) {
    try {
      renderUpdate(await invoke("check_update", { force }));
    } catch {
      // 업데이트 확인이 실패해도 앱은 그대로 쓴다.
    }
  }
  listen("update", ({ payload }) => renderUpdate(payload));
  $("update-check").addEventListener("click", () => checkUpdate(true));
  $("update-apply").addEventListener("click", async () => {
    try {
      await invoke("apply_update");
    } catch {
      // 실패 이유는 교체 쪽이 상태의 message 로 남긴다.
      renderUpdate(await invoke("update_status").catch(() => null));
    }
  });

  // ---- 설정 ----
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
    // 새 주소는 다시 확인해야 하므로 옛 판정은 버린다.
    blocked = null;
    hasServer = true;
    $("settings").close();
    store.reset();
    drafts.clear();
    files = [];
    catalog = {};
    showError("");
    render();
    connect();
    // 새 서버에서 업데이트도 바로 확인한다(처음 설정할 때 시작 때의 확인은 서버가 없었다).
    checkUpdate(true);
  });

  async function start() {
    await listen("relay", onRelay);
    render();
    const s = await invoke("get_settings");
    hasServer = !!s.server;
    invoke("update_status").then(renderUpdate, () => {});
    if (s.server) await connect();
    else {
      $("conn").textContent = STATES.none;
      openSettings(s.server ? "" : "서버 주소를 입력해 주세요.");
    }
    $("input").focus();
  }
  start().catch(showError);
})();

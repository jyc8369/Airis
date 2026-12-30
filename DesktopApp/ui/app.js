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
  const mac = navigator.platform.startsWith("Mac");

  let epoch = 0;
  let connected = false;
  let draft = { engine: "claude", model: "", effort: "" }; // 새 대화의 설정
  const drafts = new Map(); // 대화별 입력 중인 글
  let catalog = {}; // 엔진별 모델 목록 (/v1/models)
  // 선택 창에서 고르려는 값. 목록이 늦게 와도 잃지 않는다.
  let wanted = { engine: "claude", model: "", effort: "" };
  let sending = false;
  let armed = null; // 삭제를 한 번 누른 대화
  let usageOpen = false; // 사용량 화면이 떠 있는지
  let usageTicket = 0; // 늦게 온 사용량 응답은 버린다
  let blocked = null; // API 계약 버전이 맞지 않을 때 서버가 보낸 값
  let hasServer = false; // 서버 주소가 정해져 있는지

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

  // ---- 그리기 ----
  const scroll = $("scroll");
  const atBottom = () => scroll.scrollHeight - scroll.scrollTop - scroll.clientHeight < 40;
  const toBottom = () => (scroll.scrollTop = scroll.scrollHeight);

  const drawn = new Map(); // seq -> 요소
  let drawnId = null;

  function entryNode(entry) {
    const wrap = el("div", "entry");
    if (entry.role === "user") {
      wrap.append(el("div", "user", entry.text));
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

  function renderSidebar() {
    const { running, recent } = store.grouped();
    const nav = $("sessions");
    nav.replaceChildren();
    for (const [name, list] of [["진행 중", running], ["최근", recent]]) {
      if (!list.length) continue;
      nav.append(el("h2", "", name));
      for (const c of list) {
        const row = el("div", "session");
        if (store.open && store.open.id === c.id) row.classList.add("active");
        if (name === "진행 중") row.classList.add("running");
        const title = c.title || "새 대화";
        const openButton = el("button", "open");
        openButton.type = "button";
        openButton.title = ENGINES[c.engine] + " · " + title + (c.state === "interrupted" ? " (중단됨)" : "");
        openButton.append(el("span", "dot " + c.engine), el("span", "name", (c.state === "interrupted" ? "⚠ " : "") + title));
        openButton.addEventListener("click", () => openConversation(c.id));
        const del = el("button", armed === c.id ? "del armed" : "del", armed === c.id ? "삭제?" : "✕");
        del.type = "button";
        del.setAttribute("aria-label", "대화 삭제");
        del.addEventListener("click", () => remove(c.id));
        row.append(openButton, del);
        nav.append(row);
      }
    }
  }

  function current() {
    return store.open ? store.convs.get(store.open.id) : null;
  }

  function renderControls() {
    const c = current();
    const engine = c ? c.engine : draft.engine;
    const running = !!c && store.isRunning(c.id);
    if (!usageOpen) $("title").textContent = c ? c.title || "새 대화" : "새 대화";
    $("engine-name").textContent = ENGINES[engine];
    $("engine-chip").firstElementChild.className = "dot " + engine;
    $("send").textContent = running ? "■" : "↑";
    $("send").classList.toggle("stop", running);
    $("send").setAttribute("aria-label", running ? "중지" : "보내기");
    $("send").title = running ? "중지 (Esc)" : "보내기 (Enter)";
    const known = (c && store.meta.get(c.id)) || {};
    const model = known.model || (c ? c.model : draft.model) || "기본 모델";
    const effort = known.effort || (c ? c.effort : draft.effort) || "기본";
    const parts = [model, "추론 " + effort];
    if (known.context != null) parts.push("컨텍스트 " + (known.context >= 1000 ? (known.context / 1000).toFixed(1) + "k" : known.context));
    $("meta").textContent = parts.join(" · ");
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

  function switchDraft(toId) {
    drafts.set(store.open ? store.open.id : 0, $("input").value);
    $("input").value = drafts.get(toId) || "";
    grow();
  }

  async function openConversation(id) {
    showError("");
    leaveUsage();
    $("engine-menu").hidden = true;
    switchDraft(id);
    await load(id);
    toBottom();
    $("input").focus();
  }

  function newChat() {
    showError("");
    leaveUsage();
    $("engine-menu").hidden = true;
    switchDraft(0);
    const c = current();
    if (c) draft = { engine: c.engine, model: c.model || "", effort: c.effort || "" };
    store.close();
    render();
    $("input").focus();
  }

  async function submit() {
    const message = $("input").value;
    if (!message.trim() || sending) return;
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
      await invoke("send_message", { id, message });
      // 보내는 동안 더 쓴 글은 남긴다.
      if (store.open && store.open.id === id) {
        const now = $("input").value;
        $("input").value = now.startsWith(message) ? now.slice(message.length) : now;
        grow();
        toBottom();
      } else if (drafts.get(id) === message) drafts.delete(id);
      drafts.delete(0);
      if (!connected) await load(id);
    } catch (e) {
      showError(e);
    } finally {
      sending = false;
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

  let armTimer = null;
  async function remove(id) {
    clearTimeout(armTimer);
    if (armed !== id) {
      armed = id;
      armTimer = setTimeout(() => {
        armed = null;
        renderSidebar();
      }, 3000);
      renderSidebar();
      return;
    }
    armed = null;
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
    // 글 조각은 화면 일부만 다시 그린다.
    if (ev.type === "text") {
      if (store.open && store.open.id === ev.id) renderChat();
    } else render();
  }

  // ---- 입력 ----
  function grow() {
    const input = $("input");
    input.style.height = "auto";
    input.style.height = Math.min(input.scrollHeight, 200) + "px";
  }
  $("input").addEventListener("input", grow);
  $("input").addEventListener("keydown", (e) => {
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
  if (mac) $("new-kbd").textContent = "⌘ N";

  document.addEventListener("keydown", (e) => {
    if (e.isComposing || e.keyCode === 229) return;
    const mod = mac ? e.metaKey : e.ctrlKey;
    // 한글 자판에서도 되도록 글자가 아니라 자리(code)로 본다.
    if (mod && e.code === "KeyN") {
      e.preventDefault();
      if (!$("settings").open) newChat();
    } else if (mod && e.code === "Period") {
      e.preventDefault();
      stop();
    } else if (e.key === "Escape" && !$("settings").open) {
      if (!$("engine-menu").hidden) $("engine-menu").hidden = true;
      else stop();
    }
  });

  // ---- 엔진 선택 ----
  function fill(select, options, value) {
    select.replaceChildren(
      ...options.map((o) => {
        const option = el("option", "", o.label);
        option.value = o.value;
        return option;
      }),
    );
    select.value = value;
  }

  function fillMenu() {
    const c = Airis.choices(catalog, wanted.engine, wanted.model, wanted.effort);
    fill($("model"), c.models, c.model);
    fill($("effort"), c.efforts, c.effort);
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
    if (!$("engine-menu").hidden) fillMenu();
  }

  $("engine-chip").addEventListener("click", () => {
    const menu = $("engine-menu");
    if (menu.hidden) {
      const c = current() || draft;
      wanted = { engine: c.engine, model: c.model || "", effort: c.effort || "" };
      menu.elements.engine.value = wanted.engine;
      fillMenu();
      loadModels();
    }
    menu.hidden = !menu.hidden;
  });
  document.addEventListener("mousedown", (e) => {
    if (!e.target.closest("#engine-menu, #engine-chip")) $("engine-menu").hidden = true;
  });
  $("engine-menu").addEventListener("change", (e) => {
    // 엔진을 바꾸면 모델과 추론은 기본값으로.
    if (e.target.name === "engine") wanted = { engine: e.target.value, model: "", effort: "" };
    else if (e.target.id === "model") wanted = { ...wanted, model: e.target.value, effort: $("effort").value };
    else wanted = { ...wanted, effort: e.target.value };
    fillMenu();
  });
  $("engine-menu").addEventListener("submit", async (e) => {
    e.preventDefault();
    const next = { engine: e.target.elements.engine.value, model: $("model").value, effort: $("effort").value };
    $("engine-menu").hidden = true;
    showError("");
    const c = current();
    if (!c) {
      draft = next;
      renderControls();
      return;
    }
    try {
      const info = await invoke("switch_engine", { id: c.id, engine: next.engine, model: next.model || null, effort: next.effort || null });
      store.forgetMeta(c.id);
      store.putInfo(info);
      render();
    } catch (err) {
      showError(err);
    }
  });

  // ---- 사용량 ----
  const USAGE_LABEL = { claude: "Claude", codex: "Codex", grok: "Grok" };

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
    showError("");
    usageOpen = true;
    $("engine-menu").hidden = true;
    $("scroll").hidden = true;
    $("bottom").hidden = true;
    $("usage").hidden = false;
    $("title").textContent = "사용량";
    loadUsage(false);
  }

  function leaveUsage() {
    if (!usageOpen) return;
    usageOpen = false;
    usageTicket += 1;
    $("usage").hidden = true;
    $("scroll").hidden = false;
    $("bottom").hidden = false;
    renderControls();
  }

  $("open-usage").addEventListener("click", () => (usageOpen ? leaveUsage() : openUsage()));
  $("usage-refresh").addEventListener("click", () => loadUsage(true));
  // 앱이 다시 앞으로 올 때만 새로 읽는다. 주기적으로 묻지 않는다.
  // 앞으로 돌아올 때마다 API 버전과 연결을 다시 확인한다.
  document.addEventListener("visibilitychange", () => {
    if (document.hidden) return;
    if (hasServer) connect();
    if (usageOpen) loadUsage(false);
  });

  // ---- 설정 ----
  async function openSettings(message) {
    const s = await invoke("get_settings");
    $("server").value = s.server;
    $("settings-error").textContent = message || "";
    $("settings-error").hidden = !message;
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
    catalog = {};
    showError("");
    render();
    connect();
  });

  async function start() {
    await listen("relay", onRelay);
    render();
    const s = await invoke("get_settings");
    hasServer = !!s.server;
    if (s.server) await connect();
    else {
      $("conn").textContent = STATES.none;
      openSettings(s.server ? "" : "서버 주소를 입력해 주세요.");
    }
    $("input").focus();
  }
  start().catch(showError);
})();

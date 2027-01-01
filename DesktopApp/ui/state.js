// 화면 상태. DOM을 만지지 않으므로 node로 시험한다.
(function (root) {
  "use strict";

  function createStore() {
    const convs = new Map();
    const deleted = new Set();
    const meta = new Map(); // id -> 마지막 작업에서 확인한 model, effort, context
    let open = null; // { id, loading, buffer, entries, partial, status, cursor }

    function putInfo(info) {
      if (deleted.has(info.id)) return;
      const old = convs.get(info.id);
      // 늦게 도착한 옛 목록이 새 정보를 덮지 않는다.
      if (!old || info.updated >= old.updated) convs.set(info.id, info);
    }

    function setList(list) {
      const ids = new Set(list.map((i) => i.id));
      for (const id of convs.keys()) if (!ids.has(id)) convs.delete(id);
      for (const info of list) convs.set(info.id, info);
      for (const id of deleted) convs.delete(id);
    }

    // 열린 대화를 (다시) 읽기 시작한다. 읽는 동안의 알림은 모아 둔다.
    function beginLoad(id) {
      if (!open || open.id !== id) {
        open = { id, entries: [], partial: "", status: null, cursor: 0 };
      }
      open.loading = true;
      open.buffer = [];
      return open.buffer; // 이 읽기의 표
    }

    function finishLoad(ticket, snapshot) {
      if (!open || open.buffer !== ticket) return false; // 더 새로운 읽기가 있다
      const buffered = open.buffer;
      open.loading = false;
      open.buffer = null;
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

    function apply(ev) {
      if (ev.type === "changed") putInfo(ev.info);
      else if (ev.type === "deleted") {
        deleted.add(ev.id);
        convs.delete(ev.id);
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
      get open() { return open; },
      close() { open = null; },
      reset() { convs.clear(); deleted.clear(); meta.clear(); open = null; },
      // 설정을 바꾸면 다음 작업 때까지 옛 확인값을 보이지 않는다.
      forgetMeta(id) { meta.delete(id); },
      isRunning(id) {
        const c = convs.get(id);
        return !!c && (c.state === "running" || c.state === "queued");
      },
      // 보관한 대화는 아카이브 구역에만 보인다. 진행 중인 것은 보관해도 진행 중 구역에 남긴다.
      grouped() {
        const all = [...convs.values()].sort((a, b) => b.updated - a.updated || b.id - a.id);
        const busy = (c) => c.state === "running" || c.state === "queued";
        return {
          running: all.filter(busy),
          recent: all.filter((c) => !busy(c) && !c.archived),
          archived: all.filter((c) => !busy(c) && c.archived),
        };
      },
    };
  }

  // 한글 조합 중의 Enter는 글자를 확정할 뿐 보내지 않는다.
  // isComposing이 거짓이어도 keyCode 229면 입력기가 쓴 키다.
  function isSendKey(e) {
    return e.key === "Enter" && !e.shiftKey && !e.isComposing && e.keyCode !== 229;
  }

  // 모델과 추론 선택지. 첫 칸은 늘 기본값(아무것도 보내지 않음)이고,
  // 목록에 없는 값은 고르지 않은 것으로 본다. 추론 수준은 고른 모델을 따른다.
  function choices(catalog, engine, model, effort) {
    const list = catalog && Array.isArray(catalog[engine]) ? catalog[engine] : [];
    const picked = list.find((m) => m.id === model);
    const efforts = (picked && picked.efforts) || [];
    const base = { value: "", label: "기본값" };
    return {
      models: [base, ...list.map((m) => ({ value: m.id, label: m.label || m.id, description: m.description || "" }))],
      efforts: [base, ...efforts.map((e) => ({ value: e, label: e }))],
      model: picked ? picked.id : "",
      effort: efforts.includes(effort) ? effort : "",
    };
  }

  // API 계약 버전이 맞지 않을 때 보일 말. info는 서버가 보낸 값이다(server는 없으면 null).
  function apiBlockText(info) {
    const server = info.server || "알 수 없음";
    const hint = {
      server_older: "서버를 업데이트해 주세요.",
      app_older: "앱을 업데이트해 주세요.",
    }[info.side] || (info.server ? "" : "구버전 서버일 수 있습니다.");
    return [
      "앱과 서버의 API 버전이 맞지 않아 이 앱을 사용할 수 없습니다.",
      "",
      `앱 API 버전: ${info.app}`,
      `서버 API 버전: ${server}`,
      "",
      hint,
    ].join("\n").trimEnd();
  }

  // 컨텍스트 사용률: 70% 이상은 주의, 90% 이상은 위험. 창 크기를 모르면 없음(null).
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

  // 컨텍스트 상세에 보일 줄. 서버가 준 값만 넣는다. 없는 값은 줄을 만들지 않는다.
  function contextRows(info, meta) {
    const c = info && info.context;
    if (!c) return [];
    const rows = [];
    const add = (label, value) => { if (value !== undefined && value !== null && value !== "") rows.push([label, value]); };
    add("사용 토큰", fmtNumber(c.used));
    if (c.window) {
      add("전체 창", fmtNumber(c.window));
      add("남은 토큰", fmtNumber(Math.max(c.window - c.used, 0)));
    }
    add("엔진", ENGINE_LABEL[info.engine] || info.engine);
    add("모델", (meta && meta.model) || c.model || info.model || "기본 모델");
    add("압축 횟수", c.compactions != null ? c.compactions + "번" : null);
    if (c.updated) add("마지막 갱신", fmtDateTime(c.updated));
    return rows;
  }

  const ENGINE_LABEL = { claude: "Claude", codex: "Codex", grok: "Grok" };

  function fmtNumber(n) {
    return Number(n).toLocaleString("en-US");
  }

  function fmtDateTime(ms) {
    const d = new Date(ms);
    const p = (x) => String(x).padStart(2, "0");
    const h = d.getHours();
    const ampm = h < 12 ? "오전" : "오후";
    const h12 = h % 12 === 0 ? 12 : h % 12;
    return `${d.getFullYear()}년 ${d.getMonth() + 1}월 ${d.getDate()}일 ${ampm} ${h12}:${p(d.getMinutes())}`;
  }

  // 하위 에이전트 시간: "4분 48초", 1시간 이상이면 "1시간 2분".
  function agentElapsed(agent, now) {
    const end = agent.ended == null ? now : agent.ended;
    const total = Math.max(Math.floor((end - agent.started) / 1000), 0);
    const h = Math.floor(total / 3600);
    const m = Math.floor((total % 3600) / 60);
    const s = total % 60;
    if (h > 0) return m > 0 ? `${h}시간 ${m}분` : `${h}시간`;
    if (m > 0) return `${m}분 ${s}초`;
    return `${s}초`;
  }

  const AGENT_LABEL = { running: "작업 중", done: "완료", failed: "실패" };

  function agentStateLabel(state) {
    return AGENT_LABEL[state] || "완료";
  }

  // 목록의 하위 에이전트 줄: 작업 중인 수.
  function runningAgentCount(info) {
    return ((info && info.agents) || []).filter((a) => a.state === "running").length;
  }

  // 첨부 규칙 (서버와 같은 값): 한 메시지 10개, 파일 하나 20MB.
  const MAX_ATTACHMENTS = 10;
  const MAX_ATTACHMENT_BYTES = 20 * 1024 * 1024;

  function attachmentProblem(count, sizes) {
    if (count > MAX_ATTACHMENTS) return `파일은 한 번에 ${MAX_ATTACHMENTS}개까지 붙일 수 있습니다.`;
    if (sizes.some((b) => b > MAX_ATTACHMENT_BYTES)) return "파일 하나는 20MB까지만 보낼 수 있습니다.";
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

  // 카드에 찍는 확장자 글자. 없으면 "파일".
  function attachmentExtension(name) {
    const ext = extOf(name);
    return ext ? ext.toUpperCase() : "파일";
  }

  function formatBytes(n) {
    if (n < 1024) return `${n}바이트`;
    if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)}KB`;
    return `${(n / 1024 / 1024).toFixed(1)}MB`;
  }

  // 입력창의 "/" 명령. 목록에 있는 이름만 명령이고, 나머지 "/..."는 그냥 글이다.
  const COMMANDS = [
    { name: "btw", label: "곁질문", hint: "지금 문맥으로 답만 받기" },
    { name: "fork", label: "분기", hint: "여기서 새 대화로 나누기" },
  ];

  // 글이 "/이름" 또는 "/이름 내용"이면 { name, arg }, 아니면 null.
  function parseSlash(text) {
    const m = /^\/([a-z]+)(?:\s([\s\S]*))?$/.exec(text);
    if (!m || !COMMANDS.some((c) => c.name === m[1])) return null;
    return { name: m[1], arg: (m[2] || "").trim() };
  }

  // 아직 고르는 중인 "/앞부분" (공백 없이 한 줄)에 맞는 명령. 맞는 것이 없으면 빈 목록.
  function slashMatches(text) {
    if (!/^\/[a-z]*$/.test(text)) return [];
    return COMMANDS.filter((c) => ("/" + c.name).startsWith(text));
  }

  // 곁대화 칸 (메모리만). 원본 대화 id마다 탭 목록과 고른 탭을 둔다.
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
    // 닫은 탭 다음(없으면 앞) 탭을 고른다.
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
    // 이어 묻기에 보낼 앞선 문답 (답이 끝난 것만).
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
      if (!first) return "새 곁대화";
      const text = first.question.replace(/\s+/g, " ").trim();
      return text.length > 16 ? text.slice(0, 16) + "…" : text;
    }
    return { tabsFor, activeTab, newTab, select, closeTab, history, ask, settle, title };
  }

  // 곁대화 칸의 너비. 본 대화 칸(사이드바 250px)과 본 대화의 최소 너비(360px)를 뺀 만큼까지.
  const SIDE_MIN = 320;
  const SIDE_NARROW = 900; // 이보다 좁은 창에서는 칸이 본 대화 위에 덮인다
  function clampSideWidth(px, windowWidth) {
    const max = Math.max(SIDE_MIN, windowWidth - 250 - 360);
    return Math.round(Math.max(SIDE_MIN, Math.min(px, max)));
  }
  function defaultSideWidth(windowWidth) {
    return clampSideWidth(Math.floor((windowWidth - 250) / 2), windowWidth);
  }

  root.Airis = {
    createStore, isSendKey, choices, apiBlockText, parseSlash, slashMatches, COMMANDS,
    createSide, clampSideWidth, defaultSideWidth, SIDE_NARROW,
    contextPercent, contextLevel, contextRows, agentElapsed, agentStateLabel, runningAgentCount,
    attachmentProblem, attachmentKind, attachmentExtension, formatBytes, MAX_ATTACHMENTS, MAX_ATTACHMENT_BYTES,
  };
  if (typeof module !== "undefined") module.exports = root.Airis;
})(typeof window !== "undefined" ? window : globalThis);

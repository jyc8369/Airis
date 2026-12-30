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
      grouped() {
        const all = [...convs.values()].sort((a, b) => b.updated - a.updated || b.id - a.id);
        const busy = (c) => c.state === "running" || c.state === "queued";
        return { running: all.filter(busy), recent: all.filter((c) => !busy(c)) };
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
      models: [base, ...list.map((m) => ({ value: m.id, label: m.label || m.id }))],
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

  root.Airis = { createStore, isSendKey, choices, apiBlockText };
  if (typeof module !== "undefined") module.exports = root.Airis;
})(typeof window !== "undefined" ? window : globalThis);

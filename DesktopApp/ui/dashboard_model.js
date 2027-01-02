// Dashboard tab, the part without a screen: reading the relay's replies, grid arithmetic and text forms.
// Everything in a block is untrusted: it is only ever turned into numbers and plain strings here.
(function (root) {
  "use strict";
  const COLUMNS = 12;
  const ROWS = 256;
  const KINDS = ["number", "progress", "line", "table", "text"];
  const POLL_MS = 2000;
  const REFRESH_MS = 30000; // a full re-read now and then: a dashboard deleted and remade can show the same rev

  const isObject = (v) => v !== null && typeof v === "object" && !Array.isArray(v);
  const whole = (v, low, high) => Math.min(high, Math.max(low, Number.isFinite(v) ? Math.trunc(v) : low));
  const idOk = (id) => typeof id === "string" && /^[A-Za-z0-9_-]{1,64}$/.test(id);

  // The list reply, or null if it is not a list.
  function summaries(data) {
    if (!Array.isArray(data)) return null;
    return data.filter((d) => isObject(d) && idOk(d.id))
      .map((d) => ({ id: d.id, title: String(d.title ?? d.id), rev: Number(d.rev) || 0 }));
  }

  function block(id, b) {
    const x = whole(b.x, 0, COLUMNS - 1);
    const y = whole(b.y, 0, ROWS - 1);
    return {
      id, title: String(b.title ?? id), kind: String(b.kind),
      x, y, w: whole(b.w, 1, COLUMNS - x), h: whole(b.h, 1, ROWS - y),
      staleAfterMs: Number(b.stale_after_ms) || 0,
      value: b.value ?? null,
      updatedAt: Number.isFinite(b.updated_at) ? b.updated_at : null,
      error: typeof b.error === "string" ? b.error : null,
      stale: b.stale === true,
    };
  }

  // One dashboard with its blocks in reading order (row, then column), or null if the reply is not one.
  function board(data) {
    if (!isObject(data) || !idOk(data.id) || !isObject(data.blocks)) return null;
    const blocks = Object.entries(data.blocks).filter(([id, b]) => idOk(id) && isObject(b)).map(([id, b]) => block(id, b));
    blocks.sort((a, b) => a.y - b.y || a.x - b.x || a.id.localeCompare(b.id));
    return { id: data.id, title: String(data.title ?? data.id), rev: Number(data.rev) || 0, blocks };
  }

  // Must the selected dashboard be read again? last: { id, rev, at } of the last good read, or null.
  function fetchDue(last, summary, now) {
    return !last || last.id !== summary.id || last.rev !== summary.rev || now - last.at >= REFRESH_MS;
  }

  // Which dashboard is shown: the wanted one while it exists, otherwise the first.
  function pick(list, wanted) {
    return list.find((d) => d.id === wanted) || list[0] || null;
  }

  // "failed" (the script reported an error), "stale" (no data, or too old) or "ok". A block can be both failed and stale.
  function status(b, now) {
    const never = b.updatedAt === null;
    const stale = b.stale || never || (b.staleAfterMs > 0 && now - b.updatedAt >= b.staleAfterMs);
    return { never, stale, failed: b.error !== null, state: b.error !== null ? "failed" : stale ? "stale" : "ok" };
  }

  function age(ms) {
    const s = Math.max(0, Math.floor(ms / 1000));
    if (s < 60) return s + "s ago";
    if (s < 3600) return Math.floor(s / 60) + "m ago";
    if (s < 86400) return Math.floor(s / 3600) + "h ago";
    return Math.floor(s / 86400) + "d ago";
  }

  // The words a block shows for its state: a badge in the header and a line at the bottom (both empty when all is well).
  function notice(b, now) {
    const s = status(b, now);
    const when = s.never ? "" : "updated " + age(now - b.updatedAt);
    if (s.failed) {
      return { badge: s.stale ? "✕ Failed · stale" : "✕ Failed", line: b.error + (when ? " · " + when : "") };
    }
    if (s.never) return { badge: "◷ No data", line: "Waiting for the first update" };
    if (s.stale) return { badge: "◷ Stale", line: "Last " + when };
    return { badge: "", line: "" };
  }

  // Moving and resizing keep the block inside the grid.
  function move(r, dx, dy) {
    return { x: whole(r.x + dx, 0, COLUMNS - r.w), y: whole(r.y + dy, 0, ROWS - r.h), w: r.w, h: r.h };
  }
  function resize(r, dw, dh) {
    return { x: r.x, y: r.y, w: whole(r.w + dw, 1, COLUMNS - r.x), h: whole(r.h + dh, 1, ROWS - r.y) };
  }
  const sameRect = (a, b) => a.x === b.x && a.y === b.y && a.w === b.w && a.h === b.h;

  // The layout the relay takes; the values of a block are not part of it.
  function layout(b, r) {
    return { title: b.title, kind: b.kind, x: r.x, y: r.y, w: r.w, h: r.h, stale_after_ms: b.staleAfterMs };
  }

  function number(v) {
    if (typeof v !== "number" || !Number.isFinite(v)) return "—";
    const size = Math.abs(v);
    if (size >= 1e15 || (size > 0 && size < 1e-4)) return v.toExponential(2);
    return v.toLocaleString("en-US", { maximumFractionDigits: size < 1 ? 4 : 2 });
  }

  function cell(v) {
    if (v === null || v === undefined) return "";
    if (typeof v === "number") return number(v);
    return typeof v === "object" ? JSON.stringify(v) : String(v);
  }

  // The chart of [timestamp_ms, number] pairs in a 100 × 100 box (the screen stretches it). x follows time.
  // A single point or a flat series is drawn in the middle. Returns null when there is nothing to draw.
  function chart(value) {
    const points = (Array.isArray(value) ? value : [])
      .filter((p) => Array.isArray(p) && Number.isFinite(p[0]) && Number.isFinite(p[1]));
    if (!points.length) return null;
    const values = points.map((p) => p[1]);
    const min = Math.min(...values);
    const max = Math.max(...values);
    const from = points[0][0];
    const span = points[points.length - 1][0] - from;
    const marks = points.map(([t, v]) => ({
      t, v,
      x: span > 0 ? ((t - from) / span) * 100 : 50,
      y: max > min ? 100 - ((v / 2 - min / 2) / (max / 2 - min / 2)) * 100 : 50,
    }));
    const path = marks.map((m, i) => (i ? "L" : "M") + m.x.toFixed(2) + " " + m.y.toFixed(2)).join(" ");
    return { marks, path, min, max, latest: values[values.length - 1] };
  }

  // The mark nearest to x (0 to 100).
  function nearest(marks, x) {
    return marks.reduce((best, m) => (Math.abs(m.x - x) < Math.abs(best.x - x) ? m : best), marks[0]);
  }

  const api = { KINDS, POLL_MS, REFRESH_MS, summaries, board, fetchDue, pick, status, age, notice, move, resize, sameRect, layout, number, cell, chart, nearest };
  if (typeof module !== "undefined") module.exports = api;
  root.AirisDashboardModel = api;
})(typeof window !== "undefined" ? window : globalThis);

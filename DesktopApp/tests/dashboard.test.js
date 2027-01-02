const { test } = require("node:test");
const assert = require("node:assert");
const M = require("../ui/dashboard_model.js");
const A = require("../ui/state.js");

const NOW = 1_800_000_000_000;
const raw = (extra) => ({ title: "T", kind: "number", x: 0, y: 0, w: 3, h: 1, stale_after_ms: 10000, value: 1, updated_at: NOW, error: null, stale: false, ...extra });
const one = (extra) => M.board({ id: "d", title: "D", rev: 1, blocks: { b: raw(extra) } }).blocks[0];

test("the Dashboard tab is remembered", () => {
  assert.equal(A.parseView("dashboard"), "dashboard");
});

test("replies are checked: bad shapes, ids and geometry do not get through", () => {
  assert.equal(M.summaries({}), null);
  assert.deepEqual(M.summaries([{ id: "a", title: "A", rev: 2 }, { id: "../x" }, null]), [{ id: "a", title: "A", rev: 2 }]);
  assert.equal(M.board([]), null);
  const b = M.board({ id: "d", blocks: { "a/b": raw({}), late: raw({ y: 4 }), odd: raw({ x: 40, w: -2, h: 1e9, y: 1 }) } });
  assert.deepEqual(b.blocks.map((x) => x.id), ["odd", "late"]);
  assert.deepEqual([b.blocks[0].x, b.blocks[0].w, b.blocks[0].h], [11, 1, 255]);
});

test("stale, failed, never updated and fine blocks are told apart", () => {
  assert.equal(M.status(one({}), NOW + 9999).state, "ok");
  assert.equal(M.status(one({}), NOW + 10000).state, "stale");
  assert.equal(M.status(one({ stale: true }), NOW).state, "stale");
  assert.equal(M.notice(one({ updated_at: null, value: null }), NOW).badge, "◷ No data");
  assert.deepEqual(M.notice(one({ error: "boom" }), NOW + 2000), { badge: "✕ Failed", line: "boom · updated 2s ago" });
  assert.equal(M.notice(one({ error: "boom" }), NOW + 60000).badge, "✕ Failed · stale");
  assert.deepEqual(M.notice(one({}), NOW), { badge: "", line: "" });
});

test("moving and resizing stay inside the 12 by 256 grid", () => {
  const r = { x: 8, y: 0, w: 4, h: 2 };
  assert.deepEqual(M.move(r, 5, -3), { x: 8, y: 0, w: 4, h: 2 });
  assert.deepEqual(M.move(r, -20, 999), { x: 0, y: 254, w: 4, h: 2 });
  assert.deepEqual(M.resize(r, 9, -9), { x: 8, y: 0, w: 4, h: 1 });
  assert.deepEqual(M.resize({ x: 0, y: 0, w: 2, h: 2 }, -5, 1), { x: 0, y: 0, w: 1, h: 3 });
  assert.deepEqual(M.layout(one({}), r), { title: "T", kind: "number", x: 8, y: 0, w: 4, h: 2, stale_after_ms: 10000 });
});

test("a dashboard is read again when its rev changes, and now and then anyway", () => {
  const s = { id: "d", rev: 3 };
  assert.equal(M.fetchDue(null, s, NOW), true);
  assert.equal(M.fetchDue({ id: "d", rev: 3, at: NOW }, s, NOW + 1000), false);
  assert.equal(M.fetchDue({ id: "d", rev: 2, at: NOW }, s, NOW), true);
  assert.equal(M.fetchDue({ id: "d", rev: 3, at: NOW }, s, NOW + M.REFRESH_MS), true);
  assert.equal(M.pick([{ id: "a" }, { id: "b" }], "b").id, "b");
  assert.equal(M.pick([{ id: "a" }], "gone").id, "a");
  assert.equal(M.pick([], "a"), null);
});

test("numbers, cells and the chart", () => {
  assert.equal(M.number(1234567.891), "1,234,567.89");
  assert.equal(M.number(null), "—");
  assert.equal(M.number(1e20), "1.00e+20");
  assert.equal(M.cell(null), "");
  assert.equal(M.cell(false), "false");
  assert.equal(M.cell("<b>x</b>"), "<b>x</b>");
  assert.equal(M.chart(null), null);
  assert.equal(M.chart([["a", 1]]), null);
  const c = M.chart([[0, 10], [25, 30], [100, 20]]);
  assert.equal(c.path, "M0.00 100.00 L25.00 0.00 L100.00 50.00");
  assert.deepEqual([c.min, c.max, c.latest], [10, 30, 20]);
  assert.equal(M.nearest(c.marks, 30).v, 30);
  assert.equal(M.chart([[5, 7]]).path, "M50.00 50.00");
  assert.equal(M.chart([[0, -1e308], [1, 1e308]]).path, "M0.00 100.00 L100.00 0.00");
});

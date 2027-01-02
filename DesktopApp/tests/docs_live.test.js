const { test } = require("node:test");
const assert = require("node:assert");
const { docsLiveDelay, docsRedraw, docsBusy, createSyncGate } = require("../ui/state.js");

test("静かな同期は5秒ごと、失敗の後は30秒待つ", () => {
  assert.equal(docsLiveDelay(0), 5000);
  assert.equal(docsLiveDelay(1), 30000);
  assert.equal(docsLiveDelay(7), 30000);
});

test("変わっていなければ描き直さない (要求もなく、保留中の変更もない)", () => {
  assert.deepStrictEqual(docsRedraw({ want: false, busy: false }), { draw: false, stale: false });
  assert.deepStrictEqual(docsRedraw({ want: false, busy: true }), { draw: false, stale: false });
});

test("変わった時や利用者が求めた時は描き直す。利用者が操作中なら保留にする", () => {
  assert.deepStrictEqual(docsRedraw({ want: true, busy: false }), { draw: true, stale: false });
  assert.deepStrictEqual(docsRedraw({ want: true, busy: true }), { draw: false, stale: true });
});

test("選択、メニュー、コメント欄のどれかが開いていれば操作中", () => {
  assert.equal(docsBusy({ selection: false, menuOpen: false, boxOpen: false }), false);
  assert.equal(docsBusy({ selection: true, menuOpen: false, boxOpen: false }), true);
  assert.equal(docsBusy({ selection: false, menuOpen: true, boxOpen: false }), true);
  assert.equal(docsBusy({ selection: false, menuOpen: false, boxOpen: true }), true);
});

// A gate whose runs last until the test lets them finish.
function manualRuns() {
  const calls = [];
  let active = 0;
  let maxActive = 0;
  const run = (loud) => new Promise((resolve) => {
    active += 1;
    maxActive = Math.max(maxActive, active);
    calls.push({ loud, finish: () => { active -= 1; resolve(); } });
  });
  return { calls, run, maxActive: () => maxActive };
}

const tick = () => new Promise((resolve) => setImmediate(resolve));

test("同期は一度に一つだけ。途中の要求は後で一回だけ実行される", async () => {
  const runs = manualRuns();
  const gate = createSyncGate(runs.run);
  const first = gate.request(false);
  assert.equal(runs.calls.length, 1);
  // Many requests while the first run goes: one more run follows, not one per request. The request's promise
  // settles only after the whole queue, so it is awaited at the end.
  assert.strictEqual(gate.request(false), first, "a request during a run gets the running job's promise");
  gate.request(false);
  gate.request(false);
  assert.equal(runs.calls.length, 1, "no second run while the first is going");
  runs.calls[0].finish();
  await tick();
  assert.equal(runs.calls.length, 2);
  assert.equal(runs.calls[1].loud, false);
  runs.calls[1].finish();
  await first;
  assert.equal(gate.busy(), false);
  assert.equal(runs.calls.length, 2, "nothing waited, so no third run");
  assert.equal(runs.maxActive(), 1);
});

test("待っている要求に一つでも手動があれば、次の実行は手動になる", async () => {
  const runs = manualRuns();
  const gate = createSyncGate(runs.run);
  gate.request(false);
  gate.request(true);
  gate.request(false);
  runs.calls[0].finish();
  await tick();
  assert.equal(runs.calls[1].loud, true);
  runs.calls[1].finish();
  await tick();
  assert.equal(runs.calls.length, 2);
});

test("実行が失敗しても次の要求は動く", async () => {
  let n = 0;
  const gate = createSyncGate(async () => {
    n += 1;
    if (n === 1) throw new Error("offline");
  });
  await gate.request(false);
  await gate.request(false);
  assert.equal(n, 2);
  assert.equal(gate.busy(), false);
});

const { test } = require("node:test");
const assert = require("node:assert");
const { createStore, isSendKey, choices, apiBlockText } = require("../ui/state.js");

const info = (id, extra) => ({ id, title: "t", engine: "claude", state: "idle", updated: 1, ...extra });
const snap = (over) => ({ info: info(1), entries: [], partial: "", status: null, cursor: 10, ...over });
const entry = (seq, role) => ({ seq, role, text: "x", ok: true, time: seq });

test("읽는 동안 온 알림은 cursor 다음 것만 붙인다", () => {
  const s = createStore();
  const ticket = s.beginLoad(1);
  s.apply({ n: 10, id: 1, type: "text", text: "이미" });
  s.apply({ n: 11, id: 1, type: "text", text: "새것" });
  s.apply({ n: 12, id: 2, type: "text", text: "남의 것" });
  s.finishLoad(ticket, snap({ partial: "이미" }));
  assert.equal(s.open.partial, "이미새것");
});

test("다시 연결한 뒤에는 새 cursor를 따른다 (서버가 다시 시작해 번호가 줄어도)", () => {
  const s = createStore();
  s.finishLoad(s.beginLoad(1), snap({ cursor: 500 }));
  s.finishLoad(s.beginLoad(1), snap({ cursor: 2 }));
  s.apply({ n: 3, id: 1, type: "text", text: "a" });
  assert.equal(s.open.partial, "a");
});

test("늦게 끝난 옛 읽기는 버린다", () => {
  const s = createStore();
  const old = s.beginLoad(1);
  const now = s.beginLoad(2);
  assert.equal(s.finishLoad(old, snap()), false);
  assert.equal(s.finishLoad(now, snap({ info: info(2) })), true);
  assert.equal(s.open.id, 2);
});

test("답 기록이 오면 흘러온 글을 지우고 중복 기록은 넣지 않는다", () => {
  const s = createStore();
  s.finishLoad(s.beginLoad(1), snap({ entries: [entry(1, "user")], partial: "abc", status: "생각 중" }));
  s.apply({ n: 11, id: 1, type: "message", entry: entry(2, "assistant") });
  s.apply({ n: 12, id: 1, type: "message", entry: entry(2, "assistant") });
  assert.deepEqual([s.open.entries.length, s.open.partial, s.open.status], [2, "", null]);
});

test("목록: 진행 중과 최근, 지운 대화는 되살아나지 않는다", () => {
  const s = createStore();
  s.setList([info(1, { state: "queued" }), info(2), info(3)]);
  s.apply({ n: 1, id: 2, type: "deleted" });
  s.setList([info(1, { state: "queued" }), info(2), info(3)]);
  const g = s.grouped();
  assert.deepEqual([g.running.map((c) => c.id), g.recent.map((c) => c.id)], [[1], [3]]);
  assert.equal(s.isRunning(1), true);
});

test("done의 모델, 추론, 컨텍스트를 기억한다", () => {
  const s = createStore();
  s.apply({ n: 1, id: 1, type: "done", done: { model: "m", effort: null, context: 5 } });
  assert.deepEqual(s.meta.get(1), { model: "m", effort: undefined, context: 5 });
});

test("한글 조합 중의 Enter는 보내지 않는다", () => {
  const key = (over) => ({ key: "Enter", shiftKey: false, isComposing: false, keyCode: 13, ...over });
  assert.equal(isSendKey(key()), true);
  assert.equal(isSendKey(key({ isComposing: true, keyCode: 229 })), false);
  assert.equal(isSendKey(key({ keyCode: 229 })), false);
  assert.equal(isSendKey(key({ shiftKey: true })), false);
});

test("모델과 추론은 목록에서만 고른다", () => {
  const catalog = { claude: [{ id: "a", label: "A", efforts: ["low"] }] };
  const values = (list) => list.map((o) => o.value);
  const none = choices({}, "claude", "a", "low");
  assert.deepEqual([values(none.models), values(none.efforts), none.model, none.effort], [[""], [""], "", ""]);
  const base = choices(catalog, "claude", "", "low");
  assert.deepEqual([values(base.models), values(base.efforts), base.effort], [["", "a"], [""], ""]);
  const picked = choices(catalog, "claude", "a", "low");
  assert.deepEqual([values(picked.efforts), picked.model, picked.effort], [["", "low"], "a", "low"]);
  assert.equal(choices(catalog, "claude", "a", "max").effort, "");
  assert.deepEqual(values(choices(catalog, "grok", "a", "low").models), [""]);
});

test("API 버전이 맞지 않으면 어느 쪽을 고칠지 말한다", () => {
  const info = (over) => ({ app: "0.1", server: "0.2", side: "app_older", ...over });
  assert.match(apiBlockText(info()), /앱 API 버전: 0\.1\n서버 API 버전: 0\.2\n\n앱을 업데이트해 주세요\.$/);
  assert.match(apiBlockText(info({ server: "0.0", side: "server_older" })), /서버를 업데이트해 주세요\./);
  assert.doesNotMatch(apiBlockText(info({ server: "beta", side: "unknown" })), /업데이트/);
});

test("서버가 api 값을 보내지 않으면 알 수 없음이라고 쓴다", () => {
  const text = apiBlockText({ app: "0.1", server: null, side: "unknown" });
  assert.match(text, /서버 API 버전: 알 수 없음/);
  assert.match(text, /구버전 서버일 수 있습니다\./);
});

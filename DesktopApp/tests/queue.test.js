const { test } = require("node:test");
const assert = require("node:assert");
const A = require("../ui/state.js");

const held = (id, text, attachments) => ({ id, text, attachments: attachments || [], created: 1 });
const info = (extra) => ({ id: 1, title: "t", engine: "claude", state: "running", updated: 1, agents: [], ...extra });

test("큐 행은 서버 순서대로 나오고, 한 줄로 줄여 쓴다", () => {
  const rows = A.queueRows(info({ queued: [held("b", "둘째"), held("a", "  첫째\n  줄 바꿈  ")] }));
  assert.deepEqual(rows.map((r) => r.id), ["b", "a"]);
  assert.equal(rows[1].label, "첫째 줄 바꿈");
  assert.equal(rows[1].held.id, "a");
});

test("첨부만 있는 행은 파일 이름을 보여 준다", () => {
  const rows = A.queueRows(info({ queued: [held("a", "", [{ id: "x", name: "메모.txt", size: 5 }, { id: "y", name: "a.pdf", size: 9 }])] }));
  assert.equal(rows[0].label, "메모.txt, a.pdf");
  assert.equal(A.queueCopyText(rows[0].held), "메모.txt\na.pdf");
});

test("글과 첨부가 함께 있으면 글을 먼저 쓰고 파일 이름을 잇는다", () => {
  const rows = A.queueRows(info({ queued: [held("a", "보고서", [{ id: "x", name: "r.pdf", size: 1 }])] }));
  assert.equal(rows[0].label, "보고서 · r.pdf");
  assert.equal(A.queueCopyText(rows[0].held), "보고서");
});

test("서버가 queued를 보내지 않으면(예전 서버) 대기 행이 없다", () => {
  assert.deepEqual(A.queueRows(info()), []);
  assert.deepEqual(A.queueRows(null), []);
  assert.equal(A.queuePaused(info()), false);
});

test("일시 정지는 대기 행이 있고 queue_paused가 true일 때만 표시한다", () => {
  assert.equal(A.queuePaused(info({ queued: [held("a", "x")], queue_paused: true })), true);
  assert.equal(A.queuePaused(info({ queued: [held("a", "x")] })), false);
  assert.equal(A.queuePaused(info({ queue_paused: true })), false);
});

test("실행 중 Enter와 보내기 단추는 큐에 넣고, Ctrl/Cmd+Enter는 바로 끼워 넣는다", () => {
  assert.equal(A.sendQueues(true, undefined), true);
  assert.equal(A.sendQueues(true, {}), true);
  assert.equal(A.sendQueues(true, { ctrlKey: false, metaKey: false }), true);
  assert.equal(A.sendQueues(true, { ctrlKey: true }), false);
  assert.equal(A.sendQueues(true, { metaKey: true }), false);
  assert.equal(A.sendQueues(false, {}), false);
  assert.equal(A.sendQueues(false, { ctrlKey: true }), false);
});

test("수정: 큐의 글을 입력창 글 앞에 놓고, 빈 부분은 뺀다", () => {
  assert.equal(A.queueEditText("", "큐 글"), "큐 글");
  assert.equal(A.queueEditText("  ", "큐 글"), "큐 글");
  assert.equal(A.queueEditText("새 생각", ""), "새 생각");
  assert.equal(A.queueEditText("새 생각", "큐 글"), "큐 글\n\n새 생각");
});

test("수정: 첨부는 이미 서버에 있는 것이라 id를 그대로 쓴 칩이 된다", () => {
  const files = A.queueEditFiles([{ id: "f1", name: "메모.txt", size: 5 }]);
  assert.deepEqual(files, [{ name: "메모.txt", size: 5, id: "f1", error: null, uploading: false, url: null }]);
  assert.deepEqual(A.queueEditFiles(undefined), []);
});

const { test } = require("node:test");
const assert = require("node:assert");
const A = require("../ui/state.js");

const info = (quote, extra) => ({ seq: 2, start: 0, quote, ...extra });

test("인용 추가: 번호는 목록 순서이고 댓글은 비어 있다", () => {
  const list = [];
  const a = A.quoteAdd(list, info("첫째"));
  const b = A.quoteAdd(list, info("둘째"));
  assert.equal(A.quoteNumber(list, a.id), 1);
  assert.equal(A.quoteNumber(list, b.id), 2);
  assert.equal(a.comment, "");
  assert.equal(A.quoteNumber(list, 999), 0);
});

test("인용을 지우면 뒤 번호가 앞으로 당겨지고, 지운 id는 다시 쓰지 않는다", () => {
  const list = [];
  const a = A.quoteAdd(list, info("a"));
  const b = A.quoteAdd(list, info("b"));
  assert.equal(A.quoteRemove(list, a.id), true);
  assert.equal(A.quoteNumber(list, b.id), 1);
  assert.equal(A.quoteRemove(list, a.id), false);
  const c = A.quoteAdd(list, info("c"));
  assert.notEqual(c.id, b.id);
  assert.notEqual(c.id, a.id);
});

test("댓글은 앞뒤 공백을 뗀다. 빈 댓글은 댓글 없음", () => {
  const list = [];
  const a = A.quoteAdd(list, info("x"));
  A.quoteSetComment(list, a.id, "  고쳐 주세요 \n");
  assert.equal(a.comment, "고쳐 주세요");
  A.quoteSetComment(list, a.id, "   ");
  assert.equal(a.comment, "");
  assert.equal(A.quoteSetComment(list, 404, "x"), null);
});

test("인용 블록: 모든 줄에 > 를 붙이고 빈 줄은 >만 쓴다", () => {
  assert.equal(A.quoteBlock("첫 줄\n\n셋째"), "> 첫 줄\n>\n> 셋째");
  assert.equal(A.quoteBlock("  앞뒤  "), "> 앞뒤");
  assert.equal(A.quoteBlock("a\r\nb"), "> a\n> b");
});

test("보내는 글: 인용마다 블록과 댓글, 번호 순서, 그 뒤에 입력한 글", () => {
  const list = [];
  A.quoteAdd(list, info("첫째 인용"));
  const second = A.quoteAdd(list, info("둘째 인용"));
  A.quoteSetComment(list, second.id, "댓글");
  const text = A.composeMessage(list, "  이것도 봐 줘  ");
  assert.equal(text, "> 첫째 인용\n\n> 둘째 인용\n\n댓글\n\n이것도 봐 줘");
});

test("보내는 글: 인용만 있어도 된다, 입력이 없으면 인용 블록만", () => {
  const list = [];
  A.quoteAdd(list, info("만"));
  assert.equal(A.composeMessage(list, ""), "> 만");
  assert.equal(A.composeMessage(list, "   "), "> 만");
});

test("인용이 없으면 입력한 글을 그대로 보낸다 (앞뒤 공백 포함)", () => {
  assert.equal(A.composeMessage([], "  그대로  "), "  그대로  ");
  assert.equal(A.composeMessage([], undefined), "");
});

test("글 길이: 20만 글자까지 되고 넘으면 글자 수와 함께 알린다", () => {
  assert.equal(A.messageProblem("a".repeat(A.MAX_MESSAGE_CHARS), []), null);
  const long = A.messageProblem("a".repeat(A.MAX_MESSAGE_CHARS + 1), []);
  assert.match(long, /200,001 characters/);
  assert.match(long, /limit is 200,000/);
});

test("요청 본문: 256 KiB를 넘으면 보내지 않는다 (한글은 글자당 3바이트)", () => {
  const ok = "가".repeat(80000); // 240,000 bytes
  assert.equal(A.messageProblem(ok, []), null);
  assert.match(A.messageProblem("가".repeat(90000), []), /too large/);
  // Quotes in JSON escape to more bytes: every quote mark becomes two bytes.
  assert.match(A.messageProblem('"'.repeat(140000), []), /too large/);
});

test("보내는 글 나누기: 인용 블록과 그 밖의 글을 나눈다", () => {
  const text = A.composeMessage([{ quote: "첫", comment: "" }, { quote: "둘\n둘째 줄", comment: "댓글" }], "이것");
  const parts = A.splitQuotes(text);
  assert.deepEqual(parts, [
    { quote: true, text: "첫" },
    { quote: true, text: "둘\n둘째 줄" },
    { quote: false, text: "댓글\n\n이것" },
  ]);
});

test("보내는 글 나누기: 인용이 없으면 글을 그대로 한 덩이로 둔다", () => {
  assert.deepEqual(A.splitQuotes("  앞 줄\n\n뒤 줄 "), [{ quote: false, text: "  앞 줄\n\n뒤 줄 " }]);
  assert.deepEqual(A.splitQuotes(""), []);
});

test("보내는 글 나누기: 인용 사이의 빈 줄은 떼고, 인용 안의 빈 줄은 살린다", () => {
  assert.deepEqual(A.splitQuotes("> a\n>\n> b\n\n댓글"), [
    { quote: true, text: "a\n\nb" },
    { quote: false, text: "댓글" },
  ]);
});

test("인용 위치: 저장한 자리에 같은 글이 있으면 그 자리, 아니면 처음 나오는 곳, 없으면 -1", () => {
  const text = "가나다 라마 가나다";
  assert.equal(A.quoteLocate(text, "가나다", 7), 7);
  assert.equal(A.quoteLocate(text, "가나다", 2), 0);
  assert.equal(A.quoteLocate(text, "없는 글", 0), -1);
  assert.equal(A.quoteLocate(text, "", 0), -1);
  assert.equal(A.quoteLocate("짧", "긴 인용", 50), -1);
});

test("칩 글: 줄바꿈을 한 칸으로 줄이고 길면 줄임표를 붙인다", () => {
  assert.equal(A.quoteExcerpt("  첫 줄\n\n둘째   줄 "), "첫 줄 둘째 줄");
  assert.equal(A.quoteExcerpt("가".repeat(10), 4), "가가가가…");
  assert.equal(A.quoteExcerpt("짧음"), "짧음");
});

test("말풍선 자리: 선택 위에 놓고, 위에 자리가 없으면 아래, 창 밖으로 나가지 않는다", () => {
  const view = { w: 640, h: 440 };
  const above = A.placeAt({ left: 300, top: 200, width: 80, height: 20 }, { w: 200, h: 36 }, view);
  assert.deepEqual(above, { left: 240, top: 156, maxWidth: 200 });
  const below = A.placeAt({ left: 300, top: 10, width: 80, height: 20 }, { w: 200, h: 36 }, view);
  assert.equal(below.top, 38);
  const right = A.placeAt({ left: 600, top: 200, width: 30, height: 20 }, { w: 200, h: 36 }, view);
  assert.equal(right.left, 640 - 200 - 8);
  const bottom = A.placeAt({ left: 10, top: 430, width: 30, height: 20 }, { w: 200, h: 36 }, view);
  assert.ok(bottom.top + 36 <= 440 - 8);
  const wide = A.placeAt({ left: 0, top: 0, width: 10, height: 10 }, { w: 2000, h: 36 }, view);
  assert.equal(wide.maxWidth, 640 - 16);
});

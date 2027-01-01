#!/usr/bin/env node
// Fake Native Messaging host for the extension test.
// - speaks the Chrome native messaging framing on stdin/stdout (4-byte LE length + JSON)
// - exposes a loopback HTTP control API so the test can act as the "server" side:
//     POST /call   {method, params}  -> sends a request frame, returns the extension's response
//     POST /frame  {frame}           -> sends any raw frame to the extension
//     GET  /state                    -> {hello, frames} (frames received from the extension, not responses)
// - on receiving the extension hello it writes <state dir>/host-<pid>.json (so the test can find it)
//   and reports {"type":"server","connected":true} like the real host would after connecting.
// - exits when stdin closes (as the real host does).
const fs = require("fs");
const path = require("path");
const http = require("http");

const STATE_DIR = process.env.AIRIS_FAKE_STATE_DIR;
const LOG = STATE_DIR ? path.join(STATE_DIR, `host-${process.pid}.log`) : null;
function log(...a) { if (LOG) fs.appendFileSync(LOG, a.map(String).join(" ") + "\n"); }

let hello = null;
const frames = [];
const pending = new Map();
let nextId = 1000;
let buf = Buffer.alloc(0);

function writeFrame(obj) {
  const body = Buffer.from(JSON.stringify(obj), "utf8");
  const head = Buffer.alloc(4);
  head.writeUInt32LE(body.length, 0);
  process.stdout.write(Buffer.concat([head, body]));
}

function onFrame(msg) {
  log("from-extension", JSON.stringify(msg).slice(0, 300));
  if (msg.type === "hello") {
    hello = msg;
    writeFrame({ type: "server", connected: true });
    writeState();
  } else if (msg.type === "response") {
    const p = pending.get(msg.id);
    if (p) { pending.delete(msg.id); p.resolve(msg); }
  } else {
    frames.push(msg);
  }
}

process.stdin.on("data", (chunk) => {
  buf = Buffer.concat([buf, chunk]);
  while (buf.length >= 4) {
    const len = buf.readUInt32LE(0);
    if (buf.length < 4 + len) break;
    const body = buf.subarray(4, 4 + len).toString("utf8");
    buf = buf.subarray(4 + len);
    try { onFrame(JSON.parse(body)); } catch (e) { log("bad frame", e.message); }
  }
});
process.stdin.on("end", () => { log("stdin closed, exiting"); process.exit(0); });

function readBody(req) {
  return new Promise((resolve) => {
    let s = "";
    req.on("data", (d) => (s += d));
    req.on("end", () => resolve(s ? JSON.parse(s) : {}));
  });
}

let port = 0;
const server = http.createServer(async (req, res) => {
  const send = (code, obj) => { res.writeHead(code, { "content-type": "application/json" }); res.end(JSON.stringify(obj)); };
  try {
    if (req.method === "GET" && req.url === "/state") return send(200, { hello, frames });
    if (req.method === "POST" && req.url === "/frame") {
      const b = await readBody(req);
      writeFrame(b.frame);
      return send(200, { ok: true });
    }
    if (req.method === "POST" && req.url === "/call") {
      const b = await readBody(req);
      const id = nextId++;
      const response = await new Promise((resolve) => {
        const t = setTimeout(() => { pending.delete(id); resolve({ type: "response", id, error: { code: "TIMEOUT", message: "fake host: no response" } }); }, 50000);
        pending.set(id, { resolve: (m) => { clearTimeout(t); resolve(m); } });
        writeFrame({ type: "request", id, agent: "test", method: b.method, params: b.params || {} });
      });
      return send(200, response);
    }
    send(404, { error: "not found" });
  } catch (e) {
    send(500, { error: String(e) });
  }
});
function writeState() {
  if (STATE_DIR && hello) {
    fs.writeFileSync(path.join(STATE_DIR, `host-${process.pid}.json`), JSON.stringify({ pid: process.pid, port, hello, at: Date.now() }));
  }
}
server.listen(0, "127.0.0.1", () => {
  port = server.address().port;
  log("listening", port);
  writeState();
});

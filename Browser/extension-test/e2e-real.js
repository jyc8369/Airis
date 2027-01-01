// Real server + real host binary + real extension in Chromium (developer mode on).
const { chromium } = require('playwright-core');
const fs = require('fs'), path = require('path'), os = require('os'), http = require('http');
const { spawn } = require('child_process');
const root = path.resolve(__dirname, '..');
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'airis-e2e-'));
const ext = path.join(tmp, 'extension'), source = path.join(tmp, 'source'), profile = path.join(tmp, 'profile');
fs.cpSync(path.join(root, 'extension'), ext, { recursive: true });
fs.cpSync(path.join(root, 'extension'), source, { recursive: true });
const id = fs.readFileSync(path.join(root, 'extension-id.txt'), 'utf8').trim();
const port = 18000 + Math.floor(Math.random() * 1000), base = `http://127.0.0.1:${port}`;
fs.mkdirSync(path.join(profile, 'Default'), { recursive: true });
fs.writeFileSync(path.join(profile, 'Default/Preferences'), JSON.stringify({ extensions: { ui: { developer_mode: true } } }));
const cfg = path.join(tmp, 'host.json');
fs.writeFileSync(cfg, JSON.stringify({ server: `ws://127.0.0.1:${port}/host`, extension_dir: ext }));
const wrapper = path.join(tmp, 'host.sh');
fs.writeFileSync(wrapper, `#!/bin/sh\nAIRIS_BROWSER_HOST_CONFIG=${cfg} exec ${root}/target/debug/airis-browser-host "$@" 2>>${tmp}/host.log\n`, { mode: 0o755 });
fs.mkdirSync(path.join(profile, 'NativeMessagingHosts'));
fs.writeFileSync(path.join(profile, 'NativeMessagingHosts/app.airis.browser.json'), JSON.stringify({ name: 'app.airis.browser', description: 't', path: wrapper, type: 'stdio', allowed_origins: [`chrome-extension://${id}/`] }));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
let session, n = 0;
async function rpc(method, params) {
  const headers = { 'content-type': 'application/json' };
  if (session) headers['mcp-session-id'] = session;
  const res = await fetch(`${base}/mcp`, { method: 'POST', headers, body: JSON.stringify({ jsonrpc: '2.0', id: ++n, method, params }) });
  session = res.headers.get('mcp-session-id') || session;
  return (await res.json()).result;
}
const call = async (name, args = {}) => {
  const r = await rpc('tools/call', { name, arguments: args });
  const c = r.content[0];
  return { error: r.isError, text: c.text, image: c.data, json: !r.isError && c.text ? JSON.parse(c.text) : null };
};
let failed = 0;
const check = (name, ok, extra = '') => { if (!ok) failed++; console.log(`${ok ? 'PASS' : 'FAIL'} ${name} ${extra}`); };
const health = async () => (await fetch(`${base}/health`)).json();
async function waitFor(fn, ms) { const end = Date.now() + ms; while (Date.now() < end) { try { if (await fn()) return true; } catch {} await sleep(300); } return false; }
(async () => {
  const server = spawn(`${root}/target/debug/airis-browser`, [], { env: { ...process.env, AIRIS_BROWSER_BIND: `127.0.0.1:${port}`, AIRIS_BROWSER_EXTENSION_DIR: source }, stdio: 'ignore' });
  const pages = http.createServer((q, r) => { r.setHeader('content-type', 'text/html; charset=utf-8'); r.end('<!doctype html><head><title>시험</title></head><body style="background:#fff;color:#000"><h1>한글 제목</h1><button>확인</button></body>'); });
  await new Promise((r) => pages.listen(0, '127.0.0.1', r));
  const url = `http://127.0.0.1:${pages.address().port}/`;
  let ctx;
  try {
    ctx = await chromium.launchPersistentContext(profile, { executablePath: '/usr/bin/chromium', headless: false, args: ['--headless=new', `--disable-extensions-except=${ext}`, `--load-extension=${ext}`, '--no-sandbox'], ignoreDefaultArgs: ['--disable-extensions'] });
    await waitFor(async () => (await health()).ok, 5000);
    await rpc('initialize', { protocolVersion: '2025-06-18', capabilities: {}, clientInfo: { name: 'e2e', version: '0' } });
    check('extension connects through the real host', await waitFor(async () => (await health()).connected, 20000));
    const opened = await call('tabs', { action: 'open', url });
    check('tabs open', !opened.error, opened.text);
    const tab = opened.json.tab_id;
    const read = await call('read', { tab_id: tab });
    check('read Korean text', !read.error && read.text.includes('한글 제목'));
    const shot = await call('screenshot', { tab_id: tab });
    check('screenshot image', !shot.error && shot.image.length > 1000);
    const on = await call('darkmode', { tab_id: tab, action: 'on' });
    check('darkmode on', !on.error, on.text);
    await sleep(1000);
    const dark = await call('screenshot', { tab_id: tab }), light = await call('screenshot', { tab_id: tab, light: true });
    check('light screenshot differs from dark', !dark.error && !light.error && dark.image !== light.image);
    const manifest = JSON.parse(fs.readFileSync(path.join(source, 'manifest.json')));
    manifest.version = '0.1.1';
    fs.writeFileSync(path.join(source, 'manifest.json'), JSON.stringify(manifest));
    const up = await call('update');
    check('update accepted', !up.error, up.text);
    check('extension reloads, reconnects and reports the new version', await waitFor(async () => { const h = await health(); return h.connected && h.extension_version === '0.1.1'; }, 45000), JSON.stringify(await health()));
    const again = await call('read', { tab_id: tab });
    check('read works after update', !again.error && again.text.includes('한글 제목'), again.error ? again.text : '');
  } catch (e) { failed++; console.log('ERROR', e.message); }
  finally {
    if (ctx) await ctx.close().catch(() => {});
    server.kill(); pages.close();
    try { console.log(fs.readFileSync(path.join(tmp, 'host.log'), 'utf8').slice(-1500)); } catch {}
    fs.rmSync(tmp, { recursive: true, force: true });
    process.exit(failed ? 1 : 0);
  }
})();

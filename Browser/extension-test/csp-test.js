// Dark mode on pages with a strict Content-Security-Policy must not raise any violation.
const { chromium } = require('playwright-core');
const fs = require('fs'), path = require('path'), os = require('os'), http = require('http');
const ext = path.resolve(__dirname, '..', 'extension');
const profile = fs.mkdtempSync(path.join(os.tmpdir(), 'airis-csp-'));
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const HTML = `<!doctype html><head><link rel="stylesheet" href="/s.css"></head><body><h1>제목</h1><div id="host"></div><my-el></my-el></body>`;
(async () => {
  const server = http.createServer((q, r) => {
    if (q.url === '/s.css') { r.setHeader('content-type', 'text/css'); return r.end('body{background:#fff;color:#000}'); }
    r.setHeader('content-type', 'text/html; charset=utf-8');
    r.setHeader('content-security-policy', "default-src 'self'; script-src 'self'");
    r.end(HTML);
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  let failed = 0, ctx;
  const check = (name, ok, extra = '') => { if (!ok) failed++; console.log(`${ok ? 'PASS' : 'FAIL'} ${name} ${extra}`); };
  try {
    ctx = await chromium.launchPersistentContext(profile, { executablePath: '/usr/bin/chromium', headless: false, args: ['--headless=new', `--disable-extensions-except=${ext}`, `--load-extension=${ext}`, '--no-sandbox'], ignoreDefaultArgs: ['--disable-extensions'] });
    const sw = ctx.serviceWorkers()[0] || (await ctx.waitForEvent('serviceworker'));
    await sw.evaluate(() => chrome.storage.local.set({ darkEnabled: true, excluded: [] }));
    const page = await ctx.newPage();
    const errors = [];
    page.on('console', (m) => { if (/Content Security Policy/i.test(m.text())) errors.push(m.text().slice(0, 120)); });
    page.on('pageerror', (e) => errors.push(e.message.slice(0, 120)));
    await page.goto(`http://127.0.0.1:${server.address().port}/`);
    await sleep(2000);
    const bg = () => page.evaluate(() => getComputedStyle(document.body).backgroundColor);
    const dark = await bg();
    check('page is dark', dark !== 'rgb(255, 255, 255)', dark);
    await sw.evaluate(() => chrome.storage.local.set({ darkEnabled: false }));
    await sleep(700);
    check('off restores light', (await bg()) === 'rgb(255, 255, 255)');
    await sw.evaluate(() => chrome.storage.local.set({ darkEnabled: true }));
    await sleep(1500);
    check('on again is dark', (await bg()) !== 'rgb(255, 255, 255)');
    check('no CSP violations or page errors', errors.length === 0, `${errors.length} ${errors[0] || ''}`);
  } catch (e) { failed++; console.log('ERROR', e.message); }
  finally {
    if (ctx) await ctx.close().catch(() => {});
    server.close();
    fs.rmSync(profile, { recursive: true, force: true });
    process.exit(failed ? 1 : 0);
  }
})();

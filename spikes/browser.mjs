// Opens a page in Chrome and prints the JSON it leaves in window.__result.
// Usage: node browser.mjs <path under web/> [--headed] [--shot file.png] [-- extra chrome flags]
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { dirname, extname, join, normalize } from 'node:path';
import { fileURLToPath } from 'node:url';

const args = process.argv.slice(2);
const split = args.indexOf('--');
const extra = split < 0 ? [] : args.slice(split + 1);
const own = split < 0 ? args : args.slice(0, split);
const page = own[0];
const headed = own.includes('--headed');
const shot = own.includes('--shot') ? own[own.indexOf('--shot') + 1] : null;

const root = join(dirname(fileURLToPath(import.meta.url)), 'web');
const types = { '.html': 'text/html', '.js': 'text/javascript', '.mjs': 'text/javascript', '.wasm': 'application/wasm' };
const server = createServer(async (req, res) => {
  const path = normalize(decodeURIComponent(new URL(req.url, 'http://x').pathname));
  try {
    const body = await readFile(join(root, path));
    res.writeHead(200, { 'content-type': types[extname(path)] ?? 'application/octet-stream', 'cache-control': 'no-store' });
    res.end(body);
  } catch { res.writeHead(404); res.end(); }
});
await new Promise(ok => server.listen(0, '127.0.0.1', ok));
const url = `http://127.0.0.1:${server.address().port}/${page}`;

const profile = await mkdtemp(join(tmpdir(), 'spike-'));
const chrome = spawn(process.env.CHROME ?? 'google-chrome',
  [...(headed ? [] : ['--headless=new']), '--remote-debugging-port=0', `--user-data-dir=${profile}`,
   '--no-first-run', '--no-default-browser-check', ...extra, 'about:blank'], { stdio: ['ignore', 'ignore', 'pipe'] });
let code = 1;
try {
  const ws = await new Promise((ok, no) => {
    let log = '';
    chrome.stderr.on('data', d => { log += d; const m = log.match(/DevTools listening on (ws:\S+)/); if (m) ok(m[1]); });
    chrome.on('exit', () => no(new Error('Chrome exited: ' + log.slice(-400))));
    setTimeout(() => no(new Error('Chrome did not start')), 15000).unref();
  });
  const port = new URL(ws).port;
  const target = await (await fetch(`http://127.0.0.1:${port}/json/new?${encodeURIComponent(url)}`, { method: 'PUT' })).json();
  const sock = new WebSocket(target.webSocketDebuggerUrl);
  await new Promise(ok => sock.onopen = ok);
  let id = 0; const waiting = new Map(); const logs = [];
  sock.onmessage = e => {
    const m = JSON.parse(e.data);
    if (m.id) { waiting.get(m.id)?.(m.result); waiting.delete(m.id); }
    if (m.method === 'Runtime.exceptionThrown') logs.push('exception: ' + (m.params.exceptionDetails.exception?.description ?? m.params.exceptionDetails.text));
    if (m.method === 'Runtime.consoleAPICalled') logs.push(m.params.type + ': ' + m.params.args.map(a => a.value ?? a.description).join(' '));
  };
  const call = (method, params = {}) => new Promise(ok => { waiting.set(++id, ok); sock.send(JSON.stringify({ id, method, params })); });
  await call('Runtime.enable');
  let value = null;
  for (const end = Date.now() + 30000; Date.now() < end && !value;) {
    value = (await call('Runtime.evaluate', { expression: 'JSON.stringify(window.__result ?? null)', returnByValue: true })).result?.value;
    if (value === 'null') value = null;
    if (!value) await new Promise(ok => setTimeout(ok, 100));
  }
  if (shot) await writeFile(shot, Buffer.from((await call('Page.captureScreenshot')).data, 'base64'));
  for (const l of logs) console.error(l);
  console.log(value ?? '{"ok":false,"error":"timed out after 30 s"}');
  code = value && JSON.parse(value).ok ? 0 : 1;
} catch (e) { console.error(String(e)); }
chrome.kill();
await new Promise(ok => { if (chrome.exitCode !== null) ok(); chrome.on('exit', ok); setTimeout(ok, 3000); });
server.close(); server.closeAllConnections();
await rm(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }).catch(() => {});
process.exit(code);

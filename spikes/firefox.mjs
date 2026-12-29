// Runs a test page in headless Firefox, which reports back over HTTP. Usage: node firefox.mjs <page>
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { dirname, extname, join, normalize } from 'node:path';
import { fileURLToPath } from 'node:url';

const root = join(dirname(fileURLToPath(import.meta.url)), 'web');
const types = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm' };
const report = `<script>const t=setInterval(()=>{if(window.__result){clearInterval(t);fetch('/__result',{method:'POST',body:JSON.stringify(window.__result)})}},100)</script>`;
let finish; const result = new Promise(ok => finish = ok);
const server = createServer(async (req, res) => {
  const path = normalize(decodeURIComponent(new URL(req.url, 'http://x').pathname));
  if (path === '/__result') { let b = ''; for await (const c of req) b += c; res.end(); return finish(b); }
  try {
    const body = await readFile(join(root, path));
    res.writeHead(200, { 'content-type': types[extname(path)] ?? 'application/octet-stream' });
    res.end(extname(path) === '.html' ? body + report : body);
  } catch { res.writeHead(404); res.end(); }
});
await new Promise(ok => server.listen(0, '127.0.0.1', ok));
const profile = await mkdtemp(join(root, '../../local/ff-')) // Ubuntu's Firefox is a snap and cannot use /tmp;
const ff = spawn('firefox', ['--headless', '--no-remote', '--profile', profile, `http://127.0.0.1:${server.address().port}/${process.argv[2]}`], { stdio: 'ignore' });
const out = await Promise.race([result, new Promise(ok => setTimeout(ok, 25000, '{"ok":false,"error":"timed out after 25 s"}'))]);
console.log(out);
// AppArmor blocks signals to a snap from some shells, so stop the systemd scope holding this one browser.
const unit = (await readFile(`/proc/${ff.pid}/cgroup`, 'utf8').catch(() => '')).trim().split('/').pop();
if (/^snap\.firefox\.firefox-[0-9a-f-]+\.scope$/.test(unit)) spawn('systemctl', ['--user', 'stop', unit], { stdio: 'ignore' });
else ff.kill();
await new Promise(ok => { ff.on('exit', ok); setTimeout(ok, 4000); });
server.close(); server.closeAllConnections();
await rm(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }).catch(() => {});
process.exit(JSON.parse(out).ok ? 0 : 1);

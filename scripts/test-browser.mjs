// Plays the numbered clip in real browsers and compares mesh and picture numbers from the pixels.
// Run scripts/build-web.sh first. Usage: node scripts/test-browser.mjs [name filter]
// Chrome opens small windows, because its headless mode has no WebGL 2 on some machines.
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { dirname, extname, join, normalize } from 'node:path';
import { fileURLToPath } from 'node:url';

const project = join(dirname(fileURLToPath(import.meta.url)), '..');
const local = join(project, 'local');
const vulkan = ['--enable-unsafe-webgpu', '--enable-features=Vulkan', '--use-angle=vulkan']; // needed on Linux
const tests = [
  { name: 'chrome-webgl', clip: 'numbered', backend: 'webgl' },
  { name: 'chrome-webgpu', clip: 'numbered', backend: 'webgpu', flags: vulkan },
  { name: 'firefox-webgl', clip: 'numbered', backend: 'webgl', firefox: true },
  // This clip's pictures are one frame early. If the test passes it, the test is broken.
  { name: 'chrome-shifted', clip: 'shifted', backend: 'webgl', mustNotice: true },
].filter(t => t.name.includes(process.argv[2] ?? ''));

const types = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.gltf': 'model/gltf+json' };
const waiting = new Map();
const server = createServer(async (req, res) => {
  const path = normalize(decodeURIComponent(new URL(req.url, 'http://x').pathname));
  if (req.method === 'POST' && path.startsWith('/result/')) {
    let body = '';
    for await (const chunk of req) body += chunk;
    res.end();
    return waiting.get(path.slice(8))?.(JSON.parse(body));
  }
  try {
    const body = await readFile(join(project, 'web', path));
    res.writeHead(200, { 'content-type': types[extname(path)] ?? 'application/octet-stream', 'cache-control': 'no-store' });
    res.end(body);
  } catch { res.writeHead(404).end(); }
});
await new Promise(ok => server.listen(0, '127.0.0.1', ok));
await mkdir(join(local, 'shots'), { recursive: true });

async function run(test) {
  const url = `http://127.0.0.1:${server.address().port}/sync-test.html?id=${test.name}&clip=${test.clip}&backend=${test.backend}`;
  // Under local/, because Ubuntu's Firefox is a snap and cannot use /tmp.
  const profile = await mkdtemp(join(local, 'browser-'));
  const [program, args] = test.firefox
    ? [process.env.FIREFOX ?? 'firefox', ['--headless', '--no-remote', '--profile', profile, url]]
    : [process.env.CHROME ?? 'google-chrome', [`--user-data-dir=${profile}`, '--no-first-run', '--no-default-browser-check',
      '--window-size=700,820', '--disable-backgrounding-occluded-windows', '--disable-renderer-backgrounding', ...(test.flags ?? []), url]];
  const browser = spawn(program, args, { stdio: 'ignore' });
  const result = await new Promise(ok => {
    waiting.set(test.name, ok);
    browser.on('error', e => ok({ error: `cannot start ${program}: ${e.message}` }));
    setTimeout(ok, 50_000, { error: 'no answer after 50 s' });
  });
  await stop(browser);
  await rm(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }).catch(() => {});
  if (result.shot) await writeFile(join(local, 'shots', `${test.name}.png`), Buffer.from(result.shot.split(',')[1], 'base64'));
  delete result.shot;
  // The shifted clip must be caught on every reading. Where both numbers can be read, they must differ by
  // exactly one. Around mesh keyframes they cannot be read, because the picture's layout is the wrong one.
  const { 1: byOne = 0, unreadable = 0 } = result.offsets ?? {};
  const passed = test.mustNotice
    ? !result.error && result.wrong === result.readings && byOne > unreadable && byOne + unreadable === result.readings
    : result.ok;
  delete result.ok;
  if (test.mustNotice) delete result.examples;
  console.log(`${passed ? 'PASS' : 'FAIL'}  ${test.name}  ${JSON.stringify(result)}`);
  return passed;
}

/** Stops only the browser started here. */
async function stop(browser) {
  if (!browser.pid || browser.exitCode !== null) return;
  const gone = new Promise(ok => { browser.on('exit', ok); setTimeout(ok, 4000); });
  // AppArmor can block signals to a snap, so stop the systemd scope that holds this one browser.
  const unit = (await readFile(`/proc/${browser.pid}/cgroup`, 'utf8').catch(() => '')).trim().split('/').pop();
  if (/^snap\.firefox\.firefox-[0-9a-f-]+\.scope$/.test(unit)) spawn('systemctl', ['--user', 'stop', unit], { stdio: 'ignore' });
  else browser.kill();
  await gone;
}

const results = await Promise.all(tests.map(run));
server.close();
server.closeAllConnections();
process.exit(results.length && results.every(Boolean) ? 0 : 1);

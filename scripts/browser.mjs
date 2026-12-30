// Opens real browsers, and serves the pages they need. Used by the tests and by the recorder.
import { spawn } from 'node:child_process';
import { createServer } from 'node:http';
import { mkdir, mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { dirname, extname, join, normalize } from 'node:path';
import { fileURLToPath } from 'node:url';

export const project = join(dirname(fileURLToPath(import.meta.url)), '..');
export const local = join(project, 'local');

const types = { '.html': 'text/html', '.js': 'text/javascript', '.wasm': 'application/wasm', '.gltf': 'model/gltf+json', '.mp4': 'video/mp4', '.jpg': 'image/jpeg', '.txt': 'text/plain; charset=utf-8' };

/**
 * Connections for /slow/<name>/..., which only affect the .mkv file. `rate` is in bytes per second.
 * The numbered clip needs about 170 kB/s to play. `gap` stops for 2.5 s halfway, and `cut` ends there for good.
 */
const speeds = {
  fast: { rate: 340_000 },
  slow: { rate: 85_000 },
  gap: { rate: 510_000, pause: 2500 },
  cut: { rate: 510_000, pause: Infinity },
  '50mbit': { rate: 6_250_000 },
};
const sleep = ms => new Promise(ok => setTimeout(ok, ms));

async function sendSlowly(res, body, { rate, pause }) {
  const begin = performance.now();
  let sent = 0, paused = 0;
  while (sent < body.length && !res.destroyed) {
    if (pause && !paused && sent > body.length / 2) {
      if (pause === Infinity) return res.destroy();
      await sleep(paused = pause);
    }
    // By the clock and not by counting naps, which take longer than asked on a busy computer.
    const due = Math.min(body.length, Math.ceil((performance.now() - begin - paused + 20) * rate / 1000));
    if (due > sent) res.write(body.subarray(sent, due));
    sent = Math.max(sent, due);
    await sleep(20);
  }
  res.end();
}

/** Pages at /broken/<name>/... run in a browser that lacks something. Each changes the page, unless `breaks` names another file. */
const breaks = { encoder: 'convert-worker.js' };
const broken = {
  webcodecs: html => html.replace('<head>', '<head><script>delete window.VideoDecoder</script>'),
  graphics: html => html.replace('<head>', `<head><script>
    HTMLCanvasElement.prototype.getContext = () => null;
    Object.defineProperty(navigator, 'gpu', { value: undefined });</script>`),
  wasm: html => html.replace('<head>', '<head><script>delete window.WebAssembly</script>'),
  // Lets a test take things away later, as phones do.
  fragile: html => html.replace('<head>', `<head><script>
    window.taken = { gl: [], devices: [], video: [], sound: [] };
    const { getContext } = HTMLCanvasElement.prototype;
    HTMLCanvasElement.prototype.getContext = function (...args) {
      const context = getContext.apply(this, args);
      if (context && args[0] === 'webgl2') taken.gl.push(context);
      return context;
    };
    if (window.GPUAdapter) {
      const { requestDevice } = GPUAdapter.prototype;
      GPUAdapter.prototype.requestDevice = async function (...args) {
        const device = await requestDevice.apply(this, args);
        taken.devices.push(device);
        return device;
      };
    }
    const kept = (Type, list) => class extends Type { constructor(init) { super(init); this.fail = init.error; list.push(this); } };
    window.VideoDecoder = kept(VideoDecoder, taken.video);
    window.AudioContext = class extends AudioContext { constructor(...args) { super(...args); taken.sound.push(this); } };</script>`),
  encoder: script => `delete self.VideoEncoder;\n${script}`,
  modules: html => html.replace('type="module"', 'type="unknown"').replace(' nomodule', ''),
};

const posts = new Map();
/** Calls `handler` with the body of everything that is posted to /<name>/<key>. */
export function onPost(name, handler) {
  posts.set(name, handler);
}

const server = createServer(async (req, res) => {
  const [, speed, unslowed] = req.url.match(/^\/slow\/(\w+)(\/.*)$/) ?? [null, null, req.url];
  const [, fault, rest] = unslowed.match(/^\/broken\/(\w+)(\/.*)$/) ?? [null, null, unslowed];
  const path = normalize(decodeURIComponent(new URL(rest, 'http://x').pathname));
  if (req.method === 'POST') {
    const parts = [];
    for await (const part of req) parts.push(part);
    const [, name, key] = path.split('/');
    await posts.get(name)?.(key, Buffer.concat(parts));
    return res.end();
  }
  try {
    // /site/ is the finished folder, and everything else comes from web/.
    const file = path.startsWith('/site/') ? join(project, 'dist', path.slice(6)) : join(project, 'web', path);
    let body = await readFile(file);
    if (fault && path.endsWith(breaks[fault] ?? '.html')) {
      const changed = broken[fault](String(body));
      if (changed === String(body)) throw new Error(`cannot break ${fault}`);
      body = Buffer.from(changed);
    }
    const headers = { 'content-type': types[extname(path)] ?? 'application/octet-stream', 'cache-control': 'no-store', 'accept-ranges': 'bytes' };
    // Browsers ask for videos in parts.
    const range = req.headers.range?.match(/^bytes=(\d+)-(\d*)$/);
    if (range && path.endsWith('.mp4')) {
      const [from, to] = [Number(range[1]), Math.min(body.length - 1, Number(range[2] || Infinity))];
      res.writeHead(206, { ...headers, 'content-range': `bytes ${from}-${to}/${body.length}` });
      return res.end(body.subarray(from, to + 1));
    }
    res.writeHead(200, headers);
    if (speed && path.endsWith('.mkv')) await sendSlowly(res, body, speeds[speed]);
    else res.end(body);
  } catch { res.writeHead(404).end(); }
});
await new Promise(ok => server.listen(0, '127.0.0.1', ok));

export function closeServer() {
  server.close();
  server.closeAllConnections();
}

const firefoxSettings = `
user_pref('media.autoplay.default', 0);
user_pref('media.autoplay.blocking_policy', 0);
user_pref('media.volume_scale', '0.0');
`;

/**
 * Opens a page of the server in a new window with a profile of its own, until `finished` settles or time is up.
 * Returns what `finished` gives, or an object with an `error`.
 */
export async function visit(page, { firefox = false, flags = [], seconds = 50, finished }) {
  const url = `http://127.0.0.1:${server.address().port}/${page}`;
  await mkdir(local, { recursive: true });
  // Under local/, because Ubuntu's Firefox is a snap and cannot use /tmp.
  const profile = await mkdtemp(join(local, 'browser-'));
  // Sound plays without a click, but nobody has to listen to it.
  if (firefox) await writeFile(join(profile, 'user.js'), firefoxSettings);
  const [program, args] = firefox
    ? [process.env.FIREFOX ?? 'firefox', ['--headless', '--no-remote', '--profile', profile, url]]
    : [process.env.CHROME ?? 'google-chrome', [`--user-data-dir=${profile}`, '--no-first-run', '--no-default-browser-check',
      '--autoplay-policy=no-user-gesture-required', '--mute-audio',
      '--window-size=700,820', '--disable-backgrounding-occluded-windows', '--disable-renderer-backgrounding', ...flags, url]];
  const browser = spawn(program, args, { stdio: 'ignore' });
  let timer;
  const result = await Promise.race([
    finished,
    new Promise(ok => browser.on('error', e => ok({ error: `cannot start ${program}: ${e.message}` }))),
    new Promise(ok => { timer = setTimeout(ok, seconds * 1000, { error: `no answer after ${seconds} s` }); }),
  ]);
  clearTimeout(timer);
  await stop(browser);
  await rm(profile, { recursive: true, force: true, maxRetries: 5, retryDelay: 200 }).catch(() => {});
  return result;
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

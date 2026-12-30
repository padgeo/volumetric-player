// Plays the numbered clip in real browsers and compares mesh and picture numbers from the pixels.
// Run scripts/build-site.sh first. Usage: node scripts/test-browser.mjs [name filter]
// Chrome opens small windows, because its headless mode has no WebGL 2 on some machines.
import { mkdir, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { closeServer, local, onPost, visit } from './browser.mjs';

const vulkan = ['--enable-unsafe-webgpu', '--enable-features=Vulkan', '--use-angle=vulkan']; // needed on Linux
const tests = [
  { name: 'chrome-webgl', clip: 'numbered', backend: 'webgl' },
  { name: 'chrome-webgpu', clip: 'numbered', backend: 'webgpu', flags: vulkan },
  { name: 'firefox-webgl', clip: 'numbered', backend: 'webgl', firefox: true },
  { name: 'chrome-streaming', clip: 'numbered', backend: 'webgl', run: 'streaming' },
  { name: 'firefox-streaming', clip: 'numbered', backend: 'webgl', run: 'streaming', firefox: true },
  { name: 'chrome-seeking', clip: 'numbered', backend: 'webgl', run: 'seeking' },
  { name: 'webgpu-seeking', clip: 'numbered', backend: 'webgpu', run: 'seeking', flags: vulkan },
  { name: 'firefox-seeking', clip: 'numbered', backend: 'webgl', run: 'seeking', firefox: true },
  { name: 'chrome-sound', clip: 'numbered', backend: 'webgl', run: 'sound' },
  { name: 'firefox-sound', clip: 'numbered', backend: 'webgl', run: 'sound', firefox: true },
  { name: 'chrome-own', clip: 'numbered', backend: 'auto', run: 'own' },
  { name: 'webgpu-own', clip: 'numbered', backend: 'auto', run: 'own', flags: vulkan },
  { name: 'firefox-own', clip: 'numbered', backend: 'auto', run: 'own', firefox: true },
  { name: 'chrome-model', clip: 'numbered', backend: 'webgl', run: 'model' },
  { name: 'webgpu-model', clip: 'numbered', backend: 'webgpu', run: 'model', flags: vulkan },
  { name: 'firefox-model', clip: 'numbered', backend: 'webgl', run: 'model', firefox: true },
  { name: 'chrome-phone', clip: 'numbered', backend: 'auto', run: 'phone' },
  { name: 'webgpu-phone', clip: 'numbered', backend: 'auto', run: 'phone', flags: vulkan },
  { name: 'firefox-phone', clip: 'numbered', backend: 'auto', run: 'phone', firefox: true },
  // The finished folder, in a good browser and in ones that lack something.
  { name: 'chrome-site', clip: 'showcase', backend: 'auto', run: 'site' },
  { name: 'firefox-site', clip: 'showcase', backend: 'auto', run: 'site', firefox: true },
  // This clip's pictures are one frame early. If the test passes it, the test is broken.
  { name: 'chrome-shifted', clip: 'shifted', backend: 'webgl', mustNotice: true },
].filter(t => t.name.includes(process.argv[2] ?? ''));

const waiting = new Map();
onPost('result', (name, body) => waiting.get(name)?.(JSON.parse(body)));
await mkdir(join(local, 'shots'), { recursive: true });

async function run(test) {
  const page = `sync-test.html?id=${test.name}&clip=${test.clip}&backend=${test.backend}${test.run ? `&run=${test.run}` : ''}`;
  const finished = new Promise(ok => waiting.set(test.name, ok));
  const result = await visit(page, { ...test, finished });
  if (result.shot) await writeFile(join(local, 'shots', `${test.name}.png`), Buffer.from(result.shot.split(',')[1], 'base64'));
  delete result.shot;
  // The shifted clip must be caught on every reading. Where both numbers can be read, they must differ by
  // exactly one. Around mesh keyframes they cannot be read, because the picture's layout is the wrong one.
  const { 1: byOne = 0, unreadable = 0 } = result.offsets ?? {};
  const passed = test.mustNotice
    ? !result.error && result.wrong === result.pictures && byOne > unreadable && byOne + unreadable === result.pictures
    : result.ok;
  delete result.ok;
  if (test.mustNotice) delete result.examples;
  console.log(`${passed ? 'PASS' : 'FAIL'}  ${test.name}  ${JSON.stringify(result)}`);
  return passed;
}

// A few at a time. Some tests measure time, and a busy computer would spoil that.
const results = [], queue = [...tests];
const worker = async () => {
  for (let test; (test = queue.shift());) results.push(await run(test));
};
await Promise.all([1, 2, 3, 4].map(worker));
closeServer();
process.exit(results.length && results.every(Boolean) ? 0 : 1);

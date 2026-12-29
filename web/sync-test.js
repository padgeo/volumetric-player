// Reads both frame numbers back from the pixels on the canvas, and compares them.
// See crates/volumetric-cli/src/generate.rs for what the clip looks like.
import { load } from './load.js';

const query = new URLSearchParams(location.search);
const canvas = document.querySelector('canvas');
const copy = document.createElement('canvas').getContext('2d', { willReadFrequently: true });
const CELL = 0.18, MESH_ROW = 1.05, PICTURE_ROW = -1.23;
const mismatches = [];
/** How far the picture is ahead of the mesh, and how often. */
const offsets = {};
let player, readings = 0;

/** Must run in the same task as the drawing, before the browser clears the canvas. */
function grab() {
  [copy.canvas.width, copy.canvas.height] = [canvas.width, canvas.height];
  copy.drawImage(canvas, 0, 0);
}

function pixel(x, y) {
  const [u, v] = player.project(x, y, 0);
  return copy.getImageData(Math.floor(u * canvas.width), Math.floor(v * canvas.height), 1, 1).data;
}

/** Null if the row is not a clean number: ten black or white cells, the first on and the last off. */
function number(bottom) {
  const cells = Array.from({ length: 10 }, (_, i) => {
    const [r, g, b] = pixel((i - 5 + 0.5) * CELL, bottom + CELL / 2);
    return Math.min(r, g, b) > 180 ? 1 : Math.max(r, g, b) < 75 ? 0 : NaN;
  });
  if (cells.some(Number.isNaN) || cells[0] !== 1 || cells[9] !== 0) return null;
  return cells.slice(1, 9).reduce((n, bit) => n * 2 + bit, 0);
}

/** The shape must be blue, orange and teal from bottom to top. Wrong triangles or UVs break that. */
function shapeIsRight() {
  const [[r1, g1, b1], [r2, g2, b2], [r3, g3, b3]] = [-0.6, 0, 0.6].map(y => pixel(0, y));
  return b1 > g1 && g1 > r1 && r2 > g2 && g2 > b2 && g3 > b3 && b3 > r3;
}

/** Largest difference from the painted colours, in steps of 255. Wrong video colour conversion shows up here. */
function colourError() {
  const painted = [[-0.6, [27, 84, 170]], [0, [232, 104, 44]], [0.6, [0, 150, 130]]];
  return Math.max(...painted.map(([height, colour]) => {
    const [u, v] = player.project(0, height, 0);
    const { data } = copy.getImageData(u * canvas.width - 50, v * canvas.height - 15, 100, 30);
    let best = 255; // the stripes move, so look for the closest pixel nearby
    for (let i = 0; i < data.length; i += 4) best = Math.min(best, Math.max(...colour.map((c, k) => Math.abs(c - data[i + k]))));
    return best;
  }));
}

function check(phase, expected = player.frame) {
  grab();
  const mesh = number(MESH_ROW), picture = number(PICTURE_ROW), shape = shapeIsRight();
  readings++;
  const count = player.frameCount;
  const offset = mesh === null || picture === null ? 'unreadable' : (picture - mesh + count) % count;
  offsets[offset] = (offsets[offset] ?? 0) + 1;
  const right = [mesh, picture, player.frame].every(n => n === expected) && shape;
  if (!right) mismatches.push({ phase, expected, reported: player.frame, mesh, picture, shape });
}

const pause = () => new Promise(ok => setTimeout(ok, 1));
const refresh = () => new Promise(requestAnimationFrame);
const need = (ok, message) => { if (!ok) throw new Error(message); };

async function run() {
  player = await load(canvas, `clip/${query.get('clip')}/clip.gltf`, query.get('backend'));
  const count = player.frameCount, frameMs = 1000 / player.fps;
  const result = { backend: player.backend, frames: count };

  // 1. Every frame in order, twice, so the jump from the last frame to the first is covered too.
  let now = 1000;
  for (let n = 0; n < count * 2; n++, now += frameMs) {
    for (const end = performance.now() + 5000; !player.tick(now); await pause()) {
      need(performance.now() < end, `frame ${n} never appeared`);
    }
    check('step', n % count);
    if (n === 20) {
      result.shot = copy.canvas.toDataURL();
      result.colourError = colourError();
    }
  }

  // 2. Pausing holds the picture, a new canvas size redraws it, and playing carries on from there.
  player.pause();
  const held = player.frame;
  for (let i = 0; i < 20; i++, now += frameMs) need(!player.tick(now), 'a paused clip moved');
  [canvas.width, canvas.height] = [500, 760];
  player.resize(500, 760);
  need(player.tick(now), 'a resized canvas was not redrawn');
  check('resize', held);
  player.play();
  for (const end = performance.now() + 5000; !player.tick(now); await pause()) need(performance.now() < end, 'play did not resume');
  check('resume', (held + 1) % count);

  // 3. Normal playback for two loops, checking every picture shown.
  let first, last = player.frame, moved = 0, shown = 0, time;
  while (moved < count * 2) {
    time = await refresh();
    if (!player.tick(time)) continue;
    check('play');
    if (first === undefined) first = time; else { moved += (player.frame - last + count) % count; shown++; }
    last = player.frame;
  }
  result.playedFps = +(moved * 1000 / (time - first)).toFixed(2);
  result.skipped = moved - shown;
  need(Math.abs(result.playedFps / player.fps - 1) < 0.05, `played at ${result.playedFps} fps instead of ${player.fps}`);
  need(result.colourError <= 10, `colours are off by ${result.colourError}`);
  await checkPage();
  return result;
}

/** 4. The real page plays, and its button pauses and resumes. */
async function checkPage() {
  const page = document.createElement('iframe');
  [page.width, page.height, page.src] = [640, 400, 'index.html'];
  canvas.replaceWith(page);
  await new Promise(ok => page.onload = ok);
  const status = () => page.contentDocument.querySelector('output').value;
  const button = page.contentDocument.querySelector('button');
  const changes = async (from, ms) => {
    for (const end = performance.now() + ms; performance.now() < end; await refresh()) if (status() !== from) return true;
    return false;
  };
  for (const end = performance.now() + 10000; !status().startsWith('Frame'); await refresh()) {
    need(performance.now() < end, `the page never started: ${status()}`);
  }
  need(await changes(status(), 1000), 'the page does not play');
  button.click();
  need(button.textContent === 'Play' && !await changes(status(), 300), 'the button does not pause');
  button.click();
  need(button.textContent === 'Pause' && await changes(status(), 1000), 'the button does not resume');
}

let result;
try { result = await run(); } catch (e) { result = { error: String(e.message ?? e) }; }
Object.assign(result, { readings, wrong: mismatches.length, offsets, examples: mismatches.slice(0, 3) });
result.ok = !result.error && readings > 0 && mismatches.length === 0;
await fetch(`result/${query.get('id')}`, { method: 'POST', body: JSON.stringify(result) });
document.title = result.ok ? 'PASS' : 'FAIL';

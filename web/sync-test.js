// Reads both frame numbers back from the pixels on the canvas, and compares them.
// See crates/volumetric-cli/src/generate.rs for what the clip looks like.
import { convert } from './convert.js';
import { load } from './load.js';

const query = new URLSearchParams(location.search);
let canvas = document.querySelector('canvas');
const copy = document.createElement('canvas').getContext('2d', { willReadFrequently: true });
const CELL = 0.18, MESH_ROW = 1.05, PICTURE_ROW = -1.23;
const mismatches = [];
/** How far the picture is ahead of the mesh, and how often. */
const offsets = {};
let player, readings = 0;
const clipUrl = (name, speed) => `${speed ? `slow/${speed}/` : ''}clip/${name}/clip.gltf`;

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
  const opened = await load(canvas, clipUrl(query.get('clip')), query.get('backend'));
  player = opened.player;
  await opened.downloaded; // streaming has its own test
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
  // From the side, both numbers must still be where the camera says they are.
  // Slightly from below, because from above the shape hides the lower row.
  player.orbit(0.6, -0.15);
  player.zoom(0.9);
  need(player.tick(now), 'moving the camera did not redraw');
  check('orbit', held);
  player.resetView();
  need(player.tick(now), 'resetting the view did not redraw');
  check('reset', held);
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

/** 4. The real page: it plays the showcase, and its controls do what they say. */
async function checkPage(url = 'index.html') {
  const page = document.createElement('iframe');
  [page.width, page.height, page.src] = [640, 640, url];
  canvas.replaceWith(page);
  await new Promise(ok => page.onload = ok);
  const { contentDocument: doc, contentWindow: win } = page;
  const [view, status] = [doc.querySelector('canvas'), doc.querySelector('output')];
  const button = name => [...doc.querySelectorAll('button')].find(b => b.textContent === name);
  const changes = async (from, ms) => {
    for (const end = performance.now() + ms; performance.now() < end; await refresh()) if (status.value !== from) return true;
    return false;
  };
  for (const end = performance.now() + 20000; !status.value.includes('frame'); await refresh()) {
    need(performance.now() < end, `the page never started: ${status.value}`);
  }
  need(await changes(status.value, 1000), 'the page does not play');

  /** Does something, then copies the next picture the page draws. */
  const after = action => new Promise(ok => {
    action();
    win.requestAnimationFrame(() => {
      const small = Object.assign(document.createElement('canvas'), { width: 80, height: 80 }).getContext('2d');
      small.drawImage(view, 0, 0, 80, 80);
      ok(small.getImageData(0, 0, 80, 80).data);
    });
  });
  const difference = (a, b) => a.reduce((sum, v, i) => sum + Math.abs(v - b[i]), 0) / a.length;
  const pointer = (type, x, y) => view.dispatchEvent(new win.PointerEvent(type, { pointerId: 1, clientX: x, clientY: y, button: 0, buttons: 1, bubbles: true }));

  const press = name => { const b = button(name); need(b, `there is no ${name} button`); b.click(); };
  const reset = () => press('Reset view');
  await after(() => press('Pause'));
  const start = await after(reset);
  need(start.some(v => v > 150), 'the showcase is not visible');
  need(button('Play') && !await changes(status.value, 300), 'the button does not pause');
  const steps = {
    drag: () => { pointer('pointerdown', 300, 300); pointer('pointermove', 420, 340); pointer('pointerup', 420, 340); },
    wheel: () => view.dispatchEvent(new win.WheelEvent('wheel', { deltaY: -300, bubbles: true, cancelable: true })),
    key: () => view.dispatchEvent(new win.KeyboardEvent('keydown', { key: 'ArrowRight', bubbles: true })),
    light: () => press('Lighting'),
  };
  for (const [name, step] of Object.entries(steps)) {
    need(difference(start, await after(step)) > 0.5, `${name} does not change the picture`);
    if (name === 'light') step();
    need(difference(start, await after(reset)) < 0.1, `the view does not reset after ${name}`);
  }
  const slider = doc.querySelector('input');
  const slide = async value => {
    slider.value = value;
    slider.dispatchEvent(new win.Event('input'));
    slider.dispatchEvent(new win.Event('change'));
    for (const end = performance.now() + 3000; !status.value.includes(`frame ${value + 1} of`); await refresh()) {
      need(performance.now() < end, `the timeline does not go to ${value}: ${status.value}`);
    }
    return after(reset); // drawn again, because browsers clear the canvas after showing it
  };
  const from = +slider.value;
  need(difference(start, await slide((from + 120) % 240)) > 0.5, 'the timeline does not change the picture');
  need(doc.getElementById('time').textContent.endsWith('/ 0:08') && button('Play'), 'the timeline shows or does the wrong thing');
  need(difference(start, await slide(from)) < 0.1, 'the timeline does not go back');
  // Dragging holds the clip, and letting go carries on, even without a `change` event.
  press('Play');
  slider.dispatchEvent(new win.Event('input'));
  const heldAt = await after(() => {}) && status.value;
  await changes(status.value, 200); // the picture asked for may still be on its way
  need(heldAt && !await changes(status.value, 200), 'dragging does not hold the clip');
  slider.dispatchEvent(new win.Event('pointerup'));
  need(await changes(status.value, 1000), 'the clip does not go on after dragging');
  press('Pause');
  await slide(from);
  const speaker = button('Sound');
  for (const on of ['true', 'false']) {
    press('Sound');
    await refresh();
    await refresh();
    need(speaker.getAttribute('aria-pressed') === on, 'the Sound button does not work');
  }
  // The uncompressed copy must look the same, on the same frame.
  const [small, compared] = [status.value, button('Uncompressed')];
  for (const end = performance.now() + 5000; compared.disabled; await refresh()) {
    need(performance.now() < end, 'the uncompressed copy is never offered');
  }
  const switched = async on => {
    press('Uncompressed');
    for (const end = performance.now() + 20000; compared.getAttribute('aria-pressed') !== String(on); await refresh()) {
      need(performance.now() < end, `the uncompressed copy did not switch: ${compared.textContent}`);
    }
    return after(() => {});
  };
  const change = difference(start, await switched(true));
  need(change < 0.5, `compression changes the picture by ${change}`);
  const [bigSize, smallSize] = [status.value, small].map(parseFloat);
  need(bigSize > 2 * smallSize, `the sizes are ${bigSize} and ${smallSize} MB`);
  need(status.value.split(',')[1] === small.split(',')[1], 'switching changed the frame');
  need(difference(start, await switched(false)) < 0.1, 'the compressed clip does not come back');
  press('Play');
  need(await changes(status.value, 1000), 'the button does not resume');
}

/**
 * Plays one loop of a clip over a connection that the test server slows down, and checks every picture.
 * Times are in seconds from the request.
 */
async function stream(name, speed) {
  const fresh = Object.assign(document.createElement('canvas'), { width: 640, height: 640 });
  canvas.replaceWith(fresh);
  canvas = fresh;
  const begin = performance.now(), since = () => +((performance.now() - begin) / 1000).toFixed(2);
  const opened = await load(canvas, clipUrl(name, speed), query.get('backend'));
  player = opened.player;
  const seen = { first: null, start: null, end: null, stops: 0, skipped: 0, failure: null };
  opened.downloaded.then(() => { seen.end = since(); }, e => { seen.failure = String(e.message ?? e); });
  let last = null, waiting = true;
  while (last !== player.frameCount - 1 && !seen.failure) {
    need(performance.now() < begin + 25_000, `${speed}: stuck at frame ${last}, ${JSON.stringify(seen)}`);
    const drawn = player.tick(await refresh());
    if (player.buffering && !waiting) seen.stops++;
    waiting = player.buffering;
    if (!drawn) continue;
    if (name === 'numbered') check(`${speed} connection`);
    if (last === null) seen.first = since();
    if (last !== null && seen.start === null) seen.start = since();
    if (last !== null) seen.skipped += player.frame - last - 1;
    last = player.frame;
  }
  seen.last = last;
  return seen;
}

/** The test server's speeds are described in scripts/test-browser.mjs. */
async function runStreaming() {
  const result = {};
  const run = async (name, speed) => result[`${name} ${speed}`] = await stream(name, speed);
  const about = (what, s) => `${what}: ${JSON.stringify(s)}`;

  const fast = await run('numbered', 'fast');
  need(fast.start < fast.end && fast.stops === 0, about('a fast connection must start early and not stop', fast));
  const slow = await run('numbered', 'slow');
  need(slow.first < 1 && slow.start < slow.end - 1 && slow.stops === 0, about('a slow one must wait once, then play through', slow));
  const gap = await run('numbered', 'gap');
  need(gap.stops === 1 && gap.start < gap.end - 1, about('a gap must stop playback once', gap));
  for (const s of [fast, slow, gap]) need(s.skipped <= 1, about('frames were skipped', s));
  const cut = await run('numbered', 'cut');
  need(cut.failure && cut.last !== null, about('a lost connection must be reported', cut));
  // The goal from the plan: a first picture within two seconds at 50 Mbit/s.
  const real = await run('showcase', '50mbit');
  need(real.first < 2 && real.start < real.end && real.stops === 0, about('the showcase must start in time', real));
  return result;
}

/** Random numbers that are the same in every run. */
function dice(seed) {
  return n => {
    seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
    return Math.floor(seed / 2 ** 32 * n);
  };
}

/** Ticks until the last seek is done. Returns how many pictures appeared. */
async function settle(what, now = () => performance.now()) {
  let drawn = 0;
  for (const end = performance.now() + 5000; ;) {
    if (player.tick(now())) drawn++;
    if (!player.seeking) return drawn;
    need(performance.now() < end, `${what} never finished`);
    await pause();
  }
}

async function runSeeking() {
  // A picture from before a jump can still arrive after it. The player tells them apart by their times, so a jump
  // must never use a time again. Breaking this rarely shows, so it is checked here and not left to luck.
  let newest = -1, jumped = false, reused = 0;
  window.VideoDecoder = class extends VideoDecoder {
    reset() { jumped = true; super.reset(); }
    decode(chunk) {
      if (jumped && chunk.timestamp <= newest) reused++;
      jumped = false;
      newest = Math.max(newest, chunk.timestamp);
      super.decode(chunk);
    }
  };
  const opened = await load(canvas, clipUrl(query.get('clip')), query.get('backend'));
  player = opened.player;
  await opened.downloaded;
  const count = player.frameCount, random = dice(7);
  await settle('the first picture');

  // 1. While paused: 200 random jumps, and the awkward places.
  player.pause();
  const targets = [0, count - 1, 0, 24, 25, 26, 25, 25, 51, 52, 53, 58, 59, ...Array.from({ length: 200 }, () => random(count))];
  const begin = performance.now();
  for (const target of targets) {
    player.seek(target);
    await settle(`seeking to ${target}`);
    check('seek', target);
  }
  const result = { seeks: targets.length, msPerSeek: +((performance.now() - begin) / targets.length).toFixed(1) };

  need(reused === 0, `${reused} jumps used times again`);

  // 2. While dragging, targets come faster than pictures. Some must show on the way, and the last must win.
  for (let round = 0; round < 5; round++) {
    let target, drawn = 0;
    for (let i = 0; i < 40; i++) {
      player.seek(target = random(count));
      if (player.tick(await refresh())) { drawn++; check('drag'); }
    }
    drawn += await settle('dragging');
    check('drag', target);
    need(drawn >= 5, `only ${drawn} pictures while dragging`);
  }

  // 3. While playing: it carries on from the target, and every picture still fits.
  player.play();
  for (let i = 0; i < 15; i++) {
    const target = i === 0 ? count - 3 : random(count);
    player.seek(target);
    const seen = [];
    for (const end = performance.now() + 5000; seen.length < 6;) {
      need(performance.now() < end, `playing did not go on after ${target}`);
      if (player.tick(await refresh())) { check('seek and play'); seen.push(player.frame); }
    }
    const first = seen.indexOf(target);
    need(first >= 0 && first <= 1, `went to ${seen} instead of ${target}`);
    need((seen.at(-1) - target + count) % count <= 9, `after ${target} came ${seen}`);
  }

  need(reused === 0, `${reused} jumps used times again`);

  // 4. To a part that has not arrived yet: it waits for the download, then goes on from there.
  const fresh = Object.assign(document.createElement('canvas'), { width: 640, height: 640 });
  canvas.replaceWith(fresh);
  canvas = fresh;
  const slow = await load(canvas, clipUrl(query.get('clip'), 'fast'), query.get('backend'));
  player = slow.player;
  player.tick(await refresh());
  need(player.framesReady < 80, 'the download was too fast for this test');
  player.seek(80);
  player.tick(await refresh());
  need(player.buffering, 'a seek past the download does not say that it waits');
  await settle('seeking past the download');
  check('late seek', 80);
  while (player.frame !== 0) if (player.tick(await refresh())) check('late seek and play');
  await slow.downloaded;
  return result;
}

/** Listens to the clip. Every frame has its own pitch: see crates/volumetric-cli/src/sound.rs. */
async function runSound() {
  let ear;
  const connect = AudioNode.prototype.connect;
  AudioNode.prototype.connect = function (to, ...rest) {
    if (to instanceof AudioDestinationNode) {
      if (ear?.context !== this.context) ear = new AnalyserNode(this.context, { fftSize: 2048 });
      connect.call(this, ear);
    }
    return connect.call(this, to, ...rest);
  };
  const samples = new Float32Array(2048);
  const SIZE = 720;
  /** The frame whose pitch is being mixed right now, or null if it is quiet. */
  const hear = () => {
    ear.getFloatTimeDomainData(samples);
    const part = samples.subarray(2048 - SIZE);
    if (Math.sqrt(part.reduce((sum, v) => sum + v * v, 0) / SIZE) < 0.02) return null;
    let best = 0, frame = 0;
    for (let n = 0; n < player.frameCount; n++) {
      const step = 2 * Math.PI * (600 + 60 * n) / ear.context.sampleRate;
      let re = 0, im = 0;
      for (let i = 0; i < SIZE; i++) {
        const v = part[i] * (1 - Math.cos(2 * Math.PI * i / SIZE));
        re += v * Math.cos(step * i);
        im += v * Math.sin(step * i);
      }
      if (re * re + im * im > best) [best, frame] = [re * re + im * im, n];
    }
    return frame;
  };
  /** How long mixed sound takes to reach the ears, in frames. */
  const latency = now => {
    const { contextTime, performanceTime } = ear.context.getOutputTimestamp();
    return (ear.context.currentTime - contextTime - (now - performanceTime) / 1000) * player.fps;
  };

  const opened = await load(canvas, clipUrl(query.get('clip')), query.get('backend'));
  player = opened.player;
  await opened.downloaded;
  need(player.hasSound && !player.sound, 'the sound should be there, but off');
  const count = player.frameCount;
  let last, moved = 0, skipped = 0;
  const lags = [], latencies = [];
  /** Plays a number of frames. If `listen`, compares the sound with each picture. */
  const watch = async (frames, listen) => {
    for (const end = performance.now() + frames * 1000 / player.fps + 5000; frames > 0;) {
      need(performance.now() < end, 'playing stopped');
      const now = await refresh();
      if (!player.tick(now)) continue;
      check('sound');
      const step = last === undefined ? 1 : (player.frame - last + count) % count;
      last = player.frame;
      [moved, skipped, frames] = [moved + step, skipped + step - 1, frames - step];
      if (!listen) continue;
      const [heard, late] = [hear(), latency(performance.now())];
      need(heard !== null, `silence at frame ${last}`);
      const ahead = (heard - last + count * 1.5) % count - count / 2;
      lags.push(ahead - late);
      latencies.push(late);
    }
  };
  await watch(20, false);
  player.sound = true;
  const context = () => ear?.context.state === 'running';
  for (const end = performance.now() + 5000; !context(); player.tick(await refresh())) need(performance.now() < end, 'the sound never started');
  await watch(15, false);
  // Three loops, then jumps.
  [moved, skipped] = [0, 0];
  const begin = performance.now();
  await watch(count * 3, true);
  const playedFps = +(moved * 1000 / (performance.now() - begin)).toFixed(2);
  const result = { playedFps, skipped };
  const random = dice(3);
  for (let i = 0; i < 12; i++) {
    player.seek(random(count));
    await settle('a seek with sound');
    last = player.frame;
    await watch(12, false); // the sound joins in after a moment
    await watch(10, true);
  }
  lags.sort((a, b) => a - b);
  const ms = frames => Math.round(frames * 1000 / player.fps);
  Object.assign(result, {
    readings: lags.length,
    soundLeadsByMs: { least: ms(lags[0]), middle: ms(lags[lags.length >> 1]), most: ms(lags.at(-1)) },
    latencyMs: ms(latencies.reduce((a, b) => a + b, 0) / latencies.length),
  });
  // People start to notice at about 45 ms early or 125 ms late.
  need(lags[0] > -2.5 && lags.at(-1) < 2.5 && Math.abs(lags[lags.length >> 1]) < 1, `sound and picture drift apart: ${JSON.stringify(result)}`);
  need(Math.abs(playedFps / player.fps - 1) < 0.02, `played at ${playedFps} fps with sound`);
  need(skipped <= 6, `skipped ${skipped} pictures with sound`);

  player.pause();
  for (let i = 0; i < 12; i++) player.tick(await refresh());
  need(hear() === null, 'a paused clip still makes sound');
  player.play();
  await watch(12, false);
  await watch(5, true);
  player.sound = false;
  await watch(30, false);
  need(!player.sound && ear.context.state === 'closed', 'the sound does not turn off');
  AudioNode.prototype.connect = connect;
  return result;
}

/** The finished folder: the player, and the recording where the player cannot run. */
async function runSite() {
  await checkPage('site/index.html');
  let page = document.querySelector('iframe');
  const open = async url => {
    const next = Object.assign(document.createElement('iframe'), { width: 640, height: 640, src: url });
    page.replaceWith(next);
    page = next;
    await new Promise(ok => next.onload = ok);
    return next.contentDocument;
  };
  const visible = e => e.getClientRects().length > 0;
  for (const fault of ['webcodecs', 'graphics', 'wasm', 'modules']) {
    const doc = await open(`broken/${fault}/site/index.html`);
    const [video, status] = [doc.querySelector('video'), doc.querySelector('output')];
    for (const end = performance.now() + 8000; !(video.currentTime > 0.3); await pause()) {
      need(performance.now() < end, `${fault}: the recording does not play: ${status.value} ${video.error?.message ?? ''}`);
    }
    need(visible(video) && video.videoWidth > 0 && Math.abs(video.duration - 8) < 0.1, `${fault}: the recording is wrong`);
    need(![...doc.querySelectorAll('canvas, button, input')].some(visible), `${fault}: the player's controls still show`);
    need(status.value.includes('recording'), `${fault}: nothing says that this is a recording`);
  }
  // Losing the connection is not the browser's fault.
  const doc = await open('slow/cut/site/index.html');
  const status = doc.querySelector('output');
  for (const end = performance.now() + 25_000; !status.value.includes('interrupted'); await pause()) {
    need(performance.now() < end, `a lost connection is not reported: ${status.value}`);
  }
  need(!visible(doc.querySelector('video')), 'a lost connection shows the recording');
  readings++;
  return {};
}

/** A visitor's own files: good ones play, and bad ones say why and change nothing. */
async function runOwn() {
  const bytes = async path => new Uint8Array(await (await fetch(path)).arrayBuffer());
  const [gltf, mkv, bigGltf, bigMkv] = await Promise.all(['numbered/clip.gltf', 'numbered/clip.mkv', 'showcase/clip.gltf', 'showcase/clip.mkv'].map(f => bytes(`clip/${f}`)));
  const page = Object.assign(document.createElement('iframe'), { width: 640, height: 640, src: 'index.html' });
  canvas.replaceWith(page);
  await new Promise(ok => page.onload = ok);
  const { contentDocument: doc, contentWindow: win } = page;
  const find = id => doc.getElementById(id);
  const status = doc.querySelector('output');
  const until = async (test, what) => {
    for (const end = performance.now() + 10_000; !test(); await refresh()) {
      need(performance.now() < end, `${what}: status "${status.value}", message "${find('message').textContent}"`);
    }
  };
  const file = (name, ...parts) => new win.File(parts, name);
  const give = files => { const data = new win.DataTransfer(); for (const f of files) data.items.add(f); return data; };
  const choose = (...files) => {
    find('message').textContent = ''; // so that an older message cannot pass for the new one
    find('files').files = give(files).files;
    find('files').dispatchEvent(new win.Event('change'));
  };
  /** Waits until a clip with this many frames moves. */
  const plays = async (frames, what) => {
    await until(() => status.value.endsWith(`of ${frames}`), what);
    const from = status.value;
    await until(() => status.value !== from && status.value.endsWith(`of ${frames}`), `${what}, moving`);
  };
  const says = (text, what) => until(() => find('message').textContent.includes(text), what);
  const edited = change => { const g = JSON.parse(new TextDecoder().decode(gltf)); change(g); return file('clip.gltf', JSON.stringify(g)); };
  const media = g => g.extensions.MPEG_media.media[0].alternatives[0];
  const good = () => [file('clip.gltf', gltf), file('clip.mkv', mkv)];

  await plays(240, 'the showcase');
  await until(() => !find('open').disabled && !find('original').disabled, 'the buttons');
  need(find('showcase').hidden, 'the Showcase button is there too early');

  // 1. Good files, and nothing goes over the network, whatever address the file names.
  const requests = () => win.performance.getEntriesByType('resource').length;
  const [before, sent] = [requests(), win.fetch];
  let fetched = 0;
  win.fetch = (...a) => { fetched++; return sent(...a); };
  find('sound').click();
  await until(() => find('sound').getAttribute('aria-pressed') === 'true', 'sound');
  choose(...good());
  await plays(90, 'chosen files');
  need(find('sound').getAttribute('aria-pressed') === 'false', 'the sound stayed on');
  need(find('original').hidden && !find('showcase').hidden && find('hint').textContent.includes('“clip.gltf”'), 'the page does not say that this is another clip');
  need(find('light').getAttribute('aria-pressed') === 'false', 'an unlit clip is lit');
  need(find('time').textContent.endsWith('/ 0:03'), 'the timeline has the wrong length');
  find('play').click();
  find('timeline').value = 89;
  find('timeline').dispatchEvent(new win.Event('input'));
  find('timeline').dispatchEvent(new win.Event('change'));
  await until(() => status.value.includes('frame 90 of'), 'seeking in an own clip');
  // Dropped, with a changed name, and while the clip before is paused.
  const over = new win.DragEvent('dragover', { dataTransfer: give(good()), bubbles: true, cancelable: true });
  doc.body.dispatchEvent(over);
  need(over.defaultPrevented && doc.body.classList.contains('dropping'), 'the page does not take dropped files');
  doc.body.dispatchEvent(new win.DragEvent('drop', { dataTransfer: give([file('clip (1).mkv', bigMkv), file('mine.gltf', bigGltf)]), bubbles: true, cancelable: true }));
  need(!doc.body.classList.contains('dropping'), 'the page still waits for a drop');
  await plays(240, 'dropped files');
  need(find('hint').textContent.includes('“mine.gltf”') && find('play').textContent === 'Pause', 'the dropped clip shows wrongly');
  // One at a time, in both orders. The address in the file must not be used.
  choose(edited(g => { media(g).uri = 'https://example.invalid/some/clip.mkv'; }));
  await says('Now choose “clip.mkv”', 'only the .gltf file');
  choose(good()[1]);
  await plays(90, 'the .mkv file after it');
  choose(good()[1]);
  await says('Now choose the .gltf', 'only the .mkv file');
  choose(file('mine.gltf', gltf));
  await until(() => find('hint').textContent.includes('“mine.gltf”'), 'the .gltf file after it');
  need(fetched === 0 && requests() === before, `opening files made ${fetched} requests`);

  // 2. Bad files. Each says what is wrong, and the clip before goes on playing.
  const damaged = mkv.slice();
  for (let i = 0; i < 400; i++) damaged[200_000 + i * 7] ^= 0x5a;
  // Says that its pictures are 16 pixels wider than they are.
  const wide = mkv.slice(), width = JSON.parse(new TextDecoder().decode(gltf)).textures[0].extensions.MPEG_texture_video.width;
  const at = wide.findIndex((v, i) => v === 0xB0 && wide[i + 1] === 0x82 && wide[i + 2] === width >> 8 && wide[i + 3] === (width & 255));
  need(at > 0, 'cannot find the width in the clip');
  [wide[at + 2], wide[at + 3]] = [(width + 16) >> 8, (width + 16) & 255];
  const bad = {
    'a picture': [[file('photo.png', 'x')], 'two files'],
    'two clips': [[...good(), file('b.gltf', gltf)], 'several clips'],
    'not JSON': [[file('clip.gltf', 'hello'), good()[1]], 'not a glTF file'],
    'another model': [[file('box.gltf', '{"asset":{"version":"2.0"}}')], 'does not describe a clip'],
    'an empty video': [[good()[0], file('clip.mkv')], 'incomplete'],
    'half a video': [[good()[0], file('clip.mkv', mkv.subarray(0, mkv.length >> 1))], 'incomplete'],
    'a damaged video': [[good()[0], file('clip.mkv', damaged)], 'damaged'],
    'the wrong video': [[good()[0], file('clip.mkv', bigMkv)], 'does not match'],
    'not a video': [[good()[0], file('clip.mkv', new Uint8Array(50_000).fill(7))], 'Cannot open'],
    'the wrong size': [[edited(g => { g.textures[0].extensions.MPEG_texture_video.width += 16; }), file('clip.mkv', wide)], 'size that the file says'],
    'an impossible size': [[edited(g => { g.textures[0].extensions.MPEG_texture_video.width = 4e9; }), good()[1]], 'how large'],
    'an unknown codec': [[edited(g => { for (const t of media(g).tracks) t.codecs = t.codecs.replace(/^vp09.*/, 'vp09.99.99.99'); }), good()[1]], 'Cannot open'],
  };
  const messages = {};
  for (const [what, [files, text]] of Object.entries(bad)) {
    choose(...files);
    await says(text, what);
    messages[what] = find('message').textContent;
    await plays(90, `after ${what}`);
    need(find('hint').textContent.includes('“mine.gltf”') && doc.body.className === '', `${what} changed the page`);
  }
  choose();
  await refresh();

  // 3. Many clips, one after the other and all at once. The last one wins, and nothing is left behind.
  let failures = 0;
  win.addEventListener('error', () => failures++);
  win.addEventListener('unhandledrejection', () => failures++);
  for (let i = 0; i < 20; i++) {
    choose(file(`turn${i}.gltf`, gltf), good()[1]);
    await until(() => find('hint').textContent.includes(`“turn${i}.gltf”`), `clip ${i} in a row`);
  }
  for (let i = 0; i < 10; i++) {
    choose(file(`fast${i}.gltf`, i % 2 ? gltf : bigGltf), file('clip.mkv', i % 2 ? mkv : bigMkv));
    if (i % 3 === 0) await refresh();
  }
  await until(() => find('hint').textContent.includes('“fast9.gltf”'), 'the last of many');
  await plays(90, 'the last of many');
  need(find('message').textContent === '', `a message stayed: ${find('message').textContent}`);
  find('showcase').click();
  await plays(240, 'the showcase again');
  need(find('showcase').hidden && !find('original').hidden && doc.querySelectorAll('canvas').length === 1, 'the showcase did not come back whole');
  need(failures === 0, `${failures} errors while switching`);
  readings++;
  return { messages };
}

let result;
/** What phones do to a page in the background: its graphics, video decoder and sound go away. */
async function runPhone() {
  const page = Object.assign(document.createElement('iframe'), { width: 720, height: 340, src: 'broken/fragile/index.html' });
  canvas.replaceWith(page);
  await new Promise(ok => page.onload = ok);
  const { contentDocument: doc, contentWindow: win } = page;
  const status = doc.querySelector('output'), find = id => doc.getElementById(id);
  const view = () => doc.querySelector('canvas');
  const until = async (test, what, ms = 8000) => {
    for (const end = performance.now() + ms; !test(); await refresh()) need(performance.now() < end, `${what}: ${status.value}`);
  };
  const moves = async what => { const from = status.value; await until(() => status.value !== from && status.value.includes('frame'), what); };
  /** What the page draws next. Turning the lights off and on makes it draw. */
  const look = () => new Promise(ok => {
    find('light').click();
    find('light').click();
    win.requestAnimationFrame(() => {
      const small = Object.assign(document.createElement('canvas'), { width: 80, height: 80 }).getContext('2d');
      small.drawImage(view(), 0, 0, 80, 80);
      ok(small.getImageData(0, 0, 80, 80).data);
    });
  });
  const difference = (a, b) => a.reduce((sum, v, i) => sum + Math.abs(v - b[i]), 0) / a.length;
  const drag = () => {
    const pointer = (type, x) => view().dispatchEvent(new win.PointerEvent(type, { pointerId: 1, clientX: x, clientY: 100, button: 0, buttons: 1, bubbles: true }));
    pointer('pointerdown', 300); pointer('pointermove', 400); pointer('pointerup', 400);
  };
  const last = list => list[list.length - 1];
  const { taken } = win;
  const loseGraphics = async () => {
    const old = view();
    if (taken.devices.length) last(taken.devices).destroy();
    else last(taken.gl).getExtension('WEBGL_lose_context').loseContext();
    await until(() => view() !== old, 'no new canvas after the graphics were lost');
  };
  const loseDecoder = (name = 'QuotaExceededError') => {
    const decoder = last(taken.video);
    decoder.close();
    decoder.fail(new win.DOMException('taken away by the test', name));
  };
  const recorded = () => doc.body.className === 'recorded';

  await until(() => status.value.includes('frame') && !find('original').disabled, 'the page never started', 20_000);
  need(view().clientHeight > 340 * 0.45, `on its side, a phone gives the clip only ${view().clientHeight} of 340 pixels`);
  need(doc.documentElement.scrollHeight <= 340 && doc.documentElement.scrollWidth <= 720, 'the page does not fit a phone on its side');

  await loseGraphics();
  await moves('playing does not go on with new graphics');
  // Paused, everything must look the same as before.
  drag();
  find('play').click();
  await refresh();
  const [frame, before] = [status.value, await look()];
  need(before.some(v => v > 150), 'the clip is not visible');
  const same = async what => {
    // The picture has to be decoded again first.
    let now;
    for (const end = performance.now() + 4000; difference(before, now = await look()) > 0.1; await refresh()) {
      need(performance.now() < end, `${what}: the picture is not the same`);
    }
    need(status.value === frame && find('play').textContent === 'Play', `${what}: ${frame} became ${status.value}`);
  };
  await same('nothing happened');
  await loseGraphics();
  await same('new graphics');
  drag();
  need(difference(before, await look()) > 0.5, 'dragging does nothing on the new canvas');
  const decoders = taken.video.length;
  loseDecoder();
  await until(() => taken.video.length > decoders, 'no new decoder while paused');
  need(status.value === frame, 'a new decoder changed the frame');
  find('play').click();
  await moves('playing does not go on after a pause');
  // The browser may do this as often as it likes.
  for (let i = 0; i < 3; i++) { loseDecoder(); await moves('playing does not go on with a new decoder'); }

  if (!find('sound').disabled) {
    find('sound').click();
    await until(() => last(taken.sound)?.state === 'running', 'the sound does not start');
    await last(taken.sound).suspend();
    await moves('the clip stops with the sound');
    await until(() => last(taken.sound).state === 'running', 'the sound does not come back', 3000);
    await moves('the clip stops when the sound comes back');
    need(find('sound').getAttribute('aria-pressed') === 'true', 'the sound was turned off');
  }

  // One failure of any other kind is forgiven. A video that keeps failing is not.
  loseDecoder('EncodingError');
  await moves('one failure stops the clip');
  need(!recorded(), 'one failure shows the recording');
  loseDecoder('EncodingError');
  await until(recorded, 'a video that keeps failing is not given up');
  readings++;
  return { canvases: taken.devices.length || taken.gl.length, decoders: taken.video.length };
}

const QUARTERS = [[220, 30, 30], [30, 180, 30], [30, 30, 220], [220, 220, 30]];

/** A PNG with four colours. */
async function quarters() {
  const picture = new OffscreenCanvas(64, 64), pen = picture.getContext('2d');
  QUARTERS.forEach((colour, i) => {
    pen.fillStyle = `rgb(${colour})`;
    pen.fillRect(i % 2 * 32, (i >> 1) * 32, 32, 32);
  });
  return new Uint8Array(await (await picture.convertToBlob()).arrayBuffer());
}

/** A GLB file with a square of four colours. It slides 3 to the right in 1 s, or 3 up in `up` s. `change` edits its description. */
function makeModel(png, change = () => {}, up = 2) {
  const parts = [], views = [], accessors = [];
  let length = 0;
  const view = bytes => {
    views.push({ buffer: 0, byteOffset: length, byteLength: bytes.length });
    const padded = new Uint8Array(Math.ceil(bytes.length / 4) * 4);
    padded.set(bytes);
    parts.push(padded);
    length += padded.length;
    return views.length - 1;
  };
  const floats = (type, size, values) => {
    const items = Array.from({ length: values.length / size }, (_, i) => values.slice(i * size, (i + 1) * size));
    const ends = f => Array.from({ length: size }, (_, i) => f(...items.map(v => v[i])));
    accessors.push({ bufferView: view(new Uint8Array(new Float32Array(values).buffer)), componentType: 5126, type, count: items.length, min: ends(Math.min), max: ends(Math.max) });
    return accessors.length - 1;
  };
  const POSITION = floats('VEC3', 3, [0, 0, 0, 1, 0, 0, 1, 1, 0, 0, 1, 0]);
  const TEXCOORD_0 = floats('VEC2', 2, [0, 1, 1, 1, 1, 0, 0, 0]);
  accessors.push({ bufferView: view(new Uint8Array([0, 1, 2, 0, 2, 3])), componentType: 5121, type: 'SCALAR', count: 6 });
  const indices = accessors.length - 1;
  const move = (name, times, places) => ({
    name,
    samplers: [{ input: floats('SCALAR', 1, times), output: floats('VEC3', 3, places) }],
    channels: [{ sampler: 0, target: { node: 0, path: 'translation' } }],
  });
  const gltf = {
    asset: { version: '2.0' },
    extensionsUsed: ['KHR_materials_unlit'],
    scenes: [{ nodes: [0] }],
    nodes: [{ mesh: 0 }],
    meshes: [{ primitives: [{ attributes: { POSITION, TEXCOORD_0 }, indices, material: 0 }] }],
    materials: [{ pbrMetallicRoughness: { baseColorTexture: { index: 0 } }, extensions: { KHR_materials_unlit: {} } }],
    textures: [{ source: 0 }],
    images: [{ bufferView: view(png), mimeType: 'image/png' }],
    animations: [move('pose', [0, 0.1], [0, 0, 0, 0, 0, 0]), move('right', [0, 1], [0, 0, 0, 3, 0, 0]), move('up', [0, up], [0, 0, 0, 0, 3, 0])],
    buffers: [{ byteLength: length }], bufferViews: views, accessors,
  };
  change(gltf);
  let text = new TextEncoder().encode(JSON.stringify(gltf));
  text = new Uint8Array([...text, ...Array((4 - text.length % 4) % 4).fill(32)]);
  const number = n => new Uint8Array(new Uint32Array([n]).buffer), name = t => new TextEncoder().encode(t);
  return [name('glTF'), number(2), number(28 + text.length + length), number(text.length), name('JSON'), text, number(length), name('BIN\0'), ...parts];
}

/** Models: they become clips that move and look right, and bad ones say why and change nothing. */
async function runModel() {
  const png = await quarters(), never = new AbortController().signal;
  const model = (name, change, up) => new File(makeModel(png, change, up), name);

  // 1. The clip itself: the right colours in the right places, up to its last frame.
  const made = await convert({ file: model('square.glb') }, never);
  need(made.animations.join() === 'pose,right,up' && made.animation === 1 && !made.leftOut.length, `found ${JSON.stringify(made)}`);
  need(made.gltf.name === 'square.gltf' && made.media.name === 'square.mkv', 'the files have the wrong names');
  let colourError = 0;
  for (const [animation, frames, move] of [[1, 30, t => [3 * t, 0]], [2, 60, t => [0, 1.5 * t]]]) {
    const clip = await convert({ file: model('square.glb'), animation }, never);
    const next = canvas.cloneNode();
    canvas.replaceWith(next);
    canvas = next;
    const opened = await load(canvas, clip, query.get('backend'));
    player = opened.player;
    await opened.downloaded;
    need(player.frameCount === frames && !player.lit, `${player.frameCount} frames, lit: ${player.lit}`);
    player.pause();
    for (const frame of [0, 1, frames >> 1, frames - 1, 7]) {
      player.seek(frame);
      for (const end = performance.now() + 5000; player.seeking || player.frame !== frame;) {
        need(performance.now() < end, `frame ${frame} does not come`);
        player.tick(await refresh());
      }
      player.resetView(); // draws again, in this task
      player.tick(await refresh());
      grab();
      const [x, y] = move(frame / 30);
      QUARTERS.forEach((wanted, i) => {
        const found = pixel(x + 0.25 + i % 2 * 0.5, y + 0.75 - (i >> 1) * 0.5);
        colourError = Math.max(colourError, ...wanted.map((c, k) => Math.abs(c - found[k])));
      });
      need(colourError < 16, `frame ${frame} of animation ${animation} has a wrong colour: ${colourError}`);
      readings++;
    }
    player.free();
  }

  // 2. Damaged files, away from the page: each gives an answer in words.
  const whole = new Uint8Array(await model('x.glb').arrayBuffer());
  let seed = 7, refused = 0;
  const random = n => (seed = (seed * 1103515245 + 12345) % 2 ** 31) % n;
  const damaged = Array.from({ length: 48 }, (_, i) => {
    const copy = whole.slice(0, i % 6 ? whole.length : random(whole.length));
    for (let n = 0; n <= i % 4; n++) copy[20 + random(copy.length - 20)] = random(256);
    return new File([copy], 'x.glb');
  });
  const workers = Array.from({ length: 4 }, async () => {
    for (let file; (file = damaged.pop());) {
      await convert({ file }, AbortSignal.timeout(8000)).catch(e => {
        need(e.name === 'Error' && e.message && !/wasm|unreachable|undefined/i.test(e.message), `a damaged model says: ${e}`);
        refused++;
      });
    }
  });
  await Promise.all(workers);
  need(refused > 8, `only ${refused} damaged models were refused`);

  // 3. The page.
  let doc, win;
  const find = id => doc.getElementById(id);
  const status = () => doc.querySelector('output').value;
  const page = document.createElement('iframe');
  const open = async src => {
    Object.assign(page, { width: 640, height: 640, src });
    if (!page.isConnected) canvas.replaceWith(page);
    await new Promise(ok => page.onload = ok);
    [doc, win] = [page.contentDocument, page.contentWindow];
    await until(() => status().endsWith('of 240') && !find('open').disabled, 'the showcase');
  };
  const until = async (test, what) => {
    for (const end = performance.now() + 10_000; !test(); await refresh()) {
      need(performance.now() < end, `${what}: status "${status()}", message "${find('message').textContent}"`);
    }
  };
  const give = files => { const data = new win.DataTransfer(); for (const f of files) data.items.add(f); return data; };
  const choose = (...files) => {
    find('message').textContent = '';
    find('files').files = give(files).files;
    find('files').dispatchEvent(new win.Event('change'));
  };
  const plays = async (frames, name) => {
    await until(() => status().endsWith(`of ${frames}`) && find('hint').textContent.includes(`“${name}”`), `${name}, ${frames} frames`);
    if (frames === 1) return;
    const from = status();
    await until(() => status() !== from && status().endsWith(`of ${frames}`), `${name}, moving`);
  };
  const says = text => until(() => find('message').textContent.includes(text), `waiting for "${text}"`);
  const outside = change => g => { g.images = [{ uri: 'Textures/my%20colours.png' }]; change?.(g); };
  const picture = new File([png], 'My colours.png');

  await open('index.html');
  need(find('animation').hidden, 'the showcase has a list of animations');
  let sent = 0;
  const { fetch } = win;
  win.fetch = (...a) => { sent++; return fetch(...a); };
  choose(model('square.glb'));
  await plays(30, 'square.glb');
  need(!find('animation').hidden && find('animation').value === '1' && find('animation').options.length === 3, 'the list of animations is wrong');
  need(find('light').getAttribute('aria-pressed') === 'false' && find('message').textContent === '', 'the model shows wrongly');
  find('animation').value = '2';
  find('animation').dispatchEvent(new win.Event('change'));
  await plays(60, 'square.glb');
  need(find('animation').value === '2', 'the list shows another animation');
  // Its picture in another file: after it, with it, and dropped.
  choose(model('outside.glb', outside()));
  await says('Now choose “my colours.png” too. “outside.glb” needs it.');
  await plays(60, 'square.glb');
  choose(picture);
  await plays(30, 'outside.glb');
  find('animation').value = '2';
  find('animation').dispatchEvent(new win.Event('change'));
  await plays(60, 'outside.glb');
  doc.body.dispatchEvent(new win.DragEvent('drop', { dataTransfer: give([picture, model('dropped.glb', outside(g => { g.animations.length = 1; g.materials[0].alphaMode = 'BLEND'; }))]), bubbles: true, cancelable: true }));
  await plays(3, 'dropped.glb');
  need(find('animation').hidden && find('hint').textContent.includes('Not shown: transparency.'), `the hint is ${find('hint').textContent}`);
  choose(model('statue.glb', g => { delete g.animations; }));
  await plays(1, 'statue.glb');
  need(find('hint').textContent.includes('no animation') && find('play').disabled && find('timeline').disabled, 'a model without animation shows wrongly');
  // Longer than 10 minutes: the first part plays.
  choose(model('long.glb', g => { g.animations = [g.animations[2]]; }, 1200));
  await plays(18000, 'long.glb');
  need(find('hint').textContent.includes('Showing the first 600 of 1200 seconds'), `the hint is ${find('hint').textContent}`);
  choose(model('good.glb'));
  await plays(30, 'good.glb');
  need(!find('hint').textContent.includes('first'), 'a whole animation is called shortened');

  const bad = {
    'not a model': [[new File(['hello'], 'x.glb')], 'not a GLB file'],
    'half a model': [[new File([whole.slice(0, whole.length >> 1)], 'x.glb')], 'Cannot open “x.glb”'],
    'an unknown movement': [[model('x.glb', g => { g.animations[1].channels[0].target.path = 'rotatiom'; })], 'probably damaged'],
    'two models': [[model('a.glb'), model('b.glb')], 'several models'],
    'a bad picture': [[model('x.glb', outside()), new File(['GIF89a'], 'my colours.png')], 'only PNG, JPEG and WebP'],
    'far too long': [[model('x.glb', g => { g.animations[1].samplers[0].input = g.animations[2].samplers[0].input; g.accessors[g.animations[2].samplers[0].input].count = 4e9; })], 'Cannot open “x.glb”'],
  };
  const messages = {};
  for (const [what, [files, text]] of Object.entries(bad)) {
    choose(...files);
    await says(text);
    messages[what] = find('message').textContent;
    await plays(30, 'good.glb');
    need(find('animation').value === '1' && doc.body.className === '', `${what} changed the page`);
  }
  // Many at once: the last one wins.
  let failures = 0;
  for (const type of ['error', 'unhandledrejection']) win.addEventListener(type, () => failures++);
  for (let i = 0; i < 6; i++) {
    choose(model(`fast${i}.glb`));
    if (i % 2) await refresh();
  }
  await plays(30, 'fast5.glb');
  find('showcase').click();
  await until(() => status().endsWith('of 240'), 'the showcase again');
  need(find('animation').hidden && failures === 0, `${failures} errors, or the list of animations stayed`);
  need(sent <= 2, `opening models sent ${sent} requests`); // the showcase's own two files

  await open('broken/encoder/index.html');
  choose(model('square.glb'));
  await says('this browser cannot make videos');
  need(doc.body.className === '', 'a browser that cannot convert shows the recording');
  return { colourError, refused, messages };
}

const runs = { model: runModel, phone: runPhone, own: runOwn, site: runSite, streaming: runStreaming, seeking: runSeeking, sound: runSound };
try { result = await (runs[query.get('run')] ?? run)(); } catch (e) { result = { error: String(e.message ?? e) }; }
Object.assign(result, { pictures: readings, wrong: mismatches.length, offsets, examples: mismatches.slice(0, 3) });
result.ok = !result.error && readings > 0 && mismatches.length === 0;
await fetch(`result/${query.get('id')}`, { method: 'POST', body: JSON.stringify(result) });
document.title = result.ok ? 'PASS' : 'FAIL';

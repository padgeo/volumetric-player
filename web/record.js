// Draws the showcase frame by frame and sends every picture to scripts/record.mjs.
import { load } from './load.js';

const canvas = document.querySelector('canvas');
const post = (path, body) => fetch(path, { method: 'POST', body });

try {
  const { player, downloaded } = await load(canvas, 'clip/showcase/clip.gltf', 'webgl');
  await downloaded;
  player.pause();
  const sending = new Set();
  for (let n = 0; n < player.frameCount; n++) {
    player.seek(n);
    while (player.tick(performance.now()), player.seeking) await new Promise(ok => setTimeout(ok, 1));
    // Sway from side to side, to show that this is not flat. It ends where it began, so the recording loops.
    player.resetView();
    player.orbit(0.45 * Math.sin(n / player.frameCount * 2 * Math.PI), 0);
    player.tick(performance.now());
    if (player.frame !== n) throw new Error(`frame ${player.frame} came instead of ${n}`);
    const picture = await new Promise(ok => canvas.toBlob(ok, 'image/png'));
    const sent = post(`frame/${n}`, picture).then(() => sending.delete(sent));
    sending.add(sent);
    if (sending.size > 8) await Promise.race(sending);
  }
  await Promise.all(sending);
  await post('recorded/ok', String(player.frameCount));
} catch (e) {
  await post('recorded/failed', String(e.message ?? e));
}

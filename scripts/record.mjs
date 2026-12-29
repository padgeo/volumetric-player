// Records the showcase as an ordinary video, for browsers that cannot run the player. Run scripts/build-web.sh first.
import { spawnSync } from 'node:child_process';
import { mkdir, rename, rm, writeFile } from 'node:fs/promises';
import { join } from 'node:path';
import { closeServer, onPost, project, visit } from './browser.mjs';

const pictures = join(project, 'target/recording');
await rm(pictures, { recursive: true, force: true });
await mkdir(pictures, { recursive: true });
onPost('frame', (n, body) => writeFile(join(pictures, `${n.padStart(4, '0')}.png`), body));
const finished = new Promise(ok => onPost('recorded', (key, body) => ok(key === 'ok' ? { frames: Number(body) } : { error: String(body) })));
const result = await visit('record.html', { seconds: 120, finished });
closeServer();

const ffmpeg = (...args) => {
  const { status, error } = spawnSync('ffmpeg', ['-v', 'error', '-y', ...args], { stdio: 'inherit' });
  if (status !== 0) throw new Error(`FFmpeg failed: ${error ?? status}`);
};
if (result.error) {
  console.error(`Cannot record: ${result.error}`);
  process.exit(1);
}
const out = name => join(project, 'web/clip/showcase', name);
// H.264 and AAC play almost everywhere, also in browsers from many years ago.
ffmpeg('-framerate', '30', '-i', join(pictures, '%04d.png'), '-i', join(project, 'target/clips/showcase/sound.wav'),
  '-vf', 'scale=out_color_matrix=bt709:out_range=tv', '-pix_fmt', 'yuv420p', '-c:v', 'libx264', '-preset', 'slow', '-crf', '21',
  '-colorspace', 'bt709', '-color_primaries', 'bt709', '-color_trc', 'bt709', '-color_range', 'tv',
  '-c:a', 'aac', '-b:a', '128k', '-t', String(result.frames / 30), '-movflags', '+faststart', join(pictures, 'recording.mp4'));
ffmpeg('-i', join(pictures, '0000.png'), '-q:v', '3', out('recording.jpg'));
await rename(join(pictures, 'recording.mp4'), out('recording.mp4'));
await rm(pictures, { recursive: true });
console.log(`Recorded ${result.frames} frames`);

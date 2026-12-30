// Turns a GLB model into a clip, away from the page: it takes a while, and a badly damaged model can end the module.
import init, { Model } from './pkg/volumetric_bake.js';

const baseName = path => path.split(/[\\/]/).pop().toLowerCase();

/** Settings that this browser can encode a picture with, from the largest picture down. */
async function encoder() {
  if (typeof VideoEncoder === 'undefined') throw new Error('this browser cannot make videos, which this needs');
  for (const [side, codec] of [[2048, 'vp09.00.50.08'], [1024, 'vp09.00.40.08']]) {
    for (const hardwareAcceleration of ['prefer-software', 'no-preference']) {
      // One picture with plenty of room, because it is the only one.
      const config = { codec, width: side, height: side, framerate: 1, bitrate: 60_000_000, hardwareAcceleration };
      if ((await VideoEncoder.isConfigSupported(config).catch(() => ({}))).supported) return config;
    }
  }
  throw new Error('this browser cannot make VP9 videos, which this needs');
}

/** One picture as a VP9 keyframe. */
async function encode(picture, config) {
  let key, problem;
  const encoder = new VideoEncoder({
    output: chunk => {
      if (key || chunk.type !== 'key') return;
      key = new Uint8Array(chunk.byteLength);
      chunk.copyTo(key);
    },
    error: e => { problem = e; },
  });
  encoder.configure(config);
  const colorSpace = { primaries: 'bt709', transfer: 'bt709', matrix: 'bt709', fullRange: false };
  const frame = new VideoFrame(picture, { format: 'I420', codedWidth: config.width, codedHeight: config.height, timestamp: 0, colorSpace });
  encoder.encode(frame, { keyFrame: true });
  frame.close();
  await encoder.flush().catch(e => { problem ??= e; });
  if (!key) throw new Error('the picture could not be encoded', { cause: problem });
  encoder.close();
  return key;
}

async function convert({ file, pictures, animation }) {
  const [config] = await Promise.all([encoder(), init()]);
  const model = new Model(new Uint8Array(await file.arrayBuffer()));
  const { files } = model;
  // A copy can have another name, such as "colours (1).png". With only one to choose from, try it.
  const only = files.length === 1 && pictures.length === 1 ? pictures[0] : undefined;
  const found = files.map(name => [name, pictures.find(p => p.name.toLowerCase() === baseName(name)) ?? only]);
  const missing = found.filter(([, picture]) => !picture).map(([name]) => name.split(/[\\/]/).pop());
  if (missing.length) return { missing };
  for (const [name, picture] of found) model.add(name, new Uint8Array(await picture.arrayBuffer()));
  const { animations, seconds } = model;
  // Many models start with an animation that is only a pose, a few frames long.
  animation ??= animations.length ? Math.max(0, seconds.findIndex(s => s > 0.25)) : undefined;
  const frames = model.bake(animation, config.width);
  const { side, codec, leftOut, seconds: length, wholeSeconds } = frames;
  const key = await encode(frames.takePicture(), { ...config, codec, width: side, height: side });
  const base = file.name.replace(/\.glb$/i, '');
  const clip = frames.finish(key, `${base}.mkv`);
  return { gltf: new File([clip.gltf], `${base}.gltf`), media: new File([clip.takeMedia()], `${base}.mkv`), animations, animation, leftOut, length, wholeSeconds };
}

onmessage = async ({ data }) => {
  try {
    postMessage(await convert(data));
  } catch (e) {
    const ended = e instanceof WebAssembly.RuntimeError;
    postMessage({ problem: ended ? 'it is probably damaged, or too large for this browser' : String(e?.message ?? e) });
  }
};

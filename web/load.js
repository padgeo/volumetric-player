import init, { Player, mediaUri } from './pkg/volumetric_player.js';

async function get(url, what) {
  const response = await fetch(url);
  if (!response.ok) throw new Error(`could not load the ${what} (${response.status})`);
  return response;
}

/** Loads the clip described by a .gltf file. `backend` is 'auto', 'webgpu' or 'webgl'. */
export async function load(canvas, gltfUrl, backend = 'auto') {
  if (!('VideoDecoder' in window)) throw new Error('this browser has no WebCodecs video decoder');
  const wasm = init();
  const gltf = await (await get(gltfUrl, 'clip')).text();
  await wasm;
  const media = await get(new URL(mediaUri(gltf), new URL(gltfUrl, location.href)), 'clip data');
  return Player.load(canvas, gltf, new Uint8Array(await media.arrayBuffer()), backend);
}

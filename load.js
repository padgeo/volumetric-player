import init, { ClipStream, Player, mediaUri } from './pkg/volumetric_player.js';

async function get(url, what, signal) {
  const response = await fetch(url, { signal }).catch(e => { throw new Error(`could not load the ${what}`, { cause: e }); });
  if (!response.ok) throw new Error(`could not load the ${what} (${response.status})`);
  return response;
}

/**
 * The text of a .gltf file, and a reader for the timed data that it names. `source` is the file's address, or
 * `{ gltf, media }` with two `File`s. Files are only read: whatever address they name, nothing is fetched from it.
 */
async function open(source, signal) {
  if (source.media) return { gltf: await source.gltf.text(), data: async () => source.media.stream().getReader() };
  const gltf = await (await get(source, 'clip', signal)).text();
  const data = async () => {
    const url = new URL(mediaUri(gltf), new URL(source, document.baseURI));
    return (await get(url, 'clip data', signal)).body.getReader();
  };
  return { gltf, data };
}

async function read(reader, local = false) {
  try {
    return await reader.read();
  } catch (e) {
    if (local) throw new Error('the file could not be read', { cause: e });
    throw Object.assign(new Error('the download was interrupted', { cause: e }), { interrupted: true });
  }
}

/** Adds an uncompressed copy of the clip, for `player.original` to show. Returns its size in bytes. */
export async function addOriginal(player, gltfUrl, onBytes = () => {}, signal = undefined) {
  const { gltf, data } = await open(gltfUrl, signal);
  const reader = await data();
  const parts = [];
  let received = 0;
  for (let part; !(part = await read(reader)).done;) {
    parts.push(part.value);
    onBytes(received += part.value.length);
  }
  player.addOriginal(gltf, new Uint8Array(await new Blob(parts).arrayBuffer()));
  return received;
}

/**
 * Opens a clip, from an address or from files: see `open`. `backend` is 'auto', 'webgpu' or 'webgl'.
 * Gives the player once the start of the clip has arrived. `downloaded` settles when all of it has, or fails.
 * Aborting `signal` stops everything and frees the player, which must not be used after that.
 */
export async function load(canvas, source, backend = 'auto', signal = new AbortController().signal) {
  if (!('VideoDecoder' in window)) throw new Error('this browser has no WebCodecs video decoder');
  const wasm = init();
  const local = Boolean(source.media);
  const { gltf, data } = await open(source, signal);
  await wasm;
  const stream = new ClipStream(gltf);
  const reader = await data();
  let player;
  try {
    while (!stream.ready) {
      const { done, value } = await read(reader, local);
      signal.throwIfAborted();
      if (done) throw new Error('the clip is incomplete');
      stream.push(value, performance.now());
    }
    player = await Player.load(canvas, stream, backend);
    if (signal.aborted) player.free();
    signal.throwIfAborted();
  } catch (e) {
    reader.cancel().catch(() => {}); // stop a download that nobody can use
    throw e;
  }
  signal.addEventListener('abort', () => {
    reader.cancel().catch(() => {});
    player.free();
  }, { once: true });
  const rest = async () => {
    try {
      for (let part; !(part = await read(reader, local)).done && !signal.aborted;) player.push(part.value);
      if (!signal.aborted) player.finish();
    } catch (e) {
      if (signal.aborted) return;
      reader.cancel().catch(() => {});
      throw e;
    }
  };
  return { player, downloaded: rest() };
}

/**
 * Turns a GLB model into a clip, on this computer. `pictures` are image files that the model may need. Without
 * `animation`, a number, it picks one. Returns `{ gltf, media, animations, animation, leftOut, length, wholeSeconds }`,
 * where `length` is shorter than `wholeSeconds` if only the first part fits, or `{ missing }`
 * with the names of image files that are not among the pictures.
 */
export function convert({ file, pictures = [], animation }, signal) {
  return new Promise((ok, fail) => {
    // One for each model. Ending it gives all its memory back, and stops it at once.
    const worker = new Worker(new URL('./convert-worker.js', import.meta.url), { type: 'module' });
    const end = (settle, value) => {
      worker.terminate();
      signal.removeEventListener('abort', stop);
      settle(value);
    };
    const stop = () => end(fail, signal.reason);
    signal.addEventListener('abort', stop);
    worker.onmessage = ({ data }) => data.problem ? end(fail, new Error(data.problem)) : end(ok, data);
    worker.onerror = e => { e.preventDefault(); end(fail, new Error('the converter could not be loaded')); };
    worker.postMessage({ file, pictures, animation });
  });
}

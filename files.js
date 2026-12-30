const MOST_TEXT = 10_000_000; // bytes. Real .gltf files of clips have a few thousand
const MOST_MODEL = 500_000_000;
const quote = name => `“${name}”`;
const ends = (file, ending) => file.name.toLowerCase().endsWith(ending);

/** The file name that a .gltf file gives for its timed data, or undefined. The player checks the file properly later. */
async function mediaName(gltf) {
  try {
    const { uri } = JSON.parse(await gltf.text()).extensions.MPEG_media.media[0].alternatives[0];
    return decodeURIComponent(uri).split(/[\\/]/).pop();
  } catch {}
}

const isPicture = file => ['.png', '.jpg', '.jpeg', '.webp'].some(e => ends(file, e));

/** Finds a model, and pictures that may belong to it. Gives nothing if there is no model. */
function findModel(files, earlier) {
  const fresh = files.filter(f => ends(f, '.glb'));
  if (fresh.length > 1) return { problem: 'These are several models. Choose one .glb file.', keep: [] };
  const pictures = files.filter(isPicture);
  // Pictures alone may be what an earlier model still needs.
  const file = fresh[0] ?? (pictures.length && pictures.length === files.length ? earlier.find(f => ends(f, '.glb')) : undefined);
  if (!file) return;
  if (file.size > MOST_MODEL) return { problem: `${quote(file.name)} is too large.`, keep: [] };
  return { model: { file, pictures: [...pictures, ...earlier.filter(isPicture)] } };
}

/**
 * Finds a model, or the two files of a clip, among those that someone chose. `earlier` are files that were chosen before, but were
 * not enough: some phones only let people choose one at a time.
 * Returns `{ model: { file, pictures } }`, `{ gltf, media }`, or `{ problem, keep }` with a text to show and the files to remember.
 */
export async function pair(files, earlier = []) {
  const model = findModel([...files], earlier);
  if (model) return model;
  const usable = [...files].filter(f => ends(f, '.gltf') || ends(f, '.mkv'));
  if (!usable.length) return { problem: 'Choose a .glb model, or the two files of a clip: its .gltf and its .mkv.', keep: [] };
  // A newly chosen file replaces an earlier one of its kind.
  const kind = ending => {
    const fresh = usable.filter(f => ends(f, ending));
    return fresh.length ? fresh : earlier.filter(f => ends(f, ending));
  };
  const [gltfs, medias] = [kind('.gltf'), kind('.mkv')];
  if (gltfs.length > 1) return { problem: 'These are several clips. Choose one .gltf file and its .mkv file.', keep: [] };
  const [gltf] = gltfs;
  if (!gltf) return { problem: `Now choose the .gltf file that belongs to ${quote(medias[0].name)} too.`, keep: medias.slice(0, 1) };
  if (gltf.size > MOST_TEXT) return { problem: `${quote(gltf.name)} is too large for the .gltf file of a clip.`, keep: [] };
  const name = await mediaName(gltf);
  // A copy can have another name, such as "clip (1).mkv". With only one to choose from, try it.
  const media = medias.find(f => f.name === name) ?? (medias.length === 1 ? medias[0] : undefined);
  if (media) return { gltf, media };
  if (!name) return { problem: `${quote(gltf.name)} does not describe a clip.`, keep: [] };
  return { problem: `Now choose ${quote(name)} too. ${quote(gltf.name)} needs it.`, keep: [gltf] };
}

/** Lets people drop files anywhere on the page. `onFiles` gets them, and `onHover` whether some are above the page. */
export function addDrop(onHover, onFiles) {
  const hasFiles = e => e.dataTransfer?.types.includes('Files');
  addEventListener('dragover', e => {
    if (!hasFiles(e)) return;
    e.preventDefault(); // or the browser would leave the page and open the file
    e.dataTransfer.dropEffect = 'copy';
    onHover(true);
  });
  addEventListener('dragleave', e => { if (!e.relatedTarget) onHover(false); });
  addEventListener('drop', e => {
    if (!hasFiles(e)) return;
    e.preventDefault();
    onHover(false);
    onFiles(e.dataTransfer.files);
  });
}

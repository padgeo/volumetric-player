# Volumetric Player

Plays 3D video in a web browser: a mesh that changes every frame, with video as its texture. Written in Rust.

**[Try it in your browser](https://padgeo.dev/volumetric-player/)**

A clip is a glTF file that describes the scene, and a Matroska file with VP9 video and a geometry track.
It builds on the published MPEG timed-media extensions for glTF, plus some parts of its own.
[docs/FORMAT.md](docs/FORMAT.md) says which is which. The format is experimental.
[docs/STORY.md](docs/STORY.md) tells how it was made and what was measured.

## Status

A generated showcase clip plays and loops: drops of liquid that merge and split, with lighting and a camera you can
move around them. Mesh and picture match on every frame of the test clip.

Geometry is compressed. The page can switch to an uncompressed copy of the clip, on the same frame, to compare.

Clips play while they download. The first picture shows at once, and playback starts when the measured speed says that
the rest will arrive in time. A slow connection therefore means one wait at the start, not many small ones.

Clips can have sound, which playback then follows. It starts off, because browsers only allow sound after a click. The
timeline goes to any frame. Going to a part that has not arrived yet waits for the download to get there.

Visitors can open files of their own: press **Open file…** and choose them, or drop them on the page. That can be a clip,
which is a `.gltf` and a `.mkv` file, or a `.glb` model. The page turns a model into a clip first, and offers a list if it
has several animations. If the model's textures are in other files, the page asks for them by name.
Of an animation that is too long for a browser's memory, it plays the first part and says so. The `bake` command below
has more room.

All of this happens in the browser. Nothing is uploaded, and an address inside the files is never contacted.
A file that cannot be played gets an explanation, and the clip before it goes on.

Browsers that cannot run the player show a recording of the showcase instead.

## Try it

Needs Rust, Clang (to build meshoptimizer for WebAssembly), FFmpeg with VP9, Python for the local web server, and:

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.131 --root local/tools
```

Then build the player and its clips, and open http://localhost:8000:

```bash
./scripts/build-web.sh
python3 -m http.server 8000 --bind 127.0.0.1 -d web
```

To pack your own clip, bring one OBJ file per frame (positions, UVs and normals) and a VP9 video of the same length, with Opus sound if you like:

```bash
cargo run --release -p volumetric-cli -- pack meshes/ video.webm clip.gltf --fps 30
```

The result, `clip.gltf` and `clip.mkv`, can be opened on the page.

### From an animated model

The page does this for any `.glb` file. The command below also saves the clip, and has more options:

```bash
cargo run --release -p volumetric-cli -- bake model.glb clip.gltf --animation walk
```

This plays the animation, stores the shape of every frame, and puts the colours of all materials into one picture. The
clip loops. If the model has several animations, leave out `--animation` to list them. Skeletons, moving parts and
changing shapes (morph targets) all work. Textures can be inside the `.glb` file or in its folder.

Clips have no transparency, glow, reflections or colours on single vertices. Both the page and `bake`
tell you if they leave out any of these except reflections.
Compressed models (Draco, meshopt) and animations in separate files are not supported. Models can be saved again without
compression in a program such as Blender.

### More options

Geometry is compressed unless you add `--raw`. `--position-bits` sets the precision, from 8 to 16 (normally 14).
`--no-sound` leaves the sound out. Add `--unlit` if the light is already in the video, as in most real captures.

`volumetric gen showcase` and `volumetric gen numbered` make the two generated clips, and `volumetric inspect` checks a clip and describes it.

## Put it online

```bash
./scripts/build-site.sh
```

This also needs Node and Chrome. It builds everything, records the showcase as an ordinary H.264 video, and puts exactly
the files a web host needs into `dist/`. It uploads nothing. The folder also works below a path such as
`example.com/player/`. Any host for static files should do, if it:

- uses HTTPS, because browsers only decode video for the player on secure pages;
- sends `.wasm` files as `application/wasm`, and compresses them: 2.3 MB becomes 0.8 MB;
- accepts a file of 28 MB. That is `original.mkv`, which is only downloaded for the **Uncompressed** button.

The link preview in `web/index.html` names the full address of the public page. Change it there if you use another host.

`dist/licences.txt` holds the licences of the libraries inside the player. Keep it with the rest.

### On GitHub Pages

```bash
./scripts/site-branch.sh
```

This puts the finished site on the local branch `gh-pages`, and pushes nothing. Push that branch with
`git push --force origin gh-pages`. It needs `--force` after the first time, because the branch only ever holds the newest site.
Then choose it in the repository's settings, under **Pages**: deploy from a branch, `gh-pages`, folder `/ (root)`.

## Compression

Positions become whole numbers on a grid, normals become two small numbers, and each frame is stored as its difference
from its keyframe. [meshoptimizer](https://github.com/zeux/meshoptimizer) then packs the result. The video is not changed.

| Clip | Geometry | Whole file | Largest position error | Largest normal error |
|---|---|---|---|---|
| Showcase: 240 frames, 69 mesh keyframes | 24.30 → 5.14 MB | 28.03 → 8.86 MB | 0.005% of the clip's size | 0.24° |
| A real capture: 210 frames, 32 mesh keyframes | 21.60 → 4.53 MB | 25.79 → 8.73 MB | 0.005% of the clip's size | 0.23° |

The capture is the sample from [vol_libs](https://github.com/Volograms/vol_libs), and is not included here. Its
video was encoded again as VP9. Reading a frame's geometry takes about 0.04 ms natively and 0.08 ms in WebAssembly, on
the development computer.

To measure a clip of your own, pack it with `--raw` first:

```bash
cargo run --release -p volumetric-cli -- compare clip.gltf
```

## Layout

| Path | What it does |
|---|---|
| `crates/volumetric-core` | Geometry packets and their compression, topology rules and timeline maths |
| `crates/volumetric-format` | Reads and writes the glTF and Matroska files |
| `crates/volumetric-bake` | Turns animated models into clips, for the command and, as a second WebAssembly file, for the page |
| `crates/volumetric-cli` | The `volumetric` command: `gen`, `bake`, `pack`, `compare`, `inspect` |
| `crates/volumetric-player` | The browser player: WebCodecs for video and sound, WebGPU or WebGL for drawing |
| `web` | The page, and the browser test |
| `spikes` | Experiments from milestone 0. Not used by the player |

## Tests

```bash
./scripts/test.sh
```

This runs the Rust tests, which include baking a model with known movements and colours, then plays the numbered test clip in Chrome and Firefox. Each mesh and each picture carries its own
frame number. The test reads both numbers back from the pixels on the canvas and compares them. It also plays a clip
whose pictures are deliberately one frame early, and fails unless every one of those readings is caught.
The streaming tests play clips over connections that the test server makes fast, slow, interrupted or lost.
They check every picture, and how often playback had to stop. The seeking tests jump to 200 random frames, and the sound tests listen: each frame of the test clip has its own pitch, so
the test hears which frame is playing and compares it with the picture. The browsers are muted while it does.
Finally the test opens the public page, tries its controls, and checks that compression does not visibly change the picture.
The model tests build small GLB files, open them on the page, and check the colours and places of what it draws. They also
open damaged models, and models whose texture is missing.
Other tests open clips from files, among them damaged ones and ones with false sizes, and check that this makes no requests.
The controls are also tried in the finished `dist/` folder. The test then takes away what the player needs, one thing at a time
(WebCodecs, graphics, WebAssembly, modules), to check that the recording plays instead.
The phone tests take away the graphics, the video decoder and the sound during playback, as phones do to pages in the
background, and check that the clip carries on.

These tests have run on one Linux computer so far (Chrome with WebGL and WebGPU, Firefox with WebGL). On Linux, Chrome's
WebGPU needed extra flags, and Firefox had none. The public page was also tried by hand on one phone, a Samsung
Galaxy S23+ with the Brave browser. That included opening two GLB models from Khronos's samples: Fox, and BrainStem, which
is large enough to be shortened. iPhones, Safari, Windows and macOS are untested.

## Licence

[MIT](LICENSE)

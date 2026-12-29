# Volumetric Player

Plays 3D video in a web browser: a mesh that changes every frame, with video as its texture. Written in Rust.

A clip is a glTF file that describes the scene, and a Matroska file with VP9 video and a geometry track.
It builds on the published MPEG timed-media extensions for glTF, plus some parts of its own.
[docs/FORMAT.md](docs/FORMAT.md) says which is which. The format is experimental.

## Status

Milestone 1 is done: a generated test clip plays and loops, and mesh and picture match on every frame.
There is no sound, seeking, camera control, lighting or compression yet.

## Try it

Needs Rust, FFmpeg with VP9, Python for the local web server, and:

```bash
rustup target add wasm32-unknown-unknown
cargo install wasm-bindgen-cli --version 0.2.131 --root local/tools
```

Then build the player and the test clip, and open http://localhost:8000:

```bash
./scripts/build-web.sh
python3 -m http.server 8000 --bind 127.0.0.1 -d web
```

To pack your own clip, bring one OBJ file per frame (positions, UVs and normals) and a VP9 video of the same length:

```bash
cargo run --release -p volumetric-cli -- pack meshes/ video.webm clip.gltf --fps 30
```

`volumetric gen` makes the test clip, and `volumetric inspect` checks a clip and describes it.

## Layout

| Path | What it does |
|---|---|
| `crates/volumetric-core` | Geometry packets, topology rules and timeline maths |
| `crates/volumetric-format` | Reads and writes the glTF and Matroska files |
| `crates/volumetric-cli` | The `volumetric` command: `gen`, `pack`, `inspect` |
| `crates/volumetric-player` | The browser player: WebCodecs for video, WebGPU or WebGL for drawing |
| `web` | The page, and the browser test |
| `spikes` | Experiments from milestone 0. Not used by the player |

## Tests

```bash
./scripts/test.sh
```

This runs the Rust tests, then plays the test clip in Chrome and Firefox. Each mesh and each picture carries its own
frame number. The test reads both numbers back from the pixels on the canvas and compares them. It also plays a clip
whose pictures are deliberately one frame early, and fails unless every one of those readings is caught.

Tested on one Linux computer so far (Chrome with WebGL and WebGPU, Firefox with WebGL). On Linux, Chrome's WebGPU
needed extra flags, and Firefox had none. Windows, macOS and phones are untested.

## Licence

[MIT](LICENSE)

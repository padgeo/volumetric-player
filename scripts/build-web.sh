#!/usr/bin/env bash
# Builds the player into web/pkg/ and the numbered test clip into web/clip/.
set -euo pipefail
cd "$(dirname "$0")/.."

bindgen=$(command -v wasm-bindgen || echo local/tools/bin/wasm-bindgen)
if [[ "$("$bindgen" --version 2>/dev/null)" != "wasm-bindgen 0.2.131" ]]; then
  echo "Needs wasm-bindgen 0.2.131: cargo install wasm-bindgen-cli --version 0.2.131 --root local/tools" >&2
  exit 1
fi

cargo build --release -p volumetric-player --target wasm32-unknown-unknown
cargo build --release -p volumetric-cli
"$bindgen" --target web --out-dir web/pkg target/wasm32-unknown-unknown/release/volumetric_player.wasm

# `shifted` has its pictures one frame early. The browser test must fail on it.
clip() {
  target/release/volumetric gen "web/clip/$1" --shift-video "$2" >/dev/null
  target/release/volumetric pack "web/clip/$1/meshes" "web/clip/$1/video.webm" "web/clip/$1/clip.gltf"
}
clip numbered 0 & a=$!
clip shifted 1 >/dev/null & b=$!
wait $a && wait $b

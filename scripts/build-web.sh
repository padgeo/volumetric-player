#!/usr/bin/env bash
# Builds the player and the model converter into web/pkg/ and its clips into web/clip/.
set -euo pipefail
cd "$(dirname "$0")/.."

bindgen=$(command -v wasm-bindgen || echo local/tools/bin/wasm-bindgen)
if [[ "$("$bindgen" --version 2>/dev/null)" != "wasm-bindgen 0.2.131" ]]; then
  echo "Needs wasm-bindgen 0.2.131: cargo install wasm-bindgen-cli --version 0.2.131 --root local/tools" >&2
  exit 1
fi

cargo build --profile web -p volumetric-player -p volumetric-bake --target wasm32-unknown-unknown
cargo build --release -p volumetric-cli
for module in volumetric_player volumetric_bake; do
  "$bindgen" --target web --remove-name-section --remove-producers-section --out-dir web/pkg \
    "target/wasm32-unknown-unknown/web/$module.wasm"
done

# Clips only change when the tool that makes them does.
current() { [[ $1 -nt target/release/volumetric && $1 -nt scripts/build-web.sh ]]; }
# source_clip <name> <what to generate> [extra flags for gen]
source_clip() {
  local work="target/clips/$1"
  current "$work/video.webm" || target/release/volumetric gen "$2" "$work" "${@:3}" >/dev/null
}
# pack <source name> <output> [extra flags for pack]
pack() {
  local work="target/clips/$1" out="web/clip/$2"
  current "$out" && return
  mkdir -p "$(dirname "$out")"
  target/release/volumetric pack "$work/meshes" "$work/video.webm" "$out" "${@:3}"
}
showcase() {
  source_clip showcase showcase
  pack showcase showcase/clip.gltf
  # The page can switch to this uncompressed copy, to compare.
  pack showcase showcase/original.gltf --raw
}
numbered() {
  source_clip numbered numbered
  pack numbered numbered/clip.gltf --unlit
}
# `shifted` has its pictures one frame early. The browser test must fail on it. It is also uncompressed,
# so that the player is tested with both kinds.
shifted() {
  source_clip shifted numbered --shift-video 1
  pack shifted shifted/clip.gltf --unlit --raw >/dev/null
}
jobs=()
for clip in showcase numbered shifted; do
  (set -e; "$clip") & jobs+=($!)
done
for job in "${jobs[@]}"; do wait "$job"; done

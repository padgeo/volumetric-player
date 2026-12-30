#!/usr/bin/env bash
# Builds everything and puts the files for a web host into dist/. It uploads nothing.
set -euo pipefail
cd "$(dirname "$0")/.."
./scripts/build-web.sh

# The recording opens a Chrome window for some seconds, so it is only made again when it would look different.
recording=web/clip/showcase/recording.mp4
for source in web/clip/showcase/clip.mkv target/wasm32-unknown-unknown/web/volumetric_player.wasm web/record.js scripts/record.mjs; do
  if [[ ! $recording -nt $source ]]; then
    node scripts/record.mjs
    break
  fi
done

# Only what the page needs is named here, so nothing else can end up online by accident.
rm -rf dist
mkdir -p dist/pkg dist/clip/showcase
cp web/index.html web/load.js web/orbit.js web/files.js web/convert.js web/convert-worker.js web/preview.jpg dist/
cp web/pkg/volumetric_{player,bake}.js web/pkg/volumetric_{player,bake}_bg.wasm dist/pkg/
cp web/clip/showcase/{clip.gltf,clip.mkv,original.gltf,original.mkv,recording.mp4,recording.jpg} dist/clip/showcase/
node scripts/licences.mjs > dist/licences.txt
echo "dist/ is ready: $(du -sh --apparent-size dist | cut -f1)"

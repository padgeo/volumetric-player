#!/bin/bash
# Runs all milestone 0 tests. Usage: ./run-all.sh <path to vol_libs sequence_0.vols>
# Needs: Rust with wasm32-unknown-unknown, clang, FFmpeg, Node 22+, Chrome, Firefox, and
#   cargo install wasm-bindgen-cli --version 0.2.131 --locked --root ../local/tools
set -u
cd "$(dirname "$0")"
vols=$(realpath "${1:?path to sequence_0.vols}")
out=../local; mkdir -p $out web/pkg
bindgen=$out/tools/bin/wasm-bindgen
failed=0

wait_all() { for p in "$@"; do wait "$p" || failed=1; done; }
wasm() { # name, crate, extra rustflags, extra cflags
  local cflags; cflags=$(sed -n 's/^CFLAGS.*= "\(.*\)"/\1/p' .cargo/config.toml)
  RUSTFLAGS="--cfg=web_sys_unstable_apis $3" CFLAGS_wasm32_unknown_unknown="$cflags $4" CARGO_TARGET_DIR=target/$1 \
    cargo build --release -q -p "$2" --lib --target wasm32-unknown-unknown &&
  $bindgen --target web --out-dir "web/pkg/$1" "target/$1/wasm32-unknown-unknown/release/$2.wasm"
}
check() { # label, command...
  local label=$1 result; shift
  result=$("$@" 2>&1 | tail -1)
  if [[ $result == '{"ok":true'* ]]; then echo "PASS $label $result"; else echo "FAIL $label $result"; return 1; fi
}

cargo build --release -q -p track -p mesh || exit 1
( python3 numbered.py | ffmpeg -v error -y -f rawvideo -pix_fmt rgb24 -s 512x512 -r 30 -i - \
    -f lavfi -i sine=frequency=330:sample_rate=48000 -t 3 -pix_fmt yuv420p -c:v libvpx-vp9 -g 30 -b:v 1M -c:a libopus $out/source.webm &&
  target/release/track $out/source.webm $out/track.mkv $out/geometry.bin && cp $out/track.mkv web/pkg/ &&
  ffmpeg -v quiet -y -copy_unknown -i $out/track.mkv -map 0:2 -c copy -f data $out/geo_ff.bin &&
  cmp $out/geo_ff.bin $out/geometry.bin && echo "PASS FFmpeg extracts identical geometry" &&
  for s in v a; do
    [ "$(ffmpeg -v quiet -i $out/source.webm -map 0:$s -f md5 -)" = "$(ffmpeg -v quiet -i $out/track.mkv -map 0:$s -f md5 -)" ] || exit 1
  done && echo "PASS FFmpeg decodes identical video and audio" ) & a=$!
( target/release/encode "$vols" web/pkg/mesh.bin web/pkg/normals.bin > web/pkg/hashes.json ) & b=$!
wasm plain mesh "" "" & c=$!
wasm simd mesh "-C target-feature=+simd128" "-msimd128" & d=$!
wasm video video "" "" & e=$!
wait_all $a $b $c $d $e
[ $failed = 0 ] || { echo "FAIL build"; exit 1; }

check "meshopt, Chrome       " node browser.mjs mesh.html & a=$!
check "meshopt, Firefox      " node firefox.mjs mesh.html & b=$!
check "video, Chrome WebGPU  " node browser.mjs video.html -- --enable-unsafe-webgpu --enable-features=Vulkan --use-angle=vulkan & c=$!
check "video, Chrome WebGL   " node browser.mjs 'video.html?webgl' --headed & d=$!
check "video, Firefox WebGL  " node firefox.mjs 'video.html?webgl' & e=$!
wait_all $a $b $c $d $e
[ $failed = 0 ] && echo "ALL PASS" || { echo "SOMETHING FAILED"; exit 1; }

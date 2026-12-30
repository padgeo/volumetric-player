#!/usr/bin/env bash
# Runs every check. The Rust tests run in release mode too, because that is what the player ships as.
set -euo pipefail
cd "$(dirname "$0")/.."
cargo fmt --check
cargo clippy -q --workspace --all-targets -- -D warnings & jobs=($!)
cargo clippy -q -p volumetric-player -p volumetric-bake --target wasm32-unknown-unknown -- -D warnings & jobs+=($!)
cargo test -q --workspace & jobs+=($!)
{ cargo test -q --release --workspace && ./scripts/build-site.sh; } & jobs+=($!)
for job in "${jobs[@]}"; do wait "$job"; done
node scripts/test-browser.mjs

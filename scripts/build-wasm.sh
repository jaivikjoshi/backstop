#!/bin/sh
# Builds the engine for the browser into web/public/backstop.wasm.
set -e
cd "$(dirname "$0")/.."
CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_PROFILE_RELEASE_STRIP=true RUSTFLAGS="-C target-feature=+simd128" \
  cargo build --release -p backstop-wasm --target wasm32-unknown-unknown
cp target/wasm32-unknown-unknown/release/backstop_wasm.wasm web/public/backstop.wasm
ls -l web/public/backstop.wasm

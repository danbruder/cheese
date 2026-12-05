#!/usr/bin/env bash
# Builds the browser's copy of the rules, engine and coach (local/) to
# WebAssembly. Release server builds embed it; the dev server reads it from
# disk. Needs: rustup target add wasm32-unknown-unknown
set -euo pipefail
cd "$(dirname "$0")/../local"
cargo build --release --target wasm32-unknown-unknown "$@"

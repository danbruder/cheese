#!/usr/bin/env bash
# Dev loop with no extra tools: rebuild Elm when frontend/src changes
# (~0.1s, no Rust rebuild: the debug server reads frontend/dist and static/
# from disk per request), rebuild + restart the server when Rust changes
# (~1s incremental). Edit static/app.css and just reload the browser.
set -euo pipefail
cd "$(dirname "$0")/.."
export PORT="${PORT:-8080}" DATABASE_PATH="${DATABASE_PATH:-data/cheese.db}" RUST_LOG="${RUST_LOG:-info}"

elm_build() { (cd frontend && elm make src/Main.elm --output=dist/main.js 2>&1 | grep -v '^Compiling' || true); }
server_pid=""
restart() {
  [[ -n "$server_pid" ]] && kill "$server_pid" 2>/dev/null && wait "$server_pid" 2>/dev/null || true
  if cargo build -q; then ./target/debug/cheese & server_pid=$!; fi
}
trap '[[ -n "$server_pid" ]] && kill "$server_pid" 2>/dev/null; exit 0' INT TERM

stamp_elm=$(mktemp); stamp_rs=$(mktemp)
wasm_build() { scripts/wasm.sh -q || true; }
wasm_build; elm_build; restart
echo "cheese dev server on http://localhost:$PORT (Ctrl-C to stop)"
while sleep 0.4; do
  if [[ -n "$(find frontend/src frontend/elm.json -newer "$stamp_elm" -print -quit)" ]]; then
    touch "$stamp_elm"; elm_build; echo "[dev] elm rebuilt"
  fi
  if [[ -n "$(find src local/src Cargo.toml build.rs -newer "$stamp_rs" -print -quit)" ]]; then
    touch "$stamp_rs"; wasm_build; restart; echo "[dev] server restarted"
  fi
done

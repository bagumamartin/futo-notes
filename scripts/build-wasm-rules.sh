#!/usr/bin/env bash
#
# Build the note rules to WebAssembly for the web editor.
#
# Output lands in packages/editor/src/wasm/generated/ (gitignored — it is a
# build artifact, like the UniFFI bindings and jniLibs, AGENTS.md M16):
#
#   futo_notes_wasm.js       wasm-bindgen glue (ESM, --target web)
#   futo_notes_wasm.d.ts     its types
#   futo_notes_wasm_bg.wasm  the module itself
#   bytes.ts                 the module base64-encoded as a TS string
#   constants.ts             the rule constants, read out of the module
#
# bytes.ts is why the editor needs no bundler wasm plugin and no runtime
# fetch: the same import graph works under vitest, tsx (the conformance
# generator), the main Vite build, and the vite-plugin-singlefile editor
# bundle, where the wasm HAS to be inlined because there is only one file.
#
#   scripts/build-wasm-rules.sh          release (default)
#   scripts/build-wasm-rules.sh --dev    fast, unoptimized
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="$ROOT/packages/editor/src/wasm/generated"
PROFILE="--release"
[ "${1:-}" = "--dev" ] && PROFILE="--dev"

command -v wasm-pack >/dev/null 2>&1 || {
  echo "wasm-pack not found. Install it with: cargo install wasm-pack" >&2
  exit 1
}

rustup target list --installed | grep -qx wasm32-unknown-unknown || {
  echo "Missing target. Run: rustup target add wasm32-unknown-unknown" >&2
  exit 1
}

echo "==> wasm-pack build ($PROFILE)"
# --target web: plain ESM with an explicit init, no bundler plugin required.
# --no-pack/--no-typescript-tests: we consume the files directly, we do not
# publish an npm package from them.
wasm-pack build "$ROOT/crates/futo-notes-wasm" \
  --target web \
  --out-dir "$OUT_DIR" \
  --out-name futo_notes_wasm \
  --no-pack \
  $PROFILE

# wasm-pack drops a .gitignore that would hide the directory from `git status`
# even though our own .gitignore already covers it; remove it so there is one
# place that decides.
rm -f "$OUT_DIR/.gitignore"

echo "==> emitting bytes.ts + constants.ts"
node "$ROOT/scripts/emit-wasm-artifacts.mjs" "$OUT_DIR"

echo "==> done: $OUT_DIR"

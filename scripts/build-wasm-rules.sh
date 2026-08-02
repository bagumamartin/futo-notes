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
#   constants.ts             the rule constants, resolved on the HOST
#
# bytes.ts is what the SINGLE-FILE native editor bundle imports: there is
# nowhere for it to fetch a .wasm from. The main app build imports the .wasm
# instead, as a real asset the browser fetches and stream-compiles — see
# packages/editor/src/wasm/index.ts and vite.config.ts.
#
# WHY NOT wasm-pack. It only knows cargo's `dev` and `release` profiles, and
# this module wants its own: `release` is the desktop binary's, which must not
# be stripped as hard as a downloaded artifact can be, and the module wants
# `wasm-opt` and panic-path remapping that wasm-pack does not expose. So the
# three steps it wraps are spelled out below against the `wasm-rules` profile
# in the workspace Cargo.toml. wasm-pack is still the easiest way to GET the
# two tools, and it caches them where this script looks.
#
#   scripts/build-wasm-rules.sh          release (default)
#   scripts/build-wasm-rules.sh --dev    fast, unoptimized, no wasm-opt
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
OUT_DIR="$ROOT/packages/editor/src/wasm/generated"
PROFILE="wasm-rules"
TARGET_DIR="wasm-rules"
[ "${1:-}" = "--dev" ] && { PROFILE="dev"; TARGET_DIR="debug"; }

# The CLI must match the `wasm-bindgen` crate version in Cargo.lock exactly; a
# mismatch produces glue that silently disagrees with the module's ABI.
WANT_BINDGEN=$(sed -n '/^name = "wasm-bindgen"$/{n;s/^version = "\(.*\)"$/\1/p;q}' "$ROOT/Cargo.lock")

# $1 = binary name, $2 = env override, $3 = glob under the wasm-pack cache.
find_tool() {
  if [ -n "${2:-}" ]; then echo "$2"; return; fi
  if command -v "$1" >/dev/null 2>&1; then command -v "$1"; return; fi
  ls -1 "$HOME"/.cache/.wasm-pack/$3 2>/dev/null | head -1 || true
}

WASM_BINDGEN_BIN=$(find_tool wasm-bindgen "${WASM_BINDGEN:-}" 'wasm-bindgen-*/wasm-bindgen')
WASM_OPT_BIN=$(find_tool wasm-opt "${WASM_OPT:-}" 'wasm-opt-*/bin/wasm-opt')

[ -n "$WASM_BINDGEN_BIN" ] || {
  echo "wasm-bindgen CLI not found. Install it with:" >&2
  echo "  cargo install wasm-bindgen-cli --version $WANT_BINDGEN" >&2
  echo "(or set \$WASM_BINDGEN; 'cargo install wasm-pack' also caches one)" >&2
  exit 1
}
HAVE_BINDGEN=$("$WASM_BINDGEN_BIN" --version | awk '{print $2}')
[ "$HAVE_BINDGEN" = "$WANT_BINDGEN" ] || {
  echo "wasm-bindgen CLI is $HAVE_BINDGEN but the crate is $WANT_BINDGEN." >&2
  echo "They must match: cargo install wasm-bindgen-cli --version $WANT_BINDGEN" >&2
  exit 1
}

rustup target list --installed | grep -qx wasm32-unknown-unknown || {
  echo "Missing target. Run: rustup target add wasm32-unknown-unknown" >&2
  exit 1
}

# Panic locations put absolute source paths in the module: ~2 KB of a file the
# editor downloads, and the build machine's home directory in a shipped
# artifact. Remap them to short stable tokens — this is a rename, not a strip,
# so a panic still says which file and line.
export RUSTFLAGS="${RUSTFLAGS:-} \
  --remap-path-prefix=$HOME/.cargo/registry/src=/crates \
  --remap-path-prefix=$(rustc --print sysroot)=/rust \
  --remap-path-prefix=$ROOT=/futo"

echo "==> cargo build --profile $PROFILE --target wasm32-unknown-unknown"
cargo build --manifest-path "$ROOT/Cargo.toml" \
  --profile "$PROFILE" \
  --target wasm32-unknown-unknown \
  -p futo-notes-wasm

echo "==> wasm-bindgen $HAVE_BINDGEN (--target web)"
rm -rf "$OUT_DIR"
mkdir -p "$OUT_DIR"
# --target web: plain ESM with an explicit init, no bundler plugin required.
"$WASM_BINDGEN_BIN" \
  --target web \
  --out-dir "$OUT_DIR" \
  --out-name futo_notes_wasm \
  --remove-name-section \
  --remove-producers-section \
  "$ROOT/target/wasm32-unknown-unknown/$TARGET_DIR/futo_notes_wasm.wasm"

if [ "$PROFILE" = "wasm-rules" ]; then
  [ -n "$WASM_OPT_BIN" ] || {
    echo "wasm-opt not found. Install binaryen, set \$WASM_OPT, or pass --dev." >&2
    echo "('cargo install wasm-pack' caches one under ~/.cache/.wasm-pack)" >&2
    exit 1
  }
  echo "==> wasm-opt -Oz"
  # -Oz over -Os: 838 B smaller raw for no measurable change in any rule
  # (unlike cargo's `opt-level`, where "z" costs 2x — see the profile in the
  # workspace Cargo.toml). Raw bytes are what the single-file native editor
  # pays for, since it carries the module as base64.
  "$WASM_OPT_BIN" -Oz \
    --enable-bulk-memory --enable-nontrapping-float-to-int \
    "$OUT_DIR/futo_notes_wasm_bg.wasm" -o "$OUT_DIR/futo_notes_wasm_bg.wasm"
fi

echo "==> emitting bytes.ts"
node "$ROOT/scripts/emit-wasm-artifacts.mjs" "$OUT_DIR"

# The constants are compile-time values, so a HOST build resolves them; the
# module never carries a JSON writer. `env -u RUSTFLAGS` because the panic-path
# remapping exported above is for the wasm artifact only, and leaving it set
# would invalidate the whole host cargo cache on every run.
echo "==> emitting constants.ts"
env -u RUSTFLAGS FUTO_WASM_CONSTANTS_OUT="$OUT_DIR/constants.ts" \
  cargo test --manifest-path "$ROOT/Cargo.toml" \
  -p futo-notes-wasm --test rule_constants --quiet

echo "==> done: $OUT_DIR"

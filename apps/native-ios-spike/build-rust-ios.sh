#!/usr/bin/env bash
# Build the futo-notes-sync Rust crate for iOS (device + simulator), generate
# the UniFFI Swift bindings, and assemble FutoNotesSync.xcframework that the
# SwiftUI spike links. Run before apps/native-ios-spike/run.sh.
#
# NOTE: built with the DEV profile on purpose — the workspace release profile
# uses panic="abort", which breaks UniFFI's panic catching.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
cd "$ROOT"

SPIKE="apps/native-ios-spike"
GEN="$SPIKE/Sources/Generated"
XCF="$SPIKE/FutoNotesSync.xcframework"
HEADERS="$ROOT/target/uniffi-headers"

echo "==> Building futo-notes-sync for device (aarch64-apple-ios)"
cargo build -p futo-notes-sync --target aarch64-apple-ios

echo "==> Building futo-notes-sync for simulator (aarch64-apple-ios-sim)"
cargo build -p futo-notes-sync --target aarch64-apple-ios-sim

echo "==> Building host lib (for binding generation metadata)"
cargo build -p futo-notes-sync

echo "==> Generating Swift bindings"
rm -rf "$GEN"; mkdir -p "$GEN"
cargo run -p futo-notes-sync --bin uniffi-bindgen -- generate \
  --library target/debug/libfuto_notes_sync.dylib \
  --language swift \
  --out-dir "$GEN"

echo "==> Assembling module headers"
rm -rf "$HEADERS"; mkdir -p "$HEADERS"
cp "$GEN/futo_notes_syncFFI.h" "$HEADERS/"
# Xcode expects the umbrella module map to be named module.modulemap.
cp "$GEN/futo_notes_syncFFI.modulemap" "$HEADERS/module.modulemap"
# The .swift stays in Sources/Generated as an app source; the FFI header +
# modulemap belong in the xcframework, not the Swift sources dir.
rm -f "$GEN/futo_notes_syncFFI.h" "$GEN/futo_notes_syncFFI.modulemap"

echo "==> Creating $XCF"
rm -rf "$XCF"
xcodebuild -create-xcframework \
  -library target/aarch64-apple-ios/debug/libfuto_notes_sync.a -headers "$HEADERS" \
  -library target/aarch64-apple-ios-sim/debug/libfuto_notes_sync.a -headers "$HEADERS" \
  -output "$XCF"

echo "==> Done: $XCF and $GEN/futo_notes_sync.swift"

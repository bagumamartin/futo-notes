#!/usr/bin/env node
// Patch UniFFI 0.28-generated Swift bindings for Swift 6 `complete` strict
// concurrency.
//
// WHY THIS EXISTS
// ---------------
// The iOS app builds under SWIFT_VERSION=6.0 + SWIFT_STRICT_CONCURRENCY=complete
// (see apps/ios/project.yml). UniFFI 0.28.3's Swift generator predates the
// annotations the Swift 6 checker needs, so its internal scaffolding globals
// trip "not concurrency-safe because it is nonisolated global shared mutable
// state". Newer UniFFI generators emit `nonisolated(unsafe)` on exactly these
// declarations; we apply the same annotation post-generation so the binding
// compiles cleanly on the iOS 18 floor.
//
// The generated file (apps/ios/Sources/Generated/futo_notes_ffi.swift) is
// gitignored and recreated by scripts/build-rust-ios.sh on every build
// (`rm -rf "$GEN"`), so hand-edits would not survive. This patch runs as a
// post-generation step in that script and is idempotent.
//
// WHY `nonisolated(unsafe)` IS CORRECT (NOT A RACE MASK) FOR EACH GLOBAL
// ----------------------------------------------------------------------
//   1. UniffiCallbackInterface*.vtable  (`static var`)
//        A struct of C function pointers. Written exactly once during
//        uniffiCallbackInit*() at library init (passed by `&` to Rust, which
//        copies it into its own vtable registry), read-only thereafter. The
//        Swift side never mutates it after init. Single write-then-read.
//   2. FfiConverterCallbackInterface*.handleMap  (`static var`)
//        A UniffiHandleMap<T>. Every mutating access (insert/get/remove) goes
//        through an internal NSLock (`lock.withLock { ... }`, see the
//        UniffiHandleMap definition in the same file). The reference is
//        assigned once; the object is fully self-synchronized.
//   3. uniffiContinuationHandleMap  (`let`)
//        Also a UniffiHandleMap<T>; flagged only because UniffiHandleMap is a
//        non-Sendable class. The reference is immutable (`let`) and the object
//        is internally lock-guarded — provably thread-safe.
//   4. initializationResult  (`var`)
//        A lazily-initialized global. Swift guarantees a global/static stored
//        property's initializer runs exactly once with thread-safe
//        (dispatch_once) semantics; it is only ever read afterward (via
//        uniffiEnsureInitialized()). Effectively immutable post-init.
//
// All four are the standard UniFFI scaffolding globals, identical in shape
// across generated bindings; the patterns below are deliberately type-name
// agnostic so additional callback interfaces / handle maps are covered too.
//
// Usage: node scripts/patch-uniffi-swift-concurrency.mjs <path-to-swift-file>

import { readFileSync, writeFileSync } from "node:fs";

const file = process.argv[2];
if (!file) {
  console.error(
    "usage: node scripts/patch-uniffi-swift-concurrency.mjs <generated.swift>",
  );
  process.exit(2);
}

const src = readFileSync(file, "utf8");

// Each rule matches a declaration that the Swift 6 concurrency checker flags as
// "nonisolated global shared mutable state" and prepends `nonisolated(unsafe)`
// to the access-control / `static` keyword. The leading-whitespace capture is
// preserved so indentation is untouched. The negative lookahead on
// `nonisolated(unsafe)` makes every rule idempotent (and a no-op if a future
// UniFFI bump emits the annotation itself).
const rules = [
  // 1. Callback-interface vtable: `static var vtable: UniffiVTableCallbackInterface...`
  {
    name: "vtable",
    re: /^(\s*)(?!nonisolated\(unsafe\) )(static var vtable: UniffiVTableCallbackInterface)/gm,
  },
  // 2. Callback-interface handle map: `fileprivate static var handleMap = UniffiHandleMap<...>`
  {
    name: "handleMap",
    re: /^(\s*)(?!nonisolated\(unsafe\) )((?:fileprivate |private |public |internal )?static var handleMap = UniffiHandleMap)/gm,
  },
  // 3. Async continuation handle map: `fileprivate let uniffiContinuationHandleMap = UniffiHandleMap<...>`
  {
    name: "uniffiContinuationHandleMap",
    re: /^(\s*)(?!nonisolated\(unsafe\) )((?:fileprivate |private |public |internal )?let uniffiContinuationHandleMap = UniffiHandleMap)/gm,
  },
  // 4. One-time init result: `private var initializationResult: InitializationResult = {`
  {
    name: "initializationResult",
    re: /^(\s*)(?!nonisolated\(unsafe\) )((?:fileprivate |private |public |internal )?var initializationResult: InitializationResult)/gm,
  },
];

let out = src;
const applied = {};
for (const { name, re } of rules) {
  let count = 0;
  out = out.replace(re, (_m, indent, decl) => {
    count += 1;
    return `${indent}nonisolated(unsafe) ${decl}`;
  });
  applied[name] = count;
}

if (out !== src) {
  writeFileSync(file, out, "utf8");
}

const total = Object.values(applied).reduce((a, b) => a + b, 0);
const detail = Object.entries(applied)
  .map(([k, v]) => `${k}=${v}`)
  .join(" ");
console.log(
  total > 0
    ? `patched ${total} UniFFI global(s) with nonisolated(unsafe) [${detail}]`
    : `no changes (already concurrency-safe) [${detail}]`,
);

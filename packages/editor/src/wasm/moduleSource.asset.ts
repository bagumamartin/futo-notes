// WHERE THE WASM MODULE COMES FROM — the real-asset build.
//
// vite.config.ts aliases `./moduleSource` here for the MAIN APP build, where
// there is a `dist/assets/` to put files in. The browser then fetches the
// module as a `.wasm` and `WebAssembly.instantiateStreaming` compiles it as it
// arrives, instead of the bundle carrying it as base64 — which costs 33% over
// the raw bytes, is decoded on the main thread, and cannot be compiled while
// it downloads.
//
// The single-file native editor keeps the inlined default: it has nowhere to
// fetch from. See `moduleSource.ts` — the two files export the same surface.

import wasmUrl from './generated/futo_notes_wasm_bg.wasm?url';

/** What to hand `init()`: a URL it will fetch and stream-compile. */
export function moduleSource(): string {
  return wasmUrl;
}

/**
 * No bytes are available without a fetch, so the synchronous fallback in
 * `rules()` cannot run here and reports that instead of guessing.
 */
export function syncModuleBytes(): Uint8Array | null {
  return null;
}

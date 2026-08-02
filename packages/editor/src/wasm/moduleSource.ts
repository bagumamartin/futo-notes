// WHERE THE WASM MODULE COMES FROM — the inlined default.
//
// The module is base64 in the JavaScript bundle. That is required for the
// SINGLE-FILE native editor (vite-plugin-singlefile: there is no second file
// to fetch), and it is what makes vitest, `tsx`, and the conformance
// generator work with no bundler wasm plugin at all. It costs ~33% over the
// raw bytes.
//
// The main app build does NOT want that, and swaps this module for
// `moduleSource.asset.ts` through one alias in vite.config.ts. Both files
// export the same two functions and nothing else knows the difference —
// `index.ts` has one loader, not two.

import { WASM_BASE64 } from './generated/bytes';

let decoded: Uint8Array | null = null;

function base64ToBytes(base64: string): Uint8Array {
  const binary = atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let index = 0; index < binary.length; index += 1) {
    bytes[index] = binary.charCodeAt(index);
  }
  return bytes;
}

/** What to hand `init()`: the decoded module bytes. */
export function moduleSource(): Uint8Array {
  decoded ??= base64ToBytes(WASM_BASE64);
  return decoded;
}

/**
 * The bytes, for the synchronous fallback in `rules()`. Available here because
 * they are already in the bundle; `null` in the asset build, where there is
 * nothing to compile synchronously from.
 */
export function syncModuleBytes(): Uint8Array | null {
  return moduleSource();
}

// Loader for the note-rules WebAssembly module (crates/futo-notes-wasm).
//
// The rules themselves are Rust. This file is the only place that knows the
// module has to be instantiated, and it hands the rest of the package a
// SYNCHRONOUS call surface once it has been — per-keystroke work must not go
// async (AGENTS.md M5).
//
// WHY AN EXPLICIT init RATHER THAN TOP-LEVEL AWAIT
// Top-level await would make this invisible to callers, but it compiles only
// at ES2022+, and both Vite builds target ES2020 on purpose: that is the
// Chromium-80 floor the Android System WebView story depends on
// (docs/spec/editor.md, github#8). Raising it to ES2022 would move the floor
// to Chromium 89. So instantiation is explicit and each entry point awaits it
// before mounting.
//
// WHY THE MODULE IS EMBEDDED AS BASE64
// The native editor ships as ONE self-contained HTML file
// (vite-plugin-singlefile), so there is nothing to fetch a .wasm from. An
// inlined module also means no bundler wasm plugin and identical behavior
// under vitest, tsx, and both Vite builds.

import init, { initSync } from './generated/futo_notes_wasm.js';
import * as bindings from './generated/futo_notes_wasm.js';
import { WASM_BASE64 } from './generated/bytes';

export { RULE_CONSTANTS } from './generated/constants';

export type Bindings = typeof bindings;

/**
 * The instantiated module's raw exports. Only `memory` is used — the flat call
 * boundary (`flat.ts`) reads the arena straight out of linear memory — but
 * wasm-bindgen hands the whole table back, so it is typed as what we need.
 */
type RawExports = { memory: WebAssembly.Memory };

let loaded: Bindings | null = null;
let raw: RawExports | null = null;
let loading: Promise<void> | null = null;

function base64ToBytes(base64: string): Uint8Array {
  const binary = atob(base64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

/**
 * Instantiate the note-rules module. Idempotent and safe to call
 * concurrently; every caller awaits the same instantiation.
 *
 * Every entry point that can reach a rule must await this before running:
 * `src/main.ts`, `src/editor-embed/main.ts`, the vitest setup files, and
 * `tests/conformance/generate.mjs`.
 */
export async function initNoteRules(): Promise<void> {
  if (loaded) return;
  loading ??= init({ module_or_path: base64ToBytes(WASM_BASE64) }).then((exports) => {
    raw = exports as unknown as RawExports;
    loaded = bindings;
  });
  await loading;
}

/**
 * The instantiated rule bindings. Synchronous — this is what every wrapper in
 * this package calls.
 *
 * If [`initNoteRules`] has not run, this instantiates the module
 * synchronously rather than returning a wrong answer: a rule that silently
 * mis-sanitizes a title would reach the filesystem.
 *
 * The synchronous path is a SAFETY NET, not the intended route. It exists
 * because module-level state does not survive everything — `vi.resetModules()`
 * hands the importing test a fresh, uninstantiated copy of the wasm-bindgen
 * glue, and a rule called from there must still be correct. Browsers refuse
 * synchronous compilation of a module this size on the main thread, so there
 * the awaited `initNoteRules()` in the entry point is the only path that
 * works, and the error below says so.
 */
export function rules(): Bindings {
  if (loaded) return loaded;
  try {
    raw = initSync({ module: base64ToBytes(WASM_BASE64) }) as unknown as RawExports;
  } catch (cause) {
    // `Error`'s `cause` option needs the ES2022 lib; this project targets
    // ES2020 (see the header), so the reason goes in the message.
    throw new Error(
      'Note rules are not initialized, and synchronous instantiation failed ' +
        '(browsers reject it on the main thread for a module this size). Await ' +
        'initNoteRules() from @futo-notes/editor before mounting — see ' +
        `packages/editor/src/wasm/index.ts. Cause: ${String(cause)}`,
    );
  }
  loaded = bindings;
  return loaded;
}

/**
 * The module's linear memory. The flat call boundary reads the arena header
 * and the input/output buffers out of it directly — see `flat.ts`.
 */
export function wasmMemory(): WebAssembly.Memory {
  if (raw === null) rules();
  return (raw as RawExports).memory;
}

/** True once [`initNoteRules`] has completed. */
export function noteRulesReady(): boolean {
  return loaded !== null;
}

// Vitest global setup: instantiate the note-rules wasm module.
//
// The rules are Rust compiled to WebAssembly (crates/futo-notes-wasm) and
// throw if called before instantiation, so every test file that touches a
// rule — directly or through a component — needs this first. Registered as
// `test.setupFiles` in vitest.config.ts and packages/editor/vitest.config.ts,
// which is the test-runner equivalent of what src/main.ts does before mount.

import { beforeAll } from 'vitest';
import { initNoteRules } from '@futo-notes/editor';

beforeAll(async () => {
  await initNoteRules();
});

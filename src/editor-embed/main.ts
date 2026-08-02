// Embedded editor entry for the native iOS/Android shells.
//
// The note rules are Rust compiled to WebAssembly (crates/futo-notes-wasm),
// inlined into this single-file bundle as base64. Instantiating that module
// is the only thing the editor waits on before mounting; see
// packages/editor/src/wasm/index.ts for why the init is explicit rather than
// a top-level await (the ES2020 / Chromium-80 floor).
import { initNoteRules } from '@futo-notes/editor';
import { startEmbeddedEditor } from './startEmbeddedEditor';

void initNoteRules().then(startEmbeddedEditor);

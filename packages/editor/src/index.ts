// The futoBridge contract (editor ↔ host).
export * from './bridge';

// The mobile markdown-toolbar manifest (items/order/icons/visibility) —
// rendered by the embed's web toolbar and codegen'd into the native shells
// (scripts/gen-toolbar-spec.ts).
export * from './toolbar';

// The deterministic note rules (filename/title, tags, preview, images).
//
// These are PROJECTIONS of the canonical Rust rules (`futo-notes-model` /
// `futo-notes-core`), compiled to WebAssembly by `crates/futo-notes-wasm`.
// They are exported from the web layer because the editor needs them
// synchronously per keystroke (tag highlighting, the tag bar) — which a wasm
// call is, once the module is instantiated. Routing them through Tauri IPC
// instead would regress typing latency; keeping a second TypeScript
// implementation, which is what this package used to do, cost a permanent
// two-language sync obligation. The conformance fixtures
// (tests/conformance/*.json) now prove a projection rather than pin a twin.
//
// `initNoteRules()` MUST be awaited by every entry point before a rule runs.
export { initNoteRules, noteRulesReady } from './wasm';
export { clearRuleCaches } from './wasm/memo';
export * from './filename';
export * from './tags';
export * from './preview';
export * from './images';

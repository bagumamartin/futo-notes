// App entry.
//
// The note rules are Rust compiled to WebAssembly (crates/futo-notes-wasm),
// and the module has to be instantiated before anything can call one.
// Instantiation is the ONLY thing mounting waits on, and the crash handler is
// installed first so a failure during it is still reported.
//
// AGENTS.md M1 forbids gating render on slow async work. Instantiating is not
// slow — it is a synchronous-in-practice decode plus WebAssembly.instantiate
// of a ~116 KB module already inlined in this bundle, so there is no network,
// no filesystem, and no IPC on this path.
import { initNoteRules } from '@futo-notes/editor';
import { installGlobalHandlers } from '$features/system/crashHandler';
import { startApp } from './startApp';

installGlobalHandlers();

void initNoteRules().then(startApp);

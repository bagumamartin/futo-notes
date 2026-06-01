//! `futo-notes-app` — composition root.
//!
//! Wires `futo-notes-model` (rules + CRUD), `futo-notes-index` (search),
//! `futo-notes-sync` (HTTP client + wire protocol), and
//! `futo-notes-inference` (embeddings) into the orchestration the three
//! runtimes share. Owns the sync orchestrator (pull→merge→write→push→
//! checkpoint), which relocates here from `futo-notes-sync` in Phase 5.
//!
//! Consumed by the Tauri backend via `#[tauri::command]` wrappers and by
//! `futo-notes-ffi` (UniFFI) for iOS + Android.
//!
//! Composition: re-exports `model` (rules + CRUD), `index` (search), and
//! `sync` (HTTP client + orchestrator) so `futo-notes-ffi` and the Tauri
//! backend have a single "app" import surface. The sync orchestrator
//! relocates fully into this crate in Phase 5.

pub use futo_notes_index as index;
pub use futo_notes_model as model;
pub use futo_notes_sync as sync;

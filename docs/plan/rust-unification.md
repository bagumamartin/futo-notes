# Plan — One Rust Core for Everything

**Goal:** all runtimes run the **same Rust crates** for the *domain* — note CRUD,
scanning, rules, search, sync. UI stays per-runtime (Svelte / SwiftUI / Compose)
plus the shared web editor. Retire the parallel TypeScript note domain and the
conformance-parity burden it requires.

Reverses the earlier Rust→TS port (`4c58e1b`, `ce9bb37`, `9b68c5f` added the
now-removed "TypeScript First" guidance). Sync already went back to Rust
(`49d7965` + the desktop-sync unification on this branch).

## The two adapters (this is the mental model)

The domain lives in shared crates. Each runtime has exactly one **adapter** that
exposes those crates to its UI — and the adapter is *inherently* per-runtime:

- **`futo-notes-ffi`** — the **UniFFI adapter** for native iOS/Android (`NoteStore`, `SyncClient`, generates Swift/Kotlin).
- **`futo-notes-tauri`** (`apps/tauri/src-tauri`) — the **Tauri adapter** for desktop + Tauri-iOS/Android: the `#[tauri::command]` surface (`core.rs`, `sync.rs`, `search.rs`, `rules.rs`, `lib.rs`). It is Rust, so it consumes the crates **directly** — it never uses the UniFFI objects.

It already declares deps on `futo-notes-{core,sync,model,index,inference}` and
has `rules.rs`/`search.rs` command files (from `02b473f`). So the wiring is
*partly there*; the shared Svelte app just still calls its own TS instead.

The "TypeScript layer" being retired is the shared Svelte app's **domain** logic
(`notesIndex.ts`, note CRUD in `platform/tauri.ts`, `searchIndex.ts`,
`packages/shared` rules) — used by **all** Tauri targets, so this also removes
the iOS `plugin-fs` hangs that `platform/tauri.ts` guards with timeouts. The web
editor + per-runtime UI are untouched.

## What already exists (the lift is re-wiring, not rewriting)

| Domain | Rust crate | Desktop today | Action |
|---|---|---|---|
| Sync orchestrator + SSE | `futo-notes-sync` | uses it (this branch) | ✅ done |
| Note rules | `futo-notes-model::{filename,tags,image,wikilinks}` + `futo-notes-tauri/rules.rs` | TS `packages/shared`, pinned by `tests/conformance/*.json` | switch TS → `rules.rs`, retire port |
| Note CRUD / scan / preview | `futo-notes-model::crud` (full surface) | TS `notesIndex.ts` + `plugin-fs` (+ `fs_*` cmds) | add commands, wire TS |
| Full-text + semantic search | **merge `futo-notes-search`** (Tantivy BM25 + SPLADE) from `native-ios-spike-splade`; supersedes `futo-notes-index` | TS MiniSearch (`searchIndex.ts`) | merge engine, re-add wiring, retire MiniSearch |
| Embeddings / SPLADE encode | `futo-notes-inference` (+ `splade_encoder.rs` on the splade branch) | Rust | merge SPLADE encoder |
| Sync-client wrapper (session/gate/live-task) | duplicated: `futo-notes-ffi` `SyncClient` + `futo-notes-tauri` `SyncState` | — | hoist into crate |

Recovery aid: pre-`4c58e1b`/`ce9bb37` commits hold the old desktop note commands
+ Rust index — a wiring template where `futo-notes-model` doesn't already cover a
path.

---

## Phase 0 — Foundations & contracts (small, do first)

**Why:** lock the command surface + the reactive-feed model before touching call
sites, so Phases 1–2 don't thrash.

- Confirm `futo-notes-tauri` deps (already has model/index/inference); add `futo-notes-app` umbrella if convenient.
- Decide the **command shape**: coarse, batch-friendly (`scan_notes` returns all metadata in one call; `read_note(id)`; mutations return the resulting id). Mirror the FFI `NoteStore` method set so both adapters expose the same surface. Recover the old command names from git as a template.
- Decide the **reactive feed**: commands return data on demand; the existing `core.rs` filesystem watcher (`fs:change`, already wired + with sync watcher-suppression) is the push channel — on a change the Svelte store re-reads via command. No new event system.
- **Hard constraint (carry through every phase):** never gate UI render on FS I/O. `App.svelte` flips `initialized` synchronously; commands are `await`ed in the background and `$state` applies reactively. Past hangs (`bootstrapSearchIndex`, `scanNotePreviewsWithBodies`, iOS cold-sandbox `plugin-fs`) all came from awaiting before render. This is the #1 risk of the whole migration.
- **Verify:** type-check + a no-op build; no behavior change yet.

## Phase 1 — Note CRUD + scanning on Rust (the heavy phase)

**Why:** this is the bulk — it removes `plugin-fs` note I/O and the TS rule
duplication, and it's where the reactive rewrite lives.

- **Commands** in `futo-notes-tauri` over `futo-notes-model::crud`: `scan_notes`, `scan_folders`, `read_note`, `write_note`, `create_note`, `delete_note`, `rename_note`, `move_note`, `create_folder`, `note_exists`, `make_preview`. Consolidate the existing `fs_move_note` / `fs_*_folder` onto the model so there's one path.
- **Rewire TS:** `src/lib/notesIndex.ts` + the read/write/scan in `platform/tauri.ts` + `notes.svelte.ts` call commands instead of `plugin-fs`. Keep `notesCache` `$state`; feed it from `scan_notes` at boot (background) and from watcher-driven re-reads on `fs:change`.
- **Rules:** route `sanitizeTitle`/`validateTitle`/`extractTags`/image checks through `rules.rs` commands (already exist), or keep a thin TS shim that calls them. Once TS no longer re-implements the rules, `tests/conformance/*.json` is redundant — one source of truth.
- **Watcher integration:** the sync watcher-suppression (from the unification) and the note-CRUD watcher are the same `core.rs` mechanism — make sure a Rust-driven write suppresses its own `fs:change` so the list doesn't double-refresh (the recently-fixed `editor roundtrip` refresh path shows how subtle this is).
- **Risks:** IPC-per-op (mitigate: `scan_notes` is one call, not N; editor saves already debounced; watcher pushes deltas). Reactive parity (the sidebar must update from Rust data exactly as from TS — diff against current behavior). iOS render-gating (Phase 0 constraint).
- **Verify:** port `notes.test`/`notesIndex.test` to drive the commands; `just test-cross-platform`; real-app on **desktop + Tauri-iOS** (confirm the `plugin-fs` hang class is gone).

## Phase 2 — Search: merge the Tantivy + SPLADE engine

**Source:** `~/Developer/futo-notes/.claude/worktrees/native-ios-spike-splade`,
commit `a347b13` (+ its `docs/migration/splade-integration-plan.md`, which is the
authoritative wiring guide). That commit **renames `futo-notes-index` →
`futo-notes-search`** (Tantivy BM25 one-doc-per-note + SPLADE one-doc-per-chunk
with a custom scorer + a background indexer), adds `splade_encoder.rs` to
`futo-notes-inference`, and **strips the Tauri/FFI/UI wiring** (deletes the old
`search_notes` command). So:

1. **Merge the engine.** Cherry-pick `a347b13` onto this branch (it shares the
   `e0b988b` ancestor; cleaner than a full branch merge). Expect conflicts in the
   files my sync work also touched — `futo-notes-tauri/src/lib.rs` (my
   `e2ee_start_live/stop_live` + `mod e2ee_client` removal vs its `search_notes`
   removal), `apps/tauri/.../Cargo.toml`, `Cargo.lock`, `src/lib/bindings.ts`
   (regenerate), `futo-notes-app`. All in different sections → resolvable;
   regenerate `Cargo.lock` + `bindings.ts`.
2. **Re-add the platform wiring** (what `a347b13` stripped), per its integration
   plan: a `futo-notes-tauri` search command shim over `futo-notes-search`
   (index build at boot — BM25 fast, SPLADE backfill — + query fusing BM25⊕SPLADE
   via RRF), and the FFI `SearchEngine` for native. Wire `futo-notes-inference`'s
   SPLADE encoder for the doc/query path.
3. **Switch the desktop** `searchIndex.ts` call sites to the command; run Rust +
   MiniSearch in parallel and diff until parity (the crate's stated plan), then
   delete MiniSearch.
- **Verify:** `splade_parity.rs` + the engine's own tests; search Playwright specs; parity diff harness; real-app search on all targets.

## Phase 3 — Sync-wrapper unification + write-once auto-push (small)

**Why:** removes the last sync duplication and lands auto-push once for all.

- Hoist the `SyncClient` wrapper (session mutex + `sync_gate` + live-task mgmt) out of `futo-notes-ffi` into `futo-notes-sync`, parameterized over a `listener` trait. `futo-notes-ffi` supplies a UniFFI-callback listener; `futo-notes-tauri` supplies a Tauri-event listener. Removes ~150 duplicated lines; both adapters then share start/stop/gate logic.
- **Auto-push-on-edit, write-once:** a vault-change signal (from the note-write commands / `NoteStore`) feeds a debounced *local-change* branch in `live::watch` → gated push. Closes the **native send-is-manual gap** and folds the desktop's `notifySavedV2` into the same place. Debounce ~0.8–1.5 s (balance coalescing vs the <2 s propagation target); no-op when disconnected; flush pending on background.
- **Verify:** cross-platform + mac-ios suites; real-app (edit on any device → appears on peers <2 s, no taps).

## Phase 4 — Retire the TS domain + docs

- Delete `notesIndex.ts`, `searchIndex.ts` (MiniSearch), the `plugin-fs` note I/O, the `packages/shared` rule duplication, `tests/conformance/*.json`. The TS layer shrinks to UI + reactive glue + command calls.
- Update `AGENTS.md` (the "TypeScript layer" Monorepo bullet) + `docs/spec/*`.

---

## Sequencing & cross-cutting

- **Order:** 0 → 1 → 2 → 3 → 4. Phase 3's auto-push is the smallest and the current ask — it can land **first for native** (pure Rust, no CRUD migration needed); write-once-for-desktop is cleanest after Phase 1 (or via a small TS→command bridge sooner).
- **Each phase ships behind parity** — run Rust + TS side-by-side and diff before deleting TS (mandatory for search; advisable for CRUD).
- **Top risks, repeated:** render-gating / iOS `plugin-fs` hangs (Phase 0 constraint); IPC-per-op (coarse commands + watcher deltas); reactive-refresh parity (subtle — see the `editor roundtrip` fix); the Phase-2 cherry-pick conflicts with the sync work.

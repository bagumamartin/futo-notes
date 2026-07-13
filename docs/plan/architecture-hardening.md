# Architecture Hardening — Master Plan

**THIS IS A LIVING DOCUMENT and the SOURCE OF TRUTH for this effort.** Sessions
are disposable; this file is not. Any session picking this up: read §10
(execution playbook) first, then act on the packet table in §11. Update this
file and commit on the docs branch after **every** packet state change.

Status: EXECUTING — **P0 Tier-1 COMPLETE ON MAIN (2026-07-12)**: F1-F10 all fixed+merged (!59/!60/!62/!65/!67/!68/!69/!70/!71 + gates !61/!63). PKT-16 F32 crash-cursor MERGED 2026-07-13 (!72). Open: PKT-14 MR !73 merge-on-green, PKT-10 dispatched (Mac host live), **F33 (NEW Tier-1 data-loss, found by L1-2's gate, FIXED on the L1-2 branch 77c783b4): `model::rename_note`'s case-equivalence temp-hop CLOBBERED a distinct case-variant note on case-sensitive filesystems** — pre-existing in the shared verb, so native Android/iOS rename+move AND desktop drag-move were exposed on ext4 (red-first repro: rename("note"→"Note") with both existing overwrote the distinct note's bytes). Fix: temp-hop only when dst missing OR same physical file (canonical-path compare); distinct dst falls through to -2 suffixing; regression test self-probes fs case-sensitivity. Ships to native via the L1-2 MR + next native builds. L1-2 **DONE — MERGED 2026-07-13 (!75, 4165a0eed)** incl. F33 (case-variant rename clobber, pre-existing Tier-1) fixed in the shared verb — native picks it up at next build. (History: was blocked on PKT-20 (test job died twice to the starvation class: run 1 notes.test.ts+markdownRendering timeouts, run 2 searchEngineNotify first-test timeout; NOT an L1-2 regression — each victim passes in the other run + locally; two-strikes → no third blind retry, PKT-20 fix then re-run) (scoped re-check returned 1 P2 REFUTED with evidence: presumed external notes_create automation callers; only callers = this MR's shim + spec name-list + drift registry — command was allowlisted-as-uncalled before the MR). Round 2 record: A1=F33 fixed (Rust); A2 arbitrated CODEX-HIGH-correct via extended retry-path test (pre-fix rename-first stuck permanently; post-fix converges — Claude's 'transient' only holds post-fix); C1 closed BY the A2 write-before-rename reorder (writeNote is create-or-overwrite → missing source recreated from buffer; regression test added) — no separate rename-with-content verb needed, the convergence the 3 reviewers predicted; A3/C2 atomic create both branches; C3 pinned in a contract test that documents (not closes) the case-insensitive-host double divergence — closing it would re-implement Rust's case-fold in the double (M6); L1 fixed. Final commit verified test-only → 30/30 on 533e08f6 still covers production. (History: 2 Codex legs landed: 2 HIGH + 1 P1 + overlapping P2s — all failure-path semantics of the split TS workflows: A1 case-equivalent move MAY CLOBBER distinct note on case-sensitive FS (verify-first; if constructible it's PRE-EXISTING in the shared verb = native Android exposure, Tier-1-class); A2 rename-before-content-write strands stale content on ENOSPC; A3/C2 create orphans zero-byte note; C1 keep-draft recovery breaks on rename-of-missing-source (PKT-4 semantic). Convergent root cause = multi-step TS workflows over single verbs — the packet's own new AGENTS §4 rule; domain-verb fix shape recommended. Claude leg pending; spec line a86d8fb9 landed), L1-2b design delivered (docs/plan/l1-2b-relink-design.md), P1 queue continues. PKT-15 DEFERRED by Justin 2026-07-13. Every MR triple/Codex-reviewed per the 2026-07-12 rule.
Origin: full-repo architecture audit, 2026-07-10 (six parallel read-only tracing/audit
passes + independent verification + a Codex cross-check). Findings were verified
against main @ `eac8dde`; line numbers cite that tree and drift fast —
**re-verify each citation before acting on it** (PKT-0 re-baselines them).
Owner: Justin. Orchestration: Fable session per §10.

> **Baseline (updated by PKT-0, 2026-07-10):** the desktop Rust adapter was
> reorganized on branch `refactor-desktop-rust` (`6506757`, verified state
> `e2bac3b`). **§1.5 is the authoritative citation table** — every F# was
> re-verified against `e2bac3b`. The §1 tables keep the original narrative;
> when they disagree with §1.5, §1.5 wins. Headline: F1–F9 all still live;
> F12 auto-focus half fixed (8cfed4a); F10/F21 partially helped by the reorg;
> F22 now has THREE Rust struct copies (one more than at audit time).

---

## 0. Why this exists

The audit found ~25 issues. Almost none were broken components — they were **broken
seams** (two correct sides of an interface disagreeing about the contract) and
**unguarded copies** (the same concept implemented 2–8× with no lock). The proof of
mechanism is already in this repo: everything with an executable lock (note-rule
conformance fixtures, `toolbar-spec-check`, `spec-gaps` closure probes) never
drifted; everything guarded by prose (AGENTS.md §12, "keep in lockstep" comments)
drifted within months.

The plan therefore has four layers:

- **Layer 0** — fix the known bugs (regression-test-first, per AGENTS.md §7.9).
- **Layer 1** — make single-source *structural*: delete duplicates via codegen and
  FFI exports rather than locking them with discipline.
- **Layer 2** — build the automatic bug-catching machine (sync simulation,
  on-device editor conformance, nightly fleet runs) so these classes are caught by
  CI/cron, not by remembering to run a prompt.
- **Layer 3** — anti-regression ratchets so we are not back here in 3 months.

Guiding constraint: *best simple system for now* (Dan North). Prefer deleting a
copy over locking it; prefer a dumb grep gate that exists over a clever framework
that doesn't; don't ratchet what hasn't burned us.

---

## 1. Findings inventory (ranked)

Rank: (1) data-loss/security, (2) recurrence, (3) blast radius, (4) detection
difficulty. Each maps to a Layer-0 fix and/or a Layer-1/2 structural item.

### Tier 1 — data loss / security

| # | Finding | Evidence (at audit time) |
|---|---|---|
| F1 | **Empty-map reconcile resurrects peer deletes.** `reconcile_empty_map` filters server listing to `!o.deleted` and has no tombstone branch; ancestry is consulted only for live objects. Disconnect → peer deletes → reconnect → note re-POSTs fleet-wide, permanently. No test covers "peer deletes while disconnected". | `crates/futo-notes-sync/src/orchestrator.rs:3085,3099-3103`; memory finding 2026-07-09 re-verified |
| F2 | **`MergedClean` disk writes invisible to native shells.** Push-side clean merge writes merged text locally, increments `uploaded`, records ids only in `updated_ids`/`peer_updated_ids` — which the FFI `From` impl drops. Native reload gates fire on `downloaded>0\|\|deleted>0` only → stale open editor overwrites the merged file on its next 400 ms autosave → peer's merged-in edits silently lost. Desktop is immune (consumes `updatedIds`). | `orchestrator.rs:2592-2620`; `crates/futo-notes-ffi/src/lib.rs:449-455`; `SyncManager.swift:225-230`; `SyncManager.kt:78-86` |
| F3 | **Edit-vs-delete discards a local edit.** Dirty local edit + peer delete: PUT 409 with `current_blob_key: None` → `UnresolvedConflict` (writes nothing) → pull's immediate-delete removes the file. No conflict copy. Asymmetric with the edit-wins reverse direction (`resolve_delete_conflict`). | `orchestrator.rs:1924-1927,2253` |
| F4 | **Desktop can't distinguish empty/missing/unsafe note reads → deleted-open-note resurrection.** `model::read_note` returns `""` for all failure modes; the PlatformFS contract test asserts `readNote` *throws* for missing (only the in-memory webFS satisfies this); the `catch`-based recovery in syncManager is unreachable on Tauri. Open note in `deletedIds` → `readNote`→`""` → `applyExternalContent("")` blanks the editor with the session still bound to the deleted id → next keystroke re-creates the file. | `crates/futo-notes-model/src/crud.rs:408-416`; `src/lib/platform/platformFS.contract.test.ts:54`; `src/lib/syncManager.svelte.ts:488-536` |
| F5 | **Android has no lifecycle flush for the 400 ms save debounce.** `onStop` only pauses live sync; flush happens only on composition disposal. iOS flushes at `.inactive` (the F8 jetsam guard); Android never got the sibling fix. Process death while backgrounded loses the newest edit. | `MainActivity.kt:118-126`; `NoteEditorScreen.kt:170-185`; contrast `FutoNotesApp.swift:65-75` |
| F6 | **Desktop stores the E2EE password in plaintext inside the vault.** `e2eePassword` lives in `.app-state.json` under the *notes root*. FUTO sync skips dotfiles, but any vault backup / Syncthing / Dropbox / git-init leaks the vault password. iOS uses Keychain, Android uses Keystore — desktop is the outlier. | `src/lib/appState.ts:40-45`; `tauri.ts` `safeAppdataPath(root,…)`; `Keychain.swift:4-15`; `SecureStore.kt:14-28` |
| F7 | **Sync classifies blob-vs-note with a different image set than everything else.** Orchestrator uses `invariants::is_image_filename` (13 dotted exts incl. `.tiff/.tif/.heif`, `ends_with` semantics) at ~15 decision sites; the conformance-locked canonical set is 10 (`model/image.rs` ↔ `packages/shared/sync.ts`). 8 total copies of the concept; `tauri.ts:466` picker filter is a disagreeing 6-entry subset. | `crates/futo-notes-core/src/invariants.rs:43-51`; `orchestrator.rs:40`; `crates/futo-notes-model/src/image.rs:5` |
| F8 | **Incoming sync paths validated against a weaker boundary than CRUD.** `safe_relative_sync_path` blocks traversal but none of `ensure_safe_note_id`'s rules (forbidden chars, Windows reserved names, depth, trailing dot/space). A buggy/older peer client can sync down filenames local CRUD would refuse. | `orchestrator.rs:247-266` vs `futo-notes-core/src/files.rs:158+` |
| F9 | **Concurrent-move dedup keys on (content-hash, basename), not object identity** — two distinct same-basename same-content notes + a same-content delete in one cycle can delete a real note. | `orchestrator.rs:2876`; memory finding #3 |
| F10 | **Desktop trash path is dead code; every note delete is a hard delete.** `deleteNoteToTrash`/`notes_delete_to_trash` fully implemented, zero UI callers; contradicts `types.ts:88`. No recovery affordance anywhere for a wrong delete. | `notes.svelte.ts:499`; `tauri.ts:497`; `notes.rs:316-355` |

### Tier 2 — recurring bug classes

| # | Finding | Evidence |
|---|---|---|
| F11 | **Bridge version handshake specified but enforced by no one.** Neither host reads `ready.version`; a stale `editor.html` vs newer binary (M9 class) degrades to silent no-ops. | `bridge.ts:20-28,48`; `EditorWebView.swift` `ready` handler; `EditorWebView.kt` `ready` handler |
| F12 | **Editor-embed platform gates (residue of the removed `isMobile` flag).** The flag itself was deleted in `7b06433` (good — root cause removed). Remaining: `slashMenu` wired unconditionally (spec says *(desktop)*, so it's live-but-undocumented on native), and mount auto-focus intentionally unconditional pending on-device QA (recorded gap nav.md:40). | `MarkdownEditor.svelte:830` (slashMenu), `:980-996` (auto-focus) at `33d6375` |
| F13 | **Native search fallback misses body text** (title/preview/tags substring vs desktop's full-body MiniSearch); iOS `engineFailed` latches with no retry until relaunch. Undocumented in search.md. | `SearchScreen.kt:96-104`; `NoteListView.swift:29-33`; `SearchService.swift:15-16,38-44` |
| F14 | **Three independent vault walkers** (model `collect_md_files`, sync `list_notes_with_meta`, Tauri `fs_list_notes_with_meta_impl`) each define "what files exist" with their own hidden-skip/depth/symlink policy. | `crud.rs:352`; `orchestrator.rs:166`; `core.rs:246` |
| F15 | **Desktop title-rename is write-then-delete (two IPCs), not the atomic Rust rename**; uniqueness resolved by a TS loop; bypasses Rust case-only/NFC rename machinery. `notes_rename` is used only for drag-drop moves. | `fileSystem.ts:47-59,61-74`; `tauri.ts:494`; `crud.rs:534`; `files.rs:380-420` |
| F16 | **Rename↔relink is a distributed per-call-site invariant** — desktop full-vault TS rewrite, iOS coupled in the vault actor, Android sequenced from UI code. Three orchestrations of one invariant; forgetting relink at a new call site is undetectable. | `notes.svelte.ts:345`; `NotesStore.swift:59`; `NotesStore.kt:205` |

### Tier 3 — N-copy drift (unlocked or unevenly locked)

| # | Concept | Copies / lock state |
|---|---|---|
| F17 | Sort tiebreaker **disagrees today**: TS `localeCompare` vs byte/scalar compare in Rust/Swift/Kotlin | `notes.svelte.ts:66`; `crud.rs:307`; `NotesStore.swift:234`; `NotesStore.kt:38` — no lock |
| F18 | Native shells hand-copy rule constants the FFI doesn't export: forbidden-title chars (iOS `.controlCharacters` vs Android `\x00-\x1F\x7F` — micro-divergence), `MAX_TITLE_LENGTH=200`, `Untitled(-N)` regex | `NoteEditorView.swift:482-492`; `NoteEditorScreen.kt:85-96` |
| F19 | `validateServerUrl` ×3 agree today; only TS is fixture-driven; Kotlin mirrors 3/9 cases; Swift has **no test target at all** | `syncServiceE2ee.ts:171`; `SyncManager.swift:81`; `SyncManager.kt:300`; `tests/conformance/server-url.json` |
| F20 | ID collision loop (`-2,-3…`) duplicated TS/Rust, behaviorally aligned, not in the conformance corpus | `fileSystem.ts:47`; `files.rs:484` |
| F21 | Watcher-suppression 5 s window: 2 Rust constants + bare literals in TS | `sync.rs:28`; `core.rs:40`; `writeSuppression.ts` |
| F22 | `SyncSummary`/`SyncFailure`: Rust projections compiler-checked; **TS interface hand-maintained**, nothing type-checks it | `syncServiceE2ee.ts:19` vs `sync.rs:85` vs `ffi/lib.rs:372` |
| F23 | pathSafety TS↔Rust accept/reject boundary differs on `.`/empty components (no traversal escape; security-relevant pair, explicitly unlocked) | `pathSafety.ts:108`; `files.rs` `safe_appdata_path` |

### Tier 4 — dead code, doc drift, unenforced guards

| # | Finding | Evidence |
|---|---|---|
| F24 | 5 registered-but-unreachable Tauri commands: `notes_create`, `notes_move`, `notes_scan_folders`, `fs_move_note`, `fs_delete_folder` (note: F15/L1-2 *wires* `notes_create`/`notes_rename` instead of deleting them) | `lib.rs:172-196` |
| F25 | Dormant full TS crypto twin (`e2eeCrypto.ts`, zero runtime importers — runtime crypto is Rust-only); no cross-language golden vector if it's ever revived | `src/lib/e2eeCrypto.ts`; `core/e2ee.rs` |
| F26 | `futo_notes_core::search` module dead (SPLADE remnant, nondeterministic `rrf_fuse`), still advertised in AGENTS.md §3 | `core/src/lib.rs:6` |
| F27 | `packages/shared` auth types (9) have zero consumers incl. the external server; `IMAGE_EXTENSIONS` is the package's only live export | `packages/shared/src/sync.ts:26-72` |
| F28 | Dead: `VirtualList.svelte`; `getFileSystem()`/`getNativeCapabilities()`/`ensureNotesFolder()`; ~10 unconsumed `rules.ts` re-exports | `platform/index.ts:73-84` |
| F29 | **`lint:platform` doesn't enforce what AGENTS.md claims** — it only greps for removed Electron/Capacitor strings; cannot catch new `invoke()`/`@tauri-apps` use in components | `package.json:26` vs AGENTS.md §4.5 |
| F30 | Doc-vs-code contradictions: `types.ts:88` trash claim; "notes.rs mirrors FFI 1:1" (command set yes, desktop usage no); RRF claim; `editor.md:212` slash-menu platform tag; stale `src/lib/searchEngine.ts` paths in apps/tauri/AGENTS.md; Rust rule files citing `packages/shared` as TS source; `sync.md:418-424` framing masks the F1 asymmetry; `appState.ts:2` "app data directory" is actually the notes root | various, all verified |
| F31 | Undocumented invariants living only in code comments: disconnect delete-ordering (`state.rs:323-331`), suppression-before-write + one-shot `consume_suppression` (`notes.rs:15-23`, `core.rs:105`), case/NFC rename semantics + `nfc().to_lowercase()` collision key (`files.rs:380-420`, `core/sync.rs:8-19`), native editors' `loaded` guard, `hasOpenDraftChanges` sync-read assumption | cited inline |

### Cross-cutting platform divergences (recorded for spec work)

Save cadence: desktop body 500 ms / title **10 s** vs native 400 ms / 500 ms.
Create semantics: desktop deferred (nothing on disk until first save) vs native
eager (empty Untitled file, synced within ~1 s — abandoned quick-captures briefly
upload then tombstone). Sync freshness: desktop 15 s/120 s TS poll + SSE vs native
SSE + 45 s safety poll only. None are spec-recorded as divergences.

---

## 1.5 PKT-0 re-baseline — AUTHORITATIVE citations (verified @ `e2bac3b`, 2026-07-10)

| # | Classification | Current citation | What changed / remains |
|---|---|---|---|
| F1 | VALID | `orchestrator.rs:3085` `reconcile_empty_map`, filter `!o.deleted` at `:3100-3103` | No tombstone branch. Ancestry (`:3108-3132`) consulted only for live objects — deletes filtered out before ancestry is reached. |
| F2 | VALID | `orchestrator.rs:2592-2620` (`MergedClean`, id lists at `:2618-2619`); `ffi/src/lib.rs:372-457` (`From` at `:449` still drops id lists); `SyncManager.swift:225-230`, `SyncManager.kt:78-87` (gates on `downloaded>0\|\|deleted>0`) | Byte-for-byte same bug. Desktop immune. |
| F3 | VALID | `orchestrator.rs:1911-1927` (`UnresolvedConflict` at `:1926`); `:2253-2262` (edit-wins side) | Asymmetry intact; local edit lost with no conflict copy. |
| F4 | VALID | `crud.rs:410-415`; `platformFS.contract.test.ts:54`; `tauri.ts:262-267`; `syncManager.svelte.ts:490-537` | Tauri `readNote` never throws; catch-recovery (`:520-536`) unreachable on Tauri. |
| F5 | VALID | `MainActivity.kt:124-127` (`onStop` only pauses live sync; no `onPause`); `NoteEditorScreen.kt:170-185` (flush only on dispose); contrast `FutoNotesApp.swift:65-86` (flushes at `.inactive` AND `.background`) | Unchanged. |
| F6 | VALID | `appState.ts:39-45`; `tauri.ts:311-333` (appdata under notes root); `vault_location.rs` has NO appdata logic; `Keychain.swift`, `SecureStore.kt` unchanged | Plaintext password still in vault root. |
| F7 | VALID | `invariants.rs:43-51` (13-ext); `orchestrator.rs:40` import; `model/image.rs:5` (10-ext); picker subset drifted to `tauri.ts:459` | 8 copies still exist. |
| F8 | VALID | `orchestrator.rs:247-266` `safe_relative_sync_path` vs `files.rs:182` `ensure_safe_note_id` | Unchanged. |
| F9 | VALID | `orchestrator.rs:2876-2907` `pick_duplicate_move_losers` (hash + `filename_basename`, `:2882-2892`) | No object-id disambiguation. |
| F10 | PARTIALLY_ADDRESSED | NEW `system_trash.rs` (real `trash`-crate recoverable delete, tested) wired for FOLDER delete (`folder_commands.rs:97`) and available to `note_commands.rs:375` `notes_delete_to_trash_impl` — but `notes.svelte.ts:499-500` still hard-deletes notes; zero UI callers of `deleteNoteToTrash` | Folder delete improved by reorg; NOTE delete still 100% hard-delete. Decision §8.1 applies to notes only. |
| F11 | VALID | `bridge.ts:48,126-130`; `EditorWebView.swift:374-379`, `EditorWebView.kt:246-248` — neither reads `version` (grep: zero hits) | Unchanged. |
| F12 | PARTIALLY_ADDRESSED | Slash-menu STILL live on native: `MarkdownEditor.svelte:863-864` (`slashMenu` unconditional; only `selectionToolbar` gated), mounted by embed (`editor-embed/main.ts:18,143`); spec still tags `_(desktop)_` (`editor.md:253-254`). Auto-focus FIXED by `8cfed4a` (today): gated `!nativeShell` at `MarkdownEditor.svelte:1035`, pending-QA gap at `nav.md:40-47` | PKT-9 scope: slash-menu decision only; auto-focus needs on-device QA then gap closure. |
| F13 | PARTIALLY_ADDRESSED | Code unchanged (`SearchScreen.kt:96-104`; `NoteListView.swift:29-33`; `SearchService.swift:15-16,38-44` latch); search.md now documents the fallback pattern but NOT weaker-fields-than-desktop nor the no-retry latch | Doc partially caught up; two specifics still missing. |
| F14 | MOVED | `crud.rs:352`; `orchestrator.rs:166`; third walker now `legacy_filesystem_commands.rs:23-71` | Still three walkers; identical logic relocated. |
| F15 | VALID | `fileSystem.ts:47-59,61-74`; `tauri.ts:482-488` `moveNote`→`notes_rename` is the ONLY caller of atomic rename; title path still TS write+delete (`notes.svelte.ts:299-315`) | Unchanged. |
| F16 | VALID | `notes.svelte.ts:345`; `NotesStore.swift:57-66` (coupled); `NotesStore.kt:205-251` + `NoteEditorScreen.kt:249-252` (sequenced from UI) | Unchanged. |
| F17 | VALID | `notes.svelte.ts:67` (`localeCompare`); `crud.rs:307`; `NotesStore.swift:234-237`; `NotesStore.kt:38` | Unchanged, unlocked. |
| F18 | VALID | `NoteEditorView.swift:478-495`; `NoteEditorScreen.kt:85-96` | Unchanged. |
| F19 | VALID | `syncServiceE2ee.ts:172`; `SyncManager.swift:81`; `SyncManager.kt:300`; iOS confirmed ZERO test target; Kotlin test covers ~4/9 fixture cases | Unchanged. |
| F20 | VALID | `fileSystem.ts:47`; `core/files.rs:484` | Not in conformance corpus. |
| F21 | PARTIALLY_ADDRESSED | Rust side consolidated: single `SUPPRESSION_WINDOW_MS=5_000` + typed one-shot `WatcherSuppression` (`filesystem_watcher.rs:20,24,149,159`, tested `:328+`). TS side still 4 bare literals (`writeSuppression.ts:52,58,64,71`) | Rust half done by reorg; cross-language lock still missing. |
| F22 | MOVED — and WORSE | TS hand-written (`syncServiceE2ee.ts:20,41`); Tauri wire struct now `sync/frontend_contract.rs:77,93` (`From` at `:106`); orchestrator canonical `orchestrator.rs:603,669`; FFI `ffi/lib.rs:372,392,449` | Now THREE Rust struct copies + 1 unchecked TS — one more layer than at audit. Raises L1-1 priority. |
| F23 | VALID | `pathSafety.ts:108` vs `files.rs:228-239` (`Path::components()` normalizes what TS rejects) | Unchanged. |
| F24 | VALID | All 5 still registered in `application.rs:32-70`: `notes_create` (`note_commands.rs:212`), `notes_move` (`:344`), `notes_scan_folders` (`:90`), `fs_move_note` (`legacy_filesystem_commands.rs:171`), `fs_delete_folder` (`:153`); zero TS invoke callers | Unchanged; split across two files now. |
| F25 | VALID | `e2eeCrypto.ts` (test-only importer); `core/e2ee.rs` canonical | Unchanged. |
| F26 | VALID | `core/lib.rs:6`; `search.rs:403`; still advertised root `AGENTS.md:65` + `crates/futo-notes-core/AGENTS.md:13` | Unchanged. |
| F27 | VALID+ | `packages/shared/src/index.ts:5-16`; zero runtime importers of ANYTHING (new: `src/lib/images.ts` and `tauri.ts` hardcode their own image sets instead of importing `IMAGE_EXTENSIONS`) | Package now fully dead at runtime; the new hardcoded sets add to F7's copy count. |
| F28 | VALID | `VirtualList.svelte`; `platform/index.ts:71-84`; 11 unimported `rules.ts` re-exports | Unchanged. |
| F29 | VALID | `package.json:26`; live proof: `TitleBar.svelte:3`, `NotesShell.svelte:413,565,573`, `SettingsScreen.svelte:136,146,158` | Unchanged. |
| F30 | MOSTLY VALID | Trash comment actually `src/lib/platform/types.ts:87-89`; "mirrors FFI 1:1" now `note_commands.rs:6-7` (still wrong: FFI `relink` has no Tauri sibling); slash-menu tag NOT fixed (see F12); stale `src/lib/searchEngine.ts` path still in `apps/tauri/AGENTS.md`; `filename.rs:2`/`tags.rs:2` still cite `packages/shared` (stale; `image.rs:1`'s citation is accurate); `sync.md` "masks asymmetry" claim UNVERIFIABLE against current text (`sync.md:378-390` reads transparent); `appState.ts:2` still misleading | Two sub-items corrected, one unverifiable. |
| F31 | MOVED | `state.rs:323-331` exact; suppress-before-write comment → `note_commands.rs:15-21`; one-shot consume → `WatcherSuppression` (`filesystem_watcher.rs:24,149,159`); `files.rs:380-420` + `core/sync.rs:8-19` exact; `loaded` guards `NoteEditorView.swift:26`, `NoteEditorScreen.kt:135` | All invariants intact; two citations relocated. |

Cross-cutting divergences: all VALID — save cadence (`noteSession.svelte.ts:149,156` vs `NoteEditorScreen.kt:456` / `NoteEditorView.swift:253,274`), create semantics (`NotesStore.kt:178-179` eager vs `noteSession.svelte.ts:402-477` deferred), sync freshness (`live.rs:95` 45 s shared safety poll; desktop extra TS poll `autoSyncV2.ts:16-17`). None spec-recorded.

---

## 2. Layer 0 — Bug fixes (1–2 weeks)

Rules of engagement: AGENTS.md §7.9 — regression test written first and observed
failing; root cause named; siblings grepped (M17); layer verification chain run.
Sync fixes (F1/F2/F3/F9) additionally require `/sync-adversarial` + a
`tests/cross-platform-sync.mjs` scenario (§7.5) and touch CRITICAL guards — they
are intent-level changes; confirm the desired semantics before implementing.

| Fix | Direction | Guard test to add |
|---|---|---|
| F1 reconcile resurrection | Add a tombstone branch to `reconcile_empty_map`: delete the local file when it still matches the ancestry hash (ancestry already records objectId + lastSyncedHash); park a conflict copy when it doesn't. | cross-platform scenario "peer deletes while device disconnected"; orchestrator unit tests |
| F2 MergedClean blind spot | Core-computed signal, not shell inference: add `localWritesApplied: u32` (or `needsReload: bool`) to the orchestrator summary, propagate through FFI; shells gate reload on it. Also fixes the class for ConflictCopy outcomes. | Kotlin JVM test on the gate; scenario asserting native list reflects merged content |
| F3 edit-vs-delete | On PUT-409-with-tombstone, preserve the local edit: re-POST as fresh object or park a conflict copy; never let immediate-delete win over a dirty file. | orchestrator unit + cross-platform scenario |
| F4 read ambiguity | Decide the contract explicitly (recommended: keep `""`-for-missing at the model layer for scan-time tolerance, but expose existence to callers): syncManager's deleted-open-note path must branch on `summary.deletedIds` → close/clear session (toast), not adopt `""`. Fix `webFS.readNote` to match production semantics; fix the contract test. | contract test parity case; Playwright spec: peer-delete of open note closes the editor |
| F5 Android flush | Flush pending editor save in `onStop` (mirror iOS `.inactive` flush). | JVM test on the flush seam; manual QA per §7.7 |
| F6 password at rest | Move desktop `e2eePassword` out of `.app-state.json` into the OS keyring (`keyring` crate — Secret Service/Keychain/Credential Manager); one-time migration that scrubs the JSON field; keep "Forget password" semantics. | unit test on migration; grep `.app-state.json` fixtures |
| F7 image-set unification | Make `invariants.rs` delegate to `model::is_image_filename` (or move the canonical fn to core and re-export); fix `tauri.ts:466` picker to derive from the canonical set. Decide `.tiff/.heif` policy explicitly (add to canonical set everywhere, or drop from sync) — **document the migration note for vaults already holding synced .tiff blobs.** | conformance fixture asserts the single set; dep-guard-style grep (Layer 3) |
| F8 sync path validation | `safe_relative_sync_path` applies `ensure_safe_note_id` component rules (minus extension rule differences). Note: peers on older clients may hold now-invalid names — downloads of such names should conflict-park, not error the cycle. | adversarial filename cases in orchestrator tests |
| F9 move-dedup identity | Key `pick_duplicate_move_losers` on object identity, not (hash, basename). | orchestrator unit test with two distinct same-basename empty notes |
| F10 trash affordance | Product decision needed: either wire `deleteNoteToTrash` into the UI (desktop) + add undo, or delete the dead path and update `types.ts:88`. Don't leave the lie. | spec line + whichever test matches the decision |

Also in this pass (cheap, no product decisions): F30 doc corrections; F12 slash-menu
decision (gate on `nativeShell` or spec-record it as native-supported); F13 iOS
`engineFailed` retry.

---

## 3. Layer 1 — Structural single-source (2–3 weeks)

Delete duplicates rather than lock them. Priority order:

### L1-1. One DTO definition, generated bindings everywhere (F22, F2-class)
Adopt **specta + tauri-specta** so Tauri command inputs/outputs generate TS types
from the same Rust structs. Collapse `notes.rs::NoteMeta` / `ffi::NoteMetadata` /
`types.ts::NotePreviewMeta` into one definition; same for `SyncSummary`/`SyncFailure`.
Swift/Kotlin are already generated (UniFFI); TS is the missing leg. Definition of
done: no hand-written TS interface mirrors a Rust struct; a field added in Rust
reaches all three languages or fails to build. Check in generated TS (like
`ToolbarSpec.swift`) with a `--check` staleness gate.

### L1-2. Complete verbs in the domain (F15, F16, F20, F24)
- Desktop create → `notes_create`; desktop title-rename → `notes_rename`
  (both already registered; currently dead). Delete the TS `getUniqueNoteId`
  loop and the write+delete rename in `fileSystem.ts`.
- Move relink *inside* `model::rename_note` (returning changed-note ids so
  the TS cache and native lists can update incrementally). Kills the
  per-call-site rename→relink invariant on all three platforms.
- Then prune the remaining genuinely-dead commands (`notes_scan_folders`,
  `fs_move_note`, `fs_delete_folder`) — registration + `_impl` together.
- New AGENTS.md §4 rule: **"if a workflow is two domain calls in sequence,
  the workflow belongs in the domain."**
- Watch M5: `notes_create`'s collision probe runs in `spawn_blocking`; confirm
  no editor-latency regression vs the optimistic TS path (perf spot-check).

### L1-3. Constants and predicates through FFI; delete native copies (F18, F7)
Export from `futo-notes-ffi`: `MAX_TITLE_LENGTH`, forbidden-char predicate /
strip helper, `is_placeholder_title`, `is_image_filename` + `IMAGE_EXTENSIONS`.
Delete the Swift/Kotlin hand copies. Standing policy in AGENTS.md: "need a rule
or constant in Swift/Kotlin → export it from the FFI (20-minute change); hand
copies are banned."

### L1-4. iOS test target (F19 prerequisite; MODERNIZATION_PLAN workstream D)
`FutoNotesNativeTests` (Swift Testing), wired into `just check`-adjacent local
gates and CI. First contents: `validateServerURL` against
`tests/conformance/server-url.json`; bridge-message coverage (see L1-6). Until
this exists, nothing on the Swift side can be locked.

### L1-5. Fixture-lock what must stay multi-copy (F17, F19, F23, F21)
- Sort comparator: shared test vectors (mixed case, non-ASCII, equal-mtime)
  asserted by vitest, cargo test, JVM test, Swift test. Fix the TS
  `localeCompare` to code-unit compare while at it (that's the drift).
- pathSafety pair: extend the conformance corpus with appdata/note-path
  accept/reject cases; align TS/Rust on `.`/empty-component handling.
- Kotlin `validateServerUrl` test reads the full JSON (not a 3-case mirror).
- Name the suppression-TTL literals in `writeSuppression.ts`; add the window
  to the drift registry (Layer 3).

### L1-6. Seam contracts made executable (F4, F11)
- PlatformFS: contract suite runs the same cases against `webFS` and against
  production semantics (a thin harness over the Rust `_impl`s or documented
  parity cases generated from Rust behavior). `webFS` must match Rust.
- Bridge: hosts assert `ready.version === BRIDGE_VERSION` (refuse + surface
  on mismatch — M9 becomes loud). Export the outbound-message type list as
  JSON from `packages/editor`; a Kotlin JVM test and a Swift test assert
  their handlers cover every type (intentional omissions —
  `pasteClipboardImage` on Android — listed explicitly in the fixture).
- Decision-fields principle recorded in AGENTS.md: shells render core-computed
  decisions (`failureMessage` precedent, `needsReload` from F2); shells never
  re-derive semantics from counts.

---

## 4. Layer 2 — The automatic bug-catching machine

### L2-1. Sync simulation testing (flagship; covers F1/F3/F9 class permanently)
- Trait out the HTTP client in `futo-notes-sync` (`client.rs`) behind a
  `BlobServer` trait; in-memory fake implementing the server API incl.
  tombstones, 409s, 413s.
- Deterministic multi-client simulator: N clients × randomized schedules of
  {edit, delete, rename, move, connect, disconnect, crash-mid-push,
  crash-mid-checkpoint}, seeded RNG (proptest).
- Invariants checked after every converged schedule:
  1. a tombstoned note never reappears unless some client edited it;
  2. no locally-edited content is ever lost without a conflict copy;
  3. converged fleet ⇒ byte-identical vaults;
  4. object count on server is bounded (no combinatorial copies — regression
     guard for the 2026-06 blowup).
- Fast seeds (~seconds) in `just check`; long randomized runs nightly on the
  fleet; failures shrink to a minimal schedule and auto-file an issue.
- F1/F3/F9 fixes land WITH this harness reproducing them (they violate
  invariants 1–2), so the harness is validated against known bugs.

### L2-2. On-device editor conformance (the missed-Android-cursor class)
The `markdown-spec/cases/**` corpus already encodes cursor/decoration
expectations but runs only headless — WebView tap→caret bugs are invisible.
Build a runner that loads the *real* embed (`editor.html`) on a real
emulator/simulator and drives the same YAML corpus with **synthetic native
touch input** (Android: CDP `Input.dispatchTouchEvent` via `just cdp-forward`;
iOS: `idb`/simctl taps), asserting caret position and decorations back through
`window.FutoEditor`/bridge state. Reuses: existing corpus, `just qa-claim`
device pool, CDP plumbing. Nightly matrix: {Android emulator, iOS simulator} ×
corpus; failures screenshot + auto-file.

### L2-3. Nightly fleet + agentic QA (turn prompts into cron)
On the `../manifest-inventory` fleet, scheduled nightly:
1. long-run sync simulation (L2-1);
2. device editor conformance (L2-2);
3. `/verify-specs` full pass (all surfaces × platforms + sync mesh);
4. `/sync-adversarial` + factory/Obsidian visual oracle on editor-touching days;
5. one morning triage report (Zulip) + auto-filed GitLab issues for FAILs,
   deduped against open issues.
Infra asks: fleet time for the matrix; a macOS node for iOS legs (simulators
require macOS); nightly token budget (start modest, tune against yield —
track finds-per-night).

### L2-4. Cheap permanent gates in `just check` / MR pipeline (≤1 h each)
- **Command reachability**: every `generate_handler!` entry appears as an
  `invoke('…')` string under `src/` (allowlist for intentional exceptions).
  Kills F24 recurrence and "wired on one side only."
- **Real platform lint** (replaces F29's fiction): no `invoke(` / `@tauri-apps`
  imports outside `src/lib/platform/`, sanctioned shims, and a checked-in
  allowlist for OS-glue components.
- **Constants conformance**: one `constants.json` generated from Rust, asserted
  by TS/Kotlin/Swift tests (image set, max title length, suppression TTLs,
  poll/debounce values worth pinning).
- **Bridge coverage check** (from L1-6).
- Every new gate lands in `release:gate.needs` same-commit (M14).

---

## 5. Layer 3 — Anti-regression ratchets (so this doesn't recur in 3 months)

Principle: every anti-duplication rule is either structurally impossible
(codegen/deletion) or CI-red (ratchet). Prose is only for what can't be checked.

### R1. Drift registry — AGENTS.md §12 as code, deny-by-default
`drift-registry.json` (checked in): every *permitted* duplicate enumerated —
concept, each copy's location (file + match pattern), and the lock that binds
them. `scripts/drift-check.mjs` in `just check` enforces:
- every registered copy exists where claimed (stale registry fails);
- every registered lock exists and is wired into CI;
- **new unregistered occurrences of registered patterns fail** (a fresh
  image-extension array, a new `Untitled(-\d+)?` regex, a new sort comparator,
  a hand-typed `SyncSummary`-shaped interface).
Start with ~12 entries (the Tier-1/3 concepts that actually burned us), not 40.
Registration friction is the feature: adding a copy forces the conversation at
MR time.

### R2. Ratchet counters for the fuzzy stuff
Checked-in `debt-ratchet.json` with current counts: direct `@tauri-apps` imports
in components, `invoke(` outside shims, spec gaps count, unlocked-registry-entry
count. CI fails if any count **increases**; decreasing requires updating the file.
Grandfathers the backlog; makes new instances impossible; number only goes down.

### R3. Paved roads (the actual prevention; ratchets only catch failures of it)
Copies get written when the canonical path is more expensive than copying at the
moment of need. Keep these cheap and documented in AGENTS.md:
- FFI export on demand (L1-3 policy) — 20 minutes, not a debate;
- generated types are the default (L1-1) — hand mirrors are more work;
- one-command fixture addition (`generate.mjs` property preserved for every
  new corpus);
- iOS test target exists (L1-4) so Swift is lockable at all.

### R4. Incident → executable check, every time
Standard closeout step for every bugfix (add to §7.9 checklist): alongside the
regression test, answer "which gate would have made this *class* impossible?"
and add it. F2 → reachability/pair-coverage; F4 → contract-vs-production rule;
F12 class → platform-gate tripwire. The check suite becomes the executable
version of M1–M23 and survives context loss.

### R5. Monthly scheduled drift audit
The 2026-07-10 audit rubric (8 categories: entry points, competing impls,
pass-throughs, dependency direction, undocumented invariants, stale paths,
platform divergence, unverifiable claims), run monthly on the fleet, **diffed
against the previous report** — only *new* seams/copies surface. Confirmed
findings graduate into R1/R2 or L2-4 gates. This is the safety net for classes
no tripwire encodes yet; its job is to keep shrinking.

---

## 6. Explicit non-goals (best-simple-system discipline)

- No universal IDL/codegen framework — specta + UniFFI exist and compose.
- No desktop-on-UniFFI rewrite — the Tauri command layer is thin and fine once
  its types are generated.
- No UX unification of deferred-vs-eager create — product choice, not drift;
  unify the verb, keep the flows (but spec-record the divergence).
- No attempt to lock all N-copy items — delete what FFI absorbs, fixture-lock
  the security-relevant remainder, explicitly accept the documented 3-line
  notes-root triplet (M3 CRITICAL guard) and the per-keystroke TS rules
  (existing sanctioned exception).
- No ratcheting of concepts that haven't burned us yet.

---

## 7. Sequencing

| Phase | Work | Exit criterion |
|---|---|---|
| **P0** (wk 1–2) | Layer 0 fixes F1–F10 (+F12/F13/F30 cheap items); L2-4 gates; R2 ratchet file | Tier-1 findings closed with failing-first tests; gates green in `just check` + MR pipeline + `release:gate.needs` |
| **P1** (wk 3–4) | L1-1 specta; L1-2 complete verbs; L1-3 FFI exports; L1-4 iOS test target; L1-5 fixtures; L1-6 seam contracts; R1 registry | zero hand-typed Rust-mirror TS interfaces; TS unique-id loop + write/delete rename deleted; registry green |
| **P2** (wk 5+) | L2-1 sync simulator (reproduces F1/F3/F9 first); L2-2 device corpus runner; L2-3 nightly fleet + R5 monthly audit | simulator red on pre-fix commits / green on post-fix; first nightly report delivered |

Success metric: the next audit-shaped pass finds its findings **in CI failure
history**, not in the code. Secondary: R2 counters strictly decreasing;
registry size stable or shrinking after P1.

## 8. Open decisions (need Justin)

1. F10: wire trash+undo UI, or delete the dead trash path? (product) — note
   `system_trash.rs` on `refactor-desktop-rust` may change the premise; PKT-0 checks.
2. F7: are `.tiff/.tif/.heif` supported images (add everywhere) or not (remove
   from sync)? Migration note for vaults holding already-synced `.tiff` blobs.
3. F4: is `""`-for-missing the intended `read_note` contract at the model
   layer? (recommended yes + explicit existence handling in callers)
4. Native eager-create sync of empty placeholders: acceptable, or debounce
   first push until first content write? (cosmetic, amplifies F9)
5. Desktop 10 s title debounce vs native 0.5 s: intentional? Spec-record either way.
6. Fleet/budget: approve macOS node + nightly token budget for L2-3.
7. F12 slash-menu on native: it is live there today (spec says desktop-only).
   Gate it off to match spec, or keep it and spec-record it as supported?
   (Its tap/touch behavior on native is unverified — needs on-device QA
   before "keep" is a safe answer.)

---

## 9. Decision log

| Date | Decision |
|---|---|
| 2026-07-10 | Justin approved execution start. Model-role split approved: Fable orchestrates/adjudicates; Opus executes data-safety fixes; Sonnet executes mechanical packets + QA legs; Codex = mandatory `/slow-review` on Tier-1 MRs + `/codex:rescue` on two-strikes + optional executor for self-contained scaffolds. |
| 2026-07-10 | This doc is the living source of truth; sessions are disposable. Docs branch `docs/architecture-hardening-plan` (rebased onto main @ `eac8dde`) carries only this file's history. |
| 2026-07-10 | **Justin decisions (AskUserQuestion):** D1 — PKT-1 full fix set approved; iOS adopts FIXED semantics in PKT-10 (no bug parity). D2 — PKT-2 sync-intent SIGNED OFF, all three semantic changes (reconcile deletes tombstoned local files matching ancestry hash w/ conflict-park for diverged; edit-vs-delete preserves edit via conflict copy; move-dedup keys on object identity). D3 — §8.1: wire desktop note-delete through OS trash (→ PKT-11); mobile stays hard-delete. D4 — §8.2: unify image set on the 10-set; sync stops classifying tiff/tif/heif; pull must ignore (never tombstone) legacy .tiff blobs (→ PKT-6). |
| 2026-07-13 | **Justin decisions (AskUserQuestion):** macOS host = his own MacBook Pro via Tailscale (100.101.132.29, justins-macbook-pro) — Remote Login toggle pending, then PKT-10/L1-4 dispatch. **PKT-15 DEFERRED** (chose defer over idempotency-key design or client-durable-intent; residual crash-window duplicate-mint risk accepted, worst amplifiers already gone via !62/!72). |
| 2026-07-10 | Orchestrator delegated calls (Justin: "help me make all the key decisions", accepted): §8.3 keep `""`-for-missing + explicit existence signals (PKT-4 basis); §8.4 accept eager-create, spec-record; §8.5 keep both title debounces, spec-record, revisit after L1-2; §8.7 gate slash-menu off on native; §8.6 proceed with Mac-node + nightly-budget ask. Pushing/merging remains Justin's. |
| 2026-07-10 | Codex reviews CAN be model-fired via the companion script (`codex-companion.mjs review/adversarial-review --base <ref> --scope branch`, cwd = target worktree, Bash background) — the slash commands are user-only but Justin explicitly authorized direct invocation. Update §10 practice: orchestrator fires all three reviewers itself. |
| 2026-07-11 | **Orchestrator delegated call (PKT-4/W3): wikilink create-on-missing is DEFERRED (created on first edit/save), not eager.** editor.md:158-163's eager claim was already false on shipped desktop (tauri readNote never threw → the loadNote catch was dead); PKT-4 aligns web with desktop and corrects the spec. Dead catch deleted rather than revived. |
| 2026-07-12 | **Justin: "once they turn green, everything can merge"** — standing merge authorization for the open gate-closed MRs (!61/!63/!64/!65/!66) as their pipelines green. Orchestrator merges via API with squash=false (preserves per-concern commits per AGENTS.md §5 and avoids the squash-cascade rebase problem that hit !58/!64). Order: !61 → !63; others independent. !64 was rebased --onto main past squashed-!62 (clean, 155 tests re-verified) and force-pushed. |
| 2026-07-11 | Reviewer-calibration note: Codex adversarial High on PKT-4 ("armed save pipeline resurrects on dirty draft") adjudicated NOT-A-BUG — refuted at code level (atomic !hasOpenDraftChanges() guard; keep-draft = F3 edit-wins by design). First Codex High overturned in this effort; PKT-2 history shows the reverse case too (my round-2 call overturned by Codex) — the cross-model gate is earning its keep in both directions. |

---

## 10. Execution playbook (READ FIRST when resuming)

### Resume protocol (fresh session)
1. `cd ~/Developer/futo-notes-arch-hardening` (worktree of branch
   `docs/architecture-hardening-plan`). If missing:
   `git worktree add ../futo-notes-arch-hardening docs/architecture-hardening-plan`
   from the main checkout.
2. Read this document fully. The packet table (§11) is the work queue; the
   findings tables (§1) are the evidence base.
3. Check where integration is happening: `git log --oneline main -3` and
   `git branch -a | grep refactor` in `~/Developer/futo-notes`. If
   `refactor-desktop-rust` has merged to main, integration target = main.
4. Before touching any finding, re-verify its citation against the current
   integration target (things move fast here; see Baseline warning).
5. Pick up the first packet whose status is READY (respect `blocked-by`).
   Update its status to IN_PROGRESS, commit this doc, then execute.
6. On packet completion/failure: update §11 (status, branch, outcome notes),
   append to §9 if a decision was made, commit this doc.

### Operating model
- **Orchestrator (Fable, high/xhigh effort):** decomposes packets, briefs
  agents, adjudicates results, owns merge recommendations on Tier-1 /
  CRITICAL-guard diffs, escalates §8 decisions to Justin. Writes production
  code only for trivial glue. Reserve Fable review for Tier-1; Sonnet
  self-verify + Codex review carry mechanical packets.
- **Opus fixer agents** (Agent tool, `model: "opus"`, or `/bugfix-pipeline`
  with per-bug worktree `cwd`): the data-safety fixes (F1–F9). Test-first per
  AGENTS.md §7.9 — regression test observed failing before the fix.
- **Sonnet agents** (`model: "sonnet"`): mechanical packets — re-baselines,
  gates, ratchet scripts, doc fixes, fixture wiring, specta plumbing after
  design is fixed; `app-qa`/`/verify-specs` legs.
- **Codex** (plugin): (a) `/slow-review` is MANDATORY before merging any
  Tier-1 fix (F1–F9) — it triple-reviews (Claude + codex review + codex
  adversarial) and dedupes; (b) `/codex:rescue` when the same fix approach
  fails twice (AGENTS.md two-strikes rule); (c) optional executor for
  self-contained scaffolds (e.g. L2-1 `BlobServer` trait-out). Run
  `/codex:setup` once per session before first Codex use.
  **(d) EVERY MR gets at least one plain Codex review before merge — no
  exceptions for mechanical/docs packets (Justin, 2026-07-12; !58/!59/!61/!63
  initially shipped on orchestrator adjudication alone — !61/!63 backfilled,
  !59 retro-reviewed post-merge).**
- **Rationale (empirical, from the originating audit):** same-model fan-out
  missed 4 seam bugs that Codex caught — cross-model diversity goes where
  judgment is (review/diagnosis), harness-integrated Claude models go where
  tools are (execution, device QA).

### Host constraints
- This effort currently runs on Justin's Linux box: **no Xcode**, so any
  packet whose verification needs `just build-ios-native` / a simulator
  (F13, F19's iOS test target, iOS halves of QA) is BLOCKED(needs-macOS)
  until a Mac host (local or fleet) is in the loop. Android + desktop +
  Rust verify fine here.
- Integration target is **main** again as of `e730aa8` (refactor-desktop-rust
  merged 2026-07-10) + follow-ups (`618c67a`, incl. a mobile-era cleanup that
  changed the justfile's build-android-native). Base new packets on main.
  PKT-1/PKT-9 branches are based on `e2bac3b` (pre-merge refactor state,
  contained in main's history) — expect small conflicts at merge time with
  the post-merge cleanup commits.

### Branch / worktree policy
- Docs branch = tracking only. Never put code on it.
- Each code packet: own branch off the integration target
  (`fix/<finding>` / `feat/<packet>`), own worktree for parallel work
  (`git worktree add`; `just qa-clone-target <dest>` for a warm cargo build).
  MRs per repo convention (root AGENTS.md §5 git/process).
- Packets touching the same files (F1/F3/F9 all in `orchestrator.rs`)
  serialize in ONE agent chain, one branch.
- Sync-behavior packets additionally require `/sync-adversarial` + a
  `tests/cross-platform-sync.mjs` scenario (AGENTS.md §7.5) and Justin's
  intent sign-off (§11 of root AGENTS.md — they change CRITICAL-guarded
  semantics).

### Merge gate (per packet)
1. Layer verification chain green (AGENTS.md §7, per deliverable type).
2. Tier-1 fixes: `/slow-review` clean or findings adjudicated by orchestrator.
3. Orchestrator adjudication recorded in §11 outcome notes.
4. Justin merges (or explicitly delegates merging).

---

## 11. Packet table (LIVING — the work queue)

Statuses: READY / IN_PROGRESS / BLOCKED(reason) / REVIEW / DONE / FAILED(notes).

| Pkt | Scope | Executor | Status | Branch | Outcome notes |
|---|---|---|---|---|---|
| PKT-0 | Re-baseline every F1–F31 citation against `refactor-desktop-rust`; classify; update doc | Sonnet (read-only) | DONE | (docs branch) | 2026-07-10 @ `e2bac3b` → §1.5. F1–F9 all live; F12 split (auto-focus fixed by 8cfed4a, slash-menu not); F10/F21 partially helped by reorg; F22 worse (3 Rust copies); F27 stronger (packages/shared fully dead; images.ts/tauri.ts grew own image sets) |
| PKT-1 | **Pilot**: F5 Android lifecycle flush — full pipeline shakedown | Opus | **DONE — MERGE-READY (awaiting Justin)**. Full gate history: fixer `7c9a735` (test-first, chain green) → 3-reviewer gate (Claude 8-angle: 1 Crit/1 High/2 Med; Codex: compare-and-clear refinements; Codex adversarial: durability wording + TOCTOU→PKT-12) → fix pass `c23daa8` (9/9 JUnit) → Codex re-review (1 P1 adjudicated not-a-regression → PKT-12) → device QA 4/4 PASS (flush-beats-force-stop ×3 with disk evidence; quiet background-after-save, mtime stable; regression smoke; cross-screen guard under real wikilink-nav timing; emulator futo-qa-5, claimed+released cleanly). Merge-time note: branch justfile predates main merge — take main's on rebase. **Pilot verdict: pipeline validated end-to-end** — the review gate caught a real Critical the fixer's own chain missed; Codex refined the fix semantics; device QA proved the runtime behavior | `fix/android-lifecycle-flush` | worktree `../futo-notes-fix-f5` off refactor-desktop-rust. **Reviewer-A punch list (validated by orchestrator):** CRITICAL R1 — stale pending draft clobbers adopted remote content: draft is not cleared (a) when the 400 ms debounced save completes (`NoteEditorScreen.kt:475-482`) nor (b) in the clean-adopt live-pull branch (`:203-209`); background flush then rewrites pre-adopt content over the peer's edit and pushes it fleet-wide. Confirmed; **same gap is PRE-EXISTING in production iOS** (`NoteEditorView.swift:384-391` + `scheduleSave`) → iOS sibling added to PKT-10. HIGH R2 — AnimatedContent screen-overlap (220 ms) lets old screen's `onDispose` `setPendingDraft(null)` wipe the NEW screen's just-published draft (global single-slot register, no ownership guard — unlike EditorHost's generation token). MEDIUM R3 — conflict-adopt branch clears the draft, then awaits two IO calls; a mid-window keystroke republishes and is never re-cleared after adopt. MEDIUM R4 (mostly pre-existing) — rename/move blocks double-read `content` around a suspending write and then unconditionally null the draft, closing the flush net for a mid-write keystroke; root is the pre-F5 double-read → deferred to derivation follow-up. STRUCTURAL R5 — register is hand-synced shadow state at 7 call sites + duplicates onDispose's on-demand dirty computation; class fix = snapshotFlow-derived register (kills R1-R4 by construction) — recorded as follow-up for BOTH platforms, not pilot scope. Proposed fix-now (Android, this PR): clear-on-save-completion + clear-in-clean-adopt + re-clear-after-conflict-adopt + id-guarded onDispose clear, with JUnit extensions. NOTE: clear-on-save diverges from current iOS semantics — iOS should adopt the FIXED semantics in PKT-10, not keep bug parity |
| PKT-2 | F1 + F3 + F9 orchestrator chain | Opus | **GATE CLOSED — MR !62 open, pipeline pending** (5 review rounds + /sync-adversarial; round-4 e360d1e fixed the NAME_MAX blocker; 150 tests; backlog += conflict-copy-filename NAME_MAX class, rename-vs-edit order-2 fork, legacy-migration reset) | `fix/sync-tombstone-safety` | 4 commits (F9 61271a2, F3 e903678+606825c, F1 f260aa4), ~776 insertions. **F3 premise CORRECTED by the harness**: server DELETE keeps blob_key and PUT does not un-delete → real shape is 409-with-blob + zombie deleted row; fix = repost_as_fresh_object (edit-wins, symmetric). F1: tombstone branch w/ ancestry match → delete | conflict-park | leave-alone; suppression + summary + FFI deleted-count wired. F9: dedup keyed on object_id; cross-cycle same-content dup now left harmless rather than risk-deleting. 135 sync tests + 29/29 cross-platform green (3 new scenarios). Server-contract wart noted (PUT-un-deletes would be cleaner — §11.6 territory, NOT touched). Squash-decision: F3 commits may be squashed at merge |
| PKT-3 | F2 `needsReload`/`localWritesApplied` through FFI + native gates | Opus | **DONE — MERGED 2026-07-12 (!64, df80255c)** — 168 sync tests post-union-rebase with !68 | `fix/native-merged-clean-reload` | T-pass done (T2 = counting option; run_push source-level tests with red-proof isolating conflict_writes term). Final Codex P2 (park increment after claim cleanup → undercount) — fixer agent DIED at session limit mid-fix; orchestrator verified+committed its complete uncommitted work (`29f2ed5`), ran the red-proof (pre-fix placement fails left:0/right:1), 155 sync tests green. | **Codex review clean + Codex adversarial APPROVE + Claude "sound, safe to merge".** Load-bearing runtime question CONFIRMED: iOS re-adopts unconditionally (Combine republish on every assignment); Android snapshotFlow dedupes by list equality but apply_delta's merged-write mtime stamp (orchestrator.rs:312-314) makes the list differ → emit → store.read adopts. Count sites verified exact (no double count; Wrote/StampOnly/deletes correctly excluded → ordinary pushes don't reload, M5 safe). Fix pass: T1 MED run_push-level lWA test (the literal fix line :2986 has no source-level test); T2 LOW tombstone-park write not counted (count it, or fix ffi doc claim); T3 LOW comment pinning Android's mtime reliance. ACCEPTED no-action: recover_stale_claims all-zero-summary corner (fail-safe, matches PKT-2 close-out). | Worktree `../futo-notes-pkt3`; STACKED on fix/sync-tombstone-safety (!62), rebase onto main after !62 merges. 4 commits (d5cb1b4→1bf95bd): `local_writes_applied` counted AT the disk-write points (run_push updates+conflict_writes — covers MergedClean/ConflictCopy/merge-onto-tombstone/RestoredAs; run_pull apply set; reconcile adopted) → frontend_contract + FFI → shared `wroteLocalChanges` predicate at ALL FOUR shell gate sites (live + catch-up, both platforms). Red-first both layers (9 Rust compile errors pre-field; Kotlin gate test asserts exact bug fingerprint). Chain: sync 152, conformance 5, JVM suite green vs rebuilt bindings (M9), tsc/build, 29/29 cross-platform. Deletes intentionally not counted (carried by `deleted`, ORed in gate); TS field optional (desktop gates on updatedIds). RESIDUAL → PKT-10: iOS edit compile-unverified; on-device runtime repro (peer merge → open editor adopts) not proven here. Triple review fired 2026-07-11 |
| PKT-4 | F4 read-ambiguity: deletedIds branch in syncManager + webFS contract parity | Opus | **DONE — MERGED 2026-07-12 (!66, 16bf9771)** — final round fixed the collision-inferred-rename tab-follow regression the full e2e suite caught (419/419 e2e:full + 30/30 harness on the rebased tree; orchestrator ran the final suites after the fixer died mid-report). Rebase also corrected a stale PKT-12 adopt-ordering spec line on main |  `fix/deleted-open-note` | **Gate (3/3): core fix APPROVED; Codex adversarial High ("armed save pipeline") REFUTED by Claude reviewer at code level** — close branch gated on !hasOpenDraftChanges() (covers timer/in-flight/queued) with no await between check and close; keep-draft re-create-with-edits = the decided F3 edit-wins semantic. Fix pass: W1 MED delete-and-recreate (id in both deletedIds+updatedIds must adopt, not close); W2 MED background-tab vector (pruneMissingNoteIds exists+tested+wired into NOTHING — wire into handleSyncComplete); W3 LOW deferred-create decision (below) + delete dead catch + fix false-confidence throw mock. Clean: deletedIds liveness proven (own ∪ peer), all entry points funnel through handleSyncComplete, tests fail-on-base, scenario asserts stays-deleted across 2 further syncs. | Worktree `../futo-notes-pkt4`; STACKED on feat/desktop-note-trash (!59). Commits `f0ca05a` (readNote missing→"" parity all impls + contract test) + `c3e6927` (deletedIds branch: close session + toast, keep-draft path; cross-platform scenario; spec). Red-first observed (no-toast + applyExternalContent-blank = exact bug); harness sweep for readNote-throws siblings in tests/ = ZERO more (grep shown); 27/27 cross-platform incl. new scenario + both base flake fixes; e2e smoke 2/2; unit 143; NO Playwright spec by explicit allowance (web E2E has no real peer — vitest seam + harness scenario are the locks). Watch-item: reconcilePendingExternalAdopt bails on id mismatch (:282) — interleave concern not regressed, not fixed. REPORTED NOT FIXED (src/ scope): noteSession.svelte.ts:473 create-on-missing catch now dead on web too (web try-path opens empty editor, defers create to first save) + noteSession.test.ts:10 default-throw mock — reviewers to assess. Residual: desktop-only verification; native peer-delete-of-open-note untouched (→ PKT-10 family). Triple review fired 2026-07-11 |
| PKT-5 | F6 desktop password → OS keyring + migration | Opus | **MERGE-READY — MR !65 open** (based on main; 2026-07-12) | `fix/desktop-password-keyring` | Gate: triple review → K1-K5 → re-check → R1-R3 (write-chain serialization; pending-deletion never loads; marker cleared only on confirmed set) → final re-check → P2 (metadata-before-keyring reconnect ordering). 4 commits, all red-first; 877 unit + 51 cargo green; live KDE Secret Service roundtrip passes. Merge-time 30s manual check in MR description. | K1-K5 fixed in `73c2b1f`: `withCredentialLock` serial queue + `credentialGeneration` epoch (stale boot migration abandons AND scrubs its holdover); `getLegacyE2eePassword` holdover re-injected on every saveAppState until keyring set confirmed (red-first: interleaved save + set() rejection → plaintext survives); failed delete → toast + `pendingKeyringDeletion` marker retried at boot inside the lock; spec re-worded; test gaps closed. 91 vitest + 51 cargo green. Orchestrator call on the raised judgment item: every-launch toast for persistent keyring-unavailable + pending deletion STAYS (honest signal; suppressing = M11 class). Residual unchanged: GUI round-trip → merge-time manual check. | **Review gate (3/3): no Critical; punch list K1-K5 dispatched.** K1 HIGH (3-way): sanitize() strips password from cache at load → any saveAppState during a slow/failing keyring set scrubs the only copy from disk (defeats the retry branch). K2 HIGH (adversarial): no serialization/epoch between boot migration and connect/disconnect/reset — stale init can resurrect a deleted credential; fix = op queue + generation counter (design first, K1/K3 land inside it). K3 MED (2×Codex): delete failure swallowed → orphaned OS credential + success reported + no retry affordance; fix = toast + pendingKeyringDeletion marker retried at boot. K4 LOW spec wording (re-entry not proactive prompt) + web in-memory-only acknowledgement. K5 LOW test gaps (reset-path delete, connect-with-set-failure, double-init). Claude reviewer verified clean: no other disk-plaintext path, M1/M3/M4 paths, crash-safety, idempotency, §7.4 quality, dep-guard. | Worktree `../futo-notes-pkt5`, based on main @ 0c86a40. Fixer commit `dcfe0ef` (831 ins): password_store.rs (keyring v3 behind SecretStore trait seam, account = canonical notes-root path), initSyncPassword boot migration (scrub ONLY after confirmed keyring write), in-memory cachedPassword, forget/disconnect/full-reset delete entry; keyring-unavailable = password-less session, NEVER plaintext. Red-first test observed failing; 48 vitest + 51 cargo green; REAL KDE ksecretd roundtrip passed. Residual: no GUI round-trip test (connect→restart→survives) — fold into merge-time manual check; macOS/Win backends compile-configured only. Orchestrator spot-checks passed (dep-guard clean, migration ordering verified, tests re-run). Triple review (Claude Opus + Codex review + Codex adversarial) fired 2026-07-11 |
| PKT-6 | F7 image-set unification (10-set, per D4) + F8 sync path validation hardening | Opus | **DONE — MERGED 2026-07-12 (!68, 329c47c6)** — the last P0 Tier-1 data-safety packet | `fix/sync-boundary-classification` | **4 HIGHs, all reviewer-convergent:** B1 reconcile_empty_map bypasses both guards (peer CON.md permanently aborts Windows fresh-device first sync; legacy .tiff gets phantom map entry); B2 gate STRICTER than creation (sanitize_title admits reserved/dot-leaf names the gate rejects → silent partial-sync regression; fix = idempotent sanitizing ingress rename + symmetric sanitize_title hardening TS+Rust per §7.3 — NOTE RULE CHANGE, flagged to Justin); B3 no length cap → ENAMETOOLONG permanent pull wedge (PKT-2 NAME_MAX class); B4 ignored/unsafe objects can WIN collision planning → valid note deleted for a winner that never lands. B5 MED RestoredAs writes peer-controlled name ungated; B6 LOW "(will retry)" message lies for permanent rejections. Clean-confirmed: classification unification itself, local-.tiff push safety, TS DRY, reserved-name move byte-identical. B-pass `3a0aabb`: shared `triage_downloaded` on BOTH ingress paths (proto-PKT-14 seam); ONE deterministic heal mapping = sanitize_title shared by creation AND ingress (§7.3 done, fixtures regenerated, idempotency proven across cycles); length caps (200 UTF-16 + NAME_MAX bytes) pre-writer; RestoredAs guarded; FailureKind::Rejected additive (no summary-shape change, no phantom renames). B4 CONTRADICTION FINDING: literal Codex repro not constructible (collision_key includes extension) — structural filter shipped anyway. 6 red-first guard tests; chain fully green (sync 158, workspace, conformance both sides, 29/29 harness). Round-3 `841be59` (C1 healed-restore through collision resolution w/ deterministic park; C2 rejected-restore drops stale map entry → converges; C3 ingress length gate = NAME_MAX bytes ONLY per orchestrator decision — UI title budget stays out of the sync boundary). 159 sync tests, 29/29 harness. **/sync-adversarial wf_2d3b2fc3 MIS-TARGETED** (agents tested the main checkout @ pre-!62 d5e1023 — baseline 129/26 proves it): zero real PKT-6 coverage. Orchestrator dispatched (1) pkt6-adversarial: scoped 4-scenario pass against the ACTUAL 841be59 tree (heal divergence across mixed fleet, heal-vs-local collision, crash-mid-heal, cursor-past-rejected × tombstone), with a test-count sanity gate so it can't misfire again; (2) adv-verify-main: discriminating tests on current main for the run's 2 serious stale-tree claims — checkpoint-cursor-fold-across-crash silently skipping earlier peer changes (potentially NEW Tier-1; !62 didn't touch that mechanism) and rename-vs-edit order-2 silent loss (possibly already fixed by !62's repost). Legacy-import finding CONFIRMED with root cause: state.rs import tags collection_id=None → matches_collection resets it; natural fix = tag with e2eeCollectionId from .app-state.json — Finding B upgraded, fix-ready. | Worktree `../futo-notes-pkt6`; STACKED on fix/sync-tombstone-safety (!62). 6 commits (8a25918→da6e63e). Canonical set now `futo_notes_core::image` (model re-exports; invariants 13-set DELETED, delegates). Legacy .tiff/.tif/.heif: pull ignores (never tombstone/download/fail, cursor advances — `run_pull_ignores_legacy_image_blob`), push never tombstones non-syncable map entries. F8: NEW `ensure_safe_incoming_sync_path` (premise correction: brief over-claimed ensure_safe_note_id — reserved-names/trailing-dot rules lived in model::filename; fixer moved is_windows_reserved_name to core w/ re-export, weakened nothing); unsafe incoming = skip-with-recorded-failure (FailureKind::Download), cycle never aborts, cursor advances. Chain: sync 153, workspace 22 ok-blocks, conformance regenerated (image.json 29 cases) + both consumers, 29/29 cross-platform. **MERGE-ORDER TRAP: PKT-6 deletes/derives 3 of !63's registered image-set copy patterns (model/image.rs const → re-export; images.ts + image_commands.rs literals → derivations; invariants pattern gone) — whichever of !63/PKT-6 merges second must reconcile drift-registry.json or drift-check goes red. Also: PKT-6's grep found 2 native copies (EditorImages.swift:19, ImagePicker.kt:21 — correct 10-set, hand-maintained) that !63's registry does NOT register — add at reconcile.** Triple review fired 2026-07-11 |
| PKT-7 | L2-4 permanent gates (command reachability F24, platform discipline F29, constants conformance F7/F21, bridge coverage+version F11 Android half) | Sonnet | **DONE — MERGED 2026-07-12 (!61, 20565cc1)** incl. Codex-backfill detection fixes (d87173eb) | `feat/arch-gates` | 5 commits (61e4ed2..4d5adb8), 657 insertions. Every gate red/green-demonstrated; `just check` + `test-rust-full` + full Android chain green; CI job `test:arch-gates` added to `release:gate.needs` same commit, validated via GitLab CI-lint API. Residuals: MR pipeline must confirm job execution; iOS bridge half → PKT-10; stray stale doc comment in model tests/conformance.rs (cites packages/shared) → fold into PKT-8. Gate-2 allowlist ground-truthed at 12 files (brief's guess corrected) |
| PKT-8 | R1 drift registry + R2 ratchet counters (scripts + `just check` wiring) | Sonnet | **DONE — MERGED 2026-07-12 (!63, 30cb37e5)** incl. Codex-backfill fixes (54d1cc41) | `feat/drift-registry` | Bounce-back RESOLVED in `90a6290`: token-cluster scan mode (bracketed literal with ≥3 distinct image-ext tokens, dot/case/order-insensitive) — orchestrator re-tested with 2 novel rogues (Set-shaped TS, mixed-case dotted Rust slice), both caught, zero false positives. | Worktree `../futo-notes-pkt8`; STACKED on feat/arch-gates (!61). 3 commits (c3e008c/abba339/5588cd3, 508 ins): 12-entry registry (3 locked/4 partial/5 unlocked), ratchet baselines MEASURED (tauriImports=10, invoke=2, specGaps=11, unlocked=5), wired into just check + existing test:arch-gates job (no new job → no release:gate.needs change needed). Scan found 2 image-set copies AGENTS.md §12 missed (now 6); CORRECTION verified by orchestrator: Android notes-root guard is NotesStorage.kt deviceFolderName (§12's NotesStore.kt claim is stale — fold into a doc fix). BOUNCE-BACK: orchestrator red-test showed the image-set scan misses dotted/reordered/Set-shaped rogue copies (only matches undotted jpg-first) — agent re-dispatched to broaden to token-counting match; other two scan patterns adjudicated fine (name-bound). Everything else APPROVED |
| PKT-9 | F30 doc corrections (6 items per §1.5) | Sonnet | REVIEW — adjudicated APPROVED 2026-07-10 | `fix/stale-docs` | 6 commits (`54ccb57..0afdb9e`) on top of e2bac3b in `../futo-notes-fix-docs`; comments/docs only, tsc + cargo check clean; awaiting Justin push/merge (target: refactor-desktop-rust). Minor nit accepted: note_commands.rs head comment says "create/rename go through notes_write/notes_rename" — loosely true; precise story is F15 |
| PKT-10 | iOS parity batch: F13 engineFailed retry + search.md specifics; F12 auto-focus on-device QA + gap closure; **iOS siblings of PKT-1 review findings** (clean-adopt draft clear `NoteEditorView.swift:384-391`, compare-and-clear on save/rename, screen-transition draft-ownership audit) — iOS adopts the FIXED semantics per D1 | Opus/app-qa | REVIEW ROUND 3 CLOSING (final re-review in flight on 10-commit branch, tip b63f2550). Round-3 record: double-park blocker (2-way convergent: Claude reviewer HIGH + scoped Codex P2) fixed via idempotent parkDraftCopy (stem+byte-identical skip) + once-per-background-episode coalesce (ae3623ea); park×surviving-autosave duplication fixed by CHANGING the .skippedMissing semantic to edit-wins RECREATE at the original id (b63f2550 — matches sync.md dirty-keep/desktop F4, one home by construction, jetsam-durable; fixer's choice over orchestrator's park-is-home instinct, better justified). Sim: bg→fg→autosave = exactly ONE note, zero copies (was original+copy pair). RESIDUAL for close-out: .skippedChanged resume-autosave unconditional scheduleSave could clobber a peer change (pre-existing, normally pre-empted by adoptExternalChange; own-packet candidate). Earlier rounds: — round shape: **N1 CONFIRMED 3-WAY as design-center** (push-based .onChange register can be stale when scenePhase flush reads it in the same SwiftUI update pass; also a REGRESSION vs old iOS's synchronous bridge-callback publish; endorsed remedy = 1-line synchronous publishDraft in bridge callback, keep derivation for clears). **H2 STANDS 2-way** (buried peer-deleted editor: visibility gate consumes the event, unconditional debounced write resurrects on return — the packet's own bug one nav level deeper). **H1 family + N2 DISPUTED** (Codex: early savedContent-advance + ignored CAS outcomes lose drafts on pop/interleave; Claude reviewer traced base semantics line-for-line vs Android and found no wrong-base path — fixer's concrete trace arbitrates, fix-or-refute). N3 (stale noteId across await → spurious peer-delete pop of renamed editor) + LOW (editor.md jetsam-claim reword) stand. Original 6 commits (0382a55c..f72c1e34) all BUILD SUCCEEDED on the Mac. Item 1 derived register: push-based .onChange (SwiftUI can't pull @State from escaping closures) + per-token map + write_if_unchanged flush; sim QA flush-and-read evidenced (edit→bg persists; clean re-bg mtime UNCHANGED = register clears; rename+pending-edit preserved, no ghost). Item 2 reload gate VERIFIED no-change. Item 3 peer-delete close/keep + transient banner (isVisible gate + isClosing latch). Item 4 F13 15s-cooldown retry. Item 5 F12: CONTRADICTION — memory's 'line ~1011 isMobile leak' is STALE (isMobile removed in 7b06433, auto-focus already !nativeShell-gated); memory updated. Residual honest: R1 adopt-clobber + peer-delete e2e not runtime-verified (no 2-client harness on Mac) — rest on mechanisms verified elsewhere + Rust units. DISCOVERED out-of-scope: Android ALSO lacks peer-delete-of-open-note (gap recorded in sync.md → candidate packet); Android search retry-every-call alignment; editor.md ~438 stale iOS rename-dialog claim | `fix/ios-search-retry` + `fix/ios-draft-lifecycle` | requires Xcode + simulator |
| PKT-11 | Wire desktop note-delete through OS trash (D3) | Sonnet | REVIEW — adjudicated APPROVED 2026-07-11 | `feat/desktop-note-trash` | `d32bf88` on top of fix/stale-docs: deleteNoteFileToTrash w/ web fallback, 4 new tests red→green, full local chain green (tsc, 861 unit, build, e2e smoke, lint). Residual: 30-second post-merge manual check that a deleted note appears in the OS trash (or desktop MCP smoke). Merge AFTER PKT-9 |
| PKT-12 | Flush durability/ordering follow-ups from Codex adversarial (PKT-1): Rust atomic `write_if_exists` primitive (kills flushAsync TOCTOU, both platforms); queued-flush invalidation vs sync adoption (vault op-queue or revision-aware flush); snapshot-derived draft register refactor (R5); **keystrokes typed during the conflict-park IO window are discarded** (pre-existing; Codex re-review P1 on `c23daa8` adjudicated not-a-regression — the editor buffer adopts remote either way; fold mid-window deltas into the conflict copy here); **+ 2 retro-Codex P2s on merged !60 (2026-07-12): unguarded setPendingDraft(null) at NoteEditorScreen.kt:486-488 clean-onChange + :231 conflict-adopt (AnimatedContent overlap erases the incoming editor's dirty draft — R2 class, two sites the c23daa8 id-guard missed); draft not repointed to the new id after rename/move (:272-274) so flushAsync sees a dead path and skips — lost edit on backgrounding** (both largely subsumed by the R5 derived-register design; verify at design time); evaluate crash-safe journal ONLY if device QA shows real losses | Opus | **DONE — MERGED 2026-07-12 (!69, 6072daa9)** — 3-round cross-model gate; 13/13 JVM; device QA disk-evidenced | `feat/flush-durability` | Approved design: derived draft register + ownership token (7 hand-synced sites → 1 derivation — kills R1-R4 + both retro-P2s by construction; NET SIMPLIFICATION); Rust `write_note_if_unchanged` CAS (superset of write_if_exists; SkippedMissing = anti-resurrection, SkippedChanged = adopt-wins); revision-aware flush chosen OVER op-queue (no orchestrator entanglement); item-5 fold-in opportunistic; journal NOT built; iOS mirror → PKT-10; S4/S11 split out → PKT-15. Android device QA (qa-claim pool) is the acceptance bar for the register pieces |
| PKT-13 | **Dead-code DELETION** (F24 dead commands ×3, F25 e2eeCrypto.ts twin, F26 core::search, F28 VirtualList + dead platform fns + dead rules.ts re-exports) — net-negative diff is the deliverable | Sonnet | **DONE — MERGED 2026-07-12 (!67, 22c36704): net −1,192 lines** | `chore/dead-code-deletion` | 5 commits, **net −1,034 lines**, full chain green. **LANDMINE FOUND**: index.html is OUTSIDE Tailwind v4's content scan (`source('../')` from src/styles/) — the app shell's `.h-full` was generated ONLY because VirtualList.svelte coincidentally contained the string; deleting the dead component shipped a zero-height shell (caught by e2e smoke, bisected, restored). Addendum authorized: `@source` index.html + re-delete VirtualList + F24 spec cleanup in desktop-rust.md. Then Codex pass → MR. !61's reachability-gate allowlist shrinks after this merges |
| PKT-14 | **Single ingress choke point** (simplification): collapse the three separately-guarded incoming-write paths (run_pull skip loop, reconcile_empty_map guards, RestoredAs restore) into ONE validated apply seam so PKT-6's per-path guards become one function — orchestrator.rs gets smaller, and the "unguarded ingress path" bug class (B1/B4/B5) becomes structurally impossible | Opus | **DONE — MERGED 2026-07-13 (!73, 22aa8a540)** — pipeline green after one 'active note reload' flake retry (the flake is PKT-19's charter, not PKT-14's). (Gate 3/3 CLEAN, zero punch list: Codex review clean; Codex adversarial APPROVE no material findings; Claude reviewer APPROVE — both call sites verified line-by-line incl. seam's rename-source loop provably inert on reconcile path, B4 type-enforced via CollisionPlan only constructible in seam, cursor lines untouched, M17 clean. CI grep-gate NOT wired per reviewer advice: type system already enforces the invariant, Rust-scope grep fragile + out of gate family). 4 commits (c7418995..f1478a8f): `screen_incoming` seam fuses triage+collision-planning (B4 order structurally unforgettable; triage_downloaded/DownloadTriage deleted); `CollisionPlan::placement` kills the 3× open-coded skip/override read. **Line-delta adjudication: +16 raw (+7 code) — NET-NEGATIVE TARGET NOT MET and accepted**: PKT-6 r3 already extracted the helpers, a mandatory wrapper can't shrink further; deliverable re-scored structural (single-caller grep proves no batch ingress bypasses the seam). Fixer correctly backed off 2 line-saving behavior changes (RestoredAs through collision resolver = ownership/data-placement change; reconcile-ancestry merge = different decision tree). PKT-16 cursor lines untouched (all 7 persist sites). 171 sync + workspace + 30/30 harness green, zero assertions modified. CI gate (resolve_pull_collisions single-caller assert) PROPOSED not wired — decide at gate close | `refactor/sync-ingress-seam` | Cut 2026-07-12 in response to Justin's complexity concern; the B1-B6 round proved N guarded paths is the wrong shape |
| PKT-15 | S4/S11 from PKT-2's deferred list (ambiguous-POST idempotency; no checkpoint between zombie-PUT and fresh-POST → crash mints cross-cycle duplicate objects) — split OUT of PKT-12 per its design sketch (orchestrator/server-protocol concern, not editor flush) | Opus | **DEFERRED (Justin decision 2026-07-13)** — presented server-idempotency-key vs client-durable-intent; Justin chose defer. Residual risk accepted: duplicate objects after crash mid-sync (worst amplifiers already removed by !62 + !72) | — | Cut 2026-07-12; deferred 2026-07-13 |
| PKT-16 | **F32 (NEW, Tier-1, REPRODUCED 2026-07-12): crash-window cursor elevation → permanent silent non-delivery.** run_push's every-persist folds pushed change_seqs into max_version (orchestrator.rs:2635/:2675/:2988); crash before pull completes → restart derives pre_push_max from the elevated persisted value (:4193) → peer changes with lower change_seq never listed again. In-process guard (:4189) defeated across process death. Repro test archived at scratchpad/adv-verify-claim-tests.diff. Fix direction: persist the pull cursor SEPARATELY from the push watermark (or defer folding until pull completes) — fixer designs, test-first, the archived repro is the red test | Opus | **DONE — MERGED 2026-07-13 (!72, d6da1c7fc)** (gate 3/3: Codex clean, Claude APPROVE incl. crash matrix + cap parity, adversarial High → RETROACTIVE 0-seed migration incl. legacy import — pre-port client had the identical conflation, verified in its checkpoint code; LOWs applied by orchestrator) | `fix/crash-cursor-window` | Found by adversarial-claim verification; validates R4 (incident → check: the cross-platform harness should gain a crash-mid-push scenario) |
| PKT-18 | Harness sync-race family sweep (test-only): "rename propagation", "active note reload" (still flakes under load despite abfbf34 — deeper cause), "move note into folder delete folder", "file move on A edit on B" — the un-paused-background-sync class, blocking !64/!66 on CI under runner load (different scenario each run = flake-shaped; two-strikes honored, no blind retries) | Opus | **DONE — MERGED 2026-07-12 (!71, 0419ca6d)** — its own cross-platform job passed on the fixed harness (first CI confirmation) | `test/harness-sync-races` | ROOT CAUSE of the abfbf34 recurrence: it paused only client B — client A's live loop (SSE + ~1s debounced local-save push) stayed a second writer. Fix: pause BOTH clients in 4 confirmed + 7 statically-identified family scenarios (11 total, one file); principled exclusions recorded (F1 reconnect scenario KEEPS its live-loop coverage). 29/29 ×3 under 24-burner load, nothing loosened. !64/!66 rerun after this merges = the real confirmation |
| PKT-17 | Legacy-import fix: state.rs import tags collection_id=None → matches_collection resets the imported map (dead on arrival); pre-port offline edits get conflict-parked instead of clean updates. Fix = tag import with e2eeCollectionId + DELETE dead migrated_legacy wire field (M10-aware) | Opus | **DONE — MERGED 2026-07-12 (!70, fea6170b)** — gate: Codex ×3, P1+P2 fixed red-first. Round 2 was: Codex P1 — **cross-packet interaction with merged !65: initSyncPassword's scrub-save deletes the legacy e2eeObjectMap before first connect** (the primary direct-upgrade cohort never reaches the import; regression test bypassed the real boot order). Fix = legacy-sync-block holdover in appState.ts mirroring PKT-5's K1 pattern + real-boot-order test | `fix/legacy-state-import` | Root-caused by the 2026-07-12 adversarial run (its one directly-usable finding); upgrades memory Finding B |
| L1-2b | **Relink inside the domain** (split from L1-2 2026-07-13; **design DELIVERED → docs/plan/l1-2b-relink-design.md** (full a-d: hook, native sites grep-complete, return shapes per consumer, test locks; also closes a latent iOS search-staleness bug — co-changed notes never re-indexed on rename). Summary: `relink_note_references_hooked` w/ on_before_write suppression hook + count-returning delegate keeps FFI/native unchanged until migration; combined `rename_note_relinked -> RenameOutcome{final_id, relinked: Vec<NoteMetadata>}` used by Tauri command only; bodies returned so MiniSearch+Tantivy refresh without N re-reads; native two-step removal at NotesStore.swift:60-73 + NotesStore.kt:366-412 + NoteListScreen.kt:302 moves TOGETHER with FFI change, on-device verified): move wikilink relink into `model::rename_note` returning changed-note ids; thread a watcher-suppression hook into the shared model crate (batch relink registers N filenames pre-write — FFI signature change); remove the follow-up relink calls in BOTH native shells (NotesStore.swift:66, NotesStore.kt:402 — completeness grep required) WITHOUT regressing Android's `rewritten>0` search-index rescan for co-changed notes; consumers (TS cache / iOS resort / Android reload+rescan) switch to the returned ids. Locks: Rust relink unit test + cross-platform rename-with-backlinks scenario | Opus | CUT (design due in L1-2 fixer report; native halves buildable now that the Mac host is live) | — | Split rationale: double-relink + rescan-skip regression class + FFI signature change = too risky to ride in a wiring packet; NOT a deferral (Justin's no-pre-deferral rule) — cut same-day with design required |
| PKT-20 | **CI unit-test starvation class root-cause** (from the CI backlog; struck !75 job 187574 2026-07-13: 897/899 green, 2 pure timeout deaths, import 249s/environment 360s = crawling runner; notes.test.ts already carries one bumped timeout → M15 forbids another). Mechanism SHARPENED by strike 2 (!75 retry, different victim, same signature): the dying test is always the FIRST in its file, paying the heavy notes-module DYNAMIC IMPORT inside the per-test timer (freshNotes()/vi.resetModules pattern); under runner load (import phase 238-249s both runs) that import alone blows the 5s default. Layered fix: CI worker cap + hoist first-import out of the test timer (beforeAll warmup or equivalent), NO timeout changes. !75 BLOCKED on this (2 strikes, no third blind retry) | Sonnet | **DONE — MERGED 2026-07-13 (!76, 54d457b35)** — its own pipeline's test job passed on the loaded runners with the fix active (acceptance met). 3 commits: CI-gated maxWorkers=4; beforeAll import-warmup in the only 2 files with the resetModules+heavy-import idiom (victims now 13ms/9ms vs 15s/5s deaths); explicit 120s hook budget (Codex P1: default hookTimeout=10s would abort the file under the load being absorbed). Mechanism proven from job traces: 9 uncapped containers × (cores−1) vitest workers on one host; class recurred on TWO runners (droplet + office box) → import-hoist is load-bearing. Fixer initially misread still-running 187621 as a pass — corrected, record accurate. Flagged follow-ups: cargo/playwright same mechanism; runner CPU quotas | `ci/vitest-starvation` | !75 re-runs after this merges (rebase to pick up the fix) |
| PKT-19 | **`active note reload` harness flake root-cause** (test-only): the one scenario PKT-18 recorded as "still flakes under load — deeper cause"; has now cost 2 CI pipelines since !71 (latest: !73 job 187278) → two-strikes exhausted, root-cause dispatched. M15 hard: no timeout bumps; local repro under load first; if the stall is a REAL product race in the editor-adoption chain, stop-and-report | Opus | **DONE — MERGED 2026-07-13 (!77, 333a066e3)** (Codex clean). Root cause record: — test determinism, NOT a product race: desktop editor mount-autofocus (one-shot rAF) races sync completion; reconcileOpenNote correctly DEFERS peer-adopt while focused (the F4 guard, unit-covered at syncManager.test.ts:665/681) and the scenario never blurred → focused=true at reconcile = defer-forever = 10s wait death. Discriminating evidence: forced-focus repro fails 100% at ZERO load; instrumentation showed focus as the ONLY differing gate. Fix = blur before the remote update (wait on the actual precondition, no timeout bumps); 2/15 fail unfixed under 2-core load → 15/15 + 10/10 fixed under same load. Scenario-local: the only CI-run scenario expecting open-editor adopt of a subsequent peer update; the 2 watcher siblings sharing the gate are skipOnCi already | `test/active-note-reload-flake` | The 3 CI hits (!71-era, !73 ×1 retry) explained: headless/loaded CI reliably keeps the mount-focus, idle dev boxes often don't |
| P1/P2 packets | define after P0 exit criterion met (§7) | — | NOT_CUT | — | L1-1..L1-6, L2-1..L2-3, R3–R5. L1-1 priority raised (F22 now 3 Rust copies). **P1 ordering per Justin 2026-07-12: deletion/simplification items FIRST** (L1-2 delete TS unique-id loop + write/delete rename + dead commands; L1-1 delete 3-of-4 SyncSummary copies via specta; L1-3 delete native hand copies) |

### PKT-2 review-gate punch list (consolidated 2026-07-11; 6 of 7 reviewers — angle-C tracer lost to session limit; coverage gap accepted: its unique items were independently verified by orchestrator + angle-A clean-checks)

Approved fix set for the PKT-2 fix pass (all on `fix/sync-tombstone-safety`):
1. **S1 (Critical, confirmed)** — tombstone TOCTOU: file hashed at inspect (`orchestrator.rs:~3550`), deleted unconditionally at apply. Fix: expected-hash compare-and-delete in the delete-apply path; regression test mutates the file between inspect and apply.
2. **S9 (Critical, confirmed)** — merge-onto-tombstone repost (`:2057`) returns `Wrote`, which never writes locally (`checkpointable_upsert` comment proves the invariant); when merged ≠ local, the peer's pre-delete edit reaches the server but never this disk; next cycle re-uploads local over merged → peer edit erased fleet-wide. Fix: this call site must yield a MergedClean-shaped outcome (batched local write of `merged` + fresh-object entry); regression test with remote ≠ base (existing test hides this via remote==base).
3. **S2 (High, confirmed)** — `let _ = std::fs::remove_file` (`:294`) + unconditional cursor advance + unconditional `delete_ancestry_file` (`:3607`): a failed local delete → same-cycle push resurrects fleet-wide. Fix: verify absence per tombstone; failures → `summary.failures`; no cursor advance / ancestry consumption for failed items.
4. **S5 (High, confirmed)** — `read_local_note Err(_) => continue` treats transient errors as file-gone while the cursor already advanced + ancestry is consumed unconditionally. Fix: distinguish NotFound from other errors; on error record a failure, cap the cursor below that tombstone's change_seq (`cap_cursor` idiom), retain that ancestry entry (selective consumption).
5. **S3 (High, plausible — fixer must adjudicate with a regression test)** — object-identity dedup losers still issue a server DELETE on the object SHARED with the winner (`:2991-2994` per Codex review): may tombstone the winner. Fix direction: same-object losers = local file/map cleanup only, no server DELETE; test that the winner survives a subsequent pull.
6. **S7 (Med-High, confirmed)** — `repost_as_fresh_object` duplicated `push_one_file`'s POST arm and dropped the image size special-case (`file.size_bytes` for images vs base64 length) → an image on this path re-uploads every cycle forever. Fix: share the arm or thread the on-disk size; do not patch the copy.
7. **S10 (Medium)** — F9 has no spec line (M19/§7.5): add the sync.md bullet naming `dup_losers_keeps_distinct_objects_sharing_basename_and_content` + the "distinct same basename survives move dedup" scenario.
8. **S6/S8 (Low)** — stale `orchestrator.rs:614` comment referencing the removed UnresolvedConflict; extract the fold_reconcile_summary dedup-append helper.

Deferred to PKT-12 (recorded): **S4/S11** — ambiguous-POST idempotency + no checkpoint between the zombie-PUT and fresh-POST (crash mints cross-cycle duplicate fresh objects; pre-existing class; durable intent or a server idempotency key — server change = §11.6 territory). Also: `conflicts` counter is dead telemetry (no consumer) → dead-code inventory.

Gate steps after the fix pass: re-run full verification (sync tests + cross-platform harness), then `/sync-adversarial` against the FIXED tree, then Codex re-review scoped to the fix commits. PKT-2 does not merge before all three.

**Fix-pass state (2026-07-11):** DONE — 4 commits `0a55c91` (S1/S2/S5: collect-then-verify apply_tombstone_reconcile, checked removes, NotFound-vs-transient + cursor cap + selective ancestry), `8833437` (S9/S7: MergedClean-shaped merge-onto-tombstone outcome + shared post_new_blob_object arm), `ebe177a` (S3 CONFIRMED + fixed: dedup losers local-only, no server DELETE, winner survives), `a56b715` (S10/S6/S8). 138 sync tests, 29/29 harness, clippy clean. S4/S11 untouched (PKT-12).
Gate progress: Codex re-review of fix commits DONE → 2 further P1s, both verified: (a) read→hash→delete still races a concurrent save — fix = claim-by-rename (atomically rename target to a dotfile claim inside the vault, inspect/delete the CLAIM; a post-claim save recreates the note and correctly survives); (b) Path::exists() misreads metadata errors (EACCES on parent) as converged — must match ErrorKind::NotFound explicitly. Round-2 fix pass DONE (`9bd7502`): claim-by-rename (dotfile claim, rename-NotFound is the ONLY convergence signal — subsumes P1-b atomically, deviation approved), no-orphan cleanup pinned by tests, cfg(unix) EACCES regression red→green, 138 tests green, targeted harness scenario re-run 1/1. Final Codex pass on 9bd7502 → 3 MORE P1s, all verified: claim-by-rename trades the µs race for a crash-persistence hole — (1) crash inside the claim window orphans the note's only bytes in an ignored dotfile (needs claim-name-encodes-original + recovery sweep at reconcile start), (2) restore_or_discard can delete the only copy on transient rename failure (retain unless replacement positively confirmed via symlink_metadata), (3) failed claim-removal still reports deleted (must take the failed-tombstone path). Round-3 dispatched 2026-07-11 with the sweep design + a commit-ordering question (sweep-vs-consumed-tombstone resurrection) the fixer must answer with a test. Orchestrator note: my round-2 'acceptable best-effort' call on the restore path was WRONG — corrected by Codex; recorded for calibration. /sync-adversarial workflow running (baseline phase, survived the overnight suspend). CI note: MR `test` job flaked on !58/!60 from runner starvation (import 257s/env 373s under 4 concurrent pipelines; same suite green on !59/!61 and locally) — retried both → BOTH PASSED (~4 min each under normal load); flake diagnosis confirmed, no timeouts bumped.

### MR state (2026-07-12, post-merge-wave)
- !66 fix/deleted-open-note (PKT-4) — REAL REGRESSION caught by e2e:rest (twice, same spec — two-strikes honored, no third retry): the deletedIds close-branch fires before the remote-rename-following machinery when a delete arrives WITH a collision-suffixed successor (remote-rename.spec.ts:90) → editor navigates home instead of following to 'Old Title (2)'. Fixer re-dispatched: successor check before close, tab-prune same rule, and e2e:FULL locally this time (gate lesson: smoke+targeted specs missed a router-level UX path — sync-UI packets must run test:e2e:full in their local chain — added to the §7.1 practice for the remaining packets).
- MERGED: !59 (PKT-11 trash — its squash also carried PKT-9's doc fixes), !60 (PKT-1 android-flush), !62 (PKT-2 sync-tombstone-safety — unstacks !64).
- CLOSED: !58 (PKT-9) — zero-commit rebase after !59's squash; the one conflicting hunk (types.ts) would have REGRESSED main's now-correct trash comment; closed with explanation, not merged. PKT-9 content is fully on main.
- **!65 MERGED by orchestrator 2026-07-12 (4f42ffb5)** under Justin's standing authorization, after a rebase picked up the harness flake fix its pre-fix branch was missing.
- OPEN: !61 (PKT-7, `test` job retried — starvation-class flake: editor-decoration failures on a CI-scripts-only diff, 4 concurrent pipelines) · !63 (PKT-8, GREEN, held behind !61) · !64 (PKT-3, cross-platform retried, 1 scenario under load) · !66 (PKT-4, cross-platform + e2e retried, staggered) · **!67 (PKT-13 dead-code −1,192 lines, Codex clean, merge-on-green)**.
- PKT-12 gate (3/3 reviews in): fix pass F1-F6 dispatched — F1 rename/move savedContent-after-suspend (Codex High), F2 async publication vs onPause flush (Codex P2), F4 flushAsync uncaught NoteException crash regression (Claude MED), F5 conflict-adopt reverted to COPY-FIRST (Claude MED — with the conditional write, ordering no longer affects clobber-safety, so crash-durability decides; overturns the fixer's adopt-first rationale), F6 remember-side-effect claim (LOW). CAS-atomicity High = ACCEPTED-BY-DESIGN (honest doc wording required — DONE, 'conditional write' terminology). F1/F2/F3 LANDED (ee78772/650c647): F2 mechanism CORRECTED by fixer — androidx dispatches ON_PAUSE post-onPause on API 29+ (ReportFragment onActivityPostPaused), so the suggested observer fires too late; shipped a synchronous PULL provider instead (flush() invokes the screen's derivation closure on demand — async window gone by construction, snapshotFlow push path deleted). Platform fact worth a learnings note at close-out. F4/F5/F6 + rebase queued (message crossover). Claude cleans: snapshot semantics airtight, M5 no-jank, PKT-1 flush intact, iOS untouched. Then rebase onto main (~10 behind) + full chain incl. the now-live gates.
- Codex backfills (2026-07-12 every-MR rule) PAID OFF: !63 → 2 P2s (invoke ratchet counts files not call sites; registry omits canonical orchestrator SyncSummary) — pkt8 agent fixing+pushing. !61 → 2 P2s FIXED + PUSHED (`d87173eb`: string-aware comment stripper in reachability gate; whole-file import matcher covering side-effect/require/multiline-dynamic forms; red-proofs incl. commenting out notes_scan's sole real caller → gate fails; `just check` green) — pipeline 30333 watch armed, !61 clears on green. !63 fix PUSHED (`54d1cc41`: call-site counting + canonical orchestrator structs registered with name-based patterns) and orchestrator-verified by independent red-test; both !61/!63 pipelines running on fix SHAs — holds lift on green, then merge order !61 → !63. Retro !59 review DONE → 2 P2s on merged !60 code (unguarded draft clears ×2 sites; draft not repointed after rename/move) → folded into PKT-12 (now in design phase).
- GOTCHA discovered: refactor-desktop-rust was SQUASH-merged, so e2bac3b is NOT in main's history — all three branches based on it were rebased with `git rebase --onto origin/main e2bac3b <branch>` (clean, no conflicts; diffs verified identical; Android JVM suite re-run green post-rebase) and force-pushed. Any other branch based on e2bac3b needs the same treatment (PKT-2's fix/sync-tombstone-safety is based on main @ 618c67a — unaffected).
- Pipeline monitor armed in-session; merge order: !58 → !59 → !60/!61 any order.

### /sync-adversarial verdicts (workflow complete 2026-07-11; 9 agents, 1 refuter lost to session limit)
- Baseline green (129 unit; 26/26 cross-platform). Conflict-preservation + checkpoint mechanics + move-pairing PASS as implemented.
- **NEW FINDING A (Critical, pre-existing, deterministic): rename-vs-edit silent data loss.** Title rename = tombstone(old-id)+create(new-id). Concurrent peer edit: the server's DELETE version-bump makes the peer's expected_version+1 MATCH → direct PUT SUCCEEDS into the deleted row (no 409 → none of PKT-2's 409-path guards fire) → peer's own pull applies the tombstone and deletes the edited file. Both orderings fail (order-2 = permanent two-note fork instead). Repro test archived at scratchpad/adv_rename_vs_edit.rs. Fix (silent-loss half) = check resp.deleted on the direct-PUT success arm → repost-as-fresh; folded into round-3 item 5. Order-2 fork = rename-aware identity design → L1-2/PKT-12 family, new backlog item.
- **NEW FINDING B (Medium): legacy-state migration is dead on arrival** — connect()/resume() → load_for_collection resets untagged legacy imports (deliberate, commit 46374b9); outcome mostly survives via reconcile dedup, but pre-port offline edits take a degraded path and no ancestry is written. Backlog: decide whether to tag-and-keep legacy imports or delete the dead import code.
- **NEW FINDING C (Med-High): resolve_pull_collisions has NO identical-content guard** (push 409 path has one) → crash-window orphan objects mint fleet-wide "(conflict <oid8>)" copies — the twice-postmortemed spam class. Folded into round-3 item 4.

### CI backlog (2026-07-12)
- **MERGE-SKEW CLASS (fixed direct-to-main f81a61d0, lesson recorded)**: !61's reachability allowlist × !67's command deletions, and !61's constantsConformance test × !67's rules.ts re-export deletion — both invisible on main-branch pipelines (jobs run on MRs only) so every OPEN MR failed while main looked fine. Class lesson: parallel-merged MRs need a post-merge-wave main-PIPELINE run of the MR-only jobs, or the arch-gates job should also run on the default branch (one-line rules: addition — fold into the CI packet).
- **Cache-archive-exceeds-job-timeout**: !69's test:rust:workspace had ALL tests green but died archiving the 28k+11k-file cargo cache past the 1h job limit — a red job over a green run (M11-adjacent, infra-side). Candidate fix for a CI packet: pull-only cache policy on test jobs / separate archive timeout / cache pruning.
- **RESOLVED (a5d2ca1a): cross-platform contention** — the residual post-!71 'active note reload' failures were INTER-PIPELINE contention on the single pinned dind_fast runner (2 concurrent jobs = 4 Tauri + 2 servers; 3/3 local green at 1.9s on the exact failing tree). Fixed with `resource_group: cross-platform-sync` (ci-doctor rule 6 — contention root-caused, no timeout bumps).
- Runner starvation under concurrent pipelines still produces 5s-timeout flakes in CM6 editor unit tests (utils/heightMapWarm/imageFirstBlock/markdownRendering-Ruby — hit !61 and !69 on diffs that cannot affect the editor). Distinct from the now-fixed harness family; candidate: bump vitest testTimeout for the editor suite ONCE with a comment, or isolate the editor tests from the parallel-pipeline window.

### Active dispatches (2026-07-11, post-session-restart)
- pkt2-round3 DONE (4070cfd/04e92ae/0434cf2 + spec 5fbe4cc; 145 tests; ordering proof sound). Close-out review (Claude Opus substitute — Codex runtime failed twice, two-strikes): 5/6 CONFIRMED, **1 BLOCKER: claim-name hex encoding overflows NAME_MAX for titles ≳123 chars → ENAMETOOLONG → failed tombstone → run_push re-POSTs → F1 resurrection re-opened for long titles** (reviewer reproduced; suite green-over-hole due to short-name tests). Round-4 dispatched: bounded claim names + recoverable-path scheme + long-title/deep-path red-first tests. Accepted-not-fixed (documented): double-failure-stranded claim until next full reconcile (fail-safe).
- fix59-deletevsedit DONE, adjudicated APPROVED: trash commit INNOCENT (scenario deletes via raw deleteNoteFile, never the trash path) — real cause is a latent harness flake: the scenario's retry try/catch expected readNote to THROW for missing files, but it returns \"\" (crud.rs unwrap_or_default) — **the F4 contract lie living in the test suite**. Fix `3a0fdd2` = bounded condition-poll (M15-clean), pushed to !59. RESIDUAL → folded into PKT-4 scope: sweep the harness for other readNote-throws assumptions when fixing the contract.
- Pipelines: !58 ✅ !60 ✅ !61 ✅ mergeable. !59 rerun ❌ — delete-vs-edit fix HELD, new latent flake "active note reload" (fix59 agent re-dispatched; same M15 rules). !62 ❌ — the two cfg(unix) permission tests fail under ROOT CI (chmod doesn't bite for root → EACCES never occurs); pkt2 agent dispatched with the self-probe-and-skip pattern. Both are test-environment issues, not code regressions. RESOLVED: !62 root-CI permission tests → self-probe-and-skip (54903d2, skip path proven via unshare -r CAP_DAC_OVERRIDE stand-in); !59 "active note reload" → SSE-live-loop-vs-explicit-syncNow harness race (abfbf34, pauseAutoSync guard per sibling-scenario precedent, assertion TIGHTENED <=1→===1; production live-reload proven sound by instrumented probe). Backlog: sweep remaining harness scenarios for un-paused background sync racing peer-change pulls (same family, 2 fixed so far); watch item — deferred-adopt drop when two sync cycles interleave over a focused editor (F4/PKT-4-adjacent).

### Session close-out 2026-07-12 (P0 COMPLETE)
**13 MRs merged today** (!59/!60/!62 by Justin; !61/!63/!64/!65/!66/!67/!68/!69/!70/!71 by the orchestrator under Justin's standing authorization) + 2 direct-to-main fixes (merge-skew repair f81a61d0, cross-platform resource_group a5d2ca1a). F1-F10 ALL CLOSED. Net simplification: PKT-13 −1,192 lines; PKT-12's 7-site register → 1 derivation. OPEN: PKT-16 F32 (migration round in flight — gate = adversarial High fixed + 3 LOWs, then MR); PKT-14 ingress choke point (unblocked, needs dispatch); PKT-15 (S4/S11 + server-idempotency, needs design + Justin for protocol); PKT-10 + L1-4 iOS (macOS host still the ask); P1 packets (deletion-first order per Justin). CI: harness de-flaked (!71 + resource_group); backlog = editor-unit-test starvation class, cache-archive timeout class, arch-gates on default branch (skew lesson).

### Session hand-off state (update every session end)
- 2026-07-10 (originating session): PKT-0 DONE (§1.5 authoritative); Codex
  verified + model-fired reviews authorized; D1–D4 decided (§9).
- 2026-07-11 (same session, cont.): PKT-1 DONE (merge-ready). PKT-9, PKT-11,
  PKT-7 adjudicated APPROVED (merge queue: stale-docs → trash → android-flush
  → arch-gates). PKT-2 fixer done; review gate closed at 6/7 reviewers
  (punch list above) — **fix pass dispatch is the next action**; then
  /sync-adversarial + Codex re-review. SESSION-LIMIT WARNING: two review
  agents died at the limit (resets 2am America/Chicago) — if agent spawns
  fail, wait for reset; everything needed to resume is in this doc.

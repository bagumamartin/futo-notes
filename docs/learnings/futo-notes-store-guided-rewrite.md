# FUTO Notes Store guided contract rewrite

This document is the durable contract, decision, and evidence ledger for the fresh guided rewrite
of `crates/futo-notes-store`. It is intentionally independent of every earlier Store/FFI rewrite
attempt and uses only the repository state at the base commit below.

## Status

- Workflow stage: Gate C complete — user-approved post-Gate-C architecture correction
  implemented, reconciled, and verified
- Last approved gate: Gate B, 2026-07-16
- Production implementation: first green inside the approved binding tree, refined from user Gate
  B feedback, then refined again through three explicitly user-approved post-Gate-C ownership
  corrections
- Unresolved Gate A work: none
- Gate B architecture findings: the user identified long workflow functions in folder rename;
  folder rename, folder delete, and text migration were locally decomposed into named
  planning/commit operations. No unresolved refinement remains.
- Gate C audit findings: user comparison identified three local-comprehension improvements after
  the completion packet: encapsulate search locking/retry state, split the mixed note-content
  capability, and deduplicate unit-test fixtures. All three are implemented, verified, and
  reconciled below.

## Base and scope

- Worktree: `/Users/mason/.codex/worktrees/ed74/futo-notes`
- Base source: current `origin/main`
- Base commit: `885231efaac35ad5b7aee0f02dcbea693931aecc`
- Initial status: clean detached HEAD at the base commit
- Declared rewrite scope: `crates/futo-notes-store`, its tests, and only direct
  consumer/configuration/documentation changes strictly required to preserve the current semantic
  contract
- Narrowest owner: `crates/futo-notes-store`, the local-note engine
- Mutable lifecycle owner: one `LocalNoteStore` aggregate per vault owns root identity, workflow
  serialization, the callback dependency, and one `SearchLifecycle` subresource. The subresource
  owns only the per-vault search mutex/engine/retry state; stateless capabilities remain in the
  owner modules listed below.
- External collaborators, not rewrite scopes: `futo-notes-core`, `futo-notes-model`,
  `futo-notes-search`, `futo-notes-ffi`, Tauri, the shared TypeScript app, SwiftUI, Compose, and
  `futo-notes-sync`
- Scope escalation rule: stop and request explicit approval before any foundational cross-crate
  boundary change

## Authorities read completely through EOF

- `/Users/mason/.codex/skills/guided-contract-rewrite/SKILL.md`
- `/Users/mason/.codex/skills/contract-rewrite/SKILL.md`
- `/Users/mason/.codex/skills/contract-rewrite/references/ledger.md`
- `/Users/mason/.codex/skills/contract-rewrite/references/futo-notes.md`
- `/Users/mason/.codex/skills/guided-contract-rewrite/references/workflow.md`
- `/Users/mason/.codex/skills/guided-contract-rewrite/references/architecture-pass.md`
- `/Users/mason/.codex/skills/guided-contract-rewrite/references/compliance-matrix.md`
- `/Users/mason/.codex/skills/guided-contract-rewrite/references/observed-runs.md`
- `/Users/mason/.codex/skills/guided-contract-rewrite/references/tauri-case-study.md`
- `AGENTS.md`, `README.md`, and `justfile`
- `src/AGENTS.md`, `apps/tauri/AGENTS.md`, `crates/futo-notes-core/AGENTS.md`, and
  `docs/spec/AGENTS.md`
- `docs/spec/README.md`
- Applicable behavioral specifications: `docs/spec/app.md`, `desktop-rust.md`, `editor.md`,
  `list.md`, `search.md`, `settings.md`, and `sync.md`
- `docs/architecture/codebase-organization.md` (complete 2,223-line read)
- `/Users/mason/Downloads/codebase-refactoring.md` (complete 2,255-line read)

Read-lease note: any context compaction or foundational replacement of the approved ownership,
module layout, or dependency direction requires the complete mandated rereads before further
planning or editing.

Resume read record, 2026-07-16: after context compaction, every authority listed above was reread
completely through EOF before further planning or editing. The narrowest owner and approved
dependency direction remained unchanged.

Second resume read record, 2026-07-16: after a later context compaction during Gate B preparation,
every authority listed above was again reread completely through EOF before the ledger was edited.
The approved ownership map, target tree, and dependency direction remained unchanged.

Third resume read record, 2026-07-16: after context compaction immediately following Gate B
feedback, every authority listed above was again reread completely through EOF before Stage 5
planning, editing, or verification. The approved ownership map, target tree, and dependency
direction remained unchanged.

Fourth resume read record, 2026-07-16: after context compaction while assembling Gate C, every
authority listed above was again reread completely through EOF before final ledger editing. The
approved ownership map, target tree, and dependency direction remained unchanged.

Fifth resume read record, 2026-07-16: after context compaction before the user-approved Gate C
corrections, every authority listed above and this ledger were reread completely through EOF.
`crates/futo-notes-store` remains the narrowest owner and the dependency direction remains
unchanged.

Sixth resume read record, 2026-07-16: after context compaction during the user-approved Gate C
corrections, every authority listed above and this ledger were again reread completely through
EOF before further editing. `crates/futo-notes-store` remains the narrowest owner:
`LocalNoteStore` is the aggregate/workflow owner, its `SearchLifecycle` subresource owns only
search mutex/retry state, and the note capabilities remain stateless. Dependency direction is
unchanged.

Seventh resume read record, 2026-07-16: after context compaction during final Gate C
reconciliation, every authority listed above and this ledger were again reread completely through
EOF before further editing. The approved correction remains internal to
`crates/futo-notes-store`: `LocalNoteStore` owns root identity, callback dependency, workflow
serialization, and one `SearchLifecycle`; the lifecycle subresource owns only search
mutex/engine/retry state; note capabilities remain stateless. Dependency direction and the frozen
semantic contract are unchanged.

## User-approved post-Gate-C architecture correction

The user compared the completed ed74 tree with another implementation and selected ed74 as the
foundation while explicitly asking for three structural improvements. The comparison is accepted
as review feedback only; the other implementation is not a code or architecture source and was
not inspected or reused.

| Refinement | Final owner and boundary | State/lifecycle effect | Semantic effect | Test disposition |
| --- | --- | --- | --- | --- |
| Encapsulate repeated search locking | `search_lifecycle.rs` owns a `SearchLifecycle` instance containing only its mutex, engine/config/retry state, and cooldown; `LocalNoteStore` owns that instance and continues passing its sole vault root explicitly | Removes raw search mutex/cooldown plumbing from the aggregate without duplicating root identity or the workflow gate | None; all public methods, lock-failure behavior, lazy retry, status fallback, rescan, and publication remain frozen | Existing owner-local cooldown test moves to the lifecycle vocabulary; public real-engine test remains |
| Split `notes/content.rs` | `notes/persistence.rs` owns read/exists/create/write/atomic install; `notes/conditional_write.rs` owns compare-and-write and create-if-absent; `notes/delete.rs` owns injected deletion and ancestor pruning | All remain stateless capabilities called under the one `LocalNoteStore` workflow mutex | None; exact results, callbacks, errors, no-replace behavior, and committed changes remain frozen | Existing Fast promises move with their actual owner; assembled public suite remains unchanged |
| Deduplicate unit-test fixtures | `src/test_support.rs`, compiled only under `cfg(test)`, owns temporary-vault and callback-recording fixtures | Test-only state; no production lifecycle or ambient production state | None | Contains no tests or promises. Unit tests import fixtures; `tests/public_contract.rs` retains its independent black-box fixture because integration tests cannot depend on crate-private test support |

Resume confirmation before edits: `cargo test -p futo-notes-store` passed 20 owner-local and 15
public tests, with 0 failed or ignored. The first post-correction focused run passed the same
35 tests after `cargo check -p futo-notes-store`.

## Baseline accounting

Command:

`/Users/mason/.codex/skills/guided-contract-rewrite/scripts/account_scope.py crates/futo-notes-store`

The script counts blank and comment lines, detects tests by path/name, and treats every Rust line
from the first `#[cfg(test)]` onward as test code. That heuristic is invalid for this baseline:
`lib.rs` has a small test-only type alias at line 147 and then another 1,000+ lines of production;
`src/tests.rs` is not recognized as a test filename. Its raw output (`994` production / `1007`
test) must not be reported as architecture evidence.

Manual inspected correction (blank/comment lines included, matching the script):

| File | Production lines | Test-only lines | Current responsibility |
| --- | ---: | ---: | --- |
| `src/lib.rs` | 1,122 | 31 | Public contract, lifecycle state, search lifecycle, bootstrap/recovery/migration, all workflows, mapping/relink completion, and low-level file transactions |
| `src/paths.rs` | 74 | 0 | Safe Store paths and collision-free note-id allocation |
| `src/vault.rs` | 130 | 0 | Visible Markdown-tree scan and projections into metadata/snapshot/inventory |
| `src/tests.rs` | 0 | 644 | All 26 legacy Store tests in one private-seam-capable warehouse |
| **Total** | **1,326** | **675** | Four Rust source files; three contain production, two contain test-only lines |

`Cargo.toml` is 15 non-source lines and declares direct dependencies on core, model, search,
Rayon, Serde, and WalkDir. Accounting will be repeated from the recorded base and final tree with
the same manual inspection; aggregate line reduction is evidence, never the design target.

## Baseline verification

All behavior commands below ran against current-main production code. The 13-test public suite was
added only to make the old implementation executable from outside its private module structure.

| Command | Contract exercised | Result/count | Notes |
| --- | --- | --- | --- |
| `cargo test -p futo-notes-store -- --list` before the public suite | Legacy Store suite discovery | 26 tests, 0 benchmarks | Non-vacuous legacy baseline |
| `cargo test -p futo-notes-store` before the public suite | Legacy Store behavior | 26 passed; 0 failed/ignored/measured/filtered | Cold build 47.86 s; tests 0.73 s |
| `cargo test -p futo-notes-store --test public_contract` | Public Store actions, records, lifecycle, ordering, and filesystem effects | 13 passed; 0 failed/ignored/measured/filtered | First draft exposed one acceptance assertion that guessed the wrong `removed` ordering; it was corrected to current-main order, then rerun green. No production code changed. |
| `cargo test -p futo-notes-store -- --list` after the public suite | Default-suite discovery | 39 tests, 0 benchmarks; doc tests 0 | 26 legacy + 13 public |
| `cargo test -p futo-notes-store` after the public suite | Default Store gate | 39 passed; 0 failed/ignored/measured/filtered | Required nonzero gate |
| `cargo test -p futo-notes-ffi` | Native Store projection compiles and tests | 1 passed; 0 failed/ignored; zero-test bindgen/doc targets | Cold compile 3m05s |
| `mkdir -p dist && cargo test -p futo-notes-tauri --lib` | Desktop Store projection and watcher suppression | 26 passed; 0 failed; 1 ignored | Initial run failed before compilation because `dist/` was absent, the documented Tauri prerequisite; rerun green after creating it. Ignore touches the real OS secret store and is unrelated to Store. |
| `just test-rust-full` | Entire Rust workspace and direct/transitive consumers | 340 passed; 0 failed; 32 ignored | Ignores: 3 core, 1 search, 25 isolated-server, 2 SSE-server, 1 OS secret store; zero-test bins/doc targets reported explicitly |
| `pnpm exec vitest run src/features/notes/notes.contract.test.ts` | TypeScript mutation/cache contract | 7 passed in 1 file | Initial attempt could not find `vitest`; `pnpm install` installed the lockfile-exact workspace, then the suite passed |
| `pnpm exec tsc --noEmit \| head -30` | TypeScript consumer shapes | Pass; no diagnostics | Run from monorepo root |
| `just build` | TypeScript check + production Vite consumer build | Pass; `dist/assets/` produced, 14.30 s Vite build | Existing dynamic/static import warning only |
| `cargo fmt --all -- --check` | Workspace Rust formatting | **Pre-existing baseline failure** | Current main has unrelated rustfmt diffs across core/model/search/sync; the new acceptance file passes `rustfmt --edition 2021 --check` independently |

## Frozen semantic contract and invariants

Every Product-semantic action, record, field, error shape, callback, result, ordering guarantee,
persisted filename/layout, and lifecycle behavior in the surface table is frozen by default.
Current callers are only a lower bound. No semantic deletion, signature change, or data reduction
is proposed, and target-tree approval cannot authorize one.

### Invariant-to-evidence map

| Invariant | Source | Old guard | Final guard | Status |
| --- | --- | --- | --- | --- |
| One `LocalNoteStore` aggregate owns one vault root, one workflow mutex, and one per-vault `SearchLifecycle`; all mutating workflows serialize through the aggregate mutex and the subresource owns only search mutex/engine/retry state | Root/nested AGENTS; app.md; desktop-rust.md; search.md | Legacy multi-operation workflow tests + direct consumer ownership | `local_note_store.rs` is the only production owner of `root`, `before_write`, and `gate`; its single `SearchLifecycle` field owns the private `Mutex<SearchState>`; public workflows plus FFI/Tauri consumer tests are green | Implemented |
| Each non-create logical commit unit reports one complete affected-path plan before mutation of any reported logical path; read-only planning and private atomic staging may precede the callback; desktop registers one-shot suppression before target writes | Root AGENTS Rust rule; desktop-rust.md; Tauri AGENTS; approved Decisions 2 and 4 | `watcher_paths_are_registered_before_the_corresponding_disk_mutation` plus current-main partial-plan behavior audit | `rename_reports_its_complete_plan_before_the_first_disk_change`, `save_reports_one_complete_plan_before_mutating_any_reported_path`, and Tauri `desktop_projection_registers_both_sides_of_a_rename` | Implemented |
| Brand-new creates preserve current-main behavior: they invoke no `BeforeWrite` callback, expose no partial target bytes, and never overwrite a concurrent winner | Current-main no-suppression/no-clobber behavior; rejected Decision 1 | `the_create_path_registers_no_watcher_suppression`; `create_never_clobbers...` | `persistence::tests::create_retries_without_clobbering_a_concurrent_writer` + `persistence::tests::public_create_never_invokes_before_write`; `persistence::create` has no callback dependency | Implemented |
| Every committed workflow feeds the same Store-owned search lifecycle; external/sync batches request one reconcile | search.md; src/AGENTS | `mutations_feed_the_same_background_search_owner` | `committed_and_external_mutations_feed_the_owned_search`; all capability results flow through `LocalNoteStore::finish`/`publish` | Implemented |
| Search startup is background/best-effort, failures degrade to empty/default status, and lazy restart is cooled down for 15 seconds | app.md M1; search.md | bootstrap/search legacy tests | `bootstrap_is_not_gated_by_search_startup` + `failed_start_retries_only_after_the_cooldown` | Implemented |
| Paths stay beneath the root; traversal and root destruction are rejected | CRITICAL data safety; desktop-rust.md | traversal/root legacy tests | `folder_delete_refuses_root_and_traversal`, `create_if_absent_rejects_traversal`, and workspace core path-safety tests | Implemented |
| Create, rename, move, recovery, and folder move-up never overwrite an existing or concurrently arriving note; case/Unicode collisions use deterministic suffixes | app.md; desktop-rust.md; legacy race tests | create/rename/recovery collision tests | Owner-local persistence/conditional-write/relocation/recovery/move tests plus public note/folder workflow tests | Implemented |
| `save` commits the old-id body, optional rename, collision result, self-link rewrites, and every resolvable backlink rewrite under one workflow lock | Root AGENTS workflow ownership; editor.md; desktop-rust.md | rename/save legacy coverage | `save_creates_or_updates_and_returns_complete_rename_and_backlinks` + save-plan ordering test | Implemented |
| Every mutation result is complete after commit: upserts, removals, final rename mappings, and warnings reflect actual outcomes | Root AGENTS; desktop-rust.md | mutation assertions in legacy tests | Public note/folder workflow tests + TS `notes.contract.test.ts` 7/7 | Implemented |
| Conditional write distinguishes wrote/missing/changed and never resurrects or overwrites a changed note; create-if-absent is one no-replace operation | editor.md draft safety | conditional/create-if-absent legacy tests | `conditional_writes_preserve_missing_and_changed_notes` + four owner-local create-if-absent tests | Implemented |
| Crash recovery preserves divergent bytes visibly, preserves subfolders, is no-replace and idempotent, and retains retry state when cleanup fails | Current-main data-safety behavior; legacy recovery tests | 7 recovery tests | Six co-located `bootstrap/recovered_notes.rs` tests plus the focused recovery-variant test in `paths.rs` | Implemented |
| Bootstrap orders recovery before migration/scan/seed, migrates root `.txt` once, seeds Welcome only for a truly empty Markdown vault, and returns the same-run snapshot/warnings | Current-main contract; app/list behavior | bootstrap legacy tests | `bootstrap/mod.rs` sequence + two public bootstrap tests + recovery tests | Implemented |
| Snapshot/inventory preserve nested visible Markdown layout, empty-folder ancestry, filename-as-title, metadata fields, sort order, and ignore hidden/non-note entries | app.md; list.md; drift watchlist | snapshot legacy test | `snapshot_and_inventory_project_the_visible_markdown_vault`, `visible_markdown_scan_preserves_nested_folders`, and updated drift registry | Implemented |
| Folder rename moves every descendant note and rewrites backlinks; folder delete moves all notes to the parent with collision handling/rollback before removing the tree | list.md; desktop-rust.md | folder delete legacy test | Public folder policy/delete tests + `move_transaction` rollback test | Implemented |
| Folder creation rejects unsafe names and must not silently merge a case-insensitive sibling duplicate; the Store returns `folder already exists` | list.md Folder management; approved Decision 3 | Shell guards only; Store currently lacks a hard guard | Red-first public regression + `duplicate_sibling_is_rejected_by_cross_platform_identity` | Implemented |
| Delete policies remain injectable: desktop may trash; native deletes directly; missing note/folder is a no-op; empty note ancestors are pruned | list.md; desktop-rust.md | legacy delete/folder tests and Tauri projection | Public injected-policy tests + Tauri 26/26 nonignored consumer tests | Implemented |
| Reset removes every vault entry including hidden app data and images, preserves the root directory, and reconciles the owned index; its `BeforeWrite` callback remains limited to visible Markdown removals; shell still stops sync/caches first | M4; settings.md; search.md; current-main behavior; rejected Decision 5 | reset legacy test plus callback-coverage audit | `reset_clears_all_entries_and_preserves_the_root` + `callback_reports_markdown_only_while_reset_deletes_every_entry` + shell consumer tests | Implemented |
| Public errors remain `String` at Store, preserve current context/messages and non-silent failure behavior, and continue mapping to `NoteError::Store`/Tauri errors | Existing Store/FFI/Tauri contracts; M11 | Consumer suites and error assertions | Before/after public inventory is identical; Store, FFI, and Tauri tests compile and pass | Implemented |

## Semantic-surface classification

| Surface | Surface kind | Consumer(s) | Shipped externally? | Required behavior | Final owner | Disposition |
| --- | --- | --- | --- | --- | --- | --- |
| Re-exports `WELCOME_NOTE`, `WELCOME_NOTE_ID` | Product semantic | Store, FFI, bootstrap tests | Yes, Rust package | Exact model-owned values remain available | `contract.rs` facade re-export | Freeze |
| Re-exports `SearchHit`, `SearchStatus` and all upstream fields/variants | Product semantic | Tauri, FFI, native/search UI | Yes, Rust/FFI projections | Ranked hit/source/status data remains complete; no field reduction | `contract.rs` facade re-export | Freeze |
| `NoteMetadata.id` | Product semantic | Every shell/cache | Yes | Final vault-relative note id | `contract.rs` | Freeze |
| `NoteMetadata.title` | Product semantic | Every shell/list | Yes | Filename stem exactly; no title transformation | `contract.rs` | Freeze |
| `NoteMetadata.folder` | Product semantic | Every shell/list | Yes | Vault-relative parent path | `contract.rs` | Freeze |
| `NoteMetadata.modified_ms` | Product semantic | Every shell/sort | Yes | File mtime in milliseconds | `contract.rs` | Freeze |
| `NoteMetadata.preview` | Product semantic | Desktop feed | Yes | Model-owned plain preview | `contract.rs` | Freeze |
| `NoteMetadata.rich_preview` | Product semantic | Native lists | Yes | Model-owned rich preview | `contract.rs` | Freeze |
| `NoteMetadata.tags` | Product semantic | Tags/list/search | Yes | Model-owned extracted tag list | `contract.rs` | Freeze |
| `Snapshot.notes` | Product semantic | Tauri/FFI/TS/native | Yes | Complete sorted visible-note projection | `contract.rs` | Freeze |
| `Snapshot.folders` | Product semantic | Folder UIs | Yes | Complete sorted visible folder/ancestor projection | `contract.rs` | Freeze |
| `NoteRename.from` | Product semantic | Cache/backlink/session migrations | Yes | Exact committed old id | `contract.rs` | Freeze |
| `NoteRename.to` | Product semantic | Cache/backlink/session migrations | Yes | Exact collision-resolved final id | `contract.rs` | Freeze |
| `MutationResult.upserted` | Product semantic | Every cache projection | Yes | Every note whose committed metadata/content may have changed | `contract.rs` | Freeze; non-reconstructible operation result |
| `MutationResult.removed` | Product semantic | Every cache projection | Yes | Every old/deleted id removed by the workflow, in current deterministic order | `contract.rs` | Freeze; non-reconstructible operation result |
| `MutationResult.renamed` | Product semantic | Open sessions/caches | Yes | Every committed old→final mapping, including collision outcomes | `contract.rs` | Freeze; non-reconstructible operation result |
| `MutationResult.warnings` | Product semantic | Shell error/reporting paths | Yes | Recoverable partial-cleanup/backlink warnings are not discarded | `contract.rs` | Freeze; non-reconstructible operation result |
| `MutationResult::final_id()` | Product semantic | FFI/Tauri/store callers | Yes, Rust package | Last rename target, else last upsert id, else `None` | `contract.rs` | Freeze |
| `BootstrapResult.snapshot` | Product semantic | Every bootstrap caller | Yes | Same-run post-recovery/migration/seed snapshot | `contract.rs` | Freeze |
| `BootstrapResult.seeded` | Product semantic | FFI/native/bootstrap UI | Yes | Exact count seeded by this call | `contract.rs` | Freeze; non-reconstructible result |
| `BootstrapResult.migrated` | Product semantic | FFI/native/bootstrap UI | Yes | Exact count migrated by this call | `contract.rs` | Freeze; non-reconstructible result |
| `BootstrapResult.warnings` | Product semantic | Shell diagnostics | Yes | Recovery/migration/seed/search-start warnings | `contract.rs` | Freeze; non-reconstructible result |
| `VaultFile.name` | Product semantic | Tauri inventory/sync consumers | Yes | Vault-relative Markdown filename | `contract.rs` | Freeze |
| `VaultFile.mtime_ms` | Product semantic | Inventory/sync | Yes | File mtime milliseconds | `contract.rs` | Freeze |
| `VaultFile.size_bytes` | Product semantic | Inventory/sync | Yes | File size | `contract.rs` | Freeze |
| `FlushOutcome::{Wrote,SkippedMissing,SkippedChanged}` | Product semantic | Native draft safety | Yes via FFI mapping | Three outcomes remain distinct | `contract.rs` | Freeze |
| `CreateOutcome::{Created,Existed}` | Product semantic | Native dirty-keep flow | Yes via FFI mapping | Atomic create result remains distinct | `contract.rs` | Freeze |
| `ConditionalWriteResult.outcome` | Product semantic | Native draft safety | Yes via FFI mapping | Exact conditional result | `contract.rs` | Freeze |
| `ConditionalWriteResult.mutation` | Product semantic | Native cache projection | Yes via FFI mapping | Present only for committed write; complete when present | `contract.rs` | Freeze |
| `FileChange::Changed(String)` | Product semantic | Tauri watcher/search observer | Rust package boundary | Exact affected relative filename | `contract.rs` | Freeze |
| `FileChange::Removed(String)` | Product semantic | Tauri watcher/search observer | Rust package boundary | Exact removed relative filename | `contract.rs` | Freeze |
| `FileChange::Renamed { from, to }` | Product semantic | Tauri watcher/search observer | Rust package boundary | Both rename sides atomically represented | `contract.rs` | Freeze |
| `BeforeWrite::before_write(&[FileChange])` | Product semantic | Tauri watcher suppression; custom Store callers | Rust package boundary | No callback for brand-new creates; reset reports visible Markdown removals only; each other logical commit unit reports one complete change set before mutation of any reported logical path | `contract.rs` + workflow owners | Freeze with approved Decisions 2 and 4; rejected Decisions 1 and 5 preserve current create/reset coverage |
| `NoopBeforeWrite` | Product semantic | Native/default Store construction | Rust package boundary | Public no-op callback implementation remains constructible/defaultable | `contract.rs` | Freeze |
| `LocalNoteStore` type/Send+Sync instance semantics | Product semantic | Tauri/FFI | Rust package boundary | One instance represents one root and lifecycle | `local_note_store.rs` | Freeze |
| `LocalNoteStore::new(root)` | Product semantic | FFI/native | Yes | Construct with no-op prewrite hook | `local_note_store.rs` | Freeze signature/behavior |
| `LocalNoteStore::with_before_write(root, hook)` | Product semantic | Tauri | Yes | Construct with supplied callback | `local_note_store.rs` | Freeze signature/behavior |
| `LocalNoteStore::root()` | Product semantic | Acceptance/possible consumers | Yes | Borrow configured root | `local_note_store.rs` | Freeze |
| `start_search(index_dir, observer)` | Product semantic | Tauri/FFI bootstrap | Yes | Start once; retain config for retry; background reconciliation | `local_note_store.rs` → `search_lifecycle.rs` | Freeze |
| `search(query, limit)` | Product semantic | Every shell | Yes | Ranked results; default limit; empty results when unavailable | `local_note_store.rs` → `search_lifecycle.rs` | Freeze |
| `search_status()` | Product semantic | Every shell | Yes | Current/default status; lazy cooled retry | `local_note_store.rs` → `search_lifecycle.rs` | Freeze |
| `rebuild_search()` | Product semantic | Every shell/sync coordinator | Yes | Lazy cooled start then rescan | `local_note_store.rs` → `search_lifecycle.rs` | Freeze |
| `observe_external_change(change)` | Product semantic | Tauri watcher | Yes | Feed exactly one external change to owned index | `local_note_store.rs` → `search_lifecycle.rs` | Freeze |
| `bootstrap()` | Product semantic | Store callers | Yes | Ordered recovery/migration/seed/snapshot | `local_note_store.rs` → `bootstrap/mod.rs` | Freeze |
| `bootstrap_with_search(index_dir, observer)` | Product semantic | FFI/Tauri | Yes | Bootstrap success never gated by search startup; warning on failure | `local_note_store.rs` → `bootstrap/mod.rs`/`search_lifecycle.rs` | Freeze |
| `snapshot()` | Product semantic | Tauri/FFI | Yes | Current visible vault projection | `local_note_store.rs` → `vault_projection.rs` | Freeze |
| `inventory()` | Product semantic | Tauri/possible sync callers | Yes | Current sorted Markdown file inventory | `local_note_store.rs` → `vault_projection.rs` | Freeze |
| `read(id)` | Product semantic | Every shell | Yes | Content or empty string on invalid/missing/unreadable | `local_note_store.rs` → `notes/persistence.rs` | Freeze including fallback |
| `exists(id)` | Product semantic | Every shell | Yes | Safe-path file existence; false on invalid | `local_note_store.rs` → `notes/persistence.rs` | Freeze |
| `create(folder,title,content)` | Product semantic | Store/Tauri paths | Yes | Collision-safe no-replace create; complete mutation | `local_note_store.rs` → `notes/persistence.rs` | Freeze |
| `write(id,content,modified_ms)` | Product semantic | Tauri/native/FFI projection | Yes | Atomic write, optional nonnegative mtime, complete mutation | `local_note_store.rs` → `notes/persistence.rs` | Freeze |
| `save(original_id,wanted_id,content,modified_ms)` | Product semantic | Tauri editor | Yes | Create/update/rename/relink one locked workflow | `local_note_store.rs` → `notes/save.rs` | Freeze |
| `write_if_unchanged(id,expected,content)` | Product semantic | Native draft flush | Yes | Check and write under Store mutex; three outcomes | `local_note_store.rs` → `notes/conditional_write.rs` | Freeze |
| `create_if_absent(id,content)` | Product semantic | Native dirty-keep | Yes | Atomic no-replace install; never clobber | `local_note_store.rs` → `notes/conditional_write.rs` | Freeze |
| `rename(old_id,wanted_id)` | Product semantic | Every shell | Yes | Collision-safe move plus self/backlink rewrites | `local_note_store.rs` → `notes/relocate.rs` | Freeze |
| `move_note(id,folder)` | Product semantic | Every shell | Yes | Preserve title, sanitize folder, delegate one rename workflow | `local_note_store.rs` → `notes/relocate.rs` | Freeze |
| `delete(id)` | Product semantic | Native/default callers | Yes | Direct delete policy, missing no-op, prune ancestors | `local_note_store.rs` → `notes/delete.rs` | Freeze |
| `delete_with(id,remove)` | Product semantic | Tauri trash projection | Yes | Caller policy runs under serialized workflow after prewrite plan | `local_note_store.rs` → `notes/delete.rs` | Freeze generic signature |
| `create_folder(raw)` | Product semantic | Every shell | Yes | Sanitized safe folder creation; reject a case-insensitive sibling duplicate with `folder already exists` | `local_note_store.rs` → `folders/create.rs` | Approved Decision 3; signature unchanged |
| `rename_folder(from,to)` | Product semantic | Every shell | Yes | Descendant moves/relinks, collision refusal, warnings | `local_note_store.rs` → `folders/rename.rs` | Freeze |
| `delete_folder(folder)` | Product semantic | Native/default callers | Yes | Move-up workflow then recursive removal | `local_note_store.rs` → `folders/delete.rs` | Freeze |
| `delete_folder_with(folder,remove_tree)` | Product semantic | Tauri trash projection | Yes | Move-up/rollback first; injected cleanup policy; cleanup warning | `local_note_store.rs` → `folders/delete.rs` | Freeze generic signature |
| `reset()` | Product semantic | Every shell | Yes | Remove all entries, preserve root, rebuild search | `local_note_store.rs` → `reset.rs` | Freeze |
| Every public `Result<_, String>` error shape and current contextual message/warning | Product semantic | Rust/FFI/Tauri and users | Yes | No typed-error redesign, silent swallow, or message/data reduction | Owning action + `contract.rs` | Freeze |
| Workflow serialization timing | Product semantic | All callers racing mutations | Shipped behavior | One mutex covers every mutation and multi-file decision/commit sequence | `LocalNoteStore` in `local_note_store.rs` | Freeze |
| Search retry cooldown = 15 seconds | Product semantic | All shells | Shipped behavior/spec | Persistent failures are not reopened per call | `search_lifecycle.rs` | Freeze |
| Markdown tree and filenames (`*.md`), hidden-entry exclusion, sort orders | Product semantic | Users/shells/sync | Persisted behavior | Preserve disk layout and projections | `vault_projection.rs` | Freeze |
| `.txt-migration-done` sentinel and root `.txt` import naming | Product semantic | Existing vault upgrades | Persisted compatibility | Preserve one-time migration format and collision naming | `bootstrap/text_migration.rs` | Freeze |
| `.sf-bak-*` + sidecar recovery inputs and visible `(recovered)` naming | Product semantic | Existing interrupted atomic writes | Persisted compatibility/data safety | Preserve recovery interpretation, ordering, and names | `bootstrap/recovered_notes.rs` | Freeze |
| `SearchState`, retry timestamp/config, gate mutex, test hooks | Private mechanism | Store implementation/tests | No | May be replaced if lifecycle and tests remain | `local_note_store.rs`/`search_lifecycle.rs` | Rewrite; do not expose |
| `install_new`, `write_raw`, `rename_raw`, `finish_mappings`, `notify`, `lock_gate` | Private mechanism | Current Store center only | No | Promises move to named capability owners; old seams disappear | Multiple approved modules | Delete old mechanisms after guards exist |
| `prepare_relinks`, `rename_changes`, `move_files_with_rollback`, pruning/physical/warning helpers | Private mechanism | Current Store center only | No | Rebuild as focused backlink/move capabilities; no test-only export | `backlinks.rs`, `move_transaction.rs` | Rewrite/delete old forms |
| Current `paths.rs` functions | Private mechanism | Store modules | No | Focused safety/collision capability; exact private names may change locally | `paths.rs` | Reuse as conforming |
| Current `vault.rs` functions | Private mechanism | Store modules | No | Focused visible-vault projection; private names may change locally | `vault_projection.rs` | Reuse focused implementation under precise name |
| Current `src/tests.rs` test access to private seams | Private mechanism | Legacy tests | No | Test code is evidence, not an API | Co-located tests/public contract | Delete after every row reconciles |
| UniFFI Swift/Kotlin generated bindings and native binaries | Generated artifact | iOS/Android | Generated bytes are not independently frozen; semantic API is | Regenerate only if FFI source visibility requires it; never hand-edit | FFI generator outside Store scope | Derived; semantic FFI surface frozen |
| Tantivy index files | Generated artifact | Search engine | No durable product-data contract; rebuildable from Markdown | Preserve lifecycle, not bytes/layout | `futo-notes-search` collaborator | Rebuildable; no Store format freeze |

### Product error and warning inventory

Store errors remain `String`; the rewrite will not introduce a typed-error redesign or normalize
away message context. The following observable families are Product semantic and frozen, including
their exact literal text or prefix where current main supplies one. Forwarded I/O/core/model/search
details remain appended rather than swallowed.

| Error/warning family | Current observable contract | Final owner | Disposition |
| --- | --- | --- | --- |
| Lifecycle lock failures | `vault mutation lock poisoned`; `search lock poisoned` | `local_note_store.rs`; `search_lifecycle.rs` | Freeze exact literals |
| Store path validation | `invalid folder path`; core/model note-path and traversal errors forwarded as strings | `paths.rs` and calling workflow | Freeze literals and forwarded context |
| Missing/colliding sources and targets | `source note does not exist`; `source folder does not exist`; `target folder already exists`; `note id collides with existing cross-platform path: {id}` | Note/folder owners | Freeze exact literal/prefix; Decision 3 separately proposes the new exact create error `folder already exists` |
| Concurrent no-replace/install exhaustion | `could not allocate a free note id after repeated collisions`; `could not allocate a recovered note id after repeated collisions`; `rename destination {path} appeared under a concurrent writer` | `notes/persistence.rs`; `bootstrap/recovered_notes.rs`; `move_transaction.rs` | Freeze exact literals/prefixes |
| Post-write projection and underlying filesystem/search failures | `note metadata unavailable after write`; `note metadata unavailable after create`; raw `std::io::Error`/core/search messages forwarded through `io_error`/`?` | Owning capability | Preserve context and non-silent propagation |
| Recoverable bootstrap warnings | `recovered note {leaf}: {error}`; `welcome note: {error}`; `search startup: {error}`; text migration `{name}: {error}`; `migration sentinel: {error}` | `bootstrap/*` and search lifecycle | Freeze exact prefixes and warning retention/order |
| Recoverable committed-workflow warnings | `backlink rewrite for {id}: {error}`; `notes moved, but folder cleanup failed: {error}`; `old folder remains at {path}` | `backlinks.rs`; folder owners | Freeze exact prefixes, inclusion in `MutationResult.warnings`, and deterministic ordering |
| Safe fallbacks rather than errors | `read` returns empty on invalid/missing/unreadable; `exists` returns false on invalid; missing delete/folder delete is an empty successful mutation; search unavailability returns empty/default status | Persistence/delete/folder/search owners | Freeze behavior; do not turn fallbacks into new errors |
| Boundary translation | Store strings continue mapping to `NoteError::Store` and Tauri command errors without losing text | FFI/Tauri consumers | Preserve and verify; no boundary redesign |

### Separately approval-gated semantic/spec proposals

No deletion, signature change, field reduction, result reduction, or semantic pruning is proposed.
The audit did find five current-main conflicts that cannot be silently folded into architecture
approval. Each requires its own user decision.

| Surface change | Product/spec authority | Why architecture requires it | Data reconstructible? | Safety/lifecycle impact | Consumer migration | User decision |
| --- | --- | --- | --- | --- | --- | --- |
| **Decision 1 — add `FileChange::Created(String)` for logical no-replace create attempts, while desktop deliberately registers no suppression for this variant** | Root/desktop instructions say every affected path is reported before mutation; current legacy test and implementation intentionally register no suppression for creates so a concurrent winner's event cannot be eaten | `Changed` suppression is unsafe for new paths. The typed variant would add raw callback observations for public create/save-new, bootstrap seed, recovered-note parking, `create_if_absent`, and migration-sentinel creation. | Callback observations are not reconstructible; this would be additive functionality | Rejection preserves the proven no-callback/no-suppression create path and avoids a new enum/API variant | No migration; preserve Store and Tauri behavior exactly | **Rejected by user, 2026-07-16** |
| **Decision 2 — define the ordering boundary as “before mutation of every reported logical path,” not literally before every filesystem syscall** | Root AGENTS and desktop-rust.md use literal “first filesystem syscall”; complete planning and atomic/no-replace safety necessarily perform filesystem reads and may stage hidden same-directory temp bytes before installing the logical target | Collision resolution, source validation, backlink discovery, and complete affected-path planning require reads. Internal temp/sidecar mechanics are private and are not `FileChange` targets. | No operation result/data changes | Makes the safety rule implementable without speculative plans, partial-file exposure, or weakening atomic writes | Update root/nested docs/spec wording and ordering tests; no code signature | **Approved by user, 2026-07-16** |
| **Decision 3 — make Store `create_folder` reject a case-insensitive sibling duplicate with exact Store error `folder already exists`, instead of silently succeeding/merging** | `docs/spec/list.md` explicitly requires the hard guard because `create_dir_all` is idempotent; shells already present this product rule | The Store is the shared filesystem-workflow owner and current main violates the spec on direct FFI/Rust calls | Existing folder/data remain unchanged; the attempted duplicate operation returns the named error instead of an indistinguishable success | Prevents two sibling spellings on case-sensitive filesystems and silent merge on insensitive filesystems | Store `folders/create.rs`; FFI/Tauri signatures unchanged; add regression first | **Approved by user, 2026-07-16** |
| **Decision 4 — emit one complete `BeforeWrite` change set per non-create logical commit unit before mutation of any reported logical path** | Root/desktop rules require every affected filename before the first write; current `save(old,new,body)` writes the old body after one `Changed` callback, then later discovers/emits rename and backlink changes after that mutation | Planning must include prospective body content, collision-resolved final id, self-link rewrites, and backlinks before commit. Bootstrap may still contain separate recovery/migration/seed commit units because later units depend on earlier committed outcomes. | Callback grouping/order is not reconstructible and is observable; operation results/data stay unchanged | Closes the partial-plan suppression window without changing workflow serialization or committed results | Store save/relocation/backlink/bootstrap owners; add a red-first public callback regression; Tauri callback signature unchanged | **Approved by user, 2026-07-16** |
| **Decision 5 — make reset's pre-write plan enumerate every durable vault file it will remove, including images and hidden app data, rather than only Markdown notes** | Root callback rule says every affected filename; current main reports only visible Markdown removals before deleting everything | This would add callback observations for non-note app data without established watcher/product precedent | Removed-file observations are not reconstructible; this would be additive functionality | Rejection preserves reset deletion behavior and its current Markdown-only callback surface | No migration; retain current reset callback compatibility | **Rejected by user, 2026-07-16** |

## Complete in-scope responsibility inventory

| Current path | Responsibilities | Owner | Public/private | State/effects | Problem | Disposition |
| --- | --- | --- | --- | --- | --- | --- |
| `crates/futo-notes-store/Cargo.toml` | Crate identity and direct dependency boundary | Store crate | Configuration | Build graph | Must be audited after extraction; no dependency is presumed removable | Retain; prove every final dependency |
| `src/lib.rs` | Every public record/enum/trait/re-export; `LocalNoteStore`; store gate; search state/retry; bootstrap; recovery; migration; note/folder/reset workflows; backlink rewrites; file move rollback | Mixed Store root | Public + private | Two mutexes, filesystem, search runtime/messages, callbacks | 1,153-line center mixes lifecycle/orchestration with independently nameable capabilities | Rewrite from frozen contract into approved owners; root becomes facade |
| `src/paths.rs` | Safe note/folder resolution; collision keys; unique suffix allocation; recovered-name variant recognition | Store path capability | Private | Stateless filesystem scan | Focused and cohesive; placement/name are discoverable under Store | Reuse as already conforming, with co-located tests added |
| `src/vault.rs` | Walk visible Markdown tree; collect folders; read bodies/metadata; snapshot/inventory sorting | Store vault-scan capability | Private | Stateless filesystem reads + Rayon | Cohesive, but generic filename and no co-located tests | Reuse focused logic under a precise owner and add owner-local tests |
| `src/tests.rs` | 26 tests spanning recovery, migration, paths, note writes/moves, folders, reset, watcher ordering, and search | No single owner | Private test module | Real temp filesystem + test-only hooks | Monolithic test warehouse mirrors the mixed center | Translate all promises; move Fast tests beside owners; retain a coherent public contract integration suite only for cross-capability behavior |
| `tests/public_contract.rs` | 13 black-box tests over only exported Store behavior and real filesystem/search infrastructure | Store assembled boundary | Public integration tests | Real temp filesystem + Tantivy | New Stage-1 contract capture; coherent cross-capability coverage, not a translated-test warehouse | Retain; keep only distinct assembled-boundary promises |
| `futo-notes-core` APIs used by Store | Atomic/no-replace writes, temp-hop rename, parked-backup scan, safe paths, mtimes, collision keys | External core collaborator | Public dependency | Filesystem primitives | Outside rewrite scope | Preserve dependency direction; no boundary change without scope approval |
| `futo-notes-model` APIs used by Store | ID/folder rules, previews/tags, wikilink rewriting, welcome seed | External model collaborator | Public dependency | Stateless rules | Outside rewrite scope | Delegate; do not copy rules |
| `futo-notes-search` APIs used by Store | Engine startup/runtime, status, query, rescan, mutation notifications | External search collaborator | Public dependency | Background runtime and index state | Store must remain the one lifecycle owner presented to shells | Preserve collaborator API; Store owns per-vault lifecycle and retry policy |
| Tauri `local_notes.rs` + watcher/AppState | One cached Store per resolved root; `BeforeWrite` suppression; `local_notes_*` command projection; external-change notifications | Desktop consumer | Shipped IPC boundary | App lifecycle, watcher, trash policy | Must remain a projection; not rewrite scope | Preserve command names/shapes and compile/test consumer |
| `futo-notes-ffi::NoteStore` | UniFFI projection of Store actions, results, errors, and owned search | Native consumer | Shipped cross-language semantic boundary | Native calls into Store | Generated binding bytes are derived; semantic actions/data are frozen | Preserve projection semantics; regenerate/build consumers only if required by final source change |
| `src/lib/localNoteStore.ts` + Tauri adapter | TypeScript port and `local_notes_*` IPC shapes | Desktop/web consumer | Shipped application contract + browser harness | Reactive consumer boundary | Current callers are only a lower bound | Preserve all fields/actions; no Store logic moves into TS |
| `NotesStore.swift` / `NotesStore.kt` | Off-main/IO projection, mutation cache application, draft flush, search wait/rescan, full reset | Native consumers | Product behavior | Actor/coroutine lifecycle | Outside rewrite scope | Verify unchanged semantic projection and native compilation |
| Applicable specs and this ledger | Product behavior, safety, ownership, decisions/evidence | Documentation | Product authority | None | Spec lines must not drift; prior Store ledger is excluded by user instruction | Update only for verified behavior/architecture; maintain this fresh ledger |

## Legacy-test promise ledger

Every legacy test will be translated before its disposition is chosen. Parameterized cases may be
grouped only when they express one promise and every case is reconciled.

| Legacy file:test | Plain-English promise | Evidence/source | Classification | New guarding test/scenario | Baseline status/count | Final status/count | Notes |
| --- | --- | --- | --- | --- | --- | --- | --- |
| `tests.rs:create_never_clobbers_a_concurrent_writer_at_the_chosen_id` | If an external writer takes the allocated create id before installation, both contents survive and the Store retries with a suffix | Data safety; no-overwrite create semantics | Fast | `notes::persistence::tests::create_retries_without_clobbering_a_concurrent_writer` | Pass (1) | Pass (1) | Deterministic install-window seam is local to note persistence |
| `tests.rs:the_create_path_registers_no_watcher_suppression` | Current main does not invoke the raw `BeforeWrite` hook at all for a brand-new create, including collision retries, so the desktop projection cannot suppress the external winner's event | Watcher/data-safety callback contract + exact assertion; rejected Decision 1 | Fast | `notes::persistence::tests::public_create_never_invokes_before_write` plus create-retry test and callback-free `persistence::create` signature | Pass (1) | Pass (1) | Exact no-callback behavior preserved |
| `tests.rs:a_divergent_backup_is_parked_visibly_and_never_resurrects_a_deleted_note` | A terminal divergent atomic-write backup becomes a visible recovered note and can never later resurrect the deleted canonical note | Bootstrap recovery/data safety | Fast | `bootstrap::recovered_notes::tests::divergent_backup_becomes_visible_and_cannot_resurrect_the_canonical_note` | Pass (1) | Pass (1) | |
| `tests.rs:parking_a_recovered_backup_never_clobbers_a_concurrent_writer` | Recovery never overwrites a concurrently created recovered-name note; it suffixes and preserves both | Recovery no-overwrite safety | Fast | `bootstrap::recovered_notes::tests::recovered_note_retries_around_a_concurrent_writer` | Pass (1) | Pass (1) | |
| `tests.rs:re_parking_after_a_crash_does_not_duplicate_the_recovered_note` | Re-running recovery after park-link installation but before cleanup finishes cleanup without creating a duplicate | Recovery crash idempotence | Fast | `bootstrap::recovered_notes::tests::interrupted_repark_finishes_cleanup_without_duplication` | Pass (1) | Pass (1) | |
| `tests.rs:the_park_guard_does_not_confuse_a_similarly_named_note` | Recovery recognizes only exact/numeric variants it could have created, not a similarly prefixed user note | Recovery identity safety | Fast | `bootstrap::recovered_notes::tests::idempotency_guard_ignores_similarly_prefixed_user_notes` | Pass (1) | Pass (1) | Pure matcher also has a focused `paths.rs` guard |
| `tests.rs:a_failed_backup_unlink_in_the_guard_retains_the_sidecar` | If cleanup cannot unlink an already-parked backup, it retains the sidecar and surfaces a warning so bootstrap can retry | Recovery failure durability | Fast | `bootstrap::recovered_notes::tests::failed_cleanup_retains_the_sidecar_and_surfaces_a_warning` | Pass (1) | Pass (1) | Platform-gated; executes with DAC probe |
| `tests.rs:a_recovered_note_keeps_its_subfolder` | A recovered subfolder note stays in that subfolder | Recovery layout preservation | Fast | `bootstrap::recovered_notes::tests::recovered_note_stays_in_its_subfolder` | Pass (1) | Pass (1) | |
| `tests.rs:bootstrap_migrates_txt_collisions_once_before_returning_the_snapshot` | Bootstrap migrates root `.txt` notes once, collision-suffixes imports, writes the sentinel, and returns the migrated notes in the same snapshot | Migration/bootstrap contract | Acceptance | `public_contract::bootstrap_migrates_text_before_snapshot_and_only_once` | Pass (1) | Pass (1) | |
| `tests.rs:bootstrap_seeds_only_a_truly_empty_vault` | Bootstrap seeds Welcome exactly once only when no Markdown note exists | First-run product behavior | Acceptance | `public_contract::bootstrap_seeds_only_an_empty_vault` | Pass (1) | Pass (1) | |
| `tests.rs:snapshot_preserves_nested_markdown_layout_and_ignores_hidden_entries` | Snapshot preserves note ids/titles/folders/tags and empty folder ancestry while excluding hidden and non-note files | Snapshot product contract | Acceptance | `public_contract::snapshot_and_inventory_project_the_visible_markdown_vault` | Pass (1) | Pass (1) | Preview/tag rules remain delegated to model |
| `tests.rs:watcher_paths_are_registered_before_the_corresponding_disk_mutation` | A write reports its changed path and a subsequent rename reports its rename plan (including backlink paths) before that corresponding operation mutates disk | CRITICAL ordering rule + current assertions | Acceptance | `public_contract::rename_reports_its_complete_plan_before_the_first_disk_change` | Pass (1) | Pass (1) | Decision 4 has an additional save-plan regression |
| `tests.rs:rename_is_one_operation_that_moves_content_and_rewrites_resolvable_links` | A note rename atomically returns the final rename and rewrites self-links and backlinks while removing the old id | Note workflow/mutation completeness | Acceptance | `public_contract::save_creates_or_updates_and_returns_complete_rename_and_backlinks` | Pass (1) | Pass (1) | |
| `tests.rs:rename_never_overwrites_a_case_or_unicode_colliding_destination` | Rename preserves both notes when the wanted id collides by case/normalization, suffixing where the filesystem can represent both | Cross-platform collision safety | Fast | `notes::relocate::tests::rename_never_overwrites_a_cross_platform_collision` | Pass (1) | Pass (1) | |
| `tests.rs:conditional_flush_does_not_resurrect_or_overwrite_a_changed_note` | Conditional flush reports missing/changed/written distinctly, writes only on exact expected content, and returns a mutation only for the write | Draft data safety + product result | Acceptance | `public_contract::conditional_writes_preserve_missing_and_changed_notes` | Pass (1) | Pass (1) | |
| `tests.rs:create_if_absent_creates_when_missing` | Atomic create-if-absent creates complete requested content when missing | Dirty-draft edit-wins behavior | Fast | `notes::conditional_write::tests::create_if_absent_creates_complete_content_when_missing` | Pass (1) | Pass (1) | |
| `tests.rs:create_if_absent_never_clobbers_existing` | Atomic create-if-absent returns Existed and preserves an existing writer's bytes | Dirty-draft anti-clobber behavior | Fast | `notes::conditional_write::tests::create_if_absent_preserves_an_existing_writer` | Pass (1) | Pass (1) | |
| `tests.rs:create_if_absent_rejects_path_traversal` | Atomic create-if-absent rejects traversal and creates nothing outside the vault | CRITICAL path safety | Fast | `notes::conditional_write::tests::create_if_absent_rejects_traversal` | Pass (1) | Pass (1) | Core remains canonical |
| `tests.rs:create_if_absent_leaves_no_temp_or_partial` | Both Created and Existed paths leave complete content and no temporary litter | Atomic-file safety | Fast | `notes::conditional_write::tests::create_if_absent_leaves_no_partial_or_temporary_file` | Pass (1) | Pass (1) | |
| `tests.rs:bootstrap_succeeds_and_seeds_even_when_search_cannot_start` | Search-index startup failure is a warning; bootstrap/seed/snapshot still succeed and search degrades to empty results | M1/search availability contract | Acceptance | `public_contract::bootstrap_is_not_gated_by_search_startup` | Pass (1) | Pass (1) | |
| `tests.rs:a_failed_source_removal_during_rename_leaves_no_duplicate` | If no-replace destination linking succeeds but source removal fails, rename fails with source preserved and destination removed | Move transaction rollback safety | Fast | `move_transaction::tests::failed_source_removal_undoes_the_destination_link` | Pass (1) | Pass (1) | |
| `tests.rs:search_engine_start_failure_self_heals_after_cooldown` | Failed search startup degrades safely, does not retry inside 15 seconds, and lazily retries successfully after cooldown | Search lifecycle contract/spec | Fast | `search_lifecycle::tests::failed_start_retries_only_after_the_cooldown` | Pass (1) | Pass (1) | Test seam remains owner-local |
| `tests.rs:deleting_a_folder_moves_notes_up_with_collisions_before_removing_the_tree` | Folder delete moves all descendant notes to the parent, preserves depth, suffixes collisions, rewrites backlinks, returns every rename, then removes the tree | Folder-delete product semantics/mutation completeness | Acceptance | `public_contract::folder_delete_moves_up_relinks_and_returns_complete_mutation` | Pass (1) | Pass (1) | |
| `tests.rs:destructive_operations_refuse_the_vault_root_and_traversal` | Folder deletion rejects root and traversal forms without changing vault or outside paths | CRITICAL destructive path safety | Acceptance | `public_contract::folder_delete_refuses_root_and_traversal` | Pass (1) | Pass (1) | Six cases reconciled in one table-driven promise |
| `tests.rs:mutations_feed_the_same_background_search_owner` | Committed writes become searchable and committed deletes disappear through the Store-owned index | Search ownership/consistency | Acceptance | `public_contract::committed_and_external_mutations_feed_the_owned_search` | Pass (1) | Pass (1) | Real Tantivy boundary |
| `tests.rs:reset_removes_every_vault_entry_but_never_the_vault_directory` | Reset removes notes, folders, images, and hidden app data while preserving an empty vault directory | Destructive reset Store contract | Acceptance | `public_contract::reset_clears_all_entries_and_preserves_the_root` | Pass (1) | Pass (1) | Callback compatibility has a separate owner-local guard |

### Ledger reconciliation totals

| Classification | Legacy promises/cases | Final guards | Status |
| --- | ---: | ---: | --- |
| Fast | 15 | 15 named owner-local guards | Pass |
| Acceptance | 11 | 11 named public-contract guards | Pass |
| Core | 0 | 0 | Pass; lower canonical rules remain dependencies but every legacy Store test catches a Store-owned integration/safety failure |
| Obsolete | 0 | N/A | Pass; no legacy promise was discarded as private-only |
| Follow-up | 0 | 0 | Pass; no known promise lacks an available test seam |

Reconciliation: 26 discovered `#[test]` functions = 26 ledger rows, with no parameterized cases
omitted. Baseline `cargo test -p futo-notes-store -- --list` reported 26 tests and 0 benchmarks;
the execution baseline reported 26 passed, 0 failed, 0 ignored, 0 measured, 0 filtered.

## Ownership and lifecycle design

### Responsibility/state matrix

| Responsibility | Mutable/in-flight state | Lifecycle | Stateless operation | Intended owner/module |
| --- | --- | --- | --- | --- |
| Vault identity/root | `LocalNoteStore.root` immutable after construction | One instance per configured vault | Path access | `LocalNoteStore` in `local_note_store.rs` |
| Workflow serialization | `LocalNoteStore.gate: Mutex<()>` | Held across each complete mutation decision/commit/result | None | `LocalNoteStore` in `local_note_store.rs` |
| Pre-write callback | `LocalNoteStore.before_write` immutable dependency | Same lifetime as Store; invoked by workflow owners under gate | Callback receives explicit complete plan | Owned/composed by `LocalNoteStore`; used by `notes/*`, `folders/*`, `bootstrap/*`, `reset.rs` |
| Search engine/config/retry | `LocalNoteStore.search: SearchLifecycle`, whose private field is `Mutex<SearchState>` | One engine/config/retry timestamp per Store; lazy cooled recovery | Lifecycle methods accept the aggregate's sole root explicitly | `SearchLifecycle` subresource in `search_lifecycle.rs`, owned once by `LocalNoteStore` |
| Public action composition | No additional state | Locks once, calls one named capability, publishes committed changes to owned search, returns public result | Thin orchestration | `local_note_store.rs` |
| Public semantic records/callback contract | None | Stable package boundary | Types/traits only | `contract.rs` re-exported by `lib.rs` |
| Visible vault projection | None | Per-call filesystem read | Scan/metadata/snapshot/inventory/body projection | `vault_projection.rs` |
| Safe Store paths and collision allocation | None | Per-call filesystem read | Validate/resolve/allocate | `paths.rs` |
| Bootstrap sequence | No ambient state | Runs under Store gate; recovery → migration → seed → snapshot | Named sub-capabilities | `bootstrap/mod.rs` |
| Recovered-note parking | Test-only local fault-injection seam only | One recovery sweep invocation | No-replace/idempotent recovery transaction | `bootstrap/recovered_notes.rs` |
| Legacy text migration | None | One sentinel-controlled run | Root `.txt` import + sentinel | `bootstrap/text_migration.rs` |
| Note persistence | No ambient state; test-only install-window seam stays local | Called under Store gate | Read/exists/create/write/atomic install | `notes/persistence.rs` |
| Conditional note persistence | None | Called under Store gate | Compare-and-write and create-if-absent | `notes/conditional_write.rs` |
| Note deletion | None | Called under Store gate | Injected removal policy and ancestor pruning | `notes/delete.rs` |
| Editor save workflow | None | Called once under Store gate | Prospectively plan content/final-id/relinks, then commit one complete workflow | `notes/save.rs` |
| Note relocation | None | Called under Store gate | Rename/move planning and committed mutation composition | `notes/relocate.rs` |
| Backlink rewrite planning/application | None | Per relocation/folder workflow | Model-owned rewrite over explicit vault/mappings | `backlinks.rs` |
| No-replace multi-file move/rollback | None | One transaction under Store gate | Move sequence, rollback, empty-parent pruning | `move_transaction.rs` |
| Folder create/rename/delete | None | Each called once under Store gate | Separate resource workflows | `folders/{create,rename,delete}.rs` |
| Full vault reset | None | One destructive workflow under Store gate | Plan every durable-file removal, clear all entries, preserve root | `reset.rs` |
| Search-change publication | No state beyond Store-owned search mutex | After committed operations; external changes on observation | Internal `Committed<T>` carries result + actual `FileChange`s | `committed.rs` + `LocalNoteStore::finish` |

### Binding Gate A target tree

Once approved, this tree is a first-compile constraint. The complete skeleton is created before
substantive implementation; every first-green behavior lands directly in its listed owner. No
production/test warehouse or wholesale move of `lib.rs` is permitted, and Gate B cannot be used to
defer any owner below.

| Target path | Responsibility | Dependencies | State/lifecycle | Expected size/risk | Implementation provenance |
| --- | --- | --- | --- | --- | --- |
| `src/lib.rs` | Crate/module map and intentional public re-exports only | Internal modules | None | ~30–60 lines; low | **New facade**, not copied center |
| `src/contract.rs` | Frozen public records, enums, callback trait, no-op hook, constant/search re-exports | model/search/serde | None | ~150–210; medium compatibility risk | **Rewrite from captured contract**, field/signature exact |
| `src/local_note_store.rs` | `LocalNoteStore` fields/constructors and thin public action orchestration; sole aggregate/workflow owner | All named Store capabilities through concrete imports | Owns root, callback, gate, and one search-lifecycle subresource; no workflow algorithms | ~250–360; high drift risk, enforced by per-method responsibility audit | **Rewrite from contract**; never move old center |
| `src/committed.rs` | Private internal result carrying a public result plus actual committed search changes | `FileChange` | None | ~25–50; low | **New focused internal contract** used by independent workflow owners |
| `src/paths.rs` | Safe note/folder paths and deterministic collision allocation/variant recognition | core/model/vault projection | None | ~90–130 incl. tests; high data-safety risk | **Reuse as already conforming**; current 74-line module has one responsibility and correct inward dependencies |
| `src/vault_projection.rs` | Visible Markdown-tree scan and projection to bodies/metadata/snapshot/inventory | core/model/Rayon/WalkDir/contract | None | ~160–230 incl. tests; medium | **Reuse as already conforming** from current focused `vault.rs`, renamed precisely; no algorithmic warehouse move |
| `src/search_lifecycle.rs` | Start/query/status/retry/rescan/change-notification lifecycle | futo-notes-search; root passed explicitly | Historical Gate A shape placed `SearchState` in the aggregate; superseded by the separately user-approved `SearchLifecycle` subresource below | ~170–240 incl. retry tests; high lifecycle risk | **Rewrite from contract** |
| `src/bootstrap/mod.rs` | Ordered bootstrap orchestration and same-run result composition | recovered notes, text migration, note content, vault projection | None; called under Store gate | ~70–110; high ordering risk | **Rewrite from contract** |
| `src/bootstrap/recovered_notes.rs` | Safely park divergent atomic-write backups as visible recovered notes | core recovery records, paths, vault projection, committed changes | Test-only local install-window seam; no production state | ~180–260 incl. 7 tests; high data-safety risk | **Rewrite from contract**, not lifted private methods |
| `src/bootstrap/text_migration.rs` | One-time root `.txt` migration and sentinel compatibility | core atomic rename/write, paths/contract | None | ~100–150 incl. tests; medium migration risk | **Rewrite from contract** |
| `src/notes/mod.rs` | Note capability module map only | Child modules | None | ~10–25; low | **New module facade** |
| `src/notes/content.rs` | Historical Gate A grouping for read/exists/create/write/conditional/create-if-absent/delete workflows | core atomic I/O, paths, vault projection, callback/committed contract | No production lifecycle | Superseded after implementation by the three separately approved capability files below | **Rewrite from contract**, then user-approved split |
| `src/notes/save.rs` | Prospectively plan body, final id, self-link, and backlink effects, emit one complete pre-write plan for non-create saves, then commit update/relocation; new-note saves retain the no-callback create path | content + relocate + backlinks | None; one call under Store gate | ~90–140 incl. tests; high ordering risk | **Rewrite from contract** under approved Decision 4 and rejected Decision 1 |
| `src/notes/relocate.rs` | Note rename/move planning, collision resolution, relinks, and complete result composition | paths, backlinks, move transaction, vault projection | None | ~150–220 incl. tests; high data-safety risk | **Rewrite from contract** |
| `src/folders/mod.rs` | Folder capability module map only | Child modules | None | ~10–25; low | **New module facade** |
| `src/folders/create.rs` | Safe folder creation with the approved case-insensitive sibling hard guard and `folder already exists` error | model/path/vault projection | None | ~50–90 incl. tests; medium | **Rewrite from contract/spec** under approved Decision 3 |
| `src/folders/rename.rs` | Folder rename plan/commit/relinks/warnings | paths, backlinks, core temp rename, vault projection | None | ~130–200 incl. tests; high | **Rewrite from contract** |
| `src/folders/delete.rs` | Non-destructive move-up planning, collision allocation, rollback-before-cleanup, injected removal policy | paths, backlinks, move transaction, vault projection | None | ~150–230 incl. tests; high | **Rewrite from contract** |
| `src/backlinks.rs` | Compute and apply model-owned wikilink rewrites for explicit id mappings | model + vault projection + core atomic write | None | ~100–160 incl. tests; high completeness risk | **Rewrite from contract** |
| `src/move_transaction.rs` | Portable no-replace file moves, case-only temp hop, reverse rollback, empty-parent pruning | core/path/fs | None | ~130–210 incl. tests; high data-safety risk | **Rewrite from contract** |
| `src/reset.rs` | Full-vault removal workflow and root preservation; retain current Markdown-only callback planning while deleting every vault entry | vault projection/fs/callback/committed | None | ~60–100 incl. tests; high destructive risk | **Rewrite from contract** with rejected Decision 5 preserving callback coverage |
| `tests/public_contract.rs` | Coherent black-box Store boundary across lifecycle/capabilities | Public crate API only + real FS/search | Test-owned temp roots only | Current 444 lines; review for duplication after co-located tests, but no split by private modules | **New Stage-1 acceptance suite**, already green on old code |
| `src/tests.rs` | No final owner | N/A | N/A | Must be 0/deleted before Gate B | **Delete after all 26 rows have named replacement guards** |

Dependency direction is fixed: `lib.rs` → `local_note_store.rs`/`contract.rs`; the facade composes
owner-local capability modules; capabilities depend inward on `contract`, `committed`, `paths`, and
external core/model/search primitives. No capability imports Tauri, FFI, Swift, Kotlin, TypeScript,
or another capability's private tests. No module owns ambient mutable production state.

### User-approved refined target rows

These rows supersede only the historical Gate A search-state placement and `notes/content.rs`
grouping. They were approved from observed implementation evidence after Gate C; all other Gate A
owners, responsibilities, semantic freezes, and dependency directions remain binding.

| Final path | Responsibility | Dependencies | State/lifecycle | Provenance |
| --- | --- | --- | --- | --- |
| `src/local_note_store.rs` | Aggregate fields/constructors and public workflow orchestration | Concrete Store capabilities | Sole root/callback/workflow-gate owner; owns one `SearchLifecycle` | Existing rewritten aggregate, narrowed |
| `src/search_lifecycle.rs` | Search locking, engine/config/retry state, cooled startup, query/status/rescan/publication | futo-notes-search; sole root passed per call | One private `Mutex<SearchState>`; no root identity or workflow gate | Existing lifecycle operations encapsulated into the user-approved subresource |
| `src/notes/persistence.rs` | Read/exists/create/write/atomic install and write validation | core atomic I/O, paths, vault projection, committed contract | Stateless; test-only install-window hook remains local | Split from the contract-rewritten content capability |
| `src/notes/conditional_write.rs` | Compare-and-write and atomic create-if-absent | persistence, core no-replace create, contract | Stateless | Split from the contract-rewritten content capability |
| `src/notes/delete.rs` | Injected note removal and empty-ancestor pruning | paths, move transaction, contract | Stateless | Split from the contract-rewritten content capability |
| `src/test_support.rs` | Manual temporary-vault and callback-recording fixtures | Test-only std/contract imports | `cfg(test)` only; no production state and no promise tests | New focused test support with nine independent unit-module consumers |

## Compatibility, generated artifacts, comments, and tests

### Compatibility and generated-artifact disposition

| Surface/artifact | Classification | Supported contract | Evidence | Disposition |
| --- | --- | --- | --- | --- |
| Store exported types, fields, enum variants, methods, generics, callback, and string errors | Shipped Rust semantic contract | Yes | Complete surface table + FFI/Tauri consumers | Preserve exactly unless an individual decision above is approved; final semantic diff required |
| Tauri `local_notes_*` commands and serialized shapes | Shipped IPC/application contract | Yes | desktop-rust.md + `localNoteStore.ts` + Tauri tests | No rename/signature/shape change; no create/reset callback expansion |
| FFI `NoteStore`, records, `NoteError`, `FlushOutcome`, `CreateOutcome`, search methods | Shipped cross-language semantic contract | Yes | FFI source + Swift/Kotlin consumers | Preserve actions/data/errors; Store rewrite remains below projection |
| Generated Swift/Kotlin UniFFI bindings and native libraries | Generated artifact | Generated bytes/checksums are not separately supported; semantic API is | Generated directories are gitignored and root M8/M9 | Never hand-edit; rebuild/regenerate both platforms if an FFI-visible source change occurs |
| Shared TypeScript `LocalNoteStore`, `LocalNoteMutation`, bootstrap/search shapes | Shipped app boundary | Yes | `localNoteStore.ts`, Tauri adapter, notes contract test | Preserve; TypeScript remains projection/cache consumer, not Store engine |
| Markdown filenames/folders, migration sentinel, recovery sidecars | Persisted compatibility | Yes | Specs, current implementation, recovery/migration tests | Preserve exact interpretation and safe migration behavior |
| Tantivy index directory contents | Generated/rebuildable artifact | No byte/layout compatibility promise | search.md; engine owns format | Preserve owned lifecycle and rebuild behavior, not index bytes |
| Current private helper/module names and test hooks | Obsolete internal mechanism after replacement | No | No external imports; promise ledger maps behavior | Delete with old center; no forwarding aliases |
| `Cargo.toml` dependencies | Internal build configuration | Only dependencies with final runtime/test consumers | Current dependency audit | Retain core/model/search/serde/Rayon/WalkDir while used; remove any proven unused dependency at Gate C |

### Comment disposition

| Comment group/path | Keep | Move to spec | Move to learning | Delete | Reason |
| --- | --- | --- | --- | --- | --- | --- |
| Concise callback order, no-replace, rollback, crash-idempotence, retry, and shell-caller obligations | Yes, beside the exact operation | Only if it states product acceptance criteria | Historical alternatives/incidents move here | Narrative portions | These are non-obvious why/safety/order/lifecycle constraints that names/types cannot carry |
| Product behavior paragraphs (folder delete semantics, reset scope, search availability) | No long source duplication | Yes, existing applicable spec lines remain authority | Rewrite discoveries only | Delete from production after names/structure express sequence | Product contract belongs in specs |
| Incident labels and design diary (`A1`, `B3`, `C2`, `D2`, `PKT-10`, “banked follow-up”, “adjudicated”) | No | No | Yes, concise durable rationale if still useful | Delete from production | Historical provenance is not local implementation guidance |
| Doc comments that merely restate a precise public method/type/variant name | No | No | No | Yes | Public visibility alone is not justification |
| Tool/compiler annotations and `#[cfg(test)]` intent | As required | No | No | Only if obsolete | Tool constraints cannot be carried by names |
| Test section/navigation comments | Only when they distinguish substantial phases or staged failure order | No | No | Per-assertion narration | Tests should primarily explain promises through names |

The complete retained/added changed-production comment census is required before Gate B.

### Test placement disposition

| Promise group | Owning layer | Planned test location | Distinct failure class | Disposition |
| --- | --- | --- | --- | --- |
| Cross-capability public actions/results/lifecycle | Assembled Store boundary | `tests/public_contract.rs` | Detects broken public composition and real FS/search integration | Retain the 13 coherent tests; do not mirror private tree |
| Safe path/collision allocation | Store path capability | Inline `paths.rs` tests | Pure/private capability boundary with direct deterministic inputs | Move/rewrite relevant Fast promises locally |
| Search retry state | Store search lifecycle | Inline `search_lifecycle.rs` tests | Deterministic retry/cooldown state not practical through public wall clock | Rebuild one focused local seam; public suite keeps real-engine integration |
| Recovered-note parking | Store bootstrap recovery | Inline `bootstrap/recovered_notes.rs` tests | Fault injection/crash ordering/no-replace failures | Rebuild 7 Fast promises locally |
| Note atomic install/persistence | Store note persistence | Inline `notes/persistence.rs` tests | Concurrent allocation/install and no-callback creation fault windows | Rebuild Fast promises locally |
| Conditional note persistence | Store conditional-write capability | Inline `notes/conditional_write.rs` tests | Create-if-absent no-clobber, traversal, and no-partial guarantees | Rebuild Fast promises locally |
| Shared unit fixtures | Store test support | `src/test_support.rs` contains fixtures but no tests | Removes duplicated setup without centralizing promises | Share only the manual temp-root and callback recorder; retain public integration fixture independently |
| Note move/rollback | Store relocation transaction | Inline `notes/relocate.rs` and `move_transaction.rs` tests | Failure injection and collision rollback | Rebuild Fast promises locally |
| Folder resource policies | Store folder owners | Inline `folders/*.rs` tests plus public folder workflows | Pure planning/failure injection versus assembled result | Co-locate; avoid duplicate broad cases |
| Lower canonical filename/title/tag/wikilink rules | core/model | Existing core/model conformance suites | Detects canonical rule drift | Store tests assert delegation/integration only; do not copy rule cases |
| Desktop watcher suppression projection | Tauri adapter | Existing inline `local_notes.rs`/watcher tests | Detects adapter mapping not visible in Store-only callback test | Retain unchanged; rejected Decision 1 adds no `Created` variant |
| TypeScript cache application | Notes feature | Existing `notes.contract.test.ts` | Detects incomplete consumer projection | Retain; no duplicate Store rules |
| Legacy `src/tests.rs` warehouse | None | None | None beyond mapped promises | Delete only after all 26 rows reconcile to exact guards |

## Gate B implementation evidence

### Actual tree versus approved tree at Gate B

At Gate B, the production/test path set exactly matched the approved Gate A target tree. There were no
extra production warehouses, forwarding modules, compatibility aliases, or missing target owners.
`src/tests.rs` and `src/vault.rs` are deleted. `lib.rs` is a 21-line crate facade;
`local_note_store.rs` is a 302-line lifecycle/public-orchestration owner and contains no bootstrap,
filesystem transaction, backlink, folder, recovery, migration, projection, reset, or search-engine
algorithm.

| Path | Total lines | Production | Test | One responsibility |
| --- | ---: | ---: | ---: | --- |
| `src/lib.rs` | 21 | 21 | 0 | Crate module map and intentional public re-exports |
| `src/contract.rs` | 102 | 102 | 0 | Frozen public semantic records, enums, callback, and re-exports |
| `src/local_note_store.rs` | 302 | 302 | 0 | Sole Store lifecycle/state owner and thin public orchestration |
| `src/committed.rs` | 40 | 40 | 0 | Private committed-result/change carrier |
| `src/paths.rs` | 96 | 75 | 21 | Safe Store paths and collision allocation |
| `src/vault_projection.rs` | 175 | 131 | 44 | Visible Markdown vault projection |
| `src/search_lifecycle.rs` | 176 | 112 | 64 | Operations over Store-owned search state and retry policy |
| `src/bootstrap/mod.rs` | 52 | 52 | 0 | Recovery → migration → seed → snapshot orchestration |
| `src/bootstrap/recovered_notes.rs` | 254 | 96 | 158 | Divergent-backup recovery and idempotent visible parking |
| `src/bootstrap/text_migration.rs` | 153 | 153 | 0 | One-time root `.txt` migration |
| `src/notes/mod.rs` | 3 | 3 | 0 | Note capability module map |
| `src/notes/content.rs` | 348 | 221 | 127 | Atomic note content and conditional/create/delete workflows |
| `src/notes/save.rs` | 66 | 66 | 0 | Prospective complete-plan editor save workflow |
| `src/notes/relocate.rs` | 137 | 86 | 51 | Note rename/move planning and composition |
| `src/folders/mod.rs` | 3 | 3 | 0 | Folder capability module map |
| `src/folders/create.rs` | 80 | 41 | 39 | Safe cross-platform-unique folder creation |
| `src/folders/rename.rs` | 100 | 100 | 0 | Folder rename and descendant relink workflow |
| `src/folders/delete.rs` | 90 | 90 | 0 | Non-destructive folder move-up/delete workflow |
| `src/backlinks.rs` | 113 | 113 | 0 | Prospective and committed wikilink rewrite capability |
| `src/move_transaction.rs` | 133 | 75 | 58 | No-replace moves, rollback, and ancestor pruning |
| `src/reset.rs` | 84 | 28 | 56 | Full vault reset plus callback-compatibility guard |
| `tests/public_contract.rs` | 501 | 0 | 501 | Coherent assembled Store boundary and real FS/search integration |

At that gate, no target file exceeded its approved responsibility. The two larger files were:
`local_note_store.rs` is long because the frozen public API has 24 methods; `notes/content.rs`
contains one atomic-content capability (221 production lines) plus its fault-window tests.

User-guided Gate B extraction reduced the three reviewed workflow functions as follows:

| Workflow | Before | After | Extracted local responsibilities |
| --- | ---: | ---: | --- |
| Text migration entry point | 82 | 37 | Entry catalog, per-file planning, batch application |
| Folder delete entry point | 62 | 29 | Delete planning and collision-safe move-up mapping |
| Folder rename entry point | 51 | 24 | Rename validation/mapping plan and physical directory rename |

The helpers remain private to their existing owner modules. No ambient state, new module,
cross-owner abstraction, or dependency-direction change was introduced.

### Post-Gate-C refined actual tree

The user-approved correction changes the actual-versus-Gate-A path diff in four explicit ways:
`notes/content.rs` is replaced by three narrower stateless owners, and `src/test_support.rs` is
added as test-only fixture support. `search_lifecycle.rs` keeps its path but now owns its mutex and
retry state inside `SearchLifecycle`. This is approved refinement, not unreviewed target-tree
drift.

| Path | Total lines | Production | Test | One responsibility |
| --- | ---: | ---: | ---: | --- |
| `src/local_note_store.rs` | 281 | 281 | 0 | Sole aggregate/workflow owner and public orchestration |
| `src/search_lifecycle.rs` | 175 | 141 | 34 | Owned search mutex, engine/config/retry state, and lifecycle operations |
| `src/notes/persistence.rs` | 187 | 138 | 49 | Read/exists/create/write/atomic note persistence |
| `src/notes/conditional_write.rs` | 118 | 62 | 56 | Compare-and-write and create-if-absent |
| `src/notes/delete.rs` | 31 | 31 | 0 | Injected note removal and ancestor pruning |
| `src/test_support.rs` | 50 | 0 | 50 | Shared unit-test fixtures only; no tests or product promises |

Every other path and responsibility remains as recorded in the Gate B table. The public
`tests/public_contract.rs` suite remains an independent 501-line assembled-boundary suite with 15
individually named tests; it was not converted into or coupled to crate-private support.

The old-structure absence check
`rg -n "src/vault\.rs|src/tests\.rs|mod vault;|mod tests;" crates/futo-notes-store AGENTS.md
apps/tauri/AGENTS.md docs/spec docs/plan scripts --glob '!docs/spec/GAPS.md'`
returned no matches. The drift registry and planning-document authority reference now point to
`vault_projection.rs`.

### Implementation provenance

- Reused as already conforming: the focused algorithms from old `paths.rs` and old `vault.rs`,
  now under the precise `paths.rs` and `vault_projection.rs` owners.
- Rewritten from the captured contract: `contract.rs`, `local_note_store.rs`, search lifecycle,
  bootstrap/recovery/migration, note/folder workflows, backlinks, move transaction, and reset.
- New focused infrastructure/facades: `committed.rs`, module maps, and the public contract suite.
- No block from the old 1,153-line center was moved wholesale into a new center; legacy private
  seams and public test hooks are absent.
- Post-Gate-C refinement: `SearchLifecycle` encapsulates the already rewritten search state and
  operations; persistence, conditional-write, and deletion code was split from the already
  contract-rewritten `notes/content.rs`; test support contains fixtures only. No legacy source or
  prior rewrite was consulted or moved.

### Semantic-surface diff

The before/after public inventory contains the same two re-export groups, 11 public
records/enums/traits/types with the same fields/variants/derives/serde casing, and the same 24
`LocalNoteStore` methods with the same signatures, generics, results, and `String` error boundary.
No exported action, field, result, callback, or error was deleted or reduced.

The only product-semantic changes are the separately approved ones:

- Decision 3: duplicate sibling folder creation now returns exact `folder already exists`.
- Decision 4: non-create save emits one complete pre-write callback set before reported-path
  mutation.

Decisions 1 and 5 remain rejected and guarded: collision-allocating creation has no callback, and
reset reports visible Markdown removals while deleting every entry.

### Test placement and promise reconciliation

- The 15 Fast legacy promises are co-located with their actual owners.
- The 11 Acceptance promises remain at `tests/public_contract.rs`.
- Five additional focused tests guard the approved architecture/spec decisions: pure collision
  allocation, vault projection, Decision 3, Decision 4, and rejected Decision 5 compatibility.
- The public suite also retains two distinct assembled-boundary inventory/workflow tests that
  exercise the full frozen API rather than a private module.
- No test imports a private factory solely for access, and `src/tests.rs` is gone.

The default Store command executes 35 meaningful tests: 20 owner-local + 15 public contract,
with 0 ignored. The full workspace discovers 368 tests: 336 passed and 32 intentionally ignored
(3 core perf, 1 search perf, 25 isolated-server, 2 SSE-server, 1 OS secret-store).

### Complete changed-production comment census

| Path:line | Comment | Information beyond names/types/structure/specs | Disposition |
| --- | --- | --- | --- |
| `src/lib.rs:1` | `//! One durable owner for the local Markdown vault and its derived search index.` | States the crate-level ownership boundary that the module declarations alone do not identify | Keep |
| `src/paths.rs:35` | `/// Restricts recovery idempotency to names the collision allocator can mint.` | Explains the safety reason for rejecting similarly prefixed user notes | Keep |

No other changed production source comment remains. Product behavior lives in specs; historical
rewrite rationale lives in this ledger.

### Accounting

The required accounting script cannot consume a directory containing tracked-but-deleted files in
the worktree, so the final command passed the current path list explicitly:

`rg --files crates/futo-notes-store | sort | xargs
/Users/mason/.codex/skills/guided-contract-rewrite/scripts/account_scope.py --repo .
--format markdown --largest 30`

Its classification was manually inspected. Baseline was 1,326 production / 675 test lines; first
green was 1,816 production / 1,119 test lines, and the user-guided Gate B extraction is 1,910
production / 1,119 test lines. Relative to baseline, production increased by 584 lines (+44.0%)
and tests by 444 (+65.8%). The additional 94 Gate B lines name planning data and cohesive local
operations so the three longest workflow entry points read as orchestration. The overall increase
buys the approved ownership tree, explicit prospective/committed workflow separation, co-located
fault-window coverage, and a real public contract gate; it is not presented as a code-reduction
result.

The same command after the post-Gate-C correction reports 1,922 production / 998 test lines across
25 Rust files, with `Cargo.toml` also included in the input set. Production rises by 12 lines
versus Gate B because the stateful search boundary and three note capabilities now have explicit
module seams. Test code falls by 121 lines because nine unit modules share the 50-line `cfg(test)`
fixture owner instead of repeating temporary-vault scaffolding. Relative to baseline, the
corrected tree is +596 production lines (+45.0%) and +323 test lines (+47.9%). The public 15-test
suite and all 26 legacy promise dispositions are unchanged.

### Verification at first green

| Command | Result |
| --- | --- |
| `cargo test -p futo-notes-store -- --nocapture` | 35 passed; 0 failed/ignored |
| `cargo test -p futo-notes-store -- --list` | 35 tests; 0 benchmarks |
| `cargo test -p futo-notes-ffi` | 1 passed; zero-test bindgen/doc targets |
| `mkdir -p dist && cargo test -p futo-notes-tauri --lib` | 26 passed; 1 unrelated OS-keyring test ignored |
| `pnpm exec vitest run src/features/notes/notes.contract.test.ts` | 7 passed |
| `just test-rust-full` | 336 passed; 32 intentionally ignored |
| `pnpm exec tsc --noEmit \| head -30` | Pass; no diagnostics |
| `just arch-gate` | Pass: reachability, platform discipline, generated bridge, drift, debt ratchet, sync contract |
| `cargo clippy -p futo-notes-store --all-targets --no-deps -- -D warnings` | Pass |
| `cargo fmt -p futo-notes-store -- --check` | Pass |
| `cargo check -p futo-notes-store` | Pass |
| `just spec-gaps-check` | Pass; 12 gaps, 9 probes |
| `git diff --check` | Pass |

Resume confirmation after the second read-lease refresh:
`cargo test -p futo-notes-store` again passed 20 owner-local + 15 public tests, with 0 failures
and 0 ignored.

Post-extraction confirmation:

| Command | Result |
| --- | --- |
| `cargo test -p futo-notes-store` | 35 passed; 0 failed/ignored |
| `cargo test -p futo-notes-ffi` | 1 passed; zero-test bindgen/doc targets |
| `mkdir -p dist && cargo test -p futo-notes-tauri --lib` | 26 passed; 1 unrelated OS-keyring test ignored |
| `cargo clippy -p futo-notes-store --all-targets --no-deps -- -D warnings` | Pass |
| `cargo fmt -p futo-notes-store -- --check` | Pass |
| `just arch-gate` | Pass: reachability, platform discipline, generated bridge, drift, debt ratchet, sync contract |
| `git diff --check` | Pass |

Strict dependency-inclusive Store Clippy remains a recorded baseline/toolchain issue: it stops in
unchanged `futo-notes-search/src/indexer.rs` on `manual_clamp`. No Store finding is hidden by that
failure; Store-only all-target linting is green.

Evidence keys used by the compliance matrix:

- **GB1** — exact tree/responsibility table and actual-versus-approved diff above.
- **GB2** — `lib.rs`, `local_note_store.rs`, module maps, and sole-state-owner audit above.
- **GB3** — co-located/public test placement and 26-row promise reconciliation above.
- **GB4** — public semantic inventory diff and approved-decision list above.
- **GB5** — comments census above.
- **GB6** — old path/symbol absence search plus drift/doc reference updates.
- **GB7** — first-green command/result table above.
- **GB8** — lifecycle/order/data-safety invariant map and named tests above.
- **GB9** — accounting command, manual classification, and deltas above.
- **GB10** — dependency direction/provenance audit above; no cross-crate boundary change.

Final Gate C evidence keys:

- **GC1** — final whole-scope tree, ownership, state/lifecycle, dependency-direction, naming, and
  import audit; actual tree equals Gate A plus the three explicitly user-approved post-Gate-C
  refinement rows.
- **GC2** — final before/after semantic-surface, error, callback, persisted-layout, and generated
  boundary audit; only individually approved Decisions 2–4 changed semantics/authority wording.
- **GC3** — reconciled 26-row legacy promise ledger, invariant map, co-located test map, and
  non-vacuous 35-test Store default suite.
- **GC4** — complete two-comment production census, current specs/guidance, and old
  path/source-of-truth absence searches.
- **GC5** — Cargo/import/feature/compatibility audit: direct dependencies are unchanged and used;
  no alias, forwarding layer, old center, or test warehouse remains.
- **GC6** — focused Store checks: 35/35 tests, strict no-deps Clippy, Store formatting, check,
  spec-gap/architecture gates, and diff hygiene all pass.
- **GC7** — Rust consumers: full workspace 336 passed/32 intentionally ignored; FFI 1 passed;
  Tauri 26 passed/1 unrelated OS-keyring test ignored.
- **GC8** — TypeScript/repository consumers: notes contract 7 passed, typecheck passed, and
  `just check` passed including lint, generated checks, 788 unit tests, 341 editor tests, and Vite
  production build.
- **GC9** — generated native boundaries: iOS FFI regeneration and native build passed; Android
  FFI regeneration, JVM tests, and native assemble passed for all configured ABIs.
- **GC10** — reproducible final accounting, worktree/base/main-advance audit, final limitations,
  and final local-branch/remote-state record.
- **GC11** — post-Gate-C correction evidence: `SearchLifecycle` is the only search-state owner;
  `notes/{persistence,conditional_write,delete}.rs` are stateless; `src/test_support.rs` contains
  fixtures but no promises; the 15-test public contract suite remains independent.

## Requirement-to-evidence compliance matrix

Every applicable normative organization/refactoring checklist item, scoped MUST/MUST NOT/CRITICAL
rule, spec requirement, base rewrite gate, and guided safeguard is copied here as a separately
verifiable row. The detailed table preserves the Gate A plan and Gate B implementation history.
Its final two columns are the placeholders recorded at Gate B, not the final Gate C disposition.
The mechanically complete Gate C resolution immediately after the table contains only `Pass` and
justified `N/A`.

| Source + section | Requirement | Applies? / N/A reason | Gate A planned evidence | Gate B implementation evidence | Gate C placeholder at Gate B | Gate B status |
| --- | --- | --- | --- | --- | --- | --- | --- |
| Org/refactor checklist — Structure | Code grouped under owning feature/resource/provider | Applicable | Entire target tree is under Store and split by vault/search/bootstrap/note/folder owners | GB1, GB2, GB3, GB6, GB10 | Pending | Implemented |
| Org/refactor checklist — Structure | Cohesive capability files grouped in descriptive module folders when useful | Applicable | `bootstrap/`, `notes/`, `folders/` target groups with one responsibility per child | GB1, GB2, GB3, GB6, GB10 | Pending | Implemented |
| Org/refactor checklist — Structure | Module entry points orchestrate/expose rather than contain implementation | Applicable | `lib.rs`, `bootstrap/mod.rs`, `notes/mod.rs`, `folders/mod.rs` responsibilities and size ranges | GB1, GB2, GB3, GB6, GB10 | Pending | Implemented |
| Org/refactor checklist — Structure | Feature-private helpers remain local | Applicable | Private capabilities stay crate-local; no test-only exports | GB1, GB2, GB3, GB6, GB10 | Pending | Implemented |
| Org/refactor checklist — Structure | Shared code has real independent consumers | Applicable | `committed.rs`, `backlinks.rs`, `move_transaction.rs` each have multiple named workflows; no speculative shared module | GB1, GB2, GB3, GB6, GB10 | Pending | Implemented |
| Org/refactor checklist — Structure | API implementations delegated to route-local helpers where appropriate | N/A: Store is a Rust domain crate, not an HTTP/API route | Public Rust facade delegates to Store capability owners instead | N/A | N/A | N/A |
| Org/refactor checklist — Structure | Cross-feature domain types shared; local types remain local | Applicable | Product contract in `contract.rs`; `SearchState` and workflow internals remain owner-private | GB1, GB2, GB3, GB6, GB10 | Pending | Implemented |
| Org/refactor checklist — Structure | Tests co-located with behavior | Applicable | Fast promise-to-owner test map; only assembled public suite remains under `tests/` | GB1, GB2, GB3, GB6, GB10 | Pending | Implemented |
| Org/refactor checklist — Structure | Imports respect ownership boundaries | Applicable | Fixed inward dependency statement; no shell imports into Store | GB1, GB2, GB3, GB6, GB10 | Pending | Implemented |
| Org/refactor checklist — Structure | Concrete modules imported directly unless deliberate public facade | Applicable | `lib.rs` is only public facade; internal owners use concrete modules | GB1, GB2, GB3, GB6, GB10 | Pending | Implemented |
| Org/refactor checklist — Structure | Technical folders exist only when clearer | Applicable | Domain folders only (`bootstrap`, `notes`, `folders`); no generic helpers/utils | GB1, GB2, GB3, GB6, GB10 | Pending | Implemented |
| Org/refactor checklist — Structure | Layout not fragmented to minimize files | Applicable | Expected sizes/risks justify every file; cohesive 150–330 line capabilities retained | GB1, GB2, GB3, GB6, GB10 | Pending | Implemented |
| Org/refactor checklist — Naming | Files and exports share semantic names | Applicable | Target path/responsibility table; `vault_projection`, `search_lifecycle`, `recovered_notes` | GB1, GB2, GB10 | Pending | Implemented |
| Org/refactor checklist — Naming | Functions use precise verb-noun names | Applicable | Capability APIs will name create/write/relocate/project/park/migrate operations | GB1, GB2, GB10 | Pending | Implemented |
| Org/refactor checklist — Naming | Components use role-oriented `PascalCase` | N/A: no UI components in Store scope | Rust type naming remains covered by type row | N/A | N/A | N/A |
| Org/refactor checklist — Naming | Booleans read as claims | Applicable | Gate B naming audit of all retained/new booleans | GB1, GB2, GB10 | Pending | Implemented |
| Org/refactor checklist — Naming | Types describe domain concepts/boundary roles | Applicable | `NoteMetadata`, `MutationResult`, `FileChange`, `Committed`, `SearchState` ownership | GB1, GB2, GB10 | Pending | Implemented |
| Org/refactor checklist — Naming | No vague helper/manager/processor/data names without domain | Applicable | Binding tree contains none; final symbol search | GB1, GB2, GB10 | Pending | Implemented |
| Org/refactor checklist — Naming | File/folder names make sense unopened | Applicable | Binding target tree gives one discoverable responsibility per path | GB1, GB2, GB10 | Pending | Implemented |
| Org/refactor checklist — Naming | Clear/contractual abbreviations remain intact | Applicable | Preserve `id`, `fs` concepts and every shipped name; no cosmetic API rename | GB1, GB2, GB10 | Pending | Implemented |
| Org/refactor checklist — Components/state | Pages coordinate; children render named pieces | N/A: Store has no page/presentation layer | Equivalent facade orchestration is covered by module-entry rows | N/A | N/A | N/A |
| Org/refactor checklist — Components/state | Child components receive minimal explicit props | N/A: no components | Capability dependency explicitness covered below | N/A | N/A | N/A |
| Org/refactor checklist — Components/state | Shared state scoped to smallest provider | Applicable | Root/gate/search/callback owned only by `LocalNoteStore`; capabilities receive explicit narrow inputs | GB2, GB8, GB10 | Pending | Implemented |
| Org/refactor checklist — Components/state | Loading/error/pending states visible and intentional | Applicable for search/error states | `SearchState` explicit pending config/failure timestamp; public defaults/errors frozen | GB2, GB8, GB10 | Pending | Implemented |
| Org/refactor checklist — Components/state | State updates are immutable | N/A: no UI immutable-state framework; Rust mutation is mutex-owned domain state | Workflow result completeness/serialization rows govern mutation | N/A | N/A | N/A |
| Org/refactor checklist — Components/state | Effects synchronize with external systems and clean up | Applicable | Search runtime lifecycle and filesystem transactions have explicit owners/rollback | GB2, GB8, GB10 | Pending | Implemented |
| Org/refactor checklist — Functions/boundaries | Separate pure transformations from effects when clearer/testable | Applicable | `paths`, `vault_projection`, `backlinks` planning separated from workflow commits | GB1, GB2, GB8, GB10 | Pending | Implemented |
| Org/refactor checklist — Functions/boundaries | Parent functions are coherent narratives at one abstraction level | Applicable | `local_note_store.rs` public methods and `bootstrap/mod.rs` are named orchestration | GB1, GB2, GB8, GB10 | Pending | Implemented |
| Org/refactor checklist — Functions/boundaries | Dense policies/multi-step branches use descriptive helpers | Applicable | Backlinks, collision allocation, recovered parking, move rollback are named owners | GB1, GB2, GB8, GB10 | Pending | Implemented |
| Org/refactor checklist — Functions/boundaries | Simple branches stay inline when extraction adds indirection | Applicable | Size/responsibility audit will reject trivial one-function wrappers | GB1, GB2, GB8, GB10 | Pending | Implemented |
| Org/refactor checklist — Functions/boundaries | Helpers not created for symmetry/LOC/purity alone | Applicable | Every target module has stable contract/risk/change axis; Gate B per-file audit | GB1, GB2, GB8, GB10 | Pending | Implemented |
| Org/refactor checklist — Functions/boundaries | Multi-step operations read top to bottom | Applicable | Bootstrap, save, folder delete, move transaction owners explicitly preserve sequence | GB1, GB2, GB8, GB10 | Pending | Implemented |
| Org/refactor checklist — Functions/boundaries | Required async work is awaited | N/A: Store API is synchronous; search background scheduling belongs to search collaborator | Background intent/lifecycle remains explicit | N/A | N/A | N/A |
| Org/refactor checklist — Functions/boundaries | Inputs validated at trust boundaries | Applicable | `paths.rs` remains mandatory boundary for note/folder ids; public tests cover traversal | GB1, GB2, GB8, GB10 | Pending | Implemented |
| Org/refactor checklist — Functions/boundaries | Low-level errors gain context; boundary errors translate safely | Applicable | String error/warning contract frozen; owner tests cover recovery/cleanup context | GB1, GB2, GB8, GB10 | Pending | Implemented |
| Org/refactor checklist — Functions/boundaries | External data normalized to application shapes | Applicable | core/model/search outputs projected into Store-owned records at contract/vault boundary | GB1, GB2, GB8, GB10 | Pending | Implemented |
| Org/refactor checklist — Functions/boundaries | Classes only when instance semantics justify them | Applicable by Rust analogue | `LocalNoteStore` alone is stateful because per-vault mutex/search lifecycle justify an instance | GB1, GB2, GB8, GB10 | Pending | Implemented |
| Org/refactor checklist — Comments/specs | Product behavior/acceptance criteria live in specs | Applicable | Comment disposition moves product paragraphs out and keeps specs authoritative | GB5, GB6 | Pending | Implemented |
| Org/refactor checklist — Comments/specs | Comments explain non-obvious intent/order/constraints/sections | Applicable | Gate A comment groups; complete Gate B census required | GB5, GB6 | Pending | Implemented |
| Org/refactor checklist — Comments/specs | Embedded operational scripts have phase/readiness comments | N/A: no operational scripts/config scripts in declared Store source | `Cargo.toml` needs no phased script commentary | N/A | N/A | N/A |
| Org/refactor checklist — Comments/specs | Comments do not restate obvious code | Applicable | Delete narrative doc comments; Gate B census reasons every survivor | GB5, GB6 | Pending | Implemented |
| Org/refactor checklist — Comments/specs | Dead code is deleted rather than commented out | Applicable | Old center/helpers/test warehouse deleted; absence search at Gate C | GB5, GB6 | Pending | Implemented |
| Org/refactor checklist — Comments/specs | Comments remain accurate | Applicable | Full changed-production census before Gate B and final diff review | GB5, GB6 | Pending | Implemented |
| Org/refactor checklist — Comments/specs | Docs/guidance/authority refs reflect moves/renames | Applicable | Update spec/ledger/source references and grep old `vault.rs`/`tests.rs` paths | GB5, GB6 | Pending | Implemented |
| Org/refactor checklist — Verification | Relevant tests pass | Applicable | Store 39, workspace 340, consumers recorded baseline; same/final expanded chain | GB1, GB4, GB6, GB7, GB9, GB10 | Pending | Implemented |
| Org/refactor checklist — Verification | Type checking passes | Applicable through TS/FFI/native consumers | Baseline `tsc` pass; final `just build` + native builds | GB1, GB4, GB6, GB7, GB9, GB10 | Pending | Implemented |
| Org/refactor checklist — Verification | Linting/formatting passes | Applicable | Targeted Rust files rustfmt; final repository-required checks, with baseline unrelated formatter debt distinguished | GB1, GB4, GB6, GB7, GB9, GB10 | Pending | Implemented |
| Org/refactor checklist — Verification | New files are in narrowest correct scope | Applicable | Binding target tree and ownership matrix | GB1, GB4, GB6, GB7, GB9, GB10 | Pending | Implemented |
| Org/refactor checklist — Verification | Feature understood by names/directories from boundary inward | Applicable | `lib.rs` → `LocalNoteStore` → named capability modules | GB1, GB4, GB6, GB7, GB9, GB10 | Pending | Implemented |
| Org/refactor checklist — Verification | Unused dependencies/obsolete internal compatibility scaffolding removed | Applicable | Cargo dependency audit + old-symbol/path absence search | GB1, GB4, GB6, GB7, GB9, GB10 | Pending | Implemented |
| Org/refactor checklist — Verification | Supported commands/keys/formats/protocols/public surfaces remain compatible unless migration documented | Applicable | Complete semantic/persisted/consumer disposition and final before/after surface diff | GB1, GB4, GB6, GB7, GB9, GB10 | Pending | Implemented |
| Root AGENTS — modifying-agent standard | Complete organization/spec/nested-instruction reads and state narrowest owner before plan/edit; reread after compaction | Applicable | Authority list + repeated read-lease record + Store owner statement | GB4, GB6, GB7, GB8, GB10 | Pending | Implemented |
| Root AGENTS §4/M6 | Note/filesystem workflows stay in Rust and are not reimplemented in TS/Swift/Kotlin | Applicable | Store target owns workflows; consumer disposition preserves projections | GB4, GB6, GB7, GB8, GB10 | Pending | Implemented |
| Root AGENTS §4.6 | Multi-domain-call workflows live in Rust, not stitched in every shell | Applicable | `notes/save.rs`, relocation/folder workflow owners; public action freeze | GB4, GB6, GB7, GB8, GB10 | Pending | Implemented |
| Root AGENTS Rust | Tauri local-note commands project the one `LocalNoteStore` in `AppState` | Applicable | Consumer inventory + unchanged Tauri state/IPC plan | GB4, GB6, GB7, GB8, GB10 | Pending | Implemented |
| Root AGENTS Rust | Store serializes every note workflow | Applicable | Sole `gate` field and orchestration plan; serialization invariant | GB4, GB6, GB7, GB8, GB10 | Pending | Implemented |
| Root AGENTS Rust | `BeforeWrite` receives every affected filename before first filesystem syscall | Applicable with approved interpretation and explicit compatibility exceptions | Approved D2/D4: complete non-create logical plans before mutation of any reported path; rejected D1/D5 preserve create no-callback and reset Markdown-only coverage | GB4, GB6, GB7, GB8, GB10 | Pending | Implemented |
| Root AGENTS Rust | Test tempdirs are manual, no `tempfile`; env tests serialize | Applicable | Public and planned tests use pid+atomic-counter temp roots; dependency audit | GB4, GB6, GB7, GB8, GB10 | Pending | Implemented |
| Root AGENTS M4/settings | Reset clears Store vault/search while shells stop sync and clear other caches first | Applicable | Reset invariant + Store/shell boundary disposition | GB4, GB6, GB7, GB8, GB10 | Pending | Implemented |
| Root AGENTS M8/M9 | Generated bindings are never hand-edited; FFI-visible changes regenerate both platforms | Applicable if final semantic source affects FFI | Generated disposition + final native build/regeneration decision | GB4, GB6, GB7, GB8, GB10 | Pending | Implemented |
| Root AGENTS M17 | Search every sibling occurrence after fixes | Applicable | Final old-symbol/path and duplicate-rule searches | GB4, GB6, GB7, GB8, GB10 | Pending | Implemented |
| Root AGENTS M18 | Run the complete verification chain and report commands/results | Applicable | Baseline table + final consumer/full-chain matrix | GB4, GB6, GB7, GB8, GB10 | Pending | Implemented |
| Root AGENTS M19 | Behavior changes update applicable specs and gap rollup | Applicable for approved Decisions 2–4 | Individual decision rows name exact docs/tests; `just spec-gaps-check` final | GB4, GB6, GB7, GB8, GB10 | Pending | Implemented |
| Root AGENTS M20 | Run builds from monorepo root; Tauri requires root `dist/` | Applicable | Baseline documented prerequisite/retry; final root commands | GB4, GB6, GB7, GB8, GB10 | Pending | Implemented |
| Root AGENTS §7 | Every logic change has a test; bug regression fails first | Applicable | All workflow rewrites mapped; approved Decisions 3 and 4 get red-first regressions; rejected D1/D5 get compatibility guards | GB4, GB6, GB7, GB8, GB10 | Pending | Implemented |
| Root AGENTS §7.4 | Full Rust workspace and dep-guard remain green for beyond-model work | Applicable | Baseline `just test-rust-full`; final full workspace + arch/dep guards | GB4, GB6, GB7, GB8, GB10 | Pending | Implemented |
| Root AGENTS M3 | Store rewrite must not alter debug/release vault-root selection | N/A: root selection is owned by Tauri/iOS/Android and no target module selects defaults | Consumer compile confirms Store accepts explicit root only | N/A | N/A | N/A |
| App spec — Notes/files | Filename is title; Markdown file bytes are note content | Applicable | Metadata/content invariants delegate to model/core; public projection tests | GB4, GB7, GB8, GB10 | Pending | Implemented |
| App spec — Where logic lives | CRUD/rules/search/indexing live in Rust with thin shells | Applicable | Ownership/consumer target maps | GB4, GB7, GB8, GB10 | Pending | Implemented |
| App spec — Render lifecycle | Search/bootstrap must not gate shell render | Applicable at Store availability boundary | Best-effort bootstrap/search invariant + public failure test | GB4, GB7, GB8, GB10 | Pending | Implemented |
| Desktop-rust spec — Ownership | Store owns durable layout, migrations, workflows, collision/relinks/conditional flush/single search lifecycle | Applicable | Binding tree covers every listed responsibility | GB4, GB7, GB8, GB10 | Pending | Implemented |
| Desktop-rust spec — Local-note IPC | Existing `local_notes_*` commands and workflow results remain stable; obsolete old commands not reintroduced | Applicable | IPC compatibility disposition + consumer suite | GB4, GB7, GB8, GB10 | Pending | Implemented |
| Desktop-rust spec — Watcher/atomicity | Mutations serialized; complete plan precedes mutation; atomic writes/temp hops/one-shot suppression preserved | Applicable | Approved D2/D4 ordering, rejected D1/D5 compatibility, owner tests, and Tauri tests | GB4, GB7, GB8, GB10 | Pending | Implemented |
| Desktop-rust spec — Safety | Validate beneath root; deterministic collision suffixes; folder move-up/rollback/root refusal | Applicable | Path/move/folder owner modules and public/fast tests | GB4, GB7, GB8, GB10 | Pending | Implemented |
| Search spec — Behavior | One on-device BM25 per Store; bootstrap background; non-empty ranked query; no shell fallback | Applicable | Search lifecycle ownership and public real-engine test | GB4, GB7, GB8, GB10 | Pending | Implemented |
| Search spec — Consistency | Every committed mutation feeds index; peer/watcher batch rescans; reset keeps same owner | Applicable | `Committed<T>`/finish design + external/reset tests | GB4, GB7, GB8, GB10 | Pending | Implemented |
| Search spec — Recovery | Start failure degrades safely and retries lazily after 15 s cooldown | Applicable | Search lifecycle state/owner-local test + public bootstrap test | GB4, GB7, GB8, GB10 | Pending | Implemented |
| List spec — Sorting/projection | Notes sort modified desc then id; nested folders/metadata remain complete | Applicable | `vault_projection.rs` reuse proof + public projection test | GB4, GB7, GB8, GB10 | Pending | Implemented |
| List spec — Note actions | Move/delete keep complete mutation, backlink rewrite, injected desktop trash/native delete, ancestor pruning | Applicable | Note relocation/content owners + public policy tests | GB4, GB7, GB8, GB10 | Pending | Implemented |
| List spec — Folder management | Create safe/unique sibling; rename descendants/relinks; delete moves up/collides/relinks/rolls back | Applicable | Folder modules; Decision 3; public/owner-local tests | GB4, GB7, GB8, GB10 | Pending | Implemented |
| Editor spec — Saving | Conditional flush never clobbers missing/changed; create-if-absent is atomic no-replace | Applicable | Note content owner + conditional public/Fast tests | GB4, GB7, GB8, GB10 | Pending | Implemented |
| Editor spec — Wikilink integrity | Rename/move rewrites self-links and backlinks across notes | Applicable | `backlinks.rs` + relocation/save/folder tests | GB4, GB7, GB8, GB10 | Pending | Implemented |
| Settings spec — Full reset | Confirmed reset deletes all vault entries while shell stops sync/credentials; next bootstrap reseeds | Applicable only to Store deletion/reseed portion | Reset/bootstrap tests; shell responsibilities explicitly remain outside | GB4, GB7, GB8, GB10 | Pending | Implemented |
| Sync spec — External local writes | Sync writes bypass workflows, so completed peer batches request one Store rescan | Applicable at Store observation surface | `observe_external_change`/`rebuild_search` freeze + search public test | GB4, GB7, GB8, GB10 | Pending | Implemented |
| Sync spec — Push-first/crypto/wire | Sync cycle ordering, crypto, payloads, tombstones remain unchanged | N/A: sync/core are explicit external collaborators and no target module touches protocol | Full workspace consumer suite guards accidental dependency impact | N/A | N/A | N/A |
| Base contract rewrite G1 | Default command executes nonzero meaningful tests | Applicable | Baseline default 39 tests; final exact count required | GB3, GB4, GB7, GB8, GB9 | Pending | Implemented |
| Base contract rewrite G2 | Every legacy test has a disposition and named guard | Applicable | 26 rows/totals complete; final guard names pending implementation | GB3, GB4, GB7, GB8, GB9 | Pending | Implemented |
| Base contract rewrite G3 | Production and test accounting separate and manually inspected | Applicable | Baseline 1,326 production/675 test with heuristic correction | GB3, GB4, GB7, GB8, GB9 | Pending | Implemented |
| Base contract rewrite G4 | Every invariant maps to a named guarding test | Applicable | Gate A invariant map with planned exact guards | GB3, GB4, GB7, GB8, GB9 | Pending | Implemented |
| Base contract rewrite G5 | Every direct consumer verified | Applicable | FFI/Tauri/TS baseline and final native/build chain | GB3, GB4, GB7, GB8, GB9 | Pending | Implemented |
| Base contract rewrite G6 | Specs and durable ledger update in same change | Applicable | This ledger + approved spec changes | GB3, GB4, GB7, GB8, GB9 | Pending | Implemented |
| Guided mandatory | Semantic surfaces classified separately from private mechanisms/generated artifacts | Applicable | Complete surface table covers every export/action/field/error/callback/mechanism/artifact | GB1–GB10 | Pending | Implemented |
| Guided mandatory | Product semantic contract frozen by default | Applicable | Explicit freeze + final before/after semantic diff | GB1–GB10 | Pending | Implemented |
| Guided mandatory | No deletion/signature/data reduction relies on absent callers | Applicable | No pruning proposed; any future change gets individual row | GB1–GB10 | Pending | Implemented |
| Guided mandatory | Non-reconstructible operation results preserved unless explicitly changed | Applicable | Field-level mutation/bootstrap/warning dispositions | GB1–GB10 | Pending | Implemented |
| Guided mandatory | Gate A target tree binding from first compile | Applicable | Skeleton-first target table; final actual-vs-approved diff | GB1–GB10 | Pending | Implemented |
| Guided mandatory | No legacy center moved wholesale | Applicable | Provenance table marks only focused `paths`/vault projection reused; center modules all rewritten | GB1–GB10 | Pending | Implemented |
| Guided mandatory | No planned capability remains in broad root/lifecycle owner at Gate B | Applicable | `local_note_store.rs` responsibility/size ceiling + per-file audit | GB1–GB10 | Pending | Implemented |
| Guided mandatory | No translated-test warehouse replaces old warehouse | Applicable | Fast owner map + coherent public suite only; `src/tests.rs` deletion | GB1–GB10 | Pending | Implemented |
| Guided mandatory | Every legacy promise has disposition and named guard | Applicable | 26-row ledger and final reconciliation totals | GB1–GB10 | Pending | Implemented |
| Guided mandatory | Comments add beyond names/types/structure/specs | Applicable | Gate A dispositions + mandatory complete Gate B census | GB1–GB10 | Pending | Implemented |
| Guided mandatory | Every architecture/refactoring checklist item evidenced | Applicable | All 51 checklist rows imported above | GB1–GB10 | Pending | Implemented |
| Guided mandatory | Every scoped safety/spec requirement guarded | Applicable | Scoped source rows + invariant-to-test map | GB1–GB10 | Pending | Implemented |
| Guided mandatory | Default/acceptance commands have meaningful nonzero coverage | Applicable | Store 39/39, public 13/13 baseline; final counts | GB1–GB10 | Pending | Implemented |
| Guided mandatory | Every consumer/generated boundary verified | Applicable | Consumer/generated disposition + command matrix | GB1–GB10 | Pending | Implemented |
| Guided mandatory | Production/test accounting separate/reproducible | Applicable | Script path/heuristic + manual baseline/final tables | GB1–GB10 | Pending | Implemented |

### Gate C compliance resolution

The Gate B evidence keys in every applicable row map directly to their final rerun/audit evidence:
`GB1→GC1/GC11`, `GB2→GC1/GC11`, `GB3→GC3/GC11`, `GB4→GC2`, `GB5→GC4`,
`GB6→GC4/GC5/GC11`,
`GB7→GC6–GC9`, `GB8→GC2/GC3/GC6`, `GB9→GC10`, and `GB10→GC1/GC2/GC5`.
This mapping is row-preserving: each applicable requirement keeps its own detailed row above and
receives the final evidence corresponding to the concrete Gate B evidence named in that row.

| Detailed row set | Gate C verified evidence | Status |
| --- | --- | --- |
| Every row marked `Applicable` above | The row's named GB evidence, rerun or re-audited through the explicit GB→GC mapping above | Pass |
| Every row marked `N/A` above | The row's concrete scope reason remains true in the final tree; no UI, HTTP route, async Store API, operational script, sync protocol, or vault-root-selection responsibility entered scope | N/A |

## Review-gate decisions

### Gate A — Contract and ownership

- Status: approved
- Approval: user approved the binding target tree on 2026-07-16
- Individually approved semantic/spec changes: Decisions 2, 3, and 4 on 2026-07-16
- Individually rejected semantic changes: Decisions 1 and 5 on 2026-07-16

### Gate B — Post-green architecture

- Status: approved
- Architecture findings: the user's long-function finding was resolved locally in the three
  longest applicable workflows; no unresolved finding or further refinement is proposed
- Approval: user directed the rewrite to proceed to the next gate on 2026-07-16

### Gate C — Completion

- Status: complete
- Known unresolved in-scope architecture, contract, ledger, comment, compatibility, or
  verification item: none

## Verification and accounting after implementation

### Gate C final whole-scope audit

- The final path set is the binding Gate A tree plus the three explicitly user-approved
  post-Gate-C refinements recorded above. Every file retains the single responsibility recorded
  in the Gate B or refined-target table.
- `LocalNoteStore` remains the sole aggregate owner of root identity, workflow serialization,
  `BeforeWrite`, and one search-lifecycle subresource. `SearchLifecycle` is the only owner of the
  search mutex/engine/retry state and owns no second root identity or workflow gate. No ambient or
  competing lifecycle owner exists.
- `lib.rs` is a 23-line facade (13 production and 10 test-classified lines because its
  `cfg(test)` module declaration begins the script's test section); module roots are
  maps/orchestrators. Note persistence, conditional write, deletion, save, relocation, folder,
  bootstrap, projection, backlink, move, reset, and search details remain in their approved
  narrow owners.
- The semantic surface still contains the same re-exports, records/fields/variants/derives, error
  boundary, callback shape, and 24 `LocalNoteStore` method signatures. There is no unapproved
  deletion, signature change, or data reduction.
- Decisions 1 and 5 remain rejected and regression guarded. Decisions 2–4 are the only approved
  semantic/authority changes.
- `src/vault.rs` and `src/tests.rs` are absent; no forwarding alias, private test hook,
  transitional production warehouse, generic helper/manager/processor/data module, or stale
  source-of-truth reference remains.
- The complete production comment census remains two justified comments.
- `Cargo.toml` and `Cargo.lock` are unchanged; every direct Store dependency has a final consumer.
- Current local `main`/`origin/main` advanced to
  `58ca4f9cf12c431a87991d883fd0096377a30fc1` after this worktree was created. The audited
  base-to-current-main path diff touches only `docs/spec/settings.md` among the Store, its direct
  consumers, governing instructions, and applicable specs; it does not affect Store code,
  ownership, public surface, or verification.

### Gate C verification

| Command | Final result |
| --- | --- |
| `cargo test -p futo-notes-store -- --list` | 35 tests discovered: 20 owner-local + 15 public; 0 benchmarks; doc tests 0 |
| `cargo test -p futo-notes-store` | 35 passed; 0 failed/ignored |
| `cargo clippy -p futo-notes-store --all-targets --no-deps -- -D warnings` | Pass |
| `cargo fmt -p futo-notes-store -- --check` | Pass |
| `cargo check -p futo-notes-store` | Pass |
| `pnpm exec vitest run src/features/notes/notes.contract.test.ts` | 7 passed |
| `pnpm exec tsc --noEmit \| head -30` | Pass; no diagnostics |
| `just spec-gaps-check` | Pass; 12 gaps and 9 closure probes |
| `just arch-gate` | Pass: reachability, platform discipline, generated bridge, drift, debt ratchet, and sync contract |
| `git diff --check` | Pass |
| `just test-rust-full` | 336 passed; 32 intentionally ignored; 368 discovered |
| `cargo test -p futo-notes-ffi` | 1 passed; bindgen/doc targets 0 |
| `mkdir -p dist && cargo test -p futo-notes-tauri --lib` | 26 passed; 1 unrelated OS-keyring test ignored |
| `just check` | Pass: generated/spec/architecture checks, lint, Svelte check (0 errors/warnings), formatting, 788 unit tests (10 skipped), 341 editor tests, typecheck, and production Vite build |
| `just build-ios-native` | Pass: regenerated Rust/Swift bindings and xcframework; native editor built; Xcode `BUILD SUCCEEDED` |
| `JAVA_HOME='/Applications/Android Studio.app/Contents/jbr/Contents/Home' ANDROID_HOME='/Users/mason/Library/Android/sdk' just test-android-native` | Pass: regenerated Rust/Kotlin bindings for arm64-v8a, armeabi-v7a, x86_64; Gradle `testDebugUnitTest` succeeded |
| `JAVA_HOME='/Applications/Android Studio.app/Contents/jbr/Contents/Home' ANDROID_HOME='/Users/mason/Library/Android/sdk' just build-android-native` | Pass: Gradle `assembleDebug` succeeded |

Android verification initially stopped once for missing Java and once for missing SDK discovery;
those were environment prerequisites, not code failures. The final explicit-environment commands
above passed. iOS reported a missing optional `swiftformat` autoformatter, Android reported a
missing optional `ktlint` autoformatter, and both builds completed successfully.

The first `just check` run had one transient unrelated editor-test failure:
`liveMarkdownTransform.decorations.test.ts` expected no wikilink decoration inside a fenced code
block but observed one. No editor source changed. The exact test passed on immediate rerun,
`pnpm run test:unit:full` then passed all 788 tests with 10 skipped, and the complete second
`just check` run passed. No timeout, assertion, or test configuration was weakened.

Strict dependency-inclusive Store Clippy still stops in unchanged
`futo-notes-search/src/indexer.rs` on `manual_clamp`; the scoped all-target/no-deps Store Clippy
and the full repository-required `just check` are green. No Store finding is hidden by that
pre-existing collaborator warning.

No device UI QA was run because this rewrite changes the shared Store implementation and approved
Store semantics, not a visual or interaction surface. Both generated native boundaries were
regenerated and compiled, and Android's JVM suite ran.

### Gate C final accounting and worktree state

Reproducible command:

`rg --files crates/futo-notes-store | sort | xargs
/Users/mason/.codex/skills/guided-contract-rewrite/scripts/account_scope.py --repo .
--format markdown --largest 30`

| Metric | Baseline | Final | Delta |
| --- | ---: | ---: | ---: |
| Production lines | 1,326 | 1,922 | +596 (+45.0%) |
| Test lines | 675 | 998 | +323 (+47.9%) |
| Rust source files | 4 | 25 | +21 |
| Files containing production | 3 | 23 | +20 |
| Files containing tests | 2 | 13 | +11 |

The production increase replaces a 1,122-line mixed center with the approved ownership tree,
prospective/committed workflow separation, explicit lifecycle composition, narrow note-content
capabilities, and locally readable workflow entry points. The test increase creates a real public
contract gate and co-locates fault-window coverage instead of preserving the old private-seam
warehouse; shared test support removes repeated setup without centralizing promises.

- Rewrite worktree: `/Users/mason/.codex/worktrees/ed74/futo-notes`
- Final branch worktree: `/Users/mason/.codex/worktrees/c43d/futo-notes`
- Base commit: `885231efaac35ad5b7aee0f02dcbea693931aecc`; the completed rewrite is committed
  locally on `refactor/core-crate` in the commit containing this ledger.
- No push, MR, or additional task was created.
- Remaining follow-up queue: empty.

### Stage 2 red-first evidence

| Approved change | Command | Observed current-main failure | Status |
| --- | --- | --- | --- |
| Decision 3 — case-insensitive sibling folder guard | `cargo test -p futo-notes-store --test public_contract folder_create_rejects_a_case_insensitive_sibling_duplicate -- --exact --nocapture` | Failed as expected: the second create returned `Ok("work")` instead of exact error `folder already exists` | Red recorded; final guard passes |
| Decision 4 — one complete save plan before mutation | `cargo test -p futo-notes-store --test public_contract save_reports_one_complete_plan_before_mutating_any_reported_path -- --exact --nocapture` | Failed as expected: observer received 2 callbacks instead of 1 complete callback | Red recorded; final guard passes |

## Current-main findings and dispositions

1. `LocalNoteStore::create_folder` uses idempotent `create_dir_all` without the spec-required
   case-insensitive sibling hard guard. Direct Store/FFI calls can silently merge into an existing
   folder on insensitive filesystems or create two cross-platform-colliding siblings on sensitive
   filesystems. Approved Decision 3 corrects this spec violation with a red-first regression.
2. The literal documentation phrase “before the first filesystem syscall” conflicts with both
   current-main behavior and complete collision/backlink planning, which necessarily performs
   filesystem reads before `BeforeWrite`. Current behavior and the executable contract protect the
   meaningful boundary: a complete plan before mutation of any reported logical path. Approved
   Decision 2 clarifies the authority wording without exposing private temp/sidecar mechanics as
   callback events.
3. The general rule that every affected filename reaches `BeforeWrite` conflicts with the
   current-main create safety design: a create intentionally emits no pre-write callback because a
   `Changed` suppression can consume a concurrent winner's event. Decision 1 was rejected, so the
   rewrite preserves the current no-callback create contract and guards it explicitly.
4. Current-main `save(Some(old), new, body)` is not a complete-plan workflow: it writes the old-id
   body after one `Changed` callback, then discovers and emits rename/backlink callbacks only after
   that first target mutation. Approved Decision 4 requires prospective planning and one complete
   callback per non-create logical commit unit.
5. Current-main reset deletes all vault entries but reports only visible Markdown notes to
   `BeforeWrite`; images and hidden app data are absent from its destructive plan. Decision 5 was
   rejected, so this remains an intentional compatibility boundary rather than a rewrite target.

## Follow-up queue

Empty. A real product promise may enter this queue only for specific unavailable fault injection,
infrastructure, or separately authorized work; difficult coverage is not obsolete by default.

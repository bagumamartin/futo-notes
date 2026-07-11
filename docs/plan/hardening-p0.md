# Plan — P0 cross-platform data-integrity hardening

**Goal:** eliminate the five P0 failure classes found by the July 2026 hardening
audit before feature work resumes: false-success note I/O, incomplete vault
scans becoming deletes, divergent filename/path rules, crash-inconsistent pull
application, and external edits overwriting open drafts.

**Branch:** `codex/hardening-p0`

**Status:** Implementation complete; deterministic verification complete

## Operating rules

- Every bug gets a regression test that is observed failing before its fix.
- User content is preferred over cleanup, convenience, or automatic convergence.
- A read error is never represented as an empty note, and a write error is never
  represented as a clean draft.
- An incomplete filesystem scan may upload known-safe local changes, but may not
  infer deletions.
- Sync remains push-first. Pull recovery must complete before a later push can
  interpret partially-applied files or state.
- Cross-platform filename rules live in Rust; the sanctioned TypeScript copy is
  conformance-locked through the existing fixtures.
- Behavior changes update `docs/spec/` in the same branch.

## Progress

| ID | Task | Status | Regression evidence | Verification |
| --- | --- | --- | --- | --- |
| P0-1 | Truth-preserving note reads and writes | Complete | Rust read regression failed to compile against the old infallible API; native transition tests failed before the transition helper existed | Rust read-state regression, 83 targeted TS tests, Android JVM tests, and Swift Testing all pass |
| P0-2 | Incomplete vault scans cannot emit deletes | Complete | Missing/non-directory scan regression failed against the old `Vec` API | `list_notes_rejects_missing_and_unreadable_roots` passes; all non-network sync tests pass |
| P0-3 | One cross-platform filename/path policy | Complete | Portable-name and Unicode/case-collision cases failed under the prior validators | 233 editor tests, 5 Rust conformance groups, 253 core tests, and model CRUD/relink tests pass |
| P0-4 | Crash-recoverable pull application | Complete | Journal recovery regression failed to compile before journal helpers existed | Idempotent journal recovery regression passes; all deterministic sync planner/apply tests pass |
| P0-5 | Foreground/external edit reconciliation | Complete | Native clean/dirty/conflict decision cases and desktop stale-defer regression failed before the new transitions/generation stamp | Desktop targeted tests and all native transition tests pass; both native shells compile in their test/build chains |

## P0-1 — Truth-preserving note reads and writes

### Failure

`read_note` collapses missing files, permission errors, invalid UTF-8, and other
I/O failures into `""`. Native `NotesStore.write` catches and logs failures, then
editor code advances `savedContent` anyway. A real note can therefore appear
empty or an unsaved draft can appear clean.

### Implementation

1. Replace the model read API with a fallible result that distinguishes missing
   from unreadable: `Result<Option<String>, String>`.
2. Propagate the result through Tauri and UniFFI. Shells decide explicitly how
   to handle a missing note; no adapter invents empty content for an error.
3. Make native write APIs return/throw failure to the editor.
4. Advance `savedContent` only after a confirmed write. Preserve the dirty
   draft, show a persistent error, and allow retry after failure.
5. Keep create-on-missing behavior explicit at the caller that owns that flow.

### Acceptance

- Missing, unreadable, and empty notes are three distinct states.
- Disk-full/permission failures leave the draft dirty on desktop, iOS, and
  Android.
- Rename/background flush does not proceed as though a failed body write landed.
- The user receives a visible error without losing the in-memory draft.

## P0-2 — Incomplete vault scans cannot emit deletes

### Failure

The sync inventory returns an empty/partial vector when the notes root is absent
or any directory cannot be read. The push planner interprets absent filenames as
user deletions and can tombstone those objects across the fleet.

### Implementation

1. Return a scan result containing files plus completeness/error information.
2. A missing root or root read failure aborts the push cycle with a distinct,
   user-facing storage error.
3. Any incomplete subtree blocks inferred deletes for the cycle. Known-safe
   candidates may still upload.
4. Add a defense-in-depth mass-delete diagnostic/circuit breaker without
   breaking an intentional, fully-observed empty vault.

### Acceptance

- Missing root, unreadable root, and unreadable nested directory produce zero
  DELETE requests.
- A fully successful scan of an intentionally empty vault can still propagate
  intentional deletions.
- The failure is visible and retryable after storage access returns.

## P0-3 — One cross-platform filename/path policy

### Failure

Sync has a weaker path validator than note CRUD. Note titles can pass the
200-UTF-16-unit rule while exceeding filesystem byte limits, Windows device
names are rejected for folders but not notes, and local uniqueness checks can
allow case/NFC collisions on case-sensitive systems.

### Implementation

1. Define one Rust path-component validator used by CRUD, folders, sync apply,
   images, and app-data joins where applicable.
2. Reject traversal/root/prefix components, Windows device names, trailing
   spaces/dots, forbidden/control characters, excessive depth, and components
   whose encoded filename would exceed the portable byte budget.
3. Use the existing NFC+case-folded collision key for local uniqueness as well
   as sync reconciliation.
4. Update the canonical TypeScript rule and regenerate conformance fixtures.
5. Define wikilink resolution behavior for canonically equivalent spellings and
   lock it in fixtures before changing resolution.

### Acceptance

- The same adversarial corpus is accepted/rejected by TypeScript, Rust CRUD,
  and sync apply.
- `CON`, `AUX.txt`, trailing-dot/space names, drive-prefix names, oversized
  emoji titles, and NFC/NFD/case sibling collisions are deterministic on every
  platform.
- Existing valid filenames remain unchanged; the filename remains the title.

## P0-4 — Crash-recoverable pull application

### Failure

Pull writes files and persists the object map later. A crash in between leaves
server objects on disk without identity state; the next push can POST duplicates
that become conflict copies. Persisting identity first would create the inverse
risk: a crash could make the next push delete an object whose file was never
written.

### Implementation

1. Write a versioned pull journal containing the intended file operations and
   resulting sync-state entries before applying a pull batch.
2. Apply each operation using the shared atomic writer and record/replay progress
   idempotently.
3. Finalize state and remove the journal only after files and state agree.
4. On startup/before push, recover any pending journal before inventory or
   deletion planning.
5. Add adoption-by-hash reconciliation for the residual `file exists, map entry
   missing` state produced by older clients or a crash before journaling existed.

### Acceptance

- Killing at every journal/apply/finalize boundary converges without POSTing a
  duplicate, deleting the remote object, or losing either version.
- Recovery is idempotent when run repeatedly.
- Push-first ordering remains intact after recovery.

## P0-5 — Foreground/external edit reconciliation

### Failure

Mobile vaults are exposed to Files apps, but foreground transitions only resume
live sync. An external edit made while the app is backgrounded can remain unseen
and be overwritten by the stale open editor. Desktop also caches a deferred
external snapshot that can become stale after a later local save.

### Implementation

1. Extract the clean/dirty/converged/conflict decision into shared, testable
   state-transition helpers for the native shells (or push it into Rust if the
   shell inputs can stay platform-neutral).
2. On iOS active and Android start/resume, rescan the vault and reconcile the
   open note before autosave/live sync resumes.
3. Preserve clean external edits in place; park dirty drafts as conflict copies;
   surface read/write failures without changing the saved baseline.
4. Stamp desktop deferred adopts with edit/save generation and re-read on
   reconciliation; never apply a cached snapshot after a later local save.

### Acceptance

- Files-app edit while backgrounded is adopted on foreground when the draft is
  clean.
- A dirty draft is preserved as a conflict copy before the external file wins.
- External delete and read failure are visible and never recreate/empty a note.
- Desktop defer → local save → blur never adopts the stale deferred content.

## Final verification gate

- Targeted regression tests for every P0, with failing-before/fixed-after results
  recorded in the progress table.
- `pnpm exec tsc --noEmit`
- `just build`
- `just test-unit`
- `just test-markdown-spec`
- `just test-rust-full`
- `cargo test -p futo-notes-sync`
- `just test-cross-platform`
- `just build-ios-native` + `just lint-swift` + Swift Testing target
- `just test-android-native`
- Desktop, iOS simulator, and Android emulator QA of save failure and external
  edit reconciliation.
- `just spec-gaps-check`, then `just check`.

## Final verification results

### Passed

- TypeScript: `pnpm exec tsc --noEmit`; `just build`; ESLint with zero
  errors; Prettier check; toolbar generation check; conformance fixture
  staleness check.
- Web/editor tests: 143 curated unit tests, 83 targeted note-session/path/sync
  tests, 6 shared-package tests, and 233 editor bridge/conformance tests.
- Rust model/core: 68 model tests passed (3 performance tests ignored), 253
  core unit tests passed (3 performance tests ignored), 18 adversarial tests,
  2 sync-cycle tests, and all 5 cross-language conformance groups.
- Sync regressions: incomplete-scan rejection and idempotent apply-journal
  recovery both pass. The rest of the non-network planner/apply suite also
  passes.
- iOS: native app build and the new Swift Testing target passed on simulator;
  the three test declarations cover six transition cases. Strict
  `swift-format` passes for both new files.
- Android: Rust/UniFFI generation, Kotlin compilation, and the JVM unit suite
  pass, including the save and external-edit transition cases.
- Specs: `docs/spec/GAPS.md` regenerated; `just spec-gaps-check` passes with
  11 recorded gaps and 9 closure probes.
- Repository hygiene: `git diff --check` passes.

### Environment-limited gates

These commands were run, but the managed sandbox denied capabilities required
by their harnesses. The failures occurred before a product assertion failed:

- `just test-rust-full`: every non-network workspace test passed; 32
  WireMock-backed cases could not bind local ports. The requested elevated
  rerun was denied because the approval service was out of usage.
- `just test-markdown-spec`: Playwright could not bind `::1:5173` (`EPERM`).
- `just test-cross-platform`: the desktop binary built successfully, but the
  harness could not start/connect to its local WebSocket endpoint on port 9223.
- Exact `just check`: stopped when the `tsx` CLI could not create its local IPC
  socket. Each constituent gate was rerun without the IPC wrapper and passed.
- A final sandboxed native rebuild could not access CoreSimulatorService or the
  user Gradle cache. The same iOS build/test and Android test/build chains had
  already passed with the required access earlier in this verification pass.
- Repository-wide `just lint-swift` remains red on pre-existing formatting
  findings in older hand-written Swift files. The new transition source and
  test files pass the strict formatter, and newly touched formatter findings
  were corrected.

## Progress log

- 2026-07-09: Plan created from the completed hardening audit. Implementation
  started with P0-1 because every later task depends on trustworthy read/write
  outcomes.
- 2026-07-09: P0-1 now distinguishes missing/empty/unreadable reads through
  Rust, Tauri, and UniFFI. Native editors retain dirty drafts and expose retry
  after failed writes; desktop only creates on the typed missing-note outcome.
  Generated bindings, native tests, and the TypeScript regression suite pass.
- 2026-07-09: P0-2 complete. The sync inventory now aborts on a missing root or
  any incomplete directory/metadata read, before rename/delete planning. A
  complete intentionally empty scan remains valid and can propagate deletes.
- 2026-07-09: P0-3 complete. Note CRUD, folders, sync apply, and the TypeScript
  path guard now share the portable component policy: reserved device names,
  trailing dot/space, hidden/traversal components, UTF-8 byte ceiling, depth,
  and NFC+case collision keys. Wikilinks resolve canonically equivalent paths
  only when there is one unambiguous winner.
- 2026-07-09: P0-4 complete. File application and identity state are committed
  through a versioned, replayable journal. Recovery runs before reconcile,
  inventory, or push, and legacy unmapped files adopt their existing server
  identity instead of POSTing duplicates.
- 2026-07-09: P0-5 implemented. iOS/Android rescan before resuming live sync,
  share testable three-way edit decisions, preserve dirty conflicts, and expose
  external deletion/read errors. Desktop deferred adopts carry an edit
  generation and re-read after later local saves rather than applying stale
  cached bytes.
- 2026-07-09: Restored the pinned pnpm 10 workspace dependencies, regenerated
  the spec gap inventory, corrected formatting exposed by the final gates, and
  completed the deterministic verification matrix. Native tests/builds passed
  with device access. Local-port, simulator-service, and exact wrapper reruns
  that the managed sandbox denied are recorded above rather than misreported as
  application failures.

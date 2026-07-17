# Contract-Rewrite Campaign — the deslop plan

Status: ACTIVE (adopted 2026-07-14, Justin's decision). Successor strategy to the
surgical P1 packet queue in `architecture-hardening.md` — that doc remains the
historical record and findings inventory; THIS doc is the live work queue.

## 0. Goal and strategy

Target: a codebase that is the **best simple system for now**
(https://dannorth.net/blog/best-simple-system-for-now/) — lean, one owner per
concern, no accidental architecture, no AI slop.

Method: instead of surgically fixing findings one packet at a time, rewrite
whole subsystems from their observable behavioral contract using the
`rewrite-from-contract` skill (Codex) / `contract-rewrite` (Claude), gated by
the external suites. Evidence this works (all merged):

| MR | Subsystem | Result |
|---|---|---|
| !74 | futo-notes-sync | 11,498 → 2,607 production lines (−77%); orchestrator.rs (8,519 lines) deleted |
| !80 | NotesShell/noteSession/syncManager | −616 production lines (−24.9%); 37→15 dependency callbacks; 61-test ledger |
| !81 | search | duplicate MiniSearch index retired; 57s startup burst on 2.6k-note vault eliminated |

The durable asset is the **executable contract + the rewrite playbook**
(learnings docs with test ledgers), not the current code. Code is replaceable.

**The known weakness** (Justin's concern, orchestrator-confirmed): contracts are
incomplete in one predictable direction — crash windows, concurrency,
multi-client interleavings. Every hole ever found in the external suites has
this shape (rename-vs-edit loss, F32 crash-cursor, !80's own fault-injection
admission). Mitigations are Workstream B (invariant carry-forward audit +
adversarial passes) and Workstream C (contract-strength maintenance).

## 1. Repo inventory (2026-07-14)

- main @ `df7f844d`, pipeline green. Today's history: !72/!73/!75/!76/!77/!78
  (hardening packets) + !74/!80/!81 (rewrites) + interaction-judge fix pass
  (`9f892bec`) + GAPS skew repair (`9ebce6ac`).
- New sync crate: 4 files (http/store/sync/live), ~68 tests (was ~150+).
  Claim-by-rename machinery and pull-cursor persistence verifiably carried
  over; per-invariant test carry-forward NOT yet audited (Workstream B).
- 3 open MRs remain — ALL to merge under this campaign, each needs ≥1 Codex
  review (standing rule, no exceptions). Pipelines run strictly one at a time
  because a coworker is also landing MR work:

| MR | What | State | Blockers |
|---|---|---|---|
| !79 | src/ reorganize by feature ownership | **MERGED** (`eba7b805`, squash=false) | complete |
| !85 | sync organization rewrite | **MERGED** (`46323920`, squash=false) | complete |
| !87 | remove shared package | draft, waiting | review only after !85 merges and main/source SHAs refresh |

- Retired (subsumed by rewrites, formally closed): L1-1 specta (mirrors get
  deleted by rewrites; drift registry deny-defaults new ones), L1-2b relink
  (subsumed by !82's "duplicated relink choreography" removal — VERIFY at !82
  gate), L1-3 FFI constants + L1-5 fixture locks (re-scope at !82 gate against
  the thin-projection architecture), all four banked PKT-10 follow-ups
  (re-examine against rewritten layers at !82 gate).
- Still standing from the old plan: L1-4 iOS test target (now Workstream C),
  editor-surface freeze (pending editor-decision), PKT-15 deferred.

## 2. Workstream A — merge queue (order matters)

1. **!55, !57, !83**: Codex review each → merge on green. Docs-only, cheap.
2. **!82** — the heavyweight. Gate:
   a. Rebase onto current main. Semantic collisions to resolve deliberately:
      PKT-10 iOS semantics merged AFTER its branch cut (`create_note_if_absent`
      CAS, per-episode flush snapshot, peer-delete close/keep) and !81 already
      retired MiniSearch (dedupe overlap). A modify/delete conflict on a file
      !82 deletes stays deleted only after inspecting what main added to it.
   b. Invariant carry-forward check: every PKT-10/L1-2/F33 behavior has a
      surviving red-capable test in the new architecture.
   c. Codex review + Codex adversarial (this is a 4-platform FFI-shape change).
   d. Device QA: iOS on the Mac host + Android emulator (M9: rebuild FFI
      bindings first).
   e. Un-draft, pipeline green, merge.
3. **!79**: rebase over post-!82 main (re-derive moves where files were
   rewritten/deleted), Codex review, merge.

## 3. Workstream B — trust-the-contract audit (runs parallel to A)

Bounded, ~a day, all on the Linux host:
1. Build the Tier-1 invariant list from architecture-hardening.md: F1-F10,
   F32 crash-cursor + 0-seed migration, F33, PKT-2 S-series (claim-by-rename,
   tombstone verify, cursor cap), push-first, 413 oversize handling.
2. For each: locate the surviving test in the new sync crate / harness; record
   in a carry-forward matrix (append to docs/learnings/sync-rewrite.md).
3. Mutation-spot-check ≥5 of them (break the behavior, prove a test goes red).
4. Run `/sync-adversarial` against the new crate (3-for-3 historical hit rate).
5. Anything unprotected → immediate test-restoration MR (not a rewrite).

## 4. Workstream C — prevention deltas (the "#2 is mostly covered" gaps)

1. **Merge-skew killer**: main-branch pipeline runs the generated-inventory
   checks (spec-gaps/toolbar/bridge/drift) — fired twice, one-line rules fix.
2. **R4 enforcement**: every incident/bug fix must add an external-contract
   test (not just a unit test in the current architecture) — MR template
   checkbox + /bugfix skill step. This is what makes rewrites safe forever.
3. **iOS test target** (old L1-4): prerequisite before ANY Swift-shell rewrite;
   first contents = validateServerURL conformance + bridge coverage.
4. **Ratchet the lean metrics**: add production-LOC per subsystem and
   dependency-callback counts to scripts/debt-ratchet.json so "lean" is
   enforced, not aspirational.

## 5. Workstream D — discovery loop (after !82 lands)

Run the skill's discovery mode: ranked candidates with evidence + sharp cut
line, no implementation, orchestrator + Justin pick. Known candidates to score:
apps/tauri command layer (post-!82 residue), appState/preferences/config,
scripts/ (28+ node scripts), factory/ harness. Constraint updated 2026-07-17:
the native-editor decision is DEFERRED (CM6 stays shipping on all platforms —
editor-decision.md §6 addendum on main); CM6 *semantics* (markdown-spec
territory) stay frozen as the kept core, and the editor *scaffolding* is now
in scope — queue below.

### Editor scaffolding queue (adopted 2026-07-17, Justin's direction)

Scoping evidence (2026-07-17 mapping session): the kept CM6 core is the
best-contracted code in the repo (268 markdown-spec cases + conformance
fixtures + ~124 Playwright tests) and post-!79 has no giant owner; the
scaffolding is largely prose-contracted — src/editor-embed (506 LOC routing
every native seam behavior) has ZERO tests, Android JVM seam tests are wired
into no pipeline (M14-class), iOS has no test target, and the two native
editor screens hand-mirror the session state machine (~15 named data-loss
fixes as call-site ordering invariants; live divergence: Android background
flush silently drops SkippedChanged drafts where iOS parks a conflict copy).

1. **Run 1a — embed/bridge protocol harness** (contract-creation, no prod
   changes): fake-host Playwright suite against the built editor.html locking
   the futoBridge v6 protocol (ready/version handshake, change-echo
   suppression, exec map, openNote/openUrl, image round-trips, setNotes
   resolution, setTheme/setNativeToolbar) + CI job. IN FLIGHT.
2. **Run 1b — Android JVM seam tests into CI** (testDebugUnitTest appears in
   no pipeline). IN FLIGHT.
3. **Run 1c — iOS test target** (Mac-gated; = Workstream C item 3;
   prerequisite for any Swift-shell rewrite).
4. **Run 2 — mobile editor-session rewrite** (the real rewrite; mobile twin
   of !80): one Rust-owned session workflow (adopt/3-way-conflict/flush/rename
   ordering) in futo-notes-store/FFI; NoteEditorView.swift /
   NoteEditorScreen.kt become thin projections. Kills the SkippedChanged
   divergence as a shared rule. Renderer-agnostic — pays off even if the
   native transition later resumes. Expect the full !82-style review ladder
   (flush/rename atomicity). Gated on Runs 1a–1c.
5. **Run 3 — embed+bridge consolidation**: generate the host→editor direction
   (11 FutoEditor.* calls are free-floating evaluateJavaScript strings),
   unify version-mismatch semantics (iOS hard-fails blank vs Android
   warn-continue), fold echo suppression into the contract, dedupe the 4×
   image-insertion. Pruning decision pending Justin: EmbedToolbar/browser
   fallback (~194 LOC) is unreachable in every shipping config but spec-
   recorded as a deliberate fallback — dropping it needs explicit approval.
6. **Run 4 — web-core hygiene** (/simplify-grade, NOT a rewrite): module-level
   singletons (image caches, reveal flags, keyboard $state), duplicate echo
   filter (MarkdownEditor doc-length heuristic vs noteSession echo filter),
   dev fixtures (391 LOC) out of production modules.

Out of scope by decision: WKWebView/WebView host internals (private-API
swizzles, keyboard timing retries, reparenting) — least contractable, churn
settled since May, and first deleted if the native transition resumes.
Revisit only if CM6-forever becomes permanent (then the E6 bridge focus/IME
protocol program is the vehicle).

Loop: discovery → rewrite (worktree, ledger, external gate) → Codex review →
device QA where shells are touched → merge → re-measure ratchets → repeat,
until discovery's top candidate no longer clears the payoff bar.

## 6. Risks / constraints

- Contract incompleteness (crash/concurrency) — Workstream B before trusting
  any further sync-adjacent rewrite; adversarial pass on every rewrite MR.
- Two rewrites colliding (the !78×!80 GAPS skew, !81×!82 MiniSearch overlap):
  ONE rewrite in flight at a time from here on.
- Mac host required for iOS legs (!82 gate, iOS test target); Linux for the rest.
- Every MR: ≥1 Codex review, merge on green under Justin's standing
  authorization, squash=false.

## 7. Status log

- 2026-07-14: Campaign adopted. Plan written; inventory done.
- 2026-07-14: !55/!57/!83 Codex-reviewed (all clean) + MERGED; post-merge main
  pipeline 30672 green. mr82-rebase + sync-audit agents dispatched.
- 2026-07-14: **Workstream B audit COMPLETE** — verdict: NO invariant absent;
  all 12 implemented with ≥1 red-capable test; 5 mutation-verified red.
  Two CI holes found: (1) 413 oversize path untested in ANY pipeline (its only
  test gates on FUTO_TEST_SMALL_BLOB_SERVER, which CI never sets); (2) F32
  crash-window has no direct test (design safe — push() never advances
  pull_cursor — but unasserted). Three invariants (push-first,
  edit-vs-peer-delete, F33) red-capable only via full-stack suites.
  Test-restoration MR dispatched (branch test/sync-invariant-carryforward).
- 2026-07-14: **!84 MERGED (5d5cacbb)** — both CI holes closed with offline
  red-proven tests (46 lib tests, was 43); Codex review P2 (42/42 seed blinded
  the F32 test to the cursor=max_version regression form) fixed + re-proven;
  audit matrix appended to docs/learnings/sync-rewrite.md. The three
  full-stack-only invariants stay harness-gated BY DESIGN (offline versions
  would reintroduce the mock HTTP client the rewrite deleted).
  Workstream B remaining: /sync-adversarial run vs the new crate — QUEUED
  behind the mr82 rebase (both are heavy on this host; local-starvation rule).
- 2026-07-14: **!82 gate in progress.** Rebase done (31 conflicts; PKT-10
  create_note_if_absent re-homed into futo-notes-store with its 4 tests; !81
  overlap deduped). F13 iOS search-retry drop adjudicated → re-homed into the
  store (15s cooldown, all platforms — closes the banked Android alignment
  follow-up). spec-gaps probe mis-scoping found+fixed (generated uniffi/
  bindings excluded from UI-affordance probes). Android device QA: ALL PASS,
  disk-evidenced. iOS: compiles on the Mac (universal-slice fix confirmed);
  sim QA in flight. **Codex review ladder** (each scoped
  pass reviews the previous round's fixes; every finding reproduced-real):
  Round 1 A1-A4 (create no-replace hole, .sf-bak crash-strand, desktop
  bootstrap gated on search-start failure, unbounded search wait) → Round 2
  B1-B4 (symlink recursion in the recovery sweep, restore TOCTOU, suppression
  eats peer event, rename rollback strands duplicate) → Round 3 C1-C2
  (retained-backup resurrection hazard → terminal recovery; pre-write
  suppression invariant restored) → Round 4 D1-D4: **two-strikes invoked on
  create-path watcher suppression** (third ordering failure) — redesign
  directive: evaluate dropping create-path suppression + idempotent own-echo
  handling; D1 park → single atomic rename; D3 error-path cancel; D4 nested
  recovered notes keep their folder. iOS sim QA (Mac): ALL PASS incl. PKT-10
  flush + PKT-12 wikilink-cover survival; residual = peer-delete banner needs
  a 2-client harness scenario. MR !82 un-drafted with gate history in its
  description; stack at a3be575e + D round in flight. Lesson accruing:
  filesystem-atomicity/recovery code needs the full review ladder — 14 real
  defects across 4 rounds, none caught by the 481-test ledger or device QA.
- 2026-07-14: **!82 closing pipeline repair in progress.** The scoped review
  ladder converged clean after 8 rounds at `8bc78da3` (17 reproduced defects,
  all fault-injection locked), but pipeline 30724 exposed three integration/CI
  gaps: the rebase retained the pre-!80 sync manager while the shell used !80's
  session contract (`getOriginalId`/`getEditVersion` runtime failures), Cirrus
  omitted the new `x86_64-apple-ios` Rust target, and the workspace Rust job
  exhausted its first cold-cache hour. The sync manager + tests are restored to
  !80's smaller owner and adapted only for the Rust-owned store rescan; the 5
  formerly-red Playwright cases are now 7/7 green locally and its 26 unit tests
  pass. CI target/cold-seed fixes are staged; full verification and push next.
- 2026-07-14: **!82 MERGED (`64c097dc`, squash=false).** Closing pipeline 30750
  was fully green: full browser corpus, workspace + macOS Rust, Android + iOS
  native builds, desktop smoke, and cross-platform sync (28/28 CI scenarios;
  two registry-declared watcher skips). The sync-contract repair deleted 1,111
  net lines from the stale pre-!80 manager/tests while preserving the one
  Rust-store rescan edge. Three stale pipelines for !79/!85/!87 were canceled
  so only one heavyweight MR used CI at a time; future MRs rebase onto the new
  main and follow its newly-landed pipeline rules sequentially.
- 2026-07-14: **!79 integrated and reviewed locally; pipeline not started yet.**
  The old mechanical branch was merged with post-!82 main rather than replayed
  blindly: !82's Rust-owned local-store/search semantics were re-homed into the
  organized `src/app` + feature layout, while retired pre-rewrite owners stayed
  deleted. Main's new MR-pipeline rules are carried byte-for-byte. Verification:
  `just check` green; Vitest 792 passed / 10 skipped; Playwright 420/420; real
  two-client cross-platform sync 30/30. Final diff check is clean. Remote branch
  remained at the reviewed SHA; next action is one push → one !79 pipeline →
  merge, with !85/!87 held idle.
- 2026-07-14: **!79 MERGED (`eba7b805`, squash=false).** Pipeline 30768 was
  fully green under main's validation-first rules: the validation job passed
  before heavy work started, then both native builds, all three browser shards,
  workspace + macOS Rust, macOS desktop smoke, dependency guard, and
  cross-platform sync passed. No other MR pipeline ran concurrently. Refresh
  main and the open-MR/source-SHA inventory before reviewing !85.
- 2026-07-14: **!85 reviewed clean and integrated with post-!79 main.** Owner:
  the `futo-notes-sync` session/sync workflow boundary; protocol, persistence
  format, public facade, and shells stay unchanged. The normal merge was
  conflict-free, retained main's validation-first CI byte-for-byte, and leaves
  the final diff scoped to 23 sync/docs/registry files. Verification on merge
  commit `3e42e9b5`: 46/46 fast sync tests; strict Clippy; FFI tests + Tauri
  consumer check; `just check` (Vitest 792/10 skipped, editor 337/337, build);
  real two-client sync 30/30; diff check clean. Review found no blocking defect.
  Push !85 once, run its pipeline alone, merge on green; !87 remains idle.
- 2026-07-14: **!85 MERGED (`46323920`, squash=false).** Pipeline 30771 was
  fully green under the validation-first rules: all Rust/workspace/macOS and
  dependency checks, both native builds, both browser shards, and cross-platform
  sync passed. No other MR pipeline ran concurrently. Refresh and validate
  post-merge main before reviewing the final open MR, !87.
- 2026-07-14: **!87 integrated and reviewed locally; pipeline not started yet.**
  Owner boundary: editor hot-path image rules, Rust/UniFFI native projection,
  generated bridge + Tauri sync contracts, and a shared TS/Rust path-safety
  corpus; behavior/protocol remain fixed. The stale branch was merged with
  post-!79/!82/!85 main while preserving main's validation-first CI graph and
  current feature/Rust owners. Integration review found and fixed two stale-
  layout defects before push: the generated sync type exposed required wire
  fields missing from a dev-only fake summary, and the generated contract's
  Prettier-ignore path still named the retired `src/lib` location. GAPS was
  regenerated after the combined spec edits (12 gaps unchanged). Verification
  on merge commit `0627e180`: `just check` (788 root tests / 10 skipped, 341
  editor tests); `cargo test --workspace`; Android JVM/native-binding gate;
  Playwright 420/420; real two-client sync 30/30; diff integrity clean. !87 is
  the only open MR and will receive the only MR pipeline after one push.
- 2026-07-14: **!87 validation-first repair (`da53a843`).** Pipeline 30775
  correctly stopped before heavy work, but exposed a composition bug in the
  newly-landed main rules: the lightweight Node `test` job invoked the
  Tauri-backed sync-contract generator check without DBus/GTK dev packages.
  The first job now runs `check:arch-gate:portable`; the full generated-contract
  check remains mandatory in `test:rust:workspace`, which owns those system
  dependencies. Portable gate re-verified locally; one superseding !87
  pipeline is running, still with no concurrent MR pipeline.
- 2026-07-14: **!87 MERGED (`9ecd1f52`, squash=false).** Superseding pipeline
  30776 was fully green: validation passed before heavy fan-out; 12 applicable
  jobs then passed (all browser shards, workspace + macOS Rust, dependency
  guard, Android + iOS native builds, macOS desktop smoke, and cross-platform
  sync). The shared package is deleted; image, bridge, sync-wire, and path-
  safety contracts now have explicit owners/mechanical locks. !87 was the only
  MR pipeline throughout. Post-merge main validation and the final open-MR
  inventory are the remaining close-out checks.
- 2026-07-14: **Merge queue COMPLETE.** Post-!87 main pipeline 30778 is green
  (validation, smoke, workspace Rust, Android, iOS); the long final interval
  was the successful Cargo cache archive, not test execution. GitLab reports
  zero open MRs. Per Justin's instruction, orchestration stops here; no
  prevention/discovery workstream is dispatched in this run.
- 2026-07-17: **Editor direction set (Justin): CM6 stays for now** — native
  transition deferred (editor-decision.md §6 addendum on main). Editor-surface
  freeze lifted for SCAFFOLDING; semantics stay frozen as the kept core.
  Editor scaffolding queue added under Workstream D. Runs 1a (embed/bridge
  protocol harness) and 1b (Android JVM tests → CI) dispatched to
  implementation agents in isolated worktrees; branches to be reviewed before
  push + one-at-a-time MR pipelines per standing rules.
- 2026-07-17 (later): **Runs 1a/1b/1c all delivered.** !101 decision record
  MERGED; !102 (31-test futoBridge harness, new CI job green on its own MR),
  !103 (Android JVM tests on the tag path + junit + zero-tests guard), !104
  (FutoNotesNativeTests: server-url fixture lock closing the §12 Swift hole,
  bridge call-surface guard, 9 tests green on futo-qa-4) — each Codex-reviewed,
  all findings fixed same-day. iOS CI test task deferred per M13 (needs an
  MR-exercised Cirrus sibling job — queued follow-up alongside L1-5 Kotlin
  full-fixture read). **Flake watch:** `delete vs edit` cross-platform scenario
  failed once on !102's pipeline (26/27; sibling !103 pipeline green on the
  same base; scenario already had one determinism fix, 3a0fdd21) — SECOND
  flake episode for this scenario, so per the flake rule the next occurrence
  must be root-caused, not retried.

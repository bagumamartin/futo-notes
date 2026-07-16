# Quality bar per deliverable (§7.1–§7.10)

Linked from root [AGENTS.md](../../AGENTS.md) §7, which keeps the universal rules (tsc before
builds, every logic change ships a test, regression test fails-before/passes-after, report
commands + results, don't report partial success as success). Run the checklist below for your
deliverable type. Heading numbers (§7.1–§7.10) are referenced elsewhere and are stable.

Run `pnpm exec tsc --noEmit | head -30` before any full build; pipe builds through `| tail -20`.
Every logic change ships with a test — no exceptions. A bug fix's regression test must fail before
the fix and pass after. In your final report, include commands run, pass/fail, and key observed
behavior.

## 7.1 UI / Svelte / component change
- [ ] `just build` passes (tsc + vite from root)
- [ ] Relevant Playwright spec passes: `pnpm run test:e2e:smoke` minimum; the targeted spec
      (`pnpm exec playwright test tests/<spec>.spec.ts`) when one covers the area
- [ ] New interaction/flow → new or extended spec in `tests/` (launch `page.goto('/#/note/new')`,
      selectors `.cm-content`/`.title-input`/`.note-row`, `pageerror` capture for crash checks)
- [ ] Component logic → Vitest `*.test.ts` with `vi.mock('$lib/platform')` (in-memory `testFS`)
- [ ] CSS-only → `just build` + visual spot-check screenshot
- [ ] Spec line updated in `docs/spec/<area>.md` if behavior changed

## 7.2 Editor behavior (CM6 live preview)
- [ ] `just build` passes
- [ ] `pnpm run test:markdown-spec` passes
- [ ] New behavior → YAML case in `markdown-spec/cases/<NN-topic>/` (static: `cursor` +
      `expect.decorations/widgets/visible_text*`; movement: `start_cursor`/`moves`/
      `checkpoints`/`expect_final`, `require_wrapped_start_line` if wrapping matters)
- [ ] Relevant `src/lib/*.test.ts` (reveal/continuation/table) pass
- [ ] Manual check in `just tauri-dev` (CM6 quirks don't always show in Playwright)
- [ ] `docs/spec/editor.md` updated

## 7.3 Note rule change (filename/title, tags, image, preview, wikilinks)
- [ ] Rule changed in BOTH canonical TS (`packages/editor/src/*`) and Rust (`futo-notes-model`)
- [ ] Fixtures regenerated: `pnpm exec tsx tests/conformance/generate.mjs` (new inputs added to
      the relevant group first)
- [ ] TS side green: `pnpm run test:editor:minimal`
- [ ] Rust side green: `just test-rust` (= `cargo test -p futo-notes-model --test conformance`)
- [ ] No new un-fixtured copies created anywhere (grep Swift/Kotlin for siblings — see §12)

## 7.4 Rust core / Tauri command
- [ ] New `#[tauri::command]` wraps an `_impl`; `#[cfg(test)]` unit test for the `_impl` added
- [ ] `just test-rust` green; `just test-rust-full` (`cargo test --workspace`, needs `dist/`) for
      anything beyond model rules
- [ ] Command registered in `lib.rs` `generate_handler!` and added to the matching TS shim
- [ ] Mutations register watcher suppression before writing
- [ ] Dep-guard intact: portable crates must not pull `tantivy`/`ort` (CI `test:rust:dep-guard`)

## 7.5 Sync change
- [ ] `cargo test -p futo-notes-sync` green
- [ ] Protocol/sync-engine changes → scenario added/updated in `tests/cross-platform-sync.mjs`
      (register in the `scenarios` array) and `just test-cross-platform` run locally
- [ ] Server-contract changes → F-series integration tests against an ISOLATED server
      (`FUTO_TEST_SERVER=http://127.0.0.1:3055 cargo test -p futo-notes-sync --test
      server_integration -- --ignored --test-threads=1`) — never the :3005 demo server
- [ ] Push-first invariant untouched: dirty local edits are PUT before any pull writes disk
- [ ] `docs/spec/sync.md` line updated, naming its guarding test/scenario
- [ ] High-stakes (crypto/merge/tombstones)? → run `/sync-adversarial` and consider `/slow-review`

## 7.6 Native iOS
- [ ] `just build-ios-native` compiles
- [ ] Simulator or device QA of the changed flow (there is no iOS test target — record what you
      exercised; keyboard/safe-area/scroll changes need the full matrix: new note, existing note,
      toolbar, scroll-during-IME)
- [ ] Testable logic pushed down into the Rust crates rather than Swift
- [ ] Spec line updated with a dated verification note

## 7.7 Native Android
- [ ] `just build-android-native` compiles
- [ ] `just test-android-native` green (JVM unit tests — local gate only, CI doesn't run them)
- [ ] New pure-logic seams get a JUnit test in `apps/android/app/src/test/java/com/futo/notes/`
- [ ] Emulator/device QA of the changed flow (respect `$ANDROID_SERIAL`; see M21)

## 7.8 CI / pipeline change
- [ ] Every path `$CI_PROJECT_DIR`-anchored; no cwd assumptions; no silent-green exits (M11–M12)
- [ ] New test job added to `release:gate.needs` (M14)
- [ ] Verified on a real pipeline (push branch/MR; for tag-only jobs see `/ci-doctor`)

## 7.9 Bug fix (any layer)
- [ ] Regression test written FIRST and observed failing (use `/bugfix`)
- [ ] Root cause named (not just the symptom patched)
- [ ] Sibling occurrences grepped (M17)
- [ ] Chain for the touched layer (above) run and green

## 7.10 Before merge / release
- [ ] `just check` green (spec-gaps-check + toolbar-spec-check + rust conformance + lint +
      test:full + tsc + build)
- [ ] MR pipelines auto-run every suite whose `changes:` paths the MR touches: hard gates
      (lint + `lint:platform` + `test:full` + Rust conformance + dep-guard) always; E2E +
      markdown-spec on web/editor changes (blocking); cross-platform sync on sync-critical
      paths (blocking); macOS jobs on Rust/desktop changes (`allow_failure` — single runner).
      Only the Windows chain (protected secrets) and image publish stay manual on MRs.
      Everything is MANDATORY on tags — still run locally what your change risks (M13)
- [ ] Release flow itself: use `/release` (tests → MR → changelog → tag → pipeline watch → Zulip)

## Where tests live

Rust → inline `#[cfg(test)]` modules + `crates/*/tests/`; Tauri `_impl` tests live at the bottom of
their owning files in `apps/tauri/src-tauri/src/`; TS → `src/lib/*.test.ts`; editor rules/bridge →
`packages/editor/src`; E2E → `tests/*.spec.ts`; sync scenarios → `tests/cross-platform-sync.mjs`
(helpers in `tests/lib/`).

## §2 mobile gotchas

From root §2 (mobile is native, not Tauri): a missing `vite-plugin-singlefile` during the
editor-bundle build means stale node_modules — run `pnpm install`. A locked iPhone yields
`FBSOpenApplicationErrorDomain error 7` on launch — unlock and relaunch.

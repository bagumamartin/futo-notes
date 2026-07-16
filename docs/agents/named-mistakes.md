# Named mistakes — full context and history

Linked from root [AGENTS.md](../../AGENTS.md) §6, which keeps each mistake as a tight one-liner
(name + the one-sentence rule) under the same A–E groupings. This doc holds the full explanatory
text for each. These are the failure modes that actually recur in this repo's history. If you feel
yourself about to do one, stop and apply the rule. CRITICAL markers are preserved.

## A. Data and render safety (CRITICAL)

- **M1 — Gated render.** Awaiting *anything* (prefs, scan, `getPlatformFS`, `invoke`) before
  `App.svelte` flips `initialized = true`. Every historical hang came from this.
  **Rule:** `initialized = true` flips synchronously; all loads run un-awaited afterward and apply
  reactively. Render the shell with empty state. A slow scan may delay list population, never the
  shell. Native mirrors this: I/O on `NoteVault` actor / `Dispatchers.IO`, `hasBootstrapped`
  distinguishes loading from empty.
- **M2 — Title transformation.** "Improving" a filename into a title (case, dash→space).
  **Rule:** the filename IS the title. `"grocery list.md"` → `"grocery list"`. `sanitizeTitle()`
  only strips filesystem-breaking characters. Never mutate filenames into titles.
- **M3 — Dev build touches prod data.** A debug build writing the user's real notes, or dev/prod
  resolving the same path. This burned badly enough to become three layered guards.
  **Rule:** dev/debug = bundle id `com.futo.notes.dev` ("FUTO Notes Dev") + notes root
  `~/Documents/fake-notes` (release: `com.futo.notes` + `~/Documents/futo-notes`). The split lives
  in Rust `default_root` (`apps/tauri/src-tauri/src/vault_location.rs`), iOS
  `#if FUTO_DEBUG_BUILD`, Android `BuildConfig.DEBUG`. The TS resolver MUST delegate to the Rust
  `resolve_default_notes_root` command — `documentDir()` looks identical in dev and release, so
  resolving in JS silently points dev at prod. `FUTO_NOTES_DATA_DIR` overrides both (worktree/test
  isolation). Never remove or weaken any of this.
- **M4 — Piecemeal destructive reset.** Wiping disk state but leaving module-level caches alive
  (`appState`, sync version watermarks), so the next sync resumes from a stale watermark and
  pulls nothing. **Rule:** a destructive reset must reset every module-level cache — stop live
  sync first, and prefer reloading the webview/process over trusting piecemeal invalidation.
- **M5 — Editor jank introduced by background work.** **Rule:** editor responsiveness is sacred.
  Sync, indexing, and saves must never block or delay typing; anything per-keystroke stays
  synchronous TS (see §4.2), everything else is backgrounded.

## B. The single-source rule

- **M6 — Reimplementing a note rule.** Writing tag/title/preview/CRUD logic in TS/Swift/Kotlin
  because it's "just a small helper". A rule that exists in two places WILL drift.
  **Rule:** the note domain is Rust (§4). If you need a rule in TS, it must already be in
  `packages/editor` and imported via `src/lib/rules.ts`; if it isn't there, add it to Rust and the
  conformance fixtures first.
- **M7 — One-sided rule edit.** Changing a rule in TS or Rust without the other side + fixtures.
  **Rule:** any rule change touches canonical TS (`packages/editor`) AND Rust
  (`futo-notes-model`), then regenerates fixtures (`pnpm exec tsx tests/conformance/generate.mjs`)
  and runs BOTH consumers (§7.3). CI's `--check` will catch you, but locally is cheaper.
- **M8 — Editing generated files.** `docs/spec/GAPS.md`, `ToolbarSpec.swift`/`ToolbarSpec.kt`,
  `apps/ios/Sources/Generated/*`, Android `uniffi/` bindings + `jniLibs`, `editor.html`.
  **Rule:** edit the source of truth (spec gap notes / `packages/editor/src/toolbar.ts` / the FFI
  crate / the web editor) and regenerate (`just spec-gaps`, `just toolbar-spec`,
  `scripts/build-rust-{ios,android}.sh`, `vite build --config vite.editor.config.ts`).
- **M9 — Stale FFI bindings.** Changing `futo-notes-ffi` (or a crate it re-exports) and testing
  against a native app built with old bindings — symptoms look like "my change did nothing" or
  Kotlin/Swift compile errors on missing symbols. **Rule:** after any FFI-visible crate change,
  rebuild via `just build-rust-ios` / `just build-rust-android` before building the shells (the
  `just *-native` recipes do this; direct `xcodebuild`/gradle invocations do not).
- **M10 — New cross-shell surface added to one shell.** A new `futoBridge` message or toolbar item
  handled on only one platform. **Rule:** the bridge contract (`packages/editor/src/bridge.ts`,
  `BRIDGE_VERSION`) is the source of truth; a new message needs BOTH hand-written hosts
  (`EditorWebView.swift` + `EditorWebView.kt`). Toolbar items go in `toolbar.ts` + regenerate
  (`just toolbar-spec`); behavior goes in the shared `TOOLBAR_EXEC` map — never in a shell.

## C. CI and release (the single most-churned area of this repo)

- **M11 — Silent green.** Special-casing an error to `exit 0` (or `-f`/`|| true` masking a
  failure), so a job "succeeds" while publishing nothing. **Rule:** a job that did not accomplish
  its purpose fails red. Assert outcomes (artifact exists, N objects uploaded), not the absence of
  exceptions. Keep the diagnostic, keep the non-zero exit.
- **M12 — CWD/path assumptions in CI.** A `cd` on one script line persists to the next; a relative
  path resolves somewhere else and `-f` hides it. **Rule:** in `.gitlab-ci.yml` scripts use
  `$CI_PROJECT_DIR`-anchored absolute paths only, and verify the effect of every destructive/
  cleanup line actually happened.
- **M13 — Tag-only jobs fail on first contact.** Publish/release jobs that only run at tag time
  fail on their first real run (missing env propagation into nested VMs, cold caches, wrong
  artifact paths) — this repo's tag list shows same-day retag pairs from exactly this.
  **Rule:** exercise any tag-gated job before tagging (manual trigger / temp branch rule); pass
  secrets into nested VMs explicitly; upload caches `when: always`. Use the `/ci-doctor` skill.
- **M14 — Test job not wired into `release:gate`.** A new test job that isn't in `release:gate`'s
  `needs:` list cannot stop a publish — this nearly shipped a broken release twice.
  **Rule:** every new CI test job gets added to `release:gate.needs`, same commit.
- **M15 — Loosening instead of root-causing.** Bumping timeouts, softening assertions, skipping
  scenarios to make a flake go away — history shows each of these came back.
  **Rule:** wait on conditions/events, not fixed timeouts; don't assert exact user-facing strings
  in cross-platform tests; one timeout bump with a comment is tolerable, a second bump on the same
  job means root-cause it now.
- **M16 — Committing artifacts and temp debug code.** Generated sources from a dev build, or a
  "(temp) debug trace" commit, landing on main and breaking release builds later.
  **Rule:** gitignore generated dirs before first build; review `git status` for `gen/`/generated
  paths before committing; temp debugging never lands on main.

## D. Fix and verification discipline

- **M17 — Fixing 1 of N occurrences.** The same constant/typo/pattern exists in sibling files and
  only one gets fixed. **Rule:** after any fix, grep for every other occurrence of the
  pattern/constant before committing; if it's duplicated, centralize or fix all and say so.
- **M18 — Claiming done without the chain.** Reporting a change complete after it compiles.
  **Rule:** run the verification chain for the deliverable type (§7) and report commands + results.
  If verification fails, iterate until it passes — do not report partial success as success.
- **M19 — Spec drift.** Changing behavior without touching `docs/spec/`.
  **Rule:** before changing behavior in an area, read `docs/spec/<area>.md`; after, update the
  line (and gaps → `just spec-gaps`). Use the `/spec-sync` skill.
- **M20 — Building from the wrong directory.** `pnpm run build` from a workspace resolves a
  different build script. **Rule:** build from the monorepo root; verify output includes
  `vite build` and `dist/assets/`. Also: `pnpm run dev` uses localhost APIs, `pnpm run build`
  points at production endpoints; `cargo build` needs a repo-root `dist/` to exist
  (`mkdir -p dist`).

## E. Platform traps (things that lie to you)

- **M21 — Trusting synthetic input and stale screenshots.** Programmatic DOM `click()` does NOT
  fire Svelte 5 handlers (tap at CSS-rect-center × devicePixelRatio via `adb input tap` instead);
  an unfocused Android emulator throttles Compose frames so `adb screencap` shows stale UI
  (verify via disk/logcat or force a real scroll); iOS 26 nav-bar toolbar items are invisible to
  the a11y tree and idb taps (list rows and the FAB work). **Rule:** when UI automation reports
  "nothing happened", suspect the tool before the app — check the playbooks in the `/verify`
  skill's `references/ios.md` and `references/android.md`.
- **M22 — Believing the wrong browser.** Playwright/agent-browser run WebKit/Chromium — they can
  never prove Windows WebView2 behavior (native drag-drop, NSIS installer, clean-machine launch:
  use the qemu VM harness in `scripts/win-vm/`), the real iOS keyboard (toolbar/inset bugs are
  invisible), or duplicate-dependency breakage. If the editor goes blank or decorations vanish
  after a dependency change, check for duplicated `@codemirror/*` packages first.
- **M23 — Updater signing order.** The detached `.sig` must be the LAST touch on artifact bytes —
  after the Linux mesa patch / macOS notarize / Windows Authenticode — or verification fails.
  Architecture + keys/trust boundary: `docs/release/updater.md`, `keys/README.md`. Local
  rehearsal: `just updater-localdev`. A localdev-signed artifact can never be accepted by a prod
  client — that asymmetry is the design, not a bug.

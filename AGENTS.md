# AGENTS.md — FUTO Notes Operating Manual

@README.md for project overview. @justfile for all commands.

FUTO Notes is an offline-first markdown notes app: one Svelte 5 web editor and one shared Rust
core, shipped as **three apps** — Tauri desktop, native SwiftUI iOS, native Compose Android — with
optional E2EE sync against an external server. This is the operating manual: where code goes, the
mistakes that recur here and the rule that prevents each, what "done" means per change, when to ask.
Every rule here is load-bearing. Rules marked **CRITICAL** protect user data or shipped behavior —
never weaken one to make a test pass, a build compile, or a pipeline go green. This is the
always-loaded core; detail lives in `docs/agents/*.md` (linked below) and nested `AGENTS.md` — read
the one for your layer or task.

## Mandatory modifying-agent organization standard

`docs/architecture/codebase-organization.md` is the canonical standard for code ownership,
placement, dependencies, naming, file design, comments, and test placement, throughout the
repository; nested `AGENTS.md` files add layer-specific rules on top of it.
Before any modifying work — a plan, or creating/editing/moving/renaming/deleting code, tests,
config, scripts, build/CI files, or architecture docs — read that standard completely, first line
through EOF (your own read, this task — not from memory or a summary), identify the narrowest owner,
and state that you read it and name the owner before presenting a plan or editing. Full activation
triggers, read-lease rules, and the `spec/`→`docs/spec/` interpretation note:
docs/agents/organization-protocol.md.

Apply organization guidance in this order:

1. System and explicit user instructions.
2. CRITICAL safety, data-integrity, compatibility, and behavioral rules in `AGENTS.md`.
3. Applicable requirements in `docs/spec/` and the nearest nested `AGENTS.md`.
4. `docs/architecture/codebase-organization.md`.
5. Existing implementation patterns.

If the standard conflicts with a higher-priority requirement, preserve the higher-priority
requirement and report the conflict.

In short: organize by the narrowest real owner, make shared code earn its scope, keep entry points
focused on orchestration, prefer precise names and explicit dependencies, co-locate tests, explain
only non-obvious intent in comments, and complete every structural move across code, tests,
configuration, and documentation.

---

## 1. Quick start

```bash
just install         # Install all workspace dependencies
just tauri-dev       # Tauri DESKTOP dev (Wayland-first, fixed port 5180)
just build           # TypeScript check + Vite build → dist/
just check           # spec-gaps + toolbar-spec + rust conformance + lint + tests + build
# Mobile = NATIVE shells (see §2), NOT Tauri:
just ios-native         # Native iOS app on a booted simulator
just ios-native-device  # Native iOS app on a connected iPhone (Debug)
just android-native     # Native Android (Compose) app on device/emulator
```

**Always use `just` from the monorepo root** — the justfile encodes config overlays, dev bundle
IDs, per-worktree isolation, and device detection. Never call `cargo tauri` directly; package.json
has toolchain scripts only (vite, vitest, playwright, eslint).

## 2. CRITICAL — mobile is native, not Tauri

To run, build, or install the app on a phone, use the **native shells** in `apps/ios` and
`apps/android`. There is no Tauri mobile shell — the legacy `cargo tauri ios/android` recipes were
**removed**. The natives are SwiftUI/Compose on the shared Rust core (`futo-notes-ffi`) + web editor.

| Goal | Command |
| --- | --- |
| iOS on the booted simulator | `just ios-native` |
| iOS on a connected iPhone (Debug, `com.futo.notes.dev`) | `just ios-native-device` |
| iOS **Release** on a connected iPhone (prod `com.futo.notes`) | `just deploy-ios` |
| Android (Compose) on a device/emulator | `just android-native` |
| Compile-only sanity (no install) | `just build-ios-native` / `just build-android-native` |

Build/launch gotchas (stale node_modules, locked-iPhone error 7): docs/agents/quality-bars.md.

## 3. Monorepo map

pnpm workspaces + a Cargo workspace. Layer-specific conventions live in nested AGENTS.md files
(`src/`, `apps/tauri/`, `crates/futo-notes-core/`, `packages/editor/`, `docs/spec/`, `factory/`) —
read the one for the layer you're editing.

```
src/                    ← Shared Svelte 5 app (UI, reactive state, sync coordination)
  lib/rules.ts          ← Hot-path shim re-exporting note rules from @futo-notes/editor
  lib/localNoteStore.ts ← Note/folder/search adapter; Rust in prod, memory in browser tests
  lib/platform/         ← Shell storage/images/capabilities, pathSafety, tauriPaths (non-note)
  editor-embed/         ← Entry for the single-file editor.html embedded in native shells
crates/
  futo-notes-core/      ← Hashing, E2EE crypto, sync payload prep/apply, 3-way merge, files.rs
  futo-notes-model/     ← Pure note decisions (id/tags/wikilinks/preview), no filesystem state
  futo-notes-store/     ← THE LOCAL NOTE ENGINE: vault, migrations, workflows, owned search
  futo-notes-sync/      ← E2EE sync orchestrator (push-first run_sync), SSE live loop
  futo-notes-search/    ← Tantivy BM25 engine + background indexer
  futo-notes-ffi/       ← UniFFI projection (NoteStore/SyncClient/rules); bindings gitignored
apps/
  tauri/                ← Tauri v2 desktop shell (local_notes_* / e2ee_* / OS glue)
  ios/                  ← Native SwiftUI app (xcodegen; Sources/Generated is generated)
  android/              ← Native Compose app (UniFFI Kotlin bindings + jniLibs are generated)
packages/
  editor/               ← Canonical TS hot-path rules + versioned futoBridge + toolbar manifest
docs/spec/              ← Behavioral source of truth for all three apps (§10)
tests/                  ← Playwright E2E, conformance fixtures, cross-platform sync harness
markdown-spec/          ← Editor decoration/cursor fixture corpus (YAML cases)
factory/                ← Obsidian-as-oracle editor comparison harness
```

- **Sync server**: external repo at `~/Developer/futo-notes-server`
  ([GitLab](https://gitlab.futo.org/futo-notes/futo-notes-server)) — the client uploads opaque
  blobs, encrypted client-side.

## 4. Where logic lives (decision procedure)

Ask, in order:

1. **A note rule or a filesystem mutation on the note tree?** → Rust (`futo-notes-model` /
   `futo-notes-core`). Reach it via `notes_*`/`search_*` Tauri commands on desktop and the
   `futo-notes-ffi` facade on native. **Never re-implement it in TS, Swift, or Kotlin** — one
   definition, three consumers, is what keeps the apps behaviorally identical.
2. **One of the note rules needed per keystroke?** (title/tag/id/preview/image) → the ONE
   sanctioned exception: a conformance-locked TS copy in
   `packages/editor/src/{filename,tags,preview,images}.ts`. Rust stays canonical; the TS copy is
   held bit-for-bit by `tests/conformance/*` (§7.3).
3. **View/reactive state/sync coordination/platform shell?** → TypeScript (`src/lib/`, components).
   `notesCache` in `notes.svelte.ts` is the single reactive source of truth.
4. **Compute-heavy or protocol-shaped?** (vector math, sync delta, hashing, crypto) → Rust.
5. **Ad-hoc OS access already covered by the platform layer?** (watcher, clipboard) → leave it;
   extend `PlatformFS`, never branch on platform inside components (`pnpm run lint:platform`).
6. **Two domain calls in sequence?** (create-then-write, rename-then-relink) → the workflow belongs
   in the domain (Rust `_impl` / FFI verb), not stitched at every call site — else each shell must
   remember the ordering invariant and one WILL drift (M6/M7).

**Push concerns down, not out.** If forgetting to add a line at every call site would cause a bug,
that line belongs in infrastructure (path safety, platform I/O, E2EE auth/persistence are the
existing examples — docs/agents/conventions.md); before copying a pattern, check for a shared helper.

## 5. Conventions

Cross-cutting rules; full per-layer conventions (TS/Svelte, Rust, CSS, git/process, docs) in
docs/agents/conventions.md and the nested `AGENTS.md` for the layer you're editing.

- Note/folder/search goes through `getLocalNoteStore()`; `PlatformFS` is only for shell storage,
  images, and capabilities. Components never invoke note commands or plugin-fs directly.
- Never hand-build note paths: `pathSafety.ts` (TS) / `futo_notes_core::files::safe_note_path`
  (Rust). The note cache is a projection — apply only the complete `LocalNoteMutation` Rust returns.
- Commits: `type(scope): imperative summary` (`feat|fix|docs|chore|ci|perf|refactor|build|test`);
  nontrivial fixes get a body naming the exact failure + root cause + a verification line. GitLab
  API via `$GITLAB_TOKEN` (curl example in docs/agents/conventions.md).
- Behavior changes update `docs/spec/<area>.md` in the same change (§10).

## 6. Named mistakes — and the rule that prevents each

The failure modes that actually recur in this repo's history — if you feel yourself about to do
one, stop and apply the rule. Full context and history per mistake: docs/agents/named-mistakes.md.

### A. Data and render safety (CRITICAL)
- **M1 — Gated render (CRITICAL).** Never await anything before `App.svelte` flips `initialized = true`; it flips synchronously and loads apply reactively.
- **M2 — Title transformation (CRITICAL).** The filename IS the title; `sanitizeTitle()` only strips filesystem-breaking characters — never mutate filenames into titles.
- **M3 — Dev build touches prod data (CRITICAL).** dev = `com.futo.notes.dev` + `~/Documents/fake-notes` via Rust `default_root`; the TS resolver MUST delegate to `resolve_default_notes_root`. Never weaken.
- **M4 — Piecemeal destructive reset (CRITICAL).** A destructive reset resets every module-level cache — stop live sync first, prefer reloading the webview/process.
- **M5 — Editor jank from background work (CRITICAL).** Editor responsiveness is sacred; per-keystroke work stays synchronous TS (§4.2), everything else is backgrounded.

### B. The single-source rule
- **M6 — Reimplementing a note rule.** The note domain is Rust (§4); a TS rule must already be in `packages/editor` via `src/lib/rules.ts`, else add it to Rust + fixtures first.
- **M7 — One-sided rule edit.** Any rule change touches canonical TS AND Rust, regenerates fixtures, and runs BOTH consumers (§7.3).
- **M8 — Editing generated files.** Edit the source of truth (spec gap notes / `toolbar.ts` / FFI crate / web editor) and regenerate; never hand-edit generated output.
- **M9 — Stale FFI bindings.** After any FFI-visible crate change, rebuild via `just build-rust-ios` / `just build-rust-android` before building the shells.
- **M10 — New cross-shell surface added to one shell.** The bridge contract (`bridge.ts`, `BRIDGE_VERSION`) is the source of truth; a new message needs BOTH hosts; toolbar behavior goes in the shared `TOOLBAR_EXEC` map, never in a shell.

### C. CI and release (the single most-churned area of this repo)
- **M11 — Silent green.** A job that did not accomplish its purpose fails red; assert outcomes, not the absence of exceptions. Keep the diagnostic and the non-zero exit.
- **M12 — CWD/path assumptions in CI.** Use `$CI_PROJECT_DIR`-anchored absolute paths only, and verify every destructive/cleanup line actually happened.
- **M13 — Tag-only jobs fail on first contact.** Exercise any tag-gated job before tagging; pass secrets into nested VMs explicitly; upload caches `when: always`. Use `/ci-doctor`.
- **M14 — Test job not wired into `release:gate`.** Every new CI test job gets added to `release:gate.needs`, same commit.
- **M15 — Loosening instead of root-causing.** Wait on conditions/events, not fixed timeouts; a second timeout bump on the same job means root-cause it now.
- **M16 — Committing artifacts and temp debug code.** Gitignore generated dirs before first build; review `git status` for generated paths; temp debugging never lands on main.

### D. Fix and verification discipline
- **M17 — Fixing 1 of N occurrences.** After any fix, grep for every other occurrence of the pattern/constant before committing; centralize or fix all and say so.
- **M18 — Claiming done without the chain.** Run the verification chain for the deliverable type (§7) and report commands + results; never report partial success as success.
- **M19 — Spec drift.** Read `docs/spec/<area>.md` before changing behavior; update the line (and gaps → `just spec-gaps`) after. Use `/spec-sync`.
- **M20 — Building from the wrong directory.** Build from the monorepo root; verify output includes `vite build` and `dist/assets/`. `cargo build` needs a repo-root `dist/` (`mkdir -p dist`).

### E. Platform traps (things that lie to you)
- **M21 — Trusting synthetic input and stale screenshots.** DOM `click()` doesn't fire Svelte 5 handlers; unfocused emulators show stale frames; iOS 26 nav-bar items evade the a11y tree — when automation reports "nothing happened", suspect the tool before the app.
- **M22 — Believing the wrong browser.** WebKit/Chromium can't prove Windows WebView2, the real iOS keyboard, or duplicate-dependency breakage; check for duplicated `@codemirror/*` first.
- **M23 — Updater signing order.** The detached `.sig` must be the LAST touch on artifact bytes; a localdev-signed artifact can never be accepted by a prod client (by design).

## 7. Quality bar per deliverable (checkable)

Run `pnpm exec tsc --noEmit | head -30` before any full build; pipe builds through `| tail -20`.
Every logic change ships with a test — no exceptions; a bug fix's regression test must fail before
the fix and pass after. Report commands run, pass/fail, and observed behavior; iterate until green,
never report partial success as success. Run the checklist for your deliverable type in
docs/agents/quality-bars.md (§7.1–§7.10).

## 8. Testing map

| Suite | Command | What it is |
|---|---|---|
| Rust conformance (fast) | `just test-rust` | model rules vs golden fixtures |
| Rust full workspace | `just test-rust-full` | all crates (needs `dist/`) |
| TS unit (curated) | `just test-unit` | whitelisted `src/lib` + scripts tests |
| TS unit full | `pnpm run test:unit:full` | all vitest |
| Editor package | `just test-editor` | `packages/editor` |
| Conformance staleness | `pnpm exec tsx tests/conformance/generate.mjs --check` | fixtures fresh? |
| Playwright smoke | `just test-e2e` | `tests/p0-regressions.spec.ts` |
| Playwright full | `just test-e2e-full` | all specs |
| Markdown spec corpus | `just test-markdown-spec` | decoration/cursor YAML cases |
| Cross-platform sync | `just test-cross-platform` | 2 real Tauri instances + server, ~26 scenarios |
| Android JVM | `just test-android-native` | native pure-logic tests |
| Desktop smoke | `just test-desktop-smoke` | MCP-bridge 4-check smoke |
| Everything local | `just check` | the pre-merge umbrella |

Where each suite's tests live: docs/agents/quality-bars.md ("Where tests live").

## 9. Verification tooling (drive the real apps)

**Web/desktop**: `agent-browser`; **Tauri desktop** ships the MCP bridge in debug builds. **Native
mobile has NO MCP bridge** — iOS via `xcrun simctl`+`idb`, Android via `adb`/uiautomator+CDP
(`just cdp-forward`); full playbooks in the `/verify` skill. **Parallel QA isolation** exists
(`just qa-claim`/`qa-status`/`qa-release`/`qa-server`) — never touch devices you didn't claim. Full
section (`window.__testSync` hook, logs, Windows VM): docs/agents/verification-tooling.md.

## 10. Behavioral spec — source of truth

`docs/spec/` states what the app should do, by surface (`app`, `editor`, `list`, `nav`, `tabs`,
`search`, `settings`, `sync`), across all three apps; a requirement exists in one place even when a
platform doesn't satisfy it yet. Read `docs/spec/<area>.md` **before** changing behavior in an area;
**after**, add or update the line (one behavior per line, platform tags `*(iOS)*`, `→ path` refs).
Known missing/divergent behavior = an inline `> **Gap:** ...` note; adding or closing one means
updating the note, running `just spec-gaps`, and committing the regenerated `GAPS.md`
(`just spec-gaps-check` fails on staleness and runs closure probes — when one fires, verify and
update the spec). Spec sits above `tests/conformance/*.json` (TS↔Rust parity) and
`markdown-spec/cases/*.yaml` (editor fixtures) — reference those, don't duplicate. The `/spec-sync`
skill encodes the full lifecycle, including the hidden-affordance checklist before recording a gap.

## 11. When uncertain — escalation rules

**Resolve on your own, in this order:** (1) `docs/spec/<area>.md`; (2) the fixture corpora
(`tests/conformance/`, `markdown-spec/cases/`); (3) the Rust crate source (canonical for the note
domain); (4) `git log` on the file + `docs/learnings/`; (5) the nested AGENTS.md. Never resolve
uncertainty by inventing a new pattern — find the existing one. **Act without asking** on anything
reversible and in-repo that follows from the request: fixes, tests, refactors within a layer,
running suites, dev builds, local installs, verified spec edits. On a pasted error: grep the message
→ read the source → `git log -5 -- <file>` → fix → verify; ask only when genuinely ambiguous.

**Stop and ask first — exact list:**
1. Anything under `keys/`, signing keys, or the updater trust boundary (M23).
2. Weakening or removing a CRITICAL guard: dev bundle id, `fake-notes` root, push-first sync,
   `release:gate` needs, the dep-guard, hash/crypto (`hash.rs` changes break sync for every client).
3. Destructive operations on real data: the user's `~/Documents/futo-notes`, the production server
   (elitedesk), dropping databases you didn't create, deleting tags, `git push --force`.
4. Publishing anything: Play/TestFlight uploads, tagging a release, posting to Zulip, F-Droid.
5. Changing intent: if a fix requires changing behavior the spec records (rather than closing a
   gap), surface the conflict — spec says what SHOULD be, code says what IS; don't silently change.
6. Cross-cutting protocol changes: sync payload shape, `BRIDGE_VERSION` bumps, `AppState` migrations.

- **Two-strikes rule.** If the same fix approach has failed twice, stop patching: re-diagnose from
  scratch, write down the competing hypotheses, pick the cheapest discriminating experiment (second
  opinion via `/codex:rescue`).
- **Contradiction rule.** If what you find contradicts the task's premise ("fix X" but X provably
  works; "delete Y, it's unused" but Y has callers), report the evidence before acting on the premise.
- **Flake rule.** First flake → root-cause it. You may bump one timeout once, with a comment naming
  what you waited for; a second bump on the same job is forbidden (M15).

## 12. Drift watchlist (same logic in ≥2 places — move in lockstep)

Conformance-locked or generated (safe, but regenerate on change): note and image rules TS↔Rust;
safe note IDs TS↔Rust; toolbar and bridge manifests → generated native specs; Rust vault image
extensions → generated UniFFI bindings for Swift/Kotlin; Rust Tauri sync records → generated TS.

Partially locked: `validateServerUrl` ×3 (TS/Kotlin/Swift — **the Swift copy has no automated
fixture check**); title constraints across the hot-path/native surfaces.

**Not locked — real drift risk.** If you touch one, touch all, and say so in the commit:
- Default notes-root split, 3 independent copies: Rust `vault_location.rs`, iOS `NotesStore.swift`,
  Android `NotesStore.kt`.
- Note sort order (`modified desc, id asc`): `notes.svelte.ts`, Rust store snapshots, iOS
  `resortInPlace`.
- Unique note-ID generation in Rust, TypeScript, Swift, and Kotlin.

## 13. Own the E2E experience

For demos, migrations, or "make the whole thing work on my machine" requests — own the full
client + server + data + launcher path until the user can open the app and see the result. Do not
hand off operational steps you can do yourself.

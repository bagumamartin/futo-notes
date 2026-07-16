# Conventions (full §5)

Linked from root [AGENTS.md](../../AGENTS.md) §5, which keeps the sharpest cross-cutting rules and
points here for the full per-layer conventions. Also read the nested `AGENTS.md` for the layer
you're editing.

## Code — TypeScript / Svelte
- Svelte 5 runes only: `$state`/`$derived`/`$effect`, module-level state in `.svelte.ts` files
  exposed as functions/getter-objects. **Never** `svelte/store`, `on:click`, or
  `createEventDispatcher` — use `onclick={...}` attributes and callback props
  (`onclose?`, `onchange?`). Props: `interface Props {...}` + `let {...}: Props = $props()`.
- Inside `$effect`, read callbacks/objects like `scrollParent`/`onchange` **lazily inside inner
  callbacks**, not in the effect body — otherwise they become dependencies and destroy/recreate
  the editor.
- Note/folder/search work goes through `getLocalNoteStore()`; `PlatformFS` is only for shell
  storage, images, and capabilities. Components never invoke note commands or plugin-fs directly.
  Sync keeps its dedicated `syncServiceE2ee.ts` shim.
- The note cache is a projection, not an optimistic owner. Apply only the complete
  `LocalNoteMutation` returned after Rust commits a workflow; it includes collision outcomes and
  backlink rewrites. User-facing sync errors funnel through `getSyncErrorMessage()`.
- Never hand-build note paths: `pathSafety.ts` (TS) / `futo_notes_core::files::safe_note_path`
  (Rust).
- New persisted setting: add the field to `AppState` (`src/shared/state/appState.ts`), guard it in
  `sanitize()`, default it in `defaultState()`, thread through the `AppPreferences` facade.
  UI-layout state (sidebar width, open folders, tabs) goes in `.app-config.json` via
  `getConfig`/`saveConfig`.
- Toasts from non-component code: `showGlobalToast()`. Dialogs: `confirmDialog()` /
  `ask()`/`message()` from `@tauri-apps/plugin-dialog` — **`window.confirm()`/`alert()` do not
  block in Tauri's webview.**

## Code — Rust
- Tauri local-note commands are projections over the one `LocalNoteStore` in `AppState`; do not
  recreate filesystem/search workflow logic in an adapter.
- `LocalNoteStore` serializes each note workflow and invokes its `BeforeWrite` hook for every
  affected filename **before** the first filesystem syscall. Desktop maps that hook to typed
  one-shot watcher suppression.
- Tempdirs in tests are hand-rolled (`temp_dir().join(format!(...))` + `AtomicU32` counter + pid)
  — no `tempfile` crate. Env-var tests serialize on a `static Mutex`.
- FFI errors are `#[derive(uniffi::Error, thiserror::Error)]` enums. The FFI builds use the dev
  profile (iOS) / `release-ffi` profile (Android) because the workspace release profile's
  `panic = "abort"` breaks UniFFI's `catch_unwind` — never "fix" the FFI build by switching it to
  the plain release profile.

## CSS
- Tailwind v4; theme tokens in the `@theme` block of `src/styles/theme.css`; dark mode via
  `[data-theme='dark']` overrides (no `dark:` variant).
- **IMPORTANT**: styles in `@layer(components)` lose to CodeMirror's unlayered CSS. CM6 overrides
  need `!important` inside layered CSS; `editor-ux.css` is imported unlayered on purpose.

## Git / process
- Commits: `type(scope): imperative summary` — types `feat|fix|docs|chore|ci|perf|refactor|build|test`,
  scopes are surfaces/platforms (`android`, `ios`, `editor`, `sync`, `ci`, ...). Nontrivial fixes
  get a body naming the exact failure (pipeline number, error string), the root cause, and a
  verification line ("Verified: assembleDebug green; …").
- Features and risky work go through branches + GitLab MRs; small self-contained fixes may land on
  main. Land migrations and perf work as **small per-concern commits** so pieces can be reverted
  individually.
- Releases are annotated `vX.Y.Z` tags. Android `versionCode = MAJOR*1e6 + MINOR*1e3 + PATCH`.
- GitLab API access: `$GITLAB_TOKEN` is in the shell:
  ```bash
  curl -s --header "PRIVATE-TOKEN: $GITLAB_TOKEN" \
    "https://gitlab.futo.org/api/v4/projects/futo-notes%2Ffuto-notes/pipelines?ref=main&per_page=1"
  ```

## Push concerns down, not out (§4)

If forgetting to add a line at every call site would cause a bug, that line belongs in
infrastructure. Existing examples: filename/path safety (`packages/editor/src/filename.ts`,
`src/lib/platform/pathSafety.ts`, `futo_notes_core::files`), platform I/O behind
`src/lib/platform/index.ts`, E2EE fetch/auth/persistence centralized in
`src/features/sync/syncServiceE2ee.ts`. Before copying a pattern from another file (auth headers,
try/parse/catch, validation), check whether a shared helper exists or should.

## Docs
- Behavior changes update `docs/spec/<area>.md` in the same change (§10).
- Hard-won debugging knowledge (a class of bug, not a single fix) becomes a
  `docs/learnings/*.md` postmortem.

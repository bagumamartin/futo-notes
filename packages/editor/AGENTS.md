# AGENTS.md - @futo-notes/editor

Canonical TypeScript hot-path note rules, the versioned `futoBridge` contract, and the toolbar
manifest. See [README.md](README.md) for how the package is consumed (TS source alias on
desktop, single-file `editor.html` bundle in the native WebViews).

Rust stays canonical for every note rule (root AGENTS.md §4). The rule files here are the ONE
sanctioned synchronous TS copy for per-keystroke work, held bit-for-bit against Rust by
`tests/conformance/*` (M6/M7).

## Lockstep rules (CRITICAL)

- **Rule files** (`filename.ts`, `tags.ts`, `preview.ts`, `images.ts`): never change one side
  alone. Any rule change edits BOTH this package and Rust (`futo-notes-model` /
  `futo_notes_core`), adds inputs to the relevant fixture group, regenerates fixtures, and runs
  both consumers — the full checklist is §7.3 in docs/agents/quality-bars.md.
- **`bridge.ts`**: source of truth for the editor ↔ native-host interface. A new message needs
  BOTH hand-written hosts (`apps/ios/Sources/EditorWebView.swift` +
  `apps/android/.../EditorWebView.kt`); bump `BRIDGE_VERSION` on breaking change — that bump is
  on the root stop-and-ask list (M10, §11).
- **`toolbar.ts`**: source of truth for the native toolbar surface. Edit here, then regenerate
  the native specs with `just toolbar-spec` — never edit `ToolbarSpec.swift`/`ToolbarSpec.kt`
  (M8). Toolbar behavior goes in the shared `TOOLBAR_EXEC` map, never in a shell.
- App code reaches the rules through the `src/lib/rules.ts` shim; keep that facade intact.

## Commands

```bash
just test-editor                                  # this package's Vitest suite
pnpm exec tsx tests/conformance/generate.mjs      # regenerate fixtures after a rule change
pnpm exec tsx tests/conformance/generate.mjs --check   # staleness check (CI runs this)
just test-rust                                    # Rust side of the conformance lock
just toolbar-spec / just toolbar-spec-check       # regenerate / verify native toolbar specs
just bridge-spec / just bridge-spec-check         # regenerate / verify native bridge coverage
```

## Verification (Required)

| What changed | Run |
|---|---|
| Rule file (`filename`/`tags`/`preview`/`images`) | The §7.3 checklist in docs/agents/quality-bars.md: both sides edited, fixtures regenerated, `pnpm run test:editor:minimal` + `just test-rust` green |
| `bridge.ts` | Both native hosts updated, `just bridge-spec-check`, and the embed still builds: `node_modules/.bin/vite build --config vite.editor.config.ts` |
| `toolbar.ts` | `just toolbar-spec` (commit the regenerated specs) + `just test-editor` |

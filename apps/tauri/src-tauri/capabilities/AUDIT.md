# Capability Audit (Phase 0 — Obsidian plugin shim prep)

See `/Users/justin/.claude/plans/ok-sketch-out-a-recursive-raven.md` for the full plugin-shim plan.

## Current capability surface

`default.json` grants the `main` window:

- All `dialog:*` operations
- `process:allow-restart`, `process:allow-exit`
- `clipboard-manager:allow-write-text`
- `opener:default`
- `core:window:*`
- `mcp-bridge:default` (debug builds)
- `fs:default` + scope `$HOME/**` + `/tmp/**`, with every fs op allowing `**`

## Tauri custom commands (defined in `src/core.rs`)

These are NOT gated by capability files — any caller of `invoke()` in the main webview can reach them. They include sync, e2ee, filesystem (`fs_*`), inference, and preferences ops.

## Threat model for plugin host

A plugin loaded via the Obsidian shim is **trusted code** (matches Obsidian's own model — see plan §"Trust model"). The question is not "can a plugin do X" but "what's the path of least resistance for an attacker if a curated plugin is compromised?"

### Path 1 — direct `invoke()` call

**Mitigated by `withGlobalTauri: false`** (commit landed Phase 0). `window.__TAURI__.core.invoke` is no longer exposed. A dev-only re-exposure in `src/main.ts` keeps `scripts/cdp-invoke.mjs` and the Tauri MCP bridge working in debug builds; production has no global.

### Path 2 — dynamic import of `@tauri-apps/api/core` from plugin scope

Plugin code is executed via `new Function('...', code)` (Phase 1). Bare specifiers like `import('@tauri-apps/api/core')` resolve only at build time via Vite — they fail at runtime in the browser. Plugin code can attempt to dynamic-import a known Vite chunk URL (`/assets/index-<hash>.js`), but chunk hashes are unpredictable per build.

**Defense in depth recommendation (deferred):** add a runtime check or stripped chunk for plugin-host context that prevents chunk URL probing. Tracked as a follow-up to Phase 1.

### Path 3 — DOM manipulation

A plugin can mount modals, inject CSS, simulate clicks. **Not mitigated** — same risk as Obsidian. Document in the install-time trust warning.

### Path 4 — `localStorage` / `IndexedDB` exfiltration

FUTO does not store secrets in browser storage today (sync credentials live in Tauri AppData via Rust). **Keep it that way** — any future caching of sensitive data must use the Rust-backed app state.

## Recommendations for future hardening (NOT Phase 0 scope)

1. **Per-command capability split.** Move `e2ee_*`, `core_apply_sync_delta_v2`, `notes_dir_override_save`, and `inference_test_embed` into a `core` capability granted only to FUTO's own windows. Plugin code would need explicit shim brokerage to reach them.
2. **Narrow `fs:scope` to the notes root only.** Today's `$HOME/**` is broader than the TS layer needs. Map every `@tauri-apps/plugin-fs` call site and emit a tight scope.
3. **Separate Tauri window for plugin host.** With zero capabilities and a postMessage broker. Plan §"Strict-sandbox alternative" — escape hatch if a CVE forces it.

## What "passes" Phase 0

- [x] `withGlobalTauri: false`
- [x] Dev-only re-exposure preserves existing dev workflow
- [x] Audit recorded
- [x] No regression in `just build` / `just test-unit`
- [ ] (Phase 1) Lint rule + shim directory + isolation Playwright spec

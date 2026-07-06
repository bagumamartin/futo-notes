# FUTO Notes — GPUI desktop (experimental)

> **Status: trial / evaluation — NOT the shipping desktop app.**
>
> This is an in-progress native-Rust rewrite of the FUTO Notes desktop client
> built directly on [GPUI](https://www.gpui.rs/) (the Zed UI framework), with a
> custom native markdown editor instead of the CodeMirror-in-a-webview editor.
> It exists so we can evaluate whether a native shell is a better path than the
> current web-based one. **The Tauri app in `apps/tauri` is still the shipping
> desktop client.** Nothing here is final; APIs, visuals, and feature coverage
> are still moving.

## Running each desktop version

Both share the same Rust note domain (`futo-notes-model` / `futo-notes-core`);
they differ only in the shell + editor.

| Version | What it is | Run it |
| --- | --- | --- |
| **Tauri (shipping)** | Svelte + CodeMirror in a Tauri v2 webview | `just tauri-dev` |
| **GPUI (this trial)** | Native Rust shell + native GPUI editor | `just gpui-dev` |

Release builds:

- Tauri: `just tauri-build` (or `just deploy-deb` / `just deploy-rpm`)
- GPUI: `just build-gpui`

Debug builds of both default the vault to `~/Documents/fake-notes` and honor
`FUTO_NOTES_DATA_DIR` (see `apps/gpui/src/paths.rs` and the Tauri
`default_notes_root`), so the trial never touches your production notes.

## What's covered so far

The native editor renders the live-preview markdown surface (headings,
emphasis, inline + fenced code with syntax highlighting, links/wikilinks,
blockquotes incl. nesting, task checkboxes, lists, tables, images, HR) and is
held to the shared `markdown-spec` conformance fixtures. The behavioral source
of truth for all three clients is `docs/spec/` — desktop-specific gaps are
tracked there.

Tests: `just test-gpui` (GPUI shell + native editor, incl. conformance).

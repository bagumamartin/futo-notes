# Obsidian Plugin Shim

Implements the mobile-compatible subset of the Obsidian plugin API on top of FUTO Notes internals.

See `/Users/justin/.claude/plans/ok-sketch-out-a-recursive-raven.md` for the full plan.

## Trust boundary

This directory is the **one-way valve** between plugin code and FUTO's privileged APIs. Plugin code (loaded via `new Function()` in Phase 1) sees `require('obsidian')` resolved to this module's exports and **nothing else**.

The lint rule in `eslint.config.js` enforces: **no `@tauri-apps/*` imports may appear in this directory**. Every privileged operation a plugin needs (filesystem, HTTP, dialog) goes through an explicit, audited wrapper in `src/lib/` outside this directory; the shim only re-exposes typed methods.

If you need to add a new shim method that touches Tauri, the implementation belongs in `src/lib/` (or `apps/tauri/src-tauri/`), and this dir imports the FUTO-internal helper.

Current state: **Phase 0 placeholder.** Real shim modules land in Phase 1.

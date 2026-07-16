# Verification tooling — drive the real apps (full §9)

Linked from root [AGENTS.md](../../AGENTS.md) §9, which keeps the short pointer. This holds the
full section.

- **Web/desktop UI poking**: `agent-browser` (faster than Playwright MCP, handles CM6 typing,
  annotated screenshots — run with no args for the reference). **Tauri desktop**: the MCP bridge
  (`driver_session`, `webview_*`) ships in desktop debug builds.
- **Native mobile has NO MCP bridge**: iOS via `xcrun simctl` + `idb`; Android via `adb` /
  uiautomator + CDP (`just cdp-forward`, then `node scripts/cdp-invoke.mjs "document.title"`).
  Full playbooks: `/verify` skill `references/ios.md`, `references/android.md`. Android emulator →
  host services via `10.0.2.2`.
- **Sync in debug builds**: prefer the `window.__testSync` hook over UI automation —
  `connect(serverUrl, password)`, `connectE2ee(...)`, `status()`, `syncNow()`, `syncE2ee(pw)`,
  `disconnect()`/`disconnectE2ee()`.
- **Parallel QA isolation**: `just qa-claim` / `qa-status` / `qa-release` / `qa-server` — worktree
  → slot → pooled devices (`futo-qa-0..6`) + per-slot sync server. Never touch devices you didn't
  claim; adb forward ports are machine-global.
- **Logs**: `just emu-logs` (tag-scoped logcat), `just sim-logs` (os_log; `print()` needs
  `xcrun simctl launch --console-pty booted com.futo.notes.dev`).
- **Windows/WebView2**: qemu Win11 harness in `scripts/win-vm/` (see its README).

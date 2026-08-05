# Gap Inventory — GENERATED, do not edit

One line per inline `> **Gap:**` note in docs/spec/*.md (the source of
truth). Regenerate with `just spec-gaps`; `just spec-gaps-check` (part of
`just check`) fails when this file is stale and runs closure probes that
flag gaps the codebase suggests have been implemented.

## app.md

- [app.md:76](app.md#L76) — Android pre-11 (API < 30) devices can't use Device storage (All-files access is an API-30 mechanism) — they only get App storage, so their vault is not visible in a file manager. *(Android)*
- [app.md:80](app.md#L80) — The vault folder is fixed per mode and not a user-pickable arbitrary directory on mobile (desktop allows a custom folder); iOS has no iCloud Drive vault option. Both are possible follow-ups. *(iOS / Android)*

## editor.md

- [editor.md:54](editor.md#L54) — refusing to save is a symptom, not the intended end state — TipTap's Markdown serializer cannot re-emit these shapes faithfully, so the editor declines and sends the user to source mode instead of round-tripping correctly. Closing it needs escaping fixes upstream of the sidecar. Two measured scopes (2026-08-04, 2,608-note reference vault): per-block refusal hits 0.38% of edits and 1.19% of notes; and a note whose block map cannot be built at all opens in `exact-only` mode where every edit anywhere in it fails closed — 5 notes (0.19%), of which 4 have one Markdown list mixing task items with plain items (marked emits one `list` token where TipTap parses two nodes) and 1 has a whitespace-only line lexed as a paragraph token that does not survive as a node. `LocalizedMarkdownSession.preservationBlocker` names which.
- [editor.md:131](editor.md#L131) — the TipTap opt-in editor's initial Markdown parse is still too slow for a default release on very large notes: the adversarial 10 MB fixture takes about 21 seconds to open (5 MB about 6 seconds), even though typing and saving are responsive once mounted. The cost is SUPER-LINEAR, not a constant factor — 98-100% of open time is the initial marked parse, and 2026-08-04 load-stat measurements put it at 73 ms for 1k lines, 5.5 s for 10k, and 210 s for 50k. One note of 2,608 in the reference vault already exceeds the 1 s budget (4.6 s at 13.9k lines). A fix needs incremental parsing AND incremental block-map construction together, because the exact-source sidecar needs the whole token stream. The rollout must remain opt-in until large-note opening has a product decision (faster parser, worker/progressive load, or an explicit source-mode threshold). → `tiptap-large-note-performance.spec.ts`
- [editor.md:303](editor.md#L303) — the **native** shells (iOS/Android) no-op a broken wikilink tap — the editor embed posts `openNote` only for a _resolved_ link, so a broken tap neither opens nor (on first edit) creates the target note the way desktop does. _(native shells)_ → editor-embed/main.ts
- [editor.md:369](editor.md#L369) — iOS native still lacks an explicit `WKWebView` navigation-policy guard (the `openUrl` bridge covers taps on decorated links, but a programmatic top-level navigation inside the WebView is not yet policed).
- [editor.md:552](editor.md#L552) — Clipboard image paste is verified on Linux (WebKitGTK), Windows (WebView2), native Android (emulator, 2026-06-22), and **macOS desktop** (Tauri/WKWebView — real clipboard image + real Cmd+V through the `looksLikeImagePaste` → `fs_paste_clipboard_image` fallback, verified in the 2026-07-02 full-spec QA pass). The iOS path is wired both ways: the embed posts `saveImageData` when WKWebView exposes the pasted image File, and falls back to the payload-less `pasteClipboardImage` (bridge contract v5) when WKWebView hides the bitmap — EditorWebView.swift's `clipboardImageData()` then reads it off `UIPasteboard.general` (raw png/jpeg, else UIImage→PNG) and saves through `VaultImages.save`, the SAME vault path as the picker. Compiles clean (`just build-ios-native`). What remains is on-device end-to-end QA on **native iOS only**: copy a screenshot / "Copy Image", paste into the editor, confirm a vault blob + `![](image-…)` insert. (bridge added 2026-06-26)

## list.md

- [list.md:37](list.md#L37) — *(Android)* A **sync live pull** that creates or re-ranks a note while the list is composed at the top still relies on LazyListState key anchoring, so the remotely-changed row can land above the viewport until the user drags. Same anchoring class as the local-edit invisibility bug fixed 2026-07-02 (local create/edit now re-pin via `requestScrollToItem` on the FAB path and a pop-time resort in `AppShell.pop()`); the `reloadAsync` sync-pull path has no at-top re-pin yet. → NotesStore.kt `reloadAsync`, MainActivity.kt `AppShell.pop`
- [list.md:67](list.md#L67) — Tauri desktop sidebar note rows show the **title only** — no body preview at all. The single-line, markdown-opaque `make_preview` snippet appears on the For-You feed cards (`ForYouPage.svelte`), not in the sidebar rows. The rich multi-line preview is native-only (iOS + Android) for now.
- [list.md:246](list.md#L246) — the native shells expose no folder-rename affordance yet — the folder long-press menu offers Delete only (iOS `NoteListView.swift`, Android `NoteListScreen.kt`). The shared `NoteStore.renameFolder` contract exists; only the native UI affordance remains. *(native shells)*
- [list.md:254](list.md#L254) — the native shells can move a *note* into a folder ("Move to Folder…") but expose no folder-move affordance — moving a folder itself belongs in the folder long-press menu alongside Rename and Delete, and the shared `NoteStore` FFI facade has no move-folder primitive. *(native shells)*

## nav.md

- [nav.md:13](nav.md#L13) — *(accessibility — fix did not take effect at runtime)* The iOS list nav-bar controls — the **gear** (Settings), the **cloud** (Sync), and the **"+"** create-note menu — carry explicit `accessibilityLabel`s ("Settings" / "Sync" / "New note or folder"), a `.isButton` trait, stable `accessibilityIdentifier`s (`nav-settings` / `nav-sync` / `nav-create`), and distinct `ToolbarItem(id:)`s in code (added 2026-06-26), but the runtime check the gap was waiting on **failed**: an `idb ui describe-all` pass on the iOS 26.5 simulator (2026-07-02, during a QA run) shows the list nav-bar controls as **unlabeled Groups** — no labels, identifiers, or button traits surface in the AX tree, and automation must tap them by screenshot coordinates. (The editor's nav bar is fine — its "…" exposes AXLabel "More".) Needs investigation into why SwiftUI toolbar-hosted labels don't reach the AX tree here. → NoteListView.swift toolbar
- [nav.md:44](nav.md#L44) — on-device autofocus QA is partly done. iOS: opening an EXISTING note stays keyboard-less — verified on the simulator 2026-07-13 (no editor accessory toolbar appears on open; it only appears after tapping the body). iOS new-note autofocus (editor body raises the keyboard) is inspection-confirmed only — the nav-bar "New Note" menu is not idb-drivable on iOS 26 (M21), so it wasn't exercised. Android (existing keyboard-less + native-title autofocus) is still pending. *(native shells)*

## sync.md

- [sync.md:705](sync.md#L705) — Android leaves the open editor bound to the deleted id (its snapshotFlow adopt early-returns on the missing note); the peer-delete close/keep + banner is not yet ported there.

_14 gaps._

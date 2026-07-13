# L1-2b — relink inside the domain (design, delivered by the L1-2 fixer 2026-07-13)

Split from L1-2. Moves wikilink relink inside the rename/move domain verbs, returning changed-note
ids, killing the per-call-site rename→relink invariant on all three platforms. Desktop half is
fully verifiable on Linux; Swift/Kotlin edits + device QA need the macOS host and MUST land in the
same packet as the FFI signature change (M9/M10).

## (a) Shared-crate suppression hook + FFI signature
- New model verb (crud.rs):
  `pub struct RenameOutcome { pub final_id: String, pub relinked: Vec<NoteMetadata> }`
  `pub fn rename_note_relinked(base, old_id, new_id, on_before_write: &mut dyn FnMut(&str)) -> Result<RenameOutcome, String>`
  Body: `let final_id = rename_note(base, old, new)?;` then a relink pass that, for each note whose
  body actually changes, calls `on_before_write(&note.id)` IMMEDIATELY before `write_note`, collects
  that note's rebuilt `NoteMetadata`. Return `{final_id, relinked}`.
- Refactor `relink_note_references` (wikilinks.rs) to take the same hook and return `Vec<NoteMetadata>`;
  keep the current `-> Result<u32>` as a thin wrapper (`.map(|v| v.len() as u32)`). Add a
  `move_note_relinked` mirror for the folder-move path.
- Why the hook: the batch relink writes N files via `model::write_note`, which does NOT touch the
  Tauri WatcherSuppression. Today each relink write goes through the `notes_write` command
  (per-write suppression). A single Rust relink command bypasses that → the desktop reacts to its
  own writes. The hook lets the caller register suppression per file WITHOUT the model crate
  depending on Tauri.
- FFI (futo-notes-ffi/src/lib.rs): change `rename` (:186) and `move_note` (:191) to call the
  `_relinked` verbs with a NO-OP hook (native has no Tauri watcher — today's native relink registers
  no suppression, so no-op is correct) and return a new `uniffi::Record { final_id, relinked_ids: Vec<String> }`
  (ids only over FFI; native re-derives metadata from its own reload). DELETE the standalone
  `relink` method (:204). M10 cross-shell surface change: bindings regen + both native hosts move together.
- Tauri `notes_rename`/`notes_move` commands (note_commands.rs rename_impl :244 / notes_move_impl :286):
  call the `_relinked` verb passing `|f| suppression.register(&format!("{f}.md"))` as the hook;
  return `{finalId, relinked: Vec<NoteMeta>}`.

## (b) Native call sites that stop double-relinking (grep-confirmed complete)
- iOS NotesStore.swift:66 (`NoteVault.rename`) and :73 (`NoteVault.moveNote`) — delete `try? core.relink(...)`;
  runs inside the actor, so the "no scan observes the moved-but-not-relinked window" invariant is
  now atomic in Rust (comment at :62-64 stays true).
- Android NoteEditorScreen.kt:318 (after rename), :612 (after move); NoteListScreen.kt:302 (list rename) —
  delete these `store.relink(...)` calls.
- Android NotesStore.kt: delete standalone `relink` (:398-412); fold its reload+rescan into
  `rename`(:366)/`moveNote`(:375) using returned ids (see c).
- FFI relink method (lib.rs:204) deleted. No other relink callers (folder-delete uses
  `delete_folder_move_up`, already relinks inside the model, untouched).

## (c) Changed-ids return shape + per-consumer use (load-bearing: preserve Android's search rescan)
- Tauri → `{finalId: string, relinked: NoteMeta[]}` (full meta). FFI → `{finalId, relinkedIds: string[]}`.
- Desktop (notes.svelte.ts): rename site (:328) and move site (:453) DELETE `rewriteWikilinksForRename`;
  apply `finalId` + upsert each `relinked` NoteMeta into notesCache and `addToSearchIndex` +
  `engineNotify('change', id.md)` per relinked id. KEEP `rewriteWikilinksForRename` for folder
  rename (moveNotesUnderPrefix :512 → renameFolder) — separate verb, out of scope.
  Implementer: confirm whether MiniSearch needs the full body; if so add `body` to the Tauri record
  to avoid N re-reads (Tantivy re-reads from disk on its own, ids suffice).
- iOS (NotesStore.swift:322 `rename`): keep `reload()`; replace `search.noteRenamed(from,to)` with
  `search.noteRenamed(oldId, finalId)` PLUS `for id in relinkedIds { search.noteChanged(id) }` —
  this also closes a LATENT iOS search-staleness bug (today only the renamed note is re-keyed).
- Android (NotesStore.kt:366 `rename` / :375 `moveNote`): keep `reload(); signalLocalChange()`;
  replace single `notifyEngine{notifyRenamed(old,final)}` with `notifyRenamed` +
  `for (id in relinkedIds) notifyEngine{ notifyChanged("$id.md") }`. Regression guard: the OLD
  flow's `store.relink` did `if(rewritten>0){reload();rescan()}`; the NEW flow must rescan
  co-changed notes from the returned ids, NOT rely on a second relink call returning >0.

## (d) Tests that lock it
- Rust unit (crud.rs): vault where B,C contain `[[old]]`, D doesn't → assert final_id; relinked ==
  {B,C}; capturing-closure hook called with exactly B.md, C.md BEFORE their writes; self-link in
  the renamed note follows. Mirror for `move_note_relinked`.
- Existing `crates/futo-notes-model/tests/relink.rs` stays green (count wrapper preserved).
- Cross-platform scenario: "rename with backlinks relinks and re-indexes" — A: note X + Y containing
  `[[X]]`; A renames X→Z; assert Y syncs to B as `[[Z]]` AND a backlink search on A returns Y
  (proves index refresh for co-changed notes). Register in the `scenarios` array; 30/30 +1.
- Android JVM: NotesStore-level test asserting `notifyChanged` fires once per relinked id after rename.
- Native device QA (macOS host): rename note with 2 backlinks on iOS + Android; backlinks update in
  list AND search for the new name surfaces the backlinking notes.

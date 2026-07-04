//! Vault filesystem access. All functions here do blocking I/O — call them
//! from the background executor only (never on the UI thread; see the
//! never-gate-render rule in docs/spec/app.md).
//!
//! The mutation API (create/delete/rename/move note, folder ops, images) is the
//! GPUI port of `apps/tauri/src-tauri/src/notes.rs` + the image/prune bits of
//! `core.rs`: every mutation registers the touched relative filename(s) in the
//! shared [`SuppressionMap`] BEFORE touching disk so the watcher echo for our
//! own write is swallowed (the optimistic `NotesStore` update is the only
//! refresh). Path safety + collision resolution + wikilink relinking are reused
//! from `futo-notes-model` — this layer never re-implements a note rule.

use std::path::{Path, PathBuf};

use crate::paths;
use crate::services::watcher::{suppress_filename, SuppressionMap};
use futo_notes_core::files::{file_mtime_ms, now_ms, safe_note_path};
use futo_notes_model::{
    self as model, is_image_filename, make_preview, make_rich_preview, note_tags,
    relink_note_references, sanitize_folder_path, split_id, NoteMetadata, FALLBACK_TITLE,
};

pub struct VaultSnapshot {
    pub notes: Vec<NoteMetadata>,
    pub folders: Vec<String>,
}

/// Full scan for startup / rescans. Seeds the welcome note into an empty
/// vault first (same behavior as the Tauri + native shells).
pub fn load_snapshot() -> Result<VaultSnapshot, String> {
    let root = paths::notes_root()?;
    if let Err(err) = futo_notes_model::seed_if_empty(&root) {
        // Non-fatal: an unseeded empty vault still renders the empty state.
        eprintln!("welcome-note seed failed: {err}");
    }
    Ok(VaultSnapshot {
        notes: futo_notes_model::scan_notes(&root),
        folders: futo_notes_model::scan_folders(&root),
    })
}

pub fn read_note(id: &str) -> Result<String, String> {
    let root = paths::notes_root()?;
    Ok(futo_notes_model::read_note(&root, id))
}

/// Full reset (Settings → Danger zone): remove EVERYTHING under the vault root
/// — notes, images, folders, and the dotfiles (`.app-state.json`,
/// `.e2ee-state.json`, `.crashlogs`, …). Ports the Tauri `deleteAllContent`
/// (which `deleteAllNotes` calls): it wipes every top-level entry rather than
/// walking note ids, so orphaned blobs and app-data files go too. The caller
/// reseeds by re-running [`load_snapshot`] (its `seed_if_empty`).
pub fn delete_all_content() -> Result<(), String> {
    let root = paths::notes_root()?;
    for entry in std::fs::read_dir(&root).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let result = if path.is_dir() {
            std::fs::remove_dir_all(&path)
        } else {
            std::fs::remove_file(&path)
        };
        result.map_err(|e| format!("{}: {e}", path.display()))?;
    }
    Ok(())
}

// ── Single-note metadata (watcher/mutation incremental application) ─────────

/// Build one note's [`NoteMetadata`] + content from disk in a single read. The
/// incremental equivalent of one `scan_notes` iteration; the content is
/// returned alongside so callers that need the body (e.g. the sync live-pull
/// adoption path) don't re-read the file.
fn build_metadata_with_content(base: &Path, id: &str) -> Result<(NoteMetadata, String), String> {
    let path = safe_note_path(base, id)?;
    let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
    let content = std::fs::read_to_string(&path).unwrap_or_default();
    let (folder, title) = split_id(id);
    let note = NoteMetadata {
        id: id.to_string(),
        title,
        folder,
        modified_ms: file_mtime_ms(&meta),
        preview: make_preview(&content),
        rich_preview: make_rich_preview(&content),
        tags: note_tags(&content),
    };
    Ok((note, content))
}

/// Build one note's [`NoteMetadata`] from disk — the incremental equivalent of
/// one `scan_notes` iteration, used by the watcher drain (Add/Change) and after
/// a create/rename/move to upsert a single row without re-scanning the vault.
fn build_metadata(base: &Path, id: &str) -> Result<NoteMetadata, String> {
    build_metadata_with_content(base, id).map(|(meta, _)| meta)
}

/// Public: build metadata for `id` under the resolved vault root.
pub fn read_metadata(id: &str) -> Result<NoteMetadata, String> {
    let root = paths::notes_root()?;
    build_metadata(&root, id)
}

/// Public: build metadata AND read content for `id` in one disk read. Used by
/// the sync controller's peer-update path, which upserts the list row AND may
/// adopt the new content into the open editor.
pub fn read_note_and_meta(id: &str) -> Result<(NoteMetadata, String), String> {
    let root = paths::notes_root()?;
    build_metadata_with_content(&root, id)
}

// ── Directory pruning (port of core::prune_empty_parent_dirs) ───────────────

/// Walk up from `path` removing empty directories until `base` or a non-empty
/// directory. Never removes `base`. Mirrors `core::prune_empty_parent_dirs`.
pub(crate) fn prune_empty_parent_dirs(base: &Path, path: &Path) {
    let mut cursor = match path.parent() {
        Some(p) => p.to_path_buf(),
        None => return,
    };
    loop {
        if cursor == base || !cursor.starts_with(base) {
            return;
        }
        match std::fs::read_dir(&cursor) {
            Ok(mut iter) => {
                if iter.next().is_some() {
                    return;
                }
            }
            Err(_) => return,
        }
        if std::fs::remove_dir(&cursor).is_err() {
            return;
        }
        let parent = match cursor.parent() {
            Some(p) => p.to_path_buf(),
            None => return,
        };
        cursor = parent;
    }
}

// ── Note mutations (ports of apps/tauri/src-tauri/src/notes.rs `_impl`s) ─────

fn write_note_impl(
    base: &Path,
    suppressed: &SuppressionMap,
    id: &str,
    content: &str,
) -> Result<(), String> {
    // Suppression-first (like every other mutation): register the note's echo
    // BEFORE the atomic write so the watcher swallows our own save and the
    // optimistic `NotesStore` update is the only refresh.
    suppress_filename(suppressed, &format!("{id}.md"));
    model::write_note(base, id, content)
}

/// Persist `content` to note `id` (the debounced editor save / boundary flush).
/// Suppresses its own watcher echo, then returns the note's fresh metadata so
/// the caller can `NotesStore::upsert` without a second disk read.
pub fn write_note(
    suppressed: &SuppressionMap,
    id: &str,
    content: &str,
) -> Result<NoteMetadata, String> {
    let root = paths::notes_root()?;
    write_note_impl(&root, suppressed, id, content)?;
    build_metadata(&root, id)
}

fn create_note_impl(
    base: &Path,
    suppressed: &SuppressionMap,
    folder: &str,
    title: &str,
) -> Result<String, String> {
    // create_note resolves the unique id internally; suppress the resolved
    // id's echo right after (the write is well inside the 5s suppression TTL).
    let id = model::create_note(base, folder, title)?;
    suppress_filename(suppressed, &format!("{id}.md"));
    Ok(id)
}

/// Create a new "Untitled" note in `folder` (`""` = vault root). Returns the
/// created note's metadata (collision-resolved id). Suppresses its watcher echo.
pub fn create_note(suppressed: &SuppressionMap, folder: &str) -> Result<NoteMetadata, String> {
    let root = paths::notes_root()?;
    let id = create_note_impl(&root, suppressed, folder, FALLBACK_TITLE)?;
    build_metadata(&root, &id)
}

/// Create a note titled `title` in `folder` (`""` = vault root). Backs the
/// broken-wikilink create-on-missing path (editor.md): the id is `make_id`'d
/// from folder+title (sanitizing both) and collision-resolved. Returns the
/// created note's metadata. Suppresses its watcher echo.
pub fn create_note_titled(
    suppressed: &SuppressionMap,
    folder: &str,
    title: &str,
) -> Result<NoteMetadata, String> {
    let root = paths::notes_root()?;
    let id = create_note_impl(&root, suppressed, folder, title)?;
    build_metadata(&root, &id)
}

fn delete_note_permanent_impl(
    base: &Path,
    suppressed: &SuppressionMap,
    id: &str,
) -> Result<(), String> {
    suppress_filename(suppressed, &format!("{id}.md"));
    let path = safe_note_path(base, id)?;
    model::delete_note(base, id)?;
    // Permanent delete + prune now-empty ancestor folders (list.md: no trash in
    // the UI flow; deleting the last note in a folder prunes it).
    prune_empty_parent_dirs(base, &path);
    Ok(())
}

/// Permanently delete a note (no trash — list.md) and prune now-empty ancestors.
pub fn delete_note_permanent(suppressed: &SuppressionMap, id: &str) -> Result<(), String> {
    let root = paths::notes_root()?;
    delete_note_permanent_impl(&root, suppressed, id)
}

fn rename_note_impl(
    base: &Path,
    suppressed: &SuppressionMap,
    old_id: &str,
    new_id: &str,
) -> Result<String, String> {
    suppress_filename(suppressed, &format!("{old_id}.md"));
    suppress_filename(suppressed, &format!("{new_id}.md"));
    let final_id = model::rename_note(base, old_id, new_id)?;
    if final_id != new_id {
        suppress_filename(suppressed, &format!("{final_id}.md"));
    }
    // Rewrite wikilinks pointing at the renamed note (self-link handled inside).
    relink_note_references(base, old_id, &final_id)?;
    Ok(final_id)
}

/// Rename/move a note. Returns the final (collision-resolved) note's metadata;
/// the caller supplies the old id for tab/store bookkeeping.
pub fn rename_note(
    suppressed: &SuppressionMap,
    old_id: &str,
    new_id: &str,
) -> Result<NoteMetadata, String> {
    let root = paths::notes_root()?;
    let final_id = rename_note_impl(&root, suppressed, old_id, new_id)?;
    build_metadata(&root, &final_id)
}

fn move_note_impl(
    base: &Path,
    suppressed: &SuppressionMap,
    id: &str,
    folder: &str,
) -> Result<String, String> {
    suppress_filename(suppressed, &format!("{id}.md"));
    let final_id = model::move_note(base, id, folder)?;
    if final_id != id {
        suppress_filename(suppressed, &format!("{final_id}.md"));
    }
    relink_note_references(base, id, &final_id)?;
    Ok(final_id)
}

/// Move a note into `folder` (`""` = root), keeping its leaf. Returns the final
/// note's metadata; the caller supplies the old id for bookkeeping.
pub fn move_note(
    suppressed: &SuppressionMap,
    id: &str,
    folder: &str,
) -> Result<NoteMetadata, String> {
    let root = paths::notes_root()?;
    let final_id = move_note_impl(&root, suppressed, id, folder)?;
    build_metadata(&root, &final_id)
}

// ── Folder mutations ────────────────────────────────────────────────────────

fn folder_abs(base: &Path, clean: &str) -> PathBuf {
    let mut abs = base.to_path_buf();
    for component in clean.split('/') {
        abs.push(component);
    }
    abs
}

fn create_folder_impl(base: &Path, path: &str) -> Result<String, String> {
    let clean = sanitize_folder_path(path);
    if clean.is_empty() {
        return Err("Invalid folder name".to_string());
    }
    // Hard guard (list.md): block the idempotent create_dir_all from silently
    // merging into an existing folder. The live dialog also gates on a
    // case-insensitive sibling collision; this catches the exact-path case.
    if folder_abs(base, &clean).exists() {
        return Err("A folder with this name already exists".to_string());
    }
    model::create_folder(base, path)
}

/// Create a folder at `path` (relative to the vault root, `parent/name`).
/// Returns the sanitized path created. Errs on an existing folder.
pub fn create_folder(path: &str) -> Result<String, String> {
    let root = paths::notes_root()?;
    create_folder_impl(&root, path)
}

fn rename_folder_impl(
    base: &Path,
    suppressed: &SuppressionMap,
    from: &str,
    to: &str,
) -> Result<Vec<(String, String)>, String> {
    let from_clean = sanitize_folder_path(from);
    let to_clean = sanitize_folder_path(to);
    if from_clean.is_empty() || to_clean.is_empty() {
        return Err("Invalid folder name".to_string());
    }
    if from_clean == to_clean {
        return Ok(Vec::new());
    }
    let from_abs = folder_abs(base, &from_clean);
    let to_abs = folder_abs(base, &to_clean);
    if !from_abs.exists() {
        return Err("source folder does not exist".to_string());
    }
    if to_abs.exists() {
        return Err("A folder with this name already exists".to_string());
    }
    // Compute the (old_id → new_id) remap for every note under `from/` BEFORE
    // the rename so open tabs can follow (a directory rename fires no per-file
    // watcher events on macOS).
    let prefix = format!("{from_clean}/");
    let affected: Vec<(String, String)> = model::scan_notes(base)
        .into_iter()
        .filter(|n| n.id.starts_with(&prefix))
        .map(|n| {
            let tail = &n.id[from_clean.len()..]; // includes the leading '/'
            (n.id.clone(), format!("{to_clean}{tail}"))
        })
        .collect();
    for (old, new) in &affected {
        suppress_filename(suppressed, &format!("{old}.md"));
        suppress_filename(suppressed, &format!("{new}.md"));
    }
    if let Some(parent) = to_abs.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    std::fs::rename(&from_abs, &to_abs).map_err(|e| e.to_string())?;
    // Rewrite wikilinks for each moved note (folders.svelte.ts parity).
    for (old, new) in &affected {
        relink_note_references(base, old, new)?;
    }
    Ok(affected)
}

/// Rename/move a folder subtree from `from` to `to` (both relative to the vault
/// root). Returns the (old_id, new_id) pairs of moved notes so open tabs can
/// follow. Rewrites wikilinks for every moved note.
pub fn rename_folder(
    suppressed: &SuppressionMap,
    from: &str,
    to: &str,
) -> Result<Vec<(String, String)>, String> {
    let root = paths::notes_root()?;
    rename_folder_impl(&root, suppressed, from, to)
}

/// Delete a folder with the non-destructive move-up semantic (list.md): every
/// contained note moves to the parent folder (deeper structure preserved,
/// collisions get `-2`/`-3`), wikilinks are rewritten, then the empty folder is
/// removed. Returns the number of notes moved. Delegates entirely to the shared
/// model primitive; the caller rescans + prunes tabs after.
pub fn delete_folder_move_up(folder: &str) -> Result<u32, String> {
    let root = paths::notes_root()?;
    model::delete_folder_move_up(&root, folder)
}

// ── Images (docs/spec/list.md "images" tab) ─────────────────────────────────

/// One image blob in the vault root: name (leaf filename), byte size, mtime.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageEntry {
    pub name: String,
    pub size_bytes: u64,
    pub mtime_ms: i64,
}

const ALLOWED_IMAGE_EXTS: &[&str] = &[
    "jpg", "jpeg", "png", "gif", "webp", "svg", "bmp", "ico", "avif", "heic",
];

fn validate_image_ext(ext: &str) -> Result<String, String> {
    if ext.len() > 10 {
        return Err("image extension too long".to_string());
    }
    if ext.contains('/') || ext.contains('\\') || ext.contains("..") || ext.contains('\0') {
        return Err("image extension contains invalid characters".to_string());
    }
    let lower = ext.to_lowercase();
    if !ALLOWED_IMAGE_EXTS.contains(&lower.as_str()) {
        return Err(format!("disallowed image extension: {lower}"));
    }
    Ok(lower)
}

fn rand_suffix() -> String {
    let n = now_ms().unsigned_abs() % 10_000;
    format!("{n:04}")
}

fn list_images_impl(base: &Path) -> Result<Vec<ImageEntry>, String> {
    if !base.exists() {
        return Ok(Vec::new());
    }
    let mut out: Vec<ImageEntry> = Vec::new();
    // Images live flat at the vault root (matches the Tauri `listDirFiles`).
    for entry in std::fs::read_dir(base).map_err(|e| e.to_string())?.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || !is_image_filename(&name) {
            continue;
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        out.push(ImageEntry {
            name,
            size_bytes: meta.len(),
            mtime_ms: file_mtime_ms(&meta),
        });
    }
    out.sort_by(|a, b| b.mtime_ms.cmp(&a.mtime_ms).then(a.name.cmp(&b.name)));
    Ok(out)
}

/// List the vault's image blobs (name, size, date), newest first.
pub fn list_images() -> Result<Vec<ImageEntry>, String> {
    let root = paths::notes_root()?;
    list_images_impl(&root)
}

fn delete_image_impl(base: &Path, name: &str) -> Result<(), String> {
    if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") {
        return Err("invalid image filename".to_string());
    }
    let path = base.join(name);
    match std::fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.to_string()),
    }
}

/// Delete an image blob by leaf filename. Does NOT rewrite notes that reference
/// it (list.md): a referencing note keeps its now-broken `![]()`.
pub fn delete_image(name: &str) -> Result<(), String> {
    let root = paths::notes_root()?;
    delete_image_impl(&root, name)
}

fn save_image_impl(base: &Path, data: &[u8], ext: &str) -> Result<String, String> {
    let ext = validate_image_ext(ext)?;
    let filename = format!("{}-{}.{}", now_ms(), rand_suffix(), ext);
    std::fs::write(base.join(&filename), data).map_err(|e| e.to_string())?;
    Ok(filename)
}

/// Save image `data` to the vault root as `{ms}-{rand}.{ext}` (collision-free,
/// space-free); returns the filename to reference in `![](filename)`. Backs the
/// editor `ImageStore` (clipboard paste + slash-menu picker). Registers watcher
/// suppression for the written filename — mirroring `create_note_impl`'s
/// suppress-after-write ordering — so a watcher that ever surfaces image writes
/// swallows our own (today the watcher gates on `.md`/`.txt`, so this is
/// belt-and-suspenders).
pub fn save_image(suppressed: &SuppressionMap, data: &[u8], ext: &str) -> Result<String, String> {
    let root = paths::notes_root()?;
    let filename = save_image_impl(&root, data, ext)?;
    suppress_filename(suppressed, &filename);
    Ok(filename)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    fn tmp() -> PathBuf {
        use std::sync::atomic::{AtomicU32, Ordering};
        static N: AtomicU32 = AtomicU32::new(0);
        let n = N.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("futo-gpui-vault-{}-{n}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sup() -> SuppressionMap {
        Arc::new(Mutex::new(HashMap::new()))
    }

    fn suppressed_has(map: &SuppressionMap, key: &str) -> bool {
        map.lock().unwrap().contains_key(key)
    }

    #[test]
    fn write_note_suppresses_and_persists() {
        let base = tmp();
        let s = sup();
        write_note_impl(&base, &s, "note", "hello").unwrap();
        assert_eq!(model::read_note(&base, "note"), "hello");
        assert!(suppressed_has(&s, "note.md"));
        // Overwrite path (existing note) still works + re-suppresses.
        write_note_impl(&base, &s, "note", "hello world").unwrap();
        assert_eq!(model::read_note(&base, "note"), "hello world");
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn create_note_makes_untitled_and_suppresses() {
        let base = tmp();
        let s = sup();
        let id = create_note_impl(&base, &s, "", FALLBACK_TITLE).unwrap();
        assert_eq!(id, "Untitled");
        assert!(base.join("Untitled.md").exists());
        assert!(suppressed_has(&s, "Untitled.md"));
        // A second create collision-suffixes.
        let id2 = create_note_impl(&base, &s, "", FALLBACK_TITLE).unwrap();
        assert_eq!(id2, "Untitled-2");
        let meta = build_metadata(&base, &id2).unwrap();
        assert_eq!(meta.title, "Untitled-2");
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn create_note_in_folder() {
        let base = tmp();
        let s = sup();
        let id = create_note_impl(&base, &s, "Projects", FALLBACK_TITLE).unwrap();
        assert_eq!(id, "Projects/Untitled");
        assert!(base.join("Projects/Untitled.md").exists());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn delete_note_permanent_prunes_empty_ancestors() {
        let base = tmp();
        let s = sup();
        model::create_note(&base, "a/b/c", "note").unwrap();
        assert!(base.join("a/b/c/note.md").exists());
        delete_note_permanent_impl(&base, &s, "a/b/c/note").unwrap();
        assert!(!base.join("a/b/c/note.md").exists());
        assert!(!base.join("a").exists(), "empty ancestors pruned");
        assert!(suppressed_has(&s, "a/b/c/note.md"));
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn delete_note_permanent_keeps_nonempty_ancestors() {
        let base = tmp();
        let s = sup();
        model::create_note(&base, "a", "keep").unwrap();
        model::create_note(&base, "a", "gone").unwrap();
        delete_note_permanent_impl(&base, &s, "a/gone").unwrap();
        assert!(base.join("a/keep.md").exists());
        assert!(base.join("a").exists());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn rename_note_relinks_and_suppresses_both() {
        let base = tmp();
        let s = sup();
        model::write_note(&base, "target", "hi").unwrap();
        model::write_note(&base, "linker", "see [[target]]").unwrap();
        let final_id = rename_note_impl(&base, &s, "target", "renamed").unwrap();
        assert_eq!(final_id, "renamed");
        assert!(base.join("renamed.md").exists());
        assert!(!base.join("target.md").exists());
        assert_eq!(model::read_note(&base, "linker"), "see [[renamed]]");
        assert!(suppressed_has(&s, "target.md"));
        assert!(suppressed_has(&s, "renamed.md"));
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn move_note_into_folder() {
        let base = tmp();
        let s = sup();
        model::write_note(&base, "note", "body").unwrap();
        let final_id = move_note_impl(&base, &s, "note", "Archive").unwrap();
        assert_eq!(final_id, "Archive/note");
        assert!(base.join("Archive/note.md").exists());
        assert!(suppressed_has(&s, "note.md"));
        assert!(suppressed_has(&s, "Archive/note.md"));
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn move_note_collision_suffixes() {
        let base = tmp();
        let s = sup();
        model::write_note(&base, "Archive/note", "existing").unwrap();
        model::write_note(&base, "note", "moved").unwrap();
        let final_id = move_note_impl(&base, &s, "note", "Archive").unwrap();
        assert_eq!(final_id, "Archive/note-2");
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn create_folder_rejects_existing() {
        let base = tmp();
        model::create_folder(&base, "Specs").unwrap();
        let err = create_folder_impl(&base, "Specs").unwrap_err();
        assert_eq!(err, "A folder with this name already exists");
        // A fresh sibling is fine.
        assert_eq!(create_folder_impl(&base, "Other").unwrap(), "Other");
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn rename_folder_remaps_notes_and_relinks() {
        let base = tmp();
        let s = sup();
        model::write_note(&base, "Old/a", "aa").unwrap();
        model::write_note(&base, "Old/sub/b", "bb").unwrap();
        model::write_note(&base, "linker", "see [[Old/a]]").unwrap();
        let pairs = rename_folder_impl(&base, &s, "Old", "New").unwrap();
        assert!(base.join("New/a.md").exists());
        assert!(base.join("New/sub/b.md").exists());
        assert!(!base.join("Old").exists());
        // Remap pairs cover both notes.
        assert!(pairs.contains(&("Old/a".to_string(), "New/a".to_string())));
        assert!(pairs.contains(&("Old/sub/b".to_string(), "New/sub/b".to_string())));
        // Wikilink rewritten.
        assert_eq!(model::read_note(&base, "linker"), "see [[New/a]]");
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn rename_folder_rejects_collision() {
        let base = tmp();
        let s = sup();
        model::write_note(&base, "A/x", "x").unwrap();
        model::create_folder(&base, "B").unwrap();
        assert!(rename_folder_impl(&base, &s, "A", "B").is_err());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn delete_folder_move_up_moves_and_removes() {
        let base = tmp();
        model::write_note(&base, "Parent/Sub/note", "body").unwrap();
        let moved = delete_folder_move_up_via_root(&base, "Parent/Sub").unwrap();
        assert_eq!(moved, 1);
        assert!(base.join("Parent/note.md").exists());
        assert!(!base.join("Parent/Sub").exists());
        std::fs::remove_dir_all(&base).ok();
    }

    // Test-only shim exercising the model primitive against a tempdir (the
    // public `delete_folder_move_up` resolves the process vault root).
    fn delete_folder_move_up_via_root(base: &Path, folder: &str) -> Result<u32, String> {
        model::delete_folder_move_up(base, folder)
    }

    #[test]
    fn images_list_filter_sort_and_delete() {
        let base = tmp();
        // Two images + a note + a hidden file.
        save_image_impl(&base, b"\x89PNG", "png").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let newer = save_image_impl(&base, b"GIF89a", "gif").unwrap();
        std::fs::write(base.join("note.md"), "x").unwrap();
        std::fs::write(base.join(".hidden.png"), "x").unwrap();
        let list = list_images_impl(&base).unwrap();
        assert_eq!(list.len(), 2, "only real images listed");
        assert!(list.iter().all(|e| e.name.ends_with(".png") || e.name.ends_with(".gif")));
        // Newest first.
        assert_eq!(list[0].name, newer);
        // Delete one; the count drops and no note is rewritten.
        delete_image_impl(&base, &newer).unwrap();
        assert_eq!(list_images_impl(&base).unwrap().len(), 1);
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn save_image_filename_is_space_free_and_extensioned() {
        let base = tmp();
        let name = save_image_impl(&base, b"\x89PNG", "PNG").unwrap();
        // Extension normalized to lowercase; name carries it.
        assert!(name.ends_with(".png"), "got {name}");
        // Collision-free ({ms}-{rand}) and free of whitespace (no ` ` in a link).
        assert!(!name.chars().any(|c| c.is_whitespace()), "got {name}");
        assert!(base.join(&name).exists());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn save_image_rejects_bad_ext() {
        let base = tmp();
        assert!(save_image_impl(&base, b"x", "exe").is_err());
        assert!(save_image_impl(&base, b"x", "../evil").is_err());
        assert!(std::fs::read_dir(&base).unwrap().next().is_none());
        std::fs::remove_dir_all(&base).ok();
    }

    #[test]
    fn delete_image_rejects_traversal() {
        let base = tmp();
        assert!(delete_image_impl(&base, "../secret.png").is_err());
        assert!(delete_image_impl(&base, "a/b.png").is_err());
        std::fs::remove_dir_all(&base).ok();
    }
}

//! Streamlined, Tauri-free E2EE sync orchestrator.
//!
//! Port of `apps/tauri/src-tauri/src/sync.rs`, covering connect / resume /
//! disconnect / status / sync_now (= run_push then run_pull). The crypto +
//! wire types are reused from `futo-notes-core` and `crate::client`; the
//! object-map persistence lives in `crate::state`.
//!
//! ## Spike simplifications (vs the full Tauri orchestrator)
//!
//! NOTE: hash-free rename pairing IS implemented (plan §5,
//!   `pair_local_moved_objects`). An unambiguous local move (old path gone +
//!   one unmapped new path with the same basename) becomes a single PUT
//!   reusing the object_id instead of a delete + a fresh POST.
//! NOTE: conflict-copy files ARE now written (data-loss hotfix, plan §4). On a
//!   dirty 3-way merge (or a missing merge base) we accept the REMOTE content
//!   at the original path AND park the user's local edits in a
//!   `note (conflict YYYY-MM-DD).md` copy, matching the full Tauri client.
//!   See `resolve_update_conflict` and `write_dirty_merge_to_disk`.
//! NOTE: push checkpoints ARE implemented (plan §5). The object map is
//!   persisted every `PUSH_CHECKPOINT_EVERY` (50) uploads, so a crash
//!   mid-first-sync doesn't re-POST already-uploaded blobs on the next run.
//! TODO(spike): no concurrent-move dedup (`resolve_concurrent_move_duplicates`)
//!   — two clients moving the SAME content to two DIFFERENT paths in one cycle
//!   can both land; the rename pairing above makes single-client moves clean
//!   but doesn't cover the cross-client race (rare; needs server change_seq
//!   bookkeeping). Tracked for a future integration-test pass.
//! TODO(spike): no SSE live events, no progress callbacks (counts are folded
//!   into the returned `SyncSummary`).
//! TODO(spike): no `reconcile_empty_map` pre-pass. On a first connect against
//!   a non-empty server, run_pull downloads everything (good), but run_push
//!   runs FIRST and would re-POST any local files not yet in the map as fresh
//!   blobs. We order pull-before-push here to avoid the worst of that for the
//!   common "fresh client, populated server" case; a true reconcile is left
//!   as future work.
//! TODO(spike): no file-watcher suppression (the Tauri `CoreState`
//!   suppression map is dropped entirely — there is no watcher in this crate).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use futo_notes_core::e2ee::{self, conflict_filename, KeyMaterial, MergeResult, KEY_BYTES};
use futo_notes_core::files::{
    file_mtime_ms, now_ms, set_file_mtime_ms, write_atomic_text,
};
use futo_notes_core::hash::hash_sha256;

use crate::client::{
    parse_iso_ms, AuthMode, ConflictResponse, DeleteResult, E2eeClient, PutResult, ServerObject,
};
use crate::state::{self, ConnectedState, E2eeObjectMapEntry};

/// Auth-mode string for the connect summary.
pub fn auth_mode_str(mode: AuthMode) -> &'static str {
    match mode {
        AuthMode::Password => "password",
        AuthMode::Dev => "dev",
    }
}

// ── Local file scan (Tauri-free port of fs_list_notes_with_meta_impl) ────

#[derive(Debug, Clone)]
pub struct NoteFileMeta {
    /// Relative path from the notes root, forward-slashed (e.g. `Specs/foo.md`).
    pub name: String,
    pub mtime_ms: i64,
    pub size_bytes: u64,
}

/// One-shot recursive readdir+stat for `.md` files. Skips hidden dirs/files
/// (`.git`, `.obsidian`, `.e2ee-state.json`, etc.) so sync state and VCS
/// metadata never enter the object map.
pub fn list_notes_with_meta(base: &Path) -> Vec<NoteFileMeta> {
    let mut out = Vec::new();
    if base.exists() {
        walk(base, base, &mut out);
    }
    out.sort_by(|a, b| b.mtime_ms.cmp(&a.mtime_ms));
    out
}

fn walk(base: &Path, dir: &Path, out: &mut Vec<NoteFileMeta>) {
    let entries = match std::fs::read_dir(dir) {
        Ok(e) => e,
        Err(_) => return,
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        // Skip hidden files and directories.
        if name.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(t) => t,
            Err(_) => continue,
        };
        if file_type.is_dir() {
            walk(base, &path, out);
        } else if file_type.is_file() && name.ends_with(".md") {
            let rel = match path.strip_prefix(base) {
                Ok(r) => r.to_string_lossy().replace('\\', "/"),
                Err(_) => continue,
            };
            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            out.push(NoteFileMeta {
                name: rel,
                mtime_ms: file_mtime_ms(&meta),
                size_bytes: meta.len(),
            });
        }
    }
}

/// Validate that `rel` is a safe relative path under the notes root and
/// return the joined absolute path. Mirrors `safe_relative_md_path` in
/// core.rs: no absolute roots, no `..` traversal, no empty components, must
/// end in `.md`.
fn safe_relative_md_path(base: &Path, rel: &str) -> Result<PathBuf, String> {
    if rel.is_empty() {
        return Err("empty path".into());
    }
    let normalized = rel.replace('\\', "/");
    if normalized.starts_with('/') || normalized.ends_with('/') {
        return Err("invalid relative path".into());
    }
    if !normalized.ends_with(".md") {
        return Err("path must end in .md".into());
    }
    let mut path = base.to_path_buf();
    for component in normalized.split('/') {
        if component.is_empty() || component == "." || component == ".." {
            return Err("invalid path component".into());
        }
        path.push(component);
    }
    Ok(path)
}

/// Write one note to disk atomically, stamping the server-authoritative
/// mtime when provided (> 0). Tauri-free port of the write path inside
/// `apply_sync_delta_v2_impl`.
fn write_note(base: &Path, filename: &str, content: &str, modified_at_ms: i64) -> Result<(), String> {
    let path = safe_relative_md_path(base, filename)?;
    write_atomic_text(&path, content)?;
    if modified_at_ms > 0 {
        let _ = set_file_mtime_ms(&path, modified_at_ms);
    }
    Ok(())
}

/// Delete one note from disk + prune now-empty parent dirs. Missing file is
/// not an error.
fn delete_note(base: &Path, filename: &str) {
    let path = match safe_relative_md_path(base, filename) {
        Ok(p) => p,
        Err(_) => return,
    };
    let _ = std::fs::remove_file(&path);
    prune_empty_parent_dirs(base, &path);
}

fn prune_empty_parent_dirs(base: &Path, path: &Path) {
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
        cursor = match cursor.parent() {
            Some(p) => p.to_path_buf(),
            None => return,
        };
    }
}

fn read_local_note(base: &Path, filename: &str) -> Result<String, String> {
    let path = safe_relative_md_path(base, filename)?;
    std::fs::read_to_string(&path).map_err(|e| e.to_string())
}

// ── Connect / resume ─────────────────────────────────────────────────────

/// Outcome of a successful connect.
#[derive(Debug, Clone)]
pub struct ConnectResult {
    pub user_id: String,
    pub collection_id: String,
    /// Bearer token — carried for parity with the Tauri client (which
    /// persists it for `e2ee_resume`); the spike keeps the session in memory.
    #[allow(dead_code)]
    pub token: String,
    pub auth_mode: &'static str,
}

/// Probe auth mode, log in, pick/create the collection, fetch-or-mint the
/// key material, unwrap the vault key, and load the persisted object map.
pub async fn connect(
    notes_root: &Path,
    server_url: &str,
    password: &str,
) -> Result<(ConnectedState, ConnectResult), SyncErrorKind> {
    let mut http = E2eeClient::new(server_url).map_err(SyncErrorKind::http)?;
    let mode = http.probe_auth_mode().await;

    let login = match mode {
        AuthMode::Dev => http
            .login_dev("local@futo-notes.local", "FUTO Notes")
            .await
            .map_err(SyncErrorKind::auth)?,
        AuthMode::Password => http
            .login_password(password)
            .await
            .map_err(SyncErrorKind::auth)?,
    };
    http.set_token(&login.token);

    // Single-vault protocol: take the first collection or create one.
    let collection_id = {
        let existing = http.list_collections().await.map_err(SyncErrorKind::http)?;
        match existing.into_iter().next() {
            Some(id) => id,
            None => http.create_collection().await.map_err(SyncErrorKind::http)?,
        }
    };

    // Fetch existing key material or mint a fresh one. The wrapping key is
    // derived from `password` against the server-stored salt.
    let key_material = http
        .get_key_material(&collection_id)
        .await
        .map_err(SyncErrorKind::http)?;

    let vault_key = match key_material {
        Some(material) => {
            unwrap_blocking(password.to_owned(), material).await.map_err(SyncErrorKind::crypto)?
        }
        None => {
            let (vk, fresh) =
                wrap_blocking(password.to_owned()).await.map_err(SyncErrorKind::crypto)?;
            http.put_key_material(&collection_id, &fresh)
                .await
                .map_err(SyncErrorKind::http)?;
            vk
        }
    };

    let loaded = state::load(notes_root);
    let connected = ConnectedState {
        base_url: server_url.to_owned(),
        token: login.token.clone(),
        user_id: login.user_id.clone(),
        collection_id: collection_id.clone(),
        vault_key,
        object_map: loaded.object_map,
        max_version: loaded.max_version,
    };

    // Persist right away so a crash mid-sync recovers the loaded map.
    state::persist(notes_root, &connected.object_map, connected.max_version)
        .map_err(SyncErrorKind::Io)?;

    Ok((
        connected,
        ConnectResult {
            user_id: login.user_id,
            collection_id,
            token: login.token,
            auth_mode: auth_mode_str(mode),
        },
    ))
}

/// PBKDF2 (100k iterations) is ~50–300ms; run it off the async executor.
async fn unwrap_blocking(
    password: String,
    material: KeyMaterial,
) -> Result<[u8; KEY_BYTES], e2ee::E2eeError> {
    tokio::task::spawn_blocking(move || e2ee::unwrap_vault_key(&password, &material))
        .await
        .expect("unwrap_vault_key task panicked")
}

async fn wrap_blocking(
    password: String,
) -> Result<([u8; KEY_BYTES], KeyMaterial), e2ee::E2eeError> {
    tokio::task::spawn_blocking(move || e2ee::wrap_vault_key(&password))
        .await
        .expect("wrap_vault_key task panicked")
}

pub(crate) fn build_client(snapshot: &ConnectedState) -> Result<E2eeClient, SyncErrorKind> {
    let mut c = E2eeClient::new(&snapshot.base_url).map_err(SyncErrorKind::http)?;
    c.set_token(&snapshot.token);
    Ok(c)
}

// ── Sync summary ─────────────────────────────────────────────────────────

#[derive(Debug, Default, Clone)]
pub struct SyncCounts {
    pub uploaded: u32,
    pub downloaded: u32,
    pub deleted: u32,
    pub conflicts: u32,
}

impl SyncCounts {
    pub fn add(&mut self, other: &SyncCounts) {
        self.uploaded += other.uploaded;
        self.downloaded += other.downloaded;
        self.deleted += other.deleted;
        self.conflicts += other.conflicts;
    }
}

// ── Pull ─────────────────────────────────────────────────────────────────

fn build_filename_by_object_id(
    map: &HashMap<String, E2eeObjectMapEntry>,
) -> HashMap<String, String> {
    let mut out = HashMap::with_capacity(map.len());
    for (filename, entry) in map {
        out.insert(entry.object_id.clone(), filename.clone());
    }
    out
}

/// Pull objects with `change_seq > since`, decrypt+unpack, write `.md`
/// files, and update the object map + max_version on `state`.
///
/// Spike note: downloads run serially (no semaphore-bounded pool). The
/// protocol semantics are unchanged.
pub async fn run_pull(
    state_cell: &ConnectedState,
    notes_root: &Path,
    since: u64,
) -> Result<(SyncCounts, ConnectedState), SyncErrorKind> {
    let http = build_client(state_cell)?;
    let vault_key = state_cell.vault_key;
    let server_objects = http
        .list_objects(&state_cell.collection_id, since)
        .await
        .map_err(SyncErrorKind::http)?;

    let filename_by_object_id = build_filename_by_object_id(&state_cell.object_map);

    // First pass: classify into downloads + immediate tombstones, advance
    // the max_version cursor.
    let mut to_download: Vec<ServerObject> = Vec::new();
    let mut immediate_deletes: Vec<String> = Vec::new();
    let mut new_max_version = state_cell.max_version;
    for obj in server_objects {
        if obj.change_seq > new_max_version {
            new_max_version = obj.change_seq;
        }
        if obj.deleted {
            if let Some(name) = filename_by_object_id.get(&obj.id) {
                immediate_deletes.push(name.clone());
            }
            continue;
        }
        let blob_key = match obj.blob_key.as_deref() {
            Some(k) => k,
            None => continue,
        };
        // Skip if we already have it at this version (e.g. our own push
        // landing on the next pull).
        if let Some(name) = filename_by_object_id.get(&obj.id) {
            if let Some(existing) = state_cell.object_map.get(name) {
                if existing.version >= obj.version && existing.blob_key == blob_key {
                    continue;
                }
            }
        }
        to_download.push(obj);
    }

    // Download + decrypt + unpack each object.
    let mut downloaded: Vec<DownloadedNote> = Vec::new();
    for obj in to_download {
        match download_and_decrypt(&http, &vault_key, obj).await {
            Ok(note) => downloaded.push(note),
            Err(e) => eprintln!("[sync] blob download failed: {}", e.message()),
        }
    }

    // Build the delete set (immediate tombstones + in-place renames where the
    // same object_id now points at a new filename).
    let mut deletes: HashSet<String> = immediate_deletes.into_iter().collect();
    for note in &downloaded {
        if let Some(prev) = filename_by_object_id.get(&note.object_id) {
            if prev != &note.filename {
                deletes.insert(prev.clone());
            }
        }
    }

    // Apply to disk: writes first, then deletes.
    for note in &downloaded {
        write_note(notes_root, &note.filename, &note.content, note.modified_at_ms)?;
    }
    for filename in &deletes {
        // Don't delete a filename we just wrote (a rename target could collide).
        if downloaded.iter().any(|n| &n.filename == filename) {
            continue;
        }
        delete_note(notes_root, filename);
    }

    // Update the object map + max_version.
    let mut next = state_cell.clone();
    for filename in &deletes {
        if downloaded.iter().any(|n| &n.filename == filename) {
            continue;
        }
        next.object_map.remove(filename);
    }
    for note in &downloaded {
        if let Some(prev) = filename_by_object_id.get(&note.object_id) {
            if prev != &note.filename {
                next.object_map.remove(prev);
            }
        }
        next.object_map.insert(
            note.filename.clone(),
            E2eeObjectMapEntry {
                object_id: note.object_id.clone(),
                version: note.version,
                blob_key: note.blob_key.clone(),
                hash: Some(note.hash.clone()),
                mtime_ms: Some(note.modified_at_ms),
                size_bytes: Some(note.content.as_bytes().len() as u64),
            },
        );
    }
    next.max_version = next.max_version.max(new_max_version);

    state::persist(notes_root, &next.object_map, next.max_version).map_err(SyncErrorKind::Io)?;

    let counts = SyncCounts {
        downloaded: downloaded.len() as u32,
        deleted: deletes.len() as u32,
        ..Default::default()
    };
    Ok((counts, next))
}

struct DownloadedNote {
    object_id: String,
    version: u64,
    blob_key: String,
    filename: String,
    content: String,
    hash: String,
    modified_at_ms: i64,
}

async fn download_and_decrypt(
    http: &E2eeClient,
    vault_key: &[u8; KEY_BYTES],
    obj: ServerObject,
) -> Result<DownloadedNote, SyncErrorKind> {
    let blob_key = obj
        .blob_key
        .clone()
        .ok_or_else(|| SyncErrorKind::Io("server object has no blob_key".into()))?;
    let ciphertext = http.get_blob(&blob_key).await.map_err(SyncErrorKind::http)?;
    let plaintext = e2ee::aes_gcm_decrypt(vault_key, &ciphertext).map_err(SyncErrorKind::crypto)?;
    let note = e2ee::unpack_note(&plaintext).map_err(SyncErrorKind::crypto)?;
    let hash = hash_sha256(&note.content);
    let modified_at_ms = parse_iso_ms(&obj.updated_at).unwrap_or_else(now_ms);
    Ok(DownloadedNote {
        object_id: obj.id,
        version: obj.version,
        blob_key,
        filename: note.path,
        content: note.content,
        hash,
        modified_at_ms,
    })
}

// ── Push ─────────────────────────────────────────────────────────────────

/// The leaf (last path component) of a forward-slashed filename.
fn filename_basename(filename: &str) -> &str {
    match filename.rfind('/') {
        Some(i) => &filename[i + 1..],
        None => filename,
    }
}

/// Detect local moves by pairing a map entry whose file vanished (the old
/// path) with an unmapped local file (the new path) that shares the same
/// basename — but ONLY when the pairing is unambiguous (exactly one missing +
/// one unmapped for that basename). Returns `new_path → old_path`. A move
/// detected this way becomes a single PUT reusing the object_id rather than a
/// delete + a fresh POST. Pure (no I/O). Mirrors the Tauri
/// `pair_local_moved_objects`.
pub fn pair_local_moved_objects(
    local_files: &[NoteFileMeta],
    object_map: &HashMap<String, E2eeObjectMapEntry>,
) -> HashMap<String, String> {
    let local_names: HashSet<&str> = local_files.iter().map(|f| f.name.as_str()).collect();

    let mut missing_by_basename: HashMap<&str, Vec<&str>> = HashMap::new();
    for filename in object_map.keys() {
        if local_names.contains(filename.as_str()) {
            continue;
        }
        missing_by_basename
            .entry(filename_basename(filename))
            .or_default()
            .push(filename);
    }

    let mut unmapped_by_basename: HashMap<&str, Vec<&str>> = HashMap::new();
    for f in local_files {
        if object_map.contains_key(&f.name) {
            continue;
        }
        unmapped_by_basename
            .entry(filename_basename(&f.name))
            .or_default()
            .push(&f.name);
    }

    let mut pairings = HashMap::new();
    for (base, missing) in &missing_by_basename {
        let Some(unmapped) = unmapped_by_basename.get(base) else {
            continue;
        };
        if missing.len() != 1 || unmapped.len() != 1 {
            continue; // ambiguous — leave as delete + create
        }
        let (from, to) = (missing[0], unmapped[0]);
        if from != to {
            pairings.insert(to.to_owned(), from.to_owned());
        }
    }
    pairings
}

/// One `(filename, change_seq)` an object with a given content hash was
/// written to in a sync cycle. Used by concurrent-move dedup.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HashFilenameEntry {
    pub filename: String,
    pub change_seq: u64,
}

/// Pure dedup decision: when two clients move the SAME content (`hash`) to two
/// DIFFERENT paths sharing `from_filename`'s basename in one cycle, pick the
/// LOSER filenames to drop. Highest `change_seq` wins; lexicographic filename
/// breaks ties. Returns `[]` when there's no duplication. Mirrors the Tauri
/// `pick_duplicate_move_losers`.
///
/// NOTE: the surrounding integration (accumulating the per-cycle hash→filenames
/// maps across pull+push and issuing the server/local deletes for the losers)
/// is the remaining wiring — see the module-level TODO. This function is the
/// verifiable decision core.
pub fn pick_duplicate_move_losers(
    from_filename: &str,
    hash: &str,
    push_h2f: &HashMap<String, Vec<HashFilenameEntry>>,
    pull_h2f: &HashMap<String, Vec<HashFilenameEntry>>,
) -> Vec<HashFilenameEntry> {
    let from_base = filename_basename(from_filename);
    let mut unique: HashMap<String, HashFilenameEntry> = HashMap::new();
    for src in [push_h2f.get(hash), pull_h2f.get(hash)].into_iter().flatten() {
        for cand in src {
            if cand.filename == from_filename {
                continue;
            }
            if filename_basename(&cand.filename) != from_base {
                continue;
            }
            unique.insert(cand.filename.clone(), cand.clone());
        }
    }
    if unique.len() <= 1 {
        return Vec::new();
    }
    let mut sorted: Vec<HashFilenameEntry> = unique.into_values().collect();
    sorted.sort_by(|a, b| {
        b.change_seq
            .cmp(&a.change_seq)
            .then_with(|| a.filename.cmp(&b.filename))
    });
    sorted.into_iter().skip(1).collect()
}

/// Scan local `.md` files, diff against the object map by mtime/size then
/// content hash, encrypt+pack changed files, POST new objects / PUT updates
/// (3-way-merge on 409), soft-DELETE removed files, and persist the map.
pub async fn run_push(
    state_cell: &ConnectedState,
    notes_root: &Path,
) -> Result<(SyncCounts, ConnectedState), SyncErrorKind> {
    let http = build_client(state_cell)?;
    let vault_key = state_cell.vault_key;
    let collection_id = state_cell.collection_id.clone();

    let local_files: Vec<NoteFileMeta> = list_notes_with_meta(notes_root)
        .into_iter()
        .filter(|f| f.name.ends_with(".md"))
        .collect();
    let local_names: HashSet<&str> = local_files.iter().map(|f| f.name.as_str()).collect();

    // Namespace for conflict-copy naming: every filename we currently know
    // about (on disk + in the object map) so a `note (conflict YYYY-MM-DD).md`
    // copy never collides with an existing note or a prior copy. Grows as
    // copies are minted within this run.
    let mut known_names: HashSet<String> = local_files.iter().map(|f| f.name.clone()).collect();
    known_names.extend(state_cell.object_map.keys().cloned());

    // Candidates: new files + files whose (mtime, size) no longer match the
    // recorded entry (fast-path skip when both still match).
    let mut candidates: Vec<NoteFileMeta> = Vec::new();
    for f in &local_files {
        let stale = match state_cell.object_map.get(&f.name) {
            Some(entry) => !(entry.hash.is_some()
                && entry.mtime_ms == Some(f.mtime_ms)
                && entry.size_bytes == Some(f.size_bytes)),
            None => true,
        };
        if stale {
            candidates.push(f.clone());
        }
    }

    // Rename pairing (Phase 5): a local move surfaces as a missing map entry
    // (old path) + an unmapped local file (new path) sharing a basename. Pair
    // them 1:1 so the move becomes a single PUT reusing the object_id (the
    // packed blob carries the new path) instead of a delete + a fresh POST.
    // `renames` maps new-path → old-path.
    let renames = pair_local_moved_objects(&local_files, &state_cell.object_map);
    let renamed_from: HashSet<&str> = renames.values().map(|s| s.as_str()).collect();

    // Deletes: map entries whose file is no longer on disk AND that weren't
    // paired into a rename (a renamed `from` is moved, not deleted).
    let deletes: Vec<(String, E2eeObjectMapEntry)> = state_cell
        .object_map
        .iter()
        .filter(|(filename, _)| {
            !local_names.contains(filename.as_str()) && !renamed_from.contains(filename.as_str())
        })
        .map(|(f, e)| (f.clone(), e.clone()))
        .collect();

    let mut next = state_cell.clone();
    let mut counts = SyncCounts::default();
    let mut new_max_version = state_cell.max_version;

    // Checkpoint the object map every N uploads so a crash mid-first-sync
    // doesn't re-POST blobs the server already has (the local map would
    // otherwise still call them "new"). Mirrors the Tauri client.
    const PUSH_CHECKPOINT_EVERY: usize = 50;
    let mut uploads_since_ckpt = 0usize;

    // ── Uploads (serial; spike) ──
    for file in candidates {
        let filename = file.name.clone();
        // If this new local path is the target of a detected rename, the base
        // object is the OLD path's entry — PUT it (path changed → re-pack),
        // don't POST a fresh object.
        let rename_from = renames.get(&filename).cloned();
        let content = match read_local_note(notes_root, &filename) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[sync] could not read {filename}: {e}");
                continue;
            }
        };
        let hash = hash_sha256(&content);
        let size = content.as_bytes().len() as u64;
        // For a rename, the base object is the OLD path's entry; otherwise the
        // entry recorded under this filename (if any).
        let existing = match &rename_from {
            Some(from) => state_cell.object_map.get(from).cloned(),
            None => next.object_map.get(&filename).cloned(),
        };

        // Content matches the recorded entry — only mtime/size drifted. Stamp
        // the map so next push fast-paths past this file. Skipped for a rename:
        // the path lives inside the packed blob, so a move must re-PUT even
        // when the body is byte-identical.
        if rename_from.is_none() {
            if let Some(e) = &existing {
                if e.hash.as_deref() == Some(hash.as_str()) {
                next.object_map.insert(
                    filename.clone(),
                    E2eeObjectMapEntry {
                        object_id: e.object_id.clone(),
                        version: e.version,
                        blob_key: e.blob_key.clone(),
                        hash: Some(hash),
                        mtime_ms: Some(file.mtime_ms),
                        size_bytes: Some(size),
                    },
                );
                continue;
                }
            }
        }

        let packed = e2ee::pack_note_v2(&filename, &content);
        let ciphertext = e2ee::aes_gcm_encrypt(&vault_key, &packed).map_err(SyncErrorKind::crypto)?;

        match existing {
            None => {
                // New object → POST.
                match http.post_blob_object(&collection_id, ciphertext).await {
                    Ok(created) => {
                        new_max_version = new_max_version.max(created.version).max(created.change_seq);
                        next.object_map.insert(
                            filename.clone(),
                            E2eeObjectMapEntry {
                                object_id: created.object_id,
                                version: created.version,
                                blob_key: created.blob_key,
                                hash: Some(hash),
                                mtime_ms: Some(created.updated_at),
                                size_bytes: Some(size),
                            },
                        );
                        counts.uploaded += 1;
                        uploads_since_ckpt += 1;
                    }
                    Err(e) => eprintln!("[sync] failed to create {filename}: {e}"),
                }
            }
            Some(existing) => {
                // Update → PUT with expected_version; 409 → resolve.
                match http
                    .put_blob_object(&collection_id, &existing.object_id, existing.version + 1, ciphertext)
                    .await
                {
                    Ok(PutResult::Ok(r)) => {
                        new_max_version = new_max_version.max(r.version).max(r.change_seq);
                        next.object_map.insert(
                            filename.clone(),
                            E2eeObjectMapEntry {
                                object_id: existing.object_id.clone(),
                                version: r.version,
                                blob_key: r.blob_key,
                                hash: Some(hash),
                                mtime_ms: Some(r.updated_at),
                                size_bytes: Some(size),
                            },
                        );
                        // Rename: the new path now owns the object; drop the
                        // old path's map entry (no server delete — same object).
                        if let Some(from) = &rename_from {
                            next.object_map.remove(from);
                        }
                        counts.uploaded += 1;
                        uploads_since_ckpt += 1;
                    }
                    Ok(PutResult::Conflict(conflict)) => {
                        match resolve_update_conflict(
                            &http,
                            &vault_key,
                            &collection_id,
                            &filename,
                            &content,
                            &existing,
                            conflict,
                            notes_root,
                            &known_names,
                        )
                        .await
                        {
                            Ok(Some(res)) => {
                                new_max_version = new_max_version.max(res.version_seq);
                                next.object_map.insert(filename.clone(), res.entry);
                                // Dirty merge parked local edits in a copy:
                                // record it in the map + namespace so the
                                // next push fast-paths it and a second
                                // conflict this run picks a fresh name.
                                if let Some((copy_name, copy_entry)) = res.conflict_copy {
                                    known_names.insert(copy_name.clone());
                                    next.object_map.insert(copy_name, copy_entry);
                                }
                                match res.outcome {
                                    ConflictOutcome::Merged => {
                                        counts.uploaded += 1;
                                        uploads_since_ckpt += 1;
                                    }
                                    ConflictOutcome::Conflict => counts.conflicts += 1,
                                }
                            }
                            Ok(None) => {
                                counts.conflicts += 1;
                            }
                            Err(e) => {
                                eprintln!("[sync] conflict resolution failed for {filename}: {}", e.message());
                                counts.conflicts += 1;
                            }
                        }
                    }
                    Err(e) => eprintln!("[sync] failed to update {filename}: {e}"),
                }
            }
        }

        // Checkpoint the map every N uploads so a crash here doesn't re-POST
        // the blobs we've already pushed on the next run.
        if uploads_since_ckpt >= PUSH_CHECKPOINT_EVERY {
            uploads_since_ckpt = 0;
            let ckpt_version = next.max_version.max(new_max_version);
            if let Err(e) = state::persist(notes_root, &next.object_map, ckpt_version) {
                eprintln!("[sync] push checkpoint persist failed: {e}");
            }
        }
    }

    // ── Deletes (serial) ──
    for (filename, entry) in deletes {
        match http.delete_object(&collection_id, &entry.object_id, entry.version).await {
            Ok(DeleteResult::Ok(ok)) => {
                new_max_version = new_max_version.max(ok.change_seq);
                next.object_map.remove(&filename);
                counts.deleted += 1;
            }
            Ok(DeleteResult::Conflict(_)) => {
                // Edit-while-delete: a peer updated the note. Leave the map
                // entry; the next pull will surface the peer's content.
                // TODO(spike): full client restores the peer blob locally here.
                eprintln!("[sync] delete 409 for {filename}; deferring to next pull");
                counts.conflicts += 1;
            }
            Err(e) => eprintln!("[sync] delete failed for {filename}: {e}"),
        }
    }

    next.max_version = next.max_version.max(new_max_version);
    state::persist(notes_root, &next.object_map, next.max_version).map_err(SyncErrorKind::Io)?;
    Ok((counts, next))
}

/// 409 on PUT: fetch the current remote blob + our recorded base blob and
/// attempt a 3-way merge. Clean merge → re-PUT at the bumped version and
/// write the merged text locally. Dirty merge or missing base → accept the
/// remote content at the original path AND park the user's local edits in a
/// `note (conflict YYYY-MM-DD).md` copy (uploaded as a fresh object), matching
/// the full Tauri client. Counted as a conflict.
///
/// How a 409 resolved: a clean merge counts as an upload; a conflict copy
/// counts as a conflict. Renames adopted from a peer (`remote.path != filename`)
/// are still not handled — we always merge against the original filename.
enum ConflictOutcome {
    Merged,
    Conflict,
}

/// Result of resolving a PUT 409. `entry` is the map entry for `filename`
/// (merged content, or the remote content we accepted). On a dirty merge,
/// `conflict_copy` carries the `(filename, entry)` of the copy that parks the
/// user's local edits so the caller can record it in the object map.
struct ConflictResolution {
    outcome: ConflictOutcome,
    entry: E2eeObjectMapEntry,
    version_seq: u64,
    conflict_copy: Option<(String, E2eeObjectMapEntry)>,
}

#[allow(clippy::too_many_arguments)]
async fn resolve_update_conflict(
    http: &E2eeClient,
    vault_key: &[u8; KEY_BYTES],
    collection_id: &str,
    filename: &str,
    local_content: &str,
    existing: &E2eeObjectMapEntry,
    conflict: ConflictResponse,
    notes_root: &Path,
    known_names: &HashSet<String>,
) -> Result<Option<ConflictResolution>, SyncErrorKind> {
    let current_blob_key = match conflict.current_blob_key.clone() {
        Some(k) => k,
        None => return Ok(None),
    };

    // Fetch the new remote content.
    let remote_ct = http.get_blob(&current_blob_key).await.map_err(SyncErrorKind::http)?;
    let remote_plain = e2ee::aes_gcm_decrypt(vault_key, &remote_ct).map_err(SyncErrorKind::crypto)?;
    let remote = e2ee::unpack_note(&remote_plain).map_err(SyncErrorKind::crypto)?;
    let remote_hash = hash_sha256(&remote.content);

    // Best-effort fetch of the merge base (the server keeps orphaned blobs
    // ~1 year). Missing base → conflict, keep remote.
    let base_content: Option<String> = match http.get_blob(&existing.blob_key).await {
        Ok(ct) => e2ee::aes_gcm_decrypt(vault_key, &ct)
            .ok()
            .and_then(|p| e2ee::unpack_note(&p).ok())
            .map(|n| n.content),
        Err(_) => None,
    };

    if let Some(base) = base_content {
        if let MergeResult::Clean(merged) =
            e2ee::three_way_merge_text(&base, &remote.content, local_content)
        {
            let merged_hash = hash_sha256(&merged);
            let merged_size = merged.as_bytes().len() as u64;
            let packed = e2ee::pack_note_v2(filename, &merged);
            let merged_ct =
                e2ee::aes_gcm_encrypt(vault_key, &packed).map_err(SyncErrorKind::crypto)?;
            if let PutResult::Ok(resp) = http
                .put_blob_object(collection_id, &existing.object_id, conflict.current_version + 1, merged_ct)
                .await
                .map_err(SyncErrorKind::http)?
            {
                // Disk catches up to what we just PUT.
                write_note(notes_root, filename, &merged, resp.updated_at)?;
                let entry = E2eeObjectMapEntry {
                    object_id: resp.object_id,
                    version: resp.version,
                    blob_key: resp.blob_key,
                    hash: Some(merged_hash),
                    mtime_ms: Some(resp.updated_at),
                    size_bytes: Some(merged_size),
                };
                let seq = resp.version.max(resp.change_seq);
                return Ok(Some(ConflictResolution {
                    outcome: ConflictOutcome::Merged,
                    entry,
                    version_seq: seq,
                    conflict_copy: None,
                }));
            }
            // Lost the race again → fall through to the conflict copy.
        }
    }

    // Dirty merge or missing base: we can't auto-merge, so accept the REMOTE
    // content at the original path but park the user's local edits in a
    // `note (conflict YYYY-MM-DD).md` copy uploaded as a fresh object. This is
    // the data-loss hotfix (plan §4) — previously the local edits were
    // silently dropped. Mirrors the full Tauri client's behavior.
    //
    // Order matters for safety: upload + write the copy BEFORE overwriting the
    // original with remote, so a failed POST leaves local edits intact on disk.
    let local_hash = hash_sha256(local_content);
    let date = current_date_yyyy_mm_dd();
    let copy_filename = conflict_filename(filename, &date, known_names);

    let copy_packed = e2ee::pack_note_v2(&copy_filename, local_content);
    let copy_ct = e2ee::aes_gcm_encrypt(vault_key, &copy_packed).map_err(SyncErrorKind::crypto)?;
    let created = http
        .post_blob_object(collection_id, copy_ct)
        .await
        .map_err(SyncErrorKind::http)?;

    write_dirty_merge_to_disk(
        notes_root,
        filename,
        &copy_filename,
        local_content,
        &remote.content,
        created.updated_at,
        now_ms(),
    )?;

    let remote_entry = E2eeObjectMapEntry {
        object_id: existing.object_id.clone(),
        version: conflict.current_version,
        blob_key: current_blob_key,
        hash: Some(remote_hash),
        mtime_ms: Some(now_ms()),
        size_bytes: Some(remote.content.as_bytes().len() as u64),
    };
    let copy_entry = E2eeObjectMapEntry {
        object_id: created.object_id,
        version: created.version,
        blob_key: created.blob_key,
        hash: Some(local_hash),
        mtime_ms: Some(created.updated_at),
        size_bytes: Some(local_content.as_bytes().len() as u64),
    };
    let seq = created
        .version
        .max(created.change_seq)
        .max(conflict.current_version);
    Ok(Some(ConflictResolution {
        outcome: ConflictOutcome::Conflict,
        entry: remote_entry,
        version_seq: seq,
        conflict_copy: Some((copy_filename, copy_entry)),
    }))
}

/// Persist the result of a dirty 3-way merge: park the user's local edits in
/// `copy_filename`, then accept `remote_content` at `original_filename`.
/// Factored out of `resolve_update_conflict` so the data-preservation behavior
/// is unit-testable without a live server. The copy is written first so that
/// if either write fails the original still holds the user's local edits.
fn write_dirty_merge_to_disk(
    notes_root: &Path,
    original_filename: &str,
    copy_filename: &str,
    local_content: &str,
    remote_content: &str,
    copy_mtime_ms: i64,
    remote_mtime_ms: i64,
) -> Result<(), String> {
    write_note(notes_root, copy_filename, local_content, copy_mtime_ms)?;
    write_note(notes_root, original_filename, remote_content, remote_mtime_ms)?;
    Ok(())
}

/// Today's date as `YYYY-MM-DD` (UTC). Stamps conflict-copy filenames; matches
/// `current_date_yyyy_mm_dd` in the full Tauri client.
fn current_date_yyyy_mm_dd() -> String {
    let now = time::OffsetDateTime::now_utc();
    format!(
        "{:04}-{:02}-{:02}",
        now.year(),
        u8::from(now.month()),
        now.day()
    )
}

// ── Error kind (internal) ────────────────────────────────────────────────

/// Internal error used by the orchestrator. Converted to the UniFFI
/// `SyncError` in `lib.rs`.
#[derive(Debug)]
pub enum SyncErrorKind {
    Http(String),
    Crypto(String),
    Io(String),
    Auth(String),
    NotConnected,
}

impl SyncErrorKind {
    fn http(e: crate::client::E2eeHttpError) -> Self {
        if e.is_unauthorized() {
            SyncErrorKind::Auth(format!("{e}"))
        } else {
            SyncErrorKind::Http(format!("{e}"))
        }
    }

    fn auth(e: crate::client::E2eeHttpError) -> Self {
        SyncErrorKind::Auth(format!("{e}"))
    }

    fn crypto(e: e2ee::E2eeError) -> Self {
        SyncErrorKind::Crypto(format!("{e}"))
    }

    pub(crate) fn message(&self) -> String {
        match self {
            SyncErrorKind::Http(s)
            | SyncErrorKind::Crypto(s)
            | SyncErrorKind::Io(s)
            | SyncErrorKind::Auth(s) => s.clone(),
            SyncErrorKind::NotConnected => "not connected".to_owned(),
        }
    }
}

/// `String` errors come from the filesystem helpers (`write_note`,
/// `read_local_note`, `safe_relative_md_path`); they're all I/O failures.
impl From<String> for SyncErrorKind {
    fn from(s: String) -> Self {
        SyncErrorKind::Io(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    fn temp_root() -> PathBuf {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("futo-sync-spike-orch-test-{}-{n}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn safe_relative_md_path_rejects_traversal() {
        let base = Path::new("/tmp/x");
        assert!(safe_relative_md_path(base, "../escape.md").is_err());
        assert!(safe_relative_md_path(base, "/abs.md").is_err());
        assert!(safe_relative_md_path(base, "no-ext").is_err());
        assert!(safe_relative_md_path(base, "ok.md").is_ok());
        assert!(safe_relative_md_path(base, "Specs/ok.md").is_ok());
    }

    #[test]
    fn list_notes_skips_hidden_and_finds_md() {
        let root = temp_root();
        std::fs::write(root.join("a.md"), "alpha").unwrap();
        std::fs::create_dir_all(root.join("Specs")).unwrap();
        std::fs::write(root.join("Specs/b.md"), "beta").unwrap();
        std::fs::write(root.join(".e2ee-state.json"), "{}").unwrap();
        std::fs::write(root.join("ignore.txt"), "nope").unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join(".git/c.md"), "hidden").unwrap();

        let names: HashSet<String> = list_notes_with_meta(&root)
            .into_iter()
            .map(|f| f.name)
            .collect();
        assert!(names.contains("a.md"));
        assert!(names.contains("Specs/b.md"));
        assert!(!names.contains("ignore.txt"));
        assert!(!names.iter().any(|n| n.contains(".git")));
        assert_eq!(names.len(), 2);
        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn write_then_delete_note_round_trip() {
        let root = temp_root();
        write_note(&root, "Specs/note.md", "body", 0).unwrap();
        assert_eq!(read_local_note(&root, "Specs/note.md").unwrap(), "body");
        delete_note(&root, "Specs/note.md");
        assert!(read_local_note(&root, "Specs/note.md").is_err());
        // Empty parent dir got pruned.
        assert!(!root.join("Specs").exists());
        std::fs::remove_dir_all(&root).ok();
    }

    // ── Data-loss hotfix regression (plan §4) ────────────────────────────
    //
    // Before the fix, a dirty 3-way merge overwrote the local file with the
    // remote content and dropped the user's edits entirely. These tests pin
    // the new behavior: local edits survive in a `note (conflict ...)` copy
    // while remote is accepted at the original path. Reverting the fix
    // (writing only remote) makes the copy assertions fail.

    #[test]
    fn dirty_merge_preserves_local_edits_as_conflict_copy() {
        let root = temp_root();
        const LOCAL: &str = "my unsynced local edits\nthat must not be lost";
        const REMOTE: &str = "the peer's content that won the race";
        // The user's local file exists on disk with their edits.
        write_note(&root, "note.md", LOCAL, 0).unwrap();

        // Namespace as the orchestrator would build it: the original note.
        let mut known: HashSet<String> = HashSet::new();
        known.insert("note.md".to_string());
        let copy_filename = conflict_filename("note.md", "2026-06-01", &known);
        assert_eq!(copy_filename, "note (conflict 2026-06-01).md");

        write_dirty_merge_to_disk(&root, "note.md", &copy_filename, LOCAL, REMOTE, 0, 0).unwrap();

        // Remote is accepted at the original path …
        assert_eq!(read_local_note(&root, "note.md").unwrap(), REMOTE);
        // … and — critically — the local edits are preserved in the copy.
        assert_eq!(read_local_note(&root, &copy_filename).unwrap(), LOCAL);

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn dirty_merge_conflict_copy_avoids_name_collision() {
        let root = temp_root();
        // A prior copy from the same day already exists.
        let mut known: HashSet<String> = HashSet::new();
        known.insert("note.md".to_string());
        known.insert("note (conflict 2026-06-01).md".to_string());

        let copy_filename = conflict_filename("note.md", "2026-06-01", &known);
        assert_eq!(copy_filename, "note (conflict 2026-06-01 2).md");

        write_dirty_merge_to_disk(&root, "note.md", &copy_filename, "local", "remote", 0, 0).unwrap();
        assert_eq!(read_local_note(&root, "note.md").unwrap(), "remote");
        assert_eq!(read_local_note(&root, &copy_filename).unwrap(), "local");

        std::fs::remove_dir_all(&root).ok();
    }

    #[test]
    fn conflict_copy_preserves_subfolder_path() {
        let root = temp_root();
        let mut known: HashSet<String> = HashSet::new();
        known.insert("Specs/design.md".to_string());
        let copy_filename = conflict_filename("Specs/design.md", "2026-06-01", &known);
        assert_eq!(copy_filename, "Specs/design (conflict 2026-06-01).md");

        write_note(&root, "Specs/design.md", "local", 0).unwrap();
        write_dirty_merge_to_disk(&root, "Specs/design.md", &copy_filename, "local", "remote", 0, 0)
            .unwrap();
        assert_eq!(read_local_note(&root, "Specs/design.md").unwrap(), "remote");
        assert_eq!(read_local_note(&root, &copy_filename).unwrap(), "local");

        std::fs::remove_dir_all(&root).ok();
    }

    // ── Rename pairing (plan §5) ─────────────────────────────────────────

    fn dummy_entry() -> E2eeObjectMapEntry {
        E2eeObjectMapEntry {
            object_id: "o".into(),
            version: 1,
            blob_key: "bk".into(),
            hash: Some("h".into()),
            mtime_ms: Some(1),
            size_bytes: Some(1),
        }
    }
    fn meta(name: &str) -> NoteFileMeta {
        NoteFileMeta { name: name.into(), mtime_ms: 1, size_bytes: 1 }
    }

    #[test]
    fn pair_detects_unambiguous_move() {
        let mut map = HashMap::new();
        map.insert("Old/note.md".to_string(), dummy_entry());
        let local = vec![meta("New/note.md")];
        let pairs = pair_local_moved_objects(&local, &map);
        assert_eq!(pairs.get("New/note.md"), Some(&"Old/note.md".to_string()));
    }

    #[test]
    fn pair_skips_ambiguous_basename() {
        let mut map = HashMap::new();
        map.insert("A/note.md".to_string(), dummy_entry());
        map.insert("B/note.md".to_string(), dummy_entry());
        let local = vec![meta("C/note.md"), meta("D/note.md")];
        assert!(pair_local_moved_objects(&local, &map).is_empty());
    }

    #[test]
    fn pair_ignores_files_still_present() {
        let mut map = HashMap::new();
        map.insert("note.md".to_string(), dummy_entry());
        let local = vec![meta("note.md")];
        assert!(pair_local_moved_objects(&local, &map).is_empty());
    }

    #[test]
    fn duplicate_move_losers_keeps_highest_change_seq() {
        let hash = "h1";
        let hfe = |name: &str, seq: u64| HashFilenameEntry { filename: name.into(), change_seq: seq };
        // `from` (Old/note.md) was deleted by the move; TWO clients then landed
        // the same content+basename at B (seq 9) and C (seq 5). Keep the
        // highest change_seq (B), drop the rest (C).
        let mut push = HashMap::new();
        push.insert(hash.to_string(), vec![hfe("B/note.md", 9), hfe("C/note.md", 5)]);
        let losers = pick_duplicate_move_losers("Old/note.md", hash, &push, &HashMap::new());
        assert_eq!(losers.len(), 1);
        assert_eq!(losers[0].filename, "C/note.md");
    }

    #[test]
    fn duplicate_move_no_losers_when_unique() {
        let hash = "h1";
        let mut push = HashMap::new();
        push.insert(
            hash.to_string(),
            vec![HashFilenameEntry { filename: "only/note.md".into(), change_seq: 1 }],
        );
        let losers = pick_duplicate_move_losers("other/note.md", hash, &push, &HashMap::new());
        assert!(losers.is_empty());
    }

    #[test]
    fn current_date_is_yyyy_mm_dd() {
        let date = current_date_yyyy_mm_dd();
        // YYYY-MM-DD = 10 chars, dashes at indices 4 and 7.
        assert_eq!(date.len(), 10);
        assert_eq!(&date[4..5], "-");
        assert_eq!(&date[7..8], "-");
        assert!(date[0..4].chars().all(|c| c.is_ascii_digit()));
    }
}

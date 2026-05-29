//! Streamlined, Tauri-free E2EE sync orchestrator.
//!
//! Port of `apps/tauri/src-tauri/src/sync.rs`, covering connect / resume /
//! disconnect / status / sync_now (= run_push then run_pull). The crypto +
//! wire types are reused from `futo-notes-core` and `crate::client`; the
//! object-map persistence lives in `crate::state`.
//!
//! ## Spike simplifications (vs the full Tauri orchestrator)
//!
//! TODO(spike): hash-based rename pairing (`pair_local_moved_objects`,
//!   `derive_renames`) is omitted. A local move surfaces as a delete + a
//!   create rather than a single PUT reusing the object_id. Correct, just
//!   chattier and it tombstones+recreates.
//! TODO(spike): conflict-copy files are NOT written. On a dirty 3-way merge
//!   (or a missing merge base) we keep the REMOTE content locally and skip
//!   re-uploading the local edits — the merge loser is dropped. The full
//!   client parks local edits in `note (conflict YYYY-MM-DD).md`.
//! TODO(spike): no 50-file push checkpoints. A crash mid-first-sync can
//!   re-POST already-uploaded blobs next run (the server has them but the
//!   local map doesn't). The full client checkpoints every 50 uploads.
//! TODO(spike): no concurrent-move dedup (`resolve_concurrent_move_duplicates`).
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

use futo_notes_core::e2ee::{self, KeyMaterial, MergeResult, KEY_BYTES};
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

fn build_client(snapshot: &ConnectedState) -> Result<E2eeClient, SyncErrorKind> {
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

    // Deletes: map entries whose file is no longer on disk.
    let deletes: Vec<(String, E2eeObjectMapEntry)> = state_cell
        .object_map
        .iter()
        .filter(|(filename, _)| !local_names.contains(filename.as_str()))
        .map(|(f, e)| (f.clone(), e.clone()))
        .collect();

    let mut next = state_cell.clone();
    let mut counts = SyncCounts::default();
    let mut new_max_version = state_cell.max_version;

    // ── Uploads (serial; spike) ──
    for file in candidates {
        let filename = file.name.clone();
        let content = match read_local_note(notes_root, &filename) {
            Ok(c) => c,
            Err(e) => {
                eprintln!("[sync] could not read {filename}: {e}");
                continue;
            }
        };
        let hash = hash_sha256(&content);
        let size = content.as_bytes().len() as u64;
        let existing = next.object_map.get(&filename).cloned();

        // Content matches the recorded entry — only mtime/size drifted. Stamp
        // the map so next push fast-paths past this file.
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
                        counts.uploaded += 1;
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
                        )
                        .await
                        {
                            Ok(Some((outcome, entry, version_seq))) => {
                                new_max_version = new_max_version.max(version_seq);
                                next.object_map.insert(filename.clone(), entry);
                                match outcome {
                                    ConflictOutcome::Merged => counts.uploaded += 1,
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
/// write the merged text locally. Dirty merge or missing base → keep the
/// remote content locally and return `None` (counted as a conflict).
///
/// TODO(spike): the full client writes the user's local edits to a
/// `note (conflict YYYY-MM-DD).md` copy on a dirty merge; here we drop them
/// and keep remote. Renames adopted from a peer (`remote.path != filename`)
/// are also not handled — we always merge against the original filename.
/// How a 409 resolved: a clean merge counts as an upload; keeping remote
/// content counts as a conflict.
enum ConflictOutcome {
    Merged,
    Conflict,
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
) -> Result<Option<(ConflictOutcome, E2eeObjectMapEntry, u64)>, SyncErrorKind> {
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
                return Ok(Some((ConflictOutcome::Merged, entry, seq)));
            }
            // Lost the race again → fall through to keep-remote.
        }
    }

    // Dirty merge or missing base: accept the REMOTE content locally and
    // record the remote map entry so we stop fighting the server. The user's
    // local edits are dropped (spike — see TODO above). Returns `Conflict`
    // so the caller updates the map AND counts it as a conflict.
    write_note(notes_root, filename, &remote.content, now_ms())?;
    let entry = E2eeObjectMapEntry {
        object_id: existing.object_id.clone(),
        version: conflict.current_version,
        blob_key: current_blob_key,
        hash: Some(remote_hash),
        mtime_ms: Some(now_ms()),
        size_bytes: Some(remote.content.as_bytes().len() as u64),
    };
    Ok(Some((ConflictOutcome::Conflict, entry, conflict.current_version)))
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

    fn message(&self) -> String {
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
}

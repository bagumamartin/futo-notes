use std::collections::{HashMap, HashSet};
use std::path::Path;

use futo_notes_core::files::{classify_incoming_sync_path, IncomingSyncPath};
use futo_notes_core::hash::hash_sha256;
use futo_notes_core::image::is_syncable_filename;

use crate::checkpoint::{self, ConnectedState, ObjectState, PendingCreate};
use crate::server::{BatchMutation, Conflict, Http, Mutation, Write};
use crate::session::connect::{client, collection_error};

use super::conflict_resolution::resolve_update_conflict;
use super::encrypted_note::{decrypt, encrypt, object_state, state_from_remote};
use super::outcome::{append_derived_renames, note_id, record_checkpoint_failure};
use super::tombstones::recover_stale_claims;
use super::upload::{UploadCandidate, UploadDispatch, UploadDispatcher, UploadTarget};
use super::vault::{local_files, read_content, write_content, LocalFile};
use super::vault_fs;
use super::{
    decision, CycleFailure, FailureKind, PreWrite, Progress, RenamePair, SaveCheckpoint,
    SyncErrorKind, SyncFailure, SyncPhase, SyncProgress, SyncSummary,
};

pub(super) struct Upload<'a> {
    pub(super) name: &'a str,
    pub(super) content: &'a str,
    pub(super) hash: String,
    pub(super) size: u64,
    pub(super) mtime: i64,
    /// Why this file is being created rather than updated — the journal's
    /// per-file reason, which the caller knows and `create_fresh` does not.
    pub(super) reason: &'static str,
}

/// Reasons a push takes the branch it does, named once so the journal reads the
/// same way from every site.
mod reason {
    pub(super) const NOT_ON_SERVER: &str = "not_on_server";
    pub(super) const REMOTE_OBJECT_DELETED: &str = "remote_object_was_deleted";
    pub(super) const LOCAL_CONTENT_CHANGED: &str = "local_content_changed";
    pub(super) const SERVER_REJECTED_413: &str = "server_rejected_413";
    pub(super) const UNCHANGED_SINCE_413: &str = "unchanged_since_413";
    pub(super) const LOCAL_FILE_GONE: &str = "local_file_gone";
    pub(super) const SAME_HASH_AND_BASENAME: &str = "same_hash_and_basename";
    pub(super) const DELETE_LOST_TO_REMOTE_EDIT: &str = "delete_lost_to_remote_edit";
    pub(super) const ENCRYPT_ERROR: &str = "encrypt_error";
    pub(super) const READ_ERROR: &str = "read_error";
    pub(super) const UPLOAD_ERROR: &str = "upload_error";
    pub(super) const DELETE_ERROR: &str = "delete_error";
}

fn status_detail(status: Option<u16>) -> String {
    status.map_or_else(|| "no status".to_owned(), |status| format!("HTTP {status}"))
}

pub(super) async fn create_fresh(
    http: &Http,
    state: &mut ConnectedState,
    root: &Path,
    upload: Upload<'_>,
    summary: &mut SyncSummary,
    save_checkpoint: &SaveCheckpoint,
) -> Result<Option<ObjectState>, SyncErrorKind> {
    let ciphertext = match encrypt(&state.vault_key, upload.name, upload.content) {
        Ok(ciphertext) => ciphertext,
        Err(_) => {
            summary.failures.push(SyncFailure {
                filename: upload.name.into(),
                kind: FailureKind::Upload,
                status_code: None,
            });
            summary.decide(
                SyncPhase::Push,
                upload.name,
                decision::FAILED,
                reason::ENCRYPT_ERROR,
            );
            return Ok(None);
        }
    };
    let pending = state
        .pending_creates
        .entry(upload.name.into())
        .or_insert_with(|| PendingCreate {
            object_id: uuid::Uuid::now_v7().to_string(),
            original_name: upload.name.into(),
            hash: upload.hash.clone(),
            size_bytes: upload.size,
        })
        .clone();
    if save_checkpoint(root, state).is_err() {
        record_checkpoint_failure(summary);
        return Ok(None);
    }
    match http
        .create_object(&state.collection_id, &pending.object_id, ciphertext.clone())
        .await
    {
        Ok(created) => {
            let write = created.write;
            state.max_version = state.max_version.max(write.collection_version);
            state.oversize_skip.remove(upload.name);
            summary.uploaded += 1;
            summary.decide(
                SyncPhase::Push,
                upload.name,
                decision::UPLOADED_NEW,
                upload.reason,
            );
            if created.replayed
                && (pending.original_name != upload.name || pending.hash != upload.hash)
            {
                match http
                    .update_object(
                        &state.collection_id,
                        &write.object.id,
                        write.object.version + 1,
                        ciphertext,
                    )
                    .await
                {
                    Ok(Mutation::Written(updated)) if !updated.object.deleted => {
                        state.pending_creates.remove(upload.name);
                        state.max_version = state.max_version.max(updated.collection_version);
                        return Ok(Some(object_state(&updated, upload.hash, upload.size)));
                    }
                    Ok(_) => {
                        return Err(SyncErrorKind::Http(
                            "replayed create could not safely apply the newer local bytes".into(),
                        ));
                    }
                    Err(error) => {
                        return Err(collection_error(error));
                    }
                }
            }
            state.pending_creates.remove(upload.name);
            if created.replayed {
                Ok(Some(ObjectState {
                    object_id: write.object.id,
                    version: 0,
                    blob_key: String::new(),
                    hash: Some(pending.hash),
                    mtime_ms: None,
                    size_bytes: Some(pending.size_bytes),
                }))
            } else {
                Ok(Some(object_state(&write, upload.hash, upload.size)))
            }
        }
        Err(error) if error.is(413) => {
            state.pending_creates.remove(upload.name);
            state.oversize_skip.insert(upload.name.into(), upload.mtime);
            summary.conflicts += 1;
            summary.decide(
                SyncPhase::Push,
                upload.name,
                decision::SKIPPED_OVERSIZE,
                reason::SERVER_REJECTED_413,
            );
            Ok(None)
        }
        Err(error) => {
            summary.failures.push(SyncFailure {
                filename: upload.name.into(),
                kind: FailureKind::Upload,
                status_code: error.status,
            });
            summary.decide_with(
                SyncPhase::Push,
                upload.name,
                decision::FAILED,
                reason::UPLOAD_ERROR,
                status_detail(error.status),
            );
            Ok(None)
        }
    }
}

pub(super) struct PushContext<'a> {
    pub(super) http: &'a Http,
    pub(super) state: &'a mut ConnectedState,
    pub(super) root: &'a Path,
    pub(super) summary: &'a mut SyncSummary,
    pub(super) pre_write: &'a PreWrite,
    pub(super) save_checkpoint: &'a SaveCheckpoint,
}

fn missing_local_files(state: &ConnectedState, files: &[LocalFile]) -> Vec<(String, ObjectState)> {
    let local_names: HashSet<_> = files.iter().map(|file| file.name.as_str()).collect();
    state
        .object_map
        .iter()
        .filter(|(name, _)| !local_names.contains(name.as_str()))
        .map(|(name, entry)| (name.clone(), entry.clone()))
        .collect()
}

async fn recover_pending_creates(
    http: &Http,
    state: &mut ConnectedState,
    root: &Path,
    files: &[LocalFile],
    summary: &mut SyncSummary,
) -> Result<HashSet<String>, SyncErrorKind> {
    let settled_ids: HashSet<_> = state
        .object_map
        .values()
        .map(|entry| entry.object_id.as_str())
        .collect();
    state
        .pending_creates
        .retain(|_, pending| !settled_ids.contains(pending.object_id.as_str()));

    let local_names: HashSet<_> = files.iter().map(|file| file.name.as_str()).collect();
    let pending = state
        .pending_creates
        .iter()
        .map(|(name, pending)| (name.clone(), pending.clone()))
        .collect::<Vec<_>>();
    let mut blocked = HashSet::new();

    for (name, pending) in pending {
        if local_names.contains(name.as_str()) {
            continue;
        }
        let basename = pending
            .original_name
            .rsplit('/')
            .next()
            .unwrap_or(&pending.original_name);
        let mut matches = Vec::new();
        for file in files.iter().filter(|file| {
            !state.object_map.contains_key(&file.name)
                && !state.pending_creates.contains_key(&file.name)
                && file.name.rsplit('/').next().unwrap_or(&file.name) == basename
        }) {
            let content = read_content(root, &file.name).map_err(SyncErrorKind::Io)?;
            if hash_sha256(&content) == pending.hash {
                matches.push(file.name.clone());
            }
        }
        if matches.len() == 1 {
            state.pending_creates.remove(&name);
            state.pending_creates.insert(matches.remove(0), pending);
            continue;
        }
        if matches.len() > 1 {
            blocked.extend(matches);
            summary.failures.push(SyncFailure {
                filename: name,
                kind: FailureKind::Upload,
                status_code: None,
            });
            continue;
        }

        match http.object(&state.collection_id, &pending.object_id).await {
            Ok(object) if object.deleted => {
                state.pending_creates.remove(&name);
            }
            Ok(object) => {
                state.pending_creates.remove(&name);
                state.object_map.insert(
                    name,
                    ObjectState {
                        object_id: object.id,
                        version: 1,
                        blob_key: object.blob_key.unwrap_or_default(),
                        hash: Some(pending.hash),
                        mtime_ms: None,
                        size_bytes: Some(pending.size_bytes),
                    },
                );
            }
            Err(error) if error.is(404) => {
                state.pending_creates.remove(&name);
            }
            Err(error) => {
                summary.failures.push(SyncFailure {
                    filename: name,
                    kind: FailureKind::Upload,
                    status_code: error.status,
                });
            }
        }
    }
    Ok(blocked)
}

fn unique_rename_candidate<'a>(
    missing: &'a [(String, ObjectState)],
    claimed_missing: &HashSet<String>,
    basename: &str,
    hash: &str,
) -> Option<&'a (String, ObjectState)> {
    let mut candidates = missing.iter().filter(|(old, entry)| {
        !claimed_missing.contains(old)
            && entry.hash.as_deref() == Some(hash)
            && old.rsplit('/').next().unwrap_or(old) == basename
    });
    let candidate = candidates.next()?;
    candidates.next().is_none().then_some(candidate)
}

fn detect_local_renames(
    state: &mut ConnectedState,
    root: &Path,
    files: &[LocalFile],
    missing: &[(String, ObjectState)],
    summary: &mut SyncSummary,
) -> Result<(HashSet<String>, HashSet<String>), String> {
    let unmapped: Vec<_> = files
        .iter()
        .filter(|file| !state.object_map.contains_key(&file.name))
        .filter(|file| !state.pending_creates.contains_key(&file.name))
        .collect();
    let mut hashes = HashMap::new();
    for file in &unmapped {
        let content = read_content(root, &file.name)?;
        hashes.insert(file.name.as_str(), hash_sha256(&content));
    }
    let mut claimed_missing = HashSet::new();
    let mut renamed_files = HashSet::new();

    for file in unmapped {
        let Some(hash) = hashes.get(file.name.as_str()) else {
            continue;
        };
        let basename = file.name.rsplit('/').next().unwrap_or(&file.name);
        let Some((old, entry)) = unique_rename_candidate(missing, &claimed_missing, basename, hash)
        else {
            continue;
        };

        state.object_map.remove(old);
        state.object_map.insert(file.name.clone(), entry.clone());
        claimed_missing.insert(old.clone());
        renamed_files.insert(file.name.clone());
        summary.decide_with(
            SyncPhase::Push,
            old,
            decision::RENAME_DETECTED,
            reason::SAME_HASH_AND_BASENAME,
            file.name.clone(),
        );
        summary.renamed.push(RenamePair {
            from_id: note_id(old),
            to_id: note_id(&file.name),
        });
    }

    Ok((claimed_missing, renamed_files))
}

fn reuse_unchanged_object(
    context: &mut PushContext<'_>,
    file: &LocalFile,
    existing: &ObjectState,
    hash: &str,
    renamed: bool,
) -> bool {
    if renamed || existing.hash.as_deref() != Some(hash) {
        return false;
    }
    if let Some(server_mtime) = existing.mtime_ms {
        if server_mtime != file.mtime {
            (context.pre_write)(&file.name);
            let _ = vault_fs::set_mtime_ms(context.root, &file.name, server_mtime);
        }
    }
    let mut entry = existing.clone();
    entry.size_bytes = Some(file.size);
    context.state.object_map.insert(file.name.clone(), entry);
    true
}

fn prepare_upload(
    mut context: PushContext<'_>,
    file: &LocalFile,
    renamed: bool,
) -> Option<UploadCandidate> {
    if context.state.oversize_skip.get(&file.name) == Some(&file.mtime) {
        context.summary.conflicts += 1;
        context.summary.decide(
            SyncPhase::Push,
            &file.name,
            decision::SKIPPED_OVERSIZE,
            reason::UNCHANGED_SINCE_413,
        );
        return None;
    }
    let existing = context.state.object_map.get(&file.name).cloned();
    if !renamed
        && existing.as_ref().is_some_and(|entry| {
            entry.mtime_ms == Some(file.mtime) && entry.size_bytes == Some(file.size)
        })
    {
        return None;
    }
    let content = match read_content(context.root, &file.name) {
        Ok(content) => content,
        Err(_) => {
            context.summary.failures.push(SyncFailure {
                filename: file.name.clone(),
                kind: FailureKind::Upload,
                status_code: None,
            });
            context.summary.decide(
                SyncPhase::Push,
                &file.name,
                decision::FAILED,
                reason::READ_ERROR,
            );
            return None;
        }
    };
    let hash = hash_sha256(&content);
    if existing
        .as_ref()
        .is_some_and(|entry| reuse_unchanged_object(&mut context, file, entry, &hash, renamed))
    {
        return None;
    }
    let ciphertext = match encrypt(&context.state.vault_key, &file.name, &content) {
        Ok(ciphertext) => ciphertext,
        Err(_) => {
            context.summary.failures.push(SyncFailure {
                filename: file.name.clone(),
                kind: FailureKind::Upload,
                status_code: None,
            });
            context.summary.decide(
                SyncPhase::Push,
                &file.name,
                decision::FAILED,
                reason::ENCRYPT_ERROR,
            );
            return None;
        }
    };
    let target = match existing {
        Some(existing) => UploadTarget::Update(existing),
        None => {
            let pending = context
                .state
                .pending_creates
                .entry(file.name.clone())
                .or_insert_with(|| PendingCreate {
                    object_id: uuid::Uuid::now_v7().to_string(),
                    original_name: file.name.clone(),
                    hash: hash.clone(),
                    size_bytes: file.size,
                })
                .clone();
            UploadTarget::Create(pending)
        }
    };
    Some(UploadCandidate {
        file: file.clone(),
        target,
        content,
        hash,
        ciphertext,
        local_was_rename: renamed,
    })
}

enum CandidateResult {
    Created(Write),
    Replayed(Write),
    Updated(Write),
    Conflict(Conflict),
    TooLarge,
    Failed(Option<u16>),
}

fn map_batch_mutation(result: BatchMutation) -> CandidateResult {
    match result {
        BatchMutation::Created(write) => CandidateResult::Created(write),
        BatchMutation::Replayed(write) => CandidateResult::Replayed(write),
        BatchMutation::Updated(write) => CandidateResult::Updated(write),
        BatchMutation::Conflict(conflict) => CandidateResult::Conflict(conflict),
        BatchMutation::NotFound => CandidateResult::Failed(Some(404)),
        BatchMutation::TooLarge => CandidateResult::TooLarge,
        BatchMutation::Error(error) => {
            eprintln!("[sync] batch upload entry failed: {error}");
            CandidateResult::Failed(None)
        }
    }
}

async fn execute_classic_upload(
    http: &Http,
    collection: &str,
    candidate: &UploadCandidate,
) -> CandidateResult {
    match &candidate.target {
        UploadTarget::Update(existing) => match http
            .update_object(
                collection,
                &existing.object_id,
                existing.version + 1,
                candidate.ciphertext.clone(),
            )
            .await
        {
            Ok(Mutation::Written(write)) => CandidateResult::Updated(write),
            Ok(Mutation::Conflict(conflict)) => CandidateResult::Conflict(conflict),
            Err(error) if error.is(413) => CandidateResult::TooLarge,
            Err(error) => CandidateResult::Failed(error.status),
        },
        UploadTarget::Create(pending) => match http
            .create_object(collection, &pending.object_id, candidate.ciphertext.clone())
            .await
        {
            Ok(created) if created.replayed => CandidateResult::Replayed(created.write),
            Ok(created) => CandidateResult::Created(created.write),
            Err(error) if error.is(413) => CandidateResult::TooLarge,
            Err(error) => CandidateResult::Failed(error.status),
        },
    }
}

fn candidate_matches_disk(root: &Path, candidate: &UploadCandidate) -> bool {
    read_content(root, &candidate.file.name)
        .ok()
        .is_some_and(|content| hash_sha256(&content) == candidate.hash)
}

fn settle_created_identity(
    state: &mut ConnectedState,
    candidate: &UploadCandidate,
    result: &CandidateResult,
) {
    if matches!(&candidate.target, UploadTarget::Create(_))
        && matches!(result, CandidateResult::Created(_))
    {
        state.pending_creates.remove(&candidate.file.name);
    }
}

async fn apply_replayed_create(
    context: &mut PushContext<'_>,
    candidate: &UploadCandidate,
    write: Write,
) -> Result<Option<(String, ObjectState)>, SyncErrorKind> {
    let UploadTarget::Create(pending) = &candidate.target else {
        return Ok(Some((
            candidate.file.name.clone(),
            object_state(&write, candidate.hash.clone(), candidate.file.size),
        )));
    };
    context.state.max_version = context.state.max_version.max(write.collection_version);
    context.state.oversize_skip.remove(&candidate.file.name);

    if write.object.deleted {
        context.state.pending_creates.remove(&candidate.file.name);
        context.state.pending_creates.insert(
            candidate.file.name.clone(),
            PendingCreate {
                object_id: uuid::Uuid::now_v7().to_string(),
                original_name: candidate.file.name.clone(),
                hash: candidate.hash.clone(),
                size_bytes: candidate.file.size,
            },
        );
        return Err(SyncErrorKind::Http(
            "replayed create resolved to a deleted object; retrying with a fresh identity".into(),
        ));
    }

    if pending.original_name == candidate.file.name && pending.hash == candidate.hash {
        context.state.pending_creates.remove(&candidate.file.name);
        context.summary.uploaded += 1;
        context.summary.decide(
            SyncPhase::Push,
            &candidate.file.name,
            decision::UPLOADED_NEW,
            reason::NOT_ON_SERVER,
        );
        return Ok(Some((
            candidate.file.name.clone(),
            ObjectState {
                object_id: write.object.id,
                version: 0,
                blob_key: String::new(),
                hash: Some(pending.hash.clone()),
                mtime_ms: None,
                size_bytes: Some(pending.size_bytes),
            },
        )));
    }

    let mut baseline = object_state(&write, pending.hash.clone(), pending.size_bytes);
    baseline.mtime_ms = None;
    context.state.pending_creates.remove(&candidate.file.name);
    match context
        .http
        .update_object(
            &context.state.collection_id,
            &write.object.id,
            write.object.version + 1,
            candidate.ciphertext.clone(),
        )
        .await
    {
        Ok(Mutation::Written(updated)) if updated.object.deleted => {
            context.state.pending_creates.insert(
                candidate.file.name.clone(),
                PendingCreate {
                    object_id: uuid::Uuid::now_v7().to_string(),
                    original_name: candidate.file.name.clone(),
                    hash: candidate.hash.clone(),
                    size_bytes: candidate.file.size,
                },
            );
            Err(SyncErrorKind::Http(
                "replayed create was deleted while applying the local successor".into(),
            ))
        }
        Ok(Mutation::Written(updated)) => {
            context.state.max_version = context.state.max_version.max(updated.collection_version);
            context.summary.uploaded += 1;
            context.summary.decide(
                SyncPhase::Push,
                &candidate.file.name,
                decision::UPLOADED_UPDATE,
                reason::LOCAL_CONTENT_CHANGED,
            );
            Ok(Some((
                candidate.file.name.clone(),
                object_state(&updated, candidate.hash.clone(), candidate.file.size),
            )))
        }
        Ok(Mutation::Conflict(conflict)) => {
            let resolved = resolve_update_conflict(
                context,
                &candidate.file,
                &baseline,
                &candidate.content,
                candidate.hash.clone(),
                conflict,
                candidate.local_was_rename,
            )
            .await;
            match resolved {
                Ok(Some(resolved)) => Ok(Some(resolved)),
                Ok(None) => {
                    context
                        .state
                        .pending_creates
                        .insert(candidate.file.name.clone(), pending.clone());
                    Err(SyncErrorKind::Http(
                        "replayed create could not safely apply the newer local bytes".into(),
                    ))
                }
                Err(error) => {
                    context
                        .state
                        .pending_creates
                        .insert(candidate.file.name.clone(), pending.clone());
                    Err(error)
                }
            }
        }
        Err(error) => {
            context
                .state
                .pending_creates
                .insert(candidate.file.name.clone(), pending.clone());
            Err(collection_error(error))
        }
    }
}

fn keep_newer_local_edit_dirty(
    context: &mut PushContext<'_>,
    candidate: &UploadCandidate,
    result: CandidateResult,
) {
    let created = matches!(
        &result,
        CandidateResult::Created(_) | CandidateResult::Replayed(_)
    );
    settle_created_identity(context.state, candidate, &result);
    if let UploadTarget::Update(mut existing) = candidate.target.clone() {
        existing.mtime_ms = None;
        context
            .state
            .object_map
            .insert(candidate.file.name.clone(), existing);
    }

    match result {
        CandidateResult::Created(write)
        | CandidateResult::Replayed(write)
        | CandidateResult::Updated(write) => {
            context.state.max_version = context.state.max_version.max(write.collection_version);
            context.state.oversize_skip.remove(&candidate.file.name);
            context.summary.uploaded += 1;
            context.summary.decide(
                SyncPhase::Push,
                &candidate.file.name,
                if created {
                    decision::UPLOADED_NEW
                } else {
                    decision::UPLOADED_UPDATE
                },
                if created {
                    reason::NOT_ON_SERVER
                } else {
                    reason::LOCAL_CONTENT_CHANGED
                },
            );
            if write.object.deleted {
                context.state.object_map.remove(&candidate.file.name);
            } else {
                let mut entry = object_state(&write, candidate.hash.clone(), candidate.file.size);
                entry.mtime_ms = None;
                context
                    .state
                    .object_map
                    .insert(candidate.file.name.clone(), entry);
            }
        }
        CandidateResult::Conflict(_) => {
            context.summary.failures.push(SyncFailure {
                filename: candidate.file.name.clone(),
                kind: FailureKind::Upload,
                status_code: Some(409),
            });
            context.summary.decide_with(
                SyncPhase::Push,
                &candidate.file.name,
                decision::FAILED,
                reason::UPLOAD_ERROR,
                status_detail(Some(409)),
            );
        }
        CandidateResult::TooLarge => {
            context.summary.conflicts += 1;
            context.summary.decide(
                SyncPhase::Push,
                &candidate.file.name,
                decision::SKIPPED_OVERSIZE,
                reason::SERVER_REJECTED_413,
            );
        }
        CandidateResult::Failed(status_code) => {
            context.summary.failures.push(SyncFailure {
                filename: candidate.file.name.clone(),
                kind: FailureKind::Upload,
                status_code,
            });
            context.summary.decide_with(
                SyncPhase::Push,
                &candidate.file.name,
                decision::FAILED,
                reason::UPLOAD_ERROR,
                status_detail(status_code),
            );
        }
    }
}

async fn apply_candidate(
    mut context: PushContext<'_>,
    candidate: UploadCandidate,
    result: CandidateResult,
) -> Result<(), SyncErrorKind> {
    if !candidate_matches_disk(context.root, &candidate) {
        keep_newer_local_edit_dirty(&mut context, &candidate, result);
        return Ok(());
    }

    settle_created_identity(context.state, &candidate, &result);
    let applied = match result {
        CandidateResult::Created(write) | CandidateResult::Updated(write)
            if write.object.deleted =>
        {
            create_fresh(
                context.http,
                context.state,
                context.root,
                Upload {
                    name: &candidate.file.name,
                    content: &candidate.content,
                    hash: candidate.hash.clone(),
                    size: candidate.file.size,
                    mtime: candidate.file.mtime,
                    reason: reason::REMOTE_OBJECT_DELETED,
                },
                context.summary,
                context.save_checkpoint,
            )
            .await?
            .map(|entry| (candidate.file.name.clone(), entry))
        }
        CandidateResult::Replayed(write) => {
            apply_replayed_create(&mut context, &candidate, write).await?
        }
        CandidateResult::Created(write) | CandidateResult::Updated(write) => {
            let is_update = matches!(&candidate.target, UploadTarget::Update(_));
            context.state.max_version = context.state.max_version.max(write.collection_version);
            context.state.oversize_skip.remove(&candidate.file.name);
            context.summary.uploaded += 1;
            context.summary.decide(
                SyncPhase::Push,
                &candidate.file.name,
                if is_update {
                    decision::UPLOADED_UPDATE
                } else {
                    decision::UPLOADED_NEW
                },
                if is_update {
                    reason::LOCAL_CONTENT_CHANGED
                } else {
                    reason::NOT_ON_SERVER
                },
            );
            Some((
                candidate.file.name.clone(),
                object_state(&write, candidate.hash.clone(), candidate.file.size),
            ))
        }
        CandidateResult::Conflict(conflict) => {
            let UploadTarget::Update(existing) = &candidate.target else {
                context.summary.failures.push(SyncFailure {
                    filename: candidate.file.name.clone(),
                    kind: FailureKind::Upload,
                    status_code: Some(409),
                });
                return Ok(());
            };
            resolve_update_conflict(
                &mut context,
                &candidate.file,
                existing,
                &candidate.content,
                candidate.hash.clone(),
                conflict,
                candidate.local_was_rename,
            )
            .await?
        }
        CandidateResult::TooLarge => {
            context
                .state
                .oversize_skip
                .insert(candidate.file.name.clone(), candidate.file.mtime);
            context.summary.conflicts += 1;
            context.summary.decide(
                SyncPhase::Push,
                &candidate.file.name,
                decision::SKIPPED_OVERSIZE,
                reason::SERVER_REJECTED_413,
            );
            None
        }
        CandidateResult::Failed(status_code) => {
            context.summary.failures.push(SyncFailure {
                filename: candidate.file.name.clone(),
                kind: FailureKind::Upload,
                status_code,
            });
            context.summary.decide_with(
                SyncPhase::Push,
                &candidate.file.name,
                decision::FAILED,
                reason::UPLOAD_ERROR,
                status_detail(status_code),
            );
            None
        }
    };
    if let Some((target, mut entry)) = applied {
        let newer_local_edit =
            target == candidate.file.name && !candidate_matches_disk(context.root, &candidate);
        if newer_local_edit {
            entry.mtime_ms = None;
        } else if let Some(modified) = entry.mtime_ms {
            (context.pre_write)(&target);
            let _ = vault_fs::set_mtime_ms(context.root, &target, modified);
        }
        if target != candidate.file.name {
            context.state.object_map.remove(&candidate.file.name);
        }
        context.state.object_map.insert(target, entry);
    }
    Ok(())
}

fn checkpoint_progress(
    root: &Path,
    state: &ConnectedState,
    summary: &mut SyncSummary,
    completed: usize,
    save_checkpoint: &SaveCheckpoint,
) {
    if completed % 50 == 0 && save_checkpoint(root, state).is_err() {
        record_checkpoint_failure(summary);
    }
}

fn checkpoint_completed_chunk(
    root: &Path,
    state: &ConnectedState,
    summary: &mut SyncSummary,
    save_checkpoint: &SaveCheckpoint,
) {
    if save_checkpoint(root, state).is_err() {
        record_checkpoint_failure(summary);
    }
}

struct UploadApplyContext<'a> {
    http: &'a Http,
    state: &'a mut ConnectedState,
    root: &'a Path,
    summary: &'a mut SyncSummary,
    pre_write: &'a PreWrite,
    progress: &'a Progress,
    progress_total: usize,
    completed: usize,
    save_checkpoint: &'a SaveCheckpoint,
}

impl UploadApplyContext<'_> {
    async fn apply(&mut self, dispatches: Vec<UploadDispatch>) -> Result<(), SyncErrorKind> {
        for dispatch in dispatches {
            let (candidate, result) = match dispatch {
                UploadDispatch::Batch(candidate, result) => (candidate, map_batch_mutation(result)),
                UploadDispatch::Classic(candidate) => {
                    let result =
                        execute_classic_upload(self.http, &self.state.collection_id, &candidate)
                            .await;
                    (candidate, result)
                }
            };
            apply_candidate(
                PushContext {
                    http: self.http,
                    state: self.state,
                    root: self.root,
                    summary: self.summary,
                    pre_write: self.pre_write,
                    save_checkpoint: self.save_checkpoint,
                },
                candidate,
                result,
            )
            .await?;
            self.completed += 1;
            (self.progress)(SyncProgress {
                phase: "pushing",
                current: self.completed,
                total: self.progress_total,
            });
            checkpoint_progress(
                self.root,
                self.state,
                self.summary,
                self.completed,
                self.save_checkpoint,
            );
        }
        Ok(())
    }

    fn checkpoint_chunk(&mut self) {
        checkpoint_completed_chunk(self.root, self.state, self.summary, self.save_checkpoint);
    }
}

fn eligible_deletions(
    missing: Vec<(String, ObjectState)>,
    claimed_missing: &HashSet<String>,
    state: &ConnectedState,
) -> Vec<(String, ObjectState)> {
    missing
        .into_iter()
        .filter(|(name, _)| !claimed_missing.contains(name))
        .filter(|(name, _)| is_syncable_filename(name))
        .filter_map(|(name, _)| {
            state
                .object_map
                .get(&name)
                .cloned()
                .map(|entry| (name, entry))
        })
        .collect()
}

async fn apply_delete_conflict(
    context: &mut PushContext<'_>,
    name: &str,
    entry: &ObjectState,
) -> Result<(), SyncErrorKind> {
    let current = context
        .http
        .object(&context.state.collection_id, &entry.object_id)
        .await
        .map_err(collection_error)?;
    let Ok(remote) = decrypt(context.http, &context.state.vault_key, &current).await else {
        return Ok(());
    };
    let target = match classify_incoming_sync_path(&remote.name) {
        IncomingSyncPath::Accept => remote.name.clone(),
        IncomingSyncPath::Sanitize(name) => name,
        _ => name.to_owned(),
    };
    write_content(context.root, &target, &remote.content, context.pre_write)
        .map_err(SyncErrorKind::Io)?;
    let remote_state = state_from_remote(&remote);
    if let Some(mtime) = remote_state.mtime_ms {
        let _ = vault_fs::set_mtime_ms(context.root, &target, mtime);
    }
    context.state.object_map.remove(name);
    context
        .state
        .object_map
        .insert(target.clone(), remote_state);
    context.summary.downloaded += 1;
    context.summary.conflicts += 1;
    context.summary.local_writes_applied += 1;
    context.summary.peer_updated_ids.push(note_id(&target));
    context.summary.decide_with(
        SyncPhase::Push,
        name,
        decision::DOWNLOADED,
        reason::DELETE_LOST_TO_REMOTE_EDIT,
        target.clone(),
    );
    Ok(())
}

async fn delete_missing_objects(
    mut context: PushContext<'_>,
    missing: Vec<(String, ObjectState)>,
    claimed_missing: &HashSet<String>,
) -> Result<(), SyncErrorKind> {
    let deleted = eligible_deletions(missing, claimed_missing, context.state);

    for (name, entry) in deleted {
        match context
            .http
            .delete_object(
                &context.state.collection_id,
                &entry.object_id,
                entry.version,
            )
            .await
        {
            Ok(Mutation::Written(write)) => {
                context.state.max_version = context.state.max_version.max(write.collection_version);
                context.state.object_map.remove(&name);
                context.summary.deleted += 1;
                context.summary.deleted_ids.push(note_id(&name));
                context.summary.decide(
                    SyncPhase::Push,
                    &name,
                    decision::DELETED_REMOTE,
                    reason::LOCAL_FILE_GONE,
                );
            }
            Ok(Mutation::Conflict(_)) => {
                apply_delete_conflict(&mut context, &name, &entry).await?;
            }
            Err(error) => {
                context.summary.failures.push(SyncFailure {
                    filename: name.clone(),
                    kind: FailureKind::Delete,
                    status_code: error.status,
                });
                context.summary.decide_with(
                    SyncPhase::Push,
                    &name,
                    decision::FAILED,
                    reason::DELETE_ERROR,
                    status_detail(error.status),
                );
            }
        }
    }
    Ok(())
}

pub(crate) async fn push(
    state: &ConnectedState,
    root: &Path,
    progress: &Progress,
    pre_write: &PreWrite,
) -> Result<(SyncSummary, ConnectedState), SyncErrorKind> {
    push_with_checkpoint(state, root, progress, pre_write, &checkpoint::save)
        .await
        .map_err(|failure| failure.kind)
}

pub(crate) async fn push_with_checkpoint(
    state: &ConnectedState,
    root: &Path,
    progress: &Progress,
    pre_write: &PreWrite,
    save_checkpoint: &SaveCheckpoint,
) -> Result<(SyncSummary, ConnectedState), CycleFailure> {
    recover_stale_claims(root, pre_write);
    let mut files = local_files(root).map_err(|error| CycleFailure {
        kind: SyncErrorKind::Io(error),
        state: state.clone(),
    })?;
    let http = client(state).map_err(|kind| CycleFailure {
        kind,
        state: state.clone(),
    })?;
    let mut next = state.clone();
    let mut summary = SyncSummary::default();
    let blocked_pending = recover_pending_creates(&http, &mut next, root, &files, &mut summary)
        .await
        .map_err(|kind| CycleFailure {
            kind,
            state: next.clone(),
        })?;
    let missing = missing_local_files(&next, &files);
    let (claimed_missing, renamed_files) =
        detect_local_renames(&mut next, root, &files, &missing, &mut summary).map_err(|error| {
            CycleFailure {
                kind: SyncErrorKind::Io(error),
                state: next.clone(),
            }
        })?;
    files.sort_by_key(|file| file.size);

    progress(SyncProgress {
        phase: "pushing",
        current: 0,
        total: files.len() + missing.len(),
    });
    {
        let mut dispatcher = UploadDispatcher::new(&http, &next.collection_id);
        let mut apply_context = UploadApplyContext {
            http: &http,
            state: &mut next,
            root,
            summary: &mut summary,
            pre_write,
            progress,
            progress_total: files.len() + missing.len(),
            completed: 0,
            save_checkpoint,
        };
        for file in &files {
            if blocked_pending.contains(&file.name) {
                continue;
            }
            if dispatcher.is_at_capacity() {
                let ready = dispatcher
                    .next_completed()
                    .await
                    .expect("capacity implies an active upload task");
                apply_context
                    .apply(ready)
                    .await
                    .map_err(|kind| CycleFailure {
                        kind,
                        state: apply_context.state.clone(),
                    })?;
                apply_context.checkpoint_chunk();
            }
            let Some(candidate) = prepare_upload(
                PushContext {
                    http: &http,
                    state: apply_context.state,
                    root,
                    summary: apply_context.summary,
                    pre_write,
                    save_checkpoint,
                },
                file,
                renamed_files.contains(&file.name),
            ) else {
                continue;
            };
            if dispatcher.will_dispatch(&candidate)
                && save_checkpoint(root, apply_context.state).is_err()
            {
                record_checkpoint_failure(apply_context.summary);
                continue;
            }
            let ready = dispatcher.push(candidate).await;
            if !ready.is_empty() {
                apply_context
                    .apply(ready)
                    .await
                    .map_err(|kind| CycleFailure {
                        kind,
                        state: apply_context.state.clone(),
                    })?;
                apply_context.checkpoint_chunk();
            }
        }
        if dispatcher.has_buffered() {
            if save_checkpoint(root, apply_context.state).is_err() {
                record_checkpoint_failure(apply_context.summary);
                dispatcher.discard_buffered();
            } else {
                let ready = dispatcher.flush().await;
                if !ready.is_empty() {
                    apply_context
                        .apply(ready)
                        .await
                        .map_err(|kind| CycleFailure {
                            kind,
                            state: apply_context.state.clone(),
                        })?;
                    apply_context.checkpoint_chunk();
                }
            }
        }
        while let Some(ready) = dispatcher.next_completed().await {
            apply_context
                .apply(ready)
                .await
                .map_err(|kind| CycleFailure {
                    kind,
                    state: apply_context.state.clone(),
                })?;
            apply_context.checkpoint_chunk();
        }
    }
    if let Err(kind) = delete_missing_objects(
        PushContext {
            http: &http,
            state: &mut next,
            root,
            summary: &mut summary,
            pre_write,
            save_checkpoint,
        },
        missing,
        &claimed_missing,
    )
    .await
    {
        return Err(CycleFailure { kind, state: next });
    }
    append_derived_renames(&mut summary, &state.object_map, &next.object_map);
    if save_checkpoint(root, &next).is_err() {
        record_checkpoint_failure(&mut summary);
    }
    Ok((summary, next))
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use wiremock::matchers::{header, method, path, query_param};
    use wiremock::{Mock, MockServer, Request, ResponseTemplate};

    use super::*;

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new() -> Self {
            static COUNTER: AtomicU32 = AtomicU32::new(0);
            let n = COUNTER.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "futo-sync-push-test-{}-{n}",
                futo_notes_core::files::now_ms()
            ));
            std::fs::create_dir_all(&root).unwrap();
            Self(root)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempRoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn no_progress(_: SyncProgress) {}

    fn no_pre_write(_: &str) {}

    fn connected() -> ConnectedState {
        ConnectedState {
            base_url: "http://127.0.0.1:1".into(),
            token: "token".into(),
            user_id: "user".into(),
            collection_id: "collection".into(),
            vault_key: [5; 32],
            object_map: HashMap::new(),
            pending_creates: HashMap::new(),
            max_version: 0,
            pull_cursor: 0,
            oversize_skip: HashMap::new(),
        }
    }

    fn batch_object_ids(body: &[u8]) -> Vec<String> {
        let mut offset = 0;
        let mut ids = Vec::new();
        while offset < body.len() {
            offset += 1;
            let object_id_len = u16::from_be_bytes([body[offset], body[offset + 1]]) as usize;
            offset += 2;
            ids.push(String::from_utf8(body[offset..offset + object_id_len].to_vec()).unwrap());
            offset += object_id_len + 4;
            let ciphertext_len = u32::from_be_bytes([
                body[offset],
                body[offset + 1],
                body[offset + 2],
                body[offset + 3],
            ]) as usize;
            offset += 4 + ciphertext_len;
        }
        ids
    }

    fn batch_write_response(request: &Request) -> ResponseTemplate {
        let object_ids = batch_object_ids(&request.body);
        let count = object_ids.len();
        let version_base = if count == 100 { 0 } else { 100 };
        let results = object_ids
            .into_iter()
            .enumerate()
            .map(|(index, object_id)| {
                let version = version_base + index + 1;
                serde_json::json!({
                    "status": "created",
                    "object": {
                        "id": object_id,
                        "version": 1,
                        "change_seq": version,
                        "blob_key": format!("blob-{version}"),
                        "updated_at": "2026-07-29T12:00:00Z"
                    },
                    "collectionVersion": version
                })
            })
            .collect::<Vec<_>>();
        let response =
            ResponseTemplate::new(200).set_body_json(serde_json::json!({"results": results}));
        if count == 2 {
            response.set_delay(Duration::from_secs(5))
        } else {
            response
        }
    }

    fn two_entry_batch_write_response(request: &Request) -> ResponseTemplate {
        let results = batch_object_ids(&request.body)
            .into_iter()
            .enumerate()
            .map(|(index, object_id)| {
                let version = index + 1;
                serde_json::json!({
                    "status": "created",
                    "object": {
                        "id": object_id,
                        "version": 1,
                        "change_seq": version,
                        "blob_key": format!("blob-{version}"),
                        "updated_at": "2026-07-29T12:00:00Z"
                    },
                    "collectionVersion": version
                })
            })
            .collect::<Vec<_>>();
        ResponseTemplate::new(200).set_body_json(serde_json::json!({"results": results}))
    }

    fn mutation_server() -> (String, Arc<AtomicUsize>, std::thread::JoinHandle<()>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let address = listener.local_addr().unwrap();
        let mutations = Arc::new(AtomicUsize::new(0));
        let observed = Arc::clone(&mutations);
        let handle = std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(1);
            while Instant::now() < deadline {
                match listener.accept() {
                    Ok((mut stream, _)) => {
                        let mut request = [0; 4096];
                        let read = stream.read(&mut request).unwrap_or(0);
                        if request[..read].starts_with(b"DELETE ") {
                            observed.fetch_add(1, Ordering::Relaxed);
                        }
                        let body = r#"{"error":"injected"}"#;
                        write!(
                            stream,
                            "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .unwrap();
                        return;
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(error) => panic!("mutation server failed: {error}"),
                }
            }
        });
        (format!("http://{address}"), mutations, handle)
    }

    #[tokio::test]
    async fn incomplete_root_scan_stops_before_remote_deletion() {
        let root = TempRoot::new();
        std::fs::remove_dir(root.path()).unwrap();
        let (base_url, mutations, server) = mutation_server();
        let mut state = connected();
        state.base_url = base_url;
        state.object_map.insert(
            "healthy.md".into(),
            ObjectState {
                object_id: "healthy-object".into(),
                version: 1,
                blob_key: "healthy-blob".into(),
                hash: Some(hash_sha256("healthy")),
                mtime_ms: Some(1),
                size_bytes: Some(7),
            },
        );

        let result = push(&state, root.path(), &no_progress, &no_pre_write).await;
        server.join().unwrap();

        assert!(matches!(result, Err(SyncErrorKind::Io(_))));
        assert_eq!(mutations.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn rename_read_failure_stops_before_remote_deletion() {
        let root = TempRoot::new();
        std::fs::write(root.path().join("note.md"), [0xff]).unwrap();
        let (base_url, mutations, server) = mutation_server();
        let mut state = connected();
        state.base_url = base_url;
        state.object_map.insert(
            "folder/note.md".into(),
            ObjectState {
                object_id: "healthy-object".into(),
                version: 1,
                blob_key: "healthy-blob".into(),
                hash: Some(hash_sha256("healthy")),
                mtime_ms: Some(1),
                size_bytes: Some(7),
            },
        );

        let result = push(&state, root.path(), &no_progress, &no_pre_write).await;
        server.join().unwrap();

        assert!(matches!(result, Err(SyncErrorKind::Io(_))));
        assert_eq!(mutations.load(Ordering::Relaxed), 0);
    }

    #[tokio::test]
    async fn two_new_notes_use_one_batch_upload_request() {
        let root = TempRoot::new();
        std::fs::write(root.path().join("a.md"), "alpha").unwrap();
        std::fs::write(root.path().join("b.md"), "bravo").unwrap();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/collections/collection/blob-objects/batch"))
            .respond_with(two_entry_batch_write_response)
            .expect(1)
            .mount(&server)
            .await;
        let mut state = connected();
        state.base_url = server.uri();

        let (summary, next) = push(&state, root.path(), &no_progress, &no_pre_write)
            .await
            .unwrap();

        assert_eq!(summary.uploaded, 2);
        assert!(summary.failures.is_empty());
        assert_eq!(next.object_map.len(), 2);
        assert!(next.pending_creates.is_empty());
        assert_eq!(next.max_version, 2);
    }

    #[tokio::test]
    async fn create_identity_is_checkpointed_before_a_classic_request() {
        let root = TempRoot::new();
        std::fs::write(root.path().join("note.md"), "body").unwrap();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/collections/collection/blob-objects"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "object": {
                    "id": "should-not-be-created",
                    "version": 1,
                    "change_seq": 1,
                    "blob_key": "should-not-exist"
                },
                "collectionVersion": 1
            })))
            .expect(0)
            .mount(&server)
            .await;
        let mut state = connected();
        state.base_url = server.uri();
        let fail_checkpoint = |_: &Path, _: &ConnectedState| Err("disk full".into());

        let result = push_with_checkpoint(
            &state,
            root.path(),
            &no_progress,
            &no_pre_write,
            &fail_checkpoint,
        )
        .await;
        let (summary, next) = match result {
            Ok(result) => result,
            Err(_) => panic!("checkpoint failure should remain a reported item failure"),
        };

        server.verify().await;
        assert_eq!(summary.uploaded, 0);
        assert_eq!(summary.failures.len(), 1);
        assert_eq!(summary.failures[0].kind, FailureKind::Checkpoint);
        assert!(next.object_map.is_empty());
        assert_eq!(next.pending_creates.len(), 1);
        assert_eq!(next.pending_creates["note.md"].original_name, "note.md");
    }

    #[tokio::test]
    async fn restart_reuses_the_persisted_identity_for_classic_create() {
        let root = TempRoot::new();
        std::fs::write(root.path().join("note.md"), "body").unwrap();
        let failing_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/collections/collection/blob-objects"))
            .respond_with(ResponseTemplate::new(500))
            .expect(1)
            .mount(&failing_server)
            .await;
        let mut state = connected();
        state.base_url = failing_server.uri();

        let (first_summary, first_state) = push(&state, root.path(), &no_progress, &no_pre_write)
            .await
            .unwrap();
        assert_eq!(first_summary.uploaded, 0);
        assert_eq!(first_state.pending_creates.len(), 1);
        let persisted = checkpoint::load(root.path(), "collection");
        let object_id = persisted.pending_creates["note.md"].object_id.clone();

        let succeeding_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/collections/collection/blob-objects"))
            .and(header("idempotency-key", object_id.as_str()))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "object": {
                    "id": object_id,
                    "version": 1,
                    "change_seq": 1,
                    "blob_key": "blob"
                },
                "collectionVersion": 1
            })))
            .expect(1)
            .mount(&succeeding_server)
            .await;
        let mut restarted = first_state;
        restarted.base_url = succeeding_server.uri();

        let (second_summary, settled) = push(&restarted, root.path(), &no_progress, &no_pre_write)
            .await
            .unwrap();

        assert_eq!(second_summary.uploaded, 1);
        assert!(settled.pending_creates.is_empty());
        assert_eq!(settled.object_map["note.md"].object_id, object_id);
    }

    #[tokio::test]
    async fn restart_after_a_lost_create_checkpoint_replays_without_a_new_identity() {
        let root = TempRoot::new();
        std::fs::write(root.path().join("note.md"), "body").unwrap();
        let first_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/collections/collection/blob-objects"))
            .respond_with(|request: &Request| {
                let object_id = request
                    .headers
                    .get("idempotency-key")
                    .and_then(|value| value.to_str().ok())
                    .expect("idempotency key");
                ResponseTemplate::new(201).set_body_json(serde_json::json!({
                    "object": {
                        "id": object_id,
                        "version": 1,
                        "change_seq": 1,
                        "blob_key": "blob"
                    },
                    "collectionVersion": 1
                }))
            })
            .expect(1)
            .mount(&first_server)
            .await;
        let mut state = connected();
        state.base_url = first_server.uri();
        let saves = Arc::new(AtomicUsize::new(0));
        let observed_saves = Arc::clone(&saves);
        let lose_settlement_checkpoint = move |root: &Path, state: &ConnectedState| {
            if observed_saves.fetch_add(1, Ordering::Relaxed) == 0 {
                checkpoint::save(root, state)
            } else {
                Err("injected post-response checkpoint failure".into())
            }
        };

        let first = push_with_checkpoint(
            &state,
            root.path(),
            &no_progress,
            &no_pre_write,
            &lose_settlement_checkpoint,
        )
        .await;
        let (first_summary, first_state) = match first {
            Ok(result) => result,
            Err(_) => panic!("checkpoint failure should be summarized"),
        };
        assert_eq!(first_summary.uploaded, 1);
        assert!(first_state.pending_creates.is_empty());
        let disk = checkpoint::load(root.path(), "collection");
        assert!(disk.object_map.is_empty());
        let object_id = disk.pending_creates["note.md"].object_id.clone();

        let replay_server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/collections/collection/blob-objects"))
            .and(header("idempotency-key", object_id.as_str()))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "object": {
                    "id": object_id,
                    "version": 1,
                    "change_seq": 1,
                    "blob_key": "blob"
                },
                "collectionVersion": 1,
                "replayed": true
            })))
            .expect(1)
            .mount(&replay_server)
            .await;
        let mut restarted = connected();
        restarted.base_url = replay_server.uri();
        restarted.pending_creates = disk.pending_creates;

        let (replay_summary, replayed) = push(&restarted, root.path(), &no_progress, &no_pre_write)
            .await
            .unwrap();

        assert_eq!(replay_summary.uploaded, 1);
        assert!(replayed.pending_creates.is_empty());
        assert_eq!(replayed.object_map["note.md"].object_id, object_id);
    }

    #[tokio::test]
    async fn batch_404_classic_fallback_keeps_each_create_identity() {
        let root = TempRoot::new();
        std::fs::write(root.path().join("a.md"), "alpha").unwrap();
        std::fs::write(root.path().join("b.md"), "bravo").unwrap();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/collections/collection/blob-objects/batch"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        for (object_id, change_seq) in [
            ("01890000-0000-7000-8000-00000000d001", 1),
            ("01890000-0000-7000-8000-00000000d002", 2),
        ] {
            Mock::given(method("POST"))
                .and(path("/api/collections/collection/blob-objects"))
                .and(header("idempotency-key", object_id))
                .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                    "object": {
                        "id": object_id,
                        "version": 1,
                        "change_seq": change_seq,
                        "blob_key": format!("blob-{change_seq}")
                    },
                    "collectionVersion": change_seq
                })))
                .expect(1)
                .mount(&server)
                .await;
        }
        let mut state = connected();
        state.base_url = server.uri();
        for (name, object_id) in [
            ("a.md", "01890000-0000-7000-8000-00000000d001"),
            ("b.md", "01890000-0000-7000-8000-00000000d002"),
        ] {
            let content = std::fs::read_to_string(root.path().join(name)).unwrap();
            state.pending_creates.insert(
                name.into(),
                PendingCreate {
                    object_id: object_id.into(),
                    original_name: name.into(),
                    hash: hash_sha256(&content),
                    size_bytes: content.len() as u64,
                },
            );
        }

        let (summary, settled) = push(&state, root.path(), &no_progress, &no_pre_write)
            .await
            .unwrap();

        assert_eq!(summary.uploaded, 2);
        assert!(settled.pending_creates.is_empty());
        assert_eq!(
            settled.object_map["a.md"].object_id,
            "01890000-0000-7000-8000-00000000d001"
        );
        assert_eq!(
            settled.object_map["b.md"].object_id,
            "01890000-0000-7000-8000-00000000d002"
        );
    }

    #[tokio::test]
    async fn legacy_server_fallback_accepts_server_generated_create_ids() {
        let root = TempRoot::new();
        std::fs::write(root.path().join("a.md"), "alpha").unwrap();
        std::fs::write(root.path().join("b.md"), "bravo").unwrap();
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/collections/collection/blob-objects/batch"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        for (pending_id, returned_id, change_seq) in [
            ("01890000-0000-7000-8000-00000000d011", "legacy-object-a", 1),
            ("01890000-0000-7000-8000-00000000d012", "legacy-object-b", 2),
        ] {
            Mock::given(method("POST"))
                .and(path("/api/collections/collection/blob-objects"))
                .and(header("idempotency-key", pending_id))
                .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                    "object": {
                        "id": returned_id,
                        "version": 1,
                        "change_seq": change_seq,
                        "blob_key": format!("legacy-blob-{change_seq}")
                    },
                    "collectionVersion": change_seq
                })))
                .expect(1)
                .mount(&server)
                .await;
        }
        let mut state = connected();
        state.base_url = server.uri();
        for (name, pending_id) in [
            ("a.md", "01890000-0000-7000-8000-00000000d011"),
            ("b.md", "01890000-0000-7000-8000-00000000d012"),
        ] {
            let content = std::fs::read_to_string(root.path().join(name)).unwrap();
            state.pending_creates.insert(
                name.into(),
                PendingCreate {
                    object_id: pending_id.into(),
                    original_name: name.into(),
                    hash: hash_sha256(&content),
                    size_bytes: content.len() as u64,
                },
            );
        }

        let (summary, settled) = push(&state, root.path(), &no_progress, &no_pre_write)
            .await
            .unwrap();

        assert_eq!(summary.uploaded, 2);
        assert!(settled.pending_creates.is_empty());
        assert_eq!(settled.object_map["a.md"].object_id, "legacy-object-a");
        assert_eq!(settled.object_map["b.md"].object_id, "legacy-object-b");
    }

    #[tokio::test]
    async fn replayed_create_with_newer_local_bytes_is_followed_by_an_update() {
        let root = TempRoot::new();
        std::fs::write(root.path().join("note.md"), "edited after first attempt").unwrap();
        let object_id = "01890000-0000-7000-8000-00000000e001";
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/collections/collection/blob-objects"))
            .and(header("idempotency-key", object_id))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "object": {
                    "id": object_id,
                    "version": 1,
                    "change_seq": 1,
                    "blob_key": "original-blob"
                },
                "collectionVersion": 1,
                "replayed": true
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path(format!(
                "/api/collections/collection/blob-objects/{object_id}"
            )))
            .and(query_param("version", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "object": {
                    "id": object_id,
                    "version": 2,
                    "change_seq": 2,
                    "blob_key": "edited-blob"
                },
                "collectionVersion": 2
            })))
            .expect(1)
            .mount(&server)
            .await;
        let mut state = connected();
        state.base_url = server.uri();
        state.pending_creates.insert(
            "note.md".into(),
            PendingCreate {
                object_id: object_id.into(),
                original_name: "note.md".into(),
                hash: hash_sha256("original bytes"),
                size_bytes: 14,
            },
        );

        let (summary, settled) = push(&state, root.path(), &no_progress, &no_pre_write)
            .await
            .unwrap();

        assert_eq!(summary.uploaded, 1);
        assert!(settled.pending_creates.is_empty());
        assert_eq!(settled.object_map["note.md"].version, 2);
        assert_eq!(
            settled.object_map["note.md"].hash.as_deref(),
            Some(hash_sha256("edited after first attempt").as_str())
        );
    }

    #[tokio::test]
    async fn unchanged_replayed_create_stays_stale_until_pull_hydrates_it() {
        let root = TempRoot::new();
        std::fs::write(root.path().join("note.md"), "original bytes").unwrap();
        let object_id = "01890000-0000-7000-8000-00000000e002";
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/collections/collection/blob-objects"))
            .and(header("idempotency-key", object_id))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "object": {
                    "id": object_id,
                    "version": 4,
                    "change_seq": 9,
                    "blob_key": "possibly-newer-peer-blob"
                },
                "collectionVersion": 9,
                "replayed": true
            })))
            .expect(1)
            .mount(&server)
            .await;
        let mut state = connected();
        state.base_url = server.uri();
        state.pending_creates.insert(
            "note.md".into(),
            PendingCreate {
                object_id: object_id.into(),
                original_name: "note.md".into(),
                hash: hash_sha256("original bytes"),
                size_bytes: 14,
            },
        );

        let (summary, settled) = push(&state, root.path(), &no_progress, &no_pre_write)
            .await
            .unwrap();

        assert_eq!(summary.uploaded, 1);
        assert!(settled.pending_creates.is_empty());
        assert_eq!(settled.object_map["note.md"].object_id, object_id);
        assert_eq!(settled.object_map["note.md"].version, 0);
        assert!(settled.object_map["note.md"].blob_key.is_empty());
    }

    #[tokio::test]
    async fn failed_successor_update_after_replay_stops_before_pull() {
        let root = TempRoot::new();
        std::fs::write(root.path().join("note.md"), "edited after first attempt").unwrap();
        let object_id = "01890000-0000-7000-8000-00000000e003";
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/collections/collection/blob-objects"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "object": {
                    "id": object_id,
                    "version": 1,
                    "change_seq": 1,
                    "blob_key": "original-blob"
                },
                "collectionVersion": 1,
                "replayed": true
            })))
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path(format!(
                "/api/collections/collection/blob-objects/{object_id}"
            )))
            .respond_with(ResponseTemplate::new(500))
            .expect(1)
            .mount(&server)
            .await;
        let mut state = connected();
        state.base_url = server.uri();
        state.pending_creates.insert(
            "note.md".into(),
            PendingCreate {
                object_id: object_id.into(),
                original_name: "note.md".into(),
                hash: hash_sha256("original bytes"),
                size_bytes: 14,
            },
        );

        let result = push_with_checkpoint(
            &state,
            root.path(),
            &no_progress,
            &no_pre_write,
            &checkpoint::save,
        )
        .await;

        let failure = match result {
            Err(failure) => failure,
            Ok(_) => panic!("unsafe replay successor failure must stop the push-first cycle"),
        };
        assert_eq!(
            failure.state.pending_creates["note.md"].object_id,
            object_id
        );
        assert!(failure.state.object_map.is_empty());
    }

    #[tokio::test]
    async fn restart_rebinds_a_uniquely_renamed_pending_create() {
        let root = TempRoot::new();
        std::fs::create_dir(root.path().join("new")).unwrap();
        std::fs::write(root.path().join("new/note.md"), "original bytes").unwrap();
        let object_id = "01890000-0000-7000-8000-00000000e004";
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/collections/collection/blob-objects"))
            .and(header("idempotency-key", object_id))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "object": {
                    "id": object_id,
                    "version": 1,
                    "change_seq": 1,
                    "blob_key": "blob"
                },
                "collectionVersion": 1
            })))
            .expect(1)
            .mount(&server)
            .await;
        let mut state = connected();
        state.base_url = server.uri();
        state.pending_creates.insert(
            "old/note.md".into(),
            PendingCreate {
                object_id: object_id.into(),
                original_name: "old/note.md".into(),
                hash: hash_sha256("original bytes"),
                size_bytes: 14,
            },
        );

        let (summary, settled) = push(&state, root.path(), &no_progress, &no_pre_write)
            .await
            .unwrap();

        assert_eq!(summary.uploaded, 1);
        assert!(settled.pending_creates.is_empty());
        assert_eq!(settled.object_map["new/note.md"].object_id, object_id);
    }

    #[tokio::test]
    async fn restart_does_not_guess_between_ambiguous_pending_rename_matches() {
        let root = TempRoot::new();
        for folder in ["one", "two"] {
            std::fs::create_dir(root.path().join(folder)).unwrap();
            std::fs::write(root.path().join(format!("{folder}/note.md")), "same bytes").unwrap();
        }
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;
        let mut state = connected();
        state.base_url = server.uri();
        state.pending_creates.insert(
            "old/note.md".into(),
            PendingCreate {
                object_id: "01890000-0000-7000-8000-00000000e005".into(),
                original_name: "old/note.md".into(),
                hash: hash_sha256("same bytes"),
                size_bytes: 10,
            },
        );

        let (summary, next) = push(&state, root.path(), &no_progress, &no_pre_write)
            .await
            .unwrap();

        server.verify().await;
        assert_eq!(summary.uploaded, 0);
        assert_eq!(summary.failures.len(), 1);
        assert_eq!(summary.failures[0].kind, FailureKind::Upload);
        assert_eq!(next.pending_creates.len(), 1);
        assert!(next.object_map.is_empty());
    }

    #[test]
    fn rename_detection_does_not_claim_a_pending_create_file() {
        let root = TempRoot::new();
        std::fs::create_dir(root.path().join("dir-b")).unwrap();
        std::fs::write(root.path().join("dir-b/note.md"), "same bytes").unwrap();
        let files = local_files(root.path()).unwrap();
        let mut state = connected();
        state.pending_creates.insert(
            "dir-b/note.md".into(),
            PendingCreate {
                object_id: "01890000-0000-7000-8000-00000000e009".into(),
                original_name: "dir-b/note.md".into(),
                hash: hash_sha256("same bytes"),
                size_bytes: 10,
            },
        );
        let missing: Vec<(String, ObjectState)> = vec![(
            "dir-a/note.md".into(),
            ObjectState {
                object_id: "older-object".into(),
                version: 1,
                blob_key: "older-blob".into(),
                hash: Some(hash_sha256("same bytes")),
                mtime_ms: None,
                size_bytes: Some(10),
            },
        )];
        state
            .object_map
            .insert(missing[0].0.clone(), missing[0].1.clone());
        let mut summary = SyncSummary::default();

        let (claimed, renamed) =
            detect_local_renames(&mut state, root.path(), &files, &missing, &mut summary).unwrap();

        assert!(claimed.is_empty());
        assert!(renamed.is_empty());
        assert!(summary.renamed.is_empty());
        assert_eq!(state.object_map["dir-a/note.md"].object_id, "older-object");
        assert!(!state.object_map.contains_key("dir-b/note.md"));
    }

    #[tokio::test]
    async fn restart_deletes_a_committed_pending_create_removed_locally() {
        let root = TempRoot::new();
        let object_id = "01890000-0000-7000-8000-00000000e006";
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path(format!(
                "/api/collections/collection/objects/{object_id}"
            )))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "object": {
                    "id": object_id,
                    "version": 1,
                    "change_seq": 1,
                    "blob_key": "created-blob"
                }
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("DELETE"))
            .and(path(format!(
                "/api/collections/collection/objects/{object_id}"
            )))
            .and(query_param("version", "1"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "object": {
                    "id": object_id,
                    "version": 2,
                    "change_seq": 2,
                    "deleted": true
                },
                "collectionVersion": 2
            })))
            .expect(1)
            .mount(&server)
            .await;
        let mut state = connected();
        state.base_url = server.uri();
        state.pending_creates.insert(
            "deleted.md".into(),
            PendingCreate {
                object_id: object_id.into(),
                original_name: "deleted.md".into(),
                hash: hash_sha256("deleted locally"),
                size_bytes: 15,
            },
        );

        let (summary, settled) = push(&state, root.path(), &no_progress, &no_pre_write)
            .await
            .unwrap();

        assert_eq!(summary.deleted, 1);
        assert!(settled.pending_creates.is_empty());
        assert!(settled.object_map.is_empty());
    }

    #[tokio::test]
    async fn tombstone_recreate_persists_its_new_identity_before_create() {
        let root = TempRoot::new();
        std::fs::write(root.path().join("note.md"), "edited").unwrap();
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path(
                "/api/collections/collection/blob-objects/original-object",
            ))
            .and(query_param("version", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "object": {
                    "id": "original-object",
                    "version": 2,
                    "change_seq": 2,
                    "deleted": true,
                    "blob_key": "old-blob"
                },
                "collectionVersion": 2
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/collections/collection/blob-objects"))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "object": {
                    "id": "should-not-commit",
                    "version": 1,
                    "change_seq": 3,
                    "blob_key": "new-blob"
                },
                "collectionVersion": 3
            })))
            .expect(0)
            .mount(&server)
            .await;
        let file = local_files(root.path()).unwrap().remove(0);
        let mut state = connected();
        state.base_url = server.uri();
        state.object_map.insert(
            "note.md".into(),
            ObjectState {
                object_id: "original-object".into(),
                version: 1,
                blob_key: "old-blob".into(),
                hash: Some(hash_sha256("before")),
                mtime_ms: Some(file.mtime - 1),
                size_bytes: Some(6),
            },
        );
        let saves = Arc::new(AtomicUsize::new(0));
        let observed_saves = Arc::clone(&saves);
        let fail_recreate_checkpoint = move |_: &Path, _: &ConnectedState| {
            let call = observed_saves.fetch_add(1, Ordering::Relaxed) + 1;
            if call == 2 {
                Err("disk full".into())
            } else {
                Ok(())
            }
        };

        let result = push_with_checkpoint(
            &state,
            root.path(),
            &no_progress,
            &no_pre_write,
            &fail_recreate_checkpoint,
        )
        .await;
        let (summary, next) = match result {
            Ok(result) => result,
            Err(_) => panic!("checkpoint failure should remain a reported item failure"),
        };

        server.verify().await;
        assert_eq!(summary.uploaded, 0);
        assert_eq!(summary.failures.len(), 1);
        assert_eq!(summary.failures[0].kind, FailureKind::Checkpoint);
        assert_eq!(next.pending_creates.len(), 1);
        assert_eq!(next.pending_creates["note.md"].original_name, "note.md");
    }

    #[tokio::test]
    async fn failed_tombstone_replay_successor_stops_before_pull() {
        let root = TempRoot::new();
        std::fs::write(root.path().join("note.md"), "newer local bytes").unwrap();
        let replayed_id = "01890000-0000-7000-8000-00000000e008";
        let server = MockServer::start().await;
        Mock::given(method("PUT"))
            .and(path(
                "/api/collections/collection/blob-objects/original-object",
            ))
            .and(query_param("version", "2"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "object": {
                    "id": "original-object",
                    "version": 2,
                    "change_seq": 2,
                    "deleted": true,
                    "blob_key": "old-blob"
                },
                "collectionVersion": 2
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/collections/collection/blob-objects"))
            .and(header("idempotency-key", replayed_id))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "object": {
                    "id": replayed_id,
                    "version": 1,
                    "change_seq": 3,
                    "blob_key": "replayed-blob"
                },
                "collectionVersion": 3,
                "replayed": true
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path(format!(
                "/api/collections/collection/blob-objects/{replayed_id}"
            )))
            .and(query_param("version", "2"))
            .respond_with(ResponseTemplate::new(503))
            .expect(1)
            .mount(&server)
            .await;
        let file = local_files(root.path()).unwrap().remove(0);
        let mut state = connected();
        state.base_url = server.uri();
        state.object_map.insert(
            "note.md".into(),
            ObjectState {
                object_id: "original-object".into(),
                version: 1,
                blob_key: "old-blob".into(),
                hash: Some(hash_sha256("before")),
                mtime_ms: Some(file.mtime - 1),
                size_bytes: Some(6),
            },
        );
        state.pending_creates.insert(
            "note.md".into(),
            PendingCreate {
                object_id: replayed_id.into(),
                original_name: "note.md".into(),
                hash: hash_sha256("older local bytes"),
                size_bytes: 17,
            },
        );

        let failure = match push_with_checkpoint(
            &state,
            root.path(),
            &no_progress,
            &no_pre_write,
            &checkpoint::save,
        )
        .await
        {
            Err(failure) => failure,
            Ok(_) => panic!("unsafe tombstone replay successor failure must stop the cycle"),
        };

        server.verify().await;
        assert_eq!(
            failure.state.pending_creates["note.md"].object_id,
            replayed_id
        );
        assert_eq!(
            failure.state.object_map["note.md"].object_id,
            "original-object"
        );
    }

    #[tokio::test]
    async fn completed_batch_chunk_is_checkpointed_before_a_later_chunk_finishes() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/collections/collection/blob-objects/batch"))
            .respond_with(batch_write_response)
            .mount(&server)
            .await;
        let root = TempRoot::new();
        for index in 0..102 {
            std::fs::write(root.path().join(format!("note-{index:03}.md")), "body").unwrap();
        }
        let mut state = connected();
        state.base_url = server.uri();
        let push_future = push(&state, root.path(), &no_progress, &no_pre_write);
        tokio::pin!(push_future);

        let durable = tokio::time::timeout(Duration::from_secs(1), async {
            loop {
                tokio::select! {
                    result = &mut push_future => {
                        let _ = result;
                        panic!("push finished before the delayed chunk");
                    }
                    _ = tokio::time::sleep(Duration::from_millis(10)) => {
                        let loaded = checkpoint::load(root.path(), "collection");
                        if loaded.object_map.len() == 100 {
                            return loaded;
                        }
                    }
                }
            }
        })
        .await
        .expect("the completed 100-entry chunk was not checkpointed while the 2-entry chunk remained in flight");

        assert_eq!(durable.object_map.len(), 100);
        assert_eq!(durable.max_version, 100);
        assert_eq!(durable.pull_cursor, 0);
    }

    #[tokio::test]
    async fn completed_stale_upload_leaves_a_newer_local_edit_dirty() {
        let root = TempRoot::new();
        std::fs::write(root.path().join("note.md"), "newer local edit").unwrap();
        let http = Http::new("http://127.0.0.1:1").unwrap();
        let mut state = connected();
        let mut summary = SyncSummary::default();
        let uploaded_hash = hash_sha256("old upload");
        let candidate = UploadCandidate {
            file: LocalFile {
                name: "note.md".into(),
                mtime: 1,
                size: 10,
            },
            target: UploadTarget::Create(PendingCreate {
                object_id: "01890000-0000-7000-8000-00000000c001".into(),
                original_name: "note.md".into(),
                hash: uploaded_hash.clone(),
                size_bytes: 10,
            }),
            content: "old upload".into(),
            hash: uploaded_hash.clone(),
            ciphertext: vec![1, 2, 3],
            local_was_rename: false,
        };
        let write = crate::server::Write {
            object: crate::server::Object {
                id: "object".into(),
                version: 1,
                change_seq: 4,
                deleted: false,
                blob_key: Some("blob".into()),
                size_bytes: Some(3),
                updated_at: "2026-07-29T12:00:00Z".into(),
            },
            collection_version: 4,
        };

        let _ = apply_candidate(
            PushContext {
                http: &http,
                state: &mut state,
                root: root.path(),
                summary: &mut summary,
                pre_write: &no_pre_write,
                save_checkpoint: &checkpoint::save,
            },
            candidate,
            CandidateResult::Created(write),
        )
        .await;

        assert_eq!(
            std::fs::read_to_string(root.path().join("note.md")).unwrap(),
            "newer local edit"
        );
        assert_eq!(summary.uploaded, 1);
        assert_eq!(
            state.object_map["note.md"].hash.as_deref(),
            Some(uploaded_hash.as_str())
        );
        assert!(state.object_map["note.md"].mtime_ms.is_none());
    }

    #[tokio::test]
    async fn edit_during_replay_successor_remains_dirty_for_the_next_push() {
        let root = TempRoot::new();
        std::fs::write(root.path().join("note.md"), "old content").unwrap();
        let file = local_files(root.path()).unwrap().remove(0);
        let server = MockServer::start().await;
        let object_id = "01890000-0000-7000-8000-00000000c002";
        Mock::given(method("PUT"))
            .and(path(format!(
                "/api/collections/collection/blob-objects/{object_id}"
            )))
            .and(query_param("version", "2"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(200))
                    .set_body_json(serde_json::json!({
                        "object": {
                            "id": object_id,
                            "version": 2,
                            "change_seq": 2,
                            "blob_key": "successor-blob",
                            "updated_at": "2026-07-29T12:00:00Z"
                        },
                        "collectionVersion": 2
                    })),
            )
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("PUT"))
            .and(path(format!(
                "/api/collections/collection/blob-objects/{object_id}"
            )))
            .and(query_param("version", "3"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "object": {
                    "id": object_id,
                    "version": 3,
                    "change_seq": 3,
                    "blob_key": "newer-blob",
                    "updated_at": "2026-07-29T12:00:01Z"
                },
                "collectionVersion": 3
            })))
            .expect(1)
            .mount(&server)
            .await;
        let old_hash = hash_sha256("old content");
        let pending = PendingCreate {
            object_id: object_id.into(),
            original_name: "before-rename.md".into(),
            hash: hash_sha256("original create"),
            size_bytes: 15,
        };
        let candidate = UploadCandidate {
            file,
            target: UploadTarget::Create(pending.clone()),
            content: "old content".into(),
            hash: old_hash,
            ciphertext: vec![1, 2, 3],
            local_was_rename: false,
        };
        let replayed = crate::server::Write {
            object: crate::server::Object {
                id: object_id.into(),
                version: 1,
                change_seq: 1,
                deleted: false,
                blob_key: Some("created-blob".into()),
                size_bytes: Some(15),
                updated_at: "2026-07-29T11:59:59Z".into(),
            },
            collection_version: 1,
        };
        let http = Http::new(&server.uri()).unwrap();
        let mut state = connected();
        state.base_url = server.uri();
        state.pending_creates.insert("note.md".into(), pending);
        let mut summary = SyncSummary::default();

        {
            let applied = apply_candidate(
                PushContext {
                    http: &http,
                    state: &mut state,
                    root: root.path(),
                    summary: &mut summary,
                    pre_write: &no_pre_write,
                    save_checkpoint: &checkpoint::save,
                },
                candidate,
                CandidateResult::Replayed(replayed),
            );
            tokio::pin!(applied);
            tokio::time::timeout(Duration::from_secs(1), async {
                loop {
                    tokio::select! {
                        result = &mut applied => panic!("successor finished before the local edit: {result:?}"),
                        _ = tokio::time::sleep(Duration::from_millis(10)) => {
                            if !server.received_requests().await.unwrap().is_empty() {
                                std::fs::write(root.path().join("note.md"), "new content").unwrap();
                                return;
                            }
                        }
                    }
                }
            })
            .await
            .unwrap();
            applied.await.unwrap();
        }

        assert!(state.object_map["note.md"].mtime_ms.is_none());
        assert_eq!(
            std::fs::read_to_string(root.path().join("note.md")).unwrap(),
            "new content"
        );
        let (next_summary, next) = push(&state, root.path(), &no_progress, &no_pre_write)
            .await
            .unwrap();
        assert_eq!(next_summary.uploaded, 1);
        assert_eq!(
            next.object_map["note.md"].hash.as_deref(),
            Some(hash_sha256("new content").as_str())
        );
    }

    #[tokio::test]
    async fn push_skips_an_oversize_flagged_file_without_uploading_or_deleting_it() {
        let root = TempRoot::new();
        std::fs::write(root.path().join("big.md"), "too big for the server").unwrap();
        let file = local_files(root.path()).unwrap().remove(0);
        let mut state = connected();
        state.oversize_skip.insert(file.name.clone(), file.mtime);

        let (summary, next) = push(&state, root.path(), &no_progress, &no_pre_write)
            .await
            .unwrap();

        assert_eq!(summary.uploaded, 0);
        assert_eq!(summary.conflicts, 1);
        assert!(summary.failures.is_empty());
        assert!(root.path().join("big.md").exists());
        assert!(!next.object_map.contains_key(&file.name));
    }

    #[tokio::test]
    async fn push_retries_an_oversize_flagged_file_after_its_mtime_changes() {
        let root = TempRoot::new();
        std::fs::write(root.path().join("big.md"), "shrunk").unwrap();
        let file = local_files(root.path()).unwrap().remove(0);
        let mut state = connected();
        state
            .oversize_skip
            .insert(file.name.clone(), file.mtime - 1);

        let (summary, _) = push(&state, root.path(), &no_progress, &no_pre_write)
            .await
            .unwrap();

        assert_eq!(summary.conflicts, 0);
        assert!(summary
            .failures
            .iter()
            .any(|failure| failure.kind == FailureKind::Upload));
        assert!(root.path().join("big.md").exists());
    }

    #[tokio::test]
    async fn push_preserves_the_pull_cursor() {
        let root = TempRoot::new();
        std::fs::write(root.path().join("note.md"), "synced body").unwrap();
        let file = local_files(root.path()).unwrap().remove(0);
        let mut state = connected();
        state.pull_cursor = 42;
        state.max_version = 99;
        state.object_map.insert(
            file.name.clone(),
            ObjectState {
                object_id: "o1".into(),
                version: 1,
                blob_key: "bk".into(),
                hash: Some(hash_sha256("synced body")),
                mtime_ms: Some(file.mtime),
                size_bytes: Some(file.size),
            },
        );

        let (summary, next) = push(&state, root.path(), &no_progress, &no_pre_write)
            .await
            .unwrap();

        assert!(summary.failures.is_empty());
        assert_eq!(summary.uploaded, 0);
        assert_eq!(next.pull_cursor, 42);
    }
}

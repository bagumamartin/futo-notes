use std::collections::HashSet;
use std::path::Path;

use futo_notes_core::hash::hash_sha256;

use crate::checkpoint::{ConnectedState, ObjectState, PendingCreate};
use crate::server::{Http, Mutation, Write};
use crate::session::connect::collection_error;
use crate::sync::conflict_resolution::resolve_update_conflict;
use crate::sync::encrypted_note::{encrypt, object_state};
use crate::sync::outcome::record_checkpoint_failure;
use crate::sync::upload::{UploadCandidate, UploadTarget};
use crate::sync::vault::{read_content, LocalFile};
use crate::sync::{FailureKind, SaveCheckpoint, SyncErrorKind, SyncFailure, SyncSummary};

use super::PushContext;

pub(in crate::sync) struct Upload<'a> {
    pub(in crate::sync) name: &'a str,
    pub(in crate::sync) content: &'a str,
    pub(in crate::sync) hash: String,
    pub(in crate::sync) size: u64,
    pub(in crate::sync) mtime: i64,
    pub(in crate::sync) reason: &'static str,
}

fn fresh_pending_create(name: &str, hash: String, size_bytes: u64) -> PendingCreate {
    PendingCreate {
        object_id: uuid::Uuid::now_v7().to_string(),
        original_name: name.into(),
        hash,
        size_bytes,
    }
}

fn replace_deleted_identity(state: &mut ConnectedState, name: &str, hash: String, size_bytes: u64) {
    state
        .pending_creates
        .insert(name.into(), fresh_pending_create(name, hash, size_bytes));
}

fn persist_replacement_and_stop(
    root: &Path,
    state: &ConnectedState,
    summary: &mut SyncSummary,
    save_checkpoint: &SaveCheckpoint,
    message: &str,
) -> SyncErrorKind {
    if save_checkpoint(root, state).is_err() {
        record_checkpoint_failure(summary);
    }
    SyncErrorKind::Http(message.into())
}

pub(in crate::sync) async fn create_fresh(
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
            return Ok(None);
        }
    };
    let pending = state
        .pending_creates
        .entry(upload.name.into())
        .or_insert_with(|| fresh_pending_create(upload.name, upload.hash.clone(), upload.size))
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

            if created.replayed && write.object.deleted {
                replace_deleted_identity(state, upload.name, upload.hash.clone(), upload.size);
                return Err(persist_replacement_and_stop(
                    root,
                    state,
                    summary,
                    save_checkpoint,
                    "replayed create resolved to a deleted object; retrying with a fresh identity",
                ));
            }

            summary.uploaded += 1;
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
                    Ok(Mutation::Written(_)) => {
                        replace_deleted_identity(state, upload.name, upload.hash, upload.size);
                        return Err(persist_replacement_and_stop(
                            root,
                            state,
                            summary,
                            save_checkpoint,
                            "replayed create was deleted while applying the local successor",
                        ));
                    }
                    Ok(Mutation::Conflict(_)) => {
                        return Err(SyncErrorKind::Http(
                            "replayed create could not safely apply the newer local bytes".into(),
                        ));
                    }
                    Err(error) => return Err(collection_error(error)),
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
            Ok(None)
        }
        Err(error) => {
            summary.failures.push(SyncFailure {
                filename: upload.name.into(),
                kind: FailureKind::Upload,
                status_code: error.status,
            });
            Ok(None)
        }
    }
}

pub(super) async fn recover_pending_creates(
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

pub(super) async fn apply_replayed_create(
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
        replace_deleted_identity(
            context.state,
            &candidate.file.name,
            candidate.hash.clone(),
            candidate.file.size,
        );
        return Err(persist_replacement_and_stop(
            context.root,
            context.state,
            context.summary,
            context.save_checkpoint,
            "replayed create resolved to a deleted object; retrying with a fresh identity",
        ));
    }

    if pending.original_name == candidate.file.name && pending.hash == candidate.hash {
        context.state.pending_creates.remove(&candidate.file.name);
        context.summary.uploaded += 1;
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
            replace_deleted_identity(
                context.state,
                &candidate.file.name,
                candidate.hash.clone(),
                candidate.file.size,
            );
            Err(persist_replacement_and_stop(
                context.root,
                context.state,
                context.summary,
                context.save_checkpoint,
                "replayed create was deleted while applying the local successor",
            ))
        }
        Ok(Mutation::Written(updated)) => {
            context.state.max_version = context.state.max_version.max(updated.collection_version);
            context.summary.uploaded += 1;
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

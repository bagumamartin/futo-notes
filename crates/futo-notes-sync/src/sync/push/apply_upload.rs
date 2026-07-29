use std::collections::HashSet;
use std::path::Path;

use futo_notes_core::hash::hash_sha256;

use crate::checkpoint::ConnectedState;
use crate::server::{BatchMutation, Conflict, Http, Mutation, Write};
use crate::sync::conflict_resolution::resolve_update_conflict;
use crate::sync::encrypted_note::object_state;
use crate::sync::outcome::record_checkpoint_failure;
use crate::sync::upload::{UploadCandidate, UploadDispatch, UploadDispatcher, UploadTarget};
use crate::sync::vault::{read_content, LocalFile};
use crate::sync::vault_fs;
use crate::sync::{
    FailureKind, PreWrite, Progress, SaveCheckpoint, SyncErrorKind, SyncFailure, SyncProgress,
    SyncSummary,
};

use super::create_identity::{apply_replayed_create, create_fresh, Upload};
use super::local_changes::prepare_upload;
use super::PushContext;

pub(super) enum CandidateResult {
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

fn keep_newer_local_edit_dirty(
    context: &mut PushContext<'_>,
    candidate: &UploadCandidate,
    result: CandidateResult,
) {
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
        CandidateResult::Conflict(_) => context.summary.failures.push(SyncFailure {
            filename: candidate.file.name.clone(),
            kind: FailureKind::Upload,
            status_code: Some(409),
        }),
        CandidateResult::TooLarge => context.summary.conflicts += 1,
        CandidateResult::Failed(status_code) => {
            context.summary.failures.push(SyncFailure {
                filename: candidate.file.name.clone(),
                kind: FailureKind::Upload,
                status_code,
            });
        }
    }
}

pub(super) async fn apply_candidate(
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
                    reason: "remote_object_was_deleted",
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
            context.state.max_version = context.state.max_version.max(write.collection_version);
            context.state.oversize_skip.remove(&candidate.file.name);
            context.summary.uploaded += 1;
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
            None
        }
        CandidateResult::Failed(status_code) => {
            context.summary.failures.push(SyncFailure {
                filename: candidate.file.name.clone(),
                kind: FailureKind::Upload,
                status_code,
            });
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

pub(super) struct UploadApplyContext<'a> {
    pub(super) http: &'a Http,
    pub(super) state: &'a mut ConnectedState,
    pub(super) root: &'a Path,
    pub(super) summary: &'a mut SyncSummary,
    pub(super) pre_write: &'a PreWrite,
    pub(super) progress: &'a Progress,
    pub(super) progress_total: usize,
    pub(super) completed: usize,
    pub(super) save_checkpoint: &'a SaveCheckpoint,
}

impl UploadApplyContext<'_> {
    pub(super) async fn apply(
        &mut self,
        dispatches: Vec<UploadDispatch>,
    ) -> Result<(), SyncErrorKind> {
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

    pub(super) fn checkpoint_chunk(&mut self) {
        checkpoint_completed_chunk(self.root, self.state, self.summary, self.save_checkpoint);
    }
}

pub(super) struct UploadFiles<'a> {
    pub(super) http: &'a Http,
    pub(super) state: &'a mut ConnectedState,
    pub(super) root: &'a Path,
    pub(super) files: &'a [LocalFile],
    pub(super) blocked_pending: &'a HashSet<String>,
    pub(super) renamed_files: &'a HashSet<String>,
    pub(super) summary: &'a mut SyncSummary,
    pub(super) pre_write: &'a PreWrite,
    pub(super) progress: &'a Progress,
    pub(super) progress_total: usize,
    pub(super) save_checkpoint: &'a SaveCheckpoint,
}

pub(super) async fn upload_local_files(input: UploadFiles<'_>) -> Result<(), SyncErrorKind> {
    let UploadFiles {
        http,
        state,
        root,
        files,
        blocked_pending,
        renamed_files,
        summary,
        pre_write,
        progress,
        progress_total,
        save_checkpoint,
    } = input;
    let mut dispatcher = UploadDispatcher::new(http, &state.collection_id);
    let mut apply_context = UploadApplyContext {
        http,
        state,
        root,
        summary,
        pre_write,
        progress,
        progress_total,
        completed: 0,
        save_checkpoint,
    };

    for file in files {
        if blocked_pending.contains(&file.name) {
            continue;
        }
        if dispatcher.is_at_capacity() {
            let ready = dispatcher
                .next_completed()
                .await
                .expect("capacity implies an active upload task");
            apply_context.apply(ready).await?;
            apply_context.checkpoint_chunk();
        }
        let Some(candidate) = prepare_upload(
            PushContext {
                http,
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
            apply_context.apply(ready).await?;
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
                apply_context.apply(ready).await?;
                apply_context.checkpoint_chunk();
            }
        }
    }
    while let Some(ready) = dispatcher.next_completed().await {
        apply_context.apply(ready).await?;
        apply_context.checkpoint_chunk();
    }
    Ok(())
}

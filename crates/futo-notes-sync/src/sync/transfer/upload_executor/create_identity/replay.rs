use crate::checkpoint::ObjectState;
use crate::server::Write;
use crate::sync::conflict_resolution::resolve_update_conflict;
use crate::sync::encrypted_note::object_state;
use crate::sync::transfer::http_transport::dispatch_one_upload;
use crate::sync::transfer::{CandidateResult, UploadCandidate, UploadTarget};
use crate::sync::SyncErrorKind;

use super::{fatal_upload_error, persist_replacement_and_stop, replace_deleted_identity};
use crate::sync::push::PushContext;

pub(in crate::sync::transfer) async fn apply_replayed_create(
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

    apply_local_successor(context, candidate, pending, write).await
}

async fn apply_local_successor(
    context: &mut PushContext<'_>,
    candidate: &UploadCandidate,
    pending: &crate::checkpoint::PendingCreate,
    write: Write,
) -> Result<Option<(String, ObjectState)>, SyncErrorKind> {
    let mut baseline = object_state(&write, pending.hash.clone(), pending.size_bytes);
    baseline.mtime_ms = None;
    context.state.pending_creates.remove(&candidate.file.name);

    let mut successor = candidate.clone();
    successor.target = UploadTarget::Update(baseline.clone());
    let (_, result) =
        dispatch_one_upload(context.http, &context.state.collection_id, successor).await;
    match result {
        CandidateResult::Updated(updated) if updated.object.deleted => {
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
        CandidateResult::Updated(updated) => {
            context.state.max_version = context.state.max_version.max(updated.collection_version);
            context.summary.uploaded += 1;
            Ok(Some((
                candidate.file.name.clone(),
                object_state(&updated, candidate.hash.clone(), candidate.file.size),
            )))
        }
        CandidateResult::Conflict(conflict) => {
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
                    restore_pending_create(context, candidate, pending);
                    Err(SyncErrorKind::Http(
                        "replayed create could not safely apply the newer local bytes".into(),
                    ))
                }
                Err(error) => {
                    restore_pending_create(context, candidate, pending);
                    Err(error)
                }
            }
        }
        CandidateResult::Failed(status_code) => {
            restore_pending_create(context, candidate, pending);
            Err(fatal_upload_error(status_code, "replayed create successor"))
        }
        CandidateResult::TooLarge => {
            restore_pending_create(context, candidate, pending);
            Err(fatal_upload_error(Some(413), "replayed create successor"))
        }
        CandidateResult::Created(_) | CandidateResult::Replayed(_) => {
            restore_pending_create(context, candidate, pending);
            Err(SyncErrorKind::Http(
                "replayed create successor returned an incompatible result".into(),
            ))
        }
    }
}

fn restore_pending_create(
    context: &mut PushContext<'_>,
    candidate: &UploadCandidate,
    pending: &crate::checkpoint::PendingCreate,
) {
    context
        .state
        .pending_creates
        .insert(candidate.file.name.clone(), pending.clone());
}

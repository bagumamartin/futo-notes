use crate::checkpoint::ObjectState;
use crate::sync::encrypted_note::{encrypt, object_state};
use crate::sync::push::PushContext;
use crate::sync::transfer::http_transport::dispatch_one_upload;
use crate::sync::transfer::{CandidateResult, UploadCandidate, UploadTarget};
use crate::sync::{FailureKind, SyncErrorKind, SyncFailure};

use super::{
    fatal_upload_error, fresh_pending_create, persist_replacement_and_stop,
    replace_deleted_identity, Upload,
};

pub(in crate::sync) async fn create_fresh(
    context: &mut PushContext<'_>,
    upload: Upload<'_>,
) -> Result<Option<ObjectState>, SyncErrorKind> {
    let ciphertext = match encrypt(&context.state.vault_key, upload.name, upload.content) {
        Ok(ciphertext) => ciphertext,
        Err(_) => {
            context.summary.failures.push(SyncFailure {
                filename: upload.name.into(),
                kind: FailureKind::Upload,
                status_code: None,
            });
            return Ok(None);
        }
    };
    let pending = context
        .state
        .pending_creates
        .entry(upload.name.into())
        .or_insert_with(|| fresh_pending_create(upload.name, upload.hash.clone(), upload.size))
        .clone();
    (context.save_checkpoint)(context.root, context.state).map_err(SyncErrorKind::Io)?;

    let candidate = upload.into_candidate(UploadTarget::Create(pending.clone()), ciphertext);
    let (candidate, result) =
        dispatch_one_upload(context.http, &context.state.collection_id, candidate).await;
    let (write, replayed) = match result {
        CandidateResult::Created(write) => (write, false),
        CandidateResult::Replayed(write) => (write, true),
        CandidateResult::TooLarge => {
            context.state.pending_creates.remove(&candidate.file.name);
            context
                .state
                .oversize_skip
                .insert(candidate.file.name, candidate.file.mtime);
            context.summary.conflicts += 1;
            return Ok(None);
        }
        CandidateResult::Failed(status_code) => {
            context.summary.failures.push(SyncFailure {
                filename: candidate.file.name,
                kind: FailureKind::Upload,
                status_code,
            });
            return Ok(None);
        }
        CandidateResult::Conflict(_) | CandidateResult::Updated(_) => {
            context.summary.failures.push(SyncFailure {
                filename: candidate.file.name,
                kind: FailureKind::Upload,
                status_code: None,
            });
            return Ok(None);
        }
    };

    context.state.max_version = context.state.max_version.max(write.collection_version);
    context.state.oversize_skip.remove(&candidate.file.name);

    if replayed && write.object.deleted {
        replace_deleted_identity(
            context.state,
            &candidate.file.name,
            candidate.hash,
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

    context.summary.uploaded += 1;
    if replayed && (pending.original_name != candidate.file.name || pending.hash != candidate.hash)
    {
        return apply_replayed_successor(context, candidate, pending, write).await;
    }

    context.state.pending_creates.remove(&candidate.file.name);
    if replayed {
        Ok(Some(ObjectState {
            object_id: write.object.id,
            version: 0,
            blob_key: String::new(),
            hash: Some(pending.hash),
            mtime_ms: None,
            size_bytes: Some(pending.size_bytes),
        }))
    } else {
        Ok(Some(object_state(
            &write,
            candidate.hash,
            candidate.file.size,
        )))
    }
}

async fn apply_replayed_successor(
    context: &mut PushContext<'_>,
    mut candidate: UploadCandidate,
    pending: crate::checkpoint::PendingCreate,
    write: crate::server::Write,
) -> Result<Option<ObjectState>, SyncErrorKind> {
    candidate.target = UploadTarget::Update(object_state(&write, pending.hash, pending.size_bytes));
    let (candidate, result) =
        dispatch_one_upload(context.http, &context.state.collection_id, candidate).await;
    match result {
        CandidateResult::Updated(updated) if !updated.object.deleted => {
            context.state.pending_creates.remove(&candidate.file.name);
            context.state.max_version = context.state.max_version.max(updated.collection_version);
            Ok(Some(object_state(
                &updated,
                candidate.hash,
                candidate.file.size,
            )))
        }
        CandidateResult::Updated(_) => {
            replace_deleted_identity(
                context.state,
                &candidate.file.name,
                candidate.hash,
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
        CandidateResult::Failed(status_code) => {
            Err(fatal_upload_error(status_code, "replayed create successor"))
        }
        CandidateResult::TooLarge => {
            Err(fatal_upload_error(Some(413), "replayed create successor"))
        }
        CandidateResult::Conflict(_)
        | CandidateResult::Created(_)
        | CandidateResult::Replayed(_) => Err(SyncErrorKind::Http(
            "replayed create could not safely apply the newer local bytes".into(),
        )),
    }
}

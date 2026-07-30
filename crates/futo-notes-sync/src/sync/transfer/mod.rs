use std::collections::HashSet;
use std::path::Path;

use crate::checkpoint::{ObjectState, PendingCreate};
use crate::server::{Conflict, Object, Write};

use super::encrypted_note::RemoteNote;
use super::outcome::combine;
use super::vault::LocalFile;
use super::{
    pull, push, CycleFailure, PreWrite, Progress, SaveCheckpoint, SyncFailure, SyncSummary,
};

pub(super) mod download_executor;
pub(super) mod http_transport;
pub(super) mod upload_executor;

#[derive(Clone)]
pub(super) enum UploadTarget {
    Create(PendingCreate),
    Update(ObjectState),
}

#[derive(Clone)]
pub(super) struct UploadCandidate {
    pub(super) file: LocalFile,
    pub(super) target: UploadTarget,
    pub(super) content: String,
    pub(super) hash: String,
    pub(super) ciphertext: Vec<u8>,
    pub(super) local_was_rename: bool,
}

pub(super) enum CandidateResult {
    Created(Write),
    Replayed(Write),
    Updated(Write),
    Conflict(Conflict),
    TooLarge,
    Failed(Option<u16>),
}

pub(super) type CompletedUpload = (UploadCandidate, CandidateResult);
pub(super) type DownloadedObject = (Object, Result<RemoteNote, SyncFailure>);

pub(super) async fn execute_cycle(
    state: &crate::checkpoint::ConnectedState,
    root: &Path,
    progress: &Progress,
    pre_write: &PreWrite,
    save_checkpoint: &SaveCheckpoint,
) -> Result<(SyncSummary, crate::checkpoint::ConnectedState), CycleFailure> {
    let (bootstrap, ready) = if needs_bootstrap(state) {
        pull::pull_with_checkpoint(state, root, 0, progress, pre_write, save_checkpoint)
            .await
            .map_err(|kind| CycleFailure {
                kind,
                state: state.clone(),
            })?
    } else {
        (SyncSummary::default(), state.clone())
    };
    let pull_since = ready.pull_cursor;
    let (pushed, after_push) =
        push::push_with_checkpoint(&ready, root, progress, pre_write, save_checkpoint).await?;
    let protected_paths = dirty_mapped_paths(&after_push, root);
    let (pulled, after_pull) = pull::pull_with_checkpoint_protected(
        &after_push,
        root,
        pull_since,
        progress,
        pre_write,
        save_checkpoint,
        &protected_paths,
    )
    .await
    .map_err(|kind| CycleFailure {
        kind,
        state: after_push,
    })?;
    Ok((combine(bootstrap, combine(pushed, pulled)), after_pull))
}

fn dirty_mapped_paths(state: &crate::checkpoint::ConnectedState, root: &Path) -> HashSet<String> {
    state
        .object_map
        .iter()
        .filter_map(|(name, entry)| {
            let expected = entry.hash.as_deref()?;
            let current = super::vault::content_hash(root, name);
            (current.as_deref() != Some(expected)).then(|| name.clone())
        })
        .collect()
}

pub(in crate::sync) fn needs_bootstrap(state: &crate::checkpoint::ConnectedState) -> bool {
    state.object_map.is_empty() && state.pending_creates.is_empty() && state.max_version == 0
}

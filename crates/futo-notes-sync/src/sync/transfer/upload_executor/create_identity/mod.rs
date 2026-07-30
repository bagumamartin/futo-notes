use std::path::Path;

use crate::checkpoint::{ConnectedState, PendingCreate};
use crate::sync::outcome::record_checkpoint_failure;
use crate::sync::transfer::{UploadCandidate, UploadTarget};
use crate::sync::vault::LocalFile;
use crate::sync::{SaveCheckpoint, SyncErrorKind, SyncSummary};

mod fresh;
mod replay;
mod restart;

pub(in crate::sync) use fresh::create_fresh;
pub(super) use replay::apply_replayed_create;
pub(in crate::sync) use restart::recover_pending_creates;

pub(in crate::sync) struct Upload<'a> {
    pub(in crate::sync) name: &'a str,
    pub(in crate::sync) content: &'a str,
    pub(in crate::sync) hash: String,
    pub(in crate::sync) size: u64,
    pub(in crate::sync) mtime: i64,
    pub(in crate::sync) reason: &'static str,
}

impl Upload<'_> {
    fn into_candidate(self, target: UploadTarget, ciphertext: Vec<u8>) -> UploadCandidate {
        UploadCandidate {
            file: LocalFile {
                name: self.name.into(),
                mtime: self.mtime,
                size: self.size,
            },
            target,
            content: self.content.into(),
            hash: self.hash,
            ciphertext,
            local_was_rename: false,
        }
    }
}

fn fatal_upload_error(status: Option<u16>, action: &str) -> SyncErrorKind {
    let message = status
        .map(|status| format!("upload follow-up failed during {action} (HTTP {status})"))
        .unwrap_or_else(|| format!("upload follow-up failed during {action}"));
    match status {
        Some(401) => SyncErrorKind::Auth(message),
        Some(404) => SyncErrorKind::CollectionGone(message),
        _ => SyncErrorKind::Http(message),
    }
}

fn fresh_pending_create(name: &str, hash: String, size_bytes: u64) -> PendingCreate {
    PendingCreate {
        mutation_id: uuid::Uuid::now_v7().to_string(),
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

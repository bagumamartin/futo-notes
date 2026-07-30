use std::path::Path;

use crate::checkpoint::{self, ConnectedState};

mod chunking;
mod collision_resolution;
mod conflict_resolution;
mod encrypted_note;
mod object_map;
mod outcome;
mod pull;
mod push;
#[cfg(test)]
mod test_support;
mod tombstones;
mod transfer;
mod transfer_retry;
mod vault;
mod vault_fs;

#[cfg(test)]
use outcome::combine;
pub(super) use outcome::SyncPhase;
pub(crate) use outcome::{decision, ReconcileDecision};
pub use outcome::{
    ConnectInfo, FailureKind, PreWrite, Progress, RenamePair, SyncErrorKind, SyncFailure,
    SyncProgress, SyncSummary,
};
pub(crate) use pull::pull;
pub(crate) use push::push;
#[cfg(test)]
use transfer::needs_bootstrap;

use crate::journal::{elapsed_ms, PhaseTimings, SyncRunJournal};

pub(crate) type SaveCheckpoint = dyn Fn(&Path, &ConnectedState) -> Result<(), String> + Send + Sync;

pub(crate) struct CycleFailure {
    pub(crate) kind: SyncErrorKind,
    pub(crate) state: ConnectedState,
}

pub(crate) async fn cycle(
    state: &ConnectedState,
    root: &Path,
    progress: &Progress,
    pre_write: &PreWrite,
    run_journal: &SyncRunJournal,
) -> Result<(SyncSummary, ConnectedState), SyncErrorKind> {
    cycle_with_checkpoint(
        state,
        root,
        progress,
        pre_write,
        &checkpoint::save,
        run_journal,
    )
    .await
    .map_err(|failure| failure.kind)
}

/// The visible push-first sequence: an optional bootstrap pull, then the push,
/// then the pull from the cursor captured *before* the push. The journal wraps
/// this without participating in it — every measurement is taken around a call
/// whose arguments and ordering are unchanged.
pub(crate) async fn cycle_with_checkpoint(
    state: &ConnectedState,
    root: &Path,
    progress: &Progress,
    pre_write: &PreWrite,
    save_checkpoint: &SaveCheckpoint,
    run_journal: &SyncRunJournal,
) -> Result<(SyncSummary, ConnectedState), CycleFailure> {
    let _ = run_journal;
    transfer::execute_cycle(state, root, progress, pre_write, save_checkpoint).await
}

#[cfg(test)]
mod behavior_tests;
#[cfg(test)]
mod failure_boundary_tests;

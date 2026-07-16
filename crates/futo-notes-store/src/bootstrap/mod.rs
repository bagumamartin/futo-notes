use std::fs;
use std::path::Path;

use crate::committed::{CommitResult, Committed};
use crate::contract::{BeforeWrite, BootstrapResult, WELCOME_NOTE, WELCOME_NOTE_ID};
use crate::notes::persistence;
use crate::vault_projection;

pub(crate) mod recovered_notes;
pub(crate) mod text_migration;

pub(crate) fn bootstrap(
    root: &Path,
    before_write: &dyn BeforeWrite,
) -> CommitResult<BootstrapResult> {
    fs::create_dir_all(root).map_err(io_error)?;
    let recovery = recovered_notes::recover(root);
    let migration = text_migration::migrate(root, before_write)?;
    let mut changes = recovery.changes;
    changes.extend(migration.changes);
    let mut warnings = recovery.warnings;
    warnings.extend(migration.result.warnings);

    let seeded = if vault_projection::note_paths(root).is_empty() {
        match persistence::install_new(root, WELCOME_NOTE_ID, WELCOME_NOTE, None, None) {
            Ok(committed) => {
                changes.extend(committed.changes);
                1
            }
            Err(error) => {
                changes.extend(error.changes);
                warnings.push(format!("welcome note: {}", error.message));
                0
            }
        }
    } else {
        0
    };
    Ok(Committed::new(
        BootstrapResult {
            snapshot: vault_projection::snapshot(root),
            seeded,
            migrated: migration.result.migrated,
            warnings,
        },
        changes,
    ))
}

fn io_error(error: std::io::Error) -> String {
    error.to_string()
}

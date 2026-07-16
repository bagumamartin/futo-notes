use std::collections::HashMap;
use std::path::Path;

use futo_notes_model::{make_id, split_id};

use crate::backlinks;
use crate::committed::{CommitFailure, CommitResult, Committed};
use crate::contract::{BeforeWrite, FileChange, MutationResult};
use crate::notes::{persistence, relocate};
use crate::{move_transaction, paths};

pub(crate) fn save(
    root: &Path,
    before_write: &dyn BeforeWrite,
    original_id: Option<&str>,
    wanted_id: &str,
    body: &str,
    modified_ms: Option<i64>,
) -> CommitResult<MutationResult> {
    match original_id {
        None => {
            let (folder, title) = split_id(wanted_id);
            persistence::create(root, &make_id(&folder, &title), body, modified_ms, None)
        }
        Some(original) if original == wanted_id => {
            persistence::write(root, before_write, original, body, modified_ms)
        }
        Some(original) => {
            save_and_relocate(root, before_write, original, wanted_id, body, modified_ms)
        }
    }
}

fn save_and_relocate(
    root: &Path,
    before_write: &dyn BeforeWrite,
    original_id: &str,
    wanted_id: &str,
    body: &str,
    modified_ms: Option<i64>,
) -> CommitResult<MutationResult> {
    let source = paths::note_path(root, original_id)?;
    if !source.is_file() {
        return Err("source note does not exist".to_owned().into());
    }
    let final_id = paths::unique_note_id(root, wanted_id, Some(original_id))?;
    let mappings = vec![(original_id.to_owned(), final_id)];
    let overrides = HashMap::from([(original_id.to_owned(), body.to_owned())]);
    let relinks = backlinks::plan(root, &mappings, &overrides);
    let body_change = FileChange::Changed(paths::note_filename(original_id));
    let mut planned = vec![body_change.clone()];
    planned.extend(relocate::rename_changes(&mappings));
    planned.extend(backlinks::planned_changes(&relinks));
    before_write.before_write(&planned);

    let body_commit = persistence::write_without_callback(root, original_id, body, modified_ms)?;
    if let Err(error) = move_transaction::move_files(root, &mappings) {
        return Err(CommitFailure::new(error, body_commit.changes));
    }
    let applied = backlinks::apply(root, relinks);
    let mut changes = body_commit.changes;
    changes.extend(applied.changes.clone());
    changes.extend(relocate::rename_changes(&mappings));
    let mutation = backlinks::complete_mutation(root, mappings, applied);
    Ok(Committed::new(mutation, changes))
}

use std::path::Path;

use crate::committed::{CommitResult, Committed};
use crate::contract::{BeforeWrite, FileChange, MutationResult};
use crate::{move_transaction, paths};

pub(crate) fn delete_with<F>(
    root: &Path,
    before_write: &dyn BeforeWrite,
    id: &str,
    remove: F,
) -> CommitResult<MutationResult>
where
    F: FnOnce(&Path) -> Result<(), String>,
{
    let path = paths::note_path(root, id)?;
    if !path.exists() {
        return Ok(Committed::unchanged(MutationResult::default()));
    }
    let change = FileChange::Removed(paths::note_filename(id));
    before_write.before_write(std::slice::from_ref(&change));
    remove(&path)?;
    move_transaction::prune_empty_parents(root, &path);
    Ok(Committed::new(
        MutationResult {
            removed: vec![id.to_owned()],
            ..MutationResult::default()
        },
        vec![change],
    ))
}

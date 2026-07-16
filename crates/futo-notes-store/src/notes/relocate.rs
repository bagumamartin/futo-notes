use std::collections::HashMap;
use std::path::Path;

use futo_notes_model::{sanitize_folder_path, split_id};

use crate::backlinks;
use crate::committed::{CommitResult, Committed};
use crate::contract::{BeforeWrite, FileChange, MutationResult};
use crate::{move_transaction, paths, vault_projection};

pub(crate) fn rename(
    root: &Path,
    before_write: &dyn BeforeWrite,
    old_id: &str,
    wanted_id: &str,
) -> CommitResult<MutationResult> {
    if old_id == wanted_id {
        let upserted = vault_projection::metadata(root, old_id)
            .into_iter()
            .collect();
        return Ok(Committed::unchanged(MutationResult {
            upserted,
            ..MutationResult::default()
        }));
    }
    let source = paths::note_path(root, old_id)?;
    if !source.is_file() {
        return Err("source note does not exist".to_owned().into());
    }
    let final_id = paths::unique_note_id(root, wanted_id, Some(old_id))?;
    commit_mappings(
        root,
        before_write,
        vec![(old_id.to_owned(), final_id)],
        HashMap::new(),
        Vec::new(),
    )
}

pub(crate) fn move_note(
    root: &Path,
    before_write: &dyn BeforeWrite,
    id: &str,
    folder: &str,
) -> CommitResult<MutationResult> {
    let (_, title) = split_id(id);
    let folder = sanitize_folder_path(folder);
    let wanted = if folder.is_empty() {
        title
    } else {
        format!("{folder}/{title}")
    };
    rename(root, before_write, id, &wanted)
}

pub(crate) fn commit_mappings(
    root: &Path,
    before_write: &dyn BeforeWrite,
    mappings: Vec<(String, String)>,
    body_overrides: HashMap<String, String>,
    mut additional_changes: Vec<FileChange>,
) -> CommitResult<MutationResult> {
    let relinks = backlinks::plan(root, &mappings, &body_overrides);
    let mut planned = rename_changes(&mappings);
    planned.extend(backlinks::planned_changes(&relinks));
    planned.append(&mut additional_changes);
    before_write.before_write(&planned);

    move_transaction::move_files(root, &mappings)?;
    let applied = backlinks::apply(root, relinks);
    let mut committed_changes = applied.changes.clone();
    committed_changes.extend(rename_changes(&mappings));
    let mutation = backlinks::complete_mutation(root, mappings, applied);
    Ok(Committed::new(mutation, committed_changes))
}

pub(crate) fn rename_changes(mappings: &[(String, String)]) -> Vec<FileChange> {
    mappings
        .iter()
        .map(|(from, to)| FileChange::Renamed {
            from: paths::note_filename(from),
            to: paths::note_filename(to),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use crate::contract::NoopBeforeWrite;
    use crate::notes::persistence;
    use crate::test_support::TestRoot;

    use super::*;

    #[test]
    fn rename_never_overwrites_a_cross_platform_collision() {
        let root = TestRoot::new("relocate");
        persistence::write(root.path(), &NoopBeforeWrite, "note", "mine", None).unwrap();
        if persistence::write(root.path(), &NoopBeforeWrite, "Note", "other", None).is_err() {
            assert_eq!(persistence::read(root.path(), "note"), "mine");
            return;
        }

        let mutation = rename(root.path(), &NoopBeforeWrite, "note", "Note")
            .unwrap()
            .result;
        let final_id = mutation.final_id().unwrap();

        assert_ne!(final_id, "Note");
        assert_eq!(persistence::read(root.path(), "Note"), "other");
        assert_eq!(persistence::read(root.path(), final_id), "mine");
    }
}

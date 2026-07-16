use std::collections::HashSet;
use std::path::Path;

use futo_notes_model::sanitize_folder_path;

use crate::backlinks;
use crate::committed::{CommitResult, Committed};
use crate::contract::{BeforeWrite, MutationResult};
use crate::notes::relocate;
use crate::{move_transaction, paths, vault_projection};

struct FolderDeletePlan {
    target: std::path::PathBuf,
    mappings: Vec<(String, String)>,
}

pub(crate) fn delete_with<F>(
    root: &Path,
    before_write: &dyn BeforeWrite,
    folder: &str,
    remove_tree: F,
) -> CommitResult<MutationResult>
where
    F: FnOnce(&Path) -> Result<(), String>,
{
    let Some(plan) = plan_folder_delete(root, folder)? else {
        return Ok(Committed::unchanged(MutationResult::default()));
    };
    let relinks = backlinks::plan(root, &plan.mappings, &Default::default());
    let mut planned = relocate::rename_changes(&plan.mappings);
    planned.extend(backlinks::planned_changes(&relinks));
    before_write.before_write(&planned);

    move_transaction::move_files(root, &plan.mappings)?;
    let applied = backlinks::apply(root, relinks);
    let mut changes = applied.changes.clone();
    changes.extend(relocate::rename_changes(&plan.mappings));
    let mut mutation = backlinks::complete_mutation(root, plan.mappings, applied);
    if let Err(error) = remove_tree(&plan.target) {
        mutation
            .warnings
            .push(format!("notes moved, but folder cleanup failed: {error}"));
    }
    Ok(Committed::new(mutation, changes))
}

fn plan_folder_delete(root: &Path, folder: &str) -> Result<Option<FolderDeletePlan>, String> {
    paths::folder_path(root, folder)?;
    let folder = sanitize_folder_path(folder);
    let target = paths::folder_path(root, &folder)?;
    if !target.exists() {
        return Ok(None);
    }
    let parent = folder
        .rsplit_once('/')
        .map(|(parent, _)| parent)
        .unwrap_or("");
    let mappings = move_up_mappings(root, &folder, parent);
    Ok(Some(FolderDeletePlan { target, mappings }))
}

fn move_up_mappings(root: &Path, folder: &str, parent: &str) -> Vec<(String, String)> {
    let prefix = format!("{folder}/");
    let all_ids = vault_projection::note_paths(root)
        .into_iter()
        .map(|(id, _)| id)
        .collect::<Vec<_>>();
    let source_ids = all_ids
        .iter()
        .filter(|id| id.starts_with(&prefix))
        .cloned()
        .collect::<Vec<_>>();
    let mut occupied = all_ids
        .into_iter()
        .filter(|id| !source_ids.contains(id))
        .collect::<HashSet<_>>();
    let mut mappings = Vec::with_capacity(source_ids.len());
    for old in source_ids {
        let tail = &old[prefix.len()..];
        let wanted = if parent.is_empty() {
            tail.to_owned()
        } else {
            format!("{parent}/{tail}")
        };
        let destination = paths::unique_against(&wanted, &occupied);
        occupied.insert(destination.clone());
        mappings.push((old, destination));
    }
    mappings
}

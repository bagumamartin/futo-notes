use std::fs;
use std::path::Path;

use futo_notes_core::files::{collides_but_differs, rename_through_temp};
use futo_notes_model::sanitize_folder_path;

use crate::backlinks;
use crate::committed::{CommitResult, Committed};
use crate::contract::{BeforeWrite, MutationResult};
use crate::notes::relocate;
use crate::{paths, vault_projection};

struct FolderRenamePlan {
    from: String,
    to: String,
    source: std::path::PathBuf,
    destination: std::path::PathBuf,
    mappings: Vec<(String, String)>,
}

pub(crate) fn rename(
    root: &Path,
    before_write: &dyn BeforeWrite,
    from: &str,
    to: &str,
) -> CommitResult<MutationResult> {
    let plan = plan_folder_rename(root, from, to)?;
    let relinks = backlinks::plan(root, &plan.mappings, &Default::default());
    let mut planned = relocate::rename_changes(&plan.mappings);
    planned.extend(backlinks::planned_changes(&relinks));
    before_write.before_write(&planned);

    rename_folder(&plan)?;
    let applied = backlinks::apply(root, relinks);
    let mut changes = applied.changes.clone();
    changes.extend(relocate::rename_changes(&plan.mappings));
    let mut mutation = backlinks::complete_mutation(root, plan.mappings, applied);
    if plan.source.exists() {
        mutation
            .warnings
            .push(format!("old folder remains at {}", plan.source.display()));
    }
    Ok(Committed::new(mutation, changes))
}

fn plan_folder_rename(root: &Path, from: &str, to: &str) -> Result<FolderRenamePlan, String> {
    paths::folder_path(root, from)?;
    paths::folder_path(root, to)?;
    let from = sanitize_folder_path(from);
    let to = sanitize_folder_path(to);
    let source = paths::folder_path(root, &from)?;
    let destination = paths::folder_path(root, &to)?;
    if !source.is_dir() {
        return Err("source folder does not exist".to_owned());
    }
    if destination.exists() && !same_physical(&source, &destination) {
        return Err("target folder already exists".to_owned());
    }

    let prefix = format!("{from}/");
    let mappings = vault_projection::note_paths(root)
        .into_iter()
        .filter_map(|(id, _)| {
            id.strip_prefix(&prefix)
                .map(|tail| (id.clone(), format!("{to}/{tail}")))
        })
        .collect::<Vec<_>>();
    Ok(FolderRenamePlan {
        from,
        to,
        source,
        destination,
        mappings,
    })
}

fn rename_folder(plan: &FolderRenamePlan) -> Result<(), String> {
    if let Some(parent) = plan.destination.parent() {
        fs::create_dir_all(parent).map_err(io_error)?;
    }
    if collides_but_differs(&plan.from, &plan.to) {
        rename_through_temp(&plan.source, &plan.destination)?;
    } else {
        fs::rename(&plan.source, &plan.destination).map_err(io_error)?;
    }
    Ok(())
}

fn same_physical(left: &Path, right: &Path) -> bool {
    fs::canonicalize(left)
        .ok()
        .zip(fs::canonicalize(right).ok())
        .map(|(left, right)| left == right)
        .unwrap_or(false)
}

fn io_error(error: std::io::Error) -> String {
    error.to_string()
}

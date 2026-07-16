use std::collections::{HashMap, HashSet};
use std::path::Path;

use futo_notes_core::files::write_atomic_text;
use futo_notes_model::rewrite_wikilinks;

use crate::contract::{FileChange, MutationResult, NoteRename};
use crate::{paths, vault_projection};

pub(crate) struct RelinkPlan {
    bodies: HashMap<String, String>,
}

pub(crate) struct AppliedRelinks {
    pub(crate) touched: HashSet<String>,
    pub(crate) warnings: Vec<String>,
    pub(crate) changes: Vec<FileChange>,
}

pub(crate) fn plan(
    root: &Path,
    mappings: &[(String, String)],
    body_overrides: &HashMap<String, String>,
) -> RelinkPlan {
    if mappings.is_empty() && body_overrides.is_empty() {
        return RelinkPlan {
            bodies: HashMap::new(),
        };
    }
    let original = vault_projection::bodies(root);
    let mut bodies = original.clone();
    for (id, content) in body_overrides {
        bodies.insert(id.clone(), content.clone());
    }
    let mut ids = original.keys().cloned().collect::<Vec<_>>();
    for (old, new) in mappings {
        for body in bodies.values_mut() {
            if !body.contains("[[") {
                continue;
            }
            let (rewritten, count) = rewrite_wikilinks(body, old, new, &ids);
            if count > 0 {
                *body = rewritten;
            }
        }
        if let Some(position) = ids.iter().position(|id| id == old) {
            ids[position] = new.clone();
        }
    }
    let final_ids = mappings.iter().cloned().collect::<HashMap<_, _>>();
    let bodies = bodies
        .into_iter()
        .filter_map(|(old_id, body)| {
            (original.get(&old_id) != Some(&body)).then(|| {
                let id = final_ids.get(&old_id).cloned().unwrap_or(old_id);
                (id, body)
            })
        })
        .collect();
    RelinkPlan { bodies }
}

pub(crate) fn planned_changes(plan: &RelinkPlan) -> Vec<FileChange> {
    plan.bodies
        .keys()
        .map(|id| FileChange::Changed(paths::note_filename(id)))
        .collect()
}

pub(crate) fn apply(root: &Path, plan: RelinkPlan) -> AppliedRelinks {
    let mut touched = HashSet::new();
    let mut warnings = Vec::new();
    let mut changes = Vec::new();
    for (id, content) in plan.bodies {
        match paths::note_path(root, &id).and_then(|path| write_atomic_text(&path, &content)) {
            Ok(()) => {
                touched.insert(id.clone());
                changes.push(FileChange::Changed(paths::note_filename(&id)));
            }
            Err(error) => warnings.push(format!("backlink rewrite for {id}: {error}")),
        }
    }
    AppliedRelinks {
        touched,
        warnings,
        changes,
    }
}

pub(crate) fn complete_mutation(
    root: &Path,
    mappings: Vec<(String, String)>,
    applied: AppliedRelinks,
) -> MutationResult {
    let mut touched = applied.touched;
    for (_, to) in &mappings {
        touched.insert(to.clone());
    }
    let mut upserted = touched
        .into_iter()
        .filter_map(|id| vault_projection::metadata(root, &id))
        .collect::<Vec<_>>();
    upserted.sort_by(|left, right| left.id.cmp(&right.id));
    MutationResult {
        upserted,
        removed: mappings.iter().map(|(from, _)| from.clone()).collect(),
        renamed: mappings
            .into_iter()
            .map(|(from, to)| NoteRename { from, to })
            .collect(),
        warnings: applied.warnings,
    }
}

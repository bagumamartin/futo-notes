use std::fs;
use std::path::Path;

use futo_notes_core::files::{
    collision_key, create_new_atomic, set_file_mtime_ms, write_atomic_text,
};

use crate::committed::{CommitFailure, CommitResult, Committed};
use crate::contract::{BeforeWrite, FileChange, MutationResult, NoteMetadata};
use crate::{paths, vault_projection};

pub(crate) type InstallWindowHook<'a> = Option<&'a (dyn Fn(&str) + Send + Sync)>;

pub(crate) fn read(root: &Path, id: &str) -> String {
    paths::note_path(root, id)
        .ok()
        .and_then(|path| fs::read_to_string(path).ok())
        .unwrap_or_default()
}

pub(crate) fn exists(root: &Path, id: &str) -> bool {
    paths::note_path(root, id)
        .map(|path| path.is_file())
        .unwrap_or(false)
}

pub(crate) fn create(
    root: &Path,
    wanted: &str,
    content: &str,
    modified_ms: Option<i64>,
    install_window_hook: InstallWindowHook<'_>,
) -> CommitResult<MutationResult> {
    install_new(root, wanted, content, modified_ms, install_window_hook).map(|committed| {
        Committed::new(
            MutationResult {
                upserted: vec![committed.result],
                ..MutationResult::default()
            },
            committed.changes,
        )
    })
}

pub(crate) fn write(
    root: &Path,
    before_write: &dyn BeforeWrite,
    id: &str,
    content: &str,
    modified_ms: Option<i64>,
) -> CommitResult<MutationResult> {
    let change = FileChange::Changed(paths::note_filename(id));
    validate_write(root, id)?;
    before_write.before_write(std::slice::from_ref(&change));
    write_without_callback(root, id, content, modified_ms).map(|committed| {
        Committed::new(
            MutationResult {
                upserted: vec![committed.result],
                ..MutationResult::default()
            },
            committed.changes,
        )
    })
}

pub(crate) fn write_without_callback(
    root: &Path,
    id: &str,
    content: &str,
    modified_ms: Option<i64>,
) -> CommitResult<NoteMetadata> {
    validate_write(root, id)?;
    let path = paths::note_path(root, id)?;
    let change = FileChange::Changed(paths::note_filename(id));
    write_atomic_text(&path, content)?;
    if let Some(modified_ms) = modified_ms.filter(|value| *value >= 0) {
        if let Err(error) = set_file_mtime_ms(&path, modified_ms) {
            return Err(CommitFailure::new(error, vec![change]));
        }
    }
    match vault_projection::metadata(root, id) {
        Some(metadata) => Ok(Committed::new(metadata, vec![change])),
        None => Err(CommitFailure::new(
            "note metadata unavailable after write".to_owned(),
            vec![change],
        )),
    }
}

pub(crate) fn install_new(
    root: &Path,
    wanted: &str,
    content: &str,
    modified_ms: Option<i64>,
    install_window_hook: InstallWindowHook<'_>,
) -> CommitResult<NoteMetadata> {
    for _ in 0..1000 {
        let id = paths::unique_note_id(root, wanted, None)?;
        let path = paths::note_path(root, &id)?;
        if let Some(hook) = install_window_hook {
            hook(&id);
        }
        if !create_new_atomic(&path, content.as_bytes())? {
            continue;
        }
        let change = FileChange::Changed(paths::note_filename(&id));
        if let Some(modified_ms) = modified_ms.filter(|value| *value >= 0) {
            if let Err(error) = set_file_mtime_ms(&path, modified_ms) {
                return Err(CommitFailure::new(error, vec![change]));
            }
        }
        return match vault_projection::metadata(root, &id) {
            Some(metadata) => Ok(Committed::new(metadata, vec![change])),
            None => Err(CommitFailure::new(
                "note metadata unavailable after create".to_owned(),
                vec![change],
            )),
        };
    }
    Err(
        "could not allocate a free note id after repeated collisions"
            .to_owned()
            .into(),
    )
}

fn validate_write(root: &Path, id: &str) -> Result<(), String> {
    if let Some((existing, _)) = vault_projection::note_paths(root)
        .into_iter()
        .find(|(existing, _)| existing != id && collision_key(existing) == collision_key(id))
    {
        return Err(format!(
            "note id collides with existing cross-platform path: {existing}"
        ));
    }
    paths::note_path(root, id)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::{Arc, Mutex};

    use crate::local_note_store::LocalNoteStore;
    use crate::test_support::{RecordingBeforeWrite, TestRoot};

    use super::*;

    fn plant_once(root: &Path, content: &'static str) -> impl Fn(&str) + Send + Sync {
        let root = root.to_owned();
        let planted = Mutex::new(false);
        move |id: &str| {
            let mut planted = planted.lock().unwrap();
            if !*planted {
                fs::write(root.join(format!("{id}.md")), content).unwrap();
                *planted = true;
            }
        }
    }

    #[test]
    fn create_retries_without_clobbering_a_concurrent_writer() {
        let root = TestRoot::new("persistence-create-race");
        let hook = plant_once(root.path(), "peer");

        let mutation = create(root.path(), "Note", "mine", None, Some(&hook))
            .unwrap()
            .result;
        let final_id = mutation.final_id().unwrap();

        assert_ne!(final_id, "Note");
        assert_eq!(read(root.path(), "Note"), "peer");
        assert_eq!(read(root.path(), final_id), "mine");
    }

    #[test]
    fn public_create_never_invokes_before_write() {
        let root = TestRoot::new("persistence-create-callback");
        let observer = Arc::new(RecordingBeforeWrite::default());
        let store = LocalNoteStore::with_before_write(root.path().to_owned(), observer.clone());

        store.create("", "Note", "mine").unwrap();

        assert!(observer.changes().is_empty());
    }
}

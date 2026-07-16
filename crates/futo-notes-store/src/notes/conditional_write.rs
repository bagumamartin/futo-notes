use std::fs;
use std::path::Path;

use futo_notes_core::files::create_new_atomic;

use crate::committed::{CommitResult, Committed};
use crate::contract::{
    BeforeWrite, ConditionalWriteResult, CreateOutcome, FileChange, FlushOutcome,
};
use crate::notes::persistence;
use crate::paths;

pub(crate) fn write_if_unchanged(
    root: &Path,
    before_write: &dyn BeforeWrite,
    id: &str,
    expected: &str,
    content: &str,
) -> CommitResult<ConditionalWriteResult> {
    let path = paths::note_path(root, id)?;
    match fs::read_to_string(&path) {
        Ok(current) if current == expected => {
            persistence::write(root, before_write, id, content, None).map(|committed| {
                Committed::new(
                    ConditionalWriteResult {
                        outcome: FlushOutcome::Wrote,
                        mutation: Some(committed.result),
                    },
                    committed.changes,
                )
            })
        }
        Ok(_) => Ok(Committed::unchanged(ConditionalWriteResult {
            outcome: FlushOutcome::SkippedChanged,
            mutation: None,
        })),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(Committed::unchanged(ConditionalWriteResult {
                outcome: FlushOutcome::SkippedMissing,
                mutation: None,
            }))
        }
        Err(error) => Err(error.to_string().into()),
    }
}

pub(crate) fn create_if_absent(
    root: &Path,
    before_write: &dyn BeforeWrite,
    id: &str,
    content: &str,
) -> CommitResult<CreateOutcome> {
    let path = paths::note_path(root, id)?;
    let change = FileChange::Changed(paths::note_filename(id));
    before_write.before_write(std::slice::from_ref(&change));
    if create_new_atomic(&path, content.as_bytes())? {
        Ok(Committed::new(CreateOutcome::Created, vec![change]))
    } else {
        Ok(Committed::unchanged(CreateOutcome::Existed))
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::contract::{CreateOutcome, NoopBeforeWrite};
    use crate::test_support::TestRoot;

    use super::*;

    #[test]
    fn create_if_absent_creates_complete_content_when_missing() {
        let root = TestRoot::new("conditional-create");

        let result = create_if_absent(root.path(), &NoopBeforeWrite, "Gone", "draft")
            .unwrap()
            .result;

        assert_eq!(result, CreateOutcome::Created);
        assert_eq!(persistence::read(root.path(), "Gone"), "draft");
    }

    #[test]
    fn create_if_absent_preserves_an_existing_writer() {
        let root = TestRoot::new("conditional-existing");
        fs::write(root.path().join("Note.md"), "peer").unwrap();

        let result = create_if_absent(root.path(), &NoopBeforeWrite, "Note", "mine")
            .unwrap()
            .result;

        assert_eq!(result, CreateOutcome::Existed);
        assert_eq!(persistence::read(root.path(), "Note"), "peer");
    }

    #[test]
    fn create_if_absent_rejects_traversal() {
        let root = TestRoot::new("conditional-traversal");

        assert!(create_if_absent(root.path(), &NoopBeforeWrite, "../escape", "x").is_err());
        assert!(!root.path().parent().unwrap().join("escape.md").exists());
    }

    #[test]
    fn create_if_absent_leaves_no_partial_or_temporary_file() {
        let root = TestRoot::new("conditional-atomic");

        create_if_absent(root.path(), &NoopBeforeWrite, "Note", "complete").unwrap();
        create_if_absent(root.path(), &NoopBeforeWrite, "Note", "second").unwrap();

        assert_eq!(persistence::read(root.path(), "Note"), "complete");
        assert!(!fs::read_dir(root.path())
            .unwrap()
            .filter_map(Result::ok)
            .any(|entry| entry.file_name().to_string_lossy().starts_with(".sf-tmp-")));
    }
}

use std::fs;
use std::path::Path;

use crate::contract::{BeforeWrite, FileChange};
use crate::{paths, vault_projection};

pub(crate) fn reset(root: &Path, before_write: &dyn BeforeWrite) -> Result<(), String> {
    fs::create_dir_all(root).map_err(io_error)?;
    let removals = vault_projection::note_paths(root)
        .into_iter()
        .map(|(id, _)| FileChange::Removed(paths::note_filename(&id)))
        .collect::<Vec<_>>();
    before_write.before_write(&removals);
    for entry in fs::read_dir(root).map_err(io_error)? {
        let path = entry.map_err(io_error)?.path();
        if path.is_dir() {
            fs::remove_dir_all(path).map_err(io_error)?;
        } else {
            fs::remove_file(path).map_err(io_error)?;
        }
    }
    Ok(())
}

fn io_error(error: std::io::Error) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    use crate::test_support::{RecordingBeforeWrite, TestRoot};

    use super::*;

    #[test]
    fn callback_reports_markdown_only_while_reset_deletes_every_entry() {
        let root = TestRoot::new("reset");
        fs::create_dir_all(root.path().join("Folder")).unwrap();
        fs::write(root.path().join("Folder/Note.md"), "body").unwrap();
        fs::write(root.path().join("image.png"), [1, 2, 3]).unwrap();
        fs::write(root.path().join(".app-state"), "state").unwrap();
        let observer = RecordingBeforeWrite::default();

        reset(root.path(), &observer).unwrap();

        assert_eq!(
            observer.into_changes(),
            [vec![FileChange::Removed("Folder/Note.md".to_owned())]]
        );
        assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    }
}

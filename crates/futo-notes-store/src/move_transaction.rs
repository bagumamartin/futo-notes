use std::fs;
use std::path::{Path, PathBuf};

use futo_notes_core::files::{collides_but_differs, rename_through_temp};

use crate::paths;

pub(crate) fn move_files(root: &Path, mappings: &[(String, String)]) -> Result<(), String> {
    let mut completed: Vec<(PathBuf, PathBuf)> = Vec::new();
    for (from, to) in mappings {
        let source = paths::note_path(root, from)?;
        let destination = paths::note_path(root, to)?;
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(io_error)?;
        }
        let result = if collides_but_differs(from, to) {
            rename_through_temp(&source, &destination)
        } else {
            move_no_replace(&source, &destination)
        };
        if let Err(error) = result {
            for (original, moved) in completed.into_iter().rev() {
                let _ = fs::rename(moved, original);
            }
            return Err(error);
        }
        completed.push((source, destination));
    }
    for (source, _) in &completed {
        prune_empty_parents(root, source);
    }
    Ok(())
}

pub(crate) fn prune_empty_parents(root: &Path, note_path: &Path) {
    let Some(mut directory) = note_path.parent().map(Path::to_owned) else {
        return;
    };
    while directory != root && directory.starts_with(root) {
        let is_empty = fs::read_dir(&directory)
            .ok()
            .and_then(|mut entries| entries.next())
            .is_none();
        if !is_empty || fs::remove_dir(&directory).is_err() {
            return;
        }
        let Some(parent) = directory.parent() else {
            return;
        };
        directory = parent.to_owned();
    }
}

fn move_no_replace(source: &Path, destination: &Path) -> Result<(), String> {
    match fs::hard_link(source, destination) {
        Ok(()) => match fs::remove_file(source) {
            Ok(()) => Ok(()),
            Err(error) => {
                let _ = fs::remove_file(destination);
                Err(io_error(error))
            }
        },
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => Err(format!(
            "rename destination {} appeared under a concurrent writer",
            destination.display()
        )),
        Err(error) => Err(io_error(error)),
    }
}

fn io_error(error: std::io::Error) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use crate::test_support::TestRoot;

    use super::*;

    #[cfg(unix)]
    #[test]
    fn failed_source_removal_undoes_the_destination_link() {
        use std::os::unix::fs::PermissionsExt;

        let root = TestRoot::new("move");
        let source_dir = root.path().join("Src");
        fs::create_dir_all(&source_dir).unwrap();
        fs::write(source_dir.join("note.md"), "content").unwrap();
        let original = fs::metadata(&source_dir).unwrap().permissions();
        fs::set_permissions(&source_dir, fs::Permissions::from_mode(0o555)).unwrap();
        let dac_enforced = fs::write(source_dir.join(".probe"), b"x").is_err();
        if !dac_enforced {
            let _ = fs::remove_file(source_dir.join(".probe"));
            fs::set_permissions(&source_dir, original).unwrap();
            return;
        }

        let result = move_files(
            root.path(),
            &[("Src/note".to_owned(), "Dst/note".to_owned())],
        );

        fs::set_permissions(&source_dir, original).unwrap();
        assert!(result.is_err());
        assert_eq!(
            fs::read_to_string(source_dir.join("note.md")).unwrap(),
            "content"
        );
        assert!(!root.path().join("Dst/note.md").exists());
    }
}

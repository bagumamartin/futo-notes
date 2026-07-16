use std::fs;
use std::path::Path;

use futo_notes_core::files::{note_id_from_filename, recover_parked_backups, RecoveredBackup};
use futo_notes_model::{make_id, split_id};

use crate::committed::{CommitResult, Committed};
use crate::contract::FileChange;
use crate::notes::persistence::{self, InstallWindowHook};
use crate::{paths, vault_projection};

pub(crate) struct RecoveryResult {
    pub(crate) warnings: Vec<String>,
    pub(crate) changes: Vec<FileChange>,
}

pub(crate) fn recover(root: &Path) -> RecoveryResult {
    let mut warnings = Vec::new();
    let mut changes = Vec::new();
    for recovered in recover_parked_backups(root) {
        match park(root, &recovered, None) {
            Ok(committed) => changes.extend(committed.changes),
            Err(error) => warnings.push(format!(
                "recovered note {}: {}",
                recovered.leaf, error.message
            )),
        }
    }
    RecoveryResult { warnings, changes }
}

pub(crate) fn park(
    root: &Path,
    recovered: &RecoveredBackup,
    install_window_hook: InstallWindowHook<'_>,
) -> CommitResult<()> {
    let folder = recovered
        .backup
        .parent()
        .and_then(|parent| parent.strip_prefix(root).ok())
        .map(|relative| relative.to_string_lossy().replace('\\', "/"))
        .unwrap_or_default();
    let title = note_id_from_filename(&recovered.leaf).unwrap_or_else(|| recovered.leaf.clone());
    let stem = format!("{title} (recovered)");
    let wanted = make_id(&folder, &stem);
    let backup_content = fs::read_to_string(&recovered.backup).map_err(io_error)?;
    let already_parked = vault_projection::note_paths(root)
        .into_iter()
        .any(|(id, _)| {
            let (id_folder, id_title) = split_id(&id);
            id_folder == folder
                && paths::is_unique_variant(&stem, &id_title)
                && persistence::read(root, &id) == backup_content
        });
    if already_parked {
        fs::remove_file(&recovered.backup).map_err(io_error)?;
        let _ = fs::remove_file(&recovered.sidecar);
        return Ok(Committed::unchanged(()));
    }

    for _ in 0..1000 {
        let id = paths::unique_note_id(root, &wanted, None)?;
        let path = paths::note_path(root, &id)?;
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(io_error)?;
        }
        if let Some(hook) = install_window_hook {
            hook(&id);
        }
        match fs::hard_link(&recovered.backup, &path) {
            Ok(()) => {
                if let Err(error) = fs::remove_file(&recovered.backup) {
                    let _ = fs::remove_file(&path);
                    return Err(io_error(error).into());
                }
                let _ = fs::remove_file(&recovered.sidecar);
                return Ok(Committed::new(
                    (),
                    vec![FileChange::Changed(paths::note_filename(&id))],
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(io_error(error).into()),
        }
    }
    Err(
        "could not allocate a recovered note id after repeated collisions"
            .to_owned()
            .into(),
    )
}

fn io_error(error: std::io::Error) -> String {
    error.to_string()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::Mutex;

    use futo_notes_core::files::recover_parked_backups;

    use crate::notes::persistence;
    use crate::test_support::TestRoot;
    use crate::vault_projection;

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

    fn write_backup(root: &Path, leaf: &str, live: &str, backup: &str) {
        fs::write(root.join(leaf), live).unwrap();
        fs::write(root.join(".sf-bak-1-1-1"), backup).unwrap();
        fs::write(root.join(".sf-bak-1-1-1.path"), leaf).unwrap();
    }

    #[test]
    fn divergent_backup_becomes_visible_and_cannot_resurrect_the_canonical_note() {
        let root = TestRoot::new("recovery-divergent");
        write_backup(root.path(), "Welcome.md", "installed", "old");

        recover(root.path());

        assert_eq!(persistence::read(root.path(), "Welcome"), "installed");
        assert_eq!(persistence::read(root.path(), "Welcome (recovered)"), "old");
        fs::remove_file(root.path().join("Welcome.md")).unwrap();
        recover(root.path());
        assert!(!root.path().join("Welcome.md").exists());
    }

    #[test]
    fn recovered_note_retries_around_a_concurrent_writer() {
        let root = TestRoot::new("recovery-race");
        write_backup(root.path(), "Welcome.md", "live", "stranded");
        let recovered = recover_parked_backups(root.path()).pop().unwrap();
        let hook = plant_once(root.path(), "peer");

        park(root.path(), &recovered, Some(&hook)).unwrap();

        assert_eq!(
            persistence::read(root.path(), "Welcome (recovered)"),
            "peer"
        );
        assert_eq!(
            persistence::read(root.path(), "Welcome (recovered)-2"),
            "stranded"
        );
    }

    #[test]
    fn interrupted_repark_finishes_cleanup_without_duplication() {
        let root = TestRoot::new("recovery-interrupted");
        write_backup(root.path(), "Welcome.md", "live", "old");
        fs::write(root.path().join("Welcome (recovered).md"), "old").unwrap();

        recover(root.path());

        let recovered = vault_projection::snapshot(root.path())
            .notes
            .into_iter()
            .filter(|note| note.id.contains("recovered"))
            .collect::<Vec<_>>();
        assert_eq!(recovered.len(), 1);
        assert!(!root.path().join(".sf-bak-1-1-1").exists());
        assert!(!root.path().join(".sf-bak-1-1-1.path").exists());
    }

    #[test]
    fn idempotency_guard_ignores_similarly_prefixed_user_notes() {
        let root = TestRoot::new("recovery-prefix");
        write_backup(root.path(), "Welcome.md", "live", "stranded");
        fs::write(root.path().join("Welcome (recovered) draft.md"), "stranded").unwrap();

        recover(root.path());

        assert_eq!(
            persistence::read(root.path(), "Welcome (recovered)"),
            "stranded"
        );
        assert_eq!(
            persistence::read(root.path(), "Welcome (recovered) draft"),
            "stranded"
        );
    }

    #[cfg(unix)]
    #[test]
    fn failed_cleanup_retains_the_sidecar_and_surfaces_a_warning() {
        use std::os::unix::fs::PermissionsExt;

        let root = TestRoot::new("recovery-cleanup");
        write_backup(root.path(), "Welcome.md", "live", "stranded");
        fs::write(root.path().join("Welcome (recovered).md"), "stranded").unwrap();
        let original = fs::metadata(root.path()).unwrap().permissions();
        fs::set_permissions(root.path(), fs::Permissions::from_mode(0o555)).unwrap();
        let dac_enforced = fs::write(root.path().join(".probe"), b"x").is_err();
        if !dac_enforced {
            let _ = fs::remove_file(root.path().join(".probe"));
            fs::set_permissions(root.path(), original).unwrap();
            return;
        }

        let result = recover(root.path());

        fs::set_permissions(root.path(), original).unwrap();
        assert!(root.path().join(".sf-bak-1-1-1.path").exists());
        assert!(result
            .warnings
            .iter()
            .any(|warning| warning.contains("recovered note")));
    }

    #[test]
    fn recovered_note_stays_in_its_subfolder() {
        let root = TestRoot::new("recovery-subfolder");
        let subfolder = root.path().join("Projects");
        fs::create_dir_all(&subfolder).unwrap();
        write_backup(&subfolder, "Notes.md", "live", "stranded");

        recover(root.path());

        let recovered = vault_projection::snapshot(root.path())
            .notes
            .into_iter()
            .find(|note| note.id.contains("recovered"))
            .unwrap();
        assert_eq!(recovered.folder, "Projects");
        assert_eq!(persistence::read(root.path(), &recovered.id), "stranded");
    }
}

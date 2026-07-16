use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use futo_notes_store::{
    BeforeWrite, CreateOutcome, FileChange, FlushOutcome, LocalNoteStore, MutationResult,
    SearchStatus, WELCOME_NOTE_ID,
};

struct TestRoot(PathBuf);

impl TestRoot {
    fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "futo-store-public-contract-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn store(root: &TestRoot) -> LocalNoteStore {
    LocalNoteStore::new(root.0.clone())
}

fn final_id(mutation: &MutationResult) -> &str {
    mutation.final_id().expect("mutation has a final id")
}

#[test]
fn bootstrap_seeds_only_an_empty_vault() {
    let root = TestRoot::new("seed");
    let store = store(&root);

    let first = store.bootstrap().unwrap();
    assert_eq!(first.seeded, 1);
    assert_eq!(first.snapshot.notes.len(), 1);
    assert_eq!(first.snapshot.notes[0].id, WELCOME_NOTE_ID);

    let second = store.bootstrap().unwrap();
    assert_eq!(second.seeded, 0);
    assert_eq!(second.snapshot.notes.len(), 1);
}

#[test]
fn bootstrap_migrates_text_before_snapshot_and_only_once() {
    let root = TestRoot::new("migration");
    fs::write(root.path().join("note.txt"), "legacy").unwrap();
    fs::write(root.path().join("note.md"), "markdown").unwrap();
    let store = store(&root);

    let first = store.bootstrap().unwrap();
    assert_eq!(first.migrated, 1);
    assert_eq!(first.seeded, 0);
    assert_eq!(store.read("note"), "markdown");
    assert_eq!(store.read("note (imported)"), "legacy");
    assert!(first
        .snapshot
        .notes
        .iter()
        .any(|note| note.id == "note (imported)"));
    assert!(root.path().join(".txt-migration-done").is_file());

    fs::write(root.path().join("late.txt"), "left alone").unwrap();
    assert_eq!(store.bootstrap().unwrap().migrated, 0);
    assert!(root.path().join("late.txt").is_file());
}

#[test]
fn snapshot_and_inventory_project_the_visible_markdown_vault() {
    let root = TestRoot::new("projection");
    let store = store(&root);
    store
        .write("Specs/Roadmap", "#project\nbody", Some(20))
        .unwrap();
    store.write("Older", "old", Some(10)).unwrap();
    fs::create_dir_all(root.path().join("Empty/Nested")).unwrap();
    fs::write(root.path().join("foreign.txt"), "not a note").unwrap();
    fs::write(root.path().join(".hidden.md"), "hidden").unwrap();

    assert_eq!(store.root(), root.path());
    assert!(store.exists("Specs/Roadmap"));
    assert!(!store.exists("missing"));
    assert_eq!(store.read("Specs/Roadmap"), "#project\nbody");
    assert_eq!(store.read("missing"), "");

    let snapshot = store.snapshot();
    assert_eq!(
        snapshot
            .notes
            .iter()
            .map(|note| note.id.as_str())
            .collect::<Vec<_>>(),
        ["Specs/Roadmap", "Older"]
    );
    let roadmap = &snapshot.notes[0];
    assert_eq!(roadmap.title, "Roadmap");
    assert_eq!(roadmap.folder, "Specs");
    assert_eq!(roadmap.tags, ["project"]);
    assert_eq!(snapshot.folders, ["Empty", "Empty/Nested", "Specs"]);

    let inventory = store.inventory();
    assert_eq!(
        inventory
            .iter()
            .map(|file| file.name.as_str())
            .collect::<Vec<_>>(),
        ["Specs/Roadmap.md", "Older.md"]
    );
    assert_eq!(inventory[0].size_bytes, "#project\nbody".len() as u64);
}

#[test]
fn create_write_move_and_delete_return_committed_results() {
    let root = TestRoot::new("note-workflows");
    let store = store(&root);

    let created = store.create("Inbox", "Note", "one").unwrap();
    assert_eq!(final_id(&created), "Inbox/Note");
    assert_eq!(created.upserted[0].id, "Inbox/Note");
    assert!(created.removed.is_empty());

    let collision = store.create("Inbox", "Note", "two").unwrap();
    assert_eq!(final_id(&collision), "Inbox/Note-2");
    assert_eq!(store.read("Inbox/Note"), "one");
    assert_eq!(store.read("Inbox/Note-2"), "two");

    let written = store.write("Inbox/Note", "updated", Some(42)).unwrap();
    assert_eq!(written.upserted[0].id, "Inbox/Note");
    assert_eq!(store.read("Inbox/Note"), "updated");

    let moved = store.move_note("Inbox/Note", "Archive").unwrap();
    assert_eq!(final_id(&moved), "Archive/Note");
    assert_eq!(moved.removed, ["Inbox/Note"]);
    assert_eq!(moved.renamed[0].from, "Inbox/Note");
    assert_eq!(moved.renamed[0].to, "Archive/Note");

    let removed_by_policy = Arc::new(AtomicBool::new(false));
    let observed = removed_by_policy.clone();
    let deleted = store
        .delete_with("Archive/Note", move |path| {
            observed.store(true, Ordering::Relaxed);
            fs::remove_file(path).map_err(|error| error.to_string())
        })
        .unwrap();
    assert!(removed_by_policy.load(Ordering::Relaxed));
    assert_eq!(deleted.removed, ["Archive/Note"]);
    assert!(!store.exists("Archive/Note"));
    assert!(store.delete("Archive/Note").unwrap().removed.is_empty());
}

#[test]
fn save_creates_or_updates_and_returns_complete_rename_and_backlinks() {
    let root = TestRoot::new("save");
    let store = store(&root);

    let created = store.save(None, "Draft", "body", Some(10)).unwrap();
    assert_eq!(final_id(&created), "Draft");
    assert_eq!(store.read("Draft"), "body");

    let updated = store
        .save(Some("Draft"), "Draft", "self [[Draft]]", Some(20))
        .unwrap();
    assert!(updated.renamed.is_empty());
    store.write("Pointer", "see [[Draft]]", None).unwrap();

    let renamed = store
        .save(Some("Draft"), "Archive/Draft", "self [[Draft]]", Some(30))
        .unwrap();
    assert_eq!(renamed.removed, ["Draft"]);
    assert_eq!(renamed.renamed[0].from, "Draft");
    assert_eq!(renamed.renamed[0].to, "Archive/Draft");
    assert_eq!(store.read("Archive/Draft"), "self [[Archive/Draft]]");
    assert_eq!(store.read("Pointer"), "see [[Archive/Draft]]");
    assert!(!store.exists("Draft"));
    assert!(renamed
        .upserted
        .iter()
        .any(|note| note.id == "Archive/Draft"));
    assert!(renamed.upserted.iter().any(|note| note.id == "Pointer"));
}

#[test]
fn conditional_writes_preserve_missing_and_changed_notes() {
    let root = TestRoot::new("conditional");
    let store = store(&root);

    let missing = store.write_if_unchanged("Missing", "old", "draft").unwrap();
    assert_eq!(missing.outcome, FlushOutcome::SkippedMissing);
    assert!(missing.mutation.is_none());

    store.write("Note", "peer", None).unwrap();
    let changed = store.write_if_unchanged("Note", "stale", "draft").unwrap();
    assert_eq!(changed.outcome, FlushOutcome::SkippedChanged);
    assert!(changed.mutation.is_none());
    assert_eq!(store.read("Note"), "peer");

    let wrote = store.write_if_unchanged("Note", "peer", "draft").unwrap();
    assert_eq!(wrote.outcome, FlushOutcome::Wrote);
    assert_eq!(wrote.mutation.unwrap().upserted[0].id, "Note");
    assert_eq!(store.read("Note"), "draft");

    assert_eq!(
        store.create_if_absent("Gone", "restored").unwrap(),
        CreateOutcome::Created
    );
    assert_eq!(
        store.create_if_absent("Gone", "clobber").unwrap(),
        CreateOutcome::Existed
    );
    assert_eq!(store.read("Gone"), "restored");
}

#[test]
fn folder_rename_and_delete_policies_keep_mutations_complete() {
    let root = TestRoot::new("folder-policies");
    let store = store(&root);
    assert_eq!(store.create_folder("Work/Child").unwrap(), "Work/Child");
    store
        .write("Work/Child/Note", "self [[Note]]", None)
        .unwrap();
    store
        .write("Pointer", "see [[Work/Child/Note]]", None)
        .unwrap();

    let renamed = store.rename_folder("Work", "Archive").unwrap();
    assert_eq!(renamed.renamed[0].from, "Work/Child/Note");
    assert_eq!(renamed.renamed[0].to, "Archive/Child/Note");
    assert_eq!(store.read("Pointer"), "see [[Archive/Child/Note]]");

    let removed_by_policy = Arc::new(AtomicBool::new(false));
    let observed = removed_by_policy.clone();
    let deleted = store
        .delete_folder_with("Archive", move |path| {
            observed.store(true, Ordering::Relaxed);
            fs::remove_dir_all(path).map_err(|error| error.to_string())
        })
        .unwrap();
    assert!(removed_by_policy.load(Ordering::Relaxed));
    assert_eq!(deleted.renamed[0].from, "Archive/Child/Note");
    assert_eq!(deleted.renamed[0].to, "Child/Note");
    assert_eq!(store.read("Pointer"), "see [[Child/Note]]");
    assert!(!root.path().join("Archive").exists());
}

#[test]
fn folder_create_rejects_a_case_insensitive_sibling_duplicate() {
    let root = TestRoot::new("folder-create-duplicate");
    let store = store(&root);

    assert_eq!(store.create_folder("Work").unwrap(), "Work");
    assert_eq!(
        store.create_folder("work").unwrap_err(),
        "folder already exists"
    );
    assert!(root.path().join("Work").is_dir());
    assert_eq!(
        fs::read_dir(root.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect::<Vec<_>>(),
        [std::ffi::OsString::from("Work")]
    );
}

#[test]
fn folder_delete_moves_up_relinks_and_returns_complete_mutation() {
    let root = TestRoot::new("folder-delete");
    let store = store(&root);
    store.write("A/note", "existing", None).unwrap();
    store.write("A/B/note", "moved", None).unwrap();
    store.write("A/B/C/deep", "deep", None).unwrap();
    store.write("Pointer", "[[A/B/note]]", None).unwrap();

    let mutation = store.delete_folder("A/B").unwrap();
    assert_eq!(mutation.renamed.len(), 2);
    assert_eq!(store.read("A/note"), "existing");
    assert_eq!(store.read("A/note-2"), "moved");
    assert_eq!(store.read("A/C/deep"), "deep");
    assert_eq!(store.read("Pointer"), "[[A/note-2]]");
    assert!(!root.path().join("A/B").exists());
    assert_eq!(
        mutation
            .removed
            .iter()
            .map(String::as_str)
            .collect::<Vec<_>>(),
        ["A/B/note", "A/B/C/deep"]
    );
}

#[test]
fn folder_delete_refuses_root_and_traversal() {
    let root = TestRoot::new("folder-safety");
    let store = store(&root);
    store.write("Keep", "body", None).unwrap();

    for unsafe_path in ["", "/", "..", "A/../B", "../outside", "trail/"] {
        assert!(
            store.delete_folder(unsafe_path).is_err(),
            "accepted {unsafe_path:?}"
        );
    }
    assert_eq!(store.read("Keep"), "body");
    assert!(!root.path().parent().unwrap().join("outside").exists());
}

#[derive(Clone)]
struct PreWriteObservation {
    changes: Vec<FileChange>,
    source_exists: bool,
    source_content: String,
    destination_exists: bool,
    pointer_content: String,
}

struct InspectingBeforeWrite {
    root: PathBuf,
    observations: Mutex<Vec<PreWriteObservation>>,
}

impl InspectingBeforeWrite {
    fn clear(&self) {
        self.observations.lock().unwrap().clear();
    }
}

impl BeforeWrite for InspectingBeforeWrite {
    fn before_write(&self, changes: &[FileChange]) {
        self.observations.lock().unwrap().push(PreWriteObservation {
            changes: changes.to_vec(),
            source_exists: self.root.join("Old.md").is_file(),
            source_content: fs::read_to_string(self.root.join("Old.md")).unwrap_or_default(),
            destination_exists: self.root.join("New.md").exists(),
            pointer_content: fs::read_to_string(self.root.join("Pointer.md")).unwrap_or_default(),
        });
    }
}

#[test]
fn rename_reports_its_complete_plan_before_the_first_disk_change() {
    let root = TestRoot::new("before-write");
    let observer = Arc::new(InspectingBeforeWrite {
        root: root.0.clone(),
        observations: Mutex::new(Vec::new()),
    });
    let store = LocalNoteStore::with_before_write(root.0.clone(), observer.clone());
    store.write("Old", "body", None).unwrap();
    store.write("Pointer", "see [[Old]]", None).unwrap();
    observer.clear();

    store.rename("Old", "New").unwrap();

    let observations = observer.observations.lock().unwrap();
    assert_eq!(observations.len(), 1);
    let before = &observations[0];
    assert!(before.changes.contains(&FileChange::Renamed {
        from: "Old.md".into(),
        to: "New.md".into(),
    }));
    assert!(before
        .changes
        .contains(&FileChange::Changed("Pointer.md".into())));
    assert!(
        before.source_exists,
        "source must still exist at callback time"
    );
    assert!(
        !before.destination_exists,
        "destination must not exist at callback time"
    );
    assert_eq!(before.pointer_content, "see [[Old]]");
}

#[test]
fn save_reports_one_complete_plan_before_mutating_any_reported_path() {
    let root = TestRoot::new("save-before-write");
    let observer = Arc::new(InspectingBeforeWrite {
        root: root.0.clone(),
        observations: Mutex::new(Vec::new()),
    });
    let store = LocalNoteStore::with_before_write(root.0.clone(), observer.clone());
    store.write("Old", "old body", None).unwrap();
    store.write("Pointer", "see [[Old]]", None).unwrap();
    observer.clear();

    store
        .save(Some("Old"), "New", "new body with [[Old]]", None)
        .unwrap();

    let observations = observer.observations.lock().unwrap();
    assert_eq!(observations.len(), 1);
    let before = &observations[0];
    assert!(before
        .changes
        .contains(&FileChange::Changed("Old.md".into())));
    assert!(before.changes.contains(&FileChange::Renamed {
        from: "Old.md".into(),
        to: "New.md".into(),
    }));
    assert!(before
        .changes
        .contains(&FileChange::Changed("Pointer.md".into())));
    assert!(before.source_exists);
    assert!(!before.destination_exists);
    assert_eq!(before.source_content, "old body");
    assert_eq!(before.pointer_content, "see [[Old]]");
}

#[test]
fn bootstrap_is_not_gated_by_search_startup() {
    let root = TestRoot::new("search-degraded");
    let store = store(&root);
    let bad_index = root.path().join("index-is-a-file");
    fs::write(&bad_index, "not a directory").unwrap();
    let observer: Arc<dyn Fn(&SearchStatus) + Send + Sync> = Arc::new(|_| {});

    let result = store.bootstrap_with_search(bad_index, observer).unwrap();
    assert_eq!(result.seeded, 1);
    assert_eq!(result.snapshot.notes.len(), 1);
    assert!(result
        .warnings
        .iter()
        .any(|warning| warning.contains("search startup")));
    assert!(store.search("anything", None).unwrap().is_empty());
    assert!(!store.search_status().keyword.ready);
}

#[test]
fn committed_and_external_mutations_feed_the_owned_search() {
    let root = TestRoot::new("search-vault");
    let index = TestRoot::new("search-index");
    let store = store(&root);
    store
        .start_search(index.0.clone(), Arc::new(|_| {}))
        .unwrap();
    store.write("Pancakes", "milk eggs flour", None).unwrap();

    wait_until(|| {
        store
            .search("milk", Some(10))
            .unwrap()
            .iter()
            .any(|hit| hit.note_id == "Pancakes")
    });

    fs::write(root.path().join("External.md"), "oranges").unwrap();
    store.observe_external_change(FileChange::Changed("External.md".into()));
    wait_until(|| {
        store
            .search("oranges", Some(10))
            .unwrap()
            .iter()
            .any(|hit| hit.note_id == "External")
    });

    store.delete("Pancakes").unwrap();
    wait_until(|| store.search("milk", Some(10)).unwrap().is_empty());

    store.rebuild_search();
    assert!(store.search_status().keyword.ready);
}

fn wait_until(mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    while !condition() {
        assert!(Instant::now() < deadline, "condition did not become true");
        std::thread::sleep(Duration::from_millis(25));
    }
}

#[test]
fn reset_clears_all_entries_and_preserves_the_root() {
    let root = TestRoot::new("reset");
    let store = store(&root);
    store.write("Folder/Note", "body", None).unwrap();
    fs::write(root.path().join("image.png"), [1, 2, 3]).unwrap();
    fs::write(root.path().join(".app-state"), "state").unwrap();

    store.reset().unwrap();

    assert!(root.path().is_dir());
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
    assert!(store.snapshot().notes.is_empty());
    assert!(store.snapshot().folders.is_empty());
}

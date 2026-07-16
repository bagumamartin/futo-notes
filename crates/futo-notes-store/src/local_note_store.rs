use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use futo_notes_model::make_id;
use futo_notes_search::StatusObserver;

use crate::committed::{CommitResult, Committed};
use crate::contract::{
    BeforeWrite, BootstrapResult, ConditionalWriteResult, CreateOutcome, FileChange,
    MutationResult, NoopBeforeWrite, SearchHit, SearchStatus, Snapshot, VaultFile,
};
use crate::{bootstrap, folders, notes, reset, search_lifecycle, vault_projection};

pub struct LocalNoteStore {
    root: PathBuf,
    before_write: Arc<dyn BeforeWrite>,
    gate: Mutex<()>,
    search: search_lifecycle::SearchLifecycle,
}

impl LocalNoteStore {
    pub fn new(root: PathBuf) -> Self {
        Self::with_before_write(root, Arc::new(NoopBeforeWrite))
    }

    pub fn with_before_write(root: PathBuf, before_write: Arc<dyn BeforeWrite>) -> Self {
        Self {
            root,
            before_write,
            gate: Mutex::new(()),
            search: search_lifecycle::SearchLifecycle::new(),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn start_search(
        &self,
        index_dir: PathBuf,
        on_status: StatusObserver,
    ) -> Result<(), String> {
        self.search.start(&self.root, index_dir, on_status)
    }

    pub fn search(&self, query: &str, limit: Option<usize>) -> Result<Vec<SearchHit>, String> {
        self.search.search(&self.root, query, limit)
    }

    pub fn search_status(&self) -> SearchStatus {
        self.search.status(&self.root)
    }

    pub fn rebuild_search(&self) {
        self.search.rebuild(&self.root);
    }

    pub fn observe_external_change(&self, change: FileChange) {
        self.publish(std::slice::from_ref(&change));
    }

    pub fn bootstrap(&self) -> Result<BootstrapResult, String> {
        let _gate = self.lock_gate()?;
        self.finish(bootstrap::bootstrap(&self.root, self.before_write.as_ref()))
    }

    pub fn bootstrap_with_search(
        &self,
        index_dir: PathBuf,
        on_status: StatusObserver,
    ) -> Result<BootstrapResult, String> {
        let mut result = self.bootstrap()?;
        if let Err(error) = self.start_search(index_dir, on_status) {
            result.warnings.push(format!("search startup: {error}"));
        }
        Ok(result)
    }

    pub fn snapshot(&self) -> Snapshot {
        vault_projection::snapshot(&self.root)
    }

    pub fn inventory(&self) -> Vec<VaultFile> {
        vault_projection::inventory(&self.root)
    }

    pub fn read(&self, id: &str) -> String {
        notes::persistence::read(&self.root, id)
    }

    pub fn exists(&self, id: &str) -> bool {
        notes::persistence::exists(&self.root, id)
    }

    pub fn create(
        &self,
        folder: &str,
        title: &str,
        content: &str,
    ) -> Result<MutationResult, String> {
        let _gate = self.lock_gate()?;
        self.finish(notes::persistence::create(
            &self.root,
            &make_id(folder, title),
            content,
            None,
            None,
        ))
    }

    pub fn write(
        &self,
        id: &str,
        content: &str,
        modified_ms: Option<i64>,
    ) -> Result<MutationResult, String> {
        let _gate = self.lock_gate()?;
        self.finish(notes::persistence::write(
            &self.root,
            self.before_write.as_ref(),
            id,
            content,
            modified_ms,
        ))
    }

    pub fn save(
        &self,
        original_id: Option<&str>,
        wanted_id: &str,
        content: &str,
        modified_ms: Option<i64>,
    ) -> Result<MutationResult, String> {
        let _gate = self.lock_gate()?;
        self.finish(notes::save::save(
            &self.root,
            self.before_write.as_ref(),
            original_id,
            wanted_id,
            content,
            modified_ms,
        ))
    }

    pub fn write_if_unchanged(
        &self,
        id: &str,
        expected: &str,
        content: &str,
    ) -> Result<ConditionalWriteResult, String> {
        let _gate = self.lock_gate()?;
        self.finish(notes::conditional_write::write_if_unchanged(
            &self.root,
            self.before_write.as_ref(),
            id,
            expected,
            content,
        ))
    }

    pub fn create_if_absent(&self, id: &str, content: &str) -> Result<CreateOutcome, String> {
        let _gate = self.lock_gate()?;
        self.finish(notes::conditional_write::create_if_absent(
            &self.root,
            self.before_write.as_ref(),
            id,
            content,
        ))
    }

    pub fn rename(&self, old_id: &str, wanted_id: &str) -> Result<MutationResult, String> {
        let _gate = self.lock_gate()?;
        self.finish(notes::relocate::rename(
            &self.root,
            self.before_write.as_ref(),
            old_id,
            wanted_id,
        ))
    }

    pub fn move_note(&self, id: &str, folder: &str) -> Result<MutationResult, String> {
        let _gate = self.lock_gate()?;
        self.finish(notes::relocate::move_note(
            &self.root,
            self.before_write.as_ref(),
            id,
            folder,
        ))
    }

    pub fn delete(&self, id: &str) -> Result<MutationResult, String> {
        self.delete_with(id, |path| match fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(error.to_string()),
        })
    }

    pub fn delete_with<F>(&self, id: &str, remove: F) -> Result<MutationResult, String>
    where
        F: FnOnce(&Path) -> Result<(), String>,
    {
        let _gate = self.lock_gate()?;
        self.finish(notes::delete::delete_with(
            &self.root,
            self.before_write.as_ref(),
            id,
            remove,
        ))
    }

    pub fn create_folder(&self, raw: &str) -> Result<String, String> {
        let _gate = self.lock_gate()?;
        folders::create::create(&self.root, raw)
    }

    pub fn rename_folder(&self, from: &str, to: &str) -> Result<MutationResult, String> {
        let _gate = self.lock_gate()?;
        self.finish(folders::rename::rename(
            &self.root,
            self.before_write.as_ref(),
            from,
            to,
        ))
    }

    pub fn delete_folder(&self, folder: &str) -> Result<MutationResult, String> {
        self.delete_folder_with(folder, |path| {
            fs::remove_dir_all(path).map_err(|error| error.to_string())
        })
    }

    pub fn delete_folder_with<F>(
        &self,
        folder: &str,
        remove_tree: F,
    ) -> Result<MutationResult, String>
    where
        F: FnOnce(&Path) -> Result<(), String>,
    {
        let _gate = self.lock_gate()?;
        self.finish(folders::delete::delete_with(
            &self.root,
            self.before_write.as_ref(),
            folder,
            remove_tree,
        ))
    }

    pub fn reset(&self) -> Result<(), String> {
        let _gate = self.lock_gate()?;
        reset::reset(&self.root, self.before_write.as_ref())?;
        self.rebuild_search();
        Ok(())
    }

    fn finish<T>(&self, result: CommitResult<T>) -> Result<T, String> {
        match result {
            Ok(Committed { result, changes }) => {
                self.publish(&changes);
                Ok(result)
            }
            Err(error) => {
                self.publish(&error.changes);
                Err(error.message)
            }
        }
    }

    fn publish(&self, changes: &[FileChange]) {
        self.search.publish(changes);
    }

    fn lock_gate(&self) -> Result<std::sync::MutexGuard<'_, ()>, String> {
        self.gate
            .lock()
            .map_err(|_| "vault mutation lock poisoned".to_owned())
    }
}

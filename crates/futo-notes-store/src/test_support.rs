use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

use crate::contract::{BeforeWrite, FileChange};

pub(crate) struct TestRoot(PathBuf);

impl TestRoot {
    pub(crate) fn new(label: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "futo-store-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&path).unwrap();
        Self(path)
    }

    pub(crate) fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TestRoot {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[derive(Default)]
pub(crate) struct RecordingBeforeWrite(Mutex<Vec<Vec<FileChange>>>);

impl RecordingBeforeWrite {
    pub(crate) fn changes(&self) -> Vec<Vec<FileChange>> {
        self.0.lock().unwrap().clone()
    }

    pub(crate) fn into_changes(self) -> Vec<Vec<FileChange>> {
        self.0.into_inner().unwrap()
    }
}

impl BeforeWrite for RecordingBeforeWrite {
    fn before_write(&self, changes: &[FileChange]) {
        self.0.lock().unwrap().push(changes.to_vec());
    }
}

use serde::{Deserialize, Serialize};

pub use futo_notes_model::{WELCOME_NOTE, WELCOME_NOTE_ID};
pub use futo_notes_search::{SearchHit, SearchStatus};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteMetadata {
    pub id: String,
    pub title: String,
    pub folder: String,
    pub modified_ms: i64,
    pub preview: String,
    pub rich_preview: String,
    pub tags: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    pub notes: Vec<NoteMetadata>,
    pub folders: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteRename {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MutationResult {
    pub upserted: Vec<NoteMetadata>,
    pub removed: Vec<String>,
    pub renamed: Vec<NoteRename>,
    pub warnings: Vec<String>,
}

impl MutationResult {
    pub fn final_id(&self) -> Option<&str> {
        self.renamed
            .last()
            .map(|rename| rename.to.as_str())
            .or_else(|| self.upserted.last().map(|note| note.id.as_str()))
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BootstrapResult {
    pub snapshot: Snapshot,
    pub seeded: u32,
    pub migrated: u32,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultFile {
    pub name: String,
    pub mtime_ms: i64,
    pub size_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlushOutcome {
    Wrote,
    SkippedMissing,
    SkippedChanged,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CreateOutcome {
    Created,
    Existed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConditionalWriteResult {
    pub outcome: FlushOutcome,
    pub mutation: Option<MutationResult>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FileChange {
    Changed(String),
    Removed(String),
    Renamed { from: String, to: String },
}

pub trait BeforeWrite: Send + Sync {
    fn before_write(&self, changes: &[FileChange]);
}

#[derive(Default)]
pub struct NoopBeforeWrite;

impl BeforeWrite for NoopBeforeWrite {
    fn before_write(&self, _changes: &[FileChange]) {}
}

//! One durable owner for the local Markdown vault and its derived search index.

mod backlinks;
mod bootstrap;
mod committed;
mod contract;
mod folders;
mod local_note_store;
mod move_transaction;
mod notes;
mod paths;
mod reset;
mod search_lifecycle;
#[cfg(test)]
mod test_support;
mod vault_projection;

pub use contract::{
    BeforeWrite, BootstrapResult, ConditionalWriteResult, CreateOutcome, FileChange, FlushOutcome,
    MutationResult, NoopBeforeWrite, NoteMetadata, NoteRename, SearchHit, SearchStatus, Snapshot,
    VaultFile, WELCOME_NOTE, WELCOME_NOTE_ID,
};
pub use local_note_store::LocalNoteStore;

// `filenames`, `paths`, and `vault_lock` are pure rules / std-sync and stay in
// the portable build (see the crate's `host` feature); the rest touch the
// filesystem or its mtimes.
#[cfg(feature = "host")]
mod atomic_write;
#[cfg(feature = "host")]
mod blob_file;
mod filenames;
#[cfg(feature = "host")]
mod parked_backup;
mod paths;
#[cfg(feature = "host")]
mod timestamps;
mod vault_lock;

#[cfg(feature = "host")]
pub use atomic_write::{
    create_new_atomic, move_no_replace, rename_through_temp, write_atomic_bytes, write_atomic_text,
};
#[cfg(feature = "host")]
pub use blob_file::{read_blob_as_base64, write_base64_as_blob};
// `collision_key`/`collides_but_differs` are `host`-only — not because they
// touch a host, but because only the durable side folds two names together
// and NFC would put ~27 KB of Unicode tables within reach of the rule
// surface. See the note on `filenames::collision_key`.
#[cfg(feature = "host")]
pub use filenames::{collides_but_differs, collision_key};
pub use filenames::{
    identity_safe_title, is_valid_title, is_windows_reserved_name, sanitize_title,
    sanitize_title_is_identity, title_issue, validate_title, FilenameIssue, FilenameIssueKind,
    FALLBACK_TITLE, FILENAME_ISSUE_KINDS, FORBIDDEN_TITLE_CHARS_DISPLAY,
    FORBIDDEN_TITLE_CHARS_FLAGS, FORBIDDEN_TITLE_CHARS_PATTERN, FORBIDDEN_TITLE_CHARS_VISIBLE,
    IDENTITY_SAFE_TITLE_FLAGS, IDENTITY_SAFE_TITLE_PATTERN, MAX_TITLE_LENGTH, TITLE_ISSUE_KINDS,
};
#[cfg(feature = "host")]
pub use parked_backup::{recover_parked_backups, RecoveredBackup};
pub use paths::{
    classify_incoming_sync_path, ensure_safe_note_id, note_id_from_filename,
    note_id_from_relative_path, safe_appdata_path, safe_note_path, IncomingSyncPath,
    MAX_FOLDER_DEPTH, NAME_MAX,
};
#[cfg(feature = "host")]
pub use timestamps::{file_mtime_ms, mtime_or_now, now_ms, set_file_mtime_ms};
pub use vault_lock::vault_mutation_guard;

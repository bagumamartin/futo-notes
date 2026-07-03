//! Filesystem watcher (docs/spec/list.md). A **verbatim port** of the Tauri
//! shell's `notify`-based watcher (`apps/tauri/src-tauri/src/core.rs`): the
//! same `RecommendedWatcher`, the same rename-cookie pairing
//! ([`RENAME_PAIR_TIMEOUT_MS`]), the same one-shot self-write suppression
//! ([`WATCHER_SUPPRESSION_MS`] + [`consume_suppression`]), the same
//! hidden-directory filter, and the same canonical+raw watch-base stripping
//! ([`relative_md_path_any`]) so a symlinked vault root works on both macOS
//! FSEvents (canonical prefix) and Linux inotify (registered raw prefix).
//!
//! The one difference from the Tauri version is the sink: instead of
//! `app.emit("fs:change", …)` this pushes typed [`FsEvent`]s over an mpsc
//! channel that a foreground gpui task drains and applies to `NotesStore`
//! (never on the UI thread — see the never-gate-render rule in app.md).
//!
//! Self-write suppression is shared with [`crate::services::vault`]: every
//! UI-driven write/create/delete/rename/move registers the touched relative
//! filename in the [`SuppressionMap`] BEFORE touching disk (via
//! [`suppress_filename`]), so the watcher echo for our own write is swallowed
//! and the optimistic `NotesStore` update is the only refresh. A subsequent
//! EXTERNAL change to the same path finds no entry and is delivered normally.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use futures::channel::mpsc::UnboundedSender;
use notify::{
    event::{ModifyKind, RenameMode},
    Config as NotifyConfig, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher,
};

use futo_notes_core::files::now_ms;

/// The shared self-write suppression map: relative filename → expiry (ms).
/// Cloned into both the watcher (which consumes entries) and the vault
/// mutations (which register them before writing).
pub type SuppressionMap = Arc<Mutex<HashMap<String, i64>>>;

/// A rename `From` event held open for its `To` partner (they share a tracker
/// cookie). An unmatched `From` older than [`RENAME_PAIR_TIMEOUT_MS`] flushes
/// as a delete.
struct PendingRename {
    from_path: PathBuf,
    inserted_at: i64,
}

/// How long a rename `From` waits for its `To` partner before flushing as a
/// delete (matches the Tauri watcher).
const RENAME_PAIR_TIMEOUT_MS: i64 = 500;

/// How long a registered self-write suppresses its own watcher echo. One-shot:
/// the first matching echo consumes the entry (see [`consume_suppression`]).
const WATCHER_SUPPRESSION_MS: i64 = 5_000;

/// A UI-facing filesystem change for a `.md` note, drained on the foreground
/// and applied to `NotesStore`. Paths are relative to the vault root, forward
/// slashes, `.md` kept (e.g. `Specs/foo.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsEvent {
    Add(String),
    Change(String),
    Unlink(String),
    Rename { from: String, to: String },
}

/// Register `filename` (a relative path under the vault root, e.g.
/// `Specs/foo.md`) so the next watcher echo for it is swallowed. Mirrors
/// `core::suppress_filename`.
pub fn suppress_filename(suppressed: &SuppressionMap, filename: &str) {
    if let Ok(mut map) = suppressed.lock() {
        let now = now_ms();
        map.insert(filename.to_string(), now + WATCHER_SUPPRESSION_MS);
        map.retain(|_, expiry| *expiry > now);
    }
}

/// One-shot suppression check: drop expired entries, then if `rel_path` has a
/// live entry REMOVE it and return `true`. Each registered self-write swallows
/// exactly ONE echo; a subsequent external change to the same path finds no
/// entry and is delivered. Mirrors `core::consume_suppression`.
fn consume_suppression(suppressed: &SuppressionMap, rel_path: &str) -> bool {
    if let Ok(mut map) = suppressed.lock() {
        let now = now_ms();
        map.retain(|_, expiry| *expiry > now);
        map.remove(rel_path).is_some()
    } else {
        false
    }
}

/// A UI-facing change type before rename pairing. Mirrors `core::MappedEvent`.
#[derive(Debug, PartialEq, Eq)]
enum MappedEvent {
    Add,
    Change,
    Unlink,
    RenameFrom,
    RenameTo,
}

fn map_notify_event(event: &Event) -> Option<MappedEvent> {
    match &event.kind {
        EventKind::Create(_) => Some(MappedEvent::Add),
        EventKind::Modify(ModifyKind::Metadata(_)) => None,
        EventKind::Modify(ModifyKind::Name(RenameMode::From)) => Some(MappedEvent::RenameFrom),
        EventKind::Modify(ModifyKind::Name(RenameMode::To)) => Some(MappedEvent::RenameTo),
        EventKind::Modify(ModifyKind::Name(RenameMode::Both)) => Some(MappedEvent::RenameTo),
        EventKind::Modify(_) => Some(MappedEvent::Change),
        EventKind::Remove(_) => Some(MappedEvent::Unlink),
        _ => None,
    }
}

/// Convert an absolute path inside `base` to the relative note identifier
/// (forward slashes, `.md`/`.txt` kept). `None` if not under `base`, not a
/// note extension, or inside/named as a hidden entry — mirroring the scan's
/// hidden-dir skip so the watcher never emits for ignored files. Mirrors
/// `core::relative_md_path`.
fn relative_md_path(base: &Path, path: &Path) -> Option<String> {
    let stripped = path.strip_prefix(base).ok()?;
    relative_md_path_stripped(stripped)
}

/// [`relative_md_path`] against multiple candidate spellings of the watch root,
/// returning the first that strips. The watcher strips against BOTH the
/// canonical and the raw base: macOS FSEvents reports event paths under the
/// canonical prefix (`/private/var/…`) while Linux inotify reports the
/// registered (raw, possibly symlinked) spelling. Mirrors
/// `core::relative_md_path_any`.
fn relative_md_path_any(bases: &[PathBuf], path: &Path) -> Option<String> {
    bases.iter().find_map(|base| relative_md_path(base, path))
}

fn relative_md_path_stripped(stripped: &Path) -> Option<String> {
    let s = stripped.to_str()?;
    if !s.ends_with(".md") && !s.ends_with(".txt") {
        return None;
    }
    for component in s.split(|c: char| c == '/' || c == '\\') {
        if component.starts_with('.') {
            return None;
        }
    }
    Some(s.replace('\\', "/"))
}

/// Push a single add/change/unlink event, gated on the note extension and the
/// one-shot suppression check. Mirrors `core::emit_fs_change`.
fn send_change(
    tx: &UnboundedSender<FsEvent>,
    suppressed: &SuppressionMap,
    change: fn(String) -> FsEvent,
    rel_path: &str,
) {
    if rel_path.is_empty() {
        return;
    }
    let lower = rel_path.to_lowercase();
    if !lower.ends_with(".md") && !lower.ends_with(".txt") {
        return;
    }
    if consume_suppression(suppressed, rel_path) {
        return;
    }
    let _ = tx.unbounded_send(change(rel_path.to_string()));
}

/// Push a rename event, suppressing when BOTH sides are registered self-writes
/// (holding the lock across both checks to avoid a TOCTOU split). One-shot: a
/// self-rename's echo consumes both entries. Mirrors `core::emit_fs_rename`.
fn send_rename(tx: &UnboundedSender<FsEvent>, suppressed: &SuppressionMap, from: &str, to: &str) {
    let suppress = if let Ok(mut map) = suppressed.lock() {
        let now = now_ms();
        map.retain(|_, expiry| *expiry > now);
        let has_from = map.contains_key(from);
        let has_to = map.contains_key(to);
        if has_from && has_to {
            map.remove(from);
            map.remove(to);
            true
        } else {
            false
        }
    } else {
        false
    };
    if suppress {
        return;
    }
    let _ = tx.unbounded_send(FsEvent::Rename {
        from: from.to_string(),
        to: to.to_string(),
    });
}

/// Owns the live `RecommendedWatcher`. Dropping it stops the watch. Held by the
/// workspace for the vault's lifetime (and replaced on a notes-dir change).
/// Named `FsWatcher` to avoid colliding with the `notify::Watcher` trait.
pub struct FsWatcher {
    _watcher: RecommendedWatcher,
}

/// Start watching `base` recursively, pushing [`FsEvent`]s over `tx`. Blocking
/// (canonicalizes + registers the watch) — call from the background executor.
/// The returned [`FsWatcher`] must be kept alive for events to keep flowing.
pub fn start(
    base: PathBuf,
    suppressed: SuppressionMap,
    tx: UnboundedSender<FsEvent>,
) -> Result<FsWatcher, String> {
    // Strip event paths against BOTH the canonical and raw base spellings —
    // see relative_md_path_any.
    let watch_bases: Vec<PathBuf> = {
        let mut v = Vec::with_capacity(2);
        if let Ok(canonical) = base.canonicalize() {
            v.push(canonical);
        }
        if !v.contains(&base) {
            v.push(base.clone());
        }
        v
    };
    let pending_renames: Arc<Mutex<HashMap<u128, PendingRename>>> =
        Arc::new(Mutex::new(HashMap::new()));

    let mut watcher = RecommendedWatcher::new(
        move |res: Result<Event, notify::Error>| {
            let Ok(event) = res else {
                return;
            };
            let Some(mapped) = map_notify_event(&event) else {
                return;
            };

            // Sweep stale pending-renames into deletes so an isolated From
            // without a matching To still reaches the UI.
            if let Ok(mut pending) = pending_renames.lock() {
                let now = now_ms();
                let stale: Vec<u128> = pending
                    .iter()
                    .filter_map(|(k, v)| (now - v.inserted_at > RENAME_PAIR_TIMEOUT_MS).then_some(*k))
                    .collect();
                for cookie in stale {
                    if let Some(p) = pending.remove(&cookie) {
                        if let Some(rel) = relative_md_path_any(&watch_bases, &p.from_path) {
                            send_change(&tx, &suppressed, FsEvent::Unlink, &rel);
                        }
                    }
                }
            }

            match mapped {
                MappedEvent::RenameFrom => {
                    let cookie = event.attrs.tracker();
                    let mut paths_iter = event.paths.into_iter();
                    let first = paths_iter.next();
                    if let (Some(c), Some(path)) = (cookie, first.clone()) {
                        if let Ok(mut pending) = pending_renames.lock() {
                            pending.insert(
                                c as u128,
                                PendingRename {
                                    from_path: path,
                                    inserted_at: now_ms(),
                                },
                            );
                        }
                        return;
                    }
                    // No cookie / no path: best-effort treat as delete.
                    if let Some(path) = first {
                        if let Some(rel) = relative_md_path_any(&watch_bases, &path) {
                            send_change(&tx, &suppressed, FsEvent::Unlink, &rel);
                        }
                    }
                    for path in paths_iter {
                        if let Some(rel) = relative_md_path_any(&watch_bases, &path) {
                            send_change(&tx, &suppressed, FsEvent::Unlink, &rel);
                        }
                    }
                }
                MappedEvent::RenameTo => {
                    let cookie = event.attrs.tracker();
                    let mut paths_iter = event.paths.into_iter();
                    let to_path = paths_iter.next();
                    if let (Some(c), Some(to)) = (cookie, to_path.clone()) {
                        let from_path = if let Ok(mut pending) = pending_renames.lock() {
                            pending.remove(&(c as u128)).map(|p| p.from_path)
                        } else {
                            None
                        };
                        if let Some(from) = from_path {
                            let from_rel = relative_md_path_any(&watch_bases, &from);
                            let to_rel = relative_md_path_any(&watch_bases, &to);
                            match (from_rel, to_rel) {
                                (Some(f), Some(t)) => send_rename(&tx, &suppressed, &f, &t),
                                (Some(f), None) => {
                                    send_change(&tx, &suppressed, FsEvent::Unlink, &f)
                                }
                                (None, Some(t)) => send_change(&tx, &suppressed, FsEvent::Add, &t),
                                _ => {}
                            }
                            return;
                        }
                    }
                    if let Some(path) = to_path {
                        if let Some(rel) = relative_md_path_any(&watch_bases, &path) {
                            send_change(&tx, &suppressed, FsEvent::Add, &rel);
                        }
                    }
                    for path in paths_iter {
                        if let Some(rel) = relative_md_path_any(&watch_bases, &path) {
                            send_change(&tx, &suppressed, FsEvent::Add, &rel);
                        }
                    }
                }
                MappedEvent::Add => {
                    for path in event.paths {
                        if let Some(rel) = relative_md_path_any(&watch_bases, &path) {
                            send_change(&tx, &suppressed, FsEvent::Add, &rel);
                        }
                    }
                }
                MappedEvent::Change => {
                    for path in event.paths {
                        if let Some(rel) = relative_md_path_any(&watch_bases, &path) {
                            send_change(&tx, &suppressed, FsEvent::Change, &rel);
                        }
                    }
                }
                MappedEvent::Unlink => {
                    for path in event.paths {
                        if let Some(rel) = relative_md_path_any(&watch_bases, &path) {
                            send_change(&tx, &suppressed, FsEvent::Unlink, &rel);
                        }
                    }
                }
            }
        },
        NotifyConfig::default(),
    )
    .map_err(|err| err.to_string())?;

    watcher
        .watch(&base, RecursiveMode::Recursive)
        .map_err(|err| err.to_string())?;

    Ok(FsWatcher { _watcher: watcher })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn new_map() -> SuppressionMap {
        Arc::new(Mutex::new(HashMap::new()))
    }

    // ── suppression (ports of core.rs) ──

    #[test]
    fn consume_suppression_is_one_shot() {
        let suppressed = new_map();
        suppress_filename(&suppressed, "watch clean.md");
        // First echo: suppressed (consumes the entry).
        assert!(consume_suppression(&suppressed, "watch clean.md"));
        // Entry gone immediately, before TTL expiry.
        assert!(suppressed.lock().unwrap().is_empty());
        // Second event for the same path: delivered.
        assert!(!consume_suppression(&suppressed, "watch clean.md"));
    }

    #[test]
    fn consume_suppression_unregistered_path_is_delivered() {
        let suppressed = new_map();
        suppress_filename(&suppressed, "mine.md");
        assert!(!consume_suppression(&suppressed, "other.md"));
        assert!(consume_suppression(&suppressed, "mine.md"));
    }

    #[test]
    fn consume_suppression_drops_expired_entries() {
        let suppressed = new_map();
        suppressed
            .lock()
            .unwrap()
            .insert("stale.md".to_string(), now_ms() - 1);
        assert!(!consume_suppression(&suppressed, "stale.md"));
    }

    // ── rename suppression (both-sides one-shot) ──

    #[test]
    fn send_rename_suppresses_only_when_both_sides_registered() {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<FsEvent>();
        let suppressed = new_map();
        suppress_filename(&suppressed, "a.md");
        suppress_filename(&suppressed, "b.md");
        // Self-rename echo: both registered → suppressed, and both consumed.
        send_rename(&tx, &suppressed, "a.md", "b.md");
        assert!(rx.try_next().is_err()); // nothing delivered
        assert!(suppressed.lock().unwrap().is_empty());
        // A later external rename over the same paths is delivered.
        send_rename(&tx, &suppressed, "a.md", "b.md");
        assert_eq!(
            rx.try_next().unwrap(),
            Some(FsEvent::Rename {
                from: "a.md".into(),
                to: "b.md".into()
            })
        );
    }

    #[test]
    fn send_rename_delivers_when_only_one_side_registered() {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<FsEvent>();
        let suppressed = new_map();
        suppress_filename(&suppressed, "a.md");
        send_rename(&tx, &suppressed, "a.md", "b.md");
        // Only `from` was registered → NOT suppressed, and `a.md` is untouched.
        assert!(rx.try_next().unwrap().is_some());
        assert!(suppressed.lock().unwrap().contains_key("a.md"));
    }

    // ── send_change gating ──

    #[test]
    fn send_change_gates_non_note_extensions() {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<FsEvent>();
        let suppressed = new_map();
        send_change(&tx, &suppressed, FsEvent::Add, "photo.png");
        send_change(&tx, &suppressed, FsEvent::Add, "");
        assert!(rx.try_next().is_err());
        send_change(&tx, &suppressed, FsEvent::Add, "note.md");
        assert_eq!(rx.try_next().unwrap(), Some(FsEvent::Add("note.md".into())));
    }

    #[test]
    fn send_change_consumes_suppression() {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<FsEvent>();
        let suppressed = new_map();
        suppress_filename(&suppressed, "note.md");
        send_change(&tx, &suppressed, FsEvent::Change, "note.md");
        assert!(rx.try_next().is_err()); // own write swallowed
                                         // Second (external) event delivered.
        send_change(&tx, &suppressed, FsEvent::Change, "note.md");
        assert_eq!(
            rx.try_next().unwrap(),
            Some(FsEvent::Change("note.md".into()))
        );
    }

    // ── event classification (ports of core.rs) ──

    #[test]
    fn map_notify_event_classifies() {
        use notify::event::{CreateKind, DataChange, MetadataKind, RemoveKind};
        assert_eq!(
            map_notify_event(&Event::new(EventKind::Create(CreateKind::File))),
            Some(MappedEvent::Add)
        );
        assert_eq!(
            map_notify_event(&Event::new(EventKind::Remove(RemoveKind::File))),
            Some(MappedEvent::Unlink)
        );
        assert_eq!(
            map_notify_event(&Event::new(EventKind::Modify(ModifyKind::Metadata(
                MetadataKind::Permissions
            )))),
            None
        );
        assert_eq!(
            map_notify_event(&Event::new(EventKind::Modify(ModifyKind::Data(
                DataChange::Content
            )))),
            Some(MappedEvent::Change)
        );
        assert_eq!(
            map_notify_event(&Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::From)))),
            Some(MappedEvent::RenameFrom)
        );
        assert_eq!(
            map_notify_event(&Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::To)))),
            Some(MappedEvent::RenameTo)
        );
        // notify v8 collapses some atomic renames into `Both`; treat as the To half.
        assert_eq!(
            map_notify_event(&Event::new(EventKind::Modify(ModifyKind::Name(RenameMode::Both)))),
            Some(MappedEvent::RenameTo)
        );
    }

    // ── path stripping (ports of core.rs) ──

    #[test]
    fn relative_md_path_strips_and_filters() {
        let base = Path::new("/vault");
        assert_eq!(
            relative_md_path(base, Path::new("/vault/Specs/foo.md")).as_deref(),
            Some("Specs/foo.md")
        );
        // Non-note extension rejected.
        assert_eq!(relative_md_path(base, Path::new("/vault/img.png")), None);
        // Hidden directory / hidden file rejected.
        assert_eq!(relative_md_path(base, Path::new("/vault/.git/HEAD.md")), None);
        assert_eq!(relative_md_path(base, Path::new("/vault/Specs/.draft.md")), None);
        // Not under base.
        assert_eq!(relative_md_path(base, Path::new("/elsewhere/foo.md")), None);
    }

    #[test]
    fn relative_md_path_any_accepts_canonical_and_raw() {
        let canonical = PathBuf::from("/private/var/vault");
        let raw = PathBuf::from("/var/vault");
        let bases = vec![canonical.clone(), raw.clone()];
        assert_eq!(
            relative_md_path_any(&bases, &canonical.join("note.md")).as_deref(),
            Some("note.md")
        );
        assert_eq!(
            relative_md_path_any(&bases, &raw.join("note.md")).as_deref(),
            Some("note.md")
        );
        assert_eq!(relative_md_path_any(&bases, Path::new("/elsewhere/note.md")), None);
    }
}

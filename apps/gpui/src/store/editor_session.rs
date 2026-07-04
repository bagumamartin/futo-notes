//! `EditorSession` — the note load/save/rename state machine (the GPUI port of
//! `src/lib/noteSession.svelte.ts`). This is **data-loss-critical** code: it is
//! the only path that writes editor content to disk, so every save is guarded
//! by the six invariants encoded here (each has a `#[cfg(test)]` proof below).
//!
//! Two layers:
//!
//! - [`SessionCore`] — a **pure, gpui-free** state machine (current note id,
//!   last-saved snapshots, single-flight bookkeeping, a load-generation counter,
//!   the debounced-save *decisions*). It never touches disk or gpui; it reaches
//!   the editor through the [`EditorHandle`] trait and the vault index through
//!   [`NotesIndex`]. This is what the invariant tests exercise, with a
//!   `FakeEditor`, in plain `cargo test` — no window, no executor.
//! - [`EditorSession`] — the gpui `Entity` that owns a `SessionCore`, drives the
//!   debounce timers (`cx.spawn` + `Timer`), runs saves on the background
//!   executor (suppression-first `vault::write_note`/`rename_note`, then
//!   `NotesStore` + search reindex), and wires editor/title-field events.
//!
//! The six invariants (see the plan's M3 row):
//! 1. **SAVE-LIVENESS** — content is read through one helper returning
//!    `Option<String>`; `None` (never `Some("")`) when the editor is gone or no
//!    note is loaded, and a `None` never writes. See [`SessionCore::compute_save`].
//! 2. **RENAME-SAFETY** — the debounced save captures nothing but the session
//!    handle; it re-reads the *current* note id at fire time, so a rename that
//!    lands mid-debounce writes to the new id.
//! 3. **ECHO-FREEDOM** — programmatic `set_content` emits no `ContentChanged`
//!    (editor contract); the session additionally ignores `ContentChanged` that
//!    arrives while it is loading a note (the load-generation guard).
//! 4. **SINGLE-FLIGHT** — one save in flight; a change during flight queues
//!    exactly one follow-up (captured as a `SaveOp` snapshot, not a re-read).
//! 5. **FLUSH-ON-BOUNDARY** — tab/note switch, window close / app quit, and the
//!    settings full-reset all resolve pending saves (flush = cancel debounce +
//!    immediate save).
//! 6. **DIRTY-GUARD** — a note is written only if its content or title actually
//!    differs from the last-saved snapshot.

use futo_notes_model::{make_id, split_id, validate_title, FilenameIssueKind, FALLBACK_TITLE};

/// Body/content edits save after a short pause — long enough to coalesce a
/// burst of typing, short enough that content reaches disk quickly. Ported
/// verbatim from `noteSession.svelte.ts` `BODY_SAVE_DEBOUNCE_MS`.
pub const BODY_SAVE_DEBOUNCE_MS: u64 = 500;

/// Title-only edits save (and RENAME the file) on a much longer pause: a rename
/// round-trips through the tab id swap, which clobbers keystrokes still in
/// flight, so the aggressive delay holds the rename until the user is done with
/// the name. Moving focus into the editor body flushes it early. Ported from
/// `noteSession.svelte.ts` `TITLE_SAVE_DEBOUNCE_MS`.
pub const TITLE_SAVE_DEBOUNCE_MS: u64 = 10_000;

/// Inline warning shown when a keystroke would put a filesystem-breaking
/// character into the title. Auto-hides after a short delay.
pub const FORBIDDEN_TITLE_WARNING: &str = "That character can't be used in a note title";
const DUPLICATE_TITLE_WARNING: &str = "A note with this name already exists";

/// Forbidden characters for a single title component. Deliberately duplicated
/// from `futo_notes_core::files::is_forbidden_char` (which is private) for the
/// per-keystroke title path — exactly as the TS side keeps its own
/// `FORBIDDEN_CHARS_RE` for `handleTitleInput`. The canonical rule lives in
/// core; the *save* path (`compute_save`) goes through `validate_title`, which
/// uses the canonical predicate, so a divergence here can only affect the live
/// warning, never what lands on disk.
fn is_forbidden_char(c: char) -> bool {
    matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || c.is_control()
}

// ── Seams: the editor + the vault index ─────────────────────────────────────

/// The session's view of the live editor. Implemented by `Entity<MarkdownEditor>`
/// (via the `RealEditor` adapter) and by a test fake, so [`SessionCore`] runs
/// headlessly. [`content`](EditorHandle::content) is the save-liveness helper:
/// it MUST return `None` (never `Some("")`) when the editor is gone.
pub trait EditorHandle {
    /// Current editor content, or `None` when the underlying editor entity is
    /// gone (a dead `WeakEntity` upgrade). Never coalesce `None` to `""`.
    fn content(&mut self) -> Option<String>;
    /// Programmatic replacement (emits no `ContentChanged` — echo-free).
    fn set_content(&mut self, text: &str);
    /// Focus the editor body.
    fn focus(&mut self);
}

/// The session's read-only view of the vault's note ids, for duplicate-title
/// detection. Implemented over `NotesStore` in the app and a `HashSet` in tests.
pub trait NotesIndex {
    fn contains_id(&self, id: &str) -> bool;
}

// ── The save descriptor ─────────────────────────────────────────────────────

/// A pending write, captured synchronously at decide-time. Holding the content
/// + ids as an owned snapshot (rather than "re-read the editor later") is what
/// makes single-flight + flush safe across a note switch: the buffer can change
/// under us and this op still targets the note it was computed for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SaveOp {
    /// Title unchanged → just persist `content` to `id`.
    Write {
        id: String,
        content: String,
        title: String,
    },
    /// Title changed → rename `from` → `want_id` (relinking backlinks), then
    /// persist `content` to the final id.
    Rename {
        from: String,
        want_id: String,
        content: String,
        title: String,
    },
}

impl SaveOp {
    /// The note id this op starts from (for detecting a rename on completion).
    pub fn source_id(&self) -> &str {
        match self {
            SaveOp::Write { id, .. } => id,
            SaveOp::Rename { from, .. } => from,
        }
    }

    /// The id the op wants to end at (before collision resolution). Part of the
    /// `SaveOp` inspection API exercised by the invariant tests.
    #[allow(dead_code)]
    pub fn target_id(&self) -> &str {
        match self {
            SaveOp::Write { id, .. } => id,
            SaveOp::Rename { want_id, .. } => want_id,
        }
    }

    #[allow(dead_code)]
    pub fn content(&self) -> &str {
        match self {
            SaveOp::Write { content, .. } | SaveOp::Rename { content, .. } => content,
        }
    }
}

/// Which debounce a scheduled save uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SaveKind {
    Body,
    Title,
}

impl SaveKind {
    pub fn debounce_ms(self) -> u64 {
        match self {
            SaveKind::Body => BODY_SAVE_DEBOUNCE_MS,
            SaveKind::Title => TITLE_SAVE_DEBOUNCE_MS,
        }
    }
}

/// Outcome of applying a completed save's result back into the core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompleteResult {
    /// `Some((from, to))` when the save changed the note id (a title rename).
    pub renamed: Option<(String, String)>,
    /// A single queued follow-up captured while this save was in flight.
    pub next_op: Option<SaveOp>,
    /// True when the save was for the note still open — so the caller may sync
    /// session-local UI (the title field). `false` means a note switch (or
    /// external rename) moved on while the write was in flight; the disk-side
    /// effects still apply, but the in-memory session must NOT be overwritten
    /// with the completed note's stale title/content.
    pub applied: bool,
}

/// The result of a title-field keystroke.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TitleEdit {
    /// `Some(value)` when the field must be rewritten (a forbidden char was
    /// stripped) — the caller programmatically sets the input to `value`.
    pub override_field: Option<String>,
    /// True when the forbidden-char warning was raised (auto-hides).
    pub forbidden: bool,
}

/// The DIRTY-GUARD decision for an external unlink (delete) of the OPEN note —
/// see [`SessionCore::note_unlinked`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnlinkOutcome {
    /// The unlink was not for the open note — nothing happened.
    NotOpen,
    /// The draft had uncommitted edits: it was KEPT (never discarded/blanked)
    /// so the queued save re-creates the file (Tauri parity — a local edit
    /// always wins over an external delete; the data-loss guard).
    KeptDirty,
    /// The draft was clean: the session was cleared + the buffer blanked.
    Cleared,
}

// ── The pure state machine ───────────────────────────────────────────────────

/// Pure, gpui-free note session state. Owns every save *decision*; the entity
/// owns the timers, I/O, and event wiring.
pub struct SessionCore {
    current_id: Option<String>,
    title: String,
    saved_title: String,
    saved_content: String,
    loading: bool,
    load_generation: u64,
    in_flight: bool,
    pending_op: Option<SaveOp>,
    title_warning: Option<String>,
}

impl Default for SessionCore {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionCore {
    pub fn new() -> Self {
        SessionCore {
            current_id: None,
            title: String::new(),
            saved_title: String::new(),
            saved_content: String::new(),
            loading: false,
            load_generation: 0,
            in_flight: false,
            pending_op: None,
            title_warning: None,
        }
    }

    // ── Getters ──

    pub fn current_id(&self) -> Option<&str> {
        self.current_id.as_deref()
    }

    /// The last-saved (or last-loaded/last-adopted) content — the base a clean
    /// editor still matches. Used as the `expected_base` for an external adopt
    /// (a dirty draft, whose live text has diverged from this, is never
    /// overwritten). See [`EditorSession::adopt_external`].
    pub fn saved_content(&self) -> &str {
        &self.saved_content
    }

    /// Advance the last-saved content snapshot after an echo-free external
    /// adoption (the editor already shows `content`; `EditSource::External`
    /// emits no `ContentChanged`, so no save is armed). Leaves title/id
    /// untouched — a peer *content* update never changes the note id (a peer
    /// rename is applied separately via [`apply_external_rename`]).
    pub fn adopt_content(&mut self, content: &str) {
        self.saved_content = content.to_string();
    }

    /// External-content adopt (the watcher/sync clean-adopt path), as a pure
    /// gate over the [`EditorHandle`] seam. Adopts `content` into the editor
    /// only when the live draft is still CLEAN — its text equals the last-saved
    /// base (`saved_content`), the same `expected_base` the entity hands the
    /// editor crate's minimal-diff `apply_external_content`. A dirty draft is
    /// refused (returns `false`) and preserved — a local edit always wins over
    /// an external change (sync.md). On a clean adopt the buffer is replaced and
    /// the snapshot advanced so the adopted content isn't then re-seen as an
    /// unsaved edit.
    ///
    /// The gpui entity ([`EditorSession::adopt_external`]) applies the real,
    /// echo-free, caret-preserving minimal diff via the editor crate (which
    /// enforces the SAME `buffer == expected_base` gate + advances the snapshot
    /// via [`adopt_content`](Self::adopt_content)); this pure equivalent exists
    /// so the gate + snapshot-advance are provable headlessly over the
    /// `FakeEditor` seam.
    #[cfg(test)]
    pub fn adopt_external(&mut self, id: &str, content: &str, editor: &mut dyn EditorHandle) -> bool {
        if self.current_id.as_deref() != Some(id) {
            return false;
        }
        let Some(current) = editor.content() else {
            return false; // editor gone → nothing to adopt into
        };
        if current != self.saved_content {
            return false; // dirty draft wins — never overwrite it
        }
        editor.set_content(content);
        self.saved_content = content.to_string();
        true
    }

    /// The live (possibly-unsaved) title. Part of the session state surface the
    /// invariant tests read.
    #[allow(dead_code)]
    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn title_warning(&self) -> Option<&str> {
        self.title_warning.as_deref()
    }

    /// Whether a note load is in progress (echo-freedom guard state).
    #[allow(dead_code)]
    pub fn is_loading(&self) -> bool {
        self.loading
    }

    // ── Load lifecycle (echo-freedom generation guard) ──

    /// Begin loading a note: bump the generation (so a stale in-flight read
    /// can't apply), enter the loading state (which swallows the programmatic
    /// `set_content` echo), and clear any title warning. Returns the generation
    /// the completion must match.
    pub fn begin_load(&mut self) -> u64 {
        self.load_generation += 1;
        self.loading = true;
        self.title_warning = None;
        self.load_generation
    }

    pub fn is_current_generation(&self, generation: u64) -> bool {
        self.load_generation == generation
    }

    /// Apply a completed background read (ignored if a newer load superseded it).
    pub fn apply_loaded(
        &mut self,
        generation: u64,
        id: &str,
        content: &str,
        title: &str,
        editor: &mut dyn EditorHandle,
        focus: bool,
    ) {
        if generation != self.load_generation {
            return;
        }
        editor.set_content(content);
        self.current_id = Some(id.to_string());
        self.title = title.to_string();
        self.saved_title = title.to_string();
        self.saved_content = content.to_string();
        self.loading = false;
        if focus {
            editor.focus();
        }
    }

    /// A read failed / no note is active: leave the loading state without a
    /// current note. Does NOT touch single-flight state (a boundary flush may
    /// have queued a real edit that still needs to land).
    pub fn finish_loading(&mut self) {
        self.loading = false;
    }

    /// Clear the session to "no note loaded" and blank the editor buffer. Keeps
    /// any queued save (the outgoing note's flushed edit) so switching to Home
    /// never drops it.
    pub fn clear_note(&mut self, editor: &mut dyn EditorHandle) {
        editor.set_content("");
        self.current_id = None;
        self.title.clear();
        self.saved_title.clear();
        self.saved_content.clear();
        self.loading = false;
        self.title_warning = None;
    }

    /// Cancel any queued/in-flight save without writing (note deleted / vault
    /// wiped). The already-spawned in-flight disk write, if any, may still land;
    /// callers cancel the debounce timer to stop new ones.
    pub fn discard(&mut self) {
        self.in_flight = false;
        self.pending_op = None;
    }

    // ── Editor / external events ──

    /// A `ContentChanged` fired. Returns whether a body save should be
    /// scheduled — `false` while loading (echo-freedom: the programmatic
    /// `set_content` of a load must not arm a save).
    pub fn on_content_changed(&mut self) -> bool {
        !self.loading
    }

    /// Follow an external rename of the open note (watcher / sync): the id
    /// follows so a pending save writes to the new path, and the title syncs.
    pub fn apply_external_rename(&mut self, from: &str, to: &str, new_title: &str) {
        if self.current_id.as_deref() == Some(from) {
            self.current_id = Some(to.to_string());
        }
        self.title = new_title.to_string();
        self.saved_title = new_title.to_string();
        self.title_warning = None;
    }

    /// External unlink (delete) of the open note. The DIRTY-GUARD decides: a
    /// draft with uncommitted edits is KEPT (never discarded/blanked) so a
    /// queued save can re-create the file (Tauri parity —
    /// src/lib/syncManager.svelte.ts: a local edit wins over an external
    /// delete); a clean draft is discarded + the buffer blanked. No-op for any
    /// note other than the open one.
    pub fn note_unlinked(&mut self, id: &str, editor: &mut dyn EditorHandle) -> UnlinkOutcome {
        if self.current_id.as_deref() != Some(id) {
            return UnlinkOutcome::NotOpen;
        }
        if self.is_dirty(editor) {
            return UnlinkOutcome::KeptDirty;
        }
        self.discard();
        self.clear_note(editor);
        UnlinkOutcome::Cleared
    }

    // ── Title editing ──

    fn folder_of_current(&self) -> String {
        self.current_id
            .as_ref()
            .map(|id| split_id(id).0)
            .unwrap_or_default()
    }

    fn is_duplicate(&self, check_title: &str, index: &dyn NotesIndex) -> bool {
        let leaf = futo_notes_model::sanitize_title(check_title);
        let folder = self.folder_of_current();
        let check_id = if folder.is_empty() {
            leaf
        } else {
            format!("{folder}/{leaf}")
        };
        index.contains_id(&check_id) && Some(check_id.as_str()) != self.current_id.as_deref()
    }

    /// Handle a title-field keystroke (port of `handleTitleInput`, minus the DOM
    /// cursor bookkeeping the `TextInput` owns): strip newlines + forbidden
    /// chars, update `title`, and recompute the inline warning.
    pub fn edit_title(&mut self, raw: &str, index: &dyn NotesIndex) -> TitleEdit {
        let no_newlines: String = raw.chars().filter(|c| *c != '\r' && *c != '\n').collect();
        let stripped: String = no_newlines.chars().filter(|c| !is_forbidden_char(*c)).collect();
        let had_forbidden = stripped != no_newlines;
        self.title = stripped.clone();

        if had_forbidden {
            self.title_warning = Some(FORBIDDEN_TITLE_WARNING.to_string());
            return TitleEdit {
                override_field: Some(stripped),
                forbidden: true,
            };
        }

        // Surface leading/trailing-dot and length issues live; then duplicates.
        let issues = validate_title(&stripped);
        if let Some(issue) = issues.iter().find(|i| {
            matches!(
                i.kind,
                FilenameIssueKind::LeadingDots
                    | FilenameIssueKind::TrailingDots
                    | FilenameIssueKind::TooLong
            )
        }) {
            self.title_warning = Some(issue.message.clone());
        } else if self.is_duplicate(&stripped, index) {
            self.title_warning = Some(DUPLICATE_TITLE_WARNING.to_string());
        } else {
            self.title_warning = None;
        }

        TitleEdit {
            override_field: None,
            forbidden: false,
        }
    }

    /// Clear the title warning iff it is the auto-hiding forbidden-char one (a
    /// newer blocking warning must survive the auto-hide timer).
    pub fn clear_forbidden_warning(&mut self) {
        if self.title_warning.as_deref() == Some(FORBIDDEN_TITLE_WARNING) {
            self.title_warning = None;
        }
    }

    // ── The save decision (SAVE-LIVENESS + DIRTY-GUARD) ──

    /// Decide what (if anything) to write RIGHT NOW. Reads content through
    /// [`EditorHandle::content`] and the *current* note id (RENAME-SAFETY:
    /// evaluated at call time, not captured earlier). Returns `None` — and
    /// never a `Some(Write{ content: "" })` stand-in — when there is no note,
    /// the editor is gone, the title is invalid, the content is unchanged, or a
    /// duplicate title blocks the save.
    pub fn compute_save(
        &mut self,
        editor: &mut dyn EditorHandle,
        index: &dyn NotesIndex,
    ) -> Option<SaveOp> {
        let id = self.current_id.clone()?; // no note loaded → never write
        let content = editor.content()?; // editor gone → None, never Some("")

        let trimmed = self.title.trim();
        let new_title = if trimmed.is_empty() {
            FALLBACK_TITLE.to_string()
        } else {
            trimmed.to_string()
        };

        // A blocking title issue (anything but `empty`, which the fallback
        // covers) surfaces inline and aborts the write.
        if let Some(issue) = validate_title(&new_title)
            .iter()
            .find(|i| i.kind != FilenameIssueKind::Empty)
        {
            self.title_warning = Some(issue.message.clone());
            return None;
        }

        let folder = split_id(&id).0;
        let new_id = make_id(&folder, &new_title);

        // DIRTY-GUARD: only write when title or content actually changed.
        if new_title == self.saved_title && content == self.saved_content {
            return None;
        }

        // A collision with another note blocks the save (the warning was raised
        // as the user typed).
        if self.is_duplicate(&new_title, index) {
            return None;
        }

        Some(if new_id == id {
            SaveOp::Write {
                id,
                content,
                title: new_title,
            }
        } else {
            SaveOp::Rename {
                from: id,
                want_id: new_id,
                content,
                title: new_title,
            }
        })
    }

    /// Whether the live editor holds uncommitted edits — the EXACT comparison
    /// the DIRTY-GUARD in [`compute_save`](Self::compute_save) makes (content or
    /// the normalized title diverged from the last-saved snapshot), factored out
    /// so the external-delete path can decide whether a draft must be preserved
    /// WITHOUT a title-validity/duplicate gate masking real unsaved content. A
    /// gone editor (`None`) has nothing to preserve → not dirty.
    pub fn is_dirty(&self, editor: &mut dyn EditorHandle) -> bool {
        let Some(content) = editor.content() else {
            return false;
        };
        let trimmed = self.title.trim();
        let new_title = if trimmed.is_empty() {
            FALLBACK_TITLE
        } else {
            trimmed
        };
        content != self.saved_content || new_title != self.saved_title.as_str()
    }

    // ── Single-flight (SINGLE-FLIGHT) ──

    /// Compute a save and, respecting single-flight, either hand it back to run
    /// now (`Some`) or queue it as the one follow-up (`None`). A `None` with
    /// nothing queued means there was nothing to write.
    pub fn request_save(
        &mut self,
        editor: &mut dyn EditorHandle,
        index: &dyn NotesIndex,
    ) -> Option<SaveOp> {
        let op = self.compute_save(editor, index)?;
        if self.in_flight {
            // Overwrites any prior queued op → still exactly one follow-up.
            self.pending_op = Some(op);
            return None;
        }
        self.in_flight = true;
        Some(op)
    }

    /// Apply a completed save's on-disk result: advance snapshots, note whether
    /// the id changed, clear the in-flight flag, and surface the single queued
    /// follow-up (if any) to run next.
    pub fn complete_save(
        &mut self,
        op: &SaveOp,
        final_id: String,
        final_title: String,
        final_content: String,
    ) -> CompleteResult {
        let old = op.source_id().to_string();
        let renamed = if old != final_id {
            Some((old.clone(), final_id.clone()))
        } else {
            None
        };
        // Only advance the session's own state if it still points at the note we
        // saved. A note switch (or external rename) mid-write moved on, so the
        // completed note's title/content must not clobber the now-open note.
        let applied = self.current_id.as_deref() == Some(old.as_str());
        if applied {
            self.current_id = Some(final_id.clone());
            self.title = final_title.clone();
            self.saved_title = final_title;
            self.saved_content = final_content;
            self.title_warning = None;
        }
        self.in_flight = false;
        let next_op = self.pending_op.take();
        if next_op.is_some() {
            self.in_flight = true;
        }
        CompleteResult {
            renamed,
            next_op,
            applied,
        }
    }

    /// A save failed: clear in-flight + drop the queued op so we don't spin
    /// (the next real edit reschedules).
    pub fn fail_save(&mut self) {
        self.in_flight = false;
        self.pending_op = None;
    }

    // ── Test-only inspection ──

    #[cfg(test)]
    fn in_flight(&self) -> bool {
        self.in_flight
    }

    #[cfg(test)]
    fn has_pending(&self) -> bool {
        self.pending_op.is_some()
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// gpui entity
// ─────────────────────────────────────────────────────────────────────────────

use gpui::{prelude::*, App, Context, Entity, EventEmitter, SharedString, Timer, WeakEntity};

use crate::services::search::SearchService;
use crate::services::vault;
use crate::services::watcher::SuppressionMap;
use crate::store::notes::NotesStore;
use crate::ui::text_input::{InputEvent, TextInput};
use futo_notes_editor::{AdoptOutcome, EditorEvent, MarkdownEditor};
use std::time::Duration;

/// Events the workspace subscribes to. The session owns the note-domain side of
/// a save (disk write, `NotesStore`, search), and emits these for the concerns
/// the workspace orchestrates: tab remapping (`Renamed`, mirrors the TS
/// `onNoteRenamed` callback), opening + focusing a freshly-created note, toasts,
/// and returning focus to the editor body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionEvent {
    /// A save changed the note id — the workspace remaps tabs / `loaded_note`.
    Renamed { from: String, to: String },
    /// A `create_and_open` finished — the workspace opens the id + focuses body.
    OpenCreated { id: String },
    /// Surface a message to the toast layer.
    Toast(String),
    /// Return focus to the editor body (e.g. Enter in the title field).
    FocusEditor,
    /// A local save (content write OR title rename) landed on disk — the
    /// workspace signals the sync bridge's write-once auto-push (`note_changed`)
    /// so the edit propagates to peers (~1s, debounced). No-op when not
    /// connected. Mirrors the desktop `notifySavedV2` hook.
    Saved,
}

/// Adapter making the shared `Entity<MarkdownEditor>` speak [`EditorHandle`].
/// Holds a `WeakEntity` so a dead editor read is `None` (SAVE-LIVENESS), and
/// borrows the `App` for the duration of one core call.
struct RealEditor<'a> {
    weak: WeakEntity<MarkdownEditor>,
    app: &'a mut App,
    wants_focus: bool,
}

impl<'a> RealEditor<'a> {
    fn new(weak: WeakEntity<MarkdownEditor>, app: &'a mut App) -> Self {
        RealEditor {
            weak,
            app,
            wants_focus: false,
        }
    }
}

impl EditorHandle for RealEditor<'_> {
    fn content(&mut self) -> Option<String> {
        self.weak.upgrade().map(|e| e.read(&*self.app).text())
    }

    fn set_content(&mut self, text: &str) {
        if let Some(e) = self.weak.upgrade() {
            e.update(&mut *self.app, |ed, cx| ed.set_content(text, cx));
        }
    }

    fn focus(&mut self) {
        // Focus needs a `Window`, which isn't in scope here; defer to the
        // workspace via `SessionEvent::FocusEditor` (see `with_editor`).
        self.wants_focus = true;
    }
}

/// A `NotesIndex` over an owned id snapshot (so no `NotesStore` borrow is held
/// across the entity's own `&mut` mutations).
struct SetIndex<'a>(&'a std::collections::HashSet<String>);

impl NotesIndex for SetIndex<'_> {
    fn contains_id(&self, id: &str) -> bool {
        self.0.contains(id)
    }
}

/// The gpui note session entity.
pub struct EditorSession {
    core: SessionCore,
    editor: WeakEntity<MarkdownEditor>,
    title_input: Entity<TextInput>,
    notes: Entity<NotesStore>,
    search: SearchService,
    suppressions: SuppressionMap,
    /// Bumped on every (re)schedule / flush so a stale debounce timer no-ops.
    save_timer_generation: u64,
    /// Bumped on every forbidden-char warning so a stale auto-hide no-ops.
    warning_timer_generation: u64,
}

impl EventEmitter<SessionEvent> for EditorSession {}

impl EditorSession {
    pub fn new(
        editor: Entity<MarkdownEditor>,
        title_input: Entity<TextInput>,
        notes: Entity<NotesStore>,
        search: SearchService,
        suppressions: SuppressionMap,
        cx: &mut Context<Self>,
    ) -> Self {
        // Body edits schedule a save; body focus flushes a pending title save.
        // Other editor events (wikilink/url open — M-E4 shell work) are ignored
        // by the session.
        cx.subscribe(&editor, |this, _, event: &EditorEvent, cx| match event {
            EditorEvent::ContentChanged => this.on_editor_content_changed(cx),
            EditorEvent::FocusChanged(true) => this.flush_save(cx),
            _ => {}
        })
        .detach();

        // Title field edits + Enter/submit.
        cx.subscribe(&title_input, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Changed => this.on_title_changed(cx),
            InputEvent::Submitted => cx.emit(SessionEvent::FocusEditor),
            InputEvent::Cancelled | InputEvent::Blurred => {}
        })
        .detach();

        EditorSession {
            core: SessionCore::new(),
            editor: editor.downgrade(),
            title_input,
            notes,
            search,
            suppressions,
            save_timer_generation: 0,
            warning_timer_generation: 0,
        }
    }

    // ── Public getters (for `editor_host` rendering) ──

    pub fn title_input(&self) -> &Entity<TextInput> {
        &self.title_input
    }

    pub fn title_warning(&self) -> Option<SharedString> {
        self.core
            .title_warning()
            .map(|s| SharedString::from(s.to_string()))
    }

    // ── Editor bridge ──

    /// Run `f` with a live [`EditorHandle`] over the shared editor, then honor a
    /// focus request by emitting [`SessionEvent::FocusEditor`] (the workspace
    /// owns the `Window` needed to actually focus).
    fn with_editor<R>(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut SessionCore, &mut dyn EditorHandle) -> R,
    ) -> R {
        let weak = self.editor.clone();
        let (result, wants_focus) = {
            let mut adapter = RealEditor::new(weak, cx);
            let result = f(&mut self.core, &mut adapter);
            (result, adapter.wants_focus)
        };
        if wants_focus {
            cx.emit(SessionEvent::FocusEditor);
        }
        result
    }

    fn index_snapshot(&self, cx: &Context<Self>) -> std::collections::HashSet<String> {
        self.notes
            .read(cx)
            .notes()
            .iter()
            .map(|n| n.id.clone())
            .collect()
    }

    // ── Load ──

    /// Load `id` into the editor (or clear to no-note when `None`), restoring
    /// `sel`. Never awaited before render; the read runs on the background
    /// executor and applies behind the load-generation guard.
    pub fn load_note(
        &mut self,
        id: Option<String>,
        sel: Option<(usize, usize)>,
        focus: bool,
        cx: &mut Context<Self>,
    ) {
        let generation = self.core.begin_load();
        // Cancel any armed debounce for the outgoing note (its edit was already
        // flushed by the boundary that called us).
        self.save_timer_generation += 1;

        let Some(id) = id else {
            self.with_editor(cx, |core, ed| core.clear_note(ed));
            self.title_input.update(cx, |t, cx| t.set_content("", cx));
            cx.notify();
            return;
        };

        let read_id = id.clone();
        cx.spawn(async move |this, cx| {
            let content = cx
                .background_spawn(async move { vault::read_note(&read_id) })
                .await;
            this.update(cx, |session, cx| {
                if !session.core.is_current_generation(generation) {
                    return; // a newer load superseded this read
                }
                match content {
                    Ok(text) => {
                        let title = split_id(&id).1;
                        session.with_editor(cx, |core, ed| {
                            core.apply_loaded(generation, &id, &text, &title, ed, focus)
                        });
                        session
                            .title_input
                            .update(cx, |t, cx| t.set_content(title, cx));
                        if let Some((a, b)) = sel {
                            if let Some(editor) = session.editor.upgrade() {
                                editor.update(cx, |ed, cx| ed.set_selection(a, b, cx));
                            }
                        }
                        cx.notify();
                    }
                    Err(err) => {
                        session.core.finish_loading();
                        cx.emit(SessionEvent::Toast(format!("Could not open note: {err}")));
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    // ── Save scheduling + execution ──

    fn on_editor_content_changed(&mut self, cx: &mut Context<Self>) {
        if self.core.on_content_changed() {
            self.schedule_save(SaveKind::Body, cx);
        }
    }

    fn schedule_save(&mut self, kind: SaveKind, cx: &mut Context<Self>) {
        self.save_timer_generation += 1;
        let generation = self.save_timer_generation;
        let delay = Duration::from_millis(kind.debounce_ms());
        cx.spawn(async move |this, cx| {
            Timer::after(delay).await;
            this.update(cx, |session, cx| {
                if session.save_timer_generation == generation {
                    session.run_save(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// Compute + (single-flight) launch a save on the background executor.
    fn run_save(&mut self, cx: &mut Context<Self>) {
        let ids = self.index_snapshot(cx);
        let op = self.with_editor(cx, |core, ed| core.request_save(ed, &SetIndex(&ids)));
        if let Some(op) = op {
            self.exec_op(op, cx);
        }
    }

    fn exec_op(&mut self, op: SaveOp, cx: &mut Context<Self>) {
        let suppressions = self.suppressions.clone();
        let bg_op = op.clone();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { run_op(&suppressions, &bg_op) })
                .await;
            this.update(cx, |session, cx| session.after_save(op, result, cx))
                .ok();
        })
        .detach();
    }

    fn after_save(
        &mut self,
        op: SaveOp,
        result: Result<(futo_notes_model::NoteMetadata, String), String>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok((meta, content)) => {
                let complete =
                    self.core
                        .complete_save(&op, meta.id.clone(), meta.title.clone(), content);
                // Sync the field to the final (possibly collision-suffixed)
                // title — but only if this save is for the note still open (a
                // stale completion must not overwrite the current note's field).
                if complete.applied {
                    let final_title = meta.title.clone();
                    self.title_input.update(cx, |t, cx| {
                        if t.content() != final_title {
                            t.set_content(final_title.clone(), cx);
                        }
                    });
                }
                match &complete.renamed {
                    Some((from, to)) => {
                        self.notes.update(cx, |n, cx| n.rename(from, meta.clone(), cx));
                        self.search
                            .notify_renamed(format!("{from}.md"), format!("{to}.md"));
                        cx.emit(SessionEvent::Renamed {
                            from: from.clone(),
                            to: to.clone(),
                        });
                    }
                    None => {
                        let rel = format!("{}.md", meta.id);
                        self.notes.update(cx, |n, cx| n.upsert(meta.clone(), cx));
                        self.search.notify_changed(rel);
                    }
                }
                // Local edit landed on disk → nudge the sync auto-push.
                cx.emit(SessionEvent::Saved);
                cx.notify();
                if let Some(next) = complete.next_op {
                    self.exec_op(next, cx);
                }
            }
            Err(err) => {
                self.core.fail_save();
                cx.emit(SessionEvent::Toast(format!("Save failed: {err}")));
            }
        }
    }

    // ── Title editing ──

    fn on_title_changed(&mut self, cx: &mut Context<Self>) {
        let raw = self.title_input.read(cx).content().to_string();
        let ids = self.index_snapshot(cx);
        let edit = self.core.edit_title(&raw, &SetIndex(&ids));
        if let Some(cleaned) = edit.override_field {
            self.title_input.update(cx, |t, cx| t.set_content(cleaned, cx));
        }
        if edit.forbidden {
            self.schedule_warning_clear(cx);
        }
        // A title edit debounces into a rename via the aggressive 10s timer.
        self.schedule_save(SaveKind::Title, cx);
        cx.notify();
    }

    fn schedule_warning_clear(&mut self, cx: &mut Context<Self>) {
        self.warning_timer_generation += 1;
        let generation = self.warning_timer_generation;
        cx.spawn(async move |this, cx| {
            Timer::after(Duration::from_millis(2000)).await;
            this.update(cx, |session, cx| {
                if session.warning_timer_generation == generation {
                    session.core.clear_forbidden_warning();
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    // ── Boundary flushes (FLUSH-ON-BOUNDARY) ──

    /// Cancel the debounce and save any pending edit on the background executor.
    /// Used on tab / note switch (the outgoing note's edit is captured — id +
    /// content — synchronously, so a following `load_note` can't corrupt it).
    pub fn flush_save(&mut self, cx: &mut Context<Self>) {
        self.save_timer_generation += 1;
        self.run_save(cx);
    }

    /// Synchronous flush for app quit / window close: cancel the debounce and
    /// write any pending edit inline (blocking a boundary on one small atomic
    /// write is fine, and guarantees the bytes land before the process exits).
    pub fn flush_blocking(&mut self, cx: &mut Context<Self>) {
        self.save_timer_generation += 1;
        let ids = self.index_snapshot(cx);
        let op = self.with_editor(cx, |core, ed| core.compute_save(ed, &SetIndex(&ids)));
        let Some(op) = op else {
            return;
        };
        let suppressions = self.suppressions.clone();
        if let Ok((meta, content)) = run_op(&suppressions, &op) {
            let complete =
                self.core
                    .complete_save(&op, meta.id.clone(), meta.title.clone(), content);
            match &complete.renamed {
                Some((from, to)) => {
                    self.notes.update(cx, |n, cx| n.rename(from, meta.clone(), cx));
                    self.search
                        .notify_renamed(format!("{from}.md"), format!("{to}.md"));
                    cx.emit(SessionEvent::Renamed {
                        from: from.clone(),
                        to: to.clone(),
                    });
                }
                None => {
                    self.notes.update(cx, |n, cx| n.upsert(meta.clone(), cx));
                    self.search.notify_changed(format!("{}.md", meta.id));
                }
            }
            cx.emit(SessionEvent::Saved);
        }
    }

    /// Cancel any pending/in-flight save and clear the session (settings
    /// full-reset: the vault is being wiped, so persisting would resurrect a
    /// just-deleted file). Satisfies the flush-on-boundary intent — no pending
    /// save survives the reset — without recreating content.
    pub fn cancel_and_clear(&mut self, cx: &mut Context<Self>) {
        self.save_timer_generation += 1;
        self.core.discard();
        self.with_editor(cx, |core, ed| core.clear_note(ed));
        self.title_input.update(cx, |t, cx| t.set_content("", cx));
        cx.notify();
    }

    /// The note currently loaded in the editor, if any (the sync controller
    /// uses this to decide whether a peer update targets the open note).
    pub fn current_note_id(&self) -> Option<String> {
        self.core.current_id().map(str::to_string)
    }

    /// Adopt a peer edit to note `id` into the OPEN editor (the sync/watcher
    /// clean-adopt path). No-op unless `id` is the open note. Routes through the
    /// editor's `apply_external_content`, which:
    ///   - REFUSES (returns `SkippedDirty`) when the live draft has diverged
    ///     from the last-saved base — a dirty draft always wins (sync.md);
    ///   - applies a minimal-diff `EditSource::External` transaction (history
    ///     rebased, caret/scroll preserved, NO `ContentChanged` echo);
    ///   - defers while an IME composition is active (retried on unmark).
    /// On a clean adopt the last-saved snapshot is advanced so the dirty-guard
    /// doesn't then treat the adopted content as an unsaved edit.
    pub fn adopt_external(&mut self, id: &str, content: &str, cx: &mut Context<Self>) -> AdoptOutcome {
        if self.core.current_id() != Some(id) {
            return AdoptOutcome::SkippedDirty;
        }
        let base = self.core.saved_content().to_string();
        let Some(editor) = self.editor.upgrade() else {
            return AdoptOutcome::SkippedDirty;
        };
        let outcome = editor.update(cx, |ed, cx| ed.apply_external_content(content, &base, cx));
        if outcome == AdoptOutcome::Adopted {
            self.core.adopt_content(content);
            cx.notify();
        }
        outcome
    }

    // ── External mutations (watcher) ──

    /// The open note was unlinked externally (watcher Unlink / sync peer
    /// delete). DIRTY-GUARD: when the draft has uncommitted edits, KEEP it and
    /// re-arm a save so the next write re-creates the file (Tauri parity — a
    /// local edit wins over an external delete), toasting so it's visible; when
    /// the draft is clean, discard the pending save + blank the buffer as
    /// before. Returns `true` when the draft was KEPT — the caller must then
    /// leave the store/tab/search row alone (the pending re-save re-materializes
    /// it) so a reload can't clobber the kept draft.
    pub fn note_unlinked(&mut self, id: &str, cx: &mut Context<Self>) -> bool {
        match self.with_editor(cx, |core, ed| core.note_unlinked(id, ed)) {
            UnlinkOutcome::KeptDirty => {
                // Re-arm a body save so the deleted file is re-created promptly
                // (the original debounce timer may already have fired / the edit
                // been flushed-then-deleted). A no-op if nothing actually changed.
                self.schedule_save(SaveKind::Body, cx);
                cx.emit(SessionEvent::Toast(
                    "This note was deleted elsewhere — your unsaved changes will be re-saved."
                        .to_string(),
                ));
                cx.notify();
                true
            }
            UnlinkOutcome::Cleared => {
                // Cancel the outgoing debounce so a fired timer can't recreate it.
                self.save_timer_generation += 1;
                self.title_input.update(cx, |t, cx| t.set_content("", cx));
                cx.notify();
                false
            }
            UnlinkOutcome::NotOpen => false,
        }
    }

    /// The open note was renamed externally (watcher rename / folder move): the
    /// session's id follows so a pending save writes to the new path.
    pub fn apply_external_rename(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        if self.core.current_id() != Some(from) {
            return;
        }
        let new_title = split_id(to).1;
        self.core.apply_external_rename(from, to, &new_title);
        self.title_input
            .update(cx, |t, cx| t.set_content(new_title, cx));
        cx.notify();
    }

    // ── New-note flow ──

    /// Create an "Untitled" note in `folder` (`""` = vault root) and ask the
    /// workspace to open + focus it (desktop keeps body focus — list.md). The
    /// disk create runs on the background executor; the collision-resolved id is
    /// upserted + reindexed, then surfaced via [`SessionEvent::OpenCreated`].
    /// Designed to be reusable by the wikilink-to-missing create path (later).
    pub fn create_and_open(&mut self, folder: String, cx: &mut Context<Self>) {
        let suppressions = self.suppressions.clone();
        cx.spawn(async move |this, cx| {
            let created = cx
                .background_spawn(async move { vault::create_note(&suppressions, &folder) })
                .await;
            this.update(cx, |session, cx| match created {
                Ok(meta) => {
                    let id = meta.id.clone();
                    let rel = format!("{id}.md");
                    session.notes.update(cx, |n, cx| n.upsert(meta, cx));
                    session.search.notify_changed(rel);
                    cx.emit(SessionEvent::OpenCreated { id });
                }
                Err(err) => {
                    cx.emit(SessionEvent::Toast(format!("Could not create note: {err}")));
                }
            })
            .ok();
        })
        .detach();
    }
}

/// Execute one [`SaveOp`] on the background executor (suppression-first). For a
/// rename, move + relink first, then write the latest content to the final id.
/// Returns fresh metadata (for the optimistic store update) + the content
/// written (for the snapshot).
fn run_op(
    suppressions: &SuppressionMap,
    op: &SaveOp,
) -> Result<(futo_notes_model::NoteMetadata, String), String> {
    match op {
        SaveOp::Write { id, content, .. } => {
            let meta = vault::write_note(suppressions, id, content)?;
            Ok((meta, content.clone()))
        }
        SaveOp::Rename {
            from,
            want_id,
            content,
            ..
        } => {
            let renamed = vault::rename_note(suppressions, from, want_id)?;
            // Write the latest editor content to the final (collision-resolved) id.
            let meta = vault::write_note(suppressions, &renamed.id, content)?;
            Ok((meta, content.clone()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    // ── Test doubles ──

    /// A fake editor. `content` is `None` when `gone` (simulating a dead
    /// `WeakEntity`) — the save-liveness case.
    struct FakeEditor {
        text: String,
        gone: bool,
        focus_count: usize,
    }

    impl FakeEditor {
        fn new() -> Self {
            FakeEditor {
                text: String::new(),
                gone: false,
                focus_count: 0,
            }
        }

        fn set_text(&mut self, t: &str) {
            self.text = t.to_string();
        }
    }

    impl EditorHandle for FakeEditor {
        fn content(&mut self) -> Option<String> {
            if self.gone {
                None
            } else {
                Some(self.text.clone())
            }
        }
        fn set_content(&mut self, text: &str) {
            self.text = text.to_string();
        }
        fn focus(&mut self) {
            self.focus_count += 1;
        }
    }

    struct FakeIndex(HashSet<String>);

    impl FakeIndex {
        fn with(ids: &[&str]) -> Self {
            FakeIndex(ids.iter().map(|s| s.to_string()).collect())
        }
    }

    impl NotesIndex for FakeIndex {
        fn contains_id(&self, id: &str) -> bool {
            self.0.contains(id)
        }
    }

    /// Load `id` with `content` (title = leaf) into `core`/`ed`.
    fn load(core: &mut SessionCore, ed: &mut FakeEditor, id: &str, content: &str) {
        let g = core.begin_load();
        let title = split_id(id).1;
        core.apply_loaded(g, id, content, &title, ed, false);
    }

    // ── Invariant 1: SAVE-LIVENESS ──

    #[test]
    fn liveness_no_note_never_writes() {
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        let idx = FakeIndex::with(&[]);
        // No note loaded → compute yields None (never Some("")).
        assert_eq!(core.compute_save(&mut ed, &idx), None);
    }

    #[test]
    fn liveness_dead_editor_never_writes() {
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        let idx = FakeIndex::with(&["a"]);
        load(&mut core, &mut ed, "a", "hello");
        ed.set_text("changed");
        ed.gone = true; // WeakEntity upgrade fails
        // Editor gone → None, and crucially NOT Some(Write{ content: "" }).
        assert_eq!(core.compute_save(&mut ed, &idx), None);
    }

    #[test]
    fn liveness_empty_content_is_a_valid_write_not_none() {
        // Distinguishes "editor gone" (None) from "note legitimately empty"
        // (Some(Write{ content: "" })) — the latter must persist.
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        let idx = FakeIndex::with(&["a"]);
        load(&mut core, &mut ed, "a", "hello");
        ed.set_text(""); // user cleared the note
        let op = core.compute_save(&mut ed, &idx).expect("empty note writes");
        assert_eq!(
            op,
            SaveOp::Write {
                id: "a".into(),
                content: "".into(),
                title: "a".into()
            }
        );
    }

    // ── Invariant 2: RENAME-SAFETY ──

    #[test]
    fn rename_safety_body_save_targets_current_id_at_fire() {
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        let idx = FakeIndex::with(&["a"]);
        load(&mut core, &mut ed, "a", "x");
        // A body edit is pending (would fire later).
        ed.set_text("x2");
        // A rename lands BEFORE the save fires: current id becomes "b".
        core.apply_external_rename("a", "b", "b");
        // Firing the save now re-reads the CURRENT id → writes to "b", not "a".
        let op = core.compute_save(&mut ed, &idx).expect("dirty → write");
        assert_eq!(op.target_id(), "b");
        assert!(matches!(op, SaveOp::Write { .. }));
    }

    // ── Invariant 3: ECHO-FREEDOM ──

    #[test]
    fn echo_freedom_content_changed_ignored_while_loading() {
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        let g = core.begin_load(); // loading = true
                                   // The programmatic set_content's (hypothetical) change is ignored.
        assert!(!core.on_content_changed());
        core.apply_loaded(g, "a", "x", "a", &mut ed, false); // loading = false
                                                             // A real post-load edit schedules a save.
        assert!(core.on_content_changed());
    }

    #[test]
    fn echo_freedom_stale_load_result_is_dropped() {
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        let stale = core.begin_load();
        let _fresh = core.begin_load(); // supersedes `stale`
        core.apply_loaded(stale, "old", "old body", "old", &mut ed, false);
        // The stale read did not apply.
        assert_eq!(core.current_id(), None);
        assert!(core.is_loading());
    }

    // ── Invariant 4: SINGLE-FLIGHT ──

    #[test]
    fn single_flight_change_during_flight_queues_exactly_one() {
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        let idx = FakeIndex::with(&["a"]);
        load(&mut core, &mut ed, "a", "x");

        // First save starts.
        ed.set_text("v1");
        let op1 = core.request_save(&mut ed, &idx).expect("starts");
        assert!(core.in_flight());

        // THREE changes during flight → still exactly one queued follow-up.
        ed.set_text("v2");
        assert!(core.request_save(&mut ed, &idx).is_none());
        ed.set_text("v3");
        assert!(core.request_save(&mut ed, &idx).is_none());
        ed.set_text("v4");
        assert!(core.request_save(&mut ed, &idx).is_none());
        assert!(core.has_pending());

        // Completing the first surfaces exactly one follow-up (the latest, v4).
        let done = core.complete_save(&op1, "a".into(), "a".into(), "v1".into());
        let next = done.next_op.expect("one follow-up");
        assert_eq!(next.content(), "v4");
        assert!(core.in_flight());

        // Completing that one leaves nothing queued.
        let done2 = core.complete_save(&next, "a".into(), "a".into(), "v4".into());
        assert!(done2.next_op.is_none());
        assert!(!core.in_flight());
    }

    // ── Invariant 5: FLUSH-ON-BOUNDARY ──

    #[test]
    fn flush_persists_pending_edit_then_is_clean() {
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        let idx = FakeIndex::with(&["a"]);
        load(&mut core, &mut ed, "a", "x");
        ed.set_text("y");
        // A flush computes + runs the pending edit.
        let op = core.request_save(&mut ed, &idx).expect("pending edit written");
        assert_eq!(op.content(), "y");
        core.complete_save(&op, "a".into(), "a".into(), "y".into());
        // A second flush with no further change is a no-op (dirty guard).
        assert!(core.request_save(&mut ed, &idx).is_none());
    }

    // ── Invariant 6: DIRTY-GUARD ──

    #[test]
    fn dirty_guard_clean_note_never_writes() {
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        let idx = FakeIndex::with(&["a"]);
        load(&mut core, &mut ed, "a", "x");
        // No change since load → nothing to write.
        assert!(core.compute_save(&mut ed, &idx).is_none());
        // Change → writes; then clean again → no write.
        ed.set_text("z");
        let op = core.compute_save(&mut ed, &idx).expect("dirty");
        core.complete_save(&op, "a".into(), "a".into(), "z".into());
        assert!(core.compute_save(&mut ed, &idx).is_none());
    }

    // ── Watcher: external change to the open note (BUG-1) ──

    #[test]
    fn external_change_clean_draft_adopts_and_advances_snapshot_without_writing() {
        // BUG-1: an external filesystem change to the OPEN note is routed
        // through adopt_external. A CLEAN draft (buffer == last-saved base)
        // adopts the external body: the buffer updates, the saved snapshot
        // advances, and NO save is produced (the adopted content is the new
        // base, never written back).
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        let idx = FakeIndex::with(&["a"]);
        load(&mut core, &mut ed, "a", "x");
        assert!(core.adopt_external("a", "external body", &mut ed));
        assert_eq!(ed.text, "external body", "clean draft adopts external content");
        assert_eq!(core.saved_content(), "external body", "snapshot advanced");
        // The adopted content is the new base → nothing to write.
        assert!(core.compute_save(&mut ed, &idx).is_none());
    }

    #[test]
    fn external_change_dirty_draft_is_kept_and_save_still_fires_once() {
        // BUG-1: a DIRTY draft (edited within the debounce window) must be KEPT
        // when an external change arrives — the adopt is REFUSED — so the
        // pending save still fires exactly once and writes the LOCAL draft
        // (never clobbered by, and never clobbering, the external base).
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        let idx = FakeIndex::with(&["a"]);
        load(&mut core, &mut ed, "a", "x");
        ed.set_text("y"); // dirty draft
        // External change arrives: adopt refused (draft diverged from base).
        assert!(!core.adopt_external("a", "external body", &mut ed));
        assert_eq!(ed.text, "y", "dirty draft kept, external content not applied");
        assert_eq!(core.saved_content(), "x", "snapshot not advanced on refusal");
        assert!(!core.in_flight());
        // The pending save fires exactly once and writes the local draft.
        let op = core.request_save(&mut ed, &idx).expect("fires once");
        assert_eq!(op.content(), "y");
        core.complete_save(&op, "a".into(), "a".into(), "y".into());
        assert!(!core.has_pending());
        assert!(core.request_save(&mut ed, &idx).is_none());
    }

    #[test]
    fn adopt_external_ignores_a_change_to_a_different_note() {
        // An external change to a note that isn't the open one is a no-op.
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        load(&mut core, &mut ed, "a", "x");
        assert!(!core.adopt_external("b", "other body", &mut ed));
        assert_eq!(ed.text, "x", "open note buffer untouched");
        assert_eq!(core.saved_content(), "x");
    }

    // ── Watcher / sync: external delete of the open note (BUG-2) ──

    #[test]
    fn unlink_dirty_draft_is_kept_and_save_still_queued() {
        // BUG-2: an external delete of the open note WITH unsaved edits must
        // KEEP the draft (no clear/discard) so the queued save re-creates the
        // file — unsaved edits are never silently discarded.
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        let idx = FakeIndex::with(&["a"]);
        load(&mut core, &mut ed, "a", "x");
        ed.set_text("unsaved edit"); // dirty draft
        assert_eq!(core.note_unlinked("a", &mut ed), UnlinkOutcome::KeptDirty);
        // Draft preserved: buffer + current note intact.
        assert_eq!(ed.text, "unsaved edit");
        assert_eq!(core.current_id(), Some("a"));
        // The save is still computable → re-creates the file on next fire.
        let op = core.compute_save(&mut ed, &idx).expect("dirty draft re-saves");
        assert_eq!(op.content(), "unsaved edit");
        assert_eq!(op.target_id(), "a");
    }

    #[test]
    fn unlink_clean_draft_clears_the_buffer() {
        // BUG-2: an external delete of a CLEAN open note clears the session +
        // blanks the buffer (nothing to preserve).
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        load(&mut core, &mut ed, "a", "x");
        // No edits since load → clean.
        assert_eq!(core.note_unlinked("a", &mut ed), UnlinkOutcome::Cleared);
        assert_eq!(core.current_id(), None);
        assert_eq!(ed.text, "");
    }

    #[test]
    fn unlink_of_a_different_note_leaves_the_open_draft_untouched() {
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        load(&mut core, &mut ed, "a", "x");
        ed.set_text("y");
        assert_eq!(core.note_unlinked("b", &mut ed), UnlinkOutcome::NotOpen);
        assert_eq!(core.current_id(), Some("a"));
        assert_eq!(ed.text, "y");
    }

    #[test]
    fn unlink_dirty_by_title_only_is_kept() {
        // A pending RENAME (title changed, body unchanged) is also uncommitted
        // work — a delete must keep it, not blank the buffer.
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        let idx = FakeIndex::with(&["a"]);
        load(&mut core, &mut ed, "a", "x");
        core.edit_title("renamed", &idx); // body still == base
        assert_eq!(core.note_unlinked("a", &mut ed), UnlinkOutcome::KeptDirty);
        assert_eq!(core.current_id(), Some("a"));
        assert_eq!(ed.text, "x");
    }

    // ── Title editing ──

    #[test]
    fn title_edit_strips_forbidden_and_warns() {
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        let idx = FakeIndex::with(&["a"]);
        load(&mut core, &mut ed, "a", "x");
        let edit = core.edit_title("bad/name", &idx);
        assert_eq!(edit.override_field.as_deref(), Some("badname"));
        assert!(edit.forbidden);
        assert_eq!(core.title(), "badname");
        assert_eq!(core.title_warning(), Some(FORBIDDEN_TITLE_WARNING));
        core.clear_forbidden_warning();
        assert_eq!(core.title_warning(), None);
    }

    #[test]
    fn title_edit_warns_on_duplicate() {
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        // Two notes exist; editing note "a" to collide with "b".
        let idx = FakeIndex::with(&["a", "b"]);
        load(&mut core, &mut ed, "a", "x");
        core.edit_title("b", &idx);
        assert_eq!(core.title_warning(), Some(DUPLICATE_TITLE_WARNING));
        // Renaming to a free name clears the warning.
        core.edit_title("c", &idx);
        assert_eq!(core.title_warning(), None);
    }

    #[test]
    fn duplicate_title_blocks_save() {
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        let idx = FakeIndex::with(&["a", "b"]);
        load(&mut core, &mut ed, "a", "x");
        // Try to rename "a" → "b" (already taken): no SaveOp produced.
        core.edit_title("b", &idx);
        assert!(core.compute_save(&mut ed, &idx).is_none());
    }

    #[test]
    fn title_change_produces_rename_op_in_same_folder() {
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        let idx = FakeIndex::with(&["Work/a"]);
        load(&mut core, &mut ed, "Work/a", "x");
        core.edit_title("renamed", &idx);
        let op = core.compute_save(&mut ed, &idx).expect("title changed");
        assert_eq!(
            op,
            SaveOp::Rename {
                from: "Work/a".into(),
                want_id: "Work/renamed".into(),
                content: "x".into(),
                title: "renamed".into(),
            }
        );
    }

    #[test]
    fn empty_title_falls_back_to_untitled() {
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        let idx = FakeIndex::with(&["a"]);
        load(&mut core, &mut ed, "a", "x");
        // Blank the title and change content so there is something to write.
        core.edit_title("   ", &idx);
        ed.set_text("y");
        let op = core.compute_save(&mut ed, &idx).expect("dirty");
        // Title normalizes to "Untitled" → id becomes "Untitled".
        assert_eq!(op.target_id(), "Untitled");
    }

    #[test]
    fn apply_loaded_focus_flag_focuses_editor() {
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        let g = core.begin_load();
        core.apply_loaded(g, "a", "x", "a", &mut ed, true);
        assert_eq!(ed.focus_count, 1);
    }

    #[test]
    fn complete_save_reports_rename_and_advances_snapshot() {
        let mut core = SessionCore::new();
        let mut ed = FakeEditor::new();
        let idx = FakeIndex::with(&["a"]);
        load(&mut core, &mut ed, "a", "x");
        core.edit_title("b", &idx);
        let op = core.compute_save(&mut ed, &idx).expect("rename");
        let done = core.complete_save(&op, "b".into(), "b".into(), "x".into());
        assert_eq!(done.renamed, Some(("a".to_string(), "b".to_string())));
        assert_eq!(core.current_id(), Some("b"));
        // Now clean.
        assert!(core.compute_save(&mut ed, &idx).is_none());
    }
}

//! Root view: the tab strip, then sidebar + main pane (For-You feed when the
//! active tab has no note, editor otherwise), plus the toast / confirm-dialog
//! overlays.
//!
//! M2 landed: multi-tab (`Tabs`/`TabsState`), the tab strip, keyboard
//! shortcuts (tabs.md), a resizable/collapsible sidebar, and per-vault session
//! persistence (`gpui-session.json`) with one-shot `.app-config.json`
//! migration. Note *saving* still lands in M3; per-tab **scroll** restore is a
//! no-op pending an editor-crate accessor (see the module notes below).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use crate::paths;
use crate::persist;
use crate::persist::session::SessionEntry;
use crate::services::editor_bridge::{NotesSnapshot, ShellImageStore, ShellNotesProvider};
use crate::services::sync_bridge::{SyncBridge, SyncCreds};
use crate::services::watcher::{self, FsEvent, SuppressionMap};
use crate::services::{crash, vault};
use crate::store::dialogs::DialogState;
use crate::store::editor_session::{EditorSession, SessionEvent};
use crate::store::notes::{NotesEvent, NotesStore};
use crate::store::search::SearchController;
use crate::store::settings::{validate_server_url, SettingsState};
use crate::store::sync::{SyncController, SyncControllerEvent};
use crate::store::tabs::{OpenMode, Tabs, TabViewState, TabsState, NEW};
use crate::store::toasts::ToastState;
use crate::theme::{apply_theme_mode, Theme, ThemeMode};
use crate::ui::components::{button, ButtonKind};
use crate::ui::editor_host;
use crate::ui::folder_picker::{self, FolderNameAction, FolderNameDialog, FolderNameEvent};
use crate::ui::for_you::for_you_feed;
use crate::ui::search_popup::{SearchPopup, SearchPopupEvent};
use crate::ui::sidebar::{Sidebar, SidebarEvent};
use crate::ui::settings_sheet;
use crate::ui::tab_strip::render_tab_strip;
use crate::ui::text_input::TextInput;
use futo_notes_editor::{AdoptOutcome, EditorEvent, EditorStyle, MarkdownEditor, TagBar};
use futures::StreamExt;
use gpui::{
    actions, div, prelude::*, px, ClipboardItem, Context, CursorStyle, Entity, FocusHandle,
    Focusable, Modifiers, MouseButton, MouseMoveEvent, MouseUpEvent, SharedString, Subscription,
    Timer, Window,
};

pub const SIDEBAR_MIN_WIDTH: f32 = 200.0;
pub const SIDEBAR_MAX_WIDTH: f32 = 600.0;
pub const SIDEBAR_DEFAULT_WIDTH: f32 = 288.0;

/// Debounce window for session persistence (tabs + sidebar geometry).
const PERSIST_DEBOUNCE: Duration = Duration::from_millis(500);

actions!(
    workspace,
    [
        NewTab,
        CloseTab,
        ReopenClosedTab,
        NextTab,
        PrevTab,
        ActivateTab1,
        ActivateTab2,
        ActivateTab3,
        ActivateTab4,
        ActivateTab5,
        ActivateTab6,
        ActivateTab7,
        ActivateTab8,
        ActivateLastTab,
        NewNote,
        OpenSearch,
        OpenSettings,
    ]
);

pub struct Workspace {
    focus_handle: FocusHandle,
    pub sidebar_width: f32,
    pub sidebar_collapsed: bool,
    pub(crate) notes: Entity<NotesStore>,
    toasts: Entity<ToastState>,
    dialogs: Entity<DialogState>,
    settings: Entity<SettingsState>,
    sidebar: Entity<Sidebar>,
    editor: Entity<MarkdownEditor>,
    /// The note tag bar (M4b), mounted above the editor body. Renders the
    /// header tag block's chips + inline "+ Tag" input, editing via editor
    /// commands; reads tag suggestions from the editor's `NotesProvider`.
    tag_bar: Entity<TagBar>,
    /// The wikilink/tag data the editor's injected [`ShellNotesProvider`] reads
    /// on its render path. Refreshed from `NotesStore` on every `NotesEvent`
    /// (the provider is `Send + Sync` and can't hold gpui entities — see
    /// `services::editor_bridge`).
    notes_snapshot: Arc<Mutex<NotesSnapshot>>,
    /// The note load/save/rename state machine (M3). Owns the title field and
    /// the debounced-save pipeline; drives the shared `editor` above.
    session: Entity<EditorSession>,
    pub tabs: Entity<Tabs>,
    search: Entity<SearchController>,
    /// E2EE sync (M7): the tokio bridge over `futo-notes-sync` + its reactive
    /// controller. Drains sync events on the foreground, adopts peer edits into
    /// the open note, and drives the Settings sync section + connect overlay.
    sync: Entity<SyncController>,
    search_popup: Entity<SearchPopup>,
    folder_dialog: Entity<FolderNameDialog>,

    /// Shared self-write suppression map (watcher ↔ vault mutations). Every
    /// UI-driven write registers its filename here before touching disk.
    suppressions: SuppressionMap,
    /// The live filesystem watcher (kept alive; replaced on a notes-dir change).
    watcher: Option<watcher::FsWatcher>,
    /// The note id awaiting a Move-to-folder destination pick, if the picker
    /// modal is open.
    move_picker: Option<String>,

    /// The note id currently materialized in the editor (skip redundant reads).
    loaded_note: Option<String>,
    /// The tab-drag insertion slot (index in `[0, tab_count]`), if any.
    pub drop_target: Option<usize>,
    /// True while dragging the sidebar resize divider.
    resizing_sidebar: bool,
    /// Set when a modal (the search popup) closes; the next render returns
    /// focus to the workspace root so tab/editor shortcuts dispatch again.
    needs_focus_return: bool,
    /// Set after a new note is created (or a note opened that wants the caret);
    /// the next render focuses the editor body (list.md: desktop keeps body
    /// focus on create).
    needs_editor_focus: bool,
    /// Focus target for the open Settings sheet; tracked on its scrim so the
    /// `"SettingsSheet"` Escape binding dispatches (audit: Escape closes it).
    settings_focus: FocusHandle,
    /// Set when the Settings sheet opens; the next render focuses its scrim so
    /// Escape works immediately.
    needs_settings_focus: bool,
    /// Installed once, on first render (needs a `Window`): flush the open note's
    /// pending save before the window closes.
    close_hook_installed: bool,
    /// Kept alive so the `on_app_quit` flush stays registered.
    _quit_subscription: Option<Subscription>,

    // ── session persistence ──
    vault_root: PathBuf,
    vault_key: String,
    hydration_started: bool,
    persist_generation: u64,
}

pub fn editor_style(theme: &Theme) -> EditorStyle {
    let colors = theme.colors;
    EditorStyle {
        font: gpui::font("Helvetica"),
        font_size: px(15.),
        line_height: px(24.),
        text_color: colors.text,
        selection_color: gpui::Hsla {
            a: 0.25,
            ..colors.primary
        },
        caret_color: colors.primary,
    }
}

impl Workspace {
    pub fn new(
        notes: Entity<NotesStore>,
        toasts: Entity<ToastState>,
        dialogs: Entity<DialogState>,
        settings: Entity<SettingsState>,
        tabs: Entity<Tabs>,
        search: Entity<SearchController>,
        vault_root: PathBuf,
        cx: &mut Context<Self>,
    ) -> Self {
        let theme = cx.global::<Theme>().clone();
        let editor = cx.new(|cx| MarkdownEditor::new("", editor_style(&theme), cx));
        let sidebar = cx.new(|cx| Sidebar::new(notes.clone(), cx));
        let search_popup = cx.new(|cx| SearchPopup::new(search.clone(), cx));
        let folder_dialog = cx.new(FolderNameDialog::new);

        // Shared self-write suppression map (watcher ↔ vault mutations). Created
        // up front so the editor session (whose saves register here) can share it.
        let suppressions: SuppressionMap = Arc::new(Mutex::new(HashMap::new()));

        // ── Editor ↔ shell seams (M4b) ──
        // Inject the vault-backed NotesProvider (drives `[[` autocomplete +
        // wikilink resolution/broken-styling) and ImageStore (clipboard/picker
        // image save). The provider reads a snapshot the workspace refreshes on
        // NotesEvent, because the trait is Send+Sync and can't hold gpui
        // entities (see services::editor_bridge). The tag bar mounts above the
        // body and edits the header tag block through editor commands.
        let notes_snapshot: Arc<Mutex<NotesSnapshot>> =
            Arc::new(Mutex::new(NotesSnapshot::default()));
        let provider = Arc::new(ShellNotesProvider::new(
            notes_snapshot.clone(),
            search.read(cx).service(),
        ));
        let image_store = Arc::new(ShellImageStore::new(suppressions.clone()));
        editor.update(cx, |ed, _| {
            ed.set_notes_provider(provider);
            ed.set_image_store(image_store);
        });
        let tag_bar = cx.new(|cx| TagBar::new(editor.clone(), cx));

        // Editor navigation / image events (the session owns ContentChanged +
        // FocusChanged; here we handle the shell-orchestrated concerns).
        cx.subscribe(&editor, |this: &mut Self, _, event: &EditorEvent, cx| match event {
            EditorEvent::OpenNote {
                target,
                resolved,
                new_tab,
            } => this.on_editor_open_note(target.clone(), resolved.clone(), *new_tab, cx),
            EditorEvent::OpenUrl { url } => this.open_external_url(url.clone(), cx),
            EditorEvent::PickImageRequested => this.pick_and_insert_image(cx),
            _ => {}
        })
        .detach();

        // The note session (M3): owns the title field + the debounced save/rename
        // pipeline, driving the shared `editor`.
        let title_input = cx.new(|cx| TextInput::new(cx, "Untitled").with_text_size(px(24.)));
        let search_service = search.read(cx).service();
        let session = cx.new(|cx| {
            EditorSession::new(
                editor.clone(),
                title_input,
                notes.clone(),
                search_service,
                suppressions.clone(),
                cx,
            )
        });
        cx.subscribe(&session, |this: &mut Self, _, event: &SessionEvent, cx| match event {
            SessionEvent::Renamed { from, to } => this.on_session_rename(from, to, cx),
            SessionEvent::OpenCreated { id } => this.on_session_created(id.clone(), cx),
            SessionEvent::Toast(msg) => {
                this.toasts.update(cx, |t, cx| t.show(msg.clone(), cx));
            }
            SessionEvent::FocusEditor => {
                this.needs_editor_focus = true;
                cx.notify();
            }
            // A local save landed on disk → nudge the sync auto-push.
            SessionEvent::Saved => this.notify_sync_local_change(cx),
        })
        .detach();
        // Re-render on title / warning changes.
        cx.observe(&session, |_, _, cx| cx.notify()).detach();

        // ── E2EE sync (M7) ──
        // The bridge owns a dedicated tokio runtime; the controller drains its
        // events on the foreground and adopts peer edits THROUGH the session
        // (created above), so it must come after it. Peer renames/deletes need
        // tab/`loaded_note` remapping, which the controller delegates back here
        // via `SyncControllerEvent` (the store/search/session refresh is the
        // controller's).
        let (bridge, sync_events) = SyncBridge::new(vault_root.clone(), suppressions.clone());
        let sync = cx.new(|cx| {
            SyncController::new(
                bridge,
                sync_events,
                notes.clone(),
                search.read(cx).service(),
                session.clone(),
                settings.clone(),
                cx,
            )
        });
        cx.subscribe(
            &sync,
            |this: &mut Self, _, event: &SyncControllerEvent, cx| match event {
                SyncControllerEvent::PeerRenamed { from, to } => {
                    this.on_sync_peer_renamed(from, to, cx)
                }
                SyncControllerEvent::PeerRemoved { id } => this.on_sync_peer_removed(id, cx),
            },
        )
        .detach();
        // Re-render the Settings sync section as status/overlay changes.
        cx.observe(&sync, |_, _, cx| cx.notify()).detach();

        cx.subscribe(&sidebar, |this: &mut Self, _, event: &SidebarEvent, cx| match event {
            SidebarEvent::OpenNote {
                id,
                modifiers,
                middle,
            } => this.open_from_click(id.clone(), *modifiers, *middle, cx),
            SidebarEvent::FoldersChanged => this.schedule_session_save(cx),
            SidebarEvent::ToggleCollapse => this.collapse_sidebar(cx),
            SidebarEvent::OpenSettings => this.open_settings(cx),
            SidebarEvent::CreateNote { folder } => {
                let folder = folder.clone();
                this.session.update(cx, |s, cx| s.create_and_open(folder, cx));
            }
            SidebarEvent::RequestNewFolder { parent } => this.open_new_folder_dialog(parent.clone(), cx),
            SidebarEvent::RequestRenameFolder { path } => this.open_rename_folder_dialog(path.clone(), cx),
            SidebarEvent::DeleteFolder { path } => this.delete_folder(path.clone(), cx),
            SidebarEvent::RequestMoveNote { id } => {
                this.move_picker = Some(id.clone());
                cx.notify();
            }
            SidebarEvent::DeleteNote { id } => this.delete_note(id.clone(), cx),
            SidebarEvent::GraphView => this
                .toasts
                .update(cx, |t, cx| t.show("Graph visualization coming soon", cx)),
            SidebarEvent::CopyPath { id } => this.copy_note_path(id, cx),
            SidebarEvent::MoveNoteToFolder { id, folder } => {
                this.move_note_to(id.clone(), folder.clone(), cx)
            }
            SidebarEvent::MoveFolderToFolder { from, to } => {
                this.drag_move_folder(from.clone(), to.clone(), cx)
            }
            SidebarEvent::DeleteImage { name } => this.delete_image(name.clone(), cx),
            SidebarEvent::TabChanged => this.schedule_session_save(cx),
        })
        .detach();

        // Folder create/rename dialog outcomes.
        cx.subscribe(
            &folder_dialog,
            |this: &mut Self, _, event: &FolderNameEvent, cx| match event {
                FolderNameEvent::Submitted(action) => this.perform_folder_action(action.clone(), cx),
                FolderNameEvent::Cancelled => cx.notify(),
            },
        )
        .detach();
        cx.observe(&folder_dialog, |_, _, cx| cx.notify()).detach();

        // Search popup → open a hit / return focus on close.
        cx.subscribe(
            &search_popup,
            |this: &mut Self, _, event: &SearchPopupEvent, cx| match event {
                SearchPopupEvent::OpenNote { id, mode } => {
                    this.open_from_search(id.clone(), *mode, cx)
                }
                SearchPopupEvent::Closed => {
                    this.needs_focus_return = true;
                    cx.notify();
                }
            },
        )
        .detach();
        // Re-render so the overlay appears/disappears as the popup toggles.
        cx.observe(&search_popup, |_, _, cx| cx.notify()).detach();

        // Keep the editor's wikilink/tag provider snapshot in step with the
        // store (autocomplete + broken-link styling see new/renamed/deleted
        // notes + tags), and hydrate tabs/session after the first scan lands.
        cx.subscribe(&notes, |this: &mut Self, _, event: &NotesEvent, cx| {
            this.refresh_notes_snapshot(cx);
            if matches!(event, NotesEvent::Loaded) {
                this.begin_hydration(cx);
            }
        })
        .detach();

        // Live re-render on data / tab changes.
        cx.observe(&notes, |_, _, cx| cx.notify()).detach();
        cx.observe(&tabs, |_, _, cx| cx.notify()).detach();
        cx.observe(&toasts, |_, _, cx| cx.notify()).detach();
        cx.observe(&dialogs, |_, _, cx| cx.notify()).detach();
        cx.observe(&settings, |_, _, cx| cx.notify()).detach();

        let vault_key = vault_root.to_string_lossy().to_string();

        // Start the filesystem watcher + its foreground drain. Spawned, so
        // nothing is awaited before first render (app.md never-gate-render).
        Self::spawn_watcher(vault_root.clone(), suppressions.clone(), cx);

        // Flush the open note's pending edit before the app quits (data-loss
        // guard for an edit caught inside the autosave debounce). The flush is
        // synchronous so the bytes land before shutdown.
        let quit_subscription = cx.on_app_quit(|this, cx| {
            this.session.update(cx, |s, cx| s.flush_blocking(cx));
            async move {}
        });

        Workspace {
            focus_handle: cx.focus_handle(),
            sidebar_width: SIDEBAR_DEFAULT_WIDTH,
            sidebar_collapsed: false,
            notes,
            toasts,
            dialogs,
            settings,
            sidebar,
            editor,
            tag_bar,
            notes_snapshot,
            session,
            tabs,
            search,
            sync,
            search_popup,
            folder_dialog,
            suppressions,
            watcher: None,
            move_picker: None,
            loaded_note: None,
            drop_target: None,
            resizing_sidebar: false,
            needs_focus_return: false,
            needs_editor_focus: false,
            settings_focus: cx.focus_handle(),
            needs_settings_focus: false,
            close_hook_installed: false,
            _quit_subscription: Some(quit_subscription),
            vault_root,
            vault_key,
            hydration_started: false,
            persist_generation: 0,
        }
    }

    // ── Filesystem watcher + incremental application (docs/spec/list.md) ──

    /// Start the `notify` watcher on the background executor and drain its
    /// [`FsEvent`]s on the foreground, applying each to `NotesStore` / tabs /
    /// search incrementally. A change/delete to the OPEN note is routed through
    /// the editor session's clean-adopt / dirty-guard path (see `on_fs_upsert` /
    /// `on_fs_unlink`) so a genuine external edit reaches the buffer instead of
    /// being clobbered by the next keystroke. Our own writes are watcher-
    /// suppressed (suppression-first in `vault`), so these fire only for
    /// genuinely external changes.
    fn spawn_watcher(base: PathBuf, suppressions: SuppressionMap, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let (tx, mut rx) = futures::channel::mpsc::unbounded::<FsEvent>();
            let started = cx
                .background_spawn(async move { watcher::start(base, suppressions, tx) })
                .await;
            match started {
                Ok(w) => {
                    if this.update(cx, |ws, _| ws.watcher = Some(w)).is_err() {
                        return;
                    }
                }
                Err(err) => {
                    eprintln!("[watcher] failed to start: {err}");
                    return;
                }
            }
            while let Some(event) = rx.next().await {
                match event {
                    FsEvent::Add(rel) | FsEvent::Change(rel) => {
                        let Some(id) = rel.strip_suffix(".md").map(str::to_string) else {
                            continue;
                        };
                        // Read metadata AND body in one pass (read_metadata reads
                        // the file to compute its preview anyway, so the body is
                        // free) — the body is what the open-note adopt needs.
                        let read_id = id.clone();
                        let read = cx
                            .background_spawn(async move { vault::read_note_and_meta(&read_id) })
                            .await;
                        if let Ok((meta, content)) = read {
                            if this
                                .update(cx, |ws, cx| ws.on_fs_upsert(meta, content, rel, cx))
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                    FsEvent::Unlink(rel) => {
                        let Some(id) = rel.strip_suffix(".md").map(str::to_string) else {
                            continue;
                        };
                        if this.update(cx, |ws, cx| ws.on_fs_unlink(&id, &rel, cx)).is_err() {
                            break;
                        }
                    }
                    FsEvent::Rename { from, to } => {
                        let (Some(from_id), Some(to_id)) = (
                            from.strip_suffix(".md").map(str::to_string),
                            to.strip_suffix(".md").map(str::to_string),
                        ) else {
                            continue;
                        };
                        let read_id = to_id.clone();
                        let meta = cx
                            .background_spawn(async move { vault::read_metadata(&read_id) })
                            .await;
                        if let Ok(meta) = meta {
                            if this
                                .update(cx, |ws, cx| ws.on_fs_rename(&from_id, meta, &from, &to, cx))
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
            }
        })
        .detach();
    }

    /// A watcher Add/Change: refresh the note's list metadata + reindex, and —
    /// when the changed file IS the currently-open note (BUG-1) — route the
    /// fresh `content` through the SAME clean-adopt path sync uses. A clean
    /// draft adopts the external edit (echo-free, caret preserved); a dirty
    /// draft is KEPT and we toast (Tauri parity), so the next keystroke can't
    /// clobber the external change via a stale-base write.
    fn on_fs_upsert(
        &mut self,
        meta: futo_notes_model::NoteMetadata,
        content: String,
        rel: String,
        cx: &mut Context<Self>,
    ) {
        let id = meta.id.clone();
        self.notes.update(cx, |n, cx| n.upsert(meta, cx));
        self.search.read(cx).service().notify_changed(rel);
        if self.session.read(cx).current_note_id().as_deref() == Some(id.as_str()) {
            let outcome = self
                .session
                .update(cx, |s, cx| s.adopt_external(&id, &content, cx));
            if outcome == AdoptOutcome::SkippedDirty {
                self.toasts.update(cx, |t, cx| {
                    t.show("Open note changed externally; keeping local draft", cx)
                });
            }
        }
    }

    /// A watcher Unlink: drop the note, null any tab pointing at it, reindex.
    /// BUG-2: if the OPEN note vanished WITH unsaved edits, the session keeps
    /// the draft (and re-arms a save that re-creates the file); in that case we
    /// leave the store/tab/search row alone so a reload can't clobber the kept
    /// draft — the pending re-save re-materializes it.
    fn on_fs_unlink(&mut self, id: &str, rel: &str, cx: &mut Context<Self>) {
        let kept = self.session.update(cx, |s, cx| s.note_unlinked(id, cx));
        if kept {
            return;
        }
        self.notes.update(cx, |n, cx| n.remove(id, cx));
        self.prune_tabs(cx);
        self.search.read(cx).service().notify_removed(rel.to_string());
        // Keep loaded_note bookkeeping honest if the open note vanished.
        self.load_active_into_editor(cx);
        self.schedule_session_save(cx);
    }

    /// A watcher Rename: remap the store + tabs to the new id, reindex. The
    /// editor buffer is preserved; only `loaded_note` follows the id.
    fn on_fs_rename(
        &mut self,
        from_id: &str,
        meta: futo_notes_model::NoteMetadata,
        from_rel: &str,
        to_rel: &str,
        cx: &mut Context<Self>,
    ) {
        let to_id = meta.id.clone();
        self.notes.update(cx, |n, cx| n.rename(from_id, meta, cx));
        self.tabs.update(cx, |t, cx| {
            t.state.apply_rename(from_id, &to_id);
            cx.notify();
        });
        // The session's id follows the rename (a pending save writes to the new
        // path; no spurious save to the old id).
        self.session
            .update(cx, |s, cx| s.apply_external_rename(from_id, &to_id, cx));
        if self.loaded_note.as_deref() == Some(from_id) {
            self.loaded_note = Some(to_id);
        }
        self.search
            .read(cx)
            .service()
            .notify_renamed(from_rel.to_string(), to_rel.to_string());
        self.schedule_session_save(cx);
    }

    // ── Tab / note state ──

    fn active_note_id(&self, cx: &Context<Self>) -> Option<String> {
        self.tabs
            .read(cx)
            .state
            .active_note_id()
            .map(str::to_string)
    }

    /// Selection to restore for the active tab, if it has saved view-state.
    fn active_tab_selection(&self, cx: &Context<Self>) -> Option<(usize, usize)> {
        let st = &self.tabs.read(cx).state;
        st.active_tab()
            .state
            .as_ref()
            .map(|s| (s.sel_from, s.sel_to))
    }

    /// Snapshot the live editor selection into the active tab (before we switch
    /// away). Scroll is not captured — the editor exposes no public accessor
    /// yet (tracked in the M2 report).
    fn snapshot_active_view_state(&mut self, cx: &mut Context<Self>) {
        let (active_id, note) = {
            let st = &self.tabs.read(cx).state;
            (
                st.active_tab_id().to_string(),
                st.active_note_id().map(str::to_string),
            )
        };
        let is_real = matches!(note.as_deref(), Some(n) if n != NEW);
        if !is_real {
            return;
        }
        let (anchor, head) = self.editor.read(cx).selection();
        self.tabs.update(cx, |t, cx| {
            t.state.set_tab_state(
                &active_id,
                Some(TabViewState {
                    scroll: 0.0,
                    sel_from: anchor,
                    sel_to: head,
                }),
            );
            cx.notify();
        });
    }

    /// Load the active tab's note into the editor via the session (background
    /// read, restoring its saved selection). Home / `new` tabs clear the session
    /// so the main pane shows the For-You feed. Redundant reloads of the
    /// already-loaded note only restore selection.
    fn load_active_into_editor(&mut self, cx: &mut Context<Self>) {
        let active = self.active_note_id(cx);
        let sel = self.active_tab_selection(cx);
        match active {
            Some(id) if id != NEW => {
                if self.loaded_note.as_deref() == Some(id.as_str()) {
                    if let Some((a, b)) = sel {
                        self.editor.update(cx, |e, cx| e.set_selection(a, b, cx));
                    }
                    return;
                }
                self.loaded_note = Some(id.clone());
                self.session
                    .update(cx, |s, cx| s.load_note(Some(id), sel, false, cx));
            }
            _ => {
                self.loaded_note = None;
                self.session.update(cx, |s, cx| s.load_note(None, None, false, cx));
            }
        }
        cx.notify();
    }

    /// Central tab mutation: flush the outgoing note's pending save, snapshot the
    /// outgoing view-state, run the change, load the newly-active note if it
    /// changed, and schedule a session save.
    fn mutate_tabs(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut TabsState)) {
        // Persist any pending edit to the OUTGOING note before we switch away
        // (flush captures its id + content synchronously, so the subsequent
        // load can't corrupt it — FLUSH-ON-BOUNDARY).
        self.session.update(cx, |s, cx| s.flush_save(cx));
        self.snapshot_active_view_state(cx);
        let prev = self.active_note_id(cx);
        self.tabs.update(cx, |t, cx| {
            f(&mut t.state);
            cx.notify();
        });
        let now = self.active_note_id(cx);
        if now != prev {
            self.load_active_into_editor(cx);
        }
        self.schedule_session_save(cx);
        cx.notify();
    }

    // ── Public tab operations (called from the strip + actions) ──

    pub fn activate_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_string();
        self.mutate_tabs(cx, move |t| t.activate(&id));
    }

    pub fn close_tab(&mut self, id: &str, cx: &mut Context<Self>) {
        let id = id.to_string();
        self.mutate_tabs(cx, move |t| t.close(&id));
    }

    pub fn new_home_tab(&mut self, cx: &mut Context<Self>) {
        self.mutate_tabs(cx, |t| {
            t.new_tab();
        });
    }

    /// Perform a drag-reorder to the current insertion slot.
    pub fn drop_tab(&mut self, from_id: &str, cx: &mut Context<Self>) {
        let Some(slot) = self.drop_target.take() else {
            return;
        };
        let from_id = from_id.to_string();
        self.mutate_tabs(cx, move |t| {
            if let Some(from) = t.tabs().iter().position(|x| x.id == from_id) {
                // A slot to the right of the source shifts left once removed.
                let to = if slot > from { slot - 1 } else { slot };
                t.move_tab(from, to);
            }
        });
    }

    pub fn expand_sidebar(&mut self, cx: &mut Context<Self>) {
        if self.sidebar_collapsed {
            self.sidebar_collapsed = false;
            self.schedule_session_save(cx);
            cx.notify();
        }
    }

    pub fn collapse_sidebar(&mut self, cx: &mut Context<Self>) {
        if !self.sidebar_collapsed {
            self.sidebar_collapsed = true;
            self.schedule_session_save(cx);
            cx.notify();
        }
    }

    fn open_from_click(
        &mut self,
        id: String,
        modifiers: Modifiers,
        middle: bool,
        cx: &mut Context<Self>,
    ) {
        let mode = TabsState::resolve_mode(
            cfg!(target_os = "macos"),
            modifiers.platform,
            modifiers.control,
            modifiers.shift,
            middle,
        );
        self.mutate_tabs(cx, move |t| {
            t.open_note(Some(id), mode);
        });
    }

    /// Open a note picked in the search popup with an already-resolved mode.
    fn open_from_search(&mut self, id: String, mode: OpenMode, cx: &mut Context<Self>) {
        self.mutate_tabs(cx, move |t| {
            t.open_note(Some(id), mode);
        });
    }

    // ── Keyboard action handlers ──

    fn on_new_tab(&mut self, _: &NewTab, _: &mut Window, cx: &mut Context<Self>) {
        self.new_home_tab(cx);
    }
    fn on_close_tab(&mut self, _: &CloseTab, _: &mut Window, cx: &mut Context<Self>) {
        self.mutate_tabs(cx, |t| t.close_active());
    }
    fn on_reopen_closed(&mut self, _: &ReopenClosedTab, _: &mut Window, cx: &mut Context<Self>) {
        self.mutate_tabs(cx, |t| {
            t.reopen_last_closed();
        });
    }
    fn on_next_tab(&mut self, _: &NextTab, _: &mut Window, cx: &mut Context<Self>) {
        self.mutate_tabs(cx, |t| t.next_tab());
    }
    fn on_prev_tab(&mut self, _: &PrevTab, _: &mut Window, cx: &mut Context<Self>) {
        self.mutate_tabs(cx, |t| t.prev_tab());
    }
    fn activate_index(&mut self, i: isize, cx: &mut Context<Self>) {
        self.mutate_tabs(cx, move |t| t.activate_index(i));
    }
    fn on_activate_last(&mut self, _: &ActivateLastTab, _: &mut Window, cx: &mut Context<Self>) {
        self.mutate_tabs(cx, |t| t.activate_last());
    }
    fn on_new_note(&mut self, _: &NewNote, _: &mut Window, cx: &mut Context<Self>) {
        // Cmd/Ctrl+N: a new "Untitled" note in the vault root. The session
        // creates it, then emits OpenCreated → we open it + focus the body.
        self.session
            .update(cx, |s, cx| s.create_and_open(String::new(), cx));
    }
    fn on_open_search(&mut self, _: &OpenSearch, window: &mut Window, cx: &mut Context<Self>) {
        // Open the popup on first press; a second press while open is a no-op
        // beyond re-focusing the input (never re-toast / re-open).
        if !self.search_popup.read(cx).is_open() {
            self.search_popup.update(cx, |p, cx| p.open(cx));
        }
        let popup = self.search_popup.clone();
        popup.read(cx).focus_input(window, cx);
        cx.notify();
    }
    fn on_open_settings(&mut self, _: &OpenSettings, _: &mut Window, cx: &mut Context<Self>) {
        self.open_settings(cx);
    }

    // ── Sidebar resize ──

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.resizing_sidebar {
            // The sidebar's left edge is the window left (x = 0).
            let width = f32::from(event.position.x).clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
            if (width - self.sidebar_width).abs() > 0.5 {
                self.sidebar_width = width;
                cx.notify();
            }
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.resizing_sidebar {
            self.resizing_sidebar = false;
            self.schedule_session_save(cx);
            cx.notify();
        }
    }

    // ── Session persistence ──

    fn begin_hydration(&mut self, cx: &mut Context<Self>) {
        if self.hydration_started {
            return;
        }
        self.hydration_started = true;
        let app_data = paths::app_data_dir();
        let vault_root = self.vault_root.clone();
        let vault_key = self.vault_key.clone();
        cx.spawn(async move |this, cx| {
            let entry = cx
                .background_spawn(async move {
                    persist::load_or_migrate(&app_data, &vault_root, &vault_key)
                })
                .await;
            this.update(cx, |ws, cx| ws.apply_session(entry, cx)).ok();
        })
        .detach();
    }

    fn apply_session(&mut self, entry: Option<SessionEntry>, cx: &mut Context<Self>) {
        let valid: HashSet<String> = self
            .notes
            .read(cx)
            .notes()
            .iter()
            .map(|n| n.id.clone())
            .collect();
        let snap = entry.as_ref().and_then(SessionEntry::tabs_snapshot);
        self.tabs.update(cx, |t, cx| {
            t.state.hydrate(snap, |id| valid.contains(id), None);
            cx.notify();
        });
        if let Some(e) = entry {
            if let Some(w) = e.sidebar_width {
                self.sidebar_width = w.clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
            }
            self.sidebar_collapsed = e.sidebar_collapsed;
            let sidebar_tab = e.sidebar_tab;
            self.sidebar
                .update(cx, |s, cx| s.set_active_tab(sidebar_tab, cx));
            let folders = e.open_folders;
            self.sidebar.update(cx, |s, cx| s.set_expanded(folders, cx));
        }
        self.load_active_into_editor(cx);
        cx.notify();
    }

    fn schedule_session_save(&mut self, cx: &mut Context<Self>) {
        self.persist_generation += 1;
        let generation = self.persist_generation;
        cx.spawn(async move |this, cx| {
            Timer::after(PERSIST_DEBOUNCE).await;
            this.update(cx, |ws, cx| {
                if ws.persist_generation == generation {
                    ws.write_session_now(cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn write_session_now(&mut self, cx: &mut Context<Self>) {
        let mut entry = SessionEntry::default();
        entry.set_tabs(self.tabs.read(cx).state.snapshot());
        entry.sidebar_width = Some(self.sidebar_width);
        entry.sidebar_collapsed = self.sidebar_collapsed;
        entry.sidebar_tab = self.sidebar.read(cx).active_tab();
        entry.open_folders = self.sidebar.read(cx).expanded_folders();

        let app_data = paths::app_data_dir();
        let vault_key = self.vault_key.clone();
        cx.spawn(async move |_, cx| {
            cx.background_spawn(async move {
                if let Err(err) = persist::session::save_entry(&app_data, &vault_key, &entry) {
                    eprintln!("session save failed: {err}");
                }
            })
            .await;
        })
        .detach();
    }

    // ── Settings (M6) ──

    /// The Settings entity, for the settings-sheet renderer.
    pub(crate) fn settings_entity(&self) -> &Entity<SettingsState> {
        &self.settings
    }

    pub fn open_settings(&mut self, cx: &mut Context<Self>) {
        self.settings.update(cx, |s, cx| s.open_sheet(cx));
        // Focus the sheet scrim on the next render so Escape closes it without
        // a click first.
        self.needs_settings_focus = true;
    }

    pub fn close_settings(&mut self, cx: &mut Context<Self>) {
        let was_open = self.settings.read(cx).open;
        self.settings.update(cx, |s, cx| s.close_sheet(cx));
        // If it actually closed (not suppressed by a blocking op), return focus
        // to the workspace root so tab/editor shortcuts dispatch again.
        if was_open && !self.settings.read(cx).open {
            self.needs_focus_return = true;
        }
    }

    /// Escape in the Settings sheet (audit: Escape closes it). Matches the ×/
    /// click-outside suppression — no dismiss mid blocking op (reset/connect).
    pub(crate) fn on_close_settings_sheet(
        &mut self,
        _: &settings_sheet::CloseSettingsSheet,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let blocking = self.settings.read(cx).is_reset_blocking()
            || self.sync.read(cx).is_connect_blocking();
        if !blocking {
            self.close_settings(cx);
        }
    }

    /// The Settings sheet's focus target (tracked on its scrim so the Escape
    /// binding under `"SettingsSheet"` dispatches).
    pub(crate) fn settings_focus_handle(&self) -> &FocusHandle {
        &self.settings_focus
    }

    /// Persist the chosen theme mode AND apply it to the window immediately.
    pub fn set_theme_mode(&mut self, mode: ThemeMode, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.update(cx, |s, cx| s.set_theme(mode, cx));
        apply_theme_mode(mode, window, cx);
    }

    pub fn clear_reset(&mut self, cx: &mut Context<Self>) {
        self.settings.update(cx, |s, cx| s.clear_reset(cx));
    }

    /// The sync controller entity, for the settings-sheet renderer.
    pub(crate) fn sync_entity(&self) -> &Entity<SyncController> {
        &self.sync
    }

    /// Signal the sync bridge that a local change landed (write-once auto-push).
    /// No-op when not connected/live; safe to call after every local mutation.
    pub(crate) fn notify_sync_local_change(&self, cx: &mut Context<Self>) {
        self.sync.read(cx).note_changed();
    }

    /// Cold-boot sync resume: hand the persisted credentials + last-sync
    /// bookkeeping to the controller (which resumes + goes live when a password
    /// is stored). Called from `main.rs` after `.app-state.json` hydrates.
    pub fn boot_sync(
        &mut self,
        creds: Option<SyncCreds>,
        last_synced_at: Option<i64>,
        last_error: String,
        cx: &mut Context<Self>,
    ) {
        self.sync
            .update(cx, |s, cx| s.boot(creds, last_synced_at, last_error, cx));
    }

    /// Connect: validate the URL scheme, then drive the bridge connect + initial
    /// sync behind the blocking overlay (settings-visual.md). The controller
    /// persists credentials + starts live sync on success.
    pub fn connect_sync(&mut self, cx: &mut Context<Self>) {
        let url = self
            .settings
            .read(cx)
            .server_url
            .read(cx)
            .content()
            .trim()
            .to_string();
        if let Some(err) = validate_server_url(&url) {
            self.toasts.update(cx, |t, cx| t.show(err, cx));
            return;
        }
        let password = self
            .settings
            .read(cx)
            .password
            .read(cx)
            .content()
            .to_string();
        self.sync.update(cx, |s, cx| s.connect(url, password, cx));
    }

    /// "Sync now" (connected state). Passes any entered Vault password through
    /// (the forgotten-password-after-restart case) then clears the field.
    pub fn sync_now(&mut self, cx: &mut Context<Self>) {
        let password_input = self.settings.read(cx).password.clone();
        let entered = {
            let p = password_input.read(cx).content().to_string();
            if p.is_empty() {
                None
            } else {
                Some(p)
            }
        };
        self.sync.update(cx, |s, cx| s.sync_now(entered.clone(), cx));
        if entered.is_some() {
            password_input.update(cx, |i, cx| i.set_content("", cx));
        }
    }

    /// "Forget password" — drop the stored password (kept connection config),
    /// behind a confirm.
    pub fn forget_sync_password(&mut self, cx: &mut Context<Self>) {
        let rx = self.dialogs.update(cx, |d, cx| {
            d.confirm(
                "Forget password",
                "Forget the saved sync password? You will be asked to re-enter it to sync after the next restart.",
                "Forget",
                false,
                cx,
            )
        });
        let sync = self.sync.clone();
        cx.spawn(async move |_, cx| {
            if rx.await.unwrap_or(false) {
                sync.update(cx, |s, cx| s.forget_password(cx)).ok();
            }
        })
        .detach();
    }

    /// "Reset connection" — disconnect + clear the E2EE fields + stop live,
    /// behind a confirm.
    pub fn reset_sync_connection(&mut self, cx: &mut Context<Self>) {
        let rx = self.dialogs.update(cx, |d, cx| {
            d.confirm(
                "Reset connection",
                "Are you sure you want to reset the connection?",
                "Reset",
                true,
                cx,
            )
        });
        let sync = self.sync.clone();
        cx.spawn(async move |_, cx| {
            if rx.await.unwrap_or(false) {
                sync.update(cx, |s, cx| s.disconnect(cx)).ok();
            }
        })
        .detach();
    }

    /// Dismiss the connect overlay's error state ("Close" button).
    pub fn dismiss_connect_overlay(&mut self, cx: &mut Context<Self>) {
        self.sync.update(cx, |s, cx| s.dismiss_overlay(cx));
    }

    // ── Sync peer-change tab remapping (the controller already refreshed the
    // store / search / session; here we fix workspace-owned tab state only). ──

    fn on_sync_peer_renamed(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        self.tabs.update(cx, |t, cx| {
            t.state.apply_rename(from, to);
            cx.notify();
        });
        if self.loaded_note.as_deref() == Some(from) {
            self.loaded_note = Some(to.to_string());
        }
        self.schedule_session_save(cx);
    }

    fn on_sync_peer_removed(&mut self, id: &str, cx: &mut Context<Self>) {
        self.prune_tabs(cx);
        if self.loaded_note.as_deref() == Some(id) {
            self.loaded_note = None;
        }
        self.load_active_into_editor(cx);
        self.schedule_session_save(cx);
    }

    pub fn change_notes_dir(&mut self, cx: &mut Context<Self>) {
        let notes = self.notes.clone();
        let toasts = self.toasts.clone();
        let settings = self.settings.clone();
        cx.spawn(async move |this, cx| {
            // The native picker must not block the UI thread; AsyncFileDialog is
            // driven on the background executor.
            let picked = cx
                .background_spawn(async move {
                    rfd::AsyncFileDialog::new()
                        .set_title("Choose notes folder")
                        .pick_folder()
                        .await
                        .map(|h| h.path().to_path_buf())
                })
                .await;
            let Some(dir) = picked else {
                return;
            };
            let dir_str = dir.to_string_lossy().to_string();
            let save = {
                let dir_str = dir_str.clone();
                cx.background_spawn(async move { paths::save_notes_dir_override(Some(&dir_str)) })
                    .await
            };
            if let Err(err) = save {
                toasts
                    .update(cx, |t, cx| t.show(format!("Could not set directory: {err}"), cx))
                    .ok();
                return;
            }
            Self::rescan_after_dir_change(&notes, &toasts, cx).await;
            settings
                .update(cx, |s, cx| s.set_notes_dir(dir.clone(), false, cx))
                .ok();
            this.update(cx, |ws, _| {
                ws.vault_root = dir.clone();
                ws.vault_key = dir_str.clone();
            })
            .ok();
            toasts
                .update(cx, |t, cx| t.show("Notes folder changed", cx))
                .ok();
        })
        .detach();
    }

    pub fn reset_notes_dir(&mut self, cx: &mut Context<Self>) {
        let notes = self.notes.clone();
        let toasts = self.toasts.clone();
        let settings = self.settings.clone();
        cx.spawn(async move |this, cx| {
            let save = cx
                .background_spawn(async move { paths::save_notes_dir_override(None) })
                .await;
            if let Err(err) = save {
                toasts
                    .update(cx, |t, cx| t.show(format!("Could not reset directory: {err}"), cx))
                    .ok();
                return;
            }
            let default_dir = paths::default_notes_root();
            Self::rescan_after_dir_change(&notes, &toasts, cx).await;
            let key = default_dir.to_string_lossy().to_string();
            settings
                .update(cx, |s, cx| s.set_notes_dir(default_dir.clone(), true, cx))
                .ok();
            this.update(cx, |ws, _| {
                ws.vault_root = default_dir.clone();
                ws.vault_key = key.clone();
            })
            .ok();
            toasts
                .update(cx, |t, cx| t.show("Notes folder reset to default", cx))
                .ok();
        })
        .detach();
    }

    async fn rescan_after_dir_change(
        notes: &Entity<NotesStore>,
        toasts: &Entity<ToastState>,
        cx: &mut gpui::AsyncApp,
    ) {
        let snapshot = cx
            .background_spawn(async move { vault::load_snapshot() })
            .await;
        match snapshot {
            Ok(snap) => {
                notes
                    .update(cx, |s, cx| s.set_all(snap.notes, snap.folders, cx))
                    .ok();
            }
            Err(err) => {
                toasts
                    .update(cx, |t, cx| t.show(format!("Vault error: {err}"), cx))
                    .ok();
            }
        }
    }

    /// Full reset (danger zone): confirm → blocking overlay → delete everything
    /// under the vault → reseed + rescan → reset tabs/state → toast.
    pub fn begin_full_reset(&mut self, cx: &mut Context<Self>) {
        let rx = self.dialogs.update(cx, |d, cx| {
            d.confirm(
                "Full reset",
                "Permanently delete all notes and app data? This cannot be undone.",
                "Delete",
                true,
                cx,
            )
        });
        let notes = self.notes.clone();
        let toasts = self.toasts.clone();
        let settings = self.settings.clone();
        cx.spawn(async move |this, cx| {
            if !rx.await.unwrap_or(false) {
                return;
            }
            // Cancel any pending/in-flight save + clear the session BEFORE the
            // wipe — persisting here would resurrect a just-deleted note. This
            // satisfies the flush-on-boundary intent (no pending save survives
            // the reset) without recreating content. Also PAUSE sync: stop the
            // live loop + drop the connection/stored password so a racing pull
            // can't resurrect files mid-wipe (settings.md §Danger zone).
            this.update(cx, |ws, cx| {
                ws.session.update(cx, |s, cx| s.cancel_and_clear(cx));
                ws.sync.update(cx, |s, cx| s.disconnect(cx));
            })
            .ok();
            settings.update(cx, |s, cx| s.begin_reset(cx)).ok();
            let del = cx
                .background_spawn(async move { vault::delete_all_content() })
                .await;
            if let Err(err) = del {
                settings
                    .update(cx, |s, cx| s.reset_error(format!("Reset failed: {err}"), cx))
                    .ok();
                return;
            }
            // Reseed + rescan the now-empty vault.
            let snapshot = cx
                .background_spawn(async move { vault::load_snapshot() })
                .await;
            let snap = match snapshot {
                Ok(snap) => snap,
                Err(err) => {
                    settings
                        .update(cx, |s, cx| s.reset_error(format!("Reset failed: {err}"), cx))
                        .ok();
                    return;
                }
            };
            notes
                .update(cx, |s, cx| s.set_all(snap.notes, snap.folders, cx))
                .ok();
            // Old tabs reference deleted notes → convert to Home; refresh editor.
            this.update(cx, |ws, cx| {
                let valid: HashSet<String> = ws
                    .notes
                    .read(cx)
                    .notes()
                    .iter()
                    .map(|n| n.id.clone())
                    .collect();
                ws.tabs.update(cx, |t, cx| {
                    t.state.prune_missing(|id| valid.contains(id));
                    cx.notify();
                });
                ws.loaded_note = None;
                ws.load_active_into_editor(cx);
            })
            .ok();
            settings.update(cx, |s, cx| s.reset_to_defaults(cx)).ok();
            toasts
                .update(cx, |t, cx| t.show("All notes and app data deleted", cx))
                .ok();
        })
        .detach();
    }

    // ── Crash dialog ──

    pub fn toggle_crash_report(&mut self, cx: &mut Context<Self>) {
        self.settings.update(cx, |s, cx| s.toggle_crash_expanded(cx));
    }

    pub fn toggle_crash_always_send(&mut self, cx: &mut Context<Self>) {
        self.settings
            .update(cx, |s, cx| s.toggle_crash_prompt_always_send(cx));
    }

    pub fn send_crash(&mut self, cx: &mut Context<Self>) {
        let settings = self.settings.clone();
        let toasts = self.toasts.clone();
        let (pending, desc) = {
            let s = self.settings.read(cx);
            match &s.crash_prompt {
                Some(p) => (
                    p.pending.clone(),
                    p.description.read(cx).content().trim().to_string(),
                ),
                None => return,
            }
        };
        self.settings
            .update(cx, |s, cx| s.crash_prompt_sending(true, cx));
        cx.spawn(async move |_, cx| {
            let desc = if desc.is_empty() { None } else { Some(desc) };
            let result = cx
                .background_spawn(async move { crash::send_and_clear(pending, desc) })
                .await;
            settings.update(cx, |s, cx| s.dismiss_crash_prompt(cx)).ok();
            let msg = match result {
                Ok(_) => "Crash report sent. Thank you!".to_string(),
                Err(err) => format!("Could not send crash report: {err}"),
            };
            toasts.update(cx, |t, cx| t.show(msg, cx)).ok();
        })
        .detach();
    }

    pub fn dismiss_crash(&mut self, cx: &mut Context<Self>) {
        let pending = match &self.settings.read(cx).crash_prompt {
            Some(p) => p.pending.clone(),
            None => return,
        };
        // "Don't Send" is a PERMANENT opt-out (Tauri parity — see
        // src/App.svelte `handleCrashDialogResolved`): disable crash reporting
        // (persisted to `.app-state.json`) and toast, in addition to discarding
        // the pending reports. GPUI previously only discarded + re-prompted.
        self.settings.update(cx, |s, cx| {
            s.set_crash_enabled(false, cx);
            s.dismiss_crash_prompt(cx);
        });
        self.toasts.update(cx, |t, cx| {
            t.show("Crash reporting disabled. Re-enable in Settings.", cx)
        });
        cx.background_spawn(async move { crash::discard(&pending) })
            .detach();
    }

    // ── Note + folder + image mutations (docs/spec/list.md) ──
    //
    // Each runs the disk op on the background executor after registering
    // watcher suppression (inside `vault::*`), then applies the store change +
    // search reindex + toast. Delete is optimistic-with-revert; create/move
    // apply after success (the collision-resolved id needs the disk result).

    fn prune_tabs(&mut self, cx: &mut Context<Self>) {
        let valid: HashSet<String> = self
            .notes
            .read(cx)
            .notes()
            .iter()
            .map(|n| n.id.clone())
            .collect();
        self.tabs.update(cx, |t, cx| {
            t.state.prune_missing(|id| valid.contains(id));
            cx.notify();
        });
    }

    fn open_note_id(&mut self, id: String, mode: OpenMode, cx: &mut Context<Self>) {
        self.mutate_tabs(cx, move |t| {
            t.open_note(Some(id), mode);
        });
    }

    // ── Editor session accessors + event handlers (M3) ──

    pub(crate) fn session(&self) -> &Entity<EditorSession> {
        &self.session
    }

    pub(crate) fn editor(&self) -> &Entity<MarkdownEditor> {
        &self.editor
    }

    pub(crate) fn tag_bar(&self) -> &Entity<TagBar> {
        &self.tag_bar
    }

    // ── Editor ↔ shell seams (M4b) ──

    /// Refresh the editor `NotesProvider`'s snapshot from the store (note ids in
    /// recency order for autocomplete + resolution; tag names for the tag bar's
    /// suggestions). Cheap; runs on every `NotesEvent`.
    fn refresh_notes_snapshot(&self, cx: &Context<Self>) {
        let store = self.notes.read(cx);
        let note_ids: Vec<String> = store.notes().iter().map(|n| n.id.clone()).collect();
        let tag_names: Vec<String> = store.tag_counts().into_keys().collect();
        if let Ok(mut snap) = self.notes_snapshot.lock() {
            snap.note_ids = note_ids;
            snap.tag_names = tag_names;
        }
    }

    /// A wikilink was clicked. A resolved link navigates (Cmd/Ctrl+click → a new
    /// background tab; the editor event collapses the modifier to a single
    /// `new_tab` bool, so Cmd+Shift+click's Foreground can't be distinguished
    /// and we default the new-tab case to Background — the common case). A
    /// broken link navigates too, creating the note on the fly (editor.md
    /// desktop create-on-missing).
    fn on_editor_open_note(
        &mut self,
        target: String,
        resolved: Option<String>,
        new_tab: bool,
        cx: &mut Context<Self>,
    ) {
        let mode = if new_tab {
            OpenMode::Background
        } else {
            OpenMode::Current
        };
        match resolved {
            Some(id) => self.open_note_id(id, mode, cx),
            None => self.create_and_open_missing(target, mode, cx),
        }
    }

    /// Create the note a broken wikilink points at, then open it (create-on-
    /// missing). The raw `[[target]]` inner text is split into (folder, title)
    /// via `split_id`; `vault::create_note_titled` `make_id`s + collision-
    /// resolves it, and we open the FINAL id, keeping body focus (list.md).
    fn create_and_open_missing(&mut self, target: String, mode: OpenMode, cx: &mut Context<Self>) {
        let (folder, title) = futo_notes_model::split_id(target.trim());
        if title.trim().is_empty() {
            return; // e.g. `[[ ]]` or `[[Folder/]]` — nothing to create.
        }
        let suppressions = self.suppressions.clone();
        cx.spawn(async move |this, cx| {
            let created = cx
                .background_spawn(async move {
                    vault::create_note_titled(&suppressions, &folder, &title)
                })
                .await;
            this.update(cx, |ws, cx| match created {
                Ok(meta) => {
                    let id = meta.id.clone();
                    let rel = format!("{id}.md");
                    ws.notes.update(cx, |n, cx| n.upsert(meta, cx));
                    ws.search.read(cx).service().notify_changed(rel);
                    ws.open_note_id(id, mode, cx);
                    ws.needs_editor_focus = true;
                    cx.notify();
                }
                Err(err) => {
                    ws.toasts
                        .update(cx, |t, cx| t.show(format!("Could not create note: {err}"), cx));
                }
            })
            .ok();
        })
        .detach();
    }

    /// A regular `[text](url)` link was clicked → hand it to the OS opener. Runs
    /// on the background executor (`open::that` spawns a helper process).
    fn open_external_url(&mut self, url: String, cx: &mut Context<Self>) {
        cx.background_spawn(async move {
            if let Err(err) = open::that(&url) {
                eprintln!("[gpui] failed to open url {url}: {err}");
            }
        })
        .detach();
    }

    /// The slash-menu "Image" command fired → pick an image off the UI thread,
    /// save it into the vault, then insert `![](filename)` at the caret.
    fn pick_and_insert_image(&mut self, cx: &mut Context<Self>) {
        let editor = self.editor.clone();
        let toasts = self.toasts.clone();
        let suppressions = self.suppressions.clone();
        cx.spawn(async move |_, cx| {
            // The native picker must not block the UI thread; AsyncFileDialog is
            // driven on the background executor (mirrors change_notes_dir).
            let picked = cx
                .background_spawn(async move {
                    rfd::AsyncFileDialog::new()
                        .add_filter(
                            "Images",
                            &[
                                "png", "jpg", "jpeg", "gif", "webp", "svg", "bmp", "ico", "avif",
                                "heic",
                            ],
                        )
                        .set_title("Insert image")
                        .pick_file()
                        .await
                        .map(|h| h.path().to_path_buf())
                })
                .await;
            let Some(path) = picked else {
                return;
            };
            // Read the bytes + extension and save into the vault on the
            // background executor (blocking I/O).
            let saved = cx
                .background_spawn(async move {
                    let ext = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or_default()
                        .to_string();
                    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
                    vault::save_image(&suppressions, &bytes, &ext)
                })
                .await;
            match saved {
                Ok(filename) => {
                    editor
                        .update(cx, |ed, cx| ed.insert_image_markdown(&filename, cx))
                        .ok();
                }
                Err(err) => {
                    toasts
                        .update(cx, |t, cx| t.show(format!("Could not add image: {err}"), cx))
                        .ok();
                }
            }
        })
        .detach();
    }

    /// A `create_and_open` finished: open the created note in the current tab and
    /// focus the body (list.md — desktop keeps body focus on create).
    fn on_session_created(&mut self, id: String, cx: &mut Context<Self>) {
        self.open_note_id(id, OpenMode::Current, cx);
        self.needs_editor_focus = true;
        cx.notify();
    }

    /// A title-edit save renamed the open note: the session already updated
    /// `NotesStore` + search + relinked backlinks; here we follow the id on the
    /// open tabs + the loaded-note tracker (mirrors the TS `onNoteRenamed`).
    fn on_session_rename(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        self.tabs.update(cx, |t, cx| {
            t.state.apply_rename(from, to);
            cx.notify();
        });
        if self.loaded_note.as_deref() == Some(from) {
            self.loaded_note = Some(to.to_string());
        }
        self.schedule_session_save(cx);
    }

    /// Delete a note permanently (list.md: no trash in the UI flow) behind a
    /// confirm; optimistic remove + revert-and-toast on failure.
    fn delete_note(&mut self, id: String, cx: &mut Context<Self>) {
        let rx = self.dialogs.update(cx, |d, cx| {
            d.confirm(
                "Delete this note?",
                "This action cannot be undone.",
                "Delete",
                true,
                cx,
            )
        });
        let suppressed = self.suppressions.clone();
        let id2 = id;
        cx.spawn(async move |this, cx| {
            if !rx.await.unwrap_or(false) {
                return;
            }
            // Optimistic: snapshot the row, remove it, null any tab pointing at it.
            let snapshot = this
                .update(cx, |ws, cx| {
                    let meta = ws.notes.read(cx).get(&id2).cloned();
                    ws.notes.update(cx, |n, cx| n.remove(&id2, cx));
                    ws.prune_tabs(cx);
                    ws.load_active_into_editor(cx);
                    meta
                })
                .ok()
                .flatten();
            let del = {
                let s = suppressed.clone();
                let i = id2.clone();
                cx.background_spawn(async move { vault::delete_note_permanent(&s, &i) })
                    .await
            };
            this.update(cx, |ws, cx| match del {
                Ok(()) => {
                    ws.search.read(cx).service().notify_removed(format!("{id2}.md"));
                    ws.schedule_session_save(cx);
                    // Auto-push the delete to peers (no-op when not connected).
                    ws.notify_sync_local_change(cx);
                    ws.toasts.update(cx, |t, cx| t.show("Note deleted", cx));
                }
                Err(err) => {
                    if let Some(meta) = snapshot {
                        ws.notes.update(cx, |n, cx| n.upsert(meta, cx));
                    }
                    ws.toasts
                        .update(cx, |t, cx| t.show(format!("Delete failed: {err}"), cx));
                }
            })
            .ok();
        })
        .detach();
    }

    /// Move a note into `folder` (`""` = root): relinks backlinks + keeps its
    /// tab open under the new id. Used by the Move-to-folder picker and DnD.
    fn move_note_to(&mut self, id: String, folder: String, cx: &mut Context<Self>) {
        self.move_picker = None;
        let suppressed = self.suppressions.clone();
        let id2 = id;
        let folder2 = folder;
        cx.spawn(async move |this, cx| {
            let result = {
                let s = suppressed.clone();
                let i = id2.clone();
                let f = folder2.clone();
                cx.background_spawn(async move { vault::move_note(&s, &i, &f) }).await
            };
            this.update(cx, |ws, cx| match result {
                Ok(meta) => {
                    let final_id = meta.id.clone();
                    ws.notes.update(cx, |n, cx| n.rename(&id2, meta, cx));
                    ws.tabs.update(cx, |t, cx| {
                        t.state.apply_rename(&id2, &final_id);
                        cx.notify();
                    });
                    if ws.loaded_note.as_deref() == Some(id2.as_str()) {
                        ws.loaded_note = Some(final_id.clone());
                    }
                    ws.search
                        .read(cx)
                        .service()
                        .notify_renamed(format!("{id2}.md"), format!("{final_id}.md"));
                    ws.schedule_session_save(cx);
                    // Auto-push the move/rename to peers (no-op when not connected).
                    ws.notify_sync_local_change(cx);
                    let label = if folder2.is_empty() {
                        "Notes".to_string()
                    } else {
                        folder2.clone()
                    };
                    ws.toasts.update(cx, |t, cx| t.show(format!("Moved to {label}"), cx));
                }
                Err(err) => {
                    ws.toasts.update(cx, |t, cx| t.show(format!("Move failed: {err}"), cx));
                }
            })
            .ok();
        })
        .detach();
    }

    /// Copy a note's full filesystem path to the clipboard (list.md note menu).
    fn copy_note_path(&mut self, id: &str, cx: &mut Context<Self>) {
        let path = self.vault_root.join(format!("{id}.md"));
        cx.write_to_clipboard(ClipboardItem::new_string(path.to_string_lossy().to_string()));
        self.toasts.update(cx, |t, cx| t.show("Path copied", cx));
    }

    // ── Folder mutations ──

    fn sibling_folder_names(
        &self,
        parent: &str,
        exclude_path: Option<&str>,
        cx: &Context<Self>,
    ) -> Vec<String> {
        self.notes
            .read(cx)
            .folders()
            .iter()
            .filter_map(|f| {
                let (fparent, leaf) = match f.rsplit_once('/') {
                    Some((p, l)) => (p, l),
                    None => ("", f.as_str()),
                };
                if fparent == parent && Some(f.as_str()) != exclude_path {
                    Some(leaf.to_string())
                } else {
                    None
                }
            })
            .collect()
    }

    fn open_new_folder_dialog(&mut self, parent: String, cx: &mut Context<Self>) {
        let siblings = self.sibling_folder_names(&parent, None, cx);
        self.folder_dialog
            .update(cx, |d, cx| d.open_create(parent, siblings, cx));
        cx.notify();
    }

    fn open_rename_folder_dialog(&mut self, path: String, cx: &mut Context<Self>) {
        let parent = path
            .rsplit_once('/')
            .map(|(p, _)| p.to_string())
            .unwrap_or_default();
        let siblings = self.sibling_folder_names(&parent, Some(&path), cx);
        self.folder_dialog
            .update(cx, |d, cx| d.open_rename(path, siblings, cx));
        cx.notify();
    }

    fn perform_folder_action(&mut self, action: FolderNameAction, cx: &mut Context<Self>) {
        match action {
            FolderNameAction::Create { parent, name } => {
                let full = if parent.is_empty() {
                    name
                } else {
                    format!("{parent}/{name}")
                };
                self.create_folder(full, cx);
            }
            FolderNameAction::Rename { path, parent, name } => {
                let new_path = if parent.is_empty() {
                    name
                } else {
                    format!("{parent}/{name}")
                };
                self.perform_folder_rename(path, new_path, None, cx);
            }
        }
    }

    fn create_folder(&mut self, path: String, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let result = {
                let p = path.clone();
                cx.background_spawn(async move { vault::create_folder(&p) }).await
            };
            this.update(cx, |ws, cx| match result {
                Ok(created) => {
                    ws.notes.update(cx, |n, cx| n.add_folder(&created, cx));
                    ws.schedule_session_save(cx);
                }
                Err(err) => {
                    ws.toasts.update(cx, |t, cx| t.show(err, cx));
                }
            })
            .ok();
        })
        .detach();
    }

    /// Rename/move a folder subtree; follows open tabs to the new ids, rescans,
    /// and reindexes. `toast_label` (Some for a DnD move) toasts "Moved to …".
    fn perform_folder_rename(
        &mut self,
        from: String,
        new_path: String,
        toast_label: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let suppressed = self.suppressions.clone();
        cx.spawn(async move |this, cx| {
            let result = {
                let s = suppressed.clone();
                let f = from.clone();
                let n = new_path.clone();
                cx.background_spawn(async move { vault::rename_folder(&s, &f, &n) }).await
            };
            match result {
                Err(err) => {
                    this.update(cx, |ws, cx| {
                        let msg = if err.is_empty() {
                            "Failed to rename folder".to_string()
                        } else {
                            err
                        };
                        ws.toasts.update(cx, |t, cx| t.show(msg, cx));
                    })
                    .ok();
                }
                Ok(pairs) => {
                    let snap = cx.background_spawn(async move { vault::load_snapshot() }).await;
                    this.update(cx, |ws, cx| {
                        for (old, new) in &pairs {
                            ws.tabs.update(cx, |t, cx| {
                                t.state.apply_rename(old, new);
                                cx.notify();
                            });
                            if ws.loaded_note.as_deref() == Some(old.as_str()) {
                                ws.loaded_note = Some(new.clone());
                            }
                        }
                        if let Ok(snap) = snap {
                            ws.notes
                                .update(cx, |s, cx| s.set_all(snap.notes, snap.folders, cx));
                        }
                        ws.prune_tabs(cx);
                        ws.load_active_into_editor(cx);
                        ws.search.read(cx).service().rescan();
                        ws.schedule_session_save(cx);
                        // Auto-push the folder rename/move (relinked notes) to
                        // peers (no-op when not connected).
                        ws.notify_sync_local_change(cx);
                        if let Some(label) = toast_label {
                            ws.toasts
                                .update(cx, |t, cx| t.show(format!("Moved to {label}"), cx));
                        }
                    })
                    .ok();
                }
            }
        })
        .detach();
    }

    /// DnD: drop folder `from` onto folder `to` (`""` = root) → move it in.
    fn drag_move_folder(&mut self, from: String, to: String, cx: &mut Context<Self>) {
        let leaf = from.rsplit('/').next().unwrap_or(&from).to_string();
        let new_path = if to.is_empty() {
            leaf
        } else {
            format!("{to}/{leaf}")
        };
        if new_path == from {
            return;
        }
        let label = if to.is_empty() {
            "Notes".to_string()
        } else {
            to
        };
        self.perform_folder_rename(from, new_path, Some(label), cx);
    }

    /// Delete a folder (list.md move-up semantic) behind a confirm, then rescan.
    fn delete_folder(&mut self, path: String, cx: &mut Context<Self>) {
        let rx = self.dialogs.update(cx, |d, cx| {
            d.confirm(
                "Delete folder",
                "Delete this folder? Notes inside it will be moved to the parent folder.",
                "Delete",
                true,
                cx,
            )
        });
        cx.spawn(async move |this, cx| {
            if !rx.await.unwrap_or(false) {
                return;
            }
            let del = {
                let p = path.clone();
                cx.background_spawn(async move { vault::delete_folder_move_up(&p) }).await
            };
            match del {
                Err(err) => {
                    this.update(cx, |ws, cx| {
                        let msg = if err.is_empty() {
                            "Failed to delete folder".to_string()
                        } else {
                            err
                        };
                        ws.toasts.update(cx, |t, cx| t.show(msg, cx));
                    })
                    .ok();
                }
                Ok(moved) => {
                    let snap = cx.background_spawn(async move { vault::load_snapshot() }).await;
                    this.update(cx, |ws, cx| {
                        if let Ok(snap) = snap {
                            ws.notes
                                .update(cx, |s, cx| s.set_all(snap.notes, snap.folders, cx));
                        }
                        ws.prune_tabs(cx);
                        ws.load_active_into_editor(cx);
                        ws.search.read(cx).service().rescan();
                        ws.schedule_session_save(cx);
                        // Auto-push the folder delete (moved-up notes) to peers
                        // (no-op when not connected).
                        ws.notify_sync_local_change(cx);
                        let msg = if moved > 0 {
                            format!(
                                "Folder deleted; moved {moved} note{}",
                                if moved > 1 { "s" } else { "" }
                            )
                        } else {
                            "Folder deleted".to_string()
                        };
                        ws.toasts.update(cx, |t, cx| t.show(msg, cx));
                    })
                    .ok();
                }
            }
        })
        .detach();
    }

    /// Delete an image blob (list.md images tab) behind a confirm; does NOT
    /// rewrite notes referencing it. Reloads the sidebar's image list after.
    fn delete_image(&mut self, name: String, cx: &mut Context<Self>) {
        let rx = self.dialogs.update(cx, |d, cx| {
            d.confirm(
                "Delete image",
                format!("Delete \u{201c}{name}\u{201d}? Notes that reference it will show a broken image."),
                "Delete",
                true,
                cx,
            )
        });
        cx.spawn(async move |this, cx| {
            if !rx.await.unwrap_or(false) {
                return;
            }
            let del = {
                let n = name.clone();
                cx.background_spawn(async move { vault::delete_image(&n) }).await
            };
            this.update(cx, |ws, cx| match del {
                Ok(()) => {
                    ws.sidebar.update(cx, |s, cx| s.reload_images(cx));
                    ws.toasts.update(cx, |t, cx| t.show("Image deleted", cx));
                }
                Err(err) => {
                    ws.toasts.update(cx, |t, cx| t.show(format!("Delete failed: {err}"), cx));
                }
            })
            .ok();
        })
        .detach();
    }

    // ── Rendering ──

    fn render_main_pane(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let active = self.active_note_id(cx);
        match active {
            Some(id) if id != NEW => editor_host::render_editor_host(self, cx),
            _ => {
                let store = self.notes.read(cx);
                let notes = store.notes().to_vec();
                let loaded = store.loaded();
                let workspace = cx.entity();
                for_you_feed(
                    &notes,
                    loaded,
                    move |id, modifiers, middle, _, cx| {
                        workspace.update(cx, |this, cx| {
                            this.open_from_click(id, modifiers, middle, cx)
                        });
                    },
                    cx,
                )
            }
        }
    }

    fn render_overlays(&self, cx: &mut Context<Self>) -> Vec<gpui::AnyElement> {
        let theme = cx.global::<Theme>().clone();
        let colors = theme.colors;
        let mut overlays = Vec::new();

        // Settings sheet (bottom of the modal stack — the full-reset confirm
        // dialog below renders after it, so it lands on top).
        if self.settings.read(cx).open {
            overlays.push(settings_sheet::render_settings_sheet(self, cx));
        }
        // Crash-report dialog (launch-time; independent of the sheet).
        if self.settings.read(cx).crash_prompt.is_some() {
            overlays.push(settings_sheet::render_crash_dialog(self, cx));
        }

        // Search popup (Cmd/Ctrl+P). Its own render draws the full-screen scrim
        // + centered panel; a confirm dialog / toast below lands on top.
        if self.search_popup.read(cx).is_open() {
            overlays.push(self.search_popup.clone().into_any_element());
        }

        // New-folder / Rename-folder dialog.
        if self.folder_dialog.read(cx).is_open() {
            overlays.push(self.folder_dialog.clone().into_any_element());
        }

        // Move-to-folder picker.
        if self.move_picker.is_some() {
            let folders = self.notes.read(cx).folders().to_vec();
            let note_id = self.move_picker.clone();
            overlays.push(folder_picker::render_move_picker(
                &folders,
                move |ws, folder, _window, cx| {
                    if let Some(id) = note_id.clone() {
                        ws.move_note_to(id, folder, cx);
                    }
                },
                |ws, _window, cx| {
                    ws.move_picker = None;
                    cx.notify();
                },
                cx,
            ));
        }

        if let Some(dialog) = self.dialogs.read(cx).active_confirm() {
            let title = dialog.title.clone();
            let body = dialog.body.clone();
            let confirm_label = dialog.confirm_label.clone();
            let destructive = dialog.destructive;
            let dialogs_cancel = self.dialogs.clone();
            let dialogs_ok = self.dialogs.clone();
            overlays.push(
                div()
                    .absolute()
                    .inset_0()
                    .bg(theme.overlay())
                    // Modal: block interaction with the sheet/workspace behind.
                    .occlude()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .w(px(380.))
                            .bg(colors.bg)
                            .rounded(px(12.))
                            .border_1()
                            .border_color(colors.border)
                            .p_5()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(
                                div()
                                    .text_size(px(15.))
                                    .font_weight(gpui::FontWeight::SEMIBOLD)
                                    .child(title),
                            )
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(colors.muted)
                                    .child(body),
                            )
                            .child(
                                div()
                                    .flex()
                                    .justify_end()
                                    .gap_2()
                                    .child(button("confirm-cancel", "Cancel").on_click(
                                        move |_, _, cx| {
                                            dialogs_cancel
                                                .update(cx, |d, cx| d.resolve_confirm(false, cx));
                                        },
                                    ))
                                    .child(
                                        button("confirm-ok", confirm_label)
                                            .kind(if destructive {
                                                ButtonKind::Danger
                                            } else {
                                                ButtonKind::Primary
                                            })
                                            .on_click(move |_, _, cx| {
                                                dialogs_ok
                                                    .update(cx, |d, cx| d.resolve_confirm(true, cx));
                                            }),
                                    ),
                            ),
                    )
                    .into_any_element(),
            );
        }

        if let Some(message) = self.toasts.read(cx).current() {
            overlays.push(
                div()
                    .absolute()
                    .bottom(px(24.))
                    .left_0()
                    .right_0()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .px_4()
                            .py_2()
                            .rounded(px(999.))
                            .bg(colors.text)
                            .text_color(colors.bg)
                            .text_size(px(13.))
                            .child(SharedString::from(message.to_string())),
                    )
                    .into_any_element(),
            );
        }

        overlays
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // Install the window-close flush hook once (needs a `Window`): persist
        // the open note's pending edit before the window closes.
        if !self.close_hook_installed {
            self.close_hook_installed = true;
            let this = cx.entity().downgrade();
            window.on_window_should_close(cx, move |_window, cx| {
                this.update(cx, |ws, cx| ws.session.update(cx, |s, cx| s.flush_blocking(cx)))
                    .ok();
                true
            });
        }

        // A just-closed modal (search popup) left focus on a destroyed element;
        // return it to the workspace root so tab/editor shortcuts dispatch.
        if self.needs_focus_return {
            self.needs_focus_return = false;
            window.focus(&self.focus_handle);
        }
        // A freshly-created / opened note wants the caret in the body (list.md).
        if self.needs_editor_focus {
            self.needs_editor_focus = false;
            self.editor.read(cx).focus(window);
        }
        // A just-opened Settings sheet wants focus on its scrim so Escape can
        // dismiss it without a click first.
        if self.needs_settings_focus {
            self.needs_settings_focus = false;
            window.focus(&self.settings_focus);
        }
        let colors = cx.global::<Theme>().colors;
        let strip = render_tab_strip(self, cx);
        let main = self.render_main_pane(cx);
        let overlays = self.render_overlays(cx);

        div()
            .key_context("Workspace")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.bg)
            .text_color(colors.text)
            .on_action(cx.listener(Self::on_new_tab))
            .on_action(cx.listener(Self::on_close_tab))
            .on_action(cx.listener(Self::on_reopen_closed))
            .on_action(cx.listener(Self::on_next_tab))
            .on_action(cx.listener(Self::on_prev_tab))
            .on_action(cx.listener(|this, _: &ActivateTab1, _, cx| this.activate_index(0, cx)))
            .on_action(cx.listener(|this, _: &ActivateTab2, _, cx| this.activate_index(1, cx)))
            .on_action(cx.listener(|this, _: &ActivateTab3, _, cx| this.activate_index(2, cx)))
            .on_action(cx.listener(|this, _: &ActivateTab4, _, cx| this.activate_index(3, cx)))
            .on_action(cx.listener(|this, _: &ActivateTab5, _, cx| this.activate_index(4, cx)))
            .on_action(cx.listener(|this, _: &ActivateTab6, _, cx| this.activate_index(5, cx)))
            .on_action(cx.listener(|this, _: &ActivateTab7, _, cx| this.activate_index(6, cx)))
            .on_action(cx.listener(|this, _: &ActivateTab8, _, cx| this.activate_index(7, cx)))
            .on_action(cx.listener(Self::on_activate_last))
            .on_action(cx.listener(Self::on_new_note))
            .on_action(cx.listener(Self::on_open_search))
            .on_action(cx.listener(Self::on_open_settings))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .child(strip)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_row()
                    .when(!self.sidebar_collapsed, |el| {
                        el.child(
                            div()
                                .w(px(self.sidebar_width))
                                .h_full()
                                .flex_none()
                                .bg(colors.surface)
                                .border_r_1()
                                .border_color(colors.border)
                                .child(self.sidebar.clone()),
                        )
                        // Resize divider (min 200px; nav.md "Desktop shell").
                        .child(
                            div()
                                .id("sidebar-resizer")
                                .w(px(5.))
                                .h_full()
                                .flex_none()
                                .cursor(CursorStyle::ResizeLeftRight)
                                .hover(move |s| s.bg(colors.border))
                                .on_mouse_down(
                                    MouseButton::Left,
                                    cx.listener(|this, _, _, cx| {
                                        this.resizing_sidebar = true;
                                        cx.notify();
                                    }),
                                ),
                        )
                    })
                    .child(div().flex_1().h_full().min_w_0().child(main)),
            )
            .children(overlays)
    }
}

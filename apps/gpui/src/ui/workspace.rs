//! Root view: the tab strip, then sidebar + main pane (For-You feed when the
//! active tab has no note, editor otherwise), plus the toast / confirm-dialog
//! overlays.
//!
//! M2 landed: multi-tab (`Tabs`/`TabsState`), the tab strip, keyboard
//! shortcuts (tabs.md), a resizable/collapsible sidebar, and per-vault session
//! persistence (`gpui-session.json`) with one-shot `.app-config.json`
//! migration. Note *saving* still lands in M3; per-tab **scroll** restore is a
//! no-op pending an editor-crate accessor (see the module notes below).

use std::collections::HashSet;
use std::path::PathBuf;
use std::time::Duration;

use crate::paths;
use crate::persist;
use crate::persist::session::SessionEntry;
use crate::services::{crash, vault};
use crate::store::dialogs::DialogState;
use crate::store::notes::{NotesEvent, NotesStore};
use crate::store::search::SearchController;
use crate::store::settings::{validate_server_url, SettingsState};
use crate::store::tabs::{OpenMode, Tabs, TabViewState, TabsState, NEW};
use crate::store::toasts::ToastState;
use crate::theme::{apply_theme_mode, Theme, ThemeMode};
use crate::ui::components::{button, ButtonKind};
use crate::ui::for_you::for_you_feed;
use crate::ui::search_popup::{SearchPopup, SearchPopupEvent};
use crate::ui::sidebar::{Sidebar, SidebarEvent};
use crate::ui::settings_sheet;
use crate::ui::tab_strip::render_tab_strip;
use futo_notes_editor::{EditorStyle, MarkdownEditor};
use gpui::{
    actions, div, prelude::*, px, Context, CursorStyle, Entity, FocusHandle, Focusable, Modifiers,
    MouseButton, MouseMoveEvent, MouseUpEvent, SharedString, Timer, Window,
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
    pub tabs: Entity<Tabs>,
    search_popup: Entity<SearchPopup>,

    /// The note id currently materialized in the editor (skip redundant reads).
    loaded_note: Option<String>,
    /// The tab-drag insertion slot (index in `[0, tab_count]`), if any.
    pub drop_target: Option<usize>,
    /// True while dragging the sidebar resize divider.
    resizing_sidebar: bool,
    /// Set when a modal (the search popup) closes; the next render returns
    /// focus to the workspace root so tab/editor shortcuts dispatch again.
    needs_focus_return: bool,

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

        cx.subscribe(&sidebar, |this: &mut Self, _, event: &SidebarEvent, cx| match event {
            SidebarEvent::OpenNote {
                id,
                modifiers,
                middle,
            } => this.open_from_click(id.clone(), *modifiers, *middle, cx),
            SidebarEvent::FoldersChanged => this.schedule_session_save(cx),
            SidebarEvent::ToggleCollapse => this.collapse_sidebar(cx),
            SidebarEvent::OpenSettings => this.open_settings(cx),
        })
        .detach();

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

        // Hydrate tabs/session after the first scan lands (needs valid ids).
        cx.subscribe(&notes, |this: &mut Self, _, event: &NotesEvent, cx| {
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
            tabs,
            search_popup,
            loaded_note: None,
            drop_target: None,
            resizing_sidebar: false,
            needs_focus_return: false,
            vault_root,
            vault_key,
            hydration_started: false,
            persist_generation: 0,
        }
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

    /// Load the active tab's note into the editor (background read), restoring
    /// its saved selection. Home / `new` tabs clear `loaded_note` so the main
    /// pane shows the For-You feed.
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
                let editor = self.editor.clone();
                let toasts = self.toasts.clone();
                cx.spawn(async move |_, cx| {
                    let read_id = id.clone();
                    let result = cx
                        .background_spawn(async move { vault::read_note(&read_id) })
                        .await;
                    match result {
                        Ok(content) => {
                            editor
                                .update(cx, |editor, cx| {
                                    editor.set_content(&content, cx);
                                    if let Some((a, b)) = sel {
                                        editor.set_selection(a, b, cx);
                                    }
                                })
                                .ok();
                        }
                        Err(err) => {
                            toasts
                                .update(cx, |toasts, cx| {
                                    toasts.show(format!("Could not open note: {err}"), cx)
                                })
                                .ok();
                        }
                    }
                })
                .detach();
            }
            _ => {
                self.loaded_note = None;
            }
        }
        cx.notify();
    }

    /// Central tab mutation: snapshot the outgoing view-state, run the change,
    /// load the newly-active note if it changed, and schedule a session save.
    fn mutate_tabs(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut TabsState)) {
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
        // Note creation lands in M3.
        self.toasts
            .update(cx, |t, cx| t.show("New note coming soon", cx));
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
    }

    pub fn close_settings(&mut self, cx: &mut Context<Self>) {
        self.settings.update(cx, |s, cx| s.close_sheet(cx));
    }

    /// Persist the chosen theme mode AND apply it to the window immediately.
    pub fn set_theme_mode(&mut self, mode: ThemeMode, window: &mut Window, cx: &mut Context<Self>) {
        self.settings.update(cx, |s, cx| s.set_theme(mode, cx));
        apply_theme_mode(mode, window, cx);
    }

    pub fn clear_reset(&mut self, cx: &mut Context<Self>) {
        self.settings.update(cx, |s, cx| s.clear_reset(cx));
    }

    /// Connect (M6 scope): validate the URL scheme, persist it to app-state so
    /// M7's connect picks it up, and toast that connection is not yet wired.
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
        self.settings.update(cx, |s, cx| s.set_server_url(url, cx));
        self.toasts
            .update(cx, |t, cx| t.show("Sync connection lands with M7", cx));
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
        self.settings
            .update(cx, |s, cx| s.dismiss_crash_prompt(cx));
        cx.background_spawn(async move { crash::discard(&pending) })
            .detach();
    }

    // ── Rendering ──

    fn render_main_pane(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let active = self.active_note_id(cx);
        match active {
            Some(id) if id != NEW => {
                let title = self
                    .notes
                    .read(cx)
                    .get(&id)
                    .map(|n| n.title.clone())
                    .unwrap_or_else(|| id.clone());
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex_none()
                            .w_full()
                            .px_6()
                            .py_3()
                            .child(
                                div()
                                    .text_size(px(16.))
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(SharedString::from(title)),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .px_6()
                            .pb_6()
                            .child(self.editor.clone()),
                    )
                    .into_any_element()
            }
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
        // A just-closed modal (search popup) left focus on a destroyed element;
        // return it to the workspace root so tab/editor shortcuts dispatch.
        if self.needs_focus_return {
            self.needs_focus_return = false;
            window.focus(&self.focus_handle);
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

//! Sidebar (docs/spec/list.md "Sidebar tabs"): a three-tab surface —
//! **files** (virtualized folder tree + rich note previews), **tags**, and
//! **images** — plus the header affordances (new note, new folder, tab
//! switcher, settings, collapse).
//!
//! The files tree carries the interaction surface: right-click context menus
//! on note + folder rows, and drag-and-drop (note→folder, folder→folder,
//! either→root) with 600 ms hover auto-expand. All mutations are *intents* —
//! the sidebar emits [`SidebarEvent`]s and the [`Workspace`](crate::ui::workspace)
//! (which owns `NotesStore`, dialogs, toasts, and the suppression map) performs
//! the disk op, optimistic store update, and search reindex. Tags are derived
//! live from `NotesStore`; images are listed off the vault root on demand.

use std::collections::HashSet;
use std::time::Duration;

use crate::services::vault::{self, ImageEntry};
use crate::store::notes::{NotesEvent, NotesStore};
use crate::theme::Theme;
use crate::ui::for_you::relative_time;
use serde::{Deserialize, Serialize};
use gpui::{
    actions, anchored, deferred, div, list, prelude::*, px, AnyElement, Context, Entity,
    EventEmitter, FocusHandle, ListAlignment, ListState, Modifiers, MouseButton, MouseDownEvent,
    Pixels, Point, SharedString, Timer, Window,
};

actions!(sidebar, [CloseContextMenu]);

/// How long a dragged item must hover a collapsed folder before it auto-expands
/// (docs/spec/list.md; matches FolderTreeView.svelte's 600 ms).
const HOVER_EXPAND_MS: u64 = 600;

#[derive(Debug, Clone, PartialEq)]
pub enum SidebarEvent {
    /// A note row was clicked; `modifiers`/`middle` drive the tab open-mode.
    OpenNote {
        id: String,
        modifiers: Modifiers,
        middle: bool,
    },
    /// The expanded-folder set changed (persist openFolders).
    FoldersChanged,
    /// The header collapse button was clicked.
    ToggleCollapse,
    /// The header gear button was clicked (open Settings).
    OpenSettings,
    /// Create a new "Untitled" note in `folder` (`""` = vault root).
    CreateNote { folder: String },
    /// Open the New-folder dialog for a new child under `parent` (`""` = root).
    RequestNewFolder { parent: String },
    /// Open the Rename-folder dialog for the folder at `path`.
    RequestRenameFolder { path: String },
    /// Delete the folder at `path` (confirm + move-up + relink).
    DeleteFolder { path: String },
    /// Open the Move-to-folder picker for the note `id`.
    RequestMoveNote { id: String },
    /// Delete the note `id` (confirm + permanent + prune ancestors).
    DeleteNote { id: String },
    /// Graph view stub (toast).
    GraphView,
    /// Copy the note's full filesystem path to the clipboard (+ toast).
    CopyPath { id: String },
    /// A drag dropped a note onto `folder` (`""` = root) → move.
    MoveNoteToFolder { id: String, folder: String },
    /// A drag dropped a folder onto `to` (`""` = root) → move.
    MoveFolderToFolder { from: String, to: String },
    /// Delete an image blob by leaf filename (confirm handled by the workspace).
    DeleteImage { name: String },
    /// The selected sidebar tab changed (persist `sidebarTab` in the session).
    TabChanged,
}

/// Which sidebar tab is showing (docs/spec/list.md sidebar tabs). Serialized
/// into `gpui-session.json` so the chosen tab is restored on the next launch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SidebarTab {
    #[default]
    Files,
    Tags,
    Images,
}

/// Typed drag payloads (like `DraggedTab` in `tab_strip`). Carry MIME-equivalent
/// identity for the sidebar's internal move DnD.
#[derive(Clone)]
pub struct DraggedNote {
    pub id: String,
}

#[derive(Clone)]
pub struct DraggedFolder {
    pub path: String,
}

/// The little floating chip painted under the cursor while dragging.
pub struct SidebarDragPreview {
    pub label: SharedString,
}

impl Render for SidebarDragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.global::<Theme>().colors;
        div()
            .px_2()
            .py_1()
            .rounded(px(6.))
            .bg(colors.surface)
            .border_1()
            .border_color(colors.primary)
            .text_size(px(12.))
            .text_color(colors.text)
            .child(self.label.clone())
    }
}

#[derive(Clone)]
enum MenuRow {
    Note { id: String },
    Folder { path: String },
}

struct ContextMenu {
    row: MenuRow,
    position: Point<Pixels>,
}

#[derive(Debug, Clone)]
enum TreeRow {
    Folder {
        path: String,
        name: SharedString,
        depth: usize,
        expanded: bool,
    },
    Note {
        id: String,
        title: SharedString,
        preview: SharedString,
        depth: usize,
    },
}

pub struct Sidebar {
    notes: Entity<NotesStore>,
    tab: SidebarTab,
    expanded: HashSet<String>,
    expanded_tags: HashSet<String>,
    rows: Vec<TreeRow>,
    list_state: ListState,
    context_menu: Option<ContextMenu>,
    menu_focus: FocusHandle,
    needs_menu_focus: bool,
    /// Folder currently under a drag (for the 600 ms auto-expand timer).
    drag_hover: Option<String>,
    hover_generation: u64,
    images: Vec<ImageEntry>,
    images_loading: bool,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Sidebar {
    pub fn new(notes: Entity<NotesStore>, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&notes, |this: &mut Self, _, event: &NotesEvent, cx| match event {
            NotesEvent::Loaded | NotesEvent::Changed => this.rebuild_rows(cx),
        })
        .detach();
        let mut this = Sidebar {
            notes,
            tab: SidebarTab::Files,
            expanded: HashSet::new(),
            expanded_tags: HashSet::new(),
            rows: Vec::new(),
            list_state: ListState::new(0, ListAlignment::Top, px(360.)),
            context_menu: None,
            menu_focus: cx.focus_handle(),
            needs_menu_focus: false,
            drag_hover: None,
            hover_generation: 0,
            images: Vec::new(),
            images_loading: false,
        };
        this.rebuild_rows(cx);
        this
    }

    fn toggle_folder(&mut self, path: &str, cx: &mut Context<Self>) {
        if !self.expanded.remove(path) {
            self.expanded.insert(path.to_string());
        }
        self.rebuild_rows(cx);
        cx.emit(SidebarEvent::FoldersChanged);
    }

    /// The expanded-folder paths (sorted, for a stable persisted snapshot).
    pub fn expanded_folders(&self) -> Vec<String> {
        let mut folders: Vec<String> = self.expanded.iter().cloned().collect();
        folders.sort();
        folders
    }

    /// Restore the expanded-folder set (session hydration). Does NOT emit
    /// `FoldersChanged` — this is a restore, not a user edit.
    pub fn set_expanded(&mut self, folders: impl IntoIterator<Item = String>, cx: &mut Context<Self>) {
        self.expanded = folders.into_iter().collect();
        self.rebuild_rows(cx);
    }

    fn set_tab(&mut self, tab: SidebarTab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        self.context_menu = None;
        // Re-list on every switch to Images — the watcher doesn't track image
        // blobs, so this is the freshness point (matches the Tauri on-demand list).
        if tab == SidebarTab::Images {
            self.reload_images(cx);
        }
        cx.emit(SidebarEvent::TabChanged);
        cx.notify();
    }

    /// The currently-selected sidebar tab (persisted in the session).
    pub fn active_tab(&self) -> SidebarTab {
        self.tab
    }

    /// Restore the selected tab (session hydration). Lists images if that's
    /// the restored tab. Does NOT emit `TabChanged` — this is a restore, not a
    /// user edit (mirrors `set_expanded`).
    pub fn set_active_tab(&mut self, tab: SidebarTab, cx: &mut Context<Self>) {
        if self.tab == tab {
            return;
        }
        self.tab = tab;
        if tab == SidebarTab::Images {
            self.reload_images(cx);
        }
        cx.notify();
    }

    /// (Re)list the vault's images off the background executor. Called on the
    /// first switch to the Images tab and after a delete.
    pub fn reload_images(&mut self, cx: &mut Context<Self>) {
        self.images_loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_spawn(async move { vault::list_images() })
                .await;
            this.update(cx, |this, cx| {
                this.images = result.unwrap_or_default();
                this.images_loading = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn open_context_menu(&mut self, row: MenuRow, position: Point<Pixels>, cx: &mut Context<Self>) {
        self.context_menu = Some(ContextMenu { row, position });
        self.needs_menu_focus = true;
        cx.notify();
    }

    fn close_context_menu(&mut self, _: &CloseContextMenu, _: &mut Window, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            cx.notify();
        }
    }

    fn dismiss_menu(&mut self, cx: &mut Context<Self>) {
        if self.context_menu.take().is_some() {
            cx.notify();
        }
    }

    fn toggle_tag(&mut self, tag: &str, cx: &mut Context<Self>) {
        if !self.expanded_tags.remove(tag) {
            self.expanded_tags.insert(tag.to_string());
        }
        cx.notify();
    }

    /// Arm the hover auto-expand timer for a collapsed folder under a drag.
    fn folder_drag_hover(&mut self, path: String, cx: &mut Context<Self>) {
        if self.expanded.contains(&path) || self.drag_hover.as_deref() == Some(path.as_str()) {
            return;
        }
        self.drag_hover = Some(path.clone());
        self.hover_generation += 1;
        let generation = self.hover_generation;
        cx.spawn(async move |this, cx| {
            Timer::after(Duration::from_millis(HOVER_EXPAND_MS)).await;
            this.update(cx, |this, cx| {
                if this.hover_generation == generation
                    && this.drag_hover.as_deref() == Some(path.as_str())
                    && !this.expanded.contains(&path)
                {
                    this.expanded.insert(path.clone());
                    this.rebuild_rows(cx);
                    cx.emit(SidebarEvent::FoldersChanged);
                }
            })
            .ok();
        })
        .detach();
    }

    fn rebuild_rows(&mut self, cx: &mut Context<Self>) {
        let store = self.notes.read(cx);
        let folders = store.folders().to_vec();
        let mut rows = Vec::new();
        self.push_level(&folders, store, "", 0, &mut rows);
        self.rows = rows;
        self.list_state.reset(self.rows.len());
        cx.notify();
    }

    fn push_level(
        &self,
        folders: &[String],
        store: &NotesStore,
        parent: &str,
        depth: usize,
        rows: &mut Vec<TreeRow>,
    ) {
        fn direct_child_name<'a>(parent: &str, path: &'a str) -> Option<&'a str> {
            let rest = if parent.is_empty() {
                path
            } else {
                path.strip_prefix(parent)?.strip_prefix('/')?
            };
            (!rest.is_empty() && !rest.contains('/')).then_some(rest)
        }

        for folder in folders {
            if let Some(name) = direct_child_name(parent, folder) {
                let expanded = self.expanded.contains(folder);
                rows.push(TreeRow::Folder {
                    path: folder.clone(),
                    name: name.to_string().into(),
                    depth,
                    expanded,
                });
                if expanded {
                    self.push_level(folders, store, folder, depth + 1, rows);
                }
            }
        }

        for note in store.notes() {
            if note.folder == parent {
                rows.push(TreeRow::Note {
                    id: note.id.clone(),
                    title: note.title.clone().into(),
                    preview: note.rich_preview.clone().into(),
                    depth,
                });
            }
        }
    }

    fn render_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let Some(row) = self.rows.get(ix).cloned() else {
            return div().into_any_element();
        };
        let colors = cx.global::<Theme>().colors;
        let mut drop_tint = colors.primary;
        drop_tint.a = 0.10;

        match row {
            TreeRow::Folder {
                path,
                name,
                depth,
                expanded,
            } => {
                let chevron = if expanded { "▾" } else { "▸" };
                let toggle_path = path.clone();
                let menu_path = path.clone();
                let drop_note_path = path.clone();
                let drop_folder_path = path.clone();
                let hover_note_path = path.clone();
                let hover_folder_path = path.clone();
                let drag_path = path.clone();
                let drag_label: SharedString = name.clone();
                div()
                    .id(SharedString::from(format!("folder-{path}")))
                    .w_full()
                    .px_2()
                    .py_1()
                    .pl(px(8. + depth as f32 * 14.))
                    .flex()
                    .items_center()
                    .gap_1()
                    .cursor_pointer()
                    .rounded(px(6.))
                    .hover(move |s| s.bg(colors.border))
                    .drag_over::<DraggedNote>(move |s, _, _, _| s.bg(drop_tint))
                    .drag_over::<DraggedFolder>(move |s, _, _, _| s.bg(drop_tint))
                    .on_drag(
                        DraggedFolder { path: drag_path },
                        move |_payload, _pt, _window, cx| {
                            let label = drag_label.clone();
                            cx.new(|_| SidebarDragPreview { label })
                        },
                    )
                    .on_drop::<DraggedNote>(cx.listener(move |_, dragged: &DraggedNote, _, cx| {
                        cx.emit(SidebarEvent::MoveNoteToFolder {
                            id: dragged.id.clone(),
                            folder: drop_note_path.clone(),
                        });
                    }))
                    .on_drop::<DraggedFolder>(cx.listener(move |_, dragged: &DraggedFolder, _, cx| {
                        // Reject dropping a folder onto itself or a descendant.
                        let from = &dragged.path;
                        let into_self = from == &drop_folder_path;
                        let into_descendant =
                            drop_folder_path.starts_with(&format!("{from}/"));
                        if !into_self && !into_descendant {
                            cx.emit(SidebarEvent::MoveFolderToFolder {
                                from: from.clone(),
                                to: drop_folder_path.clone(),
                            });
                        }
                    }))
                    .on_drag_move::<DraggedNote>(cx.listener(move |this, _, _, cx| {
                        this.folder_drag_hover(hover_note_path.clone(), cx);
                    }))
                    .on_drag_move::<DraggedFolder>(cx.listener(move |this, _, _, cx| {
                        this.folder_drag_hover(hover_folder_path.clone(), cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.toggle_folder(&toggle_path, cx);
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.open_context_menu(
                                MenuRow::Folder {
                                    path: menu_path.clone(),
                                },
                                ev.position,
                                cx,
                            );
                        }),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(colors.muted)
                            .w(px(12.))
                            .child(chevron),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(colors.text)
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(name),
                    )
                    .into_any_element()
            }
            TreeRow::Note {
                id,
                title,
                preview,
                depth,
            } => {
                let id_mid = id.clone();
                let id_menu = id.clone();
                let drag_id = id.clone();
                let drag_label: SharedString = title.clone();
                let mut el = div()
                    .id(SharedString::from(format!("note-{id}")))
                    .w_full()
                    .px_2()
                    .py_1p5()
                    .pl(px(8. + depth as f32 * 14.))
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .cursor_pointer()
                    .rounded(px(6.))
                    .hover(move |s| s.bg(colors.border))
                    .on_drag(DraggedNote { id: drag_id }, move |_payload, _pt, _window, cx| {
                        let label = drag_label.clone();
                        cx.new(|_| SidebarDragPreview { label })
                    })
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
                            cx.emit(SidebarEvent::OpenNote {
                                id: id.clone(),
                                modifiers: ev.modifiers,
                                middle: false,
                            });
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
                            cx.emit(SidebarEvent::OpenNote {
                                id: id_mid.clone(),
                                modifiers: ev.modifiers,
                                middle: true,
                            });
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Right,
                        cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                            this.open_context_menu(
                                MenuRow::Note {
                                    id: id_menu.clone(),
                                },
                                ev.position,
                                cx,
                            );
                        }),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(colors.text)
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(title.clone()),
                    );
                if !preview.is_empty() {
                    el = el.child(crate::ui::rich_preview::rich_preview(
                        &preview, &title, &colors,
                    ));
                }
                // Subtle hairline below the interactive pill so multi-line note
                // rows stop bleeding into each other. Softer than the hover
                // fill (full `colors.border`) so hover/selection stays legible;
                // inset to the row's content indent so it reads as a tree
                // separator. Kept OUTSIDE the pill so the rounded hover survives.
                let mut divider = colors.border;
                divider.a = 0.6;
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(el)
                    .child(
                        div()
                            .h(px(1.))
                            .ml(px(8. + depth as f32 * 14.))
                            .mr(px(8.))
                            .bg(divider),
                    )
                    .into_any_element()
            }
        }
    }

    // ── Header ──

    fn tab_button(
        &self,
        id: &'static str,
        glyph: &'static str,
        tab: SidebarTab,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.global::<Theme>().colors;
        let active = self.tab == tab;
        let mut tint = colors.primary;
        tint.a = 0.14;
        let mut btn = div()
            .id(id)
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.))
            .cursor_pointer()
            .text_size(px(13.))
            .child(glyph)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, _, cx| this.set_tab(tab, cx)),
            );
        if active {
            btn = btn.bg(tint).text_color(colors.primary);
        } else {
            btn = btn
                .text_color(colors.muted)
                .hover(move |s| s.bg(colors.border).text_color(colors.text));
        }
        btn.into_any_element()
    }

    fn action_button(
        &self,
        id: &'static str,
        glyph: &'static str,
        event: SidebarEvent,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let colors = cx.global::<Theme>().colors;
        div()
            .id(id)
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(5.))
            .cursor_pointer()
            .text_size(px(14.))
            .text_color(colors.muted)
            .hover(move |s| s.bg(colors.border).text_color(colors.text))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |_, _, _, cx| cx.emit(event.clone())),
            )
            .child(glyph)
            .into_any_element()
    }

    fn render_header(&mut self, cx: &mut Context<Self>) -> AnyElement {
        div()
            .flex_none()
            .px_2()
            .py_2()
            .flex()
            .items_center()
            .justify_between()
            .gap_1()
            // Tab switcher (files / tags / images).
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .child(self.tab_button("sidebar-tab-files", "🗎", SidebarTab::Files, cx))
                    .child(self.tab_button("sidebar-tab-tags", "#", SidebarTab::Tags, cx))
                    .child(self.tab_button("sidebar-tab-images", "🖼", SidebarTab::Images, cx)),
            )
            // Actions: new note, new folder, settings, collapse.
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .child(self.action_button(
                        "sidebar-new-note",
                        "+",
                        SidebarEvent::CreateNote {
                            folder: String::new(),
                        },
                        cx,
                    ))
                    .child(self.action_button(
                        "sidebar-new-folder",
                        "🗀",
                        SidebarEvent::RequestNewFolder {
                            parent: String::new(),
                        },
                        cx,
                    ))
                    .child(self.action_button("sidebar-settings", "⚙", SidebarEvent::OpenSettings, cx))
                    .child(self.action_button("sidebar-collapse", "«", SidebarEvent::ToggleCollapse, cx)),
            )
            .into_any_element()
    }

    // ── Body: files / tags / images ──

    fn render_files(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.global::<Theme>().colors;
        let loaded = self.notes.read(cx).loaded();
        let empty = self.notes.read(cx).is_empty();
        let mut root_tint = colors.primary;
        root_tint.a = 0.06;

        if loaded && empty {
            return div()
                .px_3()
                .py_2()
                .text_size(px(12.))
                .text_color(colors.muted)
                .child("No notes yet. Tap + to create one.")
                .into_any_element();
        }

        let entity = cx.entity();
        // The whole list area is the root drop zone; folder rows (inner) consume
        // a drop first (bubble is innermost-first), so this only fires for drops
        // NOT landing on a folder row → move to the vault root.
        div()
            .flex_1()
            .min_h_0()
            .drag_over::<DraggedNote>(move |s, _, _, _| s.bg(root_tint))
            .drag_over::<DraggedFolder>(move |s, _, _, _| s.bg(root_tint))
            .on_drop::<DraggedNote>(cx.listener(|_, dragged: &DraggedNote, _, cx| {
                cx.emit(SidebarEvent::MoveNoteToFolder {
                    id: dragged.id.clone(),
                    folder: String::new(),
                });
            }))
            .on_drop::<DraggedFolder>(cx.listener(|_, dragged: &DraggedFolder, _, cx| {
                // A root-level folder is already at root — no-op.
                if dragged.path.contains('/') {
                    cx.emit(SidebarEvent::MoveFolderToFolder {
                        from: dragged.path.clone(),
                        to: String::new(),
                    });
                }
            }))
            .child(
                list(self.list_state.clone(), move |ix, _window, cx| {
                    entity.update(cx, |this, cx| this.render_row(ix, cx))
                })
                .size_full()
                .px_1(),
            )
            .into_any_element()
    }

    fn render_tags(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.global::<Theme>().colors;
        let store = self.notes.read(cx);
        let counts = store.tag_counts();
        let mut badge_bg = colors.muted;
        badge_bg.a = 0.15;

        if counts.is_empty() {
            return div()
                .px_3()
                .py_2()
                .text_size(px(12.))
                .text_color(colors.muted)
                .child("No tags yet")
                .into_any_element();
        }

        // Pre-collect the expanded tags' notes (sorted by title) so the entity
        // borrow ends before we build listeners.
        let mut sections: Vec<(String, usize, bool, Vec<(String, SharedString)>)> = Vec::new();
        for (tag, count) in counts.iter() {
            let expanded = self.expanded_tags.contains(tag);
            let notes = if expanded {
                let mut list: Vec<(String, SharedString)> = store
                    .notes()
                    .iter()
                    .filter(|n| n.tags.iter().any(|t| t.to_lowercase() == *tag))
                    .map(|n| (n.id.clone(), SharedString::from(n.title.clone())))
                    .collect();
                list.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()));
                list
            } else {
                Vec::new()
            };
            sections.push((tag.clone(), *count, expanded, notes));
        }

        let mut body = div()
            .id("sidebar-tags-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .px_1();

        for (tag, count, expanded, notes) in sections {
            let chevron = if expanded { "▾" } else { "▸" };
            let toggle_tag = tag.clone();
            body = body.child(
                div()
                    .id(SharedString::from(format!("tag-{tag}")))
                    .w_full()
                    .px_2()
                    .py_1p5()
                    .flex()
                    .items_center()
                    .gap_1()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(colors.border))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| this.toggle_tag(&toggle_tag, cx)),
                    )
                    .child(
                        div()
                            .text_size(px(10.))
                            .text_color(colors.muted)
                            .w(px(12.))
                            .child(chevron),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .text_ellipsis()
                            .text_size(px(13.))
                            .text_color(colors.text)
                            .child(SharedString::from(format!("#{tag}"))),
                    )
                    .child(
                        div()
                            .flex_none()
                            .px(px(6.))
                            .py(px(1.))
                            .rounded(px(8.))
                            .bg(badge_bg)
                            .text_size(px(10.))
                            .text_color(colors.muted)
                            .child(SharedString::from(count.to_string())),
                    ),
            );

            for (id, title) in notes {
                body = body.child(
                    div()
                        .id(SharedString::from(format!("tag-note-{id}")))
                        .w_full()
                        .pl(px(26.))
                        .pr_2()
                        .py_1()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .text_size(px(12.))
                        .text_color(colors.muted)
                        .overflow_hidden()
                        .text_ellipsis()
                        .hover(move |s| s.bg(colors.border).text_color(colors.text))
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(move |_, ev: &MouseDownEvent, _, cx| {
                                cx.emit(SidebarEvent::OpenNote {
                                    id: id.clone(),
                                    modifiers: ev.modifiers,
                                    middle: false,
                                });
                            }),
                        )
                        .child(title),
                );
            }
        }
        body.into_any_element()
    }

    fn render_images(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let colors = cx.global::<Theme>().colors;

        if self.images_loading && self.images.is_empty() {
            return div()
                .px_3()
                .py_2()
                .text_size(px(12.))
                .text_color(colors.muted)
                .child("Loading images…")
                .into_any_element();
        }
        if self.images.is_empty() {
            return div()
                .px_3()
                .py_2()
                .text_size(px(12.))
                .text_color(colors.muted)
                .child("No images")
                .into_any_element();
        }

        let now = now_ms();
        let mut body = div()
            .id("sidebar-images-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap_0p5()
            .px_1();

        for img in self.images.clone() {
            let name = img.name.clone();
            let meta = format!(
                "{} · {}",
                format_size(img.size_bytes),
                relative_time(now, img.mtime_ms)
            );
            body = body.child(
                div()
                    .w_full()
                    .px_2()
                    .py_1p5()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(6.))
                    .hover(move |s| s.bg(colors.border))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap_0p5()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(colors.text)
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(SharedString::from(img.name.clone())),
                            )
                            .child(
                                div()
                                    .text_size(px(10.))
                                    .text_color(colors.muted)
                                    .child(SharedString::from(meta)),
                            ),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("img-del-{}", img.name)))
                            .flex_none()
                            .size(px(22.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .text_size(px(12.))
                            .text_color(colors.muted)
                            .hover(move |s| s.bg(colors.border).text_color(colors.danger))
                            .on_mouse_down(
                                MouseButton::Left,
                                cx.listener(move |_, _, _, cx| {
                                    cx.emit(SidebarEvent::DeleteImage { name: name.clone() });
                                }),
                            )
                            .child("🗑"),
                    ),
            );
        }
        body.into_any_element()
    }

    fn render_context_menu(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let menu = self.context_menu.as_ref()?;
        let colors = cx.global::<Theme>().colors;
        let items: Vec<(SharedString, SidebarEvent, bool)> = match &menu.row {
            MenuRow::Note { id } => vec![
                ("Graph view".into(), SidebarEvent::GraphView, false),
                ("Copy file path".into(), SidebarEvent::CopyPath { id: id.clone() }, false),
                (
                    "Move to folder…".into(),
                    SidebarEvent::RequestMoveNote { id: id.clone() },
                    false,
                ),
                ("Delete note".into(), SidebarEvent::DeleteNote { id: id.clone() }, true),
            ],
            MenuRow::Folder { path } => vec![
                (
                    "New note here".into(),
                    SidebarEvent::CreateNote { folder: path.clone() },
                    false,
                ),
                (
                    "New folder…".into(),
                    SidebarEvent::RequestNewFolder { parent: path.clone() },
                    false,
                ),
                (
                    "Rename…".into(),
                    SidebarEvent::RequestRenameFolder { path: path.clone() },
                    false,
                ),
                ("Delete".into(), SidebarEvent::DeleteFolder { path: path.clone() }, true),
            ],
        };

        let mut card = div()
            .occlude()
            .min_w(px(190.))
            .bg(colors.bg)
            .border_1()
            .border_color(colors.border)
            .rounded(px(8.))
            .shadow_lg()
            .py_1()
            .flex()
            .flex_col()
            .track_focus(&self.menu_focus)
            .key_context("SidebarMenu")
            .on_action(cx.listener(Self::close_context_menu))
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.dismiss_menu(cx)));

        for (label, event, destructive) in items {
            let text_color = if destructive { colors.danger } else { colors.text };
            card = card.child(
                div()
                    .id(SharedString::from(format!("menu-{label}")))
                    .w_full()
                    .px_3()
                    .py_1p5()
                    .cursor_pointer()
                    .text_size(px(13.))
                    .text_color(text_color)
                    .hover(move |s| s.bg(colors.border))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            cx.emit(event.clone());
                            this.dismiss_menu(cx);
                        }),
                    )
                    .child(label),
            );
        }

        Some(
            deferred(
                anchored()
                    .position(menu.position)
                    .snap_to_window_with_margin(px(8.))
                    .child(card),
            )
            .into_any_element(),
        )
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

fn format_size(bytes: u64) -> String {
    if bytes >= 1_048_576 {
        format!("{:.1} MB", bytes as f64 / 1_048_576.0)
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // A just-opened context menu grabs focus so Escape can dismiss it.
        if self.needs_menu_focus {
            self.needs_menu_focus = false;
            window.focus(&self.menu_focus);
        }

        let header = self.render_header(cx);
        let body = match self.tab {
            SidebarTab::Files => self.render_files(cx),
            SidebarTab::Tags => self.render_tags(cx),
            SidebarTab::Images => self.render_images(cx),
        };
        let menu = self.render_context_menu(cx);

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(header)
            .child(body)
            .children(menu)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_size_units() {
        assert_eq!(format_size(512), "512 B");
        assert_eq!(format_size(1536), "1.5 KB");
        assert_eq!(format_size(1_572_864), "1.5 MB");
    }
}

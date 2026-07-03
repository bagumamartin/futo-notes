//! Sidebar files tree (docs/spec/list.md "Sidebar tabs", files tab): a
//! virtualized folder tree — folders first (alphabetical), then notes
//! (most-recently-modified first), no "All notes" row, no per-folder counts.
//! Note rows render the rich multi-line preview (`make_rich_preview`) —
//! closing the desktop title-only gap (list.md:58). Tags/images tabs land
//! in M4.

use crate::store::notes::{NotesEvent, NotesStore};
use crate::theme::Theme;
use gpui::{
    div, list, prelude::*, px, AnyElement, Context, Entity, EventEmitter, ListAlignment,
    ListState, Modifiers, MouseButton, SharedString, Window,
};
use std::collections::HashSet;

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
    expanded: HashSet<String>,
    rows: Vec<TreeRow>,
    list_state: ListState,
}

impl EventEmitter<SidebarEvent> for Sidebar {}

impl Sidebar {
    pub fn new(notes: Entity<NotesStore>, cx: &mut Context<Self>) -> Self {
        cx.subscribe(&notes, |this: &mut Self, _, event: &NotesEvent, cx| {
            match event {
                NotesEvent::Loaded | NotesEvent::Changed => this.rebuild_rows(cx),
            }
        })
        .detach();
        let mut this = Sidebar {
            notes,
            expanded: HashSet::new(),
            rows: Vec::new(),
            list_state: ListState::new(0, ListAlignment::Top, px(360.)),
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

    fn rebuild_rows(&mut self, cx: &mut Context<Self>) {
        let store = self.notes.read(cx);
        let folders = store.folders().to_vec();
        let mut rows = Vec::new();
        self.push_level(&folders, store, "", 0, &mut rows);
        self.rows = rows;
        self.list_state.reset(self.rows.len());
        cx.notify();
    }

    /// Depth-first: child folders of `parent` (alphabetical), recursing into
    /// expanded ones, then the notes directly in `parent` (mtime desc, the
    /// store's order).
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

        match row {
            TreeRow::Folder {
                path,
                name,
                depth,
                expanded,
            } => {
                let chevron = if expanded { "▾" } else { "▸" };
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
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, _, _, cx| {
                            this.toggle_folder(&path, cx);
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
                let mut el = div()
                    .id(SharedString::from(format!("note-{id}")))
                    .w_full()
                    .px_2()
                    .py_1p5()
                    .pl(px(8. + depth as f32 * 14.))
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .cursor_pointer()
                    .rounded(px(6.))
                    .hover(move |s| s.bg(colors.border))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |_, ev: &gpui::MouseDownEvent, _, cx| {
                            cx.emit(SidebarEvent::OpenNote {
                                id: id.clone(),
                                modifiers: ev.modifiers,
                                middle: false,
                            });
                        }),
                    )
                    .on_mouse_down(
                        MouseButton::Middle,
                        cx.listener(move |_, ev: &gpui::MouseDownEvent, _, cx| {
                            cx.emit(SidebarEvent::OpenNote {
                                id: id_mid.clone(),
                                modifiers: ev.modifiers,
                                middle: true,
                            });
                        }),
                    )
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(gpui::FontWeight::MEDIUM)
                            .text_color(colors.text)
                            .overflow_hidden()
                            .text_ellipsis()
                            .child(title),
                    );
                if !preview.is_empty() {
                    el = el.child(
                        div()
                            .text_size(px(11.))
                            .text_color(colors.muted)
                            .overflow_hidden()
                            .child(preview),
                    );
                }
                el.into_any_element()
            }
        }
    }
}

impl Render for Sidebar {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.global::<Theme>().colors;
        let entity = cx.entity();
        let loaded = self.notes.read(cx).loaded();
        let empty = self.notes.read(cx).is_empty();

        div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .px_3()
                    .py_2()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .text_color(colors.muted)
                            .child("NOTES"),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap_1()
                            // Gear → open Settings (equivalent to DrawerSidebar's
                            // settings affordance on the Svelte shell).
                            .child(
                                div()
                                    .id("sidebar-settings")
                                    .size(px(20.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(4.))
                                    .cursor_pointer()
                                    .text_size(px(14.))
                                    .text_color(colors.muted)
                                    .hover(move |s| s.bg(colors.border).text_color(colors.text))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|_, _, _, cx| {
                                            cx.emit(SidebarEvent::OpenSettings)
                                        }),
                                    )
                                    .child("⚙"),
                            )
                            .child(
                                div()
                                    .id("sidebar-collapse")
                                    .size(px(20.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .rounded(px(4.))
                                    .cursor_pointer()
                                    .text_size(px(13.))
                                    .text_color(colors.muted)
                                    .hover(move |s| s.bg(colors.border).text_color(colors.text))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|_, _, _, cx| {
                                            cx.emit(SidebarEvent::ToggleCollapse)
                                        }),
                                    )
                                    .child("«"),
                            ),
                    ),
            )
            .child(if loaded && empty {
                div()
                    .px_3()
                    .py_2()
                    .text_size(px(12.))
                    .text_color(colors.muted)
                    .child("Nothing here yet")
                    .into_any_element()
            } else {
                list(self.list_state.clone(), move |ix, window, cx| {
                    entity.update(cx, |this, cx| this.render_row(ix, cx))
                })
                .flex_1()
                .px_1()
                .into_any_element()
            })
    }
}

//! Folder modals (docs/spec/list.md "Folder management" + "Note actions"):
//!
//!   - [`FolderNameDialog`] — the live-validated name input used by **New
//!     folder…** and **Rename…**. Ports the native shells' behavior the task
//!     calls for: the name is sanitized via the shared `sanitize_title` rule,
//!     and on a case-insensitive sibling collision the Create/Rename button is
//!     disabled and the dialog shows *"A folder with this name already
//!     exists"*. (The old Tauri `CreateFolderModal` validated only on submit;
//!     this matches the newer live iOS/Android dialogs.)
//!   - [`render_move_picker`] — the **Move to folder…** destination picker: a
//!     root "Notes" row + the folder tree (nesting shown). Picking a row moves
//!     the note (the workspace relinks + keeps its tab open under the new id).

use gpui::{
    div, prelude::*, px, App, Context, Entity, EventEmitter, FocusHandle, Focusable, SharedString,
    Window,
};

use crate::theme::Theme;
use crate::ui::components::{button, ButtonKind};
use crate::ui::text_input::{InputEvent, TextInput};
use futo_notes_core::files::sanitize_title;
use futo_notes_model::has_case_insensitive_sibling_collision;

/// What a submitted [`FolderNameDialog`] should do — carries everything the
/// workspace needs to run the disk op (paths already assembled from the mode).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderNameAction {
    /// Create `join(parent, name)`.
    Create { parent: String, name: String },
    /// Rename the folder at `path` to `join(parent, name)`.
    Rename {
        path: String,
        parent: String,
        name: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderNameEvent {
    Submitted(FolderNameAction),
    Cancelled,
}

#[derive(Clone)]
enum Mode {
    Create { parent: String },
    Rename { path: String, parent: String },
}

/// The collision-aware "A folder with this name already exists" string
/// (docs/spec/list.md folder management).
pub const FOLDER_COLLISION_MSG: &str = "A folder with this name already exists";

pub struct FolderNameDialog {
    focus_handle: FocusHandle,
    input: Entity<TextInput>,
    open: bool,
    mode: Option<Mode>,
    /// Sibling folder leaf names for the collision check (lowercased-compared).
    siblings: Vec<String>,
    /// Sanitized name currently entered (`""` when the input sanitizes away).
    sanitized: String,
    error: Option<SharedString>,
    can_submit: bool,
    /// Set on open so the next render focuses the input (needs a `Window`).
    needs_focus: bool,
}

impl EventEmitter<FolderNameEvent> for FolderNameDialog {}

impl FolderNameDialog {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(cx, "Folder name").with_text_size(px(15.)));
        cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Changed => this.revalidate(cx),
            InputEvent::Submitted => this.submit(cx),
            InputEvent::Cancelled => this.cancel(cx),
            InputEvent::Blurred => {}
        })
        .detach();
        FolderNameDialog {
            focus_handle: cx.focus_handle(),
            input,
            open: false,
            mode: None,
            siblings: Vec::new(),
            sanitized: String::new(),
            error: None,
            can_submit: false,
            needs_focus: false,
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Open in "create" mode. `siblings` are the existing folder leaf names
    /// directly under `parent` (for the collision check).
    pub fn open_create(&mut self, parent: String, siblings: Vec<String>, cx: &mut Context<Self>) {
        self.mode = Some(Mode::Create { parent });
        self.siblings = siblings;
        self.input.update(cx, |i, cx| i.set_content("", cx));
        self.open = true;
        self.needs_focus = true;
        self.revalidate(cx);
        cx.notify();
    }

    /// Open in "rename" mode, prefilled with the current leaf. `siblings` must
    /// EXCLUDE the folder being renamed (renaming to its own name is allowed).
    pub fn open_rename(
        &mut self,
        path: String,
        siblings: Vec<String>,
        cx: &mut Context<Self>,
    ) {
        let (parent, leaf) = match path.rsplit_once('/') {
            Some((p, l)) => (p.to_string(), l.to_string()),
            None => (String::new(), path.clone()),
        };
        self.mode = Some(Mode::Rename { path, parent });
        self.siblings = siblings;
        self.input.update(cx, |i, cx| {
            i.set_content(leaf, cx);
            i.select_all_content(cx);
        });
        self.open = true;
        self.needs_focus = true;
        self.revalidate(cx);
        cx.notify();
    }

    fn revalidate(&mut self, cx: &mut Context<Self>) {
        let raw = self.input.read(cx).content().trim().to_string();
        let name = sanitize_title(&raw);
        self.sanitized = name.clone();
        if name.is_empty() {
            // Sanitize-away guard: no scary message while empty, just disabled.
            self.can_submit = false;
            self.error = None;
        } else if has_case_insensitive_sibling_collision(&name, &self.siblings) {
            self.can_submit = false;
            self.error = Some(FOLDER_COLLISION_MSG.into());
        } else {
            self.can_submit = true;
            self.error = None;
        }
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if !self.can_submit {
            return;
        }
        let Some(mode) = self.mode.clone() else {
            return;
        };
        let name = self.sanitized.clone();
        let action = match mode {
            Mode::Create { parent } => FolderNameAction::Create { parent, name },
            Mode::Rename { path, parent } => FolderNameAction::Rename { path, parent, name },
        };
        self.open = false;
        cx.emit(FolderNameEvent::Submitted(action));
        cx.notify();
    }

    fn cancel(&mut self, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        cx.emit(FolderNameEvent::Cancelled);
        cx.notify();
    }

    fn title(&self) -> SharedString {
        match &self.mode {
            Some(Mode::Create { parent }) if !parent.is_empty() => {
                format!("New folder in \u{201c}{parent}\u{201d}").into()
            }
            Some(Mode::Create { .. }) => "New folder".into(),
            Some(Mode::Rename { .. }) => "Rename folder".into(),
            None => "Folder".into(),
        }
    }

    fn confirm_label(&self) -> &'static str {
        match self.mode {
            Some(Mode::Rename { .. }) => "Rename",
            _ => "Create",
        }
    }
}

impl Focusable for FolderNameDialog {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for FolderNameDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.needs_focus {
            self.needs_focus = false;
            self.input.read(cx).focus(window);
        }
        let theme = cx.global::<Theme>().clone();
        let colors = theme.colors;
        let can_submit = self.can_submit;
        let error = self.error.clone();

        let panel = div()
            .occlude()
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
                    .child(self.title()),
            )
            .child(
                div()
                    .w_full()
                    .px_3()
                    .py_2()
                    .rounded(px(8.))
                    .bg(colors.surface)
                    .border_1()
                    .border_color(if error.is_some() {
                        colors.danger
                    } else {
                        colors.border
                    })
                    .child(self.input.clone()),
            )
            .when_some(error, |el, msg| {
                el.child(
                    div()
                        .text_size(px(12.))
                        .text_color(colors.danger)
                        .child(msg),
                )
            })
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("folder-name-cancel", "Cancel")
                            .on_click(cx.listener(|this, _, _, cx| this.cancel(cx))),
                    )
                    .child(
                        button("folder-name-confirm", self.confirm_label())
                            .kind(ButtonKind::Primary)
                            .disabled(!can_submit)
                            .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
                    ),
            );

        div()
            .track_focus(&self.focus_handle)
            .absolute()
            .inset_0()
            .bg(theme.overlay())
            .occlude()
            .flex()
            .items_center()
            .justify_center()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| this.cancel(cx)),
            )
            .child(panel)
    }
}

// ── Move-to-folder destination picker (render helper) ───────────────────────

/// One selectable destination row.
struct PickerRow {
    /// The folder path to move into (`""` = root / "Notes").
    folder: String,
    label: SharedString,
    depth: usize,
}

/// Build the destination rows: a root "Notes" row, then every folder path
/// (already sorted) indented by its depth.
fn picker_rows(folders: &[String]) -> Vec<PickerRow> {
    let mut rows = vec![PickerRow {
        folder: String::new(),
        label: "Notes".into(),
        depth: 0,
    }];
    for path in folders {
        let depth = path.matches('/').count() + 1;
        let leaf = path.rsplit('/').next().unwrap_or(path).to_string();
        rows.push(PickerRow {
            folder: path.clone(),
            label: leaf.into(),
            depth,
        });
    }
    rows
}

/// Render the Move-to-folder modal. `on_pick(folder)` moves the note into
/// `folder` (`""` = root); `on_cancel` dismisses. Rendered by the workspace
/// overlay stack when a move is pending.
pub fn render_move_picker<V: 'static>(
    folders: &[String],
    on_pick: impl Fn(&mut V, String, &mut Window, &mut Context<V>) + Clone + 'static,
    on_cancel: impl Fn(&mut V, &mut Window, &mut Context<V>) + Clone + 'static,
    cx: &mut Context<V>,
) -> gpui::AnyElement {
    let theme = cx.global::<Theme>().clone();
    let colors = theme.colors;
    let rows = picker_rows(folders);
    let cancel_for_scrim = on_cancel.clone();

    let mut list = div()
        .id("move-picker-list")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .flex()
        .flex_col();

    for row in rows {
        let folder = row.folder.clone();
        let on_pick = on_pick.clone();
        list = list.child(
            div()
                .id(SharedString::from(format!("mp-{}", row.folder)))
                .w_full()
                .flex()
                .items_center()
                .gap_1()
                .px(px(12.))
                .py(px(9.))
                .pl(px(12. + row.depth as f32 * 16.))
                .cursor_pointer()
                .text_size(px(14.))
                .text_color(colors.text)
                .hover(move |s| s.bg(colors.surface))
                .on_click(cx.listener(move |v, _, window, cx| {
                    on_pick(v, folder.clone(), window, cx)
                }))
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(colors.muted)
                        .child(if row.depth == 0 { "🗀" } else { "📁" }),
                )
                .child(div().overflow_hidden().text_ellipsis().child(row.label)),
        );
    }

    let panel = div()
        .occlude()
        .flex()
        .flex_col()
        .w(px(420.))
        .max_h(gpui::relative(0.7))
        .bg(colors.bg)
        .rounded(px(14.))
        .border_1()
        .border_color(colors.border)
        .shadow_lg()
        .overflow_hidden()
        .child(
            div()
                .flex_none()
                .px(px(16.))
                .py(px(14.))
                .border_b_1()
                .border_color(colors.border)
                .text_size(px(15.))
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .child("Move to folder"),
        )
        .child(list);

    div()
        .absolute()
        .inset_0()
        .bg(theme.overlay())
        .occlude()
        .flex()
        .items_start()
        .justify_center()
        .pt(px(64.))
        .on_mouse_down(
            gpui::MouseButton::Left,
            cx.listener(move |v, _, window, cx| cancel_for_scrim(v, window, cx)),
        )
        .child(panel)
        .into_any_element()
}

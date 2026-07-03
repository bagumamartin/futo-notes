//! Root view: tab strip row, then sidebar + main pane (For-You feed when no
//! note is open, editor otherwise), plus the toast / confirm-dialog
//! overlays. Tabs land in M2; saves land in M3 (the editor is read/edit
//! without persistence until then).

use crate::services::vault;
use crate::store::dialogs::DialogState;
use crate::store::notes::NotesStore;
use crate::store::toasts::ToastState;
use crate::theme::Theme;
use crate::ui::components::{button, ButtonKind};
use crate::ui::for_you::for_you_feed;
use crate::ui::sidebar::{Sidebar, SidebarEvent};
use futo_notes_editor::{EditorStyle, MarkdownEditor};
use gpui::{
    div, prelude::*, px, Context, Entity, FocusHandle, Focusable, MouseButton, SharedString,
    Window,
};

pub const SIDEBAR_MIN_WIDTH: f32 = 200.0;
pub const SIDEBAR_DEFAULT_WIDTH: f32 = 288.0;

pub struct Workspace {
    focus_handle: FocusHandle,
    pub sidebar_width: f32,
    pub sidebar_collapsed: bool,
    notes: Entity<NotesStore>,
    toasts: Entity<ToastState>,
    dialogs: Entity<DialogState>,
    sidebar: Entity<Sidebar>,
    editor: Entity<MarkdownEditor>,
    open_note: Option<String>,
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
        cx: &mut Context<Self>,
    ) -> Self {
        let theme = cx.global::<Theme>().clone();
        let editor = cx.new(|cx| MarkdownEditor::new("", editor_style(&theme), cx));
        let sidebar = cx.new(|cx| Sidebar::new(notes.clone(), cx));

        cx.subscribe(&sidebar, |this: &mut Self, _, event: &SidebarEvent, cx| {
            let SidebarEvent::OpenNote(id) = event;
            this.open_note(id.clone(), cx);
        })
        .detach();

        // Live For-You reordering + empty-state flips.
        cx.observe(&notes, |_, _, cx| cx.notify()).detach();
        cx.observe(&toasts, |_, _, cx| cx.notify()).detach();
        cx.observe(&dialogs, |_, _, cx| cx.notify()).detach();

        Workspace {
            focus_handle: cx.focus_handle(),
            sidebar_width: SIDEBAR_DEFAULT_WIDTH,
            sidebar_collapsed: false,
            notes,
            toasts,
            dialogs,
            sidebar,
            editor,
            open_note: None,
        }
    }

    /// Open a note in the main pane. Content loads on the background
    /// executor; the pane switches immediately (no autofocus — list.md).
    pub fn open_note(&mut self, id: String, cx: &mut Context<Self>) {
        self.open_note = Some(id.clone());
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
                        .update(cx, |editor, cx| editor.set_content(&content, cx))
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
        cx.notify();
    }

    pub fn go_home(&mut self, cx: &mut Context<Self>) {
        self.open_note = None;
        cx.notify();
    }

    fn render_main_pane(&self, cx: &mut Context<Self>) -> gpui::AnyElement {
        let colors = cx.global::<Theme>().colors;
        match &self.open_note {
            Some(id) => {
                let title = self
                    .notes
                    .read(cx)
                    .get(id)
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
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(
                                div()
                                    .id("home-link")
                                    .text_size(px(12.))
                                    .text_color(colors.muted)
                                    .cursor_pointer()
                                    .hover(move |s| s.text_color(colors.text))
                                    .on_mouse_down(
                                        MouseButton::Left,
                                        cx.listener(|this, _, _, cx| this.go_home(cx)),
                                    )
                                    .child("← Home"),
                            )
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
            None => {
                let store = self.notes.read(cx);
                let notes = store.notes().to_vec();
                let loaded = store.loaded();
                let workspace = cx.entity();
                for_you_feed(
                    &notes,
                    loaded,
                    move |id, _, cx| {
                        workspace.update(cx, |this, cx| this.open_note(id, cx));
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

        // Confirm dialog (modal, centered).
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
                                            dialogs_cancel.update(cx, |d, cx| {
                                                d.resolve_confirm(false, cx)
                                            });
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
                                                dialogs_ok.update(cx, |d, cx| {
                                                    d.resolve_confirm(true, cx)
                                                });
                                            }),
                                    ),
                            ),
                    )
                    .into_any_element(),
            );
        }

        // Toast (bottom-center pill).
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
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.global::<Theme>().colors;

        div()
            .key_context("Workspace")
            .track_focus(&self.focus_handle)
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.bg)
            .text_color(colors.text)
            // Tab strip placeholder (M2); the window-drag region row.
            .child(
                div()
                    .h(px(38.))
                    .w_full()
                    .flex_none()
                    .border_b_1()
                    .border_color(colors.border),
            )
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
                    })
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .min_w_0()
                            .child(self.render_main_pane(cx)),
                    ),
            )
            .children(self.render_overlays(cx))
    }
}

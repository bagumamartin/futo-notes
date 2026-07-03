//! Root view: tab strip row, then sidebar + main pane. M0 renders the
//! chrome with empty state — the never-gate-render skeleton the stores plug
//! into.
//!
//! The main pane currently mounts a scratch `MarkdownEditor` for editor
//! bring-up QA; M1/M3 replace it with For-You + the real editor host.

use crate::theme::Theme;
use futo_notes_editor::{EditorStyle, MarkdownEditor};
use gpui::{div, prelude::*, px, Context, Entity, FocusHandle, Focusable, Window};

pub const SIDEBAR_MIN_WIDTH: f32 = 200.0;
pub const SIDEBAR_DEFAULT_WIDTH: f32 = 288.0;

const SCRATCH_TEXT: &str = "FUTO Notes GPUI editor scratch pad.\n\nThis is a plain-text bring-up build: typing, IME composition, selection, undo/redo, clipboard, and wrapped-line cursor movement should all work. Markdown live preview lands next.\n\nA long wrapped paragraph for arrow-key testing: the quick brown fox jumps over the lazy dog while the five boxing wizards jump quickly and pack my box with five dozen liquor jugs.\n\nLast line.";

pub struct Workspace {
    focus_handle: FocusHandle,
    pub sidebar_width: f32,
    pub sidebar_collapsed: bool,
    scratch_editor: Entity<MarkdownEditor>,
}

impl Workspace {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let theme = cx.global::<Theme>().clone();
        let scratch_editor = cx.new(|cx| {
            let colors = theme.colors;
            let style = EditorStyle {
                font: gpui::font("Helvetica"),
                font_size: px(15.),
                line_height: px(24.),
                text_color: colors.text,
                selection_color: gpui::Hsla {
                    a: 0.25,
                    ..colors.primary
                },
                caret_color: colors.primary,
            };
            MarkdownEditor::new(SCRATCH_TEXT, style, cx)
        });
        Workspace {
            focus_handle: cx.focus_handle(),
            sidebar_width: SIDEBAR_DEFAULT_WIDTH,
            sidebar_collapsed: false,
            scratch_editor,
        }
    }
}

impl Focusable for Workspace {
    fn focus_handle(&self, _cx: &gpui::App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Workspace {
    /// Scratch-build convenience: focus the editor so launch-and-type works.
    pub fn focus_scratch_editor(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.scratch_editor.read(cx).focus(window);
    }
}

impl Render for Workspace {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.global::<Theme>().colors;

        div()
            .key_context("Workspace")
            .track_focus(&self.focus_handle)
            .size_full()
            .flex()
            .flex_col()
            .bg(colors.bg)
            .text_color(colors.text)
            // Tab strip placeholder (M2). Kept as the window-drag region row.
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
                    // Sidebar placeholder (M1).
                    .when(!self.sidebar_collapsed, |el| {
                        el.child(
                            div()
                                .w(px(self.sidebar_width))
                                .h_full()
                                .flex_none()
                                .bg(colors.surface)
                                .border_r_1()
                                .border_color(colors.border),
                        )
                    })
                    // Main pane: scratch editor for bring-up (For-You in M1).
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .min_w_0()
                            .p_6()
                            .child(self.scratch_editor.clone()),
                    ),
            )
    }
}

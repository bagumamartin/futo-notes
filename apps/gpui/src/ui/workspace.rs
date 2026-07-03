//! Root view: tab strip row, then sidebar + main pane. M0 renders the
//! chrome with empty state — the never-gate-render skeleton the stores plug
//! into.

use crate::theme::Theme;
use gpui::{div, prelude::*, px, Context, FocusHandle, Focusable, Window};

pub const SIDEBAR_MIN_WIDTH: f32 = 200.0;
pub const SIDEBAR_DEFAULT_WIDTH: f32 = 288.0;

pub struct Workspace {
    focus_handle: FocusHandle,
    pub sidebar_width: f32,
    pub sidebar_collapsed: bool,
}

impl Workspace {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Workspace {
            focus_handle: cx.focus_handle(),
            sidebar_width: SIDEBAR_DEFAULT_WIDTH,
            sidebar_collapsed: false,
        }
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
                    // Main pane: For-You empty state (list.md, desktop copy).
                    .child(
                        div()
                            .flex_1()
                            .h_full()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_2xl()
                                    .font_weight(gpui::FontWeight::BOLD)
                                    .child("FUTO Notes"),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(colors.muted)
                                    .child("Create your first note from the sidebar to get started."),
                            ),
                    ),
            )
    }
}

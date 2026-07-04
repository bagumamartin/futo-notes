//! The Cmd/Ctrl+P search popup (docs/spec/search.md §Search UI). A centered
//! modal over the workspace: an autofocused query input, a results list with
//! title + folder badge + preview snippet, an empty-query recent list, and
//! keyboard navigation. Geometry/styling follow `src/components/SearchPopup.svelte`;
//! colors are theme tokens only.
//!
//! Behavior parity with the Svelte popup:
//!   - Empty query → 8 most-recent notes; the `x` clears; Escape closes.
//!   - Up/Down move the selection, clamping (Down stops at the last row; Up
//!     falls to the `-1` "no selection" sentinel — the Svelte impl does not
//!     wrap). Selection resets to `-1` whenever the result set changes.
//!   - Enter opens the selected result in the current tab; row clicks resolve
//!     the open mode with the SAME modifier logic as the sidebar
//!     (`TabsState::resolve_mode`) and only close the popup for a `Current`
//!     open (Ctrl/Cmd/Shift/middle → new tab, popup stays open — matching the
//!     desktop `handleSearchSelect`).
//!   - Cmd/Ctrl+Enter (a keyboard-only addition) opens the selection in a new
//!     foreground tab and closes.
//!   - While the index is warming the popup shows an "indexing…" hint and the
//!     recent-list fallback (the controller supplies recent results).
//!
//! Escape/Enter route through the inner `TextInput`'s `Cancelled`/`Submitted`
//! events (that input owns those chords); Up/Down/Cmd+Enter dispatch via the
//! `"SearchPopup"` key context (an ancestor of the focused input). Closing
//! emits [`SearchPopupEvent::Closed`] so the workspace can return focus.

use gpui::{
    actions, div, prelude::*, px, relative, App, Context, Entity, EventEmitter, FocusHandle,
    Focusable, Modifiers, MouseButton, MouseDownEvent, ScrollHandle, SharedString, Window,
};

use crate::store::search::{SearchController, SearchControllerEvent, SearchResult};
use crate::store::tabs::{OpenMode, TabsState};
use crate::theme::Theme;
use crate::ui::text_input::{InputEvent, TextInput};

actions!(search_popup, [MoveUp, MoveDown, AcceptNewTab]);

/// The "no selection" sentinel (mirrors the Svelte `selectedIndex = -1`).
const NO_SELECTION: i32 = -1;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SearchPopupEvent {
    /// Open `id` with the resolved `mode` (workspace drives the tab open).
    OpenNote { id: String, mode: OpenMode },
    /// The popup closed — the workspace should return focus to itself.
    Closed,
}

pub struct SearchPopup {
    focus_handle: FocusHandle,
    input: Entity<TextInput>,
    controller: Entity<SearchController>,
    open: bool,
    /// Highlighted row, or [`NO_SELECTION`].
    selected: i32,
    /// Scroll handle for the results list, so keyboard nav can reveal the
    /// selected row when it moves past the visible window.
    results_scroll: ScrollHandle,
}

impl EventEmitter<SearchPopupEvent> for SearchPopup {}

impl SearchPopup {
    pub fn new(controller: Entity<SearchController>, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextInput::new(cx, "Search notes...").with_text_size(px(16.)));

        // The input owns Enter (Submit) and Escape (Cancel) as well as typing.
        cx.subscribe(&input, |this, _, event: &InputEvent, cx| match event {
            InputEvent::Changed => {
                let text = this.input.read(cx).content().to_string();
                this.controller.update(cx, |c, cx| c.set_query(text, cx));
            }
            InputEvent::Submitted => this.accept_selected(OpenMode::Current, cx),
            InputEvent::Cancelled => this.close(cx),
            InputEvent::Blurred => {}
        })
        .detach();

        // Result-set changes reset the selection (Svelte parity) and repaint.
        cx.subscribe(
            &controller,
            |this, _, _event: &SearchControllerEvent, cx| {
                this.selected = NO_SELECTION;
                cx.notify();
            },
        )
        .detach();

        SearchPopup {
            focus_handle: cx.focus_handle(),
            input,
            controller,
            open: false,
            selected: NO_SELECTION,
            results_scroll: ScrollHandle::new(),
        }
    }

    /// Scroll the selected row into view (called after keyboard nav). The
    /// results list adds a leading "Indexing…" hint child while the index is
    /// warming, so the child index is offset by one in that case.
    fn reveal_selected(&self, cx: &App) {
        let ready = self.controller.read(cx).ready();
        if let Some(ix) = result_child_index(self.selected, ready) {
            self.results_scroll.scroll_to_item(ix);
        }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Open (or re-open) the popup: fresh empty query → the recent list, no
    /// selection. Focusing the input is the caller's job (needs a `Window`).
    pub fn open(&mut self, cx: &mut Context<Self>) {
        self.open = true;
        self.selected = NO_SELECTION;
        // set_content emits no Changed, so kick the query explicitly.
        self.input.update(cx, |i, cx| i.set_content("", cx));
        self.controller.update(cx, |c, cx| c.set_query(String::new(), cx));
        cx.notify();
    }

    /// Focus the query input. Called from the workspace's OpenSearch action
    /// (which has the `Window`), on open and on re-open (idempotent refocus).
    pub fn focus_input(&self, window: &mut Window, cx: &App) {
        self.input.read(cx).focus(window);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !self.open {
            return;
        }
        self.open = false;
        cx.emit(SearchPopupEvent::Closed);
        cx.notify();
    }

    fn clear(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| i.set_content("", cx));
        self.controller.update(cx, |c, cx| c.set_query(String::new(), cx));
        self.input.read(cx).focus(window);
        cx.notify();
    }

    fn result_at(&self, index: usize, cx: &App) -> Option<SearchResult> {
        self.controller.read(cx).results().get(index).cloned()
    }

    /// Open the keyboard-selected result (Enter → Current, Cmd/Ctrl+Enter →
    /// Foreground). Both close the popup. With no arrow selection yet, Enter
    /// opens the FIRST result (SearchPopup.svelte behavior).
    fn accept_selected(&mut self, mode: OpenMode, cx: &mut Context<Self>) {
        let index = self.selected.max(0) as usize;
        let Some(result) = self.result_at(index, cx) else {
            return;
        };
        cx.emit(SearchPopupEvent::OpenNote {
            id: result.note_id,
            mode,
        });
        self.close(cx);
    }

    /// Open a clicked row. Resolves the open mode from the click modifiers the
    /// same way the sidebar does; only a `Current` open closes the popup.
    fn accept_click(
        &mut self,
        index: usize,
        modifiers: Modifiers,
        middle: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(result) = self.result_at(index, cx) else {
            return;
        };
        let mode = TabsState::resolve_mode(
            cfg!(target_os = "macos"),
            modifiers.platform,
            modifiers.control,
            modifiers.shift,
            middle,
        );
        cx.emit(SearchPopupEvent::OpenNote {
            id: result.note_id,
            mode,
        });
        if mode == OpenMode::Current {
            self.close(cx);
        }
    }

    // ── Keyboard actions ("SearchPopup" context) ──

    fn on_move_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        let len = self.controller.read(cx).results().len();
        self.selected = next_selection(self.selected, len);
        self.reveal_selected(cx);
        cx.notify();
    }

    fn on_move_up(&mut self, _: &MoveUp, _: &mut Window, cx: &mut Context<Self>) {
        self.selected = prev_selection(self.selected);
        self.reveal_selected(cx);
        cx.notify();
    }

    fn on_accept_new_tab(&mut self, _: &AcceptNewTab, _: &mut Window, cx: &mut Context<Self>) {
        self.accept_selected(OpenMode::Foreground, cx);
    }
}

/// Down-arrow: advance one, clamped to the last row (no wrap; Svelte parity).
fn next_selection(selected: i32, len: usize) -> i32 {
    (selected + 1).min(len as i32 - 1)
}

/// Up-arrow: retreat one, clamped to the `-1` no-selection sentinel (no wrap).
fn prev_selection(selected: i32) -> i32 {
    (selected - 1).max(NO_SELECTION)
}

/// The scroll-container child index of the selected result, or `None` when
/// nothing is selected. The results list prepends a single "Indexing…" hint
/// child while `!ready`, which shifts every result row down by one.
fn result_child_index(selected: i32, ready: bool) -> Option<usize> {
    if selected < 0 {
        return None;
    }
    let leading = if ready { 0 } else { 1 };
    Some(selected as usize + leading)
}

impl Focusable for SearchPopup {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl Render for SearchPopup {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.global::<Theme>().colors;
        let has_query = !self.input.read(cx).content().trim().is_empty();
        let ready = self.controller.read(cx).ready();
        let results = self.controller.read(cx).results().to_vec();
        let selected = self.selected;

        let mut selected_bg = colors.primary;
        selected_bg.a = 0.08;
        let mut hover_bg = colors.primary;
        hover_bg.a = 0.05;
        let mut badge_bg = colors.muted;
        badge_bg.a = 0.15;

        // ── Input row ──
        let mut input_row = div()
            .flex()
            .items_center()
            .gap(px(10.))
            .px(px(16.))
            .py(px(14.))
            .border_b_1()
            .border_color(colors.border)
            .child(div().flex_1().min_w_0().child(self.input.clone()));
        if has_query {
            input_row = input_row.child(
                div()
                    .id("search-clear")
                    .flex_none()
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .text_size(px(16.))
                    .text_color(colors.muted)
                    .cursor_pointer()
                    .hover(move |s| s.bg(badge_bg))
                    .on_click(cx.listener(|this, _, window, cx| this.clear(window, cx)))
                    .child("×"),
            );
        }

        // ── Results list ──
        let mut list = div()
            .id("search-results")
            .track_scroll(&self.results_scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col();

        if !ready {
            list = list.child(
                div()
                    .px(px(16.))
                    .py(px(10.))
                    .text_size(px(12.))
                    .text_color(colors.muted)
                    .child("Indexing notes…"),
            );
        }

        for (i, result) in results.iter().enumerate() {
            let is_selected = i as i32 == selected;
            let idx = i;

            let mut title_row = div().flex().items_center().gap(px(6.)).child(
                div()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .text_size(px(15.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(colors.text)
                    .child(SharedString::from(result.title.clone())),
            );
            if !result.folder.is_empty() {
                title_row = title_row.child(
                    div()
                        .flex_none()
                        .px(px(6.))
                        .py(px(1.))
                        .rounded(px(3.))
                        .text_size(px(10.))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .bg(badge_bg)
                        .text_color(colors.muted)
                        .child(SharedString::from(result.folder.clone())),
                );
            }

            let mut row = div()
                .id(SharedString::from(format!("sr-{}", result.note_id)))
                .w_full()
                .px(px(16.))
                .py(px(12.))
                .border_b_1()
                .border_color(colors.border)
                .cursor_pointer()
                .flex()
                .flex_col()
                .gap(px(2.))
                .on_mouse_move(cx.listener(move |this, _, _, cx| {
                    if this.selected != idx as i32 {
                        this.selected = idx as i32;
                        cx.notify();
                    }
                }))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.accept_click(idx, ev.modifiers, false, cx);
                    }),
                )
                .on_mouse_down(
                    MouseButton::Middle,
                    cx.listener(move |this, ev: &MouseDownEvent, _, cx| {
                        this.accept_click(idx, ev.modifiers, true, cx);
                    }),
                )
                .child(title_row);
            if is_selected {
                row = row.bg(selected_bg);
            } else {
                row = row.hover(move |s| s.bg(hover_bg));
            }
            if !result.snippet.is_empty() {
                row = row.child(
                    div()
                        .text_size(px(13.))
                        .text_color(colors.muted)
                        .overflow_hidden()
                        .text_ellipsis()
                        .child(SharedString::from(result.snippet.clone())),
                );
            }
            list = list.child(row);
        }

        // Non-empty query, index ready, nothing matched → explicit empty state.
        if results.is_empty() && has_query && ready {
            list = list.child(
                div()
                    .px(px(16.))
                    .py(px(24.))
                    .flex()
                    .justify_center()
                    .text_size(px(14.))
                    .text_color(colors.muted)
                    .child("No notes found"),
            );
        }

        // ── Panel ──
        let panel = div()
            .occlude()
            .flex()
            .flex_col()
            .w(px(480.))
            .max_h(relative(0.8))
            .bg(colors.bg)
            .rounded(px(16.))
            .border_1()
            .border_color(colors.border)
            .shadow_lg()
            .overflow_hidden()
            .child(input_row)
            .child(list);

        // ── Scrim (top-anchored, h-centered) ──
        div()
            .key_context("SearchPopup")
            .track_focus(&self.focus_handle)
            .absolute()
            .inset_0()
            .bg(cx.global::<Theme>().overlay())
            .occlude()
            .flex()
            .justify_center()
            .items_start()
            .pt(px(64.))
            .on_action(cx.listener(Self::on_move_up))
            .on_action(cx.listener(Self::on_move_down))
            .on_action(cx.listener(Self::on_accept_new_tab))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close(cx)))
            .child(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn down_advances_and_clamps_at_last() {
        // 3 results, starting with no selection.
        assert_eq!(next_selection(NO_SELECTION, 3), 0);
        assert_eq!(next_selection(0, 3), 1);
        assert_eq!(next_selection(1, 3), 2);
        // Clamps — no wrap.
        assert_eq!(next_selection(2, 3), 2);
    }

    #[test]
    fn up_retreats_and_clamps_at_no_selection() {
        assert_eq!(prev_selection(2), 1);
        assert_eq!(prev_selection(1), 0);
        assert_eq!(prev_selection(0), NO_SELECTION);
        // Clamps at the no-selection sentinel — no wrap.
        assert_eq!(prev_selection(NO_SELECTION), NO_SELECTION);
    }

    #[test]
    fn navigation_is_a_noop_on_empty_results() {
        assert_eq!(next_selection(NO_SELECTION, 0), NO_SELECTION);
        assert_eq!(prev_selection(NO_SELECTION), NO_SELECTION);
    }

    #[test]
    fn reveal_child_index_accounts_for_indexing_hint() {
        // No selection → nothing to reveal.
        assert_eq!(result_child_index(NO_SELECTION, true), None);
        assert_eq!(result_child_index(NO_SELECTION, false), None);
        // Index ready: result row i is child i.
        assert_eq!(result_child_index(0, true), Some(0));
        assert_eq!(result_child_index(3, true), Some(3));
        // Warming: a leading "Indexing…" child shifts rows down by one.
        assert_eq!(result_child_index(0, false), Some(1));
        assert_eq!(result_child_index(3, false), Some(4));
    }
}

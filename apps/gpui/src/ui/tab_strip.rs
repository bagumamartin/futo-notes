//! The desktop tab strip (docs/spec/tabs.md): the 38px bar above the
//! sidebar + editor. Renders one truncated-title chip per open tab with a
//! close ×, a trailing "+", middle-click-to-close, and drag-to-reorder with a
//! 2px insertion indicator. When the sidebar is collapsed it also hosts the
//! expand button in its leading slot (docs/spec/nav.md "Desktop shell").
//!
//! It is rendered as part of [`Workspace`] (drag/drop and resize state live on
//! the workspace entity), so this module is a set of render helpers plus the
//! typed drag payload and its floating preview.

use crate::store::tabs::NEW;
use crate::theme::Theme;
use crate::ui::workspace::Workspace;
use gpui::{div, prelude::*, px, App, Context, MouseButton, SharedString, Window};

/// The typed payload for a tab drag-and-drop (gpui `.on_drag`).
#[derive(Clone)]
pub struct DraggedTab {
    pub id: String,
}

/// The little floating chip painted under the cursor while dragging a tab.
pub struct TabDragPreview {
    pub label: SharedString,
}

impl Render for TabDragPreview {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = cx.global::<Theme>().colors;
        div()
            .px_3()
            .py_1()
            .rounded(px(6.))
            .bg(colors.surface)
            .border_1()
            .border_color(colors.primary)
            .text_size(px(13.))
            .text_color(colors.text)
            .child(self.label.clone())
    }
}

struct TabRow {
    index: usize,
    id: String,
    title: SharedString,
    active: bool,
}

fn title_for(note_id: Option<&str>, notes: &crate::store::notes::NotesStore) -> String {
    match note_id {
        None => "Home".to_string(),
        Some(NEW) => "New note".to_string(),
        Some(id) => notes
            .get(id)
            .map(|n| n.title.clone())
            .unwrap_or_else(|| id.to_string()),
    }
}

/// A thin 2px primary-colored vertical bar marking a drop insertion slot.
fn insertion_indicator(cx: &App) -> gpui::Div {
    let colors = cx.global::<Theme>().colors;
    div().w(px(2.)).h(px(24.)).rounded(px(1.)).bg(colors.primary)
}

pub fn render_tab_strip(ws: &Workspace, cx: &mut Context<Workspace>) -> gpui::Stateful<gpui::Div> {
    let colors = cx.global::<Theme>().colors;
    let collapsed = ws.sidebar_collapsed;
    let drop_target = ws.drop_target;

    // Snapshot the row data first so the entity borrows end before we build
    // listeners with `cx.listener`.
    let rows: Vec<TabRow> = {
        let tabs = &ws.tabs.read(cx).state;
        let notes = ws.notes.read(cx);
        let active = tabs.active_tab_id().to_string();
        tabs.tabs()
            .iter()
            .enumerate()
            .map(|(index, t)| TabRow {
                index,
                id: t.id.clone(),
                title: title_for(t.note_id.as_deref(), notes).into(),
                active: t.id == active,
            })
            .collect()
    };
    let tab_count = rows.len();

    let mut strip = div()
        .id("tab-strip")
        .h(px(38.))
        .w_full()
        .flex_none()
        .flex()
        .flex_row()
        .items_center()
        .gap_1()
        .px_2()
        .border_b_1()
        .border_color(colors.border)
        // Dropping anywhere on the strip reorders to the current insertion slot.
        .on_drop::<DraggedTab>(cx.listener(|ws, dragged: &DraggedTab, _window, cx| {
            ws.drop_tab(&dragged.id, cx);
        }));

    // Leading slot: sidebar-expand button when collapsed (nav.md).
    if collapsed {
        strip = strip.child(
            div()
                .id("sidebar-expand")
                .flex_none()
                .size(px(24.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .text_size(px(14.))
                .text_color(colors.muted)
                .hover(move |s| s.bg(colors.surface).text_color(colors.text))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|ws, _, _, cx| ws.expand_sidebar(cx)),
                )
                .child("»"),
        );
    }

    for row in rows {
        // Insertion indicator before this tab.
        if drop_target == Some(row.index) {
            strip = strip.child(insertion_indicator(cx));
        }

        let TabRow {
            index,
            id,
            title,
            active,
        } = row;
        let drag_label = title.clone();

        let (bg, fg, border) = if active {
            (colors.bg, colors.text, colors.primary)
        } else {
            (colors.surface, colors.muted, colors.border)
        };

        let activate_id = id.clone();
        let close_id = id.clone();
        let mid_id = id.clone();
        let drag_id = id.clone();

        let tab = div()
            .id(SharedString::from(format!("tab-{id}")))
            .flex_none()
            .flex()
            .flex_row()
            .items_center()
            .gap_1()
            .h(px(28.))
            .max_w(px(180.))
            .px_2()
            .rounded(px(6.))
            .bg(bg)
            .text_color(fg)
            .border_1()
            .border_color(border)
            .cursor_pointer()
            .on_click(cx.listener(move |ws, _, _, cx| ws.activate_tab(&activate_id, cx)))
            // Middle-click closes (tabs.md).
            .on_mouse_down(
                MouseButton::Middle,
                cx.listener(move |ws, _, _, cx| ws.close_tab(&mid_id, cx)),
            )
            // Drag to reorder.
            .on_drag(DraggedTab { id: drag_id }, move |_payload, _pt, _window, cx| {
                let label = drag_label.clone();
                cx.new(|_| TabDragPreview { label })
            })
            .on_drag_move::<DraggedTab>(cx.listener(move |ws, ev: &gpui::DragMoveEvent<DraggedTab>, _window, cx| {
                let center = ev.bounds.left() + ev.bounds.size.width / 2.;
                let slot = if ev.event.position.x < center {
                    index
                } else {
                    index + 1
                };
                if ws.drop_target != Some(slot) {
                    ws.drop_target = Some(slot);
                    cx.notify();
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .text_ellipsis()
                    .text_size(px(13.))
                    .child(title),
            )
            .child(
                div()
                    .id(SharedString::from(format!("tab-close-{id}")))
                    .flex_none()
                    .size(px(16.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(3.))
                    .text_size(px(12.))
                    .text_color(colors.muted)
                    .hover(move |s| s.bg(colors.border).text_color(colors.text))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |ws, _, _, cx| {
                            // Don't also activate the tab underneath.
                            cx.stop_propagation();
                            ws.close_tab(&close_id, cx);
                        }),
                    )
                    .child("×"),
            );

        strip = strip.child(tab);
    }

    // Trailing insertion indicator (drop after the last tab).
    if drop_target == Some(tab_count) {
        strip = strip.child(insertion_indicator(cx));
    }

    // Trailing "+" — a new Home tab (tabs.md).
    strip.child(
        div()
            .id("tab-new")
            .flex_none()
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(4.))
            .cursor_pointer()
            .text_size(px(16.))
            .text_color(colors.muted)
            .hover(move |s| s.bg(colors.surface).text_color(colors.text))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|ws, _, _, cx| ws.new_home_tab(cx)),
            )
            .child("+"),
    )
}

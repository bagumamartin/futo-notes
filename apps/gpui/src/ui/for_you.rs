//! For-You feed (docs/spec/list.md "Home"): recent-note cards — title,
//! single-line preview, relative modified time — reordering live as notes
//! change. Desktop empty state: heading + sidebar subtitle only.

use crate::theme::Theme;
use futo_notes_model::NoteMetadata;
use gpui::{div, prelude::*, px, App, Modifiers, MouseButton, SharedString};

const FEED_COUNT: usize = 20;

pub fn relative_time(now_ms: i64, modified_ms: i64) -> String {
    let delta_s = ((now_ms - modified_ms).max(0)) / 1000;
    match delta_s {
        0..=59 => "just now".to_string(),
        60..=3_599 => format!("{}m ago", delta_s / 60),
        3_600..=86_399 => format!("{}h ago", delta_s / 3_600),
        86_400..=604_799 => format!("{}d ago", delta_s / 86_400),
        _ => format!("{}w ago", delta_s / 604_800),
    }
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// The feed (or the empty-vault state). `on_open` receives the note id, the
/// modifiers held at click time, and whether it was a middle-click — so the
/// caller can resolve the tab open-mode (Ctrl/Cmd → new tab, Shift → new
/// background tab; tabs.md).
pub fn for_you_feed(
    notes: &[NoteMetadata],
    loaded: bool,
    on_open: impl Fn(String, Modifiers, bool, &mut gpui::Window, &mut App) + Clone + 'static,
    cx: &App,
) -> gpui::AnyElement {
    let colors = cx.global::<Theme>().colors;

    if loaded && notes.is_empty() {
        return div()
            .size_full()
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
            )
            .into_any_element();
    }

    let now = now_ms();
    div()
        .id("for-you-scroll")
        .size_full()
        .overflow_y_scroll()
        .flex()
        .flex_col()
        .items_center()
        .py_8()
        .child(
            div()
                .w_full()
                .max_w(px(640.))
                .flex()
                .flex_col()
                .gap_3()
                .px_4()
                .children(notes.iter().take(FEED_COUNT).map(|note| {
                    let id = note.id.clone();
                    let on_open_left = on_open.clone();
                    let on_open_mid = on_open.clone();
                    let id_mid = id.clone();
                    div()
                        .id(SharedString::from(format!("fy-{}", note.id)))
                        .w_full()
                        .p_4()
                        .rounded(px(12.))
                        .bg(colors.surface)
                        .border_1()
                        .border_color(colors.border)
                        .cursor_pointer()
                        .hover(move |s| s.border_color(colors.muted))
                        .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                            on_open_left(id.clone(), ev.modifiers, false, window, cx);
                        })
                        .on_mouse_down(MouseButton::Middle, move |ev, window, cx| {
                            on_open_mid(id_mid.clone(), ev.modifiers, true, window, cx);
                        })
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .flex_row()
                                .items_center()
                                .justify_between()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(px(15.))
                                        .font_weight(gpui::FontWeight::SEMIBOLD)
                                        .text_color(colors.text)
                                        .overflow_hidden()
                                        .text_ellipsis()
                                        .child(SharedString::from(note.title.clone())),
                                )
                                .child(
                                    div()
                                        .flex_none()
                                        .text_size(px(11.))
                                        .text_color(colors.muted)
                                        .child(SharedString::from(relative_time(
                                            now,
                                            note.modified_ms,
                                        ))),
                                ),
                        )
                        .when(!note.preview.is_empty(), |el| {
                            el.child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(colors.muted)
                                    .overflow_hidden()
                                    .text_ellipsis()
                                    .child(SharedString::from(note.preview.clone())),
                            )
                        })
                })),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_time_buckets() {
        assert_eq!(relative_time(10_000, 5_000), "just now");
        assert_eq!(relative_time(120_000, 0), "2m ago");
        assert_eq!(relative_time(7_200_000, 0), "2h ago");
        assert_eq!(relative_time(172_800_000, 0), "2d ago");
        assert_eq!(relative_time(1_209_600_000, 0), "2w ago");
        // Clock skew (modified in the future) clamps to "just now".
        assert_eq!(relative_time(0, 99_999), "just now");
    }
}

//! The main-pane note view: the title field (large, bold, above the body), the
//! optional duplicate/invalid-title warning line, and the [`MarkdownEditor`]
//! below — all wired to the workspace's [`EditorSession`](crate::store::editor_session).
//!
//! The title `TextInput` and the warning both live on the session (it owns the
//! save/rename state machine and the title field); this renderer is a thin view
//! over them. A tag bar will sit between the title and the editor in M-E5 — the
//! seam is marked below.

use gpui::{div, prelude::*, px, AnyElement, Context, FontWeight};

use crate::theme::Theme;
use crate::ui::workspace::Workspace;

/// Render the open-note editor pane (title + warning + body).
pub fn render_editor_host(ws: &Workspace, cx: &mut Context<Workspace>) -> AnyElement {
    let colors = cx.global::<Theme>().colors;
    let session = ws.session().read(cx);
    let title_input = session.title_input().clone();
    let warning = session.title_warning();
    let editor = ws.editor().clone();

    div()
        .size_full()
        .flex()
        .flex_col()
        // Title field: large + bold, above the body. The wrapping div sets the
        // text style the inner `TextInput` element inherits (it doesn't override
        // weight), and the input is constructed with the large text size.
        .child(
            div()
                .flex_none()
                .w_full()
                .px_6()
                .pt_4()
                .pb_1()
                .font_weight(FontWeight::BOLD)
                .child(title_input),
        )
        // Inline title warning (invalid char / duplicate name).
        .when_some(warning, |el, message| {
            el.child(
                div()
                    .flex_none()
                    .w_full()
                    .px_6()
                    .pb_1()
                    .text_size(px(12.))
                    .text_color(colors.danger)
                    .child(message),
            )
        })
        // Tag bar (M4b): the note's header-tag chips + inline "+ Tag" input,
        // between the title and the body. Edits go through editor commands.
        .child(
            div()
                .flex_none()
                .w_full()
                .px_6()
                .pb_1()
                .child(ws.tag_bar().clone()),
        )
        .child(
            div()
                .flex_1()
                .min_h_0()
                .px_6()
                .pb_6()
                .child(editor),
        )
        .into_any_element()
}

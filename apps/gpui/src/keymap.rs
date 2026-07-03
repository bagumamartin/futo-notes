//! Central key-binding table. Workspace-level shortcuts (tabs.md) land in
//! M2; the `TextInput` context bindings are needed from M0 on.

use crate::ui::text_input;
use gpui::{App, KeyBinding};

pub fn init(cx: &mut App) {
    bind_text_input(cx);
    futo_notes_editor::editor::init(cx);
}

fn bind_text_input(cx: &mut App) {
    const CTX: Option<&str> = Some("TextInput");
    cx.bind_keys([
        KeyBinding::new("backspace", text_input::Backspace, CTX),
        KeyBinding::new("delete", text_input::Delete, CTX),
        KeyBinding::new("left", text_input::Left, CTX),
        KeyBinding::new("right", text_input::Right, CTX),
        KeyBinding::new("shift-left", text_input::SelectLeft, CTX),
        KeyBinding::new("shift-right", text_input::SelectRight, CTX),
        KeyBinding::new("home", text_input::Home, CTX),
        KeyBinding::new("end", text_input::End, CTX),
        KeyBinding::new("enter", text_input::Submit, CTX),
        KeyBinding::new("escape", text_input::Cancel, CTX),
        // Platform-conventional chords: cmd on macOS, ctrl elsewhere. Both
        // are registered; the inactive modifier is harmless.
        KeyBinding::new("cmd-a", text_input::SelectAll, CTX),
        KeyBinding::new("ctrl-a", text_input::SelectAll, CTX),
        KeyBinding::new("cmd-v", text_input::Paste, CTX),
        KeyBinding::new("ctrl-v", text_input::Paste, CTX),
        KeyBinding::new("cmd-c", text_input::Copy, CTX),
        KeyBinding::new("ctrl-c", text_input::Copy, CTX),
        KeyBinding::new("cmd-x", text_input::Cut, CTX),
        KeyBinding::new("ctrl-x", text_input::Cut, CTX),
        KeyBinding::new("cmd-left", text_input::Home, CTX),
        KeyBinding::new("cmd-right", text_input::End, CTX),
        KeyBinding::new("ctrl-cmd-space", text_input::ShowCharacterPalette, CTX),
    ]);
}

//! Central key-binding table. The `TextInput` and `Editor` context bindings
//! are needed from M0/M-E1 on; the `Workspace` tab shortcuts (tabs.md) landed
//! in M2.

use crate::ui::search_popup;
use crate::ui::settings_sheet;
use crate::ui::sidebar;
use crate::ui::text_input;
use crate::ui::workspace as ws;
use gpui::{App, KeyBinding};

pub fn init(cx: &mut App) {
    bind_text_input(cx);
    bind_workspace(cx);
    bind_search_popup(cx);
    bind_sidebar(cx);
    bind_settings_sheet(cx);
    futo_notes_editor::editor::init(cx);
}

/// Settings-sheet dismissal. Escape closes the sheet (parity with the ×/
/// click-outside affordances) unless a blocking op is mid-flight — the handler
/// re-checks that. Bound under `"SettingsSheet"`, the context on the sheet's
/// tracked-focus scrim; a focused inner `TextInput` owns Escape first (its own
/// Cancel), so this only fires when focus rests on the sheet itself.
fn bind_settings_sheet(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "escape",
        settings_sheet::CloseSettingsSheet,
        Some("SettingsSheet"),
    )]);
}

/// Sidebar context-menu dismissal. Escape closes an open right-click menu (the
/// menu grabs focus on open — see `Sidebar::render`). Bound under
/// `"SidebarMenu"`, the context on the anchored menu element.
fn bind_sidebar(cx: &mut App) {
    cx.bind_keys([KeyBinding::new(
        "escape",
        sidebar::CloseContextMenu,
        Some("SidebarMenu"),
    )]);
}

/// Search-popup shortcuts (docs/spec/search.md §Search UI). Bound under
/// `"SearchPopup"`, an ancestor of the focused query input's `"TextInput"`
/// context — so Enter (open) and Escape (close) are handled by the input
/// itself (via its `Submit`/`Cancel` events), while Up/Down (navigate) and
/// Cmd/Ctrl+Enter (open in a new tab) fall through to these bindings.
fn bind_search_popup(cx: &mut App) {
    const CTX: Option<&str> = Some("SearchPopup");
    cx.bind_keys([
        KeyBinding::new("up", search_popup::MoveUp, CTX),
        KeyBinding::new("down", search_popup::MoveDown, CTX),
        KeyBinding::new("cmd-enter", search_popup::AcceptNewTab, CTX),
        KeyBinding::new("ctrl-enter", search_popup::AcceptNewTab, CTX),
    ]);
}

/// Workspace-context shortcuts (docs/spec/tabs.md "Keyboard shortcuts"). These
/// bind under `"Workspace"`, an ancestor of the `Editor`/`TextInput` contexts,
/// so they fire while the editor is focused — but none of these chords collide
/// with the editor/text-input bindings (which own cmd-a/c/x/z, arrows, etc.),
/// so a focused text field never loses a keystroke it needs.
fn bind_workspace(cx: &mut App) {
    const CTX: Option<&str> = Some("Workspace");
    cx.bind_keys([
        KeyBinding::new("cmd-t", ws::NewTab, CTX),
        KeyBinding::new("ctrl-t", ws::NewTab, CTX),
        KeyBinding::new("cmd-w", ws::CloseTab, CTX),
        KeyBinding::new("ctrl-w", ws::CloseTab, CTX),
        KeyBinding::new("cmd-shift-t", ws::ReopenClosedTab, CTX),
        KeyBinding::new("ctrl-shift-t", ws::ReopenClosedTab, CTX),
        // Next / previous tab.
        KeyBinding::new("ctrl-tab", ws::NextTab, CTX),
        KeyBinding::new("ctrl-pagedown", ws::NextTab, CTX),
        KeyBinding::new("cmd-alt-right", ws::NextTab, CTX),
        KeyBinding::new("ctrl-shift-tab", ws::PrevTab, CTX),
        KeyBinding::new("ctrl-pageup", ws::PrevTab, CTX),
        KeyBinding::new("cmd-alt-left", ws::PrevTab, CTX),
        // Jump to tab N (9 → last).
        KeyBinding::new("cmd-1", ws::ActivateTab1, CTX),
        KeyBinding::new("ctrl-1", ws::ActivateTab1, CTX),
        KeyBinding::new("cmd-2", ws::ActivateTab2, CTX),
        KeyBinding::new("ctrl-2", ws::ActivateTab2, CTX),
        KeyBinding::new("cmd-3", ws::ActivateTab3, CTX),
        KeyBinding::new("ctrl-3", ws::ActivateTab3, CTX),
        KeyBinding::new("cmd-4", ws::ActivateTab4, CTX),
        KeyBinding::new("ctrl-4", ws::ActivateTab4, CTX),
        KeyBinding::new("cmd-5", ws::ActivateTab5, CTX),
        KeyBinding::new("ctrl-5", ws::ActivateTab5, CTX),
        KeyBinding::new("cmd-6", ws::ActivateTab6, CTX),
        KeyBinding::new("ctrl-6", ws::ActivateTab6, CTX),
        KeyBinding::new("cmd-7", ws::ActivateTab7, CTX),
        KeyBinding::new("ctrl-7", ws::ActivateTab7, CTX),
        KeyBinding::new("cmd-8", ws::ActivateTab8, CTX),
        KeyBinding::new("ctrl-8", ws::ActivateTab8, CTX),
        KeyBinding::new("cmd-9", ws::ActivateLastTab, CTX),
        KeyBinding::new("ctrl-9", ws::ActivateLastTab, CTX),
        // Stubs (creation → M3, search → M5).
        KeyBinding::new("cmd-n", ws::NewNote, CTX),
        KeyBinding::new("ctrl-n", ws::NewNote, CTX),
        KeyBinding::new("cmd-p", ws::OpenSearch, CTX),
        KeyBinding::new("ctrl-p", ws::OpenSearch, CTX),
        // Settings (macOS-conventional cmd-,; ctrl-, elsewhere).
        KeyBinding::new("cmd-,", ws::OpenSettings, CTX),
        KeyBinding::new("ctrl-,", ws::OpenSettings, CTX),
    ]);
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

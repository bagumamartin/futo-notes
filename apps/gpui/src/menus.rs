//! Native application menu bar (macOS-primary).
//!
//! `cx.set_menus` installs a real menu bar whose items reference the SAME
//! action structs the keymap binds — so the OS-drawn shortcuts stay in sync
//! with `keymap.rs` (gpui resolves each item's key equivalent from the keymap
//! binding for its action). File/View items dispatch the workspace actions;
//! Edit items dispatch the editor crate's own formatting/clipboard actions to
//! the focused editor.
//!
//! A handful of window/app-level commands (Quit, Hide, Minimize, Zoom) have no
//! existing action, so they're defined here and handled by global
//! `cx.on_action` listeners (the menu dispatch falls through to them). Their
//! shortcuts are bound globally below so the menu shows the accelerator.
//!
//! The whole thing is macOS-gated: the menu bar is a macOS concept, and we
//! don't want to bind ⌘Q/⌘H/⌘M on other platforms. No-op elsewhere.

use crate::ui::workspace as ws;
use futo_notes_editor::editor as ed;
use gpui::{actions, App, KeyBinding, Menu, MenuItem};

actions!(menu, [Quit, HideApp, Minimize, Zoom]);

fn app_menu_name() -> &'static str {
    if cfg!(debug_assertions) {
        "FUTO Notes Dev"
    } else {
        "FUTO Notes"
    }
}

/// Install the menu bar + its supporting global actions/shortcuts. No-op on
/// non-macOS platforms.
pub fn init(cx: &mut App) {
    if !cfg!(target_os = "macos") {
        return;
    }

    // Global accelerators for the menu-only commands (so the menu shows them
    // and the chords work without opening the menu). Context `None` = global.
    cx.bind_keys([
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", HideApp, None),
        KeyBinding::new("cmd-m", Minimize, None),
    ]);

    cx.on_action(|_: &Quit, cx: &mut App| cx.quit());
    cx.on_action(|_: &HideApp, cx: &mut App| cx.hide());
    cx.on_action(|_: &Minimize, cx: &mut App| {
        if let Some(window) = cx.active_window() {
            window
                .update(cx, |_, window, _| window.minimize_window())
                .ok();
        }
    });
    cx.on_action(|_: &Zoom, cx: &mut App| {
        if let Some(window) = cx.active_window() {
            window.update(cx, |_, window, _| window.zoom_window()).ok();
        }
    });

    cx.set_menus(build_menus());
}

fn build_menus() -> Vec<Menu> {
    let app = app_menu_name();
    vec![
        // App menu (macOS titles it with the process name automatically).
        Menu {
            name: app.into(),
            items: vec![
                MenuItem::action(format!("Hide {app}"), HideApp),
                MenuItem::separator(),
                MenuItem::action(format!("Quit {app}"), Quit),
            ],
        },
        // File.
        Menu {
            name: "File".into(),
            items: vec![
                MenuItem::action("New Note", ws::NewNote),
                MenuItem::action("New Tab", ws::NewTab),
                MenuItem::separator(),
                MenuItem::action("Close Tab", ws::CloseTab),
                MenuItem::separator(),
                MenuItem::action("Settings…", ws::OpenSettings),
            ],
        },
        // Edit — dispatches the editor's own actions to the focused editor.
        // (gpui's `OsAction` clipboard entries route to AppKit's `cut:`/`copy:`
        // responder-chain selectors, which our custom-drawn editor isn't an
        // NSTextView for, so we dispatch the editor actions instead.)
        Menu {
            name: "Edit".into(),
            items: vec![
                MenuItem::action("Undo", ed::Undo),
                MenuItem::action("Redo", ed::Redo),
                MenuItem::separator(),
                MenuItem::action("Cut", ed::Cut),
                MenuItem::action("Copy", ed::Copy),
                MenuItem::action("Paste", ed::Paste),
                MenuItem::separator(),
                MenuItem::action("Select All", ed::SelectAll),
            ],
        },
        // View — search + tab navigation.
        Menu {
            name: "View".into(),
            items: vec![
                MenuItem::action("Find…", ws::OpenSearch),
                MenuItem::separator(),
                MenuItem::action("Next Tab", ws::NextTab),
                MenuItem::action("Previous Tab", ws::PrevTab),
                MenuItem::action("Reopen Closed Tab", ws::ReopenClosedTab),
            ],
        },
        // Window — gpui wires `setWindowsMenu_` for a menu named "Window",
        // giving the standard AppKit window list; we add Minimize/Zoom.
        Menu {
            name: "Window".into(),
            items: vec![
                MenuItem::action("Minimize", Minimize),
                MenuItem::action("Zoom", Zoom),
            ],
        },
    ]
}

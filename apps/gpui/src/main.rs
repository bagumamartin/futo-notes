//! FUTO Notes — native GPUI desktop shell.
//!
//! Startup contract (docs/spec/app.md): the window and shell render
//! immediately; theme/prefs/notes/search load in the background and apply
//! reactively. Nothing is awaited before the first frame.

mod keymap;
mod paths;
mod persist;
mod services;
mod store;
mod theme;
mod ui;

use gpui::{
    prelude::*, px, size, App, Application, AsyncApp, Bounds, Entity, TitlebarOptions,
    WindowBounds, WindowOptions,
};
use store::{dialogs::DialogState, notes::NotesStore, tabs::Tabs, toasts::ToastState};
use theme::{Theme, ThemeMode};
use ui::workspace::Workspace;

fn app_title() -> &'static str {
    if cfg!(debug_assertions) {
        "FUTO Notes Dev"
    } else {
        "FUTO Notes"
    }
}

/// Background boot: scan the vault (seeding the welcome note when empty)
/// and hand the snapshot to the store. Runs strictly AFTER first render.
fn boot_vault_scan(
    notes: Entity<NotesStore>,
    toasts: Entity<ToastState>,
    cx: &mut App,
) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        let result = cx
            .background_spawn(async move { services::vault::load_snapshot() })
            .await;
        match result {
            Ok(snapshot) => {
                notes
                    .update(cx, |store, cx| {
                        store.set_all(snapshot.notes, snapshot.folders, cx)
                    })
                    .ok();
            }
            Err(err) => {
                toasts
                    .update(cx, |toasts, cx| {
                        toasts.show(format!("Vault error: {err}"), cx)
                    })
                    .ok();
            }
        }
    })
    .detach();
}

fn main() {
    Application::new().run(|cx: &mut App| {
        // Placeholder theme so the first frame paints; re-resolved against
        // the real window appearance inside the open callback, and again
        // when `.app-state.json` loads in the background.
        cx.set_global(Theme::resolve(
            ThemeMode::Auto,
            gpui::WindowAppearance::Light,
        ));
        keymap::init(cx);

        // Entities start EMPTY — the first frame renders the shell with
        // empty state and data streams in reactively.
        let notes = cx.new(|_| NotesStore::new());
        let toasts = cx.new(|_| ToastState::new());
        let dialogs = cx.new(|_| DialogState::new());
        let tabs = cx.new(|_| Tabs::new());

        // The vault key for session persistence. Resolved once here (creating
        // the dir) so the window callback and background hydration agree; a
        // failure falls back to the build default (never blocks first render).
        let vault_root = paths::notes_root().unwrap_or_else(|_| paths::default_notes_root());

        let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(TitlebarOptions {
                    title: Some(app_title().into()),
                    ..Default::default()
                }),
                ..Default::default()
            },
            {
                let notes = notes.clone();
                let toasts = toasts.clone();
                let dialogs = dialogs.clone();
                let tabs = tabs.clone();
                move |window, cx| {
                    cx.set_global(Theme::resolve(ThemeMode::Auto, window.appearance()));
                    let workspace =
                        cx.new(|cx| Workspace::new(notes, toasts, dialogs, tabs, vault_root, cx));
                    // Focus the workspace root so its key context (tab
                    // shortcuts etc.) dispatches before any click lands.
                    let handle = gpui::Focusable::focus_handle(workspace.read(cx), cx);
                    window.focus(&handle);
                    workspace
                }
            },
        )
        .expect("failed to open window");

        boot_vault_scan(notes, toasts, cx);
        cx.activate(true);
    });
}

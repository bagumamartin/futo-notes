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
    WindowBounds, WindowHandle, WindowOptions,
};
use std::path::PathBuf;
use store::{
    dialogs::DialogState, notes::NotesStore, search::SearchController, settings::SettingsState,
    tabs::Tabs, toasts::ToastState,
};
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

/// Background boot: load `.app-state.json` (vault root), hydrate `SettingsState`,
/// thread the deviceId into the crash reporter, apply the persisted theme mode
/// to the window, then scan `.crashlogs/` — sending silently ("Always send") or
/// showing the crash dialog. Strictly AFTER first render; nothing awaited before.
fn boot_app_state(
    settings: Entity<SettingsState>,
    window: WindowHandle<Workspace>,
    vault_root: PathBuf,
    cx: &mut App,
) {
    cx.spawn(async move |cx: &mut AsyncApp| {
        let root = vault_root.clone();
        let state = cx
            .background_spawn(async move { persist::app_state::load(&root) })
            .await;
        let mode = state.preferences.theme;
        let device_id = state.device_id.clone();
        let crash_enabled = state.crash_reporting.enabled;
        let always_send = state.crash_reporting.always_send;

        settings.update(cx, |s, cx| s.hydrate(state, cx)).ok();
        if !device_id.is_empty() {
            services::crash::set_device_id(device_id);
        }
        // Theme application needs a Window; route through the window handle.
        window
            .update(cx, |_, window, cx| {
                theme::apply_theme_mode(mode, window, cx);
            })
            .ok();

        // Next-launch crash scan. Honors the Settings toggle: disabled → leave
        // logs untouched.
        if !crash_enabled {
            return;
        }
        let pending = cx
            .background_spawn(async move {
                services::crash::crashlog_dir()
                    .map(|dir| services::crash::scan_pending_in(&dir))
                    .unwrap_or_default()
            })
            .await;
        if pending.is_empty() {
            return;
        }
        if always_send {
            // Send without asking.
            let _ = cx
                .background_spawn(async move { services::crash::send_and_clear(pending, None) })
                .await;
        } else {
            settings
                .update(cx, |s, cx| s.show_crash_prompt(pending, cx))
                .ok();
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
        // Search coordinator (BM25). The engine boots in the background AFTER
        // first render (see below); the controller renders empty until then.
        let search = cx.new(|_| SearchController::new(notes.clone()));

        // The vault key for session persistence. Resolved once here (creating
        // the dir) so the window callback and background hydration agree; a
        // failure falls back to the build default (never blocks first render).
        let vault_root = paths::notes_root().unwrap_or_else(|_| paths::default_notes_root());
        let notes_dir_is_default = paths::load_notes_dir_override().is_none();

        // Install the panic hook FIRST — before the window opens — so a crash
        // during boot still lands a report in `<vault>/.crashlogs/`.
        services::crash::install_panic_hook(vault_root.join(".crashlogs"));

        let settings =
            cx.new(|cx| SettingsState::new(vault_root.clone(), notes_dir_is_default, cx));

        let bounds = Bounds::centered(None, size(px(1200.), px(800.)), cx);
        let window = cx
            .open_window(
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
                    let settings = settings.clone();
                    let tabs = tabs.clone();
                    let search = search.clone();
                    let vault_root = vault_root.clone();
                    move |window, cx| {
                        cx.set_global(Theme::resolve(ThemeMode::Auto, window.appearance()));
                        let workspace = cx.new(|cx| {
                            Workspace::new(
                                notes, toasts, dialogs, settings, tabs, search, vault_root, cx,
                            )
                        });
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
        boot_app_state(settings, window, vault_root.clone(), cx);
        // Boot the BM25 engine (opens the Tantivy index on the background
        // executor) and wire its readiness into the search controller.
        services::search::start(search, vault_root, cx);
        cx.activate(true);
    });
}

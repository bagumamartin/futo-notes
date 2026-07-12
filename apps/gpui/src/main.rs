//! FUTO Notes — native GPUI desktop shell.
//!
//! Startup contract (docs/spec/app.md): the window and shell render
//! immediately; theme/prefs/notes/search load in the background and apply
//! reactively. Nothing is awaited before the first frame.

mod keymap;
mod menus;
mod paths;
#[cfg(debug_assertions)]
mod perf_probe;
mod persist;
mod services;
mod store;
mod theme;
mod ui;

use gpui::{
    prelude::*, px, size, App, Application, AsyncApp, Bounds, Entity, TitlebarOptions,
    WindowBounds, WindowHandle, WindowOptions,
};
use services::sync_bridge::SyncCreds;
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

/// Build the E2EE `SyncCreds` to resume from persisted `.app-state.json`. Needs
/// the full connection identity (server URL + token + user/collection ids); the
/// password may be absent (forgotten) — the controller then shows the connected
/// UI but idles until the user re-enters it. Returns `None` (fully
/// disconnected) when any identity field is missing.
fn boot_sync_creds(state: &persist::app_state::AppState) -> Option<SyncCreds> {
    Some(SyncCreds {
        server_url: state.e2ee_server_url.clone()?,
        token: state.e2ee_auth_token.clone()?,
        user_id: state.e2ee_user_id.clone()?,
        collection_id: state.e2ee_collection_id.clone()?,
        password: state.e2ee_password.clone().unwrap_or_default(),
    })
}

/// Background boot: load `.app-state.json` (vault root), hydrate `SettingsState`,
/// thread the deviceId into the crash reporter, apply the persisted theme mode
/// to the window, resume E2EE sync when credentials are present, then scan
/// `.crashlogs/` — sending silently ("Always send") or showing the crash
/// dialog. Strictly AFTER first render; nothing awaited before.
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
        // Extract the sync boot inputs BEFORE `hydrate` consumes `state`.
        let boot_creds = boot_sync_creds(&state);
        let boot_last_synced = state.last_synced_at;
        let boot_last_error = state.last_sync_error.clone();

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

        // Resume E2EE sync (M7): hand the persisted identity + last-sync
        // bookkeeping to the workspace's controller, which resumes the session
        // and goes live when a password is stored (silent — no overlay). With
        // no stored password it stays in the connected UI, idle until re-entry.
        window
            .update(cx, |ws, _window, cx| {
                ws.boot_sync(boot_creds, boot_last_synced, boot_last_error, cx);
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
    // Single-instance guard (desktop parity with the Tauri shell): a second
    // launch focuses the running window and exits. Claimed BEFORE the window
    // opens; `FUTO_NOTES_MULTI_INSTANCE` disables it for parallel dev/QA.
    let instance = services::single_instance::acquire();
    if instance.should_exit() {
        return;
    }
    Application::new().run(move |cx: &mut App| {
        // Placeholder theme so the first frame paints; re-resolved against
        // the real window appearance inside the open callback, and again
        // when `.app-state.json` loads in the background.
        cx.set_global(Theme::resolve(
            ThemeMode::Auto,
            gpui::WindowAppearance::Light,
        ));
        keymap::init(cx);
        // Native menu bar (macOS-primary; no-op elsewhere). Menu items dispatch
        // the SAME action structs the keymap binds, so shortcuts stay in sync.
        menus::init(cx);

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
        // Keep the single-instance listener alive + focus this window when a
        // later launch pings us (no-op if the guard is disabled/secondary).
        instance.listen_if_primary(window, cx);
        cx.activate(true);
        // DEBUG-only large-note feel probe (editor-decision P1-7/P2-9). No-op
        // unless FUTO_PERF_PROBE=1; drives the real editor + quits when done.
        #[cfg(debug_assertions)]
        perf_probe::maybe_start(window, cx);
    });
}

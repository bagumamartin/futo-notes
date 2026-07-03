//! FUTO Notes — native GPUI desktop shell.
//!
//! Startup contract (docs/spec/app.md): the window and shell render
//! immediately; theme/prefs/notes/search load in the background and apply
//! reactively. Nothing is awaited before the first frame.

mod keymap;
mod paths;
mod theme;
mod ui;

use gpui::{
    prelude::*, px, size, App, Application, Bounds, TitlebarOptions, WindowBounds, WindowOptions,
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
            |window, cx| {
                cx.set_global(Theme::resolve(ThemeMode::Auto, window.appearance()));
                let workspace = cx.new(|cx| Workspace::new(cx));
                workspace.update(cx, |ws, cx| ws.focus_scratch_editor(window, cx));
                workspace
            },
        )
        .expect("failed to open window");
        cx.activate(true);
    });
}

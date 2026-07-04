//! The Settings bottom sheet — a faithful port of `docs/spec/settings-visual.md`
//! (the pixel-level acceptance spec), rendered from the workspace overlay
//! stack. Also the next-launch crash dialog (app.md "Feedback & crash
//! reporting").
//!
//! Layout fidelity vs the spec, with the deliberate simplifications called out:
//! - Dim scrim `rgba(--ink, 0.35)`; bottom-anchored, h-centered; click-outside
//!   / the × close it (suppressed while a full reset is blocking).
//! - Panel: ≤600px, top corners 16px, ≤85% height, internal scroll. The
//!   "sticky" header is a fixed flex-none row above the scroll region (GPUI has
//!   no CSS `position: sticky`); visually equivalent.
//! - Switch 48×28, segmented control Auto·Dark·Light (desktop order), inline
//!   inverse buttons, danger/link styles — all from `components.rs`. Transitions
//!   are instant (no CSS animation in hand-rolled GPUI widgets); the reset
//!   spinner is a static primary ring.

use crate::store::settings::ResetPhase;
use crate::store::sync::ConnectOverlay;
use crate::theme::{Theme, ThemeMode};
use crate::ui::components::{button, card, section_title, segmented_control, switch, ButtonKind};
use crate::ui::text_input::TextInput;
use crate::ui::workspace::Workspace;
use gpui::{
    actions, div, prelude::*, px, relative, AnyElement, Context, Entity, FontWeight, MouseButton,
    SharedString,
};

actions!(settings, [CloseSettingsSheet]);

/// A styled text-field container wrapping a [`TextInput`] entity (the input
/// renders itself; this supplies the border/background/padding).
fn input_field(input: &Entity<TextInput>, cx: &Context<Workspace>) -> gpui::Div {
    let colors = cx.global::<Theme>().colors;
    div()
        .w_full()
        .bg(colors.bg)
        .border_1()
        .border_color(colors.border)
        .rounded(px(10.))
        .px(px(12.))
        .py(px(10.))
        .child(input.clone())
}

fn input_label(text: impl Into<SharedString>, cx: &Context<Workspace>) -> gpui::Div {
    let colors = cx.global::<Theme>().colors;
    div()
        .text_size(px(13.))
        .text_color(colors.muted)
        .mb(px(6.))
        .child(text.into())
}

fn hint(text: impl Into<SharedString>, cx: &Context<Workspace>) -> gpui::Div {
    let colors = cx.global::<Theme>().colors;
    div()
        .my(px(6.))
        .text_size(px(13.))
        .text_color(colors.muted)
        .child(text.into())
}

/// A section = uppercase title (4px left indent) above its content.
fn section(title: &str, content: AnyElement, cx: &Context<Workspace>) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(px(8.))
        .child(section_title(title.to_string(), cx).pl(px(4.)))
        .child(content)
        .into_any_element()
}

/// The main sheet. Called from `Workspace::render_overlays` only when open.
pub fn render_settings_sheet(ws: &Workspace, cx: &mut Context<Workspace>) -> AnyElement {
    let theme = cx.global::<Theme>().clone();
    let colors = theme.colors;
    let settings = ws.settings_entity().clone();
    // Read the scalars we need up-front so no `read` borrow of `cx` outlives the
    // sub-section calls (which borrow `cx` mutably).
    let (reset_blocking, reset_phase) = {
        let s = settings.read(cx);
        (s.is_reset_blocking(), s.reset_phase.clone())
    };
    let (connect_blocking, connect_overlay) = {
        let s = ws.sync_entity().read(cx);
        (s.is_connect_blocking(), s.connect_overlay().cloned())
    };
    // Either blocking overlay suppresses the × close and click-outside dismiss.
    let blocking = reset_blocking || connect_blocking;
    let workspace = cx.entity();

    // ── Header ──
    let close_ws = workspace.clone();
    let header = div()
        .flex_none()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .px(px(20.))
        .pt(px(20.))
        .pb(px(12.))
        .bg(colors.bg)
        .child(
            div()
                .text_size(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(colors.text)
                .child("Settings"),
        )
        .when(!blocking, |el| {
            el.child(
                div()
                    .id("settings-close")
                    .size(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(10.))
                    .bg(colors.surface)
                    .text_size(px(22.))
                    .text_color(colors.muted)
                    .cursor_pointer()
                    .hover(move |st| st.bg(colors.border))
                    .child("×")
                    .on_click(move |_, _, cx| {
                        close_ws.update(cx, |w, cx| w.close_settings(cx));
                    }),
            )
        });

    // ── Body sections ──
    let body = div()
        .id("settings-body")
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .px(px(20.))
        .pb(px(20.))
        .flex()
        .flex_col()
        .gap(px(24.))
        .child(storage_section(ws, cx))
        .child(appearance_section(ws, cx))
        .child(sync_section(ws, cx))
        .child(crash_section(ws, cx))
        .child(danger_section(ws, cx))
        .child(version_footer(cx));

    // ── Panel ──
    let mut panel = div()
        .relative()
        .occlude()
        .flex()
        .flex_col()
        .w_full()
        .max_w(px(600.))
        .max_h(relative(0.85))
        .bg(colors.bg)
        .rounded_t(px(16.))
        .overflow_hidden()
        .child(header)
        .child(body);

    if let Some(phase) = reset_phase {
        panel = panel.child(reset_overlay(phase, cx));
    }
    // The connect + sync blocking overlay (settings-visual.md §Blocking
    // overlays → connect-sync overlay). Renders above the reset overlay slot;
    // only one is ever active at a time.
    if let Some(overlay) = connect_overlay {
        panel = panel.child(connect_sync_overlay(overlay, cx));
    }

    // ── Scrim (bottom-anchored, h-centered) ──
    let backdrop_ws = workspace.clone();
    div()
        // Escape dismisses the sheet (audit): the tracked focus + key context
        // let the `"SettingsSheet"` binding dispatch; the handler re-checks the
        // blocking-op suppression, so it's safe to always wire.
        .key_context("SettingsSheet")
        .track_focus(ws.settings_focus_handle())
        .on_action(cx.listener(Workspace::on_close_settings_sheet))
        .absolute()
        .inset_0()
        .bg(theme.overlay())
        // Modal: swallow clicks so nothing behind the scrim reacts.
        .occlude()
        .flex()
        .justify_center()
        .items_end()
        .when(!blocking, |el| {
            el.on_mouse_down(MouseButton::Left, move |_, _, cx| {
                backdrop_ws.update(cx, |w, cx| w.close_settings(cx));
            })
        })
        .child(panel)
        .into_any_element()
}

fn storage_section(ws: &Workspace, cx: &mut Context<Workspace>) -> AnyElement {
    let colors = cx.global::<Theme>().colors;
    let settings = ws.settings_entity().clone();
    let s = settings.read(cx);
    let path = s.vault_path_display();
    let is_default = s.notes_dir_is_default;
    let workspace = cx.entity();

    let change_ws = workspace.clone();
    let mut inner = card(cx)
        .p(px(14.))
        .flex()
        .flex_col()
        .child(
            div()
                .text_size(px(13.))
                .text_color(colors.muted)
                .child(SharedString::from(path)),
        )
        .child(
            div().mt(px(10.)).child(
                button("settings-change-dir", "Change directory…")
                    .inline()
                    .full_width()
                    .on_click(move |_, _, cx| {
                        change_ws.update(cx, |w, cx| w.change_notes_dir(cx));
                    }),
            ),
        );
    if !is_default {
        let reset_ws = workspace.clone();
        inner = inner.child(
            button("settings-reset-dir", "Reset to default")
                .link()
                .on_click(move |_, _, cx| {
                    reset_ws.update(cx, |w, cx| w.reset_notes_dir(cx));
                }),
        );
    }
    section("Storage", inner.into_any_element(), cx)
}

fn appearance_section(ws: &Workspace, cx: &mut Context<Workspace>) -> AnyElement {
    let settings = ws.settings_entity().clone();
    let mode = settings.read(cx).theme_mode();
    // Desktop order: Auto · Dark · Light.
    let active = match mode {
        ThemeMode::Auto => 0,
        ThemeMode::Dark => 1,
        ThemeMode::Light => 2,
    };
    let labels: Vec<SharedString> = vec!["Auto".into(), "Dark".into(), "Light".into()];
    let theme_ws = cx.entity();
    let control = segmented_control(
        "theme-seg",
        &labels,
        active,
        move |i, window, cx| {
            let next = match i {
                0 => ThemeMode::Auto,
                1 => ThemeMode::Dark,
                _ => ThemeMode::Light,
            };
            theme_ws.update(cx, |w, cx| w.set_theme_mode(next, window, cx));
        },
        cx,
    );

    let inner = card(cx)
        .p(px(14.))
        .flex()
        .flex_col()
        .child(control)
        .child(hint("Auto follows your system theme.", cx));
    section("Appearance", inner.into_any_element(), cx)
}

/// "Last sync: never" or "Last sync: 3m ago" (settings-visual.md §Sync). Reuses
/// the shared relative-time bucketing (`for_you::relative_time`).
fn last_sync_hint_text(last_synced_at: Option<i64>) -> String {
    match last_synced_at {
        Some(at) => format!(
            "Last sync: {}",
            crate::ui::for_you::relative_time(futo_notes_core::files::now_ms(), at)
        ),
        None => "Last sync: never".to_string(),
    }
}

fn sync_section(ws: &Workspace, cx: &mut Context<Workspace>) -> AnyElement {
    // Clone the reactive status + the shared input entities up-front so the
    // `read` borrows of `cx` don't outlive the card builders below.
    let status = ws.sync_entity().read(cx).status().clone();
    let (server_url, password) = {
        let s = ws.settings_entity().read(cx);
        (s.server_url.clone(), s.password.clone())
    };

    let inner = if status.connected {
        connected_sync_card(&status, &server_url, &password, cx)
    } else {
        disconnected_sync_card(&status, &server_url, &password, cx)
    };
    section("Sync", inner, cx)
}

/// Disconnected Sync card (settings-visual.md §Disconnected): editable URL +
/// password, a Connect button, and the last-sync hint.
fn disconnected_sync_card(
    status: &crate::store::sync::SyncUiStatus,
    server_url: &Entity<TextInput>,
    password: &Entity<TextInput>,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let connect_ws = cx.entity();
    let mut inner = card(cx)
        .p(px(14.))
        .flex()
        .flex_col()
        .child(input_label("Server URL", cx))
        .child(input_field(server_url, cx).mb(px(10.)))
        .child(input_label("Password", cx))
        .child(input_field(password, cx).mb(px(10.)))
        .child(hint(
            "Use the password you configured when installing your FUTO Notes server.",
            cx,
        ))
        .child(
            div().mt(px(4.)).mb(px(6.)).child(
                button("settings-connect", "Connect")
                    .inline()
                    .full_width()
                    .on_click(move |_, _, cx| {
                        connect_ws.update(cx, |w, cx| w.connect_sync(cx));
                    }),
            ),
        )
        .child(hint(last_sync_hint_text(status.last_synced_at), cx));
    if let Some(err) = &status.last_error {
        inner = inner.child(status_line(err.clone(), cx));
    }
    inner.into_any_element()
}

/// Connected Sync card (settings-visual.md §Connected): read-only URL (click →
/// reset-connection confirm), the password state, "Sync now", and the "Forget
/// password" / "Reset connection" links.
fn connected_sync_card(
    status: &crate::store::sync::SyncUiStatus,
    server_url: &Entity<TextInput>,
    password: &Entity<TextInput>,
    cx: &mut Context<Workspace>,
) -> AnyElement {
    let colors = cx.global::<Theme>().colors;
    let url_text = server_url.read(cx).content().to_string();
    let syncing = status.syncing;
    let has_password = status.has_password;

    let mut inner = card(cx).p(px(14.)).flex().flex_col();

    // 1. Read-only URL — clicking it opens the reset-connection confirm.
    let reset_ws = cx.entity();
    inner = inner.child(input_label("Server URL", cx)).child(
        div()
            .id("sync-url-readonly")
            .w_full()
            .bg(colors.bg)
            .border_1()
            .border_color(colors.border)
            .rounded(px(10.))
            .px(px(12.))
            .py(px(10.))
            .mb(px(10.))
            .opacity(0.7)
            .cursor_pointer()
            .text_size(px(14.))
            .text_color(colors.text)
            .child(SharedString::from(url_text))
            .on_click(move |_, _, cx| {
                reset_ws.update(cx, |w, cx| w.reset_sync_connection(cx));
            }),
    );

    // 2. Password state: saved → hint; forgotten → re-entry field.
    if has_password {
        inner = inner.child(hint("Password saved on this device.", cx));
    } else {
        inner = inner
            .child(input_label("Vault password", cx))
            .child(input_field(password, cx).mb(px(10.)));
    }

    // 3. "Sync now" (→ "Working..." + disabled while busy).
    let sync_ws = cx.entity();
    inner = inner.child(
        div().mt(px(4.)).mb(px(6.)).child(
            button(
                "settings-sync-now",
                if syncing { "Working..." } else { "Sync now" },
            )
            .inline()
            .full_width()
            .disabled(syncing)
            .on_click(move |_, _, cx| {
                sync_ws.update(cx, |w, cx| w.sync_now(cx));
            }),
        ),
    );

    // 4. "Forget password" (only when a password is saved).
    if has_password {
        let forget_ws = cx.entity();
        inner = inner.child(
            button("settings-forget-password", "Forget password")
                .link()
                .on_click(move |_, _, cx| {
                    forget_ws.update(cx, |w, cx| w.forget_sync_password(cx));
                }),
        );
    }

    // 5. "Reset connection".
    let reset_link_ws = cx.entity();
    inner = inner.child(
        div().mt(px(4.)).child(
            button("settings-reset-connection", "Reset connection")
                .link()
                .on_click(move |_, _, cx| {
                    reset_link_ws.update(cx, |w, cx| w.reset_sync_connection(cx));
                }),
        ),
    );

    // 6. Last-sync hint + optional status/error line.
    inner = inner.child(hint(last_sync_hint_text(status.last_synced_at), cx).mt(px(6.)));
    if let Some(err) = &status.last_error {
        inner = inner.child(status_line(err.clone(), cx));
    }
    inner.into_any_element()
}

/// A muted status/error hint below the sync actions (settings-visual.md: "an
/// optional status line").
fn status_line(message: String, cx: &Context<Workspace>) -> gpui::Div {
    let colors = cx.global::<Theme>().colors;
    div()
        .mt(px(2.))
        .text_size(px(13.))
        .text_color(colors.danger)
        .child(SharedString::from(message))
}

/// A crash-reporting toggle row (settings-visual.md §Crash Reporting). `sub`
/// fuses it to the parent above (indented, only bottom corners rounded).
fn toggle_row(
    id: &str,
    label: &str,
    desc: &str,
    on: bool,
    sub: bool,
    on_toggle: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
    cx: &Context<Workspace>,
) -> AnyElement {
    let colors = cx.global::<Theme>().colors;
    let mut row = div()
        .w_full()
        .flex()
        .items_center()
        .justify_between()
        .bg(colors.surface)
        .py(px(14.))
        .px(px(16.))
        .mb(px(2.));
    if sub {
        row = row.pl(px(24.)).rounded_b(px(12.)).mb(px(0.));
    } else {
        row = row.rounded(px(12.));
    }
    row.child(
        div()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .text_size(px(16.))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(colors.text)
                    .child(label.to_string()),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(colors.muted)
                    .child(desc.to_string()),
            ),
    )
    .child(
        div().ml(px(12.)).child(
            switch(SharedString::from(format!("{id}-switch")), on)
                .on_toggle(move |_, window, cx| on_toggle(window, cx)),
        ),
    )
    .into_any_element()
}

fn crash_section(ws: &Workspace, cx: &mut Context<Workspace>) -> AnyElement {
    let settings = ws.settings_entity().clone();
    let s = settings.read(cx);
    let enabled = s.crash_enabled();
    let always = s.crash_always_send();

    let enable_settings = settings.clone();
    let mut col = div().flex().flex_col().child(toggle_row(
        "crash-enabled",
        "Share crash reports",
        "Help improve FUTO Notes by sharing anonymous crash logs when they occur",
        enabled,
        false,
        move |_window, cx| {
            enable_settings.update(cx, |s, cx| s.set_crash_enabled(!enabled, cx));
        },
        cx,
    ));
    if enabled {
        let always_settings = settings.clone();
        col = col.child(toggle_row(
            "crash-always",
            "Always send automatically",
            "Send reports without asking each time",
            always,
            true,
            move |_window, cx| {
                always_settings.update(cx, |s, cx| s.set_crash_always_send(!always, cx));
            },
            cx,
        ));
    }
    section("Crash Reporting", col.into_any_element(), cx)
}

/// A danger-zone list button (settings-visual.md §Danger zone): surface bg,
/// left-aligned stacked label (danger-colored) + muted description.
fn danger_button(
    id: &str,
    label: &str,
    desc: &str,
    disabled: bool,
    on_click: impl Fn(&mut gpui::Window, &mut gpui::App) + 'static,
    cx: &Context<Workspace>,
) -> gpui::Stateful<gpui::Div> {
    let colors = cx.global::<Theme>().colors;
    let mut el = div()
        .id(SharedString::from(id.to_string()))
        .w_full()
        .flex()
        .flex_col()
        .gap(px(2.))
        .bg(colors.surface)
        .rounded(px(12.))
        .py(px(14.))
        .px(px(16.))
        .child(
            div()
                .text_size(px(16.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(colors.danger)
                .child(label.to_string()),
        )
        .child(
            div()
                .text_size(px(13.))
                .text_color(colors.muted)
                .child(desc.to_string()),
        );
    if disabled {
        el = el.opacity(0.6);
    } else {
        el = el
            .cursor_pointer()
            .on_click(move |_, window, cx| on_click(window, cx));
    }
    el
}

fn danger_section(ws: &Workspace, cx: &mut Context<Workspace>) -> AnyElement {
    let settings = ws.settings_entity().clone();
    let deleting = settings.read(cx).is_reset_blocking();
    let reset_ws = cx.entity();

    let mut col = div().flex().flex_col().child(danger_button(
        "settings-full-reset",
        "Full reset",
        if deleting {
            "Deleting..."
        } else {
            "Permanently remove all notes and app data"
        },
        deleting,
        move |_window, cx| {
            reset_ws.update(cx, |w, cx| w.begin_full_reset(cx));
        },
        cx,
    ));

    // Debug-only "Test crash" (settings-visual.md §Danger zone).
    if cfg!(debug_assertions) {
        col = col.child(
            div().mt(px(8.)).child(danger_button(
                "settings-test-crash",
                "Test crash",
                "Throw an error to test crash reporting",
                false,
                move |_window, _cx| {
                    panic!("Test crash from Settings");
                },
                cx,
            )),
        );
    }
    section("Danger zone", col.into_any_element(), cx)
}

fn version_footer(cx: &Context<Workspace>) -> AnyElement {
    let colors = cx.global::<Theme>().colors;
    div()
        .w_full()
        .my(px(16.))
        .flex()
        .justify_center()
        .text_size(px(12.))
        .text_color(colors.muted)
        .child(SharedString::from(format!(
            "FUTO Notes v{}",
            env!("CARGO_PKG_VERSION")
        )))
        .into_any_element()
}

/// The in-panel blocking overlay during a full reset (settings-visual.md
/// §Blocking overlays → nuke overlay). The spinner is a static primary ring.
fn reset_overlay(phase: ResetPhase, cx: &mut Context<Workspace>) -> AnyElement {
    let colors = cx.global::<Theme>().colors;
    let workspace = cx.entity();
    let mut overlay = div()
        .absolute()
        .inset_0()
        .bg(colors.bg)
        .rounded_t(px(16.))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(16.));

    match phase {
        ResetPhase::Deleting => {
            overlay = overlay
                .child(
                    div()
                        .size(px(32.))
                        .rounded(px(16.))
                        .border_2()
                        .border_color(colors.primary),
                )
                .child(
                    div()
                        .text_size(px(15.))
                        .text_color(colors.muted)
                        .child("Deleting all notes..."),
                );
        }
        ResetPhase::Error(message) => {
            overlay = overlay
                .child(
                    div()
                        .px(px(24.))
                        .text_size(px(14.))
                        .text_color(colors.danger)
                        .child(message),
                )
                .child(
                    button("reset-close", "Close")
                        .kind(ButtonKind::Secondary)
                        .on_click(move |_, _, cx| {
                            workspace.update(cx, |w, cx| w.clear_reset(cx));
                        }),
                );
        }
    }
    overlay.into_any_element()
}

/// The in-panel connect + sync blocking overlay (settings-visual.md §Blocking
/// overlays → connect-sync overlay). `Phase` shows the static spinner ring +
/// phase text and blocks dismissal; `Error` shows the message + a "Close"
/// button (→ `dismiss_connect_overlay`). Same layout as [`reset_overlay`].
fn connect_sync_overlay(overlay: ConnectOverlay, cx: &mut Context<Workspace>) -> AnyElement {
    let colors = cx.global::<Theme>().colors;
    let workspace = cx.entity();
    let mut el = div()
        .absolute()
        .inset_0()
        .bg(colors.bg)
        .rounded_t(px(16.))
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(16.));

    match overlay {
        ConnectOverlay::Phase(text) => {
            el = el
                .child(
                    div()
                        .size(px(32.))
                        .rounded(px(16.))
                        .border_2()
                        .border_color(colors.primary),
                )
                .child(
                    div()
                        .px(px(24.))
                        .text_size(px(15.))
                        .text_color(colors.muted)
                        .child(SharedString::from(text)),
                );
        }
        ConnectOverlay::Error(message) => {
            el = el
                .child(
                    div()
                        .px(px(24.))
                        .text_size(px(14.))
                        .text_color(colors.danger)
                        .child(SharedString::from(message)),
                )
                .child(
                    button("connect-overlay-close", "Close")
                        .kind(ButtonKind::Secondary)
                        .on_click(move |_, _, cx| {
                            workspace.update(cx, |w, cx| w.dismiss_connect_overlay(cx));
                        }),
                );
        }
    }
    el.into_any_element()
}

// ── Crash dialog ───────────────────────────────────────────────────────────

/// The next-launch crash-report dialog. Called from `render_overlays` only when
/// a crash prompt is pending (`enabled && !alwaysSend`).
pub fn render_crash_dialog(ws: &Workspace, cx: &mut Context<Workspace>) -> AnyElement {
    let theme = cx.global::<Theme>().clone();
    let colors = theme.colors;
    let settings = ws.settings_entity().clone();
    let s = settings.read(cx);
    let Some(prompt) = &s.crash_prompt else {
        return div().into_any_element();
    };
    let expanded = prompt.expanded;
    let always = prompt.always_send;
    let sending = prompt.sending;
    let description = prompt.description.clone();
    let report_json = prompt
        .pending
        .first()
        .and_then(|p| serde_json::to_string_pretty(&p.report).ok())
        .unwrap_or_default();
    let count = prompt.pending.len();
    let workspace = cx.entity();

    let mut dialog = div()
        .w(px(460.))
        .max_h(relative(0.8))
        .bg(colors.bg)
        .rounded(px(12.))
        .border_1()
        .border_color(colors.border)
        .p(px(20.))
        .flex()
        .flex_col()
        .gap(px(12.))
        .occlude()
        .child(
            div()
                .text_size(px(16.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(if count > 1 {
                    format!("Send {count} crash reports?")
                } else {
                    "Send crash report?".to_string()
                }),
        )
        .child(
            div()
                .text_size(px(13.))
                .text_color(colors.muted)
                .child("FUTO Notes recovered from a crash. Sending the report helps us fix it."),
        );

    // "View report" disclosure.
    let toggle_ws = workspace.clone();
    dialog = dialog.child(
        button(
            "crash-view",
            if expanded {
                "Hide report"
            } else {
                "View report"
            },
        )
        .link()
        .on_click(move |_, _, cx| {
            toggle_ws.update(cx, |w, cx| w.toggle_crash_report(cx));
        }),
    );
    if expanded {
        dialog = dialog.child(
            div()
                .id("crash-report-json")
                .max_h(px(200.))
                .overflow_y_scroll()
                .bg(colors.surface)
                .rounded(px(8.))
                .p(px(10.))
                .text_size(px(11.))
                .font_family("Menlo")
                .text_color(colors.muted)
                .child(SharedString::from(report_json)),
        );
    }

    // "What were you doing?" free-text.
    dialog = dialog.child(
        div()
            .w_full()
            .bg(colors.bg)
            .border_1()
            .border_color(colors.border)
            .rounded(px(10.))
            .px(px(12.))
            .py(px(10.))
            .child(description),
    );

    // "Always send" checkbox.
    let check_ws = workspace.clone();
    let check_bg = if always { colors.primary } else { colors.bg };
    dialog = dialog.child(
        div()
            .id("crash-always")
            .flex()
            .items_center()
            .gap(px(8.))
            .cursor_pointer()
            .on_click(move |_, _, cx| {
                check_ws.update(cx, |w, cx| w.toggle_crash_always_send(cx));
            })
            .child(
                div()
                    .size(px(18.))
                    .rounded(px(4.))
                    .border_1()
                    .border_color(colors.border)
                    .bg(check_bg)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(12.))
                    .text_color(colors.bg)
                    .when(always, |el| el.child("✓")),
            )
            .child(
                div()
                    .text_size(px(13.))
                    .text_color(colors.text)
                    .child("Always send crash reports"),
            ),
    );

    // Send / Don't Send.
    let send_ws = workspace.clone();
    let dismiss_ws = workspace.clone();
    dialog = dialog.child(
        div()
            .flex()
            .justify_end()
            .gap(px(8.))
            .child(
                button("crash-dismiss", "Don't Send")
                    .kind(ButtonKind::Secondary)
                    .disabled(sending)
                    .on_click(move |_, _, cx| {
                        dismiss_ws.update(cx, |w, cx| w.dismiss_crash(cx));
                    }),
            )
            .child(
                button("crash-send", if sending { "Sending..." } else { "Send" })
                    .primary()
                    .disabled(sending)
                    .on_click(move |_, _, cx| {
                        send_ws.update(cx, |w, cx| w.send_crash(cx));
                    }),
            ),
    );

    div()
        .absolute()
        .inset_0()
        .bg(theme.overlay())
        // Modal: no dismiss-on-outside (must choose Send / Don't Send), and
        // nothing behind reacts.
        .occlude()
        .flex()
        .items_center()
        .justify_center()
        .child(dialog)
        .into_any_element()
}

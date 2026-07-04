//! `SettingsState` — the Settings sheet's reactive state plus the crash-prompt
//! state, and the single owner of the persisted `.app-state.json` in memory.
//!
//! Mutations update the in-memory [`AppState`] and write it through
//! [`persist::app_state::save`] on the background executor (atomic, unknown
//! fields preserved). Theme *application* (which needs a `Window`) stays with
//! the workspace; this entity only persists the chosen mode.

use crate::persist::app_state::{self, AppState};
use crate::services::crash::PendingCrash;
use crate::theme::ThemeMode;
use crate::ui::text_input::TextInput;
use gpui::{prelude::*, Context, Entity, SharedString};
use std::path::PathBuf;

/// Pre-validate a sync server URL before Connect (ported verbatim from
/// `syncServiceE2ee.ts::validateSyncServerUrl`; the copy is held in lockstep
/// via `tests/conformance/server-url.json`). Returns an actionable message, or
/// `None` when acceptable.
pub fn validate_server_url(url: &str) -> Option<String> {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return Some("Enter a server URL.".to_string());
    }
    let lower = trimmed.to_lowercase();
    if !lower.starts_with("http://") && !lower.starts_with("https://") {
        return Some("Add http:// or https:// to the start of the server URL.".to_string());
    }
    None
}

/// The in-sheet blocking overlay phase during a full reset (settings-visual.md
/// "Blocking overlays" → nuke overlay).
#[derive(Debug, Clone, PartialEq)]
pub enum ResetPhase {
    Deleting,
    Error(SharedString),
}

/// The next-launch crash dialog (app.md "Feedback & crash reporting").
pub struct CrashPrompt {
    pub pending: Vec<PendingCrash>,
    /// Optional "What were you doing?" free-text.
    pub description: Entity<TextInput>,
    /// The dialog's "Always send" checkbox (mirrors the Settings toggle).
    pub always_send: bool,
    /// "View report" disclosure.
    pub expanded: bool,
    /// True while the POST is in flight (disables the buttons).
    pub sending: bool,
}

pub struct SettingsState {
    pub open: bool,
    state: AppState,
    /// Server URL + password fields for the disconnected Sync card.
    pub server_url: Entity<TextInput>,
    pub password: Entity<TextInput>,
    /// Where `.app-state.json` lives + the Storage readout path. Updated when
    /// the user changes the notes directory.
    pub vault_root: PathBuf,
    /// True when the notes dir is the build default (hides "Reset to default").
    pub notes_dir_is_default: bool,
    pub reset_phase: Option<ResetPhase>,
    pub crash_prompt: Option<CrashPrompt>,
}

impl SettingsState {
    pub fn new(vault_root: PathBuf, notes_dir_is_default: bool, cx: &mut Context<Self>) -> Self {
        let server_url = cx.new(|cx| TextInput::new(cx, "notes.example.com"));
        let password = cx.new(|cx| TextInput::new(cx, "Server password").masked());
        SettingsState {
            open: false,
            state: AppState::default(),
            server_url,
            password,
            vault_root,
            notes_dir_is_default,
            reset_phase: None,
            crash_prompt: None,
        }
    }

    // ── Read accessors ──

    pub fn theme_mode(&self) -> ThemeMode {
        self.state.preferences.theme
    }
    pub fn crash_enabled(&self) -> bool {
        self.state.crash_reporting.enabled
    }
    pub fn crash_always_send(&self) -> bool {
        self.state.crash_reporting.always_send
    }
    pub fn vault_path_display(&self) -> String {
        self.vault_root.to_string_lossy().to_string()
    }
    /// A blocking op (full reset) is up: overlay/Escape dismissal is suppressed.
    pub fn is_reset_blocking(&self) -> bool {
        matches!(self.reset_phase, Some(ResetPhase::Deleting))
    }

    // ── Sheet open/close ──

    pub fn open_sheet(&mut self, cx: &mut Context<Self>) {
        self.open = true;
        cx.notify();
    }

    /// Close the sheet unless a full reset is mid-flight (blocking).
    pub fn close_sheet(&mut self, cx: &mut Context<Self>) {
        if self.is_reset_blocking() {
            return;
        }
        self.open = false;
        self.reset_phase = None;
        cx.notify();
    }

    // ── Hydration from the loaded `.app-state.json` ──

    pub fn hydrate(&mut self, state: AppState, cx: &mut Context<Self>) {
        // Reflect the saved server URL into the input (no Changed emit).
        if let Some(url) = state.e2ee_server_url.clone() {
            self.server_url.update(cx, |i, cx| i.set_content(url, cx));
        }
        self.state = state;
        cx.notify();
    }

    // ── Mutations (persist + notify) ──

    /// Persist the chosen theme mode. Application to the window is the caller's
    /// job (`apply_theme_mode`), which needs a `Window`.
    pub fn set_theme(&mut self, mode: ThemeMode, cx: &mut Context<Self>) {
        if self.state.preferences.theme == mode {
            return;
        }
        self.state.preferences.theme = mode;
        self.persist(cx);
        cx.notify();
    }

    pub fn set_crash_enabled(&mut self, enabled: bool, cx: &mut Context<Self>) {
        self.state.crash_reporting.enabled = enabled;
        // Turning off sharing also clears "always send" (settings-visual.md:
        // the sub-row only exists while sharing is on).
        if !enabled {
            self.state.crash_reporting.always_send = false;
        }
        self.persist(cx);
        cx.notify();
    }

    pub fn set_crash_always_send(&mut self, always: bool, cx: &mut Context<Self>) {
        self.state.crash_reporting.always_send = always;
        self.persist(cx);
        cx.notify();
    }

    /// Remember the entered server URL so M7's Connect picks it up.
    pub fn set_server_url(&mut self, url: impl Into<String>, cx: &mut Context<Self>) {
        let url = url.into();
        self.state.e2ee_server_url = if url.is_empty() { None } else { Some(url) };
        self.persist(cx);
    }

    // ── E2EE sync credentials (owned by `SyncController`, persisted here) ──

    /// Persist the full E2EE connection identity after a successful connect /
    /// resume. Field names round-trip byte-compatibly with the Svelte shell's
    /// `.app-state.json` (`e2eeServerUrl`/`e2eeAuthToken`/`e2eeUserId`/
    /// `e2eeCollectionId`/`e2eePassword`). Also reflects the URL into the
    /// (now read-only) Server URL input.
    pub fn set_sync_credentials(
        &mut self,
        server_url: &str,
        token: &str,
        user_id: &str,
        collection_id: &str,
        password: &str,
        cx: &mut Context<Self>,
    ) {
        self.state.e2ee_server_url = Some(server_url.to_string());
        self.state.e2ee_auth_token = Some(token.to_string());
        self.state.e2ee_user_id = Some(user_id.to_string());
        self.state.e2ee_collection_id = Some(collection_id.to_string());
        self.state.e2ee_password = if password.is_empty() {
            None
        } else {
            Some(password.to_string())
        };
        self.server_url
            .update(cx, |i, cx| i.set_content(server_url.to_string(), cx));
        self.persist(cx);
        cx.notify();
    }

    /// "Reset connection": clear every E2EE field (server/token/ids/salt/
    /// password) and blank the password input. The URL input is left as-is so
    /// the user can immediately reconnect to the same server.
    pub fn clear_sync_credentials(&mut self, cx: &mut Context<Self>) {
        self.state.e2ee_auth_token = None;
        self.state.e2ee_user_id = None;
        self.state.e2ee_collection_id = None;
        self.state.e2ee_salt = None;
        self.state.e2ee_password = None;
        self.password.update(cx, |i, cx| i.set_content("", cx));
        self.persist(cx);
        cx.notify();
    }

    /// "Forget password": drop the stored password only (connection config
    /// kept). A restart then requires re-entering it to sync.
    pub fn forget_sync_password(&mut self, cx: &mut Context<Self>) {
        self.state.e2ee_password = None;
        self.persist(cx);
        cx.notify();
    }

    /// Persist the last-sync bookkeeping (`lastSyncedAt` + `lastSyncError`)
    /// after a sync cycle. No `cx.notify()` — the `SyncController` owns the
    /// reactive status; this is just the durable copy.
    pub fn set_last_synced(&mut self, at: Option<i64>, error: String, cx: &mut Context<Self>) {
        self.state.last_synced_at = at;
        self.state.last_sync_error = error;
        self.persist(cx);
    }

    // ── Reset phase ──

    pub fn begin_reset(&mut self, cx: &mut Context<Self>) {
        self.reset_phase = Some(ResetPhase::Deleting);
        cx.notify();
    }
    pub fn reset_error(&mut self, message: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.reset_phase = Some(ResetPhase::Error(message.into()));
        cx.notify();
    }
    pub fn clear_reset(&mut self, cx: &mut Context<Self>) {
        self.reset_phase = None;
        cx.notify();
    }

    /// Full reset wiped `.app-state.json`; return to defaults in memory (the
    /// Svelte shell reaches the same state via `window.location.reload()`).
    pub fn reset_to_defaults(&mut self, cx: &mut Context<Self>) {
        self.state = AppState::default();
        self.server_url.update(cx, |i, cx| i.set_content("", cx));
        self.password.update(cx, |i, cx| i.set_content("", cx));
        self.open = false;
        self.reset_phase = None;
        cx.notify();
    }

    pub fn set_notes_dir(&mut self, root: PathBuf, is_default: bool, cx: &mut Context<Self>) {
        self.vault_root = root;
        self.notes_dir_is_default = is_default;
        cx.notify();
    }

    // ── Crash prompt ──

    pub fn show_crash_prompt(&mut self, pending: Vec<PendingCrash>, cx: &mut Context<Self>) {
        let description = cx.new(|cx| TextInput::new(cx, "What were you doing? (optional)"));
        let always_send = self.state.crash_reporting.always_send;
        self.crash_prompt = Some(CrashPrompt {
            pending,
            description,
            always_send,
            expanded: false,
            sending: false,
        });
        cx.notify();
    }

    pub fn toggle_crash_expanded(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.crash_prompt {
            p.expanded = !p.expanded;
            cx.notify();
        }
    }

    /// Toggle the dialog's "Always send" checkbox; persists it to the same
    /// preference the Settings toggle uses.
    pub fn toggle_crash_prompt_always_send(&mut self, cx: &mut Context<Self>) {
        let next = match &self.crash_prompt {
            Some(p) => !p.always_send,
            None => return,
        };
        if let Some(p) = &mut self.crash_prompt {
            p.always_send = next;
        }
        self.state.crash_reporting.always_send = next;
        self.persist(cx);
        cx.notify();
    }

    pub fn crash_prompt_sending(&mut self, sending: bool, cx: &mut Context<Self>) {
        if let Some(p) = &mut self.crash_prompt {
            p.sending = sending;
            cx.notify();
        }
    }

    pub fn dismiss_crash_prompt(&mut self, cx: &mut Context<Self>) {
        self.crash_prompt = None;
        cx.notify();
    }

    // ── Persistence ──

    fn persist(&mut self, cx: &mut Context<Self>) {
        self.state.ensure_device_id();
        let state = self.state.clone();
        let root = self.vault_root.clone();
        cx.background_spawn(async move {
            if let Err(err) = app_state::save(&root, &state) {
                eprintln!("app-state save failed: {err}");
            }
        })
        .detach();
    }
}

#[cfg(test)]
mod tests {
    // The mutation methods require a live `Context<SettingsState>` (they create
    // child `TextInput` entities and spawn background writes), so behavioral
    // coverage lives in the `persist::app_state` unit tests (round-trip,
    // defaults, device-id) which exercise the state these methods mutate.
    use crate::store::settings::{validate_server_url, ResetPhase};

    #[test]
    fn reset_phase_equality() {
        assert_eq!(ResetPhase::Deleting, ResetPhase::Deleting);
        assert_ne!(
            ResetPhase::Deleting,
            ResetPhase::Error("boom".into())
        );
    }

    #[test]
    fn server_url_scheme_validation() {
        assert_eq!(validate_server_url(""), Some("Enter a server URL.".into()));
        assert_eq!(validate_server_url("   "), Some("Enter a server URL.".into()));
        assert_eq!(
            validate_server_url("notes.example.com"),
            Some("Add http:// or https:// to the start of the server URL.".into())
        );
        assert_eq!(validate_server_url("http://127.0.0.1:3100"), None);
        assert_eq!(validate_server_url("  https://notes.example.com  "), None);
        assert_eq!(validate_server_url("HTTPS://EXAMPLE.COM"), None);
    }
}

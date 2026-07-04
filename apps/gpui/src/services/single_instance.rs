//! Single-instance guard (desktop parity with the Tauri shell's
//! `tauri-plugin-single-instance`): a second launch of the app focuses the
//! existing window instead of opening a duplicate.
//!
//! gpui 0.2.2 exposes no built-in single-instance hook, so we roll a tiny
//! local rendezvous in [`paths::app_data_dir`](crate::paths::app_data_dir):
//! the first instance binds a local socket and listens; a second instance
//! connects, pings, and exits without opening a window. On each ping the
//! primary raises + focuses its window (`cx.activate` + `Window::activate_window`),
//! matching the Tauri plugin callback (`w.set_focus()`).
//!
//! Gated off by `FUTO_NOTES_MULTI_INSTANCE` exactly like the Tauri shell (see
//! `apps/tauri/src-tauri/src/lib.rs`), so parallel dev/QA instances still work.
//!
//! Rendezvous transport is platform-specific but the public API is not:
//! - unix → a `UnixListener` at `<app_data>/single-instance.sock`,
//! - other → a loopback `TcpListener` whose port is recorded in
//!   `<app_data>/single-instance.port`.
//!
//! Every failure degrades gracefully to "just launch normally" — the guard
//! must never block or crash startup.

use crate::paths;
use crate::ui::workspace::Workspace;
use futures::StreamExt;
use gpui::{App, AsyncApp, WindowHandle};
use std::path::Path;

const MULTI_INSTANCE_ENV: &str = "FUTO_NOTES_MULTI_INSTANCE";

/// The outcome of claiming single-instance ownership.
pub enum Instance {
    /// This process owns the instance; hold [`Primary`] and call
    /// [`Instance::listen_if_primary`] after the window opens to keep the
    /// listener alive and wire focus-on-ping.
    Primary(Primary),
    /// Another instance is already running; we pinged it to focus. The caller
    /// should exit immediately (see [`Instance::should_exit`]).
    Secondary,
    /// Single-instance is disabled (`FUTO_NOTES_MULTI_INSTANCE`) or the
    /// rendezvous could not be established — launch normally.
    Disabled,
}

impl Instance {
    /// True when a primary instance already handled the launch: the caller
    /// must exit without opening a window.
    pub fn should_exit(&self) -> bool {
        matches!(self, Instance::Secondary)
    }

    /// If this is the primary instance, keep its listener alive and focus the
    /// window whenever a later launch pings us. No-op otherwise.
    pub fn listen_if_primary(self, window: WindowHandle<Workspace>, cx: &mut App) {
        if let Instance::Primary(primary) = self {
            primary.listen(window, cx);
        }
    }
}

/// The primary instance's owned listener. Kept alive for the process lifetime
/// by [`Primary::listen`] (which hands it to a dedicated accept thread).
pub struct Primary {
    listener: imp::Listener,
}

impl Primary {
    fn listen(self, window: WindowHandle<Workspace>, cx: &mut App) {
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<()>();
        let listener = self.listener;
        // Blocking accept loop on a dedicated OS thread (never the UI thread);
        // forwards one unit per incoming ping to the foreground task below.
        std::thread::Builder::new()
            .name("futo-single-instance".into())
            .spawn(move || imp::accept_loop(listener, tx))
            .ok();
        // Foreground: raise the app + focus the window on each ping. The
        // futures channel wakes this task cross-thread.
        cx.spawn(async move |cx: &mut AsyncApp| {
            while rx.next().await.is_some() {
                cx.update(|cx| cx.activate(true)).ok();
                window
                    .update(cx, |_, window, _| window.activate_window())
                    .ok();
            }
        })
        .detach();
    }
}

/// Claim single-instance ownership for this launch. Call once at the very top
/// of `main`, before opening a window.
pub fn acquire() -> Instance {
    if std::env::var(MULTI_INSTANCE_ENV).is_ok() {
        return Instance::Disabled;
    }
    acquire_in(&paths::app_data_dir())
}

/// Testable core: rendezvous inside `dir`. Never panics — any error becomes
/// [`Instance::Disabled`] (launch normally).
fn acquire_in(dir: &Path) -> Instance {
    if std::fs::create_dir_all(dir).is_err() {
        return Instance::Disabled;
    }
    if imp::ping(dir) {
        return Instance::Secondary;
    }
    match imp::bind(dir) {
        Ok(listener) => Instance::Primary(Primary { listener }),
        Err(_) => Instance::Disabled,
    }
}

#[cfg(unix)]
mod imp {
    use futures::channel::mpsc::UnboundedSender;
    use std::io::{Read, Write};
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};

    pub type Listener = UnixListener;

    fn socket_path(dir: &Path) -> PathBuf {
        dir.join("single-instance.sock")
    }

    /// Signal an existing primary. Returns true iff a listener answered.
    pub fn ping(dir: &Path) -> bool {
        match UnixStream::connect(socket_path(dir)) {
            Ok(mut stream) => {
                let _ = stream.write_all(b"focus\n");
                true
            }
            Err(_) => false,
        }
    }

    pub fn bind(dir: &Path) -> std::io::Result<Listener> {
        let path = socket_path(dir);
        // A crashed primary leaves a stale socket FILE that would block bind;
        // we only reach here after ping() failed, so it's safe to clear.
        let _ = std::fs::remove_file(&path);
        UnixListener::bind(&path)
    }

    pub fn accept_loop(listener: Listener, tx: UnboundedSender<()>) {
        for stream in listener.incoming() {
            match stream {
                Ok(mut stream) => {
                    let mut buf = [0u8; 8];
                    let _ = stream.read(&mut buf);
                    if tx.unbounded_send(()).is_err() {
                        break; // the app is shutting down
                    }
                }
                Err(_) => break,
            }
        }
    }
}

#[cfg(not(unix))]
mod imp {
    use futures::channel::mpsc::UnboundedSender;
    use std::io::{Read, Write};
    use std::net::{TcpListener, TcpStream};
    use std::path::{Path, PathBuf};

    pub type Listener = TcpListener;

    fn port_file(dir: &Path) -> PathBuf {
        dir.join("single-instance.port")
    }

    pub fn ping(dir: &Path) -> bool {
        let Ok(raw) = std::fs::read_to_string(port_file(dir)) else {
            return false;
        };
        let Ok(port) = raw.trim().parse::<u16>() else {
            return false;
        };
        match TcpStream::connect(("127.0.0.1", port)) {
            Ok(mut stream) => {
                let _ = stream.write_all(b"focus\n");
                true
            }
            Err(_) => false,
        }
    }

    pub fn bind(dir: &Path) -> std::io::Result<Listener> {
        let listener = TcpListener::bind(("127.0.0.1", 0))?;
        let port = listener.local_addr()?.port();
        std::fs::write(port_file(dir), port.to_string())?;
        Ok(listener)
    }

    pub fn accept_loop(listener: Listener, tx: UnboundedSender<()>) {
        for stream in listener.incoming() {
            match stream {
                Ok(mut stream) => {
                    let mut buf = [0u8; 8];
                    let _ = stream.read(&mut buf);
                    if tx.unbounded_send(()).is_err() {
                        break;
                    }
                }
                Err(_) => break,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The env var is process-global; serialize the tests that read it.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn multi_instance_env_disables_guard() {
        let _guard = ENV_LOCK.lock().unwrap();
        std::env::set_var(MULTI_INSTANCE_ENV, "1");
        let outcome = acquire();
        std::env::remove_var(MULTI_INSTANCE_ENV);
        assert!(
            matches!(outcome, Instance::Disabled),
            "FUTO_NOTES_MULTI_INSTANCE must disable the single-instance guard"
        );
    }

    #[test]
    fn first_is_primary_second_is_secondary_then_reclaimable() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();

        // First launch owns the instance.
        let first = acquire_in(dir);
        let Instance::Primary(primary) = first else {
            panic!("first launch should be the primary instance");
        };

        // A concurrent launch sees the primary and is told to exit.
        assert!(
            acquire_in(dir).should_exit(),
            "a second launch must be a secondary that exits"
        );

        // When the primary goes away, ownership is reclaimable (stale
        // socket/port cleared on rebind).
        drop(primary);
        assert!(
            matches!(acquire_in(dir), Instance::Primary(_)),
            "after the primary exits, the next launch reclaims the instance"
        );
    }
}

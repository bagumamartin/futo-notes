//! Background sync plugin.
//!
//! Schedules a low-frequency periodic sync from the host OS:
//!   - iOS: `BGAppRefreshTask`, dispatched opportunistically by the system.
//!   - Android: `WorkManager.PeriodicWorkRequest` at 1-hour intervals.
//!   - Desktop: no-op; the foreground app's poll loop already covers it.
//!
//! Callers register a sync runner via [`init`] and the plugin invokes it
//! whenever the native scheduler fires.

mod commands;
mod error;
mod models;
mod runner;

#[cfg(test)]
mod tests;

#[cfg(any(target_os = "ios", target_os = "android"))]
mod mobile;
#[cfg(not(any(target_os = "ios", target_os = "android")))]
mod desktop;

pub use error::{Error, Result};
pub use models::BackgroundSyncStatus;
pub use runner::{SyncFuture, SyncRunner};

use tauri::{
    plugin::{Builder, TauriPlugin},
    Manager, Runtime,
};

pub struct BgSync<R: Runtime> {
    #[cfg(any(target_os = "ios", target_os = "android"))]
    inner: mobile::BgSyncImpl<R>,
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    inner: desktop::BgSyncImpl<R>,
}

impl<R: Runtime> BgSync<R> {
    pub fn enable(&self) -> Result<()> {
        self.inner.enable()
    }

    pub fn disable(&self) -> Result<()> {
        self.inner.disable()
    }

    pub fn status(&self) -> BackgroundSyncStatus {
        #[cfg(any(target_os = "ios", target_os = "android"))]
        {
            mobile::get_status()
        }
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        {
            BackgroundSyncStatus {
                last_run_at: None,
                last_duration_ms: None,
                last_result: None,
                last_error: None,
                enabled: false,
            }
        }
    }

    pub fn trigger_now(&self) -> Result<()> {
        #[cfg(any(target_os = "ios", target_os = "android"))]
        {
            mobile::trigger_now()
        }
        #[cfg(not(any(target_os = "ios", target_os = "android")))]
        {
            // No-op on desktop — the JS poll loop already covers it.
            Ok(())
        }
    }
}

/// Initialize the plugin with a sync runner.
///
/// The runner is invoked whenever the native scheduler dispatches us. It
/// must return a `Future` that resolves to `Ok(())` on success or
/// `Err(String)` on failure. Failures are logged into the plugin's status
/// state and surfaced via `get_background_sync_status`.
pub fn init<R: Runtime>(runner: SyncRunner<R>) -> TauriPlugin<R> {
    Builder::<R>::new("futo-bg-sync")
        .invoke_handler(tauri::generate_handler![
            commands::enable_background_sync,
            commands::disable_background_sync,
            commands::get_background_sync_status,
            commands::trigger_background_sync,
        ])
        .setup(move |app, _api| {
            let handle = app.clone();
            #[cfg(any(target_os = "ios", target_os = "android"))]
            {
                mobile::install(handle.clone(), runner.clone());
                let bg = BgSync {
                    inner: mobile::BgSyncImpl::new(handle),
                };
                app.manage(bg);
            }
            #[cfg(not(any(target_os = "ios", target_os = "android")))]
            {
                let _ = runner;
                let bg = BgSync {
                    inner: desktop::BgSyncImpl::new(handle),
                };
                app.manage(bg);
            }
            Ok(())
        })
        .build()
}

/// Convenience: extension trait for `AppHandle`.
pub trait BgSyncExt<R: Runtime> {
    fn bg_sync(&self) -> tauri::State<'_, BgSync<R>>;
}

impl<R: Runtime, T: Manager<R>> BgSyncExt<R> for T {
    fn bg_sync(&self) -> tauri::State<'_, BgSync<R>> {
        self.state::<BgSync<R>>()
    }
}

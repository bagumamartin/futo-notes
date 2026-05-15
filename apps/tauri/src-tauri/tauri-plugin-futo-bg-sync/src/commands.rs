use tauri::{command, AppHandle, Runtime, State};

use crate::error::Result;
use crate::models::BackgroundSyncStatus;
use crate::BgSync;

#[command]
pub async fn enable_background_sync<R: Runtime>(
    _app: AppHandle<R>,
    bg: State<'_, BgSync<R>>,
) -> Result<()> {
    bg.enable()
}

#[command]
pub async fn disable_background_sync<R: Runtime>(
    _app: AppHandle<R>,
    bg: State<'_, BgSync<R>>,
) -> Result<()> {
    bg.disable()
}

#[command]
pub async fn get_background_sync_status<R: Runtime>(
    _app: AppHandle<R>,
    bg: State<'_, BgSync<R>>,
) -> Result<BackgroundSyncStatus> {
    Ok(bg.status())
}

/// Force-run a sync via the registered runner. Test / settings affordance —
/// the native scheduler is otherwise responsible for triggering this.
#[command]
pub async fn trigger_background_sync<R: Runtime>(
    _app: AppHandle<R>,
    bg: State<'_, BgSync<R>>,
) -> Result<()> {
    bg.trigger_now()
}

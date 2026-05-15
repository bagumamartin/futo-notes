use tauri::{AppHandle, Runtime};

use crate::error::Result;

pub struct BgSyncImpl<R: Runtime> {
    _app: AppHandle<R>,
}

impl<R: Runtime> BgSyncImpl<R> {
    pub fn new(app: AppHandle<R>) -> Self {
        Self { _app: app }
    }

    pub fn enable(&self) -> Result<()> {
        // Desktop has the foreground app open already; the JS layer's poll
        // loop covers it. No native scheduler.
        Ok(())
    }

    pub fn disable(&self) -> Result<()> {
        Ok(())
    }
}

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use tauri::AppHandle;

pub type SyncFuture = Pin<Box<dyn Future<Output = Result<(), String>> + Send + 'static>>;

pub type SyncRunner<R> =
    Arc<dyn Fn(AppHandle<R>) -> SyncFuture + Send + Sync + 'static>;

use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use tauri::{AppHandle, Manager, Runtime};

use crate::error::Result;
use crate::models::BackgroundSyncStatus;
use crate::runner::SyncRunner;

/// Erased thunk the native side calls. Capturing `AppHandle<R>` would force
/// a generic on the global slot, so we capture it inside the closure
/// instead and expose a non-generic `Fn` to FFI.
type ErasedTrigger = Box<dyn Fn() + Send + Sync + 'static>;

static TRIGGER: OnceLock<ErasedTrigger> = OnceLock::new();
static STATUS: OnceLock<Mutex<BackgroundSyncStatus>> = OnceLock::new();

fn status() -> &'static Mutex<BackgroundSyncStatus> {
    STATUS.get_or_init(|| {
        Mutex::new(BackgroundSyncStatus {
            last_run_at: None,
            last_duration_ms: None,
            last_result: None,
            last_error: None,
            enabled: false,
        })
    })
}

pub fn install<R: Runtime>(app: AppHandle<R>, runner: SyncRunner<R>) {
    let trigger: ErasedTrigger = Box::new(move || {
        let app = app.clone();
        let runner = runner.clone();
        tauri::async_runtime::spawn(async move {
            let started = Instant::now();
            let now_ms = current_ms();
            let result = runner(app).await;
            let dur = started.elapsed().as_millis().min(u64::MAX as u128) as u64;
            let mut s = status().lock().unwrap();
            s.last_run_at = Some(now_ms);
            s.last_duration_ms = Some(dur);
            match result {
                Ok(()) => {
                    s.last_result = Some("ok".to_string());
                    s.last_error = None;
                }
                Err(e) => {
                    s.last_result = Some("error".to_string());
                    s.last_error = Some(e);
                }
            }
        });
    });
    let _ = TRIGGER.set(trigger);
}

fn current_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

pub fn trigger_now() -> Result<()> {
    if let Some(t) = TRIGGER.get() {
        t();
        Ok(())
    } else {
        Err(crate::error::Error::NoRunner)
    }
}

pub fn get_status() -> BackgroundSyncStatus {
    status().lock().unwrap().clone()
}

pub fn set_enabled(enabled: bool) {
    status().lock().unwrap().enabled = enabled;
}

// ── FFI entry points the native (Swift / Kotlin) sides call ───────────

/// Called by the iOS BGAppRefreshTask handler. Runs synchronously from the
/// caller's perspective — the actual sync future is spawned on Tauri's
/// async runtime, so this returns immediately. iOS gives BGAppRefreshTask
/// ~30 s; the bg-task handler should `task.setTaskCompleted(success:)`
/// after a short wait or on completion notification.
#[no_mangle]
pub extern "C" fn futo_bg_sync_trigger() {
    if let Some(t) = TRIGGER.get() {
        t();
    } else {
        log::warn!("futo_bg_sync_trigger called but no runner installed");
    }
}

/// JNI entry point for Android's WorkManager `SyncWorker.nativeTrigger`.
/// Mangled symbol matches `com.futo.notes.bgsync.SyncWorker#nativeTrigger`.
#[cfg(target_os = "android")]
#[no_mangle]
pub extern "system" fn Java_com_futo_notes_bgsync_SyncWorker_nativeTrigger(
    _env: jni::JNIEnv,
    _class: jni::objects::JClass,
) {
    futo_bg_sync_trigger();
}

pub struct BgSyncImpl<R: Runtime> {
    app: AppHandle<R>,
}

impl<R: Runtime> BgSyncImpl<R> {
    pub fn new(app: AppHandle<R>) -> Self {
        Self { app }
    }

    pub fn enable(&self) -> Result<()> {
        set_enabled(true);
        #[cfg(target_os = "ios")]
        unsafe {
            ios_bg_sync_enable();
        }
        #[cfg(target_os = "android")]
        {
            // Lazily fetch the JVM via tauri's android runtime accessor.
            let app = self.app.clone();
            android_call(app, "enable")?;
        }
        let _ = &self.app;
        Ok(())
    }

    pub fn disable(&self) -> Result<()> {
        set_enabled(false);
        #[cfg(target_os = "ios")]
        unsafe {
            ios_bg_sync_disable();
        }
        #[cfg(target_os = "android")]
        {
            let app = self.app.clone();
            android_call(app, "disable")?;
        }
        let _ = &self.app;
        Ok(())
    }
}

#[cfg(target_os = "ios")]
extern "C" {
    fn ios_bg_sync_enable();
    fn ios_bg_sync_disable();
}

#[cfg(target_os = "android")]
fn android_call<R: Runtime>(app: AppHandle<R>, action: &'static str) -> Result<()> {
    use jni::objects::{JObject, JValue};
    use jni::JavaVM;

    // SAFETY: ndk-context is initialized by Tauri before plugin setup runs.
    let ctx = ndk_context::android_context();
    let vm = unsafe { JavaVM::from_raw(ctx.vm().cast()) }
        .map_err(|e| crate::error::Error::Other(format!("JavaVM::from_raw: {e}")))?;
    let mut env = vm
        .attach_current_thread()
        .map_err(|e| crate::error::Error::Other(format!("attach_current_thread: {e}")))?;
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
    let action_jstr = env
        .new_string(action)
        .map_err(|e| crate::error::Error::Other(format!("new_string: {e}")))?;
    env.call_static_method(
        "com/futo/notes/bgsync/BackgroundSyncPlugin",
        "nativeControl",
        "(Landroid/content/Context;Ljava/lang/String;)V",
        &[JValue::Object(&activity), JValue::Object(&action_jstr)],
    )
    .map_err(|e| crate::error::Error::Other(format!("call_static_method: {e}")))?;
    let _ = app;
    Ok(())
}

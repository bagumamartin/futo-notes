//! Crash pipeline (docs/spec/app.md "Feedback & crash reporting").
//!
//! A `std::panic` hook serializes a `CrashReport`-shaped JSON (schema-matched
//! to `src/lib/crashHandler.ts` + `apps/tauri/src-tauri/src/panic_reporter.rs`,
//! so any shell can read another's logs) into `<vault>/.crashlogs/`. The next
//! launch scans that folder in the background (never gating render) and — per
//! the Settings toggle — either sends silently ("Always send") or shows the
//! crash dialog. Send POSTs a batch (`/api/crashes`, per-report `/api/crash`
//! fallback) to the collector and deletes the accepted files; dismiss just
//! deletes them (matches `crashReporter.ts::discardAllPendingReports`).
//!
//! Endpoint selection is ported from `crashReporter.ts`: debug builds target
//! the local collector on `127.0.0.1:5100`, release the hosted collector.

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};
use std::time::Duration;

/// Resolved once at panic-hook install (before first render). The hook must
/// not touch any app entity — it may run mid-unwind.
static CRASHLOG_DIR: OnceLock<PathBuf> = OnceLock::new();
/// Populated after `.app-state.json` loads; read best-effort from the hook.
static DEVICE_ID: RwLock<Option<String>> = RwLock::new(None);

const SEND_TIMEOUT: Duration = Duration::from_secs(15);

// ── Report schema (matches crashHandler.ts `CrashReport`) ────────────────

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CrashReport {
    pub error: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stack: Option<String>,
    pub app_version: String,
    pub platform: String,
    pub device_info: String,
    pub timestamp: String,
    #[serde(rename = "type")]
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// GPUI-specific: the persisted device identity (`.app-state.json`). Extra
    /// fields round-trip; the JS reader ignores unknown keys.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device_id: Option<String>,
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

/// One scanned-but-unsent crash: its on-disk path + parsed report.
#[derive(Debug, Clone)]
pub struct PendingCrash {
    pub path: PathBuf,
    pub report: CrashReport,
}

// ── Panic hook ───────────────────────────────────────────────────────────

/// Install the panic hook. Idempotent (the dir is captured once). Call FIRST
/// in `main`, before the window opens.
pub fn install_panic_hook(crashlog_dir: PathBuf) {
    if CRASHLOG_DIR.set(crashlog_dir).is_err() {
        return;
    }
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        write_panic_report(info);
        prev(info);
    }));
}

/// Thread the persisted `deviceId` into future crash reports. Called once when
/// `.app-state.json` finishes loading.
pub fn set_device_id(id: String) {
    if let Ok(mut guard) = DEVICE_ID.write() {
        *guard = Some(id);
    }
}

fn current_device_id() -> Option<String> {
    DEVICE_ID.try_read().ok().and_then(|g| g.clone())
}

fn write_panic_report(info: &std::panic::PanicHookInfo<'_>) {
    let Some(dir) = CRASHLOG_DIR.get() else {
        return;
    };
    let _ = std::fs::create_dir_all(dir);

    let msg = panic_message(info);
    let location = info
        .location()
        .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
        .unwrap_or_else(|| "unknown".to_string());
    let backtrace = std::backtrace::Backtrace::force_capture().to_string();
    let millis = unix_millis();
    let device_id = current_device_id();

    let report = build_report(&msg, &location, backtrace, millis, device_id.clone());
    let short = device_id
        .as_deref()
        .map(|d| &d[..d.len().min(8)])
        .unwrap_or("nodevice");
    let filename = format!("crash-{millis}-{short}-gpui.json");
    let _ = std::fs::write(
        dir.join(filename),
        serde_json::to_string(&report).unwrap_or_default(),
    );
}

fn panic_message(info: &std::panic::PanicHookInfo<'_>) -> String {
    if let Some(s) = info.payload().downcast_ref::<&'static str>() {
        (*s).to_string()
    } else if let Some(s) = info.payload().downcast_ref::<String>() {
        s.clone()
    } else {
        "panic with non-string payload".to_string()
    }
}

/// Build a schema-compatible report. Separated from the hook for testing.
pub fn build_report(
    msg: &str,
    location: &str,
    backtrace: String,
    millis: u128,
    device_id: Option<String>,
) -> CrashReport {
    CrashReport {
        error: format!("GPUI panic at {location}: {msg}"),
        stack: Some(backtrace),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        platform: "desktop-gpui".to_string(),
        device_info: format!("{} {}", std::env::consts::OS, std::env::consts::ARCH),
        timestamp: iso8601_utc(millis),
        kind: "rust_panic".to_string(),
        route: Some("/".to_string()),
        session_id: device_id.clone(),
        device_id,
        extra: Map::new(),
    }
}

// ── Scan / delete ────────────────────────────────────────────────────────

/// The captured crashlog dir, if the hook is installed.
pub fn crashlog_dir() -> Option<PathBuf> {
    CRASHLOG_DIR.get().cloned()
}

/// List and parse the pending crash reports in `dir` (any `*.json`). Corrupt
/// files are skipped (never block the pipeline). Matches
/// `crashHandler.ts::listPendingCrashLogs` (`.json` filter).
pub fn scan_pending_in(dir: &Path) -> Vec<PendingCrash> {
    let mut pending = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else {
        return pending;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(report) = serde_json::from_str::<CrashReport>(&raw) {
                pending.push(PendingCrash { path, report });
            }
        }
    }
    pending
}

/// Delete every pending report file (the "Don't Send" path).
pub fn discard(pending: &[PendingCrash]) {
    for p in pending {
        let _ = std::fs::remove_file(&p.path);
    }
}

// ── Collector send (blocking; call on a background thread) ────────────────

fn batch_url() -> &'static str {
    if cfg!(debug_assertions) {
        "http://127.0.0.1:5100/api/crashes"
    } else {
        "https://notes-crashlog.futo.org/api/crashes"
    }
}

fn single_url() -> &'static str {
    if cfg!(debug_assertions) {
        "http://127.0.0.1:5100/api/crash"
    } else {
        "https://notes-crashlog.futo.org/api/crash"
    }
}

fn report_body(report: &CrashReport, user_description: Option<&str>) -> Value {
    let mut v = serde_json::to_value(report).unwrap_or_else(|_| Value::Object(Map::new()));
    if let (Some(desc), Value::Object(map)) = (user_description, &mut v) {
        if !desc.is_empty() {
            map.insert("user_description".to_string(), Value::String(desc.to_string()));
        }
    }
    v
}

/// Send all pending reports and delete the accepted files. Mirrors
/// `crashReporter.ts::sendAllPendingReports`: one batch POST, then per-report
/// fallback. Returns Ok(number sent) or Err(last error). Blocking — run on a
/// background thread (`reqwest::blocking` spins its own internal runtime, so no
/// tokio reactor need be in scope).
pub fn send_and_clear(
    pending: Vec<PendingCrash>,
    user_description: Option<String>,
) -> Result<usize, String> {
    if pending.is_empty() {
        return Ok(0);
    }
    let client = reqwest::blocking::Client::builder()
        .timeout(SEND_TIMEOUT)
        .build()
        .map_err(|e| format!("client: {e}"))?;
    let desc = user_description.as_deref();

    // Batch first.
    let bodies: Vec<Value> = pending.iter().map(|p| report_body(&p.report, desc)).collect();
    let batch = serde_json::json!({ "crashes": bodies });
    match client.post(batch_url()).json(&batch).send() {
        Ok(res) if res.status().is_success() => {
            discard(&pending);
            return Ok(pending.len());
        }
        _ => {}
    }

    // Fallback: per report.
    let mut sent = 0usize;
    let mut last_err = String::new();
    for p in &pending {
        let body = report_body(&p.report, desc);
        match client.post(single_url()).json(&body).send() {
            Ok(res) if res.status().is_success() => {
                let _ = std::fs::remove_file(&p.path);
                sent += 1;
            }
            Ok(res) => last_err = format!("HTTP {}", res.status()),
            Err(e) => last_err = format!("network: {e}"),
        }
    }
    if sent == pending.len() {
        Ok(sent)
    } else {
        Err(if last_err.is_empty() {
            format!("sent {sent}/{}", pending.len())
        } else {
            last_err
        })
    }
}

// ── Dependency-free UTC timestamp ──────────────────────────────────────────

fn unix_millis() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Format unix-epoch millis as an ISO-8601 UTC string (`YYYY-MM-DDTHH:MM:SS.sssZ`),
/// matching JS `Date.toISOString()`. Dependency-free (no `time`/`chrono`); uses
/// Howard Hinnant's civil-from-days algorithm.
fn iso8601_utc(millis: u128) -> String {
    let total_secs = (millis / 1000) as i64;
    let ms = (millis % 1000) as u32;
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let (h, m, s) = (secs_of_day / 3600, (secs_of_day % 3600) / 60, secs_of_day % 60);

    // civil_from_days (days since 1970-01-01).
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097; // [0, 146096]
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let year = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11]
    let day = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let month = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    let year = year + if month <= 2 { 1 } else { 0 };

    format!("{year:04}-{month:02}-{day:02}T{h:02}:{m:02}:{s:02}.{ms:03}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_matches_crash_report_schema() {
        let r = build_report(
            "kaboom",
            "src/foo.rs:1:2",
            "backtrace text".into(),
            1_700_000_000_000,
            Some("deadbeefdeadbeef".into()),
        );
        assert!(r.error.contains("src/foo.rs:1:2"));
        assert!(r.error.contains("kaboom"));
        assert_eq!(r.kind, "rust_panic");
        assert_eq!(r.platform, "desktop-gpui");
        assert_eq!(r.stack.as_deref(), Some("backtrace text"));
        assert!(!r.app_version.is_empty());
        assert!(!r.device_info.is_empty());

        // Serializes with the JS field names (snake_case + renamed `type`).
        let v = serde_json::to_value(&r).unwrap();
        for key in ["error", "stack", "app_version", "platform", "device_info", "timestamp", "type"] {
            assert!(v.get(key).is_some(), "missing {key}");
        }
        assert_eq!(v["type"], "rust_panic");
    }

    #[test]
    fn iso8601_matches_known_epoch() {
        // 1700000000000 ms == 2023-11-14T22:13:20.000Z
        assert_eq!(iso8601_utc(1_700_000_000_000), "2023-11-14T22:13:20.000Z");
        assert_eq!(iso8601_utc(0), "1970-01-01T00:00:00.000Z");
        // Millisecond field is zero-padded.
        assert_eq!(iso8601_utc(5), "1970-01-01T00:00:00.005Z");
    }

    #[test]
    fn scan_reads_json_skips_junk_and_corrupt() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let good = build_report("x", "l", "bt".into(), 1, None);
        std::fs::write(dir.join("crash-1-a-gpui.json"), serde_json::to_string(&good).unwrap()).unwrap();
        std::fs::write(dir.join("notes.txt"), "not a crash").unwrap();
        std::fs::write(dir.join("corrupt.json"), "{ this is not json").unwrap();

        let pending = scan_pending_in(dir);
        assert_eq!(pending.len(), 1, "only the valid .json is picked up");
        assert!(pending[0].report.error.contains("x"));
    }

    #[test]
    fn discard_removes_all_files() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        let r = build_report("x", "l", "bt".into(), 1, None);
        std::fs::write(dir.join("crash-1-a-gpui.json"), serde_json::to_string(&r).unwrap()).unwrap();
        let pending = scan_pending_in(dir);
        assert_eq!(pending.len(), 1);
        discard(&pending);
        assert!(scan_pending_in(dir).is_empty());
    }

    #[test]
    fn body_includes_user_description_when_present() {
        let r = build_report("x", "l", "bt".into(), 1, None);
        let with = report_body(&r, Some("was editing a note"));
        assert_eq!(with["user_description"], "was editing a note");
        let without = report_body(&r, None);
        assert!(without.get("user_description").is_none());
        let empty = report_body(&r, Some(""));
        assert!(empty.get("user_description").is_none(), "empty desc omitted");
    }

    #[test]
    fn cross_shell_report_is_readable() {
        // A report written by the Tauri/JS shell (session_id, route, no
        // device_id) parses without loss.
        let tmp = tempfile::tempdir().unwrap();
        let raw = r#"{
            "error": "boom",
            "stack": "at foo",
            "app_version": "1.2.3",
            "platform": "tauri-rust",
            "device_info": "macos aarch64",
            "timestamp": "2026-01-01T00:00:00.000Z",
            "type": "rust_panic",
            "route": "/",
            "session_id": "abc"
        }"#;
        std::fs::write(tmp.path().join("crash-1-a.json"), raw).unwrap();
        let pending = scan_pending_in(tmp.path());
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].report.platform, "tauri-rust");
        assert_eq!(pending[0].report.session_id.as_deref(), Some("abc"));
        assert!(pending[0].report.device_id.is_none());
    }
}

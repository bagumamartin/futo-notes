use crate::error::Error;
use crate::models::BackgroundSyncStatus;

#[test]
fn error_serializes_to_human_string() {
    let e = Error::NoRunner;
    let s = serde_json::to_string(&e).expect("serialize");
    assert_eq!(s, "\"background sync runner is not registered\"");
}

#[test]
fn status_round_trips_camel_case() {
    let s = BackgroundSyncStatus {
        last_run_at: Some(1_700_000_000_000),
        last_duration_ms: Some(1234),
        last_result: Some("ok".to_string()),
        last_error: None,
        enabled: true,
    };
    let json = serde_json::to_string(&s).unwrap();
    assert!(json.contains("\"lastRunAt\":1700000000000"));
    assert!(json.contains("\"lastDurationMs\":1234"));
    assert!(json.contains("\"lastResult\":\"ok\""));
    assert!(json.contains("\"lastError\":null"));
    assert!(json.contains("\"enabled\":true"));
}

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackgroundSyncStatus {
    pub last_run_at: Option<i64>,
    pub last_duration_ms: Option<u64>,
    pub last_result: Option<String>,
    pub last_error: Option<String>,
    pub enabled: bool,
}

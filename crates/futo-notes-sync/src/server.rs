use std::time::Duration;

use futo_notes_core::e2ee::KeyMaterial;
use reqwest::{Method, StatusCode};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const PROBE_TIMEOUT: Duration = Duration::from_secs(5);
const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);
const TRANSFER_FLOOR_BYTES_PER_SEC: u64 = 128 * 1024;
const MAX_TRANSFER_BYTES: u64 = 100 * 1024 * 1024;

fn transfer_timeout(payload_bytes: u64) -> Duration {
    REQUEST_TIMEOUT + Duration::from_secs(payload_bytes / TRANSFER_FLOOR_BYTES_PER_SEC)
}

// Downloads scale by a server-reported size, which is untrusted; cap it so a
// corrupt or hostile size cannot stretch the deadline. Uploads scale by the
// real payload length and stay uncapped.
fn download_timeout(expected_bytes: u64) -> Duration {
    transfer_timeout(expected_bytes.min(MAX_TRANSFER_BYTES))
}

#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub(crate) struct HttpError {
    pub status: Option<u16>,
    pub message: String,
}

impl HttpError {
    pub fn is(&self, status: u16) -> bool {
        self.status == Some(status)
    }
}

#[derive(Clone)]
pub(crate) struct Http {
    base: String,
    token: Option<String>,
    request_client: reqwest::Client,
    event_client: reqwest::Client,
}

#[derive(Deserialize)]
struct ErrorBody {
    error: Option<String>,
}

fn number<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Value {
        Number(u64),
        String(String),
    }
    match Value::deserialize(deserializer)? {
        Value::Number(n) => Ok(n),
        Value::String(s) => s.parse().map_err(serde::de::Error::custom),
    }
}

// Advisory only (timeout scaling); an unparseable value must degrade to None
// rather than abort deserialization of a whole objects list.
fn optional_number<'de, D>(deserializer: D) -> Result<Option<u64>, D::Error>
where
    D: Deserializer<'de>,
{
    Ok(
        Option::<serde_json::Value>::deserialize(deserializer)?.and_then(|value| match value {
            serde_json::Value::Number(number) => number.as_u64(),
            serde_json::Value::String(string) => string.parse().ok(),
            _ => None,
        }),
    )
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Object {
    pub id: String,
    #[serde(deserialize_with = "number")]
    pub version: u64,
    #[serde(deserialize_with = "number")]
    pub change_seq: u64,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub blob_key: Option<String>,
    #[serde(default, deserialize_with = "optional_number")]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub updated_at: String,
}

#[derive(Debug, Clone, Deserialize)]
pub(crate) struct Collection {
    pub id: String,
    pub created_at: String,
}

#[derive(Debug, Clone)]
pub(crate) struct Write {
    pub object: Object,
    pub collection_version: u64,
}

#[derive(Debug, Clone)]
pub(crate) struct CreateWrite {
    pub write: Write,
    pub replayed: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Conflict {
    #[serde(deserialize_with = "number")]
    pub current_version: u64,
    #[serde(default)]
    pub current_blob_key: Option<String>,
}

pub(crate) enum Mutation {
    Written(Write),
    Conflict(Conflict),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BatchBlobStatus {
    Ok,
    Missing,
    Omitted,
}

#[derive(Debug, Clone)]
pub(crate) struct BatchBlobEntry {
    pub key: String,
    pub status: BatchBlobStatus,
    pub bytes: Vec<u8>,
}

pub(crate) enum BatchWriteOperation {
    Create { object_id: String },
    Update { object_id: String, version: u64 },
}

pub(crate) struct BatchWriteEntry {
    pub operation: BatchWriteOperation,
    pub ciphertext: Vec<u8>,
}

#[derive(Debug)]
pub(crate) enum BatchMutation {
    Created(Write),
    Replayed(Write),
    Updated(Write),
    Conflict(Conflict),
    NotFound,
    TooLarge,
    Error(String),
}

fn parse_batch_frames(body: &[u8]) -> Result<Vec<BatchBlobEntry>, String> {
    let mut entries = Vec::new();
    let mut offset = 0;
    while offset < body.len() {
        let Some(key_length_end) = offset.checked_add(2).filter(|end| *end <= body.len()) else {
            return Err(format!("truncated frame header at offset {offset}"));
        };
        let key_len = u16::from_be_bytes([body[offset], body[offset + 1]]) as usize;
        offset = key_length_end;
        let Some(frame_header_end) = offset
            .checked_add(key_len)
            .and_then(|end| end.checked_add(5))
            .filter(|end| *end <= body.len())
        else {
            return Err(format!("truncated frame at offset {offset}"));
        };
        let key = std::str::from_utf8(&body[offset..offset + key_len])
            .map_err(|_| format!("non-UTF-8 key at offset {offset}"))?
            .to_owned();
        offset += key_len;
        let status = match body[offset] {
            0 => BatchBlobStatus::Ok,
            1 => BatchBlobStatus::Missing,
            2 => BatchBlobStatus::Omitted,
            other => return Err(format!("unknown frame status {other} for key {key}")),
        };
        offset += 1;
        let blob_len = u32::from_be_bytes([
            body[offset],
            body[offset + 1],
            body[offset + 2],
            body[offset + 3],
        ]) as usize;
        offset += 4;
        let Some(blob_end) = offset
            .checked_add(blob_len)
            .filter(|end| *end <= body.len())
        else {
            return Err(format!("blob for key {key} runs past end of body"));
        };
        debug_assert_eq!(frame_header_end, offset);
        let bytes = body[offset..blob_end].to_vec();
        offset = blob_end;
        entries.push(BatchBlobEntry { key, status, bytes });
    }
    Ok(entries)
}

fn encode_batch_write_frames(entries: &[BatchWriteEntry]) -> Result<Vec<u8>, HttpError> {
    let mut body = Vec::new();
    for entry in entries {
        let (operation, object_id, version) = match &entry.operation {
            BatchWriteOperation::Create { object_id } => (0, object_id.as_str(), 0),
            BatchWriteOperation::Update { object_id, version } => {
                if *version == 0 {
                    return Err(HttpError {
                        status: None,
                        message: "batch update version must be at least 1".into(),
                    });
                }
                (1, object_id.as_str(), *version)
            }
        };
        let object_id_len = u16::try_from(object_id.len()).map_err(|_| HttpError {
            status: None,
            message: "batch object id exceeds u16 framing".into(),
        })?;
        let ciphertext_len = u32::try_from(entry.ciphertext.len()).map_err(|_| HttpError {
            status: None,
            message: "batch ciphertext exceeds u32 framing".into(),
        })?;
        if ciphertext_len == 0 {
            return Err(HttpError {
                status: None,
                message: "batch ciphertext must not be empty".into(),
            });
        }
        let version = u32::try_from(version).map_err(|_| HttpError {
            status: None,
            message: "batch update version exceeds u32 framing".into(),
        })?;

        body.push(operation);
        body.extend_from_slice(&object_id_len.to_be_bytes());
        body.extend_from_slice(object_id.as_bytes());
        body.extend_from_slice(&version.to_be_bytes());
        body.extend_from_slice(&ciphertext_len.to_be_bytes());
        body.extend_from_slice(&entry.ciphertext);
    }
    Ok(body)
}

#[derive(Deserialize)]
struct WriteBody {
    object: Object,
    #[serde(rename = "collectionVersion", deserialize_with = "number")]
    collection_version: u64,
    #[serde(default)]
    replayed: bool,
}

impl From<WriteBody> for Write {
    fn from(body: WriteBody) -> Self {
        Self {
            object: body.object,
            collection_version: body.collection_version,
        }
    }
}

#[derive(Deserialize)]
struct BatchWriteBody {
    results: Vec<BatchWriteResultBody>,
}

#[derive(Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
enum BatchWriteResultBody {
    Created {
        object: Object,
        #[serde(rename = "collectionVersion", deserialize_with = "number")]
        collection_version: u64,
    },
    Replayed {
        object: Object,
        #[serde(rename = "collectionVersion", deserialize_with = "number")]
        collection_version: u64,
    },
    Updated {
        object: Object,
        #[serde(rename = "collectionVersion", deserialize_with = "number")]
        collection_version: u64,
    },
    Conflict {
        #[serde(rename = "currentVersion", deserialize_with = "number")]
        current_version: u64,
        #[serde(rename = "currentBlobKey", default)]
        current_blob_key: Option<String>,
    },
    NotFound,
    TooLarge,
    Error {
        error: String,
    },
}

impl From<BatchWriteResultBody> for BatchMutation {
    fn from(result: BatchWriteResultBody) -> Self {
        match result {
            BatchWriteResultBody::Created {
                object,
                collection_version,
            } => Self::Created(Write {
                object,
                collection_version,
            }),
            BatchWriteResultBody::Replayed {
                object,
                collection_version,
            } => Self::Replayed(Write {
                object,
                collection_version,
            }),
            BatchWriteResultBody::Updated {
                object,
                collection_version,
            } => Self::Updated(Write {
                object,
                collection_version,
            }),
            BatchWriteResultBody::Conflict {
                current_version,
                current_blob_key,
            } => Self::Conflict(Conflict {
                current_version,
                current_blob_key,
            }),
            BatchWriteResultBody::NotFound => Self::NotFound,
            BatchWriteResultBody::TooLarge => Self::TooLarge,
            BatchWriteResultBody::Error { error } => Self::Error(error),
        }
    }
}

fn parse_batch_write_results(
    body: &[u8],
    entries: &[BatchWriteEntry],
) -> Result<Vec<BatchMutation>, HttpError> {
    let parsed = serde_json::from_slice::<BatchWriteBody>(body).map_err(|error| HttpError {
        status: None,
        message: error.to_string(),
    })?;
    if parsed.results.len() != entries.len() {
        return Err(HttpError {
            status: None,
            message: format!(
                "batch upload: expected {} results, got {}",
                entries.len(),
                parsed.results.len()
            ),
        });
    }
    parsed
        .results
        .into_iter()
        .zip(entries)
        .enumerate()
        .map(|(index, (result, entry))| {
            validate_batch_write_result(index, &result, entry)?;
            Ok(result.into())
        })
        .collect()
}

fn validate_batch_write_result(
    index: usize,
    result: &BatchWriteResultBody,
    entry: &BatchWriteEntry,
) -> Result<(), HttpError> {
    let invalid = |message: String| HttpError {
        status: None,
        message: format!("batch upload result {index}: {message}"),
    };
    match (&entry.operation, result) {
        (
            BatchWriteOperation::Create { object_id },
            BatchWriteResultBody::Created { object, .. }
            | BatchWriteResultBody::Replayed { object, .. },
        )
        | (
            BatchWriteOperation::Update { object_id, .. },
            BatchWriteResultBody::Updated { object, .. },
        ) => {
            if object.id != *object_id {
                return Err(invalid(format!(
                    "expected object {object_id}, got {}",
                    object.id
                )));
            }
        }
        (
            BatchWriteOperation::Create { .. },
            BatchWriteResultBody::TooLarge | BatchWriteResultBody::Error { .. },
        )
        | (
            BatchWriteOperation::Update { .. },
            BatchWriteResultBody::Conflict { .. }
            | BatchWriteResultBody::NotFound
            | BatchWriteResultBody::TooLarge
            | BatchWriteResultBody::Error { .. },
        ) => {}
        (BatchWriteOperation::Create { .. }, _) => {
            return Err(invalid("status is incompatible with create".into()));
        }
        (BatchWriteOperation::Update { .. }, _) => {
            return Err(invalid("status is incompatible with update".into()));
        }
    }
    Ok(())
}

impl Http {
    pub fn new(base: &str) -> Result<Self, HttpError> {
        let base = base.trim().trim_end_matches('/');
        let url = url::Url::parse(base).map_err(|e| HttpError {
            status: None,
            message: format!("invalid server URL: {e}"),
        })?;
        if !matches!(url.scheme(), "http" | "https") {
            return Err(HttpError {
                status: None,
                message: "server URL must use http or https".into(),
            });
        }
        let request_client = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(REQUEST_TIMEOUT)
            .build()
            .map_err(|e| HttpError {
                status: None,
                message: e.to_string(),
            })?;
        let event_client = reqwest::Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .build()
            .map_err(|e| HttpError {
                status: None,
                message: e.to_string(),
            })?;
        Ok(Self {
            base: base.to_owned(),
            token: None,
            request_client,
            event_client,
        })
    }

    pub fn token(mut self, token: impl Into<String>) -> Self {
        self.token = Some(token.into());
        self
    }

    fn request(&self, method: Method, path: &str) -> reqwest::RequestBuilder {
        self.authorize(
            self.request_client
                .request(method, format!("{}{}", self.base, path)),
        )
    }

    fn authorize(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match &self.token {
            Some(token) => request.bearer_auth(token),
            None => request,
        }
    }

    async fn response_error(response: reqwest::Response) -> HttpError {
        let status = response.status().as_u16();
        let text = tokio::time::timeout(REQUEST_TIMEOUT, response.text())
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_default();
        let message = serde_json::from_str::<ErrorBody>(&text)
            .ok()
            .and_then(|body| body.error)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("HTTP {status}"));
        HttpError {
            status: Some(status),
            message,
        }
    }

    async fn json<T: DeserializeOwned>(request: reqwest::RequestBuilder) -> Result<T, HttpError> {
        let response = request.send().await.map_err(|e| HttpError {
            status: e.status().map(|s| s.as_u16()),
            message: e.to_string(),
        })?;
        if !response.status().is_success() {
            return Err(Self::response_error(response).await);
        }
        response.json().await.map_err(|e| HttpError {
            status: None,
            message: e.to_string(),
        })
    }

    pub async fn auth_mode(&self) -> Result<String, HttpError> {
        #[derive(Deserialize)]
        struct Body {
            auth_mode: String,
        }
        Ok(
            Self::json::<Body>(self.request(Method::GET, "/").timeout(PROBE_TIMEOUT))
                .await?
                .auth_mode,
        )
    }

    pub async fn login(&self, mode: &str, password: &str) -> Result<(String, String), HttpError> {
        #[derive(Deserialize)]
        struct User {
            id: String,
        }
        #[derive(Deserialize)]
        struct Body {
            user: User,
            token: String,
        }
        let request = if mode == "dev" {
            self.request(Method::POST, "/api/auth/dev/login")
                .json(&serde_json::json!({"email":"local@futo-notes.local","name":"FUTO Notes"}))
        } else {
            self.request(Method::POST, "/api/auth/password/login")
                .json(&serde_json::json!({"password":password}))
        };
        let body = Self::json::<Body>(request).await?;
        Ok((body.user.id, body.token))
    }

    pub async fn collections(&self) -> Result<Vec<Collection>, HttpError> {
        #[derive(Deserialize)]
        struct Body {
            collections: Vec<Collection>,
        }
        Ok(
            Self::json::<Body>(self.request(Method::GET, "/api/collections"))
                .await?
                .collections,
        )
    }

    pub async fn create_collection(&self) -> Result<String, HttpError> {
        #[derive(Deserialize)]
        struct Collection {
            id: String,
        }
        #[derive(Deserialize)]
        struct Body {
            collection: Collection,
        }
        Ok(
            Self::json::<Body>(self.request(Method::POST, "/api/collections"))
                .await?
                .collection
                .id,
        )
    }

    pub async fn key(&self, collection: &str) -> Result<Option<KeyMaterial>, HttpError> {
        #[derive(Deserialize)]
        struct Body {
            key: Option<KeyMaterial>,
        }
        Ok(Self::json::<Body>(
            self.request(Method::GET, &format!("/api/collections/{collection}/key")),
        )
        .await?
        .key)
    }

    pub async fn put_key(
        &self,
        collection: &str,
        key: &KeyMaterial,
    ) -> Result<KeyMaterial, HttpError> {
        #[derive(Deserialize)]
        struct Body {
            key: KeyMaterial,
        }
        Ok(Self::json::<Body>(
            self.request(Method::PUT, &format!("/api/collections/{collection}/key"))
                .json(key),
        )
        .await?
        .key)
    }

    pub async fn objects(&self, collection: &str, since: u64) -> Result<Vec<Object>, HttpError> {
        #[derive(Deserialize)]
        struct Body {
            objects: Vec<Object>,
        }
        Ok(Self::json::<Body>(self.request(
            Method::GET,
            &format!("/api/collections/{collection}/objects?sinceVersion={since}"),
        ))
        .await?
        .objects)
    }

    pub async fn object(&self, collection: &str, object: &str) -> Result<Object, HttpError> {
        #[derive(Deserialize)]
        struct Body {
            object: Object,
        }
        Ok(Self::json::<Body>(self.request(
            Method::GET,
            &format!("/api/collections/{collection}/objects/{object}"),
        ))
        .await?
        .object)
    }

    pub async fn blob(&self, key: &str, expected_bytes: u64) -> Result<Vec<u8>, HttpError> {
        let response = self
            .request(Method::GET, &format!("/api/blobs/{key}"))
            .timeout(download_timeout(expected_bytes))
            .send()
            .await
            .map_err(|e| HttpError {
                status: e.status().map(|s| s.as_u16()),
                message: e.to_string(),
            })?;
        if !response.status().is_success() {
            return Err(Self::response_error(response).await);
        }
        response
            .bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| HttpError {
                status: None,
                message: e.to_string(),
            })
    }

    pub async fn blobs_batch(
        &self,
        keys: &[String],
        expected_bytes: u64,
    ) -> Result<Vec<BatchBlobEntry>, HttpError> {
        let response = self
            .request(Method::POST, "/api/blobs/batch")
            .timeout(transfer_timeout(expected_bytes))
            .json(&serde_json::json!({ "keys": keys }))
            .send()
            .await
            .map_err(|error| HttpError {
                status: error.status().map(|status| status.as_u16()),
                message: error.to_string(),
            })?;
        if !response.status().is_success() {
            return Err(Self::response_error(response).await);
        }
        let body = response.bytes().await.map_err(|error| HttpError {
            status: None,
            message: error.to_string(),
        })?;
        let entries = parse_batch_frames(&body).map_err(|message| HttpError {
            status: None,
            message: format!("batch frames: {message}"),
        })?;
        if entries.len() != keys.len() {
            return Err(HttpError {
                status: None,
                message: format!(
                    "batch frames: expected {} entries, got {}",
                    keys.len(),
                    entries.len()
                ),
            });
        }
        Ok(entries)
    }

    async fn mutation(request: reqwest::RequestBuilder) -> Result<Mutation, HttpError> {
        let response = request.send().await.map_err(|e| HttpError {
            status: e.status().map(|s| s.as_u16()),
            message: e.to_string(),
        })?;
        if response.status() == StatusCode::CONFLICT {
            return response
                .json::<Conflict>()
                .await
                .map(Mutation::Conflict)
                .map_err(|e| HttpError {
                    status: Some(409),
                    message: e.to_string(),
                });
        }
        if !response.status().is_success() {
            return Err(Self::response_error(response).await);
        }
        response
            .json::<WriteBody>()
            .await
            .map(|body| Mutation::Written(body.into()))
            .map_err(|e| HttpError {
                status: None,
                message: e.to_string(),
            })
    }

    pub async fn create_object(
        &self,
        collection: &str,
        object_id: &str,
        ciphertext: Vec<u8>,
    ) -> Result<CreateWrite, HttpError> {
        let timeout = transfer_timeout(ciphertext.len() as u64);
        let response = self
            .request(
                Method::POST,
                &format!("/api/collections/{collection}/blob-objects"),
            )
            .header("content-type", "application/octet-stream")
            .header("idempotency-key", object_id)
            .timeout(timeout)
            .body(ciphertext)
            .send()
            .await
            .map_err(|error| HttpError {
                status: error.status().map(|status| status.as_u16()),
                message: error.to_string(),
            })?;
        if !response.status().is_success() {
            return Err(Self::response_error(response).await);
        }
        let body = response
            .json::<WriteBody>()
            .await
            .map_err(|error| HttpError {
                status: None,
                message: error.to_string(),
            })?;
        let replayed = body.replayed;
        Ok(CreateWrite {
            write: body.into(),
            replayed,
        })
    }

    pub async fn update_object(
        &self,
        collection: &str,
        object: &str,
        version: u64,
        ciphertext: Vec<u8>,
    ) -> Result<Mutation, HttpError> {
        let timeout = transfer_timeout(ciphertext.len() as u64);
        Self::mutation(
            self.request(
                Method::PUT,
                &format!("/api/collections/{collection}/blob-objects/{object}?version={version}"),
            )
            .header("content-type", "application/octet-stream")
            .timeout(timeout)
            .body(ciphertext),
        )
        .await
    }

    pub async fn write_objects_batch(
        &self,
        collection: &str,
        entries: &[BatchWriteEntry],
    ) -> Result<Vec<BatchMutation>, HttpError> {
        let body = encode_batch_write_frames(entries)?;
        let response = self
            .request(
                Method::POST,
                &format!("/api/collections/{collection}/blob-objects/batch"),
            )
            .header("content-type", "application/octet-stream")
            .timeout(transfer_timeout(body.len() as u64))
            .body(body)
            .send()
            .await
            .map_err(|error| HttpError {
                status: error.status().map(|status| status.as_u16()),
                message: error.to_string(),
            })?;
        if !response.status().is_success() {
            return Err(Self::response_error(response).await);
        }
        let body = response.bytes().await.map_err(|error| HttpError {
            status: None,
            message: error.to_string(),
        })?;
        parse_batch_write_results(&body, entries)
    }

    pub async fn delete_object(
        &self,
        collection: &str,
        object: &str,
        version: u64,
    ) -> Result<Mutation, HttpError> {
        Self::mutation(self.request(
            Method::DELETE,
            &format!("/api/collections/{collection}/objects/{object}?version={version}"),
        ))
        .await
    }

    pub async fn events(&self) -> Result<reqwest::Response, HttpError> {
        let request = self.authorize(
            self.event_client
                .get(format!("{}/api/sync/events", self.base))
                .header("accept", "text/event-stream"),
        );
        let response = tokio::time::timeout(REQUEST_TIMEOUT, request.send())
            .await
            .map_err(|_| HttpError {
                status: None,
                message: "event stream response timed out".into(),
            })?
            .map_err(|e| HttpError {
                status: e.status().map(|s| s.as_u16()),
                message: e.to_string(),
            })?;
        if !response.status().is_success() {
            return Err(Self::response_error(response).await);
        }
        Ok(response)
    }
}

pub(crate) fn timestamp_ms(value: &str) -> i64 {
    time::OffsetDateTime::parse(value, &time::format_description::well_known::Rfc3339)
        .map(|t| t.unix_timestamp_nanos() / 1_000_000)
        .unwrap_or(0) as i64
}

// Test-only stalled-HTTP fixture, shared with the sync flow tests that need a
// server which accepts a request and then never (or only on release) responds.
#[cfg(test)]
pub(crate) mod stalled_http {
    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
    use std::thread::JoinHandle;
    use std::time::{Duration, Instant};

    const EVENT_STREAM_HEADERS: &[u8] =
        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n";
    const SUCCESS_HEADERS: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\
Content-Length: 64\r\nConnection: close\r\n\r\n";
    const ERROR_HEADERS: &[u8] = b"HTTP/1.1 500 Internal Server Error\r\n\
Content-Type: application/json\r\nConnection: close\r\n\r\n";
    const READY_EVENT: &[u8] = b"event: ready\ndata:\n\n";
    const WAKE_REQUEST: &[u8] = b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n";

    #[derive(Clone, Copy)]
    pub(crate) enum StallPoint {
        ResponseHeaders,
        SuccessfulResponseBody,
        EventStreamBody,
        ErrorBody,
    }

    impl StallPoint {
        fn headers(self) -> Option<&'static [u8]> {
            match self {
                Self::ResponseHeaders => None,
                Self::SuccessfulResponseBody => Some(SUCCESS_HEADERS),
                Self::EventStreamBody => Some(EVENT_STREAM_HEADERS),
                Self::ErrorBody => Some(ERROR_HEADERS),
            }
        }

        fn body_after_release(self) -> Option<&'static [u8]> {
            match self {
                Self::EventStreamBody => Some(READY_EVENT),
                Self::ResponseHeaders | Self::SuccessfulResponseBody | Self::ErrorBody => None,
            }
        }
    }

    pub(crate) struct HangingServer {
        pub(crate) base_url: String,
        wake_address: SocketAddr,
        request_received: Receiver<()>,
        release: Option<Sender<()>>,
        handle: Option<JoinHandle<()>>,
    }

    impl HangingServer {
        pub(crate) fn new(stall_point: StallPoint) -> Self {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let wake_address = listener.local_addr().unwrap();
            let base_url = format!("http://{wake_address}");
            let (request_received_tx, request_received) = mpsc::channel();
            let (release, release_rx) = mpsc::channel();
            let handle = std::thread::spawn(move || {
                serve_until_released(listener, stall_point, request_received_tx, release_rx)
            });
            Self {
                base_url,
                wake_address,
                request_received,
                release: Some(release),
                handle: Some(handle),
            }
        }

        pub(crate) async fn wait_for_request(&self) {
            let deadline = Instant::now() + Duration::from_secs(2);
            loop {
                match self.request_received.try_recv() {
                    Ok(()) => return,
                    Err(TryRecvError::Empty) if Instant::now() < deadline => {
                        tokio::task::yield_now().await;
                        std::thread::yield_now();
                    }
                    Err(TryRecvError::Empty) => panic!("test server did not receive a request"),
                    Err(TryRecvError::Disconnected) => {
                        panic!("test server stopped before receiving a request")
                    }
                }
            }
        }

        pub(crate) fn release(&mut self) {
            self.release.take();
        }
    }

    fn serve_until_released(
        listener: TcpListener,
        stall_point: StallPoint,
        request_received: Sender<()>,
        release: Receiver<()>,
    ) {
        let (mut stream, _) = listener.accept().unwrap();
        read_request_headers(&mut stream);
        write_response_part(&mut stream, stall_point.headers()).unwrap();
        request_received.send(()).unwrap();

        let _ = release.recv();
        let _ = write_response_part(&mut stream, stall_point.body_after_release());
    }

    fn write_response_part(stream: &mut TcpStream, bytes: Option<&[u8]>) -> std::io::Result<()> {
        let Some(bytes) = bytes else {
            return Ok(());
        };
        stream.write_all(bytes)?;
        stream.flush()
    }

    fn wake_listener(address: SocketAddr) -> Option<TcpStream> {
        let mut stream = TcpStream::connect(address).ok()?;
        stream.write_all(WAKE_REQUEST).ok()?;
        stream.flush().ok()?;
        Some(stream)
    }

    impl Drop for HangingServer {
        fn drop(&mut self) {
            self.release();
            let _wake_connection = wake_listener(self.wake_address);
            if let Some(handle) = self.handle.take() {
                let _ = handle.join();
            }
        }
    }

    fn read_request_headers(stream: &mut TcpStream) {
        let mut request = Vec::new();
        let mut chunk = [0; 1024];
        while !request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
            let read = stream.read(&mut chunk).unwrap();
            assert!(read > 0, "request ended before its headers");
            request.extend_from_slice(&chunk[..read]);
        }
    }

    // Yields until the spawned request task observes its (paused-clock) timeout
    // firing and runs to completion; there is no event to await, only progress.
    pub(crate) async fn allow_timeout_task_to_finish<T>(task: &tokio::task::JoinHandle<T>) {
        for _ in 0..10 {
            if task.is_finished() {
                return;
            }
            tokio::task::yield_now().await;
        }
    }

    // Yields long enough for reqwest's connection task to send the request and
    // park in a pending read, so a later clock advance hits the armed timeout.
    pub(crate) async fn allow_network_task_to_settle() {
        for _ in 0..100 {
            tokio::task::yield_now().await;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::stalled_http::*;
    use super::*;
    use wiremock::matchers::{body_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn batch_blob_frame(key: &str, status: u8, blob: &[u8]) -> Vec<u8> {
        let mut frame = Vec::new();
        frame.extend_from_slice(&(key.len() as u16).to_be_bytes());
        frame.extend_from_slice(key.as_bytes());
        frame.push(status);
        frame.extend_from_slice(&(blob.len() as u32).to_be_bytes());
        frame.extend_from_slice(blob);
        frame
    }

    fn batch_http(server: &MockServer) -> Http {
        Http::new(&server.uri()).unwrap().token("test-token")
    }

    #[test]
    fn timestamp_matches_javascript_date_milliseconds() {
        assert_eq!(timestamp_ms("2026-06-05T12:34:56.789Z"), 1_780_662_896_789);
        assert_eq!(timestamp_ms("not a timestamp"), 0);
    }

    #[test]
    fn numeric_wire_fields_accept_numbers_and_decimal_strings() {
        for version in [serde_json::json!(7), serde_json::json!("7")] {
            let value = serde_json::json!({
                "id": "o1",
                "version": version,
                "change_seq": "9",
                "size_bytes": "12"
            });
            let object: Object = serde_json::from_value(value).unwrap();
            assert_eq!(object.version, 7);
            assert_eq!(object.change_seq, 9);
            assert_eq!(object.size_bytes, Some(12));
        }
        let object: Object = serde_json::from_value(serde_json::json!({
            "id": "o1", "version": 1, "change_seq": 2, "size_bytes": "12"
        }))
        .unwrap();
        assert_eq!(object.size_bytes, Some(12));
        assert!(serde_json::from_value::<Object>(serde_json::json!({
            "id":"o1", "version":"nope", "change_seq":1
        }))
        .is_err());
    }

    #[test]
    fn transfer_timeout_scales_with_expected_bytes() {
        assert_eq!(transfer_timeout(0), REQUEST_TIMEOUT);
        assert_eq!(transfer_timeout(32 * 1024 * 1024), Duration::from_secs(286));
        assert_eq!(
            transfer_timeout(100 * 1024 * 1024),
            Duration::from_secs(830)
        );
    }

    #[test]
    fn download_timeout_caps_untrusted_expected_size() {
        assert_eq!(download_timeout(u64::MAX), Duration::from_secs(830));
    }

    #[test]
    fn upload_timeout_scales_past_the_download_cap() {
        assert_eq!(
            transfer_timeout(200 * 1024 * 1024),
            Duration::from_secs(1630)
        );
    }

    #[test]
    fn unparseable_size_bytes_degrades_to_none() {
        for size in [
            serde_json::json!(1.5),
            serde_json::json!(-1),
            serde_json::json!("nope"),
            serde_json::json!(null),
            serde_json::json!({}),
        ] {
            let object: Object = serde_json::from_value(serde_json::json!({
                "id": "o1",
                "version": 1,
                "change_seq": 1,
                "size_bytes": size
            }))
            .unwrap();
            assert_eq!(object.size_bytes, None);
        }
    }

    #[test]
    fn base_url_is_trimmed_and_requires_http() {
        assert_eq!(
            Http::new("  http://example.test///  ").unwrap().base,
            "http://example.test"
        );
        assert!(Http::new("ftp://example.test").is_err());
        assert!(Http::new("example.test").is_err());
    }

    #[test]
    fn delete_response_can_omit_blob_key_and_updated_at() {
        let body: WriteBody = serde_json::from_value(serde_json::json!({
            "object": {
                "id":"o1",
                "version":"2",
                "change_seq":"8",
                "deleted":true
            },
            "collectionVersion":"8"
        }))
        .unwrap();
        assert!(body.object.deleted);
        assert!(body.object.blob_key.is_none());
        assert_eq!(body.object.updated_at, "");
        assert_eq!(body.collection_version, 8);
    }

    #[test]
    fn dropping_before_a_request_wakes_the_server_listener() {
        let server = HangingServer::new(StallPoint::ResponseHeaders);
        let (dropped_tx, dropped_rx) = mpsc::channel();
        let drop_task = std::thread::spawn(move || {
            drop(server);
            dropped_tx.send(()).unwrap();
        });

        dropped_rx
            .recv_timeout(Duration::from_secs(2))
            .expect("server drop remained blocked in accept");
        drop_task.join().unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn ordinary_requests_have_a_total_timeout() {
        let server = HangingServer::new(StallPoint::ResponseHeaders);
        let http = Http::new(&server.base_url).unwrap().token("token");
        let request = tokio::spawn(async move { http.collections().await });
        server.wait_for_request().await;

        tokio::time::advance(REQUEST_TIMEOUT + Duration::from_millis(1)).await;
        allow_timeout_task_to_finish(&request).await;

        assert!(
            request.is_finished(),
            "ordinary request remained pending past the shared timeout"
        );
        assert!(request.await.unwrap().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn ordinary_response_bodies_have_a_total_timeout() {
        let server = HangingServer::new(StallPoint::SuccessfulResponseBody);
        let http = Http::new(&server.base_url).unwrap().token("token");
        let request = tokio::spawn(async move { http.collections().await });
        server.wait_for_request().await;
        allow_network_task_to_settle().await;

        tokio::time::advance(REQUEST_TIMEOUT + Duration::from_millis(1)).await;
        allow_timeout_task_to_finish(&request).await;

        assert!(
            request.is_finished(),
            "ordinary request remained pending while reading its response body"
        );
        assert!(request.await.unwrap().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn auth_mode_uses_the_short_probe_timeout() {
        let server = HangingServer::new(StallPoint::ResponseHeaders);
        let http = Http::new(&server.base_url).unwrap();
        let request = tokio::spawn(async move { http.auth_mode().await });
        server.wait_for_request().await;

        tokio::time::advance(PROBE_TIMEOUT + Duration::from_millis(1)).await;
        allow_timeout_task_to_finish(&request).await;

        assert!(
            request.is_finished(),
            "auth-mode probe remained pending past its shorter timeout"
        );
        assert!(request.await.unwrap().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn blob_download_without_known_size_uses_the_base_request_timeout() {
        let server = HangingServer::new(StallPoint::ResponseHeaders);
        let http = Http::new(&server.base_url).unwrap().token("token");
        let request = tokio::spawn(async move { http.blob("blob-key", 0).await });
        server.wait_for_request().await;

        tokio::time::advance(REQUEST_TIMEOUT + Duration::from_millis(1)).await;
        allow_timeout_task_to_finish(&request).await;

        assert!(
            request.is_finished(),
            "blob download remained pending past the shared timeout"
        );
        assert!(request.await.unwrap().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn blob_download_timeout_scales_with_expected_size() {
        let server = HangingServer::new(StallPoint::ResponseHeaders);
        let http = Http::new(&server.base_url).unwrap().token("token");
        let request = tokio::spawn(async move { http.blob("blob-key", 128 * 1024).await });
        server.wait_for_request().await;
        allow_network_task_to_settle().await;

        tokio::time::advance(REQUEST_TIMEOUT + Duration::from_millis(1)).await;
        allow_timeout_task_to_finish(&request).await;
        assert!(
            !request.is_finished(),
            "blob download ignored its expected-size timeout"
        );

        tokio::time::advance(Duration::from_secs(1)).await;
        allow_timeout_task_to_finish(&request).await;
        assert!(request.is_finished(), "blob download had no finite timeout");
        assert!(request.await.unwrap().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn blob_upload_timeout_scales_with_payload_size() {
        let server = HangingServer::new(StallPoint::ResponseHeaders);
        let http = Http::new(&server.base_url).unwrap().token("token");
        let request =
            tokio::spawn(
                async move {
                    http.create_object("collection", "mutation", vec![0; 128 * 1024])
                        .await
                },
            );
        server.wait_for_request().await;
        allow_network_task_to_settle().await;

        tokio::time::advance(REQUEST_TIMEOUT + Duration::from_millis(1)).await;
        allow_timeout_task_to_finish(&request).await;
        assert!(
            !request.is_finished(),
            "blob upload ignored its payload-scaled timeout"
        );

        tokio::time::advance(Duration::from_secs(1)).await;
        allow_timeout_task_to_finish(&request).await;
        assert!(request.is_finished(), "blob upload had no finite timeout");
        assert!(request.await.unwrap().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn event_stream_has_no_total_request_timeout() {
        let mut server = HangingServer::new(StallPoint::EventStreamBody);
        let http = Http::new(&server.base_url).unwrap().token("token");
        let response = tokio::spawn(async move { http.events().await });
        server.wait_for_request().await;
        let mut response = response.await.unwrap().unwrap();

        tokio::time::advance(REQUEST_TIMEOUT + Duration::from_millis(1)).await;
        server.release();

        let chunk = response.chunk().await.unwrap().unwrap();
        assert_eq!(chunk, "event: ready\ndata:\n\n");
    }

    #[tokio::test(start_paused = true)]
    async fn event_stream_response_headers_have_a_timeout() {
        let server = HangingServer::new(StallPoint::ResponseHeaders);
        let http = Http::new(&server.base_url).unwrap().token("token");
        let request = tokio::spawn(async move { http.events().await });
        server.wait_for_request().await;
        allow_network_task_to_settle().await;

        tokio::time::advance(REQUEST_TIMEOUT + Duration::from_millis(1)).await;
        allow_timeout_task_to_finish(&request).await;

        assert!(
            request.is_finished(),
            "event stream remained pending while waiting for response headers"
        );
        assert!(request.await.unwrap().is_err());
    }

    #[tokio::test(start_paused = true)]
    async fn event_stream_error_body_has_a_timeout() {
        let server = HangingServer::new(StallPoint::ErrorBody);
        let http = Http::new(&server.base_url).unwrap().token("token");
        let request = tokio::spawn(async move { http.events().await });
        server.wait_for_request().await;
        allow_network_task_to_settle().await;

        tokio::time::advance(REQUEST_TIMEOUT + Duration::from_millis(1)).await;
        allow_timeout_task_to_finish(&request).await;

        assert!(
            request.is_finished(),
            "event stream remained pending while reading an error response body"
        );
        let error = request.await.unwrap().unwrap_err();
        assert_eq!(error.status, Some(500));

    }

    #[test]
    fn batch_blob_frames_decode_all_statuses_and_reject_malformed_bodies() {
        let mut body = batch_blob_frame("key-1", 0, b"abc");
        body.extend(batch_blob_frame("key-2", 1, b""));
        body.extend(batch_blob_frame("key-3", 2, b""));
        let entries = parse_batch_frames(&body).unwrap();
        assert_eq!(entries.len(), 3);
        assert_eq!(entries[0].key, "key-1");
        assert_eq!(entries[0].status, BatchBlobStatus::Ok);
        assert_eq!(entries[0].bytes, b"abc");
        assert_eq!(entries[1].status, BatchBlobStatus::Missing);
        assert_eq!(entries[2].status, BatchBlobStatus::Omitted);

        let mut truncated_blob = batch_blob_frame("key", 0, b"abc");
        truncated_blob.pop();
        assert!(parse_batch_frames(&truncated_blob).is_err());
        assert!(parse_batch_frames(&[0]).is_err());
        assert!(parse_batch_frames(&batch_blob_frame("key", 9, b"")).is_err());
        let invalid_utf8 = [0, 1, 0xff, 1, 0, 0, 0, 0];
        assert!(parse_batch_frames(&invalid_utf8).is_err());
    }

    #[test]
    fn upload_batch_frames_encode_the_frozen_wire_contract() {
        let create_id = "01890000-0000-7000-8000-00000000a001";
        let entries = vec![
            BatchWriteEntry {
                operation: BatchWriteOperation::Create {
                    object_id: create_id.into(),
                },
                ciphertext: vec![0xaa, 0xbb],
            },
            BatchWriteEntry {
                operation: BatchWriteOperation::Update {
                    object_id: "oid".into(),
                    version: 7,
                },
                ciphertext: vec![0xcc],
            },
        ];
        let mut expected = vec![0, 0, 36];
        expected.extend_from_slice(create_id.as_bytes());
        expected.extend_from_slice(&[0, 0, 0, 0, 0, 0, 0, 2, 0xaa, 0xbb]);
        expected.extend_from_slice(&[1, 0, 3, b'o', b'i', b'd', 0, 0, 0, 7, 0, 0, 0, 1, 0xcc]);
        assert_eq!(encode_batch_write_frames(&entries).unwrap(), expected);
    }

    #[tokio::test]
    async fn batch_blob_request_uses_json_and_preserves_server_order() {
        let server = MockServer::start().await;
        let mut response = batch_blob_frame("key-1", 0, b"one");
        response.extend(batch_blob_frame("key-2", 1, b""));
        Mock::given(method("POST"))
            .and(path("/api/blobs/batch"))
            .and(header("authorization", "Bearer test-token"))
            .and(body_json(serde_json::json!({"keys":["key-1","key-2"]})))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(response))
            .mount(&server)
            .await;

        let result = batch_http(&server)
            .blobs_batch(&["key-1".into(), "key-2".into()], 3)
            .await
            .unwrap();
        assert_eq!(result[0].key, "key-1");
        assert_eq!(result[1].status, BatchBlobStatus::Missing);
    }

    #[tokio::test]
    async fn batch_endpoint_404s_are_preserved_for_transfer_fallback() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .respond_with(ResponseTemplate::new(404))
            .mount(&server)
            .await;
        let http = batch_http(&server);
        assert!(http
            .blobs_batch(&["key".into()], 0)
            .await
            .unwrap_err()
            .is(404));
        assert!(http
            .write_objects_batch(
                "collection",
                &[BatchWriteEntry {
                    operation: BatchWriteOperation::Create {
                        object_id: "01890000-0000-7000-8000-00000000a002".into(),
                    },
                    ciphertext: vec![1],
                }],
            )
            .await
            .unwrap_err()
            .is(404));
    }

    #[tokio::test]
    async fn classic_create_sends_the_batch_identity_and_accepts_legacy_responses() {
        let server = MockServer::start().await;
        let object_id = "01890000-0000-7000-8000-00000000a003";
        Mock::given(method("POST"))
            .and(path("/api/collections/collection/blob-objects"))
            .and(header("idempotency-key", object_id))
            .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
                "object": {
                    "id": "legacy-server-id",
                    "version": 1,
                    "change_seq": 2,
                    "blob_key": "legacy-blob"
                },
                "collectionVersion": 2
            })))
            .expect(1)
            .mount(&server)
            .await;

        let result = batch_http(&server)
            .create_object("collection", object_id, vec![1, 2, 3])
            .await
            .unwrap();

        assert!(!result.replayed);
        assert_eq!(result.write.object.id, "legacy-server-id");
    }

    #[test]
    fn upload_batch_results_map_every_entry_status() {
        let body = serde_json::to_vec(&serde_json::json!({
            "results": [
                {"status":"created","object":{"id":"o1","version":1,"change_seq":2,"blob_key":"b1"},"collectionVersion":2},
                {"status":"replayed","object":{"id":"o-replay","version":1,"change_seq":2,"blob_key":"b-replay"},"collectionVersion":2},
                {"status":"updated","object":{"id":"o2","version":"3","change_seq":"4","blob_key":"b2"},"collectionVersion":"4"},
                {"status":"conflict","currentVersion":5,"currentBlobKey":"b3"},
                {"status":"not_found"},
                {"status":"too_large"},
                {"status":"error","error":"database unavailable"}
            ]
        }))
        .unwrap();
        let entries = [
            BatchWriteEntry {
                operation: BatchWriteOperation::Create {
                    object_id: "o1".into(),
                },
                ciphertext: vec![1],
            },
            BatchWriteEntry {
                operation: BatchWriteOperation::Create {
                    object_id: "o-replay".into(),
                },
                ciphertext: vec![1],
            },
            BatchWriteEntry {
                operation: BatchWriteOperation::Update {
                    object_id: "o2".into(),
                    version: 3,
                },
                ciphertext: vec![1],
            },
            BatchWriteEntry {
                operation: BatchWriteOperation::Update {
                    object_id: "o3".into(),
                    version: 3,
                },
                ciphertext: vec![1],
            },
            BatchWriteEntry {
                operation: BatchWriteOperation::Update {
                    object_id: "o4".into(),
                    version: 3,
                },
                ciphertext: vec![1],
            },
            BatchWriteEntry {
                operation: BatchWriteOperation::Update {
                    object_id: "o5".into(),
                    version: 3,
                },
                ciphertext: vec![1],
            },
            BatchWriteEntry {
                operation: BatchWriteOperation::Update {
                    object_id: "o6".into(),
                    version: 3,
                },
                ciphertext: vec![1],
            },
        ];
        let results = parse_batch_write_results(&body, &entries).unwrap();

        assert!(matches!(
            &results[0],
            BatchMutation::Created(write)
                if write.object.id == "o1" && write.collection_version == 2
        ));
        assert!(matches!(
            &results[1],
            BatchMutation::Replayed(write) if write.object.id == "o-replay"
        ));
        assert!(matches!(
            &results[2],
            BatchMutation::Updated(write)
                if write.object.id == "o2" && write.collection_version == 4
        ));
        assert!(
            matches!(&results[3], BatchMutation::Conflict(conflict) if conflict.current_version == 5)
        );
        assert!(matches!(results[4], BatchMutation::NotFound));
        assert!(matches!(results[5], BatchMutation::TooLarge));
        assert!(
            matches!(&results[6], BatchMutation::Error(error) if error == "database unavailable")
        );
        assert!(parse_batch_write_results(&body, &entries[..6]).is_err());
    }

    #[test]
    fn upload_batch_results_reject_wrong_ids_and_incompatible_statuses() {
        let create = BatchWriteEntry {
            operation: BatchWriteOperation::Create {
                object_id: "expected".into(),
            },
            ciphertext: vec![1],
        };
        let wrong_id = serde_json::to_vec(&serde_json::json!({
            "results": [{
                "status":"created",
                "object":{"id":"other","version":1,"change_seq":1,"blob_key":"b1"},
                "collectionVersion":1
            }]
        }))
        .unwrap();
        assert!(parse_batch_write_results(&wrong_id, std::slice::from_ref(&create)).is_err());

        let update = BatchWriteEntry {
            operation: BatchWriteOperation::Update {
                object_id: "expected".into(),
                version: 2,
            },
            ciphertext: vec![1],
        };
        let replayed = serde_json::to_vec(&serde_json::json!({
            "results": [{
                "status":"replayed",
                "object":{"id":"expected","version":1,"change_seq":1,"blob_key":"b1"},
                "collectionVersion":1
            }]
        }))
        .unwrap();
        assert!(parse_batch_write_results(&replayed, &[update]).is_err());
    }
}

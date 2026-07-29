use serde::Deserialize;

use super::{number, Conflict, HttpError, Object, Write};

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

pub(super) fn encode_batch_write_frames(entries: &[BatchWriteEntry]) -> Result<Vec<u8>, HttpError> {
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

pub(super) fn parse_batch_write_results(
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

#[cfg(test)]
mod tests {
    use super::*;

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

    fn all_statuses_body() -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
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
        .unwrap()
    }

    fn all_statuses_entries() -> Vec<BatchWriteEntry> {
        vec![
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
        ]
    }

    #[test]
    fn results_map_every_entry_status() {
        let body = all_statuses_body();
        let entries = all_statuses_entries();
        let results = parse_batch_write_results(&body, &entries).unwrap();

        assert!(matches!(
            &results[0],
            BatchMutation::Created(write)
                if write.object.id == "o1"
                    && write.collection_version == 2
        ));
        assert!(matches!(
            &results[1],
            BatchMutation::Replayed(write)
                if write.object.id == "o-replay"
        ));
        assert!(matches!(
            &results[2],
            BatchMutation::Updated(write)
                if write.object.id == "o2"
                    && write.collection_version == 4
        ));
        assert!(matches!(
            &results[3],
            BatchMutation::Conflict(conflict)
                if conflict.current_version == 5
        ));
        assert!(matches!(results[4], BatchMutation::NotFound));
        assert!(matches!(results[5], BatchMutation::TooLarge));
        assert!(matches!(
            &results[6],
            BatchMutation::Error(error)
                if error == "database unavailable"
        ));
        assert!(parse_batch_write_results(&body, &entries[..entries.len() - 1]).is_err());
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
                "object":{
                    "id":"other",
                    "version":1,
                    "change_seq":1,
                    "blob_key":"b1"
                },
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
                "object":{
                    "id":"expected",
                    "version":1,
                    "change_seq":1,
                    "blob_key":"b1"
                },
                "collectionVersion":1
            }]
        }))
        .unwrap();
        assert!(parse_batch_write_results(&replayed, &[update]).is_err());
    }
}

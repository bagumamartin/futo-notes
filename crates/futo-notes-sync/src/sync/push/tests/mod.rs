use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futo_notes_core::hash::hash_sha256;
use wiremock::matchers::{header, method, path, query_param};
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::*;

struct TempRoot(PathBuf);

impl TempRoot {
    fn new() -> Self {
        static COUNTER: AtomicU32 = AtomicU32::new(0);
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let root = std::env::temp_dir().join(format!(
            "futo-sync-push-test-{}-{n}",
            futo_notes_core::files::now_ms()
        ));
        std::fs::create_dir_all(&root).unwrap();
        Self(root)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn no_progress(_: SyncProgress) {}

fn no_pre_write(_: &str) {}

fn connected() -> ConnectedState {
    ConnectedState {
        base_url: "http://127.0.0.1:1".into(),
        token: "token".into(),
        user_id: "user".into(),
        collection_id: "collection".into(),
        vault_key: [5; 32],
        object_map: HashMap::new(),
        pending_creates: HashMap::new(),
        max_version: 0,
        pull_cursor: 0,
        oversize_skip: HashMap::new(),
    }
}

fn batch_object_ids(body: &[u8]) -> Vec<String> {
    let mut offset = 0;
    let mut ids = Vec::new();
    while offset < body.len() {
        offset += 1;
        let object_id_len = u16::from_be_bytes([body[offset], body[offset + 1]]) as usize;
        offset += 2;
        ids.push(String::from_utf8(body[offset..offset + object_id_len].to_vec()).unwrap());
        offset += object_id_len + 4;
        let ciphertext_len = u32::from_be_bytes([
            body[offset],
            body[offset + 1],
            body[offset + 2],
            body[offset + 3],
        ]) as usize;
        offset += 4 + ciphertext_len;
    }
    ids
}

fn batch_write_response(request: &Request) -> ResponseTemplate {
    let object_ids = batch_object_ids(&request.body);
    let count = object_ids.len();
    let version_base = if count == 100 { 0 } else { 100 };
    let results = object_ids
        .into_iter()
        .enumerate()
        .map(|(index, object_id)| {
            let version = version_base + index + 1;
            serde_json::json!({
                "status": "created",
                "object": {
                    "id": object_id,
                    "version": 1,
                    "change_seq": version,
                    "blob_key": format!("blob-{version}"),
                    "updated_at": "2026-07-29T12:00:00Z"
                },
                "collectionVersion": version
            })
        })
        .collect::<Vec<_>>();
    let response =
        ResponseTemplate::new(200).set_body_json(serde_json::json!({"results": results}));
    if count == 2 {
        response.set_delay(Duration::from_secs(5))
    } else {
        response
    }
}

fn two_entry_batch_write_response(request: &Request) -> ResponseTemplate {
    let results = batch_object_ids(&request.body)
        .into_iter()
        .enumerate()
        .map(|(index, object_id)| {
            let version = index + 1;
            serde_json::json!({
                "status": "created",
                "object": {
                    "id": object_id,
                    "version": 1,
                    "change_seq": version,
                    "blob_key": format!("blob-{version}"),
                    "updated_at": "2026-07-29T12:00:00Z"
                },
                "collectionVersion": version
            })
        })
        .collect::<Vec<_>>();
    ResponseTemplate::new(200).set_body_json(serde_json::json!({"results": results}))
}

fn mutation_server() -> (String, Arc<AtomicUsize>, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let address = listener.local_addr().unwrap();
    let mutations = Arc::new(AtomicUsize::new(0));
    let observed = Arc::clone(&mutations);
    let handle = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(1);
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let mut request = [0; 4096];
                    let read = stream.read(&mut request).unwrap_or(0);
                    if request[..read].starts_with(b"DELETE ") {
                        observed.fetch_add(1, Ordering::Relaxed);
                    }
                    let body = r#"{"error":"injected"}"#;
                    write!(
                            stream,
                            "HTTP/1.1 500 Internal Server Error\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                        .unwrap();
                    return;
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("mutation server failed: {error}"),
            }
        }
    });
    (format!("http://{address}"), mutations, handle)
}

mod batching;
mod create_identity;
mod pending_restart;
mod replay_successor;
mod safety;
mod tombstone_recovery;

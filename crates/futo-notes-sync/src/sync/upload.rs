use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tokio::task::{Id, JoinSet};

use crate::checkpoint::{ObjectState, PendingCreate};
use crate::server::{BatchMutation, BatchWriteEntry, BatchWriteOperation, Http};

use super::chunking::{MAX_BATCH_ENTRIES, TARGET_CHUNK_BYTES};
use super::transfer_retry::{batch_error_action, BatchErrorAction};
use super::vault::LocalFile;

const BATCH_CONCURRENCY: usize = 4;

#[derive(Clone)]
pub(super) enum UploadTarget {
    Create(PendingCreate),
    Update(ObjectState),
}

#[derive(Clone)]
pub(super) struct UploadCandidate {
    pub(super) file: LocalFile,
    pub(super) target: UploadTarget,
    pub(super) content: String,
    pub(super) hash: String,
    pub(super) ciphertext: Vec<u8>,
    pub(super) local_was_rename: bool,
}

pub(super) enum UploadDispatch {
    Batch(UploadCandidate, BatchMutation),
    Classic(UploadCandidate),
}

enum BatchOutcome {
    Mutations(Vec<BatchMutation>),
    Classic,
}

pub(super) struct UploadDispatcher {
    http: Http,
    collection: String,
    current: Vec<UploadCandidate>,
    current_bytes: u64,
    tasks: JoinSet<BatchOutcome>,
    spawned: HashMap<Id, Arc<Vec<UploadCandidate>>>,
    batch_unsupported: Arc<AtomicBool>,
}

impl UploadDispatcher {
    pub(super) fn new(http: &Http, collection: &str) -> Self {
        Self {
            http: http.clone(),
            collection: collection.to_owned(),
            current: Vec::new(),
            current_bytes: 0,
            tasks: JoinSet::new(),
            spawned: HashMap::new(),
            batch_unsupported: Arc::new(AtomicBool::new(false)),
        }
    }

    pub(super) fn is_at_capacity(&self) -> bool {
        self.tasks.len() >= BATCH_CONCURRENCY
    }

    pub(super) fn will_dispatch(&self, candidate: &UploadCandidate) -> bool {
        let size = candidate.ciphertext.len() as u64;
        size >= TARGET_CHUNK_BYTES
            || (!self.current.is_empty()
                && (self.current_bytes + size > TARGET_CHUNK_BYTES
                    || self.current.len() >= MAX_BATCH_ENTRIES))
    }

    pub(super) fn has_buffered(&self) -> bool {
        !self.current.is_empty()
    }

    pub(super) fn discard_buffered(&mut self) {
        self.current.clear();
        self.current_bytes = 0;
    }

    pub(super) async fn push(&mut self, candidate: UploadCandidate) -> Vec<UploadDispatch> {
        let size = candidate.ciphertext.len() as u64;
        let mut ready = Vec::new();
        if size >= TARGET_CHUNK_BYTES {
            ready.extend(self.flush().await);
            ready.push(UploadDispatch::Classic(candidate));
            return ready;
        }
        if !self.current.is_empty()
            && (self.current_bytes + size > TARGET_CHUNK_BYTES
                || self.current.len() >= MAX_BATCH_ENTRIES)
        {
            ready.extend(self.flush().await);
        }
        self.current_bytes += size;
        self.current.push(candidate);
        ready
    }

    pub(super) async fn flush(&mut self) -> Vec<UploadDispatch> {
        self.current_bytes = 0;
        match self.current.len() {
            0 => Vec::new(),
            1 => vec![UploadDispatch::Classic(
                self.current.pop().expect("length checked"),
            )],
            _ if self.batch_unsupported.load(Ordering::Relaxed) => self
                .current
                .drain(..)
                .map(UploadDispatch::Classic)
                .collect(),
            _ => {
                let ready = if self.is_at_capacity() {
                    self.next_completed().await.unwrap_or_default()
                } else {
                    Vec::new()
                };
                let candidates = Arc::new(std::mem::take(&mut self.current));
                let task_candidates = candidates.clone();
                let task_http = self.http.clone();
                let task_collection = self.collection.clone();
                let unsupported = self.batch_unsupported.clone();
                let handle = self.tasks.spawn(async move {
                    run_batch(task_http, task_collection, task_candidates, unsupported).await
                });
                self.spawned.insert(handle.id(), candidates);
                ready
            }
        }
    }

    pub(super) async fn next_completed(&mut self) -> Option<Vec<UploadDispatch>> {
        let joined = self.tasks.join_next_with_id().await?;
        Some(match joined {
            Ok((id, outcome)) => {
                let candidates = take_candidates(self.spawned.remove(&id).unwrap_or_else(|| {
                    panic!("missing upload candidates for completed task {id:?}")
                }));
                match outcome {
                    BatchOutcome::Mutations(results) => candidates
                        .into_iter()
                        .zip(results)
                        .map(|(candidate, result)| UploadDispatch::Batch(candidate, result))
                        .collect(),
                    BatchOutcome::Classic => candidates
                        .into_iter()
                        .map(UploadDispatch::Classic)
                        .collect(),
                }
            }
            Err(error) => take_candidates(
                self.spawned
                    .remove(&error.id())
                    .unwrap_or_else(|| panic!("missing upload candidates for failed task")),
            )
            .into_iter()
            .map(UploadDispatch::Classic)
            .collect(),
        })
    }
}

fn take_candidates(candidates: Arc<Vec<UploadCandidate>>) -> Vec<UploadCandidate> {
    match Arc::try_unwrap(candidates) {
        Ok(candidates) => candidates,
        Err(_) => panic!("upload task retained candidate ciphertext after completion"),
    }
}

fn wire_entry(candidate: &UploadCandidate) -> BatchWriteEntry {
    let operation = match &candidate.target {
        UploadTarget::Update(existing) => BatchWriteOperation::Update {
            object_id: existing.object_id.clone(),
            version: existing.version + 1,
        },
        UploadTarget::Create(pending) => BatchWriteOperation::Create {
            object_id: pending.object_id.clone(),
        },
    };
    BatchWriteEntry {
        operation,
        ciphertext: candidate.ciphertext.clone(),
    }
}

async fn run_batch(
    http: Http,
    collection: String,
    candidates: Arc<Vec<UploadCandidate>>,
    batch_unsupported: Arc<AtomicBool>,
) -> BatchOutcome {
    if batch_unsupported.load(Ordering::Relaxed) {
        return BatchOutcome::Classic;
    }
    let entries = candidates.iter().map(wire_entry).collect::<Vec<_>>();
    let mut attempt = 0;
    let results = loop {
        match http.write_objects_batch(&collection, &entries).await {
            Ok(results) => break results,
            Err(error) => match batch_error_action(&error, attempt) {
                BatchErrorAction::Unsupported => {
                    batch_unsupported.store(true, Ordering::Relaxed);
                    return BatchOutcome::Classic;
                }
                BatchErrorAction::Retry(backoff) => {
                    eprintln!(
                        "[sync] batch upload attempt {} failed: {error}",
                        attempt + 1
                    );
                    tokio::time::sleep(backoff).await;
                    attempt += 1;
                }
                BatchErrorAction::Degrade => {
                    eprintln!("[sync] batch upload failed: {error}");
                    return BatchOutcome::Classic;
                }
            },
        }
    };
    BatchOutcome::Mutations(results)
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    fn candidate(order: usize) -> UploadCandidate {
        UploadCandidate {
            file: LocalFile {
                name: format!("note-{order}.md"),
                mtime: 1,
                size: 4,
            },
            target: UploadTarget::Create(PendingCreate {
                object_id: format!("01890000-0000-7000-8000-{order:012x}"),
                original_name: format!("note-{order}.md"),
                hash: "hash".into(),
                size_bytes: 4,
            }),
            content: "body".into(),
            hash: "hash".into(),
            ciphertext: vec![1, 2, 3],
            local_was_rename: false,
        }
    }

    #[tokio::test]
    async fn batch_404_sets_the_push_wide_fallback_flag() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/collections/collection/blob-objects/batch"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        let http = Http::new(&server.uri()).unwrap();
        let unsupported = Arc::new(AtomicBool::new(false));

        let first = run_batch(
            http.clone(),
            "collection".into(),
            Arc::new(vec![candidate(0), candidate(1)]),
            unsupported.clone(),
        )
        .await;
        let second = run_batch(
            http,
            "collection".into(),
            Arc::new(vec![candidate(2), candidate(3)]),
            unsupported.clone(),
        )
        .await;

        assert!(unsupported.load(Ordering::Relaxed));
        assert!(matches!(first, BatchOutcome::Classic));
        assert!(matches!(second, BatchOutcome::Classic));
    }

    #[tokio::test]
    async fn retryable_batch_failure_retries_twice_then_degrades_to_classic() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/collections/collection/blob-objects/batch"))
            .respond_with(ResponseTemplate::new(500))
            .expect(3)
            .mount(&server)
            .await;

        let dispatched = run_batch(
            Http::new(&server.uri()).unwrap(),
            "collection".into(),
            Arc::new(vec![candidate(0), candidate(1)]),
            Arc::new(AtomicBool::new(false)),
        )
        .await;
        assert!(matches!(dispatched, BatchOutcome::Classic));
    }
}

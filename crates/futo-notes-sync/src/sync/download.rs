use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tokio::task::JoinSet;

use crate::server::{BatchBlobStatus, Http, Object};

use super::chunking::{pack_smallest_first, TransferChunk};
use super::encrypted_note::{decrypt, decrypt_bytes, RemoteNote};
use super::transfer_retry::{batch_error_action, BatchErrorAction};
use super::{FailureKind, Progress, SyncErrorKind, SyncFailure, SyncProgress};

const BATCH_CONCURRENCY: usize = 4;
const SINGLE_CONCURRENCY: usize = 8;
const MAX_OMITTED_RETRIES: usize = 3;

type DownloadedObject = (Object, Result<RemoteNote, SyncFailure>);

struct BatchResult {
    completed: Vec<DownloadedObject>,
    retry_as_singles: Vec<Object>,
}

struct DownloadProgress<'a> {
    progress: &'a Progress,
    current: usize,
    total: usize,
}

impl<'a> DownloadProgress<'a> {
    fn new(progress: &'a Progress, total: usize) -> Self {
        let progress_state = Self {
            progress,
            current: 0,
            total,
        };
        progress_state.emit();
        progress_state
    }

    fn complete(&mut self, count: usize) {
        for _ in 0..count {
            self.current += 1;
            self.emit();
        }
    }

    fn emit(&self) {
        (self.progress)(SyncProgress {
            phase: "pulling",
            current: self.current,
            total: self.total,
        });
    }
}

fn claim_omitted_retry(retries: &mut usize) -> bool {
    if *retries >= MAX_OMITTED_RETRIES {
        return false;
    }
    *retries += 1;
    true
}

async fn request_batch(
    http: &Http,
    objects: &[Object],
    batch_unsupported: &AtomicBool,
) -> Result<Vec<crate::server::BatchBlobEntry>, Vec<Object>> {
    if batch_unsupported.load(Ordering::Relaxed) {
        return Err(objects.to_vec());
    }
    let keys = objects
        .iter()
        .filter_map(|object| object.blob_key.clone())
        .collect::<Vec<_>>();
    debug_assert_eq!(keys.len(), objects.len());
    let expected_bytes = objects.iter().filter_map(|object| object.size_bytes).sum();
    let mut attempt = 0;
    loop {
        match http.blobs_batch(&keys, expected_bytes).await {
            Ok(entries) => return Ok(entries),
            Err(error) => match batch_error_action(&error, attempt) {
                BatchErrorAction::Unsupported => {
                    batch_unsupported.store(true, Ordering::Relaxed);
                    return Err(objects.to_vec());
                }
                BatchErrorAction::Retry(backoff) => {
                    eprintln!(
                        "[sync] batch download attempt {} failed: {error}",
                        attempt + 1
                    );
                    tokio::time::sleep(backoff).await;
                    attempt += 1;
                }
                BatchErrorAction::Degrade => {
                    eprintln!("[sync] batch download failed: {error}");
                    return Err(objects.to_vec());
                }
            },
        }
    }
}

async fn run_batch_job(
    http: Http,
    key: [u8; 32],
    objects: Vec<Object>,
    batch_unsupported: Arc<AtomicBool>,
) -> BatchResult {
    let mut completed = Vec::with_capacity(objects.len());
    let mut retry_as_singles = Vec::new();
    let mut pending = objects;
    let mut omitted_retries = 0;

    while !pending.is_empty() {
        let entries = match request_batch(&http, &pending, &batch_unsupported).await {
            Ok(entries) => entries,
            Err(objects) => {
                retry_as_singles.extend(objects);
                break;
            }
        };
        let mut by_key = HashMap::<&str, &Object>::with_capacity(pending.len());
        for object in &pending {
            if let Some(blob_key) = object.blob_key.as_deref() {
                if let Some(previous) = by_key.insert(blob_key, object) {
                    retry_as_singles.push(previous.clone());
                }
            }
        }
        let mut covered = HashSet::with_capacity(entries.len());
        let mut omitted = Vec::new();
        for entry in entries {
            let Some(&object) = by_key.get(entry.key.as_str()) else {
                eprintln!(
                    "[sync] batch download response contained unrequested key {}",
                    entry.key
                );
                continue;
            };
            if !covered.insert(entry.key.clone()) {
                continue;
            }
            match entry.status {
                BatchBlobStatus::Ok => {
                    completed.push((object.clone(), decrypt_bytes(&key, object, &entry.bytes)))
                }
                BatchBlobStatus::Missing => completed.push((
                    object.clone(),
                    Err(SyncFailure {
                        filename: String::new(),
                        kind: FailureKind::Download,
                        status_code: Some(404),
                    }),
                )),
                BatchBlobStatus::Omitted => omitted.push(object.clone()),
            }
        }
        for object in &pending {
            let blob_key = object.blob_key.as_deref().unwrap_or_default();
            if !covered.contains(blob_key) {
                retry_as_singles.push(object.clone());
            }
        }
        if omitted.is_empty() {
            break;
        }
        if !claim_omitted_retry(&mut omitted_retries) {
            retry_as_singles.extend(omitted);
            break;
        }
        pending = omitted;
    }

    BatchResult {
        completed,
        retry_as_singles,
    }
}

pub(super) async fn download_stage<F>(
    http: &Http,
    key: &[u8; 32],
    objects: Vec<Object>,
    progress: &Progress,
    mut complete: F,
) -> Result<(), SyncErrorKind>
where
    F: FnMut(Vec<DownloadedObject>) -> Result<(), SyncErrorKind>,
{
    let mut download_progress = DownloadProgress::new(progress, objects.len());
    let mut batches = Vec::new();
    let mut singles = Vec::new();
    for chunk in pack_smallest_first(objects, |object| {
        object.blob_key.as_ref().and(object.size_bytes)
    }) {
        match chunk {
            TransferChunk::Batch(objects) => batches.push(objects),
            TransferChunk::Single(object) => singles.push(object),
        }
    }

    let mut batches = VecDeque::from(batches);
    let batch_unsupported = Arc::new(AtomicBool::new(false));
    let mut tasks = JoinSet::new();
    let mut spawned = HashMap::new();
    while tasks.len() < BATCH_CONCURRENCY && !batches.is_empty() {
        let objects = batches.pop_front().expect("batch queue checked");
        let task_http = http.clone();
        let task_key = *key;
        let unsupported = batch_unsupported.clone();
        let panic_objects = objects.clone();
        let handle = tasks
            .spawn(async move { run_batch_job(task_http, task_key, objects, unsupported).await });
        spawned.insert(handle.id(), panic_objects);
    }
    let mut completed_ids = HashSet::new();
    while let Some(joined) = tasks.join_next_with_id().await {
        match joined {
            Ok((id, batch)) => {
                spawned.remove(&id);
                download_progress.complete(batch.completed.len());
                for (object, _) in &batch.completed {
                    completed_ids.insert(object.id.clone());
                }
                if !batch.completed.is_empty() {
                    complete(batch.completed)?;
                }
                singles.extend(batch.retry_as_singles);
            }
            Err(error) => {
                if let Some(objects) = spawned.remove(&error.id()) {
                    download_progress.complete(objects.len());
                    let failed = objects
                        .into_iter()
                        .map(|object| {
                            completed_ids.insert(object.id.clone());
                            (
                                object,
                                Err(SyncFailure {
                                    filename: String::new(),
                                    kind: FailureKind::Download,
                                    status_code: None,
                                }),
                            )
                        })
                        .collect();
                    complete(failed)?;
                }
            }
        }
        while tasks.len() < BATCH_CONCURRENCY && !batches.is_empty() {
            let objects = batches.pop_front().expect("batch queue checked");
            let task_http = http.clone();
            let task_key = *key;
            let unsupported = batch_unsupported.clone();
            let panic_objects = objects.clone();
            let handle = tasks.spawn(async move {
                run_batch_job(task_http, task_key, objects, unsupported).await
            });
            spawned.insert(handle.id(), panic_objects);
        }
    }

    let mut scheduled = completed_ids;
    let mut singles = singles
        .into_iter()
        .filter(|object| scheduled.insert(object.id.clone()))
        .collect::<VecDeque<_>>();
    let mut tasks = JoinSet::new();
    let mut spawned = HashMap::new();
    while tasks.len() < SINGLE_CONCURRENCY && !singles.is_empty() {
        spawn_single(&mut tasks, &mut spawned, http, key, &mut singles);
    }
    while let Some(joined) = tasks.join_next_with_id().await {
        download_progress.complete(1);
        let completed = match joined {
            Ok((id, downloaded)) => {
                spawned.remove(&id);
                vec![downloaded]
            }
            Err(error) => spawned
                .remove(&error.id())
                .into_iter()
                .map(|object| {
                    (
                        object,
                        Err(SyncFailure {
                            filename: String::new(),
                            kind: FailureKind::Download,
                            status_code: None,
                        }),
                    )
                })
                .collect(),
        };
        if !completed.is_empty() {
            complete(completed)?;
        }
        while tasks.len() < SINGLE_CONCURRENCY && !singles.is_empty() {
            spawn_single(&mut tasks, &mut spawned, http, key, &mut singles);
        }
    }
    Ok(())
}

fn spawn_single(
    tasks: &mut JoinSet<DownloadedObject>,
    spawned: &mut HashMap<tokio::task::Id, Object>,
    http: &Http,
    key: &[u8; 32],
    singles: &mut VecDeque<Object>,
) {
    let object = singles.pop_front().expect("single queue checked");
    let task_http = http.clone();
    let task_key = *key;
    let panic_object = object.clone();
    let handle = tasks.spawn(async move {
        let result = decrypt(&task_http, &task_key, &object).await;
        (object, result)
    });
    spawned.insert(handle.id(), panic_object);
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::time::Duration;

    use futo_notes_core::e2ee;
    use wiremock::matchers::{body_json, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;

    const KEY: [u8; 32] = [7; 32];

    fn no_progress(_: super::super::SyncProgress) {}

    fn object(id: &str, key: &str, size: u64) -> Object {
        Object {
            id: id.into(),
            version: 1,
            change_seq: 1,
            deleted: false,
            blob_key: Some(key.into()),
            size_bytes: Some(size),
            updated_at: String::new(),
        }
    }

    fn ciphertext(name: &str, content: &str) -> Vec<u8> {
        e2ee::aes_gcm_encrypt(&KEY, &e2ee::pack_note_v2(name, content)).unwrap()
    }

    fn frame(key: &str, status: u8, blob: &[u8]) -> Vec<u8> {
        let mut frame = Vec::new();
        frame.extend_from_slice(&(key.len() as u16).to_be_bytes());
        frame.extend_from_slice(key.as_bytes());
        frame.push(status);
        frame.extend_from_slice(&(blob.len() as u32).to_be_bytes());
        frame.extend_from_slice(blob);
        frame
    }

    async fn collect_downloads(
        server: &MockServer,
        objects: Vec<Object>,
    ) -> HashMap<String, Result<RemoteNote, SyncFailure>> {
        let mut results = HashMap::new();
        download_stage(
            &Http::new(&server.uri()).unwrap(),
            &KEY,
            objects,
            &no_progress,
            |completed| {
                results.extend(
                    completed
                        .into_iter()
                        .map(|(object, result)| (object.id, result)),
                );
                Ok(())
            },
        )
        .await
        .unwrap();
        results
    }

    #[tokio::test]
    async fn batch_404_sets_the_pull_wide_fallback_flag() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/blobs/batch"))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount(&server)
            .await;
        let http = Http::new(&server.uri()).unwrap();
        let unsupported = Arc::new(AtomicBool::new(false));
        let objects = vec![object("o1", "b1", 10), object("o2", "b2", 10)];

        let first = run_batch_job(http.clone(), KEY, objects.clone(), unsupported.clone()).await;
        let second = run_batch_job(http, KEY, objects, unsupported.clone()).await;

        assert!(unsupported.load(Ordering::Relaxed));
        assert_eq!(first.retry_as_singles.len(), 2);
        assert_eq!(second.retry_as_singles.len(), 2);
    }

    #[tokio::test]
    async fn omitted_entries_are_requested_in_a_fresh_batch() {
        let server = MockServer::start().await;
        let first_ciphertext = ciphertext("one.md", "one");
        let second_ciphertext = ciphertext("two.md", "two");
        let mut first_response = frame("b1", 0, &first_ciphertext);
        first_response.extend(frame("b2", 2, b""));
        Mock::given(method("POST"))
            .and(path("/api/blobs/batch"))
            .and(body_json(serde_json::json!({"keys":["b1","b2"]})))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(first_response))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/api/blobs/batch"))
            .and(body_json(serde_json::json!({"keys":["b2"]})))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(frame(
                "b2",
                0,
                &second_ciphertext,
            )))
            .expect(1)
            .mount(&server)
            .await;

        let results = collect_downloads(
            &server,
            vec![object("o1", "b1", 10), object("o2", "b2", 10)],
        )
        .await;

        assert_eq!(results.len(), 2);
        assert!(matches!(results["o1"], Ok(ref note) if note.content == "one"));
        assert!(matches!(results["o2"], Ok(ref note) if note.content == "two"));
    }

    #[tokio::test]
    async fn retryable_batch_failure_retries_twice_then_degrades_to_singles() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/blobs/batch"))
            .respond_with(ResponseTemplate::new(500))
            .expect(3)
            .mount(&server)
            .await;
        for (blob_key, name, content) in [("b1", "one.md", "one"), ("b2", "two.md", "two")] {
            Mock::given(method("GET"))
                .and(path(format!("/api/blobs/{blob_key}")))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(ciphertext(name, content)))
                .expect(1)
                .mount(&server)
                .await;
        }

        let results = collect_downloads(
            &server,
            vec![object("o1", "b1", 10), object("o2", "b2", 10)],
        )
        .await;

        assert!(results.values().all(Result::is_ok));
    }

    #[tokio::test]
    async fn non_retryable_batch_4xx_degrades_without_backoff() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/api/blobs/batch"))
            .respond_with(ResponseTemplate::new(401))
            .expect(1)
            .mount(&server)
            .await;
        for (blob_key, name) in [("b1", "one.md"), ("b2", "two.md")] {
            Mock::given(method("GET"))
                .and(path(format!("/api/blobs/{blob_key}")))
                .respond_with(ResponseTemplate::new(200).set_body_bytes(ciphertext(name, name)))
                .mount(&server)
                .await;
        }
        let started = std::time::Instant::now();
        let results = collect_downloads(
            &server,
            vec![object("o1", "b1", 10), object("o2", "b2", 10)],
        )
        .await;
        assert!(results.values().all(Result::is_ok));
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn multi_chunk_download_reports_each_completed_blob() {
        let events = Arc::new(Mutex::new(Vec::new()));
        let recorded_events = events.clone();
        let record_progress = move |event| recorded_events.lock().unwrap().push(event);
        let mut progress = DownloadProgress::new(&record_progress, 102);

        progress.complete(100);
        progress.complete(2);

        let events = events.lock().unwrap();
        assert_eq!(events.len(), 103, "initial event plus one per blob");
        assert_eq!(
            events.iter().map(|event| event.current).collect::<Vec<_>>(),
            (0..=102).collect::<Vec<_>>()
        );
        assert!(events
            .iter()
            .all(|event| event.phase == "pulling" && event.total == 102));
    }

    #[test]
    fn omitted_entries_retry_three_times_before_degrading() {
        let mut retries = 0;
        assert!(claim_omitted_retry(&mut retries));
        assert!(claim_omitted_retry(&mut retries));
        assert!(claim_omitted_retry(&mut retries));
        assert!(!claim_omitted_retry(&mut retries));
        assert_eq!(retries, 3);
    }
}

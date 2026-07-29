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

#[cfg(test)]
mod tests;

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

    let (batch_fallbacks, completed_ids) = run_batch_downloads(
        http,
        key,
        VecDeque::from(batches),
        &mut download_progress,
        &mut complete,
    )
    .await?;
    singles.extend(batch_fallbacks);
    run_single_downloads(
        http,
        key,
        singles,
        completed_ids,
        &mut download_progress,
        &mut complete,
    )
    .await
}

fn spawn_batch(
    tasks: &mut JoinSet<BatchResult>,
    spawned: &mut HashMap<tokio::task::Id, Vec<Object>>,
    http: &Http,
    key: &[u8; 32],
    batches: &mut VecDeque<Vec<Object>>,
    batch_unsupported: &Arc<AtomicBool>,
) {
    let objects = batches.pop_front().expect("batch queue checked");
    let panic_objects = objects.clone();
    let task_http = http.clone();
    let task_key = *key;
    let unsupported = batch_unsupported.clone();
    let handle =
        tasks.spawn(async move { run_batch_job(task_http, task_key, objects, unsupported).await });
    spawned.insert(handle.id(), panic_objects);
}

async fn run_batch_downloads<F>(
    http: &Http,
    key: &[u8; 32],
    mut batches: VecDeque<Vec<Object>>,
    progress: &mut DownloadProgress<'_>,
    complete: &mut F,
) -> Result<(Vec<Object>, HashSet<String>), SyncErrorKind>
where
    F: FnMut(Vec<DownloadedObject>) -> Result<(), SyncErrorKind>,
{
    let batch_unsupported = Arc::new(AtomicBool::new(false));
    let mut tasks = JoinSet::new();
    let mut spawned = HashMap::new();
    while tasks.len() < BATCH_CONCURRENCY && !batches.is_empty() {
        spawn_batch(
            &mut tasks,
            &mut spawned,
            http,
            key,
            &mut batches,
            &batch_unsupported,
        );
    }
    let mut retry_as_singles = Vec::new();
    let mut completed_ids = HashSet::new();
    while let Some(joined) = tasks.join_next_with_id().await {
        match joined {
            Ok((id, batch)) => {
                spawned.remove(&id);
                progress.complete(batch.completed.len());
                for (object, _) in &batch.completed {
                    completed_ids.insert(object.id.clone());
                }
                if !batch.completed.is_empty() {
                    complete(batch.completed)?;
                }
                retry_as_singles.extend(batch.retry_as_singles);
            }
            Err(error) => {
                if let Some(objects) = spawned.remove(&error.id()) {
                    progress.complete(objects.len());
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
            spawn_batch(
                &mut tasks,
                &mut spawned,
                http,
                key,
                &mut batches,
                &batch_unsupported,
            );
        }
    }
    Ok((retry_as_singles, completed_ids))
}

async fn run_single_downloads<F>(
    http: &Http,
    key: &[u8; 32],
    singles: Vec<Object>,
    mut scheduled: HashSet<String>,
    progress: &mut DownloadProgress<'_>,
    complete: &mut F,
) -> Result<(), SyncErrorKind>
where
    F: FnMut(Vec<DownloadedObject>) -> Result<(), SyncErrorKind>,
{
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
        progress.complete(1);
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

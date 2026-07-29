use std::collections::HashMap;
use std::path::Path;

use futo_notes_core::files::{classify_incoming_sync_path, IncomingSyncPath};
use futo_notes_core::hash::hash_sha256;

use crate::checkpoint::{self, Ancestry, ConnectedState};
use crate::server::{timestamp_ms, Object};
use crate::session::connect::{client, collection_error};

use super::collision_resolution::place_collision;
use super::download::download_stage;
use super::encrypted_note::{state_from_remote, RemoteNote};
use super::object_map::{mapped_name, object_is_current};
use super::outcome::{append_derived_renames, note_id, record_checkpoint_failure};
use super::tombstones::{apply_tombstone, recover_stale_claims};
use super::vault::{content_hash, park_local, path_exists, remove_local, write_content_if_changed};
use super::{
    decision, FailureKind, PreWrite, Progress, RenamePair, SaveCheckpoint, SyncErrorKind,
    SyncFailure, SyncPhase, SyncSummary,
};

/// Reasons a pull takes the branch it does, named once so the journal reads the
/// same way from every site.
mod reason {
    pub(super) const UNSUPPORTED_NAME: &str = "unsupported_incoming_name";
    pub(super) const BOOTSTRAP_LOCAL_DIVERGED: &str = "bootstrap_local_diverged_from_ancestor";
    pub(super) const MAPPING_MOVED: &str = "server_moved_the_mapped_name";
    pub(super) const OLD_NAME_DIVERGED: &str = "old_name_diverged_from_map";
    pub(super) const UNMAPPED_TARGET_OCCUPIED: &str = "unmapped_target_holds_other_content";
    pub(super) const REMOTE_VERSION_IS_NEWER: &str = "remote_version_is_newer";
    pub(super) const APPLY_ERROR: &str = "apply_error";
}

fn ancestry_for<'a>(
    ancestry: &'a HashMap<String, Ancestry>,
    object_id: &str,
) -> Option<(&'a str, &'a Ancestry)> {
    ancestry
        .iter()
        .find(|(_, entry)| entry.object_id == object_id)
        .map(|(name, entry)| (name.as_str(), entry))
}

struct ApplyContext<'a> {
    state: &'a mut ConnectedState,
    root: &'a Path,
    ancestry: &'a HashMap<String, Ancestry>,
    bootstrap: bool,
    pre_write: &'a PreWrite,
    summary: &'a mut SyncSummary,
}

fn requested_path(remote: &RemoteNote, summary: &mut SyncSummary) -> Option<String> {
    match classify_incoming_sync_path(&remote.name) {
        IncomingSyncPath::Ignore => None,
        IncomingSyncPath::Accept => Some(remote.name.clone()),
        IncomingSyncPath::Sanitize(name) => Some(name),
        IncomingSyncPath::Reject(_) => {
            summary.failures.push(SyncFailure {
                filename: remote.name.clone(),
                kind: FailureKind::Rejected,
                status_code: None,
            });
            summary.decide(
                SyncPhase::Pull,
                &remote.name,
                decision::FAILED,
                reason::UNSUPPORTED_NAME,
            );
            None
        }
    }
}

enum BootstrapAction {
    Continue { replace_unmapped_target: bool },
    Complete,
}

fn reconcile_bootstrap_ancestry(
    context: &mut ApplyContext<'_>,
    remote: &RemoteNote,
    requested: &str,
    remote_hash: &str,
) -> Result<BootstrapAction, String> {
    if !context.bootstrap {
        return Ok(BootstrapAction::Continue {
            replace_unmapped_target: false,
        });
    }
    let Some((old_name, ancestor)) = ancestry_for(context.ancestry, &remote.object.id) else {
        return Ok(BootstrapAction::Continue {
            replace_unmapped_target: false,
        });
    };
    if !path_exists(context.root, old_name)? {
        return Ok(BootstrapAction::Continue {
            replace_unmapped_target: false,
        });
    }

    let local_hash = content_hash(context.root, old_name);
    if local_hash.as_deref() == Some(ancestor.hash.as_str()) {
        if old_name != requested {
            let _ = remove_local(context.root, old_name, context.pre_write)?;
            context.summary.deleted_ids.push(note_id(old_name));
            context.summary.peer_deleted_ids.push(note_id(old_name));
        }
        return Ok(BootstrapAction::Continue {
            replace_unmapped_target: true,
        });
    }
    if remote_hash == ancestor.hash {
        let mut entry = state_from_remote(remote);
        entry.hash = Some(ancestor.hash.clone());
        entry.mtime_ms = None;
        entry.size_bytes = None;
        context.state.object_map.insert(old_name.to_owned(), entry);
        return Ok(BootstrapAction::Complete);
    }

    let copy = park_local(context.root, old_name, &remote.object.id, context.pre_write)?;
    context.summary.conflicts += 1;
    context.summary.local_writes_applied += 1;
    context.summary.updated_ids.push(note_id(&copy));
    context.summary.peer_updated_ids.push(note_id(&copy));
    context.summary.decide_with(
        SyncPhase::Pull,
        old_name,
        decision::PARKED_LOCAL,
        reason::BOOTSTRAP_LOCAL_DIVERGED,
        copy,
    );
    Ok(BootstrapAction::Continue {
        replace_unmapped_target: false,
    })
}

fn relocate_existing_mapping(
    context: &mut ApplyContext<'_>,
    remote: &RemoteNote,
    target: &str,
) -> Result<(), String> {
    let Some(old_name) = mapped_name(context.state, &remote.object.id) else {
        return Ok(());
    };
    if old_name == target {
        return Ok(());
    }
    if path_exists(context.root, &old_name)? {
        let expected = context
            .state
            .object_map
            .get(&old_name)
            .and_then(|entry| entry.hash.as_deref());
        let current = content_hash(context.root, &old_name);
        if current.as_deref() == expected {
            let _ = remove_local(context.root, &old_name, context.pre_write)?;
        } else {
            let copy = park_local(
                context.root,
                &old_name,
                &remote.object.id,
                context.pre_write,
            )?;
            context.summary.conflicts += 1;
            context.summary.updated_ids.push(note_id(&copy));
            context.summary.decide_with(
                SyncPhase::Pull,
                &old_name,
                decision::PARKED_LOCAL,
                reason::OLD_NAME_DIVERGED,
                copy,
            );
        }
    }
    context.state.object_map.remove(&old_name);
    context.summary.deleted_ids.push(note_id(&old_name));
    context.summary.peer_deleted_ids.push(note_id(&old_name));
    context.summary.renamed.push(RenamePair {
        from_id: note_id(&old_name),
        to_id: note_id(target),
    });
    context.summary.decide_with(
        SyncPhase::Pull,
        &old_name,
        decision::RELOCATED,
        reason::MAPPING_MOVED,
        target.to_owned(),
    );
    Ok(())
}

fn preserve_unmapped_target(
    context: &mut ApplyContext<'_>,
    remote: &RemoteNote,
    target: &str,
    remote_hash: &str,
    replace_unmapped_target: bool,
) -> Result<(), String> {
    if !path_exists(context.root, target)?
        || context.state.object_map.contains_key(target)
        || replace_unmapped_target
    {
        return Ok(());
    }
    let local_hash = content_hash(context.root, target);
    if local_hash.as_deref() == Some(remote_hash) {
        return Ok(());
    }
    let copy = park_local(context.root, target, &remote.object.id, context.pre_write)?;
    context.summary.conflicts += 1;
    context.summary.local_writes_applied += 1;
    context.summary.updated_ids.push(note_id(&copy));
    context.summary.peer_updated_ids.push(note_id(&copy));
    context.summary.decide_with(
        SyncPhase::Pull,
        target,
        decision::PARKED_LOCAL,
        reason::UNMAPPED_TARGET_OCCUPIED,
        copy,
    );
    Ok(())
}

fn commit_remote_file(
    context: &mut ApplyContext<'_>,
    remote: &RemoteNote,
    target: String,
    remote_hash: &str,
) -> Result<(), String> {
    let modified = timestamp_ms(&remote.object.updated_at);
    if write_content_if_changed(
        context.root,
        &target,
        &remote.content,
        remote_hash,
        modified,
        context.pre_write,
    )? {
        context.summary.local_writes_applied += 1;
    }
    context
        .state
        .object_map
        .insert(target.clone(), state_from_remote(remote));
    context.summary.downloaded += 1;
    context.summary.updated_ids.push(note_id(&target));
    context.summary.peer_updated_ids.push(note_id(&target));
    context.summary.decide(
        SyncPhase::Pull,
        &target,
        decision::DOWNLOADED,
        reason::REMOTE_VERSION_IS_NEWER,
    );
    Ok(())
}

pub(super) fn apply_remote(
    state: &mut ConnectedState,
    root: &Path,
    remote: &RemoteNote,
    ancestry: &HashMap<String, Ancestry>,
    bootstrap: bool,
    pre_write: &PreWrite,
    summary: &mut SyncSummary,
) -> Result<(), String> {
    let Some(requested) = requested_path(remote, summary) else {
        return Ok(());
    };
    let mut context = ApplyContext {
        state,
        root,
        ancestry,
        bootstrap,
        pre_write,
        summary,
    };
    let remote_hash = hash_sha256(&remote.content);
    let replace_unmapped_target =
        match reconcile_bootstrap_ancestry(&mut context, remote, &requested, &remote_hash)? {
            BootstrapAction::Continue {
                replace_unmapped_target,
            } => replace_unmapped_target,
            BootstrapAction::Complete => return Ok(()),
        };
    let Some(target) = place_collision(
        context.state,
        context.root,
        remote,
        &requested,
        context.pre_write,
        context.summary,
    )?
    else {
        return Ok(());
    };
    relocate_existing_mapping(&mut context, remote, &target)?;
    let already = context.state.object_map.get(&target).is_some_and(|entry| {
        entry.object_id == remote.object.id
            && entry.version == remote.object.version
            && entry.blob_key == remote.object.blob_key.as_deref().unwrap_or_default()
    });
    if already {
        return Ok(());
    }
    preserve_unmapped_target(
        &mut context,
        remote,
        &target,
        &remote_hash,
        replace_unmapped_target,
    )?;
    commit_remote_file(&mut context, remote, target, &remote_hash)
}

struct PullCursor {
    highest: u64,
    lowest_failed: Option<u64>,
}

impl PullCursor {
    fn new(since: u64) -> Self {
        Self {
            highest: since,
            lowest_failed: None,
        }
    }

    fn observe(&mut self, change_seq: u64) {
        self.highest = self.highest.max(change_seq);
    }

    fn fail(&mut self, change_seq: u64) {
        self.lowest_failed = Some(
            self.lowest_failed
                .map_or(change_seq, |current| current.min(change_seq)),
        );
    }

    fn value(&self) -> u64 {
        cap_cursor(self.highest, self.lowest_failed)
    }

    fn has_failures(&self) -> bool {
        self.lowest_failed.is_some()
    }
}

struct PullContext<'a> {
    state: &'a mut ConnectedState,
    root: &'a Path,
    ancestry: &'a HashMap<String, Ancestry>,
    bootstrap: bool,
    pre_write: &'a PreWrite,
    summary: &'a mut SyncSummary,
    cursor: &'a mut PullCursor,
}

fn record_apply_failure(context: &mut PullContext<'_>, object: &Object, filename: String) {
    context.cursor.fail(object.change_seq);
    context.summary.decide(
        SyncPhase::Pull,
        &filename,
        decision::FAILED,
        reason::APPLY_ERROR,
    );
    context.summary.failures.push(SyncFailure {
        filename,
        kind: FailureKind::Download,
        status_code: None,
    });
}

fn apply_live_object(
    context: &mut PullContext<'_>,
    object: &Object,
    downloaded: Result<RemoteNote, SyncFailure>,
) {
    let existing_name = mapped_name(context.state, &object.id);
    if existing_name
        .as_ref()
        .is_some_and(|name| object_is_current(&context.state.object_map[name], object))
    {
        return;
    }

    match downloaded {
        Ok(remote) => {
            if apply_remote(
                context.state,
                context.root,
                &remote,
                context.ancestry,
                context.bootstrap,
                context.pre_write,
                context.summary,
            )
            .is_err()
            {
                record_apply_failure(context, object, remote.name);
            }
        }
        Err(mut failure) => {
            if let Some(existing_name) = existing_name {
                failure.filename = existing_name;
                if failure.kind != FailureKind::Rejected {
                    context.cursor.fail(object.change_seq);
                }
            } else {
                context.cursor.fail(object.change_seq);
            }
            context.summary.failures.push(failure);
        }
    }
}

pub(crate) async fn pull(
    state: &ConnectedState,
    root: &Path,
    since: u64,
    progress: &Progress,
    pre_write: &PreWrite,
) -> Result<(SyncSummary, ConnectedState), SyncErrorKind> {
    pull_with_checkpoint(state, root, since, progress, pre_write, &checkpoint::save).await
}

pub(crate) async fn pull_with_checkpoint(
    state: &ConnectedState,
    root: &Path,
    since: u64,
    progress: &Progress,
    pre_write: &PreWrite,
    save_checkpoint: &SaveCheckpoint,
) -> Result<(SyncSummary, ConnectedState), SyncErrorKind> {
    recover_stale_claims(root, pre_write);
    let http = client(state)?;
    let objects = http
        .objects(&state.collection_id, since)
        .await
        .map_err(collection_error)?;
    let ancestry = checkpoint::load_ancestry(root);
    let bootstrap = state.object_map.is_empty() && since == 0;
    let mut next = state.clone();
    let mut summary = SyncSummary::default();
    let mut cursor = PullCursor::new(since);
    for object in &objects {
        cursor.observe(object.change_seq);
        if object.deleted {
            let mut context = PullContext {
                state: &mut next,
                root,
                ancestry: &ancestry,
                bootstrap,
                pre_write,
                summary: &mut summary,
                cursor: &mut cursor,
            };
            if apply_tombstone(
                context.state,
                context.root,
                object,
                context.ancestry,
                context.pre_write,
                context.summary,
            )
            .is_err()
            {
                record_apply_failure(&mut context, object, String::new());
            }
            next.pull_cursor = since;
            checkpoint::save(root, &next).map_err(SyncErrorKind::Io)?;
        }
    }
    let pending_downloads = objects
        .iter()
        .filter(|object| !object.deleted)
        .filter(|object| {
            mapped_name(&next, &object.id)
                .is_none_or(|name| !object_is_current(&next.object_map[&name], object))
        })
        .cloned()
        .collect();
    let vault_key = next.vault_key;
    download_stage(
        &http,
        &vault_key,
        pending_downloads,
        progress,
        |completed| {
            for (object, downloaded) in completed {
                apply_live_object(
                    &mut PullContext {
                        state: &mut next,
                        root,
                        ancestry: &ancestry,
                        bootstrap,
                        pre_write,
                        summary: &mut summary,
                        cursor: &mut cursor,
                    },
                    &object,
                    downloaded,
                );
            }
            next.pull_cursor = since;
            checkpoint::save(root, &next).map_err(SyncErrorKind::Io)
        },
    )
    .await?;
    append_derived_renames(&mut summary, &state.object_map, &next.object_map);
    next.max_version = cursor.value();
    next.pull_cursor = cursor.value();
    let checkpoint_saved = save_checkpoint(root, &next).is_ok();
    if !checkpoint_saved {
        record_checkpoint_failure(&mut summary);
    }
    if checkpoint_saved && !cursor.has_failures() {
        checkpoint::clear_ancestry(root);
    }
    Ok((summary, next))
}

pub(super) fn cap_cursor(highest: u64, lowest_failed: Option<u64>) -> u64 {
    lowest_failed
        .map(|failed| highest.min(failed.saturating_sub(1)))
        .unwrap_or(highest)
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::sync::{Arc, Mutex};
    use std::time::Duration;

    use futo_notes_core::e2ee;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::checkpoint::ObjectState;

    struct TempRoot(PathBuf);

    impl TempRoot {
        fn new() -> Self {
            static COUNTER: AtomicU32 = AtomicU32::new(0);
            let sequence = COUNTER.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "futo-sync-pull-test-{}-{sequence}",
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

    fn connected_state(server: &MockServer, vault_key: [u8; 32]) -> ConnectedState {
        ConnectedState {
            base_url: server.uri(),
            token: "token".into(),
            user_id: "user".into(),
            collection_id: "collection".into(),
            vault_key,
            object_map: HashMap::new(),
            pending_creates: HashMap::new(),
            max_version: 0,
            pull_cursor: 0,
            oversize_skip: HashMap::new(),
        }
    }

    fn batch_frame(key: &str, ciphertext: &[u8]) -> Vec<u8> {
        let mut frame = Vec::new();
        frame.extend_from_slice(&(key.len() as u16).to_be_bytes());
        frame.extend_from_slice(key.as_bytes());
        frame.push(0);
        frame.extend_from_slice(&(ciphertext.len() as u32).to_be_bytes());
        frame.extend_from_slice(ciphertext);
        frame
    }

    #[tokio::test]
    async fn completed_batch_is_applied_and_checkpointed_before_a_slow_single_finishes() {
        const KEY: [u8; 32] = [5; 32];
        let server = MockServer::start().await;
        let root = TempRoot::new();
        let first = e2ee::aes_gcm_encrypt(&KEY, &e2ee::pack_note_v2("first.md", "one")).unwrap();
        let second = e2ee::aes_gcm_encrypt(&KEY, &e2ee::pack_note_v2("second.md", "two")).unwrap();
        let slow = e2ee::aes_gcm_encrypt(&KEY, &e2ee::pack_note_v2("slow.md", "three")).unwrap();

        Mock::given(method("GET"))
            .and(path("/api/collections/collection/objects"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "objects": [
                    {"id":"o1","version":1,"change_seq":1,"blob_key":"b1","size_bytes":first.len(),"updated_at":""},
                    {"id":"o2","version":1,"change_seq":2,"blob_key":"b2","size_bytes":second.len(),"updated_at":""},
                    {"id":"o3","version":1,"change_seq":3,"blob_key":"b3","updated_at":""}
                ]
            })))
            .mount(&server)
            .await;
        let mut batch = batch_frame("b1", &first);
        batch.extend(batch_frame("b2", &second));
        Mock::given(method("POST"))
            .and(path("/api/blobs/batch"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(batch))
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/blobs/b3"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_delay(Duration::from_millis(300))
                    .set_body_bytes(slow),
            )
            .mount(&server)
            .await;

        let state = connected_state(&server, KEY);
        let pull_future = pull(&state, root.path(), 0, &|_| {}, &|_| {});
        tokio::pin!(pull_future);

        tokio::time::timeout(Duration::from_millis(150), async {
            loop {
                tokio::select! {
                    result = &mut pull_future => {
                        panic!("pull finished before the delayed download: {result:?}")
                    }
                    _ = tokio::time::sleep(Duration::from_millis(5)) => {
                        if root.path().join("first.md").exists()
                            && root.path().join("second.md").exists()
                        {
                            return;
                        }
                    }
                }
            }
        })
        .await
        .expect("the completed batch was not applied before the slow single finished");

        let interim = checkpoint::load(root.path(), "collection");
        assert_eq!(interim.pull_cursor, 0, "interim cursor must force a relist");
        assert_eq!(interim.object_map.len(), 2);

        let (summary, next) = pull_future.await.unwrap();
        assert!(summary.failures.is_empty());
        assert_eq!(next.pull_cursor, 3);
        assert_eq!(next.object_map.len(), 3);
    }

    #[tokio::test]
    async fn pull_skips_current_objects_before_download() {
        const KEY: [u8; 32] = [5; 32];
        let server = MockServer::start().await;
        let root = TempRoot::new();
        std::fs::write(root.path().join("note.md"), "body").unwrap();
        let local = super::super::vault::local_files(root.path())
            .unwrap()
            .remove(0);
        let ciphertext =
            e2ee::aes_gcm_encrypt(&KEY, &e2ee::pack_note_v2("note.md", "body")).unwrap();

        Mock::given(method("GET"))
            .and(path("/api/collections/collection/objects"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "objects": [{
                    "id": "o1",
                    "version": 1,
                    "change_seq": 1,
                    "blob_key": "b1",
                    "size_bytes": ciphertext.len(),
                    "updated_at": "2026-06-05T12:34:56.789Z"
                }]
            })))
            .expect(1)
            .mount(&server)
            .await;
        Mock::given(method("GET"))
            .and(path("/api/blobs/b1"))
            .respond_with(ResponseTemplate::new(200).set_body_bytes(ciphertext))
            .expect(0)
            .mount(&server)
            .await;

        let mut state = connected_state(&server, KEY);
        state.object_map.insert(
            "note.md".into(),
            ObjectState {
                object_id: "o1".into(),
                version: 1,
                blob_key: "b1".into(),
                hash: Some(hash_sha256("body")),
                mtime_ms: Some(local.mtime),
                size_bytes: Some(local.size),
            },
        );
        state.max_version = 1;
        let events = Arc::new(Mutex::new(Vec::new()));
        let recorded_events = events.clone();
        let progress = move |event| recorded_events.lock().unwrap().push(event);

        let (summary, next) = pull(&state, root.path(), 0, &progress, &|_| {})
            .await
            .unwrap();

        assert!(summary.failures.is_empty());
        assert_eq!(next.pull_cursor, 1);
        let events = events.lock().unwrap();
        assert_eq!(
            events
                .iter()
                .map(|event| (event.current, event.total))
                .collect::<Vec<_>>(),
            [(0, 0)]
        );
    }
}

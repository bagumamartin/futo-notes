use super::*;

#[tokio::test]
async fn tombstone_recreate_persists_its_new_identity_before_create() {
    let root = TempRoot::new();
    std::fs::write(root.path().join("note.md"), "edited").unwrap();
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path(
            "/api/collections/collection/blob-objects/original-object",
        ))
        .and(query_param("version", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "object": {
                "id": "original-object",
                "version": 2,
                "change_seq": 2,
                "deleted": true,
                "blob_key": "old-blob"
            },
            "collectionVersion": 2
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/collections/collection/blob-objects"))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "object": {
                "id": "should-not-commit",
                "version": 1,
                "change_seq": 3,
                "blob_key": "new-blob"
            },
            "collectionVersion": 3
        })))
        .expect(0)
        .mount(&server)
        .await;
    let file = local_files(root.path()).unwrap().remove(0);
    let mut state = connected();
    state.base_url = server.uri();
    state.object_map.insert(
        "note.md".into(),
        ObjectState {
            object_id: "original-object".into(),
            version: 1,
            blob_key: "old-blob".into(),
            hash: Some(hash_sha256("before")),
            mtime_ms: Some(file.mtime - 1),
            size_bytes: Some(6),
        },
    );
    let saves = Arc::new(AtomicUsize::new(0));
    let observed_saves = Arc::clone(&saves);
    let fail_recreate_checkpoint = move |_: &Path, _: &ConnectedState| {
        let call = observed_saves.fetch_add(1, Ordering::Relaxed) + 1;
        if call == 2 {
            Err("disk full".into())
        } else {
            Ok(())
        }
    };

    let result = push_with_checkpoint(
        &state,
        root.path(),
        &no_progress,
        &no_pre_write,
        &fail_recreate_checkpoint,
    )
    .await;
    let (summary, next) = match result {
        Ok(result) => result,
        Err(_) => panic!("checkpoint failure should remain a reported item failure"),
    };

    server.verify().await;
    assert_eq!(summary.uploaded, 0);
    assert_eq!(summary.failures.len(), 1);
    assert_eq!(summary.failures[0].kind, FailureKind::Checkpoint);
    assert_eq!(next.pending_creates.len(), 1);
    assert_eq!(next.pending_creates["note.md"].original_name, "note.md");
}

#[tokio::test]
async fn failed_tombstone_replay_successor_stops_before_pull() {
    let root = TempRoot::new();
    std::fs::write(root.path().join("note.md"), "newer local bytes").unwrap();
    let replayed_id = "01890000-0000-7000-8000-00000000e008";
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path(
            "/api/collections/collection/blob-objects/original-object",
        ))
        .and(query_param("version", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "object": {
                "id": "original-object",
                "version": 2,
                "change_seq": 2,
                "deleted": true,
                "blob_key": "old-blob"
            },
            "collectionVersion": 2
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/collections/collection/blob-objects"))
        .and(header("idempotency-key", replayed_id))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "object": {
                "id": replayed_id,
                "version": 1,
                "change_seq": 3,
                "blob_key": "replayed-blob"
            },
            "collectionVersion": 3,
            "replayed": true
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("PUT"))
        .and(path(format!(
            "/api/collections/collection/blob-objects/{replayed_id}"
        )))
        .and(query_param("version", "2"))
        .respond_with(ResponseTemplate::new(503))
        .expect(1)
        .mount(&server)
        .await;
    let file = local_files(root.path()).unwrap().remove(0);
    let mut state = connected();
    state.base_url = server.uri();
    state.object_map.insert(
        "note.md".into(),
        ObjectState {
            object_id: "original-object".into(),
            version: 1,
            blob_key: "old-blob".into(),
            hash: Some(hash_sha256("before")),
            mtime_ms: Some(file.mtime - 1),
            size_bytes: Some(6),
        },
    );
    state.pending_creates.insert(
        "note.md".into(),
        PendingCreate {
            object_id: replayed_id.into(),
            original_name: "note.md".into(),
            hash: hash_sha256("older local bytes"),
            size_bytes: 17,
        },
    );

    let failure = match push_with_checkpoint(
        &state,
        root.path(),
        &no_progress,
        &no_pre_write,
        &checkpoint::save,
    )
    .await
    {
        Err(failure) => failure,
        Ok(_) => panic!("unsafe tombstone replay successor failure must stop the cycle"),
    };

    server.verify().await;
    assert_eq!(
        failure.state.pending_creates["note.md"].object_id,
        replayed_id
    );
    assert_eq!(
        failure.state.object_map["note.md"].object_id,
        "original-object"
    );
}

#[tokio::test]
async fn restart_replaces_a_replayed_tombstone_identity_before_pull() {
    let root = TempRoot::new();
    std::fs::write(root.path().join("note.md"), "local edit").unwrap();
    let replayed_id = "01890000-0000-7000-8000-00000000e009";
    let server = MockServer::start().await;
    Mock::given(method("PUT"))
        .and(path(
            "/api/collections/collection/blob-objects/original-object",
        ))
        .and(query_param("version", "2"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "object": {
                "id": "original-object",
                "version": 2,
                "change_seq": 2,
                "deleted": true,
                "blob_key": "old-blob"
            },
            "collectionVersion": 2
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/api/collections/collection/blob-objects"))
        .and(header("idempotency-key", replayed_id))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "object": {
                "id": replayed_id,
                "version": 2,
                "change_seq": 3,
                "deleted": true,
                "blob_key": "replayed-blob"
            },
            "collectionVersion": 3,
            "replayed": true
        })))
        .expect(1)
        .mount(&server)
        .await;

    let file = local_files(root.path()).unwrap().remove(0);
    let current_hash = hash_sha256("local edit");
    let mut state = connected();
    state.base_url = server.uri();
    state.object_map.insert(
        "note.md".into(),
        ObjectState {
            object_id: "original-object".into(),
            version: 1,
            blob_key: "old-blob".into(),
            hash: Some(hash_sha256("before")),
            mtime_ms: Some(file.mtime - 1),
            size_bytes: Some(6),
        },
    );
    state.pending_creates.insert(
        "note.md".into(),
        PendingCreate {
            object_id: replayed_id.into(),
            original_name: "note.md".into(),
            hash: current_hash,
            size_bytes: file.size,
        },
    );

    let failure = push_with_checkpoint(
        &state,
        root.path(),
        &no_progress,
        &no_pre_write,
        &checkpoint::save,
    )
    .await
    .expect_err("a replayed tombstone must stop the push-first cycle");

    server.verify().await;
    let replacement = &failure.state.pending_creates["note.md"].object_id;
    assert_ne!(replacement, replayed_id);
    assert_eq!(
        checkpoint::load(root.path(), "collection").pending_creates["note.md"].object_id,
        *replacement
    );
    assert_eq!(
        std::fs::read_to_string(root.path().join("note.md")).unwrap(),
        "local edit"
    );
}

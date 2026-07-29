use super::*;

#[tokio::test]
async fn restart_rebinds_a_uniquely_renamed_pending_create() {
    let root = TempRoot::new();
    std::fs::create_dir(root.path().join("new")).unwrap();
    std::fs::write(root.path().join("new/note.md"), "original bytes").unwrap();
    let object_id = "01890000-0000-7000-8000-00000000e004";
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/api/collections/collection/blob-objects"))
        .and(header("idempotency-key", object_id))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "object": {
                "id": object_id,
                "version": 1,
                "change_seq": 1,
                "blob_key": "blob"
            },
            "collectionVersion": 1
        })))
        .expect(1)
        .mount(&server)
        .await;
    let mut state = connected();
    state.base_url = server.uri();
    state.pending_creates.insert(
        "old/note.md".into(),
        PendingCreate {
            object_id: object_id.into(),
            original_name: "old/note.md".into(),
            hash: hash_sha256("original bytes"),
            size_bytes: 14,
        },
    );

    let (summary, settled) = push(&state, root.path(), &no_progress, &no_pre_write)
        .await
        .unwrap();

    assert_eq!(summary.uploaded, 1);
    assert!(settled.pending_creates.is_empty());
    assert_eq!(settled.object_map["new/note.md"].object_id, object_id);
}

#[tokio::test]
async fn restart_does_not_guess_between_ambiguous_pending_rename_matches() {
    let root = TempRoot::new();
    for folder in ["one", "two"] {
        std::fs::create_dir(root.path().join(folder)).unwrap();
        std::fs::write(root.path().join(format!("{folder}/note.md")), "same bytes").unwrap();
    }
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(&server)
        .await;
    let mut state = connected();
    state.base_url = server.uri();
    state.pending_creates.insert(
        "old/note.md".into(),
        PendingCreate {
            object_id: "01890000-0000-7000-8000-00000000e005".into(),
            original_name: "old/note.md".into(),
            hash: hash_sha256("same bytes"),
            size_bytes: 10,
        },
    );

    let (summary, next) = push(&state, root.path(), &no_progress, &no_pre_write)
        .await
        .unwrap();

    server.verify().await;
    assert_eq!(summary.uploaded, 0);
    assert_eq!(summary.failures.len(), 1);
    assert_eq!(summary.failures[0].kind, FailureKind::Upload);
    assert_eq!(next.pending_creates.len(), 1);
    assert!(next.object_map.is_empty());
}

#[test]
fn rename_detection_does_not_claim_a_pending_create_file() {
    let root = TempRoot::new();
    std::fs::create_dir(root.path().join("dir-b")).unwrap();
    std::fs::write(root.path().join("dir-b/note.md"), "same bytes").unwrap();
    let files = local_files(root.path()).unwrap();
    let mut state = connected();
    state.pending_creates.insert(
        "dir-b/note.md".into(),
        PendingCreate {
            object_id: "01890000-0000-7000-8000-00000000e009".into(),
            original_name: "dir-b/note.md".into(),
            hash: hash_sha256("same bytes"),
            size_bytes: 10,
        },
    );
    let missing: Vec<(String, ObjectState)> = vec![(
        "dir-a/note.md".into(),
        ObjectState {
            object_id: "older-object".into(),
            version: 1,
            blob_key: "older-blob".into(),
            hash: Some(hash_sha256("same bytes")),
            mtime_ms: None,
            size_bytes: Some(10),
        },
    )];
    state
        .object_map
        .insert(missing[0].0.clone(), missing[0].1.clone());
    let mut summary = SyncSummary::default();

    let (claimed, renamed) =
        detect_local_renames(&mut state, root.path(), &files, &missing, &mut summary).unwrap();

    assert!(claimed.is_empty());
    assert!(renamed.is_empty());
    assert!(summary.renamed.is_empty());
    assert_eq!(state.object_map["dir-a/note.md"].object_id, "older-object");
    assert!(!state.object_map.contains_key("dir-b/note.md"));
}

#[tokio::test]
async fn restart_deletes_a_committed_pending_create_removed_locally() {
    let root = TempRoot::new();
    let object_id = "01890000-0000-7000-8000-00000000e006";
    let server = MockServer::start().await;
    Mock::given(method("GET"))
        .and(path(format!(
            "/api/collections/collection/objects/{object_id}"
        )))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "object": {
                "id": object_id,
                "version": 1,
                "change_seq": 1,
                "blob_key": "created-blob"
            }
        })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("DELETE"))
        .and(path(format!(
            "/api/collections/collection/objects/{object_id}"
        )))
        .and(query_param("version", "1"))
        .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
            "object": {
                "id": object_id,
                "version": 2,
                "change_seq": 2,
                "deleted": true
            },
            "collectionVersion": 2
        })))
        .expect(1)
        .mount(&server)
        .await;
    let mut state = connected();
    state.base_url = server.uri();
    state.pending_creates.insert(
        "deleted.md".into(),
        PendingCreate {
            object_id: object_id.into(),
            original_name: "deleted.md".into(),
            hash: hash_sha256("deleted locally"),
            size_bytes: 15,
        },
    );

    let (summary, settled) = push(&state, root.path(), &no_progress, &no_pre_write)
        .await
        .unwrap();

    assert_eq!(summary.deleted, 1);
    assert!(settled.pending_creates.is_empty());
    assert!(settled.object_map.is_empty());
}

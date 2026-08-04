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
            "change_seq": "9"
        });
        let object: Object = serde_json::from_value(value).unwrap();
        assert_eq!(object.version, 7);
        assert_eq!(object.change_seq, 9);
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
fn transfer_timeout_scales_with_expected_bytes() {
    assert_eq!(transfer_timeout(0), Duration::from_secs(120));
    assert_eq!(
        transfer_timeout(32 * 1024 * 1024),
        Duration::from_secs(30 + 256)
    );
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
                    mutation_id: "01890000-0000-7000-8000-00000000a002".into(),
                },
                ciphertext: vec![1],
            }],
        )
        .await
        .unwrap_err()
        .is(404));
}

#[tokio::test]
async fn classic_create_sends_the_mutation_id_and_accepts_server_generated_object_ids() {
    let server = MockServer::start().await;
    let mutation_id = "01890000-0000-7000-8000-00000000a003";
    Mock::given(method("POST"))
        .and(path("/api/collections/collection/blob-objects"))
        .and(header("mutation-id", mutation_id))
        .respond_with(ResponseTemplate::new(201).set_body_json(serde_json::json!({
            "object": {
                "id": "legacy-server-id",
                "version": 1,
                "change_seq": 2,
                "blob_key": "legacy-blob"
            },
            "collectionVersion": 2,
            "replayed": false
        })))
        .expect(1)
        .mount(&server)
        .await;

    let result = batch_http(&server)
        .create_object("collection", mutation_id, vec![1, 2, 3])
        .await
        .unwrap();

    assert_eq!(result.replayed, Some(false));
    assert_eq!(result.write.object.id, "legacy-server-id");
}

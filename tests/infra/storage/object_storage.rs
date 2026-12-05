//! The S3-compatible object storage client against a real Ministack.

use crate::conf::test_storage::{BUCKET, spawn_storage};
use claims::{assert_none, assert_ok, assert_some};
use jarida_lib::infra::storage::client::ObjectStorage;
use std::time::Duration;

const EXPIRY: Duration = Duration::from_secs(300);

async fn put(url: &str, headers: &[(String, String)], body: Vec<u8>) -> reqwest::Response {
    let mut request = reqwest::Client::new().put(url).body(body);
    for (name, value) in headers {
        // reqwest sets Content-Length from the body; the signed value must match it.
        request = request.header(name, value);
    }
    request.send().await.expect("the PUT could not be sent")
}

#[tokio::test]
async fn a_presigned_put_with_its_headers_uploads() {
    let storage = spawn_storage().await;
    let client = storage.client();
    let body = vec![7u8; 1_000];

    let presigned = client
        .presign_put("icons/one", "image/png", 1_000, EXPIRY)
        .await
        .unwrap();
    assert_eq!(presigned.method, "PUT");
    let url = reqwest::Url::parse(&presigned.url).unwrap();
    let signed = url
        .query_pairs()
        .find(|(name, _)| name == "X-Amz-SignedHeaders")
        .map(|(_, value)| value.into_owned())
        .expect("the URL carries X-Amz-SignedHeaders");
    let signed: Vec<&str> = signed.split(';').collect();
    assert!(signed.contains(&"content-length"), "{signed:?}");
    assert!(signed.contains(&"content-type"), "{signed:?}");
    assert!(signed.contains(&"if-none-match"), "{signed:?}");
    assert!(
        presigned
            .headers
            .iter()
            .any(|(name, value)| name.eq_ignore_ascii_case("if-none-match") && value == "*"),
        "{:?}",
        presigned.headers
    );
    let response = put(&presigned.url, &presigned.headers, body).await;

    assert!(response.status().is_success(), "{}", response.status());
    let meta = assert_some!(client.head("icons/one").await.unwrap());
    assert_eq!(meta.size_bytes, 1_000);
    assert_eq!(meta.content_type.as_deref(), Some("image/png"));
}

/// The signed `If-None-Match: *` makes each upload URL work once: a second PUT through the same
/// pre-signed request cannot replace the object, so a confirmed image never changes under its URL.
#[tokio::test]
async fn a_second_put_through_the_same_presigned_request_is_refused() {
    let storage = spawn_storage().await;
    let client = storage.client();
    let presigned = client
        .presign_put("icons/once", "image/png", 1_000, EXPIRY)
        .await
        .unwrap();
    let first = put(&presigned.url, &presigned.headers, vec![1u8; 1_000]).await;
    assert!(first.status().is_success(), "{}", first.status());

    let second = put(&presigned.url, &presigned.headers, vec![2u8; 1_000]).await;

    assert_eq!(second.status().as_u16(), 412, "{:?}", second.text().await);
    let stored = client.read_prefix("icons/once", 1_000).await.unwrap();
    assert_eq!(stored, vec![1u8; 1_000]);
}

/// Review Focus: the plan relies on the store, not our code, enforcing the declared size.
///
/// Ministack does not verify pre-signed signatures, so it accepts the upload. What our code owns
/// is that `content-length` is signed, which `a_presigned_put_with_its_headers_uploads` asserts;
/// AWS S3 does the refusing.
#[tokio::test]
#[ignore = "Ministack does not verify pre-signed signatures; AWS S3 refuses this upload"]
async fn a_put_with_a_different_length_is_refused() {
    let storage = spawn_storage().await;
    let client = storage.client();

    let presigned = client
        .presign_put("icons/liar", "image/png", 1_000, EXPIRY)
        .await
        .unwrap();
    // The honest HTTP client states the real length of what it sends (2 000), whatever the
    // signature says, so the signed `content-length: 1000` is the one header it cannot carry.
    let headers: Vec<_> = presigned
        .headers
        .iter()
        .filter(|(name, _)| !name.eq_ignore_ascii_case("content-length"))
        .cloned()
        .collect();
    let response = put(&presigned.url, &headers, vec![7u8; 2_000]).await;

    assert_eq!(
        response.status().as_u16(),
        403,
        "{:?}",
        response.text().await
    );
    assert_none!(client.head("icons/liar").await.unwrap());
}

/// Ministack does not verify pre-signed signatures either; see
/// `a_put_with_a_different_length_is_refused`.
#[tokio::test]
#[ignore = "Ministack does not verify pre-signed signatures; AWS S3 refuses this upload"]
async fn a_put_with_a_different_content_type_is_refused() {
    let storage = spawn_storage().await;
    let client = storage.client();

    let presigned = client
        .presign_put("icons/html", "image/png", 1_000, EXPIRY)
        .await
        .unwrap();
    let headers: Vec<_> = presigned
        .headers
        .iter()
        .map(|(name, value)| {
            if name.eq_ignore_ascii_case("content-type") {
                (name.clone(), "text/html".to_string())
            } else {
                (name.clone(), value.clone())
            }
        })
        .collect();
    let response = put(&presigned.url, &headers, vec![7u8; 1_000]).await;

    assert_eq!(
        response.status().as_u16(),
        403,
        "{:?}",
        response.text().await
    );
    assert_none!(client.head("icons/html").await.unwrap());
}

#[tokio::test]
async fn head_of_a_missing_key_is_none() {
    let storage = spawn_storage().await;

    assert_none!(storage.client().head("nothing/here").await.unwrap());
}

#[tokio::test]
async fn read_prefix_returns_the_first_bytes() {
    let storage = spawn_storage().await;
    let client = storage.client();
    let body: Vec<u8> = (0u8..=99).collect();
    storage
        .admin()
        .put_object()
        .bucket(BUCKET)
        .key("data/hundred")
        .body(body.clone().into())
        .send()
        .await
        .unwrap();

    let prefix = client.read_prefix("data/hundred", 12).await.unwrap();
    assert_eq!(prefix, body[..12]);

    let whole = client.read_prefix("data/hundred", 1_000).await.unwrap();
    assert_eq!(whole, body);
}

#[tokio::test]
async fn delete_removes_and_tolerates_missing() {
    let storage = spawn_storage().await;
    let client = storage.client();
    storage
        .admin()
        .put_object()
        .bucket(BUCKET)
        .key("data/doomed")
        .body(vec![1u8; 10].into())
        .send()
        .await
        .unwrap();

    assert_ok!(client.delete("data/doomed").await);
    assert_none!(client.head("data/doomed").await.unwrap());
    assert_ok!(client.delete("data/doomed").await);
    assert_ok!(client.delete("never/existed").await);
}

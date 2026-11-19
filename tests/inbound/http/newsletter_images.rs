//! The newsletter images adapter against a real MinIO.

use crate::conf::test_storage::{BUCKET, spawn_storage};
use chrono::TimeDelta;
use claims::assert_matches;
use jarida_lib::domain::newsletter::entities::id::NewsletterId;
use jarida_lib::domain::newsletter::ports::newsletter_images::{
    ImageInspection, NewsletterImagesPort,
};
use jarida_lib::domain::newsletter::values::image_content_type::ImageContentType;
use jarida_lib::domain::newsletter::values::image_kind::ImageKind;
use jarida_lib::domain::newsletter::values::image_size::ImageSize;
use jarida_lib::domain::newsletter::values::object_key::ObjectKey;
use jarida_lib::outbound::storage::newsletter_images::ObjectStorageNewsletterImages;

const PNG: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

fn adapter(
    storage: &crate::conf::test_storage::TestStorage,
) -> ObjectStorageNewsletterImages<jarida_lib::infra::clients::object_storage::s3::S3ObjectStorage>
{
    ObjectStorageNewsletterImages::new(
        storage.client(),
        "https://cdn.test".to_string(),
        TimeDelta::minutes(15),
    )
}

async fn put_directly(storage: &crate::conf::test_storage::TestStorage, key: &str, body: Vec<u8>) {
    storage
        .admin()
        .put_object()
        .bucket(BUCKET)
        .key(key)
        .body(body.into())
        .send()
        .await
        .expect("arranging the object failed");
}

fn key(raw: &str) -> ObjectKey {
    ObjectKey::new(raw.to_string()).unwrap()
}

#[tokio::test]
async fn an_issued_upload_accepts_the_declared_png() {
    let storage = spawn_storage().await;
    let images = adapter(&storage);
    let mut body = PNG.to_vec();
    body.extend([0u8; 92]);
    let size = ImageSize::new(ImageKind::Icon, body.len() as u64).unwrap();

    let upload = images
        .issue_upload(
            &NewsletterId::new(),
            ImageKind::Icon,
            ImageContentType::Png,
            size,
        )
        .await
        .unwrap();
    assert_eq!(upload.method, "PUT");
    let mut request = reqwest::Client::new().put(&upload.url).body(body);
    for (name, value) in &upload.headers {
        request = request.header(name, value);
    }
    let response = request.send().await.unwrap();

    assert!(response.status().is_success(), "{}", response.status());
    assert_matches!(
        images
            .inspect(&upload.object_key, ImageKind::Icon)
            .await
            .unwrap(),
        ImageInspection::Valid {
            content_type: ImageContentType::Png,
            size_bytes: 100
        }
    );
}

#[tokio::test]
async fn inspecting_a_valid_png_is_valid() {
    let storage = spawn_storage().await;
    let mut body = PNG.to_vec();
    body.extend([1u8; 20]);
    put_directly(&storage, "newsletters/n/icon/ok", body).await;

    let inspection = adapter(&storage)
        .inspect(&key("newsletters/n/icon/ok"), ImageKind::Icon)
        .await
        .unwrap();

    assert_eq!(
        inspection,
        ImageInspection::Valid {
            content_type: ImageContentType::Png,
            size_bytes: 28
        }
    );
}

/// Review Focus: the declared content type is not trusted; the bytes decide.
#[tokio::test]
async fn inspecting_an_html_file_named_png_is_not_an_image() {
    let storage = spawn_storage().await;
    storage
        .admin()
        .put_object()
        .bucket(BUCKET)
        .key("newsletters/n/icon/evil.png")
        .content_type("image/png")
        .body(b"<!doctype html><script>alert(1)</script>".to_vec().into())
        .send()
        .await
        .unwrap();

    let inspection = adapter(&storage)
        .inspect(&key("newsletters/n/icon/evil.png"), ImageKind::Icon)
        .await
        .unwrap();

    assert_eq!(inspection, ImageInspection::NotAnImage);
}

#[tokio::test]
async fn inspecting_an_oversized_icon_is_too_large() {
    let storage = spawn_storage().await;
    let mut body = PNG.to_vec();
    body.resize(ImageKind::Icon.max_bytes() as usize + 1, 0);
    put_directly(&storage, "newsletters/n/icon/big", body).await;

    let images = adapter(&storage);

    assert_eq!(
        images
            .inspect(&key("newsletters/n/icon/big"), ImageKind::Icon)
            .await
            .unwrap(),
        ImageInspection::TooLarge
    );
    // The same object is fine as a banner.
    assert_matches!(
        images
            .inspect(&key("newsletters/n/icon/big"), ImageKind::Banner)
            .await
            .unwrap(),
        ImageInspection::Valid { .. }
    );
}

#[tokio::test]
async fn inspecting_a_missing_key_is_missing() {
    let storage = spawn_storage().await;

    let inspection = adapter(&storage)
        .inspect(&key("newsletters/n/icon/nothing"), ImageKind::Icon)
        .await
        .unwrap();

    assert_eq!(inspection, ImageInspection::Missing);
}
